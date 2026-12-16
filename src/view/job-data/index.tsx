import { Suspense, lazy, memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Badge,
  Button,
  Checkbox,
  Drawer,
  Dropdown,
  Empty,
  Input,
  Modal,
  Popconfirm,
  Popover,
  Segmented,
  Select,
  Space,
  Spin,
  Table,
  Tabs,
  Tag,
  Typography,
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
  EyeOutlined,
  FileTextOutlined,
  FilterOutlined,
  InboxOutlined,
  LeftOutlined,
  LinkOutlined,
  MessageOutlined,
  RightOutlined,
  SearchOutlined,
  StopOutlined,
  SwapOutlined,
  TagOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import type { ColumnsType } from "antd/es/table";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import {
  formatWorkspaceSearchField,
  type CommunicationStatus,
  type CompanyReplyStats,
  type CrossPlatformSibling,
  type JobDetail,
  type JobListItem,
  type JobPipelineStage,
  type JobPlatform,
  type PlatformSyncMeta,
  type SyncStatusSummary,
  type WorkspaceSearchHit,
} from "../../types/job-detail";
import {
  hasAnalysisReport,
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import { DEFAULT_HIGH_MATCH_SCORE } from "../../types/app-config";
import { ErrorBoundary } from "../../components/ErrorBoundary";
import {
  hasOfferPackage,
  PRESET_JOB_TAGS,
  type AnalysisReportTab,
} from "./job-helpers";
import { useJobDataRefresh } from "../../hooks/useJobDataRefresh";
import { IconRefreshSync, PlatformBadgeIcon } from "../../components/icons";
import { isSafeExternalUrl, openExternalUrl } from "../../lib/external-link";
import {
  collectAllUpcomingInterviews,
  detectAgendaConflicts,
  exportInterviewIcsFile,
  findNextInterviewForJob,
  findNextUpcomingInterview,
} from "../../lib/ics";
import {
  formatSilentDuration,
  getSilentHours,
  isSilentFollowUpCandidate,
} from "../../lib/follow-up";
import { detectJobRiskSignals } from "../../lib/blacklist-presets";
import "./style.css";

const LazyJobBrief = lazy(() => import("./JobBrief"));
const LazyAnalysisReport = lazy(() => import("./AnalysisReport"));
const LazyChatThreadPanel = lazy(() =>
  import("./ChatThread").then((mod) => ({ default: mod.ChatThreadPanel })),
);
const LazyConversionInsightsDrawer = lazy(() => import("./ConversionInsightsDrawer"));
const LazyOfferComparisonDrawer = lazy(() => import("./OfferComparisonDrawer"));
const LazyInterviewAgendaDrawer = lazy(() => import("./InterviewAgendaDrawer"));

const drawerBodyFallback = (
  <div style={{ display: "flex", justifyContent: "center", padding: "48px 0" }}>
    <Spin />
  </div>
);

function isAnalysisSummaryEqual(
  a: InterviewJobAnalysis,
  b: InterviewJobAnalysis,
): boolean {
  if (a === b) return true;
  return (
    a.job_id === b.job_id &&
    a.analyzed_at === b.analyzed_at &&
    a.match_score === b.match_score &&
    (a.parse_error ?? null) === (b.parse_error ?? null) &&
    a.fit_summary === b.fit_summary &&
    (a.prep_pack?.generated_at ?? null) === (b.prep_pack?.generated_at ?? null)
  );
}

/**
 * 按 job_id 做分析列表的结构共享：未变更条目复用旧引用，整表未变时返回原 prev 对象，
 * 避免 3s/20s 轮询触发全页筛选、排序与看板卡片无意义重渲染。
 */
export function reconcileAnalysesMap(
  prev: Record<string, InterviewJobAnalysis>,
  incoming: InterviewJobAnalysis[],
): Record<string, InterviewJobAnalysis> {
  const prevKeys = Object.keys(prev);
  let changed = incoming.length !== prevKeys.length;
  const next: Record<string, InterviewJobAnalysis> = {};
  for (const item of incoming) {
    const existing = prev[item.job_id];
    if (existing && isAnalysisSummaryEqual(existing, item)) {
      next[item.job_id] = existing;
    } else {
      next[item.job_id] = item;
      changed = true;
    }
  }
  return changed ? next : prev;
}

/** 与 Rust 侧 BatchAnalysisResult 对应 */
interface BatchAnalysisResult {
  analyzed: number;
  skipped: number;
  failed: number;
  failures: string[];
}

const getJobPlatform = (job: JobDetail): "boss" | "liepin" | "51job" =>
  job.platform === "51job" || job.id.startsWith("51job:")
    ? "51job"
    : job.platform === "liepin" || job.id.startsWith("liepin:")
      ? "liepin"
      : "boss";

type AnalysisFilter = "all" | "analyzed" | "not_analyzed" | "high_match";
export type QuickFilter = "all" | "unread" | "silent" | "interview" | "high_match";
type SilentThreshold = 24 | 48 | 72;
type InspectorTab = "detail" | "chat" | "analysis";

export interface SavedJobView {
  id: string;
  name: string;
  search: string;
  platformFilter: JobPlatform | "all";
  profileFilter: string;
  quickFilter: QuickFilter;
  analysisFilter: AnalysisFilter;
  tagFilter: string;
  stageFilter?: JobPipelineStage | "all";
  communicationStatusFilter?: CommunicationStatus | "all";
}

const SAVED_VIEWS_STORAGE_KEY = "offerflow.job_saved_views.v1";

function loadSavedJobViews(): SavedJobView[] {
  try {
    if (typeof window === "undefined" || !window.localStorage) return [];
    const raw = window.localStorage.getItem(SAVED_VIEWS_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is SavedJobView =>
        Boolean(item) &&
        typeof item === "object" &&
        typeof (item as SavedJobView).id === "string" &&
        typeof (item as SavedJobView).name === "string" &&
        (item as SavedJobView).name.trim().length > 0,
    );
  } catch {
    return [];
  }
}

function persistSavedJobViews(views: SavedJobView[]): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(SAVED_VIEWS_STORAGE_KEY, JSON.stringify(views));
  } catch {
    // ignore storage quota/privacy mode failures
  }
}

const FOCUSED_FILTERS: ReadonlySet<QuickFilter> = new Set([
  "unread",
  "silent",
  "interview",
]);

const INTERVIEW_STAGES: ReadonlySet<JobPipelineStage> = new Set([
  "interview_scheduled",
  "interviewing",
  "offer",
]);

/** 与分析报告里的评分配色保持一致 */
const matchScoreColor = (score: number): string =>
  score >= 80 ? "green" : score >= 60 ? "gold" : "red";

/** 列表和看板共用的匹配度展示 */
function MatchScoreTag({
  analysis,
  preMatchScore,
  preMatchReason,
}: {
  analysis?: InterviewJobAnalysis;
  preMatchScore?: number | null;
  preMatchReason?: string | null;
}) {
  if (analysis && hasCompletedAnalysisScore(analysis)) {
    return (
      <Tag color={matchScoreColor(analysis.match_score)} className="match-tag">
        {analysis.match_score} 分
      </Tag>
    );
  }
  if (analysis?.parse_error) {
    return <Tag color="orange">解析失败</Tag>;
  }
  if (preMatchScore != null) {
    return (
      <Tag
        color={matchScoreColor(preMatchScore)}
        className="match-tag is-pre-match"
        title={preMatchReason?.trim() || undefined}
      >
        初筛 {preMatchScore}
      </Tag>
    );
  }
  return <Tag className="match-tag is-empty">未分析</Tag>;
}

const formatShortPlatform = (platform: string): string =>
  platform === "51job" || platform === "job51"
    ? "51job"
    : platform === "liepin"
      ? "猎聘"
      : "BOSS";

function CrossPlatformSiblingPill({
  siblings,
}: {
  siblings?: CrossPlatformSibling[];
}) {
  if (!siblings || siblings.length === 0) return null;
  const hasRejected = siblings.some((item) => item.is_rejected);
  const tooltip = siblings
    .map(
      (item) =>
        `${formatShortPlatform(item.platform)} · ${item.title}${item.is_rejected ? " · 曾婉拒" : ""}`,
    )
    .join("\n");
  return (
    <span
      className={`job-card-sibling${hasRejected ? " is-rejected" : ""}`}
      title={tooltip}
    >
      {hasRejected ? "曾婉拒" : `跨平台 · ${siblings.length}`}
    </span>
  );
}

function CompanyLowReplyBadge({
  stats,
}: {
  stats?: CompanyReplyStats | null;
}) {
  if (!stats || stats.total_jobs < 2 || stats.replied_jobs !== 0) return null;
  return (
    <span className="job-card-low-reply">
      该公司 {stats.total_jobs} 岗 0 回复
    </span>
  );
}

const COMMUNICATION_STATUS_META: Record<
  CommunicationStatus,
  { label: string; color: string }
> = {
  rejected: { label: "明确拒绝", color: "red" },
  interview_invited: { label: "收到约面", color: "purple" },
  replied: { label: "已回复", color: "green" },
  no_reply: { label: "未回复", color: "orange" },
};

const renderCommunicationStatus = (status: CommunicationStatus) => {
  const meta = COMMUNICATION_STATUS_META[status];
  return <Tag color={meta.color}>{meta.label}</Tag>;
};

const ZH_MONTH_DAY_TIME_FORMATTER = new Intl.DateTimeFormat("zh-CN", {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
});

const formatMonthDayTime = (value: number | string): string => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : ZH_MONTH_DAY_TIME_FORMATTER.format(date);
};

const formatLatestMessageTime = (time: number): string => formatMonthDayTime(time);

const renderLatestMessage = (job: JobListItem) => {
  if (!job.latest_message?.trim()) {
    return "-";
  }

  return (
    <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
      {typeof job.latest_message_received === "boolean" && (
        <Tag color={job.latest_message_received ? "green" : "blue"} style={{ margin: 0 }}>
          {job.latest_message_received ? "招聘方" : "我"}
        </Tag>
      )}
      {job.latest_message_at != null && (
        <Typography.Text type="secondary" style={{ flex: "0 0 auto", fontSize: 12 }}>
          {formatLatestMessageTime(job.latest_message_at)}
        </Typography.Text>
      )}
      <Typography.Text ellipsis title={job.latest_message} style={{ minWidth: 0, flex: 1 }}>
        {job.latest_message}
      </Typography.Text>
    </div>
  );
};

/* ────────── CRM stage & Kanban lane config ────────── */

const STAGE_META: Record<JobPipelineStage, { label: string; color: string }> = {
  pending: { label: "已打招呼", color: "default" },
  applied: { label: "已发简历", color: "blue" },
  replied: { label: "HR 已回复", color: "green" },
  interview_scheduled: { label: "已约面", color: "cyan" },
  interviewing: { label: "面试中", color: "purple" },
  offer: { label: "已拿 Offer", color: "gold" },
  rejected: { label: "已婉拒", color: "orange" },
  archived: { label: "已归档", color: "default" },
};

const STAGE_OPTIONS: Array<{ value: JobPipelineStage; label: string }> = (
  Object.entries(STAGE_META) as Array<[JobPipelineStage, { label: string; color: string }]>
).map(([value, meta]) => ({ value, label: meta.label }));

const STAGE_MENU_ITEMS: MenuProps["items"] = STAGE_OPTIONS.map((opt) => ({
  key: opt.value,
  label: opt.label,
}));

const EMPTY_TABLE_COLUMNS: ColumnsType<JobListItem> = [];
const EMPTY_WORKSPACE_HITS: Record<string, WorkspaceSearchHit> = {};
const EMPTY_WORKSPACE_HITS_STATE: {
  query: string;
  hits: Record<string, WorkspaceSearchHit>;
} = {
  query: "",
  hits: EMPTY_WORKSPACE_HITS,
};
const WORKSPACE_SEARCH_DEBOUNCE_MS = 180;

export function resolveEffectiveStage(job: JobListItem): JobPipelineStage {
  if (job.effective_stage) return job.effective_stage;
  if (job.pipeline_stage) return job.pipeline_stage;
  if (job.communication_status === "rejected") return "rejected";
  if (job.communication_status === "interview_invited") return "interview_scheduled";
  if (
    job.communication_status === "replied" ||
    job.is_reply ||
    (job.unread_count ?? 0) > 0
  ) {
    return "replied";
  }
  if (job.is_send_resume) return "applied";
  return "pending";
}

interface KanbanLane {
  key: string;
  label: string;
  color: string;
  hint: string;
  stages: JobPipelineStage[];
  primaryStage: JobPipelineStage;
  collapsible?: boolean;
}

const KANBAN_LANES: KanbanLane[] = [
  {
    key: "pending",
    label: "已打招呼",
    color: "#94a3b8",
    hint: "已建联打招呼，尚未发送简历",
    stages: ["pending"],
    primaryStage: "pending",
  },
  {
    key: "applied",
    label: "已发简历",
    color: "#4f46e5",
    hint: "已投递简历，等待回应",
    stages: ["applied"],
    primaryStage: "applied",
  },
  {
    key: "replied",
    label: "HR 已回复",
    color: "#10b981",
    hint: "对方已回应，优先推进约面",
    stages: ["replied"],
    primaryStage: "replied",
  },
  {
    key: "interview",
    label: "约面与面试",
    color: "#8b5cf6",
    hint: "已收到约面或正在面试流程中",
    stages: ["interview_scheduled", "interviewing"],
    primaryStage: "interview_scheduled",
  },
  {
    key: "offer",
    label: "Offer",
    color: "#eab308",
    hint: "已拿到 Offer 或谈薪中",
    stages: ["offer"],
    primaryStage: "offer",
  },
  {
    key: "closed",
    label: "已婉拒 / 归档",
    color: "#f97316",
    hint: "明确不合适或主动归档",
    stages: ["rejected", "archived"],
    primaryStage: "rejected",
    collapsible: true,
  },
];

function getUpcomingInterviewMs(job: JobListItem, now: Date): number | null {
  const next = findNextInterviewForJob(job, now, { maxDaysMs: Infinity });
  return next ? next.date.getTime() : null;
}

export type KanbanSortMode =
  | "default"
  | "match_score"
  | "latest_message"
  | "salary"
  | "silent_longest";

const KANBAN_SORT_OPTIONS: Array<{ value: KanbanSortMode; label: string }> = [
  { value: "default", label: "默认排序" },
  { value: "match_score", label: "匹配分优先" },
  { value: "latest_message", label: "最新沟通" },
  { value: "salary", label: "薪资优先" },
  { value: "silent_longest", label: "沉默最久" },
];

export function parseSalaryMonthlyK(raw?: string | null): number {
  if (!raw) return -1;
  const text = raw.trim();
  if (!text || /面议/.test(text)) return -1;

  const monthsMatch = /([1-9]\d?(?:\.\d+)?)\s*薪/.exec(text);
  const monthsFactor = monthsMatch ? Number(monthsMatch[1]) / 12 : 1;

  const kMatch = /(\d+(?:\.\d+)?)\s*(?:[-~至]\s*(\d+(?:\.\d+)?))?\s*[kK千]/i.exec(text);
  if (kMatch) {
    const low = Number(kMatch[1]);
    const high = kMatch[2] ? Number(kMatch[2]) : low;
    if (Number.isFinite(low) && Number.isFinite(high)) {
      return ((low + high) / 2) * monthsFactor;
    }
  }

  const wanMatch = /(\d+(?:\.\d+)?)\s*(?:[-~至]\s*(\d+(?:\.\d+)?))?\s*[万wW]/.exec(text);
  if (wanMatch) {
    const low = Number(wanMatch[1]);
    const high = wanMatch[2] ? Number(wanMatch[2]) : low;
    if (Number.isFinite(low) && Number.isFinite(high)) {
      const mid = (low + high) / 2;
      const isAnnual = /年/.test(text) || (!/月/.test(text) && mid >= 10);
      return isAnnual ? (mid * 10) / 12 : mid * 10 * monthsFactor;
    }
  }

  const dayMatch = /(\d+(?:\.\d+)?)\s*(?:[-~至]\s*(\d+(?:\.\d+)?))?\s*元?\s*\/\s*[天日]/.exec(text);
  if (dayMatch) {
    const low = Number(dayMatch[1]);
    const high = dayMatch[2] ? Number(dayMatch[2]) : low;
    if (Number.isFinite(low) && Number.isFinite(high)) {
      return (((low + high) / 2) * 22) / 1000;
    }
  }

  const yuanMatch = /(\d{4,6})\s*(?:[-~至]\s*(\d{4,6}))?/.exec(text);
  if (yuanMatch) {
    const low = Number(yuanMatch[1]);
    const high = yuanMatch[2] ? Number(yuanMatch[2]) : low;
    if (Number.isFinite(low) && Number.isFinite(high)) {
      return (((low + high) / 2) / 1000) * monthsFactor;
    }
  }

  return -1;
}

function getEffectiveMatchScore(
  job: JobListItem,
  analyses: Record<string, InterviewJobAnalysis>,
): number {
  const analysis = analyses[job.id];
  if (analysis && hasCompletedAnalysisScore(analysis)) {
    return analysis.match_score;
  }
  return job.pre_match_score ?? -1;
}

function compareDefaultGeneralLane(a: JobListItem, b: JobListItem): number {
  const unreadA = a.unread_count ?? 0;
  const unreadB = b.unread_count ?? 0;
  if (unreadA > 0 !== unreadB > 0) {
    return unreadB > 0 ? 1 : -1;
  }
  if (unreadA !== unreadB) {
    return unreadB - unreadA;
  }
  return b.created_at.localeCompare(a.created_at);
}

function groupByLane(
  jobs: JobListItem[],
  analyses: Record<string, InterviewJobAnalysis>,
  sortMode: KanbanSortMode,
): Array<KanbanLane & { jobs: JobListItem[] }> {
  const lanes = KANBAN_LANES.map((lane) => ({ ...lane, jobs: [] as JobListItem[] }));
  const laneByStage = new Map<JobPipelineStage, (typeof lanes)[number]>();
  for (const lane of lanes) {
    for (const stage of lane.stages) {
      laneByStage.set(stage, lane);
    }
  }
  for (const job of jobs) {
    const stage = resolveEffectiveStage(job);
    const lane = laneByStage.get(stage) ?? lanes[0];
    lane.jobs.push(job);
  }
  const now = new Date();
  const nowMs = now.getTime();
  // Schwarzian transform: precompute O(N) sort keys once before .sort() so regex/date parsing never runs O(N log N) times.
  for (const lane of lanes) {
    if (lane.jobs.length <= 1) continue;
    if (sortMode === "default") {
      if (lane.key === "replied" || lane.key === "interview") {
        const decorated = lane.jobs.map((job) => ({
          job,
          unread: job.unread_count ?? 0,
          interviewMs: getUpcomingInterviewMs(job, now),
          msgAt: job.latest_message_at ?? 0,
        }));
        decorated.sort((a, b) => {
          if (a.unread > 0 !== b.unread > 0) return b.unread > 0 ? 1 : -1;
          if (a.unread !== b.unread) return b.unread - a.unread;
          if (a.interviewMs !== null && b.interviewMs !== null && a.interviewMs !== b.interviewMs) {
            return a.interviewMs - b.interviewMs;
          }
          if ((a.interviewMs !== null) !== (b.interviewMs !== null)) {
            return a.interviewMs !== null ? -1 : 1;
          }
          if (a.msgAt !== b.msgAt) return b.msgAt - a.msgAt;
          return b.job.created_at.localeCompare(a.job.created_at);
        });
        lane.jobs = decorated.map((entry) => entry.job);
      } else {
        lane.jobs.sort(compareDefaultGeneralLane);
      }
    } else if (sortMode === "match_score") {
      const decorated = lane.jobs.map((job) => ({
        job,
        score: getEffectiveMatchScore(job, analyses),
        msgAt: job.latest_message_at ?? 0,
      }));
      decorated.sort((a, b) => {
        const diff = b.score - a.score;
        if (diff !== 0) return diff;
        const msgDiff = b.msgAt - a.msgAt;
        if (msgDiff !== 0) return msgDiff;
        return b.job.created_at.localeCompare(a.job.created_at);
      });
      lane.jobs = decorated.map((entry) => entry.job);
    } else if (sortMode === "latest_message") {
      lane.jobs.sort((a, b) => {
        const msgDiff = (b.latest_message_at ?? 0) - (a.latest_message_at ?? 0);
        if (msgDiff !== 0) return msgDiff;
        const updDiff = b.updated_at.localeCompare(a.updated_at);
        if (updDiff !== 0) return updDiff;
        return b.created_at.localeCompare(a.created_at);
      });
    } else if (sortMode === "salary") {
      const decorated = lane.jobs.map((job) => ({
        job,
        salaryK: parseSalaryMonthlyK(job.salary),
      }));
      decorated.sort((a, b) => {
        const salDiff = b.salaryK - a.salaryK;
        if (salDiff !== 0) return salDiff;
        return b.job.created_at.localeCompare(a.job.created_at);
      });
      lane.jobs = decorated.map((entry) => entry.job);
    } else if (sortMode === "silent_longest") {
      const decorated = lane.jobs.map((job) => ({
        job,
        hrRead: job.hr_read ? 1 : 0,
        silent: getSilentHours(job, nowMs) ?? -1,
      }));
      decorated.sort((a, b) => {
        // 已查看未回优先：HR 看过没回比单纯沉默更值得跟进
        if (b.hrRead !== a.hrRead) return b.hrRead - a.hrRead;
        if (b.silent !== a.silent) return b.silent - a.silent;
        return b.job.created_at.localeCompare(a.job.created_at);
      });
      lane.jobs = decorated.map((entry) => entry.job);
    }
  }
  return lanes;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.isContentEditable) return true;
  const editableAncestor = target.closest("[contenteditable]");
  if (editableAncestor && editableAncestor.getAttribute("contenteditable") !== "false") {
    return true;
  }
  return Boolean(target.closest(".ant-select, .ant-picker"));
}

function isElementVisibleInDom(el: Element): boolean {
  if (!el.isConnected) return false;
  let cur: Element | null = el;
  while (cur) {
    if (cur.getAttribute("aria-hidden") === "true") return false;
    if (cur instanceof HTMLElement) {
      if (cur.hidden) return false;
      if (
        cur.classList.contains("ant-drawer-content-wrapper-hidden") ||
        cur.classList.contains("ant-modal-hidden") ||
        cur.classList.contains("ant-dropdown-hidden") ||
        cur.classList.contains("ant-popover-hidden") ||
        cur.classList.contains("ant-select-dropdown-hidden")
      ) {
        return false;
      }
      if (cur.style.display === "none" || cur.style.visibility === "hidden") {
        return false;
      }
      const computed = window.getComputedStyle(cur);
      if (computed.display === "none" || computed.visibility === "hidden") {
        return false;
      }
    }
    cur = cur.parentElement;
  }
  return true;
}

function isJobDataManagedDrawerDialog(dialog: Element): boolean {
  return Boolean(
    dialog.closest(".job-inspector-drawer") ||
      dialog.querySelector(".job-inspector-drawer") ||
      dialog.closest(".job-insights-drawer") ||
      dialog.querySelector(".insights-drawer-body") ||
      dialog.querySelector(".offer-compare-body") ||
      dialog.closest(".interview-agenda-drawer") ||
      dialog.querySelector(".interview-agenda-body"),
  );
}

const FLOATING_OVERLAY_SELECTOR =
  ".ant-dropdown:not(.ant-dropdown-hidden), .ant-popover:not(.ant-popover-hidden), .ant-select-dropdown:not(.ant-select-dropdown-hidden)";

function hasBlockingModalDialog(): boolean {
  const dialogs = document.querySelectorAll('[role="dialog"][aria-modal="true"]');
  for (const dialog of Array.from(dialogs)) {
    if (isJobDataManagedDrawerDialog(dialog)) {
      continue;
    }
    if (isElementVisibleInDom(dialog)) {
      return true;
    }
  }
  const overlays = document.querySelectorAll(FLOATING_OVERLAY_SELECTOR);
  for (const overlay of Array.from(overlays)) {
    if (isElementVisibleInDom(overlay)) {
      return true;
    }
  }
  return false;
}

/* ────────── Job card renderer ────────── */

const JobKanbanCard = memo(function JobKanbanCard({
  job,
  analysis,
  dragging,
  selectMode,
  selected,
  focused,
  searchMatchField,
  searchMatchSnippet,
  silentThreshold,
  onToggleSelect,
  onDragStart,
  onDragEnd,
  onOpenCard,
  onOpenChat,
  onOpenSource,
  onBlacklist,
  onDelete,
  onChangeStage,
}: {
  job: JobListItem;
  analysis?: InterviewJobAnalysis;
  dragging: boolean;
  selectMode: boolean;
  selected: boolean;
  focused: boolean;
  searchMatchField?: string;
  searchMatchSnippet?: string;
  silentThreshold: SilentThreshold;
  onToggleSelect: (jobId: string) => void;
  onDragStart: (jobId: string) => void;
  onDragEnd: () => void;
  onOpenCard: (job: JobListItem) => void;
  onOpenChat: (job: JobListItem) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
}) {
  const platform = getJobPlatform(job);
  const stage = resolveEffectiveStage(job);
  const silentHours = getSilentHours(job);
  const showSilentChip = silentHours !== null && silentHours >= silentThreshold;
  const time = useMemo(() => formatMonthDayTime(job.created_at), [job.created_at]);
  const riskSignals = useMemo(
    () => detectJobRiskSignals(job),
    [job.title, job.company_name, job.detail],
  );

  const moreMenu = useMemo<MenuProps>(
    () => ({
      items: [
        ...(onBlacklist && job.company_name.trim()
          ? [
              {
                key: "blacklist",
                icon: <StopOutlined />,
                label: "拉黑公司",
                onClick: () => onBlacklist(job.company_name),
              },
            ]
          : []),
        {
          key: "delete",
          danger: true,
          icon: <DeleteOutlined />,
          label: "删除",
          onClick: () => onDelete(job),
        },
      ],
    }),
    [job, onBlacklist, onDelete],
  );

  const stageMenu = useMemo<MenuProps>(
    () => ({
      selectedKeys: [stage],
      items: STAGE_MENU_ITEMS,
      onClick: ({ key }) => onChangeStage(job, key as JobPipelineStage),
    }),
    [job, onChangeStage, stage],
  );

  const handleCardActivate = () => {
    if (selectMode) {
      onToggleSelect(job.id);
    } else {
      onOpenCard(job);
    }
  };

  return (
    <article
      className={`job-card${dragging ? " is-dragging" : ""}${selected ? " is-selected" : ""}${focused ? " job-card--focused" : ""}`}
      data-job-id={job.id}
      data-keyboard-focused={focused ? "true" : undefined}
      draggable={!selectMode}
      onDragStart={(event) => {
        if (selectMode) return;
        event.dataTransfer.setData("text/plain", job.id);
        event.dataTransfer.effectAllowed = "move";
        onDragStart(job.id);
      }}
      onDragEnd={onDragEnd}
    >
      <div className="job-card-top">
        {selectMode && (
          <span className="job-card-select">
            <Checkbox
              checked={selected}
              aria-label={`选择 ${job.title}`}
              onChange={() => onToggleSelect(job.id)}
            />
          </span>
        )}
        <button
          type="button"
          className="job-card-open-btn"
          title={selectMode ? "点击切换选中状态" : "点击打开详情，拖拽卡片切换阶段"}
          onClick={handleCardActivate}
        >
          <span className="job-card-title">{job.title}</span>
        </button>
        {(job.unread_count ?? 0) > 0 && (
          <span className="job-card-unread">未读 {job.unread_count}</span>
        )}
        <MatchScoreTag
          analysis={analysis}
          preMatchScore={job.pre_match_score}
          preMatchReason={job.pre_match_reason}
        />
      </div>

      <div className="job-card-company">
        <PlatformBadgeIcon platform={platform} size={15} />
        <span>{job.company_name}</span>
      </div>

      <div className="job-card-tags">
        {job.salary && <span className="job-card-chip salary">{job.salary}</span>}
        {job.location && <span className="job-card-chip">{job.location}</span>}
        {job.recruiter_active_time?.trim() && (
          <span className="job-card-chip">{job.recruiter_active_time.trim()}</span>
        )}
        <CrossPlatformSiblingPill siblings={job.cross_platform_siblings} />
        <CompanyLowReplyBadge stats={job.company_reply_stats} />
        {riskSignals.map((signal) => (
          <Tag
            key={signal.kind}
            color="volcano"
            style={{ margin: 0 }}
            title={`命中：${signal.matched}`}
          >
            {signal.label}
          </Tag>
        ))}
        {job.communication_status === "interview_invited" && (
          <span className="job-card-invite">收到约面</span>
        )}
        {job.hr_read && silentHours !== null && (
          <span className="job-card-chip" title="HR 已查看最后一条消息但未回复">
            已查看
          </span>
        )}
        {showSilentChip && (
          <span className="job-card-silent">{formatSilentDuration(silentHours)}</span>
        )}
        {job.interview_at && (
          <span className="job-card-chip" title={job.interview_at}>
            <CalendarOutlined /> {job.interview_at}
          </span>
        )}
        {job.notes && (
          <span className="job-card-chip" title={job.notes}>
            <FileTextOutlined /> 有笔记
          </span>
        )}
        {job.tags && job.tags.length > 0 && (
          <>
            {job.tags.slice(0, 2).map((tag) => (
              <Tag key={tag} color="geekblue" className="job-card-custom-tag">
                {tag}
              </Tag>
            ))}
            {job.tags.length > 2 && (
              <Tag
                className="job-card-custom-tag is-overflow"
                title={job.tags.slice(2).join("、")}
              >
                {`+${job.tags.length - 2}`}
              </Tag>
            )}
          </>
        )}
      </div>

      {job.latest_message?.trim() && (
        <div
          className={`job-card-preview${job.latest_message_received === true ? " is-received" : ""}`}
          title={job.latest_message}
        >
          {typeof job.latest_message_received === "boolean"
            ? job.latest_message_received
              ? "HR："
              : "我："
            : ""}
          {job.latest_message}
        </div>
      )}

      {searchMatchSnippet && (
        <div className="job-card-search-hit" title={searchMatchSnippet}>
          {searchMatchField && (
            <span className="job-card-search-hit-field">{searchMatchField}</span>
          )}
          <span className="job-card-search-hit-text">{searchMatchSnippet}</span>
        </div>
      )}

      <div className="job-card-foot">
        <div className="job-card-foot-left">
          <Dropdown trigger={["click"]} menu={stageMenu}>
            <button type="button" className="job-card-stage-pill" title="切换阶段">
              <span>{STAGE_META[stage].label}</span>
              <DownOutlined style={{ fontSize: 9 }} />
            </button>
          </Dropdown>
          <span className="job-card-time">{time}</span>
        </div>

        <div className="job-card-foot-right">
          {showSilentChip && (
            <button
              type="button"
              className="job-card-followup-btn"
              onClick={() => onOpenChat(job)}
            >
              跟进
            </button>
          )}
          <div className="job-card-actions">
            <Button
              size="small"
              type="text"
              icon={<MessageOutlined />}
              title="沟通"
              aria-label="沟通"
              onClick={() => onOpenChat(job)}
            />
            {job.source_url && (
              <Button
                size="small"
                type="text"
                icon={<LinkOutlined />}
                title="打开原网页"
                aria-label="打开原网页"
                onClick={() => onOpenSource(job)}
              />
            )}
            <Dropdown trigger={["click"]} menu={moreMenu}>
              <Button
                size="small"
                type="text"
                icon={<EllipsisOutlined />}
                title="更多"
                aria-label="更多"
              />
            </Dropdown>
          </div>
        </div>
      </div>
    </article>
  );
});

/* ────────── Kanban view ────────── */

const KANBAN_LANE_INITIAL_LIMIT = 40;
const KANBAN_LANE_PAGE_SIZE = 40;
const KANBAN_ESTIMATED_CARD_HEIGHT = 158;
const KANBAN_CARD_GAP = 8;
const KANBAN_VIRTUAL_OVERSCAN = 5;

function findFirstIndexAtOrAbove(offsets: number[], targetY: number, count: number): number {
  let lo = 0;
  let hi = count - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offsets[mid + 1] <= targetY) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

const KanbanLaneBody = memo(function KanbanLaneBody({
  lane,
  laneLimit,
  isDragOver,
  analyses,
  draggingId,
  selectMode,
  selectedIdSet,
  focusedJobId,
  searchHitsByJobId,
  silentThreshold,
  onLoadMore,
  onToggleSelect,
  onDragStart,
  onDragEnd,
  onOpenCard,
  onOpenChat,
  onOpenSource,
  onBlacklist,
  onDelete,
  onChangeStage,
}: {
  lane: KanbanLane & { jobs: JobListItem[] };
  laneLimit: number;
  isDragOver: boolean;
  analyses: Record<string, InterviewJobAnalysis>;
  draggingId: string | null;
  selectMode: boolean;
  selectedIdSet: ReadonlySet<string>;
  focusedJobId: string | null;
  searchHitsByJobId: Record<string, WorkspaceSearchHit>;
  silentThreshold: SilentThreshold;
  onLoadMore: (laneKey: string) => void;
  onToggleSelect: (jobId: string) => void;
  onDragStart: (jobId: string) => void;
  onDragEnd: () => void;
  onOpenCard: (job: JobListItem) => void;
  onOpenChat: (job: JobListItem) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
}) {
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const rafRef = useRef<number | null>(null);
  const measuredHeightsRef = useRef<Map<string, number>>(new Map());
  const [viewportHeight, setViewportHeight] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [measureTick, setMeasureTick] = useState(0);

  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const updateHeight = () => {
      const next = el.clientHeight;
      setViewportHeight((prev) => (prev === next ? prev : next));
    };
    updateHeight();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(updateHeight);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(rafRef.current);
      }
    };
  }, []);

  const handleScroll = useCallback(() => {
    const el = bodyRef.current;
    if (!el) return;
    const nextTop = el.scrollTop;
    if (typeof requestAnimationFrame === "function") {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      rafRef.current = requestAnimationFrame(() => {
        rafRef.current = null;
        setScrollTop((prev) => (prev === nextTop ? prev : nextTop));
      });
    } else {
      setScrollTop((prev) => (prev === nextTop ? prev : nextTop));
    }
  }, []);

  // Only enable virtual windowing when the lane container has a real measured height
  // (jsdom tests report clientHeight === 0 and gracefully fall back to the 40-card window).
  const shouldVirtualize =
    viewportHeight > 0 && lane.jobs.length > KANBAN_LANE_INITIAL_LIMIT;

  const { offsets, totalHeight } = useMemo(() => {
    if (!shouldVirtualize) {
      return { offsets: [] as number[], totalHeight: 0 };
    }
    const count = lane.jobs.length;
    const nextOffsets = new Array<number>(count + 1);
    nextOffsets[0] = 0;
    const heights = measuredHeightsRef.current;
    for (let i = 0; i < count; i += 1) {
      const h = heights.get(lane.jobs[i].id) ?? KANBAN_ESTIMATED_CARD_HEIGHT;
      nextOffsets[i + 1] = nextOffsets[i] + h + KANBAN_CARD_GAP;
    }
    return {
      offsets: nextOffsets,
      totalHeight: Math.max(0, nextOffsets[count] - KANBAN_CARD_GAP),
    };
  }, [lane.jobs, measureTick, shouldVirtualize]);

  const focusedIdx = useMemo(
    () => (focusedJobId ? lane.jobs.findIndex((item) => item.id === focusedJobId) : -1),
    [focusedJobId, lane.jobs],
  );

  // Keep keyboard-focused card scrolled into view when virtualized
  useEffect(() => {
    if (!shouldVirtualize || focusedIdx < 0) return;
    const el = bodyRef.current;
    if (!el || offsets.length <= focusedIdx + 1) return;
    const itemTop = offsets[focusedIdx];
    const itemBottom = offsets[focusedIdx + 1] - KANBAN_CARD_GAP;
    if (itemTop < el.scrollTop) {
      el.scrollTop = itemTop;
      setScrollTop(itemTop);
    } else if (itemBottom > el.scrollTop + viewportHeight) {
      const targetTop = Math.max(0, itemBottom - viewportHeight);
      el.scrollTop = targetTop;
      setScrollTop(targetTop);
    }
  }, [focusedIdx, offsets, shouldVirtualize, viewportHeight]);

  const measureCardRef = useCallback(
    (jobId: string) => (node: HTMLDivElement | null) => {
      if (!node || !shouldVirtualize) return;
      const h = node.offsetHeight;
      if (h > 0 && measuredHeightsRef.current.get(jobId) !== h) {
        measuredHeightsRef.current.set(jobId, h);
        setMeasureTick((t) => t + 1);
      }
    },
    [shouldVirtualize],
  );

  const renderCard = (job: JobListItem) => {
    const hit = searchHitsByJobId[job.id];
    const showDeepHit = Boolean(
      hit &&
        hit.snippet?.trim() &&
        hit.match_field !== "title" &&
        hit.match_field !== "company",
    );
    return (
      <JobKanbanCard
        key={job.id}
        job={job}
        analysis={analyses[job.id]}
        dragging={draggingId === job.id}
        selectMode={selectMode}
        selected={selectedIdSet.has(job.id)}
        focused={focusedJobId === job.id}
        searchMatchField={
          showDeepHit ? formatWorkspaceSearchField(hit!.match_field) : undefined
        }
        searchMatchSnippet={showDeepHit ? hit!.snippet.trim() : undefined}
        silentThreshold={silentThreshold}
        onToggleSelect={onToggleSelect}
        onDragStart={onDragStart}
        onDragEnd={onDragEnd}
        onOpenCard={onOpenCard}
        onOpenChat={onOpenChat}
        onOpenSource={onOpenSource}
        onBlacklist={onBlacklist}
        onDelete={onDelete}
        onChangeStage={onChangeStage}
      />
    );
  };

  if (lane.jobs.length === 0) {
    return (
      <div ref={bodyRef} className="kanban-lane-body">
        <div className="kanban-empty">
          <InboxOutlined />
          <span>{isDragOver ? "松开移入此阶段" : lane.hint}</span>
        </div>
      </div>
    );
  }

  if (shouldVirtualize) {
    const count = lane.jobs.length;
    const rawStart = findFirstIndexAtOrAbove(offsets, scrollTop, count);
    const rawEnd = findFirstIndexAtOrAbove(offsets, scrollTop + viewportHeight, count) + 1;
    let startIdx = Math.max(0, rawStart - KANBAN_VIRTUAL_OVERSCAN);
    let endIdx = Math.min(count, rawEnd + KANBAN_VIRTUAL_OVERSCAN);
    if (focusedIdx >= 0) {
      if (focusedIdx < startIdx) startIdx = focusedIdx;
      if (focusedIdx >= endIdx) endIdx = Math.min(count, focusedIdx + 1);
    }
    const topPad = offsets[startIdx] ?? 0;
    const renderedEndY = endIdx > 0 ? (offsets[endIdx] ?? totalHeight) - KANBAN_CARD_GAP : 0;
    const bottomPad = endIdx < count ? Math.max(0, totalHeight - renderedEndY) : 0;
    const slice = lane.jobs.slice(startIdx, endIdx);

    return (
      <div ref={bodyRef} className="kanban-lane-body" onScroll={handleScroll}>
        <div
          className="kanban-virtual-list"
          data-virtualized="true"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: KANBAN_CARD_GAP,
            paddingTop: topPad,
            paddingBottom: bottomPad,
            boxSizing: "border-box",
          }}
        >
          {slice.map((job) => (
            <div key={job.id} ref={measureCardRef(job.id)}>
              {renderCard(job)}
            </div>
          ))}
        </div>
      </div>
    );
  }

  const visibleLaneJobs = lane.jobs.slice(0, laneLimit);
  const remainingCount = lane.jobs.length - visibleLaneJobs.length;

  return (
    <div ref={bodyRef} className="kanban-lane-body">
      {visibleLaneJobs.map(renderCard)}
      {remainingCount > 0 && (
        <Button
          size="small"
          block
          className="kanban-load-more-btn"
          onClick={() => onLoadMore(lane.key)}
        >
          {`显示更多 · 剩余 ${remainingCount}`}
        </Button>
      )}
    </div>
  );
});

const KanbanView = memo(function KanbanView({
  jobs,
  visibleLanes,
  analyses,
  sortMode,
  selectMode,
  selectedIdSet,
  focusedJobId,
  searchHitsByJobId,
  hideEmptyLanes,
  closedCollapsed,
  onClosedCollapsedChange,
  silentThreshold,
  offerJobsCount,
  onOpenOfferComparison,
  onToggleSelect,
  onResetFilters,
  onOpenCard,
  onOpenChat,
  onOpenSource,
  onBlacklist,
  onDelete,
  onChangeStage,
}: {
  jobs: JobListItem[];
  visibleLanes: Array<KanbanLane & { jobs: JobListItem[] }>;
  analyses: Record<string, InterviewJobAnalysis>;
  sortMode: KanbanSortMode;
  selectMode: boolean;
  selectedIdSet: ReadonlySet<string>;
  focusedJobId: string | null;
  searchHitsByJobId: Record<string, WorkspaceSearchHit>;
  hideEmptyLanes: boolean;
  closedCollapsed: boolean;
  onClosedCollapsedChange: (collapsed: boolean) => void;
  silentThreshold: SilentThreshold;
  offerJobsCount: number;
  onOpenOfferComparison: () => void;
  onToggleSelect: (jobId: string) => void;
  onResetFilters: () => void;
  onOpenCard: (job: JobListItem) => void;
  onOpenChat: (job: JobListItem) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
}) {
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dragOverLane, setDragOverLane] = useState<string | null>(null);
  const [laneLimits, setLaneLimits] = useState<Record<string, number>>({});

  useEffect(() => {
    setLaneLimits({});
  }, [hideEmptyLanes, sortMode]);

  useEffect(() => {
    if (!focusedJobId) return;
    for (const lane of visibleLanes) {
      const idx = lane.jobs.findIndex((item) => item.id === focusedJobId);
      if (idx >= 0) {
        const currentLimit = laneLimits[lane.key] ?? KANBAN_LANE_INITIAL_LIMIT;
        if (idx >= currentLimit) {
          setLaneLimits((prev) => ({
            ...prev,
            [lane.key]: Math.ceil((idx + 1) / KANBAN_LANE_PAGE_SIZE) * KANBAN_LANE_PAGE_SIZE,
          }));
        }
        break;
      }
    }
  }, [focusedJobId, laneLimits, visibleLanes]);

  const handleDragEnd = useCallback(() => {
    setDraggingId(null);
    setDragOverLane(null);
  }, []);

  const handleDropOnLane = useCallback(
    (lane: KanbanLane, event: React.DragEvent) => {
      event.preventDefault();
      const jobId = event.dataTransfer.getData("text/plain") || draggingId;
      setDraggingId(null);
      setDragOverLane(null);
      if (!jobId) return;
      const job = jobs.find((item) => item.id === jobId);
      if (!job) return;
      const currentStage = resolveEffectiveStage(job);
      if (lane.stages.includes(currentStage)) return;
      onChangeStage(job, lane.primaryStage);
    },
    [draggingId, jobs, onChangeStage],
  );

  const handleLoadMoreLane = useCallback((laneKey: string) => {
    setLaneLimits((prev) => ({
      ...prev,
      [laneKey]: (prev[laneKey] ?? KANBAN_LANE_INITIAL_LIMIT) + KANBAN_LANE_PAGE_SIZE,
    }));
  }, []);

  if (hideEmptyLanes && visibleLanes.length === 0) {
    return (
      <div className="kanban-empty-board">
        <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="当前筛选条件下暂无岗位">
          <Button size="small" onClick={onResetFilters}>
            查看全部
          </Button>
        </Empty>
      </div>
    );
  }

  return (
    <div className="kanban-board">
      {visibleLanes.map((lane) => {
        const isCollapsed = Boolean(lane.collapsible && closedCollapsed && !hideEmptyLanes);
        const isDragOver = dragOverLane === lane.key;

        if (isCollapsed) {
          return (
            <div
              key={lane.key}
              className={`kanban-lane is-collapsed${isDragOver ? " is-drag-over" : ""}`}
              onDragOver={(event) => {
                event.preventDefault();
                setDragOverLane(lane.key);
              }}
              onDragLeave={() =>
                setDragOverLane((prev) => (prev === lane.key ? null : prev))
              }
              onDrop={(event) => handleDropOnLane(lane, event)}
            >
              <button
                type="button"
                className="kanban-collapsed-btn"
                title={`展开「${lane.label}」· ${lane.jobs.length}`}
                aria-label={`展开「${lane.label}」· ${lane.jobs.length}`}
                onClick={() => onClosedCollapsedChange(false)}
              >
                <LeftOutlined style={{ fontSize: 11, color: "var(--jd-muted)" }} />
                <span className="kanban-lane-dot" style={{ background: lane.color }} />
                <span className="kanban-lane-count" style={{ marginLeft: 0 }}>
                  {lane.jobs.length}
                </span>
                <span className="kanban-collapsed-title">{lane.label}</span>
              </button>
            </div>
          );
        }

        const laneLimit = laneLimits[lane.key] ?? KANBAN_LANE_INITIAL_LIMIT;

        return (
          <div
            className={`kanban-lane${isDragOver ? " is-drag-over" : ""}`}
            key={lane.key}
            onDragOver={(event) => {
              event.preventDefault();
              event.dataTransfer.dropEffect = "move";
              if (dragOverLane !== lane.key) setDragOverLane(lane.key);
            }}
            onDragLeave={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
                setDragOverLane((prev) => (prev === lane.key ? null : prev));
              }
            }}
            onDrop={(event) => handleDropOnLane(lane, event)}
          >
            <div className="kanban-lane-head" title={lane.hint}>
              <span className="kanban-lane-dot" style={{ background: lane.color }} />
              <span className="kanban-lane-title">{lane.label}</span>
              <span className="kanban-lane-count">{lane.jobs.length}</span>
              {lane.key === "offer" && offerJobsCount > 0 && (
                <Button
                  size="small"
                  type="link"
                  className="kanban-offer-compare-btn"
                  onClick={onOpenOfferComparison}
                >
                  {`对比 · ${offerJobsCount}`}
                </Button>
              )}
              {lane.collapsible && !hideEmptyLanes && (
                <Button
                  type="text"
                  size="small"
                  icon={<RightOutlined style={{ fontSize: 11 }} />}
                  title="折叠此列"
                  aria-label="折叠此列"
                  onClick={() => onClosedCollapsedChange(true)}
                  style={{ width: 22, height: 22, padding: 0 }}
                />
              )}
            </div>
            <KanbanLaneBody
              lane={lane}
              laneLimit={laneLimit}
              isDragOver={isDragOver}
              analyses={analyses}
              draggingId={draggingId}
              selectMode={selectMode}
              selectedIdSet={selectedIdSet}
              focusedJobId={focusedJobId}
              searchHitsByJobId={searchHitsByJobId}
              silentThreshold={silentThreshold}
              onLoadMore={handleLoadMoreLane}
              onToggleSelect={onToggleSelect}
              onDragStart={setDraggingId}
              onDragEnd={handleDragEnd}
              onOpenCard={onOpenCard}
              onOpenChat={onOpenChat}
              onOpenSource={onOpenSource}
              onBlacklist={onBlacklist}
              onDelete={onDelete}
              onChangeStage={onChangeStage}
            />
          </div>
        );
      })}
    </div>
  );
});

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
    rec: import("../../types/job-detail").OverviewRecommendation,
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
  const [tableSorter, setTableSorter] = useState<{
    columnKey: string | null;
    order: "ascend" | "descend" | null;
  }>({ columnKey: "created_at", order: "descend" });
  const [tableBodyMaxHeight, setTableBodyMaxHeight] = useState<number | null>(null);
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
  const tableContainerRef = useRef<HTMLDivElement | null>(null);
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
  const quickCounts = useMemo(() => {
    let unread = 0;
    let silent = 0;
    let interview = 0;
    let highMatch = 0;

    for (const job of jobs) {
      if ((job.unread_count ?? 0) > 0) unread += 1;
      if (isSilentFollowUpCandidate(job, silentHours)) silent += 1;
      if (INTERVIEW_STAGES.has(resolveEffectiveStage(job))) interview += 1;
      const analysis = analyses[job.id];
      if (analysis && hasCompletedAnalysisScore(analysis) && analysis.match_score >= highMatchScore) {
        highMatch += 1;
      }
    }

    return {
      all: jobs.length,
      unread,
      silent,
      interview,
      high_match: highMatch,
    };
  }, [analyses, highMatchScore, jobs, silentHours]);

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
      jobs.filter((job) => {
        const effectiveStage = resolveEffectiveStage(job);
        const analysis = analyses[job.id];

        if (quickFilter === "unread" && (job.unread_count ?? 0) <= 0) {
          return false;
        }
        if (quickFilter === "silent" && !isSilentFollowUpCandidate(job, silentHours)) {
          return false;
        }
        if (quickFilter === "interview" && !INTERVIEW_STAGES.has(effectiveStage)) {
          return false;
        }
        if (
          quickFilter === "high_match" &&
          !(analysis && hasCompletedAnalysisScore(analysis) && analysis.match_score >= highMatchScore)
        ) {
          return false;
        }

        const matchesAnalysis =
          analysisFilter === "analyzed"
            ? hasAnalysisReport(analysis)
            : analysisFilter === "not_analyzed"
              ? !hasAnalysisReport(analysis)
              : analysisFilter === "high_match"
                ? Boolean(
                    analysis &&
                      hasCompletedAnalysisScore(analysis) &&
                      analysis.match_score >= highMatchScore,
                  )
                : true;

        return (
          (!normalizedKeyword ||
            job.title.toLowerCase().includes(normalizedKeyword) ||
            job.company_name.toLowerCase().includes(normalizedKeyword) ||
            (job.notes ?? "").toLowerCase().includes(normalizedKeyword) ||
            (job.latest_message ?? "").toLowerCase().includes(normalizedKeyword) ||
            (job.tags ?? []).some((tag) => tag.toLowerCase().includes(normalizedKeyword)) ||
            Boolean(activeWorkspaceHitsByJobId[job.id])) &&
          (platformFilter === "all" || getJobPlatform(job) === platformFilter) &&
          (stageFilter === "all" || effectiveStage === stageFilter) &&
          (communicationStatusFilter === "all" ||
            job.communication_status === communicationStatusFilter) &&
          (selectedTag === "all" || (job.tags ?? []).includes(selectedTag)) &&
          matchesAnalysis
        );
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

  const tableOrderedJobs = useMemo(() => {
    if (viewMode !== "table") return filteredJobs;
    if (!tableSorter.order || !tableSorter.columnKey) {
      return filteredJobs;
    }
    const dir = tableSorter.order === "ascend" ? 1 : -1;
    if (tableSorter.columnKey === "match_score") {
      const decorated = filteredJobs.map((job) => ({
        job,
        score: getEffectiveMatchScore(job, analyses),
      }));
      decorated.sort((a, b) => (a.score - b.score) * dir);
      return decorated.map((entry) => entry.job);
    }
    const list = [...filteredJobs];
    if (tableSorter.columnKey === "latest_message") {
      list.sort(
        (a, b) => ((a.latest_message_at ?? 0) - (b.latest_message_at ?? 0)) * dir,
      );
    } else if (tableSorter.columnKey === "created_at") {
      list.sort((a, b) => a.created_at.localeCompare(b.created_at) * dir);
    }
    return list;
  }, [analyses, filteredJobs, tableSorter, viewMode]);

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

  useEffect(() => {
    if (viewMode !== "table") {
      setTableBodyMaxHeight(null);
      return;
    }
    const container = tableContainerRef.current;
    if (!container) return;

    const measure = () => {
      const containerHeight = container.clientHeight;
      if (containerHeight <= 0) {
        setTableBodyMaxHeight(null);
        return;
      }
      const theadEl = container.querySelector<HTMLElement>(".ant-table-thead");
      const paginationEl = container.querySelector<HTMLElement>(".ant-table-pagination");
      const theadHeight = theadEl?.offsetHeight || 47;
      let paginationOuter = 56;
      if (paginationEl) {
        const style = window.getComputedStyle(paginationEl);
        const marginTop = Number.parseFloat(style.marginTop) || 0;
        const marginBottom = Number.parseFloat(style.marginBottom) || 0;
        paginationOuter = paginationEl.offsetHeight + marginTop + marginBottom;
      }
      const nextHeight = Math.max(
        160,
        Math.floor(containerHeight - theadHeight - paginationOuter - 4),
      );
      setTableBodyMaxHeight((prev) => (prev === nextHeight ? prev : nextHeight));
    };

    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(container);
    return () => observer.disconnect();
  }, [hasBatchBar, hasInterviewBanner, viewMode]);

  const fallbackTableOffset =
    290 + (hasBatchBar ? 56 : 0) + (hasInterviewBanner ? 52 : 0);
  const tableScrollY: number | string =
    tableBodyMaxHeight !== null
      ? tableBodyMaxHeight
      : `calc(100vh - ${fallbackTableOffset}px)`;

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

  /* ── table columns ── */
  const columns = useMemo<ColumnsType<JobListItem>>(() => {
    if (viewMode === "kanban") return EMPTY_TABLE_COLUMNS;
    return [
      {
        title: "岗位名称",
        dataIndex: "title",
        key: "title",
        ellipsis: true,
        width: 240,
        render: (title: string, record: JobListItem) => {
          const hit = activeWorkspaceHitsByJobId[record.id];
          const showDeepHit = Boolean(
            hit &&
              hit.snippet?.trim() &&
              hit.match_field !== "title" &&
              hit.match_field !== "company",
          );
          return (
            <div className="job-table-title-cell">
              <Space size={6} wrap>
                <span>{title}</span>
                {(record.unread_count ?? 0) > 0 && (
                  <span className="job-card-unread">未读 {record.unread_count}</span>
                )}
                <CrossPlatformSiblingPill siblings={record.cross_platform_siblings} />
                {record.notes && (
                  <FileTextOutlined style={{ color: "var(--of-accent)" }} title={record.notes} />
                )}
              </Space>
              {showDeepHit && (
                <div className="job-card-search-hit" title={hit!.snippet.trim()}>
                  <span className="job-card-search-hit-field">
                    {formatWorkspaceSearchField(hit!.match_field)}
                  </span>
                  <span className="job-card-search-hit-text">{hit!.snippet.trim()}</span>
                </div>
              )}
            </div>
          );
        },
      },
      {
        title: "公司",
        dataIndex: "company_name",
        key: "company_name",
        ellipsis: true,
        width: 190,
        render: (companyName: string, record: JobListItem) => (
          <div className="job-table-company-cell">
            <span className="job-table-company-name" title={companyName}>
              {companyName}
            </span>
            {(record.recruiter_active_time?.trim() ||
              (record.company_reply_stats &&
                record.company_reply_stats.total_jobs >= 2 &&
                record.company_reply_stats.replied_jobs === 0)) && (
              <div className="job-table-company-meta">
                {record.recruiter_active_time?.trim() && (
                  <span className="job-card-chip">{record.recruiter_active_time.trim()}</span>
                )}
                <CompanyLowReplyBadge stats={record.company_reply_stats} />
              </div>
            )}
          </div>
        ),
      },
      {
        title: "推进阶段",
        key: "pipeline_stage",
        width: 126,
        render: (_: unknown, record: JobListItem) => (
          <Select<JobPipelineStage>
            size="small"
            value={resolveEffectiveStage(record)}
            options={STAGE_OPTIONS}
            style={{ width: 112 }}
            onChange={(next) => void handleChangeStage(record, next)}
          />
        ),
      },
      {
        title: "匹配度",
        key: "match_score",
        width: 96,
        sorter: true,
        sortOrder: tableSorter.columnKey === "match_score" ? tableSorter.order : null,
        render: (_: unknown, record: JobListItem) => (
          <MatchScoreTag
            analysis={analyses[record.id]}
            preMatchScore={record.pre_match_score}
            preMatchReason={record.pre_match_reason}
          />
        ),
      },
      {
        title: "沟通状态",
        dataIndex: "communication_status",
        key: "communication_status",
        width: 156,
        render: (status: CommunicationStatus, record: JobListItem) => {
          const silent = getSilentHours(record);
          const showSilent = silent !== null && silent >= silentHours;
          return (
            <Space size={4} wrap>
              {renderCommunicationStatus(status)}
              {showSilent && (
                <span className="job-card-silent">{formatSilentDuration(silent)}</span>
              )}
            </Space>
          );
        },
      },
      {
        title: "最新消息",
        key: "latest_message",
        width: 260,
        sorter: true,
        sortOrder: tableSorter.columnKey === "latest_message" ? tableSorter.order : null,
        render: (_: unknown, record: JobListItem) => renderLatestMessage(record),
      },
      {
        title: "平台",
        key: "platform",
        width: 84,
        render: (_: unknown, record: JobListItem) =>
          getJobPlatform(record) === "51job" ? (
            <Tag color="orange">51job</Tag>
          ) : getJobPlatform(record) === "liepin" ? (
            <Tag color="purple">猎聘</Tag>
          ) : (
            <Tag color="green">BOSS</Tag>
          ),
      },
      {
        title: "薪资",
        dataIndex: "salary",
        key: "salary",
        width: 130,
        render: (text: string) => text || "-",
      },
      {
        title: "地点",
        dataIndex: "location",
        key: "location",
        width: 96,
        render: (text: string | null) => text || "-",
      },
      {
        title: "创建时间",
        dataIndex: "created_at",
        key: "created_at",
        width: 164,
        sorter: true,
        sortOrder: tableSorter.columnKey === "created_at" ? tableSorter.order : null,
      },
      {
        title: "操作",
        key: "action",
        width: 196,
        fixed: "right",
        render: (_: unknown, record: JobListItem) => (
          <Space size={2}>
            <Button
              type="link"
              size="small"
              icon={<EyeOutlined />}
              onClick={() => openInspector(record, "detail")}
            >
              详情
            </Button>
            <Button
              type="link"
              size="small"
              icon={<MessageOutlined />}
              onClick={() => openInspector(record, "chat")}
            >
              沟通
            </Button>
            <Dropdown
              trigger={["click"]}
              menu={{
                items: [
                  {
                    key: "source",
                    icon: <LinkOutlined />,
                    label: "打开原网页",
                    disabled: !record.source_url,
                    onClick: () => void handleOpenSource(record),
                  },
                  ...(onBlacklistCompany && record.company_name.trim()
                    ? [
                        {
                          key: "blacklist",
                          icon: <StopOutlined />,
                          label: "拉黑公司",
                          onClick: () => handleBlacklist(record.company_name),
                        },
                      ]
                    : []),
                  { type: "divider" as const },
                  {
                    key: "delete",
                    danger: true,
                    icon: <DeleteOutlined />,
                    label: "删除",
                    onClick: () => confirmDeleteJob(record),
                  },
                ],
              }}
            >
              <Button type="text" size="small" icon={<EllipsisOutlined />} aria-label="更多" />
            </Dropdown>
          </Space>
        ),
      },
    ];
  }, [
    activeWorkspaceHitsByJobId,
    analyses,
    confirmDeleteJob,
    handleBlacklist,
    handleChangeStage,
    handleOpenSource,
    onBlacklistCompany,
    openInspector,
    silentHours,
    tableSorter,
    viewMode,
  ]);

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
  const inspectorStage = inspectorJob ? resolveEffectiveStage(inspectorJob) : "pending";
  const inspectorMoreMenu: MenuProps["items"] = inspectorJob
    ? [
        ...(onBlacklistCompany && inspectorJob.company_name.trim()
          ? [
              {
                key: "blacklist",
                icon: <StopOutlined />,
                label: "拉黑公司",
                onClick: () => handleBlacklist(inspectorJob.company_name),
              },
            ]
          : []),
        {
          key: "delete",
          danger: true,
          icon: <DeleteOutlined />,
          label: "删除",
          onClick: () => confirmDeleteJob(inspectorJob),
        },
      ]
    : [];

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
        <div ref={tableContainerRef} className="job-table-shell">
          <Table<JobListItem>
            className="job-data-table"
            rowKey="id"
            columns={columns}
            dataSource={tableOrderedJobs}
            loading={
              loading ||
              batchAnalyzing ||
              batchDeleting ||
              batchUpdatingStage ||
              batchUpdatingTags ||
              batchBlacklisting
            }
            rowSelection={{
              selectedRowKeys: selectedJobIds,
              onChange: setSelectedJobIds,
              preserveSelectedRowKeys: true,
            }}
            onChange={(pagination, _filters, sorter) => {
              const nextPageSize = pagination.pageSize ?? tablePageSize;
              const nextPage = pagination.current ?? 1;
              if (nextPageSize !== tablePageSize) {
                setTablePageSize(nextPageSize);
              }
              setTablePage(nextPage);
              if (!Array.isArray(sorter)) {
                setTableSorter(
                  sorter.order
                    ? { columnKey: String(sorter.columnKey ?? ""), order: sorter.order }
                    : { columnKey: null, order: null },
                );
              }
            }}
            onRow={(record) => {
              const isFocused = focusedJobId === record.id;
              return {
                className: isFocused ? "job-row--focused" : undefined,
                ...(isFocused ? { "data-keyboard-focused": "true" } : {}),
              } as React.HTMLAttributes<HTMLTableRowElement>;
            }}
            size="middle"
            scroll={{ x: 1536, y: tableScrollY }}
            pagination={{
              current: effectiveTablePage,
              pageSize: tablePageSize,
              showSizeChanger: true,
              showTotal: (t) => `共 ${t} 条`,
            }}
          />
        </div>
      )}

      {/* ── Unified 640px Right-Side Inspector Drawer ── */}
      {inspectorJob && (
        <Drawer
          open
          onClose={() => setInspectorJobId(null)}
          keyboard={false}
          size={640}
          destroyOnHidden
          className="job-inspector-drawer"
          title={
            <div className="inspector-header">
              <div className="inspector-header-main">
                <div className="inspector-header-title-row">
                  <PlatformBadgeIcon platform={getJobPlatform(inspectorJob)} size={16} />
                  <span className="inspector-header-title" title={inspectorJob.title}>
                    {inspectorJob.title}
                  </span>
                  {inspectorJob.salary && (
                    <span className="inspector-header-salary">{inspectorJob.salary}</span>
                  )}
                </div>
                <div className="inspector-header-sub">
                  <span>{inspectorJob.company_name || "未知公司"}</span>
                  {inspectorJob.location && (
                    <>
                      <span>·</span>
                      <span>{inspectorJob.location.trim()}</span>
                    </>
                  )}
                </div>
              </div>
              <div className="inspector-header-controls">
                {inspectorNavIndex >= 0 && navigableJobIds.length > 0 && (
                  <div className="inspector-nav-group">
                    <Space.Compact size="small">
                      <Button
                        size="small"
                        icon={<LeftOutlined />}
                        aria-label="上一岗"
                        title="上一岗 · 按 k"
                        disabled={inspectorNavIndex <= 0}
                        onClick={() => stepInspectorJob(-1)}
                      />
                      <Button
                        size="small"
                        icon={<RightOutlined />}
                        aria-label="下一岗"
                        title="下一岗 · 按 j"
                        disabled={inspectorNavIndex >= navigableJobIds.length - 1}
                        onClick={() => stepInspectorJob(1)}
                      />
                    </Space.Compact>
                    <span className="inspector-nav-counter">
                      {`${inspectorNavIndex + 1} / ${navigableJobIds.length}`}
                    </span>
                  </div>
                )}
                <Select<JobPipelineStage>
                  size="small"
                  value={inspectorStage}
                  options={STAGE_OPTIONS}
                  style={{ width: 112 }}
                  onChange={(next) => void handleChangeStage(inspectorJob, next)}
                />
                {inspectorJob.source_url && (
                  <Button
                    size="small"
                    icon={<LinkOutlined />}
                    onClick={() => void handleOpenSource(inspectorJob)}
                  >
                    打开原网页
                  </Button>
                )}
                <Dropdown trigger={["click"]} menu={{ items: inspectorMoreMenu }}>
                  <Button size="small" icon={<EllipsisOutlined />} aria-label="更多" />
                </Dropdown>
              </div>
            </div>
          }
          styles={{
            header: { padding: "14px 20px" },
            body: { padding: "0 20px 20px", display: "flex", flexDirection: "column" },
          }}
        >
          <Tabs
            className="inspector-tabs"
            activeKey={inspectorTab}
            onChange={(key) => setInspectorTab(key as InspectorTab)}
            items={[
              {
                key: "detail",
                label: "岗位详情",
                children: (
                  <ErrorBoundary variant="section" resetKey={`detail:${inspectorJob.id}`}>
                    <Suspense fallback={drawerBodyFallback}>
                      <LazyJobBrief
                        job={inspectorJob}
                        analysis={inspectorAnalysis}
                        allJobs={jobs}
                        hideHeader
                        onDeliveryResolved={(updated) => {
                          handleJobBriefUpdated(updated);
                          void loadJobs(false);
                        }}
                        onJobUpdated={handleJobBriefUpdated}
                        onBlacklistCompany={onBlacklistCompany}
                        onSelectJob={(targetId) => {
                          const target = jobs.find((item) => item.id === targetId);
                          if (target) {
                            setInspectorJobId(target.id);
                            setInspectorTab("detail");
                          } else {
                            messageApi.warning("未找到该关联岗位");
                          }
                        }}
                      />
                    </Suspense>
                  </ErrorBoundary>
                ),
              },
              {
                key: "chat",
                label:
                  (inspectorJob.unread_count ?? 0) > 0
                    ? `沟通记录 · ${inspectorJob.unread_count}`
                    : "沟通记录",
                children: (
                  <ErrorBoundary variant="section" resetKey={`chat:${inspectorJob.id}`}>
                    <Suspense fallback={drawerBodyFallback}>
                      <LazyChatThreadPanel
                        job={inspectorJob}
                        active={inspectorTab === "chat"}
                        inline
                        onJobUpdated={handleJobBriefUpdated}
                      />
                    </Suspense>
                  </ErrorBoundary>
                ),
              },
              {
                key: "analysis",
                label:
                  inspectorAnalysis && hasCompletedAnalysisScore(inspectorAnalysis)
                    ? `面试分析 · ${inspectorAnalysis.match_score}`
                    : "面试分析",
                children: (
                  <ErrorBoundary variant="section" resetKey={`analysis:${inspectorJob.id}`}>
                    <Suspense fallback={drawerBodyFallback}>
                      <LazyAnalysisReport
                        job={inspectorJob}
                        aiConfigured={aiConfigured}
                        llmConfigured={llmConfigured}
                        onConfigureAi={onConfigureAi}
                        requestedTab={analysisTabRequest}
                        onAnalyzed={(analysis) =>
                          setAnalyses((current) => ({
                            ...current,
                            [analysis.job_id]: analysis,
                          }))
                        }
                      />
                    </Suspense>
                  </ErrorBoundary>
                ),
              },
            ]}
          />
        </Drawer>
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
