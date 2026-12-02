import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { LlmUsagePanel } from "./LlmUsagePanel";
import type { LlmUsageSummary } from "@/types/audit";

afterEach(cleanup);

function makeSummary(overrides: Partial<LlmUsageSummary> = {}): LlmUsageSummary {
  return {
    days: 7,
    total_calls: 42,
    total_prompt_tokens: 120_000,
    total_completion_tokens: 30_000,
    total_tokens: 150_000,
    total_cost_cny: 3.45,
    today_tokens: 25_000,
    today_cost_cny: 0.85,
    daily_budget_cny: 1.0,
    budget_exceeded: false,
    daily: [
      {
        date: "2026-12-02",
        calls: 10,
        prompt_tokens: 20_000,
        completion_tokens: 5_000,
        total_tokens: 25_000,
        estimated_cost_cny: 0.85,
      },
    ],
    by_task: [
      {
        task_kind: "job_match",
        calls: 24,
        prompt_tokens: 70_000,
        completion_tokens: 10_000,
        total_tokens: 80_000,
        estimated_cost_cny: 1.6,
      },
      {
        task_kind: "reply_decision",
        calls: 10,
        prompt_tokens: 30_000,
        completion_tokens: 12_000,
        total_tokens: 42_000,
        estimated_cost_cny: 1.15,
      },
      {
        task_kind: "job_analysis",
        calls: 8,
        prompt_tokens: 20_000,
        completion_tokens: 8_000,
        total_tokens: 28_000,
        estimated_cost_cny: 0.7,
      },
    ],
    by_model: [
      {
        model: "deepseek-chat",
        calls: 34,
        prompt_tokens: 100_000,
        completion_tokens: 22_000,
        total_tokens: 122_000,
        estimated_cost_cny: 2.1,
      },
      {
        model: "gpt-4o",
        calls: 8,
        prompt_tokens: 20_000,
        completion_tokens: 8_000,
        total_tokens: 28_000,
        estimated_cost_cny: 1.35,
      },
    ],
    ...overrides,
  };
}

describe("LlmUsagePanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("switches ranges (7/30/0) and renders KPI strip plus task and model breakdowns", async () => {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "get_llm_usage_summary") {
        const days = (args as { days?: number })?.days ?? 7;
        return {
          success: true,
          data: makeSummary({
            days,
            total_calls: days === 0 ? 180 : days === 30 ? 96 : 42,
            total_cost_cny: days === 0 ? 15.2 : days === 30 ? 8.1 : 3.45,
          }),
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<LlmUsagePanel dailyBudgetCny={5} onDailyBudgetChange={vi.fn()} />);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("get_llm_usage_summary", { days: 7 }),
    );
    expect(await screen.findByText("¥0.85 · 25K tok")).toBeInTheDocument();
    expect(screen.getByText("¥3.45")).toBeInTheDocument();
    expect(screen.getByText("42")).toBeInTheDocument();
    expect(screen.getByText("150K tok")).toBeInTheDocument();

    // Chinese task kind labels & model breakdown
    expect(screen.getByText("岗位筛选")).toBeInTheDocument();
    expect(screen.getByText("自动回复")).toBeInTheDocument();
    expect(screen.getByText("岗位分析")).toBeInTheDocument();
    expect(screen.getByText("deepseek-chat")).toBeInTheDocument();
    expect(screen.getByText("gpt-4o")).toBeInTheDocument();

    // Switch to 近 30 天
    fireEvent.click(screen.getByText("近 30 天"));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("get_llm_usage_summary", { days: 30 }),
    );
    expect(await screen.findByText("¥8.10")).toBeInTheDocument();

    // Switch to 全部 (days: 0)
    fireEvent.click(screen.getByText("全部"));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("get_llm_usage_summary", { days: 0 }),
    );
    expect(await screen.findByText("¥15.20")).toBeInTheDocument();
  });

  it("shows budget alert when budget_exceeded and emits budget edits", async () => {
    const onDailyBudgetChange = vi.fn();
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: makeSummary({
        today_cost_cny: 2.5,
        daily_budget_cny: 2.0,
        budget_exceeded: true,
      }),
      error: null,
    });

    render(
      <LlmUsagePanel
        dailyBudgetCny={2.0}
        onDailyBudgetChange={onDailyBudgetChange}
      />,
    );

    expect(await screen.findByText("已超每日预算")).toBeInTheDocument();

    const budgetInput = screen.getByLabelText("每日预算");
    fireEvent.change(budgetInput, { target: { value: "10" } });
    await waitFor(() => expect(onDailyBudgetChange).toHaveBeenCalledWith(10));
  });

  it("clears llm usage ledger after confirmation", async () => {
    let cleared = false;
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "clear_llm_usage_ledger") {
        cleared = true;
        return { success: true, data: null, error: null };
      }
      if (command === "get_llm_usage_summary") {
        return {
          success: true,
          data: cleared
            ? makeSummary({
                total_calls: 0,
                total_tokens: 0,
                total_cost_cny: 0,
                today_tokens: 0,
                today_cost_cny: 0,
                by_task: [],
                by_model: [],
              })
            : makeSummary(),
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<LlmUsagePanel />);
    expect(await screen.findByText("deepseek-chat")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /清空记录/ }));
    expect(await screen.findByText("清空全部用量记录？")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "清 空" }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("clear_llm_usage_ledger"),
    );
    await waitFor(() =>
      expect(screen.getByText("¥0.00 · 0 tok")).toBeInTheDocument(),
    );
  });
});
