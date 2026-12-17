import { describe, expect, it } from "vitest";
import type { JobListItem } from "../types/job-detail";
import {
  buildWeeklyReviewFilename,
  formatPlatformBadge,
  formatPlatformShortLabel,
  getJobPlatform,
  isSameJobPlatform,
  normalizeJobPlatform,
  resolveEffectiveStage,
  sanitizeExportFilenameSegment,
  tryNormalizeJobPlatform,
} from "./job-utils";

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss-1",
    platform: "boss",
    title: "前端工程师",
    company_name: "星辰科技",
    salary: "25-35K",
    location: "上海",
    detail: "",
    is_send_resume: false,
    is_reply: false,
    resume_sent_at: null,
    communication_status: "no_reply",
    created_at: "2026-12-01 10:00:00",
    updated_at: "2026-12-01 10:00:00",
    ...overrides,
  };
}

describe("job-utils", () => {
  describe("resolveEffectiveStage", () => {
    it("prefers effective_stage over pipeline_stage and communication signals", () => {
      expect(
        resolveEffectiveStage(
          makeJob({
            effective_stage: "offer",
            pipeline_stage: "interviewing",
            communication_status: "rejected",
            is_send_resume: true,
          }),
        ),
      ).toBe("offer");
    });

    it("falls back to pipeline_stage when effective_stage is absent", () => {
      expect(
        resolveEffectiveStage(
          makeJob({
            pipeline_stage: "archived",
            communication_status: "replied",
            is_reply: true,
          }),
        ),
      ).toBe("archived");
    });

    it("derives stage from communication status, unread count, and resume flags", () => {
      expect(
        resolveEffectiveStage(makeJob({ communication_status: "rejected" })),
      ).toBe("rejected");
      expect(
        resolveEffectiveStage(makeJob({ communication_status: "interview_invited" })),
      ).toBe("interview_scheduled");
      expect(
        resolveEffectiveStage(makeJob({ communication_status: "replied" })),
      ).toBe("replied");
      expect(resolveEffectiveStage(makeJob({ is_reply: true }))).toBe("replied");
      expect(resolveEffectiveStage(makeJob({ unread_count: 2 }))).toBe("replied");
      expect(resolveEffectiveStage(makeJob({ is_send_resume: true }))).toBe("applied");
      expect(resolveEffectiveStage(makeJob())).toBe("pending");
    });
  });

  describe("platform normalization & display", () => {
    it("normalizes known aliases and id prefixes to canonical JobPlatform", () => {
      expect(normalizeJobPlatform("job51")).toBe("51job");
      expect(normalizeJobPlatform("51JOB")).toBe("51job");
      expect(normalizeJobPlatform("liepin")).toBe("liepin");
      expect(normalizeJobPlatform("BOSS")).toBe("boss");
      expect(normalizeJobPlatform(undefined, "51job:abc")).toBe("51job");
      expect(normalizeJobPlatform("boss", "51job:abc")).toBe("51job");
      expect(normalizeJobPlatform(undefined, "job51:abc")).toBe("51job");
      expect(normalizeJobPlatform(undefined, "liepin:xyz")).toBe("liepin");
      expect(normalizeJobPlatform("boss", "liepin:xyz")).toBe("liepin");
      expect(normalizeJobPlatform(undefined, "plain-id")).toBe("boss");
    });

    it("resolves getJobPlatform from job objects", () => {
      expect(getJobPlatform({ id: "1", platform: "boss" })).toBe("boss");
      expect(getJobPlatform({ id: "liepin:1", platform: undefined })).toBe("liepin");
      expect(getJobPlatform({ id: "51job:1", platform: undefined })).toBe("51job");
    });

    it("returns null for unknown raw platforms in tryNormalizeJobPlatform and rejects them in isSameJobPlatform", () => {
      expect(tryNormalizeJobPlatform("job51")).toBe("51job");
      expect(tryNormalizeJobPlatform("liepin")).toBe("liepin");
      expect(tryNormalizeJobPlatform("boss")).toBe("boss");
      expect(tryNormalizeJobPlatform("unknown")).toBeNull();
      expect(tryNormalizeJobPlatform("")).toBeNull();

      expect(isSameJobPlatform("job51", "51job")).toBe(true);
      expect(isSameJobPlatform("51job", "51job")).toBe(true);
      expect(isSameJobPlatform("unknown", "boss")).toBe(false);
    });

    it("formats short labels and AntD badges consistently", () => {
      expect(formatPlatformShortLabel("job51")).toBe("51job");
      expect(formatPlatformShortLabel("liepin")).toBe("猎聘");
      expect(formatPlatformShortLabel("boss")).toBe("BOSS");

      expect(formatPlatformBadge("job51")).toEqual({ label: "51job", color: "orange" });
      expect(formatPlatformBadge("51job")).toEqual({ label: "51job", color: "orange" });
      expect(formatPlatformBadge("liepin")).toEqual({ label: "猎聘", color: "purple" });
      expect(formatPlatformBadge("boss")).toEqual({ label: "BOSS", color: "green" });
    });
  });

  describe("filename sanitization", () => {
    it("strips illegal path chars, collapses separators, trims edge dashes, and truncates", () => {
      expect(sanitizeExportFilenameSegment("  字节 / 跳动:前端*岗?  ", "fallback")).toBe(
        "字节-跳动-前端-岗",
      );
      expect(sanitizeExportFilenameSegment('a\\b"c<d>e|f', "fallback")).toBe("a-b-c-d-e-f");
      expect(sanitizeExportFilenameSegment("   ///   ", "公司")).toBe("公司");
      expect(sanitizeExportFilenameSegment(null, "岗位")).toBe("岗位");
      expect(sanitizeExportFilenameSegment("a".repeat(50), "job").length).toBe(32);
      expect(sanitizeExportFilenameSegment("a".repeat(20), "job", 10)).toBe("aaaaaaaaaa");
    });

    it("formats weekly review filename with zero-padded local date", () => {
      const date = new Date(2026, 2, 5); // 2026-03-05
      expect(buildWeeklyReviewFilename(date)).toBe("offerflow-weekly-review-20260305.md");
    });
  });
});
