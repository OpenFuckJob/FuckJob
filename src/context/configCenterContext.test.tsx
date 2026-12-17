import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);

import { createDefaultAppConfig } from "@/test/fakeTauriBackend";
import {
  ConfigCenterProvider,
  resolveConfigCenterProps,
  type ConfigCenterContextValue,
} from "./configCenterContext";
import { ConfigPage } from "@/view/config";

afterEach(() => {
  Modal.destroyAll();
  cleanup();
});

function createContextValue(
  overrides: Partial<ConfigCenterContextValue> = {},
): ConfigCenterContextValue {
  const config = createDefaultAppConfig();
  return {
    state: {
      config,
      status: "idle",
      message: "",
      dirty: false,
    },
    navigation: {
      initialGroup: "browser",
      initialMode: "advanced",
      onOpenLlmConfig: vi.fn(),
    },
    profiles: {
      activeProfileId: config.default_job_profile_id || "default",
      onSelectProfile: vi.fn(),
      onCreateProfile: vi.fn(),
      onDuplicateProfile: vi.fn(),
      onUpdateProfileMeta: vi.fn(),
      onSetDefaultProfile: vi.fn(),
      onArchiveProfile: vi.fn(),
      onDeleteProfile: vi.fn(),
    },
    llm: {
      updateLlm: vi.fn(),
      persistLlm: vi.fn().mockResolvedValue(true),
      updateLlmEnabled: vi.fn(),
      updateLlmFallbacks: vi.fn(),
      updateLlmRetryConfig: vi.fn(),
      persistConfig: vi.fn().mockResolvedValue(true),
    },
    filters: {
      updateJobFilter: vi.fn(),
      updateGlobalCompanyBlacklist: vi.fn(),
      importRulePack: () => ({ ok: true, message: "ok" }),
      updatePlatformFilter: vi.fn(),
      updateRule: vi.fn(),
      addRule: vi.fn(),
      addRules: vi.fn(),
      removeRule: vi.fn(),
    },
    messaging: {
      updateGreet: vi.fn(),
      updateGreetDefaultResource: vi.fn(),
      addGreetDefaultResource: vi.fn(),
      moveGreetDefaultResource: vi.fn(),
      removeGreetDefaultResource: vi.fn(),
      updateReplay: vi.fn(),
      updateReplyTemplate: vi.fn(),
      addReplyTemplate: vi.fn(),
      removeReplyTemplate: vi.fn(),
      updateReplyResource: vi.fn(),
      addReplyResource: vi.fn(),
      removeReplyResource: vi.fn(),
    },
    runtime: {
      updateAnalysis: vi.fn(),
      updatePolling: vi.fn(),
      updatePeriodicDelivery: vi.fn(),
      updateHumanize: vi.fn(),
      updateNotification: vi.fn(),
      updateBrowser: vi.fn(),
      updateResume: vi.fn(),
    },
    io: {
      importConfig: vi.fn().mockResolvedValue(undefined),
      exportConfig: vi.fn().mockResolvedValue(undefined),
    },
    ...overrides,
  };
}

describe("configCenterContext", () => {
  it("resolves structured context groups and allows direct prop overrides", () => {
    const ctx = createContextValue();
    const resolved = resolveConfigCenterProps(ctx, { initialGroup: "llm" });
    expect(resolved.config).toBe(ctx.state.config);
    expect(resolved.initialGroup).toBe("llm");
    expect(resolved.initialMode).toBe("advanced");
    expect(resolved.updateBrowser).toBe(ctx.runtime.updateBrowser);
    expect(resolved.onSelectProfile).toBe(ctx.profiles.onSelectProfile);
  });

  it("throws a clear error if neither provider nor direct config props are supplied", () => {
    expect(() => resolveConfigCenterProps(null, {})).toThrow(
      /ConfigCenterProvider/,
    );
  });

  it("renders ConfigPage cleanly via ConfigCenterProvider with zero direct props", () => {
    const ctx = createContextValue({
      navigation: {
        initialGroup: "browser",
        initialMode: "advanced",
        onOpenLlmConfig: vi.fn(),
      },
    });
    render(
      <ConfigCenterProvider value={ctx}>
        <ConfigPage />
      </ConfigCenterProvider>,
    );
    expect(screen.getByText("配置已自动保存")).toBeInTheDocument();
    expect(screen.getByText("返回基础设置")).toBeInTheDocument();
  });
});
