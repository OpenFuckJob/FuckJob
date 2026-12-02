import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { InterviewJobAnalysis } from "../../types/analysis";
import type { JobListItem } from "../../types/job-detail";
import OfferComparisonDrawer, {
  buildOfferComparisonRows,
  calcAnnualPackageWan,
  getOfferDeadlineInfo,
  hasOfferPackage,
} from "./OfferComparisonDrawer";

afterEach(cleanup);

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
});
