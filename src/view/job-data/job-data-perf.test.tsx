import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", async () => {
  const { tauriCoreMock } = await import("@/test/fakeTauriBackend");
  return {
    invoke: vi.fn((cmd: string, args?: unknown) =>
      tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
    ),
    isTauri: () => tauriCoreMock.isTauri(),
  };
});

vi.mock("@tauri-apps/api/event", async () => {
  const { tauriEventMock } = await import("@/test/fakeTauriBackend");
  return tauriEventMock;
});

vi.mock("@tauri-apps/plugin-dialog", async () => {
  const { tauriDialogMock } = await import("@/test/fakeTauriBackend");
  return tauriDialogMock;
});

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal, message as antdMessage } from "antd";
import { invoke } from "@tauri-apps/api/core";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  tauriCoreMock,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import { reconcileJobLists } from "@/App";
import JobDataPage, { reconcileAnalysesMap } from "./index";
import type { JobListItem } from "@/types/job-detail";
import type { InterviewJobAnalysis } from "@/types/analysis";

const FIXED_MSG_TS = 1_700_000_000_000;

function makeJob(id: string, overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id,
    platform: "boss",
    title: `岗位 ${id}`,
    company_name: `公司 ${id}`,
    detail: "",
    salary: "25-35K",
    location: "上海",
    is_reply: true,
    is_send_resume: true,
    created_at: "2026-12-01 09:00:00",
    resume_sent_at: "2026-12-01 09:05:00",
    updated_at: "2026-12-01 10:00:00",
    communication_status: "replied",
    effective_stage: "replied",
    unread_count: 0,
    latest_message: "您好，方便聊聊吗",
    latest_message_at: FIXED_MSG_TS,
    ...overrides,
  };
}

function makeAnalysis(jobId: string, matchScore = 88): InterviewJobAnalysis {
  return {
    job_id: jobId,
    analyzed_at: "2026-12-01 12:00:00",
    fit_summary: "高度匹配",
    match_score: matchScore,
    strengths: ["Rust", "并发系统"],
    risks: [],
    skill_matrix: [],
    likely_questions: [],
    questions_to_ask_interviewer: [],
    search_summary: "",
    search_sources: [],
    chat_context: "",
    raw_response: "",
    parse_error: null,
  };
}

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  const backend = bindFakeTauriBackend(createFakeTauriBackend(init));
  vi.mocked(invoke).mockImplementation((cmd, args) =>
    tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
  );
  return backend;
}

describe("JobDataPage performance & resilience regressions", () => {
  afterEach(() => {
    Modal.destroyAll();
    antdMessage.destroy();
    cleanup();
    vi.restoreAllMocks();
  });

  it("reconcileJobLists preserves array and item references for unchanged jobs", () => {
    const job1 = makeJob("boss:1");
    const job2 = makeJob("boss:2");
    const prev = [job1, job2];

    const identicalNext = [makeJob("boss:1"), makeJob("boss:2")];
    const sameResult = reconcileJobLists(prev, identicalNext);
    expect(sameResult).toBe(prev);

    const updatedNext = [
      makeJob("boss:1"),
      makeJob("boss:2", { unread_count: 3, updated_at: "2026-12-01 11:00:00" }),
    ];
    const partialResult = reconcileJobLists(prev, updatedNext);
    expect(partialResult).not.toBe(prev);
    // Unchanged item reuses the previous object identity so memo(JobKanbanCard) hits
    expect(partialResult[0]).toBe(job1);
    expect(partialResult[1]).not.toBe(job2);
    expect(partialResult[1].unread_count).toBe(3);
  });

  it("reconcileAnalysesMap returns prev when unchanged and shares unchanged entry references", () => {
    const a1 = makeAnalysis("boss:1", 88);
    const a2 = makeAnalysis("boss:2", 76);
    const prev: Record<string, InterviewJobAnalysis> = { "boss:1": a1, "boss:2": a2 };

    const same = reconcileAnalysesMap(prev, [makeAnalysis("boss:1", 88), makeAnalysis("boss:2", 76)]);
    expect(same).toBe(prev);

    const updated = reconcileAnalysesMap(prev, [
      makeAnalysis("boss:1", 88),
      makeAnalysis("boss:2", 95),
    ]);
    expect(updated).not.toBe(prev);
    expect(updated["boss:1"]).toBe(a1);
    expect(updated["boss:2"]).not.toBe(a2);
    expect(updated["boss:2"].match_score).toBe(95);
  });

  it("preserves existing analyses on transient analysis_list failure instead of wiping scores", async () => {
    const job1 = makeJob("boss:1");
    const a1 = makeAnalysis("boss:1", 91);
    const backend = setupBackend({ jobs: [job1], analyses: { [a1.job_id]: a1 } });

    render(<JobDataPage aiConfigured={false} llmConfigured={false} onConfigureAi={vi.fn()} />);

    // Initial load displays 91 score tag
    expect(await screen.findByText(/91/)).toBeInTheDocument();

    // Next refresh fails for analysis_list while job_list_with_status succeeds
    const baseImpl = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args) => {
      if (cmd === "analysis_list") {
        return Promise.reject(new Error("transient sqlite busy"));
      }
      return baseImpl(cmd, args);
    });

    await backend.emit("job-data-changed", {});
    await waitFor(() => {
      expect(
        vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "analysis_list").length,
      ).toBeGreaterThanOrEqual(2);
    });

    // Existing match score badge must NOT be wiped
    expect(screen.getByText(/91/)).toBeInTheDocument();
  });

  it("optimistically updates stage and rolls back when job_update_crm fails", async () => {
    const job1 = makeJob("boss:opt-1", {
      title: "核心架构师",
      effective_stage: "replied",
      pipeline_stage: "replied",
      communication_status: "replied",
    });
    setupBackend({ jobs: [job1] });

    let rejectCrm!: (err: Error) => void;
    const baseImpl = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args) => {
      if (cmd === "job_update_crm") {
        return new Promise((_, reject) => {
          rejectCrm = reject;
        });
      }
      return baseImpl(cmd, args);
    });

    render(<JobDataPage aiConfigured={false} llmConfigured={false} onConfigureAi={vi.fn()} />);
    expect(await screen.findByText("核心架构师")).toBeInTheDocument();

    // Drag card onto interview lane
    const card = screen.getByText("核心架构师").closest(".job-card") as HTMLElement;
    const interviewLaneTitle = Array.from(
      document.querySelectorAll(".kanban-lane-title"),
    ).find((el) => el.textContent === "约面与面试");
    const interviewLane = interviewLaneTitle?.closest(".kanban-lane") as HTMLElement;
    expect(card).toBeTruthy();
    expect(interviewLane).toBeTruthy();

    fireEvent.dragStart(card, {
      dataTransfer: { setData: vi.fn(), getData: () => "boss:opt-1", effectAllowed: "move" },
    });
    fireEvent.dragOver(interviewLane, {
      dataTransfer: { dropEffect: "move" },
    });
    fireEvent.drop(interviewLane, {
      dataTransfer: { getData: () => "boss:opt-1" },
    });

    // Immediately moved to interview lane optimistically before IPC settles
    await waitFor(() => {
      expect(interviewLane.textContent).toContain("核心架构师");
    });

    // Reject IPC -> card must roll back out of interview lane
    rejectCrm(new Error("database locked"));
    await waitFor(() => {
      expect(interviewLane.textContent).not.toContain("核心架构师");
    });
    expect(screen.getByText("核心架构师")).toBeInTheDocument();
  });

  it("virtualizes large Kanban lanes when viewport height is non-zero", async () => {
    const manyJobs = Array.from({ length: 85 }, (_, index) =>
      makeJob(`boss:virt-${index}`, {
        title: `虚拟化岗位 #${index}`,
        created_at: `2026-12-01 09:${String(index % 60).padStart(2, "0")}:00`,
      }),
    );
    setupBackend({ jobs: manyJobs });

    const originalClientHeight = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "clientHeight",
    );
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
      configurable: true,
      get() {
        if ((this as HTMLElement).classList?.contains("kanban-lane-body")) {
          return 600;
        }
        return 0;
      },
    });

    try {
      render(<JobDataPage aiConfigured={false} llmConfigured={false} onConfigureAi={vi.fn()} />);
      await waitFor(() => {
        expect(document.querySelector('[data-virtualized="true"]')).not.toBeNull();
      });
      const virtualList = document.querySelector('[data-virtualized="true"]') as HTMLElement;
      const renderedCards = virtualList.querySelectorAll(".job-card");
      // 85 jobs in a 600px lane -> bounded DOM slice well below 40
      expect(renderedCards.length).toBeGreaterThan(0);
      expect(renderedCards.length).toBeLessThan(30);
    } finally {
      if (originalClientHeight) {
        Object.defineProperty(HTMLElement.prototype, "clientHeight", originalClientHeight);
      } else {
        delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
      }
    }
  });
});
