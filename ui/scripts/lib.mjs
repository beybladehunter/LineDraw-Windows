// 截圖與流程測試共用：啟動 puppeteer、固定時間、擋掉所有對外請求
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';

const require = createRequire(import.meta.url);

export function loadPuppeteer() {
  try {
    return require('puppeteer');
  } catch {
    return require(path.join(os.homedir(), 'node_modules', 'puppeteer'));
  }
}

/** 虛擬的「現在」：2026-12-11 19:40:00（+08:00）。時間照常流動，只是起點固定，讓截圖可重現 */
export const VIRTUAL_NOW = Date.parse('2026-12-11T19:40:00+08:00');

export async function openPage(browser, { w, h, theme = 'light', query = '', base = 'http://localhost:1420', virtualNow = VIRTUAL_NOW }) {
  const page = await browser.newPage();
  await page.setViewport({ width: w, height: h, deviceScaleFactor: 1 });
  await page.emulateMediaFeatures([{ name: 'prefers-color-scheme', value: theme }]);
  await page.emulateTimezone('Asia/Taipei');
  const external = [];
  await page.setRequestInterception(true);
  page.on('request', (req) => {
    const u = req.url();
    if (/^(data:|blob:|about:)/.test(u) || /^https?:\/\/(localhost|127\.0\.0\.1)(:\d+)?\//.test(u)) return req.continue();
    external.push(u);
    req.abort();
  });
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  await page.evaluateOnNewDocument((virtual) => {
    const real = Date.now.bind(Date);
    const shift = virtual - real();
    Date.now = () => real() + shift;
    const RealDate = Date;
    // new Date() 無參數也要跟著位移
    class ShiftedDate extends RealDate {
      constructor(...args) {
        if (args.length === 0) super(real() + shift);
        else super(...args);
      }
    }
    ShiftedDate.now = () => real() + shift;
    // eslint-disable-next-line no-global-assign
    Date = ShiftedDate;
    try {
      localStorage.clear();
    } catch {}
  }, virtualNow);
  await page.goto(`${base}/?seed=7&${query}`, { waitUntil: 'load', timeout: 20000 });
  await page.waitForSelector('.shell, .boot-error', { timeout: 8000 });
  return { page, external, errors };
}

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
