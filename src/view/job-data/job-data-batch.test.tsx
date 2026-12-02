import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", async () => {
  const { tauriCoreMock } = await import("@/test/fakeTauriBackend");
  return {
    invoke: vi.fn((cmd: string, args?: unknown) =>
      tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
    ),
    isTauri: () => tauriCoreMock.isTauri(),
  };
});

vi.mock("@tauri-apps/api/event", async () => {
  const { tauriEventMock } = await import("@/test/fakeTauriBackend");
  return tauriEventMock;
});

vi.mock("@tauri-apps/plugin-dialog", async () => {
  const { tauriDialogMock } = await import("@/test/fakeTauriBackend");
  return tauriDialogMock;
});

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";
import { invoke } from "@tauri-apps/api/core";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  tauriCoreMock,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import JobDataPage, { parseSalaryMonthlyK } from "./index";
import type { JobListItem } from "../../types/job-detail";
import type { InterviewJobAnalysis } from "../../types/analysis";

let backend: FakeTauriBackend;

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  backend = bindFakeTauriBackend(createFakeTauriBackend(init));
  vi.mocked(invoke).mockImplementation((cmd, args) =>
    tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
  );
  return backend;
}

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.restoreAllMocks();
});

const now = Date.now();
const HOUR = 3_600_000;

const sampleJobs: JobListItem[] = [
  {
    id: "boss:1",
    platform: "boss",
    title: "后端研发专家",
    company_name: "甲公司",
    detail: "",
    salary: "20-30K",
    location: "北京",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 09:00:00",
    resume_sent_at: "2026-12-01 09:05:00",
    updated_at: "2026-12-01 10:00:00",
    communication_status: "replied",
    effective_stage: "replied",
    unread_count: 0,
    latest_message: "好的收到",
    latest_message_at: now - 2 * HOUR,
    pre_match_score: 92,
  },
  {
    id: "boss:2",
    platform: "boss",
    title: "AI 系统架构师",
    company_name: "乙公司",
    detail: "",
    salary: "40-60K·16薪",
    location: "上海",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 08:00:00",
    resume_sent_at: "2026-12-01 08:05:00",
    updated_at: "2026-12-01 12:00:00",
    communication_status: "replied",
    effective_stage: "replied",
    unread_count: 2,
    latest_message: "明天下午方便聊吗？",
    latest_message_at: now - 10 * HOUR,
    pre_match_score: 70,
  },
];

const sampleAnalyses: InterviewJobAnalysis[] = [
  {
    job_id: "boss:1",
    analyzed_at: "2026-12-01 11:00:00",
    fit_summary: "高匹配",
    match_score: 94,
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
  },
];

describe("JobDataPage Kanban batch CRM & sorting", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("支持看板多选批量改阶段、批量归档、批量拉黑公司（刷新配置）以及一键归档 14 天未回复", async () => {
    const onConfigRefresh = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: sampleJobs, error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: sampleAnalyses, error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_batch_update_stage") {
        return { success: true, data: 2, error: null };
      }
      if (command === "job_batch_blacklist_companies") {
        return { success: true, data: 2, error: null };
      }
      if (command === "job_archive_stale") {
        return { success: true, data: 5, error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(
      <JobDataPage
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onConfigRefresh={onConfigRefresh}
      />,
    );

    await waitFor(() => expect(screen.getByText("后端研发专家")).toBeInTheDocument());

    // 开启看板多选模式并勾选两张卡片
    fireEvent.click(screen.getByRole("button", { name: /批量选择/ }));
    fireEvent.click(screen.getByLabelText("选择 后端研发专家"));
    fireEvent.click(screen.getByLabelText("选择 AI 系统架构师"));

    expect(screen.getByText("已选 · 2")).toBeInTheDocument();

    // 批量改阶段 -> 已约面
    fireEvent.click(screen.getByRole("button", { name: /批量改阶段/ }));
    fireEvent.click(await screen.findByText("已约面"));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_batch_update_stage", {
        jobIds: expect.arrayContaining(["boss:1", "boss:2"]),
        stage: "interview_scheduled",
      }),
    );

    // 重新勾选后测试批量归档
    fireEvent.click(screen.getByLabelText("选择 后端研发专家"));
    fireEvent.click(screen.getByRole("button", { name: /批量归档/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_batch_update_stage", {
        jobIds: ["boss:1"],
        stage: "archived",
      }),
    );

    // 重新勾选后测试批量拉黑公司并刷新配置
    fireEvent.click(screen.getByLabelText("选择 后端研发专家"));
    fireEvent.click(screen.getByRole("button", { name: /批量拉黑公司/ }));
    fireEvent.click(await screen.findByRole("button", { name: "确认拉黑" }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_batch_blacklist_companies", {
        jobIds: ["boss:1"],
      }),
    );
    await waitFor(() => expect(onConfigRefresh).toHaveBeenCalled());

    // 一键归档 14 天未回复（收进「更多」下拉菜单，通过 Modal.confirm 确认）
    fireEvent.click(screen.getByRole("button", { name: "更多操作" }));
    fireEvent.click(await screen.findByText("归档 14 天未回复"));
    fireEvent.click(await screen.findByRole("button", { name: "确认归档" }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_archive_stale", {
        staleDays: 14,
      }),
    );
    await waitFor(() => expect(screen.getByText("已归档 5 条过期岗位")).toBeInTheDocument());
  });

  it("看板排序默认保持未读优先，切换匹配分优先与薪资优先正确重排卡片", async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: sampleJobs, error: null };
      }
      if (command === "analysis_list") {
        return { success: true, data: sampleAnalyses, error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(
      <JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />,
    );

    await waitFor(() => expect(screen.getByText("AI 系统架构师")).toBeInTheDocument());

    const getRenderedCardTitles = () =>
      Array.from(document.querySelectorAll(".job-card-title")).map((el) => el.textContent);

    // 默认排序：未读优先（AI 系统架构师 unread=2 排在前面）
    expect(getRenderedCardTitles()).toEqual(["AI 系统架构师", "后端研发专家"]);

    // 切换为「匹配分优先」（后端研发专家 94 分 > AI 系统架构师 初筛 70）
    const sortCombobox = screen.getByRole("combobox", { name: "看板排序" });
    fireEvent.mouseDown(sortCombobox);
    fireEvent.click(await screen.findByText("匹配分优先"));
    await waitFor(() =>
      expect(getRenderedCardTitles()).toEqual(["后端研发专家", "AI 系统架构师"]),
    );

    // 切换为「薪资优先」（40-60K·16薪 > 20-30K）
    fireEvent.mouseDown(sortCombobox);
    fireEvent.click(await screen.findByText("薪资优先"));
    await waitFor(() =>
      expect(getRenderedCardTitles()).toEqual(["AI 系统架构师", "后端研发专家"]),
    );

    expect(parseSalaryMonthlyK("40-60K·16薪")).toBeGreaterThan(parseSalaryMonthlyK("20-30K"));
    expect(parseSalaryMonthlyK("薪资面议")).toBe(-1);
  });

  it("T1-CF11-01: 选中 3 个岗位并批量改阶段为 rejected 调用 job_batch_update_stage 并移动泳道", async () => {
    const threeJobs: JobListItem[] = [
      ...sampleJobs,
      {
        id: "boss:3",
        platform: "boss",
        title: "平台基础架构师",
        company_name: "丙公司",
        detail: "",
        salary: "35-45K",
        location: "杭州",
        is_reply: false,
        is_send_resume: true,
        created_at: "2026-12-01 07:00:00",
        resume_sent_at: "2026-12-01 07:05:00",
        updated_at: "2026-12-01 07:05:00",
        communication_status: "no_reply",
        effective_stage: "applied",
        unread_count: 0,
      },
    ];
    setupBackend({ jobs: threeJobs });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("平台基础架构师")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: /批量选择/ }));
    fireEvent.click(screen.getByLabelText("选择 后端研发专家"));
    fireEvent.click(screen.getByLabelText("选择 AI 系统架构师"));
    fireEvent.click(screen.getByLabelText("选择 平台基础架构师"));

    expect(screen.getByText("已选 · 3")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /批量改阶段/ }));
    fireEvent.click(await screen.findByText("已婉拒"));

    await waitFor(() =>
      expect(backend.commandCalls("job_batch_update_stage")).toHaveLength(1),
    );
    expect(backend.commandCalls("job_batch_update_stage")[0]?.args).toEqual({
      jobIds: expect.arrayContaining(["boss:1", "boss:2", "boss:3"]),
      stage: "rejected",
    });
    expect(backend.state.jobs.every((j) => j.pipeline_stage === "rejected")).toBe(true);
    await waitFor(() =>
      expect(screen.getByText("已将 3 条岗位更新为「已婉拒」")).toBeInTheDocument(),
    );
  });

  it("T1-CF11-03: 选中 2 个岗位点击「批量分析 · 2」调用 job_analyze_batch 并展示分析/跳过汇总", async () => {
    setupBackend({
      jobs: sampleJobs,
      analyses: { "boss:1": sampleAnalyses[0] },
    });

    render(<JobDataPage aiConfigured llmConfigured onConfigureAi={() => {}} />);
    await waitFor(() => expect(screen.getByText("后端研发专家")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: /批量选择/ }));
    fireEvent.click(screen.getByLabelText("选择 后端研发专家"));
    fireEvent.click(screen.getByLabelText("选择 AI 系统架构师"));

    const batchAnalyzeBtn = screen.getByRole("button", { name: /批量分析 · 2/ });
    fireEvent.click(batchAnalyzeBtn);

    await waitFor(() =>
      expect(backend.commandCalls("job_analyze_batch")).toHaveLength(1),
    );
    expect(backend.commandCalls("job_analyze_batch")[0]?.args).toEqual({
      jobIds: expect.arrayContaining(["boss:1", "boss:2"]),
      skipAnalyzed: true,
    });
    await waitFor(() =>
      expect(screen.getByText("已分析 1 个 · 跳过 1 个")).toBeInTheDocument(),
    );
  });
});
