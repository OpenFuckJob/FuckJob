import { useState } from "react";
import {
  Alert,
  Button,
  Form,
  Input,
  Modal,
  Space,
  Switch,
  Tag,
  Typography,
  message,
} from "antd";
import { FilePdfOutlined, ThunderboltOutlined } from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { ResumeConfig } from "@/types/app-config";
import type { ResumeBootstrapSuggestion } from "@/types/audit";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import { AiFeatureGate } from "@/components/AiFeatureGate";

const { Title, Text } = Typography;

export interface ResumeConfigSectionProps {
  config: ResumeConfig;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onSelectResumePdf: () => Promise<void>;
  onChange: (next: Partial<ResumeConfig>) => void;
  onApplyBootstrapSuggestion?: (suggestion: ResumeBootstrapSuggestion) => void;
}

export function ResumeConfigSection({
  config,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onSelectResumePdf,
  onChange,
  onApplyBootstrapSuggestion,
}: ResumeConfigSectionProps) {
  const [bootstrapping, setBootstrapping] = useState(false);
  const [previewSuggestion, setPreviewSuggestion] =
    useState<ResumeBootstrapSuggestion | null>(null);
  const [messageApi, messageContextHolder] = message.useMessage();
  const [modalApi, modalContextHolder] = Modal.useModal();

  const resumeText = config.resume_content?.trim() ?? "";
  const contentLength = config.resume_content?.length ?? 0;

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
      setPreviewSuggestion(result.data);
    } catch (error: unknown) {
      messageApi.error(
        error instanceof Error ? error.message : "从简历生成方案失败",
      );
    } finally {
      setBootstrapping(false);
    }
  };

  const handleConfirmApply = () => {
    if (!previewSuggestion) return;
    onApplyBootstrapSuggestion?.(previewSuggestion);
    setPreviewSuggestion(null);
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
        mask={{ closable: true }}
        okText="应用到当前方案"
        cancelText="取消"
        onOk={handleConfirmApply}
        onCancel={() => setPreviewSuggestion(null)}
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
    </Space>
  );
}
