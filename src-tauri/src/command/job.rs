mod export;
mod overview;
mod search;

pub use export::*;
pub use overview::*;
pub use search::*;

use crate::command::base::CommandResult;
use crate::config;
use crate::dao::model::{
    ChatMessageRecord, InterviewJobAnalysis, InterviewPrepPack, InterviewRound, JobDetail,
    JobPipelineStage, OfferPackage,
};
use crate::dao::sync_state_dao::{self, PlatformSyncMeta, SyncedJobSignal};
use crate::dao::{
    analysis_dao, auto_reply_log_dao, chat_message_dao, job_detail_dao, manual_review_dao,
    processed_job_dao,
};
use crate::job_description::ParsedJobDescription;
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, TimeZone};
use overview::{compute_effective_stages, is_interview_stage};
#[cfg(test)]
use overview::{build_job_search_overview, build_job_search_overview_from};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

fn validate_job_source_url(raw: &str) -> anyhow::Result<String> {
    let valid = crate::command::base::validate_external_url(raw)
        .map_err(|error| anyhow::anyhow!(error))?;
    let parsed = reqwest::Url::parse(&valid)?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if !["zhipin.com", "liepin.com", "51job.com"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
    {
        anyhow::bail!("职位链接不是受支持平台的网页地址");
    }
    Ok(valid)
}

#[tauri::command]
pub fn job_open_source(app_handle: tauri::AppHandle, id: String) -> CommandResult<()> {
    let result = (|| -> anyhow::Result<()> {
        let job = job_detail_dao::get_by_id(&id)?.ok_or_else(|| anyhow::anyhow!("岗位不存在"))?;
        let source = job
            .source_url
            .filter(|url| !url.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("该历史岗位未保存原始JD链接"))?;
        let valid_url = validate_job_source_url(&source)?;
        tauri_plugin_opener::OpenerExt::opener(&app_handle)
            .open_url(valid_url, None::<&str>)
            .map_err(|error| anyhow::anyhow!("打开原始职位链接失败: {error}"))?;
        Ok(())
    })();
    match result {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn job_list() -> CommandResult<Vec<JobDetail>> {
    CommandResult::ok((*job_detail_dao::try_list_shared()).clone())
}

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

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ExtractedInterviewHint {
    pub suggested_time: String,
    #[serde(default)]
    pub meeting_link: Option<String>,
    pub source_excerpt: String,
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

const MEETING_LINK_HOSTS: &[&str] = &[
    "meeting.tencent.com",
    "wemeet.qq.com",
    "vc.feishu.cn",
    "meetings.feishu.cn",
    "meeting.dingtalk.com",
    "zoom.us",
    "teams.microsoft.com",
    "meet.google.com",
    "voovmeeting.com",
    "meeting.huaweicloud.com",
    "meeting.163.com",
];

const MEETING_TEXT_INDICATORS: &[&str] = &[
    "meeting.tencent.com",
    "wemeet.qq.com",
    "vc.feishu.cn",
    "meetings.feishu.cn",
    "meeting.dingtalk.com",
    "zoom.us",
    "teams.microsoft.com",
    "meet.google.com",
    "voovmeeting.com",
    "腾讯会议",
    "飞书会议",
    "钉钉会议",
];

fn contains_meeting_indicator(text: &str) -> bool {
    let lower = text.to_lowercase();
    MEETING_TEXT_INDICATORS
        .iter()
        .any(|indicator| lower.contains(indicator))
}

fn is_known_meeting_host(host: &str) -> bool {
    let host_lower = host.to_ascii_lowercase();
    MEETING_LINK_HOSTS
        .iter()
        .any(|domain| host_lower == *domain || host_lower.ends_with(&format!(".{domain}")))
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"https?://[^\s<>"'（）【】《》「」『』，。、；：！？]+"#)
            .expect("valid meeting url regex")
    })
}

fn strip_urls(text: &str) -> String {
    url_regex().replace_all(text, " ").into_owned()
}

fn extract_meeting_link(text: &str, allow_generic_http: bool) -> Option<String> {
    let mut fallback: Option<String> = None;
    for matched in url_regex().find_iter(text) {
        let trimmed = matched.as_str().trim_end_matches(|ch: char| {
            matches!(
                ch,
                '.' | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | ')'
                    | ']'
                    | '}'
                    | '"'
                    | '\''
                    | '>'
                    | '。'
                    | '，'
                    | '、'
                    | '；'
                    | '：'
                    | '！'
                    | '？'
                    | '）'
                    | '】'
                    | '》'
                    | '」'
                    | '”'
                    | '’'
            )
        });
        let Ok(valid) = crate::command::base::validate_external_url(trimmed) else {
            continue;
        };
        let Ok(parsed) = reqwest::Url::parse(&valid) else {
            continue;
        };
        if parsed.host_str().is_some_and(is_known_meeting_host) {
            return Some(valid);
        }
        if allow_generic_http && fallback.is_none() {
            fallback = Some(valid);
        }
    }
    fallback
}

fn parse_cn_or_arabic_hour(raw: &str) -> Option<u32> {
    if let Ok(n) = raw.parse::<u32>() {
        return (n <= 23).then_some(n);
    }
    match raw {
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
        _ => None,
    }
}

fn apply_cn_meridiem(hour: u32, meridiem: Option<&str>) -> Option<u32> {
    let adjusted = match meridiem.unwrap_or("") {
        "下午" | "傍晚" | "晚上" | "晚间" | "晚" => {
            if (1..=11).contains(&hour) {
                hour + 12
            } else {
                hour
            }
        }
        "中午" => {
            if (1..=5).contains(&hour) {
                hour + 12
            } else {
                hour
            }
        }
        "凌晨" => {
            if hour == 12 {
                0
            } else {
                hour
            }
        }
        _ => hour,
    };
    (adjusted <= 23).then_some(adjusted)
}

fn parse_time_captures(caps: &regex::Captures<'_>) -> Option<(u32, u32, usize)> {
    let meridiem = caps.name("meridiem").map(|m| m.as_str());
    if let (Some(ch), Some(cm)) = (caps.name("ch"), caps.name("cm")) {
        let hour = ch.as_str().parse::<u32>().ok()?;
        let minute = cm.as_str().parse::<u32>().ok()?;
        if minute > 59 {
            return None;
        }
        let hour = apply_cn_meridiem(hour, meridiem)?;
        let start = caps.name("meridiem").map_or(ch.start(), |m| m.start());
        return Some((hour, minute, start));
    }
    if let Some(zh) = caps.name("zh") {
        let hour = parse_cn_or_arabic_hour(zh.as_str())?;
        let minute = if caps.name("half").is_some() {
            30
        } else if caps.name("q1").is_some() {
            15
        } else if caps.name("q3").is_some() {
            45
        } else if let Some(zm) = caps.name("zm") {
            let value = zm.as_str().parse::<u32>().ok()?;
            if value > 59 {
                return None;
            }
            value
        } else {
            0
        };
        let hour = apply_cn_meridiem(hour, meridiem)?;
        let start = caps.name("meridiem").map_or(zh.start(), |m| m.start());
        return Some((hour, minute, start));
    }
    None
}

fn is_valid_calendar_day(year: Option<i32>, month: u32, day: u32) -> bool {
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    if let Some(y) = year {
        return (2020..=2100).contains(&y) && NaiveDate::from_ymd_opt(y, month, day).is_some();
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 29,
        _ => return false,
    };
    day <= max_day
}

fn extract_interview_time(text: &str) -> Option<String> {
    let cleaned = strip_urls(text);

    static FULL_DATE_RE: OnceLock<Regex> = OnceLock::new();
    let full_date_re = FULL_DATE_RE.get_or_init(|| {
        Regex::new(
            r"(?P<year>20\d{2})[-/.年](?P<month>\d{1,2})[-/.月](?P<day>\d{1,2})[日号]?(?:\s*[（(]?(?:星期|礼拜|周)[一二三四五六日天][）)]?)?[T\s]*(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\s*)?(?:(?P<ch>\d{1,2})[:：](?P<cm>\d{2})(?:[:：]\d{2})?|(?P<zh>\d{1,2}|十二|十一|十|[一二两三四五六七八九])[点时](?:(?P<half>半)|(?P<q1>一刻)|(?P<q3>三刻)|(?P<zm>\d{1,2})分?)?)",
        )
        .expect("valid full date regex")
    });
    for caps in full_date_re.captures_iter(&cleaned) {
        let Some(day_match) = caps.name("day") else {
            continue;
        };
        let Some((hour, minute, time_start)) = parse_time_captures(&caps) else {
            continue;
        };
        if time_start <= day_match.end() {
            continue;
        }
        let year = caps["year"].parse::<i32>().ok()?;
        let month = caps["month"].parse::<u32>().ok()?;
        let day = day_match.as_str().parse::<u32>().ok()?;
        if is_valid_calendar_day(Some(year), month, day) {
            return Some(format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"));
        }
    }

    static CN_MONTH_DAY_RE: OnceLock<Regex> = OnceLock::new();
    let cn_month_day_re = CN_MONTH_DAY_RE.get_or_init(|| {
        Regex::new(
            r"(?P<month>\d{1,2})月(?P<day>\d{1,2})[日号]?(?:\s*[（(]?(?:星期|礼拜|周)[一二三四五六日天][）)]?)?\s*(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\s*)?(?:(?P<ch>\d{1,2})[:：](?P<cm>\d{2})(?:[:：]\d{2})?|(?P<zh>\d{1,2}|十二|十一|十|[一二两三四五六七八九])[点时](?:(?P<half>半)|(?P<q1>一刻)|(?P<q3>三刻)|(?P<zm>\d{1,2})分?)?)",
        )
        .expect("valid cn month day regex")
    });
    for caps in cn_month_day_re.captures_iter(&cleaned) {
        let Some(day_match) = caps.name("day") else {
            continue;
        };
        let Some((hour, minute, time_start)) = parse_time_captures(&caps) else {
            continue;
        };
        if time_start <= day_match.end() {
            continue;
        }
        let month = caps["month"].parse::<u32>().ok()?;
        let day = day_match.as_str().parse::<u32>().ok()?;
        if is_valid_calendar_day(None, month, day) {
            return Some(format!("{month}月{day}日 {hour:02}:{minute:02}"));
        }
    }

    static SHORT_NUMERIC_DATE_RE: OnceLock<Regex> = OnceLock::new();
    let short_numeric_date_re = SHORT_NUMERIC_DATE_RE.get_or_init(|| {
        Regex::new(
            r"(?:^|[^\d/.-])(?P<month>\d{1,2})[-/](?P<day>\d{1,2})(?:\s*[（(]?(?:星期|礼拜|周)[一二三四五六日天][）)]?)?\s*(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\s*)?(?:(?P<ch>\d{1,2})[:：](?P<cm>\d{2})(?:[:：]\d{2})?|(?P<zh>\d{1,2}|十二|十一|十|[一二两三四五六七八九])[点时](?:(?P<half>半)|(?P<q1>一刻)|(?P<q3>三刻)|(?P<zm>\d{1,2})分?)?)",
        )
        .expect("valid short numeric date regex")
    });
    for caps in short_numeric_date_re.captures_iter(&cleaned) {
        let Some(day_match) = caps.name("day") else {
            continue;
        };
        let Some((hour, minute, time_start)) = parse_time_captures(&caps) else {
            continue;
        };
        if time_start <= day_match.end() {
            continue;
        }
        let month = caps["month"].parse::<u32>().ok()?;
        let day = day_match.as_str().parse::<u32>().ok()?;
        if is_valid_calendar_day(None, month, day) {
            return Some(format!("{month}月{day}日 {hour:02}:{minute:02}"));
        }
    }

    static RELATIVE_DAY_RE: OnceLock<Regex> = OnceLock::new();
    let relative_day_re = RELATIVE_DAY_RE.get_or_init(|| {
        Regex::new(
            r"(?P<rel>大后天|今天|今日|明天|明日|后天)(?:\s*[（(]?(?:星期|礼拜|周)[一二三四五六日天][）)]?)?\s*(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\s*)?(?:(?P<ch>\d{1,2})[:：](?P<cm>\d{2})(?:[:：]\d{2})?|(?P<zh>\d{1,2}|十二|十一|十|[一二两三四五六七八九])[点时](?:(?P<half>半)|(?P<q1>一刻)|(?P<q3>三刻)|(?P<zm>\d{1,2})分?)?)",
        )
        .expect("valid relative day regex")
    });
    for caps in relative_day_re.captures_iter(&cleaned) {
        let Some((hour, minute, _)) = parse_time_captures(&caps) else {
            continue;
        };
        let rel = match &caps["rel"] {
            "今日" => "今天",
            "明日" => "明天",
            other => other,
        };
        return Some(format!("{rel} {hour:02}:{minute:02}"));
    }

    static WEEKDAY_RE: OnceLock<Regex> = OnceLock::new();
    let weekday_re = WEEKDAY_RE.get_or_init(|| {
        Regex::new(
            r"(?P<prefix>本|这|下)?(?:星期|礼拜|周)(?P<wd>[一二三四五六日天])\s*(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\s*)?(?:(?P<ch>\d{1,2})[:：](?P<cm>\d{2})(?:[:：]\d{2})?|(?P<zh>\d{1,2}|十二|十一|十|[一二两三四五六七八九])[点时](?:(?P<half>半)|(?P<q1>一刻)|(?P<q3>三刻)|(?P<zm>\d{1,2})分?)?)",
        )
        .expect("valid weekday regex")
    });
    for caps in weekday_re.captures_iter(&cleaned) {
        let Some((hour, minute, _)) = parse_time_captures(&caps) else {
            continue;
        };
        let prefix = match caps.name("prefix").map(|m| m.as_str()) {
            Some("这") => "本",
            Some(p) => p,
            None => "",
        };
        let wd = match &caps["wd"] {
            "天" => "日",
            other => other,
        };
        return Some(format!("{prefix}周{wd} {hour:02}:{minute:02}"));
    }

    static BARE_TIME_RE: OnceLock<Regex> = OnceLock::new();
    let bare_time_re = BARE_TIME_RE.get_or_init(|| {
        Regex::new(
            r"(?:(?P<meridiem>凌晨|早上|早晨|早|上午|中午|下午|傍晚|晚上|晚间|晚)\s*(?:(?P<ch>\d{1,2})[:：](?P<cm>\d{2})(?:[:：]\d{2})?|(?P<zh>\d{1,2}|十二|十一|十|[一二两三四五六七八九])[点时](?:(?P<half>半)|(?P<q1>一刻)|(?P<q3>三刻)|(?P<zm>\d{1,2})分?)?)|(?:^|[^\d:])(?P<ch2>\d{1,2})[:：](?P<cm2>\d{2})(?:[:：]\d{2})?)",
        )
        .expect("valid bare time regex")
    });
    for caps in bare_time_re.captures_iter(&cleaned) {
        if let Some((hour, minute, _)) = parse_time_captures(&caps) {
            return Some(format!("{hour:02}:{minute:02}"));
        }
        if let (Some(ch2), Some(cm2)) = (caps.name("ch2"), caps.name("cm2")) {
            if let (Ok(hour), Ok(minute)) =
                (ch2.as_str().parse::<u32>(), cm2.as_str().parse::<u32>())
            {
                if hour <= 23 && minute <= 59 {
                    return Some(format!("{hour:02}:{minute:02}"));
                }
            }
        }
    }

    None
}

fn compact_excerpt(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let excerpt: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        format!("{excerpt}…")
    } else {
        excerpt
    }
}

pub(crate) fn extract_interview_hint_from_text(text: &str) -> Option<ExtractedInterviewHint> {
    let trimmed = text.trim();
    if trimmed.is_empty() || is_explicit_rejection(trimmed) {
        return None;
    }
    let invite = is_interview_invite(trimmed);
    let meeting_indicator = contains_meeting_indicator(trimmed);
    if !invite && !meeting_indicator {
        return None;
    }

    let meeting_link = extract_meeting_link(trimmed, invite);
    let suggested_time = extract_interview_time(trimmed).unwrap_or_default();
    if suggested_time.is_empty() && meeting_link.is_none() {
        return None;
    }

    Some(ExtractedInterviewHint {
        suggested_time,
        meeting_link,
        source_excerpt: compact_excerpt(trimmed),
    })
}

/// 零 LLM 成本地从招聘方最新沟通消息中提取面试时间与会议链接。
///
/// 仅在存在明确约面话术或会议平台链接时触发；若最新招聘方消息已明确婉拒则返回 `None`。
#[cfg(test)]
pub(crate) fn extract_interview_hint_from_messages(
    messages: &[ChatMessageRecord],
) -> Option<ExtractedInterviewHint> {
    let refs: Vec<&ChatMessageRecord> = messages.iter().collect();
    extract_interview_hint_from_message_refs(&refs)
}

fn extract_interview_hint_from_message_refs(
    messages: &[&ChatMessageRecord],
) -> Option<ExtractedInterviewHint> {
    let mut incoming: Vec<&ChatMessageRecord> = messages
        .iter()
        .copied()
        .filter(|message| message.received && !message.text.trim().is_empty())
        .collect();
    if incoming.is_empty() {
        return None;
    }
    incoming.sort_by(|left, right| (right.time, right.mid).cmp(&(left.time, left.mid)));

    // 若招聘方最新消息已明确婉拒，不再提示历史约面信息
    if is_explicit_rejection(&incoming[0].text) {
        return None;
    }

    let mut primary: Option<ExtractedInterviewHint> = None;
    for message in incoming.into_iter().take(10) {
        if is_explicit_rejection(&message.text) {
            break;
        }
        let Some(hint) = extract_interview_hint_from_text(&message.text) else {
            continue;
        };
        match primary.as_mut() {
            None => {
                let complete = !hint.suggested_time.is_empty() && hint.meeting_link.is_some();
                primary = Some(hint);
                if complete {
                    break;
                }
            }
            Some(current) => {
                if current.suggested_time.is_empty() && !hint.suggested_time.is_empty() {
                    current.suggested_time = hint.suggested_time;
                }
                if current.meeting_link.is_none() && hint.meeting_link.is_some() {
                    current.meeting_link = hint.meeting_link;
                }
                if !current.suggested_time.is_empty() && current.meeting_link.is_some() {
                    break;
                }
            }
        }
    }

    primary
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
fn build_job_list_items(jobs: Vec<JobDetail>, messages: Vec<ChatMessageRecord>) -> Vec<JobListItem> {
    build_job_list_items_with_signals(&jobs, &messages, &HashMap::new())
}

fn build_job_list_items_with_signals(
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
                        signal.and_then(|s| s.last_message_at).or_else(|| msg_latest.map(|m| m.time)),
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

fn normalized_job_platform(job: &JobDetail) -> &'static str {
    if job.platform.eq_ignore_ascii_case("51job") || job.id.starts_with("51job:") {
        "51job"
    } else if job.platform.eq_ignore_ascii_case("liepin") || job.id.starts_with("liepin:") {
        "liepin"
    } else {
        "boss"
    }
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
                    platform: normalized_job_platform(&item.job).to_string(),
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

#[cfg(test)]
mod communication_status_tests {
    use super::{build_job_list_items, is_explicit_rejection, CommunicationStatus, job_list_with_status, build_job_search_overview};
    use crate::dao::job_detail_dao;
    use chrono::Local;
    use crate::dao::model::{ChatMessageRecord, JobDetail};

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

    #[test]
    fn three_platform_workers_persist_results_for_both_job_management_and_overview() {
        let directory=tempfile::tempdir().unwrap();
        crate::dao::init(directory.path()).unwrap();
        let barrier=std::sync::Arc::new(std::sync::Barrier::new(3));
        let now=Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let workers=[("boss","boss-test-00000001"),("liepin","liepin:123456789"),("51job","51job:123456789")].map(|(platform,id)| {
            let mut record=job(id);
            record.platform=platform.into();
            record.source_url=Some(format!("https://example.test/{platform}/jd"));
            record.is_send_resume=true;
            record.created_at=now.clone();record.updated_at=now.clone();record.resume_sent_at=Some(now.clone());
            let barrier=barrier.clone();
            std::thread::spawn(move || { barrier.wait(); job_detail_dao::create(record).unwrap(); })
        });
        for worker in workers { worker.join().unwrap(); }
        let list=job_list_with_status().data.unwrap();
        assert_eq!(list.len(),3);
        assert!(list.iter().all(|item|item.job.is_send_resume && item.job.source_url.is_some()));
        let overview=build_job_search_overview(0,80).unwrap();
        assert_eq!(overview.metrics.resume_sent_jobs,3);
        assert_eq!(overview.metrics.total_jobs,3);
        assert_eq!(overview.source_distribution.len(),3);
        assert!(overview.source_distribution.iter().any(|slice|slice.source=="前程无忧" && slice.count==1));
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

    #[test]
    fn recognizes_explicit_rejection_messages() {
        assert!(is_explicit_rejection("您好，您的经历和岗位不太合适"));
        assert!(is_explicit_rejection("这个职位已经招满了"));
        assert!(is_explicit_rejection("目前没有 HC，感谢关注"));
    }

    #[test]
    fn recognizes_interview_invitations_without_false_positives() {
        assert!(super::is_interview_invite("您好，邀请您参加明天下午3点的视频面试"));
        assert!(super::is_interview_invite("发您腾讯会议链接，咱们约一下一面时间"));
        assert!(!super::is_interview_invite("您好，可以发一份最新简历吗？"));
        assert!(!super::is_interview_invite("不好意思，这个岗位暂时不考虑，面试取消"));
    }

    #[test]
    fn dual_track_state_machine_advances_forward_and_preserves_manual_high_stages() {
        let later_ms = super::parse_local_datetime("2026-08-19 10:00:00")
            .unwrap()
            .timestamp_millis();
        let mut applied_job = job("j-advance");
        applied_job.pipeline_stage = Some(super::JobPipelineStage::Applied);
        let invite_signal = super::SyncedJobSignal {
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
        offer_job.pipeline_stage = Some(super::JobPipelineStage::Offer);
        signals.insert(
            "j-offer".into(),
            super::SyncedJobSignal {
                job_id: "j-offer".into(),
                platform: "boss".into(),
                unread_count: 1,
                last_message_preview: Some("好的收到".into()),
                last_message_at: Some(later_ms + 1_000),
                last_message_received: Some(true),
                ..Default::default()
            },
        );

        let items = super::build_job_list_items_with_signals(
            &[applied_job, offer_job],
            &[],
            &signals,
        );
        let advanced = items.iter().find(|i| i.job.id == "j-advance").unwrap();
        let kept_offer = items.iter().find(|i| i.job.id == "j-offer").unwrap();

        assert_eq!(advanced.communication_status, CommunicationStatus::InterviewInvited);
        assert_eq!(advanced.effective_stage, super::JobPipelineStage::InterviewScheduled);
        assert_eq!(advanced.unread_count, 1);
        assert_eq!(
            advanced.latest_message.as_deref(),
            Some("您好，邀请您参加明天下午面试")
        );
        // Offer 阶段不会被同步覆盖回 Replied
        assert_eq!(kept_offer.effective_stage, super::JobPipelineStage::Offer);
    }

    #[test]
    fn manual_drag_back_sticks_until_newer_signal_arrives() {
        let signal_ms = super::parse_local_datetime("2026-08-19 10:00:00")
            .unwrap()
            .timestamp_millis();
        let mut dragged = job("j-drag-back");
        dragged.pipeline_stage = Some(super::JobPipelineStage::Replied);
        // 用户在 10:05 手工拖回纠正误判
        dragged.updated_at = "2026-08-19 10:05:00".into();

        let mut signals = std::collections::HashMap::new();
        signals.insert(
            "j-drag-back".into(),
            super::SyncedJobSignal {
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

        let items = super::build_job_list_items_with_signals(
            std::slice::from_ref(&dragged),
            &[],
            &signals,
        );
        assert_eq!(items[0].effective_stage, super::JobPipelineStage::Replied);

        // 10:30 收到更新的真实邀约消息，应自动推进回 InterviewScheduled
        let newer_ms = super::parse_local_datetime("2026-08-19 10:30:00")
            .unwrap()
            .timestamp_millis();
        signals.get_mut("j-drag-back").unwrap().last_message_at = Some(newer_ms);
        let items_after = super::build_job_list_items_with_signals(&[dragged], &[], &signals);
        assert_eq!(
            items_after[0].effective_stage,
            super::JobPipelineStage::InterviewScheduled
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
                message("j-later-rejected", 4, true, "不好意思岗位已招满，暂不考虑", 2000),
            ],
        );
        let revived = items.iter().find(|i| i.job.id == "j-revived").unwrap();
        let later_rejected = items.iter().find(|i| i.job.id == "j-later-rejected").unwrap();
        assert_eq!(revived.communication_status, CommunicationStatus::InterviewInvited);
        assert_eq!(revived.effective_stage, super::JobPipelineStage::InterviewScheduled);
        assert_eq!(later_rejected.communication_status, CommunicationStatus::Rejected);
        assert_eq!(later_rejected.effective_stage, super::JobPipelineStage::Rejected);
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
        let hr_replied = items.iter().find(|item| item.job.id == "hr-replied").unwrap();
        let hr_rejected = items.iter().find(|item| item.job.id == "hr-rejected").unwrap();

        assert_eq!(self_only.communication_status, CommunicationStatus::NoReply);
        assert_eq!(hr_replied.communication_status, CommunicationStatus::Replied);
        assert_eq!(hr_rejected.communication_status, CommunicationStatus::Rejected);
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
    fn draft_followup_fallback_templates_cover_all_styles_and_interpolate_job() {
        let mut record = job("draft-1");
        record.company_name = "星辰科技".into();
        record.title = "Rust 后端工程师".into();

        let highlight = super::render_followup_fallback(&record, "highlight");
        assert!(highlight.contains("星辰科技"));
        assert!(highlight.contains("Rust 后端工程师"));
        assert!(highlight.contains("实战经验"));

        let ping = super::render_followup_fallback(&record, "gentle_ping");
        assert!(ping.contains("星辰科技"));
        assert!(ping.contains("招聘进度"));

        let confirm_no_time = super::render_followup_fallback(&record, "confirm_interview");
        assert!(confirm_no_time.contains("时间段"));

        record.interview_at = Some("明天下午 15:00".into());
        let confirm_with_time = super::render_followup_fallback(&record, "confirm_interview");
        assert!(confirm_with_time.contains("明天下午 15:00"));

        let decline = super::render_followup_fallback(&record, "polite_decline");
        assert!(decline.contains("星辰科技"));
        assert!(decline.contains("暂不继续推进"));

        let unknown = super::render_followup_fallback(&record, "unknown_style");
        assert_eq!(unknown, ping);

        let read_highlight =
            super::render_followup_fallback_for_read_state(&record, "highlight", true);
        assert!(read_highlight.contains("已查看"));
        assert!(read_highlight.contains("星辰科技"));
        assert_ne!(read_highlight, highlight);

        let read_ping =
            super::render_followup_fallback_for_read_state(&record, "gentle_ping", true);
        assert!(read_ping.contains("已查看"));
        assert_ne!(read_ping, ping);

        let hr_read_signal = crate::dao::sync_state_dao::SyncedJobSignal {
            job_id: "draft-1".into(),
            platform: "boss".into(),
            unread_count: 0,
            last_message_preview: Some("您好，附上我的简历".into()),
            last_message_at: Some(1_000),
            last_message_received: Some(false),
            hr_read: true,
            ..Default::default()
        };
        let read_ctx = super::build_followup_chat_context(&[], Some(&hr_read_signal));
        assert!(read_ctx.contains("HR 已查看我方最近消息但尚未回复"));
        assert!(read_ctx.contains("最近同步消息预览：您好，附上我的简历"));

        let unread_signal = crate::dao::sync_state_dao::SyncedJobSignal {
            hr_read: false,
            ..hr_read_signal
        };
        let unread_ctx = super::build_followup_chat_context(&[], Some(&unread_signal));
        assert!(unread_ctx.contains("对方尚未已读"));
    }

    #[test]
    fn validate_job_source_url_enforces_http_https_and_supported_platforms() {
        assert!(super::validate_job_source_url("https://www.zhipin.com/job_detail/abc.html").is_ok());
        assert!(super::validate_job_source_url("https://www.liepin.com/job/123456.shtml").is_ok());
        assert!(super::validate_job_source_url("https://we.51job.com/pc/jobdetail?jobId=1").is_ok());
        assert!(super::validate_job_source_url("javascript:alert(1)").is_err());
        assert!(super::validate_job_source_url("file:///etc/passwd").is_err());
        assert!(super::validate_job_source_url("file:///etc/hosts").is_err());
        assert!(super::validate_job_source_url("https://evil.example.com/job/1").is_err());
        assert!(super::validate_job_source_url("http://boss.zhipin.com.evil.com/job/1").is_err());
        assert!(super::validate_job_source_url("https://www.zhipin.com/job\n1").is_err());
    }

    #[test]
    fn multi_profile_resume_resolution_picks_job_profile_id_and_falls_back_to_default() {
        let mut cfg = crate::config::default_app_config();
        cfg.job_profiles[0].resume_config.resume_content = Some("默认简历：Java 架构".into());
        cfg.job_profiles[0].replay_config.background_context = Some("默认背景".into());
        cfg.resume_config = cfg.job_profiles[0].resume_config.clone();
        cfg.replay_config = cfg.job_profiles[0].replay_config.clone();

        let mut rust_profile = cfg.job_profiles[0].clone();
        rust_profile.id = "profile-rust".into();
        rust_profile.name = "Rust 方向".into();
        rust_profile.resume_config.resume_content = Some("Rust 简历：Tokio 与分布式系统".into());
        rust_profile.replay_config.background_context = Some("Rust 期望薪资 40K".into());
        cfg.job_profiles.push(rust_profile);

        // Matches job.profile_id
        let mut rust_job = job("j-rust");
        rust_job.profile_id = Some("profile-rust".into());
        let (resume, replay) = super::resolve_job_profile_configs(&rust_job, &cfg);
        assert_eq!(
            resume.resume_content.as_deref(),
            Some("Rust 简历：Tokio 与分布式系统")
        );
        assert_eq!(
            replay.background_context.as_deref(),
            Some("Rust 期望薪资 40K")
        );

        // Missing profile_id falls back to default
        let no_profile_job = job("j-default");
        let (resume, replay) = super::resolve_job_profile_configs(&no_profile_job, &cfg);
        assert_eq!(
            resume.resume_content.as_deref(),
            Some("默认简历：Java 架构")
        );
        assert_eq!(replay.background_context.as_deref(), Some("默认背景"));

        // Unknown profile_id falls back to default
        let mut unknown_job = job("j-unknown");
        unknown_job.profile_id = Some("deleted-profile".into());
        let (resume, _) = super::resolve_job_profile_configs(&unknown_job, &cfg);
        assert_eq!(
            resume.resume_content.as_deref(),
            Some("默认简历：Java 架构")
        );
    }

    #[test]
    fn cascade_delete_removes_matching_records_from_all_five_child_tables() {
        use crate::dao::model::{
            AutoReplyAction, AutoReplyLogRecord, InterviewJobAnalysis, ManualReviewReason,
            ManualReviewRecord,
        };
        use crate::dao::processed_job_dao::ProcessedJobId;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let chats = JsonStore::<ChatMessageRecord>::new(dir.path(), "chat_messages.json").unwrap();
        let analyses =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();
        let manual_reviews =
            JsonStore::<ManualReviewRecord>::new(dir.path(), "manual_review.json").unwrap();
        let auto_reply_logs =
            JsonStore::<AutoReplyLogRecord>::new(dir.path(), "auto_reply_log.json").unwrap();
        let processed_jobs =
            JsonStore::<ProcessedJobId>::new(dir.path(), "processed_job_ids.json").unwrap();

        // Populate matching ("del-1", "del-2"), unrelated ("keep-1"), and unmapped ("") records.
        for (jid, mid) in [("del-1", 1), ("del-2", 2), ("keep-1", 3), ("", 4)] {
            chats.insert(message(jid, mid, true, "hi", mid * 100)).unwrap();
        }
        for jid in ["del-1", "del-2", "keep-1"] {
            analyses
                .insert(InterviewJobAnalysis {
                    job_id: jid.into(),
                    analyzed_at: "2026-12-02 10:00:00".into(),
                    fit_summary: "ok".into(),
                    match_score: 80,
                    strengths: vec![],
                    risks: vec![],
                    skill_matrix: vec![],
                    likely_questions: vec![],
                    questions_to_ask_interviewer: vec![],
                    search_summary: String::new(),
                    search_sources: vec![],
                    chat_context: String::new(),
                    raw_response: String::new(),
                    parse_error: None,
                    prep_pack: None,
                })
                .unwrap();
            processed_jobs
                .insert(ProcessedJobId { id: jid.into() })
                .unwrap();
        }
        for (cid, jid) in [
            ("c1", "del-1"),
            ("c2", "del-2"),
            ("c3", "keep-1"),
            ("c4", ""),
        ] {
            manual_reviews
                .insert(ManualReviewRecord {
                    id: ManualReviewRecord::build_id("boss", cid),
                    platform: "boss".into(),
                    conversation_id: cid.into(),
                    job_id: jid.into(),
                    job_name: "岗位".into(),
                    company_name: "公司".into(),
                    reason: ManualReviewReason::RiskKeyword,
                    detail: "需人工".into(),
                    last_message: "hi".into(),
                    created_at: 1,
                    updated_at: 2,
                    hit_count: 1,
                })
                .unwrap();
            auto_reply_logs
                .insert(AutoReplyLogRecord {
                    id: AutoReplyLogRecord::build_id("boss", cid, 100),
                    platform: "boss".into(),
                    conversation_id: cid.into(),
                    job_id: jid.into(),
                    action: AutoReplyAction::Reply,
                    sent_at: 100,
                    chars: 12,
                })
                .unwrap();
        }

        // Delete del-1 & del-2 (plus an empty string that must NOT match unmapped records)
        super::cascade_delete_in_child_stores(
            &["del-1".into(), "del-2".into(), "".into()],
            &chats,
            &analyses,
            &manual_reviews,
            &auto_reply_logs,
            &processed_jobs,
        )
        .unwrap();

        let remaining_chats: Vec<String> = chats
            .load_all()
            .unwrap()
            .into_iter()
            .map(|r| r.job_id)
            .collect();
        assert_eq!(remaining_chats, vec!["keep-1".to_string(), "".to_string()]);

        let remaining_analyses: Vec<String> = analyses
            .load_all()
            .unwrap()
            .into_iter()
            .map(|r| r.job_id)
            .collect();
        assert_eq!(remaining_analyses, vec!["keep-1".to_string()]);

        let remaining_reviews: Vec<String> = manual_reviews
            .load_all()
            .unwrap()
            .into_iter()
            .map(|r| r.job_id)
            .collect();
        assert_eq!(remaining_reviews, vec!["keep-1".to_string(), "".to_string()]);

        let remaining_logs: Vec<String> = auto_reply_logs
            .load_all()
            .unwrap()
            .into_iter()
            .map(|r| r.job_id)
            .collect();
        assert_eq!(remaining_logs, vec!["keep-1".to_string(), "".to_string()]);

        let remaining_processed: Vec<String> = processed_jobs
            .load_all()
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(remaining_processed, vec!["keep-1".to_string()]);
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
        job51_bd.pipeline_stage = Some(super::JobPipelineStage::Rejected);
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
            vec![message("boss-bd-1", 1, true, "您好，可以发一份简历看看吗？", 1_000)],
        );

        let boss_item = items.iter().find(|i| i.job.id == "boss-bd-1").unwrap();
        assert_eq!(boss_item.canonical_company, "字节跳动");
        assert_eq!(boss_item.cross_platform_siblings.len(), 2);
        assert_eq!(boss_item.cross_platform_siblings[0].id, "51job:20001");
        assert_eq!(boss_item.cross_platform_siblings[0].platform, "51job");
        assert!(boss_item.cross_platform_siblings[0].is_rejected);
        assert_eq!(
            boss_item.cross_platform_siblings[0].stage,
            super::JobPipelineStage::Rejected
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
    fn interview_hint_extractor_parses_chinese_numeric_relative_dates_and_meeting_links() {
        let cases = [
            (
                "您好，邀请您参加 2026-12-05 14:30 的视频面试，腾讯会议 https://meeting.tencent.com/dm/abc12345。",
                "2026-12-05 14:30",
                Some("https://meeting.tencent.com/dm/abc12345"),
            ),
            (
                "您好，安排一面时间在 12月5日 下午2点半，方便吗？",
                "12月5日 14:30",
                None,
            ),
            (
                "约一下面试：12/05 15:00 飞书会议 https://vc.feishu.cn/j/987654321）",
                "12月5日 15:00",
                Some("https://vc.feishu.cn/j/987654321"),
            ),
            (
                "您好，明天下午2点半方便视频面试吗？",
                "明天 14:30",
                None,
            ),
            (
                "发您腾讯会议链接，明天下午3点准时开始",
                "明天 15:00",
                None,
            ),
            (
                "邀请你参加后天上午10:30的一轮技术面试",
                "后天 10:30",
                None,
            ),
            (
                "咱们约个面试，本周四下午2点可以吗",
                "本周四 14:00",
                None,
            ),
            (
                "安排初面：下周一 14:00 线上沟通",
                "下周一 14:00",
                None,
            ),
            (
                "https://vc.feishu.cn/j/555666777",
                "",
                Some("https://vc.feishu.cn/j/555666777"),
            ),
        ];

        for (text, expected_time, expected_link) in cases {
            let msgs = vec![message("j-1", 1, true, text, 1_000)];
            let hint = super::extract_interview_hint_from_messages(&msgs)
                .unwrap_or_else(|| panic!("expected hint for: {text}"));
            assert_eq!(hint.suggested_time, expected_time, "text: {text}");
            assert_eq!(hint.meeting_link.as_deref(), expected_link, "text: {text}");
            assert!(!hint.source_excerpt.is_empty());
        }
    }

    #[test]
    fn interview_hint_extractor_combines_adjacent_hr_messages_and_ignores_non_invites_and_unsafe_urls() {
        // 两条相邻招聘方消息分别发送时间和腾讯会议链接，应合并提取
        let combined = super::extract_interview_hint_from_messages(&[
            message("j-1", 1, true, "您好，邀请您参加明天下午2点半的一面", 1_000),
            message("j-1", 2, true, "会议链接：https://meeting.tencent.com/dm/xyz999", 2_000),
        ])
        .expect("should combine time and link from consecutive HR messages");
        assert_eq!(combined.suggested_time, "明天 14:30");
        assert_eq!(
            combined.meeting_link.as_deref(),
            Some("https://meeting.tencent.com/dm/xyz999")
        );

        // 非约面消息（即使包含时间或普通链接）返回 None
        assert!(super::extract_interview_hint_from_messages(&[message(
            "j-2",
            1,
            true,
            "您好，明天下午3点前发一份最新简历看看，官网 https://example.com",
            1_000,
        )])
        .is_none());

        // 仅自己发送的消息返回 None
        assert!(super::extract_interview_hint_from_messages(&[message(
            "j-3",
            1,
            false,
            "好的，我明天下午3点参加视频面试 https://meeting.tencent.com/dm/abc",
            1_000,
        )])
        .is_none());

        // 仅有约面话术但无具体时间与会议链接返回 None
        assert!(super::extract_interview_hint_from_messages(&[message(
            "j-4",
            1,
            true,
            "您好，方便约一下面试吗？",
            1_000,
        )])
        .is_none());

        // 最新消息为明确婉拒时返回 None
        assert!(super::extract_interview_hint_from_messages(&[
            message("j-5", 1, true, "邀请您参加明天下午3点视频面试", 1_000),
            message("j-5", 2, true, "不好意思，这个岗位已招满，暂不考虑", 2_000),
        ])
        .is_none());

        // 非 http/https 链接会被过滤，绝不回传危险 scheme
        let unsafe_url = super::extract_interview_hint_from_messages(&[message(
            "j-6",
            1,
            true,
            "邀请您参加面试 javascript:alert(1) file:///etc/passwd",
            1_000,
        )]);
        assert!(unsafe_url.is_none());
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
    fn batch_update_stage_updates_jobs_and_records_company_rejection_history() {
        use crate::dao::company_history_dao::CompanyHistoryRecord;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let history_store =
            JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap();

        let mut j1 = job("boss-r1");
        j1.company_name = "北京字节跳动科技有限公司".into();
        j1.title = "Rust 后端".into();
        let mut j2 = job("liepin:r2");
        j2.platform = "liepin".into();
        j2.company_name = "星辰科技".into();
        j2.title = "系统架构师".into();
        let j3 = job("boss-keep");

        jobs_store.insert(j1).unwrap();
        jobs_store.insert(j2).unwrap();
        jobs_store.insert(j3).unwrap();

        let updated = super::batch_update_stage_in_stores(
            &jobs_store,
            &history_store,
            &["boss-r1".into(), "liepin:r2".into(), "non-existent".into()],
            super::JobPipelineStage::Rejected,
            "2026-12-02 15:00:00",
            1_760_000_000_000,
        )
        .unwrap();
        assert_eq!(updated, 2);

        let loaded_r1 = jobs_store.get_by_id("boss-r1").unwrap().unwrap();
        assert_eq!(
            loaded_r1.pipeline_stage,
            Some(super::JobPipelineStage::Rejected)
        );
        assert_eq!(loaded_r1.updated_at, "2026-12-02 15:00:00");

        let loaded_keep = jobs_store.get_by_id("boss-keep").unwrap().unwrap();
        assert_eq!(loaded_keep.pipeline_stage, None);

        let history = history_store.load_all().unwrap();
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .any(|rec| rec.job_id == "boss-r1" && rec.rejected_at == Some(1_760_000_000_000)));
        assert!(history.iter().any(|rec| rec.job_id == "liepin:r2"
            && rec.platform == "liepin"
            && rec.rejected_at == Some(1_760_000_000_000)));
    }

    #[test]
    fn archive_stale_archives_only_old_pending_and_applied_jobs_never_replied_or_interview() {
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();

        let make = |id: &str, updated_at: &str| {
            let mut j = job(id);
            j.created_at = updated_at.into();
            j.updated_at = updated_at.into();
            j
        };

        // 1. 超过 14 天的 Pending（未回复）-> 应归档
        let stale_pending = make("stale-pending", "2026-11-10 09:00:00");
        // 2. 超过 14 天的 Applied（已发简历未回复）-> 应归档
        let mut stale_applied = make("stale-applied", "2026-11-12 09:00:00");
        stale_applied.is_send_resume = true;
        stale_applied.pipeline_stage = Some(super::JobPipelineStage::Applied);
        // 3. 仅 5 天前的 Pending -> 不应归档
        let fresh_pending = make("fresh-pending", "2026-11-28 09:00:00");
        // 4. 超过 20 天但已回复（is_reply=true）-> 绝不归档
        let mut old_replied = make("old-replied", "2026-11-01 09:00:00");
        old_replied.is_reply = true;
        // 5. 超过 20 天、is_reply=false 但有招聘方消息 -> 绝不归档
        let old_msg_replied = make("old-msg-replied", "2026-11-01 09:00:00");
        // 6. 超过 20 天且在面试阶段 -> 绝不归档
        let mut old_interview = make("old-interview", "2026-11-01 09:00:00");
        old_interview.pipeline_stage = Some(super::JobPipelineStage::InterviewScheduled);
        // 7. 超过 20 天但已填写 interview_at -> 绝不归档
        let mut old_with_time = make("old-with-time", "2026-11-01 09:00:00");
        old_with_time.interview_at = Some("2026-12-05 14:00".into());
        // 8. 已经归档或婉拒 -> 绝不重复计数或改写
        let mut already_rejected = make("already-rejected", "2026-11-01 09:00:00");
        already_rejected.pipeline_stage = Some(super::JobPipelineStage::Rejected);
        let mut already_archived = make("already-archived", "2026-11-01 09:00:00");
        already_archived.pipeline_stage = Some(super::JobPipelineStage::Archived);

        for item in [
            stale_pending,
            stale_applied,
            fresh_pending,
            old_replied,
            old_msg_replied,
            old_interview,
            old_with_time,
            already_rejected,
            already_archived,
        ] {
            jobs_store.insert(item).unwrap();
        }

        let messages = vec![message("old-msg-replied", 1, true, "可以聊聊吗", 1_000)];
        let archived_count = super::archive_stale_in_store(
            &jobs_store,
            &messages,
            &std::collections::HashMap::new(),
            Some(14),
            now,
        )
        .unwrap();
        assert_eq!(archived_count, 2);

        assert_eq!(
            jobs_store.get_by_id("stale-pending").unwrap().unwrap().pipeline_stage,
            Some(super::JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store.get_by_id("stale-applied").unwrap().unwrap().pipeline_stage,
            Some(super::JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store.get_by_id("fresh-pending").unwrap().unwrap().pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store.get_by_id("old-replied").unwrap().unwrap().pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store.get_by_id("old-msg-replied").unwrap().unwrap().pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store.get_by_id("old-interview").unwrap().unwrap().pipeline_stage,
            Some(super::JobPipelineStage::InterviewScheduled)
        );
        assert_eq!(
            jobs_store.get_by_id("old-with-time").unwrap().unwrap().pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store.get_by_id("already-rejected").unwrap().unwrap().pipeline_stage,
            Some(super::JobPipelineStage::Rejected)
        );
    }

    #[test]
    fn batch_blacklist_companies_deduplicates_normalized_entities_and_existing_entries() {
        let mut j1 = job("j1");
        j1.company_name = "北京字节跳动科技有限公司".into();
        let mut j2 = job("j2");
        j2.company_name = "字节跳动(上海)".into();
        let mut j3 = job("j3");
        j3.company_name = "某外包科技有限公司".into();
        let mut j4 = job("j4");
        j4.company_name = "  ".into();
        let mut j5 = job("j5");
        j5.company_name = "未选中公司".into();

        let mut blacklist = vec!["字节跳动".to_string()];
        let added = super::merge_companies_into_blacklist(
            &mut blacklist,
            &[j1, j2, j3, j4, j5],
            &["j1".into(), "j2".into(), "j3".into(), "j4".into()],
        );

        assert_eq!(added, 1);
        assert_eq!(
            blacklist,
            vec!["字节跳动".to_string(), "某外包科技有限公司".to_string()]
        );

        // 重复调用同一批岗位不应新增任何条目
        let added_again = super::merge_companies_into_blacklist(
            &mut blacklist,
            &[job("j-dup-1"), {
                let mut x = job("j-dup-2");
                x.company_name = "上海某外包科技集团有限公司".into();
                x
            }],
            &["j-dup-2".into()],
        );
        assert_eq!(added_again, 0);
        assert_eq!(blacklist.len(), 2);
    }

    #[test]
    fn persist_prep_pack_creates_shell_and_updates_existing_without_inflating_overview() {
        use crate::dao::model::{InterviewJobAnalysis, InterviewPrepPack, InterviewRound};
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let analyses_store =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();

        let pack = InterviewPrepPack {
            generated_at: "2026-12-02 15:30:00".into(),
            target_round: "二面".into(),
            salary_anchor: "建议锚定 42K*15 薪".into(),
            next_round_focus: vec!["分布式一致性".into()],
            interviewer_questions: vec!["团队今年重点技术债是什么？".into()],
            prior_round_feedback_used: true,
            ..Default::default()
        };

        // 1. 尚无分析记录时，自动创建壳记录承载 prep_pack
        super::persist_prep_pack_in(&analyses_store, "j-shell", &pack).unwrap();
        let shell = analyses_store.get_by_id("j-shell").unwrap().unwrap();
        assert_eq!(shell.prep_pack.as_ref(), Some(&pack));
        assert!(shell.fit_summary.is_empty());

        // 壳记录不应被计入总览已分析数
        let now = super::parse_local_datetime("2026-12-02 16:00:00").unwrap();
        let mut shell_job = job("j-shell");
        shell_job.created_at = "2026-12-02 10:00:00".into();
        shell_job.updated_at = "2026-12-02 10:00:00".into();
        let overview = super::build_job_search_overview_from(
            &[shell_job],
            &[],
            &[shell],
            &std::collections::HashMap::new(),
            7,
            80,
            now,
        );
        assert_eq!(overview.metrics.analyzed_jobs, 0);
        assert_eq!(overview.metrics.high_match_jobs, 0);

        // 2. 已有完整分析记录时，仅更新 prep_pack，完整保留原匹配分与总结
        analyses_store
            .insert(InterviewJobAnalysis {
                job_id: "j-existing".into(),
                analyzed_at: "2026-12-02 11:00:00".into(),
                fit_summary: "核心经历高度契合".into(),
                match_score: 91,
                strengths: vec!["Rust".into()],
                risks: vec![],
                skill_matrix: vec![],
                likely_questions: vec![],
                questions_to_ask_interviewer: vec![],
                search_summary: String::new(),
                search_sources: vec![],
                chat_context: String::new(),
                raw_response: "{}".into(),
                parse_error: None,
                prep_pack: None,
            })
            .unwrap();
        super::persist_prep_pack_in(&analyses_store, "j-existing", &pack).unwrap();
        let updated = analyses_store.get_by_id("j-existing").unwrap().unwrap();
        assert_eq!(updated.match_score, 91);
        assert_eq!(updated.fit_summary, "核心经历高度契合");
        assert_eq!(updated.prep_pack.as_ref(), Some(&pack));

        // 3. 验证历史轮次反馈格式化与目标轮次推断
        let mut round_job = job("j-rounds");
        round_job.interview_rounds = vec![
            InterviewRound {
                id: "r1".into(),
                round_name: "一面".into(),
                scheduled_at: Some("2026-12-01 14:00".into()),
                interviewer: Some("李工".into()),
                meeting_link: None,
                outcome: Some("passed".into()),
                notes: Some("深入追问了异步运行时与内存模型".into()),
            },
            InterviewRound {
                id: "r2".into(),
                round_name: "二面架构".into(),
                scheduled_at: Some("2026-12-03 15:00".into()),
                interviewer: None,
                meeting_link: None,
                outcome: Some("scheduled".into()),
                notes: None,
            },
        ];
        let feedback = super::format_prior_rounds_feedback(&round_job.interview_rounds);
        assert!(feedback.contains("一面"));
        assert!(feedback.contains("异步运行时与内存模型"));
        assert!(!feedback.contains("二面架构"));
        assert_eq!(super::resolve_target_round(&round_job, None), "二面架构");
        assert_eq!(
            super::resolve_target_round(&round_job, Some("HR面")),
            "HR面"
        );
    }

    #[test]
    fn job_crm_patch_serde_distinguishes_omitted_null_clear_and_value() {
        use crate::dao::company_history_dao::CompanyHistoryRecord;
        use crate::dao::model::{InterviewRound, OfferPackage};
        use crate::dao::store::JsonStore;

        // 1. Omitted fields deserialize to None (no-op); explicit null -> Some(None) (clear)
        let omitted: super::JobCrmPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.pipeline_stage, None);
        assert_eq!(omitted.interview_at, None);
        assert_eq!(omitted.notes, None);
        assert_eq!(omitted.interview_rounds, None);
        assert_eq!(omitted.offer_package, None);

        let cleared: super::JobCrmPatch = serde_json::from_str(
            r#"{
                "pipeline_stage": null,
                "interview_at": null,
                "notes": null,
                "interview_rounds": [],
                "offer_package": null
            }"#,
        )
        .unwrap();
        assert_eq!(cleared.pipeline_stage, Some(None));
        assert_eq!(cleared.interview_at, Some(None));
        assert_eq!(cleared.notes, Some(None));
        assert_eq!(cleared.interview_rounds, Some(Vec::new()));
        assert_eq!(cleared.offer_package, Some(None));

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let history_store =
            JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap();

        let mut initial = job("crm-1");
        initial.company_name = "星辰科技有限公司".into();
        initial.title = "Rust 架构师".into();
        initial.pipeline_stage = Some(super::JobPipelineStage::Offer);
        initial.interview_at = Some("2026-12-05 14:00".into());
        initial.notes = Some("HR面准备".into());
        initial.interview_rounds = vec![InterviewRound {
            id: "r1".into(),
            round_name: "一面".into(),
            ..Default::default()
        }];
        initial.offer_package = Some(OfferPackage {
            base_monthly_k: Some(45.0),
            months: Some(15.0),
            ..Default::default()
        });
        jobs_store.insert(initial).unwrap();

        // Empty patch leaves every CRM field untouched
        let unchanged = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "crm-1",
            omitted,
            "2026-12-02 16:00:00",
            1_760_000_000_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(unchanged.pipeline_stage, Some(super::JobPipelineStage::Offer));
        assert_eq!(unchanged.interview_at.as_deref(), Some("2026-12-05 14:00"));
        assert_eq!(unchanged.notes.as_deref(), Some("HR面准备"));
        assert_eq!(unchanged.interview_rounds.len(), 1);
        assert!(unchanged.offer_package.is_some());

        // Explicit null + [] clears every CRM field
        let after_clear = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "crm-1",
            cleared,
            "2026-12-02 16:01:00",
            1_760_000_010_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(after_clear.pipeline_stage, None);
        assert_eq!(after_clear.interview_at, None);
        assert_eq!(after_clear.notes, None);
        assert!(after_clear.interview_rounds.is_empty());
        assert_eq!(after_clear.offer_package, None);

        // Blank string clears interview_at & notes; Rejected triggers company_history::mark_rejected_in
        let reject_and_blank: super::JobCrmPatch = serde_json::from_str(
            r#"{
                "pipeline_stage": "rejected",
                "interview_at": "   ",
                "notes": ""
            }"#,
        )
        .unwrap();
        let after_reject = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "crm-1",
            reject_and_blank,
            "2026-12-02 16:02:00",
            1_760_000_020_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            after_reject.pipeline_stage,
            Some(super::JobPipelineStage::Rejected)
        );
        assert_eq!(after_reject.interview_at, None);
        assert_eq!(after_reject.notes, None);
        let history = history_store.load_all().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].job_id, "crm-1");
        assert_eq!(history[0].rejected_at, Some(1_760_000_020_000));
    }

    #[test]
    fn crm_patch_and_job_update_normalize_relative_chinese_dates_without_altering_explicit_or_freeform() {
        use crate::dao::company_history_dao::CompanyHistoryRecord;
        use crate::dao::model::InterviewRound;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let history_store =
            JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap();
        jobs_store.insert(job("crm-rel-1")).unwrap();

        let patch: super::JobCrmPatch = serde_json::from_str(
            r#"{
                "interview_at": "明天 10:00",
                "interview_rounds": [
                    { "id": "r1", "round_name": "一面", "scheduled_at": "今天下午3点" },
                    { "id": "r2", "round_name": "二面", "scheduled_at": "后天 14:30" },
                    { "id": "r3", "round_name": "三面", "scheduled_at": "2026-12-10 16:00" },
                    { "id": "r4", "round_name": "终面", "scheduled_at": "待 HR 确认时间" }
                ]
            }"#,
        )
        .unwrap();

        let saved = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "crm-rel-1",
            patch,
            "2026-12-02 11:00:00",
            1_760_000_000_000,
        )
        .unwrap()
        .unwrap();

        assert_eq!(saved.interview_at.as_deref(), Some("2026-12-03 10:00"));
        assert_eq!(saved.interview_rounds[0].scheduled_at.as_deref(), Some("2026-12-02 15:00"));
        assert_eq!(saved.interview_rounds[1].scheduled_at.as_deref(), Some("2026-12-04 14:30"));
        assert_eq!(saved.interview_rounds[2].scheduled_at.as_deref(), Some("2026-12-10 16:00"));
        assert_eq!(saved.interview_rounds[3].scheduled_at.as_deref(), Some("待 HR 确认时间"));

        // Direct job_update normalization helper covers both interview_at and rounds
        let mut raw_job = job("crm-rel-2");
        raw_job.interview_at = Some("大后天上午九点".into());
        raw_job.interview_rounds = vec![
            InterviewRound {
                id: "u1".into(),
                round_name: "一面".into(),
                scheduled_at: Some("明天下午2点半".into()),
                ..Default::default()
            },
            InterviewRound {
                id: "u2".into(),
                round_name: "二面".into(),
                scheduled_at: Some("今天下午".into()),
                ..Default::default()
            },
        ];
        let now = super::parse_local_datetime("2026-12-02 11:00:00").unwrap();
        super::normalize_job_relative_interview_times(&mut raw_job, now);
        assert_eq!(raw_job.interview_at.as_deref(), Some("2026-12-05 09:00"));
        assert_eq!(raw_job.interview_rounds[0].scheduled_at.as_deref(), Some("2026-12-03 14:30"));
        assert_eq!(raw_job.interview_rounds[1].scheduled_at.as_deref(), Some("今天下午"));
    }

    #[test]
    fn concurrent_crm_patch_and_rpa_patch_do_not_clobber_each_other() {
        use crate::dao::company_history_dao::CompanyHistoryRecord;
        use crate::dao::model::InterviewRound;
        use crate::dao::store::JsonStore;
        use std::sync::{Arc, Barrier};
        use std::thread;

        // T2-CF24-01 & T4-10: 50 rounds of Barrier(3) concurrent apply_crm_patch_in vs patch_by_id_in
        for round in 0..50usize {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap());
            let history_store = Arc::new(
                JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap(),
            );

            let mut seed = job("boss:race-1");
            seed.is_reply = false;
            seed.is_send_resume = false;
            seed.resume_sent_at = None;
            seed.resume_delivery_pending = true;
            seed.pipeline_stage = None;
            store.insert(seed).unwrap();

            let barrier = Arc::new(Barrier::new(3));

            let store_crm = Arc::clone(&store);
            let history_crm = Arc::clone(&history_store);
            let barrier_crm = Arc::clone(&barrier);
            let crm_handle = thread::spawn(move || {
                let mut patch: super::JobCrmPatch = serde_json::from_str(
                    r#"{
                        "pipeline_stage": "interview_scheduled",
                        "interview_at": "2026-12-10 14:30",
                        "notes": "二面准备",
                        "offer_package": { "base_monthly_k": 38.0, "months": 15.0 }
                    }"#,
                )
                .unwrap();
                patch.interview_rounds = Some(vec![InterviewRound {
                    id: "round-1".into(),
                    round_name: "一面".into(),
                    scheduled_at: Some("2026-12-10 14:30".into()),
                    outcome: Some("scheduled".into()),
                    ..Default::default()
                }]);
                barrier_crm.wait();
                super::apply_crm_patch_in(
                    &store_crm,
                    &history_crm,
                    "boss:race-1",
                    patch,
                    "2026-12-02 16:10:00",
                    1_760_000_000_000,
                )
                .unwrap();
            });

            let store_rpa = Arc::clone(&store);
            let barrier_rpa = Arc::clone(&barrier);
            let rpa_handle = thread::spawn(move || {
                barrier_rpa.wait();
                job_detail_dao::patch_by_id_in(&store_rpa, "boss:race-1", |j| {
                    j.is_reply = true;
                    j.is_send_resume = true;
                    j.resume_sent_at = Some("2026-12-02 10:00:00".into());
                    j.resume_delivery_pending = false;
                    true
                })
                .unwrap();
            });

            barrier.wait();
            crm_handle.join().unwrap();
            rpa_handle.join().unwrap();

            let saved = store.get_by_id("boss:race-1").unwrap().unwrap();
            assert!(saved.is_reply, "round {round}: is_reply lost");
            assert!(saved.is_send_resume, "round {round}: is_send_resume lost");
            assert_eq!(
                saved.resume_sent_at.as_deref(),
                Some("2026-12-02 10:00:00"),
                "round {round}: resume_sent_at lost"
            );
            assert!(
                !saved.resume_delivery_pending,
                "round {round}: resume_delivery_pending clobbered"
            );
            assert_eq!(
                saved.pipeline_stage,
                Some(super::JobPipelineStage::InterviewScheduled),
                "round {round}: pipeline_stage lost"
            );
            assert_eq!(
                saved.interview_at.as_deref(),
                Some("2026-12-10 14:30"),
                "round {round}: interview_at lost"
            );
            assert_eq!(
                saved.notes.as_deref(),
                Some("二面准备"),
                "round {round}: notes lost"
            );
            assert_eq!(
                saved.interview_rounds.len(),
                1,
                "round {round}: interview_rounds lost"
            );
            assert_eq!(
                saved.interview_rounds[0].round_name,
                "一面",
                "round {round}: interview_rounds[0].round_name lost"
            );
            assert_eq!(
                saved.offer_package.as_ref().and_then(|o| o.base_monthly_k),
                Some(38.0),
                "round {round}: offer_package lost"
            );
        }
    }

    #[test]
    fn finalize_followup_result_reports_llm_vs_template_accurately() {
        let fallback = "模板兜底内容".to_string();

        let from_llm = super::finalize_followup_result(
            fallback.clone(),
            Some("  您好，关于贵司 Rust 岗位，想确认一下后续安排。  "),
        );
        assert_eq!(
            from_llm,
            super::DraftFollowUpResult {
                text: "您好，关于贵司 Rust 岗位，想确认一下后续安排。".to_string(),
                used_llm: true,
                source: "llm".to_string(),
            }
        );
        let json = serde_json::to_value(&from_llm).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "text": "您好，关于贵司 Rust 岗位，想确认一下后续安排。",
                "used_llm": true,
                "source": "llm",
            })
        );

        for invalid in [
            None,
            Some(""),
            Some("   \n "),
            Some("抱歉，我无法提供该回复。"),
            Some("您好，我在[公司名]看到您的岗位"),
        ] {
            let res = super::finalize_followup_result(fallback.clone(), invalid);
            assert_eq!(
                res,
                super::DraftFollowUpResult {
                    text: fallback.clone(),
                    used_llm: false,
                    source: "template".to_string(),
                },
                "invalid output should fall back to template: {invalid:?}"
            );
        }
    }

    #[test]
    fn draft_followup_with_config_returns_template_when_llm_inactive_or_missing() {
        let mut record = job("draft-res-1");
        record.company_name = "星辰科技".into();
        record.title = "Rust 工程师".into();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let missing_cfg =
            rt.block_on(super::draft_followup_with_config(&record, "highlight", None));
        assert!(!missing_cfg.used_llm);
        assert_eq!(missing_cfg.source, "template");
        assert!(missing_cfg.text.contains("星辰科技"));
        assert!(missing_cfg.text.contains("Rust 工程师"));

        let mut inactive_cfg = crate::config::default_app_config();
        inactive_cfg.llm_enabled = Some(false);
        let inactive = rt.block_on(super::draft_followup_with_config(
            &record,
            "gentle_ping",
            Some(&inactive_cfg),
        ));
        assert!(!inactive.used_llm);
        assert_eq!(inactive.source, "template");
        assert!(inactive.text.contains("星辰科技"));
        assert!(inactive.text.contains("招聘进度"));
    }

    #[test]
    fn blacklist_merge_skips_empty_and_preserves_short_region_bank_names() {
        // T2-CF11-03
        let mut j_empty = job("j-empty");
        j_empty.company_name = "".into();
        let mut j_bank = job("j-bank");
        j_bank.company_name = "北京银行".into();
        let mut j_branch = job("j-branch");
        j_branch.company_name = "字节跳动（北京）".into();

        let mut blacklist = Vec::new();
        let added = super::merge_companies_into_blacklist(
            &mut blacklist,
            &[j_empty, j_bank, j_branch],
            &["j-empty".into(), "j-bank".into(), "j-branch".into()],
        );
        assert_eq!(added, 2);
        assert_eq!(blacklist, vec!["北京银行", "字节跳动（北京）"]);

        // Adding another branch of 字节跳动 deduplicates to 0
        let mut j_branch_sh = job("j-branch-sh");
        j_branch_sh.company_name = "北京字节跳动科技有限公司".into();
        assert_eq!(
            super::merge_companies_into_blacklist(
                &mut blacklist,
                &[j_branch_sh],
                &["j-branch-sh".into()]
            ),
            0
        );
    }

    #[test]
    fn cascade_delete_and_batch_stage_handle_duplicates_empty_and_missing_ids() {
        use crate::dao::company_history_dao::CompanyHistoryRecord;
        use crate::dao::model::{
            AutoReplyAction, AutoReplyLogRecord, InterviewJobAnalysis, ManualReviewReason,
            ManualReviewRecord,
        };
        use crate::dao::processed_job_dao::ProcessedJobId;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let history_store =
            JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap();
        let chats = JsonStore::<ChatMessageRecord>::new(dir.path(), "chat_messages.json").unwrap();
        let analyses =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();
        let manual_reviews =
            JsonStore::<ManualReviewRecord>::new(dir.path(), "manual_review.json").unwrap();
        let auto_reply_logs =
            JsonStore::<AutoReplyLogRecord>::new(dir.path(), "auto_reply_log.json").unwrap();
        let processed_jobs =
            JsonStore::<ProcessedJobId>::new(dir.path(), "processed_job_ids.json").unwrap();

        jobs_store.insert(job("j1")).unwrap();
        jobs_store.insert(job("j2")).unwrap();
        jobs_store.insert(job("j3")).unwrap();

        // T2-CF11-02: empty and nonexistent job_ids return Ok(0) with zero mutations
        assert_eq!(
            super::batch_update_stage_in_stores(
                &jobs_store,
                &history_store,
                &[],
                super::JobPipelineStage::Rejected,
                "2026-12-02 12:00:00",
                1_760_000_000_000,
            )
            .unwrap(),
            0
        );
        assert_eq!(
            super::batch_update_stage_in_stores(
                &jobs_store,
                &history_store,
                &["nonexistent".into()],
                super::JobPipelineStage::Rejected,
                "2026-12-02 12:00:00",
                1_760_000_000_000,
            )
            .unwrap(),
            0
        );
        assert!(history_store.load_all().unwrap().is_empty());

        // T2-CF11-05: duplicate IDs ["j1", "j1", "j2"] remove each once in child stores
        for jid in ["j1", "j2", "j3"] {
            chats.insert(message(jid, 1, true, "hi", 10)).unwrap();
            analyses
                .insert(InterviewJobAnalysis {
                    job_id: jid.into(),
                    analyzed_at: "2026-12-02 10:00:00".into(),
                    fit_summary: "ok".into(),
                    match_score: 80,
                    strengths: vec![],
                    risks: vec![],
                    skill_matrix: vec![],
                    likely_questions: vec![],
                    questions_to_ask_interviewer: vec![],
                    search_summary: String::new(),
                    search_sources: vec![],
                    chat_context: String::new(),
                    raw_response: String::new(),
                    parse_error: None,
                    prep_pack: None,
                })
                .unwrap();
            manual_reviews
                .insert(ManualReviewRecord {
                    id: ManualReviewRecord::build_id("boss", jid),
                    platform: "boss".into(),
                    conversation_id: jid.into(),
                    job_id: jid.into(),
                    job_name: "岗位".into(),
                    company_name: "公司".into(),
                    reason: ManualReviewReason::RiskKeyword,
                    detail: "需人工".into(),
                    last_message: "hi".into(),
                    created_at: 1,
                    updated_at: 2,
                    hit_count: 1,
                })
                .unwrap();
            auto_reply_logs
                .insert(AutoReplyLogRecord {
                    id: AutoReplyLogRecord::build_id("boss", jid, 100),
                    platform: "boss".into(),
                    conversation_id: jid.into(),
                    job_id: jid.into(),
                    action: AutoReplyAction::Reply,
                    sent_at: 100,
                    chars: 5,
                })
                .unwrap();
            processed_jobs
                .insert(ProcessedJobId { id: jid.into() })
                .unwrap();
        }
        let dup_ids = vec!["j1".to_string(), "j1".to_string(), "j2".to_string()];
        super::cascade_delete_in_child_stores(
            &dup_ids,
            &chats,
            &analyses,
            &manual_reviews,
            &auto_reply_logs,
            &processed_jobs,
        )
        .unwrap();
        assert_eq!(chats.load_all().unwrap().len(), 1);
        assert_eq!(analyses.load_all().unwrap().len(), 1);
        assert_eq!(manual_reviews.load_all().unwrap().len(), 1);
        assert_eq!(auto_reply_logs.load_all().unwrap().len(), 1);
        assert_eq!(processed_jobs.load_all().unwrap().len(), 1);
    }

    #[test]
    fn archive_stale_protects_interview_rounds_and_clamps_stale_days() {
        use crate::dao::model::InterviewRound;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();

        // T1-CF11-05: job with non-empty interview_rounds must NOT be archived even if stale
        let mut with_rounds = job("stale-with-rounds");
        with_rounds.created_at = "2026-11-01 09:00:00".into();
        with_rounds.updated_at = "2026-11-01 09:00:00".into();
        with_rounds.interview_rounds = vec![InterviewRound {
            id: "r1".into(),
            round_name: "一面".into(),
            outcome: Some("scheduled".into()),
            ..Default::default()
        }];

        // Created today (2h ago) -> protected when stale_days = Some(0) (clamped to 1 day)
        let mut today_job = job("today-job");
        today_job.created_at = "2026-12-02 13:00:00".into();
        today_job.updated_at = "2026-12-02 13:00:00".into();

        // Created 2 days ago -> archived when stale_days = Some(0) (clamped to 1 day)
        let mut two_days_ago = job("two-days-ago");
        two_days_ago.created_at = "2026-11-30 10:00:00".into();
        two_days_ago.updated_at = "2026-11-30 10:00:00".into();

        // Created 400 days ago -> archived even when stale_days = Some(9999) (clamped to 365 days)
        let mut very_old = job("very-old-400d");
        very_old.created_at = "2025-10-20 10:00:00".into();
        very_old.updated_at = "2025-10-20 10:00:00".into();

        jobs_store.insert(with_rounds).unwrap();
        jobs_store.insert(today_job).unwrap();
        jobs_store.insert(two_days_ago).unwrap();
        jobs_store.insert(very_old).unwrap();

        // T2-CF11-01: Some(9999) clamps to 365 days -> archives only very-old-400d
        let archived_max = super::archive_stale_in_store(
            &jobs_store,
            &[],
            &std::collections::HashMap::new(),
            Some(9999),
            now,
        )
        .unwrap();
        assert_eq!(archived_max, 1);
        assert_eq!(
            jobs_store.get_by_id("very-old-400d").unwrap().unwrap().pipeline_stage,
            Some(super::JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store.get_by_id("two-days-ago").unwrap().unwrap().pipeline_stage,
            None
        );

        // Some(0) clamps to 1 day -> archives two-days-ago while protecting today-job and stale-with-rounds
        let archived_min = super::archive_stale_in_store(
            &jobs_store,
            &[],
            &std::collections::HashMap::new(),
            Some(0),
            now,
        )
        .unwrap();
        assert_eq!(archived_min, 1);
        assert_eq!(
            jobs_store.get_by_id("two-days-ago").unwrap().unwrap().pipeline_stage,
            Some(super::JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store.get_by_id("today-job").unwrap().unwrap().pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store.get_by_id("stale-with-rounds").unwrap().unwrap().pipeline_stage,
            None
        );
    }

    #[tokio::test]
    async fn run_batch_analysis_with_aggregates_partial_failures_and_preserves_success() {
        // T2-CF11-04
        use crate::dao::model::InterviewJobAnalysis;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let analyses_store =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();

        for id in ["j-ok", "j-timeout", "j-unconfigured"] {
            jobs_store.insert(job(id)).unwrap();
        }

        let res = super::run_batch_analysis_with(
            vec![
                "j-ok".to_string(),
                "j-timeout".to_string(),
                "j-unconfigured".to_string(),
            ],
            true,
            |id| jobs_store.get_by_id(id),
            |id| analyses_store.get_by_id(id),
            |candidate| {
                let analyses = &analyses_store;
                async move {
                    match candidate.id.as_str() {
                        "j-ok" => {
                            let saved = crate::dao::analysis_dao::upsert_analysis_in(
                                analyses,
                                InterviewJobAnalysis {
                                    job_id: candidate.id,
                                    analyzed_at: "2026-12-02 15:00:00".into(),
                                    fit_summary: "核心经验高度匹配".into(),
                                    match_score: 90,
                                    strengths: vec!["Rust".into()],
                                    risks: vec![],
                                    skill_matrix: vec![],
                                    likely_questions: vec![],
                                    questions_to_ask_interviewer: vec![],
                                    search_summary: String::new(),
                                    search_sources: vec![],
                                    chat_context: String::new(),
                                    raw_response: "{}".into(),
                                    parse_error: None,
                                    prep_pack: None,
                                },
                            )?;
                            Ok(saved)
                        }
                        "j-timeout" => anyhow::bail!("请求超时"),
                        _ => anyhow::bail!("请先配置大模型服务"),
                    }
                }
            },
        )
        .await;

        assert_eq!(res.analyzed, 1);
        assert_eq!(res.skipped, 0);
        assert_eq!(res.failed, 2);
        assert_eq!(res.failures.len(), 2);
        assert!(res.failures[0].contains("请求超时"));
        assert!(res.failures[1].contains("请先配置大模型服务"));
        let persisted = analyses_store.get_by_id("j-ok").unwrap().unwrap();
        assert_eq!(persisted.match_score, 90);
        assert!(analyses_store.get_by_id("j-timeout").unwrap().is_none());
    }

    #[tokio::test]
    async fn batch_analysis_runs_with_bounded_concurrency_dedups_in_flight_emits_progress_and_stops_on_budget() {
        use crate::dao::model::InterviewJobAnalysis;
        use crate::dao::store::JsonStore;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Mutex,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let analyses_store =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();

        let ids: Vec<String> = (1..=6).map(|i| format!("batch-conc-{i}")).collect();
        for id in &ids {
            jobs_store.insert(job(id)).unwrap();
        }

        // 1. 受控低并发（上限 3）+ 在途去重 + 实时进度回调
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let progress_events = Mutex::new(Vec::new());
        let held_guard = crate::auto_analysis::try_acquire_in_flight("batch-conc-2")
            .expect("提前占用 batch-conc-2 模拟后台 auto_analysis 在途");

        let res = super::run_batch_analysis_with_progress(
            ids.clone(),
            true,
            3,
            |id| jobs_store.get_by_id(id),
            |id| analyses_store.get_by_id(id),
            |candidate| {
                let active = &active;
                let peak = &peak;
                async move {
                    let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now_active, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(45)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(InterviewJobAnalysis {
                        job_id: candidate.id,
                        analyzed_at: "2026-12-03 10:00:00".into(),
                        fit_summary: "匹配".into(),
                        match_score: 85,
                        strengths: vec![],
                        risks: vec![],
                        skill_matrix: vec![],
                        likely_questions: vec![],
                        questions_to_ask_interviewer: vec![],
                        search_summary: String::new(),
                        search_sources: vec![],
                        chat_context: String::new(),
                        raw_response: "{}".into(),
                        parse_error: None,
                        prep_pack: None,
                    })
                }
            },
            |progress| {
                progress_events.lock().unwrap().push(progress);
            },
        )
        .await;
        drop(held_guard);

        assert_eq!(res.analyzed, 5);
        assert_eq!(res.skipped, 1, "在途岗位 batch-conc-2 必须被跳过");
        assert_eq!(res.failed, 0);
        assert!(
            peak.load(Ordering::SeqCst) >= 2 && peak.load(Ordering::SeqCst) <= 3,
            "并发度应被限制在 [2, 3]，实际峰值：{}",
            peak.load(Ordering::SeqCst)
        );
        let events = progress_events.into_inner().unwrap();
        assert_eq!(events.len(), 6);
        assert_eq!(events.last().unwrap().completed, 6);
        assert_eq!(events.last().unwrap().total, 6);
        assert!(!events.last().unwrap().budget_exceeded);

        // 2. 遇每日预算超限错误时立即熔断剩余队列，不再调用后续岗位
        let invoked = AtomicUsize::new(0);
        let budget_events = Mutex::new(Vec::new());
        let budget_ids: Vec<String> = (1..=5).map(|i| format!("batch-budget-{i}")).collect();
        for id in &budget_ids {
            jobs_store.insert(job(id)).unwrap();
        }
        let budget_res = super::run_batch_analysis_with_progress(
            budget_ids,
            true,
            1,
            |id| jobs_store.get_by_id(id),
            |id| analyses_store.get_by_id(id),
            |_candidate| {
                let invoked = &invoked;
                async move {
                    invoked.fetch_add(1, Ordering::SeqCst);
                    anyhow::bail!(
                        "生成分析失败: 今日 AI 费用（¥5.10）已达每日预算上限（¥5.00），已暂停调用大模型"
                    )
                }
            },
            |progress| {
                budget_events.lock().unwrap().push(progress);
            },
        )
        .await;

        assert_eq!(
            invoked.load(Ordering::SeqCst),
            1,
            "命中每日预算上限后必须立即熔断剩余队列"
        );
        assert_eq!(budget_res.failed, 1);
        assert_eq!(budget_res.skipped, 4);
        assert_eq!(budget_res.analyzed, 0);
        assert!(budget_events
            .into_inner()
            .unwrap()
            .last()
            .unwrap()
            .budget_exceeded);
    }

    #[test]
    fn resolve_target_round_and_feedback_handle_jd_only_passed_round_and_missing_job() {
        // T2-CF15-03: JD-only job (0 rounds) -> "一面" & empty prior feedback
        let jd_only = job("j-jd-only");
        assert_eq!(super::resolve_target_round(&jd_only, None), "一面");
        assert!(super::format_prior_rounds_feedback(&jd_only.interview_rounds).is_empty());

        // T1-CF15-02: R1 passed with notes -> "二面" & formatted feedback
        let mut after_r1 = job("j-after-r1");
        after_r1.interview_rounds = vec![crate::dao::model::InterviewRound {
            id: "r1".into(),
            round_name: "一面".into(),
            outcome: Some("passed".into()),
            notes: Some("Redis持久化追问".into()),
            ..Default::default()
        }];
        assert_eq!(super::resolve_target_round(&after_r1, None), "二面");
        let feedback = super::format_prior_rounds_feedback(&after_r1.interview_rounds);
        assert!(feedback.contains("Redis持久化追问"));

        // T2-CF15-02: missing job lookup returns Ok(None) cleanly without corrupting store
        let dir = tempfile::tempdir().unwrap();
        let jobs_store =
            crate::dao::store::JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        assert!(jobs_store.get_by_id("missing:404").unwrap().is_none());
    }

    #[test]
    fn normalize_job_tags_strips_hash_dedups_truncates_utf8_and_caps_at_twelve() {
        let long_cjk = "一二三四五六七八九十一二三四五六七八九十超长尾巴";
        let raw: Vec<String> = vec![
            "  #Rust  ".into(),
            "rust".into(),
            "###高薪".into(),
            "  ".into(),
            "###".into(),
            long_cjk.into(),
            "一二三四五六七八九十一二三四五六七八九十重复前缀".into(),
            "tag-4".into(),
            "tag-5".into(),
            "tag-6".into(),
            "tag-7".into(),
            "tag-8".into(),
            "tag-9".into(),
            "tag-10".into(),
            "tag-11".into(),
            "tag-12".into(),
            "tag-13".into(),
            "tag-14".into(),
        ];

        let normalized = super::normalize_job_tags(&raw);
        assert_eq!(normalized.len(), 12);
        assert_eq!(normalized[0], "Rust");
        assert_eq!(normalized[1], "高薪");
        assert_eq!(normalized[2].chars().count(), 20);
        assert_eq!(normalized[2], "一二三四五六七八九十一二三四五六七八九十");
        assert_eq!(normalized[3], "tag-4");
        assert_eq!(normalized[11], "tag-12");
    }

    #[test]
    fn crm_patch_and_batch_update_tags_normalize_dedup_remove_and_count_only_modified_jobs() {
        use crate::dao::company_history_dao::CompanyHistoryRecord;
        use crate::dao::store::JsonStore;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let history_store =
            JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap();

        let mut j1 = job("tag-1");
        j1.tags = vec!["Rust".into(), "内推".into()];
        let mut j2 = job("tag-2");
        j2.tags = vec!["高薪".into()];
        let j3 = job("tag-3");

        jobs_store.insert(j1).unwrap();
        jobs_store.insert(j2).unwrap();
        jobs_store.insert(j3).unwrap();

        // CRM patch: omitted tags keeps existing; explicit tags normalizes; [] clears
        let omitted: super::JobCrmPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.tags, None);
        let unchanged = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "tag-1",
            omitted,
            "2026-12-03 10:00:00",
            1_760_000_000_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(unchanged.tags, vec!["Rust", "内推"]);

        let patch_set: super::JobCrmPatch =
            serde_json::from_str(r#"{"tags":[" #核心组 ","CORE","core",""]}"#).unwrap();
        let updated = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "tag-3",
            patch_set,
            "2026-12-03 10:01:00",
            1_760_000_001_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(updated.tags, vec!["核心组", "CORE"]);

        // Batch add + case-insensitive remove with duplicate & padded IDs
        let modified = super::batch_update_tags_in_store(
            &jobs_store,
            &[
                " tag-1 ".into(),
                "tag-1".into(),
                "tag-2".into(),
                "missing".into(),
            ],
            Some(&["#高薪".into(), "优选".into()]),
            Some(&["rust".into()]),
            "2026-12-03 10:02:00",
        )
        .unwrap();
        assert_eq!(modified, 2);
        assert_eq!(
            jobs_store.get_by_id("tag-1").unwrap().unwrap().tags,
            vec!["内推", "高薪", "优选"]
        );
        assert_eq!(
            jobs_store.get_by_id("tag-2").unwrap().unwrap().tags,
            vec!["高薪", "优选"]
        );
        // Untouched job keeps its tags
        assert_eq!(
            jobs_store.get_by_id("tag-3").unwrap().unwrap().tags,
            vec!["核心组", "CORE"]
        );

        // Re-running identical add/remove is a no-op -> modified == 0
        let noop = super::batch_update_tags_in_store(
            &jobs_store,
            &["tag-1".into(), "tag-2".into()],
            Some(&["高薪".into()]),
            Some(&["不存在".into()]),
            "2026-12-03 10:03:00",
        )
        .unwrap();
        assert_eq!(noop, 0);

        // Clear tags via CRM patch []
        let patch_clear: super::JobCrmPatch = serde_json::from_str(r#"{"tags":[]}"#).unwrap();
        let cleared = super::apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "tag-3",
            patch_clear,
            "2026-12-03 10:04:00",
            1_760_000_004_000,
        )
        .unwrap()
        .unwrap();
        assert!(cleared.tags.is_empty());
    }

    #[tokio::test]
    async fn offer_advisor_validates_inputs_formats_offers_and_checks_llm_configuration() {
        use crate::dao::model::{InterviewJobAnalysis, OfferPackage};

        let mut offer_a = job("offer-a");
        offer_a.company_name = "星辰科技".into();
        offer_a.title = "Rust 架构师".into();
        offer_a.salary = "40-50K".into();
        offer_a.location = Some("上海".into());
        offer_a.tags = vec!["核心组".into(), "内推".into()];
        offer_a.notes = Some("团队技术氛围极好".into());
        offer_a.offer_package = Some(OfferPackage {
            base_monthly_k: Some(45.0),
            months: Some(15.0),
            bonus_note: Some("绩效 2-3 个月".into()),
            equity_note: Some("RSU 15万/4年".into()),
            sign_on_note: Some("5万".into()),
            commute_note: Some("地铁25分钟".into()),
            deadline: Some("2026-12-10".into()),
        });

        let mut offer_b = job("offer-b");
        offer_b.company_name = "极光云".into();
        offer_b.title = "分布式研发专家".into();
        offer_b.offer_package = Some(OfferPackage {
            base_monthly_k: Some(42.0),
            months: Some(16.0),
            deadline: Some("2026-12-12".into()),
            ..Default::default()
        });

        let analyses = vec![InterviewJobAnalysis {
            job_id: "offer-a".into(),
            analyzed_at: "2026-12-03 10:00:00".into(),
            fit_summary: "核心架构方向高度匹配".into(),
            match_score: 92,
            strengths: vec!["Rust 经验扎实".into()],
            risks: vec!["跨地域协作较多".into()],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".into(),
            parse_error: None,
            prep_pack: None,
        }];

        let jobs = vec![offer_a, offer_b];

        // Context builder formats offer package, match score, tags, notes, and selects target
        let (summary, target_company, target_job) = super::build_offer_advisor_context(
            &jobs,
            &analyses,
            &["offer-a".into(), "offer-b".into()],
            Some("offer-b"),
        )
        .unwrap();
        assert_eq!(target_job.id, "offer-b");
        assert!(target_company.contains("极光云"));
        assert!(summary.contains("45.0K*15.0薪(约67.5万/年)"));
        assert!(summary.contains("92 分"));
        assert!(summary.contains("核心组 / 内推"));
        assert!(summary.contains("团队技术氛围极好"));
        assert!(summary.contains("42.0K*16.0薪(约67.2万/年)"));

        // Empty or missing job_ids fail with validation error
        let default_cfg = crate::config::default_app_config();
        let empty_err = super::generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &[],
            None,
            &default_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(empty_err.code, crate::error::AppErrorCode::Validation);

        let missing_err = super::generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &["missing-id".into()],
            None,
            &default_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, crate::error::AppErrorCode::Validation);

        // Unconfigured LLM returns configuration error
        let unconfigured_err = super::generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &["offer-a".into()],
            None,
            &default_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(
            unconfigured_err.code,
            crate::error::AppErrorCode::Configuration
        );
        assert!(unconfigured_err.message.contains("配置大模型"));

        // Disabled LLM returns disabled configuration error
        let mut disabled_cfg = crate::config::default_app_config();
        disabled_cfg.llm_enabled = Some(false);
        disabled_cfg.llm_config = Some(crate::config::LlmConfig {
            provider: crate::config::LlmProviderPreset::OpenAi,
            base_url: "https://api.example.com/v1".into(),
            model: "gpt-4o-mini".into(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        let disabled_err = super::generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &["offer-a".into()],
            None,
            &disabled_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(disabled_err.code, crate::error::AppErrorCode::Configuration);
        assert!(disabled_err.message.contains("已停用"));
    }

    #[test]
    fn classify_message_signal_matches_rejection_and_interview_with_single_pass() {
        assert_eq!(
            super::classify_message_signal("抱歉，暂时 不太合适 这次岗位"),
            super::MessageSignalKind::Rejection
        );
        // 拒信优先于约面关键词
        assert_eq!(
            super::classify_message_signal("很遗憾本次面试不通过，暂不考虑"),
            super::MessageSignalKind::Rejection
        );
        assert_eq!(
            super::classify_message_signal("您好，邀请你参加一面，腾讯会议时间发你"),
            super::MessageSignalKind::InterviewInvite
        );
        assert_eq!(
            super::classify_message_signal("收到简历了，我看一下"),
            super::MessageSignalKind::Neutral
        );
    }

    #[test]
    fn truncate_chat_context_tail_keeps_recent_utf8_chars_safely() {
        assert_eq!(super::truncate_chat_context_tail("短消息", 10), "短消息");
        assert_eq!(
            super::truncate_chat_context_tail("一二三四五六七八", 3),
            "六七八"
        );
        assert_eq!(
            super::truncate_chat_context_tail("abc中文xyz", 5),
            "中文xyz"
        );
        assert_eq!(super::truncate_chat_context_tail("abc", 0), "");
    }

    #[test]
    fn build_persisted_analysis_clears_raw_response_on_success_and_truncates_chat_context() {
        let output = crate::agent::tasks::JobAnalysisOutput {
            fit_summary: "高度匹配".into(),
            match_score: 88,
            strengths: vec!["Rust".into()],
            risks: vec![],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
        };
        let long_chat = format!(
            "{}尾部关键沟通",
            "甲".repeat(super::PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS + 200)
        );

        let ok_record = super::build_persisted_analysis(
            "job-ok".into(),
            "2026-12-16 18:00:00".into(),
            output.clone(),
            &long_chat,
            "{\"huge\":\"raw\"}".into(),
            None,
        );
        assert!(ok_record.raw_response.is_empty());
        assert_eq!(
            ok_record.chat_context.chars().count(),
            super::PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS
        );
        assert!(ok_record.chat_context.ends_with("尾部关键沟通"));

        let err_record = super::build_persisted_analysis(
            "job-err".into(),
            "2026-12-16 18:00:00".into(),
            output,
            &long_chat,
            "raw-for-debug".into(),
            Some("json parse failed".into()),
        );
        assert_eq!(err_record.raw_response, "raw-for-debug");
        assert_eq!(err_record.parse_error.as_deref(), Some("json parse failed"));
    }
}

fn parse_local_datetime(value: &str) -> Option<chrono::DateTime<Local>> {
    NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M:%S")
        .ok()
        .and_then(|value| Local.from_local_datetime(&value).single())
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct JobCrmPatch {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub pipeline_stage: Option<Option<JobPipelineStage>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub interview_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub notes: Option<Option<String>>,
    #[serde(default)]
    pub interview_rounds: Option<Vec<InterviewRound>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub offer_package: Option<Option<OfferPackage>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

const MAX_JOB_TAGS: usize = 12;
const MAX_JOB_TAG_CHARS: usize = 20;

fn normalize_single_job_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    if trimmed.is_empty() {
        return None;
    }
    let truncated: String = trimmed.chars().take(MAX_JOB_TAG_CHARS).collect();
    let cleaned = truncated.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

pub(crate) fn normalize_job_tags(raw: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for item in raw {
        let Some(tag) = normalize_single_job_tag(item) else {
            continue;
        };
        if seen.insert(tag.to_lowercase()) {
            normalized.push(tag);
            if normalized.len() >= MAX_JOB_TAGS {
                break;
            }
        }
    }
    normalized
}

fn apply_batch_tag_mutation(
    existing: &[String],
    add_tags: &[String],
    remove_keys: &HashSet<String>,
) -> Vec<String> {
    let mut combined: Vec<String> = existing
        .iter()
        .filter(|tag| {
            normalize_single_job_tag(tag)
                .is_none_or(|cleaned| !remove_keys.contains(&cleaned.to_lowercase()))
        })
        .cloned()
        .collect();
    combined.extend(add_tags.iter().cloned());
    normalize_job_tags(&combined)
}

fn normalize_crm_text(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

fn normalize_crm_interview_time(
    value: Option<String>,
    now: chrono::DateTime<Local>,
) -> Option<String> {
    normalize_crm_text(value)
        .map(|text| crate::reminder::normalize_relative_interview_time(&text, now))
}

fn normalize_interview_rounds_relative_times(
    rounds: &[InterviewRound],
    now: chrono::DateTime<Local>,
) -> Vec<InterviewRound> {
    rounds
        .iter()
        .cloned()
        .map(|mut round| {
            round.scheduled_at = round.scheduled_at.map(|raw| {
                if raw.trim().is_empty() {
                    raw
                } else {
                    crate::reminder::normalize_relative_interview_time(&raw, now)
                }
            });
            round
        })
        .collect()
}

fn normalize_job_relative_interview_times(job: &mut JobDetail, now: chrono::DateTime<Local>) {
    if let Some(raw) = job.interview_at.as_deref() {
        if !raw.trim().is_empty() {
            let normalized = crate::reminder::normalize_relative_interview_time(raw, now);
            if normalized != raw {
                job.interview_at = Some(normalized);
            }
        }
    }
    for round in &mut job.interview_rounds {
        if let Some(raw) = round.scheduled_at.as_deref() {
            if !raw.trim().is_empty() {
                let normalized = crate::reminder::normalize_relative_interview_time(raw, now);
                if normalized != raw {
                    round.scheduled_at = Some(normalized);
                }
            }
        }
    }
}

pub(crate) fn apply_crm_patch_to_job(
    job: &mut JobDetail,
    patch: &JobCrmPatch,
    now_str: &str,
) -> bool {
    let now = parse_local_datetime(now_str).unwrap_or_else(Local::now);
    let mut changed = false;
    if let Some(stage) = patch.pipeline_stage {
        if job.pipeline_stage != stage {
            job.pipeline_stage = stage;
            changed = true;
        }
    }
    if let Some(ref interview_at) = patch.interview_at {
        let next = normalize_crm_interview_time(interview_at.clone(), now);
        if job.interview_at != next {
            job.interview_at = next;
            changed = true;
        }
    }
    if let Some(ref notes) = patch.notes {
        let next = normalize_crm_text(notes.clone());
        if job.notes != next {
            job.notes = next;
            changed = true;
        }
    }
    if let Some(ref rounds) = patch.interview_rounds {
        let normalized_rounds = normalize_interview_rounds_relative_times(rounds, now);
        if job.interview_rounds != normalized_rounds {
            job.interview_rounds = normalized_rounds;
            changed = true;
        }
    }
    if let Some(ref offer) = patch.offer_package {
        if &job.offer_package != offer {
            job.offer_package = offer.clone();
            changed = true;
        }
    }
    if let Some(ref tags) = patch.tags {
        let normalized_tags = normalize_job_tags(tags);
        if job.tags != normalized_tags {
            job.tags = normalized_tags;
            changed = true;
        }
    }
    if changed {
        job.updated_at = now_str.to_string();
    }
    changed
}

#[cfg(test)]
pub(crate) fn apply_crm_patch_in(
    jobs_store: &crate::dao::store::JsonStore<JobDetail>,
    history_store: &crate::dao::store::JsonStore<
        crate::dao::company_history_dao::CompanyHistoryRecord,
    >,
    id: &str,
    patch: JobCrmPatch,
    now_str: &str,
    now_ms: i64,
) -> anyhow::Result<Option<JobDetail>> {
    let (updated, _) = job_detail_dao::patch_by_id_in(jobs_store, id, |job| {
        apply_crm_patch_to_job(job, &patch, now_str)
    })?;
    if let Some(ref job) = updated {
        if patch.pipeline_stage == Some(Some(JobPipelineStage::Rejected)) {
            crate::dao::company_history_dao::mark_rejected_in(
                history_store,
                id,
                &job.company_name,
                normalized_job_platform(job),
                &job.title,
                now_ms,
            )?;
        }
    }
    Ok(updated)
}

#[tauri::command]
pub async fn job_update_crm(id: String, patch: JobCrmPatch) -> CommandResult<JobDetail> {
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    match job_detail_dao::patch_by_id(&id, |job| apply_crm_patch_to_job(job, &patch, &now_str)) {
        Ok(Some(updated)) => {
            if patch.pipeline_stage == Some(Some(JobPipelineStage::Rejected)) {
                let _ = crate::dao::company_history_dao::mark_rejected(
                    &id,
                    &updated.company_name,
                    normalized_job_platform(&updated),
                    &updated.title,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            CommandResult::ok(updated)
        }
        Ok(None) => CommandResult::err(format!("岗位不存在: {}", id)),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn job_update(id: String, mut job: JobDetail) -> CommandResult<()> {
    let now = Local::now();
    job.updated_at = now.format("%Y-%m-%d %H:%M:%S").to_string();
    normalize_job_relative_interview_times(&mut job, now);
    job.tags = normalize_job_tags(&job.tags);
    let mark_rejected_payload = (job.pipeline_stage == Some(JobPipelineStage::Rejected)).then(|| {
        (
            job.company_name.clone(),
            normalized_job_platform(&job).to_string(),
            job.title.clone(),
        )
    });
    match job_detail_dao::update(&id, job) {
        Ok(true) => {
            if let Some((company_name, platform, title)) = mark_rejected_payload {
                let _ = crate::dao::company_history_dao::mark_rejected(
                    &id,
                    &company_name,
                    &platform,
                    &title,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            CommandResult::ok(())
        }
        Ok(false) => CommandResult::err(format!("岗位不存在: {}", id)),
        Err(e) => CommandResult::err(e.to_string()),
    }
}

fn cascade_delete_job_children(ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let _ = sync_state_dao::remove_signals(ids);
    let _ = chat_message_dao::delete_by_job_ids(ids);
    let _ = analysis_dao::delete_by_job_ids(ids);
    let _ = manual_review_dao::delete_by_job_ids(ids);
    let _ = auto_reply_log_dao::delete_by_job_ids(ids);
    let _ = processed_job_dao::delete_by_job_ids(ids);
}

#[cfg(test)]
fn cascade_delete_in_child_stores(
    ids: &[String],
    chats: &crate::dao::store::JsonStore<ChatMessageRecord>,
    analyses: &crate::dao::store::JsonStore<InterviewJobAnalysis>,
    manual_reviews: &crate::dao::store::JsonStore<crate::dao::model::ManualReviewRecord>,
    auto_reply_logs: &crate::dao::store::JsonStore<crate::dao::model::AutoReplyLogRecord>,
    processed_jobs: &crate::dao::store::JsonStore<processed_job_dao::ProcessedJobId>,
) -> anyhow::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    chat_message_dao::delete_by_job_ids_in(chats, ids)?;
    analysis_dao::delete_by_job_ids_in(analyses, ids)?;
    manual_review_dao::delete_by_job_ids_in(manual_reviews, ids)?;
    auto_reply_log_dao::delete_by_job_ids_in(auto_reply_logs, ids)?;
    processed_job_dao::delete_by_job_ids_in(processed_jobs, ids)?;
    Ok(())
}

#[tauri::command]
pub fn job_delete(id: String) -> CommandResult<()> {
    match job_detail_dao::delete(&id) {
        Ok(true) => {
            cascade_delete_job_children(&[id]);
            CommandResult::ok(())
        }
        Ok(false) => CommandResult::err(format!("岗位不存在: {}", id)),
        Err(e) => CommandResult::err(e.to_string()),
    }
}

#[tauri::command]
pub fn job_batch_delete(ids: Vec<String>) -> CommandResult<usize> {
    match job_detail_dao::delete_many(&ids) {
        Ok(removed) => {
            cascade_delete_job_children(&ids);
            CommandResult::ok(removed)
        }
        Err(e) => CommandResult::err(e.to_string()),
    }
}

fn job_latest_activity(job: &JobDetail) -> Option<chrono::DateTime<Local>> {
    [
        job.updated_at.as_str(),
        job.created_at.as_str(),
        job.resume_sent_at.as_deref().unwrap_or(""),
    ]
    .into_iter()
    .filter_map(parse_local_datetime)
    .max()
}

fn find_stale_job_ids(
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
    stale_days: u32,
    now: chrono::DateTime<Local>,
) -> Vec<String> {
    let days = stale_days.clamp(1, 365);
    let cutoff = now - Duration::days(i64::from(days));
    let effective_stages = compute_effective_stages(jobs, messages, signals);

    jobs.iter()
        .filter(|job| {
            if job.is_reply {
                return false;
            }
            if !matches!(
                job.pipeline_stage,
                None | Some(JobPipelineStage::Pending) | Some(JobPipelineStage::Applied)
            ) {
                return false;
            }
            if job
                .interview_at
                .as_deref()
                .map(str::trim)
                .is_some_and(|value| !value.is_empty())
                || !job.interview_rounds.is_empty()
            {
                return false;
            }
            if let Some(&effective) = effective_stages.get(&job.id) {
                if !matches!(
                    effective,
                    JobPipelineStage::Pending | JobPipelineStage::Applied
                ) {
                    return false;
                }
            }
            job_latest_activity(job).is_some_and(|ts| ts < cutoff)
        })
        .map(|job| job.id.clone())
        .collect()
}

fn merge_companies_into_blacklist(
    blacklist: &mut Vec<String>,
    jobs: &[JobDetail],
    job_ids: &[String],
) -> usize {
    let id_set: HashSet<&str> = job_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.trim().is_empty())
        .collect();
    if id_set.is_empty() {
        return 0;
    }

    let mut seen_normalized: HashSet<String> = blacklist
        .iter()
        .filter_map(|entry| {
            let norm = crate::verify::normalize_company_name(entry);
            if !norm.is_empty() {
                Some(norm)
            } else {
                let fallback = entry.trim().to_lowercase();
                (!fallback.is_empty()).then_some(fallback)
            }
        })
        .collect();

    let mut added = 0usize;
    for job in jobs {
        if !id_set.contains(job.id.as_str()) {
            continue;
        }
        let raw_name = job.company_name.trim();
        if raw_name.is_empty() {
            continue;
        }
        let norm = crate::verify::normalize_company_name(raw_name);
        let dedup_key = if norm.is_empty() {
            raw_name.to_lowercase()
        } else {
            norm
        };
        if seen_normalized.insert(dedup_key) {
            blacklist.push(raw_name.to_string());
            added += 1;
        }
    }
    added
}

#[cfg(test)]
fn batch_update_stage_in_stores(
    jobs_store: &crate::dao::store::JsonStore<JobDetail>,
    history_store: &crate::dao::store::JsonStore<
        crate::dao::company_history_dao::CompanyHistoryRecord,
    >,
    job_ids: &[String],
    stage: JobPipelineStage,
    now_str: &str,
    now_ms: i64,
) -> anyhow::Result<usize> {
    let updated = job_detail_dao::batch_update_stage_in(jobs_store, job_ids, stage, now_str)?;
    if stage == JobPipelineStage::Rejected && !updated.is_empty() {
        let rejected_entries: Vec<crate::dao::company_history_dao::RejectedCompanyEntry> = updated
            .iter()
            .map(|job| crate::dao::company_history_dao::RejectedCompanyEntry {
                job_id: job.id.clone(),
                company_name: job.company_name.clone(),
                platform: normalized_job_platform(job).to_string(),
                title: job.title.clone(),
                rejected_at_ms: now_ms,
            })
            .collect();
        crate::dao::company_history_dao::batch_mark_rejected_in(history_store, &rejected_entries)?;
    }
    Ok(updated.len())
}

#[cfg(test)]
fn archive_stale_in_store(
    jobs_store: &crate::dao::store::JsonStore<JobDetail>,
    messages: &[ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
    stale_days: Option<u32>,
    now: chrono::DateTime<Local>,
) -> anyhow::Result<usize> {
    let jobs = jobs_store.load_all()?;
    let stale_ids = find_stale_job_ids(
        &jobs,
        messages,
        signals,
        stale_days.unwrap_or(14),
        now,
    );
    if stale_ids.is_empty() {
        return Ok(0);
    }
    let now_str = now.format("%Y-%m-%d %H:%M:%S").to_string();
    let updated = job_detail_dao::batch_update_stage_in(
        jobs_store,
        &stale_ids,
        JobPipelineStage::Archived,
        &now_str,
    )?;
    Ok(updated.len())
}

#[tauri::command]
pub fn job_batch_update_stage(
    job_ids: Vec<String>,
    stage: JobPipelineStage,
) -> CommandResult<usize> {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    match job_detail_dao::batch_update_stage(&job_ids, stage, &now) {
        Ok(updated) => {
            if stage == JobPipelineStage::Rejected && !updated.is_empty() {
                let now_ms = chrono::Utc::now().timestamp_millis();
                let rejected_entries: Vec<crate::dao::company_history_dao::RejectedCompanyEntry> =
                    updated
                        .iter()
                        .map(|job| crate::dao::company_history_dao::RejectedCompanyEntry {
                            job_id: job.id.clone(),
                            company_name: job.company_name.clone(),
                            platform: normalized_job_platform(job).to_string(),
                            title: job.title.clone(),
                            rejected_at_ms: now_ms,
                        })
                        .collect();
                let _ = crate::dao::company_history_dao::batch_mark_rejected(&rejected_entries);
            }
            CommandResult::ok(updated.len())
        }
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn job_archive_stale(stale_days: Option<u32>) -> CommandResult<usize> {
    let result = (|| -> anyhow::Result<usize> {
        let jobs = job_detail_dao::try_list_shared();
        let messages = chat_message_dao::try_list_shared();
        let signals = sync_state_dao::list_signals();
        let now = Local::now();
        let stale_ids = find_stale_job_ids(
            &jobs,
            &messages,
            &signals,
            stale_days.unwrap_or(14),
            now,
        );
        if stale_ids.is_empty() {
            return Ok(0);
        }
        let now_str = now.format("%Y-%m-%d %H:%M:%S").to_string();
        let updated = job_detail_dao::batch_update_stage(
            &stale_ids,
            JobPipelineStage::Archived,
            &now_str,
        )?;
        Ok(updated.len())
    })();

    match result {
        Ok(count) => CommandResult::ok(count),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn job_batch_blacklist_companies(
    app_handle: tauri::AppHandle,
    job_ids: Vec<String>,
) -> CommandResult<usize> {
    if job_ids.is_empty() {
        return CommandResult::ok(0);
    }
    let result = (|| -> anyhow::Result<usize> {
        let jobs = job_detail_dao::try_list_shared();
        let mut app_config = config::load_app_config_inner(app_handle.clone())
            .map_err(|error| anyhow::anyhow!("加载配置失败: {error}"))?;
        let added = merge_companies_into_blacklist(
            &mut app_config.global_company_blacklist,
            &jobs,
            &job_ids,
        );
        if added > 0 {
            config::save_app_config_inner(app_handle, app_config)
                .map_err(|error| anyhow::anyhow!("保存屏蔽名单失败: {error}"))?;
        }
        Ok(added)
    })();

    match result {
        Ok(count) => CommandResult::ok(count),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[cfg(test)]
fn batch_update_tags_in_store(
    jobs_store: &crate::dao::store::JsonStore<JobDetail>,
    ids: &[String],
    add_tags: Option<&[String]>,
    remove_tags: Option<&[String]>,
    now_str: &str,
) -> anyhow::Result<usize> {
    let normalized_add = add_tags.map(normalize_job_tags).unwrap_or_default();
    let remove_keys: HashSet<String> = remove_tags
        .unwrap_or(&[])
        .iter()
        .filter_map(|tag| normalize_single_job_tag(tag).map(|cleaned| cleaned.to_lowercase()))
        .collect();
    if ids.is_empty() || (normalized_add.is_empty() && remove_keys.is_empty()) {
        return Ok(0);
    }
    job_detail_dao::batch_update_tags_in(jobs_store, ids, now_str, |existing| {
        apply_batch_tag_mutation(existing, &normalized_add, &remove_keys)
    })
}

/// 批量为选中岗位新增或移除自定义标签（去重、单标签最多 20 字、单岗位上限 12 个），返回实际发生变更的岗位数。
#[tauri::command]
pub fn job_batch_update_tags(
    ids: Vec<String>,
    add_tags: Option<Vec<String>>,
    remove_tags: Option<Vec<String>>,
) -> CommandResult<usize> {
    let normalized_add = add_tags
        .as_deref()
        .map(normalize_job_tags)
        .unwrap_or_default();
    let remove_keys: HashSet<String> = remove_tags
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|tag| normalize_single_job_tag(tag).map(|cleaned| cleaned.to_lowercase()))
        .collect();
    if ids.is_empty() || (normalized_add.is_empty() && remove_keys.is_empty()) {
        return CommandResult::ok(0);
    }
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    match job_detail_dao::batch_update_tags(&ids, &now, |existing| {
        apply_batch_tag_mutation(existing, &normalized_add, &remove_keys)
    }) {
        Ok(modified) => CommandResult::ok(modified),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

/// 扫描跨岗位活跃/即将开始面试之间的时间冲突（默认缓冲 60 分钟）。
#[tauri::command]
pub fn list_interview_conflicts(
    buffer_minutes: Option<u32>,
) -> CommandResult<Vec<crate::reminder::InterviewConflictPair>> {
    let jobs = job_detail_dao::try_list_shared();
    let buffer =
        buffer_minutes.unwrap_or(crate::reminder::DEFAULT_INTERVIEW_CONFLICT_BUFFER_MINUTES);
    CommandResult::ok(crate::reminder::detect_interview_conflicts(
        &jobs,
        Local::now(),
        buffer,
    ))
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

/// 岗位描述的结构化视图。
///
/// 前端不再自己洗一遍 JD：清洗规则跟着平台页面结构走，前后端各存一份必然漂移。
/// 页面要展示什么就从这个出口取，和喂给模型的是同一份文本
#[tauri::command]
pub fn job_description_view(job_id: String) -> CommandResult<ParsedJobDescription> {
    match job_detail_dao::get_by_id(&job_id) {
        Ok(Some(job)) => CommandResult::ok(crate::job_description::parse(
            &job.detail,
            &job.platform,
        )),
        Ok(None) => CommandResult::err(format!("岗位不存在: {}", job_id)),
        Err(e) => CommandResult::err(e.to_string()),
    }
}

#[tauri::command]
pub fn chat_messages_by_job(job_id: String) -> CommandResult<Vec<ChatMessageRecord>> {
    match chat_message_dao::find_by_job_id(&job_id) {
        Ok(list) => CommandResult::ok(list),
        Err(e) => CommandResult::err(e.to_string()),
    }
}

/// 按岗位绑定的 `profile_id` 解析对应的简历与沟通背景配置；
/// 仅当 `profile_id` 为空或在方案列表中找不到时，回落到默认方案。
pub(crate) fn resolve_job_profile_configs<'a>(
    job: &JobDetail,
    app_config: &'a config::AppRuntimeConfig,
) -> (&'a config::ResumeConfig, &'a config::ReplayConfig) {
    if let Some(profile_id) = job
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        if app_config
            .active_job_profile
            .as_ref()
            .is_some_and(|active| active.id == profile_id)
        {
            return (&app_config.resume_config, &app_config.replay_config);
        }
        if let Some(profile) = app_config
            .job_profiles
            .iter()
            .find(|profile| profile.id == profile_id)
        {
            return (&profile.resume_config, &profile.replay_config);
        }
    }

    if app_config.active_job_profile.is_none() {
        if let Ok(default_profile) = app_config.job_profile(None) {
            return (&default_profile.resume_config, &default_profile.replay_config);
        }
    }

    (&app_config.resume_config, &app_config.replay_config)
}

fn format_chat_context(messages: &[ChatMessageRecord]) -> String {
    messages
        .iter()
        .map(|message| {
            let role = if message.received { "招聘方" } else { "我" };
            format!("{}({}): {}", message.from_name, role, message.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tauri::command]
pub async fn job_analyze(
    app_handle: tauri::AppHandle,
    job_id: String,
) -> CommandResult<InterviewJobAnalysis> {
    let job = match job_detail_dao::get_by_id(&job_id) {
        Ok(Some(j)) => j,
        Ok(None) => return CommandResult::err(format!("岗位不存在: {}", job_id)),
        Err(e) => return CommandResult::err(e.to_string()),
    };

    let app_config = match config::load_app_config_inner(app_handle) {
        Ok(c) => c,
        Err(e) => return CommandResult::err(format!("加载配置失败: {}", e)),
    };

    match analyze_job(&job, &app_config).await {
        Ok(analysis) => CommandResult::ok(analysis),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

const BATCH_ANALYSIS_CONCURRENCY: usize = 3;
pub const BATCH_ANALYSIS_PROGRESS_EVENT: &str = "job-analyze-batch-progress";

#[derive(Debug, Default, Serialize)]
pub struct BatchAnalysisResult {
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    /// 「岗位名：原因」形式的失败摘要，界面直接展示
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BatchAnalysisProgress {
    pub completed: usize,
    pub total: usize,
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub current_job_id: String,
    pub current_job_title: String,
    pub budget_exceeded: bool,
}

fn is_budget_exceeded_error_message(message: &str) -> bool {
    message.contains("每日预算上限") || message.contains("预算上限")
}

#[cfg(test)]
async fn run_batch_analysis_with<L, A, F, Fut>(
    job_ids: Vec<String>,
    skip_analyzed: bool,
    load_job: L,
    load_analysis: A,
    run_analyze: F,
) -> BatchAnalysisResult
where
    L: Fn(&str) -> anyhow::Result<Option<JobDetail>>,
    A: Fn(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    F: Fn(JobDetail) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<InterviewJobAnalysis>>,
{
    run_batch_analysis_with_progress(
        job_ids,
        skip_analyzed,
        BATCH_ANALYSIS_CONCURRENCY,
        load_job,
        load_analysis,
        run_analyze,
        |_| {},
    )
    .await
}

async fn run_batch_analysis_with_progress<L, A, F, Fut, P>(
    job_ids: Vec<String>,
    skip_analyzed: bool,
    concurrency: usize,
    load_job: L,
    load_analysis: A,
    run_analyze: F,
    on_progress: P,
) -> BatchAnalysisResult
where
    L: Fn(&str) -> anyhow::Result<Option<JobDetail>>,
    A: Fn(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    F: Fn(JobDetail) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<InterviewJobAnalysis>>,
    P: Fn(BatchAnalysisProgress),
{
    use futures::stream::{self, StreamExt};
    use std::sync::atomic::{AtomicBool, Ordering};

    enum BatchItemOutcome {
        Analyzed {
            job_id: String,
            job_title: String,
        },
        Skipped {
            job_id: String,
            job_title: String,
        },
        Failed {
            index: usize,
            job_id: String,
            job_title: String,
            reason: String,
            budget_exceeded: bool,
        },
    }

    let total = job_ids.len();
    if total == 0 {
        return BatchAnalysisResult::default();
    }

    let effective_concurrency = concurrency.max(1);
    let budget_tripped = AtomicBool::new(false);
    let load_job = &load_job;
    let load_analysis = &load_analysis;
    let run_analyze = &run_analyze;
    let budget_tripped_ref = &budget_tripped;

    let mut stream = stream::iter(job_ids.into_iter().enumerate())
        .map(|(index, job_id)| async move {
            if budget_tripped_ref.load(Ordering::SeqCst) {
                return BatchItemOutcome::Skipped {
                    job_id,
                    job_title: String::new(),
                };
            }
            let job = match load_job(&job_id) {
                Ok(Some(job)) => job,
                Ok(None) => {
                    return BatchItemOutcome::Failed {
                        index,
                        job_title: String::new(),
                        reason: format!("{job_id}：岗位不存在"),
                        job_id,
                        budget_exceeded: false,
                    };
                }
                Err(error) => {
                    return BatchItemOutcome::Failed {
                        index,
                        job_title: String::new(),
                        reason: format!("{job_id}：{error}"),
                        job_id,
                        budget_exceeded: false,
                    };
                }
            };
            let job_title = job.title.clone();
            if skip_analyzed
                && matches!(
                    load_analysis(&job_id),
                    Ok(Some(existing))
                        if existing.parse_error.is_none()
                            && !existing.fit_summary.trim().is_empty()
                )
            {
                return BatchItemOutcome::Skipped { job_id, job_title };
            }
            // 与后台 auto_analysis 共用进程内在途去重守卫，避免同一岗位并发撞单
            let Some(_in_flight_guard) = crate::auto_analysis::try_acquire_in_flight(&job.id)
            else {
                return BatchItemOutcome::Skipped { job_id, job_title };
            };
            if budget_tripped_ref.load(Ordering::SeqCst) {
                return BatchItemOutcome::Skipped { job_id, job_title };
            }
            match run_analyze(job).await {
                Ok(analysis) if analysis.parse_error.is_none() => {
                    let _ = crate::logger::info(format!(
                        "已分析岗位「{}」，匹配度 {} 分",
                        job_title, analysis.match_score
                    ));
                    BatchItemOutcome::Analyzed { job_id, job_title }
                }
                Ok(_) => BatchItemOutcome::Failed {
                    index,
                    job_id,
                    reason: format!("{job_title}：模型输出解析不完整"),
                    job_title,
                    budget_exceeded: false,
                },
                Err(error) => {
                    let err_text = error.to_string();
                    let hit_budget = is_budget_exceeded_error_message(&err_text);
                    if hit_budget {
                        budget_tripped_ref.store(true, Ordering::SeqCst);
                    }
                    BatchItemOutcome::Failed {
                        index,
                        job_id,
                        reason: format!("{job_title}：{err_text}"),
                        job_title,
                        budget_exceeded: hit_budget,
                    }
                }
            }
        })
        .buffer_unordered(effective_concurrency);

    let mut result = BatchAnalysisResult::default();
    let mut indexed_failures: Vec<(usize, String)> = Vec::new();
    let mut completed = 0usize;
    let mut any_budget_exceeded = false;

    while let Some(outcome) = stream.next().await {
        completed += 1;
        let (current_job_id, current_job_title) = match outcome {
            BatchItemOutcome::Analyzed { job_id, job_title } => {
                result.analyzed += 1;
                (job_id, job_title)
            }
            BatchItemOutcome::Skipped { job_id, job_title } => {
                result.skipped += 1;
                (job_id, job_title)
            }
            BatchItemOutcome::Failed {
                index,
                job_id,
                job_title,
                reason,
                budget_exceeded,
            } => {
                result.failed += 1;
                indexed_failures.push((index, reason));
                if budget_exceeded {
                    any_budget_exceeded = true;
                }
                (job_id, job_title)
            }
        };

        on_progress(BatchAnalysisProgress {
            completed,
            total,
            analyzed: result.analyzed,
            skipped: result.skipped,
            failed: result.failed,
            current_job_id,
            current_job_title,
            budget_exceeded: any_budget_exceeded || budget_tripped.load(Ordering::SeqCst),
        });
    }

    indexed_failures.sort_by_key(|(index, _)| *index);
    result.failures = indexed_failures
        .into_iter()
        .map(|(_, reason)| reason)
        .collect();
    result
}

/// 批量分析选中的岗位。
///
/// 采用受控低并发（上限 3），并与后台自动分析共用进程内在途去重；
/// 命中每日预算上限时立即熔断剩余队列，并通过 `job-analyze-batch-progress` 实时上报进度。
#[tauri::command]
pub async fn job_analyze_batch(
    app_handle: tauri::AppHandle,
    job_ids: Vec<String>,
    skip_analyzed: Option<bool>,
) -> CommandResult<BatchAnalysisResult> {
    use tauri::Emitter;

    let app_config = match config::load_app_config_inner(app_handle.clone()) {
        Ok(c) => c,
        Err(e) => return CommandResult::err(format!("加载配置失败: {}", e)),
    };
    if app_config.llm_chain().is_empty() {
        return CommandResult::err(if app_config.llm_configured() {
            "大模型已停用，请先启用模型服务".to_string()
        } else {
            "请先配置大模型服务".to_string()
        });
    }
    let skip_analyzed = skip_analyzed.unwrap_or(true);
    let emitter = app_handle.clone();
    let result = run_batch_analysis_with_progress(
        job_ids,
        skip_analyzed,
        BATCH_ANALYSIS_CONCURRENCY,
        |job_id| job_detail_dao::get_by_id(job_id),
        |job_id| analysis_dao::get_by_job_id(job_id),
        |job| {
            let cfg = &app_config;
            async move { analyze_job(&job, cfg).await }
        },
        move |progress| {
            let _ = emitter.emit(BATCH_ANALYSIS_PROGRESS_EVENT, progress);
        },
    )
    .await;

    CommandResult::ok(result)
}

const PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS: usize = 4_000;

/// 保留沟通上下文末尾（最近）不超过 `max_chars` 个字符，按 UTF-8 字符边界安全截断。
fn truncate_chat_context_tail(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text.to_string();
    }
    let skip_chars = total_chars - max_chars;
    let byte_start = text
        .char_indices()
        .nth(skip_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    text[byte_start..].to_string()
}

fn build_persisted_analysis(
    job_id: String,
    analyzed_at: String,
    output: crate::agent::tasks::JobAnalysisOutput,
    chat_context: &str,
    raw_response: String,
    parse_error: Option<String>,
) -> InterviewJobAnalysis {
    let persisted_raw = if parse_error.is_some() {
        raw_response
    } else {
        String::new()
    };
    let persisted_chat_context =
        truncate_chat_context_tail(chat_context, PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS);
    InterviewJobAnalysis {
        job_id,
        analyzed_at,
        fit_summary: output.fit_summary,
        match_score: output.match_score,
        strengths: output.strengths,
        risks: output.risks,
        skill_matrix: output.skill_matrix,
        likely_questions: output.likely_questions,
        questions_to_ask_interviewer: output.questions_to_ask_interviewer,
        search_summary: String::new(),
        search_sources: vec![],
        chat_context: persisted_chat_context,
        raw_response: persisted_raw,
        parse_error,
        prep_pack: None,
    }
}

/// 跑一次岗位分析并落库。
///
/// 界面手动触发和 RPA 自动触发共用这条路径，区别只在于谁提供配置快照——
/// 自动触发时配置来自任务绑定的方案快照，不能再回头去读当前界面上的配置。
pub async fn analyze_job(
    job: &JobDetail,
    app_config: &config::AppRuntimeConfig,
) -> anyhow::Result<InterviewJobAnalysis> {
    let job_id = job.id.clone();
    let (resume_config, replay_config) = resolve_job_profile_configs(job, app_config);
    let resume_context = resume_config.resume_content.clone().unwrap_or_default();
    let background_context = replay_config.background_context.clone().unwrap_or_default();
    let chat_messages = match chat_message_dao::find_by_job_id(&job_id) {
        Ok(mut messages) => {
            messages.sort_by_key(|message| message.time);
            messages
        }
        Err(e) => anyhow::bail!("加载沟通记录失败: {}", e),
    };
    let chat_context = format_chat_context(&chat_messages);

    // 走专用 JobAnalysisTask：单趟替换外部文本避免 `{{var}}` 炸渲染，
    // 内置 `extract_json` + `#[serde(default)]` + Agent 2 轮自动返工自愈。
    let task = crate::agent::tasks::JobAnalysisTask::new(
        job,
        &resume_context,
        &background_context,
        &chat_context,
    );
    let outcome = match crate::agent::run(&task, app_config).await {
        Ok(outcome) => outcome,
        Err(e) => anyhow::bail!("生成分析失败: {}", e),
    };
    let analyzed_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let analysis = build_persisted_analysis(
        job_id.clone(),
        analyzed_at,
        outcome.output,
        &chat_context,
        outcome.raw,
        None,
    );

    let saved = analysis_dao::upsert_analysis(analysis)
        .map_err(|e| anyhow::anyhow!("保存分析结果失败: {}", e))?;

    Ok(saved)
}

fn format_prior_rounds_feedback(rounds: &[InterviewRound]) -> String {
    rounds
        .iter()
        .filter_map(|round| {
            let notes = round.notes.as_deref().map(str::trim).unwrap_or("");
            let outcome = round.outcome.as_deref().map(str::trim).unwrap_or("");
            let interviewer = round.interviewer.as_deref().map(str::trim).unwrap_or("");
            let scheduled_at = round.scheduled_at.as_deref().map(str::trim).unwrap_or("");
            let has_feedback = !notes.is_empty() || matches!(outcome, "passed" | "rejected");
            if !has_feedback {
                return None;
            }
            let round_name = if round.round_name.trim().is_empty() {
                "历史轮次"
            } else {
                round.round_name.trim()
            };
            let mut parts = vec![format!("轮次：{round_name}")];
            if !scheduled_at.is_empty() {
                parts.push(format!("时间：{scheduled_at}"));
            }
            if !interviewer.is_empty() {
                parts.push(format!("面试官：{interviewer}"));
            }
            if !outcome.is_empty() {
                parts.push(format!("结果：{outcome}"));
            }
            if !notes.is_empty() {
                parts.push(format!("复盘笔记：{notes}"));
            }
            Some(parts.join("｜"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_target_round(job: &JobDetail, requested: Option<&str>) -> String {
    if let Some(explicit) = requested.map(str::trim).filter(|value| !value.is_empty()) {
        return explicit.to_string();
    }
    if let Some(upcoming) = job.interview_rounds.iter().find(|round| {
        matches!(
            round.outcome.as_deref().map(str::trim),
            None | Some("") | Some("scheduled") | Some("pending")
        ) && !round.round_name.trim().is_empty()
    }) {
        return upcoming.round_name.trim().to_string();
    }
    let passed_count = job
        .interview_rounds
        .iter()
        .filter(|round| round.outcome.as_deref().map(str::trim) == Some("passed"))
        .count();
    match passed_count {
        0 => "一面".to_string(),
        1 => "二面".to_string(),
        2 => "三面".to_string(),
        _ => "终面 / HR面".to_string(),
    }
}

#[cfg(test)]
fn persist_prep_pack_in(
    store: &crate::dao::store::JsonStore<InterviewJobAnalysis>,
    job_id: &str,
    pack: &InterviewPrepPack,
) -> anyhow::Result<()> {
    analysis_dao::upsert_prep_pack_in(store, job_id, pack)
}

fn persist_prep_pack(job_id: &str, pack: &InterviewPrepPack) -> anyhow::Result<()> {
    analysis_dao::upsert_prep_pack(job_id, pack)
}

/// 按需为指定岗位和面试轮次生成 AI 面试准备包，并持久化到 `InterviewJobAnalysis.prep_pack`。
#[tauri::command]
pub async fn job_generate_interview_prep(
    app_handle: tauri::AppHandle,
    job_id: String,
    target_round: Option<String>,
) -> CommandResult<InterviewPrepPack> {
    let job = match job_detail_dao::get_by_id(&job_id) {
        Ok(Some(job)) => job,
        Ok(None) => return CommandResult::err(format!("岗位不存在: {}", job_id)),
        Err(error) => return CommandResult::err(error.to_string()),
    };

    let app_config = match config::load_app_config_inner(app_handle) {
        Ok(cfg) => cfg,
        Err(error) => return CommandResult::err(format!("加载配置失败: {}", error)),
    };

    let (resume_config, replay_config) = resolve_job_profile_configs(&job, &app_config);
    let resume_context = resume_config.resume_content.clone().unwrap_or_default();
    let mut background_context = replay_config.background_context.clone().unwrap_or_default();
    if let Some(notes) = job.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !background_context.trim().is_empty() {
            background_context.push_str("\n\n");
        }
        background_context.push_str("岗位个人备注：");
        background_context.push_str(notes);
    }

    let mut chat_messages = chat_message_dao::find_by_job_id(&job_id).unwrap_or_default();
    chat_messages.sort_by_key(|message| (message.time, message.mid));
    let recent_start = chat_messages.len().saturating_sub(20);
    let mut chat_context = format_chat_context(&chat_messages[recent_start..]);
    if chat_context.trim().is_empty() {
        if let Some(preview) = sync_state_dao::get_signal(&job_id)
            .and_then(|s| s.last_message_preview)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
        {
            chat_context = format!("最近同步消息预览：{preview}");
        }
    }

    let prior_notes = format_prior_rounds_feedback(&job.interview_rounds);
    let prior_round_feedback_used = !prior_notes.is_empty();
    let resolved_round = resolve_target_round(&job, target_round.as_deref());

    let task = crate::agent::tasks::InterviewPrepTask::new(
        &job,
        &resolved_round,
        &resume_context,
        &background_context,
        &chat_context,
        &prior_notes,
    );
    let outcome = match crate::agent::run(&task, &app_config).await {
        Ok(outcome) => outcome,
        Err(error) => return CommandResult::err(format!("生成面试准备包失败: {}", error)),
    };

    let generated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let output = outcome.output;
    let pack = InterviewPrepPack {
        generated_at,
        target_round: resolved_round,
        resume_tailor_diffs: output.resume_tailor_diffs,
        star_pitches: output.star_pitches,
        salary_anchor: output.salary_anchor,
        next_round_focus: output.next_round_focus,
        interviewer_questions: output.interviewer_questions,
        prior_round_feedback_used,
    };

    if let Err(error) = persist_prep_pack(&job_id, &pack) {
        return CommandResult::err(format!("保存面试准备包失败: {}", error));
    }

    CommandResult::ok(pack)
}

const MAX_OFFER_ADVISOR_JOBS: usize = 8;
const OFFER_ADVISOR_RESUME_MAX_CHARS: usize = 2_500;

fn build_offer_advisor_context(
    jobs: &[JobDetail],
    analyses: &[InterviewJobAnalysis],
    job_ids: &[String],
    target_job_id: Option<&str>,
) -> Result<(String, String, JobDetail), crate::error::AppError> {
    let mut seen = HashSet::new();
    let mut ordered_ids = Vec::new();
    for raw in job_ids {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            ordered_ids.push(trimmed.to_string());
            if ordered_ids.len() >= MAX_OFFER_ADVISOR_JOBS {
                break;
            }
        }
    }
    if ordered_ids.is_empty() {
        return Err(crate::error::AppError::validation(
            "请至少选择 1 个 Offer 岗位进行对比分析",
        ));
    }

    let jobs_by_id: HashMap<&str, &JobDetail> =
        jobs.iter().map(|job| (job.id.as_str(), job)).collect();
    let analyses_by_id: HashMap<&str, &InterviewJobAnalysis> = analyses
        .iter()
        .filter(|analysis| {
            analysis.parse_error.is_none() && !analysis.fit_summary.trim().is_empty()
        })
        .map(|analysis| (analysis.job_id.as_str(), analysis))
        .collect();

    let selected: Vec<&JobDetail> = ordered_ids
        .iter()
        .filter_map(|id| jobs_by_id.get(id.as_str()).copied())
        .collect();
    if selected.is_empty() {
        return Err(crate::error::AppError::validation(
            "未找到可对比的 Offer 岗位",
        ));
    }

    let target_job = target_job_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .and_then(|tid| selected.iter().copied().find(|job| job.id == tid))
        .unwrap_or(selected[0]);

    let target_company_name = if target_job.company_name.trim().is_empty() {
        "目标公司"
    } else {
        target_job.company_name.trim()
    };
    let target_company = if target_job.title.trim().is_empty() {
        format!("{target_company_name}（job_id: {}）", target_job.id)
    } else {
        format!(
            "{target_company_name} · {}（job_id: {}）",
            target_job.title.trim(),
            target_job.id
        )
    };

    let mut sections = Vec::with_capacity(selected.len());
    for (idx, job) in selected.iter().enumerate() {
        let company = if job.company_name.trim().is_empty() {
            "未命名公司"
        } else {
            job.company_name.trim()
        };
        let title = if job.title.trim().is_empty() {
            "未命名岗位"
        } else {
            job.title.trim()
        };
        let mut lines = vec![format!(
            "### Offer {}: {} — {}（job_id: {}）",
            idx + 1,
            company,
            title,
            job.id
        )];
        if !job.salary.trim().is_empty() {
            lines.push(format!("- JD 标示薪资：{}", job.salary.trim()));
        }
        if let Some(loc) = job
            .location
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            lines.push(format!("- 工作地点：{loc}"));
        }
        if let Some(offer) = job.offer_package.as_ref() {
            let summary = export::format_offer_package_summary(offer);
            if !summary.is_empty() {
                lines.push(format!("- Offer 方案：{summary}"));
            }
        } else {
            lines.push("- Offer 方案：尚未录入详细薪资结构".to_string());
        }
        if let Some(analysis) = analyses_by_id.get(job.id.as_str()) {
            lines.push(format!(
                "- AI 匹配度：{} 分｜结论：{}",
                analysis.match_score,
                analysis.fit_summary.trim()
            ));
            let strengths: Vec<&str> = analysis
                .strengths
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .take(4)
                .collect();
            if !strengths.is_empty() {
                lines.push(format!("- 岗位优势：{}", strengths.join("；")));
            }
            let risks: Vec<&str> = analysis
                .risks
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .take(4)
                .collect();
            if !risks.is_empty() {
                lines.push(format!("- 潜在风险：{}", risks.join("；")));
            }
        }
        let tags: Vec<&str> = job
            .tags
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect();
        if !tags.is_empty() {
            lines.push(format!("- 自定义标签：{}", tags.join(" / ")));
        }
        if let Some(notes) = job
            .notes
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            lines.push(format!("- 个人备注：{notes}"));
        }
        sections.push(lines.join("\n"));
    }

    Ok((sections.join("\n\n"), target_company, target_job.clone()))
}

async fn generate_offer_advice_with_config(
    jobs: &[JobDetail],
    analyses: &[InterviewJobAnalysis],
    job_ids: &[String],
    target_job_id: Option<&str>,
    cfg: &config::AppRuntimeConfig,
) -> Result<crate::agent::tasks::OfferAdvisorReport, crate::error::AppError> {
    let (offers_summary, target_company, target_job) =
        build_offer_advisor_context(jobs, analyses, job_ids, target_job_id)?;

    if cfg.llm_chain().is_empty() {
        return Err(if cfg.llm_configured() && !cfg.llm_active() {
            crate::error::AppError::configuration("大模型已停用，请先启用模型服务")
        } else {
            crate::error::AppError::configuration("请先配置大模型服务")
        });
    }

    let (resume_config, _) = resolve_job_profile_configs(&target_job, cfg);
    let resume_excerpt: String = resume_config
        .resume_content
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .chars()
        .take(OFFER_ADVISOR_RESUME_MAX_CHARS)
        .collect();

    let task = crate::agent::tasks::OfferAdvisorTask::new(
        &offers_summary,
        &target_company,
        &resume_excerpt,
    );
    let outcome = crate::llm::service::with_task_kind(
        "offer_advisor",
        crate::agent::AgentRunner::new(cfg).run(&task),
    )
    .await?;
    Ok(outcome.output)
}

/// 按需对选中的多个 Offer 进行综合权衡分析，并针对目标公司生成只读谈薪话术。
#[tauri::command]
pub async fn job_generate_offer_advice(
    app_handle: tauri::AppHandle,
    job_ids: Vec<String>,
    target_job_id: Option<String>,
) -> CommandResult<crate::agent::tasks::OfferAdvisorReport> {
    let jobs = job_detail_dao::try_list_shared();
    let analyses = analysis_dao::try_list_shared();
    let cfg = match config::load_app_config_inner(app_handle) {
        Ok(cfg) => cfg,
        Err(error) => return CommandResult::err(error),
    };
    match generate_offer_advice_with_config(
        &jobs,
        &analyses,
        &job_ids,
        target_job_id.as_deref(),
        &cfg,
    )
    .await
    {
        Ok(report) => CommandResult::ok(report),
        Err(error) => CommandResult::err(error),
    }
}

fn followup_style_instruction(style: &str) -> (&'static str, &'static str) {
    match style.trim() {
        "highlight" => (
            "补充核心亮点",
            "结合岗位 JD 与候选人简历，补充 1-2 个最匹配该岗位的技术或项目亮点，表达进一步推进意愿。",
        ),
        "confirm_interview" => (
            "确认面试时间",
            "礼貌感谢对方提供面试机会，确认或协商具体面试时间、形式及需要提前准备的事项。",
        ),
        "polite_decline" => (
            "礼貌婉拒",
            "礼貌感谢对方的时间与认可，委婉说明因个人职业规划或时间安排暂不继续推进该岗位，态度诚恳得体。",
        ),
        _ => (
            "礼貌轻跟进",
            "礼貌确认当前招聘与简历筛选进度，简短重申对该岗位的兴趣，语气自然不催促。",
        ),
    }
}

pub(crate) fn render_followup_fallback(job: &JobDetail, style: &str) -> String {
    render_followup_fallback_for_read_state(job, style, false)
}

pub(crate) fn render_followup_fallback_for_read_state(
    job: &JobDetail,
    style: &str,
    hr_read: bool,
) -> String {
    let company = if job.company_name.trim().is_empty() {
        "贵司"
    } else {
        job.company_name.trim()
    };
    let title = if job.title.trim().is_empty() {
        "该岗位"
    } else {
        job.title.trim()
    };

    match style.trim() {
        "highlight" if hr_read => format!(
            "您好，看到您已查看此前关于 {company} {title} 岗位的消息，补充一点我与该岗位最契合的实战经验：过往在核心业务落地与系统交付上有明确产出，能够较快上手推进工作。如您方便，随时可以发一份针对该岗位的项目重点供您参考。"
        ),
        "highlight" => format!(
            "您好，再次沟通 {company} 的 {title} 岗位。结合 JD 的核心要求，我过往在相关业务落地与核心系统交付上积累了较多实战经验，能够较快上手推进工作。如您方便，随时可以补充一份贴合该岗位的项目重点供您参考。"
        ),
        "confirm_interview" => {
            if let Some(interview_at) = job
                .interview_at
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                format!(
                    "您好，感谢 {company} 提供 {title} 岗位的面试机会。确认我这边按 {interview_at} 准时参加，如有会议链接或需要提前准备的资料，麻烦随时同步我，谢谢！"
                )
            } else {
                format!(
                    "您好，感谢 {company} 安排 {title} 岗位的面试机会。请问您这边方便约在哪个时间段？我工作日白天均可配合，时间确定后我会提前做好准备。"
                )
            }
        }
        "polite_decline" => format!(
            "您好，非常感谢您对我的认可以及就 {company} {title} 岗位进行的沟通。综合目前的职业规划与时间安排，本次暂不继续推进该岗位，抱歉占用您的时间，祝您早日找到合适人选。"
        ),
        _ if hr_read => format!(
            "您好，看到您此前已查看关于 {company} {title} 岗位的消息。不知目前是否还需要补充简历细节或项目案例？我对该方向很感兴趣，如有需要随时发您参考。"
        ),
        _ => format!(
            "您好，此前投递并沟通了 {company} 的 {title} 岗位，想礼貌确认一下目前的招聘进度。我对该方向很感兴趣，如果近期方便的话期待与您进一步交流。"
        ),
    }
}

pub(crate) fn build_followup_chat_context(
    chat_messages: &[ChatMessageRecord],
    signal: Option<&SyncedJobSignal>,
) -> String {
    let recent_start = chat_messages.len().saturating_sub(8);
    let mut chat_context = format_chat_context(&chat_messages[recent_start..]);
    if chat_context.trim().is_empty() {
        if let Some(preview) = signal
            .and_then(|s| s.last_message_preview.as_deref())
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            chat_context = format!("最近同步消息预览：{preview}");
        }
    }
    if let Some(sig) = signal.filter(|s| s.unread_count == 0 && s.last_message_received != Some(true))
    {
        let read_note = if sig.hr_read {
            "对方已读状态：HR 已查看我方最近消息但尚未回复（请勿假设对方未看到，优先补充差异化亮点或给出低门槛切入点，避免生硬催促）。"
        } else if sig.last_message_received == Some(false) {
            "对方已读状态：我方最近消息对方尚未已读（可能被消息淹没，侧重简短礼貌重新触达并突出岗位匹配度）。"
        } else {
            ""
        };
        if !read_note.is_empty() {
            if chat_context.trim().is_empty() {
                chat_context = read_note.to_string();
            } else {
                chat_context = format!("{read_note}\n{chat_context}");
            }
        }
    }
    chat_context
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DraftFollowUpResult {
    pub text: String,
    pub used_llm: bool,
    pub source: String,
}

pub(crate) fn finalize_followup_result(
    fallback: String,
    llm_output: Option<&str>,
) -> DraftFollowUpResult {
    if let Some(draft) = llm_output.map(str::trim).filter(|text| {
        !text.is_empty()
            && !crate::agent::output::looks_like_refusal(text)
            && !crate::agent::output::has_placeholder(text)
    }) {
        DraftFollowUpResult {
            text: draft.to_string(),
            used_llm: true,
            source: "llm".to_string(),
        }
    } else {
        DraftFollowUpResult {
            text: fallback,
            used_llm: false,
            source: "template".to_string(),
        }
    }
}

pub(crate) async fn draft_followup_with_config(
    job: &JobDetail,
    style: &str,
    app_config: Option<&config::AppRuntimeConfig>,
) -> DraftFollowUpResult {
    let signal = sync_state_dao::get_signal(&job.id);
    let hr_read = signal
        .as_ref()
        .is_some_and(|s| s.hr_read && s.unread_count == 0 && s.last_message_received != Some(true));
    let fallback = render_followup_fallback(job, style);
    let fallback = if hr_read {
        render_followup_fallback_for_read_state(job, style, true)
    } else {
        fallback
    };
    let Some(app_config) = app_config.filter(|cfg| cfg.llm_active()) else {
        return finalize_followup_result(fallback, None);
    };

    let mut chat_messages = chat_message_dao::find_by_job_id(&job.id).unwrap_or_default();
    chat_messages.sort_by_key(|m| (m.time, m.mid));
    let chat_context = build_followup_chat_context(&chat_messages, signal.as_ref());

    let cleaned_jd: String = crate::job_description::clean_text(&job.detail, &job.platform)
        .chars()
        .take(1_500)
        .collect();
    let (resume_config, _) = resolve_job_profile_configs(job, app_config);
    let resume_summary: String = resume_config
        .resume_content
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .chars()
        .take(1_500)
        .collect();
    let (style_label, style_instruction) = followup_style_instruction(style);

    let task = crate::agent::tasks::FollowupDraftTask {
        style_label,
        style_instruction,
        company_name: &job.company_name,
        job_title: &job.title,
        salary: &job.salary,
        interview_at: job.interview_at.as_deref().unwrap_or(""),
        job_detail: &cleaned_jd,
        resume_summary: &resume_summary,
        chat_context: &chat_context,
    };
    let llm_output = crate::agent::run(&task, app_config)
        .await
        .ok()
        .map(|outcome| outcome.output);
    finalize_followup_result(fallback, llm_output.as_deref())
}

/// 严格只读：结合岗位 JD、简历与近期对话起草一条可直接复制使用的跟进消息（含来源标记），绝不自动发送。
#[tauri::command]
pub async fn draft_followup_result(
    app_handle: tauri::AppHandle,
    job_id: String,
    style: String,
) -> CommandResult<DraftFollowUpResult> {
    let job = match job_detail_dao::get_by_id(&job_id) {
        Ok(Some(job)) => job,
        Ok(None) => return CommandResult::err(format!("岗位不存在: {}", job_id)),
        Err(error) => return CommandResult::err(error.to_string()),
    };
    let app_config = config::load_app_config_inner(app_handle).ok();
    CommandResult::ok(draft_followup_with_config(&job, &style, app_config.as_ref()).await)
}

/// 严格只读：结合岗位 JD、简历与近期对话起草一条可直接复制使用的跟进消息，绝不自动发送。
#[tauri::command]
pub async fn draft_followup_message(
    app_handle: tauri::AppHandle,
    job_id: String,
    style: String,
) -> CommandResult<String> {
    let result = draft_followup_result(app_handle, job_id, style).await;
    if result.success {
        match result.data {
            Some(payload) => CommandResult::ok(payload.text),
            None => CommandResult::err("生成跟进草稿失败"),
        }
    } else {
        CommandResult {
            data: None,
            success: false,
            error: result.error,
        }
    }
}
