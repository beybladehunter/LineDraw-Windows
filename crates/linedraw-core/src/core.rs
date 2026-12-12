//! `Core`：把協定、授權狀態機、排程、log、清單、持久化組成一個物件，對應 IPC 契約的全部指令。
//!
//! 結構：`Core`（對外 API，薄包裝）→ `Inner`（共享狀態；`login.rs`／`jobs.rs`／`catalog_ops.rs` 各自為它加 `impl`）。
//! 所有可變狀態放在 `Inner.state`（`std::sync::Mutex`，臨界區都很短、不跨 await）。

use crate::catalog::{ParsedDraw, SOURCE_BEYBLADE, SOURCE_FUNBOX};
use crate::clock::{Clock, ClockSync};
use crate::coupon::CouponClient;
use crate::error::{CoreError, CoreResult};
use crate::http::HttpClient;
use crate::logbuf::{LogBuilder, Logger};
use crate::model::*;
use crate::protocol::{Pkce, Urls};
use crate::store::JsonFile;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{Local, TimeZone};
use linedraw_platform::{SecretBox, SleepGuard};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{watch, Semaphore};
use tokio_util::sync::CancellationToken;

/// 預檢提前量（規格 §4／§6：T − 90 秒）
pub const PREFLIGHT_LEAD_MS: i64 = 90_000;
/// 授權要涵蓋開火時間再加這段緩衝（規格 §4 B3）
pub const AUTH_BUFFER_MS: i64 = 60_000;
/// 定時抽選的第一次請求在「預定時間 + 這個值」才送出（立即抽不受影響）。
/// 時鐘靠 LINE 回應的 Date 標頭校正，精度只有 1 秒；寧可晚半秒，也不要比活動開始時間早送。
/// 顯示的預定時間、授權覆蓋判斷、預檢時間都仍以預定時間計算。
pub const FIRE_BIAS_MS: i64 = 500;
/// 同一次抽選不同帳號並行上限（規格 §5）
pub const MAX_PARALLEL: usize = 5;

#[derive(Clone)]
pub struct CoreConfig {
    pub data_dir: PathBuf,
    /// `None` 表示不寫 log 檔（測試）。Windows：`%APPDATA%\LineDraw\logs`
    pub log_dir: Option<PathBuf>,
    pub urls: Urls,
    pub request_timeout: Duration,
    /// 測試用：覆寫重試間隔（可小於 1 秒）。產品設定範圍是 1–120 整數秒。
    pub retry_interval_override: Option<Duration>,
    pub max_parallel: usize,
    pub preflight_lead_ms: i64,
    pub auth_buffer_ms: i64,
    /// 定時抽選第一次請求相對預定時間的安全偏移（毫秒），預設 [`FIRE_BIAS_MS`]
    pub fire_bias_ms: i64,
    pub ticker_interval: Duration,
    pub resolve_concurrency: usize,
    /// 第一次啟動／升級時加入 10 個測試活動（見 `testcampaigns`）。測試用 harness 可關閉。
    pub seed_test_campaigns: bool,
}

impl CoreConfig {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            log_dir: Some(data_dir.join("logs")),
            data_dir,
            urls: Urls::default(),
            request_timeout: Duration::from_secs(15),
            retry_interval_override: None,
            max_parallel: MAX_PARALLEL,
            preflight_lead_ms: PREFLIGHT_LEAD_MS,
            auth_buffer_ms: AUTH_BUFFER_MS,
            fire_bias_ms: FIRE_BIAS_MS,
            ticker_interval: Duration::from_secs(1),
            resolve_concurrency: 6,
            seed_test_campaigns: true,
        }
    }
}

/// 開登入視窗的請求（殼端實作 `LoginLauncher`）
#[derive(Debug, Clone)]
pub struct LoginWindowRequest {
    pub login_id: String,
    pub url: String,
    /// 這個帳號專屬的 WebView 資料夾（Windows：WebView2 `data_directory`）
    pub profile_dir: PathBuf,
    /// 帳號 id（uuid）；macOS 開發環境用它導出 `data_store_identifier`
    pub profile_id: String,
    pub title: String,
}

pub trait LoginLauncher: Send + Sync {
    fn open(&self, req: LoginWindowRequest) -> Result<(), String>;
    fn close(&self, login_id: &str);
}

pub struct CoreDeps {
    pub clock: Arc<dyn Clock>,
    pub http: Arc<dyn HttpClient>,
    pub secret: Arc<dyn SecretBox>,
    pub events: Arc<dyn EventSink>,
    pub notifier: Arc<dyn Notifier>,
    pub launcher: Arc<dyn LoginLauncher>,
    pub sleep_guard: Arc<dyn SleepGuard>,
}

// ── 持久化型別 ────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AccountRecord {
    pub id: String,
    pub sub: String,
    pub display_name: String,
    pub picture_url: Option<String>,
    pub expires_at_ms: Option<i64>,
    /// 加密後（DPAPI／開發用 AES-GCM）的 id_token，base64。不保存 access_token／refresh_token。
    pub token_blob: Option<String>,
    pub created_ms: i64,
}

pub(crate) struct AccountState {
    pub rec: AccountRecord,
    pub id_token: Option<String>,
    pub forced_login: bool,
    pub last_status: AccountStatus,
    pub warned_exp: Option<i64>,
    pub expired_notified_exp: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct JobRecord {
    pub job: Job,
    pub source: String,
    pub batch_id: String,
    pub campaign_title: String,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    /// 上一次 POST 的結果不確定（逾時／中斷）→ 下一次嘗試前先 GET 狀態（B7）
    pub uncertain: bool,
    pub warned: bool,
    pub relogin_notified: bool,
    pub preflighted: bool,
    pub fired: bool,
    pub created_ms: i64,
    pub ended_ms: Option<i64>,
}

pub(crate) struct JobEntry {
    pub rec: JobRecord,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DrawRecord {
    pub source: String,
    pub account_id: String,
    pub campaign_key: String,
    /// WON／LOST／REVIEW／ERROR（只有 ERROR 可被覆寫）
    pub status: String,
    pub ticket: Option<String>,
    pub updated_ms: i64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CustomCampaign {
    pub key: String,
    pub title: String,
    pub created_ms: i64,
    /// 店家欄（測試活動為「測試活動」）
    #[serde(default)]
    pub store: Option<String>,
    /// 備註（測試活動為原始短網址）
    #[serde(default)]
    pub note: Option<String>,
    /// 辨識用的固定名稱（測試活動為「測試抽選 NN」）。查到真實標題後，標題會變成「<固定名稱>・<真實標題>」。
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ResolveEntry {
    pub key: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct CatalogFile {
    pub fetched_ms: Option<i64>,
    pub rows: Vec<ParsedDraw>,
}

#[derive(Default)]
pub(crate) struct CatalogCache {
    pub file: CatalogFile,
    pub error: Option<CatalogError>,
}

pub(crate) struct PendingLogin {
    pub pkce: Pkce,
    pub account_id: String,
    pub existing: bool,
    pub exchanging: bool,
}

pub(crate) struct State {
    pub settings: Settings,
    pub accounts: Vec<AccountState>,
    pub jobs: Vec<JobEntry>,
    pub catalogs: HashMap<String, CatalogCache>,
    pub custom: Vec<CustomCampaign>,
    pub records: Vec<DrawRecord>,
    pub resolve_cache: HashMap<String, ResolveEntry>,
    pub resolve_failed_at: HashMap<String, i64>,
    pub notices: Vec<Notice>,
    pub logins: HashMap<String, PendingLogin>,
    pub syncing: bool,
    pub last_skew_warn: bool,
}

pub(crate) struct Files {
    pub accounts: JsonFile,
    pub settings: JsonFile,
    pub jobs: JsonFile,
    pub records: JsonFile,
    pub custom: JsonFile,
    pub flags: JsonFile,
    pub resolve: JsonFile,
    pub catalog_funbox: JsonFile,
    pub catalog_bh: JsonFile,
}

impl Files {
    fn catalog(&self, source: &str) -> Option<&JsonFile> {
        match source {
            SOURCE_FUNBOX => Some(&self.catalog_funbox),
            SOURCE_BEYBLADE => Some(&self.catalog_bh),
            _ => None,
        }
    }
}

pub(crate) struct Inner {
    pub cfg: CoreConfig,
    pub sync: Arc<ClockSync>,
    pub http: Arc<dyn HttpClient>,
    pub secret: Arc<dyn SecretBox>,
    pub events: Arc<dyn EventSink>,
    pub notifier: Arc<dyn Notifier>,
    pub launcher: Arc<dyn LoginLauncher>,
    pub sleep_guard: Arc<dyn SleepGuard>,
    pub logger: Logger,
    pub coupon: CouponClient,
    pub state: Mutex<State>,
    pub files: Files,
    pub acct_epoch: watch::Sender<u64>,
    pub locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub batches: Mutex<HashMap<String, Arc<Semaphore>>>,
    pub shutdown: CancellationToken,
    pub handle: tokio::runtime::Handle,
    pub resolving: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
}

/// `arm_job` 的請求
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArmRequest {
    pub campaign_key: String,
    pub account_ids: Vec<String>,
    pub mode: JobMode,
    pub fire_at_ms: Option<i64>,
}

pub fn sources() -> Vec<SourceInfo> {
    vec![
        SourceInfo { id: SOURCE_FUNBOX.into(), name: "Funbox 原站".into() },
        SourceInfo { id: SOURCE_BEYBLADE.into(), name: "陀螺獵人".into() },
    ]
}

/// 校正後時間 → 本機時區 `HH:mm`
pub fn fmt_hm(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|d| d.format("%H:%M").to_string()).unwrap_or_default()
}
pub fn fmt_hms(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|d| d.format("%H:%M:%S").to_string()).unwrap_or_default()
}

impl Core {
    /// 必須在 tokio 執行環境內呼叫（會記住目前的 runtime handle）。
    pub fn new(cfg: CoreConfig, deps: CoreDeps) -> CoreResult<Core> {
        std::fs::create_dir_all(&cfg.data_dir).map_err(|e| CoreError::new("data_dir", format!("無法建立資料夾：{e}")))?;
        let sync = Arc::new(ClockSync::new(deps.clock.clone()));
        let logger = Logger::new(deps.events.clone(), deps.clock.clone(), cfg.log_dir.clone());
        let coupon = CouponClient::new(deps.http.clone(), sync.clone(), cfg.urls.coupon_base.clone(), cfg.request_timeout);
        let d = &cfg.data_dir;
        let files = Files {
            accounts: JsonFile::new(d, "accounts.json"),
            settings: JsonFile::new(d, "settings.json"),
            jobs: JsonFile::new(d, "jobs.json"),
            records: JsonFile::new(d, "records.json"),
            custom: JsonFile::new(d, "custom-campaigns.json"),
            flags: JsonFile::new(d, "flags.json"),
            resolve: JsonFile::new(d, "link-cache.json"),
            catalog_funbox: JsonFile::new(d, "catalog-funbox.json"),
            catalog_bh: JsonFile::new(d, "catalog-beybladehunter.json"),
        };
        let clock_now = deps.clock.now_ms();
        let settings: Settings = files.settings.load().unwrap_or_default();
        let (epoch, _rx) = watch::channel(0u64);

        // 帳號：解密 token（解不開 → 視為需要重新登入）
        let recs: Vec<AccountRecord> = files.accounts.load().unwrap_or_default();
        let accounts = recs
            .into_iter()
            .map(|rec| {
                let id_token = rec
                    .token_blob
                    .as_ref()
                    .and_then(|b| STANDARD.decode(b).ok())
                    .and_then(|blob| deps.secret.open(&blob).ok())
                    .and_then(|p| String::from_utf8(p).ok());
                AccountState { rec, id_token, forced_login: false, last_status: AccountStatus::NeedsLogin, warned_exp: None, expired_notified_exp: None }
            })
            .collect();
        let mut catalogs = HashMap::new();
        for s in [SOURCE_FUNBOX, SOURCE_BEYBLADE] {
            let file = files.catalog(s).and_then(|f| f.load::<CatalogFile>()).unwrap_or_default();
            catalogs.insert(s.to_string(), CatalogCache { file, error: None });
        }
        let jobs: Vec<JobRecord> = files.jobs.load().unwrap_or_default();
        let state = State {
            settings,
            accounts,
            jobs: jobs.into_iter().map(|rec| JobEntry { rec, cancel: CancellationToken::new() }).collect(),
            catalogs,
            custom: Self::load_custom_with_test_campaigns(&files, cfg.seed_test_campaigns, clock_now),
            records: files.records.load().unwrap_or_default(),
            resolve_cache: files.resolve.load().unwrap_or_default(),
            resolve_failed_at: HashMap::new(),
            notices: vec![],
            logins: HashMap::new(),
            syncing: false,
            last_skew_warn: false,
        };
        let inner = Arc::new(Inner {
            cfg,
            sync,
            http: deps.http,
            secret: deps.secret,
            events: deps.events,
            notifier: deps.notifier,
            launcher: deps.launcher,
            sleep_guard: deps.sleep_guard,
            logger,
            coupon,
            state: Mutex::new(state),
            files,
            acct_epoch: epoch,
            locks: Mutex::new(HashMap::new()),
            batches: Mutex::new(HashMap::new()),
            shutdown: CancellationToken::new(),
            handle: tokio::runtime::Handle::current(),
            resolving: tokio::sync::Mutex::new(()),
        });
        Ok(Core { inner })
    }

    /// 讀取自訂活動；第一次（旗標尚未記錄）把 10 個測試活動補進去並記下旗標。
    /// 同編號已存在就跳過（不重複、不覆蓋標題）；使用者之後刪掉不會再加回來。
    fn load_custom_with_test_campaigns(files: &Files, enabled: bool, now: i64) -> Vec<CustomCampaign> {
        let mut custom: Vec<CustomCampaign> = files.custom.load().unwrap_or_default();
        if !enabled {
            return custom;
        }
        let mut flags: crate::testcampaigns::Flags = files.flags.load().unwrap_or_default();
        if flags.test_campaigns_seeded == 0 {
            for (i, (url, key)) in crate::testcampaigns::TEST_CAMPAIGNS.iter().enumerate() {
                if custom.iter().any(|c| c.key == *key) {
                    continue;
                }
                let label = crate::testcampaigns::label(i + 1);
                custom.push(CustomCampaign {
                    key: (*key).to_string(),
                    title: label.clone(),
                    created_ms: now,
                    store: Some(crate::testcampaigns::STORE.to_string()),
                    note: Some((*url).to_string()),
                    label: Some(label),
                });
            }
            flags.test_campaigns_seeded = 1;
            let _ = files.custom.save_durable(&custom);
            let _ = files.flags.save_durable(&flags);
        }
        custom
    }

    /// 啟動背景工作：計時器（授權到期追蹤）與持久化任務的恢復。
    pub fn start(&self) {
        let inner = self.inner.clone();
        inner.tick(); // 先算一次狀態，避免啟動瞬間狀態全是 needs_login
        inner.restore_jobs();
        let t = inner.clone();
        inner.handle.spawn(async move {
            let mut iv = tokio::time::interval(t.cfg.ticker_interval);
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = iv.tick() => t.tick(),
                    _ = t.shutdown.cancelled() => break,
                }
            }
        });
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
        let st = self.inner.state.lock().unwrap();
        for j in &st.jobs {
            j.cancel.cancel();
        }
        drop(st);
        self.inner.sleep_guard.set_prevent_sleep(false);
    }

    // ── IPC：讀取 ───────────────────────────────────────────────────────────────

    pub fn app_state(&self) -> AppState {
        self.inner.app_state()
    }
    pub fn get_settings(&self) -> Settings {
        self.inner.state.lock().unwrap().settings.clone()
    }
    pub fn get_logs(&self, since_seq: Option<u64>, limit: Option<usize>) -> Vec<LogEntry> {
        self.inner.logger.get(since_seq, limit)
    }
    pub fn export_logs(&self) -> CoreResult<ExportResult> {
        let dir = self.inner.cfg.data_dir.join("exports");
        let (path, entries) = self.inner.logger.export_to(&dir).map_err(|e| CoreError::new("export_failed", format!("匯出 log 失敗：{e}")))?;
        let filename = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(ExportResult { path: path.to_string_lossy().into_owned(), filename, entries })
    }
    pub fn clock_offset_ms(&self) -> i64 {
        self.inner.sync.offset_ms()
    }
    /// 校正後的現在時間
    pub fn now_ms(&self) -> i64 {
        self.inner.sync.now_ms()
    }
    pub fn clock_sync(&self) -> Arc<ClockSync> {
        self.inner.sync.clone()
    }

    // ── IPC：設定 ───────────────────────────────────────────────────────────────

    pub fn set_settings(&self, partial: serde_json::Value) -> CoreResult<Settings> {
        self.inner.set_settings(partial)
    }

    /// 移除一筆自訂活動（含測試活動）。移除後不會再自動加回來。已經建立的任務與抽選紀錄不受影響。
    pub fn remove_custom_campaign(&self, key: &str) -> CoreResult<()> {
        {
            let mut st = self.inner.state.lock().unwrap();
            let before = st.custom.len();
            st.custom.retain(|c| c.key != key);
            if st.custom.len() == before {
                return Err(CoreError::new("campaign_not_found", "找不到這筆自訂活動（只能移除貼上新增的活動與測試活動）"));
            }
            self.inner.save_custom(&st);
        }
        self.inner.emit_catalog();
        Ok(())
    }

    pub fn set_source(&self, source_id: &str) -> CoreResult<()> {
        if source_id != SOURCE_FUNBOX && source_id != SOURCE_BEYBLADE {
            return Err(CoreError::new("invalid_source", format!("未知的清單來源：{source_id}")));
        }
        {
            let mut st = self.inner.state.lock().unwrap();
            st.settings.source = source_id.to_string();
            let _ = self.inner.files.settings.save(&st.settings);
        }
        self.inner.emit_catalog();
        Ok(())
    }

    // ── 手動驅動（測試／示範用） ────────────────────────────────────────────────
    /// 立刻執行一次計時器邏輯（正式環境由背景任務每秒執行）
    pub fn tick(&self) {
        self.inner.tick();
    }
    /// 還沒結束的任務數（殼端用來決定「關閉視窗＝縮到系統匣」）
    pub fn active_job_count(&self) -> usize {
        self.inner.state.lock().unwrap().jobs.iter().filter(|j| !j.rec.job.state.is_terminal()).count()
    }
    pub fn jobs_snapshot(&self) -> Vec<Job> {
        self.inner.jobs_view()
    }
    pub fn accounts_snapshot(&self) -> Vec<Account> {
        self.inner.accounts_view()
    }
    pub fn notices(&self) -> Vec<Notice> {
        self.inner.state.lock().unwrap().notices.clone()
    }
    /// 取得（可能已加密保存的）id_token 前 6 碼，僅供測試確認「有 token」
    pub fn debug_has_token(&self, account_id: &str) -> bool {
        self.inner.state.lock().unwrap().accounts.iter().any(|a| a.rec.id == account_id && a.id_token.is_some())
    }
    pub fn debug_expire_account(&self, account_id: &str) {
        // 測試用：模擬伺服器端判定憑證失效（收到 401 的效果）
        self.inner.mark_forced_login(account_id);
    }
}

impl Inner {
    pub fn now(&self) -> i64 {
        self.sync.now_ms()
    }

    // ── 事件／通知 ─────────────────────────────────────────────────────────────

    pub fn log(&self, b: LogBuilder) {
        self.logger.log(b);
    }

    pub fn emit_accounts(&self) {
        self.events.emit(CoreEvent::AccountsChanged(self.accounts_view()));
    }
    pub fn emit_jobs(&self) {
        self.events.emit(CoreEvent::JobsChanged(self.jobs_view()));
        self.sync_sleep_guard();
    }
    pub fn emit_catalog(&self) {
        let (campaigns, info) = {
            let st = self.state.lock().unwrap();
            (self.campaigns_view(&st), self.catalog_info(&st))
        };
        self.events.emit(CoreEvent::CatalogChanged(CatalogChanged { campaigns, last_sync_ms: info.last_sync_ms, syncing: info.syncing, error: info.error }));
    }

    pub fn sync_sleep_guard(&self) {
        let any = self.state.lock().unwrap().jobs.iter().any(|j| !j.rec.job.state.is_terminal());
        if any != self.sleep_guard.is_preventing() {
            self.sleep_guard.set_prevent_sleep(any);
        }
    }

    /// 畫面橫幅（Notice 事件）＋（可選）系統通知
    pub fn notice(&self, kind: NoticeKind, account_id: Option<&str>, message: &str, toast: bool) {
        let n = Notice { id: uuid::Uuid::new_v4().to_string(), kind, account_id: account_id.map(|s| s.to_string()), message: message.to_string() };
        let notify = {
            let mut st = self.state.lock().unwrap();
            st.notices.push(n.clone());
            if st.notices.len() > 30 {
                st.notices.remove(0);
            }
            toast && st.settings.notifications_enabled
        };
        self.events.emit(CoreEvent::Notice(n));
        if notify {
            self.notifier.notify("LineDraw", message);
        }
    }

    /// 純系統通知（例如抽選結果），不產生橫幅
    pub fn toast(&self, message: &str) {
        let on = self.state.lock().unwrap().settings.notifications_enabled;
        if on {
            self.notifier.notify("LineDraw", message);
        }
    }

    // ── 帳號檢視 ───────────────────────────────────────────────────────────────

    pub fn derive_status(&self, a: &AccountState, now: i64, warn_min: u32) -> (AccountStatus, Option<i64>) {
        let exp = a.rec.expires_at_ms;
        match (&a.id_token, exp) {
            (Some(_), Some(exp)) if !a.forced_login && exp > now => {
                let rem = exp - now;
                if rem <= warn_min as i64 * 60_000 {
                    (AccountStatus::Expiring, Some(rem))
                } else {
                    (AccountStatus::Active, Some(rem))
                }
            }
            _ => (AccountStatus::NeedsLogin, None),
        }
    }

    pub fn accounts_view(&self) -> Vec<Account> {
        let now = self.now();
        let st = self.state.lock().unwrap();
        st.accounts
            .iter()
            .map(|a| {
                let (status, rem) = self.derive_status(a, now, st.settings.expiry_warn_min);
                Account {
                    id: a.rec.id.clone(),
                    display_name: a.rec.display_name.clone(),
                    picture_url: a.rec.picture_url.clone(),
                    status,
                    expires_at_ms: if status == AccountStatus::NeedsLogin { None } else { a.rec.expires_at_ms },
                    remaining_sec: rem.map(|r| r / 1000),
                }
            })
            .collect()
    }

    pub fn jobs_view(&self) -> Vec<Job> {
        let st = self.state.lock().unwrap();
        st.jobs.iter().map(|j| j.rec.job.clone()).collect()
    }

    pub fn account_name(&self, id: &str) -> String {
        self.state.lock().unwrap().accounts.iter().find(|a| a.rec.id == id).map(|a| a.rec.display_name.clone()).unwrap_or_else(|| "（已移除的帳號）".into())
    }

    /// 收到 401：這個 token 不能再用。到期時間改成現在並寫入磁碟，重啟後也不會再把它當成有效授權。
    pub fn mark_forced_login(&self, account_id: &str) {
        {
            let now = self.now();
            let mut st = self.state.lock().unwrap();
            if let Some(a) = st.accounts.iter_mut().find(|a| a.rec.id == account_id) {
                a.forced_login = true;
                a.rec.expires_at_ms = Some(a.rec.expires_at_ms.map(|e| e.min(now)).unwrap_or(now));
            }
            self.save_accounts(&st);
        }
        self.emit_accounts();
        self.bump_accounts();
    }

    /// 通知所有等待帳號變動的任務（登入成功／被標記失效）
    pub fn bump_accounts(&self) {
        self.acct_epoch.send_modify(|v| *v += 1);
    }

    /// 該帳號目前可用的 id_token 與到期時間（已校正）。無效則 None。
    pub fn valid_auth(&self, account_id: &str) -> Option<(String, i64)> {
        let now = self.now();
        let st = self.state.lock().unwrap();
        let a = st.accounts.iter().find(|a| a.rec.id == account_id)?;
        let exp = a.rec.expires_at_ms?;
        if a.forced_login || exp <= now {
            return None;
        }
        a.id_token.clone().map(|t| (t, exp))
    }

    // ── 計時器（授權到期追蹤，規格 §4 B1／B2） ─────────────────────────────────

    pub fn tick(&self) {
        let now = self.now();
        let mut changed = false;
        let mut todo_warn: Vec<(String, String, i64)> = vec![];
        let mut todo_expired: Vec<(String, String, i64)> = vec![];
        {
            let mut st = self.state.lock().unwrap();
            let warn_min = st.settings.expiry_warn_min;
            let active: Vec<String> =
                st.jobs.iter().filter(|j| j.rec.job.state.holds_account_lock()).map(|j| j.rec.job.account_id.clone()).collect();
            for a in st.accounts.iter_mut() {
                let (status, _) = self.derive_status(a, now, warn_min);
                if status != a.last_status {
                    a.last_status = status;
                    changed = true;
                }
                let exp = a.rec.expires_at_ms;
                if status == AccountStatus::Expiring {
                    if let Some(exp) = exp {
                        if a.warned_exp != Some(exp) && !active.contains(&a.rec.id) {
                            a.warned_exp = Some(exp);
                            todo_warn.push((a.rec.id.clone(), a.rec.display_name.clone(), exp - now));
                        }
                    }
                }
                if status == AccountStatus::NeedsLogin {
                    if let Some(exp) = exp {
                        if a.id_token.is_some() && exp <= now && a.expired_notified_exp != Some(exp) && !active.contains(&a.rec.id) {
                            a.expired_notified_exp = Some(exp);
                            todo_expired.push((a.rec.id.clone(), a.rec.display_name.clone(), exp));
                        }
                    }
                }
            }
        }
        for (id, name, rem) in todo_warn {
            let left = if rem < 90_000 { format!("{} 秒", (rem.max(0) + 999) / 1000) } else { format!("約 {} 分鐘", (rem + 59_999) / 60_000) };
            let msg = format!("「{name}」的授權剩{left}，請重新登入");
            self.log(LogBuilder::warn("TOKEN_EXPIRING", format!("授權即將到期（剩 {}）", fmt_remaining(rem))).account(name));
            self.notice(NoticeKind::TokenExpiring, Some(&id), &msg, true);
        }
        for (id, name, _exp) in todo_expired {
            self.log(LogBuilder::warn("TOKEN_EXPIRED", "授權已到期，需要重新登入").account(name.clone()));
            self.notice(NoticeKind::TokenExpired, Some(&id), &format!("「{name}」的授權已過期，請重新登入"), true);
        }
        // 時鐘偏差
        let warn = self.sync.skew_warning();
        let skew_changed = {
            let mut st = self.state.lock().unwrap();
            let c = st.last_skew_warn != warn;
            st.last_skew_warn = warn;
            c
        };
        if skew_changed {
            if warn {
                let off = self.sync.offset_ms();
                let msg = format!("本機時鐘與 LINE 伺服器相差約 {:.1} 秒（超過 2 秒）。定時抽選與授權倒數會以伺服器時間校正，建議也校準系統時間。", off as f64 / 1000.0);
                self.log(LogBuilder::warn("CLOCK_SKEW", msg.clone()));
                self.notice(NoticeKind::ClockSkew, None, &msg, false);
            } else {
                self.log(LogBuilder::info("CLOCK_SKEW", "本機時鐘偏差已恢復正常（≤ 2 秒）"));
            }
            changed = true;
        }
        if changed {
            self.emit_accounts();
        }
    }

    // ── 設定 ───────────────────────────────────────────────────────────────────

    pub fn set_settings(&self, partial: serde_json::Value) -> CoreResult<Settings> {
        let obj = partial.as_object().ok_or_else(|| CoreError::new("invalid_settings", "設定必須是物件"))?;
        let mut s = self.state.lock().unwrap().settings.clone();
        fn int(v: &serde_json::Value, name: &str, lo: u32, hi: u32) -> CoreResult<u32> {
            let n = v.as_u64().ok_or_else(|| CoreError::new("invalid_settings", format!("{name} 必須是整數")))?;
            if n < lo as u64 || n > hi as u64 {
                return Err(CoreError::new("invalid_settings", format!("{name} 必須介於 {lo}–{hi}")));
            }
            Ok(n as u32)
        }
        fn boolean(v: &serde_json::Value, name: &str) -> CoreResult<bool> {
            v.as_bool().ok_or_else(|| CoreError::new("invalid_settings", format!("{name} 必須是布林值")))
        }
        for (k, v) in obj {
            match k.as_str() {
                "retryEnabled" => s.retry_enabled = boolean(v, k)?,
                "retryIntervalSec" => s.retry_interval_sec = int(v, "重試間隔（秒）", 1, 120)?,
                "retryMaxAttempts" => s.retry_max_attempts = int(v, "最多嘗試次數", 1, 999)?,
                "expiryWarnMin" => s.expiry_warn_min = int(v, "授權即將到期提醒（分鐘）", 1, 50)?,
                "reloginLeadMin" => s.relogin_lead_min = int(v, "定時抽選前提醒重新登入（分鐘）", 1, 55)?,
                "notificationsEnabled" => s.notifications_enabled = boolean(v, k)?,
                "source" => {
                    let id = v.as_str().unwrap_or("");
                    if id != SOURCE_FUNBOX && id != SOURCE_BEYBLADE {
                        return Err(CoreError::new("invalid_settings", "未知的清單來源"));
                    }
                    s.source = id.to_string();
                }
                other => return Err(CoreError::new("invalid_settings", format!("未知的設定項目：{other}"))),
            }
        }
        let source_changed;
        {
            let mut st = self.state.lock().unwrap();
            source_changed = st.settings.source != s.source;
            st.settings = s.clone();
            let _ = self.files.settings.save_durable(&st.settings);
        }
        if source_changed {
            self.emit_catalog();
        }
        // 提醒門檻改變 → 狀態可能改變
        self.tick();
        Ok(s)
    }

    // ── 清單檢視 ───────────────────────────────────────────────────────────────

    pub fn catalog_info(&self, st: &State) -> CatalogInfo {
        let c = st.catalogs.get(&st.settings.source);
        CatalogInfo { last_sync_ms: c.and_then(|c| c.file.fetched_ms), syncing: st.syncing, error: c.and_then(|c| c.error.clone()) }
    }

    pub fn app_state(&self) -> AppState {
        let accounts = self.accounts_view();
        let now = self.now();
        let st = self.state.lock().unwrap();
        let ids: HashMap<String, AccountStatus> = accounts.iter().map(|a| (a.id.clone(), a.status)).collect();
        // 只放「目前仍有效」的提醒（UI 會把它們全部顯示成橫幅直到使用者關閉）：
        // 帳號層級的提醒在該帳號重新登入後就不再回傳；gave_up 是一次性事件，不回傳；時鐘警告只在偏差仍存在時回傳。
        let skew = self.sync.skew_warning();
        let mut notices: Vec<Notice> = Vec::new();
        for n in st.notices.iter().rev() {
            let keep = match (&n.account_id, n.kind) {
                (Some(id), NoticeKind::ReloginNeeded | NoticeKind::TokenExpiring | NoticeKind::TokenExpired) => {
                    matches!(ids.get(id), Some(AccountStatus::NeedsLogin) | Some(AccountStatus::Expiring))
                }
                (_, NoticeKind::ClockSkew) => skew,
                (_, NoticeKind::GaveUp) => false,
                _ => true,
            };
            // 同一個（種類，帳號）只留最新一則
            if keep && !notices.iter().any(|x| x.kind == n.kind && x.account_id == n.account_id) {
                notices.push(n.clone());
            }
        }
        notices.reverse();
        let _ = now;
        AppState {
            accounts,
            campaigns: self.campaigns_view(&st),
            jobs: st.jobs.iter().map(|j| j.rec.job.clone()).collect(),
            settings: st.settings.clone(),
            sources: sources(),
            catalog: self.catalog_info(&st),
            clock_offset_ms: self.sync.offset_ms(),
            clock_skew_warning: self.sync.skew_warning(),
            max_accounts: None,
            notices,
        }
    }

    // ── 持久化 ─────────────────────────────────────────────────────────────────

    pub fn save_accounts(&self, st: &State) {
        let recs: Vec<&AccountRecord> = st.accounts.iter().map(|a| &a.rec).collect();
        let _ = self.files.accounts.save_durable(&recs);
    }
    pub fn save_jobs(&self, st: &State) {
        // 只保留最近 200 筆已結束的任務，避免檔案無限長大
        let mut recs: Vec<&JobRecord> = st.jobs.iter().map(|j| &j.rec).collect();
        let terminal = recs.iter().filter(|r| r.job.state.is_terminal()).count();
        if terminal > 200 {
            let mut drop_n = terminal - 200;
            recs.retain(|r| {
                if drop_n > 0 && r.job.state.is_terminal() {
                    drop_n -= 1;
                    false
                } else {
                    true
                }
            });
        }
        let _ = self.files.jobs.save(&recs);
    }
    pub fn save_records(&self, st: &State) {
        let _ = self.files.records.save(&st.records);
    }
    pub fn save_custom(&self, st: &State) {
        let _ = self.files.custom.save(&st.custom);
    }
    pub fn save_resolve(&self, st: &State) {
        let _ = self.files.resolve.save(&st.resolve_cache);
    }
    pub fn save_catalog(&self, st: &State, source: &str) {
        if let (Some(f), Some(c)) = (self.files.catalog(source), st.catalogs.get(source)) {
            let _ = f.save(&c.file);
        }
    }

    pub fn profile_dir(&self, account_id: &str) -> PathBuf {
        self.cfg.data_dir.join("profiles").join(account_id)
    }

    pub fn account_lock(&self, account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.locks.lock().unwrap().entry(account_id.to_string()).or_default().clone()
    }

    pub fn batch_semaphore(&self, batch_id: &str) -> Arc<Semaphore> {
        self.batches.lock().unwrap().entry(batch_id.to_string()).or_insert_with(|| Arc::new(Semaphore::new(self.cfg.max_parallel))).clone()
    }

    /// 紀錄的「最好」結果排序：won > review > lost > pending
    pub fn best_status(statuses: &BTreeMap<String, MyStatus>) -> Option<MyStatus> {
        let rank = |s: &MyStatus| match s {
            MyStatus::Won => 4,
            MyStatus::Review => 3,
            MyStatus::Lost => 2,
            MyStatus::Pending => 1,
        };
        statuses.values().max_by_key(|s| rank(s)).copied()
    }
}

pub fn fmt_remaining(ms: i64) -> String {
    let s = (ms.max(0)) / 1000;
    format!("{:02}:{:02}", s / 60, s % 60)
}
