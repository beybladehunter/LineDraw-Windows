//! LINE 優惠券平台 API（規格 §3.3）。Bearer 是 `id_token`。

use crate::clock::ClockSync;
use crate::error::head_chars;
use crate::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 一次 API 呼叫的失敗分類（驅動重試狀態機）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// 401：憑證無效／過期 → 轉 needs_login（§4）
    Unauthorized,
    /// 可重試：503／502／504／逾時／網路錯誤。`uncertain`＝請求可能已被伺服器處理（B7）
    Transient { status: Option<u16>, detail: String, uncertain: bool },
    /// 不可重試（400／403／404…）：終止並顯示原始狀態碼與回應前 200 字
    Fatal { status: u16, body_head: String },
}

impl Failure {
    pub fn describe(&self) -> String {
        match self {
            Failure::Unauthorized => "HTTP 401（憑證無效或已過期）".into(),
            Failure::Transient { status: Some(s), detail, .. } => format!("HTTP {s}（暫時性錯誤）{detail}"),
            Failure::Transient { status: None, detail, .. } => detail.clone(),
            Failure::Fatal { status, body_head } => format!("HTTP {status}：{body_head}"),
        }
    }
}

#[derive(Debug)]
pub struct ApiCall<T> {
    pub result: Result<T, Failure>,
    pub elapsed_ms: u64,
    pub http_status: Option<u16>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CouponStatus {
    pub title: Option<String>,
    pub is_lottery: Option<bool>,
    pub max_ticket_per_user: Option<i64>,
    pub bot_name: Option<String>,
    /// `userStats.lotteryStatus` 原文（大寫）；null／PENDING 視為未抽
    pub lottery_status: Option<String>,
}

impl CouponStatus {
    /// 已有確定結果（WON／LOST／其他非 PENDING）→ Some(大寫狀態)
    pub fn existing_result(&self) -> Option<String> {
        match self.lottery_status.as_deref() {
            None | Some("") | Some("PENDING") => None,
            Some(s) => Some(s.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawResponse {
    /// 大寫；回應缺欄位／無法解析時為 `REVIEW`
    pub lottery_status: String,
    pub user_ticket_id: Option<String>,
}

pub struct CouponClient {
    http: Arc<dyn HttpClient>,
    sync: Arc<ClockSync>,
    base: String,
    timeout: Duration,
}

impl CouponClient {
    pub fn new(http: Arc<dyn HttpClient>, sync: Arc<ClockSync>, base: String, timeout: Duration) -> Self {
        Self { http, sync, base: base.trim_end_matches('/').to_string(), timeout }
    }

    fn status_url(&self, key: &str) -> String {
        format!("{}/api/v2/coupon/{}", self.base, key)
    }

    async fn call(&self, mut req: HttpRequest, token: &str) -> (Result<HttpResponse, HttpError>, u64) {
        req = req
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .timeout(self.timeout);
        let sent_raw = self.sync.raw_now_ms();
        let t0 = Instant::now();
        let r = self.http.send(req).await;
        let elapsed = t0.elapsed().as_millis() as u64;
        let recv_raw = self.sync.raw_now_ms();
        if let Ok(resp) = &r {
            if let Some(d) = resp.header("date") {
                self.sync.observe(d, sent_raw, recv_raw);
            }
        }
        (r, elapsed)
    }

    fn classify(r: Result<HttpResponse, HttpError>, is_post: bool) -> Result<HttpResponse, (Failure, Option<u16>)> {
        match r {
            Err(HttpError::Timeout) => Err((
                Failure::Transient { status: None, detail: "連線逾時".into(), uncertain: is_post },
                None,
            )),
            Err(HttpError::Connect(m)) => {
                Err((Failure::Transient { status: None, detail: format!("無法連線：{m}"), uncertain: false }, None))
            }
            Err(HttpError::Other(m)) => {
                Err((Failure::Transient { status: None, detail: format!("網路錯誤：{m}"), uncertain: is_post }, None))
            }
            Ok(resp) => match resp.status {
                200 => Ok(resp),
                401 => Err((Failure::Unauthorized, Some(401))),
                // 503：伺服器明確說暫時不可用，視為尚未處理；502／504：閘道不確定後端有沒有處理
                503 => Err((Failure::Transient { status: Some(503), detail: String::new(), uncertain: false }, Some(503))),
                s @ (502 | 504) => Err((Failure::Transient { status: Some(s), detail: String::new(), uncertain: is_post }, Some(s))),
                s => Err((Failure::Fatal { status: s, body_head: head_chars(&resp.text(), 200) }, Some(s))),
            },
        }
    }

    /// `GET /api/v2/coupon/{key}`
    pub async fn get_status(&self, token: &str, key: &str) -> ApiCall<CouponStatus> {
        let (r, elapsed_ms) = self.call(HttpRequest::get(self.status_url(key)), token).await;
        match Self::classify(r, false) {
            Err((f, st)) => ApiCall { result: Err(f), elapsed_ms, http_status: st },
            Ok(resp) => {
                let v = resp.json().unwrap_or(serde_json::Value::Null);
                let s = CouponStatus {
                    title: v.get("title").and_then(|x| x.as_str()).map(|x| x.to_string()),
                    is_lottery: v.get("isLottery").and_then(|x| x.as_bool()),
                    max_ticket_per_user: v.get("maxTicketPerUser").and_then(|x| x.as_i64()),
                    bot_name: v.pointer("/bot/name").and_then(|x| x.as_str()).map(|x| x.to_string()),
                    lottery_status: v
                        .pointer("/userStats/lotteryStatus")
                        .and_then(|x| x.as_str())
                        .map(|x| x.to_uppercase()),
                };
                ApiCall { result: Ok(s), elapsed_ms, http_status: Some(200) }
            }
        }
    }

    /// `POST /api/v2/coupon/{key}/draw?shouldEnsureFriend=true&insightParam=`，body 為空字串（Content-Length: 0）
    pub async fn draw(&self, token: &str, key: &str) -> ApiCall<DrawResponse> {
        let url = format!("{}/draw?shouldEnsureFriend=true&insightParam=", self.status_url(key));
        let (r, elapsed_ms) = self.call(HttpRequest::post(url, Vec::new()), token).await;
        match Self::classify(r, true) {
            Err((f, st)) => ApiCall { result: Err(f), elapsed_ms, http_status: st },
            Ok(resp) => {
                let v = resp.json().unwrap_or(serde_json::Value::Null);
                let status = v.get("lotteryStatus").and_then(|x| x.as_str()).map(|s| s.to_uppercase()).filter(|s| !s.is_empty());
                let ticket = v.get("userTicketId").and_then(|x| {
                    x.as_str().map(|s| s.to_string()).or_else(|| x.as_i64().map(|n| n.to_string()))
                });
                ApiCall {
                    result: Ok(DrawResponse { lottery_status: status.unwrap_or_else(|| "REVIEW".into()), user_ticket_id: ticket }),
                    elapsed_ms,
                    http_status: Some(200),
                }
            }
        }
    }
}
