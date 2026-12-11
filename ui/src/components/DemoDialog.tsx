import { useState } from 'preact/hooks';
import { app, dialog, nowMs, reloadState } from '../store';
import { Button, Checkbox, Dialog } from '../ui';
import type { ServerMode } from '../mock/engine';

const SCENARIOS: [string, string][] = [
  ['normal', '一般（有排程與進行中的重試）'],
  ['firstrun', '首次使用（沒有帳號與清單）'],
  ['hunter-empty', '陀螺獵人無活動'],
  ['syncerror', '清單同步失敗'],
  ['retrying', '兩個帳號連續 503'],
  ['expiring', '重試中授權即將到期'],
  ['expired', '授權已過期、任務暫停'],
  ['quiet', '沒有排程'],
  ['clockskew', '時鐘偏差過大'],
];

const SERVER: [ServerMode, string][] = [
  ['flaky', '前 4 次 503 再成功'],
  ['always503', '一直 503'],
  ['ok', '直接成功'],
  ['unauthorized', '回 401'],
  ['timeout_once', '第一次逾時'],
];

export function DemoDialog() {
  const m = window.__mock;
  const [mismatch, setMismatch] = useState(false);
  const [failSync, setFailSync] = useState(false);
  const [auto, setAuto] = useState(m?.info().autoDemo ?? false);
  nowMs.value; // 讓選項隨時間更新
  if (!m) return null;
  const info = m.info();
  const names = app.value?.accounts.map((a) => a.displayName) ?? [];

  return (
    <Dialog title="示範控制（模擬資料）" onClose={() => (dialog.value = null)} width={560} footer={<Button kind="primary" onClick={() => (dialog.value = null)}>完成</Button>}>
      <div class="form demo">
        <p class="fhint">這是畫面預覽用的模擬核心，不會連到任何 LINE 服務。用這些控制重現各種授權與重試情境。</p>
        <section class="sgroup">
          <h3>情境（會重置資料）</h3>
          <div class="btnrow">
            {SCENARIOS.map(([id, label]) => (
              <Button key={id} size="sm" kind={info.scenario === id ? 'primary' : 'default'} onClick={() => { m.scenario(id); void reloadState(); }}>
                {label}
              </Button>
            ))}
          </div>
        </section>
        <section class="sgroup">
          <h3>帳號授權</h3>
          {names.map((n) => (
            <div class="btnrow" key={n}>
              <span class="demo-name">{n}</span>
              <Button size="sm" onClick={() => m.setRemaining(n, 20)}>剩 20 秒</Button>
              <Button size="sm" onClick={() => m.setRemaining(n, 8 * 60)}>剩 8 分</Button>
              <Button size="sm" onClick={() => m.setRemaining(n, 55 * 60)}>剩 55 分</Button>
              <Button size="sm" kind="danger" onClick={() => m.expire(n)}>立即過期</Button>
            </div>
          ))}
          <Checkbox checked={mismatch} onChange={(v) => { setMismatch(v); m.nextLoginMismatch(v); }}>下一次重新登入改成另一個 LINE 帳號（測試 sub 不符）</Checkbox>
        </section>
        <section class="sgroup">
          <h3>伺服器（抽選 API）</h3>
          <div class="btnrow">
            {SERVER.map(([id, label]) => (
              <Button key={id} size="sm" kind={info.server === id ? 'primary' : 'default'} onClick={() => { m.serverMode(id, 4); void reloadState(); }}>
                {label}
              </Button>
            ))}
          </div>
        </section>
        <section class="sgroup">
          <h3>其他</h3>
          <div class="btnrow">
            <Button size="sm" onClick={() => m.armDemo()}>立即抽一次</Button>
            <Button size="sm" onClick={() => m.fastForward(300)}>時間快轉 5 分</Button>
            <Button size="sm" onClick={() => m.fastForward(1800)}>快轉 30 分</Button>
            <Button size="sm" onClick={() => m.setClockOffset(2600)}>時鐘偏差 +2.6 秒</Button>
            <Button size="sm" onClick={() => m.setClockOffset(420)}>還原偏差</Button>
          </div>
          <Checkbox checked={failSync} onChange={(v) => { setFailSync(v); m.failSync(v); }}>下一次同步失敗</Checkbox>
          <Checkbox checked={auto} onChange={(v) => { setAuto(v); m.autoDemo(v); }}>閒置時自動示範一次抽選（讓記錄持續有內容）</Checkbox>
        </section>
      </div>
    </Dialog>
  );
}
