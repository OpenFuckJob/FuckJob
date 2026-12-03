use crate::command::base::CommandResult;
use crate::config;
use crate::dao::model::{
    ChatMessageRecord, InterviewJobAnalysis, InterviewPrepPack, InterviewRound, JobDetail,
    JobPipelineStage, OfferPackage,
};
use crate::dao::sync_state_dao::{self, PlatformSyncMeta, SyncedJobSignal};
use crate::dao::{
    analysis_dao, auto_reply_log_dao, chat_message_dao, decision_audit_dao, job_detail_dao,
    manual_review_dao, processed_job_dao,
};
use crate::error::AppError;
use crate::job_description::ParsedJobDescription;
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, TimeZone};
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
    match job_detail_dao::list() {
        Ok(list) => CommandResult::ok(list),
        Err(e) => CommandResult::err(e.to_string()),
    }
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

pub(crate) fn is_explicit_rejection(text: &str) -> bool {
    let normalized = text
        .to_lowercase()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();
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

/// 识别招聘方发来的强约面信号（面试邀约卡片或明确约面话术）。
pub(crate) fn is_interview_invite(text: &str) -> bool {
    if is_explicit_rejection(text) {
        return false;
    }
    let normalized = text
        .to_lowercase()
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();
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
pub(crate) fn extract_interview_hint_from_messages(
    messages: &[ChatMessageRecord],
) -> Option<ExtractedInterviewHint> {
    let mut incoming: Vec<&ChatMessageRecord> = messages
        .iter()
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
    build_job_list_items_with_signals(jobs, messages, &HashMap::new())
}

fn build_job_list_items_with_signals(
    jobs: Vec<JobDetail>,
    messages: Vec<ChatMessageRecord>,
    signals: &HashMap<String, SyncedJobSignal>,
) -> Vec<JobListItem> {
    let mut replied_job_ids = HashSet::new();
    let mut latest_rejected_at: HashMap<String, (i64, i64)> = HashMap::new();
    let mut latest_interview_at: HashMap<String, (i64, i64)> = HashMap::new();
    let mut latest_received_ts_by_job_id: HashMap<String, i64> = HashMap::new();
    let mut latest_messages_by_job_id: HashMap<String, ChatMessageRecord> = HashMap::new();
    let mut received_messages_by_job_id: HashMap<String, Vec<ChatMessageRecord>> = HashMap::new();

    for message in messages
        .into_iter()
        .filter(|message| !message.job_id.is_empty() && !message.text.trim().is_empty())
    {
        if message.received {
            replied_job_ids.insert(message.job_id.clone());
            received_messages_by_job_id
                .entry(message.job_id.clone())
                .or_default()
                .push(message.clone());
            let key = (message.time, message.mid);
            latest_received_ts_by_job_id
                .entry(message.job_id.clone())
                .and_modify(|ts| {
                    if message.time > *ts {
                        *ts = message.time;
                    }
                })
                .or_insert(message.time);
            if is_explicit_rejection(&message.text) {
                latest_rejected_at
                    .entry(message.job_id.clone())
                    .and_modify(|cur| {
                        if key > *cur {
                            *cur = key;
                        }
                    })
                    .or_insert(key);
            } else if is_interview_invite(&message.text) {
                latest_interview_at
                    .entry(message.job_id.clone())
                    .and_modify(|cur| {
                        if key > *cur {
                            *cur = key;
                        }
                    })
                    .or_insert(key);
            }
        }

        let should_replace = latest_messages_by_job_id
            .get(&message.job_id)
            .map(|current| (message.time, message.mid) > (current.time, current.mid))
            .unwrap_or(true);
        if should_replace {
            latest_messages_by_job_id.insert(message.job_id.clone(), message);
        }
    }

    let mut items = jobs.into_iter()
        .map(|job| {
            let signal = signals.get(&job.id);
            let unread_count = signal.map(|s| s.unread_count).unwrap_or(0);
            let signal_preview = signal
                .and_then(|s| s.last_message_preview.as_deref())
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let signal_received = signal.and_then(|s| s.last_message_received);
            let signal_replied = unread_count > 0 || signal_received == Some(true);
            let signal_rejected = signal.is_some_and(|s| s.rejected_by_platform)
                || (signal_replied && signal_preview.is_some_and(is_explicit_rejection));
            let signal_interview = signal.is_some_and(|s| s.interview_invited)
                || (signal_replied && signal_preview.is_some_and(is_interview_invite));

            let msg_latest = latest_messages_by_job_id.get(&job.id);
            let msg_ts = msg_latest.map(|m| m.time).unwrap_or(0);
            let sig_ts = signal.and_then(|s| s.last_message_at).unwrap_or(0);
            let latest_received_msg_ts = latest_received_ts_by_job_id
                .get(&job.id)
                .copied()
                .unwrap_or(0);
            let latest_signal_ts_ms = sig_ts.max(latest_received_msg_ts);

            let reject_key = match (latest_rejected_at.get(&job.id).copied(), signal_rejected) {
                (Some(m), true) => Some(m.max((sig_ts, 0))),
                (Some(m), false) => Some(m),
                (None, true) => Some((sig_ts, 0)),
                (None, false) => None,
            };
            let interview_key =
                match (latest_interview_at.get(&job.id).copied(), signal_interview) {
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
                    if replied_job_ids.contains(&job.id) || signal_replied {
                        CommunicationStatus::Replied
                    } else {
                        CommunicationStatus::NoReply
                    }
                }
            };

            let effective_stage = resolve_effective_stage(
                &job,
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
                let job_received = received_messages_by_job_id
                    .get(&job.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let msg_hint = extract_interview_hint_from_messages(job_received);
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
                job,
                communication_status,
                effective_stage,
                unread_count,
                platform_status_tag,
                latest_message,
                latest_message_at,
                latest_message_received,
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

        let stats = CompanyReplyStats {
            total_jobs,
            replied_jobs,
            rejected_jobs,
            reply_rate: replied_jobs as f64 * 100.0 / total_jobs as f64,
        };

        for &idx in indices {
            let mut siblings: Vec<CrossPlatformSibling> = entries
                .iter()
                .filter(|(other_idx, _)| *other_idx != idx)
                .map(|(_, sibling)| sibling.clone())
                .collect();
            siblings.sort_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then_with(|| left.id.cmp(&right.id))
            });
            items[idx].cross_platform_siblings = siblings;
            items[idx].company_reply_stats = Some(stats.clone());
        }
    }
}

#[tauri::command]
pub fn job_list_with_status() -> CommandResult<Vec<JobListItem>> {
    let result = (|| -> anyhow::Result<Vec<JobListItem>> {
        let jobs = job_detail_dao::list()?;
        let messages = chat_message_dao::list()?;
        let signals = sync_state_dao::list_signals();
        Ok(build_job_list_items_with_signals(jobs, messages, &signals))
    })();

    match result {
        Ok(list) => CommandResult::ok(list),
        Err(error) => CommandResult::err(error.to_string()),
    }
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
            vec![applied_job, offer_job],
            vec![],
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

        let items =
            super::build_job_list_items_with_signals(vec![dragged.clone()], vec![], &signals);
        assert_eq!(items[0].effective_stage, super::JobPipelineStage::Replied);

        // 10:30 收到更新的真实邀约消息，应自动推进回 InterviewScheduled
        let newer_ms = super::parse_local_datetime("2026-08-19 10:30:00")
            .unwrap()
            .timestamp_millis();
        signals.get_mut("j-drag-back").unwrap().last_message_at = Some(newer_ms);
        let items_after =
            super::build_job_list_items_with_signals(vec![dragged], vec![], &signals);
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
    fn csv_escape_guards_formula_injection_safely() {
        assert_eq!(super::csv_escape("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
        assert_eq!(super::csv_escape(" =1+1"), "' =1+1");
        assert_eq!(super::csv_escape("+SUM(A1:A2)"), "'+SUM(A1:A2)");
        assert_eq!(super::csv_escape("@SUM(1,2)"), "\"'@SUM(1,2)\"");
        assert_eq!(super::csv_escape("\t=1+1"), "'\t=1+1");
        assert_eq!(super::csv_escape("-2+3"), "'-2+3");
        // 普通短横线占位符和纯负数不应被误加引号
        assert_eq!(super::csv_escape("-"), "-");
        assert_eq!(super::csv_escape("-42.5"), "-42.5");
        assert_eq!(super::csv_escape("25-40K"), "25-40K");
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

        let by_profile = super::build_attribution(
            &job_refs,
            &msg_refs,
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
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
                        stage: Option<super::JobPipelineStage>| {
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
            make_job("j2", "Rust 后端", "Rust", "llm", "40-60K", Some(super::JobPipelineStage::Interviewing)),
            make_job("j3", "Rust 后端", "Rust", "llm", "15-25K", None),
            make_job("j4", "Rust 后端", "Rust", "llm", "10-14K", None),
            make_job("j5", "Go 后端", "Go", "static", "面议", None),
            make_job("j6", "Go 后端", "Go", "static", "20-30K", None),
            make_job("j7", "Go 后端", "Go", "static", "30-45K", None),
        ];

        let mut signals = std::collections::HashMap::new();
        // j1: 零点击同步检测到约面邀请（无 ChatMessageRecord，仅靠 SyncedJobSignal）
        signals.insert(
            "j1".to_string(),
            super::SyncedJobSignal {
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
            super::SyncedJobSignal {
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
                super::SyncedJobSignal {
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

        let overview = super::build_job_search_overview_from(
            &jobs,
            &[],
            &[],
            &signals,
            30,
            80,
            now,
        );

        assert_eq!(overview.metrics.total_jobs, 7);
        assert_eq!(overview.metrics.communicated_jobs, 7);
        assert_eq!(overview.metrics.replied_jobs, 3);
        assert_eq!(overview.metrics.interview_jobs, 2);
        assert!((overview.metrics.reply_rate - (300.0 / 7.0)).abs() < 0.01);
        assert!((overview.metrics.interview_rate - (200.0 / 7.0)).abs() < 0.01);

        // query_attribution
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

        // greet_mode_attribution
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

        // salary_band_attribution 按区间顺序覆盖全部 5 个档位
        let band_labels: Vec<&str> = overview
            .salary_band_attribution
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            band_labels,
            vec!["15K以下", "15-25K", "25-40K", "40K以上", "其他/面议"]
        );

        // insight_summary 样本数均 >= 3，应输出可行动洞察
        let insight = overview.insight_summary.expect("应生成洞察摘要");
        assert!(insight.contains("75%"));

        // 零点击同步对话也应进入 active_conversations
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
        let overview = super::build_job_search_overview_from(
            &[a, b],
            &[],
            &[],
            &std::collections::HashMap::new(),
            30,
            80,
            now,
        );
        assert!(overview.insight_summary.is_none());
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
    }

    #[test]
    fn exports_csv_with_bom_and_markdown_with_notes_and_jd() {
        let mut record = job("boss-export-1");
        record.title = "Rust 工程师, 后端".into();
        record.company_name = "星辰\"科技\"".into();
        record.salary = "25-40K".into();
        record.detail = "负责核心分布式系统研发".into();
        record.pipeline_stage = Some(super::JobPipelineStage::InterviewScheduled);
        record.interview_at = Some("2026-08-25 14:30".into());
        record.notes = Some("一面问 tokio 调度".into());

        let items = build_job_list_items(
            vec![record],
            vec![message("boss-export-1", 1, true, "周二下午两点方便面试吗？", 100)],
        );
        let mut scores = std::collections::HashMap::new();
        scores.insert("boss-export-1", 92u8);

        let csv = super::render_jobs_csv(&items, &scores);
        assert!(csv.starts_with('\u{FEFF}'));
        assert!(csv.contains("\"Rust 工程师, 后端\""));
        assert!(csv.contains("\"星辰\"\"科技\"\"\""));
        assert!(csv.contains("已约面"));
        assert!(csv.contains("92"));

        let md = super::render_jobs_markdown(&items, &scores);
        assert!(md.contains("## Rust 工程师, 后端 — 星辰\"科技\""));
        assert!(md.contains("一面问 tokio 调度"));
        assert!(md.contains("负责核心分布式系统研发"));
        assert!(md.contains("92 分"));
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
    fn overview_days_zero_includes_all_time_jobs_with_zeroed_previous_metrics() {
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let mut ancient = job("ancient-1");
        ancient.created_at = "2024-01-10 09:00:00".into();
        ancient.updated_at = "2024-01-11 10:00:00".into();
        ancient.is_reply = true;
        ancient.is_send_resume = true;
        ancient.resume_sent_at = Some("2024-01-10 09:05:00".into());

        let mut recent = job("recent-1");
        recent.created_at = "2026-12-01 12:00:00".into();
        recent.updated_at = "2026-12-01 12:00:00".into();

        let overview = super::build_job_search_overview_from(
            &[ancient, recent],
            &[],
            &[],
            &std::collections::HashMap::new(),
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
        // now = 2026-12-02 15:00:00, days = 7:
        // current window = [2026-11-26 00:00:00, 2026-12-03 00:00:00) (exact 7 days)
        // previous window = [2026-11-19 00:00:00, 2026-11-26 00:00:00) (exact 7 days)
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let prev_boundary_ts = super::parse_local_datetime("2026-11-25 23:59:59")
            .unwrap()
            .timestamp_millis();
        let prev_mid_ts = super::parse_local_datetime("2026-11-22 10:00:00")
            .unwrap()
            .timestamp_millis();
        let curr_ts = super::parse_local_datetime("2026-12-01 14:00:00")
            .unwrap()
            .timestamp_millis();

        // 1. Boundary job created on 2026-11-25 23:59:59: must be in PREVIOUS, not stretched into CURRENT.
        //    Then today (2026-12-01) it gets a reply, interview invite, signal, and resume send.
        //    NONE of those current-window events may leak into previous_metrics!
        let mut leaked_candidate = job("j-boundary");
        leaked_candidate.created_at = "2026-11-25 23:59:59".into();
        leaked_candidate.updated_at = "2026-12-01 14:00:00".into();
        leaked_candidate.is_reply = true;
        leaked_candidate.is_send_resume = true;
        leaked_candidate.resume_sent_at = Some("2026-12-01 14:05:00".into());
        leaked_candidate.pipeline_stage = Some(super::JobPipelineStage::Interviewing);

        // 2. Truly replied & interviewed job strictly inside previous window (2026-11-22)
        let mut prev_replied = job("j-prev-only");
        prev_replied.created_at = "2026-11-21 09:00:00".into();
        prev_replied.updated_at = "2026-11-22 10:00:00".into();
        prev_replied.is_reply = true;
        prev_replied.is_send_resume = true;
        prev_replied.resume_sent_at = Some("2026-11-21 09:10:00".into());

        // 3. Job created on 2026-11-26 00:00:00: strictly in CURRENT only (not in PREVIOUS)
        let mut curr_start_job = job("j-curr-start");
        curr_start_job.created_at = "2026-11-26 00:00:00".into();
        curr_start_job.updated_at = "2026-11-26 00:00:00".into();

        let messages = vec![
            // Outgoing greet for j-boundary inside previous window (communicated, NOT replied)
            message("j-boundary", 1, false, "您好，对岗位很感兴趣", prev_boundary_ts),
            // Current-window reply + interview invite for j-boundary
            message("j-boundary", 2, true, "您好，邀请您参加明天视频面试", curr_ts),
            // Previous-window reply for j-prev-only
            message("j-prev-only", 3, true, "可以聊聊吗", prev_mid_ts),
        ];

        let mut signals = std::collections::HashMap::new();
        signals.insert(
            "j-boundary".to_string(),
            super::SyncedJobSignal {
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

        let overview = super::build_job_search_overview_from(
            &[leaked_candidate, prev_replied, curr_start_job],
            &messages,
            &[],
            &signals,
            7,
            80,
            now,
        );

        // Previous window has j-boundary (communicated only, 0 reply, 0 interview, 0 resume_sent)
        // and j-prev-only (communicated + replied + resume_sent, 0 interview).
        assert_eq!(overview.previous_metrics.total_jobs, 2);
        assert_eq!(overview.previous_metrics.communicated_jobs, 2);
        assert_eq!(overview.previous_metrics.replied_jobs, 1);
        assert_eq!(overview.previous_metrics.interview_jobs, 0);
        assert_eq!(overview.previous_metrics.resume_sent_jobs, 1);
        assert!((overview.previous_metrics.reply_rate - 50.0).abs() < 0.01);

        // Current window has j-boundary (replied + interviewed + resume_sent) + j-curr-start.
        assert_eq!(overview.metrics.total_jobs, 2);
        assert_eq!(overview.metrics.communicated_jobs, 1);
        assert_eq!(overview.metrics.replied_jobs, 1);
        assert_eq!(overview.metrics.interview_jobs, 1);
        assert_eq!(overview.metrics.resume_sent_jobs, 1);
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
    fn exports_csv_and_markdown_include_interview_rounds_and_offer_package_with_formula_guard() {
        use crate::dao::model::{InterviewRound, OfferPackage};

        let mut record = job("boss-rich-export");
        record.title = "高级 Rust 工程师".into();
        record.company_name = "星辰科技".into();
        record.salary = "35-50K".into();
        record.pipeline_stage = Some(super::JobPipelineStage::Offer);
        record.interview_rounds = vec![
            InterviewRound {
                id: "r1".into(),
                round_name: "技术一面".into(),
                scheduled_at: Some("2026-12-01 14:00".into()),
                interviewer: Some("张工".into()),
                meeting_link: Some("https://meeting.tencent.com/dm/123".into()),
                outcome: Some("passed".into()),
                notes: Some("=SUM(A1)".into()),
            },
            InterviewRound {
                id: "r2".into(),
                round_name: "HR面".into(),
                scheduled_at: Some("2026-12-03 16:00".into()),
                interviewer: None,
                meeting_link: None,
                outcome: Some("scheduled".into()),
                notes: None,
            },
        ];
        record.offer_package = Some(OfferPackage {
            base_monthly_k: Some(40.0),
            months: Some(15.0),
            bonus_note: Some("绩效 2-4 个月".into()),
            equity_note: Some("期权 10 万".into()),
            sign_on_note: Some("3 万".into()),
            commute_note: Some("地铁 30 分钟".into()),
            deadline: Some("2026-12-10".into()),
        });

        let items = build_job_list_items(vec![record], vec![]);
        let scores = std::collections::HashMap::new();

        let csv = super::render_jobs_csv(&items, &scores);
        let header_line = csv.lines().next().unwrap();
        assert!(header_line.ends_with(",面试轮次,Offer方案"));
        assert_eq!(header_line.split(',').count(), 17);
        assert!(csv.contains("技术一面(通过) @ 2026-12-01 14:00"));
        assert!(csv.contains("复盘:=SUM(A1)"));
        assert!(csv.contains("40.0K*15.0薪(约60.0万/年)"));
        assert!(csv.contains("截止:2026-12-10"));

        // Standalone formula-leading round note at the beginning of the cell gets csv_escape guard
        let mut formula_record = job("boss-formula-round");
        formula_record.interview_rounds = vec![InterviewRound {
            id: "rf".into(),
            round_name: "=CMD()".into(),
            ..Default::default()
        }];
        let formula_items = build_job_list_items(vec![formula_record], vec![]);
        let formula_csv = super::render_jobs_csv(&formula_items, &scores);
        assert!(formula_csv.contains("'=CMD()"));

        let md = super::render_jobs_markdown(&items, &scores);
        assert!(md.contains("### 面试轮次"));
        assert!(md.contains("**技术一面** · 通过 · 2026-12-01 14:00"));
        assert!(md.contains("复盘：=SUM(A1)"));
        assert!(md.contains("### Offer 方案"));
        assert!(md.contains("40.0K × 15.0 薪（约 60.0 万/年）"));
        assert!(md.contains("**截止日期**：2026-12-10"));
    }

    #[test]
    fn export_jobs_to_file_validates_path_and_writes_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = vec![job("exp-1"), job("exp-2")];

        // Rejects format/extension mismatch, traversal, NUL, and unsupported formats
        assert!(super::export_jobs_to_file(
            &dir.path().join("bad.md").to_string_lossy(),
            "csv",
            jobs.clone(),
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            None,
        )
        .is_err());
        assert!(super::export_jobs_to_file(
            &dir.path().join("bad.csv").to_string_lossy(),
            "markdown",
            jobs.clone(),
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            None,
        )
        .is_err());
        assert!(super::export_jobs_to_file(
            "../escape.csv",
            "csv",
            jobs.clone(),
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            None,
        )
        .is_err());
        assert!(super::export_jobs_to_file(
            "/tmp/bad\0.csv",
            "csv",
            jobs.clone(),
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            None,
        )
        .is_err());

        // Creates nested parent directory, filters job_ids, leaves zero .tmp files
        let target = dir.path().join("nested").join("jobs.csv");
        let count = super::export_jobs_to_file(
            &target.to_string_lossy(),
            "csv",
            jobs,
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            Some(vec!["exp-2".into()]),
        )
        .unwrap();
        assert_eq!(count, 1);
        let written = std::fs::read_to_string(&target).unwrap();
        assert!(written.starts_with('\u{FEFF}'));
        assert!(written.contains("exp-2 title"));
        assert!(!written.contains("exp-1 title"));

        let leftover_tmps: Vec<_> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".tmp"))
            })
            .collect();
        assert!(leftover_tmps.is_empty());

        // T2-CF18-03: empty path and unsupported format ("xlsx") rejected without writing files
        let before_entries = std::fs::read_dir(dir.path()).unwrap().count();
        assert!(super::export_jobs_to_file(
            "",
            "csv",
            vec![job("exp-empty")],
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            None,
        )
        .is_err());
        assert!(super::export_jobs_to_file(
            &dir.path().join("bad.xlsx").to_string_lossy(),
            "xlsx",
            vec![job("exp-xlsx")],
            vec![],
            &std::collections::HashMap::new(),
            vec![],
            None,
        )
        .is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), before_entries);
    }

    #[test]
    fn render_jobs_csv_neutralizes_full_adversarial_formula_matrix_and_preserves_negative_numbers() {
        // T2-CF18-04
        let payloads = [
            ("=HYPERLINK(\"http://x\")", "'=HYPERLINK(\"\"http://x\"\")"),
            ("+SUM(A1)", "'+SUM(A1)"),
            ("-@SUM(1)", "'-@SUM(1)"),
            ("@IMP", "'@IMP"),
            ("\t=1", "'\t=1"),
            ("\r=1", "'=1"),
        ];
        let mut records = Vec::new();
        for (idx, (title, _)) in payloads.iter().enumerate() {
            let mut rec = job(&format!("adv-{idx}"));
            rec.title = (*title).to_string();
            rec.notes = Some(format!("quote \"inside\" {title}"));
            rec.salary = "-12.5".to_string();
            records.push(rec);
        }
        let items = build_job_list_items(records, vec![]);
        let csv = super::render_jobs_csv(&items, &std::collections::HashMap::new());
        assert!(csv.starts_with('\u{FEFF}'));
        for (_, expected_cell_fragment) in payloads {
            assert!(
                csv.contains(expected_cell_fragment),
                "missing escaped fragment {expected_cell_fragment} in CSV:\n{csv}"
            );
        }
        // Pure negative decimal must NOT be prefixed with apostrophe
        assert!(csv.contains(",-12.5,"));
        assert!(!csv.contains(",'-12.5,"));
        // Embedded double quotes doubled
        assert!(csv.contains("quote \"\"inside\"\""));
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
    fn overview_handles_empty_db_missing_labels_sort_order_threshold_and_parse_error_exclusion() {
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();

        // T2-CF17-01: Empty DB -> zeroed rates, no NaN
        let empty = super::build_job_search_overview_from(
            &[],
            &[],
            &[],
            &std::collections::HashMap::new(),
            30,
            80,
            now,
        );
        assert_eq!(empty.metrics.total_jobs, 0);
        assert_eq!(empty.metrics.reply_rate, 0.0);
        assert_eq!(empty.metrics.interview_rate, 0.0);
        assert!(!empty.metrics.reply_rate.is_nan());
        assert!(!empty.metrics.interview_rate.is_nan());
        assert!(empty.profile_attribution.is_empty());
        assert!(empty.active_conversations.is_empty());

        // T2-CF17-02 & T1-CF17-04 & T1-CF17-05 & T2-CF17-04 & T3-21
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

        let t1 = super::parse_local_datetime("2026-12-02 10:05:00")
            .unwrap()
            .timestamp_millis();
        let t2 = super::parse_local_datetime("2026-12-02 11:05:00")
            .unwrap()
            .timestamp_millis();
        let t3 = super::parse_local_datetime("2026-12-02 12:05:00")
            .unwrap()
            .timestamp_millis();
        let messages = vec![
            message("j-1", 1, false, "hi 1", t1),
            message("j-2", 2, true, "hi 2", t2),
            message("j-3", 3, true, "hi 3", t3),
        ];

        let make_analysis = |id: &str, score: u8, parse_error: Option<&str>| {
            crate::dao::model::InterviewJobAnalysis {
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
            }
        };

        let analyses = vec![
            make_analysis("j-1", 80, None),
            make_analysis("j-2", 90, None),
            make_analysis("j-3", 95, Some("bad json")),
        ];

        let ov85 = super::build_job_search_overview_from(
            &[j1.clone(), j2.clone(), j3.clone()],
            &messages,
            &analyses,
            &std::collections::HashMap::new(),
            30,
            85,
            now,
        );
        // Fallback labels for missing profile/query/greet_mode/negotiable salary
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

        // T1-CF17-05: active_conversations sorted newest-first (j-3, j-2, j-1)
        let conv_ids: Vec<&str> = ov85
            .active_conversations
            .iter()
            .map(|c| c.job_id.as_str())
            .collect();
        assert_eq!(conv_ids, vec!["j-3", "j-2", "j-1"]);

        // T1-CF17-04 & T2-CF17-04: j-3 has parse_error: Some("bad json") so excluded from analyzed_jobs & high_match_jobs;
        // j-2 (90 >= 85) included; j-1 (80 < 85) excluded.
        assert_eq!(ov85.metrics.high_match_jobs, 1);
        assert_eq!(ov85.metrics.analyzed_jobs, 2);

        // T3-21: raising threshold to 92 excludes j-2 (90)
        let ov92 = super::build_job_search_overview_from(
            &[j1.clone(), j2.clone(), j3.clone()],
            &messages,
            &analyses,
            &std::collections::HashMap::new(),
            30,
            92,
            now,
        );
        assert_eq!(ov92.metrics.high_match_jobs, 0);

        // T2-CF17-03: large days (10000) computes without panic or overflow
        let ov_large = super::build_job_search_overview_from(
            &[j1, j2, j3],
            &messages,
            &analyses,
            &std::collections::HashMap::new(),
            10_000,
            85,
            now,
        );
        assert_eq!(ov_large.metrics.total_jobs, 3);
        assert!(ov_large.greet_variant_attribution.is_empty());
    }

    fn audit_record(id: &str, outcome: &str, category: &str) -> crate::dao::decision_audit_dao::DecisionAuditRecord {
        crate::dao::decision_audit_dao::DecisionAuditRecord {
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
    fn overview_greet_variant_attribution_separates_default_and_triggers_promote_variant() {
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let ts = super::parse_local_datetime("2026-12-02 11:00:00")
            .unwrap()
            .timestamp_millis();

        let mut jobs = Vec::new();
        let mut messages = Vec::new();
        let mut mid = 1i64;

        // 变体 A「成果导向」：4 次沟通，3 次回复（75%）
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

        // 变体 B「技术细节」：4 次沟通，1 次回复（25%）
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

        // 历史未标记变体的岗位（即使数量最多，也应归到末尾「默认开场白」且不参与优胜晋级）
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

        let overview = super::build_job_search_overview_from_with_audit(
            &jobs,
            &messages,
            &[],
            &std::collections::HashMap::new(),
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
        let now = super::parse_local_datetime("2026-12-02 15:00:00").unwrap();
        let ts = super::parse_local_datetime("2026-12-02 11:00:00")
            .unwrap()
            .timestamp_millis();

        // 场景一：pause_query + lower_threshold（且同时触发 promote_variant 验证上限 3 条）
        let mut jobs = Vec::new();
        let mut messages = Vec::new();
        let mut mid = 1i64;

        // 5 个「冷门词」沟通且 0 回复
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
        // 另一个零回复冷词（用于验证最多 3 条建议的上限）
        for i in 0..5 {
            let mut item = job(&format!("cold2-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("次冷门词".into());
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            jobs.push(item);
        }
        // 3 个「Rust 架构」沟通且全部回复（同时作为变体「直击痛点」优胜组）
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

        // 10 条跳过审计中有 5 条 AI 跳过（50% >= 45%），外加 4 条 greeted 不应干扰分母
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

        let ov_lower = super::build_job_search_overview_from_with_audit(
            &jobs,
            &messages,
            &[],
            &std::collections::HashMap::new(),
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

        // 场景二：communicated_jobs >= 10、reply_rate < 8% 且 AI 跳过偏低 -> 触发 raise_threshold
        let mut low_reply_jobs = Vec::new();
        let mut low_reply_msgs = Vec::new();
        for i in 0..15 {
            let mut item = job(&format!("low-{i}"));
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.search_query = Some("泛匹配词".into());
            low_reply_msgs.push(message(&item.id, (i + 1) as i64, false, "您好", ts));
            if i == 0 {
                // 1/15 = 6.67% < 8%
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

        let ov_raise = super::build_job_search_overview_from_with_audit(
            &low_reply_jobs,
            &low_reply_msgs,
            &[],
            &std::collections::HashMap::new(),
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

        // 场景三：无任何回复时不误触 pause_query，变体差距不足 10 个百分点不误触 promote_variant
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
        let ov_quiet = super::build_job_search_overview_from_with_audit(
            &no_reply_jobs,
            &no_reply_msgs,
            &[],
            &std::collections::HashMap::new(),
            &audit_high_ai[..5], // 仅 5 条跳过 (< 10)，不应触发 lower_threshold
            30,
            80,
            now,
        );
        assert!(ov_quiet.recommendations.is_empty());
    }
}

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
pub fn job_search_overview(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
) -> CommandResult<JobSearchOverview> {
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

    match build_job_search_overview(days.unwrap_or(30).clamp(0, 365), high_match_score) {
        Ok(overview) => CommandResult::ok(overview),
        Err(error) => CommandResult::err(error.to_string()),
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

fn is_interview_stage(stage: JobPipelineStage) -> bool {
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

fn compute_effective_stages(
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

            let reject_key = match (latest_rejected_at.get(job.id.as_str()).copied(), signal_rejected)
            {
                (Some(m), true) => Some(m.max((sig_ts, 0))),
                (Some(m), false) => Some(m),
                (None, true) => Some((sig_ts, 0)),
                (None, false) => None,
            };
            let interview_key =
                match (latest_interview_at.get(job.id.as_str()).copied(), signal_interview) {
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
fn platform_label(job: &JobDetail) -> &'static str {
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

fn build_attribution<F>(
    jobs: &[&JobDetail],
    messages: &[&ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
    effective_stages: &HashMap<String, JobPipelineStage>,
    label_of: F,
) -> Vec<OverviewAttribution>
where
    F: Fn(&JobDetail) -> String,
{
    let message_job_ids: HashSet<&str> = messages
        .iter()
        .map(|message| message.job_id.as_str())
        .collect();
    let received_job_ids: HashSet<&str> = messages
        .iter()
        .filter(|message| message.received)
        .map(|message| message.job_id.as_str())
        .collect();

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

fn build_job_search_overview(
    days: u32,
    high_match_score: u8,
) -> anyhow::Result<JobSearchOverview> {
    let jobs = job_detail_dao::list()?;
    let messages = chat_message_dao::list()?;
    let analyses = analysis_dao::list()?;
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
fn build_job_search_overview_from(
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
fn build_job_search_overview_from_with_audit(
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
    let profile_attribution = build_attribution(
        &current.jobs,
        &current.messages,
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
        &current.messages,
        &current.signals,
        &current.effective_stages,
        |job| platform_label(job).to_string(),
    );
    let query_attribution = build_attribution(
        &current.jobs,
        &current.messages,
        &current.signals,
        &current.effective_stages,
        |job| {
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
        &current.messages,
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
            &current.messages,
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
        &current.messages,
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
    if stage == JobPipelineStage::Rejected {
        for job in &updated {
            crate::dao::company_history_dao::mark_rejected_in(
                history_store,
                &job.id,
                &job.company_name,
                normalized_job_platform(job),
                &job.title,
                now_ms,
            )?;
        }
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
            if stage == JobPipelineStage::Rejected {
                let now_ms = chrono::Utc::now().timestamp_millis();
                for job in &updated {
                    let _ = crate::dao::company_history_dao::mark_rejected(
                        &job.id,
                        &job.company_name,
                        normalized_job_platform(job),
                        &job.title,
                        now_ms,
                    );
                }
            }
            CommandResult::ok(updated.len())
        }
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn job_archive_stale(stale_days: Option<u32>) -> CommandResult<usize> {
    let result = (|| -> anyhow::Result<usize> {
        let jobs = job_detail_dao::list()?;
        let messages = chat_message_dao::list().unwrap_or_default();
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
        let jobs = job_detail_dao::list()?;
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

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct TodayGreetCounts {
    pub boss: u32,
    pub liepin: u32,
    pub job51: u32,
}

#[tauri::command]
pub fn job_today_greet_counts() -> CommandResult<TodayGreetCounts> {
    let result = (|| -> anyhow::Result<TodayGreetCounts> {
        let jobs = job_detail_dao::list()?;
        let today = Local::now().format("%Y-%m-%d").to_string();
        Ok(TodayGreetCounts {
            boss: job_detail_dao::count_jobs_on_date_for_platform(&jobs, "boss", &today),
            liepin: job_detail_dao::count_jobs_on_date_for_platform(&jobs, "liepin", &today),
            job51: job_detail_dao::count_jobs_on_date_for_platform(&jobs, "51job", &today),
        })
    })();
    match result {
        Ok(counts) => CommandResult::ok(counts),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

fn pipeline_stage_label(item: &JobListItem) -> &'static str {
    match item.effective_stage {
        JobPipelineStage::Pending => "已打招呼",
        JobPipelineStage::Applied => "已发简历",
        JobPipelineStage::Replied => "HR 已回复",
        JobPipelineStage::InterviewScheduled => "已约面",
        JobPipelineStage::Interviewing => "面试中",
        JobPipelineStage::Offer => "已拿 Offer",
        JobPipelineStage::Rejected => "已婉拒",
        JobPipelineStage::Archived => "已归档",
    }
}

fn communication_status_label(status: CommunicationStatus) -> &'static str {
    match status {
        CommunicationStatus::InterviewInvited => "收到面试邀约",
        CommunicationStatus::Replied => "对方已回复",
        CommunicationStatus::Rejected => "明确婉拒",
        CommunicationStatus::NoReply => "暂无回复",
    }
}

fn needs_csv_formula_guard(value: &str) -> bool {
    let trimmed = value.trim_start_matches(' ');
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    match first {
        '=' | '+' | '@' | '\t' => true,
        '-' => {
            let rest = &trimmed[1..];
            !rest.is_empty()
                && !(rest.chars().any(|c| c.is_ascii_digit())
                    && rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
        }
        _ => false,
    }
}

fn format_round_outcome(outcome: Option<&str>) -> Option<&'static str> {
    match outcome.map(str::trim) {
        Some("scheduled") => Some("待进行"),
        Some("passed") => Some("通过"),
        Some("rejected") => Some("未通过"),
        Some("pending") => Some("待定"),
        _ => None,
    }
}

fn format_interview_rounds_summary(rounds: &[InterviewRound]) -> String {
    rounds
        .iter()
        .filter_map(|round| {
            let name = round.round_name.trim();
            let scheduled = round
                .scheduled_at
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let interviewer = round
                .interviewer
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let link = round
                .meeting_link
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let notes = round
                .notes
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let outcome = format_round_outcome(round.outcome.as_deref());
            if name.is_empty()
                && scheduled.is_none()
                && interviewer.is_none()
                && link.is_none()
                && notes.is_none()
                && outcome.is_none()
            {
                return None;
            }
            let mut header = if name.is_empty() {
                "面试轮次".to_string()
            } else {
                name.to_string()
            };
            if let Some(outcome) = outcome {
                header.push_str(&format!("({outcome})"));
            }
            if let Some(scheduled) = scheduled {
                header.push_str(&format!(" @ {scheduled}"));
            }
            let mut details = vec![header];
            if let Some(interviewer) = interviewer {
                details.push(format!("面试官:{interviewer}"));
            }
            if let Some(link) = link {
                details.push(format!("链接:{link}"));
            }
            if let Some(notes) = notes {
                details.push(format!("复盘:{notes}"));
            }
            Some(details.join(" | "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn format_offer_package_summary(offer: &OfferPackage) -> String {
    let mut parts = Vec::new();
    let base = offer.base_monthly_k.filter(|v| v.is_finite() && *v > 0.0);
    let months = offer.months.filter(|v| v.is_finite() && *v > 0.0);
    match (base, months) {
        (Some(b), Some(m)) => {
            let annual = (b * m) / 10.0;
            parts.push(format!("{b:.1}K*{m:.1}薪(约{annual:.1}万/年)"));
        }
        (Some(b), None) => parts.push(format!("月薪{b:.1}K")),
        (None, Some(m)) => parts.push(format!("{m:.1}薪")),
        (None, None) => {}
    }
    if let Some(v) = offer
        .bonus_note
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(format!("奖金:{v}"));
    }
    if let Some(v) = offer
        .equity_note
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(format!("期权:{v}"));
    }
    if let Some(v) = offer
        .sign_on_note
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(format!("签字费:{v}"));
    }
    if let Some(v) = offer
        .commute_note
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(format!("通勤:{v}"));
    }
    if let Some(v) = offer
        .deadline
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(format!("截止:{v}"));
    }
    parts.join("; ")
}

fn csv_escape(field: &str) -> String {
    let sanitized = field.replace('\r', "");
    let guarded = if needs_csv_formula_guard(&sanitized) {
        format!("'{sanitized}")
    } else {
        sanitized
    };
    if guarded.contains([',', '"', '\n']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn render_jobs_csv(
    items: &[JobListItem],
    scores_by_job_id: &HashMap<&str, u8>,
) -> String {
    // 加上 UTF-8 BOM，Windows Excel 直接双击打开也不会乱码
    let mut out = String::from("\u{FEFF}平台,岗位名称,公司名称,薪资,城市,求职方案,推进阶段,沟通状态,AI匹配度,已投简历,面试时间,面试笔记,最新消息,原始链接,创建时间,面试轮次,Offer方案\n");
    for item in items {
        let score = scores_by_job_id
            .get(item.job.id.as_str())
            .map(|value| value.to_string())
            .unwrap_or_default();
        let rounds_summary = format_interview_rounds_summary(&item.job.interview_rounds);
        let offer_summary = item
            .job
            .offer_package
            .as_ref()
            .map(format_offer_package_summary)
            .unwrap_or_default();
        let row = [
            platform_label(&item.job),
            item.job.title.as_str(),
            item.job.company_name.as_str(),
            item.job.salary.as_str(),
            item.job.location.as_deref().unwrap_or(""),
            item.job.profile_name.as_deref().unwrap_or(""),
            pipeline_stage_label(item),
            communication_status_label(item.communication_status),
            score.as_str(),
            if item.job.is_send_resume { "是" } else { "否" },
            item.job.interview_at.as_deref().unwrap_or(""),
            item.job.notes.as_deref().unwrap_or(""),
            item.latest_message.as_deref().unwrap_or(""),
            item.job.source_url.as_deref().unwrap_or(""),
            item.job.created_at.as_str(),
            rounds_summary.as_str(),
            offer_summary.as_str(),
        ];
        let line = row
            .iter()
            .map(|cell| csv_escape(cell))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn render_jobs_markdown(
    items: &[JobListItem],
    scores_by_job_id: &HashMap<&str, u8>,
) -> String {
    let exported_at = Local::now().format("%Y-%m-%d %H:%M").to_string();
    let mut out = format!(
        "# OfferFlow 投递与面试追踪导出\n\n> 导出时间：{exported_at} · 共 {} 条岗位\n\n",
        items.len()
    );
    for item in items {
        let score = scores_by_job_id
            .get(item.job.id.as_str())
            .map(|value| format!("{value} 分"))
            .unwrap_or_else(|| "未分析".to_string());
        out.push_str(&format!(
            "## {} — {}\n\n",
            item.job.title.trim(),
            item.job.company_name.trim()
        ));
        out.push_str(&format!("- **平台**：{}\n", platform_label(&item.job)));
        out.push_str(&format!("- **薪资**：{}\n", item.job.salary.trim()));
        if let Some(location) = item.job.location.as_deref().filter(|v| !v.trim().is_empty()) {
            out.push_str(&format!("- **城市**：{}\n", location.trim()));
        }
        if let Some(profile) = item
            .job
            .profile_name
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            out.push_str(&format!("- **求职方案**：{}\n", profile.trim()));
        }
        out.push_str(&format!("- **推进阶段**：{}\n", pipeline_stage_label(item)));
        out.push_str(&format!(
            "- **沟通状态**：{}\n",
            communication_status_label(item.communication_status)
        ));
        out.push_str(&format!("- **AI 匹配度**：{score}\n"));
        out.push_str(&format!(
            "- **已投简历**：{}\n",
            if item.job.is_send_resume { "是" } else { "否" }
        ));
        if let Some(interview_at) = item
            .job
            .interview_at
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            out.push_str(&format!("- **面试时间**：{}\n", interview_at.trim()));
        }
        if let Some(url) = item
            .job
            .source_url
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            out.push_str(&format!("- **原始链接**：{url}\n"));
        }
        if let Some(latest) = item
            .latest_message
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            out.push_str(&format!("- **最新消息**：{}\n", latest.trim()));
        }
        if let Some(notes) = item.job.notes.as_deref().filter(|v| !v.trim().is_empty()) {
            out.push_str(&format!("\n### 面试笔记\n\n{}\n", notes.trim()));
        }
        if !item.job.interview_rounds.is_empty() {
            let mut rounds_md = String::new();
            for round in &item.job.interview_rounds {
                let name = if round.round_name.trim().is_empty() {
                    "面试轮次"
                } else {
                    round.round_name.trim()
                };
                let mut headline = vec![format!("**{name}**")];
                if let Some(outcome) = format_round_outcome(round.outcome.as_deref()) {
                    headline.push(outcome.to_string());
                }
                if let Some(scheduled) = round
                    .scheduled_at
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    headline.push(scheduled.to_string());
                }
                if let Some(interviewer) = round
                    .interviewer
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    headline.push(format!("面试官：{interviewer}"));
                }
                if let Some(link) = round
                    .meeting_link
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    headline.push(format!("会议链接：{link}"));
                }
                rounds_md.push_str(&format!("- {}\n", headline.join(" · ")));
                if let Some(notes) = round
                    .notes
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    rounds_md.push_str(&format!("  - 复盘：{notes}\n"));
                }
            }
            if !rounds_md.is_empty() {
                out.push_str("\n### 面试轮次\n\n");
                out.push_str(&rounds_md);
            }
        }
        if let Some(offer) = item.job.offer_package.as_ref() {
            let mut offer_lines = Vec::new();
            let base = offer.base_monthly_k.filter(|v| v.is_finite() && *v > 0.0);
            let months = offer.months.filter(|v| v.is_finite() && *v > 0.0);
            match (base, months) {
                (Some(b), Some(m)) => {
                    let annual = (b * m) / 10.0;
                    offer_lines.push(format!(
                        "- **薪资结构**：{b:.1}K × {m:.1} 薪（约 {annual:.1} 万/年）"
                    ));
                }
                (Some(b), None) => offer_lines.push(format!("- **月薪**：{b:.1}K")),
                (None, Some(m)) => offer_lines.push(format!("- **薪资月数**：{m:.1} 薪")),
                (None, None) => {}
            }
            if let Some(v) = offer
                .bonus_note
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                offer_lines.push(format!("- **年终/绩效**：{v}"));
            }
            if let Some(v) = offer
                .equity_note
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                offer_lines.push(format!("- **期权/股票**：{v}"));
            }
            if let Some(v) = offer
                .sign_on_note
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                offer_lines.push(format!("- **签字费**：{v}"));
            }
            if let Some(v) = offer
                .commute_note
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                offer_lines.push(format!("- **通勤情况**：{v}"));
            }
            if let Some(v) = offer
                .deadline
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                offer_lines.push(format!("- **截止日期**：{v}"));
            }
            if !offer_lines.is_empty() {
                out.push_str("\n### Offer 方案\n\n");
                out.push_str(&offer_lines.join("\n"));
                out.push('\n');
            }
        }
        let cleaned_jd = crate::job_description::clean_text(&item.job.detail, &item.job.platform);
        if !cleaned_jd.trim().is_empty() {
            out.push_str(&format!("\n### JD 快照\n\n{}\n", cleaned_jd.trim()));
        }
        out.push_str("\n---\n\n");
    }
    out
}

pub(crate) fn validate_job_export_target(
    path: &str,
    format: &str,
) -> Result<(std::path::PathBuf, bool), AppError> {
    let (is_csv, expected_ext) = match format.trim().to_ascii_lowercase().as_str() {
        "csv" => (true, "csv"),
        "markdown" | "md" => (false, "md"),
        other => {
            return Err(AppError::validation(format!("不支持的导出格式：{other}")));
        }
    };
    let target = crate::command::base::validate_export_text_path(path).map_err(AppError::validation)?;
    let ext_matches = target
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(expected_ext));
    if !ext_matches {
        return Err(AppError::validation(format!(
            "导出路径扩展名须为 .{expected_ext}"
        )));
    }
    Ok((target, is_csv))
}

pub(crate) fn export_jobs_to_file(
    path: &str,
    format: &str,
    jobs: Vec<JobDetail>,
    messages: Vec<ChatMessageRecord>,
    signals: &HashMap<String, SyncedJobSignal>,
    analyses: Vec<InterviewJobAnalysis>,
    job_ids: Option<Vec<String>>,
) -> Result<usize, AppError> {
    let (target, is_csv) = validate_job_export_target(path, format)?;
    let mut items = build_job_list_items_with_signals(jobs, messages, signals);
    if let Some(ids) = job_ids.filter(|list| !list.is_empty()) {
        let allow: HashSet<String> = ids.into_iter().collect();
        items.retain(|item| allow.contains(&item.job.id));
    }
    items.sort_by(|left, right| right.job.updated_at.cmp(&left.job.updated_at));

    let scores_by_job_id: HashMap<&str, u8> = analyses
        .iter()
        .filter(|analysis| {
            analysis.parse_error.is_none() && !analysis.fit_summary.trim().is_empty()
        })
        .map(|analysis| (analysis.job_id.as_str(), analysis.match_score))
        .collect();

    let content = if is_csv {
        render_jobs_csv(&items, &scores_by_job_id)
    } else {
        render_jobs_markdown(&items, &scores_by_job_id)
    };

    crate::storage::atomic::atomic_write(&target, content.as_bytes())?;
    Ok(items.len())
}

/// 导出岗位追踪数据为 Excel 兼容 CSV 或 Obsidian/Notion Markdown。
#[tauri::command]
pub fn job_export(
    path: String,
    format: String,
    job_ids: Option<Vec<String>>,
) -> CommandResult<usize> {
    if let Err(error) = validate_job_export_target(&path, &format) {
        return CommandResult::err(error);
    }
    let result = (|| -> Result<usize, AppError> {
        let jobs = job_detail_dao::list().map_err(|e| AppError::storage(e.to_string()))?;
        let messages = chat_message_dao::list().map_err(|e| AppError::storage(e.to_string()))?;
        let signals = sync_state_dao::list_signals();
        let analyses = analysis_dao::list().map_err(|e| AppError::storage(e.to_string()))?;
        export_jobs_to_file(&path, &format, jobs, messages, &signals, analyses, job_ids)
    })();

    match result {
        Ok(count) => CommandResult::ok(count),
        Err(error) => CommandResult::err(error),
    }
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

#[derive(Debug, Default, Serialize)]
pub struct BatchAnalysisResult {
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    /// 「岗位名：原因」形式的失败摘要，界面直接展示
    pub failures: Vec<String>,
}

async fn run_batch_analysis_with<L, A, F, Fut>(
    job_ids: Vec<String>,
    skip_analyzed: bool,
    mut load_job: L,
    mut load_analysis: A,
    mut run_analyze: F,
) -> BatchAnalysisResult
where
    L: FnMut(&str) -> anyhow::Result<Option<JobDetail>>,
    A: FnMut(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    F: FnMut(JobDetail) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<InterviewJobAnalysis>>,
{
    let mut result = BatchAnalysisResult::default();
    for job_id in job_ids {
        let job = match load_job(&job_id) {
            Ok(Some(job)) => job,
            Ok(None) => {
                result.failed += 1;
                result.failures.push(format!("{job_id}：岗位不存在"));
                continue;
            }
            Err(error) => {
                result.failed += 1;
                result.failures.push(format!("{job_id}：{error}"));
                continue;
            }
        };
        if skip_analyzed
            && matches!(
                load_analysis(&job_id),
                Ok(Some(existing)) if existing.parse_error.is_none() && !existing.fit_summary.trim().is_empty()
            )
        {
            result.skipped += 1;
            continue;
        }
        let job_title = job.title.clone();
        match run_analyze(job).await {
            Ok(analysis) if analysis.parse_error.is_none() => {
                result.analyzed += 1;
                let _ = crate::logger::info(format!(
                    "已分析岗位「{}」，匹配度 {} 分",
                    job_title, analysis.match_score
                ));
            }
            Ok(_) => {
                result.failed += 1;
                result
                    .failures
                    .push(format!("{job_title}：模型输出解析不完整"));
            }
            Err(error) => {
                result.failed += 1;
                result.failures.push(format!("{job_title}：{error}"));
            }
        }
    }
    result
}

/// 批量分析选中的岗位。
///
/// 串行执行：分析是重调用，并发跑既容易触发服务端限流，也会和求职任务抢配额。
#[tauri::command]
pub async fn job_analyze_batch(
    app_handle: tauri::AppHandle,
    job_ids: Vec<String>,
    skip_analyzed: Option<bool>,
) -> CommandResult<BatchAnalysisResult> {
    let app_config = match config::load_app_config_inner(app_handle) {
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
    let result = run_batch_analysis_with(
        job_ids,
        skip_analyzed,
        |job_id| job_detail_dao::get_by_id(job_id),
        |job_id| analysis_dao::get_by_job_id(job_id),
        |job| {
            let cfg = &app_config;
            async move { analyze_job(&job, cfg).await }
        },
    )
    .await;

    CommandResult::ok(result)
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
    let output = outcome.output;
    let analysis = InterviewJobAnalysis {
        job_id: job_id.clone(),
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
        chat_context,
        raw_response: outcome.raw,
        parse_error: None,
        prep_pack: None,
    };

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
        if let Some(preview) = sync_state_dao::list_signals()
            .get(&job_id)
            .and_then(|s| s.last_message_preview.as_deref())
            .map(str::trim)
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
        _ => format!(
            "您好，此前投递并沟通了 {company} 的 {title} 岗位，想礼貌确认一下目前的招聘进度。我对该方向很感兴趣，如果近期方便的话期待与您进一步交流。"
        ),
    }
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
    let fallback = render_followup_fallback(job, style);
    let Some(app_config) = app_config.filter(|cfg| cfg.llm_active()) else {
        return finalize_followup_result(fallback, None);
    };

    let mut chat_messages = chat_message_dao::find_by_job_id(&job.id).unwrap_or_default();
    chat_messages.sort_by_key(|m| (m.time, m.mid));
    let recent_start = chat_messages.len().saturating_sub(8);
    let mut chat_context = format_chat_context(&chat_messages[recent_start..]);
    if chat_context.trim().is_empty() {
        if let Some(preview) = sync_state_dao::list_signals()
            .get(&job.id)
            .and_then(|s| s.last_message_preview.as_deref())
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            chat_context = format!("最近同步消息预览：{preview}");
        }
    }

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
