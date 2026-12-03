import { useMemo, useRef, useState, type ChangeEvent } from "react";
import {
  Alert,
  Button,
  Dropdown,
  Input,
  Modal,
  Select,
  Space,
  Typography,
  message,
} from "antd";
import {
  CopyOutlined,
  DownloadOutlined,
  ImportOutlined,
  ShareAltOutlined,
  UploadOutlined,
} from "@ant-design/icons";
import {
  getGlobalCompanyBlacklist,
  type AppRuntimeConfig,
} from "@/types/app-config";
import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import { exportTextFile } from "@/lib/export-file";
import {
  exportSanitizedRulePack,
  parseBatchCompanyBlacklist,
} from "@/lib/rule-pack";

const { Text } = Typography;

export interface GlobalBlacklistSectionProps {
  config: AppRuntimeConfig;
  updateGlobalCompanyBlacklist: (companies: string[]) => void;
  importRulePack: (raw: string) => { ok: boolean; message: string };
}

export function GlobalBlacklistSection({
  config,
  updateGlobalCompanyBlacklist,
  importRulePack,
}: GlobalBlacklistSectionProps) {
  const [messageApi, contextHolder] = message.useMessage();
  const [batchModalOpen, setBatchModalOpen] = useState(false);
  const [batchDraft, setBatchDraft] = useState("");
  const [exportModalOpen, setExportModalOpen] = useState(false);
  const [exportedJson, setExportedJson] = useState("");
  const [importModalOpen, setImportModalOpen] = useState(false);
  const [importDraft, setImportDraft] = useState("");
  const [importError, setImportError] = useState<string | null>(null);

  const blacklistFileInputRef = useRef<HTMLInputElement>(null);
  const rulePackFileInputRef = useRef<HTMLInputElement>(null);

  const globalBlacklist = getGlobalCompanyBlacklist(config);

  const parsedBatchCompanies = useMemo(
    () => parseBatchCompanyBlacklist(batchDraft),
    [batchDraft],
  );

  const batchNewCount = useMemo(() => {
    if (parsedBatchCompanies.length === 0) return 0;
    const existingSet = new Set(
      globalBlacklist.map((item) => item.trim().toLowerCase()),
    );
    return parsedBatchCompanies.filter(
      (item) => !existingSet.has(item.toLowerCase()),
    ).length;
  }, [globalBlacklist, parsedBatchCompanies]);

  const handleBatchFileChange = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    try {
      const text = await file.text();
      setBatchDraft((prev) => (prev.trim() ? `${prev.trimEnd()}\n${text}` : text));
    } catch {
      messageApi.error("读取文件失败");
    }
  };

  const handleConfirmBatchImport = () => {
    if (parsedBatchCompanies.length === 0) return;
    const merged = mergeUniqueKeywords(globalBlacklist, parsedBatchCompanies);
    const added = Math.max(0, merged.length - globalBlacklist.length);
    updateGlobalCompanyBlacklist(merged);
    setBatchDraft("");
    setBatchModalOpen(false);
    messageApi.success(
      added > 0 ? `已新增 ${added} 家全局屏蔽公司` : "名单中的公司均已存在",
    );
  };

  const handleOpenExportPack = () => {
    const json = exportSanitizedRulePack(config);
    setExportedJson(json);
    setExportModalOpen(true);
    if (navigator.clipboard?.writeText) {
      void navigator.clipboard
        .writeText(json)
        .then(() => messageApi.success("已复制脱敏规则包"))
        .catch(() => {});
    }
  };

  const handleCopyExportedPack = () => {
    if (!exportedJson) return;
    if (!navigator.clipboard?.writeText) {
      messageApi.warning("剪贴板不可用，请下载文件");
      return;
    }
    void navigator.clipboard
      .writeText(exportedJson)
      .then(() => messageApi.success("已复制到剪贴板"))
      .catch(() => messageApi.error("复制失败"));
  };

  const handleDownloadExportedPack = async () => {
    if (!exportedJson) return;
    try {
      const status = await exportTextFile({
        defaultFilename: "offerflow-rule-pack.json",
        content: exportedJson,
        mimeType: "application/json;charset=utf-8",
        filters: [{ name: "JSON 文件", extensions: ["json"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出规则包");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出规则包失败");
    }
  };

  const handleExportBlacklistTxt = async () => {
    if (globalBlacklist.length === 0) return;
    try {
      const status = await exportTextFile({
        defaultFilename: "offerflow-company-blacklist.txt",
        content: `${globalBlacklist.join("\n")}\n`,
        mimeType: "text/plain;charset=utf-8",
        filters: [{ name: "文本文件", extensions: ["txt"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出屏蔽名单");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出屏蔽名单失败");
    }
  };

  const handleRulePackFileChange = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    try {
      const text = await file.text();
      setImportDraft(text);
      setImportError(null);
    } catch {
      setImportError("读取规则包文件失败");
    }
  };

  const handleConfirmImportPack = () => {
    const result = importRulePack(importDraft);
    if (!result.ok) {
      setImportError(result.message);
      return;
    }
    setImportError(null);
    setImportDraft("");
    setImportModalOpen(false);
    messageApi.success(result.message);
  };

  const filter = config.job_filter_config;
  const exportSummary = [
    `排除词 · ${filter.exclude_keywords.length}`,
    `公司屏蔽 · ${filter.company_exclude_keywords.length}`,
    `全局屏蔽 · ${globalBlacklist.length}`,
    `正则 · ${filter.regex_rules.length}`,
  ].join(" · ");

  return (
    <div>
      {contextHolder}
      <div className="mb-1.5 flex flex-wrap items-center justify-between gap-2">
        <Text strong className="text-xs">
          {globalBlacklist.length > 0
            ? `全局屏蔽公司 · ${globalBlacklist.length}`
            : "全局屏蔽公司"}
        </Text>
        <Space size={6}>
          <Button
            size="small"
            icon={<ImportOutlined />}
            onClick={() => setBatchModalOpen(true)}
          >
            批量导入
          </Button>
          <Dropdown
            trigger={["click"]}
            menu={{
              items: [
                {
                  key: "export-txt",
                  icon: <DownloadOutlined />,
                  label: "导出屏蔽名单",
                  disabled: globalBlacklist.length === 0,
                  onClick: () => void handleExportBlacklistTxt(),
                },
                {
                  key: "export",
                  icon: <DownloadOutlined />,
                  label: "导出脱敏规则包",
                  onClick: handleOpenExportPack,
                },
                {
                  key: "import",
                  icon: <UploadOutlined />,
                  label: "导入规则包",
                  onClick: () => {
                    setImportError(null);
                    setImportModalOpen(true);
                  },
                },
              ],
            }}
          >
            <Button size="small" icon={<ShareAltOutlined />}>
              规则包
            </Button>
          </Dropdown>
        </Space>
      </div>

      <Select
        mode="tags"
        style={{ width: "100%" }}
        placeholder="输入公司名后回车，所有求职方案与平台生效"
        title="全局生效：跨所有求职方案与平台自动跳过匹配的公司"
        tokenSeparators={[",", "，", "、", ";", "；"]}
        value={globalBlacklist}
        onChange={(values) => updateGlobalCompanyBlacklist(values)}
      />

      <input
        ref={blacklistFileInputRef}
        type="file"
        accept=".txt,.csv,text/plain,text/csv"
        className="hidden"
        aria-label="选择屏蔽公司名单文件"
        onChange={(event) => void handleBatchFileChange(event)}
      />

      <input
        ref={rulePackFileInputRef}
        type="file"
        accept=".json,application/json"
        className="hidden"
        aria-label="选择规则包文件"
        onChange={(event) => void handleRulePackFileChange(event)}
      />

      <Modal
        title="批量导入全局屏蔽公司"
        open={batchModalOpen}
        centered
        width={540}
        okText="合并导入"
        cancelText="取消"
        okButtonProps={{ disabled: parsedBatchCompanies.length === 0 }}
        onOk={handleConfirmBatchImport}
        onCancel={() => setBatchModalOpen(false)}
      >
        <Space orientation="vertical" size={12} style={{ width: "100%" }}>
          <div className="flex items-center justify-between gap-2">
            <Button
              size="small"
              icon={<UploadOutlined />}
              onClick={() => blacklistFileInputRef.current?.click()}
            >
              选择 .txt / .csv 文件
            </Button>
            {batchDraft.trim() && (
              <Text type="secondary" className="text-xs">
                已识别 {parsedBatchCompanies.length} 家 · 新增 {batchNewCount} 家
              </Text>
            )}
          </div>
          <Input.TextArea
            rows={7}
            value={batchDraft}
            placeholder="每行一家公司，或用逗号、顿号分隔，也支持 CSV 首列"
            onChange={(event) => setBatchDraft(event.target.value)}
          />
        </Space>
      </Modal>

      <Modal
        title="脱敏规则包"
        open={exportModalOpen}
        centered
        width={600}
        onCancel={() => setExportModalOpen(false)}
        footer={[
          <Button
            key="download"
            icon={<DownloadOutlined />}
            onClick={() => void handleDownloadExportedPack()}
          >
            下载文件
          </Button>,
          <Button
            key="copy"
            type="primary"
            icon={<CopyOutlined />}
            onClick={handleCopyExportedPack}
          >
            复制 JSON
          </Button>,
        ]}
      >
        <Space orientation="vertical" size={10} style={{ width: "100%" }}>
          <Text type="secondary" className="text-xs">
            {exportSummary}
          </Text>
          <Input.TextArea
            readOnly
            rows={12}
            value={exportedJson}
            className="font-mono text-xs"
          />
        </Space>
      </Modal>

      <Modal
        title="导入规则包"
        open={importModalOpen}
        centered
        width={600}
        okText="增量合并"
        cancelText="取消"
        okButtonProps={{ disabled: !importDraft.trim() }}
        onOk={handleConfirmImportPack}
        onCancel={() => {
          setImportModalOpen(false);
          setImportError(null);
        }}
      >
        <Space orientation="vertical" size={12} style={{ width: "100%" }}>
          <div>
            <Button
              size="small"
              icon={<UploadOutlined />}
              onClick={() => rulePackFileInputRef.current?.click()}
            >
              选择 .json 文件
            </Button>
          </div>
          {importError && <Alert type="error" showIcon title={importError} />}
          <Input.TextArea
            rows={10}
            value={importDraft}
            className="font-mono text-xs"
            placeholder="粘贴 OfferFlow 脱敏规则包 JSON，或从本地选择文件"
            onChange={(event) => {
              setImportDraft(event.target.value);
              if (importError) setImportError(null);
            }}
          />
        </Space>
      </Modal>
    </div>
  );
}
