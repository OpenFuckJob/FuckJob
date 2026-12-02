import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);

import { invoke } from "@tauri-apps/api/core";
import { BasicSettingsView, type BasicSettingsViewProps } from "./BasicSettingsView";
import NotificationSection from "./NotificationSection";
import { DataManagementPanel } from "./DataManagementPanel";
import { useAppConfig } from "@/hooks/useAppConfig";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import {
  DEFAULT_NOTIFICATION_CONFIG,
  getNotificationConfig,
  type AppRuntimeConfig,
  type NotificationConfig,
} from "@/types/app-config";
import type { CommandResult } from "@/types/command";
import type { ExportManifest } from "@/types/data-management";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.restoreAllMocks();
});

function createBasicConfig(overrides: Partial<AppRuntimeConfig> = {}): AppRuntimeConfig {
  return {
    ...createDefaultAppConfig(),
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
    setupBackend();
  });

  it("T1-CF21-04 & T2-CF21-01: shows dry_run safeguard banner with 1-click disable and persists when wired", async () => {
    const backend = setupBackend({
      config: createBasicConfig({
        replay_config: {
          ...createDefaultAppConfig().replay_config,
          dry_run: true,
          enable_llm: true,
        },
      }),
    });

    function StatefulDryRunHarness() {
      const { config, save, updateConfig } = useAppConfig();
      if (!config) return null;
      return (
        <BasicSettingsView
          {...createProps({
            config,
            updateReplay: (patch) => {
              const next = {
                ...config,
                replay_config: { ...config.replay_config, ...patch },
              };
              updateConfig(() => next);
              void save(next);
            },
          })}
        />
      );
    }

    render(<StatefulDryRunHarness />);

    await waitFor(() =>
      expect(screen.getByText("演练模式已开启 · 仅记录不实际发送")).toBeInTheDocument(),
    );

    fireEvent.click(screen.getByRole("button", { name: "关闭演练模式" }));

    await waitFor(() =>
      expect(screen.queryByText("演练模式已开启 · 仅记录不实际发送")).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(backend.commandCalls("save_app_config")).toHaveLength(1));
    expect(backend.state.config.replay_config.dry_run).toBe(false);
  });

  it("T1-CF21-03: exposes interview reminder and daily digest switches with clean defaults and updates", async () => {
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

  it("T1-CF21-01: applies 保守防封 then 积极投递 safety preset patches in one click", async () => {
    const updatePeriodicDelivery = vi.fn();
    const updateHumanize = vi.fn();
    const updateJobFilter = vi.fn();

    render(
      <BasicSettingsView
        {...createProps({ updatePeriodicDelivery, updateHumanize, updateJobFilter })}
      />,
    );

    fireEvent.click(await screen.findByRole("button", { name: /保守防封/ }));
    expect(updatePeriodicDelivery).toHaveBeenLastCalledWith(
      expect.objectContaining({ max_greets_per_day: 20, max_greets_per_round: 15 }),
    );
    expect(updateHumanize).toHaveBeenLastCalledWith(
      expect.objectContaining({ enabled: true, intensity: "cautious" }),
    );
    expect(updateJobFilter).toHaveBeenLastCalledWith({ max_greets_per_company: 2 });

    fireEvent.click(screen.getByRole("button", { name: /积极投递/ }));
    expect(updatePeriodicDelivery).toHaveBeenLastCalledWith(
      expect.objectContaining({
        max_greets_per_day: 70,
        max_greets_per_round: 35,
        window_enabled: false,
      }),
    );
    expect(updateHumanize).toHaveBeenLastCalledWith(
      expect.objectContaining({ enabled: true, intensity: "light" }),
    );
    expect(updateJobFilter).toHaveBeenLastCalledWith({ max_greets_per_company: 3 });
  });

  it("T2-CF21-03: defaults reminder=true and digest=false when legacy config has undefined notification_config", async () => {
    const legacyConfig = createBasicConfig();
    delete legacyConfig.notification_config;

    render(<BasicSettingsView {...createProps({ config: legacyConfig })} />);

    const reminderSwitch = await screen.findByRole("switch", { name: "面试前提醒" });
    const digestSwitch = screen.getByRole("switch", { name: "每日求职日报" });

    expect(reminderSwitch).toBeChecked();
    expect(digestSwitch).not.toBeChecked();
  });

  it("T2-CF21-04: shows inline LLM setup notice when switching greet mode to AI 定制开场白 without llm_config", async () => {
    function StatefulGreetHarness() {
      const [cfg, setCfg] = useState(() => createBasicConfig({ llm_config: null }));
      return (
        <BasicSettingsView
          {...createProps({
            config: cfg,
            updateGreet: (patch) =>
              setCfg((prev) => ({ ...prev, greet_config: { ...prev.greet_config, ...patch } })),
          })}
        />
      );
    }

    render(<StatefulGreetHarness />);

    fireEvent.click(await screen.findByText("AI 定制开场白"));

    expect(await screen.findByText("需先在下方「AI 模型」完成配置")).toBeInTheDocument();
  });

  it("T3-10: keeps BasicSettingsView and NotificationSection synchronized via AppRuntimeConfig and triggers send_daily_digest_now", async () => {
    const backend = setupBackend({
      jobs: [
        {
          id: "boss:1",
          platform: "boss",
          title: "架构师",
          company_name: "星河",
          detail: "",
          salary: "40K",
          location: "北京",
          is_reply: true,
          is_send_resume: true,
          created_at: "2026-12-02 10:00:00",
          resume_sent_at: "2026-12-02 10:00:00",
          updated_at: "2026-12-02 10:00:00",
          communication_status: "replied",
        },
      ],
    });

    function SyncedViewsHarness() {
      const [cfg, setCfg] = useState(() => createBasicConfig());
      const updateNotification = (patch: Partial<NotificationConfig>) =>
        setCfg((prev) => ({
          ...prev,
          notification_config: { ...getNotificationConfig(prev), ...patch },
        }));

      return (
        <>
          <BasicSettingsView {...createProps({ config: cfg, updateNotification })} />
          <NotificationSection
            config={getNotificationConfig(cfg)}
            onChange={updateNotification}
          />
        </>
      );
    }

    render(<SyncedViewsHarness />);

    const reminderSwitches = await screen.findAllByRole("switch", { name: "面试前提醒" });
    const digestSwitches = screen.getAllByRole("switch", { name: "每日求职日报" });
    expect(reminderSwitches).toHaveLength(2);
    expect(digestSwitches).toHaveLength(2);

    // Toggle in BasicSettingsView (first switch) -> NotificationSection (second switch) updates synchronously
    fireEvent.click(reminderSwitches[0]);
    expect(reminderSwitches[1]).not.toBeChecked();

    fireEvent.click(digestSwitches[0]);
    expect(digestSwitches[1]).toBeChecked();

    // Trigger immediate digest from NotificationSection
    fireEvent.click(screen.getByRole("button", { name: /立即发送日报/ }));
    await waitFor(() => expect(backend.commandCalls("send_daily_digest_now")).toHaveLength(1));
    expect(await screen.findByText("日报已发送")).toBeInTheDocument();
    expect(screen.getByText("今日已记录 1 个岗位 · 收到回复 1 条")).toBeInTheDocument();
  });

  it("T3-27: reflects restored dry_run and reminder/digest toggles in BasicSettingsView after .fjbackup config import", async () => {
    const exportedConfig = createBasicConfig({
      replay_config: {
        ...createDefaultAppConfig().replay_config,
        dry_run: false,
      },
      notification_config: {
        ...DEFAULT_NOTIFICATION_CONFIG,
        enable_interview_reminder: true,
        enable_daily_digest: true,
      },
    });

    // Local workspace starts with opposite settings (dry_run: true, reminder: false, digest: false)
    const initialLocalConfig = createBasicConfig({
      replay_config: {
        ...createDefaultAppConfig().replay_config,
        dry_run: true,
      },
      notification_config: {
        ...DEFAULT_NOTIFICATION_CONFIG,
        enable_interview_reminder: false,
        enable_daily_digest: false,
      },
    });

    const backend = setupBackend({
      config: exportedConfig,
      nextSavePath: "/tmp/t3-27.fjbackup",
      nextOpenPath: "/tmp/t3-27.fjbackup",
    });

    // Export .fjbackup using backend IPC
    const exportRes = await invoke<CommandResult<ExportManifest>>("export_data_bundle", {
      path: "/tmp/t3-27.fjbackup",
      includeConfig: true,
    });
    expect(exportRes.success).toBe(true);

    // Reset local config to opposite state
    backend.state.config = structuredClone(initialLocalConfig);

    function MigrationHarness() {
      const { config, load } = useAppConfig();
      if (!config) return null;
      return (
        <>
          <DataManagementPanel onConfigImported={load} />
          <BasicSettingsView {...createProps({ config })} />
        </>
      );
    }

    render(<MigrationHarness />);

    // Initially shows dry_run warning and unchecked reminder/digest
    expect(await screen.findByText("演练模式已开启 · 仅记录不实际发送")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "面试前提醒" })).not.toBeChecked();
    expect(screen.getByRole("switch", { name: "每日求职日报" })).not.toBeChecked();

    // Import .fjbackup with config restoration
    fireEvent.click(screen.getByRole("button", { name: /选择备份文件/ }));
    await waitFor(() => expect(backend.commandCalls("inspect_data_bundle")).toHaveLength(1));
    await screen.findByText("导入备份确认");
    fireEvent.click(screen.getByRole("button", { name: /确认导入/ }));

    // BasicSettingsView reflects exact restored dry_run=false, reminder=true, digest=true
    await waitFor(() =>
      expect(screen.queryByText("演练模式已开启 · 仅记录不实际发送")).not.toBeInTheDocument(),
    );
    expect(screen.getByRole("switch", { name: "面试前提醒" })).toBeChecked();
    expect(screen.getByRole("switch", { name: "每日求职日报" })).toBeChecked();
  });
});
