import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Button,
  Card,
  Collapse,
  Descriptions,
  Empty,
  Input,
  Progress,
  Row,
  Col,
  Segmented,
  Select,
  Space,
  Spin,
  Tabs,
  Tag,
  Typography,
  message,
} from "antd";
import {
  ArrowLeftOutlined,
  CheckOutlined,
  CopyOutlined,
  DownloadOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import {
  hasAnalysisReport,
  type InterviewJobAnalysis,
  type InterviewPrepPack,
} from "../../types/analysis";
import type { JobDetail } from "../../types/job-detail";
import { AiFeatureGate } from "@/components/AiFeatureGate";
import { copyTextToClipboard } from "@/lib/clipboard";
import { exportTextFile } from "@/lib/export-file";
import type { AnalysisReportTab } from "./job-helpers";

export type { AnalysisReportTab };

const scoreColor = (s: number): string => {
  if (s >= 80) return "#52c41a";
  if (s >= 60) return "#faad14";
  return "#ff4d4f";
};

const PREP_ROUND_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "一面", label: "一面" },
  { value: "二面", label: "二面" },
  { value: "HR 面", label: "HR 面" },
  { value: "终面", label: "终面" },
];

function inferDefaultTargetRound(job: JobDetail, existingPack?: InterviewPrepPack | null): string {
  if (existingPack?.target_round?.trim()) {
    return existingPack.target_round.trim();
  }
  const rounds = job.interview_rounds ?? [];
  const passedCount = rounds.filter((r) => r.outcome === "passed").length;
  const sequence = ["一面", "二面", "HR 面", "终面"];
  return sequence[Math.min(passedCount, sequence.length - 1)];
}

function sanitizePrepPackSegment(value: string | undefined | null, fallback: string): string {
  const cleaned = (value ?? "")
    .trim()
    .replace(/[/\\:*?"<>|\s]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  return cleaned.slice(0, 32) || fallback;
}

export function buildPrepPackFilename(
  job: Pick<JobDetail, "company_name" | "title">,
  pack: Pick<InterviewPrepPack, "target_round">,
): string {
  const companySeg = sanitizePrepPackSegment(job.company_name, "公司");
  const titleSeg = sanitizePrepPackSegment(job.title, "岗位");
  const roundSeg = sanitizePrepPackSegment(pack.target_round, "面试");
  return `面试冲刺包-${companySeg}-${titleSeg}-${roundSeg}.md`;
}

export function formatPrepPackMarkdown(
  job: Pick<JobDetail, "title" | "company_name">,
  pack: InterviewPrepPack,
): string {
  const lines: string[] = [];
  lines.push(`# ${job.title} · ${job.company_name || "目标公司"} · ${pack.target_round} 面试冲刺包`);
  const metaParts = [
    pack.generated_at ? `生成时间：${pack.generated_at}` : "",
    pack.prior_round_feedback_used ? "已结合历史轮次复盘" : "",
  ].filter(Boolean);
  if (metaParts.length > 0) {
    lines.push("", metaParts.join(" · "));
  }

  if (pack.resume_tailor_diffs.length > 0) {
    lines.push("", "## 简历改写建议");
    for (const diff of pack.resume_tailor_diffs) {
      lines.push("", `### ${diff.section}`);
      lines.push(`- 原文：${diff.before}`);
      lines.push(`- 建议改写：${diff.after}`);
      if (diff.rationale) {
        lines.push(`- 改写依据：${diff.rationale}`);
      }
    }
  }

  if (pack.star_pitches.length > 0) {
    lines.push("", "## 2 分钟 STAR 项目话术");
    for (const pitch of pack.star_pitches) {
      lines.push("", `### ${pitch.topic}`);
      lines.push(`- S 情境：${pitch.situation}`);
      lines.push(`- T 任务：${pitch.task}`);
      lines.push(`- A 行动：${pitch.action}`);
      lines.push(`- R 结果：${pitch.result}`);
      lines.push("", `**2 分钟口述稿**`, "", pitch.pitch_2min);
    }
  }

  if (pack.salary_anchor?.trim()) {
    lines.push("", "## 谈薪锚点", "", pack.salary_anchor.trim());
  }

  if (pack.next_round_focus.length > 0) {
    lines.push("", "## 本轮重点考察");
    for (const focus of pack.next_round_focus) {
      lines.push(`- ${focus}`);
    }
  }

  if (pack.interviewer_questions.length > 0) {
    lines.push("", "## 建议反问面试官");
    for (const q of pack.interviewer_questions) {
      lines.push(`- ${q}`);
    }
  }

  return lines.join("\n").trim();
}

export function formatAnalysisMarkdown(
  job: Pick<JobDetail, "title" | "company_name" | "salary" | "location">,
  analysis: InterviewJobAnalysis,
  prepPack?: InterviewPrepPack | null,
): string {
  const lines: string[] = [];
  lines.push(`# ${job.title} · ${job.company_name || "目标公司"} · 面试分析报告`);
  const meta = [
    `匹配度：${analysis.match_score} 分`,
    job.salary ? `薪资：${job.salary}` : "",
    job.location ? `地点：${job.location.trim()}` : "",
    analysis.analyzed_at ? `分析时间：${analysis.analyzed_at}` : "",
  ].filter(Boolean);
  lines.push("", meta.join(" · "));

  if (analysis.fit_summary?.trim()) {
    lines.push("", "## 匹配度总结", "", analysis.fit_summary.trim());
  }

  if (analysis.strengths.length > 0) {
    lines.push("", "## 优势项");
    for (const item of analysis.strengths) lines.push(`- ${item}`);
  }

  if (analysis.risks.length > 0) {
    lines.push("", "## 风险项");
    for (const item of analysis.risks) lines.push(`- ${item}`);
  }

  if (analysis.skill_matrix.length > 0) {
    lines.push("", "## 技能匹配矩阵");
    for (const item of analysis.skill_matrix) {
      lines.push("", `### ${item.requirement}`);
      lines.push(`- 简历证据：${item.resume_evidence}`);
      lines.push(`- 差距：${item.gap}`);
      lines.push(`- 补强建议：${item.prep_action}`);
    }
  }

  if (analysis.likely_questions.length > 0) {
    lines.push("", "## 面试问题预测");
    for (const q of analysis.likely_questions) {
      lines.push("", `### [${q.category}] ${q.question}`);
      lines.push(`- 提问意图：${q.why}`);
      lines.push(`- 回答思路：${q.answer_outline}`);
    }
  }

  if (analysis.questions_to_ask_interviewer.length > 0) {
    lines.push("", "## 建议反问面试官");
    for (const q of analysis.questions_to_ask_interviewer) lines.push(`- ${q}`);
  }

  const effectivePack = prepPack ?? analysis.prep_pack;
  if (effectivePack) {
    lines.push("", "---", "", formatPrepPackMarkdown(job, effectivePack));
  }

  return lines.join("\n").trim();
}

interface AnalysisReportProps {
  job: JobDetail;
  /** 整页形态下的返回入口。放在弹窗里时不传，标题与关闭都交给弹窗 */
  onBack?: () => void;
  aiConfigured: boolean;
  llmConfigured: boolean;
  onConfigureAi: () => void;
  /** 分析完成后通知外部刷新列表上的匹配度 */
  onAnalyzed?: (analysis: InterviewJobAnalysis) => void;
  initialTab?: AnalysisReportTab;
  requestedTab?: { tab: AnalysisReportTab; seq: number } | null;
}

const AnalysisReport = ({
  job,
  onBack,
  aiConfigured,
  llmConfigured,
  onConfigureAi,
  onAnalyzed,
  initialTab,
  requestedTab,
}: AnalysisReportProps) => {
  const [analysis, setAnalysis] = useState<InterviewJobAnalysis | null>(null);
  const [prepPack, setPrepPack] = useState<InterviewPrepPack | null>(null);
  const [targetRound, setTargetRound] = useState<string>(() => inferDefaultTargetRound(job, null));
  const [analysisLoading, setAnalysisLoading] = useState(false);
  const [prepLoading, setPrepLoading] = useState(false);
  const [analysisChecking, setAnalysisChecking] = useState(false);
  const [activeTab, setActiveTab] = useState<string>(
    () => requestedTab?.tab ?? initialTab ?? "overview",
  );
  const [messageApi, contextHolder] = message.useMessage();
  const lastConsumedSeqRef = useRef<number>(requestedTab?.seq ?? 0);
  const prevJobIdRef = useRef<string>(job.id);
  const activeJobIdRef = useRef<string>(job.id);
  const analysisRef = useRef<InterviewJobAnalysis | null>(null);
  const loadSeqRef = useRef(0);
  const analyzeSeqRef = useRef(0);
  const prepSeqRef = useRef(0);

  activeJobIdRef.current = job.id;

  useEffect(() => {
    const jobChanged = prevJobIdRef.current !== job.id;
    prevJobIdRef.current = job.id;
    if (requestedTab && requestedTab.seq !== lastConsumedSeqRef.current) {
      lastConsumedSeqRef.current = requestedTab.seq;
      setActiveTab(requestedTab.tab);
    } else if (jobChanged) {
      setActiveTab(initialTab ?? "overview");
    }
  }, [initialTab, job.id, requestedTab]);

  const loadAnalysis = useCallback(async (jobId: string, currentJob: JobDetail) => {
    const seq = ++loadSeqRef.current;
    setAnalysisChecking(true);
    try {
      const result = await invoke<CommandResult<InterviewJobAnalysis>>(
        "analysis_get_by_job_id",
        { jobId },
      );
      if (activeJobIdRef.current !== jobId || loadSeqRef.current !== seq) {
        return;
      }
      if (result.success && result.data) {
        analysisRef.current = result.data;
        setAnalysis(result.data);
        const existingPack = result.data.prep_pack ?? null;
        setPrepPack(existingPack);
        setTargetRound(inferDefaultTargetRound(currentJob, existingPack));
      } else {
        analysisRef.current = null;
        setAnalysis(null);
        setPrepPack(null);
        setTargetRound(inferDefaultTargetRound(currentJob, null));
      }
    } catch {
      if (activeJobIdRef.current !== jobId || loadSeqRef.current !== seq) {
        return;
      }
      analysisRef.current = null;
      setAnalysis(null);
      setPrepPack(null);
      setTargetRound(inferDefaultTargetRound(currentJob, null));
    } finally {
      if (activeJobIdRef.current === jobId && loadSeqRef.current === seq) {
        setAnalysisChecking(false);
      }
    }
  }, []);

  useEffect(() => {
    activeJobIdRef.current = job.id;
    analyzeSeqRef.current += 1;
    prepSeqRef.current += 1;
    analysisRef.current = null;
    setAnalysis(null);
    setPrepPack(null);
    setTargetRound(inferDefaultTargetRound(job, null));
    setAnalysisLoading(false);
    setPrepLoading(false);
    void loadAnalysis(job.id, job);
  }, [job.id, loadAnalysis]); // eslint-disable-line react-hooks/exhaustive-deps

  const handleRunAnalyze = useCallback(async () => {
    if (!aiConfigured) return;
    const targetJobId = job.id;
    const seq = ++analyzeSeqRef.current;
    setAnalysisLoading(true);
    try {
      const result = await invoke<CommandResult<InterviewJobAnalysis>>(
        "job_analyze",
        { jobId: targetJobId },
      );
      if (activeJobIdRef.current !== targetJobId || analyzeSeqRef.current !== seq) {
        return;
      }
      if (!result.success || result.data === null) {
        messageApi.error(commandErrorMessage(result.error, "分析失败"));
        return;
      }
      analysisRef.current = result.data;
      setAnalysis(result.data);
      if (result.data.prep_pack) {
        setPrepPack(result.data.prep_pack);
      }
      onAnalyzed?.(result.data);
      if (result.data.parse_error) {
        messageApi.warning("分析完成，但结果解析不完整");
      } else {
        messageApi.success("分析完成");
      }
    } catch (error: unknown) {
      if (activeJobIdRef.current !== targetJobId || analyzeSeqRef.current !== seq) {
        return;
      }
      messageApi.error(
        error instanceof Error ? error.message : "分析失败",
      );
    } finally {
      if (activeJobIdRef.current === targetJobId && analyzeSeqRef.current === seq) {
        setAnalysisLoading(false);
      }
    }
  }, [aiConfigured, job.id, messageApi, onAnalyzed]);

  const handleGeneratePrepPack = useCallback(async () => {
    if (!aiConfigured) return;
    const targetJobId = job.id;
    const seq = ++prepSeqRef.current;
    setPrepLoading(true);
    try {
      const result = await invoke<CommandResult<InterviewPrepPack>>(
        "job_generate_interview_prep",
        { jobId: targetJobId, targetRound },
      );
      if (activeJobIdRef.current !== targetJobId || prepSeqRef.current !== seq) {
        return;
      }
      if (!result.success || !result.data) {
        messageApi.error(commandErrorMessage(result.error, "生成冲刺包失败"));
        return;
      }
      const nextPack = result.data;
      setPrepPack(nextPack);
      const currentAnalysis = analysisRef.current;
      if (currentAnalysis && currentAnalysis.job_id === targetJobId) {
        const merged: InterviewJobAnalysis = {
          ...currentAnalysis,
          prep_pack: nextPack,
        };
        analysisRef.current = merged;
        setAnalysis(merged);
        onAnalyzed?.(merged);
      }
      messageApi.success("冲刺包已生成");
    } catch (error: unknown) {
      if (activeJobIdRef.current !== targetJobId || prepSeqRef.current !== seq) {
        return;
      }
      messageApi.error(
        error instanceof Error ? error.message : "生成冲刺包失败",
      );
    } finally {
      if (activeJobIdRef.current === targetJobId && prepSeqRef.current === seq) {
        setPrepLoading(false);
      }
    }
  }, [aiConfigured, job.id, messageApi, onAnalyzed, targetRound]);

  const handleCopyText = useCallback(
    async (text: string, successLabel: string) => {
      const ok = await copyTextToClipboard(text);
      if (ok) {
        messageApi.success(successLabel);
      } else {
        messageApi.warning("复制失败，请手动选中复制");
      }
    },
    [messageApi],
  );

  const hasReport = hasAnalysisReport(analysis);

  const handleCopyHeaderMarkdown = useCallback(async () => {
    if (activeTab === "prep" && prepPack) {
      await handleCopyText(formatPrepPackMarkdown(job, prepPack), "已复制冲刺包 Markdown");
      return;
    }
    if (analysis && hasAnalysisReport(analysis)) {
      await handleCopyText(formatAnalysisMarkdown(job, analysis, prepPack), "已复制 Markdown");
      return;
    }
    if (prepPack) {
      await handleCopyText(formatPrepPackMarkdown(job, prepPack), "已复制冲刺包 Markdown");
    }
  }, [activeTab, analysis, handleCopyText, job, prepPack]);

  const handleExportPrepPack = useCallback(async () => {
    if (!prepPack) return;
    try {
      const status = await exportTextFile({
        defaultFilename: buildPrepPackFilename(job, prepPack),
        content: formatPrepPackMarkdown(job, prepPack),
        mimeType: "text/markdown;charset=utf-8",
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
      });
      if (status === "saved") {
        messageApi.success("已导出冲刺包 Markdown");
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "导出冲刺包失败");
    }
  }, [job, messageApi, prepPack]);

  const analyzeButton = (
    <AiFeatureGate active={aiConfigured} configured={llmConfigured} onConfigure={onConfigureAi}>
      <Button
        type="primary"
        icon={<ThunderboltOutlined />}
        loading={analysisLoading}
        onClick={() => void handleRunAnalyze()}
      >
        {hasReport ? "重新分析" : "开始分析"}
      </Button>
    </AiFeatureGate>
  );

  const copyMarkdownButton =
    hasReport || prepPack ? (
      <Button
        icon={<CopyOutlined />}
        onClick={() => void handleCopyHeaderMarkdown()}
      >
        复制 Markdown
      </Button>
    ) : null;

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        height: onBack ? "100%" : undefined,
        overflowY: onBack ? "auto" : undefined,
        gap: 16,
      }}
    >
      {contextHolder}

      {/* Header：弹窗形态下标题与关闭都由弹窗负责，这一行整体省掉 */}
      {onBack && (
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", flexShrink: 0 }}>
          <Space>
            <Button icon={<ArrowLeftOutlined />} onClick={onBack}>返回</Button>
            <Typography.Title level={5} style={{ margin: 0 }}>
              {job.title} · 面试分析报告
            </Typography.Title>
          </Space>
          <Space>
            {copyMarkdownButton}
            {analyzeButton}
          </Space>
        </div>
      )}

      {/* 岗位基本信息由「岗位详情」页签负责，这里只留触发分析的入口 */}
      {onBack ? (
        <Card size="small" style={{ flexShrink: 0 }}>
          <Descriptions size="small" column={4}>
            <Descriptions.Item label="公司">{job.company_name}</Descriptions.Item>
            <Descriptions.Item label="薪资">{job.salary || "-"}</Descriptions.Item>
            <Descriptions.Item label="地点">{job.location || "-"}</Descriptions.Item>
            <Descriptions.Item label="状态">
              {job.is_send_resume ? <Tag color="blue">已投递</Tag> : <Tag>未投递</Tag>}
            </Descriptions.Item>
          </Descriptions>
        </Card>
      ) : (
        <div style={{ display: "flex", justifyContent: "flex-end", alignItems: "center", gap: 8, flexShrink: 0 }}>
          {copyMarkdownButton}
          {analyzeButton}
        </div>
      )}

      {/* Analysis Content */}
      {analysisChecking ? (
        <div style={{ textAlign: "center", padding: "120px 0" }}>
          <Spin size="large" />
        </div>
      ) : (
        <Tabs
          activeKey={activeTab}
          onChange={setActiveTab}
          items={[
            {
              key: "overview",
              label: "分析概览",
              children: hasReport && analysis ? (
                <OverviewTab a={analysis} />
              ) : (
                <div style={{ textAlign: "center", padding: "96px 0" }}>
                  <Empty description="暂未进行分析，点击右上角按钮开始" />
                </div>
              ),
            },
            {
              key: "skills",
              label: hasReport && analysis
                ? `技能匹配矩阵 · ${analysis.skill_matrix.length}`
                : "技能匹配矩阵",
              children: hasReport && analysis ? (
                <SkillMatrixTab a={analysis} />
              ) : (
                <Empty description="暂无技能匹配数据" />
              ),
            },
            {
              key: "questions",
              label: hasReport && analysis
                ? `面试问题预测 · ${analysis.likely_questions.length}`
                : "面试问题预测",
              children: hasReport && analysis ? (
                <InterviewQuestionsTab a={analysis} />
              ) : (
                <Empty description="暂无面试问题预测" />
              ),
            },
            {
              key: "prep",
              label: "面试冲刺包",
              children: (
                <InterviewPrepPackTab
                  job={job}
                  prepPack={prepPack}
                  targetRound={targetRound}
                  onTargetRoundChange={setTargetRound}
                  loading={prepLoading}
                  aiConfigured={aiConfigured}
                  llmConfigured={llmConfigured}
                  onConfigureAi={onConfigureAi}
                  onGenerate={() => void handleGeneratePrepPack()}
                  onCopyText={handleCopyText}
                  onExportMarkdown={() => void handleExportPrepPack()}
                />
              ),
            },
          ]}
        />
      )}
    </div>
  );
};

/** 报告里所有条目列表共用的行距，逐条读起来不至于挤在一起 */
const bulletListStyle = { margin: 0, paddingLeft: 20, lineHeight: 1.9 } as const;

const OverviewTab = ({ a }: { a: InterviewJobAnalysis }) => (
  <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
    <Card size="small">
      <Row gutter={20} align="middle" wrap={false}>
        <Col flex="none">
          <Progress
            type="circle"
            percent={a.match_score}
            size={116}
            strokeColor={scoreColor(a.match_score)}
            format={(p) => `${p}`}
          />
        </Col>
        <Col flex="auto">
          <Typography.Text strong style={{ fontSize: 15 }}>匹配度总结</Typography.Text>
          <div style={{ marginTop: 6, lineHeight: 1.9 }}>{a.fit_summary}</div>
          <Typography.Text type="secondary" style={{ display: "block", marginTop: 8, fontSize: 12 }}>
            分析时间：{a.analyzed_at}
          </Typography.Text>
        </Col>
      </Row>
    </Card>

    {a.strengths.length > 0 && (
      <Card size="small" title={<Typography.Text strong style={{ color: "#52c41a" }}>优势项</Typography.Text>}>
        <ul style={bulletListStyle}>
          {a.strengths.map((s, i) => <li key={i}>{s}</li>)}
        </ul>
      </Card>
    )}

    {a.risks.length > 0 && (
      <Card size="small" title={<Typography.Text strong style={{ color: "#ff4d4f" }}>风险项</Typography.Text>}>
        <ul style={bulletListStyle}>
          {a.risks.map((r, i) => <li key={i}>{r}</li>)}
        </ul>
      </Card>
    )}

    {a.questions_to_ask_interviewer.length > 0 && (
      <Card size="small" title={<Typography.Text strong>建议反问面试官</Typography.Text>}>
        <ul style={bulletListStyle}>
          {a.questions_to_ask_interviewer.map((q, i) => <li key={i}>{q}</li>)}
        </ul>
      </Card>
    )}

    {a.chat_context && (
      <Card size="small" title={<Typography.Text strong>沟通上下文</Typography.Text>}>
        <div style={{ whiteSpace: "pre-wrap", lineHeight: 1.8 }}>
          {a.chat_context}
        </div>
      </Card>
    )}

    {a.parse_error && (
      <Card size="small" title={<Typography.Text strong type="warning">解析错误：{a.parse_error}</Typography.Text>}>
        <div style={{
          padding: 12,
          background: "var(--of-surface-subtle)",
          color: "var(--of-text)",
          border: "1px solid var(--of-border)",
          borderRadius: 8,
          maxHeight: 300,
          overflowY: "auto",
          whiteSpace: "pre-wrap",
          fontSize: 12,
        }}>
          {a.raw_response}
        </div>
      </Card>
    )}
  </div>
);

const detailTextStyle = {
  whiteSpace: "pre-wrap" as const,
  overflowWrap: "anywhere" as const,
  lineHeight: 1.75,
};

const SkillMatrixTab = ({ a }: { a: InterviewJobAnalysis }) => {
  const allKeys = useMemo(
    () => a.skill_matrix.map((_, idx) => String(idx)),
    [a.skill_matrix],
  );
  const [activeKeys, setActiveKeys] = useState<string[]>([]);

  useEffect(() => {
    setActiveKeys([]);
  }, [a.job_id, a.analyzed_at]);

  if (a.skill_matrix.length === 0) {
    return <Empty description="暂无技能匹配数据" />;
  }

  const allExpanded = activeKeys.length === allKeys.length;

  return (
    <div className="analysis-inline-list">
      <div className="analysis-inline-toolbar">
        <Button
          size="small"
          type="link"
          style={{ padding: 0 }}
          onClick={() => setActiveKeys(allExpanded ? [] : allKeys)}
        >
          {allExpanded ? "全部收起" : "全部展开"}
        </Button>
      </div>
      <Collapse
        size="small"
        activeKey={activeKeys}
        onChange={(keys) =>
          setActiveKeys(Array.isArray(keys) ? keys.map(String) : [String(keys)])
        }
        items={a.skill_matrix.map((item, idx) => ({
          key: String(idx),
          label: (
            <div className="analysis-collapse-head">
              <Typography.Text strong className="analysis-collapse-title">
                {item.requirement}
              </Typography.Text>
              {item.gap?.trim() && (
                <Typography.Text type="secondary" ellipsis className="analysis-collapse-preview">
                  {item.gap}
                </Typography.Text>
              )}
            </div>
          ),
          children: (
            <div className="analysis-detail-grid">
              <div className="analysis-detail-row">
                <span className="analysis-detail-label">JD 要求</span>
                <div style={detailTextStyle}>{item.requirement}</div>
              </div>
              <div className="analysis-detail-row">
                <span className="analysis-detail-label">简历证据</span>
                <div style={detailTextStyle}>{item.resume_evidence || "-"}</div>
              </div>
              <div className="analysis-detail-row">
                <span className="analysis-detail-label">差距</span>
                <div style={detailTextStyle}>{item.gap || "-"}</div>
              </div>
              <div className="analysis-detail-row">
                <span className="analysis-detail-label">补强建议</span>
                <div style={detailTextStyle}>{item.prep_action || "-"}</div>
              </div>
            </div>
          ),
        }))}
      />
    </div>
  );
};

export const SELF_TEST_STORAGE_KEY = "offerflow.interview_self_test.v1";

function readSelfTestStore(): Record<string, string[]> {
  try {
    if (typeof window === "undefined" || !window.localStorage) return {};
    const raw = window.localStorage.getItem(SELF_TEST_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return {};
    }
    const result: Record<string, string[]> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (Array.isArray(v)) {
        result[k] = v.filter((item): item is string => typeof item === "string");
      }
    }
    return result;
  } catch {
    return {};
  }
}

export function readMasteredQuestions(jobId: string): string[] {
  if (!jobId) return [];
  const store = readSelfTestStore();
  return Array.from(new Set(store[jobId] ?? []));
}

export function writeMasteredQuestions(jobId: string, masteredIds: string[]): void {
  if (!jobId) return;
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    const store = readSelfTestStore();
    const unique = Array.from(
      new Set(masteredIds.filter((id) => typeof id === "string" && id.length > 0)),
    );
    if (unique.length === 0) {
      delete store[jobId];
    } else {
      store[jobId] = unique;
    }
    window.localStorage.setItem(SELF_TEST_STORAGE_KEY, JSON.stringify(store));
  } catch {
    // Ignore storage quota or restricted environment errors
  }
}

type QuestionStudyMode = "read" | "quiz";

const QUESTION_MODE_OPTIONS: Array<{ label: string; value: QuestionStudyMode }> = [
  { label: "阅读模式", value: "read" },
  { label: "自测模式", value: "quiz" },
];

const InterviewQuestionsTab = ({ a }: { a: InterviewJobAnalysis }) => {
  const allKeys = useMemo(
    () => a.likely_questions.map((_, idx) => String(idx)),
    [a.likely_questions],
  );
  const questionEntries = useMemo(
    () =>
      a.likely_questions.map((q, index) => ({
        q,
        index,
        questionKey: `${index}:${q.question.trim().slice(0, 48)}`,
      })),
    [a.likely_questions],
  );
  const validKeySet = useMemo(
    () => new Set(questionEntries.map((entry) => entry.questionKey)),
    [questionEntries],
  );
  const [mode, setMode] = useState<QuestionStudyMode>("read");
  const [activeKeys, setActiveKeys] = useState<string[]>([]);
  const [revealedKeys, setRevealedKeys] = useState<Record<string, boolean>>({});
  const [draftAnswers, setDraftAnswers] = useState<Record<string, string>>({});
  const [masteredKeys, setMasteredKeys] = useState<string[]>(() =>
    readMasteredQuestions(a.job_id),
  );

  useEffect(() => {
    setActiveKeys([]);
    setRevealedKeys({});
    setDraftAnswers({});
    setMasteredKeys(readMasteredQuestions(a.job_id));
  }, [a.job_id, a.analyzed_at]);

  if (a.likely_questions.length === 0) {
    return <Empty description="暂无面试问题预测" />;
  }

  const allExpanded = activeKeys.length === allKeys.length;
  const masteredSet = new Set(masteredKeys.filter((k) => validKeySet.has(k)));
  const masteredCount = masteredSet.size;

  const handleToggleMastered = (questionKey: string) => {
    setMasteredKeys((prev) => {
      const nextSet = new Set(prev);
      if (nextSet.has(questionKey)) {
        nextSet.delete(questionKey);
      } else {
        nextSet.add(questionKey);
      }
      const next = Array.from(nextSet);
      writeMasteredQuestions(a.job_id, next);
      return next;
    });
  };

  const handleResetProgress = () => {
    setMasteredKeys([]);
    writeMasteredQuestions(a.job_id, []);
  };

  return (
    <div className="analysis-inline-list">
      <div
        className="analysis-inline-toolbar"
        style={{
          justifyContent: "space-between",
          alignItems: "center",
          flexWrap: "wrap",
          gap: 8,
        }}
      >
        <Segmented<QuestionStudyMode>
          size="small"
          value={mode}
          onChange={setMode}
          options={QUESTION_MODE_OPTIONS}
        />
        {mode === "read" ? (
          <Button
            size="small"
            type="link"
            style={{ padding: 0 }}
            onClick={() => setActiveKeys(allExpanded ? [] : allKeys)}
          >
            {allExpanded ? "全部收起" : "全部展开"}
          </Button>
        ) : (
          <Space size={8} align="center">
            <Typography.Text type="secondary" style={{ fontSize: 12 }}>
              已掌握 {masteredCount} · 总计 {a.likely_questions.length}
            </Typography.Text>
            {masteredCount > 0 && (
              <Button
                size="small"
                type="link"
                style={{ padding: 0 }}
                onClick={handleResetProgress}
              >
                重置进度
              </Button>
            )}
          </Space>
        )}
      </div>
      {mode === "read" ? (
        <Collapse
          size="small"
          activeKey={activeKeys}
          onChange={(keys) =>
            setActiveKeys(Array.isArray(keys) ? keys.map(String) : [String(keys)])
          }
          items={a.likely_questions.map((q, idx) => ({
            key: String(idx),
            label: (
              <div style={{ display: "flex", alignItems: "flex-start", gap: 8 }}>
                <Tag style={{ margin: 0, flexShrink: 0 }}>{q.category}</Tag>
                <Typography.Text strong style={{ lineHeight: 1.6 }}>
                  {q.question}
                </Typography.Text>
              </div>
            ),
            children: (
              <div className="analysis-detail-grid">
                <div className="analysis-detail-row">
                  <span className="analysis-detail-label">提问意图</span>
                  <div style={detailTextStyle}>{q.why}</div>
                </div>
                <div className="analysis-detail-row">
                  <span className="analysis-detail-label">回答思路</span>
                  <div style={detailTextStyle}>{q.answer_outline}</div>
                </div>
              </div>
            ),
          }))}
        />
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {questionEntries.map(({ q, index, questionKey }) => {
            const isRevealed = Boolean(revealedKeys[questionKey]);
            const isMastered = masteredSet.has(questionKey);
            return (
              <Card key={questionKey} size="small">
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div style={{ display: "flex", alignItems: "flex-start", gap: 8 }}>
                    <Tag style={{ margin: 0, flexShrink: 0 }}>{q.category}</Tag>
                    <Typography.Text strong style={{ lineHeight: 1.6 }}>
                      {q.question}
                    </Typography.Text>
                  </div>
                  {q.why?.trim() && (
                    <div className="analysis-detail-row">
                      <span className="analysis-detail-label">提问意图</span>
                      <div style={detailTextStyle}>{q.why}</div>
                    </div>
                  )}
                  <Input.TextArea
                    rows={2}
                    value={draftAnswers[questionKey] ?? ""}
                    onChange={(event) =>
                      setDraftAnswers((prev) => ({
                        ...prev,
                        [questionKey]: event.target.value,
                      }))
                    }
                    placeholder="先写下你的回答要点..."
                    aria-label={`回答要点 ${index + 1}`}
                  />
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      flexWrap: "wrap",
                      gap: 8,
                    }}
                  >
                    <Button
                      size="small"
                      onClick={() =>
                        setRevealedKeys((prev) => ({
                          ...prev,
                          [questionKey]: !prev[questionKey],
                        }))
                      }
                    >
                      {isRevealed ? "收起参考要点" : "显示参考要点"}
                    </Button>
                    <Button
                      size="small"
                      type={isMastered ? "primary" : "default"}
                      icon={isMastered ? <CheckOutlined /> : undefined}
                      onClick={() => handleToggleMastered(questionKey)}
                    >
                      {isMastered ? "已掌握" : "标记已掌握"}
                    </Button>
                  </div>
                  {isRevealed && (
                    <div
                      className="analysis-detail-row"
                      style={{
                        padding: "8px 10px",
                        borderRadius: 8,
                        border: "1px solid var(--of-border)",
                        background: "var(--of-surface-subtle)",
                      }}
                    >
                      <span className="analysis-detail-label">参考要点</span>
                      <div style={detailTextStyle}>{q.answer_outline}</div>
                    </div>
                  )}
                </div>
              </Card>
            );
          })}
        </div>
      )}
    </div>
  );
};

const InterviewPrepPackTab = ({
  job,
  prepPack,
  targetRound,
  onTargetRoundChange,
  loading,
  aiConfigured,
  llmConfigured,
  onConfigureAi,
  onGenerate,
  onCopyText,
  onExportMarkdown,
}: {
  job: JobDetail;
  prepPack: InterviewPrepPack | null;
  targetRound: string;
  onTargetRoundChange: (round: string) => void;
  loading: boolean;
  aiConfigured: boolean;
  llmConfigured: boolean;
  onConfigureAi: () => void;
  onGenerate: () => void;
  onCopyText: (text: string, successLabel: string) => Promise<void>;
  onExportMarkdown: () => void;
}) => {
  const [starActiveKeys, setStarActiveKeys] = useState<string[]>(["0"]);

  useEffect(() => {
    setStarActiveKeys(prepPack && prepPack.star_pitches.length > 0 ? ["0"] : []);
  }, [prepPack]);

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div className="prep-pack-toolbar">
        <div className="prep-pack-controls">
          <Select
            size="small"
            aria-label="目标轮次"
            style={{ width: 108 }}
            value={targetRound}
            options={PREP_ROUND_OPTIONS}
            onChange={onTargetRoundChange}
          />
          <AiFeatureGate active={aiConfigured} configured={llmConfigured} onConfigure={onConfigureAi}>
            <Button
              size="small"
              type="primary"
              icon={<ThunderboltOutlined />}
              loading={loading}
              onClick={onGenerate}
            >
              {prepPack ? "重新生成" : "生成冲刺包"}
            </Button>
          </AiFeatureGate>
        </div>
        {prepPack && (
          <Space size={6} wrap>
            <Button
              size="small"
              icon={<CopyOutlined />}
              onClick={() =>
                void onCopyText(formatPrepPackMarkdown(job, prepPack), "已复制冲刺包 Markdown")
              }
            >
              复制冲刺包 Markdown
            </Button>
            <Button
              size="small"
              icon={<DownloadOutlined />}
              onClick={onExportMarkdown}
            >
              导出 Markdown 文件
            </Button>
          </Space>
        )}
      </div>

      {!prepPack ? (
        <div style={{ textAlign: "center", padding: "64px 0" }}>
          <Empty description="选择目标轮次后生成专属面试冲刺包" />
        </div>
      ) : (
        <>
          <div className="prep-pack-meta">
            <Tag color="purple" style={{ margin: 0 }}>
              {prepPack.target_round}
            </Tag>
            {prepPack.prior_round_feedback_used && (
              <Tag color="blue" style={{ margin: 0 }}>
                已结合历史轮次复盘
              </Tag>
            )}
            {prepPack.generated_at && (
              <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                {prepPack.generated_at}
              </Typography.Text>
            )}
          </div>

          {prepPack.resume_tailor_diffs.length > 0 && (
            <Card size="small" title={<Typography.Text strong>简历改写建议</Typography.Text>}>
              <div className="prep-diff-list">
                {prepPack.resume_tailor_diffs.map((diff, idx) => (
                  <div className="prep-diff-card" key={`${diff.section}-${idx}`}>
                    <div className="prep-diff-head">
                      <Typography.Text strong>{diff.section}</Typography.Text>
                      <Button
                        size="small"
                        type="text"
                        icon={<CopyOutlined />}
                        onClick={() => void onCopyText(diff.after, "已复制改写建议")}
                      >
                        复制改写
                      </Button>
                    </div>
                    <div className="prep-diff-block is-before">
                      <span className="prep-diff-tag">原文</span>
                      <div style={detailTextStyle}>{diff.before}</div>
                    </div>
                    <div className="prep-diff-block is-after">
                      <span className="prep-diff-tag">建议改写</span>
                      <div style={detailTextStyle}>{diff.after}</div>
                    </div>
                    {diff.rationale && (
                      <div className="prep-diff-rationale">{diff.rationale}</div>
                    )}
                  </div>
                ))}
              </div>
            </Card>
          )}

          {prepPack.star_pitches.length > 0 && (
            <Card size="small" title={<Typography.Text strong>2 分钟 STAR 项目话术</Typography.Text>}>
              <Collapse
                size="small"
                activeKey={starActiveKeys}
                onChange={(keys) =>
                  setStarActiveKeys(Array.isArray(keys) ? keys.map(String) : [String(keys)])
                }
                items={prepPack.star_pitches.map((pitch, idx) => ({
                  key: String(idx),
                  label: (
                    <div className="prep-star-head">
                      <Typography.Text strong>{pitch.topic}</Typography.Text>
                      <Button
                        size="small"
                        type="text"
                        icon={<CopyOutlined />}
                        onClick={(event) => {
                          event.stopPropagation();
                          void onCopyText(pitch.pitch_2min, "已复制口述稿");
                        }}
                      >
                        复制口述稿
                      </Button>
                    </div>
                  ),
                  children: (
                    <div className="analysis-detail-grid">
                      <div className="analysis-detail-row">
                        <span className="analysis-detail-label">S · 情境</span>
                        <div style={detailTextStyle}>{pitch.situation}</div>
                      </div>
                      <div className="analysis-detail-row">
                        <span className="analysis-detail-label">T · 任务</span>
                        <div style={detailTextStyle}>{pitch.task}</div>
                      </div>
                      <div className="analysis-detail-row">
                        <span className="analysis-detail-label">A · 行动</span>
                        <div style={detailTextStyle}>{pitch.action}</div>
                      </div>
                      <div className="analysis-detail-row">
                        <span className="analysis-detail-label">R · 结果</span>
                        <div style={detailTextStyle}>{pitch.result}</div>
                      </div>
                      <div className="prep-star-script">
                        <span className="analysis-detail-label">2 分钟口述稿</span>
                        <div style={detailTextStyle}>{pitch.pitch_2min}</div>
                      </div>
                    </div>
                  ),
                }))}
              />
            </Card>
          )}

          {prepPack.salary_anchor?.trim() && (
            <Card size="small" title={<Typography.Text strong>谈薪锚点</Typography.Text>}>
              <div style={detailTextStyle}>{prepPack.salary_anchor}</div>
            </Card>
          )}

          {prepPack.next_round_focus.length > 0 && (
            <Card size="small" title={<Typography.Text strong>本轮重点考察</Typography.Text>}>
              <ul style={bulletListStyle}>
                {prepPack.next_round_focus.map((item, idx) => (
                  <li key={idx}>{item}</li>
                ))}
              </ul>
            </Card>
          )}

          {prepPack.interviewer_questions.length > 0 && (
            <Card size="small" title={<Typography.Text strong>建议反问面试官</Typography.Text>}>
              <ul style={bulletListStyle}>
                {prepPack.interviewer_questions.map((item, idx) => (
                  <li key={idx}>{item}</li>
                ))}
              </ul>
            </Card>
          )}
        </>
      )}
    </div>
  );
};

export default AnalysisReport;
