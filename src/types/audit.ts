export interface DecisionAuditRecord {
  id: string;
  job_id: string;
  platform: string;
  title: string;
  company_name: string;
  salary: string;
  location?: string | null;
  source_url?: string | null;
  profile_id?: string | null;
  task_id?: string | null;
  outcome: "skipped" | "greeted" | string;
  category: string;
  reason: string;
  matched_rule?: string | null;
  ai_score?: number | null;
  created_at: number;
}

export interface LlmUsageDailyBucket {
  date: string;
  calls: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  estimated_cost_cny: number;
}

export interface LlmUsageTaskBucket {
  task_kind: string;
  calls: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  estimated_cost_cny: number;
}

export interface LlmUsageModelBucket {
  model: string;
  calls: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  estimated_cost_cny: number;
}

export interface LlmUsageSummary {
  days: number;
  total_calls: number;
  total_prompt_tokens: number;
  total_completion_tokens: number;
  total_tokens: number;
  total_cost_cny: number;
  today_tokens: number;
  today_cost_cny: number;
  daily_budget_cny?: number | null;
  budget_exceeded: boolean;
  daily: LlmUsageDailyBucket[];
  by_task: LlmUsageTaskBucket[];
  by_model: LlmUsageModelBucket[];
}

export const DECISION_AUDIT_CATEGORY_MAP: Record<
  string,
  { label: string; color: string }
> = {
  keyword: { label: "关键词", color: "default" },
  salary: { label: "薪资", color: "gold" },
  company_cap: { label: "同公司上限", color: "orange" },
  company_cooldown: { label: "同公司冷却", color: "orange" },
  cross_platform_dup: { label: "跨平台去重", color: "cyan" },
  blacklist: { label: "黑名单", color: "red" },
  outsourcing: { label: "外包过滤", color: "volcano" },
  inactive: { label: "不活跃", color: "default" },
  headhunter: { label: "猎头", color: "volcano" },
  ai: { label: "AI 语义", color: "purple" },
  greet_skip: { label: "打招呼跳过", color: "blue" },
  greeted: { label: "已打招呼", color: "green" },
  other: { label: "其他", color: "default" },
};

export const AUDIT_CATEGORY_LABELS: Record<string, string> = Object.fromEntries(
  Object.entries(DECISION_AUDIT_CATEGORY_MAP).map(([key, meta]) => [key, meta.label]),
);

export const AUDIT_CATEGORY_COLORS: Record<string, string> = Object.fromEntries(
  Object.entries(DECISION_AUDIT_CATEGORY_MAP).map(([key, meta]) => [key, meta.color]),
);

export function getAuditCategoryLabel(category: string, outcome?: string): string {
  if (outcome === "greeted") return "已打招呼";
  return AUDIT_CATEGORY_LABELS[category] ?? "其他";
}

export function getAuditCategoryColor(category: string, outcome?: string): string {
  if (outcome === "greeted") return "green";
  return AUDIT_CATEGORY_COLORS[category] ?? "default";
}

const LLM_TASK_KIND_MAP: Record<string, string> = {
  job_match: "岗位筛选",
  job_filter: "岗位筛选",
  semantic_filter: "岗位筛选",
  filter: "岗位筛选",
  pre_match: "岗位筛选",
  greet: "打招呼",
  greeting: "打招呼",
  job51_apply: "打招呼",
  reply_decision: "自动回复",
  auto_reply: "自动回复",
  reply: "自动回复",
  chat_reply: "自动回复",
  job_analysis: "岗位分析",
  analysis: "岗位分析",
  interview_analysis: "岗位分析",
  interview_prep: "面试冲刺",
  offer_advisor: "Offer 顾问",
  followup_draft: "破冰起草",
  follow_up: "破冰起草",
  followup: "破冰起草",
  follow_up_draft: "破冰起草",
  icebreaker: "破冰起草",
  job_filter_rules: "规则生成",
  keyword_filter: "规则生成",
  rule_gen: "规则生成",
  rule_generation: "规则生成",
  generate_rules: "规则生成",
  keyword_parse: "规则生成",
  parse_keywords: "规则生成",
  resume_parse: "简历解析",
  resume_match: "简历解析",
  parse_resume: "简历解析",
  resume: "简历解析",
  resume_bootstrap: "方案生成",
  preview_greet: "试跑开场白",
  preview_reply: "试跑回复",
  connection_test: "连通测试",
  other: "其他",
};

export interface AgentTokenUsage {
  prompt_tokens?: number | null;
  completion_tokens?: number | null;
  total_tokens?: number | null;
  estimated?: boolean;
}

export type AgentRoundVerdict =
  | { kind: "passed" }
  | { kind: "rejected"; reason: string }
  | { kind: "failed"; reason: string }
  | { kind: string; reason?: string; error?: string };

export interface AgentRoundTrace {
  round: number;
  prompt: string;
  raw: string;
  model?: string | null;
  usage?: AgentTokenUsage | null;
  duration_ms: number;
  verdict: AgentRoundVerdict;
}

export interface AgentTrace {
  id: string;
  task_name: string;
  started_at: string;
  duration_ms: number;
  rounds: AgentRoundTrace[];
  stop?: string | null;
  error?: string | null;
}

export interface ResumeBootstrapSuggestion {
  suggested_profile_name: string;
  target_queries: string[];
  include_keywords: string[];
  exclude_keywords: string[];
  min_salary_k?: number | null;
  semantic_filter_intent: string;
  greeting_template: string;
  summary: string;
}

export interface PromptPreviewResult {
  output: string;
  verdict: string;
  trace_id?: string | null;
  decision_action?: string | null;
  reason?: string | null;
  latency_ms: number;
}

export function formatAgentTraceTaskName(taskName: string): string {
  const trimmed = taskName.trim();
  if (!trimmed) return "其他";
  const mapped = LLM_TASK_KIND_MAP[trimmed.toLowerCase()];
  if (mapped) return mapped;
  return trimmed;
}

export function isAgentTraceAccepted(trace: AgentTrace): boolean {
  if (trace.error) return false;
  if (trace.stop === "first_try" || trace.stop === "recovered") return true;
  const lastRound = trace.rounds[trace.rounds.length - 1];
  return lastRound?.verdict?.kind === "passed";
}

export function getAgentTraceTotalTokens(trace: AgentTrace): number {
  return trace.rounds.reduce((sum, round) => {
    const usage = round.usage;
    if (!usage) return sum;
    if (typeof usage.total_tokens === "number" && Number.isFinite(usage.total_tokens)) {
      return sum + usage.total_tokens;
    }
    const prompt = typeof usage.prompt_tokens === "number" ? usage.prompt_tokens : 0;
    const completion = typeof usage.completion_tokens === "number" ? usage.completion_tokens : 0;
    return sum + prompt + completion;
  }, 0);
}

export function formatLlmTaskKind(taskKind: string): string {
  const normalized = taskKind.trim().toLowerCase();
  return LLM_TASK_KIND_MAP[normalized] ?? "其他";
}

export function formatCny(amount: number): string {
  if (!Number.isFinite(amount) || amount <= 0) return "¥0.00";
  if (amount < 0.01) return `¥${amount.toFixed(4)}`;
  return `¥${amount.toFixed(2)}`;
}

export function formatTokenCount(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return "0 tok";
  if (tokens >= 1_000_000) {
    return `${(tokens / 1_000_000).toFixed(2).replace(/\.?0+$/, "")}M tok`;
  }
  if (tokens >= 1_000) {
    return `${(tokens / 1_000).toFixed(1).replace(/\.0$/, "")}K tok`;
  }
  return `${Math.round(tokens)} tok`;
}

export function normalizeEpochMs(timestamp: number): number {
  if (!Number.isFinite(timestamp) || timestamp <= 0) return 0;
  return timestamp < 1_000_000_000_000 ? timestamp * 1000 : timestamp;
}
