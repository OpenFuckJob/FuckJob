export type MatchTarget = "Title" | "Company" | "Description" | "All";
export type RuleMode = "ACCEPT" | "REJECT";
export type ConfigGroup =
  | "job"
  | "llm"
  | "greet"
  | "reply"
  | "analysis"
  | "runtime"
  | "browser"
  | "resume"
  | "data"
  | "about";

export interface RegexRule {
  name: string;
  pattern: string;
  target: MatchTarget;
  mode: RuleMode;
}

export interface JobFilterConfig {
  query: string | null;
  city: number | null;
  /** 多目标城市代码列表；为空时兼容读取 city，均为空表示全国 */
  cities?: number[];
  job_type: number;
  salary: number;
  experience: number[];
  dgree: number[];
  industry: number[];
  scale: number[];
  stage: number[];
  keywords: string[];
  exclude_keywords: string[];
  company_keywords: string[];
  company_exclude_keywords: string[];
  enable_semantic_filter: boolean;
  semantic_filter_intent: string | null;
  regex_rules: RegexRule[];
  /** 最低可接受月薪上限（单位 K，例如 20 表示至少 20K），null 表示不限 */
  min_salary_k?: number | null;
  /** 薪资区间最大跨度倍数（如 2.0 过滤 10-30K 等虚标），null 表示不限 */
  max_salary_span_ratio?: number | null;
  /** 是否自动排除“薪资面议”岗位 */
  exclude_negotiable?: boolean;
  /** 同一公司最多建联几个岗位，0 表示不限制 */
  max_greets_per_company?: number;
  /** 同公司冷却天数，0 表示不限 */
  company_cooldown_days?: number;
  /** 曾婉拒公司冷却天数，0 表示不限 */
  rejected_company_cooldown_days?: number;
  /** 是否开启跨平台同岗去重，默认 true */
  enable_cross_platform_dedup?: boolean;
  /** 是否开启外包与派遣岗位识别过滤 */
  exclude_outsourcing_jobs?: boolean;
  /** 补充外包识别关键词 */
  outsourcing_keywords?: string[];
  /** AI 语义初筛通过分，范围 1..100，默认 75 */
  semantic_match_threshold?: number;
}

export const DEFAULT_SEMANTIC_MATCH_THRESHOLD = 75;
export const MIN_SEMANTIC_MATCH_THRESHOLD = 1;
export const MAX_SEMANTIC_MATCH_THRESHOLD = 100;

export interface LiepinFilterConfig {
  dq: string | null;
  salary_code: string | null;
  pub_time: string | null;
  work_year_code: string | null;
  comp_tag: string[];
  active_filter_enabled?: boolean;
  active_threshold?: BossRecruiterActiveThreshold;
  exclude_headhunter_jobs?: boolean;
}

export type BossRecruiterActiveThreshold =
  | "online"
  | "just_active"
  | "three_days"
  | "this_week"
  | "seven_days"
  | "seven_days_text"
  | "two_weeks"
  | "this_month"
  | "two_months"
  | "three_months"
  | "four_months"
  | "five_months"
  | "half_year"
  | "half_year_ago"
  | "disabled";

export interface BossFilterConfig {
  active_filter_enabled: boolean;
  active_threshold: BossRecruiterActiveThreshold;
  exclude_headhunter_jobs: boolean;
}

export interface PlatformFilterConfig {
  boss: BossFilterConfig;
  liepin: LiepinFilterConfig;
  job51?: Job51FilterConfig;
}

export interface Job51FilterConfig {
  salary: string[];
  functions: string[];
  company_size: string[];
  issuedate?: string | null;
}

export const DEFAULT_JOB51_FILTER_CONFIG: Job51FilterConfig = {
  salary: [], functions: [], company_size: [],
};

export const DEFAULT_PLATFORM_FILTER_CONFIG: PlatformFilterConfig = {
  job51: DEFAULT_JOB51_FILTER_CONFIG,
  boss: {
    active_filter_enabled: true,
    active_threshold: "this_week",
    exclude_headhunter_jobs: false,
  },
  liepin: {
    dq: null,
    salary_code: null,
    pub_time: null,
    work_year_code: null,
    comp_tag: [],
  },
};

export type LlmProviderPreset =
  | "anthropic"
  | "deepseek"
  | "openai"
  | "openai_responses"
  | "minimax"
  | "moonshot"
  | "ollama"
  | "openrouter"
  | "trustedrouter"
  | "xiaomi_mimo"
  | "zai";

export interface ModelPricingEntry {
  model_pattern: string;
  input_per_million_cny: number;
  output_per_million_cny: number;
}

export interface LlmConfig {
  provider: LlmProviderPreset;
  base_url: string;
  model: string;
  /** 是否跳过 TLS 证书校验。仅用于自签证书的内网/自建服务，默认关闭 */
  insecure: boolean;
  daily_budget_cny?: number | null;
  model_pricing?: ModelPricingEntry[];
}

/** 主用服务在降级链中的保留标识，其 API Key 沿用旧的存储条目 */
export const PRIMARY_LLM_ENTRY_ID = "primary";

/** 降级链中的一个备用大模型服务 */
export interface LlmProviderEntry {
  /** 稳定标识，用于关联独立存储的 API Key；重排序时不得变化 */
  id: string;
  /** 展示名称，为空时界面回退到模型名 */
  label: string | null;
  provider: LlmProviderPreset;
  base_url: string;
  model: string;
  /** 是否跳过 TLS 证书校验。仅用于自签证书的内网/自建服务，默认关闭 */
  insecure: boolean;
  /** 是否参与降级链 */
  enabled: boolean;
}

/** 大模型调用的重试策略 */
export interface LlmRetryConfig {
  /** 网络类瞬时故障的额外重试次数（不含首次请求），0 表示不重试 */
  network_retry_attempts: number;
  /** 首次重试前的等待毫秒数，之后按指数退避 */
  retry_base_delay_ms: number;
  /** 单次模型请求的超时时间（秒） */
  request_timeout_seconds: number;
}

/** 与 Rust 侧 validate_and_normalize 保持一致的取值区间 */
export const MAX_NETWORK_RETRY_ATTEMPTS = 5;
export const MIN_RETRY_BASE_DELAY_MS = 100;
export const MAX_RETRY_BASE_DELAY_MS = 10_000;
export const DEFAULT_LLM_REQUEST_TIMEOUT_SECONDS = 120;
export const MIN_LLM_REQUEST_TIMEOUT_SECONDS = 1;
export const MAX_LLM_REQUEST_TIMEOUT_SECONDS = 600;

export type ReplayResourceType = "Text" | "Image" | "LLM";

export interface GreetResource {
  /** 是否参与发送；旧配置缺失时视为启用 */
  enabled?: boolean;
  resource_type: ReplayResourceType;
  content: string;
}

export interface ReplyResource {
  resource_type: ReplayResourceType;
  content: string;
}

export interface ReplyRegexRule {
  name: string;
  pattern: string;
  limit: number;
}

export interface ReplyTemplate {
  regex_rule: ReplyRegexRule;
  content: ReplyResource[];
}

export interface GreetVariant {
  id: string;
  name: string;
  enabled: boolean;
  reply_prompt?: string | null;
  template_text?: string | null;
}

export interface GreetConfig {
  enable_llm: boolean;
  reply_prompt: string | null;
  default_template: GreetResource[];
  variants?: GreetVariant[];
}

export interface ReplayConfig {
  /** 只管正则模板这一条路径，不是自动回复的总开关（旧名 enable_auto_replay） */
  enable_template_reply: boolean;
  templates: ReplyTemplate[];
  enable_llm: boolean;
  reply_prompt: string | null;
  background_context: string | null;
  /** 关掉后模型仍会判断投递时机，但只回消息，投递交回人工 */
  enable_auto_send_resume: boolean;
  /** 时间窗内单会话最多自动回复几条，用完挂起转人工 */
  max_auto_replies: number;
  /** 上限所依据的滚动时间窗长度，窗口滑走后额度自动恢复 */
  auto_reply_window_hours?: number;
  /** 超长的求职消息本身就不像真人写的 */
  max_reply_chars: number;
  /** 演练模式：判断与生成照常，但不实际发送，只写日志 */
  dry_run: boolean;
}

/** 与 Rust 侧 ReplayConfig 的 serde 默认值保持一致 */
export const DEFAULT_MAX_AUTO_REPLIES = 5;
export const DEFAULT_AUTO_REPLY_WINDOW_HOURS = 24;
export const DEFAULT_MAX_REPLY_CHARS = 200;
/** 新建正则模板时匹配最近多少条聊天 */
export const DEFAULT_REGEX_RULE_LIMIT = 5;

/** 自动触发岗位分析的时机，一次只能生效一个 */
export type AnalysisTrigger = "off" | "filter_passed" | "greet_sent" | "reply_received";

export interface AnalysisConfig {
  trigger: AnalysisTrigger;
  /** 已有分析结果的岗位不再重复分析 */
  skip_analyzed: boolean;
  /** 单个求职任务内最多自动分析多少个岗位，0 表示不限制 */
  max_per_task: number;
  /** 达到该匹配分才算高匹配岗位，求职数据概览按这个口径统计 */
  high_match_score: number;
}

/** 与 Rust 侧 AnalysisConfig 的 serde 默认值保持一致 */
export const DEFAULT_HIGH_MATCH_SCORE = 80;
export const MIN_HIGH_MATCH_SCORE = 50;
export const DEFAULT_MAX_ANALYSIS_PER_TASK = 20;
export const MAX_ANALYSIS_PER_TASK = 500;

export const DEFAULT_ANALYSIS_CONFIG: AnalysisConfig = {
  trigger: "off",
  skip_analyzed: true,
  max_per_task: DEFAULT_MAX_ANALYSIS_PER_TASK,
  high_match_score: DEFAULT_HIGH_MATCH_SCORE,
};

/**
 * 自动回复的轮询节奏。全局唯一，不随求职方案变化——
 * 一轮轮询会跨越多个岗位、命中多张方案卡，节奏却只能有一套。
 */
export interface ReplyPollingConfig {
  /** 两轮回复之间的基础间隔 */
  interval_minutes: number;
  /** 在基础间隔上叠加的随机抖动上限，精确到秒的固定节律本身就是机器特征 */
  jitter_seconds: number;
  active_hours_enabled: boolean;
  /** 活跃时段起止（0-23，左闭右开）。只约束回复，不约束投递 */
  active_start_hour: number;
  active_end_hour: number;
  /** 单轮最多处理多少个会话，超出的留给下一轮 */
  max_conversations_per_round: number;
  /** 「对方发出消息到我方回复」的目标间隔，轮询间隔本身通常已经填满 */
  humanize_delay_min_seconds: number;
  humanize_delay_max_seconds: number;
}

/** 与 Rust 侧 ReplyPollingConfig 的 serde 默认值保持一致 */
export const DEFAULT_REPLY_POLLING_CONFIG: ReplyPollingConfig = {
  interval_minutes: 5,
  jitter_seconds: 120,
  active_hours_enabled: true,
  active_start_hour: 9,
  active_end_hour: 22,
  max_conversations_per_round: 10,
  humanize_delay_min_seconds: 30,
  humanize_delay_max_seconds: 120,
};

/** 一天的分钟数。投递时段用「零点起的分钟数」表示，才装得下 09:30 这种半点边界 */
export const MINUTES_PER_DAY = 24 * 60;
export const MAX_GREETS_PER_ROUND = 200;
export const DEFAULT_MAX_GREETS_PER_DAY = 50;
export const MAX_GREETS_PER_DAY = 300;
export const MAX_ROUND_MINUTES = 240;
export const MAX_RUN_HOURS = 72;

/** 一段投递时段，以「零点起的分钟数」表示，左闭右开 */
export interface DailyWindow {
  start_minute: number;
  end_minute: number;
}

/**
 * 周期投递的默认参数。
 *
 * 存的是启动弹窗的初值，不是正在跑的任务的参数——任务一旦入队就带着自己的计划
 * 快照，之后改这里不影响它。和轮询节奏一样放在顶层：这是运行节奏，不是求职策略。
 */
export interface PeriodicDeliveryConfig {
  /** 两轮投递之间的间隔 */
  interval_minutes: number;
  /** 是否只在指定时段投递，关掉后全天可投 */
  window_enabled: boolean;
  /** 投递时段，可以有多段：上午一段、下午一段，中间的午休就空出来了 */
  windows: DailyWindow[];
  /** 启动后最多跑多少小时，0 表示不自动结束 */
  max_run_hours: number;
  /** 单轮最多打招呼多少条，0 表示不限。这是「一直在投递、回复轮不上」的正解 */
  max_greets_per_round: number;
  /** 单平台每日最多打招呼条数，0 表示不限制（反封号核心安全护栏） */
  max_greets_per_day?: number;
  /** 单轮最长跑多少分钟，0 表示不限 */
  max_round_minutes: number;
}

/** 与 Rust 侧 PeriodicDeliveryConfig 的 serde 默认值保持一致 */
export const DEFAULT_PERIODIC_DELIVERY_CONFIG: PeriodicDeliveryConfig = {
  interval_minutes: 30,
  window_enabled: false,
  windows: [{ start_minute: 9 * 60, end_minute: 18 * 60 }],
  max_run_hours: 0,
  max_greets_per_round: 30,
  max_greets_per_day: DEFAULT_MAX_GREETS_PER_DAY,
  max_round_minutes: 60,
};

/** 时段格子的粒度：一格一小时 */
export const HOURS_PER_DAY = 24;

/**
 * 把时段列表摊成 24 个小时格的选中状态，供格子控件渲染。
 *
 * 一格代表 `[h:00, h+1:00)`，只要这一小时里有任何一分钟落在时段内就算选中。
 * 半点边界（09:30）因此会被向外取整——格子的粒度只到整点，这是它的取舍
 */
export function windowsToHours(windows: DailyWindow[]): boolean[] {
  const hours = Array.from({ length: HOURS_PER_DAY }, () => false);
  for (const window of windows) {
    const start = Math.max(0, Math.min(MINUTES_PER_DAY, window.start_minute));
    const end = Math.max(0, Math.min(MINUTES_PER_DAY, window.end_minute));
    // 跨零点的段（22:00-06:00）在格子上就是两头都亮，不需要单独的表示法
    const ranges =
      start < end
        ? [[start, end]]
        : start > end
          ? [
              [start, MINUTES_PER_DAY],
              [0, end],
            ]
          : [[0, MINUTES_PER_DAY]]; // 起止相同 = 全天
    for (const [from, to] of ranges) {
      for (let hour = Math.floor(from / 60); hour < Math.ceil(to / 60); hour += 1) {
        if (hour >= 0 && hour < HOURS_PER_DAY) hours[hour] = true;
      }
    }
  }
  return hours;
}

/**
 * 把 24 个小时格合并回时段列表：连续亮着的格子并成一段。
 *
 * 全选返回空数组——空在后端一律读作「不限制」，塞一个 00:00-24:00 进去
 * 只会让每一步判断都多绕一次
 */
export function hoursToWindows(hours: boolean[]): DailyWindow[] {
  const windows: DailyWindow[] = [];
  let start: number | null = null;
  for (let hour = 0; hour <= HOURS_PER_DAY; hour += 1) {
    const on = hour < HOURS_PER_DAY && hours[hour] === true;
    if (on && start === null) start = hour;
    if (!on && start !== null) {
      windows.push({ start_minute: start * 60, end_minute: hour * 60 });
      start = null;
    }
  }
  if (windows.length === 1 && windows[0].start_minute === 0 && windows[0].end_minute === MINUTES_PER_DAY) {
    return [];
  }
  return windows;
}

/**
 * 拟人化强度。只决定扰动幅度，不引入新的数值参数——
 * 休息阈值、停顿长度、打字速度全部由后端从既有配置派生。
 */
export type HumanizeIntensity = "light" | "standard" | "cautious";

/**
 * 拟人化。
 *
 * 平台风控看的不是单次动作像不像人，而是长期模式：每条投递都隔 4 秒、每轮都
 * 正好 30 条——单看每一步都合法，连起来是一条没有呼吸的直线。开启后后端会给
 * 既有的「单轮上限 / 投递间隔 / 停顿」蒙上一层扰动，用户设的量级不变。
 */
export interface HumanizeConfig {
  enabled: boolean;
  intensity: HumanizeIntensity;
  /**
   * 人格种子，由后端首次启用时生成。界面只读不改：改了等于换一个人，
   * 当天已经形成的节奏会整个变掉。
   *
   * 后端刻意把它限制在 2^53 以内，这个字段才能安全地经 JSON 往返
   */
  persona_seed: number;
}

export const DEFAULT_HUMANIZE_CONFIG: HumanizeConfig = {
  enabled: false,
  intensity: "standard",
  persona_seed: 0,
};

/** 读取拟人化配置，旧配置缺这块时回落到「关闭」。 */
export function getHumanizeConfig(config: Pick<AppRuntimeConfig, "humanize_config">): HumanizeConfig {
  return { ...DEFAULT_HUMANIZE_CONFIG, ...(config.humanize_config ?? {}) };
}

export type NotificationProvider = "feishu" | "wecom" | "dingtalk" | "bark" | "generic";

/** 可选实时通知配置（默认关闭，仅在用户主动配置 Webhook 时发送）。 */
export interface NotificationConfig {
  enabled: boolean;
  provider: NotificationProvider;
  webhook_url: string;
  notify_manual_review: boolean;
  notify_risk_alert: boolean;
  notify_hr_reply: boolean;
  enable_interview_reminder?: boolean;
  interview_reminder_minutes?: number;
  enable_daily_digest?: boolean;
  daily_digest_time?: string;
}

export const DEFAULT_NOTIFICATION_CONFIG: NotificationConfig = {
  enabled: false,
  provider: "feishu",
  webhook_url: "",
  notify_manual_review: true,
  notify_risk_alert: true,
  notify_hr_reply: true,
  enable_interview_reminder: true,
  interview_reminder_minutes: 30,
  enable_daily_digest: false,
  daily_digest_time: "21:00",
};

export function getNotificationConfig(
  config: Pick<AppRuntimeConfig, "notification_config">,
): NotificationConfig {
  return { ...DEFAULT_NOTIFICATION_CONFIG, ...(config.notification_config ?? {}) };
}

export interface BrowserConfig {
  user_data_dir: string;
  chrome_exe_path: string | null;
  max_parallel_tasks: number;
}

/** 三个平台可各跑一个任务；同一平台的后续任务排队。 */
export const DEFAULT_MAX_PARALLEL_TASKS = 3;

export type ResumeRoutingTarget = "title" | "jd" | "all";

export interface ResumeRoutingRule {
  id: string;
  name: string;
  enabled: boolean;
  keywords: string[];
  match_target: ResumeRoutingTarget;
  platform?: "boss" | "liepin" | "51job" | null;
  target_resume_name: string;
}

export interface ResumeConfig {
  inject_llm_context: boolean;
  resume_path: string | null;
  resume_content: string | null;
  /** 猎聘聊天中指定投递的附件简历名称；留空时由岗位匹配选择。 */
  liepin_attachment_resume_name: string | null;
  /** BOSS 聊天中指定投递的附件简历名称；留空时按附件状态选择。 */
  boss_attachment_resume_name: string | null;
  /** 前程无忧投递时优先选择的在线/附件简历名称；留空时使用默认简历。 */
  job51_resume_name?: string | null;
  /** 按岗位关键词自动选择附件或在线简历的确定性规则列表 */
  attachment_routing_rules?: ResumeRoutingRule[];
}

/** 一套可独立执行的求职方向、简历与沟通策略。 */
export interface JobProfile {
  id: string;
  name: string;
  description?: string | null;
  archived: boolean;
  job_filter_config: JobFilterConfig;
  platform_filter_config: PlatformFilterConfig;
  resume_config: ResumeConfig;
  greet_config: GreetConfig;
  replay_config: ReplayConfig;
  /** 旧配置没有这块，读取时请使用 getAnalysisConfig 兜底 */
  analysis_config?: AnalysisConfig;
}

export interface AppRuntimeConfig {
  schema_version: number;
  onboarding_completed: boolean;
  job_filter_config: JobFilterConfig;
  platform_filter_config: PlatformFilterConfig;
  llm_config: LlmConfig | null;
  /**
   * 主用大模型是否启用；旧配置缺这块时默认视为启用，停用时只改这个字段，不清除 llm_config
   */
  llm_enabled?: boolean;
  llm_fallbacks: LlmProviderEntry[];
  llm_retry_config: LlmRetryConfig;
  greet_config: GreetConfig;
  replay_config: ReplayConfig;
  analysis_config?: AnalysisConfig;
  /** 旧配置没有这块，读取时请使用 getReplyPollingConfig 兜底 */
  reply_polling_config?: ReplyPollingConfig;
  /** 旧配置没有这块，读取时请使用 getPeriodicDeliveryConfig 兜底 */
  periodic_delivery_config?: PeriodicDeliveryConfig;
  /** 旧配置没有这块，读取时请使用 getHumanizeConfig 兜底 */
  humanize_config?: HumanizeConfig;
  /** 旧配置没有这块，读取时请使用 getNotificationConfig 兜底 */
  notification_config?: NotificationConfig;
  browser_config: BrowserConfig;
  resume_config: ResumeConfig;
  /** 旧配置/测试 mock 可能暂时不包含这两个字段，读取时请使用 getJobProfiles。 */
  job_profiles?: JobProfile[];
  default_job_profile_id?: string;
  /** 全局公司黑名单，跨所有求职方案与平台生效 */
  global_company_blacklist?: string[];
  /** 是否发送桌面系统通知，默认启用 */
  desktop_notifications_enabled?: boolean;
  /** 关闭主窗口时是否隐藏到系统菜单栏/托盘，默认启用 */
  close_to_tray?: boolean;
}

export function isDesktopNotificationsEnabled(
  config: Pick<AppRuntimeConfig, "desktop_notifications_enabled">,
): boolean {
  return config.desktop_notifications_enabled !== false;
}

export function isCloseToTrayEnabled(
  config: Pick<AppRuntimeConfig, "close_to_tray">,
): boolean {
  return config.close_to_tray !== false;
}

export function getGlobalCompanyBlacklist(
  config: Pick<AppRuntimeConfig, "global_company_blacklist">,
): string[] {
  return config.global_company_blacklist ?? [];
}

export function getEffectiveCities(
  filter: Pick<JobFilterConfig, "city" | "cities">,
): number[] {
  if (filter.cities && filter.cities.length > 0) {
    return Array.from(
      new Set(filter.cities.filter((code) => Number.isFinite(code) && code > 0)),
    );
  }
  if (filter.city && filter.city > 0) {
    return [filter.city];
  }
  return [];
}

/** 读取分析配置，旧配置缺这块时回落到「不自动分析」。 */
export function getAnalysisConfig(
  source: Pick<AppRuntimeConfig, "analysis_config"> | Pick<JobProfile, "analysis_config">,
): AnalysisConfig {
  return { ...DEFAULT_ANALYSIS_CONFIG, ...(source.analysis_config ?? {}) };
}

/**
 * 一个大模型服务是否填写完整、可以真正发起调用。
 *
 * 配置页会在服务未填完时保留内存草稿，但不会把不完整内容写入配置文件。
 * 这个判断也用于决定服务能否真正发起调用。
 */
export function isLlmServiceUsable(
  service: Pick<LlmConfig, "base_url" | "model"> | null | undefined,
): boolean {
  return Boolean(service?.base_url.trim() && service.model.trim());
}

/** 是否已经创建主用大模型配置；未填完的内存草稿也算。 */
export function isLlmConfigured(config: Pick<AppRuntimeConfig, "llm_config">): boolean {
  return config.llm_config !== null;
}

/**
 * 返回配置落盘前的第一个可读校验错误；`null` 表示可以保存。
 *
 * 没有配置主用模型是合法状态。只要保留了一条主用或备用服务，它的地址和
 * 模型名称就必须同时填写完整，避免自动保存把编辑到一半的草稿写进配置文件。
 */
export function getAppConfigSaveValidationError(
  config: Pick<AppRuntimeConfig, "llm_config" | "llm_fallbacks">,
): string | null {
  if (config.llm_config) {
    if (!config.llm_config.base_url.trim()) return "主用模型的服务地址不能为空";
    if (!config.llm_config.model.trim()) return "主用模型的模型名称不能为空";
  }

  for (const [index, fallback] of config.llm_fallbacks.entries()) {
    const name = `备用模型 ${index + 1}`;
    if (!fallback.base_url.trim()) return `${name} 的服务地址不能为空`;
    if (!fallback.model.trim()) return `${name} 的模型名称不能为空`;
  }

  return null;
}

/**
 * 主用大模型是否处于可用状态。
 *
 * 旧配置没有 `llm_enabled` 时默认按启用处理；没配置主用服务、
 * 或者服务还没填完时都视为不可用。
 */
export function isLlmActive(
  config: Pick<AppRuntimeConfig, "llm_config" | "llm_enabled">,
): boolean {
  return config.llm_enabled !== false && isLlmServiceUsable(config.llm_config);
}

/** 读取轮询节奏，旧配置缺这块时回落到默认节奏。 */
export function getReplyPollingConfig(config: Pick<AppRuntimeConfig, "reply_polling_config">): ReplyPollingConfig {
  return { ...DEFAULT_REPLY_POLLING_CONFIG, ...(config.reply_polling_config ?? {}) };
}

export function getPlatformFilterConfig(source: Pick<AppRuntimeConfig, "platform_filter_config"> | Pick<JobProfile, "platform_filter_config">): PlatformFilterConfig {
  return {
    job51: {
      ...DEFAULT_JOB51_FILTER_CONFIG,
      ...(source.platform_filter_config?.job51 ?? {}),
    },
    boss: {
      ...DEFAULT_PLATFORM_FILTER_CONFIG.boss,
      ...(source.platform_filter_config?.boss ?? {}),
    },
    liepin: {
      ...DEFAULT_PLATFORM_FILTER_CONFIG.liepin,
      ...(source.platform_filter_config?.liepin ?? {}),
    },
  };
}

/** 读取周期投递默认参数，旧配置缺这块时回落到默认值。 */
export function getPeriodicDeliveryConfig(
  config: Pick<AppRuntimeConfig, "periodic_delivery_config">,
): PeriodicDeliveryConfig {
  return {
    ...DEFAULT_PERIODIC_DELIVERY_CONFIG,
    ...(config.periodic_delivery_config ?? {}),
  };
}

/**
 * 两份周期投递配置是否等价。
 *
 * 「恢复默认」按钮靠它决定该不该置灰。逐字段比而不是 JSON.stringify：后者依赖
 * 键顺序，两份内容相同、来源不同的对象会被判成不等，按钮于是永远亮着。
 * `windows` 是数组，必须按内容比——引用比较对它永远返回 false
 */
export function isSamePeriodicDelivery(
  left: PeriodicDeliveryConfig,
  right: PeriodicDeliveryConfig,
): boolean {
  return (
    left.interval_minutes === right.interval_minutes &&
    left.window_enabled === right.window_enabled &&
    left.max_run_hours === right.max_run_hours &&
    left.max_greets_per_round === right.max_greets_per_round &&
    (left.max_greets_per_day ?? DEFAULT_MAX_GREETS_PER_DAY) ===
      (right.max_greets_per_day ?? DEFAULT_MAX_GREETS_PER_DAY) &&
    left.max_round_minutes === right.max_round_minutes &&
    isSameWindows(left.windows, right.windows)
  );
}

function isSameWindows(left: DailyWindow[], right: DailyWindow[]): boolean {
  return (
    left.length === right.length &&
    left.every(
      (window, index) =>
        window.start_minute === right[index].start_minute &&
        window.end_minute === right[index].end_minute,
    )
  );
}

/** 把旧版顶层求职配置投影为默认方案，供迁移期 UI 安全读取。 */
export function getJobProfiles(config: AppRuntimeConfig): JobProfile[] {
  if (config.job_profiles?.length) return config.job_profiles;
  return [{
    id: config.default_job_profile_id || "default",
    name: "默认求职方案",
    description: "由原有求职配置自动生成",
    archived: false,
    job_filter_config: config.job_filter_config,
    platform_filter_config: getPlatformFilterConfig(config),
    resume_config: config.resume_config,
    greet_config: config.greet_config,
    replay_config: config.replay_config,
    analysis_config: getAnalysisConfig(config),
  }];
}

export function getDefaultJobProfile(config: AppRuntimeConfig): JobProfile {
  const profiles = getJobProfiles(config);
  return profiles.find((profile) => profile.id === config.default_job_profile_id && !profile.archived)
    ?? profiles.find((profile) => !profile.archived)
    ?? profiles[0];
}

export function copyJobProfile(source: JobProfile, id: string, suffix: string): JobProfile {
  return {
    ...structuredClone(source),
    id,
    name: `${source.name} · ${suffix}`,
    archived: false,
  };
}

export function selectProfileAfterRemoval(profiles: JobProfile[], removedId: string): JobProfile | null {
  return profiles.find((profile) => profile.id !== removedId && !profile.archived)
    ?? profiles.find((profile) => profile.id !== removedId)
    ?? null;
}

export type StatusKind = "idle" | "loading" | "saved" | "error";
