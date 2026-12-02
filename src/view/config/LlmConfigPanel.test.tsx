import { useEffect, useState } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LlmConfig, LlmProviderEntry, LlmRetryConfig } from "@/types/app-config";
import {
  DEFAULT_LLM_REQUEST_TIMEOUT_SECONDS,
  MAX_NETWORK_RETRY_ATTEMPTS,
  MAX_LLM_REQUEST_TIMEOUT_SECONDS,
  MAX_RETRY_BASE_DELAY_MS,
  MIN_LLM_REQUEST_TIMEOUT_SECONDS,
  MIN_RETRY_BASE_DELAY_MS,
  PRIMARY_LLM_ENTRY_ID,
} from "@/types/app-config";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);

import { useAppConfig } from "@/hooks/useAppConfig";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import {
  LLM_PRESETS,
  LlmConfigPanel,
  clampRetryAttempts,
  clampRetryBaseDelay,
  clampRequestTimeout,
  createFallbackEntry,
  createLlmEntryId,
  isValidLlmConfig,
  moveFallback,
  promoteFallbackToPrimary,
} from "./LlmConfigPanel";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

describe("LLM presets", () => {
  it("keeps supported provider endpoints and key expectations deterministic", () => {
    expect(LLM_PRESETS).toEqual({
      anthropic: { label: "Anthropic", baseUrl: "https://api.anthropic.com", requiresKey: true },
      deepseek: { label: "DeepSeek", baseUrl: "https://api.deepseek.com", requiresKey: true },
      openai: { label: "OpenAI · Completions", baseUrl: "https://api.openai.com/v1", requiresKey: true },
      openai_responses: { label: "OpenAI · Responses", baseUrl: "https://api.openai.com/v1", requiresKey: true },
      minimax: { label: "MiniMax", baseUrl: "https://api.minimax.io/v1", requiresKey: true },
      moonshot: { label: "Moonshot", baseUrl: "https://api.moonshot.ai/v1", requiresKey: true },
      ollama: { label: "Ollama", baseUrl: "http://127.0.0.1:11434", requiresKey: false },
      openrouter: { label: "OpenRouter", baseUrl: "https://openrouter.ai/api/v1", requiresKey: true },
      xiaomi_mimo: { label: "Xiaomi MiMo", baseUrl: "https://api.xiaomimimo.com/v1", requiresKey: true },
      zai: { label: "Z.ai", baseUrl: "https://api.z.ai/api/paas/v4", requiresKey: true },
    });
  });
});

describe("LLM config validation", () => {
  const openAiConfig = {
    provider: "openai" as const,
    base_url: "https://llm.example.test/v1",
    model: "custom-model",
    insecure: false,
  };

  it("accepts a service address and model without advanced parameters", () => {
    expect(isValidLlmConfig(openAiConfig)).toBe(true);
  });

  it("rejects blank service addresses or model names", () => {
    expect(isValidLlmConfig({ ...openAiConfig, base_url: "  " })).toBe(false);
    expect(isValidLlmConfig({ ...openAiConfig, model: "  " })).toBe(false);
    expect(isValidLlmConfig(null)).toBe(false);
  });
});

describe("降级链条目标识", () => {
  it("生成的标识非空、不等于主用保留标识，且只含 Rust 侧允许的字符", () => {
    for (let i = 0; i < 20; i += 1) {
      const id = createLlmEntryId();
      expect(id).not.toBe("");
      expect(id).not.toBe(PRIMARY_LLM_ENTRY_ID);
      expect(id).toMatch(/^[A-Za-z0-9_-]+$/);
    }
  });

  it("randomUUID 不可用时仍生成合法标识", () => {
    const original = globalThis.crypto.randomUUID;
    Object.defineProperty(globalThis.crypto, "randomUUID", { value: undefined, configurable: true });
    try {
      const id = createLlmEntryId();
      expect(id).toMatch(/^[A-Za-z0-9_-]+$/);
      expect(id).not.toBe(PRIMARY_LLM_ENTRY_ID);
    } finally {
      Object.defineProperty(globalThis.crypto, "randomUUID", { value: original, configurable: true });
    }
  });

  it("新建备用服务带上预设地址且默认启用", () => {
    const entry = createFallbackEntry("deepseek");
    expect(entry.base_url).toBe(LLM_PRESETS.deepseek.baseUrl);
    expect(entry.model).toBe("");
    expect(entry.enabled).toBe(true);
    expect(entry.label).toBeNull();
  });
});

describe("降级链排序", () => {
  const entries = ["a", "b", "c"].map((id) => ({ ...createFallbackEntry("openai"), id }));

  it("上移与下移只调整数组顺序，标识保持不变", () => {
    expect(moveFallback(entries, 2, 1).map((entry) => entry.id)).toEqual(["a", "c", "b"]);
    expect(moveFallback(entries, 0, 1).map((entry) => entry.id)).toEqual(["b", "a", "c"]);
  });

  it("越界移动返回原数组", () => {
    expect(moveFallback(entries, 0, -1)).toBe(entries);
    expect(moveFallback(entries, 2, 3)).toBe(entries);
    expect(moveFallback(entries, 1, 1)).toBe(entries);
  });
});

describe("设为主用", () => {
  const primary: LlmConfig = { provider: "openai", base_url: "https://primary.test/v1", model: "primary-model", insecure: false };
  const fallbacks: LlmProviderEntry[] = [
    { id: "backup-a", label: "备用甲", provider: "deepseek", base_url: "https://a.test", model: "model-a", insecure: false, enabled: true },
    { id: "backup-b", label: null, provider: "moonshot", base_url: "https://b.test", model: "model-b", insecure: false, enabled: false },
  ];

  it("主用槽位与被提升的备用槽位对调内容，标识随槽位保持不变", () => {
    const result = promoteFallbackToPrimary(primary, fallbacks, 0);

    expect(result?.primary).toEqual({ provider: "deepseek", base_url: "https://a.test", model: "model-a", insecure: false });
    expect(result?.fallbacks[0]).toEqual({
      id: "backup-a",
      label: null,
      provider: "openai",
      base_url: "https://primary.test/v1",
      model: "primary-model",
      insecure: false,
      enabled: true,
    });
    // 密钥由后端按这两个标识一并对调，因此被降级的服务沿用原标识即可，
    // 既不会读到别人的密钥，也不需要用户重新填写
    expect(result?.swappedId).toBe("backup-a");
    expect(result?.fallbacks[1]).toBe(fallbacks[1]);
  });

  it("未被选中的备用服务不受影响", () => {
    const result = promoteFallbackToPrimary(primary, fallbacks, 1);

    expect(result?.swappedId).toBe("backup-b");
    expect(result?.fallbacks[0]).toBe(fallbacks[0]);
    expect(result?.fallbacks[1].model).toBe("primary-model");
  });

  it("索引越界时不做任何交换", () => {
    expect(promoteFallbackToPrimary(primary, fallbacks, 5)).toBeNull();
  });
});

describe("重试策略取值区间", () => {
  it("重试次数被限制在 0 到 5", () => {
    expect(clampRetryAttempts(-3)).toBe(0);
    expect(clampRetryAttempts(99)).toBe(5);
    expect(clampRetryAttempts(null)).toBe(0);
    expect(clampRetryAttempts(3)).toBe(3);
  });

  it("首次重试等待被限制在 100 到 10000 毫秒", () => {
    expect(clampRetryBaseDelay(1)).toBe(100);
    expect(clampRetryBaseDelay(999999)).toBe(10000);
    expect(clampRetryBaseDelay(null)).toBe(100);
    expect(clampRetryBaseDelay(750)).toBe(750);
  });

  it("模型请求超时被限制在 1 到 600 秒", () => {
    expect(clampRequestTimeout(0)).toBe(MIN_LLM_REQUEST_TIMEOUT_SECONDS);
    expect(clampRequestTimeout(999999)).toBe(MAX_LLM_REQUEST_TIMEOUT_SECONDS);
    expect(clampRequestTimeout(null)).toBe(DEFAULT_LLM_REQUEST_TIMEOUT_SECONDS);
    expect(clampRequestTimeout(240)).toBe(240);
  });
});

const primaryConfig: LlmConfig = {
  provider: "openai",
  base_url: "https://api.openai.com/v1",
  model: "gpt-test",
  insecure: false,
};

function Harness({
  initialConfig = primaryConfig,
  initialFallbacks = [],
  onFallbacks,
  onRetry,
  onPersistAll,
  dirty,
}: {
  initialConfig?: LlmConfig | null;
  initialFallbacks?: LlmProviderEntry[];
  onFallbacks?: (next: LlmProviderEntry[]) => void;
  onRetry?: (next: LlmRetryConfig) => void;
  onPersistAll?: () => Promise<boolean>;
  dirty?: boolean;
}) {
  const [config, setConfig] = useState<LlmConfig | null>(initialConfig);
  const [enabled, setEnabled] = useState(true);
  const [fallbacks, setFallbacks] = useState<LlmProviderEntry[]>(initialFallbacks);
  const [retry, setRetry] = useState<LlmRetryConfig>({
    network_retry_attempts: 2,
    retry_base_delay_ms: 500,
    request_timeout_seconds: DEFAULT_LLM_REQUEST_TIMEOUT_SECONDS,
  });
  return (
    <LlmConfigPanel
      config={config}
      enabled={enabled}
      onChange={setConfig}
      onEnabledChange={setEnabled}
      fallbacks={fallbacks}
      onFallbacksChange={(next) => {
        onFallbacks?.(next);
        setFallbacks(next);
      }}
      retryConfig={retry}
      onRetryConfigChange={(next) => {
        onRetry?.(next);
        setRetry(next);
      }}
      dirty={dirty}
      onPersistAll={onPersistAll}
    />
  );
}

const fallbackEntry = (id: string, model: string): LlmProviderEntry => ({
  id,
  label: null,
  provider: "deepseek",
  base_url: "https://api.deepseek.com",
  model,
  insecure: false,
  enabled: true,
});

describe("LlmConfigPanel 降级链界面", () => {
  let backend: FakeTauriBackend;

  beforeEach(() => {
    backend = setupBackend();
  });

  afterEach(() => {
    Modal.destroyAll();
    antdMessage.destroy();
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("只有主用服务时不渲染多余的降级链 UI，只留说明和新增入口", async () => {
    render(<Harness />);

    expect(await screen.findByRole("button", { name: /添加备用服务/ })).toBeInTheDocument();
    expect(screen.getByText("模型服务 · 1")).toBeInTheDocument();
    expect(screen.queryByText("备用 1")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "设为主用" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "上移备用 1" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "下移备用 1" })).not.toBeInTheDocument();
    // 参考表单始终明确标出主用服务，且降级链中的第一行同步显示主用状态。
    expect(screen.getAllByText("主用").length).toBeGreaterThan(0);
  });

  it("首次获取模型时先保存当前输入的 API Key，再请求模型列表", async () => {
    backend.state.availableModelsByProvider.openai = ["gpt-first"];

    render(<Harness initialConfig={{ ...primaryConfig, model: "" }} />);
    fireEvent.change(await screen.findByLabelText("primary API Key"), { target: { value: "secret-key" } });
    fireEvent.click(screen.getByRole("button", { name: "刷新primary模型列表" }));

    await waitFor(() => expect(screen.getByLabelText("primary 模型")).toHaveValue("gpt-first"));
    const commands = backend.callLog.map((entry) => entry.command);
    expect(commands.indexOf("set_llm_api_key")).toBeGreaterThanOrEqual(0);
    expect(commands.indexOf("list_llm_models")).toBeGreaterThan(commands.indexOf("set_llm_api_key"));
    expect(backend.commandCalls("set_llm_api_key")[0].args).toEqual({ apiKey: "secret-key" });
    expect(backend.commandCalls("list_llm_models")[0].args).toEqual({
      provider: "openai",
      baseUrl: "https://api.openai.com/v1",
      insecure: false,
    });
  });

  it("验证连接时若输入框有未保存的 API Key，先落盘凭据再发起测试", async () => {
    render(<Harness />);
    fireEvent.change(await screen.findByLabelText("primary API Key"), { target: { value: "fresh-key" } });
    fireEvent.click(screen.getByRole("button", { name: "验证连接" }));

    await waitFor(() =>
      expect(backend.commandCalls("test_llm_connection")).toHaveLength(1),
    );
    const commands = backend.callLog.map((entry) => entry.command);
    expect(commands.indexOf("set_llm_api_key")).toBeGreaterThanOrEqual(0);
    expect(commands.indexOf("test_llm_connection")).toBeGreaterThan(
      commands.indexOf("set_llm_api_key"),
    );
    expect(backend.commandCalls("set_llm_api_key")[0].args).toEqual({ apiKey: "fresh-key" });
  });

  it("编辑模型名不触发任何模型列表请求", async () => {
    render(<Harness initialConfig={{ ...primaryConfig, model: "" }} />);

    const model = await screen.findByLabelText("primary 模型");
    // 展开下拉、逐字输入，都不该打网络：模型名以手动输入为准，列表只由按钮拉取
    fireEvent.mouseDown(model);
    fireEvent.focus(model);
    for (const value of ["m", "my", "my-own-model"]) {
      fireEvent.change(model, { target: { value } });
    }

    expect(model).toHaveValue("my-own-model");
    expect(backend.commandCalls("list_llm_models")).toHaveLength(0);
    expect(screen.queryByText(/请先填写 API Key/)).not.toBeInTheDocument();
  });

  it("尚未保存的备用服务按界面草稿取模型列表，不再要求先保存配置", async () => {
    backend.state.credentials = {
      [PRIMARY_LLM_ENTRY_ID]: { configured: true, source: "keychain" },
      "backup-a": { configured: true, source: "keychain" },
    };
    backend.state.availableModelsByProvider.deepseek = ["deepseek-chat"];

    // dirty 表示整份配置还没落盘：备用服务模型名为空时它根本保存不了，
    // 这正是「取模型要先保存、保存要先有模型」死锁发生的场景
    render(<Harness dirty initialFallbacks={[fallbackEntry("backup-a", "")]} />);

    // 「备用 1」同时出现在折叠面板标题和无障碍标注里，点标题所在的 header 展开
    const [title] = await screen.findAllByText("备用 1");
    fireEvent.click(title.closest(".ant-collapse-header") as HTMLElement);
    fireEvent.click(await screen.findByRole("button", { name: "刷新backup-a模型列表" }));

    await waitFor(() => expect(screen.getByLabelText("backup-a 模型")).toHaveValue("deepseek-chat"));
    expect(backend.commandCalls("list_llm_models_for")[0].args).toEqual({
      entryId: "backup-a",
      provider: "deepseek",
      baseUrl: "https://api.deepseek.com",
      insecure: false,
    });
  }, 30_000);

  it("停用只切换状态，不清除主用配置", async () => {
    render(<Harness />);

    expect(await screen.findByLabelText("大模型启用开关")).toBeChecked();
    fireEvent.click(screen.getByLabelText("大模型启用开关"));
    expect(screen.getByText("已停用")).toBeInTheDocument();
    expect(screen.getByText("配置已保留，启用大模型后展开编辑。")).toBeInTheDocument();
    expect(screen.queryByLabelText("primary 模型")).not.toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("大模型启用开关"));
    expect(screen.getByLabelText("primary 模型")).toHaveValue("gpt-test");
  });

  it("can abandon the whole model draft without clearing saved credentials", async () => {
    const onFallbacks = vi.fn();
    const confirm = vi.spyOn(Modal, "confirm").mockReturnValue({ destroy: vi.fn(), update: vi.fn() });
    render(<Harness onFallbacks={onFallbacks} initialFallbacks={[fallbackEntry("backup-a", "model-a")]} />);

    fireEvent.click(await screen.findByRole("button", { name: "移除配置" }));
    const options = confirm.mock.calls[0]?.[0];
    expect(options?.content).toContain("1 个备用服务");
    expect(options?.content).toContain("API Key 仍保留");
    await act(async () => {
      await options?.onOk?.();
    });

    expect(onFallbacks).toHaveBeenLastCalledWith([]);
    expect(screen.getByText("选择服务后开始配置")).toBeInTheDocument();
    expect(backend.commandCalls("clear_llm_api_key")).toHaveLength(0);
    expect(backend.commandCalls("clear_llm_api_key_for")).toHaveLength(0);
    confirm.mockRestore();
  });

  it("blocks credential swapping while any retained service is incomplete", async () => {
    const confirm = vi.spyOn(Modal, "confirm").mockReturnValue({ destroy: vi.fn(), update: vi.fn() });
    render(<Harness initialFallbacks={[fallbackEntry("backup-a", "model-a"), fallbackEntry("backup-b", "")]} />);

    const [promote] = await screen.findAllByRole("button", { name: "设为主用" });
    fireEvent.click(promote);
    const options = confirm.mock.calls[0]?.[0];
    await act(async () => {
      await options?.onOk?.();
    });

    expect(backend.commandCalls("swap_llm_credentials")).toHaveLength(0);
    confirm.mockRestore();
  });

  it("removes a fallback draft without deleting its saved credential", async () => {
    const onFallbacks = vi.fn();
    const confirm = vi.spyOn(Modal, "confirm").mockReturnValue({ destroy: vi.fn(), update: vi.fn() });
    render(<Harness onFallbacks={onFallbacks} initialFallbacks={[fallbackEntry("backup-a", "model-a")]} />);

    fireEvent.click(await screen.findByRole("button", { name: "删除备用 1" }));
    const options = confirm.mock.calls[0]?.[0];
    expect(options?.content).toContain("API Key 仍保留");
    await act(async () => {
      await options?.onOk?.();
    });

    expect(onFallbacks).toHaveBeenLastCalledWith([]);
    expect(backend.commandCalls("clear_llm_api_key_for")).toHaveLength(0);
    confirm.mockRestore();
  });

  it("persists a valid dirty chain before swapping credentials", async () => {
    const onPersistAll = vi.fn().mockResolvedValue(false);
    const confirm = vi.spyOn(Modal, "confirm").mockReturnValue({ destroy: vi.fn(), update: vi.fn() });
    render(<Harness dirty onPersistAll={onPersistAll} initialFallbacks={[fallbackEntry("backup-a", "model-a")]} />);

    fireEvent.click(await screen.findByRole("button", { name: "设为主用" }));
    const options = confirm.mock.calls[0]?.[0];
    await act(async () => {
      await options?.onOk?.();
    });

    expect(onPersistAll).toHaveBeenCalledTimes(1);
    expect(backend.commandCalls("swap_llm_credentials")).toHaveLength(0);
    confirm.mockRestore();
  });

  it("新增备用服务后列表出现新条目，其标识非空且不等于 primary", async () => {
    const onFallbacks = vi.fn();
    render(<Harness onFallbacks={onFallbacks} />);

    fireEvent.click(await screen.findByRole("button", { name: /添加备用服务/ }));

    // 「备用 1」同时出现在折叠面板标题的 Tag 和未填写完整的提示里，用 AllBy 查询
    await waitFor(() => expect(screen.getAllByText("备用 1").length).toBeGreaterThan(0));
    expect(onFallbacks).toHaveBeenCalledTimes(1);
    const [created] = onFallbacks.mock.calls[0][0] as LlmProviderEntry[];
    expect(created.id).toBeTruthy();
    expect(created.id).not.toBe(PRIMARY_LLM_ENTRY_ID);
    expect(created.id).toMatch(/^[A-Za-z0-9_-]+$/);
    expect(screen.getByRole("button", { name: "设为主用" })).toBeInTheDocument();
  });

  it("备用服务之间上移下移后数组顺序正确变化", async () => {
    const onFallbacks = vi.fn();
    render(
      <Harness
        onFallbacks={onFallbacks}
        initialFallbacks={[fallbackEntry("backup-a", "model-a"), fallbackEntry("backup-b", "model-b"), fallbackEntry("backup-c", "model-c")]}
      />,
    );

    fireEvent.click(await screen.findByRole("button", { name: "下移备用 1" }));
    expect((onFallbacks.mock.calls[0][0] as LlmProviderEntry[]).map((entry) => entry.id)).toEqual(["backup-b", "backup-a", "backup-c"]);

    fireEvent.click(screen.getByRole("button", { name: "上移备用 3" }));
    expect((onFallbacks.mock.calls[1][0] as LlmProviderEntry[]).map((entry) => entry.id)).toEqual(["backup-b", "backup-c", "backup-a"]);

    // 界面顺序同步更新：第 1 位是 model-b
    const first = screen.getByText("备用 1").closest(".ant-collapse-header");
    expect(within(first as HTMLElement).getByText("model-b")).toBeInTheDocument();
  });

  it("第一项禁用上移、最后一项禁用下移", async () => {
    render(<Harness initialFallbacks={[fallbackEntry("backup-a", "model-a"), fallbackEntry("backup-b", "model-b")]} />);

    expect(await screen.findByRole("button", { name: "上移备用 1" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "下移备用 1" })).not.toBeDisabled();
    expect(screen.getByRole("button", { name: "上移备用 2" })).not.toBeDisabled();
    expect(screen.getByRole("button", { name: "下移备用 2" })).toBeDisabled();
  });

  it("主用模型名为空时仍保留草稿编辑区并提示补全后才会生效", async () => {
    render(<Harness initialConfig={{ ...primaryConfig, model: "" }} />);

    expect(await screen.findByLabelText(`${PRIMARY_LLM_ENTRY_ID} 服务地址`)).toBeInTheDocument();
    expect(screen.getByLabelText(`${PRIMARY_LLM_ENTRY_ID} 模型`)).toBeInTheDocument();
    expect(screen.getByLabelText(`${PRIMARY_LLM_ENTRY_ID} API Key`)).toBeInTheDocument();
    expect(screen.getByText("补齐服务地址和模型后，大模型才会启用")).toBeInTheDocument();
    expect(screen.getByText(/补齐前不会触发自动保存/)).toBeInTheDocument();
  });

  it("模型列表自动填入第一个模型后再次展开仍展示完整候选", async () => {
    backend.state.credentials[PRIMARY_LLM_ENTRY_ID] = { configured: true, source: "keychain" };
    backend.state.availableModelsByProvider.deepseek = [
      "deepseek-chat",
      "deepseek-coder",
      "deepseek-reasoner",
    ];
    render(<Harness initialConfig={{ provider: "deepseek", base_url: "https://api.deepseek.com", model: "", insecure: false }} />);

    const modelInput = await screen.findByLabelText(`${PRIMARY_LLM_ENTRY_ID} 模型`);
    fireEvent.click(screen.getByRole("button", { name: "刷新primary模型列表" }));

    await waitFor(() => expect(modelInput).toHaveValue("deepseek-chat"));
    fireEvent.mouseDown(modelInput);

    for (const model of ["deepseek-chat", "deepseek-coder", "deepseek-reasoner"]) {
      expect((await screen.findAllByText(model)).length).toBeGreaterThan(0);
    }
  });

  // 越界取值的夹紧行为由 clampRetryAttempts / clampRetryBaseDelay 的纯函数测试覆盖。
  // 这里只验证控件本身声明了正确的取值边界，并且合法输入能正常回传，
  // 不再往 max=5 的 InputNumber 里塞 99——rc-input-number 会直接拒绝该输入，
  // 连 onChange 都不会触发，测出来的失败与夹紧逻辑无关。
  it("重试表单声明了合法取值边界，并把用户输入回传上层", async () => {
    const onRetry = vi.fn();
    render(<Harness onRetry={onRetry} />);

    const lastCallArg = (mock: typeof onRetry) =>
      mock.mock.calls[mock.mock.calls.length - 1]?.[0];

    const attempts = await screen.findByLabelText("网络故障重试次数（输入数值）");
    expect(attempts).toHaveAttribute("aria-valuemin", "0");
    expect(attempts).toHaveAttribute("aria-valuemax", String(MAX_NETWORK_RETRY_ATTEMPTS));
    fireEvent.change(attempts, { target: { value: "4" } });
    await waitFor(() => expect(onRetry).toHaveBeenCalled());
    expect(lastCallArg(onRetry).network_retry_attempts).toBe(4);

    onRetry.mockClear();
    const delay = screen.getByLabelText("首次重试等待（输入数值）");
    expect(delay).toHaveAttribute("aria-valuemin", String(MIN_RETRY_BASE_DELAY_MS));
    expect(delay).toHaveAttribute("aria-valuemax", String(MAX_RETRY_BASE_DELAY_MS));
    fireEvent.change(delay, { target: { value: "800" } });
    await waitFor(() => expect(onRetry).toHaveBeenCalled());
    expect(lastCallArg(onRetry).retry_base_delay_ms).toBe(800);

    onRetry.mockClear();
    const timeout = screen.getByLabelText("模型请求超时（输入数值）");
    expect(timeout).toHaveAttribute("aria-valuemin", String(MIN_LLM_REQUEST_TIMEOUT_SECONDS));
    expect(timeout).toHaveAttribute("aria-valuemax", String(MAX_LLM_REQUEST_TIMEOUT_SECONDS));
    fireEvent.change(timeout, { target: { value: "240" } });
    await waitFor(() => expect(onRetry).toHaveBeenCalled());
    expect(lastCallArg(onRetry).request_timeout_seconds).toBe(240);
  });

  it("T1-CF22-03: tests connection & fetches models on both primary and fallback entries", async () => {
    backend.state.credentials = {
      [PRIMARY_LLM_ENTRY_ID]: { configured: true, source: "keychain" },
      "backup-a": { configured: true, source: "keychain" },
    };
    backend.state.availableModelsByProvider.openai = ["gpt-4o", "gpt-4o-mini"];
    backend.state.availableModelsByProvider.deepseek = ["deepseek-chat", "deepseek-reasoner"];

    render(<Harness initialFallbacks={[fallbackEntry("backup-a", "deepseek-chat")]} />);

    // Primary: 验证连接 + 获取模型
    fireEvent.click(await screen.findByRole("button", { name: "刷新primary模型列表" }));
    await waitFor(() => expect(backend.commandCalls("list_llm_models")).toHaveLength(1));
    expect((await screen.findAllByText("模型列表已更新")).length).toBeGreaterThanOrEqual(1);
    {
      const btns = screen.getAllByRole("button", { name: "知道了" });
      fireEvent.click(btns[btns.length - 1]);
    }

    const verifyBtns = screen.getAllByRole("button", { name: /验证连接/ });
    fireEvent.click(verifyBtns[0]);
    await waitFor(() => expect(backend.commandCalls("test_llm_connection")).toHaveLength(1));
    expect((await screen.findAllByText("短连接测试成功")).length).toBeGreaterThanOrEqual(1);
    {
      const btns = screen.getAllByRole("button", { name: "知道了" });
      fireEvent.click(btns[btns.length - 1]);
    }

    // Fallback: expand 备用 1 -> 获取模型 (list_llm_models_for) + 验证连接 (test_llm_entry_connection)
    const [title] = screen.getAllByText("备用 1");
    fireEvent.click(title.closest(".ant-collapse-header") as HTMLElement);

    fireEvent.click(await screen.findByRole("button", { name: "刷新backup-a模型列表" }));
    await waitFor(() => expect(backend.commandCalls("list_llm_models_for")).toHaveLength(1));
    expect(backend.commandCalls("list_llm_models_for")[0].args).toEqual({
      entryId: "backup-a",
      provider: "deepseek",
      baseUrl: "https://api.deepseek.com",
      insecure: false,
    });
    expect((await screen.findAllByText("模型列表已更新")).length).toBeGreaterThanOrEqual(1);
    {
      const btns = screen.getAllByRole("button", { name: "知道了" });
      fireEvent.click(btns[btns.length - 1]);
    }

    const allVerifyBtns = screen.getAllByRole("button", { name: /验证连接/ });
    fireEvent.click(allVerifyBtns[1]);
    await waitFor(() =>
      expect(backend.commandCalls("test_llm_entry_connection")).toHaveLength(1),
    );
    expect(backend.commandCalls("test_llm_entry_connection")[0].args).toEqual({
      entryId: "backup-a",
    });
    expect((await screen.findAllByText("短连接测试成功")).length).toBeGreaterThanOrEqual(1);
  });

  it("T2-CF20-04: clearing model blocks debounced save_app_config after 700ms and shows inline validation error", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    backend = setupBackend({
      config: createDefaultAppConfig({ llm_config: { ...primaryConfig } }),
    });

    function DebouncedConfigHarness() {
      const { config, status, message, dirty, save, updateConfig } = useAppConfig();

      useEffect(() => {
        if (!dirty || status === "loading" || status === "error") return;
        const timer = window.setTimeout(() => {
          void save();
        }, 700);
        return () => window.clearTimeout(timer);
      }, [dirty, save, status]);

      if (!config) return null;
      return (
        <div>
          <div data-testid="save-status">{status}</div>
          <div data-testid="save-message">{message}</div>
          <LlmConfigPanel
            config={config.llm_config}
            enabled={config.llm_enabled !== false}
            onChange={(llm_config) => updateConfig((c) => ({ ...c, llm_config }))}
            onEnabledChange={(en) =>
              updateConfig((c) => ({ ...c, llm_enabled: en ? undefined : false }))
            }
            fallbacks={config.llm_fallbacks}
            onFallbacksChange={(llm_fallbacks) =>
              updateConfig((c) => ({ ...c, llm_fallbacks }))
            }
            retryConfig={config.llm_retry_config}
            onRetryConfigChange={(llm_retry_config) =>
              updateConfig((c) => ({ ...c, llm_retry_config }))
            }
            dirty={dirty}
          />
        </div>
      );
    }

    render(<DebouncedConfigHarness />);
    const modelInput = await screen.findByLabelText(`${PRIMARY_LLM_ENTRY_ID} 模型`);
    backend.clearCallLog();

    // Clear model -> triggers validation error and blocks save_app_config across 700ms debounce
    fireEvent.change(modelInput, { target: { value: "" } });
    expect(screen.getByTestId("save-status")).toHaveTextContent("error");
    expect(screen.getByTestId("save-message")).toHaveTextContent("主用模型的模型名称不能为空");
    expect(screen.getByText("补齐服务地址和模型后，大模型才会启用")).toBeInTheDocument();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(backend.commandCalls("save_app_config")).toHaveLength(0);

    // Restore valid model -> debounced save_app_config succeeds after 700ms
    fireEvent.change(modelInput, { target: { value: "gpt-4o" } });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(750);
    });
    await waitFor(() => expect(backend.commandCalls("save_app_config")).toHaveLength(1));
    expect(backend.state.config.llm_config?.model).toBe("gpt-4o");
  });

  it("T2-CF22-04: shows readable notice when list_llm_models_for returns empty list or HTTP 500 while keeping manual model input editable", async () => {
    backend.state.credentials = {
      [PRIMARY_LLM_ENTRY_ID]: { configured: true, source: "keychain" },
      "backup-a": { configured: true, source: "keychain" },
    };
    backend.state.availableModelsByProvider.deepseek = [];

    render(<Harness initialFallbacks={[fallbackEntry("backup-a", "")]} />);

    const [title] = await screen.findAllByText("备用 1");
    fireEvent.click(title.closest(".ant-collapse-header") as HTMLElement);

    // Empty model list -> readable notice + manual input still editable
    fireEvent.click(await screen.findByRole("button", { name: "刷新backup-a模型列表" }));
    expect((await screen.findAllByText("模型列表已更新")).length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("已获取 0 个模型")).toBeInTheDocument();
    {
      const btns = screen.getAllByRole("button", { name: "知道了" });
      fireEvent.click(btns[btns.length - 1]);
    }

    // HTTP 500 error -> readable error notice + manual input still editable
    backend.failNextCommand("list_llm_models_for", "HTTP 500 Internal Server Error");
    fireEvent.click(screen.getByRole("button", { name: "刷新backup-a模型列表" }));
    expect((await screen.findAllByText("获取模型列表失败")).length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText(/HTTP 500 Internal Server Error/)).toBeInTheDocument();
    {
      const btns = screen.getAllByRole("button", { name: "知道了" });
      fireEvent.click(btns[btns.length - 1]);
    }

    const backupModelInput = screen.getByLabelText("backup-a 模型");
    expect(backupModelInput).not.toBeDisabled();
    fireEvent.mouseDown(backupModelInput);
    fireEvent.focus(backupModelInput);
    fireEvent.change(backupModelInput, { target: { value: "manual-deepseek-v3" } });
    await waitFor(() =>
      expect(screen.getByLabelText("backup-a 模型")).toHaveValue("manual-deepseek-v3"),
    );
  });
});
