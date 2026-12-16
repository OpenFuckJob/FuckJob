import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);
vi.mock("@tauri-apps/api/app", async () => (await import("@/test/fakeTauriBackend")).tauriAppMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);
vi.mock("@tauri-apps/plugin-updater", async () => (await import("@/test/fakeTauriBackend")).tauriUpdaterMock);
vi.mock("@tauri-apps/plugin-process", async () => (await import("@/test/fakeTauriBackend")).tauriProcessMock);

import App from "./App";
import { createDefaultAppConfig } from "@/test/fakeTauriBackend";
import {
  cleanupAppE2eTest,
  getHeaderManualReviewButton,
  makeAudit,
  makeJob,
  makeManualReview,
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
    await screen.findByText(/BOSS 同步完成/);

    fireEvent.click(await screen.findByRole("button", { name: "架构师" }));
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
