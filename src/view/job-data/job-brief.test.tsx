import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import JobBrief from "./JobBrief";
import type { JobDetail, ParsedJobDescription } from "../../types/job-detail";

// vitest 没开 globals，testing-library 的自动清理不会注册，
// 上一个用例的 DOM 会留到下一个用例里造成重复匹配
afterEach(cleanup);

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

  it("保存面试时间与笔记时通过 job_update 持久化", async () => {
    const onJobUpdated = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command) =>
      command === "job_update"
        ? { success: true, data: null, error: null }
        : { success: true, data: described(), error: null },
    );

    render(<JobBrief job={baseJob} onJobUpdated={onJobUpdated} />);

    fireEvent.change(
      screen.getByPlaceholderText("例如：本周四 14:30 一面（腾讯会议）"),
      { target: { value: "周五 15:00 一面" } },
    );
    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "重点准备高并发与 Rust 异步" } },
    );
    fireEvent.click(screen.getByRole("button", { name: /保存进度/ }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "job_update",
        expect.objectContaining({
          id: baseJob.id,
          job: expect.objectContaining({
            interview_at: "周五 15:00 一面",
            notes: "重点准备高并发与 Rust 异步",
          }),
        }),
      ),
    );
    expect(onJobUpdated).toHaveBeenCalled();
  });

  it("在 600ms 防抖窗口内切换岗位时，会立即 flush 上一个岗位的未保存笔记、面试时间与阶段", async () => {
    vi.mocked(invoke).mockClear();
    const onJobUpdated = vi.fn();
    vi.mocked(invoke).mockImplementation(async (command) =>
      command === "job_update"
        ? { success: true, data: null, error: null }
        : { success: true, data: described(), error: null },
    );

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

    const { rerender } = render(<JobBrief job={jobA} onJobUpdated={onJobUpdated} />);

    // 在 600ms 防抖自动保存触发前修改 jobA 的阶段、面试时间与笔记
    const stageCombobox = screen.getByRole("combobox");
    fireEvent.mouseDown(stageCombobox);
    fireEvent.click(await screen.findByText("已约面"));

    fireEvent.change(
      screen.getByPlaceholderText("例如：本周四 14:30 一面（腾讯会议）"),
      { target: { value: "明天 14:30 技术一面" } },
    );
    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "一定要保存的甲公司面试复盘" } },
    );

    // 尚未超过 600ms，不应当已触发自动保存
    expect(invoke).not.toHaveBeenCalledWith("job_update", expect.anything());

    // 立即切换到 jobB（模拟通过 ⌘K 或顶部倒计时条切换抽屉岗位）
    rerender(<JobBrief job={jobB} onJobUpdated={onJobUpdated} />);

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "job_update",
        expect.objectContaining({
          id: "boss:job-a",
          job: expect.objectContaining({
            id: "boss:job-a",
            pipeline_stage: "interview_scheduled",
            interview_at: "明天 14:30 技术一面",
            notes: "一定要保存的甲公司面试复盘",
          }),
        }),
      ),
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
    vi.mocked(invoke).mockImplementation(async (command) =>
      command === "job_update"
        ? { success: true, data: null, error: null }
        : { success: true, data: described(), error: null },
    );

    const { unmount } = render(<JobBrief job={baseJob} />);

    fireEvent.change(
      screen.getByPlaceholderText("记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."),
      { target: { value: "按 Esc 关闭抽屉前刚写完的笔记" } },
    );
    expect(invoke).not.toHaveBeenCalledWith("job_update", expect.anything());

    unmount();

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "job_update",
        expect.objectContaining({
          id: baseJob.id,
          job: expect.objectContaining({
            notes: "按 Esc 关闭抽屉前刚写完的笔记",
          }),
        }),
      ),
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
});
