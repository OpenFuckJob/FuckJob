use serde::Deserialize;
use std::{collections::HashSet, fs, path::Path};
use tauri::Manager;

use crate::{error::AppError, storage::migration::resolve_browser_profile};

use super::{
    profile::{normalize_job_profiles, JobProfile},
    schema::{
        default_app_config, service_is_usable, AnalysisConfig, AppRuntimeConfig, GreetConfig,
        GreetResource, JobFilterConfig, LlmConfig, LlmProviderEntry, LlmProviderPreset,
        LlmRetryConfig, ModelPricingRule, NotificationConfig, ReplayResourceType, ResumeConfig,
        CURRENT_SCHEMA_VERSION, DEFAULT_DAILY_DIGEST_TIME, DEFAULT_JOB_PROFILE_ID,
        DEFAULT_JOB_PROFILE_NAME, MAX_ANALYSIS_PER_TASK, MAX_GREETS_PER_DAY,
        MAX_INTERVIEW_REMINDER_MINUTES, MAX_LLM_REQUEST_TIMEOUT_SECONDS,
        MAX_NETWORK_RETRY_ATTEMPTS, MAX_PARALLEL_TASKS, MAX_RETRY_BASE_DELAY_MS,
        MAX_SEMANTIC_MATCH_THRESHOLD, MIN_HIGH_MATCH_SCORE, MIN_INTERVIEW_REMINDER_MINUTES,
        MIN_LLM_REQUEST_TIMEOUT_SECONDS, MIN_PARALLEL_TASKS, MIN_RETRY_BASE_DELAY_MS,
        MIN_SEMANTIC_MATCH_THRESHOLD, PRIMARY_LLM_ENTRY_ID,
    },
};

const DEFAULT_CONFIG_YAML: &str = include_str!("../resource/app_config.yaml");

pub(crate) fn load_default_config_from_yaml() -> AppRuntimeConfig {
    parse_config_content(DEFAULT_CONFIG_YAML).unwrap_or_else(|_| default_app_config())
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

pub(super) fn is_invalid_user_data_dir(value: &str) -> bool {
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
    } else if normalized.contains("trustedrouter") {
        LlmProviderPreset::TrustedRouter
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

pub(super) fn load_repairs_can_be_persisted(config: &AppRuntimeConfig) -> bool {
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

pub(super) fn validate_greet_template(greet: &GreetConfig) -> Result<(), String> {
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

pub(super) fn normalize_analysis_config(analysis: &mut AnalysisConfig) {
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

pub(super) fn normalize_job_filter_config(filter: &mut JobFilterConfig) {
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

pub(super) fn normalize_resume_config(resume: &mut ResumeConfig) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::{
        default_delivery_windows, default_job_filter_config, default_replay_config,
        AnalysisTrigger, BossRecruiterActiveThreshold, DeliveryWindow, GreetVariant,
        HumanizeIntensity, NotificationProvider, ResumeRoutingRule, ResumeRoutingTarget,
        DEFAULT_HIGH_MATCH_SCORE,
    };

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
        config.notification_config.webhook_url =
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=test".to_string();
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

    /// 整段缺失时不能让整份配置反序列化失败——那等于用户直接进不去应用。
    /// 逐字段搬运的老写法天生容错，换成整体反序列化后这个性质要靠
    /// `#[serde(default = ...)]` 显式保住，所以专门测一条
    #[test]
    fn a_config_file_missing_whole_sections_still_loads_with_defaults() {
        let parsed = parse_config_content("schema_version: 3\nonboarding_completed: true\n")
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
            DeliveryWindow {
                start_minute: 9 * 60,
                end_minute: 12 * 60,
            },
            DeliveryWindow {
                start_minute: 14 * 60,
                end_minute: 18 * 60,
            },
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
    fn legacy_trustedrouter_url_maps_to_its_preset() {
        assert_eq!(
            infer_legacy_provider("https://api.trustedrouter.com/v1"),
            LlmProviderPreset::TrustedRouter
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
        let parsed = parse_config_content(legacy_yaml)
            .expect("旧配置缺 v0.4.0 新字段应正常反序列化");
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
    fn notification_config_clamps_reminder_minutes_and_normalizes_digest_time() {
        let mut config = default_app_config();
        config.notification_config.webhook_url = "  https://example.com/hook  ".to_string();
        config.notification_config.interview_reminder_minutes = 1;
        config.notification_config.daily_digest_time = " 9:30 ".to_string();

        validate_and_normalize(&mut config).unwrap();
        assert_eq!(
            config.notification_config.webhook_url,
            "https://example.com/hook"
        );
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
}
