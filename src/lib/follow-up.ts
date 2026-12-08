import type { JobDetail, JobListItem, JobPipelineStage } from "../types/job-detail";

export type FollowUpStyle =
  | "highlight"
  | "gentle_ping"
  | "confirm_interview"
  | "polite_decline";

export type FollowUpDraftJob = Pick<JobDetail, "company_name" | "title" | "interview_at"> & {
  hr_read?: boolean;
};

export interface FollowUpStyleOption {
  key: FollowUpStyle;
  label: string;
  buildDraft: (job: FollowUpDraftJob) => string;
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
      job.hr_read
        ? `您好，看到您此前已查看关于${safeCompany(job)}「${safeTitle(job)}」岗位的消息。补充一点我与该岗位高度契合的项目经验：此前主导过核心业务模块落地并有明确可量化产出，能较快上手团队工作。如方便，随时可以发您更具体的项目细节参考。`
        : `您好，此前投递了${safeCompany(job)}的「${safeTitle(job)}」岗位。补充一点我与该岗位高度契合的项目经验：此前主导过核心业务模块落地并有明确可量化产出，能较快上手团队工作。如方便，欢迎随时查看简历或进一步沟通。`,
  },
  {
    key: "gentle_ping",
    label: "礼貌跟进",
    buildDraft: (job) =>
      job.hr_read
        ? `您好，看到您已查看此前关于${safeCompany(job)}「${safeTitle(job)}」岗位的消息。不知目前是否还需要补充作品集或项目细节？我很认可贵司的业务方向，如有需要随时发您参考。`
        : `您好，打扰一下。此前投递了${safeCompany(job)}的「${safeTitle(job)}」岗位，很认可贵司的业务方向。想礼貌跟进一下目前的简历筛选进度，如需要补充作品集或项目细节，我可以随时发给您。`,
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
  job: FollowUpDraftJob,
): string {
  const found = FOLLOW_UP_STYLES.find((item) => item.key === style) ?? FOLLOW_UP_STYLES[0];
  return found.buildDraft(job);
}

export type FollowUpDraftSource = "ai" | "template";

export type DraftFollowUpPayload =
  | string
  | {
      text?: string;
      draft?: string;
      message?: string;
      source?: string;
      used_llm?: boolean;
    };

/**
 * Mirrors Rust `render_followup_fallback` so the UI can distinguish a backend static
 * fallback string from a genuinely LLM-generated draft when `draft_followup_result` or
 * `draft_followup_message` returns a plain string.
 */
export function buildBackendFallbackDraft(
  style: FollowUpStyle,
  job: FollowUpDraftJob,
): string {
  const company = safeCompany(job);
  const title = safeTitle(job);
  switch (style) {
    case "highlight":
      if (job.hr_read) {
        return `您好，看到您已查看此前关于 ${company} ${title} 岗位的消息，补充一点我与该岗位最契合的实战经验：过往在核心业务落地与系统交付上有明确产出，能够较快上手推进工作。如您方便，随时可以发一份针对该岗位的项目重点供您参考。`;
      }
      return `您好，再次沟通 ${company} 的 ${title} 岗位。结合 JD 的核心要求，我过往在相关业务落地与核心系统交付上积累了较多实战经验，能够较快上手推进工作。如您方便，随时可以补充一份贴合该岗位的项目重点供您参考。`;
    case "confirm_interview": {
      const interviewAt = job.interview_at?.trim();
      if (interviewAt) {
        return `您好，感谢 ${company} 提供 ${title} 岗位的面试机会。确认我这边按 ${interviewAt} 准时参加，如有会议链接或需要提前准备的资料，麻烦随时同步我，谢谢！`;
      }
      return `您好，感谢 ${company} 安排 ${title} 岗位的面试机会。请问您这边方便约在哪个时间段？我工作日白天均可配合，时间确定后我会提前做好准备。`;
    }
    case "polite_decline":
      return `您好，非常感谢您对我的认可以及就 ${company} ${title} 岗位进行的沟通。综合目前的职业规划与时间安排，本次暂不继续推进该岗位，抱歉占用您的时间，祝您早日找到合适人选。`;
    default:
      if (job.hr_read) {
        return `您好，看到您此前已查看关于 ${company} ${title} 岗位的消息。不知目前是否还需要补充简历细节或项目案例？我对该方向很感兴趣，如有需要随时发您参考。`;
      }
      return `您好，此前投递并沟通了 ${company} 的 ${title} 岗位，想礼貌确认一下目前的招聘进度。我对该方向很感兴趣，如果近期方便的话期待与您进一步交流。`;
  }
}

function normalizeDraftText(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/**
 * Resolves both structured (`{ text/draft, source/used_llm }`) and legacy plain-string
 * payloads from `draft_followup_result` / `draft_followup_message`, reporting truthfully
 * whether AI or local template produced the draft.
 */
export function resolveFollowUpDraftPayload(
  payload: DraftFollowUpPayload | null | undefined,
  style: FollowUpStyle,
  job: FollowUpDraftJob,
): { text: string; source: FollowUpDraftSource } {
  if (payload && typeof payload === "object") {
    const text = (payload.text ?? payload.draft ?? payload.message ?? "").trim();
    if (!text) {
      return { text: buildLocalFollowUpDraft(style, job), source: "template" };
    }
    if (typeof payload.used_llm === "boolean") {
      return { text, source: payload.used_llm ? "ai" : "template" };
    }
    if (typeof payload.source === "string" && payload.source.trim()) {
      const normalized = payload.source.trim().toLowerCase();
      return {
        text,
        source: normalized === "ai" || normalized === "llm" ? "ai" : "template",
      };
    }
    const normText = normalizeDraftText(text);
    const isFallback =
      normText === normalizeDraftText(buildBackendFallbackDraft(style, job)) ||
      normText === normalizeDraftText(buildLocalFollowUpDraft(style, job));
    return { text, source: isFallback ? "template" : "ai" };
  }

  if (typeof payload === "string" && payload.trim()) {
    const text = payload.trim();
    const normText = normalizeDraftText(text);
    const isFallback =
      normText === normalizeDraftText(buildBackendFallbackDraft(style, job)) ||
      normText === normalizeDraftText(buildLocalFollowUpDraft(style, job));
    return { text, source: isFallback ? "template" : "ai" };
  }

  return { text: buildLocalFollowUpDraft(style, job), source: "template" };
}
