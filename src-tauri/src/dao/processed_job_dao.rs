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

pub(crate) fn ids_in(store: &JsonStore<ProcessedJobId>) -> Result<HashSet<String>> {
    Ok(store.load_all()?.into_iter().map(|job| job.id).collect())
}

pub fn ids() -> Result<HashSet<String>> {
    ids_in(store())
}

pub(crate) fn record_in(store: &JsonStore<ProcessedJobId>, job_id: &str) -> Result<()> {
    store.transaction(|ids| {
        if ids.iter().any(|job| job.id == job_id) {
            return Ok(((), false));
        }
        ids.push(ProcessedJobId {
            id: job_id.to_string(),
        });
        Ok(((), true))
    })
}

pub fn record(job_id: &str) -> Result<()> {
    record_in(store(), job_id)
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

pub(crate) fn replace_all_in(
    store: &JsonStore<ProcessedJobId>,
    items: Vec<ProcessedJobId>,
) -> Result<()> {
    let mut seen = HashSet::new();
    let deduped: Vec<ProcessedJobId> = items
        .into_iter()
        .filter(|item| !item.id.trim().is_empty() && seen.insert(item.id.clone()))
        .collect();
    store.replace_all(deduped)
}

pub fn replace_all(items: Vec<ProcessedJobId>) -> Result<()> {
    replace_all_in(store(), items)
}

pub(crate) fn batch_insert_new_in(
    store: &JsonStore<ProcessedJobId>,
    items: Vec<ProcessedJobId>,
) -> Result<usize> {
    let cleaned: Vec<ProcessedJobId> = items
        .into_iter()
        .filter(|item| !item.id.trim().is_empty())
        .collect();
    store.batch_insert_new(cleaned)
}

pub fn batch_insert_new(items: Vec<ProcessedJobId>) -> Result<usize> {
    batch_insert_new_in(store(), items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_in_deduplicates_existing_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<ProcessedJobId>::new(tmp.path(), "processed_job_ids.json").unwrap();

        record_in(&store, "boss-1").unwrap();
        record_in(&store, "boss-1").unwrap();
        record_in(&store, "boss-2").unwrap();

        let all = store.load_all().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            ids_in(&store).unwrap(),
            HashSet::from(["boss-1".to_string(), "boss-2".to_string()])
        );
    }

    #[test]
    fn replace_all_in_filters_blank_and_duplicate_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<ProcessedJobId>::new(tmp.path(), "processed_job_ids.json").unwrap();

        replace_all_in(
            &store,
            vec![
                ProcessedJobId { id: "".into() },
                ProcessedJobId { id: "   ".into() },
                ProcessedJobId { id: "a".into() },
                ProcessedJobId { id: "a".into() },
                ProcessedJobId { id: "b".into() },
            ],
        )
        .unwrap();

        let stored: Vec<String> = store.load_all().unwrap().into_iter().map(|i| i.id).collect();
        assert_eq!(stored, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn batch_insert_new_in_skips_blank_and_existing_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<ProcessedJobId>::new(tmp.path(), "processed_job_ids.json").unwrap();

        record_in(&store, "existing").unwrap();
        let added = batch_insert_new_in(
            &store,
            vec![
                ProcessedJobId {
                    id: "existing".into(),
                },
                ProcessedJobId { id: "  ".into() },
                ProcessedJobId { id: "new-1".into() },
                ProcessedJobId { id: "new-1".into() },
                ProcessedJobId { id: "new-2".into() },
            ],
        )
        .unwrap();

        assert_eq!(added, 2);
        assert_eq!(
            ids_in(&store).unwrap(),
            HashSet::from([
                "existing".to_string(),
                "new-1".to_string(),
                "new-2".to_string()
            ])
        );
    }

    #[test]
    fn delete_by_job_ids_in_removes_targets_and_returns_count() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<ProcessedJobId>::new(tmp.path(), "processed_job_ids.json").unwrap();

        batch_insert_new_in(
            &store,
            vec![
                ProcessedJobId { id: "j1".into() },
                ProcessedJobId { id: "j2".into() },
                ProcessedJobId { id: "j3".into() },
            ],
        )
        .unwrap();

        assert_eq!(
            delete_by_job_ids_in(&store, &["".into(), "missing".into()]).unwrap(),
            0
        );
        assert_eq!(
            delete_by_job_ids_in(&store, &["j1".into(), "j3".into()]).unwrap(),
            2
        );
        assert_eq!(
            ids_in(&store).unwrap(),
            HashSet::from(["j2".to_string()])
        );
    }
}
