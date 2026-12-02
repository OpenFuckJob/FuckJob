import type { JobDetail, JobListItem, JobPipelineStage } from "../types/job-detail";

export type FollowUpStyle =
  | "highlight"
  | "gentle_ping"
  | "confirm_interview"
  | "polite_decline";

export interface FollowUpStyleOption {
  key: FollowUpStyle;
  label: string;
  buildDraft: (job: Pick<JobDetail, "company_name" | "title" | "interview_at">) => string;
}

const HOUR_MS = 3_600_000;

function resolveStageForSilence(job: JobListItem): JobPipelineStage {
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

function parseTimestampMs(raw?: string | null): number | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;

  // Support local "YYYY-MM-DD HH:mm:ss" across browsers & JS runtimes
  const normalized = /^\d{4}-\d{2}-\d{2}\s+\d{2}:\d{2}/.test(trimmed)
    ? trimmed.replace(/\s+/, "T")
    : trimmed;

  const parsed = Date.parse(normalized);
  return Number.isFinite(parsed) ? parsed : null;
}

/**
 * Computes elapsed hours since the last outgoing touchpoint for jobs awaiting HR reply.
 * Returns null if the job has already received a reply, has unread messages,
 * or is no longer in pending/applied awaiting state.
 */
export function getSilentHours(job: JobListItem, nowMs: number = Date.now()): number | null {
  const stage = resolveStageForSilence(job);
  if (stage !== "applied" && stage !== "pending") {
    return null;
  }
  if (
    job.is_reply ||
    job.communication_status === "replied" ||
    job.communication_status === "interview_invited" ||
    job.communication_status === "rejected"
  ) {
    return null;
  }
  if ((job.unread_count ?? 0) > 0) {
    return null;
  }
  if (job.latest_message_received === true) {
    return null;
  }

  const refMs =
    typeof job.latest_message_at === "number" &&
    Number.isFinite(job.latest_message_at) &&
    job.latest_message_at > 0
      ? job.latest_message_at
      : parseTimestampMs(job.created_at);

  if (refMs === null) {
    return null;
  }

  return Math.max(0, (nowMs - refMs) / HOUR_MS);
}

/**
 * Returns true if the job is awaiting HR reply and has been silent for at least `thresholdHours`.
 */
export function isSilentFollowUpCandidate(
  job: JobListItem,
  thresholdHours = 48,
  nowMs: number = Date.now(),
): boolean {
  const silentHours = getSilentHours(job, nowMs);
  return silentHours !== null && silentHours >= thresholdHours;
}

export function formatSilentDuration(hours: number): string {
  if (hours >= 48) {
    return `沉默 ${Math.floor(hours / 24)} 天`;
  }
  return `沉默 ${Math.floor(hours)}h`;
}

function safeCompany(job: Pick<JobDetail, "company_name">): string {
  return job.company_name.trim() || "贵司";
}

function safeTitle(job: Pick<JobDetail, "title">): string {
  return job.title.trim() || "该岗位";
}

/**
 * Four strictly manual follow-up draft templates (copy + open original page only; zero auto-send).
 */
export const FOLLOW_UP_STYLES: ReadonlyArray<FollowUpStyleOption> = [
  {
    key: "highlight",
    label: "补充亮点",
    buildDraft: (job) =>
      `您好，此前投递了${safeCompany(job)}的「${safeTitle(job)}」岗位。补充一点我与该岗位高度契合的项目经验：此前主导过核心业务模块落地并有明确可量化产出，能较快上手团队工作。如方便，欢迎随时查看简历或进一步沟通。`,
  },
  {
    key: "gentle_ping",
    label: "礼貌跟进",
    buildDraft: (job) =>
      `您好，打扰一下。此前投递了${safeCompany(job)}的「${safeTitle(job)}」岗位，很认可贵司的业务方向。想礼貌跟进一下目前的简历筛选进度，如需要补充作品集或项目细节，我可以随时发给您。`,
  },
  {
    key: "confirm_interview",
    label: "确认面试",
    buildDraft: (job) => {
      const timeHint = job.interview_at?.trim()
        ? `（目前记录的时间为 ${job.interview_at.trim()}）`
        : "";
      return `您好，感谢${safeCompany(job)}给予「${safeTitle(job)}」岗位的面试机会。想与您确认一下具体的面试时间、形式及会议链接${timeHint}，我会提前做好准备，期待与面试官交流。`;
    },
  },
  {
    key: "polite_decline",
    label: "礼貌婉拒",
    buildDraft: (job) =>
      `您好，非常感谢${safeCompany(job)}对我的关注以及针对「${safeTitle(job)}」岗位的沟通。结合个人目前的职业规划，暂时不便继续推进该岗位流程，给您带来不便敬请谅解，祝贵司招聘顺利。`,
  },
];

export function buildLocalFollowUpDraft(
  style: FollowUpStyle,
  job: Pick<JobDetail, "company_name" | "title" | "interview_at">,
): string {
  const found = FOLLOW_UP_STYLES.find((item) => item.key === style) ?? FOLLOW_UP_STYLES[0];
  return found.buildDraft(job);
}
