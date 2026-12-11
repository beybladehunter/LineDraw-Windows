import { settingsOf, updateSettings } from '../store';
import { Checkbox, NumberField } from '../ui';

/** 自動重試三個欄位（勾選、秒數、最多次數）。主畫面抽選設定列與設定對話框共用同一份。 */
export function RetryFields({ idPrefix = 'rf' }: { idPrefix?: string }) {
  const s = settingsOf();
  return (
    <>
      <Checkbox checked={s.retryEnabled} onChange={(v) => void updateSettings({ retryEnabled: v })}>
        遇到 503／網路錯誤時自動重試
      </Checkbox>
      <label class={`field-inline${s.retryEnabled ? '' : ' is-disabled'}`} for={`${idPrefix}-interval`}>
        間隔
        <NumberField id={`${idPrefix}-interval`} aria-label="重試間隔（秒）" value={s.retryIntervalSec} min={1} max={120} width={52} disabled={!s.retryEnabled} onCommit={(n) => void updateSettings({ retryIntervalSec: n })} />
        秒
      </label>
      <label class={`field-inline${s.retryEnabled ? '' : ' is-disabled'}`} for={`${idPrefix}-max`}>
        最多嘗試
        <NumberField id={`${idPrefix}-max`} aria-label="最多嘗試次數（含第一次）" value={s.retryMaxAttempts} min={1} max={999} width={56} disabled={!s.retryEnabled} onCommit={(n) => void updateSettings({ retryMaxAttempts: n })} />
        次（含第一次）
      </label>
    </>
  );
}
