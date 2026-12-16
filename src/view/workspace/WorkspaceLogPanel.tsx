import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Input, Space, Tag, Typography, message } from "antd";
import {
  ClearOutlined,
  CopyOutlined,
  DownloadOutlined,
  EyeInvisibleOutlined,
  EyeOutlined,
  FilterOutlined,
  SearchOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { IconTerminal } from "../../components/icons";
import { copyTextToClipboard } from "../../lib/clipboard";
import { exportTextFile } from "../../lib/export-file";
import type { CommandResult } from "../../types/command";

export type LogLineLevel = "error" | "warn" | "success" | "info";

export function filterTaskLogContent(content: string, taskId: string | null): string {
  if (!content.trim() || !taskId) {
    return content;
  }

  return content
    .split("\n")
    .filter((line) => line.includes(`[task=${taskId}]`))
    .join("\n");
}

export function parseLogLineLevel(line: string): LogLineLevel {
  if (/\[ERROR\]|失败|风控|熔断|异常|断开/.test(line)) return "error";
  if (/\[WARN\]|\[WARNING\]|警告|超时|跳过|转人工|限额|上限/.test(line)) return "warn";
  if (/初次沟通成功|通过|已加入任务队列|完成/.test(line)) return "success";
  return "info";
}

export function filterLogLines(
  content: string,
  taskId: string | null,
  levelFilter: "all" | "warn_error",
  keyword: string,
): string[] {
  const scoped = filterTaskLogContent(content, taskId);
  if (!scoped.trim()) return [];
  const normalizedKeyword = keyword.trim().toLowerCase();
  return scoped.split("\n").filter((line) => {
    if (!line.trim()) return false;
    if (levelFilter === "warn_error") {
      const level = parseLogLineLevel(line);
      if (level !== "error" && level !== "warn") return false;
    }
    if (normalizedKeyword && !line.toLowerCase().includes(normalizedKeyword)) {
      return false;
    }
    return true;
  });
}

function buildLogExportFilename(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `offerflow-logs-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}.log`;
}

export interface WorkspaceLogPanelProps {
  collapsed: boolean;
  onCollapsedChange: (collapsed: boolean) => void;
  selectedTaskId: string | null;
  selectedTaskTag?: string | null;
  onClearSelectedTask: () => void;
}

export const WorkspaceLogPanel = memo(function WorkspaceLogPanel({
  collapsed,
  onCollapsedChange,
  selectedTaskId,
  selectedTaskTag,
  onClearSelectedTask,
}: WorkspaceLogPanelProps) {
  const [rawLogContent, setRawLogContent] = useState("");
  const [clearedSnapshot, setClearedSnapshot] = useState<string | null>(null);
  const [logLevelFilter, setLogLevelFilter] = useState<"all" | "warn_error">("all");
  const [logSearch, setLogSearch] = useState("");
  const [exporting, setExporting] = useState(false);
  const logRef = useRef<HTMLPreElement>(null);
  const logStickToBottomRef = useRef(true);
  const prevLogScrollHeightRef = useRef(0);
  const [messageApi, contextHolder] = message.useMessage();

  const refreshLog = useCallback(async () => {
    try {
      const result = await invoke<CommandResult<string>>("read_log_file", { lines: 500 });
      if (result.success && result.data !== null) {
        const next = result.data;
        setRawLogContent((prev) => (prev === next ? prev : next));
      }
    } catch {
      // ignore transient log read errors
    }
  }, []);

  useEffect(() => {
    if (collapsed) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clearTimer = () => {
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
    };
    const pollLog = async () => {
      if (disposed || document.hidden) return;
      await refreshLog();
      if (!disposed && !document.hidden) {
        timer = setTimeout(() => void pollLog(), 2000);
      }
    };
    const handleVisibility = () => {
      if (document.hidden) {
        clearTimer();
      } else {
        clearTimer();
        void pollLog();
      }
    };
    if (!document.hidden) {
      void pollLog();
    }
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      disposed = true;
      clearTimer();
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, [collapsed, refreshLog]);

  const visibleLogContent = useMemo(() => {
    if (!clearedSnapshot) return rawLogContent;
    if (rawLogContent.startsWith(clearedSnapshot)) {
      return rawLogContent.slice(clearedSnapshot.length).replace(/^\r?\n+/, "");
    }
    return rawLogContent;
  }, [clearedSnapshot, rawLogContent]);

  const filteredLogLines = useMemo(
    () => filterLogLines(visibleLogContent, selectedTaskId, logLevelFilter, logSearch),
    [logLevelFilter, logSearch, selectedTaskId, visibleLogContent],
  );
  const renderedLogEntries = useMemo(
    () => filteredLogLines.map((line) => ({ line, level: parseLogLineLevel(line) })),
    [filteredLogLines],
  );

  const handleLogScroll = useCallback(() => {
    const el = logRef.current;
    if (!el) return;
    logStickToBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 24;
  }, []);

  useEffect(() => {
    if (collapsed) {
      logStickToBottomRef.current = true;
      prevLogScrollHeightRef.current = 0;
      return;
    }
    const el = logRef.current;
    if (!el) return;
    const prevHeight = prevLogScrollHeightRef.current;
    const wasNearBottom =
      prevHeight === 0
        ? el.scrollHeight - el.scrollTop - el.clientHeight <= 24 || el.scrollTop === 0
        : prevHeight - el.scrollTop - el.clientHeight <= 24;
    if (logStickToBottomRef.current && wasNearBottom) {
      el.scrollTop = el.scrollHeight;
    }
    prevLogScrollHeightRef.current = el.scrollHeight;
  }, [collapsed, filteredLogLines]);

  const handleCopyLog = useCallback(async () => {
    const payload = filterTaskLogContent(visibleLogContent, selectedTaskId);
    if (!payload.trim()) return;
    const ok = await copyTextToClipboard(payload);
    if (ok) {
      messageApi.success("日志已复制到剪贴板");
    } else {
      messageApi.warning("复制失败，请手动导出");
    }
  }, [messageApi, selectedTaskId, visibleLogContent]);

  const handleExportLog = useCallback(async () => {
    const content =
      filteredLogLines.length > 0
        ? filteredLogLines.join("\n")
        : filterTaskLogContent(visibleLogContent, selectedTaskId);
    if (!content.trim()) return;
    setExporting(true);
    try {
      const status = await exportTextFile({
        defaultFilename: buildLogExportFilename(),
        content,
        mimeType: "text/plain;charset=utf-8",
        filters: [{ name: "日志文件", extensions: ["log", "txt"] }],
      });
      if (status === "saved") {
        messageApi.success("日志已导出");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日志失败");
    } finally {
      setExporting(false);
    }
  }, [filteredLogLines, messageApi, selectedTaskId, visibleLogContent]);

  const handleClearView = useCallback(() => {
    setClearedSnapshot(rawLogContent);
  }, [rawLogContent]);

  const hasVisibleContent = visibleLogContent.trim().length > 0;

  return (
    <section className="ws-log-section">
      {contextHolder}
      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <Space size={8}>
          <IconTerminal size={15} style={{ color: "var(--of-text-muted)" }} />
          <Typography.Text strong style={{ fontSize: 13 }}>
            运行日志
          </Typography.Text>
          <Tag color={selectedTaskTag ? "processing" : "default"} style={{ margin: 0 }}>
            {selectedTaskTag ?? "全部任务"}
          </Tag>
        </Space>
        <Space wrap size={6}>
          {!collapsed && (
            <>
              <Button
                size="small"
                type={logLevelFilter === "warn_error" ? "primary" : "default"}
                icon={<FilterOutlined />}
                onClick={() =>
                  setLogLevelFilter((prev) => (prev === "all" ? "warn_error" : "all"))
                }
              >
                仅看警告/错误
              </Button>
              <Input
                size="small"
                allowClear
                prefix={<SearchOutlined />}
                placeholder="过滤日志关键字"
                style={{ width: 165 }}
                value={logSearch}
                onChange={(event) => setLogSearch(event.target.value)}
              />
              <Button
                size="small"
                icon={<CopyOutlined />}
                disabled={!hasVisibleContent}
                onClick={() => void handleCopyLog()}
              >
                复制
              </Button>
              <Button
                size="small"
                icon={<DownloadOutlined />}
                loading={exporting}
                disabled={!hasVisibleContent}
                onClick={() => void handleExportLog()}
              >
                导出
              </Button>
              <Button
                size="small"
                icon={<ClearOutlined />}
                disabled={!hasVisibleContent}
                onClick={handleClearView}
              >
                清屏
              </Button>
              {selectedTaskId && (
                <Button size="small" onClick={onClearSelectedTask}>
                  看全部
                </Button>
              )}
            </>
          )}
          <Button
            size="small"
            type="text"
            icon={collapsed ? <EyeOutlined /> : <EyeInvisibleOutlined />}
            onClick={() => onCollapsedChange(!collapsed)}
          >
            {collapsed ? "展开日志" : "收起"}
          </Button>
        </Space>
      </div>
      {!collapsed && (
        <pre ref={logRef} className="ws-log-terminal" onScroll={handleLogScroll}>
          {filteredLogLines.length === 0 ? (
            <span className="ws-log-line is-info">
              {hasVisibleContent ? "// 当前过滤条件下无匹配日志" : "// 暂无运行日志..."}
            </span>
          ) : (
            renderedLogEntries.map((entry, index) => (
              <span key={index} className={`ws-log-line is-${entry.level}`}>
                {entry.line}
                {"\n"}
              </span>
            ))
          )}
        </pre>
      )}
    </section>
  );
});

export default WorkspaceLogPanel;
