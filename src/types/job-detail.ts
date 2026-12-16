export type JobPlatform = "boss" | "liepin" | "51job";

export type JobPipelineStage =
  | "pending"
  | "applied"
  | "replied"
  | "interview_scheduled"
  | "interviewing"
  | "offer"
  | "rejected"
  | "archived";

export interface InterviewRound {
  id: string;
  round_name: string;
  scheduled_at?: string | null;
  interviewer?: string | null;
  meeting_link?: string | null;
  outcome?: "scheduled" | "passed" | "rejected" | "pending" | string | null;
  notes?: string | null;
}

export interface OfferPackage {
  base_monthly_k?: number | null;
  months?: number | null;
  bonus_note?: string | null;
  equity_note?: string | null;
  sign_on_note?: string | null;
  commute_note?: string | null;
  deadline?: string | null;
}

export interface JobCrmPatch {
  pipeline_stage?: JobPipelineStage | null;
  interview_at?: string | null;
  notes?: string | null;
  interview_rounds?: InterviewRound[];
  offer_package?: OfferPackage | null;
  tags?: string[];
}

export interface ExtractedInterviewHint {
  suggested_time: string;
  meeting_link?: string | null;
  source_excerpt: string;
}

export interface JobDetail {
  source_url?: string | null;
  resume_delivery_pending?: boolean;
  id: string;
  platform?: JobPlatform | "";
  profile_id?: string | null;
  profile_name?: string | null;
  title: string;
  company_name: string;
  detail: string;
  salary: string;
  location: string | null;
  is_reply: boolean;
  is_send_resume: boolean;
  created_at: string;
  resume_sent_at: string | null;
  updated_at: string;
  pipeline_stage?: JobPipelineStage | null;
  notes?: string | null;
  interview_at?: string | null;
  interview_rounds?: InterviewRound[];
  offer_package?: OfferPackage | null;
  tags?: string[];
  recruiter_active_time?: string | null;
  pre_match_score?: number | null;
  pre_match_reason?: string | null;
  search_query?: string | null;
  source_kind?: string | null;
  greet_mode?: string | null;
  greet_variant?: string | null;
  profile_snapshot_id?: string | null;
  source_task_id?: string | null;
}

export interface CrossPlatformSibling {
  id: string;
  platform: string;
  title: string;
  stage?: JobPipelineStage | null;
  is_rejected: boolean;
  created_at: number;
}

export interface CompanyReplyStats {
  total_jobs: number;
  replied_jobs: number;
  rejected_jobs: number;
  reply_rate: number;
}

export type CommunicationStatus =
  | "rejected"
  | "interview_invited"
  | "replied"
  | "no_reply";

export interface JobListItem extends JobDetail {
  communication_status: CommunicationStatus;
  /** 后端双轨状态机计算的有效阶段（平台事实 + 手工覆盖正向合并） */
  effective_stage?: JobPipelineStage;
  /** 零点击列表同步抓到的未读条数（不消红点） */
  unread_count?: number;
  /** 平台侧原始状态提示（例如：收到约面 / 不合适 / 2 条未读） */
  platform_status_tag?: string | null;
  latest_message?: string | null;
  latest_message_at?: number | null;
  latest_message_received?: boolean | null;
  /** HR 已查看最后一条消息但未回复（BOSS lastMessageInfo.status == 2） */
  hr_read?: boolean;
  canonical_company?: string;
  cross_platform_siblings?: CrossPlatformSibling[];
  company_reply_stats?: CompanyReplyStats | null;
  extracted_interview_hint?: ExtractedInterviewHint | null;
}

export interface PlatformSyncMeta {
  platform: string;
  last_synced_at?: string | null;
  watermark_ms: number;
  last_scanned: number;
  last_updated: number;
  last_unread_total: number;
  last_error?: string | null;
  daily_cap_hit_date?: string | null;
  cooldown_until_ms?: number | null;
  backfill_completed?: boolean;
}

export interface SyncStatusSummary {
  platforms: string[];
  scanned: number;
  updated: number;
  unread_total: number;
  interview_detected: number;
  warnings: string[];
  synced_at: string;
}

/* ── 岗位描述的结构化视图 ──
 * 与 Rust 侧 `job_description::ParsedJobDescription` 对应。清洗规则跟着平台
 * 页面结构走，只在后端维护一份：前端另写一套必然和喂给模型的那份漂移。
 * 取数走 `job_description_view` 命令。
 */

export interface JobSection {
  title: string;
  items: string[];
}

export interface Recruiter {
  name: string;
  /** 「在线」「2周内活跃」这类活跃度描述 */
  status: string;
  company: string;
  role: string;
}

export interface ParsedJobDescription {
  /** 结构化后的正文小节；没识别出标题时会有一个标题为空的兜底小节 */
  sections: JobSection[];
  /** 学历、经验、公司规模这类短标签，主要来自猎聘卡片 */
  highlights: string[];
  workplace: string | null;
  recruiter: Recruiter | null;
  /** 清洗后的正文全文，供「查看原文」兜底 */
  clean_text: string;
  /** 洗完没剩下有效内容——页面结构变了或本就没抓到 JD */
  empty: boolean;
}

export interface ChatMessageRecord {
  id: string;
  job_id: string;
  platform?: string;
  conversation_id?: string;
  mid: number;
  received: boolean;
  text: string;
  time: number;
  from_name: string;
}

export interface OverviewMetrics {
  total_jobs: number;
  communicated_jobs: number;
  replied_jobs: number;
  reply_rate: number;
  resume_sent_jobs: number;
  high_match_jobs: number;
  analyzed_jobs?: number;
  interview_jobs: number;
  interview_rate: number;
}

export interface OverviewDailyActivity {
  date: string;
  jobs: number;
  replies: number;
  communicated: number;
  resume_sent: number;
  high_match: number;
}

export interface OverviewSourceSlice {
  source: string;
  count: number;
}

export interface OverviewAttribution {
  label: string;
  total_jobs: number;
  communicated_jobs: number;
  replied_jobs: number;
  reply_rate: number;
  resume_sent_jobs: number;
  interview_jobs: number;
  interview_rate: number;
}

export type OverviewAttributionRow = OverviewAttribution;

export interface OverviewRecommendation {
  id: string;
  kind: string;
  title: string;
  detail: string;
  action_label?: string | null;
  action_payload?: string | null;
}

export interface OverviewConversation {
  job_id: string;
  company_name: string;
  title: string;
  last_message: string;
  last_message_at: number;
  received: boolean;
  has_reply: boolean;
  message_count: number;
}

export interface JobSearchOverview {
  days: number;
  metrics: OverviewMetrics;
  previous_metrics: OverviewMetrics;
  daily_activity: OverviewDailyActivity[];
  source_distribution: OverviewSourceSlice[];
  active_conversations: OverviewConversation[];
  profile_attribution: OverviewAttribution[];
  platform_attribution: OverviewAttribution[];
  query_attribution: OverviewAttribution[];
  greet_mode_attribution: OverviewAttribution[];
  greet_variant_attribution?: OverviewAttributionRow[];
  salary_band_attribution: OverviewAttribution[];
  recommendations?: OverviewRecommendation[];
  insight_summary: string | null;
  high_match_score: number;
}

export interface InterviewConflictSide {
  job_id: string;
  company_name: string;
  job_title: string;
  round_name: string;
  starts_at: string;
  starts_at_ms: number;
  meeting_link?: string | null;
}

export interface InterviewConflictPair {
  first: InterviewConflictSide;
  second: InterviewConflictSide;
  gap_minutes: number;
}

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

export interface WorkspaceSearchHit {
  job_id: string;
  title: string;
  company_name: string;
  platform: string;
  match_field:
    | "title"
    | "company"
    | "notes"
    | "round_notes"
    | "offer"
    | "chat"
    | "jd"
    | "analysis"
    | "tags"
    | string;
  snippet: string;
  score: number;
  updated_at: string;
}

const WORKSPACE_SEARCH_FIELD_LABELS: Record<string, string> = {
  title: "岗位名称",
  company: "公司",
  notes: "个人备注",
  round_notes: "轮次复盘",
  offer: "Offer 方案",
  chat: "聊天记录",
  jd: "岗位 JD",
  analysis: "AI 分析",
  tags: "标签",
};

export function formatWorkspaceSearchField(field: string): string {
  return WORKSPACE_SEARCH_FIELD_LABELS[field] ?? "匹配内容";
}
