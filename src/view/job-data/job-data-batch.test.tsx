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
import JobDataPage, { parseSalaryMonthlyK } from "./index";
import type { JobListItem } from "../../types/job-detail";
import type { InterviewJobAnalysis } from "../../types/analysis";

afterEach(cleanup);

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
    vi.mocked(invoke).mockReset();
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
});
