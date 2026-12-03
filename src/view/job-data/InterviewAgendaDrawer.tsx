import { useMemo, useState } from "react";
import { Alert, Button, Drawer, Empty, Tag, message } from "antd";
import {
  CalendarOutlined,
  DownloadOutlined,
  EyeOutlined,
  LinkOutlined,
  UserOutlined,
} from "@ant-design/icons";
import { isSafeExternalUrl, openExternalUrl } from "../../lib/external-link";
import {
  collectAllUpcomingInterviews,
  detectAgendaConflicts,
  exportBatchInterviewsIcsFile,
  exportInterviewIcsFile,
  formatInterviewDateTime,
  type AgendaBucket,
  type AgendaInterviewItem,
} from "../../lib/ics";
import type { JobListItem } from "../../types/job-detail";

export interface InterviewAgendaDrawerProps {
  open: boolean;
  onClose: () => void;
  jobs: JobListItem[];
  onInspectJob: (job: JobListItem) => void;
}

const BUCKET_ORDER: Array<{ key: AgendaBucket; label: string }> = [
  { key: "today", label: "今天" },
  { key: "week", label: "本周" },
  { key: "later", label: "后续" },
];

export default function InterviewAgendaDrawer({
  open,
  onClose,
  jobs,
  onInspectJob,
}: InterviewAgendaDrawerProps) {
  const [exportingBatch, setExportingBatch] = useState(false);
  const [messageApi, messageContextHolder] = message.useMessage();

  const items = useMemo(() => collectAllUpcomingInterviews(jobs), [jobs]);
  const conflicts = useMemo(() => detectAgendaConflicts(items, 60), [items]);
  const conflictCount = conflicts.size;

  const groupedBuckets = useMemo(() => {
    const map: Record<AgendaBucket, AgendaInterviewItem[]> = {
      today: [],
      week: [],
      later: [],
    };
    for (const item of items) {
      map[item.bucket].push(item);
    }
    return BUCKET_ORDER.map((meta) => ({
      ...meta,
      items: map[meta.key],
    })).filter((group) => group.items.length > 0);
  }, [items]);

  const handleExportBatch = async () => {
    if (items.length === 0) return;
    setExportingBatch(true);
    try {
      const status = await exportBatchInterviewsIcsFile(items);
      if (status === "saved") {
        messageApi.success(`已导出 ${items.length} 场面试日程`);
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "批量导出日历失败");
    } finally {
      setExportingBatch(false);
    }
  };

  const handleExportSingle = async (item: AgendaInterviewItem) => {
    try {
      const status = await exportInterviewIcsFile(
        item.job,
        item.date,
        item.note || undefined,
        { round: item.round },
      );
      if (status === "saved") {
        messageApi.success("已导出日程文件");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日历失败");
    }
  };

  const handleOpenMeeting = async (url: string) => {
    const ok = await openExternalUrl(url);
    if (!ok) {
      messageApi.warning("无法打开会议链接");
    }
  };

  return (
    <Drawer
      open={open}
      onClose={onClose}
      size={640}
      destroyOnHidden
      className="interview-agenda-drawer"
      title={items.length > 0 ? `面试日程 · ${items.length}` : "面试日程"}
      extra={
        <Button
          size="small"
          type="primary"
          icon={<DownloadOutlined />}
          disabled={items.length === 0}
          loading={exportingBatch}
          onClick={() => void handleExportBatch()}
        >
          批量导出日历
        </Button>
      }
    >
      {messageContextHolder}
      <div className="interview-agenda-body">
        {conflictCount > 0 && (
          <Alert
            type="warning"
            showIcon
            title={`检测到 ${conflictCount} 场面试时间冲突`}
          />
        )}

        {items.length === 0 ? (
          <Empty
            image={Empty.PRESENTED_IMAGE_SIMPLE}
            description="暂无待进行的面试日程"
            style={{ padding: "48px 0" }}
          />
        ) : (
          <div className="interview-agenda-groups">
            {groupedBuckets.map((group) => (
              <section key={group.key} className="interview-agenda-group">
                <div className="interview-agenda-group-head">
                  <span className="interview-agenda-group-title">
                    {`${group.label} · ${group.items.length}`}
                  </span>
                </div>
                <div className="interview-agenda-list">
                  {group.items.map((item) => {
                    const itemConflicts = conflicts.get(item.key) ?? [];
                    const hasConflict = itemConflicts.length > 0;
                    const canOpenMeeting = Boolean(
                      item.meetingLink && isSafeExternalUrl(item.meetingLink),
                    );
                    const peerSummary = itemConflicts
                      .map(
                        (peer) =>
                          `${peer.job.company_name || "未知公司"} · ${formatInterviewDateTime(peer.date)}`,
                      )
                      .join("、");

                    return (
                      <div
                        key={item.key}
                        className={`interview-agenda-card${hasConflict ? " is-conflict" : ""}`}
                      >
                        <div className="interview-agenda-card-top">
                          <div className="interview-agenda-time">
                            <CalendarOutlined />
                            <span>{formatInterviewDateTime(item.date)}</span>
                            <Tag
                              color={item.bucket === "today" ? "processing" : "default"}
                              style={{ margin: 0 }}
                            >
                              {item.countdown}
                            </Tag>
                            {hasConflict && (
                              <Tag color="error" style={{ margin: 0 }}>
                                时间冲突
                              </Tag>
                            )}
                          </div>
                          <Tag color="purple" style={{ margin: 0 }}>
                            {item.roundLabel}
                          </Tag>
                        </div>

                        <div className="interview-agenda-job">
                          <span className="interview-agenda-company">
                            {item.job.company_name || "未知公司"}
                          </span>
                          <span className="interview-agenda-sep">·</span>
                          <span className="interview-agenda-title">{item.job.title}</span>
                        </div>

                        {(item.interviewer || item.note) && (
                          <div className="interview-agenda-meta">
                            {item.interviewer && (
                              <span>
                                <UserOutlined /> {item.interviewer}
                              </span>
                            )}
                            {item.note && <span>{item.note}</span>}
                          </div>
                        )}

                        {hasConflict && (
                          <div className="interview-agenda-conflict-detail">
                            {`冲突场次 · ${peerSummary}`}
                          </div>
                        )}

                        <div className="interview-agenda-actions">
                          {canOpenMeeting && (
                            <Button
                              size="small"
                              type="primary"
                              icon={<LinkOutlined />}
                              onClick={() => void handleOpenMeeting(item.meetingLink!)}
                            >
                              打开会议
                            </Button>
                          )}
                          <Button
                            size="small"
                            icon={<DownloadOutlined />}
                            onClick={() => void handleExportSingle(item)}
                          >
                            导出日历
                          </Button>
                          <Button
                            size="small"
                            icon={<EyeOutlined />}
                            onClick={() => {
                              onInspectJob(item.job);
                              onClose();
                            }}
                          >
                            查看岗位
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
        )}
      </div>
    </Drawer>
  );
}
