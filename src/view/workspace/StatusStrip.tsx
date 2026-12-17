import {
  IconBellAlert,
  IconCalendarSpark,
  IconReplyPulse,
  IconShieldCheck,
} from "../../components/icons";
import type { ConfigGroup } from "../../types/app-config";
import type { ConfigViewMode, JobFilterTab } from "../config";
import type { QuickFilter } from "../job-data";
import { describePendingReview } from "./workspace-helpers";

export interface StatusStripProps {
  platformShortLabel: string;
  quotaStatus: { kind: "daily_cap" | "cooldown"; label: string } | null;
  quotaColor: string;
  quotaPct: number;
  todayUsed: number;
  dailyLimit: number;
  repliedCount: number;
  totalJobs: number;
  replyRate: string;
  interviewCount: number;
  offerCount: number;
  nextInterviewHint: string | null;
  pendingReviewCount: number;
  unreadJobsCount: number;
  silentJobsCount: number;
  onOpenConfig?: (
    group: ConfigGroup,
    mode?: ConfigViewMode,
    options?: { jobFilterTab?: JobFilterTab },
  ) => void;
  onOpenInsights?: () => void;
  onNavigate?: (tab: "job-data") => void;
  onOpenQuickFilter?: (filter: QuickFilter) => void;
  onOpenManualReviewClick: () => void;
}

export function StatusStrip({
  platformShortLabel,
  quotaStatus,
  quotaColor,
  quotaPct,
  todayUsed,
  dailyLimit,
  repliedCount,
  totalJobs,
  replyRate,
  interviewCount,
  offerCount,
  nextInterviewHint,
  pendingReviewCount,
  unreadJobsCount,
  silentJobsCount,
  onOpenConfig,
  onOpenInsights,
  onNavigate,
  onOpenQuickFilter,
  onOpenManualReviewClick,
}: StatusStripProps) {
  const pendingReviewUi = describePendingReview(pendingReviewCount);

  return (
    <>
      <section className="ws-strip">
        <button
          type="button"
          className={`ws-strip-card${onOpenConfig ? " is-clickable" : ""}`}
          onClick={() => onOpenConfig?.("runtime", "basic")}
          title="点击调整每日防封安全档位"
        >
          <span
            className="ws-strip-icon"
            style={{ background: "rgba(16,185,129,0.12)", color: quotaColor }}
          >
            <IconShieldCheck size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label-row">
              <span className="ws-strip-label">{platformShortLabel} 今日安全额度</span>
              {quotaStatus && (
                <span className={`ws-quota-pill is-${quotaStatus.kind}`}>
                  {quotaStatus.label}
                </span>
              )}
            </span>
            <span className="ws-strip-value">
              {todayUsed}
              {dailyLimit > 0 ? ` / ${dailyLimit}` : " 条"}
            </span>
            {dailyLimit > 0 ? (
              <span className="ws-quota-bar" aria-hidden="true">
                <span
                  className="ws-quota-fill"
                  style={{ width: `${quotaPct}%`, background: quotaColor }}
                />
              </span>
            ) : (
              <span className="ws-strip-sub">未设日上限</span>
            )}
          </span>
        </button>

        <button
          type="button"
          className={`ws-strip-card${onOpenInsights || onNavigate ? " is-clickable" : ""}`}
          title="查看转化复盘"
          onClick={() => (onOpenInsights ? onOpenInsights() : onNavigate?.("job-data"))}
        >
          <span
            className="ws-strip-icon"
            style={{ background: "var(--of-accent-soft)", color: "var(--of-accent)" }}
          >
            <IconReplyPulse size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label">HR 已回复 / 已建联</span>
            <span className="ws-strip-value">
              {repliedCount} / {totalJobs}
            </span>
            <span className="ws-strip-sub">回复率 {replyRate} · 转化复盘</span>
          </span>
        </button>

        <button
          type="button"
          className={`ws-strip-card${onOpenQuickFilter || onNavigate ? " is-clickable" : ""}`}
          onClick={() =>
            onOpenQuickFilter ? onOpenQuickFilter("interview") : onNavigate?.("job-data")
          }
        >
          <span
            className="ws-strip-icon"
            style={{ background: "rgba(139,92,246,0.12)", color: "#8b5cf6" }}
          >
            <IconCalendarSpark size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label">约面与 Offer</span>
            <span className="ws-strip-value">{interviewCount}</span>
            <span className="ws-strip-sub">
              {nextInterviewHint
                ? offerCount > 0
                  ? `${nextInterviewHint} · Offer ${offerCount}`
                  : nextInterviewHint
                : offerCount > 0
                  ? `Offer ${offerCount}`
                  : "沟通与进度"}
            </span>
          </span>
        </button>

        <button
          type="button"
          className={`ws-strip-card is-clickable${pendingReviewCount > 0 ? " is-urgent" : ""}`}
          onClick={onOpenManualReviewClick}
        >
          <span
            className="ws-strip-icon"
            style={{ background: pendingReviewUi.bg, color: pendingReviewUi.color }}
          >
            <IconBellAlert size={19} />
          </span>
          <span className="ws-strip-meta">
            <span className="ws-strip-label">待你接手</span>
            <span
              className="ws-strip-value"
              style={{ color: pendingReviewCount > 0 ? pendingReviewUi.color : undefined }}
            >
              {pendingReviewUi.value}
            </span>
            <span className="ws-strip-sub">{pendingReviewUi.subtitle}</span>
          </span>
        </button>
      </section>

      {onOpenQuickFilter && (unreadJobsCount > 0 || silentJobsCount > 0) && (
        <div className="ws-morning-bar" aria-label="快捷筛选">
          {unreadJobsCount > 0 && (
            <button
              type="button"
              className="ws-morning-pill is-unread"
              onClick={() => onOpenQuickFilter("unread")}
            >
              未读消息 · {unreadJobsCount}
            </button>
          )}
          {silentJobsCount > 0 && (
            <button
              type="button"
              className="ws-morning-pill is-silent"
              onClick={() => onOpenQuickFilter("silent")}
            >
              沉默待跟进 · {silentJobsCount}
            </button>
          )}
        </div>
      )}
    </>
  );
}

export default StatusStrip;
