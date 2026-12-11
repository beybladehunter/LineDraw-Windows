import { useState } from 'preact/hooks';
import { Icon } from '../icons';
import { app, dismissNotice, dismissed, liveAccount, notices, nowMs, relogin } from '../store';
import type { LiveAccount } from '../store';
import { JOB_NEEDS_LOGIN } from '../labels';
import { fmtDur, fmtHM } from '../time';
import { Button, IconButton } from '../ui';

interface Banner {
  id: string;
  tone: 'bad' | 'warn' | 'info';
  text: string;
  accountId?: string;
  dismissable: boolean;
}

function build(): Banner[] {
  const s = app.value;
  if (!s) return [];
  const now = nowMs.value;
  const out: Banner[] = [];
  const live = s.accounts.map((a) => liveAccount(a, now, s.settings.expiryWarnMin));
  const pendingJobs = (a: LiveAccount) => s.jobs.filter((j) => j.accountId === a.id && JOB_NEEDS_LOGIN.includes(j.state) && j.state !== 'skipped_needs_login').length;

  // 已過期優先，其次即將到期
  for (const a of live.filter((x) => x.live === 'needs_login' && x.expiresAtMs != null)) {
    const n = pendingJobs(a);
    out.push({
      id: `expired:${a.id}:${a.expiresAtMs}`,
      tone: 'bad',
      accountId: a.id,
      dismissable: false,
      text: `「${a.displayName}」授權已過期（${fmtHM(a.expiresAtMs!)}）。${n > 0 ? `${n} 項排程在等重新登入，登入後會自動接續。` : '重新登入後才能抽選。'}`,
    });
  }
  for (const a of live.filter((x) => x.live === 'expiring')) {
    out.push({
      id: `expiring:${a.id}:${a.expiresAtMs}`,
      tone: 'warn',
      accountId: a.id,
      dismissable: false,
      text: `「${a.displayName}」授權剩餘 ${fmtDur((a.remainingMs ?? 0) / 1000)}。到期後該帳號的抽選會暫停，重新登入後自動接續。`,
    });
  }
  for (const n of notices.value) {
    if (dismissed.value.has(n.id)) continue;
    if (n.kind === 'token_expired' || n.kind === 'token_expiring') continue; // 已由上面的即時狀態涵蓋
    if (n.kind === 'relogin_needed' && n.accountId) {
      const a = live.find((x) => x.id === n.accountId);
      if (a && a.live === 'active') continue; // 已經重新登入
    }
    out.push({
      id: n.id,
      tone: n.kind === 'gave_up' ? 'bad' : n.kind === 'clock_skew' ? 'warn' : 'warn',
      accountId: n.kind === 'relogin_needed' ? n.accountId : undefined,
      dismissable: true,
      text: n.message,
    });
  }
  return out;
}

const MAX_SHOWN = 3;

export function Banners() {
  const [open, setOpen] = useState(false);
  const all = build().filter((b) => !b.dismissable || !dismissed.value.has(b.id));
  if (!all.length) return null;
  const shown = open ? all : all.slice(0, MAX_SHOWN);
  const hidden = all.length - shown.length;
  return (
    <section class="banners" aria-label="提醒">
      {shown.map((b) => (
        <div key={b.id} class={`banner banner-${b.tone}`} role={b.tone === 'bad' ? 'alert' : 'status'}>
          <Icon name={b.tone === 'bad' ? 'xcircle' : 'alert'} size={16} class="banner-icon" />
          <span class="banner-text">{b.text}</span>
          {b.accountId && (
            <Button size="sm" kind={b.tone === 'bad' ? 'primary' : 'default'} icon="login" onClick={() => void relogin(b.accountId!)}>
              重新登入
            </Button>
          )}
          {b.dismissable && <IconButton icon="close" label="關閉這則提醒" size={14} onClick={() => dismissNotice(b.id)} />}
        </div>
      ))}
      {hidden > 0 && (
        <button type="button" class="banner-more" onClick={() => setOpen(true)}>
          另有 {hidden} 則提醒，展開
        </button>
      )}
      {open && all.length > MAX_SHOWN && (
        <button type="button" class="banner-more" onClick={() => setOpen(false)}>
          收合
        </button>
      )}
    </section>
  );
}
