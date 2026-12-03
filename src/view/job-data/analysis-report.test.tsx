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

vi.mock("@tauri-apps/plugin-dialog", async () => {
  const { tauriDialogMock } = await import("@/test/fakeTauriBackend");
  return tauriDialogMock;
});

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal } from "antd";
import { invoke } from "@tauri-apps/api/core";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  tauriCoreMock,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import AnalysisReport, {
  SELF_TEST_STORAGE_KEY,
  buildPrepPackFilename,
  formatAnalysisMarkdown,
  formatPrepPackMarkdown,
  readMasteredQuestions,
  writeMasteredQuestions,
} from "./AnalysisReport";
import type { InterviewJobAnalysis, InterviewPrepPack } from "../../types/analysis";
import type { JobDetail, JobListItem } from "../../types/job-detail";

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
  cleanup();
  window.localStorage.removeItem(SELF_TEST_STORAGE_KEY);
  vi.restoreAllMocks();
});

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
    setupBackend({ isTauri: false });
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

  it("T1-CF15-01: 渲染匹配分 88、优势/风险项、技能匹配矩阵与面试问题预测", async () => {
    const jobItem: JobListItem = {
      ...job,
      communication_status: "interview_invited",
      effective_stage: "interview_scheduled",
    };
    setupBackend({
      jobs: [jobItem],
      analyses: { [job.id]: sampleAnalysis },
    });

    render(
      <AnalysisReport
        job={jobItem}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
      />,
    );

    await waitFor(() =>
      expect(screen.getByText("核心架构与业务方向高度匹配")).toBeInTheDocument(),
    );
    expect(screen.getByText("88")).toBeInTheDocument();
    expect(screen.getByText("Rust 与 React 全栈落地经验扎实")).toBeInTheDocument();
    expect(screen.getByText("缺少超大规模多活机房实战")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "技能匹配矩阵 · 1" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "面试问题预测 · 1" })).toBeInTheDocument();
  });

  it("T1-CF15-03: 未配置大模型时 AiFeatureGate 展示可用「配置大模型」CTA 并触发 onConfigureAi", async () => {
    setupBackend({ analyses: { [job.id]: sampleAnalysis } });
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
      expect(screen.getAllByRole("button", { name: "配置大模型" }).length).toBeGreaterThanOrEqual(1),
    );
    expect(screen.queryByRole("button", { name: /开始分析|重新分析/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "配置大模型" })[0]);
    expect(onConfigureAi).toHaveBeenCalledTimes(1);
  });

  it("T1-CF15-04 & T2-CF15-05: Tauri 下导出冲刺包 Markdown 写入 write_export_text_file，取消保存对话框不报错", async () => {
    const jobItem: JobListItem = {
      ...job,
      communication_status: "interview_invited",
      effective_stage: "interview_scheduled",
    };
    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/prep.md",
      jobs: [jobItem],
      analyses: {
        [job.id]: { ...sampleAnalysis, prep_pack: samplePrepPack },
      },
    });

    render(
      <AnalysisReport
        job={jobItem}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        requestedTab={{ tab: "prep", seq: 1 }}
      />,
    );

    await waitFor(() =>
      expect(screen.getByRole("button", { name: /导出 Markdown 文件/ })).toBeInTheDocument(),
    );

    // 1. T1-CF15-04: 保存到 /tmp/prep.md
    fireEvent.click(screen.getByRole("button", { name: /导出 Markdown 文件/ }));
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    const written = backend.state.writtenFiles["/tmp/prep.md"];
    expect(written).toContain("分布式任务调度重构");
    expect(written).toContain("主导高并发 Agent 编排引擎落地");
    expect(written).toContain("建议锚定 45-50K·16薪");

    // 2. T2-CF15-05: 取消保存对话框 (nextSavePath: null) 不写入且无错误提示
    backend.setNextSavePath(null);
    fireEvent.click(screen.getByRole("button", { name: /导出 Markdown 文件/ }));
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(backend.commandCalls("write_export_text_file")).toHaveLength(1);
    expect(document.querySelector(".ant-message-error")).toBeNull();
  });

  it("T2-CF15-01: 并发触发 job_analyze 与 job_generate_interview_prep 互不覆盖 match_score 与 prep_pack", async () => {
    const jobItem: JobListItem = {
      ...job,
      communication_status: "interview_invited",
      effective_stage: "interview_scheduled",
      interview_rounds: [
        {
          id: "r1",
          round_name: "一面",
          outcome: "passed",
          notes: "Redis 持久化追问",
        },
      ],
    };
    const defaultBackend = createFakeTauriBackend({
      isTauri: true,
      jobs: [jobItem],
    });
    setupBackend({ isTauri: true, jobs: [jobItem] });

    let resolveAnalyze!: (value: Awaited<ReturnType<typeof defaultBackend.invoke>>) => void;
    let resolvePrep!: (value: Awaited<ReturnType<typeof defaultBackend.invoke>>) => void;

    backend.setCommandOverride("job_analyze", async (args) => {
      const real = await defaultBackend.invoke("job_analyze", args);
      return await new Promise((resolve) => {
        resolveAnalyze = () => resolve(real as never);
      });
    });
    backend.setCommandOverride("job_generate_interview_prep", async (args) => {
      const real = await defaultBackend.invoke("job_generate_interview_prep", args);
      return await new Promise((resolve) => {
        resolvePrep = () => resolve(real as never);
      });
    });

    const onAnalyzed = vi.fn();
    render(
      <AnalysisReport
        job={jobItem}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onAnalyzed={onAnalyzed}
        initialTab="prep"
      />,
    );

    await waitFor(() =>
      expect(screen.getByRole("button", { name: /开始分析/ })).toBeInTheDocument(),
    );

    // 先触发 job_analyze，再立即触发 job_generate_interview_prep
    fireEvent.click(screen.getByRole("button", { name: /开始分析/ }));
    fireEvent.click(screen.getByRole("button", { name: /生成冲刺包/ }));

    await waitFor(() => {
      expect(typeof resolveAnalyze).toBe("function");
      expect(typeof resolvePrep).toBe("function");
    });

    // 先让 job_analyze 返回，再让 job_generate_interview_prep 返回
    resolveAnalyze(undefined as never);
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: "技能匹配矩阵 · 1" })).toBeInTheDocument(),
    );

    resolvePrep(undefined as never);
    await waitFor(() =>
      expect(screen.getByText("已结合历史轮次复盘")).toBeInTheDocument(),
    );
    expect(screen.getByText("高并发架构治理")).toBeInTheDocument();

    // 切回概览页签确认分析报告（88 分与 fit_summary）依然完整存在
    fireEvent.click(screen.getByRole("tab", { name: "分析概览" }));
    expect(screen.getByText(/星辰智能 · 高级全栈架构师 高度匹配/)).toBeInTheDocument();
    expect(screen.getByText("88")).toBeInTheDocument();
  });

  it("T2-CF15-04: parse_error 与 raw_response 存在时展示解析错误卡片与原始文本而不崩溃可折叠页签", async () => {
    const failedAnalysis: InterviewJobAnalysis = {
      ...sampleAnalysis,
      skill_matrix: [],
      likely_questions: [],
      parse_error: "JSON error",
      raw_response: "{\"broken\": true",
    };
    setupBackend({
      jobs: [{ ...job, communication_status: "replied", effective_stage: "replied" }],
      analyses: { [job.id]: failedAnalysis },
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
      expect(screen.getByText("解析错误：JSON error")).toBeInTheDocument(),
    );
    expect(screen.getByText("{\"broken\": true")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /重新分析/ })).toBeInTheDocument();

    // 切换技能匹配矩阵与面试问题预测均展示空态且不崩溃
    fireEvent.click(screen.getByRole("tab", { name: "技能匹配矩阵 · 0" }));
    expect(screen.getByText("暂无技能匹配数据")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "面试问题预测 · 0" }));
    expect(screen.getByText("暂无面试问题预测")).toBeInTheDocument();
  });

  it("GAP-02: 仅含冲刺包的空壳分析记录在概览页展示空态与「开始分析」，同时保留冲刺包页签内容", async () => {
    const prepOnlyShell: InterviewJobAnalysis = {
      ...sampleAnalysis,
      fit_summary: "",
      match_score: 0,
      strengths: [],
      risks: [],
      skill_matrix: [],
      likely_questions: [],
      questions_to_ask_interviewer: [],
      parse_error: null,
      prep_pack: samplePrepPack,
    };
    setupBackend({
      jobs: [{ ...job, communication_status: "interview_invited", effective_stage: "interview_scheduled" }],
      analyses: { [job.id]: prepOnlyShell },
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
      expect(screen.getByText("暂未进行分析，点击右上角按钮开始")).toBeInTheDocument(),
    );
    expect(screen.getByRole("button", { name: /开始分析/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /重新分析/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "面试冲刺包" }));
    expect(await screen.findByText("分布式任务调度重构")).toBeInTheDocument();
  });

  it("GAP-05: 切换 job.id 时丢弃旧岗位晚到的 analysis_get_by_job_id 与 job_analyze 响应，不覆盖当前岗位报告", async () => {
    const jobA: JobDetail = { ...job, id: "boss:job-a", title: "岗位 A" };
    const jobB: JobDetail = { ...job, id: "boss:job-b", title: "岗位 B" };

    let resolveGetA!: (value: unknown) => void;
    let resolveAnalyzeA!: (value: unknown) => void;

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      const payload = args as { jobId?: string } | undefined;
      if (command === "analysis_get_by_job_id" && payload?.jobId === "boss:job-a") {
        return await new Promise((resolve) => {
          resolveGetA = resolve;
        });
      }
      if (command === "analysis_get_by_job_id" && payload?.jobId === "boss:job-b") {
        return {
          success: true,
          data: {
            ...sampleAnalysis,
            job_id: "boss:job-b",
            fit_summary: "Job B 专属匹配结论",
            match_score: 93,
          },
          error: null,
        };
      }
      if (command === "job_analyze" && payload?.jobId === "boss:job-a") {
        return await new Promise((resolve) => {
          resolveAnalyzeA = resolve;
        });
      }
      return { success: true, data: null, error: null };
    });

    const onAnalyzed = vi.fn();
    const { rerender } = render(
      <AnalysisReport
        job={jobA}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onAnalyzed={onAnalyzed}
      />,
    );

    await waitFor(() => expect(typeof resolveGetA).toBe("function"));

    // 切换到 jobB（此时 jobA 的 analysis_get_by_job_id 仍在飞行中）
    rerender(
      <AnalysisReport
        job={jobB}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onAnalyzed={onAnalyzed}
      />,
    );

    await waitFor(() =>
      expect(screen.getByText("Job B 专属匹配结论")).toBeInTheDocument(),
    );

    // jobA 迟到的响应到达，绝不能覆盖 jobB
    resolveGetA({
      success: true,
      data: {
        ...sampleAnalysis,
        job_id: "boss:job-a",
        fit_summary: "STALE JOB A SUMMARY",
        match_score: 41,
      },
      error: null,
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByText("Job B 专属匹配结论")).toBeInTheDocument();
    expect(screen.queryByText("STALE JOB A SUMMARY")).not.toBeInTheDocument();

    // 切回 jobA 触发 job_analyze，再切到 jobB 时晚到的 job_analyze 也必须被丢弃
    rerender(
      <AnalysisReport
        job={jobA}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onAnalyzed={onAnalyzed}
      />,
    );
    resolveGetA({ success: true, data: null, error: null });
    fireEvent.click(await screen.findByRole("button", { name: /开始分析/ }));
    await waitFor(() => expect(typeof resolveAnalyzeA).toBe("function"));

    rerender(
      <AnalysisReport
        job={jobB}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        onAnalyzed={onAnalyzed}
      />,
    );
    await waitFor(() =>
      expect(screen.getByText("Job B 专属匹配结论")).toBeInTheDocument(),
    );

    resolveAnalyzeA({
      success: true,
      data: {
        ...sampleAnalysis,
        job_id: "boss:job-a",
        fit_summary: "STALE JOB A ANALYZE",
        match_score: 39,
      },
      error: null,
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.getByText("Job B 专属匹配结论")).toBeInTheDocument();
    expect(screen.queryByText("STALE JOB A ANALYZE")).not.toBeInTheDocument();
    expect(onAnalyzed).not.toHaveBeenCalled();
  });

  it("does not render removed dead 联网搜索资料 card even if legacy search_summary exists", async () => {
    const legacyAnalysis: InterviewJobAnalysis = {
      ...sampleAnalysis,
      search_summary: "历史遗留联网摘要",
      search_sources: [
        { title: "旧来源", url: "https://example.com", snippet: "片段" },
      ],
    };
    setupBackend({
      jobs: [{ ...job, communication_status: "no_reply" }],
      analyses: { [job.id]: legacyAnalysis },
    });

    render(
      <AnalysisReport
        job={job}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
      />,
    );

    expect(await screen.findByText(sampleAnalysis.fit_summary)).toBeInTheDocument();
    expect(screen.queryByText("联网搜索资料")).not.toBeInTheDocument();
    expect(screen.queryByText("历史遗留联网摘要")).not.toBeInTheDocument();
  });

  it("面试问题预测支持阅读模式与自测模式切换、显示参考要点、本地持久化掌握进度与重置进度", async () => {
    const twoQuestionAnalysis: InterviewJobAnalysis = {
      ...sampleAnalysis,
      likely_questions: [
        {
          category: "系统设计",
          question: "如何设计支持十万并发的长连接消息网关？",
          why: "考察底层网络模型与背压治理能力",
          answer_outline: "从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开",
        },
        {
          category: "工程实践",
          question: "如何定位并治理复杂前端内存泄漏？",
          why: "考察线上稳定性排查经验",
          answer_outline: "结合 Heap Snapshot 对比、事件监听解绑与弱引用缓存定位根因",
        },
      ],
    };

    setupBackend({
      jobs: [{ ...job, communication_status: "interview_invited", effective_stage: "interview_scheduled" }],
      analyses: { [job.id]: twoQuestionAnalysis },
    });

    const { unmount } = render(
      <AnalysisReport
        job={job}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        initialTab="questions"
      />,
    );

    // 默认「阅读模式」：点击问题展开即可直接查看回答思路
    const firstQuestion = await screen.findByText("如何设计支持十万并发的长连接消息网关？");
    expect(screen.getByText("阅读模式")).toBeInTheDocument();
    expect(screen.getByText("自测模式")).toBeInTheDocument();
    fireEvent.click(firstQuestion);
    expect(
      await screen.findByText("从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开"),
    ).toBeInTheDocument();

    // 切到「自测模式」：默认隐藏参考要点，展示进度 0 / 2 与作答输入框
    fireEvent.click(screen.getByText("自测模式"));
    expect(screen.getByText("已掌握 0 · 总计 2")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重置进度" })).not.toBeInTheDocument();
    expect(
      screen.queryByText("从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("结合 Heap Snapshot 对比、事件监听解绑与弱引用缓存定位根因"),
    ).not.toBeInTheDocument();

    // 可在自测输入框写草稿
    const scratchpad = screen.getByRole("textbox", { name: "回答要点 1" });
    fireEvent.change(scratchpad, { target: { value: "先拆分接入层与业务路由层" } });
    expect(scratchpad).toHaveValue("先拆分接入层与业务路由层");

    // 点击「显示参考要点」展开第 1 题参考要点，再次点击「收起参考要点」隐藏
    const revealButtons = screen.getAllByRole("button", { name: "显示参考要点" });
    expect(revealButtons).toHaveLength(2);
    fireEvent.click(revealButtons[0]);
    expect(
      screen.getByText("从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("结合 Heap Snapshot 对比、事件监听解绑与弱引用缓存定位根因"),
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "收起参考要点" }));
    expect(
      screen.queryByText("从连接分层、心跳剔除、水平扩缩与背压丢弃策略展开"),
    ).not.toBeInTheDocument();

    // 标记第 1 题已掌握，进度更新为 1 / 2 并持久化到 localStorage
    const markButtons = screen.getAllByRole("button", { name: "标记已掌握" });
    fireEvent.click(markButtons[0]);
    expect(screen.getByText("已掌握 1 · 总计 2")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重置进度" })).toBeInTheDocument();
    expect(readMasteredQuestions(job.id)).toHaveLength(1);

    // 卸载并重新挂载，验证已掌握状态持久化
    unmount();
    render(
      <AnalysisReport
        job={job}
        aiConfigured
        llmConfigured
        onConfigureAi={() => {}}
        initialTab="questions"
      />,
    );

    await screen.findByText("如何设计支持十万并发的长连接消息网关？");
    fireEvent.click(screen.getByText("自测模式"));
    expect(screen.getByText("已掌握 1 · 总计 2")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "标记已掌握" })).toHaveLength(1);
    expect(screen.getByText("已掌握")).toBeInTheDocument();

    // 重置进度后归零并清空存储
    fireEvent.click(screen.getByRole("button", { name: "重置进度" }));
    expect(screen.getByText("已掌握 0 · 总计 2")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重置进度" })).not.toBeInTheDocument();
    expect(readMasteredQuestions(job.id)).toEqual([]);
  });

  it("readMasteredQuestions 与 writeMasteredQuestions 在受限存储环境下安全兜底不抛错", () => {
    const getItemSpy = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("storage disabled");
    });
    const setItemSpy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota exceeded");
    });

    expect(() => readMasteredQuestions("boss:err")).not.toThrow();
    expect(readMasteredQuestions("boss:err")).toEqual([]);
    expect(() => writeMasteredQuestions("boss:err", ["0:q"])).not.toThrow();

    getItemSpy.mockRestore();
    setItemSpy.mockRestore();
  });
});
