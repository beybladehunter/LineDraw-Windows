// 在 mock 模式截圖，輸出到 docs/screens/。需要先 `npm run dev`（port 1420）。
// 用法：node scripts/screenshots.mjs [名稱關鍵字]
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadPuppeteer, openPage, sleep } from './lib.mjs';

const OUT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../docs/screens');
fs.mkdirSync(OUT, { recursive: true });

const click = (page, label, scope = 'body') =>
  page.evaluate(
    (label, scope) => {
      const b = [...document.querySelector(scope).querySelectorAll('button')].find((x) => x.textContent.trim().includes(label) && !x.disabled);
      b?.click();
      return !!b;
    },
    label,
    scope,
  );
const rowButton = (page, i) => page.evaluate((i) => [...document.querySelectorAll('.grid tbody tr')][i].querySelector('button').click(), i);

const S = (w, h, theme) => ({ w, h, theme });
const cases = [
  // 一般狀態：四種組合
  ...[[1000, 680, 'light'], [1000, 680, 'dark'], [1440, 900, 'light'], [1440, 900, 'dark']].map(([w, h, theme]) => ({ id: '01-main', ...S(w, h, theme), query: 'auto=0', wait: 800 })),
  { id: '02-jobs-tab', ...S(1000, 680, 'light'), query: 'auto=0', setup: (p) => click(p, '排程任務', '.tabbar') },
  { id: '02-jobs-tab', ...S(1000, 680, 'dark'), query: 'auto=0', setup: (p) => click(p, '排程任務', '.tabbar') },
  { id: '03-first-run', ...S(1000, 680, 'light'), query: 'scenario=firstrun' },
  { id: '03-first-run', ...S(1440, 900, 'dark'), query: 'scenario=firstrun' },
  { id: '04-source-hunter-empty', ...S(1000, 680, 'light'), query: 'scenario=hunter-empty&auto=0' },
  { id: '05-sync-error', ...S(1000, 680, 'dark'), query: 'scenario=syncerror&auto=0' },
  { id: '05-sync-error', ...S(1440, 900, 'light'), query: 'scenario=syncerror&auto=0' },
  { id: '06-retrying-503', ...S(1440, 900, 'light'), query: 'scenario=retrying&auto=0', wait: 7500 },
  { id: '06-retrying-503', ...S(1000, 680, 'dark'), query: 'scenario=retrying&auto=0', wait: 7500, setup: (p) => click(p, '排程任務', '.tabbar') },
  { id: '07-token-expiring', ...S(1000, 680, 'light'), query: 'scenario=expiring&auto=0', wait: 1500 },
  { id: '07-token-expiring', ...S(1440, 900, 'dark'), query: 'scenario=expiring&auto=0', wait: 1500 },
  { id: '08-token-expired-paused', ...S(1000, 680, 'light'), query: 'scenario=expired&auto=0', setup: (p) => click(p, '排程任務', '.tabbar') },
  { id: '08-token-expired-paused', ...S(1440, 900, 'dark'), query: 'scenario=expired&auto=0' },
  {
    id: '09-dialog-arm-at-start',
    ...S(1000, 680, 'light'),
    query: 'auto=0',
    setup: async (p) => {
      await p.select('select[aria-label="顯示範圍"]', 'upcoming');
      await sleep(150);
      await rowButton(p, 1);
    },
  },
  {
    id: '09-dialog-arm-at-start',
    ...S(1000, 680, 'dark'),
    query: 'auto=0',
    setup: async (p) => {
      await p.select('select[aria-label="顯示範圍"]', 'upcoming');
      await sleep(150);
      await rowButton(p, 0);
    },
  },
  {
    id: '10-dialog-arm-now',
    ...S(1000, 680, 'light'),
    query: 'auto=0',
    setup: async (p) => {
      await click(p, '排程抽選');
      await sleep(250);
    },
  },
  {
    id: '11-dialog-add-campaign-error',
    ...S(1000, 680, 'light'),
    query: 'auto=0',
    setup: async (p) => {
      await click(p, '貼上連結');
      await sleep(250);
      await p.type('#add-url', 'line.me/oops');
      await p.keyboard.press('Enter');
      await sleep(300);
    },
  },
  {
    id: '12-dialog-settings',
    ...S(1000, 680, 'light'),
    query: 'auto=0',
    setup: async (p) => {
      await click(p, '設定', '.toolbar');
      await sleep(250);
    },
  },
  {
    id: '12-dialog-settings',
    ...S(1000, 680, 'dark'),
    query: 'auto=0',
    setup: async (p) => {
      await click(p, '設定', '.toolbar');
      await sleep(250);
    },
  },
  {
    id: '13-dialog-login',
    ...S(1000, 680, 'light'),
    query: 'scenario=expired&auto=0',
    setup: async (p) => {
      await click(p, '重新登入', '.acct-needs_login');
      await sleep(500);
    },
  },
  {
    id: '14-dialog-login-mismatch',
    ...S(1000, 680, 'dark'),
    query: 'scenario=expired&auto=0',
    setup: async (p) => {
      await p.evaluate(() => window.__mock.nextLoginMismatch(true));
      await click(p, '重新登入', '.acct-needs_login');
      await sleep(3700);
    },
  },
  {
    id: '15-dialog-remove-account',
    ...S(1000, 680, 'light'),
    query: 'auto=0',
    setup: async (p) => {
      await p.evaluate(() => document.querySelector('.acct .menu-wrap button').click());
      await sleep(150);
      await click(p, '移除帳號');
      await sleep(250);
    },
  },
  { id: '16-clock-skew', ...S(1000, 680, 'light'), query: 'scenario=clockskew&auto=0' },
  {
    id: '17-log-filter-paused',
    ...S(1440, 900, 'dark'),
    query: 'scenario=retrying&auto=0',
    wait: 5000,
    setup: async (p) => {
      await click(p, '抽選', '.log-head');
      await click(p, '暫停捲動', '.log-head');
      await sleep(3500);
    },
  },
  {
    id: '18-relogin-resumed',
    ...S(1440, 900, 'light'),
    query: 'scenario=expired&auto=0',
    setup: async (p) => {
      await click(p, '重新登入', '.acct-needs_login');
      await sleep(5200);
    },
  },
  {
    id: '19-log-tall',
    ...S(1440, 900, 'light'),
    query: 'auto=0',
    setup: async (p) => {
      await p.evaluate(() => localStorage.setItem('ld.logH', '520'));
      await p.reload({ waitUntil: 'load' });
      await sleep(1200);
    },
  },
];

const filter = process.argv[2];
const puppeteer = loadPuppeteer();
const browser = await puppeteer.launch({ headless: 'shell' });
let externalTotal = 0;
let errorTotal = 0;
for (const c of cases) {
  if (filter && !c.id.includes(filter)) continue;
  const { page, external, errors } = await openPage(browser, { w: c.w, h: c.h, theme: c.theme, query: c.query });
  await sleep(c.wait ?? 900);
  if (c.setup) await c.setup(page);
  await sleep(500);
  const file = `${c.id}-${c.w}x${c.h}-${c.theme}.png`;
  await page.screenshot({ path: path.join(OUT, file) });
  externalTotal += external.length;
  errorTotal += errors.length;
  console.log('shot', file, external.length ? `external=${external}` : '', errors.length ? `errors=${errors.join(';').slice(0, 200)}` : '');
  await page.close();
}
await browser.close();
console.log(`完成。對外請求 ${externalTotal} 筆，console 錯誤 ${errorTotal} 筆`);
