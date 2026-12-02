import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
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
import type { AppRuntimeConfig } from "../../types/app-config";
import type { JobListItem } from "../../types/job-detail";
import type { JobTaskInfo, JobTaskState, PlatformKind } from "../../types/rpa";

afterEach(cleanup);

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
  beforeEach(() => vi.clearAllMocks());

  it("passes the selected task id when stopping a task", async () => {
    vi.mocked(invoke).mockResolvedValue({ success: true, data: null, error: null });

    await requestStopJobTask("liepin-task-42");

    expect(invoke).toHaveBeenCalledOnce();
    expect(invoke).toHaveBeenCalledWith("stop_job_task", {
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
  beforeEach(() => vi.clearAllMocks());

  it("invokes resume_auth_paused_task with taskId", async () => {
    vi.mocked(invoke).mockResolvedValue({ success: true, data: null, error: null });

    await requestResumeAuthPausedTask("boss-paused-1");

    expect(invoke).toHaveBeenCalledWith("resume_auth_paused_task", {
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

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_today_greet_counts") {
        return { success: true, data: { boss: 50, liepin: 0, job51: 0 }, error: null };
      }
      if (command === "job_sync_status") {
        return {
          success: true,
          data: [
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
          error: null,
        };
      }
      if (command === "get_job_task_status") {
        return {
          success: true,
          data: {
            tasks: [pausedTask],
            running_count: 0,
            queued_count: 0,
            max_parallel_tasks: 3,
          },
          error: null,
        };
      }
      if (command === "check_env") {
        return {
          success: true,
          data: {
            platform: "boss",
            current_step: "platform_login",
            status: "login_required",
            qr_code_base64: null,
            message: "请扫码登录",
          },
          error: null,
        };
      }
      if (command === "resume_auth_paused_task") {
        return { success: true, data: { ...pausedTask, status: "running" }, error: null };
      }
      if (command === "clear_platform_guard_state") {
        return {
          success: true,
          data: {
            platform: "boss",
            watermark_ms: 0,
            last_scanned: 0,
            last_updated: 0,
            last_unread_total: 0,
            daily_cap_hit_date: null,
            cooldown_until_ms: null,
          },
          error: null,
        };
      }
      if (command === "get_readiness_report") {
        return {
          success: true,
          data: { ready: true, platform: "boss", mode: "periodic_job_hunting", items: [], summary: [] },
          error: null,
        };
      }
      if (command === "start_job_task") {
        return {
          success: true,
          data: { ...pausedTask, task_id: "boss-new-1", status: "queued" },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<WorkspacePage config={createWorkspaceConfig(true)} pendingReviewCount={0} />);

    // Daily-cap inline status pill, guard reset action & multi-city summary rendered
    await waitFor(() => expect(screen.getByText("已达平台今日上限")).toBeInTheDocument());
    expect(screen.getByText("BOSS 已达平台今日上限")).toBeInTheDocument();
    expect(screen.getByText("北京 · 上海")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "解除限制" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("clear_platform_guard_state", { platform: "boss" }),
    );

    // PausedForAuth turns Hero CTA directly into 「已扫码，继续运行」 alongside the task card action
    expect(screen.getAllByText("登录已失效").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("Cookie 已过期，请重新扫码")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /开始 BOSS/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "重新扫码" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("check_env", { platform: "boss" }));

    const resumeButtons = screen.getAllByRole("button", { name: "已扫码，继续运行" });
    expect(resumeButtons.length).toBeGreaterThanOrEqual(2);
    fireEvent.click(resumeButtons[0]);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("resume_auth_paused_task", { taskId: "boss-auth-1" }),
    );

    // Open periodic modal and verify multi-profile rotation selector submits profile_ids
    fireEvent.click(screen.getByRole("button", { name: /周期挂机/ }));
    await waitFor(() => expect(screen.getByText("轮转求职方案")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "立即开始" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "start_job_task",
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

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return {
          success: true,
          data: [
            sampleJob({
              id: "boss:iv",
              platform: "boss",
              is_reply: true,
              communication_status: "interview_invited",
              interview_at: tomorrowStr,
            }),
          ],
          error: null,
        };
      }
      if (command === "job_today_greet_counts") {
        return { success: true, data: { boss: 18, liepin: 0, job51: 0 }, error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "get_job_task_status") {
        return {
          success: true,
          data: {
            tasks: [runningTask],
            running_count: 1,
            queued_count: 0,
            max_parallel_tasks: 3,
          },
          error: null,
        };
      }
      if (command === "get_readiness_report") {
        return {
          success: true,
          data: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
          error: null,
        };
      }
      if (command === "start_job_task") {
        return {
          success: true,
          data: { ...runningTask, task_id: "boss-quick-1" },
          error: null,
        };
      }
      if (command === "list_decision_audit") {
        return {
          success: true,
          data: [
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
          error: null,
        };
      }
      if (command === "get_llm_usage_summary") {
        return {
          success: true,
          data: {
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
          error: null,
        };
      }
      return { success: true, data: null, error: null };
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
      expect(invoke).toHaveBeenCalledWith("list_decision_audit", {
        platform: "boss",
        category: "salary",
        limit: 200,
      }),
    );
    expect(await screen.findByText("初级前端开发")).toBeInTheDocument();

    // Clicking 「调整筛选规则」 inside the drawer syncs task.profile_id and routes to the matching config tab
    fireEvent.click(screen.getByRole("button", { name: /调整筛选规则/ }));
    expect(onSelectProfile).toHaveBeenCalledWith("p2");
    expect(onOpenConfig).toHaveBeenCalledWith("job", "advanced", { jobFilterTab: "guard" });

    // Secondary action bar 「决策记录」 opens the audit drawer anytime
    fireEvent.click(screen.getByRole("button", { name: /决策记录/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("list_decision_audit", {
        platform: "boss",
        category: null,
        limit: 200,
      }),
    );

    // Clicking reply-rate tile triggers onOpenInsights
    fireEvent.click(screen.getByTitle("查看转化复盘"));
    expect(onOpenInsights).toHaveBeenCalledTimes(1);

    // 1-Click primary launch fires start_job_task directly when readiness is ready
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "get_readiness_report",
        expect.objectContaining({ platform: "boss", mode: "job_hunting" }),
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "start_job_task",
        expect.objectContaining({ platform: "boss", mode: "job_hunting" }),
      ),
    );
  });

  it("opens readiness blocker modal when not ready and honors lifted controlled props", async () => {
    const onPlatformChange = vi.fn();
    const onSelectProfile = vi.fn();

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_today_greet_counts") {
        return { success: true, data: { boss: 0, liepin: 0, job51: 0 }, error: null };
      }
      if (command === "job_sync_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "get_job_task_status") {
        return {
          success: true,
          data: { tasks: [], running_count: 0, queued_count: 0, max_parallel_tasks: 3 },
          error: null,
        };
      }
      if (command === "get_readiness_report") {
        return {
          success: true,
          data: {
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
          error: null,
        };
      }
      return { success: true, data: null, error: null };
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
      expect(invoke).toHaveBeenCalledWith(
        "get_readiness_report",
        expect.objectContaining({ platform: "liepin", mode: "job_hunting", profileId: "p2" }),
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: /开始 猎聘 · 单轮自动投递/ }));
    await waitFor(() => expect(screen.getByText("启动 猎聘 任务")).toBeInTheDocument());
    expect(invoke).not.toHaveBeenCalledWith("start_job_task", expect.anything());
  });

  it("refreshes job_sync_status even when externalTasks is provided", async () => {
    const onRefreshExternalTasks = vi.fn().mockResolvedValue(undefined);
    let syncCalls = 0;

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "job_list_with_status") {
        return { success: true, data: [], error: null };
      }
      if (command === "job_today_greet_counts") {
        return { success: true, data: { boss: 0, liepin: 0, job51: 0 }, error: null };
      }
      if (command === "job_sync_status") {
        syncCalls += 1;
        return { success: true, data: [], error: null };
      }
      if (command === "get_readiness_report") {
        return {
          success: true,
          data: { ready: true, platform: "boss", mode: "job_hunting", items: [], summary: [] },
          error: null,
        };
      }
      if (command === "start_job_task") {
        return {
          success: true,
          data: task("boss-ext-1", "boss", "queued", "2026-12-02T05:00:00Z"),
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(
      <WorkspacePage
        config={createWorkspaceConfig(false)}
        externalTasks={[]}
        onRefreshExternalTasks={onRefreshExternalTasks}
        pendingReviewCount={0}
      />,
    );

    await waitFor(() => expect(syncCalls).toBe(1));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "get_readiness_report",
        expect.objectContaining({ platform: "boss", mode: "job_hunting" }),
      ),
    );

    fireEvent.click(screen.getByRole("button", { name: /开始 BOSS · 单轮自动投递/ }));

    await waitFor(() => expect(onRefreshExternalTasks).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(syncCalls).toBeGreaterThanOrEqual(2));
  });
});
