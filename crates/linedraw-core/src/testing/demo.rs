//! 示範資料：依「現在」產生相對時間的 Funbox HTML／陀螺獵人 JSON 與假活動，
//! 讓 `mock_demo` 範例與 `tauri dev` 的 mock 模式有東西可抽。活動編號一律以 `01MOCK` 開頭（假資料）。

use super::fake_line::FakeLine;
use std::sync::Arc;

pub const APP: &str = "1654883387-DxN9w07M";

pub fn mock_key(n: usize) -> String {
    format!("01MOCK{:020}", n)
}

pub fn liff_url(key: &str) -> String {
    format!("https://liff.line.me/{APP}/c/{key}")
}

fn taipei(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms + 8 * 3600 * 1000).map(|d| d.format("%Y/%m/%d %H:%M").to_string()).unwrap_or_default()
}

pub struct DemoCampaign {
    pub key: String,
    pub store: String,
    pub city: String,
    pub product: String,
    pub start_ms: Option<i64>,
    pub end_ms: i64,
}

/// 活動配置（相對 `now_ms`）：第 0 筆 3 分鐘後開始、第 1 筆 12 分鐘後、第 2 筆進行中、第 3 筆已結束……
pub fn demo_campaigns(now_ms: i64) -> Vec<DemoCampaign> {
    let m = 60_000;
    let h = 3_600_000;
    let rows = [
        ("台北市", "Funbox 信義 A11 店", "BX-54 凱旋極神", 3 * m, 2 * h),
        ("台北市", "Funbox 西門町店", "CX-20 豪華改造組C", 12 * m, 3 * h),
        ("新北市", "Funbox 板橋大遠百店", "UX-07 限定組", -20 * m, 2 * h),
        ("台中市", "Funbox 台中三井店", "BX-23 對戰組", -3 * h, -5 * m),
        ("高雄市", "Funbox 夢時代店", "BX-00 起始套組", 2 * h, 26 * h),
        ("桃園市", "Funbox 桃園統領店", "UX-11 競技場組", 30 * m, 5 * h),
    ];
    rows.iter()
        .enumerate()
        .map(|(i, (city, store, product, s, e))| DemoCampaign {
            key: mock_key(i + 1),
            store: store.to_string(),
            city: city.to_string(),
            product: product.to_string(),
            start_ms: Some(now_ms + s),
            end_ms: now_ms + e,
        })
        .collect()
}

pub fn funbox_html(cs: &[DemoCampaign]) -> String {
    let mut h = String::from("<html><body><div id=\"page-draws\">");
    for (i, c) in cs.iter().enumerate() {
        h.push_str(&format!(
            "<div class=\"draw-store\" data-draw-city=\"{}\"><div class=\"draw-store-name\">{}</div>\
             <div class=\"draw-start\">抽選時間：{}～{}</div><div class=\"draw-items\">\
             <div class=\"draw-item draw-item-clickable\" data-draw-href=\"{}\" data-draw-id=\"mock-{i}\"><div class=\"draw-product\">{}</div></div>\
             </div></div>",
            c.city,
            c.store,
            taipei(c.start_ms.unwrap_or(0)),
            taipei(c.end_ms),
            liff_url(&c.key),
            c.product
        ));
    }
    h.push_str("</div></body></html>");
    h
}

pub fn beyblade_json(cs: &[DemoCampaign]) -> String {
    let fmt = |ms: i64| chrono::DateTime::from_timestamp_millis(ms + 8 * 3600 * 1000).map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
    let draws: Vec<_> = cs
        .iter()
        .enumerate()
        .map(|(i, c)| {
            serde_json::json!({
                "id": 9000 + i, "line_url": liff_url(&c.key), "city": c.city, "store_name": c.store,
                "product_name": c.product, "start_time": fmt(c.start_ms.unwrap_or(0)), "end_time": fmt(c.end_ms)
            })
        })
        .collect();
    serde_json::json!({"stores": [], "draws": draws}).to_string()
}

/// 把示範活動灌進假 LINE：活動存在、清單來源可抓、預設有 3 個假帳號
pub fn seed(fake: &Arc<FakeLine>, now_ms: i64) -> Vec<DemoCampaign> {
    let cs = demo_campaigns(now_ms);
    for c in &cs {
        fake.add_campaign(&c.key, &format!("【{}】{}", c.store, c.product));
    }
    fake.set_funbox_html(funbox_html(&cs));
    fake.set_bh_json(beyblade_json(&cs));
    fake.add_user("alice", "測試帳號 Alice");
    fake.add_user("bob", "測試帳號 Bob");
    fake.add_user("carol", "測試帳號 Carol");
    cs
}
