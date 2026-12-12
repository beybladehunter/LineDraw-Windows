// 資料形狀：照 SPEC §10.3「Windows IPC 契約」。
// 契約沒有明講的部分（AppState、LoginEvent、ExportResult）是 UI 端自行補的，已在 docs/UI.md 列出，核心端請對齊。

export type AccountStatus = 'needs_login' | 'active' | 'expiring';

export interface Account {
  id: string;
  displayName: string;
  pictureUrl?: string;
  status: AccountStatus;
  expiresAtMs?: number;
  remainingSec?: number;
}

export type MyStatus = 'won' | 'lost' | 'review' | 'pending' | null;

export interface Campaign {
  key: string;
  title: string;
  city?: string;
  store?: string;
  product?: string;
  startMs?: number;
  endMs?: number;
  source: string;
  /** 備註（例如測試活動的原始短網址）；一般活動沒有 */
  note?: string;
  myStatus?: MyStatus;
  /** 契約外：accountId → 該帳號的結果 */
  statusByAccount?: Record<string, MyStatus>;
}

export type JobState =
  | 'waiting'
  | 'waiting_login'
  | 'preflight'
  | 'drawing'
  | 'retry_wait'
  | 'paused_login'
  | 'done'
  | 'gave_up'
  | 'skipped_needs_login'
  | 'cancelled';

export interface Job {
  id: string;
  campaignKey: string;
  accountId: string;
  state: JobState;
  fireAtMs: number;
  attempt: number;
  maxAttempts: number;
  nextRetryAtMs?: number;
  /** lotteryStatus 原文（WON／LOST／REVIEW／…）；已有結果時可為 `ALREADY:WON` 之類，UI 兩種都吃 */
  result?: string | null;
  // ── 契約外的選填欄位（核心有給就用，沒有 UI 自己推算）──
  /** 最近一次狀態說明（例如「活動已結束」「503 重試用盡」） */
  message?: string | null;
  /** waiting_login：最早可以重新登入的時間（B3「請在 HH:mm 之後重新登入」） */
  reloginAfterMs?: number | null;
  mode?: 'at_start' | 'at_time' | 'now';
}

export interface Settings {
  retryEnabled: boolean;
  retryIntervalSec: number;
  retryMaxAttempts: number;
  expiryWarnMin: number;
  reloginLeadMin: number;
  notificationsEnabled: boolean;
  source: string;
}

export type LogLevel = 'INFO' | 'WARN' | 'ERROR';

export type LogEventName =
  | 'LOGIN_OK'
  | 'LOGIN_FAIL'
  | 'TOKEN_EXPIRING'
  | 'TOKEN_EXPIRED'
  | 'ARMED'
  | 'PREFLIGHT'
  | 'FIRE'
  | 'ATTEMPT'
  | 'RETRY_WAIT'
  | 'RESULT_WON'
  | 'RESULT_LOST'
  | 'RESULT_REVIEW'
  | 'RESULT_ALREADY'
  | 'GAVE_UP'
  | 'PAUSED_LOGIN'
  | 'RESUMED'
  | 'SKIPPED'
  | 'CLOCK_SKEW';

export interface LogEntry {
  seq: number;
  tsMs: number;
  level: LogLevel;
  event: LogEventName | string;
  accountName?: string;
  campaign?: string;
  httpStatus?: number;
  attempt?: number;
  maxAttempts?: number;
  elapsedMs?: number;
  message: string;
}

export type NoticeKind = 'relogin_needed' | 'token_expiring' | 'token_expired' | 'gave_up' | 'clock_skew';

export interface Notice {
  id: string;
  kind: NoticeKind;
  accountId?: string;
  message: string;
}

export interface SourceInfo {
  id: string;
  name: string;
}

export interface CatalogInfo {
  lastSyncMs?: number;
  syncing?: boolean;
  /** 最近一次同步失敗的原因；有錯誤時 campaigns 仍是上次的清單（SPEC §8-④） */
  error?: { code: string; message: string } | null;
}

/** app_state() 的回傳（契約只寫「app_state()」，形狀由 UI 端定義，核心端對齊） */
export interface AppState {
  accounts: Account[];
  campaigns: Campaign[];
  jobs: Job[];
  settings: Settings;
  /** 可選來源；缺省時 UI 使用 funbox／beyblade 兩個預設 */
  sources?: SourceInfo[];
  catalog?: CatalogInfo;
  /** 與伺服器的時鐘差（ms）。授權剩餘＝exp*1000 − (now + clockOffsetMs) */
  clockOffsetMs?: number;
  /** 帳號數上限；缺省／null＝不限（Windows） */
  maxAccounts?: number | null;
  /** 目前有效的 notice（尚未被使用者關掉的） */
  notices?: Notice[];
}

export type LoginPhase =
  | 'opened' // 登入視窗已開啟，等使用者在 LINE 網頁完成
  | 'exchanging' // 已取得授權碼，換 token 中
  | 'ok'
  | 'fail'
  | 'cancelled'
  | 'sub_mismatch'; // 重新登入時登入了另一個 LINE 帳號

export interface LoginEvent {
  loginId: string;
  phase: LoginPhase;
  accountId?: string;
  displayName?: string;
  message?: string;
}

export interface ArmJobRequest {
  campaignKey: string;
  accountIds: string[];
  mode: 'at_start' | 'at_time' | 'now';
  fireAtMs?: number;
}

export interface CoreError {
  code: string;
  message: string;
}

/** export_logs() 的回傳：核心端寫檔後回路徑，或直接回（已遮罩的）文字讓 UI 下載 */
export interface ExportResult {
  path?: string;
  text?: string;
  filename?: string;
}

export type EventMap = {
  accounts_changed: Account[] | undefined;
  catalog_changed: unknown;
  jobs_changed: Job[] | undefined;
  log: LogEntry;
  login_event: LoginEvent;
  notice: Notice;
};
export type EventName = keyof EventMap;

export interface Ipc {
  readonly kind: 'tauri' | 'mock';
  app_state(): Promise<AppState>;
  add_account_start(): Promise<{ loginId: string }>;
  relogin(accountId: string): Promise<{ loginId: string }>;
  cancel_login(loginId: string): Promise<void>;
  remove_account(accountId: string): Promise<void>;
  set_source(sourceId: string): Promise<void>;
  refresh_catalog(): Promise<void>;
  add_custom_campaign(urlOrKey: string): Promise<Campaign>;
  /** 移除自訂活動（含預設的測試活動）。移除後不會再自動加回來。 */
  remove_custom_campaign(key: string): Promise<void>;
  arm_job(req: ArmJobRequest): Promise<Job[]>;
  cancel_job(jobId: string): Promise<void>;
  get_settings(): Promise<Settings>;
  set_settings(partial: Partial<Settings>): Promise<Settings>;
  get_logs(opts?: { sinceSeq?: number; limit?: number }): Promise<LogEntry[]>;
  export_logs(): Promise<ExportResult>;
  on<E extends EventName>(name: E, handler: (payload: EventMap[E]) => void): Promise<() => void>;
}
