use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{
    agent,
    agent::tasks::GreetTask,
    config::{
        AppRuntimeConfig, GreetConfig, GreetResource, GreetVariant, ReplayResourceType,
        ReplyResource,
    },
    logger,
    rpa::common::RpaJob,
    rpa::conversation::{self, GreetAction, SendVerdict},
};

static GREET_VARIANT_RR_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn variant_has_prompt(variant: &GreetVariant) -> bool {
    variant
        .reply_prompt
        .as_deref()
        .is_some_and(|prompt| !prompt.trim().is_empty())
}

fn variant_has_template(variant: &GreetVariant) -> bool {
    variant
        .template_text
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty())
}

fn eligible_greet_variants_for(config: &GreetConfig, llm_active: bool) -> Vec<&GreetVariant> {
    if llm_active && config.enable_llm && config.has_enabled_llm_resource() {
        let llm_variants: Vec<&GreetVariant> = config
            .variants
            .iter()
            .filter(|variant| variant.enabled && variant_has_prompt(variant))
            .collect();
        if !llm_variants.is_empty() {
            return llm_variants;
        }
    }
    config
        .variants
        .iter()
        .filter(|variant| variant.enabled && variant_has_template(variant))
        .collect()
}

fn eligible_greet_variants(config: &GreetConfig) -> Vec<&GreetVariant> {
    eligible_greet_variants_for(config, true)
}

/// 确定性下标版本：从启用且含有效内容的变体中按轮询下标选取一条，便于单测验证。
pub fn pick_greet_variant_at(config: &GreetConfig, index: usize) -> Option<GreetVariant> {
    let eligible = eligible_greet_variants(config);
    if eligible.is_empty() {
        return None;
    }
    Some(eligible[index % eligible.len()].clone())
}

/// 进程内原子轮询选取一条启用中的打招呼 A/B 变体；无可用变体时返回 `None` 并沿用基础配置。
pub fn pick_greet_variant(config: &GreetConfig) -> Option<GreetVariant> {
    let eligible = eligible_greet_variants(config);
    if eligible.is_empty() {
        return None;
    }
    let index = GREET_VARIANT_RR_COUNTER.fetch_add(1, Ordering::Relaxed);
    Some(eligible[index % eligible.len()].clone())
}

/// 结合运行时模型可用性选取 A/B 变体；无可用变体时不推进轮询计数器，避免污染未使用变体。
pub fn pick_greet_variant_for_runtime(config: &AppRuntimeConfig) -> Option<GreetVariant> {
    let eligible = eligible_greet_variants_for(&config.greet_config, config.llm_active());
    if eligible.is_empty() {
        return None;
    }
    let index = GREET_VARIANT_RR_COUNTER.fetch_add(1, Ordering::Relaxed);
    Some(eligible[index % eligible.len()].clone())
}

/// 归因落库使用的变体展示名（优先 `name`，为空时回退 `id`）。
pub fn variant_display_name(variant: &GreetVariant) -> Option<String> {
    let name = variant.name.trim();
    if !name.is_empty() {
        return Some(name.to_string());
    }
    let id = variant.id.trim();
    if !id.is_empty() {
        return Some(id.to_string());
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppliedVariantMode {
    LlmPrompt,
    StaticTemplate,
    None,
}

/// 判断给定变体在当前基础配置下将如何生效。
pub fn applied_variant_mode(base: &GreetConfig, variant: &GreetVariant) -> AppliedVariantMode {
    if base.enable_llm && base.has_enabled_llm_resource() && variant_has_prompt(variant) {
        AppliedVariantMode::LlmPrompt
    } else if variant_has_template(variant) {
        AppliedVariantMode::StaticTemplate
    } else {
        AppliedVariantMode::None
    }
}

/// 仅当选中的变体真正产出了本次实际发送列表中的消息时，才返回归因名称；
/// 若 LLM 生成失败降级为固定兜底文本或变体未实际生效，则返回 `None` 避免污染 A/B 转化归因。
pub fn resolve_sent_variant_name(
    base: &GreetConfig,
    picked: Option<&GreetVariant>,
    sent_resources: &[ReplyResource],
) -> Option<String> {
    let variant = picked?;
    let produced = match applied_variant_mode(base, variant) {
        AppliedVariantMode::LlmPrompt => sent_resources.iter().any(|res| {
            res.resource_type == ReplayResourceType::LLM && !res.content.trim().is_empty()
        }),
        AppliedVariantMode::StaticTemplate => sent_resources.iter().any(|res| {
            res.resource_type == ReplayResourceType::Text && !res.content.trim().is_empty()
        }),
        AppliedVariantMode::None => false,
    };
    produced.then(|| variant_display_name(variant)).flatten()
}

/// 仅对单次打招呼临时套用选中的 A/B 变体，不修改原始配置。
pub fn apply_greet_variant(
    config: &AppRuntimeConfig,
    variant: &GreetVariant,
) -> AppRuntimeConfig {
    let mut effective = config.clone();
    match applied_variant_mode(&effective.greet_config, variant) {
        AppliedVariantMode::LlmPrompt => {
            effective.greet_config.reply_prompt = variant
                .reply_prompt
                .as_deref()
                .map(|prompt| prompt.trim().to_string());
        }
        AppliedVariantMode::StaticTemplate => {
            if let Some(template_text) = variant
                .template_text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                // 若当前原本处于 LLM 模式但回退到了静态模板变体，单次关闭 LLM 防止再走默认提示词
                effective.greet_config.enable_llm = false;
                if let Some(slot) = effective
                    .greet_config
                    .default_template
                    .iter_mut()
                    .find(|resource| {
                        resource.enabled && resource.resource_type == ReplayResourceType::Text
                    })
                {
                    slot.content = template_text.to_string();
                } else {
                    effective.greet_config.default_template.insert(
                        0,
                        GreetResource::new(ReplayResourceType::Text, template_text.to_string()),
                    );
                }
            }
        }
        AppliedVariantMode::None => {}
    }
    effective
}

/// 把配置的显式发送序列转换为最终资源列表。
///
/// 禁用项和空内容不会发送。LLM 那一条**生成失败**时只跳过它、不影响后续固定内容——
/// 那属于服务不可用，固定的自我介绍照发是合理的。
/// 但模型判断「不该投」是另一回事，那要整轮取消，由调用方在这之前拦掉。
// 可见性放开到 crate：测试模式要把打招呼链路拆成「决策 / 组装 / 体检」三步单独展示，
// 只有复用这一个函数，调试页看到的序列才和真实运行完全一致
pub(crate) fn compose_greet_resources(
    greet: &GreetConfig,
    generated: Option<String>,
) -> Vec<ReplyResource> {
    let generated = generated.filter(|text| !text.trim().is_empty());

    greet
        .default_template
        .iter()
        .filter(|resource| resource.enabled)
        .filter_map(|resource| {
            let content = if resource.resource_type == ReplayResourceType::LLM {
                generated.clone()?
            } else {
                resource.content.clone()
            };
            (!content.trim().is_empty()).then_some(ReplyResource {
                resource_type: resource.resource_type.clone(),
                content,
            })
        })
        .collect()
}

/// 组装一个岗位的打招呼发送序列。
///
/// 返回 [`SendVerdict::Hold`] 表示这个岗位整轮都不该发——可能是模型判断不该投，
/// 也可能是内容没通过发送前体检。调用方必须尊重它：不能"至少把固定内容发出去"。
pub async fn build_greet_resources(
    config: &AppRuntimeConfig,
    job: &RpaJob,
) -> Result<SendVerdict, anyhow::Error> {
    let mut generated = None;

    if config.greet_config.llm_resource_ready() {
        match agent::run(&GreetTask::new(config, job), config).await {
            Ok(outcome) => {
                let decision = outcome.output;
                if decision.action == GreetAction::Skip {
                    // 模型有正规渠道说「不该投」，这条路径存在的意义就是让这个结论
                    // 变成一个动作，而不是被写进正文发给对方
                    return Ok(SendVerdict::Hold(format!(
                        "模型判断该岗位不适合投递（把握 {} 分）：{}",
                        decision.confidence, decision.reason
                    )));
                }
                generated = Some(decision.greeting);
            }
            // 生成失败属于服务不可用，不代表这个岗位不该投，固定内容仍然可以发
            Err(error) => {
                logger::warning(format!("LLM 打招呼生成失败，已跳过该条: {}", error))?;
            }
        }
    }

    let resources = compose_greet_resources(&config.greet_config, generated);
    if resources.is_empty() {
        return Err(anyhow::anyhow!(
            "打招呼发送序列没有可发送内容，请至少启用并配置一条有效内容"
        ));
    }

    // 和自动回复共用同一道门：任何一条不合格就整轮不发
    Ok(conversation::vet_outbound(
        resources,
        config.replay_config.max_reply_chars,
        conversation::OutboundKind::Greeting,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GreetResource;

    fn resource(resource_type: ReplayResourceType, content: &str, enabled: bool) -> GreetResource {
        GreetResource {
            enabled,
            resource_type,
            content: content.to_string(),
        }
    }

    fn greet(resources: Vec<GreetResource>) -> GreetConfig {
        GreetConfig {
            enable_llm: true,
            reply_prompt: Some("生成打招呼内容".to_string()),
            default_template: resources,
            variants: Vec::new(),
        }
    }

    #[test]
    fn explicit_sequence_keeps_enabled_items_in_order() {
        let greet = greet(vec![
            resource(ReplayResourceType::Text, "第一条", true),
            resource(ReplayResourceType::LLM, "", true),
            resource(ReplayResourceType::Text, "第三条", true),
        ]);

        let resources = compose_greet_resources(&greet, Some("模型内容".to_string()));

        assert_eq!(resources.len(), 3);
        assert_eq!(resources[0].content, "第一条");
        assert_eq!(resources[1].content, "模型内容");
        assert_eq!(resources[2].content, "第三条");
    }

    #[test]
    fn disabled_and_blank_items_are_not_sent() {
        let greet = greet(vec![
            resource(ReplayResourceType::Text, "停用内容", false),
            resource(ReplayResourceType::LLM, "", false),
            resource(ReplayResourceType::Text, "   ", true),
            resource(ReplayResourceType::Text, "有效内容", true),
        ]);

        assert!(!greet.llm_resource_ready());
        assert_eq!(compose_greet_resources(&greet, None).len(), 1);
        assert_eq!(compose_greet_resources(&greet, None)[0].content, "有效内容");
    }

    /// 模型服务挂掉不代表这个岗位不该投，固定的自我介绍照发
    #[test]
    fn llm_failure_skips_only_llm_item() {
        let greet = greet(vec![
            resource(ReplayResourceType::Text, "开场", true),
            resource(ReplayResourceType::LLM, "", true),
            resource(ReplayResourceType::Text, "兜底", true),
        ]);

        let resources = compose_greet_resources(&greet, None);

        assert_eq!(resources.len(), 2);
        assert_eq!(resources[0].content, "开场");
        assert_eq!(resources[1].content, "兜底");
    }

    #[test]
    fn llm_is_not_implicitly_inserted_without_a_slot() {
        let greet = greet(vec![resource(ReplayResourceType::Text, "固定内容", true)]);

        assert!(!greet.llm_resource_ready());
        let resources = compose_greet_resources(&greet, Some("不应发送".to_string()));
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].content, "固定内容");
    }

    /// 实测事故：模型把婉拒写进开场白，那条被发了出去，
    /// 紧跟着的简历图片也照发。整轮必须一起取消
    #[test]
    fn a_declining_greeting_holds_the_whole_sequence_including_the_image() {
        let resources = vec![
            ReplyResource {
                resource_type: ReplayResourceType::LLM,
                content: "您好，注意到您是猎头顾问，我暂时不考虑猎头渠道，感谢理解。".to_string(),
            },
            ReplyResource {
                resource_type: ReplayResourceType::Image,
                content: "C:/resume.png".to_string(),
            },
        ];

        match conversation::vet_outbound(resources, 200, conversation::OutboundKind::Greeting) {
            SendVerdict::Hold(reason) => assert!(reason.contains("不考虑")),
            other => panic!("必须整轮拦下，实际：{other:?}"),
        }
    }

    fn make_variant(
        id: &str,
        name: &str,
        enabled: bool,
        reply_prompt: Option<&str>,
        template_text: Option<&str>,
    ) -> GreetVariant {
        GreetVariant {
            id: id.to_string(),
            name: name.to_string(),
            enabled,
            reply_prompt: reply_prompt.map(str::to_string),
            template_text: template_text.map(str::to_string),
        }
    }

    #[test]
    fn pick_greet_variant_cycles_enabled_variants_and_skips_disabled_or_blank() {
        let mut config = greet(vec![resource(ReplayResourceType::LLM, "", true)]);
        config.variants = vec![
            make_variant("v1", "成果导向", true, Some("突出量化成果"), None),
            make_variant("v2", "已停用", false, Some("不应命中"), None),
            make_variant("v3", "空白提示词", true, Some("   "), None),
            make_variant("v4", "技术亮点", true, Some("突出架构深度"), None),
        ];

        assert_eq!(
            pick_greet_variant_at(&config, 0).map(|v| v.id),
            Some("v1".to_string())
        );
        assert_eq!(
            pick_greet_variant_at(&config, 1).map(|v| v.id),
            Some("v4".to_string())
        );
        assert_eq!(
            pick_greet_variant_at(&config, 2).map(|v| v.id),
            Some("v1".to_string())
        );
        assert_eq!(
            pick_greet_variant_at(&config, 3).map(|v| v.id),
            Some("v4".to_string())
        );

        // 原子轮询也应交替命中两个可用变体
        let first = pick_greet_variant(&config).unwrap().id;
        let second = pick_greet_variant(&config).unwrap().id;
        assert_ne!(first, second);
        assert!(matches!(first.as_str(), "v1" | "v4"));
        assert!(matches!(second.as_str(), "v1" | "v4"));
    }

    #[test]
    fn pick_greet_variant_supports_static_mode_llm_fallback_and_base_config_fallback() {
        // 空变体或全部停用时返回 None（完全回退基础配置）
        let empty = greet(vec![resource(ReplayResourceType::Text, "基础话术", true)]);
        assert!(pick_greet_variant_at(&empty, 0).is_none());
        assert!(pick_greet_variant(&empty).is_none());

        let mut all_disabled = empty.clone();
        all_disabled.variants = vec![make_variant("v1", "停用", false, Some("prompt"), Some("text"))];
        assert!(pick_greet_variant_at(&all_disabled, 0).is_none());

        // 静态模式下只选取带 template_text 的启用变体
        let static_cfg = GreetConfig {
            enable_llm: false,
            reply_prompt: Some("忽略的 prompt".to_string()),
            default_template: vec![resource(ReplayResourceType::Text, "默认模板", true)],
            variants: vec![
                make_variant("v-llm-only", "仅Prompt", true, Some("仅 LLM"), None),
                make_variant("v-a", "直接版", true, None, Some("您好，我有5年Rust经验")),
                make_variant("v-b", "项目版", true, None, Some("您好，我主导过核心分布式系统")),
            ],
        };
        assert_eq!(
            pick_greet_variant_at(&static_cfg, 0).map(|v| v.name),
            Some("直接版".to_string())
        );
        assert_eq!(
            pick_greet_variant_at(&static_cfg, 1).map(|v| v.name),
            Some("项目版".to_string())
        );

        // LLM 模式但没有任何变体提供 reply_prompt 时，可回退到带 template_text 的启用变体
        let fallback_cfg = GreetConfig {
            enable_llm: true,
            reply_prompt: Some("基础 prompt".to_string()),
            default_template: vec![resource(ReplayResourceType::LLM, "", true)],
            variants: vec![make_variant("v-fallback", "静态兜底", true, None, Some("固定开场白"))],
        };
        assert_eq!(
            pick_greet_variant_at(&fallback_cfg, 0).map(|v| v.id),
            Some("v-fallback".to_string())
        );
    }

    #[test]
    fn apply_greet_variant_overrides_prompt_or_template_without_mutating_base_config() {
        let mut base = crate::config::default_app_config();
        base.greet_config.enable_llm = true;
        base.greet_config.reply_prompt = Some("基础提示词".to_string());
        base.greet_config.default_template = vec![
            resource(ReplayResourceType::LLM, "", true),
            resource(ReplayResourceType::Image, "resume.png", true),
        ];

        let llm_variant = make_variant("v1", "成果导向", true, Some("突出核心指标"), None);
        let applied_llm = apply_greet_variant(&base, &llm_variant);
        assert_eq!(
            applied_llm.greet_config.reply_prompt.as_deref(),
            Some("突出核心指标")
        );
        assert!(applied_llm.greet_config.enable_llm);
        assert_eq!(base.greet_config.reply_prompt.as_deref(), Some("基础提示词"));

        // 静态模式替换首条启用的文本资源，保留后续图片资源
        let mut static_base = crate::config::default_app_config();
        static_base.greet_config.enable_llm = false;
        static_base.greet_config.default_template = vec![
            resource(ReplayResourceType::Text, "旧文本", true),
            resource(ReplayResourceType::Image, "resume.png", true),
        ];
        let static_variant = make_variant("v2", "简洁版", true, None, Some("新变体开场白"));
        let applied_static = apply_greet_variant(&static_base, &static_variant);
        let composed = compose_greet_resources(&applied_static.greet_config, None);
        assert_eq!(composed.len(), 2);
        assert_eq!(composed[0].content, "新变体开场白");
        assert_eq!(composed[1].content, "resume.png");

        // 静态模式且 default_template 为空时，自动插入变体文本
        let mut empty_static_base = crate::config::default_app_config();
        empty_static_base.greet_config.enable_llm = false;
        empty_static_base.greet_config.default_template.clear();
        let applied_empty = apply_greet_variant(&empty_static_base, &static_variant);
        let composed_empty = compose_greet_resources(&applied_empty.greet_config, None);
        assert_eq!(composed_empty.len(), 1);
        assert_eq!(composed_empty[0].content, "新变体开场白");
    }

    #[test]
    fn llm_prompt_variants_require_enabled_llm_slot_and_only_attribute_when_actually_sent() {
        // enable_llm=true BUT no enabled LLM slot in default_template -> prompt-only variant must NOT be picked!
        let mut no_slot = greet(vec![resource(ReplayResourceType::Text, "固定文案", true)]);
        no_slot.variants = vec![make_variant("v-llm", "成果导向", true, Some("突出成果"), None)];
        assert!(pick_greet_variant_at(&no_slot, 0).is_none());
        let counter_before = GREET_VARIANT_RR_COUNTER.load(Ordering::Relaxed);
        assert!(pick_greet_variant(&no_slot).is_none());
        assert_eq!(
            GREET_VARIANT_RR_COUNTER.load(Ordering::Relaxed),
            counter_before,
            "无可用变体时不得推进轮询计数器"
        );

        // When a static template variant coexists without an enabled LLM slot, only the static variant is eligible
        no_slot
            .variants
            .push(make_variant("v-static", "直给版", true, None, Some("固定开场")));
        assert_eq!(
            pick_greet_variant_at(&no_slot, 0).map(|v| v.id),
            Some("v-static".to_string())
        );

        // Runtime picker skips LLM-only variants when LLM service itself is inactive
        let mut inactive_llm_runtime = crate::config::default_app_config();
        inactive_llm_runtime.llm_config = None;
        inactive_llm_runtime.greet_config = greet(vec![resource(ReplayResourceType::LLM, "", true)]);
        inactive_llm_runtime.greet_config.variants = vec![make_variant(
            "v-llm",
            "成果导向",
            true,
            Some("突出成果"),
            None,
        )];
        let counter_before_rt = GREET_VARIANT_RR_COUNTER.load(Ordering::Relaxed);
        assert!(pick_greet_variant_for_runtime(&inactive_llm_runtime).is_none());
        assert_eq!(
            GREET_VARIANT_RR_COUNTER.load(Ordering::Relaxed),
            counter_before_rt
        );

        // Attribution check: LLM variant succeeded -> attributed; LLM failed and fell back to Text -> NOT attributed!
        let llm_base = greet(vec![
            resource(ReplayResourceType::LLM, "", true),
            resource(ReplayResourceType::Text, "兜底文案", true),
        ]);
        let llm_variant = make_variant("v-llm", "成果导向", true, Some("突出成果"), None);
        let sent_with_llm = vec![
            ReplyResource {
                resource_type: ReplayResourceType::LLM,
                content: "您好，我主导过核心系统重构".to_string(),
            },
            ReplyResource {
                resource_type: ReplayResourceType::Text,
                content: "兜底文案".to_string(),
            },
        ];
        assert_eq!(
            resolve_sent_variant_name(&llm_base, Some(&llm_variant), &sent_with_llm).as_deref(),
            Some("成果导向")
        );
        let sent_fallback_only = vec![ReplyResource {
            resource_type: ReplayResourceType::Text,
            content: "兜底文案".to_string(),
        }];
        assert_eq!(
            resolve_sent_variant_name(&llm_base, Some(&llm_variant), &sent_fallback_only),
            None,
            "LLM 变体生成失败仅发送兜底文本时不得归因到该 LLM 变体"
        );

        // Static variant sent Text -> attributed; image-only -> NOT attributed
        let static_variant = make_variant("v-static", "直给版", true, None, Some("固定开场"));
        assert_eq!(
            resolve_sent_variant_name(&no_slot, Some(&static_variant), &sent_fallback_only)
                .as_deref(),
            Some("直给版")
        );
        let image_only = vec![ReplyResource {
            resource_type: ReplayResourceType::Image,
            content: "resume.png".to_string(),
        }];
        assert_eq!(
            resolve_sent_variant_name(&no_slot, Some(&static_variant), &image_only),
            None
        );
    }
}
