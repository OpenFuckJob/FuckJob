export interface ResumeTailorDiff {
  section: string;
  before: string;
  after: string;
  rationale: string;
}

export interface StarPitch {
  topic: string;
  situation: string;
  task: string;
  action: string;
  result: string;
  pitch_2min: string;
}

export interface InterviewPrepPack {
  generated_at: string;
  target_round: string;
  resume_tailor_diffs: ResumeTailorDiff[];
  star_pitches: StarPitch[];
  salary_anchor: string;
  next_round_focus: string[];
  interviewer_questions: string[];
  prior_round_feedback_used: boolean;
}

export interface InterviewJobAnalysis {
  job_id: string;
  analyzed_at: string;
  fit_summary: string;
  match_score: number;
  strengths: string[];
  risks: string[];
  skill_matrix: SkillEvidence[];
  likely_questions: InterviewQuestion[];
  questions_to_ask_interviewer: string[];
  search_summary: string;
  search_sources: SearchSource[];
  chat_context: string;
  raw_response: string;
  parse_error?: string | null;
  prep_pack?: InterviewPrepPack | null;
}

export interface SearchSource {
  title: string;
  url: string;
  snippet: string;
}

export interface SkillEvidence {
  requirement: string;
  resume_evidence: string;
  gap: string;
  prep_action: string;
}

export interface InterviewQuestion {
  category: string;
  question: string;
  why: string;
  answer_outline: string;
}

/**
 * 仅当解析无错误且存在实质评估摘要时，才视为已完成匹配度分析（排除仅含面试冲刺包的空壳记录）。
 * 与 Rust 侧 `auto_analysis::is_analysis_complete` / `command/job.rs` 保持一致。
 */
export function hasCompletedAnalysisScore(
  analysis?: InterviewJobAnalysis | null,
): boolean {
  return Boolean(
    analysis &&
      !analysis.parse_error &&
      analysis.fit_summary.trim().length > 0,
  );
}

/**
 * 是否存在真实分析报告（含已完成分析或带 `parse_error` 的失败分析尝试，排除仅含冲刺包的空壳记录）。
 */
export function hasAnalysisReport(
  analysis?: InterviewJobAnalysis | null,
): boolean {
  return Boolean(
    analysis &&
      (Boolean(analysis.parse_error) || analysis.fit_summary.trim().length > 0),
  );
}
