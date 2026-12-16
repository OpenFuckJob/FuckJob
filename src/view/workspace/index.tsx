import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Drawer,
  Image,
  Modal,
  Radio,
  Select,
  Segmented,
  Space,
  Steps,
  Tag,
  Typography,
  message,
} from "antd";
import {
  FileSearchOutlined,
  HistoryOutlined,
  LoadingOutlined,
  SettingOutlined,
  UndoOutlined,
  WarningOutlined,
} from "@ant-design/icons";
import {
  IconBellAlert,
  IconBrowserCheck,
  IconCalendarSpark,
  IconClockRepeat,
  IconPlaySolid,
  IconRefreshSync,
  IconReplyPulse,
  IconResumeDoc,
  IconShieldCheck,
  IconSliders,
  IconTarget,
  OfferFlowLogo,
  PlatformBadgeIcon,
} from "../../components/icons";
import { invoke } from "@tauri-apps/api/core";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type {
  EnvCheckResult,
  EnvCheckStep,
  EnvCheckStatus,
  EnvironmentCheckPhase,
  EnvironmentCheckState,
  FlowMode,
  JobTaskInfo,
  JobTaskOverview,
  PlatformKind,
  ReadinessReport,
  TaskProgress,
  TodayGreetCounts,
} from "../../types/rpa";
import {
  buildPeriodicPlan,
  countJobTasks,
  countPausedAuthTasks,
  createInitialEnvironmentStates,
  describePeriodicDelivery,
  describePeriodicPlan,
  getActiveTaskForPlatform,
  isActiveJobTask,
} from "../../types/rpa";
import type { PeriodicPlan } from "../../types/rpa";
import type {
  JobListItem,
  JobPipelineStage,
  PlatformSyncMeta,
} from "../../types/job-detail";
import {
  formatCny,
  formatTokenCount,
  type LlmUsageSummary,
} from "../../types/audit";
import { useJobDataRefresh } from "../../hooks/useJobDataRefresh";
import { useManualReview } from "../../hooks/useManualReview";
import {
  DEFAULT_MAX_GREETS_PER_DAY,
  getDefaultJobProfile,
  getJobProfiles,
  getPeriodicDeliveryConfig,
  getReplyPollingConfig,
  isLlmActive,
  isSamePeriodicDelivery,
  type AppRuntimeConfig,
  type ConfigGroup,
  type GreetConfig,
  type PeriodicDeliveryConfig,
  type ReplyPollingConfig,
} from "../../types/app-config";
import type { ConfigViewMode, JobFilterTab } from "../config";
import type { QuickFilter } from "../job-data";
import { useCityLabels } from "../../lib/city-catalog";
import { isSilentFollowUpCandidate } from "../../lib/follow-up";
import { findNextUpcomingInterview } from "../../lib/ics";
import { describeSafetySummary } from "../../lib/safety-presets";
import { ErrorBoundary } from "../../components/ErrorBoundary";
import WorkspaceLogPanel, {
  filterLogLines,
  filterTaskLogContent,
  parseLogLineLevel,
  type LogLineLevel,
} from "./WorkspaceLogPanel";
import "./style.css";

export {
  WorkspaceLogPanel,
  filterLogLines,
  filterTaskLogContent,
  parseLogLineLevel,
  type LogLineLevel,
};

const LazyManualReviewDrawer = lazy(() => import("./manual-review-drawer"));
const LazyDecisionAuditDrawer = lazy(() => import("./DecisionAuditDrawer"));
const LazyTaskHistoryDrawer = lazy(() => import("./TaskHistoryDrawer"));
const LazyPeriodicDeliverySection = lazy(() => import("../config/PeriodicDeliverySection"));

type CheckPhase = EnvironmentCheckPhase;

interface StepInfo {
  title: string;
  status: EnvCheckStep;
}

type PlatformEnvState = EnvironmentCheckState;

type QueueFilter = "all" | PlatformKind;

interface PlatformMeta {
  label: string;
  shortLabel: string;
  accent: string;
  supportsChat: boolean;
}

interface FlowModeOption {
  key: FlowMode;
  label: string;
  description: string;
}

const ENV_STEPS: StepInfo[] = [
  { title: "浏览器环境", status: "browser" },
  { title: "登录状态", status: "platform_login" },
  { title: "检查完成", status: "completed" },
];

function getStepIndex(current: EnvCheckStep): number {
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

export function resolveWorkspaceEffectiveStage(job: JobListItem): JobPipelineStage {
  if (job.effective_stage) return job.effective_stage;
  if (job.pipeline_stage) return job.pipeline_stage;
  if (job.communication_status === "rejected") return "rejected";
  if (job.communication_status === "interview_invited") return "interview_scheduled";
  if (job.communication_status === "replied" || job.is_reply || (job.unread_count ?? 0) > 0) {
    return "replied";
  }
  if (job.is_send_resume) return "applied";
  return "pending";
}

const PLATFORM_META: Record<PlatformKind, PlatformMeta> = {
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

const FLOW_MODE_OPTIONS: FlowModeOption[] = [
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

function getFlowModeLabel(mode: FlowMode): string {
  return FLOW_MODE_OPTIONS.find((option) => option.key === mode)?.label ?? "自动投递";
}

interface StatTile {
  label: string;
  value: string;
  subtitle?: string;
  color: string;
  bg: string;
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

const PLATFORM_ORDER: PlatformKind[] = ["boss", "liepin", "51job"];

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

function taskStateLabel(status: JobTaskInfo["status"]): string {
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

function taskStateColor(status: JobTaskInfo["status"]): string {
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
  return (
    list.find(
      (meta) =>
        meta.platform === platform ||
        (platform === "51job" && meta.platform === "job51"),
    ) ?? null
  );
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

function resolveJobPlatformKind(job: Pick<JobListItem, "id" | "platform">): PlatformKind {
  if (job.platform === "51job" || job.id.startsWith("51job:")) return "51job";
  if (job.platform === "liepin" || job.id.startsWith("liepin:")) return "liepin";
  return "boss";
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
    if (resolveJobPlatformKind(job) !== platform) return sum;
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

function areTodayGreetCountsEqual(
  prev: TodayGreetCounts,
  next: TodayGreetCounts,
): boolean {
  return (
    prev.boss === next.boss &&
    prev.liepin === next.liepin &&
    prev.job51 === next.job51
  );
}

function areLlmUsageSummariesEqual(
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

/* ────────── Component ────────── */

export interface WorkspacePageProps {
  config: AppRuntimeConfig;
  platform?: PlatformKind;
  onPlatformChange?: (platform: PlatformKind) => void;
  activeProfileId?: string;
  onSelectProfile?: (profileId: string) => void;
  environmentStates?: Record<PlatformKind, EnvironmentCheckState>;
  onEnvironmentStateChange?: (
    platform: PlatformKind,
    updater:
      | EnvironmentCheckState
      | ((prev: EnvironmentCheckState) => EnvironmentCheckState),
  ) => void;
  onNavigate?: (tab: "job-data") => void;
  onOpenInsights?: () => void;
  onOpenQuickFilter?: (filter: QuickFilter) => void;
  onOpenConfig?: (
    group: ConfigGroup,
    mode?: ConfigViewMode,
    options?: { jobFilterTab?: JobFilterTab },
  ) => void;
  onOpenConversation?: (jobId: string) => void;
  pendingReviewCount?: number;
  onOpenManualReview?: () => void;
  onBlacklistCompany?: (
    companyName: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  onAddExcludeKeyword?: (
    keyword: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  externalTasks?: JobTaskInfo[];
  onRefreshExternalTasks?: () => Promise<void>;
  externalJobs?: JobListItem[];
  externalSyncMetaList?: PlatformSyncMeta[];
  onRefreshExternalJobs?: () => Promise<void>;
  isPollingActive?: boolean;
}

const WorkspacePage = ({
  config,
  platform: externalPlatform,
  onPlatformChange,
  activeProfileId: externalActiveProfileId,
  onSelectProfile,
  environmentStates: externalEnvironmentStates,
  onEnvironmentStateChange,
  onNavigate,
  onOpenInsights,
  onOpenQuickFilter,
  onOpenConfig,
  onOpenConversation,
  pendingReviewCount: externalPendingReviewCount,
  onOpenManualReview,
  onBlacklistCompany,
  onAddExcludeKeyword,
  externalTasks,
  onRefreshExternalTasks,
  externalJobs,
  externalSyncMetaList,
  onRefreshExternalJobs,
  isPollingActive,
}: WorkspacePageProps) => {
  const [localEnvironmentStates, setLocalEnvironmentStates] = useState<
    Record<PlatformKind, PlatformEnvState>
  >(createInitialEnvironmentStates);
  const environmentStates = externalEnvironmentStates ?? localEnvironmentStates;
  const updateEnvironmentState = useCallback(
    (
      targetPlatform: PlatformKind,
      updater: PlatformEnvState | ((prev: PlatformEnvState) => PlatformEnvState),
    ) => {
      if (onEnvironmentStateChange) {
        onEnvironmentStateChange(targetPlatform, updater);
        return;
      }
      setLocalEnvironmentStates((current) => ({
        ...current,
        [targetPlatform]:
          typeof updater === "function" ? updater(current[targetPlatform]) : updater,
      }));
    },
    [onEnvironmentStateChange],
  );
  const usesExternalTasks = externalTasks !== undefined;
  const [localTasks, setLocalTasks] = useState<JobTaskInfo[]>([]);
  const tasks = usesExternalTasks ? externalTasks : localTasks;
  const [startModalOpen, setStartModalOpen] = useState(false);
  const [selectedMode, setSelectedMode] = useState<FlowMode>("job_hunting");
  const [rememberedModes, setRememberedModes] = useState<Record<PlatformKind, FlowMode>>(() => ({
    boss: loadRememberedMode("boss"),
    liepin: loadRememberedMode("liepin"),
    "51job": loadRememberedMode("51job"),
  }));
  const [periodicDraft, setPeriodicDraft] = useState<PeriodicDeliveryConfig>(() =>
    getPeriodicDeliveryConfig(config),
  );
  const [paramsDrawerOpen, setParamsDrawerOpen] = useState(false);
  const [paramsDrawerMounted, setParamsDrawerMounted] = useState(false);
  const [localSelectedProfileId, setLocalSelectedProfileId] = useState<string>(
    () => getDefaultJobProfile(config).id,
  );
  const selectedProfileId = externalActiveProfileId ?? localSelectedProfileId;
  const setSelectedProfileId = onSelectProfile ?? setLocalSelectedProfileId;
  const [periodicProfileIds, setPeriodicProfileIds] = useState<string[]>(() => [
    getDefaultJobProfile(config).id,
  ]);
  const [localPlatform, setLocalPlatform] = useState<PlatformKind>("boss");
  const platform = externalPlatform ?? localPlatform;
  const setPlatform = onPlatformChange ?? setLocalPlatform;
  const [proactiveReadiness, setProactiveReadiness] = useState<ReadinessReport | null>(null);
  const [reviewDrawerOpen, setReviewDrawerOpen] = useState(false);
  const [auditDrawerOpen, setAuditDrawerOpen] = useState(false);
  const [auditDrawerMounted, setAuditDrawerMounted] = useState(false);
  const [historyDrawerOpen, setHistoryDrawerOpen] = useState(false);
  const [historyDrawerMounted, setHistoryDrawerMounted] = useState(false);
  const [auditInitialPlatform, setAuditInitialPlatform] = useState<PlatformKind | "all">("all");
  const [auditInitialCategory, setAuditInitialCategory] = useState<string>("all");
  const [auditProfileId, setAuditProfileId] = useState<string | null>(null);
  const [llmUsage, setLlmUsage] = useState<LlmUsageSummary | null>(null);
  const [messageApi, contextHolder] = message.useMessage();
  const usesExternalReview = onOpenManualReview !== undefined;
  const manualReview = useManualReview(!usesExternalReview, messageApi);
  const [modalPlatform, setModalPlatform] = useState<PlatformKind>("boss");
  const [pendingStartPlatforms, setPendingStartPlatforms] = useState<
    Partial<Record<PlatformKind, boolean>>
  >({});
  const [resumingTaskIds, setResumingTaskIds] = useState<Record<string, boolean>>({});
  const [clearingGuardPlatform, setClearingGuardPlatform] = useState<PlatformKind | null>(null);
  const [readinessRefreshSeq, setReadinessRefreshSeq] = useState(0);
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [queueFilter, setQueueFilter] = useState<QueueFilter>("all");
  const usesExternalJobs = externalJobs !== undefined;
  const usesExternalSyncMeta = externalSyncMetaList !== undefined;
  const [localJobs, setLocalJobs] = useState<JobListItem[]>([]);
  const jobs = usesExternalJobs ? externalJobs : localJobs;
  const [todayCounts, setTodayCounts] = useState<TodayGreetCounts>({
    boss: 0,
    liepin: 0,
    job51: 0,
  });
  const [localSyncMetaList, setLocalSyncMetaList] = useState<PlatformSyncMeta[]>([]);
  const syncMetaList = usesExternalSyncMeta ? externalSyncMetaList : localSyncMetaList;
  const [readinessReport, setReadinessReport] = useState<ReadinessReport | null>(null);
  const [readinessLoading, setReadinessLoading] = useState(false);
  const [logCollapsed, setLogCollapsed] = useState(true);
  const previousActiveTaskIdsRef = useRef<Set<string>>(new Set());
  const taskRefreshPromiseRef = useRef<Promise<void> | null>(null);

  const availableProfiles = useMemo(
    () => getJobProfiles(config).filter((profile) => !profile.archived),
    [config],
  );
  const activeProfile = useMemo(
    () =>
      availableProfiles.find((profile) => profile.id === selectedProfileId) ??
      getDefaultJobProfile(config),
    [availableProfiles, config, selectedProfileId],
  );
  const effectivePeriodicProfileIds = useMemo(() => {
    const availableProfileIdSet = new Set(availableProfiles.map((profile) => profile.id));
    return periodicProfileIds.filter((id) => availableProfileIdSet.has(id));
  }, [availableProfiles, periodicProfileIds]);
  const effectivePeriodicPrimaryProfileId = effectivePeriodicProfileIds[0] ?? activeProfile.id;

  const loadJobs = useCallback(async () => {
    try {
      const [jobsResult, countsResult, syncResult, usageResult] = await Promise.all([
        usesExternalJobs
          ? Promise.resolve(null)
          : invoke<CommandResult<JobListItem[]>>("job_list_with_status"),
        invoke<CommandResult<TodayGreetCounts>>("job_today_greet_counts").catch(() => null),
        usesExternalSyncMeta
          ? Promise.resolve(null)
          : invoke<CommandResult<PlatformSyncMeta[]>>("job_sync_status").catch(() => null),
        invoke<CommandResult<LlmUsageSummary>>("get_llm_usage_summary", { days: 7 }).catch(
          () => null,
        ),
      ]);
      if (jobsResult?.success && jobsResult.data) {
        setLocalJobs(jobsResult.data);
      }
      if (countsResult?.success && countsResult.data) {
        const nextCounts = countsResult.data;
        setTodayCounts((prev) =>
          areTodayGreetCountsEqual(prev, nextCounts) ? prev : nextCounts,
        );
      }
      if (syncResult?.success && syncResult.data) {
        setLocalSyncMetaList(syncResult.data);
      }
      if (
        usageResult?.success &&
        usageResult.data &&
        typeof usageResult.data.today_cost_cny === "number"
      ) {
        const nextUsage = usageResult.data;
        setLlmUsage((prev) =>
          areLlmUsageSummariesEqual(prev, nextUsage) ? prev : nextUsage,
        );
      }
    } catch {
      // ignore
    }
  }, [usesExternalJobs, usesExternalSyncMeta]);

  const openAuditDrawer = useCallback(
    (
      targetPlatform: PlatformKind | "all" = "all",
      targetCategory = "all",
      profileId?: string | null,
    ) => {
      setAuditInitialPlatform(targetPlatform);
      setAuditInitialCategory(targetCategory);
      setAuditProfileId(profileId ?? null);
      setAuditDrawerMounted(true);
      setAuditDrawerOpen(true);
    },
    [],
  );

  const openHistoryDrawer = useCallback(() => {
    setHistoryDrawerMounted(true);
    setHistoryDrawerOpen(true);
  }, []);

  const handleAdjustAuditRule = useCallback(
    (category: string) => {
      if (!onOpenConfig) return;
      if (
        auditProfileId &&
        getJobProfiles(config).some((profile) => profile.id === auditProfileId)
      ) {
        setSelectedProfileId(auditProfileId);
      }
      const target = resolveSkipChipTarget(category) ?? {
        group: "job" as ConfigGroup,
        mode: "advanced" as ConfigViewMode,
        jobFilterTab: "guard" as JobFilterTab,
      };
      setAuditDrawerOpen(false);
      onOpenConfig(target.group, target.mode, {
        jobFilterTab: target.jobFilterTab,
      });
    },
    [auditProfileId, config, onOpenConfig, setSelectedProfileId],
  );

  const hasActiveLocalTask = tasks.some(
    (task) => isActiveJobTask(task) && task.status !== "paused_for_auth",
  );
  useJobDataRefresh(loadJobs, (isPollingActive ?? hasActiveLocalTask) ? 3000 : 20000);

  useEffect(() => {
    const nextActiveIds = new Set(
      tasks.filter(isActiveJobTask).map((task) => task.task_id),
    );
    const taskFinished = [...previousActiveTaskIdsRef.current].some(
      (taskId) => !nextActiveIds.has(taskId),
    );
    previousActiveTaskIdsRef.current = nextActiveIds;
    if (taskFinished) {
      void loadJobs();
    }
  }, [loadJobs, tasks]);

  const refreshSyncStatus = useCallback(async () => {
    if (usesExternalSyncMeta) {
      await onRefreshExternalJobs?.();
      return;
    }
    try {
      const syncResult = await invoke<CommandResult<PlatformSyncMeta[]>>("job_sync_status");
      if (syncResult?.success && syncResult.data) {
        setLocalSyncMetaList(syncResult.data);
      }
    } catch {
      // ignore transient errors
    }
  }, [onRefreshExternalJobs, usesExternalSyncMeta]);

  const refreshTaskStatus = useCallback((): Promise<void> => {
    if (taskRefreshPromiseRef.current) return taskRefreshPromiseRef.current;

    const request = (async () => {
      try {
        if (usesExternalTasks) {
          await Promise.all([
            onRefreshExternalTasks ? onRefreshExternalTasks() : Promise.resolve(),
            usesExternalSyncMeta ? Promise.resolve() : refreshSyncStatus(),
          ]);
          return;
        }
        const [result, syncResult] = await Promise.all([
          invoke<CommandResult<JobTaskOverview>>("get_job_task_status"),
          usesExternalSyncMeta
            ? Promise.resolve(null)
            : invoke<CommandResult<PlatformSyncMeta[]>>("job_sync_status").catch(() => null),
        ]);
        if (syncResult?.success && syncResult.data) {
          setLocalSyncMetaList(syncResult.data);
        }
        if (result.success && result.data) {
          setLocalTasks(result.data.tasks);
        }
      } catch {
        // ignore transient errors
      }
    })();

    taskRefreshPromiseRef.current = request;
    void request.then(() => {
      if (taskRefreshPromiseRef.current === request) {
        taskRefreshPromiseRef.current = null;
      }
    });
    return request;
  }, [onRefreshExternalTasks, refreshSyncStatus, usesExternalSyncMeta, usesExternalTasks]);

  useEffect(() => {
    void loadJobs();
  }, [loadJobs]);

  useEffect(() => {
    if (usesExternalTasks && usesExternalSyncMeta) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clearTimer = () => {
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
    };
    if (usesExternalTasks) {
      const pollSync = async () => {
        if (disposed || document.hidden) return;
        await refreshSyncStatus();
        if (!disposed && !document.hidden) {
          timer = setTimeout(() => void pollSync(), 4000);
        }
      };
      const handleVisibility = () => {
        if (document.hidden) {
          clearTimer();
        } else {
          clearTimer();
          void pollSync();
        }
      };
      if (!document.hidden) {
        timer = setTimeout(() => void pollSync(), 4000);
      }
      document.addEventListener("visibilitychange", handleVisibility);
      return () => {
        disposed = true;
        clearTimer();
        document.removeEventListener("visibilitychange", handleVisibility);
      };
    }
    const poll = async () => {
      if (disposed || document.hidden) return;
      await refreshTaskStatus();
      if (!disposed && !document.hidden) {
        timer = setTimeout(() => void poll(), 2000);
      }
    };
    const handleVisibility = () => {
      if (document.hidden) {
        clearTimer();
      } else {
        clearTimer();
        void poll();
      }
    };
    if (!document.hidden) {
      void poll();
    }
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      disposed = true;
      clearTimer();
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, [refreshSyncStatus, refreshTaskStatus, usesExternalSyncMeta, usesExternalTasks]);

  const currentRememberedMode = rememberedModes[platform];
  const readinessConfigKey = useMemo(() => {
    const allProfiles = getJobProfiles(config);
    const activeGreet = activeProfile.greet_config;
    return JSON.stringify({
      browser_exe: config.browser_config.chrome_exe_path ?? "",
      browser_dir: config.browser_config.user_data_dir ?? "",
      llm_configured: config.llm_config !== null,
      llm_active: isLlmActive(config),
      query: activeProfile.job_filter_config.query?.trim() ?? "",
      semantic_enabled: activeProfile.job_filter_config.enable_semantic_filter,
      semantic_intent_ready: Boolean(
        activeProfile.job_filter_config.semantic_filter_intent?.trim(),
      ),
      resume_ready: Boolean(activeProfile.resume_config.resume_content?.trim()),
      greet_enable_llm: activeGreet.enable_llm,
      greet_has_prompt: Boolean(activeGreet.reply_prompt?.trim()),
      greet_template: activeGreet.default_template.map((resource) => ({
        t: resource.resource_type,
        e: resource.enabled !== false,
        ok: resource.content.trim().length > 0,
      })),
      greet_variants: (activeGreet.variants ?? []).map((variant) => ({
        e: variant.enabled,
        p: Boolean(variant.reply_prompt?.trim()),
        t: Boolean(variant.template_text?.trim()),
      })),
      replays: allProfiles.map((profile) => ({
        id: profile.id,
        enable_llm: profile.replay_config.enable_llm,
        enable_template_reply: profile.replay_config.enable_template_reply,
        has_prompt: Boolean(profile.replay_config.reply_prompt?.trim()),
        has_sendable_template: profile.replay_config.templates.some((tpl) =>
          tpl.content.some((res) => res.content.trim().length > 0),
        ),
      })),
    });
  }, [activeProfile, config]);

  useEffect(() => {
    let stale = false;
    const needsProfile =
      currentRememberedMode === "job_hunting" ||
      currentRememberedMode === "periodic_job_hunting";
    void invoke<CommandResult<ReadinessReport>>("get_readiness_report", {
      platform,
      mode: currentRememberedMode,
      profileId: needsProfile ? activeProfile.id : undefined,
    })
      .then((result) => {
        if (!stale && result.success && result.data) {
          setProactiveReadiness(result.data);
        }
      })
      .catch(() => {
        if (!stale) setProactiveReadiness(null);
      });
    return () => {
      stale = true;
    };
  }, [activeProfile.id, currentRememberedMode, platform, readinessConfigKey, readinessRefreshSeq]);

  useEffect(() => {
    if (!startModalOpen) {
      setReadinessReport(null);
      return;
    }
    let stale = false;
    setReadinessLoading(true);
    const needsProfile =
      selectedMode === "job_hunting" || selectedMode === "periodic_job_hunting";
    const readinessProfileId =
      selectedMode === "periodic_job_hunting"
        ? effectivePeriodicPrimaryProfileId
        : activeProfile.id;
    void invoke<CommandResult<ReadinessReport>>("get_readiness_report", {
      platform: modalPlatform,
      mode: selectedMode,
      profileId: needsProfile ? readinessProfileId : undefined,
    })
      .then((result) => {
        if (!stale && result.success && result.data) {
          setReadinessReport(result.data);
        }
      })
      .catch(() => {
        if (!stale) setReadinessReport(null);
      })
      .finally(() => {
        if (!stale) setReadinessLoading(false);
      });
    return () => {
      stale = true;
    };
  }, [
    activeProfile.id,
    effectivePeriodicPrimaryProfileId,
    modalPlatform,
    selectedMode,
    startModalOpen,
  ]);

  const handleCheckEnv = useCallback(
    async (targetPlatform: PlatformKind) => {
      updateEnvironmentState(targetPlatform, { phase: "checking", result: null, message: "" });
      try {
        const result = await invoke<CommandResult<EnvCheckResult>>("check_env", {
          platform: targetPlatform,
        });
        if (!result.success || result.data === null) {
          const errorMessage = commandErrorMessage(result.error, "环境检查失败");
          updateEnvironmentState(targetPlatform, {
            phase: "done",
            result: null,
            message: errorMessage,
          });
          messageApi.error(errorMessage);
          return;
        }
        updateEnvironmentState(targetPlatform, {
          phase: "done",
          result: result.data,
          message: "",
        });
        if (result.data.status === "completed") {
          messageApi.success(`${PLATFORM_META[targetPlatform].label} 登录与浏览器已就绪`);
        }
      } catch (error: unknown) {
        const msg = error instanceof Error ? error.message : "环境检查异常";
        updateEnvironmentState(targetPlatform, { phase: "done", result: null, message: msg });
        messageApi.error(msg);
      }
    },
    [messageApi, updateEnvironmentState],
  );

  const handleRpaFlow = useCallback(
    async (
      startedPlatform: PlatformKind,
      mode: FlowMode,
      plan?: PeriodicPlan,
      profileId?: string,
    ) => {
      setPendingStartPlatforms((current) => ({
        ...current,
        [startedPlatform]: true,
      }));
      try {
        const result = await invoke<CommandResult<JobTaskInfo>>("start_job_task", {
          platform: startedPlatform,
          mode,
          plan: mode === "periodic_job_hunting" ? plan : undefined,
          profileId:
            mode === "job_hunting" || mode === "periodic_job_hunting" ? profileId : undefined,
        });
        if (!result.success || !result.data) {
          messageApi.error(commandErrorMessage(result.error, "启动失败"));
          return;
        }
        saveRememberedMode(startedPlatform, mode);
        setRememberedModes((current) => ({ ...current, [startedPlatform]: mode }));
        await refreshTaskStatus();
        messageApi.success(
          `${PLATFORM_META[startedPlatform].label} ${getFlowModeLabel(mode)}已开始运行`,
        );
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "启动失败");
      } finally {
        setPendingStartPlatforms((current) => ({
          ...current,
          [startedPlatform]: false,
        }));
      }
    },
    [messageApi, refreshTaskStatus],
  );

  const openStartModal = useCallback(
    (targetPlatform: PlatformKind, defaultMode: FlowMode = "job_hunting") => {
      setModalPlatform(targetPlatform);
      setSelectedMode(defaultMode);
      setPeriodicDraft(getPeriodicDeliveryConfig(config));
      setPeriodicProfileIds([activeProfile.id]);
      setParamsDrawerOpen(false);
      setStartModalOpen(true);
    },
    [activeProfile.id, config],
  );

  const isQuickLaunchReady =
    proactiveReadiness?.ready === true &&
    proactiveReadiness.platform === platform &&
    proactiveReadiness.mode === currentRememberedMode &&
    (currentRememberedMode !== "periodic_job_hunting" ||
      describePeriodicBlocker(getPeriodicDeliveryConfig(config)) === null);

  const handleQuickLaunch = useCallback(async () => {
    if (!isQuickLaunchReady) {
      openStartModal(platform, currentRememberedMode);
      return;
    }
    const mode = currentRememberedMode;
    const periodicCfg = getPeriodicDeliveryConfig(config);
    const plan =
      mode === "periodic_job_hunting"
        ? buildPeriodicPlan(periodicCfg, new Date(), [activeProfile.id])
        : undefined;
    const targetProfileId =
      mode === "job_hunting" || mode === "periodic_job_hunting"
        ? activeProfile.id
        : undefined;
    await handleRpaFlow(platform, mode, plan, targetProfileId);
  }, [
    activeProfile.id,
    config,
    currentRememberedMode,
    handleRpaFlow,
    isQuickLaunchReady,
    openStartModal,
    platform,
  ]);

  const closeParamsDrawer = useCallback(() => setParamsDrawerOpen(false), []);
  const closeStartModal = useCallback(() => {
    setStartModalOpen(false);
    setParamsDrawerOpen(false);
  }, []);

  const handleStartConfirm = useCallback(async () => {
    closeStartModal();
    const rotationProfileIds =
      selectedMode === "periodic_job_hunting"
        ? availableProfiles.length >= 2
          ? effectivePeriodicProfileIds.length > 0
            ? effectivePeriodicProfileIds
            : [activeProfile.id]
          : [activeProfile.id]
        : undefined;
    const targetProfileId =
      selectedMode === "periodic_job_hunting"
        ? rotationProfileIds?.[0] ?? activeProfile.id
        : selectedMode === "job_hunting"
          ? activeProfile.id
          : undefined;
    await handleRpaFlow(
      modalPlatform,
      selectedMode,
      selectedMode === "periodic_job_hunting"
        ? buildPeriodicPlan(periodicDraft, new Date(), rotationProfileIds)
        : undefined,
      targetProfileId,
    );
  }, [
    activeProfile.id,
    availableProfiles.length,
    closeStartModal,
    effectivePeriodicProfileIds,
    handleRpaFlow,
    modalPlatform,
    periodicDraft,
    selectedMode,
  ]);

  const handleStopTask = useCallback(
    async (taskId: string) => {
      try {
        const result = await requestStopJobTask(taskId);
        if (!result.success) {
          messageApi.error(commandErrorMessage(result.error, "停止失败"));
          return;
        }
        await refreshTaskStatus();
        messageApi.success("已发送停止请求");
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "停止失败");
      }
    },
    [messageApi, refreshTaskStatus],
  );

  const handleResumeAuthTask = useCallback(
    async (taskId: string) => {
      setResumingTaskIds((current) => ({ ...current, [taskId]: true }));
      try {
        const result = await requestResumeAuthPausedTask(taskId);
        if (!result.success) {
          messageApi.error(commandErrorMessage(result.error, "恢复运行失败"));
          return;
        }
        await refreshTaskStatus();
        messageApi.success("任务已恢复运行");
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "恢复运行失败");
      } finally {
        setResumingTaskIds((current) => ({ ...current, [taskId]: false }));
      }
    },
    [messageApi, refreshTaskStatus],
  );

  const handleClearPlatformGuard = useCallback(
    async (targetPlatform: PlatformKind, kind: "daily_cap" | "cooldown") => {
      setClearingGuardPlatform(targetPlatform);
      try {
        const result = await invoke<CommandResult<PlatformSyncMeta>>(
          "clear_platform_guard_state",
          { platform: targetPlatform },
        );
        if (!result.success) {
          messageApi.error(commandErrorMessage(result.error, "解除失败"));
          return;
        }
        if (result.data && !usesExternalSyncMeta) {
          const updatedMeta = result.data;
          setLocalSyncMetaList((prev) => {
            const exists = prev.some(
              (item) =>
                item.platform === updatedMeta.platform ||
                item.platform === targetPlatform ||
                (targetPlatform === "51job" && item.platform === "job51"),
            );
            return exists
              ? prev.map((item) =>
                  item.platform === updatedMeta.platform ||
                  item.platform === targetPlatform ||
                  (targetPlatform === "51job" && item.platform === "job51")
                    ? updatedMeta
                    : item,
                )
              : [...prev, updatedMeta];
          });
        }
        await refreshSyncStatus();
        setReadinessRefreshSeq((seq) => seq + 1);
        messageApi.success(kind === "daily_cap" ? "已解除今日限制" : "已解除风控冷却");
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "解除失败");
      } finally {
        setClearingGuardPlatform((current) =>
          current === targetPlatform ? null : current,
        );
      }
    },
    [messageApi, refreshSyncStatus, usesExternalSyncMeta],
  );

  const clearSelectedTask = useCallback(() => setSelectedTaskId(null), []);

  const {
    activeTasks,
    taskCounts,
    pausedAuthCount,
    queueTasks,
    queuedPositionById,
  } = useMemo(() => {
    const nextActiveTasks = tasks.filter(isActiveJobTask);
    const nextQueueTasks = sortTasksNewestFirst(tasks);
    const queuedInOrder = sortTasksForQueue(tasks).filter((task) => task.status === "queued");
    const posMap = new Map<string, number>();
    queuedInOrder.forEach((task, idx) => {
      posMap.set(task.task_id, idx + 1);
    });
    return {
      activeTasks: nextActiveTasks,
      taskCounts: countJobTasks(tasks),
      pausedAuthCount: countPausedAuthTasks(tasks),
      queueTasks: nextQueueTasks,
      queuedPositionById: posMap,
    };
  }, [tasks]);
  const modalTaskStartPending = pendingStartPlatforms[modalPlatform] === true;
  const visibleQueueTasks = useMemo(
    () => filterTasksByPlatform(queueTasks, queueFilter),
    [queueFilter, queueTasks],
  );
  const currentPlatformMeta = PLATFORM_META[platform];
  const currentEnvironment = environmentStates[platform];
  const currentPlatformActiveTask = useMemo(
    () => getActiveTaskForPlatform(tasks, platform),
    [platform, tasks],
  );
  const currentPlatformPausedAuthTask =
    currentPlatformActiveTask?.status === "paused_for_auth"
      ? currentPlatformActiveTask
      : null;
  const currentPlatformHasRunningTask = useMemo(
    () => activeTasks.some((task) => task.platform === platform && task.status !== "paused_for_auth"),
    [activeTasks, platform],
  );
  const currentStartPending = pendingStartPlatforms[platform] === true;
  const heroLaunchLabel = `开始 ${currentPlatformMeta.shortLabel} · ${getFlowModeLabel(currentRememberedMode)}`;
  const currentStepIndex = currentEnvironment.result
    ? getStepIndex(currentEnvironment.result.current_step)
    : 0;
  const currentQrSrc = currentEnvironment.result?.qr_code_base64
    ? `data:image/png;base64,${currentEnvironment.result.qr_code_base64}`
    : null;
  const selectedTask = useMemo(
    () => (selectedTaskId ? tasks.find((task) => task.task_id === selectedTaskId) ?? null : null),
    [selectedTaskId, tasks],
  );
  const selectedTaskTag = selectedTask
    ? `${PLATFORM_META[selectedTask.platform].shortLabel} · ${selectedTask.task_id.slice(0, 8)}`
    : null;

  /* ── Derived metrics for top status strip ── */
  const {
    totalJobs,
    repliedCount,
    replyRate,
    interviewCount,
    offerCount,
    unreadJobsCount,
    silentJobsCount,
    nextInterviewHint,
  } = useMemo(() => {
      const total = jobs.length;
      let replied = 0;
      let interviews = 0;
      let offers = 0;
      let unreadJobs = 0;
      let silentJobs = 0;
      for (const job of jobs) {
        if ((job.unread_count ?? 0) > 0) {
          unreadJobs += 1;
        }
        if (isSilentFollowUpCandidate(job)) {
          silentJobs += 1;
        }
        const stage = resolveWorkspaceEffectiveStage(job);
        if (
          job.is_reply ||
          job.communication_status === "replied" ||
          job.communication_status === "interview_invited" ||
          (job.communication_status === "rejected" && job.latest_message_received === true) ||
          (job.unread_count ?? 0) > 0 ||
          stage === "replied" ||
          stage === "interview_scheduled" ||
          stage === "interviewing" ||
          stage === "offer"
        ) {
          replied += 1;
        }
        if (stage === "interview_scheduled" || stage === "interviewing" || stage === "offer") {
          interviews += 1;
        }
        if (stage === "offer") {
          offers += 1;
        }
      }
      return {
        totalJobs: total,
        repliedCount: replied,
        replyRate: total > 0 ? `${((replied / total) * 100).toFixed(0)}%` : "—",
        interviewCount: interviews,
        offerCount: offers,
        unreadJobsCount: unreadJobs,
        silentJobsCount: silentJobs,
        nextInterviewHint: formatNextInterviewHint(jobs),
      };
    }, [jobs]);
  const pendingReviewCount = externalPendingReviewCount ?? manualReview.records.length;
  const pendingReviewUi = describePendingReview(pendingReviewCount);

  const dailyLimit =
    getPeriodicDeliveryConfig(config).max_greets_per_day ?? DEFAULT_MAX_GREETS_PER_DAY;
  const platformTabStatuses = useMemo(
    () => ({
      boss: describePlatformTabStatus("boss", tasks, todayCounts, dailyLimit, jobs, syncMetaList),
      liepin: describePlatformTabStatus(
        "liepin",
        tasks,
        todayCounts,
        dailyLimit,
        jobs,
        syncMetaList,
      ),
      "51job": describePlatformTabStatus(
        "51job",
        tasks,
        todayCounts,
        dailyLimit,
        jobs,
        syncMetaList,
      ),
    }),
    [dailyLimit, jobs, syncMetaList, tasks, todayCounts],
  );
  const todayUsed =
    platform === "boss"
      ? todayCounts.boss
      : platform === "liepin"
        ? todayCounts.liepin
        : todayCounts.job51;
  const currentSyncMeta = findPlatformSyncMeta(syncMetaList, platform);
  const quotaStatus = resolvePlatformQuotaStatus(currentSyncMeta);
  const quotaPct = dailyLimit > 0 ? Math.min(100, Math.round((todayUsed / dailyLimit) * 100)) : 0;
  const quotaColor =
    quotaStatus?.kind === "daily_cap" || (dailyLimit > 0 && todayUsed >= dailyLimit)
      ? "#ef4444"
      : quotaStatus?.kind === "cooldown" ||
          (dailyLimit > 0 && todayUsed >= Math.ceil(dailyLimit * 0.8))
        ? "#f59e0b"
        : "#10b981";

  /* ── Readiness lamps for the active profile ── */
  const filter = activeProfile.job_filter_config;
  const citySummary = useCityLabels(filter.cities, filter.city);
  const queryText = (filter.query ?? "").trim();
  const hasIntent = Boolean(queryText);
  const hasResume = Boolean((activeProfile.resume_config.resume_content ?? "").trim());
  const greetReady = isGreetConfigReady(config, activeProfile.greet_config);
  const envReady = currentEnvironment.result?.status === "completed";
  const envNeedsLogin = currentEnvironment.result?.status === "login_required";
  const greetModeLabel = activeProfile.greet_config.enable_llm
    ? isLlmActive(config)
      ? "AI 定制打招呼"
      : "AI 打招呼 · 待配模型"
    : "固定话术打招呼";

  const periodicBlocker =
    selectedMode === "periodic_job_hunting"
      ? availableProfiles.length >= 2 && effectivePeriodicProfileIds.length === 0
        ? "请至少选择一个求职方案"
        : describePeriodicBlocker(periodicDraft)
      : null;

  const summaryRow = (label: string, content: React.ReactNode) => (
    <>
      <Typography.Text type="secondary" style={{ fontSize: 13 }}>
        {label}
      </Typography.Text>
      <div style={{ minWidth: 0 }}>{content}</div>
    </>
  );

  const defaultProfileId = config.default_job_profile_id || getDefaultJobProfile(config).id;

  const profileRow =
    availableProfiles.length > 1
      ? summaryRow(
          "求职方案",
          <Select
            aria-label="本次使用的求职方案"
            style={{ width: "100%" }}
            value={activeProfile.id}
            onChange={setSelectedProfileId}
            options={availableProfiles.map((profile) => ({
              value: profile.id,
              label:
                profile.id === defaultProfileId ? `${profile.name} · 默认` : profile.name,
            }))}
          />,
        )
      : null;

  const periodicProfileRow =
    availableProfiles.length >= 2
      ? summaryRow(
          "轮转求职方案",
          <Select
            mode="multiple"
            aria-label="轮转求职方案"
            style={{ width: "100%" }}
            placeholder="选择一个或多个求职方案按轮次交替投递"
            value={effectivePeriodicProfileIds}
            onChange={(ids: string[]) => setPeriodicProfileIds(ids)}
            options={availableProfiles.map((profile) => ({
              value: profile.id,
              label:
                profile.id === defaultProfileId ? `${profile.name} · 默认` : profile.name,
            }))}
          />,
        )
      : null;

  const renderModeSummary = (mode: FlowMode): React.ReactNode => {
    const polling = getReplyPollingConfig(config);
    switch (mode) {
      case "job_hunting":
        return profileRow;
      case "periodic_job_hunting":
        return (
          <>
            {periodicProfileRow}
            {summaryRow(
              "运行节奏",
              <div>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 12,
                    justifyContent: "space-between",
                  }}
                >
                  <Typography.Text style={{ fontSize: 12 }}>
                    {describePeriodicDelivery(periodicDraft)}
                  </Typography.Text>
                  <Button
                    size="small"
                    icon={<IconSliders size={13} />}
                    onClick={() => {
                      setParamsDrawerMounted(true);
                      setParamsDrawerOpen(true);
                    }}
                  >
                    微调本次参数
                  </Button>
                </div>
                {periodicBlocker && (
                  <Typography.Text
                    style={{ display: "block", marginTop: 4, fontSize: 12, color: "#d97706" }}
                  >
                    {periodicBlocker}，请先修正后再启动
                  </Typography.Text>
                )}
              </div>,
            )}
          </>
        );
      case "reply_unread":
        return summaryRow(
          "自动回复",
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            逐条检查当前平台的未读消息，并按已设置的规则或 AI 回复。
          </Typography.Text>,
        );
      case "polling_reply":
        return summaryRow(
          "轮询节奏",
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            每 {polling.interval_minutes} 分钟检查一次新消息，{describeReplyActiveHours(polling)}。
          </Typography.Text>,
        );
      case "sync_chat_history":
        return null;
    }
  };

  const modeSummary = renderModeSummary(selectedMode);

  return (
    <div className="ws-root">
      {contextHolder}

      {/* ── Top compact daily status strip ── */}
      <section className="ws-strip">
        <button
          type="button"
          className={`ws-strip-card${onOpenConfig ? " is-clickable" : ""}`}
          onClick={() => onOpenConfig?.("runtime", "basic")}
          title="点击调整每日防封安全档位"
        >
          <span
            className="ws-strip-icon"
            style={{ background: "rgba(16,185,129,0.12)", color: quotaColor }}
          >
            <IconShieldCheck size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label-row">
              <span className="ws-strip-label">{currentPlatformMeta.shortLabel} 今日安全额度</span>
              {quotaStatus && (
                <span className={`ws-quota-pill is-${quotaStatus.kind}`}>
                  {quotaStatus.label}
                </span>
              )}
            </span>
            <span className="ws-strip-value">
              {todayUsed}
              {dailyLimit > 0 ? ` / ${dailyLimit}` : " 条"}
            </span>
            {dailyLimit > 0 ? (
              <span className="ws-quota-bar" aria-hidden="true">
                <span
                  className="ws-quota-fill"
                  style={{ width: `${quotaPct}%`, background: quotaColor }}
                />
              </span>
            ) : (
              <span className="ws-strip-sub">未设日上限</span>
            )}
          </span>
        </button>

        <button
          type="button"
          className={`ws-strip-card${onOpenInsights || onNavigate ? " is-clickable" : ""}`}
          title="查看转化复盘"
          onClick={() => (onOpenInsights ? onOpenInsights() : onNavigate?.("job-data"))}
        >
          <span
            className="ws-strip-icon"
            style={{ background: "var(--of-accent-soft)", color: "var(--of-accent)" }}
          >
            <IconReplyPulse size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label">HR 已回复 / 已建联</span>
            <span className="ws-strip-value">
              {repliedCount} / {totalJobs}
            </span>
            <span className="ws-strip-sub">回复率 {replyRate} · 转化复盘</span>
          </span>
        </button>

        <button
          type="button"
          className={`ws-strip-card${onOpenQuickFilter || onNavigate ? " is-clickable" : ""}`}
          onClick={() =>
            onOpenQuickFilter ? onOpenQuickFilter("interview") : onNavigate?.("job-data")
          }
        >
          <span
            className="ws-strip-icon"
            style={{ background: "rgba(139,92,246,0.12)", color: "#8b5cf6" }}
          >
            <IconCalendarSpark size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label">约面与 Offer</span>
            <span className="ws-strip-value">{interviewCount}</span>
            <span className="ws-strip-sub">
              {nextInterviewHint
                ? offerCount > 0
                  ? `${nextInterviewHint} · Offer ${offerCount}`
                  : nextInterviewHint
                : offerCount > 0
                  ? `Offer ${offerCount}`
                  : "沟通与进度"}
            </span>
          </span>
        </button>

        <button
          type="button"
          className={`ws-strip-card is-clickable${pendingReviewCount > 0 ? " is-urgent" : ""}`}
          onClick={() => {
            if (onOpenManualReview) onOpenManualReview();
            else setReviewDrawerOpen(true);
          }}
        >
          <span
            className="ws-strip-icon"
            style={{ background: pendingReviewUi.bg, color: pendingReviewUi.color }}
          >
            <IconBellAlert size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label">待你接手</span>
            <span
              className="ws-strip-value"
              style={{ color: pendingReviewCount > 0 ? pendingReviewUi.color : undefined }}
            >
              {pendingReviewUi.value}
            </span>
            <span className="ws-strip-sub">{pendingReviewUi.subtitle}</span>
          </span>
        </button>
      </section>

      {onOpenQuickFilter && (unreadJobsCount > 0 || silentJobsCount > 0) && (
        <div className="ws-morning-bar" aria-label="快捷筛选">
          {unreadJobsCount > 0 && (
            <button
              type="button"
              className="ws-morning-pill is-unread"
              onClick={() => onOpenQuickFilter("unread")}
            >
              未读消息 · {unreadJobsCount}
            </button>
          )}
          {silentJobsCount > 0 && (
            <button
              type="button"
              className="ws-morning-pill is-silent"
              onClick={() => onOpenQuickFilter("silent")}
            >
              沉默待跟进 · {silentJobsCount}
            </button>
          )}
        </div>
      )}

      {/* ── Main focus card + live queue ── */}
      <section className="ws-main-grid">
        <Card
          styles={{ body: { padding: 20, height: "100%", display: "flex", flexDirection: "column" } }}
          style={
            {
              "--platform-accent": currentPlatformMeta.accent,
            } as React.CSSProperties
          }
        >
          <Space orientation="vertical" size={16} style={{ width: "100%", flex: 1 }}>
            {/* Bespoke platform selector with custom SVG badges */}
            <div className="ws-platform-tabs" role="tablist" aria-label="选择招聘平台">
              {PLATFORM_ORDER.map((value) => {
                const meta = PLATFORM_META[value];
                const active = platform === value;
                const tabStatus = platformTabStatuses[value];
                return (
                  <button
                    key={value}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    className={`ws-platform-btn${active ? " is-active" : ""}`}
                    style={{ "--platform-accent": meta.accent } as React.CSSProperties}
                    onClick={() => setPlatform(value)}
                  >
                    <PlatformBadgeIcon platform={value} size={20} />
                    <span className="ws-platform-text">
                      <span className="ws-platform-name">{meta.label}</span>
                      <span className={`ws-platform-sub is-${tabStatus.tone}`}>
                        {tabStatus.tone === "running" && (
                          <span className="ws-platform-dot is-running" aria-hidden="true" />
                        )}
                        {tabStatus.tone === "warn" && (
                          <span className="ws-platform-dot is-warn" aria-hidden="true" />
                        )}
                        <span className="ws-platform-sub-label">{tabStatus.label}</span>
                      </span>
                    </span>
                  </button>
                );
              })}
            </div>

            {/* Goal summary card */}
            <div className="ws-goal-card">
              <div className="ws-goal-top">
                <div style={{ minWidth: 0 }}>
                  <div className="ws-goal-title">
                    {queryText ? `目标岗位：${queryText}` : "尚未填写目标岗位关键词"}
                  </div>
                  <div className="ws-goal-tags" style={{ marginTop: 7 }}>
                    <span className="ws-goal-chip">{citySummary}</span>
                    <span className="ws-goal-chip">
                      {filter.min_salary_k ? `月薪 ≥ ${filter.min_salary_k}K` : "薪资不限"}
                    </span>
                    <span className="ws-goal-chip">{describeSafetySummary(config)}</span>
                    <span className="ws-goal-chip">{greetModeLabel}</span>
                  </div>
                </div>
                {onOpenConfig && (
                  <Button
                    size="small"
                    type="link"
                    icon={<SettingOutlined />}
                    style={{ paddingInline: 4, flexShrink: 0 }}
                    onClick={() => onOpenConfig("job", "basic")}
                  >
                    修改设置
                  </Button>
                )}
              </div>
              {availableProfiles.length > 1 && (
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <Typography.Text type="secondary" style={{ fontSize: 12, flexShrink: 0 }}>
                    当前方案
                  </Typography.Text>
                  <Select
                    size="small"
                    style={{ flex: 1 }}
                    value={activeProfile.id}
                    onChange={setSelectedProfileId}
                    options={availableProfiles.map((p) => ({ value: p.id, label: p.name }))}
                  />
                </div>
              )}
            </div>

            {/* Three readiness lamps */}
            <div className="ws-readiness-grid">
              <button
                type="button"
                className={`ws-lamp ${hasIntent ? "is-ready" : "is-warn"}`}
                onClick={() => onOpenConfig?.("job", "basic")}
              >
                <span className="ws-lamp-head">
                  <span className="ws-lamp-title">
                    <IconTarget size={15} style={{ color: hasIntent ? "#10b981" : "#f59e0b" }} />
                    <span>1. 求职意向</span>
                  </span>
                  <span className={`ws-lamp-dot ${hasIntent ? "is-ready" : "is-warn"}`} />
                </span>
                <span className="ws-lamp-sub">
                  {hasIntent ? `${queryText} · ${citySummary}` : "点击填写岗位与城市"}
                </span>
              </button>

              <button
                type="button"
                className={`ws-lamp ${hasResume && greetReady ? "is-ready" : "is-warn"}`}
                onClick={() => onOpenConfig?.("resume", "basic")}
              >
                <span className="ws-lamp-head">
                  <span className="ws-lamp-title">
                    <IconResumeDoc
                      size={15}
                      style={{ color: hasResume && greetReady ? "#10b981" : "#f59e0b" }}
                    />
                    <span>2. 简历与话术</span>
                  </span>
                  <span
                    className={`ws-lamp-dot ${hasResume && greetReady ? "is-ready" : "is-warn"}`}
                  />
                </span>
                <span className="ws-lamp-sub">
                  {hasResume
                    ? greetReady
                      ? "简历与开场白已就绪"
                      : "点此补齐打招呼方式"
                    : "建议上传 PDF 简历"}
                </span>
              </button>

              <button
                type="button"
                className={`ws-lamp ${envReady ? "is-ready" : envNeedsLogin ? "is-warn" : ""}`}
                disabled={
                  currentEnvironment.phase === "checking" ||
                  currentStartPending ||
                  currentPlatformHasRunningTask
                }
                onClick={() => void handleCheckEnv(platform)}
              >
                <span className="ws-lamp-head">
                  <span className="ws-lamp-title">
                    {currentEnvironment.phase === "checking" ? (
                      <LoadingOutlined style={{ color: "var(--of-accent)" }} />
                    ) : (
                      <IconBrowserCheck
                        size={15}
                        style={{
                          color: envReady
                            ? "#10b981"
                            : envNeedsLogin
                              ? "#f59e0b"
                              : "var(--of-text-muted)",
                        }}
                      />
                    )}
                    <span>3. {currentPlatformMeta.shortLabel} 登录</span>
                  </span>
                  <span
                    className={`ws-lamp-dot ${
                      envReady ? "is-ready" : envNeedsLogin ? "is-warn" : "is-idle"
                    }`}
                  />
                </span>
                <span className="ws-lamp-sub">
                  {currentEnvironment.phase === "checking"
                    ? "正在检查浏览器与账号..."
                    : envReady
                      ? "已登录，可直接开跑"
                      : envNeedsLogin
                        ? "请下方扫码后重检"
                        : "点击检查登录状态"}
                </span>
              </button>
            </div>

            {/* Inline env check feedback (only visible when checking or done) */}
            {currentEnvironment.phase !== "idle" && (
              <div className="ws-env-feedback">
                <Steps
                  size="small"
                  responsive={false}
                  current={
                    currentEnvironment.phase === "checking" ||
                    (!currentEnvironment.result && Boolean(currentEnvironment.message))
                      ? currentStepIndex
                      : ENV_STEPS.length - 1
                  }
                  items={ENV_STEPS.map((step, index) => ({
                    title: step.title,
                    status: resolveStepStatus(
                      currentEnvironment.phase,
                      currentEnvironment.result?.status ?? null,
                      index,
                      currentStepIndex,
                      Boolean(currentEnvironment.message),
                    ),
                    icon:
                      currentEnvironment.phase === "checking" && index === currentStepIndex ? (
                        <LoadingOutlined />
                      ) : currentEnvironment.phase === "done" &&
                        index === currentStepIndex &&
                        (currentEnvironment.result?.status === "login_required" ||
                          (!currentEnvironment.result && Boolean(currentEnvironment.message))) ? (
                        <WarningOutlined />
                      ) : undefined,
                  }))}
                />
                {currentEnvironment.message && (
                  <Alert
                    style={{ marginTop: 10 }}
                    type="warning"
                    showIcon
                    title={currentEnvironment.message}
                  />
                )}
                {currentEnvironment.result?.message && !currentEnvironment.message && (
                  <Typography.Text
                    type="secondary"
                    style={{ display: "block", marginTop: 8, fontSize: 12 }}
                  >
                    {currentEnvironment.result.message}
                  </Typography.Text>
                )}
                {currentQrSrc && (
                  <div className="ws-qr-box">
                    <Image
                      src={currentQrSrc}
                      width={108}
                      height={108}
                      preview={false}
                      alt={`${currentPlatformMeta.label}登录二维码`}
                    />
                    <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                      请用 {currentPlatformMeta.label} App 扫码登录，完成后再次点击「3.{" "}
                      {currentPlatformMeta.shortLabel} 登录」确认。
                    </Typography.Text>
                  </div>
                )}
              </div>
            )}

            {/* Daily-cap / cooldown guard banner with manual override */}
            {quotaStatus && (
              <Alert
                type={quotaStatus.kind === "daily_cap" ? "error" : "warning"}
                showIcon
                title={`${currentPlatformMeta.shortLabel} ${quotaStatus.label}`}
                action={
                  <Button
                    size="small"
                    loading={clearingGuardPlatform === platform}
                    onClick={() => void handleClearPlatformGuard(platform, quotaStatus.kind)}
                  >
                    {quotaStatus.kind === "daily_cap" ? "解除限制" : "解除冷却"}
                  </Button>
                }
              />
            )}

            {/* Primary + secondary CTA buttons */}
            <div style={{ marginTop: "auto", display: "flex", flexDirection: "column", gap: 10 }}>
              {currentPlatformPausedAuthTask ? (
                <Button
                  type="primary"
                  size="large"
                  block
                  className="ws-hero-cta"
                  icon={<IconPlaySolid size={15} />}
                  loading={resumingTaskIds[currentPlatformPausedAuthTask.task_id] === true}
                  style={{
                    backgroundColor: "#d97706",
                    borderColor: "#d97706",
                  }}
                  onClick={() =>
                    void handleResumeAuthTask(currentPlatformPausedAuthTask.task_id)
                  }
                >
                  {resumingTaskIds[currentPlatformPausedAuthTask.task_id]
                    ? "正在恢复..."
                    : "已扫码，继续运行"}
                </Button>
              ) : (
                <div className="ws-hero-split">
                  <Button
                    type="primary"
                    size="large"
                    className="ws-hero-cta ws-hero-cta-main"
                    icon={<IconPlaySolid size={15} />}
                    loading={currentStartPending}
                    disabled={currentStartPending}
                    style={{
                      backgroundColor: currentPlatformMeta.accent,
                      borderColor: currentPlatformMeta.accent,
                    }}
                    onClick={() => void handleQuickLaunch()}
                  >
                    {currentStartPending ? "正在启动..." : heroLaunchLabel}
                  </Button>
                  <Button
                    type="primary"
                    size="large"
                    className="ws-hero-cta ws-hero-cta-more"
                    aria-label="更多模式"
                    title="切换启动模式或调整参数"
                    disabled={currentStartPending}
                    style={{
                      backgroundColor: currentPlatformMeta.accent,
                      borderColor: currentPlatformMeta.accent,
                    }}
                    onClick={() => openStartModal(platform, currentRememberedMode)}
                  >
                    ▾
                  </Button>
                </div>
              )}

              <div className="ws-secondary-actions">
                {currentPlatformMeta.supportsChat ? (
                  <>
                    <Button
                      icon={<IconReplyPulse size={15} />}
                      disabled={currentStartPending}
                      onClick={() => openStartModal(platform, "reply_unread")}
                    >
                      处理未读回复
                    </Button>
                    <Button
                      icon={<IconSliders size={15} />}
                      disabled={currentStartPending}
                      onClick={() => openStartModal(platform, "periodic_job_hunting")}
                    >
                      周期挂机 / 更多模式
                    </Button>
                  </>
                ) : (
                  <>
                    <Button
                      icon={<IconRefreshSync size={15} />}
                      disabled={currentStartPending}
                      onClick={() => openStartModal(platform, "sync_chat_history")}
                    >
                      同步投递状态
                    </Button>
                    <Button
                      icon={<IconClockRepeat size={15} />}
                      disabled={currentStartPending}
                      onClick={() => openStartModal(platform, "periodic_job_hunting")}
                    >
                      周期定时投递
                    </Button>
                  </>
                )}
              </div>

              <div className="ws-utility-bar">
                <Space size={4}>
                  <Button
                    size="small"
                    type="text"
                    icon={<FileSearchOutlined />}
                    onClick={() => openAuditDrawer(platform, "all", activeProfile.id)}
                  >
                    决策记录
                  </Button>
                  <Button
                    size="small"
                    type="text"
                    icon={<HistoryOutlined />}
                    onClick={openHistoryDrawer}
                  >
                    运行历史
                  </Button>
                </Space>
                {llmUsage && (llmUsage.today_cost_cny > 0 || llmUsage.budget_exceeded) && (
                  <button
                    type="button"
                    className={`ws-llm-cost-pill${llmUsage.budget_exceeded ? " is-exceeded" : ""}`}
                    title={`今日 ${formatTokenCount(llmUsage.today_tokens)} · 点击查看模型用量与预算`}
                    onClick={() => onOpenConfig?.("llm", "advanced")}
                  >
                    <span>AI 今日 {formatCny(llmUsage.today_cost_cny)}</span>
                    {llmUsage.budget_exceeded && <span>· 超预算</span>}
                  </button>
                )}
              </div>
            </div>
          </Space>
        </Card>

        {/* Right panel: live queue */}
        <Card
          styles={{
            body: { padding: 20, height: "100%", display: "flex", flexDirection: "column" },
          }}
        >
          <div
            style={{
              display: "flex",
              justifyContent: "space-between",
              gap: 10,
              alignItems: "center",
              marginBottom: 14,
              flexWrap: "wrap",
            }}
          >
            <div>
              <Typography.Title level={5} style={{ margin: 0, letterSpacing: "-0.015em" }}>
                运行进度
              </Typography.Title>
              <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                {taskCounts.active > 0
                  ? [
                      taskCounts.running > 0 ? `运行中 ${taskCounts.running}` : null,
                      taskCounts.queued > 0 ? `排队 ${taskCounts.queued}` : null,
                      pausedAuthCount > 0 ? `登录已失效 ${pausedAuthCount}` : null,
                      "点击任务可查看日志",
                    ]
                      .filter(Boolean)
                      .join(" · ")
                  : "任务入队后会在此实时展示状态"}
              </Typography.Text>
            </div>
            {queueTasks.length > 0 && (
              <Segmented<QueueFilter>
                size="small"
                value={queueFilter}
                options={[
                  { value: "all", label: "全部" },
                  { value: "boss", label: "BOSS" },
                  { value: "liepin", label: "猎聘" },
                  { value: "51job", label: "51job" },
                ]}
                onChange={setQueueFilter}
              />
            )}
          </div>

          {visibleQueueTasks.length === 0 ? (
            <div className="ws-queue-empty">
              <OfferFlowLogo size={42} />
              <Typography.Text strong style={{ fontSize: 13.5 }}>
                {queueTasks.length === 0 ? "当前没有运行中的任务" : "该平台暂无任务记录"}
              </Typography.Text>
              <Typography.Text type="secondary" style={{ fontSize: 12, maxWidth: 270 }}>
                确认左侧 3 盏准备灯后，点击「
                {currentPlatformPausedAuthTask ? "已扫码，继续运行" : heroLaunchLabel}」即可启动。
              </Typography.Text>
            </div>
          ) : (
            <div
              style={{
                display: "grid",
                gap: 8,
                overflowY: "auto",
                paddingRight: 2,
                alignContent: "start",
                flex: 1,
                maxHeight: 340,
              }}
            >
              {visibleQueueTasks.map((task) => {
                const selected = selectedTaskId === task.task_id;
                const isPausedAuth = task.status === "paused_for_auth";
                const queuePosition =
                  task.status === "queued"
                    ? queuedPositionById.get(task.task_id) ?? null
                    : null;
                return (
                  <div
                    key={task.task_id}
                    className={`ws-queue-item${selected ? " is-selected" : ""}${
                      isPausedAuth ? " is-paused-auth" : ""
                    }`}
                    onClick={() => {
                      setSelectedTaskId(task.task_id);
                      setLogCollapsed(false);
                    }}
                    style={{
                      borderColor: selected ? PLATFORM_META[task.platform].accent : undefined,
                    }}
                  >
                    <div
                      role="button"
                      tabIndex={0}
                      aria-pressed={selected}
                      onKeyDown={(event) => {
                        if (event.key === "Enter" || event.key === " ") {
                          event.preventDefault();
                          setSelectedTaskId(task.task_id);
                          setLogCollapsed(false);
                        }
                      }}
                      style={{ minWidth: 0 }}
                    >
                      <Space size={7}>
                        <PlatformBadgeIcon platform={task.platform} size={17} />
                        <Typography.Text strong>{getFlowModeLabel(task.mode)}</Typography.Text>
                      </Space>
                      <Typography.Text
                        type="secondary"
                        style={{ display: "block", marginTop: 4, fontSize: 11.5 }}
                      >
                        {new Date(task.created_at).toLocaleString()}
                        {availableProfiles.length > 1
                          ? ` · ${getTaskProfileLabel(task)}`
                          : ""}
                      </Typography.Text>
                      {task.plan && (
                        <Typography.Text
                          type="secondary"
                          style={{ display: "block", marginTop: 2, fontSize: 11.5 }}
                        >
                          {describePeriodicPlan(task.plan)}
                        </Typography.Text>
                      )}
                    </div>
                    <Tag color={taskStateColor(task.status)} style={{ margin: 0 }}>
                      {taskStateLabel(task.status)}
                      {queuePosition ? ` · #${queuePosition}` : ""}
                    </Tag>
                    {isActiveJobTask(task) ? (
                      <Button
                        size="small"
                        danger
                        loading={task.status === "stopping"}
                        disabled={task.status === "stopping"}
                        onClick={(event) => {
                          event.stopPropagation();
                          void handleStopTask(task.task_id);
                        }}
                      >
                        停止
                      </Button>
                    ) : (
                      <span />
                    )}
                    {task.progress && (() => {
                      const progress = task.progress;
                      const pct =
                        progress.round_budget > 0
                          ? Math.min(100, Math.round((progress.greeted / progress.round_budget) * 100))
                          : null;
                      const skipChips = buildProgressSkipChips(progress);
                      return (
                        <div className="ws-telemetry">
                          {pct !== null && (
                            <div className="ws-telemetry-bar" aria-hidden="true">
                              <span
                                className="ws-telemetry-fill"
                                style={{
                                  width: `${pct}%`,
                                  backgroundColor: PLATFORM_META[task.platform].accent,
                                }}
                              />
                            </div>
                          )}
                          <div className="ws-telemetry-row">
                            <span className="ws-telemetry-phase">{progress.phase}</span>
                            <span className="ws-telemetry-counts">
                              {progress.round_budget > 0
                                ? `已投 ${progress.greeted} / ${progress.round_budget} · 扫描 ${progress.scanned}`
                                : `已投 ${progress.greeted} · 扫描 ${progress.scanned}`}
                            </span>
                          </div>
                          {skipChips.length > 0 && (
                            <div
                              className="ws-telemetry-skips"
                              onClick={(event) => event.stopPropagation()}
                            >
                              <span className="ws-telemetry-skip-label">跳过</span>
                              {skipChips.map((chip) => {
                                const auditCategory =
                                  chip.key === "existing" ? "cross_platform_dup" : chip.key;
                                return (
                                  <button
                                    key={chip.key}
                                    type="button"
                                    className="ws-skip-chip is-actionable"
                                    title="查看跳过决策记录"
                                    onClick={(event) => {
                                      event.stopPropagation();
                                      openAuditDrawer(
                                        task.platform,
                                        auditCategory,
                                        task.profile_id,
                                      );
                                    }}
                                  >
                                    {chip.label} {chip.count}
                                  </button>
                                );
                              })}
                            </div>
                          )}
                        </div>
                      );
                    })()}
                    {task.status === "failed" && task.error?.trim() && (
                      <div className="ws-task-error-banner" role="alert">
                        <WarningOutlined className="ws-task-error-icon" />
                        <span className="ws-task-error-text">{task.error.trim()}</span>
                      </div>
                    )}
                    {isPausedAuth && (
                      <div
                        className="ws-auth-pause-bar"
                        onClick={(event) => event.stopPropagation()}
                      >
                        <Typography.Text className="ws-auth-pause-reason">
                          {task.auth_pause_reason?.trim() || "登录态已失效，请重新扫码后继续"}
                        </Typography.Text>
                        <Space size={6} wrap>
                          <Button
                            size="small"
                            loading={environmentStates[task.platform].phase === "checking"}
                            onClick={(event) => {
                              event.stopPropagation();
                              setPlatform(task.platform);
                              void handleCheckEnv(task.platform);
                            }}
                          >
                            重新扫码
                          </Button>
                          <Button
                            size="small"
                            type="primary"
                            loading={resumingTaskIds[task.task_id] === true}
                            onClick={(event) => {
                              event.stopPropagation();
                              void handleResumeAuthTask(task.task_id);
                            }}
                          >
                            已扫码，继续运行
                          </Button>
                        </Space>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </Card>
      </section>

      {/* ── Collapsible bottom log terminal (isolated from WorkspacePage renders) ── */}
      <WorkspaceLogPanel
        collapsed={logCollapsed}
        onCollapsedChange={setLogCollapsed}
        selectedTaskId={selectedTaskId}
        selectedTaskTag={selectedTaskTag}
        onClearSelectedTask={clearSelectedTask}
      />

      {/* ── Start task modal ── */}
      <Modal
        title={`启动 ${PLATFORM_META[modalPlatform].label} 任务`}
        open={startModalOpen}
        centered
        width={640}
        styles={{ body: { maxHeight: "62vh", overflowY: "auto" } }}
        onOk={() => void handleStartConfirm()}
        onCancel={closeStartModal}
        okText="立即开始"
        cancelText="取消"
        okButtonProps={{
          disabled:
            modalTaskStartPending ||
            !!periodicBlocker ||
            (readinessReport !== null && !readinessReport.ready),
        }}
      >
        <Radio.Group
          value={selectedMode}
          onChange={(event) => setSelectedMode(event.target.value)}
          style={{ width: "100%", paddingTop: 4 }}
        >
          {FLOW_MODE_OPTIONS.filter((option) =>
            modalPlatform === "51job"
              ? ["job_hunting", "periodic_job_hunting", "sync_chat_history"].includes(option.key)
              : true,
          ).map((option) => {
            const selected = selectedMode === option.key;
            return (
              <div
                key={option.key}
                onClick={() => setSelectedMode(option.key)}
                style={{
                  display: "grid",
                  gridTemplateColumns: "152px 1fr",
                  alignItems: "center",
                  gap: 12,
                  padding: "9px 12px",
                  borderRadius: 8,
                  cursor: "pointer",
                  background: selected ? "var(--of-accent-soft)" : undefined,
                }}
              >
                <Radio value={option.key}>
                  <Typography.Text strong={selected}>
                    {modalPlatform === "51job" && option.key === "sync_chat_history"
                      ? "同步投递状态"
                      : option.label}
                  </Typography.Text>
                </Radio>
                <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                  {modalPlatform === "51job" && option.key === "periodic_job_hunting"
                    ? "按防封间隔分批直接投递，等待期间不执行聊天。"
                    : modalPlatform === "51job" && option.key === "sync_chat_history"
                      ? "同步前程无忧已投递岗位的投递与反馈状态。"
                      : option.description}
                </Typography.Text>
              </div>
            );
          })}
        </Radio.Group>

        {modeSummary && (
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "86px 1fr",
              alignItems: "start",
              rowGap: 12,
              columnGap: 12,
              marginTop: 14,
              paddingTop: 14,
              borderTop: "1px solid var(--of-border)",
            }}
          >
            {modeSummary}
          </div>
        )}

        {readinessReport &&
          readinessReport.items.some((item) => item.level !== "ready") && (
            <div
              style={{
                marginTop: 14,
                paddingTop: 14,
                borderTop: "1px solid var(--of-border)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <Typography.Text strong style={{ fontSize: 12.5 }}>
                启动前检查
              </Typography.Text>
              {readinessReport.items
                .filter((item) => item.level !== "ready")
                .map((item) => (
                  <Alert
                    key={item.key}
                    type={item.level === "blocked" ? "error" : "warning"}
                    showIcon
                    title={`${item.label}：${item.message}`}
                    action={
                      item.config_group && onOpenConfig ? (
                        <Button
                          size="small"
                          type="link"
                          onClick={() => {
                            closeStartModal();
                            onOpenConfig(item.config_group as ConfigGroup);
                          }}
                        >
                          去设置
                        </Button>
                      ) : undefined
                    }
                  />
                ))}
            </div>
          )}
        {readinessLoading && !readinessReport && (
          <Typography.Text
            type="secondary"
            style={{ display: "block", marginTop: 12, fontSize: 12 }}
          >
            正在检查当前设置是否就绪…
          </Typography.Text>
        )}
      </Modal>

      {/* ── Per-task periodic drawer ── */}
      <Drawer
        title="微调本次周期参数"
        size={740}
        open={paramsDrawerOpen}
        onClose={closeParamsDrawer}
        destroyOnHidden
        zIndex={1100}
        extra={
          <Space>
            <Button
              icon={<UndoOutlined />}
              disabled={isSamePeriodicDelivery(periodicDraft, getPeriodicDeliveryConfig(config))}
              onClick={() => setPeriodicDraft(getPeriodicDeliveryConfig(config))}
            >
              恢复默认
            </Button>
            <Button type="primary" onClick={closeParamsDrawer}>
              完成
            </Button>
          </Space>
        }
      >
        <Alert
          type="info"
          showIcon
          style={{ marginBottom: 16 }}
          title="这里的改动仅作用于本次任务"
          description="如需永久修改默认防封档位或每日上限，请前往「求职设置」。"
        />
        {paramsDrawerMounted && (
          <ErrorBoundary variant="section" resetKey={paramsDrawerOpen ? "open" : "closed"}>
            <Suspense fallback={null}>
              <LazyPeriodicDeliverySection
                variant="plain"
                config={periodicDraft}
                onChange={(next) => setPeriodicDraft((current) => ({ ...current, ...next }))}
              />
            </Suspense>
          </ErrorBoundary>
        )}
      </Drawer>

      {!usesExternalReview && reviewDrawerOpen && (
        <ErrorBoundary variant="section" resetKey="review-drawer">
          <Suspense fallback={null}>
            <LazyManualReviewDrawer
              open={reviewDrawerOpen}
              onClose={() => setReviewDrawerOpen(false)}
              records={manualReview.records}
              loading={manualReview.loading}
              onResolve={(record) => void manualReview.resolve(record)}
              onClear={() => void manualReview.clear()}
              onRefresh={() => void manualReview.refresh()}
              onOpenConversation={
                onOpenConversation
                  ? (jobId) => {
                      setReviewDrawerOpen(false);
                      onOpenConversation(jobId);
                    }
                  : undefined
              }
            />
          </Suspense>
        </ErrorBoundary>
      )}
      {auditDrawerMounted && (
        <ErrorBoundary variant="section" resetKey={auditDrawerOpen ? "audit-open" : "audit-closed"}>
          <Suspense fallback={null}>
            <LazyDecisionAuditDrawer
              open={auditDrawerOpen}
              onClose={() => setAuditDrawerOpen(false)}
              initialPlatform={auditInitialPlatform}
              initialCategory={auditInitialCategory}
              globalCompanyBlacklist={config.global_company_blacklist}
              onBlacklistCompany={onBlacklistCompany}
              onAddExcludeKeyword={onAddExcludeKeyword}
              onAdjustRule={onOpenConfig ? handleAdjustAuditRule : undefined}
            />
          </Suspense>
        </ErrorBoundary>
      )}
      {historyDrawerMounted && (
        <ErrorBoundary variant="section" resetKey={historyDrawerOpen ? "history-open" : "history-closed"}>
          <Suspense fallback={null}>
            <LazyTaskHistoryDrawer
              open={historyDrawerOpen}
              onClose={() => setHistoryDrawerOpen(false)}
            />
          </Suspense>
        </ErrorBoundary>
      )}
    </div>
  );
};

export default WorkspacePage;
