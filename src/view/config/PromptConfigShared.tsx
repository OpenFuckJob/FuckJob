import { Button, Input, Space, Typography } from "antd";
import { open } from "@tauri-apps/plugin-dialog";
import type { ReplyResource } from "@/types/app-config";

const { Text } = Typography;

export interface PromptVariableItem {
  token: string;
  description: string;
}

const basePromptVariableItems: PromptVariableItem[] = [
  {
    token: "{{job_content}}",
    description: "当前职位信息，含标题、公司与岗位详情",
  },
];

const resumeContextVariableItem: PromptVariableItem = {
  token: "{{resume_context}}",
  description: "简历解析内容，需开启简历上下文",
};

export const buildCommonPromptVariables = (
  resumeEnabled: boolean,
): PromptVariableItem[] =>
  resumeEnabled
    ? [...basePromptVariableItems, resumeContextVariableItem]
    : basePromptVariableItems;

export const buildReplyPromptVariables = (
  resumeEnabled: boolean,
): PromptVariableItem[] => [
  {
    token: "{{job_content}}",
    description: "职位摘要，含标题、公司与薪资",
  },
  {
    token: "{{job_description}}",
    description: "岗位详情正文",
  },
  ...(resumeEnabled
    ? [
        {
          token: "{{resume_context}}",
          description: "简历解析内容，需开启简历上下文",
        },
      ]
    : []),
  {
    token: "{{background_context}}",
    description: "个人补充背景信息",
  },
  {
    token: "{{chat_history}}",
    description: "当前岗位沟通记录",
  },
  {
    token: "{{message_content}}",
    description: "招聘方最新发来的消息",
  },
];

export function PromptVariableGuide({
  items,
}: {
  items: PromptVariableItem[];
}) {
  return (
    <div className="mt-3 rounded-2xl border border-[var(--of-border)] bg-[var(--of-accent-soft)] p-4">
      <Text className="mb-3 block text-[10px] font-black uppercase tracking-[0.22em] text-[var(--of-accent)]">
        可用变量
      </Text>
      <div className="grid grid-cols-1 gap-3 xl:grid-cols-3">
        {items.map((item) => (
          <div
            key={item.token}
            className="rounded-xl border border-[var(--of-border)] bg-[var(--of-surface)] px-3 py-2"
          >
            <code className="font-mono text-[11px] font-bold text-emerald-500">
              {item.token}
            </code>
            <Text className="mt-1 block text-[11px] leading-5 text-[var(--of-text-secondary)]">
              {item.description}
            </Text>
          </div>
        ))}
      </div>
    </div>
  );
}

async function selectImagePath(onSelected: (path: string) => void) {
  const selected = await open({
    directory: false,
    multiple: false,
    filters: [
      {
        name: "图片文件",
        extensions: ["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"],
      },
    ],
  });

  if (typeof selected === "string") {
    onSelected(selected);
  }
}

export function ResourceContentEditor({
  resource,
  textPlaceholder,
  onImagePathChange,
  onContentChange,
}: {
  resource: ReplyResource;
  textPlaceholder: string;
  onImagePathChange: (path: string) => void;
  onContentChange: (content: string) => void;
}) {
  if (resource.resource_type === "Text") {
    return (
      <Input.TextArea
        rows={3}
        value={resource.content}
        placeholder={textPlaceholder}
        onChange={(e) => onContentChange(e.target.value)}
        className="font-mono text-sm"
      />
    );
  }

  if (resource.resource_type === "LLM") {
    return (
      <div className="flex h-8 items-center text-slate-400">
        <span className="text-xs tracking-wider">运行时由 AI 动态生成</span>
      </div>
    );
  }

  return (
    <Space.Compact className="w-full">
      <Input
        readOnly
        value={resource.content}
        placeholder="选择图片路径"
        className="font-mono text-sm"
      />
      <Button onClick={() => void selectImagePath(onImagePathChange)}>
        选择图片
      </Button>
    </Space.Compact>
  );
}
