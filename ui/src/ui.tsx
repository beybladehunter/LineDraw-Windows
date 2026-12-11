// 共用小元件：按鈕、勾選框、數字輸入、分段控制、對話框、選單。
import type { ComponentChildren, JSX } from 'preact';
import { useEffect, useId, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Icon } from './icons';
import type { IconName } from './icons';

type ButtonKind = 'primary' | 'default' | 'quiet' | 'danger';

export function Button(props: {
  kind?: ButtonKind;
  size?: 'sm' | 'md';
  icon?: IconName;
  children?: ComponentChildren;
  onClick?: (e: MouseEvent) => void;
  disabled?: boolean;
  title?: string;
  type?: 'button' | 'submit';
  class?: string;
  'aria-label'?: string;
  'data-autofocus'?: boolean;
  busy?: boolean;
}) {
  const { kind = 'default', size = 'md', icon, children, busy, ...rest } = props;
  return (
    <button
      type={rest.type ?? 'button'}
      class={`btn btn-${kind} btn-${size}${rest.class ? ' ' + rest.class : ''}`}
      onClick={rest.onClick as JSX.MouseEventHandler<HTMLButtonElement>}
      disabled={rest.disabled || busy}
      title={rest.title}
      aria-label={rest['aria-label']}
      data-autofocus={rest['data-autofocus'] ? '' : undefined}
      aria-busy={busy ? 'true' : undefined}
    >
      {icon && <Icon name={icon} size={size === 'sm' ? 14 : 16} />}
      {children != null && <span>{children}</span>}
    </button>
  );
}

export function IconButton(props: { icon: IconName; label: string; onClick?: (e: MouseEvent) => void; disabled?: boolean; size?: number; class?: string; pressed?: boolean }) {
  return (
    <button
      type="button"
      class={`iconbtn${props.class ? ' ' + props.class : ''}`}
      title={props.label}
      aria-label={props.label}
      aria-pressed={props.pressed == null ? undefined : props.pressed}
      onClick={props.onClick as JSX.MouseEventHandler<HTMLButtonElement>}
      disabled={props.disabled}
    >
      <Icon name={props.icon} size={props.size ?? 16} />
    </button>
  );
}

export function Checkbox(props: { checked: boolean; onChange: (v: boolean) => void; children?: ComponentChildren; disabled?: boolean; class?: string; 'aria-label'?: string }) {
  return (
    <label class={`check${props.disabled ? ' is-disabled' : ''}${props.class ? ' ' + props.class : ''}`}>
      <input
        type="checkbox"
        checked={props.checked}
        disabled={props.disabled}
        aria-label={props['aria-label']}
        onChange={(e) => props.onChange((e.currentTarget as HTMLInputElement).checked)}
      />
      {props.children != null && <span class="check-text">{props.children}</span>}
    </label>
  );
}

/** 純文字輸入的整數欄位：Enter／失焦時才套用；超出範圍就退回原值並標紅 */
export function NumberField(props: {
  value: number;
  min: number;
  max: number;
  onCommit: (n: number) => void;
  disabled?: boolean;
  width?: number;
  'aria-label': string;
  id?: string;
}) {
  const [text, setText] = useState(String(props.value));
  const [focus, setFocus] = useState(false);
  const [bad, setBad] = useState(false);
  useEffect(() => {
    if (!focus) setText(String(props.value));
  }, [props.value, focus]);

  const parse = (s: string): number | null => {
    if (!/^\d{1,4}$/.test(s.trim())) return null;
    const n = Number(s);
    return n >= props.min && n <= props.max ? n : null;
  };
  const commit = () => {
    const n = parse(text);
    if (n == null) {
      setBad(true);
      setTimeout(() => setBad(false), 1400);
      setText(String(props.value));
      return;
    }
    setBad(false);
    if (n !== props.value) props.onCommit(n);
    setText(String(n));
  };
  const invalidNow = focus && text !== '' && parse(text) == null;
  return (
    <input
      id={props.id}
      class={`num${invalidNow || bad ? ' is-bad' : ''}`}
      style={props.width ? { width: `${props.width}px` } : undefined}
      type="text"
      inputMode="numeric"
      value={text}
      disabled={props.disabled}
      aria-label={props['aria-label']}
      aria-invalid={invalidNow || bad ? 'true' : undefined}
      title={`${props.min}–${props.max}`}
      onFocus={(e) => {
        setFocus(true);
        (e.currentTarget as HTMLInputElement).select();
      }}
      onInput={(e) => setText((e.currentTarget as HTMLInputElement).value)}
      onBlur={() => {
        setFocus(false);
        commit();
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          commit();
        } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
          e.preventDefault();
          const cur = parse(text) ?? props.value;
          const next = Math.min(props.max, Math.max(props.min, cur + (e.key === 'ArrowUp' ? 1 : -1)));
          setText(String(next));
          if (next !== props.value) props.onCommit(next);
        } else if (e.key === 'Escape') {
          setText(String(props.value));
        }
      }}
    />
  );
}

export function Segmented<T extends string>(props: {
  value: T;
  options: { id: T; label: string; badge?: ComponentChildren }[];
  onChange: (v: T) => void;
  label: string;
  class?: string;
}) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const onKey = (e: KeyboardEvent, i: number) => {
    const n = props.options.length;
    let j = -1;
    if (e.key === 'ArrowRight' || e.key === 'ArrowDown') j = (i + 1) % n;
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') j = (i - 1 + n) % n;
    else if (e.key === 'Home') j = 0;
    else if (e.key === 'End') j = n - 1;
    if (j >= 0) {
      e.preventDefault();
      props.onChange(props.options[j].id);
      refs.current[j]?.focus();
    }
  };
  return (
    <div class={`seg${props.class ? ' ' + props.class : ''}`} role="radiogroup" aria-label={props.label}>
      {props.options.map((o, i) => (
        <button
          key={o.id}
          ref={(el) => {
            refs.current[i] = el;
          }}
          type="button"
          role="radio"
          aria-checked={props.value === o.id}
          tabIndex={props.value === o.id ? 0 : -1}
          class={`seg-item${props.value === o.id ? ' is-on' : ''}`}
          onClick={() => props.onChange(o.id)}
          onKeyDown={(e) => onKey(e, i)}
        >
          {o.label}
          {o.badge}
        </button>
      ))}
    </div>
  );
}

// ── 對話框 ───────────────────────────────────────────────
const FOCUSABLE = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function Dialog(props: {
  title: string;
  onClose: () => void;
  children: ComponentChildren;
  footer?: ComponentChildren;
  width?: number;
  /** 忙碌中不允許用 Esc／點背景關閉 */
  locked?: boolean;
  closeLabel?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const prev = useRef<Element | null>(null);

  useLayoutEffect(() => {
    prev.current = document.activeElement;
    const el = ref.current;
    if (el) {
      const first = el.querySelector<HTMLElement>('[data-autofocus]') ?? el.querySelector<HTMLElement>('input, select, textarea') ?? el.querySelector<HTMLElement>(FOCUSABLE);
      first?.focus();
    }
    return () => {
      const p = prev.current as HTMLElement | null;
      if (p && document.contains(p)) p.focus();
    };
  }, []);

  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape' && !props.locked) {
      e.stopPropagation();
      props.onClose();
      return;
    }
    if (e.key === 'Tab' && ref.current) {
      const nodes = Array.from(ref.current.querySelectorAll<HTMLElement>(FOCUSABLE)).filter((n) => n.offsetParent !== null);
      if (!nodes.length) return;
      const first = nodes[0];
      const last = nodes[nodes.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    }
  };

  return (
    <div class="scrim" onMouseDown={(e) => e.target === e.currentTarget && !props.locked && props.onClose()}>
      <div ref={ref} class="dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} style={props.width ? { width: `${props.width}px` } : undefined} onKeyDown={onKey}>
        <header class="dialog-head">
          <h2 id={titleId}>{props.title}</h2>
          <IconButton icon="close" label={props.closeLabel ?? '關閉'} onClick={props.onClose} />
        </header>
        <div class="dialog-body">{props.children}</div>
        {props.footer && <footer class="dialog-foot">{props.footer}</footer>}
      </div>
    </div>
  );
}

// ── 選單（⋯）───────────────────────────────────────────────
export interface MenuItem {
  label: string;
  onSelect: () => void;
  danger?: boolean;
  icon?: IconName;
  disabled?: boolean;
}

export function MenuButton(props: { items: MenuItem[]; label: string; icon?: IconName }) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('mousedown', onDoc);
    return () => document.removeEventListener('mousedown', onDoc);
  }, [open]);

  useEffect(() => {
    if (open) root.current?.querySelector<HTMLElement>('[role="menuitem"]:not([disabled])')?.focus();
  }, [open]);

  const onKey = (e: KeyboardEvent) => {
    const items = Array.from(root.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? []);
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'Escape') {
      e.preventDefault();
      setOpen(false);
      btn.current?.focus();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      items[(i + 1) % items.length]?.focus();
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      items[(i - 1 + items.length) % items.length]?.focus();
    } else if (e.key === 'Tab') {
      setOpen(false);
    }
  };

  return (
    <div class="menu-wrap" ref={root} onKeyDown={onKey}>
      <button ref={btn} type="button" class="iconbtn" title={props.label} aria-label={props.label} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <Icon name={props.icon ?? 'more'} />
      </button>
      {open && (
        <div class="menu" role="menu">
          {props.items.map((it) => (
            <button
              key={it.label}
              type="button"
              role="menuitem"
              disabled={it.disabled}
              class={`menu-item${it.danger ? ' is-danger' : ''}`}
              onClick={() => {
                setOpen(false);
                btn.current?.focus();
                it.onSelect();
              }}
            >
              {it.icon && <Icon name={it.icon} size={14} />}
              {it.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function Chip(props: { tone: 'ok' | 'warn' | 'bad' | 'info' | 'mute' | 'run' | 'wait' | 'attn'; children: ComponentChildren; title?: string }) {
  return (
    <span class={`chip chip-${props.tone}`} title={props.title}>
      {props.children}
    </span>
  );
}
