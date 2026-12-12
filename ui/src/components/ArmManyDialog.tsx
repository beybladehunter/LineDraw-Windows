import { useMemo, useState } from 'preact/hooks';
import { StateMark } from '../icons';
import { phaseOf, sortCampaigns } from '../campaign';
import { app, armMany, campaignIndex, campaignTitle, clearSelection, dialog, liveAccount, nowMs, relogin, setPref, setSelected, settingsOf, toast } from '../store';
import type { ArmManyResult } from '../store';
import { fmtDateTime, fmtDur, fmtFull, fmtHM, fromLocalInput, toLocalInput } from '../time';
import type { ArmJobRequest, Campaign } from '../types';
import { Button, Checkbox, Dialog } from '../ui';

const close = () => (dialog.value = null);

type Mode = 'at_start' | 'at_time' | 'now';

/** 授權要涵蓋開火時間再多 60 秒（與核心的 AUTH_BUFFER 一致） */
const AUTH_BUFFER_MS = 60_000;
const TOKEN_LIFE_MS = 3_600_000;

/**
 * 一次抽選多個活動：勾選的每個活動 × 勾選的每個帳號各建立一項任務。
 * 核心一次只接受一個活動，所以這裡逐一建立；單一活動失敗不會影響其他活動，結果會逐一列出。
 */
export function ArmManyDialog({ keys }: { keys: string[] }) {
  const s = app.value!;
  const now = nowMs.value;

  const camps = useMemo(() => {
    const list = keys.map((k) => campaignIndex.get(k) ?? s.campaigns.find((c) => c.key === k)).filter((c): c is Campaign => !!c && phaseOf(c, now) !== 'ended');
    return sortCampaigns(list, now);
  }, [keys.join(',')]);

  const upcoming = camps.filter((c) => c.startMs != null && c.startMs > now);
  const immediateIfAtStart = camps.length - upcoming.length;

  const [mode, setMode] = useState<Mode>(upcoming.length > 0 ? 'at_start' : 'now');
  const [timeStr, setTimeStr] = useState(() => toLocalInput(Math.ceil((now + 10 * 60_000) / 60_000) * 60_000));
  const live = s.accounts.map((a) => liveAccount(a, now, s.settings.expiryWarnMin));
  const [picked, setPicked] = useState<Set<string>>(() => new Set(live.filter((a) => a.live !== 'needs_login').map((a) => a.id)));
  const [busy, setBusy] = useState<{ done: number; total: number } | null>(null);
  const [result, setResult] = useState<ArmManyResult | null>(null);

  const pickedTime = fromLocalInput(timeStr);
  /** 這個活動實際使用的模式：「各活動開始時」遇到已開始或沒有開始時間的活動就立即抽 */
  const effMode = (c: Campaign): Mode => (mode === 'at_start' ? (c.startMs != null && c.startMs > now ? 'at_start' : 'now') : mode);

  let timeError: string | null = null;
  if (mode === 'at_time') {
    if (pickedTime == null) timeError = '請輸入完整的日期與時間';
    else if (pickedTime <= now) timeError = '指定時間已經過了';
  }
  /** 指定時間早於活動開始、或不早於活動結束的活動，核心會拒絕 */
  const skipAtTime =
    mode === 'at_time' && pickedTime != null ? camps.filter((c) => (c.startMs != null && pickedTime < c.startMs) || (c.endMs != null && pickedTime >= c.endMs)).length : 0;

  const fires: number[] = camps.filter((c) => effMode(c) !== 'now').flatMap((c) => (mode === 'at_time' ? (pickedTime != null ? [pickedTime] : []) : c.startMs != null ? [c.startMs] : []));
  const nowCount = camps.filter((c) => effMode(c) === 'now').length;

  const noteOf = (a: ReturnType<typeof liveAccount>): { text: string; tone: 'warn' | 'bad' } | null => {
    if (a.live === 'needs_login' && nowCount > 0) {
      return { text: mode === 'now' ? '授權已過期，立即抽選前要先重新登入' : `授權已過期，不會參與立即抽選的 ${nowCount} 項`, tone: 'bad' };
    }
    if (fires.length === 0) return null;
    const uncovered = fires.filter((f) => !(a.expiresAtMs != null && a.expiresAtMs >= f + AUTH_BUFFER_MS));
    if (uncovered.length === 0) return null;
    const first = Math.min(...uncovered);
    const after = first + AUTH_BUFFER_MS - TOKEN_LIFE_MS;
    const covered = fires.length - uncovered.length;
    return {
      text: `授權只涵蓋 ${covered}/${fires.length} 個排程時間，${after <= now ? '請現在' : `請在 ${fmtHM(after)} 後`}重新登入`,
      tone: 'warn',
    };
  };

  const chosen = live.filter((a) => picked.has(a.id));
  const buildReqs = (): ArmJobRequest[] =>
    camps.flatMap((c) => {
      const m = effMode(c);
      const ids = chosen.filter((a) => m !== 'now' || a.live !== 'needs_login').map((a) => a.id);
      if (ids.length === 0) return [];
      return [{ campaignKey: c.key, accountIds: ids, mode: m, fireAtMs: m === 'at_time' ? pickedTime ?? undefined : undefined }];
    });
  const reqs = buildReqs();
  const taskCount = reqs.reduce((n, r) => n + r.accountIds.length, 0);
  const noAccountCampaigns = camps.length - reqs.length;
  const canSubmit = camps.length > 0 && reqs.length > 0 && !timeError && !busy;
  const st = settingsOf();

  const submit = async () => {
    if (!canSubmit) return;
    const plan = buildReqs();
    setBusy({ done: 0, total: plan.length });
    try {
      const res = await armMany(plan, (done, total) => setBusy({ done, total }));
      if (res.failed.length === 0) {
        toast('ok', `已建立 ${res.created.length} 項任務（${plan.length} 個活動）`);
        setPref('tab', 'jobs');
        clearSelection();
        close();
      } else {
        // 失敗的活動維持勾選，方便修正後再抽一次
        setSelected(res.failed.map((f) => f.campaignKey));
        if (res.created.length > 0) setPref('tab', 'jobs');
        setResult(res);
        setBusy(null);
      }
    } catch (e) {
      toast('error', `建立任務失敗：${e instanceof Error ? e.message : String(e)}`);
      setBusy(null);
    }
  };

  if (result) {
    return (
      <Dialog
        title="批次抽選結果"
        onClose={close}
        width={560}
        footer={
          <Button kind="primary" onClick={close} data-autofocus>
            關閉
          </Button>
        }
      >
        <div class="form">
          <p class="many-sum">
            已建立 <b>{result.created.length}</b> 項任務；<b>{result.failed.length}</b> 個活動沒有建立：
          </p>
          <ul class="many-fails">
            {result.failed.map((f) => (
              <li key={f.campaignKey}>
                <div class="many-name">{campaignTitle(f.campaignKey)}</div>
                <div class="ferr">{f.message}</div>
              </li>
            ))}
          </ul>
          <p class="fhint">沒有建立的活動仍保持勾選，處理後可以再抽一次。成功建立的任務請到「抽選任務」查看進度。</p>
        </div>
      </Dialog>
    );
  }

  return (
    <Dialog
      title={`抽選已選活動（${camps.length}）`}
      onClose={close}
      width={600}
      locked={!!busy}
      footer={
        <>
          <Button onClick={close} disabled={!!busy}>
            取消
          </Button>
          <Button kind="primary" onClick={() => void submit()} disabled={!canSubmit} busy={!!busy} data-autofocus>
            {busy ? `建立中 ${busy.done} / ${busy.total}` : mode === 'now' ? `立即抽選 ${taskCount} 項` : `建立 ${taskCount} 項任務`}
          </Button>
        </>
      }
    >
      <div class="form">
        <div class="frow">
          <div class="flabel">活動</div>
          <div class="fctl">
            {camps.length === 0 ? (
              <div class="ferr" role="alert">
                選取的活動都已結束或不存在，沒有可以抽選的。
              </div>
            ) : (
              <ul class="many-list" aria-label="已選活動">
                {camps.map((c) => (
                  <li key={c.key}>
                    <span class="many-name" title={c.title}>
                      {c.product || c.title}
                    </span>
                    <span class="many-sub">
                      {[c.city, c.store].filter(Boolean).join(' · ')}
                      {c.startMs != null && c.startMs > now ? `　開始 ${fmtDateTime(c.startMs, now)}` : '　進行中'}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>

        <fieldset class="frow" disabled={camps.length === 0}>
          <legend class="flabel">時間</legend>
          <div class="fctl radios">
            <label class={`radio${upcoming.length === 0 ? ' is-disabled' : ''}`}>
              <input type="radio" name="many-mode" checked={mode === 'at_start'} disabled={upcoming.length === 0} onChange={() => setMode('at_start')} />
              <span>
                各活動開始時
                <em>{upcoming.length === 0 ? '（沒有尚未開始的活動）' : `（${upcoming.length} 項在各自的開始時間抽；${immediateIfAtStart} 項已開始或沒有開始時間，會立即抽）`}</em>
              </span>
            </label>
            <label class="radio">
              <input type="radio" name="many-mode" checked={mode === 'at_time'} onChange={() => setMode('at_time')} />
              <span>指定時間</span>
              <input class="dt" type="datetime-local" step="1" value={timeStr} aria-label="指定抽選時間" disabled={mode !== 'at_time'} onInput={(e) => setTimeStr((e.currentTarget as HTMLInputElement).value)} />
            </label>
            {mode === 'at_time' && timeError && (
              <div class="ferr" role="alert">
                {timeError}
              </div>
            )}
            {mode === 'at_time' && !timeError && skipAtTime > 0 && (
              <div class="ferr" role="alert">
                有 {skipAtTime} 個活動的開始時間晚於這個時間、或已在這個時間之前結束，這些活動會建立失敗。
              </div>
            )}
            <label class="radio">
              <input type="radio" name="many-mode" checked={mode === 'now'} onChange={() => setMode('now')} />
              <span>
                立即抽選
                <em>（全部現在就送出，不等開始時間）</em>
              </span>
            </label>
          </div>
        </fieldset>

        <fieldset class="frow" disabled={camps.length === 0}>
          <legend class="flabel">帳號</legend>
          <div class="fctl">
            {live.length === 0 && <div class="fhint">還沒有帳號，請先在左側新增。</div>}
            <ul class="pick-list">
              {live.map((a) => {
                const note = noteOf(a);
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

        <div class="summary" role="note">
          <p>
            {camps.length} 個活動 × {chosen.length} 個帳號，共 <b>{taskCount}</b> 項任務。同一帳號的多個活動依序進行，不同帳號同時進行（上限 5 個）。
            {mode === 'at_start' && upcoming.length > 0 ? `　排程的活動第一次請求在開始後 0.5 秒送出。` : ''}
            {mode === 'at_time' && pickedTime != null && !timeError ? `　第一次請求在 ${fmtFull(pickedTime)} 之後 0.5 秒送出。` : ''}
          </p>
          {noAccountCampaigns > 0 && <p class="warn-hint">有 {noAccountCampaigns} 個活動沒有可用授權的帳號，不會建立任務。</p>}
          <p>
            {st.retryEnabled ? `遇到 503 或網路錯誤時每 ${st.retryIntervalSec} 秒重試，最多嘗試 ${st.retryMaxAttempts} 次（含第一次）。` : '自動重試已關閉，遇到 503 只記錄失敗。'}
            授權到期會暫停，重新登入後自動接續。
          </p>
        </div>
      </div>
    </Dialog>
  );
}
