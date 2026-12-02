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
import ConversionInsightsDrawer from "./ConversionInsightsDrawer";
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
  antdMessage.destroy();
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
});
