import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import NotificationSection from "./NotificationSection";
import { DEFAULT_NOTIFICATION_CONFIG, type NotificationConfig } from "@/types/app-config";

afterEach(cleanup);

describe("NotificationSection", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("支持切换面试前提醒与调整提前分钟数（5-120 默认 30）", () => {
    const onChange = vi.fn();
    render(
      <NotificationSection
        config={{ ...DEFAULT_NOTIFICATION_CONFIG }}
        onChange={onChange}
      />,
    );

    const reminderSwitch = screen.getByRole("switch", { name: "面试前提醒" });
    expect(reminderSwitch).toBeChecked();

    const minutesInput = screen.getByLabelText("提前分钟");
    expect(minutesInput).toHaveValue("30");

    fireEvent.change(minutesInput, { target: { value: "45" } });
    expect(onChange).toHaveBeenCalledWith({ interview_reminder_minutes: 45 });

    fireEvent.click(reminderSwitch);
    expect(onChange).toHaveBeenCalledWith({ enable_interview_reminder: false });
  });

  it("支持开启每日求职日报、修改发送时间以及立即发送日报并展示预览", async () => {
    const onChange = vi.fn();
    vi.mocked(invoke).mockResolvedValue({
      success: true,
      data: "今日新增投递 12 个 · 收到回复 4 条 · 明日面试 1 场",
      error: null,
    });

    const enabledConfig: NotificationConfig = {
      ...DEFAULT_NOTIFICATION_CONFIG,
      enable_daily_digest: true,
      daily_digest_time: "21:00",
    };

    render(<NotificationSection config={enabledConfig} onChange={onChange} />);

    const digestSwitch = screen.getByRole("switch", { name: "每日求职日报" });
    expect(digestSwitch).toBeChecked();

    // 修改发送时间为 20:30
    const timeSelect = screen.getByRole("combobox", { name: "发送时间" });
    fireEvent.mouseDown(timeSelect);
    await waitFor(() => {
      const option = document.querySelector('.ant-select-item-option[title="20:30"]');
      expect(option).not.toBeNull();
      fireEvent.click(option!);
    });
    expect(onChange).toHaveBeenCalledWith({ daily_digest_time: "20:30" });

    // 点击立即发送日报
    fireEvent.click(screen.getByRole("button", { name: /立即发送日报/ }));

    await waitFor(() => expect(invoke).toHaveBeenCalledWith("send_daily_digest_now"));
    await waitFor(() => expect(screen.getByText("日报已发送")).toBeInTheDocument());
    expect(
      screen.getByText("今日新增投递 12 个 · 收到回复 4 条 · 明日面试 1 场"),
    ).toBeInTheDocument();
  });

  it("立即发送日报失败时清晰展示错误提示", async () => {
    vi.mocked(invoke).mockResolvedValue({
      success: false,
      data: null,
      error: { code: "configuration", message: "未配置通知推送渠道" },
    });

    render(
      <NotificationSection
        config={{ ...DEFAULT_NOTIFICATION_CONFIG }}
        onChange={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: /立即发送日报/ }));

    await waitFor(() =>
      expect(screen.getByText("未配置通知推送渠道")).toBeInTheDocument(),
    );
  });
});
