import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Form, Modal, message as antdMessage } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);
vi.mock("@tauri-apps/api/app", async () => (await import("@/test/fakeTauriBackend")).tauriAppMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);
vi.mock("@tauri-apps/plugin-updater", async () => (await import("@/test/fakeTauriBackend")).tauriUpdaterMock);
vi.mock("@tauri-apps/plugin-process", async () => (await import("@/test/fakeTauriBackend")).tauriProcessMock);

import App from "@/App";
import { ConfigPage } from "./index";
import { JobFilterConfigSection } from "./JobFilterConfigSection";
import { ResumeConfigSection } from "./ResumeConfigSection";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import { mergeRulePackIntoConfig, parseSanitizedRulePack } from "@/lib/rule-pack";
import {
  copyJobProfile,
  getDefaultJobProfile,
  getJobProfiles,
  selectProfileAfterRemoval,
  type AppRuntimeConfig,
  type JobFilterConfig,
  type JobProfile,
  type PlatformFilterConfig,
  type RegexRule,
} from "@/types/app-config";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

function StatefulFilterHarness({
  initialConfig = createDefaultAppConfig(),
  llmActive = true,
  llmConfigured = true,
  onOpenLlmConfig = vi.fn(),
  onGoRuntime = vi.fn(),
  onNotify = vi.fn(),
}: {
  initialConfig?: AppRuntimeConfig;
  llmActive?: boolean;
  llmConfigured?: boolean;
  onOpenLlmConfig?: () => void;
  onGoRuntime?: () => void;
  onNotify?: (
    type: "success" | "error" | "info" | "warning",
    title: string,
    content: string,
    width?: number,
  ) => void;
}) {
  const [config, setConfig] = useState<AppRuntimeConfig>(initialConfig);
  const [form] = Form.useForm();

  const updateJobFilter = (next: Partial<JobFilterConfig>) => {
    setConfig((prev) => ({
      ...prev,
      job_filter_config: { ...prev.job_filter_config, ...next },
    }));
  };

  const updateGlobalCompanyBlacklist = (companies: string[]) => {
    setConfig((prev) => ({ ...prev, global_company_blacklist: companies }));
  };

  const importRulePack = (raw: string): { ok: boolean; message: string } => {
    try {
      const pack = parseSanitizedRulePack(raw);
      const { jobFilterPatch, globalBlacklist, addedCount } = mergeRulePackIntoConfig(
        config,
        pack,
      );
      setConfig((prev) => ({
        ...prev,
        global_company_blacklist: globalBlacklist,
        job_filter_config: { ...prev.job_filter_config, ...jobFilterPatch },
      }));
      return {
        ok: true,
        message: addedCount > 0 ? `已增量合并 ${addedCount} 条规则与黑名单配置` : "规则包中的条目均已存在",
      };
    } catch (error) {
      return {
        ok: false,
        message: error instanceof Error ? error.message : "规则包解析失败",
      };
    }
  };

  const updatePlatformFilter = (next: Partial<PlatformFilterConfig>) => {
    setConfig((prev) => ({
      ...prev,
      platform_filter_config: { ...prev.platform_filter_config, ...next },
    }));
  };

  const updateRule = (index: number, next: Partial<RegexRule>) => {
    setConfig((prev) => ({
      ...prev,
      job_filter_config: {
        ...prev.job_filter_config,
        regex_rules: prev.job_filter_config.regex_rules.map((r, i) =>
          i === index ? { ...r, ...next } : r,
        ),
      },
    }));
  };

  const addRule = () => {
    setConfig((prev) => ({
      ...prev,
      job_filter_config: {
        ...prev.job_filter_config,
        regex_rules: [
          ...prev.job_filter_config.regex_rules,
          { name: "", pattern: "", target: "All", mode: "REJECT" },
        ],
      },
    }));
  };

  const addRules = (rules: RegexRule[]) => {
    setConfig((prev) => {
      const existing = prev.job_filter_config.regex_rules;
      const keys = new Set(existing.map((r) => `${r.target}::${r.mode}::${r.pattern.trim()}`));
      const deduped = rules.filter((r) => {
        const key = `${r.target}::${r.mode}::${r.pattern.trim()}`;
        if (keys.has(key)) return false;
        keys.add(key);
        return true;
      });
      return {
        ...prev,
        job_filter_config: {
          ...prev.job_filter_config,
          regex_rules: [...existing, ...deduped],
        },
      };
    });
  };

  const removeRule = (index: number) => {
    setConfig((prev) => ({
      ...prev,
      job_filter_config: {
        ...prev.job_filter_config,
        regex_rules: prev.job_filter_config.regex_rules.filter((_, i) => i !== index),
      },
    }));
  };

  return (
    <Form form={form} initialValues={config}>
      <JobFilterConfigSection
        config={config}
        llmActive={llmActive}
        llmConfigured={llmConfigured}
        onOpenLlmConfig={onOpenLlmConfig}
        onGoRuntime={onGoRuntime}
        onNotify={onNotify}
        updateJobFilter={updateJobFilter}
        updateGlobalCompanyBlacklist={updateGlobalCompanyBlacklist}
        importRulePack={importRulePack}
        updatePlatformFilter={updatePlatformFilter}
        updateRule={updateRule}
        addRule={addRule}
        addRules={addRules}
        removeRule={removeRule}
      />
      <pre data-testid="filter-state">{JSON.stringify(config.job_filter_config)}</pre>
      <pre data-testid="platform-filter-state">{JSON.stringify(config.platform_filter_config)}</pre>
    </Form>
  );
}

function StatefulConfigCenterHarness({
  initialConfig,
}: {
  initialConfig: AppRuntimeConfig;
}) {
  const [config, setConfig] = useState<AppRuntimeConfig>(initialConfig);
  const [activeProfileId, setActiveProfileId] = useState<string>(
    () => getDefaultJobProfile(initialConfig).id,
  );

  const profiles = getJobProfiles(config);
  const activeProfile =
    profiles.find((p) => p.id === activeProfileId) ?? getDefaultJobProfile(config);
  const profileConfig: AppRuntimeConfig = {
    ...config,
    job_profiles: profiles,
    default_job_profile_id: config.default_job_profile_id || getDefaultJobProfile(config).id,
    job_filter_config: activeProfile.job_filter_config,
    platform_filter_config: activeProfile.platform_filter_config,
    resume_config: activeProfile.resume_config,
    greet_config: activeProfile.greet_config,
    replay_config: activeProfile.replay_config,
    analysis_config: activeProfile.analysis_config,
  };

  const updateProfiles = (
    nextProfiles: JobProfile[],
    defaultId = config.default_job_profile_id,
  ) => {
    setConfig((c) => ({
      ...c,
      job_profiles: nextProfiles,
      default_job_profile_id: defaultId || nextProfiles[0]?.id || "default",
    }));
  };

  const createProfile = (
    source: JobProfile,
    suffix: string,
    meta?: Pick<JobProfile, "name" | "description">,
  ) => {
    const id = `profile-${profiles.length + 1}`;
    const copied = copyJobProfile(source, id, suffix);
    const next = meta ? { ...copied, ...meta } : copied;
    updateProfiles([...profiles, next]);
    setActiveProfileId(id);
  };

  return (
    <>
      <ConfigPage
        config={profileConfig}
        status="idle"
        message=""
        initialGroup="job"
        initialMode="advanced"
        activeProfileId={activeProfile.id}
        onSelectProfile={setActiveProfileId}
        onCreateProfile={(meta) => createProfile(getDefaultJobProfile(config), "新方案", meta)}
        onDuplicateProfile={() => createProfile(activeProfile, "副本")}
        onUpdateProfileMeta={(next) =>
          updateProfiles(
            profiles.map((p) => (p.id === activeProfile.id ? { ...p, ...next } : p)),
          )
        }
        onSetDefaultProfile={() => updateProfiles(profiles, activeProfile.id)}
        onArchiveProfile={() => {
          updateProfiles(
            profiles.map((p) => (p.id === activeProfile.id ? { ...p, archived: true } : p)),
          );
          setActiveProfileId(
            selectProfileAfterRemoval(profiles, activeProfile.id)?.id ??
              getDefaultJobProfile(config).id,
          );
        }}
        onDeleteProfile={() => {
          const next = profiles.filter((p) => p.id !== activeProfile.id);
          updateProfiles(next);
          setActiveProfileId(
            selectProfileAfterRemoval(profiles, activeProfile.id)?.id ?? "default",
          );
        }}
        onOpenLlmConfig={vi.fn()}
        updateLlm={vi.fn()}
        persistLlm={vi.fn().mockResolvedValue(true)}
        updateLlmEnabled={vi.fn()}
        updateLlmFallbacks={vi.fn()}
        updateLlmRetryConfig={vi.fn()}
        persistConfig={vi.fn().mockResolvedValue(true)}
        updateJobFilter={(v) =>
          updateProfiles(
            profiles.map((p) =>
              p.id === activeProfile.id
                ? { ...p, job_filter_config: { ...p.job_filter_config, ...v } }
                : p,
            ),
          )
        }
        updateGlobalCompanyBlacklist={(companies) =>
          setConfig((c) => ({ ...c, global_company_blacklist: companies }))
        }
        importRulePack={() => ({ ok: true, message: "ok" })}
        updatePlatformFilter={vi.fn()}
        updateGreet={vi.fn()}
        updateGreetDefaultResource={vi.fn()}
        addGreetDefaultResource={vi.fn()}
        moveGreetDefaultResource={vi.fn()}
        removeGreetDefaultResource={vi.fn()}
        updateReplay={vi.fn()}
        updateReplyTemplate={vi.fn()}
        addReplyTemplate={vi.fn()}
        removeReplyTemplate={vi.fn()}
        updateReplyResource={vi.fn()}
        addReplyResource={vi.fn()}
        removeReplyResource={vi.fn()}
        updateAnalysis={vi.fn()}
        updatePolling={vi.fn()}
        updatePeriodicDelivery={vi.fn()}
        updateHumanize={vi.fn()}
        updateNotification={vi.fn()}
        updateBrowser={vi.fn()}
        updateResume={vi.fn()}
        updateRule={vi.fn()}
        addRule={vi.fn()}
        addRules={vi.fn()}
        removeRule={vi.fn()}
        importConfig={vi.fn().mockResolvedValue(undefined)}
        exportConfig={vi.fn().mockResolvedValue(undefined)}
      />
      <div data-testid="active-profile-id">{activeProfile.id}</div>
      <div data-testid="profiles-summary">
        {profiles.map((p) => `${p.id}:${p.name}:${p.archived}`).join("|")}
      </div>
    </>
  );
}

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("JobFilterConfigSection & Multi-Profile Filter Lifecycle", () => {
  it("switches across Segmented tabs (基础与关键词 / 反噪与薪资 / 平台专属与 AI) and updates guard & BOSS controls", () => {
    setupBackend();
    const onGoRuntime = vi.fn();
    render(<StatefulFilterHarness onGoRuntime={onGoRuntime} />);

    // Default tab: basic
    const queryInput = screen.getByPlaceholderText("前端开发、React、全栈工程师");
    expect(queryInput.closest(".hidden")).toBeNull();
    expect(screen.getByText("黑名单预设").closest(".hidden")).not.toBeNull();

    // Switch to 反噪与薪资
    fireEvent.click(screen.getByText("反噪与薪资"));
    expect(screen.getByText("黑名单预设").closest(".hidden")).toBeNull();
    expect(queryInput.closest(".hidden")).not.toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "+ 常见 IT 外包公司" }));
    const parsedAfterPreset = JSON.parse(
      screen.getByTestId("filter-state").textContent ?? "{}",
    ) as JobFilterConfig;
    expect(parsedAfterPreset.company_exclude_keywords).toContain("软通动力");

    // Switch to 平台专属与 AI
    fireEvent.click(screen.getByText("平台专属与 AI"));
    expect(screen.getByText("BOSS 活跃度过滤").closest(".hidden")).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: "3日内" }));
    expect(screen.getByText("3日内", { selector: "strong" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "前往调整" }));
    expect(onGoRuntime).toHaveBeenCalledTimes(1);
  });

  it("T1-CF20-02: generates AI regex rules, extracts keyword filters, and round-trips sanitized rule pack JSON without duplicates", async () => {
    const backend = setupBackend();
    const onNotify = vi.fn();
    const onOpenLlmConfig = vi.fn();

    render(
      <StatefulFilterHarness
        onNotify={onNotify}
        onOpenLlmConfig={onOpenLlmConfig}
      />,
    );

    // 1. AI keyword extraction ("提取" -> parse_job_keyword_filters)
    const kwInput = screen.getByPlaceholderText(
      "例如：岗位要 Java、Golang、数据分析，公司排除外包和保险公司",
    );
    fireEvent.change(kwInput, { target: { value: "React TypeScript 排除外包" } });
    fireEvent.click(screen.getByRole("button", { name: /提\s*取/ }));

    await waitFor(() =>
      expect(backend.commandCalls("parse_job_keyword_filters")).toHaveLength(1),
    );
    expect(backend.commandCalls("parse_job_keyword_filters")[0].args).toEqual({
      requirement: "React TypeScript 排除外包",
    });

    await waitFor(() => {
      const state = JSON.parse(
        screen.getByTestId("filter-state").textContent ?? "{}",
      ) as JobFilterConfig;
      expect(state.keywords).toEqual(["React", "TypeScript"]);
      expect(state.exclude_keywords).toEqual(["外包"]);
    });

    // 2. Switch to "平台专属与 AI", expand "自定义筛选规则 · 0", run "生成规则"
    fireEvent.click(screen.getByText("平台专属与 AI"));
    fireEvent.click(screen.getByText("自定义筛选规则 · 0"));

    const ruleInput = await screen.findByPlaceholderText(
      "例如：只看 Java 或 Golang 后端岗位，排除外包、驻场和保险公司",
    );
    fireEvent.change(ruleInput, { target: { value: "排除所有外包驻场岗位" } });
    fireEvent.click(screen.getByRole("button", { name: /生成规则/ }));

    await waitFor(() =>
      expect(backend.commandCalls("generate_job_filter_rules")).toHaveLength(1),
    );
    expect(backend.commandCalls("generate_job_filter_rules")[0].args).toEqual({
      requirement: "排除所有外包驻场岗位",
    });
    expect(await screen.findByText("自定义筛选规则 · 1")).toBeInTheDocument();
    expect(onNotify).toHaveBeenCalledWith(
      "success",
      "规则已生成",
      "已生成 1 条规则，请检查后保存。",
    );

    // Add manual rule and then delete it
    fireEvent.click(screen.getByRole("button", { name: /新增规则/ }));
    expect(await screen.findByText("自定义筛选规则 · 2")).toBeInTheDocument();

    // 3. Switch back to "基础与关键词" -> export rule pack JSON -> re-import with no duplicates
    fireEvent.click(screen.getByText("基础与关键词"));
    fireEvent.click(screen.getByRole("button", { name: /规则包/ }));
    fireEvent.click(await screen.findByText("导出脱敏规则包"));

    await screen.findByText("脱敏规则包");
    const jsonTextarea = screen
      .getAllByRole("textbox")
      .find((el) => (el as HTMLTextAreaElement).value.includes("offerflow-rule-pack")) as HTMLTextAreaElement;
    expect(jsonTextarea).toBeDefined();
    const exportedJson = jsonTextarea.value;
    expect(exportedJson).toContain("排除外包岗位");
    expect(exportedJson).toContain("外包");

    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    // Re-import the exact exported JSON plus a new rule
    const parsedPack = JSON.parse(exportedJson) as Record<string, unknown>;
    parsedPack.exclude_keywords = ["外包", "驻场"];
    const modifiedJson = JSON.stringify(parsedPack);

    fireEvent.click(screen.getByRole("button", { name: /规则包/ }));
    fireEvent.click(await screen.findByText("导入规则包"));
    const importTextarea = await screen.findByPlaceholderText(
      "粘贴 OfferFlow 脱敏规则包 JSON，或从本地选择文件",
    );
    fireEvent.change(importTextarea, { target: { value: modifiedJson } });
    fireEvent.click(screen.getByRole("button", { name: "增量合并" }));

    await waitFor(() => {
      const state = JSON.parse(
        screen.getByTestId("filter-state").textContent ?? "{}",
      ) as JobFilterConfig;
      expect(state.exclude_keywords).toEqual(["外包", "驻场"]);
      // Original generated rule was NOT duplicated on re-import
      expect(state.regex_rules.filter((r) => r.pattern === "外包|驻场")).toHaveLength(1);
    });
  });

  it("prompts LLM setup when llmActive is false on AI rule generation", () => {
    setupBackend();
    const onOpenLlmConfig = vi.fn();
    render(
      <StatefulFilterHarness
        llmActive={false}
        llmConfigured={false}
        onOpenLlmConfig={onOpenLlmConfig}
      />,
    );

    expect(screen.getByRole("button", { name: /提\s*取/ })).toBeDisabled();

    fireEvent.click(screen.getByText("平台专属与 AI"));
    fireEvent.click(screen.getByText("自定义筛选规则 · 0"));

    const ruleInput = screen.getByPlaceholderText(
      "例如：只看 Java 或 Golang 后端岗位，排除外包、驻场和保险公司",
    );
    fireEvent.change(ruleInput, { target: { value: "只看后端" } });
    fireEvent.click(screen.getByRole("button", { name: /先配置模型/ }));
    expect(onOpenLlmConfig).toHaveBeenCalledTimes(1);
  });

  it("T1-CF20-01: supports multi-profile switching, copying (P2 · 副本), and archiving active profile via selectProfileAfterRemoval", async () => {
    setupBackend();
    const cfg = createDefaultAppConfig();
    const p1 = cfg.job_profiles![0];
    const p2: JobProfile = {
      ...structuredClone(p1),
      id: "p2",
      name: "后端主力",
      job_filter_config: { ...p1.job_filter_config, query: "Rust 后端" },
    };
    cfg.job_profiles = [p1, p2];

    render(<StatefulConfigCenterHarness initialConfig={cfg} />);

    // Verify initial active profile is default
    expect(screen.getByTestId("active-profile-id")).toHaveTextContent("default");

    // Switch active profile to p2 ("后端主力")
    const profileSelect = screen.getByRole("combobox", { name: "当前求职方案" });
    fireEvent.mouseDown(profileSelect);
    fireEvent.click(await screen.findByText("后端主力"));
    expect(screen.getByTestId("active-profile-id")).toHaveTextContent("p2");

    // Duplicate current profile -> creates "后端主力 · 副本" and switches to it
    fireEvent.click(screen.getByRole("button", { name: /方案管理/ }));
    fireEvent.click(await screen.findByText("复制当前方案"));
    await waitFor(() =>
      expect(screen.getByTestId("profiles-summary").textContent).toContain("后端主力 · 副本:false"),
    );
    const duplicatedId = screen.getByTestId("active-profile-id").textContent!;
    expect(duplicatedId).not.toBe("p2");

    // Archive active duplicated profile -> selectProfileAfterRemoval switches to fallback non-archived profile
    await new Promise((r) => setTimeout(r, 300));
    fireEvent.click(screen.getByRole("button", { name: /方案管理/ }));
    const archiveItem = await screen.findByRole("menuitem", { name: /归档当前方案/ });
    fireEvent.click(archiveItem);
    const confirmDialogs = await screen.findAllByText("归档这张求职方案？");
    expect(confirmDialogs.length).toBeGreaterThanOrEqual(1);
    fireEvent.click(screen.getByRole("button", { name: "确认归档" }));

    await waitFor(() =>
      expect(screen.getByTestId("profiles-summary").textContent).toContain(
        `${duplicatedId}:后端主力 · 副本:true`,
      ),
    );
    expect(screen.getByTestId("active-profile-id")).toHaveTextContent("default");
  });

  it("T1-CF20-04: debounces keyword/query edits by 700ms into 1 save_app_config IPC call and reconciles response", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const backend = setupBackend();
    render(<App />);

    await waitFor(() => {
      expect(screen.getByRole("navigation", { name: "主导航" })).toBeInTheDocument();
    });

    const nav = screen.getByRole("navigation", { name: "主导航" });
    fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
    fireEvent.click(await screen.findByRole("button", { name: /进入高级设置/ }));

    const queryInput = await screen.findByPlaceholderText("前端开发、React、全栈工程师");
    backend.clearCallLog();

    // Two rapid edits within 700ms window should coalesce into 1 save_app_config call
    fireEvent.change(queryInput, { target: { value: "Rust" } });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(backend.commandCalls("save_app_config")).toHaveLength(0);

    fireEvent.change(queryInput, { target: { value: "Rust 系统研发" } });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(backend.commandCalls("save_app_config")).toHaveLength(0);

    // Advance remaining debounce window -> triggers single save_app_config
    await act(async () => {
      await vi.advanceTimersByTimeAsync(450);
    });
    await waitFor(() => expect(backend.commandCalls("save_app_config")).toHaveLength(1));
    expect(backend.state.config.job_profiles?.[0].job_filter_config.query).toBe(
      "Rust 系统研发",
    );
  });

  it("exposes Liepin active/headhunter filters, 51job issuedate, and 51job resume name cleanly", async () => {
    setupBackend();
    render(<StatefulFilterHarness />);

    fireEvent.click(screen.getByText("平台专属与 AI"));
    expect(screen.getByText("猎聘专属筛选")).toBeInTheDocument();

    // Enable Liepin recruiter activity filter -> reveals threshold scale and updates config
    const liepinActiveSwitch = screen.getByRole("switch", { name: "猎聘招聘者活跃度" });
    expect(liepinActiveSwitch).not.toBeChecked();
    fireEvent.click(liepinActiveSwitch);
    expect(liepinActiveSwitch).toBeChecked();

    // Toggle Liepin headhunter filter
    const liepinHeadhunterSwitch = screen.getByRole("switch", { name: "猎聘过滤猎头岗位" });
    fireEvent.click(liepinHeadhunterSwitch);
    expect(liepinHeadhunterSwitch).toBeChecked();

    // Change 51job issuedate ("发布时间") to 近 1 周 ("2")
    const issuedateSelect = screen.getByRole("combobox", { name: "发布时间" });
    fireEvent.mouseDown(issuedateSelect);
    fireEvent.click(await screen.findByText("近 1 周"));

    await waitFor(() => {
      const pf = JSON.parse(
        screen.getByTestId("platform-filter-state").textContent ?? "{}",
      ) as PlatformFilterConfig;
      expect(pf.liepin.active_filter_enabled).toBe(true);
      expect(pf.liepin.active_threshold).toBe("this_week");
      expect(pf.liepin.exclude_headhunter_jobs).toBe(true);
      expect(pf.job51?.issuedate).toBe("2");
    });

    // Verify ResumeConfigSection exposes 前程无忧简历名 (job51_resume_name)
    const onResumeChange = vi.fn();
    render(
      <Form>
        <ResumeConfigSection
          config={createDefaultAppConfig().resume_config}
          llmActive={false}
          llmConfigured={false}
          onOpenLlmConfig={vi.fn()}
          onSelectResumePdf={vi.fn().mockResolvedValue(undefined)}
          onChange={onResumeChange}
        />
      </Form>,
    );
    const job51ResumeInput = screen.getByLabelText("前程无忧简历名");
    fireEvent.change(job51ResumeInput, { target: { value: "Rust主简历" } });
    expect(onResumeChange).toHaveBeenCalledWith({ job51_resume_name: "Rust主简历" });
  });

  it("locks targetProfileId on async keyword extraction so switching profiles mid-flight never writes to the wrong profile", async () => {
    const backend = setupBackend();
    const cfg = createDefaultAppConfig();
    const p1 = cfg.job_profiles![0];
    const p2: JobProfile = {
      ...structuredClone(p1),
      id: "profile-b",
      name: "方案 B",
    };
    cfg.job_profiles = [p1, p2];

    let resolveExtract!: (value: {
      success: boolean;
      data: unknown;
      error: null;
    }) => void;
    backend.setCommandOverride("parse_job_keyword_filters", () => {
      return new Promise((resolve) => {
        resolveExtract = (value) => resolve(value);
      });
    });

    const updateProfileById = vi.fn();
    const updateJobFilter = vi.fn();
    const commonProps = {
      config: cfg,
      llmActive: true,
      llmConfigured: true,
      onOpenLlmConfig: vi.fn(),
      onGoRuntime: vi.fn(),
      onNotify: vi.fn(),
      updateProfileById,
      updateJobFilter,
      updateGlobalCompanyBlacklist: vi.fn(),
      importRulePack: vi.fn(() => ({ ok: true, message: "" })),
      updatePlatformFilter: vi.fn(),
      updateRule: vi.fn(),
      addRule: vi.fn(),
      addRules: vi.fn(),
      removeRule: vi.fn(),
    };

    const { rerender } = render(
      <Form>
        <JobFilterConfigSection {...commonProps} activeProfileId={p1.id} />
      </Form>,
    );

    const promptInput = screen.getByPlaceholderText(
      "例如：岗位要 Java、Golang、数据分析，公司排除外包和保险公司",
    );
    fireEvent.change(promptInput, { target: { value: "只要 Rust 后端，排除外包" } });
    fireEvent.click(screen.getByRole("button", { name: /提\s*取/ }));

    await waitFor(() =>
      expect(backend.commandCalls("parse_job_keyword_filters")).toHaveLength(1),
    );

    // User switches activeProfileId to profile-b before LLM responds
    rerender(
      <Form>
        <JobFilterConfigSection {...commonProps} activeProfileId="profile-b" />
      </Form>,
    );

    resolveExtract({
      success: true,
      data: {
        keywords: ["Rust"],
        exclude_keywords: ["外包"],
        company_keywords: [],
        company_exclude_keywords: [],
      },
      error: null,
    });

    await waitFor(() => expect(updateProfileById).toHaveBeenCalledTimes(1));
    // Must write to p1.id (the profile where extraction started), NOT "profile-b"
    expect(updateProfileById.mock.calls[0]?.[0]).toBe(p1.id);
    const mutatedProfile = updateProfileById.mock.calls[0]?.[1](p1) as JobProfile;
    expect(mutatedProfile.job_filter_config.keywords).toContain("Rust");
    expect(mutatedProfile.job_filter_config.exclude_keywords).toContain("外包");
    expect(updateJobFilter).not.toHaveBeenCalled();
  });
});
