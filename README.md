# LineDraw Windows

用自己的 LINE 帳號，在 Windows 電腦上自動參加 Funbox／陀螺獵人清單裡的 LINE 優惠券抽選。
Rust（核心與桌面殼）＋ Tauri 2（WebView2）＋ TypeScript 前端。**單一執行檔，不用安裝。**

> **版本 1.0.0。** 維護者已在 Windows 實機確認可以登入 LINE 並完成抽選。私有倉庫，日後打算開源，授權待定（目前不附 LICENSE）。
> 程式碼與測試不含任何機密；所有真實 LINE 登入與抽選都需要你本人操作。

## 下載與執行

1. 到本倉庫的 [Releases](../../releases) 下載 `LineDraw-X.Y.Z-windows-x64.exe`（旁邊的 `.sha256` 是雜湊檔，可用來核對）。
2. **直接雙擊執行，不需要安裝。** 想放哪裡都行；要換電腦就把 exe 複製過去。
3. 第一次執行時 Windows SmartScreen 可能顯示「Windows 已保護您的電腦」：這個執行檔**沒有程式碼簽章**，請按「其他資訊」→「仍要執行」。
4. 需要 **Microsoft Edge WebView2 執行階段**：Windows 11 與大多數更新過的 Windows 10 已內建。若啟動時提示缺少 WebView2，到 Microsoft 官方網站下載「Evergreen」安裝程式安裝即可。
5. 執行檔本身不依賴 Visual C++ 可轉散發套件（C 執行階段已靜態連結），在沒裝過任何開發環境的電腦上就能開。

資料位置：`%APPDATA%\LineDraw`（設定、已加密的授權、抽選紀錄、每個帳號各自的登入資料夾與 `logs\`）。要完整移除：關閉程式後刪除 exe 與這個資料夾，WebView2 的快取通常在 `%LOCALAPPDATA%\com.linedraw.windows`，可一併刪除。

## 本次大改（這個專案的出發點）

LineDraw 的其他平台（Android、iOS）原本都是**操作 LINE App 的畫面**：Android 用無障礙服務點按鈕，iOS 用 WebDriverAgent＋OCR。
這個 Windows 版從一開始就走新做法，Android 與 iOS 也已同步改成同一套：

1. 你在 App 內開啟 **LINE 官方登入頁**（WebView2），自己完成登入（QR、Email／密碼、同意頁）。
2. App 攔截導回的授權碼，換成 LINE 優惠券平台認得的授權（`id_token`），用 Windows DPAPI 加密保存在本機。
3. 之後由**你的電腦直接呼叫優惠券平台 API**：先查狀態，再送出抽選。遇到 503 會依設定自動重試。

好處：不需要任何畫面自動化、不需要手機停在 LINE 畫面、可以準點開火、可以多帳號並行；授權與抽選全程只在你的裝置上，沒有經過任何伺服器。

## 一定要先知道的限制

- **授權只有約 1 小時，到期必須重新登入。** 程式不會、也不能自動續期。所以：
  - 每個帳號都會顯示「授權剩餘 mm:ss」；剩 10 分鐘（可調）會警示並跳系統通知，到期後該帳號轉為「需重新登入」。
  - **定時抽選前**（預設 15 分鐘，可調）會提醒你重新登入；開火前 90 秒預檢，仍沒有有效授權的帳號會**被略過並通知你**，不會悄悄丟掉。
  - **重試進行中授權到期**：立刻停止對該帳號送出請求，任務轉為「暫停・需重新登入」並保留已用次數；**用同一個 LINE 帳號**重新登入後會自動接續（登入成不同帳號會被拒絕）。
- **電腦必須開機且不睡眠。** 排程啟動後程式會阻止系統睡眠，並縮到系統匣；但關機、登出、系統匣選「結束」都不會開火。
- 電腦時間以 LINE 伺服器回應的 `Date` 標頭校正（1 秒精度），所以定時抽選的第一次請求固定在預定時間之後 0.5 秒送出（安全偏移：寧可晚半秒，也不要比活動開始時間早送；立即抽不受影響）。
- 不保證抽中，也不保證每次都能抽成功；使用自動化工具是否符合活動規則，由你自行判斷與承擔。LINE 隨時可能改變登入或 API，本工具沒有官方保證。

## 功能

- **一次全抽**：活動清單每一列有勾選框，表頭可全選，「選取全部可抽的」一鍵勾起所有還沒結束、也還沒有結果的活動（已結束或已有結果的活動不能勾選）。選好後按「抽選已選項目」，選時間模式與帳號，**每個活動 × 每個帳號各建立一項任務**：
  - 「各活動開始時」：尚未開始的活動在各自的開始時間抽；已開始或沒有開始時間的活動立即抽。
  - 「指定時間」：全部活動同一個時間。「立即抽選」：全部現在就送出。
  - 同一帳號的多個活動依序進行，不同帳號同時進行（上限 5 個同時請求）。
  - 某個活動建立失敗（例如已有進行中的任務、已結束）不會影響其他活動，結果逐一列出，失敗的活動維持勾選，處理後可再抽一次。
- **帳號**：數量不限。每個帳號有獨立的 WebView2 資料夾（cookie 隔離）；左側帳號列顯示授權剩餘倒數與狀態。
- **清單來源**：Funbox 原站或陀螺獵人可切換；也可貼上 `lin.ee`／`liff.line.me` 連結或活動編號手動新增。
- **預設的 10 個測試抽選活動**：第一次啟動與從 1.0.0 升級時會自動加進清單（標題「測試抽選 01」…「測試抽選 10」，店家欄「測試活動」，備註是原始 `lin.ee` 短網址）。
  活動編號**內建在程式裡**，不需要連網解析、離線也看得到；它們是「自訂活動」，沒有起訖時間，只能「立即抽」或「指定時間」，和一般活動一樣可以勾選、批次、單獨抽選，**不會自動抽**。
  每一列有「移除」（垃圾桶）按鈕；移除後**不會再自動加回來**（旗標記在 `%APPDATA%\LineDraw\flags.json`），想要回來就用「貼上連結」貼上短網址或活動編號。
  切換清單來源或重新同步都不會讓它們消失；帳號登入後查得到活動的真實標題時，標題會變成「測試抽選 01・真實標題」。這 10 筆只供驗收與測試，**請小心：對它們按下抽選就是真的抽選**。
- **抽選**：單一活動也可以「抽選…」（立即、活動開始時、指定時間）。已有結果的活動不會重複送出。
- **自動重試**（主畫面「抽選設定」列，看得到也能改）：預設**開**、間隔 **3 秒**、最多嘗試 **30 次（含第一次）**。
  遇到 503／502／504／網路錯誤才重試；401 會停下並要求重新登入；其他錯誤直接終止並顯示原始回應。
- **抽選 Log**：畫面下方常駐，等寬字體、毫秒時間、依事件上色；可依類型、等級、帳號篩選，可搜尋、暫停捲動、匯出；同時寫入 `%APPDATA%\LineDraw\logs\yyyy-MM-dd.log`。Token 與 cookie 一律遮罩。
- 淺色／深色跟隨系統；最小視窗 1000×680。

## 開發

需要 Rust（開發環境為 1.94）、Node.js 24 與 npm。Windows 打包另需 Microsoft Visual C++ Build Tools；Windows 10／11 內建 WebView2。

```sh
npm install                       # 根目錄：Tauri CLI
npm --prefix ui install           # 前端
cargo test -p linedraw-core -p linedraw-platform     # 核心測試（macOS／Windows 皆可）
LINEDRAW_MOCK=1 npx tauri dev     # 模擬模式：本機假 LINE，不需要真實帳號就能操作整個 App
npm --prefix ui run build         # 前端打包 → ui/dist
npx tauri build --no-bundle       # 在 Windows 上產出單一執行檔 target/release/linedraw-app.exe
```

- `ui/` 也能在一般瀏覽器開（`npm --prefix ui run dev`），沒有 Tauri 時自動切到內建的假資料。
- **打包與發佈**由 `.github/workflows/windows-build.yml`（`windows-latest`）負責，只產出單一的 `LineDraw.exe`，不產生安裝檔：
  1. 跑核心測試（在真實 Windows 上，測試用的加密保存走真實 DPAPI）。
  2. `tauri build --no-bundle` 打包；`.cargo/config.toml` 把 C 執行階段靜態連結進去。
  3. 用 `dumpbin` 檢查相依的 DLL，**不得依賴 VC++ 可轉散發套件**，否則失敗。
  4. 在乾淨的 runner 上真的啟動一次（模擬模式）：確認不會一啟動就崩潰、模擬伺服器有在監聽，並截圖存為 artifact。
  5. 手動執行（Actions → windows-build → Run workflow）只產生 artifact；**推送 `v*` tag**（例如 `v1.0.1`）則會再用 `docs/releases/<tag>.md` 當說明建立 GitHub release，附上 `LineDraw-X.Y.Z-windows-x64.exe` 與 `.sha256`。發佈新版前請先寫好該版的說明檔。

### 結構

| 路徑 | 內容 |
|---|---|
| `crates/linedraw-core` | 協定、授權狀態機、重試引擎、排程、log、清單來源；純 Rust，可在 macOS 測試 |
| `crates/linedraw-platform` | Windows 專屬：DPAPI 加密、阻止睡眠（非 Windows 有可測試的替代） |
| `src-tauri` | Tauri 2 桌面殼：IPC 指令與事件、登入視窗、系統匣、通知 |
| `ui/` | Preact＋TypeScript 前端；不載入任何外部資源，只用系統字型 |
| `docs/CORE.md` | 核心與桌面殼說明、與規格差異、實測發現 |
| `docs/UI.md` | 設計說明與畫面清單；截圖在 `docs/screens/` |
| `docs/releases/` | 每個版本的 release 說明（推 tag 時由 workflow 使用） |
| `docs/validation/` | 驗證紀錄、截圖（含 Windows runner 上的啟動截圖）、**`MANUAL_ACCEPTANCE.md`（Windows 實機驗收清單）** |

## 驗證狀態（誠實版）

**維護者實機（Windows）**
- 已確認可以登入 LINE 並完成抽選；也因此 WebView2 登入視窗、導覽攔截、DPAPI 加密保存這條主流程是通的。

**GitHub Actions（`windows-latest`，真實 Windows 11）**
- 核心測試 89 項全過，其中測試用的加密保存走的是**真實 DPAPI**。
- 單一執行檔約 12 MB，相依的 DLL 只有 Windows 系統內建的，沒有 VC++ 執行階段。
- 在乾淨的 runner 上**真的啟動**（模擬模式）：程式存活、模擬伺服器在監聽、畫面正常渲染（截圖：[`docs/validation/windows-ci-smoke-1024x768.png`](docs/validation/windows-ci-smoke-1024x768.png)）。

**macOS 開發環境**
- 核心與平台層測試 100 項全過（含預設測試活動 9 項、10 筆內建短網址對 `lin.ee` 的真實轉址驗證）：假時鐘與記憶體內假 LINE、真實 HTTP 對本機假伺服器、協定／活動編號／來源解析。
- UI 流程測試 107 項全過（含 21 項測試活動、28 項批次抽選：勾選、全選半選、成功建立、全部失敗時逐一列出、失敗的維持勾選）；對比度檢查 2848 段文字 0 不合格。
- 4 筆測試短網址真實解析出正確活動編號；Funbox 真實抓取並解析成功；陀螺獵人 API 結構正確（它只回傳尚未結束的活動，沒有進行中活動時為空是正常的）。
- 實測發現並修正：空 body 的 POST 若不帶 `Content-Length: 0`，LINE 前面的 Akamai 會回 411，正式環境將完全無法抽選。

**尚未個別驗證**
- 阻止睡眠、系統通知、系統匣與關閉縮到系統匣、單一執行個體（只通過編譯與啟動，沒有針對行為逐項驗證）。
- 多個帳號各自的 WebView2 資料夾是否確實互不干擾（實機是否用過多個帳號請維護者補充）。
- 批次抽選在**真實 LINE** 上的行為（只在模擬模式驗證過）。
- 請照 [`docs/validation/MANUAL_ACCEPTANCE.md`](docs/validation/MANUAL_ACCEPTANCE.md) 補完：先做 A 區（模擬模式），再做 B 區（真實 LINE，用你自己的測試活動）。
