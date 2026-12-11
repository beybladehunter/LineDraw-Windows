// 自繪圖示：16×16、線性、筆畫 1.5、圓端點。一律用 currentColor。
import type { ComponentChildren } from 'preact';

const P: Record<string, ComponentChildren> = {
  plus: <path d="M8 3.25v9.5M3.25 8h9.5" />,
  sync: (
    <>
      <path d="M13 7.6A5 5 0 0 0 4.1 5" />
      <path d="M3 8.4A5 5 0 0 0 11.9 11" />
      <path d="M4.3 2.6v2.7h2.7" />
      <path d="M11.7 13.4v-2.7H9" />
    </>
  ),
  sliders: (
    <>
      <path d="M2.5 4.5h5.2M11.3 4.5h2.2M2.5 8h2.2M8.3 8h5.2M2.5 11.5h6.2M12.3 11.5h1.2" />
      <circle cx="9.5" cy="4.5" r="1.8" />
      <circle cx="6.5" cy="8" r="1.8" />
      <circle cx="10.5" cy="11.5" r="1.8" />
    </>
  ),
  close: <path d="M4 4l8 8M12 4l-8 8" />,
  more: (
    <>
      <circle cx="3.5" cy="8" r="1.05" fill="currentColor" stroke="none" />
      <circle cx="8" cy="8" r="1.05" fill="currentColor" stroke="none" />
      <circle cx="12.5" cy="8" r="1.05" fill="currentColor" stroke="none" />
    </>
  ),
  clock: (
    <>
      <circle cx="8" cy="8" r="5.6" />
      <path d="M8 4.9V8l2.1 1.4" />
    </>
  ),
  download: <path d="M8 2.5v7.2M4.8 6.7L8 9.9l3.2-3.2M3 12.9h10" />,
  pause: <path d="M5.6 3.5v9M10.4 3.5v9" />,
  play: <path d="M5.2 3.4l7 4.6-7 4.6z" />,
  search: (
    <>
      <circle cx="7" cy="7" r="4.2" />
      <path d="M10.2 10.2l3.3 3.3" />
    </>
  ),
  trash: <path d="M3 4.6h10M6.4 4.6V3h3.2v1.6M4.4 4.6l.6 8.4h6l.6-8.4M6.7 7v3.7M9.3 7v3.7" />,
  check: <path d="M3.4 8.6l3.1 3.1 6.1-7" />,
  alert: (
    <>
      <path d="M8 2.6l6 10.4H2z" />
      <path d="M8 6.6v3" />
      <circle cx="8" cy="11.2" r=".6" fill="currentColor" stroke="none" />
    </>
  ),
  xcircle: (
    <>
      <circle cx="8" cy="8" r="5.6" />
      <path d="M5.9 5.9l4.2 4.2M10.1 5.9l-4.2 4.2" />
    </>
  ),
  login: <path d="M9.2 2.8h3a1 1 0 0 1 1 1v8.4a1 1 0 0 1-1 1h-3M2.5 8h7.2M7.2 5.4L9.8 8l-2.6 2.6" />,
  user: (
    <>
      <circle cx="8" cy="5.6" r="2.5" />
      <path d="M3 13.4c.4-2.4 2.3-3.8 5-3.8s4.6 1.4 5 3.8" />
    </>
  ),
  link: (
    <>
      <path d="M6.9 9.1a2.6 2.6 0 0 0 3.7 0l2-2a2.6 2.6 0 0 0-3.7-3.7l-.8.8" />
      <path d="M9.1 6.9a2.6 2.6 0 0 0-3.7 0l-2 2a2.6 2.6 0 0 0 3.7 3.7l.8-.8" />
    </>
  ),
  calendar: (
    <>
      <rect x="2.5" y="3.5" width="11" height="10" rx="1.5" />
      <path d="M2.5 6.7h11M5.5 2.2v2.6M10.5 2.2v2.6" />
    </>
  ),
  chevronDown: <path d="M4.2 6.2L8 10l3.8-3.8" />,
  arrowDown: <path d="M8 3v9.2M4.6 8.8L8 12.2l3.4-3.4" />,
  info: (
    <>
      <circle cx="8" cy="8" r="5.6" />
      <path d="M8 7.4v3.6" />
      <circle cx="8" cy="5.4" r=".6" fill="currentColor" stroke="none" />
    </>
  ),
  list: <path d="M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01" />,
  filter: <path d="M2.5 3.5h11L9.3 8.4v4l-2.6 1.1V8.4z" />,
  ticket: (
    <>
      <path d="M2.5 5.3a1 1 0 0 1 1-1h9a1 1 0 0 1 1 1v1.4a1.3 1.3 0 0 0 0 2.6v1.4a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1V9.3a1.3 1.3 0 0 0 0-2.6z" />
      <path d="M9.6 4.4v1.2M9.6 7.4v1.2M9.6 10.4v1.2" />
    </>
  ),
};

export type IconName = keyof typeof P;

export function Icon({ name, size = 16, class: cls }: { name: IconName; size?: number; class?: string }) {
  return (
    <svg
      class={`icon${cls ? ' ' + cls : ''}`}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      stroke-width="1.5"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {P[name]}
    </svg>
  );
}

/** 帳號授權狀態的形狀標記：實心圓＝正常、三角＝即將到期、空心圓加斜線＝已過期（不只靠顏色） */
export function StateMark({ state, size = 12 }: { state: 'active' | 'expiring' | 'needs_login'; size?: number }) {
  return (
    <svg class={`mark mark-${state}`} width={size} height={size} viewBox="0 0 12 12" aria-hidden="true" focusable="false">
      {state === 'active' && <circle cx="6" cy="6" r="4.2" fill="currentColor" />}
      {state === 'expiring' && <path d="M6 1.4l5 9H1z" fill="currentColor" stroke="currentColor" stroke-width="1" stroke-linejoin="round" />}
      {state === 'needs_login' && (
        <>
          <circle cx="6" cy="6" r="4.2" fill="none" stroke="currentColor" stroke-width="1.6" />
          <path d="M3.4 8.6l5.2-5.2" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
        </>
      )}
    </svg>
  );
}
