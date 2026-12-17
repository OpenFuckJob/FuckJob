import { Tag } from "antd";
import { formatPlatformShortLabel } from "../../lib/job-utils";
import {
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import type {
  CompanyReplyStats,
  CrossPlatformSibling,
} from "../../types/job-detail";
import { matchScoreColor } from "./job-filters";

/** 列表和看板共用的匹配度展示 */
export function MatchScoreTag({
  analysis,
  preMatchScore,
  preMatchReason,
}: {
  analysis?: InterviewJobAnalysis;
  preMatchScore?: number | null;
  preMatchReason?: string | null;
}) {
  if (analysis && hasCompletedAnalysisScore(analysis)) {
    return (
      <Tag color={matchScoreColor(analysis.match_score)} className="match-tag">
        {analysis.match_score} 分
      </Tag>
    );
  }
  if (analysis?.parse_error) {
    return <Tag color="orange">解析失败</Tag>;
  }
  if (preMatchScore != null) {
    return (
      <Tag
        color={matchScoreColor(preMatchScore)}
        className="match-tag is-pre-match"
        title={preMatchReason?.trim() || undefined}
      >
        初筛 {preMatchScore}
      </Tag>
    );
  }
  return <Tag className="match-tag is-empty">未分析</Tag>;
}

export function CrossPlatformSiblingPill({
  siblings,
}: {
  siblings?: CrossPlatformSibling[];
}) {
  if (!siblings || siblings.length === 0) return null;
  const hasRejected = siblings.some((item) => item.is_rejected);
  const tooltip = siblings
    .map(
      (item) =>
        `${formatPlatformShortLabel(item.platform)} · ${item.title}${item.is_rejected ? " · 曾婉拒" : ""}`,
    )
    .join("\n");
  return (
    <span
      className={`job-card-sibling${hasRejected ? " is-rejected" : ""}`}
      title={tooltip}
    >
      {hasRejected ? "曾婉拒" : `跨平台 · ${siblings.length}`}
    </span>
  );
}

export function CompanyLowReplyBadge({
  stats,
}: {
  stats?: CompanyReplyStats | null;
}) {
  if (!stats || stats.total_jobs < 2 || stats.replied_jobs !== 0) return null;
  return (
    <span className="job-card-low-reply">
      该公司 {stats.total_jobs} 岗 0 回复
    </span>
  );
}
