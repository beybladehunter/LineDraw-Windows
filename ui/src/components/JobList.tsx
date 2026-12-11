import { Icon } from '../icons';
import { JOB_ACTIVE, JOB_LABEL, JOB_TONE, resultInfo } from '../labels';
import { app, campaignTitle, cancelJob, dialog, nowMs, relogin } from '../store';
import { fmtClock, fmtFull, fmtHM, fmtLong } from '../time';
import type { Job } from '../types';
import { Button, Chip } from '../ui';

const ORDER: Record<string, number> = { drawing: 0, retry_wait: 1, preflight: 2, paused_login: 3, waiting_login: 4, waiting: 5 };

function sortJobs(jobs: Job[]): Job[] {
  return [...jobs].sort((a, b) => {
    const aa = JOB_ACTIVE.includes(a.state);
    const ab = JOB_ACTIVE.includes(b.state);
    if (aa !== ab) return aa ? -1 : 1;
    if (aa && ab) {
      const d = (ORDER[a.state] ?? 9) - (ORDER[b.state] ?? 9);
      return d !== 0 ? d : a.fireAtMs - b.fireAtMs;
    }
    return b.fireAtMs - a.fireAtMs;
  });
}

function Detail({ j, now }: { j: Job; now: number }) {
  const attempts = `${j.attempt}/${j.maxAttempts}`;
  switch (j.state) {
    case 'waiting': {
      const sec = (j.fireAtMs - now) / 1000;
      return (
        <>
          開火 {fmtClock(j.fireAtMs)}
          <span class="num-tab"> · {sec > 0 ? `倒數 ${fmtLong(sec)}` : '即將開火'}</span>
        </>
      );
    }
    case 'waiting_login': {
      const after = j.reloginAfterMs ?? j.fireAtMs + 60_000 - 3_600_000;
      return (
        <span class="detail-attn">
          開火 {fmtClock(j.fireAtMs)}。授權會在開火前過期，{after <= now ? '請現在重新登入' : `請在 ${fmtHM(after)} 之後重新登入`}
        </span>
      );
    }
    case 'preflight':
      return <>預檢中：確認授權與活動狀態（開火 {fmtClock(j.fireAtMs)}）</>;
    case 'drawing':
      return <>第 {Math.max(1, j.attempt)}/{j.maxAttempts} 次送出中…</>;
    case 'retry_wait': {
      const sec = j.nextRetryAtMs != null ? Math.max(0, (j.nextRetryAtMs - now) / 1000) : 0;
      return (
        <span class="num-tab">
          已嘗試 {attempts} · <b>{Math.ceil(sec)} 秒</b>後重試
        </span>
      );
    }
    case 'paused_login':
      return <span class="detail-attn">授權已過期，停在 {attempts} 次；重新登入後自動接續</span>;
    case 'done': {
      const r = resultInfo(j.result);
      return (
        <>
          {r ? <Chip tone={r.tone}>{r.text}</Chip> : null} <span class="muted">{r?.already ? '沒有送出請求' : `嘗試 ${j.attempt} 次`}</span>
        </>
      );
    }
    case 'gave_up':
      return <span class="detail-bad">{j.message || `嘗試 ${attempts} 次後停止，沒有取得結果`}</span>;
    case 'skipped_needs_login':
      return <span class="detail-bad">{j.message || `開火前沒有有效授權，已略過（${fmtClock(j.fireAtMs)}）`}</span>;
    case 'cancelled':
      return <span class="muted">已取消</span>;
  }
}

export function JobList({ showHead = true }: { showHead?: boolean }) {
  const s = app.value!;
  const now = nowMs.value;
  const jobs = sortJobs(s.jobs);
  const active = jobs.filter((j) => JOB_ACTIVE.includes(j.state)).length;

  if (jobs.length === 0) {
    return (
      <div class="jobs">
        <div class="empty empty-main">
          <Icon name="calendar" size={20} />
          <h3>沒有排程任務</h3>
          <p>在活動清單按「抽選…」，選擇活動開始時、指定時間或立即抽選。排程會保存，重新開啟程式後恢復。</p>
          <div class="empty-actions">
            <Button kind="primary" icon="calendar" onClick={() => (dialog.value = { kind: 'arm' })} disabled={s.accounts.length === 0}>
              排程抽選…
            </Button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div class="jobs">
      {showHead && (
        <div class="pane-head">
          <h2>
            排程任務 <span class="count">{jobs.length}</span>
          </h2>
          <span class="muted">{active > 0 ? `${active} 項進行中或等待中` : '全部已結束'}</span>
          <div class="fill" />
        </div>
      )}
      <ul class="joblist">
        {jobs.map((j) => {
          const acc = s.accounts.find((a) => a.id === j.accountId);
          const tone = JOB_TONE[j.state];
          const cancellable = JOB_ACTIVE.includes(j.state);
          const needsLogin = j.state === 'waiting_login' || j.state === 'paused_login';
          return (
            <li key={j.id} class={`job job-${tone}${cancellable ? '' : ' is-final'}`}>
              <div class="job-state">
                <Chip tone={tone}>{JOB_LABEL[j.state]}</Chip>
              </div>
              <div class="job-main">
                <div class="job-title" title={`${campaignTitle(j.campaignKey)}（${j.campaignKey}）`}>
                  {campaignTitle(j.campaignKey)}
                </div>
                <div class="job-sub">
                  <span class="job-acct">{acc?.displayName ?? '（已移除的帳號）'}</span>
                  <span class="dot">·</span>
                  <Detail j={j} now={now} />
                </div>
                {needsLogin && acc && (
                  <div class="job-cta">
                    <Button size="sm" kind="primary" icon="login" onClick={() => void relogin(acc.id)}>
                      重新登入「{acc.displayName}」
                    </Button>
                  </div>
                )}
              </div>
              <div class="job-actions">
                {cancellable && (
                  <Button size="sm" kind="quiet" onClick={() => void cancelJob(j.id)} title={`取消這項任務（${fmtFull(j.fireAtMs)}）`}>
                    取消
                  </Button>
                )}
              </div>
              {j.state === 'retry_wait' && j.nextRetryAtMs != null && (
                <div class="job-bar" aria-hidden="true">
                  <i style={{ width: `${Math.max(0, Math.min(100, 100 - ((j.nextRetryAtMs - now) / ((s.settings.retryIntervalSec || 3) * 1000)) * 100))}%` }} />
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

