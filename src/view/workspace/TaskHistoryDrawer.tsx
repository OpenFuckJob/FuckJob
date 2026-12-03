import { useCallback, useEffect, useRef, useState } from "react";
import {
  Button,
  Drawer,
  Empty,
  Popconfirm,
  Segmented,
  Skeleton,
  Space,
  Tag,
  Typography,
  message,
} from "antd";
import { DeleteOutlined, ReloadOutlined, WarningOutlined } from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { commandErrorMessage, type CommandResult } from "../../types/command";
import type {
  FlowMode,
  PlatformKind,
  TaskProgress,
  TaskRunRecord,
} from "../../types/rpa";
import "./style.css";

export type HistoryPlatformFilter = "all" | PlatformKind;

export interface TaskHistoryDrawerProps {
  open: boolean;
  onClose: () => void;
  initialPlatform?: HistoryPlatformFilter;
}

const PLATFORM_OPTIONS: Array<{ value: HistoryPlatformFilter; label: string }> = [
  { value: "all", label: "全部" },
  { value: "boss", label: "BOSS" },
  { value: "liepin", label: "猎聘" },
  { value: "51job", label: "51job" },
];

export function formatDurationMs(durationMs: number): string {
  if (!Number.isFinite(durationMs) || durationMs < 1000) {
    return "< 1s";
  }
  const totalSeconds = Math.floor(durationMs / 1000);
  if (totalSeconds < 60) {
    return `${totalSeconds} 秒`;
  }
  const totalMinutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (totalMinutes < 60) {
    return seconds > 0 ? `${totalMinutes} 分 ${seconds} 秒` : `${totalMinutes} 分`;
  }
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return minutes > 0 ? `${hours} 小时 ${minutes} 分` : `${hours} 小时`;
}

function formatPlatformBadge(platform: PlatformKind | string): {
  label: string;
  color: string;
} {
  if (platform === "51job" || platform === "job51") {
    return { label: "51job", color: "orange" };
  }
  if (platform === "liepin") {
    return { label: "猎聘", color: "purple" };
  }
  return { label: "BOSS", color: "green" };
}

function formatStatusBadge(status: TaskRunRecord["status"]): {
  label: string;
  color: string;
} {
  switch (status) {
    case "succeeded":
      return { label: "已完成", color: "success" };
    case "failed":
      return { label: "已失败", color: "error" };
    case "cancelled":
    default:
      return { label: "已取消", color: "default" };
  }
}

function formatModeLabel(mode: FlowMode, platform: PlatformKind): string {
  switch (mode) {
    case "job_hunting":
      return "单轮自动投递";
    case "periodic_job_hunting":
      return "周期自动投递";
    case "reply_unread":
      return "回复未读消息";
    case "polling_reply":
      return "持续盯回复";
    case "sync_chat_history":
      return platform === "51job" ? "同步投递状态" : "零点击同步状态";
  }
}

function formatHistoryTimestamp(raw?: string | null): string {
  if (!raw) return "";
  const parsed = new Date(raw);
  if (Number.isNaN(parsed.getTime())) return raw;
  return parsed.toLocaleString();
}

function buildHistorySkipChips(
  progress: TaskProgress,
): Array<{ key: string; label: string; count: number }> {
  const entries = [
    { key: "salary", label: "薪资", count: progress.skip_salary },
    { key: "keyword", label: "排除词", count: progress.skip_keyword },
    { key: "company", label: "公司限制", count: progress.skip_company },
    { key: "outsourcing", label: "外包", count: progress.skip_outsourcing ?? 0 },
    { key: "inactive", label: "不活跃", count: progress.skip_inactive },
    { key: "headhunter", label: "猎头", count: progress.skip_headhunter },
    { key: "ai", label: "AI", count: progress.skip_ai },
    { key: "existing", label: "已沟通", count: progress.skip_existing },
  ];
  return entries.filter((entry) => entry.count > 0);
}

export default function TaskHistoryDrawer({
  open,
  onClose,
  initialPlatform = "all",
}: TaskHistoryDrawerProps) {
  const [platformFilter, setPlatformFilter] =
    useState<HistoryPlatformFilter>(initialPlatform);
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevInitPlatform, setPrevInitPlatform] = useState(initialPlatform);
  const [records, setRecords] = useState<TaskRunRecord[]>([]);
  const [loading, setLoading] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [messageApi, contextHolder] = message.useMessage();
  const reqSeqRef = useRef(0);

  if (open && (!prevOpen || prevInitPlatform !== initialPlatform)) {
    setPrevOpen(true);
    setPrevInitPlatform(initialPlatform);
    setPlatformFilter(initialPlatform);
  } else if (!open && prevOpen) {
    setPrevOpen(false);
  }

  const loadHistory = useCallback(
    async (platform: HistoryPlatformFilter) => {
      const seq = ++reqSeqRef.current;
      setLoading(true);
      try {
        const result = await invoke<CommandResult<TaskRunRecord[]>>(
          "list_task_history",
          {
            platform: platform === "all" ? null : platform,
            limit: 100,
          },
        );
        if (seq !== reqSeqRef.current) return;
        if (!result.success || !Array.isArray(result.data)) {
          messageApi.error(commandErrorMessage(result.error, "加载运行历史失败"));
          setRecords([]);
          return;
        }
        setRecords(result.data);
      } catch (error: unknown) {
        if (seq !== reqSeqRef.current) return;
        messageApi.error(
          error instanceof Error ? error.message : "加载运行历史失败",
        );
        setRecords([]);
      } finally {
        if (seq === reqSeqRef.current) {
          setLoading(false);
        }
      }
    },
    [messageApi],
  );

  useEffect(() => {
    if (!open) return;
    void loadHistory(platformFilter);
  }, [loadHistory, open, platformFilter]);

  const handleClear = async () => {
    setClearing(true);
    try {
      const result = await invoke<CommandResult<number>>("clear_task_history", {});
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "清空运行历史失败"));
        return;
      }
      setRecords([]);
      messageApi.success("已清空运行历史");
    } catch (error: unknown) {
      messageApi.error(
        error instanceof Error ? error.message : "清空运行历史失败",
      );
    } finally {
      setClearing(false);
    }
  };

  const drawerTitle =
    records.length > 0 ? `运行历史 · ${records.length}` : "运行历史";

  return (
    <>
      {contextHolder}
      <Drawer
        title={drawerTitle}
        size={640}
        open={open}
        onClose={onClose}
        destroyOnHidden
        extra={
          <Space size={6}>
            <Button
              size="small"
              icon={<ReloadOutlined />}
              loading={loading}
              onClick={() => void loadHistory(platformFilter)}
            >
              刷新
            </Button>
            <Popconfirm
              title="清空全部运行历史？"
              okText="清空"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => void handleClear()}
              disabled={records.length === 0 || clearing}
            >
              <Button
                size="small"
                danger
                type="text"
                icon={<DeleteOutlined />}
                disabled={records.length === 0}
                loading={clearing}
              >
                清空历史
              </Button>
            </Popconfirm>
          </Space>
        }
      >
        <div className="audit-drawer-body">
          <div className="audit-filter-bar">
            <Segmented<HistoryPlatformFilter>
              size="small"
              value={platformFilter}
              onChange={setPlatformFilter}
              options={PLATFORM_OPTIONS}
            />
          </div>

          {loading && records.length === 0 ? (
            <Skeleton active paragraph={{ rows: 6 }} />
          ) : records.length === 0 ? (
            <Empty
              image={Empty.PRESENTED_IMAGE_SIMPLE}
              description="暂无运行历史"
              style={{ padding: "48px 0" }}
            />
          ) : (
            <div className="audit-record-list">
              {records.map((record) => {
                const platformMeta = formatPlatformBadge(record.platform);
                const statusMeta = formatStatusBadge(record.status);
                const modeLabel = formatModeLabel(record.mode, record.platform);
                const finishedText = formatHistoryTimestamp(record.finished_at);
                const skipChips = record.progress
                  ? buildHistorySkipChips(record.progress)
                  : [];

                return (
                  <div key={record.id} className="audit-record-card">
                    <div className="audit-record-top">
                      <div className="audit-record-heading">
                        <Tag color={platformMeta.color} style={{ margin: 0 }}>
                          {platformMeta.label}
                        </Tag>
                        <Typography.Text strong className="audit-record-title">
                          {modeLabel}
                        </Typography.Text>
                      </div>
                      <div className="audit-record-tags">
                        <Tag color={statusMeta.color} style={{ margin: 0 }}>
                          {statusMeta.label}
                        </Tag>
                      </div>
                    </div>

                    <div className="audit-record-sub">
                      {finishedText && <span>{finishedText}</span>}
                      {finishedText && <span>·</span>}
                      <span>{formatDurationMs(record.duration_ms)}</span>
                      {record.profile_name?.trim() && (
                        <>
                          <span>·</span>
                          <span>{record.profile_name.trim()}</span>
                        </>
                      )}
                    </div>

                    {record.progress && (
                      <div className="ws-history-progress">
                        <span className="ws-history-progress-summary">
                          扫描 {record.progress.scanned} · 建联{" "}
                          {record.progress.greeted}
                        </span>
                        {skipChips.length > 0 && (
                          <div className="ws-telemetry-skips">
                            <span className="ws-telemetry-skip-label">跳过</span>
                            {skipChips.map((chip) => (
                              <span key={chip.key} className="ws-skip-chip">
                                {chip.label} {chip.count}
                              </span>
                            ))}
                          </div>
                        )}
                      </div>
                    )}

                    {record.error?.trim() && (
                      <div className="ws-task-error-banner" role="alert">
                        <WarningOutlined className="ws-task-error-icon" />
                        <span className="ws-task-error-text">
                          {record.error.trim()}
                        </span>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </Drawer>
    </>
  );
}
