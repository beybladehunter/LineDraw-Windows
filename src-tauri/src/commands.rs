//! IPC 指令（規格 §10.3）。每個指令只是核心 `Core` 方法的薄包裝。
//! 錯誤序列化成 `{ "error": { "code", "message" } }`（Tauri 會讓前端的 invoke reject 這個物件）。

use crate::AppCore;
use linedraw_core::core::ArmRequest;
use linedraw_core::error::CoreError;
use linedraw_core::model::*;
use serde::Serialize;
use tauri::State;

#[derive(Debug, Serialize)]
pub struct IpcError {
    error: ErrBody,
}

#[derive(Debug, Serialize)]
struct ErrBody {
    code: String,
    message: String,
}

impl From<CoreError> for IpcError {
    fn from(e: CoreError) -> Self {
        IpcError { error: ErrBody { code: e.code, message: e.message } }
    }
}

type R<T> = Result<T, IpcError>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginStarted {
    login_id: String,
}

#[tauri::command]
pub async fn app_state(c: State<'_, AppCore>) -> R<AppState> {
    Ok(c.0.app_state())
}

#[tauri::command]
pub async fn add_account_start(c: State<'_, AppCore>) -> R<LoginStarted> {
    Ok(LoginStarted { login_id: c.0.add_account_start().await? })
}

#[tauri::command]
pub async fn relogin(c: State<'_, AppCore>, account_id: String) -> R<LoginStarted> {
    Ok(LoginStarted { login_id: c.0.relogin(&account_id).await? })
}

#[tauri::command]
pub async fn cancel_login(c: State<'_, AppCore>, login_id: String) -> R<()> {
    Ok(c.0.cancel_login(&login_id)?)
}

#[tauri::command]
pub async fn remove_account(c: State<'_, AppCore>, account_id: String) -> R<()> {
    Ok(c.0.remove_account(&account_id)?)
}

#[tauri::command]
pub async fn set_source(c: State<'_, AppCore>, source_id: String) -> R<()> {
    Ok(c.0.set_source(&source_id)?)
}

#[tauri::command]
pub async fn refresh_catalog(c: State<'_, AppCore>) -> R<()> {
    Ok(c.0.refresh_catalog().await?)
}

#[tauri::command]
pub async fn add_custom_campaign(c: State<'_, AppCore>, url_or_key: String) -> R<Campaign> {
    Ok(c.0.add_custom_campaign(&url_or_key).await?)
}

#[tauri::command]
pub async fn remove_custom_campaign(c: State<'_, AppCore>, key: String) -> R<()> {
    Ok(c.0.remove_custom_campaign(&key)?)
}

#[tauri::command]
pub async fn arm_job(c: State<'_, AppCore>, campaign_key: String, account_ids: Vec<String>, mode: JobMode, fire_at_ms: Option<i64>) -> R<Vec<Job>> {
    Ok(c.0.arm_job(ArmRequest { campaign_key, account_ids, mode, fire_at_ms }).await?)
}

#[tauri::command]
pub async fn cancel_job(c: State<'_, AppCore>, job_id: String) -> R<()> {
    Ok(c.0.cancel_job(&job_id)?)
}

#[tauri::command]
pub async fn get_settings(c: State<'_, AppCore>) -> R<Settings> {
    Ok(c.0.get_settings())
}

#[tauri::command]
pub async fn set_settings(c: State<'_, AppCore>, partial: serde_json::Value) -> R<Settings> {
    Ok(c.0.set_settings(partial)?)
}

#[tauri::command]
pub async fn get_logs(c: State<'_, AppCore>, since_seq: Option<u64>, limit: Option<usize>) -> R<Vec<LogEntry>> {
    Ok(c.0.get_logs(since_seq, limit))
}

#[tauri::command]
pub async fn export_logs(c: State<'_, AppCore>) -> R<ExportResult> {
    Ok(c.0.export_logs()?)
}
