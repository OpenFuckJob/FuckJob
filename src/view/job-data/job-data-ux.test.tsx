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
    window.localStorage.removeItem("offerflow.job_saved_views.v1");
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

  it("supports j/k/Arrow/Enter Kanban keyboard triage and guards against editable inputs and modals", async () => {
    const job1 = makeJob({
      id: "boss:kb-1",
      title: "第一岗位",
      company_name: "甲科技",
      effective_stage: "pending",
      created_at: "2026-12-03 10:00:00",
    });
    const job2 = makeJob({
      id: "boss:kb-2",
      title: "第二岗位",
      company_name: "乙科技",
      effective_stage: "applied",
      created_at: "2026-12-02 10:00:00",
    });
    const job3 = makeJob({
      id: "boss:kb-3",
      title: "第三岗位",
      company_name: "丙科技",
      effective_stage: "replied",
      is_reply: true,
      communication_status: "replied",
      created_at: "2026-12-01 10:00:00",
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [job1, job2, job3], error: null };
      }
      if (command === "analysis_list" || command === "job_sync_status" || command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_description_view") {
        return {
          success: true,
          data: { sections: [], highlights: [], workplace: null, recruiter: null, clean_text: "", empty: true },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("第一岗位")).toBeInTheDocument());

    // j focuses first visible card, j again moves to second, ArrowUp/k moves back to first
    fireEvent.keyDown(window, { key: "j" });
    let focusedCard = document.querySelector('[data-keyboard-focused="true"]') as HTMLElement;
    expect(focusedCard).not.toBeNull();
    expect(focusedCard).toHaveClass("job-card--focused");
    expect(focusedCard).toHaveAttribute("data-job-id", "boss:kb-1");

    fireEvent.keyDown(window, { key: "ArrowDown" });
    focusedCard = document.querySelector('[data-keyboard-focused="true"]') as HTMLElement;
    expect(focusedCard).toHaveAttribute("data-job-id", "boss:kb-2");

    // Typing inside search input must NOT move card focus
    const searchInput = screen.getByPlaceholderText("搜索岗位、公司或笔记");
    fireEvent.keyDown(searchInput, { key: "j" });
    expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveAttribute(
      "data-job-id",
      "boss:kb-2",
    );

    // Open a blocking modal dialog (simulating CommandPalette) -> j/Enter ignored
    const fakeModal = document.createElement("div");
    fakeModal.setAttribute("role", "dialog");
    fakeModal.setAttribute("aria-modal", "true");
    document.body.appendChild(fakeModal);
    try {
      fireEvent.keyDown(window, { key: "j" });
      expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveAttribute(
        "data-job-id",
        "boss:kb-2",
      );
      fireEvent.keyDown(window, { key: "Enter" });
      expect(document.querySelector(".job-inspector-drawer")).toBeNull();
    } finally {
      fakeModal.remove();
    }

    // k moves back to first card, then Enter opens Inspector Drawer on it
    fireEvent.keyDown(window, { key: "k" });
    expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveAttribute(
      "data-job-id",
      "boss:kb-1",
    );

    fireEvent.keyDown(window, { key: "Enter" });
    await waitFor(() => expect(document.querySelector(".job-inspector-drawer")).not.toBeNull());
    const drawer = document.querySelector(".job-inspector-drawer") as HTMLElement;
    expect(drawer).toHaveTextContent("第一岗位");
    expect(drawer).toHaveTextContent("1 / 3");
  });

  it("steps through jobs in Inspector Drawer via 上一岗/下一岗 buttons and j/k while flushing unsaved JobBrief edits", async () => {
    const job1 = makeJob({
      id: "boss:step-1",
      title: "步进岗位一",
      company_name: "一公司",
      effective_stage: "applied",
      notes: "旧笔记一",
      created_at: "2026-12-03 10:00:00",
    });
    const job2 = makeJob({
      id: "boss:step-2",
      title: "步进岗位二",
      company_name: "二公司",
      effective_stage: "applied",
      notes: "旧笔记二",
      created_at: "2026-12-02 10:00:00",
    });
    const job3 = makeJob({
      id: "boss:step-3",
      title: "步进岗位三",
      company_name: "三公司",
      effective_stage: "applied",
      notes: "旧笔记三",
      created_at: "2026-12-01 10:00:00",
    });

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [job1, job2, job3], error: null };
      }
      if (command === "analysis_list" || command === "job_sync_status" || command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_description_view") {
        return {
          success: true,
          data: { sections: [], highlights: [], workplace: null, recruiter: null, clean_text: "", empty: true },
          error: null,
        };
      }
      if (command === "job_update_crm") {
        const { id, patch } = args as { id: string; patch: Record<string, unknown> };
        const base = [job1, job2, job3].find((item) => item.id === id) ?? job1;
        return { success: true, data: { ...base, ...patch }, error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    fireEvent.click(await screen.findByText("步进岗位一"));

    const prevBtn = await screen.findByRole("button", { name: "上一岗" });
    const nextBtn = screen.getByRole("button", { name: "下一岗" });
    expect(prevBtn).toBeDisabled();
    expect(nextBtn).not.toBeDisabled();
    expect(screen.getByText("1 / 3")).toBeInTheDocument();

    // Edit note inside JobBrief without waiting for 600ms debounce, then press j to step to job2
    const noteBox = await screen.findByDisplayValue("旧笔记一");
    fireEvent.change(noteBox, { target: { value: "切岗前未保存笔记一" } });
    fireEvent.blur(noteBox);
    (document.activeElement as HTMLElement | null)?.blur?.();

    fireEvent.keyDown(window, { key: "j" });

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: "boss:step-1",
        patch: { notes: "切岗前未保存笔记一" },
      }),
    );
    await waitFor(() => expect(screen.getByText("2 / 3")).toBeInTheDocument());
    expect(screen.getByDisplayValue("旧笔记二")).toBeInTheDocument();

    // Click 下一岗 button to reach 3 / 3 where 下一岗 becomes disabled
    fireEvent.click(screen.getByRole("button", { name: "下一岗" }));
    await waitFor(() => expect(screen.getByText("3 / 3")).toBeInTheDocument());
    expect(screen.getByRole("button", { name: "下一岗" })).toBeDisabled();

    // Press k to return to 2 / 3 and click 上一岗 to return to 1 / 3
    fireEvent.keyDown(window, { key: "k" });
    await waitFor(() => expect(screen.getByText("2 / 3")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "上一岗" }));
    await waitFor(() => expect(screen.getByText("1 / 3")).toBeInTheDocument());
  });

  it("deep full-text search surfaces a chat-only matched job and displays its match field & snippet on the card", async () => {
    const chatMatchedJob = makeJob({
      id: "boss:chat-only",
      title: "后端研发专家",
      company_name: "星河数科",
      notes: null,
      latest_message: "好的收到",
      effective_stage: "replied",
      is_reply: true,
      communication_status: "replied",
    });
    const otherJob = makeJob({
      id: "boss:other",
      title: "产品经理",
      company_name: "无关公司",
      notes: null,
      latest_message: "您好",
      effective_stage: "applied",
    });

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [chatMatchedJob, otherJob], error: null };
      }
      if (command === "analysis_list" || command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "search_job_workspace") {
        const query = (args as { query?: string }).query;
        if (query === "TiKV 事务") {
          return {
            success: true,
            data: [
              {
                job_id: "boss:chat-only",
                title: chatMatchedJob.title,
                company_name: chatMatchedJob.company_name,
                platform: "boss",
                match_field: "chat",
                snippet: "面试官重点考察 TiKV 事务隔离与 Raft 调优",
                score: 88,
                updated_at: chatMatchedJob.updated_at,
              },
            ],
            error: null,
          };
        }
        return { success: true, data: [], error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("后端研发专家")).toBeInTheDocument());

    const searchInput = screen.getByPlaceholderText("搜索岗位、公司或笔记");
    fireEvent.change(searchInput, { target: { value: "TiKV 事务" } });

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("search_job_workspace", {
        query: "TiKV 事务",
        limit: 100,
      }),
    );

    await waitFor(() => expect(screen.getByText("后端研发专家")).toBeInTheDocument());
    expect(screen.queryByText("产品经理")).not.toBeInTheDocument();
    expect(screen.getByText("聊天记录")).toBeInTheDocument();
    expect(screen.getByText("面试官重点考察 TiKV 事务隔离与 Raft 调优")).toBeInTheDocument();

    // Typing a new query immediately ignores stale remote hits during the 180ms debounce window
    fireEvent.change(searchInput, { target: { value: "完全无关的新词" } });
    expect(screen.queryByText("后端研发专家")).not.toBeInTheDocument();
    expect(screen.queryByText("面试官重点考察 TiKV 事务隔离与 Raft 调优")).not.toBeInTheDocument();
  });

  it("ignores hidden AntD drawer dialogs, guards Escape/triage against visible overlays & IME, respects nested buttons, and toggles Kanban selection on Enter", async () => {
    const silentJob = makeJob({
      id: "boss:kb-nested-1",
      title: "核心后端研发",
      company_name: "星河科技",
      effective_stage: "applied",
      created_at: "2026-12-03 10:00:00",
    });
    const secondJob = makeJob({
      id: "boss:kb-nested-2",
      title: "分布式系统专家",
      company_name: "极光科技",
      effective_stage: "applied",
      created_at: "2026-12-02 10:00:00",
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [silentJob, secondJob], error: null };
      }
      if (command === "analysis_list" || command === "job_sync_status" || command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_description_view") {
        return {
          success: true,
          data: { sections: [], highlights: [], workplace: null, recruiter: null, clean_text: "", empty: true },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("核心后端研发")).toBeInTheDocument());

    // 1. A hidden AntD drawer left in DOM must NOT kill keyboard triage
    const hiddenWrapper = document.createElement("div");
    hiddenWrapper.className = "ant-drawer-content-wrapper ant-drawer-content-wrapper-hidden";
    const hiddenDialog = document.createElement("div");
    hiddenDialog.setAttribute("role", "dialog");
    hiddenDialog.setAttribute("aria-modal", "true");
    hiddenWrapper.appendChild(hiddenDialog);
    document.body.appendChild(hiddenWrapper);
    try {
      fireEvent.keyDown(window, { key: "j" });
      expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveAttribute(
        "data-job-id",
        "boss:kb-nested-1",
      );
    } finally {
      hiddenWrapper.remove();
    }

    // 2. IME composition (keyCode 229) must NOT move focus or open Inspector
    fireEvent.keyDown(window, { key: "j", keyCode: 229 });
    expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveAttribute(
      "data-job-id",
      "boss:kb-nested-1",
    );
    fireEvent.keyDown(window, { key: "Enter", keyCode: 229 });
    expect(document.querySelector(".job-inspector-drawer")).toBeNull();

    // 3. Pressing Enter on a nested interactive button inside focused card must NOT hijack into openInspector
    const focusedCard = document.querySelector('[data-keyboard-focused="true"]') as HTMLElement;
    const followupBtn = focusedCard.querySelector(".job-card-followup-btn") as HTMLButtonElement;
    expect(followupBtn).not.toBeNull();
    fireEvent.keyDown(followupBtn, { key: "Enter" });
    expect(document.querySelector(".job-inspector-drawer")).toBeNull();

    // 4. In kanbanSelectMode, Enter toggles checkbox selection instead of opening Inspector
    fireEvent.click(screen.getByRole("button", { name: /批量选择/ }));
    fireEvent.keyDown(window, { key: "Enter" });
    expect(document.querySelector(".job-inspector-drawer")).toBeNull();
    expect(await screen.findByText("已选 · 1")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Enter" });
    await waitFor(() => expect(screen.queryByText("已选 · 1")).not.toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: /退出多选/ }));

    // 5. Open Inspector Drawer; visible dropdown/modal guards Escape so underlying drawer stays open
    fireEvent.keyDown(window, { key: "Enter" });
    await waitFor(() => expect(document.querySelector(".job-inspector-drawer")).not.toBeNull());

    const visibleDropdown = document.createElement("div");
    visibleDropdown.className = "ant-dropdown";
    document.body.appendChild(visibleDropdown);
    try {
      fireEvent.keyDown(window, { key: "Escape" });
      expect(document.querySelector(".job-inspector-drawer")).not.toBeNull();
    } finally {
      visibleDropdown.remove();
    }

    const visibleConfirm = document.createElement("div");
    visibleConfirm.setAttribute("role", "dialog");
    visibleConfirm.setAttribute("aria-modal", "true");
    document.body.appendChild(visibleConfirm);
    try {
      fireEvent.keyDown(window, { key: "Escape" });
      expect(document.querySelector(".job-inspector-drawer")).not.toBeNull();
    } finally {
      visibleConfirm.remove();
    }

    // Once blocking overlays close, Escape closes the Inspector Drawer cleanly
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(document.querySelector(".job-inspector-drawer")).toBeNull());
  });

  it("scopes Table view navigableJobIds to the current visible page", async () => {
    const twentyJobs: JobListItem[] = Array.from({ length: 20 }, (_, idx) => {
      const n = idx + 1;
      return makeJob({
        id: `boss:tbl-${n}`,
        title: `表格岗位-${String(n).padStart(2, "0")}`,
        company_name: `公司-${n}`,
        effective_stage: "applied",
        // Descending created_at order: tbl-20 is first on page 1, tbl-05 is first on page 2
        created_at: `2026-12-01 10:${String(n).padStart(2, "0")}:00`,
      });
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: twentyJobs, error: null };
      }
      if (command === "analysis_list" || command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("表格岗位-20")).toBeInTheDocument());

    fireEvent.click(screen.getByText("表格"));
    await waitFor(() => expect(document.querySelector(".job-data-table")).not.toBeNull());

    // Page 1: j focuses first row on Page 1 (tbl-20)
    fireEvent.keyDown(window, { key: "j" });
    expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveTextContent(
      "表格岗位-20",
    );

    // Switch to Page 2 -> j focuses first visible row on Page 2 (tbl-05), NOT tbl-20
    const page2Item = document.querySelector('.ant-pagination-item-2') as HTMLElement;
    expect(page2Item).not.toBeNull();
    fireEvent.click(page2Item);
    await waitFor(() => expect(screen.getByText("表格岗位-05")).toBeInTheDocument());

    fireEvent.keyDown(window, { key: "j" });
    expect(document.querySelector('[data-keyboard-focused="true"]')).toHaveTextContent(
      "表格岗位-05",
    );
  });

  it("支持自定义标签展示/筛选、保存与套用/删除筛选视图、批量标签操作以及 JobBrief 内联时间冲突告警", async () => {
    const slotA = new Date(Date.now() + 2 * HOUR);
    const slotB = new Date(slotA.getTime() + 30 * 60_000); // 30m gap -> conflict!

    const dreamJob = makeJob({
      id: "boss:tag-1",
      title: "AI 基础设施专家",
      company_name: "星河智能",
      effective_stage: "interview_scheduled",
      pipeline_stage: "interview_scheduled",
      communication_status: "interview_invited",
      is_reply: true,
      tags: ["梦中情司", "内推", "远程优先"],
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: formatLocalDateTime(slotA),
          outcome: "scheduled",
        },
      ],
    });
    const peerConflictJob = makeJob({
      id: "boss:tag-2",
      title: "平台后端工程师",
      company_name: "极光数据",
      effective_stage: "interview_scheduled",
      pipeline_stage: "interview_scheduled",
      communication_status: "interview_invited",
      is_reply: true,
      tags: ["重点跟进"],
      interview_at: formatLocalDateTime(slotB),
    });

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [dreamJob, peerConflictJob], error: null };
      }
      if (command === "analysis_list" || command === "job_sync_status" || command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_description_view") {
        return {
          success: true,
          data: { sections: [], highlights: [], workplace: null, recruiter: null, clean_text: "", empty: true },
          error: null,
        };
      }
      if (command === "job_batch_update_tags") {
        return { success: true, data: (args as { ids: string[] }).ids.length, error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("AI 基础设施专家")).toBeInTheDocument());

    // 1. Kanban card renders up to 2 custom tag pills + "+1" overflow badge
    expect(screen.getByText("梦中情司")).toBeInTheDocument();
    expect(screen.getByText("内推")).toBeInTheDocument();
    expect(screen.getByText("+1")).toBeInTheDocument();

    // 2. Toolbar 面试日程 button displays count and conflict dot
    const agendaBtn = screen.getByRole("button", { name: /面试日程 · 2/ });
    expect(agendaBtn).toHaveClass("is-conflict");

    // 3. Tag filter filters jobs dynamically
    const tagFilterEl = document.querySelector(".job-tag-filter-select") as HTMLElement;
    expect(tagFilterEl).not.toBeNull();
    fireEvent.mouseDown(tagFilterEl.querySelector(".ant-select-selector") ?? tagFilterEl);
    const dreamOption = await screen.findByTitle("梦中情司");
    fireEvent.click(dreamOption);

    await waitFor(() => expect(screen.queryByText("平台后端工程师")).not.toBeInTheDocument());
    expect(screen.getByText("AI 基础设施专家")).toBeInTheDocument();

    // 4. Saved Filter Views: save current view -> reset -> apply saved view -> delete saved view
    fireEvent.click(screen.getByText(/^视图$/));
    const viewNameInput = await screen.findByPlaceholderText("输入视图名称");
    fireEvent.change(viewNameInput, { target: { value: "重点冲刺" } });
    fireEvent.click(screen.getByRole("button", { name: /保\s*存/ }));

    await waitFor(() =>
      expect(window.localStorage.getItem("offerflow.job_saved_views.v1")).toContain("重点冲刺"),
    );
    expect(screen.getByText("已选视图 · 重点冲刺")).toBeInTheDocument();
    // Close popover before interacting with tag filter
    fireEvent.click(screen.getByText("已选视图 · 重点冲刺"));

    // Reset filter back to 全部标签 so both jobs show up
    fireEvent.mouseDown(tagFilterEl.querySelector(".ant-select-selector") ?? tagFilterEl);
    const allTagsOption = await screen.findByTitle("全部标签");
    fireEvent.click(allTagsOption);
    await waitFor(() => expect(screen.getByText("平台后端工程师")).toBeInTheDocument());

    // Re-open 视图 popover and click 重点冲刺 to restore tagFilter
    fireEvent.click(screen.getByText(/^视图$/));
    fireEvent.click(await screen.findByRole("button", { name: "重点冲刺" }));
    await waitFor(() => expect(screen.queryByText("平台后端工程师")).not.toBeInTheDocument());
    expect(screen.getByText("已选视图 · 重点冲刺")).toBeInTheDocument();

    // Delete saved view
    fireEvent.click(screen.getByText("已选视图 · 重点冲刺"));
    fireEvent.click(await screen.findByRole("button", { name: "删除视图 重点冲刺" }));
    await waitFor(() => expect(screen.getByText("暂无已保存视图")).toBeInTheDocument());

    // Close popover before batch actions & opening Inspector
    fireEvent.click(screen.getByText(/^视图$/));

    // 5. Batch tags action invokes job_batch_update_tags
    fireEvent.click(screen.getByRole("button", { name: /批量选择/ }));
    fireEvent.click(screen.getByLabelText("选择 AI 基础设施专家"));
    fireEvent.click(screen.getByRole("button", { name: /批量标签/ }));
    const batchTagSelect = await screen.findByRole("combobox", { name: "批量编辑标签" });
    fireEvent.mouseDown(batchTagSelect);
    fireEvent.click(await screen.findByTitle("已加微信"));
    fireEvent.click(screen.getByRole("button", { name: "添加标签" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_batch_update_tags", {
        ids: ["boss:tag-1"],
        addTags: ["已加微信"],
        removeTags: null,
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: /退出多选/ }));

    // 6. Open Inspector Drawer on dreamJob -> JobBrief displays inline conflict alert naming 极光数据 & time
    fireEvent.click(screen.getByText("AI 基础设施专家"));
    await waitFor(() =>
      expect(screen.getByText(/面试时间冲突 · 与 极光数据/)).toBeInTheDocument(),
    );
    expect(screen.getByText(new RegExp(formatLocalDateTime(slotB)))).toBeInTheDocument();
  });
});
