// 時間格式化。全部用本機時區（Windows 上通常就是台北）。

const p2 = (n: number) => String(n).padStart(2, '0');
const p3 = (n: number) => String(n).padStart(3, '0');

export function fmtClock(ms: number, withMs = false): string {
  const d = new Date(ms);
  const base = `${p2(d.getHours())}:${p2(d.getMinutes())}:${p2(d.getSeconds())}`;
  return withMs ? `${base}.${p3(d.getMilliseconds())}` : base;
}

export function fmtHM(ms: number): string {
  const d = new Date(ms);
  return `${p2(d.getHours())}:${p2(d.getMinutes())}`;
}

export function fmtMD(ms: number): string {
  const d = new Date(ms);
  return `${d.getMonth() + 1}/${d.getDate()}`;
}

/** 12/14 20:00；不同年份時加上年 */
export function fmtDateTime(ms: number, now = Date.now()): string {
  const d = new Date(ms);
  const y = d.getFullYear() !== new Date(now).getFullYear() ? `${d.getFullYear()}/` : '';
  return `${y}${d.getMonth() + 1}/${d.getDate()} ${p2(d.getHours())}:${p2(d.getMinutes())}`;
}

const WEEK = ['日', '一', '二', '三', '四', '五', '六'];
/** 12/14（日）20:00:00 */
export function fmtFull(ms: number): string {
  const d = new Date(ms);
  return `${d.getMonth() + 1}/${d.getDate()}（${WEEK[d.getDay()]}）${fmtClock(ms)}`;
}

/** 秒數 → mm:ss；滿一小時 → h:mm:ss。負數視為 0 */
export function fmtDur(totalSec: number): string {
  const s = Math.max(0, Math.floor(totalSec));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h > 0 ? `${h}:${p2(m)}:${p2(sec)}` : `${p2(m)}:${p2(sec)}`;
}

/** 較長的倒數：超過一天寫「2 天 03:12:04」 */
export function fmtLong(totalSec: number): string {
  const s = Math.max(0, Math.floor(totalSec));
  const days = Math.floor(s / 86400);
  const rest = s % 86400;
  const h = Math.floor(rest / 3600);
  const m = Math.floor((rest % 3600) / 60);
  const sec = rest % 60;
  const hms = `${p2(h)}:${p2(m)}:${p2(sec)}`;
  return days > 0 ? `${days} 天 ${hms}` : hms;
}

export function fmtSigned(ms: number): string {
  const s = ms / 1000;
  const sign = s > 0 ? '+' : s < 0 ? '−' : '';
  return `${sign}${Math.abs(s).toFixed(1)} 秒`;
}

/** datetime-local 輸入框用：YYYY-MM-DDTHH:mm:ss（本機時間） */
export function toLocalInput(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())}T${p2(d.getHours())}:${p2(d.getMinutes())}:${p2(d.getSeconds())}`;
}

export function fromLocalInput(v: string): number | null {
  if (!v) return null;
  const ms = new Date(v).getTime();
  return Number.isFinite(ms) ? ms : null;
}

export function fmtFileStamp(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}${p2(d.getMonth() + 1)}${p2(d.getDate())}-${p2(d.getHours())}${p2(d.getMinutes())}${p2(d.getSeconds())}`;
}
