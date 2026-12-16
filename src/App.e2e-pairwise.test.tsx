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
  makeAudit,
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
