import { Suspense, lazy } from "react";
import type React from "react";
import { Alert, Button, Drawer, Modal, Radio, Select, Space, Typography } from "antd";
import { UndoOutlined } from "@ant-design/icons";
import { ErrorBoundary } from "../../components/ErrorBoundary";
import { IconSliders } from "../../components/icons";
import {
  getDefaultJobProfile,
  getPeriodicDeliveryConfig,
  getReplyPollingConfig,
  isSamePeriodicDelivery,
  type AppRuntimeConfig,
  type ConfigGroup,
  type JobProfile,
  type PeriodicDeliveryConfig,
} from "../../types/app-config";
import {
  describePeriodicDelivery,
  type FlowMode,
  type PlatformKind,
  type ReadinessReport,
} from "../../types/rpa";
import type { ConfigViewMode, JobFilterTab } from "../config";
import {
  describePeriodicBlocker,
  describeReplyActiveHours,
  FLOW_MODE_OPTIONS,
  PLATFORM_META,
} from "./workspace-helpers";

const LazyPeriodicDeliverySection = lazy(() => import("../config/PeriodicDeliverySection"));

export interface StartTaskModalProps {
  config: AppRuntimeConfig;
  open: boolean;
  modalPlatform: PlatformKind;
  selectedMode: FlowMode;
  onSelectMode: (mode: FlowMode) => void;
  availableProfiles: JobProfile[];
  activeProfile: JobProfile;
  onSelectProfile: (profileId: string) => void;
  effectivePeriodicProfileIds: string[];
  onPeriodicProfileIdsChange: (ids: string[]) => void;
  periodicDraft: PeriodicDeliveryConfig;
  onPeriodicDraftChange: (
    updater:
      | PeriodicDeliveryConfig
      | ((current: PeriodicDeliveryConfig) => PeriodicDeliveryConfig),
  ) => void;
  paramsDrawerOpen: boolean;
  paramsDrawerMounted: boolean;
  onOpenParamsDrawer: () => void;
  onCloseParamsDrawer: () => void;
  readinessReport: ReadinessReport | null;
  readinessLoading: boolean;
  modalTaskStartPending: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  onOpenConfig?: (
    group: ConfigGroup,
    mode?: ConfigViewMode,
    options?: { jobFilterTab?: JobFilterTab },
  ) => void;
}

export function StartTaskModal({
  config,
  open,
  modalPlatform,
  selectedMode,
  onSelectMode,
  availableProfiles,
  activeProfile,
  onSelectProfile,
  effectivePeriodicProfileIds,
  onPeriodicProfileIdsChange,
  periodicDraft,
  onPeriodicDraftChange,
  paramsDrawerOpen,
  paramsDrawerMounted,
  onOpenParamsDrawer,
  onCloseParamsDrawer,
  readinessReport,
  readinessLoading,
  modalTaskStartPending,
  onConfirm,
  onCancel,
  onOpenConfig,
}: StartTaskModalProps) {
  const periodicBlocker =
    selectedMode === "periodic_job_hunting"
      ? availableProfiles.length >= 2 && effectivePeriodicProfileIds.length === 0
        ? "请至少选择一个求职方案"
        : describePeriodicBlocker(periodicDraft)
      : null;

  const summaryRow = (label: string, content: React.ReactNode) => (
    <>
      <Typography.Text type="secondary" style={{ fontSize: 13 }}>
        {label}
      </Typography.Text>
      <div style={{ minWidth: 0 }}>{content}</div>
    </>
  );

  const defaultProfileId = config.default_job_profile_id || getDefaultJobProfile(config).id;

  const profileRow =
    availableProfiles.length > 1
      ? summaryRow(
          "求职方案",
          <Select
            aria-label="本次使用的求职方案"
            style={{ width: "100%" }}
            value={activeProfile.id}
            onChange={onSelectProfile}
            options={availableProfiles.map((profile) => ({
              value: profile.id,
              label:
                profile.id === defaultProfileId ? `${profile.name} · 默认` : profile.name,
            }))}
          />,
        )
      : null;

  const periodicProfileRow =
    availableProfiles.length >= 2
      ? summaryRow(
          "轮转求职方案",
          <Select
            mode="multiple"
            aria-label="轮转求职方案"
            style={{ width: "100%" }}
            placeholder="选择一个或多个求职方案按轮次交替投递"
            value={effectivePeriodicProfileIds}
            onChange={(ids: string[]) => onPeriodicProfileIdsChange(ids)}
            options={availableProfiles.map((profile) => ({
              value: profile.id,
              label:
                profile.id === defaultProfileId ? `${profile.name} · 默认` : profile.name,
            }))}
          />,
        )
      : null;

  const renderModeSummary = (mode: FlowMode): React.ReactNode => {
    const polling = getReplyPollingConfig(config);
    switch (mode) {
      case "job_hunting":
        return profileRow;
      case "periodic_job_hunting":
        return (
          <>
            {periodicProfileRow}
            {summaryRow(
              "运行节奏",
              <div>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 12,
                    justifyContent: "space-between",
                  }}
                >
                  <Typography.Text style={{ fontSize: 12 }}>
                    {describePeriodicDelivery(periodicDraft)}
                  </Typography.Text>
                  <Button
                    size="small"
                    icon={<IconSliders size={13} />}
                    onClick={onOpenParamsDrawer}
                  >
                    微调本次参数
                  </Button>
                </div>
                {periodicBlocker && (
                  <Typography.Text
                    style={{ display: "block", marginTop: 4, fontSize: 12, color: "#d97706" }}
                  >
                    {periodicBlocker}，请先修正后再启动
                  </Typography.Text>
                )}
              </div>,
            )}
          </>
        );
      case "reply_unread":
        return summaryRow(
          "自动回复",
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            逐条检查当前平台的未读消息，并按已设置的规则或 AI 回复。
          </Typography.Text>,
        );
      case "polling_reply":
        return summaryRow(
          "轮询节奏",
          <Typography.Text type="secondary" style={{ fontSize: 12 }}>
            每 {polling.interval_minutes} 分钟检查一次新消息，{describeReplyActiveHours(polling)}。
          </Typography.Text>,
        );
      case "sync_chat_history":
        return null;
    }
  };

  const modeSummary = renderModeSummary(selectedMode);

  return (
    <>
      <Modal
        title={`启动 ${PLATFORM_META[modalPlatform].label} 任务`}
        open={open}
        centered
        width={640}
        styles={{ body: { maxHeight: "62vh", overflowY: "auto" } }}
        onOk={onConfirm}
        onCancel={onCancel}
        okText="立即开始"
        cancelText="取消"
        okButtonProps={{
          disabled:
            modalTaskStartPending ||
            !!periodicBlocker ||
            (readinessReport !== null && !readinessReport.ready),
        }}
      >
        <Radio.Group
          value={selectedMode}
          onChange={(event) => onSelectMode(event.target.value)}
          style={{ width: "100%", paddingTop: 4 }}
        >
          {FLOW_MODE_OPTIONS.filter((option) =>
            modalPlatform === "51job"
              ? ["job_hunting", "periodic_job_hunting", "sync_chat_history"].includes(option.key)
              : true,
          ).map((option) => {
            const selected = selectedMode === option.key;
            return (
              <div
                key={option.key}
                onClick={() => onSelectMode(option.key)}
                style={{
                  display: "grid",
                  gridTemplateColumns: "152px 1fr",
                  alignItems: "center",
                  gap: 12,
                  padding: "9px 12px",
                  borderRadius: 8,
                  cursor: "pointer",
                  background: selected ? "var(--of-accent-soft)" : undefined,
                }}
              >
                <Radio value={option.key}>
                  <Typography.Text strong={selected}>
                    {modalPlatform === "51job" && option.key === "sync_chat_history"
                      ? "同步投递状态"
                      : option.label}
                  </Typography.Text>
                </Radio>
                <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                  {modalPlatform === "51job" && option.key === "periodic_job_hunting"
                    ? "按防封间隔分批直接投递，等待期间不执行聊天。"
                    : modalPlatform === "51job" && option.key === "sync_chat_history"
                      ? "同步前程无忧已投递岗位的投递与反馈状态。"
                      : option.description}
                </Typography.Text>
              </div>
            );
          })}
        </Radio.Group>

        {modeSummary && (
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "86px 1fr",
              alignItems: "start",
              rowGap: 12,
              columnGap: 12,
              marginTop: 14,
              paddingTop: 14,
              borderTop: "1px solid var(--of-border)",
            }}
          >
            {modeSummary}
          </div>
        )}

        {readinessReport &&
          readinessReport.items.some((item) => item.level !== "ready") && (
            <div
              style={{
                marginTop: 14,
                paddingTop: 14,
                borderTop: "1px solid var(--of-border)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <Typography.Text strong style={{ fontSize: 12.5 }}>
                启动前检查
              </Typography.Text>
              {readinessReport.items
                .filter((item) => item.level !== "ready")
                .map((item) => (
                  <Alert
                    key={item.key}
                    type={item.level === "blocked" ? "error" : "warning"}
                    showIcon
                    title={`${item.label}：${item.message}`}
                    action={
                      item.config_group && onOpenConfig ? (
                        <Button
                          size="small"
                          type="link"
                          onClick={() => {
                            onCancel();
                            onOpenConfig(item.config_group as ConfigGroup);
                          }}
                        >
                          去设置
                        </Button>
                      ) : undefined
                    }
                  />
                ))}
            </div>
          )}
        {readinessLoading && !readinessReport && (
          <Typography.Text
            type="secondary"
            style={{ display: "block", marginTop: 12, fontSize: 12 }}
          >
            正在检查当前设置是否就绪…
          </Typography.Text>
        )}
      </Modal>

      <Drawer
        title="微调本次周期参数"
        size={740}
        open={paramsDrawerOpen}
        onClose={onCloseParamsDrawer}
        destroyOnHidden
        zIndex={1100}
        extra={
          <Space>
            <Button
              icon={<UndoOutlined />}
              disabled={isSamePeriodicDelivery(periodicDraft, getPeriodicDeliveryConfig(config))}
              onClick={() => onPeriodicDraftChange(getPeriodicDeliveryConfig(config))}
            >
              恢复默认
            </Button>
            <Button type="primary" onClick={onCloseParamsDrawer}>
              完成
            </Button>
          </Space>
        }
      >
        <Alert
          type="info"
          showIcon
          style={{ marginBottom: 16 }}
          title="这里的改动仅作用于本次任务"
          description="如需永久修改默认防封档位或每日上限，请前往「求职设置」。"
        />
        {paramsDrawerMounted && (
          <ErrorBoundary variant="section" resetKey={paramsDrawerOpen ? "open" : "closed"}>
            <Suspense fallback={null}>
              <LazyPeriodicDeliverySection
                variant="plain"
                config={periodicDraft}
                onChange={(next) =>
                  onPeriodicDraftChange((current) => ({ ...current, ...next }))
                }
              />
            </Suspense>
          </ErrorBoundary>
        )}
      </Drawer>
    </>
  );
}

export default StartTaskModal;
