import type { JobDetail, JobListItem } from "../types/job-detail";

export interface ParsedInterviewDateTime {
  date: Date;
  note: string;
}

export interface UpcomingInterview {
  job: JobListItem;
  date: Date;
  note: string;
  countdown: string;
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

    // 1. Full YYYY-MM-DD HH:mm or YYYY/MM/DD HH:mm (also accepts ISO T separator)
    const fullMatch =
      /(?<year>\d{4})[-/.](?<month>\d{1,2})[-/.](?<day>\d{1,2})(?:[T\s]+)(?:(?<meridiem>上午|中午|下午|晚上)\s*)?(?<hour>\d{1,2})[:：](?<minute>\d{2})(?:[:：]\d{2})?/.exec(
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

/**
 * Finds the soonest future interview within the next 14 days, ignoring rejected/archived jobs.
 */
export function findNextUpcomingInterview(
  jobs: JobListItem[],
  now: Date = new Date(),
): UpcomingInterview | null {
  const nowMs = now.getTime();
  const maxMs = nowMs + FOURTEEN_DAYS_MS;

  let best: { job: JobListItem; date: Date; note: string } | null = null;

  for (const job of jobs) {
    const stage = job.effective_stage ?? job.pipeline_stage;
    if (stage === "rejected" || stage === "archived") continue;
    if (!stage && job.communication_status === "rejected") continue;

    const parsed = parseInterviewDateTime(job.interview_at, now);
    if (!parsed) continue;

    const ms = parsed.date.getTime();
    if (ms <= nowMs || ms > maxMs) continue;

    if (!best || ms < best.date.getTime()) {
      best = { job, date: parsed.date, note: parsed.note };
    }
  }

  if (!best) return null;

  return {
    job: best.job,
    date: best.date,
    note: best.note,
    countdown: formatInterviewCountdown(best.date, now),
  };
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

/**
 * Builds an RFC 5545 compliant VCALENDAR / VEVENT string with CRLF endings,
 * 60-minute duration, and a 30-minute VALARM reminder.
 */
export function buildInterviewIcs(
  job: Pick<JobDetail, "id" | "company_name" | "title" | "salary" | "location" | "source_url" | "detail">,
  startDate: Date,
  note?: string,
  dtStamp: Date = new Date(),
): string {
  const endDate = new Date(startDate.getTime() + 60 * 60 * 1000);
  const company = job.company_name.trim() || "目标公司";
  const title = job.title.trim() || "目标岗位";
  const uidBase = job.id.replace(/[^a-zA-Z0-9._-]/g, "-") || "interview";
  const uid = `${uidBase}-${startDate.getTime()}@offerflow.local`;

  const descriptionParts: string[] = [];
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

  const lines: string[] = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//OfferFlow//Interview Calendar//ZH",
    "CALSCALE:GREGORIAN",
    "METHOD:PUBLISH",
    "BEGIN:VEVENT",
    `UID:${uid}`,
    `DTSTAMP:${formatIcsUtc(dtStamp)}`,
    `DTSTART:${formatIcsUtc(startDate)}`,
    `DTEND:${formatIcsUtc(endDate)}`,
    `SUMMARY:${escapeIcsText(`面试 · ${company} - ${title}`)}`,
    `DESCRIPTION:${escapeIcsText(descriptionParts.join("\n"))}`,
  ];

  if (job.location?.trim()) {
    lines.push(`LOCATION:${escapeIcsText(job.location.trim())}`);
  }
  if (job.source_url?.trim()) {
    lines.push(`URL:${job.source_url.trim()}`);
  }

  lines.push(
    "BEGIN:VALARM",
    "TRIGGER:-PT30M",
    "ACTION:DISPLAY",
    `DESCRIPTION:${escapeIcsText(`面试提醒 · ${company} - ${title}`)}`,
    "END:VALARM",
    "END:VEVENT",
    "END:VCALENDAR",
  );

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
 * Triggers a clean browser download of an `.ics` calendar file with zero backend dependencies.
 */
export async function exportInterviewIcsFile(
  job: Pick<JobDetail, "id" | "company_name" | "title" | "salary" | "location" | "source_url" | "detail">,
  startDate: Date,
  note?: string,
): Promise<boolean> {
  if (
    typeof document === "undefined" ||
    typeof Blob === "undefined" ||
    typeof URL === "undefined" ||
    typeof URL.createObjectURL !== "function"
  ) {
    return false;
  }

  try {
    const icsContent = buildInterviewIcs(job, startDate, note);
    const blob = new Blob([icsContent], { type: "text/calendar;charset=utf-8" });
    const objectUrl = URL.createObjectURL(blob);
    const companySegment = sanitizeFileSegment(job.company_name, "公司");
    const titleSegment = sanitizeFileSegment(job.title, "岗位");
    const filename = `面试-${companySegment}-${titleSegment}.ics`;

    const anchor = document.createElement("a");
    anchor.href = objectUrl;
    anchor.download = filename;
    anchor.style.display = "none";
    document.body.appendChild(anchor);
    anchor.click();
    document.body.removeChild(anchor);

    if (typeof URL.revokeObjectURL === "function") {
      setTimeout(() => URL.revokeObjectURL(objectUrl), 1000);
    }
    return true;
  } catch {
    return false;
  }
}
