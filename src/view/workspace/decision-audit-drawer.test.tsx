import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);

import { invoke } from "@tauri-apps/api/core";
import DecisionAuditDrawer from "./DecisionAuditDrawer";
import {
  bindFakeTauriBackend,
  createDefaultAppConfig,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import type { AgentTrace, DecisionAuditRecord } from "../../types/audit";
import type { CommandResult } from "../../types/command";

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.restoreAllMocks();
});

function makeRecord(overrides: Partial<DecisionAuditRecord> = {}): DecisionAuditRecord {
  return {
    id: "audit-1",
    job_id: "boss:1001",
    platform: "boss",
    title: "高级 Java 外包工程师（上海）",
    company_name: "星河外包科技",
    salary: "20-30K",
    location: "上海",
    source_url: "https://www.zhipin.com/job/1001",
    profile_id: "p1",
    task_id: "task-1",
    outcome: "skipped",
    category: "keyword",
    reason: "命中排除词：外包",
    matched_rule: "exclude_keywords:外包",
    ai_score: null,
    created_at: Date.now() - 120_000,
    ...overrides,
  };
}

describe("DecisionAuditDrawer", () => {
  beforeEach(() => {
    setupBackend();
  });

  it("T1-CF08-02: loads 4 records across boss/liepin & keyword/ai and filters by platform & category", async () => {
    const records: DecisionAuditRecord[] = [
      makeRecord({
        id: "audit-kw-boss",
        job_id: "boss:1001",
        platform: "boss",
        title: "Java 外包工程师",
        category: "keyword",
        outcome: "skipped",
      }),
      makeRecord({
        id: "audit-ai-liepin",
        job_id: "liepin:2001",
        platform: "liepin",
        title: "AI 解决方案架构师",
        company_name: "远景智联",
        outcome: "skipped",
        category: "ai",
        reason: "偏售前交付，与编码意向偏差较大",
        matched_rule: null,
        ai_score: 52,
      }),
      makeRecord({
        id: "audit-ai-boss",
        job_id: "boss:2002",
        platform: "boss",
        title: "纯算法研究员",
        company_name: "研究院",
        outcome: "skipped",
        category: "ai",
        reason: "偏研究岗",
        matched_rule: null,
        ai_score: 45,
      }),
      makeRecord({
        id: "audit-greeted",
        job_id: "boss:3001",
        platform: "boss",
        title: "资深前端工程师",
        company_name: "清风网络",
        outcome: "greeted",
        category: "greeted",
        reason: "通过筛选并完成打招呼",
        matched_rule: null,
        ai_score: 88,
      }),
    ];

    const backend = setupBackend({ decisionAudits: records });

    render(
      <DecisionAuditDrawer
        open
        onClose={vi.fn()}
        initialPlatform="liepin"
        initialCategory="ai"
      />,
    );

    await waitFor(() => {
      const calls = backend.commandCalls("list_decision_audit");
      expect(calls[0]?.args).toEqual({
        platform: "liepin",
        category: "ai",
        limit: 200,
      });
    });

    expect(await screen.findByText("AI 解决方案架构师")).toBeInTheDocument();
    expect(screen.getByText("AI 52")).toBeInTheDocument();
    expect(screen.getByText("偏售前交付，与编码意向偏差较大")).toBeInTheDocument();
    expect(screen.queryByText("Java 外包工程师")).not.toBeInTheDocument();
    expect(screen.queryByText("纯算法研究员")).not.toBeInTheDocument();

    // Switch platform filter to 全部 -> shows both AI records across boss & liepin
    fireEvent.click(screen.getByText("全部"));
    await waitFor(() =>
      expect(
        backend
          .commandCalls("list_decision_audit")
          .some((c) => {
            const a = c.args as { platform: string | null; category: string | null };
            return a.platform === null && a.category === "ai";
          }),
      ).toBe(true),
    );
    expect(await screen.findByText("纯算法研究员")).toBeInTheDocument();
    expect(screen.getByText("AI 解决方案架构师")).toBeInTheDocument();

    // Switch category filter to 已打招呼
    const select = screen.getByRole("combobox", { name: "筛选决策分类" });
    fireEvent.mouseDown(select);
    const greetedOption = await screen.findByTitle("已打招呼");
    fireEvent.click(greetedOption);

    await waitFor(() =>
      expect(
        backend
          .commandCalls("list_decision_audit")
          .some((c) => {
            const a = c.args as { platform: string | null; category: string | null };
            return a.platform === null && a.category === null;
          }),
      ).toBe(true),
    );
    expect(await screen.findByText("资深前端工程师")).toBeInTheDocument();
    expect(screen.queryByText("AI 解决方案架构师")).not.toBeInTheDocument();
  });

  it("T1-CF08-03, T1-CF08-04 & T3-13: supports 解除跳过 (removing processedJobIds), 拉黑公司, 加排除词, and 调规则", async () => {
    const rec = makeRecord({ id: "audit-123", job_id: "boss:123" });
    const backend = setupBackend({
      decisionAudits: [rec],
      processedJobIds: ["boss:123", "boss:other"],
    });
    const onBlacklistCompany = vi.fn().mockReturnValue({ ok: true });
    const onAddExcludeKeyword = vi.fn().mockReturnValue({ ok: true });
    const onAdjustRule = vi.fn();

    render(
      <DecisionAuditDrawer
        open
        onClose={vi.fn()}
        initialPlatform="boss"
        initialCategory="keyword"
        onBlacklistCompany={onBlacklistCompany}
        onAddExcludeKeyword={onAddExcludeKeyword}
        onAdjustRule={onAdjustRule}
      />,
    );

    expect(await screen.findByText("高级 Java 外包工程师（上海）")).toBeInTheDocument();
    expect(screen.getByText("命中 · exclude_keywords:外包")).toBeInTheDocument();

    // 调规则 (per-row) & 调整筛选规则 (header)
    fireEvent.click(screen.getByRole("button", { name: /调规则/ }));
    expect(onAdjustRule).toHaveBeenCalledWith("keyword");

    fireEvent.click(screen.getByRole("button", { name: /调整筛选规则/ }));
    expect(onAdjustRule).toHaveBeenCalledTimes(2);

    // 拉黑公司
    fireEvent.click(screen.getByRole("button", { name: /拉黑公司/ }));
    expect(onBlacklistCompany).toHaveBeenCalledWith("星河外包科技");
    expect(screen.getByRole("button", { name: /已拉黑/ })).toBeDisabled();

    // 加排除词 opens inline input prefilled with cleaned title core
    fireEvent.click(screen.getByRole("button", { name: /加排除词/ }));
    const excludeInput = screen.getByLabelText("新增排除词");
    expect(excludeInput).toHaveValue("高级 Java 外包工程师");
    fireEvent.change(excludeInput, { target: { value: "外包驻场" } });
    fireEvent.click(screen.getByRole("button", { name: /确\s*认/ }));
    expect(onAddExcludeKeyword).toHaveBeenCalledWith("外包驻场");

    // 解除跳过 invokes unskip_processed_job, deletes boss:123 from processedJobIds & removes row
    fireEvent.click(screen.getByRole("button", { name: /解除跳过/ }));
    await waitFor(() =>
      expect(backend.commandCalls("unskip_processed_job")).toHaveLength(1),
    );
    expect(backend.commandCalls("unskip_processed_job")[0].args).toEqual({
      jobId: "boss:123",
      auditId: "audit-123",
    });
    expect(backend.state.processedJobIds).toEqual(["boss:other"]);
    await waitFor(() =>
      expect(screen.queryByText("高级 Java 外包工程师（上海）")).not.toBeInTheDocument(),
    );
  });

  it("T2-CF08-01: rejects empty exclude keyword submission and avoids adding duplicate keywords or blacklisted companies", async () => {
    const initialCfg = createDefaultAppConfig();
    initialCfg.job_filter_config.exclude_keywords = ["外包"];
    initialCfg.global_company_blacklist = ["星河外包科技"];
    const backend = setupBackend({
      config: initialCfg,
      decisionAudits: [makeRecord()],
    });

    function DedupConfigHarness() {
      const [cfg, setCfg] = useState(backend.state.config);
      const handleAddExclude = (kw: string) => {
        const nextExclude = mergeUniqueKeywords(cfg.job_filter_config.exclude_keywords, [kw]);
        const nextCfg = {
          ...cfg,
          job_filter_config: { ...cfg.job_filter_config, exclude_keywords: nextExclude },
        };
        setCfg(nextCfg);
        void invoke("save_app_config", { config: nextCfg });
        return { ok: true };
      };
      const handleBlacklist = (company: string) => {
        const nextBlacklist = mergeUniqueKeywords(cfg.global_company_blacklist, [company]);
        const nextCfg = { ...cfg, global_company_blacklist: nextBlacklist };
        setCfg(nextCfg);
        void invoke("save_app_config", { config: nextCfg });
        return { ok: true };
      };
      return (
        <DecisionAuditDrawer
          open
          onClose={vi.fn()}
          onAddExcludeKeyword={handleAddExclude}
          onBlacklistCompany={handleBlacklist}
        />
      );
    }

    render(<DedupConfigHarness />);
    expect(await screen.findByText("高级 Java 外包工程师（上海）")).toBeInTheDocument();

    // Open inline exclude input and set empty string -> confirm button disabled
    fireEvent.click(screen.getByRole("button", { name: /加排除词/ }));
    const excludeInput = screen.getByLabelText("新增排除词");
    fireEvent.change(excludeInput, { target: { value: "   " } });
    const confirmBtn = screen.getByRole("button", { name: /确\s*认/ });
    expect(confirmBtn).toBeDisabled();
    fireEvent.keyDown(excludeInput, { key: "Enter" });
    expect(backend.commandCalls("save_app_config")).toHaveLength(0);

    // Submit existing keyword "外包" -> dedup keeps length 1
    fireEvent.change(excludeInput, { target: { value: "外包" } });
    expect(confirmBtn).not.toBeDisabled();
    fireEvent.click(confirmBtn);
    await waitFor(() => expect(backend.commandCalls("save_app_config")).toHaveLength(1));
    expect(backend.state.config.job_filter_config.exclude_keywords).toEqual(["外包"]);

    // Blacklist already-present company -> dedup keeps length 1
    fireEvent.click(screen.getByRole("button", { name: /拉黑公司/ }));
    await waitFor(() => expect(backend.commandCalls("save_app_config")).toHaveLength(2));
    expect(backend.state.config.global_company_blacklist).toEqual(["星河外包科技"]);
  });

  it("T2-CF08-04: handles 500 seeded DecisionAuditRecords and filters category=ai cleanly without hang", async () => {
    const bulk: DecisionAuditRecord[] = Array.from({ length: 500 }, (_, i) =>
      makeRecord({
        id: `audit-${i}`,
        job_id: `boss:${i}`,
        platform: i % 2 === 0 ? "boss" : "liepin",
        title: i % 5 === 0 ? `高薪后端架构师 #${i}` : `普通岗位 #${i}`,
        category: i % 5 === 0 ? "ai" : "keyword",
        ai_score: i % 5 === 0 ? 60 : null,
      }),
    );
    const backend = setupBackend({ decisionAudits: bulk });

    render(<DecisionAuditDrawer open onClose={vi.fn()} />);
    expect(await screen.findByText("决策记录 · 200")).toBeInTheDocument();

    const select = screen.getByRole("combobox", { name: "筛选决策分类" });
    fireEvent.mouseDown(select);
    fireEvent.click(await screen.findByTitle("AI 语义"));

    await waitFor(() =>
      expect(
        backend
          .commandCalls("list_decision_audit")
          .some((c) => (c.args as { category: string | null }).category === "ai"),
      ).toBe(true),
    );
    expect(await screen.findByText("决策记录 · 100")).toBeInTheDocument();
    expect(screen.getByText("高薪后端架构师 #0")).toBeInTheDocument();
    expect(screen.queryByText("普通岗位 #1")).not.toBeInTheDocument();
  });

  it("T1-CF08-05 & T2-CF08-05: clears decision audit records after Popconfirm and handles empty ledger idempotently", async () => {
    const rec = makeRecord();
    const backend = setupBackend({ decisionAudits: [rec] });

    render(<DecisionAuditDrawer open onClose={vi.fn()} />);
    expect(await screen.findByText("高级 Java 外包工程师（上海）")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /清\s*空/ }));
    expect(await screen.findByText("清空全部决策记录？")).toBeInTheDocument();
    const confirmButtons = screen.getAllByRole("button", { name: /清\s*空/ });
    fireEvent.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() =>
      expect(backend.commandCalls("clear_decision_audit")).toHaveLength(1),
    );
    await waitFor(() =>
      expect(screen.getByText("暂无匹配的决策记录")).toBeInTheDocument(),
    );
    // Clear button disabled when ledger is empty (T2-CF08-05)
    const drawerExtra = document.querySelector(".ant-drawer-extra") as HTMLElement;
    expect(
      within(drawerExtra).getByRole("button", { name: /清\s*空/ }),
    ).toBeDisabled();

    // Idempotent backend call on already-empty ledger succeeds with 0 errors
    const idempotentRes = await invoke<CommandResult<null>>("clear_decision_audit");
    expect(idempotentRes.success).toBe(true);
  });

  it("switches to AI 轨迹 tab, loads list_agent_traces, inspects round details, and clears via clear_agent_traces", async () => {
    const traces: AgentTrace[] = [
      {
        id: "trace-101",
        task_name: "interview_prep",
        started_at: new Date(Date.now() - 60_000).toISOString(),
        duration_ms: 420,
        rounds: [
          {
            round: 1,
            prompt: "生成面试冲刺包提示词内容",
            raw: "{\"invalid\":true}",
            model: "deepseek-chat",
            usage: {
              prompt_tokens: 300,
              completion_tokens: 50,
              total_tokens: 350,
              estimated: false,
            },
            duration_ms: 180,
            verdict: { kind: "rejected", reason: "缺少必填字段 pitch_2min" },
          },
          {
            round: 2,
            prompt: "重试生成面试冲刺包提示词内容",
            raw: "{\"ok\":true,\"pitch_2min\":\"亮点总结\"}",
            model: "deepseek-chat",
            usage: {
              prompt_tokens: 350,
              completion_tokens: 100,
              total_tokens: 450,
              estimated: false,
            },
            duration_ms: 240,
            verdict: { kind: "passed" },
          },
        ],
        stop: "recovered",
        error: null,
      },
      {
        id: "trace-102",
        task_name: "resume_bootstrap",
        started_at: new Date(Date.now() - 120_000).toISOString(),
        duration_ms: 190,
        rounds: [
          {
            round: 1,
            prompt: "根据简历生成方案",
            raw: "",
            model: "gpt-4o-mini",
            usage: null,
            duration_ms: 190,
            verdict: { kind: "failed", reason: "请求超时" },
          },
        ],
        stop: null,
        error: "全链降级耗尽",
      },
    ];

    const backend = setupBackend({ agentTraces: traces });

    render(<DecisionAuditDrawer open onClose={vi.fn()} />);

    // Switch to AI 轨迹 tab
    fireEvent.click(screen.getByText("AI 轨迹"));

    await waitFor(() =>
      expect(backend.commandCalls("list_agent_traces")).toEqual([
        expect.objectContaining({ args: { limit: 80 } }),
      ]),
    );

    expect(await screen.findByText("AI 调用轨迹 · 2")).toBeInTheDocument();
    expect(screen.getByText("面试冲刺")).toBeInTheDocument();
    expect(screen.getByText("方案生成")).toBeInTheDocument();
    expect(screen.getByText("重试通过")).toBeInTheDocument();
    expect(screen.getByText("未通过")).toBeInTheDocument();
    expect(screen.getByText("2 轮")).toBeInTheDocument();
    expect(screen.getByText("420 ms")).toBeInTheDocument();
    expect(screen.getByText("800 tok")).toBeInTheDocument();
    expect(screen.getByText("全链降级耗尽")).toBeInTheDocument();

    // Expand round 1 of trace-101 to inspect prompt, raw output, and rejection reason
    const round1Headers = screen.getAllByText("第 1 轮");
    fireEvent.click(round1Headers[0]);
    expect(await screen.findByText("缺少必填字段 pitch_2min")).toBeInTheDocument();
    expect(screen.getByText("生成面试冲刺包提示词内容")).toBeInTheDocument();
    expect(screen.getByText("{\"invalid\":true}")).toBeInTheDocument();

    // Clear all AI traces via Popconfirm
    const drawerExtra = document.querySelector(".ant-drawer-extra") as HTMLElement;
    fireEvent.click(within(drawerExtra).getByRole("button", { name: /清\s*空/ }));
    expect(await screen.findByText("清空全部 AI 轨迹？")).toBeInTheDocument();
    const confirmButtons = screen.getAllByRole("button", { name: /清\s*空/ });
    fireEvent.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() =>
      expect(backend.commandCalls("clear_agent_traces")).toHaveLength(1),
    );
    expect(await screen.findByText("暂无 AI 调用轨迹")).toBeInTheDocument();
  });

  it("opens directly on traces via initialTab, formats preview_greet/preview_reply, syncs tab on reopen, and unmounts dialog via destroyOnHidden", async () => {
    const traces: AgentTrace[] = [
      {
        id: "trace-pg-1",
        task_name: "preview_greet",
        started_at: new Date(Date.now() - 30_000).toISOString(),
        duration_ms: 110,
        rounds: [
          {
            round: 1,
            prompt: "试跑开场白提示词",
            raw: "您好，非常期待沟通",
            model: "deepseek-chat",
            usage: null,
            duration_ms: 110,
            verdict: { kind: "passed" },
          },
        ],
        stop: "first_try",
        error: null,
      },
      {
        id: "trace-pr-1",
        task_name: "preview_reply",
        started_at: new Date(Date.now() - 45_000).toISOString(),
        duration_ms: 140,
        rounds: [
          {
            round: 1,
            prompt: "试跑回复提示词",
            raw: "{\"action\":\"reply\"}",
            model: "deepseek-chat",
            usage: null,
            duration_ms: 140,
            verdict: { kind: "passed" },
          },
        ],
        stop: "first_try",
        error: null,
      },
    ];
    const backend = setupBackend({
      agentTraces: traces,
      decisionAudits: [makeRecord({ title: "已跳过测试岗位" })],
    });

    const { rerender } = render(
      <DecisionAuditDrawer open initialTab="traces" onClose={vi.fn()} />,
    );

    expect(await screen.findByText("AI 调用轨迹 · 2")).toBeInTheDocument();
    expect(screen.getByText("试跑开场白")).toBeInTheDocument();
    expect(screen.getByText("试跑回复")).toBeInTheDocument();
    expect(backend.commandCalls("list_decision_audit")).toHaveLength(0);

    // Close drawer -> destroyOnHidden removes the modal dialog from DOM
    rerender(<DecisionAuditDrawer open={false} initialTab="traces" onClose={vi.fn()} />);
    await waitFor(() =>
      expect(document.querySelector('[role="dialog"][aria-modal="true"]')).toBeNull(),
    );

    // Reopen with initialTab="decisions" -> switches active tab back to decisions
    rerender(<DecisionAuditDrawer open initialTab="decisions" onClose={vi.fn()} />);
    expect(await screen.findByText("已跳过测试岗位")).toBeInTheDocument();
  });

  it("derives blacklisted button state reactively from globalCompanyBlacklist prop", async () => {
    setupBackend({
      decisionAudits: [makeRecord({ company_name: "某外包公司" })],
    });
    const onBlacklist = vi.fn();

    const { rerender } = render(
      <DecisionAuditDrawer
        open
        onClose={vi.fn()}
        onBlacklistCompany={onBlacklist}
        globalCompanyBlacklist={["某外包公司"]}
      />,
    );

    const blacklistedBtn = await screen.findByRole("button", { name: /已拉黑/ });
    expect(blacklistedBtn).toBeDisabled();

    // When removed from globalCompanyBlacklist in config, button reactively re-enables
    rerender(
      <DecisionAuditDrawer
        open
        onClose={vi.fn()}
        onBlacklistCompany={onBlacklist}
        globalCompanyBlacklist={[]}
      />,
    );

    const activeBtn = await screen.findByRole("button", { name: /拉黑公司/ });
    expect(activeBtn).toBeEnabled();
  });
});
