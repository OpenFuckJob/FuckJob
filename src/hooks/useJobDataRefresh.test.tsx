import { act, renderHook, cleanup } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
import { listen } from "@tauri-apps/api/event";
import { useJobDataRefresh } from "./useJobDataRefresh";

let notify: () => void;
const unlisten = vi.fn();
beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  vi.mocked(listen).mockImplementation(async (_name, callback) => { notify = () => callback({} as never); return unlisten; });
});
afterEach(() => { cleanup(); vi.useRealTimers(); });
it("refreshes after a persisted-data event and by timer, then unsubscribes", async () => {
  const refresh = vi.fn().mockResolvedValue(undefined);
  const { unmount } = renderHook(() => useJobDataRefresh(refresh));
  await act(async () => { notify(); });
  expect(refresh).toHaveBeenCalledTimes(1);
  await act(async () => { vi.advanceTimersByTime(3000); });
  expect(refresh).toHaveBeenCalledTimes(2);
  await act(async () => { unmount(); });
  expect(unlisten).toHaveBeenCalledTimes(1);
});
it("serializes overlapping refreshes and reloads again when a second worker changes data", async () => {
  let finish!: () => void;
  const refresh = vi.fn().mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; })).mockResolvedValue(undefined);
  renderHook(() => useJobDataRefresh(refresh));
  await act(async () => { notify(); notify(); notify(); });
  expect(refresh).toHaveBeenCalledTimes(1);
  await act(async () => { finish(); });
  expect(refresh).toHaveBeenCalledTimes(2);
});
it("keeps event listener subscribed across intervalMs changes and respects enabled=false", async () => {
  const refresh = vi.fn().mockResolvedValue(undefined);
  const { rerender } = renderHook(
    ({ intervalMs, enabled }: { intervalMs: number; enabled: boolean }) =>
      useJobDataRefresh(refresh, intervalMs, { enabled }),
    { initialProps: { intervalMs: 20000, enabled: true } },
  );
  expect(listen).toHaveBeenCalledTimes(1);

  rerender({ intervalMs: 3000, enabled: true });
  expect(listen).toHaveBeenCalledTimes(1);
  expect(unlisten).not.toHaveBeenCalled();

  await act(async () => { vi.advanceTimersByTime(3000); });
  expect(refresh).toHaveBeenCalledTimes(1);

  rerender({ intervalMs: 3000, enabled: false });
  await act(async () => {
    vi.advanceTimersByTime(6000);
    notify();
    window.dispatchEvent(new Event("focus"));
  });
  expect(refresh).toHaveBeenCalledTimes(1);
});
it("coalesces overlapping focus/visibility triggers into bounded serial execution and skips while hidden (T1-CF23-05)", async () => {
  let resolveFirst!: () => void;
  const refresh = vi
    .fn()
    .mockImplementationOnce(() => new Promise<void>((resolve) => { resolveFirst = resolve; }))
    .mockResolvedValue(undefined);

  renderHook(() => useJobDataRefresh(refresh, 20000));

  // Two focus events 200ms apart while the first refresh is still in-flight coalesce to 1 dirty rerun
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
    vi.advanceTimersByTime(200);
    window.dispatchEvent(new Event("focus"));
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(refresh).toHaveBeenCalledTimes(1);

  await act(async () => {
    resolveFirst();
  });
  expect(refresh).toHaveBeenCalledTimes(2);

  // When document is hidden, focus events do not invoke refresh
  Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
  try {
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(refresh).toHaveBeenCalledTimes(2);
  } finally {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
  }
});

it("pauses interval polling while document is hidden and resumes when visible again", async () => {
  let hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  const refresh = vi.fn().mockResolvedValue(undefined);
  renderHook(() => useJobDataRefresh(refresh, 3000));

  try {
    await act(async () => {
      vi.advanceTimersByTime(3000);
    });
    expect(refresh).toHaveBeenCalledTimes(1);

    hidden = true;
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      vi.advanceTimersByTime(12000);
    });
    expect(refresh).toHaveBeenCalledTimes(1);

    hidden = false;
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(refresh).toHaveBeenCalledTimes(2);

    await act(async () => {
      vi.advanceTimersByTime(3000);
    });
    expect(refresh).toHaveBeenCalledTimes(3);
  } finally {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
  }
});
