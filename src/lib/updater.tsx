import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from "react";
import { isTauri } from "@tauri-apps/api/core";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { Alert, Modal, Progress, Typography, message } from "antd";
import { openExternalUrl } from "./external-link";

let automaticCheckStarted = false;

export function resetUpdaterAutoCheckForTest(): void {
  automaticCheckStarted = false;
}

type DownloadState = {
  downloaded: number;
  total?: number;
};

interface UpdaterContextType {
  checking: boolean;
  update: Update | null;
  downloading: boolean;
  progress: DownloadState;
  error: string;
  checkForUpdates: (manual?: boolean) => Promise<Update | null>;
  install: () => Promise<void>;
  dismissUpdate: () => void;
}

const UpdaterContext = createContext<UpdaterContextType | null>(null);

export function UpdaterProvider({ children }: { children: ReactNode }) {
  const [checking, setChecking] = useState(false);
  const [update, setUpdate] = useState<Update | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<DownloadState>({ downloaded: 0 });
  const [error, setError] = useState("");
  const [messageApi, messageContextHolder] = message.useMessage();
  const checkingPromiseRef = useRef<Promise<Update | null> | null>(null);
  const manualCheckPendingRef = useRef(false);
  const downloadingRef = useRef(false);

  const checkForUpdates = useCallback(async (manual = false): Promise<Update | null> => {
    if (!isTauri()) {
      if (manual) {
        void messageApi.info("当前处于 Web 开发模式，更新功能仅在桌面客户端可用");
      }
      return null;
    }

    if (manual) {
      manualCheckPendingRef.current = true;
    }
    if (checkingPromiseRef.current) {
      return checkingPromiseRef.current;
    }

    setChecking(true);
    setError("");

    const run = (async (): Promise<Update | null> => {
      try {
        const availableUpdate = await check({ timeout: 15_000 });
        setUpdate(availableUpdate);
        if (manualCheckPendingRef.current) {
          if (availableUpdate) {
            void messageApi.success(`发现新版本 v${availableUpdate.version}`);
          } else {
            void messageApi.success("当前已是最新版本");
          }
        }
        return availableUpdate;
      } catch (reason) {
        const errMsg = reason instanceof Error ? reason.message : String(reason);
        console.warn("检查更新失败", reason);
        setError(errMsg);
        if (manualCheckPendingRef.current) {
          void messageApi.error(`检查更新失败：${errMsg}`);
        }
        return null;
      } finally {
        checkingPromiseRef.current = null;
        manualCheckPendingRef.current = false;
        setChecking(false);
      }
    })();

    checkingPromiseRef.current = run;
    return run;
  }, [messageApi]);

  useEffect(() => {
    if (!isTauri() || automaticCheckStarted) return;
    automaticCheckStarted = true;

    void checkForUpdates(false);
  }, [checkForUpdates]);

  const install = useCallback(async () => {
    if (!update || downloadingRef.current) return;
    downloadingRef.current = true;
    setDownloading(true);
    setError("");
    setProgress({ downloaded: 0 });

    try {
      await update.downloadAndInstall((event) => {
        if (event.event === "Started") {
          setProgress({ downloaded: 0, total: event.data.contentLength });
        } else if (event.event === "Progress") {
          setProgress((current) => ({
            ...current,
            downloaded: current.downloaded + event.data.chunkLength,
          }));
        }
      });
      await relaunch();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
      downloadingRef.current = false;
      setDownloading(false);
    }
  }, [update]);

  const dismissUpdate = useCallback(() => {
    if (!downloadingRef.current) {
      setUpdate(null);
    }
  }, []);

  const value = useMemo(
    () => ({
      checking,
      update,
      downloading,
      progress,
      error,
      checkForUpdates,
      install,
      dismissUpdate,
    }),
    [checking, update, downloading, progress, error, checkForUpdates, install, dismissUpdate]
  );

  return (
    <UpdaterContext.Provider value={value}>
      {messageContextHolder}
      {children}
    </UpdaterContext.Provider>
  );
}

export function useUpdater() {
  const context = useContext(UpdaterContext);
  if (!context) {
    throw new Error("useUpdater 必须在 UpdaterProvider 内部使用");
  }
  return context;
}

export function AutoUpdaterModal() {
  const { update, downloading, progress, error, install, dismissUpdate } = useUpdater();
  const [renderedBody, setRenderedBody] = useState("");

  useEffect(() => {
    const body = update?.body;
    if (!body) {
      setRenderedBody("");
      return;
    }

    let cancelled = false;
    void import("markdown-it")
      .then(({ default: MarkdownIt }) => {
        if (cancelled) return;
        const md = new MarkdownIt({ html: false, linkify: true, breaks: true });
        setRenderedBody(md.render(body));
      })
      .catch((reason) => {
        console.warn("加载更新说明渲染器失败", reason);
        if (!cancelled) {
          setRenderedBody("");
        }
      });

    return () => {
      cancelled = true;
    };
  }, [update?.body]);

  const handleReleaseNotesClick = useCallback((e: MouseEvent<HTMLDivElement>) => {
    const anchor = (e.target as HTMLElement).closest("a");
    if (!anchor) return;
    e.preventDefault();
    const href = anchor.getAttribute("href");
    if (href) {
      void openExternalUrl(href);
    }
  }, []);

  const percent = progress.total
    ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100))
    : undefined;

  return (
    <Modal
      open={update !== null}
      title={downloading ? "正在更新 OfferFlow" : `发现新版本 v${update?.version ?? ""}`}
      okText={downloading ? "正在安装…" : "立即更新"}
      cancelText="稍后更新"
      okButtonProps={{ loading: downloading, disabled: downloading }}
      cancelButtonProps={{ disabled: downloading }}
      closable={!downloading}
      mask={{ closable: !downloading }}
      keyboard={!downloading}
      onOk={() => void install()}
      onCancel={dismissUpdate}
    >
      {downloading ? (
        <Progress percent={percent} status={error ? "exception" : "active"} />
      ) : (
        <>
          <Typography.Paragraph>
            当前版本将更新至 <Typography.Text strong>v{update?.version}</Typography.Text>。
            安装完成后应用会自动重启。
          </Typography.Paragraph>
          {renderedBody && (
            <div
              className="updater-release-notes"
              onClick={handleReleaseNotesClick}
              dangerouslySetInnerHTML={{ __html: renderedBody }}
            />
          )}
        </>
      )}
      {error && <Alert type="error" showIcon title="更新失败" description={error} />}
    </Modal>
  );
}
