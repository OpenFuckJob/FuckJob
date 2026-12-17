import { getSilentHours, isSilentFollowUpCandidate } from "../../lib/follow-up";
import { findNextInterviewForJob } from "../../lib/ics";
import { getJobPlatform, resolveEffectiveStage } from "../../lib/job-utils";
import {
  hasAnalysisReport,
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import type {
  CommunicationStatus,
  JobListItem,
  JobPipelineStage,
  JobPlatform,
  WorkspaceSearchHit,
} from "../../types/job-detail";

export type AnalysisFilter = "all" | "analyzed" | "not_analyzed" | "high_match";
export type QuickFilter = "all" | "unread" | "silent" | "interview" | "high_match";
export type SilentThreshold = 24 | 48 | 72;
export type InspectorTab = "detail" | "chat" | "analysis";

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

export interface KanbanLane {
  key: string;
  label: string;
  color: string;
  hint: string;
  stages: JobPipelineStage[];
  primaryStage: JobPipelineStage;
  collapsible?: boolean;
}

export type KanbanSortMode =
  | "default"
  | "match_score"
  | "latest_message"
  | "salary"
  | "silent_longest";

export interface TableSorterState {
  columnKey: string | null;
  order: "ascend" | "descend" | null;
}

export interface QuickFilterCounts {
  all: number;
  unread: number;
  silent: number;
  interview: number;
  high_match: number;
}

export interface JobListFilterCriteria {
  normalizedKeyword: string;
  activeWorkspaceHitsByJobId: Record<string, WorkspaceSearchHit>;
  quickFilter: QuickFilter;
  silentHours: SilentThreshold;
  platformFilter: JobPlatform | "all";
  stageFilter: JobPipelineStage | "all";
  communicationStatusFilter: CommunicationStatus | "all";
  analysisFilter: AnalysisFilter;
  selectedTag: string;
  highMatchScore: number;
}

const SAVED_VIEWS_STORAGE_KEY = "offerflow.job_saved_views.v1";

export const FOCUSED_FILTERS: ReadonlySet<QuickFilter> = new Set([
  "unread",
  "silent",
  "interview",
]);

export const INTERVIEW_STAGES: ReadonlySet<JobPipelineStage> = new Set([
  "interview_scheduled",
  "interviewing",
  "offer",
]);

export const COMMUNICATION_STATUS_META: Record<
  CommunicationStatus,
  { label: string; color: string }
> = {
  rejected: { label: "明确拒绝", color: "red" },
  interview_invited: { label: "收到约面", color: "purple" },
  replied: { label: "已回复", color: "green" },
  no_reply: { label: "未回复", color: "orange" },
};

export const STAGE_META: Record<JobPipelineStage, { label: string; color: string }> = {
  pending: { label: "已打招呼", color: "default" },
  applied: { label: "已发简历", color: "blue" },
  replied: { label: "HR 已回复", color: "green" },
  interview_scheduled: { label: "已约面", color: "cyan" },
  interviewing: { label: "面试中", color: "purple" },
  offer: { label: "已拿 Offer", color: "gold" },
  rejected: { label: "已婉拒", color: "orange" },
  archived: { label: "已归档", color: "default" },
};

export const STAGE_OPTIONS: Array<{ value: JobPipelineStage; label: string }> = (
  Object.entries(STAGE_META) as Array<[JobPipelineStage, { label: string; color: string }]>
).map(([value, meta]) => ({ value, label: meta.label }));

export const KANBAN_LANES: KanbanLane[] = [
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

export const KANBAN_SORT_OPTIONS: Array<{ value: KanbanSortMode; label: string }> = [
  { value: "default", label: "默认排序" },
  { value: "match_score", label: "匹配分优先" },
  { value: "latest_message", label: "最新沟通" },
  { value: "salary", label: "薪资优先" },
  { value: "silent_longest", label: "沉默最久" },
];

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

export function loadSavedJobViews(): SavedJobView[] {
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

export function persistSavedJobViews(views: SavedJobView[]): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(SAVED_VIEWS_STORAGE_KEY, JSON.stringify(views));
  } catch {
    // ignore storage quota/privacy mode failures
  }
}

/** 与分析报告里的评分配色保持一致 */
export const matchScoreColor = (score: number): string =>
  score >= 80 ? "green" : score >= 60 ? "gold" : "red";

const ZH_MONTH_DAY_TIME_FORMATTER = new Intl.DateTimeFormat("zh-CN", {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
});

export const formatMonthDayTime = (value: number | string): string => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : ZH_MONTH_DAY_TIME_FORMATTER.format(date);
};

export const formatLatestMessageTime = (time: number): string => formatMonthDayTime(time);

function getUpcomingInterviewMs(job: JobListItem, now: Date): number | null {
  const next = findNextInterviewForJob(job, now, { maxDaysMs: Infinity });
  return next ? next.date.getTime() : null;
}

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

export function getEffectiveMatchScore(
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

export function groupByLane(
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

export function computeQuickFilterCounts(
  jobs: JobListItem[],
  analyses: Record<string, InterviewJobAnalysis>,
  silentHours: SilentThreshold,
  highMatchScore: number,
): QuickFilterCounts {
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
}

export function filterJobList(
  jobs: JobListItem[],
  analyses: Record<string, InterviewJobAnalysis>,
  criteria: JobListFilterCriteria,
): JobListItem[] {
  const {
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
  } = criteria;

  return jobs.filter((job) => {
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
  });
}

export function sortTableJobs(
  filteredJobs: JobListItem[],
  analyses: Record<string, InterviewJobAnalysis>,
  tableSorter: TableSorterState,
): JobListItem[] {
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
}

export function isEditableElement(target: EventTarget | null): boolean {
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

export function hasBlockingModalDialog(): boolean {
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
