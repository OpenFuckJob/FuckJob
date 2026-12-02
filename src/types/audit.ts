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

export const AUDIT_CATEGORY_LABELS: Record<string, string> = {
  keyword: "关键词",
  salary: "薪资",
  company_cap: "同公司上限",
  company_cooldown: "同公司冷却",
  cross_platform_dup: "跨平台去重",
  blacklist: "黑名单",
  inactive: "不活跃",
  headhunter: "猎头",
  ai: "AI 语义",
  greet_skip: "打招呼跳过",
  greeted: "已打招呼",
  other: "其他",
};

export const AUDIT_CATEGORY_COLORS: Record<string, string> = {
  keyword: "default",
  salary: "gold",
  company_cap: "orange",
  company_cooldown: "orange",
  cross_platform_dup: "cyan",
  blacklist: "red",
  inactive: "default",
  headhunter: "volcano",
  ai: "purple",
  greet_skip: "blue",
  greeted: "green",
  other: "default",
};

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
  connection_test: "连通测试",
  other: "其他",
};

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
