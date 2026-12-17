//! 统一的中文绝对日期、无年份短日期、相对日期与周几日期解析模块。
//!
//! 为面试提醒（`reminder.rs`）、CRM 相对时间固化（`command/job/crm.rs`）与
//! 约面消息提取（`command/job/interview_hint.rs`）提供单一权威实现，消除解析分叉。

use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use regex::{Captures, Regex};

const ROLLOVER_PAST_DAYS: i64 = 180;

const OPTIONAL_WEEKDAY_TAG: &str = r"(?:\s*[（(]?(?:星期|礼拜|周)[一二三四五六日天][）)]?)?";

const TIME_PATTERN: &str = concat!(
    "(?:",
    "(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\\s*)?",
    "(?P<hour>\\d{1,2})[:：](?P<minute>\\d{2})(?:[:：]\\d{2})?",
    "|",
    "(?:(?P<cn_meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\\s*)?",
    "(?P<cn_hour>\\d{1,2}|二十[一二三]?|十[一二三四五六七八九]?|[一二两三四五六七八九零〇])\\s*[点時时]\\s*",
    "(?:(?P<half>半)|(?P<min_fen>\\d{1,2})\\s*分|(?P<min_two>\\d{2})|(?P<quarter>一刻|三刻)|整)?",
    ")"
);

const BARE_TIME_PATTERN: &str = concat!(
    "(?:",
    "(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\\s*(?:",
    "(?P<hour>\\d{1,2})[:：](?P<minute>\\d{2})(?:[:：]\\d{2})?",
    "|",
    "(?P<cn_hour>\\d{1,2}|二十[一二三]?|十[一二三四五六七八九]?|[一二两三四五六七八九零〇])\\s*[点時时]\\s*",
    "(?:(?P<half>半)|(?P<min_fen>\\d{1,2})\\s*分|(?P<min_two>\\d{2})|(?P<quarter>一刻|三刻)|整)?",
    ")",
    "|",
    "(?:^|[^\\d:])(?P<bare_hour>\\d{1,2})[:：](?P<bare_minute>\\d{2})(?:[:：]\\d{2})?",
    ")"
);

static FULL_NUMERIC_RE: OnceLock<Regex> = OnceLock::new();
static FULL_CN_RE: OnceLock<Regex> = OnceLock::new();
static CN_MONTH_DAY_RE: OnceLock<Regex> = OnceLock::new();
static SHORT_NUMERIC_RE: OnceLock<Regex> = OnceLock::new();
static RELATIVE_CN_RE: OnceLock<Regex> = OnceLock::new();
static WEEKDAY_CN_RE: OnceLock<Regex> = OnceLock::new();
static BARE_TIME_RE: OnceLock<Regex> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelativeDay {
    Today,
    Tomorrow,
    DayAfterTomorrow,
    ThreeDaysLater,
}

impl RelativeDay {
    fn from_token(token: &str) -> Option<Self> {
        match token {
            "今天" | "今日" => Some(Self::Today),
            "明天" | "明日" => Some(Self::Tomorrow),
            "后天" => Some(Self::DayAfterTomorrow),
            "大后天" => Some(Self::ThreeDaysLater),
            _ => None,
        }
    }

    fn offset_days(self) -> i64 {
        match self {
            Self::Today => 0,
            Self::Tomorrow => 1,
            Self::DayAfterTomorrow => 2,
            Self::ThreeDaysLater => 3,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Today => "今天",
            Self::Tomorrow => "明天",
            Self::DayAfterTomorrow => "后天",
            Self::ThreeDaysLater => "大后天",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeekdayScope {
    ThisWeek,
    NextWeek,
    Nearest,
}

impl WeekdayScope {
    fn prefix_label(self) -> &'static str {
        match self {
            Self::ThisWeek => "本",
            Self::NextWeek => "下",
            Self::Nearest => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedCnDateTimeKind {
    FullDate {
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
    },
    MonthDay {
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
    },
    RelativeDay {
        day: RelativeDay,
        hour: u32,
        minute: u32,
    },
    Weekday {
        scope: WeekdayScope,
        /// 0 = Monday ..= 6 = Sunday
        weekday_from_monday: u8,
        hour: u32,
        minute: u32,
    },
    BareTime {
        hour: u32,
        minute: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedCnDateTimeMatch {
    pub start: usize,
    pub end: usize,
    pub kind: ParsedCnDateTimeKind,
}

fn weekday_cn_char(weekday_from_monday: u8) -> &'static str {
    match weekday_from_monday {
        0 => "一",
        1 => "二",
        2 => "三",
        3 => "四",
        4 => "五",
        5 => "六",
        _ => "日",
    }
}

impl ParsedCnDateTimeKind {
    pub fn format_hint(self) -> String {
        match self {
            Self::FullDate {
                year,
                month,
                day,
                hour,
                minute,
            } => format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"),
            Self::MonthDay {
                month,
                day,
                hour,
                minute,
            } => format!("{month}月{day}日 {hour:02}:{minute:02}"),
            Self::RelativeDay { day, hour, minute } => {
                format!("{} {hour:02}:{minute:02}", day.label())
            }
            Self::Weekday {
                scope,
                weekday_from_monday,
                hour,
                minute,
            } => format!(
                "{}周{} {hour:02}:{minute:02}",
                scope.prefix_label(),
                weekday_cn_char(weekday_from_monday)
            ),
            Self::BareTime { hour, minute } => format!("{hour:02}:{minute:02}"),
        }
    }

    pub fn resolve_local(self, base: DateTime<Local>) -> Option<DateTime<Local>> {
        match self {
            Self::FullDate {
                year,
                month,
                day,
                hour,
                minute,
            } => build_local_datetime(year, month, day, hour, minute),
            Self::MonthDay {
                month,
                day,
                hour,
                minute,
            } => resolve_short_month_day(month, day, hour, minute, base),
            Self::RelativeDay { day, hour, minute } => {
                let target_date = base.date_naive() + Duration::days(day.offset_days());
                build_local_datetime(
                    target_date.year(),
                    target_date.month(),
                    target_date.day(),
                    hour,
                    minute,
                )
            }
            Self::Weekday {
                scope,
                weekday_from_monday,
                hour,
                minute,
            } => {
                let base_date = base.date_naive();
                let base_wd = i64::from(base_date.weekday().num_days_from_monday());
                let target_wd = i64::from(weekday_from_monday);
                let day_offset = match scope {
                    WeekdayScope::ThisWeek => target_wd - base_wd,
                    WeekdayScope::NextWeek => 7 + target_wd - base_wd,
                    WeekdayScope::Nearest => (target_wd - base_wd).rem_euclid(7),
                };
                let target_date = base_date + Duration::days(day_offset);
                build_local_datetime(
                    target_date.year(),
                    target_date.month(),
                    target_date.day(),
                    hour,
                    minute,
                )
            }
            Self::BareTime { .. } => None,
        }
    }
}

fn full_numeric_re() -> &'static Regex {
    FULL_NUMERIC_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?:^|[^\d])(?P<year>\d{{4}})[-/.](?P<month>\d{{1,2}})[-/.](?P<day>\d{{1,2}}){OPTIONAL_WEEKDAY_TAG}[T\s]*{TIME_PATTERN}"
        ))
        .expect("full numeric datetime regex")
    })
}

fn full_cn_re() -> &'static Regex {
    FULL_CN_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?:^|[^\d])(?P<year>\d{{4}})年(?P<month>\d{{1,2}})月(?P<day>\d{{1,2}})[日号]?{OPTIONAL_WEEKDAY_TAG}[T\s]*{TIME_PATTERN}"
        ))
        .expect("full Chinese datetime regex")
    })
}

fn cn_month_day_re() -> &'static Regex {
    CN_MONTH_DAY_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?P<month>\d{{1,2}})月(?P<day>\d{{1,2}})[日号]?{OPTIONAL_WEEKDAY_TAG}\s*{TIME_PATTERN}"
        ))
        .expect("Chinese month-day datetime regex")
    })
}

fn short_numeric_re() -> &'static Regex {
    SHORT_NUMERIC_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?:^|[^\d/\-.])(?P<month>\d{{1,2}})[-/](?P<day>\d{{1,2}}){OPTIONAL_WEEKDAY_TAG}\s*{TIME_PATTERN}"
        ))
        .expect("short numeric datetime regex")
    })
}

fn relative_cn_re() -> &'static Regex {
    RELATIVE_CN_RE.get_or_init(|| {
        Regex::new(&format!(
            r"(?P<rel>大后天|今天|今日|明天|明日|后天){OPTIONAL_WEEKDAY_TAG}\s*{TIME_PATTERN}"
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

fn bare_time_re() -> &'static Regex {
    BARE_TIME_RE.get_or_init(|| Regex::new(BARE_TIME_PATTERN).expect("bare time regex"))
}

fn parse_hour_token(token: &str) -> Option<u32> {
    if let Ok(value) = token.parse::<u32>() {
        return (value <= 23).then_some(value);
    }
    match token {
        "零" | "〇" => Some(0),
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
        Some("下午" | "傍晚" | "晚上" | "晚间" | "晚") if (1..=11).contains(&hour) => hour + 12,
        Some("中午") if (1..=5).contains(&hour) => hour + 12,
        Some("凌晨") if hour == 12 => 0,
        _ => hour,
    };
    (adjusted <= 23).then_some(adjusted)
}

fn extract_time_with_start(caps: &Captures<'_>) -> Option<(u32, u32, usize, bool)> {
    if let (Some(hour_match), Some(min_match)) = (caps.name("hour"), caps.name("minute")) {
        let raw_hour = hour_match.as_str().parse::<u32>().ok()?;
        let minute = min_match.as_str().parse::<u32>().ok()?;
        if minute > 59 {
            return None;
        }
        let meridiem = caps.name("meridiem");
        let hour = apply_meridiem(raw_hour, meridiem.map(|m| m.as_str()))?;
        let start = meridiem.map_or(hour_match.start(), |m| m.start());
        return Some((hour, minute, start, meridiem.is_some()));
    }

    if let Some(cn_hour_match) = caps.name("cn_hour") {
        let raw_hour = parse_hour_token(cn_hour_match.as_str())?;
        let meridiem = caps.name("cn_meridiem").or_else(|| caps.name("meridiem"));
        let hour = apply_meridiem(raw_hour, meridiem.map(|m| m.as_str()))?;
        let minute = if caps.name("half").is_some() {
            30
        } else if let Some(m) = caps.name("min_fen").or_else(|| caps.name("min_two")) {
            let value = m.as_str().parse::<u32>().ok()?;
            if value > 59 {
                return None;
            }
            value
        } else if let Some(q) = caps.name("quarter") {
            match q.as_str() {
                "一刻" => 15,
                "三刻" => 45,
                _ => return None,
            }
        } else {
            0
        };
        let start = meridiem.map_or(cn_hour_match.start(), |m| m.start());
        return Some((hour, minute, start, meridiem.is_some()));
    }

    None
}

fn is_valid_month_day(month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 29,
        _ => return false,
    };
    day <= max_day
}

pub fn build_local_datetime(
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

/// 严格解析标准 `"%Y-%m-%d %H:%M:%S"` 本地时间戳。
pub fn parse_local_datetime(value: &str) -> Option<DateTime<Local>> {
    NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M:%S")
        .ok()
        .and_then(|value| Local.from_local_datetime(&value).single())
}

/// 宽松解析记录锚点时间戳（RFC3339 / 常见本地日期时间 / 仅日期）。
pub fn parse_timestamp_local(raw: &str) -> Option<DateTime<Local>> {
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

fn resolve_short_month_day(
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    base: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let mut year = base.year();
    let candidate = match build_local_datetime(year, month, day, hour, minute) {
        Some(dt) => dt,
        None if month == 2 && day == 29 => {
            year += 1;
            build_local_datetime(year, month, day, hour, minute)?
        }
        None => return None,
    };
    if candidate < base - Duration::days(ROLLOVER_PAST_DAYS) {
        year += 1;
        return build_local_datetime(year, month, day, hour, minute);
    }
    Some(candidate)
}

fn find_full_date_in_regex(
    re: &Regex,
    text: &str,
    restrict_hint_year: bool,
) -> Option<ParsedCnDateTimeMatch> {
    for caps in re.captures_iter(text) {
        let (Some(year_match), Some(month_match), Some(day_match), Some(full)) = (
            caps.name("year"),
            caps.name("month"),
            caps.name("day"),
            caps.get(0),
        ) else {
            continue;
        };
        let Some((hour, minute, time_start, has_meridiem)) = extract_time_with_start(&caps) else {
            continue;
        };
        if time_start <= day_match.end() && !has_meridiem {
            continue;
        }
        let Ok(year) = year_match.as_str().parse::<i32>() else {
            continue;
        };
        let Ok(month) = month_match.as_str().parse::<u32>() else {
            continue;
        };
        let Ok(day) = day_match.as_str().parse::<u32>() else {
            continue;
        };
        if restrict_hint_year && !(2020..=2100).contains(&year) {
            continue;
        }
        if NaiveDate::from_ymd_opt(year, month, day).is_some() {
            return Some(ParsedCnDateTimeMatch {
                start: year_match.start(),
                end: full.end(),
                kind: ParsedCnDateTimeKind::FullDate {
                    year,
                    month,
                    day,
                    hour,
                    minute,
                },
            });
        }
    }
    None
}

fn find_full_date_time(text: &str, restrict_hint_year: bool) -> Option<ParsedCnDateTimeMatch> {
    find_full_date_in_regex(full_numeric_re(), text, restrict_hint_year)
        .or_else(|| find_full_date_in_regex(full_cn_re(), text, restrict_hint_year))
}

fn find_cn_month_day_time(text: &str) -> Option<ParsedCnDateTimeMatch> {
    for caps in cn_month_day_re().captures_iter(text) {
        let (Some(month_match), Some(day_match), Some(full)) =
            (caps.name("month"), caps.name("day"), caps.get(0))
        else {
            continue;
        };
        // 若紧跟在 "YYYY年" 之后，说明它属于带年份的完整日期（若其无效不应降级成无年份日期）
        if text[..month_match.start()].ends_with('年') {
            continue;
        }
        let Some((hour, minute, time_start, has_meridiem)) = extract_time_with_start(&caps) else {
            continue;
        };
        if time_start <= day_match.end() && !has_meridiem {
            continue;
        }
        let Ok(month) = month_match.as_str().parse::<u32>() else {
            continue;
        };
        let Ok(day) = day_match.as_str().parse::<u32>() else {
            continue;
        };
        if is_valid_month_day(month, day) {
            return Some(ParsedCnDateTimeMatch {
                start: month_match.start(),
                end: full.end(),
                kind: ParsedCnDateTimeKind::MonthDay {
                    month,
                    day,
                    hour,
                    minute,
                },
            });
        }
    }
    None
}

fn find_short_numeric_month_day_time(text: &str) -> Option<ParsedCnDateTimeMatch> {
    for caps in short_numeric_re().captures_iter(text) {
        let (Some(month_match), Some(day_match), Some(full)) =
            (caps.name("month"), caps.name("day"), caps.get(0))
        else {
            continue;
        };
        let Some((hour, minute, time_start, has_meridiem)) = extract_time_with_start(&caps) else {
            continue;
        };
        if time_start <= day_match.end() && !has_meridiem {
            continue;
        }
        let Ok(month) = month_match.as_str().parse::<u32>() else {
            continue;
        };
        let Ok(day) = day_match.as_str().parse::<u32>() else {
            continue;
        };
        if is_valid_month_day(month, day) {
            return Some(ParsedCnDateTimeMatch {
                start: month_match.start(),
                end: full.end(),
                kind: ParsedCnDateTimeKind::MonthDay {
                    month,
                    day,
                    hour,
                    minute,
                },
            });
        }
    }
    None
}

fn find_relative_day_time(text: &str) -> Option<ParsedCnDateTimeMatch> {
    for caps in relative_cn_re().captures_iter(text) {
        let (Some(rel_match), Some(full)) = (caps.name("rel"), caps.get(0)) else {
            continue;
        };
        let Some(day) = RelativeDay::from_token(rel_match.as_str()) else {
            continue;
        };
        let Some((hour, minute, _, _)) = extract_time_with_start(&caps) else {
            continue;
        };
        return Some(ParsedCnDateTimeMatch {
            start: full.start(),
            end: full.end(),
            kind: ParsedCnDateTimeKind::RelativeDay { day, hour, minute },
        });
    }
    None
}

/// 解析中文周几日期：
/// - `本周X` / `这周X`：落在基准日所在自然周（周一至周日）的周 X；
/// - `下周X`：落在基准日下一自然周（周一至周日）的周 X；
/// - 裸 `周X` / `星期X` / `礼拜X`：从基准日当天起算最近的周 X（含当天，偏移 0..=6 天）；
/// - 显式拒绝 `上周X`、`下下周X` 等过去或歧义表达。
fn find_weekday_time(text: &str) -> Option<ParsedCnDateTimeMatch> {
    for caps in weekday_cn_re().captures_iter(text) {
        let full = caps.get(0)?;
        if let Some(prev_char) = text[..full.start()].chars().next_back() {
            if matches!(prev_char, '上' | '下' | '本' | '这') {
                continue;
            }
        }
        let scope = match caps.name("prefix").map(|m| m.as_str()) {
            Some("上") => continue,
            Some("本" | "这") => WeekdayScope::ThisWeek,
            Some("下") => WeekdayScope::NextWeek,
            None => WeekdayScope::Nearest,
            _ => continue,
        };
        let weekday_from_monday: u8 = match caps.name("wd")?.as_str() {
            "一" => 0,
            "二" => 1,
            "三" => 2,
            "四" => 3,
            "五" => 4,
            "六" => 5,
            "日" | "天" => 6,
            _ => continue,
        };
        let Some((hour, minute, _, _)) = extract_time_with_start(&caps) else {
            continue;
        };
        return Some(ParsedCnDateTimeMatch {
            start: full.start(),
            end: full.end(),
            kind: ParsedCnDateTimeKind::Weekday {
                scope,
                weekday_from_monday,
                hour,
                minute,
            },
        });
    }
    None
}

fn find_bare_time(text: &str) -> Option<ParsedCnDateTimeMatch> {
    for caps in bare_time_re().captures_iter(text) {
        let full = caps.get(0)?;
        if let Some((hour, minute, start, _)) = extract_time_with_start(&caps) {
            return Some(ParsedCnDateTimeMatch {
                start,
                end: full.end(),
                kind: ParsedCnDateTimeKind::BareTime { hour, minute },
            });
        }
        if let (Some(bh), Some(bm)) = (caps.name("bare_hour"), caps.name("bare_minute")) {
            if let (Ok(hour), Ok(minute)) =
                (bh.as_str().parse::<u32>(), bm.as_str().parse::<u32>())
            {
                if hour <= 23 && minute <= 59 {
                    return Some(ParsedCnDateTimeMatch {
                        start: bh.start(),
                        end: full.end(),
                        kind: ParsedCnDateTimeKind::BareTime { hour, minute },
                    });
                }
            }
        }
    }
    None
}

/// 从已清理 URL 的招聘方沟通消息文本中提取可读面试时间建议（不依赖当前时间）。
pub fn extract_interview_time_hint(cleaned_text: &str) -> Option<String> {
    let matched = find_full_date_time(cleaned_text, true)
        .or_else(|| find_cn_month_day_time(cleaned_text))
        .or_else(|| find_short_numeric_month_day_time(cleaned_text))
        .or_else(|| find_relative_day_time(cleaned_text))
        .or_else(|| find_weekday_time(cleaned_text))
        .or_else(|| find_bare_time(cleaned_text))?;
    Some(matched.kind.format_hint())
}

/// 若文本整体为可无歧义解析的中文相对日期（`今天`/`明天`/`后天`/`大后天` 或
/// `本周X`/`这周X`/`下周X`/`周X` + 具体时刻），则按 `now` 固化为标准 `"YYYY-MM-DD HH:MM"`；
/// 已明确日期或无法解析的自由文本保持原样。
pub fn normalize_relative_interview_time(raw: &str, now: DateTime<Local>) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return raw.to_string();
    }
    if let Some(matched) = find_relative_day_time(trimmed) {
        if matched.start == 0 && matched.end == trimmed.len() {
            return match matched.kind.resolve_local(now) {
                Some(dt) => dt.format("%Y-%m-%d %H:%M").to_string(),
                None => raw.to_string(),
            };
        }
    }
    if let Some(matched) = find_weekday_time(trimmed) {
        if matched.start == 0 && matched.end == trimmed.len() {
            return match matched.kind.resolve_local(now) {
                Some(dt) => dt.format("%Y-%m-%d %H:%M").to_string(),
                None => raw.to_string(),
            };
        }
    }
    raw.to_string()
}

/// 将面试时间文本解析为本地精确时刻；缺少明确日期或时刻的模糊备注一律返回 `None`。
///
/// 对相对日期（如 `"明天 10:00"`）、周几（如 `"本周四 14:00"`）与无年份短日期
/// 优先以 `anchor`（岗位记录时间戳）作为基准日，避免跨天后相对日期随 `now` 永远顺延而漏提醒；
/// 仅当 `anchor` 缺失时回落到 `now`。
pub fn parse_interview_local_datetime(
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

    if let Some(matched) = find_full_date_time(text, false) {
        return matched.kind.resolve_local(now);
    }

    let base = anchor.unwrap_or(now);

    if let Some(matched) = find_relative_day_time(text)
        .or_else(|| find_cn_month_day_time(text))
        .or_else(|| find_short_numeric_month_day_time(text))
        .or_else(|| find_weekday_time(text))
    {
        return matched.kind.resolve_local(base);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_dt(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        build_local_datetime(year, month, day, hour, minute).expect("valid local datetime")
    }

    #[test]
    fn extracts_hints_consistently_with_reminder_parser() {
        let wed = local_dt(2026, 12, 2, 10, 0);

        let hint_cases = [
            ("2026-12-05 14:30", "2026-12-05 14:30", Some(local_dt(2026, 12, 5, 14, 30))),
            ("12月5日 下午2点半", "12月5日 14:30", Some(local_dt(2026, 12, 5, 14, 30))),
            ("12/5下午2点半", "12月5日 14:30", Some(local_dt(2026, 12, 5, 14, 30))),
            ("12/05 15:00", "12月5日 15:00", Some(local_dt(2026, 12, 5, 15, 0))),
            ("明天下午2点半", "明天 14:30", Some(local_dt(2026, 12, 3, 14, 30))),
            ("后天上午10:30", "后天 10:30", Some(local_dt(2026, 12, 4, 10, 30))),
            ("本周四下午2点", "本周四 14:00", Some(local_dt(2026, 12, 3, 14, 0))),
            ("下周一 14:00", "下周一 14:00", Some(local_dt(2026, 12, 7, 14, 0))),
            ("这周天上午9点半", "本周日 09:30", Some(local_dt(2026, 12, 6, 9, 30))),
            ("周三 10:30", "周三 10:30", Some(local_dt(2026, 12, 2, 10, 30))),
        ];

        for (raw, expected_hint, expected_dt) in hint_cases {
            assert_eq!(
                extract_interview_time_hint(raw).as_deref(),
                Some(expected_hint),
                "hint mismatch for `{raw}`"
            );
            assert_eq!(
                parse_interview_local_datetime(raw, wed, None),
                expected_dt,
                "datetime mismatch for `{raw}`"
            );
        }

        // Bare time is accepted as a hint, but rejected as an exact reminder datetime
        assert_eq!(extract_interview_time_hint("下午3点半").as_deref(), Some("15:30"));
        assert_eq!(parse_interview_local_datetime("下午3点半", wed, None), None);
    }

    #[test]
    fn rejects_past_double_prefix_weekdays_and_invalid_calendar_dates() {
        let wed = local_dt(2026, 12, 2, 10, 0);

        for invalid in [
            "上周三 14:00",
            "下下周一 10:00",
            "2026-02-30 14:00",
            "2026年02月29日 14:00",
            "2026-12-05 25:00",
            "12月5日 14点75分",
            "2026-12-15:00",
        ] {
            assert_eq!(
                parse_interview_local_datetime(invalid, wed, None),
                None,
                "parse_interview_local_datetime must reject `{invalid}`"
            );
        }

        assert_eq!(extract_interview_time_hint("上周三 14:00").as_deref(), Some("14:00"));
        assert_eq!(extract_interview_time_hint("2026年02月29日"), None);
    }

    #[test]
    fn normalizes_only_full_string_relative_and_weekday_expressions() {
        let wed = local_dt(2026, 12, 2, 10, 0);
        assert_eq!(normalize_relative_interview_time("明天 10:00", wed), "2026-12-03 10:00");
        assert_eq!(normalize_relative_interview_time("本周四 14:00", wed), "2026-12-03 14:00");
        assert_eq!(normalize_relative_interview_time("下周一 14:00", wed), "2026-12-07 14:00");
        assert_eq!(normalize_relative_interview_time("上周三 14:00", wed), "上周三 14:00");
        assert_eq!(
            normalize_relative_interview_time("今天 10:00 或 明天 14:00", wed),
            "今天 10:00 或 明天 14:00"
        );
    }
}
