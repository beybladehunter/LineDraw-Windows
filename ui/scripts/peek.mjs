import { loadPuppeteer, openPage, sleep } from './lib.mjs';
const [, , out = '/tmp/peek.png', w = '1000', h = '680', theme = 'light', query = ''] = process.argv;
const puppeteer = loadPuppeteer();
const browser = await puppeteer.launch({ headless: 'shell' });
const { page, external, errors } = await openPage(browser, { w: +w, h: +h, theme, query });
await sleep(1200);
await page.screenshot({ path: out });
console.log('external:', external, 'errors:', errors);
await browser.close();
