import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);
vi.mock("@tauri-apps/api/app", async () => (await import("@/test/fakeTauriBackend")).tauriAppMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);
vi.mock("@tauri-apps/plugin-updater", async () => (await import("@/test/fakeTauriBackend")).tauriUpdaterMock);
vi.mock("@tauri-apps/plugin-process", async () => (await import("@/test/fakeTauriBackend")).tauriProcessMock);

import App from "./App";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
  type FakeUpdateDownloadEvent,
} from "@/test/fakeTauriBackend";
import type { DecisionAuditRecord } from "@/types/audit";
import type { JobListItem } from "@/types/job-detail";
import type { ManualReviewRecord } from "@/types/manual-review";
import type { JobTaskInfo } from "@/types/rpa";

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1",
    platform: "boss",
    title: "前端架构师",
    company_name: "极光科技",
    detail: "负责桌面端与 Web 前端核心架构。",
    salary: "35-50K",
    location: "北京",
    source_url: "https://www.zhipin.com/job_detail/1.html",
    is_reply: false,
    is_send_resume: true,
    created_at: "2026-12-01 10:00:00",
    resume_sent_at: "2026-12-01 10:05:00",
    updated_at: "2026-12-01 10:05:00",
    communication_status: "no_reply",
    effective_stage: "applied",
    unread_count: 0,
    latest_message_received: false,
    latest_message_at: Date.now() - 72 * 3_600_000,
    ...overrides,
  };
}

function makeManualReview(overrides: Partial<ManualReviewRecord> = {}): ManualReviewRecord {
  return {
    id: "boss:conv-1",
    platform: "boss",
    conversation_id: "conv-1",
    job_id: "boss:1",
    job_name: "前端架构师",
    company_name: "极光科技",
    reason: "risk_keyword",
    detail: "对方发送了微信号，建议人工确认",
    last_message: "加我微信详聊",
    created_at: Date.now() - 60_000,
    updated_at: Date.now() - 30_000,
    hit_count: 1,
    ...overrides,
  };
}

function makeAudit(overrides: Partial<DecisionAuditRecord> = {}): DecisionAuditRecord {
  return {
    id: "audit-1",
    job_id: "boss:skip-1",
    platform: "boss",
    title: "外包前端驻场",
    company_name: "外包科技",
    salary: "15-20K",
    outcome: "skipped",
    category: "keyword",
    reason: "命中排除关键词：外包",
    matched_rule: "外包",
    created_at: Date.now() - 120_000,
    ...overrides,
  };
}

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

async function waitForMainShellReady(): Promise<void> {
  await waitFor(() => {
    expect(screen.getByRole("navigation", { name: "主导航" })).toBeInTheDocument();
  });
}

function getHeaderManualReviewButton(): HTMLElement {
  const header = document.querySelector(".app-header") as HTMLElement | null;
  if (!header) {
    throw new Error("App header not found");
  }
  return within(header).getByRole("button", { name: /待接手/ });
}

async function openAboutPanel(): Promise<void> {
  const nav = screen.getByRole("navigation", { name: "主导航" });
  fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
  const advBtn = await screen.findByRole("button", { name: /进入高级设置/ });
  fireEvent.click(advBtn);
  const aboutMenuItem = await screen.findByText("软件与更新");
  fireEvent.click(aboutMenuItem);
  await screen.findByRole("button", { name: /检查更新/ });
}

beforeEach(() => {
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
});

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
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

describe("Tier 3: Cross-Feature Pairwise Workflows", () => {
  it("T3-01: applying ExtractedInterviewHint in JobBrief updates Workspace upcoming-interview KPI tile", async () => {
    const soon = new Date(Date.now() + 20 * 60_000);
    const pad = (n: number) => String(n).padStart(2, "0");
    const suggestedTime = `${soon.getFullYear()}-${pad(soon.getMonth() + 1)}-${pad(soon.getDate())} ${pad(soon.getHours())}:${pad(soon.getMinutes())}`;

    setupBackend({
      jobs: [
        makeJob({
          id: "boss:hint-1",
          company_name: "明月科技",
          title: "架构师",
          extracted_interview_hint: {
            suggested_time: suggestedTime,
            meeting_link: "https://meeting.tencent.com/j/123456",
            source_excerpt: "约您今天面试",
          },
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    fireEvent.click(await screen.findByText("架构师"));
    fireEvent.click(await screen.findByRole("button", { name: "填入面试时间" }));

    await waitFor(() => expect(screen.getByText(/已保存/)).toBeInTheDocument());

    fireEvent.click(within(nav).getByRole("button", { name: /自动投递/ }));
    expect(await screen.findByText(/下一场 · 今天/)).toBeInTheDocument();
  });

  it("T3-05: Cmd+K Offer 对比 -> inspect Offer B -> edit deadline syncs via job_update_crm", async () => {
    const backend = setupBackend({
      jobs: [
        makeJob({
          id: "boss:o1",
          company_name: "大厂A",
          title: "资深前端",
          pipeline_stage: "offer",
          effective_stage: "offer",
          offer_package: { base_monthly_k: 35, months: 16, deadline: "2026-12-15" },
        }),
        makeJob({
          id: "boss:o2",
          company_name: "创业B",
          title: "核心前端",
          pipeline_stage: "offer",
          effective_stage: "offer",
          offer_package: { base_monthly_k: 30, months: 15, deadline: "2026-12-20" },
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("打开 Offer 对比"));
    await waitFor(() =>
      expect(screen.getAllByText("56.0 万").length).toBeGreaterThanOrEqual(1),
    );
    expect(screen.getAllByText("45.0 万").length).toBeGreaterThanOrEqual(1);

    const inspectButtons = screen.getAllByRole("button", { name: "查看详情" });
    fireEvent.click(inspectButtons[1]);

    const deadlineInput = await screen.findByDisplayValue("2026-12-20");
    fireEvent.change(deadlineInput, { target: { value: "2026-12-25" } });
    await waitFor(
      () => expect(backend.commandCalls("job_update_crm").length).toBeGreaterThanOrEqual(1),
      { timeout: 2500 },
    );
  });

  it("T3-09: dry_run warning in BasicSettingsView reflects across WorkspacePage and clears on 1-click disable", async () => {
    const cfg = createDefaultAppConfig();
    cfg.replay_config.dry_run = true;
    cfg.job_profiles![0].replay_config.dry_run = true;

    const backend = setupBackend({ config: cfg });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    expect(await screen.findByText(/演练模式已开启/)).toBeInTheDocument();

    fireEvent.click(within(nav).getByRole("button", { name: /自动投递/ }));
    await waitForMainShellReady();

    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    fireEvent.click(await screen.findByRole("button", { name: "关闭演练模式" }));
    await waitFor(() =>
      expect(backend.state.config.job_profiles?.[0].replay_config.dry_run).toBe(false),
    );
  });

  it("T3-11: completes 3-step Onboarding with PDF, standard preset & DeepSeek key into ConfigCenter", async () => {
    const cfg = createDefaultAppConfig({ onboarding_completed: false });
    cfg.job_profiles![0].resume_config.resume_content = null;
    cfg.resume_config.resume_content = null;

    const backend = setupBackend({
      config: cfg,
      nextOpenPath: "/tmp/resume.pdf",
    });
    render(<App />);

    fireEvent.click(await screen.findByRole("button", { name: /上传 PDF 简历/ }));
    expect(await screen.findByText(/已解析/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    fireEvent.click(await screen.findByRole("button", { name: /检查 BOSS 登录/ }));
    expect(await screen.findByText(/登录与浏览器已就绪/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    fireEvent.click(await screen.findByText("AI 模型"));
    const presetSelect = await screen.findByRole("combobox", { name: "服务预设" });
    fireEvent.mouseDown(presetSelect);
    fireEvent.click(await screen.findByText("DeepSeek"));

    const modelInput = await screen.findByLabelText("primary 模型");
    fireEvent.change(modelInput, { target: { value: "deepseek-chat" } });
    const keyInput = await screen.findByLabelText("primary API Key");
    fireEvent.change(keyInput, { target: { value: "sk-onboarding-test" } });

    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));
    await waitForMainShellReady();
    expect(backend.state.credentials.primary.configured).toBe(true);

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    expect(await screen.findByText(/标准防封/)).toBeInTheDocument();
  });

  it("T3-14: resolving 51job delivery in JobBrief updates delivery flags and clears manual review badge", async () => {
    const backend = setupBackend({
      jobs: [
        makeJob({
          id: "51job:77",
          platform: "51job",
          title: "Java 专家",
          company_name: "智联测",
          is_send_resume: false,
          resume_delivery_pending: true,
        }),
      ],
      manualReviews: [
        makeManualReview({
          id: "51job:77",
          platform: "51job",
          conversation_id: "77",
          job_id: "51job:77",
          reason: "resume_delivery",
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    fireEvent.click(await screen.findByText("Java 专家"));
    fireEvent.click(await screen.findByRole("button", { name: "确认已投递" }));
    expect(await screen.findByText("已在51job核实投递成功？")).toBeInTheDocument();
    const popover = document.querySelector(".ant-popover") as HTMLElement;
    fireEvent.click(within(popover).getByRole("button", { name: /确\s*定|OK/ }));

    await waitFor(() =>
      expect(backend.commandCalls("job51_resolve_delivery")).toHaveLength(1),
    );
    expect(backend.state.jobs[0].is_send_resume).toBe(true);
    expect(backend.state.jobs[0].resume_delivery_pending).toBe(false);
    expect(backend.state.manualReviews).toHaveLength(0);
  });

  it("T3-17: runs job_analyze + job_generate_interview_prep and views LlmUsagePanel", async () => {
    const cfg = createDefaultAppConfig({
      llm_config: {
        provider: "openai",
        base_url: "https://api.openai.com/v1",
        model: "gpt-4o",
        insecure: false,
      },
      llm_fallbacks: [
        {
          id: "fb-1",
          label: "DeepSeek",
          provider: "deepseek",
          base_url: "https://api.deepseek.com",
          model: "deepseek-chat",
          insecure: false,
          enabled: true,
        },
      ],
    });
    setupBackend({
      config: cfg,
      jobs: [makeJob({ id: "boss:ai-1", title: "AI 工程师" })],
      llmUsage: {
        days: 7,
        total_calls: 2,
        total_prompt_tokens: 1200,
        total_completion_tokens: 800,
        total_tokens: 2000,
        total_cost_cny: 0.42,
        today_tokens: 2000,
        today_cost_cny: 0.42,
        daily_budget_cny: 5,
        budget_exceeded: false,
        daily: [],
        by_task: [
          {
            task_kind: "job_analysis",
            calls: 2,
            prompt_tokens: 1200,
            completion_tokens: 800,
            total_tokens: 2000,
            estimated_cost_cny: 0.42,
          },
        ],
        by_model: [
          {
            model: "deepseek-chat",
            calls: 2,
            prompt_tokens: 1200,
            completion_tokens: 800,
            total_tokens: 2000,
            estimated_cost_cny: 0.42,
          },
        ],
      },
    });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    fireEvent.click(await screen.findByText("AI 工程师"));
    fireEvent.click(await screen.findByRole("tab", { name: /面试分析/ }));
    fireEvent.click(await screen.findByRole("button", { name: /开始分析/ }));
    expect(await screen.findByText("88")).toBeInTheDocument();

    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    fireEvent.click(await screen.findByRole("button", { name: /进入高级设置/ }));
    fireEvent.click(await screen.findByText("AI 模型与重试"));
    fireEvent.click(await screen.findByText("用量与费用"));
    expect(await screen.findByText("¥0.42")).toBeInTheDocument();
  });

  it("T3-18: switching Workspace <-> JobData and emitting job-data-changed triggers 1 deduplicated refresh", async () => {
    const backend = setupBackend({ jobs: [makeJob()] });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    expect(await screen.findByText("前端架构师")).toBeInTheDocument();

    backend.clearCallLog();
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    await waitFor(() => expect(backend.commandCalls("job_list_with_status")).toHaveLength(1));
  });

  it("T3-19: Cmd+K opens DecisionAuditDrawer, sends Daily Digest, and filters silent jobs", async () => {
    const backend = setupBackend({
      jobs: [
        makeJob({ id: "boss:silent", title: "沉默岗位", latest_message_at: Date.now() - 80 * 3_600_000 }),
        makeJob({ id: "boss:replied", title: "已回岗位", is_reply: true, effective_stage: "replied" }),
      ],
      decisionAudits: [makeAudit()],
    });
    render(<App />);
    await waitForMainShellReady();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("打开决策记录"));
    expect(await screen.findByText("外包前端驻场")).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: "Escape" });

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("立即发送今日日报"));
    await waitFor(() => expect(backend.commandCalls("send_daily_digest_now")).toHaveLength(1));

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("筛选沉默待跟进"));
    expect(await screen.findByText("沉默岗位")).toBeInTheDocument();
    expect(screen.queryByText("已回岗位")).not.toBeInTheDocument();
  });

  it("T3-20: batch-blacklisting company X in JobDataPage surfaces it in ConfigCenter GlobalBlacklistSection", async () => {
    const backend = setupBackend({
      jobs: [makeJob({ id: "boss:bl-1", company_name: "黑名单测试有限公司", title: "测试岗" })],
    });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));

    fireEvent.click(await screen.findByRole("button", { name: /批量选择/ }));
    fireEvent.click(await screen.findByText("测试岗"));
    fireEvent.click(await screen.findByRole("button", { name: /批量拉黑公司/ }));
    fireEvent.click(await screen.findByRole("button", { name: "确认拉黑" }));

    await waitFor(() =>
      expect(backend.commandCalls("job_batch_blacklist_companies")).toHaveLength(1),
    );
    expect(backend.state.config.global_company_blacklist).toContain("黑名单测试");
  });

  it("T3-23: dark theme persists while AutoUpdaterModal escapes HTML release notes", async () => {
    vi.resetModules();
    const { default: FreshApp } = await import("./App");

    const backend = setupBackend({ isTauri: true, nextUpdate: null });
    render(<FreshApp />);
    await waitForMainShellReady();
    await waitFor(() => expect(backend.updateCheckCount).toBe(1));

    fireEvent.click(screen.getByRole("button", { name: /切换主题，当前为跟随系统/ }));
    fireEvent.click(screen.getByRole("button", { name: /切换主题，当前为浅色模式/ }));
    expect(document.documentElement.dataset.theme).toBe("dark");

    await openAboutPanel();
    backend.setNextUpdate({
      version: "0.3.2",
      body: '**Dark Mode** <script>bad()</script>',
      downloadAndInstall: vi.fn(),
    });
    fireEvent.click(screen.getByRole("button", { name: /检查更新/ }));
    await waitFor(() => expect(backend.updateCheckCount).toBe(2));
    expect(await screen.findByText(/当前版本将更新至/)).toBeInTheDocument();
    expect(screen.getAllByText("发现新版本 v0.3.2").length).toBeGreaterThanOrEqual(1);
    await waitFor(() =>
      expect(document.querySelector(".updater-release-notes")).toBeTruthy(),
    );
    expect(document.querySelector(".updater-release-notes strong")).toHaveTextContent("Dark Mode");
    expect(document.querySelectorAll(".updater-release-notes script")).toHaveLength(0);
    expect(await backend.getVersion()).toBe("0.2.1");
  });
});

describe("Tier 4: Real-World End-to-End Lifecycles", () => {
  it("T4-01: First-Time Candidate Setup -> Workspace green lamps -> start job_hunting -> BasicSettingsView", async () => {
    const cfg = createDefaultAppConfig({ onboarding_completed: false });
    cfg.job_profiles![0].resume_config.resume_content = null;
    cfg.resume_config.resume_content = null;

    const backend = setupBackend({
      config: cfg,
      nextOpenPath: "/tmp/candidate.pdf",
    });
    render(<App />);

    const queryInput = await screen.findByPlaceholderText(/例如：前端开发/);
    fireEvent.change(queryInput, { target: { value: "前端架构" } });
    fireEvent.click(screen.getByRole("button", { name: /上传 PDF 简历/ }));
    expect(await screen.findByText(/已解析/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    fireEvent.click(await screen.findByRole("button", { name: /检查 BOSS 登录/ }));
    expect(await screen.findByText(/登录与浏览器已就绪/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));
    await waitForMainShellReady();
    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report").length).toBeGreaterThanOrEqual(1),
    );

    const startBtn = await screen.findByRole("button", { name: /开始 BOSS · 单轮自动投递/ });
    fireEvent.click(startBtn);
    await waitFor(() => expect(backend.commandCalls("start_job_task")).toHaveLength(1));

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    expect(await screen.findByText(/标准防封/)).toBeInTheDocument();
  });

  it("T4-02: Multi-Platform Sync -> Apply ExtractedInterviewHint -> Multi-Round R2 aligns across views", async () => {
    const r2Time = new Date(Date.now() + 20 * 60_000);
    const pad = (n: number) => String(n).padStart(2, "0");
    const r2Str = `${r2Time.getFullYear()}-${pad(r2Time.getMonth() + 1)}-${pad(r2Time.getDate())} ${pad(r2Time.getHours())}:${pad(r2Time.getMinutes())}`;

    const backend = setupBackend({
      jobs: [
        makeJob({
          id: "boss:t4-02",
          company_name: "凌云科技",
          title: "架构师",
          extracted_interview_hint: {
            suggested_time: r2Str,
            meeting_link: "https://meeting.tencent.com/j/888",
            source_excerpt: "约二面",
          },
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    await act(async () => {
      await backend.emit("tray-action", "sync_boss");
    });
    await waitFor(() => expect(backend.commandCalls("sync_platform_status")).toHaveLength(1));

    fireEvent.click(await screen.findByText("架构师"));
    fireEvent.click(await screen.findByRole("button", { name: "填入面试时间" }));
    await waitFor(() => expect(screen.getByText(/已保存/)).toBeInTheDocument());

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /自动投递/ }));
    expect(await screen.findByText(/下一场 · 今天/)).toBeInTheDocument();
  });

  it("T4-04: Silent Follow-Up Radar triage -> draft_followup_result -> copy + open source + mark rejected (0 auto-send)", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText } });

    const backend = setupBackend({
      jobs: [
        makeJob({
          id: "liepin:s-1",
          platform: "liepin",
          company_name: "猎聘名企",
          title: "资深 Go 研发",
          source_url: "https://www.liepin.com/job/s1.shtml",
          latest_message_at: Date.now() - 80 * 3_600_000,
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("筛选沉默待跟进"));
    expect(await screen.findByText("资深 Go 研发")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /跟进/ }));
    fireEvent.click(await screen.findByRole("button", { name: "礼貌婉拒" }));
    await waitFor(() =>
      expect(backend.commandCalls("draft_followup_result")).toHaveLength(1),
    );

    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: /打开原平台回复/ }));
    await waitFor(() => expect(backend.commandCalls("job_open_source")).toHaveLength(1));
    expect(backend.state.openedExternalUrls).toContain("https://www.liepin.com/job/s1.shtml");

    fireEvent.click(await screen.findByRole("button", { name: /标记为已婉拒/ }));
    await waitFor(() => expect(backend.state.jobs[0].pipeline_stage).toBe("rejected"));
    expect(backend.commandCalls("start_job_task")).toHaveLength(0);
  });

  it("T4-06: Cross-Job Offer Comparison (partial null -> '-') + jump to JobBrief + CSV export", async () => {
    const backend = setupBackend({
      nextSavePath: "/tmp/offers.csv",
      jobs: [
        makeJob({
          id: "boss:o-a",
          company_name: "公司A",
          title: "首席架构",
          pipeline_stage: "offer",
          effective_stage: "offer",
          offer_package: { base_monthly_k: 38, months: 15 },
        }),
        makeJob({
          id: "boss:o-b",
          company_name: "公司B",
          title: "技术专家",
          pipeline_stage: "offer",
          effective_stage: "offer",
          offer_package: { base_monthly_k: 32, months: 14 },
        }),
        makeJob({
          id: "boss:o-c",
          company_name: "StartupC",
          title: "创始工程师",
          pipeline_stage: "offer",
          effective_stage: "offer",
          offer_package: { base_monthly_k: 30, months: null },
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("打开 Offer 对比"));
    await waitFor(() =>
      expect(screen.getAllByText("57.0 万").length).toBeGreaterThanOrEqual(1),
    );
    expect(screen.getAllByText("44.8 万").length).toBeGreaterThanOrEqual(1);
    expect(screen.queryByText(/NaN/)).not.toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.click(await screen.findByRole("button", { name: "更多操作" }));
    fireEvent.click(await screen.findByText("导出全部 CSV"));
    await waitFor(() => expect(backend.commandCalls("job_export")).toHaveLength(1));
    expect(backend.state.writtenFiles["/tmp/offers.csv"]).toContain("公司A");
  });

  it("T4-08: Daily Cap Guard banner + DecisionAuditDrawer unskip + clear_platform_guard_state", async () => {
    const today = new Date().toISOString().slice(0, 10);
    const cfg = createDefaultAppConfig();
    cfg.job_profiles = [
      cfg.job_profiles![0],
      { ...structuredClone(cfg.job_profiles![0]), id: "p2", name: "后端方案" },
    ];

    const backend = setupBackend({
      config: cfg,
      syncMeta: [
        {
          platform: "boss",
          watermark_ms: Date.now(),
          last_scanned: 40,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: today,
        },
      ],
      decisionAudits: [makeAudit({ id: "aud-1", job_id: "boss:skip-1" })],
      processedJobIds: ["boss:skip-1"],
    });
    render(<App />);
    await waitForMainShellReady();

    expect(await screen.findByRole("button", { name: /解除限制/ })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("打开决策记录"));
    fireEvent.click(await screen.findByRole("button", { name: /解除跳过/ }));
    await waitFor(() => expect(backend.commandCalls("unskip_processed_job")).toHaveLength(1));
    expect(backend.state.processedJobIds).toEqual([]);
    fireEvent.keyDown(document.body, { key: "Escape" });

    fireEvent.click(screen.getByRole("button", { name: /解除限制/ }));
    await waitFor(() =>
      expect(backend.commandCalls("clear_platform_guard_state")).toHaveLength(1),
    );
  });

  it("T4-09: Manual review + 51job pending delivery resolution drops badge to 0", async () => {
    const backend = setupBackend({
      jobs: [
        makeJob({ id: "boss:99", title: "前端专家", company_name: "星河" }),
        makeJob({
          id: "51job:88",
          platform: "51job",
          title: "全栈研发",
          company_name: "智联",
          is_send_resume: false,
          resume_delivery_pending: true,
        }),
      ],
      manualReviews: [
        makeManualReview({ id: "boss:c1", conversation_id: "c1", job_id: "boss:99" }),
        makeManualReview({
          id: "51job:88",
          platform: "51job",
          conversation_id: "88",
          job_id: "51job:88",
          reason: "resume_delivery",
        }),
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    await waitFor(() =>
      expect(
        getHeaderManualReviewButton().querySelector(".ant-badge-count")?.getAttribute("title"),
      ).toBe("2"),
    );

    fireEvent.click(getHeaderManualReviewButton());
    fireEvent.click(await screen.findByRole("button", { name: "已处理" }));
    await waitFor(() => expect(backend.state.manualReviews).toHaveLength(1));

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    fireEvent.click(await screen.findByText("全栈研发"));
    const inspectorDrawer = document.querySelector(".job-inspector-drawer") as HTMLElement;
    fireEvent.click(within(inspectorDrawer).getByRole("button", { name: "确认已投递" }));
    expect(await screen.findByText("已在51job核实投递成功？")).toBeInTheDocument();
    const popover = document.querySelector(".ant-popover") as HTMLElement;
    fireEvent.click(within(popover).getByRole("button", { name: /确\s*定|OK/ }));

    await waitFor(() => expect(backend.state.manualReviews).toHaveLength(0));
    expect(backend.state.jobs[1].is_send_resume).toBe(true);
    expect(backend.state.jobs[1].resume_delivery_pending).toBe(false);
  });

  it("T4-11: Dry-Run disable + reminder/digest toggles + webhook test + Cmd+K Daily Digest", async () => {
    const cfg = createDefaultAppConfig();
    cfg.replay_config.dry_run = true;
    cfg.job_profiles![0].replay_config.dry_run = true;
    cfg.notification_config = {
      ...cfg.notification_config!,
      enabled: true,
      provider: "feishu",
      webhook_url: "https://open.feishu.cn/open-apis/bot/v2/hook/test",
    };

    const backend = setupBackend({ config: cfg });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    fireEvent.click(await screen.findByRole("button", { name: "关闭演练模式" }));
    await waitFor(() =>
      expect(backend.state.config.job_profiles?.[0].replay_config.dry_run).toBe(false),
    );

    fireEvent.click(screen.getByRole("switch", { name: "每日求职日报" }));
    await waitFor(() =>
      expect(backend.state.config.notification_config?.enable_daily_digest).toBe(true),
    );

    fireEvent.click(screen.getByRole("button", { name: /进入高级设置/ }));
    fireEvent.click(await screen.findByText("运行、防封与通知"));
    fireEvent.click(await screen.findByRole("button", { name: /发送测试/ }));
    await waitFor(() =>
      expect(backend.commandCalls("test_notification_webhook")).toHaveLength(1),
    );

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("立即发送今日日报"));
    await waitFor(() =>
      expect(backend.commandCalls("send_daily_digest_now")).toHaveLength(1),
    );
  });

  it("T4-12: Budget exceeded alert in LlmUsagePanel + ConversionInsightsDrawer attribution", async () => {
    const cfg = createDefaultAppConfig({
      llm_config: {
        provider: "deepseek",
        base_url: "https://api.deepseek.com",
        model: "deepseek-chat",
        insecure: false,
        daily_budget_cny: 1.0,
      },
    });
    setupBackend({
      config: cfg,
      jobs: [
        makeJob({ id: "boss:1", is_reply: true, effective_stage: "replied" }),
        makeJob({ id: "liepin:2", platform: "liepin" }),
      ],
      llmUsage: {
        days: 7,
        total_calls: 10,
        total_prompt_tokens: 10_000,
        total_completion_tokens: 5_000,
        total_tokens: 15_000,
        total_cost_cny: 1.5,
        today_tokens: 15_000,
        today_cost_cny: 1.5,
        daily_budget_cny: 1.0,
        budget_exceeded: true,
        daily: [],
        by_task: [],
        by_model: [
          {
            model: "deepseek-chat",
            calls: 10,
            prompt_tokens: 10_000,
            completion_tokens: 5_000,
            total_tokens: 15_000,
            estimated_cost_cny: 1.5,
          },
        ],
      },
    });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    fireEvent.click(await screen.findByRole("button", { name: /进入高级设置/ }));
    fireEvent.click(await screen.findByText("AI 模型与重试"));
    fireEvent.click(await screen.findByText("用量与费用"));
    expect(await screen.findByText("¥1.50")).toBeInTheDocument();
    expect(screen.getByText("已超每日预算")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(await screen.findByText("打开转化复盘"));
    expect(await screen.findByText(/转化/)).toBeInTheDocument();
  });

  it("T4-13: Auth-paused recovery via '已扫码，继续运行' resumes active polling then backs off on completion", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const backend = setupBackend({
      jobs: [makeJob()],
      tasks: [
        {
          task_id: "auth-task-1",
          platform: "boss",
          mode: "polling_reply",
          status: "paused_for_auth",
          created_at: "2026-12-02T08:00:00Z",
          started_at: "2026-12-02T08:00:01Z",
          finished_at: null,
          error: null,
          auth_pause_reason: "登录态失效",
        },
      ],
    });
    render(<App />);
    await waitForMainShellReady();

    const resumeButtons = await screen.findAllByRole("button", { name: "已扫码，继续运行" });
    fireEvent.click(resumeButtons[0]);
    await waitFor(() =>
      expect(backend.commandCalls("resume_auth_paused_task")).toHaveLength(1),
    );
    expect(backend.state.tasks[0].status).toBe("running");

    // Active polling triggers at 3s
    backend.clearCallLog();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_500);
    });
    expect(backend.commandCalls("job_list_with_status").length).toBeGreaterThanOrEqual(1);

    // Complete task -> backoff to idle (no storm in 15s)
    backend.state.tasks[0].status = "succeeded";
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_500);
    });
    backend.clearCallLog();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15_000);
    });
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(0);

    // Single job-data-changed emits exactly 1 refresh
    await act(async () => {
      await backend.emit("job-data-changed", {});
    });
    expect(backend.commandCalls("job_list_with_status")).toHaveLength(1);
  });

  it("GAP-03: pressing Escape while CommandPalette is open over JobDataPage inspector closes palette only", async () => {
    setupBackend({
      jobs: [makeJob({ id: "boss:esc-1", title: "Rust 引擎架构师", company_name: "星澜科技" })],
    });
    render(<App />);
    await waitForMainShellReady();

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /沟通与进度/ }));
    fireEvent.click(await screen.findByText("Rust 引擎架构师"));

    const inspector = await waitFor(() => {
      const el = document.querySelector(".job-inspector-drawer") as HTMLElement | null;
      expect(el).toBeTruthy();
      return el!;
    });
    expect(within(inspector).getByText("星澜科技")).toBeInTheDocument();

    // Open CommandPalette and press Escape inside the dialog input
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    const paletteDialog = await screen.findByRole("dialog", { name: "命令面板" });
    const paletteInput = within(paletteDialog).getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.keyDown(paletteInput, { key: "Escape" });

    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "命令面板" })).not.toBeInTheDocument(),
    );
    expect(document.querySelector(".job-inspector-drawer")).toBeTruthy();

    // Reopen CommandPalette and press Escape on document.body (e.g., backdrop focus)
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    await screen.findByRole("dialog", { name: "命令面板" });
    fireEvent.keyDown(document.body, { key: "Escape" });

    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "命令面板" })).not.toBeInTheDocument(),
    );
    expect(document.querySelector(".job-inspector-drawer")).toBeTruthy();
  });
});
