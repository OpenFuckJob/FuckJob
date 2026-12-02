import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Button,
  DatePicker,
  Empty,
  Input,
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
  DownloadOutlined,
  EnvironmentOutlined,
  FileTextOutlined,
  LoadingOutlined,
  SaveOutlined,
  StopOutlined,
  UserOutlined,
} from "@ant-design/icons";
import { fetchJobDescription } from "../../lib/job-description";
import {
  combineInterviewAt,
  exportInterviewIcsFile,
  parseInterviewDateTime,
} from "../../lib/ics";
import type {
  JobDetail,
  JobListItem,
  JobPipelineStage,
  ParsedJobDescription,
} from "../../types/job-detail";
import type { InterviewJobAnalysis } from "../../types/analysis";
import { normalizeEpochMs } from "../../types/audit";
import { formatRelativeTime } from "../../types/manual-review";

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

interface SavedCrmSnapshot {
  jobId: string;
  pipeline_stage: JobPipelineStage | null;
  interview_at: string;
  notes: string;
}

interface PendingCrmPersist {
  job: JobDetail;
  pipeline_stage: JobPipelineStage | null;
  interview_at: string;
  notes: string;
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
      "canonical_company" | "cross_platform_siblings" | "company_reply_stats"
    >
  >;

const JobBrief = ({
  job,
  analysis,
  hideHeader = false,
  onDeliveryResolved,
  onJobUpdated,
  onBlacklistCompany,
  onSelectJob,
}: {
  job: JobBriefInput;
  analysis?: InterviewJobAnalysis;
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
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved">("idle");

  const savedSnapshotRef = useRef<SavedCrmSnapshot>({
    jobId: job.id,
    pipeline_stage: job.pipeline_stage ?? null,
    interview_at: (job.interview_at ?? "").trim(),
    notes: (job.notes ?? "").trim(),
  });
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const prevJobIdRef = useRef(job.id);
  const loadedJobRef = useRef(job);
  const pendingPersistRef = useRef<PendingCrmPersist | null>(null);
  const mountedRef = useRef(true);
  const onJobUpdatedRef = useRef(onJobUpdated);
  onJobUpdatedRef.current = onJobUpdated;

  const interviewAtCombined = useMemo(
    () => combineInterviewAt(interviewDateDraft, interviewNoteDraft),
    [interviewDateDraft, interviewNoteDraft],
  );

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
  });

  // Only keep loadedJobRef / pendingPersistRef synced while rendering the same job;
  // on the render where `job.id` switches, preserve the previous job & its unsaved draft
  // so the switch effect can flush them before loading the new job.
  if (prevJobIdRef.current === job.id) {
    loadedJobRef.current = job;
    draftRef.current = {
      stageDraft,
      interviewAtCombined,
      notesDraft,
    };
    const snap = savedSnapshotRef.current;
    const nextStage = stageDraft ?? null;
    const nextInterviewAt = interviewAtCombined.trim();
    const nextNotes = notesDraft.trim();
    if (
      snap.jobId === job.id &&
      (snap.pipeline_stage !== nextStage ||
        snap.interview_at !== nextInterviewAt ||
        snap.notes !== nextNotes)
    ) {
      pendingPersistRef.current = {
        job,
        pipeline_stage: nextStage,
        interview_at: nextInterviewAt,
        notes: nextNotes,
      };
    } else {
      pendingPersistRef.current = null;
    }
  }

  const isDirtyAgainstSnapshot = useCallback((snapshot: SavedCrmSnapshot) => {
    const current = draftRef.current;
    return (
      (current.stageDraft ?? null) !== snapshot.pipeline_stage ||
      current.interviewAtCombined.trim() !== snapshot.interview_at ||
      current.notesDraft.trim() !== snapshot.notes
    );
  }, []);

  const persistCrm = useCallback(
    async (silent = false, explicitPending?: PendingCrmPersist) => {
      if (!explicitPending && debounceTimerRef.current) {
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

      const isCurrentJob = prevJobIdRef.current === targetJob.id;
      const snap = savedSnapshotRef.current;
      if (isCurrentJob) {
        if (
          snap.jobId === targetJob.id &&
          snap.pipeline_stage === nextStage &&
          snap.interview_at === nextInterviewAt &&
          snap.notes === nextNotes
        ) {
          pendingPersistRef.current = null;
          return;
        }
        // Advance snapshot immediately so unmount, job switch, or concurrent saves never double-fire
        savedSnapshotRef.current = {
          jobId: targetJob.id,
          pipeline_stage: nextStage,
          interview_at: nextInterviewAt,
          notes: nextNotes,
        };
        pendingPersistRef.current = null;
        if (mountedRef.current) {
          setSaveState("saving");
        }
      }

      try {
        const updated: JobDetail = {
          ...targetJob,
          pipeline_stage: nextStage,
          interview_at: nextInterviewAt || null,
          notes: nextNotes || null,
        };
        const result = await invoke<CommandResult<void>>("job_update", {
          id: targetJob.id,
          job: updated,
        });
        if (!result.success) {
          if (mountedRef.current && prevJobIdRef.current === targetJob.id) {
            savedSnapshotRef.current = snap;
            setSaveState("idle");
          }
          if (!silent) {
            message.error(commandErrorMessage(result.error, "保存面试进度失败"));
          }
          return;
        }
        if (mountedRef.current && prevJobIdRef.current === targetJob.id) {
          setSaveState("saved");
        }
        onJobUpdatedRef.current?.(updated);
      } catch (error) {
        if (mountedRef.current && prevJobIdRef.current === targetJob.id) {
          savedSnapshotRef.current = snap;
          setSaveState("idle");
        }
        if (!silent) {
          message.error(String(error));
        }
      }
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
      setSaveState("idle");
      savedSnapshotRef.current = {
        jobId: job.id,
        pipeline_stage: job.pipeline_stage ?? null,
        interview_at: (job.interview_at ?? "").trim(),
        notes: (job.notes ?? "").trim(),
      };

      if (pendingToFlush) {
        void persistCrm(true, pendingToFlush);
      }
      return;
    }

    // Same job: reflect external changes (e.g., from Drawer header selector or background refresh)
    if ((job.pipeline_stage ?? null) !== savedSnapshotRef.current.pipeline_stage) {
      setStageDraft(job.pipeline_stage ?? undefined);
      savedSnapshotRef.current = {
        ...savedSnapshotRef.current,
        pipeline_stage: job.pipeline_stage ?? null,
      };
    }
    if (!isDirtyAgainstSnapshot(savedSnapshotRef.current)) {
      const incomingInterview = (job.interview_at ?? "").trim();
      const incomingNotes = (job.notes ?? "").trim();
      if (incomingInterview !== savedSnapshotRef.current.interview_at) {
        const split = splitInterviewDraft(job.interview_at);
        setInterviewDateDraft(split.date);
        setInterviewNoteDraft(split.note);
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          interview_at: incomingInterview,
        };
      }
      if (incomingNotes !== savedSnapshotRef.current.notes) {
        setNotesDraft(job.notes ?? "");
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          notes: incomingNotes,
        };
      }
    }
  }, [isDirtyAgainstSnapshot, job, job.id, job.interview_at, job.notes, job.pipeline_stage, persistCrm]);

  const crmDirty =
    prevJobIdRef.current === job.id &&
    ((stageDraft ?? null) !== savedSnapshotRef.current.pipeline_stage ||
      interviewAtCombined.trim() !== savedSnapshotRef.current.interview_at ||
      notesDraft.trim() !== savedSnapshotRef.current.notes);

  // 600ms debounced auto-save for notes, interview_at, and stage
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
  }, [crmDirty, interviewAtCombined, notesDraft, persistCrm, stageDraft]);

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

  const handleExportIcs = async () => {
    if (!resolvedInterview) return;
    try {
      const status = await exportInterviewIcsFile(job, resolvedInterview.date, resolvedInterview.note);
      if (status === "saved") {
        message.success("已导出日程文件");
      }
    } catch (error: unknown) {
      message.error(error instanceof Error ? error.message : "导出日程文件失败");
    }
  };

  const resolveDelivery = async (delivered: boolean) => {
    try {
      const result = await invoke<CommandResult<JobDetail>>("job51_resolve_delivery", {
        id: job.id,
        delivered,
      });
      if (!result.success || !result.data) {
        message.error(commandErrorMessage(result.error, "更新投递状态失败"));
        return;
      }
      onDeliveryResolved?.(result.data);
    } catch (error) {
      message.error(String(error));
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
              {analysis && !analysis.parse_error ? (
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
              {onBlacklistCompany && job.company_name.trim() && (
                <Popconfirm
                  title={`将「${job.company_name}」加入全局屏蔽公司？`}
                  description="加入后，所有求职方案与平台都会自动跳过该公司的全部岗位。"
                  okText="确认拉黑"
                  cancelText="取消"
                  onConfirm={() => {
                    const result = onBlacklistCompany(job.company_name);
                    if (result === false) {
                      message.warning(
                        "当前配置存在错误，暂无法自动保存公司黑名单，请先前往「求职设置」修正",
                      );
                    } else if (result && typeof result === "object" && !result.ok) {
                      if (result.warning) message.warning(result.warning);
                    } else {
                      message.success(`已将「${job.company_name}」加入全局屏蔽公司`);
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
          {analysis && !analysis.parse_error ? (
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
        </div>
      )}

      {/* ── 面试进度与笔记（支持日期选择、.ics 导出与自动保存） ── */}
      <div className="brief-crm">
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
              placeholder="例如：本周四 14:30 一面（腾讯会议）"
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
        </div>
        <div className="brief-crm-notes">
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
