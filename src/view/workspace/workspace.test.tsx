import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import * as safetyPresets from "../../lib/safety-presets";
import { detectJobRiskSignals } from "../../lib/blacklist-presets";
import WorkspacePage, {
  buildProgressSkipChips,
  describePendingReview,
  describePlatformTabStatus,
  describeReplyActiveHours,
  filterLogLines,
  filterTaskLogContent,
  filterTasksByPlatform,
  findPlatformSyncMeta,
  formatLocalDateYmd,
  formatNextInterviewHint,
  getRememberedModeKey,
  getTaskProfileLabel,
  isGreetConfigReady,
  loadRememberedMode,
  parseLogLineLevel,
  requestResumeAuthPausedTask,
  requestStopJobTask,
  resolvePlatformQuotaStatus,
  resolveSkipChipTarget,
  resolveStepStatus,
  resolveWorkspaceEffectiveStage,
  saveRememberedMode,
  sortTasksForQueue,
  sortTasksNewestFirst,
} from ".";
import { DEFAULT_PERIODIC_DELIVERY_CONFIG, type AppRuntimeConfig } from "../../types/app-config";
import type { JobListItem } from "../../types/job-detail";
import type { JobTaskInfo, JobTaskState, PlatformKind } from "../../types/rpa";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

afterEach(() => {
  vi.useRealTimers();
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

function task(
  taskId: string,
  platform: PlatformKind,
  status: JobTaskState,
  createdAt: string,
): JobTaskInfo {
  return {
    task_id: taskId,
    platform,
    mode: "job_hunting",
    status,
    created_at: createdAt,
    started_at: null,
    finished_at: null,
    error: null,
  };
}

describe("workspace task API", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("passes the selected task id when stopping a task", async () => {
    const backend = setupBackend({
      tasks: [task("liepin-task-42", "liepin", "running", "2026-08-13T12:00:00Z")],
    });

    await requestStopJobTask("liepin-task-42");

    expect(backend.commandCalls("stop_job_task")).toHaveLength(1);
    expect(backend.commandCalls("stop_job_task")[0].args).toEqual({
      taskId: "liepin-task-42",
    });
  });

  it("filters logs by the exact selected task id", () => {
    const content = [
      "[INFO] [task=boss-1] [BOSS] first",
      "[INFO] [task=liepin-2] [猎聘] second",
      "[INFO] legacy line",
    ].join("\n");

    expect(filterTaskLogContent(content, "liepin-2")).toBe(
      "[INFO] [task=liepin-2] [猎聘] second",
    );
    expect(filterTaskLogContent(content, null)).toBe(content);
  });

  it("orders running tasks first, queued tasks FIFO, then recent history", () => {
    const tasks = [
      task("old-finished", "boss", "succeeded", "2026-08-13T08:00:00Z"),
      task("queue-two", "boss", "queued", "2026-08-13T10:00:00Z"),
      task("running", "liepin", "running", "2026-08-13T11:00:00Z"),
      task("queue-one", "boss", "queued", "2026-08-13T09:00:00Z"),
      task("new-failed", "liepin", "failed", "2026-08-13T12:00:00Z"),
    ];

    expect(sortTasksForQueue(tasks).map((item) => item.task_id)).toEqual([
      "running",
      "queue-one",
      "queue-two",
      "new-failed",
      "old-finished",
    ]);
  });

  it("orders the visible queue newest first", () => {
    const tasks = [
      task("old", "boss", "queued", "2026-08-13T08:00:00Z"),
      task("new", "liepin", "running", "2026-08-13T12:00:00Z"),
      task("middle", "boss", "failed", "2026-08-13T10:00:00Z"),
    ];

    expect(sortTasksNewestFirst(tasks).map((item) => item.task_id)).toEqual([
      "new",
      "middle",
      "old",
    ]);
  });

  it("filters the queue by platform without changing task order", () => {
    const tasks = [
      task("liepin-new", "liepin", "running", "2026-08-13T12:00:00Z"),
      task("boss-middle", "boss", "queued", "2026-08-13T10:00:00Z"),
      task("liepin-old", "liepin", "failed", "2026-08-13T08:00:00Z"),
    ];

    expect(filterTasksByPlatform(tasks, "liepin").map((item) => item.task_id)).toEqual([
      "liepin-new",
      "liepin-old",
    ]);
    expect(filterTasksByPlatform(tasks, "all")).toBe(tasks);
  });

  it("shows conversation routing for reply tasks without a fixed profile", () => {
    const replyTask = { ...task("reply", "boss", "queued", "2026-08-13T12:00:00Z"), mode: "reply_unread" as const };
    expect(getTaskProfileLabel(replyTask)).toBe("按会话方案自动路由");
    expect(getTaskProfileLabel({ ...replyTask, profile_name: "按会话自动选择" })).toBe("按会话方案自动路由");
    expect(getTaskProfileLabel({ ...replyTask, profile_id: "ai", profile_name: "AI 工程师" })).toBe("AI 工程师");
  });
});

describe("pending review tile", () => {
  // 磁贴能待在统计区的前提就是这条：没事时安静，有事时抢眼。
  // 两种状态用同一套配色的话，用户根本不会注意到有会话在等他
  it("stays muted at zero and turns alarming once anything is waiting", () => {
    const idle = describePendingReview(0);
    const waiting = describePendingReview(3);

    expect(idle.value).toBe("0");
    expect(waiting.value).toBe("3");
    expect(idle.color).not.toBe(waiting.color);
    expect(idle.bg).not.toBe(waiting.bg);
  });

  // 副标题要告诉用户接下来干什么，不能两种状态说同一句话
  it("tells the user what to do next in each state", () => {
    expect(describePendingReview(0).subtitle).not.toBe(describePendingReview(1).subtitle);
    expect(describePendingReview(1).subtitle).toContain("点击");
  });
});

describe("reply active hours copy", () => {
  it("renders 全天回复 when disabled or when start equals end (0:00 - 0:00)", () => {
    expect(
      describeReplyActiveHours({ active_hours_enabled: false, active_start_hour: 9, active_end_hour: 22 }),
    ).toBe("全天回复");
    expect(
      describeReplyActiveHours({ active_hours_enabled: true, active_start_hour: 0, active_end_hour: 0 }),
    ).toBe("全天回复");
    expect(
      describeReplyActiveHours({ active_hours_enabled: true, active_start_hour: 9, active_end_hour: 22 }),
    ).toBe("只在 9:00 - 22:00 之间回复");
  });
});

describe("log line classification and filtering", () => {
  it("classifies error, warning, success, and info lines", () => {
    expect(parseLogLineLevel("[ERROR] 检测到 BOSS 风控熔断")).toBe("error");
    expect(parseLogLineLevel("[WARN] 跳过不匹配岗位")).toBe("warn");
    expect(parseLogLineLevel("[INFO] 后端工程师 初次沟通成功")).toBe("success");
    expect(parseLogLineLevel("[INFO] 正在加载页面")).toBe("info");
  });

  it("filters log lines by task id, severity, and keyword", () => {
    const sample = [
      "[INFO] [task=t1] 页面加载到 30 条",
      "[WARN] [task=t1] 列表前置过滤跳过：外包岗位",
      "[ERROR] [task=t1] 检测到 BOSS 风控熔断",
      "[ERROR] [task=t2] 其他任务错误",
    ].join("\n");

    expect(filterLogLines(sample, "t1", "warn_error", "")).toHaveLength(2);
    expect(filterLogLines(sample, "t1", "warn_error", "风控")).toEqual([
      "[ERROR] [task=t1] 检测到 BOSS 风控熔断",
    ]);
  });
});

describe("workspace readiness and env step status", () => {
  const activeLlm = {
    llm_config: {
      provider: "openai" as const,
      base_url: "https://api.openai.com/v1",
      model: "gpt-4o",
      insecure: false,
    },
    llm_enabled: true,
  };
  const noLlm = { llm_config: null, llm_enabled: true };

  it("mirrors Rust GreetConfig::has_sendable_resource for LLM and static greetings", () => {
    expect(
      isGreetConfigReady(activeLlm, {
        enable_llm: true,
        reply_prompt: "写一句打招呼",
        default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      }),
    ).toBe(true);

    expect(
      isGreetConfigReady(activeLlm, {
        enable_llm: true,
        reply_prompt: "   ",
        default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      }),
    ).toBe(false);

    expect(
      isGreetConfigReady(activeLlm, {
        enable_llm: true,
        reply_prompt: "写一句打招呼",
        default_template: [],
      }),
    ).toBe(false);

    expect(
      isGreetConfigReady(noLlm, {
        enable_llm: false,
        reply_prompt: null,
        default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      }),
    ).toBe(false);

    expect(
      isGreetConfigReady(noLlm, {
        enable_llm: false,
        reply_prompt: null,
        default_template: [{ resource_type: "Text", content: "您好，期待沟通", enabled: true }],
      }),
    ).toBe(true);
  });

  it("marks step 0 as error when check_env fails without result", () => {
    expect(resolveStepStatus("done", null, 0, 0, true)).toBe("error");
    expect(resolveStepStatus("done", "completed", 2, 2, false)).toBe("finish");
    expect(resolveStepStatus("done", "login_required", 1, 1, false)).toBe("error");
  });

  it("derives effective stage from synced communication signals", () => {
    expect(
      resolveWorkspaceEffectiveStage({
        id: "boss:1",
        title: "Frontend",
        company_name: "Acme",
        detail: "",
        salary: "30K",
        location: null,
        is_reply: false,
        is_send_resume: false,
        created_at: "2026-11-28T00:00:00Z",
        resume_sent_at: null,
        updated_at: "2026-11-28T00:00:00Z",
        communication_status: "interview_invited",
      }),
    ).toBe("interview_scheduled");
  });
});

function createWorkspaceConfig(multiProfile = false): AppRuntimeConfig {
  const baseFilter = {
    query: "前端开发",
    city: 101010100,
    cities: [101010100, 101020100],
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
  };
  const basePlatform = {
    boss: {
      active_filter_enabled: true,
      active_threshold: "this_week" as const,
      exclude_headhunter_jobs: false,
    },
    liepin: {
      dq: null,
      salary_code: null,
      pub_time: null,
      work_year_code: null,
      comp_tag: [],
    },
  };
  const baseResume = {
    inject_llm_context: false,
    resume_path: null,
    resume_content: "5年 React 前端开发经验",
    liepin_attachment_resume_name: null,
    boss_attachment_resume_name: null,
  };
  const baseGreet = {
    enable_llm: false,
    reply_prompt: null,
    default_template: [{ resource_type: "Text" as const, content: "您好，期待沟通", enabled: true }],
  };
  const baseReplay = {
    enable_template_reply: false,
    templates: [],
    enable_llm: false,
    reply_prompt: null,
    background_context: null,
    enable_auto_send_resume: false,
    max_auto_replies: 5,
    max_reply_chars: 200,
    dry_run: false,
  };

  return {
    schema_version: 2,
    onboarding_completed: true,
    job_filter_config: baseFilter,
    platform_filter_config: basePlatform,
    llm_config: null,
    llm_fallbacks: [],
    llm_retry_config: {
      network_retry_attempts: 2,
      retry_base_delay_ms: 500,
      request_timeout_seconds: 120,
    },
    greet_config: baseGreet,
    replay_config: baseReplay,
    browser_config: { user_data_dir: "profile", chrome_exe_path: null, max_parallel_tasks: 3 },
    resume_config: baseResume,
    default_job_profile_id: "p1",
    job_profiles: multiProfile
      ? [
          {
            id: "p1",
            name: "前端主力",
            archived: false,
            job_filter_config: baseFilter,
            platform_filter_config: basePlatform,
            resume_config: baseResume,
            greet_config: baseGreet,
            replay_config: baseReplay,
          },
          {
            id: "p2",
            name: "全栈备选",
            archived: false,
            job_filter_config: { ...baseFilter, query: "全栈工程师" },
            platform_filter_config: basePlatform,
            resume_config: baseResume,
            greet_config: baseGreet,
            replay_config: baseReplay,
          },
        ]
      : undefined,
  };
}

describe("paused_for_auth, quota status, and periodic profile rotation", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("invokes resume_auth_paused_task with taskId", async () => {
    const backend = setupBackend({
      tasks: [task("boss-paused-1", "boss", "paused_for_auth", "2026-08-13T12:00:00Z")],
    });

    await requestResumeAuthPausedTask("boss-paused-1");

    expect(backend.commandCalls("resume_auth_paused_task")).toHaveLength(1);
    expect(backend.commandCalls("resume_auth_paused_task")[0].args).toEqual({
      taskId: "boss-paused-1",
    });
  });

  it("resolves daily cap and active cooldown status pills accurately", () => {
    const now = new Date(2026, 11, 2, 14, 15, 0);
    const today = formatLocalDateYmd(now);

    expect(
      resolvePlatformQuotaStatus(
        {
          platform: "boss",
          watermark_ms: 0,
          last_scanned: 0,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: today,
          cooldown_until_ms: null,
        },
        now,
      ),
    ).toEqual({ kind: "daily_cap", label: "已达平台今日上限" });

    const futureCooldown = new Date(2026, 11, 2, 15, 30, 0).getTime();
    expect(
      resolvePlatformQuotaStatus(
        {
          platform: "boss",
          watermark_ms: 0,
          last_scanned: 0,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: "2026-12-01",
          cooldown_until_ms: futureCooldown,
        },
        now,
      ),
    ).toEqual({ kind: "cooldown", label: "风控冷却至 15:30" });

    expect(
      resolvePlatformQuotaStatus(
        {
          platform: "boss",
          watermark_ms: 0,
          last_scanned: 0,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: "2026-12-01",
          cooldown_until_ms: now.getTime() - 1000,
        },
        now,
      ),
    ).toBeNull();

    expect(
      findPlatformSyncMeta(
        [
          {
            platform: "job51",
            watermark_ms: 0,
            last_scanned: 0,
            last_updated: 0,
            last_unread_total: 0,
          },
        ],
        "51job",
      )?.platform,
    ).toBe("job51");
  });

  it("renders paused_for_auth actions, daily-cap quota pill, and periodic rotation profile_ids", async () => {
    const today = formatLocalDateYmd(new Date());
    const pausedTask: JobTaskInfo = {
      task_id: "boss-auth-1",
      platform: "boss",
      mode: "periodic_job_hunting",
      status: "paused_for_auth",
      created_at: "2026-12-02T03:00:00Z",
      started_at: "2026-12-02T03:00:01Z",
      finished_at: null,
      error: null,
      auth_pause_reason: "Cookie 已过期，请重新扫码",
      profile_id: "p1",
      profile_name: "前端主力",
    };

    const backend = setupBackend({
      todayGreetCounts: { boss: 50, liepin: 0, job51: 0 },
      syncMeta: [
        {
          platform: "boss",
          watermark_ms: 0,
          last_scanned: 0,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: today,
          cooldown_until_ms: null,
        },
      ],
      tasks: [pausedTask],
      envCheckByPlatform: {
        boss: {
          platform: "boss",
          current_step: "platform_login",
          status: "login_required",
          qr_code_base64: null,
          message: "请扫码登录",
        },
      },
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "periodic_job_hunting", items: [], summary: [] },
      },
    });

    render(<WorkspacePage config={createWorkspaceConfig(true)} pendingReviewCount={0} />);

    // Daily-cap inline status pill, guard reset action & multi-city summary rendered
    await waitFor(() => expect(screen.getByText("已达平台今日上限")).toBeInTheDocument());
    expect(screen.getByText("BOSS 已达平台今日上限")).toBeInTheDocument();
    expect(screen.getByText("北京 · 上海")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "解除限制" }));
    await waitFor(() =>
      expect(backend.commandCalls("clear_platform_guard_state")[0]?.args).toEqual({
        platform: "boss",
      }),
    );

    // PausedForAuth turns Hero CTA directly into 「已扫码，继续运行」 alongside the task card action
    expect(screen.getAllByText("登录已失效").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("Cookie 已过期，请重新扫码")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /开始 BOSS/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "重新扫码" }));
    await waitFor(() =>
      expect(backend.commandCalls("check_env")[0]?.args).toEqual({ platform: "boss" }),
    );

    const resumeButtons = screen.getAllByRole("button", { name: "已扫码，继续运行" });
    expect(resumeButtons.length).toBeGreaterThanOrEqual(2);
    fireEvent.click(resumeButtons[0]);
    await waitFor(() =>
      expect(backend.commandCalls("resume_auth_paused_task")[0]?.args).toEqual({
        taskId: "boss-auth-1",
      }),
    );

    // Open periodic modal and verify multi-profile rotation selector submits profile_ids
    fireEvent.click(screen.getByRole("button", { name: /周期挂机/ }));
    await waitFor(() => expect(screen.getByText("轮转求职方案")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));
    await waitFor(() =>
      expect(backend.commandCalls("start_job_task")[0]?.args).toEqual(
        expect.objectContaining({
          platform: "boss",
          mode: "periodic_job_hunting",
          profileId: "p1",
          plan: expect.objectContaining({
            profile_ids: ["p1"],
          }),
        }),
      ),
    );
  });
});

function sampleJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1",
    platform: "boss",
    title: "前端工程师",
    company_name: "星河科技",
    detail: "",
    salary: "30-45K",
    location: "北京",
    is_reply: false,
    is_send_resume: false,
    created_at: "2026-12-01T10:00:00Z",
    resume_sent_at: null,
    updated_at: "2026-12-01T10:00:00Z",
    communication_status: "no_reply",
    unread_count: 0,
    ...overrides,
  };
}

describe("workspace ergonomics, telemetry, and 1-click launch", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
  });

  it("describes glanceable multi-platform tab micro-statuses", () => {
    const runningBoss: JobTaskInfo = {
      ...task("boss-run", "boss", "running", "2026-12-02T03:00:00Z"),
      progress: {
        phase: "正在筛选岗位",
        scanned: 45,
        greeted: 18,
        round_budget: 40,
        skip_salary: 0,
        skip_keyword: 0,
        skip_company: 0,
        skip_inactive: 0,
        skip_headhunter: 0,
        skip_ai: 0,
        skip_existing: 0,
      },
    };
    const pausedLiepin: JobTaskInfo = task("lp-auth", "liepin", "paused_for_auth", "2026-12-02T03:00:00Z");
    const counts = { boss: 18, liepin: 5, job51: 0 };
    const jobs = [
      sampleJob({ id: "liepin:1", platform: "liepin", unread_count: 2 }),
      sampleJob({ id: "boss:2", platform: "boss", unread_count: 3 }),
    ];

    expect(describePlatformTabStatus("boss", [runningBoss], counts, 40, jobs)).toEqual({
      tone: "running",
      label: "运行中 · 18/40",
    });
    expect(describePlatformTabStatus("liepin", [pausedLiepin], counts, 40, jobs)).toEqual({
      tone: "warn",
      label: "登录已失效",
    });
    expect(describePlatformTabStatus("liepin", [], counts, 40, jobs)).toEqual({
      tone: "unread",
      label: "今日 5/40 · 2 未读",
    });
    expect(describePlatformTabStatus("51job", [], counts, 40, jobs)).toEqual({
      tone: "idle",
      label: "今日 0/40",
    });

    // SyncMetaList surfaces daily cap, cooldown, and sync errors on inactive tabs immediately
    const now = new Date(2026, 11, 2, 14, 0, 0);
    const today = formatLocalDateYmd(now);
    const syncMetas = [
      {
        platform: "boss",
        watermark_ms: 0,
        last_scanned: 0,
        last_updated: 0,
        last_unread_total: 0,
        daily_cap_hit_date: today,
        cooldown_until_ms: null,
      },
      {
        platform: "liepin",
        watermark_ms: 0,
        last_scanned: 0,
        last_updated: 0,
        last_unread_total: 0,
        daily_cap_hit_date: null,
        cooldown_until_ms: now.getTime() + 600_000,
      },
      {
        platform: "job51",
        watermark_ms: 0,
        last_scanned: 0,
        last_updated: 0,
        last_unread_total: 0,
        last_error: "network timeout",
      },
    ];
    expect(describePlatformTabStatus("boss", [], counts, 40, jobs, syncMetas, now)).toEqual({
      tone: "warn",
      label: "今日达上限",
    });
    expect(describePlatformTabStatus("liepin", [], counts, 40, jobs, syncMetas, now)).toEqual({
      tone: "warn",
      label: "冷却中",
    });
    expect(describePlatformTabStatus("51job", [], counts, 40, jobs, syncMetas, now)).toEqual({
      tone: "warn",
      label: "同步异常",
    });
  });

  it("builds non-zero skip breakdown chips with actionable markers and accurate targets", () => {
    const chips = buildProgressSkipChips({
      phase: "投递中",
      scanned: 60,
      greeted: 12,
      round_budget: 30,
      skip_salary: 14,
      skip_keyword: 8,
      skip_company: 3,
      skip_inactive: 11,
      skip_headhunter: 2,
      skip_ai: 4,
      skip_existing: 5,
    });

    expect(chips).toEqual([
      { key: "salary", label: "薪资", count: 14, actionable: true },
      { key: "keyword", label: "排除词", count: 8, actionable: true },
      { key: "company", label: "公司限制", count: 3, actionable: true },
      { key: "inactive", label: "不活跃", count: 11, actionable: true },
      { key: "headhunter", label: "猎头", count: 2, actionable: true },
      { key: "ai", label: "AI", count: 4, actionable: true },
      { key: "existing", label: "已沟通", count: 5, actionable: false },
    ]);

    expect(resolveSkipChipTarget("salary")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "guard",
    });
    expect(resolveSkipChipTarget("company")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "guard",
    });
    expect(resolveSkipChipTarget("keyword")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "basic",
    });
    expect(resolveSkipChipTarget("inactive")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "platform",
    });
    expect(resolveSkipChipTarget("headhunter")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "platform",
    });
    expect(resolveSkipChipTarget("ai")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "platform",
    });
    expect(resolveSkipChipTarget("existing")).toBeNull();
  });

  it("formats nearest upcoming interview hint using canonical parser (relative Chinese dates, notes, year rollover)", () => {
    const now = new Date(2026, 11, 2, 10, 0, 0);
    expect(
      formatNextInterviewHint(
        [
          sampleJob({ id: "boss:past", interview_at: "2026-12-02 09:00" }),
          sampleJob({ id: "boss:rejected", interview_at: "2026-12-02 15:00", pipeline_stage: "rejected" }),
          sampleJob({ id: "boss:later", interview_at: "2026-12-04 10:00", pipeline_stage: "interview_scheduled" }),
          sampleJob({ id: "boss:tomorrow", interview_at: "明天 14:30 线上二面", pipeline_stage: "interview_scheduled" }),
        ],
        now,
      ),
    ).toBe("下一场 · 明天 14:30");

    expect(
      formatNextInterviewHint(
        [sampleJob({ id: "boss:today", interview_at: "一面 今天 16:00 腾讯会议" })],
        now,
      ),
    ).toBe("下一场 · 今天 16:00");

    expect(
      formatNextInterviewHint(
        [sampleJob({ id: "boss:next-year", interview_at: "1月4日 10:00 终面" })],
        now,
      ),
    ).toBe("下一场 · 01-04 10:00");
  });

  it("aligns next interview KPI hint with multi-round interview_rounds[] and skips inactive rounds", () => {
    const now = new Date(2026, 11, 2, 10, 0, 0);
    expect(
      formatNextInterviewHint(
        [
          sampleJob({
            id: "boss:multi-round",
            pipeline_stage: "interviewing",
            interview_at: "2026-12-03 10:00",
            interview_rounds: [
              {
                id: "r1",
                round_name: "一面",
                scheduled_at: "2026-12-03 10:00",
                outcome: "passed",
              },
              {
                id: "r2",
                round_name: "二面",
                scheduled_at: "2026-12-04 15:30",
                outcome: "scheduled",
              },
            ],
          }),
          sampleJob({
            id: "boss:rejected-with-round",
            pipeline_stage: "rejected",
            interview_rounds: [
              {
                id: "r-rej",
                round_name: "一面",
                scheduled_at: "2026-12-02 18:00",
                outcome: "scheduled",
              },
            ],
          }),
        ],
        now,
      ),
    ).toBe("下一场 · 后天 15:30 · 二面");
  });

  it("persists remembered launch mode per platform", () => {
    expect(loadRememberedMode("boss")).toBe("job_hunting");
    saveRememberedMode("boss", "periodic_job_hunting");
    expect(window.localStorage.getItem(getRememberedModeKey("boss"))).toBe("periodic_job_hunting");
    expect(loadRememberedMode("boss")).toBe("periodic_job_hunting");
    // 51job rejects unsupported chat modes
    window.localStorage.setItem(getRememberedModeKey("51job"), "reply_unread");
    expect(loadRememberedMode("51job")).toBe("job_hunting");
  });

  it("renders telemetry chips, supports 1-click launch when ready, and jumps to insights/config", async () => {
    const onOpenConfig = vi.fn();
    const onOpenInsights = vi.fn();
    const onSelectProfile = vi.fn();
    const tomorrow = new Date(Date.now() + 86_400_000);
    const tomorrowStr = `${tomorrow.getFullYear()}-${String(tomorrow.getMonth() + 1).padStart(2, "0")}-${String(tomorrow.getDate()).padStart(2, "0")} 14:30`;

    const runningTask: JobTaskInfo = {
      ...task("boss-live-1", "boss", "running", "2026-12-02T03:00:00Z"),
      profile_id: "p2",
      profile_name: "全栈备选",
      progress: {
        phase: "正在投递第 2 页",
        scanned: 64,
        greeted: 18,
        round_budget: 40,
        skip_salary: 14,
        skip_keyword: 8,
        skip_company: 3,
        skip_inactive: 11,
        skip_headhunter: 2,
        skip_ai: 4,
        skip_existing: 0,
      },
    };

    const backend = setupBackend({
      jobs: [
        sampleJob({
          id: "boss:iv",
          platform: "boss",
          is_reply: true,
          communication_status: "interview_invited",
          interview_at: tomorrowStr,
        }),
      ],
      todayGreetCounts: { boss: 18, liepin: 0, job51: 0 },
      tasks: [runningTask],
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
      },
      decisionAudits: [
        {
          id: "audit-salary-1",
          job_id: "boss:skip-1",
          platform: "boss",
          title: "初级前端开发",
          company_name: "低薪示例",
          salary: "8-12K",
          outcome: "skipped",
          category: "salary",
          reason: "薪资低于设定下限",
          matched_rule: "min_salary_k:20",
          created_at: Date.now() - 60_000,
        },
      ],
      llmUsage: {
        days: 7,
        total_calls: 12,
        total_prompt_tokens: 20_000,
        total_completion_tokens: 5_000,
        total_tokens: 25_000,
        total_cost_cny: 1.8,
        today_tokens: 15_000,
        today_cost_cny: 1.25,
        daily_budget_cny: 1.0,
        budget_exceeded: true,
        daily: [],
        by_task: [],
        by_model: [],
      },
    });

    render(
      <WorkspacePage
        config={createWorkspaceConfig(true)}
        activeProfileId="p1"
        onSelectProfile={onSelectProfile}
        pendingReviewCount={0}
        onOpenConfig={onOpenConfig}
        onOpenInsights={onOpenInsights}
      />,
    );

    // Glanceable tab status + telemetry + upcoming interview hint + LLM cost pill
    await waitFor(() => expect(screen.getByText("运行中 · 18/40")).toBeInTheDocument());
    expect(screen.getByText("正在投递第 2 页")).toBeInTheDocument();
    expect(screen.getByText("已投 18 / 40 · 扫描 64")).toBeInTheDocument();
    expect(screen.getByText("下一场 · 明天 14:30")).toBeInTheDocument();

    const costPill = await screen.findByRole("button", { name: /AI 今日 ¥1\.25/ });
    expect(costPill).toHaveTextContent("超预算");
    fireEvent.click(costPill);
    expect(onOpenConfig).toHaveBeenCalledWith("llm", "advanced");

    // Clicking a telemetry skip chip opens DecisionAuditDrawer pre-filtered to (task.platform, chip.key)
    fireEvent.click(screen.getByRole("button", { name: "薪资 14" }));
    await waitFor(() =>
      expect(
        backend.commandCalls("list_decision_audit").some((c) => {
          const a = c.args as Record<string, unknown>;
          return a.platform === "boss" && a.category === "salary" && a.limit === 200;
        }),
      ).toBe(true),
    );
    expect(await screen.findByText("初级前端开发")).toBeInTheDocument();

    // Clicking 「调整筛选规则」 inside the drawer syncs task.profile_id and routes to the matching config tab
    fireEvent.click(screen.getByRole("button", { name: /调整筛选规则/ }));
    expect(onSelectProfile).toHaveBeenCalledWith("p2");
    expect(onOpenConfig).toHaveBeenCalledWith("job", "advanced", { jobFilterTab: "guard" });

    // Secondary action bar 「决策记录」 opens the audit drawer anytime
    fireEvent.click(screen.getByRole("button", { name: /决策记录/ }));
    await waitFor(() =>
      expect(
        backend.commandCalls("list_decision_audit").some((c) => {
          const a = c.args as Record<string, unknown>;
          return a.platform === "boss" && a.category === null && a.limit === 200;
        }),
      ).toBe(true),
    );

    // Clicking reply-rate tile triggers onOpenInsights
    fireEvent.click(screen.getByTitle("查看转化复盘"));
    expect(onOpenInsights).toHaveBeenCalledTimes(1);

    // 1-Click primary launch fires start_job_task directly when readiness is ready
    await waitFor(() =>
      expect(
        backend.commandCalls("get_readiness_report").some((c) => {
          const a = c.args as Record<string, unknown>;
          return a.platform === "boss" && a.mode === "job_hunting";
        }),
      ).toBe(true),
    );
    fireEvent.click(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ }));
    await waitFor(() =>
      expect(
        backend.commandCalls("start_job_task").some((c) => {
          const a = c.args as Record<string, unknown>;
          return a.platform === "boss" && a.mode === "job_hunting";
        }),
      ).toBe(true),
    );
  });

  it("opens readiness blocker modal when not ready and honors lifted controlled props", async () => {
    const onPlatformChange = vi.fn();
    const onSelectProfile = vi.fn();

    const backend = setupBackend({
      readinessByPlatform: {
        liepin: {
          ready: false,
          platform: "liepin",
          mode: "job_hunting",
          items: [
            {
              key: "greet",
              label: "打招呼话术",
              level: "blocked",
              message: "请先配置打招呼话术",
              config_group: "greet",
            },
          ],
          summary: ["请先配置打招呼话术"],
        },
      },
    });

    render(
      <WorkspacePage
        config={createWorkspaceConfig(true)}
        platform="liepin"
        onPlatformChange={onPlatformChange}
        activeProfileId="p2"
        onSelectProfile={onSelectProfile}
        environmentStates={{
          boss: { phase: "idle", result: null, message: "" },
          liepin: {
            phase: "done",
            result: {
              platform: "liepin",
              current_step: "completed",
              status: "completed",
              qr_code_base64: null,
              message: "已登录",
            },
            message: "",
          },
          "51job": { phase: "idle", result: null, message: "" },
        }}
        pendingReviewCount={0}
      />,
    );

    // Lifted environmentState keeps login green lamp & lifted activeProfileId shows p2 query
    expect(screen.getByText("已登录，可直接开跑")).toBeInTheDocument();
    expect(screen.getByText("目标岗位：全栈工程师")).toBeInTheDocument();

    // Switching platform tab emits lifted callback
    fireEvent.click(screen.getByRole("tab", { name: /BOSS 直聘/ }));
    expect(onPlatformChange).toHaveBeenCalledWith("boss");

    // Clicking primary launch when not ready opens modal instead of calling start_job_task
    await waitFor(() =>
      expect(
        backend.commandCalls("get_readiness_report").some((c) => {
          const a = c.args as Record<string, unknown>;
          return a.platform === "liepin" && a.mode === "job_hunting" && a.profileId === "p2";
        }),
      ).toBe(true),
    );
    fireEvent.click(screen.getByRole("button", { name: /开始 猎聘 · 单轮自动投递/ }));
    await waitFor(() => expect(screen.getByText("启动 猎聘 任务")).toBeInTheDocument());
    expect(backend.commandCalls("start_job_task")).toHaveLength(0);
  });

  it("refreshes job_sync_status even when externalTasks is provided", async () => {
    const onRefreshExternalTasks = vi.fn().mockResolvedValue(undefined);
    const backend = setupBackend({
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
      },
    });

    render(
      <WorkspacePage
        config={createWorkspaceConfig(false)}
        externalTasks={[]}
        onRefreshExternalTasks={onRefreshExternalTasks}
        pendingReviewCount={0}
      />,
    );

    await waitFor(() => expect(backend.commandCalls("job_sync_status")).toHaveLength(1));
    await waitFor(() =>
      expect(
        backend.commandCalls("get_readiness_report").some((c) => {
          const a = c.args as Record<string, unknown>;
          return a.platform === "boss" && a.mode === "job_hunting";
        }),
      ).toBe(true),
    );

    fireEvent.click(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ }));

    await waitFor(() => expect(onRefreshExternalTasks).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(backend.commandCalls("job_sync_status").length).toBeGreaterThanOrEqual(2),
    );
  });
});

describe("Layer B: Workspace readiness, modes, controls & log panel", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("T1-CF06-01 & T1-CF06-02: switches platform tabs updating today KPIs and renders 3 green readiness lamps when ready", async () => {
    const cfg = createWorkspaceConfig(false);
    cfg.periodic_delivery_config = {
      ...DEFAULT_PERIODIC_DELIVERY_CONFIG,
      max_greets_per_day: 40,
    };
    setupBackend({
      todayGreetCounts: { boss: 18, liepin: 5, job51: 0 },
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
        liepin: { ready: true, platform: "liepin", mode: "job_hunting", items: [], summary: [] },
      },
    });

    const { container } = render(
      <WorkspacePage
        config={cfg}
        environmentStates={{
          boss: {
            phase: "done",
            result: {
              platform: "boss",
              current_step: "completed",
              status: "completed",
              qr_code_base64: null,
              message: "已登录",
            },
            message: "",
          },
          liepin: { phase: "idle", result: null, message: "" },
          "51job": { phase: "idle", result: null, message: "" },
        }}
        pendingReviewCount={0}
      />,
    );

    await waitFor(() => expect(screen.getByText("18 / 40")).toBeInTheDocument());
    expect(container.querySelectorAll(".ws-lamp.is-ready")).toHaveLength(3);
    expect(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ })).not.toBeDisabled();

    fireEvent.click(screen.getByRole("tab", { name: /猎聘/ }));
    await waitFor(() => expect(screen.getByText("5 / 40")).toBeInTheDocument());
  });

  it("T1-CF06-03 & T2-CF06-01: surfaces scheduled multi-round interview hint even when interview_at is null and hides past/terminated rounds", async () => {
    const future = new Date(Date.now() + 2 * 3_600_000);
    const futureStr = `${formatLocalDateYmd(future)} ${String(future.getHours()).padStart(2, "0")}:${String(future.getMinutes()).padStart(2, "0")}`;

    setupBackend({
      jobs: [
        sampleJob({
          id: "boss:round-live",
          pipeline_stage: "interview_scheduled",
          interview_at: null,
          interview_rounds: [
            { id: "r1", round_name: "二面", scheduled_at: futureStr, outcome: "scheduled" },
          ],
        }),
      ],
    });

    const { unmount } = render(
      <WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />,
    );
    await waitFor(() => expect(screen.getByText(/下一场 · .* · 二面/)).toBeInTheDocument());
    unmount();

    setupBackend({
      jobs: [
        sampleJob({
          id: "boss:round-done",
          pipeline_stage: "interviewing",
          interview_at: null,
          interview_rounds: [
            { id: "r1", round_name: "一面", scheduled_at: "2026-12-01 10:00", outcome: "passed" },
            { id: "r2", round_name: "二面", scheduled_at: "2026-12-02 10:00", outcome: "rejected" },
            { id: "r3", round_name: "三面", scheduled_at: "2020-01-01 10:00", outcome: "scheduled" },
          ],
        }),
      ],
    });

    render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);
    await waitFor(() => expect(screen.getByText("沟通与进度")).toBeInTheDocument());
    expect(screen.queryByText(/下一场/)).not.toBeInTheDocument();
  });

  it("T1-CF06-05: displays reply-rate KPI and pending review tile triggering onOpenManualReview", async () => {
    const onOpenManualReview = vi.fn();
    const jobs = Array.from({ length: 10 }, (_, idx) =>
      sampleJob({
        id: `boss:j-${idx}`,
        is_reply: idx < 3,
        communication_status: idx < 3 ? "replied" : "no_reply",
      }),
    );
    setupBackend({ jobs });

    render(
      <WorkspacePage
        config={createWorkspaceConfig(false)}
        pendingReviewCount={2}
        onOpenManualReview={onOpenManualReview}
      />,
    );

    await waitFor(() => expect(screen.getByText("3 / 10")).toBeInTheDocument());
    expect(screen.getByText("回复率 30% · 转化复盘")).toBeInTheDocument();
    expect(screen.getByText("点击查看并接手")).toBeInTheDocument();

    fireEvent.click(screen.getByText("点击查看并接手"));
    expect(onOpenManualReview).toHaveBeenCalledTimes(1);
  });

  it("T1-CF07-02: overrides periodic interval, round limit, and multi-profile rotation in Start modal drawer", async () => {
    const backend = setupBackend({
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "periodic_job_hunting", items: [], summary: [] },
      },
    });

    render(
      <WorkspacePage config={createWorkspaceConfig(true)} activeProfileId="p1" pendingReviewCount={0} />,
    );

    fireEvent.click(await screen.findByRole("button", { name: /周期挂机/ }));
    await waitFor(() => expect(screen.getByText("轮转求职方案")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "微调本次参数" }));
    const intervalInput = await screen.findByRole("spinbutton", { name: "投递间隔（输入数值）" });
    fireEvent.change(intervalInput, { target: { value: "25" } });
    fireEvent.blur(intervalInput);

    const roundLimitInput = screen.getByRole("spinbutton", { name: "单轮最多打招呼（输入数值）" });
    fireEvent.change(roundLimitInput, { target: { value: "20" } });
    fireEvent.blur(roundLimitInput);

    fireEvent.click(screen.getByRole("button", { name: /完\s*成/ }));

    // Add second profile p2 to rotation selector (keep p1 selected)
    const rotationCombo = screen.getByRole("combobox", { name: "轮转求职方案" });
    fireEvent.mouseDown(rotationCombo);
    await waitFor(() => {
      const opt = document.querySelector('.ant-select-item-option[title*="全栈备选"]');
      expect(opt).not.toBeNull();
      fireEvent.click(opt!);
    });

    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));
    await waitFor(() =>
      expect(backend.commandCalls("start_job_task")).toHaveLength(1),
    );
    expect(backend.commandCalls("start_job_task")[0].args).toEqual(
      expect.objectContaining({
        platform: "boss",
        mode: "periodic_job_hunting",
        plan: expect.objectContaining({
          interval_minutes: 25,
          max_greets_per_round: 20,
          profile_ids: ["p1", "p2"],
        }),
      }),
    );
  });

  it("T1-CF07-03: starts reply_unread, polling_reply, and sync_chat_history modes cleanly", async () => {
    const backend = setupBackend({
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
      },
    });

    render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);

    // 1. reply_unread via secondary CTA
    fireEvent.click(await screen.findByRole("button", { name: /处理未读回复/ }));
    await waitFor(() => expect(screen.getByText("立即开始")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));
    await waitFor(() =>
      expect(
        backend.commandCalls("start_job_task").some((c) => (c.args as { mode?: string }).mode === "reply_unread"),
      ).toBe(true),
    );

    // 2. polling_reply via 周期挂机 / 更多模式 modal
    fireEvent.click(screen.getByRole("button", { name: /周期挂机/ }));
    fireEvent.click(await screen.findByText("持续盯回复"));
    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));
    await waitFor(() =>
      expect(
        backend.commandCalls("start_job_task").some((c) => (c.args as { mode?: string }).mode === "polling_reply"),
      ).toBe(true),
    );

    // 3. sync_chat_history via 周期挂机 / 更多模式 modal
    fireEvent.click(screen.getByRole("button", { name: /周期挂机/ }));
    fireEvent.click(await screen.findByText("零点击同步状态"));
    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));
    await waitFor(() =>
      expect(
        backend.commandCalls("start_job_task").some((c) => (c.args as { mode?: string }).mode === "sync_chat_history"),
      ).toBe(true),
    );
  });

  it("T1-CF07-04 & T1-CF07-05: stops a running task to 已取消 and renders QR image for paused_for_auth resume", async () => {
    const backend = setupBackend({
      tasks: [
        task("boss-run-1", "boss", "running", "2026-12-02T03:00:00Z"),
        {
          ...task("boss-auth-qr", "boss", "paused_for_auth", "2026-12-02T03:05:00Z"),
          auth_pause_reason: "登录已失效，请重新扫码",
        },
      ],
    });

    render(
      <WorkspacePage
        config={createWorkspaceConfig(false)}
        environmentStates={{
          boss: {
            phase: "done",
            result: {
              platform: "boss",
              current_step: "platform_login",
              status: "login_required",
              qr_code_base64: "iVBORw0KGgo=",
              message: "请扫码登录",
            },
            message: "",
          },
          liepin: { phase: "idle", result: null, message: "" },
          "51job": { phase: "idle", result: null, message: "" },
        }}
        pendingReviewCount={0}
      />,
    );

    // QR image rendered for paused_for_auth login_required
    const qrImg = await screen.findByAltText("BOSS 直聘登录二维码");
    expect(qrImg).toHaveAttribute("src", "data:image/png;base64,iVBORw0KGgo=");

    // Stop running task (boss-run-1 in queue)
    const stopButtons = screen.getAllByRole("button", { name: /^停\s*止$/ });
    fireEvent.click(stopButtons[stopButtons.length - 1]);
    await waitFor(() =>
      expect(backend.commandCalls("stop_job_task")[0]?.args).toEqual({ taskId: "boss-run-1" }),
    );
    await waitFor(() => expect(screen.getByText("已取消")).toBeInTheDocument());

    // Resume paused_for_auth task
    const resumeBtns = screen.getAllByRole("button", { name: "已扫码，继续运行" });
    fireEvent.click(resumeBtns[0]);
    await waitFor(() =>
      expect(backend.commandCalls("resume_auth_paused_task")[0]?.args).toEqual({
        taskId: "boss-auth-qr",
      }),
    );
  });

  it("T1-CF08-01 & T2-CF08-02: expands log terminal, filters by severity/keyword, and handles empty log output", async () => {
    const backend = setupBackend({
      logLines: [
        "[INFO] 页面加载正常",
        "[WARN] 跳过低薪岗位",
        "[ERROR] 请求 timeout 重试中",
      ],
    });

    const { unmount } = render(
      <WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />,
    );

    fireEvent.click(screen.getByRole("button", { name: /展开日志/ }));
    await waitFor(() => expect(backend.commandCalls("read_log_file")).toHaveLength(1));
    expect(backend.commandCalls("read_log_file")[0].args).toEqual({ lines: 500 });

    expect(await screen.findByText(/页面加载正常/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /仅看警告\/错误/ }));
    fireEvent.change(screen.getByPlaceholderText("过滤日志关键字"), {
      target: { value: "timeout" },
    });

    expect(screen.getByText(/请求 timeout 重试中/)).toBeInTheDocument();
    expect(screen.queryByText(/跳过低薪岗位/)).not.toBeInTheDocument();
    expect(screen.queryByText(/页面加载正常/)).not.toBeInTheDocument();
    unmount();

    // T2-CF08-02: empty log output
    setupBackend({ logLines: [] });
    render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);
    fireEvent.click(screen.getByRole("button", { name: /展开日志/ }));
    expect(await screen.findByText(/暂无运行日志/)).toBeInTheDocument();
  });

  it("T2-CF06-02, T2-CF06-03 & T2-CF06-04: handles daily cap, unlimited daily limit (0 -> no NaN), and active vs expired cooldown", async () => {
    const today = formatLocalDateYmd(new Date());
    const cfg = createWorkspaceConfig(false);
    cfg.periodic_delivery_config = {
      ...DEFAULT_PERIODIC_DELIVERY_CONFIG,
      max_greets_per_day: 40,
    };

    // Daily cap + expired cooldown
    setupBackend({
      todayGreetCounts: { boss: 40, liepin: 0, job51: 0 },
      syncMeta: [
        {
          platform: "boss",
          watermark_ms: 0,
          last_scanned: 0,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: today,
          cooldown_until_ms: Date.now() - 60_000,
        },
      ],
    });

    const { unmount } = render(<WorkspacePage config={cfg} pendingReviewCount={0} />);
    await waitFor(() => expect(screen.getByText("40 / 40")).toBeInTheDocument());
    expect(screen.getByText("BOSS 已达平台今日上限")).toBeInTheDocument();
    expect(screen.queryByText(/风控冷却至/)).not.toBeInTheDocument();
    unmount();

    // Unlimited daily limit (0) + active future cooldown
    const unlimitedCfg = createWorkspaceConfig(false);
    unlimitedCfg.periodic_delivery_config = {
      ...DEFAULT_PERIODIC_DELIVERY_CONFIG,
      max_greets_per_day: 0,
    };
    setupBackend({
      todayGreetCounts: { boss: 15, liepin: 0, job51: 0 },
      syncMeta: [
        {
          platform: "boss",
          watermark_ms: 0,
          last_scanned: 0,
          last_updated: 0,
          last_unread_total: 0,
          daily_cap_hit_date: null,
          cooldown_until_ms: Date.now() + 600_000,
        },
      ],
    });

    render(<WorkspacePage config={unlimitedCfg} pendingReviewCount={0} />);
    await waitFor(() => expect(screen.getByText("15 条")).toBeInTheDocument());
    expect(screen.getByText("未设日上限")).toBeInTheDocument();
    expect(screen.getByText(/BOSS 风控冷却至/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "解除冷却" })).toBeInTheDocument();
    expect(document.body.textContent).not.toContain("NaN");
    expect(document.body.textContent).not.toContain("Infinity");
  });

  it("T2-CF06-05, T2-CF07-01, T2-CF07-02 & T2-CF07-04: handles readiness failure, empty window guard, and queuing behind a running task", async () => {
    // 1. T2-CF06-05: readiness command fails gracefully; T2-CF07-02: empty window blocks periodic start
    const badWindowCfg = createWorkspaceConfig(false);
    badWindowCfg.periodic_delivery_config = {
      ...DEFAULT_PERIODIC_DELIVERY_CONFIG,
      window_enabled: true,
      windows: [],
    };
    const backend1 = setupBackend();
    backend1.failNextCommand("get_readiness_report", "readiness service unavailable");

    const { unmount } = render(
      <WorkspacePage config={badWindowCfg} pendingReviewCount={0} />,
    );
    await waitFor(() => expect(screen.getByText("目标岗位：前端开发")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: /周期挂机/ }));
    expect(
      await screen.findByText("投递时段一格都没选，任务不会投递，请先修正后再启动"),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "立即开始" })).toBeDisabled();
    unmount();

    // 2. T2-CF07-01: blocked readiness disables modal launch
    setupBackend({
      readinessByPlatform: {
        boss: {
          ready: false,
          platform: "boss",
          mode: "job_hunting",
          items: [
            {
              key: "resume",
              label: "简历",
              level: "blocked",
              message: "请先上传简历",
              config_group: "resume",
            },
          ],
          summary: ["请先上传简历"],
        },
      },
    });
    const r2 = render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ }));
    expect(await screen.findByText("简历：请先上传简历")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "立即开始" })).toBeDisabled();
    r2.unmount();

    // 3. T2-CF07-04: starting second boss job_hunting while one is running creates queued task
    const backend3 = setupBackend({
      tasks: [task("boss-first", "boss", "running", "2026-12-02T04:00:00Z")],
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
      },
    });
    render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);
    await waitFor(() => expect(screen.getByText(/运行中/)).toBeInTheDocument());
    await waitFor(() =>
      expect(backend3.commandCalls("get_readiness_report").length).toBeGreaterThanOrEqual(1),
    );
    fireEvent.click(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ }));
    await waitFor(() => expect(backend3.commandCalls("start_job_task")).toHaveLength(1));
    await waitFor(() => expect(screen.getByText("排队中 · #1")).toBeInTheDocument());
  });

  it("invokes get_readiness_report exactly once per start modal open/mode change (no infinite IPC loop)", async () => {
    const backend = setupBackend({
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
      },
    });

    render(<WorkspacePage config={createWorkspaceConfig(true)} pendingReviewCount={0} />);

    // Wait for initial proactive readiness call to settle
    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report")).toHaveLength(1),
    );
    const baselineCalls = backend.commandCalls("get_readiness_report").length;

    // Open start modal via "更多模式" button
    fireEvent.click(screen.getByRole("button", { name: "更多模式" }));
    expect(await screen.findByText("启动 BOSS 直聘 任务")).toBeInTheDocument();

    // Modal open triggers exactly 1 readiness check, NOT an infinite loop
    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report")).toHaveLength(baselineCalls + 1),
    );
    await new Promise((resolve) => setTimeout(resolve, 120));
    expect(backend.commandCalls("get_readiness_report")).toHaveLength(baselineCalls + 1);

    // Switching mode inside the open modal triggers exactly 1 additional check
    fireEvent.click(screen.getByText("周期自动投递"));
    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report")).toHaveLength(baselineCalls + 2),
    );
    await new Promise((resolve) => setTimeout(resolve, 120));
    expect(backend.commandCalls("get_readiness_report")).toHaveLength(baselineCalls + 2);
  });

  it("enables 51job delivery-status sync action in Workspace and start modal", async () => {
    const backend = setupBackend({
      readinessByPlatform: {
        "51job": { ready: true, platform: "51job", mode: "sync_chat_history", items: [], summary: [] },
      },
    });

    render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);

    // Switch to 前程无忧 tab
    fireEvent.click(await screen.findByRole("tab", { name: /前程无忧/ }));

    // Secondary CTA exposes 同步投递状态 alongside 周期定时投递
    const syncBtn = await screen.findByRole("button", { name: /同步投递状态/ });
    expect(screen.getByRole("button", { name: /周期定时投递/ })).toBeInTheDocument();

    fireEvent.click(syncBtn);
    expect(await screen.findByText("启动 前程无忧 任务")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));

    await waitFor(() =>
      expect(
        backend
          .commandCalls("start_job_task")
          .some(
            (c) =>
              (c.args as { platform?: string; mode?: string }).platform === "51job" &&
              (c.args as { platform?: string; mode?: string }).mode === "sync_chat_history",
          ),
      ).toBe(true),
    );
  });

  it("preserves user scroll position in log terminal when scrolled up instead of hijacking scrollTop", async () => {
    const backend = setupBackend({
      logLines: ["line 1", "line 2", "line 3"],
    });

    render(<WorkspacePage config={createWorkspaceConfig(false)} pendingReviewCount={0} />);

    fireEvent.click(await screen.findByRole("button", { name: /展开日志/ }));
    await waitFor(() => expect(screen.getByText(/line 3/)).toBeInTheDocument());

    const pre = document.querySelector("pre.ws-log-terminal") as HTMLPreElement;
    expect(pre).toBeTruthy();

    // Simulate scrollable container where user scrolls up far from bottom
    Object.defineProperty(pre, "scrollHeight", { configurable: true, value: 1000 });
    Object.defineProperty(pre, "clientHeight", { configurable: true, value: 200 });
    pre.scrollTop = 100;
    fireEvent.scroll(pre);

    // Append new logs and trigger re-filter so filteredLogLines updates
    backend.state.logLines.push("line 4", "line 5");
    const searchInput = screen.getByPlaceholderText("过滤日志关键字");
    fireEvent.change(searchInput, { target: { value: "line" } });

    await waitFor(() => expect(pre.scrollTop).toBe(100));

    // When user scrolls back within 24px of bottom, subsequent updates auto-scroll again
    pre.scrollTop = 790;
    fireEvent.scroll(pre);
    fireEvent.change(searchInput, { target: { value: "" } });

    await waitFor(() => expect(pre.scrollTop).toBe(1000));
  });

  it("isolates 2s log polling and log filter/clear state inside WorkspaceLogPanel without re-rendering WorkspacePage", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const renderSpy = vi.spyOn(safetyPresets, "describeSafetySummary");
    const backend = setupBackend({
      logLines: ["[INFO] 初始日志 1"],
    });
    const stableConfig = createWorkspaceConfig(false);
    const stableTasks: JobTaskInfo[] = [];
    const stableJobs: JobListItem[] = [];
    const stableSyncMeta: [] = [];

    render(
      <WorkspacePage
        config={stableConfig}
        externalTasks={stableTasks}
        externalJobs={stableJobs}
        externalSyncMetaList={stableSyncMeta}
        pendingReviewCount={0}
      />,
    );

    // Wait for initial mount effects to settle
    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report")).toHaveLength(1),
    );
    fireEvent.click(screen.getByRole("button", { name: /展开日志/ }));
    await waitFor(() => expect(screen.getByText(/初始日志 1/)).toBeInTheDocument());

    const workspaceRenderCountBeforePolls = renderSpy.mock.calls.length;
    const readCallsBefore = backend.commandCalls("read_log_file").length;

    // Append new logs and advance across two 2s polling ticks
    backend.state.logLines.push("[WARN] 新增告警日志 2", "[INFO] 新增普通日志 3");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4100);
    });

    expect(backend.commandCalls("read_log_file").length).toBeGreaterThanOrEqual(
      readCallsBefore + 2,
    );
    expect(await screen.findByText(/新增普通日志 3/)).toBeInTheDocument();
    expect(renderSpy).toHaveBeenCalledTimes(workspaceRenderCountBeforePolls);

    // Filtering, searching, and clearing logs stay inside WorkspaceLogPanel with 0 WorkspacePage renders
    fireEvent.click(screen.getByRole("button", { name: /仅看警告\/错误/ }));
    expect(screen.getByText(/新增告警日志 2/)).toBeInTheDocument();
    expect(screen.queryByText(/新增普通日志 3/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /清\s*屏/ }));
    expect(screen.getByText(/暂无运行日志/)).toBeInTheDocument();

    // Next poll without new lines keeps screen cleared; appending a new line shows only the new line
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2100);
    });
    expect(screen.getByText(/暂无运行日志/)).toBeInTheDocument();

    backend.state.logLines.push("[WARN] 清屏后的新告警 4");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2100);
    });
    expect(await screen.findByText(/清屏后的新告警 4/)).toBeInTheDocument();
    expect(screen.queryByText(/新增告警日志 2/)).not.toBeInTheDocument();
    expect(renderSpy).toHaveBeenCalledTimes(workspaceRenderCountBeforePolls);
  });

  it("narrows get_readiness_report dependencies so unrelated config mutations do not re-trigger readiness probes", async () => {
    const backend = setupBackend({
      readinessByPlatform: {
        boss: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
      },
    });
    const baseCfg = createWorkspaceConfig(false);

    const { rerender } = render(
      <WorkspacePage
        config={baseCfg}
        externalTasks={[]}
        externalJobs={[]}
        externalSyncMetaList={[]}
        pendingReviewCount={0}
      />,
    );

    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report")).toHaveLength(1),
    );

    // Mutate unrelated fields (blacklist, desktop notifications, humanize) -> must NOT re-run readiness probe
    rerender(
      <WorkspacePage
        config={{
          ...baseCfg,
          global_company_blacklist: ["某外包公司"],
          desktop_notifications_enabled: false,
          close_to_tray: true,
        }}
        externalTasks={[]}
        externalJobs={[]}
        externalSyncMetaList={[]}
        pendingReviewCount={0}
      />,
    );
    await new Promise((resolve) => setTimeout(resolve, 60));
    expect(backend.commandCalls("get_readiness_report")).toHaveLength(1);

    // Mutate readiness-relevant field (job_filter_config.query) -> MUST re-run readiness probe
    rerender(
      <WorkspacePage
        config={{
          ...baseCfg,
          job_filter_config: {
            ...baseCfg.job_filter_config,
            query: "Rust 后端工程师",
          },
        }}
        externalTasks={[]}
        externalJobs={[]}
        externalSyncMetaList={[]}
        pendingReviewCount={0}
      />,
    );
    await waitFor(() =>
      expect(backend.commandCalls("get_readiness_report")).toHaveLength(2),
    );
  });

  it("renders failed task inline error banner, opens TaskHistoryDrawer, and fires morning quick-filter deep-links", async () => {
    const staleDate = new Date(Date.now() - 72 * 3_600_000).toISOString();
    const failedTask: JobTaskInfo = {
      ...task("boss-fail-1", "boss", "failed", "2026-12-03T06:00:00Z"),
      error: "浏览器页面超时，请检查网络连接",
    };
    const backend = setupBackend({
      tasks: [failedTask],
      jobs: [
        sampleJob({ id: "boss:unread-1", unread_count: 2 }),
        sampleJob({
          id: "boss:silent-1",
          unread_count: 0,
          is_reply: false,
          is_send_resume: true,
          created_at: staleDate,
          updated_at: staleDate,
          communication_status: "no_reply",
        }),
        sampleJob({
          id: "boss:interview-1",
          pipeline_stage: "interview_scheduled",
        }),
      ],
      taskHistory: [
        {
          id: "hist-1",
          platform: "boss",
          mode: "job_hunting",
          status: "succeeded",
          profile_id: "p1",
          profile_name: "前端主力",
          created_at: "2026-12-03T05:00:00Z",
          started_at: "2026-12-03T05:00:01Z",
          finished_at: "2026-12-03T05:01:20Z",
          duration_ms: 79_000,
          error: null,
          progress: {
            phase: "已完成",
            scanned: 30,
            greeted: 8,
            round_budget: 20,
            skip_salary: 0,
            skip_keyword: 0,
            skip_company: 0,
            skip_outsourcing: 3,
            skip_inactive: 0,
            skip_headhunter: 0,
            skip_ai: 0,
            skip_existing: 0,
          },
        },
      ],
    });
    const onOpenQuickFilter = vi.fn();

    render(
      <WorkspacePage
        config={createWorkspaceConfig(false)}
        pendingReviewCount={0}
        onOpenQuickFilter={onOpenQuickFilter}
      />,
    );

    // 1. Failed task inline error banner
    const errorAlert = await screen.findByRole("alert");
    expect(errorAlert).toHaveClass("ws-task-error-banner");
    expect(errorAlert).toHaveTextContent("浏览器页面超时，请检查网络连接");

    // 2. Morning deep-link pills & 约面与 Offer strip card
    const unreadPill = await screen.findByRole("button", { name: "未读消息 · 1" });
    const silentPill = screen.getByRole("button", { name: "沉默待跟进 · 1" });
    fireEvent.click(unreadPill);
    expect(onOpenQuickFilter).toHaveBeenCalledWith("unread");

    fireEvent.click(silentPill);
    expect(onOpenQuickFilter).toHaveBeenCalledWith("silent");

    fireEvent.click(screen.getByText("约面与 Offer").closest("button")!);
    expect(onOpenQuickFilter).toHaveBeenCalledWith("interview");

    // 3. 运行历史 opens lazy TaskHistoryDrawer and loads list_task_history
    fireEvent.click(screen.getByRole("button", { name: /运行历史/ }));
    await waitFor(() =>
      expect(backend.commandCalls("list_task_history")).toHaveLength(1),
    );
    expect(await screen.findByText("运行历史 · 1")).toBeInTheDocument();
    expect(screen.getByText("外包 3")).toBeInTheDocument();
  });

  it("includes skip_outsourcing chip and targets guard tab for outsourcing", () => {
    const chips = buildProgressSkipChips({
      phase: "投递中",
      scanned: 20,
      greeted: 5,
      round_budget: 20,
      skip_salary: 0,
      skip_keyword: 0,
      skip_company: 0,
      skip_outsourcing: 6,
      skip_inactive: 0,
      skip_headhunter: 0,
      skip_ai: 0,
      skip_existing: 0,
    });
    expect(chips).toEqual([
      { key: "outsourcing", label: "外包", count: 6, actionable: true },
    ]);
    expect(resolveSkipChipTarget("outsourcing")).toEqual({
      group: "job",
      mode: "advanced",
      jobFilterTab: "guard",
    });
  });

  it("detectJobRiskSignals accurately flags outsourcing & training with negation immunity and ASCII OD boundaries", () => {
    // Outsourcing company & phrases
    expect(
      detectJobRiskSignals({ title: "高级 Java", company_name: "软通动力", detail: "" }),
    ).toEqual([{ kind: "outsourcing", label: "外包风险", matched: "软通动力" }]);

    expect(
      detectJobRiskSignals({ title: "华为OD Java 工程师", company_name: "德科", detail: "" }),
    ).toEqual([{ kind: "outsourcing", label: "外包风险", matched: "OD" }]);

    expect(
      detectJobRiskSignals({ title: "Java (OD)", company_name: "科技公司", detail: "" }),
    ).toEqual([{ kind: "outsourcing", label: "外包风险", matched: "OD" }]);

    expect(
      detectJobRiskSignals({ title: "OD岗 前端", company_name: "科技公司", detail: "" }),
    ).toEqual([{ kind: "outsourcing", label: "外包风险", matched: "OD" }]);

    expect(
      detectJobRiskSignals({ title: "后端研发", company_name: "某科技", detail: "需甲方驻场支持" }),
    ).toEqual([{ kind: "outsourcing", label: "外包风险", matched: "甲方驻场" }]);

    // Training scam + combined outsourcing (capped at 1 per kind)
    expect(
      detectJobRiskSignals({
        title: "零基础包教 驻场外包 学徒",
        company_name: "某某科技",
        detail: "带薪培训，第三方派遣",
      }),
    ).toHaveLength(2);

    // ASCII word-boundary safety: Node / Model / Code / Method NEVER false-positive on OD
    expect(
      detectJobRiskSignals({
        title: "Node.js / Model / Code / Method 平台架构师",
        company_name: "CodeModel Cloud",
        detail: "负责 Node.js 服务与 Model 调度框架，注重 Code Review 和 Method 抽象",
      }),
    ).toEqual([]);

    // Negation immunity: 非外包 / 不外包 / 无外包 / 不是外包 / 非驻场 / 不驻场 / 非外派 / 非派遣 / 非劳务派遣 / 非OD / 非华为OD
    expect(
      detectJobRiskSignals({
        title: "自研核心后端（非外包、非华为OD）",
        company_name: "自研科技有限公司",
        detail:
          "纯自研正编岗位，不外包、无外包、不是外包，非驻场、不驻场、非外派、非派遣、非劳务派遣、非OD。",
      }),
    ).toEqual([]);
  });
});
