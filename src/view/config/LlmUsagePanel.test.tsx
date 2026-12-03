import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);

import { LlmUsagePanel } from "./LlmUsagePanel";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { LlmUsageSummary } from "@/types/audit";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.restoreAllMocks();
});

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
    setupBackend();
  });

  it("switches ranges (7/30/0) and renders KPI strip plus task and model breakdowns", async () => {
    const backend = setupBackend();
    backend.setCommandOverride("get_llm_usage_summary", (args) => {
      const days = typeof args.days === "number" ? args.days : 7;
      return {
        success: true,
        data: makeSummary({
          days,
          total_calls: days === 0 ? 180 : days === 30 ? 96 : 42,
          total_cost_cny: days === 0 ? 15.2 : days === 30 ? 8.1 : 3.45,
        }),
        error: null,
      };
    });

    render(<LlmUsagePanel dailyBudgetCny={5} onDailyBudgetChange={vi.fn()} />);

    await waitFor(() => {
      const calls = backend.commandCalls("get_llm_usage_summary");
      expect(calls[0]?.args).toEqual({ days: 7 });
    });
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
      expect(
        backend
          .commandCalls("get_llm_usage_summary")
          .some((c) => (c.args as { days: number }).days === 30),
      ).toBe(true),
    );
    expect(await screen.findByText("¥8.10")).toBeInTheDocument();

    // Switch to 全部 (days: 0)
    fireEvent.click(screen.getByText("全部"));
    await waitFor(() =>
      expect(
        backend
          .commandCalls("get_llm_usage_summary")
          .some((c) => (c.args as { days: number }).days === 0),
      ).toBe(true),
    );
    expect(await screen.findByText("¥15.20")).toBeInTheDocument();
  });

  it("T1-CF22-04: displays today cost 2.50 against daily_budget_cny 5.00 and per-task token breakdown", async () => {
    setupBackend({
      llmUsage: makeSummary({
        today_cost_cny: 2.5,
        today_tokens: 45_000,
        daily_budget_cny: 5.0,
        budget_exceeded: false,
      }),
    });

    render(<LlmUsagePanel dailyBudgetCny={5.0} onDailyBudgetChange={vi.fn()} />);

    expect(await screen.findByText("¥2.50 · 45K tok")).toBeInTheDocument();
    expect(screen.getByText("上限 ¥5.00")).toBeInTheDocument();
    expect(screen.queryByText("已超每日预算")).not.toBeInTheDocument();
    expect(screen.getByText("24 次 · 80K tok · ¥1.60")).toBeInTheDocument();
    expect(screen.getByText("10 次 · 42K tok · ¥1.15")).toBeInTheDocument();
  });

  it("T2-CF22-02: shows budget alert when today_cost_cny >= daily_budget_cny (1.05 >= 1.00) and emits budget edits", async () => {
    const onDailyBudgetChange = vi.fn();
    setupBackend({
      llmUsage: makeSummary({
        today_cost_cny: 1.05,
        daily_budget_cny: 1.0,
        budget_exceeded: false,
      }),
    });

    render(
      <LlmUsagePanel
        dailyBudgetCny={1.0}
        onDailyBudgetChange={onDailyBudgetChange}
      />,
    );

    expect(await screen.findByText("已超每日预算")).toBeInTheDocument();
    expect(screen.getByText("上限 ¥1.00")).toBeInTheDocument();

    const budgetInput = screen.getByLabelText("每日预算");
    fireEvent.change(budgetInput, { target: { value: "10" } });
    await waitFor(() => expect(onDailyBudgetChange).toHaveBeenCalledWith(10));
  });

  it("clears llm usage ledger after confirmation", async () => {
    const backend = setupBackend({
      llmUsage: makeSummary(),
    });

    render(<LlmUsagePanel />);
    expect(await screen.findByText("deepseek-chat")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /清空记录/ }));
    expect(await screen.findByText("清空全部用量记录？")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "清 空" }));

    await waitFor(() =>
      expect(backend.commandCalls("clear_llm_usage_ledger")).toHaveLength(1),
    );
    await waitFor(() =>
      expect(screen.getByText("¥0.00 · 0 tok")).toBeInTheDocument(),
    );
  });

  it("renders daily cost/token trend and supports adding, editing, and deleting custom model_pricing entries", async () => {
    setupBackend({
      llmUsage: makeSummary({
        daily: [
          {
            date: "2026-12-01",
            calls: 12,
            prompt_tokens: 30_000,
            completion_tokens: 10_000,
            total_tokens: 40_000,
            estimated_cost_cny: 1.2,
          },
          {
            date: "2026-12-02",
            calls: 10,
            prompt_tokens: 20_000,
            completion_tokens: 5_000,
            total_tokens: 25_000,
            estimated_cost_cny: 0.85,
          },
        ],
      }),
    });

    const onUpdatePricing = vi.fn();
    const { rerender } = render(
      <LlmUsagePanel
        modelPricing={[
          {
            model_pattern: "deepseek-chat",
            input_per_million_cny: 1.5,
            output_per_million_cny: 3.0,
          },
        ]}
        onUpdatePricing={onUpdatePricing}
      />,
    );

    // Daily trend list
    expect(await screen.findByText("每日趋势")).toBeInTheDocument();
    expect(screen.getByText("2 天")).toBeInTheDocument();
    expect(screen.getByText("2026-12-01")).toBeInTheDocument();
    expect(screen.getByText("12 次 · 40K tok · ¥1.20")).toBeInTheDocument();
    expect(screen.getByText("2026-12-02")).toBeInTheDocument();

    // Expand custom model pricing collapsible section
    fireEvent.click(screen.getByText("自定义模型单价 · 1"));
    const patternInput = await screen.findByLabelText("模型匹配 1");
    expect(patternInput).toHaveValue("deepseek-chat");

    // Add a new pricing entry
    fireEvent.click(screen.getByRole("button", { name: /新增单价/ }));
    expect(onUpdatePricing).toHaveBeenLastCalledWith([
      {
        model_pattern: "deepseek-chat",
        input_per_million_cny: 1.5,
        output_per_million_cny: 3.0,
      },
      {
        model_pattern: "",
        input_per_million_cny: 1,
        output_per_million_cny: 2,
      },
    ]);

    // Rerender with 2 entries, edit pattern of 2nd, then delete 1st
    const twoEntries = onUpdatePricing.mock.calls[0][0];
    rerender(
      <LlmUsagePanel
        modelPricing={twoEntries}
        onUpdatePricing={onUpdatePricing}
      />,
    );

    fireEvent.change(screen.getByLabelText("模型匹配 2"), {
      target: { value: "qwen-max" },
    });
    expect(onUpdatePricing).toHaveBeenLastCalledWith([
      twoEntries[0],
      { ...twoEntries[1], model_pattern: "qwen-max" },
    ]);

    fireEvent.click(screen.getByRole("button", { name: "删除单价 1" }));
    expect(onUpdatePricing).toHaveBeenLastCalledWith([twoEntries[1]]);
  });
});
