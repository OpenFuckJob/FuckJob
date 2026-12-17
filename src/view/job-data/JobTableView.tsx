import { useEffect, useMemo, useRef, useState } from "react";
import { Button, Dropdown, Select, Space, Table, Tag, Typography } from "antd";
import type { ColumnsType } from "antd/es/table";
import {
  DeleteOutlined,
  EllipsisOutlined,
  EyeOutlined,
  FileTextOutlined,
  LinkOutlined,
  MessageOutlined,
  StopOutlined,
} from "@ant-design/icons";
import { formatSilentDuration, getSilentHours } from "../../lib/follow-up";
import {
  formatPlatformBadge,
  resolveEffectiveStage,
} from "../../lib/job-utils";
import type { InterviewJobAnalysis } from "../../types/analysis";
import {
  formatWorkspaceSearchField,
  type CommunicationStatus,
  type JobListItem,
  type JobPipelineStage,
  type WorkspaceSearchHit,
} from "../../types/job-detail";
import {
  CompanyLowReplyBadge,
  CrossPlatformSiblingPill,
  MatchScoreTag,
} from "./JobCardBadges";
import {
  COMMUNICATION_STATUS_META,
  formatLatestMessageTime,
  STAGE_OPTIONS,
  type InspectorTab,
  type SilentThreshold,
  type TableSorterState,
} from "./job-filters";

const renderCommunicationStatus = (status: CommunicationStatus) => {
  const meta = COMMUNICATION_STATUS_META[status];
  return <Tag color={meta.color}>{meta.label}</Tag>;
};

const renderLatestMessage = (job: JobListItem) => {
  if (!job.latest_message?.trim()) {
    return "-";
  }

  return (
    <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
      {typeof job.latest_message_received === "boolean" && (
        <Tag color={job.latest_message_received ? "green" : "blue"} style={{ margin: 0 }}>
          {job.latest_message_received ? "招聘方" : "我"}
        </Tag>
      )}
      {job.latest_message_at != null && (
        <Typography.Text type="secondary" style={{ flex: "0 0 auto", fontSize: 12 }}>
          {formatLatestMessageTime(job.latest_message_at)}
        </Typography.Text>
      )}
      <Typography.Text ellipsis title={job.latest_message} style={{ minWidth: 0, flex: 1 }}>
        {job.latest_message}
      </Typography.Text>
    </div>
  );
};

export interface JobTableViewProps {
  jobs: JobListItem[];
  analyses: Record<string, InterviewJobAnalysis>;
  activeWorkspaceHitsByJobId: Record<string, WorkspaceSearchHit>;
  loading: boolean;
  selectedJobIds: React.Key[];
  onSelectedJobIdsChange: (keys: React.Key[]) => void;
  focusedJobId: string | null;
  silentHours: SilentThreshold;
  effectiveTablePage: number;
  tablePageSize: number;
  tableSorter: TableSorterState;
  onTableChange: (nextPage: number, nextPageSize: number, nextSorter: TableSorterState) => void;
  hasBatchBar: boolean;
  hasInterviewBanner: boolean;
  hasBlacklistAction: boolean;
  onOpenInspector: (job: JobListItem, tab: InspectorTab) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
}

export function JobTableView({
  jobs,
  analyses,
  activeWorkspaceHitsByJobId,
  loading,
  selectedJobIds,
  onSelectedJobIdsChange,
  focusedJobId,
  silentHours,
  effectiveTablePage,
  tablePageSize,
  tableSorter,
  onTableChange,
  hasBatchBar,
  hasInterviewBanner,
  hasBlacklistAction,
  onOpenInspector,
  onChangeStage,
  onOpenSource,
  onBlacklist,
  onDelete,
}: JobTableViewProps) {
  const tableContainerRef = useRef<HTMLDivElement | null>(null);
  const [tableBodyMaxHeight, setTableBodyMaxHeight] = useState<number | null>(null);

  useEffect(() => {
    const container = tableContainerRef.current;
    if (!container) return;

    const measure = () => {
      const containerHeight = container.clientHeight;
      if (containerHeight <= 0) {
        setTableBodyMaxHeight(null);
        return;
      }
      const theadEl = container.querySelector<HTMLElement>(".ant-table-thead");
      const paginationEl = container.querySelector<HTMLElement>(".ant-table-pagination");
      const theadHeight = theadEl?.offsetHeight || 47;
      let paginationOuter = 56;
      if (paginationEl) {
        const style = window.getComputedStyle(paginationEl);
        const marginTop = Number.parseFloat(style.marginTop) || 0;
        const marginBottom = Number.parseFloat(style.marginBottom) || 0;
        paginationOuter = paginationEl.offsetHeight + marginTop + marginBottom;
      }
      const nextHeight = Math.max(
        160,
        Math.floor(containerHeight - theadHeight - paginationOuter - 4),
      );
      setTableBodyMaxHeight((prev) => (prev === nextHeight ? prev : nextHeight));
    };

    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(container);
    return () => observer.disconnect();
  }, [hasBatchBar, hasInterviewBanner]);

  const fallbackTableOffset =
    290 + (hasBatchBar ? 56 : 0) + (hasInterviewBanner ? 52 : 0);
  const tableScrollY: number | string =
    tableBodyMaxHeight !== null
      ? tableBodyMaxHeight
      : `calc(100vh - ${fallbackTableOffset}px)`;

  const columns = useMemo<ColumnsType<JobListItem>>(
    () => [
      {
        title: "岗位名称",
        dataIndex: "title",
        key: "title",
        ellipsis: true,
        width: 240,
        render: (title: string, record: JobListItem) => {
          const hit = activeWorkspaceHitsByJobId[record.id];
          const showDeepHit = Boolean(
            hit &&
              hit.snippet?.trim() &&
              hit.match_field !== "title" &&
              hit.match_field !== "company",
          );
          return (
            <div className="job-table-title-cell">
              <Space size={6} wrap>
                <span>{title}</span>
                {(record.unread_count ?? 0) > 0 && (
                  <span className="job-card-unread">未读 {record.unread_count}</span>
                )}
                <CrossPlatformSiblingPill siblings={record.cross_platform_siblings} />
                {record.notes && (
                  <FileTextOutlined style={{ color: "var(--of-accent)" }} title={record.notes} />
                )}
              </Space>
              {showDeepHit && (
                <div className="job-card-search-hit" title={hit!.snippet.trim()}>
                  <span className="job-card-search-hit-field">
                    {formatWorkspaceSearchField(hit!.match_field)}
                  </span>
                  <span className="job-card-search-hit-text">{hit!.snippet.trim()}</span>
                </div>
              )}
            </div>
          );
        },
      },
      {
        title: "公司",
        dataIndex: "company_name",
        key: "company_name",
        ellipsis: true,
        width: 190,
        render: (companyName: string, record: JobListItem) => (
          <div className="job-table-company-cell">
            <span className="job-table-company-name" title={companyName}>
              {companyName}
            </span>
            {(record.recruiter_active_time?.trim() ||
              (record.company_reply_stats &&
                record.company_reply_stats.total_jobs >= 2 &&
                record.company_reply_stats.replied_jobs === 0)) && (
              <div className="job-table-company-meta">
                {record.recruiter_active_time?.trim() && (
                  <span className="job-card-chip">{record.recruiter_active_time.trim()}</span>
                )}
                <CompanyLowReplyBadge stats={record.company_reply_stats} />
              </div>
            )}
          </div>
        ),
      },
      {
        title: "推进阶段",
        key: "pipeline_stage",
        width: 126,
        render: (_: unknown, record: JobListItem) => (
          <Select<JobPipelineStage>
            size="small"
            value={resolveEffectiveStage(record)}
            options={STAGE_OPTIONS}
            style={{ width: 112 }}
            onChange={(next) => onChangeStage(record, next)}
          />
        ),
      },
      {
        title: "匹配度",
        key: "match_score",
        width: 96,
        sorter: true,
        sortOrder: tableSorter.columnKey === "match_score" ? tableSorter.order : null,
        render: (_: unknown, record: JobListItem) => (
          <MatchScoreTag
            analysis={analyses[record.id]}
            preMatchScore={record.pre_match_score}
            preMatchReason={record.pre_match_reason}
          />
        ),
      },
      {
        title: "沟通状态",
        dataIndex: "communication_status",
        key: "communication_status",
        width: 156,
        render: (status: CommunicationStatus, record: JobListItem) => {
          const silent = getSilentHours(record);
          const showSilent = silent !== null && silent >= silentHours;
          return (
            <Space size={4} wrap>
              {renderCommunicationStatus(status)}
              {showSilent && (
                <span className="job-card-silent">{formatSilentDuration(silent)}</span>
              )}
            </Space>
          );
        },
      },
      {
        title: "最新消息",
        key: "latest_message",
        width: 260,
        sorter: true,
        sortOrder: tableSorter.columnKey === "latest_message" ? tableSorter.order : null,
        render: (_: unknown, record: JobListItem) => renderLatestMessage(record),
      },
      {
        title: "平台",
        key: "platform",
        width: 84,
        render: (_: unknown, record: JobListItem) => {
          const badge = formatPlatformBadge(record.platform, record.id);
          return <Tag color={badge.color}>{badge.label}</Tag>;
        },
      },
      {
        title: "薪资",
        dataIndex: "salary",
        key: "salary",
        width: 130,
        render: (text: string) => text || "-",
      },
      {
        title: "地点",
        dataIndex: "location",
        key: "location",
        width: 96,
        render: (text: string | null) => text || "-",
      },
      {
        title: "创建时间",
        dataIndex: "created_at",
        key: "created_at",
        width: 164,
        sorter: true,
        sortOrder: tableSorter.columnKey === "created_at" ? tableSorter.order : null,
      },
      {
        title: "操作",
        key: "action",
        width: 196,
        fixed: "right",
        render: (_: unknown, record: JobListItem) => (
          <Space size={2}>
            <Button
              type="link"
              size="small"
              icon={<EyeOutlined />}
              onClick={() => onOpenInspector(record, "detail")}
            >
              详情
            </Button>
            <Button
              type="link"
              size="small"
              icon={<MessageOutlined />}
              onClick={() => onOpenInspector(record, "chat")}
            >
              沟通
            </Button>
            <Dropdown
              trigger={["click"]}
              menu={{
                items: [
                  {
                    key: "source",
                    icon: <LinkOutlined />,
                    label: "打开原网页",
                    disabled: !record.source_url,
                    onClick: () => onOpenSource(record),
                  },
                  ...(hasBlacklistAction && record.company_name.trim()
                    ? [
                        {
                          key: "blacklist",
                          icon: <StopOutlined />,
                          label: "拉黑公司",
                          onClick: () => onBlacklist(record.company_name),
                        },
                      ]
                    : []),
                  { type: "divider" as const },
                  {
                    key: "delete",
                    danger: true,
                    icon: <DeleteOutlined />,
                    label: "删除",
                    onClick: () => onDelete(record),
                  },
                ],
              }}
            >
              <Button type="text" size="small" icon={<EllipsisOutlined />} aria-label="更多" />
            </Dropdown>
          </Space>
        ),
      },
    ],
    [
      activeWorkspaceHitsByJobId,
      analyses,
      hasBlacklistAction,
      onBlacklist,
      onChangeStage,
      onDelete,
      onOpenInspector,
      onOpenSource,
      silentHours,
      tableSorter,
    ],
  );

  return (
    <div ref={tableContainerRef} className="job-table-shell">
      <Table<JobListItem>
        className="job-data-table"
        rowKey="id"
        columns={columns}
        dataSource={jobs}
        loading={loading}
        rowSelection={{
          selectedRowKeys: selectedJobIds,
          onChange: onSelectedJobIdsChange,
          preserveSelectedRowKeys: true,
        }}
        onChange={(pagination, _filters, sorter) => {
          const nextPageSize = pagination.pageSize ?? tablePageSize;
          const nextPage = pagination.current ?? 1;
          const nextSorter: TableSorterState = !Array.isArray(sorter)
            ? sorter.order
              ? { columnKey: String(sorter.columnKey ?? ""), order: sorter.order }
              : { columnKey: null, order: null }
            : tableSorter;
          onTableChange(nextPage, nextPageSize, nextSorter);
        }}
        onRow={(record) => {
          const isFocused = focusedJobId === record.id;
          return {
            className: isFocused ? "job-row--focused" : undefined,
            ...(isFocused ? { "data-keyboard-focused": "true" } : {}),
          } as React.HTMLAttributes<HTMLTableRowElement>;
        }}
        size="middle"
        scroll={{ x: 1536, y: tableScrollY }}
        pagination={{
          current: effectiveTablePage,
          pageSize: tablePageSize,
          showSizeChanger: true,
          showTotal: (t) => `共 ${t} 条`,
        }}
      />
    </div>
  );
}

export default JobTableView;
