import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import ConversionInsightsDrawer from "./ConversionInsightsDrawer";
import type { JobSearchOverview } from "../../types/job-detail";

afterEach(cleanup);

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
});
