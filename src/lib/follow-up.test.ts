import { describe, expect, it } from "vitest";
import type { JobListItem } from "../types/job-detail";
import {
  FOLLOW_UP_STYLES,
  buildLocalFollowUpDraft,
  formatSilentDuration,
  getSilentHours,
  isSilentFollowUpCandidate,
} from "./follow-up";

const NOW_MS = new Date("2026-12-04T12:00:00").getTime();
const HOUR_MS = 3_600_000;

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:2001",
    platform: "boss",
    title: "后端研发工程师",
    company_name: "星河数科",
    detail: "",
    salary: "25-40K",
    location: "杭州",
    is_reply: false,
    is_send_resume: true,
    created_at: "2026-12-01 12:00:00",
    resume_sent_at: "2026-12-01 12:05:00",
    updated_at: "2026-12-01 12:05:00",
    communication_status: "no_reply",
    effective_stage: "applied",
    unread_count: 0,
    latest_message_received: false,
    latest_message_at: NOW_MS - 50 * HOUR_MS,
    ...overrides,
  };
}

describe("getSilentHours", () => {
  it("computes elapsed hours from latest_message_at for applied/pending silent jobs", () => {
    const applied = makeJob({ effective_stage: "applied", latest_message_at: NOW_MS - 50 * HOUR_MS });
    expect(getSilentHours(applied, NOW_MS)).toBeCloseTo(50, 5);

    const pending = makeJob({
      effective_stage: "pending",
      is_send_resume: false,
      latest_message_at: NOW_MS - 26 * HOUR_MS,
    });
    expect(getSilentHours(pending, NOW_MS)).toBeCloseTo(26, 5);
  });

  it("falls back to created_at when latest_message_at is absent or zero", () => {
    const noMsgTime = makeJob({
      latest_message_at: null,
      created_at: "2026-12-02 12:00:00",
    });
    expect(getSilentHours(noMsgTime, NOW_MS)).toBeCloseTo(48, 5);

    const zeroMsgTime = makeJob({
      latest_message_at: 0,
      created_at: "2026-12-03 12:00:00",
    });
    expect(getSilentHours(zeroMsgTime, NOW_MS)).toBeCloseTo(24, 5);
  });

  it("returns null when HR replied, unread exists, latest message is received, or stage is past applied", () => {
    expect(getSilentHours(makeJob({ is_reply: true }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ communication_status: "replied" }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ unread_count: 1 }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ latest_message_received: true }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ effective_stage: "replied" }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ effective_stage: "interview_scheduled" }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ effective_stage: "interviewing" }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ effective_stage: "offer" }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ effective_stage: "rejected" }), NOW_MS)).toBeNull();
    expect(getSilentHours(makeJob({ effective_stage: "archived" }), NOW_MS)).toBeNull();
  });
});

describe("isSilentFollowUpCandidate", () => {
  it("respects custom 24h / 48h / 72h thresholds", () => {
    const job30h = makeJob({ latest_message_at: NOW_MS - 30 * HOUR_MS });
    expect(isSilentFollowUpCandidate(job30h, 24, NOW_MS)).toBe(true);
    expect(isSilentFollowUpCandidate(job30h, 48, NOW_MS)).toBe(false);

    const job50h = makeJob({ latest_message_at: NOW_MS - 50 * HOUR_MS });
    expect(isSilentFollowUpCandidate(job50h, 48, NOW_MS)).toBe(true);
    expect(isSilentFollowUpCandidate(job50h, 72, NOW_MS)).toBe(false);
  });

  it("formats compact silent durations", () => {
    expect(formatSilentDuration(28)).toBe("沉默 28h");
    expect(formatSilentDuration(74)).toBe("沉默 3 天");
  });
});

describe("FOLLOW_UP_STYLES & buildLocalFollowUpDraft", () => {
  it("exposes all 4 required styles with Chinese labels", () => {
    expect(FOLLOW_UP_STYLES.map((item) => [item.key, item.label])).toEqual([
      ["highlight", "补充亮点"],
      ["gentle_ping", "礼貌跟进"],
      ["confirm_interview", "确认面试"],
      ["polite_decline", "礼貌婉拒"],
    ]);
  });

  it("interpolates company_name and title cleanly for every style", () => {
    const job = {
      company_name: "极光云",
      title: "Rust 系统架构师",
      interview_at: "2026-12-06 14:30 一面",
    };
    for (const option of FOLLOW_UP_STYLES) {
      const draft = buildLocalFollowUpDraft(option.key, job);
      expect(draft).toContain("极光云");
      expect(draft).toContain("Rust 系统架构师");
    }
    expect(buildLocalFollowUpDraft("confirm_interview", job)).toContain("2026-12-06 14:30 一面");
  });
});
