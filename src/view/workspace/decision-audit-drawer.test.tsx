import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import DecisionAuditDrawer from "./DecisionAuditDrawer";
import type { DecisionAuditRecord } from "../../types/audit";

afterEach(cleanup);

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
    vi.clearAllMocks();
  });

  it("loads records with initial filters and supports platform & category filtering", async () => {
    const aiRecord = makeRecord({
      id: "audit-ai",
      job_id: "liepin:2001",
      platform: "liepin",
      title: "AI 解决方案架构师",
      company_name: "远景智联",
      outcome: "skipped",
      category: "ai",
      reason: "偏售前交付，与编码意向偏差较大",
      matched_rule: null,
      ai_score: 52,
    });
    const greetedRecord = makeRecord({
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
    });

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "list_decision_audit") {
        const params = (args ?? {}) as { platform?: string | null; category?: string | null };
        if (params.platform === "liepin" && params.category === "ai") {
          return { success: true, data: [aiRecord], error: null };
        }
        return { success: true, data: [aiRecord, greetedRecord], error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(
      <DecisionAuditDrawer
        open
        onClose={vi.fn()}
        initialPlatform="liepin"
        initialCategory="ai"
      />,
    );

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("list_decision_audit", {
        platform: "liepin",
        category: "ai",
        limit: 200,
      }),
    );

    expect(await screen.findByText("AI 解决方案架构师")).toBeInTheDocument();
    expect(screen.getByText("AI 52")).toBeInTheDocument();
    expect(screen.getByText("偏售前交付，与编码意向偏差较大")).toBeInTheDocument();

    // Switch platform filter to 全部
    fireEvent.click(screen.getByText("全部"));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("list_decision_audit", {
        platform: null,
        category: "ai",
        limit: 200,
      }),
    );

    // Switch category filter to 已打招呼
    const select = screen.getByRole("combobox", { name: "筛选决策分类" });
    fireEvent.mouseDown(select);
    const greetedOption = await screen.findByTitle("已打招呼");
    fireEvent.click(greetedOption);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("list_decision_audit", {
        platform: null,
        category: null,
        limit: 200,
      }),
    );
    expect(await screen.findByText("资深前端工程师")).toBeInTheDocument();
    expect(screen.queryByText("AI 解决方案架构师")).not.toBeInTheDocument();
  });

  it("supports 解除跳过, 拉黑公司, 加排除词, 调规则, and 清空 actions", async () => {
    const rec = makeRecord();
    const onBlacklistCompany = vi.fn().mockReturnValue({ ok: true });
    const onAddExcludeKeyword = vi.fn().mockReturnValue({ ok: true });
    const onAdjustRule = vi.fn();

    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "list_decision_audit") {
        return { success: true, data: [rec], error: null };
      }
      if (command === "unskip_processed_job") {
        return { success: true, data: true, error: null };
      }
      if (command === "clear_decision_audit") {
        return { success: true, data: null, error: null };
      }
      return { success: true, data: null, error: null };
    });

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

    // 解除跳过 invokes unskip_processed_job and removes row
    fireEvent.click(screen.getByRole("button", { name: /解除跳过/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("unskip_processed_job", {
        jobId: "boss:1001",
        auditId: "audit-1",
      }),
    );
    await waitFor(() =>
      expect(screen.queryByText("高级 Java 外包工程师（上海）")).not.toBeInTheDocument(),
    );
  });

  it("clears all decision audit records after Popconfirm confirmation", async () => {
    const rec = makeRecord();
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "list_decision_audit") {
        return { success: true, data: [rec], error: null };
      }
      if (command === "clear_decision_audit") {
        return { success: true, data: null, error: null };
      }
      return { success: true, data: null, error: null };
    });

    render(<DecisionAuditDrawer open onClose={vi.fn()} />);
    expect(await screen.findByText("高级 Java 外包工程师（上海）")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /清\s*空/ }));
    expect(await screen.findByText("清空全部决策记录？")).toBeInTheDocument();
    const confirmButtons = screen.getAllByRole("button", { name: /清\s*空/ });
    fireEvent.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("clear_decision_audit"),
    );
    await waitFor(() =>
      expect(screen.getByText("暂无匹配的决策记录")).toBeInTheDocument(),
    );
  });
});
