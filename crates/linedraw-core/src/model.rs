//! IPC 資料形狀（規格 §10.3）。欄位名稱一律 camelCase，列舉值依契約（snake_case）。
//! 與 UI 端 `ui/src/types.ts` 對齊；契約沒寫死的部分（AppState／LoginEvent／ExportResult）依 UI 端選定的形狀。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    NeedsLogin,
    Active,
    Expiring,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture_url: Option<String>,
    pub status: AccountStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_sec: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MyStatus {
    Won,
    Lost,
    Review,
    Pending,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Campaign {
    pub key: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<i64>,
    pub source: String,
    /// 備註（例如測試活動的原始短網址）；一般活動沒有
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub note: Option<String>,
    /// 各帳號結果中「最好」的一個：won > review > lost > pending。沒有任何紀錄時為 null。
    pub my_status: Option<MyStatus>,
    /// 【契約外的附加欄位】accountId -> 該帳號的結果
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub status_by_account: BTreeMap<String, MyStatus>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Waiting,
    WaitingLogin,
    Preflight,
    Drawing,
    RetryWait,
    PausedLogin,
    Done,
    GaveUp,
    SkippedNeedsLogin,
    Cancelled,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(self, JobState::Done | JobState::GaveUp | JobState::SkippedNeedsLogin | JobState::Cancelled)
    }
    /// 正在占用「同一帳號依序」鎖的狀態
    pub fn holds_account_lock(self) -> bool {
        matches!(self, JobState::Preflight | JobState::Drawing | JobState::RetryWait)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub campaign_key: String,
    pub account_id: String,
    pub state: JobState,
    pub fire_at_ms: i64,
    pub attempt: u32,
    pub max_attempts: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry_at_ms: Option<i64>,
    /// `WON`／`LOST`／`REVIEW`；活動原本就有結果時為 `ALREADY:WON` 之類
    pub result: Option<String>,
    // ── 以下是契約外的附加欄位（皆為選填，UI 不認得可忽略） ──
    /// 最近一次狀態說明（例如「活動已結束」「503 重試用盡」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `waiting_login` 時：最早可以重新登入的時間（B3「請在 HH:mm 之後重新登入」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relogin_after_ms: Option<i64>,
    /// at_start／at_time／now
    pub mode: JobMode,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobMode {
    AtStart,
    AtTime,
    Now,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub retry_enabled: bool,
    pub retry_interval_sec: u32,
    pub retry_max_attempts: u32,
    pub expiry_warn_min: u32,
    pub relogin_lead_min: u32,
    pub notifications_enabled: bool,
    pub source: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            retry_enabled: true,
            retry_interval_sec: 3,
            retry_max_attempts: 30,
            expiry_warn_min: 10,
            relogin_lead_min: 15,
            notifications_enabled: true,
            source: "funbox".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub seq: u64,
    pub ts_ms: i64,
    pub level: LogLevel,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    ReloginNeeded,
    TokenExpiring,
    TokenExpired,
    GaveUp,
    ClockSkew,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub id: String,
    pub kind: NoticeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CatalogInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_sync_ms: Option<i64>,
    pub syncing: bool,
    /// 最近一次同步失敗的原因；有錯誤時 campaigns 仍是上次的清單（規格 §8-④）
    pub error: Option<CatalogError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    pub accounts: Vec<Account>,
    pub campaigns: Vec<Campaign>,
    pub jobs: Vec<Job>,
    pub settings: Settings,
    pub sources: Vec<SourceInfo>,
    pub catalog: CatalogInfo,
    pub clock_offset_ms: i64,
    /// 與伺服器時鐘差超過 2 秒（規格 §4）
    pub clock_skew_warning: bool,
    /// Windows 版帳號不限 → null
    pub max_accounts: Option<u32>,
    pub notices: Vec<Notice>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LoginPhase {
    Opened,
    Exchanging,
    Ok,
    Fail,
    Cancelled,
    SubMismatch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoginEvent {
    pub login_id: String,
    pub phase: LoginPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub path: String,
    pub filename: String,
    pub entries: usize,
}

/// `catalog_changed` 事件的 payload
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogChanged {
    pub campaigns: Vec<Campaign>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_sync_ms: Option<i64>,
    pub syncing: bool,
    pub error: Option<CatalogError>,
}

/// core → UI 的事件
#[derive(Debug, Clone, PartialEq)]
pub enum CoreEvent {
    AccountsChanged(Vec<Account>),
    CatalogChanged(CatalogChanged),
    JobsChanged(Vec<Job>),
    Log(LogEntry),
    LoginEvent(LoginEvent),
    Notice(Notice),
}

impl CoreEvent {
    /// IPC 事件名稱
    pub fn name(&self) -> &'static str {
        match self {
            CoreEvent::AccountsChanged(_) => "accounts_changed",
            CoreEvent::CatalogChanged(_) => "catalog_changed",
            CoreEvent::JobsChanged(_) => "jobs_changed",
            CoreEvent::Log(_) => "log",
            CoreEvent::LoginEvent(_) => "login_event",
            CoreEvent::Notice(_) => "notice",
        }
    }
    pub fn payload(&self) -> serde_json::Value {
        match self {
            CoreEvent::AccountsChanged(v) => serde_json::to_value(v),
            CoreEvent::CatalogChanged(v) => serde_json::to_value(v),
            CoreEvent::JobsChanged(v) => serde_json::to_value(v),
            CoreEvent::Log(v) => serde_json::to_value(v),
            CoreEvent::LoginEvent(v) => serde_json::to_value(v),
            CoreEvent::Notice(v) => serde_json::to_value(v),
        }
        .unwrap_or(serde_json::Value::Null)
    }
}

/// 事件接收端（Tauri 殼把它轉成 `app.emit`；測試用收集器）。
pub trait EventSink: Send + Sync {
    fn emit(&self, event: CoreEvent);
}

/// 系統通知（toast）。殼端實作；核心只在 `notificationsEnabled` 時呼叫。
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str);
}
