import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: () => false,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: vi.fn(),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import JobDataPage from "./index";
import type { InterviewJobAnalysis } from "../../types/analysis";
import type { JobListItem } from "../../types/job-detail";

afterEach(cleanup);

const HOUR = 3_600_000;

function formatLocalDateTime(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:101",
    platform: "boss",
    title: "Rust 全栈工程师",
    company_name: "星辰科技",
    detail: "负责桌面端与服务端开发",
    salary: "30-45K",
    location: "上海",
    source_url: "https://www.zhipin.com/job_detail/101.html",
    is_reply: false,
    is_send_resume: true,
    created_at: "2026-12-01 09:00:00",
    resume_sent_at: "2026-12-01 09:05:00",
    updated_at: "2026-12-01 10:00:00",
    communication_status: "no_reply",
    effective_stage: "applied",
    unread_count: 0,
    latest_message_received: false,
    latest_message_at: Date.now() - 75 * HOUR,
    ...overrides,
  };
}

const sampleAnalysis: InterviewJobAnalysis = {
  job_id: "boss:upcoming",
  analyzed_at: "2026-12-02 10:00:00",
  fit_summary: "高度匹配",
  match_score: 91,
  strengths: [],
  risks: [],
  skill_matrix: [],
  likely_questions: [],
  questions_to_ask_interviewer: [],
  search_summary: "",
  search_sources: [],
  chat_context: "",
  raw_response: "",
  parse_error: null,
  prep_pack: {
    generated_at: "2026-12-02 11:00:00",
    target_round: "二面",
    resume_tailor_diffs: [],
    star_pitches: [],
    salary_anchor: "40-45K",
    next_round_focus: ["系统设计与高并发"],
    interviewer_questions: [],
    prior_round_feedback_used: false,
  },
};

describe("JobDataPage M2 UX, A11y, Countdown, Windowing & Offer Comparison", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("看板卡片无嵌套交互控件，沉默卡片「跟进」直达沟通，表格「沟通状态」展示沉默徽章", async () => {
    const silentJob = makeJob();

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [silentJob], error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_description_view") {
        return {
          success: true,
          data: {
            sections: [],
            highlights: [],
            workplace: null,
            recruiter: null,
            clean_text: "",
            empty: true,
          },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("Rust 全栈工程师")).toBeInTheDocument());

    // 1. Kanban card A11y: <article class="job-card"> without role="button", and zero nested interactive controls
    const card = document.querySelector(".job-card") as HTMLElement;
    expect(card).not.toBeNull();
    expect(card.tagName).toBe("ARTICLE");
    expect(card.getAttribute("role")).toBeNull();
    const interactiveEls = Array.from(
      card.querySelectorAll('button, [role="button"], a[href], input, select, textarea'),
    );
    for (const el of interactiveEls) {
      expect(el.querySelector('button, [role="button"], a[href], input, select, textarea')).toBeNull();
    }

    // 2. Visible 1-click 「跟进」 shortcut on silent Kanban card opens Inspector on 沟通记录 tab
    const followupBtn = screen.getByRole("button", { name: "跟进" });
    fireEvent.click(followupBtn);
    await waitFor(() => expect(screen.getByText("跟进话术")).toBeInTheDocument());
    fireEvent.keyDown(window, { key: "Escape" });

    // 3. Switch to 表格 view and verify 沉默 3 天 badge renders in 沟通状态 column
    fireEvent.click(screen.getByText("表格"));
    await waitFor(() => expect(document.querySelector(".job-data-table")).not.toBeNull());
    expect(screen.getByText("沉默 3 天")).toBeInTheDocument();
  });

  it("倒计时条支持多轮「进入会议」与「面试冲刺」直达冲刺包，且阶段切换使用 job_update_crm", async () => {
    const tomorrow = new Date(Date.now() + 26 * HOUR);
    const upcomingJob = makeJob({
      id: "boss:upcoming",
      title: "高并发架构师",
      company_name: "极光云",
      effective_stage: "interviewing",
      pipeline_stage: "interviewing",
      communication_status: "interview_invited",
      is_reply: true,
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: formatLocalDateTime(new Date(Date.now() + 10 * HOUR)),
          outcome: "passed",
        },
        {
          id: "r2",
          round_name: "二面",
          scheduled_at: formatLocalDateTime(tomorrow),
          meeting_link: "https://vc.feishu.cn/j/upcoming123",
          outcome: "scheduled",
        },
      ],
    });

    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [upcomingJob], error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: [sampleAnalysis], error: null };
      }
      if (command === "analysis_get_by_job_id") {
        return { success: true, data: sampleAnalysis, error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_update_crm") {
        const patch = (args as { patch: { pipeline_stage?: string } }).patch;
        return {
          success: true,
          data: { ...upcomingJob, pipeline_stage: patch.pipeline_stage },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    try {
      render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

      await waitFor(() => expect(screen.getByText(/下一场面试 · 极光云/)).toBeInTheDocument());
      expect(screen.getByText(/二面/)).toBeInTheDocument();

      // 进入会议
      fireEvent.click(screen.getByRole("button", { name: /进入会议/ }));
      expect(openSpy).toHaveBeenCalledWith(
        "https://vc.feishu.cn/j/upcoming123",
        "_blank",
        "noopener,noreferrer",
      );

      // 面试冲刺 -> opens AnalysisReport directly on 面试冲刺包 tab
      fireEvent.click(screen.getByRole("button", { name: /面试冲刺/ }));
      await waitFor(() => expect(screen.getByText("系统设计与高并发")).toBeInTheDocument());

      // Switch stage from card pill -> invokes job_update_crm (never job_update)
      fireEvent.keyDown(window, { key: "Escape" });
      const stagePill = document.querySelector(".job-card-stage-pill") as HTMLButtonElement;
      fireEvent.click(stagePill);
      fireEvent.click(await screen.findByText("已拿 Offer"));

      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith("job_update_crm", {
          id: upcomingJob.id,
          patch: { pipeline_stage: "offer" },
        }),
      );
      expect(invoke).not.toHaveBeenCalledWith("job_update", expect.anything());
    } finally {
      openSpy.mockRestore();
    }
  });

  it("看板单列分页窗口初始渲染 40 张并支持「显示更多」", async () => {
    const manyJobs: JobListItem[] = Array.from({ length: 55 }, (_, idx) =>
      makeJob({
        id: `boss:many-${idx}`,
        title: `后端工程师-${idx + 1}`,
        company_name: `公司-${idx + 1}`,
        effective_stage: "applied",
        created_at: `2026-12-01 ${String(Math.floor(idx / 60)).padStart(2, "0")}:${String(idx % 60).padStart(2, "0")}:00`,
      }),
    );

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: manyJobs, error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("后端工程师-55")).toBeInTheDocument());

    expect(document.querySelectorAll(".job-card")).toHaveLength(40);
    const loadMoreBtn = screen.getByRole("button", { name: "显示更多 · 剩余 15" });
    fireEvent.click(loadMoreBtn);

    await waitFor(() => expect(document.querySelectorAll(".job-card")).toHaveLength(55));
    expect(screen.queryByRole("button", { name: /显示更多/ })).not.toBeInTheDocument();
  });

  it("Offer 泳道头与工具栏更多菜单均可打开 Offer 对比抽屉", async () => {
    const offerJob = makeJob({
      id: "boss:offer-1",
      title: "首席架构师",
      company_name: "星澜科技",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 45, months: 16 },
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [offerJob], error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("首席架构师")).toBeInTheDocument());

    // Open OfferComparisonDrawer via Offer lane header button 「对比 · 1」
    fireEvent.click(screen.getByRole("button", { name: "对比 · 1" }));
    await waitFor(() =>
      expect(screen.getAllByText("72.0 万").length).toBeGreaterThanOrEqual(2),
    );

    // Close via Escape and wait for Drawer unmount, then reopen via toolbar 「更多」 -> 「Offer 对比 · 1」
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByText("Offer 对比 · 1")).not.toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "更多操作" }));
    fireEvent.click(await screen.findByText("Offer 对比 · 1"));
    await waitFor(() =>
      expect(screen.getAllByText("72.0 万").length).toBeGreaterThanOrEqual(2),
    );
  });

  it("支持 externalOfferDrawerOpen 受控打开 Offer 对比抽屉", async () => {
    const offerJob = makeJob({
      id: "boss:ext-offer",
      title: "平台架构师",
      company_name: "云图科技",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 50, months: 14 },
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [offerJob], error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      return { success: true, data: null, error: null };
    });

    const onExternalOfferDrawerOpenChange = vi.fn();
    render(
      <JobDataPage
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        externalOfferDrawerOpen
        onExternalOfferDrawerOpenChange={onExternalOfferDrawerOpenChange}
      />,
    );

    await waitFor(() =>
      expect(screen.getAllByText("70.0 万").length).toBeGreaterThanOrEqual(2),
    );
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onExternalOfferDrawerOpenChange).toHaveBeenCalledWith(false);
  });

  it("clears stale effective_stage and recomputes via resolveEffectiveStage when JobBrief returns pipeline_stage=null", async () => {
    const interviewJob = makeJob({
      id: "boss:clear-stage",
      title: "资深 Go 工程师",
      company_name: "海浪数据",
      is_reply: true,
      communication_status: "replied",
      pipeline_stage: "interview_scheduled",
      effective_stage: "interview_scheduled",
      notes: "旧备注",
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [interviewJob], error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_description_view") {
        return {
          success: true,
          data: {
            sections: [],
            highlights: [],
            workplace: null,
            recruiter: null,
            clean_text: "",
            empty: true,
          },
          error: null,
        };
      }
      if (command === "job_update_crm") {
        return {
          success: true,
          data: {
            ...interviewJob,
            pipeline_stage: null,
            notes: "新备注",
          },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    const jobTitle = await screen.findByText("资深 Go 工程师");
    const interviewLaneBefore = jobTitle.closest(".kanban-lane") as HTMLElement;
    expect(interviewLaneBefore).toHaveTextContent("约面");

    fireEvent.click(jobTitle);
    const notesInput = await screen.findByDisplayValue("旧备注");
    fireEvent.change(notesInput, { target: { value: "新备注" } });
    fireEvent.blur(notesInput);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "job_update_crm",
        expect.objectContaining({ id: "boss:clear-stage" }),
      ),
    );

    await waitFor(() => {
      const cardEl = screen
        .getAllByText("资深 Go 工程师")
        .find((el) => el.closest(".kanban-lane"));
      const updatedLane = cardEl?.closest(".kanban-lane") as HTMLElement | null;
      expect(updatedLane).not.toBeNull();
      expect(updatedLane).toHaveTextContent("HR 已回复");
    });
  });
});
