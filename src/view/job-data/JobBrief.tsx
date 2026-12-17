import { useEffect, useMemo, useState } from "react";
import {
  Alert,
  Button,
  Empty,
  Input,
  Popconfirm,
  Select,
  Skeleton,
  Space,
  Tag,
  Typography,
  message,
} from "antd";
import { invoke } from "@tauri-apps/api/core";
import { commandErrorMessage, type CommandResult } from "../../types/command";
import {
  CalendarOutlined,
  CheckOutlined,
  DownloadOutlined,
  EnvironmentOutlined,
  FileTextOutlined,
  LoadingOutlined,
  PlusOutlined,
  SaveOutlined,
  StopOutlined,
  TagOutlined,
  UserOutlined,
} from "@ant-design/icons";
import { fetchJobDescription } from "../../lib/job-description";
import { exportTextFile } from "../../lib/export-file";
import { openExternalUrl } from "../../lib/external-link";
import {
  collectAllUpcomingInterviews,
  exportInterviewIcsFile,
  formatInterviewDateTime,
  parseInterviewDateTime,
} from "../../lib/ics";
import {
  formatPlatformBadge,
  sanitizeExportFilenameSegment,
} from "../../lib/job-utils";
import type {
  InterviewRound,
  JobDetail,
  JobListItem,
  JobPipelineStage,
  ParsedJobDescription,
} from "../../types/job-detail";
import {
  hasCompletedAnalysisScore,
  type InterviewJobAnalysis,
} from "../../types/analysis";
import { normalizeEpochMs } from "../../types/audit";
import { formatRelativeTime } from "../../types/manual-review";
import { detectJobRiskSignals } from "../../lib/blacklist-presets";
import { PRESET_JOB_TAGS } from "./job-helpers";
import NativeDatePicker from "./NativeDatePicker";
import InterviewRoundsEditor from "./InterviewRoundsEditor";
import OfferPackageEditor from "./OfferPackageEditor";
import { useJobCrmAutoSave } from "./useJobCrmAutoSave";

export { PRESET_JOB_TAGS };

const PIPELINE_STAGE_OPTIONS: Array<{ value: JobPipelineStage; label: string }> = [
  { value: "pending", label: "已打招呼" },
  { value: "applied", label: "已发简历" },
  { value: "replied", label: "HR 已回复" },
  { value: "interview_scheduled", label: "已约面" },
  { value: "interviewing", label: "面试中" },
  { value: "offer", label: "已拿 Offer" },
  { value: "rejected", label: "已婉拒" },
  { value: "archived", label: "已归档" },
];

const PIPELINE_STAGE_LABELS: Record<JobPipelineStage, string> = Object.fromEntries(
  PIPELINE_STAGE_OPTIONS.map((item) => [item.value, item.label]),
) as Record<JobPipelineStage, string>;

const PRESET_JOB_TAG_OPTIONS: Array<{ value: string; label: string }> = PRESET_JOB_TAGS.map(
  (tag) => ({ value: tag, label: tag }),
);

const NOTE_TEMPLATES: ReadonlyArray<{ key: string; label: string; body: string }> = [
  {
    key: "round1_review",
    label: "一面复盘",
    body: "### 一面复盘\n- 考察重点：\n- 回答亮点：\n- 待补强问题：\n- 后续跟进：",
  },
  {
    key: "salary_compare",
    label: "薪资对比",
    body: "### 薪资对比\n- 基本月薪：\n- 年终与期权：\n- 签字费与补贴：\n- 通勤与节奏：",
  },
  {
    key: "questions",
    label: "反问清单",
    body: "### 反问清单\n- 团队当前核心业务目标与技术挑战？\n- 该岗位入职前三个月的期望产出？\n- 团队架构与日常协作节奏？",
  },
];

/** 小节的语义配色：职责说「做什么」，要求说「要什么」，加分项是锦上添花 */
const sectionTone = (title: string): "duty" | "require" | "bonus" | "plain" => {
  if (/职责|描述|详情|内容/.test(title)) return "duty";
  if (/要求|资格|能力/.test(title)) return "require";
  if (/加分|福利|待遇|我们提供/.test(title)) return "bonus";
  return "plain";
};

const matchTone = (score: number): string =>
  score >= 80 ? "green" : score >= 60 ? "gold" : "red";

/** 岗位表格里的时间是 `2026-08-06 16:08:27`，详情里只到分钟就够 */
const shortTime = (value?: string | null): string =>
  value ? value.slice(0, 16) : "-";

function MetaItem({ label, value }: { label: string; value: React.ReactNode }) {
  return (
    <div className="brief-meta-item">
      <span className="brief-meta-label">{label}</span>
      <span className="brief-meta-value">{value}</span>
    </div>
  );
}

export function buildInterviewCheatSheetFilename(
  job: Pick<JobDetail, "company_name" | "title">,
): string {
  const company = sanitizeExportFilenameSegment(job.company_name || "", "company");
  const title = sanitizeExportFilenameSegment(job.title || "", "job");
  return `offerflow-interview-${company}-${title}.md`;
}

/**
 * 岗位原始信息的可视化。
 *
 * 抓到的 JD 原文噪声很重，清洗与结构化统一在 Rust 侧的 `job_description`
 * 里完成——和喂给模型的是同一份文本，前端不再自己洗一遍。这里只负责把
 * 小节铺开，并保证不出现「明明抓到了数据，页面上什么都没有」。
 */
type JobBriefInput = JobDetail &
  Partial<
    Pick<
      JobListItem,
      | "canonical_company"
      | "cross_platform_siblings"
      | "company_reply_stats"
      | "extracted_interview_hint"
      | "effective_stage"
    >
  >;

const JobBrief = ({
  job,
  analysis,
  allJobs,
  hideHeader = false,
  onDeliveryResolved,
  onJobUpdated,
  onBlacklistCompany,
  onSelectJob,
}: {
  job: JobBriefInput;
  analysis?: InterviewJobAnalysis;
  allJobs?: JobListItem[];
  /** 嵌入右侧详情抽屉时隐藏重复的标题与阶段栏 */
  hideHeader?: boolean;
  onDeliveryResolved?: (updated: JobDetail) => void;
  onJobUpdated?: (updated: JobDetail) => void;
  onBlacklistCompany?: (
    companyName: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  onSelectJob?: (jobId: string) => void;
}) => {
  const [showRaw, setShowRaw] = useState(false);
  const [parsed, setParsed] = useState<ParsedJobDescription | null>(null);
  const [exportingCheatSheet, setExportingCheatSheet] = useState(false);
  const [messageApi, messageContextHolder] = message.useMessage();

  const {
    stageDraft,
    setStageDraft,
    interviewDateDraft,
    setInterviewDateDraft,
    interviewNoteDraft,
    setInterviewNoteDraft,
    notesDraft,
    setNotesDraft,
    roundsDraft,
    roundsExpanded,
    offerDraft,
    tagsDraft,
    tagsExpanded,
    setTagsExpanded,
    saveState,
    crmDirty,
    interviewAtCombined,
    normalizedRounds,
    normalizedOffer,
    resolvedInterview,
    persistCrm,
    applyInterviewHint,
    handleTagsChange,
    handleAppendNoteTemplate,
    handleAddRound,
    handleUpdateRound,
    handleDeleteRound,
    handleUpdateOffer,
  } = useJobCrmAutoSave({
    job,
    messageApi,
    onJobUpdated,
  });

  const activeStage = stageDraft ?? job.effective_stage ?? job.pipeline_stage ?? null;
  const isInterviewOrOfferStage =
    activeStage === "interview_scheduled" ||
    activeStage === "interviewing" ||
    activeStage === "offer";
  const shouldShowRounds = roundsDraft.length > 0 || isInterviewOrOfferStage || roundsExpanded;
  const shouldShowOffer = activeStage === "offer" || normalizedOffer !== null;

  const estimatedAnnualWan = useMemo(() => {
    const base = offerDraft.base_monthly_k;
    const months = offerDraft.months;
    if (
      typeof base === "number" &&
      Number.isFinite(base) &&
      base > 0 &&
      typeof months === "number" &&
      Number.isFinite(months) &&
      months > 0
    ) {
      return ((base * months) / 10).toFixed(1);
    }
    return null;
  }, [offerDraft.base_monthly_k, offerDraft.months]);

  const rawHint = job.extracted_interview_hint;
  const hintTime = rawHint?.suggested_time?.trim() || "";
  const hintLink = rawHint?.meeting_link?.trim() || "";
  const hintLinkApplied = Boolean(
    hintLink && roundsDraft.some((round) => (round.meeting_link ?? "").trim() === hintLink),
  );
  const needsHintTime = Boolean(hintTime && !interviewAtCombined.trim());
  const needsHintLink = Boolean(hintLink && !hintLinkApplied);
  const extractedHint = rawHint && (needsHintTime || needsHintLink) ? rawHint : null;

  const otherJobsUpcomingInterviews = useMemo(() => {
    if (!allJobs || allJobs.length === 0) return [];
    const others = allJobs.filter((item) => item.id !== job.id);
    if (others.length === 0) return [];
    return collectAllUpcomingInterviews(others);
  }, [allJobs, job.id]);

  const inlineConflictPeers = useMemo(() => {
    if (otherJobsUpcomingInterviews.length === 0) return [];
    const currentAsListItem: JobListItem = {
      ...(job as JobListItem),
      communication_status:
        (job as Partial<JobListItem>).communication_status ?? "interview_invited",
      pipeline_stage: stageDraft ?? null,
      effective_stage: stageDraft ?? job.effective_stage,
      interview_at: interviewAtCombined.trim() || null,
      interview_rounds: normalizedRounds,
    };
    const currentInterviews = collectAllUpcomingInterviews([currentAsListItem]);
    if (currentInterviews.length === 0) return [];

    const bufferMs = 60 * 60_000;
    const peerMap = new Map<string, { company: string; time: string }>();
    for (const cur of currentInterviews) {
      const curMs = cur.date.getTime();
      for (const peer of otherJobsUpcomingInterviews) {
        if (Math.abs(curMs - peer.date.getTime()) < bufferMs) {
          if (!peerMap.has(peer.key)) {
            peerMap.set(peer.key, {
              company: peer.job.company_name || "未知公司",
              time: formatInterviewDateTime(peer.date),
            });
          }
        }
      }
    }
    return Array.from(peerMap.values());
  }, [interviewAtCombined, job, normalizedRounds, otherJobsUpcomingInterviews, stageDraft]);

  const handleOpenMeetingLink = async (url: string) => {
    const ok = await openExternalUrl(url);
    if (!ok) {
      messageApi.warning("无法打开会议链接");
    }
  };

  const platform =
    job.platform === "51job"
      ? "前程无忧"
      : job.platform === "liepin"
        ? "猎聘"
        : "BOSS 直聘";
  const platformTagColor =
    job.platform === "51job" ? "orange" : job.platform === "liepin" ? "purple" : "green";
  const riskSignals = useMemo(
    () => detectJobRiskSignals(job),
    [job.title, job.company_name, job.detail],
  );

  const handleExportIcs = async () => {
    if (!resolvedInterview) return;
    try {
      const status = await exportInterviewIcsFile(job, resolvedInterview.date, resolvedInterview.note);
      if (status === "saved") {
        messageApi.success("已导出日程文件");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日程文件失败");
    }
  };

  const handleExportRoundIcs = async (round: InterviewRound) => {
    const parsedRound = parseInterviewDateTime(round.scheduled_at);
    if (!parsedRound) return;
    try {
      const status = await exportInterviewIcsFile(
        job,
        parsedRound.date,
        parsedRound.note || undefined,
        { round },
      );
      if (status === "saved") {
        messageApi.success("已导出日程文件");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出日程文件失败");
    }
  };

  const handleExportCheatSheet = async () => {
    setExportingCheatSheet(true);
    try {
      const result = await invoke<CommandResult<string>>(
        "export_job_interview_cheat_sheet",
        { jobId: job.id },
      );
      if (!result?.success || !result.data) {
        messageApi.error(commandErrorMessage(result?.error, "生成面试速查表失败"));
        return;
      }
      const status = await exportTextFile({
        defaultFilename: buildInterviewCheatSheetFilename(job),
        content: result.data,
        mimeType: "text/markdown;charset=utf-8",
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出面试速查表");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出面试速查表失败");
    } finally {
      setExportingCheatSheet(false);
    }
  };

  const resolveDelivery = async (delivered: boolean) => {
    try {
      const result = await invoke<CommandResult<JobDetail>>("job51_resolve_delivery", {
        id: job.id,
        delivered,
      });
      if (!result.success || !result.data) {
        messageApi.error(commandErrorMessage(result.error, "更新投递状态失败"));
        return;
      }
      onDeliveryResolved?.(result.data);
    } catch (error) {
      messageApi.error(String(error));
    }
  };

  useEffect(() => {
    let stale = false;
    setParsed(null);
    void fetchJobDescription(job.id).then((result) => {
      if (!stale) setParsed(result);
    });
    return () => {
      stale = true;
    };
  }, [job.id]);

  return (
    <div className="job-brief">
      {messageContextHolder}
      {/* ── 头部：独立视图展示完整头部，抽屉内仅保留状态标签行 ── */}
      {!hideHeader ? (
        <div className="brief-head">
          <div className="brief-head-main">
            <Typography.Title level={4} className="brief-title">
              {job.title}
            </Typography.Title>
            <div className="brief-subtitle">
              <span className="brief-company">{job.company_name || "未知公司"}</span>
              {job.location && <span className="brief-dot">·</span>}
              {job.location && <span>{job.location.trim()}</span>}
            </div>
          </div>
          <div className="brief-head-side">
            {job.salary && <div className="brief-salary">{job.salary}</div>}
            <div className="brief-badges">
              <Tag color={platformTagColor}>{platform}</Tag>
              {job.resume_delivery_pending ? (
                <Tag color="orange">投递待确认</Tag>
              ) : job.is_send_resume ? (
                <Tag color="blue">已投递</Tag>
              ) : (
                <Tag>未投递</Tag>
              )}
              {job.is_reply && <Tag color="cyan">已回复</Tag>}
              {analysis && hasCompletedAnalysisScore(analysis) ? (
                <Tag color={matchTone(analysis.match_score)}>
                  匹配 {analysis.match_score} 分
                </Tag>
              ) : job.pre_match_score != null ? (
                <Tag color={matchTone(job.pre_match_score)}>
                  初筛 {job.pre_match_score}
                </Tag>
              ) : null}
              {job.company_reply_stats &&
                job.company_reply_stats.total_jobs >= 2 &&
                job.company_reply_stats.replied_jobs === 0 && (
                  <Tag>该公司 {job.company_reply_stats.total_jobs} 岗 0 回复</Tag>
                )}
              {riskSignals.map((signal) => (
                <Tag
                  key={signal.kind}
                  color="volcano"
                  title={`命中：${signal.matched}`}
                >
                  {signal.label}
                </Tag>
              ))}
              {onBlacklistCompany && job.company_name.trim() && (
                <Popconfirm
                  title={`将「${job.company_name}」加入全局屏蔽公司？`}
                  description="加入后，所有求职方案与平台都会自动跳过该公司的全部岗位。"
                  okText="确认拉黑"
                  cancelText="取消"
                  onConfirm={() => {
                    const result = onBlacklistCompany(job.company_name);
                    if (result === false) {
                      messageApi.warning(
                        "当前配置存在错误，暂无法自动保存公司黑名单，请先前往「求职设置」修正",
                      );
                    } else if (result && typeof result === "object" && !result.ok) {
                      if (result.warning) messageApi.warning(result.warning);
                    } else {
                      messageApi.success(`已将「${job.company_name}」加入全局屏蔽公司`);
                    }
                  }}
                >
                  <Button size="small" type="text" danger icon={<StopOutlined />}>
                    拉黑公司
                  </Button>
                </Popconfirm>
              )}
            </div>
          </div>
        </div>
      ) : (
        <div className="brief-compact-badges">
          <Tag color={platformTagColor}>{platform}</Tag>
          {job.location && <Tag>{job.location.trim()}</Tag>}
          {job.resume_delivery_pending ? (
            <Tag color="orange">投递待确认</Tag>
          ) : job.is_send_resume ? (
            <Tag color="blue">已投递</Tag>
          ) : (
            <Tag>未投递</Tag>
          )}
          {job.is_reply && <Tag color="cyan">已回复</Tag>}
          {analysis && hasCompletedAnalysisScore(analysis) ? (
            <Tag color={matchTone(analysis.match_score)}>
              匹配 {analysis.match_score} 分
            </Tag>
          ) : job.pre_match_score != null ? (
            <Tag color={matchTone(job.pre_match_score)}>
              初筛 {job.pre_match_score}
            </Tag>
          ) : null}
          {job.company_reply_stats &&
            job.company_reply_stats.total_jobs >= 2 &&
            job.company_reply_stats.replied_jobs === 0 && (
              <Tag>该公司 {job.company_reply_stats.total_jobs} 岗 0 回复</Tag>
            )}
          {riskSignals.map((signal) => (
            <Tag
              key={signal.kind}
              color="volcano"
              title={`命中：${signal.matched}`}
            >
              {signal.label}
            </Tag>
          ))}
        </div>
      )}

      {/* ── 面试进度与笔记（支持日期选择、.ics 导出与自动保存） ── */}
      <div className="brief-crm">
        {inlineConflictPeers.length > 0 && (
          <Alert
            type="warning"
            showIcon
            className="brief-conflict-alert"
            title={
              inlineConflictPeers.length === 1
                ? `面试时间冲突 · 与 ${inlineConflictPeers[0].company} ${inlineConflictPeers[0].time} 间隔不足 60 分钟`
                : `面试时间冲突 · 与 ${inlineConflictPeers
                    .slice(0, 2)
                    .map((peer) => `${peer.company} ${peer.time}`)
                    .join("、")}${
                    inlineConflictPeers.length > 2 ? ` 等 ${inlineConflictPeers.length} 场` : ""
                  } 间隔不足 60 分钟`
            }
          />
        )}
        <div className="brief-crm-row">
          {!hideHeader && (
            <div className="brief-crm-field">
              <span className="brief-meta-label">推进阶段</span>
              <Select<JobPipelineStage>
                size="small"
                allowClear
                placeholder="自动判定"
                style={{ width: 126 }}
                value={stageDraft}
                options={PIPELINE_STAGE_OPTIONS}
                onChange={(val) => setStageDraft(val)}
              />
            </div>
          )}
          <div className="brief-crm-field brief-crm-interview">
            <span className="brief-meta-label">
              <CalendarOutlined /> 面试时间
            </span>
            <NativeDatePicker
              size="small"
              showTime={{ format: "HH:mm" }}
              format="YYYY-MM-DD HH:mm"
              placeholder="选择日期时间"
              allowClear
              value={interviewDateDraft}
              onChange={(value) => setInterviewDateDraft(value ?? null)}
              style={{ width: 162 }}
            />
            <Input
              size="small"
              allowClear
              placeholder="例如：本周四 14:30 一面 · 腾讯会议"
              value={interviewNoteDraft}
              onChange={(event) => setInterviewNoteDraft(event.target.value)}
              style={{ flex: 1, minWidth: 140 }}
            />
            {resolvedInterview && (
              <Button
                size="small"
                icon={<DownloadOutlined />}
                onClick={() => void handleExportIcs()}
              >
                导出 .ics
              </Button>
            )}
          </div>
          {extractedHint && (
            <div
              className="brief-interview-hint"
              title={extractedHint.source_excerpt}
            >
              <span className="brief-interview-hint-text">
                {extractedHint.suggested_time.trim()
                  ? `识别到约面 · ${extractedHint.suggested_time.trim()}`
                  : "识别到会议链接"}
              </span>
              <Button
                size="small"
                type="primary"
                onClick={() => applyInterviewHint(extractedHint)}
              >
                {extractedHint.suggested_time.trim() ? "填入面试时间" : "填入会议链接"}
              </Button>
            </div>
          )}
        </div>

        <div className="brief-crm-tags">
          <span className="brief-meta-label">
            <TagOutlined /> 标签
          </span>
          {hideHeader || tagsDraft.length > 0 || tagsExpanded ? (
            <Select
              mode="tags"
              size="small"
              aria-label="岗位自定义标签"
              placeholder="输入标签或选择预设，回车添加"
              autoFocus={tagsExpanded && !hideHeader && tagsDraft.length === 0}
              defaultOpen={tagsExpanded && !hideHeader && tagsDraft.length === 0}
              value={tagsDraft}
              options={PRESET_JOB_TAG_OPTIONS}
              onChange={(values) => handleTagsChange(values)}
              style={{ flex: 1, minWidth: 180 }}
            />
          ) : (
            <Button
              size="small"
              type="dashed"
              icon={<PlusOutlined />}
              onClick={() => setTagsExpanded(true)}
            >
              添加标签
            </Button>
          )}
        </div>

        <div className="brief-crm-notes">
          <div className="brief-crm-notes-head">
            <span className="brief-meta-label">个人备注</span>
            <div className="brief-note-templates">
              {NOTE_TEMPLATES.map((tpl) => (
                <button
                  key={tpl.key}
                  type="button"
                  className="brief-note-tpl-pill"
                  onClick={() => handleAppendNoteTemplate(tpl.body)}
                >
                  {tpl.label}
                </button>
              ))}
            </div>
          </div>
          <Input.TextArea
            autoSize={{ minRows: 2, maxRows: 5 }}
            placeholder="记录一面/二面复盘、面试官关注点、薪资期望或薪资包对比..."
            value={notesDraft}
            onChange={(event) => setNotesDraft(event.target.value)}
          />
          <div className="brief-crm-status-bar">
            <span className="brief-crm-save-status">
              {saveState === "saving" ? (
                <>
                  <LoadingOutlined /> 保存中…
                </>
              ) : saveState === "saved" ? (
                <>
                  <CheckOutlined /> 已保存
                </>
              ) : crmDirty ? (
                "待保存…"
              ) : null}
            </span>
            <div className="brief-crm-status-actions">
              <Button
                size="small"
                type="link"
                icon={<DownloadOutlined />}
                loading={exportingCheatSheet}
                onClick={() => void handleExportCheatSheet()}
                style={{ padding: "0 4px", height: 20, fontSize: 12 }}
              >
                导出速查表
              </Button>
              {!shouldShowRounds && (
                <Button
                  size="small"
                  type="link"
                  icon={<PlusOutlined />}
                  onClick={handleAddRound}
                  style={{ padding: "0 4px", height: 20, fontSize: 12 }}
                >
                  添加面试轮次
                </Button>
              )}
              {crmDirty && (
                <Button
                  size="small"
                  type="link"
                  icon={<SaveOutlined />}
                  onClick={() => void persistCrm(false)}
                  style={{ padding: "0 4px", height: 20, fontSize: 12 }}
                >
                  保存进度
                </Button>
              )}
            </div>
          </div>
        </div>

        {/* ── 多轮面试记录 ── */}
        {shouldShowRounds && (
          <InterviewRoundsEditor
            rounds={roundsDraft}
            onAddRound={handleAddRound}
            onUpdateRound={handleUpdateRound}
            onDeleteRound={handleDeleteRound}
            onExportRoundIcs={handleExportRoundIcs}
            onOpenMeetingLink={handleOpenMeetingLink}
          />
        )}

        {/* ── Offer 对比 ── */}
        {shouldShowOffer && (
          <OfferPackageEditor
            offer={offerDraft}
            estimatedAnnualWan={estimatedAnnualWan}
            onUpdateOffer={handleUpdateOffer}
          />
        )}
      </div>

      {job.platform === "51job" && job.resume_delivery_pending && (
        <Space wrap style={{ marginBottom: 4 }}>
          <Typography.Text type="secondary">此前提交结果未确认，自动重投已暂停。</Typography.Text>
          <Popconfirm title="已在51job核实投递成功？" onConfirm={() => void resolveDelivery(true)}>
            <Button size="small">确认已投递</Button>
          </Popconfirm>
          <Popconfirm
            title="允许下次任务重新投递？"
            description="此前提交结果未确认，重新投递可能重复申请。"
            onConfirm={() => void resolveDelivery(false)}
          >
            <Button size="small">允许重试</Button>
          </Popconfirm>
        </Space>
      )}

      {/* ── 时间线与来源 ── */}
      <div className="brief-meta">
        <MetaItem label="收录时间" value={shortTime(job.created_at)} />
        <MetaItem label="投递时间" value={shortTime(job.resume_sent_at)} />
        <MetaItem label="最近更新" value={shortTime(job.updated_at)} />
        {job.recruiter_active_time?.trim() && (
          <MetaItem label="招聘者活跃" value={job.recruiter_active_time.trim()} />
        )}
        {job.search_query?.trim() && (
          <MetaItem label="搜索词" value={job.search_query.trim()} />
        )}
        {job.source_kind === "recommend" && (
          <MetaItem label="来源" value="推荐位" />
        )}
        {job.greet_variant?.trim() && (
          <MetaItem label="开场白变体" value={job.greet_variant.trim()} />
        )}
        {parsed && parsed.highlights.length > 0 && (
          <MetaItem
            label="岗位条件"
            value={
              <span className="brief-chips">
                {parsed.highlights.map((item) => (
                  <span className="brief-chip" key={item}>
                    {item}
                  </span>
                ))}
              </span>
            }
          />
        )}
      </div>

      {/* ── AI 语义初筛摘要 ── */}
      {(job.pre_match_score != null || job.pre_match_reason?.trim()) && (
        <div className="brief-pre-match">
          <div className="brief-pre-match-head">
            <span className="brief-pre-match-label">AI 初筛</span>
            {job.pre_match_score != null && (
              <Tag color={matchTone(job.pre_match_score)} style={{ margin: 0 }}>
                {job.pre_match_score} 分
              </Tag>
            )}
          </div>
          {job.pre_match_reason?.trim() && (
            <div className="brief-pre-match-reason">{job.pre_match_reason.trim()}</div>
          )}
        </div>
      )}

      {/* ── 同公司跨平台关联记录 ── */}
      {job.cross_platform_siblings && job.cross_platform_siblings.length > 0 && (
        <div className="brief-siblings">
          <div className="brief-siblings-head">
            同公司关联记录 · {job.cross_platform_siblings.length}
          </div>
          <div className="brief-siblings-list">
            {job.cross_platform_siblings.map((sibling) => {
              const siblingPlatform = formatPlatformBadge(sibling.platform);
              const stageLabel = sibling.stage ? PIPELINE_STAGE_LABELS[sibling.stage] : null;
              const createdMs = normalizeEpochMs(sibling.created_at);
              return (
                <button
                  key={sibling.id}
                  type="button"
                  className={`brief-sibling-row${sibling.is_rejected ? " is-rejected" : ""}`}
                  disabled={!onSelectJob}
                  onClick={() => onSelectJob?.(sibling.id)}
                >
                  <Tag color={siblingPlatform.color} style={{ margin: 0 }}>
                    {siblingPlatform.label}
                  </Tag>
                  <span className="brief-sibling-title" title={sibling.title}>
                    {sibling.title}
                  </span>
                  {sibling.is_rejected ? (
                    <Tag color="red" style={{ margin: 0 }}>
                      曾婉拒
                    </Tag>
                  ) : stageLabel ? (
                    <Tag style={{ margin: 0 }}>{stageLabel}</Tag>
                  ) : null}
                  {createdMs > 0 && (
                    <span className="brief-sibling-time">
                      {formatRelativeTime(createdMs)}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* ── JD 正文 ── */}
      {!parsed ? (
        <Skeleton active paragraph={{ rows: 6 }} />
      ) : parsed.empty ? (
        <Empty
          className="brief-empty"
          image={Empty.PRESENTED_IMAGE_SIMPLE}
          description="这个岗位还没抓到岗位描述"
        />
      ) : parsed.sections.length > 0 ? (
        <div className="brief-sections">
          {parsed.sections.map((section, index) => (
            <section
              className={`brief-section is-${sectionTone(section.title)}`}
              key={`${section.title}-${index}`}
            >
              <h4 className="brief-section-title">
                <FileTextOutlined />
                {section.title || "岗位描述"}
              </h4>
              <ol className="brief-section-list">
                {section.items.map((item, itemIndex) => (
                  <li key={itemIndex}>{item}</li>
                ))}
              </ol>
            </section>
          ))}
        </div>
      ) : (
        <Empty
          className="brief-empty"
          image={Empty.PRESENTED_IMAGE_SIMPLE}
          description="该平台的列表页没有岗位描述，可展开下方原文查看抓取到的卡片信息"
        />
      )}

      {/* ── 附加信息 ── */}
      {parsed && (parsed.workplace || parsed.recruiter) && (
        <div className="brief-extra">
          {parsed.workplace && (
            <div className="brief-extra-item">
              <EnvironmentOutlined />
              <span>{parsed.workplace}</span>
            </div>
          )}
          {parsed.recruiter && (
            <div className="brief-extra-item">
              <UserOutlined />
              <span>
                {parsed.recruiter.name}
                {parsed.recruiter.role && ` · ${parsed.recruiter.role}`}
                {parsed.recruiter.company &&
                  parsed.recruiter.company !== job.company_name &&
                  ` · ${parsed.recruiter.company}`}
              </span>
              {parsed.recruiter.status && (
                <Tag className="brief-status">{parsed.recruiter.status}</Tag>
              )}
            </div>
          )}
        </div>
      )}

      {parsed && !parsed.empty && (
        <div className="brief-raw">
          <Button type="link" size="small" onClick={() => setShowRaw((on) => !on)}>
            {showRaw ? "收起原文" : "查看抓取原文"}
          </Button>
          {showRaw && <pre className="brief-raw-text">{parsed.clean_text}</pre>}
        </div>
      )}
    </div>
  );
};

export default JobBrief;
