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

vi.mock("@tauri-apps/plugin-dialog", async () => {
  const { tauriDialogMock } = await import("@/test/fakeTauriBackend");
  return tauriDialogMock;
});

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal } from "antd";
import { invoke } from "@tauri-apps/api/core";
import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  tauriCoreMock,
  type FakeBackendInit,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import JobBrief, { buildInterviewCheatSheetFilename } from "./JobBrief";
import type { JobDetail, JobListItem, ParsedJobDescription } from "../../types/job-detail";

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

// vitest 没开 globals，testing-library 的自动清理不会注册，
// 上一个用例的 DOM 会留到下一个用例里造成重复匹配
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

const baseJob: JobDetail = {
  id: "demo",
  platform: "boss",
  title: "AI 应用架构师",
  company_name: "示例科技",
  salary: "30-55K·16薪",
  location: " 深圳·南山区 ",
  detail: "原文留在库里，页面渲染的是后端清洗后的结果",
  is_reply: false,
  is_send_resume: false,
  created_at: "2026-08-06 16:08:27",
  resume_sent_at: null,
  updated_at: "2026-08-12 09:30:11",
};

/** 与 Rust 侧 `job_description::parse` 的返回结构一致 */
function described(overrides: Partial<ParsedJobDescription> = {}): ParsedJobDescription {
  return {
    sections: [],
    highlights: [],
    workplace: null,
    recruiter: null,
    clean_text: "",
    empty: true,
    ...overrides,
  };
}

const mockDescription = (value: ParsedJobDescription) =>
  vi.mocked(invoke).mockResolvedValue({ success: true, data: value, error: null });

describe("JobBrief", () => {
  it("51job提交待确认时仍可明确允许重试，即使提醒已被清空", async () => {
    const pending = { ...baseJob, id: "51job:173034896", platform: "51job" as const, resume_delivery_pending: true };
    const onDeliveryResolved = vi.fn();
    vi.mocked(invoke).mockImplementation(async command => command === "job51_resolve_delivery"
      ? { success: true, data: { ...pending, resume_delivery_pending: false }, error: null }
      : { success: true, data: described(), error: null });
    render(<JobBrief job={pending} onDeliveryResolved={onDeliveryResolved} />);
    expect(screen.getByText("投递待确认")).toBeInTheDocument();
    expect(screen.getByText("前程无忧")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "允许重试" }));
    await waitFor(() => expect(screen.getByText("允许下次任务重新投递？")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "OK" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("job51_resolve_delivery", { id: pending.id, delivered: false }));
    await waitFor(() => expect(onDeliveryResolved).toHaveBeenCalledWith(expect.objectContaining({ resume_delivery_pending: false })));
  });
  it("把后端切好的小节铺开", async () => {
    mockDescription(
      described({
        empty: false,
        clean_text: "职位描述\n负责 Agent 系统的架构设计；\n任职要求\n三年以上后端研发经验。",
        sections: [
          { title: "职位描述", items: ["负责 Agent 系统的架构设计；"] },
          { title: "任职要求", items: ["三年以上后端研发经验。"] },
        ],
        workplace: "深圳南山区示例园区 3 栋",
        recruiter: {
          name: "张明",
          status: "在线",
          company: "示例科技",
          role: "HR.招聘专员",
        },
      }),
    );

    render(<JobBrief job={baseJob} />);

    await waitFor(() => expect(screen.getByText("职位描述")).toBeInTheDocument());
    expect(screen.getByText("任职要求")).toBeInTheDocument();
    expect(screen.getByText("负责 Agent 系统的架构设计；")).toBeInTheDocument();
    expect(screen.getByText(/示例园区 3 栋/)).toBeInTheDocument();
    expect(screen.getByText(/张明/)).toBeInTheDocument();
  });

  it("岗位头部不等后端，本地字段直接渲染", () => {
    mockDescription(described());
    render(<JobBrief job={baseJob} />);

    // 描述还在路上时，标题公司薪资就该看得见
    expect(screen.getByText("AI 应用架构师")).toBeInTheDocument();
    expect(screen.getByText("示例科技")).toBeInTheDocument();
    expect(screen.getByText("30-55K·16薪")).toBeInTheDocument();
  });

  it("没抓到岗位描述时给出明确提示，而不是空白一片", async () => {
    mockDescription(described());
    render(<JobBrief job={baseJob} />);

    await waitFor(() =>
      expect(screen.getByText("这个岗位还没抓到岗位描述")).toBeInTheDocument(),
    );
  });

  it("猎聘没有 JD 正文，只提条件标签与招聘者，原文收进折叠区", async () => {
    mockDescription(
      described({
        empty: false,
        highlights: ["1-3年", "本科", "100-499人"],
        clean_text: "AI开发工程师 【 广州-黄埔区 】 8-15k 1-3年 本科 西麦科技 计算机软件新三板上市100-499人 杨女士·人事专员 1天前在线",
        recruiter: { name: "杨女士", role: "人事专员", status: "1天前在线", company: "" },
      }),
    );

    render(<JobBrief job={{ ...baseJob, platform: "liepin" }} />);

    await waitFor(() => expect(screen.getByText("1-3年")).toBeInTheDocument());
    expect(screen.getByText("本科")).toBeInTheDocument();
    expect(screen.getByText("100-499人")).toBeInTheDocument();
    expect(screen.getByText(/杨女士/)).toBeInTheDocument();
    // 原文默认收起，同样的内容不铺两遍
    expect(screen.getByText("查看抓取原文")).toBeInTheDocument();
    expect(screen.queryByText(/新三板上市/)).not.toBeInTheDocument();
  });

  it("解析取不到时退回空态，不把整页拖成错误", async () => {
    vi.mocked(invoke).mockRejectedValue(new Error("命令不可用"));
    render(<JobBrief job={baseJob} />);

    await waitFor(() =>
      expect(screen.getByText("这个岗位还没抓到岗位描述")).toBeInTheDocument(),
    );
    expect(screen.getByText("AI 应用架构师")).toBeInTheDocument();
  });

  it("保存面试时间与笔记时通过 job_update_crm 持久化", async () => {
    const onJobUpdated = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...baseJob, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    render(<JobBrief job={baseJob} onJobUpdated={onJobUpdated} />);

    fireEvent.change(
      screen.getByPlaceholderText("例如：本周四 14:30 一面 · 腾讯会议"),
      { target: { value: "周五 15:00 一面" } },
    );
    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "重点准备高并发与 Rust 异步" } },
    );
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: baseJob.id,
        patch: {
          interview_at: "周五 15:00 一面",
          notes: "重点准备高并发与 Rust 异步",
        },
      }),
    );
    expect(onJobUpdated).toHaveBeenCalledWith(
      expect.objectContaining({
        id: baseJob.id,
        interview_at: "周五 15:00 一面",
        notes: "重点准备高并发与 Rust 异步",
      }),
    );
  });

  it("在 600ms 防抖窗口内切换岗位时，会立即 flush 上一个岗位的未保存笔记、面试时间与阶段", async () => {
    vi.mocked(invoke).mockClear();
    const onJobUpdated = vi.fn();
    const jobA: JobDetail = {
      ...baseJob,
      id: "boss:job-a",
      title: "高级前端工程师",
      company_name: "甲公司",
      pipeline_stage: "replied",
      interview_at: null,
      notes: "旧笔记",
    };
    const jobB: JobDetail = {
      ...baseJob,
      id: "boss:job-b",
      title: "全栈架构师",
      company_name: "乙公司",
      pipeline_stage: "applied",
      interview_at: "2026-12-09 10:00 终面",
      notes: "乙公司既有笔记",
    };

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...jobA, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    const { rerender } = render(<JobBrief job={jobA} onJobUpdated={onJobUpdated} />);

    // 在 600ms 防抖自动保存触发前修改 jobA 的阶段、面试时间与笔记
    const stageCombobox = screen.getByRole("combobox");
    fireEvent.mouseDown(stageCombobox);
    fireEvent.click(await screen.findByText("已约面"));

    fireEvent.change(
      screen.getByPlaceholderText("例如：本周四 14:30 一面 · 腾讯会议"),
      { target: { value: "明天 14:30 技术一面" } },
    );
    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "一定要保存的甲公司面试复盘" } },
    );

    // 尚未超过 600ms，不应当已触发自动保存
    expect(invoke).not.toHaveBeenCalledWith("job_update_crm", expect.anything());

    // 立即切换到 jobB（模拟通过 ⌘K 或顶部倒计时条切换抽屉岗位）
    rerender(<JobBrief job={jobB} onJobUpdated={onJobUpdated} />);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: "boss:job-a",
        patch: {
          pipeline_stage: "interview_scheduled",
          interview_at: "明天 14:30 技术一面",
          notes: "一定要保存的甲公司面试复盘",
        },
      }),
    );
    expect(onJobUpdated).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "boss:job-a",
        pipeline_stage: "interview_scheduled",
        interview_at: "明天 14:30 技术一面",
        notes: "一定要保存的甲公司面试复盘",
      }),
    );

    // 切换后页面正确展示 jobB 的字段，不会被 jobA 草稿污染
    expect(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
    ).toHaveValue("乙公司既有笔记");
  });

  it("在 600ms 防抖窗口内卸载组件时，会立即 flush 未保存的 CRM 编辑", async () => {
    vi.mocked(invoke).mockClear();
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...baseJob, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    const { unmount } = render(<JobBrief job={baseJob} />);

    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "按 Esc 关闭抽屉前刚写完的笔记" } },
    );
    expect(invoke).not.toHaveBeenCalledWith("job_update_crm", expect.anything());

    unmount();

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: baseJob.id,
        patch: {
          notes: "按 Esc 关闭抽屉前刚写完的笔记",
        },
      }),
    );
  });

  it("展示招聘者活跃度、AI 初筛、低回复标签以及可点击跳转的跨平台关联岗位", async () => {
    mockDescription(described());
    const onSelectJob = vi.fn();
    render(
      <JobBrief
        job={{
          ...baseJob,
          recruiter_active_time: "刚刚活跃",
          pre_match_score: 86,
          pre_match_reason: "技术栈与 Rust/React 全栈高度吻合",
          company_reply_stats: {
            total_jobs: 3,
            replied_jobs: 0,
            rejected_jobs: 1,
            reply_rate: 0,
          },
          cross_platform_siblings: [
            {
              id: "liepin:9001",
              platform: "liepin",
              title: "AI 系统架构师",
              stage: "rejected",
              is_rejected: true,
              created_at: Date.now() - 3_600_000,
            },
            {
              id: "51job:9002",
              platform: "51job",
              title: "全栈技术专家",
              stage: "applied",
              is_rejected: false,
              created_at: Date.now() - 7_200_000,
            },
          ],
        }}
        onSelectJob={onSelectJob}
      />,
    );

    expect(screen.getByText("刚刚活跃")).toBeInTheDocument();
    expect(screen.getByText("初筛 86")).toBeInTheDocument();
    expect(screen.getByText("技术栈与 Rust/React 全栈高度吻合")).toBeInTheDocument();
    expect(screen.getByText("该公司 3 岗 0 回复")).toBeInTheDocument();
    expect(screen.getByText("同公司关联记录 · 2")).toBeInTheDocument();
    expect(screen.getByText("曾婉拒")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /AI 系统架构师/ }));
    expect(onSelectJob).toHaveBeenCalledWith("liepin:9001");
  });

  it("当存在 extracted_interview_hint 且面试时间为空时，一键填入面试时间与会议链接并持久化且自动推进阶段", async () => {
    vi.mocked(invoke).mockClear();
    const onJobUpdated = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...baseJob, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    render(
      <JobBrief
        job={{
          ...baseJob,
          effective_stage: "replied",
          interview_at: null,
          extracted_interview_hint: {
            suggested_time: "2026-12-08 14:30",
            meeting_link: "https://meeting.tencent.com/dm/abc123",
            source_excerpt: "约在 2026-12-08 14:30 腾讯会议一面",
          },
        }}
        onJobUpdated={onJobUpdated}
      />,
    );

    expect(screen.getByText("识别到约面 · 2026-12-08 14:30")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "填入面试时间" }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: baseJob.id,
        patch: expect.objectContaining({
          pipeline_stage: "interview_scheduled",
          interview_at: "2026-12-08 14:30",
          interview_rounds: expect.arrayContaining([
            expect.objectContaining({
              round_name: "一面",
              meeting_link: "https://meeting.tencent.com/dm/abc123",
            }),
          ]),
        }),
      }),
    );
    expect(onJobUpdated).toHaveBeenCalled();
    expect(screen.queryByText(/识别到约面/)).not.toBeInTheDocument();
  });

  it("当 extracted_interview_hint 仅含会议链接时仍展示提示，填入后加入一面轮次并隐藏提示，且不降级高阶段", async () => {
    vi.mocked(invoke).mockClear();
    const onJobUpdated = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...baseJob, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    render(
      <JobBrief
        job={{
          ...baseJob,
          pipeline_stage: "interviewing",
          effective_stage: "interviewing",
          interview_at: "2026-12-09 10:00",
          extracted_interview_hint: {
            suggested_time: "",
            meeting_link: "https://vc.feishu.cn/j/123456",
            source_excerpt: "飞书会议链接 https://vc.feishu.cn/j/123456",
          },
        }}
        onJobUpdated={onJobUpdated}
      />,
    );

    expect(screen.getByText("识别到会议链接")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "填入会议链接" }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: baseJob.id,
        patch: {
          interview_rounds: expect.arrayContaining([
            expect.objectContaining({
              round_name: "一面",
              scheduled_at: "2026-12-09 10:00",
              meeting_link: "https://vc.feishu.cn/j/123456",
            }),
          ]),
        },
      }),
    );
    expect(screen.queryByText("识别到会议链接")).not.toBeInTheDocument();
  });

  it("快捷备注模板按钮向既有备注末尾追加结构化骨架而不覆盖原内容", () => {
    mockDescription(described());
    render(<JobBrief job={{ ...baseJob, notes: "HR 强调看重分布式落地经验" }} />);

    fireEvent.click(screen.getByRole("button", { name: "一面复盘" }));
    fireEvent.click(screen.getByRole("button", { name: "反问清单" }));

    const textarea = screen.getByPlaceholderText(
      "记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比...",
    ) as HTMLTextAreaElement;
    expect(textarea.value).toContain("HR 强调看重分布式落地经验");
    expect(textarea.value).toContain("### 一面复盘");
    expect(textarea.value).toContain("### 反问清单");
  });

  it("支持多轮面试记录新增、编辑、导出本轮日程 .ics、打开会议链接与删除并通过 job_update_crm 保存（清空发 []）", async () => {
    backend.setIsTauri(false);
    vi.mocked(invoke).mockClear();
    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    const createObjectURL = vi.fn(() => "blob:round-ics");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...baseJob, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    try {
      render(
        <JobBrief
          job={{
            ...baseJob,
            pipeline_stage: "interviewing",
          }}
        />,
      );

      fireEvent.click(screen.getByRole("button", { name: /添加面试轮次/ }));

      // 轮次时间为空时不展示导出本轮日程按钮
      expect(screen.queryByRole("button", { name: "导出本轮日程" })).not.toBeInTheDocument();

      fireEvent.change(screen.getByLabelText("轮次时间"), {
        target: { value: "2026-12-10 15:00" },
      });
      fireEvent.change(screen.getByLabelText("面试官"), {
        target: { value: "李总监" },
      });
      fireEvent.change(screen.getByLabelText("会议链接"), {
        target: { value: "https://meeting.tencent.com/dm/xyz999" },
      });
      fireEvent.change(screen.getByLabelText("轮次复盘"), {
        target: { value: "深挖了异步调度与容错" },
      });

      const exportRoundBtn = screen.getByRole("button", { name: "导出本轮日程" });
      fireEvent.click(exportRoundBtn);
      await waitFor(() => expect(clickSpy).toHaveBeenCalledTimes(1));
      const appendedAnchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(appendedAnchor?.download).toBe("面试-示例科技-AI-应用架构师-一面.ics");

      fireEvent.click(screen.getByRole("button", { name: /进入会议/ }));
      expect(openSpy).toHaveBeenCalledWith(
        "https://meeting.tencent.com/dm/xyz999",
        "_blank",
        "noopener,noreferrer",
      );

      fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith("job_update_crm", {
          id: baseJob.id,
          patch: {
            interview_rounds: [
              expect.objectContaining({
                round_name: "一面",
                scheduled_at: "2026-12-10 15:00",
                interviewer: "李总监",
                meeting_link: "https://meeting.tencent.com/dm/xyz999",
                notes: "深挖了异步调度与容错",
              }),
            ],
          },
        }),
      );

      // 删除轮次后应传 [] 而非 null
      fireEvent.click(screen.getByRole("button", { name: "删除轮次" }));
      fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
      await waitFor(() =>
        expect(invoke).toHaveBeenLastCalledWith("job_update_crm", {
          id: baseJob.id,
          patch: {
            interview_rounds: [],
          },
        }),
      );
    } finally {
      openSpy.mockRestore();
      clickSpy.mockRestore();
      appendSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });

  it("Offer 阶段展示 Offer 对比面板并实时计算预估年包且自动持久化", async () => {
    vi.mocked(invoke).mockClear();
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "job_update_crm") {
        const patch = (args as { patch: Record<string, unknown> }).patch;
        return { success: true, data: { ...baseJob, ...patch }, error: null };
      }
      return { success: true, data: described(), error: null };
    });

    render(
      <JobBrief
        job={{
          ...baseJob,
          pipeline_stage: "offer",
        }}
      />,
    );

    expect(screen.getByText("Offer 对比")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("月薪"), { target: { value: "30" } });
    fireEvent.change(screen.getByLabelText("薪资月数"), { target: { value: "16" } });
    fireEvent.change(screen.getByLabelText("年终奖"), { target: { value: "2-4 个月绩效" } });
    fireEvent.change(screen.getByLabelText("截止日期"), { target: { value: "2026-12-20" } });

    await waitFor(() =>
      expect(screen.getByText("预估年包 48.0 万")).toBeInTheDocument(),
    );

    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("job_update_crm", {
        id: baseJob.id,
        patch: {
          offer_package: expect.objectContaining({
            base_monthly_k: 30,
            months: 16,
            bonus_note: "2-4 个月绩效",
            deadline: "2026-12-20",
          }),
        },
      }),
    );
  });

  it("T1-CF09-04: 51job 投递待确认点击「确认已投递」调用 job51_resolve_delivery({ delivered: true }) 并清除待确认状态", async () => {
    const pendingJob: JobListItem = {
      ...baseJob,
      id: "51job:173034900",
      platform: "51job",
      is_send_resume: false,
      resume_delivery_pending: true,
      communication_status: "no_reply",
      effective_stage: "pending",
    };
    setupBackend({ jobs: [pendingJob] });
    const onDeliveryResolved = vi.fn();

    render(<JobBrief job={pendingJob} onDeliveryResolved={onDeliveryResolved} />);
    expect(screen.getByText("投递待确认")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "确认已投递" }));
    await waitFor(() => expect(screen.getByText("已在51job核实投递成功？")).toBeInTheDocument());
    fireEvent.click(screen.getByRole("button", { name: "OK" }));

    await waitFor(() =>
      expect(backend.commandCalls("job51_resolve_delivery")).toHaveLength(1),
    );
    expect(backend.commandCalls("job51_resolve_delivery")[0]?.args).toEqual({
      id: pendingJob.id,
      delivered: true,
    });
    await waitFor(() =>
      expect(onDeliveryResolved).toHaveBeenCalledWith(
        expect.objectContaining({
          id: pendingJob.id,
          resume_delivery_pending: false,
          is_send_resume: true,
        }),
      ),
    );
  });

  it("T1-CF13-01: 完整渲染 job_description_view 的 sections、highlights、workplace、recruiter 与跨平台关联岗位", async () => {
    const richJob: JobListItem = {
      ...baseJob,
      id: "boss:rich-1",
      communication_status: "replied",
      effective_stage: "replied",
      cross_platform_siblings: [
        {
          id: "liepin:rich-2",
          platform: "liepin",
          title: "AI 平台负责人",
          stage: "applied",
          is_rejected: false,
          created_at: Date.now() - 3_600_000,
        },
      ],
    };
    setupBackend({
      jobs: [richJob],
      jobDescriptions: {
        [richJob.id]: described({
          empty: false,
          clean_text: "岗位职责\n主导大模型工程化\n岗位要求\n精通 Rust",
          sections: [
            { title: "岗位职责", items: ["主导大模型工程化"] },
            { title: "岗位要求", items: ["精通 Rust"] },
          ],
          highlights: ["带团队", "高并发"],
          workplace: "上海徐汇区漕河泾园区",
          recruiter: { name: "王敏", role: "技术招聘", status: "今日活跃", company: "示例科技" },
        }),
      },
    });

    render(<JobBrief job={richJob} />);

    await waitFor(() => expect(screen.getByText("岗位职责")).toBeInTheDocument());
    expect(screen.getByText("主导大模型工程化")).toBeInTheDocument();
    expect(screen.getByText("岗位要求")).toBeInTheDocument();
    expect(screen.getByText("精通 Rust")).toBeInTheDocument();
    expect(screen.getByText("带团队")).toBeInTheDocument();
    expect(screen.getByText("高并发")).toBeInTheDocument();
    expect(screen.getByText("上海徐汇区漕河泾园区")).toBeInTheDocument();
    expect(screen.getByText(/王敏/)).toBeInTheDocument();
    expect(screen.getByText("同公司关联记录 · 1")).toBeInTheDocument();
    expect(screen.getByText("AI 平台负责人")).toBeInTheDocument();
  });

  it("T1-CF13-02: 编辑 notes/pipeline_stage/interview_rounds/offer_package 仅调用 job_update_crm 且后端保留 is_reply 与 is_send_resume", async () => {
    const trackedJob: JobListItem = {
      ...baseJob,
      id: "boss:crm-preserve",
      is_reply: true,
      is_send_resume: true,
      resume_sent_at: "2026-12-01 09:05:00",
      communication_status: "replied",
      effective_stage: "replied",
      pipeline_stage: "replied",
    };
    setupBackend({ jobs: [trackedJob] });

    render(<JobBrief job={trackedJob} />);

    const stageCombobox = screen.getByRole("combobox");
    fireEvent.mouseDown(stageCombobox);
    fireEvent.click(await screen.findByText("已拿 Offer"));

    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "谈薪关键点：看重期权归属" } },
    );
    fireEvent.click(screen.getByRole("button", { name: /添加面试轮次/ }));
    fireEvent.change(screen.getByLabelText("轮次时间"), {
      target: { value: "2026-12-12 14:00" },
    });
    fireEvent.change(screen.getByLabelText("月薪"), { target: { value: "42" } });
    fireEvent.change(screen.getByLabelText("薪资月数"), { target: { value: "16" } });

    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));

    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    expect(backend.commandCalls("job_update")).toHaveLength(0);
    const saved = backend.state.jobs.find((j) => j.id === trackedJob.id)!;
    expect(saved.pipeline_stage).toBe("offer");
    expect(saved.notes).toBe("谈薪关键点：看重期权归属");
    expect(saved.interview_rounds).toHaveLength(1);
    expect(saved.offer_package).toMatchObject({ base_monthly_k: 42, months: 16 });
    expect(saved.is_reply).toBe(true);
    expect(saved.is_send_resume).toBe(true);
  });

  it("T1-CF13-03: applied 阶段岗位点击「填入面试时间」设置 interview_at、追加一面并推进到 interview_scheduled", async () => {
    const appliedJob: JobListItem = {
      ...baseJob,
      id: "boss:hint-time",
      is_send_resume: true,
      communication_status: "no_reply",
      effective_stage: "applied",
      pipeline_stage: "applied",
      interview_at: null,
      extracted_interview_hint: {
        suggested_time: "明天 14:30",
        meeting_link: "https://meeting.tencent.com/j/1",
        source_excerpt: "约明天 14:30 腾讯会议一面",
      },
    };
    setupBackend({ jobs: [appliedJob] });
    const onJobUpdated = vi.fn();

    render(<JobBrief job={appliedJob} onJobUpdated={onJobUpdated} />);

    expect(screen.getByText("识别到约面 · 明天 14:30")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "填入面试时间" }));

    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    const saved = backend.state.jobs.find((j) => j.id === appliedJob.id)!;
    expect(saved.pipeline_stage).toBe("interview_scheduled");
    expect(saved.interview_at).toBeTruthy();
    expect(saved.interview_rounds).toEqual([
      expect.objectContaining({
        round_name: "一面",
        meeting_link: "https://meeting.tencent.com/j/1",
      }),
    ]);
    expect(onJobUpdated).toHaveBeenCalled();
  });

  it("T1-CF13-05: Tauri 环境下点击轮次「进入会议」调用 open_external_url 并记录到 openedExternalUrls", async () => {
    const roundJob: JobListItem = {
      ...baseJob,
      id: "boss:zoom-1",
      pipeline_stage: "interview_scheduled",
      effective_stage: "interview_scheduled",
      communication_status: "interview_invited",
      interview_rounds: [
        {
          id: "r-zoom",
          round_name: "一面",
          scheduled_at: "2026-12-15 15:00",
          meeting_link: "https://zoom.us/j/123456",
          outcome: "scheduled",
        },
      ],
    };
    setupBackend({ isTauri: true, jobs: [roundJob] });

    render(<JobBrief job={roundJob} />);

    fireEvent.click(screen.getByRole("button", { name: /进入会议/ }));

    await waitFor(() =>
      expect(backend.commandCalls("open_external_url")).toHaveLength(1),
    );
    expect(backend.commandCalls("open_external_url")[0]?.args).toEqual({
      url: "https://zoom.us/j/123456",
    });
    expect(backend.state.openedExternalUrls).toEqual(["https://zoom.us/j/123456"]);
  });

  it("T2-CF13-01: extracted_interview_hint 仅含会议链接时 applied 阶段点击「填入会议链接」写入一面并推进到 interview_scheduled", async () => {
    const linkOnlyApplied: JobListItem = {
      ...baseJob,
      id: "boss:link-only-applied",
      is_send_resume: true,
      communication_status: "no_reply",
      pipeline_stage: "applied",
      effective_stage: "applied",
      extracted_interview_hint: {
        suggested_time: "",
        meeting_link: "https://meeting.tencent.com/j/999",
        source_excerpt: "腾讯会议链接 https://meeting.tencent.com/j/999",
      },
    };
    setupBackend({ jobs: [linkOnlyApplied] });

    render(<JobBrief job={linkOnlyApplied} />);

    expect(screen.getByText("识别到会议链接")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "填入会议链接" }));

    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    const saved = backend.state.jobs.find((j) => j.id === linkOnlyApplied.id)!;
    expect(saved.pipeline_stage).toBe("interview_scheduled");
    expect(saved.interview_rounds).toEqual([
      expect.objectContaining({
        round_name: "一面",
        meeting_link: "https://meeting.tencent.com/j/999",
      }),
    ]);
  });

  it("T2-CF13-03: 0/null/负值/NaN OfferPackage 不渲染 NaN 万或 0.0 万，清空既有 Offer 后持久化 offer_package: null", async () => {
    const badOffers: Array<JobListItem["offer_package"]> = [
      { base_monthly_k: 0, months: null },
      { base_monthly_k: -10, months: Number.NaN },
    ];

    for (const pkg of badOffers) {
      const badJob: JobListItem = {
        ...baseJob,
        id: "boss:bad-offer",
        pipeline_stage: "offer",
        effective_stage: "offer",
        communication_status: "replied",
        offer_package: pkg,
      };
      setupBackend({ jobs: [badJob] });
      const { unmount } = render(<JobBrief job={badJob} />);
      expect(screen.queryByText(/预估年包/)).not.toBeInTheDocument();
      expect(document.body.textContent).not.toContain("NaN");
      expect(document.body.textContent).not.toContain("0.0 万");
      unmount();
    }

    const existingOfferJob: JobListItem = {
      ...baseJob,
      id: "boss:clear-offer",
      pipeline_stage: "offer",
      effective_stage: "offer",
      communication_status: "replied",
      offer_package: { base_monthly_k: 30, months: 16 },
    };
    setupBackend({ jobs: [existingOfferJob] });
    render(<JobBrief job={existingOfferJob} />);

    expect(screen.getByText("预估年包 48.0 万")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("月薪"), { target: { value: "" } });
    fireEvent.change(screen.getByLabelText("薪资月数"), { target: { value: "" } });

    expect(screen.queryByText(/预估年包/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));

    await waitFor(() => expect(backend.commandCalls("job_update_crm")).toHaveLength(1));
    expect(backend.commandCalls("job_update_crm")[0]?.args).toEqual({
      id: existingOfferJob.id,
      patch: { offer_package: null },
    });
    expect(backend.state.jobs[0]?.offer_package).toBeNull();
  });

  it("T2-CF13-04: javascript:alert(1) 与 ftp://bad.host 会议链接隐藏「进入会议」按钮且不打开外链", () => {
    const unsafeJob: JobListItem = {
      ...baseJob,
      id: "boss:unsafe-links",
      pipeline_stage: "interviewing",
      effective_stage: "interviewing",
      communication_status: "interview_invited",
      interview_rounds: [
        {
          id: "r-js",
          round_name: "一面",
          scheduled_at: "2026-12-10 14:00",
          meeting_link: "javascript:alert(1)",
          outcome: "scheduled",
        },
        {
          id: "r-ftp",
          round_name: "二面",
          scheduled_at: "2026-12-11 14:00",
          meeting_link: "ftp://bad.host/room",
          outcome: "scheduled",
        },
      ],
    };
    setupBackend({ isTauri: true, jobs: [unsafeJob] });

    render(<JobBrief job={unsafeJob} />);

    expect(screen.queryByRole("button", { name: /进入会议/ })).not.toBeInTheDocument();
    expect(backend.state.openedExternalUrls).toEqual([]);
  });

  it("T2-CF13-05: 配合假定时器在 600ms 防抖窗口内切换岗位与卸载均立即 flush 上个岗位的笔记", async () => {
    vi.useFakeTimers();
    const jobA: JobListItem = {
      ...baseJob,
      id: "boss:flush-a",
      notes: "A 初始笔记",
      communication_status: "no_reply",
      effective_stage: "applied",
    };
    const jobB: JobListItem = {
      ...baseJob,
      id: "boss:flush-b",
      notes: "B 初始笔记",
      communication_status: "no_reply",
      effective_stage: "applied",
    };
    setupBackend({ jobs: [jobA, jobB] });

    const { rerender, unmount } = render(<JobBrief job={jobA} />);
    const textarea = screen.getByPlaceholderText(
      "记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比...",
    );

    fireEvent.change(textarea, { target: { value: "A 切换前未满600ms的笔记" } });
    vi.advanceTimersByTime(300);
    expect(backend.commandCalls("job_update_crm")).toHaveLength(0);

    // 切换岗位立即 flush jobA
    await act(async () => {
      rerender(<JobBrief job={jobB} />);
      await Promise.resolve();
    });
    expect(backend.commandCalls("job_update_crm")).toHaveLength(1);
    expect(backend.commandCalls("job_update_crm")[0]?.args).toEqual({
      id: "boss:flush-a",
      patch: { notes: "A 切换前未满600ms的笔记" },
    });

    // 修改 jobB 后在 600ms 内卸载，立即 flush jobB
    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "B 卸载前未满600ms的笔记" } },
    );
    vi.advanceTimersByTime(200);
    expect(backend.commandCalls("job_update_crm")).toHaveLength(1);

    await act(async () => {
      unmount();
      await Promise.resolve();
    });
    expect(backend.commandCalls("job_update_crm")).toHaveLength(2);
    expect(backend.commandCalls("job_update_crm")[1]?.args).toEqual({
      id: "boss:flush-b",
      patch: { notes: "B 卸载前未满600ms的笔记" },
    });
    vi.useRealTimers();
  });

  it("GAP-02: 仅含冲刺包空壳的 InterviewJobAnalysis 保留初筛 88 徽章而不退化为匹配 0 分", async () => {
    const jobWithPreScore: JobListItem = {
      ...baseJob,
      id: "boss:prep-shell",
      pre_match_score: 88,
      communication_status: "no_reply",
      effective_stage: "applied",
    };
    setupBackend({ jobs: [jobWithPreScore] });

    render(
      <JobBrief
        job={jobWithPreScore}
        analysis={{
          job_id: jobWithPreScore.id,
          analyzed_at: "2026-12-02 10:00:00",
          fit_summary: "",
          match_score: 0,
          strengths: [],
          risks: [],
          skill_matrix: [],
          likely_questions: [],
          questions_to_ask_interviewer: [],
          search_summary: "",
          search_sources: [],
          chat_context: "",
          raw_response: "",
          parse_error: null,
          prep_pack: {
            generated_at: "2026-12-02 10:00:00",
            target_round: "一面",
            resume_tailor_diffs: [],
            star_pitches: [],
            salary_anchor: "40W",
            next_round_focus: [],
            interviewer_questions: [],
            prior_round_feedback_used: false,
          },
        }}
      />,
    );

    await waitFor(() => expect(screen.getByText("初筛 88")).toBeInTheDocument());
    expect(screen.queryByText(/匹配 0 分/)).not.toBeInTheDocument();
  });

  it("displays search_query and greet_variant in job metadata cleanly", async () => {
    const jobWithAttribution: JobDetail = {
      ...baseJob,
      search_query: "Rust 后端工程师",
      greet_variant: "技术栈直入",
    };

    render(<JobBrief job={jobWithAttribution} />);

    expect(await screen.findByText("搜索词")).toBeInTheDocument();
    expect(screen.getByText("Rust 后端工程师")).toBeInTheDocument();
    expect(screen.getByText("开场白变体")).toBeInTheDocument();
    expect(screen.getByText("技术栈直入")).toBeInTheDocument();
  });

  it("exports interview cheat sheet via export_job_interview_cheat_sheet + write_export_text_file", async () => {
    expect(
      buildInterviewCheatSheetFilename({
        company_name: "星辰/科技",
        title: "AI 架构师:核心",
      }),
    ).toBe("offerflow-interview-星辰-科技-AI-架构师-核心.md");

    const cheatJob: JobListItem = {
      ...baseJob,
      id: "boss:cheat-1",
      company_name: "星辰科技",
      title: "Rust 架构师",
      notes: "准备高并发调度案例",
      communication_status: "interview_invited",
      effective_stage: "interview_scheduled",
    };
    setupBackend({
      isTauri: true,
      nextSavePath: "/tmp/offerflow-interview-星辰科技-Rust-架构师.md",
      jobs: [cheatJob],
    });

    render(<JobBrief job={cheatJob} />);

    fireEvent.click(screen.getByRole("button", { name: /导出速查表/ }));

    await waitFor(() =>
      expect(backend.commandCalls("export_job_interview_cheat_sheet")).toHaveLength(1),
    );
    expect(backend.commandCalls("export_job_interview_cheat_sheet")[0]?.args).toEqual({
      jobId: "boss:cheat-1",
    });
    await waitFor(() =>
      expect(backend.commandCalls("write_export_text_file")).toHaveLength(1),
    );
    const written =
      backend.state.writtenFiles["/tmp/offerflow-interview-星辰科技-Rust-架构师.md"];
    expect(written).toContain("星辰科技 · Rust 架构师 面试速查表");
    expect(written).toContain("准备高并发调度案例");
  });

  it("serializes overlapping CRM writes per job and prevents stale external pipeline_stage from clobbering dirty edits", async () => {
    const job1: JobListItem = {
      ...baseJob,
      id: "boss:serial-crm",
      notes: "旧笔记",
      pipeline_stage: "replied",
      effective_stage: "replied",
      communication_status: "replied",
    };
    setupBackend({ jobs: [job1] });

    const resolvers: Array<(value: unknown) => void> = [];
    const patches: Array<Record<string, unknown>> = [];
    const baseImpl = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args) => {
      if (cmd === "job_update_crm") {
        patches.push((args as { patch: Record<string, unknown> }).patch);
        return new Promise((resolve) => {
          resolvers.push(resolve);
        });
      }
      return baseImpl(cmd, args);
    });

    const onJobUpdated = vi.fn();
    const { rerender } = render(<JobBrief job={job1} onJobUpdated={onJobUpdated} />);

    // First write: edit notes and click 保存进度 -> dispatches first job_update_crm immediately
    const textarea = screen.getByPlaceholderText(
      "记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比...",
    ) as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: "第一版复盘" } });
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
    await waitFor(() => expect(patches).toHaveLength(1));

    // While first write is still in flight, edit interview_at and click 保存进度 -> must queue until first resolves
    const interviewInput = screen.getByPlaceholderText("例如：本周四 14:30 一面 · 腾讯会议");
    fireEvent.change(interviewInput, { target: { value: "周五 15:00 一面" } });
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));
    await new Promise((r) => setTimeout(r, 20));
    expect(patches).toHaveLength(1);

    // Edit notes again locally (dirty) and simulate a stale external prop update -> must NOT overwrite local draft
    fireEvent.change(textarea, { target: { value: "本地未保存的新复盘" } });
    rerender(
      <JobBrief
        job={{ ...job1, notes: "来自旧轮询的笔记" }}
        onJobUpdated={onJobUpdated}
      />,
    );
    expect(textarea.value).toBe("本地未保存的新复盘");

    // Resolve first write -> second write immediately dispatches in serial order
    resolvers[0]({
      success: true,
      data: { ...job1, notes: "第一版复盘" },
      error: null,
    });
    await waitFor(() => expect(patches).toHaveLength(2));
    // Stale first response must NOT notify parent while newer write is queued
    expect(onJobUpdated).not.toHaveBeenCalled();

    resolvers[1]({
      success: true,
      data: { ...job1, notes: "第一版复盘", interview_at: "周五 15:00 一面" },
      error: null,
    });
    await waitFor(() => expect(onJobUpdated).toHaveBeenCalledTimes(1));
    expect(onJobUpdated).toHaveBeenCalledWith(
      expect.objectContaining({ interview_at: "周五 15:00 一面" }),
    );
  });
});
