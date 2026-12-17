import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { message } from "antd";
import { invoke } from "@tauri-apps/api/core";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type {
  EnvCheckResult,
  EnvironmentCheckState,
  FlowMode,
  JobTaskInfo,
  JobTaskOverview,
  PlatformKind,
  ReadinessReport,
  TodayGreetCounts,
} from "../../types/rpa";
import {
  buildPeriodicPlan,
  countJobTasks,
  countPausedAuthTasks,
  createInitialEnvironmentStates,
  getActiveTaskForPlatform,
  isActiveJobTask,
} from "../../types/rpa";
import type { PeriodicPlan } from "../../types/rpa";
import type {
  JobListItem,
  PlatformSyncMeta,
} from "../../types/job-detail";
import type { LlmUsageSummary } from "../../types/audit";
import { useJobDataRefresh } from "../../hooks/useJobDataRefresh";
import { useManualReview } from "../../hooks/useManualReview";
import {
  DEFAULT_MAX_GREETS_PER_DAY,
  getDefaultJobProfile,
  getJobProfiles,
  getPeriodicDeliveryConfig,
  isLlmActive,
  type AppRuntimeConfig,
  type ConfigGroup,
  type PeriodicDeliveryConfig,
} from "../../types/app-config";
import type { ConfigViewMode, JobFilterTab } from "../config";
import type { QuickFilter } from "../job-data";
import { useCityLabels } from "../../lib/city-catalog";
import { isSilentFollowUpCandidate } from "../../lib/follow-up";
import { isSameJobPlatform, resolveEffectiveStage } from "../../lib/job-utils";
import { ErrorBoundary } from "../../components/ErrorBoundary";
import WorkspaceLogPanel, {
  filterLogLines,
  filterTaskLogContent,
  parseLogLineLevel,
  type LogLineLevel,
} from "./WorkspaceLogPanel";
import {
  areLlmUsageSummariesEqual,
  areTodayGreetCountsEqual,
  buildProgressSkipChips,
  describePendingReview,
  describePeriodicBlocker,
  describePlatformTabStatus,
  describeReplyActiveHours,
  filterTasksByPlatform,
  findPlatformSyncMeta,
  formatLocalDateYmd,
  formatNextInterviewHint,
  getFlowModeLabel,
  getRememberedModeKey,
  getTaskProfileLabel,
  isGreetConfigReady,
  loadRememberedMode,
  PLATFORM_META,
  requestResumeAuthPausedTask,
  requestStopJobTask,
  resolvePlatformQuotaStatus,
  resolveSkipChipTarget,
  resolveStepStatus,
  resolveWorkspaceEffectiveStage,
  saveRememberedMode,
  sortTasksForQueue,
  sortTasksNewestFirst,
  type PlatformEnvState,
  type PlatformTabStatus,
  type ProgressSkipChip,
  type QueueFilter,
} from "./workspace-helpers";
import { StatusStrip } from "./StatusStrip";
import { PlatformLauncherCard } from "./PlatformLauncherCard";
import { TaskQueuePanel } from "./TaskQueuePanel";
import "./style.css";

export {
  WorkspaceLogPanel,
  buildProgressSkipChips,
  describePendingReview,
  describePeriodicBlocker,
  describePlatformTabStatus,
  describeReplyActiveHours,
  filterLogLines,
  filterTaskLogContent,
  filterTasksByPlatform,
  findPlatformSyncMeta,
  formatLocalDateYmd,
  formatNextInterviewHint,
  getRememberedModeKey,
  getTaskProfileLabel,
  isGreetConfigReady,
  loadRememberedMode,
  parseLogLineLevel,
  requestResumeAuthPausedTask,
  requestStopJobTask,
  resolvePlatformQuotaStatus,
  resolveSkipChipTarget,
  resolveStepStatus,
  resolveWorkspaceEffectiveStage,
  saveRememberedMode,
  sortTasksForQueue,
  sortTasksNewestFirst,
  type LogLineLevel,
  type PlatformTabStatus,
  type ProgressSkipChip,
};

const LazyManualReviewDrawer = lazy(() => import("./manual-review-drawer"));
const LazyDecisionAuditDrawer = lazy(() => import("./DecisionAuditDrawer"));
const LazyTaskHistoryDrawer = lazy(() => import("./TaskHistoryDrawer"));
const LazyStartTaskModal = lazy(() => import("./StartTaskModal"));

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

  const openParamsDrawer = useCallback(() => {
    setParamsDrawerMounted(true);
    setParamsDrawerOpen(true);
  }, []);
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
                isSameJobPlatform(item.platform, targetPlatform),
            );
            return exists
              ? prev.map((item) =>
                  item.platform === updatedMeta.platform ||
                  isSameJobPlatform(item.platform, targetPlatform)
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
  const handleSelectTask = useCallback((taskId: string) => {
    setSelectedTaskId(taskId);
    setLogCollapsed(false);
  }, []);
  const handleRescanAuth = useCallback(
    (targetPlatform: PlatformKind) => {
      setPlatform(targetPlatform);
      void handleCheckEnv(targetPlatform);
    },
    [handleCheckEnv, setPlatform],
  );
  const handleOpenManualReviewClick = useCallback(() => {
    if (onOpenManualReview) onOpenManualReview();
    else setReviewDrawerOpen(true);
  }, [onOpenManualReview]);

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
      const stage = resolveEffectiveStage(job);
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
  const greetModeLabel = activeProfile.greet_config.enable_llm
    ? isLlmActive(config)
      ? "AI 定制打招呼"
      : "AI 打招呼 · 待配模型"
    : "固定话术打招呼";

  return (
    <div className="ws-root">
      {contextHolder}

      {/* ── Top compact daily status strip ── */}
      <StatusStrip
        platformShortLabel={currentPlatformMeta.shortLabel}
        quotaStatus={quotaStatus}
        quotaColor={quotaColor}
        quotaPct={quotaPct}
        todayUsed={todayUsed}
        dailyLimit={dailyLimit}
        repliedCount={repliedCount}
        totalJobs={totalJobs}
        replyRate={replyRate}
        interviewCount={interviewCount}
        offerCount={offerCount}
        nextInterviewHint={nextInterviewHint}
        pendingReviewCount={pendingReviewCount}
        unreadJobsCount={unreadJobsCount}
        silentJobsCount={silentJobsCount}
        onOpenConfig={onOpenConfig}
        onOpenInsights={onOpenInsights}
        onNavigate={onNavigate}
        onOpenQuickFilter={onOpenQuickFilter}
        onOpenManualReviewClick={handleOpenManualReviewClick}
      />

      {/* ── Main focus card + live queue ── */}
      <section className="ws-main-grid">
        <PlatformLauncherCard
          config={config}
          platform={platform}
          onSelectPlatform={setPlatform}
          platformTabStatuses={platformTabStatuses}
          availableProfiles={availableProfiles}
          activeProfile={activeProfile}
          onSelectProfile={setSelectedProfileId}
          citySummary={citySummary}
          queryText={queryText}
          hasIntent={hasIntent}
          hasResume={hasResume}
          greetReady={greetReady}
          greetModeLabel={greetModeLabel}
          currentEnvironment={currentEnvironment}
          currentPlatformPausedAuthTask={currentPlatformPausedAuthTask}
          currentPlatformHasRunningTask={currentPlatformHasRunningTask}
          currentStartPending={currentStartPending}
          currentRememberedMode={currentRememberedMode}
          heroLaunchLabel={heroLaunchLabel}
          quotaStatus={quotaStatus}
          clearingGuardPlatform={clearingGuardPlatform}
          resumingTaskIds={resumingTaskIds}
          llmUsage={llmUsage}
          onOpenConfig={onOpenConfig}
          onCheckEnv={(targetPlatform) => void handleCheckEnv(targetPlatform)}
          onClearPlatformGuard={(targetPlatform, kind) =>
            void handleClearPlatformGuard(targetPlatform, kind)
          }
          onResumeAuthTask={(taskId) => void handleResumeAuthTask(taskId)}
          onQuickLaunch={() => void handleQuickLaunch()}
          onOpenStartModal={openStartModal}
          onOpenAuditDrawer={openAuditDrawer}
          onOpenHistoryDrawer={openHistoryDrawer}
        />

        <TaskQueuePanel
          taskCounts={taskCounts}
          pausedAuthCount={pausedAuthCount}
          queueTasksCount={queueTasks.length}
          visibleQueueTasks={visibleQueueTasks}
          queueFilter={queueFilter}
          onQueueFilterChange={setQueueFilter}
          selectedTaskId={selectedTaskId}
          onSelectTask={handleSelectTask}
          queuedPositionById={queuedPositionById}
          availableProfilesCount={availableProfiles.length}
          environmentStates={environmentStates}
          resumingTaskIds={resumingTaskIds}
          hasPausedAuthOnCurrentPlatform={Boolean(currentPlatformPausedAuthTask)}
          heroLaunchLabel={heroLaunchLabel}
          onStopTask={(taskId) => void handleStopTask(taskId)}
          onRescanAuth={handleRescanAuth}
          onResumeAuthTask={(taskId) => void handleResumeAuthTask(taskId)}
          onOpenAuditDrawer={openAuditDrawer}
        />
      </section>

      {/* ── Collapsible bottom log terminal (isolated from WorkspacePage renders) ── */}
      <WorkspaceLogPanel
        collapsed={logCollapsed}
        onCollapsedChange={setLogCollapsed}
        selectedTaskId={selectedTaskId}
        selectedTaskTag={selectedTaskTag}
        onClearSelectedTask={clearSelectedTask}
      />

      {/* ── Start task modal + per-task periodic drawer ── */}
      {(startModalOpen || paramsDrawerOpen) && (
        <ErrorBoundary variant="section" resetKey="start-task-modal" onReset={closeStartModal}>
          <Suspense fallback={null}>
            <LazyStartTaskModal
              config={config}
              open={startModalOpen}
              modalPlatform={modalPlatform}
              selectedMode={selectedMode}
              onSelectMode={setSelectedMode}
              availableProfiles={availableProfiles}
              activeProfile={activeProfile}
              onSelectProfile={setSelectedProfileId}
              effectivePeriodicProfileIds={effectivePeriodicProfileIds}
              onPeriodicProfileIdsChange={setPeriodicProfileIds}
              periodicDraft={periodicDraft}
              onPeriodicDraftChange={setPeriodicDraft}
              paramsDrawerOpen={paramsDrawerOpen}
              paramsDrawerMounted={paramsDrawerMounted}
              onOpenParamsDrawer={openParamsDrawer}
              onCloseParamsDrawer={closeParamsDrawer}
              readinessReport={readinessReport}
              readinessLoading={readinessLoading}
              modalTaskStartPending={modalTaskStartPending}
              onConfirm={() => void handleStartConfirm()}
              onCancel={closeStartModal}
              onOpenConfig={onOpenConfig}
            />
          </Suspense>
        </ErrorBoundary>
      )}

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
