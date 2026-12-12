import type { Campaign } from './types';

export type Phase = 'upcoming' | 'open' | 'ended' | 'unknown';

export function phaseOf(c: Campaign, now: number): Phase {
  if (c.endMs != null && now >= c.endMs) return 'ended';
  if (c.startMs != null && now < c.startMs) return 'upcoming';
  if (c.startMs == null && c.endMs == null) return 'unknown';
  return 'open';
}

const ORDER: Record<Phase, number> = { unknown: 0, open: 1, upcoming: 2, ended: 3 };

/** 自訂活動置頂 → 進行中（快結束的在前）→ 尚未開始（快開始的在前）→ 已結束（剛結束的在前） */
export function sortCampaigns(list: Campaign[], now: number): Campaign[] {
  return [...list].sort((a, b) => {
    const pa = phaseOf(a, now);
    const pb = phaseOf(b, now);
    if (pa !== pb) return ORDER[pa] - ORDER[pb];
    if (pa === 'open') return (a.endMs ?? Infinity) - (b.endMs ?? Infinity);
    if (pa === 'upcoming') return (a.startMs ?? 0) - (b.startMs ?? 0);
    if (pa === 'ended') return (b.endMs ?? 0) - (a.endMs ?? 0);
    return 0;
  });
}

/** 已經有確定結果（中籤／未中籤／審核中）。這類活動再抽只會得到「已有結果」，不必勾選。 */
export function hasResult(c: Campaign): boolean {
  return c.myStatus === 'won' || c.myStatus === 'lost' || c.myStatus === 'review';
}

/** 可以勾選批次抽選：活動沒結束、而且還沒有結果。 */
export function canDraw(c: Campaign, now: number): boolean {
  return phaseOf(c, now) !== 'ended' && !hasResult(c);
}

export function matchesQuery(c: Campaign, q: string): boolean {
  if (!q) return true;
  const hay = `${c.title} ${c.city ?? ''} ${c.store ?? ''} ${c.product ?? ''} ${c.note ?? ''} ${c.key}`.toLowerCase();
  return q
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((w) => hay.includes(w));
}

export const FILTERS: { id: string; label: string }[] = [
  { id: 'open', label: '未結束' },
  { id: 'running', label: '進行中' },
  { id: 'upcoming', label: '尚未開始' },
  { id: 'ended', label: '已結束' },
  { id: 'mine', label: '我抽過的' },
  { id: 'all', label: '全部' },
];

export function passesFilter(c: Campaign, filter: string, now: number): boolean {
  const p = phaseOf(c, now);
  switch (filter) {
    case 'open':
      return p !== 'ended';
    case 'running':
      return p === 'open' || p === 'unknown';
    case 'upcoming':
      return p === 'upcoming';
    case 'ended':
      return p === 'ended';
    case 'mine':
      return !!c.myStatus && c.myStatus !== 'pending';
    default:
      return true;
  }
}
