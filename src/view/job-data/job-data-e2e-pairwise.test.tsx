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
