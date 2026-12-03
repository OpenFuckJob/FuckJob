import { useEffect, useState } from "react";
import { Alert, Button, Form, Input, Space, Typography } from "antd";
import {
  CheckCircleOutlined,
  GlobalOutlined,
  InfoCircleOutlined,
  WarningOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import {
  DEFAULT_MAX_PARALLEL_TASKS,
  type BrowserConfig,
} from "@/types/app-config";
import type { CommandResult } from "@/types/command";
import type { BrowserEnvStatus } from "@/types/rpa";
import { NumberField } from "@/components/NumberField";

const { Title, Text } = Typography;

export interface BrowserConfigSectionProps {
  config: BrowserConfig;
  onChange: (next: Partial<BrowserConfig>) => void;
}

export function BrowserConfigSection({
  config,
  onChange,
}: BrowserConfigSectionProps) {
  const form = Form.useFormInstance();
  const [browserEnvStatus, setBrowserEnvStatus] =
    useState<BrowserEnvStatus | null>(null);

  useEffect(() => {
    let stale = false;
    invoke<CommandResult<BrowserEnvStatus>>("check_browser_env")
      .then((result) => {
        if (!stale && result.success && result.data) {
          setBrowserEnvStatus(result.data);
        }
      })
      .catch(() => {});
    return () => {
      stale = true;
    };
  }, [config]);

  const selectUserDataDir = async () => {
    const selected = await open({ directory: true, multiple: false });
    if (typeof selected === "string") {
      form?.setFieldValue(["browser_config", "user_data_dir"], selected);
      onChange({ user_data_dir: selected });
    }
  };

  const selectChromeExePath = async () => {
    const selected = await open({ directory: false, multiple: false });
    if (typeof selected === "string") {
      form?.setFieldValue(["browser_config", "chrome_exe_path"], selected);
      onChange({ chrome_exe_path: selected });
    }
  };

  return (
    <Space orientation="vertical" size="large" className="w-full">
      <Title
        level={4}
        className="text-slate-900! m-0! flex items-center gap-2"
      >
        <GlobalOutlined className="text-sky-500" />
        浏览器环境
      </Title>

      {browserEnvStatus && (
        <>
          {browserEnvStatus.browser_found ? (
            <Alert
              type="success"
              showIcon
              icon={<CheckCircleOutlined />}
              title="浏览器已就绪"
              description={
                <span>
                  {browserEnvStatus.browser_name} ·{" "}
                  <code className="text-xs bg-[var(--of-surface-subtle)] px-1.5 py-0.5 rounded">
                    {browserEnvStatus.browser_path}
                  </code>
                </span>
              }
            />
          ) : (
            <Alert
              type="warning"
              showIcon
              icon={<WarningOutlined />}
              title="未检测到浏览器"
              description={
                <div className="space-y-2">
                  <p className="m-0">
                    未找到 Chrome 或 Edge，请手动指定浏览器路径。
                  </p>
                  <div className="rounded-lg bg-amber-500/10 p-3 border border-amber-500/30">
                    <Text className="text-xs font-bold block mb-1.5 text-[var(--of-text)]">
                      <InfoCircleOutlined className="mr-1 text-amber-500" />
                      获取路径
                    </Text>
                    <Text className="text-xs block text-[var(--of-text-secondary)]">
                      在浏览器地址栏打开{" "}
                      <code className="bg-amber-500/15 px-1 rounded">
                        chrome://version
                      </code>{" "}
                      或{" "}
                      <code className="bg-amber-500/15 px-1 rounded">
                        edge://version
                      </code>
                      ，复制「可执行文件路径」粘贴到下方。
                    </Text>
                  </div>
                </div>
              }
            />
          )}

          {!browserEnvStatus.user_data_dir_ok && (
            <Alert
              type="error"
              showIcon
              title="用户数据目录未配置"
              description="请选择或输入用户数据目录，保存后将自动创建。"
            />
          )}
        </>
      )}

      <Form.Item label="用户数据目录">
        <Space.Compact style={{ width: "100%" }}>
          <Form.Item noStyle name={["browser_config", "user_data_dir"]}>
            <Input
              placeholder="选择或输入本地目录路径"
              onChange={(e) => onChange({ user_data_dir: e.target.value })}
            />
          </Form.Item>
          <Button onClick={() => void selectUserDataDir()}>选择目录</Button>
        </Space.Compact>
      </Form.Item>

      <Form.Item label="浏览器路径">
        <Space.Compact style={{ width: "100%" }}>
          <Form.Item noStyle name={["browser_config", "chrome_exe_path"]}>
            <Input
              placeholder="留空则自动检测"
              onChange={(e) =>
                onChange({ chrome_exe_path: e.target.value || null })
              }
            />
          </Form.Item>
          <Button onClick={() => void selectChromeExePath()}>选择文件</Button>
        </Space.Compact>
      </Form.Item>

      <Form.Item
        label="最大并行任务数"
        name={["browser_config", "max_parallel_tasks"]}
        tooltip="最多同时运行 1-3 个平台任务，同平台任务自动排队"
      >
        <NumberField
          min={1}
          max={3}
          precision={0}
          fallback={DEFAULT_MAX_PARALLEL_TASKS}
          style={{ width: "100%" }}
          title="最多同时运行 1-3 个平台任务，同平台任务自动排队"
          onChange={(value) => onChange({ max_parallel_tasks: value })}
        />
      </Form.Item>
    </Space>
  );
}
