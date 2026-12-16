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
import {
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import JobDataPage from "./index";
import type { JobListItem } from "@/types/job-detail";
import {
  DAY,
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
