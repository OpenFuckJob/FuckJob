import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Form, Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);

import { ResumeConfigSection } from "./ResumeConfigSection";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { ResumeConfig } from "@/types/app-config";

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
    const backend = setupBackend();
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
});
