import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Modal } from "antd";

vi.mock("@tauri-apps/api/core", async () => (await import("@/test/fakeTauriBackend")).tauriCoreMock);
vi.mock("@tauri-apps/api/app", async () => (await import("@/test/fakeTauriBackend")).tauriAppMock);
vi.mock("@tauri-apps/plugin-updater", async () => (await import("@/test/fakeTauriBackend")).tauriUpdaterMock);
vi.mock("@tauri-apps/plugin-process", async () => (await import("@/test/fakeTauriBackend")).tauriProcessMock);

import {
  bindFakeTauriBackend,
  createFakeTauriBackend,
  type FakeTauriBackend,
} from "@/test/fakeTauriBackend";
import {
  UpdaterProvider,
  resetUpdaterAutoCheckForTest,
  useUpdater,
} from "./updater";
import { AboutPanel } from "@/view/config/AboutPanel";

function setupBackend(isTauri = true): FakeTauriBackend {
  return bindFakeTauriBackend(createFakeTauriBackend({ isTauri, nextUpdate: null }));
}

beforeEach(() => {
  resetUpdaterAutoCheckForTest();
});

afterEach(() => {
  Modal.destroyAll();
  cleanup();
  vi.restoreAllMocks();
});

describe("UpdaterProvider concurrency guards & error visibility (GAP-04)", () => {
  it("deduplicates concurrent checkForUpdates calls while mount auto-check is in flight", async () => {
    let resolveCheck!: (val: null) => void;
    const b = setupBackend(true);
    b.setCheckHandler(
      () =>
        new Promise<null>((resolve) => {
          resolveCheck = resolve;
        }),
    );

    let latestCtx!: ReturnType<typeof useUpdater>;
    function Probe() {
      latestCtx = useUpdater();
      return <span data-testid="checking">{String(latestCtx.checking)}</span>;
    }

    render(
      <UpdaterProvider>
        <Probe />
      </UpdaterProvider>,
    );

    await waitFor(() => expect(b.updateCheckCount).toBe(1));
    expect(screen.getByTestId("checking")).toHaveTextContent("true");

    // Manual check triggered synchronously during pending mount check must reuse the in-flight check
    let manualPromise!: Promise<unknown>;
    act(() => {
      manualPromise = latestCtx.checkForUpdates(true);
    });
    expect(b.updateCheckCount).toBe(1);

    await act(async () => {
      resolveCheck(null);
      await manualPromise;
    });
    expect(screen.getByTestId("checking")).toHaveTextContent("false");
    expect(await screen.findByText("当前已是最新版本")).toBeInTheDocument();
  });

  it("blocks duplicate synchronous install() invocations via downloadingRef", async () => {
    let resolveDownload!: () => void;
    const downloadAndInstall = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveDownload = resolve;
        }),
    );
    const b = setupBackend(true);
    b.setNextUpdate({
      version: "0.9.9",
      body: "test",
      downloadAndInstall,
    });

    let latestCtx!: ReturnType<typeof useUpdater>;
    function Probe() {
      latestCtx = useUpdater();
      return <span data-testid="ver">{latestCtx.update?.version ?? "none"}</span>;
    }

    render(
      <UpdaterProvider>
        <Probe />
      </UpdaterProvider>,
    );

    await waitFor(() => expect(screen.getByTestId("ver")).toHaveTextContent("0.9.9"));

    // Synchronous double call before React state re-renders
    act(() => {
      void latestCtx.install();
      void latestCtx.install();
    });

    expect(downloadAndInstall).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveDownload();
    });
    await waitFor(() => expect(b.relaunchCount).toBe(1));
  });

  it("records check errors in context, surfaces them in AboutPanel, and clears on retry", async () => {
    const b = setupBackend(true);
    b.setNextUpdate(new Error("镜像源连接超时"));

    render(
      <UpdaterProvider>
        <AboutPanel />
      </UpdaterProvider>,
    );

    expect(await screen.findByText("v0.2.1")).toBeInTheDocument();
    expect(await screen.findByText("检查失败 · 镜像源连接超时")).toBeInTheDocument();
    expect(b.updateCheckCount).toBe(1);
    const checkBtn = screen.getByRole("button", { name: /检查更新/ });
    await waitFor(() => expect(checkBtn).not.toHaveClass("ant-btn-loading"));

    b.setNextUpdate(null);
    fireEvent.click(checkBtn);
    await waitFor(() => expect(b.updateCheckCount).toBe(2));
    expect(await screen.findByText("当前已是最新版本")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.queryByText(/检查失败/)).not.toBeInTheDocument(),
    );
  });
});
