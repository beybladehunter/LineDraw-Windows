//! 清單來源解析（規格 §8）：Funbox 原站 HTML 與陀螺獵人 JSON。
//! 邏輯移植自 LineDraw-beyblade 的 `DrawParser`／`DrawSchedule`／`BeybladeHunterParser`／`LinkPolicy`。
//! 時間一律為台北時區（UTC+8，台灣無夏令時間），與本機時區無關。

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use regex::Regex;
use scraper::{Html, Selector};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

pub const SOURCE_FUNBOX: &str = "funbox";
pub const SOURCE_BEYBLADE: &str = "beybladehunter";
pub const SOURCE_CUSTOM: &str = "custom";
pub const MAX_BYTES: usize = 2_000_000;
const TAIPEI_OFFSET_MS: i64 = 8 * 3600 * 1000;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParsedDraw {
    pub source_id: String,
    pub url: String,
    pub store: String,
    pub city: String,
    pub product: String,
    pub label: String,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub ordinal: usize,
}

pub type ParseResult<T> = Result<T, String>;

fn digest(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

// ── 連結政策（LinkPolicy） ──────────────────────────────────────────────────────────

/// 只收 https、無帳密、443 埠、主機在 lin.ee／liff.line.me／line.me 且路徑不是根目錄
pub fn link_allowed(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && matches!(u.port(), None | Some(443))
        && matches!(u.host_str(), Some("lin.ee") | Some("liff.line.me") | Some("line.me"))
        && u.path().len() > 1
}

/// 活動識別：完整的 liff 優惠券直鏈 → `coupon:app:key`；其他短網址依店家＋網址＋期間雜湊
pub fn activity_key(url: &str, store: &str, period: &str) -> ParseResult<String> {
    if !link_allowed(url) {
        return Err("抽選連結不在允許的 LINE 網域".into());
    }
    let u = url::Url::parse(url).map_err(|_| "抽選連結格式錯誤".to_string())?;
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| Regex::new(r"^/([^/]+)/c/([A-Za-z0-9_-]+)$").unwrap());
    if u.host_str() == Some("liff.line.me") {
        if let Some(m) = r.captures(u.path()) {
            return Ok(format!("coupon:{}:{}", &m[1], &m[2]));
        }
    }
    let base = url.split('#').next().unwrap_or(url);
    Ok(format!("url:{}", digest(&format!("{store}\n{base}\n{period}"))))
}

// ── 時間（DrawSchedule） ────────────────────────────────────────────────────────────

fn date_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(\d{4})/(\d{1,2})/(\d{1,2})\s+(\d{1,2}):(\d{2})").unwrap())
}

fn taipei_ms(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> Option<i64> {
    let date = NaiveDate::from_ymd_opt(y, mo, d)?;
    let time = NaiveTime::from_hms_opt(h, mi, 0)?;
    Some(NaiveDateTime::new(date, time).and_utc().timestamp_millis() - TAIPEI_OFFSET_MS)
}

fn parse_date_caps(c: &regex::Captures) -> Option<i64> {
    taipei_ms(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?, c[4].parse().ok()?, c[5].parse().ok()?)
}

/// 只取掛在「抽選／抽籤」子句後面的時間範圍；另外的使用期限、購買期限都不算。
pub fn parse_schedule(label: &str) -> ParseResult<(Option<i64>, Option<i64>)> {
    static WD: OnceLock<Regex> = OnceLock::new();
    static SPLIT: OnceLock<Regex> = OnceLock::new();
    static DRAW: OnceLock<Regex> = OnceLock::new();
    static SEP: OnceLock<Regex> = OnceLock::new();
    let wd = WD.get_or_init(|| Regex::new(r"[（(](?:星期|週|周)?[一二三四五六日天][）)]").unwrap());
    let split = SPLIT.get_or_init(|| Regex::new(r"[｜|；;\n]").unwrap());
    let draw = DRAW.get_or_init(|| Regex::new(r"抽[選籤]").unwrap());
    let sep = SEP.get_or_init(|| Regex::new(r"^\s*[~～至到－—–-]\s*").unwrap());

    let normalized = wd.replace_all(&label.replace('：', ":").replace('／', "/"), " ").into_owned();
    let Some(clause) = split.split(&normalized).find(|c| draw.is_match(c)) else { return Ok((None, None)) };
    let draw_at = draw.find(clause).unwrap().start();
    let text = &clause[draw_at..];
    let Some(first) = date_re().captures(text) else { return Ok((None, None)) };
    let first_m = first.get(0).unwrap();
    let start = parse_date_caps(&first);
    let tail = &text[first_m.end()..];
    let end = sep.find(tail).and_then(|s| {
        date_re().captures_at(tail, s.end()).filter(|c| c.get(0).unwrap().start() == s.end()).and_then(|c| parse_date_caps(&c))
    });
    if let (Some(s), Some(e)) = (start, end) {
        if e <= s {
            return Err("抽選起訖時間衝突".into());
        }
    }
    Ok((start, end))
}

// ── Funbox 原站 HTML（DrawParser） ──────────────────────────────────────────────────

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("selector")
}

fn text_of(e: scraper::ElementRef<'_>) -> String {
    e.text().collect::<Vec<_>>().join("").split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_funbox(html: &str) -> ParseResult<Vec<ParsedDraw>> {
    if html.len() > MAX_BYTES {
        return Err("來源頁面過大".into());
    }
    let doc = Html::parse_document(html);
    let stores_sel = sel("#page-draws .draw-store");
    let name_sel = sel(".draw-store-name");
    let start_sel = sel(".draw-start");
    let item_sel = sel(".draw-item");
    let product_sel = sel(".draw-product");
    let link_sel = sel("a[href], button");

    let stores: Vec<_> = doc.select(&stores_sel).collect();
    if stores.is_empty() {
        return Err("找不到抽選區；保留上次資料".into());
    }
    let mut out: Vec<ParsedDraw> = Vec::new();
    let mut ids: HashSet<String> = HashSet::new();
    let mut seen_store_of_key: HashMap<String, String> = HashMap::new();
    for store in stores {
        let name = store.select(&name_sel).next().map(text_of).unwrap_or_default();
        let city = store.value().attr("data-draw-city").map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("未分類").to_string();
        let label = store.select(&start_sel).next().map(text_of).unwrap_or_default();
        if name.trim().is_empty() {
            return Err("店家名稱缺漏".into());
        }
        let (start, end) = parse_schedule(&label)?;
        let rows: Vec<_> = store.select(&item_sel).collect();
        if rows.is_empty() {
            return Err("店家抽選資料不完整".into());
        }
        for row in rows {
            let v = row.value();
            let actionable = v.attr("data-draw-id").is_some()
                || v.attr("data-draw-href").is_some()
                || v.classes().any(|c| c == "draw-item-clickable")
                || v.attr("onclick").is_some()
                || v.attr("onkeydown").is_some()
                || v.attr("role") == Some("link")
                || row.select(&link_sel).next().is_some();
            let label_only = row.select(&product_sel).next().map(text_of).unwrap_or_default();
            // 原站也列出純販售商品；只略過沒有任何連結或操作標記的展示列。
            if !actionable && !label_only.is_empty() && label_only.chars().count() < 500 {
                continue;
            }
            // 與 Android 版的差異（2026-12-12 實測原站已改版）：「待補網址」的列（class draw-item-pending、data-draw-pending="true"，
            // 沒有 data-draw-href）代表網址還沒公布，略過；否則整份清單會因為這些列而被拒絕。
            if v.attr("data-draw-pending") == Some("true") || v.classes().any(|c| c == "draw-item-pending") {
                continue;
            }
            let Some(href) = v.attr("data-draw-href") else { return Err("部分抽選列缺漏網址".into()) };
            let url = href.trim().to_string();
            // 與 Android 版的差異：原站現在會保留「尚未取得網址」的商品框（data-draw-href=""，由 CSS 隱藏、補上網址後才顯示）。
            // 空網址的列視為尚未開放，直接略過，不讓一個空列拖垮整份清單。
            if url.is_empty() {
                continue;
            }
            let product = row.select(&product_sel).next().map(text_of).unwrap_or_default();
            if product.is_empty() || product.chars().count() >= 500 || name.chars().count() >= 200 {
                return Err("商品資料不完整".into());
            }
            let period = start.map(|s| s.to_string()).unwrap_or_else(|| label.clone());
            let akey = activity_key(&url, &name, &period)?;
            let sid = v.attr("data-draw-id").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| {
                format!("generated-{}", digest(&[name.as_str(), url.as_str(), product.as_str(), period.as_str()].join("\u{0}")))
            });
            if !ids.insert(sid.clone()) {
                return Err("來源 ID 重複".into());
            }
            if let Some(prev) = seen_store_of_key.get(&akey) {
                if *prev != name {
                    return Err("同一活動的店家描述衝突".into());
                }
            } else {
                seen_store_of_key.insert(akey, name.clone());
            }
            let ordinal = out.len();
            out.push(ParsedDraw { source_id: sid, url, store: name.clone(), city: city.clone(), product, label: label.clone(), start_ms: start, end_ms: end, ordinal });
        }
    }
    if !(1..=5000).contains(&out.len()) {
        return Err("抽選筆數異常".into());
    }
    Ok(out)
}

// ── 陀螺獵人 JSON（BeybladeHunterParser） ───────────────────────────────────────────

fn parse_mysql_dt(s: &str) -> Option<i64> {
    let dt = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()?;
    // 嚴格：格式必須完全是 yyyy-MM-dd HH:mm:ss（長度固定，避免 "2026-2-3 1:2:3" 這類被寬鬆接受）
    if s.len() != 19 {
        return None;
    }
    Some(dt.and_utc().timestamp_millis() - TAIPEI_OFFSET_MS)
}

pub fn parse_beyblade_hunter(payload: &str) -> ParseResult<Vec<ParsedDraw>> {
    if payload.len() > MAX_BYTES {
        return Err("來源資料過大".into());
    }
    let v: serde_json::Value = serde_json::from_str(payload).map_err(|_| "來源回應不是有效的 JSON".to_string())?;
    let rows = v.get("draws").and_then(|d| d.as_array()).ok_or_else(|| "來源回應缺少 draws 陣列".to_string())?;
    if rows.len() > 5000 {
        return Err("抽選筆數異常".into());
    }
    let id_re = Regex::new(r"^[1-9][0-9]{0,18}$").unwrap();
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let id = match row.get("id") {
            Some(serde_json::Value::Number(n)) if n.is_i64() || n.is_u64() => n.to_string(),
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => return Err("來源 ID 無效".into()),
        };
        if !id_re.is_match(&id) || id.parse::<i64>().is_err() {
            return Err("來源 ID 無效".into());
        }
        if !ids.insert(id.clone()) {
            return Err("來源 ID 重複".into());
        }
        let text = |field: &str, limit: usize| -> ParseResult<String> {
            match row.get(field) {
                Some(serde_json::Value::String(s)) if !s.trim().is_empty() && s.chars().count() <= limit => Ok(s.trim().to_string()),
                _ => Err(format!("活動資料不完整：{field}")),
            }
        };
        let time = |field: &str| -> ParseResult<Option<i64>> {
            match row.get(field) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(None),
                Some(serde_json::Value::String(s)) => parse_mysql_dt(s).map(Some).ok_or_else(|| "活動時間格式異常".to_string()),
                _ => Err("活動時間格式異常".into()),
            }
        };
        let store = text("store_name", 255)?;
        let city = text("city", 50)?;
        let product = text("product_name", 500)?;
        let url = text("line_url", 2000)?;
        let start = time("start_time")?;
        let end = time("end_time")?;
        if let (Some(s), Some(e)) = (start, end) {
            if e < s {
                return Err("抽選結束時間早於開始時間".into());
            }
        }
        if !link_allowed(&url) {
            return Err("抽選連結不在允許的 LINE 網域".into());
        }
        let fmt = |ms: Option<i64>| {
            ms.and_then(|m| chrono::DateTime::from_timestamp_millis(m + TAIPEI_OFFSET_MS))
                .map(|d| d.format("%Y/%m/%d %H:%M").to_string())
                .unwrap_or_else(|| "未提供".to_string())
        };
        let label = format!("抽選時間：{}~{}", fmt(start), fmt(end));
        out.push(ParsedDraw { source_id: id, url, store, city, product, label, start_ms: start, end_ms: end, ordinal: index });
    }
    Ok(out)
}

/// 依來源 id 選解析器
pub fn parse_source(source: &str, payload: &str) -> ParseResult<Vec<ParsedDraw>> {
    match source {
        SOURCE_FUNBOX => parse_funbox(payload),
        SOURCE_BEYBLADE => parse_beyblade_hunter(payload),
        other => Err(format!("未知的清單來源：{other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(iso_utc: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(iso_utc).unwrap().timestamp_millis()
    }

    fn html(label: &str, url: &str, rows: Option<&str>) -> String {
        format!(
            r#"<div id="page-draws"><div class="draw-store" data-draw-city="台北市">
            <div class="draw-store-name">Funbox 測試店</div><div class="draw-start">{label}</div>
            {}
            </div></div>"#,
            rows.map(|r| r.to_string()).unwrap_or_else(|| format!(
                r#"<div class="draw-item" data-draw-id="draw-a" data-draw-href="{url}"><div class="draw-product">UX-03 魔導神杖</div></div>"#
            ))
        )
    }
    fn one(label: &str) -> ParsedDraw {
        parse_funbox(&html(label, "https://lin.ee/a", None)).unwrap().remove(0)
    }

    #[test]
    fn taipei_times_ignore_machine_timezone() {
        let d = one("抽選時間：2026/09/24 11:00~2026/09/25 21:00");
        assert_eq!(d.start_ms, Some(at("2026-09-24T03:00:00Z")));
        assert_eq!(d.end_ms, Some(at("2026-09-25T13:00:00Z")));
    }
    #[test]
    fn separate_purchase_deadline_is_not_draw_deadline() {
        let d = one("抽選開放：2026/09/24 11:00｜購買期限：2026/09/25 21:00");
        assert!(d.start_ms.is_some());
        assert_eq!(d.end_ms, None);
        for label in [
            "抽選開放：2026/09/24 11:00｜購買資格券有效：2026/09/24 11:00~22:00、2026/09/25 11:00~21:00",
            "抽選：2026/09/24 11:00 開放｜購買資格券有效：2026/09/24 11:00~21:30、2026/09/25 11:00~21:00",
            "抽選開始：2026/09/24 11:00，使用期限：2026/09/25 21:00",
            "抽選開始：2026/09/24（四）11:00（貼文未註明截止時間）",
        ] {
            let d = one(label);
            assert_eq!(d.start_ms, Some(at("2026-09-24T03:00:00Z")), "{label}");
            assert_eq!(d.end_ms, None, "{label}");
        }
    }
    #[test]
    fn shared_headings_use_same_explicit_period() {
        for h in ["抽選/購買時間", "抽選／販售時間", "抽籤時間&使用期限", "抽選/購買資格時間", "戰鬥陀螺X抽籤及販售時間"] {
            let d = one(&format!("{h}：2026/09/24 10:30～2026/09/25 21:00"));
            assert_eq!(d.start_ms, Some(at("2026-09-24T02:30:00Z")), "{h}");
            assert!(d.end_ms.is_some(), "{h}");
        }
    }
    #[test]
    fn earlier_purchase_clause_cannot_become_draw_start() {
        let d = one("使用期限：2026/09/23 10:00~2026/09/25 21:00｜抽選時間：2026/09/24 11:00~2026/09/24 12:00");
        assert_eq!(d.start_ms, Some(at("2026-09-24T03:00:00Z")));
        assert_eq!(d.end_ms, Some(at("2026-09-24T04:00:00Z")));
    }
    #[test]
    fn explicit_draw_range_survives_purchase_instructions() {
        let d = one("抽選資格：2026/09/24 11:00~2026/09/25 20:30｜中籤購買：9/24 11:00~21:30、9/25 11:00~20:30");
        assert_eq!(d.end_ms, Some(at("2026-09-25T12:30:00Z")));
    }
    #[test]
    fn time_alone_never_assumes_today_and_bad_calendar_date_is_unknown() {
        assert_eq!(one("11:00").start_ms, None);
        assert_eq!(one("抽選時間：2026/02/30 11:00~2026/03/01 21:00").start_ms, None);
    }
    #[test]
    fn inverted_dates_rejected() {
        assert!(parse_funbox(&html("抽選時間：2026/09/25 11:00~2026/09/24 21:00", "https://lin.ee/a", None)).is_err());
    }
    #[test]
    fn empty_page_rejected() {
        assert!(parse_funbox("<html>network error</html>").is_err());
    }
    #[test]
    fn duplicate_source_ids_rejected() {
        let row = r#"<div class="draw-item" data-draw-id="same" data-draw-href="https://lin.ee/a"><div class="draw-product">商品</div></div>"#;
        assert!(parse_funbox(&html("抽選時間：2026/09/24 11:00~2026/09/25 21:00", "", Some(&format!("{row}{row}")))).is_err());
    }
    #[test]
    fn incomplete_actionable_rows_reject_whole_page() {
        for marker in [r#"data-draw-id="bad""#, r#"onclick="openDraw()""#, r#"role="link""#] {
            let bad = format!(r#"<div class="draw-item" {marker}><div class="draw-product">抽選</div></div>"#);
            assert!(parse_funbox(&html("抽選時間：2026/09/24 11:00~2026/09/25 21:00", "", Some(&bad))).is_err(), "{marker}");
        }
    }
    #[test]
    fn display_only_sales_row_does_not_block_valid_draws() {
        let rows = r#"<div class="draw-item"><div class="draw-product">BX-37（採取上架販售）</div></div>
            <div class="draw-item" data-draw-id="draw-a" data-draw-href="https://lin.ee/a"><div class="draw-product">UX-03 魔導神杖</div></div>"#;
        let d = parse_funbox(&html("抽選時間：2026/09/24 11:00~2026/09/25 21:00", "", Some(rows))).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].source_id, "draw-a");
        assert_eq!(d[0].ordinal, 0);
    }
    #[test]
    fn pending_rows_from_real_2026_12_12_page_are_skipped() {
        // 原站 2026-12-12 的真實片段：待補網址的列沒有 data-draw-href
        let rows = r#"<div class="draw-item draw-item-pending" data-draw-id="draw-roster-11-bx54-1204-1205" data-draw-pending="true"><div class="draw-product">BX-54 凱旋極神</div><span class="draw-pending-label">待補網址</span></div>
            <div class="draw-item draw-item-clickable" data-draw-href="https://lin.ee/QmiRlTg" data-draw-id="draw-funbox-zhongxiao-bx54-1204" onclick="openDrawRow(event, this)" role="link" tabindex="0"><div class="draw-product">BX-54 凱旋極神0-70LP</div></div>"#;
        let d = parse_funbox(&html("抽選時間：待公告", "", Some(rows))).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].source_id, "draw-funbox-zhongxiao-bx54-1204");
        assert_eq!((d[0].start_ms, d[0].end_ms), (None, None), "「待公告」沒有時間");
    }
    #[test]
    fn rows_with_empty_url_are_skipped_not_fatal() {
        // 原站目前會保留「尚未取得網址」的商品框（data-draw-href=""），不能讓它拖垮整份清單
        let rows = r#"<div class="draw-item draw-item-clickable" data-draw-id="x" data-draw-href=""><div class="draw-product">BX-54（網址待補）</div></div>
            <div class="draw-item" data-draw-id="draw-a" data-draw-href="https://lin.ee/a"><div class="draw-product">UX-03 魔導神杖</div></div>"#;
        let d = parse_funbox(&html("抽選時間：2026/09/24 11:00~2026/09/25 21:00", "", Some(rows))).unwrap();
        assert_eq!(d.len(), 1);
    }
    #[test]
    fn link_allowlist_rejects_deceptive_destinations() {
        for u in [
            "http://lin.ee/a",
            "https://lin.ee.evil.test/a",
            "https://lin.ee@evil.test/a",
            "javascript:alert(1)",
            "https://liff.line.me:8080/a",
            "file:///data/private",
            "https://lin.ee/",
        ] {
            assert!(!link_allowed(u), "{u}");
        }
        assert!(link_allowed("https://lin.ee/SqIrVmW"));
        assert!(link_allowed("https://liff.line.me/1654883387-DxN9w07M/c/01M8Y3957QHWZRYSZVX8N22TY4"));
    }
    #[test]
    fn activity_key_rules() {
        assert_eq!(
            activity_key("https://liff.line.me/app/c/ABC?x=1", "店", "").unwrap(),
            activity_key("https://liff.line.me/app/c/ABC?x=2", "店", "").unwrap()
        );
        assert_ne!(activity_key("https://lin.ee/a", "台北", "").unwrap(), activity_key("https://lin.ee/a", "台中", "").unwrap());
        assert_ne!(activity_key("https://lin.ee/a", "台北", "").unwrap(), activity_key("https://lin.ee/b", "台北", "").unwrap());
        assert_ne!(
            activity_key("https://lin.ee/a", "台北", "p1").unwrap(),
            activity_key("https://lin.ee/a", "台北", "p2").unwrap()
        );
    }

    fn bh_row() -> serde_json::Value {
        serde_json::json!({"id":1,"line_url":"https://liff.line.me/app/c/shared","city":"台北市","store_name":"店家","product_name":"UX-03 魔導神杖","start_time":"2026-10-02 10:00:00","end_time":"2026-10-03 23:59:59"})
    }
    fn bh(rows: Vec<serde_json::Value>) -> String {
        serde_json::json!({"draws": rows}).to_string()
    }
    #[test]
    fn bh_taipei_times() {
        let d = parse_beyblade_hunter(&bh(vec![bh_row()])).unwrap().remove(0);
        assert_eq!(d.start_ms, Some(at("2026-10-02T02:00:00Z")));
        assert_eq!(d.end_ms, Some(at("2026-10-03T15:59:59Z")));
        assert_eq!(d.label, "抽選時間：2026/10/02 10:00~2026/10/03 23:59");
    }
    #[test]
    fn bh_missing_times_stay_unknown() {
        for field in ["start_time", "end_time"] {
            let mut r = bh_row();
            r[field] = serde_json::Value::Null;
            let d = parse_beyblade_hunter(&bh(vec![r])).unwrap().remove(0);
            assert!(d.start_ms.is_none() || d.end_ms.is_none());
        }
    }
    #[test]
    fn bh_valid_empty_vs_malformed() {
        assert!(parse_beyblade_hunter(&bh(vec![])).unwrap().is_empty());
        for v in ["{}", "<html>loading</html>", r#"{"draws":null}"#, r#"{"draws":{}}"#] {
            assert!(parse_beyblade_hunter(v).is_err(), "{v}");
        }
    }
    #[test]
    fn bh_rejects_bad_rows() {
        let mut cases = vec![];
        let mut r = bh_row(); r["id"] = serde_json::json!(1.5); cases.push(r);
        let mut r = bh_row(); r["id"] = serde_json::json!(-1); cases.push(r);
        let mut r = bh_row(); r["product_name"] = serde_json::json!(12); cases.push(r);
        let mut r = bh_row(); r["line_url"] = serde_json::json!("https://example.com/unsafe"); cases.push(r);
        let mut r = bh_row(); r["start_time"] = serde_json::json!("2026-02-30 10:00:00"); cases.push(r);
        let mut r = bh_row(); r["end_time"] = serde_json::json!("2026-10-01 23:59:59"); cases.push(r);
        for c in cases {
            assert!(parse_beyblade_hunter(&bh(vec![c.clone()])).is_err(), "{c}");
        }
        assert!(parse_beyblade_hunter(&bh(vec![bh_row(), bh_row()])).is_err(), "duplicate ids");
    }
}
