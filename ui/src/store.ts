// 全域狀態（Preact signals）＋對核心的所有呼叫。元件只讀 signal、呼叫 actions，不直接碰 ipc。
import { signal } from '@preact/signals';
import { IpcError, getIpc } from './ipc';
import type {
  Account,
  AccountStatus,
  AppState,
  ArmJobRequest,
  Campaign,
  CatalogInfo,
  Ipc,
  Job,
  LoginEvent,
  LogEntry,
  Notice,
  Settings,
  SourceInfo,
} from './types';
import { fmtFileStamp } from './time';

// ── 基本狀態 ─────────────────────────────────────────────
export const ready = signal(false);
export const bootError = signal<string | null>(null);
export const app = signal<AppState | null>(null);
export const logs = signal<LogEntry[]>([]);
export const notices = signal<Notice[]>([]);
export const dismissed = signal<ReadonlySet<string>>(new Set());
/** 校正後的「現在」（ms）。每秒更新一次，倒數元件讀它 */
export const nowMs = signal(Date.now());
export const ipcKind = signal<'tauri' | 'mock'>('mock');
/** 活動清單的搜尋字串（不持久化） */
export const campQuery = signal('');

export const DEFAULT_SOURCES: SourceInfo[] = [
  { id: 'funbox', name: 'Funbox' },
  { id: 'hunter', name: '陀螺獵人' },
];

let ipc: Ipc;
export const LOG_CAP = 2000;

/** 所有看過的活動（含其他來源、自訂），讓排程任務在切換來源後仍能顯示活動名稱 */
export const campaignIndex = new Map<string, Campaign>();

// ── 登入流程 ─────────────────────────────────────────────
export interface LoginSession {
  loginId: string;
  /** 重新登入時才有 */
  accountId?: string;
  accountName?: string;
  phase: LoginEvent['phase'];
  message?: string;
}
export const login = signal<LoginSession | null>(null);

// ── 對話框 ───────────────────────────────────────────────
export type DialogState =
  | null
  | { kind: 'arm'; campaignKey?: string }
  | { kind: 'armMany'; campaignKeys: string[] }
  | { kind: 'addCampaign' }
  | { kind: 'settings' }
  | { kind: 'removeAccount'; accountId: string }
  | { kind: 'demo' };
export const dialog = signal<DialogState>(null);

// ── 批次選取（一次抽選多個活動）──────────────────────────────
/** 勾選中的活動 key。只存 key；實際可抽的清單在使用時才和目前的活動清單對照。 */
export const selection = signal<ReadonlySet<string>>(new Set());
export function setSelected(keys: Iterable<string>) {
  selection.value = new Set(keys);
}
export function toggleSelected(key: string, on: boolean) {
  const n = new Set(selection.value);
  if (on) n.add(key);
  else n.delete(key);
  selection.value = n;
}
export function clearSelection() {
  selection.value = new Set();
}

// ── Toast ────────────────────────────────────────────────
export interface Toast {
  id: number;
  tone: 'info' | 'ok' | 'error';
  text: string;
}
export const toasts = signal<Toast[]>([]);
let toastId = 1;
export function toast(tone: Toast['tone'], text: string, ms = tone === 'error' ? 9000 : 4500) {
  const id = toastId++;
  toasts.value = [...toasts.value.slice(-3), { id, tone, text }];
  setTimeout(() => dismissToast(id), ms);
}
export function dismissToast(id: number) {
  toasts.value = toasts.value.filter((t) => t.id !== id);
}

export function errText(e: unknown): string {
  if (e instanceof IpcError) return e.message;
  if (e instanceof Error) return e.message;
  return String(e);
}

// ── 偏好（localStorage，失敗就用預設）────────────────────────
function lsGet(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function lsSet(key: string, v: string) {
  try {
    localStorage.setItem(key, v);
  } catch {
    /* 無痕／被封鎖時略過 */
  }
}
export type MainTab = 'campaigns' | 'jobs';
export const prefs = {
  tab: signal<MainTab>((lsGet('ld.tab') as MainTab) || 'campaigns'),
  campFilter: signal<string>(lsGet('ld.campFilter') || 'open'),
  logHeight: signal<number>(Number(lsGet('ld.logH')) || 0),
  logCat: signal<string>(lsGet('ld.logCat') || 'all'),
  logLevel: signal<string>(lsGet('ld.logLevel') || 'all'),
};
export function setPref<K extends keyof typeof prefs>(k: K, v: (typeof prefs)[K]['value']) {
  (prefs[k] as { value: unknown }).value = v;
  const map: Record<string, string> = { tab: 'ld.tab', campFilter: 'ld.campFilter', logHeight: 'ld.logH', logCat: 'ld.logCat', logLevel: 'ld.logLevel' };
  lsSet(map[k], String(v));
}

// ── 衍生資料 ─────────────────────────────────────────────
export const DEFAULT_SETTINGS: Settings = {
  retryEnabled: true,
  retryIntervalSec: 3,
  retryMaxAttempts: 30,
  expiryWarnMin: 10,
  reloginLeadMin: 15,
  notificationsEnabled: true,
  source: 'funbox',
};
export const settingsOf = (): Settings => app.value?.settings ?? DEFAULT_SETTINGS;
export const clockOffset = (): number => app.value?.clockOffsetMs ?? 0;

export interface LiveAccount extends Account {
  /** 依校正後時間即時算出的剩餘毫秒；無授權為 null */
  remainingMs: number | null;
  live: AccountStatus;
}
export function liveAccount(a: Account, now: number, warnMin: number): LiveAccount {
  if (a.expiresAtMs == null) return { ...a, remainingMs: null, live: 'needs_login' };
  const rem = a.expiresAtMs - now;
  const live: AccountStatus = rem <= 0 ? 'needs_login' : rem <= warnMin * 60_000 ? 'expiring' : 'active';
  return { ...a, remainingMs: Math.max(0, rem), live };
}

export function campaignTitle(key: string): string {
  const c = campaignIndex.get(key);
  if (!c) return `${key.slice(0, 8)}…`;
  return c.product || c.title || `${key.slice(0, 8)}…`;
}

// ── 套用狀態 ─────────────────────────────────────────────
function indexCampaigns(list: Campaign[]) {
  for (const c of list) campaignIndex.set(c.key, c);
}

/** 進行中的 set_settings 數量；期間不用核心回讀的設定覆蓋畫面（避免輸入到一半被舊值蓋掉） */
let settingsWrites = 0;

function applyState(s: AppState) {
  indexCampaigns(s.campaigns);
  const cur = app.value;
  app.value = settingsWrites > 0 && cur ? { ...s, settings: cur.settings } : s;
  if (s.notices?.length) mergeNotices(s.notices);
}

/** 重新讀取核心的設定（核心端可能自己改了設定，或有別的來源改動）。重抓 app_state、登入完成、視窗回到前景、定時都會呼叫。 */
export async function refreshSettings() {
  if (!ipc || settingsWrites > 0) return;
  try {
    const next = await ipc.get_settings();
    const cur = app.peek();
    if (settingsWrites > 0 || !cur || !next || typeof next !== 'object') return;
    const a = cur.settings;
    const same = (Object.keys(next) as (keyof Settings)[]).every((k) => a[k] === next[k]);
    if (!same) app.value = { ...cur, settings: { ...a, ...next } };
  } catch {
    /* 讀不到就維持目前畫面，下次再試 */
  }
}

function mergeNotices(list: Notice[]) {
  const have = new Set(notices.value.map((n) => n.id));
  const add = list.filter((n) => !have.has(n.id));
  if (add.length) notices.value = [...notices.value, ...add].slice(-20);
}

export async function reloadState() {
  try {
    applyState(await ipc.app_state());
  } catch (e) {
    toast('error', `讀取狀態失敗：${errText(e)}`);
    return;
  }
  // app_state 的 settings 若與 get_settings 不同（核心端分開維護），以 get_settings 為準
  void refreshSettings();
}

// ── 初始化 ───────────────────────────────────────────────
let logBuffer: LogEntry[] = [];
let logRaf = 0;
let logTimer = 0;
let historyLoaded = false;
function flushLogs() {
  // rAF 與 setTimeout 誰先到誰執行，另一個取消
  if (logRaf) {
    cancelAnimationFrame(logRaf);
    logRaf = 0;
  }
  if (logTimer) {
    clearTimeout(logTimer);
    logTimer = 0;
  }
  if (!historyLoaded) return; // 歷史還沒載入前先留在緩衝區，載入後一起合併（依 seq 去重）
  if (!logBuffer.length) return;
  const last = logs.value.length ? logs.value[logs.value.length - 1].seq : 0;
  const seen = new Set<number>();
  const fresh = logBuffer
    .filter((e) => e.seq > last && !seen.has(e.seq) && (seen.add(e.seq), true))
    .sort((x, y) => x.seq - y.seq);
  logBuffer = [];
  if (!fresh.length) return;
  const merged = logs.value.concat(fresh);
  logs.value = merged.length > LOG_CAP ? merged.slice(merged.length - LOG_CAP) : merged;
}
function pushLog(e: LogEntry) {
  logBuffer.push(e);
  if (logRaf || logTimer) return;
  // 視窗被遮住或最小化時 requestAnimationFrame 會暫停：同時排一個 setTimeout 當後備，
  // 隱藏時只用 setTimeout。log 事件一律先進緩衝區，不會因為 rAF 沒觸發而遺失。
  if (!document.hidden) logRaf = requestAnimationFrame(flushLogs);
  logTimer = window.setTimeout(flushLogs, document.hidden ? 250 : 120);
}
/** 視窗重新可見或取得焦點時立即補齊 */
function onWake() {
  if (document.hidden) return;
  flushLogs();
  void refreshSettings();
}

let tickTimer = 0;
let settingsPoll = 0;
function startClock() {
  const step = () => {
    const x = Date.now() + clockOffset();
    if (Math.floor(x / 1000) !== Math.floor(nowMs.peek() / 1000)) nowMs.value = x;
  };
  step();
  tickTimer = window.setInterval(step, 200);
}

export async function init() {
  try {
    ipc = await getIpc();
    ipcKind.value = ipc.kind;
    // 先掛上事件監聽，再讀歷史，避免兩者之間漏掉 log（合併時依 seq 去重）
    await Promise.all([
      ipc.on('accounts_changed', (p) => {
        if (Array.isArray(p) && app.value) app.value = { ...app.value, accounts: p };
        else void reloadState();
      }),
      ipc.on('jobs_changed', (p) => {
        if (Array.isArray(p) && app.value) app.value = { ...app.value, jobs: p };
        else void reloadState();
      }),
      ipc.on('catalog_changed', (p) => {
        const o = p as { campaigns?: Campaign[] } & CatalogInfo;
        if (o && Array.isArray(o.campaigns) && app.value) {
          indexCampaigns(o.campaigns);
          app.value = {
            ...app.value,
            campaigns: o.campaigns,
            catalog: { lastSyncMs: o.lastSyncMs, syncing: o.syncing, error: o.error ?? null },
          };
        } else void reloadState();
      }),
      ipc.on('log', (e) => pushLog(e)),
      ipc.on('login_event', (e) => onLoginEvent(e)),
      ipc.on('notice', (n) => {
        mergeNotices([n]);
        void refreshSettings();
      }),
    ]);
    const [state, history] = await Promise.all([ipc.app_state(), ipc.get_logs({ limit: LOG_CAP }).catch(() => [] as LogEntry[])]);
    applyState(state);
    logs.value = history;
    historyLoaded = true;
    flushLogs();
    nowMs.value = Date.now() + clockOffset();
    startClock();
    document.addEventListener('visibilitychange', onWake);
    window.addEventListener('focus', onWake);
    // 核心端設定被改動不一定有事件，保險起見每 30 秒（視窗可見時）對一次
    settingsPoll = window.setInterval(() => {
      if (!document.hidden) void refreshSettings();
    }, 30_000);
    ready.value = true;
  } catch (e) {
    bootError.value = errText(e);
  }
}

export function disposeClock() {
  clearInterval(tickTimer);
  clearInterval(settingsPoll);
  document.removeEventListener('visibilitychange', onWake);
  window.removeEventListener('focus', onWake);
}

// ── 登入事件 ─────────────────────────────────────────────
function onLoginEvent(e: LoginEvent) {
  const cur = login.value;
  if (!cur || cur.loginId !== e.loginId) {
    // 核心自己開的登入（例如通知上按「重新登入」）也要顯示
    if (e.phase === 'opened') {
      const acc = e.accountId ? app.value?.accounts.find((a) => a.id === e.accountId) : undefined;
      login.value = { loginId: e.loginId, accountId: e.accountId, accountName: acc?.displayName, phase: 'opened', message: e.message };
    }
    return;
  }
  if (e.phase === 'cancelled') {
    login.value = null;
    return;
  }
  login.value = { ...cur, phase: e.phase, message: e.message ?? cur.message, accountName: e.displayName ?? cur.accountName };
  if (e.phase === 'ok') {
    void reloadState(); // 內含 refreshSettings()
    setTimeout(() => {
      if (login.peek()?.loginId === e.loginId && login.peek()?.phase === 'ok') login.value = null;
    }, 1600);
  }
}

// ── 動作 ─────────────────────────────────────────────────
export async function addAccount() {
  if (login.value && (login.value.phase === 'opened' || login.value.phase === 'exchanging')) return;
  try {
    const r = await ipc.add_account_start();
    // 核心的 login_event 可能比回傳值先到，已建立的 session 不要被蓋掉
    if (login.value?.loginId !== r.loginId) login.value = { loginId: r.loginId, phase: 'opened' };
  } catch (e) {
    toast('error', `無法開啟登入視窗：${errText(e)}`);
  }
}

export async function relogin(accountId: string) {
  if (login.value && (login.value.phase === 'opened' || login.value.phase === 'exchanging')) return;
  const acc = app.value?.accounts.find((a) => a.id === accountId);
  try {
    const r = await ipc.relogin(accountId);
    if (login.value?.loginId !== r.loginId) login.value = { loginId: r.loginId, accountId, accountName: acc?.displayName, phase: 'opened' };
    else login.value = { ...login.value, accountId, accountName: acc?.displayName };
  } catch (e) {
    toast('error', `無法開啟登入視窗：${errText(e)}`);
  }
}

export async function cancelLogin() {
  const cur = login.value;
  if (!cur) return;
  if (cur.phase === 'ok' || cur.phase === 'fail' || cur.phase === 'sub_mismatch') {
    login.value = null;
    return;
  }
  try {
    await ipc.cancel_login(cur.loginId);
  } catch {
    /* 取消失敗也關掉對話框 */
  }
  login.value = null;
}

export async function removeAccount(id: string) {
  try {
    await ipc.remove_account(id);
    await reloadState();
    toast('ok', '已移除帳號');
  } catch (e) {
    toast('error', `移除失敗：${errText(e)}`);
  }
}

export async function setSource(id: string) {
  const s = app.value;
  if (!s || s.settings.source === id) return;
  app.value = { ...s, settings: { ...s.settings, source: id } };
  try {
    await ipc.set_source(id);
    await reloadState();
  } catch (e) {
    toast('error', `切換來源失敗：${errText(e)}`);
    await reloadState();
  }
}

export async function refreshCatalog() {
  const s = app.value;
  if (!s || s.catalog?.syncing) return;
  app.value = { ...s, catalog: { ...s.catalog, syncing: true } };
  try {
    await ipc.refresh_catalog();
  } catch (e) {
    toast('error', `同步失敗：${errText(e)}`);
  }
  await reloadState();
}

export async function addCustomCampaign(urlOrKey: string): Promise<Campaign> {
  const c = await ipc.add_custom_campaign(urlOrKey);
  campaignIndex.set(c.key, c);
  await reloadState();
  return c;
}

/** 移除自訂活動（含測試活動）。移除後不會再自動加回來；已建立的任務不受影響。 */
export async function removeCustomCampaign(c: Campaign) {
  try {
    await ipc.remove_custom_campaign(c.key);
    campaignIndex.delete(c.key);
    if (selection.value.has(c.key)) toggleSelected(c.key, false);
    toast('ok', `已移除「${c.title}」。要再加回來，用「貼上連結」貼上它的連結或活動編號。`);
  } catch (e) {
    toast('error', `移除失敗：${errText(e)}`);
  }
  await reloadState();
}

export async function armJob(req: ArmJobRequest): Promise<Job[]> {
  const created = await ipc.arm_job(req);
  await reloadState();
  return created;
}

export interface ArmManyResult {
  created: Job[];
  failed: { campaignKey: string; message: string }[];
}

/**
 * 一次替多個活動建立任務（每個活動各呼叫一次 arm_job，依序進行）。
 * 單一活動失敗（例如已有進行中的任務、活動已結束）不會中斷其他活動，結果逐一回報。
 */
export async function armMany(reqs: ArmJobRequest[], onProgress?: (done: number, total: number) => void): Promise<ArmManyResult> {
  const created: Job[] = [];
  const failed: ArmManyResult['failed'] = [];
  for (let i = 0; i < reqs.length; i++) {
    try {
      created.push(...(await ipc.arm_job(reqs[i])));
    } catch (e) {
      failed.push({ campaignKey: reqs[i].campaignKey, message: errText(e) });
    }
    onProgress?.(i + 1, reqs.length);
  }
  await reloadState();
  return { created, failed };
}

export async function cancelJob(id: string) {
  try {
    await ipc.cancel_job(id);
    await reloadState();
  } catch (e) {
    toast('error', `取消失敗：${errText(e)}`);
  }
}

export async function updateSettings(partial: Partial<Settings>) {
  const s = app.value;
  if (!s) return;
  app.value = { ...s, settings: { ...s.settings, ...partial } };
  settingsWrites++;
  try {
    const next = await ipc.set_settings(partial);
    if (next && typeof next === 'object' && app.value) app.value = { ...app.value, settings: { ...app.value.settings, ...next } };
  } catch (e) {
    toast('error', `儲存設定失敗：${errText(e)}`);
    settingsWrites--;
    await reloadState();
    return;
  }
  settingsWrites--;
  // 核心可能把值修正過（例如範圍夾制），寫完再對一次
  void refreshSettings();
}

export async function exportLogs() {
  try {
    const r = await ipc.export_logs();
    if (r.text != null) {
      const blob = new Blob([r.text], { type: 'text/plain;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = r.filename || `linedraw-log-${fmtFileStamp(Date.now())}.txt`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 2000);
      toast('ok', '已匯出記錄（token 與授權碼已遮罩）');
    } else if (r.path) {
      toast('ok', `已匯出（已遮罩）：${r.path}`, 9000);
    } else {
      toast('info', '核心沒有回傳匯出結果');
    }
  } catch (e) {
    toast('error', `匯出失敗：${errText(e)}`);
  }
}

export function dismissNotice(id: string) {
  const next = new Set(dismissed.value);
  next.add(id);
  dismissed.value = next;
}

export const sourcesOf = (): SourceInfo[] => app.value?.sources?.length ? app.value.sources : DEFAULT_SOURCES;
