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
import type { InterviewJobAnalysis } from "../../types/analysis";
import type { JobListItem } from "../../types/job-detail";
import OfferComparisonDrawer, {
  buildOfferComparisonFilename,
  buildOfferComparisonRows,
  calcAnnualPackageWan,
  formatOfferComparisonMarkdown,
  getOfferDeadlineInfo,
  hasOfferPackage,
  type OfferAdvisorReport,
} from "./OfferComparisonDrawer";

let backend: FakeTauriBackend;

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  backend = bindFakeTauriBackend(createFakeTauriBackend(init));
  vi.mocked(invoke).mockImplementation((cmd, args) =>
    tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
  );
  return backend;
}

beforeEach(() => {
  setupBackend();
});

afterEach(() => {
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:offer-1",
    platform: "boss",
    title: "资深前端架构师",
    company_name: "星辰智能",
    detail: "",
    salary: "35-50K·16薪",
    location: "上海",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 09:00:00",
    resume_sent_at: "2026-12-01 09:05:00",
    updated_at: "2026-12-02 10:00:00",
    communication_status: "replied",
    effective_stage: "offer",
    ...overrides,
  };
}

function makeAnalysis(jobId: string, matchScore: number): InterviewJobAnalysis {
  return {
    job_id: jobId,
    analyzed_at: "2026-12-02 10:00:00",
    fit_summary: "高度匹配",
    match_score: matchScore,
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
  };
}

describe("OfferComparisonDrawer helpers", () => {
  it("computes offer presence, annual package, and deadline urgency", () => {
    expect(hasOfferPackage(null)).toBe(false);
    expect(hasOfferPackage({})).toBe(false);
    expect(hasOfferPackage({ bonus_note: "  2-4个月  " })).toBe(true);
    expect(calcAnnualPackageWan({ base_monthly_k: 30, months: 16 })).toBe(48);
    expect(calcAnnualPackageWan({ base_monthly_k: 30 })).toBeNull();

    const now = new Date(2026, 11, 2, 14, 0, 0);
    expect(getOfferDeadlineInfo("2026-12-01", now)).toMatchObject({
      urgency: "overdue",
      daysLeft: -1,
      label: "已逾期 1 天",
    });
    expect(getOfferDeadlineInfo("2026-12-02", now)).toMatchObject({
      urgency: "urgent",
      daysLeft: 0,
      label: "今日截止",
    });
    expect(getOfferDeadlineInfo("2026-12-05", now)).toMatchObject({
      urgency: "urgent",
      daysLeft: 3,
      label: "剩余 3 天",
    });
    expect(getOfferDeadlineInfo("2026-12-10", now)).toMatchObject({
      urgency: "normal",
      daysLeft: 8,
      label: "剩余 8 天",
    });
  });

  it("includes both offer-stage jobs and non-offer jobs with offer_package, and sorts accurately", () => {
    const jobA = makeJob({
      id: "a",
      company_name: "甲公司",
      offer_package: { base_monthly_k: 30, months: 16, deadline: "2026-12-12" },
    });
    const jobB = makeJob({
      id: "b",
      company_name: "乙公司",
      effective_stage: "interviewing",
      offer_package: { base_monthly_k: 40, months: 15, deadline: "2026-12-05" },
    });
    const jobC = makeJob({
      id: "c",
      company_name: "丙公司",
      effective_stage: "applied",
      offer_package: null,
    });

    const analyses = {
      a: makeAnalysis("a", 92),
      b: makeAnalysis("b", 78),
    };
    const now = new Date(2026, 11, 2, 10, 0, 0);

    expect(
      buildOfferComparisonRows([jobA, jobB, jobC], analyses, "annual_desc", now).map(
        (r) => r.job.id,
      ),
    ).toEqual(["b", "a"]);

    expect(
      buildOfferComparisonRows([jobA, jobB, jobC], analyses, "match_desc", now).map(
        (r) => r.job.id,
      ),
    ).toEqual(["a", "b"]);

    expect(
      buildOfferComparisonRows([jobA, jobB, jobC], analyses, "deadline_asc", now).map(
        (r) => r.job.id,
      ),
    ).toEqual(["b", "a"]);
  });
});

describe("OfferComparisonDrawer component", () => {
  it("renders empty state when there are no offers", () => {
    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[makeJob({ effective_stage: "applied", offer_package: null })]}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    expect(screen.getByText("Offer 对比")).toBeInTheDocument();
    expect(screen.getByText("暂无 Offer 方案")).toBeInTheDocument();
  });

  it("renders KPI summary, highlights best package & match, switches sort mode, and jumps to detail", () => {
    const onInspectJob = vi.fn();
    const jobA = makeJob({
      id: "offer-a",
      company_name: "星辰智能",
      title: "前端架构师",
      offer_package: {
        base_monthly_k: 32,
        months: 15,
        bonus_note: "2-4 个月绩效",
        equity_note: "10 万 RSU",
        sign_on_note: "3 万签字费",
        commute_note: "地铁 25 分钟",
        deadline: "2026-12-20",
      },
    });
    const jobB = makeJob({
      id: "offer-b",
      company_name: "极光云",
      title: "全栈专家",
      offer_package: {
        base_monthly_k: 40,
        months: 16,
        commute_note: "混合办公",
        deadline: "2026-12-10",
      },
    });
    const analyses = {
      "offer-a": makeAnalysis("offer-a", 95),
      "offer-b": makeAnalysis("offer-b", 82),
    };

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[jobA, jobB]}
        analyses={analyses}
        onInspectJob={onInspectJob}
      />,
    );

    expect(screen.getByText("Offer 对比 · 2")).toBeInTheDocument();
    expect(screen.getAllByText("64.0 万").length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText("95 分").length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText("最高年包").length).toBeGreaterThanOrEqual(2);
    expect(screen.getAllByText("最高匹配").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("2-4 个月绩效")).toBeInTheDocument();
    expect(screen.getByText("10 万 RSU")).toBeInTheDocument();
    expect(screen.getByText("3 万签字费")).toBeInTheDocument();
    expect(screen.getByText("地铁 25 分钟")).toBeInTheDocument();

    // Default annual_desc: 极光云 (64.0万) before 星辰智能 (48.0万)
    const getCompanyOrder = () =>
      Array.from(document.querySelectorAll(".offer-compare-company")).map((el) => el.textContent);
    expect(getCompanyOrder()).toEqual(["极光云", "星辰智能"]);

    // Switch to match_desc: 星辰智能 (95) before 极光云 (82)
    fireEvent.click(screen.getByText("匹配优先"));
    expect(getCompanyOrder()).toEqual(["星辰智能", "极光云"]);

    // Click 查看详情 on first row (星辰智能)
    fireEvent.click(screen.getAllByRole("button", { name: "查看详情" })[0]);
    expect(onInspectJob).toHaveBeenCalledWith(expect.objectContaining({ id: "offer-a" }));
  });

  it("T1-CF19-01 & T2-CF19-04: renders 2 offer jobs + interviewing job with offer_package while excluding applied job without offer", () => {
    const offerA = makeJob({
      id: "offer-1",
      company_name: "云帆智算",
      effective_stage: "offer",
      offer_package: { base_monthly_k: 36, months: 15 },
    });
    const offerB = makeJob({
      id: "offer-2",
      company_name: "蓝海云",
      effective_stage: "offer",
      offer_package: { base_monthly_k: 30, months: 16 },
    });
    const interviewingWithOffer = makeJob({
      id: "iv-offer",
      company_name: "未来动力",
      effective_stage: "interviewing",
      offer_package: { base_monthly_k: 32, months: 14 },
    });
    const appliedNoOffer = makeJob({
      id: "applied-none",
      company_name: "普通投递公司",
      effective_stage: "applied",
      offer_package: null,
    });

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[offerA, offerB, interviewingWithOffer, appliedNoOffer]}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    expect(screen.getByText("Offer 对比 · 3")).toBeInTheDocument();
    const companies = Array.from(document.querySelectorAll(".offer-compare-company")).map(
      (el) => el.textContent,
    );
    expect(companies).toEqual(["云帆智算", "蓝海云", "未来动力"]);
    expect(screen.queryByText("普通投递公司")).not.toBeInTheDocument();
  });

  it("T2-CF19-01: renders '-' (never NaN 万) for null/zero/negative/NaN offer packages while preserving partial notes", () => {
    const partialNull = { base_monthly_k: null, months: 15, bonus_note: "年终 2 个月" };
    const zeroVals = { base_monthly_k: 0, months: 0, commute_note: "地铁直达" };
    const negativeNan = { base_monthly_k: -10, months: Number.NaN, sign_on_note: "2 万签字费" };

    expect(calcAnnualPackageWan(partialNull)).toBeNull();
    expect(calcAnnualPackageWan(zeroVals)).toBeNull();
    expect(calcAnnualPackageWan(negativeNan)).toBeNull();

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[
          makeJob({ id: "p1", company_name: "部分字段A", offer_package: partialNull }),
          makeJob({ id: "p2", company_name: "零值字段B", offer_package: zeroVals }),
          makeJob({ id: "p3", company_name: "负值字段C", offer_package: negativeNan }),
        ]}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    expect(screen.getByText("Offer 对比 · 3")).toBeInTheDocument();
    expect(screen.getByText("年终 2 个月")).toBeInTheDocument();
    expect(screen.getByText("地铁直达")).toBeInTheDocument();
    expect(screen.getByText("2 万签字费")).toBeInTheDocument();
    expect(screen.getByText("已填年包 0 份")).toBeInTheDocument();
    expect(document.body.textContent).not.toContain("NaN");
    expect(document.body.textContent).not.toContain("Infinity");
  });

  it("T2-CF19-02: renders empty state when only applied and replied jobs exist without offer_package", () => {
    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[
          makeJob({ id: "j1", effective_stage: "applied", offer_package: null }),
          makeJob({ id: "j2", effective_stage: "replied", offer_package: null }),
        ]}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    expect(screen.getByText("Offer 对比")).toBeInTheDocument();
    expect(screen.getByText("暂无 Offer 方案")).toBeInTheDocument();
    expect(document.querySelector(".ant-table")).toBeNull();
  });

  it("T2-CF19-03: renders '-' when analysis is undefined and pre_match_score is absent (never 'undefined 分')", () => {
    const noAnalysisOffer = makeJob({
      id: "offer-no-analysis",
      company_name: "无分析科技",
      pre_match_score: null,
      offer_package: { base_monthly_k: 28, months: 14 },
    });

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[noAnalysisOffer]}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    expect(document.querySelector(".offer-compare-company")).toHaveTextContent("无分析科技");
    expect(screen.getAllByText("39.2 万").length).toBeGreaterThanOrEqual(1);
    expect(document.body.textContent).not.toContain("undefined 分");
    expect(document.body.textContent).not.toContain("NaN 分");
    // Match score column renders "-" when score is null
    const rowCells = Array.from(document.querySelectorAll(".ant-table-row td"));
    expect(rowCells[1]?.textContent?.trim()).toBe("-");
  });

  it("T2-CF19-05: renders 6 offer jobs with 120-char equity_note and bonus_note inside scrollable table", () => {
    const longEquity = "期权分四年成熟每年25%".padEnd(120, "A");
    const longBonus = "保底三个月年终奖超额另计".padEnd(120, "B");
    const sixJobs = Array.from({ length: 6 }, (_, i) =>
      makeJob({
        id: `offer-6-${i}`,
        company_name: `长文本公司-${i + 1}`,
        offer_package: {
          base_monthly_k: 30 + i * 2,
          months: 15,
          equity_note: `${longEquity}-${i}`,
          bonus_note: `${longBonus}-${i}`,
        },
      }),
    );

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={sixJobs}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    expect(screen.getByText("Offer 对比 · 6")).toBeInTheDocument();
    expect(document.querySelectorAll(".offer-compare-company")).toHaveLength(6);
    expect(screen.getByText(`${longEquity}-0`)).toBeInTheDocument();
    expect(screen.getByText(`${longBonus}-5`)).toBeInTheDocument();
    const tableContent = document.querySelector(".ant-table-content");
    expect(tableContent).not.toBeNull();
  });

  it("exports and copies sorted Offer comparison Markdown table cleanly", async () => {
    expect(buildOfferComparisonFilename(new Date(2026, 11, 3))).toBe(
      "offerflow-offers-20261203.md",
    );

    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/offerflow-offers-20261203.md",
    });

    const jobA = makeJob({
      id: "offer-md-a",
      company_name: "星辰智能",
      title: "前端架构师",
      offer_package: {
        base_monthly_k: 32,
        months: 15,
        bonus_note: "2-4 个月绩效",
        equity_note: "10 万 RSU",
        sign_on_note: "3 万签字费",
        commute_note: "地铁 25 分钟",
        deadline: "2026-12-20",
      },
    });
    const jobB = makeJob({
      id: "offer-md-b",
      company_name: "极光云",
      title: "全栈专家",
      offer_package: {
        base_monthly_k: 40,
        months: 16,
        commute_note: "混合办公",
        deadline: "2026-12-10",
      },
    });
    const analyses = {
      "offer-md-a": makeAnalysis("offer-md-a", 95),
      "offer-md-b": makeAnalysis("offer-md-b", 82),
    };

    const directMd = formatOfferComparisonMarkdown(
      buildOfferComparisonRows([jobA, jobB], analyses, "annual_desc", new Date(2026, 11, 2)),
      "annual_desc",
    );
    expect(directMd).toContain("| 公司 | 岗位 | 月薪 × 月数 | 预估年包 | 年终奖 | 期权股票 | 签字费 | 通勤情况 | 截止日期 | 匹配度 |");
    expect(directMd).toContain("| 极光云 | 全栈专家 | 40K × 16 | 64.0 万 |");
    expect(directMd).toContain("| 星辰智能 | 前端架构师 | 32K × 15 | 48.0 万 | 2-4 个月绩效 | 10 万 RSU | 3 万签字费 | 地铁 25 分钟 |");

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[jobA, jobB]}
        analyses={analyses}
        onInspectJob={() => {}}
      />,
    );

    // Export Markdown (annual_desc: 极光云 before 星辰智能)
    fireEvent.click(screen.getByRole("button", { name: /导出 Markdown/ }));
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    const exported = backend.state.writtenFiles["/tmp/offerflow-offers-20261203.md"];
    expect(exported).toContain("# Offer 对比 · 2 份");
    expect(exported.indexOf("极光云")).toBeLessThan(exported.indexOf("星辰智能"));

    // Switch to 匹配优先 then Copy Markdown (星辰智能 before 极光云)
    fireEvent.click(screen.getByText("匹配优先"));
    fireEvent.click(screen.getByRole("button", { name: /复制 Markdown/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledTimes(1));
    const copied = writeTextMock.mock.calls[0]?.[0] as string;
    expect(copied).toContain("排序方式：匹配优先");
    expect(copied.indexOf("星辰智能")).toBeLessThan(copied.indexOf("极光云"));
  });

  it("generates AI offer trade-off advice, copies counter-offer script, and switches target Offer", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const jobA = makeJob({
      id: "offer-ai-a",
      company_name: "星辰智能",
      title: "前端架构师",
      offer_package: {
        base_monthly_k: 32,
        months: 15,
        bonus_note: "2-4 个月绩效",
        equity_note: "10 万 RSU",
        deadline: "2026-12-20",
      },
    });
    const jobB = makeJob({
      id: "offer-ai-b",
      company_name: "极光云",
      title: "全栈专家",
      offer_package: {
        base_monthly_k: 40,
        months: 16,
        commute_note: "混合办公",
        deadline: "2026-12-10",
      },
    });
    const analyses = {
      "offer-ai-a": makeAnalysis("offer-ai-a", 95),
      "offer-ai-b": makeAnalysis("offer-ai-b", 82),
    };

    const customReport: OfferAdvisorReport = {
      recommended_job_id: "offer-ai-b",
      summary: "极光云现金总包更高，可作为锚点向星辰智能争取 Base 与签字费上浮。",
      dimensions: [
        {
          dimension: "现金回报",
          winner_company: "极光云",
          analysis: "极光云年包 64.0 万领先星辰智能 16.0 万。",
        },
      ],
      offer_assessments: [
        {
          job_id: "offer-ai-b",
          company_name: "极光云",
          pros: ["高现金年包", "混合办公弹性高"],
          cons: ["暂无明确股票激励"],
          risk_flags: ["2026-12-10 前需答复"],
        },
        {
          job_id: "offer-ai-a",
          company_name: "星辰智能",
          pros: ["岗位匹配度 95 分"],
          cons: ["现金年包偏低"],
          risk_flags: ["RSU 需核实归属周期"],
        },
      ],
      negotiation_strategy: [
        "先确认极光云书面 Offer 细则再向目标公司发起复议",
        "围绕高匹配度与即战力争取 Base 上调 10% 至 15%",
      ],
      counter_offer_script:
        "您好，非常感谢团队认可，目前手上有 64W 年包的竞品方案，如果贵司能在 Base 或签字费上进一步对齐，我会优先考虑加入。",
      deadline_reminders: ["极光云截止 2026-12-10，请至少提前 2 天完成谈薪确认"],
    };

    setupBackend({
      jobs: [jobA, jobB],
      analyses,
      configOverrides: {
        llm_config: {
          provider: "deepseek",
          base_url: "https://api.deepseek.com/v1",
          model: "deepseek-chat",
          insecure: false,
        },
      },
      offerAdviceOverride: customReport,
    });

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[jobA, jobB]}
        analyses={analyses}
        onInspectJob={() => {}}
      />,
    );

    // Default annual_desc order is [offer-ai-b (极光云), offer-ai-a (星辰智能)]
    fireEvent.click(screen.getByRole("button", { name: /AI 权衡与谈薪建议/ }));

    await waitFor(() =>
      expect(
        screen.getByText("极光云现金总包更高，可作为锚点向星辰智能争取 Base 与签字费上浮。"),
      ).toBeInTheDocument(),
    );

    const calls = backend.commandCalls("job_generate_offer_advice");
    expect(calls).toHaveLength(1);
    expect(calls[0]?.args).toEqual({
      jobIds: ["offer-ai-b", "offer-ai-a"],
      targetJobId: "offer-ai-b",
    });

    // Structured advisor sections render cleanly
    expect(screen.getByText("现金回报")).toBeInTheDocument();
    expect(screen.getByText("极光云年包 64.0 万领先星辰智能 16.0 万。")).toBeInTheDocument();
    expect(screen.getByText("高现金年包")).toBeInTheDocument();
    expect(screen.getByText("RSU 需核实归属周期")).toBeInTheDocument();
    expect(
      screen.getByText("先确认极光云书面 Offer 细则再向目标公司发起复议"),
    ).toBeInTheDocument();
    expect(screen.getByText(customReport.counter_offer_script)).toBeInTheDocument();
    expect(
      screen.getByText("极光云截止 2026-12-10，请至少提前 2 天完成谈薪确认"),
    ).toBeInTheDocument();

    // Copy counter-offer script
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledTimes(1));
    expect(writeTextMock).toHaveBeenCalledWith(customReport.counter_offer_script);

    // Switch target Offer to 星辰智能 and re-run
    const targetSelect = screen.getByRole("combobox", { name: "目标谈薪 Offer" });
    fireEvent.mouseDown(targetSelect);
    await waitFor(() => {
      const option = document.querySelector(
        '.ant-select-item-option[title="星辰智能 · 前端架构师"]',
      );
      expect(option).not.toBeNull();
      fireEvent.click(option!);
    });

    fireEvent.click(screen.getByRole("button", { name: /AI 权衡与谈薪建议/ }));
    await waitFor(() =>
      expect(backend.commandCalls("job_generate_offer_advice")).toHaveLength(2),
    );
    expect(backend.commandCalls("job_generate_offer_advice")[1]?.args).toEqual({
      jobIds: ["offer-ai-b", "offer-ai-a"],
      targetJobId: "offer-ai-a",
    });
  });

  it("surfaces backend errors from job_generate_offer_advice cleanly without crashing", async () => {
    const jobA = makeJob({
      id: "offer-err-a",
      company_name: "星辰智能",
      title: "前端架构师",
      offer_package: { base_monthly_k: 32, months: 15 },
    });

    // No LLM configured -> fake backend returns configuration error
    setupBackend({ jobs: [jobA] });

    render(
      <OfferComparisonDrawer
        open
        onClose={() => {}}
        jobs={[jobA]}
        analyses={{}}
        onInspectJob={() => {}}
      />,
    );

    // Single offer hides target Select
    expect(screen.queryByRole("combobox", { name: "目标谈薪 Offer" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /AI 权衡与谈薪建议/ }));

    await waitFor(() =>
      expect(screen.getByText("请先配置大模型服务")).toBeInTheDocument(),
    );
    expect(screen.getByText("Offer 对比 · 1")).toBeInTheDocument();
  });
});
