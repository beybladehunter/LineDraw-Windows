import type { Job, JobState, MyStatus } from './types';

export const JOB_LABEL: Record<JobState, string> = {
  waiting: '等待開火',
  waiting_login: '等待登入',
  preflight: '預檢中',
  drawing: '抽選中',
  retry_wait: '重試等待',
  paused_login: '暫停・需登入',
  done: '完成',
  gave_up: '已放棄',
  skipped_needs_login: '已略過',
  cancelled: '已取消',
};

/** 狀態的語意色階：active＝進行中、attn＝需要使用者動作、ok／bad／mute＝終態 */
export const JOB_TONE: Record<JobState, 'wait' | 'run' | 'attn' | 'ok' | 'bad' | 'mute'> = {
  waiting: 'wait',
  waiting_login: 'attn',
  preflight: 'run',
  drawing: 'run',
  retry_wait: 'run',
  paused_login: 'attn',
  done: 'ok',
  gave_up: 'bad',
  skipped_needs_login: 'bad',
  cancelled: 'mute',
};

export const JOB_ACTIVE: JobState[] = ['waiting', 'waiting_login', 'preflight', 'drawing', 'retry_wait', 'paused_login'];
export const JOB_NEEDS_LOGIN: JobState[] = ['waiting_login', 'paused_login', 'skipped_needs_login'];
export const isActiveJob = (j: Job) => JOB_ACTIVE.includes(j.state);

export const MY_STATUS_LABEL: Record<string, string> = {
  won: '中籤',
  lost: '未中',
  review: '審核中',
  pending: '未抽',
};

export function myStatusLabel(s: MyStatus | undefined): string {
  return s ? MY_STATUS_LABEL[s] ?? s : '—';
}

/** job.result 轉成 [語意, 文字]；吃 `WON`／`ALREADY:WON`／小寫 */
export function resultInfo(result?: string | null): { tone: 'ok' | 'bad' | 'wait' | 'mute'; text: string; already: boolean } | null {
  if (!result) return null;
  const already = /^already/i.test(result);
  const code = result.replace(/^already[:_ ]?/i, '').toUpperCase();
  if (code === 'WON') return { tone: 'ok', text: already ? '已中籤' : '中籤', already };
  if (code === 'LOST') return { tone: 'mute', text: already ? '已抽過・未中' : '未中', already };
  if (code === 'REVIEW') return { tone: 'wait', text: already ? '已抽過・審核中' : '審核中', already };
  return { tone: 'mute', text: result, already };
}

// ── Log 事件 ──────────────────────────────────────────────
export type LogTone = 'ok' | 'warn' | 'bad' | 'info' | 'fire' | 'mute';
export type LogCat = 'draw' | 'auth' | 'sched';

export const EVENT_META: Record<string, { tone: LogTone; cat: LogCat; strong?: boolean }> = {
  LOGIN_OK: { tone: 'ok', cat: 'auth' },
  LOGIN_FAIL: { tone: 'bad', cat: 'auth' },
  TOKEN_EXPIRING: { tone: 'warn', cat: 'auth' },
  TOKEN_EXPIRED: { tone: 'bad', cat: 'auth' },
  PAUSED_LOGIN: { tone: 'warn', cat: 'auth' },
  RESUMED: { tone: 'ok', cat: 'auth' },
  ARMED: { tone: 'info', cat: 'sched' },
  PREFLIGHT: { tone: 'info', cat: 'sched' },
  SKIPPED: { tone: 'warn', cat: 'sched' },
  CLOCK_SKEW: { tone: 'warn', cat: 'sched' },
  FIRE: { tone: 'fire', cat: 'draw', strong: true },
  ATTEMPT: { tone: 'mute', cat: 'draw' },
  RETRY_WAIT: { tone: 'warn', cat: 'draw' },
  RESULT_WON: { tone: 'ok', cat: 'draw', strong: true },
  RESULT_LOST: { tone: 'mute', cat: 'draw', strong: true },
  RESULT_REVIEW: { tone: 'info', cat: 'draw', strong: true },
  RESULT_ALREADY: { tone: 'info', cat: 'draw', strong: true },
  GAVE_UP: { tone: 'bad', cat: 'draw', strong: true },
};

export const eventMeta = (ev: string) => EVENT_META[ev] ?? { tone: 'mute' as LogTone, cat: 'draw' as LogCat };

export const LOG_CATS: { id: string; label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'draw', label: '抽選' },
  { id: 'auth', label: '授權' },
  { id: 'sched', label: '排程' },
];

export const LOG_LEVELS: { id: string; label: string }[] = [
  { id: 'all', label: '全部等級' },
  { id: 'warn', label: '警告以上' },
  { id: 'error', label: '只看錯誤' },
];
