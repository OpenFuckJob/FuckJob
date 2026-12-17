import { invoke } from "@tauri-apps/api/core";
import { findNextUpcomingInterview } from "../../lib/ics";
import {
  getJobPlatform,
  isSameJobPlatform,
  resolveEffectiveStage,
} from "../../lib/job-utils";
import {
  isLlmActive,
  type AppRuntimeConfig,
  type ConfigGroup,
  type GreetConfig,
  type PeriodicDeliveryConfig,
  type ReplyPollingConfig,
} from "../../types/app-config";
import type { LlmUsageSummary } from "../../types/audit";
import type { CommandResult } from "../../types/command";
import type {
  JobListItem,
  PlatformSyncMeta,
} from "../../types/job-detail";
import {
  getActiveTaskForPlatform,
  type EnvCheckStatus,
  type EnvCheckStep,
  type EnvironmentCheckPhase,
  type EnvironmentCheckState,
  type FlowMode,
  type JobTaskInfo,
  type PlatformKind,
  type TaskProgress,
  type TodayGreetCounts,
} from "../../types/rpa";
import type { ConfigViewMode, JobFilterTab } from "../config";

export { resolveEffectiveStage as resolveWorkspaceEffectiveStage };

export type CheckPhase = EnvironmentCheckPhase;
export type PlatformEnvState = EnvironmentCheckState;
export type QueueFilter = "all" | PlatformKind;

export interface StepInfo {
  title: string;
  status: EnvCheckStep;
}

export interface PlatformMeta {
  label: string;
  shortLabel: string;
  accent: string;
  supportsChat: boolean;
}

export interface FlowModeOption {
  key: FlowMode;
  label: string;
  description: string;
}

export interface StatTile {
  label: string;
  value: string;
  subtitle?: string;
  color: string;
  bg: string;
}

export const ENV_STEPS: StepInfo[] = [
  { title: "浏览器环境", status: "browser" },
  { title: "登录状态", status: "platform_login" },
  { title: "检查完成", status: "completed" },
];

export function getStepIndex(current: EnvCheckStep): number {
  return ENV_STEPS.findIndex((s) => s.status === current);
}

export function resolveStepStatus(
  phase: CheckPhase,
  envStatus: EnvCheckStatus | null,
  stepIndex: number,
  currentStepIndex: number,
  hasError = false,
): "wait" | "process" | "finish" | "error" {
  if (phase === "idle") return "wait";
  if (phase === "checking") {
    if (stepIndex < currentStepIndex) return "finish";
    if (stepIndex === currentStepIndex) return "process";
    return "wait";
  }
  if (stepIndex < currentStepIndex) return "finish";
  if (stepIndex === currentStepIndex) {
    if (envStatus === "login_required" || (!envStatus && hasError)) {
      return "error";
    }
    return "finish";
  }
  return "wait";
}

export function isGreetConfigReady(
  config: Pick<AppRuntimeConfig, "llm_config" | "llm_enabled">,
  greet: GreetConfig,
): boolean {
  const llmResourceReady =
    greet.enable_llm && isLlmActive(config) && Boolean(greet.reply_prompt?.trim());
  const hasEnabledLlm = greet.default_template.some(
    (item) => item.enabled !== false && item.resource_type === "LLM",
  );
  if (greet.enable_llm && hasEnabledLlm && !llmResourceReady) {
    return false;
  }
  return greet.default_template.some((item) => {
    if (item.enabled === false) return false;
    if (item.resource_type === "LLM") return llmResourceReady;
    return item.content.trim().length > 0;
  });
}

export const PLATFORM_META: Record<PlatformKind, PlatformMeta> = {
  boss: {
    label: "BOSS 直聘",
    shortLabel: "BOSS",
    accent: "#00a6a6",
    supportsChat: true,
  },
  liepin: {
    label: "猎聘",
    shortLabel: "猎聘",
    accent: "#7c3aed",
    supportsChat: true,
  },
  "51job": {
    label: "前程无忧",
    shortLabel: "51job",
    accent: "#f97316",
    supportsChat: false,
  },
};

export const FLOW_MODE_OPTIONS: FlowModeOption[] = [
  {
    key: "job_hunting",
    label: "单轮自动投递",
    description: "按当前求职意向筛选一轮岗位并自动打招呼，完成后停止。",
  },
  {
    key: "periodic_job_hunting",
    label: "周期自动投递",
    description: "按防封节奏分批投递，间隔期间自动处理 HR 未读回复。",
  },
  {
    key: "reply_unread",
    label: "回复未读消息",
    description: "立刻扫描并回复当前平台里 HR 发来的未读消息。",
  },
  {
    key: "polling_reply",
    label: "持续盯回复",
    description: "只盯未读消息并自动回复，不新增投递。",
  },
  {
    key: "sync_chat_history",
    label: "零点击同步状态",
    description: "仅拉取沟通列表、未读摘要与约面信号，不点开会话、保留未读红点。",
  },
];

export function getFlowModeLabel(mode: FlowMode): string {
  return FLOW_MODE_OPTIONS.find((option) => option.key === mode)?.label ?? "自动投递";
}

/**
 * 「待你处理」磁贴的外观。
 * 0 条时保持安静灰，有待接手会话时立刻转成醒目红色提示。
 */
export function describePendingReview(
  count: number,
): Pick<StatTile, "value" | "subtitle" | "color" | "bg"> {
  const urgent = count > 0;
  return {
    value: `${count}`,
    subtitle: urgent ? "点击查看并接手" : "暂无待接手会话",
    color: urgent ? "#ef4444" : "#64748b",
    bg: urgent ? "rgba(239,68,68,0.1)" : "rgba(148,163,184,0.1)",
  };
}

export function getTaskProfileLabel(
  task: Pick<JobTaskInfo, "mode" | "profile_id" | "profile_name">,
): string {
  if ((task.mode === "reply_unread" || task.mode === "polling_reply") && !task.profile_id) {
    return "按会话方案自动路由";
  }
  if (task.mode === "sync_chat_history" && !task.profile_id) return "不使用求职方案";
  return task.profile_name || "默认求职方案";
}

const TASK_STATE_ORDER: Record<JobTaskInfo["status"], number> = {
  running: 0,
  starting: 0,
  paused_for_auth: 0,
  stopping: 0,
  queued: 1,
  failed: 2,
  cancelled: 2,
  succeeded: 2,
};

export const PLATFORM_ORDER: PlatformKind[] = ["boss", "liepin", "51job"];

export function sortTasksForQueue(tasks: JobTaskInfo[]): JobTaskInfo[] {
  return [...tasks].sort((left, right) => {
    const stateOrder = TASK_STATE_ORDER[left.status] - TASK_STATE_ORDER[right.status];
    if (stateOrder !== 0) return stateOrder;
    if (left.status === "queued" && right.status === "queued") {
      return left.created_at.localeCompare(right.created_at);
    }
    return right.created_at.localeCompare(left.created_at);
  });
}

export function sortTasksNewestFirst(tasks: JobTaskInfo[]): JobTaskInfo[] {
  return [...tasks].sort((left, right) => right.created_at.localeCompare(left.created_at));
}

export function filterTasksByPlatform(tasks: JobTaskInfo[], filter: QueueFilter): JobTaskInfo[] {
  return filter === "all" ? tasks : tasks.filter((task) => task.platform === filter);
}

export function taskStateLabel(status: JobTaskInfo["status"]): string {
  return {
    queued: "排队中",
    starting: "启动中",
    running: "运行中",
    paused_for_auth: "登录已失效",
    stopping: "停止中",
    succeeded: "已完成",
    failed: "失败",
    cancelled: "已取消",
  }[status];
}

export function taskStateColor(status: JobTaskInfo["status"]): string {
  return {
    queued: "default",
    starting: "processing",
    running: "processing",
    paused_for_auth: "warning",
    stopping: "warning",
    succeeded: "success",
    failed: "error",
    cancelled: "default",
  }[status];
}

export function formatLocalDateYmd(date: Date = new Date()): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

export function findPlatformSyncMeta(
  list: PlatformSyncMeta[],
  platform: PlatformKind,
): PlatformSyncMeta | null {
  return list.find((meta) => isSameJobPlatform(meta.platform, platform)) ?? null;
}

export function resolvePlatformQuotaStatus(
  meta: PlatformSyncMeta | null | undefined,
  now: Date = new Date(),
): { kind: "daily_cap" | "cooldown"; label: string } | null {
  if (!meta) return null;
  if (meta.daily_cap_hit_date && meta.daily_cap_hit_date === formatLocalDateYmd(now)) {
    return { kind: "daily_cap", label: "已达平台今日上限" };
  }
  if (
    typeof meta.cooldown_until_ms === "number" &&
    Number.isFinite(meta.cooldown_until_ms) &&
    meta.cooldown_until_ms > now.getTime()
  ) {
    const until = new Date(meta.cooldown_until_ms);
    const hh = String(until.getHours()).padStart(2, "0");
    const mm = String(until.getMinutes()).padStart(2, "0");
    return { kind: "cooldown", label: `风控冷却至 ${hh}:${mm}` };
  }
  return null;
}

export function describePeriodicBlocker(
  config: Pick<PeriodicDeliveryConfig, "interval_minutes" | "window_enabled" | "windows">,
): string | null {
  if (config.interval_minutes <= 0) return "投递间隔必须大于 0 分钟";
  if (config.window_enabled && config.windows.length === 0) {
    return "投递时段一格都没选，任务不会投递";
  }
  return null;
}

export function describeReplyActiveHours(
  polling: Pick<ReplyPollingConfig, "active_hours_enabled" | "active_start_hour" | "active_end_hour">,
): string {
  if (!polling.active_hours_enabled || polling.active_start_hour === polling.active_end_hour) {
    return "全天回复";
  }
  return `只在 ${polling.active_start_hour}:00 - ${polling.active_end_hour}:00 之间回复`;
}

export function requestStopJobTask(taskId: string): Promise<CommandResult<void>> {
  return invoke<CommandResult<void>>("stop_job_task", { taskId });
}

export function requestResumeAuthPausedTask(taskId: string): Promise<CommandResult<JobTaskInfo>> {
  return invoke<CommandResult<JobTaskInfo>>("resume_auth_paused_task", { taskId });
}

const VALID_MODES_BY_PLATFORM: Record<PlatformKind, readonly FlowMode[]> = {
  boss: [
    "job_hunting",
    "periodic_job_hunting",
    "reply_unread",
    "polling_reply",
    "sync_chat_history",
  ],
  liepin: [
    "job_hunting",
    "periodic_job_hunting",
    "reply_unread",
    "polling_reply",
    "sync_chat_history",
  ],
  "51job": ["job_hunting", "periodic_job_hunting", "sync_chat_history"],
};

export function getRememberedModeKey(platform: PlatformKind): string {
  return `offerflow_default_mode_${platform}`;
}

export function loadRememberedMode(platform: PlatformKind): FlowMode {
  try {
    const raw = window.localStorage.getItem(getRememberedModeKey(platform)) as FlowMode | null;
    if (raw && VALID_MODES_BY_PLATFORM[platform].includes(raw)) {
      return raw;
    }
  } catch {
    // ignore storage access issues
  }
  return "job_hunting";
}

export function saveRememberedMode(platform: PlatformKind, mode: FlowMode): void {
  if (!VALID_MODES_BY_PLATFORM[platform].includes(mode)) return;
  try {
    window.localStorage.setItem(getRememberedModeKey(platform), mode);
  } catch {
    // ignore storage access issues
  }
}

export interface PlatformTabStatus {
  tone: "running" | "warn" | "unread" | "idle";
  label: string;
}

export function describePlatformTabStatus(
  platform: PlatformKind,
  tasks: JobTaskInfo[],
  todayCounts: TodayGreetCounts,
  dailyLimit: number,
  jobs: JobListItem[],
  syncMetaList: PlatformSyncMeta[] = [],
  now: Date = new Date(),
): PlatformTabStatus {
  const todayUsed =
    platform === "boss"
      ? todayCounts.boss
      : platform === "liepin"
        ? todayCounts.liepin
        : todayCounts.job51;
  const activeTask = getActiveTaskForPlatform(tasks, platform);
  if (activeTask) {
    if (activeTask.status === "paused_for_auth") {
      return { tone: "warn", label: "登录已失效" };
    }
    const counter =
      activeTask.progress && activeTask.progress.round_budget > 0
        ? `${activeTask.progress.greeted}/${activeTask.progress.round_budget}`
        : dailyLimit > 0
          ? `${todayUsed}/${dailyLimit}`
          : `${todayUsed}`;
    if (activeTask.status === "queued") {
      return { tone: "idle", label: `排队中 · ${counter}` };
    }
    return { tone: "running", label: `运行中 · ${counter}` };
  }

  const syncMeta = findPlatformSyncMeta(syncMetaList, platform);
  const quotaStatus = resolvePlatformQuotaStatus(syncMeta, now);
  if (quotaStatus?.kind === "daily_cap") {
    return { tone: "warn", label: "今日达上限" };
  }
  if (quotaStatus?.kind === "cooldown") {
    return { tone: "warn", label: "冷却中" };
  }
  if (syncMeta?.last_error?.trim()) {
    return { tone: "warn", label: "同步异常" };
  }

  const unread = jobs.reduce((sum, job) => {
    if (getJobPlatform(job) !== platform) return sum;
    return sum + (job.unread_count ?? 0);
  }, 0);
  const quotaText = dailyLimit > 0 ? `今日 ${todayUsed}/${dailyLimit}` : `今日 ${todayUsed}`;
  if (unread > 0) {
    return { tone: "unread", label: `${quotaText} · ${unread} 未读` };
  }
  return { tone: "idle", label: quotaText };
}

export interface ProgressSkipChip {
  key: string;
  label: string;
  count: number;
  actionable: boolean;
}

export function buildProgressSkipChips(progress: TaskProgress): ProgressSkipChip[] {
  const entries: ProgressSkipChip[] = [
    { key: "salary", label: "薪资", count: progress.skip_salary, actionable: true },
    { key: "keyword", label: "排除词", count: progress.skip_keyword, actionable: true },
    { key: "company", label: "公司限制", count: progress.skip_company, actionable: true },
    {
      key: "outsourcing",
      label: "外包",
      count: progress.skip_outsourcing ?? 0,
      actionable: true,
    },
    { key: "inactive", label: "不活跃", count: progress.skip_inactive, actionable: true },
    { key: "headhunter", label: "猎头", count: progress.skip_headhunter, actionable: true },
    { key: "ai", label: "AI", count: progress.skip_ai, actionable: true },
    { key: "existing", label: "已沟通", count: progress.skip_existing, actionable: false },
  ];
  return entries.filter((entry) => entry.count > 0);
}

export function resolveSkipChipTarget(
  key: string,
): { group: ConfigGroup; mode: ConfigViewMode; jobFilterTab: JobFilterTab } | null {
  switch (key) {
    case "salary":
    case "salary_span":
    case "company":
    case "company_cap":
    case "company_cooldown":
    case "cross_platform_dup":
    case "outsourcing":
      return { group: "job", mode: "advanced", jobFilterTab: "guard" };
    case "keyword":
    case "blacklist":
      return { group: "job", mode: "advanced", jobFilterTab: "basic" };
    case "inactive":
    case "headhunter":
    case "ai":
      return { group: "job", mode: "advanced", jobFilterTab: "platform" };
    case "greet_skip":
      return { group: "greet", mode: "advanced", jobFilterTab: "basic" };
    default:
      return null;
  }
}

export function formatNextInterviewHint(
  jobs: JobListItem[],
  now: Date = new Date(),
): string | null {
  const next = findNextUpcomingInterview(jobs, now, { maxDaysMs: Infinity });
  if (!next) return null;

  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfTarget = new Date(
    next.date.getFullYear(),
    next.date.getMonth(),
    next.date.getDate(),
  ).getTime();
  const dayDiff = Math.round((startOfTarget - startOfToday) / 86_400_000);
  const mm = String(next.date.getMonth() + 1).padStart(2, "0");
  const dd = String(next.date.getDate()).padStart(2, "0");
  const dayLabel =
    dayDiff === 0
      ? "今天"
      : dayDiff === 1
        ? "明天"
        : dayDiff === 2
          ? "后天"
          : `${mm}-${dd}`;
  const hh = String(next.date.getHours()).padStart(2, "0");
  const min = String(next.date.getMinutes()).padStart(2, "0");
  const roundSuffix = next.roundLabel ? ` · ${next.roundLabel}` : "";
  return `下一场 · ${dayLabel} ${hh}:${min}${roundSuffix}`;
}

export function areTodayGreetCountsEqual(
  prev: TodayGreetCounts,
  next: TodayGreetCounts,
): boolean {
  return (
    prev.boss === next.boss &&
    prev.liepin === next.liepin &&
    prev.job51 === next.job51
  );
}

export function areLlmUsageSummariesEqual(
  prev: LlmUsageSummary | null,
  next: LlmUsageSummary,
): boolean {
  if (!prev) return false;
  return (
    prev.days === next.days &&
    prev.total_calls === next.total_calls &&
    prev.total_tokens === next.total_tokens &&
    prev.total_cost_cny === next.total_cost_cny &&
    prev.today_tokens === next.today_tokens &&
    prev.today_cost_cny === next.today_cost_cny &&
    prev.daily_budget_cny === next.daily_budget_cny &&
    prev.budget_exceeded === next.budget_exceeded
  );
}
