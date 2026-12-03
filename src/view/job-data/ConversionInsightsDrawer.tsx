import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Drawer, Empty, Segmented, Skeleton, Space, message } from "antd";
import {
  BulbOutlined,
  CheckOutlined,
  CopyOutlined,
  DownloadOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { copyTextToClipboard } from "../../lib/clipboard";
import { exportTextFile } from "../../lib/export-file";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type {
  JobSearchOverview,
  OverviewAttribution,
  OverviewRecommendation,
} from "../../types/job-detail";

export function buildWeeklyReviewFilename(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `offerflow-weekly-review-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}.md`;
}

export interface ConversionInsightsDrawerProps {
  open: boolean;
  onClose: () => void;
  keyboard?: boolean;
  onApplyRecommendation?: (
    rec: OverviewRecommendation,
  ) => boolean | void | Promise<boolean | void>;
}

type RangeDays = 7 | 30 | 0;
type BreakdownKey = "profile" | "platform" | "query" | "greet_mode" | "salary_band";

const RANGE_OPTIONS: Array<{ label: string; value: RangeDays }> = [
  { label: "近 7 天", value: 7 },
  { label: "近 30 天", value: 30 },
  { label: "全部", value: 0 },
];

const BREAKDOWN_OPTIONS: Array<{ label: string; value: BreakdownKey }> = [
  { label: "求职方案", value: "profile" },
  { label: "招聘平台", value: "platform" },
  { label: "搜索关键词", value: "query" },
  { label: "打招呼方式", value: "greet_mode" },
  { label: "薪资区间", value: "salary_band" },
];

function formatPercent(value: number): string {
  if (!Number.isFinite(value)) return "0.0%";
  return `${value.toFixed(1)}%`;
}

function formatRateDelta(current: number, previous: number): { text: string; tone: "up" | "down" | "flat" } {
  const diff = current - previous;
  if (!Number.isFinite(diff) || Math.abs(diff) < 0.05) {
    return { text: "较上期持平", tone: "flat" };
  }
  const sign = diff > 0 ? "+" : "";
  return {
    text: `较上期 ${sign}${diff.toFixed(1)}%`,
    tone: diff > 0 ? "up" : "down",
  };
}

function clampBarWidth(rate: number): number {
  if (!Number.isFinite(rate) || rate <= 0) return 0;
  return Math.min(100, Math.max(2, rate));
}

function clampBarHeight(value: number, maxValue: number): number {
  if (!Number.isFinite(value) || value <= 0 || !Number.isFinite(maxValue) || maxValue <= 0) {
    return 0;
  }
  return Math.min(100, Math.max(8, Math.round((value / maxValue) * 100)));
}

function resolveRecommendationActionLabel(rec: OverviewRecommendation): string {
  if (rec.action_label?.trim()) return rec.action_label.trim();
  switch (rec.kind) {
    case "promote_variant":
      return "应用该变体";
    case "pause_query":
      return "移除搜索词";
    case "lower_threshold":
      return "下调初筛阈值";
    case "raise_threshold":
      return "提高初筛阈值";
    default:
      return "前往调整";
  }
}

function AttributionBarRow({ row }: { row: OverviewAttribution }) {
  const interviewRate = row.interview_rate ?? 0;
  const interviewJobs = row.interview_jobs ?? 0;
  const communicatedJobs = row.communicated_jobs ?? row.total_jobs;

  return (
    <div className="insights-bar-row">
      <div className="insights-bar-top">
        <span className="insights-bar-label" title={row.label}>
          {row.label}
        </span>
        <span className="insights-bar-counts">
          已回 {row.replied_jobs} / 已建联 {communicatedJobs}
          {interviewJobs > 0 ? ` · 约面 ${interviewJobs}` : ""}
        </span>
      </div>
      <div className="insights-bar-metrics">
        <div className="insights-bar-line">
          <span className="insights-bar-metric-name">回复率</span>
          <div className="insights-bar-track">
            <div
              className="insights-bar-fill is-reply"
              style={{ width: `${clampBarWidth(row.reply_rate)}%` }}
            />
          </div>
          <span className="insights-bar-pct">{formatPercent(row.reply_rate)}</span>
        </div>
        <div className="insights-bar-line">
          <span className="insights-bar-metric-name">约面率</span>
          <div className="insights-bar-track">
            <div
              className="insights-bar-fill is-interview"
              style={{ width: `${clampBarWidth(interviewRate)}%` }}
            />
          </div>
          <span className="insights-bar-pct">{formatPercent(interviewRate)}</span>
        </div>
      </div>
    </div>
  );
}

export default function ConversionInsightsDrawer({
  open,
  onClose,
  keyboard = true,
  onApplyRecommendation,
}: ConversionInsightsDrawerProps) {
  const [days, setDays] = useState<RangeDays>(30);
  const [breakdown, setBreakdown] = useState<BreakdownKey>("profile");
  const [overview, setOverview] = useState<JobSearchOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [appliedRecIds, setAppliedRecIds] = useState<Record<string, boolean>>({});
  const [applyingRecId, setApplyingRecId] = useState<string | null>(null);
  const [exportingWeekly, setExportingWeekly] = useState(false);
  const [copyingWeekly, setCopyingWeekly] = useState(false);
  const [messageApi, messageContextHolder] = message.useMessage();
  const reqSeqRef = useRef(0);
  const trendStripRef = useRef<HTMLDivElement | null>(null);

  const loadOverview = useCallback(async (targetDays: RangeDays) => {
    const seq = ++reqSeqRef.current;
    setLoading(true);
    setErrorText(null);
    try {
      const result = await invoke<CommandResult<JobSearchOverview>>(
        "job_search_overview",
        { days: targetDays },
      );
      if (seq !== reqSeqRef.current) return;
      if (!result.success || !result.data) {
        setErrorText(commandErrorMessage(result.error, "加载转化数据失败"));
        return;
      }
      setOverview(result.data);
    } catch (error: unknown) {
      if (seq !== reqSeqRef.current) return;
      setErrorText(error instanceof Error ? error.message : "加载转化数据失败");
    } finally {
      if (seq === reqSeqRef.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    if (!open) {
      reqSeqRef.current += 1;
      return;
    }
    void loadOverview(days);
  }, [days, loadOverview, open]);

  const rows: OverviewAttribution[] = useMemo(() => {
    if (!overview) return [];
    switch (breakdown) {
      case "profile":
        return overview.profile_attribution ?? [];
      case "platform":
        return overview.platform_attribution ?? [];
      case "query":
        return overview.query_attribution ?? [];
      case "greet_mode":
        return overview.greet_mode_attribution ?? [];
      case "salary_band":
        return overview.salary_band_attribution ?? [];
      default:
        return [];
    }
  }, [breakdown, overview]);

  const dailyActivity = useMemo(() => overview?.daily_activity ?? [], [overview]);
  useEffect(() => {
    if (!open || dailyActivity.length === 0) return;
    const strip = trendStripRef.current;
    if (strip) {
      strip.scrollLeft = strip.scrollWidth;
    }
  }, [dailyActivity, open, overview]);
  const maxDailyValue = useMemo(
    () =>
      dailyActivity.reduce(
        (max, item) => Math.max(max, item.communicated || item.jobs, item.replies),
        0,
      ),
    [dailyActivity],
  );
  const dailyTotals = useMemo(
    () =>
      dailyActivity.reduce(
        (acc, item) => ({
          greets: acc.greets + (item.communicated || item.jobs),
          replies: acc.replies + item.replies,
        }),
        { greets: 0, replies: 0 },
      ),
    [dailyActivity],
  );

  const greetVariantRows = overview?.greet_variant_attribution ?? [];
  const recommendations = overview?.recommendations ?? [];

  const handleApplyRecommendation = async (rec: OverviewRecommendation) => {
    if (!onApplyRecommendation) return;
    setApplyingRecId(rec.id);
    try {
      const applied = await onApplyRecommendation(rec);
      if (applied !== false) {
        setAppliedRecIds((prev) => ({ ...prev, [rec.id]: true }));
      }
    } finally {
      setApplyingRecId(null);
    }
  };

  const handleExportWeeklyReview = async () => {
    setExportingWeekly(true);
    try {
      const result = await invoke<CommandResult<string>>("export_weekly_review_markdown", {
        days,
      });
      if (!result?.success || !result.data) {
        messageApi.error(commandErrorMessage(result?.error, "生成求职周报失败"));
        return;
      }
      const status = await exportTextFile({
        defaultFilename: buildWeeklyReviewFilename(),
        content: result.data,
        mimeType: "text/markdown;charset=utf-8",
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出周报 Markdown");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出周报失败");
    } finally {
      setExportingWeekly(false);
    }
  };

  const handleCopyWeeklyReview = async () => {
    setCopyingWeekly(true);
    try {
      const result = await invoke<CommandResult<string>>("export_weekly_review_markdown", {
        days,
      });
      if (!result?.success || !result.data) {
        messageApi.error(commandErrorMessage(result?.error, "生成求职周报失败"));
        return;
      }
      const ok = await copyTextToClipboard(result.data);
      if (ok) {
        messageApi.success("已复制周报 Markdown");
      } else {
        messageApi.warning("复制失败，请手动导出");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "复制周报失败");
    } finally {
      setCopyingWeekly(false);
    }
  };

  const showPeriodDelta = days !== 0 && overview !== null;
  const replyDelta = showPeriodDelta
    ? formatRateDelta(overview.metrics.reply_rate, overview.previous_metrics.reply_rate)
    : null;
  const interviewDelta = showPeriodDelta
    ? formatRateDelta(
        overview.metrics.interview_rate ?? 0,
        overview.previous_metrics.interview_rate ?? 0,
      )
    : null;

  return (
    <>
      {messageContextHolder}
      <Drawer
        title="转化复盘"
        size={640}
        open={open}
        onClose={onClose}
        keyboard={keyboard}
        destroyOnHidden
        className="job-insights-drawer"
        extra={
        <Space size={6} wrap>
          <Button
            size="small"
            icon={<CopyOutlined />}
            loading={copyingWeekly}
            onClick={() => void handleCopyWeeklyReview()}
          >
            复制周报
          </Button>
          <Button
            size="small"
            icon={<DownloadOutlined />}
            loading={exportingWeekly}
            onClick={() => void handleExportWeeklyReview()}
          >
            导出周报
          </Button>
          <Segmented<RangeDays>
            size="small"
            value={days}
            onChange={setDays}
            options={RANGE_OPTIONS}
          />
        </Space>
        }
      >
        <div className="insights-drawer-body">
        {loading && !overview ? (
          <Skeleton active paragraph={{ rows: 7 }} />
        ) : errorText ? (
          <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={errorText} />
        ) : !overview ? (
          <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无转化数据" />
        ) : (
          <>
            {/* 4-metric KPI strip */}
            <div className="insights-kpi-grid">
              <div className="insights-kpi-card">
                <span className="insights-kpi-label">投递数</span>
                <span className="insights-kpi-value">{overview.metrics.total_jobs}</span>
                <span className="insights-kpi-sub">
                  已建联 {overview.metrics.communicated_jobs} · 简历 {overview.metrics.resume_sent_jobs}
                </span>
              </div>

              <div className="insights-kpi-card">
                <span className="insights-kpi-label">回复率</span>
                <span className="insights-kpi-value">
                  {formatPercent(overview.metrics.reply_rate)}
                </span>
                {replyDelta ? (
                  <span className={`insights-kpi-sub is-${replyDelta.tone}`}>
                    {replyDelta.text}
                  </span>
                ) : (
                  <span className="insights-kpi-sub">
                    已回 {overview.metrics.replied_jobs} / 已建联 {overview.metrics.communicated_jobs}
                  </span>
                )}
              </div>

              <div className="insights-kpi-card">
                <span className="insights-kpi-label">约面数</span>
                <span className="insights-kpi-value">
                  {overview.metrics.interview_jobs ?? 0}
                </span>
                <span className="insights-kpi-sub">
                  已回复 {overview.metrics.replied_jobs}
                </span>
              </div>

              <div className="insights-kpi-card">
                <span className="insights-kpi-label">约面率</span>
                <span className="insights-kpi-value">
                  {formatPercent(overview.metrics.interview_rate ?? 0)}
                </span>
                {interviewDelta ? (
                  <span className={`insights-kpi-sub is-${interviewDelta.tone}`}>
                    {interviewDelta.text}
                  </span>
                ) : (
                  <span className="insights-kpi-sub">
                    约面 {overview.metrics.interview_jobs ?? 0} / 已建联 {overview.metrics.communicated_jobs}
                  </span>
                )}
              </div>
            </div>

            {/* AI analysis coverage KPI strip */}
            <div className="insights-analysis-strip">
              <div className="insights-analysis-item">
                <span className="insights-kpi-label">已分析岗位</span>
                <span className="insights-analysis-value">
                  {overview.metrics.analyzed_jobs ?? 0}
                </span>
              </div>
              <div className="insights-analysis-item">
                <span className="insights-kpi-label">高匹配岗位</span>
                <span className="insights-analysis-value">
                  {overview.metrics.high_match_jobs}
                  <span className="insights-analysis-meta">
                    {" "}
                    · ≥ {overview.high_match_score} 分
                  </span>
                </span>
              </div>
            </div>

            {/* 1-line insight callout */}
            {overview.insight_summary?.trim() && (
              <div className="insights-callout">
                <BulbOutlined className="insights-callout-icon" />
                <span className="insights-callout-text">{overview.insight_summary.trim()}</span>
              </div>
            )}

            {/* Actionable recommendations */}
            {recommendations.length > 0 && (
              <div className="insights-section">
                <div className="insights-section-head">
                  <span className="insights-section-title">
                    优化建议 · {recommendations.length}
                  </span>
                </div>
                <div className="insights-rec-list">
                  {recommendations.map((rec) => {
                    const isApplied = Boolean(appliedRecIds[rec.id]);
                    return (
                      <div className="insights-rec-card" key={rec.id}>
                        <div className="insights-rec-main">
                          <div className="insights-rec-title">{rec.title}</div>
                          {rec.detail?.trim() && (
                            <div className="insights-rec-detail">{rec.detail.trim()}</div>
                          )}
                        </div>
                        {onApplyRecommendation && (
                          <Button
                            size="small"
                            type={isApplied ? "default" : "primary"}
                            ghost={!isApplied}
                            disabled={isApplied}
                            loading={applyingRecId === rec.id}
                            icon={isApplied ? <CheckOutlined /> : <ThunderboltOutlined />}
                            onClick={() => void handleApplyRecommendation(rec)}
                          >
                            {isApplied ? "已应用" : resolveRecommendationActionLabel(rec)}
                          </Button>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {/* Daily greets vs replies trend chart */}
            {dailyActivity.length > 0 && (
              <div className="insights-section">
                <div className="insights-section-head">
                  <span className="insights-section-title">
                    每日趋势 · {dailyActivity.length} 天
                  </span>
                  <div className="insights-trend-legend">
                    <span className="insights-legend-item">
                      <span className="insights-legend-dot is-greet" />
                      建联 {dailyTotals.greets}
                    </span>
                    <span className="insights-legend-item">
                      <span className="insights-legend-dot is-reply" />
                      回复 {dailyTotals.replies}
                    </span>
                  </div>
                </div>
                <div
                  ref={trendStripRef}
                  className="insights-trend-strip"
                  role="list"
                  aria-label="每日建联与回复趋势"
                >
                  {dailyActivity.map((day) => {
                    const greets = day.communicated || day.jobs;
                    const greetPct = clampBarHeight(greets, maxDailyValue);
                    const replyPct = clampBarHeight(day.replies, maxDailyValue);
                    const shortDate = day.date.length >= 10 ? day.date.slice(5) : day.date;
                    return (
                      <div
                        key={day.date}
                        role="listitem"
                        className="insights-trend-col"
                        title={`${day.date} · 建联 ${greets} · 回复 ${day.replies}`}
                      >
                        <div className="insights-trend-bars">
                          <div
                            className="insights-trend-bar is-greet"
                            style={{ height: `${greetPct}%` }}
                          />
                          <div
                            className="insights-trend-bar is-reply"
                            style={{ height: `${replyPct}%` }}
                          />
                        </div>
                        <span className="insights-trend-date">{shortDate}</span>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {/* Greet A/B variant attribution */}
            {greetVariantRows.length > 0 && (
              <div className="insights-section">
                <div className="insights-section-head">
                  <span className="insights-section-title">
                    开场白变体对比 · {greetVariantRows.length}
                  </span>
                </div>
                <div className="insights-bar-list">
                  {greetVariantRows.map((row) => (
                    <AttributionBarRow key={row.label} row={row} />
                  ))}
                </div>
              </div>
            )}

            {/* Breakdown dimension switcher */}
            <div className="insights-breakdown-head">
              <Segmented<BreakdownKey>
                size="small"
                block
                value={breakdown}
                onChange={setBreakdown}
                options={BREAKDOWN_OPTIONS}
              />
            </div>

            {/* Horizontal comparison bars */}
            {rows.length === 0 ? (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description="暂无该维度统计数据"
                style={{ padding: "36px 0" }}
              />
            ) : (
              <div className="insights-bar-list">
                {rows.map((row) => (
                  <AttributionBarRow key={row.label} row={row} />
                ))}
              </div>
            )}
          </>
        )}
        </div>
      </Drawer>
    </>
  );
}
