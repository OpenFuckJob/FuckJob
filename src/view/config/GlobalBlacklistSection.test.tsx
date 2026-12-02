import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/export-file", () => ({
  exportTextFile: vi.fn().mockResolvedValue("saved"),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { exportTextFile } from "@/lib/export-file";
import { GlobalBlacklistSection } from "./GlobalBlacklistSection";
import type { AppRuntimeConfig } from "@/types/app-config";

afterEach(cleanup);

function makeConfig(): AppRuntimeConfig {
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
      exclude_keywords: ["外包"],
      company_keywords: [],
      company_exclude_keywords: ["软通动力"],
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
    greet_config: { enable_llm: false, reply_prompt: null, default_template: [] },
    replay_config: {
      enable_template_reply: false,
      templates: [],
      enable_llm: false,
      reply_prompt: null,
      background_context: null,
      enable_auto_send_resume: false,
      max_auto_replies: 5,
      max_reply_chars: 200,
      dry_run: false,
    },
    browser_config: {
      user_data_dir: "/Users/alice/secret-browser",
      chrome_exe_path: null,
      max_parallel_tasks: 3,
    },
    resume_config: {
      inject_llm_context: false,
      resume_path: "/Users/alice/secret-resume.pdf",
      resume_content: "机密简历内容",
      liepin_attachment_resume_name: null,
      boss_attachment_resume_name: null,
    },
    global_company_blacklist: ["中软国际"],
  };
}

describe("GlobalBlacklistSection", () => {
  it("renders count with middot and merges batch-imported companies without duplicates", async () => {
    const updateGlobalCompanyBlacklist = vi.fn();
    const importRulePack = vi.fn(() => ({ ok: true, message: "ok" }));

    render(
      <GlobalBlacklistSection
        config={makeConfig()}
        updateGlobalCompanyBlacklist={updateGlobalCompanyBlacklist}
        importRulePack={importRulePack}
      />,
    );

    expect(screen.getByText("全局屏蔽公司 · 1")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /批量导入/ }));
    const textarea = await screen.findByPlaceholderText(
      "每行一家公司，或用逗号、顿号分隔，也支持 CSV 首列",
    );
    fireEvent.change(textarea, {
      target: { value: '公司名,备注\n中软国际,已有\n"Acme, Inc.",外包\n博彦科技,驻场' },
    });

    expect(screen.getByText("已识别 3 家 · 新增 2 家")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "合并导入" }));

    expect(updateGlobalCompanyBlacklist).toHaveBeenCalledWith([
      "中软国际",
      "Acme, Inc.",
      "博彦科技",
    ]);
  });

  it("exports sanitized rule pack JSON and handles invalid/valid rule pack imports", async () => {
    const updateGlobalCompanyBlacklist = vi.fn();
    const importRulePack = vi
      .fn()
      .mockReturnValueOnce({ ok: false, message: "规则包 JSON 格式无效" })
      .mockReturnValueOnce({ ok: true, message: "已增量合并 3 条规则与黑名单配置" });

    render(
      <GlobalBlacklistSection
        config={makeConfig()}
        updateGlobalCompanyBlacklist={updateGlobalCompanyBlacklist}
        importRulePack={importRulePack}
      />,
    );

    // Open dropdown -> export
    fireEvent.click(screen.getByRole("button", { name: /规则包/ }));
    fireEvent.click(await screen.findByText("导出脱敏规则包"));

    const exportTitle = await screen.findByText("脱敏规则包");
    expect(exportTitle).toBeInTheDocument();
    const exportedTextareas = screen.getAllByRole("textbox");
    const jsonBox = exportedTextareas.find(
      (el) => (el as HTMLTextAreaElement).value.includes("offerflow-rule-pack"),
    ) as HTMLTextAreaElement;
    expect(jsonBox).toBeDefined();
    expect(jsonBox.value).not.toContain("机密简历内容");
    expect(jsonBox.value).not.toContain("/Users/alice");

    // Close export modal and test import error then success
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: /规则包/ }));
    fireEvent.click(await screen.findByText("导入规则包"));

    const importInput = await screen.findByPlaceholderText(
      "粘贴 OfferFlow 脱敏规则包 JSON，或从本地选择文件",
    );
    fireEvent.change(importInput, { target: { value: "{bad" } });
    fireEvent.click(screen.getByRole("button", { name: "增量合并" }));

    await waitFor(() =>
      expect(screen.getByText("规则包 JSON 格式无效")).toBeInTheDocument(),
    );

    fireEvent.change(importInput, {
      target: { value: '{"format":"offerflow-rule-pack","version":1}' },
    });
    fireEvent.click(screen.getByRole("button", { name: "增量合并" }));

    expect(importRulePack).toHaveBeenCalledTimes(2);
  });

  it("exports blacklist .txt and rule-pack .json through exportTextFile", async () => {
    vi.mocked(exportTextFile).mockClear();

    render(
      <GlobalBlacklistSection
        config={makeConfig()}
        updateGlobalCompanyBlacklist={vi.fn()}
        importRulePack={vi.fn(() => ({ ok: true, message: "ok" }))}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: /规则包/ }));
    fireEvent.click(await screen.findByText("导出屏蔽名单"));

    await waitFor(() =>
      expect(exportTextFile).toHaveBeenCalledWith(
        expect.objectContaining({
          defaultFilename: "offerflow-company-blacklist.txt",
          content: "中软国际\n",
          filters: [{ name: "文本文件", extensions: ["txt"] }],
        }),
      ),
    );

    fireEvent.click(screen.getByRole("button", { name: /规则包/ }));
    fireEvent.click(await screen.findByText("导出脱敏规则包"));
    await screen.findByText("脱敏规则包");

    fireEvent.click(screen.getByRole("button", { name: /下载文件/ }));

    await waitFor(() =>
      expect(exportTextFile).toHaveBeenCalledWith(
        expect.objectContaining({
          defaultFilename: "offerflow-rule-pack.json",
          filters: [{ name: "JSON 文件", extensions: ["json"] }],
        }),
      ),
    );
  });
});
