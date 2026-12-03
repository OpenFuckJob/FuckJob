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
import ConversionInsightsDrawer, {
  buildWeeklyReviewFilename,
} from "./ConversionInsightsDrawer";
import type { JobSearchOverview } from "../../types/job-detail";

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
  vi.restoreAllMocks();
});

function makeOverview(days: number): JobSearchOverview {
  return {
    days,
    metrics: {
      total_jobs: 20,
      communicated_jobs: 10,
      replied_jobs: 5,
      reply_rate: 50,
      resume_sent_jobs: 6,
      high_match_jobs: 4,
      interview_jobs: 2,
      interview_rate: 20,
    },
    previous_metrics:
      days === 0
        ? {
            total_jobs: 0,
            communicated_jobs: 0,
            replied_jobs: 0,
            reply_rate: 0,
            resume_sent_jobs: 0,
            high_match_jobs: 0,
            interview_jobs: 0,
            interview_rate: 0,
          }
        : {
            total_jobs: 16,
            communicated_jobs: 10,
            replied_jobs: 4,
            reply_rate: 40,
            resume_sent_jobs: 5,
            high_match_jobs: 3,
            interview_jobs: 1,
            interview_rate: 10,
          },
    daily_activity: [],
    source_distribution: [],
    active_conversations: [],
    profile_attribution: [
      {
        label: "前端主力",
        total_jobs: 20,
        communicated_jobs: 10,
        replied_jobs: 5,
        reply_rate: 50,
        resume_sent_jobs: 6,
        interview_jobs: 2,
        interview_rate: 20,
      },
    ],
    platform_attribution: [],
    query_attribution: [],
    greet_mode_attribution: [],
    salary_band_attribution: [],
    insight_summary: null,
    high_match_score: 80,
  };
}

describe("ConversionInsightsDrawer", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    setupBackend();
    vi.mocked(invoke).mockImplementation(async (_command, args) => {
      const days = (args as { days?: number } | undefined)?.days ?? 30;
      return { success: true, data: makeOverview(days), error: null };
    });
  });

  it("aligns reply-rate denominator with communicated_jobs and shows deltas for bounded ranges", async () => {
    render(<ConversionInsightsDrawer open onClose={() => {}} />);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_search_overview", { days: 30 }),
    );
    await waitFor(() =>
      expect(screen.getByText("已回 5 / 已建联 10 · 约面 2")).toBeInTheDocument(),
    );
    expect(screen.getAllByText(/较上期 \+10\.0%/).length).toBe(2);
  });

  it("maps 全部 to days: 0 and hides comparison delta pills", async () => {
    render(<ConversionInsightsDrawer open onClose={() => {}} />);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_search_overview", { days: 30 }),
    );

    fireEvent.click(screen.getByText("全部"));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_search_overview", { days: 0 }),
    );
    await waitFor(() => {
      expect(screen.queryByText(/较上期/)).not.toBeInTheDocument();
    });
    expect(screen.getByText("已回 5 / 已建联 10")).toBeInTheDocument();
    expect(screen.getByText("约面 2 / 已建联 10")).toBeInTheDocument();
  });

  it("T1-CF17-03: 切换近 7 天 -> 近 30 天 -> 全部 依次调用 job_search_overview(7/30/0) 并更新 KPI", async () => {
    setupBackend();
    backend.setCommandOverride("job_search_overview", (args) => {
      const days = typeof args.days === "number" ? args.days : 30;
      const base = makeOverview(days);
      if (days === 7) {
        return {
          success: true,
          data: {
            ...base,
            metrics: {
              ...base.metrics,
              total_jobs: 8,
              communicated_jobs: 6,
              replied_jobs: 3,
              reply_rate: 50,
              interview_jobs: 1,
              interview_rate: 16.7,
            },
          },
          error: null,
        };
      }
      return { success: true, data: base, error: null };
    });

    render(<ConversionInsightsDrawer open onClose={() => {}} />);

    await waitFor(() =>
      expect(backend.commandCalls("job_search_overview").map((c) => c.args)).toContainEqual({
        days: 30,
      }),
    );

    fireEvent.click(screen.getByText("近 7 天"));
    await waitFor(() =>
      expect(screen.getByText("已建联 6 · 简历 6")).toBeInTheDocument(),
    );
    expect(screen.getByText("已回复 3")).toBeInTheDocument();
    expect(screen.getByText("16.7%")).toBeInTheDocument();

    fireEvent.click(screen.getByText("近 30 天"));
    await waitFor(() =>
      expect(screen.getByText("已建联 10 · 简历 6")).toBeInTheDocument(),
    );

    fireEvent.click(screen.getByText("全部"));
    await waitFor(() =>
      expect(screen.getByText("已回 5 / 已建联 10")).toBeInTheDocument(),
    );

    expect(backend.commandCalls("job_search_overview").map((c) => c.args)).toEqual([
      { days: 30 },
      { days: 7 },
      { days: 30 },
      { days: 0 },
    ]);
  });

  it("T2-CF17-05: job_search_overview 返回 CommandResult::err 时展示错误提示且抽屉不崩溃", async () => {
    setupBackend();
    backend.failNextCommand("job_search_overview", "转化统计服务暂不可用");

    render(<ConversionInsightsDrawer open onClose={() => {}} />);

    await waitFor(() =>
      expect(screen.getByText("转化统计服务暂不可用")).toBeInTheDocument(),
    );
    expect(screen.getByText("转化复盘")).toBeInTheDocument();
  });

  it("renders analyzed/high-match KPIs, daily activity trend, greet_variant_attribution, and actionable recommendations", async () => {
    const richOverview: JobSearchOverview = {
      ...makeOverview(30),
      metrics: {
        ...makeOverview(30).metrics,
        analyzed_jobs: 14,
        high_match_jobs: 6,
      },
      daily_activity: [
        {
          date: "2026-12-01",
          jobs: 6,
          communicated: 6,
          replies: 2,
          resume_sent: 1,
          high_match: 1,
        },
        {
          date: "2026-12-02",
          jobs: 10,
          communicated: 10,
          replies: 4,
          resume_sent: 3,
          high_match: 2,
        },
      ],
      greet_variant_attribution: [
        {
          label: "技术栈直入",
          total_jobs: 12,
          communicated_jobs: 12,
          replied_jobs: 6,
          reply_rate: 50,
          resume_sent_jobs: 4,
          interview_jobs: 2,
          interview_rate: 16.7,
        },
        {
          label: "项目亮点版",
          total_jobs: 8,
          communicated_jobs: 8,
          replied_jobs: 2,
          reply_rate: 25,
          resume_sent_jobs: 1,
          interview_jobs: 0,
          interview_rate: 0,
        },
      ],
      recommendations: [
        {
          id: "rec-promote-1",
          kind: "promote_variant",
          title: "优先采用「技术栈直入」开场白",
          detail: "该变体回复率 50.0%，显著高于其他变体",
          action_label: "仅启用该变体",
          action_payload: "技术栈直入",
        },
        {
          id: "rec-pause-query",
          kind: "pause_query",
          title: "暂停低效搜索词「测试开发」",
          detail: "近 30 天建联 15 次且 0 回复",
          action_label: "移出搜索词",
          action_payload: "测试开发",
        },
      ],
    };

    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: richOverview,
      error: null,
    });
    const onApplyRecommendation = vi.fn();

    render(
      <ConversionInsightsDrawer
        open
        onClose={() => {}}
        onApplyRecommendation={onApplyRecommendation}
      />,
    );

    // Analyzed & high-match KPIs
    expect(await screen.findByText("已分析岗位")).toBeInTheDocument();
    expect(screen.getByText("14")).toBeInTheDocument();
    expect(screen.getByText("高匹配岗位")).toBeInTheDocument();

    // Daily trend strip
    expect(screen.getByText("每日趋势 · 2 天")).toBeInTheDocument();
    expect(screen.getByText("建联 16")).toBeInTheDocument();
    expect(screen.getByText("回复 6")).toBeInTheDocument();
    expect(screen.getByText("12-01")).toBeInTheDocument();
    expect(screen.getByText("12-02")).toBeInTheDocument();

    // Greet variant A/B attribution
    expect(screen.getByText("开场白变体对比 · 2")).toBeInTheDocument();
    expect(screen.getByText("技术栈直入")).toBeInTheDocument();
    expect(screen.getByText("项目亮点版")).toBeInTheDocument();

    // Actionable recommendations
    expect(screen.getByText("优化建议 · 2")).toBeInTheDocument();
    expect(screen.getByText("优先采用「技术栈直入」开场白")).toBeInTheDocument();
    const promoteBtn = screen.getByRole("button", { name: /仅启用该变体/ });
    fireEvent.click(promoteBtn);

    await waitFor(() =>
      expect(onApplyRecommendation).toHaveBeenCalledWith(
        expect.objectContaining({
          id: "rec-promote-1",
          kind: "promote_variant",
          action_payload: "技术栈直入",
        }),
      ),
    );
    expect(await screen.findByRole("button", { name: /已应用/ })).toBeDisabled();
  });

  it("exports weekly review Markdown via export_weekly_review_markdown + write_export_text_file and copies via clipboard", async () => {
    expect(buildWeeklyReviewFilename(new Date(2026, 11, 3))).toBe(
      "offerflow-weekly-review-20261203.md",
    );

    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/offerflow-weekly-review-20261203.md",
    });

    render(<ConversionInsightsDrawer open onClose={() => {}} />);
    await waitFor(() =>
      expect(backend.commandCalls("job_search_overview")).toHaveLength(1),
    );

    // Switch to 近 7 天 then export weekly review
    fireEvent.click(screen.getByText("近 7 天"));
    await waitFor(() =>
      expect(backend.commandCalls("job_search_overview")).toHaveLength(2),
    );

    fireEvent.click(screen.getByRole("button", { name: /导出周报/ }));
    await waitFor(() =>
      expect(backend.commandCalls("export_weekly_review_markdown")).toHaveLength(1),
    );
    expect(backend.commandCalls("export_weekly_review_markdown")[0]?.args).toEqual({
      days: 7,
    });
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    expect(
      backend.state.writtenFiles["/tmp/offerflow-weekly-review-20261203.md"],
    ).toContain("# 求职转化复盘周报 · 近 7 天");

    // Copy weekly review to clipboard
    fireEvent.click(screen.getByRole("button", { name: /复制周报/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledTimes(1));
    expect(writeTextMock.mock.calls[0]?.[0]).toContain("# 求职转化复盘周报 · 近 7 天");
  });

  it("returns 0..100 rates from fakeTauriBackend, ignores stale out-of-order range responses, scrolls trend strip to latest date, and does not lock 已应用 when onApplyRecommendation returns false", async () => {
    setupBackend({
      jobs: [
        {
          id: "boss:ov-1",
          platform: "boss",
          title: "架构师",
          company_name: "甲公司",
          detail: "",
          salary: "40-60K",
          location: "上海",
          is_reply: true,
          is_send_resume: true,
          created_at: "2026-12-01 10:00:00",
          resume_sent_at: "2026-12-01 10:05:00",
          updated_at: "2026-12-01 10:10:00",
          communication_status: "interview_invited",
          effective_stage: "interview_scheduled",
          unread_count: 0,
        },
        {
          id: "boss:ov-2",
          platform: "boss",
          title: "研发工程师",
          company_name: "乙公司",
          detail: "",
          salary: "30-45K",
          location: "上海",
          is_reply: false,
          is_send_resume: false,
          created_at: "2026-12-02 10:00:00",
          resume_sent_at: null,
          updated_at: "2026-12-02 10:10:00",
          communication_status: "no_reply",
          effective_stage: "pending",
          unread_count: 0,
        },
      ],
    });

    // Verify fakeTauriBackend returns 0..100 percentages matching Rust overview.rs
    const rawOverview = await invoke<{ success: boolean; data: JobSearchOverview }>(
      "job_search_overview",
      { days: 30 },
    );
    expect(rawOverview.success).toBe(true);
    expect(rawOverview.data.metrics.reply_rate).toBe(50);
    expect(rawOverview.data.metrics.interview_rate).toBe(50);
    expect(rawOverview.data.platform_attribution[0]?.reply_rate).toBe(50);
    expect(rawOverview.data.platform_attribution[0]?.interview_rate).toBe(50);

    // Out-of-order range responses: slow 30d vs fast 7d
    let resolveSlow30d: ((value: { success: true; data: JobSearchOverview; error: null }) => void) | null =
      null;
    const overview7d: JobSearchOverview = {
      ...makeOverview(7),
      metrics: {
        ...makeOverview(7).metrics,
        total_jobs: 9,
        communicated_jobs: 6,
        replied_jobs: 4,
        reply_rate: 66.7,
        interview_jobs: 2,
        interview_rate: 33.3,
      },
      daily_activity: [
        { date: "2026-12-01", jobs: 3, communicated: 3, replies: 1, resume_sent: 1, high_match: 1 },
        { date: "2026-12-02", jobs: 6, communicated: 6, replies: 3, resume_sent: 2, high_match: 1 },
      ],
      recommendations: [
        {
          id: "rec-redirect",
          kind: "pause_query",
          title: "前往调整搜索词",
          detail: "需在设置中手动调整",
          action_label: "前往调整",
          action_payload: "不存在的词",
        },
        {
          id: "rec-apply",
          kind: "lower_threshold",
          title: "下调初筛阈值",
          detail: "提高召回率",
          action_label: "下调阈值",
          action_payload: "70",
        },
      ],
    };

    backend.setCommandOverride("job_search_overview", (args) => {
      if (args.days === 30) {
        return new Promise((resolve) => {
          resolveSlow30d = resolve;
        });
      }
      return {
        success: true,
        data: {
          ...overview7d,
          days: typeof args.days === "number" ? args.days : 7,
          daily_activity: [...overview7d.daily_activity],
        },
        error: null,
      };
    });

    const onApplyRecommendation = vi.fn(async (rec: { id: string }) => {
      return rec.id === "rec-apply";
    });

    render(
      <ConversionInsightsDrawer
        open
        onClose={() => {}}
        onApplyRecommendation={onApplyRecommendation}
      />,
    );

    await waitFor(() => expect(resolveSlow30d).not.toBeNull());

    // Switch to 近 7 天 before 30d resolves
    fireEvent.click(screen.getByText("近 7 天"));
    expect(await screen.findByText("66.7%")).toBeInTheDocument();

    // Now resolve the stale 30d response -> must NOT overwrite 7d KPI
    resolveSlow30d!({
      success: true,
      data: {
        ...makeOverview(30),
        metrics: {
          ...makeOverview(30).metrics,
          reply_rate: 12.5,
        },
      },
      error: null,
    });
    await Promise.resolve();
    expect(screen.getByText("66.7%")).toBeInTheDocument();
    expect(screen.queryByText("12.5%")).not.toBeInTheDocument();

    // Auto-scroll trend strip to scrollWidth when daily_activity renders
    const trendStrip = screen.getByRole("list", { name: "每日建联与回复趋势" });
    Object.defineProperty(trendStrip, "scrollWidth", {
      value: 420,
      configurable: true,
    });
    // Trigger another load so effect observes the mocked scrollWidth
    fireEvent.click(screen.getByText("全部"));
    await waitFor(() => expect(trendStrip.scrollLeft).toBe(420));

    // Redirect-only fallback returning false does NOT lock button as 已应用
    const redirectBtn = screen.getByRole("button", { name: /前往调整/ });
    fireEvent.click(redirectBtn);
    await waitFor(() => expect(onApplyRecommendation).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(redirectBtn).not.toHaveClass("ant-btn-loading"));
    expect(redirectBtn).not.toBeDisabled();
    expect(redirectBtn).toHaveTextContent("前往调整");

    // Returning true locks button as 已应用
    const applyBtn = screen.getByRole("button", { name: /下调阈值/ });
    fireEvent.click(applyBtn);
    expect(await screen.findByRole("button", { name: /已应用/ })).toBeDisabled();
  });
});
