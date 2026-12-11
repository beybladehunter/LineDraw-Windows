//! 假 LINE：模擬 `access.line.me`（授權頁）、`api.line.me`（token 端點）、`coupon.line-apps.com`（優惠券 API）、
//! Funbox 清單與陀螺獵人 API。邏輯與傳輸分離：`FakeLine::handle` 是純函式式的請求處理，
//! 由 `FakeLineHttp`（記憶體內 HttpClient，搭配虛擬時鐘）與 `FakeServer`（本機 TCP）共用。
//!
//! 可程式化：每個活動的 `draw`／`get` 回應腳本（503、401、延遲、逾時、處理後斷線…）。
//! 嚴格程度模仿真實端點：token 端點檢查 7 個欄位一字不差（含 `appId` 大小寫）與 PKCE；
//! `POST /draw` 沒有 `Content-Length` 就回 411（模擬 Akamai）。

use crate::clock::Clock;
use crate::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use crate::protocol::{b64u, APP_ID, CLIENT_ID, REDIRECT_URI};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub raw_query: String,
    /// 標頭名稱一律小寫
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub has_content_length: bool,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum Wire {
    Respond(Reply),
    Delay(Duration, Box<Wire>),
    /// 收了請求但永遠不回（模擬逾時）
    Hang,
    /// 不回應直接斷線
    Drop,
}

#[derive(Debug, Clone)]
pub enum Action {
    Status(u16),
    /// 正常處理並回 200：WON／LOST／REVIEW
    Outcome(String),
    Hang,
    Drop,
    /// 伺服器已處理（記下結果）但回應遺失（斷線）——B7「結果不確定」情境
    ProcessThenDrop(String),
    /// 預設行為（依活動的 default_outcome 處理）
    Default,
}

#[derive(Debug, Clone)]
pub struct Step {
    pub delay_ms: u64,
    pub action: Action,
}

impl Step {
    pub fn status(s: u16) -> Self {
        Self { delay_ms: 0, action: Action::Status(s) }
    }
    pub fn won() -> Self {
        Self { delay_ms: 0, action: Action::Outcome("WON".into()) }
    }
    pub fn lost() -> Self {
        Self { delay_ms: 0, action: Action::Outcome("LOST".into()) }
    }
    pub fn review() -> Self {
        Self { delay_ms: 0, action: Action::Outcome("REVIEW".into()) }
    }
    pub fn hang() -> Self {
        Self { delay_ms: 0, action: Action::Hang }
    }
    pub fn drop_conn() -> Self {
        Self { delay_ms: 0, action: Action::Drop }
    }
    pub fn process_then_drop(outcome: &str) -> Self {
        Self { delay_ms: 0, action: Action::ProcessThenDrop(outcome.into()) }
    }
    pub fn default_() -> Self {
        Self { delay_ms: 0, action: Action::Default }
    }
    pub fn delay(mut self, ms: u64) -> Self {
        self.delay_ms = ms;
        self
    }
    pub fn repeat(self, n: usize) -> Vec<Step> {
        vec![self; n]
    }
    /// `503,503,won,hang,drop,d500:503,tdwon`（控制端點用）
    pub fn parse_list(s: &str) -> Vec<Step> {
        s.split(',')
            .filter(|x| !x.trim().is_empty())
            .filter_map(|tok| {
                let tok = tok.trim();
                let (delay, rest) = match tok.strip_prefix('d').and_then(|r| r.split_once(':')) {
                    Some((ms, rest)) if ms.parse::<u64>().is_ok() => (ms.parse::<u64>().unwrap(), rest),
                    _ => (0, tok),
                };
                let step = match rest {
                    "won" => Step::won(),
                    "lost" => Step::lost(),
                    "review" => Step::review(),
                    "hang" => Step::hang(),
                    "drop" => Step::drop_conn(),
                    "default" => Step::default_(),
                    "tdwon" => Step::process_then_drop("WON"),
                    "tdlost" => Step::process_then_drop("LOST"),
                    n => Step::status(n.parse().ok()?),
                };
                Some(step.delay(delay))
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct FakeUser {
    pub sub: String,
    pub name: String,
    pub picture: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FakeCampaign {
    pub title: String,
    pub is_lottery: bool,
    pub max_ticket: i64,
    pub bot_name: String,
    pub default_outcome: String,
}

struct CodeGrant {
    user: String,
    challenge: String,
    life_secs: i64,
}

struct TokenInfo {
    user: String,
    exp_secs: i64,
    revoked: bool,
}

#[derive(Debug, Clone)]
pub struct Recorded {
    pub at_ms: i64,
    pub req: Req,
}

struct State {
    users: HashMap<String, FakeUser>,
    codes: HashMap<String, CodeGrant>,
    tokens: HashMap<String, TokenInfo>,
    campaigns: HashMap<String, FakeCampaign>,
    statuses: HashMap<(String, String), String>,
    draw_script: HashMap<String, VecDeque<Step>>,
    get_script: HashMap<String, VecDeque<Step>>,
    token_script: VecDeque<Step>,
    log: Vec<Recorded>,
    funbox_html: String,
    bh_json: String,
    short_links: HashMap<String, String>,
    skew_ms: i64,
    strict_411: bool,
    token_life_secs: i64,
    next_ticket: u64,
    next_code: u64,
}

pub struct FakeLine {
    st: Mutex<State>,
    clock: Arc<dyn Clock>,
    /// 假伺服器自己的根網址（TCP 模式用；記憶體內模式是 `http://fake.line`）
    base: Mutex<String>,
}

fn json(status: u16, v: serde_json::Value) -> Wire {
    Wire::Respond(Reply { status, headers: vec![("Content-Type".into(), "application/json; charset=utf-8".into())], body: v.to_string().into_bytes() })
}
fn text(status: u16, ct: &str, body: String) -> Wire {
    Wire::Respond(Reply { status, headers: vec![("Content-Type".into(), ct.into())], body: body.into_bytes() })
}
fn redirect(status: u16, to: &str) -> Wire {
    Wire::Respond(Reply { status, headers: vec![("Location".into(), to.into())], body: vec![] })
}

fn parse_query(q: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(q.as_bytes()).into_owned().collect()
}

impl FakeLine {
    pub fn new(clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            st: Mutex::new(State {
                users: HashMap::new(),
                codes: HashMap::new(),
                tokens: HashMap::new(),
                campaigns: HashMap::new(),
                statuses: HashMap::new(),
                draw_script: HashMap::new(),
                get_script: HashMap::new(),
                token_script: VecDeque::new(),
                log: vec![],
                funbox_html: "<html></html>".into(),
                bh_json: r#"{"stores":[],"draws":[]}"#.into(),
                short_links: HashMap::new(),
                skew_ms: 0,
                strict_411: true,
                token_life_secs: 3600,
                next_ticket: 1,
                next_code: 1,
            }),
            clock,
            base: Mutex::new("http://fake.line".into()),
        })
    }

    // ── 設定（測試／示範用） ───────────────────────────────────────────────────

    pub fn set_base(&self, base: &str) {
        *self.base.lock().unwrap() = base.trim_end_matches('/').to_string();
    }
    pub fn base(&self) -> String {
        self.base.lock().unwrap().clone()
    }
    pub fn add_user(&self, id: &str, name: &str) {
        let mut st = self.st.lock().unwrap();
        st.users.insert(id.to_string(), FakeUser { sub: format!("U{}fakesub{id}", "0".repeat(8)), name: name.to_string(), picture: None });
    }
    /// 用同一個 `sub`、不同顯示名稱模擬「同一個 LINE 帳號」；`add_user` 的 sub 依 id 決定，不同 id 即不同 LINE 帳號
    pub fn add_user_with_sub(&self, id: &str, sub: &str, name: &str) {
        self.st.lock().unwrap().users.insert(id.to_string(), FakeUser { sub: sub.to_string(), name: name.to_string(), picture: None });
    }
    pub fn add_campaign(&self, key: &str, title: &str) {
        self.st.lock().unwrap().campaigns.insert(
            key.to_string(),
            FakeCampaign { title: title.to_string(), is_lottery: true, max_ticket: 1, bot_name: "Fake Funbox".into(), default_outcome: "WON".into() },
        );
    }
    pub fn set_default_outcome(&self, key: &str, outcome: &str) {
        if let Some(c) = self.st.lock().unwrap().campaigns.get_mut(key) {
            c.default_outcome = outcome.to_string();
        }
    }
    pub fn script_draw(&self, key: &str, steps: Vec<Step>) {
        self.st.lock().unwrap().draw_script.entry(key.to_string()).or_default().extend(steps);
    }
    pub fn script_get(&self, key: &str, steps: Vec<Step>) {
        self.st.lock().unwrap().get_script.entry(key.to_string()).or_default().extend(steps);
    }
    pub fn script_token(&self, steps: Vec<Step>) {
        self.st.lock().unwrap().token_script.extend(steps);
    }
    pub fn clear_scripts(&self) {
        let mut st = self.st.lock().unwrap();
        st.draw_script.clear();
        st.get_script.clear();
        st.token_script.clear();
    }
    pub fn set_skew_ms(&self, ms: i64) {
        self.st.lock().unwrap().skew_ms = ms;
    }
    pub fn set_token_life_secs(&self, s: i64) {
        self.st.lock().unwrap().token_life_secs = s;
    }
    pub fn set_strict_411(&self, v: bool) {
        self.st.lock().unwrap().strict_411 = v;
    }
    pub fn set_funbox_html(&self, html: String) {
        self.st.lock().unwrap().funbox_html = html;
    }
    pub fn set_bh_json(&self, json: String) {
        self.st.lock().unwrap().bh_json = json;
    }
    pub fn add_short_link(&self, code: &str, to_url: &str) {
        self.st.lock().unwrap().short_links.insert(code.to_string(), to_url.to_string());
    }
    /// 讓某使用者目前所有 token 立刻失效（之後呼叫都回 401）
    pub fn revoke_user_tokens(&self, user: &str) {
        let mut st = self.st.lock().unwrap();
        for t in st.tokens.values_mut().filter(|t| t.user == user) {
            t.revoked = true;
        }
    }
    pub fn user_status(&self, user: &str, key: &str) -> Option<String> {
        self.st.lock().unwrap().statuses.get(&(user.to_string(), key.to_string())).cloned()
    }
    pub fn set_user_status(&self, user: &str, key: &str, status: &str) {
        self.st.lock().unwrap().statuses.insert((user.to_string(), key.to_string()), status.to_string());
    }
    pub fn requests(&self) -> Vec<Recorded> {
        self.st.lock().unwrap().log.clone()
    }
    pub fn count(&self, method: &str, path_contains: &str) -> usize {
        self.requests().iter().filter(|r| r.req.method == method && r.req.path.contains(path_contains)).count()
    }
    pub fn server_now_ms(&self) -> i64 {
        self.clock.now_ms() + self.st.lock().unwrap().skew_ms
    }

    /// 模擬使用者在授權頁完成登入後，瀏覽器被導回的網址（`redirect_uri&code=…&state=…`）。
    /// `authorize_url` 是 core 交給登入視窗的網址（PKCE 的 challenge 與 state 從中取出）。
    pub fn callback_url(&self, user: &str, authorize_url: &str, life_secs: Option<i64>) -> Result<String, String> {
        let u = url::Url::parse(authorize_url).map_err(|e| e.to_string())?;
        let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
        self.complete_authorize(user, &q, life_secs)
    }

    fn complete_authorize(&self, user: &str, q: &HashMap<String, String>, life_secs: Option<i64>) -> Result<String, String> {
        let mut st = self.st.lock().unwrap();
        if !st.users.contains_key(user) {
            return Err(format!("no such fake user {user}"));
        }
        if q.get("client_id").map(|s| s.as_str()) != Some(CLIENT_ID) || q.get("app_id").map(|s| s.as_str()) != Some(APP_ID) {
            return Err("bad client_id/app_id".into());
        }
        if q.get("code_challenge_method").map(|s| s.as_str()) != Some("S256") || q.get("response_type").map(|s| s.as_str()) != Some("code") {
            return Err("bad pkce/response_type".into());
        }
        if q.get("scope").map(|s| s.as_str()) != Some("openid profile") || q.contains_key("nonce") {
            return Err("bad scope or unexpected nonce".into());
        }
        let challenge = q.get("code_challenge").cloned().ok_or("no code_challenge")?;
        let state = q.get("state").cloned().ok_or("no state")?;
        let redirect = q.get("redirect_uri").cloned().ok_or("no redirect_uri")?;
        if redirect != REDIRECT_URI {
            return Err("redirect_uri mismatch".into());
        }
        let code = format!("FAKECODE{:012}", st.next_code);
        st.next_code += 1;
        let life = life_secs.unwrap_or(st.token_life_secs);
        st.codes.insert(code.clone(), CodeGrant { user: user.to_string(), challenge, life_secs: life });
        let sep = if redirect.contains('?') { '&' } else { '?' };
        Ok(format!("{redirect}{sep}code={code}&state={state}"))
    }

    fn make_id_token(&self, st: &mut State, user: &FakeUser, user_id: &str, life: i64) -> String {
        let now_s = (self.clock.now_ms() + st.skew_ms) / 1000;
        let exp = now_s + life;
        let header = b64u(br#"{"alg":"RS256","kid":"fake-kid","typ":"JWT"}"#);
        let mut claims = serde_json::json!({
            "iss": "https://access.line.me", "sub": user.sub, "aud": CLIENT_ID,
            "exp": exp, "iat": now_s, "name": user.name, "amr": ["pwd"]
        });
        if let Some(p) = &user.picture {
            claims["picture"] = serde_json::json!(p);
        }
        let payload = b64u(claims.to_string().as_bytes());
        let tok = format!("{header}.{payload}.{}", b64u(b"fake-signature-not-verified"));
        st.tokens.insert(tok.clone(), TokenInfo { user: user_id.to_string(), exp_secs: exp, revoked: false });
        tok
    }

    // ── 請求處理 ───────────────────────────────────────────────────────────────

    pub fn date_header(&self) -> String {
        let ms = self.server_now_ms();
        chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%a, %d %b %Y %H:%M:%S GMT").to_string()).unwrap_or_default()
    }

    pub fn handle(&self, req: &Req) -> Wire {
        self.st.lock().unwrap().log.push(Recorded { at_ms: self.clock.now_ms(), req: req.clone() });
        let p = req.path.as_str();
        let m = req.method.as_str();
        if p.starts_with("/__ctl/") {
            return self.control(req);
        }
        match (m, p) {
            ("GET", "/oauth2/v2.1/authorize") => self.authorize_page(req),
            ("GET", "/oauth2/v2.1/authorize/pick") => {
                let user = req.query.get("user").cloned().unwrap_or_default();
                let life = req.query.get("life").and_then(|s| s.parse().ok());
                match self.complete_authorize(&user, &req.query, life) {
                    Ok(url) => redirect(302, &url),
                    Err(e) => text(400, "text/plain; charset=utf-8", format!("fake authorize error: {e}")),
                }
            }
            ("POST", "/oauth2/v2.1/token") => self.token(req),
            ("GET", "/funbox/") | ("GET", "/funbox") => text(200, "text/html; charset=utf-8", self.st.lock().unwrap().funbox_html.clone()),
            ("GET", "/api/funbox/data") => text(200, "application/json; charset=utf-8", self.st.lock().unwrap().bh_json.clone()),
            ("GET", _) if p.starts_with("/s/") => {
                let code = &p[3..];
                match self.st.lock().unwrap().short_links.get(code) {
                    Some(to) => redirect(301, to),
                    None => text(404, "text/plain", "no such short link".into()),
                }
            }
            (_, _) if p.starts_with("/api/v2/coupon/") => self.coupon(req),
            _ => text(404, "text/plain; charset=utf-8", format!("fake: no route {m} {p}")),
        }
    }

    fn authorize_page(&self, req: &Req) -> Wire {
        let st = self.st.lock().unwrap();
        let mut users: Vec<_> = st.users.iter().collect();
        users.sort_by(|a, b| a.0.cmp(b.0));
        let mut html = String::from(
            "<!doctype html><html lang=\"zh-Hant\"><head><meta charset=\"utf-8\"><title>假 LINE 登入（本機測試）</title>\
             <style>body{font:16px system-ui,sans-serif;max-width:460px;margin:40px auto;padding:0 16px}\
             a.b{display:block;padding:12px 14px;margin:8px 0;border:1px solid #888;border-radius:6px;text-decoration:none;color:inherit}\
             a.b:hover{background:#8881}small{color:#666}</style></head><body>\
             <h2>假 LINE 登入</h2><p><small>這是本機測試用的假授權頁，不是 LINE。選一個假帳號即視為完成登入，\
             瀏覽器會被導回 redirect_uri（被核心攔截，不會連到任何真實網站）。</small></p>",
        );
        for (id, u) in users {
            for (label, life) in [("授權 1 小時", st.token_life_secs), ("授權 3 分鐘", 180), ("授權 90 秒", 90)] {
                let mut q = req.query.clone();
                q.insert("user".into(), id.clone());
                q.insert("life".into(), life.to_string());
                let qs = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(q.iter()).finish();
                html.push_str(&format!("<a class=\"b\" href=\"/oauth2/v2.1/authorize/pick?{qs}\">以「{}」登入 <small>（{label}）</small></a>", u.name));
            }
        }
        html.push_str("</body></html>");
        text(200, "text/html; charset=utf-8", html)
    }

    fn token(&self, req: &Req) -> Wire {
        let mut st = self.st.lock().unwrap();
        if let Some(step) = st.token_script.pop_front() {
            if let Action::Status(s) = step.action {
                return json(s, serde_json::json!({"error":"scripted","error_description":"scripted failure"}));
            }
        }
        let ct = req.header("content-type").unwrap_or("");
        if !ct.starts_with("application/x-www-form-urlencoded") {
            return json(400, serde_json::json!({"error":"invalid_request","error_description":"bad content-type"}));
        }
        let form = parse_query(&String::from_utf8_lossy(&req.body));
        let expected = ["grant_type", "client_id", "appId", "code", "code_verifier", "redirect_uri", "id_token_key_type"];
        let got: HashSet<&str> = form.keys().map(|s| s.as_str()).collect();
        let want: HashSet<&str> = expected.iter().copied().collect();
        if got != want {
            return json(400, serde_json::json!({"error":"invalid_request","error_description":format!("fields mismatch: got {:?}", {let mut v: Vec<_> = got.iter().collect(); v.sort(); v})}));
        }
        if form["grant_type"] != "authorization_code" || form["client_id"] != CLIENT_ID || form["appId"] != APP_ID || form["redirect_uri"] != REDIRECT_URI || form["id_token_key_type"] != "JWK" {
            return json(400, serde_json::json!({"error":"invalid_request","error_description":"bad constant field"}));
        }
        let Some(grant) = st.codes.remove(&form["code"]) else {
            return json(400, serde_json::json!({"error":"invalid_grant","error_description":"invalid code"}));
        };
        let challenge = b64u(&Sha256::digest(form["code_verifier"].as_bytes()));
        if challenge != grant.challenge {
            return json(400, serde_json::json!({"error":"invalid_grant","error_description":"code_verifier mismatch"}));
        }
        let user = st.users.get(&grant.user).cloned().unwrap();
        let id_token = self.make_id_token(&mut st, &user, &grant.user, grant.life_secs);
        json(
            200,
            serde_json::json!({"access_token":"fake-access-token-0123456789","token_type":"Bearer","refresh_token":"fake-refresh-token-0123456789","expires_in":2592000,"scope":"openid profile","id_token":id_token}),
        )
    }

    fn auth_user(&self, st: &State, req: &Req) -> Result<String, Wire> {
        let unauthorized = || json(401, serde_json::json!({"message":"Invalid idToken"}));
        let Some(h) = req.header("authorization") else { return Err(unauthorized()) };
        let Some(tok) = h.strip_prefix("Bearer ") else { return Err(unauthorized()) };
        let Some(info) = st.tokens.get(tok) else { return Err(unauthorized()) };
        let now_s = (self.clock.now_ms() + st.skew_ms) / 1000;
        if info.revoked || info.exp_secs <= now_s {
            return Err(unauthorized());
        }
        Ok(info.user.clone())
    }

    fn coupon(&self, req: &Req) -> Wire {
        let rest = &req.path["/api/v2/coupon/".len()..];
        let (key, is_draw) = match rest.strip_suffix("/draw") {
            Some(k) => (k.to_string(), true),
            None => (rest.to_string(), false),
        };
        let mut st = self.st.lock().unwrap();
        if is_draw {
            if req.method != "POST" {
                return json(405, serde_json::json!({"message":"method not allowed"}));
            }
            if st.strict_411 && !req.has_content_length {
                return text(411, "text/html", "<html><body>411 Length Required (Akamai)</body></html>".into());
            }
        } else if req.method != "GET" {
            return json(405, serde_json::json!({"message":"method not allowed"}));
        }
        let user = match self.auth_user(&st, req) {
            Ok(u) => u,
            Err(w) => return w,
        };
        let Some(camp) = st.campaigns.get(&key).cloned() else {
            return json(404, serde_json::json!({"message":"coupon not found"}));
        };
        let step = {
            let script = if is_draw { &mut st.draw_script } else { &mut st.get_script };
            script.get_mut(&key).and_then(|q| q.pop_front()).or_else(|| script.get_mut("*").and_then(|q| q.pop_front()))
        }
        .unwrap_or_else(Step::default_);
        let delay = step.delay_ms;
        let wire = match step.action {
            Action::Status(s) => json(s, serde_json::json!({"message":format!("scripted {s}")})),
            Action::Hang => Wire::Hang,
            Action::Drop => Wire::Drop,
            Action::ProcessThenDrop(outcome) => {
                if is_draw {
                    Self::process_draw(&mut st, &user, &key, &outcome);
                }
                Wire::Drop
            }
            Action::Outcome(_) | Action::Default if !is_draw => self.status_json(&st, &user, &key, &camp),
            Action::Outcome(outcome) => {
                let t = Self::process_draw(&mut st, &user, &key, &outcome);
                json(200, serde_json::json!({"lotteryStatus": outcome, "userTicketId": t}))
            }
            Action::Default => {
                let drawn = st.statuses.get(&(user.clone(), key.clone())).map(|s| s != "PENDING").unwrap_or(false);
                if drawn {
                    json(409, serde_json::json!({"message":"already drawn"}))
                } else {
                    let o = camp.default_outcome.clone();
                    let t = Self::process_draw(&mut st, &user, &key, &o);
                    json(200, serde_json::json!({"lotteryStatus": o, "userTicketId": t}))
                }
            }
        };
        if delay > 0 {
            Wire::Delay(Duration::from_millis(delay), Box::new(wire))
        } else {
            wire
        }
    }

    fn process_draw(st: &mut State, user: &str, key: &str, outcome: &str) -> String {
        st.statuses.insert((user.to_string(), key.to_string()), outcome.to_string());
        let t = format!("TICKET{:08}", st.next_ticket);
        st.next_ticket += 1;
        t
    }

    fn status_json(&self, st: &State, user: &str, key: &str, camp: &FakeCampaign) -> Wire {
        let ls = st.statuses.get(&(user.to_string(), key.to_string())).cloned();
        json(
            200,
            serde_json::json!({
                "title": camp.title, "isLottery": camp.is_lottery, "maxTicketPerUser": camp.max_ticket,
                "bot": {"name": camp.bot_name},
                "userStats": {"lotteryStatus": ls}
            }),
        )
    }

    /// 本機手動驅動用：`/__ctl/script?kind=draw&key=K&steps=503,503,won`、`/__ctl/revoke?user=U`、
    /// `/__ctl/skew?ms=5000`、`/__ctl/reset`、`/__ctl/state`
    fn control(&self, req: &Req) -> Wire {
        let cmd = &req.path["/__ctl/".len()..];
        let q = &req.query;
        match cmd {
            "script" => {
                let key = q.get("key").cloned().unwrap_or_else(|| "*".into());
                let steps = Step::parse_list(q.get("steps").map(|s| s.as_str()).unwrap_or(""));
                let n = steps.len();
                match q.get("kind").map(|s| s.as_str()) {
                    Some("get") => self.script_get(&key, steps),
                    Some("token") => self.script_token(steps),
                    _ => self.script_draw(&key, steps),
                }
                json(200, serde_json::json!({"ok":true,"queued":n}))
            }
            "revoke" => {
                self.revoke_user_tokens(q.get("user").map(|s| s.as_str()).unwrap_or(""));
                json(200, serde_json::json!({"ok":true}))
            }
            "skew" => {
                self.set_skew_ms(q.get("ms").and_then(|s| s.parse().ok()).unwrap_or(0));
                json(200, serde_json::json!({"ok":true}))
            }
            "reset" => {
                self.clear_scripts();
                self.st.lock().unwrap().statuses.clear();
                json(200, serde_json::json!({"ok":true}))
            }
            "state" => {
                let st = self.st.lock().unwrap();
                let statuses: Vec<_> = st.statuses.iter().map(|((u, k), v)| format!("{u}/{k}={v}")).collect();
                json(200, serde_json::json!({"requests": st.log.len(), "statuses": statuses, "skewMs": st.skew_ms}))
            }
            _ => json(404, serde_json::json!({"ok":false})),
        }
    }
}

/// 記憶體內的 HttpClient：直接呼叫 `FakeLine::handle`，延遲／逾時用 tokio 時間（可搭配暫停的虛擬時鐘）。
pub struct FakeLineHttp {
    pub fake: Arc<FakeLine>,
}

impl FakeLineHttp {
    pub fn new(fake: Arc<FakeLine>) -> Arc<Self> {
        Arc::new(Self { fake })
    }
}

#[async_trait]
impl HttpClient for FakeLineHttp {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let url = url::Url::parse(&req.url).map_err(|e| HttpError::Other(e.to_string()))?;
        let raw_query = url.query().unwrap_or("").to_string();
        let r = Req {
            method: req.method.clone(),
            path: url.path().to_string(),
            query: parse_query(&raw_query),
            raw_query,
            headers: req.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect(),
            has_content_length: req.body.is_some(),
            body: req.body.clone().unwrap_or_default(),
        };
        let fake = self.fake.clone();
        let fut = async move {
            let mut wire = fake.handle(&r);
            loop {
                match wire {
                    Wire::Delay(d, inner) => {
                        tokio::time::sleep(d).await;
                        wire = *inner;
                    }
                    Wire::Hang => std::future::pending::<()>().await,
                    Wire::Drop => return Err(HttpError::Other("connection reset by peer".into())),
                    Wire::Respond(rep) => {
                        let mut headers = rep.headers.clone();
                        headers.push(("Date".into(), fake.date_header()));
                        return Ok(HttpResponse { status: rep.status, headers, body: rep.body });
                    }
                }
            }
        };
        match tokio::time::timeout(req.timeout, fut).await {
            Ok(r) => r,
            Err(_) => Err(HttpError::Timeout),
        }
    }
}
