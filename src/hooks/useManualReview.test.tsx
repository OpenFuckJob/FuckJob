import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { ManualReviewRecord } from "@/types/manual-review";
import { useManualReview } from "./useManualReview";

function makeRecord(overrides: Partial<ManualReviewRecord> = {}): ManualReviewRecord {
  return {
    id: "boss:conv-1",
    platform: "boss",
    conversation_id: "conv-1",
    job_id: "boss:job-1",
    job_name: "Rust 后端",
    company_name: "星辰科技",
    reason: "risk_keyword",
    detail: "索要微信号",
    last_message: "方便加个微信吗",
    created_at: 1_700_000_000_000,
    updated_at: 1_700_000_000_000,
    hit_count: 1,
    ...overrides,
  };
}

describe("useManualReview", () => {
  const unlisten = vi.fn();

  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    vi.mocked(listen).mockResolvedValue(unlisten);
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
  });

  afterEach(() => {
    cleanup();
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    vi.useRealTimers();
  });

  it("keeps the same records reference when polled payload is unchanged", async () => {
    vi.mocked(invoke).mockImplementation(async () => ({
      success: true,
      data: [makeRecord()],
      error: null,
    }));

    const { result } = renderHook(() => useManualReview(true));
    await act(async () => {
      await Promise.resolve();
    });

    const firstRecordsRef = result.current.records;
    expect(firstRecordsRef).toHaveLength(1);

    await act(async () => {
      vi.advanceTimersByTime(30_000);
      await Promise.resolve();
    });

    expect(invoke).toHaveBeenCalledTimes(2);
    expect(result.current.records).toBe(firstRecordsRef);
  });

  it("pauses polling while document.hidden and resumes on visibilitychange", async () => {
    let hidden = false;
    Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: [makeRecord()],
      error: null,
    });

    renderHook(() => useManualReview(true));
    await act(async () => {
      await Promise.resolve();
    });
    expect(invoke).toHaveBeenCalledTimes(1);

    hidden = true;
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      vi.advanceTimersByTime(90_000);
      await Promise.resolve();
    });
    expect(invoke).toHaveBeenCalledTimes(1);

    hidden = false;
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await Promise.resolve();
    });
    expect(invoke).toHaveBeenCalledTimes(2);

    await act(async () => {
      vi.advanceTimersByTime(30_000);
      await Promise.resolve();
    });
    expect(invoke).toHaveBeenCalledTimes(3);
  });
});
