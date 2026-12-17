mod io;
mod migration;
mod profile;
mod resume_pdf;
mod schema;

pub use io::{
    config_path, export_app_config_inner, import_app_config_inner, load_app_config,
    load_app_config_inner, save_app_config_inner, update_app_config, MAX_CONFIG_FILE_BYTES,
};
pub(crate) use io::invalidate_config_cache;

pub use migration::validate_and_normalize;
pub(crate) use migration::{
    ensure_browser_exe_path, ensure_browser_user_data_dir, load_default_config_from_yaml,
    normalize_daily_digest_time, normalize_loaded_config, parse_config_content,
    validate_llm_config_for_persistence,
};

pub use profile::{resolve_job_profile, ActiveJobProfile, JobProfile, ResolvedJobProfile};

pub use resume_pdf::{parse_resume_pdf_inner, MAX_RESUME_PDF_BYTES};

pub use schema::{
    default_app_config, AnalysisConfig, AnalysisTrigger, AppRuntimeConfig, BossFilterConfig,
    BossRecruiterActiveThreshold, BrowserConfig, DeliveryWindow, GreetConfig, GreetResource,
    GreetVariant, HumanizeConfig, HumanizeIntensity, Job51FilterConfig, JobFilterConfig, JobInfo,
    LiepinFilterConfig, LlmChainLink, LlmConfig, LlmProviderEntry, LlmProviderPreset,
    LlmRetryConfig, MatchResult, MatchTarget, ModelPricingRule, NotificationConfig,
    NotificationProvider, PeriodicDeliveryConfig, PlatformFilterConfig, RegexRule, ReplayConfig,
    ReplayResourceType, ReplyPollingConfig, ReplyRegexRule, ReplyResource, ReplyTemplate,
    ResumeConfig, ResumeRoutingRule, ResumeRoutingTarget, RuleMode, CURRENT_SCHEMA_VERSION,
    DEFAULT_DAILY_DIGEST_TIME, DEFAULT_HIGH_MATCH_SCORE, DEFAULT_INTERVIEW_REMINDER_MINUTES,
    DEFAULT_JOB_PROFILE_ID, DEFAULT_JOB_PROFILE_NAME, DEFAULT_MAX_GREETS_PER_DAY,
    DEFAULT_SEMANTIC_MATCH_THRESHOLD, MAX_ANALYSIS_PER_TASK, MAX_GREETS_PER_DAY,
    MAX_GREETS_PER_ROUND, MAX_LLM_REQUEST_TIMEOUT_SECONDS, MAX_NETWORK_RETRY_ATTEMPTS,
    MAX_PARALLEL_TASKS, MAX_RETRY_BASE_DELAY_MS, MAX_ROUND_MINUTES, MAX_RUN_HOURS,
    MAX_SEMANTIC_MATCH_THRESHOLD, MIN_HIGH_MATCH_SCORE, MIN_INTERVIEW_REMINDER_MINUTES,
    MIN_LLM_REQUEST_TIMEOUT_SECONDS, MIN_PARALLEL_TASKS, MIN_RETRY_BASE_DELAY_MS,
    MIN_SEMANTIC_MATCH_THRESHOLD, MINUTES_PER_DAY, PRIMARY_LLM_ENTRY_ID,
};
