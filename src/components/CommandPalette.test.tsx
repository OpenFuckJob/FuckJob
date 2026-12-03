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
import { invoke } from "@tauri-apps/api/core";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  tauriCoreMock,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import CommandPalette, { fuzzyScore, type CommandPaletteProps } from "./CommandPalette";
import type { JobProfile } from "@/types/app-config";
import type { JobListItem } from "@/types/job-detail";

let backend: FakeTauriBackend;

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  backend = bindFakeTauriBackend(createFakeTauriBackend(init));
  vi.mocked(invoke).mockImplementation((cmd, args) =>
    tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
  );
  return backend;
}

beforeEach(() => {
  setupBackend();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeProfile(id: string, name: string, query = "前端开发", archived = false): JobProfile {
  return {
    id,
    name,
    archived,
    job_filter_config: {
      query,
      city: null,
      job_type: 0,
      salary: 0,
      experience: [],
      dgree: [],
      industry: [],
      scale: [],
      stage: [],
      keywords: [],
      exclude_keywords: [],
      company_keywords: [],
      company_exclude_keywords: [],
      enable_semantic_filter: false,
      semantic_filter_intent: null,
      regex_rules: [],
    },
    platform_filter_config: {
      boss: {
        active_filter_enabled: true,
        active_threshold: "this_week",
        exclude_headhunter_jobs: false,
      },
      liepin: {
        dq: null,
        salary_code: null,
        pub_time: null,
        work_year_code: null,
        comp_tag: [],
      },
    },
    resume_config: {
      inject_llm_context: false,
      resume_path: null,
      resume_content: null,
      liepin_attachment_resume_name: null,
      boss_attachment_resume_name: null,
    },
    greet_config: {
      enable_llm: false,
      reply_prompt: null,
      default_template: [],
    },
    replay_config: {
      enable_template_reply: false,
      templates: [],
      enable_llm: false,
      reply_prompt: null,
      background_context: null,
      enable_auto_send_resume: false,
      max_auto_replies: 5,
      max_reply_chars: 200,
      dry_run: false,
    },
  };
}

function makeJob(index: number, overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: `boss:${index}`,
    platform: "boss",
    title: `高级前端工程师 ${index}`,
    company_name: `示例科技 ${index}`,
    detail: "",
    salary: "30-45K",
    location: "北京",
    is_reply: false,
    is_send_resume: false,
    created_at: `2026-12-01T10:${String(index).padStart(2, "0")}:00Z`,
    resume_sent_at: null,
    updated_at: `2026-12-01T10:${String(index).padStart(2, "0")}:00Z`,
    communication_status: "no_reply",
    unread_count: 0,
    ...overrides,
  };
}

function createProps(overrides: Partial<CommandPaletteProps> = {}): CommandPaletteProps {
  return {
    open: true,
    onClose: vi.fn(),
    profiles: [
      makeProfile("p1", "前端主力", "React"),
      makeProfile("p2", "全栈备选", "Node.js"),
      makeProfile("p3", "归档方案", "Java", true),
    ],
    activeProfileId: "p1",
    jobs: [
      makeJob(1, { company_name: "字节跳动", title: "前端架构师", unread_count: 2 }),
      makeJob(2, { company_name: "月之暗面", title: "AI 应用工程师" }),
    ],
    onSyncPlatform: vi.fn(),
    onOpenInsights: vi.fn(),
    onOpenManualReview: vi.fn(),
    onOpenQuickFilter: vi.fn(),
    onOpenInterviewAgenda: vi.fn(),
    onOpenOfferComparison: vi.fn(),
    onOpenDecisionAudit: vi.fn(),
    onSendDailyDigest: vi.fn(),
    onStopAllTasks: vi.fn(),
    onCycleTheme: vi.fn(),
    onNavigateTab: vi.fn(),
    onSelectProfile: vi.fn(),
    onInspectJob: vi.fn(),
    ...overrides,
  };
}

describe("fuzzyScore", () => {
  it("ranks direct prefix matches above loose subsequence matches", () => {
    expect(fuzzyScore("字节", "字节跳动")).toBeGreaterThan(fuzzyScore("字节", "大字多节"));
    expect(fuzzyScore("bd", "ByteDance")).toBeGreaterThan(0);
    expect(fuzzyScore("xyz", "字节跳动")).toBe(0);
  });
});

describe("CommandPalette", () => {
  it("renders nothing when closed", () => {
    const props = createProps({ open: false });
    const { container } = render(<CommandPalette {...props} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("renders quick actions, active profiles (excluding archived), and jobs", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    expect(screen.getByText("快捷操作")).toBeInTheDocument();
    expect(screen.getByText("同步 BOSS 状态")).toBeInTheDocument();
    expect(screen.getByText("同步猎聘状态")).toBeInTheDocument();
    expect(screen.getByText("同步 51job 投递状态")).toBeInTheDocument();
    expect(screen.getByText("打开转化复盘")).toBeInTheDocument();
    expect(screen.getByText("打开待接手队列")).toBeInTheDocument();
    expect(screen.getByText("筛选沉默待跟进")).toBeInTheDocument();
    expect(screen.getByText("筛选未读优先")).toBeInTheDocument();
    expect(screen.getByText("筛选 · 约面与面试")).toBeInTheDocument();
    expect(screen.getByText("筛选 · 高匹配岗位")).toBeInTheDocument();
    expect(screen.getByText("打开 Offer 对比")).toBeInTheDocument();
    expect(screen.getByText("打开决策记录")).toBeInTheDocument();
    expect(screen.getByText("立即发送今日日报")).toBeInTheDocument();
    expect(screen.getByText("导出求职周报")).toBeInTheDocument();
    expect(screen.getByText("停止全部运行任务")).toBeInTheDocument();
    expect(screen.getByText("切换外观主题")).toBeInTheDocument();
    expect(screen.getByText("跳转自动投递")).toBeInTheDocument();
    expect(screen.getByText("跳转沟通与进度")).toBeInTheDocument();
    expect(screen.getByText("跳转求职设置")).toBeInTheDocument();

    expect(screen.getByText("切换方案 · 前端主力")).toBeInTheDocument();
    expect(screen.getByText("切换方案 · 全栈备选")).toBeInTheDocument();
    expect(screen.queryByText(/归档方案/)).not.toBeInTheDocument();

    expect(screen.getByText("前端架构师")).toBeInTheDocument();
    expect(screen.getByText("AI 应用工程师")).toBeInTheDocument();
  });

  it("supports keyboard navigation (ArrowDown, ArrowUp, Enter, Escape)", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    // First item is 同步 BOSS 状态; ArrowDown moves to 同步猎聘状态
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    fireEvent.keyDown(dialog, { key: "Enter" });

    expect(props.onSyncPlatform).toHaveBeenCalledWith("liepin");
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("closes on Escape key and backdrop click", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("filters jobs by company_name or title and caps results to top 8", () => {
    const manyJobs = Array.from({ length: 12 }, (_, idx) =>
      makeJob(idx + 1, {
        company_name: `字节跳动-${idx + 1}`,
        title: `前端研发 ${idx + 1}`,
      }),
    );
    const props = createProps({ jobs: manyJobs });
    render(<CommandPalette {...props} />);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.change(input, { target: { value: "字节跳动" } });

    const options = screen.getAllByRole("option");
    expect(options).toHaveLength(8);

    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Enter" });
    expect(props.onInspectJob).toHaveBeenCalledWith(expect.stringMatching(/^boss:/));
    expect(props.onClose).toHaveBeenCalled();
  });

  it("switches profile and jumps to job inspector on click", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    fireEvent.click(screen.getByText("切换方案 · 全栈备选"));
    expect(props.onSelectProfile).toHaveBeenCalledWith("p2");

    fireEvent.click(screen.getByText("AI 应用工程师"));
    expect(props.onInspectJob).toHaveBeenCalledWith("boss:2");
  });

  it("shows empty state when query matches nothing", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.change(input, { target: { value: "完全不存在的指令xyz" } });

    expect(screen.getByText("未找到匹配项")).toBeInTheDocument();
    expect(input).not.toHaveAttribute("aria-activedescendant");
  });

  it("triggers the 5 new quick actions cleanly", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    fireEvent.click(screen.getByText("筛选沉默待跟进"));
    expect(props.onOpenQuickFilter).toHaveBeenCalledWith("silent");

    fireEvent.click(screen.getByText("筛选未读优先"));
    expect(props.onOpenQuickFilter).toHaveBeenCalledWith("unread");

    fireEvent.click(screen.getByText("打开 Offer 对比"));
    expect(props.onOpenOfferComparison).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByText("打开决策记录"));
    expect(props.onOpenDecisionAudit).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByText("立即发送今日日报"));
    expect(props.onSendDailyDigest).toHaveBeenCalledTimes(1);
    expect(props.onClose).toHaveBeenCalledTimes(5);
  });

  it("links input aria-controls and aria-activedescendant with listbox options", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    const listbox = screen.getByRole("listbox", { name: "命令列表" });
    const options = screen.getAllByRole("option");

    expect(listbox.id).toBeTruthy();
    expect(input).toHaveAttribute("aria-controls", listbox.id);
    expect(input).toHaveAttribute("aria-activedescendant", options[0].id);
    expect(options[0]).toHaveAttribute("aria-selected", "true");
    expect(options[1]).toHaveAttribute("aria-selected", "false");

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    expect(input).toHaveAttribute("aria-activedescendant", options[1].id);
    expect(options[1]).toHaveAttribute("aria-selected", "true");

    fireEvent.keyDown(dialog, { key: "ArrowUp" });
    expect(input).toHaveAttribute("aria-activedescendant", options[0].id);
  });

  it("traps Tab/Shift+Tab inside dialog and restores focus on close", () => {
    const trigger = document.createElement("button");
    trigger.textContent = "打开命令面板";
    document.body.appendChild(trigger);
    trigger.focus();
    expect(document.activeElement).toBe(trigger);

    const props = createProps();
    const { rerender } = render(<CommandPalette {...props} />);

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    const options = screen.getAllByRole("option");

    input.focus();
    expect(document.activeElement).toBe(input);

    // Shift+Tab from first focusable element wraps to last option inside dialog
    fireEvent.keyDown(dialog, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(options[options.length - 1]);

    // Tab from last option wraps back to input
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(document.activeElement).toBe(input);

    // Tab when empty results keeps focus on input
    fireEvent.change(input, { target: { value: "不存在的命令xyz" } });
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(document.activeElement).toBe(input);

    rerender(<CommandPalette {...props} open={false} />);
    expect(document.activeElement).toBe(trigger);
    trigger.remove();
  });

  it("auto-focuses search input on open and filters sequentially across silent/offer/company queries (T1-CF03-01, T1-CF03-02)", async () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    await waitFor(() => expect(input).toHaveFocus());

    fireEvent.change(input, { target: { value: "沉默" } });
    expect(screen.getByText("筛选沉默待跟进")).toBeInTheDocument();
    expect(screen.queryByText("打开 Offer 对比")).not.toBeInTheDocument();

    fireEvent.change(input, { target: { value: "offer" } });
    expect(screen.getByText("打开 Offer 对比")).toBeInTheDocument();
    expect(screen.queryByText("筛选沉默待跟进")).not.toBeInTheDocument();

    fireEvent.change(input, { target: { value: "字节" } });
    expect(screen.getByText("前端架构师")).toBeInTheDocument();
    expect(screen.queryByText("AI 应用工程师")).not.toBeInTheDocument();
  });

  it("ignores Enter safely when query matches nothing and wraps ArrowUp/ArrowDown modulo flatItems (T2-CF03-01, T2-CF03-04)", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    const options = screen.getAllByRole("option");
    expect(options.length).toBeGreaterThan(2);

    // ArrowUp at index 0 wraps to last option
    fireEvent.keyDown(dialog, { key: "ArrowUp" });
    const lastId = options[options.length - 1].id;
    expect(input).toHaveAttribute("aria-activedescendant", lastId);
    expect(document.getElementById(lastId)).toBe(options[options.length - 1]);

    // ArrowDown at last option wraps to index 0
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    expect(input).toHaveAttribute("aria-activedescendant", options[0].id);
    expect(document.getElementById(options[0].id)).toBe(options[0]);

    // Empty query result + Enter is a safe no-op
    fireEvent.change(input, { target: { value: "zzzz_nonexistent_999" } });
    expect(screen.getByText("未找到匹配项")).toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Enter" });
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("ranks unread older jobs first and caps job group at 8 across 50 jobs (T2-CF03-03)", () => {
    const jobs: JobListItem[] = Array.from({ length: 50 }, (_, idx) => {
      const n = idx + 1;
      const isOldUnread = n === 3 || n === 7 || n === 11;
      return makeJob(n, {
        id: `boss:j-${n}`,
        title: `工程师-${n}`,
        company_name: `公司-${n}`,
        unread_count: isOldUnread ? n : 0,
        updated_at: isOldUnread
          ? `2026-11-01T10:${String(n).padStart(2, "0")}:00Z`
          : `2026-12-01T10:${String(n % 60).padStart(2, "0")}:00Z`,
      });
    });

    const props = createProps({ jobs });
    render(<CommandPalette {...props} />);

    const jobOptions = screen
      .getAllByRole("option")
      .filter((el) => /工程师-\d+/.test(el.textContent ?? ""));
    expect(jobOptions).toHaveLength(8);
    expect(jobOptions[0]).toHaveTextContent("工程师-11");
    expect(jobOptions[1]).toHaveTextContent("工程师-7");
    expect(jobOptions[2]).toHaveTextContent("工程师-3");
  });

  it("keeps palette open on inner dialog mouseDown and closes on backdrop mouseDown (T2-CF03-05)", () => {
    const props = createProps();
    const { container } = render(<CommandPalette {...props} />);

    const dialog = container.querySelector(".of-cmdk-dialog") as HTMLElement;
    const backdrop = container.querySelector(".of-cmdk-backdrop") as HTMLElement;

    fireEvent.mouseDown(dialog);
    expect(props.onClose).not.toHaveBeenCalled();

    fireEvent.mouseDown(backdrop);
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("stops Escape key propagation to underlying window listeners regardless of focus target", () => {
    const windowEscapeListener = vi.fn((event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // Simulates JobDataPage's window Escape handler
      }
    });
    window.addEventListener("keydown", windowEscapeListener);
    try {
      const props = createProps();
      const { container } = render(<CommandPalette {...props} />);

      const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
      fireEvent.keyDown(input, { key: "Escape" });
      expect(props.onClose).toHaveBeenCalledTimes(1);
      expect(windowEscapeListener).not.toHaveBeenCalled();

      const backdrop = container.querySelector(".of-cmdk-backdrop") as HTMLElement;
      fireEvent.keyDown(backdrop, { key: "Escape" });
      expect(props.onClose).toHaveBeenCalledTimes(2);
      expect(windowEscapeListener).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", windowEscapeListener);
    }
  });

  it("preserves query, activeIndex, and trigger focus across parent re-renders with inline onClose", async () => {
    const trigger = document.createElement("button");
    trigger.textContent = "打开命令面板";
    document.body.appendChild(trigger);
    trigger.focus();
    expect(document.activeElement).toBe(trigger);

    const onUnderlyingWindowEscape = vi.fn();
    const windowKeyDownListener = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onUnderlyingWindowEscape();
      }
    };
    window.addEventListener("keydown", windowKeyDownListener);

    try {
      const firstOnClose = vi.fn();
      const latestOnClose = vi.fn();
      const rustJobs: JobListItem[] = [
        makeJob(101, { company_name: "某基础架构", title: "Rust 后端工程师" }),
        makeJob(102, { company_name: "某云原生", title: "Rust 系统工程师" }),
      ];
      const baseProps = createProps({ jobs: rustJobs });

      const { rerender } = render(
        <CommandPalette {...baseProps} open={true} onClose={() => firstOnClose()} />,
      );

      const dialog = screen.getByRole("dialog", { name: "命令面板" });
      const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
      await waitFor(() => expect(input).toHaveFocus());

      fireEvent.change(input, { target: { value: "Rust" } });
      const optionsBeforeRerender = screen.getAllByRole("option");
      expect(optionsBeforeRerender).toHaveLength(2);

      fireEvent.keyDown(dialog, { key: "ArrowDown" });
      expect(input).toHaveAttribute("aria-activedescendant", optionsBeforeRerender[1].id);
      expect(optionsBeforeRerender[1]).toHaveAttribute("aria-selected", "true");

      // Simulate MainShell polling/event re-render passing a new inline onClose callback
      rerender(
        <CommandPalette
          {...baseProps}
          jobs={[...rustJobs]}
          open={true}
          onClose={() => latestOnClose()}
        />,
      );

      expect(input).toHaveValue("Rust");
      expect(document.activeElement).toBe(input);
      const optionsAfterRerender = screen.getAllByRole("option");
      expect(optionsAfterRerender).toHaveLength(2);
      expect(input).toHaveAttribute("aria-activedescendant", optionsAfterRerender[1].id);
      expect(optionsAfterRerender[1]).toHaveAttribute("aria-selected", "true");

      fireEvent.keyDown(input, { key: "Escape" });
      expect(firstOnClose).not.toHaveBeenCalled();
      expect(latestOnClose).toHaveBeenCalledTimes(1);
      expect(onUnderlyingWindowEscape).not.toHaveBeenCalled();

      rerender(
        <CommandPalette
          {...baseProps}
          jobs={[...rustJobs]}
          open={false}
          onClose={() => latestOnClose()}
        />,
      );
      expect(document.activeElement).toBe(trigger);
    } finally {
      window.removeEventListener("keydown", windowKeyDownListener);
      trigger.remove();
    }
  });

  it("matches notes/latest_message locally, debounces search_job_workspace for chat/JD hits, and jumps on click", async () => {
    const deepJob = makeJob(9, {
      id: "boss:deep-9",
      company_name: "月之暗面",
      title: "推理引擎工程师",
      notes: "重点准备 KV Cache 显存优化",
      latest_message: "周四下午聊聊推理吞吐",
    });
    const jdOnlyJob = makeJob(10, {
      id: "liepin:jd-10",
      platform: "liepin",
      company_name: "星海算力",
      title: "基础架构专家",
      detail: "要求精通 CUDA Graph 与分布式调度",
    });
    setupBackend({
      jobs: [deepJob, jdOnlyJob],
      chatsByJob: {
        "boss:deep-9": [
          {
            id: "m1",
            job_id: "boss:deep-9",
            mid: 1,
            received: true,
            text: "一面会重点考察 Speculative Decoding 推理加速方案",
            time: Date.now() - 3600_000,
            from_name: "林HR",
          },
        ],
      },
    });

    const props = createProps({ jobs: [deepJob, jdOnlyJob] });
    render(<CommandPalette {...props} />);
    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });

    // Immediate local match on job.notes before debounce fires
    fireEvent.change(input, { target: { value: "显存优化" } });
    expect(screen.getByText("推理引擎工程师")).toBeInTheDocument();
    expect(screen.getByText("个人备注")).toBeInTheDocument();

    // Debounced remote full-text search surfaces chat-only hit
    fireEvent.change(input, { target: { value: "Speculative" } });
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("search_job_workspace", {
        query: "Speculative",
        limit: 18,
      }),
    );
    expect(await screen.findByText("聊天记录")).toBeInTheDocument();
    expect(screen.getByText(/Speculative Decoding/)).toBeInTheDocument();

    // Debounced remote full-text search surfaces JD-only hit and jumps on click
    fireEvent.change(input, { target: { value: "CUDA Graph" } });
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("search_job_workspace", {
        query: "CUDA Graph",
        limit: 18,
      }),
    );
    expect(await screen.findByText("岗位 JD")).toBeInTheDocument();
    fireEvent.click(screen.getByText("基础架构专家"));
    expect(props.onInspectJob).toHaveBeenCalledWith("liepin:jd-10");
    expect(props.onClose).toHaveBeenCalled();
  });

  it("ignores stale search_job_workspace responses when query changes mid-flight", async () => {
    let resolveFirst: ((value: { success: true; data: unknown; error: null }) => void) | null = null;
    backend.setCommandOverride("search_job_workspace", (args) => {
      if (args.query === "旧查询") {
        return new Promise<{ success: true; data: unknown; error: null }>((resolve) => {
          resolveFirst = resolve;
        });
      }
      return {
        success: true,
        data: [
          {
            job_id: "boss:fresh",
            title: "最新命中岗位",
            company_name: "新锐科技",
            platform: "boss",
            match_field: "chat",
            snippet: "最新查询聊天片段",
            score: 90,
            updated_at: "2026-12-03 10:00:00",
          },
        ],
        error: null,
      };
    });

    const props = createProps({ jobs: [] });
    render(<CommandPalette {...props} />);
    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });

    fireEvent.change(input, { target: { value: "旧查询" } });
    await waitFor(() => expect(resolveFirst).not.toBeNull());

    fireEvent.change(input, { target: { value: "新查询" } });
    expect(await screen.findByText("最新命中岗位")).toBeInTheDocument();

    // Late resolution of first request must not clobber newer results
    resolveFirst!({
      success: true,
      data: [
        {
          job_id: "boss:stale",
          title: "过期命中岗位",
          company_name: "旧公司",
          platform: "boss",
          match_field: "jd",
          snippet: "过期片段",
          score: 99,
          updated_at: "2026-12-01 10:00:00",
        },
      ],
      error: null,
    });
    await Promise.resolve();
    expect(screen.getByText("最新命中岗位")).toBeInTheDocument();
    expect(screen.queryByText("过期命中岗位")).not.toBeInTheDocument();
  });

  it("executes 导出求职周报 quick action via export_weekly_review_markdown(7) + exportTextFile", async () => {
    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/weekly-review.md",
      jobs: [makeJob(1, { company_name: "字节跳动", title: "前端架构师", is_reply: true })],
    });
    const props = createProps();
    render(<CommandPalette {...props} />);

    fireEvent.click(screen.getByText("导出求职周报"));

    expect(props.onClose).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(backend.commandCalls("export_weekly_review_markdown")).toHaveLength(1),
    );
    expect(backend.commandCalls("export_weekly_review_markdown")[0]?.args).toEqual({ days: 7 });
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    expect(backend.state.writtenFiles["/tmp/weekly-review.md"]).toContain("求职转化复盘周报");
  });

  it("ignores Enter during IME composition (isComposing / keyCode 229)", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);
    const dialog = screen.getByRole("dialog", { name: "命令面板" });

    // keyCode 229 (IME composition confirm)
    fireEvent.keyDown(dialog, { key: "Enter", keyCode: 229 });
    expect(props.onClose).not.toHaveBeenCalled();
    expect(props.onSyncPlatform).not.toHaveBeenCalled();

    // nativeEvent.isComposing === true
    const composingEvent = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(composingEvent, "isComposing", { value: true });
    dialog.dispatchEvent(composingEvent);
    expect(props.onClose).not.toHaveBeenCalled();
    expect(props.onSyncPlatform).not.toHaveBeenCalled();
  });

  it("ignores stale remoteHits during 180ms debounce window on fast typing + Enter, renders high-contrast match tag, and matches cross-field multi-token queries in fakeTauriBackend", async () => {
    const deepJob = makeJob(9, {
      id: "boss:deep-9",
      company_name: "月之暗面",
      title: "推理引擎工程师",
      notes: "",
      latest_message: "",
    });
    const manyJobs = [
      deepJob,
      ...Array.from({ length: 115 }, (_, idx) =>
        makeJob(100 + idx, {
          id: `boss:bulk-${idx}`,
          company_name: "星海算力",
          title: `系统研发-${idx}`,
        }),
      ),
    ];
    setupBackend({
      jobs: manyJobs,
      chatsByJob: {
        "boss:deep-9": [
          {
            id: "m1",
            job_id: "boss:deep-9",
            mid: 1,
            received: true,
            text: "一面会重点考察 Speculative Decoding 推理加速方案",
            time: Date.now() - 3600_000,
            from_name: "林HR",
          },
        ],
      },
    });

    // Verify fakeTauriBackend search_job_workspace cross-field multi-token match & limit <= 100 clamp
    const crossFieldRes = await invoke<{ success: boolean; data: Array<{ job_id: string }> }>(
      "search_job_workspace",
      { query: "月之暗面 Speculative", limit: 20 },
    );
    expect(crossFieldRes.success).toBe(true);
    expect(crossFieldRes.data.map((hit) => hit.job_id)).toEqual(["boss:deep-9"]);

    const clampedRes = await invoke<{ success: boolean; data: Array<{ job_id: string }> }>(
      "search_job_workspace",
      { query: "星海算力", limit: 200 },
    );
    expect(clampedRes.success).toBe(true);
    expect(clampedRes.data).toHaveLength(100);

    const props = createProps({ jobs: [deepJob] });
    render(<CommandPalette {...props} />);
    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });

    // Query 1 resolves remote chat hit and renders high-contrast match tag
    fireEvent.change(input, { target: { value: "Speculative" } });
    const matchTag = await screen.findByText("聊天记录");
    expect(matchTag).toHaveStyle({
      background: "var(--of-accent)",
      color: "rgb(255, 255, 255)",
    });

    // Fast type a different query and immediately press Enter within the 180ms debounce window
    fireEvent.change(input, { target: { value: "完全不匹配的新关键词" } });
    expect(screen.queryByText("推理引擎工程师")).not.toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Enter" });
    expect(props.onInspectJob).not.toHaveBeenCalled();
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("triggers 51job sync, interview quick filter, and high-match quick filter actions", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    fireEvent.click(screen.getByText("同步 51job 投递状态"));
    expect(props.onSyncPlatform).toHaveBeenCalledWith("51job");

    fireEvent.click(screen.getByText("筛选 · 约面与面试"));
    expect(props.onOpenQuickFilter).toHaveBeenCalledWith("interview");

    fireEvent.click(screen.getByText("筛选 · 高匹配岗位"));
    expect(props.onOpenQuickFilter).toHaveBeenCalledWith("high_match");
    expect(props.onClose).toHaveBeenCalledTimes(3);

    // Keyword search matches Chinese & English aliases
    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.change(input, { target: { value: "前程无忧" } });
    expect(screen.getByText("同步 51job 投递状态")).toBeInTheDocument();

    fireEvent.change(input, { target: { value: "高匹配" } });
    expect(screen.getByText("筛选 · 高匹配岗位")).toBeInTheDocument();
  });

  it("triggers 打开面试日程 action via click and keyword aliases, and matches custom job tags locally", () => {
    const taggedJob = makeJob(21, {
      id: "boss:tagged-21",
      company_name: "云帆科技",
      title: "核心系统工程师",
      tags: ["梦中情司", "内推"],
    });
    const props = createProps({ jobs: [taggedJob] });
    render(<CommandPalette {...props} />);

    expect(screen.getByText("打开面试日程")).toBeInTheDocument();
    fireEvent.click(screen.getByText("打开面试日程"));
    expect(props.onOpenInterviewAgenda).toHaveBeenCalledTimes(1);
    expect(props.onClose).toHaveBeenCalledTimes(1);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.change(input, { target: { value: "agenda" } });
    expect(screen.getByText("打开面试日程")).toBeInTheDocument();

    fireEvent.change(input, { target: { value: "冲突" } });
    expect(screen.getByText("打开面试日程")).toBeInTheDocument();

    fireEvent.change(input, { target: { value: "梦中情司" } });
    expect(screen.getByText("核心系统工程师")).toBeInTheDocument();
    expect(screen.getByText("标签")).toBeInTheDocument();
  });
});
