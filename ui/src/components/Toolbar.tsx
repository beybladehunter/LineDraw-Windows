import { Icon } from '../icons';
import { app, clockOffset, dialog, ipcKind, refreshCatalog, setSource, sourcesOf } from '../store';
import { fmtHM, fmtSigned } from '../time';
import { Button, Segmented } from '../ui';

export function Toolbar() {
  const s = app.value;
  if (!s) return null;
  const sources = sourcesOf();
  const cat = s.catalog ?? {};
  const offset = clockOffset();
  const skew = Math.abs(offset) > 2000;
  const mine = s.campaigns.filter((c) => c.source !== 'custom').length;

  return (
    <header class="toolbar">
      <div class="brand">LineDraw</div>
      <div class="toolbar-sep" />
      <span class="toolbar-label" id="src-label">
        清單來源
      </span>
      <Segmented value={s.settings.source} label="清單來源" options={sources.map((x) => ({ id: x.id, label: x.name }))} onChange={(id) => void setSource(id)} />
      <Button size="sm" icon="sync" onClick={() => void refreshCatalog()} busy={!!cat.syncing} class={cat.syncing ? 'is-spin' : ''}>
        {cat.syncing ? '同步中' : '同步'}
      </Button>
      <div class="sync-meta" role="status">
        {cat.error ? (
          <span class="sync-bad" title={cat.error.message}>
            <Icon name="alert" size={14} />
            同步失敗
            <span class="sync-sub">
              {cat.lastSyncMs ? `，顯示 ${fmtHM(cat.lastSyncMs)} 的清單` : ''}
            </span>
          </span>
        ) : cat.lastSyncMs ? (
          <span>
            上次同步 {fmtHM(cat.lastSyncMs)}
            <span class="sync-sub"> · {mine} 筆</span>
          </span>
        ) : (
          <span class="sync-sub">尚未同步</span>
        )}
      </div>
      <div class="toolbar-fill" />
      {ipcKind.value === 'mock' && (
        <button type="button" class="mockbadge" title="目前是畫面預覽用的模擬資料，沒有連到任何 LINE 服務。點一下開啟示範控制。" onClick={() => (dialog.value = { kind: 'demo' })}>
          模擬資料
        </button>
      )}
      <div class={`clock${skew ? ' is-warn' : ''}`} title={skew ? '本機時鐘與伺服器相差超過 2 秒，開火時間已用校正後時間計算' : '本機時鐘與優惠券平台伺服器的差距（以回應標頭 Date 估算）'}>
        <Icon name={skew ? 'alert' : 'clock'} size={14} />
        <span>時鐘偏差 {fmtSigned(offset)}</span>
      </div>
      <Button size="sm" icon="sliders" onClick={() => (dialog.value = { kind: 'settings' })}>
        設定
      </Button>
    </header>
  );
}
