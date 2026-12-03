import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Alert, App as AntdApp, Badge, Button, ConfigProvider, Spin, Tooltip, Typography, theme as antdTheme } from "antd";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./App.css";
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
import { useAppConfig } from "@/hooks/useAppConfig";
import { useJobDataRefresh } from "@/hooks/useJobDataRefresh";
import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import { mergeRulePackIntoConfig, parseSanitizedRulePack } from "@/lib/rule-pack";
import { THEME_MODE_LABELS, useThemeMode, type ThemeMode } from "@/lib/theme";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type {
  JobListItem,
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
import { DesktopRuntimePrefsContext } from "@/view/config/NotificationSection";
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

function areJobListsEqual(prev: JobListItem[], next: JobListItem[]): boolean {
  if (prev === next) return true;
  if (prev.length !== next.length) return false;
  for (let i = 0; i < prev.length; i += 1) {
    const a = prev[i];
    const b = next[i];
    if (a === b) continue;
    if (
      a.id !== b.id ||
      a.updated_at !== b.updated_at ||
      a.created_at !== b.created_at ||
      a.communication_status !== b.communication_status ||
      a.effective_stage !== b.effective_stage ||
      a.pipeline_stage !== b.pipeline_stage ||
      a.unread_count !== b.unread_count ||
      a.is_reply !== b.is_reply ||
      a.is_send_resume !== b.is_send_resume ||
      a.resume_delivery_pending !== b.resume_delivery_pending ||
      a.latest_message !== b.latest_message ||
      a.latest_message_at !== b.latest_message_at ||
      a.latest_message_received !== b.latest_message_received ||
      a.platform_status_tag !== b.platform_status_tag ||
      a.interview_at !== b.interview_at ||
      a.notes !== b.notes ||
      a.title !== b.title ||
      a.company_name !== b.company_name ||
      a.salary !== b.salary ||
      a.location !== b.location ||
      a.recruiter_active_time !== b.recruiter_active_time ||
      a.pre_match_score !== b.pre_match_score ||
      a.pre_match_reason !== b.pre_match_reason ||
      a.search_query !== b.search_query ||
      a.greet_mode !== b.greet_mode ||
      a.greet_variant !== b.greet_variant ||
      a.detail !== b.detail ||
      a.source_url !== b.source_url ||
      JSON.stringify(a.interview_rounds ?? null) !== JSON.stringify(b.interview_rounds ?? null) ||
      JSON.stringify(a.offer_package ?? null) !== JSON.stringify(b.offer_package ?? null) ||
      JSON.stringify(a.extracted_interview_hint ?? null) !==
        JSON.stringify(b.extracted_interview_hint ?? null) ||
      JSON.stringify(a.cross_platform_siblings ?? null) !==
        JSON.stringify(b.cross_platform_siblings ?? null) ||
      JSON.stringify(a.company_reply_stats ?? null) !==
        JSON.stringify(b.company_reply_stats ?? null)
    ) {
      return false;
    }
  }
  return true;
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
  save: (next?: AppRuntimeConfig) => Promise<boolean>;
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
  const [tasks, setTasks] = useState<JobTaskInfo[]>([]);
  const activeTabRef = useRef(activeTab);
  activeTabRef.current = activeTab;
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

  const openDecisionAudit = useCallback(() => {
    setAuditDrawerMounted(true);
    setAuditDrawerOpen(true);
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
            setCachedJobs((prev) => (areJobListsEqual(prev, sorted) ? prev : sorted));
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

  // 全局唯一任务状态轮询源：工作台与顶栏共享同一份任务列表，避免重复 IPC 轮询
  useEffect(() => {
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      await refreshTasks();
      const nextDelay = hasRunningTaskRef.current
        ? 2000
        : activeTabRef.current === "workspace"
          ? 4000
          : 10000;
      if (!disposed) timer = setTimeout(() => void poll(), nextDelay);
    };
    void poll();
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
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

  const openQuickFilter = useCallback((filter: "silent" | "unread") => {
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
            : "51job";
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

  const profiles = getJobProfiles(config);
  const llmConfigured = isLlmConfigured(config);
  const llmActive = isLlmActive(config);
  const activeProfile =
    profiles.find((profile) => profile.id === activeProfileId) ?? getDefaultJobProfile(config);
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

  const navigate = (next: AppTabKey) => setActiveTab(next);
  const openConversation = (jobId: string) => {
    setFocusJobId(jobId);
    setActiveTab("job-data");
  };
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
  const openConfig = (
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
  };
  const openLlm = () => openConfig("llm", "basic");
  const merge = <K extends keyof AppRuntimeConfig>(key: K, next: Partial<AppRuntimeConfig[K]>) =>
    update((c) => ({ ...c, [key]: { ...(c[key] as object), ...next } }));
  const updateActiveProfile = (mutate: (profile: JobProfile) => JobProfile) =>
    update((c) => {
      const currentProfiles = getJobProfiles(c);
      const selected =
        currentProfiles.find((profile) => profile.id === activeProfileId) ?? getDefaultJobProfile(c);
      const nextProfiles = currentProfiles.map((profile) =>
        profile.id === selected.id ? mutate(profile) : profile,
      );
      return {
        ...c,
        job_profiles: nextProfiles,
        default_job_profile_id: c.default_job_profile_id || selected.id,
      };
    });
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
          currentProfiles.find((profile) => profile.id === activeProfileId) ??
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
  const blacklistCompany = (companyName: string): { ok: boolean; warning?: string } => {
    const trimmed = companyName.trim();
    if (!trimmed) return { ok: false };
    const blocked = status === "error";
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
        warning: message
          ? `已添加到待保存列表，但配置自动保存受阻：${message}，请前往「求职设置」修正后保存`
          : "当前配置自动保存受阻，请先前往「求职设置」修正配置",
      };
    }
    return { ok: true };
  };
  const addExcludeKeyword = (keyword: string): { ok: boolean; warning?: string } => {
    const trimmed = keyword.trim();
    if (!trimmed) return { ok: false };
    const blocked = status === "error";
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
        warning: message
          ? `已添加到待保存列表，但配置自动保存受阻：${message}，请前往「求职设置」修正后保存`
          : "当前配置自动保存受阻，请先前往「求职设置」修正配置",
      };
    }
    return { ok: true };
  };
  const applyInsightRecommendation = (rec: OverviewRecommendation) => {
    const payload = rec.action_payload?.trim() ?? "";

    if (rec.kind === "promote_variant") {
      const variants = activeProfile.greet_config.variants ?? [];
      const matched = payload
        ? variants.find(
            (v) => v.id === payload || v.name.trim() === payload,
          )
        : undefined;
      if (matched) {
        updateProfileSection("greet_config", {
          variants: variants.map((v) => ({
            ...v,
            enabled: v.id === matched.id,
          })),
        });
        messageApi.success(`已仅启用开场白变体「${matched.name || matched.id}」`);
      } else {
        openConfig("greet", "advanced");
      }
      return;
    }

    if (rec.kind === "pause_query") {
      const currentQueries = (activeProfile.job_filter_config.query ?? "")
        .split(/[,，、;\n]+/)
        .map((q) => q.trim())
        .filter(Boolean);
      const remaining = payload
        ? currentQueries.filter(
            (q) => q.toLowerCase() !== payload.toLowerCase(),
          )
        : currentQueries;
      if (payload && remaining.length < currentQueries.length) {
        updateProfileSection("job_filter_config", {
          query: remaining.join("、") || null,
        });
        messageApi.success(`已移出搜索词「${payload}」`);
      } else {
        openConfig("job", "advanced");
      }
      return;
    }

    if (rec.kind === "lower_threshold" || rec.kind === "raise_threshold") {
      const current =
        activeProfile.job_filter_config.semantic_match_threshold ??
        DEFAULT_SEMANTIC_MATCH_THRESHOLD;
      const parsedPayload = Number(payload);
      const rawNext =
        payload && Number.isFinite(parsedPayload) && parsedPayload >= MIN_SEMANTIC_MATCH_THRESHOLD
          ? Math.round(parsedPayload)
          : rec.kind === "lower_threshold"
            ? current - 5
            : current + 5;
      const next = Math.min(
        MAX_SEMANTIC_MATCH_THRESHOLD,
        Math.max(MIN_SEMANTIC_MATCH_THRESHOLD, rawNext),
      );
      updateProfileSection("job_filter_config", {
        semantic_match_threshold: next,
      });
      messageApi.success(`AI 初筛阈值已调整为 ${next} 分`);
      return;
    }

    openConfig("job", "advanced");
  };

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

  const configPage = (
    <ConfigPage
      config={profileConfig}
      status={status}
      message={message}
      dirty={dirty}
      initialGroup={configTarget.group}
      initialMode={configTarget.mode}
      initialJobFilterTab={configTarget.jobFilterTab}
      navigationSeq={configTarget.seq}
      activeProfileId={activeProfile.id}
      onSelectProfile={setActiveProfileId}
      onCreateProfile={(meta) => createProfile(getDefaultJobProfile(config), "新方案", meta)}
      onDuplicateProfile={() => createProfile(activeProfile, "副本")}
      onUpdateProfileMeta={(next) => updateActiveProfile((profile) => ({ ...profile, ...next }))}
      onSetDefaultProfile={() => updateProfiles(profiles, activeProfile.id)}
      onArchiveProfile={() => {
        updateProfiles(
          profiles.map((profile) =>
            profile.id === activeProfile.id ? { ...profile, archived: true } : profile,
          ),
        );
        setActiveProfileId(
          selectProfileAfterRemoval(profiles, activeProfile.id)?.id ??
            getDefaultJobProfile(config).id,
        );
      }}
      onDeleteProfile={() => {
        const next = profiles.filter((profile) => profile.id !== activeProfile.id);
        updateProfiles(next);
        setActiveProfileId(selectProfileAfterRemoval(profiles, activeProfile.id)?.id ?? "default");
      }}
      onOpenLlmConfig={openLlm}
      updateLlm={(llm_config) => update((c) => ({ ...c, llm_config }))}
      persistLlm={async (llm_config) => save({ ...config, llm_config })}
      updateLlmEnabled={(llm_enabled) => update((c) => ({ ...c, llm_enabled }))}
      updateLlmFallbacks={(llm_fallbacks) => update((c) => ({ ...c, llm_fallbacks }))}
      updateLlmRetryConfig={(llm_retry_config) => update((c) => ({ ...c, llm_retry_config }))}
      persistConfig={() => save()}
      updateJobFilter={(v: Partial<JobFilterConfig>) => updateProfileSection("job_filter_config", v)}
      updateGlobalCompanyBlacklist={updateGlobalCompanyBlacklist}
      importRulePack={importRulePack}
      updatePlatformFilter={updatePlatformFilter}
      updateGreet={(v: Partial<GreetConfig>) => updateProfileSection("greet_config", v)}
      updateGreetDefaultResource={(i: number, v: Partial<GreetResource>) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: updateAt(p.greet_config.default_template, i, v),
          },
        }))
      }
      addGreetDefaultResource={(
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
        }))
      }
      moveGreetDefaultResource={(i: number, offset: -1 | 1) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: moveAt(p.greet_config.default_template, i, offset),
          },
        }))
      }
      removeGreetDefaultResource={(i: number) =>
        updateActiveProfile((p) => ({
          ...p,
          greet_config: {
            ...p.greet_config,
            default_template: p.greet_config.default_template.filter((_, x) => x !== i),
          },
        }))
      }
      updateReplay={(v: Partial<ReplayConfig>) => updateProfileSection("replay_config", v)}
      updateReplyTemplate={(i: number, v: Partial<ReplyTemplate>) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: { ...p.replay_config, templates: updateAt(p.replay_config.templates, i, v) },
        }))
      }
      addReplyTemplate={() =>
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
        }))
      }
      removeReplyTemplate={(i: number) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.filter((_, x) => x !== i),
          },
        }))
      }
      updateReplyResource={(ti: number, ri: number, v: Partial<ReplyResource>) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.map((t, i) =>
              i === ti ? { ...t, content: updateAt(t.content, ri, v) } : t,
            ),
          },
        }))
      }
      addReplyResource={(ti: number) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.map((t, i) =>
              i === ti ? { ...t, content: [...t.content, { resource_type: "Text", content: "" }] } : t,
            ),
          },
        }))
      }
      removeReplyResource={(ti: number, ri: number) =>
        updateActiveProfile((p) => ({
          ...p,
          replay_config: {
            ...p.replay_config,
            templates: p.replay_config.templates.map((t, i) =>
              i === ti ? { ...t, content: t.content.filter((_, x) => x !== ri) } : t,
            ),
          },
        }))
      }
      updateAnalysis={updateAnalysis}
      updatePolling={updatePolling}
      updatePeriodicDelivery={updatePeriodicDelivery}
      updateHumanize={updateHumanize}
      updateNotification={updateNotification}
      updateBrowser={(v: Partial<BrowserConfig>) => merge("browser_config", v)}
      updateResume={(v: Partial<ResumeConfig>) => updateProfileSection("resume_config", v)}
      updateRule={(i: number, v: Partial<RegexRule>) =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: updateAt(p.job_filter_config.regex_rules, i, v),
          },
        }))
      }
      addRule={() =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: [
              ...p.job_filter_config.regex_rules,
              { name: "", pattern: "", target: "All", mode: "ACCEPT" },
            ],
          },
        }))
      }
      addRules={(rules: RegexRule[]) =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: [...p.job_filter_config.regex_rules, ...rules],
          },
        }))
      }
      removeRule={(i: number) =>
        updateActiveProfile((p) => ({
          ...p,
          job_filter_config: {
            ...p.job_filter_config,
            regex_rules: p.job_filter_config.regex_rules.filter((_, x) => x !== i),
          },
        }))
      }
      importConfig={importConfig}
      exportConfig={exportConfig}
      onConfigImported={onConfigImported}
    />
  );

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
        onNavigate={(tab) => void navigate(tab)}
        onOpenInsights={openInsights}
        onOpenConfig={openConfig}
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
        <Suspense fallback={tabFallback}>{configPage}</Suspense>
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
        {content}
      </section>
      {commandPaletteOpen && (
        <Suspense fallback={null}>
          <CommandPalette
            open={commandPaletteOpen}
            onClose={() => setCommandPaletteOpen(false)}
            profiles={profiles}
            activeProfileId={activeProfile.id}
            jobs={cachedJobs}
            onSyncPlatform={(p) => void triggerPlatformSync(p)}
            onOpenInsights={openInsights}
            onOpenManualReview={openReviewDrawer}
            onOpenQuickFilter={openQuickFilter}
            onOpenOfferComparison={openOfferComparison}
            onOpenDecisionAudit={openDecisionAudit}
            onSendDailyDigest={() => void sendDailyDigestNow()}
            onStopAllTasks={() => void stopAllTasks()}
            onCycleTheme={onCycleTheme}
            onNavigateTab={navigate}
            onSelectProfile={(profileId) => {
              setActiveProfileId(profileId);
              const matched = profiles.find((p) => p.id === profileId);
              if (matched) {
                messageApi.success(`已切换方案 · ${matched.name}`);
              }
            }}
            onInspectJob={inspectJob}
          />
        </Suspense>
      )}
      {reviewDrawerMounted && (
        <Suspense fallback={null}>
          <ManualReviewDrawer
            open={reviewDrawerOpen}
            onClose={() => setReviewDrawerOpen(false)}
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
      )}
      {auditDrawerMounted && (
        <Suspense fallback={null}>
          <DecisionAuditDrawer
            open={auditDrawerOpen}
            onClose={() => setAuditDrawerOpen(false)}
            onBlacklistCompany={blacklistCompany}
            onAddExcludeKeyword={addExcludeKeyword}
            onAdjustRule={(category) => {
              const target = resolveSkipChipTarget(category) ?? {
                group: "job" as ConfigGroup,
                mode: "advanced" as ConfigViewMode,
                jobFilterTab: "guard" as JobFilterTab,
              };
              setAuditDrawerOpen(false);
              openConfig(target.group, target.mode, {
                jobFilterTab: target.jobFilterTab,
              });
            }}
          />
        </Suspense>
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
    <ConfigProvider theme={antdConfigTheme}>
      <AntdApp>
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
      </AntdApp>
    </ConfigProvider>
  );
}
