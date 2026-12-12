import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { IpcError } from './ipc';
import type { AppState, ArmJobRequest, Campaign, EventMap, EventName, ExportResult, Ipc, Job, LogEntry, Settings } from './types';

function toIpcError(e: unknown): IpcError {
  if (e instanceof IpcError) return e;
  if (typeof e === 'string') return new IpcError('error', e);
  if (e && typeof e === 'object') {
    const o = e as Record<string, unknown>;
    const inner = (o.error && typeof o.error === 'object' ? o.error : o) as Record<string, unknown>;
    return new IpcError(String(inner.code ?? 'error'), String(inner.message ?? JSON.stringify(e)));
  }
  return new IpcError('error', String(e));
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  let res: unknown;
  try {
    res = await invoke<unknown>(cmd, args);
  } catch (e) {
    throw toIpcError(e);
  }
  if (res && typeof res === 'object' && 'error' in (res as object) && (res as { error?: unknown }).error) {
    throw toIpcError(res);
  }
  return res as T;
}

export function createTauriIpc(): Ipc {
  return {
    kind: 'tauri',
    app_state: () => call<AppState>('app_state'),
    add_account_start: () => call<{ loginId: string }>('add_account_start'),
    relogin: (accountId) => call<{ loginId: string }>('relogin', { accountId }),
    cancel_login: (loginId) => call<void>('cancel_login', { loginId }),
    remove_account: (accountId) => call<void>('remove_account', { accountId }),
    set_source: (sourceId) => call<void>('set_source', { sourceId }),
    refresh_catalog: () => call<void>('refresh_catalog'),
    add_custom_campaign: (urlOrKey) => call<Campaign>('add_custom_campaign', { urlOrKey }),
    remove_custom_campaign: (key) => call<void>('remove_custom_campaign', { key }),
    arm_job: (req: ArmJobRequest) =>
      call<Job[]>('arm_job', {
        campaignKey: req.campaignKey,
        accountIds: req.accountIds,
        mode: req.mode,
        fireAtMs: req.fireAtMs,
      }),
    cancel_job: (jobId) => call<void>('cancel_job', { jobId }),
    get_settings: () => call<Settings>('get_settings'),
    set_settings: (partial) => call<Settings>('set_settings', { partial }),
    get_logs: (opts) => call<LogEntry[]>('get_logs', { sinceSeq: opts?.sinceSeq, limit: opts?.limit }),
    export_logs: () => call<ExportResult | string>('export_logs').then((r) => (typeof r === 'string' ? { path: r } : r)),
    async on<E extends EventName>(name: E, handler: (payload: EventMap[E]) => void) {
      const un = await listen<EventMap[E]>(name, (e) => handler(e.payload));
      return un;
    },
  };
}
