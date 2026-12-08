use crate::command::base::CommandResult;
use crate::config;
use crate::dao::llm_usage_dao::{self, LlmUsageSummary};
use crate::dao::model::{
    ChatMessageRecord, InterviewJobAnalysis, InterviewRound, JobDetail, JobPipelineStage,
    OfferPackage,
};
use crate::dao::sync_state_dao::{self, SyncedJobSignal};
use crate::dao::{analysis_dao, chat_message_dao, job_detail_dao};
use crate::error::AppError;
use chrono::{DateTime, Duration, Local, TimeZone};
use std::collections::{HashMap, HashSet};

use super::overview::{
    build_job_search_overview, compute_effective_stages, platform_label, JobSearchOverview,
    OverviewAttribution,
};
use super::{build_job_list_items_with_signals, parse_local_datetime, CommunicationStatus, JobListItem};

const CHEAT_SHEET_CHAT_LIMIT: usize = 12;
const CHEAT_SHEET_JD_MAX_CHARS: usize = 2_500;
const WEEKLY_ATTRIBUTION_LIMIT: usize = 10;

fn pipeline_stage_text(stage: JobPipelineStage) -> &'static str {
    match stage {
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

fn pipeline_stage_label(item: &JobListItem) -> &'static str {
    pipeline_stage_text(item.effective_stage)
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

pub(super) fn format_offer_package_summary(offer: &OfferPackage) -> String {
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

fn format_offer_markdown_lines(offer: &OfferPackage) -> Vec<String> {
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
    offer_lines
}

fn format_interview_rounds_markdown(rounds: &[InterviewRound]) -> String {
    let mut rounds_md = String::new();
    for round in rounds {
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
    rounds_md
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

fn format_tags_summary(tags: &[String]) -> String {
    tags.iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

fn render_jobs_csv(items: &[JobListItem], scores_by_job_id: &HashMap<&str, u8>) -> String {
    // 加上 UTF-8 BOM，Windows Excel 直接双击打开也不会乱码
    let mut out = String::from("\u{FEFF}平台,岗位名称,公司名称,薪资,城市,求职方案,推进阶段,沟通状态,AI匹配度,已投简历,面试时间,面试笔记,最新消息,原始链接,创建时间,面试轮次,Offer方案,标签\n");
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
        let tags_summary = format_tags_summary(&item.job.tags);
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
            tags_summary.as_str(),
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

fn render_jobs_markdown(items: &[JobListItem], scores_by_job_id: &HashMap<&str, u8>) -> String {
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
        let tags_summary = format_tags_summary(&item.job.tags);
        if !tags_summary.is_empty() {
            out.push_str(&format!("- **标签**：{tags_summary}\n"));
        }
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
            let rounds_md = format_interview_rounds_markdown(&item.job.interview_rounds);
            if !rounds_md.is_empty() {
                out.push_str("\n### 面试轮次\n\n");
                out.push_str(&rounds_md);
            }
        }
        if let Some(offer) = item.job.offer_package.as_ref() {
            let offer_lines = format_offer_markdown_lines(offer);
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

fn validate_job_export_target(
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
    let target =
        crate::command::base::validate_export_text_path(path).map_err(AppError::validation)?;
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

fn export_jobs_to_file(
    path: &str,
    format: &str,
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
    analyses: &[InterviewJobAnalysis],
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
    let jobs = job_detail_dao::try_list_shared();
    let messages = chat_message_dao::try_list_shared();
    let signals = sync_state_dao::list_signals();
    let analyses = analysis_dao::try_list_shared();
    match export_jobs_to_file(&path, &format, &jobs, &messages, &signals, &analyses, job_ids) {
        Ok(count) => CommandResult::ok(count),
        Err(error) => CommandResult::err(error),
    }
}

fn md_table_cell(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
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

fn format_delta_count(current: usize, previous: usize) -> String {
    let diff = current as isize - previous as isize;
    if diff > 0 {
        format!("+{diff}（上期 {previous}）")
    } else if diff < 0 {
        format!("{diff}（上期 {previous}）")
    } else {
        format!("持平（上期 {previous}）")
    }
}

fn format_delta_rate(current: f64, previous: f64) -> String {
    let diff = current - previous;
    if diff.abs() < 0.05 {
        format!("持平（上期 {previous:.1}%）")
    } else if diff > 0.0 {
        format!("+{diff:.1}pp（上期 {previous:.1}%）")
    } else {
        format!("{diff:.1}pp（上期 {previous:.1}%）")
    }
}

fn render_attribution_section(
    out: &mut String,
    heading: &str,
    col_label: &str,
    rows: &[OverviewAttribution],
) {
    if rows.is_empty() {
        return;
    }
    out.push_str(&format!("\n## {heading}\n\n"));
    out.push_str(&format!(
        "| {col_label} | 岗位数 | 已建联 | 已回复 | 回复率 | 约面/面试 | 约面率 | 已发简历 |\n"
    ));
    out.push_str("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n");
    for row in rows.iter().take(WEEKLY_ATTRIBUTION_LIMIT) {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {:.1}% | {} | {:.1}% | {} |\n",
            md_table_cell(&row.label),
            row.total_jobs,
            row.communicated_jobs,
            row.replied_jobs,
            row.reply_rate,
            row.interview_jobs,
            row.interview_rate,
            row.resume_sent_jobs
        ));
    }
}

struct ScheduledInterviewSummary {
    sort_key: Option<i64>,
    when_label: String,
    company: String,
    title: String,
    round_name: String,
    meeting_link: Option<String>,
}

fn collect_upcoming_interview_summaries(
    jobs: &[JobDetail],
    now: DateTime<Local>,
) -> Vec<ScheduledInterviewSummary> {
    let cutoff = now - Duration::hours(2);
    let mut entries = Vec::new();

    for job in jobs {
        if matches!(
            job.pipeline_stage,
            Some(JobPipelineStage::Rejected | JobPipelineStage::Archived)
        ) {
            continue;
        }
        let anchor = parse_local_datetime(&job.updated_at)
            .or_else(|| parse_local_datetime(&job.created_at));
        let company = if job.company_name.trim().is_empty() {
            "目标公司"
        } else {
            job.company_name.trim()
        };
        let title = if job.title.trim().is_empty() {
            "未命名岗位"
        } else {
            job.title.trim()
        };

        let mut seen_round_timestamps: HashSet<i64> = HashSet::new();
        let mut added_for_job = false;

        for round in &job.interview_rounds {
            let is_finished = round
                .outcome
                .as_deref()
                .map(str::trim)
                .is_some_and(|v| v.eq_ignore_ascii_case("passed") || v.eq_ignore_ascii_case("rejected"));
            let Some(raw) = round
                .scheduled_at
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                continue;
            };
            let parsed = crate::reminder::parse_interview_local_datetime(raw, now, anchor);
            if let Some(dt) = parsed {
                seen_round_timestamps.insert(dt.timestamp());
            }
            if is_finished {
                continue;
            }
            let round_name = if round.round_name.trim().is_empty() {
                "面试"
            } else {
                round.round_name.trim()
            };
            let meeting_link = round
                .meeting_link
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string);

            if let Some(dt) = parsed {
                if dt >= cutoff {
                    entries.push(ScheduledInterviewSummary {
                        sort_key: Some(dt.timestamp()),
                        when_label: dt.format("%Y-%m-%d %H:%M").to_string(),
                        company: company.to_string(),
                        title: title.to_string(),
                        round_name: round_name.to_string(),
                        meeting_link,
                    });
                    added_for_job = true;
                }
            } else {
                entries.push(ScheduledInterviewSummary {
                    sort_key: None,
                    when_label: raw.to_string(),
                    company: company.to_string(),
                    title: title.to_string(),
                    round_name: round_name.to_string(),
                    meeting_link,
                });
                added_for_job = true;
            }
        }

        if let Some(raw) = job
            .interview_at
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            if let Some(dt) = crate::reminder::parse_interview_local_datetime(raw, now, anchor) {
                if dt >= cutoff && !seen_round_timestamps.contains(&dt.timestamp()) {
                    entries.push(ScheduledInterviewSummary {
                        sort_key: Some(dt.timestamp()),
                        when_label: dt.format("%Y-%m-%d %H:%M").to_string(),
                        company: company.to_string(),
                        title: title.to_string(),
                        round_name: "面试".to_string(),
                        meeting_link: None,
                    });
                }
            } else if !added_for_job
                && matches!(
                    job.pipeline_stage,
                    Some(JobPipelineStage::InterviewScheduled | JobPipelineStage::Interviewing)
                )
            {
                entries.push(ScheduledInterviewSummary {
                    sort_key: None,
                    when_label: raw.to_string(),
                    company: company.to_string(),
                    title: title.to_string(),
                    round_name: "面试".to_string(),
                    meeting_link: None,
                });
            }
        }
    }

    entries.sort_by(|left, right| match (left.sort_key, right.sort_key) {
        (Some(a), Some(b)) => a
            .cmp(&b)
            .then_with(|| left.company.cmp(&right.company))
            .then_with(|| left.title.cmp(&right.title)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left
            .when_label
            .cmp(&right.when_label)
            .then_with(|| left.company.cmp(&right.company)),
    });
    entries
}

/// 纯函数构建求职周报 / 复盘报告 Markdown（无全局状态依赖，便于快速单测）。
pub(super) fn render_weekly_review_markdown(
    overview: &JobSearchOverview,
    usage: &LlmUsageSummary,
    jobs: &[JobDetail],
    now: DateTime<Local>,
) -> String {
    let generated_at = now.format("%Y-%m-%d %H:%M").to_string();
    let (title, period_desc) = if overview.days == 0 {
        ("OfferFlow 求职复盘报告", "全部历史".to_string())
    } else {
        let end_date = now.date_naive();
        let start_date = end_date - Duration::days(i64::from(overview.days.saturating_sub(1)));
        let title = if overview.days == 7 {
            "OfferFlow 求职周报"
        } else {
            "OfferFlow 求职复盘报告"
        };
        (
            title,
            format!(
                "{} ~ {}（近 {} 天）",
                start_date.format("%Y-%m-%d"),
                end_date.format("%Y-%m-%d"),
                overview.days
            ),
        )
    };

    let mut out = format!("# {title}\n\n> 统计周期：{period_desc} · 生成时间：{generated_at}\n");

    // 核心漏斗指标
    out.push_str("\n## 核心漏斗指标\n\n");
    let m = &overview.metrics;
    let p = &overview.previous_metrics;
    if overview.days > 0 {
        out.push_str("| 指标 | 当前周期 | 上期对比 |\n");
        out.push_str("| --- | ---: | --- |\n");
        out.push_str(&format!(
            "| 活跃/新增岗位 | {} | {} |\n",
            m.total_jobs,
            format_delta_count(m.total_jobs, p.total_jobs)
        ));
        out.push_str(&format!(
            "| 已建联 | {} | {} |\n",
            m.communicated_jobs,
            format_delta_count(m.communicated_jobs, p.communicated_jobs)
        ));
        out.push_str(&format!(
            "| 已回复 | {} | {} |\n",
            m.replied_jobs,
            format_delta_count(m.replied_jobs, p.replied_jobs)
        ));
        out.push_str(&format!(
            "| 回复率 | {:.1}% | {} |\n",
            m.reply_rate,
            format_delta_rate(m.reply_rate, p.reply_rate)
        ));
        out.push_str(&format!(
            "| 约面/面试 | {} | {} |\n",
            m.interview_jobs,
            format_delta_count(m.interview_jobs, p.interview_jobs)
        ));
        out.push_str(&format!(
            "| 约面率 | {:.1}% | {} |\n",
            m.interview_rate,
            format_delta_rate(m.interview_rate, p.interview_rate)
        ));
        out.push_str(&format!(
            "| 已发简历 | {} | {} |\n",
            m.resume_sent_jobs,
            format_delta_count(m.resume_sent_jobs, p.resume_sent_jobs)
        ));
        out.push_str(&format!(
            "| 高匹配岗位（≥{} 分） | {} / {} 已分析 | {} |\n",
            overview.high_match_score,
            m.high_match_jobs,
            m.analyzed_jobs,
            format_delta_count(m.high_match_jobs, p.high_match_jobs)
        ));
    } else {
        out.push_str("| 指标 | 数值 |\n");
        out.push_str("| --- | ---: |\n");
        out.push_str(&format!("| 岗位总数 | {} |\n", m.total_jobs));
        out.push_str(&format!("| 已建联 | {} |\n", m.communicated_jobs));
        out.push_str(&format!("| 已回复 | {} |\n", m.replied_jobs));
        out.push_str(&format!("| 回复率 | {:.1}% |\n", m.reply_rate));
        out.push_str(&format!("| 约面/面试 | {} |\n", m.interview_jobs));
        out.push_str(&format!("| 约面率 | {:.1}% |\n", m.interview_rate));
        out.push_str(&format!("| 已发简历 | {} |\n", m.resume_sent_jobs));
        out.push_str(&format!(
            "| 高匹配岗位（≥{} 分） | {} / {} 已分析 |\n",
            overview.high_match_score, m.high_match_jobs, m.analyzed_jobs
        ));
    }

    if let Some(insight) = overview
        .insight_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(&format!("\n> **核心洞察**：{insight}\n"));
    }

    // 每日投递与互动明细
    if !overview.daily_activity.is_empty() {
        let activity_slice = if overview.days > 0
            && (overview.days as usize) < overview.daily_activity.len()
        {
            let skip = overview.daily_activity.len() - overview.days as usize;
            &overview.daily_activity[skip..]
        } else {
            &overview.daily_activity[..]
        };
        out.push_str("\n## 每日活动明细\n\n");
        out.push_str("| 日期 | 新增岗位 | 建联 | 回复 | 简历投递 |\n");
        out.push_str("| --- | ---: | ---: | ---: | ---: |\n");
        for day in activity_slice {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                md_table_cell(&day.date),
                day.jobs,
                day.communicated,
                day.replies,
                day.resume_sent
            ));
        }
    }

    // 热门搜索关键词 / 平台渠道 / 打招呼 A/B 变体
    render_attribution_section(
        &mut out,
        "搜索关键词转化",
        "关键词",
        &overview.query_attribution,
    );
    render_attribution_section(
        &mut out,
        "平台渠道转化",
        "平台",
        &overview.platform_attribution,
    );
    render_attribution_section(
        &mut out,
        "打招呼 A/B 变体对比",
        "变体",
        &overview.greet_variant_attribution,
    );

    // 可执行建议
    if !overview.recommendations.is_empty() {
        out.push_str("\n## 优化建议\n\n");
        for rec in &overview.recommendations {
            out.push_str(&format!("- **{}**：{}\n", rec.title.trim(), rec.detail.trim()));
        }
    }

    // 近期与待参加面试安排
    let upcoming = collect_upcoming_interview_summaries(jobs, now);
    out.push_str("\n## 待参加面试安排\n\n");
    if upcoming.is_empty() {
        out.push_str("- 暂无已排期的待参加面试。\n");
    } else {
        for item in &upcoming {
            let mut line = format!(
                "- **{}** · {} · {}（{}）",
                item.when_label, item.company, item.title, item.round_name
            );
            if let Some(link) = item.meeting_link.as_deref() {
                line.push_str(&format!(" · 会议链接：{link}"));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }

    // AI 用量与成本汇总
    out.push_str("\n## AI 用量与成本\n\n");
    out.push_str(&format!(
        "- **调用次数**：{} 次\n",
        usage.total_calls
    ));
    out.push_str(&format!(
        "- **Token 消耗**：{} tokens（输入 {} / 输出 {}）\n",
        usage.total_tokens, usage.total_prompt_tokens, usage.total_completion_tokens
    ));
    out.push_str(&format!(
        "- **预估成本**：{}\n",
        format_cny(usage.total_cost_cny)
    ));
    if !usage.by_model.is_empty() {
        out.push_str("\n| 模型 | 调用次数 | Token 数 | 预估成本 |\n");
        out.push_str("| --- | ---: | ---: | ---: |\n");
        for bucket in usage.by_model.iter().take(5) {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                md_table_cell(&bucket.model),
                bucket.calls,
                bucket.total_tokens,
                format_cny(bucket.estimated_cost_cny)
            ));
        }
    }

    out
}

/// 导出指定周期的求职周报 / 复盘报告 Markdown 文本（`days` 默认 7，`0` 表示全部时间）。
#[tauri::command]
pub fn export_weekly_review_markdown(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
) -> CommandResult<String> {
    let effective_days = days.unwrap_or(7).clamp(0, 365);
    let app_config = config::load_app_config_inner(app_handle).ok();
    let high_match_score = app_config
        .as_ref()
        .and_then(|cfg| {
            cfg.job_profile(None)
                .ok()
                .map(|profile| profile.analysis_config.high_match_score)
        })
        .unwrap_or(config::DEFAULT_HIGH_MATCH_SCORE);
    let (daily_budget_cny, custom_pricing) = match app_config.and_then(|cfg| cfg.llm_config) {
        Some(llm) => (llm.daily_budget_cny, llm.model_pricing),
        None => (None, Vec::new()),
    };

    let overview = match build_job_search_overview(effective_days, high_match_score) {
        Ok(overview) => overview,
        Err(error) => return CommandResult::err(error.to_string()),
    };
    let usage = llm_usage_dao::summarize(effective_days, daily_budget_cny, &custom_pricing);
    let jobs = job_detail_dao::try_list_shared();
    CommandResult::ok(render_weekly_review_markdown(
        &overview,
        &usage,
        &jobs,
        Local::now(),
    ))
}

fn truncate_chars_with_ellipsis(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_chat_timestamp(ts_ms: i64) -> Option<String> {
    if ts_ms <= 0 {
        return None;
    }
    Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .map(|dt| dt.format("%m-%d %H:%M").to_string())
}

/// 纯函数构建单个岗位的面试速查表 Markdown（无全局状态依赖）。
pub(super) fn render_job_interview_cheat_sheet(
    job: &JobDetail,
    analysis: Option<&InterviewJobAnalysis>,
    messages: &[ChatMessageRecord],
    signals: &HashMap<String, SyncedJobSignal>,
) -> String {
    let company = if job.company_name.trim().is_empty() {
        "目标公司"
    } else {
        job.company_name.trim()
    };
    let title = if job.title.trim().is_empty() {
        "未命名岗位"
    } else {
        job.title.trim()
    };

    let stage_map = compute_effective_stages(std::slice::from_ref(job), messages, signals);
    let effective_stage = stage_map
        .get(&job.id)
        .copied()
        .unwrap_or(JobPipelineStage::Pending);

    let mut out = format!("# {company} · {title} 面试速查表\n\n");

    // 基本信息
    let salary = if job.salary.trim().is_empty() {
        "面议/未标明"
    } else {
        job.salary.trim()
    };
    out.push_str(&format!("- **薪资**：{salary}\n"));
    if let Some(location) = job
        .location
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        out.push_str(&format!("- **地点**：{location}\n"));
    }
    out.push_str(&format!("- **平台**：{}\n", platform_label(job)));
    out.push_str(&format!(
        "- **推进阶段**：{}\n",
        pipeline_stage_text(effective_stage)
    ));
    let tags_summary = format_tags_summary(&job.tags);
    if !tags_summary.is_empty() {
        out.push_str(&format!("- **标签**：{tags_summary}\n"));
    }
    if let Some(interview_at) = job
        .interview_at
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        out.push_str(&format!("- **面试时间**：{interview_at}\n"));
    }
    if let Some(url) = job
        .source_url
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        out.push_str(&format!("- **原始链接**：{url}\n"));
    }

    // 面试轮次与历史复盘
    if !job.interview_rounds.is_empty() {
        let rounds_md = format_interview_rounds_markdown(&job.interview_rounds);
        if !rounds_md.is_empty() {
            out.push_str("\n## 面试轮次与历史复盘\n\n");
            out.push_str(&rounds_md);
        }
    }

    // Offer 方案
    if let Some(offer) = job.offer_package.as_ref() {
        let offer_lines = format_offer_markdown_lines(offer);
        if !offer_lines.is_empty() {
            out.push_str("\n## Offer 方案\n\n");
            out.push_str(&offer_lines.join("\n"));
            out.push('\n');
        }
    }

    // 个人备注
    if let Some(notes) = job
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        out.push_str(&format!("\n## 个人备注\n\n{notes}\n"));
    }

    // AI 匹配分析摘要（仅针对非空壳且无 parse_error 的完整分析）
    if let Some(analysis) = analysis.filter(|a| {
        a.parse_error.is_none() && !a.fit_summary.trim().is_empty()
    }) {
        out.push_str("\n## AI 匹配分析摘要\n\n");
        out.push_str(&format!("- **匹配度评分**：{} / 100\n", analysis.match_score));
        if !analysis.analyzed_at.trim().is_empty() {
            out.push_str(&format!("- **分析时间**：{}\n", analysis.analyzed_at.trim()));
        }
        out.push_str(&format!("- **匹配结论**：{}\n", analysis.fit_summary.trim()));

        let strengths: Vec<&str> = analysis
            .strengths
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !strengths.is_empty() {
            out.push_str("\n### 核心优势\n\n");
            for item in strengths {
                out.push_str(&format!("- {item}\n"));
            }
        }

        let risks: Vec<&str> = analysis
            .risks
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !risks.is_empty() {
            out.push_str("\n### 风险与短板\n\n");
            for item in risks {
                out.push_str(&format!("- {item}\n"));
            }
        }

        let skill_rows: Vec<_> = analysis
            .skill_matrix
            .iter()
            .filter(|row| {
                !row.requirement.trim().is_empty()
                    || !row.gap.trim().is_empty()
                    || !row.prep_action.trim().is_empty()
            })
            .collect();
        if !skill_rows.is_empty() {
            out.push_str("\n### 核心技能差距\n\n");
            for row in skill_rows {
                let req = if row.requirement.trim().is_empty() {
                    "核心要求"
                } else {
                    row.requirement.trim()
                };
                out.push_str(&format!("- **{req}**\n"));
                if !row.resume_evidence.trim().is_empty() {
                    out.push_str(&format!("  - 简历证据：{}\n", row.resume_evidence.trim()));
                }
                if !row.gap.trim().is_empty() {
                    out.push_str(&format!("  - 能力差距：{}\n", row.gap.trim()));
                }
                if !row.prep_action.trim().is_empty() {
                    out.push_str(&format!("  - 补强建议：{}\n", row.prep_action.trim()));
                }
            }
        }

        let questions: Vec<_> = analysis
            .likely_questions
            .iter()
            .filter(|q| !q.question.trim().is_empty())
            .collect();
        if !questions.is_empty() {
            out.push_str("\n### 预测高频题\n\n");
            for (idx, q) in questions.iter().enumerate() {
                let prefix = if q.category.trim().is_empty() {
                    String::new()
                } else {
                    format!("[{}] ", q.category.trim())
                };
                out.push_str(&format!(
                    "{}. **{}{prefix_q}**\n",
                    idx + 1,
                    prefix,
                    prefix_q = q.question.trim()
                ));
                if !q.why.trim().is_empty() {
                    out.push_str(&format!("   - 考察意图：{}\n", q.why.trim()));
                }
                if !q.answer_outline.trim().is_empty() {
                    out.push_str(&format!("   - 回答要点：{}\n", q.answer_outline.trim()));
                }
            }
        }

        let ask_items: Vec<&str> = analysis
            .questions_to_ask_interviewer
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !ask_items.is_empty() {
            out.push_str("\n### 建议反问面试官\n\n");
            for item in ask_items {
                out.push_str(&format!("- {item}\n"));
            }
        }
    }

    // 面试冲刺包（独立于完整分析判断，兼容仅含 prep_pack 的壳记录）
    if let Some(pack) = analysis.and_then(|a| a.prep_pack.as_ref()) {
        out.push_str("\n## 面试冲刺包\n\n");
        if !pack.target_round.trim().is_empty() {
            out.push_str(&format!("- **目标轮次**：{}\n", pack.target_round.trim()));
        }
        if !pack.generated_at.trim().is_empty() {
            out.push_str(&format!("- **生成时间**：{}\n", pack.generated_at.trim()));
        }
        if !pack.salary_anchor.trim().is_empty() {
            out.push_str(&format!(
                "\n### 谈薪锚点\n\n{}\n",
                pack.salary_anchor.trim()
            ));
        }
        let focus_items: Vec<&str> = pack
            .next_round_focus
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !focus_items.is_empty() {
            out.push_str("\n### 本轮重点考察\n\n");
            for item in focus_items {
                out.push_str(&format!("- {item}\n"));
            }
        }
        let diffs: Vec<_> = pack
            .resume_tailor_diffs
            .iter()
            .filter(|d| !d.after.trim().is_empty() || !d.before.trim().is_empty())
            .collect();
        if !diffs.is_empty() {
            out.push_str("\n### 简历改写建议\n\n");
            for diff in diffs {
                let section = if diff.section.trim().is_empty() {
                    "简历要点"
                } else {
                    diff.section.trim()
                };
                out.push_str(&format!("- **{section}**\n"));
                if !diff.before.trim().is_empty() {
                    out.push_str(&format!("  - 改前：{}\n", diff.before.trim()));
                }
                if !diff.after.trim().is_empty() {
                    out.push_str(&format!("  - 改后：{}\n", diff.after.trim()));
                }
                if !diff.rationale.trim().is_empty() {
                    out.push_str(&format!("  - 理由：{}\n", diff.rationale.trim()));
                }
            }
        }
        let pitches: Vec<_> = pack
            .star_pitches
            .iter()
            .filter(|p| !p.topic.trim().is_empty() || !p.pitch_2min.trim().is_empty())
            .collect();
        if !pitches.is_empty() {
            out.push_str("\n### 2 分钟 STAR 话术\n\n");
            for pitch in pitches {
                let topic = if pitch.topic.trim().is_empty() {
                    "核心项目"
                } else {
                    pitch.topic.trim()
                };
                out.push_str(&format!("#### {topic}\n\n"));
                if !pitch.situation.trim().is_empty() {
                    out.push_str(&format!("- **S（背景）**：{}\n", pitch.situation.trim()));
                }
                if !pitch.task.trim().is_empty() {
                    out.push_str(&format!("- **T（任务）**：{}\n", pitch.task.trim()));
                }
                if !pitch.action.trim().is_empty() {
                    out.push_str(&format!("- **A（行动）**：{}\n", pitch.action.trim()));
                }
                if !pitch.result.trim().is_empty() {
                    out.push_str(&format!("- **R（结果）**：{}\n", pitch.result.trim()));
                }
                if !pitch.pitch_2min.trim().is_empty() {
                    out.push_str(&format!(
                        "\n> **2 分钟口播版**：{}\n\n",
                        pitch.pitch_2min.trim()
                    ));
                }
            }
        }
        let interviewer_questions: Vec<&str> = pack
            .interviewer_questions
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !interviewer_questions.is_empty() {
            out.push_str("\n### 反问面试官\n\n");
            for item in interviewer_questions {
                out.push_str(&format!("- {item}\n"));
            }
        }
    }

    // 关键沟通摘录（最新 12 条，按时间升序排列便于阅读上下文）
    let mut valid_messages: Vec<&ChatMessageRecord> = messages
        .iter()
        .filter(|msg| !msg.text.trim().is_empty())
        .collect();
    if !valid_messages.is_empty() {
        valid_messages.sort_by_key(|msg| (msg.time, msg.mid));
        let start = valid_messages.len().saturating_sub(CHEAT_SHEET_CHAT_LIMIT);
        let recent = &valid_messages[start..];
        out.push_str("\n## 关键沟通摘录\n\n");
        for msg in recent {
            let role = if msg.received { "招聘方" } else { "我" };
            let sender = if !msg.from_name.trim().is_empty() && msg.from_name.trim() != role {
                format!("{}（{role}）", msg.from_name.trim())
            } else {
                role.to_string()
            };
            let collapsed = msg.text.split_whitespace().collect::<Vec<_>>().join(" ");
            if let Some(ts) = format_chat_timestamp(msg.time) {
                out.push_str(&format!("- `[{ts}]` **{sender}**：{collapsed}\n"));
            } else {
                out.push_str(&format!("- **{sender}**：{collapsed}\n"));
            }
        }
    }

    // 岗位 JD 原文摘要
    let cleaned_jd = crate::job_description::clean_text(&job.detail, &job.platform);
    let jd_body = if cleaned_jd.trim().is_empty() {
        job.detail.trim()
    } else {
        cleaned_jd.trim()
    };
    if !jd_body.is_empty() {
        let trimmed_jd = truncate_chars_with_ellipsis(jd_body, CHEAT_SHEET_JD_MAX_CHARS);
        out.push_str(&format!("\n## 岗位 JD 原文摘要\n\n{trimmed_jd}\n"));
    }

    out
}

/// 导出指定岗位的面试速查表 Markdown 文本（供面试前速览、打印或导入笔记软件）。
#[tauri::command]
pub fn export_job_interview_cheat_sheet(job_id: String) -> CommandResult<String> {
    let trimmed_id = job_id.trim();
    if trimmed_id.is_empty() {
        return CommandResult::err("岗位标识不能为空");
    }
    let job = match job_detail_dao::get_by_id(trimmed_id) {
        Ok(Some(job)) => job,
        Ok(None) => return CommandResult::err(format!("岗位不存在: {trimmed_id}")),
        Err(error) => return CommandResult::err(error.to_string()),
    };
    let analysis = analysis_dao::get_by_job_id(trimmed_id).ok().flatten();
    let messages = chat_message_dao::find_by_job_id(trimmed_id).unwrap_or_default();
    let signals = sync_state_dao::list_signals();
    CommandResult::ok(render_job_interview_cheat_sheet(
        &job,
        analysis.as_ref(),
        &messages,
        &signals,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::job::build_job_list_items;
    use crate::command::job::overview::build_job_search_overview_from_with_audit;
    use crate::dao::llm_usage_dao::{LlmUsageModelBucket, LlmUsageTaskBucket};
    use crate::dao::model::{
        InterviewPrepPack, InterviewQuestion, ResumeTailorDiff, SkillEvidence, StarPitch,
    };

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

    #[test]
    fn csv_escape_guards_formula_injection_safely() {
        assert_eq!(csv_escape("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
        assert_eq!(csv_escape(" =1+1"), "' =1+1");
        assert_eq!(csv_escape("+SUM(A1:A2)"), "'+SUM(A1:A2)");
        assert_eq!(csv_escape("@SUM(1,2)"), "\"'@SUM(1,2)\"");
        assert_eq!(csv_escape("\t=1+1"), "'\t=1+1");
        assert_eq!(csv_escape("-2+3"), "'-2+3");
        // 普通短横线占位符和纯负数不应被误加引号
        assert_eq!(csv_escape("-"), "-");
        assert_eq!(csv_escape("-42.5"), "-42.5");
        assert_eq!(csv_escape("25-40K"), "25-40K");
    }

    #[test]
    fn exports_csv_with_bom_and_markdown_with_notes_and_jd() {
        let mut record = job("boss-export-1");
        record.title = "Rust 工程师, 后端".into();
        record.company_name = "星辰\"科技\"".into();
        record.salary = "25-40K".into();
        record.detail = "负责核心分布式系统研发".into();
        record.pipeline_stage = Some(JobPipelineStage::InterviewScheduled);
        record.interview_at = Some("2026-08-25 14:30".into());
        record.notes = Some("一面问 tokio 调度".into());

        let items = build_job_list_items(
            vec![record],
            vec![message("boss-export-1", 1, true, "周二下午两点方便面试吗？", 100)],
        );
        let mut scores = HashMap::new();
        scores.insert("boss-export-1", 92u8);

        let csv = render_jobs_csv(&items, &scores);
        assert!(csv.starts_with('\u{FEFF}'));
        assert!(csv.contains("\"Rust 工程师, 后端\""));
        assert!(csv.contains("\"星辰\"\"科技\"\"\""));
        assert!(csv.contains("已约面"));
        assert!(csv.contains("92"));

        let md = render_jobs_markdown(&items, &scores);
        assert!(md.contains("## Rust 工程师, 后端 — 星辰\"科技\""));
        assert!(md.contains("一面问 tokio 调度"));
        assert!(md.contains("负责核心分布式系统研发"));
        assert!(md.contains("92 分"));
    }

    #[test]
    fn exports_csv_and_markdown_include_interview_rounds_and_offer_package_with_formula_guard() {
        let mut record = job("boss-rich-export");
        record.title = "高级 Rust 工程师".into();
        record.company_name = "星辰科技".into();
        record.salary = "35-50K".into();
        record.pipeline_stage = Some(JobPipelineStage::Offer);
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
        let scores = HashMap::new();

        let csv = render_jobs_csv(&items, &scores);
        let header_line = csv.lines().next().unwrap();
        assert!(header_line.ends_with(",面试轮次,Offer方案,标签"));
        assert_eq!(header_line.split(',').count(), 18);
        assert!(csv.contains("技术一面(通过) @ 2026-12-01 14:00"));
        assert!(csv.contains("复盘:=SUM(A1)"));
        assert!(csv.contains("40.0K*15.0薪(约60.0万/年)"));
        assert!(csv.contains("截止:2026-12-10"));

        let mut formula_record = job("boss-formula-round");
        formula_record.interview_rounds = vec![InterviewRound {
            id: "rf".into(),
            round_name: "=CMD()".into(),
            ..Default::default()
        }];
        let formula_items = build_job_list_items(vec![formula_record], vec![]);
        let formula_csv = render_jobs_csv(&formula_items, &scores);
        assert!(formula_csv.contains("'=CMD()"));

        let md = render_jobs_markdown(&items, &scores);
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

        assert!(export_jobs_to_file(
            &dir.path().join("bad.md").to_string_lossy(),
            "csv",
            &jobs,
            &[],
            &HashMap::new(),
            &[],
            None,
        )
        .is_err());
        assert!(export_jobs_to_file(
            &dir.path().join("bad.csv").to_string_lossy(),
            "markdown",
            &jobs,
            &[],
            &HashMap::new(),
            &[],
            None,
        )
        .is_err());
        assert!(export_jobs_to_file(
            "../escape.csv",
            "csv",
            &jobs,
            &[],
            &HashMap::new(),
            &[],
            None,
        )
        .is_err());
        assert!(export_jobs_to_file(
            "/tmp/bad\0.csv",
            "csv",
            &jobs,
            &[],
            &HashMap::new(),
            &[],
            None,
        )
        .is_err());

        let target = dir.path().join("nested").join("jobs.csv");
        let count = export_jobs_to_file(
            &target.to_string_lossy(),
            "csv",
            &jobs,
            &[],
            &HashMap::new(),
            &[],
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

        let before_entries = std::fs::read_dir(dir.path()).unwrap().count();
        assert!(export_jobs_to_file(
            "",
            "csv",
            &[job("exp-empty")],
            &[],
            &HashMap::new(),
            &[],
            None,
        )
        .is_err());
        assert!(export_jobs_to_file(
            &dir.path().join("bad.xlsx").to_string_lossy(),
            "xlsx",
            &[job("exp-xlsx")],
            &[],
            &HashMap::new(),
            &[],
            None,
        )
        .is_err());
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            before_entries
        );
    }

    #[test]
    fn render_jobs_csv_neutralizes_full_adversarial_formula_matrix_and_preserves_negative_numbers()
    {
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
        let csv = render_jobs_csv(&items, &HashMap::new());
        assert!(csv.starts_with('\u{FEFF}'));
        for (_, expected_cell_fragment) in payloads {
            assert!(
                csv.contains(expected_cell_fragment),
                "missing escaped fragment {expected_cell_fragment} in CSV:\n{csv}"
            );
        }
        assert!(csv.contains(",-12.5,"));
        assert!(!csv.contains(",'-12.5,"));
        assert!(csv.contains("quote \"\"inside\"\""));
    }

    #[test]
    fn weekly_review_markdown_renders_kpi_daily_attributions_recommendations_interviews_and_cost() {
        let now = parse_local_datetime("2026-12-03 18:00:00").unwrap();
        let ts = parse_local_datetime("2026-12-02 11:00:00")
            .unwrap()
            .timestamp_millis();

        let mut jobs = Vec::new();
        let mut messages = Vec::new();
        let mut mid = 1i64;

        // 4 个 A 变体（3 回复、1 约面）+ 4 个 B 变体（0 回复） -> 触发 A/B 变体表格与 promote_variant 建议
        for i in 0..4 {
            let mut item = job(&format!("wk-a-{i}"));
            item.company_name = format!("星辰科技{i}");
            item.title = "Rust 后端工程师".into();
            item.search_query = Some("Rust 后端".into());
            item.greet_variant = Some("成果导向".into());
            item.created_at = "2026-12-02 10:00:00".into();
            item.updated_at = "2026-12-02 10:00:00".into();
            item.is_send_resume = i < 2;
            if item.is_send_resume {
                item.resume_sent_at = Some("2026-12-02 10:30:00".into());
            }
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            if i < 3 {
                item.is_reply = true;
                messages.push(message(&item.id, mid, true, "欢迎沟通", ts + 1000));
                mid += 1;
            }
            if i == 0 {
                item.pipeline_stage = Some(JobPipelineStage::InterviewScheduled);
                item.interview_rounds = vec![InterviewRound {
                    id: "r1".into(),
                    round_name: "技术一面".into(),
                    scheduled_at: Some("2026-12-04 14:30".into()),
                    interviewer: Some("王工".into()),
                    meeting_link: Some("https://meeting.tencent.com/dm/week1".into()),
                    outcome: Some("scheduled".into()),
                    notes: None,
                }];
            }
            jobs.push(item);
        }
        for i in 0..4 {
            let mut item = job(&format!("wk-b-{i}"));
            item.platform = "liepin".into();
            item.company_name = format!("极光网络{i}");
            item.title = "Go 后端工程师".into();
            item.search_query = Some("Go 后端".into());
            item.greet_variant = Some("技术细节".into());
            item.created_at = "2026-12-01 10:00:00".into();
            item.updated_at = "2026-12-01 10:00:00".into();
            messages.push(message(&item.id, mid, false, "打招呼", ts));
            mid += 1;
            jobs.push(item);
        }

        let analyses = vec![InterviewJobAnalysis {
            job_id: "wk-a-0".into(),
            analyzed_at: "2026-12-02 12:00:00".into(),
            fit_summary: "核心经历高度匹配".into(),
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
        }];

        let overview = build_job_search_overview_from_with_audit(
            &jobs,
            &messages,
            &analyses,
            &HashMap::new(),
            &[],
            7,
            80,
            now,
        );
        let usage = LlmUsageSummary {
            days: 7,
            total_calls: 18,
            total_prompt_tokens: 42_000,
            total_completion_tokens: 8_000,
            total_tokens: 50_000,
            total_cost_cny: 1.48,
            today_tokens: 10_000,
            today_cost_cny: 0.32,
            daily_budget_cny: Some(5.0),
            budget_exceeded: false,
            daily: vec![],
            by_task: vec![LlmUsageTaskBucket {
                task_kind: "job_analysis".into(),
                calls: 18,
                prompt_tokens: 42_000,
                completion_tokens: 8_000,
                total_tokens: 50_000,
                estimated_cost_cny: 1.48,
            }],
            by_model: vec![LlmUsageModelBucket {
                model: "deepseek-chat".into(),
                calls: 18,
                prompt_tokens: 42_000,
                completion_tokens: 8_000,
                total_tokens: 50_000,
                estimated_cost_cny: 1.48,
            }],
        };

        let md = render_weekly_review_markdown(&overview, &usage, &jobs, now);
        assert!(md.contains("# OfferFlow 求职周报"));
        assert!(md.contains("2026-11-27 ~ 2026-12-03（近 7 天）"));
        assert!(md.contains("## 核心漏斗指标"));
        assert!(md.contains("| 已建联 | 8 |"));
        assert!(md.contains("| 已回复 | 3 |"));
        assert!(md.contains("| 约面/面试 | 1 |"));
        assert!(md.contains("| 已发简历 | 2 |"));
        assert!(md.contains("| 高匹配岗位（≥80 分） | 1 / 1 已分析 |"));
        assert!(md.contains("## 每日活动明细"));
        assert!(md.contains("| 日期 | 新增岗位 | 建联 | 回复 | 简历投递 |"));
        assert!(md.contains("## 搜索关键词转化"));
        assert!(md.contains("| Rust 后端 |"));
        assert!(md.contains("## 平台渠道转化"));
        assert!(md.contains("| BOSS 直聘 |"));
        assert!(md.contains("| 猎聘 |"));
        assert!(md.contains("## 打招呼 A/B 变体对比"));
        assert!(md.contains("| 成果导向 |"));
        assert!(md.contains("## 优化建议"));
        assert!(md.contains("优先使用开场白「成果导向」"));
        assert!(md.contains("## 待参加面试安排"));
        assert!(md.contains("2026-12-04 14:30"));
        assert!(md.contains("星辰科技0"));
        assert!(md.contains("https://meeting.tencent.com/dm/week1"));
        assert!(md.contains("## AI 用量与成本"));
        assert!(md.contains("18 次"));
        assert!(md.contains("50000 tokens"));
        assert!(md.contains("¥1.48"));
        assert!(md.contains("| deepseek-chat |"));
    }

    #[test]
    fn weekly_review_markdown_handles_all_time_and_empty_workspace_cleanly() {
        let now = parse_local_datetime("2026-12-03 18:00:00").unwrap();
        let overview = build_job_search_overview_from_with_audit(
            &[],
            &[],
            &[],
            &HashMap::new(),
            &[],
            0,
            80,
            now,
        );
        let usage = LlmUsageSummary {
            days: 0,
            total_calls: 0,
            total_prompt_tokens: 0,
            total_completion_tokens: 0,
            total_tokens: 0,
            total_cost_cny: 0.0,
            today_tokens: 0,
            today_cost_cny: 0.0,
            daily_budget_cny: None,
            budget_exceeded: false,
            daily: vec![],
            by_task: vec![],
            by_model: vec![],
        };

        let md = render_weekly_review_markdown(&overview, &usage, &[], now);
        assert!(md.contains("# OfferFlow 求职复盘报告"));
        assert!(md.contains("全部历史"));
        assert!(!md.contains("## 搜索关键词转化"));
        assert!(!md.contains("## 打招呼 A/B 变体对比"));
        assert!(!md.contains("## 优化建议"));
        assert!(md.contains("暂无已排期的待参加面试"));
        assert!(md.contains("¥0.00"));
    }

    #[test]
    fn interview_cheat_sheet_renders_full_sections_and_limits_chat_to_newest_12() {
        let mut record = job("boss-cheat-1");
        record.company_name = "星辰科技".into();
        record.title = "Rust 基础架构工程师".into();
        record.salary = "35-50K·15薪".into();
        record.location = Some("上海·张江".into());
        record.source_url = Some("https://www.zhipin.com/job_detail/abc123.html".into());
        record.pipeline_stage = Some(JobPipelineStage::Interviewing);
        record.interview_at = Some("2026-12-05 14:30".into());
        record.notes = Some("重点准备 Tokio 调度器与零拷贝网络设计".into());
        record.detail = "岗位职责\n1. 负责核心高并发分布式存储研发\n任职要求\n1. 精通 Rust 与 Linux 内核".into();
        record.interview_rounds = vec![
            InterviewRound {
                id: "r1".into(),
                round_name: "技术一面".into(),
                scheduled_at: Some("2026-12-02 15:00".into()),
                interviewer: Some("张工".into()),
                meeting_link: Some("https://meeting.tencent.com/dm/r1".into()),
                outcome: Some("passed".into()),
                notes: Some("深入追问了异步运行时与内存对齐".into()),
            },
            InterviewRound {
                id: "r2".into(),
                round_name: "架构二面".into(),
                scheduled_at: Some("2026-12-05 14:30".into()),
                interviewer: Some("李总监".into()),
                meeting_link: Some("https://vc.feishu.cn/j/r2".into()),
                outcome: Some("scheduled".into()),
                notes: None,
            },
        ];
        record.offer_package = Some(OfferPackage {
            base_monthly_k: Some(42.0),
            months: Some(15.0),
            bonus_note: Some("绩效 2-3 个月".into()),
            equity_note: Some("RSU 15 万/4年".into()),
            sign_on_note: Some("5 万".into()),
            commute_note: Some("地铁 25 分钟".into()),
            deadline: Some("2026-12-12".into()),
        });

        let analysis = InterviewJobAnalysis {
            job_id: "boss-cheat-1".into(),
            analyzed_at: "2026-12-03 10:00:00".into(),
            fit_summary: "系统研发与 Rust 异步高并发背景高度匹配".into(),
            match_score: 93,
            strengths: vec!["熟悉 Tokio 调度与无锁数据结构".into()],
            risks: vec!["缺乏超大规模多活存储运维经验".into()],
            skill_matrix: vec![SkillEvidence {
                requirement: "分布式共识协议".into(),
                resume_evidence: "主导过 Raft 元数据服务".into(),
                gap: "缺少跨机房容灾压测数据".into(),
                prep_action: "梳理故障切换 RTO/RPO 指标".into(),
            }],
            likely_questions: vec![InterviewQuestion {
                category: "系统设计".into(),
                question: "如何避免 Tokio 工作窃取中的长尾延迟？".into(),
                why: "考察异步运行时调优实战深度".into(),
                answer_outline: "区分 CPU 密集与 IO 任务、spawn_blocking 隔离与预算指标监控".into(),
            }],
            questions_to_ask_interviewer: vec!["团队目前核心存储引擎的演进路线？".into()],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".into(),
            parse_error: None,
            prep_pack: Some(InterviewPrepPack {
                generated_at: "2026-12-03 11:00:00".into(),
                target_round: "架构二面".into(),
                resume_tailor_diffs: vec![ResumeTailorDiff {
                    section: "核心项目一".into(),
                    before: "负责后端服务性能优化".into(),
                    after: "重构异步流水线，P99 延迟由 180ms 降至 24ms".into(),
                    rationale: "量化延迟收益对齐高并发 JD 关键词".into(),
                }],
                star_pitches: vec![StarPitch {
                    topic: "高并发网关延迟治理".into(),
                    situation: "大促峰值 P99 飙升".into(),
                    task: "两周内将 P99 压降至 30ms 以内".into(),
                    action: "定位锁竞争并改造为无锁环形队列".into(),
                    result: "吞吐提升 2.6 倍，CPU 降 35%".into(),
                    pitch_2min: "在去年的核心网关项目中，我们面临大促峰值 P99 飙升的问题…".into(),
                }],
                salary_anchor: "建议锚定 42K-45K × 15 薪".into(),
                next_round_focus: vec!["跨机房容灾架构".into(), "性能 Profiling 实战".into()],
                interviewer_questions: vec!["二面后团队期望候选人前 90 天交付哪些里程碑？".into()],
                prior_round_feedback_used: true,
            }),
        };

        // 构造 15 条聊天消息，仅保留最新 12 条（第 4..=15 条），按时间正序展示
        let base_ts = parse_local_datetime("2026-12-02 09:00:00")
            .unwrap()
            .timestamp_millis();
        let messages: Vec<ChatMessageRecord> = (1..=15)
            .map(|idx| {
                message(
                    "boss-cheat-1",
                    idx,
                    idx % 2 == 0,
                    &format!("沟通消息第{idx}条"),
                    base_ts + idx * 60_000,
                )
            })
            .collect();

        let md = render_job_interview_cheat_sheet(&record, Some(&analysis), &messages, &HashMap::new());
        assert!(md.contains("# 星辰科技 · Rust 基础架构工程师 面试速查表"));
        assert!(md.contains("- **薪资**：35-50K·15薪"));
        assert!(md.contains("- **地点**：上海·张江"));
        assert!(md.contains("- **平台**：BOSS 直聘"));
        assert!(md.contains("- **推进阶段**：面试中"));
        assert!(md.contains("- **面试时间**：2026-12-05 14:30"));
        assert!(md.contains("https://www.zhipin.com/job_detail/abc123.html"));
        assert!(md.contains("## 面试轮次与历史复盘"));
        assert!(md.contains("**技术一面** · 通过 · 2026-12-02 15:00 · 面试官：张工 · 会议链接：https://meeting.tencent.com/dm/r1"));
        assert!(md.contains("深入追问了异步运行时与内存对齐"));
        assert!(md.contains("## Offer 方案"));
        assert!(md.contains("42.0K × 15.0 薪（约 63.0 万/年）"));
        assert!(md.contains("## 个人备注"));
        assert!(md.contains("重点准备 Tokio 调度器与零拷贝网络设计"));
        assert!(md.contains("## AI 匹配分析摘要"));
        assert!(md.contains("93 / 100"));
        assert!(md.contains("### 核心技能差距"));
        assert!(md.contains("分布式共识协议"));
        assert!(md.contains("### 预测高频题"));
        assert!(md.contains("如何避免 Tokio 工作窃取中的长尾延迟？"));
        assert!(md.contains("## 面试冲刺包"));
        assert!(md.contains("### 谈薪锚点"));
        assert!(md.contains("建议锚定 42K-45K × 15 薪"));
        assert!(md.contains("### 简历改写建议"));
        assert!(md.contains("### 2 分钟 STAR 话术"));
        assert!(md.contains("在去年的核心网关项目中"));
        assert!(md.contains("### 反问面试官"));
        assert!(md.contains("## 关键沟通摘录"));
        assert!(!md.contains("沟通消息第1条"));
        assert!(!md.contains("沟通消息第3条"));
        assert!(md.contains("沟通消息第4条"));
        assert!(md.contains("沟通消息第15条"));
        assert!(md.find("沟通消息第4条").unwrap() < md.find("沟通消息第15条").unwrap());
        assert!(md.contains("## 岗位 JD 原文摘要"));
        assert!(md.contains("精通 Rust 与 Linux 内核"));
    }

    #[test]
    fn interview_cheat_sheet_handles_minimal_job_and_prep_pack_only_shell_analysis() {
        let mut minimal = job("boss-min-1");
        minimal.company_name = "极简公司".into();
        minimal.title = "全栈工程师".into();

        let md_empty = render_job_interview_cheat_sheet(&minimal, None, &[], &HashMap::new());
        assert!(md_empty.contains("# 极简公司 · 全栈工程师 面试速查表"));
        assert!(md_empty.contains("面议/未标明"));
        assert!(!md_empty.contains("## 面试轮次与历史复盘"));
        assert!(!md_empty.contains("## Offer 方案"));
        assert!(!md_empty.contains("## AI 匹配分析摘要"));
        assert!(!md_empty.contains("## 面试冲刺包"));
        assert!(!md_empty.contains("## 关键沟通摘录"));
        assert!(!md_empty.contains("## 岗位 JD 原文摘要"));

        // 仅含 prep_pack 的空壳分析记录：不展示空 AI 匹配分析摘要，但正常渲染冲刺包
        let shell_analysis = InterviewJobAnalysis {
            job_id: "boss-min-1".into(),
            analyzed_at: "2026-12-03 11:00:00".into(),
            fit_summary: String::new(),
            match_score: 0,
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
            prep_pack: Some(InterviewPrepPack {
                generated_at: "2026-12-03 11:00:00".into(),
                target_round: "一面".into(),
                salary_anchor: "30K*14".into(),
                next_round_focus: vec!["React 渲染原理".into()],
                ..Default::default()
            }),
        };
        let md_shell =
            render_job_interview_cheat_sheet(&minimal, Some(&shell_analysis), &[], &HashMap::new());
        assert!(!md_shell.contains("## AI 匹配分析摘要"));
        assert!(md_shell.contains("## 面试冲刺包"));
        assert!(md_shell.contains("30K*14"));
        assert!(md_shell.contains("React 渲染原理"));

        // 零点击同步信号（如收到约面）必须反映到速查表推进阶段，不再错显“已打招呼”
        let mut signals = HashMap::new();
        signals.insert(
            "boss-min-1".to_string(),
            SyncedJobSignal {
                job_id: "boss-min-1".to_string(),
                platform: "boss".to_string(),
                unread_count: 1,
                last_message_preview: Some("邀请您参加明天下午视频面试".to_string()),
                last_message_at: Some(1_760_000_000_000),
                last_message_received: Some(true),
                platform_status_tag: Some("收到约面".to_string()),
                interview_invited: true,
                rejected_by_platform: false,
                hr_read: false,
                updated_at: "2026-12-03 12:00:00".to_string(),
            },
        );
        let md_synced = render_job_interview_cheat_sheet(&minimal, None, &[], &signals);
        assert!(md_synced.contains("- **推进阶段**：已约面"));
        assert!(!md_synced.contains("- **标签**："));
    }

    #[test]
    fn exports_custom_tags_in_csv_markdown_and_interview_cheat_sheet_with_formula_guard() {
        let mut tagged = job("boss-tags-1");
        tagged.title = "Rust 核心研发".into();
        tagged.company_name = "星辰科技".into();
        tagged.tags = vec!["内推".into(), "高薪".into(), "核心组".into()];

        let mut formula_tag = job("boss-tags-formula");
        formula_tag.tags = vec!["=SUM(A1:A2)".into(), "外企".into()];

        let items = build_job_list_items(vec![tagged.clone(), formula_tag], vec![]);
        let scores = HashMap::new();

        let csv = render_jobs_csv(&items, &scores);
        assert!(csv.lines().next().unwrap().ends_with(",Offer方案,标签"));
        assert!(csv.contains(",内推 / 高薪 / 核心组\n"));
        assert!(csv.contains(",'=SUM(A1:A2) / 外企\n"));

        let md = render_jobs_markdown(&items, &scores);
        assert!(md.contains("- **标签**：内推 / 高薪 / 核心组\n"));

        let cheat = render_job_interview_cheat_sheet(&tagged, None, &[], &HashMap::new());
        assert!(cheat.contains("- **标签**：内推 / 高薪 / 核心组\n"));
    }
}
