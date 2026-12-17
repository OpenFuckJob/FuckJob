use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use super::{
    migration::{
        normalize_analysis_config, normalize_job_filter_config, normalize_loaded_config,
        normalize_resume_config, validate_greet_template,
    },
    schema::{
        AnalysisConfig, AppRuntimeConfig, GreetConfig, JobFilterConfig, PlatformFilterConfig,
        ReplayConfig, ResumeConfig, DEFAULT_JOB_PROFILE_ID, DEFAULT_JOB_PROFILE_NAME,
    },
};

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
    pub(super) fn from_runtime_mirror(id: &str, name: &str, config: &AppRuntimeConfig) -> Self {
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

impl AppRuntimeConfig {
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

pub(super) fn normalize_job_profiles(config: &mut AppRuntimeConfig) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        default_app_config, parse_config_content, validate_and_normalize, GreetVariant,
    };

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
}
