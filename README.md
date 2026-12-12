# LineDraw Windows

用自己的 LINE 帳號，在 Windows 電腦上自動參加 Funbox／陀螺獵人清單裡的 LINE 優惠券抽選。
Rust（核心與桌面殼）＋ Tauri 2（WebView2）＋ TypeScript 前端。

> **狀態：私有開發中，尚未在 Windows 實機驗證。** 日後打算開源，授權待定（目前不附 LICENSE）。
> 程式碼與測試不含任何機密；所有真實 LINE 登入與抽選都需要你本人操作。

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
- 電腦時間以 LINE 伺服器回應的 `Date` 標頭校正（1 秒精度），所以第一次請求固定在預定時間之後 0.5 秒送出（安全偏移：時鐘校正只有 1 秒精度，寧可晚半秒，也不要比活動開始時間早送；立即抽不受影響）。實際行為請用你的測試活動確認。

## 功能

- **帳號**：數量不限。每個帳號有獨立的 WebView2 資料夾（cookie 隔離）；左側帳號列顯示授權剩餘倒數與狀態。
- **清單來源**：Funbox 原站或陀螺獵人可切換；也可貼上 `lin.ee`／`liff.line.me` 連結或活動編號手動新增。
- **抽選**：立即抽、活動開始時、指定時間；不同帳號並行（上限 5 個同時請求），同一帳號依序。已有結果的活動不會重複送出。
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
```

- `ui/` 也能在一般瀏覽器開（`npm --prefix ui run dev`），沒有 Tauri 時自動切到內建的假資料。
- 安裝檔由 `.github/workflows/windows-build.yml`（`windows-latest`）產生；2026-12-12 已在 GitHub 上執行成功：產出 NSIS 安裝檔（`.exe`）與 MSI，放在該次執行的 artifact `LineDraw-windows-installers`（保存 90 天）。**安裝檔沒有程式碼簽章**，Windows SmartScreen 會顯示警告。CI 只跑測試與打包，不會啟動程式。

### 結構

| 路徑 | 內容 |
|---|---|
| `crates/linedraw-core` | 協定、授權狀態機、重試引擎、排程、log、清單來源；純 Rust，可在 macOS 測試 |
| `crates/linedraw-platform` | Windows 專屬：DPAPI 加密、阻止睡眠（非 Windows 有可測試的替代） |
| `src-tauri` | Tauri 2 桌面殼：IPC 指令與事件、登入視窗、系統匣、通知 |
| `ui/` | Preact＋TypeScript 前端；不載入任何外部資源，只用系統字型 |
| `docs/CORE.md` | 核心與桌面殼說明、與規格差異、實測發現 |
| `docs/UI.md` | 設計說明與畫面清單；截圖在 `docs/screens/` |
| `docs/validation/` | 驗證紀錄、`tauri dev` 截圖、**`MANUAL_ACCEPTANCE.md`（Windows 實機驗收清單）** |

## 驗證狀態（誠實版）

**已驗證（macOS）**
- 核心與平台層測試 90 項全過：假時鐘與記憶體內假 LINE、真實 HTTP 對本機假伺服器、協定／活動編號／來源解析。
- 4 筆測試短網址真實解析出正確活動編號；Funbox 真實抓取並解析成功；陀螺獵人 API 結構正確（它只回傳尚未結束的活動，沒有進行中活動時為空是正常的）。
- `tauri dev`（真實 Tauri 視窗與 WKWebView 登入視窗，搭配本機假 LINE）：同步、登入、503 重試、授權即將到期、到期暫停、重新登入後接續、中籤都走過，截圖在 `docs/validation/`。
- **GitHub Actions（`windows-latest`，真實 Windows）**：核心測試 89 項全過，其中測試用的加密保存走的是**真實 DPAPI**；Tauri 桌面殼在 Windows 上編譯成功並打包出安裝檔。（第一次執行曾因測試輔助程式引用了非 Windows 專屬的型別而無法編譯，已修正。）
- 實測發現並修正：空 body 的 POST 若不帶 `Content-Length: 0`，LINE 前面的 Akamai 會回 411，正式環境將完全無法抽選。

**未驗證（只有你能在 Windows 上做）**
- WebView2 的登入視窗、導覽攔截、每帳號資料夾隔離。
- 阻止睡眠、系統通知、系統匣與關閉縮到系統匣、單一執行個體（只通過編譯，沒有實際執行過）。
- 安裝檔的實際安裝與啟動（CI 只測試與打包，沒有啟動程式）。
- **真實 LINE 登入與真實抽選**：請照 [`docs/validation/MANUAL_ACCEPTANCE.md`](docs/validation/MANUAL_ACCEPTANCE.md)，先做 A 區（模擬模式），再做 B 區（真實 LINE，用你自己的測試活動）。
