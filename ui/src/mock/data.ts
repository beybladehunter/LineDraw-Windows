// mock 假資料。全部是虛構的：活動編號、店名組合、帳號名稱都不對應任何真實資料。
import type { Campaign } from '../types';

export function mulberry32(seed: number) {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const MIN = 60_000;
const HOUR = 3_600_000;
const DAY = 86_400_000;

const STORES: [string, string][] = [
  ['台北市', '信義 A11 店'],
  ['台北市', '西門町店'],
  ['新北市', '板橋大遠百店'],
  ['新北市', '林口三井店'],
  ['桃園市', '桃園統領店'],
  ['新竹市', '新竹巨城店'],
  ['台中市', '台中大遠百店'],
  ['台中市', '台中三井店'],
  ['台南市', '台南南紡店'],
  ['高雄市', '高雄夢時代店'],
  ['高雄市', '高雄漢神店'],
  ['宜蘭縣', '宜蘭羅東店'],
];

const PRODUCTS = [
  'BEYBLADE X BX-23 對戰組',
  'BEYBLADE X UX-07 限定組',
  'BEYBLADE X CX-04 新品',
  'BEYBLADE X BX-00 起始套組',
  'BEYBLADE X UX-11 競技場組',
  'BEYBLADE X CX-09 預購組',
];

export function fakeKey(seedStr: string): string {
  // 26 碼大寫英數，前綴 01MOCK 明確標示為假資料
  let h = 2166136261;
  for (const ch of seedStr) h = Math.imul(h ^ ch.charCodeAt(0), 16777619) >>> 0;
  const rnd = mulberry32(h);
  const chars = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
  let s = '01MOCK';
  while (s.length < 26) s += chars[Math.floor(rnd() * chars.length)];
  return s;
}

/** 預設的測試抽選活動（核心端 `testcampaigns.rs` 內建 10 筆）。mock 只顯示相同的名稱與短網址，活動編號仍用 01MOCK 假編號。 */
export const TEST_SHORT_URLS = [
  'https://lin.ee/xENPcUT',
  'https://lin.ee/SqIrVmW',
  'https://lin.ee/p6ZCIu7',
  'https://lin.ee/Pb7KZZi',
  'https://lin.ee/V7HPOZG',
  'https://lin.ee/qcqE87f',
  'https://lin.ee/wPRx2xg',
  'https://lin.ee/y3H6hk0',
  'https://lin.ee/8xJUt0r',
  'https://lin.ee/96fUUYg',
];

export function makeTestCampaigns(): Campaign[] {
  return TEST_SHORT_URLS.map((url, i) => ({
    key: fakeKey(`test-campaign-${i + 1}`),
    title: `測試抽選 ${String(i + 1).padStart(2, '0')}`,
    store: '測試活動',
    note: url,
    source: 'custom',
    myStatus: null,
  }));
}

export function makeFunboxCampaigns(now: number, rnd: () => number): Campaign[] {
  const out: Campaign[] = [];
  const mk = (i: number, startMs: number, endMs: number, myStatus: Campaign['myStatus'] = null) => {
    const [city, store] = STORES[i % STORES.length];
    const product = PRODUCTS[(i * 5 + 2) % PRODUCTS.length];
    out.push({
      key: fakeKey(`funbox-${i}`),
      title: `【Funbox ${store}】${product} 抽選`,
      city,
      store: `Funbox ${store}`,
      product,
      startMs,
      endMs,
      source: 'funbox',
      myStatus,
    });
  };
  // 即將開始（第 0 筆：20 分鐘後，排程示範用）
  mk(6, now + 20 * MIN, now + 20 * MIN + 2 * DAY);
  mk(2, now + 2 * HOUR, now + 2 * HOUR + DAY);
  mk(9, now + 5 * HOUR + 30 * MIN, now + DAY + 5 * HOUR);
  mk(0, now + DAY + 3 * HOUR, now + 2 * DAY + 3 * HOUR);
  mk(4, now + 2 * DAY, now + 3 * DAY);
  mk(11, now + 3 * DAY + 2 * HOUR, now + 4 * DAY);
  mk(7, now + 5 * DAY, now + 6 * DAY);
  // 進行中
  mk(3, now - 3 * HOUR, now + 40 * MIN, 'pending');
  mk(1, now - 5 * HOUR, now + 6 * HOUR, 'lost');
  mk(8, now - 26 * HOUR, now + 4 * HOUR, 'won');
  mk(10, now - 2 * HOUR, now + 22 * HOUR);
  mk(5, now - 10 * HOUR, now + 14 * HOUR, 'review');
  mk(2, now - 40 * MIN, now + 9 * HOUR);
  mk(0, now - 20 * HOUR, now + 28 * HOUR);
  // 已結束
  for (let i = 0; i < 9; i++) {
    const endAgo = (3 + i * 7) * HOUR + Math.floor(rnd() * HOUR);
    const st: Campaign['myStatus'][] = [null, 'lost', null, 'won', null, 'lost', null, null, 'lost'];
    mk(i + 3, now - endAgo - DAY, now - endAgo, st[i]);
  }
  // 讓同一店同一商品的 key 不重複
  const seen = new Set<string>();
  out.forEach((c, i) => {
    let k = c.key;
    if (seen.has(k)) k = fakeKey(`funbox-dup-${i}`);
    c.key = k;
    seen.add(k);
  });
  return out;
}

export function makeHunterCampaigns(now: number): Campaign[] {
  const mk = (i: number, city: string, store: string, product: string, startMs: number, endMs: number): Campaign => ({
    key: fakeKey(`hunter-${i}`),
    title: `${store} ${product}`,
    city,
    store,
    product,
    startMs,
    endMs,
    source: 'hunter',
    myStatus: null,
  });
  return [
    mk(1, '台北市', 'Funbox 信義 A11 店', 'BEYBLADE X UX-07 限定組', now + 3 * HOUR, now + 27 * HOUR),
    mk(2, '台中市', 'Funbox 台中大遠百店', 'BEYBLADE X CX-04 新品', now - HOUR, now + 11 * HOUR),
    mk(3, '高雄市', 'Funbox 高雄夢時代店', 'BEYBLADE X BX-23 對戰組', now + DAY, now + 2 * DAY),
  ];
}

export const NAME_POOL = ['嘉嘉', 'Yuki', '阿凱', '雅婷', 'Leo', '小雨'];
