import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);

import { invoke } from "@tauri-apps/api/core";
import { Onboarding } from ".";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { AppRuntimeConfig } from "@/types/app-config";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

function makeBaseConfig(overrides: Partial<AppRuntimeConfig> = {}): AppRuntimeConfig {
  const base = createDefaultAppConfig();
  return {
    ...base,
    onboarding_completed: false,
    llm_config: null,
    llm_fallbacks: [],
    job_profiles: undefined,
    job_filter_config: {
      ...base.job_filter_config,
      query: null,
      city: null,
      cities: [],
      exclude_keywords: [],
      company_exclude_keywords: [],
    },
    resume_config: {
      inject_llm_context: false,
      resume_path: null,
      resume_content: null,
      liepin_attachment_resume_name: null,
      boss_attachment_resume_name: null,
    },
    ...overrides,
  };
}

describe("Onboarding", () => {
  beforeEach(() => {
    setupBackend();
  });

  afterEach(() => {
    Modal.destroyAll();
    antdMessage.destroy();
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("T1-CF05-01, T1-CF05-02, T1-CF05-03 & T1-CF05-05: guides user through resume upload, blacklist toggle, browser & BOSS check, safety presets, and finishes without AI", async () => {
    const backend = setupBackend({
      nextOpenPath: "/tmp/candidate-resume.pdf",
      parsedResumeByPath: {
        "/tmp/candidate-resume.pdf": "7年 Rust 与分布式系统架构经验",
      },
      browserEnv: {
        browser_found: true,
        browser_name: "Google Chrome",
        browser_path: "/Applications/Google Chrome.app",
        user_data_dir: "/profile",
        user_data_dir_ok: true,
      },
      envCheckByPlatform: {
        boss: {
          platform: "boss",
          current_step: "completed",
          status: "completed",
          qr_code_base64: null,
          message: "BOSS 直聘账号已登录",
        },
      },
    });
    const onFinish = vi.fn().mockResolvedValue(true);
    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);

    // Step 1: query, PDF upload, blacklist preset toggle
    expect(screen.getByText("欢迎使用 OfferFlow")).toBeInTheDocument();
    fireEvent.change(screen.getByPlaceholderText(/前端开发/), {
      target: { value: "Rust" },
    });

    fireEvent.click(screen.getByRole("button", { name: /上传 PDF 简历/ }));
    await waitFor(() =>
      expect(backend.commandCalls("parse_resume_pdf")).toHaveLength(1),
    );
    expect(backend.commandCalls("parse_resume_pdf")[0].args).toEqual({
      path: "/tmp/candidate-resume.pdf",
    });
    expect(await screen.findByText(/已解析 18 字/)).toBeInTheDocument();

    // Toggle additional blacklist preset "+ 电销 / 保险 / 伪文员词"
    fireEvent.click(screen.getByRole("button", { name: /\+ 电销 \/ 保险/ }));

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    // Step 2: browser detection + BOSS login check (T1-CF05-02)
    await waitFor(() =>
      expect(screen.getByText("已检测到 Google Chrome")).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("button", { name: /检查 BOSS 登录/ }));
    await waitFor(() =>
      expect(backend.commandCalls("check_env")).toHaveLength(1),
    );
    expect(await screen.findByText("BOSS 直聘账号已登录")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    // Step 3: click 保守防封 then 标准防封 (T1-CF05-03) and finish without AI (T1-CF05-05)
    fireEvent.click(screen.getByRole("button", { name: /保守防封/ }));
    fireEvent.click(screen.getByRole("button", { name: /标准防封/ }));
    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));

    await waitFor(() => expect(onFinish).toHaveBeenCalledTimes(1));
    expect(backend.commandCalls("set_llm_api_key")).toHaveLength(0);
    expect(onFinish).toHaveBeenCalledWith(
      expect.objectContaining({
        onboarding_completed: true,
        llm_config: null,
        job_filter_config: expect.objectContaining({
          query: "Rust",
          max_greets_per_company: 2,
          exclude_keywords: expect.arrayContaining(["外包", "电销"]),
        }),
        resume_config: expect.objectContaining({
          resume_path: "/tmp/candidate-resume.pdf",
          resume_content: "7年 Rust 与分布式系统架构经验",
          inject_llm_context: true,
        }),
        periodic_delivery_config: expect.objectContaining({
          max_greets_per_day: 40,
          max_greets_per_round: 25,
        }),
        humanize_config: expect.objectContaining({
          enabled: true,
          intensity: "standard",
        }),
      }),
    );
  });

  it("T1-CF05-04 & T2-CF05-01: validates incomplete LLM draft before enabling Finish and saves API key when completed", async () => {
    const backend = setupBackend();
    const onFinish = vi.fn().mockResolvedValue(true);
    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    // Expand AI 模型 collapse
    fireEvent.click(await screen.findByText("AI 模型"));
    const presetSelect = await screen.findByRole("combobox", { name: "服务预设" });
    fireEvent.mouseDown(presetSelect);
    const deepseekOpt = await screen.findByText("DeepSeek");
    fireEvent.click(deepseekOpt);

    // T2-CF05-01: model is empty -> Finish is disabled and "暂不配 AI，直接进入" appears
    const modelInput = await screen.findByLabelText("primary 模型");
    const finishBtn = screen.getByText("完成并开始使用").closest("button") as HTMLButtonElement;
    expect(finishBtn).toBeDisabled();
    expect(screen.getByText("暂不配 AI，直接进入").closest("button")).toBeInTheDocument();

    // Fill model and API Key -> Finish re-enables and saves key via set_llm_api_key
    fireEvent.change(modelInput, {
      target: { value: "deepseek-chat" },
    });
    fireEvent.change(screen.getByLabelText("primary API Key"), {
      target: { value: "sk-onboarding-test" },
    });
    expect(finishBtn).not.toBeDisabled();

    fireEvent.click(finishBtn);

    await waitFor(() =>
      expect(backend.commandCalls("set_llm_api_key")).toHaveLength(1),
    );
    expect(backend.commandCalls("set_llm_api_key")[0].args).toEqual({
      apiKey: "sk-onboarding-test",
    });
    await waitFor(() =>
      expect(onFinish).toHaveBeenCalledWith(
        expect.objectContaining({
          onboarding_completed: true,
          llm_config: expect.objectContaining({
            provider: "deepseek",
            model: "deepseek-chat",
          }),
        }),
      ),
    );
  });

  it("T2-CF05-02: displays warning guidance when check_browser_env reports browser_found=false", async () => {
    setupBackend({
      browserEnv: {
        browser_found: false,
        browser_name: null,
        browser_path: null,
        user_data_dir: "/profile",
        user_data_dir_ok: true,
      },
    });

    render(<Onboarding config={makeBaseConfig()} onFinish={vi.fn().mockResolvedValue(true)} />);
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    expect(await screen.findByText("未自动检测到 Chrome 或 Edge")).toBeInTheDocument();
    expect(
      screen.getByText("可稍后在「求职设置 · 高级设置」中手动指定路径"),
    ).toBeInTheDocument();
  });

  it("T2-CF05-03: shows inline PDF parse error while preserving entered query and fields", async () => {
    const backend = setupBackend({ nextOpenPath: "/tmp/corrupt.pdf" });
    backend.failNextCommand("parse_resume_pdf", "invalid PDF");

    render(<Onboarding config={makeBaseConfig()} onFinish={vi.fn().mockResolvedValue(true)} />);

    const queryInput = screen.getByPlaceholderText(/前端开发/);
    fireEvent.change(queryInput, { target: { value: "Go 后端" } });

    fireEvent.click(screen.getByRole("button", { name: /上传 PDF 简历/ }));
    expect(await screen.findByText("invalid PDF")).toBeInTheDocument();
    expect(queryInput).toHaveValue("Go 后端");
  });

  it("T2-CF05-04: allows empty query and 0 blacklist presets producing valid minimal AppRuntimeConfig", async () => {
    const onFinish = vi.fn().mockResolvedValue(true);
    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);

    // Unselect both default active blacklist presets
    fireEvent.click(screen.getByRole("button", { name: /✓ 常见 IT 外包公司/ }));
    fireEvent.click(screen.getByRole("button", { name: /✓ 外包 \/ 驻场/ }));

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));

    await waitFor(() => expect(onFinish).toHaveBeenCalledTimes(1));
    const submitted = onFinish.mock.calls[0][0] as AppRuntimeConfig;
    expect(submitted.job_filter_config.query).toBeNull();
    expect(submitted.job_filter_config.exclude_keywords).toEqual([]);
    expect(submitted.job_filter_config.company_exclude_keywords).toEqual([]);
  });

  it("T2-CF05-05: preserves Step 1 query, parsed PDF, and presets when navigating to Step 3 and back", async () => {
    setupBackend({
      nextOpenPath: "/tmp/go-resume.pdf",
      parsedResumeByPath: { "/tmp/go-resume.pdf": "Go 微服务架构经验" },
    });

    render(<Onboarding config={makeBaseConfig()} onFinish={vi.fn().mockResolvedValue(true)} />);

    fireEvent.change(screen.getByPlaceholderText(/前端开发/), {
      target: { value: "Go" },
    });
    fireEvent.click(screen.getByRole("button", { name: /上传 PDF 简历/ }));
    expect(await screen.findByText(/已解析 10 字/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(screen.getByText("保守防封")).toBeInTheDocument();

    // Navigate back twice to Step 1
    fireEvent.click(screen.getByRole("button", { name: "上一步" }));
    fireEvent.click(screen.getByRole("button", { name: "上一步" }));

    expect(screen.getByPlaceholderText(/前端开发/)).toHaveValue("Go");
    expect(screen.getByText(/已解析 10 字/)).toBeInTheDocument();
  });

  it("can skip directly from step 1 without manufacturing an AI config", async () => {
    const onFinish = vi.fn().mockResolvedValue(true);
    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);
    fireEvent.click(screen.getByRole("button", { name: "先跳过，直接进入" }));

    await waitFor(() =>
      expect(onFinish).toHaveBeenCalledWith(
        expect.objectContaining({ onboarding_completed: true, llm_config: null }),
      ),
    );
  });

  it("drops hidden historical fallback drafts when skipping AI", async () => {
    const onFinish = vi.fn().mockResolvedValue(true);
    const historical = makeBaseConfig({
      llm_fallbacks: [
        {
          id: "backup-a",
          label: null,
          provider: "deepseek",
          base_url: "https://api.deepseek.com",
          model: "",
          insecure: false,
          enabled: true,
        },
      ],
    });
    render(<Onboarding config={historical} onFinish={onFinish} />);
    fireEvent.click(screen.getByRole("button", { name: "先跳过，直接进入" }));

    await waitFor(() =>
      expect(onFinish).toHaveBeenCalledWith(
        expect.objectContaining({
          onboarding_completed: true,
          llm_config: null,
          llm_fallbacks: [],
        }),
      ),
    );
  });

  it("keeps complete hidden fallbacks and saves pending API key when finishing with AI", async () => {
    const backend = setupBackend();
    const onFinish = vi.fn().mockResolvedValue(true);
    const configured = makeBaseConfig({
      llm_config: {
        provider: "openai",
        base_url: "https://api.openai.com/v1",
        model: "gpt-test",
        insecure: false,
      },
      llm_fallbacks: [
        {
          id: "backup-ok",
          label: null,
          provider: "deepseek",
          base_url: "https://api.deepseek.com",
          model: "deepseek-chat",
          enabled: true,
          insecure: false,
        },
        {
          id: "backup-draft",
          label: null,
          provider: "deepseek",
          base_url: "https://api.deepseek.com",
          model: "",
          enabled: true,
          insecure: false,
        },
      ],
    });
    render(<Onboarding config={configured} onFinish={onFinish} />);
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    fireEvent.change(await screen.findByLabelText("primary API Key"), {
      target: { value: "secret-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));

    await waitFor(() => {
      expect(backend.commandCalls("set_llm_api_key")[0]?.args).toEqual({
        apiKey: "secret-key",
      });
      expect(onFinish).toHaveBeenCalledWith(
        expect.objectContaining({
          onboarding_completed: true,
          llm_fallbacks: [configured.llm_fallbacks[0]],
        }),
      );
    });
  });

  it("shows a visible error when entering the app fails", async () => {
    const onFinish = vi.fn().mockResolvedValue(false);
    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);
    fireEvent.click(screen.getByRole("button", { name: "先跳过，直接进入" }));
    expect(await screen.findByText("配置保存失败，请检查配置后重试")).toBeInTheDocument();
  });

  it("merges default outsourcing blacklist presets on finish", async () => {
    const onFinish = vi.fn().mockResolvedValue(true);
    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));

    await waitFor(() => expect(onFinish).toHaveBeenCalledTimes(1));
    const submitted = onFinish.mock.calls[0][0] as AppRuntimeConfig;
    expect(submitted.job_filter_config.company_exclude_keywords).toContain("软通动力");
    expect(submitted.job_filter_config.company_exclude_keywords).toContain("中软国际");
    expect(submitted.job_filter_config.exclude_keywords).toContain("外包");
    expect(submitted.job_filter_config.exclude_keywords).toContain("驻场");
  });

  it("disables greet/reply LLM and seeds an enabled Text greeting when skipping AI", async () => {
    const onFinish = vi.fn().mockResolvedValue(true);
    const llmDefaultConfig = makeBaseConfig({
      greet_config: {
        enable_llm: true,
        reply_prompt: "prompt",
        default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      },
      replay_config: {
        ...createDefaultAppConfig().replay_config,
        enable_llm: true,
        reply_prompt: "reply prompt",
      },
    });

    render(<Onboarding config={llmDefaultConfig} onFinish={onFinish} />);
    fireEvent.click(screen.getByRole("button", { name: "先跳过，直接进入" }));

    await waitFor(() => expect(onFinish).toHaveBeenCalledTimes(1));
    const submitted = onFinish.mock.calls[0][0] as AppRuntimeConfig;
    expect(submitted.llm_config).toBeNull();
    expect(submitted.greet_config.enable_llm).toBe(false);
    expect(submitted.replay_config.enable_llm).toBe(false);
    expect(
      submitted.greet_config.default_template.find((item) => item.resource_type === "LLM")
        ?.enabled,
    ).toBe(false);
    expect(
      submitted.greet_config.default_template.some(
        (item) =>
          item.resource_type === "Text" &&
          item.enabled !== false &&
          item.content.trim().length > 0,
      ),
    ).toBe(true);
  });

  it("supports switching login check platform in Step 1 (Liepin / 51job) and 1-click AI resume strategy bootstrap in Step 2", async () => {
    const backend = setupBackend({
      envCheckByPlatform: {
        liepin: {
          platform: "liepin",
          current_step: "completed",
          status: "completed",
          qr_code_base64: null,
          message: "猎聘账号已登录",
        },
        "51job": {
          platform: "51job",
          current_step: "completed",
          status: "completed",
          qr_code_base64: null,
          message: "前程无忧账号已登录",
        },
      },
    });
    const onFinish = vi.fn(async (nextConfig: AppRuntimeConfig) => {
      const res = await invoke<{ success: boolean }>("save_app_config", {
        config: nextConfig,
      });
      return res.success;
    });
    const configured = makeBaseConfig({
      llm_config: {
        provider: "deepseek",
        base_url: "https://api.deepseek.com",
        model: "deepseek-chat",
        insecure: false,
      },
      job_filter_config: {
        ...createDefaultAppConfig().job_filter_config,
        query: null,
        city: 101010100,
        cities: [101010100, 101020100],
        keywords: [],
        exclude_keywords: [],
        company_exclude_keywords: [],
      },
      resume_config: {
        inject_llm_context: true,
        resume_path: "/tmp/rust.pdf",
        resume_content: "8年 Rust 高并发服务端架构师经验",
        liepin_attachment_resume_name: null,
        boss_attachment_resume_name: null,
        job51_resume_name: null,
      },
    });

    render(<Onboarding config={configured} onFinish={onFinish} />);

    // Step 0 -> Step 1
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());

    // Switch platform to 猎聘 and check login
    fireEvent.click(screen.getByText("猎聘"));
    fireEvent.click(screen.getByRole("button", { name: /检查.*猎聘.*登录/ }));
    await waitFor(() =>
      expect(backend.commandCalls("check_env")).toContainEqual(
        expect.objectContaining({ args: { platform: "liepin" } }),
      ),
    );
    expect(await screen.findByText("猎聘账号已登录")).toBeInTheDocument();

    // Switch platform to 前程无忧 and check login
    fireEvent.click(screen.getByText("前程无忧"));
    fireEvent.click(screen.getByRole("button", { name: /检查.*前程无忧.*登录/ }));
    await waitFor(() =>
      expect(backend.commandCalls("check_env")).toContainEqual(
        expect.objectContaining({ args: { platform: "51job" } }),
      ),
    );
    expect(await screen.findByText("前程无忧账号已登录")).toBeInTheDocument();

    // Step 1 -> Step 2: 1-click AI strategy bootstrap from resume
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    const bootstrapBtn = await screen.findByRole("button", {
      name: /按简历生成投递策略/,
    });
    fireEvent.click(bootstrapBtn);

    await waitFor(() =>
      expect(backend.commandCalls("bootstrap_profile_from_resume")).toHaveLength(1),
    );
    // Persisted draft llm_config before bootstrap without completing onboarding
    expect(onFinish).toHaveBeenCalledTimes(1);
    expect(onFinish.mock.calls[0][0]).toEqual(
      expect.objectContaining({
        onboarding_completed: false,
        llm_config: expect.objectContaining({ model: "deepseek-chat" }),
      }),
    );
    expect(
      await screen.findByText(/已基于简历提炼出 2 个岗位词/),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "完成并开始使用" }));
    await waitFor(() => expect(onFinish).toHaveBeenCalledTimes(2));

    const submitted = onFinish.mock.calls[1][0] as AppRuntimeConfig;
    expect(submitted.onboarding_completed).toBe(true);
    expect(submitted.job_filter_config.cities).toEqual([101010100, 101020100]);
    expect(submitted.job_filter_config.city).toBe(101010100);
    expect(submitted.job_filter_config.query).toBe("Rust 后端工程师、服务端架构师");
    expect(submitted.job_filter_config.keywords).toEqual(
      expect.arrayContaining(["Rust", "分布式", "高并发"]),
    );
    expect(submitted.job_filter_config.min_salary_k).toBe(30);
    expect(submitted.job_filter_config.enable_semantic_filter).toBe(true);
    expect(
      submitted.greet_config.default_template.some(
        (item) =>
          item.resource_type === "Text" &&
          item.content.includes("多年 Rust 与高并发后端架构经验"),
      ),
    ).toBe(true);
  });

  it("persists fresh onboarding draft llm_config (keeping onboarding_completed=false) before bootstrap_profile_from_resume and shows error if persist fails", async () => {
    const backend = setupBackend({
      nextOpenPath: "/tmp/fresh-resume.pdf",
      parsedResumeByPath: {
        "/tmp/fresh-resume.pdf": "6年 TypeScript 与 Rust 桌面端全栈研发经验",
      },
    });
    expect(backend.state.config.llm_config).toBeNull();

    // Direct backend call before persisting llm_config must fail like Rust command/config.rs
    const unconfiguredRes = await invoke<{ success: boolean; error?: { message: string } }>(
      "bootstrap_profile_from_resume",
      { resumeContent: "测试简历" },
    );
    expect(unconfiguredRes.success).toBe(false);
    expect(unconfiguredRes.error?.message).toBe("请先配置大模型服务");
    backend.clearCallLog();

    let allowPersist = false;
    const onFinish = vi.fn(async (nextConfig: AppRuntimeConfig) => {
      if (!allowPersist) return false;
      const res = await invoke<{ success: boolean }>("save_app_config", {
        config: nextConfig,
      });
      return res.success;
    });

    render(<Onboarding config={makeBaseConfig()} onFinish={onFinish} />);

    // Step 0: upload PDF
    fireEvent.click(screen.getByRole("button", { name: /上传 PDF 简历/ }));
    expect(await screen.findByText(/已解析/)).toBeInTheDocument();

    // Step 0 -> Step 1 -> Step 2
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await waitFor(() => expect(screen.getByText(/已检测到/)).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    // Fill fresh LLM draft in Step 2
    fireEvent.click(await screen.findByText("AI 模型"));
    const presetSelect = await screen.findByRole("combobox", { name: "服务预设" });
    fireEvent.mouseDown(presetSelect);
    fireEvent.click(await screen.findByText("DeepSeek"));
    fireEvent.change(await screen.findByLabelText("primary 模型"), {
      target: { value: "deepseek-chat" },
    });
    fireEvent.change(screen.getByLabelText("primary API Key"), {
      target: { value: "sk-fresh-onboarding" },
    });

    const bootstrapBtn = await screen.findByRole("button", {
      name: /按简历生成投递策略/,
    });

    // When persisting draft fails -> surfaces error and does NOT invoke bootstrap_profile_from_resume
    fireEvent.click(bootstrapBtn);
    expect(
      await screen.findByText("模型配置保存失败，请检查模型设置后重试"),
    ).toBeInTheDocument();
    expect(backend.commandCalls("set_llm_api_key")).toHaveLength(1);
    expect(backend.commandCalls("bootstrap_profile_from_resume")).toHaveLength(0);

    // Retry with persist allowed -> saves llm_config (onboarding_completed=false) then succeeds
    allowPersist = true;
    await waitFor(() => expect(bootstrapBtn).not.toHaveClass("ant-btn-loading"));
    fireEvent.click(bootstrapBtn);

    await waitFor(() =>
      expect(backend.commandCalls("bootstrap_profile_from_resume")).toHaveLength(1),
    );
    expect(backend.state.config.onboarding_completed).toBe(false);
    expect(backend.state.config.llm_config).toEqual(
      expect.objectContaining({
        provider: "deepseek",
        model: "deepseek-chat",
      }),
    );
    expect(
      await screen.findByText(/已基于简历提炼出 2 个岗位词/),
    ).toBeInTheDocument();
  });
});
