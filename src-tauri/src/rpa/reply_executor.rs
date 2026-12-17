//! 跨平台共享的自动回复业务执行器。
//!
//! 将 BOSS 直聘与猎聘原本各自维护的 `handle_conversation` 主决策骨架收敛到单一实现：
//! 历史合并与增量落库 → 显式拒信/实时通知 → 岗位方案解析与自动分析登记 → 闸门检查 →
//! 对方索要简历处理 → 模板/LLM 路由 → 出站隐私与风控体检 → 拟人化等待 →
//! 主动投递简历护栏 → 平台发送回调 → 审计/流水/配额记录 → 致命错误透传。
//!
//! 各平台只需提供薄的 [`ReplyPlatformAdapter`] 适配器，负责「岗位归属解析、读取简历状态、
//! 执行附件投递与消息发送」。

use std::{collections::HashSet, future::Future, pin::Pin};

use crate::{
    agent::{tasks::ReplyDecisionTask, AgentRunner},
    auto_analysis,
    config::{AnalysisTrigger, AppRuntimeConfig, ReplyPollingConfig, ReplyResource},
    dao::{
        auto_reply_log_dao, chat_message_dao, company_history_dao, job_detail_dao,
        manual_review_dao,
        model::{AutoReplyAction, JobDetail, ManualReviewReason},
        profile_snapshot_dao::{self, ResolutionSource},
    },
    logger,
    notification::NotificationEvent,
    rpa::{
        common::ChatMessage,
        conversation::{
            self, ConversationContext, GateVerdict, ProactiveResumeOutcome, ReplyAction,
            ReplyDecision, ReplyLimits, ReplyRoute, ResumeState, ReviewDraft,
        },
        reply_effects::{
            hold_for_review, incoming_reply_notification_event, record_auto_send,
            release_if_handled, wait_before_reply,
        },
        resume_delivery,
        run_flow::{is_job_task_stop_requested, should_abort_reply_round, PlatformKind},
    },
};

/// 单次会话自动回复的执行输入。
pub struct ConversationReplyInput<'a> {
    pub platform: PlatformKind,
    pub conversation_id: &'a str,
    /// 缺少岗位映射时用于日志与通知的会话展示名（如 `会话 <job_id>` 或猎聘联系人名）。
    pub display_label: &'a str,
    pub fresh_messages: Vec<ChatMessage>,
    /// 为 true 时才会读取本地历史并做增量落库（猎聘 DOM 兜底路径无稳定 mid，不落库）。
    pub persist_messages: bool,
}

/// 单次会话自动回复的执行结果摘要，便于单测精准断言各分支行为。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyExecutionOutcome {
    AutoReplyDisabled,
    Skipped(String),
    HeldForReview {
        reason: String,
        kind: ManualReviewReason,
    },
    ResumeDeliveryPending,
    DryRun,
    StoppedWhileWaiting,
    SentTemplate {
        rule: String,
        count: usize,
    },
    SentReply {
        chars: usize,
    },
    DecisionFailed,
    SendFailed,
}

/// 平台侧需要提供的薄适配器契约。
pub trait ReplyPlatformAdapter {
    /// 根据合并后的完整消息解析归属岗位。
    fn resolve_job(&self, messages: &[ChatMessage]) -> Option<JobDetail>;

    /// 落库聊天记录与自动回复流水使用的 `job_id`。
    /// BOSS 固定使用 `encryptJobId`，猎聘未映射岗位时允许为空字符串。
    fn record_job_id<'a>(&'a self, job: Option<&'a JobDetail>) -> &'a str;

    /// 读取当前会话页面的简历投递入口状态。
    fn resume_state(&mut self) -> Result<ResumeState, anyhow::Error>;

    /// 响应对方明确索要简历的请求，投递附件简历。
    fn deliver_requested_resume<'a>(
        &'a mut self,
        config: &'a AppRuntimeConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = Result<bool, anyhow::Error>> + 'a>>;

    /// 模型主动决定投递简历（`ReplyAction::ReplyAndSendResume`），投递附件简历。
    fn deliver_proactive_resume<'a>(
        &'a mut self,
        config: &'a AppRuntimeConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = Result<bool, anyhow::Error>> + 'a>>;

    /// 发送模板命中产生的资源序列。
    fn send_template(&mut self, resources: Vec<ReplyResource>) -> Result<bool, anyhow::Error>;

    /// 发送模型生成的单条文本回复。
    fn send_text(&mut self, text: &str) -> Result<bool, anyhow::Error>;
}

/// 剥离外部副作用的运行时契约，生产环境使用 [`DefaultReplyRuntime`]，单测注入伪实现。
pub(crate) trait ReplyRuntime {
    fn find_history(&self, platform: &str, conversation_id: &str) -> Vec<ChatMessage>;
    fn upsert_messages(
        &self,
        platform: &str,
        conversation_id: &str,
        job_id: &str,
        fresh: &[ChatMessage],
    ) -> Result<(), String>;
    fn clear_unread(&self, job_id: &str);
    fn mark_rejected(&self, job: &JobDetail, platform: &str, ts_ms: i64);
    fn notify_incoming(&self, event: NotificationEvent, title: String, body: String);
    fn resolve_profile_config(
        &self,
        app_config: &AppRuntimeConfig,
        job: Option<&JobDetail>,
    ) -> Result<(AppRuntimeConfig, ResolutionSource), String>;
    fn schedule_auto_analysis(&self, job: &JobDetail, config: &AppRuntimeConfig);
    fn release_if_handled(&self, platform: &str, conversation_id: &str, messages: &[ChatMessage]);
    fn count_replies_within(
        &self,
        platform: &str,
        conversation_id: &str,
        window_hours: u64,
    ) -> usize;
    fn hold_for_review(
        &self,
        platform: &str,
        conversation_id: &str,
        draft: ReviewDraft,
        reason: ManualReviewReason,
        detail: String,
    );
    fn has_pending_resume_review(&self, platform: &str, conversation_id: &str) -> bool;
    fn mark_resume_sent(&self, job_id: &str);
    fn record_auto_send(
        &self,
        platform: &str,
        conversation_id: &str,
        job_id: &str,
        action: AutoReplyAction,
        chars: usize,
    );
    fn wait_before_reply<'a>(
        &'a self,
        polling_config: &'a ReplyPollingConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = bool> + 'a>>;
    fn decide_reply<'a>(
        &'a self,
        config: &'a AppRuntimeConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = Result<ReplyDecision, anyhow::Error>> + 'a>>;
    fn log_info(&self, message: &str) -> Result<(), anyhow::Error>;
    fn log_warning(&self, message: &str) -> Result<(), anyhow::Error>;
}

struct DefaultReplyRuntime;

impl ReplyRuntime for DefaultReplyRuntime {
    fn find_history(&self, platform: &str, conversation_id: &str) -> Vec<ChatMessage> {
        chat_message_dao::find_by_conversation(platform, conversation_id).unwrap_or_default()
    }

    fn upsert_messages(
        &self,
        platform: &str,
        conversation_id: &str,
        job_id: &str,
        fresh: &[ChatMessage],
    ) -> Result<(), String> {
        let key = chat_message_dao::ConversationKey {
            platform,
            conversation_id,
            job_id,
        };
        chat_message_dao::upsert_incremental(key, fresh)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn clear_unread(&self, job_id: &str) {
        crate::dao::sync_state_dao::clear_unread_for_job(job_id);
    }

    fn mark_rejected(&self, job: &JobDetail, platform: &str, ts_ms: i64) {
        let _ = company_history_dao::mark_rejected(
            &job.id,
            &job.company_name,
            platform,
            &job.title,
            ts_ms,
        );
    }

    fn notify_incoming(&self, event: NotificationEvent, title: String, body: String) {
        crate::notification::notify_current(event, title, body);
    }

    fn resolve_profile_config(
        &self,
        app_config: &AppRuntimeConfig,
        job: Option<&JobDetail>,
    ) -> Result<(AppRuntimeConfig, ResolutionSource), String> {
        profile_snapshot_dao::resolve_for_job(app_config, job)
    }

    fn schedule_auto_analysis(&self, job: &JobDetail, config: &AppRuntimeConfig) {
        auto_analysis::schedule(job, AnalysisTrigger::ReplyReceived, config);
    }

    fn release_if_handled(&self, platform: &str, conversation_id: &str, messages: &[ChatMessage]) {
        release_if_handled(platform, conversation_id, messages);
    }

    fn count_replies_within(
        &self,
        platform: &str,
        conversation_id: &str,
        window_hours: u64,
    ) -> usize {
        auto_reply_log_dao::count_replies_within(platform, conversation_id, window_hours)
            .unwrap_or(0)
    }

    fn hold_for_review(
        &self,
        platform: &str,
        conversation_id: &str,
        draft: ReviewDraft,
        reason: ManualReviewReason,
        detail: String,
    ) {
        hold_for_review(platform, conversation_id, draft, reason, detail);
    }

    fn has_pending_resume_review(&self, platform: &str, conversation_id: &str) -> bool {
        manual_review_dao::get(platform, conversation_id)
            .ok()
            .flatten()
            .is_some_and(|held| held.reason == ManualReviewReason::ResumeDelivery)
    }

    fn mark_resume_sent(&self, job_id: &str) {
        if job_id.is_empty() {
            return;
        }
        if let Some(mut job) = job_detail_dao::get_by_id(job_id).unwrap_or(None) {
            let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
            job.is_send_resume = true;
            job.resume_sent_at = Some(now.clone());
            job.updated_at = now;
            if let Err(error) = job_detail_dao::update(job_id, job) {
                let _ = logger::warning(format!("更新简历投递状态失败: {error}"));
            }
        }
    }

    fn record_auto_send(
        &self,
        platform: &str,
        conversation_id: &str,
        job_id: &str,
        action: AutoReplyAction,
        chars: usize,
    ) {
        record_auto_send(platform, conversation_id, job_id, action, chars);
    }

    fn wait_before_reply<'a>(
        &'a self,
        polling_config: &'a ReplyPollingConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = bool> + 'a>> {
        Box::pin(wait_before_reply(polling_config, context))
    }

    fn decide_reply<'a>(
        &'a self,
        config: &'a AppRuntimeConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = Result<ReplyDecision, anyhow::Error>> + 'a>> {
        Box::pin(async move {
            let outcome = AgentRunner::new(config)
                .with_cancel(is_job_task_stop_requested)
                .run(&ReplyDecisionTask::new(config, context))
                .await?;
            Ok(outcome.output)
        })
    }

    fn log_info(&self, message: &str) -> Result<(), anyhow::Error> {
        logger::info(message)
    }

    fn log_warning(&self, message: &str) -> Result<(), anyhow::Error> {
        logger::warning(message)
    }
}

/// 执行单个已打开会话的跨平台标准回复流程。
pub async fn execute_conversation_reply(
    app_runtime_config: &AppRuntimeConfig,
    input: ConversationReplyInput<'_>,
    adapter: &mut impl ReplyPlatformAdapter,
) -> Result<ReplyExecutionOutcome, anyhow::Error> {
    execute_conversation_reply_with(app_runtime_config, input, adapter, &DefaultReplyRuntime).await
}

pub(crate) async fn execute_conversation_reply_with(
    app_runtime_config: &AppRuntimeConfig,
    input: ConversationReplyInput<'_>,
    adapter: &mut impl ReplyPlatformAdapter,
    runtime: &impl ReplyRuntime,
) -> Result<ReplyExecutionOutcome, anyhow::Error> {
    let platform = input.platform;
    let platform_str = platform.as_str();
    let platform_label = platform_short_label(platform);
    let conversation_id = input.conversation_id;
    let display_label = input.display_label;

    // 历史必须在写库之前读，否则读回来的就是刚写进去的那一页
    let history = if input.persist_messages {
        runtime.find_history(platform_str, conversation_id)
    } else {
        Vec::new()
    };
    let history_mids: HashSet<i64> = history.iter().map(|message| message.mid).collect();
    let newest_received = input
        .fresh_messages
        .iter()
        .filter(|message| {
            message.received && (!input.persist_messages || !history_mids.contains(&message.mid))
        })
        .max_by_key(|message| (message.time, message.mid))
        .map(|message| (message.text.clone(), message.time));

    let messages = conversation::merge_messages(history, input.fresh_messages.clone());
    let job = adapter.resolve_job(&messages);
    let persist_job_id = adapter.record_job_id(job.as_ref()).to_string();

    if let Some(ref job) = job {
        runtime.clear_unread(&job.id);
    }

    if let Some((reply_text, reply_time)) = newest_received {
        if crate::command::job::is_explicit_rejection(&reply_text) {
            if let Some(ref job) = job {
                let ts = if reply_time > 0 {
                    reply_time
                } else {
                    chrono::Utc::now().timestamp_millis()
                };
                runtime.mark_rejected(job, platform_str, ts);
            }
        }
        let title = match job.as_ref() {
            Some(job) => format!("{platform_label} · {}（{}）", job.title, job.company_name),
            None => format!("{platform_label} · {display_label}"),
        };
        let event = incoming_reply_notification_event(&reply_text);
        runtime.notify_incoming(event, title, reply_text);
    }

    if input.persist_messages {
        if let Err(error) = runtime.upsert_messages(
            platform_str,
            conversation_id,
            &persist_job_id,
            &input.fresh_messages,
        ) {
            runtime.log_warning(&format!("{platform_label} 聊天记录保存失败: {error}"))?;
        }
    }

    let (conversation_config, source) = runtime
        .resolve_profile_config(app_runtime_config, job.as_ref())
        .map_err(anyhow::Error::msg)?;
    match source {
        ResolutionSource::Snapshot => {}
        ResolutionSource::CurrentProfile => {
            runtime.log_warning(&format!(
                "{platform_label} 会话的岗位方案快照缺失，按当前同名方案回复"
            ))?;
        }
        ResolutionSource::DefaultProfile => {
            runtime.log_warning(&format!(
                "{platform_label} 会话「{display_label}」没有可恢复的求职方案归属，按默认方案回复"
            ))?;
        }
    }

    // 登记要在自动回复的开关判断之前：对方回没回和这轮要不要自动回复是两件事，
    // 只开分析、不开自动回复也应该拿得到分析报告
    if let Some(ref job) = job {
        if messages.iter().any(|message| message.received) {
            runtime.schedule_auto_analysis(job, &conversation_config);
        }
    }

    if !conversation_config.replay_config.auto_reply_enabled() {
        runtime.log_info(&format!(
            "{platform_label} 会话所属求职方案的 LLM 回复与回复模板都未启用，跳过"
        ))?;
        return Ok(ReplyExecutionOutcome::AutoReplyDisabled);
    }

    let limits = ReplyLimits::from_config(&conversation_config.replay_config);

    // 用户在平台里自己回过之后，待办就该消掉，不必等他回应用里手工点一次
    runtime.release_if_handled(platform_str, conversation_id, &messages);

    let resume_state = adapter.resume_state()?;
    let auto_replies_in_window =
        runtime.count_replies_within(platform_str, conversation_id, limits.auto_reply_window_hours);

    let mut context = ConversationContext {
        platform,
        conversation_id: conversation_id.to_string(),
        job,
        messages,
        resume_state,
        auto_replies_in_window,
    };

    runtime.log_info(&format!(
        "{platform_label} 处理会话「{display_label}」（{} 条消息，简历入口：{}）",
        context.messages.len(),
        describe_resume_state(resume_state)
    ))?;

    match conversation::gate(&context, &limits) {
        GateVerdict::Skip(reason) => {
            runtime.log_info(&format!(
                "{platform_label} 会话「{display_label}」跳过：{reason}"
            ))?;
            return Ok(ReplyExecutionOutcome::Skipped(reason));
        }
        // 转人工就是不自动处理，连简历请求都留给用户自己拿主意
        GateVerdict::Escalate { reason, kind } => {
            runtime.log_warning(&format!(
                "{platform_label} 会话「{display_label}」转人工，未自动处理：{reason}"
            ))?;
            runtime.hold_for_review(
                platform_str,
                conversation_id,
                conversation::review_draft(context.job.as_ref(), &context.messages),
                kind,
                reason.clone(),
            );
            return Ok(ReplyExecutionOutcome::HeldForReview { reason, kind });
        }
        GateVerdict::Proceed => {}
    }

    let mut resume_delivered = false;
    if resume_delivery::explicit_request(&context) {
        if limits.dry_run {
            runtime.log_info("演练模式：识别到简历请求，正式运行时会选择附件并核对投递结果")?;
        } else if limits.allow_auto_send_resume {
            resume_delivered = adapter
                .deliver_requested_resume(&conversation_config, &context)
                .await?;
            if !resume_delivered {
                return Ok(ReplyExecutionOutcome::ResumeDeliveryPending);
            }
            let record_job_id = adapter.record_job_id(context.job.as_ref()).to_string();
            runtime.mark_resume_sent(&record_job_id);
            runtime.record_auto_send(
                platform_str,
                conversation_id,
                &record_job_id,
                AutoReplyAction::Resume,
                0,
            );
            context.resume_state = ResumeState::Unavailable;
            context.messages.push(ChatMessage {
                mid: 0,
                received: false,
                time: 0,
                from_name: String::new(),
                text: "系统执行结果：附件简历已发送，已由本次新增简历卡片确认。".into(),
            });
        }
    }

    match conversation::choose_route(&conversation_config.replay_config, &context) {
        // 用户显式配了正则和固定话术，说明这类消息他要的是稳定可预期的答复，
        // 不该每次再花额度让模型重新发挥一遍
        ReplyRoute::Template(hit) => {
            let rule = hit.display_name().to_string();
            let count = hit.resources.len();
            if !resume_delivered
                && hit
                    .resources
                    .iter()
                    .any(|resource| resume_delivery::claims_delivery(&resource.content))
            {
                let reason = "模板包含简历已发送，但本次投递尚未确认".to_string();
                runtime.hold_for_review(
                    platform_str,
                    conversation_id,
                    conversation::review_draft(context.job.as_ref(), &context.messages),
                    ManualReviewReason::ResumeDelivery,
                    reason.clone(),
                );
                return Ok(ReplyExecutionOutcome::HeldForReview {
                    reason,
                    kind: ManualReviewReason::ResumeDelivery,
                });
            }
            if limits.dry_run {
                runtime.log_info(&format!(
                    "[{platform_label} 演练] 命中回复规则「{rule}」，本应发送 {count} 条内容"
                ))?;
                return Ok(ReplyExecutionOutcome::DryRun);
            }
            if !runtime
                .wait_before_reply(&app_runtime_config.reply_polling_config, &context)
                .await
            {
                runtime.log_info(&format!(
                    "{platform_label} 等待发送时机时任务已停止，本条模板回复未发送"
                ))?;
                return Ok(ReplyExecutionOutcome::StoppedWhileWaiting);
            }
            // 固定话术不过发送前体检：那是给模型生成内容做的，
            // 拿它截断或否决用户写死的原话，只会让「固定回复」变得不固定
            match adapter.send_template(hit.resources) {
                Ok(true) => {
                    runtime.log_info(&format!(
                        "{platform_label} 已按回复规则「{rule}」发送 {count} 条内容"
                    ))?;
                    let record_job_id = adapter.record_job_id(context.job.as_ref()).to_string();
                    runtime.record_auto_send(
                        platform_str,
                        conversation_id,
                        &record_job_id,
                        AutoReplyAction::Template,
                        0,
                    );
                    return Ok(ReplyExecutionOutcome::SentTemplate { rule, count });
                }
                Ok(false) => {
                    runtime.log_warning(&format!(
                        "{platform_label} 按回复规则「{rule}」发送失败，未记录自动回复"
                    ))?;
                    return Ok(ReplyExecutionOutcome::SendFailed);
                }
                Err(error) => {
                    if should_abort_reply_round(&error) {
                        return Err(error);
                    }
                    runtime.log_warning(&format!(
                        "{platform_label} 模板回复发送失败，跳过该会话：{error}"
                    ))?;
                    return Ok(ReplyExecutionOutcome::SendFailed);
                }
            }
        }
        ReplyRoute::Skip(reason) => {
            runtime.log_info(&format!(
                "{platform_label} 会话「{display_label}」跳过：{reason}"
            ))?;
            return Ok(ReplyExecutionOutcome::Skipped(reason));
        }
        ReplyRoute::Decide => {}
    }

    let decision = match runtime.decide_reply(&conversation_config, &context).await {
        Ok(decision) => decision,
        Err(error) => {
            if should_abort_reply_round(&error) {
                return Err(error);
            }
            runtime.log_warning(&format!(
                "{platform_label} 回复决策失败，本轮不回复：{error}"
            ))?;
            return Ok(ReplyExecutionOutcome::DecisionFailed);
        }
    };

    let action = conversation::reconcile(&decision, context.resume_state, &limits);
    // 决策理由不含求职者隐私，可以完整记；正文不能记
    runtime.log_info(&format!(
        "{platform_label} 模型判断：{}（把握 {} 分）——{}",
        describe_action(action),
        decision.confidence,
        decision.reason
    ))?;

    if action == ReplyAction::Escalate {
        runtime.log_warning(&format!(
            "{platform_label} 模型建议转人工，已挂起等待人工处理：{}",
            decision.reason
        ))?;
        runtime.hold_for_review(
            platform_str,
            conversation_id,
            conversation::review_draft(context.job.as_ref(), &context.messages),
            ManualReviewReason::RiskKeyword,
            decision.reason.clone(),
        );
        return Ok(ReplyExecutionOutcome::HeldForReview {
            reason: decision.reason,
            kind: ManualReviewReason::RiskKeyword,
        });
    }

    if !action.needs_text() {
        return Ok(ReplyExecutionOutcome::Skipped(decision.reason));
    }

    let text = match conversation::vet_reply(&decision.reply, limits.max_reply_chars) {
        Ok(text) => text,
        Err(reason) => {
            let detail = format!("生成的回复未通过发送前体检：{reason}");
            runtime.log_warning(&format!(
                "{platform_label} 生成的回复未通过发送前体检，已放弃发送：{reason}"
            ))?;
            // 模型确实生成了内容，只是不能发。会话已经被点成已读，不挂起的话就彻底没人管了
            runtime.hold_for_review(
                platform_str,
                conversation_id,
                conversation::review_draft(context.job.as_ref(), &context.messages),
                ManualReviewReason::VetRejected,
                detail.clone(),
            );
            return Ok(ReplyExecutionOutcome::HeldForReview {
                reason: detail,
                kind: ManualReviewReason::VetRejected,
            });
        }
    };

    let claims_delivery = resume_delivery::claims_delivery(&text);

    if limits.dry_run {
        if action == ReplyAction::ReplyAndSendResume && !resume_delivered {
            runtime.log_info(&format!(
                "[{platform_label} 演练] 将主动投递附件简历并发送 {} 字回复，不实际投递",
                text.chars().count()
            ))?;
        } else if !resume_delivered && claims_delivery {
            runtime.log_info(&format!(
                "[{platform_label} 演练] 回复包含简历已发送表述但本次未投递简历，正式运行时将转人工处理"
            ))?;
        } else {
            runtime.log_info(&format!(
                "[{platform_label} 演练] 将发送 {} 字回复，不实际投递",
                text.chars().count()
            ))?;
        }
        return Ok(ReplyExecutionOutcome::DryRun);
    }

    if !runtime
        .wait_before_reply(&app_runtime_config.reply_polling_config, &context)
        .await
    {
        runtime.log_info(&format!(
            "{platform_label} 等待发送时机时任务已停止，本条回复未发送"
        ))?;
        return Ok(ReplyExecutionOutcome::StoppedWhileWaiting);
    }

    // 先提交并确认简历，之后才可发送“简历已发送”这类正文；投递未确认时不发文字
    match conversation::execute_proactive_resume_step(
        action,
        resume_delivered,
        claims_delivery,
        || adapter.deliver_proactive_resume(&conversation_config, &context),
    )
    .await?
    {
        ProactiveResumeOutcome::Proceed {
            resume_delivered_now,
        } => {
            if resume_delivered_now {
                let record_job_id = adapter.record_job_id(context.job.as_ref()).to_string();
                runtime.mark_resume_sent(&record_job_id);
                runtime.record_auto_send(
                    platform_str,
                    conversation_id,
                    &record_job_id,
                    AutoReplyAction::Resume,
                    0,
                );
                context.resume_state = ResumeState::Unavailable;
            }
        }
        ProactiveResumeOutcome::HoldForReview {
            reason,
            already_held,
        } => {
            runtime.log_warning(&reason)?;
            let has_pending_resume_review =
                already_held && runtime.has_pending_resume_review(platform_str, conversation_id);
            if !has_pending_resume_review {
                runtime.hold_for_review(
                    platform_str,
                    conversation_id,
                    conversation::review_draft(context.job.as_ref(), &context.messages),
                    ManualReviewReason::ResumeDelivery,
                    reason.clone(),
                );
            }
            return Ok(ReplyExecutionOutcome::HeldForReview {
                reason,
                kind: ManualReviewReason::ResumeDelivery,
            });
        }
    }

    // 正文含求职者隐私，日志只留字数
    match adapter.send_text(&text) {
        Ok(true) => {
            let chars = text.chars().count();
            runtime.log_info(&format!("{platform_label} 回复已发送（{chars} 字）"))?;
            let record_job_id = adapter.record_job_id(context.job.as_ref()).to_string();
            runtime.record_auto_send(
                platform_str,
                conversation_id,
                &record_job_id,
                AutoReplyAction::Reply,
                chars,
            );
            Ok(ReplyExecutionOutcome::SentReply { chars })
        }
        Ok(false) => {
            runtime.log_warning(&format!("{platform_label} 回复发送失败"))?;
            Ok(ReplyExecutionOutcome::SendFailed)
        }
        Err(error) => {
            if should_abort_reply_round(&error) {
                return Err(error);
            }
            runtime.log_warning(&format!(
                "{platform_label} 回复发送失败，跳过该会话：{error}"
            ))?;
            Ok(ReplyExecutionOutcome::SendFailed)
        }
    }
}

fn platform_short_label(platform: PlatformKind) -> &'static str {
    match platform {
        PlatformKind::Boss => "BOSS",
        PlatformKind::Liepin => "猎聘",
        PlatformKind::Job51 => "51job",
    }
}

pub(crate) fn describe_resume_state(state: ResumeState) -> &'static str {
    match state {
        ResumeState::Sendable => "可投递",
        ResumeState::RequestedByPeer => "对方索要中",
        ResumeState::Unavailable => "不可投递",
        ResumeState::Unknown => "未识别",
    }
}

pub(crate) fn describe_action(action: ReplyAction) -> &'static str {
    match action {
        ReplyAction::Reply => "回复",
        ReplyAction::ReplyAndSendResume => "回复并投递简历",
        ReplyAction::Skip => "不回复",
        ReplyAction::Escalate => "转人工",
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::{
        config::{default_app_config, ReplayResourceType, ReplyRegexRule, ReplyTemplate},
        rpa::error::RpaFlowError,
    };

    fn msg(mid: i64, received: bool, text: &str) -> ChatMessage {
        ChatMessage {
            mid,
            received,
            text: text.to_string(),
            time: mid * 1000,
            from_name: String::new(),
        }
    }

    fn text_resource(content: &str) -> ReplyResource {
        ReplyResource {
            resource_type: ReplayResourceType::Text,
            content: content.to_string(),
        }
    }

    struct FakeAdapter {
        job: Option<JobDetail>,
        fallback_job_id: String,
        resume_state: ResumeState,
        requested_resume_result: bool,
        proactive_resume_result: bool,
        send_template_result: RefCell<Option<Result<bool, anyhow::Error>>>,
        send_text_result: RefCell<Option<Result<bool, anyhow::Error>>>,
        events: RefCell<Vec<String>>,
    }

    impl FakeAdapter {
        fn new(job_id: &str) -> Self {
            Self {
                job: None,
                fallback_job_id: job_id.to_string(),
                resume_state: ResumeState::Unavailable,
                requested_resume_result: true,
                proactive_resume_result: true,
                send_template_result: RefCell::new(Some(Ok(true))),
                send_text_result: RefCell::new(Some(Ok(true))),
                events: RefCell::new(Vec::new()),
            }
        }
    }

    impl ReplyPlatformAdapter for FakeAdapter {
        fn resolve_job(&self, _messages: &[ChatMessage]) -> Option<JobDetail> {
            self.job.clone()
        }

        fn record_job_id<'a>(&'a self, job: Option<&'a JobDetail>) -> &'a str {
            job.map(|j| j.id.as_str()).unwrap_or(&self.fallback_job_id)
        }

        fn resume_state(&mut self) -> Result<ResumeState, anyhow::Error> {
            Ok(self.resume_state)
        }

        fn deliver_requested_resume<'a>(
            &'a mut self,
            _config: &'a AppRuntimeConfig,
            _context: &'a ConversationContext,
        ) -> Pin<Box<dyn Future<Output = Result<bool, anyhow::Error>> + 'a>> {
            let ok = self.requested_resume_result;
            self.events.borrow_mut().push("deliver_requested_resume".into());
            Box::pin(async move { Ok(ok) })
        }

        fn deliver_proactive_resume<'a>(
            &'a mut self,
            _config: &'a AppRuntimeConfig,
            _context: &'a ConversationContext,
        ) -> Pin<Box<dyn Future<Output = Result<bool, anyhow::Error>> + 'a>> {
            let ok = self.proactive_resume_result;
            self.events.borrow_mut().push("deliver_proactive_resume".into());
            Box::pin(async move { Ok(ok) })
        }

        fn send_template(&mut self, resources: Vec<ReplyResource>) -> Result<bool, anyhow::Error> {
            self.events
                .borrow_mut()
                .push(format!("send_template:{}", resources.len()));
            self.send_template_result
                .borrow_mut()
                .take()
                .unwrap_or(Ok(true))
        }

        fn send_text(&mut self, text: &str) -> Result<bool, anyhow::Error> {
            self.events
                .borrow_mut()
                .push(format!("send_text:{}", text.chars().count()));
            self.send_text_result
                .borrow_mut()
                .take()
                .unwrap_or(Ok(true))
        }
    }

    struct FakeRuntime {
        events: RefCell<Vec<String>>,
        wait_ok: bool,
        decision: RefCell<Option<Result<ReplyDecision, anyhow::Error>>>,
        held: RefCell<Vec<(ManualReviewReason, String)>>,
        auto_sends: RefCell<Vec<(AutoReplyAction, usize)>>,
        pending_resume_review: bool,
    }

    impl FakeRuntime {
        fn new() -> Self {
            Self {
                events: RefCell::new(Vec::new()),
                wait_ok: true,
                decision: RefCell::new(None),
                held: RefCell::new(Vec::new()),
                auto_sends: RefCell::new(Vec::new()),
                pending_resume_review: false,
            }
        }
    }

    impl ReplyRuntime for FakeRuntime {
        fn find_history(&self, _platform: &str, _conversation_id: &str) -> Vec<ChatMessage> {
            Vec::new()
        }

        fn upsert_messages(
            &self,
            _platform: &str,
            _conversation_id: &str,
            _job_id: &str,
            _fresh: &[ChatMessage],
        ) -> Result<(), String> {
            self.events.borrow_mut().push("upsert_messages".into());
            Ok(())
        }

        fn clear_unread(&self, _job_id: &str) {}

        fn mark_rejected(&self, _job: &JobDetail, _platform: &str, _ts_ms: i64) {
            self.events.borrow_mut().push("mark_rejected".into());
        }

        fn notify_incoming(&self, event: NotificationEvent, _title: String, _body: String) {
            self.events
                .borrow_mut()
                .push(format!("notify:{event:?}"));
        }

        fn resolve_profile_config(
            &self,
            app_config: &AppRuntimeConfig,
            _job: Option<&JobDetail>,
        ) -> Result<(AppRuntimeConfig, ResolutionSource), String> {
            Ok((app_config.clone(), ResolutionSource::Snapshot))
        }

        fn schedule_auto_analysis(&self, _job: &JobDetail, _config: &AppRuntimeConfig) {
            self.events.borrow_mut().push("auto_analysis".into());
        }

        fn release_if_handled(&self, _platform: &str, _conversation_id: &str, _messages: &[ChatMessage]) {}

        fn count_replies_within(
            &self,
            _platform: &str,
            _conversation_id: &str,
            _window_hours: u64,
        ) -> usize {
            0
        }

        fn hold_for_review(
            &self,
            _platform: &str,
            _conversation_id: &str,
            _draft: ReviewDraft,
            reason: ManualReviewReason,
            detail: String,
        ) {
            self.events
                .borrow_mut()
                .push(format!("hold:{reason:?}"));
            self.held.borrow_mut().push((reason, detail));
        }

        fn has_pending_resume_review(&self, _platform: &str, _conversation_id: &str) -> bool {
            self.pending_resume_review
        }

        fn mark_resume_sent(&self, _job_id: &str) {
            self.events.borrow_mut().push("mark_resume_sent".into());
        }

        fn record_auto_send(
            &self,
            _platform: &str,
            _conversation_id: &str,
            _job_id: &str,
            action: AutoReplyAction,
            chars: usize,
        ) {
            self.events
                .borrow_mut()
                .push(format!("record_auto_send:{action:?}:{chars}"));
            self.auto_sends.borrow_mut().push((action, chars));
        }

        fn wait_before_reply<'a>(
            &'a self,
            _polling_config: &'a ReplyPollingConfig,
            _context: &'a ConversationContext,
        ) -> Pin<Box<dyn Future<Output = bool> + 'a>> {
            let ok = self.wait_ok;
            self.events.borrow_mut().push("wait_before_reply".into());
            Box::pin(async move { ok })
        }

        fn decide_reply<'a>(
            &'a self,
            _config: &'a AppRuntimeConfig,
            _context: &'a ConversationContext,
        ) -> Pin<Box<dyn Future<Output = Result<ReplyDecision, anyhow::Error>> + 'a>> {
            let result = self
                .decision
                .borrow_mut()
                .take()
                .unwrap_or_else(|| Err(anyhow::anyhow!("no decision configured")));
            self.events.borrow_mut().push("decide_reply".into());
            Box::pin(async move { result })
        }

        fn log_info(&self, _message: &str) -> Result<(), anyhow::Error> {
            Ok(())
        }

        fn log_warning(&self, _message: &str) -> Result<(), anyhow::Error> {
            Ok(())
        }
    }

    fn run_async<F: Future>(fut: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(fut)
    }

    #[test]
    fn template_reply_waits_before_sending_and_records_only_on_confirmed_send() {
        let mut config = default_app_config();
        config.replay_config.enable_template_reply = true;
        config.replay_config.enable_llm = false;
        config.replay_config.dry_run = false;
        config.replay_config.templates = vec![ReplyTemplate {
            regex_rule: ReplyRegexRule {
                name: "面试邀约".into(),
                pattern: "面试".into(),
                limit: 2,
            },
            content: vec![text_resource("好的，时间方便沟通")],
        }];

        // Case 1: Confirmed send waits, sends, then records quota
        let mut adapter = FakeAdapter::new("job-1");
        let runtime = FakeRuntime::new();
        let outcome = run_async(execute_conversation_reply_with(
            &config,
            ConversationReplyInput {
                platform: PlatformKind::Boss,
                conversation_id: "job-1",
                display_label: "会话 job-1",
                fresh_messages: vec![msg(1, true, "下周方便面试吗")],
                persist_messages: true,
            },
            &mut adapter,
            &runtime,
        ))
        .unwrap();
        assert_eq!(
            outcome,
            ReplyExecutionOutcome::SentTemplate {
                rule: "面试邀约".into(),
                count: 1
            }
        );
        let rt_events = runtime.events.borrow();
        let wait_idx = rt_events.iter().position(|e| e == "wait_before_reply").unwrap();
        let record_idx = rt_events
            .iter()
            .position(|e| e == "record_auto_send:Template:0")
            .unwrap();
        assert!(wait_idx < record_idx);
        assert_eq!(adapter.events.borrow().as_slice(), ["send_template:1"]);

        // Case 2: Unconfirmed send (Ok(false)) must NOT record auto send
        let mut failed_adapter = FakeAdapter::new("job-2");
        *failed_adapter.send_template_result.borrow_mut() = Some(Ok(false));
        let failed_runtime = FakeRuntime::new();
        let failed_outcome = run_async(execute_conversation_reply_with(
            &config,
            ConversationReplyInput {
                platform: PlatformKind::Boss,
                conversation_id: "job-2",
                display_label: "会话 job-2",
                fresh_messages: vec![msg(1, true, "下周方便面试吗")],
                persist_messages: true,
            },
            &mut failed_adapter,
            &failed_runtime,
        ))
        .unwrap();
        assert_eq!(failed_outcome, ReplyExecutionOutcome::SendFailed);
        assert!(failed_runtime.auto_sends.borrow().is_empty());

        // Case 3: Dry run never waits or sends
        let mut dry_config = config.clone();
        dry_config.replay_config.dry_run = true;
        let mut dry_adapter = FakeAdapter::new("job-3");
        let dry_runtime = FakeRuntime::new();
        let dry_outcome = run_async(execute_conversation_reply_with(
            &dry_config,
            ConversationReplyInput {
                platform: PlatformKind::Liepin,
                conversation_id: "imid-3",
                display_label: "张女士",
                fresh_messages: vec![msg(1, true, "下周方便面试吗")],
                persist_messages: false,
            },
            &mut dry_adapter,
            &dry_runtime,
        ))
        .unwrap();
        assert_eq!(dry_outcome, ReplyExecutionOutcome::DryRun);
        assert!(dry_adapter.events.borrow().is_empty());
        assert!(!dry_runtime
            .events
            .borrow()
            .iter()
            .any(|e| e == "wait_before_reply"));
    }

    #[test]
    fn fatal_flow_error_from_platform_send_aborts_round_while_transient_error_skips() {
        let mut config = default_app_config();
        config.replay_config.enable_template_reply = false;
        config.replay_config.enable_llm = true;
        config.replay_config.dry_run = false;

        // Typed RiskVerification with "重新登录" copy must propagate Err to abort the round
        let mut adapter = FakeAdapter::new("imid-risk");
        *adapter.send_text_result.borrow_mut() = Some(Err(RpaFlowError::risk_verification(
            "猎聘安全验证弹窗拦截（滑块验证），已保留页面；请完成验证或重新登录后手动恢复任务",
        )));
        let runtime = FakeRuntime::new();
        *runtime.decision.borrow_mut() = Some(Ok(ReplyDecision {
            action: ReplyAction::Reply,
            reply: "您好，我对这个岗位非常感兴趣，期待进一步沟通。".into(),
            reason: "正常回复".into(),
            confidence: 90,
        }));

        let err = run_async(execute_conversation_reply_with(
            &config,
            ConversationReplyInput {
                platform: PlatformKind::Liepin,
                conversation_id: "imid-risk",
                display_label: "李女士",
                fresh_messages: vec![msg(1, true, "方便了解下岗位吗")],
                persist_messages: true,
            },
            &mut adapter,
            &runtime,
        ))
        .expect_err("fatal risk error must abort reply round");
        assert!(!crate::rpa::run_flow::is_auth_expired_error(&err));
        assert!(crate::rpa::run_flow::is_fatal_risk_or_auth_error(&err));
        assert!(runtime.auto_sends.borrow().is_empty());

        // Transient send error skips conversation without aborting round
        let mut transient_adapter = FakeAdapter::new("imid-ok");
        *transient_adapter.send_text_result.borrow_mut() =
            Some(Err(anyhow::anyhow!("消息发送失败：input-not-ready")));
        let transient_runtime = FakeRuntime::new();
        *transient_runtime.decision.borrow_mut() = Some(Ok(ReplyDecision {
            action: ReplyAction::Reply,
            reply: "您好，我对这个岗位很感兴趣。".into(),
            reason: "正常回复".into(),
            confidence: 88,
        }));
        let outcome = run_async(execute_conversation_reply_with(
            &config,
            ConversationReplyInput {
                platform: PlatformKind::Liepin,
                conversation_id: "imid-ok",
                display_label: "王女士",
                fresh_messages: vec![msg(1, true, "方便了解下岗位吗")],
                persist_messages: true,
            },
            &mut transient_adapter,
            &transient_runtime,
        ))
        .expect("transient send error should not abort round");
        assert_eq!(outcome, ReplyExecutionOutcome::SendFailed);
    }

    #[test]
    fn pii_vet_rejection_and_unconfirmed_proactive_resume_hold_for_review_without_sending() {
        let mut config = default_app_config();
        config.replay_config.enable_template_reply = false;
        config.replay_config.enable_llm = true;
        config.replay_config.enable_auto_send_resume = true;
        config.replay_config.dry_run = false;

        // PII leak in LLM reply -> VetRejected, never calls send_text
        let mut pii_adapter = FakeAdapter::new("job-pii");
        let pii_runtime = FakeRuntime::new();
        *pii_runtime.decision.borrow_mut() = Some(Ok(ReplyDecision {
            action: ReplyAction::Reply,
            reply: "好的，我的手机号是 13812345678，随时联系我。".into(),
            reason: "回复联系方式".into(),
            confidence: 95,
        }));
        let pii_outcome = run_async(execute_conversation_reply_with(
            &config,
            ConversationReplyInput {
                platform: PlatformKind::Boss,
                conversation_id: "job-pii",
                display_label: "会话 job-pii",
                fresh_messages: vec![msg(1, true, "岗位感兴趣吗")],
                persist_messages: true,
            },
            &mut pii_adapter,
            &pii_runtime,
        ))
        .unwrap();
        assert!(matches!(
            pii_outcome,
            ReplyExecutionOutcome::HeldForReview {
                kind: ManualReviewReason::VetRejected,
                ..
            }
        ));
        assert!(pii_adapter.events.borrow().is_empty());

        // Proactive resume fails -> holds for review, never sends text claiming delivery
        let mut resume_adapter = FakeAdapter::new("job-res");
        resume_adapter.resume_state = ResumeState::Sendable;
        resume_adapter.proactive_resume_result = false;
        let resume_runtime = FakeRuntime::new();
        *resume_runtime.decision.borrow_mut() = Some(Ok(ReplyDecision {
            action: ReplyAction::ReplyAndSendResume,
            reply: "您好，附件简历已发送，请查收。".into(),
            reason: "主动投递".into(),
            confidence: 92,
        }));
        let resume_outcome = run_async(execute_conversation_reply_with(
            &config,
            ConversationReplyInput {
                platform: PlatformKind::Boss,
                conversation_id: "job-res",
                display_label: "会话 job-res",
                fresh_messages: vec![msg(1, true, "方便聊聊吗")],
                persist_messages: true,
            },
            &mut resume_adapter,
            &resume_runtime,
        ))
        .unwrap();
        assert!(matches!(
            resume_outcome,
            ReplyExecutionOutcome::HeldForReview {
                kind: ManualReviewReason::ResumeDelivery,
                ..
            }
        ));
        assert_eq!(
            resume_adapter.events.borrow().as_slice(),
            ["deliver_proactive_resume"]
        );
    }

    #[test]
    fn describe_helpers_cover_every_variant() {
        for state in [
            ResumeState::Sendable,
            ResumeState::RequestedByPeer,
            ResumeState::Unavailable,
            ResumeState::Unknown,
        ] {
            assert!(!describe_resume_state(state).is_empty());
        }
        for action in [
            ReplyAction::Reply,
            ReplyAction::ReplyAndSendResume,
            ReplyAction::Skip,
            ReplyAction::Escalate,
        ] {
            assert!(!describe_action(action).is_empty());
        }
    }
}
