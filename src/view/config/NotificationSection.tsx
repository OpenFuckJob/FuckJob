import { createContext, useContext, useMemo, useState } from "react";
import { Alert, Button, Checkbox, Input, InputNumber, Select, Space, Typography } from "antd";
import {
  BellOutlined,
  CalendarOutlined,
  ClockCircleOutlined,
  DesktopOutlined,
  NotificationOutlined,
  SendOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type { NotificationConfig, NotificationProvider } from "@/types/app-config";
import { SettingGroup, SettingToggle } from "@/components/SettingField";

export interface DesktopRuntimePrefsValue {
  desktopNotificationsEnabled: boolean;
  closeToTray: boolean;
  updateDesktopPrefs: (next: {
    desktop_notifications_enabled?: boolean;
    close_to_tray?: boolean;
  }) => void;
}

export const DesktopRuntimePrefsContext =
  createContext<DesktopRuntimePrefsValue | null>(null);

export function useDesktopRuntimePrefs(): DesktopRuntimePrefsValue | null {
  return useContext(DesktopRuntimePrefsContext);
}

const { Text } = Typography;

const PROVIDER_OPTIONS: Array<{ value: NotificationProvider; label: string; placeholder: string }> = [
  {
    value: "feishu",
    label: "飞书机器人",
    placeholder: "https://open.feishu.cn/open-apis/bot/v2/hook/...",
  },
  {
    value: "wecom",
    label: "企业微信机器人",
    placeholder: "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=...",
  },
  {
    value: "dingtalk",
    label: "钉钉机器人",
    placeholder: "https://oapi.dingtalk.com/robot/send?access_token=...",
  },
  {
    value: "bark",
    label: "Bark",
    placeholder: "https://api.day.app/<你的设备Key>/",
  },
  {
    value: "generic",
    label: "自定义接口",
    placeholder: "https://your-server.example.com/notify",
  },
];

const MIN_INTERVIEW_REMINDER_MINUTES = 5;
const MAX_INTERVIEW_REMINDER_MINUTES = 120;
const DEFAULT_INTERVIEW_REMINDER_MINUTES = 30;
const DEFAULT_DAILY_DIGEST_TIME = "21:00";

const BASE_DIGEST_TIME_OPTIONS: Array<{ value: string; label: string }> = Array.from(
  { length: 32 },
  (_, index) => {
    const totalMinutes = 8 * 60 + index * 30;
    const hour = String(Math.floor(totalMinutes / 60)).padStart(2, "0");
    const minute = String(totalMinutes % 60).padStart(2, "0");
    const value = `${hour}:${minute}`;
    return { value, label: value };
  },
);

interface Props {
  config: NotificationConfig;
  onChange: (next: Partial<NotificationConfig>) => void;
  desktopNotificationsEnabled?: boolean;
  closeToTray?: boolean;
  onUpdateDesktopPrefs?: (next: {
    desktop_notifications_enabled?: boolean;
    close_to_tray?: boolean;
  }) => void;
}

export default function NotificationSection({
  config,
  onChange,
  desktopNotificationsEnabled: propDesktopNotificationsEnabled,
  closeToTray: propCloseToTray,
  onUpdateDesktopPrefs,
}: Props) {
  const desktopPrefsCtx = useDesktopRuntimePrefs();
  const desktopNotificationsEnabled =
    propDesktopNotificationsEnabled ?? desktopPrefsCtx?.desktopNotificationsEnabled ?? true;
  const closeToTray = propCloseToTray ?? desktopPrefsCtx?.closeToTray ?? true;
  const updateDesktopPrefs = onUpdateDesktopPrefs ?? desktopPrefsCtx?.updateDesktopPrefs;

  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{ type: "success" | "error"; text: string } | null>(null);
  const [sendingDigest, setSendingDigest] = useState(false);
  const [digestResult, setDigestResult] = useState<{
    type: "success" | "error";
    title: string;
    preview?: string;
  } | null>(null);
  const currentProvider = PROVIDER_OPTIONS.find((item) => item.value === config.provider) ?? PROVIDER_OPTIONS[0];
  const interviewReminderEnabled = config.enable_interview_reminder ?? true;
  const interviewReminderMinutes =
    config.interview_reminder_minutes ?? DEFAULT_INTERVIEW_REMINDER_MINUTES;
  const dailyDigestEnabled = config.enable_daily_digest ?? false;
  const dailyDigestTime = config.daily_digest_time?.trim() || DEFAULT_DAILY_DIGEST_TIME;

  const digestTimeOptions = useMemo(() => {
    if (BASE_DIGEST_TIME_OPTIONS.some((opt) => opt.value === dailyDigestTime)) {
      return BASE_DIGEST_TIME_OPTIONS;
    }
    return [{ value: dailyDigestTime, label: dailyDigestTime }, ...BASE_DIGEST_TIME_OPTIONS];
  }, [dailyDigestTime]);

  const handleSendDigestNow = async () => {
    setSendingDigest(true);
    setDigestResult(null);
    try {
      const result = await invoke<CommandResult<string>>("send_daily_digest_now");
      if (!result.success) {
        setDigestResult({
          type: "error",
          title: commandErrorMessage(result.error, "发送日报失败"),
        });
        return;
      }
      setDigestResult({
        type: "success",
        title: "日报已发送",
        preview: result.data?.trim() || undefined,
      });
    } catch (error) {
      setDigestResult({
        type: "error",
        title: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setSendingDigest(false);
    }
  };

  const handleTest = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      const result = await invoke<CommandResult<void>>("test_notification_webhook", {
        provider: config.provider,
        webhookUrl: config.webhook_url,
      });
      if (!result.success) {
        setTestResult({
          type: "error",
          text: commandErrorMessage(result.error, "测试通知发送失败"),
        });
        return;
      }
      setTestResult({
        type: "success",
        text: "测试通知已发送，请在对应客户端检查是否收到消息。",
      });
    } catch (error) {
      setTestResult({
        type: "error",
        text: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setTesting(false);
    }
  };

  return (
    <div className="space-y-4 rounded-2xl border border-[var(--of-border)] bg-[var(--of-surface)] p-6">
      <div>
        <Text className="block font-bold text-[var(--of-text)]">消息与桌面提醒</Text>
      </div>

      <SettingGroup>
        <SettingToggle
          icon={<NotificationOutlined />}
          title="桌面系统通知"
          checked={desktopNotificationsEnabled}
          onChange={(checked) => updateDesktopPrefs?.({ desktop_notifications_enabled: checked })}
        />
        <SettingToggle
          icon={<DesktopOutlined />}
          title="关闭窗口保留到菜单栏"
          checked={closeToTray}
          onChange={(checked) => updateDesktopPrefs?.({ close_to_tray: checked })}
        />
      </SettingGroup>

      <SettingGroup>
        <SettingToggle
          icon={<ClockCircleOutlined />}
          title="面试前提醒"
          checked={interviewReminderEnabled}
          onChange={(checked) => onChange({ enable_interview_reminder: checked })}
        >
          {interviewReminderEnabled && (
            <div className="flex flex-wrap items-center gap-3 pt-1">
              <Text className="text-xs font-medium text-[var(--of-text-secondary)]">提前分钟</Text>
              <InputNumber
                aria-label="提前分钟"
                size="small"
                min={MIN_INTERVIEW_REMINDER_MINUTES}
                max={MAX_INTERVIEW_REMINDER_MINUTES}
                step={5}
                precision={0}
                value={interviewReminderMinutes}
                style={{ width: 92 }}
                onChange={(val) => {
                  if (typeof val === "number" && Number.isFinite(val)) {
                    const clamped = Math.min(
                      MAX_INTERVIEW_REMINDER_MINUTES,
                      Math.max(MIN_INTERVIEW_REMINDER_MINUTES, Math.round(val)),
                    );
                    onChange({ interview_reminder_minutes: clamped });
                  }
                }}
              />
              <Text type="secondary" className="text-xs">分钟</Text>
            </div>
          )}
        </SettingToggle>

        <SettingToggle
          icon={<CalendarOutlined />}
          title="每日求职日报"
          checked={dailyDigestEnabled}
          onChange={(checked) => onChange({ enable_daily_digest: checked })}
        >
          <div className="space-y-3 pt-1">
            <div className="flex flex-wrap items-center gap-3">
              <Text className="text-xs font-medium text-[var(--of-text-secondary)]">发送时间</Text>
              <Select<string>
                aria-label="发送时间"
                size="small"
                virtual={false}
                value={dailyDigestTime}
                disabled={!dailyDigestEnabled}
                style={{ width: 108 }}
                options={digestTimeOptions}
                onChange={(value) => onChange({ daily_digest_time: value })}
              />
              <Button
                size="small"
                icon={<SendOutlined />}
                loading={sendingDigest}
                onClick={() => void handleSendDigestNow()}
              >
                立即发送日报
              </Button>
            </div>
            {digestResult && (
              <Alert
                type={digestResult.type}
                showIcon
                title={digestResult.title}
                description={
                  digestResult.preview ? (
                    <pre className="mt-1 mb-0 max-h-48 overflow-auto whitespace-pre-wrap font-sans text-xs leading-relaxed">
                      {digestResult.preview}
                    </pre>
                  ) : undefined
                }
              />
            )}
          </div>
        </SettingToggle>
      </SettingGroup>

      <SettingGroup>
        <SettingToggle
          icon={<BellOutlined />}
          title="远程推送"
          checked={config.enabled}
          onChange={(enabled) => onChange({ enabled })}
        >
          {config.enabled && (
            <div className="space-y-4 pt-1">
              <div className="grid grid-cols-1 gap-3 md:grid-cols-[220px_minmax(0,1fr)]">
                <div>
                  <Text className="mb-1 block text-xs font-medium text-[var(--of-text-secondary)]">推送渠道</Text>
                  <Select<NotificationProvider>
                    className="w-full"
                    value={config.provider}
                    options={PROVIDER_OPTIONS.map(({ value, label }) => ({ value, label }))}
                    onChange={(provider) => {
                      setTestResult(null);
                      onChange({ provider });
                    }}
                  />
                </div>
                <div>
                  <Text className="mb-1 block text-xs font-medium text-[var(--of-text-secondary)]">推送地址</Text>
                  <Space.Compact className="w-full">
                    <Input
                      value={config.webhook_url}
                      placeholder={currentProvider.placeholder}
                      onChange={(event) => {
                        setTestResult(null);
                        onChange({ webhook_url: event.target.value });
                      }}
                    />
                    <Button
                      icon={<SendOutlined />}
                      loading={testing}
                      disabled={!config.webhook_url.trim()}
                      onClick={() => void handleTest()}
                    >
                      发送测试
                    </Button>
                  </Space.Compact>
                </div>
              </div>

              {config.provider === "dingtalk" && (
                <Text type="secondary" className="block text-xs">
                  钉钉机器人若开启自定义关键词校验，请添加 <Text code>OfferFlow</Text>
                </Text>
              )}

              <div>
                <Text className="mb-2 block text-xs font-medium text-[var(--of-text-secondary)]">触发事件</Text>
                <Space wrap size={16}>
                  <Checkbox
                    checked={config.notify_manual_review}
                    onChange={(event) => onChange({ notify_manual_review: event.target.checked })}
                  >
                    <span title="如索要微信、谈薪或预约面试">会话转人工</span>
                  </Checkbox>
                  <Checkbox
                    checked={config.notify_risk_alert}
                    onChange={(event) => onChange({ notify_risk_alert: event.target.checked })}
                  >
                    风控熔断或任务异常中断
                  </Checkbox>
                  <Checkbox
                    checked={config.notify_hr_reply}
                    onChange={(event) => onChange({ notify_hr_reply: event.target.checked })}
                  >
                    收到新的 HR 回复
                  </Checkbox>
                </Space>
              </div>

              {testResult && (
                <Alert
                  type={testResult.type}
                  showIcon
                  title={testResult.text}
                />
              )}
            </div>
          )}
        </SettingToggle>
      </SettingGroup>
    </div>
  );
}
