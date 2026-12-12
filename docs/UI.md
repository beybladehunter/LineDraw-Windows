# LineDraw Windows — UI 設計與實作說明

範圍：`ui/`（Vite＋TypeScript＋Preact）、`docs/screens/`。核心與 Tauri 殼不在這份文件的範圍內。
規格依據：統一規格 §4、§5、§6、§9、§10.3。

## 1. 技術與檔案

| 項目 | 選擇 |
|---|---|
| 框架 | Preact 10＋`@preact/signals`（打包後約 86 kB，gzip 30 kB）。畫面大致是「狀態 → 列表」，不需要大型框架 |
| 建置 | Vite 7、TypeScript 5（strict）。`npm run dev` 固定 port 1420；`npm run build`（先 `tsc --noEmit`）輸出 `ui/dist` |
| 外部資源 | 無。沒有 CDN、沒有網頁字型、沒有遠端圖片。`pictureUrl` 刻意不載入（見 §7） |
| 字型 | `Segoe UI Variable Text`、`Segoe UI`、`Microsoft JhengHei UI`、`system-ui`；等寬用 `Cascadia Mono`、`Consolas` |

```
ui/src/
  ipc.ts          入口：有 Tauri 用 invoke／listen，沒有就動態載入 mock
  ipc-tauri.ts    Tauri 實作
  types.ts        資料形狀（照規格 §10.3，另補 AppState／LoginEvent／ExportResult）
  mock/           同介面的假核心（engine.ts）與虛構資料（data.ts）
  store.ts        全域狀態（signals）與所有對核心的呼叫
  components/     Toolbar／Banners／Sidebar／SettingsStrip／CampaignTable／JobList／LogPanel／Dialogs …
  styles.css      設計 token 與全部樣式（單檔，約 2000 行）
ui/scripts/
  screenshots.mjs 截圖（docs/screens/）
  flows.mjs       mock 模式流程驗證（58 項）
  contrast.mjs    文字對比度檢查
```

## 2. 設計決策

目標是「認真打磨的桌面工具」，不是「產品首頁」。具體做法：

- **平面、細線、低彩度。** 沒有漸層、玻璃、發光、大圓角卡片。分隔用 1px 發絲線；圓角只有 4px（控制項）與 8px（對話框）。唯一的陰影是浮在內容上的對話框與選單（單層、低透明度、不帶色）。
- **語意色只表示狀態。** 綠＝正常、琥珀＝即將到期或需要使用者動作、紅＝已過期或失敗。主色與這三色刻意拉開色相，使用者看到藍色就知道「可以按」，看到綠／琥珀／紅就知道「狀態」。
- **狀態不只靠顏色。** 帳號狀態同時用形狀（實心圓／三角／斜線空心圓）、文字（授權剩餘 08:12／授權已過期 19:37）與左側色條表示；Log 用等級符號與事件名稱；任務用狀態標籤文字。色盲或高對比環境仍可辨識。
- **文案平實、精確。** 例如「授權剩餘 08:12」、「授權會在抽選開始前過期，請在 20:41 之後重新登入」、「最多嘗試 30 次（含第一次）」，沒有「您的授權即將過期喔」這類語氣，也沒有行銷標語。
- **圖示全部自繪**（`icons.tsx`）：16×16、線性、筆畫 1.5、圓端點，統一用 `currentColor`。沒有 emoji、沒有 Unicode 裝飾字元當圖示（唯一例外是首次使用步驟與登入步驟完成時的「✓」文字，屬一般字元）。
- **動畫只有一種**：同步中的旋轉圖示（`prefers-reduced-motion` 時關閉）。其餘狀態變化直接切換。

### 主色：石油藍（`#1B6A8A`，深色模式 `#2A7DA0`／文字 `#62B6DA`）

選色理由：

1. 這是工具軟體，主色只需要承擔「可互動」與「焦點」兩件事，不需要品牌感。藍系是 Windows 使用者對可互動元件的既有認知（連結、選取、焦點環），學習成本最低。
2. 色相落在青藍（約 200°），不是常見的靛藍／紫藍（約 250–280°），避開「千篇一律的紫藍」。
3. 必須和狀態色分開：綠（正常）、琥珀（警告）、紅（錯誤）在畫面上同時出現，主色若偏綠會與「正常」混淆。
4. 白字在 `#1B6A8A` 上對比 6.04:1，在深色模式的 `#2A7DA0` 上 4.63:1，主要按鈕的文字都達 AA。

### 中性色階

略偏冷、彩度很低（與主色同向），避免純灰在螢幕上的「死板感」，也避免出現色偏。

| 用途 | 淺色 | 深色 |
|---|---|---|
| 視窗底色 `--bg` | `#EEF0F2` | `#14171A` |
| 內容面 `--panel` | `#FFFFFF` | `#1C2024` |
| 次級面（表頭、設定列）`--panel-2` | `#F5F6F7` | `#22272B` |
| 發絲線 `--line` | `#D5D9DD` | `#30363B` |
| 文字 `--text`／`--text-2`／`--text-3` | `#1A1F24`／`#48525C`／`#5B6670` | `#E6E9EB`／`#B2BAC1`／`#8D97A0` |

### 抽選記錄面板：兩種主題都用深色

這是規格要求「明顯」的部分，也是使用者開著盯著看的區域。做成像主控台的深色面板，有三個好處：與上方的明亮工作區形成清楚的視覺分界（不需要額外加框或標題底色）；事件色（綠／琥珀／紅／青）在深底上的對比足夠高，色票只需要驗證一組；等寬字體的毫秒時間欄對齊在深底上最容易掃讀。面板頂端另有 2px 主色線作為「這裡在更新」的視覺錨點。

### 對比度

用 `scripts/contrast.mjs` 對 7 種情境（淺／深、1000×680／1440×900、含對話框）共 2402 段可見文字計算 WCAG 對比度：不合格 0 段（一般文字 ≥ 4.5:1，大字 ≥ 3:1）。檢查工具本身用「注入低對比樣式」驗證過會抓到問題（186 筆）。主要色票數值：

| 組合 | 淺色 | 深色 |
|---|---|---|
| 文字／內容面 | 16.6 | 13.4 |
| 次要文字 `--text-2` | 8.0 | 8.3 |
| 輔助文字 `--text-3` | 5.9（在 `--bg` 上 5.1） | 5.5 |
| 綠／琥珀／紅（在各自的淡底上） | 4.9／5.9／5.8 | 5.9／7.0／6.4 |
| 記錄面板：一般文字／虛弱文字 | 13.5／6.1 | 同左 |
| 記錄面板：綠／琥珀／紅／青 | 10.0／10.5／8.5／9.4 | 同左 |

## 3. 版面

最小視窗 1000×680（Tauri 另設 `minWidth/minHeight`，CSS 也設了 `min-width: 1000px; min-height: 680px`）。

```
┌ 工具列：LineDraw ｜ 清單來源〔Funbox｜陀螺獵人〕 同步 上次同步 …        模擬資料 時鐘偏差 設定 ┐
├ 橫幅（授權已過期／即將到期／需要重新登入／同步時鐘警告）                              [重新登入] ┤
├ 帳號 ───────┬ 抽選設定  ☑自動重試  間隔[3]秒  最多嘗試[30]次（含第一次）      更多設定… ┤
│ 阿花 ● 授權剩餘 │ 活動清單 23 │ 排程任務 7 ●   搜尋  範圍▾        貼上連結  排程抽選… │
│ 小明 ▲ 07:48   │ 表格 / 排程任務                                                        │
│ 志豪 ⊘ 已過期  │                                                                        │
├ ═══════════════ 可拖曳／方向鍵調整高度 ═══════════════════════════════════════════════┤
│ 抽選記錄  22 筆 中籤 1 未中 1 503×4   〔全部｜抽選｜授權｜排程〕 等級▾ 帳號▾ 搜尋 暫停捲動 匯出 │
│ 時間          事件         帳號   活動     狀態碼 次數 耗時  訊息                      │
└────────────────────────────────────────────────────────────────────────────────────┘
```

- **寬度 ≥ 1260px**：活動清單與排程任務並排（右欄 372px）。**較窄**：用分頁切換，分頁標籤上有紅點（有任務需要重新登入）或藍點（有任務進行中），避免切走後漏看。
- **自動重試設定放在主畫面的「抽選設定」列**，勾選框、間隔秒數、最多嘗試次數（預設 30，文字寫「次（含第一次）」）一眼可見；同一組欄位也出現在「設定」對話框，與授權提醒門檻、重新登入提醒、系統通知放在一起，規格 §5 的六項設定都看得到、可改。
- **數字欄位**：Enter 或失焦才套用，超出範圍（間隔 1–120、次數 1–999、提醒門檻 1–50、登入提醒 1–55）退回原值並短暫標紅；↑↓ 可微調。關閉自動重試後數字欄位停用，並提示「重試已關閉：遇到 503 只記錄失敗」。
- **記錄面板高度**：預設 232px（視窗高度 ≥ 800 時 300px），拖曳分隔條或在分隔條上按 ↑↓ 調整，雙擊切換大小；高度存在 localStorage。

## 4. 各畫面

截圖都在 `docs/screens/`，檔名格式 `編號-名稱-寬x高-主題.png`，由 `npm run screenshots` 產生（mock 資料，不含任何 token）。

| 畫面 | 說明 | 檔案 |
|---|---|---|
| 主畫面 | 4 個帳號（正常／即將到期／已過期）、進行中的 503 重試、待開火的排程 | `01-main-1000x680-light.png`、`…-dark.png`、`01-main-1440x900-light/dark.png` |
| 排程任務分頁 | 窄視窗用分頁；等待登入的任務附一鍵重新登入 | `02-jobs-tab-1000x680-light/dark.png` |
| 首次使用 | 沒有帳號、沒有清單：三步驟說明＋「同步清單」「貼上連結新增」 | `03-first-run-1000x680-light.png`、`03-first-run-1440x900-dark.png` |
| 來源沒有活動 | 陀螺獵人 `draws` 為空陣列是正常的，畫面明講 | `04-source-hunter-empty-1000x680-light.png` |
| 同步失敗 | 工具列紅字＋清單上方錯誤列＋重試；保留上次清單 | `05-sync-error-1000x680-dark.png`、`05-sync-error-1440x900-light.png` |
| 503 重試中 | 「已嘗試 3/30 · 3 秒後重試」倒數、Log 持續出現 ATTEMPT 503／RETRY_WAIT | `06-retrying-503-1440x900-light.png`、`06-retrying-503-1000x680-dark.png` |
| 授權即將到期 | 重試期間授權剩 06:30，橫幅提示，帳號列轉琥珀 | `07-token-expiring-1000x680-light.png`、`07-token-expiring-1440x900-dark.png` |
| 授權已過期、任務暫停 | 任務停在 9/30 次，狀態「暫停・需登入」，橫幅與任務列各有一鍵重新登入 | `08-token-expired-paused-1000x680-light.png`、`08-…-1440x900-dark.png` |
| 排程抽選（活動開始時） | 帳號列出授權狀態；授權撐不到開火的帳號標示「請在 20:41 之後重新登入」，仍可建立排程 | `09-dialog-arm-at-start-1000x680-light/dark.png` |
| 排程抽選（立即） | 已過期帳號不可勾選 | `10-dialog-arm-now-1000x680-light.png` |
| 貼上連結（錯誤） | 無法辨識時說明接受的三種格式 | `11-dialog-add-campaign-error-1000x680-light.png` |
| 設定 | 自動重試、授權提醒、通知 | `12-dialog-settings-1000x680-light/dark.png` |
| 登入進行中 | 三步驟；說明帳密只輸入在 LINE 網頁 | `13-dialog-login-1000x680-light.png` |
| 登入了別的帳號 | sub 不符：拒絕並說明 | `14-dialog-login-mismatch-1000x680-dark.png` |
| 移除帳號 | 說明會清掉哪些本機資料 | `15-dialog-remove-account-1000x680-light.png` |
| 時鐘偏差 | 超過 2 秒：工具列琥珀標示＋橫幅 | `16-clock-skew-1000x680-light.png` |
| Log 篩選與暫停 | 類別「抽選」、暫停捲動、右下角「4 筆新記錄」 | `17-log-filter-paused-1440x900-dark.png` |
| 重新登入後接續 | 登入後 Log 出現 LOGIN_OK → RESUMED → 繼續 ATTEMPT，次數沿用 | `18-relogin-resumed-1440x900-light.png` |
| 放大的記錄面板 | 拖高到 520px | `19-log-tall-1440x900-light.png` |

### 帳號列（B2）

每列：頭像（姓名首字，底色由名字雜湊出的低彩度色）、名稱、**授權剩餘 mm:ss**（滿 1 小時才會顯示 h:mm:ss）、「重新登入」按鈕（永遠可見：已過期時為主要按鈕）、「⋯」選單（移除帳號）。左側 4px 色條與底部 2px 進度條（剩餘/3600 秒）表示狀態。剩餘時間以 `exp − (現在 + clockOffsetMs)` 在畫面端每秒重算，不依賴核心推送；狀態（正常／即將到期／已過期）也由畫面端依 `expiryWarnMin` 即時判斷，所以核心沒有送 `accounts_changed` 時畫面仍然正確。

### 橫幅與一鍵重新登入

- 已過期（紅）：「「志豪」授權已過期（19:37）。2 項排程在等重新登入，登入後會自動接續。」
- 即將到期（琥珀）：「「小明」授權剩餘 07:47。到期後該帳號的抽選會暫停，重新登入後自動接續。」
- 核心送來的 `notice`：`relogin_needed`、`gave_up`、`clock_skew` 另外顯示（可關閉）；`token_expiring`／`token_expired` 已由上面兩種即時橫幅涵蓋，不重複顯示。
- 橫幅最多同時展開 3 則，其餘收合成「另有 N 則提醒，展開」。每則有「重新登入」按鈕，按下去直接呼叫 `relogin(accountId)`，開啟登入對話框。

### 排程抽選對話框（§6）

- 模式：**活動開始時**（`at_start`，活動沒有開始時間或已開始就停用）、**指定時間**（`at_time`，`datetime-local` 含秒；必須晚於現在、早於活動結束）、**立即抽選**（`now`）。活動已結束時全部停用並說明（B9）。
- 預設：尚未開始 → `at_start`；進行中／無時間 → `now`。
- 帳號清單：預設勾選授權未過期的帳號。排程模式下，授權涵蓋不到「開火時間＋60 秒」的帳號，畫面立即標示「授權會在抽選開始前過期，請在 HH:mm 之後重新登入」（HH:mm＝開火時間＋60 秒−1 小時；該時間已過就寫「請現在重新登入」），並提醒「登入前任務會等待；開火前 N 分鐘提醒；開火前 90 秒仍沒有授權就略過並通知」（B3）。立即模式下已過期帳號不可勾選。
- 底部摘要寫明實際行為：第一次請求送出的時間、預檢時間、重試設定（取自目前設定）、授權到期會暫停並自動接續。
- 建立後自動切到「排程任務」分頁。

### 抽選記錄（§9）

- 欄位：時間（`HH:mm:ss.SSS`）、等級符號（● 小點＝INFO、▲＝WARN、✕＝ERROR）、事件、帳號、活動、HTTP 狀態碼、`次數 n/N`、耗時、訊息。
- 事件色：`FIRE` 青（整列淡底加左色條）、`RESULT_WON` 綠（整列淡綠底、粗體）、`RESULT_LOST` 灰、`RESULT_REVIEW`／`RESULT_ALREADY` 藍、`RETRY_WAIT`／`TOKEN_EXPIRING`／`PAUSED_LOGIN`／`SKIPPED`／`CLOCK_SKEW` 琥珀、`GAVE_UP`／`TOKEN_EXPIRED`／`LOGIN_FAIL`／ERROR 等級 紅（淡紅底）。503 的狀態碼以琥珀粗體標示。
- 篩選：類別（抽選／授權／排程）、等級（全部／警告以上／只看錯誤）、帳號、文字搜尋；標題列顯示「顯示 N / 共 M 筆」與累計的中籤／未中／503／錯誤次數。
- **暫停捲動**：按鈕或往上捲動即暫停，暫停時顯示「繼續（新增 N 筆）」與右下角「N 筆新記錄」；捲到底自動恢復。
- 匯出：呼叫 `export_logs()`；核心回傳路徑就顯示路徑，回傳文字就由畫面下載（核心端須先遮罩，UI 不處理 token）。雙擊一行可複製。
- 保留最近 2000 筆（與核心一致）。用固定行高的虛擬捲動，2000 筆不會卡。

### 登入對話框（§3.1、§4 B4）

`add_account_start()`／`relogin()` 之後依 `login_event` 顯示三步驟：開啟登入視窗 → 在登入視窗完成登入 → 取得授權。`sub_mismatch` 顯示「登入的是另一個 LINE 帳號…」；`fail` 顯示核心給的訊息；兩者都可「重新開啟登入視窗」。畫面明講「帳號與密碼只輸入在 LINE 的網頁，本程式不讀取、不記錄」。

## 5. 鍵盤與無障礙

- 全部控制項可用 Tab 走到；焦點環一律 2px 實線（主色，記錄面板內用青色），`:focus-visible` 才顯示。`flows.mjs` F8 實測：Tab 走過 22 個控制項，每一個都有可見外框。
- 對話框：開啟時焦點進入、Tab 在對話框內循環、Esc 關閉（登入進行中 Esc＝取消登入）、關閉後焦點回到原按鈕。
- 分段控制是 `radiogroup`（方向鍵切換）；「⋯」選單 `menu`／`menuitem`（上下鍵、Esc）；分隔條 `separator` 可用 ↑↓ 調整；記錄區 `role="log"`、`aria-live="off"`（逐筆朗讀會吵到使用者，需要時自行瀏覽）。
- 橫幅 `role="alert"`（紅）／`status`（琥珀）；toast `aria-live="polite"`；表單錯誤 `role="alert"`。
- 淺色／深色跟隨 `prefers-color-scheme`，沒有手動切換。`color-scheme: light dark` 讓原生元件（日期選擇器、下拉）跟著變。

## 6. 狀態與錯誤處理

- **IPC 錯誤**：指令 reject 或回傳 `{ error: { code, message } }` 都轉成 `IpcError`；畫面以 toast 顯示 `message`（9 秒）。對話框內的操作（排程、貼上連結）把錯誤顯示在對話框內，不關閉。
- **啟動失敗**（`app_state()` 失敗）：整頁錯誤畫面與「重新載入」。
- **清單來源失敗**：保留上次清單（SPEC §8-④），工具列與清單上方顯示原因與「重試」；沒有任何清單時顯示整塊錯誤狀態。
- **登入失敗／sub 不符**：見上。
- **Log 更新後備**：log 事件先進緩衝區，再由 `requestAnimationFrame` 與 `setTimeout`（120ms；視窗隱藏時 250ms）誰先到誰刷新；視窗被遮住或最小化時 rAF 會暫停，也不會漏 log。視窗重新可見或取得焦點時立即補齊，依 `seq` 去重。
- **設定重讀**：`app_state()` 重抓後、登入完成、收到 `notice`、視窗取得焦點或重新可見、以及每 30 秒（可見時）都會呼叫 `get_settings()`，與畫面不同就更新設定列；使用者正在輸入的欄位與寫入中的設定不會被覆蓋。
- **事件容錯**：`accounts_changed`／`jobs_changed` 收到不是陣列、`catalog_changed` 收到不認得的形狀時，改呼叫 `app_state()` 重抓；啟動時先掛事件監聽再讀歷史 log，依 `seq` 去重合併。

## 7. IPC 補充（契約沒寫死、UI 端選定的部分）

核心端 `crates/linedraw-core/src/model.rs` 已依這些形狀實作。

- **invoke 引數**：camelCase 具名引數：`relogin({accountId})`、`cancel_login({loginId})`、`remove_account({accountId})`、`set_source({sourceId})`、`add_custom_campaign({urlOrKey})`、`arm_job({campaignKey, accountIds, mode, fireAtMs?})`、`cancel_job({jobId})`、`set_settings({partial})`、`get_logs({sinceSeq?, limit?})`；其餘無引數。
- **`app_state()`** 回傳 `{accounts, campaigns, jobs, settings, sources?, catalog?, clockOffsetMs?, maxAccounts?, notices?}`；`catalog = {lastSyncMs?, syncing?, error?: {code,message}|null}`；`maxAccounts` 為 null/缺省代表不限；`notices` 只放「目前有效」的提醒（UI 不會依時間自動隱藏它們）。
- **`login_event`** payload：`{loginId, phase: opened|exchanging|ok|fail|cancelled|sub_mismatch, accountId?, displayName?, message?}`。
- **`export_logs()`** 回傳 `{path?}` 或 `{text?, filename?}`（也接受單純字串當作 path）。
- **自訂活動（含預設的 10 個測試抽選活動）**：`Campaign.source === 'custom'`；選填欄位 `note`（備註，測試活動為原始短網址）、`store`（測試活動為「測試活動」）。新增指令 `remove_custom_campaign({key})`（列尾垃圾桶按鈕）；移除後核心不會再自動加回。mock 在一般情境也預載這 10 筆（`hunter-empty` 情境模擬「使用者已移除」，或加 `&tests=0`）。
- **Job 選填欄位**：`reloginAfterMs`、`message`、`mode`；`result` 接受 `WON`／`LOST`／`REVIEW`／`ALREADY:WON` 等。
- **`pictureUrl` 不載入**：載入 LINE 的圖片網址會是從畫面對外的網路請求，與「UI 不得有任何外部網路請求」衝突。畫面一律用姓名首字頭像。若核心日後把圖片轉成 `data:` URL 傳進來，`Account.pictureUrl` 可以直接接上（`img-src data:`）。
- **時間**：全部用本機時區顯示。

## 8. mock 模式

沒有 `window.__TAURI_INTERNALS__` 時自動切換（也可在 Tauri 內用 `?mock=1` 強制）。工具列會出現「模擬資料」標記，點一下開啟「示範控制」。

URL 參數：`?scenario=` `normal`（預設）、`firstrun`、`hunter-empty`、`syncerror`、`retrying`、`expiring`、`expired`、`quiet`、`clockskew`；`&auto=0` 關閉閒置時的自動示範抽選；`&seed=` 隨機種子；`&source=hunter`；`&clock=` 時鐘偏差 ms。

mock 實作的行為（與規格 §4–§6 對照）：授權 1 小時倒數與三色狀態、B3（開火前授權不足→`waiting_login`、T−15 分提醒、T−90 秒預檢→不足則 `skipped_needs_login`）、B4（每次嘗試前與每 10 秒檢查授權，即將到期通知一次、到期或 401 立刻停止並 `paused_login`、同一帳號重新登入後自動接續且次數沿用；登入了不同帳號→`sub_mismatch` 拒絕）、B7（逾時後先 `GET` 狀態）、B8（已有結果不送 `POST`）、B9（活動結束拒絕）、503／502／504 重試與用盡、重試關閉只記錄失敗、同一帳號依序。示範控制可以：切換情境、把某帳號授權調成 20 秒或立即過期、切換伺服器行為（前 4 次 503／一直 503／直接成功／401／逾時一次）、讓下一次重新登入變成另一個帳號、讓下一次同步失敗、時鐘偏差、時間快轉 5／30 分。

mock 的活動編號都以 `01MOCK` 開頭，不含規格 §11 的真實測試碼。

## 9. 驗證

在這台 macOS 上用無頭 Chrome（puppeteer，`headless: 'shell'`）對 mock 執行：

- `node scripts/flows.mjs`：**58 項通過、0 失敗**。涵蓋 503 重試倒數與次數增加、重試期間授權到期→橫幅轉已過期→任務暫停→暫停後 3.5 秒內不再送請求→一鍵重新登入→接續且次數沿用（8→9）、sub 不符、排程對話框授權警告（含「請現在重新登入」與「請在 HH:mm 之後」兩種）、指定時間已過的錯誤、建立排程後切分頁、設定欄位範圍驗證、重試關閉、貼上無效連結與 `lin.ee` 短網址、Log 類別篩選與暫停／繼續、鍵盤焦點外框、rAF 暫停或 `document.hidden` 時 Log 仍更新（`setTimeout` 後備）、核心悄悄改設定後畫面重讀，以及全程 console 無錯誤、**對外請求 0 筆**（所有非 localhost 請求會被攔截並記錄）。
- `node scripts/contrast.mjs`：2402 段文字 0 不合格。
- `node scripts/screenshots.mjs`：30 張截圖（1000×680 與 1440×900、淺色與深色），截圖腳本同樣統計對外請求（0）與 console 錯誤（0）。
- `npm run build`：通過（`tsc --noEmit` ＋ `vite build`）。

### 未驗證

- **Tauri 下的真實 IPC**：`ipc-tauri.ts` 只通過型別檢查，沒有在 Tauri 視窗內跑過；引數與 payload 形狀是依 `model.rs` 對照，需要核心端接線後實測。
- **WebView2 上的實際外觀**：截圖是 macOS 的 Chromium，系統字型是 PingFang TC 而非 Segoe UI Variable／Microsoft JhengHei UI；字寬、行高會有些微差異。`datetime-local` 的外觀與語系（截圖顯示英文格式）由 WebView2 與系統語系決定。
- **Windows 高對比模式**與 125%／150% 縮放下的版面（1000×680 是否仍然不擠）沒有測。
- **`export_logs` 在 Tauri 的流程**：UI 兩種回傳都接，但尚未用真實核心走過；blob 下載在 WebView2 的行為未驗證（建議核心回傳路徑）。
- **螢幕閱讀器**：只確認了語意標記與焦點順序，沒有用 Narrator 實測。

## 10. 與規格的差異

- 規格 §10.3 要求「來源切換」：核心的來源名稱是「Funbox 原站」「陀螺獵人」，UI 直接顯示核心給的 `sources[].name`；缺省才用內建的 `funbox`／`hunter`。
- 授權剩餘的三色／狀態由畫面端以 `expiresAtMs` 與 `clockOffsetMs` 重算（規格 §4「校正後時間」），不是照單全收 `Account.status`；兩者在核心正常運作時一致。
- 規格沒有定義 `app_state()`、`login_event`、`export_logs()` 的回傳形狀，見 §7。

## 11. 給核心端（src-tauri）的整合注意

- `tauri.conf.json`：`build.frontendDist = "../ui/dist"`、`devUrl = "http://localhost:1420"`、`beforeDevCommand = "npm --prefix ui run dev"`、`beforeBuildCommand = "npm --prefix ui run build"`（目前已是這樣）。首次需要在 `ui/` 內 `npm install`（CI 用 `npm --prefix ui ci`）。視窗 `minWidth/minHeight` 1000×680 已設。
- **CSP**（UI 沒有任何外部資源，可以收緊）：`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' ipc: http://ipc.localhost`。
- **capabilities**：主視窗需要 `core:default`（含 `core:event:default`，UI 使用 `listen`）。UI 不使用任何 Tauri 外掛（通知、對話框、檔案都由核心處理）。
- UI 啟動順序：註冊 6 個事件監聽 → `app_state()` ＋ `get_logs({limit: 2000})`。核心的 `log` 事件請保證 `seq` 遞增。
- `login_event` 可能早於 `add_account_start()`／`relogin()` 的回傳值到達，UI 已處理（以 `loginId` 為準）。
- 核心若在 `app_state().notices` 放歷史提醒，UI 會全部顯示成橫幅直到使用者關閉；請只放目前有效的。
