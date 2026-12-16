use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::agent::tasks::{GreetTask, ReplyDecisionTask};
use crate::agent::trace::AgentTrace;
use crate::agent::AgentRunner;
use crate::command::base::CommandResult;
use crate::config::{self, AppRuntimeConfig, ReplayResourceType, ReplyResource};
use crate::dao::chat_message_dao;
use crate::dao::decision_audit_dao::{self, DecisionAuditRecord};
use crate::dao::job_detail_dao;
use crate::dao::llm_usage_dao::{self, LlmUsageSummary};
use crate::dao::model::{ChatMessageRecord, JobDetail};
use crate::dao::processed_job_dao;
use crate::dao::task_history_dao;
#[cfg(test)]
use crate::dao::processed_job_dao::ProcessedJobId;
#[cfg(test)]
use crate::dao::store::JsonStore;
use crate::error::{AppError, AppErrorCode};
use crate::rpa::common::{ChatMessage, RpaJob};
use crate::rpa::conversation::{
    self, ConversationContext, GateVerdict, GreetAction, GreetDecision, OutboundKind, ReplyAction,
    ReplyDecision, ReplyLimits, ResumeState, SendVerdict,
};
use crate::rpa::run_flow::PlatformKind;

#[tauri::command]
pub fn list_decision_audit(
    platform: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
) -> CommandResult<Vec<DecisionAuditRecord>> {
    CommandResult::ok(decision_audit_dao::list(
        platform.as_deref(),
        category.as_deref(),
        limit,
    ))
}

#[tauri::command]
pub fn clear_decision_audit() -> CommandResult<()> {
    match decision_audit_dao::clear() {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

const DEFAULT_TASK_HISTORY_LIMIT: usize = 50;
const MAX_TASK_HISTORY_LIMIT: usize = task_history_dao::MAX_TASK_HISTORY_RECORDS;

fn clamp_task_history_limit(limit: Option<usize>) -> usize {
    limit
        .unwrap_or(DEFAULT_TASK_HISTORY_LIMIT)
        .clamp(1, MAX_TASK_HISTORY_LIMIT)
}

#[tauri::command]
pub fn list_task_history(
    platform: Option<String>,
    limit: Option<usize>,
) -> CommandResult<Vec<task_history_dao::TaskRunRecord>> {
    let effective_limit = clamp_task_history_limit(limit);
    CommandResult::ok(task_history_dao::list(
        platform.as_deref(),
        Some(effective_limit),
    ))
}

#[tauri::command]
pub fn clear_task_history() -> CommandResult<usize> {
    match task_history_dao::clear() {
        Ok(removed) => CommandResult::ok(removed),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[cfg(test)]
pub(crate) fn unskip_processed_job_in(
    processed_store: &JsonStore<ProcessedJobId>,
    audit_store: &JsonStore<DecisionAuditRecord>,
    job_id: &str,
    audit_id: Option<&str>,
) -> anyhow::Result<bool> {
    let trimmed_job_id = job_id.trim();
    let trimmed_audit_id = audit_id.map(str::trim).filter(|id| !id.is_empty());
    let removed_processed = if trimmed_job_id.is_empty() {
        0
    } else {
        processed_job_dao::delete_by_job_ids_in(processed_store, &[trimmed_job_id.to_string()])?
    };
    let removed_audit =
        decision_audit_dao::remove_by_id_or_job_id_in(audit_store, trimmed_audit_id, trimmed_job_id)?;
    Ok(removed_processed > 0 || removed_audit > 0)
}

#[tauri::command]
pub fn unskip_processed_job(job_id: String, audit_id: Option<String>) -> CommandResult<bool> {
    let trimmed_job_id = job_id.trim();
    let trimmed_audit_id = audit_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
    if trimmed_job_id.is_empty() && trimmed_audit_id.is_none() {
        return CommandResult::err(AppError::validation("岗位标识不能为空"));
    }

    let result = (|| -> anyhow::Result<bool> {
        let removed_processed = if trimmed_job_id.is_empty() {
            0
        } else {
            processed_job_dao::delete_by_job_ids(&[trimmed_job_id.to_string()])?
        };
        let removed_audit =
            decision_audit_dao::remove_by_id_or_job_id(trimmed_audit_id, trimmed_job_id)?;
        Ok(removed_processed > 0 || removed_audit > 0)
    })();

    match result {
        Ok(removed) => CommandResult::ok(removed),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn get_llm_usage_summary(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
) -> CommandResult<LlmUsageSummary> {
    let (daily_budget_cny, custom_pricing) = match crate::config::load_app_config_inner(app_handle)
    {
        Ok(cfg) => match cfg.llm_config {
            Some(llm) => (llm.daily_budget_cny, llm.model_pricing),
            None => (None, Vec::new()),
        },
        Err(_) => (None, Vec::new()),
    };

    CommandResult::ok(llm_usage_dao::summarize(
        days.unwrap_or(7),
        daily_budget_cny,
        &custom_pricing,
    ))
}

#[tauri::command]
pub fn clear_llm_usage_ledger() -> CommandResult<()> {
    match llm_usage_dao::clear() {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

const DEFAULT_AGENT_TRACES_LIMIT: usize = 50;
const MAX_AGENT_TRACES_LIMIT: usize = crate::agent::trace::TRACE_CAPACITY;

fn effective_agent_traces_limit(limit: Option<usize>) -> usize {
    limit
        .unwrap_or(DEFAULT_AGENT_TRACES_LIMIT)
        .min(MAX_AGENT_TRACES_LIMIT)
}

#[cfg(test)]
fn list_agent_traces_from(
    mut traces: Vec<AgentTrace>,
    limit: Option<usize>,
) -> CommandResult<Vec<AgentTrace>> {
    traces.truncate(effective_agent_traces_limit(limit));
    CommandResult::ok(traces)
}

#[tauri::command]
pub fn list_agent_traces(limit: Option<usize>) -> CommandResult<Vec<AgentTrace>> {
    let effective_limit = effective_agent_traces_limit(limit);
    CommandResult::ok(crate::agent::trace::recent_limited(&[], effective_limit))
}

#[tauri::command]
pub fn clear_agent_traces() -> CommandResult<()> {
    crate::agent::trace::clear();
    CommandResult::ok(())
}

/// 提示词演练场只读预览结果。
///
/// 仅在内存中构造上下文并运行 Agent，绝不触发任何浏览器自动化或数据库写入。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PromptPreviewResult {
    pub output: String,
    pub verdict: String, // "accepted" | "rejected" | "fallback"
    #[serde(default)]
    pub trace_id: Option<String>,
    #[serde(default)]
    pub decision_action: Option<String>, // "reply" | "reply_and_send_resume" | "escalate" | "skip"
    #[serde(default)]
    pub reason: Option<String>,
    pub latency_ms: u64,
}

const PREVIEW_HISTORY_LIMIT: usize = 20;

fn non_empty_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn preview_platform_kind(job: &JobDetail) -> PlatformKind {
    if job.platform.eq_ignore_ascii_case("51job") || job.id.starts_with("51job:") {
        PlatformKind::Job51
    } else if job.platform.eq_ignore_ascii_case("liepin") || job.id.starts_with("liepin:") {
        PlatformKind::Liepin
    } else {
        PlatformKind::Boss
    }
}

/// 将已入库的 `JobDetail` 转为只读演练用 `RpaJob`（纯内存映射，不碰浏览器或网络）。
fn job_detail_to_preview_rpa_job(job: &JobDetail) -> RpaJob {
    let platform = preview_platform_kind(job);
    let prefix = format!("{}:", platform.as_str());
    let platform_job_id = job
        .id
        .strip_prefix(&prefix)
        .unwrap_or(&job.id)
        .to_string();

    RpaJob {
        platform,
        platform_job_id,
        title: job.title.clone(),
        company_name: job.company_name.clone(),
        detail: job.detail.clone(),
        salary: job.salary.clone(),
        location: job.location.clone(),
        recruiter_active_time: job.recruiter_active_time.clone(),
        detail_url: job.source_url.clone().unwrap_or_default(),
    }
}

/// 在内存中拼接近期历史消息与试跑 HR 消息，绝不落库或修改原记录。
fn build_preview_conversation_context(
    job: &JobDetail,
    history: &[ChatMessageRecord],
    hr_message: &str,
) -> Result<ConversationContext, AppError> {
    let trimmed_hr = hr_message.trim();
    if trimmed_hr.is_empty() {
        return Err(AppError::validation("示例 HR 消息不能为空"));
    }

    let mut sorted = history.to_vec();
    sorted.sort_by_key(|record| (record.time, record.mid));
    let recent_start = sorted.len().saturating_sub(PREVIEW_HISTORY_LIMIT);
    let mut messages: Vec<ChatMessage> = sorted[recent_start..]
        .iter()
        .map(|record| ChatMessage {
            mid: record.mid,
            received: record.received,
            text: record.text.clone(),
            time: record.time,
            from_name: record.from_name.clone(),
        })
        .collect();

    let next_mid = messages
        .iter()
        .map(|msg| msg.mid)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let next_time = messages
        .iter()
        .map(|msg| msg.time)
        .max()
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
        .saturating_add(1);

    messages.push(ChatMessage {
        mid: next_mid,
        received: true,
        text: trimmed_hr.to_string(),
        time: next_time,
        from_name: "HR".to_string(),
    });

    let resume_state = if job.is_send_resume {
        ResumeState::Unavailable
    } else {
        ResumeState::Sendable
    };

    Ok(ConversationContext {
        platform: preview_platform_kind(job),
        conversation_id: job.id.clone(),
        job: Some(job.clone()),
        messages,
        resume_state,
        auto_replies_in_window: 0,
    })
}

/// 解析只读演练配置：优先使用显式 `profile_id`，其次回落到岗位绑定的 `job.profile_id`，
/// 若对应方案已归档仍允许在演练场读取；均未命中时回落默认方案。
fn resolve_preview_config(
    base_config: &AppRuntimeConfig,
    profile_id: Option<&str>,
    job: &JobDetail,
) -> AppRuntimeConfig {
    let target_id = profile_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            job.profile_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
        });

    if let Ok(resolved) = config::resolve_job_profile(base_config, target_id) {
        return resolved.config;
    }

    if let Some(id) = target_id {
        if let Some(profile) = base_config.job_profiles.iter().find(|p| p.id == id) {
            let mut snapshot = base_config.clone();
            snapshot.job_filter_config = profile.job_filter_config.clone();
            snapshot.platform_filter_config = profile.platform_filter_config.clone();
            snapshot.resume_config = profile.resume_config.clone();
            snapshot.greet_config = profile.greet_config.clone();
            snapshot.replay_config = profile.replay_config.clone();
            snapshot.analysis_config = profile.analysis_config.clone();
            return snapshot;
        }
    }

    config::resolve_job_profile(base_config, None)
        .map(|resolved| resolved.config)
        .unwrap_or_else(|_| base_config.clone())
}

fn prepare_greet_preview_config(
    base_config: &AppRuntimeConfig,
    profile_id: Option<&str>,
    job: &JobDetail,
    prompt_override: Option<&str>,
) -> AppRuntimeConfig {
    let mut cfg = resolve_preview_config(base_config, profile_id, job);
    if let Some(override_prompt) = prompt_override.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.greet_config.reply_prompt = Some(override_prompt.to_string());
    }
    cfg
}

fn prepare_reply_preview_config(
    base_config: &AppRuntimeConfig,
    profile_id: Option<&str>,
    job: &JobDetail,
    prompt_override: Option<&str>,
    background_context_override: Option<&str>,
    max_reply_chars_override: Option<usize>,
) -> AppRuntimeConfig {
    let mut cfg = resolve_preview_config(base_config, profile_id, job);
    if let Some(override_prompt) = prompt_override.map(str::trim).filter(|s| !s.is_empty()) {
        cfg.replay_config.reply_prompt = Some(override_prompt.to_string());
    }
    if let Some(background) = background_context_override {
        cfg.replay_config.background_context = non_empty_trimmed(background);
    }
    if let Some(max_chars) = max_reply_chars_override.filter(|&chars| chars > 0) {
        cfg.replay_config.max_reply_chars = max_chars;
    }
    cfg
}

fn ensure_preview_llm_ready(cfg: &AppRuntimeConfig) -> Result<(), AppError> {
    if cfg.llm_chain().is_empty() {
        return Err(if cfg.llm_configured() && !cfg.llm_active() {
            AppError::configuration("大模型已停用，请先启用模型服务")
        } else {
            AppError::configuration("请先配置大模型服务")
        });
    }
    Ok(())
}

fn find_greet_fallback_text(cfg: &AppRuntimeConfig) -> Option<String> {
    cfg.greet_config
        .default_template
        .iter()
        .find(|res| res.enabled && res.resource_type == ReplayResourceType::Text)
        .and_then(|res| non_empty_trimmed(&res.content))
}

fn effective_vet_max_chars(max_reply_chars: usize) -> usize {
    if max_reply_chars == 0 {
        usize::MAX
    } else {
        max_reply_chars
    }
}

fn vet_preview_greet_text(
    text: &str,
    max_reply_chars: usize,
    trace_id: Option<String>,
    accepted_reason: Option<String>,
    latency_ms: u64,
) -> PromptPreviewResult {
    let resources = if text.trim().is_empty() {
        Vec::new()
    } else {
        vec![ReplyResource {
            resource_type: ReplayResourceType::Text,
            content: text.to_string(),
        }]
    };
    match conversation::vet_outbound(
        resources,
        effective_vet_max_chars(max_reply_chars),
        OutboundKind::Greeting,
    ) {
        SendVerdict::Send(mut vetted) => PromptPreviewResult {
            output: vetted.remove(0).content,
            verdict: "accepted".to_string(),
            trace_id,
            decision_action: Some("send".to_string()),
            reason: accepted_reason,
            latency_ms,
        },
        SendVerdict::Hold(hold_reason) => PromptPreviewResult {
            output: String::new(),
            verdict: "rejected".to_string(),
            trace_id,
            decision_action: Some("skip".to_string()),
            reason: Some(hold_reason),
            latency_ms,
        },
    }
}

fn greet_decision_to_preview(
    decision: GreetDecision,
    max_reply_chars: usize,
    trace_id: String,
    latency_ms: u64,
) -> PromptPreviewResult {
    match decision.action {
        GreetAction::Send => vet_preview_greet_text(
            &decision.greeting,
            max_reply_chars,
            Some(trace_id),
            non_empty_trimmed(&decision.reason),
            latency_ms,
        ),
        GreetAction::Skip => PromptPreviewResult {
            output: String::new(),
            verdict: "rejected".to_string(),
            trace_id: Some(trace_id),
            decision_action: Some("skip".to_string()),
            reason: non_empty_trimmed(&decision.reason)
                .or_else(|| Some("模型建议跳过该岗位".to_string())),
            latency_ms,
        },
    }
}

fn reply_decision_to_preview(
    decision: ReplyDecision,
    max_reply_chars: usize,
    trace_id: String,
    latency_ms: u64,
) -> PromptPreviewResult {
    let action_str = match decision.action {
        ReplyAction::Reply => "reply",
        ReplyAction::ReplyAndSendResume => "reply_and_send_resume",
        ReplyAction::Escalate => "escalate",
        ReplyAction::Skip => "skip",
    };
    let (verdict, output, reason) = match decision.action {
        ReplyAction::Reply | ReplyAction::ReplyAndSendResume => {
            let resources = if decision.reply.trim().is_empty() {
                Vec::new()
            } else {
                vec![ReplyResource {
                    resource_type: ReplayResourceType::Text,
                    content: decision.reply.clone(),
                }]
            };
            match conversation::vet_outbound(
                resources,
                effective_vet_max_chars(max_reply_chars),
                OutboundKind::Reply,
            ) {
                SendVerdict::Send(mut vetted) => (
                    "accepted",
                    vetted.remove(0).content,
                    non_empty_trimmed(&decision.reason),
                ),
                SendVerdict::Hold(hold_reason) => ("rejected", String::new(), Some(hold_reason)),
            }
        }
        ReplyAction::Skip | ReplyAction::Escalate => (
            "rejected",
            String::new(),
            non_empty_trimmed(&decision.reason),
        ),
    };

    PromptPreviewResult {
        output,
        verdict: verdict.to_string(),
        trace_id: Some(trace_id),
        decision_action: Some(action_str.to_string()),
        reason,
        latency_ms,
    }
}

async fn preview_greet_with_loader<L>(
    job_id: &str,
    prompt_override: Option<&str>,
    profile_id: Option<&str>,
    template_text_override: Option<&str>,
    base_config: &AppRuntimeConfig,
    load_job: L,
) -> Result<PromptPreviewResult, AppError>
where
    L: FnOnce(&str) -> anyhow::Result<Option<JobDetail>>,
{
    let trimmed_job_id = job_id.trim();
    if trimmed_job_id.is_empty() {
        return Err(AppError::validation("岗位标识不能为空"));
    }

    let job = match load_job(trimmed_job_id) {
        Ok(Some(job)) => job,
        Ok(None) => return Err(AppError::validation(format!("岗位不存在：{trimmed_job_id}"))),
        Err(error) => {
            return Err(AppError::storage("读取岗位失败").with_detail(error.to_string()));
        }
    };

    let cfg = prepare_greet_preview_config(base_config, profile_id, &job, prompt_override);
    let explicit_template = template_text_override.and_then(non_empty_trimmed);
    let configured_static = find_greet_fallback_text(&cfg);
    let has_prompt_override = prompt_override.and_then(non_empty_trimmed).is_some();

    // 显式传入静态模板，或当前处于静态模板模式（非 LLM 模式）时，直接走发送前体检，不依赖 LLM
    let use_static_mode = explicit_template.is_some()
        || (!cfg.greet_config.enable_llm
            && (configured_static.is_some() || !has_prompt_override));
    if use_static_mode {
        let started = Instant::now();
        let candidate = explicit_template
            .or(configured_static)
            .unwrap_or_default();
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        return Ok(vet_preview_greet_text(
            &candidate,
            cfg.replay_config.max_reply_chars,
            None,
            Some("静态模板体检通过".to_string()),
            latency_ms,
        ));
    }

    ensure_preview_llm_ready(&cfg)?;

    let rpa_job = job_detail_to_preview_rpa_job(&job);
    let task = GreetTask::new(&cfg, &rpa_job);
    let trace_id = crate::agent::trace::next_id();
    let started = Instant::now();
    let run_result = crate::llm::service::with_task_kind(
        "preview_greet",
        AgentRunner::new(&cfg)
            .with_trace_id(trace_id.clone())
            .run(&task),
    )
    .await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    match run_result {
        Ok(outcome) => Ok(greet_decision_to_preview(
            outcome.output,
            cfg.replay_config.max_reply_chars,
            outcome.trace_id,
            latency_ms,
        )),
        Err(error) if error.code == AppErrorCode::Provider => {
            if let Some(fallback) = find_greet_fallback_text(&cfg) {
                match conversation::vet_outbound(
                    vec![ReplyResource {
                        resource_type: ReplayResourceType::Text,
                        content: fallback,
                    }],
                    effective_vet_max_chars(cfg.replay_config.max_reply_chars),
                    OutboundKind::Greeting,
                ) {
                    SendVerdict::Send(mut vetted) => Ok(PromptPreviewResult {
                        output: vetted.remove(0).content,
                        verdict: "fallback".to_string(),
                        trace_id: Some(trace_id),
                        decision_action: Some("send".to_string()),
                        reason: Some(error.message),
                        latency_ms,
                    }),
                    SendVerdict::Hold(hold_reason) => Ok(PromptPreviewResult {
                        output: String::new(),
                        verdict: "rejected".to_string(),
                        trace_id: Some(trace_id),
                        decision_action: Some("skip".to_string()),
                        reason: Some(hold_reason),
                        latency_ms,
                    }),
                }
            } else {
                Ok(PromptPreviewResult {
                    output: String::new(),
                    verdict: "rejected".to_string(),
                    trace_id: Some(trace_id),
                    decision_action: None,
                    reason: Some(error.message),
                    latency_ms,
                })
            }
        }
        Err(error) => Err(error),
    }
}

#[allow(clippy::too_many_arguments)]
async fn preview_reply_with_loaders<L, H>(
    job_id: &str,
    hr_message: &str,
    prompt_override: Option<&str>,
    profile_id: Option<&str>,
    background_context_override: Option<&str>,
    max_reply_chars_override: Option<usize>,
    base_config: &AppRuntimeConfig,
    load_job: L,
    load_history: H,
) -> Result<PromptPreviewResult, AppError>
where
    L: FnOnce(&str) -> anyhow::Result<Option<JobDetail>>,
    H: FnOnce(&str) -> anyhow::Result<Vec<ChatMessageRecord>>,
{
    let trimmed_job_id = job_id.trim();
    if trimmed_job_id.is_empty() {
        return Err(AppError::validation("岗位标识不能为空"));
    }
    if hr_message.trim().is_empty() {
        return Err(AppError::validation("示例 HR 消息不能为空"));
    }

    let job = match load_job(trimmed_job_id) {
        Ok(Some(job)) => job,
        Ok(None) => return Err(AppError::validation(format!("岗位不存在：{trimmed_job_id}"))),
        Err(error) => {
            return Err(AppError::storage("读取岗位失败").with_detail(error.to_string()));
        }
    };

    let history = load_history(&job.id).unwrap_or_default();
    let context = build_preview_conversation_context(&job, &history, hr_message)?;
    let cfg = prepare_reply_preview_config(
        base_config,
        profile_id,
        &job,
        prompt_override,
        background_context_override,
        max_reply_chars_override,
    );

    let started = Instant::now();
    // 1. 与生产自动回复完全对齐：先过确定性风控闸门（敏感关键词/节流规则）
    let limits = ReplyLimits::from_config(&cfg.replay_config);
    match conversation::gate(&context, &limits) {
        GateVerdict::Escalate { reason, .. } => {
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return Ok(PromptPreviewResult {
                output: String::new(),
                verdict: "accepted".to_string(),
                trace_id: None,
                decision_action: Some("escalate".to_string()),
                reason: Some(reason),
                latency_ms,
            });
        }
        GateVerdict::Skip(reason) => {
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return Ok(PromptPreviewResult {
                output: String::new(),
                verdict: "rejected".to_string(),
                trace_id: None,
                decision_action: Some("skip".to_string()),
                reason: Some(reason),
                latency_ms,
            });
        }
        GateVerdict::Proceed => {}
    }

    // 2. 与生产自动回复一致：开启正则模板回复时优先匹配模板，无需调用大模型
    if cfg.replay_config.enable_template_reply {
        if let Some(hit) = conversation::match_template(&cfg.replay_config.templates, &context) {
            let rule_name = hit.rule_name.trim().to_string();
            let verdict = conversation::vet_outbound(
                hit.resources,
                effective_vet_max_chars(cfg.replay_config.max_reply_chars),
                OutboundKind::Reply,
            );
            let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return Ok(match verdict {
                SendVerdict::Send(vetted) => {
                    let output = vetted
                        .iter()
                        .map(|res| match res.resource_type {
                            ReplayResourceType::Image => format!("[图片] {}", res.content.trim()),
                            _ => res.content.clone(),
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let reason = if rule_name.is_empty() {
                        "命中正则模板".to_string()
                    } else {
                        format!("命中正则模板：{rule_name}")
                    };
                    PromptPreviewResult {
                        output,
                        verdict: "accepted".to_string(),
                        trace_id: None,
                        decision_action: Some("reply".to_string()),
                        reason: Some(reason),
                        latency_ms,
                    }
                }
                SendVerdict::Hold(hold_reason) => PromptPreviewResult {
                    output: String::new(),
                    verdict: "rejected".to_string(),
                    trace_id: None,
                    decision_action: Some("skip".to_string()),
                    reason: Some(hold_reason),
                    latency_ms,
                },
            });
        }
    }

    ensure_preview_llm_ready(&cfg)?;

    let task = ReplyDecisionTask::new(&cfg, &context);
    let trace_id = crate::agent::trace::next_id();
    let run_result = crate::llm::service::with_task_kind(
        "preview_reply",
        AgentRunner::new(&cfg)
            .with_trace_id(trace_id.clone())
            .run(&task),
    )
    .await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    match run_result {
        Ok(outcome) => Ok(reply_decision_to_preview(
            outcome.output,
            cfg.replay_config.max_reply_chars,
            outcome.trace_id,
            latency_ms,
        )),
        Err(error) if error.code == AppErrorCode::Provider => Ok(PromptPreviewResult {
            output: String::new(),
            verdict: "rejected".to_string(),
            trace_id: Some(trace_id),
            decision_action: None,
            reason: Some(error.message),
            latency_ms,
        }),
        Err(error) => Err(error),
    }
}

/// 严格只读：使用指定岗位与可选提示词/静态模板覆盖，干跑打招呼决策并返回预览结果与轨迹 ID。
#[tauri::command]
pub async fn preview_greet_prompt(
    app_handle: tauri::AppHandle,
    job_id: String,
    prompt_override: Option<String>,
    profile_id: Option<String>,
    template_text_override: Option<String>,
) -> CommandResult<PromptPreviewResult> {
    if job_id.trim().is_empty() {
        return CommandResult::err(AppError::validation("岗位标识不能为空"));
    }
    let base_config = match config::load_app_config_inner(app_handle) {
        Ok(cfg) => cfg,
        Err(err) => return CommandResult::err(err),
    };
    match preview_greet_with_loader(
        &job_id,
        prompt_override.as_deref(),
        profile_id.as_deref(),
        template_text_override.as_deref(),
        &base_config,
        job_detail_dao::get_by_id,
    )
    .await
    {
        Ok(preview) => CommandResult::ok(preview),
        Err(err) => CommandResult::err(err),
    }
}

/// 严格只读：在内存中向岗位历史对话追加示例 HR 消息，干跑自动回复决策并返回预览结果与轨迹 ID。
#[tauri::command]
pub async fn preview_reply_prompt(
    app_handle: tauri::AppHandle,
    job_id: String,
    hr_message: String,
    prompt_override: Option<String>,
    profile_id: Option<String>,
    background_context_override: Option<String>,
    max_reply_chars_override: Option<usize>,
) -> CommandResult<PromptPreviewResult> {
    if job_id.trim().is_empty() {
        return CommandResult::err(AppError::validation("岗位标识不能为空"));
    }
    if hr_message.trim().is_empty() {
        return CommandResult::err(AppError::validation("示例 HR 消息不能为空"));
    }
    let base_config = match config::load_app_config_inner(app_handle) {
        Ok(cfg) => cfg,
        Err(err) => return CommandResult::err(err),
    };
    match preview_reply_with_loaders(
        &job_id,
        &hr_message,
        prompt_override.as_deref(),
        profile_id.as_deref(),
        background_context_override.as_deref(),
        max_reply_chars_override,
        &base_config,
        job_detail_dao::get_by_id,
        chat_message_dao::find_by_job_id,
    )
    .await
    {
        Ok(preview) => CommandResult::ok(preview),
        Err(err) => CommandResult::err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::trace::{RoundTrace, RoundVerdict};

    fn sample_audit(id: &str, job_id: &str) -> DecisionAuditRecord {
        DecisionAuditRecord {
            id: id.to_string(),
            job_id: job_id.to_string(),
            platform: "boss".to_string(),
            title: "Rust 后端工程师".to_string(),
            company_name: "星辰科技".to_string(),
            salary: "25-35K".to_string(),
            location: Some("上海".to_string()),
            source_url: None,
            profile_id: Some("default".to_string()),
            task_id: Some("task-1".to_string()),
            outcome: "skipped".to_string(),
            category: "ai".to_string(),
            reason: "语义匹配分 70 低于阈值 75".to_string(),
            matched_rule: None,
            ai_score: Some(70),
            created_at: 1_700_000_000_000,
        }
    }

    #[test]
    fn unskip_processed_job_removes_from_processed_ids_and_audit_store() {
        let tmp = tempfile::tempdir().unwrap();
        let processed_store =
            JsonStore::<ProcessedJobId>::new(tmp.path(), "processed_job_ids.json").unwrap();
        let audit_store =
            JsonStore::<DecisionAuditRecord>::new(tmp.path(), "decision_audit.json").unwrap();

        processed_store
            .insert(ProcessedJobId {
                id: "boss-1001".to_string(),
            })
            .unwrap();
        processed_store
            .insert(ProcessedJobId {
                id: "boss-1002".to_string(),
            })
            .unwrap();
        decision_audit_dao::record_in(&audit_store, sample_audit("audit-1", "boss-1001")).unwrap();
        decision_audit_dao::record_in(&audit_store, sample_audit("audit-2", "boss-1002")).unwrap();

        let removed =
            unskip_processed_job_in(&processed_store, &audit_store, "boss-1001", Some("audit-1"))
                .unwrap();
        assert!(removed);

        let remaining_processed = processed_store.load_all().unwrap();
        assert_eq!(remaining_processed.len(), 1);
        assert_eq!(remaining_processed[0].id, "boss-1002");

        let remaining_audit = decision_audit_dao::list_in(&audit_store, None, None, None).unwrap();
        assert_eq!(remaining_audit.len(), 1);
        assert_eq!(remaining_audit[0].job_id, "boss-1002");

        // Second call on already-removed job returns false cleanly
        let removed_again =
            unskip_processed_job_in(&processed_store, &audit_store, "boss-1001", Some("audit-1"))
                .unwrap();
        assert!(!removed_again);
    }

    #[test]
    fn list_agent_traces_respects_limit_and_preserves_order() {
        let sample_traces: Vec<AgentTrace> = (1..=3)
            .rev()
            .map(|idx| AgentTrace {
                id: format!("cmd-trace-{idx}"),
                task_name: "岗位语义复核".to_string(),
                started_at: "2026-12-02T10:00:00+08:00".to_string(),
                duration_ms: 42,
                rounds: vec![RoundTrace {
                    round: 1,
                    prompt: "p".to_string(),
                    raw: "r".to_string(),
                    model: Some("deepseek-chat".to_string()),
                    usage: None,
                    duration_ms: 40,
                    verdict: RoundVerdict::Passed,
                }],
                stop: Some("first_try".to_string()),
                error: None,
            })
            .collect();

        let limited = list_agent_traces_from(sample_traces.clone(), Some(2));
        assert!(limited.success);
        let items = limited.data.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "cmd-trace-3");
        assert_eq!(items[1].id, "cmd-trace-2");

        let all = list_agent_traces_from(sample_traces, None);
        assert!(all.success);
        assert_eq!(all.data.unwrap().len(), 3);

        // Read-only invocation of the Tauri command itself with limit=0 never mutates global buffer
        let zero = list_agent_traces(Some(0));
        assert!(zero.success);
        assert!(zero.data.unwrap().is_empty());

        // Default limit is 50 when None, and single request is capped at 200
        assert_eq!(effective_agent_traces_limit(None), 50);
        assert_eq!(effective_agent_traces_limit(Some(0)), 0);
        assert_eq!(effective_agent_traces_limit(Some(120)), 120);
        assert_eq!(effective_agent_traces_limit(Some(999)), 200);

        let many_traces: Vec<AgentTrace> = (1..=250)
            .rev()
            .map(|idx| AgentTrace {
                id: format!("bulk-trace-{idx}"),
                task_name: "岗位面试分析".to_string(),
                started_at: "2026-12-03T10:00:00+08:00".to_string(),
                duration_ms: 20,
                rounds: Vec::new(),
                stop: Some("first_try".to_string()),
                error: None,
            })
            .collect();
        let default_capped = list_agent_traces_from(many_traces.clone(), None)
            .data
            .unwrap();
        assert_eq!(default_capped.len(), 50);
        assert_eq!(default_capped[0].id, "bulk-trace-250");

        let max_capped = list_agent_traces_from(many_traces, Some(500))
            .data
            .unwrap();
        assert_eq!(max_capped.len(), 200);
        assert_eq!(max_capped[0].id, "bulk-trace-250");
    }

    fn sample_job_detail(id: &str, platform: &str, profile_id: Option<&str>) -> JobDetail {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "platform": platform,
            "profile_id": profile_id,
            "title": "Rust 基础架构工程师",
            "company_name": "星辰科技",
            "detail": "负责 Tokio 高并发服务与分布式存储研发",
            "salary": "30-45K",
            "location": "上海",
            "source_url": "https://www.zhipin.com/job_detail/abc123.html",
            "recruiter_active_time": "刚刚活跃",
            "is_reply": false,
            "is_send_resume": false,
            "created_at": "2026-12-03 10:00:00",
            "resume_sent_at": null,
            "updated_at": "2026-12-03 10:00:00"
        }))
        .expect("构造测试 JobDetail")
    }

    #[test]
    fn job_detail_to_preview_rpa_job_maps_fields_and_strips_platform_prefix() {
        let boss_job = sample_job_detail("boss-raw-id", "boss", None);
        let boss_rpa = job_detail_to_preview_rpa_job(&boss_job);
        assert_eq!(boss_rpa.platform, PlatformKind::Boss);
        assert_eq!(boss_rpa.platform_job_id, "boss-raw-id");
        assert_eq!(boss_rpa.title, "Rust 基础架构工程师");
        assert_eq!(boss_rpa.company_name, "星辰科技");
        assert_eq!(boss_rpa.salary, "30-45K");
        assert_eq!(boss_rpa.location.as_deref(), Some("上海"));
        assert_eq!(boss_rpa.recruiter_active_time.as_deref(), Some("刚刚活跃"));
        assert_eq!(
            boss_rpa.detail_url,
            "https://www.zhipin.com/job_detail/abc123.html"
        );

        let liepin_job = sample_job_detail("liepin:987654321", "liepin", None);
        let liepin_rpa = job_detail_to_preview_rpa_job(&liepin_job);
        assert_eq!(liepin_rpa.platform, PlatformKind::Liepin);
        assert_eq!(liepin_rpa.platform_job_id, "987654321");

        let job51 = sample_job_detail("51job:11223344", "51job", None);
        let job51_rpa = job_detail_to_preview_rpa_job(&job51);
        assert_eq!(job51_rpa.platform, PlatformKind::Job51);
        assert_eq!(job51_rpa.platform_job_id, "11223344");
    }

    #[test]
    fn preview_conversation_context_appends_hr_turn_in_memory_and_respects_resume_state() {
        let mut job = sample_job_detail("boss-ctx-1", "boss", None);
        let history = vec![
            ChatMessageRecord {
                id: "boss:boss-ctx-1:20".into(),
                job_id: "boss-ctx-1".into(),
                platform: "boss".into(),
                conversation_id: "boss-ctx-1".into(),
                mid: 20,
                received: true,
                text: "你好，方便看看你的项目经验吗？".into(),
                time: 2_000,
                from_name: "李HR".into(),
            },
            ChatMessageRecord {
                id: "boss:boss-ctx-1:10".into(),
                job_id: "boss-ctx-1".into(),
                platform: "boss".into(),
                conversation_id: "boss-ctx-1".into(),
                mid: 10,
                received: false,
                text: "您好，我对贵司 Rust 岗位很感兴趣。".into(),
                time: 1_000,
                from_name: "我".into(),
            },
        ];

        let ctx = build_preview_conversation_context(&job, &history, "  期望薪资和到岗时间方便沟通吗？ ")
            .expect("应构造只读会话上下文");
        assert_eq!(history.len(), 2, "原始历史记录切片不得被原地修改");
        assert_eq!(ctx.messages.len(), 3);
        assert_eq!(ctx.messages[0].mid, 10);
        assert_eq!(ctx.messages[1].mid, 20);
        assert_eq!(ctx.messages[2].mid, 21);
        assert!(ctx.messages[2].received);
        assert_eq!(ctx.messages[2].text, "期望薪资和到岗时间方便沟通吗？");
        assert_eq!(ctx.resume_state, ResumeState::Sendable);

        job.is_send_resume = true;
        let sent_ctx = build_preview_conversation_context(&job, &history, "收到简历了")
            .expect("已发简历岗位也应正常构造上下文");
        assert_eq!(sent_ctx.resume_state, ResumeState::Unavailable);

        let err = build_preview_conversation_context(&job, &history, "   \n ").unwrap_err();
        assert_eq!(err.code, AppErrorCode::Validation);
    }

    #[test]
    fn preview_config_resolves_profile_precedence_and_applies_prompt_override() {
        let mut base = config::default_app_config();
        base.job_profiles[0].greet_config.reply_prompt = Some("默认打招呼模板".into());
        base.job_profiles[0].replay_config.reply_prompt = Some("默认回复模板".into());
        base.greet_config = base.job_profiles[0].greet_config.clone();
        base.replay_config = base.job_profiles[0].replay_config.clone();

        let mut rust_profile = base.job_profiles[0].clone();
        rust_profile.id = "profile-rust".into();
        rust_profile.name = "Rust 方案".into();
        rust_profile.greet_config.reply_prompt = Some("Rust 打招呼模板".into());
        rust_profile.replay_config.reply_prompt = Some("Rust 回复模板".into());
        base.job_profiles.push(rust_profile);

        let mut archived_profile = base.job_profiles[0].clone();
        archived_profile.id = "profile-archived".into();
        archived_profile.name = "历史归档方案".into();
        archived_profile.archived = true;
        archived_profile.greet_config.reply_prompt = Some("归档打招呼模板".into());
        base.job_profiles.push(archived_profile);

        let job = sample_job_detail("boss-p1", "boss", Some("profile-rust"));

        // 未传 profile_id 时使用 job.profile_id
        let greet_cfg = prepare_greet_preview_config(&base, None, &job, None);
        assert_eq!(
            greet_cfg.greet_config.reply_prompt.as_deref(),
            Some("Rust 打招呼模板")
        );

        // 显式 prompt_override 仅覆盖本次演练内存副本
        let greet_override =
            prepare_greet_preview_config(&base, None, &job, Some("  自定义打招呼覆盖  "));
        assert_eq!(
            greet_override.greet_config.reply_prompt.as_deref(),
            Some("自定义打招呼覆盖")
        );
        assert_eq!(
            base.job_profiles[1].greet_config.reply_prompt.as_deref(),
            Some("Rust 打招呼模板")
        );

        // 显式 profile_id 覆盖 job.profile_id（含归档方案只读演练）
        let archived_cfg =
            prepare_greet_preview_config(&base, Some("profile-archived"), &job, Some("   "));
        assert_eq!(
            archived_cfg.greet_config.reply_prompt.as_deref(),
            Some("归档打招呼模板")
        );

        let reply_cfg = prepare_reply_preview_config(
            &base,
            None,
            &job,
            Some("自定义自动回复提示词"),
            Some("期望薪资 35K，两周内可到岗"),
            Some(120),
        );
        assert_eq!(
            reply_cfg.replay_config.reply_prompt.as_deref(),
            Some("自定义自动回复提示词")
        );
        assert_eq!(
            reply_cfg.replay_config.background_context.as_deref(),
            Some("期望薪资 35K，两周内可到岗")
        );
        assert_eq!(reply_cfg.replay_config.max_reply_chars, 120);
        assert_eq!(base.job_profiles[1].replay_config.background_context, None);
    }

    #[test]
    fn decision_to_preview_maps_verdicts_actions_vetting_and_trace_metadata() {
        let sent = greet_decision_to_preview(
            GreetDecision {
                action: GreetAction::Send,
                greeting: " 您好，熟悉 Rust 与分布式系统，期待交流。 ".into(),
                reason: "技术栈高度契合".into(),
                confidence: 92,
            },
            200,
            "trace-11".into(),
            128,
        );
        assert_eq!(sent.verdict, "accepted");
        assert_eq!(sent.decision_action.as_deref(), Some("send"));
        assert_eq!(sent.output, "您好，熟悉 Rust 与分布式系统，期待交流。");
        assert_eq!(sent.trace_id.as_deref(), Some("trace-11"));
        assert_eq!(sent.reason.as_deref(), Some("技术栈高度契合"));
        assert_eq!(sent.latency_ms, 128);

        // Prohibited placeholder or declining text in LLM greeting must be rejected by vet_outbound
        let placeholder_greet = greet_decision_to_preview(
            GreetDecision {
                action: GreetAction::Send,
                greeting: "您好，我对[公司名]的岗位很感兴趣。".into(),
                reason: "匹配".into(),
                confidence: 90,
            },
            200,
            "trace-11b".into(),
            100,
        );
        assert_eq!(placeholder_greet.verdict, "rejected");
        assert_eq!(placeholder_greet.decision_action.as_deref(), Some("skip"));
        assert!(placeholder_greet.output.is_empty());
        assert!(placeholder_greet
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("占位符")));

        let declining_greet = greet_decision_to_preview(
            GreetDecision {
                action: GreetAction::Send,
                greeting: "您好，我暂时不考虑猎头渠道，谢谢。".into(),
                reason: "匹配".into(),
                confidence: 90,
            },
            200,
            "trace-11c".into(),
            100,
        );
        assert_eq!(declining_greet.verdict, "rejected");
        assert!(declining_greet.output.is_empty());
        assert!(declining_greet
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("不考虑")));

        let skipped_greet = greet_decision_to_preview(
            GreetDecision {
                action: GreetAction::Skip,
                greeting: String::new(),
                reason: "方向不匹配".into(),
                confidence: 88,
            },
            200,
            "trace-12".into(),
            95,
        );
        assert_eq!(skipped_greet.verdict, "rejected");
        assert_eq!(skipped_greet.decision_action.as_deref(), Some("skip"));
        assert!(skipped_greet.output.is_empty());

        let reply = reply_decision_to_preview(
            ReplyDecision {
                action: ReplyAction::ReplyAndSendResume,
                reply: "好的，已为您附上最新简历，方便随时约面。".into(),
                reason: "HR 明确索要简历".into(),
                confidence: 90,
            },
            200,
            "trace-13".into(),
            210,
        );
        assert_eq!(reply.verdict, "accepted");
        assert_eq!(
            reply.decision_action.as_deref(),
            Some("reply_and_send_resume")
        );
        assert_eq!(reply.trace_id.as_deref(), Some("trace-13"));
        assert_eq!(reply.latency_ms, 210);

        // Reply with placeholder must be rejected by vet_outbound
        let bad_reply = reply_decision_to_preview(
            ReplyDecision {
                action: ReplyAction::Reply,
                reply: "您好，我的期望薪资是[请填写薪资]。".into(),
                reason: "回答薪资".into(),
                confidence: 85,
            },
            200,
            "trace-13b".into(),
            115,
        );
        assert_eq!(bad_reply.verdict, "rejected");
        assert!(bad_reply.output.is_empty());
        assert!(bad_reply
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("占位符")));

        let escalate = reply_decision_to_preview(
            ReplyDecision {
                action: ReplyAction::Escalate,
                reply: String::new(),
                reason: "涉及具体谈薪，需人工确认".into(),
                confidence: 80,
            },
            200,
            "trace-14".into(),
            140,
        );
        assert_eq!(escalate.verdict, "rejected");
        assert_eq!(escalate.decision_action.as_deref(), Some("escalate"));
        assert!(escalate.output.is_empty());
    }

    #[tokio::test]
    async fn preview_commands_validate_missing_job_empty_hr_message_and_llm_config() {
        let base_cfg = config::default_app_config();

        // 1. Greet: blank job_id -> Validation
        let blank_job_err =
            preview_greet_with_loader("   ", None, None, None, &base_cfg, |_| {
                panic!("空白岗位 ID 不应触发 DAO 查询")
            })
            .await
            .unwrap_err();
        assert_eq!(blank_job_err.code, AppErrorCode::Validation);

        // 2. Greet: missing job -> Validation
        let missing_job_err =
            preview_greet_with_loader("boss-missing", None, None, None, &base_cfg, |_| Ok(None))
                .await
                .unwrap_err();
        assert_eq!(missing_job_err.code, AppErrorCode::Validation);
        assert!(missing_job_err.message.contains("岗位不存在"));

        // 3. Greet: existing job + LLM prompt override + unconfigured LLM -> Configuration
        let job = sample_job_detail("boss-ok", "boss", None);
        let no_llm_err = preview_greet_with_loader(
            "boss-ok",
            Some("测试提示词"),
            None,
            None,
            &base_cfg,
            |_| Ok(Some(job.clone())),
        )
        .await
        .unwrap_err();
        assert_eq!(no_llm_err.code, AppErrorCode::Configuration);

        // 4. Reply: empty HR message -> Validation (before touching DAO)
        let empty_hr_err = preview_reply_with_loaders(
            "boss-ok",
            "   ",
            None,
            None,
            None,
            None,
            &base_cfg,
            |_| panic!("空白 HR 消息不应触发 DAO 查询"),
            |_| panic!("空白 HR 消息不应触发聊天记录查询"),
        )
        .await
        .unwrap_err();
        assert_eq!(empty_hr_err.code, AppErrorCode::Validation);
        assert!(empty_hr_err.message.contains("示例 HR 消息不能为空"));

        // 5. Reply: missing job -> Validation
        let reply_missing_err = preview_reply_with_loaders(
            "boss-missing",
            "方便聊一下吗？",
            None,
            None,
            None,
            None,
            &base_cfg,
            |_| Ok(None),
            |_| panic!("岗位不存在不应查询聊天记录"),
        )
        .await
        .unwrap_err();
        assert_eq!(reply_missing_err.code, AppErrorCode::Validation);

        // 6. Reply: existing job + valid HR message + unconfigured LLM -> Configuration
        let reply_no_llm_err = preview_reply_with_loaders(
            "boss-ok",
            "方便聊一下吗？",
            Some("测试回复提示词"),
            None,
            None,
            None,
            &base_cfg,
            |_| Ok(Some(job.clone())),
            |_| Ok(Vec::new()),
        )
        .await
        .unwrap_err();
        assert_eq!(reply_no_llm_err.code, AppErrorCode::Configuration);
    }

    #[tokio::test]
    async fn preview_greet_and_reply_match_production_static_gate_and_template_parity_without_llm() {
        use crate::config::{GreetResource, ReplyRegexRule, ReplyTemplate};

        let job = sample_job_detail("boss-parity", "boss", None);
        let mut cfg = config::default_app_config();
        // No LLM configured at all!
        cfg.llm_config = None;
        cfg.greet_config.enable_llm = false;
        cfg.greet_config.default_template = vec![GreetResource::new(
            ReplayResourceType::Text,
            "您好，我有 6 年 Rust 后端经验，熟悉 Tokio 与高并发服务。".to_string(),
        )];
        cfg.job_profiles[0].greet_config = cfg.greet_config.clone();

        // 1. Greet static template mode (via !enable_llm) succeeds without LLM
        let static_ok =
            preview_greet_with_loader("boss-parity", None, None, None, &cfg, |_| {
                Ok(Some(job.clone()))
            })
            .await
            .unwrap();
        assert_eq!(static_ok.verdict, "accepted");
        assert_eq!(static_ok.decision_action.as_deref(), Some("send"));
        assert!(static_ok.output.contains("Tokio"));

        // 2. Greet explicit template_text_override with placeholder is rejected by vet_outbound
        let static_rejected = preview_greet_with_loader(
            "boss-parity",
            None,
            None,
            Some("您好，我对[公司名]很感兴趣"),
            &cfg,
            |_| Ok(Some(job.clone())),
        )
        .await
        .unwrap();
        assert_eq!(static_rejected.verdict, "rejected");
        assert_eq!(static_rejected.decision_action.as_deref(), Some("skip"));
        assert!(static_rejected.output.is_empty());
        assert!(static_rejected
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("占位符")));

        // 3. Reply gate catches ESCALATE_KEYWORDS ("身份证") BEFORE LLM or template
        cfg.replay_config.enable_template_reply = true;
        cfg.replay_config.templates = vec![ReplyTemplate {
            regex_rule: ReplyRegexRule {
                name: "薪资模板".to_string(),
                pattern: "薪资|待遇".to_string(),
                limit: 3,
            },
            content: vec![ReplyResource {
                resource_type: ReplayResourceType::Text,
                content: "您好，我目前期望薪资在 35-40K，具体可结合团队和岗位情况沟通。".to_string(),
            }],
        }];
        cfg.job_profiles[0].replay_config = cfg.replay_config.clone();

        let escalated = preview_reply_with_loaders(
            "boss-parity",
            "麻烦把身份证照片和银行卡号发过来",
            None,
            None,
            None,
            None,
            &cfg,
            |_| Ok(Some(job.clone())),
            |_| Ok(Vec::new()),
        )
        .await
        .unwrap();
        assert_eq!(escalated.verdict, "accepted");
        assert_eq!(escalated.decision_action.as_deref(), Some("escalate"));
        assert!(escalated.output.is_empty());
        assert!(escalated
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("身份证")));

        // 4. Reply regex template matches without LLM and obeys max_reply_chars_override
        let templated = preview_reply_with_loaders(
            "boss-parity",
            "方便说下你的期望薪资吗？",
            None,
            None,
            None,
            Some(20),
            &cfg,
            |_| Ok(Some(job.clone())),
            |_| Ok(Vec::new()),
        )
        .await
        .unwrap();
        assert_eq!(templated.verdict, "accepted");
        assert_eq!(templated.decision_action.as_deref(), Some("reply"));
        assert!(templated
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("命中正则模板")));
        assert!(!templated.output.is_empty());
        assert!(templated.output.chars().count() <= 20);
    }

    #[test]
    fn task_history_limit_clamps_between_1_and_max_with_default_50() {
        assert_eq!(clamp_task_history_limit(None), DEFAULT_TASK_HISTORY_LIMIT);
        assert_eq!(clamp_task_history_limit(Some(0)), 1);
        assert_eq!(clamp_task_history_limit(Some(25)), 25);
        assert_eq!(
            clamp_task_history_limit(Some(MAX_TASK_HISTORY_LIMIT + 100)),
            MAX_TASK_HISTORY_LIMIT
        );

        let listed = list_task_history(Some("boss".to_string()), Some(10));
        assert!(listed.success);
        let cleared = clear_task_history();
        assert!(cleared.success);
    }
}
