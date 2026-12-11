import { dialog, settingsOf } from '../store';
import { Button } from '../ui';
import { RetryFields } from './RetryFields';

export function SettingsStrip() {
  const s = settingsOf();
  return (
    <section class="strip" aria-label="抽選設定">
      <span class="strip-title">抽選設定</span>
      <RetryFields idPrefix="strip" />
      <span class="strip-hint" role="note">
        {s.retryEnabled ? '' : '重試已關閉：遇到 503 只記錄失敗'}
      </span>
      <div class="strip-fill" />
      <Button size="sm" kind="quiet" onClick={() => (dialog.value = { kind: 'settings' })}>
        更多設定…
      </Button>
    </section>
  );
}
