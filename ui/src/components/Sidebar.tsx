import { Icon, StateMark } from '../icons';
import { JOB_ACTIVE } from '../labels';
import { addAccount, app, dialog, liveAccount, login, nowMs, relogin } from '../store';
import type { LiveAccount } from '../store';
import { fmtDur, fmtHM } from '../time';
import { Button, MenuButton } from '../ui';

function initial(name: string): string {
  const ch = Array.from(name.trim())[0] ?? '?';
  return ch.toUpperCase();
}

/** 用名字挑一個固定的中性色相（只影響頭像底色，低彩度） */
function avatarHue(name: string): number {
  let h = 0;
  for (const c of name) h = (h * 31 + c.charCodeAt(0)) % 360;
  return h;
}

function statusText(a: LiveAccount): string {
  if (a.live === 'needs_login') return a.expiresAtMs != null ? '授權已過期' : '尚未登入';
  return `授權剩餘 ${fmtDur((a.remainingMs ?? 0) / 1000)}`;
}

function AccountRow({ a }: { a: LiveAccount }) {
  const s = app.value!;
  const jobs = s.jobs.filter((j) => j.accountId === a.id && JOB_ACTIVE.includes(j.state));
  const waitingLogin = jobs.filter((j) => j.state === 'waiting_login' || j.state === 'paused_login').length;
  const pct = a.remainingMs != null ? Math.min(100, (a.remainingMs / 3_600_000) * 100) : 0;
  const busy = !!login.value && (login.value.phase === 'opened' || login.value.phase === 'exchanging');
  const meta: string[] = [];
  if (a.live === 'expiring') meta.push('即將到期');
  if (a.live === 'needs_login' && a.expiresAtMs != null) meta.push(`${fmtHM(a.expiresAtMs)} 過期`);
  if (jobs.length) meta.push(`排程 ${jobs.length} 項${waitingLogin ? `，${waitingLogin} 項等登入` : ''}`);

  return (
    <li class={`acct acct-${a.live}`} aria-label={`${a.displayName}，${statusText(a)}`}>
      <div class="avatar" style={{ '--h': String(avatarHue(a.displayName)) } as never} aria-hidden="true">
        {initial(a.displayName)}
      </div>
      <div class="acct-top">
        <div class="acct-name" title={a.displayName}>
          {a.displayName}
        </div>
        <MenuButton label={`「${a.displayName}」更多操作`} items={[{ label: '移除帳號…', danger: true, icon: 'trash', onSelect: () => (dialog.value = { kind: 'removeAccount', accountId: a.id }) }]} />
      </div>
      <div class="acct-line">
        <div class="acct-status">
          <StateMark state={a.live} />
          <span class="acct-time">{statusText(a)}</span>
        </div>
        <Button
          size="sm"
          kind={a.live === 'needs_login' ? 'primary' : 'default'}
          icon="login"
          disabled={busy}
          onClick={() => void relogin(a.id)}
          title={`重新登入「${a.displayName}」`}
        >
          重新登入
        </Button>
      </div>
      {meta.length > 0 && <div class="acct-meta">{meta.join(' · ')}</div>}
      <div class="acct-bar" aria-hidden="true">
        <i style={{ width: `${pct}%` }} />
      </div>
    </li>
  );
}

export function Sidebar() {
  const s = app.value!;
  const now = nowMs.value;
  const accounts = s.accounts.map((a) => liveAccount(a, now, s.settings.expiryWarnMin));
  const limit = s.maxAccounts ?? null;
  const full = limit != null && accounts.length >= limit;
  const busy = !!login.value && (login.value.phase === 'opened' || login.value.phase === 'exchanging');

  return (
    <aside class="sidebar" aria-label="LINE 帳號">
      <div class="pane-head">
        <h2>
          帳號 <span class="count">{accounts.length}</span>
        </h2>
        <Button size="sm" icon="plus" onClick={() => void addAccount()} disabled={full || busy} title={full ? `最多 ${limit} 個帳號` : '開啟 LINE 登入視窗新增帳號'}>
          新增帳號
        </Button>
      </div>

      {accounts.length === 0 ? (
        <div class="empty empty-side">
          <Icon name="user" size={20} />
          <p class="empty-title">還沒有登入任何 LINE 帳號</p>
          <p>
            新增帳號會開啟 LINE 官方登入頁。帳號與密碼只輸入在那個頁面，本程式不讀取、不儲存。
          </p>
          <Button kind="primary" icon="plus" onClick={() => void addAccount()} disabled={busy}>
            新增帳號
          </Button>
        </div>
      ) : (
        <ul class="acct-list">
          {accounts.map((a) => (
            <AccountRow key={a.id} a={a} />
          ))}
        </ul>
      )}

      <p class="side-note">
        LINE 授權只有 1 小時，無法自動續期。到期後需要重新登入；排程中的抽選會暫停，登入後自動接續。
      </p>
    </aside>
  );
}
