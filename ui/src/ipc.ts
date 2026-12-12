// IPC 入口：有 Tauri 就走 invoke／listen，沒有就切到同介面的 mock（在一般瀏覽器可完整操作）。
//
// ── 與核心端（src-tauri）的呼叫約定（契約沒寫死、UI 端選定的部分）──────────────
// 1. invoke 的引數一律用 camelCase 具名引數（Tauri 預設會對應到 Rust 的 snake_case 參數）：
//      app_state()                       add_account_start()
//      relogin({ accountId })            cancel_login({ loginId })
//      remove_account({ accountId })     set_source({ sourceId })
//      refresh_catalog()                 add_custom_campaign({ urlOrKey })
//      remove_custom_campaign({ key })
//      arm_job({ campaignKey, accountIds, mode, fireAtMs? })
//      cancel_job({ jobId })             get_settings()
//      set_settings({ partial })         get_logs({ sinceSeq?, limit? })
//      export_logs()
// 2. 錯誤：指令可以 reject（payload 為 { code, message }，或字串），也可以 resolve 成 { error: { code, message } }；UI 兩種都吃。
// 3. 事件 payload：accounts_changed → Account[]；jobs_changed → Job[]；catalog_changed → { campaigns, lastSyncMs?, error? } 或任何值
//    （UI 收到不認得的形狀會改呼叫 app_state() 重抓）；log → LogEntry；login_event → LoginEvent；notice → Notice。
// 詳見 docs/UI.md「IPC 補充」。
import type { Ipc } from './types';

export * from './types';

export class IpcError extends Error {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = 'IpcError';
    this.code = code;
  }
}

export function isTauri(): boolean {
  return typeof window !== 'undefined' && ('__TAURI_INTERNALS__' in window || '__TAURI__' in window);
}

let cached: Promise<Ipc> | null = null;

export function getIpc(): Promise<Ipc> {
  if (!cached) {
    cached = (async () => {
      // ?mock=1 可在 Tauri 裡強制使用 mock（只給開發用）
      const forceMock = typeof location !== 'undefined' && new URLSearchParams(location.search).get('mock') === '1';
      if (isTauri() && !forceMock) {
        const m = await import('./ipc-tauri');
        return m.createTauriIpc();
      }
      const m = await import('./mock/engine');
      return m.createMockIpc();
    })();
  }
  return cached;
}
