// 對畫面上所有可見文字抽樣計算對比度（WCAG 2.x），列出低於 4.5:1（大字 3:1）的元素。需要先 `npm run dev`。
import { loadPuppeteer, openPage, sleep } from './lib.mjs';

const puppeteer = loadPuppeteer();
const browser = await puppeteer.launch({ headless: 'shell' });
let bad = 0;
let checked = 0;
const cases = [
  ['normal', 'light', 1000, 680, ''],
  ['normal', 'dark', 1000, 680, ''],
  ['retrying', 'light', 1440, 900, ''],
  ['expired', 'dark', 1440, 900, ''],
  ['dialog-arm', 'light', 1000, 680, 'arm'],
  ['dialog-arm', 'dark', 1000, 680, 'arm'],
  ['dialog-settings', 'dark', 1000, 680, 'settings'],
];
for (const [scenario, theme, w, h, dlg] of cases) {
  const { page } = await openPage(browser, { w, h, theme, query: `scenario=${scenario.startsWith('dialog') ? 'normal' : scenario}&auto=0` });
  await sleep(1500);
  if (dlg === 'arm') {
    await page.evaluate(() => [...document.querySelectorAll('button')].find((b) => b.textContent.includes('排程抽選'))?.click());
    await sleep(400);
  } else if (dlg === 'settings') {
    await page.evaluate(() => [...document.querySelectorAll('.toolbar button')].find((b) => b.textContent.includes('設定'))?.click());
    await sleep(400);
  }
  if (process.env.SELFTEST) await page.addStyleTag({ content: '.muted, .sub { color: #c8ccd0 !important }' });
  const res = await page.evaluate(() => {
    const parse = (str) => {
      const m = str.match(/rgba?\(([^)]+)\)/);
      if (m) {
        const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
        return { r: p[0], g: p[1], b: p[2], a: p[3] ?? 1 };
      }
      const c = str.match(/color\(srgb ([^)]+)\)/);
      if (c) {
        const p = c[1].split(/[ /]+/).filter(Boolean).map(Number);
        return { r: p[0] * 255, g: p[1] * 255, b: p[2] * 255, a: p[3] ?? 1 };
      }
      return { r: 255, g: 255, b: 255, a: 0 };
    };
    const over = (top, bot) => {
      const a = top.a + bot.a * (1 - top.a);
      if (a === 0) return { r: 0, g: 0, b: 0, a: 0 };
      return { r: (top.r * top.a + bot.r * bot.a * (1 - top.a)) / a, g: (top.g * top.a + bot.g * bot.a * (1 - top.a)) / a, b: (top.b * top.a + bot.b * bot.a * (1 - top.a)) / a, a };
    };
    const bgOf = (el) => {
      const chain = [];
      for (let e = el; e; e = e.parentElement) chain.push(parse(getComputedStyle(e).backgroundColor));
      let acc = { r: 255, g: 255, b: 255, a: 1 };
      for (let i = chain.length - 1; i >= 0; i--) acc = over(chain[i], acc);
      return acc;
    };
    const lum = ({ r, g, b }) => {
      const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
    };
    const out = [];
    let n = 0;
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const t = walker.currentNode;
      if (!t.textContent.trim()) continue;
      const el = t.parentElement;
      if (!el || el.closest('[disabled], .is-disabled, .sr') || el.closest('script,style')) continue;
      const cs = getComputedStyle(el);
      if (cs.visibility === 'hidden' || cs.display === 'none' || +cs.opacity === 0) continue;
      const rect = el.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;
      const fg0 = parse(cs.color);
      const bg = bgOf(el);
      const fg = over(fg0, bg);
      const L1 = lum(fg);
      const L2 = lum(bg);
      const ratio = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05);
      const size = parseFloat(cs.fontSize);
      const bold = +cs.fontWeight >= 700;
      const large = size >= 24 || (size >= 18.66 && bold);
      n++;
      if (ratio < (large ? 3 : 4.5)) out.push({ text: t.textContent.trim().slice(0, 24), ratio: +ratio.toFixed(2), cls: el.className?.toString().slice(0, 30) });
    }
    return { n, out };
  });
  checked += res.n;
  bad += res.out.length;
  console.log(`${scenario} ${theme} ${w}x${h}: 檢查 ${res.n} 段文字，低於標準 ${res.out.length}`);
  for (const o of res.out.slice(0, 12)) console.log('   ', JSON.stringify(o));
  await page.close();
}
await browser.close();
console.log(`合計檢查 ${checked} 段文字，不合格 ${bad}`);
process.exit(bad ? 1 : 0);
