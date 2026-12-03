import { Button, Form, Input, Space, Switch, Typography } from "antd";
import { FilePdfOutlined } from "@ant-design/icons";
import type { ResumeConfig } from "@/types/app-config";
import { AiFeatureGate } from "@/components/AiFeatureGate";

const { Title, Text } = Typography;

export interface ResumeConfigSectionProps {
  config: ResumeConfig;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onSelectResumePdf: () => Promise<void>;
  onChange: (next: Partial<ResumeConfig>) => void;
}

export function ResumeConfigSection({
  config,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onSelectResumePdf,
  onChange,
}: ResumeConfigSectionProps) {
  const contentLength = config.resume_content?.length ?? 0;

  return (
    <Space orientation="vertical" size="large" className="w-full">
      <Title
        level={4}
        className="text-slate-900! m-0! flex items-center gap-2"
      >
        <FilePdfOutlined className="text-sky-500" />
        简历配置
      </Title>

      <AiFeatureGate
        active={llmActive}
        configured={llmConfigured}
        onConfigure={onOpenLlmConfig}
      >
        <></>
      </AiFeatureGate>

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
