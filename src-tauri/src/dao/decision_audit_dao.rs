//! 投递决策审计环形日志。
//!
//! 记录 RPA 岗位筛选与打招呼过程中的跳过/建联决策，最多保留最新 300 条，
//! 便于用户回看误杀原因或一键恢复被跳过的岗位。

use std::path::Path;
use std::sync::OnceLock;

use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::dao::store::{Identifiable, JsonStore};

pub const MAX_AUDIT_RECORDS: usize = 300;
const AUDIT_FILE_NAME: &str = "decision_audit.json";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct DecisionAuditRecord {
    pub id: String,
    pub job_id: String,
    pub platform: String,
    pub title: String,
    pub company_name: String,
    pub salary: String,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    pub outcome: String,  // "skipped" | "greeted"
    pub category: String, // "keyword" | "salary" | "company_cap" | "blacklist" | "company_cooldown" | "cross_platform_dup" | "inactive" | "headhunter" | "ai" | "greet_skip" | "other"
    pub reason: String,
    #[serde(default)]
    pub matched_rule: Option<String>,
    #[serde(default)]
    pub ai_score: Option<u8>,
    pub created_at: i64,
}

impl Identifiable for DecisionAuditRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

static STORE: OnceLock<JsonStore<DecisionAuditRecord>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::<DecisionAuditRecord>::new(data_dir, AUDIT_FILE_NAME)?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("DecisionAuditDao 已经初始化"))?;
    Ok(())
}

pub(crate) fn record_in(
    store: &JsonStore<DecisionAuditRecord>,
    mut entry: DecisionAuditRecord,
) -> Result<()> {
    if entry.created_at <= 0 {
        entry.created_at = Utc::now().timestamp_millis();
    }
    if entry.id.trim().is_empty() {
        entry.id = format!("audit-{}", Uuid::new_v4());
    }

    store.transaction(|items| {
        items.insert(0, entry);
        if items.len() > MAX_AUDIT_RECORDS {
            items.truncate(MAX_AUDIT_RECORDS);
        }
        Ok(((), true))
    })
}

/// 写入一条决策审计记录（最新在前，超过 300 条自动截断）。
///
/// 审计是旁路观测设施，任何非致命存储错误只打告警日志并忽略，绝不中断 RPA 主流程。
pub fn record(entry: DecisionAuditRecord) {
    let Some(store) = STORE.get() else {
        return;
    };
    if let Err(error) = record_in(store, entry) {
        let _ = crate::logger::warning(format!("写入决策审计记录失败：{error}"));
    }
}

pub(crate) fn list_in(
    store: &JsonStore<DecisionAuditRecord>,
    platform: Option<&str>,
    category: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<DecisionAuditRecord>> {
    let platform_filter = platform
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("all"));
    let category_filter = category
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("all"));

    let mut items = store.load_all()?;
    if platform_filter.is_some() || category_filter.is_some() {
        items.retain(|record| {
            let platform_ok = platform_filter
                .is_none_or(|filter| record.platform.eq_ignore_ascii_case(filter));
            let category_ok = category_filter
                .is_none_or(|filter| record.category.eq_ignore_ascii_case(filter));
            platform_ok && category_ok
        });
    }
    if let Some(limit) = limit {
        items.truncate(limit);
    }
    Ok(items)
}

pub fn list(
    platform: Option<&str>,
    category: Option<&str>,
    limit: Option<usize>,
) -> Vec<DecisionAuditRecord> {
    let Some(store) = STORE.get() else {
        return Vec::new();
    };
    list_in(store, platform, category, limit).unwrap_or_else(|error| {
        let _ = crate::logger::warning(format!("读取决策审计记录失败：{error}"));
        Vec::new()
    })
}

pub(crate) fn remove_by_id_or_job_id_in(
    store: &JsonStore<DecisionAuditRecord>,
    audit_id: Option<&str>,
    job_id: &str,
) -> Result<usize> {
    let audit_id = audit_id.map(str::trim).filter(|value| !value.is_empty());
    let job_id = job_id.trim();
    if audit_id.is_none() && job_id.is_empty() {
        return Ok(0);
    }

    store.transaction(|items| {
        let original = items.len();
        items.retain(|record| {
            let match_audit_id = audit_id.is_some_and(|id| record.id == id);
            let match_job_id = !job_id.is_empty() && record.job_id == job_id;
            !(match_audit_id || match_job_id)
        });
        let removed = original.saturating_sub(items.len());
        Ok((removed, removed > 0))
    })
}

pub fn remove_by_id_or_job_id(audit_id: Option<&str>, job_id: &str) -> Result<usize> {
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    remove_by_id_or_job_id_in(store, audit_id, job_id)
}

pub(crate) fn list_all_in(store: &JsonStore<DecisionAuditRecord>) -> Result<Vec<DecisionAuditRecord>> {
    store.load_all()
}

pub fn list_all() -> Result<Vec<DecisionAuditRecord>> {
    let Some(store) = STORE.get() else {
        return Ok(Vec::new());
    };
    list_all_in(store)
}

pub(crate) fn replace_all_in(
    store: &JsonStore<DecisionAuditRecord>,
    mut items: Vec<DecisionAuditRecord>,
) -> Result<()> {
    items.truncate(MAX_AUDIT_RECORDS);
    store.replace_all(items)
}

pub fn replace_all(items: Vec<DecisionAuditRecord>) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    replace_all_in(store, items)
}

pub(crate) fn merge_in(
    store: &JsonStore<DecisionAuditRecord>,
    incoming: Vec<DecisionAuditRecord>,
) -> Result<usize> {
    store.transaction(|items| {
        let mut seen: std::collections::HashSet<String> =
            items.iter().map(|item| item.id.clone()).collect();
        let mut added = 0usize;
        for record in incoming {
            if record.id.trim().is_empty() {
                continue;
            }
            if seen.insert(record.id.clone()) {
                items.push(record);
                added += 1;
            }
        }
        if added > 0 {
            items.sort_by(|left, right| right.created_at.cmp(&left.created_at));
            items.truncate(MAX_AUDIT_RECORDS);
        }
        Ok((added, added > 0))
    })
}

pub fn merge_records(incoming: Vec<DecisionAuditRecord>) -> Result<usize> {
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    merge_in(store, incoming)
}

pub(crate) fn clear_in(store: &JsonStore<DecisionAuditRecord>) -> Result<()> {
    store.replace_all(Vec::new())
}

pub fn clear() -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    clear_in(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(index: usize, platform: &str, category: &str) -> DecisionAuditRecord {
        DecisionAuditRecord {
            id: String::new(),
            job_id: format!("{platform}-job-{index}"),
            platform: platform.to_string(),
            title: format!("Rust 工程师 {index}"),
            company_name: format!("示例公司 {index}"),
            salary: "25-35K".to_string(),
            location: Some("上海".to_string()),
            source_url: Some(format!("https://example.test/job/{index}")),
            profile_id: Some("default".to_string()),
            task_id: Some("task-1".to_string()),
            outcome: "skipped".to_string(),
            category: category.to_string(),
            reason: format!("命中规则 {index}"),
            matched_rule: Some(format!("rule-{index}")),
            ai_score: if category == "ai" { Some(62) } else { None },
            created_at: 0,
        }
    }

    #[test]
    fn record_fills_id_and_timestamp_prepends_newest_and_caps_at_300() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<DecisionAuditRecord>::new(tmp.path(), AUDIT_FILE_NAME).unwrap();

        for i in 0..(MAX_AUDIT_RECORDS + 25) {
            record_in(&store, sample(i, "boss", "keyword")).unwrap();
        }

        let all = list_in(&store, None, None, None).unwrap();
        assert_eq!(all.len(), MAX_AUDIT_RECORDS);
        assert_eq!(all[0].job_id, format!("boss-job-{}", MAX_AUDIT_RECORDS + 24));
        assert_eq!(all[MAX_AUDIT_RECORDS - 1].job_id, "boss-job-25");
        assert!(!all[0].id.is_empty());
        assert!(all[0].created_at > 0);
        assert!(all.iter().all(|item| item.job_id != "boss-job-0"));
    }

    #[test]
    fn list_filters_by_platform_category_and_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<DecisionAuditRecord>::new(tmp.path(), AUDIT_FILE_NAME).unwrap();

        record_in(&store, sample(1, "boss", "keyword")).unwrap();
        record_in(&store, sample(2, "boss", "ai")).unwrap();
        record_in(&store, sample(3, "liepin", "ai")).unwrap();
        record_in(&store, sample(4, "boss", "ai")).unwrap();

        let boss_ai = list_in(&store, Some("BOSS"), Some("ai"), None).unwrap();
        assert_eq!(
            boss_ai.iter().map(|r| r.job_id.as_str()).collect::<Vec<_>>(),
            vec!["boss-job-4", "boss-job-2"]
        );

        let limited = list_in(&store, Some("all"), Some("ai"), Some(2)).unwrap();
        assert_eq!(
            limited.iter().map(|r| r.job_id.as_str()).collect::<Vec<_>>(),
            vec!["boss-job-4", "liepin-job-3"]
        );
    }

    #[test]
    fn remove_by_id_or_job_id_and_clear_work_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<DecisionAuditRecord>::new(tmp.path(), AUDIT_FILE_NAME).unwrap();

        let mut first = sample(1, "boss", "salary");
        first.id = "audit-fixed-1".to_string();
        record_in(&store, first).unwrap();
        record_in(&store, sample(2, "boss", "blacklist")).unwrap();
        record_in(&store, sample(3, "liepin", "company_cooldown")).unwrap();

        // Remove by audit_id
        assert_eq!(
            remove_by_id_or_job_id_in(&store, Some("audit-fixed-1"), "").unwrap(),
            1
        );
        assert_eq!(list_in(&store, None, None, None).unwrap().len(), 2);

        // Remove by job_id
        assert_eq!(
            remove_by_id_or_job_id_in(&store, None, "boss-job-2").unwrap(),
            1
        );
        let remaining = list_in(&store, None, None, None).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].job_id, "liepin-job-3");

        // Removing a non-existent record returns 0
        assert_eq!(
            remove_by_id_or_job_id_in(&store, Some("missing"), "missing-job").unwrap(),
            0
        );

        // Clear empties all remaining entries
        clear_in(&store).unwrap();
        assert!(list_in(&store, None, None, None).unwrap().is_empty());
    }

    #[test]
    fn merge_in_deduplicates_by_id_sorts_newest_first_and_caps_at_max_audit_records() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<DecisionAuditRecord>::new(tmp.path(), AUDIT_FILE_NAME).unwrap();

        let mut local = sample(1, "boss", "keyword");
        local.id = "audit-local-1".into();
        local.created_at = 2_000;
        replace_all_in(&store, vec![local]).unwrap();

        let mut dup = sample(1, "boss", "keyword");
        dup.id = "audit-local-1".into();
        dup.created_at = 9_999;

        let mut incoming = Vec::with_capacity(MAX_AUDIT_RECORDS + 12);
        incoming.push(dup);
        for idx in 0..(MAX_AUDIT_RECORDS + 10) {
            let mut rec = sample(idx, "liepin", "ai");
            rec.id = format!("audit-inc-{idx}");
            rec.created_at = 1_000 + idx as i64;
            incoming.push(rec);
        }

        let added = merge_in(&store, incoming).unwrap();
        assert_eq!(added, MAX_AUDIT_RECORDS + 10);

        let all = list_all_in(&store).unwrap();
        assert_eq!(all.len(), MAX_AUDIT_RECORDS);
        assert_eq!(all[0].id, "audit-local-1");
        assert_eq!(all[0].created_at, 2_000);
        assert_eq!(all[1].id, format!("audit-inc-{}", MAX_AUDIT_RECORDS + 9));
    }
}
