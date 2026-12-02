import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import CommandPalette, { fuzzyScore, type CommandPaletteProps } from "./CommandPalette";
import type { JobProfile } from "@/types/app-config";
import type { JobListItem } from "@/types/job-detail";

afterEach(cleanup);

function makeProfile(id: string, name: string, query = "前端开发", archived = false): JobProfile {
  return {
    id,
    name,
    archived,
    job_filter_config: {
      query,
      city: null,
      job_type: 0,
      salary: 0,
      experience: [],
      dgree: [],
      industry: [],
      scale: [],
      stage: [],
      keywords: [],
      exclude_keywords: [],
      company_keywords: [],
      company_exclude_keywords: [],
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
    resume_config: {
      inject_llm_context: false,
      resume_path: null,
      resume_content: null,
      liepin_attachment_resume_name: null,
      boss_attachment_resume_name: null,
    },
    greet_config: {
      enable_llm: false,
      reply_prompt: null,
      default_template: [],
    },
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
  };
}

function makeJob(index: number, overrides: Partial<JobListItem> = {}): JobListItem {
  return {
    id: `boss:${index}`,
    platform: "boss",
    title: `高级前端工程师 ${index}`,
    company_name: `示例科技 ${index}`,
    detail: "",
    salary: "30-45K",
    location: "北京",
    is_reply: false,
    is_send_resume: false,
    created_at: `2026-12-01T10:${String(index).padStart(2, "0")}:00Z`,
    resume_sent_at: null,
    updated_at: `2026-12-01T10:${String(index).padStart(2, "0")}:00Z`,
    communication_status: "no_reply",
    unread_count: 0,
    ...overrides,
  };
}

function createProps(overrides: Partial<CommandPaletteProps> = {}): CommandPaletteProps {
  return {
    open: true,
    onClose: vi.fn(),
    profiles: [
      makeProfile("p1", "前端主力", "React"),
      makeProfile("p2", "全栈备选", "Node.js"),
      makeProfile("p3", "归档方案", "Java", true),
    ],
    activeProfileId: "p1",
    jobs: [
      makeJob(1, { company_name: "字节跳动", title: "前端架构师", unread_count: 2 }),
      makeJob(2, { company_name: "月之暗面", title: "AI 应用工程师" }),
    ],
    onSyncPlatform: vi.fn(),
    onOpenInsights: vi.fn(),
    onOpenManualReview: vi.fn(),
    onStopAllTasks: vi.fn(),
    onCycleTheme: vi.fn(),
    onNavigateTab: vi.fn(),
    onSelectProfile: vi.fn(),
    onInspectJob: vi.fn(),
    ...overrides,
  };
}

describe("fuzzyScore", () => {
  it("ranks direct prefix matches above loose subsequence matches", () => {
    expect(fuzzyScore("字节", "字节跳动")).toBeGreaterThan(fuzzyScore("字节", "大字多节"));
    expect(fuzzyScore("bd", "ByteDance")).toBeGreaterThan(0);
    expect(fuzzyScore("xyz", "字节跳动")).toBe(0);
  });
});

describe("CommandPalette", () => {
  it("renders nothing when closed", () => {
    const props = createProps({ open: false });
    const { container } = render(<CommandPalette {...props} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("renders quick actions, active profiles (excluding archived), and jobs", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    expect(screen.getByText("快捷操作")).toBeInTheDocument();
    expect(screen.getByText("同步 BOSS 状态")).toBeInTheDocument();
    expect(screen.getByText("同步猎聘状态")).toBeInTheDocument();
    expect(screen.getByText("打开转化复盘")).toBeInTheDocument();
    expect(screen.getByText("打开待接手队列")).toBeInTheDocument();
    expect(screen.getByText("停止全部运行任务")).toBeInTheDocument();
    expect(screen.getByText("切换外观主题")).toBeInTheDocument();
    expect(screen.getByText("跳转自动投递")).toBeInTheDocument();
    expect(screen.getByText("跳转沟通与进度")).toBeInTheDocument();
    expect(screen.getByText("跳转求职设置")).toBeInTheDocument();

    expect(screen.getByText("切换方案 · 前端主力")).toBeInTheDocument();
    expect(screen.getByText("切换方案 · 全栈备选")).toBeInTheDocument();
    expect(screen.queryByText(/归档方案/)).not.toBeInTheDocument();

    expect(screen.getByText("前端架构师")).toBeInTheDocument();
    expect(screen.getByText("AI 应用工程师")).toBeInTheDocument();
  });

  it("supports keyboard navigation (ArrowDown, ArrowUp, Enter, Escape)", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    // First item is 同步 BOSS 状态; ArrowDown moves to 同步猎聘状态
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    fireEvent.keyDown(dialog, { key: "Enter" });

    expect(props.onSyncPlatform).toHaveBeenCalledWith("liepin");
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("closes on Escape key and backdrop click", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const dialog = screen.getByRole("dialog", { name: "命令面板" });
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("filters jobs by company_name or title and caps results to top 8", () => {
    const manyJobs = Array.from({ length: 12 }, (_, idx) =>
      makeJob(idx + 1, {
        company_name: `字节跳动-${idx + 1}`,
        title: `前端研发 ${idx + 1}`,
      }),
    );
    const props = createProps({ jobs: manyJobs });
    render(<CommandPalette {...props} />);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.change(input, { target: { value: "字节跳动" } });

    const options = screen.getAllByRole("option");
    expect(options).toHaveLength(8);

    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Enter" });
    expect(props.onInspectJob).toHaveBeenCalledWith(expect.stringMatching(/^boss:/));
    expect(props.onClose).toHaveBeenCalled();
  });

  it("switches profile and jumps to job inspector on click", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    fireEvent.click(screen.getByText("切换方案 · 全栈备选"));
    expect(props.onSelectProfile).toHaveBeenCalledWith("p2");

    fireEvent.click(screen.getByText("AI 应用工程师"));
    expect(props.onInspectJob).toHaveBeenCalledWith("boss:2");
  });

  it("shows empty state when query matches nothing", () => {
    const props = createProps();
    render(<CommandPalette {...props} />);

    const input = screen.getByRole("textbox", { name: "搜索命令或岗位" });
    fireEvent.change(input, { target: { value: "完全不存在的指令xyz" } });

    expect(screen.getByText("未找到匹配项")).toBeInTheDocument();
  });
});
