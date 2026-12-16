import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);
vi.mock("@tauri-apps/api/app", async () => (await import("@/test/fakeTauriBackend")).tauriAppMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);
vi.mock("@tauri-apps/plugin-updater", async () => (await import("@/test/fakeTauriBackend")).tauriUpdaterMock);
vi.mock("@tauri-apps/plugin-process", async () => (await import("@/test/fakeTauriBackend")).tauriProcessMock);

import App from "./App";
import type { FakeUpdateDownloadEvent } from "@/test/fakeTauriBackend";
import type { ManualReviewRecord } from "@/types/manual-review";
import type { JobTaskInfo } from "@/types/rpa";
import {
  cleanupAppE2eTest,
  getHeaderManualReviewButton,
  makeJob,
  makeManualReview,
  openAboutPanel,
  preloadAppLazyViews,
  resetAppE2eDom,
  setupBackend,
  waitForMainShellReady,
} from "./App.e2e-helpers";

beforeAll(async () => {
  await preloadAppLazyViews();
}, 30_000);

beforeEach(() => {
  resetAppE2eDom();
});

afterEach(() => {
  cleanupAppE2eTest();
});

describe("CF-01 & CF-02: Desktop Shell, Navigation, Theme, Badges & Tray", () => {
  it("T1-CF01-01: switches across 3 top-level tabs and updates aria-current='page'", async () => {
    setupBackend({ jobs: [makeJob()] });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    const wsBtn = within(nav).getByRole("button", { name: /自动投递/ });
    const jdBtn = within(nav).getByRole("button", { name: /沟通与进度/ });
    const cfgBtn = within(nav).getByRole("button", { name: /求职设置/ });

    expect(wsBtn).toHaveAttribute("aria-current", "page");

    fireEvent.click(jdBtn);
    await waitFor(() => expect(jdBtn).toHaveAttribute("aria-current", "page"));
    expect(wsBtn).not.toHaveAttribute("aria-current", "page");
    expect(await screen.findByText("前端架构师")).toBeInTheDocument();

    fireEvent.click(cfgBtn);
    await waitFor(() => expect(cfgBtn).toHaveAttribute("aria-current", "page"));
    expect(await screen.findByRole("button", { name: /进入高级设置/ })).toBeInTheDocument();

    fireEvent.click(wsBtn);
    await waitFor(() => expect(wsBtn).toHaveAttribute("aria-current", "page"));
  });

  it("T1-CF01-02 & T2-CF01-05: Cmd+1/2/3 switches tabs deterministically even in rapid succession", async () => {
    setupBackend({ jobs: [makeJob()] });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });

    fireEvent.keyDown(window, { key: "2", metaKey: true });
    await waitFor(() =>
      expect(within(nav).getByRole("button", { name: /沟通与进度/ })).toHaveAttribute(
        "aria-current",
        "page",
      ),
    );

    fireEvent.keyDown(window, { key: "3", metaKey: true });
    await waitFor(() =>
      expect(within(nav).getByRole("button", { name: /求职设置/ })).toHaveAttribute(
        "aria-current",
        "page",
      ),
    );

    // T2-CF01-05: rapid burst settles deterministically on job-data (⌘2)
    fireEvent.keyDown(window, { key: "1", metaKey: true });
    fireEvent.keyDown(window, { key: "2", metaKey: true });
    fireEvent.keyDown(window, { key: "3", metaKey: true });
    fireEvent.keyDown(window, { key: "2", metaKey: true });
    await waitFor(() =>
      expect(within(nav).getByRole("button", { name: /沟通与进度/ })).toHaveAttribute(
        "aria-current",
        "page",
      ),
    );
  });

  it("T2-CF01-02: plain key '2' inside focused textarea does not switch tabs", async () => {
    setupBackend({ jobs: [makeJob()] });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    await waitFor(() =>
      expect(within(nav).getByRole("button", { name: /求职设置/ })).toHaveAttribute(
        "aria-current",
        "page",
      ),
    );

    const textarea = await screen.findByPlaceholderText(/我有 5 年前端架构/);
    textarea.focus();
    fireEvent.keyDown(textarea, { key: "2" });

    expect(within(nav).getByRole("button", { name: /求职设置/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });

  it("T1-CF01-03: cycles theme system -> light -> dark -> system and persists to localStorage", async () => {
    setupBackend();
    render(<App />);
    await waitForMainShellReady();

    expect(document.documentElement.dataset.theme).toBe("light");

    fireEvent.click(screen.getByRole("button", { name: /切换主题，当前为跟随系统/ }));
    expect(window.localStorage.getItem("offerflow_theme_mode")).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");

    fireEvent.click(screen.getByRole("button", { name: /切换主题，当前为浅色模式/ }));
    expect(window.localStorage.getItem("offerflow_theme_mode")).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");

    fireEvent.click(screen.getByRole("button", { name: /切换主题，当前为深色模式/ }));
    expect(window.localStorage.getItem("offerflow_theme_mode")).toBe("system");
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it("T1-CF01-04 & T2-CF01-03: shows aggregated unread/manual-review badges and hides zero unread pill", async () => {
    const backend = setupBackend({
      jobs: [
        makeJob({ id: "boss:1", unread_count: 3 }),
        makeJob({ id: "boss:2", unread_count: 2 }),
      ],
      manualReviews: [
        makeManualReview({ id: "boss:c1", conversation_id: "c1" }),
        makeManualReview({ id: "boss:c2", conversation_id: "c2" }),
        makeManualReview({ id: "boss:c3", conversation_id: "c3" }),
        makeManualReview({ id: "boss:c4", conversation_id: "c4" }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    expect(await screen.findByLabelText("未读 5")).toHaveTextContent("5");
    await waitFor(() =>
      expect(
        getHeaderManualReviewButton().querySelector(".ant-badge-count")?.getAttribute("title"),
      ).toBe("4"),
    );

    // T2-CF01-03: zero unread jobs hides .of-nav-badge
    backend.state.jobs = [makeJob({ id: "boss:1", unread_count: 0 })];
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    await waitFor(() => expect(screen.queryByLabelText(/未读/)).not.toBeInTheDocument());
  });

  it("T1-CF01-05: displays aggregate running and queued task pill in header", async () => {
    const tasks: JobTaskInfo[] = [
      {
        task_id: "t-run",
        platform: "boss",
        mode: "job_hunting",
        status: "running",
        created_at: "2026-12-02T08:00:00Z",
        started_at: "2026-12-02T08:00:01Z",
        finished_at: null,
        error: null,
      },
      {
        task_id: "t-queue",
        platform: "boss",
        mode: "reply_unread",
        status: "queued",
        created_at: "2026-12-02T08:00:02Z",
        started_at: null,
        finished_at: null,
        error: null,
      },
    ];
    setupBackend({ tasks });
    render(<App />);
    await waitForMainShellReady();

    expect(await screen.findByText("运行中 1 · 排队 1")).toBeInTheDocument();

    const queueItems = Array.from(document.querySelectorAll(".ws-queue-item"));
    expect(queueItems.length).toBeGreaterThanOrEqual(2);
    for (const item of queueItems) {
      const interactiveRoots = Array.from(item.querySelectorAll('button, [role="button"]'));
      expect(interactiveRoots.length).toBeGreaterThanOrEqual(1);
      for (const root of interactiveRoots) {
        expect(
          root.querySelector('button, a[href], [role="button"], input, select, textarea'),
        ).toBeNull();
      }
    }

    const firstCardTrigger = queueItems[0].querySelector('[role="button"]') as HTMLElement;
    const spaceEvent = new KeyboardEvent("keydown", {
      key: " ",
      bubbles: true,
      cancelable: true,
    });
    firstCardTrigger.dispatchEvent(spaceEvent);
    expect(spaceEvent.defaultPrevented).toBe(true);
    await waitFor(() => expect(firstCardTrigger).toHaveAttribute("aria-pressed", "true"));
  });

  it("T2-CF01-01: renders recoverable error Alert when load_app_config fails and recovers on Retry", async () => {
    const backend = setupBackend();
    backend.failNextCommand("load_app_config", "disk read error");
    render(<App />);

    expect(await screen.findByText("无法加载本地配置")).toBeInTheDocument();
    expect(screen.getByText("disk read error")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /重\s*试/ }));
    await waitForMainShellReady();
  });

  it("T1-CF02-03 & T2-CF02-05: handles tray-action sync_boss and idle stop_all cleanly", async () => {
    const backend = setupBackend({ jobs: [makeJob()], tasks: [] });
    render(<App />);
    await waitForMainShellReady();

    await act(async () => {
      await backend.emit("tray-action", "sync_boss");
    });
    await waitFor(() => {
      const syncCalls = backend.commandCalls("sync_platform_status");
      expect(syncCalls).toHaveLength(1);
      expect(syncCalls[0].args).toEqual({ platform: "boss" });
    });

    await act(async () => {
      await backend.emit("tray-action", "stop_all");
    });
    await waitFor(() => {
      const stopCalls = backend.commandCalls("stop_job_task");
      expect(stopCalls).toHaveLength(1);
      expect(stopCalls[0].args).toEqual({});
    });
  });
});

describe("CF-04: Auto-Updater & Safe Markdown Release Notes", () => {
  it("T1-CF04-01, T1-CF04-03, T1-CF04-04 & T2-CF04-01: opens modal, escapes unsafe HTML, downloads & relaunches", async () => {
    vi.resetModules();
    const { default: FreshApp } = await import("./App");

    const downloadAndInstall = vi.fn(
      async (onEvent?: (ev: FakeUpdateDownloadEvent) => void) => {
        onEvent?.({ event: "Started", data: { contentLength: 1000 } });
        onEvent?.({ event: "Progress", data: { chunkLength: 500 } });
        onEvent?.({ event: "Progress", data: { chunkLength: 500 } });
        onEvent?.({ event: "Finished", data: {} });
      },
    );

    const backend = setupBackend({
      isTauri: true,
      nextUpdate: null,
    });
    render(<FreshApp />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.updateCheckCount).toBe(1));

    backend.setNextUpdate({
      version: "0.3.0",
      body: '**新特性** <script>alert(1)</script> <img src=x onerror=alert(1)> [click](javascript:alert(1))',
      downloadAndInstall,
    });

    await openAboutPanel();
    fireEvent.click(screen.getByRole("button", { name: /检查更新/ }));

    expect(await screen.findByRole("dialog", { name: "发现新版本 v0.3.0" })).toBeInTheDocument();
    await waitFor(() =>
      expect(document.querySelector(".updater-release-notes")).toBeTruthy(),
    );
    const notesContainer = document.querySelector(".updater-release-notes") as HTMLElement;
    expect(notesContainer.querySelector("strong")).toHaveTextContent("新特性");
    expect(notesContainer.querySelectorAll("script")).toHaveLength(0);
    expect(notesContainer.querySelectorAll("img")).toHaveLength(0);
    expect(notesContainer.querySelectorAll('a[href^="javascript:"]')).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: /立即更新/ }));
    await waitFor(() => expect(downloadAndInstall).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(backend.relaunchCount).toBe(1));
  });

  it("T1-CF04-02 & T2-CF04-04: shows up-to-date message on null update and web-mode notice when not Tauri", async () => {
    vi.resetModules();
    const { default: FreshApp } = await import("./App");

    const backend = setupBackend({ isTauri: true, nextUpdate: null });
    render(<FreshApp />);
    await waitForMainShellReady();

    await openAboutPanel();
    fireEvent.click(screen.getByRole("button", { name: /检查更新/ }));
    expect(await screen.findByText("当前已是最新版本")).toBeInTheDocument();
    expect(screen.queryByRole("dialog", { name: /发现新版本/ })).not.toBeInTheDocument();

    // T2-CF04-04: browser/non-Tauri mode
    const beforeCount = backend.updateCheckCount;
    backend.setIsTauri(false);
    fireEvent.click(screen.getByRole("button", { name: /检查更新/ }));
    expect(
      await screen.findByText("当前处于 Web 开发模式，更新功能仅在桌面客户端可用"),
    ).toBeInTheDocument();
    expect(backend.updateCheckCount).toBe(beforeCount);
  });

  it("T2-CF04-02: handles check() rejection via error toast and downloadAndInstall rejection via Alert", async () => {
    vi.resetModules();
    const { default: FreshApp } = await import("./App");

    const backend = setupBackend({ isTauri: true, nextUpdate: null });
    render(<FreshApp />);
    await waitForMainShellReady();

    await openAboutPanel();

    // check() rejects -> message.error toast cleanly without unhandled rejection
    backend.setNextUpdate(new Error("HTTP 404 / timeout"));
    fireEvent.click(screen.getByRole("button", { name: /检查更新/ }));
    expect(
      await screen.findByText("检查更新失败：HTTP 404 / timeout"),
    ).toBeInTheDocument();

    // downloadAndInstall rejects -> <Alert type="error"> inside AutoUpdaterModal
    backend.setNextUpdate({
      version: "0.3.1",
      body: "修复补丁",
      downloadAndInstall: vi.fn().mockRejectedValue(new Error("network drop")),
    });
    fireEvent.click(screen.getByRole("button", { name: /检查更新/ }));
    expect(await screen.findByRole("dialog", { name: "发现新版本 v0.3.1" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /立即更新/ }));
    expect(await screen.findByText("更新失败")).toBeInTheDocument();
    expect(screen.getByText("network drop")).toBeInTheDocument();
  });

  it("T2-CF04-05: disables Check Update button while checking so duplicate check() does not fire", async () => {
    vi.resetModules();
    const { default: FreshApp } = await import("./App");

    let resolveManualCheck!: (v: null) => void;
    const backend = setupBackend({ isTauri: true, nextUpdate: null });
    render(<FreshApp />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.updateCheckCount).toBe(1));

    await openAboutPanel();
    const countBeforeManual = backend.updateCheckCount;

    backend.setCheckHandler(
      () =>
        new Promise<null>((resolve) => {
          resolveManualCheck = resolve;
        }),
    );

    const checkBtn = screen.getByRole("button", { name: /检查更新/ });
    fireEvent.click(checkBtn);

    await waitFor(() => expect(checkBtn).toHaveClass("ant-btn-loading"));
    fireEvent.click(checkBtn);
    expect(backend.updateCheckCount).toBe(countBeforeManual + 1);

    await act(async () => {
      resolveManualCheck(null);
    });
    await waitFor(() => expect(checkBtn).not.toHaveClass("ant-btn-loading"));
  });
});

describe("CF-09: Manual Review Queue & Resolution", () => {
  it("T1-CF09-01, T1-CF09-02, T1-CF09-03 & T1-CF09-05: renders all reasons, opens conversation, resolves item, and clears queue", async () => {
    const reviews: ManualReviewRecord[] = [
      makeManualReview({
        id: "boss:conv-1",
        platform: "boss",
        conversation_id: "conv-1",
        job_id: "boss:99",
        job_name: "系统架构师",
        reason: "risk_keyword",
      }),
      makeManualReview({
        id: "boss:conv-2",
        platform: "boss",
        conversation_id: "conv-2",
        job_id: "boss:100",
        job_name: "全栈开发",
        reason: "vet_rejected",
      }),
      makeManualReview({
        id: "liepin:conv-3",
        platform: "liepin",
        conversation_id: "conv-3",
        job_id: "liepin:101",
        job_name: "Rust 研发",
        reason: "throttle_exhausted",
      }),
      makeManualReview({
        id: "51job:conv-4",
        platform: "51job",
        conversation_id: "conv-4",
        job_id: "51job:102",
        job_name: "平台后端",
        reason: "resume_delivery",
      }),
    ];

    const backend = setupBackend({
      jobs: [
        makeJob({ id: "boss:99", title: "系统架构师", company_name: "星河科技" }),
        makeJob({
          id: "51job:102",
          platform: "51job",
          title: "平台后端",
          company_name: "前程公司",
          resume_delivery_pending: true,
        }),
      ],
      manualReviews: reviews,
    });
    render(<App />);
    await waitForMainShellReady();

    fireEvent.click(getHeaderManualReviewButton());
    expect(await screen.findByText("涉及敏感话题")).toBeInTheDocument();
    expect(screen.getByText("回复未通过体检")).toBeInTheDocument();
    expect(screen.getByText("自动回复额度用尽")).toBeInTheDocument();
    expect(screen.getByText("简历投递需要确认")).toBeInTheDocument();

    // T1-CF09-02: 查看会话 opens JobDataPage + JobBrief on chat tab
    const viewButtons = screen.getAllByRole("button", { name: "查看会话" });
    fireEvent.click(viewButtons[0]);
    await waitFor(() =>
      expect(screen.getAllByText("星河科技").length).toBeGreaterThanOrEqual(1),
    );
    await waitFor(() =>
      expect(backend.commandCalls("chat_messages_by_job").some((c) => (c.args as { jobId: string }).jobId === "boss:99")).toBe(true),
    );

    // Reopen drawer -> T1-CF09-03: resolve conv-1
    fireEvent.click(getHeaderManualReviewButton());
    const resolveButtons = await screen.findAllByRole("button", { name: "已处理" });
    fireEvent.click(resolveButtons[0]);
    await waitFor(() => {
      const calls = backend.commandCalls("manual_review_resolve");
      expect(calls).toHaveLength(1);
      expect(calls[0].args).toEqual({ platform: "boss", conversationId: "conv-1" });
    });
    const drawerBody = document.querySelector(".ant-drawer-body") as HTMLElement;
    await waitFor(() => expect(within(drawerBody).queryByText("系统架构师")).not.toBeInTheDocument());

    // T1-CF09-05: clear remaining items via Modal.confirm
    fireEvent.click(screen.getByRole("button", { name: "清空" }));
    await waitFor(() =>
      expect(document.querySelector(".ant-modal-confirm")).toBeTruthy(),
    );
    const confirmModal = document.querySelector(".ant-modal-confirm") as HTMLElement;
    expect(within(confirmModal).getAllByText("清空待处理列表").length).toBeGreaterThanOrEqual(1);
    fireEvent.click(within(confirmModal).getByRole("button", { name: /清\s*空/ }));
    await waitFor(() => expect(backend.commandCalls("manual_review_clear")).toHaveLength(1));
    await waitFor(() => expect(within(drawerBody).queryByText("全栈开发")).not.toBeInTheDocument());
  });

  it("T2-CF09-03, T2-CF09-04 & T2-CF09-05: handles missing job_id on jump, empty drawer hides clear button, and resolve error keeps item", async () => {
    const backend = setupBackend({
      jobs: [],
      manualReviews: [
        makeManualReview({
          id: "boss:gone",
          conversation_id: "gone",
          job_id: "deleted:404",
          job_name: "已删除岗位",
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    fireEvent.click(getHeaderManualReviewButton());
    fireEvent.click(await screen.findByRole("button", { name: "查看会话" }));
    // Switches to job-data cleanly without crashing even though deleted:404 isn't in jobs[]
    const nav = screen.getByRole("navigation", { name: "主导航" });
    await waitFor(() =>
      expect(within(nav).getByRole("button", { name: /沟通与进度/ })).toHaveAttribute(
        "aria-current",
        "page",
      ),
    );

    // T2-CF09-05: resolve error keeps item in queue and displays error toast
    fireEvent.click(getHeaderManualReviewButton());
    backend.failNextCommand("manual_review_resolve", "db locked");
    fireEvent.click(await screen.findByRole("button", { name: "已处理" }));
    expect(await screen.findByText("db locked")).toBeInTheDocument();
    expect(screen.getByText("已删除岗位")).toBeInTheDocument();

    // T2-CF09-04: empty list hides 清空 button
    backend.state.manualReviews = [];
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    expect(await screen.findByText(/没有需要你接手的会话/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "清空" })).not.toBeInTheDocument();
  });
});

describe("CF-23: IPC Refresh Coordination & Adaptive Polling", () => {
  it("T1-CF23-01 & T1-CF23-04: emits single job_list_with_status on job-data-changed and reuses cache on tab switch", async () => {
    const backend = setupBackend({ jobs: [makeJob()] });
    render(<App />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.commandCalls("job_list_with_status")).toHaveLength(1));

    backend.clearCallLog();
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    await waitFor(() => expect(backend.commandCalls("job_list_with_status")).toHaveLength(1));

    // Switch to JobDataPage within TTL: 0 duplicate job_list_with_status calls
    backend.clearCallLog();
    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    expect(await screen.findByText("前端架构师")).toBeInTheDocument();
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(0);
  });

  it("T1-CF23-02, T1-CF23-03 & T2-CF23-05: avoids idle polling storm, polls actively when running, and backs off on completion", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const backend = setupBackend({ jobs: [makeJob()], tasks: [] });
    render(<App />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.commandCalls("job_list_with_status")).toHaveLength(1));

    // Idle 15s -> 0 job_list_with_status calls (idle interval is 20s)
    backend.clearCallLog();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15_000);
    });
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(0);

    // Transition to active running task
    backend.state.tasks = [
      {
        task_id: "run-1",
        platform: "boss",
        mode: "job_hunting",
        status: "running",
        created_at: "2026-12-02T08:00:00Z",
        started_at: "2026-12-02T08:00:01Z",
        finished_at: null,
        error: null,
      },
    ];
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4_000);
    });
    expect(await screen.findByText("运行中 1")).toBeInTheDocument();

    backend.clearCallLog();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(1);
    expect(backend.commandCalls("get_job_task_status").length).toBeGreaterThanOrEqual(1);

    // T2-CF23-05: task completes -> polling steps down to idle (20s)
    backend.state.tasks = [
      {
        ...backend.state.tasks[0],
        status: "succeeded",
        finished_at: "2026-12-02T08:05:00Z",
      },
    ];
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_500);
    });
    await waitFor(() => expect(screen.queryByText("运行中 1")).not.toBeInTheDocument());

    backend.clearCallLog();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15_000);
    });
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(0);
  });

  it("T2-CF23-01: coalesces 5 rapid job-data-changed events into <= 2 refreshes", async () => {
    const backend = setupBackend({ jobs: [makeJob()] });
    render(<App />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.commandCalls("job_list_with_status")).toHaveLength(1));

    backend.clearCallLog();
    await act(async () => {
      await Promise.all([
        backend.emit("job-data-changed", {}),
        backend.emit("job-data-changed", {}),
        backend.emit("job-data-changed", {}),
        backend.emit("job-data-changed", {}),
        backend.emit("job-data-changed", {}),
      ]);
    });
    expect(backend.commandCalls("job_list_with_status").length).toBeLessThanOrEqual(2);
  });

  it("T2-CF23-02, T2-CF23-03 & T2-CF23-04: skips polling while hidden, cleans listeners on unmount, and survives transient poll failure", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const backend = setupBackend({ jobs: [makeJob()] });
    const { unmount } = render(<App />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.commandCalls("job_list_with_status")).toHaveLength(1));

    // T2-CF23-02: document.hidden suppresses interval refreshes
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    try {
      backend.clearCallLog();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });
      expect(backend.commandCalls("job_list_with_status")).toHaveLength(0);
    } finally {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
    }

    // T2-CF23-04: transient failure preserves loaded jobs and recovers on next refresh
    backend.failNextCommand("job_list_with_status", "temporary error");
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    expect(await screen.findByText("前端架构师")).toBeInTheDocument();

    backend.state.jobs.push(makeJob({ id: "boss:2", title: "Rust 引擎专家" }));
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    expect(await screen.findByText("Rust 引擎专家")).toBeInTheDocument();

    // T2-CF23-03: unmount removes all listeners and stops IPC calls
    unmount();
    await waitFor(() => expect(backend.listenerCount("job-data-changed")).toBe(0));
    backend.clearCallLog();
    await act(async () => {
      await backend.emit("job-data-changed", {});
      window.dispatchEvent(new Event("focus"));
    });
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(0);
  });
});
