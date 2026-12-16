import { expect, vi } from "vitest";
import { cleanup, fireEvent } from "@testing-library/react";
import { Modal } from "antd";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { InterviewJobAnalysis } from "@/types/analysis";
import type { JobListItem } from "@/types/job-detail";

export const HOUR = 3_600_000;
export const DAY = 24 * HOUR;

export function setupJobDataBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

export function formatLocalDateTime(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1",
    platform: "boss",
    title: "资深前端架构师",
    company_name: "极光科技",
    detail: "负责桌面端与 Web 核心架构设计。",
    salary: "35-50K",
    location: "上海",
    source_url: "https://www.zhipin.com/job_detail/1.html",
    is_reply: false,
    is_send_resume: true,
    created_at: "2026-12-01 10:00:00",
    resume_sent_at: "2026-12-01 10:05:00",
    updated_at: "2026-12-01 10:05:00",
    communication_status: "no_reply",
    effective_stage: "applied",
    unread_count: 0,
    latest_message_received: false,
    latest_message_at: Date.now() - 75 * HOUR,
    ...overrides,
  };
}

export function makeAnalysis(
  jobId: string,
  overrides: Partial<InterviewJobAnalysis> = {},
): InterviewJobAnalysis {
  return {
    job_id: jobId,
    analyzed_at: "2026-12-02 10:00:00",
    fit_summary: "核心架构经验与岗位要求高度匹配",
    match_score: 88,
    strengths: ["React 与 Rust 工程化经验丰富"],
    risks: ["需补强超大规模多活设计"],
    skill_matrix: [
      {
        requirement: "精通前端与桌面端架构",
        resume_evidence: "主导过 Tauri 桌面端重构",
        gap: "无明显短板",
        prep_action: "梳理性能优化指标",
      },
    ],
    likely_questions: [
      {
        category: "系统设计",
        question: "如何保障高频状态同步的并发一致性？",
        why: "考察跨进程状态一致性设计",
        answer_outline: "事务锁 + 版本快照 + 幂等合并",
      },
    ],
    questions_to_ask_interviewer: ["团队后续半年的核心技术演进方向？"],
    search_summary: "",
    search_sources: [],
    chat_context: "",
    raw_response: "{}",
    parse_error: null,
    prep_pack: null,
    ...overrides,
  };
}

export function selectAntdOptionByText(text: string): void {
  const dropdowns = Array.from(
    document.querySelectorAll(".ant-select-dropdown:not(.ant-select-dropdown-hidden)"),
  );
  for (const dd of dropdowns) {
    const option = Array.from(dd.querySelectorAll(".ant-select-item-option")).find(
      (el) => el.textContent?.includes(text),
    );
    if (option) {
      fireEvent.click(option);
      return;
    }
  }
  throw new Error(`Visible AntD Select option not found: ${text}`);
}

export function resetJobDataViewport(): void {
  Object.defineProperty(window, "innerWidth", {
    value: 1440,
    writable: true,
    configurable: true,
  });
  Object.defineProperty(window, "innerHeight", {
    value: 900,
    writable: true,
    configurable: true,
  });
}

export async function preloadJobDataLazyViews(): Promise<void> {
  await Promise.all([
    import("./JobBrief"),
    import("./AnalysisReport"),
    import("./ChatThread"),
    import("./OfferComparisonDrawer"),
    import("./ConversionInsightsDrawer"),
    import("./InterviewAgendaDrawer"),
  ]);
}

export function cleanupJobDataTest(): void {
  Modal.destroyAll();
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
}

export { expect };
