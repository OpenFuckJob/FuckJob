import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);

import TaskHistoryDrawer, { formatDurationMs } from "./TaskHistoryDrawer";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { TaskRunRecord } from "@/types/rpa";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

function makeRecord(overrides: Partial<TaskRunRecord> = {}): TaskRunRecord {
  return {
    id: "run-1",
    platform: "boss",
    mode: "job_hunting",
    status: "succeeded",
    profile_id: "p1",
    profile_name: "前端主力",
    created_at: "2026-12-03T08:00:00Z",
    started_at: "2026-12-03T08:00:02Z",
    finished_at: "2026-12-03T08:02:17Z",
    duration_ms: 135_000,
    error: null,
    progress: {
      phase: "已完成",
      scanned: 42,
      greeted: 10,
      round_budget: 30,
      skip_salary: 3,
      skip_keyword: 2,
      skip_company: 1,
      skip_outsourcing: 4,
      skip_inactive: 5,
      skip_headhunter: 1,
      skip_ai: 2,
      skip_existing: 6,
    },
    ...overrides,
  };
}

afterEach(() => {
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

describe("formatDurationMs", () => {
  it("formats sub-second, seconds, minutes, and hours cleanly", () => {
    expect(formatDurationMs(450)).toBe("< 1s");
    expect(formatDurationMs(18_400)).toBe("18 秒");
    expect(formatDurationMs(135_000)).toBe("2 分 15 秒");
    expect(formatDurationMs(120_000)).toBe("2 分");
    expect(formatDurationMs(3_900_000)).toBe("1 小时 5 分");
    expect(formatDurationMs(3_600_000)).toBe("1 小时");
  });
});

describe("TaskHistoryDrawer", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("loads task history, displays progress with skip_outsourcing and error banner", async () => {
    const backend = setupBackend({
      taskHistory: [
        makeRecord({
          id: "run-boss-ok",
          platform: "boss",
          status: "succeeded",
          duration_ms: 135_000,
        }),
        makeRecord({
          id: "run-liepin-fail",
          platform: "liepin",
          mode: "reply_unread",
          status: "failed",
          profile_name: null,
          duration_ms: 18_000,
          error: "浏览器 CDP 连接已断开，请重试",
          progress: null,
        }),
        makeRecord({
          id: "run-51job-cancel",
          platform: "51job",
          mode: "sync_chat_history",
          status: "cancelled",
          profile_name: "全栈方案",
          duration_ms: 3_900_000,
          progress: null,
        }),
      ],
    });

    render(<TaskHistoryDrawer open onClose={vi.fn()} />);

    await waitFor(() =>
      expect(backend.commandCalls("list_task_history")).toHaveLength(1),
    );
    expect(backend.commandCalls("list_task_history")[0].args).toEqual({
      platform: null,
      limit: 100,
    });

    expect(await screen.findByText("运行历史 · 3")).toBeInTheDocument();
    expect(screen.getByText("已完成")).toBeInTheDocument();
    expect(screen.getByText("已失败")).toBeInTheDocument();
    expect(screen.getByText("已取消")).toBeInTheDocument();

    expect(screen.getByText("2 分 15 秒")).toBeInTheDocument();
    expect(screen.getByText("18 秒")).toBeInTheDocument();
    expect(screen.getByText("1 小时 5 分")).toBeInTheDocument();
    expect(screen.getByText("前端主力")).toBeInTheDocument();

    expect(screen.getByText("扫描 42 · 建联 10")).toBeInTheDocument();
    expect(screen.getByText("外包 4")).toBeInTheDocument();
    expect(screen.getByText("薪资 3")).toBeInTheDocument();

    expect(screen.getByRole("alert")).toHaveTextContent(
      "浏览器 CDP 连接已断开，请重试",
    );
  });

  it("filters by platform and ignores stale out-of-order responses", async () => {
    let resolveSlowAll:
      | ((res: { success: true; data: TaskRunRecord[]; error: null }) => void)
      | null = null;
    const bossRecord = makeRecord({ id: "boss-only", platform: "boss" });
    const liepinRecord = makeRecord({
      id: "liepin-only",
      platform: "liepin",
      mode: "reply_unread",
      progress: null,
    });

    const backend = setupBackend({
      taskHistory: [bossRecord, liepinRecord],
    });
    backend.setCommandOverride("list_task_history", (args) => {
      if (args.platform === null) {
        return new Promise((resolve) => {
          resolveSlowAll = resolve;
        });
      }
      return {
        success: true,
        data: [liepinRecord],
        error: null,
      };
    });

    render(<TaskHistoryDrawer open onClose={vi.fn()} />);
    await waitFor(() => expect(resolveSlowAll).not.toBeNull());

    // Switch filter to 猎聘 before initial "all" request resolves
    fireEvent.click(screen.getByText("猎聘"));
    expect(await screen.findByText("回复未读消息")).toBeInTheDocument();
    expect(
      backend.commandCalls("list_task_history").some(
        (call) =>
          (call.args as { platform?: string | null }).platform === "liepin",
      ),
    ).toBe(true);

    // Late resolution of initial request must NOT overwrite filtered list
    resolveSlowAll!({
      success: true,
      data: [bossRecord, liepinRecord],
      error: null,
    });
    await Promise.resolve();
    expect(screen.queryByText("单轮自动投递")).not.toBeInTheDocument();
    expect(screen.getByText("回复未读消息")).toBeInTheDocument();
  });

  it("clears persisted task history after confirmation", async () => {
    const backend = setupBackend({
      taskHistory: [makeRecord({ id: "run-clear-1" })],
    });

    render(<TaskHistoryDrawer open onClose={vi.fn()} />);
    expect(await screen.findByText("运行历史 · 1")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /清空历史/ }));
    expect(await screen.findByText("清空全部运行历史？")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /^清\s*空$/ }));

    await waitFor(() =>
      expect(backend.commandCalls("clear_task_history")).toHaveLength(1),
    );
    expect(await screen.findByText("暂无运行历史")).toBeInTheDocument();
    expect(backend.state.taskHistory).toHaveLength(0);
  });
});
