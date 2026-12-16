import {
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
  type InterviewPrepPack,
} from "@/types/analysis";
import {
  DEFAULT_ANALYSIS_CONFIG,
  DEFAULT_HUMANIZE_CONFIG,
  DEFAULT_NOTIFICATION_CONFIG,
  DEFAULT_PERIODIC_DELIVERY_CONFIG,
  DEFAULT_PLATFORM_FILTER_CONFIG,
  DEFAULT_REPLY_POLLING_CONFIG,
  getAppConfigSaveValidationError,
  isLlmServiceUsable,
  type AppRuntimeConfig,
  type LlmProviderPreset,
  type RegexRule,
} from "@/types/app-config";
import type {
  AgentTrace,
  DecisionAuditRecord,
  LlmUsageSummary,
  PromptPreviewResult,
  ResumeBootstrapSuggestion,
} from "@/types/audit";
import type { CommandResult } from "@/types/command";
import type {
  ExportManifest,
  ImportResultStats,
  ImportStrategy,
} from "@/types/data-management";
import type {
  ChatMessageRecord,
  JobCrmPatch,
  JobDetail,
  JobListItem,
  JobPipelineStage,
  JobSearchOverview,
  ParsedJobDescription,
  PlatformSyncMeta,
  SyncStatusSummary,
  WorkspaceSearchHit,
} from "@/types/job-detail";
import type { LlmConnectionReport, LlmCredentialStatus } from "@/types/llm";
import type { ManualReviewRecord } from "@/types/manual-review";
import {
  isActiveJobTask,
  type BrowserEnvStatus,
  type EnvCheckResult,
  type FlowMode,
  type JobTaskInfo,
  type JobTaskOverview,
  type PeriodicPlan,
  type PlatformKind,
  type ReadinessReport,
  type TaskRunRecord,
  type TodayGreetCounts,
} from "@/types/rpa";
import {
  buildLocalFollowUpDraft,
  type FollowUpStyle,
} from "@/lib/follow-up";

type JobListItemWithTags = JobListItem & { tags?: string[] };
type JobCrmPatchWithTags = JobCrmPatch & { tags?: string[] | null };

interface FakeInterviewConflictSide {
  job_id: string;
  company_name: string;
  job_title: string;
  round_name: string;
  starts_at: string;
  starts_at_ms: number;
  meeting_link?: string | null;
}

interface FakeInterviewConflictPair {
  first: FakeInterviewConflictSide;
  second: FakeInterviewConflictSide;
  gap_minutes: number;
}

export interface FakeOfferAdviceDimension {
  dimension: string;
  winner_company: string;
  analysis: string;
}

export interface FakeOfferAssessment {
  job_id: string;
  company_name: string;
  pros: string[];
  cons: string[];
  risk_flags: string[];
}

export interface FakeOfferAdvisorReport {
  recommended_job_id: string;
  summary: string;
  dimensions: FakeOfferAdviceDimension[];
  offer_assessments: FakeOfferAssessment[];
  negotiation_strategy: string[];
  counter_offer_script: string;
  deadline_reminders: string[];
}

export interface FakeUpdateDownloadEvent {
  event: "Started" | "Progress" | "Finished";
  data: {
    contentLength?: number;
    chunkLength?: number;
  };
}

export interface FakeUpdateHandle {
  version: string;
  body?: string;
  downloadAndInstall: (
    onEvent?: (event: FakeUpdateDownloadEvent) => void,
  ) => Promise<void>;
}

export interface FakeCallLogEntry {
  command: string;
  args: unknown;
  timestampMs: number;
}

export interface FakeDataBundleSnapshot {
  manifest: ExportManifest;
  jobs: JobListItem[];
  analyses: Record<string, InterviewJobAnalysis>;
  chatsByJob: Record<string, ChatMessageRecord[]>;
  decisionAudits: DecisionAuditRecord[];
  llmUsage: LlmUsageSummary;
  manualReviews?: ManualReviewRecord[];
  processedJobIds?: string[];
  taskHistory?: TaskRunRecord[];
  config?: AppRuntimeConfig;
}

export interface FakeBackendState {
  isTauri: boolean;
  appVersion: string;
  nextUpdate: FakeUpdateHandle | Error | null;
  updateCheckCount: number;
  relaunchCount: number;
  nextOpenPath: string | string[] | null;
  nextSavePath: string | null;
  config: AppRuntimeConfig;
  jobs: JobListItem[];
  analyses: Record<string, InterviewJobAnalysis>;
  chatsByJob: Record<string, ChatMessageRecord[]>;
  jobDescriptions: Record<string, ParsedJobDescription>;
  syncMeta: PlatformSyncMeta[];
  tasks: JobTaskInfo[];
  taskHistory: TaskRunRecord[];
  manualReviews: ManualReviewRecord[];
  llmUsage: LlmUsageSummary;
  decisionAudits: DecisionAuditRecord[];
  agentTraces: AgentTrace[];
  processedJobIds: string[];
  credentials: Record<string, LlmCredentialStatus>;
  availableModelsByProvider: Partial<Record<LlmProviderPreset, string[]>>;
  todayGreetCounts: TodayGreetCounts;
  browserEnv: BrowserEnvStatus;
  envCheckByPlatform: Partial<Record<PlatformKind, EnvCheckResult>>;
  readinessByPlatform: Partial<Record<PlatformKind, ReadinessReport>>;
  parsedResumeByPath: Record<string, string>;
  logLines: string[];
  writtenFiles: Record<string, string>;
  bundles: Record<string, FakeDataBundleSnapshot>;
  openedExternalUrls: string[];
  followupDraftOverrides: Record<
    string,
    { text: string; used_llm: boolean; source: "llm" | "template" }
  >;
  offerAdviceOverride: FakeOfferAdvisorReport | null;
  callLog: FakeCallLogEntry[];
}

export type FakeCommandOverride = (
  args: Record<string, unknown>,
  state: FakeBackendState,
) => Promise<CommandResult<unknown>> | CommandResult<unknown>;

export interface FakeBackendInit {
  isTauri?: boolean;
  appVersion?: string;
  nextUpdate?: FakeUpdateHandle | Error | null;
  nextOpenPath?: string | string[] | null;
  nextSavePath?: string | null;
  config?: AppRuntimeConfig;
  configOverrides?: Partial<AppRuntimeConfig>;
  jobs?: JobListItem[];
  analyses?: Record<string, InterviewJobAnalysis>;
  chatsByJob?: Record<string, ChatMessageRecord[]>;
  jobDescriptions?: Record<string, ParsedJobDescription>;
  syncMeta?: PlatformSyncMeta[];
  tasks?: JobTaskInfo[];
  taskHistory?: TaskRunRecord[];
  manualReviews?: ManualReviewRecord[];
  llmUsage?: LlmUsageSummary;
  decisionAudits?: DecisionAuditRecord[];
  agentTraces?: AgentTrace[];
  processedJobIds?: string[];
  credentials?: Record<string, LlmCredentialStatus>;
  availableModelsByProvider?: Partial<Record<LlmProviderPreset, string[]>>;
  todayGreetCounts?: TodayGreetCounts;
  browserEnv?: BrowserEnvStatus;
  envCheckByPlatform?: Partial<Record<PlatformKind, EnvCheckResult>>;
  readinessByPlatform?: Partial<Record<PlatformKind, ReadinessReport>>;
  parsedResumeByPath?: Record<string, string>;
  logLines?: string[];
  writtenFiles?: Record<string, string>;
  bundles?: Record<string, FakeDataBundleSnapshot>;
  offerAdviceOverride?: FakeOfferAdvisorReport | null;
}

type EventHandler = (event: { event: string; id: number; payload: unknown }) => void;

export function createDefaultAppConfig(
  overrides: Partial<AppRuntimeConfig> = {},
): AppRuntimeConfig {
  const baseFilter = {
    query: "前端开发",
    city: 101010100,
    cities: [101010100],
    job_type: 0,
    salary: 0,
    experience: [],
    dgree: [],
    industry: [],
    scale: [],
    stage: [],
    keywords: [],
    exclude_keywords: [],
    company_keywords: [],
    company_exclude_keywords: [],
    enable_semantic_filter: false,
    semantic_filter_intent: null,
    regex_rules: [],
    max_greets_per_company: 2,
    enable_cross_platform_dedup: true,
    semantic_match_threshold: 75,
  };
  const basePlatformFilter = structuredClone(DEFAULT_PLATFORM_FILTER_CONFIG);
  const baseResume = {
    inject_llm_context: false,
    resume_path: null,
    resume_content: "5年 React 与 Rust 桌面端全栈研发经验",
    liepin_attachment_resume_name: null,
    boss_attachment_resume_name: null,
  };
  const baseGreet = {
    enable_llm: false,
    reply_prompt: null,
    default_template: [
      { resource_type: "Text" as const, content: "您好，期待沟通", enabled: true },
    ],
  };
  const baseReplay = {
    enable_template_reply: false,
    templates: [],
    enable_llm: false,
    reply_prompt: null,
    background_context: null,
    enable_auto_send_resume: false,
    max_auto_replies: 5,
    auto_reply_window_hours: 24,
    max_reply_chars: 200,
    dry_run: false,
  };
  const baseAnalysis = structuredClone(DEFAULT_ANALYSIS_CONFIG);

  const base: AppRuntimeConfig = {
    schema_version: 3,
    onboarding_completed: true,
    job_filter_config: structuredClone(baseFilter),
    platform_filter_config: structuredClone(basePlatformFilter),
    llm_config: null,
    llm_enabled: true,
    llm_fallbacks: [],
    llm_retry_config: {
      network_retry_attempts: 2,
      retry_base_delay_ms: 500,
      request_timeout_seconds: 120,
    },
    greet_config: structuredClone(baseGreet),
    replay_config: structuredClone(baseReplay),
    analysis_config: structuredClone(baseAnalysis),
    reply_polling_config: structuredClone(DEFAULT_REPLY_POLLING_CONFIG),
    periodic_delivery_config: structuredClone(DEFAULT_PERIODIC_DELIVERY_CONFIG),
    humanize_config: structuredClone(DEFAULT_HUMANIZE_CONFIG),
    notification_config: structuredClone(DEFAULT_NOTIFICATION_CONFIG),
    browser_config: {
      user_data_dir: "profile",
      chrome_exe_path: null,
      max_parallel_tasks: 3,
    },
    resume_config: structuredClone(baseResume),
    default_job_profile_id: "default",
    job_profiles: [
      {
        id: "default",
        name: "默认求职方案",
        description: null,
        archived: false,
        job_filter_config: structuredClone(baseFilter),
        platform_filter_config: structuredClone(basePlatformFilter),
        resume_config: structuredClone(baseResume),
        greet_config: structuredClone(baseGreet),
        replay_config: structuredClone(baseReplay),
        analysis_config: structuredClone(baseAnalysis),
      },
    ],
    global_company_blacklist: [],
    desktop_notifications_enabled: true,
    close_to_tray: true,
  };

  return {
    ...base,
    ...overrides,
  };
}

function createEmptyLlmUsage(): LlmUsageSummary {
  return {
    days: 7,
    total_calls: 0,
    total_prompt_tokens: 0,
    total_completion_tokens: 0,
    total_tokens: 0,
    total_cost_cny: 0,
    today_tokens: 0,
    today_cost_cny: 0,
    daily_budget_cny: null,
    budget_exceeded: false,
    daily: [],
    by_task: [],
    by_model: [],
  };
}

function ok<T>(data: T): CommandResult<T> {
  return { success: true, data, error: null };
}

function err<T = never>(
  message: string,
  code: CommandResult<T>["error"] extends { code: infer C } | null ? C : never = "internal",
): CommandResult<T> {
  return {
    success: false,
    data: null,
    error: { code, message, detail: null },
  };
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

function computeEffectiveStage(job: JobDetail | JobListItem): JobPipelineStage {
  if (job.pipeline_stage) return job.pipeline_stage;
  if ("effective_stage" in job && job.effective_stage) {
    return job.effective_stage;
  }
  const comm = "communication_status" in job ? job.communication_status : undefined;
  if (comm === "rejected") return "rejected";
  if (comm === "interview_invited") return "interview_scheduled";
  if (comm === "replied" || job.is_reply || (("unread_count" in job ? job.unread_count : 0) ?? 0) > 0) {
    return "replied";
  }
  if (job.is_send_resume) return "applied";
  return "pending";
}

function normalizeCompanyName(raw: string): string {
  return raw
    .trim()
    .replace(/[（(][^）)]*[）)]\s*$/g, "")
    .replace(/(?:股份)?有限公司$/g, "")
    .trim();
}

function isAllowedJobSourceUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return false;
    }
    const host = parsed.hostname.toLowerCase();
    return ["zhipin.com", "liepin.com", "51job.com"].some(
      (domain) => host === domain || host.endsWith(`.${domain}`),
    );
  } catch {
    return false;
  }
}

function isValidHttpUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      Boolean(parsed.hostname)
    );
  } catch {
    return false;
  }
}

function normalizeJobTags(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of raw) {
    if (typeof item !== "string") continue;
    const cleaned = item.trim().replace(/^#+/, "").trim();
    if (!cleaned) continue;
    const key = cleaned.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(cleaned);
    if (out.length >= 12) break;
  }
  return out;
}

function formatLocalInterviewDateTime(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function parseLocalInterviewDateTime(raw?: string | null, now: Date = new Date()): Date | null {
  if (typeof raw !== "string") return null;
  const text = raw.trim();
  if (!text) return null;

  const applyMeridiem = (hour: number, meridiem?: string): number => {
    if (!meridiem) return hour;
    if ((meridiem === "下午" || meridiem === "晚上" || meridiem === "晚") && hour >= 1 && hour < 12) {
      return hour + 12;
    }
    if (meridiem === "中午" && hour >= 1 && hour <= 5) {
      return hour + 12;
    }
    return hour;
  };

  const buildDate = (y: number, m: number, d: number, h: number, min: number): Date | null => {
    if (m < 1 || m > 12 || d < 1 || d > 31 || h < 0 || h > 23 || min < 0 || min > 59) return null;
    const dt = new Date(y, m - 1, d, h, min, 0, 0);
    if (
      Number.isNaN(dt.getTime()) ||
      dt.getFullYear() !== y ||
      dt.getMonth() !== m - 1 ||
      dt.getDate() !== d
    ) {
      return null;
    }
    return dt;
  };

  const fullMatch =
    /(\d{4})[-/.年](\d{1,2})[-/.月](\d{1,2})[日号]?(?:[T\s]+)(?:(上午|中午|下午|晚上)\s*)?(\d{1,2})[:：](\d{2})(?:[:：]\d{2})?/.exec(
      text,
    );
  if (fullMatch) {
    return buildDate(
      Number(fullMatch[1]),
      Number(fullMatch[2]),
      Number(fullMatch[3]),
      applyMeridiem(Number(fullMatch[5]), fullMatch[4]),
      Number(fullMatch[6]),
    );
  }

  const relMatch =
    /(大后天|今天|今日|明天|明日|后天)\s*(?:(上午|中午|下午|晚上)\s*)?(\d{1,2})[:：](\d{2})(?:[:：]\d{2})?/.exec(
      text,
    );
  if (relMatch) {
    const offsets: Record<string, number> = {
      今天: 0,
      今日: 0,
      明天: 1,
      明日: 1,
      后天: 2,
      大后天: 3,
    };
    const h = applyMeridiem(Number(relMatch[3]), relMatch[2]);
    const min = Number(relMatch[4]);
    if (h < 0 || h > 23 || min < 0 || min > 59) return null;
    const dt = new Date(now.getFullYear(), now.getMonth(), now.getDate() + offsets[relMatch[1]], h, min, 0, 0);
    return Number.isNaN(dt.getTime()) ? null : dt;
  }

  const shortMatch =
    /(?:(?<!\d)(\d{1,2})[-/月](\d{1,2})[日号]?)\s+(?:(上午|中午|下午|晚上)\s*)?(\d{1,2})[:：](\d{2})(?:[:：]\d{2})?/.exec(
      text,
    );
  if (shortMatch) {
    return buildDate(
      now.getFullYear(),
      Number(shortMatch[1]),
      Number(shortMatch[2]),
      applyMeridiem(Number(shortMatch[4]), shortMatch[3]),
      Number(shortMatch[5]),
    );
  }

  return null;
}

function nowIsoLocal(): string {
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} ${pad(now.getHours())}:${pad(now.getMinutes())}:${pad(now.getSeconds())}`;
}

export class FakeTauriBackend {
  public readonly state: FakeBackendState;
  private listeners = new Map<string, Set<EventHandler>>();
  private nextEventId = 1;
  private nextTaskSeq = 1;
  private commandOverrides = new Map<string, FakeCommandOverride>();
  private oneShotCommandFailures = new Map<string, string>();
  private customCheckHandler:
    | ((options?: unknown) => Promise<FakeUpdateHandle | null>)
    | null = null;

  constructor(init: FakeBackendInit = {}) {
    const baseConfig = init.config
      ? clone(init.config)
      : createDefaultAppConfig(init.configOverrides);

    this.state = {
      isTauri: init.isTauri ?? true,
      appVersion: init.appVersion ?? "0.2.1",
      nextUpdate: init.nextUpdate ?? null,
      updateCheckCount: 0,
      relaunchCount: 0,
      nextOpenPath: init.nextOpenPath ?? null,
      nextSavePath: init.nextSavePath ?? null,
      config: baseConfig,
      jobs: clone(init.jobs ?? []),
      analyses: clone(init.analyses ?? {}),
      chatsByJob: clone(init.chatsByJob ?? {}),
      jobDescriptions: clone(init.jobDescriptions ?? {}),
      syncMeta: clone(init.syncMeta ?? []),
      tasks: clone(init.tasks ?? []),
      taskHistory: clone(init.taskHistory ?? []),
      manualReviews: clone(init.manualReviews ?? []),
      llmUsage: clone(init.llmUsage ?? createEmptyLlmUsage()),
      decisionAudits: clone(init.decisionAudits ?? []),
      agentTraces: clone(init.agentTraces ?? []),
      processedJobIds: clone(init.processedJobIds ?? []),
      credentials: clone(init.credentials ?? { primary: { configured: false, source: "none" } }),
      availableModelsByProvider: clone(init.availableModelsByProvider ?? {}),
      todayGreetCounts: clone(init.todayGreetCounts ?? { boss: 0, liepin: 0, job51: 0 }),
      browserEnv: clone(
        init.browserEnv ?? {
          browser_found: true,
          browser_name: "Google Chrome",
          browser_path: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
          user_data_dir_ok: true,
          user_data_dir: "/tmp/offerflow-profile",
        },
      ),
      envCheckByPlatform: clone(init.envCheckByPlatform ?? {}),
      readinessByPlatform: clone(init.readinessByPlatform ?? {}),
      parsedResumeByPath: clone(init.parsedResumeByPath ?? {}),
      logLines: clone(init.logLines ?? []),
      writtenFiles: clone(init.writtenFiles ?? {}),
      bundles: clone(init.bundles ?? {}),
      openedExternalUrls: [],
      followupDraftOverrides: {},
      offerAdviceOverride: init.offerAdviceOverride ? clone(init.offerAdviceOverride) : null,
      callLog: [],
    };
  }

  get callLog(): FakeCallLogEntry[] {
    return this.state.callLog;
  }

  get updateCheckCount(): number {
    return this.state.updateCheckCount;
  }

  get relaunchCount(): number {
    return this.state.relaunchCount;
  }

  isTauri(): boolean {
    return this.state.isTauri;
  }

  setIsTauri(flag: boolean): void {
    this.state.isTauri = flag;
  }

  setNextUpdate(update: FakeUpdateHandle | Error | null): void {
    this.state.nextUpdate = update;
  }

  setCheckHandler(
    handler: ((options?: unknown) => Promise<FakeUpdateHandle | null>) | null,
  ): void {
    this.customCheckHandler = handler;
  }

  setNextOpenPath(path: string | string[] | null): void {
    this.state.nextOpenPath = path;
  }

  setNextSavePath(path: string | null): void {
    this.state.nextSavePath = path;
  }

  setCommandOverride(command: string, handler: FakeCommandOverride | null): void {
    if (handler) {
      this.commandOverrides.set(command, handler);
    } else {
      this.commandOverrides.delete(command);
    }
  }

  failNextCommand(command: string, message: string): void {
    this.oneShotCommandFailures.set(command, message);
  }

  clearCallLog(): void {
    this.state.callLog.length = 0;
  }

  commandCalls(command?: string): FakeCallLogEntry[] {
    if (!command) return [...this.state.callLog];
    return this.state.callLog.filter((entry) => entry.command === command);
  }

  listenerCount(eventName?: string): number {
    if (eventName !== undefined) {
      return this.listeners.get(eventName)?.size ?? 0;
    }
    let total = 0;
    for (const set of this.listeners.values()) {
      total += set.size;
    }
    return total;
  }

  async listen(eventName: string, handler: EventHandler): Promise<() => void> {
    let set = this.listeners.get(eventName);
    if (!set) {
      set = new Set<EventHandler>();
      this.listeners.set(eventName, set);
    }
    set.add(handler);
    return () => {
      set?.delete(handler);
      if (set && set.size === 0) {
        this.listeners.delete(eventName);
      }
    };
  }

  async emit(eventName: string, payload: unknown = {}): Promise<void> {
    const handlers = Array.from(this.listeners.get(eventName) ?? []);
    const event = {
      event: eventName,
      id: this.nextEventId++,
      payload,
    };
    for (const handler of handlers) {
      handler(event);
    }
  }

  async openDialog(): Promise<string | string[] | null> {
    return this.state.nextOpenPath;
  }

  async saveDialog(): Promise<string | null> {
    return this.state.nextSavePath;
  }

  async getVersion(): Promise<string> {
    return this.state.appVersion;
  }

  async relaunch(): Promise<void> {
    this.state.relaunchCount += 1;
    this.state.callLog.push({
      command: "plugin:process|relaunch",
      args: undefined,
      timestampMs: Date.now(),
    });
  }

  async checkForUpdate(options?: unknown): Promise<FakeUpdateHandle | null> {
    this.state.updateCheckCount += 1;
    if (this.customCheckHandler) {
      return this.customCheckHandler(options);
    }
    if (this.state.nextUpdate instanceof Error) {
      throw this.state.nextUpdate;
    }
    return this.state.nextUpdate ?? null;
  }

  async invoke<T = unknown>(
    command: string,
    rawArgs?: Record<string, unknown>,
  ): Promise<T> {
    const args = rawArgs ?? {};
    this.state.callLog.push({
      command,
      args: clone(args),
      timestampMs: Date.now(),
    });

    const oneShotFail = this.oneShotCommandFailures.get(command);
    if (oneShotFail !== undefined) {
      this.oneShotCommandFailures.delete(command);
      return err(oneShotFail) as T;
    }

    const override = this.commandOverrides.get(command);
    if (override) {
      return (await override(args, this.state)) as T;
    }

    return (await this.dispatch(command, args)) as T;
  }

  private async dispatch(
    command: string,
    args: Record<string, unknown>,
  ): Promise<CommandResult<unknown>> {
    switch (command) {
      // ── Config & Resume ──
      case "load_app_config":
        return ok(clone(this.state.config));

      case "save_app_config": {
        const nextConfig = args.config as AppRuntimeConfig;
        const validationError = getAppConfigSaveValidationError(nextConfig);
        if (validationError) {
          return err(validationError, "validation");
        }
        this.state.config = clone(nextConfig);
        return ok(clone(this.state.config));
      }

      case "import_app_config": {
        const filePath = String(args.path ?? "");
        const raw = this.state.writtenFiles[filePath];
        if (!raw) {
          return err(`配置文件不存在: ${filePath}`, "storage");
        }
        try {
          const parsed = JSON.parse(raw) as AppRuntimeConfig;
          this.state.config = clone(parsed);
          return ok(clone(this.state.config));
        } catch {
          return err("配置文件解析失败", "validation");
        }
      }

      case "export_app_config": {
        const filePath = String(args.path ?? "");
        const cfg = (args.config as AppRuntimeConfig) ?? this.state.config;
        this.state.writtenFiles[filePath] = JSON.stringify(cfg, null, 2);
        return ok(null);
      }

      case "parse_resume_pdf": {
        const filePath = String(args.path ?? "");
        if (!filePath.trim()) {
          return err("简历路径不能为空", "validation");
        }
        const content =
          this.state.parsedResumeByPath[filePath] ??
          "候选人简历：6年全栈与 Rust/TypeScript/React 架构经验，主导过核心桌面端交付。";
        return ok(content);
      }

      case "check_browser_env":
        return ok(clone(this.state.browserEnv));

      // ── Workspace / RPA / Tasks / Logs ──
      case "check_env": {
        const platform = (args.platform as PlatformKind) || "boss";
        const seeded = this.state.envCheckByPlatform[platform];
        return ok(
          clone(
            seeded ?? {
              platform,
              current_step: "completed",
              status: "completed",
              qr_code_base64: null,
              message: `${platform} 登录与浏览器已就绪`,
            },
          ),
        );
      }

      case "get_readiness_report": {
        const platform = (args.platform as PlatformKind) || "boss";
        const mode = (args.mode as FlowMode) || "job_hunting";
        const seeded = this.state.readinessByPlatform[platform];
        if (seeded) {
          return ok({ ...clone(seeded), mode });
        }
        return ok({
          ready: true,
          platform,
          mode,
          items: [],
          summary: [],
        } satisfies ReadinessReport);
      }

      case "start_job_task": {
        const platform = (args.platform as PlatformKind) || "boss";
        const mode = (args.mode as FlowMode) || "job_hunting";
        const plan = (args.plan as PeriodicPlan | undefined) ?? null;
        const profileId = (args.profileId as string | undefined) ?? null;
        const hasSamePlatformActive = this.state.tasks.some(
          (task) => task.platform === platform && isActiveJobTask(task),
        );
        const now = new Date().toISOString();
        const task: JobTaskInfo = {
          task_id: `task-${this.nextTaskSeq++}`,
          platform,
          mode,
          status: hasSamePlatformActive ? "queued" : "running",
          created_at: now,
          started_at: hasSamePlatformActive ? null : now,
          finished_at: null,
          error: null,
          profile_id: profileId,
          profile_name:
            this.state.config.job_profiles?.find((p) => p.id === profileId)?.name ?? null,
          plan,
        };
        this.state.tasks.push(task);
        return ok(clone(task));
      }

      case "get_job_task_status": {
        const running_count = this.state.tasks.filter(
          (t) => t.status === "starting" || t.status === "running" || t.status === "stopping",
        ).length;
        const queued_count = this.state.tasks.filter((t) => t.status === "queued").length;
        const overview: JobTaskOverview = {
          tasks: clone(this.state.tasks),
          running_count,
          queued_count,
          max_parallel_tasks: this.state.config.browser_config.max_parallel_tasks || 3,
        };
        return ok(overview);
      }

      case "stop_job_task": {
        const taskId = args.taskId as string | undefined;
        const finishedAt = new Date().toISOString();
        for (const task of this.state.tasks) {
          if (taskId ? task.task_id === taskId : isActiveJobTask(task)) {
            task.status = "cancelled";
            task.finished_at = finishedAt;
          }
        }
        return ok(null);
      }

      case "resume_auth_paused_task": {
        const taskId = String(args.taskId ?? "");
        const target = this.state.tasks.find((t) => t.task_id === taskId);
        if (!target) {
          return err(`任务不存在: ${taskId}`, "validation");
        }
        target.status = "running";
        target.auth_pause_reason = null;
        target.started_at = target.started_at ?? new Date().toISOString();
        return ok(clone(target));
      }

      case "list_task_history": {
        const rawPlatform = args.platform as string | null | undefined;
        const normalizedPlatform = rawPlatform === "job51" ? "51job" : rawPlatform;
        const limit =
          typeof args.limit === "number" && args.limit > 0 ? args.limit : 100;
        const filtered = this.state.taskHistory
          .filter((item) =>
            !normalizedPlatform ? true : item.platform === normalizedPlatform,
          )
          .slice(0, limit);
        return ok(clone(filtered));
      }

      case "clear_task_history": {
        const removed = this.state.taskHistory.length;
        this.state.taskHistory = [];
        return ok(removed);
      }

      case "sync_platform_status": {
        const rawPlatform = args.platform as "boss" | "liepin" | "51job" | "job51" | null | undefined;
        const normalizedPlatform = rawPlatform === "job51" ? "51job" : rawPlatform;
        const platforms: Array<"boss" | "liepin" | "51job"> = normalizedPlatform
          ? [normalizedPlatform]
          : ["boss", "liepin", "51job"];
        const nowStr = nowIsoLocal();
        const nowMs = Date.now();
        let scanned = 0;
        let updated = 0;
        let unread_total = 0;
        let interview_detected = 0;

        for (const p of platforms) {
          const platformJobs = this.state.jobs.filter((j) => {
            const rawJobPlatform = j.platform || j.id.split(":")[0];
            const jp = rawJobPlatform === "job51" ? "51job" : rawJobPlatform;
            return jp === p;
          });
          scanned += platformJobs.length;
          const platformUnread = platformJobs.reduce(
            (sum, j) => sum + Math.max(0, j.unread_count ?? 0),
            0,
          );
          unread_total += platformUnread;
          const interviews = platformJobs.filter(
            (j) =>
              j.communication_status === "interview_invited" ||
              Boolean(j.extracted_interview_hint),
          ).length;
          interview_detected += interviews;

          const existingMeta = this.state.syncMeta.find((m) => m.platform === p);
          if (existingMeta) {
            existingMeta.last_synced_at = nowStr;
            existingMeta.watermark_ms = nowMs;
            existingMeta.last_scanned = platformJobs.length;
            existingMeta.last_unread_total = platformUnread;
            updated += existingMeta.last_updated;
          } else {
            this.state.syncMeta.push({
              platform: p,
              last_synced_at: nowStr,
              watermark_ms: nowMs,
              last_scanned: platformJobs.length,
              last_updated: 0,
              last_unread_total: platformUnread,
              last_error: null,
            });
          }
        }

        await this.emit("job-data-changed", {});
        return ok({
          platforms,
          scanned,
          updated,
          unread_total,
          interview_detected,
          warnings: [],
          synced_at: nowStr,
        } satisfies SyncStatusSummary);
      }

      case "read_log_file": {
        const limit = typeof args.lines === "number" && args.lines > 0 ? args.lines : 500;
        return ok(this.state.logLines.slice(-limit).join("\n"));
      }

      case "clear_platform_guard_state": {
        const platform = String(args.platform ?? "boss");
        let meta = this.state.syncMeta.find((m) => m.platform === platform);
        if (!meta) {
          meta = {
            platform,
            watermark_ms: Date.now(),
            last_scanned: 0,
            last_updated: 0,
            last_unread_total: 0,
            daily_cap_hit_date: null,
            cooldown_until_ms: null,
          };
          this.state.syncMeta.push(meta);
        } else {
          meta.daily_cap_hit_date = null;
          meta.cooldown_until_ms = null;
        }
        return ok(clone(meta));
      }

      // ── Jobs, CRM, Sync & Insights ──
      case "job_list_with_status":
        return ok(
          this.state.jobs.map((job) => ({
            ...clone(job),
            effective_stage: computeEffectiveStage(job),
          })),
        );

      case "job_sync_status":
        return ok(clone(this.state.syncMeta));

      case "job_today_greet_counts":
        return ok(clone(this.state.todayGreetCounts));

      case "job_search_overview": {
        const days = typeof args.days === "number" ? args.days : 30;
        const highMatchScore =
          this.state.config.analysis_config?.high_match_score ?? 80;
        return ok(this.computeOverview(days, highMatchScore));
      }

      case "job_update_crm": {
        const id = String(args.id ?? "");
        const patch = (args.patch ?? {}) as JobCrmPatchWithTags;
        const idx = this.state.jobs.findIndex((j) => j.id === id);
        if (idx === -1) {
          return err(`岗位不存在: ${id}`, "validation");
        }
        const current = this.state.jobs[idx];
        const next: JobListItemWithTags = { ...clone(current) };

        if (patch.pipeline_stage !== undefined) {
          next.pipeline_stage = patch.pipeline_stage;
        }
        if (patch.interview_at !== undefined) {
          const val = patch.interview_at;
          next.interview_at = val && val.trim() ? val : null;
        }
        if (patch.notes !== undefined) {
          const val = patch.notes;
          next.notes = val && val.trim() ? val : null;
        }
        if (patch.interview_rounds !== undefined) {
          next.interview_rounds = clone(patch.interview_rounds);
        }
        if (patch.offer_package !== undefined) {
          next.offer_package = clone(patch.offer_package);
        }
        if (patch.tags !== undefined) {
          next.tags = normalizeJobTags(patch.tags);
        }
        // Preserve RPA flags explicitly (never clobber)
        next.is_reply = current.is_reply;
        next.is_send_resume = current.is_send_resume;
        next.resume_sent_at = current.resume_sent_at;
        next.resume_delivery_pending = current.resume_delivery_pending;
        next.updated_at = nowIsoLocal();
        next.effective_stage = computeEffectiveStage(next);

        this.state.jobs[idx] = next;
        await this.emit("job-data-changed", {});
        return ok(clone(next));
      }

      case "job_update": {
        const id = String(args.id ?? "");
        const updated = args.job as JobDetail;
        const idx = this.state.jobs.findIndex((j) => j.id === id);
        if (idx === -1) {
          return err(`岗位不存在: ${id}`, "validation");
        }
        const merged: JobListItem = {
          ...this.state.jobs[idx],
          ...clone(updated),
          updated_at: nowIsoLocal(),
        };
        merged.effective_stage = computeEffectiveStage(merged);
        this.state.jobs[idx] = merged;
        await this.emit("job-data-changed", {});
        return ok(null);
      }

      case "job_delete": {
        const id = String(args.id ?? "");
        this.cascadeDelete([id]);
        await this.emit("job-data-changed", {});
        return ok(null);
      }

      case "job_batch_delete": {
        const ids = Array.isArray(args.ids) ? args.ids.map(String) : [];
        const deleted = this.cascadeDelete(ids);
        if (deleted > 0) {
          await this.emit("job-data-changed", {});
        }
        return ok(deleted);
      }

      case "job_batch_update_stage": {
        const jobIds = new Set(
          Array.isArray(args.jobIds) ? args.jobIds.map(String) : [],
        );
        const stage = args.stage as JobPipelineStage;
        let updated = 0;
        const nowStr = nowIsoLocal();
        for (const job of this.state.jobs) {
          if (jobIds.has(job.id)) {
            job.pipeline_stage = stage;
            job.effective_stage = stage;
            job.updated_at = nowStr;
            updated += 1;
          }
        }
        if (updated > 0) {
          await this.emit("job-data-changed", {});
        }
        return ok(updated);
      }

      case "job_batch_update_tags": {
        const rawIds = Array.isArray(args.ids)
          ? args.ids
          : Array.isArray(args.jobIds)
            ? args.jobIds
            : [];
        const targetIds = new Set(rawIds.map(String));
        const toAdd = normalizeJobTags(args.addTags);
        const toRemoveSet = new Set(
          normalizeJobTags(args.removeTags).map((tag) => tag.toLowerCase()),
        );
        if (targetIds.size === 0 || (toAdd.length === 0 && toRemoveSet.size === 0)) {
          return ok(0);
        }
        let modified = 0;
        const nowStr = nowIsoLocal();
        for (const job of this.state.jobs) {
          if (!targetIds.has(job.id)) continue;
          const taggedJob = job as JobListItemWithTags;
          const rawPrev = Array.isArray(taggedJob.tags) ? taggedJob.tags : [];
          const prevNormalized = normalizeJobTags(rawPrev);
          const remaining = prevNormalized.filter(
            (tag) => !toRemoveSet.has(tag.toLowerCase()),
          );
          const nextTags = normalizeJobTags([...remaining, ...toAdd]);
          const changed =
            rawPrev.length !== nextTags.length ||
            rawPrev.some((val, i) => val !== nextTags[i]);
          if (changed) {
            taggedJob.tags = nextTags;
            taggedJob.updated_at = nowStr;
            modified += 1;
          }
        }
        if (modified > 0) {
          await this.emit("job-data-changed", {});
        }
        return ok(modified);
      }

      case "job_batch_blacklist_companies": {
        const jobIds = new Set(
          Array.isArray(args.jobIds) ? args.jobIds.map(String) : [],
        );
        const existing = this.state.config.global_company_blacklist ?? [];
        const seen = new Set(existing.map((c) => c.trim().toLowerCase()));
        let added = 0;
        const nextList = [...existing];
        for (const job of this.state.jobs) {
          if (!jobIds.has(job.id)) continue;
          const normalized = normalizeCompanyName(job.company_name);
          if (normalized.length < 2) continue;
          const key = normalized.toLowerCase();
          if (!seen.has(key)) {
            seen.add(key);
            nextList.push(normalized);
            added += 1;
          }
        }
        this.state.config.global_company_blacklist = nextList;
        return ok(added);
      }

      case "job_archive_stale": {
        const rawDays = typeof args.staleDays === "number" ? args.staleDays : 14;
        const staleDays = Math.max(1, Math.min(365, Math.floor(rawDays)));
        const cutoffMs = Date.now() - staleDays * 86_400_000;
        let count = 0;
        for (const job of this.state.jobs) {
          const stage = computeEffectiveStage(job);
          if (stage !== "applied" && stage !== "pending") continue;
          if (job.is_reply || (job.interview_rounds?.length ?? 0) > 0) continue;
          const refMs =
            job.latest_message_at && job.latest_message_at > 0
              ? job.latest_message_at
              : Date.parse(job.created_at.replace(/\s+/, "T"));
          if (Number.isFinite(refMs) && refMs <= cutoffMs) {
            job.pipeline_stage = "archived";
            job.effective_stage = "archived";
            count += 1;
          }
        }
        if (count > 0) {
          await this.emit("job-data-changed", {});
        }
        return ok(count);
      }

      case "job_export": {
        const filePath = String(args.path ?? "");
        const format = String(args.format ?? "csv");
        const jobIds = Array.isArray(args.jobIds)
          ? new Set(args.jobIds.map(String))
          : null;
        if (!filePath.trim()) {
          return err("导出路径不能为空", "validation");
        }
        if (format !== "csv" && format !== "markdown" && format !== "md") {
          return err(`不支持的导出格式: ${format}`, "validation");
        }
        const targets = jobIds
          ? this.state.jobs.filter((j) => jobIds.has(j.id))
          : this.state.jobs;
        if (format === "csv") {
          const header = "id,company,title,salary,stage,rounds,offer";
          const rows = targets.map((j) =>
            [
              j.id,
              j.company_name,
              j.title,
              j.salary,
              computeEffectiveStage(j),
              (j.interview_rounds ?? []).map((r) => `${r.round_name}:${r.outcome ?? ""}`).join(";"),
              j.offer_package?.base_monthly_k
                ? `${j.offer_package.base_monthly_k}K*${j.offer_package.months ?? 12}`
                : "",
            ].join(","),
          );
          this.state.writtenFiles[filePath] = `\uFEFF${[header, ...rows].join("\n")}`;
        } else {
          const md = targets
            .map((j) => {
              const lines = [`## ${j.company_name} - ${j.title} (${j.salary})`];
              if (j.interview_rounds?.length) {
                lines.push("### 面试轮次");
                for (const r of j.interview_rounds) {
                  lines.push(`- ${r.round_name} ${r.scheduled_at ?? ""} (${r.outcome ?? ""})`);
                }
              }
              if (j.offer_package) {
                lines.push("### Offer 方案");
                lines.push(
                  `- 月薪: ${j.offer_package.base_monthly_k ?? "-"}K × ${j.offer_package.months ?? "-"}`,
                );
              }
              return lines.join("\n");
            })
            .join("\n\n");
          this.state.writtenFiles[filePath] = md;
        }
        return ok(targets.length);
      }

      case "job_description_view": {
        const jobId = String(args.jobId ?? "");
        const seeded = this.state.jobDescriptions[jobId];
        if (seeded) return ok(clone(seeded));
        const job = this.state.jobs.find((j) => j.id === jobId);
        const cleanText = job?.detail ?? "";
        return ok({
          sections: cleanText ? [{ title: "职位描述", items: [cleanText] }] : [],
          highlights: [],
          workplace: job?.location ?? null,
          recruiter: null,
          clean_text: cleanText,
          empty: !cleanText.trim(),
        } satisfies ParsedJobDescription);
      }

      case "job_open_source": {
        const id = String(args.id ?? "");
        const job = this.state.jobs.find((j) => j.id === id);
        if (!job) {
          return err(`岗位不存在: ${id}`, "validation");
        }
        if (!job.source_url || !job.source_url.trim()) {
          return err("该历史岗位未保存原始JD链接", "validation");
        }
        if (!isAllowedJobSourceUrl(job.source_url)) {
          return err("职位链接不是受支持平台的网页地址", "validation");
        }
        this.state.openedExternalUrls.push(job.source_url);
        return ok(null);
      }

      // ── Chat & Follow-Up (Strictly Read-Only) ──
      case "chat_messages_by_job": {
        const jobId = String(args.jobId ?? "");
        return ok(clone(this.state.chatsByJob[jobId] ?? []));
      }

      case "draft_followup_result": {
        const jobId = String(args.jobId ?? "");
        const style = (String(args.style ?? "highlight") as FollowUpStyle);
        const overrideKey = `${jobId}:${style}`;
        if (this.state.followupDraftOverrides[overrideKey]) {
          return ok(clone(this.state.followupDraftOverrides[overrideKey]));
        }
        const job = this.state.jobs.find((j) => j.id === jobId);
        if (!job) {
          return err(`岗位不存在: ${jobId}`, "validation");
        }
        const text = buildLocalFollowUpDraft(style, job);
        const llmEnabled =
          this.state.config.llm_enabled !== false &&
          Boolean(this.state.config.llm_config?.base_url && this.state.config.llm_config?.model);
        return ok({
          text,
          used_llm: llmEnabled,
          source: llmEnabled ? "llm" : "template",
        });
      }

      case "draft_followup_message": {
        const res = await this.dispatch("draft_followup_result", args);
        if (!res.success) return res;
        const payload = res.data as { text: string };
        return ok(payload.text);
      }

      // ── Analysis & Prep Pack ──
      case "analysis_list":
        return ok(clone(Object.values(this.state.analyses)));

      case "analysis_get_by_job_id": {
        const jobId = String(args.jobId ?? "");
        const found = this.state.analyses[jobId];
        if (!found) {
          return err(`暂无分析记录: ${jobId}`, "validation");
        }
        return ok(clone(found));
      }

      case "job_analyze": {
        const jobId = String(args.jobId ?? "");
        const job = this.state.jobs.find((j) => j.id === jobId);
        if (!job) {
          return err(`岗位不存在: ${jobId}`, "validation");
        }
        const existing = this.state.analyses[jobId];
        const next: InterviewJobAnalysis = {
          job_id: jobId,
          analyzed_at: nowIsoLocal(),
          fit_summary: `${job.company_name} · ${job.title} 高度匹配`,
          match_score: existing?.match_score ?? 88,
          strengths: ["核心技术栈匹配", "过往系统架构经验契合"],
          risks: ["需提前准备高并发设计追问"],
          skill_matrix: [
            {
              requirement: "核心工程能力",
              resume_evidence: "具备大型桌面与 Web 交付经验",
              gap: "无明显短板",
              prep_action: "梳理代表项目指标",
            },
          ],
          likely_questions: [
            {
              category: "技术深度",
              question: "请介绍一个最复杂的技术重构项目",
              why: "考察架构权衡能力",
              answer_outline: "背景-瓶颈-方案-量化收益",
            },
          ],
          questions_to_ask_interviewer: ["团队当前重点技术演进方向是什么？"],
          search_summary: "",
          search_sources: [],
          chat_context: "",
          raw_response: "{}",
          parse_error: null,
          prep_pack: existing?.prep_pack ?? null,
        };
        this.state.analyses[jobId] = next;
        return ok(clone(next));
      }

      case "job_analyze_batch": {
        const jobIds = Array.isArray(args.jobIds) ? args.jobIds.map(String) : [];
        const skipAnalyzed = Boolean(args.skipAnalyzed);
        let analyzed = 0;
        let skipped = 0;
        let failed = 0;
        const failures: string[] = [];
        for (const id of jobIds) {
          if (skipAnalyzed && hasCompletedAnalysisScore(this.state.analyses[id])) {
            skipped += 1;
            continue;
          }
          const res = await this.dispatch("job_analyze", { jobId: id });
          if (res.success) {
            analyzed += 1;
          } else {
            failed += 1;
            failures.push(res.error?.message ?? "分析失败");
          }
        }
        return ok({ analyzed, skipped, failed, failures });
      }

      case "job_generate_interview_prep": {
        const jobId = String(args.jobId ?? "");
        const targetRound = String(args.targetRound ?? "一面");
        const job = this.state.jobs.find((j) => j.id === jobId);
        if (!job) {
          return err(`岗位不存在: ${jobId}`, "validation");
        }
        const existing = this.state.analyses[jobId];
        const priorFeedbackUsed = (job.interview_rounds ?? []).some((r) =>
          Boolean(r.notes?.trim()),
        );
        const pack: InterviewPrepPack = {
          generated_at: nowIsoLocal(),
          target_round: targetRound,
          resume_tailor_diffs: [
            {
              section: "核心项目经历",
              before: "负责前端开发",
              after: "主导跨平台核心链路稳定性与性能优化",
              rationale: `贴合 ${job.title} JD 要求`,
            },
          ],
          star_pitches: [
            {
              topic: "高并发架构治理",
              situation: "核心服务高峰期延迟波动",
              task: "降低 P99 延迟并保障稳定",
              action: "引入分级缓存与状态机合并",
              result: "P99 降低 45%",
              pitch_2min: "两分钟 STAR 表达示例",
            },
          ],
          salary_anchor: "建议锚定总包 50W+",
          next_round_focus: ["系统扩展性", "团队协作边界"],
          interviewer_questions: ["业务当前的核心挑战是什么？"],
          prior_round_feedback_used: priorFeedbackUsed,
        };

        if (existing) {
          existing.prep_pack = pack;
        } else {
          this.state.analyses[jobId] = {
            job_id: jobId,
            analyzed_at: nowIsoLocal(),
            fit_summary: "",
            match_score: 0,
            strengths: [],
            risks: [],
            skill_matrix: [],
            likely_questions: [],
            questions_to_ask_interviewer: [],
            search_summary: "",
            search_sources: [],
            chat_context: "",
            raw_response: "",
            parse_error: null,
            prep_pack: pack,
          };
        }
        return ok(clone(pack));
      }

      // ── Manual Review & 51job Delivery ──
      case "manual_review_list":
        return ok(clone(this.state.manualReviews));

      case "manual_review_resolve": {
        const platform = String(args.platform ?? "");
        const conversationId = String(args.conversationId ?? "");
        this.state.manualReviews = this.state.manualReviews.filter(
          (item) =>
            !(item.platform === platform && item.conversation_id === conversationId),
        );
        return ok(null);
      }

      case "manual_review_clear":
        this.state.manualReviews = [];
        return ok(null);

      case "job51_resolve_delivery": {
        const id = String(args.id ?? "");
        const delivered = Boolean(args.delivered);
        const idx = this.state.jobs.findIndex((j) => j.id === id);
        if (idx === -1) {
          return err(`岗位不存在: ${id}`, "validation");
        }
        const target = this.state.jobs[idx];
        target.resume_delivery_pending = false;
        if (delivered) {
          target.is_send_resume = true;
          target.resume_sent_at = target.resume_sent_at ?? nowIsoLocal();
        }
        target.updated_at = nowIsoLocal();
        target.effective_stage = computeEffectiveStage(target);

        const convId = id.replace(/^51job:/, "");
        this.state.manualReviews = this.state.manualReviews.filter(
          (item) =>
            !(
              item.platform === "51job" &&
              (item.conversation_id === convId || item.job_id === id)
            ),
        );
        await this.emit("job-data-changed", {});
        return ok(clone(target));
      }

      // ── LLM Providers, Filter AI & Usage ──
      case "get_llm_credential_status":
        return ok(clone(this.state.credentials.primary ?? { configured: false, source: "none" }));

      case "set_llm_api_key": {
        const apiKey = String(args.apiKey ?? "").trim();
        if (!apiKey) return err("API Key 不能为空", "validation");
        const status: LlmCredentialStatus = { configured: true, source: "keychain" };
        this.state.credentials.primary = status;
        return ok(clone(status));
      }

      case "clear_llm_api_key": {
        const status: LlmCredentialStatus = { configured: false, source: "none" };
        this.state.credentials.primary = status;
        return ok(clone(status));
      }

      case "get_llm_credential_status_for": {
        const entryId = String(args.entryId ?? "primary");
        return ok(clone(this.state.credentials[entryId] ?? { configured: false, source: "none" }));
      }

      case "set_llm_api_key_for": {
        const entryId = String(args.entryId ?? "primary");
        const apiKey = String(args.apiKey ?? "").trim();
        if (!apiKey) return err("API Key 不能为空", "validation");
        const status: LlmCredentialStatus = { configured: true, source: "keychain" };
        this.state.credentials[entryId] = status;
        return ok(clone(status));
      }

      case "clear_llm_api_key_for": {
        const entryId = String(args.entryId ?? "primary");
        const status: LlmCredentialStatus = { configured: false, source: "none" };
        this.state.credentials[entryId] = status;
        return ok(clone(status));
      }

      case "list_llm_credential_status": {
        const entryIds = Array.isArray(args.entryIds) ? args.entryIds.map(String) : [];
        return ok(
          entryIds.map((entry_id) => ({
            entry_id,
            ...(this.state.credentials[entry_id] ?? {
              configured: false,
              source: "none" as const,
            }),
          })),
        );
      }

      case "swap_llm_credentials": {
        const entryA = String(args.entryA ?? "primary");
        const entryB = String(args.entryB ?? "");
        const prevA = this.state.credentials[entryA] ?? {
          configured: false,
          source: "none" as const,
        };
        const prevB = this.state.credentials[entryB] ?? {
          configured: false,
          source: "none" as const,
        };
        this.state.credentials[entryA] = prevB;
        this.state.credentials[entryB] = prevA;
        return ok([
          { entry_id: entryA, ...prevB },
          { entry_id: entryB, ...prevA },
        ]);
      }

      case "test_llm_connection": {
        const model = this.state.config.llm_config?.model || "gpt-test";
        return ok({
          model,
          response: "OK",
          latency_ms: 42,
        } satisfies LlmConnectionReport);
      }

      case "test_llm_entry_connection": {
        const entryId = String(args.entryId ?? "primary");
        const model =
          entryId === "primary"
            ? this.state.config.llm_config?.model || "gpt-test"
            : this.state.config.llm_fallbacks.find((e) => e.id === entryId)?.model ||
              "fallback-model";
        return ok({
          model,
          response: "OK",
          latency_ms: 55,
        } satisfies LlmConnectionReport);
      }

      case "list_llm_models": {
        const provider = (args.provider as LlmProviderPreset) || "openai";
        return ok(
          clone(
            this.state.availableModelsByProvider[provider] ?? [
              "deepseek-chat",
              "deepseek-reasoner",
            ],
          ),
        );
      }

      case "list_llm_models_for": {
        const provider = (args.provider as LlmProviderPreset) || "openai";
        return ok(
          clone(
            this.state.availableModelsByProvider[provider] ?? [
              "deepseek-chat",
              "gpt-4o-mini",
            ],
          ),
        );
      }

      case "generate_job_filter_rules": {
        const rules: RegexRule[] = [
          {
            name: "排除外包岗位",
            pattern: "外包|驻场",
            target: "All",
            mode: "REJECT",
          },
        ];
        return ok(rules);
      }

      case "parse_job_keyword_filters":
        return ok({
          keywords: ["React", "TypeScript"],
          exclude_keywords: ["外包"],
          company_keywords: [],
          company_exclude_keywords: [],
        });

      case "get_llm_usage_summary":
        return ok(clone(this.state.llmUsage));

      case "clear_llm_usage_ledger":
        this.state.llmUsage = createEmptyLlmUsage();
        return ok(null);

      // ── Audit, Backup, Notifications & Export ──
      case "list_decision_audit": {
        const platform = args.platform as string | null | undefined;
        const category = args.category as string | null | undefined;
        const limit = typeof args.limit === "number" && args.limit > 0 ? args.limit : 200;
        const filtered = this.state.decisionAudits
          .filter((item) => (!platform ? true : item.platform === platform))
          .filter((item) => (!category ? true : item.category === category))
          .slice(0, limit);
        return ok(clone(filtered));
      }

      case "clear_decision_audit":
        this.state.decisionAudits = [];
        return ok(null);

      case "list_agent_traces": {
        const limit =
          typeof args.limit === "number" && args.limit >= 0 ? args.limit : 80;
        return ok(clone(this.state.agentTraces.slice(0, limit)));
      }

      case "clear_agent_traces":
        this.state.agentTraces = [];
        return ok(null);

      case "bootstrap_profile_from_resume": {
        const resumeContent = String(args.resumeContent ?? "").trim();
        if (!resumeContent) {
          return err("简历内容不能为空", "validation");
        }
        const llmError = this.validateUsableLlm();
        if (llmError) {
          return llmError;
        }
        const suggestion: ResumeBootstrapSuggestion = {
          suggested_profile_name: "高级 Rust / 后端开发",
          target_queries: ["Rust 后端工程师", "服务端架构师"],
          include_keywords: ["Rust", "分布式", "高并发"],
          exclude_keywords: ["外包", "驻场"],
          min_salary_k: 30,
          semantic_filter_intent: "优先核心自研技术团队，关注高并发后端与系统架构岗位",
          greeting_template:
            "您好，我有多年 Rust 与高并发后端架构经验，看到贵司岗位方向很匹配，方便沟通下具体团队需求吗？",
          summary: "已基于简历提炼出 2 个岗位词、3 个核心加分词与默认开场白",
        };
        return ok(suggestion);
      }

      case "preview_greet_prompt": {
        const jobId = String(args.jobId ?? "");
        const job = this.state.jobs.find((item) => item.id === jobId);
        if (!job) {
          return err(`岗位不存在: ${jobId}`, "validation");
        }
        const traceId = `trace-greet-${this.state.agentTraces.length + 1}`;
        const output = `您好，看到贵司「${job.title}」岗位，我的项目经验与岗位要求十分匹配，期待进一步沟通！`;
        const prompt = String(args.promptOverride ?? "默认打招呼提示词");
        this.state.agentTraces.unshift({
          id: traceId,
          task_name: "打招呼决策",
          started_at: new Date().toISOString(),
          duration_ms: 128,
          rounds: [
            {
              round: 1,
              prompt,
              raw: output,
              model: this.state.config.llm_config?.model ?? "deepseek-chat",
              usage: {
                prompt_tokens: 320,
                completion_tokens: 48,
                total_tokens: 368,
                estimated: false,
              },
              duration_ms: 128,
              verdict: { kind: "passed" },
            },
          ],
          stop: "first_try",
          error: null,
        });
        const preview: PromptPreviewResult = {
          output,
          verdict: "accepted",
          trace_id: traceId,
          decision_action: "send",
          reason: null,
          latency_ms: 128,
        };
        return ok(preview);
      }

      case "preview_reply_prompt": {
        const jobId = String(args.jobId ?? "");
        const hrMessage = String(args.hrMessage ?? "").trim();
        const job = this.state.jobs.find((item) => item.id === jobId);
        if (!job) {
          return err(`岗位不存在: ${jobId}`, "validation");
        }
        if (!hrMessage) {
          return err("模拟 HR 消息不能为空", "validation");
        }
        const traceId = `trace-reply-${this.state.agentTraces.length + 1}`;
        const wantsResume = /简历/.test(hrMessage);
        const decisionAction = wantsResume ? "reply_and_send_resume" : "reply";
        const output = wantsResume
          ? `您好，已附上我的最新简历，期待与您沟通「${job.title}」的岗位详情。`
          : `您好，我对「${job.title}」很有兴趣，目前可正常安排沟通时间。`;
        const reason = wantsResume
          ? "对方明确索要简历且岗位匹配度高"
          : "正常沟通推进，无需人工介入";
        this.state.agentTraces.unshift({
          id: traceId,
          task_name: "自动回复决策",
          started_at: new Date().toISOString(),
          duration_ms: 164,
          rounds: [
            {
              round: 1,
              prompt: String(args.promptOverride ?? "默认自动回复提示词"),
              raw: JSON.stringify({ action: decisionAction, reply: output, reason }),
              model: this.state.config.llm_config?.model ?? "deepseek-chat",
              usage: {
                prompt_tokens: 410,
                completion_tokens: 72,
                total_tokens: 482,
                estimated: false,
              },
              duration_ms: 164,
              verdict: { kind: "passed" },
            },
          ],
          stop: "first_try",
          error: null,
        });
        const preview: PromptPreviewResult = {
          output,
          verdict: "accepted",
          trace_id: traceId,
          decision_action: decisionAction,
          reason,
          latency_ms: 164,
        };
        return ok(preview);
      }

      case "unskip_processed_job": {
        const jobId = String(args.jobId ?? "");
        const auditId = args.auditId as string | null | undefined;
        this.state.processedJobIds = this.state.processedJobIds.filter((id) => id !== jobId);
        if (auditId) {
          this.state.decisionAudits = this.state.decisionAudits.filter(
            (item) => item.id !== auditId,
          );
        } else {
          this.state.decisionAudits = this.state.decisionAudits.filter(
            (item) => item.job_id !== jobId,
          );
        }
        return ok(true);
      }

      case "export_data_bundle": {
        const filePath = String(args.path ?? "");
        const includeConfig = Boolean(args.includeConfig);
        if (!filePath.trim()) return err("导出路径不能为空", "validation");
        const manifest: ExportManifest = {
          version: "1.0",
          app_version: this.state.appVersion,
          exported_at: nowIsoLocal(),
          stats: {
            job_details_count: this.state.jobs.length,
            chat_messages_count: Object.values(this.state.chatsByJob).reduce(
              (sum, list) => sum + list.length,
              0,
            ),
            interview_analyses_count: Object.keys(this.state.analyses).length,
            user_resumes_count: this.state.config.resume_config.resume_content ? 1 : 0,
            job_profile_snapshots_count: this.state.config.job_profiles?.length ?? 1,
            manual_reviews_count: this.state.manualReviews.length,
            auto_reply_logs_count: 0,
            processed_job_ids_count: this.state.processedJobIds.length,
            company_history_count: 0,
            llm_usage_records_count: this.state.llmUsage.total_calls,
            decision_audit_records_count: this.state.decisionAudits.length,
            task_history_records_count: this.state.taskHistory.length,
          },
          includes_config: includeConfig,
        };
        this.state.bundles[filePath] = {
          manifest,
          jobs: clone(this.state.jobs),
          analyses: clone(this.state.analyses),
          chatsByJob: clone(this.state.chatsByJob),
          decisionAudits: clone(this.state.decisionAudits),
          llmUsage: clone(this.state.llmUsage),
          manualReviews: clone(this.state.manualReviews),
          processedJobIds: clone(this.state.processedJobIds),
          taskHistory: clone(this.state.taskHistory),
          config: includeConfig ? clone(this.state.config) : undefined,
        };
        this.state.writtenFiles[filePath] = JSON.stringify(manifest);
        return ok(clone(manifest));
      }

      case "inspect_data_bundle": {
        const filePath = String(args.path ?? "");
        const bundle = this.state.bundles[filePath];
        if (!bundle) {
          return err(`备份文件不存在或无法读取: ${filePath}`, "storage");
        }
        return ok(clone(bundle.manifest));
      }

      case "import_data_bundle": {
        const filePath = String(args.path ?? "");
        const strategy = (args.strategy as ImportStrategy) || "merge";
        const importConfig = Boolean(args.importConfig);
        const bundle = this.state.bundles[filePath];
        if (!bundle) {
          return err(`备份文件不存在: ${filePath}`, "storage");
        }

        let job_details_added = 0;
        let job_details_updated = 0;
        let chat_messages_added = 0;
        let interview_analyses_added = 0;
        let interview_analyses_updated = 0;
        let manual_reviews_added = 0;
        let manual_reviews_updated = 0;
        let processed_job_ids_added = 0;
        let decision_audit_records_added = 0;
        let task_history_records_added = 0;

        if (strategy === "overwrite") {
          this.state.jobs = clone(bundle.jobs);
          this.state.analyses = clone(bundle.analyses);
          this.state.chatsByJob = clone(bundle.chatsByJob);
          this.state.decisionAudits = clone(bundle.decisionAudits);
          this.state.llmUsage = clone(bundle.llmUsage);
          if (bundle.manualReviews) {
            this.state.manualReviews = clone(bundle.manualReviews);
            manual_reviews_added = bundle.manualReviews.length;
          } else {
            manual_reviews_added = bundle.manifest.stats.manual_reviews_count ?? 0;
          }
          if (bundle.processedJobIds) {
            this.state.processedJobIds = clone(bundle.processedJobIds);
            processed_job_ids_added = bundle.processedJobIds.length;
          } else {
            processed_job_ids_added = bundle.manifest.stats.processed_job_ids_count ?? 0;
          }
          if (bundle.taskHistory) {
            this.state.taskHistory = clone(bundle.taskHistory);
            task_history_records_added = bundle.taskHistory.length;
          } else {
            task_history_records_added = bundle.manifest.stats.task_history_records_count ?? 0;
          }
          decision_audit_records_added =
            bundle.decisionAudits.length ||
            (bundle.manifest.stats.decision_audit_records_count ?? 0);
          job_details_added = bundle.jobs.length;
          interview_analyses_added = Object.keys(bundle.analyses).length;
          chat_messages_added = Object.values(bundle.chatsByJob).reduce(
            (sum, list) => sum + list.length,
            0,
          );
        } else {
          for (const incomingJob of bundle.jobs) {
            const idx = this.state.jobs.findIndex((j) => j.id === incomingJob.id);
            if (idx === -1) {
              this.state.jobs.push(clone(incomingJob));
              job_details_added += 1;
            } else {
              this.state.jobs[idx] = clone(incomingJob);
              job_details_updated += 1;
            }
          }
          for (const [jobId, analysis] of Object.entries(bundle.analyses)) {
            if (!this.state.analyses[jobId]) {
              this.state.analyses[jobId] = clone(analysis);
              interview_analyses_added += 1;
            } else {
              this.state.analyses[jobId] = clone(analysis);
              interview_analyses_updated += 1;
            }
          }
          for (const [jobId, messages] of Object.entries(bundle.chatsByJob)) {
            const current = this.state.chatsByJob[jobId] ?? [];
            const seen = new Set(current.map((m) => m.id));
            const added = messages.filter((m) => !seen.has(m.id));
            this.state.chatsByJob[jobId] = [...current, ...clone(added)];
            chat_messages_added += added.length;
          }
          if (bundle.manualReviews) {
            for (const incomingReview of bundle.manualReviews) {
              const idx = this.state.manualReviews.findIndex((r) => r.id === incomingReview.id);
              if (idx === -1) {
                this.state.manualReviews.push(clone(incomingReview));
                manual_reviews_added += 1;
              } else {
                this.state.manualReviews[idx] = clone(incomingReview);
                manual_reviews_updated += 1;
              }
            }
          } else {
            manual_reviews_added = bundle.manifest.stats.manual_reviews_count ?? 0;
          }
          if (bundle.processedJobIds) {
            const seenProcessed = new Set(this.state.processedJobIds);
            for (const id of bundle.processedJobIds) {
              if (!seenProcessed.has(id)) {
                this.state.processedJobIds.push(id);
                seenProcessed.add(id);
                processed_job_ids_added += 1;
              }
            }
          } else {
            processed_job_ids_added = bundle.manifest.stats.processed_job_ids_count ?? 0;
          }
          if (bundle.decisionAudits.length > 0) {
            const seenAudits = new Set(this.state.decisionAudits.map((a) => a.id));
            for (const audit of bundle.decisionAudits) {
              if (!seenAudits.has(audit.id)) {
                this.state.decisionAudits.push(clone(audit));
                seenAudits.add(audit.id);
                decision_audit_records_added += 1;
              }
            }
          } else {
            decision_audit_records_added =
              bundle.manifest.stats.decision_audit_records_count ?? 0;
          }
          if (bundle.taskHistory) {
            const seenTasks = new Set(this.state.taskHistory.map((t) => t.id));
            for (const item of bundle.taskHistory) {
              if (!seenTasks.has(item.id)) {
                this.state.taskHistory.push(clone(item));
                seenTasks.add(item.id);
                task_history_records_added += 1;
              }
            }
          } else {
            task_history_records_added = bundle.manifest.stats.task_history_records_count ?? 0;
          }
        }

        const config_imported = Boolean(importConfig && bundle.config);
        if (config_imported && bundle.config) {
          this.state.config = clone(bundle.config);
        }

        await this.emit("job-data-changed", {});
        return ok({
          job_details_added,
          job_details_updated,
          chat_messages_added,
          interview_analyses_added,
          interview_analyses_updated,
          user_resumes_added: bundle.manifest.stats.user_resumes_count,
          config_imported,
          job_profile_snapshots_added: bundle.manifest.stats.job_profile_snapshots_count ?? 0,
          job_profile_snapshots_updated: 0,
          manual_reviews_added,
          manual_reviews_updated,
          auto_reply_logs_added: bundle.manifest.stats.auto_reply_logs_count ?? 0,
          processed_job_ids_added,
          company_history_added: bundle.manifest.stats.company_history_count ?? 0,
          company_history_updated: 0,
          llm_usage_records_added: bundle.manifest.stats.llm_usage_records_count ?? 0,
          llm_usage_records_updated: 0,
          decision_audit_records_added,
          task_history_records_added,
        } satisfies ImportResultStats);
      }

      case "test_notification_webhook": {
        const webhookUrl = String(args.webhookUrl ?? "");
        if (!isValidHttpUrl(webhookUrl)) {
          return err("Webhook 地址必须是有效的 http(s) URL", "validation");
        }
        return ok(null);
      }

      case "send_daily_digest_now": {
        const total = this.state.jobs.length;
        const replies = this.state.jobs.filter((j) => j.is_reply).length;
        return ok(`今日已记录 ${total} 个岗位 · 收到回复 ${replies} 条`);
      }

      case "open_external_url": {
        const url = String(args.url ?? "");
        if (!isValidHttpUrl(url)) {
          return err("仅支持打开 http/https 外部链接", "validation");
        }
        this.state.openedExternalUrls.push(url);
        return ok(null);
      }

      case "write_export_text_file": {
        const filePath = String(args.path ?? "");
        const content = String(args.content ?? "");
        if (!filePath.trim()) {
          return err("导出路径不能为空", "validation");
        }
        this.state.writtenFiles[filePath] = content;
        return ok(null);
      }

      case "search_job_workspace": {
        const query = String(args.query ?? "").trim();
        const limit =
          typeof args.limit === "number" && Number.isFinite(args.limit)
            ? Math.max(1, Math.min(100, Math.floor(args.limit)))
            : 30;
        return ok(this.searchWorkspace(query, limit));
      }

      case "export_weekly_review_markdown": {
        const days = typeof args.days === "number" ? args.days : 7;
        return ok(this.buildWeeklyReviewMarkdown(days));
      }

      case "export_job_interview_cheat_sheet": {
        const jobId = String(args.jobId ?? "");
        const markdown = this.buildInterviewCheatSheetMarkdown(jobId);
        if (markdown === null) {
          return err(`岗位不存在: ${jobId}`, "validation");
        }
        return ok(markdown);
      }

      case "list_interview_conflicts": {
        const rawBuffer =
          typeof args.bufferMinutes === "number" && Number.isFinite(args.bufferMinutes)
            ? args.bufferMinutes
            : 60;
        const bufferMinutes = Math.max(0, Math.min(1440, Math.floor(rawBuffer)));
        return ok(this.computeInterviewConflicts(bufferMinutes));
      }

      case "job_generate_offer_advice": {
        const jobIds = Array.isArray(args.jobIds)
          ? args.jobIds.map(String).filter((id) => id.trim().length > 0)
          : [];
        if (jobIds.length === 0) {
          return err("请至少选择一个 Offer 岗位", "validation");
        }
        const llmError = this.validateUsableLlm();
        if (llmError) {
          return llmError;
        }
        if (this.state.offerAdviceOverride) {
          return ok(clone(this.state.offerAdviceOverride));
        }
        const targetJobId =
          typeof args.targetJobId === "string" && args.targetJobId.trim()
            ? args.targetJobId.trim()
            : null;
        return this.buildOfferAdviceReport(jobIds, targetJobId);
      }

      default:
        return ok(null);
    }
  }

  private cascadeDelete(ids: string[]): number {
    const idSet = new Set(ids);
    const before = this.state.jobs.length;
    this.state.jobs = this.state.jobs.filter((j) => !idSet.has(j.id));
    for (const id of idSet) {
      delete this.state.analyses[id];
      delete this.state.chatsByJob[id];
    }
    this.state.manualReviews = this.state.manualReviews.filter(
      (r) => !idSet.has(r.job_id),
    );
    this.state.decisionAudits = this.state.decisionAudits.filter(
      (a) => !idSet.has(a.job_id),
    );
    this.state.processedJobIds = this.state.processedJobIds.filter(
      (id) => !idSet.has(id),
    );
    return before - this.state.jobs.length;
  }

  private computeOverview(days: number, highMatchScore: number): JobSearchOverview {
    const total = this.state.jobs.length;
    const replied = this.state.jobs.filter((j) => j.is_reply).length;
    const sent = this.state.jobs.filter((j) => j.is_send_resume).length;
    const interviewJobs = this.state.jobs.filter((j) => {
      const s = computeEffectiveStage(j);
      return s === "interview_scheduled" || s === "interviewing" || s === "offer";
    }).length;
    const validAnalyses = Object.values(this.state.analyses).filter(
      (a) => hasCompletedAnalysisScore(a),
    );
    const highMatch = validAnalyses.filter(
      (a) => a.match_score >= highMatchScore,
    ).length;

    const byPlatform = new Map<string, JobListItem[]>();
    for (const job of this.state.jobs) {
      const p = job.platform || "boss";
      const list = byPlatform.get(p) ?? [];
      list.push(job);
      byPlatform.set(p, list);
    }

    const platformAttribution = Array.from(byPlatform.entries()).map(([label, list]) => {
      const r = list.filter((j) => j.is_reply).length;
      const iv = list.filter((j) => {
        const s = computeEffectiveStage(j);
        return s === "interview_scheduled" || s === "interviewing" || s === "offer";
      }).length;
      return {
        label,
        total_jobs: list.length,
        communicated_jobs: list.length,
        replied_jobs: r,
        reply_rate: list.length > 0 ? (r * 100) / list.length : 0,
        resume_sent_jobs: list.filter((j) => j.is_send_resume).length,
        interview_jobs: iv,
        interview_rate: list.length > 0 ? (iv * 100) / list.length : 0,
      };
    });

    return {
      days,
      metrics: {
        total_jobs: total,
        communicated_jobs: total,
        replied_jobs: replied,
        reply_rate: total > 0 ? (replied * 100) / total : 0,
        resume_sent_jobs: sent,
        high_match_jobs: highMatch,
        analyzed_jobs: validAnalyses.length,
        interview_jobs: interviewJobs,
        interview_rate: total > 0 ? (interviewJobs * 100) / total : 0,
      },
      previous_metrics: {
        total_jobs: 0,
        communicated_jobs: 0,
        replied_jobs: 0,
        reply_rate: 0,
        resume_sent_jobs: 0,
        high_match_jobs: 0,
        analyzed_jobs: 0,
        interview_jobs: 0,
        interview_rate: 0,
      },
      daily_activity: [],
      source_distribution: Array.from(byPlatform.entries()).map(([source, list]) => ({
        source,
        count: list.length,
      })),
      active_conversations: [],
      profile_attribution: [],
      platform_attribution: platformAttribution,
      query_attribution: [],
      greet_mode_attribution: [],
      greet_variant_attribution: [],
      salary_band_attribution: [],
      recommendations: [],
      insight_summary: null,
      high_match_score: highMatchScore,
    };
  }

  private searchWorkspace(query: string, limit: number): WorkspaceSearchHit[] {
    if (!query) return [];
    const tokens = Array.from(
      new Set(
        query
          .toLowerCase()
          .split(/\s+/)
          .filter(Boolean),
      ),
    );
    if (tokens.length === 0) return [];

    const SAME_FIELD_ALL_TOKENS_BONUS = 15;
    const SNIPPET_MAX_CHARS = 120;
    const SNIPPET_LEAD_CHARS = 40;

    const makeSnippet = (text: string): string => {
      const compact = text.replace(/\s+/g, " ").trim();
      if (compact.length <= SNIPPET_MAX_CHARS) return compact;
      const lower = compact.toLowerCase();
      let firstPos = -1;
      for (const token of tokens) {
        const pos = lower.indexOf(token);
        if (pos >= 0 && (firstPos < 0 || pos < firstPos)) {
          firstPos = pos;
        }
      }
      if (firstPos < 0) return `${compact.slice(0, SNIPPET_MAX_CHARS - 1)}…`;
      const bodyBudget = SNIPPET_MAX_CHARS - 2;
      let start = Math.max(0, firstPos - SNIPPET_LEAD_CHARS);
      let end = Math.min(compact.length, start + bodyBudget);
      if (end === compact.length) {
        start = Math.max(0, compact.length - bodyBudget);
      }
      if (start === 0) {
        end = Math.min(compact.length, SNIPPET_MAX_CHARS - 1);
      } else if (end === compact.length) {
        start = Math.max(0, compact.length - (SNIPPET_MAX_CHARS - 1));
      }
      const prefix = start > 0 ? "…" : "";
      const suffix = end < compact.length ? "…" : "";
      return `${prefix}${compact.slice(start, end)}${suffix}`;
    };

    interface FieldCandidate {
      field: WorkspaceSearchHit["match_field"];
      baseScore: number;
      score: number;
      matchedCount: number;
      text: string;
    }

    const evaluateField = (
      field: WorkspaceSearchHit["match_field"],
      baseScore: number,
      entries: string[],
      jobTokenHits: boolean[],
    ): FieldCandidate | null => {
      const fieldTokenHits = new Array<boolean>(tokens.length).fill(false);
      let bestEntry: { count: number; text: string } | null = null;
      for (const raw of entries) {
        const trimmed = raw.trim();
        if (!trimmed) continue;
        const lower = trimmed.toLowerCase();
        let entryHits = 0;
        for (let i = 0; i < tokens.length; i += 1) {
          if (lower.includes(tokens[i])) {
            entryHits += 1;
            fieldTokenHits[i] = true;
            jobTokenHits[i] = true;
          }
        }
        if (entryHits > 0 && (!bestEntry || entryHits > bestEntry.count)) {
          bestEntry = { count: entryHits, text: trimmed };
        }
      }
      if (!bestEntry) return null;
      const matchedCount = fieldTokenHits.filter(Boolean).length;
      const score =
        baseScore + (matchedCount === tokens.length ? SAME_FIELD_ALL_TOKENS_BONUS : 0);
      return {
        field,
        baseScore,
        score,
        matchedCount,
        text: bestEntry.text,
      };
    };

    const hits: WorkspaceSearchHit[] = [];

    for (const job of this.state.jobs) {
      const jobTokenHits = new Array<boolean>(tokens.length).fill(false);
      const candidates: FieldCandidate[] = [];

      const pushCandidate = (candidate: FieldCandidate | null) => {
        if (candidate) candidates.push(candidate);
      };

      if (job.title) {
        pushCandidate(evaluateField("title", 100, [job.title], jobTokenHits));
      }
      if (job.company_name) {
        pushCandidate(evaluateField("company", 95, [job.company_name], jobTokenHits));
      }
      const tags = normalizeJobTags((job as JobListItemWithTags).tags);
      if (tags.length > 0) {
        const tagEntries = tags.length > 1 ? [...tags, tags.join(" · ")] : tags;
        pushCandidate(evaluateField("tags", 90, tagEntries, jobTokenHits));
      }
      if (job.notes?.trim()) {
        pushCandidate(evaluateField("notes", 85, [job.notes], jobTokenHits));
      }
      const roundEntries = (job.interview_rounds ?? [])
        .map((r) =>
          [
            r.round_name?.trim(),
            r.interviewer?.trim() ? `面试官:${r.interviewer.trim()}` : "",
            r.scheduled_at?.trim(),
            r.notes?.trim(),
          ]
            .filter(Boolean)
            .join(" · "),
        )
        .filter(Boolean);
      if (roundEntries.length > 0) {
        pushCandidate(evaluateField("round_notes", 82, roundEntries, jobTokenHits));
      }
      const offerText = job.offer_package
        ? [
            job.offer_package.base_monthly_k != null
              ? `${job.offer_package.base_monthly_k}K`
              : "",
            job.offer_package.months != null ? `${job.offer_package.months}薪` : "",
            job.offer_package.bonus_note,
            job.offer_package.equity_note,
            job.offer_package.sign_on_note,
            job.offer_package.commute_note,
            job.offer_package.deadline,
          ]
            .filter(Boolean)
            .join(" · ")
        : "";
      if (offerText) {
        pushCandidate(evaluateField("offer", 80, [offerText], jobTokenHits));
      }

      const chatMessages = [...(this.state.chatsByJob[job.id] ?? [])].sort(
        (left, right) => right.time - left.time || right.mid - left.mid,
      );
      const chatEntries = chatMessages.map((m) => m.text).filter((t) => t.trim().length > 0);
      if (chatEntries.length === 0 && job.latest_message?.trim()) {
        chatEntries.push(job.latest_message);
      }
      if (chatEntries.length > 0) {
        pushCandidate(evaluateField("chat", 75, chatEntries, jobTokenHits));
      }

      const analysis = this.state.analyses[job.id];
      if (analysis) {
        const analysisParts: string[] = [];
        if (!analysis.parse_error) {
          if (analysis.fit_summary?.trim()) analysisParts.push(analysis.fit_summary.trim());
          for (const item of analysis.strengths ?? []) {
            if (item.trim()) analysisParts.push(item.trim());
          }
          for (const item of analysis.risks ?? []) {
            if (item.trim()) analysisParts.push(item.trim());
          }
          for (const q of analysis.likely_questions ?? []) {
            const combined = `${q.question} ${q.answer_outline}`.trim();
            if (combined) analysisParts.push(combined);
          }
        }
        if (analysis.prep_pack) {
          if (analysis.prep_pack.target_round?.trim()) {
            analysisParts.push(`冲刺轮次:${analysis.prep_pack.target_round.trim()}`);
          }
          if (analysis.prep_pack.salary_anchor?.trim()) {
            analysisParts.push(`谈薪锚点:${analysis.prep_pack.salary_anchor.trim()}`);
          }
          for (const focus of analysis.prep_pack.next_round_focus ?? []) {
            if (focus.trim()) analysisParts.push(focus.trim());
          }
          for (const q of analysis.prep_pack.interviewer_questions ?? []) {
            if (q.trim()) analysisParts.push(q.trim());
          }
          for (const pitch of analysis.prep_pack.star_pitches ?? []) {
            const p = [pitch.topic?.trim(), pitch.pitch_2min?.trim()]
              .filter(Boolean)
              .join(" · ");
            if (p) analysisParts.push(p);
          }
          for (const diff of analysis.prep_pack.resume_tailor_diffs ?? []) {
            const d = [diff.section?.trim(), diff.after?.trim(), diff.rationale?.trim()]
              .filter(Boolean)
              .join(" · ");
            if (d) analysisParts.push(d);
          }
        }
        if (analysisParts.length > 1) {
          analysisParts.push(analysisParts.join(" · "));
        }
        if (analysisParts.length > 0) {
          pushCandidate(evaluateField("analysis", 65, analysisParts, jobTokenHits));
        }
      }

      const jdText = this.state.jobDescriptions[job.id]?.clean_text || job.detail || "";
      if (jdText.trim()) {
        pushCandidate(evaluateField("jd", 60, [jdText], jobTokenHits));
      }

      if (!jobTokenHits.every(Boolean) || candidates.length === 0) continue;
      candidates.sort(
        (a, b) =>
          b.score - a.score ||
          b.matchedCount - a.matchedCount ||
          b.baseScore - a.baseScore,
      );
      const best = candidates[0];
      const platform =
        job.platform ||
        (job.id.startsWith("liepin:") ? "liepin" : job.id.startsWith("51job:") ? "51job" : "boss");

      hits.push({
        job_id: job.id,
        title: job.title,
        company_name: job.company_name,
        platform,
        match_field: best.field,
        snippet: makeSnippet(best.text),
        score: best.score,
        updated_at: job.updated_at || job.created_at,
      });
    }

    hits.sort((a, b) => {
      if (b.score !== a.score) return b.score - a.score;
      return b.updated_at.localeCompare(a.updated_at);
    });
    return hits.slice(0, limit);
  }

  private buildWeeklyReviewMarkdown(days: number): string {
    const highMatchScore = this.state.config.analysis_config?.high_match_score ?? 80;
    const overview = this.computeOverview(days, highMatchScore);
    const rangeLabel = days > 0 ? `近 ${days} 天` : "全部周期";
    const lines = [
      `# 求职转化复盘周报 · ${rangeLabel}`,
      "",
      "## 核心转化指标",
      `- 投递岗位：${overview.metrics.total_jobs}`,
      `- 已建联：${overview.metrics.communicated_jobs}`,
      `- 已回复：${overview.metrics.replied_jobs}`,
      `- 约面数：${overview.metrics.interview_jobs}`,
      `- 已分析：${overview.metrics.analyzed_jobs ?? 0} · 高匹配：${overview.metrics.high_match_jobs}`,
    ];
    if (this.state.jobs.length > 0) {
      lines.push("", "## 重点推进岗位");
      for (const job of this.state.jobs.slice(0, 5)) {
        lines.push(`- ${job.company_name} · ${job.title} · ${computeEffectiveStage(job)}`);
      }
    }
    return lines.join("\n");
  }

  private buildInterviewCheatSheetMarkdown(jobId: string): string | null {
    const job = this.state.jobs.find((item) => item.id === jobId);
    if (!job) return null;
    const analysis = this.state.analyses[jobId];
    const chats = this.state.chatsByJob[jobId] ?? [];
    const lines = [
      `# ${job.company_name} · ${job.title} 面试速查表`,
      "",
      `- 薪资范围：${job.salary || "-"}`,
      `- 地点：${job.location || "-"}`,
      `- 推进阶段：${computeEffectiveStage(job)}`,
    ];
    if (job.interview_at?.trim()) {
      lines.push(`- 面试时间：${job.interview_at.trim()}`);
    }
    if (job.notes?.trim()) {
      lines.push("", "## 个人备注", job.notes.trim());
    }
    if (job.interview_rounds && job.interview_rounds.length > 0) {
      lines.push("", "## 面试轮次");
      for (const round of job.interview_rounds) {
        lines.push(
          `- ${round.round_name}${round.scheduled_at ? ` · ${round.scheduled_at}` : ""}${round.notes ? ` · ${round.notes}` : ""}`,
        );
      }
    }
    if (analysis && hasCompletedAnalysisScore(analysis)) {
      lines.push("", "## AI 匹配分析", `- 匹配度：${analysis.match_score} 分`, `- 结论：${analysis.fit_summary}`);
    }
    if (chats.length > 0) {
      lines.push("", "## 最近沟通");
      for (const msg of chats.slice(-5)) {
        lines.push(`- ${msg.received ? "招聘方" : "我"}：${msg.text}`);
      }
    }
    return lines.join("\n");
  }

  private validateUsableLlm(): CommandResult<never> | null {
    const hasUsablePrimary = isLlmServiceUsable(this.state.config.llm_config);
    const hasUsableFallback = (this.state.config.llm_fallbacks ?? []).some(
      (fb) => fb.enabled && isLlmServiceUsable(fb),
    );
    const hasAnyConfigured =
      this.state.config.llm_config !== null ||
      (this.state.config.llm_fallbacks ?? []).some((fb) => fb.enabled);
    if (this.state.config.llm_enabled === false && hasAnyConfigured) {
      return err("大模型已停用，请先启用模型服务", "configuration");
    }
    if (!hasUsablePrimary && !hasUsableFallback) {
      return err("请先配置大模型服务", "configuration");
    }
    return null;
  }

  private computeInterviewConflicts(bufferMinutes: number): FakeInterviewConflictPair[] {
    if (bufferMinutes <= 0) return [];
    const bufferMs = bufferMinutes * 60_000;
    const now = new Date();
    const slots: FakeInterviewConflictSide[] = [];

    for (const job of this.state.jobs) {
      const stage = computeEffectiveStage(job);
      if (stage === "rejected" || stage === "archived") continue;

      const activeTimestamps = new Set<number>();
      const inactiveTimestamps = new Set<number>();

      for (const round of job.interview_rounds ?? []) {
        const outcome = (round.outcome ?? "scheduled").trim().toLowerCase();
        const isInactive = outcome === "passed" || outcome === "rejected";
        const parsed = parseLocalInterviewDateTime(round.scheduled_at, now);
        if (!parsed) continue;
        const ms = parsed.getTime();
        if (isInactive) {
          inactiveTimestamps.add(ms);
          continue;
        }
        activeTimestamps.add(ms);
        slots.push({
          job_id: job.id,
          company_name: job.company_name,
          job_title: job.title,
          round_name: round.round_name?.trim() || "面试",
          starts_at: formatLocalInterviewDateTime(parsed),
          starts_at_ms: ms,
          meeting_link: round.meeting_link?.trim() || null,
        });
      }

      const parsedAt = parseLocalInterviewDateTime(job.interview_at, now);
      if (parsedAt) {
        const ms = parsedAt.getTime();
        if (!inactiveTimestamps.has(ms) && !activeTimestamps.has(ms)) {
          slots.push({
            job_id: job.id,
            company_name: job.company_name,
            job_title: job.title,
            round_name: "面试",
            starts_at: formatLocalInterviewDateTime(parsedAt),
            starts_at_ms: ms,
            meeting_link: null,
          });
        }
      }
    }

    slots.sort(
      (a, b) =>
        a.starts_at_ms - b.starts_at_ms ||
        a.job_id.localeCompare(b.job_id) ||
        a.round_name.localeCompare(b.round_name),
    );

    const pairs: FakeInterviewConflictPair[] = [];
    for (let i = 0; i < slots.length; i += 1) {
      const first = slots[i];
      for (let j = i + 1; j < slots.length; j += 1) {
        const second = slots[j];
        const diffMs = second.starts_at_ms - first.starts_at_ms;
        if (diffMs >= bufferMs) break;
        if (first.job_id === second.job_id) continue;
        pairs.push({
          first,
          second,
          gap_minutes: Math.round(diffMs / 60_000),
        });
      }
    }
    return pairs;
  }

  private buildOfferAdviceReport(
    jobIds: string[],
    targetJobId: string | null,
  ): CommandResult<FakeOfferAdvisorReport> {
    const selectedJobs = jobIds
      .map((id) => this.state.jobs.find((job) => job.id === id))
      .filter((job): job is JobListItem => Boolean(job));

    if (selectedJobs.length === 0) {
      return err("未找到对应的 Offer 岗位", "validation");
    }

    const calcAnnualWan = (job: JobListItem): number => {
      const base = job.offer_package?.base_monthly_k;
      const months = job.offer_package?.months;
      if (
        typeof base === "number" &&
        Number.isFinite(base) &&
        base > 0 &&
        typeof months === "number" &&
        Number.isFinite(months) &&
        months > 0
      ) {
        return Number(((base * months) / 10).toFixed(1));
      }
      return -1;
    };

    const getMatchScore = (job: JobListItem): number => {
      const analysis = this.state.analyses[job.id];
      if (analysis && hasCompletedAnalysisScore(analysis)) {
        return analysis.match_score;
      }
      return typeof job.pre_match_score === "number" ? job.pre_match_score : 0;
    };

    const byAnnual = [...selectedJobs].sort(
      (a, b) => calcAnnualWan(b) - calcAnnualWan(a) || getMatchScore(b) - getMatchScore(a),
    );
    const byMatch = [...selectedJobs].sort(
      (a, b) => getMatchScore(b) - getMatchScore(a) || calcAnnualWan(b) - calcAnnualWan(a),
    );

    const recommendedJob = byAnnual[0];
    const bestMatchJob = byMatch[0];
    const targetJob =
      (targetJobId ? selectedJobs.find((job) => job.id === targetJobId) : null) ??
      selectedJobs[0];
    const topAnnual = calcAnnualWan(recommendedJob);

    const deadlineReminders = selectedJobs
      .filter((job) => Boolean(job.offer_package?.deadline?.trim()))
      .map(
        (job) =>
          `${job.company_name} 截止日期 ${job.offer_package?.deadline?.trim()}，建议提前 2 天完成谈薪与确认`,
      );
    if (deadlineReminders.length === 0) {
      deadlineReminders.push("建议向各家 HR 确认书面 Offer 有效期，避免错过决策窗口");
    }

    const report: FakeOfferAdvisorReport = {
      recommended_job_id: recommendedJob.id,
      summary: `综合年包、岗位匹配度与成长空间，优先推荐 ${recommendedJob.company_name} 的 ${recommendedJob.title}，并可将竞品方案作为锚点与 ${targetJob.company_name} 沟通提升总包。`,
      dimensions: [
        {
          dimension: "现金总包",
          winner_company: recommendedJob.company_name,
          analysis:
            topAnnual > 0
              ? `${recommendedJob.company_name} 预估年包约 ${topAnnual.toFixed(1)} 万，现金回报更具优势。`
              : `${recommendedJob.company_name} 薪资结构相对明确，可作为谈薪基准。`,
        },
        {
          dimension: "岗位匹配度",
          winner_company: bestMatchJob.company_name,
          analysis: `${bestMatchJob.company_name} 与当前技术栈及长期职业路径契合度更高。`,
        },
      ],
      offer_assessments: selectedJobs.map((job) => {
        const annual = calcAnnualWan(job);
        const score = getMatchScore(job);
        return {
          job_id: job.id,
          company_name: job.company_name,
          pros: [
            `${job.title} 核心职责清晰`,
            annual > 0 ? `预估年包约 ${annual.toFixed(1)} 万` : "薪酬框架明确",
            ...(score > 0 ? [`岗位匹配度 ${score} 分`] : []),
          ],
          cons: [
            job.offer_package?.equity_note?.trim()
              ? "需进一步核实股票归属与行权条件"
              : "缺少明确长期激励条款",
          ],
          risk_flags: [
            job.offer_package?.deadline?.trim()
              ? `需在 ${job.offer_package.deadline.trim()} 前确认答复`
              : "建议书面确认试用期薪资与年终奖基数",
          ],
        };
      }),
      negotiation_strategy: [
        `以 ${targetJob.company_name} 作为重点谈薪对象，突出核心交付业绩与岗位稀缺性。`,
        "优先争取 Base 月薪或一次性签字费上浮，并同步确认年终奖发放基数。",
      ],
      counter_offer_script: `您好，非常感谢 ${targetJob.company_name} 团队对我的认可。我对「${targetJob.title}」的业务方向很有热情，目前手里也有其他接近最终确认的 Offer，综合考虑总包与通勤成本，如果贵司能在 Base 或签字费上再做一定幅度提升，我可以优先确认入职，期待您的反馈。`,
      deadline_reminders: deadlineReminders,
    };

    return ok(report);
  }
}

const ACTIVE_BACKEND_KEY = Symbol.for("offerflow.fakeTauriBackend.active");

export function createFakeTauriBackend(
  init: FakeBackendInit = {},
): FakeTauriBackend {
  return new FakeTauriBackend(init);
}

export function bindFakeTauriBackend(
  backend: FakeTauriBackend,
): FakeTauriBackend {
  (globalThis as Record<symbol, FakeTauriBackend>)[ACTIVE_BACKEND_KEY] = backend;
  return backend;
}

export function getActiveFakeTauriBackend(): FakeTauriBackend {
  const store = globalThis as Record<symbol, FakeTauriBackend | undefined>;
  if (!store[ACTIVE_BACKEND_KEY]) {
    store[ACTIVE_BACKEND_KEY] = new FakeTauriBackend();
  }
  return store[ACTIVE_BACKEND_KEY]!;
}

/**
 * Ready-to-return mock exports for Vitest `vi.mock("@tauri-apps/...", ...)`.
 * Uses dynamic lookup via `globalThis` Symbol so `vi.resetModules()` + dynamic
 * `import("@/App")` continues bound to the active test's `FakeTauriBackend`.
 */
export const tauriCoreMock = {
  invoke: <T = unknown>(command: string, args?: Record<string, unknown>) =>
    getActiveFakeTauriBackend().invoke<T>(command, args),
  isTauri: () => getActiveFakeTauriBackend().isTauri(),
};

export const tauriEventMock = {
  listen: (eventName: string, handler: EventHandler) =>
    getActiveFakeTauriBackend().listen(eventName, handler),
  emit: (eventName: string, payload?: unknown) =>
    getActiveFakeTauriBackend().emit(eventName, payload),
};

export const tauriDialogMock = {
  open: () => getActiveFakeTauriBackend().openDialog(),
  save: () => getActiveFakeTauriBackend().saveDialog(),
};

export const tauriUpdaterMock = {
  check: (options?: unknown) =>
    getActiveFakeTauriBackend().checkForUpdate(options),
};

export const tauriProcessMock = {
  relaunch: () => getActiveFakeTauriBackend().relaunch(),
};

export const tauriAppMock = {
  getVersion: () => getActiveFakeTauriBackend().getVersion(),
};
