use crate::dao::model::InterviewJobAnalysis;
use crate::dao::store::{BatchResult, JsonStore};
use anyhow::Result;
use std::path::Path;
use std::sync::OnceLock;

static STORE: OnceLock<JsonStore<InterviewJobAnalysis>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::new(data_dir, "interview_analyses.json")?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("AnalysisDao 已经初始化"))?;
    Ok(())
}

fn store() -> &'static JsonStore<InterviewJobAnalysis> {
    STORE.get().expect("AnalysisDao 未初始化")
}

pub fn list() -> Result<Vec<InterviewJobAnalysis>> {
    store().load_all()
}

pub fn get_by_job_id(job_id: &str) -> Result<Option<InterviewJobAnalysis>> {
    store().get_by_id(job_id)
}

pub fn create(analysis: InterviewJobAnalysis) -> Result<()> {
    store().insert(analysis)?;
    super::notify_job_data_changed();
    Ok(())
}

pub fn update(job_id: &str, analysis: InterviewJobAnalysis) -> Result<bool> {
    let changed=store().update_by_id(job_id, analysis)?;
    if changed { super::notify_job_data_changed(); }
    Ok(changed)
}

pub fn delete(job_id: &str) -> Result<bool> {
    let changed=store().delete_by_id(job_id)?;
    if changed { super::notify_job_data_changed(); }
    Ok(changed)
}

pub(crate) fn delete_by_job_ids_in(
    store: &JsonStore<InterviewJobAnalysis>,
    job_ids: &[String],
) -> Result<usize> {
    let id_set: std::collections::HashSet<&str> = job_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty())
        .collect();
    if id_set.is_empty() {
        return Ok(0);
    }
    store.transaction(|all| {
        let original_len = all.len();
        all.retain(|analysis| !id_set.contains(analysis.job_id.as_str()));
        let removed = original_len.saturating_sub(all.len());
        Ok((removed, removed > 0))
    })
}

pub fn delete_by_job_ids(job_ids: &[String]) -> Result<usize> {
    let removed = delete_by_job_ids_in(store(), job_ids)?;
    if removed > 0 {
        super::notify_job_data_changed();
    }
    Ok(removed)
}

pub fn batch_upsert<F>(items: Vec<InterviewJobAnalysis>, should_update: F) -> Result<BatchResult>
where
    F: Fn(&InterviewJobAnalysis, &InterviewJobAnalysis) -> bool,
{
    let result=store().batch_upsert(items, should_update)?;
    super::notify_job_data_changed();
    Ok(result)
}

pub fn replace_all(items: Vec<InterviewJobAnalysis>) -> Result<()> {
    store().replace_all(items)?;
    super::notify_job_data_changed();
    Ok(())
}
