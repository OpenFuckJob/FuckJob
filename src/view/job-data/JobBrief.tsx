import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Button,
  DatePicker,
  Empty,
  Input,
  InputNumber,
  Popconfirm,
  Select,
  Skeleton,
  Space,
  Tag,
  Typography,
  message,
} from "antd";
import { invoke } from "@tauri-apps/api/core";
import { commandErrorMessage, type CommandResult } from "../../types/command";
import {
  CalendarOutlined,
  CheckOutlined,
  DeleteOutlined,
  DownloadOutlined,
  EnvironmentOutlined,
  FileTextOutlined,
  LinkOutlined,
  LoadingOutlined,
  PlusOutlined,
  SaveOutlined,
  StopOutlined,
  TagOutlined,
  UserOutlined,
} from "@ant-design/icons";
import { fetchJobDescription } from "../../lib/job-description";
import { exportTextFile } from "../../lib/export-file";
import { isSafeExternalUrl, openExternalUrl } from "../../lib/external-link";
import {
  collectAllUpcomingInterviews,
  combineInterviewAt,
  exportInterviewIcsFile,
  formatInterviewDateTime,
  parseInterviewDateTime,
} from "../../lib/ics";
import type {
  InterviewRound,
  JobCrmPatch,
  JobDetail,
  JobListItem,
  JobPipelineStage,
  OfferPackage,
  ParsedJobDescription,
} from "../../types/job-detail";
import {
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import { normalizeEpochMs } from "../../types/audit";
import { formatRelativeTime } from "../../types/manual-review";
import { detectJobRiskSignals } from "../../lib/blacklist-presets";
import { PRESET_JOB_TAGS } from "./job-helpers";

export { PRESET_JOB_TAGS };

/* ── Native Date adapter for AntD DatePicker (avoids direct dayjs dependency) ── */

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function addMonthsSafe(date: Date, diff: number): Date {
  const totalMonths = date.getFullYear() * 12 + date.getMonth() + diff;
  const year = Math.floor(totalMonths / 12);
  const month = ((totalMonths % 12) + 12) % 12;
  const maxDay = new Date(year, month + 1, 0).getDate();
  return new Date(
    year,
    month,
    Math.min(date.getDate(), maxDay),
    date.getHours(),
    date.getMinutes(),
    date.getSeconds(),
    date.getMilliseconds(),
  );
}

function formatNativeDate(date: Date, fmt: string): string {
  if (!(date instanceof Date) || Number.isNaN(date.getTime())) return "";
  return fmt.replace(/YYYY|MM|M|DD|D|HH|H|mm|m|ss|s/g, (token) => {
    switch (token) {
      case "YYYY":
        return String(date.getFullYear());
      case "MM":
        return pad2(date.getMonth() + 1);
      case "M":
        return String(date.getMonth() + 1);
      case "DD":
        return pad2(date.getDate());
      case "D":
        return String(date.getDate());
      case "HH":
        return pad2(date.getHours());
      case "H":
        return String(date.getHours());
      case "mm":
        return pad2(date.getMinutes());
      case "m":
        return String(date.getMinutes());
      case "ss":
        return pad2(date.getSeconds());
      case "s":
        return String(date.getSeconds());
      default:
        return token;
    }
  });
}

function parseNativeDate(text: string): Date | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  const parsed = parseInterviewDateTime(trimmed);
  if (parsed && !parsed.note) return parsed.date;
  const dateOnly = /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})$/.exec(trimmed);
  if (dateOnly) {
    const y = Number(dateOnly[1]);
    const m = Number(dateOnly[2]);
    const d = Number(dateOnly[3]);
    const result = new Date(y, m - 1, d, 0, 0, 0, 0);
    if (
      !Number.isNaN(result.getTime()) &&
      result.getFullYear() === y &&
      result.getMonth() === m - 1 &&
      result.getDate() === d
    ) {
      return result;
    }
  }
  return null;
}

const nativeDateGenerateConfig = {
  getNow: () => new Date(),
  getFixedDate: (fixed: string) => {
    const match = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(fixed.trim());
    if (match) {
      return new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
    }
    return new Date(fixed);
  },
  getEndDate: (value: Date) =>
    new Date(value.getFullYear(), value.getMonth() + 1, 0, 23, 59, 59, 999),
  getWeekDay: (value: Date) => value.getDay(),
  getYear: (value: Date) => value.getFullYear(),
  getMonth: (value: Date) => value.getMonth(),
  getDate: (value: Date) => value.getDate(),
  getHour: (value: Date) => value.getHours(),
  getMinute: (value: Date) => value.getMinutes(),
  getSecond: (value: Date) => value.getSeconds(),
  getMillisecond: (value: Date) => value.getMilliseconds(),
  addYear: (value: Date, diff: number) => addMonthsSafe(value, diff * 12),
  addMonth: (value: Date, diff: number) => addMonthsSafe(value, diff),
  addDate: (value: Date, diff: number) => {
    const next = new Date(value.getTime());
    next.setDate(next.getDate() + diff);
    return next;
  },
  setYear: (value: Date, year: number) => {
    const maxDay = new Date(year, value.getMonth() + 1, 0).getDate();
    return new Date(
      year,
      value.getMonth(),
      Math.min(value.getDate(), maxDay),
      value.getHours(),
      value.getMinutes(),
      value.getSeconds(),
      value.getMilliseconds(),
    );
  },
  setMonth: (value: Date, month: number) => {
    const maxDay = new Date(value.getFullYear(), month + 1, 0).getDate();
    return new Date(
      value.getFullYear(),
      month,
      Math.min(value.getDate(), maxDay),
      value.getHours(),
      value.getMinutes(),
      value.getSeconds(),
      value.getMilliseconds(),
    );
  },
  setDate: (value: Date, num: number) => {
    const next = new Date(value.getTime());
    next.setDate(num);
    return next;
  },
  setHour: (value: Date, hour: number) => {
    const next = new Date(value.getTime());
    next.setHours(hour);
    return next;
  },
  setMinute: (value: Date, minute: number) => {
    const next = new Date(value.getTime());
    next.setMinutes(minute);
    return next;
  },
  setSecond: (value: Date, second: number) => {
    const next = new Date(value.getTime());
    next.setSeconds(second);
    return next;
  },
  setMillisecond: (value: Date, ms: number) => {
    const next = new Date(value.getTime());
    next.setMilliseconds(ms);
    return next;
  },
  isAfter: (date1: Date, date2: Date) => date1.getTime() > date2.getTime(),
  isValidate: (date: Date) => date instanceof Date && !Number.isNaN(date.getTime()),
  locale: {
    getWeekFirstDay: (locale: string) => (locale.toLowerCase().startsWith("zh") ? 1 : 0),
    getWeekFirstDate: (locale: string, value: Date) => {
      const firstDay = locale.toLowerCase().startsWith("zh") ? 1 : 0;
      const diff = (value.getDay() - firstDay + 7) % 7;
      const next = new Date(value.getTime());
      next.setDate(next.getDate() - diff);
      return next;
    },
    getWeek: (_locale: string, value: Date) => {
      const start = new Date(value.getFullYear(), 0, 1);
      const dayOfYear = Math.floor((value.getTime() - start.getTime()) / 86_400_000) + 1;
      return Math.ceil((dayOfYear + start.getDay()) / 7);
    },
    getShortWeekDays: (locale: string) =>
      locale.toLowerCase().startsWith("zh")
        ? ["日", "一", "二", "三", "四", "五", "六"]
        : ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"],
    getShortMonths: (locale: string) =>
      locale.toLowerCase().startsWith("zh")
        ? ["1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月"]
        : ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    format: (_locale: string, date: Date, format: string) => formatNativeDate(date, format),
    parse: (_locale: string, text: string, _formats: string[]) => parseNativeDate(text),
  },
};

const NativeDatePicker = DatePicker.generatePicker<Date>(nativeDateGenerateConfig);

const AUTO_SAVE_DEBOUNCE_MS = 600;

const PIPELINE_STAGE_OPTIONS: Array<{ value: JobPipelineStage; label: string }> = [
  { value: "pending", label: "已打招呼" },
  { value: "applied", label: "已发简历" },
  { value: "replied", label: "HR 已回复" },
  { value: "interview_scheduled", label: "已约面" },
  { value: "interviewing", label: "面试中" },
  { value: "offer", label: "已拿 Offer" },
  { value: "rejected", label: "已婉拒" },
  { value: "archived", label: "已归档" },
];

const PIPELINE_STAGE_LABELS: Record<JobPipelineStage, string> = Object.fromEntries(
  PIPELINE_STAGE_OPTIONS.map((item) => [item.value, item.label]),
) as Record<JobPipelineStage, string>;

const formatSiblingPlatformMeta = (platform: string): { label: string; color: string } => {
  if (platform === "51job" || platform === "job51") {
    return { label: "51job", color: "orange" };
  }
  if (platform === "liepin") {
    return { label: "猎聘", color: "purple" };
  }
  return { label: "BOSS", color: "green" };
};

/** 小节的语义配色：职责说「做什么」，要求说「要什么」，加分项是锦上添花 */
const sectionTone = (title: string): "duty" | "require" | "bonus" | "plain" => {
  if (/职责|描述|详情|内容/.test(title)) return "duty";
  if (/要求|资格|能力/.test(title)) return "require";
  if (/加分|福利|待遇|我们提供/.test(title)) return "bonus";
  return "plain";
};

const matchTone = (score: number): string =>
  score >= 80 ? "green" : score >= 60 ? "gold" : "red";

/** 岗位表格里的时间是 `2026-08-06 16:08:27`，详情里只到分钟就够 */
const shortTime = (value?: string | null): string =>
  value ? value.slice(0, 16) : "-";

function splitInterviewDraft(raw?: string | null): { date: Date | null; note: string } {
  const trimmed = (raw ?? "").trim();
  if (!trimmed) return { date: null, note: "" };
  const parsed = parseInterviewDateTime(trimmed);
  if (parsed) {
    return { date: parsed.date, note: parsed.note };
  }
  return { date: null, note: trimmed };
}

function MetaItem({ label, value }: { label: string; value: React.ReactNode }) {
  return (
    <div className="brief-meta-item">
      <span className="brief-meta-label">{label}</span>
      <span className="brief-meta-value">{value}</span>
    </div>
  );
}

const ROUND_NAME_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "一面", label: "一面" },
  { value: "二面", label: "二面" },
  { value: "HR 面", label: "HR 面" },
  { value: "终面", label: "终面" },
];

const ROUND_OUTCOME_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "scheduled", label: "待进行" },
  { value: "passed", label: "通过" },
  { value: "rejected", label: "未通过" },
  { value: "pending", label: "待定" },
];

const NOTE_TEMPLATES: ReadonlyArray<{ key: string; label: string; body: string }> = [
  {
    key: "round1_review",
    label: "一面复盘",
    body: "### 一面复盘\n- 考察重点：\n- 回答亮点：\n- 待补强问题：\n- 后续跟进：",
  },
  {
    key: "salary_compare",
    label: "薪资对比",
    body: "### 薪资对比\n- 基本月薪：\n- 年终与期权：\n- 签字费与补贴：\n- 通勤与节奏：",
  },
  {
    key: "questions",
    label: "反问清单",
    body: "### 反问清单\n- 团队当前核心业务目标与技术挑战？\n- 该岗位入职前三个月的期望产出？\n- 团队架构与日常协作节奏？",
  },
];

function sanitizeFilenamePart(value: string, fallback: string): string {
  const cleaned = value
    .trim()
    .replace(/[/\\:*?"<>|\s]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  return cleaned.slice(0, 32) || fallback;
}

export function buildInterviewCheatSheetFilename(
  job: Pick<JobDetail, "company_name" | "title">,
): string {
  const company = sanitizeFilenamePart(job.company_name || "", "company");
  const title = sanitizeFilenamePart(job.title || "", "job");
  return `offerflow-interview-${company}-${title}.md`;
}

function createRoundId(): string {
  return `round-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
}

function nextDefaultRoundName(existingCount: number): string {
  const sequence = ["一面", "二面", "HR 面", "终面"];
  return sequence[Math.min(existingCount, sequence.length - 1)];
}

function normalizeRounds(rounds?: InterviewRound[] | null): InterviewRound[] {
  if (!rounds || rounds.length === 0) return [];
  return rounds.map((round) => ({
    id: round.id,
    round_name: round.round_name.trim() || "一面",
    scheduled_at: round.scheduled_at?.trim() || null,
    interviewer: round.interviewer?.trim() || null,
    meeting_link: round.meeting_link?.trim() || null,
    outcome: round.outcome?.trim() || "scheduled",
    notes: round.notes?.trim() || null,
  }));
}

function normalizeOfferPackage(pkg?: OfferPackage | null): OfferPackage | null {
  if (!pkg) return null;
  const base_monthly_k =
    typeof pkg.base_monthly_k === "number" &&
    Number.isFinite(pkg.base_monthly_k) &&
    pkg.base_monthly_k > 0
      ? pkg.base_monthly_k
      : null;
  const months =
    typeof pkg.months === "number" && Number.isFinite(pkg.months) && pkg.months > 0
      ? pkg.months
      : null;
  const bonus_note = pkg.bonus_note?.trim() || null;
  const equity_note = pkg.equity_note?.trim() || null;
  const sign_on_note = pkg.sign_on_note?.trim() || null;
  const commute_note = pkg.commute_note?.trim() || null;
  const deadline = pkg.deadline?.trim() || null;
  if (
    base_monthly_k === null &&
    months === null &&
    bonus_note === null &&
    equity_note === null &&
    sign_on_note === null &&
    commute_note === null &&
    deadline === null
  ) {
    return null;
  }
  return {
    base_monthly_k,
    months,
    bonus_note,
    equity_note,
    sign_on_note,
    commute_note,
    deadline,
  };
}

const PRESET_JOB_TAG_OPTIONS: Array<{ value: string; label: string }> = PRESET_JOB_TAGS.map(
  (tag) => ({ value: tag, label: tag }),
);

function normalizeTags(tags?: string[] | null): string[] {
  if (!tags || tags.length === 0) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of tags) {
    const trimmed = raw.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

function serializeTags(tags?: string[] | null): string {
  return JSON.stringify(normalizeTags(tags));
}

function serializeRounds(rounds?: InterviewRound[] | null): string {
  return JSON.stringify(normalizeRounds(rounds));
}

function serializeOfferPackage(pkg?: OfferPackage | null): string {
  return JSON.stringify(normalizeOfferPackage(pkg));
}

interface SavedCrmSnapshot {
  jobId: string;
  pipeline_stage: JobPipelineStage | null;
  interview_at: string;
  notes: string;
  rounds_json: string;
  offer_json: string;
  tags_json: string;
}

function snapshotFromJob(job: JobDetail): SavedCrmSnapshot {
  return {
    jobId: job.id,
    pipeline_stage: job.pipeline_stage ?? null,
    interview_at: (job.interview_at ?? "").trim(),
    notes: (job.notes ?? "").trim(),
    rounds_json: serializeRounds(job.interview_rounds),
    offer_json: serializeOfferPackage(job.offer_package),
    tags_json: serializeTags(job.tags),
  };
}

function buildCrmPatch(
  baseline: SavedCrmSnapshot,
  nextSnapshot: SavedCrmSnapshot,
  nextRounds: InterviewRound[],
  nextOffer: OfferPackage | null,
  nextTags: string[],
): { patch: JobCrmPatch; hasPatch: boolean } {
  const patch: JobCrmPatch = {};
  let hasPatch = false;
  if (baseline.pipeline_stage !== nextSnapshot.pipeline_stage) {
    patch.pipeline_stage = nextSnapshot.pipeline_stage;
    hasPatch = true;
  }
  if (baseline.interview_at !== nextSnapshot.interview_at) {
    patch.interview_at = nextSnapshot.interview_at || null;
    hasPatch = true;
  }
  if (baseline.notes !== nextSnapshot.notes) {
    patch.notes = nextSnapshot.notes || null;
    hasPatch = true;
  }
  if (baseline.rounds_json !== nextSnapshot.rounds_json) {
    patch.interview_rounds = nextRounds;
    hasPatch = true;
  }
  if (baseline.offer_json !== nextSnapshot.offer_json) {
    patch.offer_package = nextOffer;
    hasPatch = true;
  }
  if (baseline.tags_json !== nextSnapshot.tags_json) {
    patch.tags = nextTags;
    hasPatch = true;
  }
  return { patch, hasPatch };
}

interface PendingCrmPersist {
  job: JobDetail;
  pipeline_stage: JobPipelineStage | null;
  interview_at: string;
  notes: string;
  interview_rounds: InterviewRound[];
  offer_package: OfferPackage | null;
  tags: string[];
}

/**
 * 岗位原始信息的可视化。
 *
 * 抓到的 JD 原文噪声很重，清洗与结构化统一在 Rust 侧的 `job_description`
 * 里完成——和喂给模型的是同一份文本，前端不再自己洗一遍。这里只负责把
 * 小节铺开，并保证不出现「明明抓到了数据，页面上什么都没有」。
 */
type JobBriefInput = JobDetail &
  Partial<
    Pick<
      JobListItem,
      | "canonical_company"
      | "cross_platform_siblings"
      | "company_reply_stats"
      | "extracted_interview_hint"
      | "effective_stage"
    >
  >;

const JobBrief = ({
  job,
  analysis,
  allJobs,
  hideHeader = false,
  onDeliveryResolved,
  onJobUpdated,
  onBlacklistCompany,
  onSelectJob,
}: {
  job: JobBriefInput;
  analysis?: InterviewJobAnalysis;
  allJobs?: JobListItem[];
  /** 嵌入右侧详情抽屉时隐藏重复的标题与阶段栏 */
  hideHeader?: boolean;
  onDeliveryResolved?: (updated: JobDetail) => void;
  onJobUpdated?: (updated: JobDetail) => void;
  onBlacklistCompany?: (
    companyName: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  onSelectJob?: (jobId: string) => void;
}) => {
  const initialSplit = useMemo(() => splitInterviewDraft(job.interview_at), [job.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const [showRaw, setShowRaw] = useState(false);
  const [parsed, setParsed] = useState<ParsedJobDescription | null>(null);
  const [stageDraft, setStageDraft] = useState<JobPipelineStage | undefined>(
    job.pipeline_stage ?? undefined,
  );
  const [interviewDateDraft, setInterviewDateDraft] = useState<Date | null>(initialSplit.date);
  const [interviewNoteDraft, setInterviewNoteDraft] = useState<string>(initialSplit.note);
  const [notesDraft, setNotesDraft] = useState(job.notes ?? "");
  const [roundsDraft, setRoundsDraft] = useState<InterviewRound[]>(
    () => job.interview_rounds ?? [],
  );
  const [roundsExpanded, setRoundsExpanded] = useState(false);
  const [offerDraft, setOfferDraft] = useState<OfferPackage>(() => job.offer_package ?? {});
  const [tagsDraft, setTagsDraft] = useState<string[]>(() => normalizeTags(job.tags));
  const [tagsExpanded, setTagsExpanded] = useState(false);
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved">("idle");
  const [exportingCheatSheet, setExportingCheatSheet] = useState(false);
  const [messageApi, messageContextHolder] = message.useMessage();
  const messageApiRef = useRef(messageApi);

  const savedSnapshotRef = useRef<SavedCrmSnapshot>(snapshotFromJob(job));
  const persistedSnapshotByJobRef = useRef<Map<string, SavedCrmSnapshot>>(
    new Map([[job.id, savedSnapshotRef.current]]),
  );
  const writeQueueByJobRef = useRef<Map<string, Promise<void>>>(new Map());
  const writeSeqByJobRef = useRef<Map<string, number>>(new Map());
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const prevJobIdRef = useRef(job.id);
  const loadedJobRef = useRef(job);
  const pendingPersistRef = useRef<PendingCrmPersist | null>(null);
  const mountedRef = useRef(true);
  const onJobUpdatedRef = useRef(onJobUpdated);

  const interviewAtCombined = useMemo(
    () => combineInterviewAt(interviewDateDraft, interviewNoteDraft),
    [interviewDateDraft, interviewNoteDraft],
  );

  const normalizedRounds = useMemo(() => normalizeRounds(roundsDraft), [roundsDraft]);
  const normalizedOffer = useMemo(() => normalizeOfferPackage(offerDraft), [offerDraft]);
  const normalizedTags = useMemo(() => normalizeTags(tagsDraft), [tagsDraft]);
  const roundsJson = useMemo(() => JSON.stringify(normalizedRounds), [normalizedRounds]);
  const offerJson = useMemo(() => JSON.stringify(normalizedOffer), [normalizedOffer]);
  const tagsJson = useMemo(() => JSON.stringify(normalizedTags), [normalizedTags]);

  const resolvedInterview = useMemo(() => {
    if (interviewDateDraft && !Number.isNaN(interviewDateDraft.getTime())) {
      return { date: interviewDateDraft, note: interviewNoteDraft.trim() };
    }
    return parseInterviewDateTime(interviewNoteDraft);
  }, [interviewDateDraft, interviewNoteDraft]);

  const draftRef = useRef({
    stageDraft,
    interviewAtCombined,
    notesDraft,
    normalizedRounds,
    normalizedOffer,
    normalizedTags,
    roundsJson,
    offerJson,
    tagsJson,
  });

  // Keep refs synced in useLayoutEffect (never mutate refs during render) and only while
  // rendering the same job; on the render where `job.id` switches, preserve the previous job
  // & its unsaved draft so the switch effect can flush them before loading the new job.
  useLayoutEffect(() => {
    messageApiRef.current = messageApi;
    onJobUpdatedRef.current = onJobUpdated;
    if (prevJobIdRef.current !== job.id) return;
    loadedJobRef.current = job;
    draftRef.current = {
      stageDraft,
      interviewAtCombined,
      notesDraft,
      normalizedRounds,
      normalizedOffer,
      normalizedTags,
      roundsJson,
      offerJson,
      tagsJson,
    };
    const snap = savedSnapshotRef.current;
    const nextStage = stageDraft ?? null;
    const nextInterviewAt = interviewAtCombined.trim();
    const nextNotes = notesDraft.trim();
    if (
      snap.jobId === job.id &&
      (snap.pipeline_stage !== nextStage ||
        snap.interview_at !== nextInterviewAt ||
        snap.notes !== nextNotes ||
        snap.rounds_json !== roundsJson ||
        snap.offer_json !== offerJson ||
        snap.tags_json !== tagsJson)
    ) {
      pendingPersistRef.current = {
        job,
        pipeline_stage: nextStage,
        interview_at: nextInterviewAt,
        notes: nextNotes,
        interview_rounds: normalizedRounds,
        offer_package: normalizedOffer,
        tags: normalizedTags,
      };
    } else {
      pendingPersistRef.current = null;
    }
  });

  const isDirtyAgainstSnapshot = useCallback((snapshot: SavedCrmSnapshot) => {
    const current = draftRef.current;
    return (
      (current.stageDraft ?? null) !== snapshot.pipeline_stage ||
      current.interviewAtCombined.trim() !== snapshot.interview_at ||
      current.notesDraft.trim() !== snapshot.notes ||
      current.roundsJson !== snapshot.rounds_json ||
      current.offerJson !== snapshot.offer_json ||
      current.tagsJson !== snapshot.tags_json
    );
  }, []);

  const persistCrm = useCallback(
    async (silent = false, explicitPending?: PendingCrmPersist) => {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }

      const targetJob = explicitPending ? explicitPending.job : loadedJobRef.current;
      const nextStage = explicitPending
        ? explicitPending.pipeline_stage
        : (draftRef.current.stageDraft ?? null);
      const nextInterviewAt = explicitPending
        ? explicitPending.interview_at
        : draftRef.current.interviewAtCombined.trim();
      const nextNotes = explicitPending
        ? explicitPending.notes
        : draftRef.current.notesDraft.trim();
      const nextRounds = explicitPending
        ? normalizeRounds(explicitPending.interview_rounds)
        : draftRef.current.normalizedRounds;
      const nextOffer = explicitPending
        ? normalizeOfferPackage(explicitPending.offer_package)
        : draftRef.current.normalizedOffer;
      const nextTags = explicitPending
        ? normalizeTags(explicitPending.tags)
        : draftRef.current.normalizedTags;
      const nextSnapshot: SavedCrmSnapshot = {
        jobId: targetJob.id,
        pipeline_stage: nextStage,
        interview_at: nextInterviewAt,
        notes: nextNotes,
        rounds_json: JSON.stringify(nextRounds),
        offer_json: JSON.stringify(nextOffer),
        tags_json: JSON.stringify(nextTags),
      };

      const isCurrentJob = prevJobIdRef.current === targetJob.id;
      const initialBaseline: SavedCrmSnapshot = isCurrentJob
        ? savedSnapshotRef.current
        : (persistedSnapshotByJobRef.current.get(targetJob.id) ?? snapshotFromJob(targetJob));

      const initialDiff = buildCrmPatch(
        initialBaseline,
        nextSnapshot,
        nextRounds,
        nextOffer,
        nextTags,
      );
      if (!initialDiff.hasPatch) {
        if (isCurrentJob) {
          pendingPersistRef.current = null;
        }
        return;
      }

      if (isCurrentJob) {
        // Advance snapshot immediately so unmount, job switch, or concurrent saves never double-fire
        savedSnapshotRef.current = nextSnapshot;
        pendingPersistRef.current = null;
        if (mountedRef.current) {
          setSaveState("saving");
        }
      }

      const seq = (writeSeqByJobRef.current.get(targetJob.id) ?? 0) + 1;
      writeSeqByJobRef.current.set(targetJob.id, seq);

      const runWrite = async (): Promise<void> => {
        const persistedBaseline =
          persistedSnapshotByJobRef.current.get(targetJob.id) ?? snapshotFromJob(targetJob);
        const { patch, hasPatch } = buildCrmPatch(
          persistedBaseline,
          nextSnapshot,
          nextRounds,
          nextOffer,
          nextTags,
        );
        if (!hasPatch) {
          if (
            mountedRef.current &&
            prevJobIdRef.current === targetJob.id &&
            writeSeqByJobRef.current.get(targetJob.id) === seq
          ) {
            setSaveState("saved");
          }
          return;
        }

        try {
          const result = await invoke<CommandResult<JobDetail>>("job_update_crm", {
            id: targetJob.id,
            patch,
          });
          const isLatest = writeSeqByJobRef.current.get(targetJob.id) === seq;
          if (!result.success) {
            if (mountedRef.current && prevJobIdRef.current === targetJob.id && isLatest) {
              savedSnapshotRef.current = persistedBaseline;
              setSaveState("idle");
            }
            if (!silent && isLatest) {
              messageApiRef.current.error(commandErrorMessage(result.error, "保存面试进度失败"));
            }
            return;
          }

          persistedSnapshotByJobRef.current.set(targetJob.id, nextSnapshot);
          if (!isLatest) {
            // 已有更新的写请求排队在后，忽略过期回包，避免旧 JobDetail 回写覆盖新草稿
            return;
          }
          if (mountedRef.current && prevJobIdRef.current === targetJob.id) {
            setSaveState("saved");
          }
          const authoritativeUpdated: JobDetail = result.data ?? {
            ...targetJob,
            pipeline_stage: nextStage,
            interview_at: nextInterviewAt || null,
            notes: nextNotes || null,
            interview_rounds: nextRounds,
            offer_package: nextOffer,
            tags: nextTags,
          };
          onJobUpdatedRef.current?.(authoritativeUpdated);
        } catch (error) {
          const isLatest = writeSeqByJobRef.current.get(targetJob.id) === seq;
          if (mountedRef.current && prevJobIdRef.current === targetJob.id && isLatest) {
            savedSnapshotRef.current = persistedBaseline;
            setSaveState("idle");
          }
          if (!silent && isLatest) {
            messageApiRef.current.error(String(error));
          }
        }
      };

      const existingQueue = writeQueueByJobRef.current.get(targetJob.id);
      const writePromise = existingQueue ? existingQueue.then(runWrite, runWrite) : runWrite();
      const tail = writePromise.then(
        () => undefined,
        () => undefined,
      );
      writeQueueByJobRef.current.set(targetJob.id, tail);
      void tail.finally(() => {
        if (writeQueueByJobRef.current.get(targetJob.id) === tail) {
          writeQueueByJobRef.current.delete(targetJob.id);
        }
      });
      await writePromise;
    },
    [],
  );

  // Sync drafts when switching to a different job (flushing any pending unsaved edits for the previous job first)
  useEffect(() => {
    if (prevJobIdRef.current !== job.id) {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      const pendingToFlush = pendingPersistRef.current;
      pendingPersistRef.current = null;

      prevJobIdRef.current = job.id;
      loadedJobRef.current = job;
      const split = splitInterviewDraft(job.interview_at);
      setStageDraft(job.pipeline_stage ?? undefined);
      setInterviewDateDraft(split.date);
      setInterviewNoteDraft(split.note);
      setNotesDraft(job.notes ?? "");
      setRoundsDraft(job.interview_rounds ?? []);
      setRoundsExpanded(false);
      setOfferDraft(job.offer_package ?? {});
      setTagsDraft(normalizeTags(job.tags));
      setTagsExpanded(false);
      setSaveState("idle");
      const nextSnap = snapshotFromJob(job);
      savedSnapshotRef.current = nextSnap;
      if (!writeQueueByJobRef.current.has(job.id)) {
        persistedSnapshotByJobRef.current.set(job.id, nextSnap);
      }

      if (pendingToFlush) {
        void persistCrm(true, pendingToFlush);
      }
      return;
    }

    // Same job: reflect external changes (e.g., from Drawer header selector or background refresh)
    if (writeQueueByJobRef.current.has(job.id)) {
      return;
    }
    const stageDirty = (draftRef.current.stageDraft ?? null) !== savedSnapshotRef.current.pipeline_stage;
    if (!stageDirty && (job.pipeline_stage ?? null) !== savedSnapshotRef.current.pipeline_stage) {
      setStageDraft(job.pipeline_stage ?? undefined);
      savedSnapshotRef.current = {
        ...savedSnapshotRef.current,
        pipeline_stage: job.pipeline_stage ?? null,
      };
      persistedSnapshotByJobRef.current.set(job.id, savedSnapshotRef.current);
    }
    if (!isDirtyAgainstSnapshot(savedSnapshotRef.current)) {
      const incomingInterview = (job.interview_at ?? "").trim();
      const incomingNotes = (job.notes ?? "").trim();
      const incomingRoundsJson = serializeRounds(job.interview_rounds);
      const incomingOfferJson = serializeOfferPackage(job.offer_package);
      const incomingTagsJson = serializeTags(job.tags);
      let updatedExternal = false;
      if (incomingInterview !== savedSnapshotRef.current.interview_at) {
        const split = splitInterviewDraft(job.interview_at);
        setInterviewDateDraft(split.date);
        setInterviewNoteDraft(split.note);
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          interview_at: incomingInterview,
        };
        updatedExternal = true;
      }
      if (incomingNotes !== savedSnapshotRef.current.notes) {
        setNotesDraft(job.notes ?? "");
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          notes: incomingNotes,
        };
        updatedExternal = true;
      }
      if (incomingRoundsJson !== savedSnapshotRef.current.rounds_json) {
        setRoundsDraft(job.interview_rounds ?? []);
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          rounds_json: incomingRoundsJson,
        };
        updatedExternal = true;
      }
      if (incomingOfferJson !== savedSnapshotRef.current.offer_json) {
        setOfferDraft(job.offer_package ?? {});
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          offer_json: incomingOfferJson,
        };
        updatedExternal = true;
      }
      if (incomingTagsJson !== savedSnapshotRef.current.tags_json) {
        setTagsDraft(normalizeTags(job.tags));
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          tags_json: incomingTagsJson,
        };
        updatedExternal = true;
      }
      if (updatedExternal) {
        persistedSnapshotByJobRef.current.set(job.id, savedSnapshotRef.current);
      }
    }
  }, [
    isDirtyAgainstSnapshot,
    job,
    job.id,
    job.interview_at,
    job.interview_rounds,
    job.notes,
    job.offer_package,
    job.pipeline_stage,
    job.tags,
    persistCrm,
  ]);

  const crmDirty =
    prevJobIdRef.current === job.id &&
    ((stageDraft ?? null) !== savedSnapshotRef.current.pipeline_stage ||
      interviewAtCombined.trim() !== savedSnapshotRef.current.interview_at ||
      notesDraft.trim() !== savedSnapshotRef.current.notes ||
      roundsJson !== savedSnapshotRef.current.rounds_json ||
      offerJson !== savedSnapshotRef.current.offer_json ||
      tagsJson !== savedSnapshotRef.current.tags_json);

  // 600ms debounced auto-save for CRM fields
  useEffect(() => {
    if (!crmDirty) return;
    setSaveState("idle");
    debounceTimerRef.current = setTimeout(() => {
      debounceTimerRef.current = null;
      void persistCrm(true);
    }, AUTO_SAVE_DEBOUNCE_MS);
    return () => {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
    };
  }, [crmDirty, interviewAtCombined, notesDraft, offerJson, persistCrm, roundsJson, stageDraft, tagsJson]);

  const activeStage = stageDraft ?? job.effective_stage ?? job.pipeline_stage ?? null;
  const isInterviewOrOfferStage =
    activeStage === "interview_scheduled" ||
    activeStage === "interviewing" ||
    activeStage === "offer";
  const shouldShowRounds = roundsDraft.length > 0 || isInterviewOrOfferStage || roundsExpanded;
  const shouldShowOffer = activeStage === "offer" || normalizedOffer !== null;

  const estimatedAnnualWan = useMemo(() => {
    const base = offerDraft.base_monthly_k;
    const months = offerDraft.months;
    if (
      typeof base === "number" &&
      Number.isFinite(base) &&
      base > 0 &&
      typeof months === "number" &&
      Number.isFinite(months) &&
      months > 0
    ) {
      return ((base * months) / 10).toFixed(1);
    }
    return null;
  }, [offerDraft.base_monthly_k, offerDraft.months]);

  const rawHint = job.extracted_interview_hint;
  const hintTime = rawHint?.suggested_time?.trim() || "";
  const hintLink = rawHint?.meeting_link?.trim() || "";
  const hintLinkApplied = Boolean(
    hintLink && roundsDraft.some((round) => (round.meeting_link ?? "").trim() === hintLink),
  );
  const needsHintTime = Boolean(hintTime && !interviewAtCombined.trim());
  const needsHintLink = Boolean(hintLink && !hintLinkApplied);
  const extractedHint = rawHint && (needsHintTime || needsHintLink) ? rawHint : null;

  const handleApplyInterviewHint = () => {
    if (!extractedHint) return;
    const suggested = extractedHint.suggested_time.trim();
    let nextInterviewAt = interviewAtCombined.trim();
    if (suggested && !nextInterviewAt) {
      const split = splitInterviewDraft(suggested);
      nextInterviewAt = combineInterviewAt(split.date, split.note).trim() || suggested;
      setInterviewDateDraft(split.date);
      setInterviewNoteDraft(split.note);
    }

    let nextRounds = roundsDraft;
    const meetingLink = extractedHint.meeting_link?.trim() || "";
    if (meetingLink) {
      const alreadyHasLink = roundsDraft.some(
        (round) => (round.meeting_link ?? "").trim() === meetingLink,
      );
      if (!alreadyHasLink) {
        const firstRoundIdx = roundsDraft.findIndex(
          (round) => round.round_name.trim() === "一面" && !(round.meeting_link ?? "").trim(),
        );
        if (firstRoundIdx >= 0) {
          nextRounds = roundsDraft.map((round, index) =>
            index === firstRoundIdx
              ? {
                  ...round,
                  scheduled_at: round.scheduled_at?.trim() || (nextInterviewAt || null),
                  meeting_link: meetingLink,
                }
              : round,
          );
        } else {
          nextRounds = [
            ...roundsDraft,
            {
              id: createRoundId(),
              round_name: "一面",
              scheduled_at: nextInterviewAt || null,
              interviewer: null,
              meeting_link: meetingLink,
              outcome: "scheduled",
              notes: null,
            },
          ];
        }
      }
      setRoundsDraft(nextRounds);
      setRoundsExpanded(true);
    }

    const earlyStages = new Set<JobPipelineStage>(["pending", "applied", "replied"]);
    const currentEffective = stageDraft ?? job.effective_stage ?? job.pipeline_stage ?? null;
    const nextStage: JobPipelineStage | null =
      currentEffective === null || earlyStages.has(currentEffective)
        ? "interview_scheduled"
        : (stageDraft ?? null);
    if (nextStage !== (stageDraft ?? null)) {
      setStageDraft(nextStage ?? undefined);
    }

    const normalizedNextRounds = normalizeRounds(nextRounds);
    draftRef.current = {
      ...draftRef.current,
      stageDraft: nextStage ?? undefined,
      interviewAtCombined: nextInterviewAt,
      normalizedRounds: normalizedNextRounds,
      roundsJson: JSON.stringify(normalizedNextRounds),
    };

    void persistCrm(false, {
      job,
      pipeline_stage: nextStage,
      interview_at: nextInterviewAt,
      notes: notesDraft.trim(),
      interview_rounds: normalizedNextRounds,
      offer_package: normalizedOffer,
      tags: normalizedTags,
    });
  };

  const handleTagsChange = (values: string[]) => {
    const nextTags = normalizeTags(values);
    const nextTagsJson = JSON.stringify(nextTags);
    setTagsDraft(nextTags);
    draftRef.current = {
      ...draftRef.current,
      normalizedTags: nextTags,
      tagsJson: nextTagsJson,
    };
    void persistCrm(false, {
      job: loadedJobRef.current,
      pipeline_stage: draftRef.current.stageDraft ?? null,
      interview_at: draftRef.current.interviewAtCombined.trim(),
      notes: draftRef.current.notesDraft.trim(),
      interview_rounds: draftRef.current.normalizedRounds,
      offer_package: draftRef.current.normalizedOffer,
      tags: nextTags,
    });
  };

  const otherJobsUpcomingInterviews = useMemo(() => {
    if (!allJobs || allJobs.length === 0) return [];
    const others = allJobs.filter((item) => item.id !== job.id);
    if (others.length === 0) return [];
    return collectAllUpcomingInterviews(others);
  }, [allJobs, job.id]);

  const inlineConflictPeers = useMemo(() => {
    if (otherJobsUpcomingInterviews.length === 0) return [];
    const currentAsListItem: JobListItem = {
      ...(job as JobListItem),
      communication_status:
        (job as Partial<JobListItem>).communication_status ?? "interview_invited",
      pipeline_stage: stageDraft ?? null,
      effective_stage: stageDraft ?? job.effective_stage,
      interview_at: interviewAtCombined.trim() || null,
      interview_rounds: normalizedRounds,
    };
    const currentInterviews = collectAllUpcomingInterviews([currentAsListItem]);
    if (currentInterviews.length === 0) return [];

    const bufferMs = 60 * 60_000;
    const peerMap = new Map<string, { company: string; time: string }>();
    for (const cur of currentInterviews) {
      const curMs = cur.date.getTime();
      for (const peer of otherJobsUpcomingInterviews) {
        if (Math.abs(curMs - peer.date.getTime()) < bufferMs) {
          if (!peerMap.has(peer.key)) {
            peerMap.set(peer.key, {
              company: peer.job.company_name || "未知公司",
              time: formatInterviewDateTime(peer.date),
            });
          }
        }
      }
    }
    return Array.from(peerMap.values());
  }, [interviewAtCombined, job, normalizedRounds, otherJobsUpcomingInterviews, stageDraft]);

  const handleAppendNoteTemplate = (templateBody: string) => {
    setNotesDraft((prev) => {
      const trimmedEnd = prev.trimEnd();
      return trimmedEnd ? `${trimmedEnd}\n\n${templateBody}` : templateBody;
    });
  };

  const handleAddRound = () => {
    const newRound: InterviewRound = {
      id: createRoundId(),
      round_name: nextDefaultRoundName(roundsDraft.length),
      scheduled_at: roundsDraft.length === 0 ? interviewAtCombined.trim() || null : null,
      interviewer: null,
      meeting_link: null,
      outcome: "scheduled",
      notes: null,
    };
    setRoundsExpanded(true);
    setRoundsDraft((prev) => [...prev, newRound]);
  };

  const handleUpdateRound = (roundId: string, patch: Partial<InterviewRound>) => {
    setRoundsDraft((prev) =>
      prev.map((round) => (round.id === roundId ? { ...round, ...patch } : round)),
    );
  };

  const handleDeleteRound = (roundId: string) => {
    setRoundsDraft((prev) => prev.filter((round) => round.id !== roundId));
  };

  const handleOpenMeetingLink = async (url: string) => {
    const ok = await openExternalUrl(url);
    if (!ok) {
      messageApi.warning("无法打开会议链接");
    }
  };

  const handleUpdateOffer = (patch: Partial<OfferPackage>) => {
    setOfferDraft((prev) => ({ ...prev, ...patch }));
  };

  // Flush pending edits on unmount (e.g., pressing Esc before 600ms debounce finishes)
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      const pendingToFlush = pendingPersistRef.current;
      pendingPersistRef.current = null;
      if (pendingToFlush) {
        void persistCrm(true, pendingToFlush);
      }
    };
  }, [persistCrm]);

  const platform =
    job.platform === "51job"
      ? "前程无忧"
      : job.platform === "liepin"
        ? "猎聘"
        : "BOSS 直聘";
  const platformTagColor =
    job.platform === "51job" ? "orange" : job.platform === "liepin" ? "purple" : "green";
  const riskSignals = useMemo(
    () => detectJobRiskSignals(job),
    [job.title, job.company_name, job.detail],
  );

  const handleExportIcs = async () => {
    if (!resolvedInterview) return;
    try {
      const status = await exportInterviewIcsFile(job, resolvedInterview.date, resolvedInterview.note);
      if (status === "saved") {
        messageApi.success("已导出日程文件");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日程文件失败");
    }
  };

  const handleExportRoundIcs = async (round: InterviewRound) => {
    const parsedRound = parseInterviewDateTime(round.scheduled_at);
    if (!parsedRound) return;
    try {
      const status = await exportInterviewIcsFile(
        job,
        parsedRound.date,
        parsedRound.note || undefined,
        { round },
      );
      if (status === "saved") {
        messageApi.success("已导出日程文件");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日程文件失败");
    }
  };

  const handleExportCheatSheet = async () => {
    setExportingCheatSheet(true);
    try {
      const result = await invoke<CommandResult<string>>(
        "export_job_interview_cheat_sheet",
        { jobId: job.id },
      );
      if (!result?.success || !result.data) {
        messageApi.error(commandErrorMessage(result?.error, "生成面试速查表失败"));
        return;
      }
      const status = await exportTextFile({
        defaultFilename: buildInterviewCheatSheetFilename(job),
        content: result.data,
        mimeType: "text/markdown;charset=utf-8",
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出面试速查表");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出面试速查表失败");
    } finally {
      setExportingCheatSheet(false);
    }
  };

  const resolveDelivery = async (delivered: boolean) => {
    try {
      const result = await invoke<CommandResult<JobDetail>>("job51_resolve_delivery", {
        id: job.id,
        delivered,
      });
      if (!result.success || !result.data) {
        messageApi.error(commandErrorMessage(result.error, "更新投递状态失败"));
        return;
      }
      onDeliveryResolved?.(result.data);
    } catch (error) {
      messageApi.error(String(error));
    }
  };

  useEffect(() => {
    let stale = false;
    setParsed(null);
    void fetchJobDescription(job.id).then((result) => {
      if (!stale) setParsed(result);
    });
    return () => {
      stale = true;
    };
  }, [job.id]);

  return (
    <div className="job-brief">
      {messageContextHolder}
      {/* ── 头部：独立视图展示完整头部，抽屉内仅保留状态标签行 ── */}
      {!hideHeader ? (
        <div className="brief-head">
          <div className="brief-head-main">
            <Typography.Title level={4} className="brief-title">
              {job.title}
            </Typography.Title>
            <div className="brief-subtitle">
              <span className="brief-company">{job.company_name || "未知公司"}</span>
              {job.location && <span className="brief-dot">·</span>}
              {job.location && <span>{job.location.trim()}</span>}
            </div>
          </div>
          <div className="brief-head-side">
            {job.salary && <div className="brief-salary">{job.salary}</div>}
            <div className="brief-badges">
              <Tag color={platformTagColor}>{platform}</Tag>
              {job.resume_delivery_pending ? (
                <Tag color="orange">投递待确认</Tag>
              ) : job.is_send_resume ? (
                <Tag color="blue">已投递</Tag>
              ) : (
                <Tag>未投递</Tag>
              )}
              {job.is_reply && <Tag color="cyan">已回复</Tag>}
              {analysis && hasCompletedAnalysisScore(analysis) ? (
                <Tag color={matchTone(analysis.match_score)}>
                  匹配 {analysis.match_score} 分
                </Tag>
              ) : job.pre_match_score != null ? (
                <Tag color={matchTone(job.pre_match_score)}>
                  初筛 {job.pre_match_score}
                </Tag>
              ) : null}
              {job.company_reply_stats &&
                job.company_reply_stats.total_jobs >= 2 &&
                job.company_reply_stats.replied_jobs === 0 && (
                  <Tag>该公司 {job.company_reply_stats.total_jobs} 岗 0 回复</Tag>
                )}
              {riskSignals.map((signal) => (
                <Tag
                  key={signal.kind}
                  color="volcano"
                  title={`命中：${signal.matched}`}
                >
                  {signal.label}
                </Tag>
              ))}
              {onBlacklistCompany && job.company_name.trim() && (
                <Popconfirm
                  title={`将「${job.company_name}」加入全局屏蔽公司？`}
                  description="加入后，所有求职方案与平台都会自动跳过该公司的全部岗位。"
                  okText="确认拉黑"
                  cancelText="取消"
                  onConfirm={() => {
                    const result = onBlacklistCompany(job.company_name);
                    if (result === false) {
                      messageApi.warning(
                        "当前配置存在错误，暂无法自动保存公司黑名单，请先前往「求职设置」修正",
                      );
                    } else if (result && typeof result === "object" && !result.ok) {
                      if (result.warning) messageApi.warning(result.warning);
                    } else {
                      messageApi.success(`已将「${job.company_name}」加入全局屏蔽公司`);
                    }
                  }}
                >
                  <Button size="small" type="text" danger icon={<StopOutlined />}>
                    拉黑公司
                  </Button>
                </Popconfirm>
              )}
            </div>
          </div>
        </div>
      ) : (
        <div className="brief-compact-badges">
          <Tag color={platformTagColor}>{platform}</Tag>
          {job.location && <Tag>{job.location.trim()}</Tag>}
          {job.resume_delivery_pending ? (
            <Tag color="orange">投递待确认</Tag>
          ) : job.is_send_resume ? (
            <Tag color="blue">已投递</Tag>
          ) : (
            <Tag>未投递</Tag>
          )}
          {job.is_reply && <Tag color="cyan">已回复</Tag>}
          {analysis && hasCompletedAnalysisScore(analysis) ? (
            <Tag color={matchTone(analysis.match_score)}>
              匹配 {analysis.match_score} 分
            </Tag>
          ) : job.pre_match_score != null ? (
            <Tag color={matchTone(job.pre_match_score)}>
              初筛 {job.pre_match_score}
            </Tag>
          ) : null}
          {job.company_reply_stats &&
            job.company_reply_stats.total_jobs >= 2 &&
            job.company_reply_stats.replied_jobs === 0 && (
              <Tag>该公司 {job.company_reply_stats.total_jobs} 岗 0 回复</Tag>
            )}
          {riskSignals.map((signal) => (
            <Tag
              key={signal.kind}
              color="volcano"
              title={`命中：${signal.matched}`}
            >
              {signal.label}
            </Tag>
          ))}
        </div>
      )}

      {/* ── 面试进度与笔记（支持日期选择、.ics 导出与自动保存） ── */}
      <div className="brief-crm">
        {inlineConflictPeers.length > 0 && (
          <Alert
            type="warning"
            showIcon
            className="brief-conflict-alert"
            title={
              inlineConflictPeers.length === 1
                ? `面试时间冲突 · 与 ${inlineConflictPeers[0].company} ${inlineConflictPeers[0].time} 间隔不足 60 分钟`
                : `面试时间冲突 · 与 ${inlineConflictPeers
                    .slice(0, 2)
                    .map((peer) => `${peer.company} ${peer.time}`)
                    .join("、")}${
                    inlineConflictPeers.length > 2 ? ` 等 ${inlineConflictPeers.length} 场` : ""
                  } 间隔不足 60 分钟`
            }
          />
        )}
        <div className="brief-crm-row">
          {!hideHeader && (
            <div className="brief-crm-field">
              <span className="brief-meta-label">推进阶段</span>
              <Select<JobPipelineStage>
                size="small"
                allowClear
                placeholder="自动判定"
                style={{ width: 126 }}
                value={stageDraft}
                options={PIPELINE_STAGE_OPTIONS}
                onChange={(val) => setStageDraft(val)}
              />
            </div>
          )}
          <div className="brief-crm-field brief-crm-interview">
            <span className="brief-meta-label">
              <CalendarOutlined /> 面试时间
            </span>
            <NativeDatePicker
              size="small"
              showTime={{ format: "HH:mm" }}
              format="YYYY-MM-DD HH:mm"
              placeholder="选择日期时间"
              allowClear
              value={interviewDateDraft}
              onChange={(value) => setInterviewDateDraft(value ?? null)}
              style={{ width: 162 }}
            />
            <Input
              size="small"
              allowClear
              placeholder="例如：本周四 14:30 一面 · 腾讯会议"
              value={interviewNoteDraft}
              onChange={(event) => setInterviewNoteDraft(event.target.value)}
              style={{ flex: 1, minWidth: 140 }}
            />
            {resolvedInterview && (
              <Button
                size="small"
                icon={<DownloadOutlined />}
                onClick={() => void handleExportIcs()}
              >
                导出 .ics
              </Button>
            )}
          </div>
          {extractedHint && (
            <div
              className="brief-interview-hint"
              title={extractedHint.source_excerpt}
            >
              <span className="brief-interview-hint-text">
                {extractedHint.suggested_time.trim()
                  ? `识别到约面 · ${extractedHint.suggested_time.trim()}`
                  : "识别到会议链接"}
              </span>
              <Button
                size="small"
                type="primary"
                onClick={handleApplyInterviewHint}
              >
                {extractedHint.suggested_time.trim() ? "填入面试时间" : "填入会议链接"}
              </Button>
            </div>
          )}
        </div>

        <div className="brief-crm-tags">
          <span className="brief-meta-label">
            <TagOutlined /> 标签
          </span>
          {hideHeader || tagsDraft.length > 0 || tagsExpanded ? (
            <Select
              mode="tags"
              size="small"
              aria-label="岗位自定义标签"
              placeholder="输入标签或选择预设，回车添加"
              autoFocus={tagsExpanded && !hideHeader && tagsDraft.length === 0}
              defaultOpen={tagsExpanded && !hideHeader && tagsDraft.length === 0}
              value={tagsDraft}
              options={PRESET_JOB_TAG_OPTIONS}
              onChange={(values) => handleTagsChange(values)}
              style={{ flex: 1, minWidth: 180 }}
            />
          ) : (
            <Button
              size="small"
              type="dashed"
              icon={<PlusOutlined />}
              onClick={() => setTagsExpanded(true)}
            >
              添加标签
            </Button>
          )}
        </div>

        <div className="brief-crm-notes">
          <div className="brief-crm-notes-head">
            <span className="brief-meta-label">个人备注</span>
            <div className="brief-note-templates">
              {NOTE_TEMPLATES.map((tpl) => (
                <button
                  key={tpl.key}
                  type="button"
                  className="brief-note-tpl-pill"
                  onClick={() => handleAppendNoteTemplate(tpl.body)}
                >
                  {tpl.label}
                </button>
              ))}
            </div>
          </div>
          <Input.TextArea
            autoSize={{ minRows: 2, maxRows: 5 }}
            placeholder="记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."
            value={notesDraft}
            onChange={(event) => setNotesDraft(event.target.value)}
          />
          <div className="brief-crm-status-bar">
            <span className="brief-crm-save-status">
              {saveState === "saving" ? (
                <>
                  <LoadingOutlined /> 保存中…
                </>
              ) : saveState === "saved" ? (
                <>
                  <CheckOutlined /> 已保存
                </>
              ) : crmDirty ? (
                "待保存…"
              ) : null}
            </span>
            <div className="brief-crm-status-actions">
              <Button
                size="small"
                type="link"
                icon={<DownloadOutlined />}
                loading={exportingCheatSheet}
                onClick={() => void handleExportCheatSheet()}
                style={{ padding: "0 4px", height: 20, fontSize: 12 }}
              >
                导出速查表
              </Button>
              {!shouldShowRounds && (
                <Button
                  size="small"
                  type="link"
                  icon={<PlusOutlined />}
                  onClick={handleAddRound}
                  style={{ padding: "0 4px", height: 20, fontSize: 12 }}
                >
                  添加面试轮次
                </Button>
              )}
              {crmDirty && (
                <Button
                  size="small"
                  type="link"
                  icon={<SaveOutlined />}
                  onClick={() => void persistCrm(false)}
                  style={{ padding: "0 4px", height: 20, fontSize: 12 }}
                >
                  保存进度
                </Button>
              )}
            </div>
          </div>
        </div>

        {/* ── 多轮面试记录 ── */}
        {shouldShowRounds && (
          <div className="brief-rounds">
            <div className="brief-subblock-head">
              <span className="brief-subblock-title">
                {roundsDraft.length > 0 ? `面试轮次 · ${roundsDraft.length}` : "面试轮次"}
              </span>
              <Button
                size="small"
                type="link"
                icon={<PlusOutlined />}
                onClick={handleAddRound}
                style={{ padding: "0 4px", height: 22, fontSize: 12 }}
              >
                添加面试轮次
              </Button>
            </div>
            {roundsDraft.length > 0 && (
              <div className="brief-rounds-list">
                {roundsDraft.map((round) => {
                  const linkValid = Boolean(
                    round.meeting_link && isSafeExternalUrl(round.meeting_link),
                  );
                  const roundParsed = parseInterviewDateTime(round.scheduled_at);
                  return (
                    <div className="brief-round-card" key={round.id}>
                      <div className="brief-round-row">
                        <Select
                          size="small"
                          aria-label="轮次"
                          style={{ width: 92 }}
                          value={round.round_name}
                          options={ROUND_NAME_OPTIONS}
                          onChange={(val) => handleUpdateRound(round.id, { round_name: val })}
                        />
                        <Select
                          size="small"
                          aria-label="结果"
                          style={{ width: 92 }}
                          value={round.outcome ?? "scheduled"}
                          options={ROUND_OUTCOME_OPTIONS}
                          onChange={(val) => handleUpdateRound(round.id, { outcome: val })}
                        />
                        <Input
                          size="small"
                          aria-label="轮次时间"
                          placeholder="面试时间"
                          style={{ flex: 1, minWidth: 120 }}
                          value={round.scheduled_at ?? ""}
                          onChange={(event) =>
                            handleUpdateRound(round.id, { scheduled_at: event.target.value })
                          }
                        />
                        {roundParsed && (
                          <Button
                            size="small"
                            type="text"
                            icon={<DownloadOutlined />}
                            title="导出本轮日程"
                            aria-label="导出本轮日程"
                            onClick={() => void handleExportRoundIcs(round)}
                          />
                        )}
                        <Button
                          size="small"
                          type="text"
                          danger
                          icon={<DeleteOutlined />}
                          aria-label="删除轮次"
                          onClick={() => handleDeleteRound(round.id)}
                        />
                      </div>
                      <div className="brief-round-row">
                        <Input
                          size="small"
                          aria-label="面试官"
                          placeholder="面试官"
                          style={{ width: 132 }}
                          value={round.interviewer ?? ""}
                          onChange={(event) =>
                            handleUpdateRound(round.id, { interviewer: event.target.value })
                          }
                        />
                        <Input
                          size="small"
                          aria-label="会议链接"
                          placeholder="会议链接"
                          style={{ flex: 1, minWidth: 140 }}
                          value={round.meeting_link ?? ""}
                          onChange={(event) =>
                            handleUpdateRound(round.id, { meeting_link: event.target.value })
                          }
                        />
                        {linkValid && (
                          <Button
                            size="small"
                            type="link"
                            icon={<LinkOutlined />}
                            aria-label="进入会议"
                            onClick={() => void handleOpenMeetingLink(round.meeting_link!)}
                            style={{ padding: "0 4px" }}
                          >
                            进入会议
                          </Button>
                        )}
                      </div>
                      <Input.TextArea
                        size="small"
                        aria-label="轮次复盘"
                        autoSize={{ minRows: 1, maxRows: 4 }}
                        placeholder="记录本轮考察点与复盘"
                        value={round.notes ?? ""}
                        onChange={(event) =>
                          handleUpdateRound(round.id, { notes: event.target.value })
                        }
                      />
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {/* ── Offer 对比 ── */}
        {shouldShowOffer && (
          <div className="brief-offer">
            <div className="brief-subblock-head">
              <span className="brief-subblock-title">Offer 对比</span>
              {estimatedAnnualWan && (
                <Tag color="gold" style={{ margin: 0, fontWeight: 600 }}>
                  预估年包 {estimatedAnnualWan} 万
                </Tag>
              )}
            </div>
            <div className="brief-offer-grid">
              <div className="brief-offer-field">
                <span className="brief-meta-label">月薪</span>
                <InputNumber
                  size="small"
                  aria-label="月薪"
                  min={0}
                  step={1}
                  placeholder="如 30"
                  suffix="K"
                  style={{ width: "100%" }}
                  value={offerDraft.base_monthly_k ?? null}
                  onChange={(val) =>
                    handleUpdateOffer({
                      base_monthly_k: typeof val === "number" ? val : null,
                    })
                  }
                />
              </div>
              <div className="brief-offer-field">
                <span className="brief-meta-label">薪资月数</span>
                <InputNumber
                  size="small"
                  aria-label="薪资月数"
                  min={1}
                  max={36}
                  step={0.5}
                  placeholder="如 16"
                  suffix="个月"
                  style={{ width: "100%" }}
                  value={offerDraft.months ?? null}
                  onChange={(val) =>
                    handleUpdateOffer({
                      months: typeof val === "number" ? val : null,
                    })
                  }
                />
              </div>
              <div className="brief-offer-field">
                <span className="brief-meta-label">年终奖</span>
                <Input
                  size="small"
                  aria-label="年终奖"
                  placeholder="考核与发放说明"
                  value={offerDraft.bonus_note ?? ""}
                  onChange={(event) => handleUpdateOffer({ bonus_note: event.target.value })}
                />
              </div>
              <div className="brief-offer-field">
                <span className="brief-meta-label">期权股票</span>
                <Input
                  size="small"
                  aria-label="期权股票"
                  placeholder="归属周期与数量"
                  value={offerDraft.equity_note ?? ""}
                  onChange={(event) => handleUpdateOffer({ equity_note: event.target.value })}
                />
              </div>
              <div className="brief-offer-field">
                <span className="brief-meta-label">签字费</span>
                <Input
                  size="small"
                  aria-label="签字费"
                  placeholder="签字费或补贴"
                  value={offerDraft.sign_on_note ?? ""}
                  onChange={(event) => handleUpdateOffer({ sign_on_note: event.target.value })}
                />
              </div>
              <div className="brief-offer-field">
                <span className="brief-meta-label">通勤情况</span>
                <Input
                  size="small"
                  aria-label="通勤情况"
                  placeholder="通勤时长与办公方式"
                  value={offerDraft.commute_note ?? ""}
                  onChange={(event) => handleUpdateOffer({ commute_note: event.target.value })}
                />
              </div>
              <div className="brief-offer-field">
                <span className="brief-meta-label">截止日期</span>
                <Input
                  size="small"
                  aria-label="截止日期"
                  placeholder="YYYY-MM-DD"
                  value={offerDraft.deadline ?? ""}
                  onChange={(event) => handleUpdateOffer({ deadline: event.target.value })}
                />
              </div>
            </div>
          </div>
        )}
      </div>

      {job.platform === "51job" && job.resume_delivery_pending && (
        <Space wrap style={{ marginBottom: 4 }}>
          <Typography.Text type="secondary">此前提交结果未确认，自动重投已暂停。</Typography.Text>
          <Popconfirm title="已在51job核实投递成功？" onConfirm={() => void resolveDelivery(true)}>
            <Button size="small">确认已投递</Button>
          </Popconfirm>
          <Popconfirm
            title="允许下次任务重新投递？"
            description="此前提交结果未确认，重新投递可能重复申请。"
            onConfirm={() => void resolveDelivery(false)}
          >
            <Button size="small">允许重试</Button>
          </Popconfirm>
        </Space>
      )}

      {/* ── 时间线与来源 ── */}
      <div className="brief-meta">
        <MetaItem label="收录时间" value={shortTime(job.created_at)} />
        <MetaItem label="投递时间" value={shortTime(job.resume_sent_at)} />
        <MetaItem label="最近更新" value={shortTime(job.updated_at)} />
        {job.recruiter_active_time?.trim() && (
          <MetaItem label="招聘者活跃" value={job.recruiter_active_time.trim()} />
        )}
        {job.search_query?.trim() && (
          <MetaItem label="搜索词" value={job.search_query.trim()} />
        )}
        {job.source_kind === "recommend" && (
          <MetaItem label="来源" value="推荐位" />
        )}
        {job.greet_variant?.trim() && (
          <MetaItem label="开场白变体" value={job.greet_variant.trim()} />
        )}
        {parsed && parsed.highlights.length > 0 && (
          <MetaItem
            label="岗位条件"
            value={
              <span className="brief-chips">
                {parsed.highlights.map((item) => (
                  <span className="brief-chip" key={item}>
                    {item}
                  </span>
                ))}
              </span>
            }
          />
        )}
      </div>

      {/* ── AI 语义初筛摘要 ── */}
      {(job.pre_match_score != null || job.pre_match_reason?.trim()) && (
        <div className="brief-pre-match">
          <div className="brief-pre-match-head">
            <span className="brief-pre-match-label">AI 初筛</span>
            {job.pre_match_score != null && (
              <Tag color={matchTone(job.pre_match_score)} style={{ margin: 0 }}>
                {job.pre_match_score} 分
              </Tag>
            )}
          </div>
          {job.pre_match_reason?.trim() && (
            <div className="brief-pre-match-reason">{job.pre_match_reason.trim()}</div>
          )}
        </div>
      )}

      {/* ── 同公司跨平台关联记录 ── */}
      {job.cross_platform_siblings && job.cross_platform_siblings.length > 0 && (
        <div className="brief-siblings">
          <div className="brief-siblings-head">
            同公司关联记录 · {job.cross_platform_siblings.length}
          </div>
          <div className="brief-siblings-list">
            {job.cross_platform_siblings.map((sibling) => {
              const siblingPlatform = formatSiblingPlatformMeta(sibling.platform);
              const stageLabel = sibling.stage ? PIPELINE_STAGE_LABELS[sibling.stage] : null;
              const createdMs = normalizeEpochMs(sibling.created_at);
              return (
                <button
                  key={sibling.id}
                  type="button"
                  className={`brief-sibling-row${sibling.is_rejected ? " is-rejected" : ""}`}
                  disabled={!onSelectJob}
                  onClick={() => onSelectJob?.(sibling.id)}
                >
                  <Tag color={siblingPlatform.color} style={{ margin: 0 }}>
                    {siblingPlatform.label}
                  </Tag>
                  <span className="brief-sibling-title" title={sibling.title}>
                    {sibling.title}
                  </span>
                  {sibling.is_rejected ? (
                    <Tag color="red" style={{ margin: 0 }}>
                      曾婉拒
                    </Tag>
                  ) : stageLabel ? (
                    <Tag style={{ margin: 0 }}>{stageLabel}</Tag>
                  ) : null}
                  {createdMs > 0 && (
                    <span className="brief-sibling-time">
                      {formatRelativeTime(createdMs)}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* ── JD 正文 ── */}
      {!parsed ? (
        <Skeleton active paragraph={{ rows: 6 }} />
      ) : parsed.empty ? (
        <Empty
          className="brief-empty"
          image={Empty.PRESENTED_IMAGE_SIMPLE}
          description="这个岗位还没抓到岗位描述"
        />
      ) : parsed.sections.length > 0 ? (
        <div className="brief-sections">
          {parsed.sections.map((section, index) => (
            <section
              className={`brief-section is-${sectionTone(section.title)}`}
              key={`${section.title}-${index}`}
            >
              <h4 className="brief-section-title">
                <FileTextOutlined />
                {section.title || "岗位描述"}
              </h4>
              <ol className="brief-section-list">
                {section.items.map((item, itemIndex) => (
                  <li key={itemIndex}>{item}</li>
                ))}
              </ol>
            </section>
          ))}
        </div>
      ) : (
        <Empty
          className="brief-empty"
          image={Empty.PRESENTED_IMAGE_SIMPLE}
          description="该平台的列表页没有岗位描述，可展开下方原文查看抓取到的卡片信息"
        />
      )}

      {/* ── 附加信息 ── */}
      {parsed && (parsed.workplace || parsed.recruiter) && (
        <div className="brief-extra">
          {parsed.workplace && (
            <div className="brief-extra-item">
              <EnvironmentOutlined />
              <span>{parsed.workplace}</span>
            </div>
          )}
          {parsed.recruiter && (
            <div className="brief-extra-item">
              <UserOutlined />
              <span>
                {parsed.recruiter.name}
                {parsed.recruiter.role && ` · ${parsed.recruiter.role}`}
                {parsed.recruiter.company &&
                  parsed.recruiter.company !== job.company_name &&
                  ` · ${parsed.recruiter.company}`}
              </span>
              {parsed.recruiter.status && (
                <Tag className="brief-status">{parsed.recruiter.status}</Tag>
              )}
            </div>
          )}
        </div>
      )}

      {parsed && !parsed.empty && (
        <div className="brief-raw">
          <Button type="link" size="small" onClick={() => setShowRaw((on) => !on)}>
            {showRaw ? "收起原文" : "查看抓取原文"}
          </Button>
          {showRaw && <pre className="brief-raw-text">{parsed.clean_text}</pre>}
        </div>
      )}
    </div>
  );
};

export default JobBrief;
