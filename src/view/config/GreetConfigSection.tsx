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
  ArrowDownOutlined,
  ArrowUpOutlined,
  CommentOutlined,
  DeleteOutlined,
  EyeInvisibleOutlined,
  EyeOutlined,
  PlayCircleOutlined,
  PlusOutlined,
  ReloadOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { GreetConfig, GreetResource, GreetVariant } from "@/types/app-config";
import type { PromptPreviewResult } from "@/types/audit";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type { JobListItem } from "@/types/job-detail";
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

function formatVerdictMeta(verdict: string): { label: string; color: string } {
  const norm = verdict.trim().toLowerCase();
  if (norm === "passed" || norm === "accepted" || norm === "ok") {
    return { label: "通过", color: "green" };
  }
  if (norm === "template" || norm === "static") {
    return { label: "固定模板", color: "blue" };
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

export interface GreetConfigSectionProps {
  config: GreetConfig;
  activeProfileId?: string;
  resumeContextEnabled: boolean;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onOpenAgentTraces?: () => void;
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
  activeProfileId,
  resumeContextEnabled,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onOpenAgentTraces,
  updateGreet,
  updateGreetDefaultResource,
  addGreetDefaultResource,
  moveGreetDefaultResource,
  removeGreetDefaultResource,
}: GreetConfigSectionProps) {
  const [previewExpanded, setPreviewExpanded] = useState(false);
  const [jobs, setJobs] = useState<JobListItem[]>([]);
  const [jobsLoading, setJobsLoading] = useState(false);
  const [selectedJobId, setSelectedJobId] = useState<string | undefined>(undefined);
  const [selectedVariantId, setSelectedVariantId] = useState<string>("__default__");
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewResult, setPreviewResult] = useState<PromptPreviewResult | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [messageApi, contextHolder] = message.useMessage();

  const variants = config.variants ?? [];
  const variantIdsKey = variants.map((variant) => variant.id).join("\0");
  const greetTemplateHasLlm = config.default_template.some(
    (resource) => resource.resource_type === "LLM",
  );
  const greetTemplateHasEnabledLlm = config.default_template.some(
    (resource) =>
      resource.enabled !== false && resource.resource_type === "LLM",
  );
  const greetTemplateHasActiveImage = config.default_template.some(
    (resource) =>
      resource.resource_type === "Image" && resource.enabled !== false,
  );

  useEffect(() => {
    setSelectedVariantId("__default__");
    setPreviewResult(null);
    setPreviewError(null);
  }, [activeProfileId]);

  useEffect(() => {
    const validIds = new Set(variantIdsKey ? variantIdsKey.split("\0") : []);
    setSelectedVariantId((prev) =>
      prev === "__default__" || validIds.has(prev) ? prev : "__default__",
    );
    setPreviewResult(null);
    setPreviewError(null);
  }, [variantIdsKey]);

  const chosenVariant =
    selectedVariantId !== "__default__"
      ? variants.find((item) => item.id === selectedVariantId)
      : undefined;
  const defaultStaticText =
    config.default_template
      .find(
        (resource) =>
          resource.enabled !== false &&
          resource.resource_type === "Text" &&
          resource.content.trim().length > 0,
      )
      ?.content.trim() ?? null;
  const variantPrompt = chosenVariant?.reply_prompt?.trim() || null;
  const variantTemplateText = chosenVariant?.template_text?.trim() || null;
  const isStaticTemplateMode = !config.enable_llm || !greetTemplateHasEnabledLlm;
  const isTextOnlyVariant = Boolean(
    chosenVariant && variantTemplateText && !variantPrompt,
  );
  const staticPreviewTemplateText =
    isTextOnlyVariant || isStaticTemplateMode
      ? chosenVariant
        ? variantTemplateText ?? defaultStaticText
        : defaultStaticText
      : !llmActive && variantTemplateText
        ? variantTemplateText
        : null;
  const canRunStaticPreview = Boolean(staticPreviewTemplateText);
  const canRunPreview =
    Boolean(selectedJobId) &&
    (isStaticTemplateMode ? canRunStaticPreview : llmActive || canRunStaticPreview);

  const handleAddVariant = () => {
    const nextVariant: GreetVariant = {
      id: `variant-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      name: `变体 ${variants.length + 1}`,
      enabled: true,
      reply_prompt: null,
      template_text: null,
    };
    updateGreet({ variants: [...variants, nextVariant] });
  };

  const handleUpdateVariant = (id: string, patch: Partial<GreetVariant>) => {
    updateGreet({
      variants: variants.map((variant) =>
        variant.id === id ? { ...variant, ...patch } : variant,
      ),
    });
  };

  const handleRemoveVariant = (id: string) => {
    updateGreet({
      variants: variants.filter((variant) => variant.id !== id),
    });
    if (selectedVariantId === id) {
      setSelectedVariantId("__default__");
    }
  };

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
    const open = list.includes("greet-preview");
    setPreviewExpanded(open);
    if (open && jobs.length === 0) {
      void loadJobs();
    }
  };

  const handleRunPreview = async () => {
    if (!selectedJobId || !canRunPreview) return;
    setPreviewLoading(true);
    setPreviewError(null);
    try {
      const useStaticPreview = Boolean(staticPreviewTemplateText);
      const promptOverride = useStaticPreview
        ? null
        : variantPrompt || config.reply_prompt?.trim() || null;
      const templateTextOverride = useStaticPreview
        ? staticPreviewTemplateText
        : null;

      const result = await invoke<CommandResult<PromptPreviewResult>>(
        "preview_greet_prompt",
        {
          jobId: selectedJobId,
          promptOverride,
          templateTextOverride,
          profileId: activeProfileId ?? null,
        },
      );
      if (!result.success || !result.data) {
        setPreviewError(commandErrorMessage(result.error, "试跑开场白失败"));
        return;
      }
      setPreviewResult(result.data);
    } catch (error: unknown) {
      setPreviewError(error instanceof Error ? error.message : "试跑开场白失败");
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

        <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-4">
          <div className="flex items-center justify-between gap-3">
            <Text className="text-slate-900 font-bold block">
              {variants.length > 0
                ? `开场白 A/B 变体 · ${variants.length}`
                : "开场白 A/B 变体"}
            </Text>
            <Button
              type="text"
              icon={<PlusOutlined />}
              onClick={handleAddVariant}
              className="text-sky-500! hover:bg-[var(--of-accent-soft)]! rounded-lg! font-bold"
            >
              新增变体
            </Button>
          </div>

          {variants.length === 0 ? (
            <Empty
              image={Empty.PRESENTED_IMAGE_SIMPLE}
              description="暂未配置 A/B 变体"
            />
          ) : (
            <div className="space-y-3">
              {variants.map((variant, index) => (
                <Card
                  key={variant.id}
                  size="small"
                  className="bg-[var(--of-surface)]! border-[var(--of-border)]!"
                >
                  <div className="space-y-3">
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <Input
                        size="small"
                        aria-label={`变体 ${index + 1} 名称`}
                        value={variant.name}
                        placeholder="输入变体名称，如：技术栈直入"
                        style={{ maxWidth: 260 }}
                        onChange={(event) =>
                          handleUpdateVariant(variant.id, {
                            name: event.target.value,
                          })
                        }
                      />
                      <Space size={8}>
                        <Switch
                          size="small"
                          aria-label={`启用变体 ${index + 1}`}
                          checked={variant.enabled}
                          onChange={(enabled) =>
                            handleUpdateVariant(variant.id, { enabled })
                          }
                        />
                        <Button
                          type="text"
                          danger
                          size="small"
                          aria-label={`删除变体 ${index + 1}`}
                          icon={<DeleteOutlined />}
                          onClick={() => handleRemoveVariant(variant.id)}
                        />
                      </Space>
                    </div>

                    <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
                      <div>
                        <Text className="mb-1 block text-xs font-medium text-[var(--of-text-secondary)]">
                          AI 提示词
                        </Text>
                        <Input.TextArea
                          rows={3}
                          aria-label={`变体 ${index + 1} 提示词`}
                          value={variant.reply_prompt ?? ""}
                          placeholder="留空则沿用默认主动沟通提示词"
                          className="font-mono text-sm"
                          onChange={(event) =>
                            handleUpdateVariant(variant.id, {
                              reply_prompt: event.target.value || null,
                            })
                          }
                        />
                      </div>
                      <div>
                        <Text className="mb-1 block text-xs font-medium text-[var(--of-text-secondary)]">
                          固定话术
                        </Text>
                        <Input.TextArea
                          rows={3}
                          aria-label={`变体 ${index + 1} 固定话术`}
                          value={variant.template_text ?? ""}
                          placeholder="输入非 AI 模式或兜底发送的固定开场白"
                          className="text-sm"
                          onChange={(event) =>
                            handleUpdateVariant(variant.id, {
                              template_text: event.target.value || null,
                            })
                          }
                        />
                      </div>
                    </div>
                  </div>
                </Card>
              ))}
            </div>
          )}
        </div>

        <div className="rounded-2xl border border-slate-200/80 bg-white/85 overflow-hidden">
          <Collapse
            bordered={false}
            className="!bg-transparent"
            activeKey={previewExpanded ? ["greet-preview"] : []}
            onChange={handleTogglePreview}
            items={[
              {
                key: "greet-preview",
                label: (
                  <Text className="text-slate-900 font-bold">试跑预览</Text>
                ),
                children: (
                  <Space orientation="vertical" size={12} className="w-full">
                    <div className="flex flex-wrap items-center gap-2">
                      <Select
                        showSearch
                        optionFilterProp="label"
                        aria-label="选择试跑岗位"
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
                      {variants.length > 0 && (
                        <Select
                          aria-label="选择试跑变体"
                          value={selectedVariantId}
                          onChange={setSelectedVariantId}
                          style={{ width: 168 }}
                          options={[
                            {
                              value: "__default__",
                              label: config.enable_llm ? "默认提示词" : "默认话术",
                            },
                            ...variants.map((variant) => ({
                              value: variant.id,
                              label: variant.name.trim() || "未命名变体",
                            })),
                          ]}
                        />
                      )}
                      <Button
                        icon={<ReloadOutlined />}
                        loading={jobsLoading}
                        aria-label="刷新岗位列表"
                        onClick={() => void loadJobs()}
                      />
                      <Button
                        type="primary"
                        icon={<PlayCircleOutlined />}
                        loading={previewLoading}
                        disabled={!canRunPreview}
                        title={
                          !selectedJobId
                            ? "请先选择已收录岗位"
                            : !canRunPreview
                              ? isStaticTemplateMode
                                ? "请先填写固定话术"
                                : "请先启用 AI 模型或配置固定话术"
                              : "只读试跑，不实际发送给招聘方"
                        }
                        onClick={() => void handleRunPreview()}
                      >
                        试跑开场白
                      </Button>
                    </div>

                    {previewError && (
                      <Alert type="error" showIcon title={previewError} />
                    )}

                    {previewResult && (
                      <div className="rounded-xl border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-4 space-y-2.5">
                        <div className="flex flex-wrap items-center gap-2">
                          <Tag
                            color={formatVerdictMeta(previewResult.verdict).color}
                            style={{ margin: 0 }}
                          >
                            {formatVerdictMeta(previewResult.verdict).label}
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
                        <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface)] p-3 text-sm leading-6 whitespace-pre-wrap">
                          {previewResult.output || "无生成内容"}
                        </div>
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
      </div>
    </Space>
  );
}
