import {
  Alert,
  Button,
  Card,
  Empty,
  Form,
  Input,
  Select,
  Space,
  Switch,
  Typography,
} from "antd";
import {
  ClockCircleOutlined,
  CommentOutlined,
  DeleteOutlined,
  FontSizeOutlined,
  PlusOutlined,
  SolutionOutlined,
} from "@ant-design/icons";
import {
  DEFAULT_AUTO_REPLY_WINDOW_HOURS,
  DEFAULT_MAX_AUTO_REPLIES,
  DEFAULT_MAX_REPLY_CHARS,
  DEFAULT_REGEX_RULE_LIMIT,
  type ReplayConfig,
  type ReplyResource,
  type ReplyTemplate,
} from "@/types/app-config";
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
  resumeContextEnabled: boolean;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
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
  resumeContextEnabled,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onGoRuntime,
  updateReplay,
  updateReplyTemplate,
  addReplyTemplate,
  removeReplyTemplate,
  updateReplyResource,
  addReplyResource,
  removeReplyResource,
}: ReplyConfigSectionProps) {
  const replayStrategy = replyStrategyOf(config);
  const usesLlmReply =
    replayStrategy === "llm" || replayStrategy === "template_first";
  const usesTemplateReply =
    replayStrategy === "template" || replayStrategy === "template_first";

  return (
    <Space orientation="vertical" size="large" className="w-full">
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
    </Space>
  );
}
