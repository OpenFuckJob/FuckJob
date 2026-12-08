import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", async () => {
  const { tauriCoreMock } = await import("@/test/fakeTauriBackend");
  return tauriCoreMock;
});

vi.mock("@tauri-apps/api/event", async () => {
  const { tauriEventMock } = await import("@/test/fakeTauriBackend");
  return tauriEventMock;
});

vi.mock("@tauri-apps/plugin-dialog", async () => {
  const { tauriDialogMock } = await import("@/test/fakeTauriBackend");
  return tauriDialogMock;
});

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import JobDataPage from "./index";
import type { InterviewJobAnalysis } from "@/types/analysis";
import type { JobListItem } from "@/types/job-detail";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;

let backend: FakeTauriBackend;

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  backend = bindFakeTauriBackend(createFakeTauriBackend(init));
  return backend;
}

function formatLocalDateTime(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1",
    platform: "boss",
    title: "资深前端架构师",
    company_name: "极光科技",
    detail: "负责桌面端与 Web 核心架构设计。",
    salary: "35-50K",
    location: "上海",
    source_url: "https://www.zhipin.com/job_detail/1.html",
    is_reply: false,
    is_send_resume: true,
    created_at: "2026-12-01 10:00:00",
    resume_sent_at: "2026-12-01 10:05:00",
    updated_at: "2026-12-01 10:05:00",
    communication_status: "no_reply",
    effective_stage: "applied",
    unread_count: 0,
    latest_message_received: false,
    latest_message_at: Date.now() - 75 * HOUR,
    ...overrides,
  };
}

function makeAnalysis(
  jobId: string,
  overrides: Partial<InterviewJobAnalysis> = {},
): InterviewJobAnalysis {
  return {
    job_id: jobId,
    analyzed_at: "2026-12-02 10:00:00",
    fit_summary: "核心架构经验与岗位要求高度匹配",
    match_score: 88,
    strengths: ["React 与 Rust 工程化经验丰富"],
    risks: ["需补强超大规模多活设计"],
    skill_matrix: [
      {
        requirement: "精通前端与桌面端架构",
        resume_evidence: "主导过 Tauri 桌面端重构",
        gap: "无明显短板",
        prep_action: "梳理性能优化指标",
      },
    ],
    likely_questions: [
      {
        category: "系统设计",
        question: "如何保障高频状态同步的并发一致性？",
        why: "考察跨进程状态一致性设计",
        answer_outline: "事务锁 + 版本快照 + 幂等合并",
      },
    ],
    questions_to_ask_interviewer: ["团队后续半年的核心技术演进方向？"],
    search_summary: "",
    search_sources: [],
    chat_context: "",
    raw_response: "{}",
    parse_error: null,
    prep_pack: null,
    ...overrides,
  };
}

function selectAntdOptionByText(text: string): void {
  const dropdowns = Array.from(
    document.querySelectorAll(".ant-select-dropdown:not(.ant-select-dropdown-hidden)"),
  );
  for (const dd of dropdowns) {
    const option = Array.from(dd.querySelectorAll(".ant-select-item-option")).find(
      (el) => el.textContent?.includes(text),
    );
    if (option) {
      fireEvent.click(option);
      return;
    }
  }
  throw new Error(`Visible AntD Select option not found: ${text}`);
}

beforeEach(() => {
  Object.defineProperty(window, "innerWidth", {
    value: 1440,
    writable: true,
    configurable: true,
  });
  Object.defineProperty(window, "innerHeight", {
    value: 900,
    writable: true,
    configurable: true,
  });
});

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("CF-10 & CF-19: Kanban, Sorting, Table, Countdown, Windowing, A11y & Offer Trigger", () => {
  it("T1-CF10-01: groups 6 jobs into all 6 lanes and re-orders accurately by match_score and silent_longest", async () => {
    const now = Date.now();
    const sixJobs: JobListItem[] = [
      makeJob({
        id: "boss:p",
        title: "待投递岗位",
        is_send_resume: false,
        effective_stage: "pending",
        pipeline_stage: "pending",
        latest_message_at: null,
      }),
      makeJob({
        id: "boss:a1",
        title: "已投低匹配长沉默",
        effective_stage: "applied",
        pipeline_stage: "applied",
        pre_match_score: 65,
        latest_message_at: now - 120 * HOUR,
      }),
      makeJob({
        id: "boss:a2",
        title: "已投高匹配短沉默",
        effective_stage: "applied",
        pipeline_stage: "applied",
        pre_match_score: 95,
        latest_message_at: now - 52 * HOUR,
        hr_read: true,
      }),
      makeJob({
        id: "boss:r",
        title: "已回复岗位",
        is_reply: true,
        communication_status: "replied",
        effective_stage: "replied",
        pipeline_stage: "replied",
      }),
      makeJob({
        id: "boss:i",
        title: "约面岗位",
        is_reply: true,
        communication_status: "interview_invited",
        effective_stage: "interview_scheduled",
        pipeline_stage: "interview_scheduled",
      }),
      makeJob({
        id: "boss:o",
        title: "Offer岗位",
        is_reply: true,
        communication_status: "replied",
        effective_stage: "offer",
        pipeline_stage: "offer",
        offer_package: { base_monthly_k: 40, months: 15 },
      }),
      makeJob({
        id: "boss:c",
        title: "已婉拒岗位",
        communication_status: "rejected",
        effective_stage: "rejected",
        pipeline_stage: "rejected",
      }),
    ];

    setupBackend({
      jobs: sixJobs,
      analyses: {
        "boss:a2": makeAnalysis("boss:a2", { match_score: 95 }),
        "boss:a1": makeAnalysis("boss:a1", { match_score: 65 }),
      },
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("待投递岗位")).toBeInTheDocument());

    // Expand collapsed closed lane so all 6 lanes are visible
    fireEvent.click(screen.getByRole("button", { name: /展开「已婉拒 \/ 归档」/ }));
    expect(screen.getByText("已婉拒岗位")).toBeInTheDocument();

    const laneTitles = Array.from(document.querySelectorAll(".kanban-lane-title")).map(
      (el) => el.textContent,
    );
    expect(laneTitles).toEqual([
      "已打招呼",
      "已发简历",
      "HR 已回复",
      "约面与面试",
      "Offer",
      "已婉拒 / 归档",
    ]);

    const getAppliedTitles = () => {
      const appliedLane = Array.from(document.querySelectorAll(".kanban-lane")).find((lane) =>
        lane.querySelector(".kanban-lane-title")?.textContent === "已发简历",
      )!;
      return Array.from(appliedLane.querySelectorAll(".job-card-title")).map(
        (el) => el.textContent,
      );
    };

    const sortSelect = screen.getByRole("combobox", { name: "看板排序" });
    fireEvent.mouseDown(sortSelect);
    selectAntdOptionByText("匹配分优先");
    await waitFor(() =>
      expect(getAppliedTitles()).toEqual(["已投高匹配短沉默", "已投低匹配长沉默"]),
    );

    fireEvent.mouseDown(sortSelect);
    selectAntdOptionByText("沉默最久");
    await waitFor(() =>
      expect(getAppliedTitles()).toEqual(["已投高匹配短沉默", "已投低匹配长沉默"]),
    );
    // 已查看未回优先于纯沉默时长：HR 已读的短沉默岗位排前，卡片带「已查看」徽章
    expect(screen.getByText("已查看")).toBeInTheDocument();
  });

  it("T1-CF10-02: toggles 沉默待跟进 pill and renders 沉默 3 天 badge in Table view", async () => {
    const now = Date.now();
    const silentJob = makeJob({
      id: "boss:silent-75",
      title: "沉默三天的岗位",
      latest_message_at: now - 75 * HOUR,
      latest_message_received: false,
    });
    const repliedJob = makeJob({
      id: "boss:replied-1",
      title: "已回复不沉默岗位",
      is_reply: true,
      communication_status: "replied",
      effective_stage: "replied",
      latest_message_at: now - 80 * HOUR,
      latest_message_received: true,
    });
    setupBackend({ jobs: [silentJob, repliedJob] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("沉默三天的岗位")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("tab", { name: /沉默待跟进/ }));
    expect(screen.getByText("沉默三天的岗位")).toBeInTheDocument();
    expect(screen.queryByText("已回复不沉默岗位")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("表格"));
    await waitFor(() => expect(document.querySelector(".job-data-table")).not.toBeNull());
    expect(screen.getByText("沉默 3 天")).toBeInTheDocument();
    expect(screen.queryByText("已回复不沉默岗位")).not.toBeInTheDocument();
  });

  it("T1-CF10-03: Kanban card 「跟进」 shortcut opens Inspector directly on chat tab without card-click conflict", async () => {
    const silentJob = makeJob({
      id: "boss:followup-card",
      title: "跟进快捷按钮岗位",
      latest_message_at: Date.now() - 60 * HOUR,
    });
    setupBackend({ jobs: [silentJob] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("跟进快捷按钮岗位")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "跟进" }));

    await waitFor(() => expect(screen.getByText("跟进话术")).toBeInTheDocument());
    const activeTab = document.querySelector(".inspector-tabs .ant-tabs-tab-active");
    expect(activeTab?.textContent).toContain("沟通记录");
  });

  it("T1-CF10-04: upcoming countdown strip 「面试冲刺」 opens Prep tab and 「进入会议」 calls open_external_url", async () => {
    const upcomingJob = makeJob({
      id: "boss:countdown-1",
      title: "高并发架构师",
      company_name: "星澜云",
      is_reply: true,
      communication_status: "interview_invited",
      effective_stage: "interview_scheduled",
      pipeline_stage: "interview_scheduled",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: formatLocalDateTime(new Date(Date.now() + 2 * HOUR)),
          meeting_link: "https://meeting.tencent.com/j/123",
          outcome: "scheduled",
        },
      ],
    });
    setupBackend({
      isTauri: true,
      jobs: [upcomingJob],
      analyses: {
        [upcomingJob.id]: makeAnalysis(upcomingJob.id, {
          prep_pack: {
            generated_at: "2026-12-02 10:00:00",
            target_round: "一面",
            resume_tailor_diffs: [],
            star_pitches: [],
            salary_anchor: "45W",
            next_round_focus: ["高可用设计"],
            interviewer_questions: [],
            prior_round_feedback_used: false,
          },
        }),
      },
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() =>
      expect(screen.getByText(/下一场面试 · 星澜云/)).toBeInTheDocument(),
    );

    fireEvent.click(screen.getByRole("button", { name: /进入会议/ }));
    await waitFor(() =>
      expect(backend.commandCalls("open_external_url")).toHaveLength(1),
    );
    expect(backend.state.openedExternalUrls).toEqual(["https://meeting.tencent.com/j/123"]);

    fireEvent.click(screen.getByRole("button", { name: /面试冲刺/ }));
    await waitFor(() => expect(screen.getByText("高可用设计")).toBeInTheDocument());
  });

  it("T1-CF10-05: 45-item applied lane windows at 40, 「显示更多」 reveals all, and zero nested interactive controls exist", async () => {
    const fortyFiveJobs = Array.from({ length: 45 }, (_, idx) =>
      makeJob({
        id: `boss:w-${idx}`,
        title: `窗口测试岗位-${idx + 1}`,
        company_name: `公司-${idx + 1}`,
        effective_stage: "applied",
        created_at: `2026-12-01 00:${String(idx).padStart(2, "0")}:00`,
      }),
    );
    setupBackend({ jobs: fortyFiveJobs });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("窗口测试岗位-45")).toBeInTheDocument());
    expect(document.querySelectorAll(".job-card")).toHaveLength(40);

    for (const card of Array.from(document.querySelectorAll(".job-card"))) {
      expect(card.getAttribute("role")).toBeNull();
      const buttons = Array.from(card.querySelectorAll('button, [role="button"]'));
      for (const btn of buttons) {
        expect(btn.querySelector('button, [role="button"], a[href], input, select, textarea')).toBeNull();
      }
    }

    fireEvent.click(screen.getByRole("button", { name: "显示更多 · 剩余 5" }));
    await waitFor(() => expect(document.querySelectorAll(".job-card")).toHaveLength(45));
    expect(screen.queryByRole("button", { name: /显示更多/ })).not.toBeInTheDocument();
  });

  it("T1-CF19-05: 2 offer jobs surface 「Offer 对比 · 2」 trigger using clean · separator", async () => {
    const offer1 = makeJob({
      id: "boss:off-1",
      title: "前端专家A",
      company_name: "甲公司",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 35, months: 15 },
    });
    const offer2 = makeJob({
      id: "boss:off-2",
      title: "前端专家B",
      company_name: "乙公司",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 40, months: 16 },
    });
    setupBackend({ jobs: [offer1, offer2] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("前端专家A")).toBeInTheDocument());
    expect(screen.getByRole("button", { name: "对比 · 2" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "更多操作" }));
    const triggerItem = await screen.findByText("Offer 对比 · 2");
    expect(triggerItem).toBeInTheDocument();

    fireEvent.click(triggerItem);
    await waitFor(() =>
      expect(screen.getAllByText("64.0 万").length).toBeGreaterThanOrEqual(2),
    );
  });

  it("T2-CF10-01: 120 applied + 30 replied jobs window cleanly and 「显示更多」 reveals all 150 cards", async () => {
    const applied120 = Array.from({ length: 120 }, (_, i) =>
      makeJob({
        id: `boss:app-${i}`,
        title: `投递岗-${i + 1}`,
        company_name: `投递司-${i + 1}`,
        effective_stage: "applied",
        created_at: `2026-12-01 ${String(Math.floor(i / 60)).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}:00`,
      }),
    );
    const replied30 = Array.from({ length: 30 }, (_, i) =>
      makeJob({
        id: `boss:rep-${i}`,
        title: `回复岗-${i + 1}`,
        company_name: `回复司-${i + 1}`,
        is_reply: true,
        communication_status: "replied",
        effective_stage: "replied",
        created_at: `2026-12-01 03:${String(i).padStart(2, "0")}:00`,
      }),
    );
    setupBackend({ jobs: [...applied120, ...replied30] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() => expect(screen.getByText("回复岗-30")).toBeInTheDocument());
    // 40 capped in applied + 30 in replied = 70
    expect(document.querySelectorAll(".job-card")).toHaveLength(70);

    fireEvent.click(screen.getByRole("button", { name: "显示更多 · 剩余 80" }));
    await waitFor(() => expect(document.querySelectorAll(".job-card")).toHaveLength(110));

    fireEvent.click(screen.getByRole("button", { name: "显示更多 · 剩余 40" }));
    await waitFor(() => expect(document.querySelectorAll(".job-card")).toHaveLength(150));
    expect(screen.queryByRole("button", { name: /显示更多/ })).not.toBeInTheDocument();
  }, 60_000);

  it("T2-CF10-02: JobKanbanCard DOM subtree has zero nested interactive elements inside button/[role=button]", async () => {
    const job = makeJob({
      id: "boss:a11y",
      title: "可访问性岗位",
      is_reply: false,
      latest_message_at: Date.now() - 60 * HOUR,
      source_url: "https://www.zhipin.com/job_detail/a11y.html",
    });
    setupBackend({ jobs: [job] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("可访问性岗位")).toBeInTheDocument());

    const card = document.querySelector(".job-card") as HTMLElement;
    expect(card).not.toBeNull();
    const interactiveRoots = Array.from(card.querySelectorAll('button, [role="button"]'));
    expect(interactiveRoots.length).toBeGreaterThanOrEqual(3);
    for (const root of interactiveRoots) {
      expect(
        root.querySelector('button, a, [role="button"], input, select, textarea'),
      ).toBeNull();
    }
  });

  it("T2-CF10-03: 1300px viewport renders toolbar, Offer compare, Batch, and More controls cleanly", async () => {
    Object.defineProperty(window, "innerWidth", { value: 1300, configurable: true });
    Object.defineProperty(window, "innerHeight", { value: 820, configurable: true });

    const offerJob = makeJob({
      id: "boss:vp-offer",
      title: "架构师",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 40, months: 15 },
    });
    setupBackend({ jobs: [offerJob] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("架构师")).toBeInTheDocument());

    const toolbar = document.querySelector(".job-toolbar") as HTMLElement;
    const toolbarRight = document.querySelector(".job-toolbar-right") as HTMLElement;
    expect(toolbar).not.toBeNull();
    expect(toolbarRight).not.toBeNull();
    expect(within(toolbarRight).getByPlaceholderText("搜索岗位、公司或笔记")).toBeInTheDocument();
    expect(within(toolbarRight).getByRole("button", { name: /筛选/ })).toBeInTheDocument();
    expect(within(toolbarRight).getByRole("button", { name: /批量选择/ })).toBeInTheDocument();
    expect(within(toolbarRight).getByRole("button", { name: "更多操作" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "对比 · 1" })).toBeInTheDocument();
    expect(window.innerWidth).toBe(1300);
  });

  it("T2-CF10-04: empty search/filter resets cleanly via 「重置筛选」 and focused empty-board 「查看全部」", async () => {
    const job = makeJob({ id: "boss:reset-1", title: "Rust 系统工程师" });
    setupBackend({ jobs: [job] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("Rust 系统工程师")).toBeInTheDocument());

    // 1. Secondary filter + 「重置筛选」
    fireEvent.click(screen.getByRole("button", { name: /筛选/ }));
    const popover = await waitFor(() => {
      const el = document.querySelector(".job-filter-popover");
      expect(el).not.toBeNull();
      return el as HTMLElement;
    });
    const platformCombo = within(popover).getAllByRole("combobox")[0];
    fireEvent.mouseDown(platformCombo);
    selectAntdOptionByText("猎聘");
    await waitFor(() => expect(screen.queryByText("Rust 系统工程师")).not.toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "重置筛选" }));
    await waitFor(() => expect(screen.getByText("Rust 系统工程师")).toBeInTheDocument());

    // 2. Search "xyz_nonexistent" + focused quick filter renders empty state 「查看全部」 restoring list
    fireEvent.change(screen.getByPlaceholderText("搜索岗位、公司或笔记"), {
      target: { value: "xyz_nonexistent" },
    });
    expect(document.querySelectorAll(".job-card")).toHaveLength(0);

    fireEvent.click(screen.getByRole("tab", { name: /沉默待跟进/ }));
    expect(screen.getByText("当前筛选条件下暂无岗位")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "查看全部" }));
    await waitFor(() => expect(screen.getByText("Rust 系统工程师")).toBeInTheDocument());
  });

  it("T2-CF10-05: countdown strip hides 「进入会议」 for unsafe javascript:alert(1) or missing meeting_link", async () => {
    const unsafeUpcoming = makeJob({
      id: "boss:unsafe-cd",
      title: "高危链接面试",
      company_name: "安全测试司",
      is_reply: true,
      communication_status: "interview_invited",
      effective_stage: "interview_scheduled",
      pipeline_stage: "interview_scheduled",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          scheduled_at: formatLocalDateTime(new Date(Date.now() + 2 * HOUR)),
          meeting_link: "javascript:alert(1)",
          outcome: "scheduled",
        },
      ],
    });
    setupBackend({ jobs: [unsafeUpcoming] });

    const { unmount } = render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() =>
      expect(screen.getByText(/下一场面试 · 安全测试司/)).toBeInTheDocument(),
    );
    expect(screen.queryByRole("button", { name: /进入会议/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /面试冲刺/ })).toBeInTheDocument();
    unmount();

    const nullLinkUpcoming = makeJob({
      ...unsafeUpcoming,
      id: "boss:null-cd",
      interview_rounds: [
        {
          id: "r2",
          round_name: "一面",
          scheduled_at: formatLocalDateTime(new Date(Date.now() + 2 * HOUR)),
          meeting_link: null,
          outcome: "scheduled",
        },
      ],
    });
    setupBackend({ jobs: [nullLinkUpcoming] });
    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() =>
      expect(screen.getByText(/下一场面试 · 安全测试司/)).toBeInTheDocument(),
    );
    expect(screen.queryByRole("button", { name: /进入会议/ })).not.toBeInTheDocument();
  });
});

describe("Tier 3 Pairwise Flows (JobData E2E)", () => {
  it("T3-02: Round 1 passed + Round 2 scheduled selects Round 2 on countdown strip and exports Round 2 .ics", async () => {
    const r1Time = formatLocalDateTime(new Date(Date.now() - 2 * DAY));
    const r2Time = formatLocalDateTime(new Date(Date.now() + 25 * 60_000));
    const job = makeJob({
      id: "boss:t3-02",
      title: "多轮架构师",
      company_name: "星河智能",
      is_reply: true,
      communication_status: "interview_invited",
      effective_stage: "interviewing",
      pipeline_stage: "interviewing",
      interview_at: null,
      interview_rounds: [
        { id: "r1", round_name: "一面", scheduled_at: r1Time, outcome: "passed" },
        {
          id: "r2",
          round_name: "二面",
          scheduled_at: r2Time,
          meeting_link: "https://vc.feishu.cn/j/888",
          outcome: "scheduled",
        },
      ],
    });
    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/round2.ics",
      jobs: [job],
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() =>
      expect(screen.getByText(/下一场面试 · 星河智能/)).toBeInTheDocument(),
    );
    const strip = document.querySelector(".interview-countdown-strip")!;
    expect(strip.textContent).toContain("二面");
    expect(strip.textContent).not.toContain("一面");
    expect(within(strip as HTMLElement).getByRole("button", { name: /进入会议/ })).toBeInTheDocument();
    expect(within(strip as HTMLElement).getByRole("button", { name: /面试冲刺/ })).toBeInTheDocument();

    fireEvent.click(within(strip as HTMLElement).getByRole("button", { name: /导出 \.ics/ }));
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    const icsContent = backend.state.writtenFiles["/tmp/round2.ics"];
    expect(icsContent).toContain("BEGIN:VALARM");
    expect(icsContent).toContain("TRIGGER:-PT30M");
    expect(icsContent).toContain("二面");
    expect(icsContent).toContain("https://vc.feishu.cn/j/888");
  });

  it("T3-03: Table silent badge -> Kanban 「跟进」 -> ChatThread 「补充亮点」 strictly read-only", async () => {
    const silentJob = makeJob({
      id: "boss:t3-03",
      title: "沉默跟进岗",
      latest_message_at: Date.now() - 52 * HOUR,
    });
    setupBackend({ jobs: [silentJob] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("沉默跟进岗")).toBeInTheDocument());

    fireEvent.click(screen.getByText("表格"));
    await waitFor(() => expect(screen.getByText("沉默 2 天")).toBeInTheDocument());

    fireEvent.click(screen.getByText("看板"));
    await waitFor(() => expect(screen.getByRole("button", { name: "跟进" })).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "跟进" }));

    await waitFor(() => expect(screen.getByRole("button", { name: "补充亮点" })).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "补充亮点" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());
    expect(backend.commandCalls("start_job_task")).toHaveLength(0);
  });

  it("T3-04: ChatThread polite_decline copy + 「标记为已婉拒」 moves card to rejected and clears silent status", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const silentJob = makeJob({
      id: "boss:t3-04",
      title: "婉拒闭环岗",
      latest_message_at: Date.now() - 72 * HOUR,
    });
    setupBackend({ jobs: [silentJob] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("婉拒闭环岗")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "跟进" }));
    fireEvent.click(await screen.findByRole("button", { name: "礼貌婉拒" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    fireEvent.click(await screen.findByRole("button", { name: "标记为已婉拒" }));

    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    expect(backend.state.jobs[0]?.pipeline_stage).toBe("rejected");

    // Silent pill count becomes 0
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: /沉默待跟进/ }).textContent).toContain("0"),
    );
  });

  it("T3-16: JobBrief Round 1 passed feedback -> AnalysisReport Prep tab generates 二面 pack -> exports .md", async () => {
    const job = makeJob({
      id: "boss:t3-16",
      title: "冲刺包联动岗",
      is_reply: true,
      communication_status: "interview_invited",
      effective_stage: "interviewing",
      pipeline_stage: "interviewing",
    });
    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/t3-16-prep.md",
      jobs: [job],
      analyses: { [job.id]: makeAnalysis(job.id) },
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    fireEvent.click(await screen.findByText("冲刺包联动岗"));

    // Add Round 1 passed + notes in JobBrief
    fireEvent.click(await screen.findByRole("button", { name: /添加面试轮次/ }));
    const outcomeCombo = screen.getByRole("combobox", { name: "结果" });
    fireEvent.mouseDown(outcomeCombo);
    selectAntdOptionByText("通过");
    fireEvent.change(screen.getByLabelText("轮次复盘"), {
      target: { value: "一面深挖了分布式锁与缓存一致性" },
    });
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));

    // Switch to 面试分析 -> 面试冲刺包
    fireEvent.click(screen.getByRole("tab", { name: /面试分析/ }));
    fireEvent.click(await screen.findByRole("tab", { name: "面试冲刺包" }));

    // Select 二面 & generate
    const roundSelect = screen.getByRole("combobox", { name: "目标轮次" });
    fireEvent.mouseDown(roundSelect);
    await waitFor(() => selectAntdOptionByText("二面"));
    const prepToolbar = document.querySelector(".prep-pack-toolbar") as HTMLElement;
    fireEvent.click(within(prepToolbar).getByRole("button", { name: /生成冲刺包/ }));

    await waitFor(() =>
      expect(screen.queryByText("已结合历史轮次复盘")).not.toBeNull(),
    );
    expect(backend.commandCalls("job_generate_interview_prep")).toHaveLength(1);
    expect(backend.commandCalls("job_generate_interview_prep")[0]?.args).toEqual({
      jobId: job.id,
      targetRound: "二面",
    });

    fireEvent.click(within(prepToolbar).getByRole("button", { name: /导出 Markdown 文件/ }));
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    const md = backend.state.writtenFiles["/tmp/t3-16-prep.md"];
    expect(md).toContain("高并发架构治理");
    expect(md).toContain("主导跨平台核心链路稳定性与性能优化");
  });

  it("T3-22: changing stage to offer in Inspector syncs JobBrief to reveal Offer editor without clobbering notes", async () => {
    const job = makeJob({
      id: "boss:t3-22",
      title: "阶段联动Offer岗",
      notes: "已有重要面试复盘",
      effective_stage: "applied",
    });
    setupBackend({ jobs: [job] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    fireEvent.click(await screen.findByText("阶段联动Offer岗"));

    await waitFor(() =>
      expect(screen.getByDisplayValue("已有重要面试复盘")).toBeInTheDocument(),
    );
    expect(screen.queryByLabelText("月薪")).not.toBeInTheDocument();

    const headerControls = document.querySelector(".inspector-header-controls") as HTMLElement;
    const stageSelect = within(headerControls).getByRole("combobox");
    fireEvent.mouseDown(stageSelect);
    selectAntdOptionByText("已拿 Offer");

    await waitFor(() => expect(screen.getByLabelText("月薪")).toBeInTheDocument());
    expect(screen.getByDisplayValue("已有重要面试复盘")).toBeInTheDocument();
  });

  it("T3-24: sync_platform_status moves silent job out of 沉默待跟进 into 未读优先", async () => {
    const job = makeJob({
      id: "boss:t3-24",
      title: "同步刷新岗位",
      latest_message_at: Date.now() - 72 * HOUR,
      latest_message_received: false,
      unread_count: 0,
      is_reply: false,
    });
    setupBackend({ jobs: [job] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("同步刷新岗位")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("tab", { name: /沉默待跟进/ }));
    expect(screen.getByText("同步刷新岗位")).toBeInTheDocument();

    // Simulate incoming HR reply on backend before sync
    backend.state.jobs[0] = {
      ...backend.state.jobs[0],
      unread_count: 1,
      is_reply: true,
      latest_message_received: true,
      latest_message: "周四方便一面吗？",
      communication_status: "replied",
      effective_stage: "replied",
    };

    fireEvent.click(screen.getByRole("button", { name: /同步状态/ }));
    await waitFor(() =>
      expect(backend.commandCalls("sync_platform_status")).toHaveLength(1),
    );
    await waitFor(() =>
      expect(screen.queryByText("同步刷新岗位")).not.toBeInTheDocument(),
    );

    fireEvent.click(screen.getByRole("tab", { name: /未读优先/ }));
    expect(screen.getByText("同步刷新岗位")).toBeInTheDocument();
  });

  it("T3-25: link-only hint -> enter interview time -> ChatThread confirm_interview uses saved time cleanly", async () => {
    const job = makeJob({
      id: "boss:t3-25",
      title: "链接恢复岗位",
      company_name: "微光数据",
      is_reply: true,
      communication_status: "replied",
      effective_stage: "replied",
      extracted_interview_hint: {
        suggested_time: "",
        meeting_link: "https://meeting.tencent.com/j/777",
        source_excerpt: "腾讯会议 https://meeting.tencent.com/j/777",
      },
    });
    setupBackend({ jobs: [job] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    fireEvent.click(await screen.findByText("链接恢复岗位"));

    await waitFor(() => expect(screen.getByText("识别到会议链接")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "填入会议链接" }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));

    fireEvent.change(
      screen.getByPlaceholderText("例如：本周四 14:30 一面 · 腾讯会议"),
      { target: { value: "2026-12-10 15:00" } },
    );
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(2));

    fireEvent.click(screen.getByRole("tab", { name: /沟通记录/ }));
    fireEvent.click(await screen.findByRole("button", { name: "确认面试" }));

    await waitFor(() =>
      expect(backend.commandCalls("draft_followup_result")).toHaveLength(1),
    );
    const textarea = screen.getByPlaceholderText("选择上方场景生成话术，或直接输入") as HTMLTextAreaElement;
    expect(textarea.value).toContain("2026-12-10 15:00");
    expect(textarea.value).not.toMatch(/\[.*\]/);
    expect(backend.commandCalls("start_job_task")).toHaveLength(0);
  });

  it("T3-28: 1300px viewport with 2 offers + OfferComparisonDrawer uses clean · separators", async () => {
    Object.defineProperty(window, "innerWidth", { value: 1300, configurable: true });
    const offerA = makeJob({
      id: "boss:t3-28-a",
      title: "Offer岗A",
      company_name: "云图A",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 36, months: 15 },
    });
    const offerB = makeJob({
      id: "boss:t3-28-b",
      title: "Offer岗B",
      company_name: "云图B",
      effective_stage: "offer",
      pipeline_stage: "offer",
      offer_package: { base_monthly_k: 42, months: 16 },
    });
    setupBackend({ jobs: [offerA, offerB] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    const compareBtn = await screen.findByRole("button", { name: "对比 · 2" });
    fireEvent.click(compareBtn);

    await waitFor(() => expect(screen.getByText("Offer 对比 · 2")).toBeInTheDocument());
    expect(screen.getByText("已填年包 2 份")).toBeInTheDocument();
  });
});

describe("Tier 4 Real-World Job-Data Workflows", () => {
  it("T4-03: meeting-link-only recovery -> confirmed time -> overwrite-guarded draft -> copy + open zhipin + mark scheduled (0 auto-send)", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const job = makeJob({
      id: "boss:t4-03",
      title: "全栈技术专家",
      company_name: "深蓝智能",
      source_url: "https://www.zhipin.com/job_detail/t4-03.html",
      is_reply: true,
      communication_status: "replied",
      effective_stage: "replied",
      extracted_interview_hint: {
        suggested_time: "",
        meeting_link: "https://meeting.tencent.com/j/777",
        source_excerpt: "请点击腾讯会议 https://meeting.tencent.com/j/777",
      },
    });
    setupBackend({ jobs: [job] });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    fireEvent.click(await screen.findByText("全栈技术专家"));

    // 1. Apply link-only hint & save confirmed time (auto-promotes replied -> interview_scheduled)
    fireEvent.click(await screen.findByRole("button", { name: "填入会议链接" }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    expect(backend.state.jobs[0]?.pipeline_stage).toBe("interview_scheduled");

    fireEvent.change(
      screen.getByPlaceholderText("例如：本周四 14:30 一面 · 腾讯会议"),
      { target: { value: "2026-12-10 15:00" } },
    );
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(2));

    // 2. Switch to ChatThread -> confirm_interview -> edit -> test overwrite guard -> copy -> open zhipin
    fireEvent.click(screen.getByRole("tab", { name: /沟通记录/ }));
    fireEvent.click(await screen.findByRole("button", { name: "确认面试" }));
    const textarea = screen.getByPlaceholderText("选择上方场景生成话术，或直接输入") as HTMLTextAreaElement;
    await waitFor(() => expect(textarea.value).toContain("2026-12-10 15:00"));

    fireEvent.change(textarea, { target: { value: "您好，我已确认 2026-12-10 15:00 参加腾讯会议面试。" } });
    fireEvent.click(screen.getByRole("button", { name: "礼貌跟进" }));
    expect(screen.getByRole("button", { name: "确认覆盖" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "保留编辑" }));
    expect(textarea.value).toBe("您好，我已确认 2026-12-10 15:00 参加腾讯会议面试。");

    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: /打开原平台回复/ }));
    await waitFor(() =>
      expect(backend.state.openedExternalUrls).toEqual([
        "https://www.zhipin.com/job_detail/t4-03.html",
      ]),
    );

    expect(backend.state.jobs[0]?.pipeline_stage).toBe("interview_scheduled");
    expect(backend.commandCalls("start_job_task")).toHaveLength(0);
  });

  it("T4-04: silent follow-up radar triage (5 jobs) -> Table badge -> Liepin highlight copy/open -> polite decline -> rejected", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const now = Date.now();
    const silentJobs: JobListItem[] = [
      makeJob({
        id: "liepin:t4-04-1",
        platform: "liepin",
        title: "猎聘架构师",
        company_name: "星云互联",
        source_url: "https://www.liepin.com/job/t4-04-1.shtml",
        latest_message_at: now - 75 * HOUR,
      }),
      makeJob({
        id: "boss:t4-04-2",
        title: "BOSS前端专家",
        company_name: "海浪科技",
        source_url: "https://www.zhipin.com/job_detail/t4-04-2.html",
        latest_message_at: now - 60 * HOUR,
      }),
      ...Array.from({ length: 3 }, (_, idx) =>
        makeJob({
          id: `boss:t4-04-extra-${idx}`,
          title: `沉默岗-${idx + 3}`,
          company_name: `沉默司-${idx + 3}`,
          latest_message_at: now - 55 * HOUR,
        }),
      ),
    ];
    setupBackend({ jobs: silentJobs });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} requestedQuickFilter="silent" />);
    await waitFor(() => expect(screen.getByText("猎聘架构师")).toBeInTheDocument());

    // Table view shows 沉默 N 天 on all 5 silent jobs
    fireEvent.click(screen.getByText("表格"));
    await waitFor(() => expect(document.querySelector(".job-data-table")).not.toBeNull());
    expect(screen.getAllByText(/沉默 [23] 天/).length).toBeGreaterThanOrEqual(5);

    // Back to Kanban -> click 跟进 on first silent card -> 补充亮点 + copy + open Liepin
    fireEvent.click(screen.getByText("看板"));
    const followupBtns = await screen.findAllByRole("button", { name: "跟进" });
    fireEvent.click(followupBtns[0]);
    fireEvent.click(await screen.findByRole("button", { name: "补充亮点" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    fireEvent.click(screen.getByRole("button", { name: /打开原平台回复/ }));
    await waitFor(() => expect(backend.state.openedExternalUrls.length).toBe(1));

    // Switch to polite_decline -> copy -> 标记为已婉拒
    fireEvent.click(screen.getByRole("button", { name: "礼貌婉拒" }));
    await waitFor(() => expect(backend.commandCalls("draft_followup_result")).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    fireEvent.click(await screen.findByRole("button", { name: "标记为已婉拒" }));

    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    expect(backend.state.jobs.some((j) => j.pipeline_stage === "rejected")).toBe(true);
    expect(backend.commandCalls("start_job_task")).toHaveLength(0);
  });

  it("T4-05: countdown 「面试冲刺」 -> concurrent job_analyze + job_generate_interview_prep -> atomic .md export", async () => {
    const job = makeJob({
      id: "boss:t4-05",
      title: "核心服务端架构师",
      company_name: "天际线科技",
      is_reply: true,
      communication_status: "interview_invited",
      effective_stage: "interviewing",
      pipeline_stage: "interviewing",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          outcome: "passed",
          notes: "一面重点问了缓存雪崩与分库分表",
        },
        {
          id: "r2",
          round_name: "二面",
          scheduled_at: formatLocalDateTime(new Date(Date.now() + 4 * HOUR)),
          meeting_link: "https://meeting.tencent.com/j/t405",
          outcome: "scheduled",
        },
      ],
    });
    const shadow = createFakeTauriBackend({ isTauri: true, jobs: [job] });
    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/t4-05-prep.md",
      jobs: [job],
    });

    let resolveAnalyze!: () => void;
    let resolvePrep!: () => void;

    backend.setCommandOverride("job_analyze", async (args) => {
      const res = await shadow.invoke("job_analyze", args);
      return await new Promise((resolve) => {
        resolveAnalyze = () => resolve(res as never);
      });
    });
    backend.setCommandOverride("job_generate_interview_prep", async (args) => {
      const res = await shadow.invoke("job_generate_interview_prep", args);
      return await new Promise((resolve) => {
        resolvePrep = () => resolve(res as never);
      });
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    await waitFor(() =>
      expect(screen.queryByText(/下一场面试 · 天际线科技/)).not.toBeNull(),
    );
    fireEvent.click(screen.getByRole("button", { name: /面试冲刺/ }));

    await waitFor(() =>
      expect(screen.queryByRole("button", { name: /生成冲刺包/ })).not.toBeNull(),
    );

    // Concurrently trigger job_analyze and job_generate_interview_prep
    fireEvent.click(screen.getByRole("button", { name: /开始分析/ }));
    fireEvent.click(screen.getByRole("button", { name: /生成冲刺包/ }));

    await waitFor(() => {
      expect(typeof resolveAnalyze).toBe("function");
      expect(typeof resolvePrep).toBe("function");
    });

    resolveAnalyze();
    resolvePrep();

    await waitFor(() =>
      expect(screen.queryByText("已结合历史轮次复盘")).not.toBeNull(),
    );
    expect(screen.getByText("高并发架构治理")).toBeInTheDocument();

    const prepToolbar = document.querySelector(".prep-pack-toolbar") as HTMLElement;
    fireEvent.click(within(prepToolbar).getByRole("button", { name: /导出 Markdown 文件/ }));
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    const md = backend.state.writtenFiles["/tmp/t4-05-prep.md"];
    expect(md).toContain("高并发架构治理");
    expect(md).toContain("建议锚定总包 50W+");

    // Verify overview tab also preserved analysis
    fireEvent.click(screen.getByRole("tab", { name: "分析概览" }));
    expect(screen.getByText(/天际线科技 · 核心服务端架构师 高度匹配/)).toBeInTheDocument();
  });

  it(
    "T4-07: high-volume Kanban at 1300px, windowing 「显示更多」, batch blacklist dedup & stale archiving protection",
    async () => {
    Object.defineProperty(window, "innerWidth", { value: 1300, configurable: true });
    const now = Date.now();
    const staleApplied85: JobListItem[] = Array.from({ length: 85 }, (_, idx) =>
      makeJob({
        id: `boss:t4-07-app-${idx}`,
        title: `高容量投递-${idx + 1}`,
        company_name:
          idx === 0
            ? "星辰科技（深圳）"
            : idx === 1
              ? "星辰科技有限公司"
              : idx === 2
                ? "极光云（上海）"
                : `批量公司-${idx + 1}`,
        effective_stage: "applied",
        is_reply: false,
        latest_message_at: now - 20 * DAY,
        created_at: `2026-11-01 ${String(Math.floor(idx / 60)).padStart(2, "0")}:${String(idx % 60).padStart(2, "0")}:00`,
      }),
    );
    const replied5: JobListItem[] = Array.from({ length: 5 }, (_, idx) =>
      makeJob({
        id: `boss:t4-07-rep-${idx}`,
        title: `受保护回复-${idx + 1}`,
        company_name: `回复司-${idx + 1}`,
        is_reply: true,
        communication_status: "replied",
        effective_stage: "replied",
        latest_message_at: now - 20 * DAY,
        created_at: `2026-11-02 00:${String(idx).padStart(2, "0")}:00`,
      }),
    );
    const interview5: JobListItem[] = Array.from({ length: 5 }, (_, idx) =>
      makeJob({
        id: `boss:t4-07-iv-${idx}`,
        title: `受保护约面-${idx + 1}`,
        company_name: `约面司-${idx + 1}`,
        is_reply: true,
        communication_status: "interview_invited",
        effective_stage: "interview_scheduled",
        latest_message_at: now - 20 * DAY,
        interview_rounds: [
          {
            id: `r-${idx}`,
            round_name: "一面",
            scheduled_at: formatLocalDateTime(new Date(now + (idx + 1) * DAY)),
            outcome: "scheduled",
          },
        ],
        created_at: `2026-11-03 00:${String(idx).padStart(2, "0")}:00`,
      }),
    );

    setupBackend({ jobs: [...staleApplied85, ...replied5, ...interview5] });
    const onConfigRefresh = vi.fn();

    render(
      <JobDataPage
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onConfigRefresh={onConfigRefresh}
      />,
    );

    // 40 applied + 5 replied + 5 interview = 50 initially rendered cards
    await waitFor(() => expect(screen.getByText("受保护约面-5")).toBeInTheDocument());
    expect(document.querySelectorAll(".job-card")).toHaveLength(50);
    expect(screen.getByRole("button", { name: "显示更多 · 剩余 45" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "显示更多 · 剩余 45" }));
    await waitFor(() => expect(document.querySelectorAll(".job-card")).toHaveLength(90));
    fireEvent.click(screen.getByRole("button", { name: "显示更多 · 剩余 5" }));
    await waitFor(() => expect(document.querySelectorAll(".job-card")).toHaveLength(95));

    // Batch blacklist normalized companies (星辰科技（深圳）, 星辰科技有限公司, 极光云（上海） -> 2 unique)
    fireEvent.click(screen.getByRole("button", { name: /批量选择/ }));
    fireEvent.click(screen.getByLabelText("选择 高容量投递-1"));
    fireEvent.click(screen.getByLabelText("选择 高容量投递-2"));
    fireEvent.click(screen.getByLabelText("选择 高容量投递-3"));

    fireEvent.click(screen.getByRole("button", { name: /批量拉黑公司/ }));
    fireEvent.click(await screen.findByRole("button", { name: "确认拉黑" }));

    await waitFor(() =>
      expect(backend.commandCalls("job_batch_blacklist_companies")).toHaveLength(1),
    );
    expect(backend.state.config.global_company_blacklist).toEqual(["星辰科技", "极光云"]);
    expect(onConfigRefresh).toHaveBeenCalled();

    // Archive 14d stale jobs: archives all 85 stale applied, protects 5 replied + 5 interview
    fireEvent.click(screen.getByRole("button", { name: "更多操作" }));
    const archiveMenuItem = await screen.findByText("归档 14 天未回复");
    fireEvent.click(archiveMenuItem.closest("li") ?? archiveMenuItem);
    const confirmArchiveLabel = await screen.findByText("确认归档", {}, { timeout: 5000 });
    fireEvent.click(confirmArchiveLabel.closest("button") ?? confirmArchiveLabel);

    await waitFor(() =>
      expect(backend.commandCalls("job_archive_stale")).toHaveLength(1),
    );
    await waitFor(() =>
      expect(screen.getByText("已归档 85 条过期岗位")).toBeInTheDocument(),
    );
    expect(
      backend.state.jobs.filter((j) => j.effective_stage === "archived"),
    ).toHaveLength(85);
    expect(
      backend.state.jobs.filter((j) => j.effective_stage === "replied"),
    ).toHaveLength(5);
    expect(
      backend.state.jobs.filter((j) => j.effective_stage === "interview_scheduled"),
    ).toHaveLength(5);
  },
  60_000,
);

  it("GAP-02: prep-pack-only shell keeps pre_match_score badge/sorting, classifies as not_analyzed, and shows Empty in OverviewTab", async () => {
    const prepOnlyJob = makeJob({
      id: "boss:prep-shell",
      title: "冲刺包空壳岗位",
      company_name: "微光智能",
      pre_match_score: 88,
      effective_stage: "interview_scheduled",
      communication_status: "interview_invited",
    });
    const unanalyzedLow = makeJob({
      id: "boss:low-pre",
      title: "低初筛对比岗位",
      company_name: "普通公司",
      pre_match_score: 52,
      effective_stage: "interview_scheduled",
      communication_status: "interview_invited",
    });
    const prepShellAnalysis = makeAnalysis("boss:prep-shell", {
      fit_summary: "",
      match_score: 0,
      strengths: [],
      risks: [],
      skill_matrix: [],
      likely_questions: [],
      questions_to_ask_interviewer: [],
      parse_error: null,
      prep_pack: {
        generated_at: "2026-12-02 12:00:00",
        target_round: "一面",
        resume_tailor_diffs: [],
        star_pitches: [
          {
            topic: "并发系统调优",
            situation: "S",
            task: "T",
            action: "A",
            result: "R",
            pitch_2min: "口述稿",
          },
        ],
        salary_anchor: "45W",
        next_round_focus: ["架构权衡"],
        interviewer_questions: [],
        prior_round_feedback_used: false,
      },
    });

    setupBackend({
      jobs: [unanalyzedLow, prepOnlyJob],
      analyses: { [prepOnlyJob.id]: prepShellAnalysis },
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);

    // Kanban displays 初筛 88 (never 0 分)
    await waitFor(() => expect(screen.getByText("冲刺包空壳岗位")).toBeInTheDocument());
    expect(screen.getByText("初筛 88")).toBeInTheDocument();
    expect(screen.queryByText("0 分")).not.toBeInTheDocument();

    // Kanban match_score sort orders 88 above 52 (not 0 below 52)
    const sortSelect = screen.getByRole("combobox", { name: "看板排序" });
    fireEvent.mouseDown(sortSelect);
    selectAntdOptionByText("匹配分优先");
    await waitFor(() => {
      const cards = Array.from(document.querySelectorAll(".job-card"));
      expect(cards[0].textContent).toContain("冲刺包空壳岗位");
      expect(cards[1].textContent).toContain("低初筛对比岗位");
    });

    // Filter "已分析" excludes prep-only shell; "未分析" includes it
    fireEvent.click(screen.getByRole("button", { name: /筛选/ }));
    const filterPopover = await waitFor(() => {
      const pop = document.querySelector(".job-filter-popover:not(.ant-popover-hidden)") as HTMLElement | null;
      expect(pop).toBeTruthy();
      return pop!;
    });
    const filterSelects = within(filterPopover).getAllByRole("combobox");
    const analysisSelect = filterSelects[filterSelects.length - 1];
    fireEvent.mouseDown(analysisSelect);
    selectAntdOptionByText("已分析");
    await waitFor(() => {
      expect(screen.queryByText("冲刺包空壳岗位")).not.toBeInTheDocument();
    });

    fireEvent.mouseDown(analysisSelect);
    selectAntdOptionByText("未分析");
    await waitFor(() => {
      expect(screen.getByText("冲刺包空壳岗位")).toBeInTheDocument();
    });

    // Open inspector: tab says "面试分析" (not "面试分析 · 0"), JobBrief shows 初筛 88, Overview shows Empty + 开始分析, Prep tab renders pack
    fireEvent.click(screen.getByText("冲刺包空壳岗位"));
    const inspector = await waitFor(() => {
      const el = document.querySelector(".job-inspector-drawer") as HTMLElement | null;
      expect(el).toBeTruthy();
      return el!;
    });
    expect(within(inspector).getByRole("tab", { name: "面试分析" })).toBeInTheDocument();
    expect(within(inspector).queryByRole("tab", { name: /面试分析 · 0/ })).not.toBeInTheDocument();
    expect(within(inspector).getByText("初筛 88")).toBeInTheDocument();
    expect(within(inspector).queryByText(/匹配 0 分/)).not.toBeInTheDocument();

    fireEvent.click(within(inspector).getByRole("tab", { name: "面试分析" }));
    expect(await within(inspector).findByText("暂未进行分析，点击右上角按钮开始")).toBeInTheDocument();
    expect(within(inspector).getByRole("button", { name: /开始分析/ })).toBeInTheDocument();

    fireEvent.click(within(inspector).getByRole("tab", { name: "面试冲刺包" }));
    expect(await within(inspector).findByText("并发系统调优")).toBeInTheDocument();
  });
});
