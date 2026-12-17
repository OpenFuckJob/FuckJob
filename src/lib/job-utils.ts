import type {
  JobDetail,
  JobListItem,
  JobPipelineStage,
  JobPlatform,
} from "../types/job-detail";

export interface PlatformBadgeMeta {
  label: string;
  color: string;
}

/**
 * Resolves the effective pipeline stage for a job item, prioritizing explicit
 * backend/CRM stage fields and falling back to communication signals.
 */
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

/**
 * Normalizes a raw platform identifier into a canonical `JobPlatform`, returning
 * `null` when the value does not match any known platform.
 */
export function tryNormalizeJobPlatform(platform?: string | null): JobPlatform | null {
  const normalized = (platform ?? "").trim().toLowerCase();
  if (normalized === "51job" || normalized === "job51") return "51job";
  if (normalized === "liepin") return "liepin";
  if (normalized === "boss") return "boss";
  return null;
}

/**
 * Checks whether a raw platform string (e.g. `"job51"` or `"51job"`) represents
 * the same canonical platform as `target`. Unknown values return `false`.
 */
export function isSameJobPlatform(
  platform: string | undefined | null,
  target: JobPlatform,
): boolean {
  return tryNormalizeJobPlatform(platform) === target;
}

/**
 * Normalizes platform metadata or a prefixed job ID (`51job:...`, `liepin:...`)
 * into a canonical `JobPlatform`, defaulting to `"boss"`.
 */
export function normalizeJobPlatform(
  platform?: string | null,
  jobId?: string | null,
): JobPlatform {
  const normalized = (platform ?? "").trim().toLowerCase();
  const id = (jobId ?? "").trim().toLowerCase();
  if (
    normalized === "51job" ||
    normalized === "job51" ||
    id.startsWith("51job:") ||
    id.startsWith("job51:")
  ) {
    return "51job";
  }
  if (normalized === "liepin" || id.startsWith("liepin:")) {
    return "liepin";
  }
  return "boss";
}

/**
 * Resolves the canonical platform for a job record using its `platform` field and `id` prefix.
 */
export function getJobPlatform(job: Pick<JobDetail, "id" | "platform">): JobPlatform {
  return normalizeJobPlatform(job.platform, job.id);
}

/**
 * Returns the compact display label for a platform (`BOSS` / `猎聘` / `51job`).
 */
export function formatPlatformShortLabel(
  platform?: string | null,
  jobId?: string | null,
): string {
  const canonical = normalizeJobPlatform(platform, jobId);
  if (canonical === "51job") return "51job";
  if (canonical === "liepin") return "猎聘";
  return "BOSS";
}

/**
 * Returns the AntD Tag color and compact label for a platform.
 */
export function formatPlatformBadge(
  platform?: string | null,
  jobId?: string | null,
): PlatformBadgeMeta {
  const canonical = normalizeJobPlatform(platform, jobId);
  if (canonical === "51job") {
    return { label: "51job", color: "orange" };
  }
  if (canonical === "liepin") {
    return { label: "猎聘", color: "purple" };
  }
  return { label: "BOSS", color: "green" };
}

/**
 * Sanitizes a single user-facing segment for exported filenames (`.md`, `.ics`, etc.)
 * by stripping filesystem-reserved characters and whitespace, collapsing dashes, and truncating.
 */
export function sanitizeExportFilenameSegment(
  value: string | undefined | null,
  fallback: string,
  maxLength = 32,
): string {
  const cleaned = (value ?? "")
    .trim()
    .replace(/[/\\:*?"<>|\s]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  return cleaned.slice(0, maxLength) || fallback;
}

/**
 * Builds the default filename for an exported weekly job-search review report.
 */
export function buildWeeklyReviewFilename(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `offerflow-weekly-review-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}.md`;
}
