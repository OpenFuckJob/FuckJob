import { Alert, Button, Empty, Form, Input, Select, Space, Switch, Typography } from "antd";
import {
  ArrowDownOutlined,
  ArrowUpOutlined,
  CommentOutlined,
  DeleteOutlined,
  EyeInvisibleOutlined,
  EyeOutlined,
  PlusOutlined,
} from "@ant-design/icons";
import type { GreetConfig, GreetResource } from "@/types/app-config";
import { AiFeatureGate } from "@/components/AiFeatureGate";
import {
  PromptVariableGuide,
  ResourceContentEditor,
  buildCommonPromptVariables,
} from "./PromptConfigShared";

const { Title, Text } = Typography;

const GREET_RESOURCE_TYPE_OPTIONS = [
  { value: "Text", label: "文本" },
  { value: "Image", label: "图片" },
  { value: "LLM", label: "AI 生成" },
];

export interface GreetConfigSectionProps {
  config: GreetConfig;
  resumeContextEnabled: boolean;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  updateGreet: (next: Partial<GreetConfig>) => void;
  updateGreetDefaultResource: (
    resourceIndex: number,
    next: Partial<GreetResource>,
  ) => void;
  addGreetDefaultResource: (
    resourceType?: GreetResource["resource_type"],
    content?: string,
  ) => void;
  moveGreetDefaultResource: (resourceIndex: number, offset: -1 | 1) => void;
  removeGreetDefaultResource: (resourceIndex: number) => void;
}

export function GreetConfigSection({
  config,
  resumeContextEnabled,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  updateGreet,
  updateGreetDefaultResource,
  addGreetDefaultResource,
  moveGreetDefaultResource,
  removeGreetDefaultResource,
}: GreetConfigSectionProps) {
  const greetTemplateHasLlm = config.default_template.some(
    (resource) => resource.resource_type === "LLM",
  );
  const greetTemplateHasActiveImage = config.default_template.some(
    (resource) =>
      resource.resource_type === "Image" && resource.enabled !== false,
  );

  return (
    <Space orientation="vertical" size="large" className="w-full">
      <Title
        level={4}
        className="text-slate-900! m-0! flex items-center gap-2"
      >
        <CommentOutlined className="text-sky-500" />
        打招呼
      </Title>

      <AiFeatureGate
        active={llmActive}
        configured={llmConfigured}
        onConfigure={onOpenLlmConfig}
      >
        <></>
      </AiFeatureGate>

      <div className="space-y-6">
        <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-5">
          <div className="flex items-center justify-between gap-6">
            <Text className="text-slate-900 font-bold block">AI 主动沟通</Text>
            <Form.Item
              name={["greet_config", "enable_llm"]}
              valuePropName="checked"
              className="!m-0"
            >
              <Switch
                aria-label="AI 主动沟通"
                disabled={!llmActive && !config.enable_llm}
                onChange={(v) => updateGreet({ enable_llm: v })}
              />
            </Form.Item>
          </div>

          {config.enable_llm && (
            <div>
              <Form.Item
                label="主动沟通提示词"
                name={["greet_config", "reply_prompt"]}
              >
                <Input.TextArea
                  rows={10}
                  placeholder="输入生成打招呼内容的提示词模板"
                  onChange={(e) =>
                    updateGreet({ reply_prompt: e.target.value || null })
                  }
                  className="font-mono text-sm"
                />
              </Form.Item>
              <PromptVariableGuide
                items={buildCommonPromptVariables(resumeContextEnabled)}
              />
            </div>
          )}
        </div>

        {config.enable_llm && !greetTemplateHasLlm && (
          <Alert
            type="warning"
            showIcon
            title="发送序列中尚未添加 AI 生成项"
            description="添加并启用 AI 生成项后，才会在对应位置生成并发送。"
            action={
              <Button
                size="small"
                type="link"
                onClick={() => addGreetDefaultResource("LLM")}
                className="font-bold"
              >
                添加 AI 生成项
              </Button>
            }
          />
        )}

        {greetTemplateHasActiveImage && (
          <Alert
            type="warning"
            showIcon
            title="首轮打招呼包含图片消息，可能触发平台风控"
            description="建议首轮仅发送简短文字，待 HR 回复后再发送附件简历。"
          />
        )}

        <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-4">
          <div className="flex items-center justify-between">
            <Text className="text-slate-900 font-bold block">
              打招呼发送顺序 · {config.default_template.length}
            </Text>
            <Button
              type="text"
              icon={<PlusOutlined />}
              onClick={() => addGreetDefaultResource()}
              className="text-sky-500! hover:bg-[var(--of-accent-soft)]! rounded-lg! font-bold"
            >
              添加内容
            </Button>
          </div>

          <div className="space-y-3">
            {config.default_template.map((resource, index) => (
              <div
                key={index}
                className="grid grid-cols-1 md:grid-cols-[40px_120px_minmax(0,1fr)_auto] gap-3 items-start rounded-2xl border border-[var(--of-border)] bg-[var(--of-surface)] p-3 shadow-sm transition-shadow hover:shadow-md"
              >
                <div className="flex h-8 items-center justify-center rounded-lg bg-[var(--of-accent-soft)] text-xs font-bold text-[var(--of-accent)]">
                  {index + 1}
                </div>
                <Select
                  value={resource.resource_type}
                  onChange={(value) =>
                    updateGreetDefaultResource(index, {
                      resource_type: value as GreetResource["resource_type"],
                    })
                  }
                  options={GREET_RESOURCE_TYPE_OPTIONS.map((option) => ({
                    ...option,
                    disabled:
                      option.value === "LLM" &&
                      greetTemplateHasLlm &&
                      resource.resource_type !== "LLM",
                  }))}
                />
                <ResourceContentEditor
                  resource={resource}
                  textPlaceholder="输入默认打招呼文本"
                  onImagePathChange={(path) =>
                    updateGreetDefaultResource(index, { content: path })
                  }
                  onContentChange={(content) =>
                    updateGreetDefaultResource(index, { content })
                  }
                />
                <div className="flex items-center justify-self-end rounded-xl border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-1 shadow-inner">
                  <div className="flex items-center gap-0.5 pr-1">
                    <Button
                      type="text"
                      title="上移"
                      aria-label={`上移第 ${index + 1} 条打招呼内容`}
                      icon={<ArrowUpOutlined />}
                      disabled={index === 0}
                      onClick={() => moveGreetDefaultResource(index, -1)}
                      className="h-8! w-8! min-w-8! rounded-lg! p-0! text-[var(--of-text-secondary)]! hover:bg-[var(--of-surface)]! hover:shadow-sm!"
                    />
                    <Button
                      type="text"
                      title="下移"
                      aria-label={`下移第 ${index + 1} 条打招呼内容`}
                      icon={<ArrowDownOutlined />}
                      disabled={index === config.default_template.length - 1}
                      onClick={() => moveGreetDefaultResource(index, 1)}
                      className="h-8! w-8! min-w-8! rounded-lg! p-0! text-[var(--of-text-secondary)]! hover:bg-[var(--of-surface)]! hover:shadow-sm!"
                    />
                  </div>
                  <div className="h-5 w-px bg-[var(--of-border)]" />
                  <Button
                    title={resource.enabled === false ? "启用发送" : "停用发送"}
                    aria-label={`${
                      resource.enabled === false ? "启用" : "停用"
                    }第 ${index + 1} 条打招呼内容`}
                    type="text"
                    className={
                      resource.enabled === false
                        ? "mx-1! h-8! w-8! min-w-8! rounded-lg! p-0! text-[var(--of-text-secondary)]! hover:bg-[var(--of-surface)]!"
                        : "mx-1! h-8! w-8! min-w-8! rounded-lg! bg-emerald-500/12! p-0! text-emerald-500! hover:bg-emerald-500/20!"
                    }
                    icon={
                      resource.enabled === false ? (
                        <EyeInvisibleOutlined />
                      ) : (
                        <EyeOutlined />
                      )
                    }
                    onClick={() =>
                      updateGreetDefaultResource(index, {
                        enabled: resource.enabled === false,
                      })
                    }
                  />
                  <div className="h-5 w-px bg-[var(--of-border)]" />
                  <Button
                    type="text"
                    title="删除"
                    aria-label={`删除第 ${index + 1} 条打招呼内容`}
                    danger
                    icon={<DeleteOutlined />}
                    onClick={() => removeGreetDefaultResource(index)}
                    className="ml-1! h-8! w-8! min-w-8! rounded-lg! p-0! hover:bg-red-500/12!"
                  />
                </div>
              </div>
            ))}

            {config.default_template.length === 0 && (
              <div className="py-10 rounded-2xl border border-dashed border-slate-300 bg-slate-50 flex items-center justify-center">
                <Empty
                  image={Empty.PRESENTED_IMAGE_SIMPLE}
                  description={
                    <Text className="text-slate-400 font-bold uppercase tracking-widest text-[10px]">
                      暂未配置打招呼内容
                    </Text>
                  }
                />
              </div>
            )}
          </div>
        </div>
      </div>
    </Space>
  );
}
