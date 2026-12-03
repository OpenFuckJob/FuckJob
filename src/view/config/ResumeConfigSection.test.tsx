import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Form, Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);

import { ConfigPage, type ConfigPageProps } from "./index";
import { ResumeConfigSection } from "./ResumeConfigSection";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { AppRuntimeConfig, JobProfile, ResumeConfig } from "@/types/app-config";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

function makeResumeConfig(overrides: Partial<ResumeConfig> = {}): ResumeConfig {
  return {
    inject_llm_context: true,
    resume_path: "/tmp/resume.pdf",
    resume_content: "7年 Rust 与分布式后端架构研发经验，熟悉高并发微服务。",
    liepin_attachment_resume_name: null,
    boss_attachment_resume_name: null,
    job51_resume_name: null,
    ...overrides,
  };
}

afterEach(() => {
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

describe("ResumeConfigSection AI bootstrap", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("disables 从简历生成方案 when resume_content is empty", () => {
    const resume = makeResumeConfig({ resume_content: null });
    render(
      <Form initialValues={{ resume_config: resume }}>
        <ResumeConfigSection
          config={resume}
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          onSelectResumePdf={vi.fn().mockResolvedValue(undefined)}
          onChange={vi.fn()}
        />
      </Form>,
    );

    expect(screen.getByRole("button", { name: /从简历生成方案/ })).toBeDisabled();
  });

  it("prompts to configure AI model when llmActive is false", async () => {
    const onOpenLlmConfig = vi.fn();
    const resume = makeResumeConfig();
    render(
      <Form initialValues={{ resume_config: resume }}>
        <ResumeConfigSection
          config={resume}
          llmActive={false}
          llmConfigured={false}
          onOpenLlmConfig={onOpenLlmConfig}
          onSelectResumePdf={vi.fn().mockResolvedValue(undefined)}
          onChange={vi.fn()}
        />
      </Form>,
    );

    fireEvent.click(screen.getByRole("button", { name: /从简历生成方案/ }));
    expect(
      await screen.findByText("请先在模型设置中配置并启用服务，即可根据简历自动生成求职方案。"),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /前往配置/ }));
    await waitFor(() => expect(onOpenLlmConfig).toHaveBeenCalledTimes(1));
  });

  it("invokes bootstrap_profile_from_resume, previews suggestion, and applies accepted fields on confirm", async () => {
    const backend = setupBackend({
      config: {
        ...createDefaultAppConfig(),
        llm_config: {
          provider: "deepseek",
          base_url: "https://api.deepseek.com/v1",
          model: "deepseek-chat",
          insecure: false,
        },
        llm_enabled: true,
      },
    });
    const onApplyBootstrapSuggestion = vi.fn();
    const resume = makeResumeConfig();

    render(
      <Form initialValues={{ resume_config: resume }}>
        <ResumeConfigSection
          config={resume}
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          onSelectResumePdf={vi.fn().mockResolvedValue(undefined)}
          onChange={vi.fn()}
          onApplyBootstrapSuggestion={onApplyBootstrapSuggestion}
        />
      </Form>,
    );

    fireEvent.click(screen.getByRole("button", { name: /从简历生成方案/ }));

    await waitFor(() =>
      expect(backend.commandCalls("bootstrap_profile_from_resume")).toHaveLength(1),
    );
    expect(backend.commandCalls("bootstrap_profile_from_resume")[0].args).toEqual({
      resumeContent: "7年 Rust 与分布式后端架构研发经验，熟悉高并发微服务。",
    });

    // Preview modal displays suggested queries, keywords, salary, intent & greeting
    expect(await screen.findByText("方案生成预览")).toBeInTheDocument();
    expect(screen.getByText("高级 Rust / 后端开发")).toBeInTheDocument();
    expect(screen.getByText("Rust 后端工程师")).toBeInTheDocument();
    expect(screen.getByText("服务端架构师")).toBeInTheDocument();
    expect(screen.getByText("30K")).toBeInTheDocument();
    expect(
      screen.getByText("优先核心自研技术团队，关注高并发后端与系统架构岗位"),
    ).toBeInTheDocument();

    // Confirm apply
    fireEvent.click(screen.getByRole("button", { name: /应用到当前方案/ }));
    await waitFor(() => expect(onApplyBootstrapSuggestion).toHaveBeenCalledTimes(1));
    expect(onApplyBootstrapSuggestion).toHaveBeenCalledWith(
      expect.objectContaining({
        suggested_profile_name: "高级 Rust / 后端开发",
        target_queries: ["Rust 后端工程师", "服务端架构师"],
        include_keywords: ["Rust", "分布式", "高并发"],
        exclude_keywords: ["外包", "驻场"],
        min_salary_k: 30,
      }),
    );
  });

  it("updates active profile name from suggested_profile_name in ConfigPage unless another profile already uses it", async () => {
    const base = createDefaultAppConfig();
    setupBackend({
      config: {
        ...base,
        llm_config: {
          provider: "deepseek",
          base_url: "https://api.deepseek.com/v1",
          model: "deepseek-chat",
          insecure: false,
        },
        llm_enabled: true,
      },
    });
    const resume = makeResumeConfig();
    const makeProfile = (id: string, name: string): JobProfile => ({
      id,
      name,
      archived: false,
      job_filter_config: base.job_filter_config,
      platform_filter_config: base.platform_filter_config,
      resume_config: resume,
      greet_config: base.greet_config,
      replay_config: base.replay_config,
    });

    const renderConfigWithProfiles = (
      profiles: JobProfile[],
      onUpdateProfileMeta: ConfigPageProps["onUpdateProfileMeta"],
      updateJobFilter: ConfigPageProps["updateJobFilter"],
    ) => {
      const cfg: AppRuntimeConfig = {
        ...base,
        llm_config: {
          provider: "deepseek",
          base_url: "https://api.deepseek.com/v1",
          model: "deepseek-chat",
          insecure: false,
        },
        llm_enabled: true,
        resume_config: resume,
        default_job_profile_id: profiles[0].id,
        job_profiles: profiles,
      };
      return render(
        <ConfigPage
          config={cfg}
          status="idle"
          message=""
          initialGroup="resume"
          initialMode="advanced"
          activeProfileId={profiles[0].id}
          onSelectProfile={vi.fn()}
          onCreateProfile={vi.fn()}
          onDuplicateProfile={vi.fn()}
          onUpdateProfileMeta={onUpdateProfileMeta}
          onSetDefaultProfile={vi.fn()}
          onArchiveProfile={vi.fn()}
          onDeleteProfile={vi.fn()}
          onOpenLlmConfig={vi.fn()}
          updateLlm={vi.fn()}
          persistLlm={vi.fn().mockResolvedValue(true)}
          updateLlmEnabled={vi.fn()}
          updateLlmFallbacks={vi.fn()}
          updateLlmRetryConfig={vi.fn()}
          persistConfig={vi.fn().mockResolvedValue(true)}
          updateJobFilter={updateJobFilter}
          updateGlobalCompanyBlacklist={vi.fn()}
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
        />,
      );
    };

    // 1. Non-colliding suggested_profile_name updates active profile name
    const onUpdateMetaUnique = vi.fn();
    const updateFilterUnique = vi.fn();
    const first = renderConfigWithProfiles(
      [makeProfile("p1", "默认求职方案"), makeProfile("p2", "前端备选")],
      onUpdateMetaUnique,
      updateFilterUnique,
    );

    fireEvent.click(screen.getByRole("button", { name: /从简历生成方案/ }));
    expect(await screen.findByText("方案生成预览")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /应用到当前方案/ }));

    await waitFor(() =>
      expect(onUpdateMetaUnique).toHaveBeenCalledWith({ name: "高级 Rust / 后端开发" }),
    );
    expect(updateFilterUnique).toHaveBeenCalledWith(
      expect.objectContaining({
        query: "Rust 后端工程师、服务端架构师",
        min_salary_k: 30,
      }),
    );
    first.unmount();

    // 2. Colliding suggested_profile_name on another profile does NOT overwrite active profile name
    const onUpdateMetaCollide = vi.fn();
    const updateFilterCollide = vi.fn();
    renderConfigWithProfiles(
      [makeProfile("p1", "默认求职方案"), makeProfile("p2", "高级 rust / 后端开发")],
      onUpdateMetaCollide,
      updateFilterCollide,
    );

    fireEvent.click(screen.getByRole("button", { name: /从简历生成方案/ }));
    expect(await screen.findByText("方案生成预览")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /应用到当前方案/ }));

    await waitFor(() => expect(updateFilterCollide).toHaveBeenCalledTimes(1));
    expect(onUpdateMetaCollide).not.toHaveBeenCalled();
  });
});

describe("ResumeConfigSection attachment_routing_rules", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("adds, edits, toggles, and deletes deterministic resume routing rules", async () => {
    const onChangeSpy = vi.fn();

    function StatefulResumeHarness() {
      const [resume, setResume] = useState<ResumeConfig>(() =>
        makeResumeConfig({ attachment_routing_rules: [] }),
      );
      return (
        <Form initialValues={{ resume_config: resume }}>
          <ResumeConfigSection
            config={resume}
            llmActive
            llmConfigured
            onOpenLlmConfig={vi.fn()}
            onSelectResumePdf={vi.fn().mockResolvedValue(undefined)}
            onChange={(patch) => {
              onChangeSpy(patch);
              setResume((prev) => ({ ...prev, ...patch }));
            }}
          />
        </Form>
      );
    }

    render(<StatefulResumeHarness />);
    expect(screen.getByText("按岗位自动选简历")).toBeInTheDocument();

    // 1. Add a new rule
    fireEvent.click(screen.getByRole("button", { name: /新增规则/ }));
    expect(screen.getByText("按岗位自动选简历 · 1")).toBeInTheDocument();
    expect(onChangeSpy).toHaveBeenLastCalledWith({
      attachment_routing_rules: [
        expect.objectContaining({
          name: "",
          enabled: true,
          keywords: [],
          match_target: "all",
          platform: null,
          target_resume_name: "",
        }),
      ],
    });

    // 2. Edit rule name & target resume name
    fireEvent.change(screen.getByRole("textbox", { name: "规则名称" }), {
      target: { value: "前端方向" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "目标简历名称" }), {
      target: { value: "张三_前端简历.pdf" },
    });

    // 3. Add keyword via tags Select
    const kwCombo = screen.getByRole("combobox", { name: "匹配关键词" });
    fireEvent.change(kwCombo, { target: { value: "React" } });
    fireEvent.keyDown(kwCombo, { key: "Enter", code: "Enter", keyCode: 13 });

    // 4. Switch match_target to 仅岗位标题 & platform to BOSS 直聘
    fireEvent.mouseDown(screen.getByRole("combobox", { name: "匹配范围" }));
    fireEvent.click(await screen.findByText("仅岗位标题"));

    fireEvent.mouseDown(screen.getByRole("combobox", { name: "适用平台" }));
    fireEvent.click(await screen.findByText("BOSS 直聘"));

    // 5. Toggle enabled off
    fireEvent.click(screen.getByRole("switch", { name: "启用路由规则" }));

    expect(onChangeSpy).toHaveBeenLastCalledWith({
      attachment_routing_rules: [
        expect.objectContaining({
          name: "前端方向",
          enabled: false,
          keywords: ["React"],
          match_target: "title",
          platform: "boss",
          target_resume_name: "张三_前端简历.pdf",
        }),
      ],
    });

    // 6. Delete rule
    fireEvent.click(screen.getByRole("button", { name: "删除路由规则" }));
    expect(onChangeSpy).toHaveBeenLastCalledWith({
      attachment_routing_rules: [],
    });
    expect(screen.getByText("暂未配置规则")).toBeInTheDocument();
  });
});
