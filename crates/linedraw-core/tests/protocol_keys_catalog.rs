//! 協定、key 解析（含 4 筆真實 lin.ee 的轉址查詢）、清單來源（真實 Funbox／陀螺獵人＋fixture）。
//! 需要網路的測試：設 `LINEDRAW_OFFLINE=1` 可略過（略過時會印出訊息，不算通過證據）。

mod support;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use linedraw_core::catalog::{parse_beyblade_hunter, parse_funbox, parse_source};
use linedraw_core::http::{HttpClient, ReqwestClient};
use linedraw_core::keys::{classify_input, resolve_input, resolve_short, KeyInput};
use linedraw_core::protocol::*;
use std::io::Read;
use std::sync::Arc;

fn offline() -> bool {
    let off = std::env::var("LINEDRAW_OFFLINE").map(|v| v == "1").unwrap_or(false);
    if off {
        eprintln!("SKIPPED (LINEDRAW_OFFLINE=1)");
    }
    off
}

fn hosts() -> Vec<String> {
    Urls::default().link_hosts
}

// ── PKCE 與授權網址 ───────────────────────────────────────────────────────────────

#[test]
fn pkce_shapes() {
    let p = Pkce::generate();
    // verifier = base64url(48 bytes) = 64 字元；state = base64url(16 bytes) = 22 字元
    assert_eq!(p.verifier.len(), 64);
    assert_eq!(p.state.len(), 22);
    assert_eq!(URL_SAFE_NO_PAD.decode(&p.verifier).unwrap().len(), 48);
    assert_eq!(URL_SAFE_NO_PAD.decode(&p.state).unwrap().len(), 16);
    // challenge = base64url(sha256(verifier))
    use sha2::{Digest, Sha256};
    assert_eq!(p.challenge, URL_SAFE_NO_PAD.encode(Sha256::digest(p.verifier.as_bytes())));
    assert_ne!(Pkce::generate().verifier, p.verifier);
    // RFC 7636 附錄 B 的範例向量
    let v = Pkce::from_parts("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(), "s".into());
    assert_eq!(v.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    assert!(!format!("{p:?}").contains(&p.verifier), "Debug 不得印出 verifier");
}

#[test]
fn auth_url_matches_spec_exactly() {
    let url = build_auth_url("https://access.line.me/oauth2/v2.1/authorize", "STATE123", "CHALLENGE456");
    let expected = "https://access.line.me/oauth2/v2.1/authorize?app_id=1654883387-DxN9w07M&client_id=1654883387&scope=openid%20profile&state=STATE123&response_type=code&code_challenge_method=S256&code_challenge=CHALLENGE456&liff_sdk_version=2.31.1&type=L&redirect_uri=https%3A%2F%2Fcoupon.line-apps.com%2Fliff%2F%3Fliff.state%3D%252Fc%252F01M8XYTGFHB9CY3A6K81EQ8YWC";
    assert_eq!(url, expected);
    assert!(!url.contains("nonce"), "規格：沒有 nonce");
    // 解析回來的 redirect_uri 必須等於固定值
    let u = url::Url::parse(&url).unwrap();
    let ru = u.query_pairs().find(|(k, _)| k == "redirect_uri").unwrap().1.into_owned();
    assert_eq!(ru, REDIRECT_URI);
    assert!(is_redirect_target(&ru));
    assert!(!is_redirect_target("https://coupon.line-apps.com.evil.test/liff/"));
    assert!(!is_redirect_target("https://access.line.me/oauth2/v2.1/authorize"));
}

#[test]
fn callback_parsing_state_and_errors() {
    let ok = format!("{REDIRECT_URI}&code=ABC123&state=ST");
    assert_eq!(parse_callback(&ok, "ST").unwrap(), "ABC123");
    assert_eq!(parse_callback(&ok, "OTHER").unwrap_err(), CallbackError::StateMismatch);
    // state 缺漏也要拒絕
    assert_eq!(parse_callback(&format!("{REDIRECT_URI}&code=ABC123"), "ST").unwrap_err(), CallbackError::StateMismatch);
    assert!(matches!(
        parse_callback(&format!("{REDIRECT_URI}&error=access_denied&error_description=user+denied&state=ST"), "ST").unwrap_err(),
        CallbackError::Denied { error, description } if error == "access_denied" && description.as_deref() == Some("user denied")
    ));
    assert_eq!(parse_callback(&format!("{REDIRECT_URI}&state=ST"), "ST").unwrap_err(), CallbackError::MissingCode);
    assert_eq!(parse_callback("not a url", "ST").unwrap_err(), CallbackError::Malformed);
}

#[test]
fn token_form_fields_exact_with_appid_case() {
    let body = build_token_form("CODE", "VERIFIER");
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let names: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["grant_type", "client_id", "appId", "code", "code_verifier", "redirect_uri", "id_token_key_type"]);
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).unwrap().1.clone();
    assert_eq!(get("grant_type"), "authorization_code");
    assert_eq!(get("client_id"), "1654883387");
    assert_eq!(get("appId"), "1654883387-DxN9w07M", "appId 大小寫不對稱是故意的");
    assert_eq!(get("redirect_uri"), REDIRECT_URI);
    assert_eq!(get("id_token_key_type"), "JWK");
}

fn jwt(payload: &str) -> String {
    format!("{}.{}.{}", URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#), URL_SAFE_NO_PAD.encode(payload), URL_SAFE_NO_PAD.encode("sig"))
}

#[test]
fn jwt_claims_including_exp() {
    let t = jwt(r#"{"iss":"https://access.line.me","sub":"ub8b3562abc","aud":"1654883387","exp":1796994000,"iat":1796990400,"name":"小明","picture":"https://profile.line-scdn.net/x"}"#);
    let c = decode_id_token(&t).unwrap();
    assert_eq!(c.exp, 1_796_994_000);
    assert_eq!(c.iat, 1_796_990_400);
    assert_eq!(c.exp - c.iat, 3600, "id_token 實際只活 3600 秒");
    assert_eq!(c.sub, "ub8b3562abc");
    assert_eq!(c.name.as_deref(), Some("小明"));
    assert_eq!(c.picture.as_deref(), Some("https://profile.line-scdn.net/x"));
    assert!(decode_id_token("abc").is_err());
    assert!(decode_id_token("a.!!!.c").is_err());
    assert!(decode_id_token(&jwt(r#"{"iat":1}"#)).is_err(), "缺 exp／sub 要拒絕");
}

#[tokio::test(start_paused = true)]
async fn token_exchange_against_fake_checks_pkce_and_fields() {
    let h = support::Harness::virtual_time();
    let pkce = Pkce::generate();
    let url = build_auth_url("http://fake.line/oauth2/v2.1/authorize", &pkce.state, &pkce.challenge);
    let cb = h.fake.callback_url("alice", &url, None).unwrap();
    let code = parse_callback(&cb, &pkce.state).unwrap();
    let http: Arc<dyn HttpClient> = linedraw_core::testing::FakeLineHttp::new(h.fake.clone());
    // 錯的 verifier → 假伺服器依 PKCE 拒絕
    let bad = exchange_code(&http, "http://fake.line/oauth2/v2.1/token", &code, "wrong-verifier").await;
    assert_eq!(bad.unwrap_err().code, "token_http");
    // code 只能用一次；重新取一個
    let cb = h.fake.callback_url("alice", &url, None).unwrap();
    let code = parse_callback(&cb, &pkce.state).unwrap();
    let g = exchange_code(&http, "http://fake.line/oauth2/v2.1/token", &code, &pkce.verifier).await.unwrap();
    assert_eq!(g.claims.exp - g.claims.iat, 3600);
    assert!(g.id_token.starts_with("eyJ"));
    assert!(g.date_header.is_some());
    // 同一個 code 再用一次要失敗
    assert!(exchange_code(&http, "http://fake.line/oauth2/v2.1/token", &code, &pkce.verifier).await.is_err());
}

// ── key 解析 ──────────────────────────────────────────────────────────────────────

#[test]
fn classify_inputs() {
    let h = hosts();
    let key = "01M8Y3957QHWZRYSZVX8N22TY4";
    assert_eq!(classify_input(key, &h).unwrap(), KeyInput::Known(key.into()));
    assert_eq!(classify_input(&format!("  {key}\n"), &h).unwrap(), KeyInput::Known(key.into()));
    assert_eq!(classify_input(&format!("https://liff.line.me/1654883387-DxN9w07M/c/{key}"), &h).unwrap(), KeyInput::Known(key.into()));
    assert_eq!(classify_input(&format!("liff.line.me/1654883387-DxN9w07M/c/{key}?x=1"), &h).unwrap(), KeyInput::Known(key.into()));
    // liff.state 被 urlencode 的形式
    assert_eq!(
        classify_input(&format!("https://liff.line.me/1654883387-DxN9w07M?liff.state=%2Fc%2F{key}"), &h).unwrap(),
        KeyInput::Known(key.into())
    );
    assert_eq!(classify_input("https://lin.ee/SqIrVmW", &h).unwrap(), KeyInput::Short("https://lin.ee/SqIrVmW".into()));
    assert_eq!(classify_input("lin.ee/SqIrVmW", &h).unwrap(), KeyInput::Short("https://lin.ee/SqIrVmW".into()));
    for bad in ["", "   ", "abc", "https://evil.test/c/01M8Y3957QHWZRYSZVX8N22TY4", "http://lin.ee/x", "https://lin.ee.evil.test/a", "javascript:alert(1)", "https://lin.ee@evil.test/a", "https://lin.ee/"] {
        assert!(classify_input(bad, &h).is_err(), "{bad:?} 應被拒絕");
    }
    // 長度邊界：19 碼不是 key、41 碼不是 key
    assert!(classify_input(&"A".repeat(19), &h).is_err());
    assert!(classify_input(&"A".repeat(41), &h).is_err());
    assert!(classify_input(&"A".repeat(20), &h).is_ok());
    assert!(classify_input(&"A".repeat(40), &h).is_ok());
}

#[tokio::test(start_paused = true)]
async fn short_link_redirect_chain_with_fake() {
    let h = support::Harness::virtual_time();
    let http: Arc<dyn HttpClient> = linedraw_core::testing::FakeLineHttp::new(h.fake.clone());
    // 非 https 只在 loopback 主機才允許（假伺服器）；記憶體內假 HTTP 不看主機，只看路徑
    let hs = vec!["127.0.0.1".to_string(), "lin.ee".into(), "liff.line.me".into()];
    let fl = "http://127.0.0.1:9";
    let key = "01MOCK00000000000000000001";
    h.fake.add_short_link("ok", &format!("https://liff.line.me/1654883387-DxN9w07M/c/{key}"));
    assert_eq!(resolve_short(&http, &format!("{fl}/s/ok"), &hs).await.unwrap(), key);
    // UA 要是 Mozilla/5.0
    let last = h.fake.requests().into_iter().last().unwrap();
    assert_eq!(last.req.header("user-agent"), Some("Mozilla/5.0"));
    // 自我轉址迴圈 → 超過 8 次要中止
    h.fake.add_short_link("loop", &format!("{fl}/s/loop"));
    let err = resolve_short(&http, &format!("{fl}/s/loop"), &hs).await.unwrap_err();
    assert!(err.message.contains("8"), "{err}");
    assert_eq!(h.fake.count("GET", "/s/loop"), 9, "起始 1 次 + 跟隨 8 次");
    // 沒有 key 的終點
    assert!(resolve_short(&http, &format!("{fl}/funbox/"), &hs).await.is_err());
    // 轉址到非 LINE 網域要中止
    h.fake.add_short_link("evil", "https://evil.example/c/01MOCK00000000000000000009");
    assert!(resolve_short(&http, &format!("{fl}/s/evil"), &hs).await.is_ok(), "key 已在 Location 內，不需要連過去");
    h.fake.add_short_link("evil2", "https://evil.example/landing");
    assert!(resolve_short(&http, &format!("{fl}/s/evil2"), &hs).await.is_err());
}

/// 規格 §11 的 4 筆真實 lin.ee（會對 lin.ee 做真實轉址查詢，只有 GET）
#[tokio::test]
async fn real_lin_ee_short_links_resolve_to_known_keys() {
    if offline() {
        return;
    }
    let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new());
    let cases = [
        ("https://lin.ee/SqIrVmW", "01M8Y3957QHWZRYSZVX8N22TY4"),
        ("https://lin.ee/p6ZCIu7", "01M8Y39SHA9W01CXAV1GNP7F07"),
        ("https://lin.ee/Pb7KZZi", "01M8Y3A5Q9MFDQW13PS1RFSJGH"),
        ("https://lin.ee/V7HPOZG", "01M8Y3AJRQMM5K6S0DET2APCDF"),
    ];
    for (short, key) in cases {
        let got = resolve_input(&http, short, &hosts()).await.unwrap_or_else(|e| panic!("{short}: {e}"));
        assert_eq!(got, key, "{short}");
        eprintln!("real lin.ee {short} -> {got}");
    }
}

/// 內建的 10 個測試活動：短網址對應的活動編號必須和程式內建的一致（真實 `lin.ee` 轉址查詢，只有 GET）
#[tokio::test]
async fn real_lin_ee_resolves_all_ten_builtin_test_campaigns() {
    if offline() {
        return;
    }
    let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new());
    for (short, key) in linedraw_core::testcampaigns::TEST_CAMPAIGNS {
        let got = resolve_input(&http, short, &hosts()).await.unwrap_or_else(|e| panic!("{short}: {e}"));
        assert_eq!(got, key, "{short}");
    }
    eprintln!("real lin.ee: 10/10 built-in test campaigns match");
}

// ── 清單來源 ──────────────────────────────────────────────────────────────────────

fn gunzip(path: &str) -> String {
    let f = std::fs::File::open(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut s = String::new();
    flate2::read::GzDecoder::new(f).read_to_string(&mut s).unwrap();
    s
}

#[test]
fn funbox_fixture_20261008_parses_and_every_row_is_well_formed() {
    let rows = parse_funbox(&gunzip("funbox-20261008.html.gz")).unwrap();
    assert!(rows.len() > 10, "{}", rows.len());
    for r in &rows {
        assert!(r.url.starts_with("https://"), "{r:?}");
        assert!(!r.product.is_empty() && !r.store.is_empty());
        assert!(r.start_ms.is_none() || r.end_ms.is_none() || r.end_ms > r.start_ms);
    }
    // 順序保留
    assert!(rows.iter().enumerate().all(|(i, r)| r.ordinal == i));
    eprintln!("fixture funbox-20261008: {} rows, {} stores", rows.len(), rows.iter().map(|r| &r.store).collect::<std::collections::HashSet<_>>().len());
}

fn bh_fixture_rows(n: usize) -> String {
    // 依真實回應結構（見 tests/fixtures/beybladehunter-live-20261211-empty-draws.json 的 stores 與 draws 欄位）組成的非空資料
    let draws: Vec<_> = (0..n)
        .map(|i| {
            serde_json::json!({
                "id": 371 + i, "line_url": format!("https://lin.ee/Fix{i:04}"), "city": "台中市", "store_name": "Funbox 台中港三井店",
                "product_name": format!("UX-0{} 蒼龍爆刃", i % 9), "start_time": "2026-10-02 11:00:00", "end_time": "2026-10-03 20:30:00"
            })
        })
        .collect();
    serde_json::json!({"stores": [{"id":56,"line_id":"@620dfrfm","line_url":"https://line.me/ti/p/~@620dfrfm","city":"台中市","store_name":"台中Lalaport"}], "draws": draws}).to_string()
}

#[test]
fn beyblade_hunter_live_structure_fixture_and_nonempty_fixture() {
    // ① 真實回應結構（2026-12-11 抓的快照：stores 有資料、draws 為空）
    let live = std::fs::read_to_string(format!("{}/tests/fixtures/beybladehunter-live-20261211-empty-draws.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let v: serde_json::Value = serde_json::from_str(&live).unwrap();
    assert!(v["stores"].as_array().unwrap().len() > 10);
    assert_eq!(v["draws"].as_array().unwrap().len(), 0);
    assert!(parse_beyblade_hunter(&live).unwrap().is_empty(), "draws 為空是合法的");
    // ② 依同結構組成的非空資料
    let rows = parse_beyblade_hunter(&bh_fixture_rows(25)).unwrap();
    assert_eq!(rows.len(), 25);
    assert_eq!(rows[0].store, "Funbox 台中港三井店");
    assert_eq!(rows[0].start_ms, Some(1_790_910_000_000), "2026-10-02 11:00 台北 = 03:00Z");
    assert_eq!(parse_source("beybladehunter", &bh_fixture_rows(3)).unwrap().len(), 3);
    assert!(parse_source("nope", "").is_err());
}

#[tokio::test]
async fn real_funbox_site_fetch_and_parse_nonempty() {
    if offline() {
        return;
    }
    let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new());
    let resp = http.send(linedraw_core::http::HttpRequest::get(Urls::default().funbox_catalog).header("User-Agent", "LineDraw-Windows/0.1 (public draw catalog)")).await.unwrap();
    assert_eq!(resp.status, 200);
    let html = resp.text();
    let rows = parse_funbox(&html).unwrap_or_else(|e| panic!("真實 Funbox 解析失敗：{e}"));
    assert!(!rows.is_empty(), "真實 Funbox 解析筆數必須 > 0");
    let stores: std::collections::HashSet<_> = rows.iter().map(|r| r.store.clone()).collect();
    eprintln!("REAL Funbox: html {} bytes, {} rows, {} stores, first = {} / {}", html.len(), rows.len(), stores.len(), rows[0].store, rows[0].product);
}

#[tokio::test]
async fn real_beyblade_hunter_api_structure() {
    if offline() {
        return;
    }
    let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new());
    let resp = http.send(linedraw_core::http::HttpRequest::get(Urls::default().beyblade_catalog).header("Accept", "application/json")).await.unwrap();
    assert_eq!(resp.status, 200);
    let v = resp.json().expect("JSON");
    assert!(v["stores"].is_array() && v["draws"].is_array(), "結構應為 {{stores:[], draws:[]}}");
    let rows = parse_beyblade_hunter(&resp.text()).unwrap_or_else(|e| panic!("真實陀螺獵人解析失敗：{e}"));
    assert_eq!(rows.len(), v["draws"].as_array().unwrap().len());
    eprintln!("REAL BeybladeHunter: stores={}, draws={} (只回傳尚未結束的活動；空陣列正常)", v["stores"].as_array().unwrap().len(), rows.len());
}
