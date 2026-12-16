import { useState } from "react";
import {
  Card,
  Button,
  Checkbox,
  Space,
  Typography,
  Modal,
  Radio,
  Descriptions,
  Divider,
  Alert,
  message as antdMessage,
} from "antd";
import {
  ExportOutlined,
  ImportOutlined,
  DatabaseOutlined,
  FileZipOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type {
  BackupStats,
  ExportManifest,
  ImportResultStats,
  ImportStrategy,
} from "@/types/data-management";

const { Title, Text } = Typography;

const EXTRA_BACKUP_STAT_ITEMS: ReadonlyArray<{
  key: keyof BackupStats;
  label: string;
}> = [
  { key: "manual_reviews_count", label: "待人工处理" },
  { key: "auto_reply_logs_count", label: "自动回复记录" },
  { key: "processed_job_ids_count", label: "已处理岗位" },
  { key: "company_history_count", label: "公司冷却记录" },
  { key: "llm_usage_records_count", label: "模型用量记录" },
  { key: "decision_audit_records_count", label: "决策审计" },
  { key: "task_history_records_count", label: "任务历史" },
];

function buildImportExtraSummary(stats: ImportResultStats): string[] {
  const items: string[] = [];
  const analysesTotal =
    stats.interview_analyses_added + stats.interview_analyses_updated;
  if (analysesTotal > 0) items.push(`岗位分析 ${analysesTotal} 条`);
  if (stats.user_resumes_added > 0) {
    items.push(`历史简历 ${stats.user_resumes_added} 个`);
  }
  const snapshotsTotal =
    (stats.job_profile_snapshots_added ?? 0) +
    (stats.job_profile_snapshots_updated ?? 0);
  if (snapshotsTotal > 0) items.push(`求职方案快照 ${snapshotsTotal} 个`);
  const manualReviewsTotal =
    (stats.manual_reviews_added ?? 0) + (stats.manual_reviews_updated ?? 0);
  if (manualReviewsTotal > 0) items.push(`待人工处理 ${manualReviewsTotal} 条`);
  if ((stats.auto_reply_logs_added ?? 0) > 0) {
    items.push(`自动回复记录 ${stats.auto_reply_logs_added} 条`);
  }
  if ((stats.processed_job_ids_added ?? 0) > 0) {
    items.push(`已处理岗位 ${stats.processed_job_ids_added} 条`);
  }
  const companyHistoryTotal =
    (stats.company_history_added ?? 0) + (stats.company_history_updated ?? 0);
  if (companyHistoryTotal > 0) {
    items.push(`公司冷却记录 ${companyHistoryTotal} 条`);
  }
  const llmUsageTotal =
    (stats.llm_usage_records_added ?? 0) +
    (stats.llm_usage_records_updated ?? 0);
  if (llmUsageTotal > 0) items.push(`模型用量记录 ${llmUsageTotal} 条`);
  if ((stats.decision_audit_records_added ?? 0) > 0) {
    items.push(`决策审计 ${stats.decision_audit_records_added} 条`);
  }
  if ((stats.task_history_records_added ?? 0) > 0) {
    items.push(`任务历史 ${stats.task_history_records_added} 条`);
  }
  return items;
}

function formatImportResultSummary(
  stats: ImportResultStats,
  strategy: ImportStrategy,
): string {
  const baseItems =
    strategy === "merge"
      ? [
          `新增岗位 ${stats.job_details_added} 条`,
          `更新岗位 ${stats.job_details_updated} 条`,
          `新增聊天记录 ${stats.chat_messages_added} 条`,
        ]
      : [
          `已恢复岗位 ${stats.job_details_added} 条`,
          `聊天记录 ${stats.chat_messages_added} 条`,
        ];
  return [...baseItems, ...buildImportExtraSummary(stats)].join(" · ");
}

export function DataManagementPanel({
  onConfigImported,
}: {
  onConfigImported?: () => Promise<void>;
} = {}) {
  const [includeConfig, setIncludeConfig] = useState(false);
  const [exporting, setExporting] = useState(false);

  const [inspecting, setInspecting] = useState(false);
  const [importing, setImporting] = useState(false);

  const [previewManifest, setPreviewManifest] = useState<ExportManifest | null>(
    null
  );
  const [selectedFilePath, setSelectedFilePath] = useState<string>("");
  const [importStrategy, setImportStrategy] = useState<ImportStrategy>("merge");
  const [importConfig, setImportConfig] = useState(false);
  const [modalVisible, setModalVisible] = useState(false);
  const [lastImportSummary, setLastImportSummary] = useState<string | null>(
    null
  );
  const [messageApi, messageContextHolder] = antdMessage.useMessage();

  const handleExport = async () => {
    try {
      const now = new Date();
      const dateStr = `${now.getFullYear()}${String(now.getMonth() + 1).padStart(
        2,
        "0"
      )}${String(now.getDate()).padStart(2, "0")}_${String(
        now.getHours()
      ).padStart(2, "0")}${String(now.getMinutes()).padStart(2, "0")}`;
      const defaultPath = `offerflow_backup_${dateStr}.fjbackup`;

      const targetPath = await save({
        defaultPath,
        filters: [
          {
            name: "OfferFlow 备份文件",
            extensions: ["fjbackup", "zip"],
          },
        ],
      });

      if (!targetPath) return;

      setExporting(true);
      const res = await invoke<CommandResult<ExportManifest>>(
        "export_data_bundle",
        {
          path: targetPath,
          includeConfig,
        }
      );

      if (!res.success || !res.data) {
        throw new Error(commandErrorMessage(res.error, "导出数据失败"));
      }

      messageApi.success(
        `数据打包导出成功！包含 ${res.data.stats.job_details_count} 条岗位数据。`
      );
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      messageApi.error(`导出数据失败: ${msg}`);
    } finally {
      setExporting(false);
    }
  };

  const handleSelectImportFile = async () => {
    try {
      const filePath = await open({
        multiple: false,
        directory: false,
        filters: [
          {
            name: "OfferFlow 备份文件",
            extensions: ["fjbackup", "zip"],
          },
        ],
      });

      if (!filePath || Array.isArray(filePath)) return;

      setInspecting(true);
      const res = await invoke<CommandResult<ExportManifest>>(
        "inspect_data_bundle",
        {
          path: filePath,
        }
      );

      if (!res.success || !res.data) {
        throw new Error(commandErrorMessage(res.error, "读取备份文件失败"));
      }

      setSelectedFilePath(filePath);
      setPreviewManifest(res.data);
      setImportConfig(res.data.includes_config);
      setModalVisible(true);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      messageApi.error(`读取备份文件失败: ${msg}`);
    } finally {
      setInspecting(false);
    }
  };

  const handleConfirmImport = async () => {
    if (!selectedFilePath) return;

    try {
      setImporting(true);
      const res = await invoke<CommandResult<ImportResultStats>>(
        "import_data_bundle",
        {
          path: selectedFilePath,
          strategy: importStrategy,
          importConfig,
        }
      );

      if (!res.success || !res.data) {
        throw new Error(commandErrorMessage(res.error, "数据导入失败"));
      }

      const stats = res.data;
      if (stats.config_imported) {
        await onConfigImported?.();
      }
      const summaryText = formatImportResultSummary(stats, importStrategy);
      setLastImportSummary(summaryText);
      messageApi.success(`数据导入恢复成功 · ${summaryText}`);
      setModalVisible(false);
      setPreviewManifest(null);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      messageApi.error(`数据导入失败: ${msg}`);
    } finally {
      setImporting(false);
    }
  };

  return (
    <Space orientation="vertical" size="large" style={{ width: "100%" }}>
      {messageContextHolder}
      <Card
        title={
          <Space>
            <DatabaseOutlined />
            <span>数据备份与恢复</span>
          </Space>
        }
      >
        <Space orientation="vertical" size="middle" style={{ width: "100%" }}>
          <div>
            <Title level={5}>数据导出</Title>
            <Space orientation="vertical" style={{ marginBottom: 12 }}>
              <Checkbox
                checked={includeConfig}
                onChange={(e) => setIncludeConfig(e.target.checked)}
              >
                <span title="包含求职方案、话术与岗位筛选规则">包含应用配置</span>
              </Checkbox>
            </Space>
            <div>
              <Button
                type="primary"
                icon={<ExportOutlined />}
                loading={exporting}
                onClick={handleExport}
              >
                导出备份
              </Button>
            </div>
          </div>

          <Divider />

          <div>
            <Title level={5}>数据导入</Title>
            <Button
              icon={<ImportOutlined />}
              loading={inspecting}
              onClick={handleSelectImportFile}
            >
              选择备份文件
            </Button>
            {lastImportSummary && (
              <Alert
                style={{ marginTop: 12 }}
                type="success"
                showIcon
                title="最近导入结果"
                description={lastImportSummary}
              />
            )}
          </div>
        </Space>
      </Card>

      <Modal
        title={
          <Space>
            <FileZipOutlined />
            <span>导入备份确认</span>
          </Space>
        }
        open={modalVisible}
        onCancel={() => setModalVisible(false)}
        onOk={handleConfirmImport}
        confirmLoading={importing}
        okText="确认导入"
        cancelText="取消"
        width={560}
      >
        {previewManifest && (
          <Space orientation="vertical" size="middle" style={{ width: "100%" }}>
            <Alert
              title="备份文件已解析"
              description={`${previewManifest.exported_at} · OfferFlow v${previewManifest.app_version}`}
              type="info"
              showIcon
            />

            <Descriptions title="备份内容" bordered size="small" column={2}>
              <Descriptions.Item label="已沟通岗位">
                {previewManifest.stats.job_details_count} 条
              </Descriptions.Item>
              <Descriptions.Item label="聊天记录">
                {previewManifest.stats.chat_messages_count} 条
              </Descriptions.Item>
              <Descriptions.Item label="岗位分析报告">
                {previewManifest.stats.interview_analyses_count} 条
              </Descriptions.Item>
              {previewManifest.stats.user_resumes_count > 0 && (
                <Descriptions.Item label="历史简历">
                  {previewManifest.stats.user_resumes_count} 个
                </Descriptions.Item>
              )}
              <Descriptions.Item label="求职方案快照">
                {previewManifest.stats.job_profile_snapshots_count ?? 0} 个
              </Descriptions.Item>
              {EXTRA_BACKUP_STAT_ITEMS.map(({ key, label }) => {
                const count = previewManifest.stats[key] ?? 0;
                if (count <= 0) return null;
                return (
                  <Descriptions.Item key={key} label={label}>
                    {count} 条
                  </Descriptions.Item>
                );
              })}
            </Descriptions>

            <Divider style={{ margin: "12px 0" }} />

            <div>
              <Text strong>导入策略</Text>
              <Radio.Group
                style={{ width: "100%", marginTop: 8 }}
                value={importStrategy}
                onChange={(e) => setImportStrategy(e.target.value)}
              >
                <Space orientation="vertical" style={{ width: "100%" }}>
                  <Radio value="merge">
                    <Text strong>智能合并</Text>
                    <div style={{ color: "var(--of-text-secondary)", paddingLeft: 24 }}>
                      保留较新记录，增量合并新增数据。
                    </div>
                  </Radio>
                  <Radio value="overwrite">
                    <Text strong type="danger">
                      覆盖恢复
                    </Text>
                    <Text type="danger" style={{ display: "block", paddingLeft: 24 }}>
                      清空本地现有记录并以备份内容替换，不可撤销。
                    </Text>
                  </Radio>
                </Space>
              </Radio.Group>
            </div>

            {previewManifest.includes_config && (
              <div style={{ marginTop: 8 }}>
                <Checkbox
                  checked={importConfig}
                  onChange={(e) => setImportConfig(e.target.checked)}
                >
                  <span title="包含求职方案、话术与筛选规则">同时恢复应用配置</span>
                </Checkbox>
              </div>
            )}
          </Space>
        )}
      </Modal>
    </Space>
  );
}
