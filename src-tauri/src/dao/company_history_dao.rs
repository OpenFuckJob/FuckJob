use crate::config::JobFilterConfig;
use crate::dao::job_detail_dao;
use crate::dao::model::{JobDetail, JobPipelineStage};
use crate::dao::store::{BatchResult, Identifiable, JsonStore};
use crate::dao::sync_state_dao::{self, SyncedJobSignal};
use crate::verify;
use anyhow::Result;
use chrono::{Local, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

const DAY_MS: i64 = 86_400_000;

/// 跨平台、跨岗位生命周期持久保留的公司建联与婉拒冷却台账。
///
/// 即使用户在岗位管理里删除了某个岗位，该公司的历史建联时间与婉拒冷却记忆仍保留在这里，
/// 避免后续自动化任务重复触达同一法定实体。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CompanyHistoryRecord {
    pub id: String,
    pub canonical_company: String,
    pub raw_company_name: String,
    pub normalized_title: String,
    pub raw_title: String,
    pub job_id: String,
    pub platform: String,
    pub greeted_at: i64,
    #[serde(default)]
    pub rejected_at: Option<i64>,
}

impl Identifiable for CompanyHistoryRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanyGuardBlock {
    RejectedCooldown {
        days_remaining: u32,
        last_platform: String,
    },
    CrossPlatformDuplicate {
        existing_platform: String,
        existing_title: String,
    },
    CompanyCooldown {
        days_remaining: u32,
        last_platform: String,
    },
}

fn platform_display(platform: &str) -> &str {
    match normalize_platform(platform) {
        "boss" => "BOSS 直聘",
        "liepin" => "猎聘",
        "51job" => "前程无忧",
        other => other,
    }
}

impl CompanyGuardBlock {
    pub fn category(&self) -> &'static str {
        match self {
            Self::RejectedCooldown { .. } | Self::CompanyCooldown { .. } => "company_cooldown",
            Self::CrossPlatformDuplicate { .. } => "cross_platform_dup",
        }
    }

    pub fn matched_rule(&self) -> Option<String> {
        match self {
            Self::RejectedCooldown { .. } => Some("rejected_company_cooldown".to_string()),
            Self::CompanyCooldown { .. } => Some("company_cooldown".to_string()),
            Self::CrossPlatformDuplicate {
                existing_platform, ..
            } => Some(format!("cross_platform_dup:{existing_platform}")),
        }
    }

    pub fn reason(&self, company_name: &str) -> String {
        let company = company_name.trim();
        match self {
            Self::RejectedCooldown {
                days_remaining,
                last_platform,
            } => format!(
                "公司「{}」近期在 {} 明确婉拒，处于婉拒冷却期（剩余约 {} 天），跳过避免重复打扰",
                company,
                platform_display(last_platform),
                days_remaining
            ),
            Self::CrossPlatformDuplicate {
                existing_platform,
                existing_title,
            } => format!(
                "公司「{}」的相同岗位「{}」已在 {} 投递/沟通过，跨平台去重跳过",
                company,
                existing_title.trim(),
                platform_display(existing_platform)
            ),
            Self::CompanyCooldown {
                days_remaining,
                last_platform,
            } => format!(
                "公司「{}」近期已在 {} 建联，处于同公司冷却期（剩余约 {} 天），跳过避免重复骚扰",
                company,
                platform_display(last_platform),
                days_remaining
            ),
        }
    }
}

static STORE: OnceLock<JsonStore<CompanyHistoryRecord>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::<CompanyHistoryRecord>::new(data_dir, "company_history.json")?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("CompanyHistoryDao 已经初始化"))?;
    Ok(())
}

fn store() -> &'static JsonStore<CompanyHistoryRecord> {
    STORE.get().expect("CompanyHistoryDao 未初始化")
}

pub fn list() -> Result<Vec<CompanyHistoryRecord>> {
    store().load_all()
}

pub fn try_list() -> Vec<CompanyHistoryRecord> {
    STORE
        .get()
        .and_then(|store| store.load_all().ok())
        .unwrap_or_default()
}

pub fn try_list_shared() -> Arc<Vec<CompanyHistoryRecord>> {
    STORE
        .get()
        .and_then(|store| store.load_all_shared().ok())
        .unwrap_or_else(|| Arc::new(Vec::new()))
}

pub fn replace_all(items: Vec<CompanyHistoryRecord>) -> Result<()> {
    store().replace_all(items)
}

pub fn batch_upsert<F>(items: Vec<CompanyHistoryRecord>, should_update: F) -> Result<BatchResult>
where
    F: Fn(&CompanyHistoryRecord, &CompanyHistoryRecord) -> bool,
{
    store().batch_upsert(items, should_update)
}

fn normalize_platform(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "51job" || lower == "job51" || lower.starts_with("51job:") {
        "51job"
    } else if lower == "liepin" || lower.starts_with("liepin:") {
        "liepin"
    } else {
        "boss"
    }
}

fn job_platform(job: &JobDetail) -> &'static str {
    if job.platform.eq_ignore_ascii_case("51job") || job.id.starts_with("51job:") {
        "51job"
    } else if job.platform.eq_ignore_ascii_case("liepin") || job.id.starts_with("liepin:") {
        "liepin"
    } else {
        "boss"
    }
}

fn build_record_id(
    job_id: &str,
    platform: &str,
    canonical_company: &str,
    normalized_title: &str,
) -> String {
    let trimmed = job_id.trim();
    if !trimmed.is_empty() {
        trimmed.to_string()
    } else {
        format!(
            "{}:{}:{}",
            normalize_platform(platform),
            canonical_company,
            normalized_title
        )
    }
}

fn record_canonical_company(record: &CompanyHistoryRecord) -> String {
    let recomputed = verify::normalize_company_name(&record.raw_company_name);
    if !recomputed.is_empty() {
        recomputed
    } else {
        verify::normalize_company_name(&record.canonical_company)
    }
}

fn record_normalized_title(record: &CompanyHistoryRecord) -> String {
    let recomputed = verify::normalize_job_title(&record.raw_title);
    if !recomputed.is_empty() {
        recomputed
    } else {
        verify::normalize_job_title(&record.normalized_title)
    }
}

fn parse_local_datetime_ms(value: &str) -> Option<i64> {
    let naive = NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    let dt = Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())?;
    Some(dt.timestamp_millis())
}

fn remaining_cooldown_days(event_ms: i64, cooldown_days: u32, now_ms: i64) -> Option<u32> {
    if cooldown_days == 0 || event_ms <= 0 {
        return None;
    }
    let window_ms = i64::from(cooldown_days).saturating_mul(DAY_MS);
    let elapsed_ms = now_ms.saturating_sub(event_ms);
    if elapsed_ms < window_ms {
        let remaining_ms = window_ms - elapsed_ms;
        let days = ((remaining_ms + DAY_MS - 1) / DAY_MS).max(1);
        Some(days.min(i64::from(u32::MAX)) as u32)
    } else {
        None
    }
}

pub(crate) fn record_greet_in(
    store: &JsonStore<CompanyHistoryRecord>,
    job_id: &str,
    platform: &str,
    company_name: &str,
    title: &str,
    now_ms: i64,
) -> Result<()> {
    let canonical = verify::normalize_company_name(company_name);
    if canonical.is_empty() {
        return Ok(());
    }
    let normalized_title = verify::normalize_job_title(title);
    let norm_platform = normalize_platform(platform).to_string();
    let rec_id = build_record_id(job_id, &norm_platform, &canonical, &normalized_title);
    let job_id_trimmed = job_id.trim().to_string();
    let raw_company = company_name.trim().to_string();
    let raw_title = title.trim().to_string();

    store.transaction(|records| {
        if let Some(existing) = records
            .iter_mut()
            .find(|r| r.id == rec_id || (!job_id_trimmed.is_empty() && r.job_id == job_id_trimmed))
        {
            existing.canonical_company = canonical;
            if !raw_company.is_empty() {
                existing.raw_company_name = raw_company;
            }
            if !normalized_title.is_empty() {
                existing.normalized_title = normalized_title;
            }
            if !raw_title.is_empty() {
                existing.raw_title = raw_title;
            }
            existing.platform = norm_platform;
            existing.greeted_at = existing.greeted_at.max(now_ms);
            return Ok(((), true));
        }

        records.push(CompanyHistoryRecord {
            id: rec_id,
            canonical_company: canonical,
            raw_company_name: raw_company,
            normalized_title,
            raw_title,
            job_id: job_id_trimmed,
            platform: norm_platform,
            greeted_at: now_ms,
            rejected_at: None,
        });
        Ok(((), true))
    })
}

pub fn record_greet(
    job_id: &str,
    platform: &str,
    company_name: &str,
    title: &str,
    now_ms: i64,
) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    record_greet_in(store, job_id, platform, company_name, title, now_ms)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedCompanyEntry {
    pub job_id: String,
    pub company_name: String,
    pub platform: String,
    pub title: String,
    pub rejected_at_ms: i64,
}

struct PreparedRejectedEntry {
    rec_id: String,
    canonical: String,
    raw_company: String,
    normalized_title: String,
    raw_title: String,
    job_id_trimmed: String,
    norm_platform: String,
    rejected_at_ms: i64,
}

pub(crate) fn batch_mark_rejected_in(
    store: &JsonStore<CompanyHistoryRecord>,
    entries: &[RejectedCompanyEntry],
) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }

    let mut prepared = Vec::with_capacity(entries.len());
    for entry in entries {
        let canonical = verify::normalize_company_name(&entry.company_name);
        let job_id_trimmed = entry.job_id.trim().to_string();
        if canonical.is_empty() && job_id_trimmed.is_empty() {
            continue;
        }
        let normalized_title = verify::normalize_job_title(&entry.title);
        let norm_platform = normalize_platform(&entry.platform).to_string();
        let rec_id = build_record_id(&entry.job_id, &norm_platform, &canonical, &normalized_title);
        prepared.push(PreparedRejectedEntry {
            rec_id,
            canonical,
            raw_company: entry.company_name.trim().to_string(),
            normalized_title,
            raw_title: entry.title.trim().to_string(),
            job_id_trimmed,
            norm_platform,
            rejected_at_ms: entry.rejected_at_ms,
        });
    }

    if prepared.is_empty() {
        return Ok(0);
    }

    store.transaction(|records| {
        let mut id_index: HashMap<String, usize> = HashMap::with_capacity(records.len());
        let mut job_id_index: HashMap<String, usize> = HashMap::with_capacity(records.len());
        for (idx, record) in records.iter().enumerate() {
            id_index.entry(record.id.clone()).or_insert(idx);
            if !record.job_id.is_empty() {
                job_id_index.entry(record.job_id.clone()).or_insert(idx);
            }
        }

        let mut touched = 0usize;
        let mut any_changed = false;

        for entry in prepared {
            let existing_idx = match (
                id_index.get(&entry.rec_id).copied(),
                if entry.job_id_trimmed.is_empty() {
                    None
                } else {
                    job_id_index.get(&entry.job_id_trimmed).copied()
                },
            ) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };

            if let Some(idx) = existing_idx {
                let existing = &mut records[idx];
                let next_rejected = existing
                    .rejected_at
                    .map_or(entry.rejected_at_ms, |prev| prev.max(entry.rejected_at_ms));
                let mut changed = existing.rejected_at != Some(next_rejected);
                existing.rejected_at = Some(next_rejected);
                if existing.canonical_company.is_empty() && !entry.canonical.is_empty() {
                    existing.canonical_company = entry.canonical;
                    changed = true;
                }
                if existing.raw_company_name.is_empty() && !entry.raw_company.is_empty() {
                    existing.raw_company_name = entry.raw_company;
                    changed = true;
                }
                if existing.normalized_title.is_empty() && !entry.normalized_title.is_empty() {
                    existing.normalized_title = entry.normalized_title;
                    changed = true;
                }
                if existing.raw_title.is_empty() && !entry.raw_title.is_empty() {
                    existing.raw_title = entry.raw_title;
                    changed = true;
                }
                if changed {
                    any_changed = true;
                    touched += 1;
                }
                continue;
            }

            if entry.canonical.is_empty() {
                continue;
            }

            let new_idx = records.len();
            id_index.entry(entry.rec_id.clone()).or_insert(new_idx);
            if !entry.job_id_trimmed.is_empty() {
                job_id_index
                    .entry(entry.job_id_trimmed.clone())
                    .or_insert(new_idx);
            }
            records.push(CompanyHistoryRecord {
                id: entry.rec_id,
                canonical_company: entry.canonical,
                raw_company_name: entry.raw_company,
                normalized_title: entry.normalized_title,
                raw_title: entry.raw_title,
                job_id: entry.job_id_trimmed,
                platform: entry.norm_platform,
                greeted_at: 0,
                rejected_at: Some(entry.rejected_at_ms),
            });
            any_changed = true;
            touched += 1;
        }

        Ok((touched, any_changed))
    })
}

pub fn batch_mark_rejected(entries: &[RejectedCompanyEntry]) -> Result<usize> {
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    batch_mark_rejected_in(store, entries)
}

pub(crate) fn mark_rejected_in(
    store: &JsonStore<CompanyHistoryRecord>,
    job_id: &str,
    company_name: &str,
    platform: &str,
    title: &str,
    now_ms: i64,
) -> Result<()> {
    let entry = RejectedCompanyEntry {
        job_id: job_id.to_string(),
        company_name: company_name.to_string(),
        platform: platform.to_string(),
        title: title.to_string(),
        rejected_at_ms: now_ms,
    };
    batch_mark_rejected_in(store, &[entry]).map(|_| ())
}

pub fn mark_rejected(
    job_id: &str,
    company_name: &str,
    platform: &str,
    title: &str,
    now_ms: i64,
) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    mark_rejected_in(store, job_id, company_name, platform, title, now_ms)
}

/// 纯函数护栏判定：按优先级检查婉拒冷却、跨平台同岗去重、同公司建联冷却。
pub(crate) fn evaluate_company_guard(
    company_name: &str,
    title: &str,
    current_platform: &str,
    config: &JobFilterConfig,
    now_ms: i64,
    history: &[CompanyHistoryRecord],
    jobs: &[JobDetail],
    signals: &HashMap<String, SyncedJobSignal>,
) -> Option<CompanyGuardBlock> {
    let canonical = verify::normalize_company_name(company_name);
    if canonical.is_empty() {
        return None;
    }
    let norm_title = verify::normalize_job_title(title);
    let cur_platform = normalize_platform(current_platform);

    // 1. 婉拒冷却期（同时检查持久化台账与历史岗位状态兜底）
    if config.rejected_company_cooldown_days > 0 {
        let mut latest_rejection: Option<(i64, String)> = None;

        for rec in history {
            if record_canonical_company(rec) != canonical {
                continue;
            }
            if let Some(rej_ms) = rec.rejected_at.filter(|ts| *ts > 0) {
                if latest_rejection
                    .as_ref()
                    .is_none_or(|(prev_ts, _)| rej_ms > *prev_ts)
                {
                    latest_rejection = Some((rej_ms, normalize_platform(&rec.platform).to_string()));
                }
            }
        }

        for job in jobs {
            if verify::normalize_company_name(&job.company_name) != canonical {
                continue;
            }
            let rejected_ts = if job.pipeline_stage == Some(JobPipelineStage::Rejected) {
                parse_local_datetime_ms(&job.updated_at)
                    .or_else(|| parse_local_datetime_ms(&job.created_at))
            } else if let Some(sig) = signals.get(&job.id).filter(|s| s.rejected_by_platform) {
                sig.last_message_at
                    .filter(|ts| *ts > 0)
                    .or_else(|| parse_local_datetime_ms(&sig.updated_at))
                    .or_else(|| parse_local_datetime_ms(&job.updated_at))
            } else {
                None
            };
            if let Some(rej_ms) = rejected_ts.filter(|ts| *ts > 0) {
                if latest_rejection
                    .as_ref()
                    .is_none_or(|(prev_ts, _)| rej_ms > *prev_ts)
                {
                    latest_rejection = Some((rej_ms, job_platform(job).to_string()));
                }
            }
        }

        if let Some((rej_ms, last_platform)) = latest_rejection {
            if let Some(days_remaining) =
                remaining_cooldown_days(rej_ms, config.rejected_company_cooldown_days, now_ms)
            {
                return Some(CompanyGuardBlock::RejectedCooldown {
                    days_remaining,
                    last_platform,
                });
            }
        }
    }

    // 2. 跨平台同公司同岗去重
    if config.enable_cross_platform_dedup && !norm_title.is_empty() {
        for rec in history {
            let rec_platform = normalize_platform(&rec.platform);
            if rec_platform == cur_platform {
                continue;
            }
            if record_canonical_company(rec) == canonical
                && record_normalized_title(rec) == norm_title
            {
                return Some(CompanyGuardBlock::CrossPlatformDuplicate {
                    existing_platform: rec_platform.to_string(),
                    existing_title: if rec.raw_title.trim().is_empty() {
                        title.trim().to_string()
                    } else {
                        rec.raw_title.clone()
                    },
                });
            }
        }

        for job in jobs {
            let plat = job_platform(job);
            if plat == cur_platform {
                continue;
            }
            if verify::normalize_company_name(&job.company_name) == canonical
                && verify::normalize_job_title(&job.title) == norm_title
            {
                return Some(CompanyGuardBlock::CrossPlatformDuplicate {
                    existing_platform: plat.to_string(),
                    existing_title: job.title.clone(),
                });
            }
        }
    }

    // 3. 同公司建联冷却期
    if config.company_cooldown_days > 0 {
        let mut latest_greet: Option<(i64, String)> = None;

        for rec in history {
            if record_canonical_company(rec) != canonical || rec.greeted_at <= 0 {
                continue;
            }
            if latest_greet
                .as_ref()
                .is_none_or(|(prev_ts, _)| rec.greeted_at > *prev_ts)
            {
                latest_greet = Some((rec.greeted_at, normalize_platform(&rec.platform).to_string()));
            }
        }

        for job in jobs {
            if verify::normalize_company_name(&job.company_name) != canonical {
                continue;
            }
            if let Some(created_ms) = parse_local_datetime_ms(&job.created_at) {
                if latest_greet
                    .as_ref()
                    .is_none_or(|(prev_ts, _)| created_ms > *prev_ts)
                {
                    latest_greet = Some((created_ms, job_platform(job).to_string()));
                }
            }
        }

        if let Some((greet_ms, last_platform)) = latest_greet {
            if let Some(days_remaining) =
                remaining_cooldown_days(greet_ms, config.company_cooldown_days, now_ms)
            {
                return Some(CompanyGuardBlock::CompanyCooldown {
                    days_remaining,
                    last_platform,
                });
            }
        }
    }

    None
}

pub fn check_company_guard(
    company_name: &str,
    title: &str,
    current_platform: &str,
    config: &JobFilterConfig,
    now_ms: i64,
) -> Option<CompanyGuardBlock> {
    if verify::normalize_company_name(company_name).is_empty() {
        return None;
    }
    let history = try_list_shared();
    let jobs = job_detail_dao::try_list_shared();
    let signals = sync_state_dao::list_signals();
    evaluate_company_guard(
        company_name,
        title,
        current_platform,
        config,
        now_ms,
        &history,
        &jobs,
        &signals,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_app_config;

    fn sample_job(
        id: &str,
        platform: &str,
        company_name: &str,
        title: &str,
        created_at: &str,
        stage: Option<JobPipelineStage>,
    ) -> JobDetail {
        JobDetail {
            source_kind: None,
            resume_delivery_pending: false,
            source_url: None,
            id: id.into(),
            platform: platform.into(),
            source_task_id: None,
            profile_id: None,
            profile_name: None,
            profile_snapshot_id: None,
            search_query: None,
            greet_mode: None,
            greet_variant: None,
            title: title.into(),
            company_name: company_name.into(),
            detail: String::new(),
            salary: String::new(),
            location: None,
            is_reply: false,
            is_send_resume: false,
            pipeline_stage: stage,
            notes: None,
            interview_at: None,
            interview_rounds: Vec::new(),
            offer_package: None,
            tags: Vec::new(),
            recruiter_active_time: None,
            pre_match_score: None,
            pre_match_reason: None,
            created_at: created_at.into(),
            resume_sent_at: None,
            updated_at: created_at.into(),
        }
    }

    #[test]
    fn cross_platform_entity_matching_enforces_company_cooldown_and_expires_after_window() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json")
            .unwrap();
        let day0 = 1_760_000_000_000i64;
        record_greet_in(&store, "boss-1", "boss", "字节跳动", "后端工程师", day0).unwrap();

        let mut cfg = default_app_config().job_filter_config;
        cfg.company_cooldown_days = 7;
        cfg.enable_cross_platform_dedup = false;

        let history = store.load_all().unwrap();
        // 3 days later, querying legal entity name on 51job is blocked with 4 days remaining
        let block = evaluate_company_guard(
            "北京字节跳动科技有限公司",
            "基础架构研发",
            "51job",
            &cfg,
            day0 + 3 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(
            block,
            Some(CompanyGuardBlock::CompanyCooldown {
                days_remaining: 4,
                last_platform: "boss".to_string(),
            })
        );

        // Exactly 7 days later, cooldown expires
        let after = evaluate_company_guard(
            "北京字节跳动网络技术有限公司",
            "基础架构研发",
            "51job",
            &cfg,
            day0 + 7 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(after, None);
    }

    #[test]
    fn rejection_cooldown_survives_job_deletion_and_takes_priority() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json")
            .unwrap();
        let day0 = 1_760_000_000_000i64;
        record_greet_in(&store, "boss-rej-1", "boss", "腾讯科技（深圳）有限公司", "Rust 开发", day0)
            .unwrap();
        mark_rejected_in(
            &store,
            "boss-rej-1",
            "腾讯科技（深圳）有限公司",
            "boss",
            "Rust 开发",
            day0 + DAY_MS,
        )
        .unwrap();

        let mut cfg = default_app_config().job_filter_config;
        cfg.company_cooldown_days = 7;
        cfg.rejected_company_cooldown_days = 30;
        cfg.enable_cross_platform_dedup = true;

        // Even with empty `jobs` slice (simulating deleted job), rejection memory persists!
        let history = store.load_all().unwrap();
        let block = evaluate_company_guard(
            "腾讯",
            "Rust 开发",
            "liepin",
            &cfg,
            day0 + 10 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(
            block,
            Some(CompanyGuardBlock::RejectedCooldown {
                days_remaining: 21,
                last_platform: "boss".to_string(),
            })
        );

        // After 30 days from rejection (day0 + 31 days), rejection cooldown expires
        let after = evaluate_company_guard(
            "腾讯",
            "全新不同岗位",
            "liepin",
            &cfg,
            day0 + 31 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(after, None);
    }

    #[test]
    fn cross_platform_company_and_title_dedup_catches_normalized_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json")
            .unwrap();
        let day0 = 1_760_000_000_000i64;
        record_greet_in(
            &store,
            "boss-dup-1",
            "boss",
            "字节跳动(上海)",
            "高级Rust开发工程师(急招)",
            day0,
        )
        .unwrap();

        let mut cfg = default_app_config().job_filter_config;
        cfg.enable_cross_platform_dedup = true;
        cfg.company_cooldown_days = 0;

        let history = store.load_all().unwrap();

        // Different platform + same canonical company + same normalized title -> blocked
        let dup = evaluate_company_guard(
            "北京字节跳动科技有限公司",
            "高级 Rust 开发工程师 - 上海",
            "51job",
            &cfg,
            day0 + 100 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(
            dup,
            Some(CompanyGuardBlock::CrossPlatformDuplicate {
                existing_platform: "boss".to_string(),
                existing_title: "高级Rust开发工程师(急招)".to_string(),
            })
        );

        // Same platform does NOT trigger CrossPlatformDuplicate
        let same_plat = evaluate_company_guard(
            "北京字节跳动科技有限公司",
            "高级 Rust 开发工程师",
            "boss",
            &cfg,
            day0 + 100 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(same_plat, None);

        // Different title on another platform is allowed when cooldown is 0
        let diff_title = evaluate_company_guard(
            "北京字节跳动科技有限公司",
            "前端架构师",
            "51job",
            &cfg,
            day0 + 100 * DAY_MS,
            &history,
            &[],
            &HashMap::new(),
        );
        assert_eq!(diff_title, None);

        // Fallback check against legacy JobDetail when company_history is empty
        let legacy_job = sample_job(
            "liepin:999",
            "liepin",
            "阿里巴巴（中国）网络技术有限公司",
            "大模型应用工程师(J11355)",
            "2026-11-01 10:00:00",
            None,
        );
        let fallback_dup = evaluate_company_guard(
            "阿里巴巴",
            "大模型应用工程师",
            "boss",
            &cfg,
            day0,
            &[],
            &[legacy_job],
            &HashMap::new(),
        );
        assert_eq!(
            fallback_dup,
            Some(CompanyGuardBlock::CrossPlatformDuplicate {
                existing_platform: "liepin".to_string(),
                existing_title: "大模型应用工程师(J11355)".to_string(),
            })
        );
    }

    #[test]
    fn fallback_rejected_job_detail_enforces_rejection_cooldown() {
        let mut cfg = default_app_config().job_filter_config;
        cfg.rejected_company_cooldown_days = 14;
        cfg.enable_cross_platform_dedup = false;

        let rej_job = sample_job(
            "boss-legacy-rej",
            "boss",
            "字节跳动(上海)",
            "后端工程师",
            "2026-12-01 10:00:00",
            Some(JobPipelineStage::Rejected),
        );
        let now_ms = parse_local_datetime_ms("2026-12-05 10:00:00").unwrap();
        let block = evaluate_company_guard(
            "北京字节跳动科技有限公司",
            "其他岗位",
            "liepin",
            &cfg,
            now_ms,
            &[],
            &[rej_job],
            &HashMap::new(),
        );
        assert_eq!(
            block,
            Some(CompanyGuardBlock::RejectedCooldown {
                days_remaining: 10,
                last_platform: "boss".to_string(),
            })
        );
    }

    #[test]
    fn placeholder_company_names_never_poison_history_or_trigger_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json")
            .unwrap();
        let day0 = 1_760_000_000_000i64;

        // Recording placeholder names is ignored completely
        record_greet_in(&store, "boss-u1", "boss", "未知公司", "Rust 工程师", day0).unwrap();
        record_greet_in(&store, "boss-u2", "boss", "BOSS 会话", "Rust 工程师", day0).unwrap();
        mark_rejected_in(&store, "boss-u1", "未知公司", "boss", "Rust 工程师", day0).unwrap();
        assert!(store.load_all_shared().unwrap().is_empty());

        // Even if legacy JobDetail or history records already hold placeholder names,
        // evaluate_company_guard never triggers cooldown or cross-platform duplicate
        let mut cfg = default_app_config().job_filter_config;
        cfg.company_cooldown_days = 14;
        cfg.rejected_company_cooldown_days = 30;
        cfg.enable_cross_platform_dedup = true;

        let legacy_unknown = sample_job(
            "liepin:u1",
            "liepin",
            "未知公司",
            "Rust 工程师",
            "2026-12-01 10:00:00",
            Some(JobPipelineStage::Rejected),
        );
        let legacy_boss_chat = sample_job(
            "boss:u2",
            "boss",
            "BOSS 会话",
            "Rust 工程师",
            "2026-12-01 10:00:00",
            Some(JobPipelineStage::Rejected),
        );
        let now_ms = parse_local_datetime_ms("2026-12-02 10:00:00").unwrap();
        for placeholder in ["未知公司", "BOSS 会话", "猎聘会话", "unknown"] {
            assert_eq!(
                evaluate_company_guard(
                    placeholder,
                    "Rust 工程师",
                    "51job",
                    &cfg,
                    now_ms,
                    &[],
                    &[legacy_unknown.clone(), legacy_boss_chat.clone()],
                    &HashMap::new(),
                ),
                None,
                "placeholder `{placeholder}` must never trigger company guard"
            );
        }
    }

    #[test]
    fn batch_mark_rejected_in_updates_existing_inserts_new_and_deduplicates_in_single_tx() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::<CompanyHistoryRecord>::new(dir.path(), "company_history.json")
            .unwrap();
        let day0 = 1_760_000_000_000i64;
        record_greet_in(&store, "boss-1", "boss", "字节跳动(上海)", "后端工程师", day0).unwrap();

        let entries = vec![
            RejectedCompanyEntry {
                job_id: "boss-1".into(),
                company_name: "字节跳动(上海)".into(),
                platform: "boss".into(),
                title: "后端工程师".into(),
                rejected_at_ms: day0 + 10_000,
            },
            // 同批次重复且更晚的时间戳应合并取最大值
            RejectedCompanyEntry {
                job_id: "boss-1".into(),
                company_name: "字节跳动(上海)".into(),
                platform: "boss".into(),
                title: "后端工程师".into(),
                rejected_at_ms: day0 + 50_000,
            },
            // 新公司记录应一次性插入
            RejectedCompanyEntry {
                job_id: "boss-2".into(),
                company_name: "美团科技".into(),
                platform: "boss".into(),
                title: "Rust 开发".into(),
                rejected_at_ms: day0 + 20_000,
            },
            // 占位公司名且无既有记录应被忽略
            RejectedCompanyEntry {
                job_id: "boss-placeholder".into(),
                company_name: "未知公司".into(),
                platform: "boss".into(),
                title: "Rust 开发".into(),
                rejected_at_ms: day0 + 30_000,
            },
        ];

        let touched = batch_mark_rejected_in(&store, &entries).unwrap();
        assert_eq!(touched, 3);

        let records = store.load_all().unwrap();
        assert_eq!(records.len(), 2);
        let byte_rec = records.iter().find(|r| r.job_id == "boss-1").unwrap();
        assert_eq!(byte_rec.greeted_at, day0);
        assert_eq!(byte_rec.rejected_at, Some(day0 + 50_000));
        let meituan_rec = records.iter().find(|r| r.job_id == "boss-2").unwrap();
        assert_eq!(meituan_rec.rejected_at, Some(day0 + 20_000));

        // 幂等重放不触发写盘也不计数
        let repeat = batch_mark_rejected_in(&store, &entries).unwrap();
        assert_eq!(repeat, 0);
    }
}
