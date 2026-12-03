use crate::dao::model::{JobDetail, JobPipelineStage};
use crate::dao::store::{BatchResult, JsonStore};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

static STORE: OnceLock<JsonStore<JobDetail>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::<JobDetail>::new(data_dir, "job_details.json")?;
    store.transaction(|jobs| {
        let mut changed = false;
        for job in jobs {
            let before = job.source_url.clone();
            fill_source_url(job);
            changed |= before != job.source_url;
        }
        Ok(((), changed))
    })?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("JobDetailDao 已经初始化"))?;
    Ok(())
}

fn store() -> &'static JsonStore<JobDetail> {
    STORE.get().expect("JobDetailDao 未初始化")
}

pub fn list() -> Result<Vec<JobDetail>> {
    store().load_all()
}

/// 零拷贝只读列表（命中缓存直接共享 `Arc<Vec<JobDetail>>`，适合高频扫描/统计路径）。
pub fn list_shared() -> Result<Arc<Vec<JobDetail>>> {
    store().load_all_shared()
}

/// 在初始化前也能安全调用的只读列表（供托盘刷新等非关键路径使用）。
pub fn try_list() -> Vec<JobDetail> {
    STORE
        .get()
        .and_then(|store| store.load_all().ok())
        .unwrap_or_default()
}

/// 在初始化前也能安全调用的零拷贝只读列表（供同公司护栏、托盘刷新、提醒扫描使用）。
pub fn try_list_shared() -> Arc<Vec<JobDetail>> {
    STORE
        .get()
        .and_then(|store| store.load_all_shared().ok())
        .unwrap_or_else(|| Arc::new(Vec::new()))
}

pub fn get_by_id(id: &str) -> Result<Option<JobDetail>> {
    store().get_by_id(id)
}

/// 平台侧有时会给出带/不带平台前缀的岗位标识，按两种形式查找归属。
pub fn find_by_platform_job_id(platform: &str, id: &str) -> Result<Option<JobDetail>> {
    let jobs = store().load_all_shared()?;
    if let Some(job) = jobs.iter().find(|job| job.id == id) {
        return Ok(Some(job.clone()));
    }
    let prefixed = format!("{platform}:{id}");
    if let Some(job) = jobs.iter().find(|job| job.id == prefixed) {
        return Ok(Some(job.clone()));
    }
    Ok(jobs
        .iter()
        .find(|job| {
            job.platform.eq_ignore_ascii_case(platform)
                && job
                    .id
                    .strip_prefix(&format!("{platform}:"))
                    .unwrap_or(&job.id)
                    == id
        })
        .cloned())
}

pub fn create(mut job: JobDetail) -> Result<()> {
    fill_source_url(&mut job);
    let inserted = store().transaction(|jobs| {
        let added = insert_if_absent(jobs, job);
        Ok((added, added))
    })?;
    if inserted {
        super::notify_job_data_changed();
    }
    Ok(())
}

fn insert_if_absent(jobs: &mut Vec<JobDetail>, job: JobDetail) -> bool {
    if jobs.iter().any(|existing| existing.id == job.id) {
        return false;
    }
    jobs.push(job);
    true
}

pub(crate) fn patch_by_id_in<F>(
    store: &JsonStore<JobDetail>,
    id: &str,
    mut patch: F,
) -> Result<(Option<JobDetail>, bool)>
where
    F: FnMut(&mut JobDetail) -> bool,
{
    store.transaction(|jobs| {
        let (result, modified) = patch_in_slice(jobs, id, &mut patch);
        Ok(((result, modified), modified))
    })
}

pub fn patch_by_id<F>(id: &str, patch: F) -> Result<Option<JobDetail>>
where
    F: FnMut(&mut JobDetail) -> bool,
{
    let (patched, changed) = patch_by_id_in(store(), id, patch)?;
    if changed {
        super::notify_job_data_changed();
    }
    Ok(patched)
}

fn patch_in_slice<F>(jobs: &mut [JobDetail], id: &str, patch: &mut F) -> (Option<JobDetail>, bool)
where
    F: FnMut(&mut JobDetail) -> bool,
{
    let Some(job) = jobs.iter_mut().find(|job| job.id == id) else {
        return (None, false);
    };
    let modified = patch(job);
    if modified {
        fill_source_url(job);
    }
    (Some(job.clone()), modified)
}

pub fn update(id: &str, mut job: JobDetail) -> Result<bool> {
    fill_source_url(&mut job);
    let changed=store().update_by_id(id, job)?;
    if changed { super::notify_job_data_changed(); }
    Ok(changed)
}

pub fn delete(id: &str) -> Result<bool> {
    let changed=store().delete_by_id(id)?;
    if changed { super::notify_job_data_changed(); }
    Ok(changed)
}

pub fn delete_many(ids: &[String]) -> Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let id_set: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    let removed = store().transaction(|jobs| {
        let before = jobs.len();
        jobs.retain(|job| !id_set.contains(job.id.as_str()));
        let count = before.saturating_sub(jobs.len());
        Ok((count, count > 0))
    })?;
    if removed > 0 {
        super::notify_job_data_changed();
    }
    Ok(removed)
}

/// 统计某个平台今天已新建联的岗位数，用于反封号每日配额护栏与工作台进度展示。
pub fn count_today_for_platform(platform: &str) -> Result<u32> {
    let today_prefix = chrono::Local::now().format("%Y-%m-%d").to_string();
    let jobs = store().load_all_shared()?;
    Ok(count_jobs_on_date_for_platform(&jobs, platform, &today_prefix))
}

pub(crate) fn count_jobs_on_date_for_platform(
    jobs: &[JobDetail],
    platform: &str,
    date_prefix: &str,
) -> u32 {
    jobs.iter()
        .filter(|job| {
            let job_platform = if job.platform == "51job" || job.id.starts_with("51job:") {
                "51job"
            } else if job.platform == "liepin" || job.id.starts_with("liepin:") {
                "liepin"
            } else {
                "boss"
            };
            job_platform.eq_ignore_ascii_case(platform)
                && job.created_at.trim().starts_with(date_prefix)
        })
        .count() as u32
}

/// 统计同一公司已建联的岗位数（按法定实体标准化公司名匹配），供同公司建联上限使用。
pub fn count_by_company_normalized(company_name: &str) -> Result<u32> {
    let target = crate::verify::normalize_company_name(company_name);
    if target.is_empty() {
        return Ok(0);
    }
    let jobs = store().load_all_shared()?;
    Ok(count_by_company_normalized_in(&jobs, company_name))
}

pub(crate) fn count_by_company_normalized_in(jobs: &[JobDetail], company_name: &str) -> u32 {
    let target = crate::verify::normalize_company_name(company_name);
    if target.is_empty() {
        return 0;
    }
    jobs.iter()
        .filter(|job| crate::verify::normalize_company_name(&job.company_name) == target)
        .count() as u32
}

pub fn find_by_company(name: &str) -> Result<Vec<JobDetail>> {
    let name_lower = name.to_lowercase();
    store().query(|j| j.company_name.to_lowercase().contains(&name_lower))
}

pub fn find_replied() -> Result<Vec<JobDetail>> {
    store().query(|j| j.is_reply)
}

pub fn find_resume_sent() -> Result<Vec<JobDetail>> {
    store().query(|j| j.is_send_resume)
}

fn merge_upsert_into_slice<F>(
    items: &mut Vec<JobDetail>,
    incoming: Vec<JobDetail>,
    should_update: F,
) -> BatchResult
where
    F: Fn(&JobDetail, &JobDetail) -> bool,
{
    let mut index_map: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .map(|(i, item)| (item.id.clone(), i))
        .collect();
    let mut result = BatchResult::default();
    for mut incoming_item in incoming {
        fill_source_url(&mut incoming_item);
        if let Some(&idx) = index_map.get(&incoming_item.id) {
            if should_update(&items[idx], &incoming_item) {
                if incoming_item.interview_rounds.is_empty()
                    && !items[idx].interview_rounds.is_empty()
                {
                    incoming_item.interview_rounds = items[idx].interview_rounds.clone();
                }
                if incoming_item.offer_package.is_none() && items[idx].offer_package.is_some() {
                    incoming_item.offer_package = items[idx].offer_package.clone();
                }
                if incoming_item.tags.is_empty() && !items[idx].tags.is_empty() {
                    incoming_item.tags = items[idx].tags.clone();
                }
                if incoming_item
                    .greet_variant
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(str::is_empty)
                    && items[idx].greet_variant.is_some()
                {
                    incoming_item.greet_variant = items[idx].greet_variant.clone();
                }
                items[idx] = incoming_item;
                result.updated += 1;
            }
        } else {
            index_map.insert(incoming_item.id.clone(), items.len());
            items.push(incoming_item);
            result.added += 1;
        }
    }
    result
}

pub fn batch_upsert<F>(items: Vec<JobDetail>, should_update: F) -> Result<BatchResult>
where
    F: Fn(&JobDetail, &JobDetail) -> bool,
{
    let result = store().transaction(|existing| {
        let res = merge_upsert_into_slice(existing, items, &should_update);
        let changed = res.added > 0 || res.updated > 0;
        Ok((res, changed))
    })?;
    if result.added > 0 || result.updated > 0 {
        super::notify_job_data_changed();
    }
    Ok(result)
}

pub(crate) fn batch_update_stage_in(
    store: &JsonStore<JobDetail>,
    ids: &[String],
    stage: JobPipelineStage,
    updated_at: &str,
) -> Result<Vec<JobDetail>> {
    let id_set: HashSet<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.trim().is_empty())
        .collect();
    if id_set.is_empty() {
        return Ok(Vec::new());
    }
    store.transaction(|jobs| {
        let mut updated = Vec::new();
        for job in jobs.iter_mut() {
            if id_set.contains(job.id.as_str()) {
                job.pipeline_stage = Some(stage);
                job.updated_at = updated_at.to_string();
                fill_source_url(job);
                updated.push(job.clone());
            }
        }
        let changed = !updated.is_empty();
        Ok((updated, changed))
    })
}

pub fn batch_update_stage(
    ids: &[String],
    stage: JobPipelineStage,
    updated_at: &str,
) -> Result<Vec<JobDetail>> {
    let updated = batch_update_stage_in(store(), ids, stage, updated_at)?;
    if !updated.is_empty() {
        super::notify_job_data_changed();
    }
    Ok(updated)
}

pub(crate) fn batch_update_tags_in<F>(
    store: &JsonStore<JobDetail>,
    ids: &[String],
    updated_at: &str,
    mut transform: F,
) -> Result<usize>
where
    F: FnMut(&[String]) -> Vec<String>,
{
    let id_set: HashSet<&str> = ids
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    if id_set.is_empty() {
        return Ok(0);
    }
    store.transaction(|jobs| {
        let mut modified = 0usize;
        for job in jobs.iter_mut() {
            if id_set.contains(job.id.as_str()) {
                let next_tags = transform(&job.tags);
                if next_tags != job.tags {
                    job.tags = next_tags;
                    job.updated_at = updated_at.to_string();
                    fill_source_url(job);
                    modified += 1;
                }
            }
        }
        Ok((modified, modified > 0))
    })
}

pub fn batch_update_tags<F>(
    ids: &[String],
    updated_at: &str,
    transform: F,
) -> Result<usize>
where
    F: FnMut(&[String]) -> Vec<String>,
{
    let modified = batch_update_tags_in(store(), ids, updated_at, transform)?;
    if modified > 0 {
        super::notify_job_data_changed();
    }
    Ok(modified)
}

pub fn replace_all(mut items: Vec<JobDetail>) -> Result<()> {
    for job in &mut items { fill_source_url(job); }
    store().replace_all(items)?;
    super::notify_job_data_changed();
    Ok(())
}

/// The UI may resolve a pending application while its worker confirms success.
/// Re-check under the same mutation lock, so a stale retry cannot undo success.
pub fn resolve_job51_delivery(id: &str, delivered: bool) -> Result<JobDetail> {
    let job=store().transaction(|jobs| {
        let job=jobs.iter_mut().find(|job|job.id==id).ok_or_else(|| anyhow::anyhow!("岗位不存在"))?;
        if job.platform != "51job" || !id.starts_with("51job:") { anyhow::bail!("该操作仅用于51job投递确认"); }
        if !job.resume_delivery_pending {
            if job.is_send_resume == delivered {
                if delivered && job.resume_sent_at.is_none() {
                    job.resume_sent_at=Some(job.updated_at.clone());
                    return Ok((job.clone(),true));
                }
                return Ok((job.clone(),false));
            }
            anyhow::bail!("该岗位的投递状态已变化，请刷新后核对");
        }
        job.resume_delivery_pending=false;
        job.is_send_resume=delivered;
        job.updated_at=chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        job.resume_sent_at=delivered.then(||job.updated_at.clone());
        Ok((job.clone(),true))
    })?;
    super::notify_job_data_changed();
    Ok(job)
}

/// Historical records retain stable platform IDs. Restore their canonical JD URL;
/// captured URLs always win, including their original query parameters.
fn fill_source_url(job: &mut JobDetail) {
    if job.source_url.as_deref().is_some_and(|url| !url.trim().is_empty()) { return; }
    let (platform, id) = job.id.split_once(':').unwrap_or((job.platform.as_str(), &job.id));
    let platform = if platform.is_empty() { "boss" } else { platform };
    let id = if platform == "liepin" { id.strip_suffix(".shtml").unwrap_or(id) } else { id };
    job.source_url = match platform {
        "boss" if (16..=100).contains(&id.len()) && id.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'-')
            && !id.starts_with("manual-") => Some(format!("https://www.zhipin.com/job_detail/{id}.html")),
        "liepin" if (6..=20).contains(&id.len()) && id.bytes().all(|ch| ch.is_ascii_digit()) =>
            Some(format!("https://www.liepin.com/job/{id}.shtml")),
        "51job" if (6..=20).contains(&id.len()) && id.bytes().all(|ch| ch.is_ascii_digit()) =>
            Some(format!("https://we.51job.com/pc/jobdetail?jobId={id}")),
        _ => None,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    fn job(id: &str, platform: &str) -> JobDetail {
        serde_json::from_value(serde_json::json!({"id":id,"platform":platform,"title":"岗位","company_name":"公司",
            "detail":"职责","salary":"","location":null,"is_reply":false,"is_send_resume":true,
            "created_at":"now","resume_sent_at":"now","updated_at":"now"})).unwrap()
    }
    #[test]
    fn restores_canonical_urls_for_stable_legacy_ids_but_never_overwrites_captured_urls() {
        let mut boss=job("a5de0e2bc67cb6a90nFz3925FlpZ", "boss");
        fill_source_url(&mut boss);
        assert_eq!(boss.source_url.as_deref(),Some("https://www.zhipin.com/job_detail/a5de0e2bc67cb6a90nFz3925FlpZ.html"));
        let mut liepin=job("liepin:123456789", "liepin");
        fill_source_url(&mut liepin);
        assert_eq!(liepin.source_url.as_deref(),Some("https://www.liepin.com/job/123456789.shtml"));
        let mut legacy_suffix=job("liepin:1970857929.shtml", "liepin");
        fill_source_url(&mut legacy_suffix);
        assert_eq!(legacy_suffix.source_url.as_deref(),Some("https://www.liepin.com/job/1970857929.shtml"));
        liepin.source_url=Some("https://www.liepin.com/job/123456789.shtml?original=1".into());
        fill_source_url(&mut liepin);
        assert!(liepin.source_url.unwrap().ends_with("?original=1"));
        let mut manual=job("manual-unknown-position", "boss");
        fill_source_url(&mut manual);
        assert!(manual.source_url.is_none());
    }

    #[test]
    fn insert_if_absent_prevents_duplicate_job_ids() {
        let mut jobs = vec![job("boss-1", "boss")];
        assert!(!insert_if_absent(&mut jobs, job("boss-1", "boss")));
        assert_eq!(jobs.len(), 1);
        assert!(insert_if_absent(&mut jobs, job("boss-2", "boss")));
        assert_eq!(jobs.len(), 2);
    }

    #[test]
    fn patch_in_slice_updates_only_targeted_fields_and_preserves_user_crm_edits() {
        let mut item = job("boss-1", "boss");
        item.pipeline_stage = Some(crate::dao::model::JobPipelineStage::InterviewScheduled);
        item.notes = Some("二面准备系统设计".into());
        item.interview_at = Some("2026-12-01 14:00".into());
        item.interview_rounds = vec![crate::dao::model::InterviewRound {
            id: "r1".into(),
            round_name: "一面".into(),
            scheduled_at: Some("2026-12-01 14:00".into()),
            interviewer: Some("张工".into()),
            meeting_link: Some("https://meeting.tencent.com/dm/abc".into()),
            outcome: Some("passed".into()),
            notes: Some("问了 Tokio 调度".into()),
        }];
        item.offer_package = Some(crate::dao::model::OfferPackage {
            base_monthly_k: Some(35.0),
            months: Some(15.0),
            ..Default::default()
        });
        let mut jobs = vec![item];

        let (patched, changed) = patch_in_slice(&mut jobs, "boss-1", &mut |job| {
            job.is_reply = true;
            true
        });
        assert!(changed);
        let patched = patched.unwrap();
        assert!(patched.is_reply);
        assert_eq!(
            patched.pipeline_stage,
            Some(crate::dao::model::JobPipelineStage::InterviewScheduled)
        );
        assert_eq!(patched.notes.as_deref(), Some("二面准备系统设计"));
        assert_eq!(patched.interview_at.as_deref(), Some("2026-12-01 14:00"));
        assert_eq!(patched.interview_rounds.len(), 1);
        assert_eq!(patched.interview_rounds[0].round_name, "一面");
        assert_eq!(
            patched.offer_package.as_ref().and_then(|p| p.base_monthly_k),
            Some(35.0)
        );

        let (missing, missing_changed) = patch_in_slice(&mut jobs, "nope", &mut |_| true);
        assert!(missing.is_none());
        assert!(!missing_changed);
    }

    #[test]
    fn merge_upsert_preserves_existing_interview_rounds_and_offer_package_when_incoming_empty() {
        let mut existing = job("boss-1", "boss");
        existing.interview_rounds = vec![crate::dao::model::InterviewRound {
            id: "r1".into(),
            round_name: "技术一面".into(),
            outcome: Some("passed".into()),
            ..Default::default()
        }];
        existing.offer_package = Some(crate::dao::model::OfferPackage {
            base_monthly_k: Some(40.0),
            months: Some(16.0),
            ..Default::default()
        });
        existing.tags = vec!["内推".into(), "高薪".into()];
        existing.greet_variant = Some("成果导向".into());

        let mut incoming = job("boss-1", "boss");
        incoming.is_reply = true;
        incoming.updated_at = "2026-12-02 12:00:00".into();

        let mut items = vec![existing];
        let res = merge_upsert_into_slice(&mut items, vec![incoming], |_, _| true);
        assert_eq!(res.updated, 1);
        assert_eq!(res.added, 0);
        assert!(items[0].is_reply);
        assert_eq!(items[0].interview_rounds.len(), 1);
        assert_eq!(items[0].interview_rounds[0].round_name, "技术一面");
        assert_eq!(
            items[0].offer_package.as_ref().and_then(|o| o.base_monthly_k),
            Some(40.0)
        );
        assert_eq!(items[0].tags, vec!["内推".to_string(), "高薪".to_string()]);
        assert_eq!(items[0].greet_variant.as_deref(), Some("成果导向"));
    }

    #[test]
    fn count_by_company_normalized_groups_legal_entity_variants() {
        let mut a = job("boss-1", "boss");
        a.company_name = "字节跳动(上海)".into();
        let mut b = job("51job:2", "51job");
        b.company_name = "北京字节跳动科技有限公司".into();
        let mut c = job("liepin:3", "liepin");
        c.company_name = "腾讯科技（深圳）有限公司".into();

        assert_eq!(count_by_company_normalized_in(&[a, b, c], "字节跳动"), 2);
    }
}
