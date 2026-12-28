use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use super::profile::{ActiveJobProfile, JobProfile};

pub const CURRENT_SCHEMA_VERSION: u32 = 3;
pub const MIN_PARALLEL_TASKS: usize = 1;
pub const MAX_PARALLEL_TASKS: usize = 3;
pub const DEFAULT_JOB_PROFILE_ID: &str = "default";
pub const DEFAULT_JOB_PROFILE_NAME: &str = "默认求职方案";

pub(super) fn default_greet_config() -> GreetConfig {
    GreetConfig {
        enable_llm: false,
        reply_prompt: None,
        default_template: Vec::new(),
        variants: Vec::new(),
    }
}

// 下面两个和 `default_greet_config` 一样，既供 `default_app_config` 组装，
// 也作为 serde 的缺省来源：配置文件里整段缺失时得有个兜底，
// 否则少一个键就会让整份配置反序列化失败、用户直接进不去应用
pub(super) fn default_job_filter_config() -> JobFilterConfig {
    JobFilterConfig {
        query: Some("Rust 工程师".to_string()),
        city: None,
        cities: Vec::new(),
        job_type: 0,
        salary: 0,
        experience: Vec::new(),
        dgree: Vec::new(),
        industry: Vec::new(),
        scale: Vec::new(),
        stage: Vec::new(),
        keywords: Vec::new(),
        exclude_keywords: Vec::new(),
        company_keywords: Vec::new(),
        company_exclude_keywords: Vec::new(),
        min_salary_k: None,
        max_salary_span_ratio: None,
        exclude_negotiable: false,
        max_greets_per_company: 0,
        company_cooldown_days: 0,
        rejected_company_cooldown_days: 0,
        enable_cross_platform_dedup: default_enable_cross_platform_dedup(),
        exclude_outsourcing_jobs: false,
        outsourcing_keywords: Vec::new(),
        semantic_match_threshold: default_semantic_match_threshold(),
        enable_semantic_filter: false,
        semantic_filter_intent: None,
        regex_rules: Vec::new(),
    }
}

pub(super) fn default_replay_config() -> ReplayConfig {
    ReplayConfig {
        enable_template_reply: false,
        templates: Vec::new(),
        enable_llm: false,
        reply_prompt: None,
        background_context: None,
        enable_auto_send_resume: default_enable_auto_send_resume(),
        max_auto_replies: default_max_auto_replies(),
        auto_reply_window_hours: default_auto_reply_window_hours(),
        max_reply_chars: default_max_reply_chars(),
        dry_run: false,
    }
}

pub(super) fn default_resume_config() -> ResumeConfig {
    ResumeConfig {
        inject_llm_context: false,
        resume_path: None,
        resume_content: None,
        liepin_attachment_resume_name: None,
        boss_attachment_resume_name: None,
        job51_resume_name: None,
        attachment_routing_rules: Vec::new(),
    }
}

/// 用户数据目录留空由 `ensure_browser_user_data_dir` 在加载时按平台补全，
/// 这里不碰文件系统：解析配置是纯函数，测试才不必先搭一套目录
fn default_browser_config() -> BrowserConfig {
    BrowserConfig {
        user_data_dir: String::new(),
        chrome_exe_path: None,
        max_parallel_tasks: default_max_parallel_tasks(),
    }
}

pub fn default_app_config() -> AppRuntimeConfig {
    let job_filter_config = default_job_filter_config();
    let platform_filter_config = PlatformFilterConfig::default();
    let greet_config = default_greet_config();
    let replay_config = default_replay_config();
    let resume_config = default_resume_config();
    let default_profile = JobProfile {
        id: DEFAULT_JOB_PROFILE_ID.to_string(),
        name: DEFAULT_JOB_PROFILE_NAME.to_string(),
        description: None,
        archived: false,
        job_filter_config: job_filter_config.clone(),
        platform_filter_config: platform_filter_config.clone(),
        resume_config: resume_config.clone(),
        greet_config: greet_config.clone(),
        replay_config: replay_config.clone(),
        analysis_config: AnalysisConfig::default(),
    };

    AppRuntimeConfig {
        schema_version: CURRENT_SCHEMA_VERSION,
        onboarding_completed: false,
        llm_config: None,
        llm_enabled: None,
        llm_fallbacks: Vec::new(),
        llm_retry_config: LlmRetryConfig::default(),
        job_profiles: vec![default_profile],
        default_job_profile_id: DEFAULT_JOB_PROFILE_ID.to_string(),
        active_job_profile: None,
        job_filter_config,
        platform_filter_config,
        greet_config,
        replay_config,
        analysis_config: AnalysisConfig::default(),
        reply_polling_config: ReplyPollingConfig::default(),
        periodic_delivery_config: PeriodicDeliveryConfig::default(),
        humanize_config: HumanizeConfig::default(),
        notification_config: NotificationConfig::default(),
        desktop_notifications_enabled: true,
        close_to_tray: true,
        global_company_blacklist: Vec::new(),
        browser_config: default_browser_config(),
        resume_config,
    }
}

// ================================
// RPA 全局运行时配置
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AppRuntimeConfig {
    #[serde(default)]
    pub schema_version: u32,

    #[serde(default)]
    pub onboarding_completed: bool,

    /// 主用大模型服务，同时也是降级链的首位
    #[serde(default)]
    pub llm_config: Option<LlmConfig>,

    /// 主用大模型是否启用。旧配置没有这块时默认按启用处理，停用时只改这个字段
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_enabled: Option<bool>,

    /// 主用服务不可用时按顺序尝试的备用服务
    #[serde(default)]
    pub llm_fallbacks: Vec<LlmProviderEntry>,

    /// 大模型调用的重试策略
    #[serde(default)]
    pub llm_retry_config: LlmRetryConfig,

    /// 可复用的求职方案卡。方案卡是持久化主数据，顶层五块配置仅作为默认方案的兼容镜像。
    #[serde(default)]
    pub job_profiles: Vec<JobProfile>,

    /// 未显式选择方案时使用的方案标识
    #[serde(default = "default_job_profile_id")]
    pub default_job_profile_id: String,

    /// 队列执行快照所绑定的方案元信息，不写入配置文件。
    #[serde(skip)]
    pub active_job_profile: Option<ActiveJobProfile>,

    /// 岗位筛选配置
    #[serde(default = "default_job_filter_config")]
    pub job_filter_config: JobFilterConfig,

    /// 平台专属搜索筛选配置
    #[serde(default)]
    pub platform_filter_config: PlatformFilterConfig,

    /// 主动打招呼配置
    #[serde(default = "default_greet_config")]
    pub greet_config: GreetConfig,

    /// 自动回复配置
    #[serde(default = "default_replay_config")]
    pub replay_config: ReplayConfig,

    /// 岗位自动分析配置
    #[serde(default)]
    pub analysis_config: AnalysisConfig,

    /// 自动回复轮询节奏。全局唯一，不随求职方案变化
    #[serde(default)]
    pub reply_polling_config: ReplyPollingConfig,

    /// 周期投递的默认参数。启动任务时把它当初值带进弹窗，改动只对那次任务生效
    #[serde(default)]
    pub periodic_delivery_config: PeriodicDeliveryConfig,

    /// 拟人化。和轮询节奏一样是全局运行行为，不随求职方案变化
    #[serde(default)]
    pub humanize_config: HumanizeConfig,

    /// 实时通知（Webhook），全局运行配置，默认关闭
    #[serde(default)]
    pub notification_config: NotificationConfig,

    /// 系统原生桌面通知（无需 Webhook，默认开启）
    #[serde(default = "default_true")]
    pub desktop_notifications_enabled: bool,

    /// 关闭主窗口时最小化到系统托盘而非直接退出进程（默认开启）
    #[serde(default = "default_true")]
    pub close_to_tray: bool,

    /// 跨求职方案与跨平台生效的全局公司屏蔽名单（子串匹配，不区分大小写）
    #[serde(default)]
    pub global_company_blacklist: Vec<String>,

    /// 浏览器运行配置
    #[serde(default = "default_browser_config")]
    pub browser_config: BrowserConfig,

    /// 简历配置
    #[serde(default = "default_resume_config")]
    pub resume_config: ResumeConfig,
}

fn default_job_profile_id() -> String {
    DEFAULT_JOB_PROFILE_ID.to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LlmProviderPreset {
    Anthropic,
    #[serde(rename = "deepseek")]
    DeepSeek,
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    #[serde(rename = "minimax")]
    MiniMax,
    Moonshot,
    Ollama,
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "trustedrouter")]
    TrustedRouter,
    XiaomiMimo,
    #[serde(rename = "zai")]
    ZAi,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ModelPricingRule {
    pub model_pattern: String,
    #[serde(default)]
    pub input_per_million_cny: f64,
    #[serde(default)]
    pub output_per_million_cny: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LlmConfig {
    pub provider: LlmProviderPreset,
    pub base_url: String,
    pub model: String,
    /// 是否跳过 TLS 证书校验。仅用于自签证书的内网/自建服务，默认关闭；
    /// 开启后中间人可窃取传输内容（含 API Key），切勿对公网服务开启。
    #[serde(default)]
    pub insecure: bool,
    /// 每日 AI 费用软预算上限（元 CNY），None 表示不限
    #[serde(default)]
    pub daily_budget_cny: Option<f64>,
    /// 自定义模型单价规则（按每百万 Token 人民币计费）
    #[serde(default)]
    pub model_pricing: Vec<ModelPricingRule>,
}

/// 一个大模型服务是否填写完整、可以真正发起调用。
///
/// 历史坏配置或页面内存草稿可能暂时缺少地址或模型名。它们既不能落盘，也不能进入
/// 调用链；页面补全后才会恢复自动保存。获取模型列表和保存凭据均不依赖草稿落盘。
pub(super) fn service_is_usable(base_url: &str, model: &str) -> bool {
    !base_url.trim().is_empty() && !model.trim().is_empty()
}

impl LlmConfig {
    pub fn is_usable(&self) -> bool {
        service_is_usable(&self.base_url, &self.model)
    }
}

/// 主用服务在降级链中的保留标识。它的 API Key 仍存放在旧的 keyring 条目里，
/// 这样老用户升级后无需重新填写密钥。
pub const PRIMARY_LLM_ENTRY_ID: &str = "primary";

/// 降级链中的一个备用大模型服务。
/// 主用服务仍由 `llm_config` 承载，本列表按顺序作为它的后备。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LlmProviderEntry {
    /// 稳定标识，用于关联独立存储的 API Key；由前端生成，重排序时不得变化
    pub id: String,

    /// 展示名称，为空时界面回退到「服务预设 + 模型名」
    #[serde(default)]
    pub label: Option<String>,

    pub provider: LlmProviderPreset,

    pub base_url: String,

    pub model: String,

    /// 是否跳过 TLS 证书校验。仅用于自签证书的内网/自建服务，默认关闭；
    /// 开启后中间人可窃取传输内容（含 API Key），切勿对公网服务开启。
    #[serde(default)]
    pub insecure: bool,

    /// 是否参与降级链。关闭后保留配置但不再被调用
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl LlmProviderEntry {
    pub fn is_usable(&self) -> bool {
        service_is_usable(&self.base_url, &self.model)
    }
}

fn default_true() -> bool {
    true
}

/// 大模型调用的重试策略
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LlmRetryConfig {
    /// 网络类瞬时故障的额外重试次数（不含首次请求），0 表示不重试
    #[serde(default = "default_network_retry_attempts")]
    pub network_retry_attempts: u32,

    /// 首次重试前的等待毫秒数，之后按指数退避
    #[serde(default = "default_retry_base_delay_ms")]
    pub retry_base_delay_ms: u64,

    /// 单次大模型请求的超时时间（秒）
    #[serde(default = "default_request_timeout_seconds")]
    pub request_timeout_seconds: u64,
}

fn default_network_retry_attempts() -> u32 {
    2
}

fn default_retry_base_delay_ms() -> u64 {
    500
}

fn default_request_timeout_seconds() -> u64 {
    120
}

impl Default for LlmRetryConfig {
    fn default() -> Self {
        Self {
            network_retry_attempts: default_network_retry_attempts(),
            retry_base_delay_ms: default_retry_base_delay_ms(),
            request_timeout_seconds: default_request_timeout_seconds(),
        }
    }
}

/// 重试次数上限。再多也救不回真正故障的服务，只会拖慢整轮求职
pub const MAX_NETWORK_RETRY_ATTEMPTS: u32 = 5;
/// 重试等待时长的允许区间（毫秒）
pub const MIN_RETRY_BASE_DELAY_MS: u64 = 100;
pub const MAX_RETRY_BASE_DELAY_MS: u64 = 10_000;
/// 单次大模型请求超时的允许区间（秒）
pub const MIN_LLM_REQUEST_TIMEOUT_SECONDS: u64 = 1;
pub const MAX_LLM_REQUEST_TIMEOUT_SECONDS: u64 = 600;

/// 降级链中的一环，屏蔽「主用配置」与「备用条目」之间的结构差异。
/// 调用方只需按顺序遍历，不必关心某一环来自哪张表。
#[derive(Debug, Clone, PartialEq)]
pub struct LlmChainLink {
    pub id: String,
    pub label: Option<String>,
    pub provider: LlmProviderPreset,
    pub base_url: String,
    pub model: String,
    /// 是否跳过 TLS 证书校验（来自主用配置或备用条目的 insecure 字段）
    pub insecure: bool,
}

impl LlmChainLink {
    /// 日志与错误提示里使用的可读名称
    pub fn display_name(&self) -> String {
        match self.label.as_deref() {
            Some(label) if !label.trim().is_empty() => label.to_string(),
            _ => self.model.clone(),
        }
    }

    /// 是否为主用服务（其 API Key 存放在旧的 keyring 条目中）
    pub fn is_primary(&self) -> bool {
        self.id == PRIMARY_LLM_ENTRY_ID
    }
}

impl AppRuntimeConfig {
    /// 主用大模型是否已经配置。
    pub fn llm_configured(&self) -> bool {
        self.llm_config.is_some()
    }

    /// 主用大模型是否当前可用。
    ///
    /// 旧配置没有 `llm_enabled` 时默认视为启用；没配置主用服务、
    /// 或者服务还没填完（缺地址或模型名）时都不可用。
    pub fn llm_active(&self) -> bool {
        self.llm_enabled.unwrap_or(true)
            && self
                .llm_config
                .as_ref()
                .is_some_and(|primary| primary.is_usable())
    }

    /// 按调用顺序返回大模型降级链：主用服务在前，其后是处于启用状态的备用服务。
    /// 未配置或已停用主用服务时返回空链，调用方据此阻止模型调用。
    pub fn llm_chain(&self) -> Vec<LlmChainLink> {
        // 全局的 AI 功能门禁都以「主用服务是否可用」为准，
        // 这里必须保持一致：没有主用服务或已停用时整条链都不可用，而不是退而使用备用服务。
        if !self.llm_active() {
            return Vec::new();
        }

        let Some(primary) = self.llm_config.as_ref() else {
            return Vec::new();
        };
        if !service_is_usable(&primary.base_url, &primary.model) {
            return Vec::new();
        }

        let mut chain = Vec::with_capacity(self.llm_fallbacks.len() + 1);
        chain.push(LlmChainLink {
            id: PRIMARY_LLM_ENTRY_ID.to_string(),
            label: None,
            provider: primary.provider.clone(),
            base_url: primary.base_url.clone(),
            model: primary.model.clone(),
            insecure: primary.insecure,
        });

        chain.extend(
            self.llm_fallbacks
                .iter()
                // 宽容读取出的历史草稿不参与调用；新的持久化路径会拒绝此类条目。
                .filter(|entry| entry.enabled && entry.is_usable())
                .map(|entry| LlmChainLink {
                    id: entry.id.clone(),
                    label: entry.label.clone(),
                    provider: entry.provider.clone(),
                    base_url: entry.base_url.clone(),
                    model: entry.model.clone(),
                    insecure: entry.insecure,
                }),
        );

        chain
    }
}

// ================================
// 平台专属筛选配置
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct PlatformFilterConfig {
    #[serde(default)]
    pub boss: BossFilterConfig,
    #[serde(default)]
    pub liepin: LiepinFilterConfig,
    #[serde(default)]
    pub job51: Job51FilterConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct Job51FilterConfig {
    #[serde(default)]
    pub salary: Vec<String>,
    #[serde(default)]
    pub functions: Vec<String>,
    #[serde(default)]
    pub company_size: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuedate: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BossFilterConfig {
    #[serde(default = "default_boss_active_filter_enabled")]
    pub active_filter_enabled: bool,
    #[serde(default)]
    pub active_threshold: BossRecruiterActiveThreshold,
    #[serde(default)]
    pub exclude_headhunter_jobs: bool,
}

impl Default for BossFilterConfig {
    fn default() -> Self {
        Self {
            active_filter_enabled: default_boss_active_filter_enabled(),
            active_threshold: BossRecruiterActiveThreshold::default(),
            exclude_headhunter_jobs: false,
        }
    }
}

fn default_boss_active_filter_enabled() -> bool {
    true
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BossRecruiterActiveThreshold {
    Online,
    JustActive,
    ThreeDays,
    ThisWeek,
    SevenDays,
    SevenDaysText,
    TwoWeeks,
    ThisMonth,
    TwoMonths,
    ThreeMonths,
    FourMonths,
    FiveMonths,
    HalfYear,
    HalfYearAgo,
    Disabled,
}

impl Default for BossRecruiterActiveThreshold {
    fn default() -> Self {
        Self::ThisWeek
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct LiepinFilterConfig {
    #[serde(default)]
    pub dq: Option<String>,
    #[serde(default)]
    pub salary_code: Option<String>,
    #[serde(default)]
    pub pub_time: Option<String>,
    #[serde(default)]
    pub work_year_code: Option<String>,
    #[serde(default)]
    pub comp_tag: Vec<String>,
    #[serde(default)]
    pub active_filter_enabled: bool,
    #[serde(default)]
    pub active_threshold: BossRecruiterActiveThreshold,
    #[serde(default)]
    pub exclude_headhunter_jobs: bool,
}

// ================================
// 岗位筛选配置
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct JobFilterConfig {
    // 基础配置
    pub query: Option<String>,
    /// 目标城市
    pub city: Option<i64>,
    /// 多城市目标列表（为空时回退到单城市 `city`）
    #[serde(default)]
    pub cities: Vec<i64>,

    /// 求职类型 jobType
    pub job_type: i64,

    /// 薪资待遇
    pub salary: i64,

    /// 工作经验
    pub experience: Vec<i64>,

    /// 学历
    pub dgree: Vec<i64>,

    /// 公司行业
    pub industry: Vec<i64>,

    /// 公司规模
    pub scale: Vec<i64>,

    /// 融资情况
    pub stage: Vec<i64>,

    // 高级配置
    /// 岗位title普通关键词
    pub keywords: Vec<String>,

    /// 排除岗位title关键词
    pub exclude_keywords: Vec<String>,

    /// 公司关键字
    pub company_keywords: Vec<String>,

    /// 排除公司关键字
    pub company_exclude_keywords: Vec<String>,

    /// 本地真实月薪下限（单位 K，如 15 表示过滤最高薪不足 15K 的岗位），None 表示不限
    #[serde(default)]
    pub min_salary_k: Option<u32>,

    /// 薪资上限/下限最大允许跨度倍数（如 2.0 过滤 8-20K 等虚标宽跨度岗位），None 表示不限
    #[serde(default)]
    pub max_salary_span_ratio: Option<f32>,

    /// 是否排除「面议」薪资岗位
    #[serde(default)]
    pub exclude_negotiable: bool,

    /// 同一公司最多建联几个岗位（0 表示不限，推荐 1-2 避免重复轰炸同一公司 HR）
    #[serde(default)]
    pub max_greets_per_company: u32,

    /// 同一公司冷却天数（0 表示不限），冷却期内跳过该法人的其他岗位
    #[serde(default)]
    pub company_cooldown_days: u32,

    /// 曾明确婉拒公司的冷却天数（0 表示不限），跨岗位删除后仍持久生效
    #[serde(default)]
    pub rejected_company_cooldown_days: u32,

    /// 是否开启跨平台同公司同岗位自动去重（默认开启）
    #[serde(default = "default_enable_cross_platform_dedup")]
    pub enable_cross_platform_dedup: bool,

    /// 是否开启零 LLM 外包 / 劳务派遣 / OD / 驻场岗位识别过滤（默认关闭）
    #[serde(default)]
    pub exclude_outsourcing_jobs: bool,

    /// 自定义外包 / 派遣识别词（与内置名单合并，跨公司名、标题与 JD 生效）
    #[serde(default)]
    pub outsourcing_keywords: Vec<String>,

    /// AI 语义初筛通过阈值（1..=100，默认 75）
    #[serde(default = "default_semantic_match_threshold")]
    pub semantic_match_threshold: u8,

    /// 是否在确定性规则通过后使用大模型复核岗位意图
    #[serde(default)]
    pub enable_semantic_filter: bool,

    /// 用户期望投递的岗位画像（自然语言）
    #[serde(default)]
    pub semantic_filter_intent: Option<String>,

    /// 正则筛选规则
    pub regex_rules: Vec<RegexRule>,
}

pub const DEFAULT_SEMANTIC_MATCH_THRESHOLD: u8 = 75;
pub const MIN_SEMANTIC_MATCH_THRESHOLD: u8 = 1;
pub const MAX_SEMANTIC_MATCH_THRESHOLD: u8 = 100;

fn default_enable_cross_platform_dedup() -> bool {
    true
}

fn default_semantic_match_threshold() -> u8 {
    DEFAULT_SEMANTIC_MATCH_THRESHOLD
}

impl JobFilterConfig {
    /// 将逗号、顿号、分号或换行分隔的多关键词拆分为去重后的查询列表（保留原顺序，大小写不敏感去重）。
    pub fn split_search_queries(raw: Option<&str>) -> Vec<String> {
        let Some(raw) = raw else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut queries = Vec::new();
        for part in raw.split(|ch| matches!(ch, ',' | '，' | '、' | ';' | '；' | '\n')) {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(trimmed.to_lowercase()) {
                queries.push(trimmed.to_string());
            }
        }
        queries
    }

    pub fn effective_queries(&self) -> Vec<String> {
        Self::split_search_queries(self.query.as_deref())
    }

    pub fn effective_cities(&self) -> Vec<Option<i64>> {
        if !self.cities.is_empty() {
            let mut seen = HashSet::new();
            let deduped: Vec<Option<i64>> = self
                .cities
                .iter()
                .copied()
                .filter(|c| *c > 0 && seen.insert(*c))
                .map(Some)
                .collect();
            if !deduped.is_empty() {
                return deduped;
            }
        }
        vec![self.city]
    }
}

// ================================
// 正则规则
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct RegexRule {
    /// 规则名称
    pub name: String,

    /// 正则表达式
    pub pattern: String,

    /// 匹配目标字段
    pub target: MatchTarget,

    /// 规则模式
    pub mode: RuleMode,
}

// ================================
// 匹配目标字段
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum MatchTarget {
    /// 岗位标题
    Title,

    /// 公司名称
    Company,

    /// 岗位描述
    Description,

    /// 所有字段
    All,
}

// ================================
// 规则模式
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum RuleMode {
    /// 命中则接受
    ACCEPT,
    /// 命中后直接拒绝
    REJECT,
}

// ================================
// 岗位信息
// ================================
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct JobInfo {
    pub title: String,
    pub company: String,
    pub description: String,
    pub salary: Option<String>,
    pub location: String,
    pub experience_years: Option<u8>,
}

// ================================
// 匹配结果
// ================================
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MatchResult {
    /// 是否通过规则筛选
    pub matched: bool,

    /// 命中的规则名称
    pub hit_rules: Vec<String>,

    /// 拒绝原因
    pub reject_reason: Option<String>,
}

fn default_greet_variant_enabled() -> bool {
    true
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GreetVariant {
    pub id: String,
    pub name: String,
    #[serde(default = "default_greet_variant_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub reply_prompt: Option<String>,
    #[serde(default)]
    pub template_text: Option<String>,
}

// ================================
// 主动沟通配置 优先级：LLM > Regex > default
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GreetConfig {
    /// 是否启用大模型生成打招呼内容
    #[serde(default)]
    pub enable_llm: bool,

    /// 沟通生成提示词
    pub reply_prompt: Option<String>,

    // 默认模板
    pub default_template: Vec<GreetResource>,

    /// 打招呼 A/B 变体列表（轮询分流测试不同开场白 / 提示词转化率）
    #[serde(default)]
    pub variants: Vec<GreetVariant>,
}

impl GreetConfig {
    pub fn has_enabled_variant_prompt(&self) -> bool {
        self.variants.iter().any(|variant| {
            variant.enabled
                && variant
                    .reply_prompt
                    .as_deref()
                    .is_some_and(|prompt| !prompt.trim().is_empty())
        })
    }

    pub fn has_enabled_variant_template(&self) -> bool {
        self.variants.iter().any(|variant| {
            variant.enabled
                && variant
                    .template_text
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty())
        })
    }

    pub fn prompt_ready(&self) -> bool {
        self.reply_prompt
            .as_deref()
            .is_some_and(|prompt| !prompt.trim().is_empty())
            || self.has_enabled_variant_prompt()
    }

    pub fn has_enabled_llm_resource(&self) -> bool {
        self.default_template
            .iter()
            .any(|resource| resource.enabled && resource.resource_type == ReplayResourceType::LLM)
    }

    pub fn llm_resource_ready(&self) -> bool {
        self.enable_llm && self.prompt_ready() && self.has_enabled_llm_resource()
    }

    pub fn has_sendable_resource(&self) -> bool {
        self.default_template.iter().any(|resource| {
            resource.enabled
                && match resource.resource_type {
                    ReplayResourceType::LLM => self.llm_resource_ready(),
                    _ => !resource.content.trim().is_empty(),
                }
        }) || self.has_enabled_variant_template()
    }
}

// ================================
// 主动回复配置
//
// 两个开关各代表一条独立的回复路径，不是「总开关 + 子选项」的关系：
// `enable_llm` 是模型决策链路，`enable_template_reply` 是正则模板链路。
// 同时开着时模板命中即短路——用户显式写死的话术比模型现编的更该被信任。
// 界面上这两个 bool 合并呈现为一个四选一的回复策略，用户不必自己推演组合。
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ReplayConfig {
    /// 是否启用正则模板回复。只管模板这一条路径，不是自动回复的总开关。
    ///
    /// 旧名 `enable_auto_replay` 读着像总开关，代码里也真被当成总开关用过一段时间，
    /// 于是「只开 LLM」的方案会被整条跳过。别名保留是为了读得进旧配置文件
    #[serde(alias = "enable_auto_replay")]
    pub enable_template_reply: bool,

    /// 正则匹配回复模板
    pub templates: Vec<ReplyTemplate>,

    /// 是否启用大模型生成回复内容
    pub enable_llm: bool,

    /// 回复提示词
    pub reply_prompt: Option<String>,

    /// 背景补充
    #[serde(default)]
    pub background_context: Option<String>,

    /// 是否允许模型自主决定投递简历。
    /// 关掉之后模型仍会判断时机，但只回消息，投递交回人工
    #[serde(default = "default_enable_auto_send_resume")]
    pub enable_auto_send_resume: bool,

    /// 滚动时间窗内单个会话的自动回复条数上限，达到后挂起转人工。
    /// 没有上限时模型会和 HR 无限客套下去
    #[serde(default = "default_max_auto_replies")]
    pub max_auto_replies: usize,

    /// 上限所依据的滚动时间窗长度（小时）。
    ///
    /// 轮询模式下这个窗口是必需的：按「会话终身累计」计数的话，几轮下来
    /// 所有会话都会撞顶挂起，轮询随即退化成空转。窗口滑走后额度自动恢复
    #[serde(default = "default_auto_reply_window_hours")]
    pub auto_reply_window_hours: u64,

    /// 单条自动回复的字数上限。超长的求职消息本身就不像真人写的
    #[serde(default = "default_max_reply_chars")]
    pub max_reply_chars: usize,

    /// 演练模式：判断与生成照常，但不实际发送。
    /// 首次启用自动回复时建议先开着跑一轮，确认生成质量再关掉
    #[serde(default)]
    pub dry_run: bool,
}

impl ReplayConfig {
    /// 本方案是否要处理未读会话。
    ///
    /// 任意一条回复路径开着就有事可做。此前这里只看模板开关，
    /// 于是「只开 LLM 回复」的方案会在读完会话之后被整条链路跳过
    pub fn auto_reply_enabled(&self) -> bool {
        self.enable_llm || self.enable_template_reply
    }

    pub fn prompt_ready(&self) -> bool {
        self.reply_prompt
            .as_deref()
            .is_some_and(|prompt| !prompt.trim().is_empty())
    }

    /// 模板链路是否有内容可发。全是空话术的模板等于没配
    pub fn has_sendable_template(&self) -> bool {
        self.templates.iter().any(|template| {
            template
                .content
                .iter()
                .any(|resource| !resource.content.trim().is_empty())
        })
    }
}

fn default_enable_auto_send_resume() -> bool {
    true
}

fn default_max_auto_replies() -> usize {
    5
}

fn default_auto_reply_window_hours() -> u64 {
    24
}

fn default_max_reply_chars() -> usize {
    200
}

// ================================
// 自动回复轮询配置
//
// 这块是运行节奏，不是求职策略，所以放在顶层而不是方案卡里：一轮轮询会跨越
// 多个岗位、命中多张方案卡，节奏却只能有一套。
//
// 默认值整体偏保守，取舍点是「不被认成机器人」而不是「回得最快」：固定节律、
// 秒回、凌晨活跃，这三样单拎出来都是明显的自动化特征。
// ================================

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ReplyPollingConfig {
    /// 两轮回复之间的基础间隔（分钟）
    #[serde(default = "default_polling_interval_minutes")]
    pub interval_minutes: u64,

    /// 在基础间隔上叠加的随机抖动上限（秒）。
    /// 精确到秒的固定节律本身就是机器特征，哪怕间隔本身很长
    #[serde(default = "default_polling_jitter_seconds")]
    pub jitter_seconds: u64,

    /// 是否只在指定时段内轮询回复。关掉后全天轮询
    #[serde(default = "default_active_hours_enabled")]
    pub active_hours_enabled: bool,

    /// 活跃时段起止小时（0-23，左闭右开）。
    /// 只约束回复，不约束投递——半夜投简历没问题，半夜秒回 HR 有问题
    #[serde(default = "default_active_start_hour")]
    pub active_start_hour: u32,

    #[serde(default = "default_active_end_hour")]
    pub active_end_hour: u32,

    /// 单轮最多处理多少个会话，剩下的留给下一轮。
    /// 没有这个上限时，未读堆积会让一轮的耗时超过轮询间隔本身
    #[serde(default = "default_max_conversations_per_round")]
    pub max_conversations_per_round: usize,

    /// 拟人化延迟区间（秒）。
    ///
    /// 这是「对方发出消息到我方回复」的目标间隔，不是「打开会话后再等多久」。
    /// 轮询间隔本身通常已经填满了这段目标，此时实际等待为零
    #[serde(default = "default_humanize_delay_min_seconds")]
    pub humanize_delay_min_seconds: u64,

    #[serde(default = "default_humanize_delay_max_seconds")]
    pub humanize_delay_max_seconds: u64,
}

impl Default for ReplyPollingConfig {
    fn default() -> Self {
        Self {
            interval_minutes: default_polling_interval_minutes(),
            jitter_seconds: default_polling_jitter_seconds(),
            active_hours_enabled: default_active_hours_enabled(),
            active_start_hour: default_active_start_hour(),
            active_end_hour: default_active_end_hour(),
            max_conversations_per_round: default_max_conversations_per_round(),
            humanize_delay_min_seconds: default_humanize_delay_min_seconds(),
            humanize_delay_max_seconds: default_humanize_delay_max_seconds(),
        }
    }
}

fn default_polling_interval_minutes() -> u64 {
    5
}

fn default_polling_jitter_seconds() -> u64 {
    120
}

fn default_active_hours_enabled() -> bool {
    true
}

fn default_active_start_hour() -> u32 {
    9
}

fn default_active_end_hour() -> u32 {
    22
}

fn default_max_conversations_per_round() -> usize {
    10
}

fn default_humanize_delay_min_seconds() -> u64 {
    30
}

fn default_humanize_delay_max_seconds() -> u64 {
    120
}

// ================================
// 周期投递配置
//
// 这里存的是启动弹窗的初值，不是正在跑的任务的参数：任务一旦入队就带着自己的
// 计划快照，之后改这里不会影响它。放在顶层而不是方案卡里，理由和轮询节奏一样
// ——它是运行节奏，不是求职策略。
// ================================

/// 一天的分钟数。窗口用「零点起的分钟数」表示，才装得下 09:30 这种半点边界
pub const MINUTES_PER_DAY: u32 = 24 * 60;
/// 单轮打招呼上限的允许区间上界
pub const MAX_GREETS_PER_ROUND: u32 = 200;
/// 每日跨轮安全打招呼上限的允许区间上界
pub const MAX_GREETS_PER_DAY: u32 = 300;
/// 默认每日安全打招呼上限（低于 BOSS ~100-150 上限，降低风控风险）
pub const DEFAULT_MAX_GREETS_PER_DAY: u32 = 50;
/// 单轮时长上限的允许区间上界（分钟）
pub const MAX_ROUND_MINUTES: u64 = 240;
/// 自动结束时长的允许区间上界（小时）
pub const MAX_RUN_HOURS: u64 = 72;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PeriodicDeliveryConfig {
    /// 两轮投递之间的间隔（分钟）
    #[serde(default = "default_delivery_interval_minutes")]
    pub interval_minutes: u64,

    /// 是否只在指定时段投递。关掉后全天可投
    #[serde(default)]
    pub window_enabled: bool,

    /// 投递时段，可以有多段：上午一段、下午一段，中间的午休就空出来了。
    /// 每段以「零点起的分钟数」表示，左闭右开
    #[serde(default = "default_delivery_windows")]
    pub windows: Vec<DeliveryWindow>,

    /// 单段时代的字段，只用于读入老配置，读完即并入 `windows` 并不再写回。
    ///
    /// 缺了这条迁移的表现不是报错而是静默重置：老用户升级后时段回到 09:00-18:00，
    /// 而他原本设的可能是夜间投递
    #[serde(default, skip_serializing)]
    pub window_start_minute: Option<u32>,

    #[serde(default, skip_serializing)]
    pub window_end_minute: Option<u32>,

    /// 启动后最多跑多少小时，0 表示不自动结束。
    ///
    /// 存成时长而不是绝对时刻：配置是「下次也这么跑」的模板，存死某个钟点
    /// 隔天就过期了。提交任务时才换算成绝对的结束时刻
    #[serde(default)]
    pub max_run_hours: u64,

    /// 单轮最多打招呼多少条，0 表示不限。
    ///
    /// 这是「一直在投递、回复轮不上」的正解：岗位列表几乎是无限的，
    /// 一轮不设上界就可能跑几个小时，两轮之间的空闲期自然永远轮不到
    #[serde(default = "default_max_greets_per_round")]
    pub max_greets_per_round: u32,

    /// 单轮最长跑多少分钟，0 表示不限
    #[serde(default = "default_max_round_minutes")]
    pub max_round_minutes: u64,

    /// 单日每平台最多打招呼/投递多少条，0 表示不限（反封号每日护栏）
    #[serde(default = "default_max_greets_per_day")]
    pub max_greets_per_day: u32,
}

/// 配置文件里的一段投递时段。与 `rpa::schedule::DailyWindow` 同形，
/// 但配置层不该反向依赖 RPA 模块，提交任务时再转换
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryWindow {
    pub start_minute: u32,
    pub end_minute: u32,
}

impl PeriodicDeliveryConfig {
    /// 把老配置的单段字段并进 `windows`。已经有多段数据时以多段为准
    pub(super) fn migrate_legacy_window(&mut self) {
        let legacy = self.window_start_minute.zip(self.window_end_minute);
        if let Some((start, end)) = legacy {
            if self.windows.is_empty() {
                self.windows = vec![DeliveryWindow {
                    start_minute: start,
                    end_minute: end,
                }];
            }
        }
        self.window_start_minute = None;
        self.window_end_minute = None;
        if self.window_enabled && self.windows.is_empty() {
            self.windows = default_delivery_windows();
        }
    }
}

impl Default for PeriodicDeliveryConfig {
    fn default() -> Self {
        Self {
            interval_minutes: default_delivery_interval_minutes(),
            window_enabled: false,
            windows: default_delivery_windows(),
            window_start_minute: None,
            window_end_minute: None,
            max_run_hours: 0,
            max_greets_per_round: default_max_greets_per_round(),
            max_round_minutes: default_max_round_minutes(),
            max_greets_per_day: default_max_greets_per_day(),
        }
    }
}

fn default_delivery_interval_minutes() -> u64 {
    30
}

pub(super) fn default_delivery_windows() -> Vec<DeliveryWindow> {
    vec![DeliveryWindow {
        start_minute: 9 * 60,
        end_minute: 18 * 60,
    }]
}

fn default_max_greets_per_round() -> u32 {
    30
}

fn default_max_round_minutes() -> u64 {
    60
}

fn default_max_greets_per_day() -> u32 {
    DEFAULT_MAX_GREETS_PER_DAY
}

// ================================
// 实时通知（可选 Webhook）
// ================================

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationProvider {
    #[default]
    Feishu,
    Wecom,
    Dingtalk,
    Bark,
    Generic,
}

pub const DEFAULT_INTERVIEW_REMINDER_MINUTES: u32 = 30;
pub const MIN_INTERVIEW_REMINDER_MINUTES: u32 = 5;
pub const MAX_INTERVIEW_REMINDER_MINUTES: u32 = 120;
pub const DEFAULT_DAILY_DIGEST_TIME: &str = "21:00";

fn default_enable_interview_reminder() -> bool {
    true
}

fn default_interview_reminder_minutes() -> u32 {
    DEFAULT_INTERVIEW_REMINDER_MINUTES
}

fn default_daily_digest_time() -> String {
    DEFAULT_DAILY_DIGEST_TIME.to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NotificationConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub provider: NotificationProvider,
    #[serde(default)]
    pub webhook_url: String,
    #[serde(default = "default_true")]
    pub notify_manual_review: bool,
    #[serde(default = "default_true")]
    pub notify_risk_alert: bool,
    #[serde(default = "default_true")]
    pub notify_hr_reply: bool,
    #[serde(default = "default_enable_interview_reminder")]
    pub enable_interview_reminder: bool,
    #[serde(default = "default_interview_reminder_minutes")]
    pub interview_reminder_minutes: u32,
    #[serde(default)]
    pub enable_daily_digest: bool,
    #[serde(default = "default_daily_digest_time")]
    pub daily_digest_time: String,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: NotificationProvider::default(),
            webhook_url: String::new(),
            notify_manual_review: true,
            notify_risk_alert: true,
            notify_hr_reply: true,
            enable_interview_reminder: default_enable_interview_reminder(),
            interview_reminder_minutes: default_interview_reminder_minutes(),
            enable_daily_digest: false,
            daily_digest_time: default_daily_digest_time(),
        }
    }
}

// ================================
// 拟人化
//
// 平台风控看的不是单次动作像不像人，而是长期模式：每条投递都隔 4 秒、每轮都正好
// 30 条、每天投满同样的量——单看每一步都合法，连起来是一条没有呼吸的直线。
//
// 所以这里刻意不新开一套节奏参数，而是给既有的「单轮上限 / 投递间隔 / 轮询抖动」
// 蒙上一层扰动：用户设的 30 条仍是那个量级，但今天可能 26 条、明天 33 条，中途
// 还会停下来歇几分钟。用户调的是意图，拟人化调的是把意图落成动作的方式
// ================================

/// 拟人化强度。只决定扰动幅度，不引入新的数值参数——
/// 具体的休息阈值、停顿长度、打字速度全部由当日人格从既有配置派生
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HumanizeIntensity {
    /// 轻度：只在既有节奏上小幅抖动，几乎不牺牲产出
    Light,
    /// 标准：投几十条歇一会儿、偶尔跳过一个岗位，产出降一到两成
    #[default]
    Standard,
    /// 谨慎：休息更频繁更久、跳过更多、动作更慢，产出明显下降
    Cautious,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HumanizeConfig {
    /// 总开关。关掉后所有节奏与输入行为与改造前完全一致
    #[serde(default)]
    pub enabled: bool,

    #[serde(default)]
    pub intensity: HumanizeIntensity,

    /// 人格种子，0 表示还没生成过。
    ///
    /// 首次启用时随机生成一次就固定下来，之后每天再由它派生出当天的具体策略。
    /// 每次启动都重新掷一次的话，「这台机器有自己的操作习惯」这件事就不成立了——
    /// 而真人的手速、休息习惯是长期稳定、日间微调的
    #[serde(default)]
    pub persona_seed: u64,
}

impl HumanizeConfig {
    /// 启用却还没有种子时补一个。
    ///
    /// 关闭状态下不生成：种子一旦落盘就代表一个确定的人格，用户只是没开功能，
    /// 不该在配置文件里先留下一个将来会被沿用的身份
    pub(super) fn ensure_seed(&mut self) {
        if !self.enabled {
            return;
        }
        // 超界的种子只能来自手改配置或旧数据。留着它等于让 JSON 往返去改写它，
        // 那时人格会在某次保存后毫无征兆地整个换掉
        if self.persona_seed == 0 || self.persona_seed >= PERSONA_SEED_LIMIT {
            self.persona_seed = new_persona_seed();
        }
    }
}

/// 人格种子的取值上界（不含）。
///
/// 卡在 2^53 是因为配置要经 JSON 往返到前端再存回来，而 JS 的 Number 装不下
/// 超过 2^53 的整数——超出部分会被静默改写。种子一旦被改写，人格每次保存配置
/// 就换一套，「稳定随机」这件事直接失效，而且没有任何报错
const PERSONA_SEED_LIMIT: u64 = 1 << 53;

/// 掷一个非零的人格种子。0 是「未生成」的哨兵值，必须避开
fn new_persona_seed() -> u64 {
    use rand::Rng;
    rand::thread_rng().gen_range(1..PERSONA_SEED_LIMIT)
}

// ================================
// 岗位分析配置
//
// 一次分析就是一次完整的大模型调用，成本比筛选高一个量级，所以触发时机做成单选：
// 同一个岗位在一轮流程里只会被一个时机命中，不会出现两条路径重复烧 token。
// ================================

/// 自动触发岗位分析的时机
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisTrigger {
    /// 不自动分析，只保留岗位详情页和批量入口的手动触发
    #[default]
    Off,
    /// 岗位通过筛选规则后立即分析，无论后续是否真的发出招呼
    FilterPassed,
    /// 打招呼发送成功、岗位入库后异步分析
    GreetSent,
    /// 收到招聘方首次回复后分析，此时聊天记录已有内容，判断依据最全
    ReplyReceived,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AnalysisConfig {
    #[serde(default)]
    pub trigger: AnalysisTrigger,

    /// 已有分析结果的岗位不再重复分析
    #[serde(default = "default_skip_analyzed")]
    pub skip_analyzed: bool,

    /// 单个求职任务内最多自动分析多少个岗位，0 表示不限制
    #[serde(default = "default_max_analysis_per_task")]
    pub max_per_task: usize,

    /// 达到该匹配分才算高匹配岗位，求职数据概览按这个口径统计
    #[serde(default = "default_high_match_score")]
    pub high_match_score: u8,
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            trigger: AnalysisTrigger::default(),
            skip_analyzed: default_skip_analyzed(),
            max_per_task: default_max_analysis_per_task(),
            high_match_score: default_high_match_score(),
        }
    }
}

impl AnalysisConfig {
    /// 该时机是否应该触发自动分析
    pub fn triggers_on(&self, trigger: AnalysisTrigger) -> bool {
        trigger != AnalysisTrigger::Off && self.trigger == trigger
    }
}

fn default_skip_analyzed() -> bool {
    true
}

fn default_max_analysis_per_task() -> usize {
    20
}

pub const DEFAULT_HIGH_MATCH_SCORE: u8 = 80;
pub const MIN_HIGH_MATCH_SCORE: u8 = 50;
pub const MAX_ANALYSIS_PER_TASK: usize = 500;

fn default_high_match_score() -> u8 {
    DEFAULT_HIGH_MATCH_SCORE
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ReplyTemplate {
    /// 正则规则
    pub regex_rule: ReplyRegexRule,
    /// 回复内容
    pub content: Vec<ReplyResource>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ReplyRegexRule {
    /// 规则名称
    pub name: String,

    /// 正则表达式
    pub pattern: String,

    /// 匹配目标 最近的limit条聊天记录
    pub limit: i32,
}

// 打招呼发送资源
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GreetResource {
    /// 是否参与发送。旧配置缺少此字段时默认启用；启用状态不落盘，保持配置简洁。
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// 回复类型
    pub resource_type: ReplayResourceType,
    /// 回复内容 图片 则传 图片路径
    pub content: String,
}

impl GreetResource {
    pub fn new(resource_type: ReplayResourceType, content: String) -> Self {
        Self {
            enabled: true,
            resource_type,
            content,
        }
    }
}

fn is_true(value: &bool) -> bool {
    *value
}

// 回复资源
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ReplyResource {
    /// 回复类型
    pub resource_type: ReplayResourceType,
    /// 回复内容 图片 则传 图片路径
    pub content: String,
}

// 回复类型
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ReplayResourceType {
    /// 文本
    Text,
    /// 图片
    Image,
    /// 大模型生成的文本
    LLM,
}

// ================================
// 浏览器配置
// ================================
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct BrowserConfig {
    /// 用户数据目录
    #[serde(default)]
    pub user_data_dir: String,
    /// 浏览器执行路径
    #[serde(default)]
    pub chrome_exe_path: Option<String>,
    /// 同时执行的自动化任务上限。当前仅开放跨平台双任务并行。
    #[serde(default = "default_max_parallel_tasks")]
    pub max_parallel_tasks: usize,
}

fn default_max_parallel_tasks() -> usize {
    3
}

// ================================
// 简历配置
// ================================
fn default_resume_routing_enabled() -> bool {
    true
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResumeRoutingTarget {
    Title,
    Jd,
    #[default]
    All,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ResumeRoutingRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_resume_routing_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub match_target: ResumeRoutingTarget,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub target_resume_name: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ResumeConfig {
    /// 是否注入到 LLM 上下文
    #[serde(default)]
    pub inject_llm_context: bool,

    /// 简历本地存储路径
    pub resume_path: Option<String>,

    /// 简历内容
    pub resume_content: Option<String>,

    /// 猎聘聊天中优先投递的附件简历名称。留空时尝试根据附件预览和岗位匹配。
    #[serde(default)]
    pub liepin_attachment_resume_name: Option<String>,

    /// BOSS 聊天中优先投递的附件简历名称。
    #[serde(default)]
    pub boss_attachment_resume_name: Option<String>,

    /// 51job 投递时优先选择的简历名称（留空则沿用站点默认或唯一简历）。
    #[serde(default)]
    pub job51_resume_name: Option<String>,

    /// 按岗位标题/JD 关键词确定性路由到指定附件或在线简历名称（零 LLM，按顺序首条命中生效）。
    #[serde(default)]
    pub attachment_routing_rules: Vec<ResumeRoutingRule>,
}

impl ResumeConfig {
    /// 按规则顺序执行零 LLM 附件/在线简历路由，首条启用的命中规则即返回目标简历名。
    pub fn resolve_routed_resume_name(
        &self,
        platform: &str,
        title: &str,
        detail: &str,
    ) -> Option<&str> {
        let platform = platform.trim();
        let title_lower = title.to_lowercase();
        let detail_lower = detail.to_lowercase();
        let mut combined_lower: Option<String> = None;

        for rule in &self.attachment_routing_rules {
            if !rule.enabled {
                continue;
            }
            let target_name = rule.target_resume_name.trim();
            if target_name.is_empty() {
                continue;
            }
            let platform_matches = rule
                .platform
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("all"))
                .is_none_or(|p| p.eq_ignore_ascii_case(platform));
            if !platform_matches {
                continue;
            }
            let haystack: &str = match rule.match_target {
                ResumeRoutingTarget::Title => &title_lower,
                ResumeRoutingTarget::Jd => &detail_lower,
                ResumeRoutingTarget::All => {
                    combined_lower.get_or_insert_with(|| format!("{title_lower}\n{detail_lower}"))
                }
            };
            let matched = rule.keywords.iter().any(|keyword| {
                let needle = keyword.trim().to_lowercase();
                !needle.is_empty() && haystack.contains(&needle)
            });
            if matched {
                return Some(target_name);
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse_config_content, validate_and_normalize};

    fn fallback_entry(id: &str, model: &str) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.to_string(),
            label: None,
            provider: LlmProviderPreset::OpenAi,
            base_url: "https://llm.example.test/v1".to_string(),
            model: model.to_string(),
            insecure: false,
            enabled: true,
        }
    }

    #[test]
    fn default_config_uses_current_version_and_ai_is_unconfigured() {
        let config = default_app_config();

        assert_eq!(config.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(!config.onboarding_completed);
        assert!(config.llm_config.is_none());
        assert!(config.llm_enabled.is_none());
    }

    /// 老用户的配置文件里没有轮询这几块字段。它们全靠 serde 默认值补齐，
    /// 所以 schema 版本不用 bump——但这条依赖一旦断掉，表现是升级后轮询
    /// 参数全为 0：间隔 0 分钟变忙循环、活跃时段 0-0、单轮上限 0 条永不处理。
    /// 配置读取整体不报错，只是行为静默失常，所以这里把它钉死
    #[test]
    fn configs_written_before_polling_existed_fall_back_to_defaults() {
        let mut value = serde_yaml::to_value(default_app_config()).unwrap();
        let root = value.as_mapping_mut().unwrap();
        root.remove(serde_yaml::Value::String("reply_polling_config".into()));
        root.remove(serde_yaml::Value::String("periodic_delivery_config".into()));
        root.get_mut(serde_yaml::Value::String("replay_config".into()))
            .and_then(serde_yaml::Value::as_mapping_mut)
            .unwrap()
            .remove(serde_yaml::Value::String("auto_reply_window_hours".into()));

        let config: AppRuntimeConfig = serde_yaml::from_value(value).unwrap();

        assert_eq!(config.reply_polling_config, ReplyPollingConfig::default());
        assert_eq!(config.replay_config.auto_reply_window_hours, 24);
        assert_eq!(config.reply_polling_config.interval_minutes, 5);
        assert_eq!(config.reply_polling_config.max_conversations_per_round, 10);
        assert_eq!(
            config.periodic_delivery_config,
            PeriodicDeliveryConfig::default()
        );
        assert_eq!(config.periodic_delivery_config.interval_minutes, 30);
        assert_eq!(config.periodic_delivery_config.max_greets_per_round, 30);
    }

    /// 拟人化默认关着，且关着的时候不该在配置文件里留下一个人格身份
    #[test]
    fn humanize_is_off_by_default_and_stays_seedless() {
        let mut config = default_app_config();

        validate_and_normalize(&mut config).unwrap();

        assert!(!config.humanize_config.enabled);
        assert_eq!(config.humanize_config.persona_seed, 0);
        assert_eq!(config.humanize_config.intensity, HumanizeIntensity::Standard);
    }

    /// 开启时补一个种子，之后每次保存都必须原样保留——种子变了，人格就换了
    #[test]
    fn enabling_humanize_mints_a_seed_once_and_then_keeps_it() {
        let mut config = default_app_config();
        config.humanize_config.enabled = true;

        validate_and_normalize(&mut config).unwrap();
        let minted = config.humanize_config.persona_seed;

        assert_ne!(minted, 0);
        validate_and_normalize(&mut config).unwrap();
        assert_eq!(config.humanize_config.persona_seed, minted);
    }

    /// 种子要经 JSON 往返到前端再存回来，超过 2^53 会被 JS 的 Number 静默改写。
    /// 那意味着人格在某次保存配置后毫无征兆地整个换掉
    #[test]
    fn a_minted_seed_survives_a_json_round_trip_intact() {
        for _ in 0..64 {
            let mut config = default_app_config();
            config.humanize_config.enabled = true;
            validate_and_normalize(&mut config).unwrap();
            let minted = config.humanize_config.persona_seed;

            let encoded = serde_json::to_string(&config.humanize_config).unwrap();
            let decoded: HumanizeConfig = serde_json::from_str(&encoded).unwrap();
            // JS 侧的 Number 往返：超界的值会在这一步被改写
            let through_js = encoded.parse::<f64>().ok();

            assert_eq!(decoded.persona_seed, minted);
            assert!(minted < (1u64 << 53), "种子超界：{minted}");
            assert!(through_js.is_none() || minted as f64 as u64 == minted);
        }
    }

    /// 手改配置或旧数据可能留下超界的种子，必须当场换掉而不是带着它跑
    #[test]
    fn an_out_of_range_seed_is_replaced_instead_of_kept() {
        let mut config = default_app_config();
        config.humanize_config.enabled = true;
        config.humanize_config.persona_seed = u64::MAX;

        validate_and_normalize(&mut config).unwrap();

        assert!(config.humanize_config.persona_seed < (1u64 << 53));
        assert_ne!(config.humanize_config.persona_seed, 0);
    }

    /// 旧配置整块没有 humanize_config，读出来必须是「关闭」而不是解析失败
    #[test]
    fn a_config_without_the_humanize_block_falls_back_to_disabled() {
        let mut value = serde_yaml::to_value(default_app_config()).unwrap();
        value
            .as_mapping_mut()
            .unwrap()
            .remove(serde_yaml::Value::String("humanize_config".into()));

        let config = parse_config_content(&serde_yaml::to_string(&value).unwrap()).unwrap();

        assert_eq!(config.humanize_config, HumanizeConfig::default());
        assert!(!config.humanize_config.enabled);
    }

    /// 单轮上限的默认值不是随便填的：它是「一直在投递、回复轮不上」的正解。
    /// 哪天被改回 0（不限），周期投递会退回到一轮跑几个小时、空闲期永远轮不到的状态，
    /// 而配置读取、任务启动全都正常，症状只在挂了半天之后才显出来
    #[test]
    fn periodic_delivery_defaults_bound_a_single_round() {
        let config = PeriodicDeliveryConfig::default();

        assert!(config.max_greets_per_round > 0);
        assert!(config.max_round_minutes > 0);
        assert!(config.interval_minutes > 0);
        // 时段与自动结束默认不启用：这两项是可选约束，不该在用户没设过时突然生效
        assert!(!config.window_enabled);
        assert_eq!(config.max_run_hours, 0);
    }

    #[test]
    fn provider_presets_have_stable_serialized_names() {
        let cases = [
            (LlmProviderPreset::Anthropic, "anthropic"),
            (LlmProviderPreset::DeepSeek, "deepseek"),
            (LlmProviderPreset::OpenAi, "openai"),
            (LlmProviderPreset::OpenAiResponses, "openai_responses"),
            (LlmProviderPreset::MiniMax, "minimax"),
            (LlmProviderPreset::Moonshot, "moonshot"),
            (LlmProviderPreset::Ollama, "ollama"),
            (LlmProviderPreset::OpenRouter, "openrouter"),
            (LlmProviderPreset::TrustedRouter, "trustedrouter"),
            (LlmProviderPreset::XiaomiMimo, "xiaomi_mimo"),
            (LlmProviderPreset::ZAi, "zai"),
        ];

        for (preset, expected) in cases {
            assert_eq!(serde_yaml::to_string(&preset).unwrap().trim(), expected);
        }
    }

    #[test]
    fn default_config_includes_empty_resume_config() {
        let config = default_app_config();

        assert!(!config.resume_config.inject_llm_context);
        assert!(config.resume_config.resume_path.is_none());
        assert!(config.resume_config.resume_content.is_none());
        assert!(config.resume_config.liepin_attachment_resume_name.is_none());
        assert!(config.resume_config.boss_attachment_resume_name.is_none());
    }

    #[test]
    fn default_config_includes_empty_liepin_platform_filter() {
        let config = default_app_config();

        assert!(config.platform_filter_config.liepin.dq.is_none());
        assert!(config.platform_filter_config.liepin.salary_code.is_none());
        assert!(config.platform_filter_config.liepin.pub_time.is_none());
        assert!(config
            .platform_filter_config
            .liepin
            .work_year_code
            .is_none());
        assert!(config.platform_filter_config.liepin.comp_tag.is_empty());
    }

    #[test]
    fn legacy_yaml_without_resume_config_uses_default_resume_config() {
        let content = r#"
job_filter_config:
  query: Rust 工程师
  city: null
  job_type: 0
  salary: 0
  experience: []
  dgree: []
  industry: []
  scale: []
  stage: []
  keywords: []
  exclude_keywords: []
  company_keywords: []
  company_exclude_keywords: []
  regex_rules: []
llm_config:
  model: ""
  base_url: ""
  api_key: null
greet_config:
  enable_llm: false
  reply_prompt: null
  enable_regex: false
  templates: []
  default_template: []
replay_config:
  enable_auto_replay: false
  templates:
    - regex_rule:
        name: "回复示例"
        pattern: "简历|面试"
        limit: 3
      content:
        - resource_type: Text
          content: "您好，我这边方便进一步沟通。"
  enable_llm: false
  reply_prompt: null
browser_config:
  user_data_dir: ""
  chrome_exe_path: null
"#;

        let value: serde_yaml::Value = serde_yaml::from_str(content).unwrap();
        let mut config = default_app_config();
        if let Some(job_filter_config) = value.get("job_filter_config") {
            config.job_filter_config = serde_yaml::from_value(job_filter_config.clone()).unwrap();
        }
        if let Some(greet_config) = value.get("greet_config") {
            config.greet_config = serde_yaml::from_value(greet_config.clone()).unwrap();
        }
        if let Some(replay_config) = value.get("replay_config") {
            config.replay_config = serde_yaml::from_value(replay_config.clone()).unwrap();
        }
        if let Some(browser_config) = value.get("browser_config") {
            config.browser_config = serde_yaml::from_value(browser_config.clone()).unwrap();
        }

        assert!(!config.resume_config.inject_llm_context);
        assert_eq!(config.replay_config.templates[0].regex_rule.limit, 3);
        assert!(config.resume_config.resume_path.is_none());
        assert!(config.resume_config.resume_content.is_none());
    }

    #[test]
    fn greet_enable_llm_is_serialized_back_to_yaml() {
        let mut greet = default_greet_config();
        greet.enable_llm = true;

        let serialized = serde_yaml::to_string(&greet).unwrap();

        assert!(serialized.contains("enable_llm: true"));

        let restored: GreetConfig = serde_yaml::from_str(&serialized).unwrap();
        assert!(restored.enable_llm);
    }

    #[test]
    fn legacy_resource_without_enabled_field_defaults_to_enabled() {
        let resource: GreetResource = serde_yaml::from_str(
            r#"
resource_type: Text
content: "您好"
"#,
        )
        .unwrap();

        assert!(resource.enabled);
        let serialized = serde_yaml::to_string(&resource).unwrap();
        assert!(!serialized.contains("enabled:"));
    }

    #[test]
    fn disabled_resource_is_serialized_explicitly() {
        let resource = GreetResource {
            enabled: false,
            resource_type: ReplayResourceType::Text,
            content: "保留但不发送".to_string(),
        };

        let serialized = serde_yaml::to_string(&resource).unwrap();

        assert!(serialized.contains("enabled: false"));
    }

    #[test]
    fn greet_variants_serde_defaults_and_readiness_helpers_recognize_enabled_variants() {
        let legacy: GreetConfig = serde_yaml::from_str(
            r#"
enable_llm: false
reply_prompt: null
default_template: []
"#,
        )
        .unwrap();
        assert!(legacy.variants.is_empty());
        assert!(!legacy.llm_resource_ready());
        assert!(!legacy.has_sendable_resource());

        let with_variant: GreetConfig = serde_yaml::from_str(
            r#"
enable_llm: true
reply_prompt: null
default_template:
  - resource_type: LLM
    content: ""
variants:
  - id: v1
    name: 成果导向
    reply_prompt: "突出可量化成果"
"#,
        )
        .unwrap();
        assert_eq!(with_variant.variants.len(), 1);
        assert!(with_variant.variants[0].enabled);
        assert!(with_variant.prompt_ready());
        assert!(with_variant.llm_resource_ready());
        assert!(with_variant.has_sendable_resource());

        // 停用变体不应使 LLM 或静态资源就绪
        let mut disabled_only = with_variant.clone();
        disabled_only.variants[0].enabled = false;
        assert!(!disabled_only.prompt_ready());
        assert!(!disabled_only.llm_resource_ready());
        assert!(!disabled_only.has_sendable_resource());

        // 静态模式下启用带 template_text 的变体即视为可发送
        let static_variant = GreetConfig {
            enable_llm: false,
            reply_prompt: None,
            default_template: Vec::new(),
            variants: vec![GreetVariant {
                id: "v2".to_string(),
                name: "直白开场".to_string(),
                enabled: true,
                reply_prompt: None,
                template_text: Some("您好，我在高并发后端方向有多年经验".to_string()),
            }],
        };
        assert!(!static_variant.llm_resource_ready());
        assert!(static_variant.has_sendable_resource());
    }

    #[test]
    fn legacy_config_without_llm_chain_fields_uses_defaults() {
        let config = parse_config_content("schema_version: 1\nllm_config: null\n").unwrap();

        assert!(config.llm_fallbacks.is_empty());
        assert_eq!(config.llm_retry_config, LlmRetryConfig::default());
        assert_eq!(config.llm_retry_config.network_retry_attempts, 2);
        assert_eq!(config.llm_retry_config.retry_base_delay_ms, 500);
    }

    #[test]
    fn llm_chain_puts_primary_first_and_skips_disabled_fallbacks() {
        let mut config = default_app_config();
        config.llm_config = Some(LlmConfig {
            provider: LlmProviderPreset::DeepSeek,
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-chat".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        let mut disabled = fallback_entry("backup-b", "gpt-4o-mini");
        disabled.enabled = false;
        config.llm_fallbacks = vec![fallback_entry("backup-a", "qwen-max"), disabled];

        let chain = config.llm_chain();

        assert_eq!(chain.len(), 2);
        assert!(chain[0].is_primary());
        assert_eq!(chain[0].model, "deepseek-chat");
        assert_eq!(chain[1].id, "backup-a");
        assert!(!chain[1].is_primary());
    }

    #[test]
    fn llm_chain_is_empty_without_primary_service() {
        let mut config = default_app_config();
        config.llm_fallbacks = vec![fallback_entry("backup-a", "qwen-max")];

        assert!(config.llm_chain().is_empty());
    }

    #[test]
    fn llm_chain_is_empty_when_primary_is_disabled_but_kept() {
        let mut config = default_app_config();
        config.llm_config = Some(LlmConfig {
            provider: LlmProviderPreset::DeepSeek,
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-chat".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        config.llm_enabled = Some(false);

        assert!(config.llm_chain().is_empty());
        assert!(config.llm_config.is_some());
    }

    #[test]
    fn chain_link_display_name_prefers_label_then_model() {
        let mut config = default_app_config();
        config.llm_config = Some(LlmConfig {
            provider: LlmProviderPreset::OpenAi,
            base_url: "https://llm.example.test/v1".to_string(),
            model: "primary-model".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        let mut labeled = fallback_entry("backup-a", "qwen-max");
        labeled.label = Some("阿里备用".to_string());
        config.llm_fallbacks = vec![labeled, fallback_entry("backup-b", "gpt-4o-mini")];

        let chain = config.llm_chain();

        assert_eq!(chain[0].display_name(), "primary-model");
        assert_eq!(chain[1].display_name(), "阿里备用");
        assert_eq!(chain[2].display_name(), "gpt-4o-mini");
    }

    #[test]
    fn split_search_queries_handles_all_delimiters_and_deduplicates_case_insensitively() {
        assert!(JobFilterConfig::split_search_queries(None).is_empty());
        assert!(JobFilterConfig::split_search_queries(Some("  , ，、;；\n ")).is_empty());

        let queries = JobFilterConfig::split_search_queries(Some(
            " Rust 工程师 , go 后端，AI Agent、rust 工程师;Python；GO 后端\n前端开发 ",
        ));
        assert_eq!(
            queries,
            vec!["Rust 工程师", "go 后端", "AI Agent", "Python", "前端开发"]
        );

        let mut filter = default_job_filter_config();
        filter.query = Some("Rust, Go".to_string());
        assert_eq!(filter.effective_queries(), vec!["Rust", "Go"]);
    }

    #[test]
    fn effective_cities_deduplicates_positive_entries_and_falls_back_to_single_city() {
        let mut filter = default_job_filter_config();
        filter.city = Some(101020100);
        filter.cities = Vec::new();
        assert_eq!(filter.effective_cities(), vec![Some(101020100)]);

        filter.cities = vec![0, -1, 101010100, 101020100, 101010100];
        assert_eq!(
            filter.effective_cities(),
            vec![Some(101010100), Some(101020100)]
        );

        filter.cities = vec![0, -5];
        assert_eq!(filter.effective_cities(), vec![Some(101020100)]);
    }

    #[test]
    fn legacy_yaml_without_cities_or_global_company_blacklist_deserializes_to_empty() {
        let yaml = r#"
schema_version: 3
default_job_profile_id: default
job_profiles:
  - id: default
    name: 默认求职方案
    job_filter_config:
      query: Rust 工程师
      city: 101020100
      job_type: 0
      salary: 0
      experience: []
      dgree: []
      industry: []
      scale: []
      stage: []
      keywords: []
      exclude_keywords: []
      company_keywords: []
      company_exclude_keywords: []
      regex_rules: []
    resume_config:
      resume_path: null
      resume_content: null
    greet_config:
      enable_llm: false
      reply_prompt: null
      default_template: []
    replay_config:
      enable_template_reply: false
      templates: []
      enable_llm: false
      reply_prompt: null
"#;
        let parsed = parse_config_content(yaml).expect("缺少新字段的旧配置必须可反序列化");
        assert!(parsed.global_company_blacklist.is_empty());
        assert!(parsed.desktop_notifications_enabled);
        assert!(parsed.close_to_tray);
        assert!(parsed.job_filter_config.cities.is_empty());
        assert_eq!(
            parsed.job_filter_config.effective_cities(),
            vec![Some(101020100)]
        );
    }

    #[test]
    fn legacy_notification_config_yaml_and_json_deserialize_with_defaults() {
        let legacy_yaml = r#"
schema_version: 3
notification_config:
  enabled: true
  provider: feishu
  webhook_url: "https://open.feishu.cn/open-apis/bot/v2/hook/legacy"
  notify_manual_review: true
  notify_risk_alert: false
  notify_hr_reply: true
"#;
        let parsed = parse_config_content(legacy_yaml)
            .expect("缺少面试提醒与日报字段的旧 NotificationConfig YAML 必须能反序列化");
        assert!(parsed.notification_config.enabled);
        assert!(parsed.notification_config.enable_interview_reminder);
        assert_eq!(parsed.notification_config.interview_reminder_minutes, 30);
        assert!(!parsed.notification_config.enable_daily_digest);
        assert_eq!(parsed.notification_config.daily_digest_time, "21:00");

        let legacy_json = r#"{
            "enabled": false,
            "provider": "bark",
            "webhook_url": "https://api.day.app/KEY",
            "notify_manual_review": true,
            "notify_risk_alert": true,
            "notify_hr_reply": true
        }"#;
        let parsed_json: NotificationConfig = serde_json::from_str(legacy_json)
            .expect("缺少新字段的旧 NotificationConfig JSON 必须能反序列化");
        assert!(parsed_json.enable_interview_reminder);
        assert_eq!(parsed_json.interview_reminder_minutes, 30);
        assert!(!parsed_json.enable_daily_digest);
        assert_eq!(parsed_json.daily_digest_time, "21:00");
    }

    #[test]
    fn legacy_yaml_and_json_default_new_liepin_job51_and_resume_fields() {
        let legacy_yaml = r#"
schema_version: 3
default_job_profile_id: default
job_profiles:
  - id: default
    name: 默认求职方案
    job_filter_config:
      query: Rust
      city: null
      job_type: 0
      salary: 0
      experience: []
      dgree: []
      industry: []
      scale: []
      stage: []
      keywords: []
      exclude_keywords: []
      company_keywords: []
      company_exclude_keywords: []
      regex_rules: []
    platform_filter_config:
      liepin:
        dq: "020"
        pub_time: "7"
      job51:
        salary: ["07"]
        functions: ["0121"]
        company_size: ["02"]
    resume_config:
      inject_llm_context: false
      resume_path: null
      resume_content: null
    greet_config:
      enable_llm: false
      reply_prompt: null
      default_template: []
    replay_config:
      enable_template_reply: false
      templates: []
      enable_llm: false
      reply_prompt: null
"#;
        let parsed = parse_config_content(legacy_yaml)
            .expect("缺少新增字段的旧 YAML 配置必须兼容反序列化");
        let liepin = &parsed.platform_filter_config.liepin;
        assert!(!liepin.active_filter_enabled);
        assert_eq!(liepin.active_threshold, BossRecruiterActiveThreshold::ThisWeek);
        assert!(!liepin.exclude_headhunter_jobs);
        assert_eq!(parsed.platform_filter_config.job51.issuedate, None);
        assert_eq!(parsed.resume_config.job51_resume_name, None);

        let legacy_liepin: LiepinFilterConfig =
            serde_json::from_str(r#"{"dq":"010","comp_tag":["104"]}"#).unwrap();
        assert!(!legacy_liepin.active_filter_enabled);
        assert_eq!(
            legacy_liepin.active_threshold,
            BossRecruiterActiveThreshold::ThisWeek
        );
        assert!(!legacy_liepin.exclude_headhunter_jobs);

        let legacy_job51: Job51FilterConfig =
            serde_json::from_str(r#"{"salary":["07"],"functions":[],"company_size":[]}"#).unwrap();
        assert_eq!(legacy_job51.issuedate, None);

        let legacy_resume: ResumeConfig =
            serde_json::from_str(r#"{"resume_path":null,"resume_content":null}"#).unwrap();
        assert_eq!(legacy_resume.job51_resume_name, None);
        assert!(legacy_resume.attachment_routing_rules.is_empty());
        assert!(!parsed.job_filter_config.exclude_outsourcing_jobs);
        assert!(parsed.job_filter_config.outsourcing_keywords.is_empty());
        assert!(parsed.resume_config.attachment_routing_rules.is_empty());
    }

    #[test]
    fn resolve_routed_resume_name_respects_platform_target_enabled_and_order() {
        let mut resume = default_resume_config();
        resume.attachment_routing_rules = vec![
            ResumeRoutingRule {
                id: "disabled-first".to_string(),
                name: "禁用规则".to_string(),
                enabled: false,
                keywords: vec!["Rust".to_string()],
                match_target: ResumeRoutingTarget::All,
                platform: None,
                target_resume_name: "不应命中.pdf".to_string(),
            },
            ResumeRoutingRule {
                id: "empty-target".to_string(),
                name: "空目标".to_string(),
                enabled: true,
                keywords: vec!["Rust".to_string()],
                match_target: ResumeRoutingTarget::All,
                platform: None,
                target_resume_name: "   ".to_string(),
            },
            ResumeRoutingRule {
                id: "boss-title-ai".to_string(),
                name: "BOSS 标题 AI".to_string(),
                enabled: true,
                keywords: vec!["agent".to_string(), "llm".to_string()],
                match_target: ResumeRoutingTarget::Title,
                platform: Some("boss".to_string()),
                target_resume_name: "  BOSS_AI简历.pdf ".to_string(),
            },
            ResumeRoutingRule {
                id: "jd-rust".to_string(),
                name: "JD 含 Rust".to_string(),
                enabled: true,
                keywords: vec!["tokio".to_string()],
                match_target: ResumeRoutingTarget::Jd,
                platform: Some("all".to_string()),
                target_resume_name: "Rust系统简历.pdf".to_string(),
            },
            ResumeRoutingRule {
                id: "all-fallback".to_string(),
                name: "通用后端".to_string(),
                enabled: true,
                keywords: vec!["后端".to_string()],
                match_target: ResumeRoutingTarget::All,
                platform: None,
                target_resume_name: "通用后端简历.pdf".to_string(),
            },
        ];

        // First enabled matching rule wins on boss (Title match, case-insensitive)
        assert_eq!(
            resume.resolve_routed_resume_name("boss", "高级 AI Agent 后端工程师", "熟悉 Tokio"),
            Some("BOSS_AI简历.pdf")
        );
        // Platform scoping: boss-only rule does not match liepin, falls through to JD rule
        assert_eq!(
            resume.resolve_routed_resume_name("liepin", "高级 AI Agent 后端工程师", "熟悉 Tokio"),
            Some("Rust系统简历.pdf")
        );
        // Title target ignores JD-only keyword
        assert_eq!(
            resume.resolve_routed_resume_name("boss", "后端开发", "负责 Agent 平台"),
            Some("通用后端简历.pdf")
        );
        // Jd target ignores Title-only keyword
        assert_eq!(
            resume.resolve_routed_resume_name("51job", "Tokio 工程师", "负责支付系统"),
            None
        );
        // Jd target matches JD keyword
        assert_eq!(
            resume.resolve_routed_resume_name("51job", "系统工程师", "基于 TOKIO 异步框架"),
            Some("Rust系统简历.pdf")
        );
    }
}
