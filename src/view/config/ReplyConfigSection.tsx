import { useCallback, useEffect, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Collapse,
  Empty,
  Form,
  Input,
  Select,
  Space,
  Switch,
  Tag,
  Typography,
  message,
} from "antd";
import {
  ClockCircleOutlined,
  CommentOutlined,
  DeleteOutlined,
  FontSizeOutlined,
  PlayCircleOutlined,
  PlusOutlined,
  ReloadOutlined,
  SolutionOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import {
  DEFAULT_AUTO_REPLY_WINDOW_HOURS,
  DEFAULT_MAX_AUTO_REPLIES,
  DEFAULT_MAX_REPLY_CHARS,
  DEFAULT_REGEX_RULE_LIMIT,
  type ReplayConfig,
  type ReplyResource,
  type ReplyTemplate,
} from "@/types/app-config";
import type { PromptPreviewResult } from "@/types/audit";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type { JobListItem } from "@/types/job-detail";
import { AiFeatureGate } from "@/components/AiFeatureGate";
import { NumberField } from "@/components/NumberField";
import { RadioCardGroup } from "@/components/RadioCardGroup";
import {
  SettingGroup,
  SettingSlider,
  SettingToggle,
} from "@/components/SettingField";
import {
  PromptVariableGuide,
  ResourceContentEditor,
  buildReplyPromptVariables,
} from "./PromptConfigShared";

const { Title, Text } = Typography;

function formatDecisionActionMeta(action?: string | null): {
  label: string;
  color: string;
} {
  const norm = (action ?? "").trim().toLowerCase();
  if (norm === "reply_and_send_resume" || norm === "send_resume") {
    return { label: "回复并附简历", color: "green" };
  }
  if (norm === "reply") {
    return { label: "回复", color: "blue" };
  }
  if (
    norm === "handoff" ||
    norm === "manual_review" ||
    norm === "escalate" ||
    norm === "transfer"
  ) {
    return { label: "转人工", color: "orange" };
  }
  if (norm === "skip" || norm === "ignore" || norm === "noop") {
    return { label: "跳过", color: "default" };
  }
  return { label: action?.trim() || "回复", color: "default" };
}

function formatReplyVerdictMeta(verdict: string): {
  label: string;
  color: string;
} {
  const norm = verdict.trim().toLowerCase();
  if (norm === "passed" || norm === "accepted" || norm === "ok") {
    return { label: "通过", color: "green" };
  }
  if (norm === "template" || norm === "static") {
    return { label: "规则命中", color: "blue" };
  }
  if (norm === "fallback") {
    return { label: "兜底模板", color: "orange" };
  }
  if (norm === "rejected") {
    return { label: "未通过", color: "gold" };
  }
  if (norm === "failed" || norm === "error") {
    return { label: "失败", color: "red" };
  }
  return { label: verdict || "未知", color: "default" };
}

type ReplyStrategy = "off" | "template" | "llm" | "template_first";
type ReplyStrategyFlags = Pick<
  ReplayConfig,
  "enable_llm" | "enable_template_reply"
>;

const REPLY_STRATEGY_FLAGS: Record<ReplyStrategy, ReplyStrategyFlags> = {
  off: { enable_llm: false, enable_template_reply: false },
  template: { enable_llm: false, enable_template_reply: true },
  llm: { enable_llm: true, enable_template_reply: false },
  template_first: { enable_llm: true, enable_template_reply: true },
};

const REPLY_STRATEGY_OPTIONS: {
  value: ReplyStrategy;
  label: string;
  description: string;
  needsLlm: boolean;
  recommended?: boolean;
}[] = [
  {
    value: "template_first",
    label: "规则优先",
    description: "命中规则发固定话术，其余交给 AI",
    needsLlm: true,
    recommended: true,
  },
  {
    value: "llm",
    label: "仅 AI 回复",
    description: "全部未读交由模型判断回复",
    needsLlm: true,
  },
  {
    value: "template",
    label: "仅规则回复",
    description: "只回命中规则的消息，其余转人工",
    needsLlm: false,
  },
  {
    value: "off",
    label: "关闭自动回复",
    description: "仅同步消息，不自动发送",
    needsLlm: false,
  },
];

function replyStrategyOf(config: ReplayConfig): ReplyStrategy {
  if (config.enable_llm && config.enable_template_reply)
    return "template_first";
  if (config.enable_llm) return "llm";
  if (config.enable_template_reply) return "template";
  return "off";
}

const REPLY_TEMPLATE_RESOURCE_TYPE_OPTIONS = [
  { value: "Text", label: "文本" },
  { value: "Image", label: "图片" },
];

export interface ReplyConfigSectionProps {
  config: ReplayConfig;
  activeProfileId?: string;
  resumeContextEnabled: boolean;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onOpenAgentTraces?: () => void;
  onGoRuntime: () => void;
  updateReplay: (next: Partial<ReplayConfig>) => void;
  updateReplyTemplate: (index: number, next: Partial<ReplyTemplate>) => void;
  addReplyTemplate: () => void;
  removeReplyTemplate: (index: number) => void;
  updateReplyResource: (
    templateIndex: number,
    resourceIndex: number,
    next: Partial<ReplyResource>,
  ) => void;
  addReplyResource: (templateIndex: number) => void;
  removeReplyResource: (templateIndex: number, resourceIndex: number) => void;
}

export function ReplyConfigSection({
  config,
  activeProfileId,
  resumeContextEnabled,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onOpenAgentTraces,
  onGoRuntime,
  updateReplay,
  updateReplyTemplate,
  addReplyTemplate,
  removeReplyTemplate,
  updateReplyResource,
  addReplyResource,
  removeReplyResource,
}: ReplyConfigSectionProps) {
  const [previewExpanded, setPreviewExpanded] = useState(false);
  const [jobs, setJobs] = useState<JobListItem[]>([]);
  const [jobsLoading, setJobsLoading] = useState(false);
  const [selectedJobId, setSelectedJobId] = useState<string | undefined>(undefined);
  const [sampleHrMessage, setSampleHrMessage] = useState("");
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewResult, setPreviewResult] = useState<PromptPreviewResult | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [messageApi, contextHolder] = message.useMessage();

  const replayStrategy = replyStrategyOf(config);
  const usesLlmReply =
    replayStrategy === "llm" || replayStrategy === "template_first";
  const usesTemplateReply =
    replayStrategy === "template" || replayStrategy === "template_first";
  const canRunReplyPreview = llmActive || usesTemplateReply;

  useEffect(() => {
    setPreviewResult(null);
    setPreviewError(null);
  }, [activeProfileId]);

  const loadJobs = useCallback(async () => {
    setJobsLoading(true);
    try {
      const result = await invoke<CommandResult<JobListItem[]>>(
        "job_list_with_status",
      );
      if (!result.success || !Array.isArray(result.data)) {
        messageApi.error(commandErrorMessage(result.error, "加载岗位列表失败"));
        return;
      }
      setJobs(result.data);
      setSelectedJobId((prev) =>
        prev && result.data?.some((j) => j.id === prev)
          ? prev
          : result.data?.[0]?.id,
      );
    } catch (error: unknown) {
      messageApi.error(
        error instanceof Error ? error.message : "加载岗位列表失败",
      );
    } finally {
      setJobsLoading(false);
    }
  }, [messageApi]);

  const handleTogglePreview = (keys: string | string[]) => {
    const list = Array.isArray(keys) ? keys : [keys];
    const open = list.includes("reply-preview");
    setPreviewExpanded(open);
    if (open && jobs.length === 0) {
      void loadJobs();
    }
  };

  const handleRunPreview = async () => {
    const hrMessage = sampleHrMessage.trim();
    if (!selectedJobId || !hrMessage || !canRunReplyPreview) return;
    setPreviewLoading(true);
    setPreviewError(null);
    try {
      const backgroundContextOverride = config.background_context?.trim() || null;
      const maxReplyCharsOverride =
        typeof config.max_reply_chars === "number" &&
        Number.isFinite(config.max_reply_chars) &&
        config.max_reply_chars > 0
          ? Math.round(config.max_reply_chars)
          : null;
      const result = await invoke<CommandResult<PromptPreviewResult>>(
        "preview_reply_prompt",
        {
          jobId: selectedJobId,
          hrMessage,
          promptOverride: config.reply_prompt?.trim() || null,
          profileId: activeProfileId ?? null,
          backgroundContextOverride,
          maxReplyCharsOverride,
        },
      );
      if (!result.success || !result.data) {
        setPreviewError(commandErrorMessage(result.error, "试跑回复决策失败"));
        return;
      }
      setPreviewResult(result.data);
    } catch (error: unknown) {
      setPreviewError(
        error instanceof Error ? error.message : "试跑回复决策失败",
      );
    } finally {
      setPreviewLoading(false);
    }
  };

  return (
    <Space orientation="vertical" size="large" className="w-full">
      {contextHolder}
      <Title
        level={4}
        className="text-slate-900! m-0! flex items-center gap-2"
      >
        <CommentOutlined className="text-sky-500" />
        自动回复
      </Title>

      <AiFeatureGate
        active={llmActive}
        configured={llmConfigured}
        onConfigure={onOpenLlmConfig}
      >
        <></>
      </AiFeatureGate>

      <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-5">
        <Text className="text-slate-900 font-bold block">回复策略</Text>

        <RadioCardGroup
          ariaLabel="回复策略"
          value={replayStrategy}
          options={REPLY_STRATEGY_OPTIONS.map((option) => ({
            ...option,
            disabled: option.needsLlm && !llmActive,
          }))}
          onChange={(strategy) => updateReplay(REPLY_STRATEGY_FLAGS[strategy])}
        />

        {!llmActive && (
          <Text className="text-slate-400 text-xs block">
            含 AI 的策略需先启用模型服务
          </Text>
        )}

        {replayStrategy !== "off" && (
          <div
            className="flex items-center justify-between gap-6 rounded-xl border border-amber-500/30 bg-amber-500/10 px-4 py-3"
            title="仅生成回复并写入日志，不实际发送"
          >
            <Text className="text-slate-900 font-bold block">演练模式</Text>
            <Form.Item
              name={["replay_config", "dry_run"]}
              valuePropName="checked"
              className="!m-0"
            >
              <Switch
                aria-label="演练模式"
                onChange={(v) => updateReplay({ dry_run: v })}
              />
            </Form.Item>
          </div>
        )}

        {usesLlmReply && (
          <div className="space-y-5">
            <Form.Item
              label="自动回复提示词"
              name={["replay_config", "reply_prompt"]}
            >
              <Input.TextArea
                rows={10}
                placeholder="输入自动回复提示词模板"
                onChange={(e) =>
                  updateReplay({ reply_prompt: e.target.value || null })
                }
                className="font-mono text-sm"
              />
            </Form.Item>
            <PromptVariableGuide
              items={buildReplyPromptVariables(resumeContextEnabled)}
            />

            <Form.Item
              label="背景上下文"
              name={["replay_config", "background_context"]}
            >
              <Input.TextArea
                rows={5}
                placeholder="补充简历外信息，如：偏好远程协作、可接受短期出差、重点关注 AI 自动化方向"
                onChange={(e) =>
                  updateReplay({ background_context: e.target.value || null })
                }
                className="text-sm"
              />
            </Form.Item>

            <div className="rounded-2xl border border-slate-200/80 bg-slate-50/80 p-5 space-y-4">
              <Text className="text-slate-900 font-bold block">
                自动回复边界
              </Text>

              <SettingGroup>
                <SettingToggle
                  icon={<SolutionOutlined />}
                  title="允许自主投递简历"
                  checked={config.enable_auto_send_resume}
                  onChange={(v) =>
                    updateReplay({ enable_auto_send_resume: v })
                  }
                />
                <SettingSlider
                  icon={<CommentOutlined />}
                  title="单会话回复上限"
                  min={1}
                  max={30}
                  fallback={DEFAULT_MAX_AUTO_REPLIES}
                  value={config.max_auto_replies}
                  unit="条"
                  onChange={(value) =>
                    updateReplay({ max_auto_replies: value })
                  }
                />
                <SettingSlider
                  icon={<ClockCircleOutlined />}
                  title="额度计算时段"
                  min={1}
                  max={48}
                  fallback={DEFAULT_AUTO_REPLY_WINDOW_HOURS}
                  value={config.auto_reply_window_hours}
                  unit="小时"
                  onChange={(value) =>
                    updateReplay({ auto_reply_window_hours: value })
                  }
                />
                <SettingSlider
                  icon={<FontSizeOutlined />}
                  title="单条回复字数上限"
                  min={50}
                  max={500}
                  step={10}
                  fallback={DEFAULT_MAX_REPLY_CHARS}
                  value={config.max_reply_chars}
                  unit="字"
                  onChange={(value) => updateReplay({ max_reply_chars: value })}
                />
              </SettingGroup>
            </div>
          </div>
        )}

        <Alert
          type="info"
          showIcon
          title="轮询间隔、活跃时段与推送提醒位于「运行与防封」"
          action={
            <Button size="small" type="link" onClick={onGoRuntime}>
              前往调整
            </Button>
          }
        />
      </div>

      {usesTemplateReply && (
        <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-4">
          <div className="flex items-center justify-between">
            <Text className="text-slate-900 font-bold block">
              固定回复规则 · {config.templates.length}
            </Text>
            <Button
              type="text"
              icon={<PlusOutlined />}
              onClick={addReplyTemplate}
              className="text-sky-500! hover:bg-[var(--of-accent-soft)]! rounded-lg! font-bold"
            >
              新增模板
            </Button>
          </div>

          {config.templates.map((template, index) => (
            <Card
              key={index}
              size="small"
              className="bg-[var(--of-surface)]! border-[var(--of-border)]! relative overflow-hidden"
            >
              <div className="absolute inset-y-0 left-0 w-1 bg-linear-to-b from-cyan-500 to-emerald-500" />
              <div className="space-y-4 pl-3">
                <div className="flex items-center justify-between gap-3">
                  <Text className="text-xs font-bold text-sky-600">
                    规则 · {index + 1}
                  </Text>
                  <Button
                    type="text"
                    danger
                    size="small"
                    icon={<DeleteOutlined />}
                    onClick={() => removeReplyTemplate(index)}
                  />
                </div>

                <div className="grid grid-cols-1 xl:grid-cols-[1fr_1.6fr_160px] gap-3 items-end">
                  <div>
                    <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                      规则名称
                    </Text>
                    <Input
                      size="small"
                      value={template.regex_rule.name}
                      onChange={(e) =>
                        updateReplyTemplate(index, {
                          regex_rule: {
                            ...template.regex_rule,
                            name: e.target.value,
                          },
                        })
                      }
                    />
                  </div>
                  <div>
                    <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                      匹配表达式
                    </Text>
                    <Input
                      size="small"
                      value={template.regex_rule.pattern}
                      placeholder="例如：简历|面试|岗位"
                      title="支持正则表达式语法"
                      onChange={(e) =>
                        updateReplyTemplate(index, {
                          regex_rule: {
                            ...template.regex_rule,
                            pattern: e.target.value,
                          },
                        })
                      }
                      className="font-mono"
                    />
                  </div>
                  <div>
                    <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                      匹配最近消息数
                    </Text>
                    <NumberField
                      size="small"
                      min={1}
                      precision={0}
                      fallback={DEFAULT_REGEX_RULE_LIMIT}
                      value={template.regex_rule.limit}
                      onChange={(value) =>
                        updateReplyTemplate(index, {
                          regex_rule: {
                            ...template.regex_rule,
                            limit: value,
                          },
                        })
                      }
                      className="!w-full"
                    />
                  </div>
                </div>

                <div className="space-y-3">
                  <div className="flex items-center justify-between">
                    <Text className="text-[10px] text-slate-500 font-bold uppercase tracking-widest">
                      回复内容
                    </Text>
                    <Button
                      type="text"
                      size="small"
                      icon={<PlusOutlined />}
                      onClick={() => addReplyResource(index)}
                      className="rounded-lg! text-sky-500! hover:bg-[var(--of-accent-soft)]! font-bold"
                    >
                      添加内容
                    </Button>
                  </div>
                  {template.content.map((resource, resourceIndex) => (
                    <div
                      key={resourceIndex}
                      className="grid grid-cols-1 md:grid-cols-[120px_1fr_40px] gap-3 items-start"
                    >
                      <Select
                        value={
                          resource.resource_type === "LLM"
                            ? "Text"
                            : resource.resource_type
                        }
                        onChange={(value) =>
                          updateReplyResource(index, resourceIndex, {
                            resource_type:
                              value as ReplyResource["resource_type"],
                          })
                        }
                        options={REPLY_TEMPLATE_RESOURCE_TYPE_OPTIONS}
                      />
                      <ResourceContentEditor
                        resource={resource}
                        textPlaceholder="输入自动回复文本"
                        onImagePathChange={(path) =>
                          updateReplyResource(index, resourceIndex, {
                            content: path,
                          })
                        }
                        onContentChange={(content) =>
                          updateReplyResource(index, resourceIndex, {
                            content,
                          })
                        }
                      />
                      <Button
                        type="text"
                        danger
                        icon={<DeleteOutlined />}
                        onClick={() =>
                          removeReplyResource(index, resourceIndex)
                        }
                        disabled={template.content.length <= 1}
                      />
                    </div>
                  ))}
                </div>
              </div>
            </Card>
          ))}

          {config.templates.length === 0 && (
            <div className="py-10 rounded-2xl border border-dashed border-slate-300 bg-slate-50 flex items-center justify-center">
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description={
                  <Text className="text-slate-400 font-bold uppercase tracking-widest text-[10px]">
                    暂未配置回复模板
                  </Text>
                }
              />
            </div>
          )}
        </div>
      )}

      <div className="rounded-2xl border border-slate-200/80 bg-white/85 overflow-hidden">
        <Collapse
          bordered={false}
          className="!bg-transparent"
          activeKey={previewExpanded ? ["reply-preview"] : []}
          onChange={handleTogglePreview}
          items={[
            {
              key: "reply-preview",
              label: (
                <Text className="text-slate-900 font-bold">试跑预览</Text>
              ),
              children: (
                <Space orientation="vertical" size={12} className="w-full">
                  <div className="flex flex-wrap items-center gap-2">
                    <Select
                      showSearch
                      optionFilterProp="label"
                      aria-label="选择回复试跑岗位"
                      placeholder="选择已收录岗位"
                      loading={jobsLoading}
                      value={selectedJobId}
                      onChange={setSelectedJobId}
                      style={{ minWidth: 260, flex: 1 }}
                      options={jobs.map((job) => ({
                        value: job.id,
                        label: [job.title, job.company_name, job.salary]
                          .filter(Boolean)
                          .join(" · "),
                      }))}
                    />
                    <Button
                      icon={<ReloadOutlined />}
                      loading={jobsLoading}
                      aria-label="刷新回复试跑岗位"
                      onClick={() => void loadJobs()}
                    />
                  </div>

                  <Input.TextArea
                    rows={3}
                    aria-label="模拟 HR 消息"
                    placeholder="输入 HR 发来的消息，例如：您好，方便发一份最新简历吗？"
                    value={sampleHrMessage}
                    onChange={(event) => setSampleHrMessage(event.target.value)}
                  />

                  <div className="flex justify-end">
                    <Button
                      type="primary"
                      icon={<PlayCircleOutlined />}
                      loading={previewLoading}
                      disabled={
                        !selectedJobId ||
                        !sampleHrMessage.trim() ||
                        !canRunReplyPreview
                      }
                      title={
                        !canRunReplyPreview
                          ? "请先启用 AI 模型或开启固定回复规则"
                          : "只读试跑，不实际发送消息或简历"
                      }
                      onClick={() => void handleRunPreview()}
                    >
                      试跑回复决策
                    </Button>
                  </div>

                  {previewError && (
                    <Alert type="error" showIcon title={previewError} />
                  )}

                  {previewResult && (
                    <div className="rounded-xl border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-4 space-y-2.5">
                      <div className="flex flex-wrap items-center gap-2">
                        {previewResult.decision_action && (
                          <Tag
                            color={
                              formatDecisionActionMeta(
                                previewResult.decision_action,
                              ).color
                            }
                            style={{ margin: 0 }}
                          >
                            {
                              formatDecisionActionMeta(
                                previewResult.decision_action,
                              ).label
                            }
                          </Tag>
                        )}
                        <Tag
                          color={
                            formatReplyVerdictMeta(previewResult.verdict).color
                          }
                          style={{ margin: 0 }}
                        >
                          {formatReplyVerdictMeta(previewResult.verdict).label}
                        </Tag>
                        <Text type="secondary" className="text-xs tabular-nums">
                          {previewResult.latency_ms} ms
                        </Text>
                        {previewResult.trace_id && (
                          <>
                            <Text type="secondary" className="text-xs font-mono">
                              轨迹 · {previewResult.trace_id}
                            </Text>
                            <Button
                              type="link"
                              size="small"
                              className="!h-auto !p-0 text-xs"
                              onClick={() => onOpenAgentTraces?.()}
                            >
                              查看 AI 轨迹
                            </Button>
                          </>
                        )}
                      </div>

                      {previewResult.output?.trim() && (
                        <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface)] p-3 text-sm leading-6 whitespace-pre-wrap">
                          {previewResult.output}
                        </div>
                      )}

                      {previewResult.reason?.trim() && (
                        <Text type="secondary" className="text-xs block">
                          原因 · {previewResult.reason.trim()}
                        </Text>
                      )}
                    </div>
                  )}
                </Space>
              ),
            },
          ]}
        />
      </div>
    </Space>
  );
}
