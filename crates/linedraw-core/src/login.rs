//! 登入流程（規格 §3.1／§3.2、§4 B1／B4 的 `sub` 檢查）。
//! 核心只負責：產生 PKCE 與授權網址、驗證導回網址、換 token、保存授權。
//! 開視窗、導覽攔截由殼端（`LoginLauncher`）負責；殼端攔到導回網址後呼叫 `handle_login_redirect`。

use crate::core::*;
use crate::error::{CoreError, CoreResult};
use crate::logbuf::LogBuilder;
use crate::model::*;
use crate::protocol::{self, Pkce};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::sync::Arc;

impl Inner {
    pub(crate) fn begin_login(self: &Arc<Self>, existing: Option<&str>) -> CoreResult<String> {
        let (account_id, title) = {
            let st = self.state.lock().unwrap();
            if !st.logins.is_empty() {
                return Err(CoreError::new("login_in_progress", "已有登入視窗開啟中，請先完成或關閉它"));
            }
            match existing {
                Some(id) => {
                    let a = st.accounts.iter().find(|a| a.rec.id == id).ok_or_else(|| CoreError::new("account_not_found", "找不到這個帳號"))?;
                    (id.to_string(), format!("重新登入：{}", a.rec.display_name))
                }
                None => (uuid::Uuid::new_v4().to_string(), "新增 LINE 帳號".to_string()),
            }
        };
        let pkce = Pkce::generate();
        let url = protocol::build_auth_url(&self.cfg.urls.authorize, &pkce.state, &pkce.challenge);
        let login_id = uuid::Uuid::new_v4().to_string();
        let profile_dir = self.profile_dir(&account_id);
        std::fs::create_dir_all(&profile_dir).map_err(|e| CoreError::new("profile_dir", format!("無法建立登入資料夾：{e}")))?;
        {
            let mut st = self.state.lock().unwrap();
            st.logins.insert(login_id.clone(), PendingLogin { pkce, account_id: account_id.clone(), existing: existing.is_some(), exchanging: false });
        }
        let req = LoginWindowRequest { login_id: login_id.clone(), url, profile_dir: profile_dir.clone(), profile_id: account_id.clone(), title };
        if let Err(e) = self.launcher.open(req) {
            self.state.lock().unwrap().logins.remove(&login_id);
            if existing.is_none() {
                let _ = std::fs::remove_dir_all(&profile_dir);
            }
            return Err(CoreError::new("login_window_failed", format!("無法開啟登入視窗：{e}")));
        }
        self.events.emit(CoreEvent::LoginEvent(LoginEvent {
            login_id: login_id.clone(),
            phase: LoginPhase::Opened,
            account_id: existing.map(|s| s.to_string()),
            display_name: None,
            message: Some("請在登入視窗內完成 LINE 登入（掃 QR 或輸入帳密），本程式不會讀取你輸入的內容".into()),
        }));
        Ok(login_id)
    }

    fn login_event(&self, login_id: &str, phase: LoginPhase, account_id: Option<String>, display_name: Option<String>, message: Option<String>) {
        self.events.emit(CoreEvent::LoginEvent(LoginEvent { login_id: login_id.to_string(), phase, account_id, display_name, message }));
    }

    /// 殼端攔到導回網址。回傳 `true` 表示這個登入 id 有效（導覽應被阻止）。
    pub(crate) fn handle_login_redirect(self: &Arc<Self>, login_id: &str, url: &str) -> bool {
        let state = {
            let st = self.state.lock().unwrap();
            match st.logins.get(login_id) {
                None => return false,
                Some(p) if p.exchanging => return true, // 同一次登入的重複導覽：吃掉，不重複換 token
                Some(p) => p.pkce.state.clone(),
            }
        };
        match protocol::parse_callback(url, &state) {
            Err(e) => {
                self.abort_login(login_id, LoginPhase::Fail, &e.to_string());
                true
            }
            Ok(code) => {
                {
                    let mut st = self.state.lock().unwrap();
                    if let Some(p) = st.logins.get_mut(login_id) {
                        p.exchanging = true;
                    }
                }
                self.launcher.close(login_id);
                self.login_event(login_id, LoginPhase::Exchanging, None, None, Some("已取得授權，向 LINE 換取登入憑證…".into()));
                let me = self.clone();
                let id = login_id.to_string();
                self.handle.spawn(async move { me.complete_login(id, code).await });
                true
            }
        }
    }

    /// 失敗或取消：移除暫存、關視窗、清掉新帳號的空資料夾、發事件與 log
    pub(crate) fn abort_login(&self, login_id: &str, phase: LoginPhase, msg: &str) {
        let pending = self.state.lock().unwrap().logins.remove(login_id);
        let Some(p) = pending else { return };
        self.launcher.close(login_id);
        if !p.existing {
            let _ = std::fs::remove_dir_all(self.profile_dir(&p.account_id));
        }
        let (event, level_warn) = match phase {
            LoginPhase::Cancelled => ("LOGIN_FAIL", true),
            _ => ("LOGIN_FAIL", false),
        };
        let text = match phase {
            LoginPhase::Cancelled => "登入已取消（視窗被關閉或使用者取消）".to_string(),
            _ => format!("登入失敗：{msg}"),
        };
        self.log(if level_warn { LogBuilder::warn(event, text) } else { LogBuilder::error(event, text) });
        self.login_event(login_id, phase, if p.existing { Some(p.account_id) } else { None }, None, Some(msg.to_string()));
    }

    async fn complete_login(self: Arc<Self>, login_id: String, code: String) {
        let (verifier, account_id, existing) = {
            let st = self.state.lock().unwrap();
            match st.logins.get(&login_id) {
                Some(p) => (p.pkce.verifier.clone(), p.account_id.clone(), p.existing),
                None => return,
            }
        };
        let sent = self.sync.raw_now_ms();
        let grant = protocol::exchange_code(&self.http, &self.cfg.urls.token, &code, &verifier).await;
        let recv = self.sync.raw_now_ms();
        let grant = match grant {
            Ok(g) => g,
            Err(e) => {
                self.abort_login(&login_id, LoginPhase::Fail, &e.message);
                return;
            }
        };
        if let Some(d) = &grant.date_header {
            self.sync.observe(d, sent, recv);
        }
        let now = self.now();
        let exp_ms = grant.claims.exp * 1000;
        if exp_ms <= now {
            self.abort_login(&login_id, LoginPhase::Fail, "取得的授權已經過期，請確認本機系統時間是否正確");
            return;
        }
        let blob = match self.secret.seal(grant.id_token.as_bytes()) {
            Ok(b) => STANDARD.encode(b),
            Err(e) => {
                self.abort_login(&login_id, LoginPhase::Fail, &format!("無法加密保存授權：{e}"));
                return;
            }
        };
        let name = grant.claims.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "LINE 使用者".to_string());
        enum Outcome {
            Mismatch(String),
            Ok { id: String, name: String, merged_into_existing: bool },
        }
        let outcome = {
            let mut st = self.state.lock().unwrap();
            st.logins.remove(&login_id);
            let target_idx = if existing {
                st.accounts.iter().position(|a| a.rec.id == account_id)
            } else {
                st.accounts.iter().position(|a| a.rec.sub == grant.claims.sub)
            };
            match target_idx {
                Some(i) if existing && st.accounts[i].rec.sub != grant.claims.sub => Outcome::Mismatch(st.accounts[i].rec.display_name.clone()),
                Some(i) => {
                    let a = &mut st.accounts[i];
                    a.rec.display_name = name.clone();
                    if grant.claims.picture.is_some() {
                        a.rec.picture_url = grant.claims.picture.clone();
                    }
                    a.rec.expires_at_ms = Some(exp_ms);
                    a.rec.token_blob = Some(blob);
                    a.id_token = Some(grant.id_token.clone());
                    a.forced_login = false;
                    a.warned_exp = None;
                    a.expired_notified_exp = None;
                    let id = a.rec.id.clone();
                    self.save_accounts(&st);
                    Outcome::Ok { id, name: name.clone(), merged_into_existing: !existing }
                }
                None => {
                    st.accounts.push(AccountState {
                        rec: AccountRecord {
                            id: account_id.clone(),
                            sub: grant.claims.sub.clone(),
                            display_name: name.clone(),
                            picture_url: grant.claims.picture.clone(),
                            expires_at_ms: Some(exp_ms),
                            token_blob: Some(blob),
                            created_ms: now,
                        },
                        id_token: Some(grant.id_token.clone()),
                        forced_login: false,
                        last_status: AccountStatus::Active,
                        warned_exp: None,
                        expired_notified_exp: None,
                    });
                    self.save_accounts(&st);
                    Outcome::Ok { id: account_id.clone(), name: name.clone(), merged_into_existing: false }
                }
            }
        };
        match outcome {
            Outcome::Mismatch(orig) => {
                // 登入了另一個 LINE 帳號：拒絕，原帳號狀態不變（規格 §4 B4）
                self.launcher.close(&login_id);
                self.log(LogBuilder::error("LOGIN_FAIL", format!("重新登入的 LINE 帳號與原帳號不同，已拒絕（原帳號：{orig}，這次登入：{name}）")).account(orig.clone()));
                self.login_event(
                    &login_id,
                    LoginPhase::SubMismatch,
                    Some(account_id),
                    Some(name),
                    Some(format!("登入的是另一個 LINE 帳號，請用「{orig}」的 LINE 帳號登入")),
                );
            }
            Outcome::Ok { id, name, merged_into_existing } => {
                if merged_into_existing && !existing {
                    // 這個 LINE 帳號本來就在清單裡：只更新授權，丟掉剛建立的空資料夾
                    if id != account_id {
                        let _ = std::fs::remove_dir_all(self.profile_dir(&account_id));
                    }
                }
                let remain = exp_ms - self.now();
                self.log(LogBuilder::info("LOGIN_OK", format!("登入成功，授權有效至 {}（剩 {}）", fmt_hms(exp_ms), fmt_remaining(remain))).account(name.clone()));
                self.tick();
                self.emit_accounts();
                self.login_event(&login_id, LoginPhase::Ok, Some(id.clone()), Some(name), if merged_into_existing { Some("這個 LINE 帳號已在清單中，已更新其授權".into()) } else { None });
                self.bump_accounts();
            }
        }
    }

    pub(crate) fn remove_account(&self, id: &str) -> CoreResult<()> {
        // 取消該帳號的所有任務
        let jobs_to_cancel: Vec<String> = {
            let st = self.state.lock().unwrap();
            if !st.accounts.iter().any(|a| a.rec.id == id) {
                return Err(CoreError::new("account_not_found", "找不到這個帳號"));
            }
            st.jobs.iter().filter(|j| j.rec.job.account_id == id && !j.rec.job.state.is_terminal()).map(|j| j.rec.job.id.clone()).collect()
        };
        let name = self.account_name(id);
        for j in jobs_to_cancel {
            let _ = self.cancel_job(&j, "帳號已移除");
        }
        let pending: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.logins.iter().filter(|(_, p)| p.account_id == id).map(|(k, _)| k.clone()).collect()
        };
        for l in pending {
            self.abort_login(&l, LoginPhase::Cancelled, "帳號已移除");
        }
        {
            let mut st = self.state.lock().unwrap();
            st.accounts.retain(|a| a.rec.id != id);
            st.records.retain(|r| r.account_id != id);
            st.notices.retain(|n| n.account_id.as_deref() != Some(id));
            self.save_accounts(&st);
            self.save_records(&st);
        }
        // 清掉這個帳號的 WebView 資料區（cookie／storage）。視窗若還占著檔案，刪除可能失敗，僅記錄。
        if let Err(e) = std::fs::remove_dir_all(self.profile_dir(id)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                self.log(LogBuilder::warn("ACCOUNT", format!("帳號登入資料夾未能完全刪除：{e}")));
            }
        }
        self.log(LogBuilder::info("ACCOUNT", "帳號已移除（含登入資料與授權）").account(name));
        self.emit_accounts();
        self.emit_catalog();
        self.bump_accounts();
        Ok(())
    }
}

impl Core {
    pub async fn add_account_start(&self) -> CoreResult<String> {
        self.inner.begin_login(None)
    }
    pub async fn relogin(&self, account_id: &str) -> CoreResult<String> {
        self.inner.begin_login(Some(account_id))
    }
    pub fn cancel_login(&self, login_id: &str) -> CoreResult<()> {
        if !self.inner.state.lock().unwrap().logins.contains_key(login_id) {
            return Err(CoreError::new("login_not_found", "沒有這個登入流程"));
        }
        self.inner.abort_login(login_id, LoginPhase::Cancelled, "已取消");
        Ok(())
    }
    /// 使用者直接關掉登入視窗（殼端呼叫）。換 token 進行中則忽略。
    pub fn login_window_closed(&self, login_id: &str) {
        let exchanging = self.inner.state.lock().unwrap().logins.get(login_id).map(|p| p.exchanging).unwrap_or(true);
        if !exchanging {
            self.inner.abort_login(login_id, LoginPhase::Cancelled, "登入視窗已關閉");
        }
    }
    /// 殼端導覽攔截到「導回 redirect_uri」時呼叫。回傳 true＝已處理（要阻止該導覽）。
    pub fn handle_login_redirect(&self, login_id: &str, url: &str) -> bool {
        self.inner.handle_login_redirect(login_id, url)
    }
    pub fn remove_account(&self, account_id: &str) -> CoreResult<()> {
        self.inner.remove_account(account_id)
    }
}
