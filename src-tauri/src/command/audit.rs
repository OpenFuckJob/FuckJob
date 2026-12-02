use crate::agent::trace::AgentTrace;
use crate::command::base::CommandResult;
use crate::dao::decision_audit_dao::{self, DecisionAuditRecord};
use crate::dao::llm_usage_dao::{self, LlmUsageSummary};
use crate::dao::processed_job_dao;
#[cfg(test)]
use crate::dao::processed_job_dao::ProcessedJobId;
#[cfg(test)]
use crate::dao::store::JsonStore;
use crate::error::AppError;

#[tauri::command]
pub fn list_decision_audit(
    platform: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
) -> CommandResult<Vec<DecisionAuditRecord>> {
    CommandResult::ok(decision_audit_dao::list(
        platform.as_deref(),
        category.as_deref(),
        limit,
    ))
}

#[tauri::command]
pub fn clear_decision_audit() -> CommandResult<()> {
    match decision_audit_dao::clear() {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[cfg(test)]
pub(crate) fn unskip_processed_job_in(
    processed_store: &JsonStore<ProcessedJobId>,
    audit_store: &JsonStore<DecisionAuditRecord>,
    job_id: &str,
    audit_id: Option<&str>,
) -> anyhow::Result<bool> {
    let trimmed_job_id = job_id.trim();
    let trimmed_audit_id = audit_id.map(str::trim).filter(|id| !id.is_empty());
    let removed_processed = if trimmed_job_id.is_empty() {
        0
    } else {
        processed_job_dao::delete_by_job_ids_in(processed_store, &[trimmed_job_id.to_string()])?
    };
    let removed_audit =
        decision_audit_dao::remove_by_id_or_job_id_in(audit_store, trimmed_audit_id, trimmed_job_id)?;
    Ok(removed_processed > 0 || removed_audit > 0)
}

#[tauri::command]
pub fn unskip_processed_job(job_id: String, audit_id: Option<String>) -> CommandResult<bool> {
    let trimmed_job_id = job_id.trim();
    let trimmed_audit_id = audit_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
    if trimmed_job_id.is_empty() && trimmed_audit_id.is_none() {
        return CommandResult::err(AppError::validation("岗位标识不能为空"));
    }

    let result = (|| -> anyhow::Result<bool> {
        let removed_processed = if trimmed_job_id.is_empty() {
            0
        } else {
            processed_job_dao::delete_by_job_ids(&[trimmed_job_id.to_string()])?
        };
        let removed_audit =
            decision_audit_dao::remove_by_id_or_job_id(trimmed_audit_id, trimmed_job_id)?;
        Ok(removed_processed > 0 || removed_audit > 0)
    })();

    match result {
        Ok(removed) => CommandResult::ok(removed),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

#[tauri::command]
pub fn get_llm_usage_summary(
    app_handle: tauri::AppHandle,
    days: Option<u32>,
) -> CommandResult<LlmUsageSummary> {
    let (daily_budget_cny, custom_pricing) = match crate::config::load_app_config_inner(app_handle)
    {
        Ok(cfg) => match cfg.llm_config {
            Some(llm) => (llm.daily_budget_cny, llm.model_pricing),
            None => (None, Vec::new()),
        },
        Err(_) => (None, Vec::new()),
    };

    CommandResult::ok(llm_usage_dao::summarize(
        days.unwrap_or(7),
        daily_budget_cny,
        &custom_pricing,
    ))
}

#[tauri::command]
pub fn clear_llm_usage_ledger() -> CommandResult<()> {
    match llm_usage_dao::clear() {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

fn list_agent_traces_from(
    mut traces: Vec<AgentTrace>,
    limit: Option<usize>,
) -> CommandResult<Vec<AgentTrace>> {
    if let Some(limit) = limit {
        traces.truncate(limit);
    }
    CommandResult::ok(traces)
}

#[tauri::command]
pub fn list_agent_traces(limit: Option<usize>) -> CommandResult<Vec<AgentTrace>> {
    list_agent_traces_from(crate::agent::trace::recent(&[]), limit)
}

#[tauri::command]
pub fn clear_agent_traces() -> CommandResult<()> {
    crate::agent::trace::clear();
    CommandResult::ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::trace::{RoundTrace, RoundVerdict};

    fn sample_audit(id: &str, job_id: &str) -> DecisionAuditRecord {
        DecisionAuditRecord {
            id: id.to_string(),
            job_id: job_id.to_string(),
            platform: "boss".to_string(),
            title: "Rust 后端工程师".to_string(),
            company_name: "星辰科技".to_string(),
            salary: "25-35K".to_string(),
            location: Some("上海".to_string()),
            source_url: None,
            profile_id: Some("default".to_string()),
            task_id: Some("task-1".to_string()),
            outcome: "skipped".to_string(),
            category: "ai".to_string(),
            reason: "语义匹配分 70 低于阈值 75".to_string(),
            matched_rule: None,
            ai_score: Some(70),
            created_at: 1_700_000_000_000,
        }
    }

    #[test]
    fn unskip_processed_job_removes_from_processed_ids_and_audit_store() {
        let tmp = tempfile::tempdir().unwrap();
        let processed_store =
            JsonStore::<ProcessedJobId>::new(tmp.path(), "processed_job_ids.json").unwrap();
        let audit_store =
            JsonStore::<DecisionAuditRecord>::new(tmp.path(), "decision_audit.json").unwrap();

        processed_store
            .insert(ProcessedJobId {
                id: "boss-1001".to_string(),
            })
            .unwrap();
        processed_store
            .insert(ProcessedJobId {
                id: "boss-1002".to_string(),
            })
            .unwrap();
        decision_audit_dao::record_in(&audit_store, sample_audit("audit-1", "boss-1001")).unwrap();
        decision_audit_dao::record_in(&audit_store, sample_audit("audit-2", "boss-1002")).unwrap();

        let removed =
            unskip_processed_job_in(&processed_store, &audit_store, "boss-1001", Some("audit-1"))
                .unwrap();
        assert!(removed);

        let remaining_processed = processed_store.load_all().unwrap();
        assert_eq!(remaining_processed.len(), 1);
        assert_eq!(remaining_processed[0].id, "boss-1002");

        let remaining_audit = decision_audit_dao::list_in(&audit_store, None, None, None).unwrap();
        assert_eq!(remaining_audit.len(), 1);
        assert_eq!(remaining_audit[0].job_id, "boss-1002");

        // Second call on already-removed job returns false cleanly
        let removed_again =
            unskip_processed_job_in(&processed_store, &audit_store, "boss-1001", Some("audit-1"))
                .unwrap();
        assert!(!removed_again);
    }

    #[test]
    fn list_agent_traces_respects_limit_and_preserves_order() {
        let sample_traces: Vec<AgentTrace> = (1..=3)
            .rev()
            .map(|idx| AgentTrace {
                id: format!("cmd-trace-{idx}"),
                task_name: "岗位语义复核".to_string(),
                started_at: "2026-12-02T10:00:00+08:00".to_string(),
                duration_ms: 42,
                rounds: vec![RoundTrace {
                    round: 1,
                    prompt: "p".to_string(),
                    raw: "r".to_string(),
                    model: Some("deepseek-chat".to_string()),
                    usage: None,
                    duration_ms: 40,
                    verdict: RoundVerdict::Passed,
                }],
                stop: Some("first_try".to_string()),
                error: None,
            })
            .collect();

        let limited = list_agent_traces_from(sample_traces.clone(), Some(2));
        assert!(limited.success);
        let items = limited.data.unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "cmd-trace-3");
        assert_eq!(items[1].id, "cmd-trace-2");

        let all = list_agent_traces_from(sample_traces, None);
        assert!(all.success);
        assert_eq!(all.data.unwrap().len(), 3);

        // Read-only invocation of the Tauri command itself with limit=0 never mutates global buffer
        let zero = list_agent_traces(Some(0));
        assert!(zero.success);
        assert!(zero.data.unwrap().is_empty());
    }
}
