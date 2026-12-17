use std::collections::{HashMap, HashSet};

use chrono::Local;
use serde::Serialize;

use crate::command::base::CommandResult;
use crate::dao::model::{ChatMessageRecord, JobDetail, JobPipelineStage};
use crate::dao::sync_state_dao::{self, PlatformSyncMeta, SyncedJobSignal};
use crate::dao::{chat_message_dao, job_detail_dao};
use crate::utils::cn_datetime::parse_local_datetime;
use crate::utils::platform::normalize_job_platform;

use super::interview_hint::{
    extract_interview_hint_from_message_refs, extract_interview_hint_from_text,
    ExtractedInterviewHint,
};
use super::overview::is_interview_stage;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CommunicationStatus {
    Rejected,
    InterviewInvited,
    Replied,
    NoReply,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CrossPlatformSibling {
    pub id: String,
    pub platform: String,
    pub title: String,
    pub stage: JobPipelineStage,
    pub is_rejected: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CompanyReplyStats {
    pub total_jobs: usize,
    pub replied_jobs: usize,
    pub rejected_jobs: usize,
    pub reply_rate: f64,
}

#[derive(Debug, Serialize)]
pub struct JobListItem {
    #[serde(flatten)]
    pub job: JobDetail,
    pub communication_status: CommunicationStatus,
    /// 双轨状态机计算出的有效展示阶段（结合平台自动事实 + 用户手工推进，只正向推进不倒退）
    pub effective_stage: JobPipelineStage,
    /// 零点击列表同步观测到的未读条数（不点开会话即可展示红点）
    pub unread_count: u32,
    /// 平台侧原始状态提示标签（例如：约面试 / 不合适 / 新回复）
    pub platform_status_tag: Option<String>,
    pub latest_message: Option<String>,
    pub latest_message_at: Option<i64>,
    pub latest_message_received: Option<bool>,
    /// HR 已查看 geek 发出的最后一条消息但未回复（BOSS lastMessageInfo.status == 2）
    pub hr_read: bool,
    /// 标准化后的法定实体公司名（用于跨平台聚合关联）
    pub canonical_company: String,
    /// 同法定实体公司在列表中的其他岗位
    pub cross_platform_siblings: Vec<CrossPlatformSibling>,
    /// 同法定实体公司的回复统计（>=2 个岗位时零成本生成）
    pub company_reply_stats: Option<CompanyReplyStats>,
    /// 从招聘方约面消息中零成本提取的面试时间与会议链接建议（仅在未填写 interview_at 时生成）
    #[serde(default)]
    pub extracted_interview_hint: Option<ExtractedInterviewHint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MessageSignalKind {
    Rejection,
    InterviewInvite,
    Neutral,
}

fn normalize_signal_text(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn is_explicit_rejection_normalized(normalized: &str) -> bool {
    const REJECTION_PHRASES: &[&str] = &[
        "不太合适",
        "不合适",
        "暂不考虑",
        "暂时不考虑",
        "不匹配",
        "不符合",
        "岗位已招满",
        "已经招满",
        "职位已招满",
        "岗位关闭",
        "职位关闭",
        "停止招聘",
        "没有hc",
        "无hc",
        "不通过",
        "暂时没有合适",
        "目前没有合适",
    ];

    REJECTION_PHRASES
        .iter()
        .any(|phrase| normalized.contains(phrase))
}

fn is_interview_invite_normalized_after_rejection(normalized: &str) -> bool {
    const INTERVIEW_PHRASES: &[&str] = &[
        "邀请您参加面试",
        "邀请你参加面试",
        "面试邀请",
        "面试邀约",
        "约个面试",
        "约一下面试",
        "约场面试",
        "安排面试",
        "安排一下面试",
        "安排初面",
        "安排一面",
        "面试时间",
        "面试链接",
        "视频面试",
        "线下面试",
        "线上面试",
        "电话面试",
        "现场面试",
        "技术面试",
        "一面时间",
        "腾讯会议",
        "飞书会议",
        "钉钉会议",
        "zoom会议",
        "发您面试",
        "发你面试",
        "面试方便吗",
        "面试可以吗",
    ];

    if INTERVIEW_PHRASES
        .iter()
        .any(|phrase| normalized.contains(phrase))
    {
        return true;
    }

    (normalized.contains("邀请您参加") || normalized.contains("邀请你参加"))
        && ["面试", "一面", "二面", "三面", "初面", "复试", "终面"]
            .iter()
            .any(|token| normalized.contains(token))
}

/// 单次归一化完成婉拒/约面分类，避免热点循环对同一消息反复 `to_lowercase` 与去空白。
fn classify_message_signal(text: &str) -> MessageSignalKind {
    let normalized = normalize_signal_text(text);
    if is_explicit_rejection_normalized(&normalized) {
        MessageSignalKind::Rejection
    } else if is_interview_invite_normalized_after_rejection(&normalized) {
        MessageSignalKind::InterviewInvite
    } else {
        MessageSignalKind::Neutral
    }
}

pub(crate) fn is_explicit_rejection(text: &str) -> bool {
    is_explicit_rejection_normalized(&normalize_signal_text(text))
}

/// 识别招聘方发来的强约面信号（面试邀约卡片或明确约面话术）。
pub(crate) fn is_interview_invite(text: &str) -> bool {
    classify_message_signal(text) == MessageSignalKind::InterviewInvite
}

fn stage_progress_rank(stage: JobPipelineStage) -> Option<u8> {
    match stage {
        JobPipelineStage::Pending => Some(0),
        JobPipelineStage::Applied => Some(1),
        JobPipelineStage::Replied => Some(2),
        JobPipelineStage::InterviewScheduled => Some(3),
        JobPipelineStage::Interviewing => Some(4),
        JobPipelineStage::Offer => Some(5),
        JobPipelineStage::Rejected | JobPipelineStage::Archived => None,
    }
}

/// 双轨状态机：融合「平台同步事实」与「用户手工覆盖」，支持手工回拖纠偏且在新信号到达时自动正向推进。
pub(crate) fn resolve_effective_stage(
    job: &JobDetail,
    communication_status: CommunicationStatus,
    unread_count: u32,
    signal: Option<&SyncedJobSignal>,
    latest_signal_ts_ms: i64,
) -> JobPipelineStage {
    let detected = if communication_status == CommunicationStatus::Rejected
        || (communication_status != CommunicationStatus::InterviewInvited
            && signal.is_some_and(|s| s.rejected_by_platform))
    {
        JobPipelineStage::Rejected
    } else if communication_status == CommunicationStatus::InterviewInvited
        || signal.is_some_and(|s| s.interview_invited)
    {
        JobPipelineStage::InterviewScheduled
    } else if job.is_reply
        || communication_status == CommunicationStatus::Replied
        || unread_count > 0
    {
        JobPipelineStage::Replied
    } else if job.is_send_resume {
        JobPipelineStage::Applied
    } else {
        JobPipelineStage::Pending
    };

    let Some(manual) = job.pipeline_stage else {
        return detected;
    };

    let manual_updated_ms = parse_local_datetime(&job.updated_at)
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);

    match manual {
        // 终态或深度面试阶段一律以用户手工决策为准，绝不被同步覆盖
        JobPipelineStage::Offer
        | JobPipelineStage::Interviewing
        | JobPipelineStage::Archived
        | JobPipelineStage::Rejected => manual,
        _ => {
            // 用户在最新平台消息/信号之后显式修改过阶段（例如拖回纠正误判），保留用户决策；
            // 仅当更新的平台信号到达时才自动正向推进。
            if manual_updated_ms > 0
                && latest_signal_ts_ms > 0
                && manual_updated_ms >= latest_signal_ts_ms
            {
                return manual;
            }
            if detected == JobPipelineStage::Rejected {
                return if stage_progress_rank(manual).unwrap_or(0) >= 3 {
                    manual
                } else {
                    JobPipelineStage::Rejected
                };
            }
            let manual_rank = stage_progress_rank(manual).unwrap_or(0);
            let detected_rank = stage_progress_rank(detected).unwrap_or(0);
            if detected_rank > manual_rank {
                detected
            } else {
                manual
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn build_job_list_items(
    jobs: Vec<JobDetail>,
    messages: Vec<ChatMessageRecord>,
) -> Vec<JobListItem> {
    build_job_list_items_with_signals(&jobs, &messages, &HashMap::new())
}

pub(super) fn build_job_list_items_with_signals(
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
) -> Vec<JobListItem> {
    let mut replied_job_ids: HashSet<&str> = HashSet::new();
    let mut latest_rejected_at: HashMap<&str, (i64, i64)> = HashMap::new();
    let mut latest_interview_at: HashMap<&str, (i64, i64)> = HashMap::new();
    let mut latest_received_ts_by_job_id: HashMap<&str, i64> = HashMap::new();
    let mut latest_messages_by_job_id: HashMap<&str, &ChatMessageRecord> = HashMap::new();
    let mut received_messages_by_job_id: HashMap<&str, Vec<&ChatMessageRecord>> = HashMap::new();

    for message in messages
        .iter()
        .filter(|message| !message.job_id.is_empty() && !message.text.trim().is_empty())
    {
        let job_id = message.job_id.as_str();
        if message.received {
            replied_job_ids.insert(job_id);
            received_messages_by_job_id
                .entry(job_id)
                .or_default()
                .push(message);
            let key = (message.time, message.mid);
            latest_received_ts_by_job_id
                .entry(job_id)
                .and_modify(|ts| {
                    if message.time > *ts {
                        *ts = message.time;
                    }
                })
                .or_insert(message.time);
            match classify_message_signal(&message.text) {
                MessageSignalKind::Rejection => {
                    latest_rejected_at
                        .entry(job_id)
                        .and_modify(|cur| {
                            if key > *cur {
                                *cur = key;
                            }
                        })
                        .or_insert(key);
                }
                MessageSignalKind::InterviewInvite => {
                    latest_interview_at
                        .entry(job_id)
                        .and_modify(|cur| {
                            if key > *cur {
                                *cur = key;
                            }
                        })
                        .or_insert(key);
                }
                MessageSignalKind::Neutral => {}
            }
        }

        let should_replace = latest_messages_by_job_id
            .get(job_id)
            .map(|current| (message.time, message.mid) > (current.time, current.mid))
            .unwrap_or(true);
        if should_replace {
            latest_messages_by_job_id.insert(job_id, message);
        }
    }

    let mut items = jobs
        .iter()
        .map(|job| {
            let job_id = job.id.as_str();
            let signal = signals.get(job_id);
            let unread_count = signal.map(|s| s.unread_count).unwrap_or(0);
            let signal_preview = signal
                .and_then(|s| s.last_message_preview.as_deref())
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let signal_received = signal.and_then(|s| s.last_message_received);
            let signal_replied = unread_count > 0 || signal_received == Some(true);
            let signal_preview_kind = if signal_replied {
                signal_preview.map(classify_message_signal)
            } else {
                None
            };
            let signal_rejected = signal.is_some_and(|s| s.rejected_by_platform)
                || signal_preview_kind == Some(MessageSignalKind::Rejection);
            let signal_interview = signal.is_some_and(|s| s.interview_invited)
                || signal_preview_kind == Some(MessageSignalKind::InterviewInvite);

            let msg_latest = latest_messages_by_job_id.get(job_id).copied();
            let msg_ts = msg_latest.map(|m| m.time).unwrap_or(0);
            let sig_ts = signal.and_then(|s| s.last_message_at).unwrap_or(0);
            let latest_received_msg_ts = latest_received_ts_by_job_id
                .get(job_id)
                .copied()
                .unwrap_or(0);
            let latest_signal_ts_ms = sig_ts.max(latest_received_msg_ts);

            let reject_key = match (latest_rejected_at.get(job_id).copied(), signal_rejected) {
                (Some(m), true) => Some(m.max((sig_ts, 0))),
                (Some(m), false) => Some(m),
                (None, true) => Some((sig_ts, 0)),
                (None, false) => None,
            };
            let interview_key =
                match (latest_interview_at.get(job_id).copied(), signal_interview) {
                    (Some(m), true) => Some(m.max((sig_ts, 0))),
                    (Some(m), false) => Some(m),
                    (None, true) => Some((sig_ts, 0)),
                    (None, false) => None,
                };

            let communication_status = match (reject_key, interview_key) {
                (Some(r), Some(i)) => {
                    if i > r {
                        CommunicationStatus::InterviewInvited
                    } else if r > i {
                        CommunicationStatus::Rejected
                    } else if signal_preview_kind == Some(MessageSignalKind::InterviewInvite) {
                        CommunicationStatus::InterviewInvited
                    } else {
                        CommunicationStatus::Rejected
                    }
                }
                (Some(_), None) => CommunicationStatus::Rejected,
                (None, Some(_)) => CommunicationStatus::InterviewInvited,
                (None, None) => {
                    if replied_job_ids.contains(job_id) || signal_replied {
                        CommunicationStatus::Replied
                    } else {
                        CommunicationStatus::NoReply
                    }
                }
            };

            let effective_stage = resolve_effective_stage(
                job,
                communication_status,
                unread_count,
                signal,
                latest_signal_ts_ms,
            );

            let (latest_message, latest_message_at, latest_message_received) =
                if signal_preview.is_some() && (msg_latest.is_none() || sig_ts >= msg_ts) {
                    (
                        signal_preview.map(str::to_string),
                        signal
                            .and_then(|s| s.last_message_at)
                            .or_else(|| msg_latest.map(|m| m.time)),
                        signal_received.or_else(|| msg_latest.map(|m| m.received)),
                    )
                } else {
                    (
                        msg_latest.map(|m| m.text.clone()),
                        msg_latest.map(|m| m.time),
                        msg_latest.map(|m| m.received),
                    )
                };

            let platform_status_tag = signal.and_then(|s| s.platform_status_tag.clone());
            let canonical_company = crate::verify::normalize_company_name(&job.company_name);
            let extracted_interview_hint = if job
                .interview_at
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
                && communication_status != CommunicationStatus::Rejected
                && !matches!(
                    effective_stage,
                    JobPipelineStage::Rejected | JobPipelineStage::Archived
                )
            {
                let msg_hint = received_messages_by_job_id
                    .get(job_id)
                    .and_then(|refs| extract_interview_hint_from_message_refs(refs));
                let signal_hint = signal_replied
                    .then_some(signal_preview)
                    .flatten()
                    .and_then(extract_interview_hint_from_text);
                let (primary, fallback) = if sig_ts > latest_received_msg_ts {
                    (signal_hint, msg_hint)
                } else {
                    (msg_hint, signal_hint)
                };
                match (primary, fallback) {
                    (Some(mut p), Some(f)) => {
                        if p.suggested_time.is_empty() && !f.suggested_time.is_empty() {
                            p.suggested_time = f.suggested_time;
                        }
                        if p.meeting_link.is_none() && f.meeting_link.is_some() {
                            p.meeting_link = f.meeting_link;
                        }
                        Some(p)
                    }
                    (Some(p), None) => Some(p),
                    (None, Some(f)) => Some(f),
                    (None, None) => None,
                }
            } else {
                None
            };

            JobListItem {
                job: job.clone(),
                communication_status,
                effective_stage,
                unread_count,
                platform_status_tag,
                latest_message,
                latest_message_at,
                latest_message_received,
                hr_read: signal.is_some_and(|s| s.hr_read),
                canonical_company,
                cross_platform_siblings: Vec::new(),
                company_reply_stats: None,
                extracted_interview_hint,
            }
        })
        .collect::<Vec<_>>();

    enrich_company_siblings_and_stats(&mut items);
    items
}

fn enrich_company_siblings_and_stats(items: &mut [JobListItem]) {
    let mut by_company: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        if !item.canonical_company.is_empty() {
            by_company
                .entry(item.canonical_company.clone())
                .or_default()
                .push(idx);
        }
    }

    for indices in by_company.values() {
        if indices.len() < 2 {
            continue;
        }
        let total_jobs = indices.len();
        let mut replied_jobs = 0usize;
        let mut rejected_jobs = 0usize;
        let mut entries: Vec<(usize, CrossPlatformSibling)> = Vec::with_capacity(total_jobs);

        for &idx in indices {
            let item = &items[idx];
            let is_replied = item.job.is_reply
                || item.communication_status != CommunicationStatus::NoReply
                || item.unread_count > 0
                || is_interview_stage(item.effective_stage);
            let is_rejected = item.effective_stage == JobPipelineStage::Rejected
                || item.communication_status == CommunicationStatus::Rejected;
            if is_replied {
                replied_jobs += 1;
            }
            if is_rejected {
                rejected_jobs += 1;
            }
            let created_at = parse_local_datetime(&item.job.created_at)
                .map(|dt| dt.timestamp_millis())
                .unwrap_or(0);
            entries.push((
                idx,
                CrossPlatformSibling {
                    id: item.job.id.clone(),
                    platform: normalize_job_platform(&item.job).to_string(),
                    title: item.job.title.clone(),
                    stage: item.effective_stage,
                    is_rejected,
                    created_at,
                },
            ));
        }

        // 每个公司组仅排序一次 O(K log K)，避免为同公司每个岗位重复排序 O(K^2 log K)
        entries.sort_by(|(_, left), (_, right)| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });

        let stats = CompanyReplyStats {
            total_jobs,
            replied_jobs,
            rejected_jobs,
            reply_rate: replied_jobs as f64 * 100.0 / total_jobs as f64,
        };

        for &idx in indices {
            let siblings: Vec<CrossPlatformSibling> = entries
                .iter()
                .filter(|(other_idx, _)| *other_idx != idx)
                .map(|(_, sibling)| sibling.clone())
                .collect();
            items[idx].cross_platform_siblings = siblings;
            items[idx].company_reply_stats = Some(stats.clone());
        }
    }
}

#[tauri::command]
pub fn job_list_with_status() -> CommandResult<Vec<JobListItem>> {
    let jobs = job_detail_dao::try_list_shared();
    let messages = chat_message_dao::try_list_shared();
    let signals = sync_state_dao::list_signals();
    CommandResult::ok(build_job_list_items_with_signals(&jobs, &messages, &signals))
}

#[tauri::command]
pub fn job_sync_status() -> CommandResult<Vec<PlatformSyncMeta>> {
    CommandResult::ok(sync_state_dao::list_platform_meta())
}

#[tauri::command]
pub fn clear_platform_guard_state(platform: String) -> CommandResult<PlatformSyncMeta> {
    match sync_state_dao::clear_guard_state(&platform) {
        Ok(meta) => CommandResult::ok(meta),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct TodayGreetCounts {
    pub boss: u32,
    pub liepin: u32,
    pub job51: u32,
}

#[tauri::command]
pub fn job_today_greet_counts() -> CommandResult<TodayGreetCounts> {
    let jobs = job_detail_dao::try_list_shared();
    let today = Local::now().format("%Y-%m-%d").to_string();
    CommandResult::ok(TodayGreetCounts {
        boss: job_detail_dao::count_jobs_on_date_for_platform(&jobs, "boss", &today),
        liepin: job_detail_dao::count_jobs_on_date_for_platform(&jobs, "liepin", &today),
        job51: job_detail_dao::count_jobs_on_date_for_platform(&jobs, "51job", &today),
    })
}

#[cfg(test)]
mod tests {
    use chrono::Local;

    use super::{
        build_job_list_items, build_job_list_items_with_signals, classify_message_signal,
        is_explicit_rejection, is_interview_invite, job_list_with_status, CommunicationStatus,
        MessageSignalKind,
    };
    use crate::command::job::overview::build_job_search_overview;
    use crate::command::job::test_fixtures::{job, message};
    use crate::dao::job_detail_dao;
    use crate::dao::model::JobPipelineStage;
    use crate::dao::sync_state_dao::SyncedJobSignal;
    use crate::utils::cn_datetime::parse_local_datetime;

    #[test]
    fn three_platform_workers_persist_results_for_both_job_management_and_overview() {
        let directory = tempfile::tempdir().unwrap();
        crate::dao::init(directory.path()).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let workers = [
            ("boss", "boss-test-00000001"),
            ("liepin", "liepin:123456789"),
            ("51job", "51job:123456789"),
        ]
        .map(|(platform, id)| {
            let mut record = job(id);
            record.platform = platform.into();
            record.source_url = Some(format!("https://example.test/{platform}/jd"));
            record.is_send_resume = true;
            record.created_at = now.clone();
            record.updated_at = now.clone();
            record.resume_sent_at = Some(now.clone());
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                job_detail_dao::create(record).unwrap();
            })
        });
        for worker in workers {
            worker.join().unwrap();
        }
        let list = job_list_with_status().data.unwrap();
        assert_eq!(list.len(), 3);
        assert!(list
            .iter()
            .all(|item| item.job.is_send_resume && item.job.source_url.is_some()));
        let overview = build_job_search_overview(0, 80).unwrap();
        assert_eq!(overview.metrics.resume_sent_jobs, 3);
        assert_eq!(overview.metrics.total_jobs, 3);
        assert_eq!(overview.source_distribution.len(), 3);
        assert!(overview
            .source_distribution
            .iter()
            .any(|slice| slice.source == "前程无忧" && slice.count == 1));
    }

    #[test]
    fn recognizes_explicit_rejection_messages() {
        assert!(is_explicit_rejection("您好，您的经历和岗位不太合适"));
        assert!(is_explicit_rejection("这个职位已经招满了"));
        assert!(is_explicit_rejection("目前没有 HC，感谢关注"));
    }

    #[test]
    fn recognizes_interview_invitations_without_false_positives() {
        assert!(is_interview_invite("您好，邀请您参加明天下午3点的视频面试"));
        assert!(is_interview_invite("发您腾讯会议链接，咱们约一下一面时间"));
        assert!(!is_interview_invite("您好，可以发一份最新简历吗？"));
        assert!(!is_interview_invite(
            "不好意思，这个岗位暂时不考虑，面试取消"
        ));
    }

    #[test]
    fn dual_track_state_machine_advances_forward_and_preserves_manual_high_stages() {
        let later_ms = parse_local_datetime("2026-08-19 10:00:00")
            .unwrap()
            .timestamp_millis();
        let mut applied_job = job("j-advance");
        applied_job.pipeline_stage = Some(JobPipelineStage::Applied);
        let invite_signal = SyncedJobSignal {
            job_id: "j-advance".into(),
            platform: "boss".into(),
            unread_count: 1,
            last_message_preview: Some("您好，邀请您参加明天下午面试".into()),
            last_message_at: Some(later_ms),
            last_message_received: Some(true),
            platform_status_tag: Some("约面试".into()),
            interview_invited: true,
            rejected_by_platform: false,
            hr_read: false,
            updated_at: "now".into(),
        };
        let mut signals = std::collections::HashMap::new();
        signals.insert("j-advance".into(), invite_signal);

        let mut offer_job = job("j-offer");
        offer_job.pipeline_stage = Some(JobPipelineStage::Offer);
        signals.insert(
            "j-offer".into(),
            SyncedJobSignal {
                job_id: "j-offer".into(),
                platform: "boss".into(),
                unread_count: 1,
                last_message_preview: Some("好的收到".into()),
                last_message_at: Some(later_ms + 1_000),
                last_message_received: Some(true),
                ..Default::default()
            },
        );

        let items = build_job_list_items_with_signals(&[applied_job, offer_job], &[], &signals);
        let advanced = items.iter().find(|i| i.job.id == "j-advance").unwrap();
        let kept_offer = items.iter().find(|i| i.job.id == "j-offer").unwrap();

        assert_eq!(
            advanced.communication_status,
            CommunicationStatus::InterviewInvited
        );
        assert_eq!(
            advanced.effective_stage,
            JobPipelineStage::InterviewScheduled
        );
        assert_eq!(advanced.unread_count, 1);
        assert_eq!(
            advanced.latest_message.as_deref(),
            Some("您好，邀请您参加明天下午面试")
        );
        // Offer 阶段不会被同步覆盖回 Replied
        assert_eq!(kept_offer.effective_stage, JobPipelineStage::Offer);
    }

    #[test]
    fn manual_drag_back_sticks_until_newer_signal_arrives() {
        let signal_ms = parse_local_datetime("2026-08-19 10:00:00")
            .unwrap()
            .timestamp_millis();
        let mut dragged = job("j-drag-back");
        dragged.pipeline_stage = Some(JobPipelineStage::Replied);
        // 用户在 10:05 手工拖回纠正误判
        dragged.updated_at = "2026-08-19 10:05:00".into();

        let mut signals = std::collections::HashMap::new();
        signals.insert(
            "j-drag-back".into(),
            SyncedJobSignal {
                job_id: "j-drag-back".into(),
                platform: "boss".into(),
                unread_count: 0,
                last_message_preview: Some("邀请您参加面试".into()),
                last_message_at: Some(signal_ms),
                last_message_received: Some(true),
                interview_invited: true,
                ..Default::default()
            },
        );

        let items =
            build_job_list_items_with_signals(std::slice::from_ref(&dragged), &[], &signals);
        assert_eq!(items[0].effective_stage, JobPipelineStage::Replied);

        // 10:30 收到更新的真实邀约消息，应自动推进回 InterviewScheduled
        let newer_ms = parse_local_datetime("2026-08-19 10:30:00")
            .unwrap()
            .timestamp_millis();
        signals.get_mut("j-drag-back").unwrap().last_message_at = Some(newer_ms);
        let items_after = build_job_list_items_with_signals(&[dragged], &[], &signals);
        assert_eq!(
            items_after[0].effective_stage,
            JobPipelineStage::InterviewScheduled
        );
    }

    #[test]
    fn newer_interview_invite_overrides_older_rejection_chronologically() {
        let items = build_job_list_items(
            vec![job("j-revived"), job("j-later-rejected")],
            vec![
                message("j-revived", 1, true, "这个岗位暂时不合适", 1000),
                message("j-revived", 2, true, "另一个组想邀请您参加面试", 2000),
                message("j-later-rejected", 3, true, "邀请您参加面试", 1000),
                message(
                    "j-later-rejected",
                    4,
                    true,
                    "不好意思岗位已招满，暂不考虑",
                    2000,
                ),
            ],
        );
        let revived = items.iter().find(|i| i.job.id == "j-revived").unwrap();
        let later_rejected = items
            .iter()
            .find(|i| i.job.id == "j-later-rejected")
            .unwrap();
        assert_eq!(
            revived.communication_status,
            CommunicationStatus::InterviewInvited
        );
        assert_eq!(
            revived.effective_stage,
            JobPipelineStage::InterviewScheduled
        );
        assert_eq!(
            later_rejected.communication_status,
            CommunicationStatus::Rejected
        );
        assert_eq!(later_rejected.effective_stage, JobPipelineStage::Rejected);
    }

    #[test]
    fn does_not_treat_normal_replies_as_rejection() {
        assert!(!is_explicit_rejection("你好，可以发一份简历吗？"));
        assert!(!is_explicit_rejection("感谢关注，我们先沟通一下"));
    }

    #[test]
    fn keeps_replied_and_rejected_received_only() {
        let items = build_job_list_items(
            vec![job("self-only"), job("hr-replied"), job("hr-rejected")],
            vec![
                message("self-only", 1, false, "我主动发了一条消息", 10),
                message("hr-replied", 2, true, "可以发一份简历吗？", 20),
                message("hr-rejected", 3, true, "这个岗位暂不考虑", 30),
            ],
        );

        let self_only = items.iter().find(|item| item.job.id == "self-only").unwrap();
        let hr_replied = items
            .iter()
            .find(|item| item.job.id == "hr-replied")
            .unwrap();
        let hr_rejected = items
            .iter()
            .find(|item| item.job.id == "hr-rejected")
            .unwrap();

        assert_eq!(self_only.communication_status, CommunicationStatus::NoReply);
        assert_eq!(hr_replied.communication_status, CommunicationStatus::Replied);
        assert_eq!(
            hr_rejected.communication_status,
            CommunicationStatus::Rejected
        );
    }

    #[test]
    fn latest_message_ignores_blank_text_and_empty_job_id() {
        let items = build_job_list_items(
            vec![job("job-1"), job("job-2")],
            vec![
                message("job-1", 1, true, "有效消息", 10),
                message("job-1", 2, true, "   ", 20),
                message("", 3, true, "无法关联岗位", 30),
            ],
        );

        let job_1 = items.iter().find(|item| item.job.id == "job-1").unwrap();
        let job_2 = items.iter().find(|item| item.job.id == "job-2").unwrap();

        assert_eq!(job_1.latest_message.as_deref(), Some("有效消息"));
        assert_eq!(job_1.latest_message_at, Some(10));
        assert_eq!(job_2.latest_message, None);
        assert_eq!(job_2.latest_message_at, None);
        assert_eq!(job_2.latest_message_received, None);
    }

    #[test]
    fn latest_message_uses_mid_as_tiebreaker_for_same_millisecond() {
        let items = build_job_list_items(
            vec![job("job-1")],
            vec![
                message("job-1", 10, true, "同毫秒较小 mid", 100),
                message("job-1", 12, false, "同毫秒较大 mid", 100),
                message("job-1", 11, true, "更早时间", 99),
            ],
        );

        let item = items.iter().find(|item| item.job.id == "job-1").unwrap();

        assert_eq!(item.latest_message.as_deref(), Some("同毫秒较大 mid"));
        assert_eq!(item.latest_message_at, Some(100));
        assert_eq!(item.latest_message_received, Some(false));
    }

    #[test]
    fn enriches_cross_platform_siblings_and_company_reply_stats_across_legal_entities() {
        let mut boss_bd = job("boss-bd-1");
        boss_bd.platform = "boss".into();
        boss_bd.company_name = "字节跳动".into();
        boss_bd.title = "Rust 开发工程师".into();
        boss_bd.created_at = "2026-12-01 10:00:00".into();

        let mut job51_bd = job("51job:20001");
        job51_bd.platform = "51job".into();
        job51_bd.company_name = "北京字节跳动科技有限公司".into();
        job51_bd.title = "后端研发工程师".into();
        job51_bd.pipeline_stage = Some(JobPipelineStage::Rejected);
        job51_bd.created_at = "2026-12-02 10:00:00".into();

        let mut liepin_bd = job("liepin:30001");
        liepin_bd.platform = "liepin".into();
        liepin_bd.company_name = "字节跳动(上海)".into();
        liepin_bd.title = "基础架构开发".into();
        liepin_bd.created_at = "2026-11-30 10:00:00".into();

        let mut single_tencent = job("boss-tx-1");
        single_tencent.platform = "boss".into();
        single_tencent.company_name = "腾讯科技（深圳）有限公司".into();
        single_tencent.title = "Go 开发".into();

        let items = build_job_list_items(
            vec![boss_bd, job51_bd, liepin_bd, single_tencent],
            vec![message(
                "boss-bd-1",
                1,
                true,
                "您好，可以发一份简历看看吗？",
                1_000,
            )],
        );

        let boss_item = items.iter().find(|i| i.job.id == "boss-bd-1").unwrap();
        assert_eq!(boss_item.canonical_company, "字节跳动");
        assert_eq!(boss_item.cross_platform_siblings.len(), 2);
        assert_eq!(boss_item.cross_platform_siblings[0].id, "51job:20001");
        assert_eq!(boss_item.cross_platform_siblings[0].platform, "51job");
        assert!(boss_item.cross_platform_siblings[0].is_rejected);
        assert_eq!(
            boss_item.cross_platform_siblings[0].stage,
            JobPipelineStage::Rejected
        );
        assert!(boss_item.cross_platform_siblings[0].created_at > 0);
        assert_eq!(boss_item.cross_platform_siblings[1].id, "liepin:30001");
        assert_eq!(boss_item.cross_platform_siblings[1].platform, "liepin");
        assert!(!boss_item.cross_platform_siblings[1].is_rejected);

        let stats = boss_item
            .company_reply_stats
            .as_ref()
            .expect("3 tracked jobs must populate company_reply_stats");
        assert_eq!(stats.total_jobs, 3);
        assert_eq!(stats.replied_jobs, 1);
        assert_eq!(stats.rejected_jobs, 1);
        assert!((stats.reply_rate - (100.0 / 3.0)).abs() < 0.01);

        let tencent_item = items.iter().find(|i| i.job.id == "boss-tx-1").unwrap();
        assert_eq!(tencent_item.canonical_company, "腾讯");
        assert!(tencent_item.cross_platform_siblings.is_empty());
        assert!(tencent_item.company_reply_stats.is_none());
    }

    #[test]
    fn job_list_populates_extracted_interview_hint_only_when_interview_at_is_blank() {
        let blank_job = job("j-need-hint");
        let mut scheduled_job = job("j-already-set");
        scheduled_job.interview_at = Some("2026-12-06 10:00".into());

        let items = build_job_list_items(
            vec![blank_job, scheduled_job],
            vec![
                message(
                    "j-need-hint",
                    1,
                    true,
                    "您好，邀请您参加12月5日 下午2点半视频面试 https://meeting.tencent.com/dm/room1",
                    1_000,
                ),
                message(
                    "j-already-set",
                    2,
                    true,
                    "您好，邀请您参加明天下午3点视频面试 https://meeting.tencent.com/dm/room2",
                    2_000,
                ),
            ],
        );

        let need_hint = items.iter().find(|i| i.job.id == "j-need-hint").unwrap();
        let hint = need_hint
            .extracted_interview_hint
            .as_ref()
            .expect("interview_at 为空时必须填充约面提示");
        assert_eq!(hint.suggested_time, "12月5日 14:30");
        assert_eq!(
            hint.meeting_link.as_deref(),
            Some("https://meeting.tencent.com/dm/room1")
        );

        let already_set = items.iter().find(|i| i.job.id == "j-already-set").unwrap();
        assert!(
            already_set.extracted_interview_hint.is_none(),
            "已填写 interview_at 时不应重复提示"
        );
    }

    #[test]
    fn classify_message_signal_matches_rejection_and_interview_with_single_pass() {
        assert_eq!(
            classify_message_signal("抱歉，暂时 不太合适 这次岗位"),
            MessageSignalKind::Rejection
        );
        // 拒信优先于约面关键词
        assert_eq!(
            classify_message_signal("很遗憾本次面试不通过，暂不考虑"),
            MessageSignalKind::Rejection
        );
        assert_eq!(
            classify_message_signal("您好，邀请你参加一面，腾讯会议时间发你"),
            MessageSignalKind::InterviewInvite
        );
        assert_eq!(
            classify_message_signal("收到简历了，我看一下"),
            MessageSignalKind::Neutral
        );
    }
}
