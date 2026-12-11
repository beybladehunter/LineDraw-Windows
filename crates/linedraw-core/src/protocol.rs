//! LINE 登入協定（規格 §3.1、§3.2）。參數一字不改：LINE 用這組形狀辨識合法的 LIFF client。
//! 沒有 nonce。授權碼與 verifier 用完即丟，不得寫入 log／檔案。

use crate::error::{head_chars, CoreError, CoreResult};
use crate::http::{HttpClient, HttpRequest};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;

pub const CLIENT_ID: &str = "1654883387";
pub const APP_ID: &str = "1654883387-DxN9w07M";
/// 只是用來攔截授權碼的固定值，與要抽的活動無關
pub const REDIRECT_URI: &str = "https://coupon.line-apps.com/liff/?liff.state=%2Fc%2F01M8XYTGFHB9CY3A6K81EQ8YWC";
/// 導覽攔截用的前綴（redirect_uri 去掉 query）
pub const REDIRECT_PREFIX: &str = "https://coupon.line-apps.com/liff/";
pub const LIFF_SDK_VERSION: &str = "2.31.1";

/// 所有對外網址（可注入，測試指向本機假伺服器）
#[derive(Debug, Clone)]
pub struct Urls {
    pub authorize: String,
    pub token: String,
    /// 不含結尾斜線，例如 `https://coupon.line-apps.com`
    pub coupon_base: String,
    pub funbox_catalog: String,
    pub beyblade_catalog: String,
    /// 允許解析短網址／直鏈的主機（預設 lin.ee／liff.line.me／line.me）
    pub link_hosts: Vec<String>,
}

impl Default for Urls {
    fn default() -> Self {
        Self {
            authorize: "https://access.line.me/oauth2/v2.1/authorize".into(),
            token: "https://api.line.me/oauth2/v2.1/token".into(),
            coupon_base: "https://coupon.line-apps.com".into(),
            funbox_catalog: "https://uxux11.github.io/funbox-line/".into(),
            beyblade_catalog: "https://beybladehunter.com/api/funbox/data".into(),
            link_hosts: vec!["lin.ee".into(), "liff.line.me".into(), "line.me".into()],
        }
    }
}

pub fn b64u(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn random_b64u(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    b64u(&buf)
}

/// PKCE：`verifier = base64url(48 隨機位元組)`、`challenge = base64url(sha256(verifier))`、`state = base64url(16 隨機位元組)`
#[derive(Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl std::fmt::Debug for Pkce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pkce(***)") // 不印出 verifier
    }
}

impl Pkce {
    pub fn generate() -> Self {
        Self::from_parts(random_b64u(48), random_b64u(16))
    }
    pub fn from_parts(verifier: String, state: String) -> Self {
        let challenge = b64u(&Sha256::digest(verifier.as_bytes()));
        Self { verifier, challenge, state }
    }
}

/// encodeURIComponent 等價：保留 `A-Za-z0-9-_.~`
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 授權網址。欄位順序與名稱照規格 §3.1：
/// `app_id, client_id, scope, state, response_type, code_challenge_method, code_challenge, liff_sdk_version, type, redirect_uri`
pub fn build_auth_url(authorize_base: &str, state: &str, challenge: &str) -> String {
    let pairs: [(&str, &str); 10] = [
        ("app_id", APP_ID),
        ("client_id", CLIENT_ID),
        ("scope", "openid profile"),
        ("state", state),
        ("response_type", "code"),
        ("code_challenge_method", "S256"),
        ("code_challenge", challenge),
        ("liff_sdk_version", LIFF_SDK_VERSION),
        ("type", "L"),
        ("redirect_uri", REDIRECT_URI),
    ];
    let qs: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", k, enc(v))).collect();
    format!("{}?{}", authorize_base, qs.join("&"))
}

/// 這個導覽目標是不是「導回 redirect_uri」（要攔截、阻止載入）
pub fn is_redirect_target(url: &str) -> bool {
    url.starts_with(REDIRECT_PREFIX)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallbackError {
    /// LINE 回報 error（例如使用者在同意頁按了拒絕）
    Denied { error: String, description: Option<String> },
    StateMismatch,
    MissingCode,
    Malformed,
}

impl std::fmt::Display for CallbackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallbackError::Denied { error, description } => {
                write!(f, "LINE 回報錯誤：{error}")?;
                if let Some(d) = description {
                    write!(f, "（{d}）")?;
                }
                Ok(())
            }
            CallbackError::StateMismatch => write!(f, "登入回應的 state 與本次登入不符（已拒絕）"),
            CallbackError::MissingCode => write!(f, "登入回應沒有授權碼"),
            CallbackError::Malformed => write!(f, "無法解析登入回應網址"),
        }
    }
}

/// 解析被攔截的導回網址：取 `code`（或 `error`），驗證 `state`。
pub fn parse_callback(url: &str, expected_state: &str) -> Result<String, CallbackError> {
    let parsed = url::Url::parse(url).map_err(|_| CallbackError::Malformed)?;
    let mut code = None;
    let mut error = None;
    let mut desc = None;
    let mut state = None;
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => desc = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            _ => {}
        }
    }
    if let Some(error) = error {
        return Err(CallbackError::Denied { error, description: desc });
    }
    // state 一致才接受（避免被偽造的導回注入別人的授權碼）
    if state.as_deref() != Some(expected_state) {
        return Err(CallbackError::StateMismatch);
    }
    code.filter(|c| !c.is_empty()).ok_or(CallbackError::MissingCode)
}

/// 換 token 的 form body。注意 `appId` 的大小寫不對稱是故意的。
pub fn build_token_form(code: &str, verifier: &str) -> String {
    let pairs: [(&str, &str); 7] = [
        ("grant_type", "authorization_code"),
        ("client_id", CLIENT_ID),
        ("appId", APP_ID),
        ("code", code),
        ("code_verifier", verifier),
        ("redirect_uri", REDIRECT_URI),
        ("id_token_key_type", "JWK"),
    ];
    pairs.iter().map(|(k, v)| format!("{}={}", k, enc(v))).collect::<Vec<_>>().join("&")
}

/// id_token 的 payload。簽章不在此驗證（只當作 Bearer 交給 LINE，驗證在對方）。
#[derive(Clone, Deserialize)]
pub struct IdTokenClaims {
    pub exp: i64,
    #[serde(default)]
    pub iat: i64,
    pub sub: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub picture: Option<String>,
}

impl std::fmt::Debug for IdTokenClaims {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "IdTokenClaims{{exp:{}, sub:{}…}}", self.exp, self.sub.chars().take(6).collect::<String>())
    }
}

pub fn decode_id_token(id_token: &str) -> CoreResult<IdTokenClaims> {
    let mut parts = id_token.split('.');
    let (_h, p, _s) = (parts.next(), parts.next(), parts.next());
    let p = p.ok_or_else(|| CoreError::new("bad_id_token", "id_token 格式不正確（缺少 payload）"))?;
    let raw = URL_SAFE_NO_PAD
        .decode(p.trim_end_matches('='))
        .map_err(|_| CoreError::new("bad_id_token", "id_token payload 不是有效的 base64url"))?;
    serde_json::from_slice::<IdTokenClaims>(&raw)
        .map_err(|_| CoreError::new("bad_id_token", "id_token payload 缺少 exp／sub"))
}

/// 換 token 的結果：只留 id_token（Bearer 用）。access_token／refresh_token 一律丟棄。
pub struct TokenGrant {
    pub id_token: String,
    pub claims: IdTokenClaims,
    /// 回應的 `Date` 標頭（用來校正時鐘）
    pub date_header: Option<String>,
}

impl std::fmt::Debug for TokenGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TokenGrant({:?})", self.claims)
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
}

pub async fn exchange_code(
    http: &Arc<dyn HttpClient>,
    token_url: &str,
    code: &str,
    verifier: &str,
) -> CoreResult<TokenGrant> {
    let req = HttpRequest::post(token_url, build_token_form(code, verifier).into_bytes())
        .header("Content-Type", "application/x-www-form-urlencoded;charset=UTF-8")
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(20));
    let resp = http
        .send(req)
        .await
        .map_err(|e| CoreError::new("token_network", format!("換取登入憑證時連線失敗：{e}")))?;
    let text = resp.text();
    if resp.status != 200 {
        // 回應可能含 error 說明，但不含我們的機密；仍只取前 200 字
        return Err(CoreError::new(
            "token_http",
            format!("換取登入憑證失敗（HTTP {}）：{}", resp.status, head_chars(&text, 200)),
        ));
    }
    let parsed: TokenResponse =
        serde_json::from_str(&text).map_err(|_| CoreError::new("token_parse", "登入憑證回應不是有效的 JSON"))?;
    let id_token = parsed.id_token.filter(|s| !s.is_empty()).ok_or_else(|| CoreError::new("token_parse", "登入憑證回應沒有 id_token"))?;
    let claims = decode_id_token(&id_token)?;
    Ok(TokenGrant { id_token, claims, date_header: resp.header("date").map(|s| s.to_string()) })
}
