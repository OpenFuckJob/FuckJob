import type { InterviewRound, JobDetail, JobListItem } from "../types/job-detail";
import { isSafeExternalUrl } from "./external-link";
import { exportTextFile, type ExportTextFileResult } from "./export-file";

export interface ParsedInterviewDateTime {
  date: Date;
  note: string;
}

export interface UpcomingInterview {
  job: JobListItem;
  round?: InterviewRound;
  date: Date;
  rawTime: string;
  note: string;
  roundLabel?: string;
  meetingLink?: string;
  countdown: string;
}

export type AgendaBucket = "today" | "week" | "later";

export interface AgendaInterviewItem {
  key: string;
  job: JobListItem;
  round?: InterviewRound;
  date: Date;
  rawTime: string;
  note: string;
  roundLabel: string;
  meetingLink?: string;
  interviewer?: string;
  countdown: string;
  bucket: AgendaBucket;
}

export interface FindNextInterviewOptions {
  maxDaysMs?: number;
}

export interface BuildInterviewIcsOptions {
  round?: Pick<InterviewRound, "id" | "round_name" | "interviewer" | "meeting_link" | "notes">;
}

const FOURTEEN_DAYS_MS = 14 * 24 * 60 * 60 * 1000;
const ROLLOVER_PAST_WINDOW_MS = 180 * 24 * 60 * 60 * 1000;

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

function buildValidLocalDate(
  year: number,
  month: number,
  day: number,
  hour: number,
  minute: number,
): Date | null {
  if (
    !Number.isInteger(year) ||
    !Number.isInteger(month) ||
    !Number.isInteger(day) ||
    !Number.isInteger(hour) ||
    !Number.isInteger(minute)
  ) {
    return null;
  }
  if (month < 1 || month > 12 || day < 1 || day > 31) return null;
  if (hour < 0 || hour > 23 || minute < 0 || minute > 59) return null;

  const date = new Date(year, month - 1, day, hour, minute, 0, 0);
  if (
    Number.isNaN(date.getTime()) ||
    date.getFullYear() !== year ||
    date.getMonth() !== month - 1 ||
    date.getDate() !== day ||
    date.getHours() !== hour ||
    date.getMinutes() !== minute
  ) {
    return null;
  }
  return date;
}

function applyMeridiem(hour: number, meridiem?: string): number {
  if (!meridiem) return hour;
  if ((meridiem === "下午" || meridiem === "晚上" || meridiem === "晚") && hour >= 1 && hour < 12) {
    return hour + 12;
  }
  if (meridiem === "中午" && hour >= 1 && hour <= 5) {
    return hour + 12;
  }
  return hour;
}

function extractNote(source: string, start: number, end: number): string {
  const before = source.slice(0, start).trim();
  const after = source.slice(end).trim();
  return [before, after].filter(Boolean).join(" ").replace(/\s+/g, " ").trim();
}

export function formatInterviewDateTime(date: Date): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function combineInterviewAt(date: Date | null, note: string): string {
  const trimmedNote = note.trim();
  if (!date || Number.isNaN(date.getTime())) {
    return trimmedNote;
  }
  const formatted = formatInterviewDateTime(date);
  return trimmedNote ? `${formatted} ${trimmedNote}` : formatted;
}

/**
 * Parses common interview date/time strings while preserving trailing/surrounding notes.
 * Supports:
 * - "YYYY-MM-DD HH:mm" / "YYYY/MM/DD HH:mm" (optional seconds)
 * - Relative Chinese dates: "今天 14:30", "明天 14:30", "后天 10:00", "大后天 09:30"
 * - Short dates: "12-05 15:00", "12/05 15:00", "12月5日 14:30", "12月5号 14:30"
 * Never throws; returns null for unparseable free-text.
 */
export function parseInterviewDateTime(
  raw?: string | null,
  now: Date = new Date(),
): ParsedInterviewDateTime | null {
  try {
    if (typeof raw !== "string") return null;
    const text = raw.trim();
    if (!text) return null;

    // 1. Full YYYY-MM-DD HH:mm, YYYY/MM/DD HH:mm, or YYYY年MM月DD日 HH:mm (also accepts ISO T separator)
    const fullMatch =
      /(?<year>\d{4})[-/.年](?<month>\d{1,2})[-/.月](?<day>\d{1,2})[日号]?(?:[T\s]+)(?:(?<meridiem>上午|中午|下午|晚上)\s*)?(?<hour>\d{1,2})[:：](?<minute>\d{2})(?:[:：]\d{2})?/.exec(
        text,
      );
    if (fullMatch?.groups && fullMatch.index !== undefined) {
      const year = Number(fullMatch.groups.year);
      const month = Number(fullMatch.groups.month);
      const day = Number(fullMatch.groups.day);
      const hour = applyMeridiem(Number(fullMatch.groups.hour), fullMatch.groups.meridiem);
      const minute = Number(fullMatch.groups.minute);
      const date = buildValidLocalDate(year, month, day, hour, minute);
      if (!date) return null;
      return {
        date,
        note: extractNote(text, fullMatch.index, fullMatch.index + fullMatch[0].length),
      };
    }

    // 2. Relative Chinese day + time ("今天/明天/后天/大后天 HH:mm")
    const relativeMatch =
      /(?<rel>大后天|今天|今日|明天|明日|后天)\s*(?:(?<meridiem>上午|中午|下午|晚上)\s*)?(?<hour>\d{1,2})[:：](?<minute>\d{2})(?:[:：]\d{2})?/.exec(
        text,
      );
    if (relativeMatch?.groups && relativeMatch.index !== undefined) {
      const offsetMap: Record<string, number> = {
        今天: 0,
        今日: 0,
        明天: 1,
        明日: 1,
        后天: 2,
        大后天: 3,
      };
      const dayOffset = offsetMap[relativeMatch.groups.rel];
      const hour = applyMeridiem(Number(relativeMatch.groups.hour), relativeMatch.groups.meridiem);
      const minute = Number(relativeMatch.groups.minute);
      if (hour < 0 || hour > 23 || minute < 0 || minute > 59) return null;

      const base = new Date(
        now.getFullYear(),
        now.getMonth(),
        now.getDate() + dayOffset,
        hour,
        minute,
        0,
        0,
      );
      if (Number.isNaN(base.getTime())) return null;
      return {
        date: base,
        note: extractNote(text, relativeMatch.index, relativeMatch.index + relativeMatch[0].length),
      };
    }

    // 3. Short Chinese date "12月5日 14:30" / "12月5号 14:30"
    const cnDateMatch =
      /(?<month>\d{1,2})月(?<day>\d{1,2})[日号]?\s*(?:(?<meridiem>上午|中午|下午|晚上)\s*)?(?<hour>\d{1,2})[:：](?<minute>\d{2})(?:[:：]\d{2})?/.exec(
        text,
      );
    if (cnDateMatch?.groups && cnDateMatch.index !== undefined) {
      const month = Number(cnDateMatch.groups.month);
      const day = Number(cnDateMatch.groups.day);
      const hour = applyMeridiem(Number(cnDateMatch.groups.hour), cnDateMatch.groups.meridiem);
      const minute = Number(cnDateMatch.groups.minute);
      let year = now.getFullYear();
      let date = buildValidLocalDate(year, month, day, hour, minute);
      if (!date) return null;
      if (date.getTime() < now.getTime() - ROLLOVER_PAST_WINDOW_MS) {
        year += 1;
        date = buildValidLocalDate(year, month, day, hour, minute);
        if (!date) return null;
      }
      return {
        date,
        note: extractNote(text, cnDateMatch.index, cnDateMatch.index + cnDateMatch[0].length),
      };
    }

    // 4. Short numeric month-day "12-05 15:00" / "12/05 15:00"
    const shortNumericMatch =
      /(?<!\d)(?<month>\d{1,2})[-/](?<day>\d{1,2})\s+(?:(?<meridiem>上午|中午|下午|晚上)\s*)?(?<hour>\d{1,2})[:：](?<minute>\d{2})(?:[:：]\d{2})?/.exec(
        text,
      );
    if (shortNumericMatch?.groups && shortNumericMatch.index !== undefined) {
      const month = Number(shortNumericMatch.groups.month);
      const day = Number(shortNumericMatch.groups.day);
      const hour = applyMeridiem(Number(shortNumericMatch.groups.hour), shortNumericMatch.groups.meridiem);
      const minute = Number(shortNumericMatch.groups.minute);
      let year = now.getFullYear();
      let date = buildValidLocalDate(year, month, day, hour, minute);
      if (!date) return null;
      if (date.getTime() < now.getTime() - ROLLOVER_PAST_WINDOW_MS) {
        year += 1;
        date = buildValidLocalDate(year, month, day, hour, minute);
        if (!date) return null;
      }
      return {
        date,
        note: extractNote(
          text,
          shortNumericMatch.index,
          shortNumericMatch.index + shortNumericMatch[0].length,
        ),
      };
    }

    return null;
  } catch {
    return null;
  }
}

/**
 * Formats a concise Chinese countdown string for an interview time.
 * Examples: "30 分钟后", "2 小时后", "明天 14:30", "3 天后".
 */
export function formatInterviewCountdown(date: Date, now: Date = new Date()): string {
  const diffMs = date.getTime() - now.getTime();
  if (diffMs <= 0) {
    return diffMs > -60 * 60 * 1000 ? "进行中" : "已过时间";
  }

  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const targetStart = new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  const dayDiff = Math.round((targetStart - todayStart) / 86_400_000);

  if (dayDiff === 0) {
    const minutes = Math.max(1, Math.round(diffMs / 60_000));
    if (minutes < 60) {
      return `${minutes} 分钟后`;
    }
    const hours = Math.max(1, Math.round(diffMs / 3_600_000));
    return `${hours} 小时后`;
  }

  if (dayDiff === 1) {
    return `明天 ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
  }

  return `${dayDiff} 天后`;
}

interface InterviewCandidate {
  job: JobListItem;
  round?: InterviewRound;
  date: Date;
  rawTime: string;
  note: string;
  roundLabel?: string;
  meetingLink?: string;
}

/**
 * Finds the soonest future interview for a single job, evaluating both `job.interview_at`
 * and active `job.interview_rounds[]` (`outcome !== "passed" && outcome !== "rejected"`).
 */
export function findNextInterviewForJob(
  job: JobListItem,
  now: Date = new Date(),
  options?: FindNextInterviewOptions,
): UpcomingInterview | null {
  const stage = job.effective_stage ?? job.pipeline_stage;
  if (stage === "rejected" || stage === "archived") return null;
  if (!stage && job.communication_status === "rejected") return null;

  const nowMs = now.getTime();
  const maxDaysMs = options?.maxDaysMs ?? FOURTEEN_DAYS_MS;
  const maxMs = Number.isFinite(maxDaysMs) ? nowMs + maxDaysMs : Infinity;

  const candidates: InterviewCandidate[] = [];
  const activeTimestamps = new Set<number>();
  const inactiveTimestamps = new Set<number>();

  for (const round of job.interview_rounds ?? []) {
    const outcome = (round.outcome ?? "scheduled").trim().toLowerCase();
    const isInactive = outcome === "passed" || outcome === "rejected";
    const parsedRound = parseInterviewDateTime(round.scheduled_at, now);
    if (!parsedRound) continue;

    const ms = parsedRound.date.getTime();
    if (isInactive) {
      inactiveTimestamps.add(ms);
      continue;
    }

    if (ms <= nowMs || ms > maxMs) continue;
    activeTimestamps.add(ms);

    const roundLabel = round.round_name?.trim() || undefined;
    const rawLink = round.meeting_link?.trim() || "";
    const meetingLink = rawLink && isSafeExternalUrl(rawLink) ? rawLink : undefined;
    const note =
      parsedRound.note ||
      (round.interviewer?.trim() ? `面试官 ${round.interviewer.trim()}` : "");

    candidates.push({
      job,
      round,
      date: parsedRound.date,
      rawTime: (round.scheduled_at ?? "").trim(),
      note,
      roundLabel,
      meetingLink,
    });
  }

  const parsedAt = parseInterviewDateTime(job.interview_at, now);
  if (parsedAt) {
    const ms = parsedAt.date.getTime();
    const isSuperseded = inactiveTimestamps.has(ms) && !activeTimestamps.has(ms);
    if (!isSuperseded && ms > nowMs && ms <= maxMs) {
      candidates.push({
        job,
        date: parsedAt.date,
        rawTime: (job.interview_at ?? "").trim(),
        note: parsedAt.note,
      });
    }
  }

  if (candidates.length === 0) return null;

  let best = candidates[0];
  for (let i = 1; i < candidates.length; i += 1) {
    const candidate = candidates[i];
    const candidateMs = candidate.date.getTime();
    const bestMs = best.date.getTime();
    if (candidateMs < bestMs) {
      best = candidate;
    } else if (candidateMs === bestMs) {
      if (candidate.round && !best.round) {
        best = candidate;
      } else if (candidate.round && best.round && candidate.meetingLink && !best.meetingLink) {
        best = candidate;
      }
    }
  }

  return {
    job: best.job,
    round: best.round,
    date: best.date,
    rawTime: best.rawTime,
    note: best.note,
    roundLabel: best.roundLabel,
    meetingLink: best.meetingLink,
    countdown: formatInterviewCountdown(best.date, now),
  };
}

/**
 * Finds the soonest future interview across jobs (defaults to next 14 days unless `options.maxDaysMs` is overridden), ignoring rejected/archived jobs.
 */
export function findNextUpcomingInterview(
  jobs: JobListItem[],
  now: Date = new Date(),
  options?: FindNextInterviewOptions,
): UpcomingInterview | null {
  let best: UpcomingInterview | null = null;

  for (const job of jobs) {
    const candidate = findNextInterviewForJob(job, now, options);
    if (!candidate) continue;
    if (!best || candidate.date.getTime() < best.date.getTime()) {
      best = candidate;
    }
  }

  return best;
}

const AGENDA_LOOKBACK_MS = 30 * 60 * 1000;

function resolveAgendaBucket(date: Date, now: Date): AgendaBucket {
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const targetStart = new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  const dayDiff = Math.round((targetStart - todayStart) / 86_400_000);
  if (dayDiff <= 0) return "today";
  if (dayDiff <= 7) return "week";
  return "later";
}

/**
 * Collects all active/upcoming interviews across all non-rejected, non-archived jobs
 * (including sessions that started within the last 30 minutes), sorted chronologically
 * and deduplicated by `key`.
 */
export function collectAllUpcomingInterviews(
  jobs: JobListItem[],
  now: Date = new Date(),
): AgendaInterviewItem[] {
  const minMs = now.getTime() - AGENDA_LOOKBACK_MS;
  const deduped = new Map<string, AgendaInterviewItem>();

  for (const job of jobs) {
    const stage = job.effective_stage ?? job.pipeline_stage;
    if (stage === "rejected" || stage === "archived") continue;
    if (!stage && job.communication_status === "rejected") continue;

    let hasParseableActiveRound = false;
    const inactiveTimestamps = new Set<number>();

    for (const round of job.interview_rounds ?? []) {
      const outcome = (round.outcome ?? "scheduled").trim().toLowerCase();
      const isInactive = outcome === "passed" || outcome === "rejected";
      const parsedRound = parseInterviewDateTime(round.scheduled_at, now);
      if (!parsedRound) continue;

      const ms = parsedRound.date.getTime();
      if (isInactive) {
        inactiveTimestamps.add(ms);
        continue;
      }

      hasParseableActiveRound = true;
      if (ms < minMs) continue;

      const roundLabel = round.round_name?.trim() || "面试";
      const interviewer = round.interviewer?.trim() || undefined;
      const rawLink = round.meeting_link?.trim() || "";
      const meetingLink = rawLink && isSafeExternalUrl(rawLink) ? rawLink : undefined;
      const key = `${job.id}:${round.id}:${ms}`;

      if (!deduped.has(key)) {
        deduped.set(key, {
          key,
          job,
          round,
          date: parsedRound.date,
          rawTime: (round.scheduled_at ?? "").trim(),
          note: parsedRound.note,
          roundLabel,
          meetingLink,
          interviewer,
          countdown: formatInterviewCountdown(parsedRound.date, now),
          bucket: resolveAgendaBucket(parsedRound.date, now),
        });
      }
    }

    if (!hasParseableActiveRound) {
      const parsedAt = parseInterviewDateTime(job.interview_at, now);
      if (parsedAt) {
        const ms = parsedAt.date.getTime();
        if (ms >= minMs && !inactiveTimestamps.has(ms)) {
          const key = `${job.id}:legacy:${ms}`;
          if (!deduped.has(key)) {
            deduped.set(key, {
              key,
              job,
              date: parsedAt.date,
              rawTime: (job.interview_at ?? "").trim(),
              note: parsedAt.note,
              roundLabel: "面试",
              countdown: formatInterviewCountdown(parsedAt.date, now),
              bucket: resolveAgendaBucket(parsedAt.date, now),
            });
          }
        }
      }
    }
  }

  return Array.from(deduped.values()).sort(
    (a, b) => a.date.getTime() - b.date.getTime() || a.key.localeCompare(b.key),
  );
}

/**
 * Detects pairs of agenda interviews whose start times are strictly closer than
 * `bufferMinutes` (default 60 minutes). Returns a map from item `key` to colliding items.
 */
export function detectAgendaConflicts(
  items: AgendaInterviewItem[],
  bufferMinutes = 60,
): Map<string, AgendaInterviewItem[]> {
  const bufferMs = Math.max(0, bufferMinutes) * 60_000;
  const conflicts = new Map<string, AgendaInterviewItem[]>();
  if (bufferMs <= 0 || items.length < 2) return conflicts;

  for (let i = 0; i < items.length; i += 1) {
    const a = items[i];
    const aMs = a.date.getTime();
    for (let j = i + 1; j < items.length; j += 1) {
      const b = items[j];
      if (a.key === b.key) continue;
      if (Math.abs(aMs - b.date.getTime()) < bufferMs) {
        const listA = conflicts.get(a.key);
        if (listA) {
          listA.push(b);
        } else {
          conflicts.set(a.key, [b]);
        }
        const listB = conflicts.get(b.key);
        if (listB) {
          listB.push(a);
        } else {
          conflicts.set(b.key, [a]);
        }
      }
    }
  }

  return conflicts;
}

function formatIcsUtc(date: Date): string {
  return (
    `${date.getUTCFullYear()}` +
    `${pad2(date.getUTCMonth() + 1)}` +
    `${pad2(date.getUTCDate())}T` +
    `${pad2(date.getUTCHours())}` +
    `${pad2(date.getUTCMinutes())}` +
    `${pad2(date.getUTCSeconds())}Z`
  );
}

function escapeIcsText(value: string): string {
  return value
    .replace(/\\/g, "\\\\")
    .replace(/\r\n|\r|\n/g, "\\n")
    .replace(/;/g, "\\;")
    .replace(/,/g, "\\,");
}

function buildJdExcerpt(detail?: string | null, maxLen = 240): string {
  if (!detail) return "";
  const compact = detail.replace(/\s+/g, " ").trim();
  if (!compact) return "";
  return compact.length > maxLen ? `${compact.slice(0, maxLen).trim()}…` : compact;
}

function buildInterviewEventLines(
  job: Pick<JobDetail, "id" | "company_name" | "title" | "salary" | "location" | "source_url" | "detail">,
  startDate: Date,
  note?: string,
  dtStamp: Date = new Date(),
  options?: BuildInterviewIcsOptions,
): string[] {
  const endDate = new Date(startDate.getTime() + 60 * 60 * 1000);
  const company = job.company_name.trim() || "目标公司";
  const title = job.title.trim() || "目标岗位";
  const round = options?.round;
  const roundName = round?.round_name?.trim() || "";
  const interviewer = round?.interviewer?.trim() || "";
  const rawMeetingLink = round?.meeting_link?.trim() || "";
  const meetingLink =
    rawMeetingLink && isSafeExternalUrl(rawMeetingLink) ? rawMeetingLink : "";
  const roundNotes = round?.notes?.trim() || "";

  const uidBase = job.id.replace(/[^a-zA-Z0-9._-]/g, "-") || "interview";
  const roundUidSegment = round?.id?.trim()
    ? `-${sanitizeFileSegment(round.id, "round")}`
    : "";
  const uid = `${uidBase}${roundUidSegment}-${startDate.getTime()}@offerflow.local`;

  const descriptionParts: string[] = [];
  if (roundName) {
    descriptionParts.push(`轮次：${roundName}`);
  }
  if (interviewer) {
    descriptionParts.push(`面试官：${interviewer}`);
  }
  if (meetingLink) {
    descriptionParts.push(`会议链接：${meetingLink}`);
  }
  if (roundNotes) {
    descriptionParts.push(`轮次备注：${roundNotes}`);
  }
  if (note?.trim()) {
    descriptionParts.push(`面试备注：${note.trim()}`);
  }
  descriptionParts.push(`岗位：${company} - ${title}`);
  if (job.salary?.trim()) {
    descriptionParts.push(`薪资：${job.salary.trim()}`);
  }
  if (job.location?.trim()) {
    descriptionParts.push(`地点：${job.location.trim()}`);
  }
  if (job.source_url?.trim()) {
    descriptionParts.push(`原链接：${job.source_url.trim()}`);
  }
  const excerpt = buildJdExcerpt(job.detail);
  if (excerpt) {
    descriptionParts.push(`岗位摘要：${excerpt}`);
  }

  const summaryText = `面试 · ${company} - ${title}${roundName ? ` · ${roundName}` : ""}`;
  const locationText = [job.location?.trim(), meetingLink].filter(Boolean).join(" · ");
  const eventUrl = meetingLink || job.source_url?.trim() || "";

  const lines: string[] = [
    "BEGIN:VEVENT",
    `UID:${uid}`,
    `DTSTAMP:${formatIcsUtc(dtStamp)}`,
    `DTSTART:${formatIcsUtc(startDate)}`,
    `DTEND:${formatIcsUtc(endDate)}`,
    `SUMMARY:${escapeIcsText(summaryText)}`,
    `DESCRIPTION:${escapeIcsText(descriptionParts.join("\n"))}`,
  ];

  if (locationText) {
    lines.push(`LOCATION:${escapeIcsText(locationText)}`);
  }
  if (eventUrl) {
    lines.push(`URL:${eventUrl}`);
  }

  lines.push(
    "BEGIN:VALARM",
    "TRIGGER:-PT30M",
    "ACTION:DISPLAY",
    `DESCRIPTION:${escapeIcsText(`面试提醒 · ${company} - ${title}${roundName ? ` · ${roundName}` : ""}`)}`,
    "END:VALARM",
    "END:VEVENT",
  );

  return lines;
}

/**
 * Builds an RFC 5545 compliant VCALENDAR / VEVENT string with CRLF endings,
 * 60-minute duration, and a 30-minute VALARM reminder.
 */
export function buildInterviewIcs(
  job: Pick<JobDetail, "id" | "company_name" | "title" | "salary" | "location" | "source_url" | "detail">,
  startDate: Date,
  note?: string,
  dtStamp: Date = new Date(),
  options?: BuildInterviewIcsOptions,
): string {
  const lines: string[] = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//OfferFlow//Interview Calendar//ZH",
    "CALSCALE:GREGORIAN",
    "METHOD:PUBLISH",
    ...buildInterviewEventLines(job, startDate, note, dtStamp, options),
    "END:VCALENDAR",
  ];

  return `${lines.join("\r\n")}\r\n`;
}

/**
 * Builds a single RFC 5545 VCALENDAR containing one VEVENT per agenda interview item.
 */
export function buildBatchInterviewsIcs(
  items: AgendaInterviewItem[],
  now: Date = new Date(),
): string {
  const lines: string[] = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//OfferFlow//Interview Calendar//ZH",
    "CALSCALE:GREGORIAN",
    "METHOD:PUBLISH",
  ];

  for (const item of items) {
    lines.push(
      ...buildInterviewEventLines(item.job, item.date, item.note || undefined, now, {
        round: item.round,
      }),
    );
  }

  lines.push("END:VCALENDAR");
  return `${lines.join("\r\n")}\r\n`;
}

function sanitizeFileSegment(value: string, fallback: string): string {
  const cleaned = value
    .trim()
    .replace(/[/\\:*?"<>|\s]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  return cleaned.slice(0, 32) || fallback;
}

/**
 * Exports an `.ics` calendar file via native Tauri Save dialog (or Blob download in web/test runtimes).
 */
export async function exportInterviewIcsFile(
  job: Pick<JobDetail, "id" | "company_name" | "title" | "salary" | "location" | "source_url" | "detail">,
  startDate: Date,
  note?: string,
  options?: BuildInterviewIcsOptions,
): Promise<ExportTextFileResult> {
  const icsContent = buildInterviewIcs(job, startDate, note, new Date(), options);
  const companySegment = sanitizeFileSegment(job.company_name, "公司");
  const titleSegment = sanitizeFileSegment(job.title, "岗位");
  const roundName = options?.round?.round_name?.trim() || "";
  const roundSegment = roundName ? `-${sanitizeFileSegment(roundName, "轮次")}` : "";
  const filename = `面试-${companySegment}-${titleSegment}${roundSegment}.ics`;

  return exportTextFile({
    defaultFilename: filename,
    content: icsContent,
    mimeType: "text/calendar;charset=utf-8",
    filters: [{ name: "日历文件", extensions: ["ics"] }],
  });
}

export const downloadIcsFile = exportInterviewIcsFile;

/**
 * Exports all given agenda interviews into a single multi-VEVENT `.ics` calendar file.
 */
export async function exportBatchInterviewsIcsFile(
  items: AgendaInterviewItem[],
  now: Date = new Date(),
): Promise<ExportTextFileResult> {
  const icsContent = buildBatchInterviewsIcs(items, now);
  const dateStamp = `${now.getFullYear()}-${pad2(now.getMonth() + 1)}-${pad2(now.getDate())}`;
  const filename = `OfferFlow-面试日程-${dateStamp}.ics`;

  return exportTextFile({
    defaultFilename: filename,
    content: icsContent,
    mimeType: "text/calendar;charset=utf-8",
    filters: [{ name: "日历文件", extensions: ["ics"] }],
  });
}
