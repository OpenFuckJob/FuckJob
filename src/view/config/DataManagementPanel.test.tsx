import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/event", async () => (await import("@/test/fakeTauriBackend")).tauriEventMock);
vi.mock("@tauri-apps/plugin-dialog", async () => (await import("@/test/fakeTauriBackend")).tauriDialogMock);

import { DataManagementPanel } from "./DataManagementPanel";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { JobListItem } from "@/types/job-detail";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1",
    platform: "boss",
    title: "Rust 桌面工程师",
    company_name: "星辰科技",
    detail: "Tauri 2 + Rust 研发",
    salary: "35-50K",
    location: "北京",
    source_url: "https://www.zhipin.com/job_detail/1.html",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 10:00:00",
    resume_sent_at: "2026-12-01 10:05:00",
    updated_at: "2026-12-01 10:10:00",
    communication_status: "replied",
    effective_stage: "replied",
    ...overrides,
  };
}

afterEach(() => {
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

describe("DataManagementPanel (.fjbackup export & import lifecycle)", () => {
  it("exports .fjbackup bundle with/without config and handles save cancellation or failure", async () => {
    const backend = setupBackend({
      jobs: [makeJob({ id: "boss:1" }), makeJob({ id: "liepin:2", platform: "liepin" })],
      nextSavePath: null,
    });

    render(<DataManagementPanel />);

    // Cancel save dialog -> 0 export_data_bundle calls
    fireEvent.click(screen.getByRole("button", { name: /导出备份/ }));
    await waitFor(() => expect(backend.commandCalls("export_data_bundle")).toHaveLength(0));

    // Export without config
    backend.setNextSavePath("/tmp/export-no-cfg.fjbackup");
    fireEvent.click(screen.getByRole("button", { name: /导出备份/ }));
    await waitFor(() => expect(backend.commandCalls("export_data_bundle")).toHaveLength(1));
    expect(backend.commandCalls("export_data_bundle")[0].args).toEqual({
      path: "/tmp/export-no-cfg.fjbackup",
      includeConfig: false,
    });
    expect(
      await screen.findByText("数据打包导出成功！包含 2 条岗位数据。"),
    ).toBeInTheDocument();
    expect(backend.state.bundles["/tmp/export-no-cfg.fjbackup"].manifest.version).toBe("1.0");
    expect(backend.state.bundles["/tmp/export-no-cfg.fjbackup"].manifest.includes_config).toBe(
      false,
    );
    expect(backend.state.bundles["/tmp/export-no-cfg.fjbackup"].manifest.stats).toEqual({
      job_details_count: 2,
      chat_messages_count: 0,
      interview_analyses_count: 0,
      user_resumes_count: 1,
      job_profile_snapshots_count: 1,
      manual_reviews_count: 0,
      auto_reply_logs_count: 0,
      processed_job_ids_count: 0,
      company_history_count: 0,
      llm_usage_records_count: 0,
      decision_audit_records_count: 0,
      task_history_records_count: 0,
    });

    // Toggle "包含应用配置" and export with config
    fireEvent.click(screen.getByRole("checkbox", { name: /包含应用配置/ }));
    backend.setNextSavePath("/tmp/export-with-cfg.fjbackup");
    fireEvent.click(screen.getByRole("button", { name: /导出备份/ }));
    await waitFor(() => expect(backend.commandCalls("export_data_bundle")).toHaveLength(2));
    expect(backend.commandCalls("export_data_bundle")[1].args).toEqual({
      path: "/tmp/export-with-cfg.fjbackup",
      includeConfig: true,
    });
    expect(backend.state.bundles["/tmp/export-with-cfg.fjbackup"].manifest.includes_config).toBe(
      true,
    );

    // Export error recovery
    backend.failNextCommand("export_data_bundle", "磁盘空间不足");
    fireEvent.click(screen.getByRole("button", { name: /导出备份/ }));
    expect(await screen.findByText("导出数据失败: 磁盘空间不足")).toBeInTheDocument();
  });

  it("T1-CF18-05: inspects .fjbackup modal, switches to Overwrite, directly invokes import_data_bundle without secondary confirm, and renders ImportResultStats", async () => {
    const onConfigImported = vi.fn().mockResolvedValue(undefined);
    const backupConfig = createDefaultAppConfig();
    backupConfig.job_filter_config.query = "迁移后岗位";

    const backend = setupBackend({
      jobs: [makeJob({ id: "boss:local-only", title: "本地旧岗位" })],
      nextOpenPath: "/tmp/b.fjbackup",
      bundles: {
        "/tmp/b.fjbackup": {
          manifest: {
            version: "1.0",
            app_version: "0.2.1",
            exported_at: "2026-12-02 10:00:00",
            stats: {
              job_details_count: 2,
              chat_messages_count: 3,
              interview_analyses_count: 1,
              user_resumes_count: 1,
              job_profile_snapshots_count: 2,
              manual_reviews_count: 4,
              auto_reply_logs_count: 5,
              processed_job_ids_count: 6,
              company_history_count: 7,
              llm_usage_records_count: 8,
              decision_audit_records_count: 9,
              task_history_records_count: 10,
            },
            includes_config: true,
          },
          jobs: [
            makeJob({ id: "boss:10", title: "备份岗位A" }),
            makeJob({ id: "boss:11", title: "备份岗位B" }),
          ],
          analyses: {},
          chatsByJob: {
            "boss:10": [
              {
                id: "m1",
                job_id: "boss:10",
                mid: 1,
                received: true,
                text: "约个时间聊聊",
                time: Date.now() - 1000,
                from_name: "HR",
              },
              {
                id: "m2",
                job_id: "boss:10",
                mid: 2,
                received: false,
                text: "好的",
                time: Date.now() - 500,
                from_name: "我",
              },
              {
                id: "m3",
                job_id: "boss:11",
                mid: 3,
                received: true,
                text: "发份简历",
                time: Date.now(),
                from_name: "HR",
              },
            ],
          },
          decisionAudits: [],
          llmUsage: {
            days: 7,
            total_calls: 0,
            total_prompt_tokens: 0,
            total_completion_tokens: 0,
            total_tokens: 0,
            total_cost_cny: 0,
            today_tokens: 0,
            today_cost_cny: 0,
            daily_budget_cny: null,
            budget_exceeded: false,
            daily: [],
            by_task: [],
            by_model: [],
          },
          config: backupConfig,
        },
      },
    });

    render(<DataManagementPanel onConfigImported={onConfigImported} />);

    fireEvent.click(screen.getByRole("button", { name: /选择备份文件/ }));
    await waitFor(() => expect(backend.commandCalls("inspect_data_bundle")).toHaveLength(1));
    expect(backend.commandCalls("inspect_data_bundle")[0].args).toEqual({
      path: "/tmp/b.fjbackup",
    });

    const dialog = await screen.findByRole("dialog", { name: /导入备份确认/ });
    expect(within(dialog).getByText("2026-12-02 10:00:00 · OfferFlow v0.2.1")).toBeInTheDocument();
    expect(within(dialog).getByText("2 条")).toBeInTheDocument();
    expect(within(dialog).getByText("3 条")).toBeInTheDocument();
    expect(within(dialog).getByText("1 条")).toBeInTheDocument();
    expect(within(dialog).getByText("待人工处理")).toBeInTheDocument();
    expect(within(dialog).getByText("4 条")).toBeInTheDocument();
    expect(within(dialog).getByText("自动回复记录")).toBeInTheDocument();
    expect(within(dialog).getByText("5 条")).toBeInTheDocument();
    expect(within(dialog).getByText("已处理岗位")).toBeInTheDocument();
    expect(within(dialog).getByText("6 条")).toBeInTheDocument();
    expect(within(dialog).getByText("公司冷却记录")).toBeInTheDocument();
    expect(within(dialog).getByText("7 条")).toBeInTheDocument();
    expect(within(dialog).getByText("模型用量记录")).toBeInTheDocument();
    expect(within(dialog).getByText("8 条")).toBeInTheDocument();
    expect(within(dialog).getByText("决策审计")).toBeInTheDocument();
    expect(within(dialog).getByText("9 条")).toBeInTheDocument();
    expect(within(dialog).getByText("任务历史")).toBeInTheDocument();
    expect(within(dialog).getByText("10 条")).toBeInTheDocument();

    // Config checkbox defaults to checked when includes_config === true
    const restoreCfgCheckbox = within(dialog).getByRole("checkbox", {
      name: /同时恢复应用配置/,
    });
    expect(restoreCfgCheckbox).toBeChecked();

    // Switch strategy from merge to overwrite
    fireEvent.click(within(dialog).getByRole("radio", { name: /覆盖恢复/ }));

    // Confirm import directly invokes import_data_bundle (no secondary Popconfirm)
    fireEvent.click(within(dialog).getByRole("button", { name: /确认导入/ }));

    await waitFor(() => expect(backend.commandCalls("import_data_bundle")).toHaveLength(1));
    expect(backend.commandCalls("import_data_bundle")[0].args).toEqual({
      path: "/tmp/b.fjbackup",
      strategy: "overwrite",
      importConfig: true,
    });
    expect(onConfigImported).toHaveBeenCalledTimes(1);
    const expectedSummary =
      "已恢复岗位 2 条 · 聊天记录 3 条 · 历史简历 1 个 · 求职方案快照 2 个 · 待人工处理 4 条 · 自动回复记录 5 条 · 已处理岗位 6 条 · 公司冷却记录 7 条 · 模型用量记录 8 条 · 决策审计 9 条 · 任务历史 10 条";
    expect(
      await screen.findByText(`数据导入恢复成功 · ${expectedSummary}`),
    ).toBeInTheDocument();
    expect(screen.getByText("最近导入结果")).toBeInTheDocument();
    expect(screen.getByText(expectedSummary)).toBeInTheDocument();
    expect(backend.state.jobs.map((j) => j.id)).toEqual(["boss:10", "boss:11"]);
    expect(backend.state.config.job_filter_config.query).toBe("迁移后岗位");
  });

  it("T4-10: supports full export -> clean workspace -> Merge vs Overwrite migration and error recovery without mutating local data", async () => {
    const onConfigImported = vi.fn().mockResolvedValue(undefined);
    const sourceConfig = createDefaultAppConfig();
    sourceConfig.job_filter_config.query = "Rust 架构师";
    sourceConfig.notification_config = {
      ...sourceConfig.notification_config!,
      enable_daily_digest: true,
    };

    const backend = setupBackend({
      config: sourceConfig,
      jobs: [
        makeJob({ id: "boss:1", title: "源岗位1" }),
        makeJob({ id: "boss:2", title: "源岗位2" }),
      ],
      chatsByJob: {
        "boss:1": [
          {
            id: "c1",
            job_id: "boss:1",
            mid: 1,
            received: true,
            text: "欢迎投递",
            time: Date.now(),
            from_name: "HR",
          },
        ],
      },
      decisionAudits: [
        {
          id: "audit-1",
          job_id: "boss:skip-1",
          platform: "boss",
          title: "外包岗位",
          company_name: "外包公司",
          salary: "15K",
          outcome: "skipped",
          category: "keyword",
          reason: "命中排除词",
          matched_rule: "外包",
          created_at: Date.now(),
        },
      ],
      nextSavePath: "/tmp/migration.fjbackup",
    });

    render(<DataManagementPanel onConfigImported={onConfigImported} />);

    // 1. Export full bundle including config
    fireEvent.click(screen.getByRole("checkbox", { name: /包含应用配置/ }));
    fireEvent.click(screen.getByRole("button", { name: /导出备份/ }));
    await waitFor(() => expect(backend.commandCalls("export_data_bundle")).toHaveLength(1));

    // 2. Simulate new machine / clean local state with 1 existing job ("boss:1" stale + "boss:local")
    backend.state.jobs = [
      makeJob({ id: "boss:1", title: "旧标题" }),
      makeJob({ id: "boss:local", title: "新机已有岗位" }),
    ];
    backend.state.chatsByJob = {};
    backend.state.decisionAudits = [];

    // 3. Corrupt / ZIP-bomb inspect error leaves modal closed and local jobs intact
    backend.setNextOpenPath("/tmp/corrupt.fjbackup");
    backend.failNextCommand("inspect_data_bundle", "备份文件条目大小超出安全上限");
    fireEvent.click(screen.getByRole("button", { name: /选择备份文件/ }));
    expect(
      await screen.findByText("读取备份文件失败: 备份文件条目大小超出安全上限"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("dialog", { name: /导入备份确认/ })).not.toBeInTheDocument();
    expect(backend.state.jobs.map((j) => j.id)).toEqual(["boss:1", "boss:local"]);

    // 4. Valid inspect -> import_data_bundle failure preserves local state & keeps modal open
    backend.setNextOpenPath("/tmp/migration.fjbackup");
    fireEvent.click(screen.getByRole("button", { name: /选择备份文件/ }));
    const dialog = await screen.findByRole("dialog", { name: /导入备份确认/ });

    // Uncheck "同时恢复应用配置" and use default Merge strategy
    const cfgToggle = within(dialog).getByRole("checkbox", { name: /同时恢复应用配置/ });
    fireEvent.click(cfgToggle);
    expect(cfgToggle).not.toBeChecked();

    backend.failNextCommand("import_data_bundle", "UserResumes 校验失败");
    fireEvent.click(within(dialog).getByRole("button", { name: /确认导入/ }));
    expect(await screen.findByText("数据导入失败: UserResumes 校验失败")).toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: /导入备份确认/ })).toBeInTheDocument();
    expect(backend.state.jobs.find((j) => j.id === "boss:1")?.title).toBe("旧标题");

    // 5. Retry Merge import -> succeeds with added=1, updated=1, chat_messages_added=1, decision_audit_records_added=1, config_imported=false
    fireEvent.click(within(dialog).getByRole("button", { name: /确认导入/ }));
    const expectedMergeSummary =
      "新增岗位 1 条 · 更新岗位 1 条 · 新增聊天记录 1 条 · 历史简历 1 个 · 求职方案快照 1 个 · 决策审计 1 条";
    await waitFor(() =>
      expect(
        screen.getByText(`数据导入恢复成功 · ${expectedMergeSummary}`),
      ).toBeInTheDocument(),
    );
    expect(screen.getByText(expectedMergeSummary)).toBeInTheDocument();
    expect(backend.commandCalls("import_data_bundle")[1].args).toEqual({
      path: "/tmp/migration.fjbackup",
      strategy: "merge",
      importConfig: false,
    });
    expect(onConfigImported).not.toHaveBeenCalled();
    expect(backend.state.jobs.map((j) => j.id)).toEqual(["boss:1", "boss:local", "boss:2"]);
  });

  it("hides restore-config checkbox when backup does not include config", async () => {
    const backend = setupBackend({
      nextOpenPath: "/tmp/data-only.fjbackup",
      bundles: {
        "/tmp/data-only.fjbackup": {
          manifest: {
            version: "1.0",
            app_version: "0.2.1",
            exported_at: "2026-12-02 11:00:00",
            stats: {
              job_details_count: 1,
              chat_messages_count: 0,
              interview_analyses_count: 0,
              user_resumes_count: 0,
              job_profile_snapshots_count: 1,
            },
            includes_config: false,
          },
          jobs: [makeJob({ id: "boss:99" })],
          analyses: {},
          chatsByJob: {},
          decisionAudits: [],
          llmUsage: {
            days: 7,
            total_calls: 0,
            total_prompt_tokens: 0,
            total_completion_tokens: 0,
            total_tokens: 0,
            total_cost_cny: 0,
            today_tokens: 0,
            today_cost_cny: 0,
            daily_budget_cny: null,
            budget_exceeded: false,
            daily: [],
            by_task: [],
            by_model: [],
          },
        },
      },
    });

    render(<DataManagementPanel />);
    fireEvent.click(screen.getByRole("button", { name: /选择备份文件/ }));
    const dialog = await screen.findByRole("dialog", { name: /导入备份确认/ });
    expect(
      within(dialog).queryByRole("checkbox", { name: /同时恢复应用配置/ }),
    ).not.toBeInTheDocument();

    fireEvent.click(within(dialog).getByRole("button", { name: /确认导入/ }));
    await waitFor(() => expect(backend.commandCalls("import_data_bundle")).toHaveLength(1));
    expect(await screen.findByText(/数据导入恢复成功/)).toBeInTheDocument();
    expect(backend.commandCalls("import_data_bundle")[0].args).toEqual({
      path: "/tmp/data-only.fjbackup",
      strategy: "merge",
      importConfig: false,
    });
  });
});
