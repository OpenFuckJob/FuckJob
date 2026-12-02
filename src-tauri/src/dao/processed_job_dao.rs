use crate::dao::store::{Identifiable, JsonStore};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path, sync::OnceLock};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ProcessedJobId {
    pub id: String,
}

impl Identifiable for ProcessedJobId {
    fn id(&self) -> &str {
        &self.id
    }
}

static STORE: OnceLock<JsonStore<ProcessedJobId>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::<ProcessedJobId>::new(data_dir, "processed_job_ids.json")?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("ProcessedJobDao 已经初始化"))?;
    Ok(())
}

fn store() -> &'static JsonStore<ProcessedJobId> {
    STORE.get().expect("ProcessedJobDao 未初始化")
}

pub fn list() -> Result<Vec<ProcessedJobId>> {
    store().load_all()
}

pub fn ids() -> Result<HashSet<String>> {
    Ok(store().load_all()?.into_iter().map(|job| job.id).collect())
}

pub fn record(job_id: &str) -> Result<()> {
    store().transaction(|ids| {
        if ids.iter().any(|job| job.id == job_id) {
            return Ok(((), false));
        }
        ids.push(ProcessedJobId {
            id: job_id.to_string(),
        });
        Ok(((), true))
    })
}

pub(crate) fn delete_by_job_ids_in(
    store: &JsonStore<ProcessedJobId>,
    job_ids: &[String],
) -> Result<usize> {
    let id_set: HashSet<&str> = job_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty())
        .collect();
    if id_set.is_empty() {
        return Ok(0);
    }
    store.transaction(|all| {
        let original = all.len();
        all.retain(|item| !id_set.contains(item.id.as_str()));
        let removed = original.saturating_sub(all.len());
        Ok((removed, removed > 0))
    })
}

pub fn delete_by_job_ids(job_ids: &[String]) -> Result<usize> {
    delete_by_job_ids_in(store(), job_ids)
}

pub fn replace_all(items: Vec<ProcessedJobId>) -> Result<()> {
    let mut seen = HashSet::new();
    let deduped: Vec<ProcessedJobId> = items
        .into_iter()
        .filter(|item| !item.id.trim().is_empty() && seen.insert(item.id.clone()))
        .collect();
    store().replace_all(deduped)
}

pub fn batch_insert_new(items: Vec<ProcessedJobId>) -> Result<usize> {
    let cleaned: Vec<ProcessedJobId> = items
        .into_iter()
        .filter(|item| !item.id.trim().is_empty())
        .collect();
    store().batch_insert_new(cleaned)
}
