//! 面试前定时提醒与晚间求职日报后台调度模块。
//!
//! 使用单条常驻后台线程 `offerflow-reminder` 结合墙钟 `Local::now()` 轮询，
//! 规避 macOS 休眠期间单调计时器暂停导致的漏提醒问题。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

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
    "(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\\s*)?",
    "(?P<hour>\\d{1,2})[:：](?P<minute>\\d{2})(?:[:：]\\d{2})?",
    "|",
    "(?:(?P<cn_meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\\s*)?",
    "(?P<cn_hour>\\d{1,2}|二十[一二三]?|十[一二三四五六七八九]?|[一二两三四五六七八九零])\\s*[点時时]\\s*",
    "(?:(?P<half>半)|(?P<min_fen>\\d{1,2})\\s*分|(?P<min_two>\\d{2})|(?P<quarter>一刻|三刻)|整)?",
    ")"
);

const TIME_WITH_MERIDIEM_PATTERN: &str = concat!(
    "(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\\s*(?:",
    "(?P<hour>\\d{1,2})[:：](?P<minute>\\d{2})(?:[:：]\\d{2})?",
    "|",
    "(?P<cn_hour>\\d{1,2}|二十[一二三]?|十[一二三四五六七八九]?|[一二两三四五六七八九零])\\s*[点時时]\\s*",
    "(?:(?P<half>半)|(?P<min_fen>\\d{1,2})\\s*分|(?P<min_two>\\d{2})|(?P<quarter>一刻|三刻)|整)?",
    ")"
);

static FULL_NUMERIC_RE: OnceLock<Regex> = OnceLock::new();
static FULL_CN_RE: OnceLock<Regex> = OnceLock::new();
static RELATIVE_CN_RE: OnceLock<Regex> = OnceLock::new();
static WEEKDAY_CN_RE: OnceLock<Regex> = OnceLock::new();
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

fn weekday_cn_re() -> &'static Regex {
    WEEKDAY_CN_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?:(?P<prefix>上|本|这|下)个?)?(?:星期|礼拜|周)(?P<wd>[一二三四五六日天])\s*{TIME_PATTERN}"
        ))
        .expect("weekday Chinese datetime regex")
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
        Some("下午" | "傍晚" | "晚上" | "晚间" | "晚") if (1..12).contains(&hour) => hour + 12,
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

fn resolve_relative_cn_captures(
    caps: &Captures<'_>,
    base: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let day_offset = match caps.name("rel")?.as_str() {
        "今天" | "今日" => 0,
        "明天" | "明日" => 1,
        "后天" => 2,
        "大后天" => 3,
        _ => return None,
    };
    let (hour, minute) = extract_hour_minute(caps)?;
    let target_date = base.date_naive() + Duration::days(day_offset);
    build_local_datetime(
        target_date.year(),
        target_date.month(),
        target_date.day(),
        hour,
        minute,
    )
}

/// 解析中文周几日期（与 `command/job.rs` 约面提示口径对齐）：
/// - `本周X` / `这周X`：落在 `base` 所在自然周（周一至周日）的周 X；
/// - `下周X`：落在 `base` 下一自然周（周一至周日）的周 X；
/// - 裸 `周X` / `星期X` / `礼拜X`：从 `base` 当天起算最近的周 X（含当天，偏移 0..=6 天）；
/// - 显式拒绝 `上周X`、`下下周X` 等非本周/下周表达，避免误匹配过去或歧义日期。
fn resolve_weekday_cn_match(
    text: &str,
    base: DateTime<Local>,
) -> Option<(usize, usize, DateTime<Local>)> {
    for caps in weekday_cn_re().captures_iter(text) {
        let full = caps.get(0)?;
        if let Some(prev_char) = text[..full.start()].chars().next_back() {
            if matches!(prev_char, '上' | '下' | '本' | '这') {
                continue;
            }
        }
        let prefix = caps.name("prefix").map(|m| m.as_str());
        if prefix == Some("上") {
            continue;
        }
        let target_wd: i64 = match caps.name("wd")?.as_str() {
            "一" => 0,
            "二" => 1,
            "三" => 2,
            "四" => 3,
            "五" => 4,
            "六" => 5,
            "日" | "天" => 6,
            _ => continue,
        };
        let Some((hour, minute)) = extract_hour_minute(&caps) else {
            continue;
        };
        let base_date = base.date_naive();
        let base_wd = i64::from(base_date.weekday().num_days_from_monday());
        let day_offset = match prefix {
            Some("本" | "这") => target_wd - base_wd,
            Some("下") => 7 + target_wd - base_wd,
            None => (target_wd - base_wd).rem_euclid(7),
            _ => continue,
        };
        let target_date = base_date + Duration::days(day_offset);
        if let Some(dt) = build_local_datetime(
            target_date.year(),
            target_date.month(),
            target_date.day(),
            hour,
            minute,
        ) {
            return Some((full.start(), full.end(), dt));
        }
    }
    None
}

fn parse_timestamp_local(raw: &str) -> Option<DateTime<Local>> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return Some(dt.with_timezone(&Local));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, fmt) {
            return Local
                .from_local_datetime(&naive)
                .earliest()
                .or_else(|| Local.from_local_datetime(&naive).latest());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        let naive = date.and_hms_opt(0, 0, 0)?;
        return Local
            .from_local_datetime(&naive)
            .earliest()
            .or_else(|| Local.from_local_datetime(&naive).latest());
    }
    None
}

fn job_anchor_datetime(job: &JobDetail) -> Option<DateTime<Local>> {
    parse_timestamp_local(&job.updated_at).or_else(|| parse_timestamp_local(&job.created_at))
}

/// 若文本整体为可无歧义解析的中文相对日期（`今天`/`明天`/`后天`/`大后天` 或
/// `本周X`/`这周X`/`下周X`/`周X` + 具体时刻），则按 `now` 固化为标准 `"YYYY-MM-DD HH:MM"`；
/// 已明确日期或无法解析的自由文本保持原样。
pub(crate) fn normalize_relative_interview_time(raw: &str, now: DateTime<Local>) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return raw.to_string();
    }
    if let Some(caps) = relative_cn_re().captures(trimmed) {
        if let Some(full) = caps.get(0) {
            if full.start() == 0 && full.end() == trimmed.len() {
                return match resolve_relative_cn_captures(&caps, now) {
                    Some(dt) => dt.format("%Y-%m-%d %H:%M").to_string(),
                    None => raw.to_string(),
                };
            }
        }
    }
    if let Some((start, end, dt)) = resolve_weekday_cn_match(trimmed, now) {
        if start == 0 && end == trimmed.len() {
            return dt.format("%Y-%m-%d %H:%M").to_string();
        }
    }
    raw.to_string()
}

/// 将面试时间文本解析为本地精确时刻；缺少明确日期或时刻的模糊备注一律返回 `None`。
///
/// 对相对日期（如 `"明天 10:00"`）与无年份短日期优先以 `anchor`（岗位记录时间戳）作为基准日，
/// 避免跨天后相对日期随 `now` 永远顺延而漏提醒；仅当 `anchor` 缺失时回落到 `now`。
pub(crate) fn parse_interview_local_datetime(
    raw: &str,
    now: DateTime<Local>,
    anchor: Option<DateTime<Local>>,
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

    let base = anchor.unwrap_or(now);

    if let Some(caps) = relative_cn_re().captures(text) {
        return resolve_relative_cn_captures(&caps, base);
    }

    if let Some(caps) = short_cn_re().captures(text) {
        let month = caps.name("month")?.as_str().parse::<u32>().ok()?;
        let day = caps.name("day")?.as_str().parse::<u32>().ok()?;
        let (hour, minute) = extract_hour_minute(&caps)?;
        return resolve_short_month_day(month, day, hour, minute, base);
    }

    if let Some(caps) = short_numeric_re()
        .captures(text)
        .or_else(|| short_numeric_meridiem_re().captures(text))
    {
        let month = caps.name("month")?.as_str().parse::<u32>().ok()?;
        let day = caps.name("day")?.as_str().parse::<u32>().ok()?;
        let (hour, minute) = extract_hour_minute(&caps)?;
        return resolve_short_month_day(month, day, hour, minute, base);
    }

    if let Some((_, _, dt)) = resolve_weekday_cn_match(text, base) {
        return Some(dt);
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

pub const DEFAULT_INTERVIEW_CONFLICT_BUFFER_MINUTES: u32 = 60;
const MIN_INTERVIEW_CONFLICT_BUFFER_MINUTES: u32 = 15;
const MAX_INTERVIEW_CONFLICT_BUFFER_MINUTES: u32 = 240;
const ACTIVE_CONFLICT_LOOKBACK_MINUTES: i64 = 30;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct InterviewConflictSide {
    pub job_id: String,
    pub company_name: String,
    pub job_title: String,
    pub round_name: String,
    pub starts_at: String,
    pub starts_at_ms: i64,
    #[serde(default)]
    pub meeting_link: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct InterviewConflictPair {
    pub first: InterviewConflictSide,
    pub second: InterviewConflictSide,
    pub gap_minutes: i64,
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

    let anchor = job_anchor_datetime(job);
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
        let Some(starts_at) = parse_interview_local_datetime(raw, now, anchor) else {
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
        if let Some(starts_at) = parse_interview_local_datetime(raw, now, anchor) {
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

struct ConflictCandidate {
    dedup_key: String,
    job_id: String,
    company_name: String,
    job_title: String,
    round_name: String,
    starts_at: DateTime<Local>,
    meeting_link: Option<String>,
}

impl ConflictCandidate {
    fn to_side(&self) -> InterviewConflictSide {
        InterviewConflictSide {
            job_id: self.job_id.clone(),
            company_name: self.company_name.clone(),
            job_title: self.job_title.clone(),
            round_name: self.round_name.clone(),
            starts_at: self.starts_at.format("%Y-%m-%d %H:%M").to_string(),
            starts_at_ms: self.starts_at.timestamp_millis(),
            meeting_link: self.meeting_link.clone(),
        }
    }
}

/// 检测活跃/即将开始的面试中时间间隔小于 `buffer_minutes` 的冲突组合（默认 60 分钟，边界限幅 15..=240）。
pub fn detect_interview_conflicts(
    jobs: &[JobDetail],
    now: DateTime<Local>,
    buffer_minutes: u32,
) -> Vec<InterviewConflictPair> {
    let buffer = i64::from(buffer_minutes.clamp(
        MIN_INTERVIEW_CONFLICT_BUFFER_MINUTES,
        MAX_INTERVIEW_CONFLICT_BUFFER_MINUTES,
    ));
    let active_cutoff = now - Duration::minutes(ACTIVE_CONFLICT_LOOKBACK_MINUTES);
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut candidates: Vec<ConflictCandidate> = Vec::new();

    for job in jobs {
        let entries = extract_active_interview_entries(job, now);
        if entries.is_empty() {
            continue;
        }
        let company_name = format_display_company(job);
        let job_title = format_display_title(job);

        for entry in entries {
            if entry.starts_at < active_cutoff {
                continue;
            }
            if !seen_keys.insert(entry.dedup_key.clone()) {
                continue;
            }
            candidates.push(ConflictCandidate {
                dedup_key: entry.dedup_key,
                job_id: job.id.clone(),
                company_name: company_name.clone(),
                job_title: job_title.clone(),
                round_name: entry.round_name,
                starts_at: entry.starts_at,
                meeting_link: entry.meeting_link,
            });
        }
    }

    candidates.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.job_id.cmp(&b.job_id))
            .then_with(|| a.dedup_key.cmp(&b.dedup_key))
    });

    let mut conflicts = Vec::new();
    for i in 0..candidates.len() {
        let a = &candidates[i];
        for b in &candidates[(i + 1)..] {
            let gap_minutes = (b.starts_at - a.starts_at).num_minutes().abs();
            if gap_minutes < buffer {
                conflicts.push(InterviewConflictPair {
                    first: a.to_side(),
                    second: b.to_side(),
                    gap_minutes,
                });
            } else {
                break;
            }
        }
    }

    conflicts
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
///
/// 运行时入口（定时调度与手动发送）直接走 `build_daily_digest_with_unread` 并传入
/// `sync_state_dao::total_unread_count()`，确保与系统托盘未读数同源；本函数保持纯函数语义，
/// 仅依据传入的 `sync_meta` 计算未读数。
pub fn build_daily_digest(
    jobs: &[JobDetail],
    sync_meta: &[PlatformSyncMeta],
    usage: &LlmUsageSummary,
    now: DateTime<Local>,
) -> DailyDigestReport {
    let unread_total = sync_meta
        .iter()
        .fold(0u32, |acc, meta| acc.saturating_add(meta.last_unread_total));
    build_daily_digest_with_unread(jobs, unread_total, usage, now)
}

pub(crate) fn build_daily_digest_with_unread(
    jobs: &[JobDetail],
    unread_total: u32,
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

fn parse_digest_date(raw: Option<&str>) -> Option<NaiveDate> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
}

fn run_scheduler_tick(app_handle: &tauri::AppHandle, now: DateTime<Local>) {
    let Ok(cfg) = crate::config::load_app_config_inner(app_handle.clone()) else {
        return;
    };

    let notif = &cfg.notification_config;
    if !notif.enable_interview_reminder && !notif.enable_daily_digest {
        return;
    }

    let jobs = job_detail_dao::try_list_shared();
    // 每次 tick 直接从内存 Mutex 读取最新去重水位（零磁盘 I/O），备份恢复或清空数据立即生效
    let (notified_interviews, persisted_digest_date) = sync_state_dao::load_reminder_watermarks();
    let last_digest_date = parse_digest_date(persisted_digest_date.as_deref());

    if notif.enable_interview_reminder {
        let due = collect_due_interview_reminders(
            &jobs,
            now,
            notif.interview_reminder_minutes,
            &notified_interviews,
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
            sync_state_dao::record_notified_interview(&reminder.dedup_key);
        }
    }

    if notif.enable_daily_digest {
        let today = now.date_naive();
        let target_time = parse_hhmm_time(&notif.daily_digest_time);
        if last_digest_date != Some(today) && now.time() >= target_time {
            let unread_total = sync_state_dao::total_unread_count().min(u32::MAX as usize) as u32;
            let usage = load_today_llm_usage(&cfg);
            let report = build_daily_digest_with_unread(&jobs, unread_total, &usage, now);
            if should_trigger_daily_digest(now, &notif.daily_digest_time, last_digest_date, &report)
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
                sync_state_dao::record_daily_digest_sent(&report.date);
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

            loop {
                if crate::tray::is_quitting() {
                    break;
                }

                let now = Local::now();
                run_scheduler_tick(&app_handle, now);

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
    let jobs = job_detail_dao::try_list_shared();
    let unread_total = sync_state_dao::total_unread_count().min(u32::MAX as usize) as u32;
    let usage = load_today_llm_usage(&cfg);
    let digest = build_daily_digest_with_unread(&jobs, unread_total, &usage, now);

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
            parse_interview_local_datetime("2026-12-05 15:00", now, None),
            Some(local_dt(2026, 12, 5, 15, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("2026/12/05 14:30", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("2026-12-05T14:30", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("一面 2026年12月5日 14:30 腾讯会议", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12月5日 14:30", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12-05 14:30", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12/5 下午2点半", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("12/5下午2点半", now, None),
            Some(local_dt(2026, 12, 5, 14, 30))
        );
        // Cross-year rollover like ics.ts
        assert_eq!(
            parse_interview_local_datetime("1月4日 10:00", now, None),
            Some(local_dt(2027, 1, 4, 10, 0))
        );
        // Chinese relative days
        assert_eq!(
            parse_interview_local_datetime("今天下午2点半", now, None),
            Some(local_dt(2026, 12, 2, 14, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("明天 10:00", now, None),
            Some(local_dt(2026, 12, 3, 10, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("后天晚上8点15分", now, None),
            Some(local_dt(2026, 12, 4, 20, 15))
        );
        assert_eq!(
            parse_interview_local_datetime("大后天上午九点", now, None),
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
            "周五一面",
            "本周四下午",
            "上周三 14:00",
            "下下周一 10:00",
            "2026-12-05",
            "2026-02-30 14:00",
            "2026-12-05 25:00",
            "12月5日 14点75分",
        ] {
            assert_eq!(
                parse_interview_local_datetime(vague, now, None),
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

    #[test]
    fn anchored_relative_dates_fire_on_intended_day_instead_of_sliding_forever() {
        // Written yesterday (2026-12-01 18:00): "明天 10:00" means 2026-12-02 10:00
        let mut tomorrow_job = sample_job("boss:rel-1", "boss", "星辰科技", "Rust 工程师");
        tomorrow_job.created_at = "2026-12-01 15:00:00".to_string();
        tomorrow_job.updated_at = "2026-12-01 18:00:00".to_string();
        tomorrow_job.interview_at = Some("明天 10:00".to_string());

        // Written two days ago (2026-11-30): "后天 14:30" means 2026-12-02 14:30
        let mut day_after_job = sample_job("liepin:rel-2", "liepin", "极光云", "Go 研发");
        day_after_job.created_at = "2026-11-30 11:00:00".to_string();
        day_after_job.updated_at = "unparseable".to_string(); // falls back to created_at
        day_after_job.interview_rounds = vec![InterviewRound {
            id: "r1".to_string(),
            round_name: "技术一面".to_string(),
            scheduled_at: Some("后天 14:30".to_string()),
            outcome: Some("scheduled".to_string()),
            ..Default::default()
        }];

        // Unparseable updated_at AND created_at falls back to `now`
        let mut fallback_job = sample_job("boss:rel-3", "boss", "微风科技", "前端开发");
        fallback_job.created_at = "invalid".to_string();
        fallback_job.updated_at = "invalid".to_string();
        fallback_job.interview_at = Some("今天下午3点".to_string());

        let empty = HashSet::new();

        // At 2026-12-02 09:40 (20m before 10:00), "明天 10:00" anchored to 12-01 MUST fire!
        let due_morning = collect_due_interview_reminders(
            &[tomorrow_job.clone(), day_after_job.clone()],
            local_dt(2026, 12, 2, 9, 40),
            30,
            &empty,
        );
        assert_eq!(due_morning.len(), 1);
        assert_eq!(due_morning[0].job_id, "boss:rel-1");
        assert_eq!(due_morning[0].starts_at, local_dt(2026, 12, 2, 10, 0));

        // Next day 2026-12-03 09:40: anchored "明天 10:00" is in the past, does NOT slide to 12-04!
        let due_next_day = collect_due_interview_reminders(
            &[tomorrow_job],
            local_dt(2026, 12, 3, 9, 40),
            30,
            &empty,
        );
        assert!(due_next_day.is_empty());

        // At 2026-12-02 14:15: "后天 14:30" (anchored to created_at 11-30) fires!
        let due_afternoon = collect_due_interview_reminders(
            &[day_after_job],
            local_dt(2026, 12, 2, 14, 15),
            30,
            &empty,
        );
        assert_eq!(due_afternoon.len(), 1);
        assert_eq!(due_afternoon[0].job_id, "liepin:rel-2");
        assert_eq!(due_afternoon[0].starts_at, local_dt(2026, 12, 2, 14, 30));

        // At 2026-12-02 14:40: unparseable timestamps fall back to `now` so "今天下午3点" fires at 15:00
        let due_fallback = collect_due_interview_reminders(
            &[fallback_job],
            local_dt(2026, 12, 2, 14, 40),
            30,
            &empty,
        );
        assert_eq!(due_fallback.len(), 1);
        assert_eq!(due_fallback[0].starts_at, local_dt(2026, 12, 2, 15, 0));
    }

    #[test]
    fn persisted_watermarks_suppress_duplicate_reminders_and_digest_after_restart() {
        let now_interview = local_dt(2026, 12, 2, 14, 10);
        let now_digest = local_dt(2026, 12, 2, 21, 10);

        let mut job = sample_job("boss:restart", "boss", "星辰科技", "Rust 工程师");
        job.created_at = "2026-12-02 09:00:00".to_string();
        job.interview_at = Some("2026-12-02 14:30".to_string());

        let mut persisted_state = sync_state_dao::SyncStateFile::default();
        let (mut notified, raw_digest_date) =
            sync_state_dao::load_reminder_watermarks_from(&persisted_state);
        let mut last_digest_date = parse_digest_date(raw_digest_date.as_deref());

        // First boot: interview reminder fires and digest triggers
        let due = collect_due_interview_reminders(&[job.clone()], now_interview, 30, &notified);
        assert_eq!(due.len(), 1);
        assert!(sync_state_dao::record_notified_interview_in(
            &mut persisted_state,
            &due[0].dedup_key
        ));
        notified.insert(due[0].dedup_key.clone());

        let digest = build_daily_digest_with_unread(&[job.clone()], 0, &empty_usage(), now_digest);
        assert!(should_trigger_daily_digest(
            now_digest,
            "21:00",
            last_digest_date,
            &digest
        ));
        assert!(sync_state_dao::record_daily_digest_sent_in(
            &mut persisted_state,
            &digest.date
        ));
        last_digest_date = Some(now_digest.date_naive());
        assert!(last_digest_date.is_some());

        // Simulate app restart via JSON serialization round-trip
        let serialized = serde_json::to_string(&persisted_state).unwrap();
        let reloaded: sync_state_dao::SyncStateFile = serde_json::from_str(&serialized).unwrap();
        let (reloaded_notified, reloaded_digest_raw) =
            sync_state_dao::load_reminder_watermarks_from(&reloaded);
        let reloaded_digest_date = parse_digest_date(reloaded_digest_raw.as_deref());

        // After restart, neither the interview reminder nor today's daily digest fires again
        assert!(collect_due_interview_reminders(
            &[job],
            now_interview,
            30,
            &reloaded_notified
        )
        .is_empty());
        assert!(!should_trigger_daily_digest(
            now_digest,
            "21:00",
            reloaded_digest_date,
            &digest
        ));
    }

    #[test]
    fn normalize_relative_interview_time_converts_only_unambiguous_relative_chinese_dates() {
        let now = local_dt(2026, 12, 2, 10, 0);
        assert_eq!(
            normalize_relative_interview_time("明天 10:00", now),
            "2026-12-03 10:00"
        );
        assert_eq!(
            normalize_relative_interview_time("今天下午3点", now),
            "2026-12-02 15:00"
        );
        assert_eq!(
            normalize_relative_interview_time("后天 14:30", now),
            "2026-12-04 14:30"
        );
        assert_eq!(
            normalize_relative_interview_time("大后天上午九点", now),
            "2026-12-05 09:00"
        );

        // Already-explicit dates and freeform text remain completely untouched
        for unchanged in [
            "2026-12-05 14:00",
            "2026/12/05 14:30",
            "12月5日 14:30",
            "今天下午",
            "明天再说",
            "待 HR 确认时间",
            "今天 10:00 或 明天 14:00",
        ] {
            assert_eq!(
                normalize_relative_interview_time(unchanged, now),
                unchanged,
                "must leave `{unchanged}` untouched"
            );
        }
    }

    #[test]
    fn tray_and_daily_digest_unread_counts_never_diverge() {
        let mut state = sync_state_dao::SyncStateFile::default();
        state.platforms.insert(
            "boss".into(),
            PlatformSyncMeta {
                platform: "boss".into(),
                last_unread_total: 3,
                ..Default::default()
            },
        );
        state.signals.insert(
            "boss:1".into(),
            sync_state_dao::SyncedJobSignal {
                job_id: "boss:1".into(),
                platform: "boss".into(),
                unread_count: 1,
                ..Default::default()
            },
        );
        state.signals.insert(
            "boss:2".into(),
            sync_state_dao::SyncedJobSignal {
                job_id: "boss:2".into(),
                platform: "boss".into(),
                unread_count: 1,
                ..Default::default()
            },
        );
        // 1 unmatched chat on boss (last_unread_total=3 vs signals sum=2)
        let unread_before = sync_state_dao::total_unread_count_from(&state) as u32;
        let now = local_dt(2026, 12, 2, 21, 5);
        let digest_before = build_daily_digest_with_unread(&[], unread_before, &empty_usage(), now);
        assert_eq!(unread_before, 3);
        assert_eq!(digest_before.unread_total, 3);
        assert!(digest_before.body.contains("未读会话 3"));

        // Clear one matched job -> canonical count drops from 3 to 2 for BOTH tray and digest
        assert!(sync_state_dao::clear_unread_for_job_in(&mut state, "boss:1"));
        let unread_after = sync_state_dao::total_unread_count_from(&state) as u32;
        let digest_after = build_daily_digest_with_unread(&[], unread_after, &empty_usage(), now);
        assert_eq!(unread_after, 2);
        assert_eq!(digest_after.unread_total, 2);
        assert!(digest_after.body.contains("未读会话 2"));
    }

    #[test]
    fn fresh_watermark_reads_reflect_backup_restore_or_wipe_immediately_without_restart() {
        let now_interview = local_dt(2026, 12, 2, 14, 10);
        let now_digest = local_dt(2026, 12, 2, 21, 10);

        let mut job = sample_job("boss:restore", "boss", "星辰科技", "Rust 工程师");
        job.created_at = "2026-12-02 09:00:00".to_string();
        job.interview_at = Some("2026-12-02 14:30".to_string());

        let mut state = sync_state_dao::SyncStateFile::default();
        sync_state_dao::record_notified_interview_in(&mut state, "boss:restore|2026-12-02 14:30");
        sync_state_dao::record_daily_digest_sent_in(&mut state, "2026-12-02");

        // Before wipe: both reminders and digest are suppressed by persisted watermarks
        let (notified_before, raw_digest_before) =
            sync_state_dao::load_reminder_watermarks_from(&state);
        assert!(collect_due_interview_reminders(
            std::slice::from_ref(&job),
            now_interview,
            30,
            &notified_before
        )
        .is_empty());
        let digest =
            build_daily_digest_with_unread(std::slice::from_ref(&job), 0, &empty_usage(), now_digest);
        assert!(!should_trigger_daily_digest(
            now_digest,
            "21:00",
            parse_digest_date(raw_digest_before.as_deref()),
            &digest
        ));

        // Simulate backup restore / data wipe replacing SyncStateFile in-place
        state = sync_state_dao::SyncStateFile::default();

        // Next tick reads fresh watermarks directly from SyncStateFile -> both fire immediately
        let (notified_after, raw_digest_after) =
            sync_state_dao::load_reminder_watermarks_from(&state);
        assert_eq!(
            collect_due_interview_reminders(
                std::slice::from_ref(&job),
                now_interview,
                30,
                &notified_after
            )
            .len(),
            1
        );
        assert!(should_trigger_daily_digest(
            now_digest,
            "21:00",
            parse_digest_date(raw_digest_after.as_deref()),
            &digest
        ));

        // Verify scheduler tick reads watermarks directly instead of caching thread-local state
        let source = include_str!("reminder.rs");
        let tick_start = source.find("fn run_scheduler_tick").unwrap();
        let tick_end = source[tick_start..].find("pub fn start_scheduler").unwrap() + tick_start;
        let tick_body = &source[tick_start..tick_end];
        assert!(tick_body.contains("sync_state_dao::load_reminder_watermarks()"));
    }

    #[test]
    fn detect_interview_conflicts_finds_overlaps_respects_buffer_and_filters_inactive_or_past() {
        let now = local_dt(2026, 12, 3, 13, 0);

        // Two cross-job interviews 30 minutes apart -> conflicts under default 60m buffer
        let mut job_a = sample_job("boss:a", "boss", "星辰科技", "Rust 架构师");
        job_a.interview_rounds = vec![InterviewRound {
            id: "r1".into(),
            round_name: "技术二面".into(),
            scheduled_at: Some("2026-12-03 14:00".into()),
            meeting_link: Some("https://meeting.tencent.com/dm/a".into()),
            outcome: Some("scheduled".into()),
            ..Default::default()
        }];

        let mut job_b = sample_job("liepin:b", "liepin", "极光云", "后端专家");
        job_b.interview_at = Some("2026-12-03 14:30".into());

        // Exactly 60 minutes after job_b (15:30) and 90m after job_a -> no conflict under 60m buffer
        let mut job_c = sample_job("51job:c", "51job", "远航科技", "基础设施研发");
        job_c.interview_at = Some("2026-12-03 15:30".into());

        // Rejected & Archived jobs at 14:15 -> must be ignored
        let mut rejected = sample_job("boss:rej", "boss", "已拒公司", "开发");
        rejected.pipeline_stage = Some(JobPipelineStage::Rejected);
        rejected.interview_at = Some("2026-12-03 14:15".into());

        let mut archived = sample_job("boss:arc", "boss", "归档公司", "开发");
        archived.pipeline_stage = Some(JobPipelineStage::Archived);
        archived.interview_at = Some("2026-12-03 14:15".into());

        // Past interview >30m ago (12:00) & another past interview (12:15) -> must be ignored
        let mut past_1 = sample_job("boss:past1", "boss", "过去公司A", "开发");
        past_1.interview_at = Some("2026-12-03 12:00".into());
        let mut past_2 = sample_job("boss:past2", "boss", "过去公司B", "开发");
        past_2.interview_at = Some("2026-12-03 12:15".into());

        // Finished round at 14:10 -> must be ignored
        let mut finished = sample_job("boss:done", "boss", "已通过公司", "开发");
        finished.interview_rounds = vec![InterviewRound {
            id: "rd".into(),
            round_name: "一面".into(),
            scheduled_at: Some("2026-12-03 14:10".into()),
            outcome: Some("passed".into()),
            ..Default::default()
        }];

        let jobs = vec![
            job_c, job_b, job_a, rejected, archived, past_1, past_2, finished,
        ];

        // Default 60m buffer: only (boss:a @ 14:00, liepin:b @ 14:30) conflicts with gap 30
        let conflicts_60 =
            detect_interview_conflicts(&jobs, now, DEFAULT_INTERVIEW_CONFLICT_BUFFER_MINUTES);
        assert_eq!(conflicts_60.len(), 1);
        assert_eq!(conflicts_60[0].first.job_id, "boss:a");
        assert_eq!(conflicts_60[0].first.round_name, "技术二面");
        assert_eq!(conflicts_60[0].first.starts_at, "2026-12-03 14:00");
        assert_eq!(
            conflicts_60[0].first.starts_at_ms,
            local_dt(2026, 12, 3, 14, 0).timestamp_millis()
        );
        assert_eq!(
            conflicts_60[0].first.meeting_link.as_deref(),
            Some("https://meeting.tencent.com/dm/a")
        );
        assert_eq!(conflicts_60[0].second.job_id, "liepin:b");
        assert_eq!(conflicts_60[0].second.starts_at, "2026-12-03 14:30");
        assert_eq!(conflicts_60[0].gap_minutes, 30);

        // Custom 30m buffer: 30m gap is >= 30 so no conflict
        let conflicts_30 = detect_interview_conflicts(&jobs, now, 30);
        assert!(conflicts_30.is_empty());

        // Custom 100m buffer: (a,b)=30m, (a,c)=90m, (b,c)=60m all conflict
        let conflicts_100 = detect_interview_conflicts(&jobs, now, 100);
        assert_eq!(conflicts_100.len(), 3);
        assert_eq!(conflicts_100[0].gap_minutes, 30);
        assert_eq!(conflicts_100[1].gap_minutes, 90);
        assert_eq!(conflicts_100[2].gap_minutes, 60);

        // Buffer lower bound clamps 5 -> 15m; upper bound clamps 999 -> 240m
        let mut overlap_10m_1 = sample_job("boss:c1", "boss", "甲", "研发");
        overlap_10m_1.interview_at = Some("2026-12-03 14:00".into());
        let mut overlap_10m_2 = sample_job("boss:c2", "boss", "乙", "研发");
        overlap_10m_2.interview_at = Some("2026-12-03 14:10".into());
        let mut far_5h = sample_job("boss:c3", "boss", "丙", "研发");
        far_5h.interview_at = Some("2026-12-03 19:00".into());
        assert_eq!(
            detect_interview_conflicts(&[overlap_10m_1.clone(), overlap_10m_2.clone()], now, 5)
                .len(),
            1
        );
        assert_eq!(
            detect_interview_conflicts(&[overlap_10m_1, far_5h], now, 999).len(),
            0
        );
    }

    #[test]
    fn parses_normalizes_reminds_and_detects_conflicts_for_chinese_weekday_interviews() {
        // 2026-12-02 is Wednesday
        let wed = local_dt(2026, 12, 2, 10, 0);
        // 2026-12-06 is Sunday
        let sun = local_dt(2026, 12, 6, 10, 0);

        // Same-week prefixes ("本周X" / "这周X")
        assert_eq!(
            parse_interview_local_datetime("本周四 14:00", wed, None),
            Some(local_dt(2026, 12, 3, 14, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("这周日下午两点半", wed, None),
            Some(local_dt(2026, 12, 6, 14, 30))
        );
        // Next-week prefix ("下周X") from Wednesday and from Sunday
        assert_eq!(
            parse_interview_local_datetime("下周一 14:00", wed, None),
            Some(local_dt(2026, 12, 7, 14, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("下周一 14:00", sun, None),
            Some(local_dt(2026, 12, 7, 14, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("下星期二晚间8点", wed, None),
            Some(local_dt(2026, 12, 8, 20, 0))
        );
        // Bare weekday ("周X" / "星期X" / "礼拜X"): nearest on or after anchor date
        assert_eq!(
            parse_interview_local_datetime("周三 10:30", wed, None),
            Some(local_dt(2026, 12, 2, 10, 30))
        );
        assert_eq!(
            parse_interview_local_datetime("周五 15:00 一面", wed, None),
            Some(local_dt(2026, 12, 4, 15, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("周一 10:00", wed, None),
            Some(local_dt(2026, 12, 7, 10, 0))
        );
        assert_eq!(
            parse_interview_local_datetime("礼拜天上午9点半", wed, None),
            Some(local_dt(2026, 12, 6, 9, 30))
        );

        // One-click accept normalization pins exact YYYY-MM-DD HH:MM while keeping freeform untouched
        assert_eq!(
            normalize_relative_interview_time("本周四 14:00", wed),
            "2026-12-03 14:00"
        );
        assert_eq!(
            normalize_relative_interview_time("下周一 14:00", wed),
            "2026-12-07 14:00"
        );
        assert_eq!(
            normalize_relative_interview_time("周三 10:30", wed),
            "2026-12-02 10:30"
        );
        assert_eq!(
            normalize_relative_interview_time("周三 10:00 或 周四 14:00", wed),
            "周三 10:00 或 周四 14:00"
        );
        assert_eq!(
            normalize_relative_interview_time("上周三 14:00", wed),
            "上周三 14:00"
        );

        // Anchored weekday reminders fire on schedule and participate in conflict detection
        let mut job_thu = sample_job("boss:wd-1", "boss", "星辰科技", "Rust 工程师");
        job_thu.created_at = "2026-12-02 10:00:00".into();
        job_thu.updated_at = "2026-12-02 10:00:00".into();
        job_thu.interview_at = Some("本周四 14:00".into());

        let mut job_conflict = sample_job("liepin:wd-2", "liepin", "极光云", "后端专家");
        job_conflict.created_at = "2026-12-02 11:00:00".into();
        job_conflict.updated_at = "2026-12-02 11:00:00".into();
        job_conflict.interview_at = Some("周四 14:20".into());

        let check_now = local_dt(2026, 12, 3, 13, 40);
        let due = collect_due_interview_reminders(
            &[job_thu.clone(), job_conflict.clone()],
            check_now,
            30,
            &HashSet::new(),
        );
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].job_id, "boss:wd-1");
        assert_eq!(due[0].starts_at, local_dt(2026, 12, 3, 14, 0));

        let conflicts = detect_interview_conflicts(
            &[job_thu, job_conflict],
            check_now,
            DEFAULT_INTERVIEW_CONFLICT_BUFFER_MINUTES,
        );
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].first.job_id, "boss:wd-1");
        assert_eq!(conflicts[0].second.job_id, "liepin:wd-2");
        assert_eq!(conflicts[0].gap_minutes, 20);
    }
}
