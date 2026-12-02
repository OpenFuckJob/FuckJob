import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: () => false,
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { BasicSettingsView, type BasicSettingsViewProps } from "./BasicSettingsView";
import { DEFAULT_NOTIFICATION_CONFIG, type AppRuntimeConfig } from "@/types/app-config";

afterEach(cleanup);

function createBasicConfig(overrides: Partial<AppRuntimeConfig> = {}): AppRuntimeConfig {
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
      enable_template_reply: true,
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
      resume_content: "5年 React 开发经验",
      liepin_attachment_resume_name: null,
      boss_attachment_resume_name: null,
    },
    notification_config: { ...DEFAULT_NOTIFICATION_CONFIG },
    ...overrides,
  };
}

function createProps(
  overrides: Partial<BasicSettingsViewProps> = {},
): BasicSettingsViewProps {
  return {
    config: createBasicConfig(),
    onSelectResumePdf: vi.fn().mockResolvedValue(undefined),
    updateJobFilter: vi.fn(),
    updateGlobalCompanyBlacklist: vi.fn(),
    importRulePack: vi.fn(() => ({ ok: true, message: "ok" })),
    updateResume: vi.fn(),
    updateGreet: vi.fn(),
    updateGreetDefaultResource: vi.fn(),
    addGreetDefaultResource: vi.fn(),
    updateReplay: vi.fn(),
    updatePeriodicDelivery: vi.fn(),
    updateHumanize: vi.fn(),
    updateNotification: vi.fn(),
    updateLlm: vi.fn(),
    persistLlm: vi.fn().mockResolvedValue(true),
    persistConfig: vi.fn().mockResolvedValue(true),
    updateLlmEnabled: vi.fn(),
    onSwitchToAdvanced: vi.fn(),
    ...overrides,
  };
}

describe("BasicSettingsView", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockResolvedValue({ success: true, data: [], error: null });
  });

  it("shows dry_run safeguard banner with 1-click disable when dry_run is enabled", async () => {
    const updateReplay = vi.fn();
    const dryRunConfig = createBasicConfig();
    dryRunConfig.replay_config.dry_run = true;

    const { rerender } = render(
      <BasicSettingsView
        {...createProps({ config: dryRunConfig, updateReplay })}
      />,
    );

    await waitFor(() =>
      expect(screen.getByText("演练模式已开启 · 仅记录不实际发送")).toBeInTheDocument(),
    );

    fireEvent.click(screen.getByRole("button", { name: "关闭演练模式" }));
    expect(updateReplay).toHaveBeenCalledWith({ dry_run: false });

    const liveConfig = createBasicConfig();
    liveConfig.replay_config.dry_run = false;
    rerender(
      <BasicSettingsView
        {...createProps({ config: liveConfig, updateReplay })}
      />,
    );
    expect(screen.queryByText("演练模式已开启 · 仅记录不实际发送")).not.toBeInTheDocument();
  });

  it("exposes interview reminder and daily digest switches with clean defaults and updates", async () => {
    const updateNotification = vi.fn();
    render(<BasicSettingsView {...createProps({ updateNotification })} />);

    const reminderSwitch = await screen.findByRole("switch", { name: "面试前提醒" });
    const digestSwitch = screen.getByRole("switch", { name: "每日求职日报" });

    expect(reminderSwitch).toBeChecked();
    expect(digestSwitch).not.toBeChecked();

    fireEvent.click(reminderSwitch);
    expect(updateNotification).toHaveBeenCalledWith({ enable_interview_reminder: false });

    fireEvent.click(digestSwitch);
    expect(updateNotification).toHaveBeenCalledWith({ enable_daily_digest: true });
  });

  it("applies safety preset patches in one click", async () => {
    const updatePeriodicDelivery = vi.fn();
    const updateHumanize = vi.fn();
    const updateJobFilter = vi.fn();

    render(
      <BasicSettingsView
        {...createProps({ updatePeriodicDelivery, updateHumanize, updateJobFilter })}
      />,
    );

    fireEvent.click(await screen.findByRole("button", { name: /保守防封/ }));
    expect(updatePeriodicDelivery).toHaveBeenCalledWith(
      expect.objectContaining({ max_greets_per_day: 20, max_greets_per_round: 15 }),
    );
    expect(updateHumanize).toHaveBeenCalledWith(
      expect.objectContaining({ enabled: true, intensity: "cautious" }),
    );
    expect(updateJobFilter).toHaveBeenCalledWith({ max_greets_per_company: 2 });
  });
});
