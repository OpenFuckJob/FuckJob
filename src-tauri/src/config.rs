use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
use tauri::Manager;

use crate::{
    error::AppError,
    storage::{atomic::atomic_write, migration::resolve_browser_profile, read_lock},
};

const CONFIG_FILE_NAME: &str = "app_config.yaml";
pub const CURRENT_SCHEMA_VERSION: u32 = 3;
pub const MIN_PARALLEL_TASKS: usize = 1;
pub const MAX_PARALLEL_TASKS: usize = 3;
pub const DEFAULT_JOB_PROFILE_ID: &str = "default";
pub const DEFAULT_JOB_PROFILE_NAME: &str = "默认求职方案";
pub const MAX_CONFIG_FILE_BYTES: u64 = 4 * 1024 * 1024;

const DEFAULT_CONFIG_YAML: &str = include_str!("resource/app_config.yaml");

/// 配置文件读写互斥锁。
///
/// 严守锁序：`DATA_LOCK` (`storage::read_lock` / `write_lock`) -> `CONFIG_LOCK` -> `CONFIG_CACHE`，
/// 防止备份还原独占写锁与配置并发读写之间出现死锁。
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigFileStamp {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
}

#[derive(Debug, Clone)]
struct CachedAppConfig {
    stamp: ConfigFileStamp,
    config: AppRuntimeConfig,
}

static CONFIG_CACHE: Mutex<Option<CachedAppConfig>> = Mutex::new(None);

fn read_file_stamp(path: &Path) -> Option<ConfigFileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    Some(ConfigFileStamp {
        path: path.to_path_buf(),
        len: meta.len(),
        modified,
    })
}

fn cache_get(stamp: &ConfigFileStamp) -> Option<AppRuntimeConfig> {
    let cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .as_ref()
        .filter(|entry| &entry.stamp == stamp)
        .map(|entry| entry.config.clone())
}

fn cache_put(path: &Path, config: &AppRuntimeConfig) {
    let entry = read_file_stamp(path).map(|stamp| CachedAppConfig {
        stamp,
        config: config.clone(),
    });
    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = entry;
}

pub(crate) fn invalidate_config_cache() {
    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = None;
}

fn invalidate_config_cache_for_path(path: &Path) {
    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.as_ref().is_some_and(|entry| entry.stamp.path == path) {
        *cache = None;
    }
}

pub fn config_path(app_handle: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    let config_dir = app_handle.path().app_config_dir().map_err(|error| {
        AppError::configuration("无法定位应用配置目录").with_detail(error.to_string())
    })?;
    Ok(config_dir.join(CONFIG_FILE_NAME))
}

fn default_greet_config() -> GreetConfig {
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
fn default_job_filter_config() -> JobFilterConfig {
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

fn default_replay_config() -> ReplayConfig {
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

fn default_resume_config() -> ResumeConfig {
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

fn default_browser_user_data_dir(app_handle: &tauri::AppHandle) -> Result<String, AppError> {
    let app_data_dir = app_handle.path().app_data_dir().map_err(|error| {
        AppError::storage("无法定位应用数据目录").with_detail(error.to_string())
    })?;
    let path = resolve_browser_profile("", &app_data_dir);
    fs::create_dir_all(&path).map_err(|error| {
        AppError::storage("无法创建浏览器数据目录")
            .with_detail(format!("{}: {error}", path.display()))
    })?;
    Ok(path.to_string_lossy().to_string())
}

fn is_invalid_user_data_dir(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty() || trimmed == "null" || trimmed == "None"
}

fn is_foreign_os_path(value: &str) -> bool {
    let trimmed = value.trim();
    if cfg!(target_os = "windows") {
        trimmed.starts_with('/')
    } else {
        let bytes = trimmed.as_bytes();
        (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            || trimmed.starts_with("\\\\")
    }
}

pub(crate) fn ensure_browser_user_data_dir(
    app_handle: &tauri::AppHandle,
    config: &mut AppRuntimeConfig,
) -> Result<(), AppError> {
    let dir = config.browser_config.user_data_dir.trim();
    let unusable = is_invalid_user_data_dir(dir)
        || is_foreign_os_path(dir)
        || (!Path::new(dir).exists() && fs::create_dir_all(dir).is_err());
    if unusable {
        config.browser_config.user_data_dir = default_browser_user_data_dir(app_handle)?;
    }
    Ok(())
}

pub(crate) fn ensure_browser_exe_path(config: &mut AppRuntimeConfig) {
    let explicit_path = config
        .browser_config
        .chrome_exe_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != "null" && *p != "None");

    let needs_repair = match explicit_path {
        None => true,
        Some(path) => is_foreign_os_path(path) || !Path::new(path).exists(),
    };

    if needs_repair {
        config.browser_config.chrome_exe_path = crate::browser::detect_browser_path()
            .map(|(_name, path)| path.to_string_lossy().to_string());
    }
}

pub(crate) fn load_default_config_from_yaml() -> AppRuntimeConfig {
    parse_config_content(DEFAULT_CONFIG_YAML).unwrap_or_else(|_| default_app_config())
}

pub fn load_app_config(
    app_handle: tauri::AppHandle,
) -> crate::command::base::CommandResult<AppRuntimeConfig> {
    match load_app_config_inner(app_handle) {
        Ok(cfg) => crate::command::base::CommandResult::ok(cfg),
        Err(err) => crate::command::base::CommandResult::err(err),
    }
}

pub fn load_app_config_inner(app_handle: tauri::AppHandle) -> Result<AppRuntimeConfig, AppError> {
    let path = config_path(&app_handle)?;
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load_app_config_locked(&app_handle, &path)
}

fn load_app_config_locked(
    app_handle: &tauri::AppHandle,
    path: &Path,
) -> Result<AppRuntimeConfig, AppError> {
    if let Some(stamp) = read_file_stamp(path) {
        if let Some(cached) = cache_get(&stamp) {
            return Ok(cached);
        }
    }

    if !path.exists() {
        let mut config = load_default_config_from_yaml();
        ensure_browser_user_data_dir(app_handle, &mut config)?;
        ensure_browser_exe_path(&mut config);
        return save_app_config_to_path_locked(path, config);
    }

    let mut config = read_config_file(path)?;
    let needs_save = is_invalid_user_data_dir(&config.browser_config.user_data_dir)
        || config
            .browser_config
            .chrome_exe_path
            .as_ref()
            .is_none_or(|p| p.trim().is_empty() || p.trim() == "null" || p.trim() == "None");

    ensure_browser_user_data_dir(app_handle, &mut config)?;
    ensure_browser_exe_path(&mut config);

    // 历史版本可能已把缺少模型名的草稿写入文件。此时即使浏览器路径
    // 需要自动修复，也不能为了写回路径就把整份配置送进严格保存并阻断启动。
    // 先保留内存中已修复的路径，等用户补全 LLM 配置后再一并落盘。
    if needs_save && load_repairs_can_be_persisted(&config) {
        return save_app_config_to_path_locked(path, config);
    }

    cache_put(path, &config);
    Ok(config)
}

/// 原子读-改-写应用配置，在单次 `DATA_LOCK -> CONFIG_LOCK` 持有期内完成加载、修改与落盘，
/// 消除并发配置写入时的丢失更新（lost update）。
pub fn update_app_config<F>(
    app_handle: tauri::AppHandle,
    mutate: F,
) -> Result<AppRuntimeConfig, AppError>
where
    F: FnOnce(&mut AppRuntimeConfig) -> Result<(), AppError>,
{
    let path = config_path(&app_handle)?;
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut config = load_app_config_locked(&app_handle, &path)?;
    mutate(&mut config)?;
    save_app_config_to_path_locked(&path, config)
}

/// 保存并返回落盘后的配置，细节见 [`save_app_config_unlocked`]
pub fn save_app_config_inner(
    app_handle: tauri::AppHandle,
    config: AppRuntimeConfig,
) -> Result<AppRuntimeConfig, AppError> {
    let _permit = read_lock();
    save_app_config_unlocked(app_handle, config)
}

/// 保存并返回**落盘后的**配置。
///
/// 返回规整结果而不是 `()`：`validate_and_normalize` 会做迁移、夹取上下界、
/// 补生成人格种子，落盘的内容和调用方提交的那份并不相同。不把它交回去，
/// 前端手里就一直是提交前的旧值，下次保存又原样提交一遍——对夹取类字段只是
/// 显示不同步，对人格种子则是每保存一次就换一套人格，「稳定随机」直接失效
pub(crate) fn save_app_config_unlocked(
    app_handle: tauri::AppHandle,
    config: AppRuntimeConfig,
) -> Result<AppRuntimeConfig, AppError> {
    let path = config_path(&app_handle)?;
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    save_app_config_to_path_locked(&path, config)
}

fn save_app_config_to_path_locked(
    path: &Path,
    mut config: AppRuntimeConfig,
) -> Result<AppRuntimeConfig, AppError> {
    validate_and_normalize(&mut config).map_err(AppError::validation)?;
    config.schema_version = CURRENT_SCHEMA_VERSION;
    let content = serde_yaml::to_string(&config).map_err(|error| {
        AppError::configuration("无法序列化应用配置").with_detail(error.to_string())
    })?;
    atomic_write(path, content.as_bytes())?;
    cache_put(path, &config);
    Ok(config)
}

fn read_config_file(path: &Path) -> Result<AppRuntimeConfig, AppError> {
    read_config_file_with_limit(path, MAX_CONFIG_FILE_BYTES)
}

fn read_config_file_with_limit(
    path: &Path,
    max_bytes: u64,
) -> Result<AppRuntimeConfig, AppError> {
    use std::io::Read;

    let meta = fs::metadata(path).map_err(|error| {
        AppError::storage("无法读取应用配置").with_detail(format!("{}: {error}", path.display()))
    })?;
    if !meta.is_file() {
        return Err(AppError::validation("请选择有效的配置文件"));
    }
    if meta.len() > max_bytes {
        return Err(AppError::validation(format!(
            "配置文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        )));
    }
    let file = fs::File::open(path).map_err(|error| {
        AppError::storage("无法读取应用配置").with_detail(format!("{}: {error}", path.display()))
    })?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| {
            AppError::storage("无法读取应用配置")
                .with_detail(format!("{}: {error}", path.display()))
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(AppError::validation(format!(
            "配置文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        )));
    }
    let content = String::from_utf8(bytes).map_err(|error| {
        AppError::configuration("应用配置文件不是有效的 UTF-8 文本")
            .with_detail(format!("{}: {error}", path.display()))
    })?;
    parse_config_content(&content).map_err(|error| {
        AppError::configuration("应用配置格式无效")
            .with_detail(format!("{}: {error}", path.display()))
    })
}

#[cfg(test)]
fn load_cached_or_read_config_with<F>(
    path: &Path,
    mut read_from_disk: F,
) -> Result<AppRuntimeConfig, AppError>
where
    F: FnMut(&Path) -> Result<AppRuntimeConfig, AppError>,
{
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stamp) = read_file_stamp(path) {
        if let Some(cached) = cache_get(&stamp) {
            return Ok(cached);
        }
    }
    let config = read_from_disk(path)?;
    cache_put(path, &config);
    Ok(config)
}

#[cfg(test)]
fn update_app_config_at_path<F>(path: &Path, mutate: F) -> Result<AppRuntimeConfig, AppError>
where
    F: FnOnce(&mut AppRuntimeConfig) -> Result<(), AppError>,
{
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut config = if let Some(stamp) = read_file_stamp(path) {
        match cache_get(&stamp) {
            Some(cached) => cached,
            None => read_config_file(path)?,
        }
    } else {
        read_config_file(path)?
    };
    mutate(&mut config)?;
    save_app_config_to_path_locked(path, config)
}

/// 把配置文件的内容解析成运行配置。
///
/// **整份反序列化，不要退回逐字段搬运。** 这里原本是一长串
/// `if let Some(x) = value.get("x") { config.x = ... }`，于是每新增一个配置段
/// 都必须记得回来补一行。漏了不会报错、编译通过、测试也全绿，
/// 只有用户改完设置重启后发现又回到了默认值——分析口径、回复轮询节奏、
/// 周期投递参数、拟人化四段就是这么整段丢掉的，而且丢了很久没人发现。
///
/// 现在新增字段默认就能存活，只有下面三处真正的版本迁移需要额外照顾。
/// `config_roundtrip_survives_every_section` 那条测试守着这个性质：
/// 以后再加配置段，忘了处理会当场变红，而不是等用户来报。
pub(crate) fn parse_config_content(content: &str) -> Result<AppRuntimeConfig, String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(content).map_err(|error| error.to_string())?;

    let schema_version: u32 = value
        .get("schema_version")
        .map(|version| serde_yaml::from_value(version.clone()))
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or(0);

    // 迁移点一：v0 的 llm_config 是另一套结构（密钥还是明文），
    // 交给标准反序列化会连累整份配置一起失败，所以先摘出去单独走迁移
    let raw_llm_config = value.get("llm_config").cloned();
    // 后面两处迁移要判断「键在不在」，而不是「值是什么」，得趁反序列化前问清楚
    let raw_greet_config = value.get("greet_config").cloned();
    let has_job_profiles = value.get("job_profiles").is_some();

    let mut without_llm_config = value;
    if let Some(mapping) = without_llm_config.as_mapping_mut() {
        mapping.remove(serde_yaml::Value::String("llm_config".to_string()));
    }

    let mut config: AppRuntimeConfig =
        serde_yaml::from_value(without_llm_config).map_err(|error| error.to_string())?;
    config.schema_version = schema_version;

    if let Some(raw_llm_config) = raw_llm_config {
        config.llm_config = parse_llm_config(&raw_llm_config, schema_version == 0)?;
    }

    if let Some(raw_greet_config) = raw_greet_config {
        // 迁移点二：早期版本没有 enable_llm 键，只要配过提示词就视为已启用 LLM 打招呼，
        // 避免升级后功能被静默关闭。用户显式写了 enable_llm 时以用户设置为准。
        if raw_greet_config.get("enable_llm").is_none()
            && config
                .greet_config
                .reply_prompt
                .as_deref()
                .is_some_and(|prompt| !prompt.trim().is_empty())
        {
            config.greet_config.enable_llm = true;
        }

        if schema_version < 2 {
            migrate_greet_send_sequence(&mut config.greet_config);
        }
    }

    if !has_job_profiles {
        // 迁移点三：v0-v2 的五块求职配置就是唯一的求职方案。迁移时完整复制，
        // 避免升级丢失平台筛选、简历或话术；之后仍保留顶层字段作为旧调用方的执行镜像。
        config.job_profiles = vec![JobProfile::from_runtime_mirror(
            DEFAULT_JOB_PROFILE_ID,
            DEFAULT_JOB_PROFILE_NAME,
            &config,
        )];
    }

    normalize_loaded_config(&mut config)?;
    Ok(config)
}

#[derive(Deserialize)]
struct RawLlmConfig {
    #[serde(default)]
    provider: Option<LlmProviderPreset>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    insecure: Option<bool>,
    #[serde(default)]
    daily_budget_cny: Option<f64>,
    #[serde(default)]
    model_pricing: Vec<ModelPricingRule>,
}

fn parse_llm_config(
    value: &serde_yaml::Value,
    allow_incomplete_legacy: bool,
) -> Result<Option<LlmConfig>, String> {
    if value.is_null() {
        return Ok(None);
    }

    let raw: RawLlmConfig =
        serde_yaml::from_value(value.clone()).map_err(|error| error.to_string())?;
    let base_url = raw.base_url.unwrap_or_default();
    let model = raw.model.unwrap_or_default();
    let has_service_fields = !base_url.trim().is_empty() || !model.trim().is_empty();
    if allow_incomplete_legacy && !service_is_usable(&base_url, &model) {
        return Ok(None);
    }

    let provider = match raw.provider {
        Some(provider) => provider,
        None if allow_incomplete_legacy => infer_legacy_provider(&base_url),
        None if !has_service_fields => return Ok(None),
        None => return Err("大模型服务预设不能为空".to_string()),
    };
    let mut config = LlmConfig {
        provider,
        base_url,
        model,
        insecure: raw.insecure.unwrap_or(false),
        daily_budget_cny: raw.daily_budget_cny,
        model_pricing: raw.model_pricing,
    };
    normalize_llm_config(&mut config);
    Ok(Some(config))
}

/// Known legacy URLs map to their matching preset. Unknown legacy endpoints
/// fall back to OpenAI-compatible routing through the OpenAI preset.
fn infer_legacy_provider(base_url: &str) -> LlmProviderPreset {
    let normalized = base_url.to_ascii_lowercase();
    if normalized.contains("anthropic") {
        LlmProviderPreset::Anthropic
    } else if normalized.contains("deepseek") {
        LlmProviderPreset::DeepSeek
    } else if normalized.contains("minimax") {
        LlmProviderPreset::MiniMax
    } else if normalized.contains("moonshot") {
        LlmProviderPreset::Moonshot
    } else if normalized.contains("11434") || normalized.contains("ollama") {
        LlmProviderPreset::Ollama
    } else if normalized.contains("openrouter") {
        LlmProviderPreset::OpenRouter
    } else if normalized.contains("xiaomimimo") {
        LlmProviderPreset::XiaomiMimo
    } else if normalized.contains("z.ai") {
        LlmProviderPreset::ZAi
    } else {
        LlmProviderPreset::OpenAi
    }
}

/// 读取时的容错规整。
///
/// 已经被旧版自动保存写入的不完整 LLM 配置仍然是用户草稿，不能因此让整个
/// 应用无法启动。除 LLM 地址/模型名的完整性外，版本、provider 反序列化、
/// 备用服务标识和其他结构校验都仍在这里执行。
pub(crate) fn normalize_loaded_config(config: &mut AppRuntimeConfig) -> Result<(), String> {
    if config.schema_version > CURRENT_SCHEMA_VERSION {
        return Err(format!(
            "应用配置版本 {} 高于当前支持的版本 {}",
            config.schema_version, CURRENT_SCHEMA_VERSION
        ));
    }

    normalize_llm_retry_config(&mut config.llm_retry_config);
    normalize_llm_fallbacks(&mut config.llm_fallbacks)?;
    // 顶层 analysis_config 不在这里规整：它是默认方案的镜像，
    // 值由下面的 normalize_job_profiles 从方案卡回写（方案卡各自已 clamp 过）。
    // 在这里再 clamp 一次的结果总会被覆盖，留着只会让人以为顶层是独立数据
    config.periodic_delivery_config.migrate_legacy_window();
    config.periodic_delivery_config.max_greets_per_day = config
        .periodic_delivery_config
        .max_greets_per_day
        .min(MAX_GREETS_PER_DAY);
    normalize_notification_config(&mut config.notification_config);
    config.humanize_config.ensure_seed();
    normalize_job_profiles(config)?;
    config.browser_config.max_parallel_tasks = config
        .browser_config
        .max_parallel_tasks
        .clamp(MIN_PARALLEL_TASKS, MAX_PARALLEL_TASKS);

    if config.llm_config.is_none() {
        config.llm_enabled = None;
        return Ok(());
    }

    if let Some(llm_config) = config.llm_config.as_mut() {
        normalize_llm_config(llm_config);
    }
    Ok(())
}

fn normalize_llm_config(config: &mut LlmConfig) {
    config.base_url = config.base_url.trim().trim_end_matches('/').to_string();
    config.model = config.model.trim().to_string();
    config.daily_budget_cny = config
        .daily_budget_cny
        .filter(|value| value.is_finite() && *value > 0.0);
    for rule in &mut config.model_pricing {
        rule.model_pattern = rule.model_pattern.trim().to_string();
        if !rule.input_per_million_cny.is_finite() || rule.input_per_million_cny < 0.0 {
            rule.input_per_million_cny = 0.0;
        }
        if !rule.output_per_million_cny.is_finite() || rule.output_per_million_cny < 0.0 {
            rule.output_per_million_cny = 0.0;
        }
    }
    config
        .model_pricing
        .retain(|rule| !rule.model_pattern.is_empty());
}

/// 所有最终落盘路径的 LLM 完整性校验。
///
/// 读取可以保留历史草稿，但新的保存、导出和导入不得再把空地址或空模型名写回文件。
pub(crate) fn validate_llm_config_for_persistence(
    config: &AppRuntimeConfig,
) -> Result<(), String> {
    if let Some(primary) = config.llm_config.as_ref() {
        if primary.base_url.trim().is_empty() {
            return Err("主用大模型服务地址不能为空".to_string());
        }
        if primary.model.trim().is_empty() {
            return Err("主用大模型名称不能为空".to_string());
        }
    }

    for fallback in &config.llm_fallbacks {
        if fallback.base_url.trim().is_empty() {
            return Err(format!("备用大模型服务 {} 的地址不能为空", fallback.id));
        }
        if fallback.model.trim().is_empty() {
            return Err(format!("备用大模型服务 {} 的模型名称不能为空", fallback.id));
        }
    }

    Ok(())
}

fn load_repairs_can_be_persisted(config: &AppRuntimeConfig) -> bool {
    validate_llm_config_for_persistence(config).is_ok()
}

/// 新配置落盘前的严格校验与规整。解析历史文件应调用
/// [`normalize_loaded_config`]，不得用严格保存规则阻断应用启动。
pub fn validate_and_normalize(config: &mut AppRuntimeConfig) -> Result<(), String> {
    normalize_loaded_config(config)?;
    validate_llm_config_for_persistence(config)
}

/// v1 在模板缺少 LLM 条目时会在运行期把生成内容隐式插到第一条。
/// v2 改为完全显式的发送序列，因此升级时只需补出这个条目；运行期不再保留兼容分支。
fn migrate_greet_send_sequence(greet: &mut GreetConfig) {
    let mut found_llm = false;
    greet.default_template.retain(|resource| {
        if resource.resource_type != ReplayResourceType::LLM {
            return true;
        }
        if found_llm {
            return false;
        }
        found_llm = true;
        true
    });

    let prompt_ready = greet
        .reply_prompt
        .as_deref()
        .is_some_and(|prompt| !prompt.trim().is_empty());
    if greet.enable_llm && prompt_ready && !found_llm {
        greet.default_template.insert(
            0,
            GreetResource::new(ReplayResourceType::LLM, String::new()),
        );
    }
}

fn validate_greet_template(greet: &GreetConfig) -> Result<(), String> {
    let llm_count = greet
        .default_template
        .iter()
        .filter(|resource| resource.resource_type == ReplayResourceType::LLM)
        .count();
    if llm_count > 1 {
        return Err("打招呼发送序列最多只能包含一条 LLM 内容".to_string());
    }
    Ok(())
}

/// 重试参数超出合理区间时直接夹紧，而不是拒绝保存：
/// 这类数值填错不影响功能正确性，没必要把用户挡在配置页外面。
fn normalize_llm_retry_config(retry: &mut LlmRetryConfig) {
    retry.network_retry_attempts = retry.network_retry_attempts.min(MAX_NETWORK_RETRY_ATTEMPTS);
    retry.retry_base_delay_ms = retry
        .retry_base_delay_ms
        .clamp(MIN_RETRY_BASE_DELAY_MS, MAX_RETRY_BASE_DELAY_MS);
    retry.request_timeout_seconds = retry.request_timeout_seconds.clamp(
        MIN_LLM_REQUEST_TIMEOUT_SECONDS,
        MAX_LLM_REQUEST_TIMEOUT_SECONDS,
    );
}

/// 标识只允许字母、数字、下划线和连字符：它会被拼进 keyring 条目名，
/// 放开任意字符会让密钥存取在不同平台上行为不一致。
fn is_valid_entry_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn normalize_llm_fallbacks(fallbacks: &mut Vec<LlmProviderEntry>) -> Result<(), String> {
    for entry in fallbacks.iter_mut() {
        entry.id = entry.id.trim().to_string();
        entry.base_url = entry.base_url.trim().trim_end_matches('/').to_string();
        entry.model = entry.model.trim().to_string();
        entry.label = entry
            .label
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_string);
    }

    // 历史配置里可能残留完全空白的占位行；它不包含任何可恢复信息，静默丢弃即可。
    fallbacks.retain(|entry| !(entry.base_url.is_empty() && entry.model.is_empty()));

    // 标识决定密钥存放在哪个 keyring 条目，读取历史草稿时也必须严格校验。
    // 地址和模型名的完整性由持久化路径另行校验；宽容读取时则保留草稿供 UI 修复。
    let mut seen_ids: HashSet<&str> = HashSet::new();
    for entry in fallbacks.iter() {
        if !is_valid_entry_id(&entry.id) {
            return Err("备用大模型服务的标识无效，仅支持字母、数字、下划线和连字符".to_string());
        }
        if entry.id == PRIMARY_LLM_ENTRY_ID {
            return Err(format!(
                "备用大模型服务不能使用保留标识 {PRIMARY_LLM_ENTRY_ID}"
            ));
        }
        if !seen_ids.insert(entry.id.as_str()) {
            return Err(format!("备用大模型服务标识重复：{}", entry.id));
        }
    }

    Ok(())
}

fn validate_export_config_path(raw_path: &str) -> Result<PathBuf, AppError> {
    if raw_path.contains('\0') {
        return Err(AppError::validation("导出路径包含非法字符"));
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("导出路径不能为空"));
    }
    let path = PathBuf::from(trimmed);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(AppError::validation("导出路径不能包含上级目录跳转 (..)"));
    }
    if path.file_name().is_none() {
        return Err(AppError::validation("导出路径必须指定文件名"));
    }
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("yaml" | "yml")) {
        return Err(AppError::validation("导出配置文件仅支持 .yaml 或 .yml 扩展名"));
    }
    Ok(path)
}

pub fn import_app_config_inner(
    app_handle: tauri::AppHandle,
    path: &str,
) -> Result<AppRuntimeConfig, AppError> {
    if path.contains('\0') {
        return Err(AppError::validation("导入路径包含非法字符"));
    }
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("导入路径不能为空"));
    }
    let mut config = read_config_file_with_limit(Path::new(trimmed), MAX_CONFIG_FILE_BYTES)?;
    ensure_browser_user_data_dir(&app_handle, &mut config)?;
    ensure_browser_exe_path(&mut config);
    save_app_config_inner(app_handle, config)
}

pub fn export_app_config_inner(path: &str, mut config: AppRuntimeConfig) -> Result<(), AppError> {
    let validated_path = validate_export_config_path(path)?;
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    validate_and_normalize(&mut config).map_err(AppError::validation)?;
    config.schema_version = CURRENT_SCHEMA_VERSION;
    let content = serde_yaml::to_string(&config).map_err(|error| {
        AppError::configuration("无法序列化应用配置").with_detail(error.to_string())
    })?;
    atomic_write(&validated_path, content.as_bytes())?;
    invalidate_config_cache_for_path(&validated_path);
    Ok(())
}

pub const MAX_RESUME_PDF_BYTES: u64 = 25 * 1024 * 1024;

pub fn parse_resume_pdf_inner(path: &str) -> Result<String, String> {
    parse_resume_pdf_inner_with_limit(path, MAX_RESUME_PDF_BYTES)
}

pub(crate) fn parse_resume_pdf_inner_with_limit(
    path: &str,
    max_bytes: u64,
) -> Result<String, String> {
    use std::io::Read;

    let path = Path::new(path);
    let is_pdf = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"));

    if !is_pdf {
        return Err("请选择 PDF 格式的简历文件".to_string());
    }

    let meta = fs::metadata(path).map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("请选择有效的 PDF 简历文件".to_string());
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "PDF 文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        ));
    }

    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "PDF 文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        ));
    }

    let content =
        kreuzberg::pdf::text::extract_text_from_pdf(&bytes).map_err(|error| error.to_string())?;

    Ok(content.trim().to_string())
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

/// 一张完整、可独立执行的求职方案卡。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct JobProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub archived: bool,
    pub job_filter_config: JobFilterConfig,
    #[serde(default)]
    pub platform_filter_config: PlatformFilterConfig,
    pub resume_config: ResumeConfig,
    pub greet_config: GreetConfig,
    pub replay_config: ReplayConfig,
    /// 岗位自动分析策略。旧配置没有这块时按「不自动分析」处理
    #[serde(default)]
    pub analysis_config: AnalysisConfig,
}

impl JobProfile {
    fn from_runtime_mirror(id: &str, name: &str, config: &AppRuntimeConfig) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            description: None,
            archived: false,
            job_filter_config: config.job_filter_config.clone(),
            platform_filter_config: config.platform_filter_config.clone(),
            resume_config: config.resume_config.clone(),
            greet_config: config.greet_config.clone(),
            replay_config: config.replay_config.clone(),
            analysis_config: config.analysis_config.clone(),
        }
    }
}

/// 运行中的配置快照实际绑定到哪张方案卡。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveJobProfile {
    pub id: String,
    pub name: String,
    pub snapshot_id: String,
}

/// 方案解析结果：既提供旧 RPA 可直接消费的扁平配置，也提供队列持久化所需元信息。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedJobProfile {
    pub config: AppRuntimeConfig,
    pub profile_id: String,
    pub profile_name: String,
    pub snapshot_id: String,
}

/// 将选中方案解析为旧执行层所需的扁平配置快照。
/// `profile_id` 为空时解析默认方案；归档方案不能用于创建新任务。
pub fn resolve_job_profile(
    config: &AppRuntimeConfig,
    profile_id: Option<&str>,
) -> Result<ResolvedJobProfile, String> {
    let mut snapshot = config.clone();
    // 快照解析不是持久化路径；历史 LLM 草稿由 llm_chain 排除，不应阻断不依赖
    // LLM 的任务。
    normalize_loaded_config(&mut snapshot)?;
    let profile = snapshot.job_profile(profile_id)?.clone();
    if profile.archived {
        return Err(format!(
            "求职方案「{}」已归档，不能用于新任务",
            profile.name
        ));
    }

    let snapshot_id = job_profile_snapshot_id(&profile)?;
    let active = ActiveJobProfile {
        id: profile.id.clone(),
        name: profile.name.clone(),
        snapshot_id: snapshot_id.clone(),
    };
    snapshot.job_filter_config = profile.job_filter_config;
    snapshot.platform_filter_config = profile.platform_filter_config;
    snapshot.resume_config = profile.resume_config;
    snapshot.greet_config = profile.greet_config;
    snapshot.replay_config = profile.replay_config;
    snapshot.analysis_config = profile.analysis_config;
    snapshot.global_company_blacklist = config.global_company_blacklist.clone();
    snapshot.active_job_profile = Some(active);

    Ok(ResolvedJobProfile {
        config: snapshot,
        profile_id: profile.id,
        profile_name: profile.name,
        snapshot_id,
    })
}

fn job_profile_snapshot_id(profile: &JobProfile) -> Result<String, String> {
    // 对稳定方案身份和实际执行内容做指纹。重命名或说明调整不会产生新版本；
    // 但两张不同方案即使内容暂时相同也必须保持快照身份隔离，否则后保存的
    // 方案元数据会覆盖前一张卡的历史归属。
    let bytes = serde_json::to_vec(&(
        &profile.id,
        &profile.job_filter_config,
        &profile.platform_filter_config,
        &profile.resume_config,
        &profile.greet_config,
        &profile.replay_config,
        &profile.analysis_config,
    ))
    .map_err(|error| error.to_string())?;
    // FNV-1a 是跨进程、跨平台确定的内容指纹；这里只用于识别相同执行内容，不承担安全用途。
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Ok(format!("jp-{hash:016x}"))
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
fn service_is_usable(base_url: &str, model: &str) -> bool {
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

    /// 按稳定标识查找方案；未传标识时使用默认方案。
    pub fn job_profile(&self, profile_id: Option<&str>) -> Result<&JobProfile, String> {
        let profile_id = profile_id
            .map(str::trim)
            .filter(|profile_id| !profile_id.is_empty())
            .unwrap_or(self.default_job_profile_id.as_str());
        self.job_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| format!("求职方案不存在：{profile_id}"))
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
    fn migrate_legacy_window(&mut self) {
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

fn default_delivery_windows() -> Vec<DeliveryWindow> {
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

/// 将用户输入的日报推送时间规整为 `HH:MM`（24 小时制），无效输入统一回落到 `21:00`。
pub(crate) fn normalize_daily_digest_time(raw: &str) -> String {
    let normalized_sep = raw.trim().replace('：', ":");
    let Some((hour_part, minute_part)) = normalized_sep.split_once(':') else {
        return DEFAULT_DAILY_DIGEST_TIME.to_string();
    };
    let hour_str = hour_part.trim();
    let minute_str = minute_part.trim();
    if !(1..=2).contains(&hour_str.len())
        || minute_str.len() != 2
        || !hour_str.bytes().all(|b| b.is_ascii_digit())
        || !minute_str.bytes().all(|b| b.is_ascii_digit())
    {
        return DEFAULT_DAILY_DIGEST_TIME.to_string();
    }
    let (Ok(hour), Ok(minute)) = (hour_str.parse::<u32>(), minute_str.parse::<u32>()) else {
        return DEFAULT_DAILY_DIGEST_TIME.to_string();
    };
    if hour > 23 || minute > 59 {
        return DEFAULT_DAILY_DIGEST_TIME.to_string();
    }
    format!("{hour:02}:{minute:02}")
}

fn normalize_notification_config(notification: &mut NotificationConfig) {
    notification.webhook_url = notification.webhook_url.trim().to_string();
    notification.interview_reminder_minutes = notification
        .interview_reminder_minutes
        .clamp(MIN_INTERVIEW_REMINDER_MINUTES, MAX_INTERVIEW_REMINDER_MINUTES);
    notification.daily_digest_time = normalize_daily_digest_time(&notification.daily_digest_time);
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
    fn ensure_seed(&mut self) {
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

fn normalize_analysis_config(analysis: &mut AnalysisConfig) {
    analysis.high_match_score = analysis.high_match_score.clamp(MIN_HIGH_MATCH_SCORE, 100);
    analysis.max_per_task = analysis.max_per_task.min(MAX_ANALYSIS_PER_TASK);
}

fn normalize_keyword_list(values: &mut Vec<String>) {
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(values.len());
    for value in values.drain(..) {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_lowercase()) {
            normalized.push(trimmed.to_string());
        }
    }
    *values = normalized;
}

fn normalize_job_filter_config(filter: &mut JobFilterConfig) {
    filter.semantic_match_threshold = filter
        .semantic_match_threshold
        .clamp(MIN_SEMANTIC_MATCH_THRESHOLD, MAX_SEMANTIC_MATCH_THRESHOLD);
    normalize_keyword_list(&mut filter.outsourcing_keywords);
}

fn normalize_resume_routing_platform(platform: Option<&str>) -> Option<String> {
    let raw = platform?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "boss" | "liepin" | "51job" => Some(lower),
        "job51" => Some("51job".to_string()),
        _ => None,
    }
}

fn normalize_resume_config(resume: &mut ResumeConfig) {
    let mut used_ids: HashSet<String> = resume
        .attachment_routing_rules
        .iter()
        .map(|rule| rule.id.trim())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();

    for (idx, rule) in resume.attachment_routing_rules.iter_mut().enumerate() {
        rule.id = rule.id.trim().to_string();
        rule.name = rule.name.trim().to_string();
        rule.target_resume_name = rule.target_resume_name.trim().to_string();
        normalize_keyword_list(&mut rule.keywords);
        rule.platform = normalize_resume_routing_platform(rule.platform.as_deref());
        if rule.id.is_empty() {
            let mut seq = idx + 1;
            let mut candidate = format!("route-{seq}");
            while !used_ids.insert(candidate.clone()) {
                seq += 1;
                candidate = format!("route-{seq}");
            }
            rule.id = candidate;
        }
    }
}

fn normalize_job_profiles(config: &mut AppRuntimeConfig) -> Result<(), String> {
    // 备份导入等旧路径可能直接把 v0-v2 YAML 反序列化为 AppRuntimeConfig，绕过
    // parse_config_content。这里补上同等迁移；v3 显式保存空列表仍按无效配置拒绝。
    if config.job_profiles.is_empty() && config.schema_version < 3 {
        config.job_profiles = vec![JobProfile::from_runtime_mirror(
            DEFAULT_JOB_PROFILE_ID,
            DEFAULT_JOB_PROFILE_NAME,
            config,
        )];
        config.default_job_profile_id = DEFAULT_JOB_PROFILE_ID.to_string();
    }

    let mut ids = HashSet::new();
    let mut active_count = 0usize;

    for profile in &mut config.job_profiles {
        profile.id = profile.id.trim().to_string();
        profile.name = profile.name.trim().to_string();
        profile.description = profile
            .description
            .take()
            .map(|description| description.trim().to_string())
            .filter(|description| !description.is_empty());

        normalize_analysis_config(&mut profile.analysis_config);
        normalize_job_filter_config(&mut profile.job_filter_config);
        normalize_resume_config(&mut profile.resume_config);
        crate::rpa::job51::filters::validate(&profile.platform_filter_config.job51)
            .map_err(|error| format!("求职方案「{}」的51job筛选无效：{error}", profile.name))?;

        if profile.id.is_empty() {
            return Err("求职方案标识不能为空".to_string());
        }
        if profile.name.is_empty() {
            return Err(format!("求职方案 {} 的名称不能为空", profile.id));
        }
        if !ids.insert(profile.id.clone()) {
            return Err(format!("求职方案标识重复：{}", profile.id));
        }
        if !profile.archived {
            active_count += 1;
        }
        validate_greet_template(&profile.greet_config)
            .map_err(|error| format!("求职方案「{}」无效：{error}", profile.name))?;
    }

    if active_count == 0 {
        return Err("至少需要保留一张未归档的求职方案".to_string());
    }

    config.default_job_profile_id = config.default_job_profile_id.trim().to_string();
    let default_profile = config
        .job_profiles
        .iter()
        .find(|profile| profile.id == config.default_job_profile_id)
        .ok_or_else(|| "默认求职方案不存在".to_string())?;
    if default_profile.archived {
        return Err("默认求职方案不能是已归档方案".to_string());
    }

    // 顶层是默认方案的执行镜像，**每一块都要同步**。这里原先漏了 analysis_config：
    // 加方案卡字段时改了 from_runtime_mirror 和 resolve_job_profile，唯独忘了这一处，
    // 于是顶层镜像里躺着一份永远不会更新的分析策略。
    // `top_level_mirror_matches_the_default_profile` 用整体比对守着这件事，
    // 以后再加配置块漏了同步会当场变红。
    config.job_filter_config = default_profile.job_filter_config.clone();
    config.platform_filter_config = default_profile.platform_filter_config.clone();
    config.resume_config = default_profile.resume_config.clone();
    config.greet_config = default_profile.greet_config.clone();
    config.replay_config = default_profile.replay_config.clone();
    config.analysis_config = default_profile.analysis_config.clone();
    Ok(())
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

    /// 存进去再读出来必须原样还在——**这条测试是防「设置重启后回到默认值」的总闸**。
    ///
    /// 它不点名任何具体字段，而是拿整份配置比对：以后新增配置段，只要解析路径
    /// 漏掉了它，这里就会当场变红。此前 `parse_config_content` 是逐字段手工搬运的，
    /// 新增的分析口径、回复轮询、周期投递、拟人化四段谁都没记得去补，
    /// 于是用户改完设置一重启就全没了，而所有测试当时都是绿的。
    ///
    /// 断言整体相等而不是逐项列举，正是为了不让这条测试也需要「记得维护」。
    #[test]
    fn config_roundtrip_survives_every_section() {
        let mut config = default_app_config();

        // 每一段都调成非默认值，默认值相等会让漏读字段看起来也「通过」
        config.onboarding_completed = true;
        config.analysis_config.high_match_score = 88;
        config.analysis_config.max_per_task = 42;
        config.analysis_config.skip_analyzed = false;
        config.reply_polling_config.interval_minutes = 7;
        config.reply_polling_config.jitter_seconds = 123;
        config.reply_polling_config.active_hours_enabled = false;
        config.periodic_delivery_config.interval_minutes = 45;
        config.periodic_delivery_config.window_enabled = true;
        config.humanize_config.enabled = true;
        config.humanize_config.persona_seed = 4_644_236_598_824_193;
        config.humanize_config.intensity = HumanizeIntensity::Cautious;
        config.periodic_delivery_config.max_greets_per_day = 66;
        config.notification_config.enabled = true;
        config.notification_config.provider = NotificationProvider::Wecom;
        config.notification_config.webhook_url = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test".to_string();
        config.notification_config.enable_interview_reminder = false;
        config.notification_config.interview_reminder_minutes = 45;
        config.notification_config.enable_daily_digest = true;
        config.notification_config.daily_digest_time = "20:30".to_string();
        config.desktop_notifications_enabled = false;
        config.close_to_tray = false;
        config.global_company_blacklist = vec!["某外包公司".to_string()];
        config.job_profiles[0].job_filter_config.query = Some("Rust 后端".to_string());
        config.job_profiles[0].job_filter_config.cities = vec![101010100, 101020100];
        config.job_profiles[0].job_filter_config.min_salary_k = Some(20);
        config.job_profiles[0].job_filter_config.max_salary_span_ratio = Some(2.0);
        config.job_profiles[0].job_filter_config.exclude_negotiable = true;
        config.job_profiles[0].job_filter_config.max_greets_per_company = 2;
        config.job_profiles[0].job_filter_config.company_cooldown_days = 14;
        config.job_profiles[0].job_filter_config.rejected_company_cooldown_days = 30;
        config.job_profiles[0].job_filter_config.enable_cross_platform_dedup = false;
        config.job_profiles[0].job_filter_config.exclude_outsourcing_jobs = true;
        config.job_profiles[0].job_filter_config.outsourcing_keywords =
            vec!["某人力".to_string(), "BP".to_string()];
        config.job_profiles[0].job_filter_config.semantic_match_threshold = 82;
        config.job_profiles[0].platform_filter_config.liepin.active_filter_enabled = true;
        config.job_profiles[0].platform_filter_config.liepin.active_threshold =
            BossRecruiterActiveThreshold::ThreeDays;
        config.job_profiles[0].platform_filter_config.liepin.exclude_headhunter_jobs = true;
        config.job_profiles[0].platform_filter_config.job51.issuedate = Some("2".to_string());
        config.job_profiles[0].resume_config.job51_resume_name = Some("Rust主简历".to_string());
        config.job_profiles[0].resume_config.attachment_routing_rules = vec![ResumeRoutingRule {
            id: "route-ai".to_string(),
            name: "AI 方向简历".to_string(),
            enabled: true,
            keywords: vec!["Agent".to_string(), "LLM".to_string()],
            match_target: ResumeRoutingTarget::Title,
            platform: Some("boss".to_string()),
            target_resume_name: "AI算法简历.pdf".to_string(),
        }];
        config.job_profiles[0].greet_config.variants = vec![GreetVariant {
            id: "v-metrics".to_string(),
            name: "成果导向".to_string(),
            enabled: true,
            reply_prompt: Some("优先突出核心指标和落地成果".to_string()),
            template_text: Some("您好，我有5年高并发系统经验".to_string()),
        }];
        config.job_filter_config.query = Some("Rust 后端".to_string());
        config.greet_config.enable_llm = true;
        config.greet_config.reply_prompt = Some("打招呼提示词".to_string());
        config.replay_config.enable_llm = true;
        config.replay_config.max_reply_chars = 321;
        config.resume_config.inject_llm_context = true;
        config.browser_config.max_parallel_tasks = 2;

        // 走真实的落盘路径：先规整，再序列化，再解析回来
        validate_and_normalize(&mut config).expect("基准配置本身必须是合法的");
        let yaml = serde_yaml::to_string(&config).expect("序列化配置");
        let parsed = parse_config_content(&yaml).expect("解析刚写出去的配置");

        assert_eq!(
            parsed, config,
            "存进去又读出来的配置和原来不一样，说明解析路径漏掉了某个配置段"
        );
        assert!(parsed.job_filter_config.exclude_outsourcing_jobs);
        assert_eq!(
            parsed.job_filter_config.outsourcing_keywords,
            vec!["某人力".to_string(), "BP".to_string()]
        );
        assert_eq!(parsed.resume_config.attachment_routing_rules.len(), 1);
        assert_eq!(
            parsed.resume_config.attachment_routing_rules[0].target_resume_name,
            "AI算法简历.pdf"
        );
    }

    /// 顶层那几块是默认方案卡的执行镜像，规整之后两边必须逐块一致。
    ///
    /// 同一份配置在代码里有三处反向搬运：`from_runtime_mirror`（顶层→方案卡）、
    /// `resolve_job_profile`（方案卡→顶层）、`normalize_job_profiles`（默认方案→顶层）。
    /// 加一块新配置就要记得改三处，而 analysis_config 当初只改了前两处——
    /// 顶层因此长期躺着一份永不更新的分析策略。
    ///
    /// 这条测试**不列举任何配置块**：它把规整后的顶层重新投影成一张方案卡，
    /// 与默认方案整体比对。以后新增配置块只要漏了同步，这里立刻失败。
    #[test]
    fn top_level_mirror_matches_the_default_profile() {
        let mut config = default_app_config();
        let default_id = config.default_job_profile_id.clone();
        {
            let profile = config
                .job_profiles
                .iter_mut()
                .find(|profile| profile.id == default_id)
                .expect("出厂配置必须有默认方案");
            // 每一块都调成非默认值，否则「漏同步」和「本来就相等」区分不开
            profile.job_filter_config.query = Some("Rust 后端".to_string());
            profile.platform_filter_config.liepin.dq = Some("020".to_string());
            profile.resume_config.inject_llm_context = true;
            profile.greet_config.enable_llm = true;
            profile.greet_config.reply_prompt = Some("打招呼提示词".to_string());
            profile.greet_config.variants = vec![GreetVariant {
                id: "v-1".to_string(),
                name: "直奔主题".to_string(),
                enabled: true,
                reply_prompt: Some("第一句直奔主题".to_string()),
                template_text: None,
            }];
            profile.replay_config.max_reply_chars = 321;
            profile.analysis_config.high_match_score = 88;
        }

        validate_and_normalize(&mut config).expect("规整必须通过");

        let default_profile = config
            .job_profiles
            .iter()
            .find(|profile| profile.id == default_id)
            .expect("默认方案还在")
            .clone();
        let mirrored =
            JobProfile::from_runtime_mirror(&default_profile.id, &default_profile.name, &config);
        let mut expected = default_profile;
        // from_runtime_mirror 只投影配置块，这两个字段本来就不参与镜像
        expected.description = None;
        expected.archived = false;

        assert_eq!(
            mirrored, expected,
            "顶层镜像和默认方案卡不一致，说明 normalize_job_profiles 漏同步了某一块配置"
        );
    }

    /// 整段缺失时不能让整份配置反序列化失败——那等于用户直接进不去应用。
    /// 逐字段搬运的老写法天生容错，换成整体反序列化后这个性质要靠
    /// `#[serde(default = ...)]` 显式保住，所以专门测一条
    #[test]
    fn a_config_file_missing_whole_sections_still_loads_with_defaults() {
        let parsed = parse_config_content(
            "schema_version: 3\nonboarding_completed: true\n",
        )
        .expect("缺整段的配置文件必须仍能加载");

        assert!(parsed.onboarding_completed);
        assert_eq!(
            parsed.job_filter_config.query,
            default_job_filter_config().query
        );
        assert_eq!(
            parsed.replay_config.max_reply_chars,
            default_replay_config().max_reply_chars
        );
        assert!(!parsed.job_profiles.is_empty(), "必须补出默认方案卡");
    }

    fn configured_llm() -> LlmConfig {
        LlmConfig {
            provider: LlmProviderPreset::Ollama,
            base_url: "  http://127.0.0.1:11434/v1///  ".to_string(),
            model: "  qwen3  ".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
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

    #[test]
    fn valid_llm_config_is_trimmed_and_trailing_slashes_are_removed() {
        let mut config = default_app_config();
        config.llm_config = Some(configured_llm());

        validate_and_normalize(&mut config).unwrap();

        let llm = config.llm_config.unwrap();
        assert_eq!(llm.base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(llm.model, "qwen3");
    }

    /// 旧版已写入的不完整主用服务必须能读出来修复，但不允许再次落盘。
    #[test]
    fn incomplete_current_llm_config_loads_as_a_draft_but_cannot_be_persisted() {
        for (base_url, model, expected_base_url, expected_model) in [
            ("", "qwen3", "", "qwen3"),
            ("   ", "qwen3", "", "qwen3"),
            (" http://localhost/v1/// ", "", "http://localhost/v1", ""),
            ("http://localhost/v1", "   ", "http://localhost/v1", ""),
        ] {
            let mut config = default_app_config();
            config.llm_config = Some(LlmConfig {
                provider: LlmProviderPreset::OpenAi,
                base_url: base_url.to_string(),
                model: model.to_string(),
                insecure: false,
                daily_budget_cny: None,
                model_pricing: Vec::new(),
            });

            let yaml = serde_yaml::to_string(&config).unwrap();
            let mut loaded = parse_config_content(&yaml).expect("历史草稿不应阻断启动");
            let llm = loaded.llm_config.as_ref().unwrap();
            assert_eq!(llm.base_url, expected_base_url);
            assert_eq!(llm.model, expected_model);
            assert!(!loaded.llm_active());
            assert!(loaded.llm_chain().is_empty());
            let error = validate_and_normalize(&mut loaded).unwrap_err();
            assert!(error.contains("不能为空"));
        }
    }

    #[test]
    fn invalid_provider_is_still_rejected_while_loading_a_draft() {
        let error = parse_config_content(
            r#"
schema_version: 3
llm_config:
  provider: definitely_not_a_provider
  base_url: https://llm.example.test/v1
  model: ""
"#,
        )
        .unwrap_err();

        assert!(error.contains("unknown variant"));
    }

    #[test]
    fn incomplete_llm_draft_does_not_trigger_strict_load_repair_writeback() {
        let config = parse_config_content(
            r#"
schema_version: 3
llm_config:
  provider: openai
  base_url: https://llm.example.test/v1/
  model: ""
browser_config:
  user_data_dir: ""
  chrome_exe_path: null
"#,
        )
        .expect("历史草稿必须能加载");

        let llm = config.llm_config.as_ref().unwrap();
        assert_eq!(llm.provider, LlmProviderPreset::OpenAi);
        assert_eq!(llm.base_url, "https://llm.example.test/v1");
        assert_eq!(llm.model, "");
        assert!(config.llm_chain().is_empty());
        assert!(!load_repairs_can_be_persisted(&config));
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

    /// 老配置里投递时段是 `window_start_minute`/`window_end_minute` 两个标量。
    /// 缺了这条迁移，表现不是报错而是静默重置：老用户升级后时段回到 09:00-18:00，
    /// 而他原本设的可能是夜间投递，任务于是在完全不该跑的时间开投
    #[test]
    fn a_legacy_single_window_config_migrates_into_the_window_list() {
        let mut config = default_app_config();
        config.periodic_delivery_config.windows = Vec::new();
        config.periodic_delivery_config.window_start_minute = Some(22 * 60);
        config.periodic_delivery_config.window_end_minute = Some(6 * 60);

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(
            config.periodic_delivery_config.windows,
            vec![DeliveryWindow {
                start_minute: 22 * 60,
                end_minute: 6 * 60,
            }]
        );
        // 迁移完就把老字段清空，写回配置文件时不再出现
        assert_eq!(config.periodic_delivery_config.window_start_minute, None);
        assert_eq!(config.periodic_delivery_config.window_end_minute, None);
    }

    /// 已经有多段数据时不能被老字段覆盖，否则每次存盘都会退回单段
    #[test]
    fn an_existing_window_list_wins_over_the_legacy_fields() {
        let mut config = default_app_config();
        config.periodic_delivery_config.windows = vec![
            DeliveryWindow { start_minute: 9 * 60, end_minute: 12 * 60 },
            DeliveryWindow { start_minute: 14 * 60, end_minute: 18 * 60 },
        ];
        config.periodic_delivery_config.window_start_minute = Some(0);
        config.periodic_delivery_config.window_end_minute = Some(60);

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(config.periodic_delivery_config.windows.len(), 2);
        assert_eq!(
            config.periodic_delivery_config.windows[0].start_minute,
            9 * 60
        );
    }

    /// 时段列表被清空时兜回默认，而不是留一个「开了时段限制却一段都没有」的空壳
    #[test]
    fn an_empty_window_list_falls_back_to_the_default_window() {
        let mut config = default_app_config();
        config.periodic_delivery_config.window_enabled = true;
        config.periodic_delivery_config.windows = Vec::new();

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(
            config.periodic_delivery_config.windows,
            default_delivery_windows()
        );
    }

    /// 关闭时段限制（全天可投）时保留空列表，避免保存时被悄悄填回 9-18
    #[test]
    fn empty_window_list_is_preserved_when_window_disabled() {
        let mut config = default_app_config();
        config.periodic_delivery_config.window_enabled = false;
        config.periodic_delivery_config.windows = Vec::new();

        validate_and_normalize(&mut config).unwrap();

        assert!(config.periodic_delivery_config.windows.is_empty());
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
    fn future_schema_versions_are_rejected_instead_of_downgraded() {
        let error = parse_config_content(&format!(
            "schema_version: {}\nllm_config: null\n",
            CURRENT_SCHEMA_VERSION + 1
        ))
        .unwrap_err();

        assert!(error.contains("版本"));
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
            (LlmProviderPreset::XiaomiMimo, "xiaomi_mimo"),
            (LlmProviderPreset::ZAi, "zai"),
        ];

        for (preset, expected) in cases {
            assert_eq!(serde_yaml::to_string(&preset).unwrap().trim(), expected);
        }
    }

    #[test]
    fn incomplete_legacy_llm_config_becomes_none() {
        let config = parse_config_content(
            r#"
llm_config:
  use_custom: true
  base_url: ""
  model: qwen3
  api_key: plaintext
"#,
        )
        .unwrap();

        assert_eq!(config.schema_version, 0);
        assert!(config.llm_config.is_none());
    }

    #[test]
    fn complete_legacy_llm_config_is_preserved_and_provider_is_inferred() {
        let config = parse_config_content(
            r#"
llm_config:
  use_custom: false
  base_url: https://api.deepseek.com/
  model: deepseek-chat
  api_key: plaintext
"#,
        )
        .unwrap();

        let llm = config.llm_config.unwrap();
        assert_eq!(llm.provider, LlmProviderPreset::DeepSeek);
        assert_eq!(llm.base_url, "https://api.deepseek.com");
        assert_eq!(llm.model, "deepseek-chat");
    }

    #[test]
    fn complete_unknown_legacy_llm_config_maps_to_openai_provider() {
        let config = parse_config_content(
            r#"
llm_config:
  use_custom: true
  base_url: https://llm.example.test/v1
  model: private-model
"#,
        )
        .unwrap();

        assert_eq!(
            config.llm_config.unwrap().provider,
            LlmProviderPreset::OpenAi
        );
    }

    #[test]
    fn legacy_advanced_llm_fields_are_ignored() {
        let config = parse_config_content(
            r#"
schema_version: 1
llm_config:
  provider: openai
  base_url: https://llm.example.test/v1
  model: private-model
  timeout_seconds: 30
  temperature: 0.7
  max_tokens: 2048
"#,
        )
        .unwrap();

        let llm = config.llm_config.unwrap();
        assert_eq!(llm.provider, LlmProviderPreset::OpenAi);
        assert_eq!(llm.base_url, "https://llm.example.test/v1");
        assert_eq!(llm.model, "private-model");
        let serialized = serde_yaml::to_string(&llm).unwrap();
        assert!(!serialized.contains("timeout_seconds"));
        assert!(!serialized.contains("temperature"));
        assert!(!serialized.contains("max_tokens"));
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

    /// 内置 YAML 解析失败时 `bundled_app_config` 会静默回落，问题不会自己冒出来。
    /// 尤其是 `trigger: off` 一旦漏了引号就会被 YAML 当成布尔值，这里显式守住。
    #[test]
    fn bundled_config_parses_the_analysis_block() {
        let config = parse_config_content(DEFAULT_CONFIG_YAML).expect("内置配置必须可解析");

        assert_eq!(config.analysis_config.trigger, AnalysisTrigger::Off);
        assert!(config.analysis_config.skip_analyzed);
        assert_eq!(
            config.analysis_config.high_match_score,
            DEFAULT_HIGH_MATCH_SCORE
        );
        let profile = config.job_profile(None).expect("默认方案必须存在");
        assert_eq!(profile.analysis_config.trigger, AnalysisTrigger::Off);
    }

    /// 升级前的配置文件没有这一块，读进来要按「不自动分析」兜底而不是报错
    #[test]
    fn config_without_analysis_block_falls_back_to_defaults() {
        let mut config = default_app_config();
        config.analysis_config.trigger = AnalysisTrigger::GreetSent;
        let yaml = serde_yaml::to_string(&config).unwrap();
        let stripped: String = yaml
            .lines()
            .filter(|line| !line.contains("analysis_config") && !line.contains("trigger:"))
            .filter(|line| {
                !line.contains("skip_analyzed")
                    && !line.contains("max_per_task")
                    && !line.contains("high_match_score")
            })
            .collect::<Vec<_>>()
            .join("\n");

        let parsed = parse_config_content(&stripped).expect("缺少分析配置仍应可解析");
        assert_eq!(parsed.analysis_config.trigger, AnalysisTrigger::Off);
        assert_eq!(
            parsed.analysis_config.high_match_score,
            DEFAULT_HIGH_MATCH_SCORE
        );
    }

    /// 分数线和限额都必须落在可用区间内，避免手改配置文件把统计口径改坏。
    ///
    /// 权威值在方案卡上，顶层只是默认方案的镜像，所以越界值在方案卡上被夹住之后，
    /// 顶层拿到的是夹住之后的结果——而不是顶层自己那份越界值各夹各的
    #[test]
    fn analysis_config_is_clamped_to_a_usable_range() {
        let mut config = default_app_config();
        // 顶层这两个越界值都该被默认方案的镜像盖掉，不该幸存下来
        config.analysis_config.high_match_score = 5;
        config.analysis_config.max_per_task = 9_999;
        config.job_profiles[0].analysis_config.high_match_score = 200;
        config.job_profiles[0].analysis_config.max_per_task = 9_999;

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(config.job_profiles[0].analysis_config.high_match_score, 100);
        assert_eq!(
            config.job_profiles[0].analysis_config.max_per_task,
            MAX_ANALYSIS_PER_TASK
        );
        assert_eq!(config.analysis_config.high_match_score, 100);
        assert_eq!(config.analysis_config.max_per_task, MAX_ANALYSIS_PER_TASK);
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
    fn legacy_greet_config_without_enable_llm_but_with_prompt_is_migrated_to_enabled() {
        let config = parse_config_content(
            r#"
schema_version: 1
greet_config:
  reply_prompt: "请根据岗位信息生成打招呼内容"
  default_template: []
"#,
        )
        .unwrap();

        assert!(config.greet_config.enable_llm);
        assert_eq!(config.greet_config.default_template.len(), 1);
        assert_eq!(
            config.greet_config.default_template[0].resource_type,
            ReplayResourceType::LLM
        );
    }

    #[test]
    fn legacy_greet_config_without_prompt_keeps_llm_disabled() {
        for prompt in ["null", "\"\"", "\"   \""] {
            let config = parse_config_content(&format!(
                r#"
schema_version: 1
greet_config:
  reply_prompt: {prompt}
  default_template: []
"#
            ))
            .unwrap();

            assert!(
                !config.greet_config.enable_llm,
                "提示词为 {prompt} 时不应自动启用 LLM 打招呼"
            );
        }
    }

    #[test]
    fn explicit_greet_enable_llm_false_is_respected_over_migration() {
        let config = parse_config_content(
            r#"
schema_version: 1
greet_config:
  enable_llm: false
  reply_prompt: "请根据岗位信息生成打招呼内容"
  default_template: []
"#,
        )
        .unwrap();

        assert!(!config.greet_config.enable_llm);
    }

    /// 这个字段改过名。旧配置里它叫 enable_auto_replay，升级后必须照样读得进来，
    /// 否则用户什么都没动，模板回复就静默关掉了
    #[test]
    fn the_legacy_auto_replay_key_still_loads_into_the_renamed_field() {
        let config = parse_config_content(
            r#"
schema_version: 1
replay_config:
  enable_auto_replay: true
  templates: []
  enable_llm: false
  reply_prompt: null
"#,
        )
        .unwrap();

        assert!(config.replay_config.enable_template_reply);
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
    fn v1_greet_without_llm_slot_is_migrated_once_to_an_explicit_first_item() {
        let config = parse_config_content(
            r#"
schema_version: 1
greet_config:
  enable_llm: true
  reply_prompt: "生成内容"
  default_template:
    - resource_type: Text
      content: "固定内容"
"#,
        )
        .unwrap();

        assert_eq!(config.greet_config.default_template.len(), 2);
        assert_eq!(
            config.greet_config.default_template[0].resource_type,
            ReplayResourceType::LLM
        );
        assert_eq!(config.greet_config.default_template[1].content, "固定内容");

        let serialized = serde_yaml::to_string(&config).unwrap();
        let restored = parse_config_content(&serialized).unwrap();
        assert_eq!(restored.greet_config.default_template.len(), 2);
    }

    #[test]
    fn multiple_llm_items_are_rejected() {
        let mut config = default_app_config();
        config.job_profiles[0].greet_config.default_template = vec![
            GreetResource::new(ReplayResourceType::LLM, String::new()),
            GreetResource::new(ReplayResourceType::LLM, String::new()),
        ];

        let error = validate_and_normalize(&mut config).unwrap_err();
        assert!(error.contains("最多只能包含一条 LLM"));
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
    fn v2_flat_config_is_migrated_losslessly_to_default_profile() {
        let config = parse_config_content(
            r#"
schema_version: 2
job_filter_config:
  query: AI 应用工程师
  city: 101020100
  job_type: 1901
  salary: 405
  experience: [103]
  dgree: [203]
  industry: []
  scale: []
  stage: []
  keywords: [Agent]
  exclude_keywords: [外包]
  company_keywords: []
  company_exclude_keywords: []
  enable_semantic_filter: true
  semantic_filter_intent: "AI Agent 应用开发"
  regex_rules: []
platform_filter_config:
  liepin:
    dq: "020"
    salary_code: "40$60"
    pub_time: "3"
    work_year_code: "1$3"
    comp_tag: ["104"]
greet_config:
  enable_llm: false
  reply_prompt: null
  default_template:
    - resource_type: Text
      content: "您好"
replay_config:
  enable_auto_replay: false
  templates: []
  enable_llm: false
  reply_prompt: null
  background_context: "可立即到岗"
browser_config:
  user_data_dir: profile
  chrome_exe_path: null
resume_config:
  inject_llm_context: true
  resume_path: resume.pdf
  resume_content: "Agent 项目经验"
"#,
        )
        .unwrap();

        assert_eq!(config.job_profiles.len(), 1);
        assert_eq!(config.default_job_profile_id, DEFAULT_JOB_PROFILE_ID);
        let profile = &config.job_profiles[0];
        assert_eq!(profile.name, DEFAULT_JOB_PROFILE_NAME);
        assert_eq!(
            profile.job_filter_config.query.as_deref(),
            Some("AI 应用工程师")
        );
        assert_eq!(
            profile.platform_filter_config.liepin.dq.as_deref(),
            Some("020")
        );
        assert_eq!(
            profile.resume_config.resume_content.as_deref(),
            Some("Agent 项目经验")
        );
        assert_eq!(profile.greet_config.default_template[0].content, "您好");
        assert_eq!(
            profile.replay_config.background_context.as_deref(),
            Some("可立即到岗")
        );
    }

    #[test]
    fn job_profile_validation_rejects_invalid_collections_and_default() {
        let mut config = default_app_config();
        config.job_profiles[0].name = "   ".to_string();
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("名称不能为空"));

        let mut config = default_app_config();
        config.job_profiles.push(config.job_profiles[0].clone());
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("标识重复"));

        let mut config = default_app_config();
        config.default_job_profile_id = "missing".to_string();
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("默认求职方案不存在"));

        let mut config = default_app_config();
        config.job_profiles[0].archived = true;
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("至少需要保留"));

        let mut config = default_app_config();
        let mut available = config.job_profiles[0].clone();
        available.id = "available".to_string();
        config.job_profiles.push(available);
        config.job_profiles[0].archived = true;
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("默认求职方案不能是已归档"));
    }

    #[test]
    fn v3_explicit_empty_profile_collection_is_rejected() {
        let error = parse_config_content(
            r#"
schema_version: 3
default_job_profile_id: default
job_profiles: []
"#,
        )
        .unwrap_err();

        assert!(error.contains("至少需要保留"));
    }

    #[test]
    fn direct_v2_deserialization_is_migrated_during_normalization() {
        let serialized = serde_yaml::to_string(&default_app_config()).unwrap();
        let mut value: serde_yaml::Value = serde_yaml::from_str(&serialized).unwrap();
        let mapping = value.as_mapping_mut().unwrap();
        mapping.remove(serde_yaml::Value::String("job_profiles".to_string()));
        mapping.remove(serde_yaml::Value::String(
            "default_job_profile_id".to_string(),
        ));
        mapping.insert(
            serde_yaml::Value::String("schema_version".to_string()),
            serde_yaml::Value::Number(2.into()),
        );
        let legacy = serde_yaml::to_string(&value).unwrap();
        let mut config: AppRuntimeConfig = serde_yaml::from_str(&legacy).unwrap();

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(config.job_profiles.len(), 1);
        assert_eq!(config.job_profiles[0].id, DEFAULT_JOB_PROFILE_ID);
        assert_eq!(
            config.job_profiles[0].job_filter_config,
            config.job_filter_config
        );
    }

    #[test]
    fn profile_config_round_trip_preserves_cards_and_default_mirror() {
        let mut config = default_app_config();
        let mut second = config.job_profiles[0].clone();
        second.id = "rust-backend".to_string();
        second.name = "Rust 后端".to_string();
        second.description = Some("  高并发服务端方向  ".to_string());
        second.job_filter_config.query = Some("Rust 后端工程师".to_string());
        config.job_profiles.push(second);
        config.default_job_profile_id = "rust-backend".to_string();
        validate_and_normalize(&mut config).unwrap();

        let serialized = serde_yaml::to_string(&config).unwrap();
        let restored = parse_config_content(&serialized).unwrap();

        assert_eq!(restored.job_profiles.len(), 2);
        assert_eq!(restored.default_job_profile_id, "rust-backend");
        assert_eq!(
            restored.job_profiles[1].description.as_deref(),
            Some("高并发服务端方向")
        );
        assert_eq!(
            restored.job_filter_config.query.as_deref(),
            Some("Rust 后端工程师")
        );
        assert_eq!(restored.active_job_profile, None);
    }

    #[test]
    fn normalization_mirrors_default_profile_into_flat_config() {
        let mut config = default_app_config();
        config.job_profiles[0].job_filter_config.query = Some("后端工程师".to_string());
        config.job_profiles[0].resume_config.resume_content = Some("Rust 项目".to_string());
        config.job_filter_config.query = Some("过期镜像".to_string());

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(
            config.job_filter_config.query.as_deref(),
            Some("后端工程师")
        );
        assert_eq!(
            config.resume_config.resume_content.as_deref(),
            Some("Rust 项目")
        );
    }

    #[test]
    fn resolve_job_profile_builds_flat_immutable_execution_snapshot() {
        let mut config = default_app_config();
        let mut ai_profile = config.job_profiles[0].clone();
        ai_profile.id = "ai-agent".to_string();
        ai_profile.name = "AI Agent".to_string();
        ai_profile.job_filter_config.query = Some("AI Agent 工程师".to_string());
        ai_profile.resume_config.resume_content = Some("定向简历".to_string());
        config.job_profiles.push(ai_profile);

        let resolved = resolve_job_profile(&config, Some("ai-agent")).unwrap();

        assert_eq!(resolved.profile_id, "ai-agent");
        assert_eq!(resolved.profile_name, "AI Agent");
        assert!(resolved.snapshot_id.starts_with("jp-"));
        assert_eq!(
            resolved.config.job_filter_config.query.as_deref(),
            Some("AI Agent 工程师")
        );
        assert_eq!(
            resolved.config.resume_config.resume_content.as_deref(),
            Some("定向简历")
        );
        assert_eq!(
            resolved.config.active_job_profile.as_ref().unwrap().id,
            "ai-agent"
        );
        assert!(!serde_yaml::to_string(&resolved.config)
            .unwrap()
            .contains("active_job_profile"));

        // 后续编辑原方案不会污染已经解析完成的队列快照。
        config.job_profiles[1].resume_config.resume_content = Some("新版简历".to_string());
        assert_eq!(
            resolved.config.resume_config.resume_content.as_deref(),
            Some("定向简历")
        );
    }

    #[test]
    fn snapshot_id_tracks_execution_content_but_not_profile_label() {
        let config = default_app_config();
        let first = resolve_job_profile(&config, None).unwrap();
        let mut renamed = config.clone();
        renamed.job_profiles[0].name = "重命名方案".to_string();
        let second = resolve_job_profile(&renamed, None).unwrap();
        assert_eq!(first.snapshot_id, second.snapshot_id);

        renamed.job_profiles[0].job_filter_config.query = Some("Java".to_string());
        let changed = resolve_job_profile(&renamed, None).unwrap();
        assert_ne!(first.snapshot_id, changed.snapshot_id);

        let mut copied = config.clone();
        copied.job_profiles[0].id = "copied-profile".to_string();
        copied.default_job_profile_id = "copied-profile".to_string();
        let copied = resolve_job_profile(&copied, None).unwrap();
        assert_ne!(first.snapshot_id, copied.snapshot_id);
    }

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
    fn retry_settings_are_clamped_instead_of_rejected() {
        let mut config = default_app_config();
        config.llm_retry_config = LlmRetryConfig {
            network_retry_attempts: 99,
            retry_base_delay_ms: 1,
            request_timeout_seconds: 9_999,
        };

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(
            config.llm_retry_config.network_retry_attempts,
            MAX_NETWORK_RETRY_ATTEMPTS
        );
        assert_eq!(
            config.llm_retry_config.retry_base_delay_ms,
            MIN_RETRY_BASE_DELAY_MS
        );
        assert_eq!(
            config.llm_retry_config.request_timeout_seconds,
            MAX_LLM_REQUEST_TIMEOUT_SECONDS
        );

        config.llm_retry_config.retry_base_delay_ms = 999_999;
        validate_and_normalize(&mut config).unwrap();
        assert_eq!(
            config.llm_retry_config.retry_base_delay_ms,
            MAX_RETRY_BASE_DELAY_MS
        );
    }

    #[test]
    fn browser_parallelism_defaults_to_three_and_is_clamped_to_supported_range() {
        let legacy = parse_config_content(
            "schema_version: 2\nbrowser_config:\n  user_data_dir: profile\n  chrome_exe_path: null\n",
        )
        .unwrap();
        assert_eq!(legacy.browser_config.max_parallel_tasks, 3);

        let mut config = default_app_config();
        config.browser_config.max_parallel_tasks = 99;
        validate_and_normalize(&mut config).unwrap();
        assert_eq!(config.browser_config.max_parallel_tasks, MAX_PARALLEL_TASKS);

        config.browser_config.max_parallel_tasks = 0;
        validate_and_normalize(&mut config).unwrap();
        assert_eq!(config.browser_config.max_parallel_tasks, MIN_PARALLEL_TASKS);
    }

    /// 读取时，全空的行视为未填写的占位并丢弃；填了一半的历史草稿要留住，
    /// 但不能进降级链，也不能再次落盘。
    #[test]
    fn fallback_drafts_load_safely_but_half_filled_rows_cannot_be_persisted() {
        let mut config = default_app_config();
        config.llm_config = Some(LlmConfig {
            provider: LlmProviderPreset::OpenAi,
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        let mut blank = fallback_entry("backup-blank", "");
        blank.base_url = "   ".to_string();
        config.llm_fallbacks = vec![
            blank,
            fallback_entry("backup-half", ""),
            fallback_entry("backup-a", "qwen-max"),
        ];

        normalize_loaded_config(&mut config).unwrap();

        let ids: Vec<&str> = config
            .llm_fallbacks
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(ids, vec!["backup-half", "backup-a"]);

        let chain_ids: Vec<String> = config.llm_chain().into_iter().map(|link| link.id).collect();
        assert_eq!(chain_ids, vec![PRIMARY_LLM_ENTRY_ID, "backup-a"]);

        let error = validate_and_normalize(&mut config).unwrap_err();
        assert!(error.contains("backup-half"));
        assert!(error.contains("模型名称不能为空"));
    }

    #[test]
    fn fallback_ids_must_be_unique_safe_and_not_reserved() {
        let mut config = default_app_config();

        config.llm_fallbacks = vec![
            fallback_entry("backup-a", "qwen-max"),
            fallback_entry("backup-a", "gpt-4o-mini"),
        ];
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("标识重复"));

        config.llm_fallbacks = vec![fallback_entry(PRIMARY_LLM_ENTRY_ID, "qwen-max")];
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("保留标识"));

        config.llm_fallbacks = vec![fallback_entry("backup a/b", "qwen-max")];
        assert!(validate_and_normalize(&mut config)
            .unwrap_err()
            .contains("标识无效"));
    }

    #[test]
    fn fallback_urls_are_trimmed_like_the_primary_service() {
        let mut config = default_app_config();
        let mut entry = fallback_entry("backup-a", "  qwen-max  ");
        entry.base_url = "  https://llm.example.test/v1///  ".to_string();
        entry.label = Some("   ".to_string());
        config.llm_fallbacks = vec![entry];

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(
            config.llm_fallbacks[0].base_url,
            "https://llm.example.test/v1"
        );
        assert_eq!(config.llm_fallbacks[0].model, "qwen-max");
        assert_eq!(config.llm_fallbacks[0].label, None);
    }

    #[test]
    fn parse_resume_pdf_rejects_non_pdf_file() {
        let result = parse_resume_pdf_inner("/tmp/resume.txt");
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "请选择 PDF 格式的简历文件");
    }

    #[test]
    fn parse_resume_pdf_rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let pdf_path = dir.path().join("huge.pdf");
        let file = fs::File::create(&pdf_path).unwrap();
        file.set_len(MAX_RESUME_PDF_BYTES + 1).unwrap();
        drop(file);

        let result = parse_resume_pdf_inner(&pdf_path.to_string_lossy());
        assert!(result.is_err());
        assert!(
            result.as_ref().unwrap_err().contains("超过限制"),
            "unexpected error: {result:?}"
        );

        let small_path = dir.path().join("custom_limit.pdf");
        fs::write(&small_path, vec![b'x'; 2_048]).unwrap();
        let custom_err =
            parse_resume_pdf_inner_with_limit(&small_path.to_string_lossy(), 1_024).unwrap_err();
        assert!(custom_err.contains("超过限制"));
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
    fn resolve_job_profile_preserves_global_company_blacklist() {
        let mut config = default_app_config();
        config.global_company_blacklist = vec!["某外包".to_string(), "BlacklistCorp".to_string()];
        let mut second = config.job_profiles[0].clone();
        second.id = "go-backend".to_string();
        second.name = "Go 后端".to_string();
        config.job_profiles.push(second);

        let resolved = resolve_job_profile(&config, Some("go-backend")).unwrap();
        assert_eq!(
            resolved.config.global_company_blacklist,
            vec!["某外包".to_string(), "BlacklistCorp".to_string()]
        );
    }

    #[test]
    fn v040_dedup_cooldown_and_llm_budget_fields_deserialize_with_defaults_and_roundtrip() {
        let legacy_yaml = r#"
schema_version: 3
llm_config:
  provider: deepseek
  base_url: https://api.deepseek.com
  model: deepseek-chat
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
        let parsed = parse_config_content(legacy_yaml).expect("旧配置缺 v0.4.0 新字段应正常反序列化");
        assert_eq!(parsed.job_filter_config.company_cooldown_days, 0);
        assert_eq!(parsed.job_filter_config.rejected_company_cooldown_days, 0);
        assert!(parsed.job_filter_config.enable_cross_platform_dedup);
        assert_eq!(parsed.job_filter_config.semantic_match_threshold, 75);
        let llm = parsed.llm_config.as_ref().expect("llm_config 存在");
        assert_eq!(llm.daily_budget_cny, None);
        assert!(llm.model_pricing.is_empty());

        let mut updated = parsed;
        updated.job_profiles[0].job_filter_config.company_cooldown_days = 7;
        updated.job_profiles[0].job_filter_config.rejected_company_cooldown_days = 30;
        updated.job_profiles[0].job_filter_config.enable_cross_platform_dedup = false;
        updated.job_profiles[0].job_filter_config.semantic_match_threshold = 120;
        let llm_mut = updated.llm_config.as_mut().unwrap();
        llm_mut.daily_budget_cny = Some(12.5);
        llm_mut.model_pricing = vec![
            ModelPricingRule {
                model_pattern: " deepseek-chat ".to_string(),
                input_per_million_cny: 2.0,
                output_per_million_cny: 8.0,
            },
            ModelPricingRule {
                model_pattern: "   ".to_string(),
                input_per_million_cny: 1.0,
                output_per_million_cny: 1.0,
            },
        ];

        validate_and_normalize(&mut updated).unwrap();
        assert_eq!(updated.job_filter_config.semantic_match_threshold, 100);
        let yaml = serde_yaml::to_string(&updated).unwrap();
        let roundtripped = parse_config_content(&yaml).unwrap();
        assert_eq!(roundtripped, updated);
        let rt_llm = roundtripped.llm_config.unwrap();
        assert_eq!(rt_llm.daily_budget_cny, Some(12.5));
        assert_eq!(rt_llm.model_pricing.len(), 1);
        assert_eq!(rt_llm.model_pricing[0].model_pattern, "deepseek-chat");
        assert_eq!(rt_llm.model_pricing[0].input_per_million_cny, 2.0);
        assert_eq!(rt_llm.model_pricing[0].output_per_million_cny, 8.0);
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
    fn notification_config_clamps_reminder_minutes_and_normalizes_digest_time() {
        let mut config = default_app_config();
        config.notification_config.webhook_url = "  https://example.com/hook  ".to_string();
        config.notification_config.interview_reminder_minutes = 1;
        config.notification_config.daily_digest_time = " 9:30 ".to_string();

        validate_and_normalize(&mut config).unwrap();
        assert_eq!(config.notification_config.webhook_url, "https://example.com/hook");
        assert_eq!(
            config.notification_config.interview_reminder_minutes,
            MIN_INTERVIEW_REMINDER_MINUTES
        );
        assert_eq!(config.notification_config.daily_digest_time, "09:30");

        config.notification_config.interview_reminder_minutes = 999;
        config.notification_config.daily_digest_time = "20：05".to_string();
        validate_and_normalize(&mut config).unwrap();
        assert_eq!(
            config.notification_config.interview_reminder_minutes,
            MAX_INTERVIEW_REMINDER_MINUTES
        );
        assert_eq!(config.notification_config.daily_digest_time, "20:05");

        for invalid in ["", "24:00", "12:60", "9:5", "21:00:00", "not-a-time"] {
            config.notification_config.daily_digest_time = invalid.to_string();
            validate_and_normalize(&mut config).unwrap();
            assert_eq!(
                config.notification_config.daily_digest_time,
                DEFAULT_DAILY_DIGEST_TIME,
                "invalid time `{invalid}` should fall back to 21:00"
            );
        }
    }

    #[test]
    fn read_config_file_rejects_missing_and_malformed_yaml_without_touching_existing_file() {
        // T2-CF20-05
        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("does_not_exist.yaml");
        let missing_err = read_config_file(&missing_path).unwrap_err();
        assert_eq!(missing_err.code, crate::error::AppErrorCode::Storage);

        let existing_path = dir.path().join("config.yaml");
        let valid_yaml = serde_yaml::to_string(&default_app_config()).unwrap();
        fs::write(&existing_path, &valid_yaml).unwrap();

        let malformed_path = dir.path().join("malformed.yaml");
        fs::write(&malformed_path, "llm_config: [:::").unwrap();
        let parse_err = read_config_file(&malformed_path).unwrap_err();
        assert_eq!(parse_err.code, crate::error::AppErrorCode::Configuration);

        assert!(parse_config_content("llm_config: [:::").is_err());
        assert_eq!(fs::read_to_string(&existing_path).unwrap(), valid_yaml);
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
    fn normalizes_outsourcing_keywords_and_attachment_routing_rules_across_profiles() {
        let mut config = default_app_config();
        config.job_profiles[0].job_filter_config.exclude_outsourcing_jobs = true;
        config.job_profiles[0].job_filter_config.outsourcing_keywords = vec![
            "  ".to_string(),
            " 软通 ".to_string(),
            "OD".to_string(),
            "od".to_string(),
            "某外协".to_string(),
            "软通".to_string(),
        ];
        config.job_profiles[0].resume_config.attachment_routing_rules = vec![
            ResumeRoutingRule {
                id: "   ".to_string(),
                name: "  后端路由 ".to_string(),
                enabled: true,
                keywords: vec![
                    " ".to_string(),
                    "Rust".to_string(),
                    "rust".to_string(),
                    " Go ".to_string(),
                ],
                match_target: ResumeRoutingTarget::Title,
                platform: Some("  BOSS ".to_string()),
                target_resume_name: "  Rust后端.pdf ".to_string(),
            },
            ResumeRoutingRule {
                id: "route-1".to_string(),
                name: "全平台兜底".to_string(),
                enabled: true,
                keywords: vec!["AI".to_string()],
                match_target: ResumeRoutingTarget::All,
                platform: Some("ALL".to_string()),
                target_resume_name: "AI简历.pdf".to_string(),
            },
            ResumeRoutingRule {
                id: "".to_string(),
                name: "51job 专项".to_string(),
                enabled: true,
                keywords: vec!["Java".to_string()],
                match_target: ResumeRoutingTarget::Jd,
                platform: Some("  51JOB ".to_string()),
                target_resume_name: "Java.pdf".to_string(),
            },
            ResumeRoutingRule {
                id: "empty-plat".to_string(),
                name: "空平台".to_string(),
                enabled: false,
                keywords: vec!["Python".to_string()],
                match_target: ResumeRoutingTarget::Jd,
                platform: Some("   ".to_string()),
                target_resume_name: "Python.pdf".to_string(),
            },
        ];

        validate_and_normalize(&mut config).unwrap();

        assert_eq!(
            config.job_filter_config.outsourcing_keywords,
            vec!["软通", "OD", "某外协"]
        );
        assert_eq!(
            config.job_profiles[0].job_filter_config.outsourcing_keywords,
            vec!["软通", "OD", "某外协"]
        );

        let rules = &config.resume_config.attachment_routing_rules;
        assert_eq!(rules.len(), 4);
        // Existing "route-1" is preserved, so blank IDs auto-fill deterministically without collision
        assert_eq!(rules[0].id, "route-2");
        assert_eq!(rules[0].name, "后端路由");
        assert_eq!(rules[0].keywords, vec!["Rust", "Go"]);
        assert_eq!(rules[0].platform.as_deref(), Some("boss"));
        assert_eq!(rules[0].target_resume_name, "Rust后端.pdf");

        assert_eq!(rules[1].id, "route-1");
        assert_eq!(rules[1].platform, None);

        assert_eq!(rules[2].id, "route-3");
        assert_eq!(rules[2].platform.as_deref(), Some("51job"));

        assert_eq!(rules[3].id, "empty-plat");
        assert_eq!(rules[3].platform, None);

        // Partial JSON/YAML draft with omitted id & optional fields still deserializes cleanly
        let draft: ResumeRoutingRule =
            serde_json::from_str(r#"{"target_resume_name":"Rust.pdf"}"#).unwrap();
        assert_eq!(draft.id, "");
        assert!(draft.enabled);
        assert_eq!(draft.match_target, ResumeRoutingTarget::All);
        assert_eq!(draft.target_resume_name, "Rust.pdf");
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

    static CONFIG_CACHE_TEST_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn config_cache_hits_on_matching_stamp_invalidates_on_change_and_isolates_paths() {
        let _guard = CONFIG_CACHE_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let path_a = dir_a.path().join("app_config.yaml");
        let path_b = dir_b.path().join("app_config.yaml");

        let mut cfg_a = default_app_config();
        cfg_a.global_company_blacklist = vec!["甲公司".to_string()];
        let mut cfg_b = default_app_config();
        cfg_b.global_company_blacklist = vec!["乙公司".to_string()];

        export_app_config_inner(path_a.to_str().unwrap(), cfg_a).unwrap();
        export_app_config_inner(path_b.to_str().unwrap(), cfg_b).unwrap();
        invalidate_config_cache();

        let mut disk_reads = 0usize;
        let first = load_cached_or_read_config_with(&path_a, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 1);
        assert_eq!(first.global_company_blacklist, vec!["甲公司"]);

        // Second read on same unchanged file must hit memory cache without touching disk parser
        let second = load_cached_or_read_config_with(&path_a, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 1);
        assert_eq!(second.global_company_blacklist, vec!["甲公司"]);

        // Reading a different temp path must NOT return path_a's cached config
        let other = load_cached_or_read_config_with(&path_b, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 2);
        assert_eq!(other.global_company_blacklist, vec!["乙公司"]);

        // External write changing file length invalidates cache immediately
        let mut updated_b = other.clone();
        updated_b.global_company_blacklist.push("丙公司长名称".to_string());
        let yaml = serde_yaml::to_string(&updated_b).unwrap();
        fs::write(&path_b, yaml).unwrap();
        let reloaded = load_cached_or_read_config_with(&path_b, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 3);
        assert_eq!(
            reloaded.global_company_blacklist,
            vec!["乙公司", "丙公司长名称"]
        );
    }

    #[test]
    fn update_app_config_serializes_concurrent_read_modify_writes_without_lost_updates() {
        let _guard = CONFIG_CACHE_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app_config.yaml");
        export_app_config_inner(path.to_str().unwrap(), default_app_config()).unwrap();
        invalidate_config_cache();

        let workers = 8usize;
        let mut handles = Vec::with_capacity(workers);
        for idx in 0..workers {
            let worker_path = path.clone();
            handles.push(std::thread::spawn(move || {
                update_app_config_at_path(&worker_path, |cfg| {
                    cfg.global_company_blacklist.push(format!("并发公司-{idx}"));
                    Ok(())
                })
                .unwrap();
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let final_cfg = read_config_file(&path).unwrap();
        assert_eq!(final_cfg.global_company_blacklist.len(), workers);
        for idx in 0..workers {
            assert!(
                final_cfg
                    .global_company_blacklist
                    .contains(&format!("并发公司-{idx}")),
                "missing concurrent update {idx}"
            );
        }
    }

    #[test]
    fn export_and_import_config_enforce_path_extension_traversal_and_size_limits() {
        use crate::error::AppErrorCode;

        let dir = tempfile::tempdir().unwrap();
        let cfg = default_app_config();

        // Reject traversal, empty, null byte, and non-yaml extensions
        for bad_path in [
            "",
            "   ",
            "bad\0.yaml",
            "../escape.yaml",
            "/tmp/../escape.yml",
            dir.path().join("config.txt").to_str().unwrap(),
            dir.path().join("config.json").to_str().unwrap(),
            dir.path().join("no_ext").to_str().unwrap(),
        ] {
            let err = export_app_config_inner(bad_path, cfg.clone()).unwrap_err();
            assert_eq!(
                err.code,
                AppErrorCode::Validation,
                "expected validation error for export path `{bad_path}`"
            );
        }

        // Accept .yaml and .yml (case-insensitive)
        let yaml_path = dir.path().join("exported.YAML");
        let yml_path = dir.path().join("exported.yml");
        export_app_config_inner(yaml_path.to_str().unwrap(), cfg.clone()).unwrap();
        export_app_config_inner(yml_path.to_str().unwrap(), cfg).unwrap();
        assert!(yaml_path.exists());
        assert!(yml_path.exists());

        // Reject > 4 MB config file cleanly before parsing
        let huge_yaml = dir.path().join("huge.yaml");
        let file = fs::File::create(&huge_yaml).unwrap();
        file.set_len(MAX_CONFIG_FILE_BYTES + 1).unwrap();
        drop(file);
        let size_err = read_config_file_with_limit(&huge_yaml, MAX_CONFIG_FILE_BYTES).unwrap_err();
        assert_eq!(size_err.code, AppErrorCode::Validation);
        assert!(size_err.message.contains("超过限制"));
    }
}
