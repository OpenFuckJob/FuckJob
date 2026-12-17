use std::collections::{HashMap, HashSet};

use chrono::{Duration, Local};
use serde::Deserialize;

use crate::command::base::CommandResult;
use crate::config;
use crate::dao::model::{
    ChatMessageRecord, InterviewRound, JobDetail, JobPipelineStage, OfferPackage,
};
use crate::dao::sync_state_dao::{self, SyncedJobSignal};
use crate::dao::{
    analysis_dao, auto_reply_log_dao, chat_message_dao, job_detail_dao, manual_review_dao,
    processed_job_dao,
};
use crate::utils::cn_datetime::{normalize_relative_interview_time, parse_local_datetime};
use crate::utils::platform::normalize_job_platform;

use super::overview::compute_effective_stages;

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
    normalize_crm_text(value).map(|text| normalize_relative_interview_time(&text, now))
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
                    normalize_relative_interview_time(&raw, now)
                }
            });
            round
        })
        .collect()
}

fn normalize_job_relative_interview_times(job: &mut JobDetail, now: chrono::DateTime<Local>) {
    if let Some(raw) = job.interview_at.as_deref() {
        if !raw.trim().is_empty() {
            let normalized = normalize_relative_interview_time(raw, now);
            if normalized != raw {
                job.interview_at = Some(normalized);
            }
        }
    }
    for round in &mut job.interview_rounds {
        if let Some(raw) = round.scheduled_at.as_deref() {
            if !raw.trim().is_empty() {
                let normalized = normalize_relative_interview_time(raw, now);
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
                normalize_job_platform(job),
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
                    normalize_job_platform(&updated),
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
            normalize_job_platform(&job).to_string(),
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
    analyses: &crate::dao::store::JsonStore<crate::dao::model::InterviewJobAnalysis>,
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
                platform: normalize_job_platform(job).to_string(),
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
                            platform: normalize_job_platform(job).to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::job::test_fixtures::{job, message};
    use crate::dao::company_history_dao::CompanyHistoryRecord;
    use crate::dao::model::{
        AutoReplyAction, AutoReplyLogRecord, InterviewJobAnalysis, ManualReviewReason,
        ManualReviewRecord,
    };
    use crate::dao::processed_job_dao::ProcessedJobId;
    use crate::dao::store::JsonStore;

    #[test]
    fn cascade_delete_removes_matching_records_from_all_five_child_tables() {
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
        cascade_delete_in_child_stores(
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
    fn batch_update_stage_updates_jobs_and_records_company_rejection_history() {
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

        let updated = batch_update_stage_in_stores(
            &jobs_store,
            &history_store,
            &["boss-r1".into(), "liepin:r2".into(), "non-existent".into()],
            JobPipelineStage::Rejected,
            "2026-12-02 15:00:00",
            1_760_000_000_000,
        )
        .unwrap();
        assert_eq!(updated, 2);

        let loaded_r1 = jobs_store.get_by_id("boss-r1").unwrap().unwrap();
        assert_eq!(loaded_r1.pipeline_stage, Some(JobPipelineStage::Rejected));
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
        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();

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
        stale_applied.pipeline_stage = Some(JobPipelineStage::Applied);
        // 3. 仅 5 天前的 Pending -> 不应归档
        let fresh_pending = make("fresh-pending", "2026-11-28 09:00:00");
        // 4. 超过 20 天但已回复（is_reply=true）-> 绝不归档
        let mut old_replied = make("old-replied", "2026-11-01 09:00:00");
        old_replied.is_reply = true;
        // 5. 超过 20 天、is_reply=false 但有招聘方消息 -> 绝不归档
        let old_msg_replied = make("old-msg-replied", "2026-11-01 09:00:00");
        // 6. 超过 20 天且在面试阶段 -> 绝不归档
        let mut old_interview = make("old-interview", "2026-11-01 09:00:00");
        old_interview.pipeline_stage = Some(JobPipelineStage::InterviewScheduled);
        // 7. 超过 20 天但已填写 interview_at -> 绝不归档
        let mut old_with_time = make("old-with-time", "2026-11-01 09:00:00");
        old_with_time.interview_at = Some("2026-12-05 14:00".into());
        // 8. 已经归档或婉拒 -> 绝不重复计数或改写
        let mut already_rejected = make("already-rejected", "2026-11-01 09:00:00");
        already_rejected.pipeline_stage = Some(JobPipelineStage::Rejected);
        let mut already_archived = make("already-archived", "2026-11-01 09:00:00");
        already_archived.pipeline_stage = Some(JobPipelineStage::Archived);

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
        let archived_count =
            archive_stale_in_store(&jobs_store, &messages, &HashMap::new(), Some(14), now)
                .unwrap();
        assert_eq!(archived_count, 2);

        assert_eq!(
            jobs_store
                .get_by_id("stale-pending")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            Some(JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store
                .get_by_id("stale-applied")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            Some(JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store
                .get_by_id("fresh-pending")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store
                .get_by_id("old-replied")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store
                .get_by_id("old-msg-replied")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store
                .get_by_id("old-interview")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            Some(JobPipelineStage::InterviewScheduled)
        );
        assert_eq!(
            jobs_store
                .get_by_id("old-with-time")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store
                .get_by_id("already-rejected")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            Some(JobPipelineStage::Rejected)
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
        let added = merge_companies_into_blacklist(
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
        let added_again = merge_companies_into_blacklist(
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
    fn job_crm_patch_serde_distinguishes_omitted_null_clear_and_value() {
        // 1. Omitted fields deserialize to None (no-op); explicit null -> Some(None) (clear)
        let omitted: JobCrmPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.pipeline_stage, None);
        assert_eq!(omitted.interview_at, None);
        assert_eq!(omitted.notes, None);
        assert_eq!(omitted.interview_rounds, None);
        assert_eq!(omitted.offer_package, None);

        let cleared: JobCrmPatch = serde_json::from_str(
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
        initial.pipeline_stage = Some(JobPipelineStage::Offer);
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
        let unchanged = apply_crm_patch_in(
            &jobs_store,
            &history_store,
            "crm-1",
            omitted,
            "2026-12-02 16:00:00",
            1_760_000_000_000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(unchanged.pipeline_stage, Some(JobPipelineStage::Offer));
        assert_eq!(unchanged.interview_at.as_deref(), Some("2026-12-05 14:00"));
        assert_eq!(unchanged.notes.as_deref(), Some("HR面准备"));
        assert_eq!(unchanged.interview_rounds.len(), 1);
        assert!(unchanged.offer_package.is_some());

        // Explicit null + [] clears every CRM field
        let after_clear = apply_crm_patch_in(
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
        let reject_and_blank: JobCrmPatch = serde_json::from_str(
            r#"{
                "pipeline_stage": "rejected",
                "interview_at": "   ",
                "notes": ""
            }"#,
        )
        .unwrap();
        let after_reject = apply_crm_patch_in(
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
            Some(JobPipelineStage::Rejected)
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
        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let history_store =
            JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json").unwrap();
        jobs_store.insert(job("crm-rel-1")).unwrap();

        let patch: JobCrmPatch = serde_json::from_str(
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

        let saved = apply_crm_patch_in(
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
        assert_eq!(
            saved.interview_rounds[0].scheduled_at.as_deref(),
            Some("2026-12-02 15:00")
        );
        assert_eq!(
            saved.interview_rounds[1].scheduled_at.as_deref(),
            Some("2026-12-04 14:30")
        );
        assert_eq!(
            saved.interview_rounds[2].scheduled_at.as_deref(),
            Some("2026-12-10 16:00")
        );
        assert_eq!(
            saved.interview_rounds[3].scheduled_at.as_deref(),
            Some("待 HR 确认时间")
        );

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
        let now = parse_local_datetime("2026-12-02 11:00:00").unwrap();
        normalize_job_relative_interview_times(&mut raw_job, now);
        assert_eq!(raw_job.interview_at.as_deref(), Some("2026-12-05 09:00"));
        assert_eq!(
            raw_job.interview_rounds[0].scheduled_at.as_deref(),
            Some("2026-12-03 14:30")
        );
        assert_eq!(
            raw_job.interview_rounds[1].scheduled_at.as_deref(),
            Some("今天下午")
        );
    }

    #[test]
    fn concurrent_crm_patch_and_rpa_patch_do_not_clobber_each_other() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        // T2-CF24-01 & T4-10: 50 rounds of Barrier(3) concurrent apply_crm_patch_in vs patch_by_id_in
        for round in 0..50usize {
            let dir = tempfile::tempdir().unwrap();
            let store =
                Arc::new(JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap());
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
                let mut patch: JobCrmPatch = serde_json::from_str(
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
                apply_crm_patch_in(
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
                Some(JobPipelineStage::InterviewScheduled),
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
    fn blacklist_merge_skips_empty_and_preserves_short_region_bank_names() {
        // T2-CF11-03
        let mut j_empty = job("j-empty");
        j_empty.company_name = "".into();
        let mut j_bank = job("j-bank");
        j_bank.company_name = "北京银行".into();
        let mut j_branch = job("j-branch");
        j_branch.company_name = "字节跳动（北京）".into();

        let mut blacklist = Vec::new();
        let added = merge_companies_into_blacklist(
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
            merge_companies_into_blacklist(
                &mut blacklist,
                &[j_branch_sh],
                &["j-branch-sh".into()]
            ),
            0
        );
    }

    #[test]
    fn cascade_delete_and_batch_stage_handle_duplicates_empty_and_missing_ids() {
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
            batch_update_stage_in_stores(
                &jobs_store,
                &history_store,
                &[],
                JobPipelineStage::Rejected,
                "2026-12-02 12:00:00",
                1_760_000_000_000,
            )
            .unwrap(),
            0
        );
        assert_eq!(
            batch_update_stage_in_stores(
                &jobs_store,
                &history_store,
                &["nonexistent".into()],
                JobPipelineStage::Rejected,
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
        cascade_delete_in_child_stores(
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
        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let now = parse_local_datetime("2026-12-02 15:00:00").unwrap();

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
        let archived_max =
            archive_stale_in_store(&jobs_store, &[], &HashMap::new(), Some(9999), now).unwrap();
        assert_eq!(archived_max, 1);
        assert_eq!(
            jobs_store
                .get_by_id("very-old-400d")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            Some(JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store
                .get_by_id("two-days-ago")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );

        // Some(0) clamps to 1 day -> archives two-days-ago while protecting today-job and stale-with-rounds
        let archived_min =
            archive_stale_in_store(&jobs_store, &[], &HashMap::new(), Some(0), now).unwrap();
        assert_eq!(archived_min, 1);
        assert_eq!(
            jobs_store
                .get_by_id("two-days-ago")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            Some(JobPipelineStage::Archived)
        );
        assert_eq!(
            jobs_store
                .get_by_id("today-job")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );
        assert_eq!(
            jobs_store
                .get_by_id("stale-with-rounds")
                .unwrap()
                .unwrap()
                .pipeline_stage,
            None
        );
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

        let normalized = normalize_job_tags(&raw);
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
        let omitted: JobCrmPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.tags, None);
        let unchanged = apply_crm_patch_in(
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

        let patch_set: JobCrmPatch =
            serde_json::from_str(r#"{"tags":[" #核心组 ","CORE","core",""]}"#).unwrap();
        let updated = apply_crm_patch_in(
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
        let modified = batch_update_tags_in_store(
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
        let noop = batch_update_tags_in_store(
            &jobs_store,
            &["tag-1".into(), "tag-2".into()],
            Some(&["高薪".into()]),
            Some(&["不存在".into()]),
            "2026-12-03 10:03:00",
        )
        .unwrap();
        assert_eq!(noop, 0);

        // Clear tags via CRM patch []
        let patch_clear: JobCrmPatch = serde_json::from_str(r#"{"tags":[]}"#).unwrap();
        let cleared = apply_crm_patch_in(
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
}
