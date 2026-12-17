import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Alert, App as AntdApp, Badge, Button, ConfigProvider, Spin, Tooltip, Typography, theme as antdTheme } from "antd";
import zhCN from "antd/locale/zh_CN";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./App.css";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import {
  IconBellAlert,
  IconKanbanFlow,
  IconMoon,
  IconSendFlow,
  IconSliders,
  IconSun,
  IconSystemTheme,
  OfferFlowLogo,
} from "@/components/icons";
import { useAppConfig, type AppConfigSaveInput } from "@/hooks/useAppConfig";
import { useJobDataRefresh } from "@/hooks/useJobDataRefresh";
import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import { mergeRulePackIntoConfig, parseSanitizedRulePack } from "@/lib/rule-pack";
import { THEME_MODE_LABELS, useThemeMode, type ThemeMode } from "@/lib/theme";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type {
  CompanyReplyStats,
  CrossPlatformSibling,
  ExtractedInterviewHint,
  InterviewRound,
  JobListItem,
  OfferPackage,
  OverviewRecommendation,
  PlatformSyncMeta,
  SyncStatusSummary,
} from "@/types/job-detail";
import {
  countJobTasks,
  countPausedAuthTasks,
  createInitialEnvironmentStates,
  isActiveJobTask,
  type EnvironmentCheckState,
  type JobTaskInfo,
  type JobTaskOverview,
  type RpaPlatform,
} from "@/types/rpa";
import {
  copyJobProfile,
  DEFAULT_REGEX_RULE_LIMIT,
  DEFAULT_SEMANTIC_MATCH_THRESHOLD,
  getAnalysisConfig,
  getDefaultJobProfile,
  getHumanizeConfig,
  getJobProfiles,
  getNotificationConfig,
  getPeriodicDeliveryConfig,
  getPlatformFilterConfig,
  getReplyPollingConfig,
  isCloseToTrayEnabled,
  isDesktopNotificationsEnabled,
  isLlmActive,
  isLlmConfigured,
  MAX_SEMANTIC_MATCH_THRESHOLD,
  MIN_SEMANTIC_MATCH_THRESHOLD,
  selectProfileAfterRemoval,
  type AnalysisConfig,
  type AppRuntimeConfig,
  type BrowserConfig,
  type ConfigGroup,
  type GreetConfig,
  type GreetResource,
  type HumanizeConfig,
  type JobFilterConfig,
  type JobProfile,
  type NotificationConfig,
  type PeriodicDeliveryConfig,
  type PlatformFilterConfig,
  type RegexRule,
  type ReplayConfig,
  type ReplyPollingConfig,
  type ReplyResource,
  type ReplyTemplate,
  type ResumeConfig,
} from "@/types/app-config";
import type { ConfigViewMode, JobFilterTab } from "@/view/config";
import type { QuickFilter } from "@/view/job-data";
import { DesktopRuntimePrefsContext } from "@/context/desktopRuntimePrefs";
import {
  ConfigCenterProvider,
  type ConfigCenterContextValue,
} from "@/context/configCenterContext";
import WorkspacePage, { resolveSkipChipTarget } from "@/view/workspace";
import { useManualReview } from "@/hooks/useManualReview";
import { AutoUpdaterModal, UpdaterProvider } from "@/lib/updater";

const Onboarding = lazy(() =>
  import("@/view/onboarding").then((mod) => ({ default: mod.Onboarding })),
);
const ConfigPage = lazy(() =>
  import("@/view/config").then((mod) => ({ default: mod.ConfigPage })),
);
const JobDataPage = lazy(() => import("@/view/job-data"));
const CommandPalette = lazy(() => import("@/components/CommandPalette"));
const ManualReviewDrawer = lazy(() => import("@/view/workspace/manual-review-drawer"));
const DecisionAuditDrawer = lazy(() => import("@/view/workspace/DecisionAuditDrawer"));

const tabFallback = (
  <div
    style={{
      display: "flex",
      justifyContent: "center",
      alignItems: "center",
      padding: "96px 0",
    }}
  >
    <Spin />
  </div>
);

type AppTabKey = "workspace" | "job-data" | "config";

const tabs: Array<{ key: AppTabKey; label: string; shortcut: string; icon: ReactNode }> = [
  { key: "workspace", label: "自动投递", shortcut: "⌘1", icon: <IconSendFlow size={15} /> },
  { key: "job-data", label: "沟通与进度", shortcut: "⌘2", icon: <IconKanbanFlow size={15} /> },
  { key: "config", label: "求职设置", shortcut: "⌘3", icon: <IconSliders size={15} /> },
];

const updateAt = <T,>(items: T[], index: number, next: Partial<T>) =>
  items.map((item, i) => (i === index ? { ...item, ...next } : item));

const moveAt = <T,>(items: T[], index: number, offset: -1 | 1) => {
  const target = index + offset;
  if (target < 0 || target >= items.length) return items;
  const next = [...items];
  [next[index], next[target]] = [next[target], next[index]];
  return next;
};

function isSameJsonPayload<T>(prev: T, next: T): boolean {
  if (prev === next) return true;
  return JSON.stringify(prev) === JSON.stringify(next);
}

function areStringArraysEqual(a?: string[] | null, b?: string[] | null): boolean {
  if (a === b) return true;
  const lenA = a?.length ?? 0;
  const lenB = b?.length ?? 0;
  if (lenA !== lenB) return false;
  if (lenA === 0) return true;
  for (let i = 0; i < lenA; i += 1) {
    if (a![i] !== b![i]) return false;
  }
  return true;
}

function areInterviewRoundsEqual(
  a?: InterviewRound[] | null,
  b?: InterviewRound[] | null,
): boolean {
  if (a === b) return true;
  const lenA = a?.length ?? 0;
  const lenB = b?.length ?? 0;
  if (lenA !== lenB) return false;
  if (lenA === 0) return true;
  for (let i = 0; i < lenA; i += 1) {
    const x = a![i];
    const y = b![i];
    if (x === y) continue;
    if (
      x.id !== y.id ||
      x.round_name !== y.round_name ||
      (x.scheduled_at ?? null) !== (y.scheduled_at ?? null) ||
      (x.interviewer ?? null) !== (y.interviewer ?? null) ||
      (x.meeting_link ?? null) !== (y.meeting_link ?? null) ||
      (x.outcome ?? null) !== (y.outcome ?? null) ||
      (x.notes ?? null) !== (y.notes ?? null)
    ) {
      return false;
    }
  }
  return true;
}

function areOfferPackagesEqual(
  a?: OfferPackage | null,
  b?: OfferPackage | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    (a.base_monthly_k ?? null) === (b.base_monthly_k ?? null) &&
    (a.months ?? null) === (b.months ?? null) &&
    (a.bonus_note ?? null) === (b.bonus_note ?? null) &&
    (a.equity_note ?? null) === (b.equity_note ?? null) &&
    (a.sign_on_note ?? null) === (b.sign_on_note ?? null) &&
    (a.commute_note ?? null) === (b.commute_note ?? null) &&
    (a.deadline ?? null) === (b.deadline ?? null)
  );
}

function areInterviewHintsEqual(
  a?: ExtractedInterviewHint | null,
  b?: ExtractedInterviewHint | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.suggested_time === b.suggested_time &&
    (a.meeting_link ?? null) === (b.meeting_link ?? null) &&
    a.source_excerpt === b.source_excerpt
  );
}

function areSiblingsEqual(
  a?: CrossPlatformSibling[] | null,
  b?: CrossPlatformSibling[] | null,
): boolean {
  if (a === b) return true;
  const lenA = a?.length ?? 0;
  const lenB = b?.length ?? 0;
  if (lenA !== lenB) return false;
  if (lenA === 0) return true;
  for (let i = 0; i < lenA; i += 1) {
    const x = a![i];
    const y = b![i];
    if (x === y) continue;
    if (
      x.id !== y.id ||
      x.platform !== y.platform ||
      x.title !== y.title ||
      (x.stage ?? null) !== (y.stage ?? null) ||
      x.is_rejected !== y.is_rejected ||
      x.created_at !== y.created_at
    ) {
      return false;
    }
  }
  return true;
}

function areCompanyReplyStatsEqual(
  a?: CompanyReplyStats | null,
  b?: CompanyReplyStats | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.total_jobs === b.total_jobs &&
    a.replied_jobs === b.replied_jobs &&
    a.rejected_jobs === b.rejected_jobs &&
    a.reply_rate === b.reply_rate
  );
}

function isJobListItemEqual(a: JobListItem, b: JobListItem): boolean {
  if (a === b) return true;
  return (
    a.id === b.id &&
    a.updated_at === b.updated_at &&
    a.created_at === b.created_at &&
    a.communication_status === b.communication_status &&
    a.effective_stage === b.effective_stage &&
    a.pipeline_stage === b.pipeline_stage &&
    a.unread_count === b.unread_count &&
    a.is_reply === b.is_reply &&
    a.is_send_resume === b.is_send_resume &&
    a.resume_delivery_pending === b.resume_delivery_pending &&
    a.latest_message === b.latest_message &&
    a.latest_message_at === b.latest_message_at &&
    a.latest_message_received === b.latest_message_received &&
    a.hr_read === b.hr_read &&
    a.platform_status_tag === b.platform_status_tag &&
    a.interview_at === b.interview_at &&
    a.notes === b.notes &&
    a.title === b.title &&
    a.company_name === b.company_name &&
    a.salary === b.salary &&
    a.location === b.location &&
    a.recruiter_active_time === b.recruiter_active_time &&
    a.pre_match_score === b.pre_match_score &&
    a.pre_match_reason === b.pre_match_reason &&
    a.search_query === b.search_query &&
    a.source_kind === b.source_kind &&
    a.greet_mode === b.greet_mode &&
    a.greet_variant === b.greet_variant &&
    a.detail === b.detail &&
    a.source_url === b.source_url &&
    areStringArraysEqual(a.tags, b.tags) &&
    areInterviewRoundsEqual(a.interview_rounds, b.interview_rounds) &&
    areOfferPackagesEqual(a.offer_package, b.offer_package) &&
    areInterviewHintsEqual(a.extracted_interview_hint, b.extracted_interview_hint) &&
    areSiblingsEqual(a.cross_platform_siblings, b.cross_platform_siblings) &&
    areCompanyReplyStatsEqual(a.company_reply_stats, b.company_reply_stats)
  );
}

/**
 * 按 id 做结构共享合并：未变更的岗位严格复用原对象引用，避免单条变动时
 * 全量 JobKanbanCard 的 React.memo 失效；全列表未变时直接返回旧数组引用。
 */
export function reconcileJobLists(
  prev: JobListItem[],
  next: JobListItem[],
): JobListItem[] {
  if (prev === next) return prev;
  if (prev.length === 0) return next;
  const prevById = new Map<string, JobListItem>();
  for (const item of prev) {
    prevById.set(item.id, item);
  }
  let allSame = prev.length === next.length;
  const merged = new Array<JobListItem>(next.length);
  for (let i = 0; i < next.length; i += 1) {
    const candidate = next[i];
    const existing = prevById.get(candidate.id);
    if (existing && isJobListItemEqual(existing, candidate)) {
      merged[i] = existing;
      if (allSame && prev[i] !== existing) {
        allSame = false;
      }
    } else {
      merged[i] = candidate;
      allSame = false;
    }
  }
  return allSame ? prev : merged;
}

function MainShell({
  config,
  update,
  save,
  status,
  message,
  dirty,
  importConfig,
  exportConfig,
  onConfigImported,
  themeMode,
  onCycleTheme,
}: {
  config: AppRuntimeConfig;
  update: (fn: (c: AppRuntimeConfig) => AppRuntimeConfig) => void;
  save: (next?: AppConfigSaveInput) => Promise<boolean>;
  status: "idle" | "loading" | "saved" | "error";
  message: string;
  dirty: boolean;
  importConfig: (path: string) => Promise<void>;
  exportConfig: (path: string) => Promise<void>;
  onConfigImported: () => Promise<void>;
  themeMode: ThemeMode;
  onCycleTheme: () => void;
}) {
  const [activeTab, setActiveTab] = useState<AppTabKey>("workspace");
  const [workspacePlatform, setWorkspacePlatform] = useState<RpaPlatform>("boss");
  const [environmentStates, setEnvironmentStates] = useState<
    Record<RpaPlatform, EnvironmentCheckState>
  >(createInitialEnvironmentStates);
  const [focusJobId, setFocusJobId] = useState<string | null>(null);
  const [inspectJobId, setInspectJobId] = useState<string | null>(null);
  const [openInsightsToken, setOpenInsightsToken] = useState(0);
  const [openAgendaToken, setOpenAgendaToken] = useState(0);
  const [cachedJobs, setCachedJobs] = useState<JobListItem[]>([]);
  const [jobsLoaded, setJobsLoaded] = useState(false);
  const [syncMetaList, setSyncMetaList] = useState<PlatformSyncMeta[]>([]);
  const [activeSyncCount, setActiveSyncCount] = useState(0);
  const [requestedQuickFilter, setRequestedQuickFilter] = useState<QuickFilter | null>(null);
  const [offerComparisonOpen, setOfferComparisonOpen] = useState(false);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [configTarget, setConfigTarget] = useState<{
    group: ConfigGroup;
    mode?: ConfigViewMode;
    jobFilterTab?: JobFilterTab;
    seq: number;
  }>({ group: "job", mode: "basic", seq: 0 });
  const [activeProfileId, setActiveProfileId] = useState(() => getDefaultJobProfile(config).id);
  const [reviewDrawerOpen, setReviewDrawerOpen] = useState(false);
  const [reviewDrawerMounted, setReviewDrawerMounted] = useState(false);
  const [auditDrawerOpen, setAuditDrawerOpen] = useState(false);
  const [auditDrawerMounted, setAuditDrawerMounted] = useState(false);
  const [decisionAuditTab, setDecisionAuditTab] = useState<"decisions" | "traces">("decisions");
  const [tasks, setTasks] = useState<JobTaskInfo[]>([]);
  const activeTabRef = useRef(activeTab);
  activeTabRef.current = activeTab;
  const configRef = useRef(config);
  configRef.current = config;
  const activeProfileIdRef = useRef(activeProfileId);
  activeProfileIdRef.current = activeProfileId;
  const statusRef = useRef(status);
  statusRef.current = status;
  const messageRef = useRef(message);
  messageRef.current = message;
  const saveRef = useRef(save);
  saveRef.current = save;
  const onCycleThemeRef = useRef(onCycleTheme);
  onCycleThemeRef.current = onCycleTheme;
  const taskRefreshPromiseRef = useRef<Promise<void> | null>(null);
  const jobsRefreshPromiseRef = useRef<Promise<void> | null>(null);
  const jobsRefreshDirtyRef = useRef(false);
  const { message: messageApi } = AntdApp.useApp();
  const manualReview = useManualReview();

  const unreadTotal = useMemo(
    () => cachedJobs.reduce((sum, item) => sum + Math.max(0, item.unread_count ?? 0), 0),
    [cachedJobs],
  );
  const syncing = activeSyncCount > 0;
  const hasRunningTask = useMemo(
    () => tasks.some((t) => isActiveJobTask(t) && t.status !== "paused_for_auth"),
    [tasks],
  );
  const isPollingActive = hasRunningTask || syncing;
  const hasRunningTaskRef = useRef(hasRunningTask);
  hasRunningTaskRef.current = hasRunningTask;

  const updateSyncRunningCount = useCallback((delta: 1 | -1) => {
    setActiveSyncCount((count) => Math.max(0, count + delta));
  }, []);

  const openReviewDrawer = useCallback(() => {
    setReviewDrawerMounted(true);
    setReviewDrawerOpen(true);
  }, []);

  const closeReviewDrawer = useCallback(() => {
    setReviewDrawerOpen(false);
  }, []);

  const openDecisionAudit = useCallback(() => {
    setDecisionAuditTab("decisions");
    setAuditDrawerMounted(true);
    setAuditDrawerOpen(true);
  }, []);

  const openAgentTraces = useCallback(() => {
    setDecisionAuditTab("traces");
    setAuditDrawerMounted(true);
    setAuditDrawerOpen(true);
  }, []);

  const closeAuditDrawer = useCallback(() => {
    setAuditDrawerOpen(false);
  }, []);

  const headerTaskCounts = useMemo(
    () => ({
      ...countJobTasks(tasks),
      pausedAuth: countPausedAuthTasks(tasks),
    }),
    [tasks],
  );

  const updateEnvironmentState = useCallback(
    (
      targetPlatform: RpaPlatform,
      updater:
        | EnvironmentCheckState
        | ((prev: EnvironmentCheckState) => EnvironmentCheckState),
    ) => {
      setEnvironmentStates((current) => ({
        ...current,
        [targetPlatform]:
          typeof updater === "function" ? updater(current[targetPlatform]) : updater,
      }));
    },
    [],
  );

  const refreshJobsAndSync = useCallback((): Promise<void> => {
    if (jobsRefreshPromiseRef.current) {
      jobsRefreshDirtyRef.current = true;
      return jobsRefreshPromiseRef.current;
    }

    const run = (async () => {
      do {
        jobsRefreshDirtyRef.current = false;
        try {
          const [jobsRes, syncRes] = await Promise.all([
            invoke<CommandResult<JobListItem[]>>("job_list_with_status"),
            invoke<CommandResult<PlatformSyncMeta[]>>("job_sync_status").catch(() => null),
          ]);
          if (jobsRes.success && jobsRes.data) {
            const sorted = [...jobsRes.data].sort((a, b) =>
              b.created_at.localeCompare(a.created_at),
            );
            setCachedJobs((prev) => reconcileJobLists(prev, sorted));
            setJobsLoaded(true);
          }
          if (syncRes?.success && syncRes.data) {
            const nextSyncMeta = syncRes.data;
            setSyncMetaList((prev) =>
              isSameJsonPayload(prev, nextSyncMeta) ? prev : nextSyncMeta,
            );
          }
        } catch {
          // ignore transient errors
        }
      } while (jobsRefreshDirtyRef.current);
    })();

    jobsRefreshPromiseRef.current = run;
    void run.finally(() => {
      if (jobsRefreshPromiseRef.current === run) {
        jobsRefreshPromiseRef.current = null;
      }
    });
    return run;
  }, []);

  useEffect(() => {
    void refreshJobsAndSync();
  }, [refreshJobsAndSync]);

  useJobDataRefresh(refreshJobsAndSync, isPollingActive ? 3000 : 20000);

  const prevHasRunningTaskRef = useRef(false);
  useEffect(() => {
    if (prevHasRunningTaskRef.current && !hasRunningTask) {
      void refreshJobsAndSync();
    }
    prevHasRunningTaskRef.current = hasRunningTask;
  }, [hasRunningTask, refreshJobsAndSync]);

  useEffect(() => {
    if (activeTab !== "job-data" && offerComparisonOpen) {
      setOfferComparisonOpen(false);
    }
  }, [activeTab, offerComparisonOpen]);

  const refreshTasks = useCallback((): Promise<void> => {
    if (taskRefreshPromiseRef.current) return taskRefreshPromiseRef.current;

    const request = (async () => {
      try {
        const res = await invoke<CommandResult<JobTaskOverview>>("get_job_task_status");
        if (res.success && res.data) {
          const nextTasks = res.data.tasks;
          setTasks((prev) => (isSameJsonPayload(prev, nextTasks) ? prev : nextTasks));
        }
      } catch {
        // ignore transient poll errors
      }
    })();

    taskRefreshPromiseRef.current = request;
    void request.then(() => {
      if (taskRefreshPromiseRef.current === request) {
        taskRefreshPromiseRef.current = null;
      }
    });
    return request;
  }, []);

  // 全局唯一任务状态轮询源：工作台与顶栏共享同一份任务列表，避免重复 IPC 轮询；窗口隐藏入托盘时暂停
  useEffect(() => {
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clearTimer = () => {
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
    };
    const poll = async () => {
      if (disposed || document.hidden) return;
      await refreshTasks();
      const nextDelay = hasRunningTaskRef.current
        ? 2000
        : activeTabRef.current === "workspace"
          ? 4000
          : 10000;
      if (!disposed && !document.hidden) {
        timer = setTimeout(() => void poll(), nextDelay);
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
  }, [refreshTasks]);

  useEffect(() => {
    if (activeTab === "workspace") {
      void refreshTasks();
    }
  }, [activeTab, refreshTasks]);

  const openInsights = useCallback(() => {
    setActiveTab("job-data");
    setOpenInsightsToken((token) => token + 1);
  }, []);

  const openInterviewAgenda = useCallback(() => {
    setActiveTab("job-data");
    setOpenAgendaToken((token) => token + 1);
  }, []);

  const openQuickFilter = useCallback((filter: QuickFilter) => {
    setRequestedQuickFilter(filter);
    setActiveTab("job-data");
  }, []);

  const clearRequestedQuickFilter = useCallback(() => setRequestedQuickFilter(null), []);

  const openOfferComparison = useCallback(() => {
    setOfferComparisonOpen(true);
    setActiveTab("job-data");
  }, []);

  const inspectJob = useCallback((jobId: string) => {
    setInspectJobId(jobId);
    setActiveTab("job-data");
  }, []);

  const clearInspectJob = useCallback(() => setInspectJobId(null), []);

  const sendDailyDigestNow = useCallback(async () => {
    const hide = messageApi.loading("正在生成并发送今日日报…", 0);
    try {
      const result = await invoke<CommandResult<string>>("send_daily_digest_now");
      hide();
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "发送今日日报失败"));
        return;
      }
      messageApi.success("今日日报已发送");
    } catch (error: unknown) {
      hide();
      messageApi.error(error instanceof Error ? error.message : "发送今日日报失败");
    }
  }, [messageApi]);

  const triggerPlatformSync = useCallback(
    async (targetPlatform: "boss" | "liepin" | "51job") => {
      const label =
        targetPlatform === "boss"
          ? "BOSS"
          : targetPlatform === "liepin"
            ? "猎聘"
            : "前程无忧";
      setActiveTab("job-data");
      const hide = messageApi.loading(`正在同步 ${label} 状态…`, 0);
      updateSyncRunningCount(1);
      try {
        const result = await invoke<CommandResult<SyncStatusSummary>>("sync_platform_status", {
          platform: targetPlatform,
        });
        hide();
        if (!result.success || !result.data) {
          messageApi.error(commandErrorMessage(result.error, `${label} 同步失败`));
          return;
        }
        const summary = result.data;
        const parts = [
          `扫描 ${summary.scanned}`,
          summary.updated > 0 ? `更新 ${summary.updated}` : "均已最新",
          summary.unread_total > 0 ? `未读 ${summary.unread_total}` : null,
        ].filter(Boolean);
        messageApi.success(`${label} 同步完成 · ${parts.join(" · ")}`);
        await refreshJobsAndSync();
      } catch (error: unknown) {
        hide();
        messageApi.error(error instanceof Error ? error.message : `${label} 同步失败`);
      } finally {
        updateSyncRunningCount(-1);
      }
    },
    [messageApi, refreshJobsAndSync, updateSyncRunningCount],
  );

  const stopAllTasks = useCallback(async () => {
    try {
      const result = await invoke<CommandResult<void>>("stop_job_task", {});
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "停止任务失败"));
        return;
      }
      await refreshTasks();
      messageApi.success("已发送停止全部任务请求");
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "停止任务失败");
    }
  }, [messageApi, refreshTasks]);

  // 监听系统托盘菜单事件
  useEffect(() => {
    const unsubscribe = listen<string | { action?: string }>("tray-action", (event) => {
      const action =
        typeof event.payload === "string" ? event.payload : event.payload?.action;
      if (action === "sync_boss") {
        void triggerPlatformSync("boss");
      } else if (action === "sync_liepin") {
        void triggerPlatformSync("liepin");
      } else if (action === "sync_51job" || action === "sync_job51") {
        void triggerPlatformSync("51job");
      } else if (action === "open_workspace") {
        setActiveTab("workspace");
      } else if (action === "open_jobs") {
        setActiveTab("job-data");
      } else if (action === "open_insights") {
        openInsights();
      } else if (action === "open_manual_review") {
        openReviewDrawer();
      } else if (action === "stop_all") {
        void stopAllTasks();
      }
    }).catch(() => null);
    return () => {
      void unsubscribe.then((unlisten) => unlisten?.());
    };
  }, [openInsights, openReviewDrawer, stopAllTasks, triggerPlatformSync]);

  // 桌面快捷键：Cmd/Ctrl + K 打开命令面板，Cmd/Ctrl + 1~3 快速切换顶层页签
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
      if (event.key.toLowerCase() === "k") {
        event.preventDefault();
        setCommandPaletteOpen((open) => !open);
        return;
      }
      if (event.shiftKey) return;
      const idx = Number(event.key) - 1;
      if (idx >= 0 && idx < tabs.length) {
        event.preventDefault();
        setActiveTab(tabs[idx].key);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const profiles = useMemo(() => getJobProfiles(config), [config]);
  const profilesRef = useRef(profiles);
  profilesRef.current = profiles;
  const llmConfigured = isLlmConfigured(config);
  const llmActive = isLlmActive(config);
  const activeProfile = useMemo(
    () => profiles.find((profile) => profile.id === activeProfileId) ?? getDefaultJobProfile(config),
    [activeProfileId, config, profiles],
  );
  activeProfileIdRef.current = activeProfile.id;
  const profileConfig = useMemo(
    () => ({
      ...config,
      job_profiles: profiles,
      default_job_profile_id: config.default_job_profile_id || getDefaultJobProfile(config).id,
      job_filter_config: activeProfile.job_filter_config,
      platform_filter_config: getPlatformFilterConfig(activeProfile),
      resume_config: activeProfile.resume_config,
      greet_config: activeProfile.greet_config,
      replay_config: activeProfile.replay_config,
      analysis_config: getAnalysisConfig(activeProfile),
    }),
    [activeProfile, config, profiles],
  );

  // 不完整的大模型服务会由 useAppConfig 标为校验错误，只留在内存中；用户补齐
  // 后状态恢复为 idle，下面的防抖保存会自动继续。
  useEffect(() => {
    if (!dirty || status === "loading" || status === "error") return;
    const timer = window.setTimeout(() => {
      void save();
    }, 700);
    return () => window.clearTimeout(timer);
  }, [dirty, save, status]);

  const navigate = useCallback((next: AppTabKey) => setActiveTab(next), []);
  const openConversation = useCallback((jobId: string) => {
    setFocusJobId(jobId);
    setActiveTab("job-data");
  }, []);
  const clearFocusJob = useCallback(() => setFocusJobId(null), []);
  const updateDesktopPrefs = useCallback(
    (next: { desktop_notifications_enabled?: boolean; close_to_tray?: boolean }) => {
      update((c) => ({ ...c, ...next }));
    },
    [update],
  );
  const desktopRuntimePrefs = useMemo(
    () => ({
      desktopNotificationsEnabled: isDesktopNotificationsEnabled(config),
      closeToTray: isCloseToTrayEnabled(config),
      updateDesktopPrefs,
    }),
    [config, updateDesktopPrefs],
  );
  const handleOpenConfig = useCallback(
    (
      group: ConfigGroup,
      mode?: ConfigViewMode,
      options?: { jobFilterTab?: JobFilterTab },
    ) => {
      setConfigTarget((prev) => ({
        group,
        mode,
        jobFilterTab: options?.jobFilterTab,
        seq: prev.seq + 1,
      }));
      setActiveTab("config");
    },
    [],
  );
  const openLlm = useCallback(() => handleOpenConfig("llm", "basic"), [handleOpenConfig]);
  const handleCycleTheme = useCallback(() => onCycleThemeRef.current(), []);
  const closeCommandPalette = useCallback(() => setCommandPaletteOpen(false), []);
  const handleSyncPlatformFromPalette = useCallback(
    (p: "boss" | "liepin" | "51job") => {
      void triggerPlatformSync(p);
    },
    [triggerPlatformSync],
  );
  const handleSendDailyDigestFromPalette = useCallback(() => {
    void sendDailyDigestNow();
  }, [sendDailyDigestNow]);
  const handleStopAllTasksFromPalette = useCallback(() => {
    void stopAllTasks();
  }, [stopAllTasks]);
  const handleSelectProfileFromPalette = useCallback(
    (profileId: string) => {
      setActiveProfileId(profileId);
      const matched = profilesRef.current.find((p) => p.id === profileId);
      if (matched) {
        messageApi.success(`已切换方案 · ${matched.name}`);
      }
    },
    [messageApi],
  );
  const handleAdjustAuditRule = useCallback(
    (category: string) => {
      const target = resolveSkipChipTarget(category) ?? {
        group: "job" as ConfigGroup,
        mode: "advanced" as ConfigViewMode,
        jobFilterTab: "guard" as JobFilterTab,
      };
      setAuditDrawerOpen(false);
      handleOpenConfig(target.group, target.mode, {
        jobFilterTab: target.jobFilterTab,
      });
    },
    [handleOpenConfig],
  );
  const merge = <K extends keyof AppRuntimeConfig>(key: K, next: Partial<AppRuntimeConfig[K]>) =>
    update((c) => ({ ...c, [key]: { ...(c[key] as object), ...next } }));
  const updateProfileById = useCallback(
    (profileId: string, mutate: (profile: JobProfile) => JobProfile) =>
      update((c) => {
        const currentProfiles = getJobProfiles(c);
        const exists = currentProfiles.some((profile) => profile.id === profileId);
        if (!exists) return c;
        const nextProfiles = currentProfiles.map((profile) =>
          profile.id === profileId ? mutate(profile) : profile,
        );
        return {
          ...c,
          job_profiles: nextProfiles,
          default_job_profile_id: c.default_job_profile_id || profileId,
        };
      }),
    [update],
  );
  const updateActiveProfile = useCallback(
    (mutate: (profile: JobProfile) => JobProfile) =>
      update((c) => {
        const currentProfiles = getJobProfiles(c);
        const selected =
          currentProfiles.find((profile) => profile.id === activeProfileIdRef.current) ??
          getDefaultJobProfile(c);
        const nextProfiles = currentProfiles.map((profile) =>
          profile.id === selected.id ? mutate(profile) : profile,
        );
        return {
          ...c,
          job_profiles: nextProfiles,
          default_job_profile_id: c.default_job_profile_id || selected.id,
        };
      }),
    [update],
  );
  const updateProfileSection = <
    K extends "job_filter_config" | "platform_filter_config" | "greet_config" | "replay_config" | "resume_config",
  >(
    key: K,
    next: Partial<JobProfile[K]>,
  ) => updateActiveProfile((profile) => ({ ...profile, [key]: { ...profile[key], ...next } }));
  const updatePlatformFilter = (next: Partial<PlatformFilterConfig>) =>
    updateActiveProfile((profile) => ({
      ...profile,
      platform_filter_config: {
        ...getPlatformFilterConfig(profile),
        ...next,
      },
    }));
  const updateAnalysis = (next: Partial<AnalysisConfig>) =>
    updateActiveProfile((profile) => ({
      ...profile,
      analysis_config: { ...getAnalysisConfig(profile), ...next },
    }));
  const updatePolling = (next: Partial<ReplyPollingConfig>) =>
    update((c) => ({ ...c, reply_polling_config: { ...getReplyPollingConfig(c), ...next } }));
  const updatePeriodicDelivery = (next: Partial<PeriodicDeliveryConfig>) =>
    update((c) => ({ ...c, periodic_delivery_config: { ...getPeriodicDeliveryConfig(c), ...next } }));
  const updateHumanize = (next: Partial<HumanizeConfig>) =>
    update((c) => ({ ...c, humanize_config: { ...getHumanizeConfig(c), ...next } }));
  const updateNotification = (next: Partial<NotificationConfig>) =>
    update((c) => ({ ...c, notification_config: { ...getNotificationConfig(c), ...next } }));
  const updateGlobalCompanyBlacklist = (companies: string[]) =>
    update((c) => ({
      ...c,
      global_company_blacklist: mergeUniqueKeywords([], companies),
    }));
  const importRulePack = (raw: string): { ok: boolean; message: string } => {
    try {
      const pack = parseSanitizedRulePack(raw);
      const { jobFilterPatch, globalBlacklist, addedCount } = mergeRulePackIntoConfig(
        profileConfig,
        pack,
      );
      update((c) => {
        const currentProfiles = getJobProfiles(c);
        const selected =
          currentProfiles.find((profile) => profile.id === activeProfileIdRef.current) ??
          getDefaultJobProfile(c);
        const nextProfiles = currentProfiles.map((profile) =>
          profile.id === selected.id
            ? {
                ...profile,
                job_filter_config: {
                  ...profile.job_filter_config,
                  ...jobFilterPatch,
                },
              }
            : profile,
        );
        return {
          ...c,
          global_company_blacklist: globalBlacklist,
          job_profiles: nextProfiles,
          default_job_profile_id: c.default_job_profile_id || selected.id,
        };
      });
      return {
        ok: true,
        message:
          addedCount > 0
            ? `已增量合并 ${addedCount} 条规则与黑名单配置`
            : "规则包中的条目均已存在",
      };
    } catch (error) {
      return {
        ok: false,
        message: error instanceof Error ? error.message : "规则包解析失败",
      };
    }
  };
  const blacklistCompany = useCallback(
    (companyName: string): { ok: boolean; warning?: string } => {
      const trimmed = companyName.trim();
      if (!trimmed) return { ok: false };
      const blocked = statusRef.current === "error";
      update((c) => ({
        ...c,
        global_company_blacklist: mergeUniqueKeywords(
          c.global_company_blacklist,
          [trimmed],
        ),
      }));
      if (blocked) {
        return {
          ok: false,
          warning: messageRef.current
            ? `已添加到待保存列表，但配置自动保存受阻：${messageRef.current}，请前往「求职设置」修正后保存`
            : "当前配置自动保存受阻，请先前往「求职设置」修正配置",
        };
      }
      return { ok: true };
    },
    [update],
  );
  const addExcludeKeyword = useCallback(
    (keyword: string): { ok: boolean; warning?: string } => {
      const trimmed = keyword.trim();
      if (!trimmed) return { ok: false };
      const blocked = statusRef.current === "error";
      updateActiveProfile((profile) => ({
        ...profile,
        job_filter_config: {
          ...profile.job_filter_config,
          exclude_keywords: mergeUniqueKeywords(
            profile.job_filter_config.exclude_keywords,
            [trimmed],
          ),
        },
      }));
      if (blocked) {
        return {
          ok: false,
          warning: messageRef.current
            ? `已添加到待保存列表，但配置自动保存受阻：${messageRef.current}，请前往「求职设置」修正后保存`
            : "当前配置自动保存受阻，请先前往「求职设置」修正配置",
        };
      }
      return { ok: true };
    },
    [updateActiveProfile],
  );
  const applyInsightRecommendation = useCallback(
    async (rec: OverviewRecommendation): Promise<boolean> => {
      const currentConfig = configRef.current;
      const currentProfiles = getJobProfiles(currentConfig);
      const currentActiveProfile =
        currentProfiles.find((profile) => profile.id === activeProfileIdRef.current) ??
        getDefaultJobProfile(currentConfig);
      const payload = rec.action_payload?.trim() ?? "";

      const persistProfileMutations = async (
        mutateProfiles: (latestProfiles: JobProfile[]) => JobProfile[],
        successMessage: string,
      ): Promise<boolean> => {
        const persisted = await saveRef.current((latestConfig) => {
          const latestProfiles = getJobProfiles(latestConfig);
          const nextProfiles = mutateProfiles(latestProfiles);
          const latestActive =
            nextProfiles.find((profile) => profile.id === activeProfileIdRef.current) ??
            getDefaultJobProfile(latestConfig);
          const defaultProfileId =
            latestConfig.default_job_profile_id || latestActive.id;
          const nextDefault =
            nextProfiles.find((profile) => profile.id === defaultProfileId) ??
            nextProfiles[0];
          return {
            ...latestConfig,
            job_profiles: nextProfiles,
            default_job_profile_id: defaultProfileId,
            ...(nextDefault
              ? {
                  job_filter_config: nextDefault.job_filter_config,
                  greet_config: nextDefault.greet_config,
                }
              : {}),
          };
        });
        if (!persisted) {
          messageApi.warning("配置保存受阻，请前往「求职设置」检查后重试");
          return false;
        }
        messageApi.success(successMessage);
        return true;
      };

      if (rec.kind === "promote_variant") {
        if (payload) {
          const findVariant = (profile: JobProfile) =>
            (profile.greet_config.variants ?? []).find(
              (v) => v.id === payload || v.name.trim() === payload,
            );
          const matchedProfiles = currentProfiles.filter((profile) =>
            Boolean(findVariant(profile)),
          );
          if (matchedProfiles.length > 0) {
            const firstMatched = findVariant(matchedProfiles[0])!;
            const matchedLabel = firstMatched.name.trim() || firstMatched.id;
            const matchedIdSet = new Set(matchedProfiles.map((profile) => profile.id));
            const successMsg =
              matchedProfiles.length > 1
                ? `已仅启用开场白变体「${matchedLabel}」 · ${matchedProfiles.length} 个方案`
                : `已仅启用开场白变体「${matchedLabel}」`;
            return persistProfileMutations(
              (latestProfiles) =>
                latestProfiles.map((profile) => {
                  if (!matchedIdSet.has(profile.id)) return profile;
                  const variants = profile.greet_config.variants ?? [];
                  const matched = findVariant(profile);
                  if (!matched) return profile;
                  return {
                    ...profile,
                    greet_config: {
                      ...profile.greet_config,
                      variants: variants.map((v) => ({
                        ...v,
                        enabled: v.id === matched.id,
                      })),
                    },
                  };
                }),
              successMsg,
            );
          }
        }
        handleOpenConfig("greet", "advanced");
        return false;
      }

      if (rec.kind === "pause_query") {
        if (payload) {
          const splitQueries = (raw: string | null | undefined) =>
            (raw ?? "")
              .split(/[,，、;\n]+/)
              .map((q) => q.trim())
              .filter(Boolean);
          const normalizedTarget = payload.toLowerCase();
          const updatedCount = currentProfiles.filter((profile) => {
            const currentQueries = splitQueries(profile.job_filter_config.query);
            return currentQueries.some((q) => q.toLowerCase() === normalizedTarget);
          }).length;
          if (updatedCount > 0) {
            const successMsg =
              updatedCount > 1
                ? `已移出搜索词「${payload}」 · ${updatedCount} 个方案`
                : `已移出搜索词「${payload}」`;
            return persistProfileMutations(
              (latestProfiles) =>
                latestProfiles.map((profile) => {
                  const currentQueries = splitQueries(profile.job_filter_config.query);
                  const remaining = currentQueries.filter(
                    (q) => q.toLowerCase() !== normalizedTarget,
                  );
                  if (remaining.length === currentQueries.length) return profile;
                  return {
                    ...profile,
                    job_filter_config: {
                      ...profile.job_filter_config,
                      query: remaining.join("、") || null,
                    },
                  };
                }),
              successMsg,
            );
          }
        }
        handleOpenConfig("job", "advanced");
        return false;
      }

      if (rec.kind === "lower_threshold" || rec.kind === "raise_threshold") {
        const targetProfileId = currentActiveProfile.id;
        const current =
          currentActiveProfile.job_filter_config.semantic_match_threshold ??
          DEFAULT_SEMANTIC_MATCH_THRESHOLD;
        const parsedPayload = Number(payload);
        const rawNext =
          payload &&
          Number.isFinite(parsedPayload) &&
          parsedPayload >= MIN_SEMANTIC_MATCH_THRESHOLD
            ? Math.round(parsedPayload)
            : rec.kind === "lower_threshold"
              ? current - 5
              : current + 5;
        const next = Math.min(
          MAX_SEMANTIC_MATCH_THRESHOLD,
          Math.max(MIN_SEMANTIC_MATCH_THRESHOLD, rawNext),
        );
        const successMsg =
          rec.kind === "raise_threshold" &&
          !currentActiveProfile.job_filter_config.enable_semantic_filter
            ? `已开启 AI 初筛并将阈值调整为 ${next} 分`
            : `AI 初筛阈值已调整为 ${next} 分`;
        return persistProfileMutations(
          (latestProfiles) =>
            latestProfiles.map((profile) =>
              profile.id === targetProfileId
                ? {
                    ...profile,
                    job_filter_config: {
                      ...profile.job_filter_config,
                      semantic_match_threshold: next,
                      ...(rec.kind === "raise_threshold"
                        ? { enable_semantic_filter: true }
                        : {}),
                    },
                  }
                : profile,
            ),
          successMsg,
        );
      }

      handleOpenConfig("job", "advanced");
      return false;
    },
    [handleOpenConfig, messageApi],
  );

  const updateProfiles = (nextProfiles: JobProfile[], defaultId = config.default_job_profile_id) =>
    update((c) => ({
      ...c,
      job_profiles: nextProfiles,
      default_job_profile_id: defaultId || nextProfiles[0]?.id || "default",
    }));
  const createProfile = (
    source: JobProfile,
    suffix = "新方案",
    meta?: Pick<JobProfile, "name" | "description">,
  ) => {
    const id = globalThis.crypto?.randomUUID?.() ?? `profile-${Date.now()}`;
    const copied = copyJobProfile(source, id, suffix);
    const next = meta ? { ...copied, ...meta } : copied;
    updateProfiles([...profiles, next]);
    setActiveProfileId(id);
  };

  const buildConfigCenterValue = (): ConfigCenterContextValue => ({
    state: {
      config: profileConfig,
      status,
      message,
      dirty,
    },
    navigation: {
      initialGroup: configTarget.group,
      initialMode: configTarget.mode,
      initialJobFilterTab: configTarget.jobFilterTab,
      navigationSeq: configTarget.seq,
      onOpenLlmConfig: openLlm,
      onOpenAgentTraces: openAgentTraces,
    },
    profiles: {
      activeProfileId: activeProfile.id,
      onSelectProfile: setActiveProfileId,
      onCreateProfile: (meta) => createProfile(getDefaultJobProfile(config), "新方案", meta),
      onDuplicateProfile: () => createProfile(activeProfile, "副本"),
      onUpdateProfileMeta: (next) =>
        updateActiveProfile((profile) => ({ ...profile, ...next })),
      onSetDefaultProfile: () => updateProfiles(profiles, activeProfile.id),
      onArchiveProfile: () => {
        updateProfiles(
          profiles.map((profile) =>
            profile.id === activeProfile.id ? { ...profile, archived: true } : profile,
          ),
        );
        setActiveProfileId(
          selectProfileAfterRemoval(profiles, activeProfile.id)?.id ??
            getDefaultJobProfile(config).id,
        );
      },
      onDeleteProfile: () => {
        const next = profiles.filter((profile) => profile.id !== activeProfile.id);
        updateProfiles(next);
        setActiveProfileId(selectProfileAfterRemoval(profiles, activeProfile.id)?.id ?? "default");
      },
      updateProfileById,
    },
    llm: {
      updateLlm: (llm_config) => update((c) => ({ ...c, llm_config })),
      persistLlm: async (llm_config) => save((current) => ({ ...current, llm_config })),
      updateLlmEnabled: (llm_enabled) => update((c) => ({ ...c, llm_enabled })),
      updateLlmFallbacks: (llm_fallbacks) => update((c) => ({ ...c, llm_fallbacks })),
      updateLlmRetryConfig: (llm_retry_config) => update((c) => ({ ...c, llm_retry_config })),
      persistConfig: () => save(),
    },
    filters: {
      updateJobFilter: (v: Partial<JobFilterConfig>) => updateProfileSection("job_filter_config", v),
      updateGlobalCompanyBlacklist,
      importRulePack,
      updatePlatformFilter,
      updateRule: (i: number, v: Partial<RegexRule>) =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: updateAt(p.job_filter_config.regex_rules, i, v),
          },
        })),
      addRule: () =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: [
              ...p.job_filter_config.regex_rules,
              { name: "", pattern: "", target: "All", mode: "ACCEPT" },
            ],
          },
        })),
      addRules: (rules: RegexRule[]) =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: [...p.job_filter_config.regex_rules, ...rules],
          },
        })),
      removeRule: (i: number) =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: p.job_filter_config.regex_rules.filter((_, x) => x !== i),
          },
        })),
    },
    messaging: {
      updateGreet: (v: Partial<GreetConfig>) => updateProfileSection("greet_config", v),
      updateGreetDefaultResource: (i: number, v: Partial<GreetResource>) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: updateAt(p.greet_config.default_template, i, v),
          },
        })),
      addGreetDefaultResource: (
        resourceType: GreetResource["resource_type"] = "Text",
        content = "",
      ) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: [
              ...p.greet_config.default_template,
              { resource_type: resourceType, content, enabled: true },
            ],
          },
        })),
      moveGreetDefaultResource: (i: number, offset: -1 | 1) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: moveAt(p.greet_config.default_template, i, offset),
          },
        })),
      removeGreetDefaultResource: (i: number) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: p.greet_config.default_template.filter((_, x) => x !== i),
          },
        })),
      updateReplay: (v: Partial<ReplayConfig>) => updateProfileSection("replay_config", v),
      updateReplyTemplate: (i: number, v: Partial<ReplyTemplate>) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: { ...p.replay_config, templates: updateAt(p.replay_config.templates, i, v) },
        })),
      addReplyTemplate: () =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: [
              ...p.replay_config.templates,
              {
                regex_rule: { name: "", pattern: "", limit: DEFAULT_REGEX_RULE_LIMIT },
                content: [{ resource_type: "Text", content: "" }],
              },
            ],
          },
        })),
      removeReplyTemplate: (i: number) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.filter((_, x) => x !== i),
          },
        })),
      updateReplyResource: (ti: number, ri: number, v: Partial<ReplyResource>) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.map((t, i) =>
              i === ti ? { ...t, content: updateAt(t.content, ri, v) } : t,
            ),
          },
        })),
      addReplyResource: (ti: number) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.map((t, i) =>
              i === ti ? { ...t, content: [...t.content, { resource_type: "Text", content: "" }] } : t,
            ),
          },
        })),
      removeReplyResource: (ti: number, ri: number) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.map((t, i) =>
              i === ti ? { ...t, content: t.content.filter((_, x) => x !== ri) } : t,
            ),
          },
        })),
    },
    runtime: {
      updateAnalysis,
      updatePolling,
      updatePeriodicDelivery,
      updateHumanize,
      updateNotification,
      updateBrowser: (v: Partial<BrowserConfig>) => merge("browser_config", v),
      updateResume: (v: Partial<ResumeConfig>) => updateProfileSection("resume_config", v),
    },
    io: {
      importConfig,
      exportConfig,
      onConfigImported,
    },
  });

  const content =
    activeTab === "workspace" ? (
      <WorkspacePage
        config={config}
        platform={workspacePlatform}
        onPlatformChange={setWorkspacePlatform}
        activeProfileId={activeProfile.id}
        onSelectProfile={setActiveProfileId}
        environmentStates={environmentStates}
        onEnvironmentStateChange={updateEnvironmentState}
        onNavigate={navigate}
        onOpenInsights={openInsights}
        onOpenQuickFilter={openQuickFilter}
        onOpenConfig={handleOpenConfig}
        onOpenConversation={openConversation}
        pendingReviewCount={manualReview.records.length}
        onOpenManualReview={openReviewDrawer}
        onBlacklistCompany={blacklistCompany}
        onAddExcludeKeyword={addExcludeKeyword}
        externalTasks={tasks}
        onRefreshExternalTasks={refreshTasks}
        externalJobs={cachedJobs}
        externalSyncMetaList={syncMetaList}
        onRefreshExternalJobs={refreshJobsAndSync}
        isPollingActive={isPollingActive}
      />
    ) : activeTab === "job-data" ? (
      <Suspense fallback={tabFallback}>
        <JobDataPage
          aiConfigured={llmActive}
          llmConfigured={llmConfigured}
          onConfigureAi={openLlm}
          focusJobId={focusJobId}
          onFocusHandled={clearFocusJob}
          highMatchScore={getAnalysisConfig(activeProfile).high_match_score}
          onBlacklistCompany={blacklistCompany}
          openInsightsToken={openInsightsToken}
          openAgendaToken={openAgendaToken}
          inspectJobId={inspectJobId}
          onInspectHandled={clearInspectJob}
          onConfigRefresh={onConfigImported}
          externalJobs={cachedJobs}
          externalJobsLoaded={jobsLoaded}
          onExternalJobsChange={setCachedJobs}
          externalSyncMetaList={syncMetaList}
          onRefreshExternalJobs={refreshJobsAndSync}
          isPollingActive={isPollingActive}
          externalSyncing={syncing}
          onSyncRunningChange={updateSyncRunningCount}
          onApplyRecommendation={applyInsightRecommendation}
          requestedQuickFilter={requestedQuickFilter}
          onRequestedQuickFilterHandled={clearRequestedQuickFilter}
          externalOfferDrawerOpen={offerComparisonOpen}
          onExternalOfferDrawerOpenChange={setOfferComparisonOpen}
        />
      </Suspense>
    ) : (
      <DesktopRuntimePrefsContext.Provider value={desktopRuntimePrefs}>
        <ConfigCenterProvider value={buildConfigCenterValue()}>
          <Suspense fallback={tabFallback}>
            <ConfigPage />
          </Suspense>
        </ConfigCenterProvider>
      </DesktopRuntimePrefsContext.Provider>
    );

  const themeIcon =
    themeMode === "dark" ? (
      <IconMoon size={15} />
    ) : themeMode === "light" ? (
      <IconSun size={15} />
    ) : (
      <IconSystemTheme size={15} />
    );

  return (
    <main className="app-shell">
      <header className="app-header">
        <div className="app-brand">
          <OfferFlowLogo size={32} className="app-brand-logo" />
          <div className="app-brand-info">
            <Typography.Title level={5} className="app-title">
              OfferFlow
            </Typography.Title>
            <span className="app-brand-subtitle">自动投递管家</span>
          </div>
        </div>
        <nav className="of-nav-pill" aria-label="主导航">
          {tabs.map((item) => {
            const active = activeTab === item.key;
            return (
              <button
                key={item.key}
                type="button"
                aria-current={active ? "page" : undefined}
                title={`${item.label} ${item.shortcut}`}
                className={`of-nav-btn${active ? " is-active" : ""}`}
                onClick={() => void navigate(item.key)}
              >
                {item.icon}
                <span>{item.label}</span>
                {item.key === "job-data" && unreadTotal > 0 && (
                  <span className="of-nav-badge" aria-label={`未读 ${unreadTotal}`}>
                    {unreadTotal > 99 ? "99+" : unreadTotal}
                  </span>
                )}
              </button>
            );
          })}
        </nav>
        <div className="app-header-actions">
          {headerTaskCounts.active > 0 && (
            <Tooltip title="点击返回「自动投递」查看实时进度">
              <button
                type="button"
                className={`header-status-pill ${
                  headerTaskCounts.pausedAuth > 0 && headerTaskCounts.running === 0
                    ? "is-paused-auth"
                    : "is-running"
                }`}
                onClick={() => navigate("workspace")}
              >
                <span className="of-pulse-dot" />
                <span>
                  {[
                    headerTaskCounts.running > 0 ? `运行中 ${headerTaskCounts.running}` : null,
                    headerTaskCounts.queued > 0 ? `排队 ${headerTaskCounts.queued}` : null,
                    headerTaskCounts.pausedAuth > 0
                      ? `登录已失效 ${headerTaskCounts.pausedAuth}`
                      : null,
                  ]
                    .filter(Boolean)
                    .join(" · ") || `进行中 ${headerTaskCounts.active}`}
                </span>
              </button>
            </Tooltip>
          )}
          <Tooltip
            title={
              manualReview.records.length > 0
                ? `${manualReview.records.length} 条待接手会话`
                : "待接手会话"
            }
          >
            <button
              type="button"
              className={`header-status-pill${manualReview.records.length > 0 ? " is-urgent" : ""}`}
              onClick={openReviewDrawer}
            >
              <Badge count={manualReview.records.length} size="small" offset={[2, -2]}>
                <IconBellAlert size={14} />
              </Badge>
              <span>待接手</span>
            </button>
          </Tooltip>
          <Tooltip title="命令面板">
            <button
              type="button"
              className="header-cmdk-btn"
              aria-label="打开命令面板"
              onClick={() => setCommandPaletteOpen(true)}
            >
              ⌘K
            </button>
          </Tooltip>
          <Tooltip title={`外观 · ${THEME_MODE_LABELS[themeMode]}`}>
            <button
              type="button"
              className="header-icon-btn"
              aria-label={`切换主题，当前为${THEME_MODE_LABELS[themeMode]}`}
              onClick={onCycleTheme}
            >
              {themeIcon}
            </button>
          </Tooltip>
        </div>
      </header>
      <section className={`app-content${activeTab === "config" ? " is-frameless" : ""}`}>
        <ErrorBoundary variant="section" resetKey={activeTab}>
          {content}
        </ErrorBoundary>
      </section>
      {commandPaletteOpen && (
        <ErrorBoundary variant="section" resetKey="command-palette" onReset={closeCommandPalette}>
          <Suspense fallback={null}>
            <CommandPalette
              open={commandPaletteOpen}
              onClose={closeCommandPalette}
              profiles={profiles}
              activeProfileId={activeProfile.id}
              jobs={cachedJobs}
              onSyncPlatform={handleSyncPlatformFromPalette}
              onOpenInsights={openInsights}
              onOpenManualReview={openReviewDrawer}
              onOpenQuickFilter={openQuickFilter}
              onOpenInterviewAgenda={openInterviewAgenda}
              onOpenOfferComparison={openOfferComparison}
              onOpenDecisionAudit={openDecisionAudit}
              onSendDailyDigest={handleSendDailyDigestFromPalette}
              onStopAllTasks={handleStopAllTasksFromPalette}
              onCycleTheme={handleCycleTheme}
              onNavigateTab={navigate}
              onSelectProfile={handleSelectProfileFromPalette}
              onInspectJob={inspectJob}
            />
          </Suspense>
        </ErrorBoundary>
      )}
      {reviewDrawerMounted && (
        <ErrorBoundary variant="section" resetKey={reviewDrawerOpen ? "review-open" : "review-closed"} onReset={closeReviewDrawer}>
          <Suspense fallback={null}>
            <ManualReviewDrawer
              open={reviewDrawerOpen}
              onClose={closeReviewDrawer}
              records={manualReview.records}
              loading={manualReview.loading}
              onResolve={(record) => void manualReview.resolve(record)}
              onClear={() => void manualReview.clear()}
              onRefresh={() => void manualReview.refresh()}
              onOpenConversation={(jobId) => {
                setReviewDrawerOpen(false);
                openConversation(jobId);
              }}
            />
          </Suspense>
        </ErrorBoundary>
      )}
      {auditDrawerMounted && (
        <ErrorBoundary variant="section" resetKey={auditDrawerOpen ? "audit-open" : "audit-closed"} onReset={closeAuditDrawer}>
          <Suspense fallback={null}>
            <DecisionAuditDrawer
              open={auditDrawerOpen}
              onClose={closeAuditDrawer}
              initialTab={decisionAuditTab}
              globalCompanyBlacklist={config.global_company_blacklist}
              onBlacklistCompany={blacklistCompany}
              onAddExcludeKeyword={addExcludeKeyword}
              onAdjustRule={handleAdjustAuditRule}
            />
          </Suspense>
        </ErrorBoundary>
      )}
    </main>
  );
}

export default function App() {
  const app = useAppConfig();
  const { mode: themeMode, isDark, cycleMode } = useThemeMode();
  const antdConfigTheme = useMemo(
    () => ({
      algorithm: isDark ? antdTheme.darkAlgorithm : antdTheme.defaultAlgorithm,
      token: {
        colorPrimary: isDark ? "#6366f1" : "#4f46e5",
        borderRadius: 10,
        fontFamily:
          "-apple-system, BlinkMacSystemFont, 'SF Pro Text', 'SF Pro Display', 'Inter', 'PingFang SC', 'Segoe UI', Roboto, sans-serif",
        ...(isDark
          ? {
              colorBgContainer: "#11141d",
              colorBgElevated: "#181d2b",
              colorTextBase: "#f3f5fa",
              colorTextSecondary: "#98a4bc",
              colorBorder: "rgba(255, 255, 255, 0.09)",
            }
          : {
              colorBgContainer: "#ffffff",
              colorTextBase: "#0c111d",
              colorTextSecondary: "#5b677f",
            }),
      },
      components: {
        Card: {
          paddingLG: 20,
        },
        Button: {
          borderRadius: 9,
          fontWeight: 500,
        },
        Tabs: {
          cardBg: isDark ? "#0d1018" : "#f7f8fb",
        },
        Slider: {
          railSize: 6,
          handleSize: 12,
          handleSizeHover: 14,
          handleLineWidth: 3,
          handleLineWidthHover: 4,
          railBg: isDark ? "#283044" : "#e2e6f0",
          railHoverBg: isDark ? "#3b4661" : "#cbd3e3",
          trackBg: isDark ? "#6366f1" : "#4f46e5",
          trackHoverBg: isDark ? "#818cf8" : "#4338ca",
        },
      },
    }),
    [isDark],
  );
  if (app.status === "loading" && !app.config) {
    return (
      <main className="app-loading">
        <Spin size="large" description="正在加载本地配置" />
      </main>
    );
  }
  if (!app.config) {
    return (
      <main className="app-loading">
        <Alert
          type="error"
          showIcon
          title="无法加载本地配置"
          description={app.message}
          action={<Button onClick={() => void app.load()}>重试</Button>}
        />
      </main>
    );
  }

  return (
    <ConfigProvider theme={antdConfigTheme} locale={zhCN}>
      <AntdApp>
        <ErrorBoundary variant="app">
          <UpdaterProvider>
            <AutoUpdaterModal />
            {!app.config.onboarding_completed ? (
              <Suspense
                fallback={
                  <main className="app-loading">
                    <Spin size="large" />
                  </main>
                }
              >
                <Onboarding config={app.config} onFinish={app.save} />
              </Suspense>
            ) : (
              <MainShell
                config={app.config}
                update={app.updateConfig}
                save={app.save}
                status={app.status}
                message={app.message}
                dirty={app.dirty}
                importConfig={app.importConfig}
                exportConfig={app.exportConfig}
                onConfigImported={app.load}
                themeMode={themeMode}
                onCycleTheme={cycleMode}
              />
            )}
          </UpdaterProvider>
        </ErrorBoundary>
      </AntdApp>
    </ConfigProvider>
  );
}
