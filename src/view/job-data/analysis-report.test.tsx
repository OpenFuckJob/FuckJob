import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: () => false,
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import AnalysisReport, {
  buildPrepPackFilename,
  formatAnalysisMarkdown,
  formatPrepPackMarkdown,
} from "./AnalysisReport";
import type { InterviewJobAnalysis, InterviewPrepPack } from "../../types/analysis";
import type { JobDetail } from "../../types/job-detail";

afterEach(cleanup);

const job: JobDetail = {
  id: "boss:prep-1",
  platform: "boss",
  title: "高级全栈架构师",
  company_name: "星辰智能",
  salary: "35-55K·16薪",
  location: "上海",
  detail: "负责高并发 Agent 平台",
  is_reply: true,
  is_send_resume: true,
  created_at: "2026-12-01 10:00:00",
  resume_sent_at: "2026-12-01 10:05:00",
  updated_at: "2026-12-02 09:00:00",
  pipeline_stage: "interview_scheduled",
};

const samplePrepPack: InterviewPrepPack = {
  generated_at: "2026-12-02 14:00:00",
  target_round: "二面",
  resume_tailor_diffs: [
    {
      section: "核心项目经历",
      before: "负责后端服务开发与接口维护",
      after: "主导高并发 Agent 编排引擎落地，峰值 QPS 提升 3.4 倍，P99 延迟压降至 120ms",
      rationale: "用量化指标直接对齐 JD 高并发与稳定性要求",
    },
  ],
  star_pitches: [
    {
      topic: "分布式任务调度重构",
      situation: "旧版串行队列在晚高峰积压超过 20 分钟",
      task: "在不中断在线业务前提下完成高可用重构",
      action: "设计幂等分片队列与背压限流，引入灰度回滚机制",
      result: "积压清零，任务失败率下降 92%",
      pitch_2min: "当时我们面临晚高峰任务严重积压的问题，我主导设计了幂等分片调度架构并顺利零故障上线。",
    },
  ],
  salary_anchor: "建议锚定 45-50K·16薪（年包 72-80 万），强调复杂系统主导交付经验。",
  next_round_focus: ["高并发限流与降级取舍", "跨团队架构治理经验"],
  interviewer_questions: ["团队未来半年最关键的技术演进里程碑是什么？"],
  prior_round_feedback_used: true,
};

const sampleAnalysis: InterviewJobAnalysis = {
  job_id: job.id,
  analyzed_at: "2026-12-02 10:00:00",
  fit_summary: "核心架构与业务方向高度匹配",
  match_score: 88,
  strengths: ["Rust 与 React 全栈落地经验扎实"],
  risks: ["缺少超大规模多活机房实战"],
  skill_matrix: [
    {
      requirement: "熟悉分布式高并发架构",
      resume_evidence: "主导过日均亿级事件处理管线",
      gap: "跨地域多活容灾经验偏少",
      prep_action: "重点复盘主从切换与幂等补偿设计",
    },
  ],
  likely_questions: [
    {
      category: "系统设计",
      question: "如何设计支持十万并发的长连接消息网关？",
      why: "考察底层网络模型与背压治理能力",
      answer_outline: "从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开",
    },
  ],
  questions_to_ask_interviewer: ["团队目前的研发节奏与上线流程如何？"],
  search_summary: "",
  search_sources: [],
  chat_context: "",
  raw_response: "",
  parse_error: null,
  prep_pack: null,
};

describe("AnalysisReport", () => {
  const writeTextMock = vi.fn().mockResolvedValue(undefined);

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    writeTextMock.mockClear();
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });
  });

  it("技能匹配矩阵与面试问题预测采用内联展开，不弹出抽屉叠弹窗 Modal", async () => {
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: sampleAnalysis,
      error: null,
    });

    render(
      <AnalysisReport
        job={job}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
      />,
    );

    await waitFor(() =>
      expect(screen.getByText("核心架构与业务方向高度匹配")).toBeInTheDocument(),
    );

    // 切到技能匹配矩阵
    fireEvent.click(screen.getByRole("tab", { name: /技能匹配矩阵/ }));
    const skillHeader = await screen.findByText("熟悉分布式高并发架构");
    expect(screen.queryByText("重点复盘主从切换与幂等补偿设计")).not.toBeInTheDocument();

    fireEvent.click(skillHeader);
    await waitFor(() =>
      expect(screen.getByText("重点复盘主从切换与幂等补偿设计")).toBeInTheDocument(),
    );
    expect(screen.getByText("主导过日均亿级事件处理管线")).toBeInTheDocument();
    expect(document.querySelector(".ant-modal")).toBeNull();

    // 切到面试问题预测
    fireEvent.click(screen.getByRole("tab", { name: /面试问题预测/ }));
    const questionHeader = await screen.findByText("如何设计支持十万并发的长连接消息网关？");
    expect(
      screen.queryByText("从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开"),
    ).not.toBeInTheDocument();

    fireEvent.click(questionHeader);
    await waitFor(() =>
      expect(
        screen.getByText("从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开"),
      ).toBeInTheDocument(),
    );
    expect(screen.getByText("考察底层网络模型与背压治理能力")).toBeInTheDocument();
    expect(document.querySelector(".ant-modal")).toBeNull();
  });

  it("支持一键复制完整分析报告 Markdown", async () => {
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: sampleAnalysis,
      error: null,
    });

    render(
      <AnalysisReport
        job={job}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
      />,
    );

    await waitFor(() =>
      expect(screen.getByRole("button", { name: /复制 Markdown/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("button", { name: /复制 Markdown/ }));

    await waitFor(() => expect(writeTextMock).toHaveBeenCalledTimes(1));
    const copied = writeTextMock.mock.calls[0][0] as string;
    expect(copied).toContain("高级全栈架构师");
    expect(copied).toContain("匹配度：88 分");
    expect(copied).toContain("熟悉分布式高并发架构");
    expect(copied).toContain("如何设计支持十万并发的长连接消息网关？");
  });

  it("面试冲刺包标签页支持按轮次调用 job_generate_interview_prep 并完整渲染冲刺包", async () => {
    const onAnalyzed = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "analysis_get_by_job_id") {
        return { success: true, data: sampleAnalysis, error: null };
      }
      if (command === "job_generate_interview_prep") {
        return { success: true, data: samplePrepPack, error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(
      <AnalysisReport
        job={job}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onAnalyzed={onAnalyzed}
      />,
    );

    await waitFor(() =>
      expect(screen.getByRole("tab", { name: "面试冲刺包" })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("tab", { name: "面试冲刺包" }));

    // 选择目标轮次为「二面」
    const roundSelect = screen.getByRole("combobox", { name: "目标轮次" });
    fireEvent.mouseDown(roundSelect);
    await waitFor(() => {
      const option = document.querySelector('.ant-select-item-option[title="二面"]');
      expect(option).not.toBeNull();
      fireEvent.click(option!);
    });

    fireEvent.click(screen.getByRole("button", { name: /生成冲刺包/ }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_generate_interview_prep", {
        jobId: job.id,
        targetRound: "二面",
      }),
    );

    await waitFor(() =>
      expect(screen.getByText("已结合历史轮次复盘")).toBeInTheDocument(),
    );
    expect(screen.getByText("核心项目经历")).toBeInTheDocument();
    expect(screen.getByText("负责后端服务开发与接口维护")).toBeInTheDocument();
    expect(
      screen.getByText("主导高并发 Agent 编排引擎落地，峰值 QPS 提升 3.4 倍，P99 延迟压降至 120ms"),
    ).toBeInTheDocument();
    expect(screen.getByText("分布式任务调度重构")).toBeInTheDocument();
    expect(
      screen.getByText("当时我们面临晚高峰任务严重积压的问题，我主导设计了幂等分片调度架构并顺利零故障上线。"),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/建议锚定 45-50K·16薪/),
    ).toBeInTheDocument();
    expect(screen.getByText("高并发限流与降级取舍")).toBeInTheDocument();
    expect(
      screen.getByText("团队未来半年最关键的技术演进里程碑是什么？"),
    ).toBeInTheDocument();
    expect(onAnalyzed).toHaveBeenCalledWith(
      expect.objectContaining({ prep_pack: samplePrepPack }),
    );

    // 测试复制冲刺包 Markdown
    fireEvent.click(screen.getByRole("button", { name: /复制冲刺包 Markdown/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledTimes(1));
    expect(writeTextMock.mock.calls[0][0]).toContain("2 分钟 STAR 项目话术");
  });

  it("未配置 AI 时冲刺包生成入口受 AiFeatureGate 保护，且格式化助手输出稳定", async () => {
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: { ...sampleAnalysis, prep_pack: samplePrepPack },
      error: null,
    });
    const onConfigureAi = vi.fn();

    render(
      <AnalysisReport
        job={job}
        aiConfigured={false}
        llmConfigured={false}
        onConfigureAi={onConfigureAi}
      />,
    );

    await waitFor(() =>
      expect(screen.getByRole("tab", { name: "面试冲刺包" })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("tab", { name: "面试冲刺包" }));

    await waitFor(() =>
      expect(screen.getByText("已结合历史轮次复盘")).toBeInTheDocument(),
    );
    expect(screen.queryByRole("button", { name: /生成冲刺包|重新生成/ })).not.toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "配置大模型" }).length).toBeGreaterThanOrEqual(1);

    const md = formatAnalysisMarkdown(job, sampleAnalysis, samplePrepPack);
    expect(md).toContain(formatPrepPackMarkdown(job, samplePrepPack));
  });

  it("支持 requestedTab 直达面试冲刺包并导出 Markdown 文件", async () => {
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: { ...sampleAnalysis, prep_pack: samplePrepPack },
      error: null,
    });

    const createObjectURL = vi.fn(() => "blob:prep-md-url");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    try {
      render(
        <AnalysisReport
          job={job}
          aiConfigured
          llmConfigured
          onConfigureAi={() => {}}
          requestedTab={{ tab: "prep", seq: 1 }}
        />,
      );

      await waitFor(() =>
        expect(screen.getByText("已结合历史轮次复盘")).toBeInTheDocument(),
      );

      const exportBtn = screen.getByRole("button", { name: /导出 Markdown 文件/ });
      fireEvent.click(exportBtn);

      await waitFor(() => expect(clickSpy).toHaveBeenCalledTimes(1));
      const appendedAnchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(appendedAnchor?.download).toBe(
        buildPrepPackFilename(job, samplePrepPack),
      );
      expect(appendedAnchor?.download).toBe(
        "面试冲刺包-星辰智能-高级全栈架构师-二面.md",
      );
    } finally {
      clickSpy.mockRestore();
      appendSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });
});
