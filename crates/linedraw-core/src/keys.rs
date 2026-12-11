//! 活動編號（key）解析（規格 §3.3）。輸入可能是 ① 裸 key ② `liff.line.me/…/c/{key}` ③ `lin.ee/xxxx` 短網址。
//! 短網址：GET 跟隨轉址最多 8 次、20 秒、UA `Mozilla/5.0`，從最終網址 urldecode 後以 `/c/([0-9A-Za-z]{20,40})` 取出。

use crate::error::{CoreError, CoreResult};
use crate::http::{HttpClient, HttpRequest};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub const MAX_REDIRECTS: usize = 8;
pub const RESOLVE_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);

fn bare_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[0-9A-Za-z]{20,40}$").unwrap())
}
fn path_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"/c/([0-9A-Za-z]{20,40})").unwrap())
}

pub fn is_valid_key(s: &str) -> bool {
    bare_re().is_match(s)
}

/// 從任意文字（已 urldecode 一到兩次）中取出 `/c/{key}`
pub fn extract_key_from_text(text: &str) -> Option<String> {
    let mut cur = text.to_string();
    for _ in 0..3 {
        if let Some(m) = path_re().captures(&cur) {
            return Some(m[1].to_string());
        }
        let dec = percent_decode_str(&cur).decode_utf8_lossy().into_owned();
        if dec == cur {
            break;
        }
        cur = dec;
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyInput {
    /// 裸 key 或直鏈：key 已在輸入內，不必連外
    Known(String),
    /// 需要連外跟隨轉址的短網址
    Short(String),
}

fn loopback(host: &str) -> bool {
    host == "127.0.0.1" || host == "localhost" || host == "[::1]"
}

fn host_allowed(host: &str, hosts: &[String]) -> bool {
    let h = host.to_ascii_lowercase();
    hosts.iter().any(|a| h == *a || h.ends_with(&format!(".{a}")))
}

/// 分類使用者輸入。不連網。
pub fn classify_input(input: &str, link_hosts: &[String]) -> CoreResult<KeyInput> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(CoreError::new("invalid_input", "請貼上活動連結或活動編號"));
    }
    if is_valid_key(raw) {
        return Ok(KeyInput::Known(raw.to_string()));
    }
    // 沒寫協定的 `lin.ee/xxxx`、`liff.line.me/...` 也收
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let u = url::Url::parse(&with_scheme).map_err(|_| CoreError::new("invalid_input", "無法辨識的連結或活動編號"))?;
    let host = u.host_str().unwrap_or("").to_string();
    let scheme_ok = u.scheme() == "https" || (u.scheme() == "http" && loopback(&host));
    if !scheme_ok || !u.username().is_empty() || u.password().is_some() {
        return Err(CoreError::new("invalid_input", "只接受 https 的 LINE 抽選連結"));
    }
    if !host_allowed(&host, link_hosts) {
        return Err(CoreError::new("invalid_input", format!("不是 LINE 抽選連結的網域：{host}")));
    }
    if let Some(k) = extract_key_from_text(u.as_str()) {
        return Ok(KeyInput::Known(k));
    }
    if u.path().len() <= 1 {
        return Err(CoreError::new("invalid_input", "連結沒有路徑，無法辨識活動"));
    }
    // line.me／liff.line.me 的非 /c/ 路徑沒有 key，也不是短網址 → 仍嘗試一次轉址（lin.ee 為主）
    Ok(KeyInput::Short(u.to_string()))
}

/// 跟隨轉址取得 key。每一跳都先檢查目前網址是否已含 key（省一次請求）。
pub async fn resolve_short(http: &Arc<dyn HttpClient>, url: &str, link_hosts: &[String]) -> CoreResult<String> {
    let started = Instant::now();
    let mut current = url.to_string();
    for hop in 0..=MAX_REDIRECTS {
        if let Some(k) = extract_key_from_text(&current) {
            return Ok(k);
        }
        let left = RESOLVE_TOTAL_TIMEOUT.checked_sub(started.elapsed()).unwrap_or_default();
        if left.is_zero() {
            return Err(CoreError::new("resolve_timeout", "解析短網址逾時（20 秒）"));
        }
        let cur_url = url::Url::parse(&current).map_err(|_| CoreError::new("resolve_failed", "轉址網址無效"))?;
        let host = cur_url.host_str().unwrap_or("").to_string();
        let scheme_ok = cur_url.scheme() == "https" || (cur_url.scheme() == "http" && loopback(&host));
        if !scheme_ok {
            return Err(CoreError::new("resolve_failed", "轉址到非 https 網址，已中止"));
        }
        if hop > 0 && !host_allowed(&host, link_hosts) && !host.ends_with("line.me") && !host.ends_with("line-apps.com") {
            // 轉址鏈上的中繼站只在確定是 LINE 網域時才繼續
            return Err(CoreError::new("resolve_failed", format!("轉址到非 LINE 網域（{host}），已中止")));
        }
        let req = HttpRequest::get(&current).header("User-Agent", "Mozilla/5.0").timeout(left.min(Duration::from_secs(20)));
        let resp = http
            .send(req)
            .await
            .map_err(|e| CoreError::new("resolve_network", format!("解析短網址連線失敗：{e}")))?;
        if (300..400).contains(&resp.status) {
            let loc = resp
                .header("location")
                .ok_or_else(|| CoreError::new("resolve_failed", "轉址回應沒有 Location"))?
                .to_string();
            let next = cur_url
                .join(&loc)
                .map_err(|_| CoreError::new("resolve_failed", "轉址的 Location 無效"))?;
            current = next.to_string();
            continue;
        }
        // 終點：200 或其他
        if let Some(k) = extract_key_from_text(&current) {
            return Ok(k);
        }
        return Err(CoreError::new(
            "resolve_failed",
            format!("短網址的最終網址沒有活動編號（HTTP {}）", resp.status),
        ));
    }
    Err(CoreError::new("resolve_failed", "轉址次數超過 8 次"))
}

/// 一步到位：任何輸入 → key
pub async fn resolve_input(http: &Arc<dyn HttpClient>, input: &str, link_hosts: &[String]) -> CoreResult<String> {
    match classify_input(input, link_hosts)? {
        KeyInput::Known(k) => Ok(k),
        KeyInput::Short(u) => resolve_short(http, &u, link_hosts).await,
    }
}
