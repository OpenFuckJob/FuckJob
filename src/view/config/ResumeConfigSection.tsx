import { useLayoutEffect, useRef, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Empty,
  Form,
  Input,
  Modal,
  Select,
  Space,
  Switch,
  Tag,
  Typography,
  message,
} from "antd";
import {
  DeleteOutlined,
  FilePdfOutlined,
  PlusOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type {
  ResumeConfig,
  ResumeRoutingRule,
  ResumeRoutingTarget,
} from "@/types/app-config";
import type { ResumeBootstrapSuggestion } from "@/types/audit";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import { AiFeatureGate } from "@/components/AiFeatureGate";

const { Title, Text } = Typography;

const ROUTING_TARGET_OPTIONS: Array<{
  value: ResumeRoutingTarget;
  label: string;
}> = [
  { value: "all", label: "标题与描述" },
  { value: "title", label: "仅岗位标题" },
  { value: "jd", label: "仅岗位描述" },
];

const ROUTING_PLATFORM_OPTIONS: Array<{
  value: "all" | "boss" | "liepin" | "51job";
  label: string;
}> = [
  { value: "all", label: "全部平台" },
  { value: "boss", label: "BOSS 直聘" },
  { value: "liepin", label: "猎聘" },
  { value: "51job", label: "前程无忧" },
];

function createRoutingRule(): ResumeRoutingRule {
  const id =
    typeof globalThis.crypto?.randomUUID === "function"
      ? globalThis.crypto.randomUUID()
      : `route-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
  return {
    id,
    name: "",
    enabled: true,
    keywords: [],
    match_target: "all",
    platform: null,
    target_resume_name: "",
  };
}

export interface ResumeConfigSectionProps {
  config: ResumeConfig;
  activeProfileId?: string;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onSelectResumePdf: () => Promise<void>;
  onChange: (next: Partial<ResumeConfig>) => void;
  onApplyBootstrapSuggestion?: (
    suggestion: ResumeBootstrapSuggestion,
    targetProfileId?: string,
  ) => void;
}

export function ResumeConfigSection({
  config,
  activeProfileId,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onSelectResumePdf,
  onChange,
  onApplyBootstrapSuggestion,
}: ResumeConfigSectionProps) {
  const [bootstrapping, setBootstrapping] = useState(false);
  const [previewState, setPreviewState] = useState<{
    suggestion: ResumeBootstrapSuggestion;
    targetProfileId?: string;
  } | null>(null);
  const previewSuggestion = previewState?.suggestion ?? null;
  const activeProfileIdRef = useRef(activeProfileId);
  useLayoutEffect(() => {
    activeProfileIdRef.current = activeProfileId;
  });
  const [messageApi, messageContextHolder] = message.useMessage();
  const [modalApi, modalContextHolder] = Modal.useModal();

  const resumeText = config.resume_content?.trim() ?? "";
  const contentLength = config.resume_content?.length ?? 0;
  const routingRules = config.attachment_routing_rules ?? [];

  const handleAddRoutingRule = () => {
    onChange({
      attachment_routing_rules: [...routingRules, createRoutingRule()],
    });
  };

  const handleUpdateRoutingRule = (
    ruleId: string,
    patch: Partial<ResumeRoutingRule>,
  ) => {
    onChange({
      attachment_routing_rules: routingRules.map((rule) =>
        rule.id === ruleId ? { ...rule, ...patch } : rule,
      ),
    });
  };

  const handleDeleteRoutingRule = (ruleId: string) => {
    onChange({
      attachment_routing_rules: routingRules.filter((rule) => rule.id !== ruleId),
    });
  };

  const handleBootstrapFromResume = async () => {
    if (!resumeText) return;
    if (!llmActive) {
      modalApi.confirm({
        title: "尚未启用 AI 模型",
        content: "请先在模型设置中配置并启用服务，即可根据简历自动生成求职方案。",
        okText: "前往配置",
        cancelText: "取消",
        centered: true,
        onOk: onOpenLlmConfig,
      });
      return;
    }

    const targetProfileId = activeProfileIdRef.current;
    setBootstrapping(true);
    try {
      const result = await invoke<CommandResult<ResumeBootstrapSuggestion>>(
        "bootstrap_profile_from_resume",
        { resumeContent: resumeText },
      );
      if (!result.success || !result.data) {
        messageApi.error(commandErrorMessage(result.error, "从简历生成方案失败"));
        return;
      }
      setPreviewState({ suggestion: result.data, targetProfileId });
    } catch (error: unknown) {
      messageApi.error(
        error instanceof Error ? error.message : "从简历生成方案失败",
      );
    } finally {
      setBootstrapping(false);
    }
  };

  const handleConfirmApply = () => {
    if (!previewState) return;
    if (previewState.targetProfileId !== undefined) {
      onApplyBootstrapSuggestion?.(
        previewState.suggestion,
        previewState.targetProfileId,
      );
    } else {
      onApplyBootstrapSuggestion?.(previewState.suggestion);
    }
    setPreviewState(null);
    messageApi.success("已应用 AI 生成的求职方案");
  };

  return (
    <Space orientation="vertical" size="large" className="w-full">
      {messageContextHolder}
      {modalContextHolder}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <Title
          level={4}
          className="text-slate-900! m-0! flex items-center gap-2"
        >
          <FilePdfOutlined className="text-sky-500" />
          简历配置
        </Title>
        <Button
          type="primary"
          icon={<ThunderboltOutlined />}
          loading={bootstrapping}
          disabled={!resumeText}
          title={resumeText ? "基于当前简历生成岗位词、关键词与开场白" : "请先上传或填写简历内容"}
          onClick={() => void handleBootstrapFromResume()}
        >
          从简历生成方案
        </Button>
      </div>

      <AiFeatureGate
        active={llmActive}
        configured={llmConfigured}
        onConfigure={onOpenLlmConfig}
      >
        <></>
      </AiFeatureGate>

      <Modal
        title="方案生成预览"
        open={previewSuggestion !== null}
        centered
        width={620}
        destroyOnHidden
        mask={{ closable: true }}
        okText="应用到当前方案"
        cancelText="取消"
        onOk={handleConfirmApply}
        onCancel={() => setPreviewState(null)}
      >
        {previewSuggestion && (
          <Space orientation="vertical" size={14} className="w-full">
            {previewSuggestion.summary?.trim() && (
              <Alert
                type="info"
                showIcon
                title={previewSuggestion.summary.trim()}
              />
            )}

            {previewSuggestion.suggested_profile_name?.trim() && (
              <div>
                <Text strong className="block mb-1 text-xs">
                  建议方案名
                </Text>
                <Text>{previewSuggestion.suggested_profile_name.trim()}</Text>
              </div>
            )}

            {previewSuggestion.target_queries.length > 0 && (
              <div>
                <Text strong className="block mb-1.5 text-xs">
                  目标岗位词 · {previewSuggestion.target_queries.length}
                </Text>
                <Space wrap size={6}>
                  {previewSuggestion.target_queries.map((query) => (
                    <Tag key={query} color="blue" style={{ margin: 0 }}>
                      {query}
                    </Tag>
                  ))}
                </Space>
              </div>
            )}

            {previewSuggestion.include_keywords.length > 0 && (
              <div>
                <Text strong className="block mb-1.5 text-xs">
                  加分关键词 · {previewSuggestion.include_keywords.length}
                </Text>
                <Space wrap size={6}>
                  {previewSuggestion.include_keywords.map((kw) => (
                    <Tag key={kw} color="green" style={{ margin: 0 }}>
                      {kw}
                    </Tag>
                  ))}
                </Space>
              </div>
            )}

            {previewSuggestion.exclude_keywords.length > 0 && (
              <div>
                <Text strong className="block mb-1.5 text-xs">
                  排除关键词 · {previewSuggestion.exclude_keywords.length}
                </Text>
                <Space wrap size={6}>
                  {previewSuggestion.exclude_keywords.map((kw) => (
                    <Tag key={kw} color="red" style={{ margin: 0 }}>
                      {kw}
                    </Tag>
                  ))}
                </Space>
              </div>
            )}

            {previewSuggestion.min_salary_k != null &&
              previewSuggestion.min_salary_k > 0 && (
                <div>
                  <Text strong className="block mb-1 text-xs">
                    最低月薪
                  </Text>
                  <Tag color="gold" style={{ margin: 0 }}>
                    {previewSuggestion.min_salary_k}K
                  </Tag>
                </div>
              )}

            {previewSuggestion.semantic_filter_intent?.trim() && (
              <div>
                <Text strong className="block mb-1 text-xs">
                  语义筛选意向
                </Text>
                <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-2.5 text-xs leading-6 whitespace-pre-wrap">
                  {previewSuggestion.semantic_filter_intent.trim()}
                </div>
              </div>
            )}

            {previewSuggestion.greeting_template?.trim() && (
              <div>
                <Text strong className="block mb-1 text-xs">
                  默认开场白
                </Text>
                <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-2.5 text-xs leading-6 whitespace-pre-wrap">
                  {previewSuggestion.greeting_template.trim()}
                </div>
              </div>
            )}
          </Space>
        )}
      </Modal>

      <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6">
        <div className="flex items-center justify-between gap-6">
          <Text className="text-slate-900 font-bold block">用于 AI 上下文</Text>
          <Form.Item
            name={["resume_config", "inject_llm_context"]}
            valuePropName="checked"
            className="!m-0"
          >
            <Switch
              aria-label="用于 AI 上下文"
              onChange={(value) => onChange({ inject_llm_context: value })}
            />
          </Form.Item>
        </div>
      </div>

      <Form.Item label="PDF 简历">
        <Space.Compact style={{ width: "100%" }}>
          <Form.Item noStyle name={["resume_config", "resume_path"]}>
            <Input readOnly placeholder="选择 PDF 简历文件" />
          </Form.Item>
          <Button onClick={() => void onSelectResumePdf()}>选择 PDF</Button>
        </Space.Compact>
      </Form.Item>

      <Form.Item
        label={
          contentLength > 0
            ? `简历内容 · ${contentLength.toLocaleString()} 字`
            : "简历内容"
        }
        name={["resume_config", "resume_content"]}
      >
        <Input.TextArea
          rows={16}
          placeholder="选择 PDF 后自动解析文本，也可直接编辑"
          onChange={(event) =>
            onChange({ resume_content: event.target.value || null })
          }
        />
      </Form.Item>

      <Form.Item
        label="猎聘附件简历名称"
        name={["resume_config", "liepin_attachment_resume_name"]}
      >
        <Input
          allowClear
          placeholder="例如：张三_测试开发工程师简历"
          title="优先按完整名称匹配，留空时自动匹配"
          onChange={(event) =>
            onChange({
              liepin_attachment_resume_name: event.target.value || null,
            })
          }
        />
      </Form.Item>

      <Form.Item
        label="BOSS 附件简历名称"
        name={["resume_config", "boss_attachment_resume_name"]}
      >
        <Input
          allowClear
          placeholder="例如：张三简历_后端工程师_2026.pdf"
          title="优先按完整名称含扩展名匹配，留空时自动匹配"
          onChange={(event) =>
            onChange({
              boss_attachment_resume_name: event.target.value || null,
            })
          }
        />
      </Form.Item>

      <Form.Item
        label="前程无忧简历名"
        name={["resume_config", "job51_resume_name"]}
      >
        <Input
          allowClear
          placeholder="例如：张三_后端开发简历"
          title="优先按简历名称匹配，留空时使用默认简历"
          onChange={(event) =>
            onChange({
              job51_resume_name: event.target.value || null,
            })
          }
        />
      </Form.Item>

      <div className="space-y-3">
        <div className="flex items-center justify-between gap-3">
          <Text strong className="text-slate-900">
            {routingRules.length > 0
              ? `按岗位自动选简历 · ${routingRules.length}`
              : "按岗位自动选简历"}
          </Text>
          <Button
            size="small"
            icon={<PlusOutlined />}
            onClick={handleAddRoutingRule}
          >
            新增规则
          </Button>
        </div>

        {routingRules.length === 0 ? (
          <div className="rounded-xl border border-dashed border-[var(--of-border)] bg-[var(--of-surface-subtle)] py-6">
            <Empty
              image={Empty.PRESENTED_IMAGE_SIMPLE}
              description="暂未配置规则"
            />
          </div>
        ) : (
          <Space orientation="vertical" size={10} className="w-full">
            {routingRules.map((rule) => (
              <Card
                key={rule.id}
                size="small"
                className="border-[var(--of-border)]! bg-[var(--of-surface)]!"
              >
                <Space orientation="vertical" size={10} className="w-full">
                  <div className="flex items-center gap-2">
                    <Input
                      size="small"
                      aria-label="规则名称"
                      placeholder="规则名称，如：前端方向"
                      value={rule.name}
                      onChange={(event) =>
                        handleUpdateRoutingRule(rule.id, {
                          name: event.target.value,
                        })
                      }
                    />
                    <Switch
                      size="small"
                      aria-label="启用路由规则"
                      checked={rule.enabled}
                      onChange={(checked) =>
                        handleUpdateRoutingRule(rule.id, { enabled: checked })
                      }
                    />
                    <Button
                      size="small"
                      type="text"
                      danger
                      aria-label="删除路由规则"
                      icon={<DeleteOutlined />}
                      onClick={() => handleDeleteRoutingRule(rule.id)}
                    />
                  </div>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <div className="sm:col-span-2">
                      <Text className="mb-1 block text-xs text-[var(--of-text-secondary)]">
                        匹配关键词
                      </Text>
                      <Select
                        size="small"
                        mode="tags"
                        aria-label="匹配关键词"
                        placeholder="输入关键词，回车添加"
                        style={{ width: "100%" }}
                        value={rule.keywords}
                        onChange={(values: string[]) =>
                          handleUpdateRoutingRule(rule.id, {
                            keywords: mergeUniqueKeywords([], values),
                          })
                        }
                      />
                    </div>
                    <div>
                      <Text className="mb-1 block text-xs text-[var(--of-text-secondary)]">
                        匹配范围
                      </Text>
                      <Select
                        size="small"
                        aria-label="匹配范围"
                        style={{ width: "100%" }}
                        value={rule.match_target}
                        options={ROUTING_TARGET_OPTIONS}
                        onChange={(value: ResumeRoutingTarget) =>
                          handleUpdateRoutingRule(rule.id, {
                            match_target: value,
                          })
                        }
                      />
                    </div>
                    <div>
                      <Text className="mb-1 block text-xs text-[var(--of-text-secondary)]">
                        适用平台
                      </Text>
                      <Select
                        size="small"
                        aria-label="适用平台"
                        style={{ width: "100%" }}
                        value={rule.platform ?? "all"}
                        options={ROUTING_PLATFORM_OPTIONS}
                        onChange={(value: "all" | "boss" | "liepin" | "51job") =>
                          handleUpdateRoutingRule(rule.id, {
                            platform: value === "all" ? null : value,
                          })
                        }
                      />
                    </div>
                    <div className="sm:col-span-2">
                      <Text className="mb-1 block text-xs text-[var(--of-text-secondary)]">
                        目标简历名称
                      </Text>
                      <Input
                        size="small"
                        aria-label="目标简历名称"
                        placeholder="填写平台上的附件或在线简历名"
                        value={rule.target_resume_name}
                        onChange={(event) =>
                          handleUpdateRoutingRule(rule.id, {
                            target_resume_name: event.target.value,
                          })
                        }
                      />
                    </div>
                  </div>
                </Space>
              </Card>
            ))}
          </Space>
        )}
      </div>
    </Space>
  );
}
