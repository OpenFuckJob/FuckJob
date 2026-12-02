import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: () => false,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-process", () => ({
  relaunch: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-updater", () => ({
  check: vi.fn(),
}));

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import App from "./App";
import { DEFAULT_NOTIFICATION_CONFIG, type AppRuntimeConfig } from "@/types/app-config";
import type { JobListItem } from "@/types/job-detail";
import type { JobTaskInfo } from "@/types/rpa";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function createAppConfig(): AppRuntimeConfig {
  return {
    schema_version: 2,
    onboarding_completed: true,
    job_filter_config: {
      query: "前端开发",
      city: 101010100,
      cities: [101010100],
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
    llm_config: null,
    llm_fallbacks: [],
    llm_retry_config: {
      network_retry_attempts: 2,
      retry_base_delay_ms: 500,
      request_timeout_seconds: 120,
    },
    greet_config: {
      enable_llm: false,
      reply_prompt: null,
      default_template: [{ resource_type: "Text", content: "您好，期待沟通", enabled: true }],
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
    browser_config: { user_data_dir: "profile", chrome_exe_path: null, max_parallel_tasks: 3 },
    resume_config: {
      inject_llm_context: false,
      resume_path: null,
      resume_content: "5年 React 前端开发经验",
      liepin_attachment_resume_name: null,
      boss_attachment_resume_name: null,
    },
    notification_config: { ...DEFAULT_NOTIFICATION_CONFIG },
  };
}

const sampleJobs: JobListItem[] = [
  {
    id: "boss:1",
    platform: "boss",
    title: "前端架构师",
    company_name: "极光科技",
    detail: "负责前端基础设施",
    salary: "40-60K",
    location: "北京",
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
  },
  {
    id: "boss:offer-1",
    platform: "boss",
    title: "平台工程师",
    company_name: "云图科技",
    detail: "Offer 阶段",
    salary: "50-60K",
    location: "上海",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 09:00:00",
    resume_sent_at: "2026-12-01 09:05:00",
    updated_at: "2026-12-01 09:10:00",
    communication_status: "replied",
    pipeline_stage: "offer",
    effective_stage: "offer",
    unread_count: 1,
    offer_package: { base_monthly_k: 50, months: 14 },
  },
];

describe("App refresh deduplication, adaptive polling & CommandPalette wiring", () => {
  let eventHandlers: Record<string, Array<(event: unknown) => void>>;
  let currentTasks: JobTaskInfo[];
  let commandCounts: Record<string, number>;

  beforeEach(() => {
    eventHandlers = {};
    currentTasks = [];
    commandCounts = {};

    vi.mocked(listen).mockImplementation(async (eventName, cb) => {
      const key = String(eventName);
      eventHandlers[key] ??= [];
      eventHandlers[key].push(cb as (event: unknown) => void);
      return () => {
        eventHandlers[key] = (eventHandlers[key] ?? []).filter((fn) => fn !== cb);
      };
    });

    vi.mocked(invoke).mockImplementation(async (command) => {
      commandCounts[command] = (commandCounts[command] ?? 0) + 1;
      switch (command) {
        case "load_app_config":
          return { success: true, data: createAppConfig(), error: null };
        case "job_list_with_status":
          return { success: true, data: sampleJobs, error: null };
        case "job_sync_status":
          return { success: true, data: [], error: null };
        case "get_job_task_status":
          return {
            success: true,
            data: { tasks: currentTasks, running_count: 0, queued_count: 0, max_parallel_tasks: 3 },
            error: null,
          };
        case "manual_review_list":
          return { success: true, data: [], error: null };
        case "job_today_greet_counts":
          return { success: true, data: { boss: 3, liepin: 0, job51: 0 }, error: null };
        case "get_llm_usage_summary":
          return { success: true, data: null, error: null };
        case "get_readiness_report":
          return {
            success: true,
            data: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
            error: null,
          };
        case "analysis_list":
          return { success: true, data: [], error: null };
        case "list_decision_audit":
          return { success: true, data: [], error: null };
        case "send_daily_digest_now":
          return { success: true, data: "今日新增投递 3 个", error: null };
        default:
          return { success: true, data: null, error: null };
      }
    });
  });

  const emitEvent = async (name: string) => {
    for (const cb of eventHandlers[name] ?? []) {
      await act(async () => {
        cb({});
      });
    }
  };

  it("invokes job_list_with_status only once per job-data-changed event across App, WorkspacePage, and JobDataPage", async () => {
    render(<App />);

    await waitFor(() => expect(screen.getByText("目标岗位：前端开发")).toBeInTheDocument());
    await waitFor(() => expect(commandCounts.job_list_with_status).toBe(1));
    expect(commandCounts.job_sync_status).toBe(1);

    // Emit single job-data-changed while WorkspacePage is mounted
    commandCounts.job_list_with_status = 0;
    commandCounts.job_sync_status = 0;
    await emitEvent("job-data-changed");

    await waitFor(() => expect(commandCounts.job_list_with_status).toBe(1));
    expect(commandCounts.job_sync_status).toBe(1);

    // Switch to 沟通与进度 (JobDataPage) — should NOT trigger duplicate job_list_with_status on mount
    commandCounts.job_list_with_status = 0;
    commandCounts.job_sync_status = 0;
    fireEvent.click(screen.getByRole("button", { name: /沟通与进度/ }));
    await waitFor(() => expect(screen.getByText("前端架构师")).toBeInTheDocument());
    expect(commandCounts.job_list_with_status ?? 0).toBe(0);
    expect(commandCounts.job_sync_status ?? 0).toBe(0);

    // Emit single job-data-changed while JobDataPage is mounted
    await emitEvent("job-data-changed");
    await waitFor(() => expect(commandCounts.job_list_with_status).toBe(1));
    expect(commandCounts.job_sync_status).toBe(1);
  });

  it("uses 20000ms idle polling interval and switches to 3000ms when a task is running", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    render(<App />);

    await waitFor(() => expect(screen.getByText("目标岗位：前端开发")).toBeInTheDocument());
    await waitFor(() => expect(commandCounts.job_list_with_status).toBe(1));

    // Idle: advancing 5000ms should NOT fire an extra job_list_with_status
    commandCounts.job_list_with_status = 0;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5000);
    });
    expect(commandCounts.job_list_with_status ?? 0).toBe(0);

    // Idle: advancing remaining 15000ms (total 20000ms) fires once
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15000);
    });
    expect(commandCounts.job_list_with_status).toBe(1);

    // Transition to active running task
    currentTasks = [
      {
        task_id: "boss-run-1",
        platform: "boss",
        mode: "job_hunting",
        status: "running",
        created_at: "2026-12-02T08:00:00Z",
        started_at: "2026-12-02T08:00:01Z",
        finished_at: null,
        error: null,
      },
    ];

    // Next task poll picks up the running task
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4000);
    });
    await waitFor(() => expect(screen.getByText("运行中 1")).toBeInTheDocument());

    // Now active polling at 3000ms triggers job_list_with_status
    commandCounts.job_list_with_status = 0;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(commandCounts.job_list_with_status).toBe(1);
  });

  it("wires new CommandPalette actions to Daily Digest, DecisionAuditDrawer, OfferComparisonDrawer, and silent filter", async () => {
    render(<App />);

    await waitFor(() => expect(screen.getByText("目标岗位：前端开发")).toBeInTheDocument());

    // 1. 立即发送今日日报
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    fireEvent.click(await screen.findByText("立即发送今日日报"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("send_daily_digest_now"));

    // 2. 打开决策记录
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    fireEvent.click(await screen.findByText("打开决策记录"));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("list_decision_audit", {
        platform: null,
        category: null,
        limit: 200,
      }),
    );
    fireEvent.keyDown(document.body, { key: "Escape" });

    // 3. 打开 Offer 对比
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    fireEvent.click(await screen.findByText("打开 Offer 对比"));
    await waitFor(() =>
      expect(screen.getAllByText("70.0 万").length).toBeGreaterThanOrEqual(2),
    );
    fireEvent.keyDown(window, { key: "Escape" });

    // 4. 筛选沉默待跟进
    fireEvent.click(screen.getByRole("button", { name: "打开命令面板" }));
    fireEvent.click(await screen.findByText("筛选沉默待跟进"));
    await waitFor(() => expect(screen.getByText("前端架构师")).toBeInTheDocument());
    expect(screen.queryByText("平台工程师")).not.toBeInTheDocument();
  });
});
