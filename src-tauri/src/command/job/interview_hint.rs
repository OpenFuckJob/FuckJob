use std::sync::OnceLock;

use chrono::Local;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::command::base::CommandResult;
use crate::dao::job_detail_dao;
use crate::dao::model::ChatMessageRecord;
use crate::utils::cn_datetime::extract_interview_time_hint;

use super::status::{is_explicit_rejection, is_interview_invite};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ExtractedInterviewHint {
    pub suggested_time: String,
    #[serde(default)]
    pub meeting_link: Option<String>,
    pub source_excerpt: String,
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

fn extract_interview_time(text: &str) -> Option<String> {
    let cleaned = strip_urls(text);
    extract_interview_time_hint(&cleaned)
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

pub(super) fn extract_interview_hint_from_message_refs(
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

#[cfg(test)]
mod tests {
    use super::extract_interview_hint_from_messages;
    use crate::command::job::test_fixtures::message;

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
            let hint = extract_interview_hint_from_messages(&msgs)
                .unwrap_or_else(|| panic!("expected hint for: {text}"));
            assert_eq!(hint.suggested_time, expected_time, "text: {text}");
            assert_eq!(hint.meeting_link.as_deref(), expected_link, "text: {text}");
            assert!(!hint.source_excerpt.is_empty());
        }
    }

    #[test]
    fn interview_hint_extractor_combines_adjacent_hr_messages_and_ignores_non_invites_and_unsafe_urls() {
        // 两条相邻招聘方消息分别发送时间和腾讯会议链接，应合并提取
        let combined = extract_interview_hint_from_messages(&[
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
        assert!(extract_interview_hint_from_messages(&[message(
            "j-2",
            1,
            true,
            "您好，明天下午3点前发一份最新简历看看，官网 https://example.com",
            1_000,
        )])
        .is_none());

        // 仅自己发送的消息返回 None
        assert!(extract_interview_hint_from_messages(&[message(
            "j-3",
            1,
            false,
            "好的，我明天下午3点参加视频面试 https://meeting.tencent.com/dm/abc",
            1_000,
        )])
        .is_none());

        // 仅有约面话术但无具体时间与会议链接返回 None
        assert!(extract_interview_hint_from_messages(&[message(
            "j-4",
            1,
            true,
            "您好，方便约一下面试吗？",
            1_000,
        )])
        .is_none());

        // 最新消息为明确婉拒时返回 None
        assert!(extract_interview_hint_from_messages(&[
            message("j-5", 1, true, "邀请您参加明天下午3点视频面试", 1_000),
            message("j-5", 2, true, "不好意思，这个岗位已招满，暂不考虑", 2_000),
        ])
        .is_none());

        // 非 http/https 链接会被过滤，绝不回传危险 scheme
        let unsafe_url = extract_interview_hint_from_messages(&[message(
            "j-6",
            1,
            true,
            "邀请您参加面试 javascript:alert(1) file:///etc/passwd",
            1_000,
        )]);
        assert!(unsafe_url.is_none());
    }
}
