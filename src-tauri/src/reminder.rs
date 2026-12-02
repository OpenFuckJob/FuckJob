//! 面试前定时提醒与晚间求职日报后台调度模块。
//!
//! 使用单条常驻后台线程 `offerflow-reminder` 结合墙钟 `Local::now()` 轮询，
//! 规避 macOS 休眠期间单调计时器暂停导致的漏提醒问题。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::{Captures, Regex};

use crate::command::base::CommandResult;
use crate::config::{normalize_daily_digest_time, AppRuntimeConfig};
use crate::dao::job_detail_dao;
use crate::dao::llm_usage_dao::{self, LlmUsageSummary};
use crate::dao::model::{JobDetail, JobPipelineStage};
use crate::dao::sync_state_dao::{self, PlatformSyncMeta};
use crate::notification::{self, NotificationEvent};

const ROLLOVER_PAST_DAYS: i64 = 180;
const DIGEST_INTERVIEW_HORIZON_HOURS: i64 = 48;
const MAX_DIGEST_INTERVIEW_LINES: usize = 5;
const SCHEDULER_TICK_SECONDS: i64 = 60;
const SCHEDULER_SLEEP_SLICE_SECS: u64 = 5;
const STARTUP_GRACE_SECS: u64 = 5;

const TIME_PATTERN: &str = concat!(
    "(?:",
    "(?:(?P<meridiem>凌晨|早上|早晨|上午|中午|下午|傍晚|晚上|晚)\\s*)?",
    "(?P<hour>\\d{1,2})[:：](?P<minute>\\d{2})(?:[:：]\\d{2})?",
    "|",
    "(?:(?P<cn_meridiem>凌晨|早上|早晨|上午|中午|下午|傍晚|晚上|晚)\\s*)?",
    "(?P<cn_hour>\\d{1,2}|二十[一二三]?|十[一二三四五六七八九]?|[一二两三四五六七八九零])\\s*[点時时]\\s*",
    "(?:(?P<half>半)|(?P<min_fen>\\d{1,2})\\s*分|(?P<min_two>\\d{2})|(?P<quarter>一刻|三刻)|整)?",
    ")"
);

const TIME_WITH_MERIDIEM_PATTERN: &str = concat!(
    "(?P<meridiem>凌晨|早上|早晨|上午|中午|下午|傍晚|晚上|晚)\\s*(?:",
    "(?P<hour>\\d{1,2})[:：](?P<minute>\\d{2})(?:[:：]\\d{2})?",
    "|",
    "(?P<cn_hour>\\d{1,2}|二十[一二三]?|十[一二三四五六七八九]?|[一二两三四五六七八九零])\\s*[点時时]\\s*",
    "(?:(?P<half>半)|(?P<min_fen>\\d{1,2})\\s*分|(?P<min_two>\\d{2})|(?P<quarter>一刻|三刻)|整)?",
    ")"
);

static FULL_NUMERIC_RE: OnceLock<Regex> = OnceLock::new();
static FULL_CN_RE: OnceLock<Regex> = OnceLock::new();
static RELATIVE_CN_RE: OnceLock<Regex> = OnceLock::new();
static SHORT_CN_RE: OnceLock<Regex> = OnceLock::new();
static SHORT_NUMERIC_RE: OnceLock<Regex> = OnceLock::new();
static SHORT_NUMERIC_MERIDIEM_RE: OnceLock<Regex> = OnceLock::new();

static SCHEDULER_STARTED: AtomicBool = AtomicBool::new(false);

fn full_numeric_re() -> &'static Regex {
    FULL_NUMERIC_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?P<year>\d{{4}})[-/.](?P<month>\d{{1,2}})[-/.](?P<day>\d{{1,2}})[T\s]+{TIME_PATTERN}"
        ))
        .expect("full numeric datetime regex")
    })
}

fn full_cn_re() -> &'static Regex {
    FULL_CN_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?P<year>\d{{4}})年(?P<month>\d{{1,2}})月(?P<day>\d{{1,2}})[日号]?\s*{TIME_PATTERN}"
        ))
        .expect("full Chinese datetime regex")
    })
}

fn relative_cn_re() -> &'static Regex {
    RELATIVE_CN_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?P<rel>大后天|今天|今日|明天|明日|后天)\s*{TIME_PATTERN}"
        ))
        .expect("relative Chinese datetime regex")
    })
}

fn short_cn_re() -> &'static Regex {
    SHORT_CN_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?P<month>\d{{1,2}})月(?P<day>\d{{1,2}})[日号]?\s*{TIME_PATTERN}"
        ))
        .expect("short Chinese datetime regex")
    })
}

fn short_numeric_re() -> &'static Regex {
    SHORT_NUMERIC_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?:^|[^\d/\-.])(?P<month>\d{{1,2}})[-/](?P<day>\d{{1,2}})\s+{TIME_PATTERN}"
        ))
        .expect("short numeric datetime regex")
    })
}

fn short_numeric_meridiem_re() -> &'static Regex {
    SHORT_NUMERIC_MERIDIEM_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?:^|[^\d/\-.])(?P<month>\d{{1,2}})[-/](?P<day>\d{{1,2}})\s*{TIME_WITH_MERIDIEM_PATTERN}"
        ))
        .expect("short numeric meridiem datetime regex")
    })
}

fn parse_hour_token(token: &str) -> Option<u32> {
    if let Ok(value) = token.parse::<u32>() {
        return Some(value);
    }
    match token {
        "零" => Some(0),
        "一" => Some(1),
        "二" | "两" => Some(2),
        "三" => Some(3),
        "四" => Some(4),
        "五" => Some(5),
        "六" => Some(6),
        "七" => Some(7),
        "八" => Some(8),
        "九" => Some(9),
        "十" => Some(10),
        "十一" => Some(11),
        "十二" => Some(12),
        "十三" => Some(13),
        "十四" => Some(14),
        "十五" => Some(15),
        "十六" => Some(16),
        "十七" => Some(17),
        "十八" => Some(18),
        "十九" => Some(19),
        "二十" => Some(20),
        "二十一" => Some(21),
        "二十二" => Some(22),
        "二十三" => Some(23),
        _ => None,
    }
}

fn apply_meridiem(hour: u32, meridiem: Option<&str>) -> Option<u32> {
    let adjusted = match meridiem {
        Some("下午" | "傍晚" | "晚上" | "晚") if (1..12).contains(&hour) => hour + 12,
        Some("中午") if (1..=5).contains(&hour) => hour + 12,
        Some("凌晨") if hour == 12 => 0,
        _ => hour,
    };
    (adjusted <= 23).then_some(adjusted)
}

fn extract_hour_minute(caps: &Captures<'_>) -> Option<(u32, u32)> {
    if let (Some(hour_match), Some(min_match)) = (caps.name("hour"), caps.name("minute")) {
        let raw_hour = hour_match.as_str().parse::<u32>().ok()?;
        let minute = min_match.as_str().parse::<u32>().ok()?;
        let meridiem = caps.name("meridiem").map(|m| m.as_str());
        let hour = apply_meridiem(raw_hour, meridiem)?;
        return (minute <= 59).then_some((hour, minute));
    }

    if let Some(cn_hour_match) = caps.name("cn_hour") {
        let raw_hour = parse_hour_token(cn_hour_match.as_str())?;
        let meridiem = caps
            .name("cn_meridiem")
            .or_else(|| caps.name("meridiem"))
            .map(|m| m.as_str());
        let hour = apply_meridiem(raw_hour, meridiem)?;
        let minute = if caps.name("half").is_some() {
            30
        } else if let Some(m) = caps.name("min_fen").or_else(|| caps.name("min_two")) {
            m.as_str().parse::<u32>().ok()?
        } else if let Some(q) = caps.name("quarter") {
            match q.as_str() {
                "一刻" => 15,
                "三刻" => 45,
                _ => return None,
            }
        } else {
            0
        };
        return (minute <= 59).then_some((hour, minute));
    }

    None
}

fn build_local_datetime(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> Option<DateTime<Local>> {
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let naive = NaiveDateTime::new(date, time);
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())
}

fn resolve_short_month_day(
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    now: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let mut year = now.year();
    let candidate = match build_local_datetime(year, month, day, hour, minute) {
        Some(dt) => dt,
        None if month == 2 && day == 29 => {
            year += 1;
            build_local_datetime(year, month, day, hour, minute)?
        }
        None => return None,
    };
    if candidate < now - Duration::days(ROLLOVER_PAST_DAYS) {
        year += 1;
        return build_local_datetime(year, month, day, hour, minute);
    }
    Some(candidate)
}

/// 将面试时间文本解析为本地精确时刻；缺少明确日期或时刻的模糊备注一律返回 `None`。
pub(crate) fn parse_interview_local_datetime(
    raw: &str,
    now: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    if let Ok(rfc3339) = DateTime::parse_from_rfc3339(text) {
        return Some(rfc3339.with_timezone(&Local));
    }

    if let Some(caps) = full_numeric_re().captures(text) {
        let year = caps.name("year")?.as_str().parse::<i32>().ok()?;
        let month = caps.name("month")?.as_str().parse::<u32>().ok()?;
        let day = caps.name("day")?.as_str().parse::<u32>().ok()?;
        let (hour, minute) = extract_hour_minute(&caps)?;
        return build_local_datetime(year, month, day, hour, minute);
    }

    if let Some(caps) = full_cn_re().captures(text) {
        let year = caps.name("year")?.as_str().parse::<i32>().ok()?;
        let month = caps.name("month")?.as_str().parse::<u32>().ok()?;
        let day = caps.name("day")?.as_str().parse::<u32>().ok()?;
        let (hour, minute) = extract_hour_minute(&caps)?;
        return build_local_datetime(year, month, day, hour, minute);
    }

    if let Some(caps) = relative_cn_re().captures(text) {
        let day_offset = match caps.name("rel")?.as_str() {
            "今天" | "今日" => 0,
            "明天" | "明日" => 1,
            "后天" => 2,
            "大后天" => 3,
            _ => return None,
        };
        let (hour, minute) = extract_hour_minute(&caps)?;
        let target_date = now.date_naive() + Duration::days(day_offset);
        return build_local_datetime(
            target_date.year(),
            target_date.month(),
            target_date.day(),
            hour,
            minute,
        );
    }

    if let Some(caps) = short_cn_re().captures(text) {
        let month = caps.name("month")?.as_str().parse::<u32>().ok()?;
        let day = caps.name("day")?.as_str().parse::<u32>().ok()?;
        let (hour, minute) = extract_hour_minute(&caps)?;
        return resolve_short_month_day(month, day, hour, minute, now);
    }

    if let Some(caps) = short_numeric_re()
        .captures(text)
        .or_else(|| short_numeric_meridiem_re().captures(text))
    {
        let month = caps.name("month")?.as_str().parse::<u32>().ok()?;
        let day = caps.name("day")?.as_str().parse::<u32>().ok()?;
        let (hour, minute) = extract_hour_minute(&caps)?;
        return resolve_short_month_day(month, day, hour, minute, now);
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueInterviewReminder {
    pub dedup_key: String,
    pub job_id: String,
    pub company_name: String,
    pub job_title: String,
    pub round_name: String,
    pub starts_at: DateTime<Local>,
    pub minutes_until: i64,
    pub meeting_link: Option<String>,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpcomingInterviewItem {
    pub job_id: String,
    pub company_name: String,
    pub job_title: String,
    pub round_name: String,
    pub starts_at: DateTime<Local>,
    pub meeting_link: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DailyDigestReport {
    pub date: String,
    pub today_greets: u32,
    pub boss_greets: u32,
    pub liepin_greets: u32,
    pub job51_greets: u32,
    pub today_replies: u32,
    pub unread_total: u32,
    pub upcoming_interviews: Vec<UpcomingInterviewItem>,
    pub today_ai_calls: u64,
    pub today_ai_tokens: u64,
    pub today_ai_cost_cny: f64,
    pub title: String,
    pub body: String,
}

impl DailyDigestReport {
    pub fn has_activity(&self) -> bool {
        self.today_greets > 0
            || self.today_replies > 0
            || !self.upcoming_interviews.is_empty()
            || self.unread_total > 0
            || self.today_ai_calls > 0
    }
}

struct ParsedInterviewEntry {
    dedup_key: String,
    round_name: String,
    starts_at: DateTime<Local>,
    meeting_link: Option<String>,
}

fn is_job_inactive_for_reminders(job: &JobDetail) -> bool {
    matches!(
        job.pipeline_stage,
        Some(JobPipelineStage::Rejected | JobPipelineStage::Archived)
    )
}

fn is_round_finished(outcome: Option<&str>) -> bool {
    outcome
        .map(str::trim)
        .is_some_and(|val| val.eq_ignore_ascii_case("passed") || val.eq_ignore_ascii_case("rejected"))
}

fn extract_active_interview_entries(
    job: &JobDetail,
    now: DateTime<Local>,
) -> Vec<ParsedInterviewEntry> {
    if is_job_inactive_for_reminders(job) {
        return Vec::new();
    }

    let mut entries = Vec::new();
    let mut round_timestamps: HashSet<i64> = HashSet::new();

    for round in &job.interview_rounds {
        let Some(raw) = round
            .scheduled_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(starts_at) = parse_interview_local_datetime(raw, now) else {
            continue;
        };
        round_timestamps.insert(starts_at.timestamp());
        if is_round_finished(round.outcome.as_deref()) {
            continue;
        }
        let round_name = {
            let trimmed = round.round_name.trim();
            if trimmed.is_empty() {
                "面试".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let meeting_link = round
            .meeting_link
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        entries.push(ParsedInterviewEntry {
            dedup_key: format!("{}|{}", job.id, raw),
            round_name,
            starts_at,
            meeting_link,
        });
    }

    if let Some(raw) = job
        .interview_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(starts_at) = parse_interview_local_datetime(raw, now) {
            if !round_timestamps.contains(&starts_at.timestamp()) {
                entries.push(ParsedInterviewEntry {
                    dedup_key: format!("{}|{}", job.id, raw),
                    round_name: "面试".to_string(),
                    starts_at,
                    meeting_link: None,
                });
            }
        }
    }

    entries
}

fn format_display_company(job: &JobDetail) -> String {
    let trimmed = job.company_name.trim();
    if trimmed.is_empty() {
        "目标公司".to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_display_title(job: &JobDetail) -> String {
    let trimmed = job.title.trim();
    if trimmed.is_empty() {
        "目标岗位".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 扫描在 `[now, now + lead_minutes]` 窗口内即将开始的未通知面试。
pub fn collect_due_interview_reminders(
    jobs: &[JobDetail],
    now: DateTime<Local>,
    lead_minutes: u32,
    notified: &HashSet<String>,
) -> Vec<DueInterviewReminder> {
    if lead_minutes == 0 {
        return Vec::new();
    }
    let window_end = now + Duration::minutes(i64::from(lead_minutes));
    let mut results = Vec::new();
    let mut seen_in_pass: HashSet<String> = HashSet::new();

    for job in jobs {
        let entries = extract_active_interview_entries(job, now);
        if entries.is_empty() {
            continue;
        }
        let company = format_display_company(job);
        let job_title = format_display_title(job);

        for entry in entries {
            if entry.starts_at <= now || entry.starts_at > window_end {
                continue;
            }
            if notified.contains(&entry.dedup_key) || !seen_in_pass.insert(entry.dedup_key.clone()) {
                continue;
            }

            let diff_secs = (entry.starts_at - now).num_seconds();
            let minutes_until = ((diff_secs + 30) / 60).max(1);
            let time_label = if entry.starts_at.date_naive() == now.date_naive() {
                entry.starts_at.format("%H:%M").to_string()
            } else {
                entry.starts_at.format("%m-%d %H:%M").to_string()
            };

            let title = format!("{company} · {job_title}");
            let mut body = format!(
                "距离{}开始还有约 {} 分钟（{}）",
                entry.round_name, minutes_until, time_label
            );
            if let Some(link) = entry.meeting_link.as_deref() {
                body.push_str(&format!("\n会议链接：{link}"));
            }

            results.push(DueInterviewReminder {
                dedup_key: entry.dedup_key,
                job_id: job.id.clone(),
                company_name: company.clone(),
                job_title: job_title.clone(),
                round_name: entry.round_name,
                starts_at: entry.starts_at,
                minutes_until,
                meeting_link: entry.meeting_link,
                title,
                body,
            });
        }
    }

    results.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.job_id.cmp(&b.job_id))
            .then_with(|| a.dedup_key.cmp(&b.dedup_key))
    });
    results
}

fn format_digest_interview_time(starts_at: DateTime<Local>, now: DateTime<Local>) -> String {
    let today = now.date_naive();
    let target = starts_at.date_naive();
    let clock = starts_at.format("%H:%M");
    if target == today {
        format!("今天 {clock}")
    } else if target == today + Duration::days(1) {
        format!("明天 {clock}")
    } else {
        starts_at.format("%m-%d %H:%M").to_string()
    }
}

fn format_token_count(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

fn format_cny(cost: f64) -> String {
    if !cost.is_finite() || cost <= 0.0 {
        "¥0.00".to_string()
    } else if cost < 0.01 {
        format!("¥{cost:.3}")
    } else {
        format!("¥{cost:.2}")
    }
}

/// 汇总当日投递、沟通回复、48 小时内面试与 AI 成本，生成可读中文晚间求职日报。
pub fn build_daily_digest(
    jobs: &[JobDetail],
    sync_meta: &[PlatformSyncMeta],
    usage: &LlmUsageSummary,
    now: DateTime<Local>,
) -> DailyDigestReport {
    let today_str = now.format("%Y-%m-%d").to_string();

    let boss_greets = job_detail_dao::count_jobs_on_date_for_platform(jobs, "boss", &today_str);
    let liepin_greets = job_detail_dao::count_jobs_on_date_for_platform(jobs, "liepin", &today_str);
    let job51_greets = job_detail_dao::count_jobs_on_date_for_platform(jobs, "51job", &today_str);
    let today_greets = boss_greets
        .saturating_add(liepin_greets)
        .saturating_add(job51_greets);

    let today_replies = jobs
        .iter()
        .filter(|job| job.is_reply && job.updated_at.trim().starts_with(&today_str))
        .count() as u32;

    let unread_total = sync_meta
        .iter()
        .fold(0u32, |acc, meta| acc.saturating_add(meta.last_unread_total));

    let horizon_end = now + Duration::hours(DIGEST_INTERVIEW_HORIZON_HOURS);
    let mut upcoming_interviews = Vec::new();
    for job in jobs {
        let entries = extract_active_interview_entries(job, now);
        if entries.is_empty() {
            continue;
        }
        let company = format_display_company(job);
        let job_title = format_display_title(job);
        for entry in entries {
            if entry.starts_at > now && entry.starts_at <= horizon_end {
                upcoming_interviews.push(UpcomingInterviewItem {
                    job_id: job.id.clone(),
                    company_name: company.clone(),
                    job_title: job_title.clone(),
                    round_name: entry.round_name,
                    starts_at: entry.starts_at,
                    meeting_link: entry.meeting_link,
                });
            }
        }
    }
    upcoming_interviews.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.job_id.cmp(&b.job_id))
    });

    let today_ai_calls = usage
        .daily
        .iter()
        .find(|bucket| bucket.date == today_str)
        .map(|bucket| bucket.calls)
        .unwrap_or_else(|| if usage.days == 1 { usage.total_calls } else { 0 });
    let today_ai_tokens = usage.today_tokens;
    let today_ai_cost_cny = if usage.today_cost_cny.is_finite() && usage.today_cost_cny > 0.0 {
        usage.today_cost_cny
    } else {
        0.0
    };

    let mut lines = Vec::new();

    let mut platform_parts = Vec::new();
    if boss_greets > 0 {
        platform_parts.push(format!("BOSS {boss_greets}"));
    }
    if liepin_greets > 0 {
        platform_parts.push(format!("猎聘 {liepin_greets}"));
    }
    if job51_greets > 0 {
        platform_parts.push(format!("51job {job51_greets}"));
    }
    if platform_parts.is_empty() {
        lines.push(format!("今日打招呼：{today_greets} 次"));
    } else {
        lines.push(format!(
            "今日打招呼：{today_greets} 次 · {}",
            platform_parts.join(" · ")
        ));
    }

    lines.push(format!(
        "沟通动态：今日新回复 {today_replies} · 未读会话 {unread_total}"
    ));

    if upcoming_interviews.is_empty() {
        lines.push("48 小时内面试：暂无".to_string());
    } else {
        lines.push(format!("48 小时内面试：{} 场", upcoming_interviews.len()));
        for item in upcoming_interviews.iter().take(MAX_DIGEST_INTERVIEW_LINES) {
            let when = format_digest_interview_time(item.starts_at, now);
            if item.round_name == "面试" {
                lines.push(format!(
                    "- {} · {} · {}",
                    item.company_name, item.job_title, when
                ));
            } else {
                lines.push(format!(
                    "- {} · {} · {} · {}",
                    item.company_name, item.job_title, when, item.round_name
                ));
            }
        }
        if upcoming_interviews.len() > MAX_DIGEST_INTERVIEW_LINES {
            lines.push(format!(
                "- 其余 {} 场请在岗位看板查看",
                upcoming_interviews.len() - MAX_DIGEST_INTERVIEW_LINES
            ));
        }
    }

    lines.push(format!(
        "AI 用量：{} 次 · {} tokens · 预估 {}",
        today_ai_calls,
        format_token_count(today_ai_tokens),
        format_cny(today_ai_cost_cny)
    ));

    let body = lines.join("\n");

    DailyDigestReport {
        date: today_str.clone(),
        today_greets,
        boss_greets,
        liepin_greets,
        job51_greets,
        today_replies,
        unread_total,
        upcoming_interviews,
        today_ai_calls,
        today_ai_tokens,
        today_ai_cost_cny,
        title: today_str,
        body,
    }
}

pub(crate) fn parse_hhmm_time(raw: &str) -> NaiveTime {
    let normalized = normalize_daily_digest_time(raw);
    NaiveTime::parse_from_str(&normalized, "%H:%M")
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(21, 0, 0).expect("21:00 valid"))
}

pub(crate) fn should_trigger_daily_digest(
    now: DateTime<Local>,
    target_hhmm: &str,
    last_digest_date: Option<NaiveDate>,
    report: &DailyDigestReport,
) -> bool {
    let today = now.date_naive();
    if last_digest_date == Some(today) {
        return false;
    }
    let target_time = parse_hhmm_time(target_hhmm);
    now.time() >= target_time && report.has_activity()
}

fn load_today_llm_usage(cfg: &AppRuntimeConfig) -> LlmUsageSummary {
    let (daily_budget_cny, custom_pricing) = match cfg.llm_config.as_ref() {
        Some(llm) => (llm.daily_budget_cny, llm.model_pricing.as_slice()),
        None => (None, &[][..]),
    };
    llm_usage_dao::summarize(1, daily_budget_cny, custom_pricing)
}

fn run_scheduler_tick(
    app_handle: &tauri::AppHandle,
    now: DateTime<Local>,
    notified_interviews: &mut HashMap<String, DateTime<Local>>,
    last_digest_date: &mut Option<NaiveDate>,
) {
    let Ok(cfg) = crate::config::load_app_config_inner(app_handle.clone()) else {
        return;
    };

    let notif = &cfg.notification_config;
    if !notif.enable_interview_reminder && !notif.enable_daily_digest {
        return;
    }

    let jobs = job_detail_dao::try_list();

    if notif.enable_interview_reminder {
        let notified_keys: HashSet<String> = notified_interviews.keys().cloned().collect();
        let due = collect_due_interview_reminders(
            &jobs,
            now,
            notif.interview_reminder_minutes,
            &notified_keys,
        );
        for reminder in due {
            notification::send_desktop_notification(
                NotificationEvent::InterviewReminder,
                &reminder.title,
                &reminder.body,
            );
            notification::notify_webhook_event(
                notif,
                NotificationEvent::InterviewReminder,
                &reminder.title,
                &reminder.body,
            );
            notified_interviews.insert(reminder.dedup_key, reminder.starts_at);
        }
    }

    if notif.enable_daily_digest {
        let today = now.date_naive();
        let target_time = parse_hhmm_time(&notif.daily_digest_time);
        if *last_digest_date != Some(today) && now.time() >= target_time {
            let sync_meta = sync_state_dao::list_platform_meta();
            let usage = load_today_llm_usage(&cfg);
            let report = build_daily_digest(&jobs, &sync_meta, &usage, now);
            if should_trigger_daily_digest(now, &notif.daily_digest_time, *last_digest_date, &report)
            {
                notification::send_desktop_notification(
                    NotificationEvent::DailyDigest,
                    &report.title,
                    &report.body,
                );
                notification::notify_webhook_event(
                    notif,
                    NotificationEvent::DailyDigest,
                    &report.title,
                    &report.body,
                );
                *last_digest_date = Some(today);
            }
        }
    }
}

/// 启动面试提醒与晚间日报常驻后台调度线程（幂等，重复调用安全忽略）。
pub fn start_scheduler(app_handle: tauri::AppHandle) {
    if SCHEDULER_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    let spawned = std::thread::Builder::new()
        .name("offerflow-reminder".to_string())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(STARTUP_GRACE_SECS));

            let mut notified_interviews: HashMap<String, DateTime<Local>> = HashMap::new();
            let mut last_digest_date: Option<NaiveDate> = None;

            loop {
                if crate::tray::is_quitting() {
                    break;
                }

                let now = Local::now();
                let prune_before = now - Duration::hours(24);
                notified_interviews.retain(|_, starts_at| *starts_at >= prune_before);

                run_scheduler_tick(
                    &app_handle,
                    now,
                    &mut notified_interviews,
                    &mut last_digest_date,
                );

                let next_tick = now + Duration::seconds(SCHEDULER_TICK_SECONDS);
                let max_slices =
                    (SCHEDULER_TICK_SECONDS as u64 / SCHEDULER_SLEEP_SLICE_SECS).max(1);
                for _ in 0..max_slices {
                    if crate::tray::is_quitting() {
                        return;
                    }
                    if Local::now() >= next_tick {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(SCHEDULER_SLEEP_SLICE_SECS));
                }
            }
        });

    if spawned.is_err() {
        SCHEDULER_STARTED.store(false, Ordering::SeqCst);
    }
}

/// 立即生成并推送今日求职日报（触发桌面通知及已启用的 Webhook），同时返回格式化正文供界面预览。
#[tauri::command]
pub fn send_daily_digest_now(app_handle: tauri::AppHandle) -> CommandResult<String> {
    let cfg = crate::config::load_app_config_inner(app_handle.clone())
        .unwrap_or_else(|_| crate::config::default_app_config());
    let now = Local::now();
    let jobs = job_detail_dao::try_list();
    let sync_meta = sync_state_dao::list_platform_meta();
    let usage = load_today_llm_usage(&cfg);
    let digest = build_daily_digest(&jobs, &sync_meta, &usage, now);

    notification::send_desktop_notification_direct(
        &app_handle,
        NotificationEvent::DailyDigest,
        &digest.title,
        &digest.body,
    );
    notification::notify_webhook_direct(
        &cfg.notification_config,
        NotificationEvent::DailyDigest,
        &digest.title,
        &digest.body,
    );

    CommandResult::ok(digest.body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dao::llm_usage_dao::LlmUsageDailyBucket;
    use crate::dao::model::InterviewRound;

    fn local_dt(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        build_local_datetime(year, month, day, hour, minute).expect("valid local datetime")
    }

    fn sample_job(id: &str, platform: &str, company: &str, title: &str) -> JobDetail {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "platform": platform,
            "title": title,
            "company_name": company,
            "detail": "JD",
            "salary": "25-40K",
            "location": "上海",
            "is_reply": false,
            "is_send_resume": true,
            "created_at": "2026-12-01 10:00:00",
            "resume_sent_at": "2026-12-01 10:00:00",
            "updated_at": "2026-12-01 10:00:00"
        }))
        .expect("valid sample JobDetail")
    }

    fn empty_usage() -> LlmUsageSummary {
        LlmUsageSummary {
            days: 1,
            total_calls: 0,
            total_prompt_tokens: 0,
            total_completion_tokens: 0,
            total_tokens: 0,
            total_cost_cny: 0.0,
            today_tokens: 0,
            today_cost_cny: 0.0,
            daily_budget_cny: None,
            budget_exceeded: false,
            daily: Vec::new(),
            by_task: Vec::new(),
            by_model: Vec::new(),
        }
    }

    #[test]
    fn parses_iso_standard_short_and_chinese_relative_interview_datetimes() {
        let now = local_dt(2026, 12, 2, 10, 0);

        assert_eq!(
            parse_interview_local_datetime("2026-12-05 15:00", now),
            Some(local_dt(2026, 12, 5, 15, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("2026/12/05 14:30", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("2026-12-05T14:30", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("一面 2026年12月5日 14:30 腾讯会议", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12月5日 14:30", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12-05 14:30", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12/5 下午2点半", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12/5下午2点半", now),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        // Cross-year rollover like ics.ts
        assert_eq!(
            parse_interview_local_datetime("1月4日 10:00", now),
            Some(local_dt(2027, 1, 4, 10, 0))
        );
        // Chinese relative days
        assert_eq!(
            parse_interview_local_datetime("今天下午2点半", now),
            Some(local_dt(2026, 12, 2, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("明天 10:00", now),
            Some(local_dt(2026, 12, 3, 10, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("后天晚上8点15分", now),
            Some(local_dt(2026, 12, 4, 20, 15))
        );
        assert_eq!(
            parse_interview_local_datetime("大后天上午九点", now),
            Some(local_dt(2026, 12, 5, 9, 0))
        );
    }

    #[test]
    fn returns_none_for_vague_or_invalid_interview_notes() {
        let now = local_dt(2026, 12, 2, 10, 0);

        for vague in [
            "",
            "   ",
            "下周再约",
            "待 HR 确认时间",
            "今天下午",
            "明天再说",
            "周五 15:00 一面",
            "2026-12-05",
            "2026-02-30 14:00",
            "2026-12-05 25:00",
            "12月5日 14点75分",
        ] {
            assert_eq!(
                parse_interview_local_datetime(vague, now),
                None,
                "vague/invalid input `{vague}` must return None"
            );
        }
    }

    #[test]
    fn reminder_window_boundaries_status_filters_rounds_and_dedup() {
        let now = local_dt(2026, 12, 2, 14, 0);

        // 29m ahead -> fires
        let mut due_job = sample_job("boss:due", "boss", "星辰科技", "Rust 后端工程师");
        due_job.interview_at = Some("2026-12-02 14:29".to_string());

        // 31m ahead -> waits
        let mut later_job = sample_job("boss:later", "boss", "极光云", "Go 架构师");
        later_job.interview_at = Some("2026-12-02 14:31".to_string());

        // Past -> ignored
        let mut past_job = sample_job("boss:past", "boss", "旧梦科技", "后端开发");
        past_job.interview_at = Some("2026-12-02 13:55".to_string());

        // Rejected -> skipped
        let mut rejected_job = sample_job("boss:rejected", "boss", "甲公司", "工程师");
        rejected_job.pipeline_stage = Some(JobPipelineStage::Rejected);
        rejected_job.interview_at = Some("2026-12-02 14:20".to_string());

        // Archived -> skipped
        let mut archived_job = sample_job("boss:archived", "boss", "乙公司", "工程师");
        archived_job.pipeline_stage = Some(JobPipelineStage::Archived);
        archived_job.interview_at = Some("2026-12-02 14:20".to_string());

        // Multi-round job: passed round skipped, scheduled round with meeting link fires,
        // duplicate interview_at at same timestamp is not emitted twice
        let mut round_job = sample_job("liepin:round", "liepin", "深蓝智能", "系统架构师");
        round_job.interview_at = Some("2026-12-02 14:20".to_string());
        round_job.interview_rounds = vec![
            InterviewRound {
                id: "r1".to_string(),
                round_name: "一面".to_string(),
                scheduled_at: Some("2026-12-02 14:15".to_string()),
                meeting_link: None,
                outcome: Some("passed".to_string()),
                ..Default::default()
            },
            InterviewRound {
                id: "r2".to_string(),
                round_name: "二面".to_string(),
                scheduled_at: Some("2026-12-02 14:20".to_string()),
                meeting_link: Some("https://meeting.tencent.com/dm/123456".to_string()),
                outcome: Some("scheduled".to_string()),
                ..Default::default()
            },
        ];

        let jobs = vec![
            due_job,
            later_job,
            past_job,
            rejected_job,
            archived_job,
            round_job,
        ];

        let mut notified = HashSet::new();
        let first_pass = collect_due_interview_reminders(&jobs, now, 30, &notified);
        assert_eq!(first_pass.len(), 2);

        // Sorted chronologically: 14:20 round_job first, 14:29 due_job second
        assert_eq!(first_pass[0].job_id, "liepin:round");
        assert_eq!(first_pass[0].dedup_key, "liepin:round|2026-12-02 14:20");
        assert_eq!(first_pass[0].title, "深蓝智能 · 系统架构师");
        assert!(first_pass[0].body.contains("距离二面开始还有约 20 分钟（14:20）"));
        assert!(first_pass[0]
            .body
            .contains("https://meeting.tencent.com/dm/123456"));

        assert_eq!(first_pass[1].job_id, "boss:due");
        assert_eq!(first_pass[1].dedup_key, "boss:due|2026-12-02 14:29");
        assert_eq!(first_pass[1].title, "星辰科技 · Rust 后端工程师");
        assert_eq!(first_pass[1].body, "距离面试开始还有约 29 分钟（14:29）");

        // Recording dedup keys prevents repeat notifications
        for item in first_pass {
            notified.insert(item.dedup_key);
        }
        let second_pass = collect_due_interview_reminders(&jobs, now, 30, &notified);
        assert!(second_pass.is_empty());
    }

    #[test]
    fn builds_daily_digest_with_real_metrics_and_enforces_quiet_day_guard() {
        let now = local_dt(2026, 12, 2, 21, 5);

        // Quiet day produces has_activity == false and blocks scheduled trigger
        let quiet = build_daily_digest(&[], &[], &empty_usage(), now);
        assert!(!quiet.has_activity());
        assert!(!should_trigger_daily_digest(now, "21:00", None, &quiet));
        assert!(quiet.body.contains("今日打招呼：0 次"));
        assert!(quiet.body.contains("48 小时内面试：暂无"));

        // Active day with greets across 3 platforms, replies, unread, upcoming interview, and AI usage
        let mut boss_today = sample_job("boss:1", "boss", "星辰科技", "Rust 工程师");
        boss_today.created_at = "2026-12-02 09:30:00".to_string();
        boss_today.updated_at = "2026-12-02 15:20:00".to_string();
        boss_today.is_reply = true;
        boss_today.interview_rounds = vec![InterviewRound {
            id: "r1".to_string(),
            round_name: "一面".to_string(),
            scheduled_at: Some("2026-12-03 14:30".to_string()),
            outcome: Some("scheduled".to_string()),
            ..Default::default()
        }];

        let mut liepin_today = sample_job("liepin:2", "liepin", "极光云", "分布式研发");
        liepin_today.created_at = "2026-12-02 11:00:00".to_string();
        liepin_today.updated_at = "2026-12-02 11:00:00".to_string();

        let mut job51_today = sample_job("51job:3", "51job", "远航科技", "后端开发");
        job51_today.created_at = "2026-12-02 14:00:00".to_string();
        job51_today.updated_at = "2026-12-02 14:00:00".to_string();

        // Far interview (>48h) should not appear in 48h upcoming list
        let mut far_job = sample_job("boss:4", "boss", "远方公司", "架构师");
        far_job.interview_at = Some("2026-12-06 10:00".to_string());

        let sync_meta = vec![
            PlatformSyncMeta {
                platform: "boss".to_string(),
                last_unread_total: 2,
                ..Default::default()
            },
            PlatformSyncMeta {
                platform: "liepin".to_string(),
                last_unread_total: 1,
                ..Default::default()
            },
        ];

        let usage = LlmUsageSummary {
            days: 1,
            total_calls: 12,
            total_prompt_tokens: 14_000,
            total_completion_tokens: 4_500,
            total_tokens: 18_500,
            total_cost_cny: 0.15,
            today_tokens: 18_500,
            today_cost_cny: 0.15,
            daily_budget_cny: None,
            budget_exceeded: false,
            daily: vec![LlmUsageDailyBucket {
                date: "2026-12-02".to_string(),
                calls: 12,
                prompt_tokens: 14_000,
                completion_tokens: 4_500,
                total_tokens: 18_500,
                estimated_cost_cny: 0.15,
            }],
            by_task: Vec::new(),
            by_model: Vec::new(),
        };

        let report = build_daily_digest(
            &[boss_today, liepin_today, job51_today, far_job],
            &sync_meta,
            &usage,
            now,
        );

        assert!(report.has_activity());
        assert_eq!(report.today_greets, 3);
        assert_eq!(report.boss_greets, 1);
        assert_eq!(report.liepin_greets, 1);
        assert_eq!(report.job51_greets, 1);
        assert_eq!(report.today_replies, 1);
        assert_eq!(report.unread_total, 3);
        assert_eq!(report.upcoming_interviews.len(), 1);
        assert_eq!(report.today_ai_calls, 12);
        assert_eq!(report.today_ai_tokens, 18_500);
        assert!((report.today_ai_cost_cny - 0.15).abs() < 1e-6);

        assert!(report
            .body
            .contains("今日打招呼：3 次 · BOSS 1 · 猎聘 1 · 51job 1"));
        assert!(report.body.contains("今日新回复 1 · 未读会话 3"));
        assert!(report.body.contains("48 小时内面试：1 场"));
        assert!(report
            .body
            .contains("星辰科技 · Rust 工程师 · 明天 14:30 · 一面"));
        assert!(report
            .body
            .contains("AI 用量：12 次 · 18.5K tokens · 预估 ¥0.15"));

        // Schedule gate checks: before target time -> false; at/after -> true; already sent today -> false
        assert!(!should_trigger_daily_digest(
            local_dt(2026, 12, 2, 20, 59),
            "21:00",
            None,
            &report
        ));
        assert!(should_trigger_daily_digest(now, "21:00", None, &report));
        assert!(!should_trigger_daily_digest(
            now,
            "21:00",
            Some(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()),
            &report
        ));

        // T2-CF16-05: invalid digest times ("25:99", "") fall back safely to 21:00 without panic
        let pre_fallback = local_dt(2026, 12, 2, 20, 59);
        assert!(!should_trigger_daily_digest(pre_fallback, "25:99", None, &report));
        assert!(!should_trigger_daily_digest(pre_fallback, "", None, &report));
        assert!(!should_trigger_daily_digest(now, "25:99", None, &quiet));
        assert!(!should_trigger_daily_digest(now, "", None, &quiet));
        assert!(should_trigger_daily_digest(now, "25:99", None, &report));
        assert!(should_trigger_daily_digest(now, "", None, &report));
    }
}
