import { useEffect, useMemo, useState } from 'preact/hooks';
import { Icon, StateMark } from '../icons';
import { phaseOf, sortCampaigns } from '../campaign';
import {
  addAccount,
  addCustomCampaign,
  app,
  armJob,
  cancelLogin,
  campaignIndex,
  dialog,
  errText,
  liveAccount,
  login,
  nowMs,
  relogin,
  removeAccount,
  setPref,
  settingsOf,
  toast,
  updateSettings,
} from '../store';
import { fmtDateTime, fmtDur, fmtFull, fmtHM, fromLocalInput, toLocalInput } from '../time';
import type { Campaign } from '../types';
import { Button, Checkbox, Dialog, NumberField } from '../ui';
import { RetryFields } from './RetryFields';

const close = () => (dialog.value = null);

// ── 排程抽選 ─────────────────────────────────────────────
type Mode = 'at_start' | 'at_time' | 'now';

function defaultMode(c: Campaign | undefined, now: number): Mode {
  if (!c) return 'at_start';
  const p = phaseOf(c, now);
  if (p === 'upcoming') return 'at_start';
  return 'now';
}

export function ArmDialog({ campaignKey }: { campaignKey?: string }) {
  const s = app.value!;
  const now = nowMs.value;
  const options = useMemo(() => {
    const list = sortCampaigns(s.campaigns.filter((c) => phaseOf(c, now) !== 'ended' || c.key === campaignKey), now);
    return list;
  }, [s.campaigns.length, campaignKey]);

  const [key, setKey] = useState<string>(campaignKey ?? options[0]?.key ?? '');
  const camp = campaignIndex.get(key) ?? options.find((c) => c.key === key);
  const [mode, setMode] = useState<Mode>(defaultMode(camp, now));
  const [timeStr, setTimeStr] = useState(() => toLocalInput(Math.ceil((now + 10 * 60_000) / 60_000) * 60_000));
  const live = s.accounts.map((a) => liveAccount(a, now, s.settings.expiryWarnMin));
  const [picked, setPicked] = useState<Set<string>>(() => new Set(live.filter((a) => a.live !== 'needs_login').map((a) => a.id)));
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const phase = camp ? phaseOf(camp, now) : 'unknown';
  const ended = phase === 'ended';
  const startPassed = camp?.startMs != null && camp.startMs <= now;
  const canAtStart = camp?.startMs != null && !startPassed;

  // 目前選到的模式不可用時退回
  useEffect(() => {
    if (mode === 'at_start' && !canAtStart) setMode(startPassed ? 'now' : 'at_time');
  }, [key]);

  const pickedTime = fromLocalInput(timeStr);
  let fireAt: number | null = null;
  let timeError: string | null = null;
  if (mode === 'now') fireAt = now;
  else if (mode === 'at_start') fireAt = camp?.startMs ?? null;
  else {
    fireAt = pickedTime;
    if (pickedTime == null) timeError = '請輸入完整的日期與時間';
    else if (pickedTime <= now) timeError = '指定時間已經過了';
    else if (camp?.endMs != null && pickedTime >= camp.endMs) timeError = `指定時間晚於活動結束時間（${fmtFull(camp.endMs)}）`;
  }

  const accountNote = (a: ReturnType<typeof liveAccount>): { text: string; tone: 'warn' | 'bad' } | null => {
    if (mode === 'now') {
      return a.live === 'needs_login' ? { text: '授權已過期，立即抽選前要先重新登入', tone: 'bad' } : null;
    }
    if (fireAt == null) return null;
    const covered = a.expiresAtMs != null && a.expiresAtMs >= fireAt + 60_000;
    if (covered) return null;
    const after = fireAt + 60_000 - 3_600_000;
    return {
      text: `授權會在抽選開始前過期，${after <= now ? '請現在重新登入' : `請在 ${fmtHM(after)} 之後重新登入`}`,
      tone: 'warn',
    };
  };

  const chosen = live.filter((a) => picked.has(a.id) && !(mode === 'now' && a.live === 'needs_login'));
  const canSubmit = !!camp && !ended && chosen.length > 0 && !timeError && fireAt != null && !busy;
  const st = settingsOf();

  const submit = async () => {
    if (!camp || !canSubmit) return;
    setBusy(true);
    setErr(null);
    try {
      const jobs = await armJob({ campaignKey: camp.key, accountIds: chosen.map((a) => a.id), mode, fireAtMs: mode === 'at_time' ? fireAt ?? undefined : undefined });
      toast('ok', mode === 'now' ? `已開始抽選（${jobs.length} 個帳號）` : `已建立 ${jobs.length} 項排程`);
      setPref('tab', 'jobs');
      close();
    } catch (e) {
      setErr(errText(e));
      setBusy(false);
    }
  };

  return (
    <Dialog
      title="抽選"
      onClose={close}
      width={560}
      locked={busy}
      footer={
        <>
          <Button onClick={close} disabled={busy}>
            取消
          </Button>
          <Button kind="primary" onClick={() => void submit()} disabled={!canSubmit} busy={busy} data-autofocus>
            {mode === 'now' ? '立即抽選' : '建立排程'}
          </Button>
        </>
      }
    >
      <div class="form">
        <div class="frow">
          <label class="flabel" for="arm-camp">
            活動
          </label>
          <div class="fctl">
            <div class="select-wrap select-block">
              <select
                id="arm-camp"
                value={key}
                onChange={(e) => {
                  const k = (e.currentTarget as HTMLSelectElement).value;
                  setKey(k);
                  setMode(defaultMode(campaignIndex.get(k), now));
                }}
              >
                {options.length === 0 && <option value="">沒有可抽選的活動</option>}
                {options.map((c) => (
                  <option key={c.key} value={c.key}>
                    {[c.startMs != null ? fmtDateTime(c.startMs, now) : '', c.store, c.product || c.title].filter(Boolean).join('  ')}
                  </option>
                ))}
              </select>
              <Icon name="chevronDown" size={14} />
            </div>
            {camp && (
              <div class="fhint">
                {camp.startMs != null ? `開始 ${fmtFull(camp.startMs)}` : '未提供開始時間'}
                {camp.endMs != null ? `　結束 ${fmtFull(camp.endMs)}` : ''}
              </div>
            )}
            {ended && camp?.endMs != null && (
              <div class="ferr" role="alert">
                活動已於 {fmtFull(camp.endMs)} 結束，無法抽選。
              </div>
            )}
          </div>
        </div>

        <fieldset class="frow" disabled={ended}>
          <legend class="flabel">時間</legend>
          <div class="fctl radios">
            <label class={`radio${!canAtStart ? ' is-disabled' : ''}`}>
              <input type="radio" name="arm-mode" checked={mode === 'at_start'} disabled={!canAtStart} onChange={() => setMode('at_start')} />
              <span>
                活動開始時
                <em>{camp?.startMs == null ? '（這個活動沒有開始時間）' : startPassed ? '（已經開始）' : `（${fmtFull(camp.startMs)}）`}</em>
              </span>
            </label>
            <label class="radio">
              <input type="radio" name="arm-mode" checked={mode === 'at_time'} onChange={() => setMode('at_time')} />
              <span>指定時間</span>
              <input class="dt" type="datetime-local" step="1" value={timeStr} aria-label="指定抽選時間" disabled={mode !== 'at_time'} onInput={(e) => setTimeStr((e.currentTarget as HTMLInputElement).value)} />
            </label>
            {mode === 'at_time' && timeError && (
              <div class="ferr" role="alert">
                {timeError}
              </div>
            )}
            <label class="radio">
              <input type="radio" name="arm-mode" checked={mode === 'now'} onChange={() => setMode('now')} />
              <span>
                立即抽選
                <em>（現在就送出，不等開始時間）</em>
              </span>
            </label>
          </div>
        </fieldset>

        <fieldset class="frow" disabled={ended}>
          <legend class="flabel">帳號</legend>
          <div class="fctl">
            {live.length === 0 && <div class="fhint">還沒有帳號，請先在左側新增。</div>}
            <ul class="pick-list">
              {live.map((a) => {
                const note = accountNote(a);
                const blocked = mode === 'now' && a.live === 'needs_login';
                return (
                  <li key={a.id} class="pick">
                    <Checkbox
                      checked={picked.has(a.id) && !blocked}
                      disabled={blocked}
                      onChange={(v) =>
                        setPicked((prev) => {
                          const n = new Set(prev);
                          if (v) n.add(a.id);
                          else n.delete(a.id);
                          return n;
                        })
                      }
                    >
                      <span class="pick-name">{a.displayName}</span>
                      <span class={`pick-state st-${a.live}`}>
                        <StateMark state={a.live} size={11} />
                        {a.live === 'needs_login' ? (a.expiresAtMs != null ? '授權已過期' : '尚未登入') : `授權剩餘 ${fmtDur((a.remainingMs ?? 0) / 1000)}`}
                      </span>
                    </Checkbox>
                    {note && (
                      <div class={`pick-note pick-${note.tone}`}>
                        <span>{note.text}</span>
                        <Button size="sm" onClick={() => void relogin(a.id)}>
                          重新登入
                        </Button>
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          </div>
        </fieldset>

        {mode !== 'now' && live.some((a) => picked.has(a.id) && accountNote(a)) && (
          <p class="fhint warn-hint">仍可建立排程。登入前這些帳號的任務會等待；開火前 {st.reloginLeadMin} 分鐘提醒，開火前 90 秒仍沒有有效授權就略過並通知。</p>
        )}
        <div class="summary" role="note">
          {mode === 'now' ? (
            <p>會立即對 {chosen.length} 個帳號開始抽選；同一帳號的多個活動依序進行，不同帳號同時進行（上限 5 個）。</p>
          ) : (
            <p>
              第一次請求會在 {fireAt != null ? fmtFull(fireAt) : '—'} 送出（以校正後的時間計）。開火前 90 秒預檢授權與活動；開火前 {st.reloginLeadMin} 分鐘提醒需要重新登入的帳號。
            </p>
          )}
          <p>
            {st.retryEnabled ? `遇到 503 或網路錯誤時每 ${st.retryIntervalSec} 秒重試，最多嘗試 ${st.retryMaxAttempts} 次（含第一次）。` : '自動重試已關閉，遇到 503 只記錄失敗。'}
            授權到期會暫停，重新登入後自動接續。
          </p>
        </div>
        {err && (
          <div class="ferr" role="alert">
            {err}
          </div>
        )}
      </div>
    </Dialog>
  );
}

// ── 貼上連結新增 ──────────────────────────────────────────
export function AddCampaignDialog() {
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [added, setAdded] = useState<Campaign | null>(null);

  const submit = async () => {
    if (!text.trim() || busy) return;
    setBusy(true);
    setErr(null);
    try {
      setAdded(await addCustomCampaign(text.trim()));
    } catch (e) {
      setErr(errText(e));
    }
    setBusy(false);
  };

  return (
    <Dialog
      title="貼上連結新增活動"
      onClose={close}
      width={520}
      locked={busy}
      footer={
        added ? (
          <>
            <Button onClick={close}>完成</Button>
            <Button kind="primary" icon="calendar" onClick={() => (dialog.value = { kind: 'arm', campaignKey: added.key })}>
              抽選…
            </Button>
          </>
        ) : (
          <>
            <Button onClick={close} disabled={busy}>
              取消
            </Button>
            <Button kind="primary" onClick={() => void submit()} disabled={!text.trim()} busy={busy}>
              {busy ? '解析中' : '新增'}
            </Button>
          </>
        )
      }
    >
      {added ? (
        <div class="form">
          <p class="ok-line">
            <Icon name="check" size={16} /> 已加入活動
          </p>
          <dl class="kv">
            <dt>名稱</dt>
            <dd>{added.title}</dd>
            <dt>活動編號</dt>
            <dd class="mono">{added.key}</dd>
          </dl>
        </div>
      ) : (
        <form
          class="form"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <div class="frow">
            <label class="flabel" for="add-url">
              連結或編號
            </label>
            <div class="fctl">
              <input id="add-url" class="textin" type="text" autocomplete="off" spellcheck={false} placeholder="https://lin.ee/xxxxxxx" value={text} onInput={(e) => setText((e.currentTarget as HTMLInputElement).value)} />
              <div class="fhint">接受三種格式：lin.ee 短網址、liff.line.me/…/c/編號 連結、或 20–40 位英數的活動編號。短網址會連線解析轉址。</div>
              {err && (
                <div class="ferr" role="alert">
                  {err}
                </div>
              )}
            </div>
          </div>
        </form>
      )}
    </Dialog>
  );
}

// ── 設定 ─────────────────────────────────────────────────
export function SettingsDialog() {
  const s = settingsOf();
  return (
    <Dialog
      title="設定"
      onClose={close}
      width={560}
      footer={
        <Button kind="primary" onClick={close} data-autofocus>
          完成
        </Button>
      }
    >
      <div class="form">
        <section class="sgroup">
          <h3>自動重試</h3>
          <div class="srow">
            <RetryFields idPrefix="dlg" />
          </div>
          <p class="fhint">
            重試條件：HTTP 503、502、504、連線逾時與網路錯誤。401 不重試（改走重新登入）；400、403、404 直接終止並顯示原始回應。最多嘗試 {s.retryMaxAttempts} 次（含第一次），用盡就停止並通知。
          </p>
        </section>

        <section class="sgroup">
          <h3>授權提醒</h3>
          <div class="srow">
            <label class="field-inline" for="set-warn">
              授權剩餘不到
              <NumberField id="set-warn" aria-label="授權即將到期提醒門檻（分鐘）" value={s.expiryWarnMin} min={1} max={50} width={52} onCommit={(n) => void updateSettings({ expiryWarnMin: n })} />
              分鐘時提醒重新登入
            </label>
          </div>
          <div class="srow">
            <label class="field-inline" for="set-lead">
              定時抽選開始前
              <NumberField id="set-lead" aria-label="定時抽選前提醒重新登入（分鐘）" value={s.reloginLeadMin} min={1} max={55} width={52} onCommit={(n) => void updateSettings({ reloginLeadMin: n })} />
              分鐘，提醒授權不足的帳號重新登入
            </label>
          </div>
          <p class="fhint">LINE 授權（id_token）只有 1 小時，v1 不做靜默續期。重新登入必須是同一個 LINE 帳號，否則會被拒絕。</p>
        </section>

        <section class="sgroup">
          <h3>通知</h3>
          <div class="srow">
            <Checkbox checked={s.notificationsEnabled} onChange={(v) => void updateSettings({ notificationsEnabled: v })}>
              使用 Windows 系統通知（授權即將到期、已過期、略過、放棄）
            </Checkbox>
          </div>
        </section>
        <p class="fhint">變更會立即儲存。</p>
      </div>
    </Dialog>
  );
}

// ── 登入進行中 ───────────────────────────────────────────
export function LoginDialog() {
  const l = login.value;
  if (!l) return null;
  const isRelogin = !!l.accountId;
  const phase = l.phase;
  const failed = phase === 'fail' || phase === 'sub_mismatch';
  const running = phase === 'opened' || phase === 'exchanging';
  const step = phase === 'opened' ? 2 : phase === 'exchanging' ? 3 : phase === 'ok' ? 4 : 2;
  const title = isRelogin ? `重新登入「${l.accountName ?? ''}」` : '新增 LINE 帳號';

  return (
    <Dialog
      title={title}
      onClose={() => void cancelLogin()}
      width={500}
      closeLabel={running ? '取消登入' : '關閉'}
      footer={
        running ? (
          <Button onClick={() => void cancelLogin()} data-autofocus>
            取消登入
          </Button>
        ) : phase === 'ok' ? (
          <Button kind="primary" onClick={() => (login.value = null)} data-autofocus>
            完成
          </Button>
        ) : (
          <>
            <Button onClick={() => (login.value = null)}>關閉</Button>
            <Button
              kind="primary"
              data-autofocus
              onClick={() => {
                login.value = null;
                void (isRelogin && l.accountId ? relogin(l.accountId) : addAccount());
              }}
            >
              重新開啟登入視窗
            </Button>
          </>
        )
      }
    >
      <ol class="loginsteps">
        <li class={step > 1 ? 'is-done' : 'is-now'}>
          <b>開啟 LINE 登入視窗</b>
        </li>
        <li class={step > 2 ? 'is-done' : step === 2 ? (failed ? 'is-fail' : 'is-now') : ''}>
          <b>在登入視窗完成登入</b>
          <span>用手機掃 QR，或輸入 Email 與密碼。LINE 若要求在手機輸入 4 位數驗證碼，照畫面操作。最後按「許可」。</span>
        </li>
        <li class={step > 3 ? 'is-done' : step === 3 ? 'is-now' : ''}>
          <b>取得授權</b>
          <span>換取憑證後保存到本機（Windows DPAPI 加密）。</span>
        </li>
      </ol>
      {failed && (
        <div class="ferr ferr-block" role="alert">
          {l.message ?? '登入沒有完成。'}
        </div>
      )}
      {phase === 'ok' && (
        <p class="ok-line">
          <Icon name="check" size={16} /> 已登入{l.accountName ? `「${l.accountName}」` : ''}
        </p>
      )}
      <p class="fhint">帳號與密碼只輸入在 LINE 的網頁。本程式不讀取、不記錄你輸入的內容。{isRelogin ? '必須登入同一個 LINE 帳號，登入成功後暫停中的抽選會自動接續。' : ''}</p>
    </Dialog>
  );
}

// ── 移除帳號 ─────────────────────────────────────────────
export function RemoveAccountDialog({ accountId }: { accountId: string }) {
  const s = app.value!;
  const acc = s.accounts.find((a) => a.id === accountId);
  const jobs = s.jobs.filter((j) => j.accountId === accountId && ['waiting', 'waiting_login', 'preflight', 'drawing', 'retry_wait', 'paused_login'].includes(j.state));
  if (!acc) return null;
  return (
    <Dialog
      title={`移除「${acc.displayName}」？`}
      onClose={close}
      width={460}
      footer={
        <>
          <Button onClick={close} data-autofocus>
            取消
          </Button>
          <Button
            kind="danger"
            icon="trash"
            onClick={() => {
              close();
              void removeAccount(accountId);
            }}
          >
            移除帳號
          </Button>
        </>
      }
    >
      <p class="plain">會刪除這個帳號在本機的登入資料（授權與瀏覽器資料夾）{jobs.length > 0 ? `，並取消 ${jobs.length} 項尚未完成的排程` : ''}。已有的抽選結果會保留。</p>
      <p class="fhint">LINE 帳號本身不受影響。之後要再使用，需要重新登入。</p>
    </Dialog>
  );
}
