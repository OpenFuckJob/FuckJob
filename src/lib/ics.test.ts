import { describe, expect, it, vi } from "vitest";
import type { JobListItem } from "../types/job-detail";
import {
  buildBatchInterviewsIcs,
  buildInterviewIcs,
  collectAllUpcomingInterviews,
  combineInterviewAt,
  detectAgendaConflicts,
  exportBatchInterviewsIcsFile,
  exportInterviewIcsFile,
  findNextInterviewForJob,
  findNextUpcomingInterview,
  formatInterviewCountdown,
  formatInterviewDateTime,
  parseInterviewDateTime,
} from "./ics";

const NOW = new Date(2026, 11, 2, 10, 0, 0, 0); // 2026-12-02 10:00

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1001",
    platform: "boss",
    title: "资深前端工程师",
    company_name: "星辰科技",
    detail: "负责核心桌面端与 Web 应用架构设计，要求精通 React 与 TypeScript。",
    salary: "30-45K",
    location: "上海·徐汇区",
    source_url: "https://www.zhipin.com/job_detail/1001.html",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 09:00:00",
    resume_sent_at: "2026-12-01 09:05:00",
    updated_at: "2026-12-02 09:30:00",
    communication_status: "interview_invited",
    effective_stage: "interview_scheduled",
    ...overrides,
  };
}

describe("parseInterviewDateTime", () => {
  it("parses YYYY-MM-DD HH:mm and preserves trailing meeting note", () => {
    const parsed = parseInterviewDateTime("2026-12-03 14:30 一面 腾讯会议", NOW);
    expect(parsed).not.toBeNull();
    expect(formatInterviewDateTime(parsed!.date)).toBe("2026-12-03 14:30");
    expect(parsed!.note).toBe("一面 腾讯会议");
  });

  it("parses YYYY/MM/DD HH:mm and Chinese YYYY年M月D日 HH:mm", () => {
    const parsed = parseInterviewDateTime("2026/12/05 09:15", NOW);
    expect(parsed).not.toBeNull();
    expect(formatInterviewDateTime(parsed!.date)).toBe("2026-12-05 09:15");
    expect(parsed!.note).toBe("");

    const cnFull = parseInterviewDateTime("一面 2026年12月5日 14:30", NOW);
    expect(cnFull).not.toBeNull();
    expect(formatInterviewDateTime(cnFull!.date)).toBe("2026-12-05 14:30");
    expect(cnFull!.note).toBe("一面");
  });

  it("parses relative Chinese dates (今天/明天/后天)", () => {
    const tomorrow = parseInterviewDateTime("明天 14:30 线上二面", NOW);
    expect(tomorrow).not.toBeNull();
    expect(formatInterviewDateTime(tomorrow!.date)).toBe("2026-12-03 14:30");
    expect(tomorrow!.note).toBe("线上二面");

    const dayAfter = parseInterviewDateTime("后天 10:00", NOW);
    expect(dayAfter).not.toBeNull();
    expect(formatInterviewDateTime(dayAfter!.date)).toBe("2026-12-04 10:00");
    expect(dayAfter!.note).toBe("");

    const afternoon = parseInterviewDateTime("明天 下午 2:30 技术面", NOW);
    expect(afternoon).not.toBeNull();
    expect(formatInterviewDateTime(afternoon!.date)).toBe("2026-12-03 14:30");
    expect(afternoon!.note).toBe("技术面");
  });

  it("parses short MM-DD and Chinese M月D日 formats", () => {
    const shortDash = parseInterviewDateTime("12-05 15:00 HR面", NOW);
    expect(shortDash).not.toBeNull();
    expect(formatInterviewDateTime(shortDash!.date)).toBe("2026-12-05 15:00");
    expect(shortDash!.note).toBe("HR面");

    const cnDate = parseInterviewDateTime("12月5日 14:30 腾讯会议", NOW);
    expect(cnDate).not.toBeNull();
    expect(formatInterviewDateTime(cnDate!.date)).toBe("2026-12-05 14:30");
    expect(cnDate!.note).toBe("腾讯会议");
  });

  it("rolls year forward for cross-year short dates", () => {
    const nextYear = parseInterviewDateTime("1月4日 10:00", NOW);
    expect(nextYear).not.toBeNull();
    expect(formatInterviewDateTime(nextYear!.date)).toBe("2027-01-04 10:00");
  });

  it("returns null cleanly for invalid dates or unparseable free-text", () => {
    expect(parseInterviewDateTime(null, NOW)).toBeNull();
    expect(parseInterviewDateTime("", NOW)).toBeNull();
    expect(parseInterviewDateTime("下周再约", NOW)).toBeNull();
    expect(parseInterviewDateTime("周五 15:00 一面", NOW)).toBeNull();
    expect(parseInterviewDateTime("2026-02-30 14:00", NOW)).toBeNull();
    expect(parseInterviewDateTime("2026-12-05 25:00", NOW)).toBeNull();
  });

  it("combines picked date and note back into canonical string", () => {
    const dt = new Date(2026, 11, 3, 14, 30);
    expect(combineInterviewAt(dt, "一面 腾讯会议")).toBe("2026-12-03 14:30 一面 腾讯会议");
    expect(combineInterviewAt(dt, "")).toBe("2026-12-03 14:30");
    expect(combineInterviewAt(null, "本周四下午")).toBe("本周四下午");
  });
});

describe("formatInterviewCountdown", () => {
  it("formats same-day minutes and hours", () => {
    expect(formatInterviewCountdown(new Date(2026, 11, 2, 10, 35), NOW)).toBe("35 分钟后");
    expect(formatInterviewCountdown(new Date(2026, 11, 2, 12, 0), NOW)).toBe("2 小时后");
  });

  it("formats tomorrow with clock time and future days in days", () => {
    expect(formatInterviewCountdown(new Date(2026, 11, 3, 14, 30), NOW)).toBe("明天 14:30");
    expect(formatInterviewCountdown(new Date(2026, 11, 5, 10, 0), NOW)).toBe("3 天后");
  });
});

describe("findNextUpcomingInterview", () => {
  it("picks the soonest future interview within 14 days and ignores rejected/archived/past/far", () => {
    const jobs: JobListItem[] = [
      makeJob({ id: "past", interview_at: "2026-12-02 09:00 已过" }),
      makeJob({ id: "rejected", effective_stage: "rejected", interview_at: "2026-12-02 11:00 一面" }),
      makeJob({ id: "archived", effective_stage: "archived", interview_at: "2026-12-02 11:30 一面" }),
      makeJob({ id: "far", interview_at: "2026-12-25 14:00 超过14天" }),
      makeJob({ id: "later", interview_at: "2026-12-05 15:00 二面" }),
      makeJob({ id: "soonest", company_name: "极光云", interview_at: "2026-12-03 14:30 一面 腾讯会议" }),
      makeJob({ id: "freetext", interview_at: "待 HR 确认" }),
    ];

    const next = findNextUpcomingInterview(jobs, NOW);
    expect(next).not.toBeNull();
    expect(next!.job.id).toBe("soonest");
    expect(next!.note).toBe("一面 腾讯会议");
    expect(next!.countdown).toBe("明天 14:30");
  });

  it("returns null when no upcoming interview qualifies", () => {
    const jobs = [
      makeJob({ id: "a", interview_at: "待定" }),
      makeJob({ id: "b", effective_stage: "rejected", interview_at: "2026-12-03 10:00" }),
    ];
    expect(findNextUpcomingInterview(jobs, NOW)).toBeNull();
  });

  it("evaluates active interview_rounds[], skips passed/rejected rounds and stale interview_at, and prefers round metadata on ties", () => {
    const multiRoundJob = makeJob({
      id: "multi",
      company_name: "星澜科技",
      interview_at: "2026-12-03 14:30",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: "2026-12-03 14:30",
          outcome: "passed",
          meeting_link: "https://meeting.tencent.com/old",
        },
        {
          id: "r2",
          round_name: "二面",
          scheduled_at: "2026-12-04 15:00",
          interviewer: "王总监",
          meeting_link: "https://vc.feishu.cn/j/123456",
          outcome: "scheduled",
        },
      ],
    });

    const tieJob = makeJob({
      id: "tie",
      company_name: "极光云",
      interview_at: "2026-12-03 16:00 线上面",
      interview_rounds: [
        {
          id: "r-tie",
          round_name: "一面",
          scheduled_at: "2026-12-03 16:00",
          meeting_link: "https://meeting.tencent.com/tie",
          outcome: "scheduled",
        },
      ],
    });

    const multiNext = findNextInterviewForJob(multiRoundJob, NOW);
    expect(multiNext).not.toBeNull();
    expect(multiNext!.round?.id).toBe("r2");
    expect(multiNext!.roundLabel).toBe("二面");
    expect(multiNext!.meetingLink).toBe("https://vc.feishu.cn/j/123456");
    expect(multiNext!.rawTime).toBe("2026-12-04 15:00");
    expect(multiNext!.note).toBe("面试官 王总监");

    // Stale job.interview_at matching passed r1 must NOT beat tieJob at 12-03 16:00
    const overall = findNextUpcomingInterview([multiRoundJob, tieJob], NOW);
    expect(overall).not.toBeNull();
    expect(overall!.job.id).toBe("tie");
    expect(overall!.round?.id).toBe("r-tie");
    expect(overall!.roundLabel).toBe("一面");
    expect(overall!.meetingLink).toBe("https://meeting.tencent.com/tie");
  });

  it("ignores unsafe meeting_link schemes in interview_rounds", () => {
    const unsafeJob = makeJob({
      id: "unsafe",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: "2026-12-03 11:00",
          meeting_link: "javascript:alert(1)",
          outcome: "scheduled",
        },
      ],
    });
    const next = findNextInterviewForJob(unsafeJob, NOW);
    expect(next).not.toBeNull();
    expect(next!.meetingLink).toBeUndefined();
  });

  it("ignores passed, rejected, and invalid-date rounds and returns null when no active future round remains (T2-CF13-02)", () => {
    const mixedJob = makeJob({
      id: "mixed-rounds",
      interview_at: null,
      interview_rounds: [
        { id: "r1", round_name: "一面", scheduled_at: "2026-12-03 10:00", outcome: "passed" },
        { id: "r2", round_name: "二面", scheduled_at: "2026-12-04 10:00", outcome: "rejected" },
        { id: "r3", round_name: "三面", scheduled_at: "invalid-date", outcome: "scheduled" },
        { id: "r4", round_name: "终面", scheduled_at: "2026-12-05 15:00", outcome: "scheduled" },
      ],
    });
    const picked = findNextInterviewForJob(mixedJob, NOW);
    expect(picked?.round?.id).toBe("r4");
    expect(picked?.roundLabel).toBe("终面");

    const finishedOnlyJob = makeJob({
      id: "finished-only",
      interview_at: null,
      interview_rounds: [
        { id: "r1", round_name: "一面", scheduled_at: "2026-12-03 10:00", outcome: "passed" },
        { id: "r2", round_name: "二面", scheduled_at: "2026-12-04 10:00", outcome: "rejected" },
        { id: "r3", round_name: "三面", scheduled_at: "2026-12-01 09:00", outcome: "scheduled" },
      ],
    });
    expect(findNextUpcomingInterview([finishedOnlyJob], NOW)).toBeNull();
  });
});

describe("buildInterviewIcs & exportInterviewIcsFile", () => {
  it("generates valid RFC 5545 VCALENDAR with CRLF endings, 60-min duration, and 30-min VALARM", () => {
    const job = makeJob();
    const start = new Date("2026-12-03T06:30:00.000Z");
    const stamp = new Date("2026-12-02T02:00:00.000Z");

    const ics = buildInterviewIcs(job, start, "一面, 腾讯会议; 房间号 123", stamp);

    // Must strictly use CRLF
    expect(ics.endsWith("\r\n")).toBe(true);
    expect(ics.replace(/\r\n/g, "")).not.toContain("\n");

    expect(ics).toContain("BEGIN:VCALENDAR\r\n");
    expect(ics).toContain("VERSION:2.0\r\n");
    expect(ics).toContain("BEGIN:VEVENT\r\n");
    expect(ics).toContain("DTSTAMP:20261202T020000Z\r\n");
    expect(ics).toContain("DTSTART:20261203T063000Z\r\n");
    expect(ics).toContain("DTEND:20261203T073000Z\r\n");
    expect(ics).toContain("SUMMARY:面试 · 星辰科技 - 资深前端工程师\r\n");
    expect(ics).toContain("一面\\, 腾讯会议\\; 房间号 123");
    expect(ics).toContain("30-45K");
    expect(ics).toContain("https://www.zhipin.com/job_detail/1001.html");
    expect(ics).toContain("BEGIN:VALARM\r\n");
    expect(ics).toContain("TRIGGER:-PT30M\r\n");
    expect(ics).toContain("END:VALARM\r\n");
    expect(ics).toContain("END:VEVENT\r\n");
    expect(ics).toContain("END:VCALENDAR\r\n");
  });

  it("triggers browser anchor download with sanitized .ics filename", async () => {
    const job = makeJob({ company_name: "星辰/科技", title: "前端 架构师" });
    const createObjectURL = vi.fn(() => "blob:mock-ics-url");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;

    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    try {
      const status = await exportInterviewIcsFile(job, new Date(2026, 11, 3, 14, 30), "一面");
      expect(status).toBe("saved");
      expect(createObjectURL).toHaveBeenCalledTimes(1);
      expect(clickSpy).toHaveBeenCalledTimes(1);
      const appendedAnchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(appendedAnchor?.download).toBe("面试-星辰-科技-前端-架构师.ics");
    } finally {
      clickSpy.mockRestore();
      appendSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });

  it("supports per-round UID, SUMMARY, LOCATION, URL, DESCRIPTION, VALARM, and filename", async () => {
    const job = makeJob({ company_name: "星辰/科技", title: "前端 架构师" });
    const start = new Date("2026-12-04T07:00:00.000Z");
    const stamp = new Date("2026-12-02T02:00:00.000Z");
    const round = {
      id: "round-2",
      round_name: "二面",
      interviewer: "张总监",
      meeting_link: "https://vc.feishu.cn/j/998877",
      notes: "重点系统设计",
    };

    const ics = buildInterviewIcs(job, start, "提前 10 分钟入会", stamp, { round });
    expect(ics).toContain("UID:boss-1001-round-2-");
    expect(ics).toContain("SUMMARY:面试 · 星辰/科技 - 前端 架构师 · 二面\r\n");
    expect(ics).toContain("LOCATION:上海·徐汇区 · https://vc.feishu.cn/j/998877\r\n");
    expect(ics).toContain("URL:https://vc.feishu.cn/j/998877\r\n");
    expect(ics).toContain("轮次：二面");
    expect(ics).toContain("面试官：张总监");
    expect(ics).toContain("会议链接：https://vc.feishu.cn/j/998877");
    expect(ics).toContain("轮次备注：重点系统设计");
    expect(ics).toContain("DESCRIPTION:面试提醒 · 星辰/科技 - 前端 架构师 · 二面\r\n");

    const createObjectURL = vi.fn(() => "blob:mock-ics-url");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    try {
      const status = await exportInterviewIcsFile(job, start, undefined, { round });
      expect(status).toBe("saved");
      const appendedAnchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(appendedAnchor?.download).toBe("面试-星辰-科技-前端-架构师-二面.ics");
    } finally {
      clickSpy.mockRestore();
      appendSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });
});

describe("collectAllUpcomingInterviews, detectAgendaConflicts & buildBatchInterviewsIcs", () => {
  it("collects all active rounds, falls back to legacy interview_at, skips closed jobs/rounds, includes 30m lookback, and assigns buckets", () => {
    const jobs: JobListItem[] = [
      // Started 20 minutes ago -> included in "today"
      makeJob({
        id: "boss:ongoing",
        company_name: "正在面科技",
        interview_at: "2026-12-02 09:40 现场一面",
      }),
      // Started 45 minutes ago -> excluded (>30m lookback)
      makeJob({
        id: "boss:too-old",
        company_name: "已结束科技",
        interview_at: "2026-12-02 09:15 一面",
      }),
      // Rejected / archived jobs -> excluded
      makeJob({
        id: "boss:rejected",
        effective_stage: "rejected",
        interview_at: "2026-12-02 14:00 一面",
      }),
      makeJob({
        id: "boss:archived",
        effective_stage: "archived",
        interview_at: "2026-12-03 14:00 一面",
      }),
      // Multi-round job: collects BOTH active rounds, ignores passed/rejected and does NOT duplicate legacy interview_at
      makeJob({
        id: "boss:multi",
        company_name: "星澜科技",
        interview_at: "2026-12-02 15:00 旧时间",
        interview_rounds: [
          {
            id: "r-pass",
            round_name: "一面",
            scheduled_at: "2026-12-02 15:00",
            outcome: "passed",
          },
          {
            id: "r-2",
            round_name: "二面",
            scheduled_at: "2026-12-05 14:00",
            interviewer: "李总监",
            meeting_link: "https://vc.feishu.cn/j/112233",
            outcome: "scheduled",
          },
          {
            id: "r-3",
            round_name: "终面",
            scheduled_at: "2026-12-12 10:30",
            outcome: "pending",
          },
        ],
      }),
      // Legacy fallback when active round has unparseable date
      makeJob({
        id: "boss:fallback",
        company_name: "极光云",
        interview_at: "2026-12-02 16:00 腾讯会议",
        interview_rounds: [
          {
            id: "r-tbd",
            round_name: "一面",
            scheduled_at: "待定",
            outcome: "scheduled",
          },
        ],
      }),
    ];

    const items = collectAllUpcomingInterviews(jobs, NOW);
    expect(items.map((item) => item.key)).toEqual([
      `boss:ongoing:legacy:${new Date(2026, 11, 2, 9, 40).getTime()}`,
      `boss:fallback:legacy:${new Date(2026, 11, 2, 16, 0).getTime()}`,
      `boss:multi:r-2:${new Date(2026, 11, 5, 14, 0).getTime()}`,
      `boss:multi:r-3:${new Date(2026, 11, 12, 10, 30).getTime()}`,
    ]);

    expect(items[0].bucket).toBe("today");
    expect(items[0].roundLabel).toBe("面试");
    expect(items[1].bucket).toBe("today");
    expect(items[1].note).toBe("腾讯会议");
    expect(items[2].bucket).toBe("week");
    expect(items[2].roundLabel).toBe("二面");
    expect(items[2].interviewer).toBe("李总监");
    expect(items[2].meetingLink).toBe("https://vc.feishu.cn/j/112233");
    expect(items[3].bucket).toBe("later");
    expect(items[3].roundLabel).toBe("终面");
  });

  it("detects conflicts strictly under bufferMinutes (<60m conflicts, >=60m does not)", () => {
    const jobs: JobListItem[] = [
      makeJob({ id: "boss:a", company_name: "甲公司", interview_at: "2026-12-03 14:00" }),
      makeJob({ id: "boss:b", company_name: "乙公司", interview_at: "2026-12-03 14:45" }), // 45m after a -> conflict
      makeJob({ id: "boss:c", company_name: "丙公司", interview_at: "2026-12-03 15:45" }), // 60m after b -> NO conflict
      makeJob({ id: "boss:d", company_name: "丁公司", interview_at: "2026-12-03 17:00" }), // 75m after c -> NO conflict
    ];

    const items = collectAllUpcomingInterviews(jobs, NOW);
    const conflicts = detectAgendaConflicts(items, 60);

    expect(conflicts.size).toBe(2);
    expect(conflicts.get(items[0].key)?.map((i) => i.job.id)).toEqual(["boss:b"]);
    expect(conflicts.get(items[1].key)?.map((i) => i.job.id)).toEqual(["boss:a"]);
    expect(conflicts.has(items[2].key)).toBe(false);
    expect(conflicts.has(items[3].key)).toBe(false);
  });

  it("builds valid multi-VEVENT batch .ics and exports with OfferFlow-面试日程-YYYY-MM-DD.ics filename", async () => {
    const jobs: JobListItem[] = [
      makeJob({
        id: "boss:1",
        company_name: "星辰科技",
        title: "前端专家",
        interview_rounds: [
          {
            id: "r1",
            round_name: "一面",
            scheduled_at: "2026-12-03 14:00",
            meeting_link: "https://meeting.tencent.com/dm/111",
            outcome: "scheduled",
          },
        ],
      }),
      makeJob({
        id: "liepin:2",
        platform: "liepin",
        company_name: "极光云",
        title: "全栈架构师",
        interview_at: "2026-12-04 10:30 线上面",
      }),
    ];

    const items = collectAllUpcomingInterviews(jobs, NOW);
    const ics = buildBatchInterviewsIcs(items, NOW);

    expect(ics.endsWith("\r\n")).toBe(true);
    expect(ics.replace(/\r\n/g, "")).not.toContain("\n");
    expect(ics.match(/BEGIN:VCALENDAR\r\n/g)).toHaveLength(1);
    expect(ics.match(/END:VCALENDAR\r\n/g)).toHaveLength(1);
    expect(ics.match(/BEGIN:VEVENT\r\n/g)).toHaveLength(2);
    expect(ics.match(/END:VEVENT\r\n/g)).toHaveLength(2);
    expect(ics).toContain("SUMMARY:面试 · 星辰科技 - 前端专家 · 一面\r\n");
    expect(ics).toContain("SUMMARY:面试 · 极光云 - 全栈架构师\r\n");
    expect(ics).toContain("URL:https://meeting.tencent.com/dm/111\r\n");

    const createObjectURL = vi.fn(() => "blob:mock-batch-ics");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    try {
      const status = await exportBatchInterviewsIcsFile(items, NOW);
      expect(status).toBe("saved");
      const appendedAnchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(appendedAnchor?.download).toBe("OfferFlow-面试日程-2026-12-02.ics");
    } finally {
      clickSpy.mockRestore();
      appendSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });
});
