import { Icon } from '../icons';
import { dismissToast, toasts } from '../store';
import { IconButton } from '../ui';

export function Toasts() {
  const list = toasts.value;
  if (!list.length) return null;
  return (
    <div class="toasts" role="status" aria-live="polite">
      {list.map((t) => (
        <div key={t.id} class={`toast toast-${t.tone}`}>
          <Icon name={t.tone === 'error' ? 'xcircle' : t.tone === 'ok' ? 'check' : 'info'} size={16} />
          <span>{t.text}</span>
          <IconButton icon="close" label="關閉" size={14} onClick={() => dismissToast(t.id)} />
        </div>
      ))}
    </div>
  );
}
