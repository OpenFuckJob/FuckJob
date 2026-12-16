use std::{collections::HashSet, time::Duration};

use anyhow::{anyhow, Context};
use rust_drission::utils::sleep_random_ms;

use crate::{
    agent::{tasks::ReplyDecisionTask, AgentRunner},
    auto_analysis,
    browser,
    config::{AnalysisTrigger, AppRuntimeConfig},
    dao::{
        auto_reply_log_dao, chat_message_dao, job_detail_dao,
        model::{AutoReplyAction, ManualReviewReason},
        profile_snapshot_dao,
    },
    logger,
    rpa::{
        boss::{
            handler::{
                actions::BossActions,
                chat_list::{self, ListState},
                send_messages,
            },
            model::{ChatMessage, UnreadChat},
            BOSS_CHAT_URL,
        },
        conversation::{
            self, ConversationActions, ConversationContext, GateVerdict, ProactiveResumeOutcome,
            ReplyAction, ReplyLimits, ReplyRoute, ResumeState,
        },
        reply_effects::{
            hold_for_review, incoming_reply_notification_event, record_auto_send,
            release_if_handled, wait_before_reply,
        },
        run_flow::{is_job_task_stop_requested, should_abort_reply_round, PlatformKind},
    },
};

const PLATFORM: &str = "boss";
const CONVERSATION_PACKET_TIMEOUT: Duration = Duration::from_secs(10);
const BOSS_DATA_GRACE_AFTER_HISTORY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeekChatPacketKind {
    HistoryMsg,
    BossData,
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum ConversationPackets {
    Ready {
        boss_data: Option<String>,
        history_body: Option<Vec<u8>>,
    },
    HistoryTimeout,
}

fn classify_geek_packet_url(url: &str) -> GeekChatPacketKind {
    if url.contains("zpchat/geek/historyMsg") {
        GeekChatPacketKind::HistoryMsg
    } else if url.contains("zpchat/geek/getBossData") {
        GeekChatPacketKind::BossData
    } else {
        GeekChatPacketKind::Other
    }
}

fn drain_stale_chat_packets(listener: &rust_drission::Listener) -> Result<(), anyhow::Error> {
    while listener
        .try_recv()
        .context("清空 BOSS 沟通监听积压包失败")?
        .is_some()
    {}
    Ok(())
}

fn collect_conversation_packets(
    listener: &rust_drission::Listener,
) -> Result<ConversationPackets, anyhow::Error> {
    collect_conversation_packets_with(
        CONVERSATION_PACKET_TIMEOUT,
        BOSS_DATA_GRACE_AFTER_HISTORY,
        |timeout| {
            listener
                .wait(timeout)
                .context("监听 BOSS 沟通数据包失败")
                .map(|maybe| {
                    maybe.map(|packet| {
                        let url = if !packet.response.url.is_empty() {
                            packet.response.url
                        } else {
                            packet.request.url
                        };
                        (url, packet.body, packet.is_failed)
                    })
                })
        },
    )
}

fn collect_conversation_packets_with<F>(
    total_timeout: Duration,
    boss_data_grace: Duration,
    mut recv_next: F,
) -> Result<ConversationPackets, anyhow::Error>
where
    F: FnMut(Duration) -> Result<Option<(String, Option<Vec<u8>>, bool)>, anyhow::Error>,
{
    let overall_deadline = std::time::Instant::now() + total_timeout;
    let mut boss_data: Option<String> = None;
    let mut boss_data_seen = false;
    let mut history_packet: Option<Option<Vec<u8>>> = None;
    let mut boss_data_deadline: Option<std::time::Instant> = None;

    loop {
        if history_packet.is_some() && boss_data_seen {
            break;
        }
        let now = std::time::Instant::now();
        let effective_deadline = match boss_data_deadline {
            Some(grace_deadline) => overall_deadline.min(grace_deadline),
            None => overall_deadline,
        };
        let Some(remaining) = effective_deadline.checked_duration_since(now) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let Some((url, body, is_failed)) = recv_next(remaining)? else {
            break;
        };
        if is_failed {
            continue;
        }
        match classify_geek_packet_url(&url) {
            GeekChatPacketKind::BossData => {
                if !boss_data_seen {
                    boss_data_seen = true;
                    boss_data = body.and_then(|bytes| String::from_utf8(bytes).ok());
                }
            }
            GeekChatPacketKind::HistoryMsg => {
                if history_packet.is_none() {
                    history_packet = Some(body);
                    if !boss_data_seen {
                        boss_data_deadline = Some(std::time::Instant::now() + boss_data_grace);
                    }
                }
            }
            GeekChatPacketKind::Other => {}
        }
    }

    match history_packet {
        Some(history_body) => Ok(ConversationPackets::Ready {
            boss_data,
            history_body,
        }),
        None => Ok(ConversationPackets::HistoryTimeout),
    }
}

pub async fn reply_unread(
    app_runtime_config: &AppRuntimeConfig,
) -> Result<Vec<UnreadChat>, anyhow::Error> {
    let app_runtime_config = app_runtime_config.clone();
    browser::with_new_tab(|page| {
        Box::pin(async move { reply_unread_on_page(page, &app_runtime_config).await })
    })
    .await
}

/// Process BOSS unread conversations on a caller-owned task tab.
pub async fn reply_unread_on_page(
    page: &rust_drission::Page,
    app_runtime_config: &AppRuntimeConfig,
) -> Result<Vec<UnreadChat>, anyhow::Error> {
    let app_runtime_config = app_runtime_config.clone();
    ensure_chat_page(page)?;
    // 整轮未读复用单个 CDP 监听器，避免循环内每条会话新建 Listener 导致后台线程与 WebSocket 永久泄漏
    let chat_listener = page
        .listen_url("zpchat/geek/")
        .context("启动 BOSS 沟通消息监听失败")?;

    // 每轮重新拉一次未读列表再处理一个会话。两个原因：点开会话会让它变已读、
    // 从未读列表消失，整列 DOM 跟着重排，一次性取出的卡片快照从第二个起就指向
    // 了脱离文档的节点，点了不报错也不生效；而列表本身是分页的，处理掉几个之后
    // 后面的才会补上来。handled 只是最后一道防线，兜住「处理完仍赖在列表里」的
    // 会话，免得同一张卡片被无限重试
    let mut handled: HashSet<String> = HashSet::new();
    // 我方 uid 一轮内不变，跨会话攒着用，见 [`MessageDirection`]
    let mut direction = MessageDirection::default();
    // 未读堆积时不能一口气全处理完：单轮耗时一旦超过轮询间隔，
    // 后面每一轮都在追赶上一轮的尾巴，节奏彻底乱掉。剩下的留给下一轮
    let max_per_round = app_runtime_config
        .reply_polling_config
        .max_conversations_per_round
        .max(1);
    loop {
        crate::rpa::resume_delivery::cleanup(page, PLATFORM)?;
        if is_job_task_stop_requested() {
            logger::info("沟通任务已结束")?;
            return Ok(Vec::new());
        }

        if handled.len() >= max_per_round {
            logger::info(format!(
                "本轮已处理 {max_per_round} 个会话，达到单轮上限，其余留待下一轮"
            ))?;
            break;
        }

        let cards = match chat_list::reload_label(page, "未读", Duration::from_secs(15))? {
            ListState::Empty => {
                logger::info("没有未读消息")?;
                break;
            }
            ListState::Unknown => {
                logger::warning(
                    "未读列表既没出现会话卡片也没出现空态提示，状态无法判定，本次跳过",
                )?;
                break;
            }
            ListState::Cards(cards) => cards,
        };

        // 列表分页加载，渲染出来的往往少于总数；标签上的计数才是真实剩余量
        let remaining = chat_list::selected_count(page)?.unwrap_or(cards.len());
        logger::info(format!("当前未读会话数: {remaining}"))?;

        let mut pending = None;
        for card in cards.iter() {
            let key = chat_list::conversation_key(card)?;
            if !key.is_empty() && !handled.contains(&key) {
                pending = Some((card, key));
                break;
            }
        }
        let Some((user_card_ele, key)) = pending else {
            logger::warning(format!(
                "未读列表里这 {} 个会话本轮都已处理过却仍未消失，结束本轮",
                cards.len()
            ))?;
            break;
        };
        handled.insert(key.clone());

        drain_stale_chat_packets(&chat_listener)?;
        user_card_ele.click()?;
        sleep_random_ms(500, 800);

        let (boss_data, history_body) = match collect_conversation_packets(&chat_listener) {
            Ok(ConversationPackets::Ready {
                boss_data,
                history_body,
            }) => (boss_data, history_body),
            Ok(ConversationPackets::HistoryTimeout) => {
                logger::warning("等待 historyMsg 响应超时，跳过")?;
                continue;
            }
            Err(e) => {
                if should_abort_reply_round(&e) {
                    return Err(e);
                }
                logger::warning(format!("监听 BOSS 沟通消息失败: {e}，跳过"))?;
                continue;
            }
        };
        let job_id = boss_data.as_deref().and_then(parse_encrypt_job_id);
        if let Some(id) = job_id.as_deref() {
            crate::dao::sync_state_dao::clear_unread_for_job(id);
        }

        let Some(body_bytes) = history_body else {
            logger::warning("historyMsg 响应 body 为空，跳过")?;
            continue;
        };
        let body_str = String::from_utf8(body_bytes).context("historyMsg 响应非 UTF-8 编码")?;
        let fresh = parse_chat_messages(&body_str, &mut direction)?;

        // 普通单会话失败不中断整轮，但断连、登录失效、风控验证或平台日上限必须立即向上透传
        if let Err(error) = handle_conversation(
            page,
            &app_runtime_config,
            job_id.as_deref(),
            &key,
            fresh,
            boss_data.as_deref(),
        )
        .await
        {
            if should_abort_reply_round(&error) {
                return Err(error);
            }
            logger::warning(format!("处理会话失败，跳过该会话继续：{error}"))?;
        }

        sleep_random_ms(3000, 5000);
    }
    Ok(Vec::new())
}

trait ChatPageDriver {
    fn labels_ready(&mut self) -> Result<bool, anyhow::Error>;
    fn navigate(&mut self) -> Result<(), anyhow::Error>;
    fn wait_until_ready(&mut self) -> Result<(), anyhow::Error>;
    fn info(&mut self, message: &str) -> Result<(), anyhow::Error>;
    fn warning(&mut self, message: &str) -> Result<(), anyhow::Error>;
}

struct BrowserChatPageDriver<'a> {
    page: &'a rust_drission::Page,
}

impl ChatPageDriver for BrowserChatPageDriver<'_> {
    fn labels_ready(&mut self) -> Result<bool, anyhow::Error> {
        chat_list::is_chat_page_ready(self.page).context("探测 BOSS 沟通页状态失败")
    }

    fn navigate(&mut self) -> Result<(), anyhow::Error> {
        browser::navigate_with_retry(self.page, BOSS_CHAT_URL, 2)
            .context("打开 BOSS 沟通页面失败")
    }

    fn wait_until_ready(&mut self) -> Result<(), anyhow::Error> {
        chat_list::wait_for_chat_page(self.page, Duration::from_secs(45))
    }

    fn info(&mut self, message: &str) -> Result<(), anyhow::Error> {
        logger::info(message)
    }

    fn warning(&mut self, message: &str) -> Result<(), anyhow::Error> {
        logger::warning(message)
    }
}

/// 优先复用 owned tab 中已经就绪的沟通页。只有分类标签不存在时才冷导航；
/// 首次等待失败后再做一次受控恢复，第二次仍失败就把两次上下文一起返回。
fn ensure_chat_page(page: &rust_drission::Page) -> Result<(), anyhow::Error> {
    ensure_chat_page_with(&mut BrowserChatPageDriver { page })
}

fn ensure_chat_page_with(driver: &mut impl ChatPageDriver) -> Result<(), anyhow::Error> {
    if driver.labels_ready()? {
        driver.info("沟通页面已就绪，复用当前页面")?;
        return Ok(());
    }

    driver.info("正在打开沟通页面")?;
    driver.navigate()?;
    match driver.wait_until_ready() {
        Ok(()) => Ok(()),
        Err(first_error) => {
            driver.warning(&format!(
                "沟通页面首次加载未就绪，执行一次受控恢复：{first_error:#}"
            ))?;

            if let Err(recovery_navigation_error) = driver.navigate() {
                return Err(anyhow!(
                    "BOSS 沟通页恢复失败；首次等待：{first_error:#}；恢复导航：{recovery_navigation_error:#}"
                ));
            }

            driver.wait_until_ready().map_err(|recovery_error| {
                anyhow!(
                    "BOSS 沟通页两次加载均未就绪；首次等待：{first_error:#}；恢复等待：{recovery_error:#}"
                )
            })
        }
    }
}

/// 处理单个已打开的会话。
///
/// 顺序上有两处是刻意安排的：
/// 一是先读完消息再处理简历请求，这样「对方索要简历」这条本身也进上下文，
/// 模型回复时知道刚刚同意过；
/// 二是先读简历入口状态再决定动作，绝不先点了按钮再看发生了什么。
async fn handle_conversation(
    page: &rust_drission::Page,
    app_runtime_config: &AppRuntimeConfig,
    job_id: Option<&str>,
    card_key: &str,
    fresh: Vec<ChatMessage>,
    boss_data: Option<&str>,
) -> Result<(), anyhow::Error> {
    let Some(job_id) = job_id else {
        // 拿不到 jobId 就没有稳定的会话标识，落库和历史合并都无从谈起。
        // 这种会话交给「读取聊天消息」任务补齐，不在这里猜。
        //
        // 但消息已经被点成已读了，就这么放着等于把它从手机上的未读里抹掉却没人回。
        // 卡片自己的标识足够在待办列表里定位到这个会话，用它挂起——只用于挂待办，
        // 不能拿来当聊天记录的主键，那会和正常路径的 jobId 主键格式撞成两份记录
        logger::warning("未获取到 jobId，本会话挂起等待人工处理")?;
        hold_for_review(
            PLATFORM,
            card_key,
            conversation::review_draft(None, &fresh),
            ManualReviewReason::MissingJobId,
            "会话标识读取失败，自动回复无法进行".to_string(),
        );
        return Ok(());
    };

    let key = chat_message_dao::ConversationKey {
        platform: PLATFORM,
        conversation_id: job_id,
        job_id,
    };
    // 历史必须在写库之前读，否则读回来的就是刚写进去的那一页
    let history = chat_message_dao::find_by_conversation(PLATFORM, job_id).unwrap_or_default();
    let history_mids: HashSet<i64> = history.iter().map(|message| message.mid).collect();
    let newest_received = fresh
        .iter()
        .filter(|message| message.received && !history_mids.contains(&message.mid))
        .max_by_key(|message| (message.time, message.mid))
        .map(|message| (message.text.clone(), message.time));
    if let Err(error) = chat_message_dao::upsert_incremental(key, &fresh) {
        logger::warning(format!("保存聊天记录失败: {error}"))?;
    }
    let messages = conversation::merge_messages(history, fresh);

    let job = job_detail_dao::find_by_platform_job_id(PLATFORM, job_id)
        .ok()
        .flatten()
        .or_else(|| boss_data.and_then(|body| super::sync_chat_history::live_job_context(job_id, body)));
    if let Some((reply_text, reply_time)) = newest_received {
        if crate::command::job::is_explicit_rejection(&reply_text) {
            if let Some(ref job) = job {
                let ts = if reply_time > 0 {
                    reply_time
                } else {
                    chrono::Utc::now().timestamp_millis()
                };
                let _ = crate::dao::company_history_dao::mark_rejected(
                    &job.id,
                    &job.company_name,
                    PLATFORM,
                    &job.title,
                    ts,
                );
            }
        }
        let title = match job.as_ref() {
            Some(job) => format!("BOSS · {}（{}）", job.title, job.company_name),
            None => format!("BOSS · 会话 {job_id}"),
        };
        let event = incoming_reply_notification_event(&reply_text);
        crate::notification::notify_current(event, title, reply_text);
    }
    let (conversation_config, source) =
        profile_snapshot_dao::resolve_for_job(app_runtime_config, job.as_ref())
            .map_err(anyhow::Error::msg)?;
    match source {
        profile_snapshot_dao::ResolutionSource::Snapshot => {}
        profile_snapshot_dao::ResolutionSource::CurrentProfile => {
            logger::warning("岗位方案快照缺失，按当前同名方案回复")?;
        }
        profile_snapshot_dao::ResolutionSource::DefaultProfile => {
            logger::warning("会话没有可恢复的求职方案归属，按默认方案回复")?;
        }
    }

    // 登记要在自动回复的开关判断之前：对方回没回和这轮要不要自动回复是两件事，
    // 只开分析、不开自动回复也应该拿得到分析报告
    if let Some(job) = job.as_ref() {
        if messages.iter().any(|message| message.received) {
            auto_analysis::schedule(job, AnalysisTrigger::ReplyReceived, &conversation_config);
        }
    }

    if !conversation_config.replay_config.auto_reply_enabled() {
        logger::info("该会话所属求职方案的 LLM 回复与回复模板都未启用，跳过")?;
        return Ok(());
    }

    let actions = BossActions;
    let limits = ReplyLimits::from_config(&conversation_config.replay_config);

    // 用户在平台里自己回过之后，待办就该消掉，不必等他回应用里手工点一次
    release_if_handled(PLATFORM, job_id, &messages);

    let resume_state = actions.resume_state(page)?;

    // 查不到流水按 0 算：节流数据缺失不该让整个会话卡死，
    // 最坏后果是多回一条，比该回的不回轻得多
    let auto_replies_in_window = auto_reply_log_dao::count_replies_within(
        PLATFORM,
        job_id,
        limits.auto_reply_window_hours,
    )
    .unwrap_or(0);

    let mut context = ConversationContext {
        platform: PlatformKind::Boss,
        conversation_id: job_id.to_string(),
        job,
        messages,
        resume_state,
        auto_replies_in_window,
    };

    logger::info(format!(
        "处理会话（{} 条消息，简历入口：{}）",
        context.messages.len(),
        describe_resume_state(resume_state)
    ))?;

    match conversation::gate(&context, &limits) {
        GateVerdict::Skip(reason) => {
            logger::info(format!("本会话跳过：{reason}"))?;
            return Ok(());
        }
        GateVerdict::Escalate { reason, kind } => {
            logger::warning(format!("本会话转人工，未自动处理：{reason}"))?;
            hold_for_review(
                PLATFORM,
                job_id,
                conversation::review_draft(context.job.as_ref(), &context.messages),
                kind,
                reason,
            );
            return Ok(());
        }
        GateVerdict::Proceed => {}
    }

    let mut resume_delivered = false;
    if crate::rpa::resume_delivery::explicit_request(&context) {
        if limits.dry_run {
            logger::info("演练模式：识别到简历请求，正式运行时会选择附件并核对投递结果")?;
        } else if limits.allow_auto_send_resume {
            resume_delivered = crate::rpa::resume_delivery::deliver(
                page, PLATFORM, conversation_config.resume_config.boss_attachment_resume_name.as_deref(),
                &conversation_config, &context,
            ).await?;
            if !resume_delivered { return Ok(()); }
            mark_resume_sent(job_id);
            record_auto_send(PLATFORM, job_id, job_id, AutoReplyAction::Resume, 0);
            context.resume_state = ResumeState::Unavailable;
            context.messages.push(crate::rpa::common::ChatMessage {
                mid: 0, received: false, time: 0, from_name: String::new(),
                text: "系统执行结果：附件简历已发送，已由本次新增简历卡片确认。".into(),
            });
        }
    }

    match conversation::choose_route(&conversation_config.replay_config, &context) {
        // 用户显式配了正则和固定话术，说明这类消息他要的是稳定可预期的答复，
        // 不该每次再花额度让模型重新发挥一遍
        ReplyRoute::Template(hit) => {
            let rule = hit.display_name();
            let count = hit.resources.len();
            if !resume_delivered && hit.resources.iter().any(|resource|
                crate::rpa::resume_delivery::claims_delivery(&resource.content)) {
                hold_for_review(PLATFORM, job_id, conversation::review_draft(context.job.as_ref(), &context.messages),
                    ManualReviewReason::ResumeDelivery, "模板包含简历已发送，但本次投递尚未确认".into());
                return Ok(());
            }
            if limits.dry_run {
                logger::info(format!(
                    "[演练] 命中回复规则「{rule}」，本应发送 {count} 条内容"
                ))?;
                return Ok(());
            }
            if !wait_before_reply(&app_runtime_config.reply_polling_config, &context).await {
                logger::info("等待发送时机时任务已停止，本条模板回复未发送")?;
                return Ok(());
            }
            // 固定话术不过发送前体检：那是给模型生成内容做的，
            // 拿它截断或否决用户写死的原话，只会让「固定回复」变得不固定
            if !send_messages(page, hit.resources)? {
                logger::warning(format!("按回复规则「{rule}」发送失败，未记录自动回复"))?;
                return Ok(());
            }
            logger::info(format!("已按回复规则「{rule}」发送 {count} 条内容"))?;
            record_auto_send(PLATFORM, job_id, job_id, AutoReplyAction::Template, 0);
            return Ok(());
        }
        ReplyRoute::Skip(reason) => {
            logger::info(format!("本会话跳过：{reason}"))?;
            return Ok(());
        }
        ReplyRoute::Decide => {}
    }

    let outcome = AgentRunner::new(&conversation_config)
        .with_cancel(is_job_task_stop_requested)
        .run(&ReplyDecisionTask::new(&conversation_config, &context))
        .await?;
    let decision = outcome.output;
    let action = conversation::reconcile(&decision, context.resume_state, &limits);

    // 决策理由不含求职者隐私，可以完整记；正文不能记
    logger::info(format!(
        "模型判断：{}（把握 {} 分）——{}",
        describe_action(action),
        decision.confidence,
        decision.reason
    ))?;

    if action == ReplyAction::Escalate {
        logger::warning(format!(
            "模型建议转人工，已挂起等待人工处理：{}",
            decision.reason
        ))?;
        hold_for_review(
            PLATFORM,
            job_id,
            conversation::review_draft(context.job.as_ref(), &context.messages),
            ManualReviewReason::RiskKeyword,
            decision.reason,
        );
        return Ok(());
    }

    if !action.needs_text() {
        return Ok(());
    }

    let text = match conversation::vet_reply(&decision.reply, limits.max_reply_chars) {
        Ok(text) => text,
        Err(reason) => {
            logger::warning(format!("生成的回复未通过发送前体检，已放弃发送：{reason}"))?;
            // 模型确实生成了内容，只是不能发。会话已经被点成已读，
            // 不挂起的话这条消息就彻底没人管了
            hold_for_review(
                PLATFORM,
                job_id,
                conversation::review_draft(context.job.as_ref(), &context.messages),
                ManualReviewReason::VetRejected,
                format!("生成的回复未通过发送前体检：{reason}"),
            );
            return Ok(());
        }
    };

    let claims_delivery = crate::rpa::resume_delivery::claims_delivery(&text);

    if limits.dry_run {
        if action == ReplyAction::ReplyAndSendResume && !resume_delivered {
            logger::info(format!(
                "[演练] 将主动投递附件简历并发送 {} 字回复，不实际投递",
                text.chars().count()
            ))?;
        } else if !resume_delivered && claims_delivery {
            logger::info("[演练] 回复包含简历已发送表述但本次未投递简历，正式运行时将转人工处理")?;
        } else {
            logger::info(format!(
                "[演练] 将发送 {} 字回复，不实际投递",
                text.chars().count()
            ))?;
        }
        return Ok(());
    }

    if !wait_before_reply(&app_runtime_config.reply_polling_config, &context).await {
        logger::info("等待发送时机时任务已停止，本条回复未发送")?;
        return Ok(());
    }

    match conversation::execute_proactive_resume_step(
        action,
        resume_delivered,
        claims_delivery,
        || {
            crate::rpa::resume_delivery::deliver_proactive(
                page,
                PLATFORM,
                conversation_config
                    .resume_config
                    .boss_attachment_resume_name
                    .as_deref(),
                &conversation_config,
                &context,
            )
        },
    )
    .await?
    {
        ProactiveResumeOutcome::Proceed {
            resume_delivered_now,
        } => {
            if resume_delivered_now {
                mark_resume_sent(job_id);
                record_auto_send(PLATFORM, job_id, job_id, AutoReplyAction::Resume, 0);
                context.resume_state = ResumeState::Unavailable;
            }
        }
        ProactiveResumeOutcome::HoldForReview {
            reason,
            already_held,
        } => {
            logger::warning(&reason)?;
            let has_pending_resume_review = already_held
                && crate::dao::manual_review_dao::get(PLATFORM, job_id)
                    .ok()
                    .flatten()
                    .is_some_and(|held| held.reason == ManualReviewReason::ResumeDelivery);
            if !has_pending_resume_review {
                hold_for_review(
                    PLATFORM,
                    job_id,
                    conversation::review_draft(context.job.as_ref(), &context.messages),
                    ManualReviewReason::ResumeDelivery,
                    reason,
                );
            }
            return Ok(());
        }
    }

    if !actions.send_text(page, &text)? {
        logger::warning("回复发送失败")?;
        return Ok(());
    }
    logger::info(format!("回复已发送（{} 字）", text.chars().count()))?;
    record_auto_send(PLATFORM, job_id, job_id, AutoReplyAction::Reply, text.chars().count());

    Ok(())
}

fn describe_resume_state(state: ResumeState) -> &'static str {
    match state {
        ResumeState::Sendable => "可投递",
        ResumeState::RequestedByPeer => "对方索要中",
        ResumeState::Unavailable => "不可投递",
        ResumeState::Unknown => "未识别",
    }
}

fn describe_action(action: ReplyAction) -> &'static str {
    match action {
        ReplyAction::Reply => "回复",
        ReplyAction::ReplyAndSendResume => "回复并投递简历",
        ReplyAction::Skip => "不回复",
        ReplyAction::Escalate => "转人工",
    }
}

/// 跨会话累积的收发方判定线索。
///
/// 招聘者 uid 只挂在 `body.type == 8` 的岗位卡片消息上，而这条消息未必落在本次
/// 拉取的分页里。缺了它就无从区分收发，旧实现一律当成对方发来，整段会话在沟通
/// 记录里会全部挤到左侧——实测 467 个会话里有 6 个这样，且都是聊得最久的。
///
/// 但「我方 uid」在一轮任务里是不变的：只要有任意一个会话拿到了招聘者 uid，
/// 剩下的 uid 必然是自己（BOSS 会话都是一对一）。把它记下来往后传，缺岗位卡片
/// 的会话就能反着判。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MessageDirection {
    self_uid: Option<i64>,
}

impl MessageDirection {
    /// 已知招聘者 uid 时，同一会话里另一个 uid 就是自己。
    ///
    /// 收发两侧都要看：只有招聘者单方发言的会话，`from` 里挑不出自己，
    /// 但每条消息的 `to` 都指向自己。
    fn learn(&mut self, boss_uid: i64, counterpart: Option<i64>) {
        if self.self_uid.is_some() {
            return;
        }
        if let Some(uid) = counterpart.filter(|uid| *uid != boss_uid) {
            self.self_uid = Some(uid);
        }
    }

    /// `true` 表示招聘者发来的消息，`false` 表示自己发出的。
    fn is_received(&self, boss_uid: Option<i64>, from_uid: Option<i64>) -> bool {
        match (boss_uid, from_uid, self.self_uid) {
            (Some(boss), Some(from), _) => from == boss,
            // 缺岗位卡片时退回「我方 uid」反推
            (None, Some(from), Some(own)) => from != own,
            // 两个线索都没有，只能沿用旧兜底：宁可当成对方发来，也不要把
            // 招聘者的话认成自己说的
            _ => true,
        }
    }
}

// 从 historyMsg 接口响应中解析消息列表
//
// 发送方判断逻辑：
//   第一条 body.type == 8 的消息携带 body.jobDesc.boss.uid（招聘者 uid）。
//   后续每条消息：from.uid == boss_uid 则 received=true（招聘者发来），否则 received=false（自己发送）。
//   本次响应里没有岗位卡片消息时，改用 `direction` 中跨会话攒下的我方 uid 反推。
pub(crate) fn parse_chat_messages(
    body: &str,
    direction: &mut MessageDirection,
) -> Result<Vec<ChatMessage>, anyhow::Error> {
    let root: serde_json::Value = serde_json::from_str(body).context("historyMsg JSON 解析失败")?;

    let code = root.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        return Err(anyhow!(
            "historyMsg 接口业务错误: code={}, message={}",
            code,
            root.get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
        ));
    }

    let messages = root
        .pointer("/zpData/messages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("historyMsg 响应缺少 zpData.messages 数组"))?;

    // 从第一条 body.type == 8 的消息中取出 boss uid
    let boss_uid: Option<i64> = messages.iter().find_map(|msg| {
        let body_type = msg.pointer("/body/type").and_then(|v| v.as_i64())?;
        if body_type == 8 {
            msg.pointer("/body/jobDesc/boss/uid")
                .and_then(|v| v.as_i64())
        } else {
            None
        }
    });

    // 这个会话认出了招聘者，顺手把我方 uid 记下来给后面缺岗位卡片的会话用
    if let Some(boss) = boss_uid {
        for msg in messages {
            for path in ["/from/uid", "/to/uid"] {
                direction.learn(boss, msg.pointer(path).and_then(|v| v.as_i64()));
            }
        }
    }

    fn first_attachment_name(value: &serde_json::Value) -> Option<String> {
        match value {
            serde_json::Value::Object(map) => {
                for key in [
                    "fileName",
                    "filename",
                    "file_name",
                    "resumeName",
                    "attachmentName",
                ] {
                    if let Some(name) = map
                        .get(key)
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                    {
                        return Some(name.to_string());
                    }
                }
                map.values().find_map(first_attachment_name)
            }
            serde_json::Value::Array(items) => items.iter().find_map(first_attachment_name),
            _ => None,
        }
    }

    fn resume_attachment_text(body: &serde_json::Value) -> Option<String> {
        if body.get("type").and_then(serde_json::Value::as_i64) == Some(8) {
            return None;
        }

        let serialized = serde_json::to_string(body).ok()?.to_lowercase();
        let has_structured_resume = serialized.contains("\"resumeinfo\"")
            || serialized.contains("\"resumefile\"")
            || serialized.contains("\"resumeurl\"")
            || serialized.contains("\"resumename\"");
        let has_resume_name = serialized.contains("简历")
            || serialized.contains("resume")
            || serialized.contains("cv.");
        let has_file_marker = serialized.contains(".pdf")
            || serialized.contains(".doc")
            || serialized.contains("\"filename\"")
            || serialized.contains("\"file_name\"")
            || serialized.contains("\"fileurl\"")
            || serialized.contains("\"file_url\"")
            || serialized.contains("\"attachment");
        if !has_structured_resume && !(has_resume_name && has_file_marker) {
            return None;
        }

        Some(match first_attachment_name(body) {
            Some(name) => format!("简历文件：{name}"),
            None => "简历文件：已交换简历".to_string(),
        })
    }

    let result = messages
        .iter()
        .filter_map(|msg| {
            let body_type = msg.pointer("/body/type").and_then(|v| v.as_i64())?;
            let text = if body_type == 1 {
                msg.pointer("/body/text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            } else {
                resume_attachment_text(msg.get("body")?)?
            };
            let mid = msg.get("mid").and_then(|v| v.as_i64())?;
            let from_uid = msg.pointer("/from/uid").and_then(|v| v.as_i64());
            // received=true 表示招聘者（boss）发来的消息，false 表示自己发送的
            let received = direction.is_received(boss_uid, from_uid);
            let time = msg.get("time").and_then(|v| v.as_i64()).unwrap_or(0);
            let from_name = msg
                .pointer("/from/name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            Some(ChatMessage {
                mid,
                received,
                text,
                time,
                from_name,
            })
        })
        .collect();

    Ok(result)
}

/// 从 getBossData 响应中提取 encryptJobId
pub(crate) fn parse_encrypt_job_id(body: &str) -> Option<String> {
    let root: serde_json::Value = serde_json::from_str(body).ok()?;
    let code = root.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 {
        return None;
    }
    root.pointer("/zpData/data/encryptJobId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn mark_resume_sent(job_id: &str) {
    if let Some(mut job) = job_detail_dao::get_by_id(job_id).unwrap_or(None) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        job.is_send_resume = true;
        job.resume_sent_at = Some(now.clone());
        job.updated_at = now;
        if let Err(e) = job_detail_dao::update(job_id, job) {
            let _ = logger::warning(format!("更新简历投递状态失败: {}", e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct FakeChatPageDriver {
        labels_ready: bool,
        wait_results: VecDeque<Result<(), &'static str>>,
        navigate_results: VecDeque<Result<(), &'static str>>,
        navigate_calls: usize,
        wait_calls: usize,
    }

    impl FakeChatPageDriver {
        fn new(labels_ready: bool, waits: &[Result<(), &'static str>]) -> Self {
            Self {
                labels_ready,
                wait_results: waits.iter().cloned().collect(),
                navigate_results: VecDeque::new(),
                navigate_calls: 0,
                wait_calls: 0,
            }
        }
    }

    impl ChatPageDriver for FakeChatPageDriver {
        fn labels_ready(&mut self) -> Result<bool, anyhow::Error> {
            Ok(self.labels_ready)
        }

        fn navigate(&mut self) -> Result<(), anyhow::Error> {
            self.navigate_calls += 1;
            self.navigate_results
                .pop_front()
                .unwrap_or(Ok(()))
                .map_err(anyhow::Error::msg)
        }

        fn wait_until_ready(&mut self) -> Result<(), anyhow::Error> {
            self.wait_calls += 1;
            self.wait_results
                .pop_front()
                .expect("测试必须为每次等待提供结果")
                .map_err(anyhow::Error::msg)
        }

        fn info(&mut self, _message: &str) -> Result<(), anyhow::Error> {
            Ok(())
        }

        fn warning(&mut self, _message: &str) -> Result<(), anyhow::Error> {
            Ok(())
        }
    }

    #[test]
    fn ready_chat_page_is_reused_without_navigation() {
        let mut driver = FakeChatPageDriver::new(true, &[]);

        ensure_chat_page_with(&mut driver).expect("已就绪页面应直接复用");

        assert_eq!(driver.navigate_calls, 0);
        assert_eq!(driver.wait_calls, 0);
    }

    #[test]
    fn cold_chat_page_navigates_once_when_first_wait_succeeds() {
        let mut driver = FakeChatPageDriver::new(false, &[Ok(())]);

        ensure_chat_page_with(&mut driver).expect("首次加载成功");

        assert_eq!(driver.navigate_calls, 1);
        assert_eq!(driver.wait_calls, 1);
    }

    #[test]
    fn first_timeout_recovers_with_exactly_one_extra_navigation() {
        let mut driver = FakeChatPageDriver::new(false, &[Err("首次超时"), Ok(())]);

        ensure_chat_page_with(&mut driver).expect("恢复加载成功");

        assert_eq!(driver.navigate_calls, 2);
        assert_eq!(driver.wait_calls, 2);
    }

    #[test]
    fn recovery_navigation_failure_preserves_wait_and_navigation_contexts() {
        let mut driver = FakeChatPageDriver::new(false, &[Err("首次分类标签超时")]);
        driver.navigate_results = vec![Ok(()), Err("恢复导航失败")].into_iter().collect();

        let error = ensure_chat_page_with(&mut driver).expect_err("恢复导航失败必须终止");
        let message = format!("{error:#}");

        assert_eq!(driver.navigate_calls, 2);
        assert_eq!(driver.wait_calls, 1);
        assert!(message.contains("首次分类标签超时"), "{message}");
        assert!(message.contains("恢复导航失败"), "{message}");
    }

    #[test]
    fn two_timeouts_stop_and_preserve_both_error_contexts() {
        let mut driver =
            FakeChatPageDriver::new(false, &[Err("首次分类标签超时"), Err("恢复分类标签超时")]);

        let error = ensure_chat_page_with(&mut driver).expect_err("两次超时必须失败");
        let message = format!("{error:#}");

        assert_eq!(driver.navigate_calls, 2);
        assert_eq!(driver.wait_calls, 2);
        assert!(message.contains("首次分类标签超时"), "{message}");
        assert!(message.contains("恢复分类标签超时"), "{message}");
    }

    #[test]
    fn parses_and_detects_resume_attachment_messages() {
        let messages = parse_chat_messages(
            r#"{
              "code": 0,
              "zpData": {
                "messages": [
                  {
                    "mid": 1,
                    "time": 1000,
                    "from": {"uid": 10, "name": "招聘者"},
                    "body": {"type": 8, "jobDesc": {"boss": {"uid": 10}}}
                  },
                  {
                    "mid": 2,
                    "time": 2000,
                    "from": {"uid": 20, "name": "我"},
                    "body": {
                      "type": 7,
                      "resumeInfo": {
                        "fileName": "张三-Java开发简历.pdf",
                        "fileUrl": "https://example.invalid/resume.pdf"
                      }
                    }
                  }
                ]
              }
            }"#,
            &mut MessageDirection::default(),
        )
        .expect("简历附件消息应能解析");

        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "简历文件：张三-Java开发简历.pdf");
        assert!(!messages[0].received);
    }

    /// 缺岗位卡片的会话，靠上一个会话攒下的我方 uid 反推收发方。
    /// 没有这条兜底时整段会话会被判成对方发来，沟通记录里全挤在左侧。
    #[test]
    fn falls_back_to_learned_self_uid_when_job_card_missing() {
        let mut direction = MessageDirection::default();

        // 第一个会话带岗位卡片，从中认出招聘者 10，反推出我方是 20
        parse_chat_messages(
            r#"{
              "code": 0,
              "zpData": {
                "messages": [
                  {
                    "mid": 1, "time": 1000,
                    "from": {"uid": 10, "name": "招聘者"}, "to": {"uid": 20},
                    "body": {"type": 8, "jobDesc": {"boss": {"uid": 10}}}
                  }
                ]
              }
            }"#,
            &mut direction,
        )
        .expect("首个会话应能解析");

        // 第二个会话分页里没有岗位卡片，招聘者换成了 30
        let messages = parse_chat_messages(
            r#"{
              "code": 0,
              "zpData": {
                "messages": [
                  {
                    "mid": 2, "time": 2000,
                    "from": {"uid": 30, "name": "曾女士"}, "to": {"uid": 20},
                    "body": {"type": 1, "text": "方便聊聊吗"}
                  },
                  {
                    "mid": 3, "time": 3000,
                    "from": {"uid": 20, "name": "我"}, "to": {"uid": 30},
                    "body": {"type": 1, "text": "方便的"}
                  }
                ]
              }
            }"#,
            &mut direction,
        )
        .expect("缺岗位卡片的会话也应能解析");

        assert_eq!(messages.len(), 2);
        assert!(messages[0].received, "招聘者发来的");
        assert!(!messages[1].received, "自己发出的");
    }

    /// 两个线索都没有时沿用旧兜底：宁可当成对方发来，
    /// 也不能把招聘者的话认成自己说的
    #[test]
    fn defaults_to_received_without_any_uid_hint() {
        let messages = parse_chat_messages(
            r#"{
              "code": 0,
              "zpData": {
                "messages": [
                  {"mid": 1, "time": 1000, "from": {"uid": 30}, "body": {"type": 1, "text": "在吗"}}
                ]
              }
            }"#,
            &mut MessageDirection::default(),
        )
        .expect("无 uid 线索时也应能解析");

        assert!(messages[0].received);
    }

    #[test]
    fn extracts_encrypt_job_id_only_on_success_code() {
        assert_eq!(
            parse_encrypt_job_id(r#"{"code":0,"zpData":{"data":{"encryptJobId":"abc"}}}"#),
            Some("abc".to_string())
        );
        assert_eq!(
            parse_encrypt_job_id(r#"{"code":1,"zpData":{"data":{"encryptJobId":"abc"}}}"#),
            None
        );
    }

    #[test]
    fn resume_state_is_described_for_every_variant() {
        for state in [
            ResumeState::Sendable,
            ResumeState::RequestedByPeer,
            ResumeState::Unavailable,
            ResumeState::Unknown,
        ] {
            assert!(!describe_resume_state(state).is_empty());
        }
    }

    #[test]
    fn shared_geek_listener_demuxes_history_and_boss_data_in_either_order() {
        assert_eq!(
            classify_geek_packet_url("https://www.zhipin.com/wapi/zpchat/geek/historyMsg?page=1"),
            GeekChatPacketKind::HistoryMsg
        );
        assert_eq!(
            classify_geek_packet_url("https://www.zhipin.com/wapi/zpchat/geek/getBossData?bossId=1"),
            GeekChatPacketKind::BossData
        );
        assert_eq!(
            classify_geek_packet_url("https://www.zhipin.com/wapi/zpchat/geek/getGeekInfo"),
            GeekChatPacketKind::Other
        );

        // Case 1: unrelated + failed packets skipped, historyMsg arrives before getBossData
        let mut queue = VecDeque::from(vec![
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/getGeekInfo".to_string(),
                Some(b"{}".to_vec()),
                false,
            ))),
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/historyMsg?failed=1".to_string(),
                Some(b"bad".to_vec()),
                true,
            ))),
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/historyMsg?page=1".to_string(),
                Some(b"{\"code\":0,\"zpData\":{\"messages\":[]}}".to_vec()),
                false,
            ))),
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/getBossData?id=1".to_string(),
                Some(b"{\"code\":0,\"zpData\":{\"data\":{\"encryptJobId\":\"job-1\"}}}".to_vec()),
                false,
            ))),
        ]);
        let collected = collect_conversation_packets_with(
            Duration::from_secs(5),
            Duration::from_secs(1),
            |_| queue.pop_front().unwrap_or(Ok(None)),
        )
        .expect("should demux both packets");
        assert_eq!(
            collected,
            ConversationPackets::Ready {
                boss_data: Some(
                    r#"{"code":0,"zpData":{"data":{"encryptJobId":"job-1"}}}"#.to_string()
                ),
                history_body: Some(br#"{"code":0,"zpData":{"messages":[]}}"#.to_vec()),
            }
        );

        // Case 2: getBossData arrives first, then historyMsg
        let mut reverse_queue = VecDeque::from(vec![
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/getBossData?id=2".to_string(),
                Some(b"boss-2".to_vec()),
                false,
            ))),
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/historyMsg?page=1".to_string(),
                Some(b"hist-2".to_vec()),
                false,
            ))),
        ]);
        let reverse_collected = collect_conversation_packets_with(
            Duration::from_secs(5),
            Duration::from_secs(1),
            |_| reverse_queue.pop_front().unwrap_or(Ok(None)),
        )
        .expect("should demux reverse order");
        assert_eq!(
            reverse_collected,
            ConversationPackets::Ready {
                boss_data: Some("boss-2".to_string()),
                history_body: Some(b"hist-2".to_vec()),
            }
        );

        // Case 3: historyMsg arrives alone, grace window expires without getBossData
        let mut history_only = VecDeque::from(vec![
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/historyMsg?page=1".to_string(),
                Some(b"hist-only".to_vec()),
                false,
            ))),
            Ok(None),
        ]);
        let only_collected = collect_conversation_packets_with(
            Duration::from_secs(5),
            Duration::from_millis(50),
            |_| history_only.pop_front().unwrap_or(Ok(None)),
        )
        .expect("historyMsg alone should still succeed");
        assert_eq!(
            only_collected,
            ConversationPackets::Ready {
                boss_data: None,
                history_body: Some(b"hist-only".to_vec()),
            }
        );

        // Case 4: only getBossData arrives, historyMsg times out
        let mut no_history = VecDeque::from(vec![
            Ok(Some((
                "https://www.zhipin.com/wapi/zpchat/geek/getBossData".to_string(),
                Some(b"boss-only".to_vec()),
                false,
            ))),
            Ok(None),
        ]);
        let timed_out = collect_conversation_packets_with(
            Duration::from_secs(5),
            Duration::from_millis(50),
            |_| no_history.pop_front().unwrap_or(Ok(None)),
        )
        .expect("missing historyMsg should report timeout");
        assert_eq!(timed_out, ConversationPackets::HistoryTimeout);
    }

    #[test]
    fn boss_reply_round_aborts_on_disconnect_auth_risk_and_cap_errors() {
        assert!(should_abort_reply_round(&anyhow!(
            "Trying to work with closed connection"
        )));
        assert!(should_abort_reply_round(&anyhow!(
            "页面出现安全验证，已暂停当前任务并保留验证页面"
        )));
        assert!(should_abort_reply_round(&anyhow!("BOSS 登录态已失效")));
        assert!(should_abort_reply_round(&anyhow!(
            "检测到 BOSS 风控熔断（code=37）"
        )));
        assert!(should_abort_reply_round(&anyhow!(
            "[PLATFORM_DAILY_CAP] 今日沟通人数已达上限"
        )));
        assert!(!should_abort_reply_round(&anyhow!(
            "本会话回复生成超时，跳过"
        )));
    }

    #[test]
    fn boss_template_reply_waits_before_sending_and_checks_send_messages_result() {
        let source = include_str!("reply_unread.rs");
        let start = source.find("ReplyRoute::Template(hit) =>").unwrap();
        let end = source[start..].find("ReplyRoute::Skip(reason) =>").unwrap() + start;
        let branch = &source[start..end];

        let dry_run = branch.find("if limits.dry_run").unwrap();
        let wait_call = branch.find("wait_before_reply(").unwrap();
        let send_check = branch.find("if !send_messages(page, hit.resources)?").unwrap();
        let record_call = branch.find("record_auto_send(").unwrap();

        assert!(dry_run < wait_call);
        assert!(wait_call < send_check);
        assert!(send_check < record_call);
    }
}
