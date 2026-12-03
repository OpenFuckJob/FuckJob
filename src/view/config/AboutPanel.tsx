import { Button, Card, Divider, Space, Typography, message } from "antd";
import { InfoCircleOutlined, SyncOutlined } from "@ant-design/icons";
import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { isTauri } from "@tauri-apps/api/core";
import { openExternalUrl } from "@/lib/external-link";
import { useUpdater } from "@/lib/updater";
import { OfferFlowLogo } from "@/components/icons";

const { Title, Text } = Typography;

const GITHUB_REPO_URL = "https://github.com/OpenFuckJob/FuckJob";

export function AboutPanel() {
  const [version, setVersion] = useState("");
  const { checking, update, error, checkForUpdates } = useUpdater();
  const [messageApi, contextHolder] = message.useMessage();

  useEffect(() => {
    if (isTauri()) {
      void getVersion()
        .then((v) => setVersion(v))
        .catch((err) => console.warn("获取应用版本失败", err));
    }
  }, []);

  const updateStatusText = checking
    ? "正在检查更新…"
    : update
      ? `发现新版本 v${update.version}`
      : error
        ? `检查失败 · ${error}`
        : null;

  return (
    <Space orientation="vertical" size="large" className="w-full">
      {contextHolder}
      <Title level={4} className="text-slate-900! m-0! flex items-center gap-2">
        <InfoCircleOutlined className="text-indigo-500" />
        软件与更新
      </Title>

      <Divider className="!my-0 opacity-10" />

      <Card className="rounded-2xl border border-slate-200/80 bg-white/85 shadow-xs">
        <div className="flex flex-col gap-6 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex items-center gap-4">
            <OfferFlowLogo size={54} />
            <div>
              <div className="flex items-center gap-2">
                <Text className="text-lg font-bold tracking-tight text-slate-900">OfferFlow</Text>
                <span className="rounded-md bg-[var(--of-accent-soft)] px-2 py-0.5 text-xs font-semibold text-[var(--of-accent)]">
                  {version ? `v${version}` : "本地开发版"}
                </span>
              </div>
              {updateStatusText && (
                <Text
                  type={!checking && !update && error ? "danger" : undefined}
                  className={`mt-1 block text-xs ${!checking && !update && error ? "" : "text-slate-500"}`}
                >
                  {updateStatusText}
                </Text>
              )}
            </div>
          </div>

          <Button
            type="primary"
            icon={<SyncOutlined spin={checking} />}
            loading={checking}
            onClick={() => void checkForUpdates(true)}
            className="rounded-xl! h-10! font-semibold"
          >
            检查更新
          </Button>
        </div>
      </Card>

      <Card className="rounded-2xl border border-slate-200/80 bg-white/85 shadow-xs">
        <div className="flex flex-wrap gap-6 text-xs text-slate-500">
          <div>
            开源协议 · <Text className="font-semibold text-slate-700">Apache-2.0</Text>
          </div>
          <div>
            <a
              href={GITHUB_REPO_URL}
              rel="noopener noreferrer"
              onClick={(e) => {
                e.preventDefault();
                void openExternalUrl(GITHUB_REPO_URL).then((ok) => {
                  if (!ok) {
                    messageApi.warning("无法打开外部链接");
                  }
                });
              }}
              className="text-indigo-600 hover:underline font-medium"
            >
              GitHub 仓库
            </a>
          </div>
        </div>
      </Card>
    </Space>
  );
}
