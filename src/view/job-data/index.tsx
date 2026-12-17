import { Suspense, lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Badge,
  Button,
  Dropdown,
  Input,
  Modal,
  Popconfirm,
  Popover,
  Segmented,
  Select,
  Space,
  Spin,
  message,
} from "antd";
import type { InputRef, MenuProps } from "antd";
import {
  BarChartOutlined,
  BookOutlined,
  CalendarOutlined,
  CheckSquareOutlined,
  DeleteOutlined,
  DownOutlined,
  DownloadOutlined,
  EllipsisOutlined,
  FilterOutlined,
  InboxOutlined,
  LinkOutlined,
  SearchOutlined,
  StopOutlined,
  SwapOutlined,
  TagOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type {
  CommunicationStatus,
  JobDetail,
  JobListItem,
  JobPipelineStage,
  JobPlatform,
  OverviewRecommendation,
  PlatformSyncMeta,
  SyncStatusSummary,
  WorkspaceSearchHit,
} from "../../types/job-detail";
import type { InterviewJobAnalysis } from "../../types/analysis";
import { DEFAULT_HIGH_MATCH_SCORE } from "../../types/app-config";
import { ErrorBoundary } from "../../components/ErrorBoundary";
import {
  hasOfferPackage,
  PRESET_JOB_TAGS,
  type AnalysisReportTab,
} from "./job-helpers";
import { useJobDataRefresh } from "../../hooks/useJobDataRefresh";
import { IconRefreshSync } from "../../components/icons";
import { isSafeExternalUrl, openExternalUrl } from "../../lib/external-link";
import {
  collectAllUpcomingInterviews,
  detectAgendaConflicts,
  exportInterviewIcsFile,
  findNextUpcomingInterview,
} from "../../lib/ics";
import { resolveEffectiveStage } from "../../lib/job-utils";
import {
  computeQuickFilterCounts,
  filterJobList,
  FOCUSED_FILTERS,
  groupByLane,
  hasBlockingModalDialog,
  isEditableElement,
  KANBAN_SORT_OPTIONS,
  loadSavedJobViews,
  parseSalaryMonthlyK,
  persistSavedJobViews,
  reconcileAnalysesMap,
  sortTableJobs,
  STAGE_META,
  STAGE_OPTIONS,
  type AnalysisFilter,
  type InspectorTab,
  type KanbanSortMode,
  type QuickFilter,
  type SavedJobView,
  type SilentThreshold,
  type TableSorterState,
} from "./job-filters";
import { KanbanView } from "./JobKanbanBoard";
import { JobInspectorDrawer } from "./JobInspectorDrawer";
import "./style.css";

export {
  parseSalaryMonthlyK,
  reconcileAnalysesMap,
  resolveEffectiveStage,
  type KanbanSortMode,
  type QuickFilter,
  type SavedJobView,
};

const LazyJobTableView = lazy(() => import("./JobTableView"));
const LazyConversionInsightsDrawer = lazy(() => import("./ConversionInsightsDrawer"));
const LazyOfferComparisonDrawer = lazy(() => import("./OfferComparisonDrawer"));
const LazyInterviewAgendaDrawer = lazy(() => import("./InterviewAgendaDrawer"));

const tableFallback = (
  <div style={{ display: "flex", justifyContent: "center", padding: "48px 0" }}>
    <Spin />
  </div>
);

/** 与 Rust 侧 BatchAnalysisResult 对应 */
interface BatchAnalysisResult {
  analyzed: number;
  skipped: number;
  failed: number;
  failures: string[];
}

const EMPTY_WORKSPACE_HITS: Record<string, WorkspaceSearchHit> = {};
const EMPTY_WORKSPACE_HITS_STATE: {
  query: string;
  hits: Record<string, WorkspaceSearchHit>;
} = {
  query: "",
  hits: EMPTY_WORKSPACE_HITS,
};
const WORKSPACE_SEARCH_DEBOUNCE_MS = 180;

/* ────────── Page ────────── */

export interface JobDataPageProps {
  aiConfigured: boolean;
  llmConfigured: boolean;
  onConfigureAi: () => void;
  /** 从其他页面跳转过来时需要直接打开沟通记录的岗位 */
  focusJobId?: string | null;
  onFocusHandled?: () => void;
  /** 高匹配的判定分数线，与求职方案的岗位分析配置一致 */
  highMatchScore?: number;
  /** 一键将公司名追加到当前求职方案的排除公司列表 */
  onBlacklistCompany?: (
    companyName: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  /** 外部递增此 token 以打开转化复盘抽屉 */
  openInsightsToken?: number;
  /** 外部递增此 token 以打开面试日程抽屉 */
  openAgendaToken?: number;
  /** 从命令面板或外部跳转时打开岗位详情抽屉 */
  inspectJobId?: string | null;
  onInspectHandled?: () => void;
  /** 将最新未读数与岗位列表同步给外层导航栏与命令面板 */
  onJobsSummaryChange?: (summary: { unreadTotal: number; jobs: JobListItem[] }) => void;
  /** 批量拉黑公司等写回配置后通知外层刷新本地配置 */
  onConfigRefresh?: () => void | Promise<void>;
  /** 外部受控打开 Offer 对比抽屉（供命令面板等跨页跳转触发） */
  externalOfferDrawerOpen?: boolean;
  onExternalOfferDrawerOpenChange?: (open: boolean) => void;
  /** 外部注入的岗位列表与同步元信息（供 App 统一轮询去重） */
  externalJobs?: JobListItem[];
  externalJobsLoaded?: boolean;
  onExternalJobsChange?: (updater: (prev: JobListItem[]) => JobListItem[]) => void;
  externalSyncMetaList?: PlatformSyncMeta[];
  onRefreshExternalJobs?: () => Promise<void>;
  isPollingActive?: boolean;
  externalSyncing?: boolean;
  onSyncRunningChange?: (delta: 1 | -1) => void;
  /** 一键执行转化复盘优化建议 */
  onApplyRecommendation?: (
    rec: OverviewRecommendation,
  ) => boolean | void | Promise<boolean | void>;
  /** 外部请求切换快捷筛选（供命令面板跳转触发） */
  requestedQuickFilter?: QuickFilter | null;
  onRequestedQuickFilterHandled?: () => void;
}

/** 跨 tab 卸载/重挂载记住已消费的 openInsightsToken，避免从工作台跳转首次不触发，也避免切回页签重复弹出 */
let lastHandledInsightsToken = 0;
let lastHandledAgendaToken = 0;

const JobDataPage = ({
  aiConfigured,
  llmConfigured,
  onConfigureAi,
  focusJobId,
  onFocusHandled,
  highMatchScore = DEFAULT_HIGH_MATCH_SCORE,
  onBlacklistCompany,
  openInsightsToken,
  openAgendaToken,
  inspectJobId,
  onInspectHandled,
  onJobsSummaryChange,
  onConfigRefresh,
  externalOfferDrawerOpen,
  onExternalOfferDrawerOpenChange,
  externalJobs,
  externalJobsLoaded,
  onExternalJobsChange,
  externalSyncMetaList,
  onRefreshExternalJobs,
  isPollingActive,
  externalSyncing,
  onSyncRunningChange,
  onApplyRecommendation,
  requestedQuickFilter,
  onRequestedQuickFilterHandled,
}: JobDataPageProps) => {
  const usesExternalJobs = externalJobs !== undefined;
  const usesExternalSyncMeta = externalSyncMetaList !== undefined;
  const [localJobs, setLocalJobs] = useState<JobListItem[]>([]);
  const [localLoading, setLocalLoading] = useState(true);
  const jobs = usesExternalJobs ? externalJobs : localJobs;
  const loading = usesExternalJobs ? !(externalJobsLoaded ?? true) : localLoading;
  const updateJobs = useCallback(
    (updater: (prev: JobListItem[]) => JobListItem[]) => {
      if (usesExternalJobs) {
        onExternalJobsChange?.(updater);
      } else {
        setLocalJobs(updater);
      }
    },
    [onExternalJobsChange, usesExternalJobs],
  );
  const [keyword, setKeyword] = useState("");
  const [workspaceHitsState, setWorkspaceHitsState] = useState(
    EMPTY_WORKSPACE_HITS_STATE,
  );
  const [analyses, setAnalyses] = useState<Record<string, InterviewJobAnalysis>>({});
  const [quickFilter, setQuickFilter] = useState<QuickFilter>("all");
  const [silentHours, setSilentHours] = useState<SilentThreshold>(48);
  const [platformFilter, setPlatformFilter] = useState<JobPlatform | "all">("all");
  const [stageFilter, setStageFilter] = useState<JobPipelineStage | "all">("all");
  const [communicationStatusFilter, setCommunicationStatusFilter] =
    useState<CommunicationStatus | "all">("all");
  const [analysisFilter, setAnalysisFilter] = useState<AnalysisFilter>("all");
  const [selectedTag, setSelectedTag] = useState<string>("all");
  const [savedViews, setSavedViews] = useState<SavedJobView[]>(() => loadSavedJobViews());
  const [activeSavedViewId, setActiveSavedViewId] = useState<string | null>(null);
  const [savedViewsPopoverOpen, setSavedViewsPopoverOpen] = useState(false);
  const [newViewName, setNewViewName] = useState("");
  const [inspectorJobId, setInspectorJobId] = useState<string | null>(null);
  const [focusedJobId, setFocusedJobId] = useState<string | null>(null);
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>("detail");
  const [analysisTabRequest, setAnalysisTabRequest] = useState<{
    tab: AnalysisReportTab;
    seq: number;
  } | null>(null);
  const [insightsOpen, setInsightsOpen] = useState(false);
  const [agendaOpen, setAgendaOpen] = useState(false);
  const [internalOfferDrawerOpen, setInternalOfferDrawerOpen] = useState(false);
  const offerDrawerOpen = externalOfferDrawerOpen ?? internalOfferDrawerOpen;
  const setOfferDrawerOpen = useCallback(
    (open: boolean) => {
      setInternalOfferDrawerOpen(open);
      onExternalOfferDrawerOpenChange?.(open);
    },
    [onExternalOfferDrawerOpenChange],
  );
  const [viewMode, setViewMode] = useState<"table" | "kanban">("kanban");
  const [tablePage, setTablePage] = useState(1);
  const [tablePageSize, setTablePageSize] = useState(15);
  const [tableSorter, setTableSorter] = useState<TableSorterState>({
    columnKey: "created_at",
    order: "descend",
  });
  const [kanbanSort, setKanbanSort] = useState<KanbanSortMode>("default");
  const [closedLaneCollapsed, setClosedLaneCollapsed] = useState(true);
  const [kanbanSelectMode, setKanbanSelectMode] = useState(false);
  const [selectedJobIds, setSelectedJobIds] = useState<React.Key[]>([]);
  const [batchAnalyzing, setBatchAnalyzing] = useState(false);
  const [batchUpdatingStage, setBatchUpdatingStage] = useState(false);
  const [batchUpdatingTags, setBatchUpdatingTags] = useState(false);
  const [batchTagPopoverOpen, setBatchTagPopoverOpen] = useState(false);
  const [batchTagValues, setBatchTagValues] = useState<string[]>([]);
  const [batchBlacklisting, setBatchBlacklisting] = useState(false);
  const [batchDeleting, setBatchDeleting] = useState(false);
  const [archivingStale, setArchivingStale] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [localSyncing, setLocalSyncing] = useState(false);
  const syncing = localSyncing || Boolean(externalSyncing);
  const [localSyncMetaList, setLocalSyncMetaList] = useState<PlatformSyncMeta[]>([]);
  const syncMetaList = usesExternalSyncMeta ? externalSyncMetaList : localSyncMetaList;
  const [messageApi, contextHolder] = message.useMessage();
  const [modalApi, modalContextHolder] = Modal.useModal();

  const jobsRequest = useRef(0);
  const analysesRequest = useRef(0);
  const workspaceSearchReqRef = useRef(0);
  const searchInputRef = useRef<InputRef | null>(null);
  const onJobsSummaryChangeRef = useRef(onJobsSummaryChange);
  onJobsSummaryChangeRef.current = onJobsSummaryChange;
  const hasLoadedOnceRef = useRef(false);

  const loadSyncStatus = useCallback(async () => {
    if (usesExternalSyncMeta) {
      await onRefreshExternalJobs?.();
      return;
    }
    try {
      const result = await invoke<CommandResult<PlatformSyncMeta[]>>("job_sync_status");
      if (result.success && result.data) {
        setLocalSyncMetaList(result.data);
      }
    } catch {
      // ignore
    }
  }, [onRefreshExternalJobs, usesExternalSyncMeta]);

  const loadJobs = useCallback(
    async (showLoading = true) => {
      if (usesExternalJobs) {
        await onRefreshExternalJobs?.();
        return;
      }
      const request = ++jobsRequest.current;
      if (showLoading) setLocalLoading(true);
      try {
        const result = await invoke<CommandResult<JobListItem[]>>(
          "job_list_with_status",
        );
        if (request !== jobsRequest.current) return;
        if (!result.success || result.data === null) {
          messageApi.error(
            commandErrorMessage(result.error, "加载岗位数据失败"),
          );
          return;
        }
        const sorted = [...result.data].sort((a, b) =>
          b.created_at.localeCompare(a.created_at),
        );
        hasLoadedOnceRef.current = true;
        setLocalJobs(sorted);
      } catch (error: unknown) {
        if (request !== jobsRequest.current) return;
        messageApi.error(
          error instanceof Error ? error.message : "加载岗位数据失败",
        );
      } finally {
        if (request === jobsRequest.current) setLocalLoading(false);
      }
    },
    [messageApi, onRefreshExternalJobs, usesExternalJobs],
  );

  useEffect(() => {
    if (loading) return;
    const validIds = new Set(jobs.map((job) => job.id));
    setSelectedJobIds((prev) => {
      const next = prev.filter((key) => validIds.has(String(key)));
      return next.length === prev.length ? prev : next;
    });
    setInspectorJobId((currentId) =>
      currentId && !validIds.has(currentId) ? null : currentId,
    );
  }, [jobs, loading]);

  const handleSyncStatus = useCallback(
    async (targetPlatform?: "boss" | "liepin" | "51job") => {
      if (syncing) return;
      setLocalSyncing(true);
      onSyncRunningChange?.(1);
      try {
        const result = await invoke<CommandResult<SyncStatusSummary>>("sync_platform_status", {
          platform: targetPlatform ?? null,
        });
        if (!result.success || !result.data) {
          messageApi.error(commandErrorMessage(result.error, "同步状态失败"));
          return;
        }
        const summary = result.data;
        const parts = [
          `扫描 ${summary.scanned} 个会话`,
          summary.updated > 0 ? `更新 ${summary.updated} 个岗位` : "状态均已最新",
          summary.unread_total > 0 ? `未读 ${summary.unread_total} 条` : "",
          summary.interview_detected > 0 ? `识别 ${summary.interview_detected} 条约面` : "",
        ].filter(Boolean);
        if (summary.warnings.length > 0) {
          messageApi.warning(`${parts.join(" · ")} · ${summary.warnings.join("；")}`);
        } else {
          messageApi.success(`同步完成 · ${parts.join(" · ")}`);
        }
        if (usesExternalJobs && usesExternalSyncMeta) {
          await onRefreshExternalJobs?.();
        } else {
          await Promise.all([loadSyncStatus(), loadJobs(false)]);
        }
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "同步状态失败");
      } finally {
        setLocalSyncing(false);
        onSyncRunningChange?.(-1);
      }
    },
    [
      loadJobs,
      loadSyncStatus,
      messageApi,
      onRefreshExternalJobs,
      onSyncRunningChange,
      syncing,
      usesExternalJobs,
      usesExternalSyncMeta,
    ],
  );

  const loadAnalyses = useCallback(async () => {
    const request = ++analysesRequest.current;
    try {
      const result = await invoke<CommandResult<InterviewJobAnalysis[]>>("analysis_list");
      if (request !== analysesRequest.current) return;
      if (!result.success || !result.data) return;
      const incoming = result.data;
      setAnalyses((prev) => reconcileAnalysesMap(prev, incoming));
    } catch {
      // 保留已有分析结果，避免瞬时 IPC 异常清空页面匹配度评分
    }
  }, []);

  useJobDataRefresh(
    useCallback(async () => {
      await Promise.all([
        usesExternalJobs ? Promise.resolve() : loadJobs(false),
        loadAnalyses(),
        usesExternalSyncMeta ? Promise.resolve() : loadSyncStatus(),
      ]);
    }, [loadAnalyses, loadJobs, loadSyncStatus, usesExternalJobs, usesExternalSyncMeta]),
    (isPollingActive ?? syncing) ? 3000 : 20000,
  );

  useEffect(() => {
    if (!usesExternalJobs) {
      void loadJobs();
    }
    void loadAnalyses();
    if (!usesExternalSyncMeta) {
      void loadSyncStatus();
    }
  }, [loadAnalyses, loadJobs, loadSyncStatus, usesExternalJobs, usesExternalSyncMeta]);

  // Keep App.tsx nav unread badge & command palette in sync in standalone mode
  useEffect(() => {
    if (usesExternalJobs || !hasLoadedOnceRef.current) return;
    const unreadTotal = jobs.reduce((sum, job) => sum + Math.max(0, job.unread_count ?? 0), 0);
    onJobsSummaryChangeRef.current?.({ unreadTotal, jobs });
  }, [jobs, usesExternalJobs]);

  useEffect(() => {
    if (!requestedQuickFilter) return;
    setQuickFilter(requestedQuickFilter);
    onRequestedQuickFilterHandled?.();
  }, [onRequestedQuickFilterHandled, requestedQuickFilter]);

  // External trigger for Conversion Insights drawer (handles both mounted and freshly-mounted tab switches)
  useEffect(() => {
    if (
      typeof openInsightsToken === "number" &&
      openInsightsToken > 0 &&
      openInsightsToken !== lastHandledInsightsToken
    ) {
      lastHandledInsightsToken = openInsightsToken;
      setInsightsOpen(true);
    }
  }, [openInsightsToken]);

  // External trigger for Interview Agenda drawer
  useEffect(() => {
    if (
      typeof openAgendaToken === "number" &&
      openAgendaToken > 0 &&
      openAgendaToken !== lastHandledAgendaToken
    ) {
      lastHandledAgendaToken = openAgendaToken;
      setAgendaOpen(true);
    }
  }, [openAgendaToken]);

  // External jump to chat tab
  useEffect(() => {
    if (!focusJobId || loading) return;
    const target = jobs.find((job) => job.id === focusJobId);
    if (target) {
      setInspectorJobId(target.id);
      setInspectorTab("chat");
    } else if (jobs.length > 0) {
      messageApi.warning("未找到该岗位，可能已被删除");
    }
    onFocusHandled?.();
  }, [focusJobId, jobs, loading, messageApi, onFocusHandled]);

  // External jump to detail tab
  useEffect(() => {
    if (!inspectJobId || loading) return;
    const target = jobs.find((job) => job.id === inspectJobId);
    if (target) {
      setInspectorJobId(target.id);
      setInspectorTab("detail");
    } else if (jobs.length > 0) {
      messageApi.warning("未找到该岗位，可能已被删除");
    }
    onInspectHandled?.();
  }, [inspectJobId, jobs, loading, messageApi, onInspectHandled]);

  const handleOpenSource = useCallback(
    async (job: Pick<JobDetail, "id" | "source_url">) => {
      if (!job.source_url) return;
      try {
        const result = await invoke<CommandResult<void>>("job_open_source", { id: job.id });
        if (!result.success) {
          messageApi.error(commandErrorMessage(result.error, "打开原网页失败"));
        }
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "打开原网页失败");
      }
    },
    [messageApi],
  );

  const handleBlacklist = useCallback(
    (companyName: string) => {
      if (!onBlacklistCompany || !companyName.trim()) return;
      modalApi.confirm({
        title: `拉黑「${companyName}」`,
        content: "加入屏蔽后，后续任务将自动跳过该公司的全部岗位。",
        okText: "确认拉黑",
        cancelText: "取消",
        okButtonProps: { danger: true },
        onOk: () => {
          const result = onBlacklistCompany(companyName);
          if (result === false) {
            messageApi.warning("当前配置存在错误，请先前往求职设置修正");
          } else if (result && typeof result === "object" && !result.ok) {
            if (result.warning) messageApi.warning(result.warning);
          } else {
            messageApi.success(`已屏蔽「${companyName}」`);
          }
        },
      });
    },
    [messageApi, modalApi, onBlacklistCompany],
  );

  const handleDelete = useCallback(
    async (id: string) => {
      try {
        const result = await invoke<CommandResult<null>>("job_delete", { id });
        if (!result.success) {
          messageApi.error(commandErrorMessage(result.error, "删除失败"));
          return;
        }
        messageApi.success("已删除");
        setSelectedJobIds((prev) => prev.filter((key) => String(key) !== id));
        setInspectorJobId((prev) => (prev === id ? null : prev));
        void loadJobs(false);
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "删除失败");
      }
    },
    [loadJobs, messageApi],
  );

  const confirmDeleteJob = useCallback(
    (job: Pick<JobDetail, "id" | "title">) => {
      modalApi.confirm({
        title: "确认删除",
        content: `确定要删除「${job.title}」吗？此操作不可恢复。`,
        okText: "确认删除",
        cancelText: "取消",
        okButtonProps: { danger: true },
        onOk: () => handleDelete(job.id),
      });
    },
    [handleDelete, modalApi],
  );

  const handleBatchDelete = useCallback(async () => {
    const ids = selectedJobIds.map(String);
    if (ids.length === 0) return;
    setBatchDeleting(true);
    try {
      const result = await invoke<CommandResult<number>>("job_batch_delete", { ids });
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "批量删除失败"));
        return;
      }
      messageApi.success(`已删除 ${result.data ?? ids.length} 条岗位记录`);
      setSelectedJobIds([]);
      void loadJobs(false);
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "批量删除失败");
    } finally {
      setBatchDeleting(false);
    }
  }, [loadJobs, messageApi, selectedJobIds]);

  const handleBatchUpdateStage = useCallback(
    async (stage: JobPipelineStage) => {
      const jobIds = selectedJobIds.map(String);
      if (jobIds.length === 0) return;
      const idSet = new Set(jobIds);
      const rollbackSnapshots = new Map<
        string,
        { pipeline_stage?: JobPipelineStage | null; effective_stage?: JobPipelineStage }
      >();
      updateJobs((prev) =>
        prev.map((item) => {
          if (!idSet.has(item.id)) return item;
          rollbackSnapshots.set(item.id, {
            pipeline_stage: item.pipeline_stage,
            effective_stage: item.effective_stage,
          });
          return {
            ...item,
            pipeline_stage: stage,
            effective_stage: stage,
          };
        }),
      );
      const rollback = () => {
        if (rollbackSnapshots.size === 0) return;
        updateJobs((prev) =>
          prev.map((item) => {
            const snap = rollbackSnapshots.get(item.id);
            return snap
              ? {
                  ...item,
                  pipeline_stage: snap.pipeline_stage,
                  effective_stage: snap.effective_stage,
                }
              : item;
          }),
        );
      };
      setBatchUpdatingStage(true);
      try {
        const result = await invoke<CommandResult<number>>("job_batch_update_stage", {
          jobIds,
          stage,
        });
        if (!result.success) {
          rollback();
          messageApi.error(commandErrorMessage(result.error, "批量更新阶段失败"));
          return;
        }
        messageApi.success(
          `已将 ${result.data ?? jobIds.length} 条岗位更新为「${STAGE_META[stage].label}」`,
        );
        setSelectedJobIds([]);
        void loadJobs(false);
      } catch (error: unknown) {
        rollback();
        messageApi.error(error instanceof Error ? error.message : "批量更新阶段失败");
      } finally {
        setBatchUpdatingStage(false);
      }
    },
    [loadJobs, messageApi, selectedJobIds, updateJobs],
  );

  const handleBatchBlacklist = useCallback(async () => {
    const jobIds = selectedJobIds.map(String);
    if (jobIds.length === 0) return;
    setBatchBlacklisting(true);
    try {
      const result = await invoke<CommandResult<number>>("job_batch_blacklist_companies", {
        jobIds,
      });
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "批量拉黑公司失败"));
        return;
      }
      messageApi.success(`已拉黑 ${result.data ?? 0} 家公司`);
      setSelectedJobIds([]);
      await Promise.all([loadJobs(false), Promise.resolve(onConfigRefresh?.())]);
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "批量拉黑公司失败");
    } finally {
      setBatchBlacklisting(false);
    }
  }, [loadJobs, messageApi, onConfigRefresh, selectedJobIds]);

  const handleBatchUpdateTags = useCallback(
    async (mode: "add" | "remove") => {
      const ids = selectedJobIds.map(String);
      const normalized = Array.from(
        new Set(batchTagValues.map((tag) => tag.trim()).filter(Boolean)),
      );
      if (ids.length === 0 || normalized.length === 0) return;
      setBatchUpdatingTags(true);
      try {
        const result = await invoke<CommandResult<number>>("job_batch_update_tags", {
          ids,
          addTags: mode === "add" ? normalized : null,
          removeTags: mode === "remove" ? normalized : null,
        });
        if (!result.success) {
          messageApi.error(
            commandErrorMessage(
              result.error,
              mode === "add" ? "批量添加标签失败" : "批量移除标签失败",
            ),
          );
          return;
        }
        const count = result.data ?? ids.length;
        messageApi.success(
          mode === "add"
            ? `已为 ${count} 条岗位添加标签`
            : `已从 ${count} 条岗位移除标签`,
        );
        setBatchTagValues([]);
        setBatchTagPopoverOpen(false);
        setSelectedJobIds([]);
        void loadJobs(false);
      } catch (error: unknown) {
        messageApi.error(
          error instanceof Error
            ? error.message
            : mode === "add"
              ? "批量添加标签失败"
              : "批量移除标签失败",
        );
      } finally {
        setBatchUpdatingTags(false);
      }
    },
    [batchTagValues, loadJobs, messageApi, selectedJobIds],
  );

  const handleArchiveStale = useCallback(async () => {
    setArchivingStale(true);
    try {
      const result = await invoke<CommandResult<number>>("job_archive_stale", {
        staleDays: 14,
      });
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "归档过期岗位失败"));
        return;
      }
      const count = result.data ?? 0;
      messageApi.success(`已归档 ${count} 条过期岗位`);
      if (count > 0) {
        void loadJobs(false);
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "归档过期岗位失败");
    } finally {
      setArchivingStale(false);
    }
  }, [loadJobs, messageApi]);

  const confirmArchiveStale = useCallback(() => {
    modalApi.confirm({
      title: "归档 14 天未回复的待跟进岗位？",
      okText: "确认归档",
      cancelText: "取消",
      onOk: () => handleArchiveStale(),
    });
  }, [handleArchiveStale, modalApi]);

  const selectedIdSet = useMemo(
    () => new Set(selectedJobIds.map(String)),
    [selectedJobIds],
  );

  const handleToggleSelectJob = useCallback((jobId: string) => {
    setSelectedJobIds((prev) => {
      const exists = prev.some((key) => String(key) === jobId);
      return exists ? prev.filter((key) => String(key) !== jobId) : [...prev, jobId];
    });
  }, []);

  const handleToggleKanbanSelectMode = useCallback(() => {
    setKanbanSelectMode((prev) => {
      if (prev) {
        setSelectedJobIds([]);
      }
      return !prev;
    });
  }, []);

  const handleChangeStage = useCallback(
    async (job: JobListItem, nextStage: JobPipelineStage) => {
      let previousSnapshot: {
        pipeline_stage?: JobPipelineStage | null;
        effective_stage?: JobPipelineStage;
      } | null = null;
      updateJobs((prev) =>
        prev.map((item) => {
          if (item.id !== job.id) return item;
          previousSnapshot = {
            pipeline_stage: item.pipeline_stage,
            effective_stage: item.effective_stage,
          };
          return {
            ...item,
            pipeline_stage: nextStage,
            effective_stage: nextStage,
          };
        }),
      );
      const rollback = () => {
        if (!previousSnapshot) return;
        const snap = previousSnapshot;
        updateJobs((prev) =>
          prev.map((item) =>
            item.id === job.id
              ? {
                  ...item,
                  pipeline_stage: snap.pipeline_stage,
                  effective_stage: snap.effective_stage,
                }
              : item,
          ),
        );
      };
      try {
        const result = await invoke<CommandResult<JobDetail>>("job_update_crm", {
          id: job.id,
          patch: { pipeline_stage: nextStage },
        });
        if (!result.success) {
          rollback();
          messageApi.error(commandErrorMessage(result.error, "更新推进阶段失败"));
          return;
        }
        const updated = result.data;
        if (updated) {
          updateJobs((prev) =>
            prev.map((item) =>
              item.id === job.id
                ? {
                    ...item,
                    ...updated,
                    pipeline_stage: updated.pipeline_stage ?? nextStage,
                    effective_stage: updated.pipeline_stage ?? nextStage,
                  }
                : item,
            ),
          );
        }
        messageApi.success(`已更新为「${STAGE_META[nextStage].label}」`);
      } catch (error: unknown) {
        rollback();
        messageApi.error(error instanceof Error ? error.message : "更新推进阶段失败");
      }
    },
    [messageApi, updateJobs],
  );

  const handleJobBriefUpdated = useCallback(
    (updated: JobDetail) => {
      updateJobs((prev) =>
        prev.map((item) => {
          if (item.id !== updated.id) return item;
          const merged: JobListItem = {
            ...item,
            ...updated,
            effective_stage: updated.pipeline_stage ?? undefined,
          };
          return {
            ...merged,
            effective_stage: resolveEffectiveStage(merged),
          };
        }),
      );
    },
    [updateJobs],
  );

  const openInspector = useCallback(
    (job: JobListItem, tab?: InspectorTab, analysisSubTab?: AnalysisReportTab) => {
      setInspectorJobId(job.id);
      setFocusedJobId(job.id);
      if (tab) {
        setInspectorTab(tab);
      } else {
        setInspectorTab((job.unread_count ?? 0) > 0 ? "chat" : "detail");
      }
      if (analysisSubTab) {
        setAnalysisTabRequest((prev) => ({
          tab: analysisSubTab,
          seq: (prev?.seq ?? 0) + 1,
        }));
      }
    },
    [],
  );

  const handleOpenOfferComparison = useCallback(
    () => setOfferDrawerOpen(true),
    [setOfferDrawerOpen],
  );
  const handleCloseOfferComparison = useCallback(
    () => setOfferDrawerOpen(false),
    [setOfferDrawerOpen],
  );
  const handleCloseInsights = useCallback(() => setInsightsOpen(false), []);
  const handleCloseAgenda = useCallback(() => setAgendaOpen(false), []);
  const handleCloseInspector = useCallback(() => setInspectorJobId(null), []);
  const handleOpenCard = useCallback((job: JobListItem) => openInspector(job), [openInspector]);
  const handleOpenChat = useCallback(
    (job: JobListItem) => openInspector(job, "chat"),
    [openInspector],
  );
  const handleOpenSourceVoid = useCallback(
    (job: JobListItem) => {
      void handleOpenSource(job);
    },
    [handleOpenSource],
  );
  const handleChangeStageVoid = useCallback(
    (job: JobListItem, nextStage: JobPipelineStage) => {
      void handleChangeStage(job, nextStage);
    },
    [handleChangeStage],
  );
  const handleInspectOfferJob = useCallback(
    (job: JobListItem) => {
      setOfferDrawerOpen(false);
      openInspector(job, "detail");
    },
    [openInspector, setOfferDrawerOpen],
  );
  const handleInspectAgendaJob = useCallback(
    (job: JobListItem) => {
      setAgendaOpen(false);
      openInspector(job, "detail");
    },
    [openInspector],
  );
  const handleDeliveryResolved = useCallback(
    (updated: JobDetail) => {
      handleJobBriefUpdated(updated);
      void loadJobs(false);
    },
    [handleJobBriefUpdated, loadJobs],
  );
  const handleSelectRelatedJob = useCallback(
    (targetId: string) => {
      const target = jobs.find((item) => item.id === targetId);
      if (target) {
        setInspectorJobId(target.id);
        setInspectorTab("detail");
      } else {
        messageApi.warning("未找到该关联岗位");
      }
    },
    [jobs, messageApi],
  );
  const handleAnalyzed = useCallback((analysis: InterviewJobAnalysis) => {
    setAnalyses((current) => ({
      ...current,
      [analysis.job_id]: analysis,
    }));
  }, []);
  const handleTableChange = useCallback(
    (nextPage: number, nextPageSize: number, nextSorter: TableSorterState) => {
      if (nextPageSize !== tablePageSize) {
        setTablePageSize(nextPageSize);
      }
      setTablePage(nextPage);
      setTableSorter(nextSorter);
    },
    [tablePageSize],
  );

  const defaultSyncPlatform: "boss" | "liepin" | "51job" =
    platformFilter === "liepin" ? "liepin" : platformFilter === "51job" ? "51job" : "boss";

  const trimmedSearch = keyword.trim();
  const normalizedKeyword = trimmedSearch.toLowerCase();

  // Debounced full-text workspace search (chats, JD, round notes, notes, offer, analysis)
  useEffect(() => {
    const requestId = ++workspaceSearchReqRef.current;
    if (trimmedSearch.length < 2) {
      setWorkspaceHitsState((prev) =>
        prev.query === "" && Object.keys(prev.hits).length === 0
          ? prev
          : EMPTY_WORKSPACE_HITS_STATE,
      );
      return;
    }
    const timer = window.setTimeout(() => {
      void (async () => {
        try {
          const result = await invoke<CommandResult<WorkspaceSearchHit[]>>(
            "search_job_workspace",
            { query: trimmedSearch, limit: 100 },
          );
          if (workspaceSearchReqRef.current !== requestId) return;
          if (result?.success && Array.isArray(result.data)) {
            const nextMap: Record<string, WorkspaceSearchHit> = {};
            for (const hit of result.data) {
              const existing = nextMap[hit.job_id];
              if (!existing || hit.score > existing.score) {
                nextMap[hit.job_id] = hit;
              }
            }
            setWorkspaceHitsState({ query: trimmedSearch, hits: nextMap });
          } else {
            setWorkspaceHitsState({ query: trimmedSearch, hits: EMPTY_WORKSPACE_HITS });
          }
        } catch {
          if (workspaceSearchReqRef.current === requestId) {
            setWorkspaceHitsState({ query: trimmedSearch, hits: EMPTY_WORKSPACE_HITS });
          }
        }
      })();
    }, WORKSPACE_SEARCH_DEBOUNCE_MS);
    return () => {
      window.clearTimeout(timer);
      workspaceSearchReqRef.current += 1;
    };
  }, [trimmedSearch]);

  const activeWorkspaceHitsByJobId = useMemo(
    () =>
      trimmedSearch.length >= 2 && workspaceHitsState.query === trimmedSearch
        ? workspaceHitsState.hits
        : EMPTY_WORKSPACE_HITS,
    [trimmedSearch, workspaceHitsState],
  );

  // Quick-filter counts
  const quickCounts = useMemo(
    () => computeQuickFilterCounts(jobs, analyses, silentHours, highMatchScore),
    [analyses, highMatchScore, jobs, silentHours],
  );

  const activeSecondaryFilterCount = useMemo(() => {
    let count = 0;
    if (platformFilter !== "all") count += 1;
    if (stageFilter !== "all") count += 1;
    if (communicationStatusFilter !== "all") count += 1;
    if (analysisFilter !== "all") count += 1;
    return count;
  }, [analysisFilter, communicationStatusFilter, platformFilter, stageFilter]);

  const availableTags = useMemo(() => {
    const tagSet = new Set<string>();
    for (const job of jobs) {
      for (const raw of job.tags ?? []) {
        const trimmed = raw.trim();
        if (trimmed) tagSet.add(trimmed);
      }
    }
    return Array.from(tagSet).sort((a, b) => a.localeCompare(b, "zh-CN"));
  }, [jobs]);

  const batchTagOptions = useMemo(() => {
    const merged = new Set<string>([...PRESET_JOB_TAGS, ...availableTags]);
    return Array.from(merged).map((tag) => ({ label: tag, value: tag }));
  }, [availableTags]);

  const activeSavedView = useMemo(
    () => (activeSavedViewId ? savedViews.find((v) => v.id === activeSavedViewId) ?? null : null),
    [activeSavedViewId, savedViews],
  );

  const handleSaveCurrentView = useCallback(() => {
    const trimmedName = newViewName.trim();
    if (!trimmedName) return;
    const id = `view-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const nextView: SavedJobView = {
      id,
      name: trimmedName,
      search: keyword,
      platformFilter,
      profileFilter: "all",
      quickFilter,
      analysisFilter,
      tagFilter: selectedTag,
      stageFilter,
      communicationStatusFilter,
    };
    setSavedViews((prev) => {
      const next = [nextView, ...prev.filter((item) => item.name !== trimmedName)];
      persistSavedJobViews(next);
      return next;
    });
    setActiveSavedViewId(id);
    setNewViewName("");
    messageApi.success(`已保存视图 · ${trimmedName}`);
  }, [
    analysisFilter,
    communicationStatusFilter,
    keyword,
    messageApi,
    newViewName,
    platformFilter,
    quickFilter,
    selectedTag,
    stageFilter,
  ]);

  const handleApplySavedView = useCallback((view: SavedJobView) => {
    setKeyword(view.search ?? "");
    setPlatformFilter(view.platformFilter ?? "all");
    setQuickFilter(view.quickFilter ?? "all");
    setAnalysisFilter(view.analysisFilter ?? "all");
    setSelectedTag(view.tagFilter ?? "all");
    setStageFilter(view.stageFilter ?? "all");
    setCommunicationStatusFilter(view.communicationStatusFilter ?? "all");
    setActiveSavedViewId(view.id);
    setSavedViewsPopoverOpen(false);
  }, []);

  const handleDeleteSavedView = useCallback(
    (viewId: string) => {
      setSavedViews((prev) => {
        const next = prev.filter((item) => item.id !== viewId);
        persistSavedJobViews(next);
        return next;
      });
      setActiveSavedViewId((prev) => (prev === viewId ? null : prev));
    },
    [],
  );

  const resetAllFilters = useCallback(() => {
    setQuickFilter("all");
    setPlatformFilter("all");
    setStageFilter("all");
    setCommunicationStatusFilter("all");
    setAnalysisFilter("all");
    setSelectedTag("all");
    setKeyword("");
    setActiveSavedViewId(null);
  }, []);

  const filteredJobs = useMemo(
    () =>
      filterJobList(jobs, analyses, {
        normalizedKeyword,
        activeWorkspaceHitsByJobId,
        quickFilter,
        silentHours,
        platformFilter,
        stageFilter,
        communicationStatusFilter,
        analysisFilter,
        selectedTag,
        highMatchScore,
      }),
    [
      activeWorkspaceHitsByJobId,
      analyses,
      analysisFilter,
      communicationStatusFilter,
      highMatchScore,
      jobs,
      normalizedKeyword,
      platformFilter,
      quickFilter,
      selectedTag,
      silentHours,
      stageFilter,
    ],
  );

  useEffect(() => {
    setTablePage(1);
  }, [
    analysisFilter,
    communicationStatusFilter,
    normalizedKeyword,
    platformFilter,
    quickFilter,
    selectedTag,
    silentHours,
    stageFilter,
  ]);

  const hideEmptyLanes = FOCUSED_FILTERS.has(quickFilter);
  const allKanbanLanes = useMemo(
    () => groupByLane(filteredJobs, analyses, kanbanSort),
    [analyses, filteredJobs, kanbanSort],
  );
  const visibleKanbanLanes = useMemo(
    () => (hideEmptyLanes ? allKanbanLanes.filter((lane) => lane.jobs.length > 0) : allKanbanLanes),
    [allKanbanLanes, hideEmptyLanes],
  );

  const tableOrderedJobs = useMemo(
    () => (viewMode === "table" ? sortTableJobs(filteredJobs, analyses, tableSorter) : filteredJobs),
    [analyses, filteredJobs, tableSorter, viewMode],
  );

  const tableTotalPages = Math.max(1, Math.ceil(tableOrderedJobs.length / tablePageSize));
  const effectiveTablePage = Math.min(tablePage, tableTotalPages);

  const visibleTablePageJobIds = useMemo(() => {
    const start = (effectiveTablePage - 1) * tablePageSize;
    return tableOrderedJobs.slice(start, start + tablePageSize).map((job) => job.id);
  }, [effectiveTablePage, tableOrderedJobs, tablePageSize]);

  const navigableJobIds = useMemo(() => {
    if (viewMode === "table") {
      return visibleTablePageJobIds;
    }
    return visibleKanbanLanes
      .filter((lane) => !(lane.collapsible && closedLaneCollapsed && !hideEmptyLanes))
      .flatMap((lane) => lane.jobs.map((job) => job.id));
  }, [closedLaneCollapsed, hideEmptyLanes, viewMode, visibleKanbanLanes, visibleTablePageJobIds]);

  useEffect(() => {
    if (focusedJobId && !navigableJobIds.includes(focusedJobId)) {
      setFocusedJobId(null);
    }
  }, [focusedJobId, navigableJobIds]);

  useEffect(() => {
    if (!focusedJobId || inspectorJobId) return;
    const el = document.querySelector<HTMLElement>('[data-keyboard-focused="true"]');
    if (el && typeof el.scrollIntoView === "function") {
      el.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [focusedJobId, inspectorJobId]);

  const inspectorNavIndex = useMemo(
    () => (inspectorJobId ? navigableJobIds.indexOf(inspectorJobId) : -1),
    [inspectorJobId, navigableJobIds],
  );

  const stepInspectorJob = useCallback(
    (delta: -1 | 1) => {
      if (navigableJobIds.length === 0) return;
      const currentIdx = inspectorJobId ? navigableJobIds.indexOf(inspectorJobId) : -1;
      const nextIdx = currentIdx === -1 ? 0 : currentIdx + delta;
      if (nextIdx < 0 || nextIdx >= navigableJobIds.length) return;
      const nextId = navigableJobIds[nextIdx];
      setInspectorJobId(nextId);
      setFocusedJobId(nextId);
    },
    [inspectorJobId, navigableJobIds],
  );

  // Keyboard shortcuts: "/" search, "R" sync, "Esc" close drawers, "j/k/Arrow/Enter" triage.
  // Keep latest state in a ref so window keydown listener is bound once instead of rebinding on every j/k keypress.
  const keyboardStateRef = useRef({
    agendaOpen,
    defaultSyncPlatform,
    filteredJobs,
    focusedJobId,
    handleSyncStatus,
    handleToggleSelectJob,
    insightsOpen,
    inspectorJobId,
    kanbanSelectMode,
    navigableJobIds,
    offerDrawerOpen,
    openInspector,
    setOfferDrawerOpen,
    stepInspectorJob,
    viewMode,
  });
  useLayoutEffect(() => {
    keyboardStateRef.current = {
      agendaOpen,
      defaultSyncPlatform,
      filteredJobs,
      focusedJobId,
      handleSyncStatus,
      handleToggleSelectJob,
      insightsOpen,
      inspectorJobId,
      kanbanSelectMode,
      navigableJobIds,
      offerDrawerOpen,
      openInspector,
      setOfferDrawerOpen,
      stepInspectorJob,
      viewMode,
    };
  });

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.metaKey || event.ctrlKey || event.altKey) return;

      const state = keyboardStateRef.current;

      if (event.key === "Escape") {
        if (hasBlockingModalDialog()) return;
        if (state.agendaOpen) {
          setAgendaOpen(false);
        } else if (state.offerDrawerOpen) {
          state.setOfferDrawerOpen(false);
        } else if (state.insightsOpen) {
          setInsightsOpen(false);
        } else if (state.inspectorJobId) {
          setInspectorJobId(null);
        }
        return;
      }

      if (isEditableElement(event.target)) return;
      if (state.insightsOpen || state.offerDrawerOpen || state.agendaOpen || hasBlockingModalDialog()) {
        return;
      }

      if (event.key === "/") {
        event.preventDefault();
        searchInputRef.current?.focus();
        return;
      }
      if (event.key === "r" || event.key === "R") {
        event.preventDefault();
        void state.handleSyncStatus(state.defaultSyncPlatform);
        return;
      }

      if (state.inspectorJobId) {
        if (!event.shiftKey && event.key === "j") {
          event.preventDefault();
          state.stepInspectorJob(1);
        } else if (!event.shiftKey && event.key === "k") {
          event.preventDefault();
          state.stepInspectorJob(-1);
        }
        return;
      }

      if ((!event.shiftKey && event.key === "j") || event.key === "ArrowDown") {
        if (state.navigableJobIds.length === 0) return;
        event.preventDefault();
        setFocusedJobId((prev) => {
          const idx = prev ? state.navigableJobIds.indexOf(prev) : -1;
          if (idx < 0) return state.navigableJobIds[0];
          return state.navigableJobIds[Math.min(idx + 1, state.navigableJobIds.length - 1)];
        });
        return;
      }

      if ((!event.shiftKey && event.key === "k") || event.key === "ArrowUp") {
        if (state.navigableJobIds.length === 0) return;
        event.preventDefault();
        setFocusedJobId((prev) => {
          const idx = prev ? state.navigableJobIds.indexOf(prev) : -1;
          if (idx <= 0) return state.navigableJobIds[0];
          return state.navigableJobIds[idx - 1];
        });
        return;
      }

      if (event.key === "Enter" && state.focusedJobId) {
        if (event.target instanceof HTMLElement) {
          const interactive = event.target.closest(
            'button, a, input, select, textarea, [role="button"], [role="tab"], [role="menuitem"], [role="option"], [role="checkbox"]',
          );
          if (interactive) {
            const isFocusedCardOpenBtn =
              interactive.classList.contains("job-card-open-btn") &&
              Boolean(interactive.closest('[data-keyboard-focused="true"]'));
            if (!isFocusedCardOpenBtn) {
              return;
            }
          }
        }
        const targetJob = state.filteredJobs.find((item) => item.id === state.focusedJobId);
        if (targetJob) {
          event.preventDefault();
          if (state.viewMode === "kanban" && state.kanbanSelectMode) {
            state.handleToggleSelectJob(targetJob.id);
          } else {
            state.openInspector(targetJob);
          }
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const upcomingAgendaItems = useMemo(() => collectAllUpcomingInterviews(jobs), [jobs]);
  const agendaConflicts = useMemo(
    () => detectAgendaConflicts(upcomingAgendaItems, 60),
    [upcomingAgendaItems],
  );
  const hasAgendaConflict = agendaConflicts.size > 0;
  const nextUpcomingInterview = useMemo(() => findNextUpcomingInterview(jobs), [jobs]);
  const hasBatchBar = selectedJobIds.length > 0;
  const hasInterviewBanner = Boolean(nextUpcomingInterview);

  const offerJobsCount = useMemo(
    () =>
      jobs.filter(
        (job) =>
          resolveEffectiveStage(job) === "offer" || hasOfferPackage(job.offer_package),
      ).length,
    [jobs],
  );

  const inspectorJob = useMemo(
    () => (inspectorJobId ? jobs.find((item) => item.id === inspectorJobId) ?? null : null),
    [inspectorJobId, jobs],
  );

  const handleExportNextInterviewIcs = useCallback(async () => {
    if (!nextUpcomingInterview) return;
    try {
      const status = await exportInterviewIcsFile(
        nextUpcomingInterview.job,
        nextUpcomingInterview.date,
        nextUpcomingInterview.note,
        { round: nextUpcomingInterview.round },
      );
      if (status === "saved") {
        messageApi.success("已导出日程文件");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日程文件失败");
    }
  }, [messageApi, nextUpcomingInterview]);

  const handleOpenExternalMeeting = useCallback(
    async (url: string) => {
      const ok = await openExternalUrl(url);
      if (!ok) {
        messageApi.warning("无法打开会议链接");
      }
    },
    [messageApi],
  );

  const handleExport = useCallback(
    async (format: "csv" | "markdown", scope: "selected" | "filtered" | "all") => {
      let targetIds: string[] | undefined;
      if (scope === "selected" && selectedJobIds.length > 0) {
        targetIds = selectedJobIds.map(String);
      } else if (scope === "filtered") {
        if (filteredJobs.length === 0) {
          messageApi.warning("当前筛选条件下没有可导出的岗位");
          return;
        }
        if (filteredJobs.length < jobs.length) {
          targetIds = filteredJobs.map((job) => job.id);
        }
      }
      const now = new Date();
      const stamp = `${now.getFullYear()}${String(now.getMonth() + 1).padStart(2, "0")}${String(now.getDate()).padStart(2, "0")}`;
      const ext = format === "csv" ? "csv" : "md";
      const filePath = await save({
        defaultPath: `offerflow_jobs_${stamp}.${ext}`,
        filters: [
          {
            name: format === "csv" ? "CSV 文件" : "Markdown 文件",
            extensions: [ext],
          },
        ],
      });
      if (!filePath) return;
      setExporting(true);
      try {
        const result = await invoke<CommandResult<number>>("job_export", {
          path: filePath,
          format,
          jobIds: targetIds ?? null,
        });
        if (!result.success) {
          messageApi.error(commandErrorMessage(result.error, "导出失败"));
          return;
        }
        messageApi.success(`已导出 ${result.data ?? 0} 条岗位`);
      } catch (error: unknown) {
        messageApi.error(error instanceof Error ? error.message : "导出失败");
      } finally {
        setExporting(false);
      }
    },
    [filteredJobs, jobs.length, messageApi, selectedJobIds],
  );

  const handleBatchAnalyze = useCallback(async () => {
    if (!aiConfigured) {
      onConfigureAi();
      return;
    }
    setBatchAnalyzing(true);
    try {
      const result = await invoke<CommandResult<BatchAnalysisResult>>(
        "job_analyze_batch",
        { jobIds: selectedJobIds.map(String), skipAnalyzed: true },
      );
      if (!result.success || !result.data) {
        messageApi.error(commandErrorMessage(result.error, "批量分析失败"));
        return;
      }
      const { analyzed, skipped, failed, failures } = result.data;
      const summary = [
        `已分析 ${analyzed} 个`,
        skipped ? `跳过 ${skipped} 个` : "",
        failed ? `失败 ${failed} 个` : "",
      ]
        .filter(Boolean)
        .join(" · ");
      if (failed > 0) {
        messageApi.warning(`${summary} · ${failures.slice(0, 2).join("；")}`);
      } else {
        messageApi.success(summary);
      }
      setSelectedJobIds([]);
      void loadJobs(false);
      void loadAnalyses();
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "批量分析失败");
    } finally {
      setBatchAnalyzing(false);
    }
  }, [aiConfigured, loadAnalyses, loadJobs, messageApi, onConfigureAi, selectedJobIds]);

  const isFilteredNarrowed = filteredJobs.length < jobs.length;

  const latestSync = useMemo(
    () =>
      syncMetaList
        .map((m) => m.last_synced_at)
        .filter((v): v is string => Boolean(v))
        .sort()
        .pop(),
    [syncMetaList],
  );

  const filterPopoverContent = useMemo(
    () => (
      <div className="job-filter-popover">
        <div className="job-filter-row">
          <span className="job-filter-label">平台</span>
          <Select
            size="small"
            value={platformFilter}
            style={{ width: 152 }}
            onChange={setPlatformFilter}
            options={[
              { label: "全部平台", value: "all" },
              { label: "BOSS 直聘", value: "boss" },
              { label: "猎聘", value: "liepin" },
              { label: "前程无忧", value: "51job" },
            ]}
          />
        </div>
        <div className="job-filter-row">
          <span className="job-filter-label">推进阶段</span>
          <Select
            size="small"
            value={stageFilter}
            style={{ width: 152 }}
            onChange={setStageFilter}
            options={[{ label: "全部阶段", value: "all" }, ...STAGE_OPTIONS]}
          />
        </div>
        <div className="job-filter-row">
          <span className="job-filter-label">沟通状态</span>
          <Select
            size="small"
            value={communicationStatusFilter}
            style={{ width: 152 }}
            onChange={setCommunicationStatusFilter}
            options={[
              { label: "全部沟通", value: "all" },
              { label: "收到约面", value: "interview_invited" },
              { label: "已回复", value: "replied" },
              { label: "未回复", value: "no_reply" },
              { label: "明确拒绝", value: "rejected" },
            ]}
          />
        </div>
        <div className="job-filter-row">
          <span className="job-filter-label">分析状态</span>
          <Select
            size="small"
            value={analysisFilter}
            style={{ width: 152 }}
            onChange={setAnalysisFilter}
            options={[
              { label: "全部分析", value: "all" },
              { label: "已分析", value: "analyzed" },
              { label: "未分析", value: "not_analyzed" },
              { label: `高匹配 ≥ ${highMatchScore}`, value: "high_match" },
            ]}
          />
        </div>
        {activeSecondaryFilterCount > 0 && (
          <div className="job-filter-footer">
            <Button
              size="small"
              type="link"
              onClick={() => {
                setPlatformFilter("all");
                setStageFilter("all");
                setCommunicationStatusFilter("all");
                setAnalysisFilter("all");
              }}
              style={{ padding: 0 }}
            >
              重置筛选
            </Button>
          </div>
        )}
      </div>
    ),
    [
      activeSecondaryFilterCount,
      analysisFilter,
      communicationStatusFilter,
      highMatchScore,
      platformFilter,
      stageFilter,
    ],
  );

  const savedViewsPopoverContent = useMemo(
    () => (
      <div className="job-saved-views-popover">
        <div className="job-saved-views-save">
          <Input
            size="small"
            placeholder="输入视图名称"
            aria-label="视图名称"
            value={newViewName}
            onChange={(event) => setNewViewName(event.target.value)}
            onPressEnter={handleSaveCurrentView}
          />
          <Button
            size="small"
            type="primary"
            disabled={!newViewName.trim()}
            onClick={handleSaveCurrentView}
          >
            保存
          </Button>
        </div>
        {savedViews.length === 0 ? (
          <div className="job-saved-views-empty">暂无已保存视图</div>
        ) : (
          <div className="job-saved-views-list">
            {savedViews.map((view) => (
              <div
                key={view.id}
                className={`job-saved-view-row${activeSavedViewId === view.id ? " is-active" : ""}`}
              >
                <button
                  type="button"
                  className="job-saved-view-apply"
                  onClick={() => handleApplySavedView(view)}
                >
                  {view.name}
                </button>
                <Button
                  size="small"
                  type="text"
                  danger
                  icon={<DeleteOutlined />}
                  aria-label={`删除视图 ${view.name}`}
                  onClick={() => handleDeleteSavedView(view.id)}
                />
              </div>
            ))}
          </div>
        )}
      </div>
    ),
    [
      activeSavedViewId,
      handleApplySavedView,
      handleDeleteSavedView,
      handleSaveCurrentView,
      newViewName,
      savedViews,
    ],
  );

  const quickPills: Array<{ key: QuickFilter; label: string; count: number; urgent?: boolean }> = [
    { key: "all", label: "全部", count: quickCounts.all },
    { key: "unread", label: "未读优先", count: quickCounts.unread, urgent: quickCounts.unread > 0 },
    { key: "silent", label: "沉默待跟进", count: quickCounts.silent },
    { key: "interview", label: "约面与面试", count: quickCounts.interview },
    { key: "high_match", label: "高匹配", count: quickCounts.high_match },
  ];

  const inspectorAnalysis = inspectorJob ? analyses[inspectorJob.id] : undefined;

  const exportMenuItems: MenuProps["items"] =
    selectedJobIds.length > 0
      ? [
          {
            key: "csv-selected",
            label: `导出已选 · ${selectedJobIds.length} · CSV`,
            onClick: () => void handleExport("csv", "selected"),
          },
          {
            key: "md-selected",
            label: `导出已选 · ${selectedJobIds.length} · Markdown`,
            onClick: () => void handleExport("markdown", "selected"),
          },
          { type: "divider" as const },
          {
            key: "csv-all",
            label: "导出全部 CSV",
            onClick: () => void handleExport("csv", "all"),
          },
          {
            key: "md-all",
            label: "导出全部 Markdown",
            onClick: () => void handleExport("markdown", "all"),
          },
        ]
      : isFilteredNarrowed
        ? [
            {
              key: "csv-filtered",
              label: `导出当前筛选 · ${filteredJobs.length} · CSV`,
              onClick: () => void handleExport("csv", "filtered"),
            },
            {
              key: "md-filtered",
              label: `导出当前筛选 · ${filteredJobs.length} · Markdown`,
              onClick: () => void handleExport("markdown", "filtered"),
            },
            { type: "divider" as const },
            {
              key: "csv-all",
              label: "导出全部 CSV",
              onClick: () => void handleExport("csv", "all"),
            },
            {
              key: "md-all",
              label: "导出全部 Markdown",
              onClick: () => void handleExport("markdown", "all"),
            },
          ]
        : [
            {
              key: "csv-all",
              label: "导出全部 CSV",
              onClick: () => void handleExport("csv", "filtered"),
            },
            {
              key: "md-all",
              label: "导出全部 Markdown",
              onClick: () => void handleExport("markdown", "filtered"),
            },
          ];

  const toolbarMoreItems: MenuProps["items"] = [
    {
      key: "insights",
      icon: <BarChartOutlined />,
      label: "转化复盘",
      onClick: () => setInsightsOpen(true),
    },
    {
      key: "offer-compare",
      icon: <SwapOutlined />,
      label: offerJobsCount > 0 ? `Offer 对比 · ${offerJobsCount}` : "Offer 对比",
      onClick: () => setOfferDrawerOpen(true),
    },
    {
      key: "archive-stale",
      icon: <InboxOutlined />,
      label: "归档 14 天未回复",
      onClick: confirmArchiveStale,
    },
    { type: "divider" as const },
    ...exportMenuItems,
  ];

  const syncTooltip = latestSync
    ? `按 R 快捷同步 · 上次同步 ${latestSync.slice(11, 16)} · 不消除手机端未读红点`
    : "按 R 快捷同步 · 不消除手机端未读红点";

  const upcomingMeetingLink =
    nextUpcomingInterview?.meetingLink ?? nextUpcomingInterview?.round?.meeting_link ?? null;
  const canJoinUpcomingMeeting = Boolean(
    upcomingMeetingLink && isSafeExternalUrl(upcomingMeetingLink),
  );
  const showUpcomingRoundLabel = Boolean(
    nextUpcomingInterview?.roundLabel &&
      !nextUpcomingInterview.note.includes(nextUpcomingInterview.roundLabel),
  );

  const tableLoading =
    loading ||
    batchAnalyzing ||
    batchDeleting ||
    batchUpdatingStage ||
    batchUpdatingTags ||
    batchBlacklisting;

  return (
    <div
      className="job-data-page"
      style={{ display: "flex", flexDirection: "column", height: "100%", gap: 12 }}
    >
      {contextHolder}
      {modalContextHolder}

      {/* ── Action-first toolbar ── */}
      <div className="job-toolbar">
        <div className="job-toolbar-left">
          <div className="job-quick-pills" role="tablist" aria-label="快捷筛选">
            {quickPills.map((pill) => (
              <button
                key={pill.key}
                type="button"
                role="tab"
                aria-selected={quickFilter === pill.key}
                className={`job-quick-pill${quickFilter === pill.key ? " is-active" : ""}${pill.urgent ? " is-urgent" : ""}`}
                onClick={() => setQuickFilter(pill.key)}
              >
                <span>{pill.label}</span>
                <span className="job-quick-pill-sep">·</span>
                <span className="job-quick-pill-count">{pill.count}</span>
              </button>
            ))}
          </div>

          {quickFilter === "silent" && (
            <Segmented<SilentThreshold>
              size="small"
              value={silentHours}
              onChange={setSilentHours}
              options={[
                { label: "24h", value: 24 },
                { label: "48h", value: 48 },
                { label: "72h", value: 72 },
              ]}
            />
          )}
        </div>

        <div className="job-toolbar-right">
          <Input
            ref={searchInputRef}
            size="small"
            className="job-search-input"
            placeholder="搜索岗位、公司或笔记"
            title="按 / 快速全文搜索岗位、聊天、JD 与笔记"
            prefix={<SearchOutlined />}
            allowClear
            value={keyword}
            onChange={(e) => setKeyword(e.target.value)}
          />

          {(availableTags.length > 0 || selectedTag !== "all") && (
            <Select<string>
              size="small"
              aria-label="标签筛选"
              className="job-tag-filter-select"
              value={selectedTag}
              onChange={(value) => {
                setSelectedTag(value);
                setActiveSavedViewId(null);
              }}
              options={[
                { label: "全部标签", value: "all" },
                ...availableTags.map((tag) => ({ label: tag, value: tag })),
                ...(selectedTag !== "all" && !availableTags.includes(selectedTag)
                  ? [{ label: selectedTag, value: selectedTag }]
                  : []),
              ]}
            />
          )}

          <Popover
            trigger="click"
            placement="bottomRight"
            open={savedViewsPopoverOpen}
            onOpenChange={setSavedViewsPopoverOpen}
            content={savedViewsPopoverContent}
          >
            <Button
              size="small"
              icon={<BookOutlined />}
              className={activeSavedView ? "job-filter-btn is-active" : "job-filter-btn"}
            >
              {activeSavedView ? `已选视图 · ${activeSavedView.name}` : "视图"}
            </Button>
          </Popover>

          <Popover
            trigger="click"
            placement="bottomRight"
            content={filterPopoverContent}
          >
            <Button
              size="small"
              icon={<FilterOutlined />}
              className={activeSecondaryFilterCount > 0 ? "job-filter-btn is-active" : "job-filter-btn"}
            >
              <span>筛选</span>
              {activeSecondaryFilterCount > 0 && <span className="job-filter-dot" />}
            </Button>
          </Popover>

          <Badge dot={hasAgendaConflict} offset={[-2, 2]}>
            <Button
              size="small"
              icon={<CalendarOutlined />}
              className={hasAgendaConflict ? "job-agenda-btn is-conflict" : "job-agenda-btn"}
              onClick={() => setAgendaOpen(true)}
            >
              {upcomingAgendaItems.length > 0
                ? `面试日程 · ${upcomingAgendaItems.length}`
                : "面试日程"}
            </Button>
          </Badge>

          {viewMode === "kanban" && (
            <>
              <Select<KanbanSortMode>
                size="small"
                aria-label="看板排序"
                className="job-sort-select"
                value={kanbanSort}
                options={KANBAN_SORT_OPTIONS}
                onChange={setKanbanSort}
              />
              <Button
                size="small"
                type={kanbanSelectMode ? "primary" : "default"}
                icon={<CheckSquareOutlined />}
                aria-pressed={kanbanSelectMode}
                onClick={handleToggleKanbanSelectMode}
              >
                {kanbanSelectMode ? "退出多选" : "批量选择"}
              </Button>
            </>
          )}

          <Segmented
            size="small"
            value={viewMode}
            onChange={(val) => setViewMode(val as "table" | "kanban")}
            options={[
              { label: "看板", value: "kanban" },
              { label: "表格", value: "table" },
            ]}
          />

          <Space.Compact size="small">
            <Button
              size="small"
              type="primary"
              loading={syncing}
              title={syncTooltip}
              onClick={() => void handleSyncStatus(defaultSyncPlatform)}
            >
              <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                <IconRefreshSync size={13} spinning={syncing} />
                <span>
                  {syncing
                    ? "同步中…"
                    : defaultSyncPlatform === "liepin"
                      ? "同步猎聘"
                      : defaultSyncPlatform === "51job"
                        ? "同步 51job"
                        : "同步状态"}
                </span>
              </span>
            </Button>
            <Dropdown
              trigger={["click"]}
              menu={{
                items: [
                  {
                    key: "sync-boss",
                    label: <span title="不消除手机端未读红点">同步 BOSS 状态</span>,
                    onClick: () => void handleSyncStatus("boss"),
                  },
                  {
                    key: "sync-liepin",
                    label: <span title="不消除手机端未读红点">同步猎聘状态</span>,
                    onClick: () => void handleSyncStatus("liepin"),
                  },
                  {
                    key: "sync-51job",
                    label: <span title="同步前程无忧投递状态">同步 51job 状态</span>,
                    onClick: () => void handleSyncStatus("51job"),
                  },
                  {
                    key: "sync-all",
                    label: <span title="不消除手机端未读红点">同步全部平台</span>,
                    onClick: () => void handleSyncStatus(undefined),
                  },
                ],
              }}
            >
              <Button
                size="small"
                type="primary"
                disabled={syncing}
                icon={<DownOutlined />}
                aria-label="选择同步平台"
              />
            </Dropdown>
          </Space.Compact>

          <Dropdown trigger={["click"]} menu={{ items: toolbarMoreItems }}>
            <Button
              size="small"
              icon={<EllipsisOutlined />}
              aria-label="更多操作"
              loading={archivingStale || exporting}
            >
              更多
            </Button>
          </Dropdown>
        </div>
      </div>

      {/* ── Unified batch CRM bar (Kanban & Table) ── */}
      {selectedJobIds.length > 0 && (
        <div className="job-batch-bar" role="region" aria-label="批量操作">
          <span className="job-batch-count">已选 · {selectedJobIds.length}</span>
          <div className="job-batch-actions">
            <Dropdown
              trigger={["click"]}
              menu={{
                items: STAGE_OPTIONS.map((opt) => ({
                  key: opt.value,
                  label: opt.label,
                  onClick: () => void handleBatchUpdateStage(opt.value),
                })),
              }}
            >
              <Button size="small" loading={batchUpdatingStage}>
                批量改阶段 <DownOutlined />
              </Button>
            </Dropdown>
            <Popover
              trigger="click"
              placement="bottomLeft"
              open={batchTagPopoverOpen}
              onOpenChange={setBatchTagPopoverOpen}
              content={
                <div className="job-batch-tag-popover">
                  <Select
                    mode="tags"
                    size="small"
                    aria-label="批量编辑标签"
                    placeholder="输入标签或选择预设"
                    style={{ width: 240 }}
                    value={batchTagValues}
                    options={batchTagOptions}
                    onChange={setBatchTagValues}
                  />
                  <Space size={6}>
                    <Button
                      size="small"
                      type="primary"
                      loading={batchUpdatingTags}
                      disabled={batchTagValues.length === 0}
                      onClick={() => void handleBatchUpdateTags("add")}
                    >
                      添加标签
                    </Button>
                    <Button
                      size="small"
                      danger
                      loading={batchUpdatingTags}
                      disabled={batchTagValues.length === 0}
                      onClick={() => void handleBatchUpdateTags("remove")}
                    >
                      移除标签
                    </Button>
                  </Space>
                </div>
              }
            >
              <Button size="small" icon={<TagOutlined />} loading={batchUpdatingTags}>
                批量标签
              </Button>
            </Popover>
            <Button
              size="small"
              icon={<InboxOutlined />}
              loading={batchUpdatingStage}
              onClick={() => void handleBatchUpdateStage("archived")}
            >
              批量归档
            </Button>
            <Popconfirm
              title={`将已选 ${selectedJobIds.length} 条岗位对应的公司加入全局黑名单？`}
              okText="确认拉黑"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => void handleBatchBlacklist()}
            >
              <Button
                size="small"
                danger
                icon={<StopOutlined />}
                loading={batchBlacklisting}
              >
                批量拉黑公司
              </Button>
            </Popconfirm>
            <Button
              size="small"
              type="primary"
              icon={<ThunderboltOutlined />}
              loading={batchAnalyzing}
              onClick={() => void handleBatchAnalyze()}
            >
              批量分析 · {selectedJobIds.length}
            </Button>
            <Popconfirm
              title={`确定批量删除已选的 ${selectedJobIds.length} 条岗位？`}
              description="删除后无法恢复。"
              okText="确认删除"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => void handleBatchDelete()}
            >
              <Button size="small" danger icon={<DeleteOutlined />} loading={batchDeleting}>
                批量删除
              </Button>
            </Popconfirm>
          </div>
          <div className="job-batch-meta">
            {viewMode === "kanban" && filteredJobs.length > selectedJobIds.length && (
              <Button
                size="small"
                type="link"
                onClick={() => setSelectedJobIds(filteredJobs.map((item) => item.id))}
                style={{ padding: "0 4px" }}
              >
                全选当前 · {filteredJobs.length}
              </Button>
            )}
            <Button
              size="small"
              type="link"
              onClick={() => {
                setSelectedJobIds([]);
                setKanbanSelectMode(false);
              }}
              style={{ padding: "0 4px" }}
            >
              取消选择
            </Button>
          </div>
        </div>
      )}

      {/* ── Upcoming interview countdown strip ── */}
      {nextUpcomingInterview && (
        <div className="interview-countdown-strip">
          <div className="interview-countdown-info">
            <CalendarOutlined className="interview-countdown-icon" />
            <span className="interview-countdown-text">
              下一场面试 · {nextUpcomingInterview.job.company_name} ·{" "}
              {nextUpcomingInterview.job.title}
              {showUpcomingRoundLabel ? ` · ${nextUpcomingInterview.roundLabel}` : ""} ·{" "}
              <strong>{nextUpcomingInterview.countdown}</strong>
              {nextUpcomingInterview.note ? ` · ${nextUpcomingInterview.note}` : ""}
            </span>
          </div>
          <div className="interview-countdown-actions">
            {canJoinUpcomingMeeting && (
              <Button
                size="small"
                type="primary"
                icon={<LinkOutlined />}
                onClick={() => void handleOpenExternalMeeting(upcomingMeetingLink!)}
              >
                进入会议
              </Button>
            )}
            <Button
              size="small"
              icon={<ThunderboltOutlined />}
              onClick={() => openInspector(nextUpcomingInterview.job, "analysis", "prep")}
            >
              面试冲刺
            </Button>
            <Button
              size="small"
              type="text"
              onClick={() => openInspector(nextUpcomingInterview.job, "detail")}
            >
              查看详情
            </Button>
            <Button
              size="small"
              icon={<DownloadOutlined />}
              onClick={() => void handleExportNextInterviewIcs()}
            >
              导出 .ics
            </Button>
          </div>
        </div>
      )}

      {/* ── View body ── */}
      {viewMode === "kanban" ? (
        <KanbanView
          jobs={filteredJobs}
          visibleLanes={visibleKanbanLanes}
          analyses={analyses}
          sortMode={kanbanSort}
          selectMode={kanbanSelectMode}
          selectedIdSet={selectedIdSet}
          focusedJobId={focusedJobId}
          searchHitsByJobId={activeWorkspaceHitsByJobId}
          hideEmptyLanes={hideEmptyLanes}
          closedCollapsed={closedLaneCollapsed}
          onClosedCollapsedChange={setClosedLaneCollapsed}
          silentThreshold={silentHours}
          offerJobsCount={offerJobsCount}
          onOpenOfferComparison={handleOpenOfferComparison}
          onToggleSelect={handleToggleSelectJob}
          onResetFilters={resetAllFilters}
          onOpenCard={handleOpenCard}
          onOpenChat={handleOpenChat}
          onOpenSource={handleOpenSourceVoid}
          onBlacklist={onBlacklistCompany ? handleBlacklist : undefined}
          onDelete={confirmDeleteJob}
          onChangeStage={handleChangeStageVoid}
        />
      ) : (
        <ErrorBoundary variant="section" resetKey="job-table">
          <Suspense fallback={tableFallback}>
            <LazyJobTableView
              jobs={tableOrderedJobs}
              analyses={analyses}
              activeWorkspaceHitsByJobId={activeWorkspaceHitsByJobId}
              loading={tableLoading}
              selectedJobIds={selectedJobIds}
              onSelectedJobIdsChange={setSelectedJobIds}
              focusedJobId={focusedJobId}
              silentHours={silentHours}
              effectiveTablePage={effectiveTablePage}
              tablePageSize={tablePageSize}
              tableSorter={tableSorter}
              onTableChange={handleTableChange}
              hasBatchBar={hasBatchBar}
              hasInterviewBanner={hasInterviewBanner}
              hasBlacklistAction={Boolean(onBlacklistCompany)}
              onOpenInspector={openInspector}
              onChangeStage={handleChangeStageVoid}
              onOpenSource={handleOpenSourceVoid}
              onBlacklist={handleBlacklist}
              onDelete={confirmDeleteJob}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {/* ── Unified 640px Right-Side Inspector Drawer ── */}
      {inspectorJob && (
        <JobInspectorDrawer
          job={inspectorJob}
          analysis={inspectorAnalysis}
          allJobs={jobs}
          activeTab={inspectorTab}
          onTabChange={setInspectorTab}
          onClose={handleCloseInspector}
          navIndex={inspectorNavIndex}
          navTotal={navigableJobIds.length}
          onStepJob={stepInspectorJob}
          aiConfigured={aiConfigured}
          llmConfigured={llmConfigured}
          onConfigureAi={onConfigureAi}
          analysisTabRequest={analysisTabRequest}
          onChangeStage={handleChangeStageVoid}
          onOpenSource={handleOpenSourceVoid}
          onBlacklist={onBlacklistCompany ? handleBlacklist : undefined}
          onBlacklistCompany={onBlacklistCompany}
          onDelete={confirmDeleteJob}
          onDeliveryResolved={handleDeliveryResolved}
          onJobUpdated={handleJobBriefUpdated}
          onSelectRelatedJob={handleSelectRelatedJob}
          onAnalyzed={handleAnalyzed}
        />
      )}

      {/* ── Conversion Insights Drawer ── */}
      {insightsOpen && (
        <ErrorBoundary variant="section" resetKey="insights" onReset={handleCloseInsights}>
          <Suspense fallback={null}>
            <LazyConversionInsightsDrawer
              open={insightsOpen}
              onClose={handleCloseInsights}
              keyboard={false}
              onApplyRecommendation={onApplyRecommendation}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {/* ── Cross-Job Offer Comparison Drawer ── */}
      {offerDrawerOpen && (
        <ErrorBoundary variant="section" resetKey="offer-compare" onReset={handleCloseOfferComparison}>
          <Suspense fallback={null}>
            <LazyOfferComparisonDrawer
              open={offerDrawerOpen}
              onClose={handleCloseOfferComparison}
              jobs={jobs}
              analyses={analyses}
              onInspectJob={handleInspectOfferJob}
            />
          </Suspense>
        </ErrorBoundary>
      )}

      {/* ── Unified Interview Agenda Drawer ── */}
      {agendaOpen && (
        <ErrorBoundary variant="section" resetKey="agenda" onReset={handleCloseAgenda}>
          <Suspense fallback={null}>
            <LazyInterviewAgendaDrawer
              open={agendaOpen}
              onClose={handleCloseAgenda}
              jobs={jobs}
              onInspectJob={handleInspectAgendaJob}
            />
          </Suspense>
        </ErrorBoundary>
      )}
    </div>
  );
};

export default JobDataPage;
