import { Suspense, lazy } from "react";
import { Button, Drawer, Dropdown, Select, Space, Spin, Tabs } from "antd";
import type { MenuProps } from "antd";
import {
  DeleteOutlined,
  EllipsisOutlined,
  LeftOutlined,
  LinkOutlined,
  RightOutlined,
  StopOutlined,
} from "@ant-design/icons";
import { ErrorBoundary } from "../../components/ErrorBoundary";
import { PlatformBadgeIcon } from "../../components/icons";
import { getJobPlatform, resolveEffectiveStage } from "../../lib/job-utils";
import {
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import type {
  JobDetail,
  JobListItem,
  JobPipelineStage,
} from "../../types/job-detail";
import type { AnalysisReportTab } from "./job-helpers";
import { STAGE_OPTIONS, type InspectorTab } from "./job-filters";

const LazyJobBrief = lazy(() => import("./JobBrief"));
const LazyAnalysisReport = lazy(() => import("./AnalysisReport"));
const LazyChatThreadPanel = lazy(() =>
  import("./ChatThread").then((mod) => ({ default: mod.ChatThreadPanel })),
);

const drawerBodyFallback = (
  <div style={{ display: "flex", justifyContent: "center", padding: "48px 0" }}>
    <Spin />
  </div>
);

export interface JobInspectorDrawerProps {
  job: JobListItem;
  analysis?: InterviewJobAnalysis;
  allJobs: JobListItem[];
  activeTab: InspectorTab;
  onTabChange: (tab: InspectorTab) => void;
  onClose: () => void;
  navIndex: number;
  navTotal: number;
  onStepJob: (delta: -1 | 1) => void;
  aiConfigured: boolean;
  llmConfigured: boolean;
  onConfigureAi: () => void;
  analysisTabRequest: { tab: AnalysisReportTab; seq: number } | null;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onBlacklistCompany?: (
    companyName: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  onDelete: (job: JobListItem) => void;
  onDeliveryResolved: (updated: JobDetail) => void;
  onJobUpdated: (updated: JobDetail) => void;
  onSelectRelatedJob: (targetId: string) => void;
  onAnalyzed: (analysis: InterviewJobAnalysis) => void;
}

export function JobInspectorDrawer({
  job,
  analysis,
  allJobs,
  activeTab,
  onTabChange,
  onClose,
  navIndex,
  navTotal,
  onStepJob,
  aiConfigured,
  llmConfigured,
  onConfigureAi,
  analysisTabRequest,
  onChangeStage,
  onOpenSource,
  onBlacklist,
  onBlacklistCompany,
  onDelete,
  onDeliveryResolved,
  onJobUpdated,
  onSelectRelatedJob,
  onAnalyzed,
}: JobInspectorDrawerProps) {
  const inspectorStage = resolveEffectiveStage(job);
  const inspectorMoreMenu: MenuProps["items"] = [
    ...(onBlacklist && job.company_name.trim()
      ? [
          {
            key: "blacklist",
            icon: <StopOutlined />,
            label: "拉黑公司",
            onClick: () => onBlacklist(job.company_name),
          },
        ]
      : []),
    {
      key: "delete",
      danger: true,
      icon: <DeleteOutlined />,
      label: "删除",
      onClick: () => onDelete(job),
    },
  ];

  return (
    <Drawer
      open
      onClose={onClose}
      keyboard={false}
      size={640}
      destroyOnHidden
      className="job-inspector-drawer"
      title={
        <div className="inspector-header">
          <div className="inspector-header-main">
            <div className="inspector-header-title-row">
              <PlatformBadgeIcon platform={getJobPlatform(job)} size={16} />
              <span className="inspector-header-title" title={job.title}>
                {job.title}
              </span>
              {job.salary && (
                <span className="inspector-header-salary">{job.salary}</span>
              )}
            </div>
            <div className="inspector-header-sub">
              <span>{job.company_name || "未知公司"}</span>
              {job.location && (
                <>
                  <span>·</span>
                  <span>{job.location.trim()}</span>
                </>
              )}
            </div>
          </div>
          <div className="inspector-header-controls">
            {navIndex >= 0 && navTotal > 0 && (
              <div className="inspector-nav-group">
                <Space.Compact size="small">
                  <Button
                    size="small"
                    icon={<LeftOutlined />}
                    aria-label="上一岗"
                    title="上一岗 · 按 k"
                    disabled={navIndex <= 0}
                    onClick={() => onStepJob(-1)}
                  />
                  <Button
                    size="small"
                    icon={<RightOutlined />}
                    aria-label="下一岗"
                    title="下一岗 · 按 j"
                    disabled={navIndex >= navTotal - 1}
                    onClick={() => onStepJob(1)}
                  />
                </Space.Compact>
                <span className="inspector-nav-counter">
                  {`${navIndex + 1} / ${navTotal}`}
                </span>
              </div>
            )}
            <Select<JobPipelineStage>
              size="small"
              value={inspectorStage}
              options={STAGE_OPTIONS}
              style={{ width: 112 }}
              onChange={(next) => onChangeStage(job, next)}
            />
            {job.source_url && (
              <Button
                size="small"
                icon={<LinkOutlined />}
                onClick={() => onOpenSource(job)}
              >
                打开原网页
              </Button>
            )}
            <Dropdown trigger={["click"]} menu={{ items: inspectorMoreMenu }}>
              <Button size="small" icon={<EllipsisOutlined />} aria-label="更多" />
            </Dropdown>
          </div>
        </div>
      }
      styles={{
        header: { padding: "14px 20px" },
        body: { padding: "0 20px 20px", display: "flex", flexDirection: "column" },
      }}
    >
      <Tabs
        className="inspector-tabs"
        activeKey={activeTab}
        onChange={(key) => onTabChange(key as InspectorTab)}
        items={[
          {
            key: "detail",
            label: "岗位详情",
            children: (
              <ErrorBoundary variant="section" resetKey={`detail:${job.id}`}>
                <Suspense fallback={drawerBodyFallback}>
                  <LazyJobBrief
                    job={job}
                    analysis={analysis}
                    allJobs={allJobs}
                    hideHeader
                    onDeliveryResolved={onDeliveryResolved}
                    onJobUpdated={onJobUpdated}
                    onBlacklistCompany={onBlacklistCompany}
                    onSelectJob={onSelectRelatedJob}
                  />
                </Suspense>
              </ErrorBoundary>
            ),
          },
          {
            key: "chat",
            label:
              (job.unread_count ?? 0) > 0
                ? `沟通记录 · ${job.unread_count}`
                : "沟通记录",
            children: (
              <ErrorBoundary variant="section" resetKey={`chat:${job.id}`}>
                <Suspense fallback={drawerBodyFallback}>
                  <LazyChatThreadPanel
                    job={job}
                    active={activeTab === "chat"}
                    inline
                    onJobUpdated={onJobUpdated}
                  />
                </Suspense>
              </ErrorBoundary>
            ),
          },
          {
            key: "analysis",
            label:
              analysis && hasCompletedAnalysisScore(analysis)
                ? `面试分析 · ${analysis.match_score}`
                : "面试分析",
            children: (
              <ErrorBoundary variant="section" resetKey={`analysis:${job.id}`}>
                <Suspense fallback={drawerBodyFallback}>
                  <LazyAnalysisReport
                    job={job}
                    aiConfigured={aiConfigured}
                    llmConfigured={llmConfigured}
                    onConfigureAi={onConfigureAi}
                    requestedTab={analysisTabRequest}
                    onAnalyzed={onAnalyzed}
                  />
                </Suspense>
              </ErrorBoundary>
            ),
          },
        ]}
      />
    </Drawer>
  );
}

export default JobInspectorDrawer;
