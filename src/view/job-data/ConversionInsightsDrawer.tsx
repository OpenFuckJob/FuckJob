import { useCallback, useEffect, useMemo, useState } from "react";
import { Drawer, Empty, Segmented, Skeleton } from "antd";
import { BulbOutlined } from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type { JobSearchOverview, OverviewAttribution } from "../../types/job-detail";

export interface ConversionInsightsDrawerProps {
  open: boolean;
  onClose: () => void;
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

export default function ConversionInsightsDrawer({
  open,
  onClose,
}: ConversionInsightsDrawerProps) {
  const [days, setDays] = useState<RangeDays>(30);
  const [breakdown, setBreakdown] = useState<BreakdownKey>("profile");
  const [overview, setOverview] = useState<JobSearchOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);

  const loadOverview = useCallback(async (targetDays: RangeDays) => {
    setLoading(true);
    setErrorText(null);
    try {
      const result = await invoke<CommandResult<JobSearchOverview>>(
        "job_search_overview",
        { days: targetDays },
      );
      if (!result.success || !result.data) {
        setErrorText(commandErrorMessage(result.error, "加载转化数据失败"));
        return;
      }
      setOverview(result.data);
    } catch (error: unknown) {
      setErrorText(error instanceof Error ? error.message : "加载转化数据失败");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) return;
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
    <Drawer
      title="转化复盘"
      width={560}
      open={open}
      onClose={onClose}
      extra={
        <Segmented<RangeDays>
          size="small"
          value={days}
          onChange={setDays}
          options={RANGE_OPTIONS}
        />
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

            {/* 1-line insight callout */}
            {overview.insight_summary?.trim() && (
              <div className="insights-callout">
                <BulbOutlined className="insights-callout-icon" />
                <span className="insights-callout-text">{overview.insight_summary.trim()}</span>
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
                {rows.map((row) => {
                  const interviewRate = row.interview_rate ?? 0;
                  const interviewJobs = row.interview_jobs ?? 0;
                  const communicatedJobs = row.communicated_jobs ?? row.total_jobs;
                  return (
                    <div className="insights-bar-row" key={row.label}>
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
                          <span className="insights-bar-pct">
                            {formatPercent(row.reply_rate)}
                          </span>
                        </div>
                        <div className="insights-bar-line">
                          <span className="insights-bar-metric-name">约面率</span>
                          <div className="insights-bar-track">
                            <div
                              className="insights-bar-fill is-interview"
                              style={{ width: `${clampBarWidth(interviewRate)}%` }}
                            />
                          </div>
                          <span className="insights-bar-pct">
                            {formatPercent(interviewRate)}
                          </span>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </>
        )}
      </div>
    </Drawer>
  );
}
