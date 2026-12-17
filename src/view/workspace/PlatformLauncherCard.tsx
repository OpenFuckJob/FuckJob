import type React from "react";
import { Alert, Button, Card, Image, Select, Space, Steps, Typography } from "antd";
import {
  FileSearchOutlined,
  HistoryOutlined,
  LoadingOutlined,
  SettingOutlined,
  WarningOutlined,
} from "@ant-design/icons";
import {
  IconBrowserCheck,
  IconClockRepeat,
  IconPlaySolid,
  IconRefreshSync,
  IconReplyPulse,
  IconResumeDoc,
  IconSliders,
  IconTarget,
  PlatformBadgeIcon,
} from "../../components/icons";
import { describeSafetySummary } from "../../lib/safety-presets";
import type {
  AppRuntimeConfig,
  ConfigGroup,
  JobProfile,
} from "../../types/app-config";
import {
  formatCny,
  formatTokenCount,
  type LlmUsageSummary,
} from "../../types/audit";
import type { FlowMode, JobTaskInfo, PlatformKind } from "../../types/rpa";
import type { ConfigViewMode, JobFilterTab } from "../config";
import {
  ENV_STEPS,
  getStepIndex,
  PLATFORM_META,
  PLATFORM_ORDER,
  resolveStepStatus,
  type PlatformEnvState,
  type PlatformTabStatus,
} from "./workspace-helpers";

export interface PlatformLauncherCardProps {
  config: AppRuntimeConfig;
  platform: PlatformKind;
  onSelectPlatform: (platform: PlatformKind) => void;
  platformTabStatuses: Record<PlatformKind, PlatformTabStatus>;
  availableProfiles: JobProfile[];
  activeProfile: JobProfile;
  onSelectProfile: (profileId: string) => void;
  citySummary: string;
  queryText: string;
  hasIntent: boolean;
  hasResume: boolean;
  greetReady: boolean;
  greetModeLabel: string;
  currentEnvironment: PlatformEnvState;
  currentPlatformPausedAuthTask: JobTaskInfo | null;
  currentPlatformHasRunningTask: boolean;
  currentStartPending: boolean;
  currentRememberedMode: FlowMode;
  heroLaunchLabel: string;
  quotaStatus: { kind: "daily_cap" | "cooldown"; label: string } | null;
  clearingGuardPlatform: PlatformKind | null;
  resumingTaskIds: Record<string, boolean>;
  llmUsage: LlmUsageSummary | null;
  onOpenConfig?: (
    group: ConfigGroup,
    mode?: ConfigViewMode,
    options?: { jobFilterTab?: JobFilterTab },
  ) => void;
  onCheckEnv: (targetPlatform: PlatformKind) => void;
  onClearPlatformGuard: (targetPlatform: PlatformKind, kind: "daily_cap" | "cooldown") => void;
  onResumeAuthTask: (taskId: string) => void;
  onQuickLaunch: () => void;
  onOpenStartModal: (targetPlatform: PlatformKind, defaultMode: FlowMode) => void;
  onOpenAuditDrawer: (
    targetPlatform: PlatformKind | "all",
    targetCategory: string,
    profileId?: string | null,
  ) => void;
  onOpenHistoryDrawer: () => void;
}

export function PlatformLauncherCard({
  config,
  platform,
  onSelectPlatform,
  platformTabStatuses,
  availableProfiles,
  activeProfile,
  onSelectProfile,
  citySummary,
  queryText,
  hasIntent,
  hasResume,
  greetReady,
  greetModeLabel,
  currentEnvironment,
  currentPlatformPausedAuthTask,
  currentPlatformHasRunningTask,
  currentStartPending,
  currentRememberedMode,
  heroLaunchLabel,
  quotaStatus,
  clearingGuardPlatform,
  resumingTaskIds,
  llmUsage,
  onOpenConfig,
  onCheckEnv,
  onClearPlatformGuard,
  onResumeAuthTask,
  onQuickLaunch,
  onOpenStartModal,
  onOpenAuditDrawer,
  onOpenHistoryDrawer,
}: PlatformLauncherCardProps) {
  const currentPlatformMeta = PLATFORM_META[platform];
  const filter = activeProfile.job_filter_config;
  const envReady = currentEnvironment.result?.status === "completed";
  const envNeedsLogin = currentEnvironment.result?.status === "login_required";
  const currentStepIndex = currentEnvironment.result
    ? getStepIndex(currentEnvironment.result.current_step)
    : 0;
  const currentQrSrc = currentEnvironment.result?.qr_code_base64
    ? `data:image/png;base64,${currentEnvironment.result.qr_code_base64}`
    : null;

  return (
    <Card
      styles={{ body: { padding: 20, height: "100%", display: "flex", flexDirection: "column" } }}
      style={
        {
          "--platform-accent": currentPlatformMeta.accent,
        } as React.CSSProperties
      }
    >
      <Space orientation="vertical" size={16} style={{ width: "100%", flex: 1 }}>
        {/* Bespoke platform selector with custom SVG badges */}
        <div className="ws-platform-tabs" role="tablist" aria-label="选择招聘平台">
          {PLATFORM_ORDER.map((value) => {
            const meta = PLATFORM_META[value];
            const active = platform === value;
            const tabStatus = platformTabStatuses[value];
            return (
              <button
                key={value}
                type="button"
                role="tab"
                aria-selected={active}
                className={`ws-platform-btn${active ? " is-active" : ""}`}
                style={{ "--platform-accent": meta.accent } as React.CSSProperties}
                onClick={() => onSelectPlatform(value)}
              >
                <PlatformBadgeIcon platform={value} size={20} />
                <span className="ws-platform-text">
                  <span className="ws-platform-name">{meta.label}</span>
                  <span className={`ws-platform-sub is-${tabStatus.tone}`}>
                    {tabStatus.tone === "running" && (
                      <span className="ws-platform-dot is-running" aria-hidden="true" />
                    )}
                    {tabStatus.tone === "warn" && (
                      <span className="ws-platform-dot is-warn" aria-hidden="true" />
                    )}
                    <span className="ws-platform-sub-label">{tabStatus.label}</span>
                  </span>
                </span>
              </button>
            );
          })}
        </div>

        {/* Goal summary card */}
        <div className="ws-goal-card">
          <div className="ws-goal-top">
            <div style={{ minWidth: 0 }}>
              <div className="ws-goal-title">
                {queryText ? `目标岗位：${queryText}` : "尚未填写目标岗位关键词"}
              </div>
              <div className="ws-goal-tags" style={{ marginTop: 7 }}>
                <span className="ws-goal-chip">{citySummary}</span>
                <span className="ws-goal-chip">
                  {filter.min_salary_k ? `月薪 ≥ ${filter.min_salary_k}K` : "薪资不限"}
                </span>
                <span className="ws-goal-chip">{describeSafetySummary(config)}</span>
                <span className="ws-goal-chip">{greetModeLabel}</span>
              </div>
            </div>
            {onOpenConfig && (
              <Button
                size="small"
                type="link"
                icon={<SettingOutlined />}
                style={{ paddingInline: 4, flexShrink: 0 }}
                onClick={() => onOpenConfig("job", "basic")}
              >
                修改设置
              </Button>
            )}
          </div>
          {availableProfiles.length > 1 && (
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Typography.Text type="secondary" style={{ fontSize: 12, flexShrink: 0 }}>
                当前方案
              </Typography.Text>
              <Select
                size="small"
                style={{ flex: 1 }}
                value={activeProfile.id}
                onChange={onSelectProfile}
                options={availableProfiles.map((p) => ({ value: p.id, label: p.name }))}
              />
            </div>
          )}
        </div>

        {/* Three readiness lamps */}
        <div className="ws-readiness-grid">
          <button
            type="button"
            className={`ws-lamp ${hasIntent ? "is-ready" : "is-warn"}`}
            onClick={() => onOpenConfig?.("job", "basic")}
          >
            <span className="ws-lamp-head">
              <span className="ws-lamp-title">
                <IconTarget size={15} style={{ color: hasIntent ? "#10b981" : "#f59e0b" }} />
                <span>1. 求职意向</span>
              </span>
              <span className={`ws-lamp-dot ${hasIntent ? "is-ready" : "is-warn"}`} />
            </span>
            <span className="ws-lamp-sub">
              {hasIntent ? `${queryText} · ${citySummary}` : "点击填写岗位与城市"}
            </span>
          </button>

          <button
            type="button"
            className={`ws-lamp ${hasResume && greetReady ? "is-ready" : "is-warn"}`}
            onClick={() => onOpenConfig?.("resume", "basic")}
          >
            <span className="ws-lamp-head">
              <span className="ws-lamp-title">
                <IconResumeDoc
                  size={15}
                  style={{ color: hasResume && greetReady ? "#10b981" : "#f59e0b" }}
                />
                <span>2. 简历与话术</span>
              </span>
              <span
                className={`ws-lamp-dot ${hasResume && greetReady ? "is-ready" : "is-warn"}`}
              />
            </span>
            <span className="ws-lamp-sub">
              {hasResume
                ? greetReady
                  ? "简历与开场白已就绪"
                  : "点此补齐打招呼方式"
                : "建议上传 PDF 简历"}
            </span>
          </button>

          <button
            type="button"
            className={`ws-lamp ${envReady ? "is-ready" : envNeedsLogin ? "is-warn" : ""}`}
            disabled={
              currentEnvironment.phase === "checking" ||
              currentStartPending ||
              currentPlatformHasRunningTask
            }
            onClick={() => onCheckEnv(platform)}
          >
            <span className="ws-lamp-head">
              <span className="ws-lamp-title">
                {currentEnvironment.phase === "checking" ? (
                  <LoadingOutlined style={{ color: "var(--of-accent)" }} />
                ) : (
                  <IconBrowserCheck
                    size={15}
                    style={{
                      color: envReady
                        ? "#10b981"
                        : envNeedsLogin
                          ? "#f59e0b"
                          : "var(--of-text-muted)",
                    }}
                  />
                )}
                <span>3. {currentPlatformMeta.shortLabel} 登录</span>
              </span>
              <span
                className={`ws-lamp-dot ${
                  envReady ? "is-ready" : envNeedsLogin ? "is-warn" : "is-idle"
                }`}
              />
            </span>
            <span className="ws-lamp-sub">
              {currentEnvironment.phase === "checking"
                ? "正在检查浏览器与账号..."
                : envReady
                  ? "已登录，可直接开跑"
                  : envNeedsLogin
                    ? "请下方扫码后重检"
                    : "点击检查登录状态"}
            </span>
          </button>
        </div>

        {/* Inline env check feedback (only visible when checking or done) */}
        {currentEnvironment.phase !== "idle" && (
          <div className="ws-env-feedback">
            <Steps
              size="small"
              responsive={false}
              current={
                currentEnvironment.phase === "checking" ||
                (!currentEnvironment.result && Boolean(currentEnvironment.message))
                  ? currentStepIndex
                  : ENV_STEPS.length - 1
              }
              items={ENV_STEPS.map((step, index) => ({
                title: step.title,
                status: resolveStepStatus(
                  currentEnvironment.phase,
                  currentEnvironment.result?.status ?? null,
                  index,
                  currentStepIndex,
                  Boolean(currentEnvironment.message),
                ),
                icon:
                  currentEnvironment.phase === "checking" && index === currentStepIndex ? (
                    <LoadingOutlined />
                  ) : currentEnvironment.phase === "done" &&
                    index === currentStepIndex &&
                    (currentEnvironment.result?.status === "login_required" ||
                      (!currentEnvironment.result && Boolean(currentEnvironment.message))) ? (
                    <WarningOutlined />
                  ) : undefined,
              }))}
            />
            {currentEnvironment.message && (
              <Alert
                style={{ marginTop: 10 }}
                type="warning"
                showIcon
                title={currentEnvironment.message}
              />
            )}
            {currentEnvironment.result?.message && !currentEnvironment.message && (
              <Typography.Text
                type="secondary"
                style={{ display: "block", marginTop: 8, fontSize: 12 }}
              >
                {currentEnvironment.result.message}
              </Typography.Text>
            )}
            {currentQrSrc && (
              <div className="ws-qr-box">
                <Image
                  src={currentQrSrc}
                  width={108}
                  height={108}
                  preview={false}
                  alt={`${currentPlatformMeta.label}登录二维码`}
                />
                <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                  请用 {currentPlatformMeta.label} App 扫码登录，完成后再次点击「3.{" "}
                  {currentPlatformMeta.shortLabel} 登录」确认。
                </Typography.Text>
              </div>
            )}
          </div>
        )}

        {/* Daily-cap / cooldown guard banner with manual override */}
        {quotaStatus && (
          <Alert
            type={quotaStatus.kind === "daily_cap" ? "error" : "warning"}
            showIcon
            title={`${currentPlatformMeta.shortLabel} ${quotaStatus.label}`}
            action={
              <Button
                size="small"
                loading={clearingGuardPlatform === platform}
                onClick={() => onClearPlatformGuard(platform, quotaStatus.kind)}
              >
                {quotaStatus.kind === "daily_cap" ? "解除限制" : "解除冷却"}
              </Button>
            }
          />
        )}

        {/* Primary + secondary CTA buttons */}
        <div style={{ marginTop: "auto", display: "flex", flexDirection: "column", gap: 10 }}>
          {currentPlatformPausedAuthTask ? (
            <Button
              type="primary"
              size="large"
              block
              className="ws-hero-cta"
              icon={<IconPlaySolid size={15} />}
              loading={resumingTaskIds[currentPlatformPausedAuthTask.task_id] === true}
              style={{
                backgroundColor: "#d97706",
                borderColor: "#d97706",
              }}
              onClick={() => onResumeAuthTask(currentPlatformPausedAuthTask.task_id)}
            >
              {resumingTaskIds[currentPlatformPausedAuthTask.task_id]
                ? "正在恢复..."
                : "已扫码，继续运行"}
            </Button>
          ) : (
            <div className="ws-hero-split">
              <Button
                type="primary"
                size="large"
                className="ws-hero-cta ws-hero-cta-main"
                icon={<IconPlaySolid size={15} />}
                loading={currentStartPending}
                disabled={currentStartPending}
                style={{
                  backgroundColor: currentPlatformMeta.accent,
                  borderColor: currentPlatformMeta.accent,
                }}
                onClick={onQuickLaunch}
              >
                {currentStartPending ? "正在启动..." : heroLaunchLabel}
              </Button>
              <Button
                type="primary"
                size="large"
                className="ws-hero-cta ws-hero-cta-more"
                aria-label="更多模式"
                title="切换启动模式或调整参数"
                disabled={currentStartPending}
                style={{
                  backgroundColor: currentPlatformMeta.accent,
                  borderColor: currentPlatformMeta.accent,
                }}
                onClick={() => onOpenStartModal(platform, currentRememberedMode)}
              >
                ▾
              </Button>
            </div>
          )}

          <div className="ws-secondary-actions">
            {currentPlatformMeta.supportsChat ? (
              <>
                <Button
                  icon={<IconReplyPulse size={15} />}
                  disabled={currentStartPending}
                  onClick={() => onOpenStartModal(platform, "reply_unread")}
                >
                  处理未读回复
                </Button>
                <Button
                  icon={<IconSliders size={15} />}
                  disabled={currentStartPending}
                  onClick={() => onOpenStartModal(platform, "periodic_job_hunting")}
                >
                  周期挂机 / 更多模式
                </Button>
              </>
            ) : (
              <>
                <Button
                  icon={<IconRefreshSync size={15} />}
                  disabled={currentStartPending}
                  onClick={() => onOpenStartModal(platform, "sync_chat_history")}
                >
                  同步投递状态
                </Button>
                <Button
                  icon={<IconClockRepeat size={15} />}
                  disabled={currentStartPending}
                  onClick={() => onOpenStartModal(platform, "periodic_job_hunting")}
                >
                  周期定时投递
                </Button>
              </>
            )}
          </div>

          <div className="ws-utility-bar">
            <Space size={4}>
              <Button
                size="small"
                type="text"
                icon={<FileSearchOutlined />}
                onClick={() => onOpenAuditDrawer(platform, "all", activeProfile.id)}
              >
                决策记录
              </Button>
              <Button
                size="small"
                type="text"
                icon={<HistoryOutlined />}
                onClick={onOpenHistoryDrawer}
              >
                运行历史
              </Button>
            </Space>
            {llmUsage && (llmUsage.today_cost_cny > 0 || llmUsage.budget_exceeded) && (
              <button
                type="button"
                className={`ws-llm-cost-pill${llmUsage.budget_exceeded ? " is-exceeded" : ""}`}
                title={`今日 ${formatTokenCount(llmUsage.today_tokens)} · 点击查看模型用量与预算`}
                onClick={() => onOpenConfig?.("llm", "advanced")}
              >
                <span>AI 今日 {formatCny(llmUsage.today_cost_cny)}</span>
                {llmUsage.budget_exceeded && <span>· 超预算</span>}
              </button>
            )}
          </div>
        </div>
      </Space>
    </Card>
  );
}

export default PlatformLauncherCard;
