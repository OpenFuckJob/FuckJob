import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", async () => {
  const { tauriCoreMock } = await import("@/test/fakeTauriBackend");
  return {
    invoke: vi.fn((cmd: string, args?: unknown) =>
      tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
    ),
    isTauri: () => tauriCoreMock.isTauri(),
  };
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
import ChatThreadModal, { ChatThreadPanel, buildThread, isSystemMessage } from "./ChatThread";
import { buildBackendFallbackDraft } from "../../lib/follow-up";
import type { ChatMessageRecord, JobDetail, JobListItem } from "../../types/job-detail";

let backend: FakeTauriBackend;

function setupBackend(init: FakeBackendInit = {}): FakeTauriBackend {
  backend = bindFakeTauriBackend(createFakeTauriBackend(init));
  vi.mocked(invoke).mockImplementation((cmd, args) =>
    tauriCoreMock.invoke(cmd, args as Record<string, unknown>),
  );
  return backend;
}

beforeEach(() => {
  setupBackend();
});

// vitest 没开 globals，testing-library 的自动清理不会注册
afterEach(() => {
  Modal.destroyAll();
  antdMessage.destroy();
  cleanup();
  vi.restoreAllMocks();
});

const DAY = 86400000;
const BASE = new Date("2026-08-12T09:00:00").getTime();

function message(
  id: string,
  received: boolean,
  text: string,
  time: number,
): ChatMessageRecord {
  return {
    id,
    job_id: "demo",
    mid: Number(id),
    received,
    text,
    time,
    from_name: received ? "张明" : "我",
  };
}

const job: JobDetail = {
  id: "demo",
  platform: "boss",
  title: "AI 应用架构师",
  company_name: "示例科技",
  detail: "",
  salary: "30-55K",
  location: "深圳",
  is_reply: true,
  is_send_resume: true,
  created_at: "2026-08-06 16:08:27",
  resume_sent_at: null,
  updated_at: "2026-08-12 09:30:11",
};

describe("buildThread", () => {
  it("跨天才插日期分隔条，同一天连着聊不会被切碎", () => {
    const thread = buildThread([
      message("1", true, "你好", BASE - DAY),
      message("2", false, "你好", BASE - DAY + 60000),
      message("3", true, "明天面试", BASE),
    ]);

    expect(thread.filter((item) => item.kind === "day")).toHaveLength(2);
    expect(thread[0].kind).toBe("day");
    expect(thread[3].kind).toBe("day");
  });

  it("平台回执单独成条，不混进任何一侧的气泡", () => {
    const thread = buildThread([
      message("1", true, "对方已查看了您的附件简历", BASE),
      message("2", false, "简历文件：示例.pdf", BASE + 1000),
      message("3", true, "明天方便吗", BASE + 2000),
    ]);

    const kinds = thread.filter((item) => item.kind !== "day").map((item) => item.kind);
    expect(kinds).toEqual(["system", "system", "message"]);
  });

  it("认得出平台回执，普通对话不受影响", () => {
    expect(isSystemMessage("对方已同意，您的附件简历已发送给对方")).toBe(true);
    expect(isSystemMessage("简历文件：已交换简历")).toBe(true);
    expect(isSystemMessage("对方已查看了您的附件简历")).toBe(true);
    expect(isSystemMessage("你好，方便聊聊这个岗位吗")).toBe(false);
  });
});

describe("ChatThreadModal", () => {
  it("按收发方分列渲染：对方在左，我方在右", async () => {
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: [
        message("1", false, "您好，想应聘这个岗位", BASE),
        message("2", true, "方便聊聊吗", BASE + 60000),
      ],
      error: null,
    });

    render(<ChatThreadModal job={job} open onClose={() => {}} />);

    await waitFor(() =>
      expect(screen.getByText("您好，想应聘这个岗位")).toBeInTheDocument(),
    );

    // Modal 渲染在 body 上的 portal 里，不在 render 返回的容器中
    const rows = document.querySelectorAll(".chat-row");
    expect(rows).toHaveLength(2);
    expect(rows[0].className).toContain("is-mine");
    expect(rows[1].className).toContain("is-peer");
  });

  it("没有沟通记录时给出空态而不是空白", async () => {
    vi.mocked(invoke).mockResolvedValue({ success: true, data: [], error: null });
    render(<ChatThreadModal job={job} open onClose={() => {}} />);
    await waitFor(() =>
      expect(screen.getByText("暂无沟通记录")).toBeInTheDocument(),
    );
  });

  it("真实反映跟进草稿来源：AI 生成显示「AI 起草」，回退或失败显示「本地模板」", async () => {
    const backendFallback = buildBackendFallbackDraft("gentle_ping", job);
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "draft_followup_message") {
        const style = (args as { style?: string } | undefined)?.style;
        if (style === "highlight") {
          return {
            success: true,
            data: "您好，结合贵司 AI 架构方向，我主导过多个高并发 Agent 平台落地，方便进一步沟通吗？",
            error: null,
          };
        }
        if (style === "gentle_ping") {
          return { success: true, data: backendFallback, error: null };
        }
        if (style === "confirm_interview") {
          return {
            success: true,
            data: { text: "结构化本地模板", used_llm: false },
            error: null,
          };
        }
        throw new Error("llm unavailable");
      }
      return { success: true, data: null, error: null };
    });

    render(<ChatThreadPanel job={job} inline />);

    fireEvent.click(screen.getByRole("button", { name: "补充亮点" }));
    await waitFor(() => expect(screen.getByText("AI 起草")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "礼貌跟进" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());
    expect(screen.queryByText("AI 起草")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "确认面试" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "礼貌婉拒" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());
  });

  it("生成草稿后展示「换一版」按钮并可按当前风格重新生成，保持只读不自动发送", async () => {
    vi.mocked(invoke).mockClear();
    let draftCall = 0;
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "draft_followup_message") {
        draftCall += 1;
        return {
          success: true,
          data: {
            text: draftCall === 1 ? "第一版 AI 跟进话术" : "第二版换表达 AI 跟进话术",
            used_llm: true,
          },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<ChatThreadPanel job={job} inline />);

    fireEvent.click(screen.getByRole("button", { name: "补充亮点" }));
    await waitFor(() =>
      expect(screen.getByDisplayValue("第一版 AI 跟进话术")).toBeInTheDocument(),
    );

    const regenBtn = screen.getByRole("button", { name: /换一版/ });
    fireEvent.click(regenBtn);

    await waitFor(() =>
      expect(screen.getByDisplayValue("第二版换表达 AI 跟进话术")).toBeInTheDocument(),
    );
    expect(invoke).toHaveBeenCalledWith("draft_followup_message", {
      jobId: job.id,
      style: "highlight",
    });
    expect(draftCall).toBe(2);
  });

  it("优先调用 draft_followup_result，保留编辑/确认覆盖保护手工修改，并在复制后提供只读1-click阶段同步提示", async () => {
    vi.mocked(invoke).mockClear();
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });
    const onJobUpdated = vi.fn();

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "chat_messages_by_job") {
        return { success: true, data: [], error: null };
      }
      if (command === "draft_followup_result") {
        const style = (args as { style?: string } | undefined)?.style;
        if (style === "confirm_interview") {
          return {
            success: true,
            data: { text: "您好，确认参加面试。", used_llm: true, source: "llm" },
            error: null,
          };
        }
        if (style === "polite_decline") {
          return {
            success: true,
            data: { text: "感谢邀请，本次暂不推进。", used_llm: false, source: "template" },
            error: null,
          };
        }
        return {
          success: true,
          data: { text: "默认高亮跟进", used_llm: true, source: "llm" },
          error: null,
        };
      }
      if (command === "job_update_crm") {
        const patch = (args as { patch: { pipeline_stage?: string } }).patch;
        return {
          success: true,
          data: { ...job, pipeline_stage: patch.pipeline_stage },
          error: null,
        };
      }
      return { success: true, data: null, error: null };
    });

    render(<ChatThreadPanel job={job} inline onJobUpdated={onJobUpdated} />);

    // 1. 生成 confirm_interview
    fireEvent.click(screen.getByRole("button", { name: "确认面试" }));
    await waitFor(() =>
      expect(screen.getByDisplayValue("您好，确认参加面试。")).toBeInTheDocument(),
    );
    expect(screen.getByText("AI 起草")).toBeInTheDocument();

    // 2. 手工修改草稿后点击其他风格 -> 弹出内联覆盖确认，不立即覆盖
    const textarea = screen.getByPlaceholderText("选择上方场景生成话术，或直接输入");
    fireEvent.change(textarea, { target: { value: "我的手工定制约面回复" } });
    fireEvent.click(screen.getByRole("button", { name: "礼貌跟进" }));

    expect(screen.getByText(/确认覆盖/)).toBeInTheDocument();
    expect(screen.getByDisplayValue("我的手工定制约面回复")).toBeInTheDocument();

    // 点击「保留编辑」
    fireEvent.click(screen.getByRole("button", { name: "保留编辑" }));
    expect(screen.getByDisplayValue("我的手工定制约面回复")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "确认覆盖" })).not.toBeInTheDocument();

    // 点击「换一版」也触发覆盖保护
    fireEvent.click(screen.getByRole("button", { name: /换一版/ }));
    expect(screen.getByRole("button", { name: "确认覆盖" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "保留编辑" }));

    // 3. 复制 confirm_interview 话术 -> 显示「标记为已约面」1-click cue
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledWith("我的手工定制约面回复"));
    const markInterviewBtn = await screen.findByRole("button", { name: "标记为已约面" });
    fireEvent.click(markInterviewBtn);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: job.id,
        patch: { pipeline_stage: "interview_scheduled" },
      }),
    );
    expect(onJobUpdated).toHaveBeenCalledWith(
      expect.objectContaining({ pipeline_stage: "interview_scheduled" }),
    );

    // 4. 确认覆盖切换至 polite_decline 并复制 -> 显示「标记为已婉拒」
    fireEvent.click(screen.getByRole("button", { name: "礼貌婉拒" }));
    fireEvent.click(screen.getByRole("button", { name: "确认覆盖" }));
    await waitFor(() =>
      expect(screen.getByDisplayValue("感谢邀请，本次暂不推进。")).toBeInTheDocument(),
    );
    expect(screen.getByText("本地模板")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    const markRejectedBtn = await screen.findByRole("button", { name: "标记为已婉拒" });
    fireEvent.click(markRejectedBtn);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: job.id,
        patch: { pipeline_stage: "rejected" },
      }),
    );

    // 严格只读：绝不调用任何自动发送命令
    const invokedCommands = vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
    expect(invokedCommands.some((cmd) => /send|reply/i.test(String(cmd)))).toBe(false);
  });

  it("T1-CF14-03: draft_followup_result 返回 used_llm: true 与 false 时分别展示「AI 起草」与「本地模板」", async () => {
    const jobItem: JobListItem = {
      ...job,
      id: "boss:draft-badge",
      source_url: "https://www.zhipin.com/job_detail/draft-badge.html",
      communication_status: "no_reply",
      effective_stage: "applied",
    };

    setupBackend({
      jobs: [jobItem],
      configOverrides: {
        llm_enabled: true,
        llm_config: {
          provider: "deepseek",
          base_url: "https://api.deepseek.com/v1",
          model: "deepseek-chat",
          insecure: false,
        },
      },
    });
    const { unmount } = render(<ChatThreadPanel job={jobItem} inline />);

    fireEvent.click(screen.getByRole("button", { name: "补充亮点" }));
    await waitFor(() => expect(screen.getByText("AI 起草")).toBeInTheDocument());
    expect(backend.commandCalls("draft_followup_result")).toHaveLength(1);
    unmount();

    setupBackend({
      jobs: [jobItem],
      configOverrides: { llm_enabled: false, llm_config: null },
    });
    render(<ChatThreadPanel job={jobItem} inline />);

    fireEvent.click(screen.getByRole("button", { name: "补充亮点" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());
    expect(screen.queryByText("AI 起草")).not.toBeInTheDocument();
  });

  it("T1-CF14-04 & T1-CF14-05: 复制话术、打开原平台回复（zhipin.com）与复制后 1-click 推进阶段", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const jobItem: JobListItem = {
      ...job,
      id: "boss:copy-open",
      source_url: "https://www.zhipin.com/job_detail/copy-open.html",
      communication_status: "replied",
      effective_stage: "replied",
      pipeline_stage: "replied",
    };
    setupBackend({ jobs: [jobItem] });
    const onJobUpdated = vi.fn();

    render(<ChatThreadPanel job={jobItem} inline onJobUpdated={onJobUpdated} />);

    // 1. 生成 confirm_interview -> 复制 -> 打开原平台 -> 标记为已约面
    fireEvent.click(screen.getByRole("button", { name: "确认面试" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());

    const textarea = screen.getByPlaceholderText("选择上方场景生成话术，或直接输入") as HTMLTextAreaElement;
    const confirmDraft = textarea.value;
    expect(confirmDraft.length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledWith(confirmDraft));

    fireEvent.click(screen.getByRole("button", { name: /打开原平台回复/ }));
    await waitFor(() => expect(backend.commandCalls("job_open_source")).toHaveLength(1));
    expect(backend.state.openedExternalUrls).toEqual([
      "https://www.zhipin.com/job_detail/copy-open.html",
    ]);

    fireEvent.click(await screen.findByRole("button", { name: "标记为已约面" }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    expect(backend.state.jobs[0]?.pipeline_stage).toBe("interview_scheduled");
    expect(onJobUpdated).toHaveBeenCalledWith(
      expect.objectContaining({ pipeline_stage: "interview_scheduled" }),
    );

    // 2. 切换至 polite_decline -> 复制 -> 标记为已婉拒
    fireEvent.click(screen.getByRole("button", { name: "礼貌婉拒" }));
    await waitFor(() => expect(textarea.value).not.toBe(confirmDraft));
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));

    fireEvent.click(await screen.findByRole("button", { name: "标记为已婉拒" }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(2));
    expect(backend.state.jobs[0]?.pipeline_stage).toBe("rejected");
  });

  it("T2-CF14-01 & T2-CF14-02: 手工编辑触发覆盖保护（取消保留/确认覆盖），遍历全部 4 种话术+复制+打开原平台+阶段同步，callLog 零自动发送/RPA", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const jobItem: JobListItem = {
      ...job,
      id: "boss:readonly-all",
      source_url: "https://www.zhipin.com/job_detail/readonly-all.html",
      communication_status: "replied",
      effective_stage: "replied",
      pipeline_stage: "replied",
    };
    setupBackend({ jobs: [jobItem] });

    render(<ChatThreadPanel job={jobItem} inline />);

    // 生成补充亮点并手工编辑「自定义补充」
    fireEvent.click(screen.getByRole("button", { name: "补充亮点" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());

    const textarea = screen.getByPlaceholderText("选择上方场景生成话术，或直接输入") as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: "自定义补充" } });

    // 点击「礼貌跟进」-> 触发覆盖保护 -> 取消（「保留编辑」）保留「自定义补充」
    fireEvent.click(screen.getByRole("button", { name: "礼貌跟进" }));
    expect(screen.getByRole("button", { name: "确认覆盖" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "保留编辑" }));
    expect(textarea.value).toBe("自定义补充");

    // 再次点击「礼貌跟进」-> 点击「确认覆盖」替换草稿
    fireEvent.click(screen.getByRole("button", { name: "礼貌跟进" }));
    fireEvent.click(screen.getByRole("button", { name: "确认覆盖" }));
    await waitFor(() => expect(textarea.value).not.toBe("自定义补充"));

    // 遍历确认面试 + 复制 + 打开原平台 + 标记为已约面 + 礼貌婉拒
    fireEvent.click(screen.getByRole("button", { name: "确认面试" }));
    await waitFor(() => expect(backend.commandCalls("draft_followup_result")).toHaveLength(3));
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    fireEvent.click(screen.getByRole("button", { name: /打开原平台回复/ }));
    await waitFor(() => expect(backend.commandCalls("job_open_source")).toHaveLength(1));
    fireEvent.click(await screen.findByRole("button", { name: "标记为已约面" }));
    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));

    fireEvent.click(screen.getByRole("button", { name: "礼貌婉拒" }));
    await waitFor(() => expect(backend.commandCalls("draft_followup_result")).toHaveLength(4));

    const commands = backend.callLog.map((entry) => entry.command);
    const allowed = new Set([
      "chat_messages_by_job",
      "draft_followup_result",
      "job_open_source",
      "job_update_crm",
    ]);
    for (const cmd of commands) {
      expect(allowed.has(cmd)).toBe(true);
    }
    expect(commands).not.toContain("start_job_task");
  });

  it("silently refreshes messages when latest_message_at changes and drops stale stage-cue writes after switching jobs", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const jobA: JobListItem = {
      ...job,
      id: "boss:chat-a",
      communication_status: "replied",
      effective_stage: "replied",
      pipeline_stage: "replied",
      latest_message_at: 1_700_000_000_000,
      unread_count: 0,
    };
    const jobB: JobListItem = {
      ...job,
      id: "boss:chat-b",
      title: "另一岗位",
      communication_status: "replied",
      effective_stage: "replied",
      pipeline_stage: "replied",
      latest_message_at: 1_700_000_000_000,
      unread_count: 0,
    };
    setupBackend({
      jobs: [jobA, jobB],
      chatsByJob: {
        "boss:chat-a": [
          {
            ...message("1", true, "初始消息内容", 1_700_000_000_000),
            job_id: "boss:chat-a",
          },
        ],
      },
    });

    const onJobUpdated = vi.fn();
    const { rerender } = render(
      <ChatThreadPanel job={jobA} inline onJobUpdated={onJobUpdated} />,
    );
    expect(await screen.findByText("初始消息内容")).toBeInTheDocument();

    // Backend receives a new message; parent job prop gets updated latest_message_at / unread_count
    backend.state.chatsByJob["boss:chat-a"] = [
      ...backend.state.chatsByJob["boss:chat-a"],
      {
        ...message("2", true, "刚收到的新消息", 1_700_000_060_000),
        job_id: "boss:chat-a",
      },
    ];
    rerender(
      <ChatThreadPanel
        job={{ ...jobA, latest_message_at: 1_700_000_060_000, unread_count: 1 }}
        inline
        onJobUpdated={onJobUpdated}
      />,
    );
    expect(await screen.findByText("刚收到的新消息")).toBeInTheDocument();
    expect(screen.getByText("初始消息内容")).toBeInTheDocument();

    // Generate confirm_interview cue, copy, then start stage update and switch to jobB before it resolves
    fireEvent.click(screen.getByRole("button", { name: "确认面试" }));
    await waitFor(() => expect(screen.getByText("本地模板")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: /复制话术/ }));
    const stageBtn = await screen.findByRole("button", { name: "标记为已约面" });

    let resolveCrm!: (value: unknown) => void;
    const prevImpl = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args) => {
      if (cmd === "job_update_crm") {
        return new Promise((resolve) => {
          resolveCrm = resolve;
        });
      }
      return prevImpl(cmd, args);
    });

    fireEvent.click(stageBtn);
    rerender(<ChatThreadPanel job={jobB} inline onJobUpdated={onJobUpdated} />);

    resolveCrm({
      success: true,
      data: { ...jobA, pipeline_stage: "interview_scheduled" },
      error: null,
    });
    await new Promise((r) => setTimeout(r, 20));

    // Stale response for jobA must not trigger onJobUpdated after switching to jobB
    expect(onJobUpdated).not.toHaveBeenCalled();
  });
});
