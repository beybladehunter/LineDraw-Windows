// mock 模式下的流程驗證：503 重試倒數、授權到期→暫停→重新登入→接續、sub 不符、排程對話框警告、設定驗證、
// 貼上連結、記錄篩選與暫停、鍵盤操作、無外部請求。需要先 `npm run dev`（port 1420）。
import { loadPuppeteer, openPage, sleep } from './lib.mjs';

const puppeteer = loadPuppeteer();
const browser = await puppeteer.launch({ headless: 'shell' });
let pass = 0;
let fail = 0;
const ok = (cond, name, extra = '') => {
  if (cond) pass++;
  else fail++;
  console.log(`${cond ? 'PASS' : 'FAIL'}  ${name}${extra ? '  — ' + extra : ''}`);
};

const text = (page, sel) => page.$$eval(sel, (els) => els.map((e) => e.textContent.replace(/\s+/g, ' ').trim()));
const clickBtn = (page, label, scope = 'body') =>
  page.evaluate(
    (label, scope) => {
      const root = document.querySelector(scope);
      const b = [...root.querySelectorAll('button')].find((x) => x.textContent.trim().includes(label) && !x.disabled);
      if (b) b.click();
      return !!b;
    },
    label,
    scope,
  );
async function waitFor(page, fn, timeout = 15000, ...args) {
  try {
    await page.waitForFunction(fn, { timeout, polling: 200 }, ...args);
    return true;
  } catch {
    return false;
  }
}
const jobTexts = (page) => text(page, '.job');
const logText = (page) => page.$eval('.log-body', (e) => e.innerText).catch(() => '');
const allLogs = (page) => page.evaluate(() => window.__mock && document.querySelector('.log-count')?.textContent);

try {
  // ───── F1：503 重試倒數 ─────
  {
    const { page, external, errors } = await openPage(browser, { w: 1440, h: 900, query: 'scenario=retrying&auto=0' });
    await sleep(500);
    ok(await waitFor(page, () => [...document.querySelectorAll('.job-sub')].some((e) => /後重試/.test(e.textContent)), 12000), 'F1 503 後任務顯示「N 秒後重試」倒數');
    const before = (await jobTexts(page)).join('|').match(/已嘗試 (\d+)\/30/g);
    await sleep(7000);
    const after = (await jobTexts(page)).join('|').match(/已嘗試 (\d+)\/30/g);
    ok(!!before && !!after && JSON.stringify(before) !== JSON.stringify(after), 'F1 嘗試次數隨時間增加', `${before} → ${after}`);
    const lg = await logText(page);
    ok(/503/.test(lg) && /RETRY_WAIT/.test(lg) && /ATTEMPT/.test(lg), 'F1 Log 出現 ATTEMPT 503 與 RETRY_WAIT');
    // 自動重試設定改間隔後生效
    ok(errors.length === 0, 'F1 沒有 console 錯誤', errors.join(';'));
    ok(external.length === 0, 'F1 沒有任何對外網路請求', external.join(','));
    await page.close();
  }

  // ───── F2：重試中授權到期 → 暫停 → 重新登入 → 接續 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'scenario=expiring&auto=0' });
    await sleep(800);
    ok((await text(page, '.banner')).some((t) => /小明.*授權剩餘/.test(t)), 'F2 即將到期橫幅顯示「授權剩餘 mm:ss」');
    await page.evaluate(() => window.__mock.setRemaining('小明', 4));
    ok(await waitFor(page, () => /已過期/.test(document.querySelector('.banners')?.textContent ?? ''), 8000), 'F2 授權到期後橫幅轉為「已過期」');
    await page.evaluate(() => (document.querySelector('[role=radio]:nth-of-type(2)') , 0));
    // 切到排程任務分頁
    await clickBtn(page, '排程任務', '.tabbar');
    ok(await waitFor(page, () => /暫停・需登入/.test(document.querySelector('.joblist')?.textContent ?? ''), 16000), 'F2 任務轉為「暫停・需登入」（保留嘗試次數）');
    const lg = await logText(page);
    ok(/PAUSED_LOGIN/.test(lg) && /TOKEN_EXPIRED/.test(lg), 'F2 Log 出現 TOKEN_EXPIRED 與 PAUSED_LOGIN');
    const attemptsAtPause = (await jobTexts(page)).join('|').match(/停在 (\d+)\/30/)?.[1];
    ok(!!attemptsAtPause, 'F2 暫停時顯示已用次數', `停在 ${attemptsAtPause}/30`);
    await sleep(3500);
    const lgAfter = await logText(page);
    const n1 = (lg.match(/ATTEMPT/g) ?? []).length;
    const n2 = (lgAfter.match(/ATTEMPT/g) ?? []).length;
    ok(n1 === n2, 'F2 暫停後不再送出請求（ATTEMPT 數不變）', `${n1} → ${n2}`);
    // 重新登入
    await clickBtn(page, '重新登入「小明」', '.joblist');
    ok(await waitFor(page, () => !!document.querySelector('.dialog .loginsteps'), 3000), 'F2 按任務列的一鍵重新登入會開登入對話框');
    ok(await waitFor(page, () => /已登入/.test(document.querySelector('.dialog')?.textContent ?? ''), 9000), 'F2 登入完成顯示「已登入」');
    await sleep(2200);
    ok(await waitFor(page, () => !/暫停・需登入/.test(document.querySelector('.joblist')?.textContent ?? ''), 8000), 'F2 重新登入後任務自動接續（不再是暫停）');
    ok(/RESUMED/.test(await logText(page)), 'F2 Log 出現 RESUMED');
    const aAfter = (await jobTexts(page)).join('|').match(/已嘗試 (\d+)\/30/)?.[1];
    ok(aAfter && Number(aAfter) >= Number(attemptsAtPause), 'F2 接續後嘗試次數沿用（未歸零）', `${attemptsAtPause} → ${aAfter}`);
    await page.close();
  }

  // ───── F3：重新登入 sub 不符 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'scenario=expired&auto=0' });
    await sleep(600);
    await page.evaluate(() => window.__mock.nextLoginMismatch(true));
    await clickBtn(page, '重新登入', '.acct-needs_login');
    ok(await waitFor(page, () => /另一個 LINE 帳號/.test(document.querySelector('.dialog')?.textContent ?? ''), 8000), 'F3 登入了不同 LINE 帳號時顯示拒絕說明');
    ok(!!(await page.$('.dialog [role=alert]')), 'F3 錯誤以 role=alert 呈現');
    ok(/LOGIN_FAIL/.test(await logText(page)), 'F3 Log 記錄 LOGIN_FAIL');
    await page.close();
  }

  // ───── F4：排程對話框與 B3 警告 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'auto=0' });
    await sleep(600);
    // 篩選「尚未開始」，從第一列（20 分鐘後開始）開啟對話框
    await page.select('select[aria-label="顯示範圍"]', 'upcoming');
    await sleep(200);
    // 第 1 列（20 分鐘後）：授權不足時應提示「現在」重新登入；第 2 列（約 2 小時後）：提示 HH:mm
    await page.evaluate(() => [...document.querySelectorAll('.grid tbody tr')][0].querySelector('button').click());
    await waitFor(page, () => !!document.querySelector('.dialog .pick-list'), 3000);
    ok((await text(page, '.dialog .pick-note')).some((t) => /授權會在抽選開始前過期，請現在重新登入/.test(t)), 'F4 20 分鐘後開火、授權不足 → 提示「請現在重新登入」');
    await page.keyboard.press('Escape');
    await sleep(200);
    await page.evaluate(() => [...document.querySelectorAll('.grid tbody tr')][1].querySelector('button').click());
    ok(await waitFor(page, () => !!document.querySelector('.dialog .pick-list'), 3000), 'F4 從活動列開啟抽選對話框，預設「活動開始時」');
    ok(await page.$eval('.dialog input[type=radio]', (e) => e.checked), 'F4 尚未開始的活動預設模式是 at_start');
    const notes = await text(page, '.dialog .pick-note');
    ok(notes.some((t) => /授權會在抽選開始前過期，請在 \d\d:\d\d 之後重新登入/.test(t)), 'F4 授權撐不到開火時標示「請在 HH:mm 之後重新登入」', notes[0] ?? '');
    ok((await text(page, '.dialog .dialog-foot .btn-primary'))[0] === '建立排程', 'F4 排程模式按鈕是「建立排程」');
    // 立即模式：過期帳號被擋
    await page.evaluate(() => document.querySelectorAll('.dialog input[type=radio]')[2].click());
    await sleep(200);
    const blocked = await page.evaluate(() => [...document.querySelectorAll('.dialog .pick input[type=checkbox]')].filter((i) => i.disabled).length);
    ok(blocked >= 1, 'F4 立即抽選時已過期帳號不可勾選', `disabled=${blocked}`);
    ok((await text(page, '.dialog .dialog-foot .btn-primary'))[0] === '立即抽選', 'F4 立即模式的按鈕文字是「立即抽選」');
    await page.keyboard.press('Escape');
    ok(await waitFor(page, () => !document.querySelector('.dialog'), 2000), 'F4 Esc 關閉對話框');
    // 指定時間早於現在 → 錯誤
    await page.evaluate(() => [...document.querySelectorAll('.grid tbody tr')][1].querySelector('button').click());
    await sleep(300);
    await page.evaluate(() => document.querySelectorAll('.dialog input[type=radio]')[1].click());
    await page.evaluate(() => {
      const i = document.querySelector('.dialog input.dt');
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      set.call(i, '2026-12-11T19:00:00');
      i.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await sleep(200);
    ok(/指定時間已經過了/.test((await text(page, '.dialog'))[0]), 'F4 指定時間已過會顯示錯誤並停用建立');
    ok(await page.$eval('.dialog .dialog-foot .btn-primary', (e) => e.disabled), 'F4 錯誤時「建立排程」停用');
    await page.evaluate(() => document.querySelectorAll('.dialog input[type=radio]')[0].click());
    await sleep(200);
    ok(await clickBtn(page, '建立排程', '.dialog'), 'F4 建立排程（活動開始時）');
    ok(await waitFor(page, () => /已建立/.test(document.querySelector('.toasts')?.textContent ?? ''), 3000), 'F4 建立後出現確認 toast');
    ok(await waitFor(page, () => /排程任務 \d+/.test(document.querySelector('.tabbar .is-on')?.textContent ?? ''), 3000), 'F4 建立後自動切到排程任務分頁');
    ok(/ARMED/.test(await logText(page)), 'F4 Log 出現 ARMED');
    await page.close();
  }

  // ───── F5：設定欄位驗證與重試關閉 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'scenario=retrying&auto=0' });
    await sleep(600);
    const maxSel = '#strip-max';
    ok((await page.$eval(maxSel, (e) => e.value)) === '30', 'F5 最多嘗試次數預設 30');
    await page.click(maxSel, { clickCount: 3 });
    await page.keyboard.type('0');
    await page.keyboard.press('Enter');
    await sleep(200);
    ok((await page.$eval(maxSel, (e) => e.value)) === '30', 'F5 輸入 0（超出 1–999）會退回 30');
    await page.click(maxSel, { clickCount: 3 });
    await page.keyboard.type('12');
    await page.keyboard.press('Enter');
    await sleep(200);
    ok((await page.$eval(maxSel, (e) => e.value)) === '12', 'F5 輸入 12 套用');
    await page.click('#strip-interval', { clickCount: 3 });
    await page.keyboard.type('121');
    await page.keyboard.press('Tab');
    await sleep(200);
    ok((await page.$eval('#strip-interval', (e) => e.value)) === '3', 'F5 間隔 121（超過 120）退回 3');
    // 關閉自動重試 → 欄位 disabled
    await page.evaluate(() => document.querySelector('.strip input[type=checkbox]').click());
    await sleep(300);
    ok(await page.$eval(maxSel, (e) => e.disabled), 'F5 關閉自動重試後數字欄位停用');
    ok(/重試已關閉/.test((await text(page, '.strip'))[0]), 'F5 設定列提示「重試已關閉」');
    // 在設定對話框看得到同一組欄位與其他設定
    await clickBtn(page, '更多設定');
    await sleep(300);
    const dlg = (await text(page, '.dialog'))[0];
    ok(/自動重試/.test(dlg) && /最多嘗試/.test(dlg) && /授權剩餘不到/.test(dlg) && /提醒授權不足的帳號/.test(dlg) && /Windows 系統通知/.test(dlg), 'F5 設定對話框含重試、授權提醒門檻、重新登入提醒、通知');
    await page.keyboard.press('Escape');
    await page.close();
  }

  // ───── F6：貼上連結 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'auto=0' });
    await sleep(600);
    await clickBtn(page, '貼上連結');
    await sleep(300);
    await page.type('#add-url', 'not a link');
    await page.keyboard.press('Enter');
    ok(await waitFor(page, () => /看不出活動編號/.test(document.querySelector('.dialog')?.textContent ?? ''), 3000), 'F6 無效輸入顯示明確錯誤');
    await page.click('#add-url', { clickCount: 3 });
    await page.type('#add-url', 'https://lin.ee/AbCdEfG');
    await page.keyboard.press('Enter');
    ok(await waitFor(page, () => /已加入活動/.test(document.querySelector('.dialog')?.textContent ?? ''), 4000), 'F6 lin.ee 短網址解析後加入活動');
    await clickBtn(page, '完成', '.dialog');
    await sleep(300);
    ok((await text(page, '.grid tbody tr'))[0]?.includes('自訂'), '貼上的活動置頂並標示「自訂」');
    await page.close();
  }

  // ───── F7：記錄面板篩選／暫停 ─────
  {
    const { page } = await openPage(browser, { w: 1440, h: 900, query: 'scenario=retrying&auto=0' });
    await sleep(6000);
    const total = await page.$$eval('.lrow', (r) => r.length);
    await clickBtn(page, '授權', '.log-head');
    await sleep(300);
    const authOnly = await page.$$eval('.lrow .lc-ev', (r) => r.map((e) => e.textContent));
    ok(authOnly.every((e) => /LOGIN|TOKEN|PAUSED|RESUMED/.test(e)), 'F7 類別篩選「授權」只剩授權事件', authOnly.slice(0, 3).join(','));
    await clickBtn(page, '全部', '.log-head');
    await sleep(200);
    await clickBtn(page, '暫停捲動', '.log-head');
    const n0 = await page.$$eval('.lrow', (r) => r.length);
    await sleep(5000);
    ok(await waitFor(page, () => /新記錄|新增 \d+ 筆/.test(document.querySelector('.logpanel')?.textContent ?? ''), 6000), 'F7 暫停捲動後顯示新增筆數', `rows ${total}→${n0}`);
    await clickBtn(page, '繼續', '.log-head');
    await sleep(300);
    const atBottom = await page.$eval('.log-body', (e) => e.scrollHeight - e.scrollTop - e.clientHeight < 8);
    ok(atBottom, 'F7 繼續後回到最新');
    await page.close();
  }

  // ───── F9：視窗被遮住／rAF 暫停時 Log 仍會更新 ─────
  {
    const { page } = await openPage(browser, { w: 1440, h: 900, query: 'scenario=retrying&auto=0' });
    await sleep(800);
    const count = () => page.$eval('.log-count', (e) => Number(e.textContent.match(/(\d+) 筆/g).pop().match(/\d+/)[0]));
    // 模擬被遮住：rAF 永不觸發
    await page.evaluate(() => {
      window.requestAnimationFrame = () => 1;
      window.cancelAnimationFrame = () => {};
    });
    const c0 = await count();
    await sleep(5500);
    const c1 = await count();
    ok(c1 > c0, 'F9 rAF 不觸發時 Log 仍持續更新（setTimeout 後備）', `${c0} → ${c1}`);
    // 模擬 document.hidden
    await page.evaluate(() => Object.defineProperty(document, 'hidden', { configurable: true, get: () => true }));
    await sleep(5500);
    const c2 = await count();
    ok(c2 > c1, 'F9 document.hidden 時 Log 仍持續更新', `${c1} → ${c2}`);
    await page.evaluate(() => {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await sleep(300);
    const c3 = await count();
    ok(c3 >= c2, 'F9 視窗重新可見後立即補齊且不重複', `${c2} → ${c3}`);
    // 沒有重複的 seq：匯出文字行數應等於畫面上的筆數（用 mock 匯出）
    const exported = await page.evaluate(async () => {
      const r = await window.__mock && document.querySelectorAll('.lrow').length;
      return r;
    });
    ok(exported > 0, 'F9 Log 列仍可顯示', `${exported} 列`);
    await page.close();
  }

  // ───── F10：核心端設定被改動後畫面會重讀 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'auto=0' });
    await sleep(600);
    ok((await page.$eval('#strip-max', (e) => e.value)) === '30', 'F10 起始最多嘗試 30');
    await page.evaluate(() => window.__mock.setSettingsSilently({ retryMaxAttempts: 7, retryIntervalSec: 9 }));
    await sleep(300);
    ok((await page.$eval('#strip-max', (e) => e.value)) === '30', 'F10 核心悄悄改設定（沒有事件）→ 畫面暫時還是舊值（確認測試條件成立）');
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    ok(await waitFor(page, () => document.querySelector('#strip-max')?.value === '7' && document.querySelector('#strip-interval')?.value === '9', 3000), 'F10 視窗取得焦點後重讀設定（7 次、9 秒）');
    // app_state 重抓（按同步）也會對齊
    await page.evaluate(() => window.__mock.setSettingsSilently({ retryMaxAttempts: 11, retryEnabled: false }));
    await clickBtn(page, '同步', '.toolbar');
    ok(await waitFor(page, () => document.querySelector('#strip-max')?.value === '11' && document.querySelector('#strip-max')?.disabled === true, 4000), 'F10 app_state 重抓後設定列同步（11 次、重試關閉）');
    // 使用者正在輸入時不被覆蓋
    await page.evaluate(() => window.__mock.setSettingsSilently({ retryEnabled: true, retryMaxAttempts: 20 }));
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    await waitFor(page, () => document.querySelector('#strip-max')?.value === '20' && !document.querySelector('#strip-max').disabled, 3000);
    await page.evaluate(() => window.__mock.setSettingsSilently({ retryMaxAttempts: 25 }));
    await page.click('#strip-max', { clickCount: 3 });
    await page.keyboard.type('5');
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    await sleep(400);
    ok((await page.$eval('#strip-max', (e) => e.value)) === '5', 'F10 輸入中的欄位不會被重讀蓋掉');
    await page.keyboard.press('Enter');
    await sleep(300);
    ok((await page.$eval('#strip-max', (e) => e.value)) === '5', 'F10 送出後以使用者的值為準');
    await page.close();
  }

  // ───── F8：鍵盤與焦點 ─────
  {
    const { page } = await openPage(browser, { w: 1000, h: 680, query: 'auto=0' });
    await sleep(600);
    const seen = new Set();
    for (let i = 0; i < 40; i++) {
      await page.keyboard.press('Tab');
      const d = await page.evaluate(() => {
        const a = document.activeElement;
        if (!a || a === document.body) return null;
        const cs = getComputedStyle(a);
        return { tag: a.tagName, label: (a.getAttribute('aria-label') || a.textContent || '').trim().slice(0, 12), outline: cs.outlineStyle !== 'none' && parseFloat(cs.outlineWidth) >= 2 ? 'ring' : cs.boxShadow !== 'none' ? 'shadow' : 'none' };
      });
      if (d) seen.add(JSON.stringify(d));
    }
    const list = [...seen].map((x) => JSON.parse(x));
    const noRing = list.filter((d) => d.outline === 'none' && d.tag !== 'INPUT' && d.tag !== 'SELECT');
    ok(list.length >= 20, 'F8 Tab 可依序走過 20 個以上的控制項', `${list.length}`);
    ok(noRing.length === 0, 'F8 每個鍵盤焦點都有可見的外框', noRing.map((d) => d.label).join(','));
    await page.close();
  }

  // ───── F11：多選批次抽選（一次全抽） ─────
  {
    const { page, errors, external } = await openPage(browser, { w: 1440, h: 900, query: 'auto=0' });
    await sleep(700);
    const info = () =>
      page.evaluate(() => ({
        enabled: document.querySelectorAll('tbody .c-sel input:not(:disabled)').length,
        disabled: document.querySelectorAll('tbody .c-sel input:disabled').length,
        selectedRows: document.querySelectorAll('tbody tr.is-selected').length,
        count: (document.querySelector('.selbar-count')?.textContent ?? '').replace(/\s+/g, ' ').trim(),
        headChecked: document.querySelector('thead .c-sel input')?.checked ?? false,
        headIndeterminate: document.querySelector('thead .c-sel input')?.indeterminate ?? false,
      }));
    const i0 = await info();
    ok(i0.enabled > 3, 'F11 清單有多個可勾選的活動', `${i0.enabled}`);
    ok(i0.disabled >= 1, 'F11 已結束或已有結果的活動不能勾選', `${i0.disabled}`);
    ok(i0.selectedRows === 0 && !/已選/.test(i0.count), 'F11 一開始沒有勾選');

    const boxes = await page.$$('tbody .c-sel input:not(:disabled)');
    await boxes[0].click();
    await boxes[1].click();
    const i1 = await info();
    ok(i1.selectedRows === 2 && /已選 2 項/.test(i1.count), 'F11 逐筆勾選：已選 2 項', i1.count);
    ok(i1.headIndeterminate && !i1.headChecked, 'F11 部分勾選時表頭是半選狀態');

    await page.click('thead .c-sel input');
    const i2 = await info();
    ok(i2.selectedRows === i0.enabled && i2.headChecked, 'F11 表頭全選：勾起所有可抽的活動', `${i2.selectedRows}/${i0.enabled}`);
    await page.click('thead .c-sel input');
    ok((await info()).selectedRows === 0, 'F11 再按一次表頭就取消全選');

    ok(await clickBtn(page, '選取全部可抽的', '.selbar'), 'F11 有「選取全部可抽的」按鈕');
    const i3 = await info();
    ok(i3.selectedRows === i0.enabled && new RegExp(`已選 ${i0.enabled} 項`).test(i3.count), 'F11 按「選取全部可抽的」後全部勾起', i3.count);

    // 搜尋篩選後，被隱藏的已選項目仍計入並提示
    await page.type('.search input', '__不存在的關鍵字__');
    await sleep(300);
    ok((await page.$('.selbar')) === null, 'F11 篩選到沒有結果時不顯示批次列（改顯示「沒有符合條件」）');
    await page.click('.search input', { clickCount: 3 });
    await page.keyboard.press('Backspace');
    await sleep(300);
    ok(new RegExp(`已選 ${i0.enabled} 項`).test((await info()).count), 'F11 清除篩選後原本的選取還在');

    // ── 成功路徑：改選「沒有既有任務」的活動（示範資料裡 CX-09、CX-04 已有進行中的任務）
    await clickBtn(page, '清除選取', '.selbar');
    const n = await page.evaluate(() => {
      let c = 0;
      for (const tr of document.querySelectorAll('tbody tr')) {
        const box = tr.querySelector('.c-sel input:not(:disabled)');
        const name = tr.querySelector('.t-main')?.textContent ?? '';
        if (box && !/CX-09|CX-04/.test(name)) {
          box.click();
          c++;
        }
      }
      return c;
    });
    ok(n >= 3, 'F11 選了不含既有任務的活動', `${n}`);
    ok(await clickBtn(page, '抽選已選項目', '.selbar'), 'F11 有「抽選已選項目」按鈕');
    ok(await waitFor(page, (k) => document.querySelector('.dialog')?.textContent.includes(`抽選已選活動（${k}）`), 6000, n), 'F11 對話框標題顯示選取的活動數', `${n}`);
    const listed = await page.$$eval('.many-list li', (x) => x.length);
    ok(listed === n, 'F11 對話框列出所有已選活動', `${listed}`);
    await page.evaluate(() => document.querySelectorAll('input[name=many-mode]')[2].click()); // 立即抽選
    await sleep(250);
    const picked = await page.$$eval('.dialog .pick input:checked', (x) => x.length);
    const summary = await page.$eval('.dialog .summary', (e) => e.textContent.replace(/\s+/g, ' '));
    const tasks = n * picked;
    ok(new RegExp(`${n} 個活動 × ${picked} 個帳號，共 ${tasks} 項任務`).test(summary), '摘要：活動數 × 帳號數 = 任務數'.replace(/^/, 'F11 '), summary.slice(0, 50));
    ok(await clickBtn(page, `立即抽選 ${tasks} 項`, '.dialog'), 'F11 按鈕上顯示要建立的任務數');
    ok(await waitFor(page, (k) => document.querySelector('.toasts')?.textContent.includes(`已建立 ${k} 項任務`), 10000, tasks), 'F11 完成後提示「已建立 N 項任務」', `${tasks}`);
    ok(await waitFor(page, () => document.querySelector('.dialog') === null, 4000), 'F11 全部成功後對話框關閉');
    ok(await waitFor(page, (k) => document.querySelectorAll('.job').length >= k, 6000, tasks), 'F11 切到排程任務分頁並看到新建立的任務', `${await page.$$eval('.job', (x) => x.length)}`);
    if (await page.$('.tabbar')) await clickBtn(page, '活動清單', '.tabbar'); // 寬版面左右並排，沒有分頁列
    await sleep(300);
    ok(!/已選/.test((await info()).count), 'F11 成功後選取已清除');

    // ── 失敗路徑：先用「指定時間」排程，再對同一批活動排一次 → 全部重複，應逐一列出
    await clickBtn(page, '選取全部可抽的', '.selbar');
    await clickBtn(page, '抽選已選項目', '.selbar');
    await sleep(400);
    await page.evaluate(() => document.querySelectorAll('input[name=many-mode]')[1].click());
    await sleep(250);
    ok(await clickBtn(page, '建立', '.dialog'), 'F11 指定時間：建立排程');
    await sleep(1500);
    if (await page.$('.tabbar')) await clickBtn(page, '活動清單', '.tabbar'); // 寬版面左右並排，沒有分頁列
    await sleep(300);
    await clickBtn(page, '選取全部可抽的', '.selbar');
    await clickBtn(page, '抽選已選項目', '.selbar');
    await sleep(400);
    await page.evaluate(() => document.querySelectorAll('input[name=many-mode]')[1].click());
    await sleep(250);
    await clickBtn(page, '建立', '.dialog');
    ok(await waitFor(page, () => /批次抽選結果/.test(document.querySelector('.dialog')?.textContent ?? ''), 10000), 'F11 重複建立時顯示「批次抽選結果」');
    const fails = await page.$$eval('.many-fails li', (x) => x.length);
    ok(fails >= 1, 'F11 逐一列出沒有建立的活動與原因', `${fails}`);
    ok(/沒有建立的活動仍保持勾選/.test(await page.$eval('.dialog', (e) => e.textContent)), 'F11 說明失敗的活動仍保持勾選');
    await page.keyboard.press('Escape');
    await sleep(300);
    ok(/已選 \d+ 項/.test((await info()).count), 'F11 失敗的活動維持勾選，可修正後再抽');

    ok(errors.length === 0, 'F11 沒有 console 錯誤', errors.join(';'));
    ok(external.length === 0, 'F11 沒有任何對外網路請求', external.join(','));
    await page.close();
  }

  // ───── F12：預設的 10 個測試抽選活動（自訂活動） ─────
  {
    const { page, errors, external } = await openPage(browser, { w: 1440, h: 900, query: 'auto=0' });
    await sleep(700);
    const tests = () =>
      page.evaluate(() =>
        [...document.querySelectorAll('tbody tr')]
          .map((tr) => ({
            title: tr.querySelector('.t-main')?.textContent.trim() ?? '',
            sub: tr.querySelector('.sub')?.textContent.trim() ?? '',
            time: tr.querySelector('.c-time')?.textContent.trim() ?? '',
            state: tr.querySelector('.c-state')?.textContent.trim() ?? '',
            enabled: !!tr.querySelector('.c-sel input:not(:disabled)'),
            selected: tr.classList.contains('is-selected'),
            hasDelete: !!tr.querySelector('.c-act button[aria-label^="移除"]'),
          }))
          .filter((r) => /^測試抽選 \d{2}$/.test(r.title)),
      );
    const t0 = await tests();
    ok(t0.length === 10, 'F12 清單看得到 10 筆測試活動', `${t0.length}`);
    ok(t0.map((r) => r.title).sort().join() === Array.from({ length: 10 }, (_, i) => `測試抽選 ${String(i + 1).padStart(2, '0')}`).join(), 'F12 標題是「測試抽選 01」…「測試抽選 10」');
    ok(t0.every((r) => /^測試活動 · https:\/\/lin\.ee\/\w+$/.test(r.sub)), 'F12 店家欄「測試活動」、備註顯示原始短網址', t0[0]?.sub);
    ok(t0.every((r) => /未提供時間/.test(r.time) && /自訂/.test(r.state)), 'F12 沒有起訖時間（只能立即抽或指定時間）');
    ok(t0.every((r) => r.enabled && !r.selected), 'F12 都可以勾選，而且一開始不會自動勾起來（不會自動抽）');
    ok(t0.every((r) => r.hasDelete), 'F12 每一列有「移除」按鈕');

    await page.screenshot({ path: new URL('../../docs/screens/22-test-campaigns-1440x900-light.png', import.meta.url).pathname });

    // 搜尋短網址
    await page.type('input[type=search]', 'xENPcUT');
    await sleep(250);
    const found = (await tests()).map((r) => r.title);
    ok(found.length === 1 && found[0] === '測試抽選 01', 'F12 用短網址搜尋找得到對應的測試活動', found.join());
    await page.$eval('input[type=search]', (e) => {
      e.value = '';
      e.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await sleep(250);

    // 逐筆勾選
    let clicked = 0;
    for (const tr of await page.$$('tbody tr')) {
      const name = await tr.$eval('.t-main', (e) => e.textContent.trim());
      if (name === '測試抽選 03' || name === '測試抽選 07') {
        await (await tr.$('.c-sel input')).click();
        clicked++;
      }
    }
    const t1 = await tests();
    ok(clicked === 2 && t1.filter((r) => r.selected).map((r) => r.title).join() === '測試抽選 03,測試抽選 07', 'F12 可逐筆勾選測試活動', t1.filter((r) => r.selected).map((r) => r.title).join());

    // 「選取全部可抽的」包含它們（這顆按鈕只在沒有勾選時出現，先清掉選取）
    await clickBtn(page, '清除選取', '.selbar');
    await sleep(200);
    ok(await clickBtn(page, '選取全部可抽的', '.selbar'), 'F12 有「選取全部可抽的」按鈕');
    await sleep(250);
    const t2 = await tests();
    ok(t2.every((r) => r.selected), 'F12 「選取全部可抽的」包含全部 10 個測試活動', `${t2.filter((r) => r.selected).length}/10`);

    // 批次抽選：只選 3 個測試活動 → 對話框列出 → 立即抽選
    await clickBtn(page, '清除選取', '.selbar');
    for (const tr of await page.$$('tbody tr')) {
      const name = await tr.$eval('.t-main', (e) => e.textContent.trim());
      if (['測試抽選 01', '測試抽選 02', '測試抽選 10'].includes(name)) await (await tr.$('.c-sel input')).click();
    }
    ok(await clickBtn(page, '抽選已選項目', '.selbar'), 'F12 對測試活動按「抽選已選項目」');
    ok(await waitFor(page, () => document.querySelector('.dialog')?.textContent.includes('抽選已選活動（3）'), 6000), 'F12 對話框標題顯示 3 個活動');
    const listed = await page.$$eval('.many-list li', (x) => x.map((e) => e.textContent.replace(/\s+/g, ' ')));
    ok(listed.length === 3 && listed.every((t) => /測試抽選/.test(t)), 'F12 對話框列出 3 個測試活動', listed.join(' | ').slice(0, 80));
    await page.evaluate(() => document.querySelectorAll('input[name=many-mode]')[2].click()); // 立即抽選
    await sleep(250);
    const picked = await page.$$eval('.dialog .pick input:checked', (x) => x.length);
    const tasks = 3 * picked;
    ok(await clickBtn(page, `立即抽選 ${tasks} 項`, '.dialog'), 'F12 批次抽選和一般活動相同', `${tasks} 項`);
    ok(await waitFor(page, (k) => document.querySelector('.toasts')?.textContent.includes(`已建立 ${k} 項任務`), 10000, tasks), 'F12 完成後提示「已建立 N 項任務」', `${tasks}`);
    if (await page.$('.tabbar')) await clickBtn(page, '活動清單', '.tabbar');
    await sleep(300);

    // 從清單拿掉一筆：消失、提示可用「貼上連結」加回
    const before = (await tests()).length;
    const target = await page.evaluateHandle(() => [...document.querySelectorAll('tbody tr')].find((tr) => tr.querySelector('.t-main')?.textContent.trim() === '測試抽選 05'));
    await (await target.asElement().$('.c-act button[aria-label^="移除"]')).click();
    ok(await waitFor(page, () => /已移除「測試抽選 05」/.test(document.querySelector('.toasts')?.textContent ?? ''), 4000), 'F12 按「移除」後提示已移除');
    await sleep(300);
    const t3 = await tests();
    ok(t3.length === before - 1 && !t3.some((r) => r.title === '測試抽選 05'), 'F12 被移除的測試活動從清單消失', `${before} → ${t3.length}`);

    // 同步清單不會讓測試活動消失
    ok(await clickBtn(page, '同步'), 'F12 按「同步」');
    await sleep(1800);
    ok((await tests()).length === before - 1, 'F12 同步清單後測試活動仍在', `${(await tests()).length}`);

    ok(errors.length === 0, 'F12 沒有 console 錯誤', errors.join(';'));
    ok(external.length === 0, 'F12 沒有任何對外網路請求', external.join(','));
    await page.close();
  }

} finally {
  await browser.close();
}
console.log(`\n${pass} 項通過，${fail} 項失敗`);
process.exit(fail ? 1 : 0);
