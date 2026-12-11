//! HTTP 抽象。核心所有對外請求都走 `HttpClient`，測試可換成假的（或打本機假伺服器）。

use async_trait::async_trait;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self { method: "GET".into(), url: url.into(), headers: vec![], body: None, timeout: Duration::from_secs(15) }
    }
    pub fn post(url: impl Into<String>, body: Vec<u8>) -> Self {
        Self { method: "POST".into(), url: url.into(), headers: vec![], body: Some(body), timeout: Duration::from_secs(15) }
    }
    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.to_string(), v.into()));
        self
    }
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = d;
        self
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// 逾時：請求可能已送達伺服器（結果不確定）
    Timeout,
    /// 連不上（DNS／拒絕連線）：請求確定沒送出去
    Connect(String),
    /// 連線中斷、TLS、讀取失敗等：請求可能已送達
    Other(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Timeout => write!(f, "逾時"),
            HttpError::Connect(m) => write!(f, "無法連線：{m}"),
            HttpError::Other(m) => write!(f, "網路錯誤：{m}"),
        }
    }
}

#[async_trait]
pub trait HttpClient: Send + Sync {
    /// 不自動跟隨轉址（由呼叫端自己處理）。
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, HttpError>;
}

/// 正式用：reqwest（Windows 用系統 Schannel／系統信任根）。
pub struct ReqwestClient {
    inner: reqwest::Client,
}

impl ReqwestClient {
    pub fn new() -> Self {
        let inner = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("LineDraw-Windows/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .expect("reqwest client");
        Self { inner }
    }
}

impl Default for ReqwestClient {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl HttpClient for ReqwestClient {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let method = reqwest::Method::from_bytes(req.method.as_bytes()).map_err(|e| HttpError::Other(e.to_string()))?;
        let mut b = self.inner.request(method, &req.url).timeout(req.timeout);
        for (k, v) in &req.headers {
            b = b.header(k.as_str(), v.as_str());
        }
        if let Some(body) = req.body {
            // POST /draw 的 body 是空字串，但必須帶 `Content-Length: 0`，否則 Akamai 回 411。
            // reqwest／hyper 對「空 body 的 POST」不會自己加這個標頭（e2e 測試實測抓到過），所以明確指定。
            if body.is_empty() {
                b = b.header("Content-Length", "0");
            }
            b = b.body(body);
        }
        let resp = b.send().await.map_err(map_err)?;
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect();
        // 限制回應大小 2MB
        let mut body = Vec::new();
        let mut resp = resp;
        loop {
            match resp.chunk().await {
                Ok(Some(c)) => {
                    body.extend_from_slice(&c);
                    if body.len() > 2_000_000 {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => return Err(map_err(e)),
            }
        }
        Ok(HttpResponse { status, headers, body })
    }
}

fn map_err(e: reqwest::Error) -> HttpError {
    if e.is_timeout() {
        HttpError::Timeout
    } else if e.is_connect() {
        HttpError::Connect(e.to_string())
    } else {
        HttpError::Other(e.to_string())
    }
}
