import { Icon } from '../icons';
import { FILTERS, matchesQuery, passesFilter, phaseOf, sortCampaigns } from '../campaign';
import { myStatusLabel } from '../labels';
import { app, campQuery, dialog, nowMs, prefs, refreshCatalog, setPref } from '../store';
import { fmtDateTime, fmtHM, fmtLong } from '../time';
import type { Campaign } from '../types';
import { Button, Chip } from '../ui';

function PhaseCell({ c, now }: { c: Campaign; now: number }) {
  const p = phaseOf(c, now);
  if (p === 'upcoming') {
    const sec = ((c.startMs ?? now) - now) / 1000;
    return (
      <>
        <Chip tone="wait">尚未開始</Chip>
        <div class="sub num-tab">{sec < 86400 ? `${fmtLong(sec)} 後` : ''}</div>
      </>
    );
  }
  if (p === 'open') {
    const sec = c.endMs != null ? (c.endMs - now) / 1000 : null;
    return (
      <>
        <Chip tone="ok">進行中</Chip>
        <div class="sub num-tab">{sec != null && sec < 86400 ? `剩 ${fmtLong(sec)}` : ''}</div>
      </>
    );
  }
  if (p === 'ended') return <Chip tone="mute">已結束</Chip>;
  return <Chip tone="mute">自訂</Chip>;
}

function ResultCell({ c }: { c: Campaign }) {
  const s = c.myStatus;
  if (!s) return <span class="muted">—</span>;
  const tone = s === 'won' ? 'ok' : s === 'review' ? 'info' : 'mute';
  return <Chip tone={tone}>{myStatusLabel(s)}</Chip>;
}

export function CampaignControls({ showCount }: { showCount?: boolean }) {
  const s = app.value!;
  const now = nowMs.value;
  const q = campQuery.value;
  const filter = prefs.campFilter.value;
  const noAccounts = s.accounts.length === 0;
  const shown = s.campaigns.filter((c) => passesFilter(c, filter, now) && matchesQuery(c, q)).length;
  return (
    <>
      <div class="search">
        <Icon name="search" size={14} />
        <input type="search" placeholder="搜尋店名、商品、城市" aria-label="搜尋活動" value={q} onInput={(e) => (campQuery.value = (e.currentTarget as HTMLInputElement).value)} />
      </div>
      <label class="select-wrap">
        <span class="sr">顯示範圍</span>
        <select value={filter} onChange={(e) => setPref('campFilter', (e.currentTarget as HTMLSelectElement).value)} aria-label="顯示範圍">
          {FILTERS.map((f) => (
            <option key={f.id} value={f.id}>
              {f.label}
            </option>
          ))}
        </select>
        <Icon name="chevronDown" size={14} />
      </label>
      {showCount && (
        <span class="muted count-note">
          {shown} / {s.campaigns.length} 筆
        </span>
      )}
      <div class="fill" />
      <Button size="sm" icon="link" onClick={() => (dialog.value = { kind: 'addCampaign' })}>
        貼上連結
      </Button>
      <Button size="sm" kind="primary" icon="calendar" onClick={() => (dialog.value = { kind: 'arm' })} disabled={noAccounts} title={noAccounts ? '先新增 LINE 帳號' : '選擇活動，立即抽選或排程'}>
        排程抽選…
      </Button>
    </>
  );
}

export function CampaignTable() {
  const s = app.value!;
  const now = nowMs.value;
  const q = campQuery.value;
  const filter = prefs.campFilter.value;
  const cat = s.catalog ?? {};
  const all = s.campaigns;
  const rows = sortCampaigns(all.filter((c) => passesFilter(c, filter, now) && matchesQuery(c, q)), now);
  const noAccounts = s.accounts.length === 0;
  const neverSynced = !cat.lastSyncMs && all.length === 0 && !cat.error;
  const sourceName = (s.sources ?? []).find((x) => x.id === s.settings.source)?.name ?? s.settings.source;

  const openArm = (c?: Campaign) => (dialog.value = { kind: 'arm', campaignKey: c?.key });

  return (
    <div class="camp">
      {cat.error && all.length > 0 && (
        <div class="inline-note inline-bad" role="alert">
          <Icon name="alert" size={14} />
          <span>
            同步失敗：{cat.error.message}。目前顯示{cat.lastSyncMs ? ` ${fmtDateTime(cat.lastSyncMs, now)} 的` : '上次的'}清單。
          </span>
          <Button size="sm" onClick={() => void refreshCatalog()} busy={!!cat.syncing}>
            重試
          </Button>
        </div>
      )}
      {noAccounts && all.length > 0 && (
        <div class="inline-note">
          <Icon name="info" size={14} />
          <span>尚未登入 LINE 帳號。先在左側新增帳號，才能排程或抽選。</span>
        </div>
      )}

      {all.length === 0 ? (
        <div class="empty empty-main">
          {neverSynced ? (
            <>
              <h3>開始使用</h3>
              <ol class="steps">
                <li class={noAccounts ? 'is-now' : 'is-done'}>
                  <b>新增 LINE 帳號</b>
                  <span>左側「新增帳號」會開啟 LINE 官方登入頁，在那裡掃 QR 或輸入 Email。授權只有 1 小時。</span>
                </li>
                <li class="is-now">
                  <b>取得活動清單</b>
                  <span>按「同步」從 {sourceName} 取得抽選活動，或用「貼上連結新增」加入 lin.ee 短網址、活動編號。</span>
                </li>
                <li>
                  <b>選活動，立即抽選或排程</b>
                  <span>活動未開始時可排程在開始的那一刻自動送出，遇到 503 會依設定自動重試。</span>
                </li>
              </ol>
              <div class="empty-actions">
                <Button kind="primary" icon="sync" onClick={() => void refreshCatalog()} busy={!!cat.syncing}>
                  同步清單
                </Button>
                <Button icon="link" onClick={() => (dialog.value = { kind: 'addCampaign' })}>
                  貼上連結新增
                </Button>
              </div>
            </>
          ) : cat.error ? (
            <>
              <h3>讀不到清單</h3>
              <p>{cat.error.message}</p>
              <div class="empty-actions">
                <Button kind="primary" icon="sync" onClick={() => void refreshCatalog()} busy={!!cat.syncing}>
                  重試同步
                </Button>
                <Button icon="link" onClick={() => (dialog.value = { kind: 'addCampaign' })}>
                  貼上連結新增
                </Button>
              </div>
            </>
          ) : (
            <>
              <h3>目前沒有活動</h3>
              <p>
                {sourceName} {cat.lastSyncMs ? `在 ${fmtHM(cat.lastSyncMs)} 同步的結果是 0 筆。` : '沒有活動。'}
                {s.settings.source === 'hunter' ? '陀螺獵人只列出尚未結束的活動，沒有資料是正常的。' : ''}
              </p>
              <div class="empty-actions">
                <Button icon="sync" onClick={() => void refreshCatalog()} busy={!!cat.syncing}>
                  再同步一次
                </Button>
                <Button icon="link" onClick={() => (dialog.value = { kind: 'addCampaign' })}>
                  貼上連結新增
                </Button>
              </div>
            </>
          )}
        </div>
      ) : rows.length === 0 ? (
        <div class="empty empty-main">
          <h3>沒有符合條件的活動</h3>
          <p>目前的範圍是「{FILTERS.find((f) => f.id === filter)?.label}」{q ? `，搜尋「${q}」` : ''}。</p>
          <div class="empty-actions">
            <Button
              onClick={() => {
                campQuery.value = '';
                setPref('campFilter', 'all');
              }}
            >
              顯示全部
            </Button>
          </div>
        </div>
      ) : (
        <div class="tablewrap">
          <table class="grid">
            <thead>
              <tr>
                <th class="c-state">狀態</th>
                <th>活動</th>
                <th class="c-time">時間</th>
                <th class="c-res">我的結果</th>
                <th class="c-act">
                  <span class="sr">操作</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((c) => {
                const p = phaseOf(c, now);
                return (
                  <tr key={c.key} class={p === 'ended' ? 'is-ended' : ''} onDblClick={() => p !== 'ended' && !noAccounts && openArm(c)}>
                    <td class="c-state">
                      <PhaseCell c={c} now={now} />
                    </td>
                    <td>
                      <div class="t-main" title={c.title}>
                        {c.product || c.title}
                      </div>
                      <div class="sub">
                        {c.source === 'custom' ? '自訂活動' : [c.city, c.store].filter(Boolean).join(' · ') || '—'}
                      </div>
                    </td>
                    <td class="c-time num-tab">
                      {c.startMs != null || c.endMs != null ? (
                        <>
                          <div>
                            <span class="muted">開始</span> {c.startMs != null ? fmtDateTime(c.startMs, now) : '—'}
                          </div>
                          <div>
                            <span class="muted">結束</span> {c.endMs != null ? fmtDateTime(c.endMs, now) : '—'}
                          </div>
                        </>
                      ) : (
                        <span class="muted">未提供時間</span>
                      )}
                    </td>
                    <td class="c-res">
                      <ResultCell c={c} />
                    </td>
                    <td class="c-act">
                      <Button size="sm" onClick={() => openArm(c)} disabled={p === 'ended' || noAccounts} title={p === 'ended' ? '活動已結束' : noAccounts ? '先新增 LINE 帳號' : '立即抽選或排程'}>
                        抽選…
                      </Button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
