import { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Drawer,
  Empty,
  Segmented,
  Select,
  Space,
  Table,
  Tag,
  Typography,
  message,
} from "antd";
import { CopyOutlined, DownloadOutlined, ThunderboltOutlined } from "@ant-design/icons";
import type { ColumnsType } from "antd/es/table";
import { invoke } from "@tauri-apps/api/core";
import { copyTextToClipboard } from "../../lib/clipboard";
import { exportTextFile } from "../../lib/export-file";
import {
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import { commandErrorMessage, type CommandResult } from "../../types/command";
import type { JobListItem, JobPipelineStage, OfferPackage } from "../../types/job-detail";

export interface OfferAdviceDimension {
  dimension: string;
  winner_company: string;
  analysis: string;
}

export interface OfferAssessment {
  job_id: string;
  company_name: string;
  pros: string[];
  cons: string[];
  risk_flags: string[];
}

export interface OfferAdvisorReport {
  recommended_job_id: string;
  summary: string;
  dimensions: OfferAdviceDimension[];
  offer_assessments: OfferAssessment[];
  negotiation_strategy: string[];
  counter_offer_script: string;
  deadline_reminders: string[];
}

export interface OfferComparisonDrawerProps {
  open: boolean;
  onClose: () => void;
  jobs: JobListItem[];
  analyses: Record<string, InterviewJobAnalysis>;
  onInspectJob: (job: JobListItem) => void;
}

export type OfferComparisonSortMode = "annual_desc" | "match_desc" | "deadline_asc";

export interface OfferDeadlineInfo {
  raw: string;
  timestampMs: number | null;
  daysLeft: number | null;
  urgency: "overdue" | "urgent" | "normal" | "none";
  label: string;
}

export interface OfferComparisonRow {
  key: string;
  job: JobListItem;
  baseMonthlyK: number | null;
  months: number | null;
  annualWan: number | null;
  bonusNote: string;
  equityNote: string;
  signOnNote: string;
  commuteNote: string;
  deadline: OfferDeadlineInfo;
  matchScore: number | null;
  isPreliminaryMatch: boolean;
}

const DAY_MS = 86_400_000;

const SORT_OPTIONS: Array<{ label: string; value: OfferComparisonSortMode }> = [
  { label: "年包优先", value: "annual_desc" },
  { label: "匹配优先", value: "match_desc" },
  { label: "截止优先", value: "deadline_asc" },
];

function resolveEffectiveStageLocal(job: JobListItem): JobPipelineStage {
  if (job.effective_stage) return job.effective_stage;
  if (job.pipeline_stage) return job.pipeline_stage;
  if (job.communication_status === "rejected") return "rejected";
  if (job.communication_status === "interview_invited") return "interview_scheduled";
  if (
    job.communication_status === "replied" ||
    job.is_reply ||
    (job.unread_count ?? 0) > 0
  ) {
    return "replied";
  }
  if (job.is_send_resume) return "applied";
  return "pending";
}

export function hasOfferPackage(pkg?: OfferPackage | null): boolean {
  if (!pkg) return false;
  if (typeof pkg.base_monthly_k === "number" && Number.isFinite(pkg.base_monthly_k) && pkg.base_monthly_k > 0) {
    return true;
  }
  if (typeof pkg.months === "number" && Number.isFinite(pkg.months) && pkg.months > 0) {
    return true;
  }
  return Boolean(
    pkg.bonus_note?.trim() ||
      pkg.equity_note?.trim() ||
      pkg.sign_on_note?.trim() ||
      pkg.commute_note?.trim() ||
      pkg.deadline?.trim(),
  );
}

export function calcAnnualPackageWan(pkg?: OfferPackage | null): number | null {
  if (!pkg) return null;
  const base = pkg.base_monthly_k;
  const months = pkg.months;
  if (
    typeof base === "number" &&
    Number.isFinite(base) &&
    base > 0 &&
    typeof months === "number" &&
    Number.isFinite(months) &&
    months > 0
  ) {
    return Number(((base * months) / 10).toFixed(1));
  }
  return null;
}

export function getJobMatchScore(
  job: JobListItem,
  analysis?: InterviewJobAnalysis,
): { score: number | null; isPreliminary: boolean } {
  if (analysis && hasCompletedAnalysisScore(analysis) && Number.isFinite(analysis.match_score)) {
    return { score: analysis.match_score, isPreliminary: false };
  }
  if (typeof job.pre_match_score === "number" && Number.isFinite(job.pre_match_score)) {
    return { score: job.pre_match_score, isPreliminary: true };
  }
  return { score: null, isPreliminary: false };
}

function parseLocalCalendarDate(raw: string): Date | null {
  const ymd = /^(\d{4})[-/.年](\d{1,2})[-/.月](\d{1,2})[日号]?$/.exec(raw);
  if (ymd) {
    const year = Number(ymd[1]);
    const month = Number(ymd[2]);
    const day = Number(ymd[3]);
    const dt = new Date(year, month - 1, day, 0, 0, 0, 0);
    if (
      !Number.isNaN(dt.getTime()) &&
      dt.getFullYear() === year &&
      dt.getMonth() === month - 1 &&
      dt.getDate() === day
    ) {
      return dt;
    }
    return null;
  }
  const parsedMs = Date.parse(raw);
  if (!Number.isFinite(parsedMs)) return null;
  const dt = new Date(parsedMs);
  return new Date(dt.getFullYear(), dt.getMonth(), dt.getDate(), 0, 0, 0, 0);
}

export function getOfferDeadlineInfo(
  deadline?: string | null,
  now: Date = new Date(),
): OfferDeadlineInfo {
  const raw = (deadline ?? "").trim();
  if (!raw) {
    return { raw: "", timestampMs: null, daysLeft: null, urgency: "none", label: "-" };
  }

  const targetDay = parseLocalCalendarDate(raw);
  if (!targetDay) {
    return { raw, timestampMs: null, daysLeft: null, urgency: "none", label: raw };
  }

  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 0, 0, 0, 0);
  const daysLeft = Math.round((targetDay.getTime() - todayStart.getTime()) / DAY_MS);

  if (daysLeft < 0) {
    return {
      raw,
      timestampMs: targetDay.getTime(),
      daysLeft,
      urgency: "overdue",
      label: `已逾期 ${Math.abs(daysLeft)} 天`,
    };
  }
  if (daysLeft === 0) {
    return {
      raw,
      timestampMs: targetDay.getTime(),
      daysLeft,
      urgency: "urgent",
      label: "今日截止",
    };
  }
  if (daysLeft <= 3) {
    return {
      raw,
      timestampMs: targetDay.getTime(),
      daysLeft,
      urgency: "urgent",
      label: `剩余 ${daysLeft} 天`,
    };
  }
  return {
    raw,
    timestampMs: targetDay.getTime(),
    daysLeft,
    urgency: "normal",
    label: `剩余 ${daysLeft} 天`,
  };
}

export function buildOfferComparisonRows(
  jobs: JobListItem[],
  analyses: Record<string, InterviewJobAnalysis>,
  sortMode: OfferComparisonSortMode,
  now: Date = new Date(),
): OfferComparisonRow[] {
  const rows: OfferComparisonRow[] = jobs
    .filter(
      (job) =>
        resolveEffectiveStageLocal(job) === "offer" || hasOfferPackage(job.offer_package),
    )
    .map((job) => {
      const pkg = job.offer_package ?? null;
      const baseMonthlyK =
        typeof pkg?.base_monthly_k === "number" &&
        Number.isFinite(pkg.base_monthly_k) &&
        pkg.base_monthly_k > 0
          ? pkg.base_monthly_k
          : null;
      const months =
        typeof pkg?.months === "number" && Number.isFinite(pkg.months) && pkg.months > 0
          ? pkg.months
          : null;
      const annualWan = calcAnnualPackageWan(pkg);
      const match = getJobMatchScore(job, analyses[job.id]);
      return {
        key: job.id,
        job,
        baseMonthlyK,
        months,
        annualWan,
        bonusNote: pkg?.bonus_note?.trim() || "",
        equityNote: pkg?.equity_note?.trim() || "",
        signOnNote: pkg?.sign_on_note?.trim() || "",
        commuteNote: pkg?.commute_note?.trim() || "",
        deadline: getOfferDeadlineInfo(pkg?.deadline, now),
        matchScore: match.score,
        isPreliminaryMatch: match.isPreliminary,
      };
    });

  rows.sort((a, b) => {
    if (sortMode === "annual_desc") {
      const diff = (b.annualWan ?? -1) - (a.annualWan ?? -1);
      if (diff !== 0) return diff;
      const matchDiff = (b.matchScore ?? -1) - (a.matchScore ?? -1);
      if (matchDiff !== 0) return matchDiff;
      return (a.deadline.timestampMs ?? Infinity) - (b.deadline.timestampMs ?? Infinity);
    }
    if (sortMode === "match_desc") {
      const matchDiff = (b.matchScore ?? -1) - (a.matchScore ?? -1);
      if (matchDiff !== 0) return matchDiff;
      return (b.annualWan ?? -1) - (a.annualWan ?? -1);
    }
    const deadlineDiff =
      (a.deadline.timestampMs ?? Infinity) - (b.deadline.timestampMs ?? Infinity);
    if (deadlineDiff !== 0) return deadlineDiff;
    return (b.annualWan ?? -1) - (a.annualWan ?? -1);
  });

  return rows;
}

const SORT_LABELS: Record<OfferComparisonSortMode, string> = {
  annual_desc: "年包优先",
  match_desc: "匹配优先",
  deadline_asc: "截止优先",
};

function escapeMarkdownCell(value: string): string {
  return value.replace(/\|/g, "\\|").replace(/\r?\n/g, " ").trim() || "-";
}

export function buildOfferComparisonFilename(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `offerflow-offers-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}.md`;
}

export function formatOfferComparisonMarkdown(
  rows: OfferComparisonRow[],
  sortMode: OfferComparisonSortMode,
): string {
  const lines: string[] = [
    `# Offer 对比 · ${rows.length} 份`,
    "",
    `排序方式：${SORT_LABELS[sortMode]}`,
    "",
    "| 公司 | 岗位 | 月薪 × 月数 | 预估年包 | 年终奖 | 期权股票 | 签字费 | 通勤情况 | 截止日期 | 匹配度 |",
    "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
  ];

  for (const row of rows) {
    const baseMonths =
      row.baseMonthlyK !== null && row.months !== null
        ? `${row.baseMonthlyK}K × ${row.months}`
        : row.baseMonthlyK !== null
          ? `${row.baseMonthlyK}K × -`
          : row.months !== null
            ? `- × ${row.months}`
            : "-";
    const annual = row.annualWan !== null ? `${row.annualWan.toFixed(1)} 万` : "-";
    const deadline = !row.deadline.raw
      ? "-"
      : row.deadline.daysLeft !== null
        ? `${row.deadline.raw} · ${row.deadline.label}`
        : row.deadline.raw;
    const match =
      row.matchScore === null
        ? "-"
        : row.isPreliminaryMatch
          ? `初筛 ${row.matchScore}`
          : `${row.matchScore} 分`;

    const cells = [
      row.job.company_name || "未知公司",
      row.job.title,
      baseMonths,
      annual,
      row.bonusNote || "-",
      row.equityNote || "-",
      row.signOnNote || "-",
      row.commuteNote || "-",
      deadline,
      match,
    ].map(escapeMarkdownCell);

    lines.push(`| ${cells.join(" | ")} |`);
  }

  return lines.join("\n");
}

export default function OfferComparisonDrawer({
  open,
  onClose,
  jobs,
  analyses,
  onInspectJob,
}: OfferComparisonDrawerProps) {
  const [sortMode, setSortMode] = useState<OfferComparisonSortMode>("annual_desc");
  const [exportingMarkdown, setExportingMarkdown] = useState(false);
  const [selectedTargetJobId, setSelectedTargetJobId] = useState<string | null>(null);
  const [adviceLoading, setAdviceLoading] = useState(false);
  const [adviceReport, setAdviceReport] = useState<OfferAdvisorReport | null>(null);
  const [adviceError, setAdviceError] = useState<string | null>(null);
  const reqSeqRef = useRef(0);
  const [messageApi, messageContextHolder] = message.useMessage();

  const rows = useMemo(
    () => buildOfferComparisonRows(jobs, analyses, sortMode),
    [analyses, jobs, sortMode],
  );

  const offerJobIdsKey = useMemo(
    () => [...rows.map((row) => row.job.id)].sort().join("|"),
    [rows],
  );

  const effectiveTargetJobId = useMemo(() => {
    if (selectedTargetJobId && rows.some((row) => row.job.id === selectedTargetJobId)) {
      return selectedTargetJobId;
    }
    return rows[0]?.job.id ?? null;
  }, [rows, selectedTargetJobId]);

  const targetOfferOptions = useMemo(
    () =>
      rows.map((row) => ({
        value: row.job.id,
        label: `${row.job.company_name || "未知公司"} · ${row.job.title}`,
      })),
    [rows],
  );

  useEffect(() => {
    reqSeqRef.current += 1;
    setAdviceLoading(false);
    setAdviceReport(null);
    setAdviceError(null);
    if (!open) {
      setSelectedTargetJobId(null);
    }
  }, [open, offerJobIdsKey]);

  const recommendedCompany = useMemo(() => {
    if (!adviceReport) return "";
    const matchedRow = rows.find((row) => row.job.id === adviceReport.recommended_job_id);
    if (matchedRow?.job.company_name) return matchedRow.job.company_name;
    const matchedAssessment = adviceReport.offer_assessments.find(
      (item) => item.job_id === adviceReport.recommended_job_id,
    );
    return matchedAssessment?.company_name || "";
  }, [adviceReport, rows]);

  const summary = useMemo(() => {
    const annualValues = rows
      .map((row) => row.annualWan)
      .filter((val): val is number => val !== null);
    const matchValues = rows
      .map((row) => row.matchScore)
      .filter((val): val is number => val !== null);
    const deadlineRows = rows
      .filter((row) => row.deadline.timestampMs !== null)
      .sort((a, b) => (a.deadline.timestampMs ?? Infinity) - (b.deadline.timestampMs ?? Infinity));

    const maxAnnualRow =
      rows
        .filter((row) => row.annualWan !== null)
        .sort((a, b) => (b.annualWan ?? -1) - (a.annualWan ?? -1))[0] ?? null;
    const maxAnnualWan = maxAnnualRow?.annualWan ?? null;
    const maxMatchRow =
      rows
        .filter((row) => row.matchScore !== null)
        .sort((a, b) => (b.matchScore ?? -1) - (a.matchScore ?? -1))[0] ?? null;
    const maxMatchScore = maxMatchRow?.matchScore ?? null;
    const nearestDeadline = deadlineRows[0] ?? null;

    return {
      maxAnnualWan,
      maxAnnualCompany: maxAnnualRow?.job.company_name || "",
      comparableAnnualCount: annualValues.length,
      maxMatchScore,
      maxMatchCompany: maxMatchRow?.job.company_name || "",
      comparableMatchCount: matchValues.length,
      nearestDeadline,
    };
  }, [rows]);

  const columns: ColumnsType<OfferComparisonRow> = [
    {
      title: "岗位",
      key: "job",
      fixed: "left",
      width: 210,
      render: (_: unknown, row: OfferComparisonRow) => (
        <div className="offer-compare-job-cell">
          <div className="offer-compare-company">{row.job.company_name || "未知公司"}</div>
          <div className="offer-compare-title" title={row.job.title}>
            {row.job.title}
          </div>
        </div>
      ),
    },
    {
      title: "匹配度",
      key: "match",
      width: 120,
      render: (_: unknown, row: OfferComparisonRow) => {
        if (row.matchScore === null) return "-";
        const isBest =
          summary.comparableMatchCount >= 2 && row.matchScore === summary.maxMatchScore;
        const color =
          row.matchScore >= 80 ? "green" : row.matchScore >= 60 ? "gold" : "red";
        return (
          <div className="offer-compare-metric-cell">
            <Tag color={color} style={{ margin: 0 }}>
              {row.isPreliminaryMatch ? `初筛 ${row.matchScore}` : `${row.matchScore} 分`}
            </Tag>
            {isBest && (
              <Tag color="green" style={{ margin: 0 }}>
                最高匹配
              </Tag>
            )}
          </div>
        );
      },
    },
    {
      title: "月薪",
      key: "base",
      width: 84,
      render: (_: unknown, row: OfferComparisonRow) =>
        row.baseMonthlyK !== null ? `${row.baseMonthlyK}K` : "-",
    },
    {
      title: "薪资月数",
      key: "months",
      width: 92,
      render: (_: unknown, row: OfferComparisonRow) =>
        row.months !== null ? `${row.months} 个月` : "-",
    },
    {
      title: "预估年包",
      key: "annual",
      width: 132,
      render: (_: unknown, row: OfferComparisonRow) => {
        if (row.annualWan === null) return "-";
        const isBest =
          summary.comparableAnnualCount >= 2 && row.annualWan === summary.maxAnnualWan;
        return (
          <div className="offer-compare-metric-cell">
            <span className="offer-compare-annual">{row.annualWan.toFixed(1)} 万</span>
            {isBest && (
              <Tag color="gold" style={{ margin: 0 }}>
                最高年包
              </Tag>
            )}
          </div>
        );
      },
    },
    {
      title: "年终奖",
      dataIndex: "bonusNote",
      key: "bonusNote",
      width: 130,
      render: (val: string) => val || "-",
    },
    {
      title: "期权股票",
      dataIndex: "equityNote",
      key: "equityNote",
      width: 130,
      render: (val: string) => val || "-",
    },
    {
      title: "签字费",
      dataIndex: "signOnNote",
      key: "signOnNote",
      width: 120,
      render: (val: string) => val || "-",
    },
    {
      title: "通勤情况",
      dataIndex: "commuteNote",
      key: "commuteNote",
      width: 130,
      render: (val: string) => val || "-",
    },
    {
      title: "截止日期",
      key: "deadline",
      width: 138,
      render: (_: unknown, row: OfferComparisonRow) => {
        if (!row.deadline.raw) return "-";
        const tagColor =
          row.deadline.urgency === "overdue"
            ? "red"
            : row.deadline.urgency === "urgent"
              ? "orange"
              : row.deadline.urgency === "normal"
                ? "blue"
                : undefined;
        return (
          <div className="offer-compare-metric-cell">
            <span>{row.deadline.raw}</span>
            {row.deadline.daysLeft !== null && (
              <Tag color={tagColor} style={{ margin: 0 }}>
                {row.deadline.label}
              </Tag>
            )}
          </div>
        );
      },
    },
    {
      title: "操作",
      key: "action",
      fixed: "right",
      width: 92,
      render: (_: unknown, row: OfferComparisonRow) => (
        <Button type="link" size="small" onClick={() => onInspectJob(row.job)}>
          查看详情
        </Button>
      ),
    },
  ];

  const handleExportMarkdown = async () => {
    if (rows.length === 0) return;
    setExportingMarkdown(true);
    try {
      const content = formatOfferComparisonMarkdown(rows, sortMode);
      const status = await exportTextFile({
        defaultFilename: buildOfferComparisonFilename(),
        content,
        mimeType: "text/markdown;charset=utf-8",
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出 Offer 对比 Markdown");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出 Markdown 失败");
    } finally {
      setExportingMarkdown(false);
    }
  };

  const handleCopyMarkdown = async () => {
    if (rows.length === 0) return;
    const content = formatOfferComparisonMarkdown(rows, sortMode);
    const ok = await copyTextToClipboard(content);
    if (ok) {
      messageApi.success("已复制 Offer 对比 Markdown");
    } else {
      messageApi.warning("复制失败，请手动导出");
    }
  };

  const handleGenerateAdvice = async () => {
    if (rows.length === 0) return;
    const seq = ++reqSeqRef.current;
    const jobIds = rows.map((row) => row.job.id);
    const targetJobId = effectiveTargetJobId;
    setAdviceLoading(true);
    setAdviceError(null);
    try {
      const result = await invoke<CommandResult<OfferAdvisorReport>>(
        "job_generate_offer_advice",
        {
          jobIds,
          targetJobId,
        },
      );
      if (reqSeqRef.current !== seq) return;
      if (!result.success || !result.data) {
        setAdviceReport(null);
        setAdviceError(commandErrorMessage(result.error, "生成 Offer 权衡建议失败"));
        return;
      }
      setAdviceReport(result.data);
    } catch (error: unknown) {
      if (reqSeqRef.current !== seq) return;
      setAdviceReport(null);
      setAdviceError(error instanceof Error ? error.message : "生成 Offer 权衡建议失败");
    } finally {
      if (reqSeqRef.current === seq) {
        setAdviceLoading(false);
      }
    }
  };

  const handleCopyCounterOfferScript = async () => {
    const script = adviceReport?.counter_offer_script?.trim();
    if (!script) return;
    const ok = await copyTextToClipboard(script);
    if (ok) {
      messageApi.success("已复制谈薪话术");
    } else {
      messageApi.warning("复制失败，请手动选中复制");
    }
  };

  return (
    <Drawer
      title={rows.length > 0 ? `Offer 对比 · ${rows.length}` : "Offer 对比"}
      size={860}
      open={open}
      onClose={onClose}
      destroyOnHidden
      extra={
        rows.length > 0 ? (
          <Space size={6} wrap>
            <Button
              size="small"
              icon={<CopyOutlined />}
              onClick={() => void handleCopyMarkdown()}
            >
              复制 Markdown
            </Button>
            <Button
              size="small"
              icon={<DownloadOutlined />}
              loading={exportingMarkdown}
              onClick={() => void handleExportMarkdown()}
            >
              导出 Markdown
            </Button>
            <Segmented<OfferComparisonSortMode>
              size="small"
              value={sortMode}
              onChange={setSortMode}
              options={SORT_OPTIONS}
            />
          </Space>
        ) : null
      }
    >
      {messageContextHolder}
      <div className="offer-compare-body">
        {rows.length === 0 ? (
          <Empty
            image={Empty.PRESENTED_IMAGE_SIMPLE}
            description="暂无 Offer 方案"
            style={{ padding: "48px 0" }}
          />
        ) : (
          <>
            <div className="insights-kpi-grid">
              <div className="insights-kpi-card">
                <span className="insights-kpi-label">Offer 数量</span>
                <span className="insights-kpi-value">{rows.length}</span>
                <span className="insights-kpi-sub">
                  已填年包 {summary.comparableAnnualCount} 份
                </span>
              </div>
              <div className="insights-kpi-card">
                <span className="insights-kpi-label">最高年包</span>
                <span className="insights-kpi-value">
                  {summary.maxAnnualWan !== null ? `${summary.maxAnnualWan.toFixed(1)} 万` : "-"}
                </span>
                <span className="insights-kpi-sub">
                  {summary.maxAnnualCompany || "-"}
                </span>
              </div>
              <div className="insights-kpi-card">
                <span className="insights-kpi-label">最高匹配</span>
                <span className="insights-kpi-value">
                  {summary.maxMatchScore !== null ? `${summary.maxMatchScore} 分` : "-"}
                </span>
                <span className="insights-kpi-sub">
                  {summary.maxMatchCompany || `已评估 ${summary.comparableMatchCount} 份`}
                </span>
              </div>
              <div className="insights-kpi-card">
                <span className="insights-kpi-label">最近截止</span>
                <span className="insights-kpi-value">
                  {summary.nearestDeadline ? summary.nearestDeadline.deadline.label : "-"}
                </span>
                <span className="insights-kpi-sub">
                  {summary.nearestDeadline
                    ? `${summary.nearestDeadline.job.company_name} · ${summary.nearestDeadline.deadline.raw}`
                    : "-"}
                </span>
              </div>
            </div>

            <Table<OfferComparisonRow>
              size="small"
              rowKey="key"
              columns={columns}
              dataSource={rows}
              pagination={false}
              scroll={{ x: "max-content" }}
            />

            <Card
              size="small"
              title={<Typography.Text strong>Offer 权衡建议</Typography.Text>}
              styles={
                !adviceError && !adviceReport
                  ? { body: { display: "none" } }
                  : undefined
              }
              extra={
                <Space size={8} wrap>
                  {rows.length >= 2 && (
                    <Select
                      size="small"
                      aria-label="目标谈薪 Offer"
                      style={{ minWidth: 210, maxWidth: 300 }}
                      value={effectiveTargetJobId ?? undefined}
                      options={targetOfferOptions}
                      onChange={setSelectedTargetJobId}
                    />
                  )}
                  <Button
                    type="primary"
                    size="small"
                    icon={<ThunderboltOutlined />}
                    loading={adviceLoading}
                    onClick={() => void handleGenerateAdvice()}
                  >
                    AI 权衡与谈薪建议
                  </Button>
                </Space>
              }
            >
              <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                {adviceError && <Alert type="error" showIcon title={adviceError} />}

                {adviceReport && (
                  <>
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 6,
                        padding: "10px 12px",
                        borderRadius: 10,
                        border: "1px solid var(--of-accent-ring, rgba(79, 70, 229, 0.24))",
                        background: "var(--of-accent-soft, rgba(79, 70, 229, 0.08))",
                      }}
                    >
                      <Space size={6} wrap>
                        <Typography.Text strong>综合建议</Typography.Text>
                        {recommendedCompany && (
                          <Tag color="green" style={{ margin: 0 }}>
                            {recommendedCompany}
                          </Tag>
                        )}
                      </Space>
                      <div style={{ fontSize: 13, lineHeight: 1.7, color: "var(--of-text)" }}>
                        {adviceReport.summary}
                      </div>
                    </div>

                    {adviceReport.dimensions.length > 0 && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                        <Typography.Text strong style={{ fontSize: 13 }}>
                          维度对比
                        </Typography.Text>
                        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                          {adviceReport.dimensions.map((dim, idx) => (
                            <div
                              key={`${dim.dimension}-${idx}`}
                              style={{
                                display: "flex",
                                flexDirection: "column",
                                gap: 4,
                                padding: "9px 11px",
                                borderRadius: 9,
                                border: "1px solid var(--of-border)",
                                background: "var(--of-surface-subtle)",
                              }}
                            >
                              <Space size={6} wrap>
                                <Tag color="blue" style={{ margin: 0 }}>
                                  {dim.dimension}
                                </Tag>
                                {dim.winner_company && (
                                  <Tag color="gold" style={{ margin: 0 }}>
                                    {dim.winner_company}
                                  </Tag>
                                )}
                              </Space>
                              <div
                                style={{
                                  fontSize: 12.5,
                                  lineHeight: 1.65,
                                  color: "var(--of-text)",
                                }}
                              >
                                {dim.analysis}
                              </div>
                            </div>
                          ))}
                        </div>
                      </div>
                    )}

                    {adviceReport.offer_assessments.length > 0 && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                        <Typography.Text strong style={{ fontSize: 13 }}>
                          逐份评估
                        </Typography.Text>
                        <div
                          style={{
                            display: "grid",
                            gridTemplateColumns: "repeat(auto-fit, minmax(260px, 1fr))",
                            gap: 10,
                          }}
                        >
                          {adviceReport.offer_assessments.map((assessment, idx) => (
                            <div
                              key={`${assessment.job_id}-${idx}`}
                              style={{
                                display: "flex",
                                flexDirection: "column",
                                gap: 8,
                                padding: "10px 12px",
                                borderRadius: 10,
                                border: "1px solid var(--of-border)",
                                background: "var(--of-surface-subtle)",
                              }}
                            >
                              <Space size={6} wrap>
                                <Typography.Text strong>{assessment.company_name}</Typography.Text>
                                {assessment.job_id === adviceReport.recommended_job_id && (
                                  <Tag color="green" style={{ margin: 0 }}>
                                    优先推荐
                                  </Tag>
                                )}
                              </Space>
                              {assessment.pros.length > 0 && (
                                <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                                  <Tag color="green" style={{ margin: 0, width: "fit-content" }}>
                                    优势
                                  </Tag>
                                  <ul
                                    style={{
                                      margin: 0,
                                      paddingLeft: 18,
                                      fontSize: 12.5,
                                      lineHeight: 1.7,
                                    }}
                                  >
                                    {assessment.pros.map((item, i) => (
                                      <li key={i}>{item}</li>
                                    ))}
                                  </ul>
                                </div>
                              )}
                              {assessment.cons.length > 0 && (
                                <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                                  <Tag color="orange" style={{ margin: 0, width: "fit-content" }}>
                                    短板
                                  </Tag>
                                  <ul
                                    style={{
                                      margin: 0,
                                      paddingLeft: 18,
                                      fontSize: 12.5,
                                      lineHeight: 1.7,
                                    }}
                                  >
                                    {assessment.cons.map((item, i) => (
                                      <li key={i}>{item}</li>
                                    ))}
                                  </ul>
                                </div>
                              )}
                              {assessment.risk_flags.length > 0 && (
                                <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                                  <Tag color="red" style={{ margin: 0, width: "fit-content" }}>
                                    风险提示
                                  </Tag>
                                  <ul
                                    style={{
                                      margin: 0,
                                      paddingLeft: 18,
                                      fontSize: 12.5,
                                      lineHeight: 1.7,
                                    }}
                                  >
                                    {assessment.risk_flags.map((item, i) => (
                                      <li key={i}>{item}</li>
                                    ))}
                                  </ul>
                                </div>
                              )}
                            </div>
                          ))}
                        </div>
                      </div>
                    )}

                    {adviceReport.negotiation_strategy.length > 0 && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                        <Typography.Text strong style={{ fontSize: 13 }}>
                          谈薪策略
                        </Typography.Text>
                        <ul
                          style={{
                            margin: 0,
                            paddingLeft: 20,
                            fontSize: 12.5,
                            lineHeight: 1.8,
                          }}
                        >
                          {adviceReport.negotiation_strategy.map((step, idx) => (
                            <li key={idx}>{step}</li>
                          ))}
                        </ul>
                      </div>
                    )}

                    {adviceReport.counter_offer_script.trim() && (
                      <div
                        style={{
                          display: "flex",
                          flexDirection: "column",
                          gap: 8,
                          padding: "10px 12px",
                          borderRadius: 10,
                          border: "1px solid var(--of-border)",
                          background: "var(--of-surface-subtle)",
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                          }}
                        >
                          <Typography.Text strong style={{ fontSize: 13 }}>
                            谈薪沟通话术
                          </Typography.Text>
                          <Button
                            size="small"
                            icon={<CopyOutlined />}
                            onClick={() => void handleCopyCounterOfferScript()}
                          >
                            复制话术
                          </Button>
                        </div>
                        <div
                          style={{
                            whiteSpace: "pre-wrap",
                            fontSize: 12.5,
                            lineHeight: 1.75,
                            color: "var(--of-text)",
                          }}
                        >
                          {adviceReport.counter_offer_script}
                        </div>
                      </div>
                    )}

                    {adviceReport.deadline_reminders.length > 0 && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                        <Typography.Text strong style={{ fontSize: 13 }}>
                          截止时间提醒
                        </Typography.Text>
                        <ul
                          style={{
                            margin: 0,
                            paddingLeft: 20,
                            fontSize: 12.5,
                            lineHeight: 1.8,
                          }}
                        >
                          {adviceReport.deadline_reminders.map((reminder, idx) => (
                            <li key={idx}>{reminder}</li>
                          ))}
                        </ul>
                      </div>
                    )}
                  </>
                )}
              </div>
            </Card>
          </>
        )}
      </div>
    </Drawer>
  );
}
