// 假的「核心」：實作與 Tauri 版相同的 Ipc 介面，讓前端能在一般瀏覽器完整操作。
// 行為對照 SPEC §4（授權邊界 B1–B9）、§5（重試）、§6（定時抽選）。所有網路與時間都是模擬的，不會碰任何真實端點。
import { IpcError } from '../ipc';
import type {
  Account,
  AccountStatus,
  AppState,
  ArmJobRequest,
  Campaign,
  CatalogInfo,
  EventMap,
  EventName,
  ExportResult,
  Ipc,
  Job,
  LogEntry,
  LogLevel,
  Notice,
  Settings,
} from '../types';
import { fmtClock, fmtDur, fmtFileStamp, fmtHM } from '../time';
import { NAME_POOL, fakeKey, makeFunboxCampaigns, makeHunterCampaigns, makeTestCampaigns, mulberry32 } from './data';

const SEC = 1000;
const MIN = 60_000;
const BUFFER_MS = 60_000; // B3：授權必須涵蓋 T + 60 秒
const PREFLIGHT_MS = 90_000; // B3：T − 90 秒預檢
const LOG_CAP = 2000;

export type ServerMode = 'ok' | 'flaky' | 'always503' | 'unauthorized' | 'timeout_once';

interface MAccount {
  id: string;
  sub: string;
  displayName: string;
  expiresAtMs?: number;
  _status?: AccountStatus;
}

interface MJob extends Job {
  _busy?: boolean;
  _pre?: boolean;
  _lead?: boolean;
  _expWarned?: boolean;
  _lastAuth?: number;
  _fails?: number;
  _uncertain?: boolean;
  _fresh?: boolean;
}

export interface MockHandle {
  scenario(name: string): void;
  /** 把某個帳號的授權剩餘時間改成 sec 秒 */
  setRemaining(accountName: string, sec: number): void;
  expire(accountName: string): void;
  serverMode(mode: ServerMode, fails?: number): void;
  nextLoginMismatch(v: boolean): void;
  failSync(v: boolean): void;
  setClockOffset(ms: number): void;
  autoDemo(v: boolean): void;
  /** 把所有時間往前推（相當於時間快轉 sec 秒） */
  fastForward(sec: number): void;
  armDemo(): void;
  /** 不發任何事件地改核心設定（測試 UI 會不會自己重讀） */
  setSettingsSilently(partial: Partial<Settings>): void;
  info(): { scenario: string; server: ServerMode; accounts: string[]; autoDemo: boolean };
}

declare global {
  interface Window {
    __mock?: MockHandle;
  }
}

const DEFAULT_SETTINGS: Settings = {
  retryEnabled: true,
  retryIntervalSec: 3,
  retryMaxAttempts: 30,
  expiryWarnMin: 10,
  reloginLeadMin: 15,
  notificationsEnabled: true,
  source: 'funbox',
};

export function createMockIpc(): Ipc {
  const qs = new URLSearchParams(typeof location !== 'undefined' ? location.search : '');
  const rnd = mulberry32(Number(qs.get('seed') ?? 7));

  // ───────────────────────── 狀態 ─────────────────────────
  let scenarioName = qs.get('scenario') ?? 'normal';
  let clockOffsetMs = 420;
  let accounts: MAccount[] = [];
  let funbox: Campaign[] = [];
  let hunter: Campaign[] = [];
  let custom: Campaign[] = [];
  let jobs: MJob[] = [];
  let settings: Settings = { ...DEFAULT_SETTINGS };
  let logs: LogEntry[] = [];
  let seq = 0;
  let catalog: Record<string, CatalogInfo> = {};
  let results = new Map<string, string>(); // `${accountId}|${key}` → lotteryStatus
  let notices: Notice[] = [];
  let server: { mode: ServerMode; fails: number } = { mode: 'flaky', fails: 4 };
  let mismatchNext = false;
  let failSyncNext = false;
  let autoDemo = qs.get('auto') !== '0';
  let lastAuto = 0;
  let idCounter = 1;
  const loginTimers = new Map<string, number[]>();
  const sentWarn = new Set<string>();
  const listeners = new Map<EventName, Set<(p: unknown) => void>>();

  const nowC = () => Date.now() + clockOffsetMs;
  const uid = (p: string) => `${p}-${(idCounter++).toString(36)}${Math.floor(rnd() * 1e4).toString(36)}`;
  const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
  const signedSec = (ms: number) => `${ms >= 0 ? '+' : '−'}${(Math.abs(ms) / 1000).toFixed(1)} 秒`;

  function emit<E extends EventName>(name: E, payload: EventMap[E]) {
    const set = listeners.get(name);
    if (!set) return;
    setTimeout(() => set.forEach((h) => h(payload)), 0);
  }

  // ───────────────────────── 輔助 ─────────────────────────
  const campaignsAll = (): Campaign[] => [...custom, ...funbox, ...hunter];
  const campaignOf = (key: string) => campaignsAll().find((c) => c.key === key);
  const accountOf = (id: string) => accounts.find((a) => a.id === id);
  const sourceList = () => (settings.source === 'hunter' ? hunter : funbox);

  function statusOf(a: MAccount): AccountStatus {
    if (a.expiresAtMs == null) return 'needs_login';
    const rem = a.expiresAtMs - nowC();
    if (rem <= 0) return 'needs_login';
    if (rem <= settings.expiryWarnMin * MIN) return 'expiring';
    return 'active';
  }

  function snapshotAccount(a: MAccount): Account {
    const rem = a.expiresAtMs != null ? Math.max(0, Math.floor((a.expiresAtMs - nowC()) / SEC)) : undefined;
    return { id: a.id, displayName: a.displayName, status: statusOf(a), expiresAtMs: a.expiresAtMs, remainingSec: rem };
  }
  const snapshotJob = (j: MJob): Job => {
    const out: Job = {
      id: j.id,
      campaignKey: j.campaignKey,
      accountId: j.accountId,
      state: j.state,
      fireAtMs: j.fireAtMs,
      attempt: j.attempt,
      maxAttempts: j.maxAttempts,
    };
    if (j.nextRetryAtMs != null) out.nextRetryAtMs = j.nextRetryAtMs;
    if (j.result != null) out.result = j.result;
    return out;
  };

  function log(level: LogLevel, event: string, message: string, extra: Partial<LogEntry> = {}, tsMs = Date.now()) {
    const e: LogEntry = { seq: ++seq, tsMs, level, event, message, ...extra };
    logs.push(e);
    if (logs.length > LOG_CAP) logs.splice(0, logs.length - LOG_CAP);
    emit('log', e);
  }
  const jlog = (j: MJob, level: LogLevel, event: string, message: string, extra: Partial<LogEntry> = {}) => {
    const acc = accountOf(j.accountId);
    log(level, event, message, {
      accountName: acc?.displayName,
      campaign: j.campaignKey,
      attempt: j.attempt || undefined,
      maxAttempts: j.maxAttempts,
      ...extra,
    });
  };

  const pushJobs = () => emit('jobs_changed', jobs.map(snapshotJob));
  const pushAccounts = () => emit('accounts_changed', accounts.map(snapshotAccount));
  const pushCatalog = () => emit('catalog_changed', { campaigns: [...custom, ...sourceList()], ...catalog[settings.source] });
  const pushAll = () => {
    pushAccounts();
    pushJobs();
    pushCatalog();
  };

  function notify(n: Omit<Notice, 'id'>, dedupeKey?: string) {
    if (dedupeKey) {
      if (sentWarn.has(dedupeKey)) return;
      sentWarn.add(dedupeKey);
    }
    const notice: Notice = { id: uid('n'), ...n };
    notices.push(notice);
    emit('notice', notice);
  }

  /** 現在登入的話 exp = now + 3600s；要涵蓋 T + 60s → 最早可登入的時間 */
  const reloginAfter = (fireAtMs: number) => fireAtMs + BUFFER_MS - 3600 * SEC;

  // ───────────────────────── 帳號 / 登入 ─────────────────────────
  function startLogin(accountId: string | null): string {
    const loginId = uid('login');
    const timers: number[] = [];
    loginTimers.set(loginId, timers);
    emit('login_event', { loginId, phase: 'opened', accountId: accountId ?? undefined, message: '已開啟 LINE 登入視窗' });
    const acc = accountId ? accountOf(accountId) : undefined;
    timers.push(
      window.setTimeout(() => {
        if (mismatchNext && acc) {
          mismatchNext = false;
          const other = NAME_POOL[Math.floor(rnd() * NAME_POOL.length)];
          log('ERROR', 'LOGIN_FAIL', `登入的是另一個 LINE 帳號（${other}），與「${acc.displayName}」不同，已拒絕`, { accountName: acc.displayName });
          emit('login_event', {
            loginId,
            phase: 'sub_mismatch',
            accountId: acc.id,
            message: `登入的是另一個 LINE 帳號。請改用「${acc.displayName}」登入，或到左側帳號列新增帳號。`,
          });
          loginTimers.delete(loginId);
          return;
        }
        emit('login_event', { loginId, phase: 'exchanging', accountId: accountId ?? undefined, message: '已取得授權碼，正在換取憑證' });
        timers.push(
          window.setTimeout(() => {
            let target = acc;
            if (!target) {
              const used = new Set(accounts.map((a) => a.displayName));
              const name = NAME_POOL.find((n) => !used.has(n)) ?? `帳號 ${accounts.length + 1}`;
              target = { id: uid('acc'), sub: uid('sub'), displayName: name };
              accounts.push(target);
            }
            target.expiresAtMs = nowC() + 3600 * SEC;
            target._status = statusOf(target);
            log('INFO', 'LOGIN_OK', `登入成功，授權有效至 ${fmtClock(target.expiresAtMs)}（3600 秒）`, { accountName: target.displayName });
            for (const k of [...sentWarn]) if (k.includes(target.id)) sentWarn.delete(k);
            for (const j of jobs) if (j.accountId === target.id) j._expWarned = false;
            emit('login_event', { loginId, phase: 'ok', accountId: target.id, displayName: target.displayName });
            pushAccounts();
            pushJobs();
            loginTimers.delete(loginId);
          }, 900),
        );
      }, 2800),
    );
    return loginId;
  }

  // ───────────────────────── 抽選引擎 ─────────────────────────
  const BUSY: Job['state'][] = ['drawing', 'retry_wait', 'preflight'];
  const activeOf = (accountId: string, except?: MJob) => jobs.some((j) => j !== except && j.accountId === accountId && BUSY.includes(j.state));

  function pause(j: MJob, why: string) {
    j.state = 'paused_login';
    j.nextRetryAtMs = undefined;
    const acc = accountOf(j.accountId);
    jlog(j, 'WARN', 'PAUSED_LOGIN', `${why}，已停止送出請求，保留已用 ${j.attempt}/${j.maxAttempts} 次；重新登入後自動接續`);
    if (acc) notify({ kind: 'token_expired', accountId: acc.id, message: `「${acc.displayName}」授權已過期，抽選已暫停` }, `expired:${acc.id}:${j.id}`);
    pushJobs();
  }

  /** B4：每次嘗試前與每 10 秒檢查授權。回傳 false 代表已暫停 */
  function checkAuth(j: MJob): boolean {
    const acc = accountOf(j.accountId);
    if (!acc) return false;
    j._lastAuth = Date.now();
    const rem = (acc.expiresAtMs ?? 0) - nowC();
    if (rem <= 0) {
      pause(j, '授權已過期');
      return false;
    }
    if (rem <= settings.expiryWarnMin * MIN && !j._expWarned) {
      j._expWarned = true;
      jlog(j, 'WARN', 'TOKEN_EXPIRING', `授權剩餘 ${fmtDur(rem / SEC)}，請重新登入，登入後會自動接續抽選`);
      notify({ kind: 'token_expiring', accountId: acc.id, message: `「${acc.displayName}」授權即將過期，請重新登入，登入後會自動接續抽選` });
    }
    return true;
  }

  function finish(j: MJob, state: Job['state'], result?: string) {
    j.state = state;
    j.nextRetryAtMs = undefined;
    if (result) j.result = result;
    pushJobs();
  }

  async function runAttempt(j: MJob) {
    if (j._busy) return;
    j._busy = true;
    try {
      const acc = accountOf(j.accountId);
      const camp = campaignOf(j.campaignKey);
      if (!acc) return finish(j, 'cancelled');
      if (!checkAuth(j)) return;
      if (camp?.endMs && nowC() >= camp.endMs) {
        jlog(j, 'ERROR', 'GAVE_UP', '活動已結束，不再送出請求');
        return finish(j, 'gave_up');
      }
      // B8／B7：首次或結果不確定時，先 GET 狀態
      if (j.attempt === 0 || j._uncertain) {
        j.state = 'preflight';
        pushJobs();
        const t0 = Date.now();
        await sleep(160 + rnd() * 120);
        const prior = results.get(`${acc.id}|${j.campaignKey}`);
        jlog(j, 'INFO', 'PREFLIGHT', `GET 狀態 → lotteryStatus=${prior ?? 'PENDING'}${j._uncertain ? '（上次結果不確定，先查狀態）' : ''}`, {
          httpStatus: 200,
          elapsedMs: Date.now() - t0,
        });
        j._uncertain = false;
        if (prior) {
          jlog(j, 'INFO', 'RESULT_ALREADY', `已有結果 ${prior}，不送出 POST`);
          return finish(j, 'done', `ALREADY:${prior}`);
        }
      }
      if (j._fresh) {
        j._fresh = false;
        jlog(j, 'INFO', 'FIRE', `開火 ${fmtClock(nowC(), true)}（校正後時間，偏差 ${signedSec(clockOffsetMs)}）`);
      }
      j.state = 'drawing';
      j.nextRetryAtMs = undefined;
      j.attempt += 1;
      pushJobs();
      const t0 = Date.now();
      await sleep(180 + rnd() * 260);
      const elapsed = Date.now() - t0;

      // 伺服器模擬
      let status = 200;
      if (server.mode === 'always503') status = 503;
      else if (server.mode === 'unauthorized') status = 401;
      else if (server.mode === 'flaky' && (j._fails ?? 0) > 0) {
        j._fails = (j._fails ?? 0) - 1;
        status = 503;
      } else if (server.mode === 'timeout_once' && j.attempt === 1) status = 0;

      if (status === 200) {
        const r = rnd();
        const st = r < 0.22 ? 'WON' : r < 0.9 ? 'LOST' : 'REVIEW';
        results.set(`${acc.id}|${j.campaignKey}`, st);
        if (camp) camp.myStatus = st.toLowerCase() as Campaign['myStatus'];
        const msg = st === 'WON' ? `中籤，userTicketId ${fakeKey(j.id).slice(0, 6)}…` : st === 'LOST' ? '未中籤' : '審核中（REVIEW）';
        jlog(j, 'INFO', `RESULT_${st}`, msg, { httpStatus: 200, elapsedMs: elapsed });
        finish(j, 'done', st);
        pushCatalog();
        return;
      }
      if (status === 401) {
        jlog(j, 'ERROR', 'ATTEMPT', 'POST /draw → 401 憑證無效', { httpStatus: 401, elapsedMs: elapsed });
        acc.expiresAtMs = nowC() - 1;
        pushAccounts();
        pause(j, '收到 401');
        return;
      }
      if (status === 0) {
        jlog(j, 'WARN', 'ATTEMPT', 'POST /draw → 逾時，結果不確定；下次嘗試前先查狀態', { elapsedMs: 8000 });
        j._uncertain = true;
      } else {
        jlog(j, 'WARN', 'ATTEMPT', `POST /draw → ${status} 暫時性錯誤`, { httpStatus: status, elapsedMs: elapsed });
      }
      if (!settings.retryEnabled) {
        jlog(j, 'ERROR', 'GAVE_UP', '自動重試已關閉，只記錄失敗，不重試');
        return finish(j, 'gave_up');
      }
      if (j.attempt >= j.maxAttempts) {
        jlog(j, 'ERROR', 'GAVE_UP', `已嘗試 ${j.attempt} 次仍失敗，停止重試`);
        notify({ kind: 'gave_up', accountId: acc.id, message: `「${acc.displayName}」嘗試 ${j.attempt} 次仍失敗，已停止` });
        return finish(j, 'gave_up');
      }
      j.state = 'retry_wait';
      j.nextRetryAtMs = nowC() + settings.retryIntervalSec * SEC;
      jlog(j, 'INFO', 'RETRY_WAIT', `${settings.retryIntervalSec} 秒後重試（已嘗試 ${j.attempt}/${j.maxAttempts}）`);
      pushJobs();
    } finally {
      j._busy = false;
    }
  }

  function armJob(req: ArmJobRequest): Job[] {
    const camp = campaignOf(req.campaignKey);
    if (!camp) throw new IpcError('not_found', '找不到這個活動');
    if (!req.accountIds.length) throw new IpcError('invalid_input', '請至少選一個帳號');
    const now = nowC();
    if (camp.endMs && now >= camp.endMs) throw new IpcError('campaign_ended', `活動已於 ${fmtHM(camp.endMs)} 結束，無法抽選`);
    let fireAt = now;
    if (req.mode === 'at_start') {
      if (camp.startMs == null) throw new IpcError('invalid_input', '這個活動沒有開始時間，請改用「指定時間」或「立即」');
      fireAt = Math.max(camp.startMs, now);
    } else if (req.mode === 'at_time') {
      if (req.fireAtMs == null) throw new IpcError('invalid_input', '請指定抽選時間');
      if (req.fireAtMs < now - 1000) throw new IpcError('time_in_past', '指定的時間已經過了');
      if (camp.endMs && req.fireAtMs >= camp.endMs) throw new IpcError('after_end', '指定的時間在活動結束之後');
      fireAt = req.fireAtMs;
    }
    const created: MJob[] = [];
    for (const id of req.accountIds) {
      const acc = accountOf(id);
      if (!acc) continue;
      const dup = jobs.find(
        (j) => j.accountId === id && j.campaignKey === req.campaignKey && !['done', 'gave_up', 'cancelled', 'skipped_needs_login'].includes(j.state),
      );
      if (dup) continue;
      const j: MJob = {
        id: uid('job'),
        campaignKey: req.campaignKey,
        accountId: id,
        state: 'waiting',
        fireAtMs: fireAt,
        attempt: 0,
        maxAttempts: settings.retryEnabled ? settings.retryMaxAttempts : 1,
        _fails: server.fails,
        _fresh: true,
      };
      if ((acc.expiresAtMs ?? 0) < fireAt + BUFFER_MS) j.state = 'waiting_login';
      jobs.push(j);
      created.push(j);
      const label = req.mode === 'now' ? '立即' : req.mode === 'at_start' ? `活動開始 ${fmtClock(fireAt)}` : `指定時間 ${fmtClock(fireAt)}`;
      jlog(j, 'INFO', 'ARMED', `已排程：${label} 開火（${req.mode}）`, { attempt: undefined });
      if (j.state === 'waiting_login') {
        jlog(j, 'WARN', 'TOKEN_EXPIRING', `此帳號授權會在抽選開始前過期，請在 ${fmtHM(reloginAfter(fireAt))} 之後重新登入`, { attempt: undefined });
      }
    }
    if (!created.length) throw new IpcError('duplicate', '所選帳號已經有這個活動的進行中排程');
    pushJobs();
    return created.map(snapshotJob);
  }

  // ───────────────────────── 排程輪詢 ─────────────────────────
  function tick() {
    const now = nowC();
    // 帳號狀態轉換
    let accChanged = false;
    for (const a of accounts) {
      const st = statusOf(a);
      if (a._status !== st) {
        if (st === 'expiring') {
          log('WARN', 'TOKEN_EXPIRING', `授權剩餘 ${fmtDur(((a.expiresAtMs ?? 0) - now) / SEC)}，低於提醒門檻 ${settings.expiryWarnMin} 分鐘`, { accountName: a.displayName });
          notify({ kind: 'token_expiring', accountId: a.id, message: `「${a.displayName}」授權即將過期` }, `exp:${a.id}:${a.expiresAtMs}`);
        } else if (st === 'needs_login' && a._status && a._status !== 'needs_login') {
          log('ERROR', 'TOKEN_EXPIRED', '授權已過期，需要重新登入', { accountName: a.displayName });
          notify({ kind: 'token_expired', accountId: a.id, message: `「${a.displayName}」授權已過期` }, `expd:${a.id}:${a.expiresAtMs}`);
        }
        a._status = st;
        accChanged = true;
      }
    }
    if (accChanged) pushAccounts();

    let jobsChanged = false;
    for (const j of jobs) {
      if (j._busy) continue;
      const acc = accountOf(j.accountId);
      if (!acc) continue;
      const camp = campaignOf(j.campaignKey);
      switch (j.state) {
        case 'waiting':
        case 'waiting_login': {
          const needLogin = (acc.expiresAtMs ?? 0) < j.fireAtMs + BUFFER_MS;
          const next = needLogin ? 'waiting_login' : 'waiting';
          if (j.state !== next) {
            j.state = next;
            jobsChanged = true;
          }
          // B3：T − reloginLeadMin 提醒
          if (needLogin && !j._lead && now >= j.fireAtMs - settings.reloginLeadMin * MIN) {
            j._lead = true;
            jlog(j, 'WARN', 'TOKEN_EXPIRING', `定時抽選 ${fmtClock(j.fireAtMs)} 前請重新登入，否則會被略過`, { attempt: undefined });
            notify({ kind: 'relogin_needed', accountId: acc.id, message: `「${acc.displayName}」請在 ${fmtHM(j.fireAtMs)} 前重新登入，否則該帳號會被略過` });
          }
          // B3：T − 90 秒預檢
          if (!j._pre && j.fireAtMs - now > 0 && now >= j.fireAtMs - PREFLIGHT_MS) {
            j._pre = true;
            if ((acc.expiresAtMs ?? 0) <= now) {
              jlog(j, 'ERROR', 'SKIPPED', `預檢：無有效授權，「${acc.displayName}」的任務已略過（需重新登入）`, { attempt: undefined });
              notify({ kind: 'relogin_needed', accountId: acc.id, message: `「${acc.displayName}」沒有有效授權，已略過 ${fmtHM(j.fireAtMs)} 的抽選` });
              j.state = 'skipped_needs_login';
              jobsChanged = true;
              break;
            }
            j._busy = true;
            j.state = 'preflight';
            pushJobs();
            void sleep(700).then(() => {
              jlog(j, 'INFO', 'PREFLIGHT', `預檢：授權有效、活動存在、尚未抽過；時鐘差 ${signedSec(clockOffsetMs)}`, {
                httpStatus: 200,
                elapsedMs: 480,
                attempt: undefined,
              });
              if (j.state === 'preflight') j.state = 'waiting';
              j._busy = false;
              pushJobs();
            });
            break;
          }
          // 開火
          if (j.state === 'waiting' && now >= j.fireAtMs && !activeOf(j.accountId, j)) void runAttempt(j);
          break;
        }
        case 'retry_wait':
          if (j.nextRetryAtMs != null && now >= j.nextRetryAtMs) void runAttempt(j);
          else if (Date.now() - (j._lastAuth ?? 0) >= 10_000) checkAuth(j);
          break;
        case 'paused_login': {
          // B4：重新登入後自動接續
          if ((acc.expiresAtMs ?? 0) > now) {
            if (camp?.endMs && now >= camp.endMs) {
              jlog(j, 'ERROR', 'GAVE_UP', '重新登入後活動已結束，不再接續');
              finish(j, 'gave_up');
            } else if (j.attempt >= j.maxAttempts) {
              jlog(j, 'ERROR', 'GAVE_UP', '嘗試次數已用盡，不再接續');
              finish(j, 'gave_up');
            } else {
              jlog(j, 'INFO', 'RESUMED', `重新登入完成，自動接續抽選（已用 ${j.attempt}/${j.maxAttempts} 次）`);
              j.state = 'retry_wait';
              j.nextRetryAtMs = now;
              j._expWarned = false;
              jobsChanged = true;
            }
          }
          break;
        }
        default:
          break;
      }
    }
    if (jobsChanged) pushJobs();

    // 示範用：沒有進行中的任務時，定期丟一個「立即抽」，讓 Log 持續有東西
    if (autoDemo && Date.now() - lastAuto > 22_000 && !jobs.some((j) => BUSY.includes(j.state))) {
      lastAuto = Date.now();
      armDemo();
    }
  }

  function armDemo() {
    const now = nowC();
    const acc = accounts.find((a) => statusOf(a) === 'active');
    if (!acc) return;
    const camp = funbox.find((c) => c.startMs != null && c.startMs <= now && (!c.endMs || c.endMs > now + 10 * MIN) && !results.has(`${acc.id}|${c.key}`));
    if (!camp) return;
    try {
      armJob({ campaignKey: camp.key, accountIds: [acc.id], mode: 'now' });
    } catch {
      /* 示範用，忽略 */
    }
  }

  // ───────────────────────── 情境（資料種子）─────────────────────────
  function resetAll() {
    for (const ts of loginTimers.values()) ts.forEach((t) => clearTimeout(t));
    loginTimers.clear();
    accounts = [];
    jobs = [];
    logs = [];
    seq = 0;
    results = new Map();
    notices = [];
    sentWarn.clear();
    custom = [];
    funbox = [];
    hunter = [];
    catalog = {};
    settings = { ...DEFAULT_SETTINGS };
    server = { mode: 'flaky', fails: 4 };
    clockOffsetMs = 420;
  }

  function mkAcc(name: string, remainingSec: number | null): MAccount {
    const a: MAccount = { id: uid('acc'), sub: uid('sub'), displayName: name };
    if (remainingSec != null) a.expiresAtMs = nowC() + remainingSec * SEC;
    a._status = statusOf(a);
    accounts.push(a);
    return a;
  }

  /** 把一段歷史 log 寫進去（時間往回推），讓畫面一開始就有內容 */
  function seedHistory(a: MAccount, b: MAccount | undefined) {
    const now = Date.now();
    const w = funbox[8];
    const l = funbox[9];
    type H = { ago: number; level: LogLevel; event: string; message: string; extra: Partial<LogEntry> };
    const hist: H[] = [];
    const add = (ago: number, level: LogLevel, event: string, message: string, extra: Partial<LogEntry> = {}) =>
      hist.push({ ago, level, event, message, extra });
    const exp = (ago: number) => fmtClock(now - ago * SEC + 3600 * SEC);
    const at = (ago: number) => fmtClock(now - ago * SEC, true);
    add(2290, 'INFO', 'LOGIN_OK', `登入成功，授權有效至 ${exp(2290)}（3600 秒）`, { accountName: a.displayName });
    if (b) add(2210, 'INFO', 'LOGIN_OK', `登入成功，授權有效至 ${exp(2210)}（3600 秒）`, { accountName: b.displayName });
    add(1860, 'INFO', 'ARMED', `已排程：活動開始 ${fmtClock(now - 1500 * SEC)} 開火（at_start）`, { accountName: a.displayName, campaign: w.key });
    add(1592, 'INFO', 'PREFLIGHT', '預檢：授權有效、活動存在、尚未抽過；時鐘差 +0.4 秒', { accountName: a.displayName, campaign: w.key, httpStatus: 200, elapsedMs: 463 });
    add(1500, 'INFO', 'FIRE', `開火 ${at(1500)}（校正後時間，偏差 +0.4 秒）`, { accountName: a.displayName, campaign: w.key });
    add(1499.6, 'WARN', 'ATTEMPT', 'POST /draw → 503 暫時性錯誤', { accountName: a.displayName, campaign: w.key, httpStatus: 503, attempt: 1, maxAttempts: 30, elapsedMs: 312 });
    add(1499.3, 'INFO', 'RETRY_WAIT', '3 秒後重試（已嘗試 1/30）', { accountName: a.displayName, campaign: w.key, attempt: 1, maxAttempts: 30 });
    add(1496, 'WARN', 'ATTEMPT', 'POST /draw → 503 暫時性錯誤', { accountName: a.displayName, campaign: w.key, httpStatus: 503, attempt: 2, maxAttempts: 30, elapsedMs: 288 });
    add(1495.6, 'INFO', 'RETRY_WAIT', '3 秒後重試（已嘗試 2/30）', { accountName: a.displayName, campaign: w.key, attempt: 2, maxAttempts: 30 });
    add(1492, 'INFO', 'RESULT_WON', '中籤，userTicketId 01MOCK…', { accountName: a.displayName, campaign: w.key, httpStatus: 200, attempt: 3, maxAttempts: 30, elapsedMs: 341 });
    if (b) {
      add(1500.2, 'INFO', 'FIRE', `開火 ${at(1500.2)}（校正後時間，偏差 +0.4 秒）`, { accountName: b.displayName, campaign: l.key });
      add(1499.5, 'INFO', 'RESULT_LOST', '未中籤', { accountName: b.displayName, campaign: l.key, httpStatus: 200, attempt: 1, maxAttempts: 30, elapsedMs: 297 });
    }
    add(640, 'INFO', 'CLOCK_SKEW', '與伺服器時鐘差 +0.4 秒（未超過 2 秒，不需處理）', {});
    hist.sort((x, y) => y.ago - x.ago);
    for (const h of hist) log(h.level, h.event, h.message, h.extra, now - h.ago * SEC + Math.floor(rnd() * 400));
    results.set(`${a.id}|${w.key}`, 'WON');
    w.myStatus = 'won';
    jobs.push({ id: uid('job'), campaignKey: w.key, accountId: a.id, state: 'done', fireAtMs: now - 1500 * SEC, attempt: 3, maxAttempts: 30, result: 'WON' });
    if (b) {
      results.set(`${b.id}|${l.key}`, 'LOST');
      l.myStatus = 'lost';
      jobs.push({ id: uid('job'), campaignKey: l.key, accountId: b.id, state: 'done', fireAtMs: now - 1500 * SEC, attempt: 1, maxAttempts: 30, result: 'LOST' });
    }
  }

  function loadScenario(name: string) {
    resetAll();
    scenarioName = name;
    if (name === 'firstrun') {
      catalog = { funbox: {}, hunter: {} };
      pushAll();
      return;
    }
    const nowReal = Date.now();
    // 核心端第一次啟動／升級時會加入 10 個測試抽選活動（自訂活動）。hunter-empty 情境模擬「使用者已刪除」，也可用 &tests=0 關閉。
    if (name !== 'hunter-empty' && qs.get('tests') !== '0') custom = makeTestCampaigns();
    funbox = makeFunboxCampaigns(nowReal, rnd);
    hunter = name === 'hunter-empty' ? [] : makeHunterCampaigns(nowReal);
    catalog = { funbox: { lastSyncMs: nowReal - 8 * MIN }, hunter: { lastSyncMs: nowReal - 8 * MIN } };
    if (name === 'hunter-empty') settings.source = 'hunter';

    const hua = mkAcc('阿花', 41 * 60 + 12);
    const ming = mkAcc('小明', name === 'expiring' ? 6 * 60 + 30 : 7 * 60 + 48);
    const hao = mkAcc('志豪', -3 * 60);
    const ling = mkAcc('美玲', 52 * 60 + 30);
    if (name === 'hunter-empty') {
      accounts = [hua, ling];
      pushAll();
      return;
    }
    seedHistory(hua, ling);

    if (name === 'syncerror') {
      catalog.funbox = { lastSyncMs: nowReal - 38 * MIN, error: { code: 'http_502', message: '來源回應 HTTP 502（Bad Gateway）' } };
    }

    const soon = funbox[0]; // 20 分鐘後開始
    const open = funbox[7]; // 進行中、40 分鐘後結束
    const now = nowC();
    const mkJob = (acc: MAccount, camp: Campaign, state: Job['state'], extra: Partial<MJob> = {}): MJob => {
      const j: MJob = {
        id: uid('job'),
        campaignKey: camp.key,
        accountId: acc.id,
        state,
        fireAtMs: camp.startMs ?? now,
        attempt: 0,
        maxAttempts: 30,
        _fails: 0,
        ...extra,
      };
      jobs.push(j);
      return j;
    };
    let seedTs = Date.now() - 16_000;
    const lg = (level: LogLevel, event: string, message: string, extra: Partial<LogEntry>) => {
      seedTs += 120 + Math.floor(rnd() * 900);
      log(level, event, message, extra, seedTs);
    };

    if (name === 'normal' || name === 'expiring' || name === 'expired' || name === 'syncerror') {
      // 待開火：20 分鐘後的活動，4 個帳號，其中兩個授權撐不到開火
      const after = fmtHM(reloginAfter(soon.startMs ?? now));
      for (const acc of [hua, ling, ming, hao]) {
        const j = mkJob(acc, soon, 'waiting', { _fresh: true });
        if ((acc.expiresAtMs ?? 0) < j.fireAtMs + BUFFER_MS) j.state = 'waiting_login';
      }
      lg('INFO', 'ARMED', `已排程：活動開始 ${fmtClock(soon.startMs ?? now)} 開火（at_start），4 個帳號`, { campaign: soon.key });
      for (const a of [ming, hao]) {
        lg('WARN', 'TOKEN_EXPIRING', `此帳號授權會在抽選開始前過期，請在 ${after} 之後重新登入`, { accountName: a.displayName, campaign: soon.key });
      }
    }
    if (name === 'normal' || name === 'syncerror') {
      // 進行中的重試：美玲 503 連續失敗中
      server = { mode: 'flaky', fails: 5 };
      mkJob(ling, open, 'retry_wait', { attempt: 2, nextRetryAtMs: now + 2000, fireAtMs: now - 12_000, _fails: 3, _lastAuth: Date.now(), _fresh: false });
      const ex = { accountName: ling.displayName, campaign: open.key };
      lg('INFO', 'ARMED', '已排程：立即 開火（now）', ex);
      lg('INFO', 'FIRE', `開火 ${fmtClock(Date.now() - 12_000, true)}（校正後時間，偏差 +0.4 秒）`, ex);
      lg('WARN', 'ATTEMPT', 'POST /draw → 503 暫時性錯誤', { ...ex, httpStatus: 503, attempt: 1, maxAttempts: 30, elapsedMs: 301 });
      lg('INFO', 'RETRY_WAIT', '3 秒後重試（已嘗試 1/30）', { ...ex, attempt: 1, maxAttempts: 30 });
      lg('WARN', 'ATTEMPT', 'POST /draw → 503 暫時性錯誤', { ...ex, httpStatus: 503, attempt: 2, maxAttempts: 30, elapsedMs: 322 });
      lg('INFO', 'RETRY_WAIT', '3 秒後重試（已嘗試 2/30）', { ...ex, attempt: 2, maxAttempts: 30 });
    }
    if (name === 'retrying') {
      server = { mode: 'always503', fails: 0 };
      for (const acc of [hua, ling]) {
        mkJob(acc, open, 'waiting', { fireAtMs: now - 1000, _fresh: true });
        lg('INFO', 'ARMED', '已排程：立即 開火（now）', { accountName: acc.displayName, campaign: open.key });
      }
      autoDemo = false;
    }
    if (name === 'expiring') {
      server = { mode: 'always503', fails: 0 };
      mkJob(ming, open, 'retry_wait', { attempt: 7, nextRetryAtMs: now + 1500, fireAtMs: now - 40_000, _lastAuth: Date.now() });
      const ex = { accountName: ming.displayName, campaign: open.key };
      lg('INFO', 'FIRE', `開火 ${fmtClock(Date.now() - 40_000, true)}（校正後時間，偏差 +0.4 秒）`, ex);
      lg('WARN', 'ATTEMPT', 'POST /draw → 503 暫時性錯誤', { ...ex, httpStatus: 503, attempt: 7, maxAttempts: 30, elapsedMs: 340 });
      lg('INFO', 'RETRY_WAIT', '3 秒後重試（已嘗試 7/30）', { ...ex, attempt: 7, maxAttempts: 30 });
      autoDemo = false;
    }
    if (name === 'expired') {
      server = { mode: 'always503', fails: 0 };
      mkJob(hao, open, 'paused_login', { attempt: 9, fireAtMs: now - 14 * MIN, _expWarned: true });
      const ex = { accountName: hao.displayName, campaign: open.key };
      lg('WARN', 'ATTEMPT', 'POST /draw → 503 暫時性錯誤', { ...ex, httpStatus: 503, attempt: 9, maxAttempts: 30, elapsedMs: 301 });
      lg('WARN', 'TOKEN_EXPIRING', '授權剩餘 09:58，請重新登入，登入後會自動接續抽選', ex);
      lg('ERROR', 'TOKEN_EXPIRED', '授權已過期，需要重新登入', { accountName: hao.displayName });
      lg('WARN', 'PAUSED_LOGIN', '授權已過期，已停止送出請求，保留已用 9/30 次；重新登入後自動接續', { ...ex, attempt: 9, maxAttempts: 30 });
      autoDemo = false;
    }
    if (name === 'quiet') {
      jobs = jobs.filter((j) => j.state === 'done');
      autoDemo = false;
    }
    if (name === 'clockskew') {
      clockOffsetMs = 2600;
      lg('WARN', 'CLOCK_SKEW', '本機時鐘比伺服器慢 2.6 秒（超過 2 秒），開火時間已用校正後時間計算', {});
      notify({ kind: 'clock_skew', message: '本機時鐘與伺服器相差 2.6 秒。開火時間已用校正後時間計算，建議到 Windows 設定同步時間。' });
    }
    for (const a of accounts) a._status = statusOf(a);
    pushAll();
  }

  // ───────────────────────── Ipc 實作 ─────────────────────────
  function snapshot(): AppState {
    return {
      accounts: accounts.map(snapshotAccount),
      campaigns: [...custom, ...sourceList()].map((c) => ({ ...c })),
      jobs: jobs.map(snapshotJob),
      settings: { ...settings },
      sources: [
        { id: 'funbox', name: 'Funbox' },
        { id: 'hunter', name: '陀螺獵人' },
      ],
      catalog: { ...(catalog[settings.source] ?? {}) },
      clockOffsetMs,
      maxAccounts: null,
      notices: notices.slice(-6),
    };
  }

  loadScenario(scenarioName);
  if (qs.get('source') === 'hunter') settings.source = 'hunter';
  if (qs.get('clock') != null) clockOffsetMs = Number(qs.get('clock'));
  setInterval(tick, 250);

  const api: Ipc = {
    kind: 'mock',
    async app_state() {
      await sleep(30);
      return snapshot();
    },
    async add_account_start() {
      return { loginId: startLogin(null) };
    },
    async relogin(accountId) {
      if (!accountOf(accountId)) throw new IpcError('not_found', '找不到這個帳號');
      return { loginId: startLogin(accountId) };
    },
    async cancel_login(loginId) {
      loginTimers.get(loginId)?.forEach((t) => clearTimeout(t));
      loginTimers.delete(loginId);
      emit('login_event', { loginId, phase: 'cancelled', message: '已取消登入' });
    },
    async remove_account(accountId) {
      const a = accountOf(accountId);
      if (!a) return;
      accounts = accounts.filter((x) => x.id !== accountId);
      jobs = jobs.filter((j) => j.accountId !== accountId || ['done', 'gave_up'].includes(j.state));
      log('INFO', 'LOGIN_FAIL', `已移除帳號「${a.displayName}」，登入資料與排程已清除`, { accountName: a.displayName });
      pushAccounts();
      pushJobs();
    },
    async set_source(sourceId) {
      settings.source = sourceId;
      pushCatalog();
    },
    async refresh_catalog() {
      const src = settings.source;
      catalog[src] = { ...catalog[src], syncing: true };
      pushCatalog();
      await sleep(900);
      if (failSyncNext) {
        catalog[src] = { ...catalog[src], syncing: false, error: { code: 'network', message: '連不上清單來源（逾時）' } };
      } else {
        if (src === 'funbox' && funbox.length === 0) funbox = makeFunboxCampaigns(Date.now(), rnd);
        if (src === 'hunter' && hunter.length === 0 && scenarioName !== 'hunter-empty') hunter = makeHunterCampaigns(Date.now());
        catalog[src] = { lastSyncMs: Date.now(), syncing: false, error: null };
      }
      pushCatalog();
    },
    async add_custom_campaign(urlOrKey) {
      const raw = urlOrKey.trim();
      let key: string | null = null;
      if (/^[0-9A-Za-z]{20,40}$/.test(raw)) key = raw;
      const liff = raw.match(/\/c\/([0-9A-Za-z]{20,40})/);
      if (!key && liff) key = liff[1];
      if (!key && /lin\.ee\/[0-9A-Za-z_-]+/i.test(raw)) {
        await sleep(700); // 模擬解析 lin.ee 轉址
        key = fakeKey(raw);
      }
      if (!key) throw new IpcError('invalid_key', '看不出活動編號。請貼上 lin.ee 短網址、liff.line.me 連結，或 20–40 位的活動編號。');
      const existing = campaignOf(key);
      if (existing) return { ...existing };
      const c: Campaign = { key, title: `自訂活動 ${key.slice(0, 6)}…`, source: 'custom', myStatus: null };
      custom.unshift(c);
      pushCatalog();
      return { ...c };
    },
    async remove_custom_campaign(key) {
      if (!custom.some((c) => c.key === key)) throw new IpcError('campaign_not_found', '找不到這筆自訂活動（只能移除貼上新增的活動與測試活動）');
      custom = custom.filter((c) => c.key !== key);
      pushCatalog();
    },
    async arm_job(req) {
      await sleep(60);
      return armJob(req);
    },
    async cancel_job(jobId) {
      const j = jobs.find((x) => x.id === jobId);
      if (!j) return;
      jlog(j, 'INFO', 'SKIPPED', '使用者取消任務', { attempt: undefined });
      finish(j, 'cancelled');
    },
    async get_settings() {
      return { ...settings };
    },
    async set_settings(partial) {
      const prev = settings;
      settings = { ...settings, ...partial };
      if (partial.source && partial.source !== prev.source) pushCatalog();
      pushAccounts();
      return { ...settings };
    },
    async get_logs(opts) {
      let out = logs;
      if (opts?.sinceSeq != null) out = out.filter((l) => l.seq > (opts.sinceSeq as number));
      if (opts?.limit != null) out = out.slice(-opts.limit);
      return out.map((l) => ({ ...l }));
    },
    async export_logs(): Promise<ExportResult> {
      const lines = logs.map((l) => {
        const d = new Date(l.tsMs);
        const day = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
        const parts = [`${day} ${fmtClock(l.tsMs, true)}`, l.level.padEnd(5), l.event.padEnd(14)];
        if (l.accountName) parts.push(`[${l.accountName}]`);
        if (l.campaign) parts.push(`{${l.campaign.slice(0, 6)}…}`);
        if (l.httpStatus != null) parts.push(`HTTP ${l.httpStatus}`);
        if (l.attempt != null) parts.push(`#${l.attempt}/${l.maxAttempts ?? '?'}`);
        if (l.elapsedMs != null) parts.push(`${l.elapsedMs}ms`);
        parts.push(l.message);
        return parts.join(' ');
      });
      return { text: lines.join('\r\n') + '\r\n', filename: `linedraw-log-${fmtFileStamp(Date.now())}.txt` };
    },
    async on(name, handler) {
      let set = listeners.get(name);
      if (!set) listeners.set(name, (set = new Set()));
      const h = handler as (p: unknown) => void;
      set.add(h);
      return () => {
        set!.delete(h);
      };
    },
  };

  // ───────────────────────── 示範控制（給 UI 的示範面板與截圖腳本用）─────────────────────────
  const byName = (n: string) => accounts.find((a) => a.displayName === n);
  window.__mock = {
    scenario: (n) => loadScenario(n),
    setRemaining(n, sec) {
      const a = byName(n);
      if (!a) return;
      a.expiresAtMs = nowC() + sec * SEC;
      for (const j of jobs) if (j.accountId === a.id) j._expWarned = false;
      for (const k of [...sentWarn]) if (k.includes(a.id)) sentWarn.delete(k);
      pushAccounts();
    },
    expire(n) {
      const a = byName(n);
      if (!a) return;
      a.expiresAtMs = nowC() - 1000;
      pushAccounts();
    },
    serverMode(mode, fails = 4) {
      server = { mode, fails };
      for (const j of jobs) j._fails = fails;
    },
    nextLoginMismatch: (v) => {
      mismatchNext = v;
    },
    failSync: (v) => {
      failSyncNext = v;
    },
    setClockOffset(ms) {
      clockOffsetMs = ms;
      if (Math.abs(ms) > 2000) {
        log('WARN', 'CLOCK_SKEW', `本機時鐘與伺服器相差 ${(ms / 1000).toFixed(1)} 秒（超過 2 秒），開火時間已用校正後時間計算`, {});
        notify({ kind: 'clock_skew', message: `本機時鐘與伺服器相差 ${(ms / 1000).toFixed(1)} 秒。開火時間已用校正後時間計算，建議到 Windows 設定同步時間。` });
      }
      pushAll();
    },
    autoDemo: (v) => {
      autoDemo = v;
    },
    fastForward(sec) {
      const d = sec * SEC;
      for (const a of accounts) if (a.expiresAtMs != null) a.expiresAtMs -= d;
      for (const j of jobs) {
        j.fireAtMs -= d;
        if (j.nextRetryAtMs != null) j.nextRetryAtMs -= d;
      }
      for (const c of campaignsAll()) {
        if (c.startMs != null) c.startMs -= d;
        if (c.endMs != null) c.endMs -= d;
      }
      pushAll();
    },
    armDemo,
    setSettingsSilently(partial) {
      settings = { ...settings, ...partial };
    },
    info: () => ({ scenario: scenarioName, server: server.mode, accounts: accounts.map((a) => a.displayName), autoDemo }),
  };

  return api;
}
