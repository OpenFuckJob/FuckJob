import { Button, Card, Segmented, Space, Tag, Typography } from "antd";
import { WarningOutlined } from "@ant-design/icons";
import { OfferFlowLogo, PlatformBadgeIcon } from "../../components/icons";
import {
  describePeriodicPlan,
  isActiveJobTask,
  type EnvironmentCheckState,
  type JobTaskInfo,
  type PlatformKind,
} from "../../types/rpa";
import {
  buildProgressSkipChips,
  getFlowModeLabel,
  getTaskProfileLabel,
  PLATFORM_META,
  taskStateColor,
  taskStateLabel,
  type QueueFilter,
} from "./workspace-helpers";

export interface TaskQueuePanelProps {
  taskCounts: { active: number; running: number; queued: number };
  pausedAuthCount: number;
  queueTasksCount: number;
  visibleQueueTasks: JobTaskInfo[];
  queueFilter: QueueFilter;
  onQueueFilterChange: (filter: QueueFilter) => void;
  selectedTaskId: string | null;
  onSelectTask: (taskId: string) => void;
  queuedPositionById: Map<string, number>;
  availableProfilesCount: number;
  environmentStates: Record<PlatformKind, EnvironmentCheckState>;
  resumingTaskIds: Record<string, boolean>;
  hasPausedAuthOnCurrentPlatform: boolean;
  heroLaunchLabel: string;
  onStopTask: (taskId: string) => void;
  onRescanAuth: (platform: PlatformKind) => void;
  onResumeAuthTask: (taskId: string) => void;
  onOpenAuditDrawer: (
    targetPlatform: PlatformKind | "all",
    targetCategory: string,
    profileId?: string | null,
  ) => void;
}

export function TaskQueuePanel({
  taskCounts,
  pausedAuthCount,
  queueTasksCount,
  visibleQueueTasks,
  queueFilter,
  onQueueFilterChange,
  selectedTaskId,
  onSelectTask,
  queuedPositionById,
  availableProfilesCount,
  environmentStates,
  resumingTaskIds,
  hasPausedAuthOnCurrentPlatform,
  heroLaunchLabel,
  onStopTask,
  onRescanAuth,
  onResumeAuthTask,
  onOpenAuditDrawer,
}: TaskQueuePanelProps) {
  return (
    <Card
      styles={{
        body: { padding: 20, height: "100%", display: "flex", flexDirection: "column" },
      }}
    >
      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          gap: 10,
          alignItems: "center",
          marginBottom: 14,
          flexWrap: "wrap",
        }}
      >
        <div>
          <Typography.Title level={5} style={{ margin: 0, letterSpacing: "-0.015em" }}>
            运行进度
          </Typography.Title>
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            {taskCounts.active > 0
              ? [
                  taskCounts.running > 0 ? `运行中 ${taskCounts.running}` : null,
                  taskCounts.queued > 0 ? `排队 ${taskCounts.queued}` : null,
                  pausedAuthCount > 0 ? `登录已失效 ${pausedAuthCount}` : null,
                  "点击任务可查看日志",
                ]
                  .filter(Boolean)
                  .join(" · ")
              : "任务入队后会在此实时展示状态"}
          </Typography.Text>
        </div>
        {queueTasksCount > 0 && (
          <Segmented<QueueFilter>
            size="small"
            value={queueFilter}
            options={[
              { value: "all", label: "全部" },
              { value: "boss", label: "BOSS" },
              { value: "liepin", label: "猎聘" },
              { value: "51job", label: "51job" },
            ]}
            onChange={onQueueFilterChange}
          />
        )}
      </div>

      {visibleQueueTasks.length === 0 ? (
        <div className="ws-queue-empty">
          <OfferFlowLogo size={42} />
          <Typography.Text strong style={{ fontSize: 13.5 }}>
            {queueTasksCount === 0 ? "当前没有运行中的任务" : "该平台暂无任务记录"}
          </Typography.Text>
          <Typography.Text type="secondary" style={{ fontSize: 12, maxWidth: 270 }}>
            确认左侧 3 盏准备灯后，点击「
            {hasPausedAuthOnCurrentPlatform ? "已扫码，继续运行" : heroLaunchLabel}」即可启动。
          </Typography.Text>
        </div>
      ) : (
        <div
          style={{
            display: "grid",
            gap: 8,
            overflowY: "auto",
            paddingRight: 2,
            alignContent: "start",
            flex: 1,
            maxHeight: 340,
          }}
        >
          {visibleQueueTasks.map((task) => {
            const selected = selectedTaskId === task.task_id;
            const isPausedAuth = task.status === "paused_for_auth";
            const queuePosition =
              task.status === "queued"
                ? queuedPositionById.get(task.task_id) ?? null
                : null;
            return (
              <div
                key={task.task_id}
                className={`ws-queue-item${selected ? " is-selected" : ""}${
                  isPausedAuth ? " is-paused-auth" : ""
                }`}
                onClick={() => onSelectTask(task.task_id)}
                style={{
                  borderColor: selected ? PLATFORM_META[task.platform].accent : undefined,
                }}
              >
                <div
                  role="button"
                  tabIndex={0}
                  aria-pressed={selected}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      onSelectTask(task.task_id);
                    }
                  }}
                  style={{ minWidth: 0 }}
                >
                  <Space size={7}>
                    <PlatformBadgeIcon platform={task.platform} size={17} />
                    <Typography.Text strong>{getFlowModeLabel(task.mode)}</Typography.Text>
                  </Space>
                  <Typography.Text
                    type="secondary"
                    style={{ display: "block", marginTop: 4, fontSize: 11.5 }}
                  >
                    {new Date(task.created_at).toLocaleString()}
                    {availableProfilesCount > 1 ? ` · ${getTaskProfileLabel(task)}` : ""}
                  </Typography.Text>
                  {task.plan && (
                    <Typography.Text
                      type="secondary"
                      style={{ display: "block", marginTop: 2, fontSize: 11.5 }}
                    >
                      {describePeriodicPlan(task.plan)}
                    </Typography.Text>
                  )}
                </div>
                <Tag color={taskStateColor(task.status)} style={{ margin: 0 }}>
                  {taskStateLabel(task.status)}
                  {queuePosition ? ` · #${queuePosition}` : ""}
                </Tag>
                {isActiveJobTask(task) ? (
                  <Button
                    size="small"
                    danger
                    loading={task.status === "stopping"}
                    disabled={task.status === "stopping"}
                    onClick={(event) => {
                      event.stopPropagation();
                      onStopTask(task.task_id);
                    }}
                  >
                    停止
                  </Button>
                ) : (
                  <span />
                )}
                {task.progress &&
                  (() => {
                    const progress = task.progress;
                    const pct =
                      progress.round_budget > 0
                        ? Math.min(100, Math.round((progress.greeted / progress.round_budget) * 100))
                        : null;
                    const skipChips = buildProgressSkipChips(progress);
                    return (
                      <div className="ws-telemetry">
                        {pct !== null && (
                          <div className="ws-telemetry-bar" aria-hidden="true">
                            <span
                              className="ws-telemetry-fill"
                              style={{
                                width: `${pct}%`,
                                backgroundColor: PLATFORM_META[task.platform].accent,
                              }}
                            />
                          </div>
                        )}
                        <div className="ws-telemetry-row">
                          <span className="ws-telemetry-phase">{progress.phase}</span>
                          <span className="ws-telemetry-counts">
                            {progress.round_budget > 0
                              ? `已投 ${progress.greeted} / ${progress.round_budget} · 扫描 ${progress.scanned}`
                              : `已投 ${progress.greeted} · 扫描 ${progress.scanned}`}
                          </span>
                        </div>
                        {skipChips.length > 0 && (
                          <div
                            className="ws-telemetry-skips"
                            onClick={(event) => event.stopPropagation()}
                          >
                            <span className="ws-telemetry-skip-label">跳过</span>
                            {skipChips.map((chip) => {
                              const auditCategory =
                                chip.key === "existing" ? "cross_platform_dup" : chip.key;
                              return (
                                <button
                                  key={chip.key}
                                  type="button"
                                  className="ws-skip-chip is-actionable"
                                  title="查看跳过决策记录"
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    onOpenAuditDrawer(
                                      task.platform,
                                      auditCategory,
                                      task.profile_id,
                                    );
                                  }}
                                >
                                  {chip.label} {chip.count}
                                </button>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    );
                  })()}
                {task.status === "failed" && task.error?.trim() && (
                  <div className="ws-task-error-banner" role="alert">
                    <WarningOutlined className="ws-task-error-icon" />
                    <span className="ws-task-error-text">{task.error.trim()}</span>
                  </div>
                )}
                {isPausedAuth && (
                  <div
                    className="ws-auth-pause-bar"
                    onClick={(event) => event.stopPropagation()}
                  >
                    <Typography.Text className="ws-auth-pause-reason">
                      {task.auth_pause_reason?.trim() || "登录态已失效，请重新扫码后继续"}
                    </Typography.Text>
                    <Space size={6} wrap>
                      <Button
                        size="small"
                        loading={environmentStates[task.platform].phase === "checking"}
                        onClick={(event) => {
                          event.stopPropagation();
                          onRescanAuth(task.platform);
                        }}
                      >
                        重新扫码
                      </Button>
                      <Button
                        size="small"
                        type="primary"
                        loading={resumingTaskIds[task.task_id] === true}
                        onClick={(event) => {
                          event.stopPropagation();
                          onResumeAuthTask(task.task_id);
                        }}
                      >
                        已扫码，继续运行
                      </Button>
                    </Space>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </Card>
  );
}

export default TaskQueuePanel;
