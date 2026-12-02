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
