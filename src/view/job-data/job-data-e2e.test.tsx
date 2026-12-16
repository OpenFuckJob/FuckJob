import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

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

import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { FakeBackendInit, FakeTauriBackend } from "@/test/fakeTauriBackend";
import JobDataPage from "./index";
import type { JobListItem } from "@/types/job-detail";
import {
  HOUR,
  cleanupJobDataTest,
  formatLocalDateTime,
  makeAnalysis,
  makeJob,
  preloadJobDataLazyViews,
  resetJobDataViewport,
  selectAntdOptionByText,
  setupJobDataBackend,
} from "./job-data-e2e-helpers";

let backend: FakeTauriBackend;

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  backend = setupJobDataBackend(init);
  return backend;
}

beforeAll(async () => {
  await preloadJobDataLazyViews();
}, 30_000);

beforeEach(() => {
  resetJobDataViewport();
});

afterEach(() => {
  cleanupJobDataTest();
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
