mod ai_assist;
mod crm;
mod export;
mod interview_hint;
mod overview;
mod search;
mod status;

pub use ai_assist::*;
pub use crm::*;
pub use export::*;
pub use interview_hint::*;
pub use overview::*;
pub use search::*;
pub use status::*;

// 供子模块（overview / export / search）与外部模块（rpa）复用的内部符号透传
use crate::utils::cn_datetime::parse_local_datetime;
use crate::utils::platform::normalize_job_platform as normalized_job_platform;
#[cfg(test)]
pub(crate) use status::build_job_list_items;
use status::build_job_list_items_with_signals;
pub(crate) use status::{is_explicit_rejection, is_interview_invite, resolve_effective_stage};

use serde::{Deserialize, Serialize};

use crate::command::base::CommandResult;
use crate::config;
use crate::dao::model::{ChatMessageRecord, JobDetail};
use crate::dao::sync_state_dao::{self, SyncedJobSignal};
use crate::dao::{chat_message_dao, job_detail_dao};
use crate::job_description::ParsedJobDescription;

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

pub(super) fn format_chat_context(messages: &[ChatMessageRecord]) -> String {
    messages
        .iter()
        .map(|message| {
            let role = if message.received { "招聘方" } else { "我" };
            format!("{}({}): {}", message.from_name, role, message.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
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
    if let Some(sig) =
        signal.filter(|s| s.unread_count == 0 && s.last_message_received != Some(true))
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

#[cfg(test)]
pub(super) mod test_fixtures {
    use crate::dao::model::{ChatMessageRecord, JobDetail};

    pub(crate) fn job(id: &str) -> JobDetail {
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

    pub(crate) fn message(
        job_id: &str,
        mid: i64,
        received: bool,
        text: &str,
        time: i64,
    ) -> ChatMessageRecord {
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
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::job;
    use super::*;

    #[test]
    fn draft_followup_fallback_templates_cover_all_styles_and_interpolate_job() {
        let mut record = job("draft-1");
        record.company_name = "星辰科技".into();
        record.title = "Rust 后端工程师".into();

        let highlight = render_followup_fallback(&record, "highlight");
        assert!(highlight.contains("星辰科技"));
        assert!(highlight.contains("Rust 后端工程师"));
        assert!(highlight.contains("实战经验"));

        let ping = render_followup_fallback(&record, "gentle_ping");
        assert!(ping.contains("星辰科技"));
        assert!(ping.contains("招聘进度"));

        let confirm_no_time = render_followup_fallback(&record, "confirm_interview");
        assert!(confirm_no_time.contains("时间段"));

        record.interview_at = Some("明天下午 15:00".into());
        let confirm_with_time = render_followup_fallback(&record, "confirm_interview");
        assert!(confirm_with_time.contains("明天下午 15:00"));

        let decline = render_followup_fallback(&record, "polite_decline");
        assert!(decline.contains("星辰科技"));
        assert!(decline.contains("暂不继续推进"));

        let unknown = render_followup_fallback(&record, "unknown_style");
        assert_eq!(unknown, ping);

        let read_highlight = render_followup_fallback_for_read_state(&record, "highlight", true);
        assert!(read_highlight.contains("已查看"));
        assert!(read_highlight.contains("星辰科技"));
        assert_ne!(read_highlight, highlight);

        let read_ping = render_followup_fallback_for_read_state(&record, "gentle_ping", true);
        assert!(read_ping.contains("已查看"));
        assert_ne!(read_ping, ping);

        let hr_read_signal = SyncedJobSignal {
            job_id: "draft-1".into(),
            platform: "boss".into(),
            unread_count: 0,
            last_message_preview: Some("您好，附上我的简历".into()),
            last_message_at: Some(1_000),
            last_message_received: Some(false),
            hr_read: true,
            ..Default::default()
        };
        let read_ctx = build_followup_chat_context(&[], Some(&hr_read_signal));
        assert!(read_ctx.contains("HR 已查看我方最近消息但尚未回复"));
        assert!(read_ctx.contains("最近同步消息预览：您好，附上我的简历"));

        let unread_signal = SyncedJobSignal {
            hr_read: false,
            ..hr_read_signal
        };
        let unread_ctx = build_followup_chat_context(&[], Some(&unread_signal));
        assert!(unread_ctx.contains("对方尚未已读"));
    }

    #[test]
    fn validate_job_source_url_enforces_http_https_and_supported_platforms() {
        assert!(validate_job_source_url("https://www.zhipin.com/job_detail/abc.html").is_ok());
        assert!(validate_job_source_url("https://www.liepin.com/job/123456.shtml").is_ok());
        assert!(validate_job_source_url("https://we.51job.com/pc/jobdetail?jobId=1").is_ok());
        assert!(validate_job_source_url("javascript:alert(1)").is_err());
        assert!(validate_job_source_url("file:///etc/passwd").is_err());
        assert!(validate_job_source_url("file:///etc/hosts").is_err());
        assert!(validate_job_source_url("https://evil.example.com/job/1").is_err());
        assert!(validate_job_source_url("http://boss.zhipin.com.evil.com/job/1").is_err());
        assert!(validate_job_source_url("https://www.zhipin.com/job\n1").is_err());
    }

    #[test]
    fn finalize_followup_result_reports_llm_vs_template_accurately() {
        let fallback = "模板兜底内容".to_string();

        let from_llm = finalize_followup_result(
            fallback.clone(),
            Some("  您好，关于贵司 Rust 岗位，想确认一下后续安排。  "),
        );
        assert_eq!(
            from_llm,
            DraftFollowUpResult {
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
            let res = finalize_followup_result(fallback.clone(), invalid);
            assert_eq!(
                res,
                DraftFollowUpResult {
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

        let missing_cfg = rt.block_on(draft_followup_with_config(&record, "highlight", None));
        assert!(!missing_cfg.used_llm);
        assert_eq!(missing_cfg.source, "template");
        assert!(missing_cfg.text.contains("星辰科技"));
        assert!(missing_cfg.text.contains("Rust 工程师"));

        let mut inactive_cfg = crate::config::default_app_config();
        inactive_cfg.llm_enabled = Some(false);
        let inactive = rt.block_on(draft_followup_with_config(
            &record,
            "gentle_ping",
            Some(&inactive_cfg),
        ));
        assert!(!inactive.used_llm);
        assert_eq!(inactive.source, "template");
        assert!(inactive.text.contains("星辰科技"));
        assert!(inactive.text.contains("招聘进度"));
    }
}
