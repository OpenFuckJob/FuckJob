import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Form, Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);

import { GreetConfigSection } from "./GreetConfigSection";
import { ReplyConfigSection } from "./ReplyConfigSection";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { GreetConfig, ReplayConfig } from "@/types/app-config";
import type { JobListItem } from "@/types/job-detail";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

function makeSampleJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:9001",
    platform: "boss",
    title: "高级 Rust 后端工程师",
    company_name: "星河智能",
    detail: "负责高并发分布式后端服务研发",
    salary: "30-45K",
    location: "上海",
    is_reply: false,
    is_send_resume: false,
    created_at: "2026-12-02 10:00:00",
    resume_sent_at: null,
    updated_at: "2026-12-02 10:00:00",
    communication_status: "no_reply",
    ...overrides,
  };
}

afterEach(() => {
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

describe("GreetConfigSection A/B variants & prompt preview playground", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("supports adding, editing, toggling, and removing greeting A/B variants", async () => {
    const initialGreet: GreetConfig = {
      enable_llm: true,
      reply_prompt: "默认提示词",
      default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      variants: [],
    };
    const latestGreetRef: { current: GreetConfig } = { current: initialGreet };

    function Harness() {
      const [greet, setGreet] = useState<GreetConfig>(initialGreet);
      return (
        <Form initialValues={{ greet_config: greet }}>
          <GreetConfigSection
            config={greet}
            activeProfileId="default"
            resumeContextEnabled
            llmActive
            llmConfigured
            onOpenLlmConfig={vi.fn()}
            updateGreet={(patch) => {
              setGreet((prev) => {
                const next = { ...prev, ...patch };
                latestGreetRef.current = next;
                return next;
              });
            }}
            updateGreetDefaultResource={vi.fn()}
            addGreetDefaultResource={vi.fn()}
            moveGreetDefaultResource={vi.fn()}
            removeGreetDefaultResource={vi.fn()}
          />
        </Form>
      );
    }

    render(<Harness />);
    expect(screen.getByText("暂未配置 A/B 变体")).toBeInTheDocument();

    // Add variant
    fireEvent.click(screen.getByRole("button", { name: /新增变体/ }));
    expect(await screen.findByText("开场白 A/B 变体 · 1")).toBeInTheDocument();

    // Edit name, reply_prompt, template_text, toggle enabled
    const nameInput = screen.getByLabelText("变体 1 名称");
    fireEvent.change(nameInput, { target: { value: "技术栈直入" } });

    const promptInput = screen.getByLabelText("变体 1 提示词");
    fireEvent.change(promptInput, { target: { value: "突出 Rust 与分布式架构" } });

    const templateInput = screen.getByLabelText("变体 1 固定话术");
    fireEvent.change(templateInput, { target: { value: "您好，擅长 Rust 服务端架构" } });

    const enableSwitch = screen.getByRole("switch", { name: "启用变体 1" });
    fireEvent.click(enableSwitch);

    expect(latestGreetRef.current.variants).toHaveLength(1);
    expect(latestGreetRef.current.variants?.[0]).toEqual(
      expect.objectContaining({
        name: "技术栈直入",
        enabled: false,
        reply_prompt: "突出 Rust 与分布式架构",
        template_text: "您好，擅长 Rust 服务端架构",
      }),
    );

    // Delete variant
    fireEvent.click(screen.getByRole("button", { name: "删除变体 1" }));
    expect(latestGreetRef.current.variants).toEqual([]);
    expect(await screen.findByText("暂未配置 A/B 变体")).toBeInTheDocument();
  });

  it("runs read-only preview_greet_prompt playground and renders output, verdict, latency, and trace ID", async () => {
    const backend = setupBackend({
      jobs: [makeSampleJob()],
    });
    const greet: GreetConfig = {
      enable_llm: true,
      reply_prompt: "自定义开场白提示词 {{job_content}}",
      default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      variants: [],
    };

    render(
      <Form initialValues={{ greet_config: greet }}>
        <GreetConfigSection
          config={greet}
          activeProfileId="profile-rust"
          resumeContextEnabled
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          updateGreet={vi.fn()}
          updateGreetDefaultResource={vi.fn()}
          addGreetDefaultResource={vi.fn()}
          moveGreetDefaultResource={vi.fn()}
          removeGreetDefaultResource={vi.fn()}
        />
      </Form>,
    );

    // Expand 试跑预览 -> loads jobs via job_list_with_status
    fireEvent.click(screen.getByText("试跑预览"));
    await waitFor(() =>
      expect(backend.commandCalls("job_list_with_status")).toHaveLength(1),
    );

    const previewBtn = await screen.findByRole("button", { name: /试跑开场白/ });
    await waitFor(() => expect(previewBtn).not.toBeDisabled());

    fireEvent.click(previewBtn);

    await waitFor(() =>
      expect(backend.commandCalls("preview_greet_prompt")).toHaveLength(1),
    );
    expect(backend.commandCalls("preview_greet_prompt")[0].args).toEqual({
      jobId: "boss:9001",
      promptOverride: "自定义开场白提示词 {{job_content}}",
      templateTextOverride: null,
      profileId: "profile-rust",
    });

    expect(
      await screen.findByText(/我的项目经验与岗位要求十分匹配/),
    ).toBeInTheDocument();
    expect(screen.getByText("通过")).toBeInTheDocument();
    expect(screen.getByText("128 ms")).toBeInTheDocument();
    expect(screen.getByText(/轨迹 · trace-greet-1/)).toBeInTheDocument();
  });

  it("supports static template mode and text-only A/B variants without LLM and invokes onOpenAgentTraces on trace link click", async () => {
    const backend = setupBackend({
      jobs: [makeSampleJob()],
    });
    const onOpenAgentTraces = vi.fn();
    const staticGreet: GreetConfig = {
      enable_llm: false,
      reply_prompt: "不应传给静态模式",
      default_template: [
        { resource_type: "Text", content: "您好，我是专注 Rust 的后端工程师", enabled: true },
      ],
      variants: [
        {
          id: "var-text-only",
          name: "纯话术变体",
          enabled: true,
          reply_prompt: null,
          template_text: "您好，看到贵司岗位方向很匹配，期待沟通",
        },
      ],
    };

    const { rerender } = render(
      <Form initialValues={{ greet_config: staticGreet }}>
        <GreetConfigSection
          config={staticGreet}
          activeProfileId="profile-static"
          resumeContextEnabled={false}
          llmActive={false}
          llmConfigured={false}
          onOpenLlmConfig={vi.fn()}
          onOpenAgentTraces={onOpenAgentTraces}
          updateGreet={vi.fn()}
          updateGreetDefaultResource={vi.fn()}
          addGreetDefaultResource={vi.fn()}
          moveGreetDefaultResource={vi.fn()}
          removeGreetDefaultResource={vi.fn()}
        />
      </Form>,
    );

    fireEvent.click(screen.getByText("试跑预览"));
    await waitFor(() =>
      expect(backend.commandCalls("job_list_with_status")).toHaveLength(1),
    );

    // Static template mode runs even when llmActive === false
    const previewBtn = await screen.findByRole("button", { name: /试跑开场白/ });
    await waitFor(() => expect(previewBtn).not.toBeDisabled());
    fireEvent.click(previewBtn);

    await waitFor(() =>
      expect(backend.commandCalls("preview_greet_prompt")).toHaveLength(1),
    );
    expect(backend.commandCalls("preview_greet_prompt")[0].args).toEqual({
      jobId: "boss:9001",
      promptOverride: null,
      templateTextOverride: "您好，我是专注 Rust 的后端工程师",
      profileId: "profile-static",
    });

    // Clickable trace link opens AI traces tab
    const traceLink = await screen.findByRole("button", { name: "查看 AI 轨迹" });
    fireEvent.click(traceLink);
    expect(onOpenAgentTraces).toHaveBeenCalledTimes(1);

    // AI mode enabled but !llmActive: selecting a text-only A/B variant still allows preview with templateTextOverride
    const llmModeWithTextVariant: GreetConfig = {
      enable_llm: true,
      reply_prompt: "AI 提示词",
      default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      variants: staticGreet.variants,
    };
    rerender(
      <Form initialValues={{ greet_config: llmModeWithTextVariant }}>
        <GreetConfigSection
          config={llmModeWithTextVariant}
          activeProfileId="profile-static"
          resumeContextEnabled
          llmActive={false}
          llmConfigured={false}
          onOpenLlmConfig={vi.fn()}
          onOpenAgentTraces={onOpenAgentTraces}
          updateGreet={vi.fn()}
          updateGreetDefaultResource={vi.fn()}
          addGreetDefaultResource={vi.fn()}
          moveGreetDefaultResource={vi.fn()}
          removeGreetDefaultResource={vi.fn()}
        />
      </Form>,
    );

    // Default AI mode without LLM should be disabled
    expect(screen.getByRole("button", { name: /试跑开场白/ })).toBeDisabled();

    // Pick text-only variant -> button enables and sends templateTextOverride
    const variantSelect = screen.getByRole("combobox", { name: "选择试跑变体" });
    fireEvent.mouseDown(variantSelect);
    const variantOption = await screen.findByText("纯话术变体", {
      selector: ".ant-select-item-option-content",
    });
    fireEvent.click(variantOption);

    await waitFor(() =>
      expect(screen.getByRole("button", { name: /试跑开场白/ })).not.toBeDisabled(),
    );
    fireEvent.click(screen.getByRole("button", { name: /试跑开场白/ }));

    await waitFor(() =>
      expect(backend.commandCalls("preview_greet_prompt")).toHaveLength(2),
    );
    expect(backend.commandCalls("preview_greet_prompt")[1].args).toEqual({
      jobId: "boss:9001",
      promptOverride: null,
      templateTextOverride: "您好，看到贵司岗位方向很匹配，期待沟通",
      profileId: "profile-static",
    });
  });

  it("resets stale selectedVariantId and previewResult when activeProfileId or variant IDs change", async () => {
    const backend = setupBackend({
      jobs: [makeSampleJob()],
    });
    const profileAGreet: GreetConfig = {
      enable_llm: true,
      reply_prompt: "方案 A 默认提示词",
      default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      variants: [
        {
          id: "var-a",
          name: "方案 A 变体",
          enabled: true,
          reply_prompt: "方案 A 变体提示词",
          template_text: null,
        },
      ],
    };
    const profileBGreet: GreetConfig = {
      enable_llm: true,
      reply_prompt: "方案 B 默认提示词",
      default_template: [{ resource_type: "LLM", content: "", enabled: true }],
      variants: [
        {
          id: "var-b",
          name: "方案 B 变体",
          enabled: true,
          reply_prompt: "方案 B 变体提示词",
          template_text: null,
        },
      ],
    };

    const { rerender } = render(
      <Form initialValues={{ greet_config: profileAGreet }}>
        <GreetConfigSection
          config={profileAGreet}
          activeProfileId="profile-a"
          resumeContextEnabled
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          updateGreet={vi.fn()}
          updateGreetDefaultResource={vi.fn()}
          addGreetDefaultResource={vi.fn()}
          moveGreetDefaultResource={vi.fn()}
          removeGreetDefaultResource={vi.fn()}
        />
      </Form>,
    );

    fireEvent.click(screen.getByText("试跑预览"));
    await waitFor(() =>
      expect(backend.commandCalls("job_list_with_status")).toHaveLength(1),
    );

    // Select var-a and run preview
    fireEvent.mouseDown(screen.getByRole("combobox", { name: "选择试跑变体" }));
    fireEvent.click(
      await screen.findByText("方案 A 变体", {
        selector: ".ant-select-item-option-content",
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: /试跑开场白/ }));
    expect(await screen.findByText(/轨迹 · trace-greet-1/)).toBeInTheDocument();

    // Switch activeProfileId -> stale previewResult cleared and selectedVariantId resets to default
    rerender(
      <Form initialValues={{ greet_config: profileBGreet }}>
        <GreetConfigSection
          config={profileBGreet}
          activeProfileId="profile-b"
          resumeContextEnabled
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          updateGreet={vi.fn()}
          updateGreetDefaultResource={vi.fn()}
          addGreetDefaultResource={vi.fn()}
          moveGreetDefaultResource={vi.fn()}
          removeGreetDefaultResource={vi.fn()}
        />
      </Form>,
    );

    await waitFor(() =>
      expect(screen.queryByText(/轨迹 · trace-greet-1/)).not.toBeInTheDocument(),
    );

    // Running preview now uses profile B default prompt, not stale var-a
    fireEvent.click(screen.getByRole("button", { name: /试跑开场白/ }));
    await waitFor(() =>
      expect(backend.commandCalls("preview_greet_prompt")).toHaveLength(2),
    );
    expect(backend.commandCalls("preview_greet_prompt")[1].args).toEqual({
      jobId: "boss:9001",
      promptOverride: "方案 B 默认提示词",
      templateTextOverride: null,
      profileId: "profile-b",
    });

    // Removing the currently selected variant externally also resets selection & clears previewResult
    fireEvent.mouseDown(screen.getByRole("combobox", { name: "选择试跑变体" }));
    fireEvent.click(
      await screen.findByText("方案 B 变体", {
        selector: ".ant-select-item-option-content",
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: /试跑开场白/ }));
    expect(await screen.findByText(/轨迹 · trace-greet-3/)).toBeInTheDocument();

    const profileBWithoutVarB: GreetConfig = {
      ...profileBGreet,
      variants: [],
    };
    rerender(
      <Form initialValues={{ greet_config: profileBWithoutVarB }}>
        <GreetConfigSection
          config={profileBWithoutVarB}
          activeProfileId="profile-b"
          resumeContextEnabled
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          updateGreet={vi.fn()}
          updateGreetDefaultResource={vi.fn()}
          addGreetDefaultResource={vi.fn()}
          moveGreetDefaultResource={vi.fn()}
          removeGreetDefaultResource={vi.fn()}
        />
      </Form>,
    );

    await waitFor(() =>
      expect(screen.queryByText(/轨迹 · trace-greet-3/)).not.toBeInTheDocument(),
    );
  });
});

describe("ReplyConfigSection prompt preview playground", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("runs read-only preview_reply_prompt and displays decision action tag, reply, reason, latency, and clickable trace link", async () => {
    const backend = setupBackend({
      jobs: [makeSampleJob()],
    });
    const onOpenAgentTraces = vi.fn();
    const replay: ReplayConfig = {
      ...createDefaultAppConfig().replay_config,
      enable_llm: true,
      reply_prompt: "自定义回复提示词",
      background_context: "偏好远程，重点关注分布式系统",
      max_reply_chars: 180,
    };

    const { rerender } = render(
      <Form initialValues={{ replay_config: replay }}>
        <ReplyConfigSection
          config={replay}
          activeProfileId="profile-rust"
          resumeContextEnabled
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          onOpenAgentTraces={onOpenAgentTraces}
          onGoRuntime={vi.fn()}
          updateReplay={vi.fn()}
          updateReplyTemplate={vi.fn()}
          addReplyTemplate={vi.fn()}
          removeReplyTemplate={vi.fn()}
          updateReplyResource={vi.fn()}
          addReplyResource={vi.fn()}
          removeReplyResource={vi.fn()}
        />
      </Form>,
    );

    fireEvent.click(screen.getByText("试跑预览"));
    await waitFor(() =>
      expect(backend.commandCalls("job_list_with_status")).toHaveLength(1),
    );

    const hrInput = await screen.findByLabelText("模拟 HR 消息");
    fireEvent.change(hrInput, {
      target: { value: "您好，方便发一份最新简历吗？" },
    });

    const runBtn = screen.getByRole("button", { name: /试跑回复决策/ });
    await waitFor(() => expect(runBtn).not.toBeDisabled());
    fireEvent.click(runBtn);

    await waitFor(() =>
      expect(backend.commandCalls("preview_reply_prompt")).toHaveLength(1),
    );
    expect(backend.commandCalls("preview_reply_prompt")[0].args).toEqual({
      jobId: "boss:9001",
      hrMessage: "您好，方便发一份最新简历吗？",
      promptOverride: "自定义回复提示词",
      profileId: "profile-rust",
      backgroundContextOverride: "偏好远程，重点关注分布式系统",
      maxReplyCharsOverride: 180,
    });

    expect(await screen.findByText("回复并附简历")).toBeInTheDocument();
    expect(screen.getByText(/已附上我的最新简历/)).toBeInTheDocument();
    expect(screen.getByText(/对方明确索要简历/)).toBeInTheDocument();
    expect(screen.getByText("164 ms")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "查看 AI 轨迹" }));
    expect(onOpenAgentTraces).toHaveBeenCalledTimes(1);

    // Switching activeProfileId resets stale reply previewResult
    rerender(
      <Form initialValues={{ replay_config: replay }}>
        <ReplyConfigSection
          config={replay}
          activeProfileId="profile-go"
          resumeContextEnabled
          llmActive
          llmConfigured
          onOpenLlmConfig={vi.fn()}
          onOpenAgentTraces={onOpenAgentTraces}
          onGoRuntime={vi.fn()}
          updateReplay={vi.fn()}
          updateReplyTemplate={vi.fn()}
          addReplyTemplate={vi.fn()}
          removeReplyTemplate={vi.fn()}
          updateReplyResource={vi.fn()}
          addReplyResource={vi.fn()}
          removeReplyResource={vi.fn()}
        />
      </Form>,
    );

    await waitFor(() =>
      expect(screen.queryByText(/已附上我的最新简历/)).not.toBeInTheDocument(),
    );
  });

  it("allows running preview_reply_prompt in template mode even when llmActive is false", async () => {
    const backend = setupBackend({
      jobs: [makeSampleJob()],
    });
    const templateReplay: ReplayConfig = {
      ...createDefaultAppConfig().replay_config,
      enable_llm: false,
      enable_template_reply: true,
      background_context: "可随时沟通",
      max_reply_chars: 150,
      templates: [
        {
          regex_rule: { name: "要简历", pattern: "简历", limit: 5 },
          content: [{ resource_type: "Text", content: "好的，马上发您简历" }],
        },
      ],
    };

    render(
      <Form initialValues={{ replay_config: templateReplay }}>
        <ReplyConfigSection
          config={templateReplay}
          activeProfileId="profile-tpl"
          resumeContextEnabled={false}
          llmActive={false}
          llmConfigured={false}
          onOpenLlmConfig={vi.fn()}
          onGoRuntime={vi.fn()}
          updateReplay={vi.fn()}
          updateReplyTemplate={vi.fn()}
          addReplyTemplate={vi.fn()}
          removeReplyTemplate={vi.fn()}
          updateReplyResource={vi.fn()}
          addReplyResource={vi.fn()}
          removeReplyResource={vi.fn()}
        />
      </Form>,
    );

    fireEvent.click(screen.getByText("试跑预览"));
    await waitFor(() =>
      expect(backend.commandCalls("job_list_with_status")).toHaveLength(1),
    );

    const hrInput = await screen.findByLabelText("模拟 HR 消息");
    fireEvent.change(hrInput, {
      target: { value: "请发一份简历看看" },
    });

    const runBtn = screen.getByRole("button", { name: /试跑回复决策/ });
    await waitFor(() => expect(runBtn).not.toBeDisabled());
    fireEvent.click(runBtn);

    await waitFor(() =>
      expect(backend.commandCalls("preview_reply_prompt")).toHaveLength(1),
    );
    expect(backend.commandCalls("preview_reply_prompt")[0].args).toEqual({
      jobId: "boss:9001",
      hrMessage: "请发一份简历看看",
      promptOverride: null,
      profileId: "profile-tpl",
      backgroundContextOverride: "可随时沟通",
      maxReplyCharsOverride: 150,
    });
  });
});
