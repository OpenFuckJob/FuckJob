import { expect, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Modal } from "antd";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import type { DecisionAuditRecord } from "@/types/audit";
import type { JobListItem } from "@/types/job-detail";
import type { ManualReviewRecord } from "@/types/manual-review";

export function makeJob(overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: "boss:1",
    platform: "boss",
    title: "前端架构师",
    company_name: "极光科技",
    detail: "负责桌面端与 Web 前端核心架构。",
    salary: "35-50K",
    location: "北京",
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
    latest_message_at: Date.now() - 72 * 3_600_000,
    ...overrides,
  };
}

export function makeManualReview(overrides: Partial<ManualReviewRecord> = {}): ManualReviewRecord {
  return {
    id: "boss:conv-1",
    platform: "boss",
    conversation_id: "conv-1",
    job_id: "boss:1",
    job_name: "前端架构师",
    company_name: "极光科技",
    reason: "risk_keyword",
    detail: "对方发送了微信号，建议人工确认",
    last_message: "加我微信详聊",
    created_at: Date.now() - 60_000,
    updated_at: Date.now() - 30_000,
    hit_count: 1,
    ...overrides,
  };
}

export function makeAudit(overrides: Partial<DecisionAuditRecord> = {}): DecisionAuditRecord {
  return {
    id: "audit-1",
    job_id: "boss:skip-1",
    platform: "boss",
    title: "外包前端驻场",
    company_name: "外包科技",
    salary: "15-20K",
    outcome: "skipped",
    category: "keyword",
    reason: "命中排除关键词：外包",
    matched_rule: "外包",
    created_at: Date.now() - 120_000,
    ...overrides,
  };
}

export function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend(init));
}

export async function waitForMainShellReady(): Promise<void> {
  await waitFor(() => {
    expect(screen.getByRole("navigation", { name: "主导航" })).toBeInTheDocument();
  });
}

export function getHeaderManualReviewButton(): HTMLElement {
  const header = document.querySelector(".app-header") as HTMLElement | null;
  if (!header) {
    throw new Error("App header not found");
  }
  return within(header).getByRole("button", { name: /待接手/ });
}

export async function openAboutPanel(): Promise<void> {
  const nav = screen.getByRole("navigation", { name: "主导航" });
  fireEvent.click(within(nav).getByRole("button", { name: /求职设置/ }));
  const advBtn = await screen.findByRole("button", { name: /进入高级设置/ });
  fireEvent.click(advBtn);
  const aboutMenuItem = await screen.findByText("软件与更新");
  fireEvent.click(aboutMenuItem);
  await screen.findByRole("button", { name: /检查更新/ });
}

export function resetAppE2eDom(): void {
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
}

export async function preloadAppLazyViews(): Promise<void> {
  await Promise.all([
    import("@/view/onboarding"),
    import("@/view/config"),
    import("@/view/job-data"),
    import("@/view/job-data/JobBrief"),
    import("@/view/job-data/AnalysisReport"),
    import("@/view/job-data/ChatThread"),
    import("@/view/job-data/OfferComparisonDrawer"),
    import("@/view/job-data/ConversionInsightsDrawer"),
    import("@/components/CommandPalette"),
    import("@/view/workspace/manual-review-drawer"),
    import("@/view/workspace/DecisionAuditDrawer"),
  ]);
}

export function cleanupAppE2eTest(): void {
  Modal.destroyAll();
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
}
