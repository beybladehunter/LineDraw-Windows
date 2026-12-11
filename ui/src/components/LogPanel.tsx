import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Icon } from '../icons';
import { EVENT_META, LOG_CATS, LOG_LEVELS, eventMeta } from '../labels';
import { campaignIndex, exportLogs, logs, prefs, setPref, toast } from '../store';
import { fmtClock } from '../time';
import type { LogEntry } from '../types';
import { Button, Segmented } from '../ui';

const ROW = 22;
const OVERSCAN = 8;

function levelRank(l: string) {
  return l === 'ERROR' ? 2 : l === 'WARN' ? 1 : 0;
}

function shortKey(key: string): string {
  return /^[0-9A-Za-z]{20,40}$/.test(key) ? `${key.slice(0, 6)}…` : key;
}

function campaignLabel(key?: string): { text: string; title: string } {
  if (!key) return { text: '', title: '' };
  const c = campaignIndex.get(key);
  const title = c ? `${c.title}（${shortKey(key)}）` : key.length > 12 ? shortKey(key) : key;
  return { text: c ? c.product || c.title : shortKey(key), title };
}

function statusClass(code?: number): string {
  if (code == null) return '';
  if (code >= 200 && code < 300) return 'st-ok';
  if (code === 502 || code === 503 || code === 504) return 'st-warn';
  return 'st-bad';
}

function rowText(e: LogEntry): string {
  const parts = [fmtClock(e.tsMs, true), e.level, e.event];
  if (e.accountName) parts.push(`[${e.accountName}]`);
  if (e.campaign) parts.push(`{${shortKey(e.campaign)}}`);
  if (e.httpStatus != null) parts.push(`HTTP ${e.httpStatus}`);
  if (e.attempt != null) parts.push(`#${e.attempt}/${e.maxAttempts ?? '?'}`);
  if (e.elapsedMs != null) parts.push(`${e.elapsedMs}ms`);
  parts.push(e.message);
  return parts.join(' ');
}

function LevelMark({ level }: { level: string }) {
  if (level === 'ERROR')
    return (
      <svg width="10" height="10" viewBox="0 0 10 10" aria-label="錯誤" role="img">
        <path d="M2 2l6 6M8 2L2 8" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none" />
      </svg>
    );
  if (level === 'WARN')
    return (
      <svg width="10" height="10" viewBox="0 0 10 10" aria-label="警告" role="img">
        <path d="M5 1l4.2 7.6H.8z" fill="currentColor" />
      </svg>
    );
  return <span class="lv-dot" aria-label="資訊" />;
}

function Row({ e, top }: { e: LogEntry; top: number }) {
  const meta = eventMeta(e.event);
  const camp = campaignLabel(e.campaign);
  return (
    <div
      class={`lrow tone-${meta.tone}${meta.strong ? ' is-strong' : ''} lv-${e.level}`}
      style={{ transform: `translateY(${top}px)` }}
      role="row"
      title="雙擊複製這一行"
      onDblClick={() => {
        navigator.clipboard?.writeText(rowText(e)).then(
          () => toast('info', '已複製這一行', 1800),
          () => toast('error', '無法複製（瀏覽器沒有授權剪貼簿）', 3000),
        );
      }}
    >
      <span class="lc lc-time">{fmtClock(e.tsMs, true)}</span>
      <span class="lc lc-lv" title={e.level}>
        <LevelMark level={e.level} />
      </span>
      <span class="lc lc-ev">{e.event}</span>
      <span class="lc lc-acct" title={e.accountName}>
        {e.accountName ?? ''}
      </span>
      <span class="lc lc-camp" title={camp.title}>
        {camp.text}
      </span>
      <span class={`lc lc-http ${statusClass(e.httpStatus)}`}>{e.httpStatus ?? ''}</span>
      <span class="lc lc-att">{e.attempt != null ? `${e.attempt}/${e.maxAttempts ?? '?'}` : ''}</span>
      <span class="lc lc-ms">{e.elapsedMs != null ? `${e.elapsedMs}ms` : ''}</span>
      <span class="lc lc-msg" title={e.message}>
        {e.message}
      </span>
    </div>
  );
}

export function LogPanel() {
  const all = logs.value;
  const cat = prefs.logCat.value;
  const level = prefs.logLevel.value;
  const [acct, setAcct] = useState('all');
  const [q, setQ] = useState('');
  const [paused, setPaused] = useState(false);
  const [pausedAt, setPausedAt] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [vh, setVh] = useState(160);
  const body = useRef<HTMLDivElement>(null);
  const programmatic = useRef(false);

  const accounts = useMemo(() => Array.from(new Set(all.map((l) => l.accountName).filter((x): x is string => !!x))), [all]);

  const filtered = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const minLv = level === 'error' ? 2 : level === 'warn' ? 1 : 0;
    return all.filter((l) => {
      if (cat !== 'all' && eventMeta(l.event).cat !== cat) return false;
      if (levelRank(l.level) < minLv) return false;
      if (acct !== 'all' && l.accountName !== acct) return false;
      if (needle && !`${l.event} ${l.message} ${l.accountName ?? ''} ${l.campaign ?? ''} ${l.httpStatus ?? ''}`.toLowerCase().includes(needle)) return false;
      return true;
    });
  }, [all, cat, level, acct, q]);

  const summary = useMemo(() => {
    let won = 0;
    let lost = 0;
    let s503 = 0;
    let err = 0;
    for (const l of all) {
      if (l.event === 'RESULT_WON') won++;
      else if (l.event === 'RESULT_LOST') lost++;
      if (l.httpStatus === 503) s503++;
      if (l.level === 'ERROR') err++;
    }
    return { won, lost, s503, err };
  }, [all]);

  // 量測可視高度
  useEffect(() => {
    const el = body.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setVh(el.clientHeight));
    ro.observe(el);
    setVh(el.clientHeight);
    return () => ro.disconnect();
  }, []);

  // 跟隨最新（暫停時不動）
  useLayoutEffect(() => {
    const el = body.current;
    if (!el || paused) return;
    programmatic.current = true;
    el.scrollTop = el.scrollHeight;
    setScrollTop(el.scrollTop);
  }, [filtered.length, paused, vh]);

  const onScroll = () => {
    const el = body.current;
    if (!el) return;
    setScrollTop(el.scrollTop);
    if (programmatic.current) {
      programmatic.current = false;
      return;
    }
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 6;
    if (!atBottom && !paused) {
      setPaused(true);
      setPausedAt(filtered.length);
    } else if (atBottom && paused) {
      setPaused(false);
    }
  };

  const togglePause = () => {
    if (paused) {
      setPaused(false);
    } else {
      setPaused(true);
      setPausedAt(filtered.length);
    }
  };

  const total = filtered.length * ROW;
  const first = Math.max(0, Math.floor(scrollTop / ROW) - OVERSCAN);
  const last = Math.min(filtered.length, Math.ceil((scrollTop + vh) / ROW) + OVERSCAN);
  const visible = filtered.slice(first, last);
  const fresh = paused ? Math.max(0, filtered.length - pausedAt) : 0;

  return (
    <section class="logpanel" aria-label="抽選記錄">
      <div class="log-head">
        <h2>抽選記錄</h2>
        <span class="log-count num-tab">
          {filtered.length === all.length ? `${all.length} 筆` : `${filtered.length} / ${all.length} 筆`}
        </span>
        <span class="log-sum">
          {summary.won > 0 && (
            <span class="sum sum-ok">
              中籤 <b>{summary.won}</b>
            </span>
          )}
          {summary.lost > 0 && (
            <span class="sum">
              未中 <b>{summary.lost}</b>
            </span>
          )}
          {summary.s503 > 0 && (
            <span class="sum sum-warn">
              503 <b>×{summary.s503}</b>
            </span>
          )}
          {summary.err > 0 && (
            <span class="sum sum-bad">
              錯誤 <b>{summary.err}</b>
            </span>
          )}
        </span>
        <div class="log-fill" />
        <Segmented value={cat} label="記錄類別" class="seg-dark" options={LOG_CATS.map((c) => ({ id: c.id, label: c.label }))} onChange={(v) => setPref('logCat', v)} />
        <label class="select-wrap select-dark">
          <span class="sr">等級</span>
          <select value={level} onChange={(e) => setPref('logLevel', (e.currentTarget as HTMLSelectElement).value)} aria-label="記錄等級">
            {LOG_LEVELS.map((l) => (
              <option key={l.id} value={l.id}>
                {l.label}
              </option>
            ))}
          </select>
          <Icon name="chevronDown" size={14} />
        </label>
        <label class="select-wrap select-dark">
          <span class="sr">帳號</span>
          <select value={acct} onChange={(e) => setAcct((e.currentTarget as HTMLSelectElement).value)} aria-label="篩選帳號">
            <option value="all">所有帳號</option>
            {accounts.map((a) => (
              <option key={a} value={a}>
                {a}
              </option>
            ))}
          </select>
          <Icon name="chevronDown" size={14} />
        </label>
        <div class="search search-dark">
          <Icon name="search" size={14} />
          <input type="search" placeholder="搜尋訊息" aria-label="搜尋記錄" value={q} onInput={(e) => setQ((e.currentTarget as HTMLInputElement).value)} />
        </div>
        <Button size="sm" class="btn-dark" icon={paused ? 'play' : 'pause'} onClick={togglePause} title={paused ? '回到最新並繼續自動捲動' : '停止自動捲動，方便閱讀'}>
          {paused ? (fresh > 0 ? `繼續（新增 ${fresh} 筆）` : '繼續捲動') : '暫停捲動'}
        </Button>
        <Button size="sm" class="btn-dark" icon="download" onClick={() => void exportLogs()} title="匯出目前保留的記錄（token 與授權碼已遮罩）">
          匯出
        </Button>
      </div>

      <div class="log-cols" aria-hidden="true">
        <span class="lc lc-time">時間</span>
        <span class="lc lc-lv" />
        <span class="lc lc-ev">事件</span>
        <span class="lc lc-acct">帳號</span>
        <span class="lc lc-camp">活動</span>
        <span class="lc lc-http">狀態碼</span>
        <span class="lc lc-att">次數</span>
        <span class="lc lc-ms">耗時</span>
        <span class="lc lc-msg">訊息</span>
      </div>

      <div class="log-body" ref={body} onScroll={onScroll} tabIndex={0} role="log" aria-label="抽選記錄內容" aria-live="off">
        {filtered.length === 0 ? (
          <div class="log-empty">{all.length === 0 ? '還沒有記錄。登入、排程與每一次抽選請求都會顯示在這裡。' : '沒有符合篩選條件的記錄。'}</div>
        ) : (
          <div class="log-inner" style={{ height: `${total}px` }}>
            {visible.map((e, i) => (
              <Row key={e.seq} e={e} top={(first + i) * ROW} />
            ))}
          </div>
        )}
      </div>
      {paused && fresh > 0 && (
        <button type="button" class="log-jump" onClick={() => setPaused(false)}>
          <Icon name="arrowDown" size={14} />
          {fresh} 筆新記錄
        </button>
      )}
    </section>
  );
}

// 供 UI.md 與測試引用
export const LOG_EVENTS = Object.keys(EVENT_META);
