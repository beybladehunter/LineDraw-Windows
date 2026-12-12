//! 清單：同步（Funbox HTML／陀螺獵人 JSON）、短網址解析成活動 key、自訂活動、活動檢視。

use crate::catalog::{self, ParsedDraw, SOURCE_BEYBLADE, SOURCE_CUSTOM, SOURCE_FUNBOX};
use crate::core::*;
use crate::error::{CoreError, CoreResult};
use crate::http::HttpRequest;
use crate::keys::{self, KeyInput};
use crate::logbuf::LogBuilder;
use crate::model::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// 解析快取有效期（短網址可能被回收到新活動）
const RESOLVE_TTL_MS: i64 = 6 * 3600 * 1000;
/// 解析失敗後多久內不再重試
const RESOLVE_RETRY_MS: i64 = 5 * 60 * 1000;

/// 尚未解析出 key 的短網址，用網址雜湊當暫時識別
pub fn placeholder_key(url: &str) -> String {
    let h: String = Sha256::digest(url.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("link:{h}")
}

pub(crate) struct FoundCampaign {
    pub key: String,
    pub title: String,
    pub source: String,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

impl Inner {
    fn key_for_url(&self, st: &State, url: &str) -> String {
        if let Some(e) = st.resolve_cache.get(url) {
            return e.key.clone();
        }
        if let Ok(KeyInput::Known(k)) = keys::classify_input(url, &self.cfg.urls.link_hosts) {
            return k;
        }
        placeholder_key(url)
    }

    fn statuses_for(&self, st: &State, source: &str, key: &str) -> BTreeMap<String, MyStatus> {
        let mut m = BTreeMap::new();
        for r in st.records.iter().filter(|r| r.source == source && r.campaign_key == key) {
            let s = match r.status.as_str() {
                "WON" => MyStatus::Won,
                "LOST" => MyStatus::Lost,
                "REVIEW" => MyStatus::Review,
                "PENDING" => MyStatus::Pending,
                _ => continue,
            };
            m.insert(r.account_id.clone(), s);
        }
        m
    }

    fn row_campaign(&self, st: &State, source: &str, d: &ParsedDraw) -> Campaign {
        let key = self.key_for_url(st, &d.url);
        let by = self.statuses_for(st, source, &key);
        Campaign {
            title: format!("【{}】{}", d.store, d.product),
            city: Some(d.city.clone()),
            store: Some(d.store.clone()),
            product: Some(d.product.clone()),
            start_ms: d.start_ms,
            end_ms: d.end_ms,
            source: source.to_string(),
            note: None,
            my_status: Inner::best_status(&by),
            status_by_account: by,
            key,
        }
    }

    /// 目前來源的活動 ＋ 自訂活動（自訂的排在最前）。同一個 key 只留第一筆。
    pub fn campaigns_view(&self, st: &State) -> Vec<Campaign> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for c in &st.custom {
            let by = self.statuses_for(st, SOURCE_CUSTOM, &c.key);
            seen.insert(c.key.clone());
            out.push(Campaign {
                key: c.key.clone(),
                title: c.title.clone(),
                city: None,
                store: c.store.clone(),
                product: None,
                start_ms: None,
                end_ms: None,
                source: SOURCE_CUSTOM.into(),
                note: c.note.clone(),
                my_status: Inner::best_status(&by),
                status_by_account: by,
            });
        }
        if let Some(cat) = st.catalogs.get(&st.settings.source) {
            for d in &cat.file.rows {
                let c = self.row_campaign(st, &st.settings.source, d);
                if seen.insert(c.key.clone()) {
                    out.push(c);
                }
            }
        }
        out
    }

    /// 以 key（或暫時識別）找活動；找不到但 key 格式正確 → 當作自訂活動
    pub(crate) async fn find_campaign(self: &Arc<Self>, key_or_placeholder: &str) -> CoreResult<FoundCampaign> {
        let mut key = key_or_placeholder.to_string();
        if key.starts_with("link:") {
            // 暫時識別 → 找回原網址並立即解析
            let url = {
                let st = self.state.lock().unwrap();
                st.catalogs.values().flat_map(|c| c.file.rows.iter()).find(|d| placeholder_key(&d.url) == key).map(|d| d.url.clone())
            };
            let Some(url) = url else { return Err(CoreError::new("campaign_not_found", "找不到這筆活動，請重新同步清單")) };
            key = self.resolve_url(&url).await?;
        }
        let st = self.state.lock().unwrap();
        let cur = st.settings.source.clone();
        let mut order = vec![cur.clone()];
        for s in [SOURCE_FUNBOX, SOURCE_BEYBLADE] {
            if s != cur {
                order.push(s.to_string());
            }
        }
        // 目前來源 → 自訂 → 另一個來源
        for (i, s) in order.iter().enumerate() {
            if i == 1 {
                if let Some(c) = st.custom.iter().find(|c| c.key == key) {
                    return Ok(FoundCampaign { key: c.key.clone(), title: c.title.clone(), source: SOURCE_CUSTOM.into(), start_ms: None, end_ms: None });
                }
            }
            if let Some(cat) = st.catalogs.get(s) {
                for d in &cat.file.rows {
                    if self.key_for_url(&st, &d.url) == key {
                        return Ok(FoundCampaign {
                            key: key.clone(),
                            title: format!("【{}】{}", d.store, d.product),
                            source: s.clone(),
                            start_ms: d.start_ms,
                            end_ms: d.end_ms,
                        });
                    }
                }
            }
        }
        drop(st);
        if keys::is_valid_key(&key) {
            self.add_custom(&key);
            return Ok(FoundCampaign { key: key.clone(), title: default_title(&key), source: SOURCE_CUSTOM.into(), start_ms: None, end_ms: None });
        }
        Err(CoreError::new("campaign_not_found", "找不到這筆活動"))
    }

    fn add_custom(&self, key: &str) -> Campaign {
        {
            let mut st = self.state.lock().unwrap();
            if !st.custom.iter().any(|c| c.key == key) {
                st.custom.insert(0, CustomCampaign { key: key.to_string(), title: default_title(key), created_ms: self.now(), store: None, note: None, label: None });
                self.save_custom(&st);
            }
        }
        self.emit_catalog();
        let st = self.state.lock().unwrap();
        self.campaigns_view(&st).into_iter().find(|c| c.key == key).expect("custom campaign present")
    }

    /// 預檢取得活動標題後，補上自訂活動的名稱。
    /// 預設名稱（「自訂活動 xxxx…」）直接換成真實標題；有固定名稱的（測試活動「測試抽選 NN」）改成「測試抽選 NN・真實標題」，不丟掉辨識度。
    pub(crate) fn update_custom_title(&self, key: &str, title: &str) {
        if title.is_empty() {
            return;
        }
        let mut changed = false;
        {
            let mut st = self.state.lock().unwrap();
            if let Some(c) = st.custom.iter_mut().find(|c| c.key == key) {
                let new_title = match &c.label {
                    Some(label) if c.title == *label => Some(format!("{label}・{title}")),
                    Some(_) => None,
                    None if c.title == default_title(key) => Some(title.to_string()),
                    None => None,
                };
                if let Some(t) = new_title {
                    if t != c.title {
                        c.title = t;
                        changed = true;
                    }
                }
            }
            if changed {
                self.save_custom(&st);
            }
        }
        if changed {
            self.emit_catalog();
        }
    }

    /// 短網址 → key（先查快取）
    pub(crate) async fn resolve_url(self: &Arc<Self>, url: &str) -> CoreResult<String> {
        {
            let st = self.state.lock().unwrap();
            if let Some(e) = st.resolve_cache.get(url) {
                return Ok(e.key.clone());
            }
        }
        let key = keys::resolve_input(&self.http, url, &self.cfg.urls.link_hosts).await?;
        {
            let mut st = self.state.lock().unwrap();
            st.resolve_cache.insert(url.to_string(), ResolveEntry { key: key.clone(), at_ms: self.now() });
            self.save_resolve(&st);
        }
        Ok(key)
    }

    async fn fetch_text(&self, url: &str, accept: &str) -> Result<String, String> {
        let req = HttpRequest::get(url)
            .header("User-Agent", "LineDraw-Windows/0.1 (public draw catalog)")
            .header("Accept", accept)
            .timeout(Duration::from_secs(20));
        let resp = self.http.send(req).await.map_err(|e| format!("連線失敗：{e}"))?;
        if resp.status != 200 {
            return Err(format!("來源回應 HTTP {}", resp.status));
        }
        if resp.body.len() > catalog::MAX_BYTES {
            return Err("來源頁面過大".into());
        }
        String::from_utf8(resp.body).map_err(|_| "來源回應不是有效的 UTF-8".into())
    }

    pub(crate) async fn refresh_catalog(self: &Arc<Self>, wait_resolve: bool) -> CoreResult<()> {
        let (source, accept, url) = {
            let mut st = self.state.lock().unwrap();
            st.syncing = true;
            let s = st.settings.source.clone();
            let (accept, url) = if s == SOURCE_BEYBLADE {
                ("application/json", self.cfg.urls.beyblade_catalog.clone())
            } else {
                ("text/html", self.cfg.urls.funbox_catalog.clone())
            };
            (s, accept, url)
        };
        self.emit_catalog();
        let t0 = std::time::Instant::now();
        let result = match self.fetch_text(&url, accept).await {
            Ok(text) => catalog::parse_source(&source, &text),
            Err(e) => Err(e),
        };
        match result {
            Err(msg) => {
                {
                    let mut st = self.state.lock().unwrap();
                    st.syncing = false;
                    if let Some(c) = st.catalogs.get_mut(&source) {
                        c.error = Some(CatalogError { code: "catalog_failed".into(), message: msg.clone() });
                    }
                }
                self.log(LogBuilder::error("CATALOG", format!("同步清單失敗（{source}）：{msg}。已保留上次的清單")));
                self.emit_catalog();
                Err(CoreError::new("catalog_failed", format!("同步清單失敗：{msg}（已保留上次的清單）")))
            }
            Ok(rows) => {
                let n = rows.len();
                {
                    let mut st = self.state.lock().unwrap();
                    st.syncing = false;
                    let now = self.now();
                    let c = st.catalogs.entry(source.clone()).or_default();
                    c.file = CatalogFile { fetched_ms: Some(now), rows };
                    c.error = None;
                    self.save_catalog(&st, &source);
                }
                self.log(LogBuilder::info("CATALOG", format!("同步清單完成（{source}）：{n} 筆，{} ms", t0.elapsed().as_millis())));
                self.emit_catalog();
                if wait_resolve {
                    self.resolve_pending_links().await;
                } else {
                    let me = self.clone();
                    self.handle.spawn(async move { me.resolve_pending_links().await });
                }
                Ok(())
            }
        }
    }

    /// 把目前清單裡還沒解析的短網址解析成活動 key（並行有上限；失敗的 5 分鐘內不再重試）
    pub(crate) async fn resolve_pending_links(self: &Arc<Self>) {
        let _g = self.resolving.lock().await;
        let now = self.now();
        let todo: Vec<String> = {
            let st = self.state.lock().unwrap();
            let mut seen = HashSet::new();
            st.catalogs
                .get(&st.settings.source)
                .map(|c| c.file.rows.iter().map(|d| d.url.clone()).collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .filter(|u| {
                    let fresh = st.resolve_cache.get(u).map(|e| now - e.at_ms < RESOLVE_TTL_MS).unwrap_or(false);
                    let known = matches!(keys::classify_input(u, &self.cfg.urls.link_hosts), Ok(KeyInput::Known(_)));
                    let recently_failed = st.resolve_failed_at.get(u).map(|t| now - t < RESOLVE_RETRY_MS).unwrap_or(false);
                    !fresh && !known && !recently_failed && seen.insert(u.clone())
                })
                .collect()
        };
        if todo.is_empty() {
            return;
        }
        let total = todo.len();
        self.log(LogBuilder::info("CATALOG", format!("解析 {total} 個短網址成活動編號…")));
        let sem = Arc::new(tokio::sync::Semaphore::new(self.cfg.resolve_concurrency.max(1)));
        let mut set = tokio::task::JoinSet::new();
        for url in todo {
            let me = self.clone();
            let sem = sem.clone();
            set.spawn(async move {
                let _p = sem.acquire().await;
                let r = keys::resolve_short(&me.http, &url, &me.cfg.urls.link_hosts).await;
                (url, r)
            });
        }
        let (mut ok, mut failed, mut since_emit) = (0usize, 0usize, 0usize);
        while let Some(joined) = set.join_next().await {
            let Ok((url, r)) = joined else { continue };
            {
                let mut st = self.state.lock().unwrap();
                match r {
                    Ok(key) => {
                        ok += 1;
                        st.resolve_cache.insert(url, ResolveEntry { key, at_ms: self.now() });
                    }
                    Err(_) => {
                        failed += 1;
                        st.resolve_failed_at.insert(url, self.now());
                    }
                }
            }
            since_emit += 1;
            if since_emit >= 20 {
                since_emit = 0;
                self.emit_catalog();
            }
        }
        {
            let st = self.state.lock().unwrap();
            self.save_resolve(&st);
        }
        self.emit_catalog();
        let b = if failed == 0 { LogBuilder::info("CATALOG", format!("短網址解析完成：{ok}/{total}")) } else { LogBuilder::warn("CATALOG", format!("短網址解析完成：成功 {ok}、失敗 {failed}（稍後會再試）")) };
        self.log(b);
    }
}

pub(crate) fn default_title(key: &str) -> String {
    format!("自訂活動 {}…", key.chars().take(8).collect::<String>())
}

impl Core {
    /// 同步目前來源的清單。成功後短網址在背景解析成活動編號（完成時送 `catalog_changed`）。
    pub async fn refresh_catalog(&self) -> CoreResult<()> {
        self.inner.refresh_catalog(false).await
    }
    /// 同上，但等到短網址全部解析完才返回（測試／示範用）
    pub async fn refresh_catalog_and_resolve(&self) -> CoreResult<()> {
        self.inner.refresh_catalog(true).await
    }
    pub async fn resolve_pending_links(&self) {
        self.inner.resolve_pending_links().await
    }
    /// 手動貼上連結／編號新增活動（規格 §8、§3.3 的 key 解析）
    pub async fn add_custom_campaign(&self, url_or_key: &str) -> CoreResult<Campaign> {
        let key = keys::resolve_input(&self.inner.http, url_or_key, &self.inner.cfg.urls.link_hosts).await?;
        Ok(self.inner.add_custom(&key))
    }
}
