import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: vi.fn(() => false),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: vi.fn(),
}));

import { invoke, isTauri } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { exportTextFile } from "./export-file";

describe("exportTextFile", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(isTauri).mockReturnValue(false);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("opens native Save dialog and writes via write_export_text_file in Tauri runtime", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(save).mockResolvedValue("/Users/demo/Desktop/interview.ics");
    vi.mocked(invoke).mockResolvedValue({ success: true, data: null, error: null });

    const status = await exportTextFile({
      defaultFilename: "interview.ics",
      content: "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
      mimeType: "text/calendar;charset=utf-8",
      filters: [{ name: "日历文件", extensions: ["ics"] }],
    });

    expect(status).toBe("saved");
    expect(save).toHaveBeenCalledWith({
      defaultPath: "interview.ics",
      filters: [{ name: "日历文件", extensions: ["ics"] }],
    });
    expect(invoke).toHaveBeenCalledWith("write_export_text_file", {
      path: "/Users/demo/Desktop/interview.ics",
      content: "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
    });
  });

  it("returns cancelled without invoking IPC when user dismisses Tauri Save dialog", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(save).mockResolvedValue(null);

    const status = await exportTextFile({
      defaultFilename: "rules.json",
      content: "{}",
    });

    expect(status).toBe("cancelled");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("throws backend error message when write_export_text_file reports failure", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(save).mockResolvedValue("/tmp/bad.exe");
    vi.mocked(invoke).mockResolvedValue({
      success: false,
      data: null,
      error: { code: "validation", message: "不支持的文件后缀" },
    });

    await expect(
      exportTextFile({
        defaultFilename: "bad.exe",
        content: "oops",
      }),
    ).rejects.toThrow("不支持的文件后缀");
  });

  it("falls back to Blob anchor download in non-Tauri runtimes", async () => {
    const createObjectURL = vi.fn(() => "blob:mock-text-url");
    const revokeObjectURL = vi.fn();
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;

    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const appendSpy = vi.spyOn(document.body, "appendChild");

    try {
      const status = await exportTextFile({
        defaultFilename: "blacklist.txt",
        content: "中软国际\n软通动力\n",
        mimeType: "text/plain;charset=utf-8",
      });

      expect(status).toBe("saved");
      expect(save).not.toHaveBeenCalled();
      expect(invoke).not.toHaveBeenCalled();
      expect(createObjectURL).toHaveBeenCalledTimes(1);
      expect(clickSpy).toHaveBeenCalledTimes(1);
      const anchor = appendSpy.mock.calls.find(
        ([node]) => node instanceof HTMLAnchorElement,
      )?.[0] as HTMLAnchorElement | undefined;
      expect(anchor?.download).toBe("blacklist.txt");
    } finally {
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
    }
  });
});
