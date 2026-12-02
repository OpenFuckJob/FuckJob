import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  isTauri: vi.fn(() => false),
}));

import { invoke, isTauri } from "@tauri-apps/api/core";
import { isSafeExternalUrl, openExternalUrl } from "./external-link";

describe("isSafeExternalUrl", () => {
  it("accepts http and https URLs", () => {
    expect(isSafeExternalUrl("https://github.com/OpenFuckJob/FuckJob")).toBe(true);
    expect(isSafeExternalUrl("http://example.com/path?a=1#top")).toBe(true);
    expect(isSafeExternalUrl("  https://example.com/release  ")).toBe(true);
  });

  it("rejects unsafe protocols and malformed URLs", () => {
    expect(isSafeExternalUrl("javascript:alert(1)")).toBe(false);
    expect(isSafeExternalUrl("JAVASCRIPT:alert(1)")).toBe(false);
    expect(isSafeExternalUrl("file:///etc/passwd")).toBe(false);
    expect(isSafeExternalUrl("data:text/html,<script>alert(1)</script>")).toBe(false);
    expect(isSafeExternalUrl("ftp://example.com/file")).toBe(false);
    expect(isSafeExternalUrl("mailto:user@example.com")).toBe(false);
    expect(isSafeExternalUrl("")).toBe(false);
    expect(isSafeExternalUrl("   ")).toBe(false);
    expect(isSafeExternalUrl("/relative/path")).toBe(false);
    expect(isSafeExternalUrl("not a valid url")).toBe(false);
  });
});

describe("openExternalUrl", () => {
  const openSpy = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(isTauri).mockReturnValue(false);
    vi.stubGlobal("open", openSpy);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("returns false and takes no action for unsafe or invalid URLs", async () => {
    expect(await openExternalUrl("javascript:alert(1)")).toBe(false);
    expect(await openExternalUrl("file:///etc/passwd")).toBe(false);
    expect(await openExternalUrl("data:text/html,hi")).toBe(false);
    expect(await openExternalUrl("not-a-url")).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
    expect(openSpy).not.toHaveBeenCalled();
  });

  it("opens safe URLs via window.open when outside Tauri", async () => {
    const ok = await openExternalUrl("  https://github.com/OpenFuckJob/FuckJob  ");

    expect(ok).toBe(true);
    expect(openSpy).toHaveBeenCalledWith(
      "https://github.com/OpenFuckJob/FuckJob",
      "_blank",
      "noopener,noreferrer",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("invokes open_external_url via Tauri IPC when running in Tauri", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(invoke).mockResolvedValue({ success: true, data: null, error: null });

    const ok = await openExternalUrl(" https://example.com/notes ");

    expect(ok).toBe(true);
    expect(invoke).toHaveBeenCalledWith("open_external_url", {
      url: "https://example.com/notes",
    });
    expect(openSpy).not.toHaveBeenCalled();
  });

  it("returns false when Tauri IPC reports failure or throws", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(invoke).mockResolvedValueOnce({
      success: false,
      data: null,
      error: { code: "internal", message: "blocked" },
    });
    expect(await openExternalUrl("https://example.com")).toBe(false);

    vi.mocked(invoke).mockRejectedValueOnce(new Error("ipc error"));
    expect(await openExternalUrl("https://example.com")).toBe(false);
  });
});
