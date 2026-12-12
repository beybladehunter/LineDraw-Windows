# 核心（linedraw-core）與桌面殼（src-tauri）說明

本文件說明 Windows 版的非前端部分。前端見 `docs/UI.md`。規格以主控端的 SPEC.md 為準；與規格不同之處列在最後一節。

## 1. 結構

```
crates/
  linedraw-platform/   平台層：SecretBox（DPAPI）、SleepGuard（SetThreadExecutionState）；非 Windows 有可測試的替代
  linedraw-core/       純 Rust 核心：協定、授權狀態機、重試引擎、排程、log、清單來源、持久化
    src/testing/       假 LINE（token 端點＋優惠券 API，可程式化 503／401／逾時）、本機 TCP 假伺服器、事件收集器
    tests/             整合測試（見 §7）
    examples/mock_demo.rs  命令列示範，把 log 印在終端機
src-tauri/             Tauri 2 薄殼：視窗、登入 WebView、系統匣、toast、IPC 指令、事件轉送、模擬模式
ui/                    前端（UI 代理負責）
```

`linedraw-core` 不依賴任何 UI／視窗；所有對外連線（LINE 登入、token 端點、優惠券 API、Funbox、陀螺獵人）的網址都由 `Urls` 注入，
時鐘由 `Clock` 注入，HTTP 由 `HttpClient` 注入，事件／通知／登入視窗／睡眠阻止／加密由 trait 注入。所以整個流程可以用假時鐘＋假 HTTP 在 macOS 上測。

## 2. 協定（規格 §3）

| 檔案 | 內容 |
|---|---|
| `protocol.rs` | 常數、PKCE（verifier＝48 隨機位元組 base64url、challenge＝SHA-256、state＝16 位元組）、授權網址（欄位順序與 `scope=openid%20profile` 一字不改，沒有 nonce）、導回網址攔截判斷與 `state` 驗證、token 交換表單（含故意不對稱的 `appId`）、JWT payload 解析（`exp`／`iat`／`sub`／`name`／`picture`；**不驗簽**，只當 Bearer 交給 LINE） |
| `coupon.rs` | `GET /api/v2/coupon/{key}`、`POST …/draw?shouldEnsureFriend=true&insightParam=`（空 body、`Content-Length: 0`）；失敗分類 `Unauthorized`／`Transient`／`Fatal` |
| `keys.rs` | 活動編號解析：裸 key、`liff.line.me/…/c/{key}`、`lin.ee` 短網址（GET 跟隨轉址最多 8 次、20 秒、UA `Mozilla/5.0`；每一跳先看目前網址是否已含 key；非 https 只允許 loopback；轉到非 LINE 網域中止） |

只保存 `id_token`（加密）與到期時間。`access_token`／`refresh_token` 收到就丟；授權碼與 `code_verifier` 用完即丟；
`Debug` 輸出對 `Pkce`／`TokenGrant`／`IdTokenClaims` 都做了遮蔽。

可重試：HTTP 503、502、504、連線逾時、網路錯誤。不可重試：401（走授權流程）、400／403／404／**429**／500 等（終止並顯示原始狀態碼與回應前 200 字）。

## 3. 授權狀態機與排程（規格 §4–§6）

帳號狀態 `needs_login`／`active`／`expiring` 由「到期時間（`exp*1000`）− 校正後現在時間」與 `expiryWarnMin` 推導；
計時器（每秒）偵測狀態轉換並發出 `TOKEN_EXPIRING`／`TOKEN_EXPIRED` log、橫幅（`notice`）與 toast，同一個 token 每個提醒只發一次。
收到 401 時把到期時間改成「現在」並寫入磁碟，所以重啟後也不會把失效 token 當成有效。

任務（帳號 × 活動）是一個 tokio 任務，狀態流程：

```
waiting ─(授權撐不到 T+60s)→ waiting_login ─(重新登入)→ waiting
   │  T−reloginLeadMin：授權不足就發橫幅＋toast「請重新登入」
   ▼  T−90s
preflight ── 無有效授權 → skipped_needs_login（橫幅＋toast，不得靜默丟棄）
   │         GET 活動狀態（校正時鐘、暖連線）；已有結果 → done（ALREADY:…，不送 POST，B8）
   ▼  T + 0.5 秒（以校正後時間；安全偏移，最後 25ms 忙等）
drawing ⇄ retry_wait ──→ done｜gave_up｜cancelled
   │   401 或授權到期 → paused_login（保留已用次數）──重新登入（sub 必須相同）→ 自動接續
```

| 規格 | 實作與對應測試（`tests/flows.rs`，除非另註） |
|---|---|
| B1 登入成功保存 token 與到期、到期前提醒 | `b1_login_saves_account_with_encrypted_token_and_expiry`、`b1_b2_expiring_and_expired_reminders_fire_once_each`、`warn_threshold_is_configurable` |
| B2 剩餘倒數與三色 | 核心提供 `expiresAtMs`／`remainingSec`／`status`；畫面倒數由 UI 依 `clockOffsetMs` 重算（見 `docs/UI.md`） |
| B3 排程晚於授權到期 | `b3_schedule_after_token_expiry_marks_waiting_login_and_relogin_time`、`b3_message_says_relogin_now_when_the_earliest_time_already_passed`、`b3_relogin_before_fire_time_returns_to_waiting_and_fires_exactly_at_t`、`b3_valid_token_schedule_is_waiting_without_any_banner`、`preflight_401_for_scheduled_job_skips_and_notifies` |
| B4 重試期間授權 | `b4_token_expiring_then_expired_during_retry_loop`（只提醒一次、到期即暫停且不再送請求）、`b4_401_midway_pauses_and_same_account_relogin_resumes_automatically`、`b4_relogin_as_a_different_line_account_is_rejected`、`b4_resume_after_campaign_end_gives_up_instead` |
| B5 背景計時（Windows） | toast＋系統匣＋`SetThreadExecutionState`（**待 Windows 實機驗收**，見 §6）；`cancel_job_and_duplicates_and_now_requires_login` 驗證「有進行中任務才要求阻止睡眠」 |
| B6 離線／網路錯誤 | 與 503 同類，進入重試（`retryable_statuses_are_503_502_504_only`、`tests/e2e_tcp.rs`） |
| B7 結果不確定 | `b7_post_processed_but_connection_lost_checks_status_and_never_resends`、`b7_timeout_then_status_not_drawn_then_post_again`、`b7_status_check_failure_does_not_blind_resend`、`e2e_request_timeout_…`、`e2e_connection_dropped_…` |
| B8 已有結果 | `b8_existing_result_is_recorded_without_post`（PENDING 視為未抽）、`confirmed_results_are_never_overwritten_but_errors_are` |
| B9 活動時間 | `b9_campaign_time_rules`（結束後拒絕、開始前不抽、立即抽可覆寫開始時間） |
| 重試次數／秒數／關閉 | `retry_503_three_times_then_200_wins`、`retry_exhausted_after_30_attempts_gives_up_and_notifies`、`interval_and_max_attempts_settings_take_effect`、`retry_disabled_records_failure_without_retrying`、`settings_defaults_and_validation` |
| 排程持久化與恢復 | `schedule_survives_restart_and_fires_on_time`、`restart_after_fire_time_resumes_only_while_campaign_still_open`、`restart_after_campaign_ended_does_not_fire`、`restart_in_the_middle_of_retries_…`、`paused_job_survives_restart_and_resumes_after_login` |
| 並行上限 5／同帳號依序 | `same_campaign_different_accounts_run_in_parallel_up_to_five`、`same_account_multiple_campaigns_run_sequentially` |

實作上的取捨（規格沒寫死的部分）：

- **「並行上限 5」只計算「正在飛行中的請求」**，不含重試等待。同一次 `arm_job` 的任務共用一個 5 格的信號量；重試等待中不占格，所以多個帳號同時 503 重試不會互相卡住。
- **預檢授權條件**：預檢時授權必須撐過 `T + 2 秒`，否則略過；B3 排程當下的「授權不足」判斷用規格的 `T + 60 秒` 緩衝。
- **重啟恢復**：開火前就已過預定時間 → 活動結束時間已知且未結束才「補開火」；結束時間不明則延遲不超過 5 分鐘才補。重啟時處於 `drawing`／`retry_wait` 的任務視為「請求可能還在飛」，下一次嘗試前先 GET 狀態。
- **立即抽**要求帳號授權有效，否則直接拒絕（`needs_login`）；排程模式則允許在授權不足時建立（`waiting_login`）。
- **重新登入到「已在清單中」的 LINE 帳號**（新增帳號時登入了同一個 `sub`）視為更新授權，不會產生第二列。

## 4. 時鐘校正

`ClockSync` 以每次 LINE 回應的 `Date` 標頭估算 `clockOffsetMs = 伺服器 − 本機`。`Date` 只有秒精度，所以每個樣本只給出
`[D − 收到時間, D + 1000 − 送出時間)` 這個區間；保留最近 20 個樣本取交集，**區間含 0 時視為偏差 0**（絕大多數電腦有校時，這樣不會把 ±500ms 的量化誤差當成偏差），
否則取區間中點。偏差超過 2 秒：畫面警示（`clockSkewWarning`）、`CLOCK_SKEW` log 與橫幅。

準點開火：`sleep_until` 以不超過 1 秒的區段睡（每段重讀時鐘，系統休眠／時鐘跳動可自我修正），最後 25ms 內以 `yield_now` 忙等。
第一次 POST 固定在預定時間之後 `FIRE_BIAS_MS`（500ms）送出：時鐘校正只有 1 秒精度，寧可晚半秒，也不要比活動開始時間早送（立即抽不受影響）。
**實測（macOS、真實 reqwest 打本機 TCP 假伺服器）：第一次 POST 落在 T+500ms 之後 1~2ms**（`e2e_scheduled_first_post_lands_on_t_plus_fire_bias`，兩個帳號並行）。
抓到的相關問題：jobs／records 每次更新都 fsync 會在開火時刻多花約 20ms，所以 `JsonFile::save` 不 fsync，只有帳號與設定用 `save_durable`。
本機時鐘若真的偏很多，精度受 `Date` 的 ±0.5 秒量化限制（`tests/flows.rs::clock_skew_is_estimated_from_date_header_and_warned_over_2s`）。

## 5. log、持久化、清單來源

- **log**（`logbuf.rs`）：環形緩衝 2000 筆；欄位同規格 §9；所有文字先過 `mask_secrets`（JWT、`Bearer …`、`code=`／`code_verifier=`／`id_token=`…、JSON 欄位 → 前 6 碼＋`…`）；
  檔案輸出 `<資料夾>\logs\yyyy-MM-dd.log`（Windows：`%APPDATA%\LineDraw\logs`，依本機日期分檔，保留 30 天）；匯出再遮罩一次，回傳檔案路徑。
  除了規格的事件，另有 `CATALOG`（清單同步）、`ACCOUNT`（移除帳號）、`CANCEL`（取消任務）。
- **持久化**：每種資料一個 JSON 檔、原子寫入（暫存檔＋rename），檔案損毀時改名備份並以空資料啟動。**選 JSON 而不是 SQLite**：資料量很小、不需要查詢、免 C 編譯依賴與 Windows 檔案鎖問題。
  `accounts.json`（含加密 token）、`settings.json`、`jobs.json`、`records.json`、`custom-campaigns.json`、`link-cache.json`、`catalog-<來源>.json`、`flags.json`（旗標）、`profiles/<帳號 id>/`（WebView 資料區）。
- **加密**：Windows 用 DPAPI（`CryptProtectData`，綁目前使用者）；其他平台是開發用 AES-GCM＋同資料夾金鑰檔（**不等同 DPAPI 的保護強度**，只供 macOS 預覽與測試）。
- **清單來源**（`catalog.rs`、`catalog_ops.rs`）：Funbox HTML 與陀螺獵人 JSON，移植自 Android 的 `DrawParser`／`DrawSchedule`／`BeybladeHunterParser`（時間一律台北時區 UTC+8）。
  `Campaign.key` 是 LINE 活動編號；Funbox 的 `lin.ee` 短網址同步後在背景解析（並行 6、快取 6 小時、失敗 5 分鐘內不重試），解析完成前用 `link:<雜湊>` 暫時識別（`arm_job` 時會立刻解析）。
  來源失敗時保留上次的清單並在 `app_state().catalog.error` 與 log 報錯。兩個來源的紀錄互相隔離；手動貼上的活動屬於 `custom` 來源，在兩個來源都看得到。

### 預設的 10 個測試抽選活動

`testcampaigns.rs` 內建 10 筆（短網址＋活動編號，使用者提供，編號已用真實轉址確認；`tests/protocol_keys_catalog.rs::real_lin_ee_resolves_all_ten_builtin_test_campaigns` 對 `lin.ee` 做真實驗證，10/10 一致）。
`Core::new` 載入自訂活動時：若資料夾的旗標 `flags.json`（`test_campaigns_seeded`）還沒記錄，就把這 10 筆補進自訂活動並寫下旗標；因此「第一次啟動」與「從沒有這項功能的舊版升級（資料夾已存在）」都會加入一次。

- 以**自訂活動**呈現：標題「測試抽選 NN」、`store`＝「測試活動」、`note`＝原始短網址（`Campaign` 新增選填欄位 `note`）、沒有起訖時間。啟動時**不連網、不建立任務**，不會自動抽。
- 同編號已存在（使用者自己貼過）就跳過：不重複、不覆蓋標題；舊版的自訂活動檔缺少新欄位也能讀（`serde(default)`）。
- 使用者用新增的 IPC 指令 `remove_custom_campaign(key)` 移除後，旗標已經記著，重啟也不會加回來；已建立的任務與抽選紀錄不受影響。之後自己貼上同一個編號，就是一般的自訂活動。
- 切換來源、重新同步（含失敗）不碰自訂活動；來源回傳了同編號的活動時只顯示一筆（自訂的優先）。
- 查到真實標題時（預檢的 `GET`）：預設名稱的自訂活動直接換成真實標題；測試活動改成「測試抽選 NN・真實標題」，且只改一次。
- 測試：`tests/test_campaigns.rs`（第一次加入 10 筆且啟動不連網、重啟不重複、移除後不再加回、從 1.0.0 資料夾升級不覆蓋標題、貼上同編號不重複、同步與切換來源後仍在、單獨與批次抽選與標題回填）；`CoreConfig.seed_test_campaigns` 預設開，其他測試的 harness 預設關閉以免互相干擾。

## 6. 桌面殼（src-tauri）與 Windows 專屬

IPC 指令（全部是 `Core` 方法的薄包裝，錯誤序列化為 `{error:{code,message}}`；共 15 個）：`app_state`、`add_account_start`、`relogin`、`cancel_login`、`remove_account`、`set_source`、`refresh_catalog`、`add_custom_campaign`、`remove_custom_campaign`、`arm_job`、`cancel_job`、`get_settings`、`set_settings`、`get_logs`、`export_logs`。
事件：`accounts_changed`、`catalog_changed`、`jobs_changed`、`log`、`login_event`、`notice`。回傳形狀見 `docs/UI.md` §7 與 `crates/linedraw-core/src/model.rs`。

登入視窗（`launcher.rs`）：獨立 WebView 視窗載入授權網址；`on_navigation` 看到導向 `https://coupon.line-apps.com/liff/` 就阻止載入並把網址交給核心（驗證 `state`、換 token）；
其他導覽只允許 `https`。登入視窗沒有任何 IPC 權限（capability 只給 `main`）。本程式不讀取、不記錄、不自動點擊使用者在 LINE 網頁上輸入的內容。

| Windows 專屬 | 實作 | 在這台 macOS 上的狀態 |
|---|---|---|
| 加密保存 | DPAPI `CryptProtectData`／`CryptUnprotectData`（`linedraw-platform/src/windows_impl.rs`） | 2026-12-12 起，核心測試在 GitHub Actions 的真實 Windows 上通過，測試用的加密保存走真實 DPAPI（89 項全過）；**尚未在使用者的 Windows 實機驗證** |
| 阻止睡眠 | `SetThreadExecutionState(ES_CONTINUOUS \| ES_SYSTEM_REQUIRED)`，由專用執行緒設定與放開（該旗標是每執行緒的） | 只通過編譯（CI），**未實際執行** |
| 每帳號獨立 WebView2 資料夾 | `WebviewWindowBuilder::data_directory(profiles/<帳號 id>)` | **未驗證**。macOS 預覽改用 `profile_identifier`（已實際登入兩個假帳號驗證導覽攔截，但那是 WKWebView，不是 WebView2） |
| WebView2 導覽攔截 | `on_navigation`（WebView2 `NavigationStarting`；伺服器轉址也會觸發） | **未驗證**（macOS 的 WKWebView 已驗證） |
| toast | `tauri-plugin-notification`（Windows 開發版未安裝時會以其他身分顯示） | 只驗證了編譯；macOS 通知中心未實測 |
| 系統匣、關閉視窗縮到系統匣、單一執行個體 | Tauri 內建 tray、`CloseRequested` 攔截、`tauri-plugin-single-instance` | 只驗證了編譯與啟動 |
| 單一執行檔 | `.github/workflows/windows-build.yml`（windows-latest；`tauri build --no-bundle`，不產生安裝檔） | 2026-12-12 在 GitHub Actions 執行成功：約 12 MB 的 `LineDraw.exe`，CRT 靜態連結（`.cargo/config.toml`），`dumpbin` 確認沒有 VC++ 執行階段相依，並在 runner 上真的啟動（模擬模式）、截圖存證；**沒有程式碼簽章** |

`cargo check -p linedraw-app --target x86_64-pc-windows-msvc` 在 macOS 上做不到（`tauri-winres` 需要 Windows 的資源編譯器）；殼本身在 GitHub Actions 的 Windows 上已編譯成功（`tauri build`）。

### 模擬模式與開發驗證

`LINEDRAW_MOCK=1 npx tauri dev`（或安裝後的程式）：在 `127.0.0.1:17731` 起假 LINE（授權頁、token 端點、優惠券 API、Funbox／陀螺獵人清單、6 個示範活動），整個 App 不需要真實 LINE 就能操作；
視窗標題會標明「模擬模式」。控制端點：`/__ctl/script`（腳本化回應：`503,503,won,hang,drop,tdwon,d500:503`…）、`/__ctl/revoke?user=`、`/__ctl/skew?ms=`、`/__ctl/reset`、`/__ctl/state`。
可選環境變數：`LINEDRAW_DATA_DIR`、`LINEDRAW_MOCK_KEEP=1`（不清資料夾）、`LINEDRAW_MOCK_PORT`、`LINEDRAW_RETRY_INTERVAL_MS`（開發用，覆寫重試間隔）。

`LINEDRAW_DEVHARNESS_DIR=<資料夾>`（只有 debug 建置有效，macOS 擷圖）：在沒有螢幕錄製權限時仍能擷取真實 Tauri 視窗——
`shot-<名稱>.req` → WKWebView `takeSnapshot` 存圖；`eval-<名稱>.js` → 在主視窗執行 JS（`window.__TAURI_INTERNALS__.invoke` 可呼叫任何 IPC 指令，用 `dev_report` 把結果寫回）；
`shotlogin-`／`evallogin-` 針對登入視窗（可在假授權頁「點選帳號」，走真實的 WebView 導覽攔截）。`docs/validation/tauri-dev-*.png` 就是這樣產生的。

## 7. 測試與驗證證據

```
cargo test -p linedraw-core -p linedraw-platform     # 90 項：核心單元 23、tests/flows 45、tests/e2e_tcp 8、tests/protocol_keys_catalog 13、platform 1
cargo run -p linedraw-core --example mock_demo       # 命令列示範（輸出存於 docs/validation/core-mock-demo-output.txt）
LINEDRAW_OFFLINE=1 cargo test …                      # 略過需要網路的 3 項（略過不算通過證據）
```

- `tests/flows.rs`：假時鐘（tokio 暫停時間）＋記憶體內假 LINE。涵蓋 B1–B9、重試狀態機（503×N 後 200／503 用盡／401 中途／逾時後先查狀態發現已抽過／重試關閉／次數與秒數設定生效）、排程（預檢時間、開火時間、重啟恢復）、並行與依序、時鐘校正、帳號不限、來源隔離、log 遮罩（token／授權碼／verifier 不出現在 log、事件、匯出、磁碟任何檔案）。
- `tests/e2e_tcp.rs`：真實 reqwest ↔ 本機 TCP 假伺服器（真的 socket、HTTP 編碼、逾時、斷線、`Content-Length: 0`、`Date` 標頭、授權頁 HTML 與 302）。**這組測試抓到一個會讓正式版完全無法抽選的 bug**：reqwest 對空 body 的 POST 不會送 `Content-Length: 0`（Akamai 會回 411），已改為明確指定。
- `tests/protocol_keys_catalog.rs`：PKCE（含 RFC 7636 向量）、授權網址逐字比對、token 表單欄位、JWT（含 `exp`）、key 解析（含規格 §11 **4 筆真實 `lin.ee` 轉址查詢，4/4 對應正確的 key**）、**真實 Funbox 抓取並解析（筆數 > 0）**、**真實陀螺獵人 API 結構驗證**（2026-12-12：`stores` 77 筆、`draws` 空陣列）、非空 fixture 解析。
- `tauri dev` 整合驗證（macOS，真實 Tauri 視窗＋真實 WKWebView 登入視窗＋本機假 LINE）：`docs/validation/tauri-dev-01…09-*.png`，涵蓋清單同步、兩個帳號登入（走導覽攔截）、503 重試倒數、授權即將到期橫幅、重試期間授權到期→暫停、授權不足的排程（等待登入）、重新登入後自動接續、最後 WON、`export_logs`。
  該次執行的 log 與磁碟檔案中沒有任何 JWT。

## 8. 與規格不同之處、實測發現、待決事項

1. **Funbox 原站已改版（2026-12-12 實測）**：頁面現在含「待補網址」的列（`draw-item-pending`、`data-draw-pending="true"`，沒有 `data-draw-href`）。
   Android 版沿用的嚴格解析（`require(row.hasAttr("data-draw-href"))`）會因此**整份清單被拒絕**。本版略過這些列（空網址的列也略過）。**Android／iOS 的移植版若逐字沿用 `DrawParser` 會遇到同樣問題**，請主控端確認。
2. 規格 §5「可重試」沒有列 HTTP 429；本版把 429 視為不可重試（終止並顯示原始回應）。若實測發現限流會回 429，建議加入重試（改一行）。
3. `Job` 多了選填欄位 `message`、`reloginAfterMs`、`mode`；`Campaign` 多了 `statusByAccount`；log 事件多了 `CATALOG`／`ACCOUNT`／`CANCEL`；`AppState` 多了 `clockSkewWarning`。UI 已知並處理（`docs/UI.md` §7）。
4. `Campaign.myStatus` 的 `pending` 代表「預檢確認尚未抽」；多帳號時 `myStatus` 取最好的結果（won > review > lost > pending）。
5. 規格 §10.3 的 `ui/` 在 UI 代理的驗證裡 `log` 面板以 `requestAnimationFrame` 合併更新；**在視窗被遮住（WKWebView 視為不可見）時 rAF 會暫停，log 面板就不更新**（`tauri dev` 驗證時遇到，驗證時以 `setTimeout` 取代 rAF 繞過）。建議 UI 加 `setTimeout` 後備。
6. UI 的設定列不會在核心端設定被其他來源改變時重讀（沒有 `settings_changed` 事件）；正常使用不受影響。
7. 系統匣選單的「結束」會直接結束，排程中的任務不會開火（任務保留，下次啟動依重啟恢復規則處理）。
8. 授權未定：依規格不放 `LICENSE`；程式碼與測試不含任何機密（測試用 JWT 全是假的，4 筆真實 `lin.ee` 測試碼只出現在測試與驗收清單）。
