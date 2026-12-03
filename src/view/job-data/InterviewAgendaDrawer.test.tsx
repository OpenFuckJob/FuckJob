import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import InterviewAgendaDrawer from "./InterviewAgendaDrawer";
import type { JobListItem } from "../../types/job-detail";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function formatLocalDateTime(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:agenda-1",
    platform: "boss",
    title: "高级前端工程师",
    company_name: "星辰科技",
    detail: "负责核心产品研发",
    salary: "30-45K",
    location: "上海",
    source_url: "https://www.zhipin.com/job_detail/1.html",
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

describe("InterviewAgendaDrawer", () => {
  it("groups interviews into 今天 / 本周 / 后续, detects 60m conflicts, exports batch .ics, and jumps to job", async () => {
    const now = new Date();
    const todayEndMs = new Date(
      now.getFullYear(),
      now.getMonth(),
      now.getDate(),
      23,
      55,
      0,
      0,
    ).getTime();
    const todaySlotA =
      now.getTime() + 45 * 60_000 <= todayEndMs
        ? new Date(now.getTime() + 15 * 60_000)
        : new Date(now.getTime() - 20 * 60_000);
    const todaySlotB = new Date(todaySlotA.getTime() + 20 * 60_000); // 20m gap -> conflict!
    const weekSlot = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 3, 14, 0, 0, 0);
    const laterSlot = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 10, 10, 30, 0, 0);

    const jobTodayA = makeJob({
      id: "boss:today-a",
      company_name: "甲科技",
      title: "前端架构师",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: formatLocalDateTime(todaySlotA),
          interviewer: "陈总监",
          meeting_link: "https://vc.feishu.cn/j/today-a",
          outcome: "scheduled",
        },
      ],
    });
    const jobTodayB = makeJob({
      id: "boss:today-b",
      company_name: "乙数据",
      title: "全栈专家",
      interview_at: `${formatLocalDateTime(todaySlotB)} 腾讯会议`,
    });
    const jobWeek = makeJob({
      id: "liepin:week",
      platform: "liepin",
      company_name: "丙云算力",
      title: "Rust 研发",
      interview_rounds: [
        {
          id: "rw",
          round_name: "二面",
          scheduled_at: formatLocalDateTime(weekSlot),
          outcome: "scheduled",
        },
      ],
    });
    const jobLater = makeJob({
      id: "boss:later",
      company_name: "丁智能",
      title: "AI 平台工程师",
      interview_rounds: [
        {
          id: "rl",
          round_name: "终面",
          scheduled_at: formatLocalDateTime(laterSlot),
          outcome: "scheduled",
        },
      ],
    });

    const onClose = vi.fn();
    const onInspectJob = vi.fn();
    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);

    const createObjectURL = vi.fn(() => "blob:mock-batch");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    try {
      render(
        <InterviewAgendaDrawer
          open
          onClose={onClose}
          jobs={[jobTodayA, jobTodayB, jobWeek, jobLater]}
          onInspectJob={onInspectJob}
        />,
      );

      // Drawer title with count
      expect(screen.getByText("面试日程 · 4")).toBeInTheDocument();

      // Conflict warning banner & per-item badges
      expect(screen.getByText("检测到 2 场面试时间冲突")).toBeInTheDocument();
      expect(screen.getAllByText("时间冲突")).toHaveLength(2);

      // Grouped buckets
      expect(screen.getByText("今天 · 2")).toBeInTheDocument();
      expect(screen.getByText("本周 · 1")).toBeInTheDocument();
      expect(screen.getByText("后续 · 1")).toBeInTheDocument();

      // Open meeting link for today-a
      fireEvent.click(screen.getByRole("button", { name: /打开会议/ }));
      expect(openSpy).toHaveBeenCalledWith(
        "https://vc.feishu.cn/j/today-a",
        "_blank",
        "noopener,noreferrer",
      );

      // Batch export .ics
      fireEvent.click(screen.getByRole("button", { name: /批量导出日历/ }));
      await waitFor(() => expect(createObjectURL).toHaveBeenCalledTimes(1));
      const anchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(anchor?.download).toMatch(/^OfferFlow-面试日程-\d{4}-\d{2}-\d{2}\.ics$/);

      // Jump to job closes drawer and invokes onInspectJob
      const inspectBtns = screen.getAllByRole("button", { name: /查看岗位/ });
      fireEvent.click(inspectBtns[0]);
      expect(onInspectJob).toHaveBeenCalledWith(jobTodayA);
      expect(onClose).toHaveBeenCalledTimes(1);
    } finally {
      openSpy.mockRestore();
      clickSpy.mockRestore();
      appendSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });

  it("renders empty state and disables batch export when there are no upcoming interviews", () => {
    render(
      <InterviewAgendaDrawer
        open
        onClose={() => {}}
        jobs={[makeJob({ effective_stage: "rejected", interview_at: "2099-01-01 10:00" })]}
        onInspectJob={() => {}}
      />,
    );

    expect(screen.getByText("面试日程")).toBeInTheDocument();
    expect(screen.getByText("暂无待进行的面试日程")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /批量导出日历/ })).toBeDisabled();
  });
});
