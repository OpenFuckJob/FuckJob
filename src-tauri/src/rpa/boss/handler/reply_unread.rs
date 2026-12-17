use std::{collections::HashSet, future::Future, pin::Pin, time::Duration};

use anyhow::{anyhow, Context};
use rust_drission::utils::sleep_random_ms;

use crate::{
    browser,
    config::{AppRuntimeConfig, ReplyResource},
    dao::{
        job_detail_dao,
        model::{JobDetail, ManualReviewReason},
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
        conversation::{self, ConversationActions, ConversationContext, ResumeState},
        error::RpaFlowError,
        reply_effects::hold_for_review,
        reply_executor::{
            execute_conversation_reply, ConversationReplyInput, ReplyPlatformAdapter,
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

struct BossReplyAdapter<'a> {
    page: &'a rust_drission::Page,
    job_id: &'a str,
    boss_data: Option<&'a str>,
}

impl ReplyPlatformAdapter for BossReplyAdapter<'_> {
    fn resolve_job(&self, _messages: &[ChatMessage]) -> Option<JobDetail> {
        job_detail_dao::find_by_platform_job_id(PLATFORM, self.job_id)
            .ok()
            .flatten()
            .or_else(|| {
                self.boss_data
                    .and_then(|body| super::sync_chat_history::live_job_context(self.job_id, body))
            })
    }

    fn record_job_id<'a>(&'a self, _job: Option<&'a JobDetail>) -> &'a str {
        self.job_id
    }

    fn resume_state(&mut self) -> Result<ResumeState, anyhow::Error> {
        BossActions.resume_state(self.page)
    }

    fn deliver_requested_resume<'a>(
        &'a mut self,
        config: &'a AppRuntimeConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = Result<bool, anyhow::Error>> + 'a>> {
        Box::pin(async move {
            crate::rpa::resume_delivery::deliver(
                self.page,
                PLATFORM,
                config.resume_config.boss_attachment_resume_name.as_deref(),
                config,
                context,
            )
            .await
        })
    }

    fn deliver_proactive_resume<'a>(
        &'a mut self,
        config: &'a AppRuntimeConfig,
        context: &'a ConversationContext,
    ) -> Pin<Box<dyn Future<Output = Result<bool, anyhow::Error>> + 'a>> {
        Box::pin(async move {
            crate::rpa::resume_delivery::deliver_proactive(
                self.page,
                PLATFORM,
                config.resume_config.boss_attachment_resume_name.as_deref(),
                config,
                context,
            )
            .await
        })
    }

    fn send_template(&mut self, resources: Vec<ReplyResource>) -> Result<bool, anyhow::Error> {
        send_messages(self.page, resources)
    }

    fn send_text(&mut self, text: &str) -> Result<bool, anyhow::Error> {
        BossActions.send_text(self.page, text)
    }
}

/// 处理单个已打开的会话：缺 jobId 挂待办，否则交由跨平台 [`execute_conversation_reply`] 统一执行。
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

    let display_label = format!("会话 {job_id}");
    let mut adapter = BossReplyAdapter {
        page,
        job_id,
        boss_data,
    };
    let input = ConversationReplyInput {
        platform: PlatformKind::Boss,
        conversation_id: job_id,
        display_label: &display_label,
        fresh_messages: fresh,
        persist_messages: true,
    };
    execute_conversation_reply(app_runtime_config, input, &mut adapter).await?;
    Ok(())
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
        let message = root
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let detail = format!("historyMsg 接口业务错误: code={code}, message={message}");
        if code == 37 {
            return Err(RpaFlowError::soft_risk_cooldown(detail));
        }
        if message.contains("安全验证")
            || message.contains("风控")
            || message.contains("滑块")
            || message.contains("验证码")
        {
            return Err(RpaFlowError::risk_verification(detail));
        }
        if code == 1 || message.contains("登录") {
            return Err(RpaFlowError::auth_expired(detail));
        }
        return Err(anyhow!(detail));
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
    fn parse_chat_messages_emits_typed_flow_errors_for_risk_and_auth_codes() {
        let cooldown_err = parse_chat_messages(
            r#"{"code":37,"message":"您的账号存在异常行为"}"#,
            &mut MessageDirection::default(),
        )
        .unwrap_err();
        assert!(matches!(
            crate::rpa::error::downcast_rpa_flow_error(&cooldown_err),
            Some(RpaFlowError::SoftRiskCooldown(_))
        ));
        assert!(should_abort_reply_round(&cooldown_err));
        assert_eq!(
            crate::rpa::run_flow::classify_reply_error(&cooldown_err),
            crate::rpa::run_flow::ReplyErrorDisposition::SoftRiskCooldown
        );

        let auth_err = parse_chat_messages(
            r#"{"code":1,"message":"登录态失效"}"#,
            &mut MessageDirection::default(),
        )
        .unwrap_err();
        assert!(matches!(
            crate::rpa::error::downcast_rpa_flow_error(&auth_err),
            Some(RpaFlowError::AuthExpired(_))
        ));
        assert_eq!(
            crate::rpa::run_flow::classify_reply_error(&auth_err),
            crate::rpa::run_flow::ReplyErrorDisposition::PauseForAuth
        );

        let risk_err = parse_chat_messages(
            r#"{"code":99,"message":"触发安全验证，请完成验证或重新登录"}"#,
            &mut MessageDirection::default(),
        )
        .unwrap_err();
        assert!(matches!(
            crate::rpa::error::downcast_rpa_flow_error(&risk_err),
            Some(RpaFlowError::RiskVerification(_))
        ));
        assert!(!crate::rpa::run_flow::is_auth_expired_error(&risk_err));
        assert_eq!(
            crate::rpa::run_flow::classify_reply_error(&risk_err),
            crate::rpa::run_flow::ReplyErrorDisposition::AbortFatalRisk
        );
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
}
