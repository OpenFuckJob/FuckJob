use crate::command::base::CommandResult;
use crate::config;
use crate::dao::model::{ChatMessageRecord, InterviewJobAnalysis, JobDetail, JobPipelineStage};
use crate::dao::sync_state_dao::{self, SyncedJobSignal};
use crate::dao::{analysis_dao, chat_message_dao, decision_audit_dao, job_detail_dao};
use chrono::{Duration, Local, NaiveDate, TimeZone};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use super::{
    is_explicit_rejection, is_interview_invite, parse_local_datetime, resolve_effective_stage,
    CommunicationStatus,
};

#[derive(Debug, Default, Serialize)]
pub struct OverviewMetrics {
    pub total_jobs: usize,
    pub communicated_jobs: usize,
    pub replied_jobs: usize,
    pub reply_rate: f64,
    pub interview_jobs: usize,
    pub interview_rate: f64,
    pub resume_sent_jobs: usize,
    pub high_match_jobs: usize,
    /// 窗口内已经跑过 AI 分析的岗位数，用于区分「没数据」和「匹配度低」
    pub analyzed_jobs: usize,
}

#[derive(Debug, Serialize)]
pub struct OverviewDailyActivity {
    pub date: String,
    pub jobs: usize,
    pub replies: usize,
    pub communicated: usize,
    pub resume_sent: usize,
    pub high_match: usize,
}

/// 岗位来源分布切片
#[derive(Debug, Serialize)]
pub struct OverviewSourceSlice {
    pub source: String,
    pub count: usize,
}

/// 按求职方案、平台、关键词、打招呼模式或薪资区间聚合的投递转化对比
#[derive(Debug, Serialize, PartialEq)]
pub struct OverviewAttribution {
    pub label: String,
    pub total_jobs: usize,
    pub communicated_jobs: usize,
    pub replied_jobs: usize,
    pub reply_rate: f64,
    pub interview_jobs: usize,
    pub interview_rate: f64,
    pub resume_sent_jobs: usize,
}

#[derive(Debug, Serialize)]
pub struct OverviewConversation {
    pub job_id: String,
    pub company_name: String,
    pub title: String,
    pub last_message: String,
    pub last_message_at: i64,
    /// 最后一条消息是否来自招聘方
    pub received: bool,
    /// 会话内是否出现过招聘方消息
    pub has_reply: bool,
    pub message_count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OverviewRecommendation {
    pub id: String,
    pub kind: String, // "promote_variant" | "pause_query" | "raise_threshold" | "lower_threshold" | "info"
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub action_label: Option<String>,
    #[serde(default)]
    pub action_payload: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct JobSearchOverview {
    pub days: u32,
    pub metrics: OverviewMetrics,
    /// 上一个等长周期的指标，用于计算环比变化
    pub previous_metrics: OverviewMetrics,
    pub daily_activity: Vec<OverviewDailyActivity>,
    pub source_distribution: Vec<OverviewSourceSlice>,
    pub active_conversations: Vec<OverviewConversation>,
    /// 按求职方案聚合的转化对比（哪个简历/方向方案回复率更高）
    pub profile_attribution: Vec<OverviewAttribution>,
    /// 按招聘平台聚合的转化对比
    pub platform_attribution: Vec<OverviewAttribution>,
    /// 按搜索关键词聚合的转化对比
    pub query_attribution: Vec<OverviewAttribution>,
    /// 按打招呼模式聚合的转化对比
    pub greet_mode_attribution: Vec<OverviewAttribution>,
    /// 按打招呼 A/B 变体聚合的转化对比
    #[serde(default)]
    pub greet_variant_attribution: Vec<OverviewAttribution>,
    /// 按薪资区间聚合的转化对比
    pub salary_band_attribution: Vec<OverviewAttribution>,
    /// 对比不同策略高/低转化的一句话可行动洞察
    pub insight_summary: Option<String>,
    /// 可执行的高信号转化优化建议（最多 3 条）
    #[serde(default)]
    pub recommendations: Vec<OverviewRecommendation>,
    /// 高匹配的判定分数线，取自默认求职方案的岗位分析配置
    pub high_match_score: u8,
}

/// `days` 为 0 表示全部时间（不限制周期，环比置零），其余表示最近精确 N 天
#[tauri::command]
pub async fn job_search_overview(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
) -> CommandResult<JobSearchOverview> {
    match tokio::task::spawn_blocking(move || {
        // 概览是跨方案的全局视图，阈值取默认方案；读不到配置时回落到内置默认值
        let high_match_score = config::load_app_config_inner(app_handle)
            .ok()
            .and_then(|app_config| {
                app_config
                    .job_profile(None)
                    .ok()
                    .map(|profile| profile.analysis_config.high_match_score)
            })
            .unwrap_or(config::DEFAULT_HIGH_MATCH_SCORE);

        build_job_search_overview(days.unwrap_or(30).clamp(0, 365), high_match_score)
    })
    .await
    {
        Ok(Ok(overview)) => CommandResult::ok(overview),
        Ok(Err(error)) => CommandResult::err(error.to_string()),
        Err(join_err) => CommandResult::err(format!("求职概览统计任务异常退出: {join_err}")),
    }
}

/// 单个统计周期的取数结果
struct PeriodSnapshot<'a> {
    metrics: OverviewMetrics,
    jobs: Vec<&'a JobDetail>,
    messages: Vec<&'a ChatMessageRecord>,
    signals: HashMap<String, SyncedJobSignal>,
    effective_stages: HashMap<String, JobPipelineStage>,
}

pub(super) fn is_interview_stage(stage: JobPipelineStage) -> bool {
    matches!(
        stage,
        JobPipelineStage::InterviewScheduled
            | JobPipelineStage::Interviewing
            | JobPipelineStage::Offer
    )
}

fn signal_indicates_reply(signal: Option<&SyncedJobSignal>) -> bool {
    signal.is_some_and(|s| s.unread_count > 0 || s.last_message_received == Some(true))
}

fn signal_indicates_communication(signal: Option<&SyncedJobSignal>) -> bool {
    signal_indicates_reply(signal)
        || signal.is_some_and(|s| {
            s.last_message_preview
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
                || s.last_message_at.is_some_and(|ts| ts > 0)
                || s.interview_invited
                || s.rejected_by_platform
        })
}

fn job_indicates_interview(
    job_id: &str,
    signals: &HashMap<String, SyncedJobSignal>,
    effective_stages: &HashMap<String, JobPipelineStage>,
) -> bool {
    signals
        .get(job_id)
        .is_some_and(|s| s.interview_invited)
        || effective_stages
            .get(job_id)
            .copied()
            .is_some_and(is_interview_stage)
}

pub(super) fn compute_effective_stages(
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
) -> HashMap<String, JobPipelineStage> {
    let mut replied_job_ids: HashSet<&str> = HashSet::new();
    let mut latest_rejected_at: HashMap<&str, (i64, i64)> = HashMap::new();
    let mut latest_interview_at: HashMap<&str, (i64, i64)> = HashMap::new();
    let mut latest_received_ts_by_job_id: HashMap<&str, i64> = HashMap::new();

    for message in messages
        .iter()
        .filter(|message| !message.job_id.is_empty() && !message.text.trim().is_empty())
    {
        if message.received {
            replied_job_ids.insert(message.job_id.as_str());
            let key = (message.time, message.mid);
            latest_received_ts_by_job_id
                .entry(message.job_id.as_str())
                .and_modify(|ts| {
                    if message.time > *ts {
                        *ts = message.time;
                    }
                })
                .or_insert(message.time);
            if is_explicit_rejection(&message.text) {
                latest_rejected_at
                    .entry(message.job_id.as_str())
                    .and_modify(|cur| {
                        if key > *cur {
                            *cur = key;
                        }
                    })
                    .or_insert(key);
            } else if is_interview_invite(&message.text) {
                latest_interview_at
                    .entry(message.job_id.as_str())
                    .and_modify(|cur| {
                        if key > *cur {
                            *cur = key;
                        }
                    })
                    .or_insert(key);
            }
        }
    }

    jobs.iter()
        .map(|job| {
            let signal = signals.get(&job.id);
            let unread_count = signal.map(|s| s.unread_count).unwrap_or(0);
            let signal_preview = signal
                .and_then(|s| s.last_message_preview.as_deref())
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let signal_replied = signal_indicates_reply(signal);
            let signal_rejected = signal.is_some_and(|s| s.rejected_by_platform)
                || (signal_replied && signal_preview.is_some_and(is_explicit_rejection));
            let signal_interview = signal.is_some_and(|s| s.interview_invited)
                || (signal_replied && signal_preview.is_some_and(is_interview_invite));
            let sig_ts = signal.and_then(|s| s.last_message_at).unwrap_or(0);
            let latest_received_msg_ts = latest_received_ts_by_job_id
                .get(job.id.as_str())
                .copied()
                .unwrap_or(0);
            let latest_signal_ts_ms = sig_ts.max(latest_received_msg_ts);

            let reject_key = match (
                latest_rejected_at.get(job.id.as_str()).copied(),
                signal_rejected,
            ) {
                (Some(m), true) => Some(m.max((sig_ts, 0))),
                (Some(m), false) => Some(m),
                (None, true) => Some((sig_ts, 0)),
                (None, false) => None,
            };
            let interview_key = match (
                latest_interview_at.get(job.id.as_str()).copied(),
                signal_interview,
            ) {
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
                    } else if signal_replied && signal_preview.is_some_and(is_interview_invite) {
                        CommunicationStatus::InterviewInvited
                    } else {
                        CommunicationStatus::Rejected
                    }
                }
                (Some(_), None) => CommunicationStatus::Rejected,
                (None, Some(_)) => CommunicationStatus::InterviewInvited,
                (None, None) => {
                    if replied_job_ids.contains(job.id.as_str()) || signal_replied {
                        CommunicationStatus::Replied
                    } else {
                        CommunicationStatus::NoReply
                    }
                }
            };

            let stage = resolve_effective_stage(
                job,
                communication_status,
                unread_count,
                signal,
                latest_signal_ts_ms,
            );
            (job.id.clone(), stage)
        })
        .collect()
}

fn signal_in_window(
    signal: &SyncedJobSignal,
    start: chrono::DateTime<Local>,
    end: chrono::DateTime<Local>,
) -> bool {
    let start_millis = start.timestamp_millis();
    let end_millis = end.timestamp_millis();
    if let Some(ts) = signal.last_message_at.filter(|ts| *ts > 0) {
        return ts >= start_millis && ts < end_millis;
    }
    parse_local_datetime(&signal.updated_at).is_some_and(|time| time >= start && time < end)
}

fn collect_all_time<'a>(
    jobs: &'a [JobDetail],
    messages: &'a [ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
    high_match_ids: &HashSet<&str>,
    analyzed_ids: &HashSet<&str>,
) -> PeriodSnapshot<'a> {
    let effective_stages = compute_effective_stages(jobs, messages, signals);
    let selected_jobs: Vec<&JobDetail> = jobs.iter().collect();
    let selected_messages: Vec<&ChatMessageRecord> = messages
        .iter()
        .filter(|message| !message.job_id.is_empty())
        .collect();
    let msg_job_ids: HashSet<&str> = selected_messages
        .iter()
        .map(|message| message.job_id.as_str())
        .collect();
    let received_msg_job_ids: HashSet<&str> = selected_messages
        .iter()
        .filter(|message| message.received)
        .map(|message| message.job_id.as_str())
        .collect();

    let mut communicated_jobs = 0usize;
    let mut replied_jobs = 0usize;
    let mut interview_jobs = 0usize;
    for job in &selected_jobs {
        let signal = signals.get(job.id.as_str());
        let is_interview = job_indicates_interview(job.id.as_str(), signals, &effective_stages);
        let is_replied = job.is_reply
            || received_msg_job_ids.contains(job.id.as_str())
            || signal_indicates_reply(signal)
            || is_interview;
        let is_communicated = is_replied
            || msg_job_ids.contains(job.id.as_str())
            || signal_indicates_communication(signal);

        if is_communicated {
            communicated_jobs += 1;
        }
        if is_replied {
            replied_jobs += 1;
        }
        if is_interview {
            interview_jobs += 1;
        }
    }

    let metrics = OverviewMetrics {
        total_jobs: selected_jobs.len(),
        communicated_jobs,
        replied_jobs,
        reply_rate: if communicated_jobs == 0 {
            0.0
        } else {
            replied_jobs as f64 * 100.0 / communicated_jobs as f64
        },
        interview_jobs,
        interview_rate: if communicated_jobs == 0 {
            0.0
        } else {
            interview_jobs as f64 * 100.0 / communicated_jobs as f64
        },
        resume_sent_jobs: selected_jobs
            .iter()
            .filter(|job| job.is_send_resume)
            .count(),
        high_match_jobs: selected_jobs
            .iter()
            .filter(|job| high_match_ids.contains(job.id.as_str()))
            .count(),
        analyzed_jobs: selected_jobs
            .iter()
            .filter(|job| analyzed_ids.contains(job.id.as_str()))
            .count(),
    };

    PeriodSnapshot {
        metrics,
        jobs: selected_jobs,
        messages: selected_messages,
        signals: signals.clone(),
        effective_stages,
    }
}

/// 统计窗口取严格半开区间 [start, end)，所有回复/约面/投递信号均限制在本窗口内，
/// 防止当前周期新发生的回复或约面泄露进上期环比指标。
#[allow(clippy::too_many_arguments)]
fn collect_period<'a>(
    jobs: &'a [JobDetail],
    messages: &'a [ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
    any_received_msg_job_ids: &HashSet<&str>,
    any_reply_signal_job_ids: &HashSet<&str>,
    high_match_ids: &HashSet<&str>,
    analyzed_ids: &HashSet<&str>,
    start: chrono::DateTime<Local>,
    end: chrono::DateTime<Local>,
) -> PeriodSnapshot<'a> {
    let start_millis = start.timestamp_millis();
    let end_millis = end.timestamp_millis();
    let period_signals: HashMap<String, SyncedJobSignal> = signals
        .iter()
        .filter(|(_, signal)| signal_in_window(signal, start, end))
        .map(|(job_id, signal)| (job_id.clone(), signal.clone()))
        .collect();
    let recent_message_job_ids: HashSet<&str> = messages
        .iter()
        .filter(|message| message.time >= start_millis && message.time < end_millis)
        .map(|message| message.job_id.as_str())
        .collect();

    let selected_jobs: Vec<&JobDetail> = jobs
        .iter()
        .filter(|job| {
            recent_message_job_ids.contains(job.id.as_str())
                || period_signals.contains_key(job.id.as_str())
                || job
                    .resume_sent_at
                    .as_deref()
                    .into_iter()
                    .chain([job.updated_at.as_str(), job.created_at.as_str()])
                    .filter_map(parse_local_datetime)
                    .any(|time| time >= start && time < end)
        })
        .collect();
    let selected_job_ids: HashSet<&str> = selected_jobs.iter().map(|job| job.id.as_str()).collect();
    let selected_messages: Vec<&ChatMessageRecord> = messages
        .iter()
        .filter(|message| {
            selected_job_ids.contains(message.job_id.as_str())
                && message.time >= start_millis
                && message.time < end_millis
        })
        .collect();
    let period_messages_owned: Vec<ChatMessageRecord> =
        selected_messages.iter().map(|m| (*m).clone()).collect();

    let scoped_jobs: Vec<JobDetail> = selected_jobs
        .iter()
        .map(|job| {
            let updated_in_window = parse_local_datetime(&job.updated_at)
                .is_some_and(|time| time >= start && time < end);
            let has_external_reply_evidence = any_received_msg_job_ids.contains(job.id.as_str())
                || any_reply_signal_job_ids.contains(job.id.as_str());
            let mut scoped = (*job).clone();
            if !updated_in_window {
                scoped.pipeline_stage = None;
            }
            if !updated_in_window || has_external_reply_evidence {
                scoped.is_reply = false;
            }
            scoped
        })
        .collect();
    let effective_stages =
        compute_effective_stages(&scoped_jobs, &period_messages_owned, &period_signals);

    let msg_job_ids: HashSet<&str> = selected_messages
        .iter()
        .map(|message| message.job_id.as_str())
        .collect();
    let received_msg_job_ids: HashSet<&str> = selected_messages
        .iter()
        .filter(|message| message.received)
        .map(|message| message.job_id.as_str())
        .collect();

    let mut communicated_jobs = 0usize;
    let mut replied_jobs = 0usize;
    let mut interview_jobs = 0usize;
    let mut resume_sent_jobs = 0usize;
    for (job, scoped) in selected_jobs.iter().zip(scoped_jobs.iter()) {
        let signal = period_signals.get(job.id.as_str());
        let is_interview =
            job_indicates_interview(job.id.as_str(), &period_signals, &effective_stages);
        let is_replied = scoped.is_reply
            || received_msg_job_ids.contains(job.id.as_str())
            || signal_indicates_reply(signal)
            || is_interview;
        let is_communicated = is_replied
            || msg_job_ids.contains(job.id.as_str())
            || signal_indicates_communication(signal);

        if is_communicated {
            communicated_jobs += 1;
        }
        if is_replied {
            replied_jobs += 1;
        }
        if is_interview {
            interview_jobs += 1;
        }
        if job.is_send_resume {
            let sent_in_window = match job.resume_sent_at.as_deref().and_then(parse_local_datetime)
            {
                Some(ts) => ts >= start && ts < end,
                None => [job.updated_at.as_str(), job.created_at.as_str()]
                    .into_iter()
                    .filter_map(parse_local_datetime)
                    .any(|time| time >= start && time < end),
            };
            if sent_in_window {
                resume_sent_jobs += 1;
            }
        }
    }

    let metrics = OverviewMetrics {
        total_jobs: selected_jobs.len(),
        communicated_jobs,
        replied_jobs,
        reply_rate: if communicated_jobs == 0 {
            0.0
        } else {
            replied_jobs as f64 * 100.0 / communicated_jobs as f64
        },
        interview_jobs,
        interview_rate: if communicated_jobs == 0 {
            0.0
        } else {
            interview_jobs as f64 * 100.0 / communicated_jobs as f64
        },
        resume_sent_jobs,
        high_match_jobs: selected_jobs
            .iter()
            .filter(|job| high_match_ids.contains(job.id.as_str()))
            .count(),
        analyzed_jobs: selected_jobs
            .iter()
            .filter(|job| analyzed_ids.contains(job.id.as_str()))
            .count(),
    };

    PeriodSnapshot {
        metrics,
        jobs: selected_jobs,
        messages: selected_messages,
        signals: period_signals,
        effective_stages,
    }
}

fn start_of_local_date(
    date: NaiveDate,
    fallback: chrono::DateTime<Local>,
) -> chrono::DateTime<Local> {
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .unwrap_or(fallback)
}

fn start_of_day(moment: chrono::DateTime<Local>) -> chrono::DateTime<Local> {
    start_of_local_date(moment.date_naive(), moment)
}

/// 岗位来源平台展示名，与岗位管理页的判定保持一致
pub(super) fn platform_label(job: &JobDetail) -> &'static str {
    if job.platform == "51job" || job.id.starts_with("51job:") {
        "前程无忧"
    } else if job.platform == "liepin" || job.id.starts_with("liepin:") {
        "猎聘"
    } else {
        "BOSS 直聘"
    }
}

fn build_source_distribution(jobs: &[&JobDetail]) -> Vec<OverviewSourceSlice> {
    let mut counter: HashMap<&'static str, usize> = HashMap::new();
    for job in jobs {
        *counter.entry(platform_label(job)).or_default() += 1;
    }
    let mut slices: Vec<OverviewSourceSlice> = counter
        .into_iter()
        .map(|(source, count)| OverviewSourceSlice {
            source: source.to_string(),
            count,
        })
        .collect();
    // 「其他」固定排在末尾，其余按数量降序
    slices.sort_by(|left, right| {
        let rank = |slice: &OverviewSourceSlice| u8::from(slice.source == "其他");
        rank(left)
            .cmp(&rank(right))
            .then(right.count.cmp(&left.count))
            .then(left.source.cmp(&right.source))
    });
    slices
}

const SALARY_BAND_ORDER: &[&str] = &["15K以下", "15-25K", "25-40K", "40K以上", "其他/面议"];

fn salary_band_label(raw_salary: &str) -> &'static str {
    match crate::utils::salary::parse_salary(raw_salary) {
        Some(parsed) if parsed.unit == crate::utils::salary::SalaryUnit::MonthlyK => {
            let midpoint = (parsed.min + parsed.max) / 2.0;
            if midpoint < 15.0 {
                "15K以下"
            } else if midpoint < 25.0 {
                "15-25K"
            } else if midpoint < 40.0 {
                "25-40K"
            } else {
                "40K以上"
            }
        }
        _ => "其他/面议",
    }
}

fn greet_mode_display_label(mode: Option<&str>) -> String {
    match mode.map(str::trim).filter(|value| !value.is_empty()) {
        Some("llm") => "AI 定制招呼".to_string(),
        Some("static") | Some("template") => "固定模板".to_string(),
        Some("direct") => "直接投递".to_string(),
        Some(other) => other.to_string(),
        None => "历史 / 未记录".to_string(),
    }
}

const DEFAULT_GREET_VARIANT_LABEL: &str = "默认开场白";
const MAX_OVERVIEW_RECOMMENDATIONS: usize = 3;

fn is_unattributed_label(label: &str) -> bool {
    matches!(
        label,
        "历史 / 未归属" | "历史 / 未记录" | DEFAULT_GREET_VARIANT_LABEL
    )
}

fn best_vs_worst_pair(
    rows: &[OverviewAttribution],
) -> Option<(&OverviewAttribution, &OverviewAttribution, f64)> {
    let eligible: Vec<&OverviewAttribution> = rows
        .iter()
        .filter(|row| !is_unattributed_label(&row.label) && row.communicated_jobs >= 3)
        .collect();
    if eligible.len() < 2 {
        return None;
    }
    let best = eligible.iter().copied().max_by(|a, b| {
        a.reply_rate
            .total_cmp(&b.reply_rate)
            .then_with(|| a.interview_rate.total_cmp(&b.interview_rate))
            .then_with(|| a.communicated_jobs.cmp(&b.communicated_jobs))
            .then_with(|| b.label.cmp(&a.label))
    })?;
    let worst = eligible.iter().copied().min_by(|a, b| {
        a.reply_rate
            .total_cmp(&b.reply_rate)
            .then_with(|| a.interview_rate.total_cmp(&b.interview_rate))
            .then_with(|| a.communicated_jobs.cmp(&b.communicated_jobs))
            .then_with(|| a.label.cmp(&b.label))
    })?;
    if best.label == worst.label {
        return None;
    }
    let gap = best.reply_rate - worst.reply_rate;
    (gap >= 1.0).then_some((best, worst, gap))
}

fn build_insight_summary(
    profile_attribution: &[OverviewAttribution],
    query_attribution: &[OverviewAttribution],
    greet_mode_attribution: &[OverviewAttribution],
) -> Option<String> {
    let mut candidates: Vec<(f64, String)> = Vec::new();

    if let Some((best, worst, gap)) = best_vs_worst_pair(greet_mode_attribution) {
        candidates.push((
            gap,
            format!(
                "「{}」回复率 {:.0}%（{} 条），较「{}」高 {:.0} 个百分点，建议优先保持该打招呼策略。",
                best.label, best.reply_rate, best.communicated_jobs, worst.label, gap
            ),
        ));
    }
    if let Some((best, worst, gap)) = best_vs_worst_pair(profile_attribution) {
        candidates.push((
            gap,
            format!(
                "求职方案「{}」回复率 {:.0}%（{} 条），高于「{}」的 {:.0}%，建议适当向高转化方案倾斜配额。",
                best.label, best.reply_rate, best.communicated_jobs, worst.label, worst.reply_rate
            ),
        ));
    }
    if let Some((best, worst, gap)) = best_vs_worst_pair(query_attribution) {
        candidates.push((
            gap,
            format!(
                "搜索关键词「{}」回复率 {:.0}%（{} 条），高于「{}」的 {:.0}%，建议优先聚焦高回复关键词。",
                best.label, best.reply_rate, best.communicated_jobs, worst.label, worst.reply_rate
            ),
        ));
    }

    candidates
        .into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, text)| text)
}

fn build_overview_recommendations(
    metrics: &OverviewMetrics,
    greet_variant_attribution: &[OverviewAttribution],
    query_attribution: &[OverviewAttribution],
    audit_records: &[decision_audit_dao::DecisionAuditRecord],
) -> Vec<OverviewRecommendation> {
    let mut recommendations: Vec<OverviewRecommendation> = Vec::new();

    let mut eligible_variants: Vec<&OverviewAttribution> = greet_variant_attribution
        .iter()
        .filter(|row| !is_unattributed_label(&row.label) && row.communicated_jobs >= 3)
        .collect();
    if eligible_variants.len() >= 2 {
        eligible_variants.sort_by(|left, right| {
            right
                .reply_rate
                .total_cmp(&left.reply_rate)
                .then_with(|| right.interview_rate.total_cmp(&left.interview_rate))
                .then_with(|| right.communicated_jobs.cmp(&left.communicated_jobs))
                .then_with(|| left.label.cmp(&right.label))
        });
        let top = eligible_variants[0];
        let runner_up = eligible_variants[1];
        let gap = top.reply_rate - runner_up.reply_rate;
        if gap + 1e-9 >= 10.0 {
            recommendations.push(OverviewRecommendation {
                id: format!("promote_variant:{}", top.label),
                kind: "promote_variant".to_string(),
                title: format!("优先使用开场白「{}」", top.label),
                detail: format!(
                    "回复率 {:.0}% · {} 次沟通，领先「{}」{:.0} 个百分点",
                    top.reply_rate, top.communicated_jobs, runner_up.label, gap
                ),
                action_label: Some("优先使用该变体".to_string()),
                action_payload: Some(top.label.clone()),
            });
        }
    }

    let has_other_replies =
        metrics.reply_rate > 0.0 || query_attribution.iter().any(|row| row.replied_jobs > 0);
    let mut zero_reply_queries: Vec<&OverviewAttribution> = if has_other_replies {
        let mut rows: Vec<&OverviewAttribution> = query_attribution
            .iter()
            .filter(|row| {
                !is_unattributed_label(&row.label)
                    && row.communicated_jobs >= 5
                    && row.replied_jobs == 0
            })
            .collect();
        rows.sort_by(|left, right| {
            right
                .communicated_jobs
                .cmp(&left.communicated_jobs)
                .then_with(|| right.total_jobs.cmp(&left.total_jobs))
                .then_with(|| left.label.cmp(&right.label))
        });
        rows
    } else {
        Vec::new()
    };
    if let Some(worst_query) = zero_reply_queries.first().copied() {
        recommendations.push(OverviewRecommendation {
            id: format!("pause_query:{}", worst_query.label),
            kind: "pause_query".to_string(),
            title: format!("暂停搜索词「{}」", worst_query.label),
            detail: format!(
                "已沟通 {} 个岗位暂无回复，建议移出该词聚焦高回复方向",
                worst_query.communicated_jobs
            ),
            action_label: Some("移出搜索词".to_string()),
            action_payload: Some(worst_query.label.clone()),
        });
        zero_reply_queries.remove(0);
    }

    let mut total_skips = 0usize;
    let mut ai_skips = 0usize;
    for record in audit_records {
        if record.outcome.eq_ignore_ascii_case("skipped") {
            total_skips += 1;
            if record.category.eq_ignore_ascii_case("ai") {
                ai_skips += 1;
            }
        }
    }
    let ai_skips_low = ai_skips == 0 || (total_skips > 0 && ai_skips * 100 < total_skips * 25);
    if total_skips >= 10 && ai_skips * 100 >= total_skips * 45 {
        let ai_skip_pct = ai_skips as f64 * 100.0 / total_skips as f64;
        recommendations.push(OverviewRecommendation {
            id: "lower_threshold".to_string(),
            kind: "lower_threshold".to_string(),
            title: "调低语义筛选通过分".to_string(),
            detail: format!(
                "近期 {} 条跳过中 {:.0}% 来自 AI 语义复核，适当放宽可减少误杀",
                total_skips, ai_skip_pct
            ),
            action_label: Some("调低语义通过分".to_string()),
            action_payload: None,
        });
    } else if metrics.communicated_jobs >= 10
        && metrics.replied_jobs * 100 < metrics.communicated_jobs * 8
        && ai_skips_low
    {
        recommendations.push(OverviewRecommendation {
            id: "raise_threshold".to_string(),
            kind: "raise_threshold".to_string(),
            title: "调高岗位筛选阈值".to_string(),
            detail: format!(
                "近周期沟通 {} 个岗位回复率仅 {:.1}%，提高门槛可聚焦高契合岗位",
                metrics.communicated_jobs, metrics.reply_rate
            ),
            action_label: Some("调高筛选阈值".to_string()),
            action_payload: None,
        });
    }

    for extra_query in zero_reply_queries {
        if recommendations.len() >= MAX_OVERVIEW_RECOMMENDATIONS {
            break;
        }
        recommendations.push(OverviewRecommendation {
            id: format!("pause_query:{}", extra_query.label),
            kind: "pause_query".to_string(),
            title: format!("暂停搜索词「{}」", extra_query.label),
            detail: format!(
                "已沟通 {} 个岗位暂无回复，建议移出该词聚焦高回复方向",
                extra_query.communicated_jobs
            ),
            action_label: Some("移出搜索词".to_string()),
            action_payload: Some(extra_query.label.clone()),
        });
    }

    recommendations.truncate(MAX_OVERVIEW_RECOMMENDATIONS);
    recommendations
}

struct AttributionMessageIndex<'a> {
    message_job_ids: HashSet<&'a str>,
    received_job_ids: HashSet<&'a str>,
}

impl<'a> AttributionMessageIndex<'a> {
    fn from_messages(messages: &[&'a ChatMessageRecord]) -> Self {
        let mut message_job_ids = HashSet::with_capacity(messages.len());
        let mut received_job_ids = HashSet::new();
        for message in messages {
            message_job_ids.insert(message.job_id.as_str());
            if message.received {
                received_job_ids.insert(message.job_id.as_str());
            }
        }
        Self {
            message_job_ids,
            received_job_ids,
        }
    }
}

fn build_attribution<F>(
    jobs: &[&JobDetail],
    message_index: &AttributionMessageIndex<'_>,
    signals: &HashMap<String, SyncedJobSignal>,
    effective_stages: &HashMap<String, JobPipelineStage>,
    label_of: F,
) -> Vec<OverviewAttribution>
where
    F: Fn(&JobDetail) -> String,
{
    let message_job_ids = &message_index.message_job_ids;
    let received_job_ids = &message_index.received_job_ids;

    struct Bucket {
        total_jobs: usize,
        communicated_jobs: usize,
        replied_jobs: usize,
        interview_jobs: usize,
        resume_sent_jobs: usize,
    }

    let mut grouped: HashMap<String, Bucket> = HashMap::new();
    for job in jobs {
        let label = label_of(job);
        let entry = grouped.entry(label).or_insert(Bucket {
            total_jobs: 0,
            communicated_jobs: 0,
            replied_jobs: 0,
            interview_jobs: 0,
            resume_sent_jobs: 0,
        });
        entry.total_jobs += 1;
        let signal = signals.get(job.id.as_str());
        let is_interview = job_indicates_interview(job.id.as_str(), signals, effective_stages);
        let replied = job.is_reply
            || received_job_ids.contains(job.id.as_str())
            || signal_indicates_reply(signal)
            || is_interview;
        let communicated = replied
            || message_job_ids.contains(job.id.as_str())
            || signal_indicates_communication(signal);
        if communicated {
            entry.communicated_jobs += 1;
        }
        if replied {
            entry.replied_jobs += 1;
        }
        if is_interview {
            entry.interview_jobs += 1;
        }
        if job.is_send_resume {
            entry.resume_sent_jobs += 1;
        }
    }

    let mut rows: Vec<OverviewAttribution> = grouped
        .into_iter()
        .map(|(label, bucket)| OverviewAttribution {
            label,
            total_jobs: bucket.total_jobs,
            communicated_jobs: bucket.communicated_jobs,
            replied_jobs: bucket.replied_jobs,
            reply_rate: if bucket.communicated_jobs == 0 {
                0.0
            } else {
                bucket.replied_jobs as f64 * 100.0 / bucket.communicated_jobs as f64
            },
            interview_jobs: bucket.interview_jobs,
            interview_rate: if bucket.communicated_jobs == 0 {
                0.0
            } else {
                bucket.interview_jobs as f64 * 100.0 / bucket.communicated_jobs as f64
            },
            resume_sent_jobs: bucket.resume_sent_jobs,
        })
        .collect();

    rows.sort_by(|left, right| {
        right
            .total_jobs
            .cmp(&left.total_jobs)
            .then_with(|| left.label.cmp(&right.label))
    });
    rows
}

pub(super) fn build_job_search_overview(
    days: u32,
    high_match_score: u8,
) -> anyhow::Result<JobSearchOverview> {
    let jobs = job_detail_dao::try_list_shared();
    let messages = chat_message_dao::try_list_shared();
    let analyses = analysis_dao::try_list_shared();
    let signals = sync_state_dao::list_signals();
    let audit_records = decision_audit_dao::list_all().unwrap_or_default();
    Ok(build_job_search_overview_from_with_audit(
        &jobs,
        &messages,
        &analyses,
        &signals,
        &audit_records,
        days,
        high_match_score,
        Local::now(),
    ))
}

#[cfg(test)]
pub(super) fn build_job_search_overview_from(
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    analyses: &[InterviewJobAnalysis],
    signals: &HashMap<String, SyncedJobSignal>,
    days: u32,
    high_match_score: u8,
    now: chrono::DateTime<Local>,
) -> JobSearchOverview {
    build_job_search_overview_from_with_audit(
        jobs,
        messages,
        analyses,
        signals,
        &[],
        days,
        high_match_score,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_job_search_overview_from_with_audit(
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    analyses: &[InterviewJobAnalysis],
    signals: &HashMap<String, SyncedJobSignal>,
    audit_records: &[decision_audit_dao::DecisionAuditRecord],
    days: u32,
    high_match_score: u8,
    now: chrono::DateTime<Local>,
) -> JobSearchOverview {
    let high_match_ids: HashSet<&str> = analyses
        .iter()
        .filter(|analysis| {
            analysis.parse_error.is_none()
                && !analysis.fit_summary.trim().is_empty()
                && analysis.match_score >= high_match_score
        })
        .map(|analysis| analysis.job_id.as_str())
        .collect();
    let analyzed_ids: HashSet<&str> = analyses
        .iter()
        .filter(|analysis| {
            analysis.parse_error.is_none() && !analysis.fit_summary.trim().is_empty()
        })
        .map(|analysis| analysis.job_id.as_str())
        .collect();

    let (current, previous_metrics, active_window_ms) = if days == 0 {
        let all_time = collect_all_time(jobs, messages, signals, &high_match_ids, &analyzed_ids);
        (all_time, OverviewMetrics::default(), None)
    } else {
        let today = now.date_naive();
        let today_start = start_of_day(now);
        let window_end = start_of_local_date(
            today + Duration::days(1),
            today_start + Duration::days(1),
        );
        let window_start = start_of_local_date(
            today + Duration::days(1) - Duration::days(i64::from(days)),
            window_end - Duration::days(i64::from(days)),
        );
        let prev_start = start_of_local_date(
            today + Duration::days(1) - Duration::days(i64::from(days) * 2),
            window_start - Duration::days(i64::from(days)),
        );

        let any_received_msg_job_ids: HashSet<&str> = messages
            .iter()
            .filter(|message| message.received && !message.job_id.is_empty())
            .map(|message| message.job_id.as_str())
            .collect();
        let any_reply_signal_job_ids: HashSet<&str> = signals
            .iter()
            .filter(|(_, signal)| signal_indicates_reply(Some(signal)))
            .map(|(job_id, _)| job_id.as_str())
            .collect();

        let current = collect_period(
            jobs,
            messages,
            signals,
            &any_received_msg_job_ids,
            &any_reply_signal_job_ids,
            &high_match_ids,
            &analyzed_ids,
            window_start,
            window_end,
        );
        let previous = collect_period(
            jobs,
            messages,
            signals,
            &any_received_msg_job_ids,
            &any_reply_signal_job_ids,
            &high_match_ids,
            &analyzed_ids,
            prev_start,
            window_start,
        );
        (
            current,
            previous.metrics,
            Some((window_start.timestamp_millis(), window_end.timestamp_millis())),
        )
    };

    let source_distribution = build_source_distribution(&current.jobs);
    let attribution_messages = AttributionMessageIndex::from_messages(&current.messages);
    let profile_attribution = build_attribution(
        &current.jobs,
        &attribution_messages,
        &current.signals,
        &current.effective_stages,
        |job| {
            job.profile_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("历史 / 未归属")
                .to_string()
        },
    );
    let platform_attribution = build_attribution(
        &current.jobs,
        &attribution_messages,
        &current.signals,
        &current.effective_stages,
        |job| platform_label(job).to_string(),
    );
    let query_attribution = build_attribution(
        &current.jobs,
        &attribution_messages,
        &current.signals,
        &current.effective_stages,
        |job| {
            if job.source_kind.as_deref() == Some("recommend") {
                return "推荐位".to_string();
            }
            job.search_query
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .unwrap_or("历史 / 未记录")
                .to_string()
        },
    );
    let greet_mode_attribution = build_attribution(
        &current.jobs,
        &attribution_messages,
        &current.signals,
        &current.effective_stages,
        |job| greet_mode_display_label(job.greet_mode.as_deref()),
    );
    let has_named_greet_variant = current.jobs.iter().any(|job| {
        job.greet_variant
            .as_deref()
            .is_some_and(|variant| !variant.trim().is_empty())
    });
    let mut greet_variant_attribution = if has_named_greet_variant {
        build_attribution(
            &current.jobs,
            &attribution_messages,
            &current.signals,
            &current.effective_stages,
            |job| {
                job.greet_variant
                    .as_deref()
                    .map(str::trim)
                    .filter(|variant| !variant.is_empty())
                    .unwrap_or(DEFAULT_GREET_VARIANT_LABEL)
                    .to_string()
            },
        )
    } else {
        Vec::new()
    };
    greet_variant_attribution.sort_by(|left, right| {
        let rank = |row: &OverviewAttribution| u8::from(row.label == DEFAULT_GREET_VARIANT_LABEL);
        rank(left)
            .cmp(&rank(right))
            .then_with(|| right.total_jobs.cmp(&left.total_jobs))
            .then_with(|| left.label.cmp(&right.label))
    });
    let mut salary_band_attribution = build_attribution(
        &current.jobs,
        &attribution_messages,
        &current.signals,
        &current.effective_stages,
        |job| salary_band_label(&job.salary).to_string(),
    );
    salary_band_attribution.sort_by_key(|row| {
        SALARY_BAND_ORDER
            .iter()
            .position(|band| *band == row.label)
            .unwrap_or(SALARY_BAND_ORDER.len())
    });
    let insight_summary = build_insight_summary(
        &profile_attribution,
        &query_attribution,
        &greet_mode_attribution,
    );
    let recommendations = build_overview_recommendations(
        &current.metrics,
        &greet_variant_attribution,
        &query_attribution,
        audit_records,
    );

    // 趋势图独立于统计窗口取全量数据，「全部」视图默认展示近 30 天走势
    let trend_days = if days == 0 { 30 } else { days.clamp(7, 30) };
    let mut jobs_by_date: HashMap<NaiveDate, usize> = HashMap::new();
    let mut resume_sent_by_date: HashMap<NaiveDate, usize> = HashMap::new();
    let mut high_match_by_date: HashMap<NaiveDate, usize> = HashMap::new();
    for job in jobs {
        let created = job
            .resume_sent_at
            .as_deref()
            .and_then(parse_local_datetime)
            .or_else(|| parse_local_datetime(&job.created_at));
        if let Some(time) = created {
            *jobs_by_date.entry(time.date_naive()).or_default() += 1;
            if high_match_ids.contains(job.id.as_str()) {
                *high_match_by_date.entry(time.date_naive()).or_default() += 1;
            }
        }
        if job.is_send_resume {
            if let Some(time) = job.resume_sent_at.as_deref().and_then(parse_local_datetime) {
                *resume_sent_by_date.entry(time.date_naive()).or_default() += 1;
            }
        }
    }
    let mut replies_by_date: HashMap<NaiveDate, usize> = HashMap::new();
    let mut communicated_by_date: HashMap<NaiveDate, HashSet<&str>> = HashMap::new();
    let mut message_job_ids_by_date: HashMap<NaiveDate, HashSet<&str>> = HashMap::new();
    for message in messages {
        let Some(time) = Local.timestamp_millis_opt(message.time).single() else {
            continue;
        };
        let date = time.date_naive();
        if message.received {
            *replies_by_date.entry(date).or_default() += 1;
            message_job_ids_by_date
                .entry(date)
                .or_default()
                .insert(message.job_id.as_str());
        }
        communicated_by_date
            .entry(date)
            .or_default()
            .insert(message.job_id.as_str());
    }
    for (job_id, signal) in signals {
        let Some(ts) = signal.last_message_at.filter(|ts| *ts > 0) else {
            continue;
        };
        let Some(time) = Local.timestamp_millis_opt(ts).single() else {
            continue;
        };
        let date = time.date_naive();
        if signal_indicates_communication(Some(signal)) {
            communicated_by_date
                .entry(date)
                .or_default()
                .insert(job_id.as_str());
        }
        if signal_indicates_reply(Some(signal))
            && !message_job_ids_by_date
                .get(&date)
                .is_some_and(|ids| ids.contains(job_id.as_str()))
        {
            *replies_by_date.entry(date).or_default() += 1;
        }
    }
    let daily_activity = (0..trend_days)
        .rev()
        .map(|offset| {
            let date = (now - Duration::days(i64::from(offset))).date_naive();
            OverviewDailyActivity {
                date: date.format("%m-%d").to_string(),
                jobs: jobs_by_date.get(&date).copied().unwrap_or(0),
                replies: replies_by_date.get(&date).copied().unwrap_or(0),
                communicated: communicated_by_date.get(&date).map_or(0, HashSet::len),
                resume_sent: resume_sent_by_date.get(&date).copied().unwrap_or(0),
                high_match: high_match_by_date.get(&date).copied().unwrap_or(0),
            }
        })
        .collect();

    let job_map: HashMap<&str, &JobDetail> =
        jobs.iter().map(|job| (job.id.as_str(), job)).collect();
    let mut grouped: HashMap<&str, Vec<&ChatMessageRecord>> = HashMap::new();
    for message in current.messages {
        grouped
            .entry(message.job_id.as_str())
            .or_default()
            .push(message);
    }
    let mut conv_by_job_id: HashMap<&str, OverviewConversation> = grouped
        .into_iter()
        .filter_map(|(job_id, mut items)| {
            let job = job_map.get(job_id)?;
            items.sort_by_key(|message| (message.time, message.mid));
            let last = items.last()?;
            Some((
                job_id,
                OverviewConversation {
                    job_id: job_id.to_string(),
                    company_name: job.company_name.clone(),
                    title: job.title.clone(),
                    last_message: last.text.clone(),
                    last_message_at: last.time,
                    received: last.received,
                    has_reply: items.iter().any(|message| message.received),
                    message_count: items.len(),
                },
            ))
        })
        .collect();

    for (job_id, signal) in &current.signals {
        let Some(job) = job_map.get(job_id.as_str()) else {
            continue;
        };
        let Some(preview) = signal
            .last_message_preview
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        let Some(sig_ts) = signal.last_message_at.filter(|ts| match active_window_ms {
            Some((start_millis, end_millis)) => *ts >= start_millis && *ts < end_millis,
            None => *ts > 0,
        }) else {
            continue;
        };
        let sig_received = signal
            .last_message_received
            .unwrap_or(signal.unread_count > 0);
        let sig_has_reply = signal_indicates_reply(Some(signal));
        match conv_by_job_id.get_mut(job_id.as_str()) {
            Some(existing) if sig_ts >= existing.last_message_at => {
                existing.last_message = preview.to_string();
                existing.last_message_at = sig_ts;
                existing.received = sig_received;
                existing.has_reply |= sig_has_reply;
            }
            Some(existing) => {
                existing.has_reply |= sig_has_reply;
            }
            None => {
                conv_by_job_id.insert(
                    job_id.as_str(),
                    OverviewConversation {
                        job_id: job_id.clone(),
                        company_name: job.company_name.clone(),
                        title: job.title.clone(),
                        last_message: preview.to_string(),
                        last_message_at: sig_ts,
                        received: sig_received,
                        has_reply: sig_has_reply,
                        message_count: 1,
                    },
                );
            }
        }
    }

    let mut active_conversations: Vec<OverviewConversation> =
        conv_by_job_id.into_values().collect();
    active_conversations
        .sort_by_key(|conversation| std::cmp::Reverse(conversation.last_message_at));
    active_conversations.truncate(8);

    JobSearchOverview {
        days,
        metrics: current.metrics,
        previous_metrics,
        daily_activity,
        source_distribution,
        active_conversations,
        profile_attribution,
        platform_attribution,
        query_attribution,
        greet_mode_attribution,
        greet_variant_attribution,
        salary_band_attribution,
        insight_summary,
        recommendations,
        high_match_score,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str) -> JobDetail {
        JobDetail {
            source_kind: None,
            resume_delivery_pending: false,
            source_url: None,
            id: id.into(),
            platform: "boss".into(),
            source_task_id: None,
            profile_id: None,
            profile_name: None,
            profile_snapshot_id: None,
            search_query: None,
            greet_mode: None,
            greet_variant: None,
            title: format!("{id} title"),
            company_name: format!("{id} company"),
            detail: String::new(),
            salary: String::new(),
            location: None,
            is_reply: false,
            is_send_resume: false,
            created_at: "2026-08-19 09:00:00".into(),
            resume_sent_at: None,
            updated_at: "2026-08-19 09:00:00".into(),
            pipeline_stage: None,
            notes: None,
            interview_at: None,
            interview_rounds: Vec::new(),
            offer_package: None,
            tags: Vec::new(),
            recruiter_active_time: None,
            pre_match_score: None,
            pre_match_reason: None,
        }
    }

    fn message(job_id: &str, mid: i64, received: bool, text: &str, time: i64) -> ChatMessageRecord {
        ChatMessageRecord {
            id: ChatMessageRecord::build_id("boss", job_id, mid),
            job_id: job_id.into(),
            platform: "boss".into(),
            conversation_id: job_id.into(),
            mid,
            received,
            text: text.into(),
            time,
            from_name: if received { "招聘方" } else { "我" }.into(),
        }
    }

    fn audit_record(
        id: &str,
        outcome: &str,
        category: &str,
    ) -> decision_audit_dao::DecisionAuditRecord {
        decision_audit_dao::DecisionAuditRecord {
            id: id.into(),
            job_id: format!("job-{id}"),
            platform: "boss".into(),
            title: "Rust 工程师".into(),
            company_name: "示例科技".into(),
            salary: "25-35K".into(),
            location: Some("上海".into()),
            source_url: None,
            profile_id: Some("default".into()),
            task_id: Some("task-1".into()),
            outcome: outcome.into(),
            category: category.into(),
            reason: "测试审计".into(),
            matched_rule: None,
            ai_score: if category == "ai" { Some(58) } else { None },
            created_at: 1_760_000_000_000,
        }
    }

    #[test]
    fn builds_profile_and_platform_attribution() {
        let mut a = job("boss-1");
        a.profile_name = Some("Rust 后端".into());
        a.is_reply = true;
        a.is_send_resume = true;

        let mut b = job("liepin:2");
        b.platform = "liepin".into();
        b.profile_name = Some("Go 后端".into());

        let jobs = vec![a, b];
        let msgs = vec![
            message("boss-1", 1, true, "发个简历看看", 10),
            message("liepin:2", 2, false, "您好我对岗位感兴趣", 20),
        ];
        let job_refs: Vec<&JobDetail> = jobs.iter().collect();
        let msg_refs: Vec<&ChatMessageRecord> = msgs.iter().collect();
        let msg_index = AttributionMessageIndex::from_messages(&msg_refs);

        let by_profile = build_attribution(
            &job_refs,
            &msg_index,
            &HashMap::new(),
            &HashMap::new(),
            |j| j.profile_name.clone().unwrap_or_else(|| "未归属".into()),
        );
        assert_eq!(by_profile.len(), 2);
        let rust = by_profile.iter().find(|r| r.label == "Rust 后端").unwrap();
        assert_eq!(rust.replied_jobs, 1);
        assert_eq!(rust.communicated_jobs, 1);
        assert_eq!(rust.reply_rate, 100.0);
        assert_eq!(rust.interview_jobs, 0);
        assert_eq!(rust.interview_rate, 0.0);
        assert_eq!(rust.resume_sent_jobs, 1);

        let go = by_profile.iter().find(|r| r.label == "Go 后端").unwrap();
        assert_eq!(go.replied_jobs, 0);
        assert_eq!(go.communicated_jobs, 1);
        assert_eq!(go.reply_rate, 0.0);
    }

    #[test]
    fn overview_merges_synced_signals_attributions_salary_bands_and_insight_summary() {
        let now = Local::now();
        let now_str = now.format("%Y-%m-%d %H:%M:%S").to_string();
        let now_ms = now.timestamp_millis();

        let make_job = |id: &str,
                        profile: &str,
                        query: &str,
                        greet_mode: &str,
                        salary: &str,
                        stage: Option<JobPipelineStage>| {
            let mut j = job(id);
            j.profile_name = Some(profile.into());
            j.search_query = Some(query.into());
            j.greet_mode = Some(greet_mode.into());
            j.salary = salary.into();
            j.pipeline_stage = stage;
            j.created_at = now_str.clone();
            j.updated_at = now_str.clone();
            j
        };

        // 4 个 AI 定制招呼岗位（Rust 后端 / 搜索词 "Rust"）：3 个回复（含 2 个约面）-> 75% 回复率
        // 3 个固定模板岗位（Go 后端 / 搜索词 "Go"）：0 个回复 -> 0% 回复率
        let jobs = vec![
            make_job("j1", "Rust 后端", "Rust", "llm", "25-35K", None),
            make_job(
                "j2",
                "Rust 后端",
                "Rust",
                "llm",
                "40-60K",
                Some(JobPipelineStage::Interviewing),
            ),
            make_job("j3", "Rust 后端", "Rust", "llm", "15-25K", None),
            make_job("j4", "Rust 后端", "Rust", "llm", "10-14K", None),
            make_job("j5", "Go 后端", "Go", "static", "面议", None),
            make_job("j6", "Go 后端", "Go", "static", "20-30K", None),
            make_job("j7", "Go 后端", "Go", "static", "30-45K", None),
        ];

        let mut signals = HashMap::new();
        // j1: 零点击同步检测到约面邀请（无 ChatMessageRecord，仅靠 SyncedJobSignal）
        signals.insert(
            "j1".to_string(),
            SyncedJobSignal {
                job_id: "j1".into(),
                platform: "boss".into(),
                unread_count: 1,
                last_message_preview: Some("邀请您参加明天下午面试".into()),
                last_message_at: Some(now_ms),
                last_message_received: Some(true),
                interview_invited: true,
                ..Default::default()
            },
        );
        // j2: 手工阶段 Interviewing，无 signal 也有 message 归入沟通
        // j3: 零点击同步仅收到回复（未读 0 但 last_message_received == Some(true)）
        signals.insert(
            "j3".to_string(),
            SyncedJobSignal {
                job_id: "j3".into(),
                platform: "boss".into(),
                unread_count: 0,
                last_message_preview: Some("你好，发份简历看看".into()),
                last_message_at: Some(now_ms - 1_000),
                last_message_received: Some(true),
                ..Default::default()
            },
        );
        // j4, j5, j6, j7: 仅我方打招呼（last_message_received == Some(false)）
        for id in ["j4", "j5", "j6", "j7"] {
            signals.insert(
                id.to_string(),
                SyncedJobSignal {
                    job_id: id.into(),
                    platform: "boss".into(),
                    unread_count: 0,
                    last_message_preview: Some("您好，对岗位很感兴趣".into()),
                    last_message_at: Some(now_ms - 2_000),
                    last_message_received: Some(false),
                    ..Default::default()
                },
            );
        }

        let overview = build_job_search_overview_from(&jobs, &[], &[], &signals, 30, 80, now);

        assert_eq!(overview.metrics.total_jobs, 7);
        assert_eq!(overview.metrics.communicated_jobs, 7);
        assert_eq!(overview.metrics.replied_jobs, 3);
        assert_eq!(overview.metrics.interview_jobs, 2);
        assert!((overview.metrics.reply_rate - (300.0 / 7.0)).abs() < 0.01);
        assert!((overview.metrics.interview_rate - (200.0 / 7.0)).abs() < 0.01);

        let rust_q = overview
            .query_attribution
            .iter()
            .find(|row| row.label == "Rust")
            .unwrap();
        assert_eq!(rust_q.total_jobs, 4);
        assert_eq!(rust_q.replied_jobs, 3);
        assert_eq!(rust_q.interview_jobs, 2);
        assert!((rust_q.reply_rate - 75.0).abs() < 0.01);
        assert!((rust_q.interview_rate - 50.0).abs() < 0.01);

        let llm_mode = overview
            .greet_mode_attribution
            .iter()
            .find(|row| row.label == "AI 定制招呼")
            .unwrap();
        let static_mode = overview
            .greet_mode_attribution
            .iter()
            .find(|row| row.label == "固定模板")
            .unwrap();
        assert!((llm_mode.reply_rate - 75.0).abs() < 0.01);
        assert_eq!(static_mode.replied_jobs, 0);

        let band_labels: Vec<&str> = overview
            .salary_band_attribution
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            band_labels,
            vec!["15K以下", "15-25K", "25-40K", "40K以上", "其他/面议"]
        );

        let insight = overview.insight_summary.expect("应生成洞察摘要");
        assert!(insight.contains("75%"));

        assert!(overview
            .active_conversations
            .iter()
            .any(|c| c.job_id == "j1" && c.has_reply));
    }

    #[test]
    fn insight_summary_is_none_when_samples_below_three() {
        let now = Local::now();
        let now_str = now.format("%Y-%m-%d %H:%M:%S").to_string();
        let mut a = job("s1");
        a.profile_name = Some("方案A".into());
        a.is_reply = true;
        a.created_at = now_str.clone();
        a.updated_at = now_str.clone();
        let mut b = job("s2");
        b.profile_name = Some("方案B".into());
        b.created_at = now_str.clone();
        b.updated_at = now_str;
        let overview =
            build_job_search_overview_from(&[a, b], &[], &[], &HashMap::new(), 30, 80, now);
        assert!(overview.insight_summary.is_none());
    }

    #[test]
    fn overview_days_zero_includes_all_time_jobs_with_zeroed_previous_metrics() {
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let mut ancient = job("ancient-1");
        ancient.created_at = "2024-01-10 09:00:00".into();
        ancient.updated_at = "2024-01-11 10:00:00".into();
        ancient.is_reply = true;
        ancient.is_send_resume = true;
        ancient.resume_sent_at = Some("2024-01-10 09:05:00".into());

        let mut recent = job("recent-1");
        recent.created_at = "2026-12-01 12:00:00".into();
        recent.updated_at = "2026-12-01 12:00:00".into();

        let overview = build_job_search_overview_from(
            &[ancient, recent],
            &[],
            &[],
            &HashMap::new(),
            0,
            80,
            now,
        );

        assert_eq!(overview.days, 0);
        assert_eq!(overview.metrics.total_jobs, 2);
        assert_eq!(overview.metrics.replied_jobs, 1);
        assert_eq!(overview.metrics.resume_sent_jobs, 1);
        assert_eq!(overview.previous_metrics.total_jobs, 0);
        assert_eq!(overview.previous_metrics.communicated_jobs, 0);
        assert_eq!(overview.previous_metrics.replied_jobs, 0);
        assert_eq!(overview.previous_metrics.interview_jobs, 0);
        assert_eq!(overview.previous_metrics.resume_sent_jobs, 0);
        assert_eq!(overview.previous_metrics.reply_rate, 0.0);
        assert_eq!(overview.previous_metrics.interview_rate, 0.0);
    }

    #[test]
    fn overview_uses_exact_n_day_windows_and_never_leaks_current_replies_or_interviews_into_previous() {
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let prev_boundary_ts = parse_local_datetime("2026-11-25 23:59:59")
            .unwrap()
            .timestamp_millis();
        let prev_mid_ts = parse_local_datetime("2026-11-22 10:00:00")
            .unwrap()
            .timestamp_millis();
        let curr_ts = parse_local_datetime("2026-12-01 14:00:00")
            .unwrap()
            .timestamp_millis();

        let mut leaked_candidate = job("j-boundary");
        leaked_candidate.created_at = "2026-11-25 23:59:59".into();
        leaked_candidate.updated_at = "2026-12-01 14:00:00".into();
        leaked_candidate.is_reply = true;
        leaked_candidate.is_send_resume = true;
        leaked_candidate.resume_sent_at = Some("2026-12-01 14:05:00".into());
        leaked_candidate.pipeline_stage = Some(JobPipelineStage::Interviewing);

        let mut prev_replied = job("j-prev-only");
        prev_replied.created_at = "2026-11-21 09:00:00".into();
        prev_replied.updated_at = "2026-11-22 10:00:00".into();
        prev_replied.is_reply = true;
        prev_replied.is_send_resume = true;
        prev_replied.resume_sent_at = Some("2026-11-21 09:10:00".into());

        let mut curr_start_job = job("j-curr-start");
        curr_start_job.created_at = "2026-11-26 00:00:00".into();
        curr_start_job.updated_at = "2026-11-26 00:00:00".into();

        let messages = vec![
            message("j-boundary", 1, false, "您好，对岗位很感兴趣", prev_boundary_ts),
            message("j-boundary", 2, true, "您好，邀请您参加明天视频面试", curr_ts),
            message("j-prev-only", 3, true, "可以聊聊吗", prev_mid_ts),
        ];

        let mut signals = HashMap::new();
        signals.insert(
            "j-boundary".to_string(),
            SyncedJobSignal {
                job_id: "j-boundary".into(),
                platform: "boss".into(),
                unread_count: 1,
                last_message_preview: Some("邀请您参加明天视频面试".into()),
                last_message_at: Some(curr_ts),
                last_message_received: Some(true),
                interview_invited: true,
                ..Default::default()
            },
        );

        let overview = build_job_search_overview_from(
            &[leaked_candidate, prev_replied, curr_start_job],
            &messages,
            &[],
            &signals,
            7,
            80,
            now,
        );

        assert_eq!(overview.previous_metrics.total_jobs, 2);
        assert_eq!(overview.previous_metrics.communicated_jobs, 2);
        assert_eq!(overview.previous_metrics.replied_jobs, 1);
        assert_eq!(overview.previous_metrics.interview_jobs, 0);
        assert_eq!(overview.previous_metrics.resume_sent_jobs, 1);
        assert!((overview.previous_metrics.reply_rate - 50.0).abs() < 0.01);

        assert_eq!(overview.metrics.total_jobs, 2);
        assert_eq!(overview.metrics.communicated_jobs, 1);
        assert_eq!(overview.metrics.replied_jobs, 1);
        assert_eq!(overview.metrics.interview_jobs, 1);
        assert_eq!(overview.metrics.resume_sent_jobs, 1);
    }

    #[test]
    fn overview_handles_empty_db_missing_labels_sort_order_threshold_and_parse_error_exclusion() {
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();

        let empty = build_job_search_overview_from(&[], &[], &[], &HashMap::new(), 30, 80, now);
        assert_eq!(empty.metrics.total_jobs, 0);
        assert_eq!(empty.metrics.reply_rate, 0.0);
        assert_eq!(empty.metrics.interview_rate, 0.0);
        assert!(!empty.metrics.reply_rate.is_nan());
        assert!(!empty.metrics.interview_rate.is_nan());
        assert!(empty.profile_attribution.is_empty());
        assert!(empty.active_conversations.is_empty());

        let mut j1 = job("j-1");
        j1.profile_name = None;
        j1.search_query = None;
        j1.greet_mode = None;
        j1.salary = "面议".into();
        j1.created_at = "2026-12-02 10:00:00".into();
        j1.updated_at = "2026-12-02 10:00:00".into();

        let mut j2 = job("j-2");
        j2.platform = "liepin".into();
        j2.profile_name = Some("Rust".into());
        j2.search_query = Some("Rust".into());
        j2.greet_mode = Some("llm".into());
        j2.salary = "30-40K".into();
        j2.created_at = "2026-12-02 11:00:00".into();
        j2.updated_at = "2026-12-02 11:00:00".into();

        let mut j3 = job("j-3");
        j3.created_at = "2026-12-02 12:00:00".into();
        j3.updated_at = "2026-12-02 12:00:00".into();

        let t1 = parse_local_datetime("2026-12-02 10:05:00")
            .unwrap()
            .timestamp_millis();
        let t2 = parse_local_datetime("2026-12-02 11:05:00")
            .unwrap()
            .timestamp_millis();
        let t3 = parse_local_datetime("2026-12-02 12:05:00")
            .unwrap()
            .timestamp_millis();
        let messages = vec![
            message("j-1", 1, false, "hi 1", t1),
            message("j-2", 2, true, "hi 2", t2),
            message("j-3", 3, true, "hi 3", t3),
        ];

        let make_analysis = |id: &str, score: u8, parse_error: Option<&str>| InterviewJobAnalysis {
            job_id: id.into(),
            analyzed_at: "2026-12-02 13:00:00".into(),
            fit_summary: "总结".into(),
            match_score: score,
            strengths: vec![],
            risks: vec![],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".into(),
            parse_error: parse_error.map(str::to_string),
            prep_pack: None,
        };

        let analyses = vec![
            make_analysis("j-1", 80, None),
            make_analysis("j-2", 90, None),
            make_analysis("j-3", 95, Some("bad json")),
        ];

        let ov85 = build_job_search_overview_from(
            &[j1.clone(), j2.clone(), j3.clone()],
            &messages,
            &analyses,
            &HashMap::new(),
            30,
            85,
            now,
        );
        assert!(ov85
            .profile_attribution
            .iter()
            .any(|row| row.label == "历史 / 未归属"));
        assert!(ov85
            .query_attribution
            .iter()
            .any(|row| row.label == "历史 / 未记录"));
        assert!(ov85
            .salary_band_attribution
            .iter()
            .any(|row| row.label == "其他/面议"));
        assert!(!ov85.platform_attribution.is_empty());
        assert!(!ov85.greet_mode_attribution.is_empty());

        let conv_ids: Vec<&str> = ov85
            .active_conversations
            .iter()
            .map(|c| c.job_id.as_str())
            .collect();
        assert_eq!(conv_ids, vec!["j-3", "j-2", "j-1"]);

        assert_eq!(ov85.metrics.high_match_jobs, 1);
        assert_eq!(ov85.metrics.analyzed_jobs, 2);

        let ov92 = build_job_search_overview_from(
            &[j1.clone(), j2.clone(), j3.clone()],
            &messages,
            &analyses,
            &HashMap::new(),
            30,
            92,
            now,
        );
        assert_eq!(ov92.metrics.high_match_jobs, 0);

        let ov_large = build_job_search_overview_from(
            &[j1, j2, j3],
            &messages,
            &analyses,
            &HashMap::new(),
            10_000,
            85,
            now,
        );
        assert_eq!(ov_large.metrics.total_jobs, 3);
        assert!(ov_large.greet_variant_attribution.is_empty());
    }

    #[test]
    fn overview_greet_variant_attribution_separates_default_and_triggers_promote_variant() {
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let ts = parse_local_datetime("2026-12-02 11:00:00")
            .unwrap()
            .timestamp_millis();

        let mut jobs = Vec::new();
        let mut messages = Vec::new();
        let mut mid = 1i64;

        for i in 0..4 {
            let mut item = job(&format!("va-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.greet_variant = Some("成果导向".into());
            item.search_query = Some("Rust 后端".into());
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            if i < 3 {
                item.is_reply = true;
                messages.push(message(&item.id, mid, true, "欢迎沟通", ts + 1000));
                mid += 1;
            }
            jobs.push(item);
        }

        for i in 0..4 {
            let mut item = job(&format!("vb-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.greet_variant = Some("技术细节".into());
            item.search_query = Some("Rust 后端".into());
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            if i == 0 {
                item.is_reply = true;
                messages.push(message(&item.id, mid, true, "发份简历", ts + 1000));
                mid += 1;
            }
            jobs.push(item);
        }

        for i in 0..6 {
            let mut item = job(&format!("legacy-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.greet_variant = None;
            item.search_query = Some("Rust 后端".into());
            item.is_reply = true;
            messages.push(message(&item.id, mid, true, "回复", ts + 1000));
            mid += 1;
            jobs.push(item);
        }

        let overview = build_job_search_overview_from_with_audit(
            &jobs,
            &messages,
            &[],
            &HashMap::new(),
            &[],
            30,
            80,
            now,
        );

        let labels: Vec<&str> = overview
            .greet_variant_attribution
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(labels, vec!["成果导向", "技术细节", "默认开场白"]);

        let top = overview
            .greet_variant_attribution
            .iter()
            .find(|row| row.label == "成果导向")
            .unwrap();
        assert_eq!(top.communicated_jobs, 4);
        assert_eq!(top.replied_jobs, 3);
        assert!((top.reply_rate - 75.0).abs() < 1e-6);

        let promote = overview
            .recommendations
            .iter()
            .find(|rec| rec.kind == "promote_variant")
            .expect("应触发 promote_variant 建议");
        assert_eq!(promote.action_label.as_deref(), Some("优先使用该变体"));
        assert_eq!(promote.action_payload.as_deref(), Some("成果导向"));
    }

    #[test]
    fn overview_recommendations_trigger_pause_query_lower_threshold_and_raise_threshold() {
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let ts = parse_local_datetime("2026-12-02 11:00:00")
            .unwrap()
            .timestamp_millis();

        let mut jobs = Vec::new();
        let mut messages = Vec::new();
        let mut mid = 1i64;

        for i in 0..5 {
            let mut item = job(&format!("cold-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("冷门词".into());
            item.greet_variant = Some("保守版".into());
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            jobs.push(item);
        }
        for i in 0..5 {
            let mut item = job(&format!("cold2-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("次冷门词".into());
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            jobs.push(item);
        }
        for i in 0..3 {
            let mut item = job(&format!("hot-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("Rust 架构".into());
            item.greet_variant = Some("直击痛点".into());
            item.is_reply = true;
            messages.push(message(&item.id, mid, true, "约个时间聊", ts + 1000));
            mid += 1;
            jobs.push(item);
        }

        let mut audit_high_ai = Vec::new();
        for i in 0..5 {
            audit_high_ai.push(audit_record(&format!("ai-{i}"), "skipped", "ai"));
        }
        for i in 0..5 {
            audit_high_ai.push(audit_record(&format!("kw-{i}"), "skipped", "keyword"));
        }
        for i in 0..4 {
            audit_high_ai.push(audit_record(&format!("gr-{i}"), "greeted", "greeted"));
        }

        let ov_lower = build_job_search_overview_from_with_audit(
            &jobs,
            &messages,
            &[],
            &HashMap::new(),
            &audit_high_ai,
            30,
            80,
            now,
        );
        assert_eq!(ov_lower.recommendations.len(), 3);
        let kinds: Vec<&str> = ov_lower
            .recommendations
            .iter()
            .map(|r| r.kind.as_str())
            .collect();
        assert_eq!(
            kinds,
            vec!["promote_variant", "pause_query", "lower_threshold"]
        );

        let pause_rec = ov_lower
            .recommendations
            .iter()
            .find(|r| r.kind == "pause_query")
            .unwrap();
        assert_eq!(pause_rec.action_label.as_deref(), Some("移出搜索词"));
        assert!(matches!(
            pause_rec.action_payload.as_deref(),
            Some("冷门词" | "次冷门词")
        ));

        let lower_rec = ov_lower
            .recommendations
            .iter()
            .find(|r| r.kind == "lower_threshold")
            .unwrap();
        assert_eq!(lower_rec.action_label.as_deref(), Some("调低语义通过分"));

        let mut low_reply_jobs = Vec::new();
        let mut low_reply_msgs = Vec::new();
        for i in 0..15 {
            let mut item = job(&format!("low-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("泛匹配词".into());
            low_reply_msgs.push(message(&item.id, (i + 1) as i64, false, "您好", ts));
            if i == 0 {
                item.is_reply = true;
                low_reply_msgs.push(message(&item.id, 100, true, "收到", ts + 1000));
            }
            low_reply_jobs.push(item);
        }
        let audit_low_ai: Vec<_> = (0..10)
            .map(|i| {
                audit_record(
                    &format!("s-{i}"),
                    "skipped",
                    if i == 0 { "ai" } else { "keyword" },
                )
            })
            .collect();

        let ov_raise = build_job_search_overview_from_with_audit(
            &low_reply_jobs,
            &low_reply_msgs,
            &[],
            &HashMap::new(),
            &audit_low_ai,
            30,
            80,
            now,
        );
        let raise_rec = ov_raise
            .recommendations
            .iter()
            .find(|r| r.kind == "raise_threshold")
            .expect("低回复率且 AI 跳过偏低时应触发 raise_threshold");
        assert_eq!(raise_rec.action_label.as_deref(), Some("调高筛选阈值"));
        assert!(ov_raise
            .recommendations
            .iter()
            .all(|r| r.kind != "lower_threshold"));

        let mut no_reply_jobs = Vec::new();
        let mut no_reply_msgs = Vec::new();
        for i in 0..5 {
            let mut item = job(&format!("nr-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("唯一词".into());
            item.greet_variant = Some(if i < 3 { "A版" } else { "B版" }.into());
            no_reply_msgs.push(message(&item.id, (i + 1) as i64, false, "您好", ts));
            no_reply_jobs.push(item);
        }
        let ov_quiet = build_job_search_overview_from_with_audit(
            &no_reply_jobs,
            &no_reply_msgs,
            &[],
            &HashMap::new(),
            &audit_high_ai[..5],
            30,
            80,
            now,
        );
        assert!(ov_quiet.recommendations.is_empty());
    }
}
