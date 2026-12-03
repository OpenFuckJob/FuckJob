//! 求职任务运行历史持久化日志。
//!
//! 仅记录已进入终态（succeeded / failed / cancelled）的任务快照，按最新在前最多保留 200 条，
//! 便于用户在应用重启后回看每次投递/回复任务的耗时、进度漏斗与报错原因。

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::dao::store::{Identifiable, JsonStore};
use crate::rpa::run_flow::FlowMode;
use crate::task::{JobTaskInfo, JobTaskState, TaskProgress};

pub const MAX_TASK_HISTORY_RECORDS: usize = 200;
const HISTORY_FILE_NAME: &str = "task_history.json";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TaskRunRecord {
    pub id: String,
    pub platform: String,
    pub mode: String,
    pub status: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profile_name: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    pub finished_at: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub progress: Option<TaskProgress>,
}

impl Identifiable for TaskRunRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

static STORE: OnceLock<JsonStore<TaskRunRecord>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::<TaskRunRecord>::new(data_dir, HISTORY_FILE_NAME)?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("TaskHistoryDao 已经初始化"))?;
    Ok(())
}

fn flow_mode_as_str(mode: FlowMode) -> &'static str {
    match mode {
        FlowMode::JobHunting => "job_hunting",
        FlowMode::PeriodicJobHunting => "periodic_job_hunting",
        FlowMode::ReplyUnread => "reply_unread",
        FlowMode::PollingReply => "polling_reply",
        FlowMode::SyncChatHistory => "sync_chat_history",
    }
}

fn terminal_status_as_str(status: JobTaskState) -> Option<&'static str> {
    match status {
        JobTaskState::Succeeded => Some("succeeded"),
        JobTaskState::Failed => Some("failed"),
        JobTaskState::Cancelled => Some("cancelled"),
        JobTaskState::Queued
        | JobTaskState::Starting
        | JobTaskState::Running
        | JobTaskState::PausedForAuth
        | JobTaskState::Stopping => None,
    }
}

fn compute_duration_ms(start_rfc3339: &str, finish_rfc3339: &str) -> u64 {
    let Ok(start) = DateTime::parse_from_rfc3339(start_rfc3339) else {
        return 0;
    };
    let Ok(finish) = DateTime::parse_from_rfc3339(finish_rfc3339) else {
        return 0;
    };
    let elapsed_ms = finish.signed_duration_since(start).num_milliseconds();
    u64::try_from(elapsed_ms).unwrap_or(0)
}

fn finished_at_millis(ts: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

pub fn from_task_info(info: &JobTaskInfo) -> Option<TaskRunRecord> {
    let status = terminal_status_as_str(info.status)?;
    let finished_at = info
        .finished_at
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
    let start_ref = info
        .started_at
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&info.created_at);
    let duration_ms = compute_duration_ms(start_ref, &finished_at);

    Some(TaskRunRecord {
        id: info.task_id.clone(),
        platform: info.platform.as_str().to_string(),
        mode: flow_mode_as_str(info.mode).to_string(),
        status: status.to_string(),
        profile_id: info.profile_id.clone(),
        profile_name: info.profile_name.clone(),
        created_at: info.created_at.clone(),
        started_at: info.started_at.clone(),
        finished_at,
        duration_ms,
        error: info.error.clone(),
        progress: info.progress.clone(),
    })
}

pub(crate) fn record_in(
    store: &JsonStore<TaskRunRecord>,
    mut entry: TaskRunRecord,
) -> Result<()> {
    if entry.id.trim().is_empty() {
        entry.id = format!("task-{}", Uuid::new_v4());
    }
    if entry.finished_at.trim().is_empty() {
        entry.finished_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    }

    store.transaction(|items| {
        items.retain(|existing| existing.id != entry.id);
        items.insert(0, entry);
        if items.len() > MAX_TASK_HISTORY_RECORDS {
            items.truncate(MAX_TASK_HISTORY_RECORDS);
        }
        Ok(((), true))
    })
}

/// 写入一条终态任务运行历史（最新在前、同 ID 去重，最多保留 200 条）。
///
/// 历史日志属于旁路观测能力：未初始化时静默跳过，写盘失败只记告警，不中断调度主流程。
pub fn record(entry: TaskRunRecord) {
    let Some(store) = STORE.get() else {
        return;
    };
    if let Err(error) = record_in(store, entry) {
        let _ = crate::logger::warning(format!("写入任务运行历史失败：{error}"));
    }
}

pub fn record_from_task_info(info: &JobTaskInfo) {
    if let Some(entry) = from_task_info(info) {
        record(entry);
    }
}

pub(crate) fn list_in(
    store: &JsonStore<TaskRunRecord>,
    platform: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<TaskRunRecord>> {
    let platform_filter = platform
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("all"));

    let mut items = store.load_all()?;
    if let Some(filter) = platform_filter {
        items.retain(|record| record.platform.eq_ignore_ascii_case(filter));
    }
    if let Some(limit) = limit {
        items.truncate(limit);
    }
    Ok(items)
}

pub fn list(platform: Option<&str>, limit: Option<usize>) -> Vec<TaskRunRecord> {
    let Some(store) = STORE.get() else {
        return Vec::new();
    };
    list_in(store, platform, limit).unwrap_or_else(|error| {
        let _ = crate::logger::warning(format!("读取任务运行历史失败：{error}"));
        Vec::new()
    })
}

pub(crate) fn list_all_in(store: &JsonStore<TaskRunRecord>) -> Result<Vec<TaskRunRecord>> {
    store.load_all()
}

pub fn list_all() -> Result<Vec<TaskRunRecord>> {
    let Some(store) = STORE.get() else {
        return Ok(Vec::new());
    };
    list_all_in(store)
}

pub(crate) fn clear_in(store: &JsonStore<TaskRunRecord>) -> Result<usize> {
    store.transaction(|items| {
        let removed = items.len();
        if removed == 0 {
            return Ok((0, false));
        }
        items.clear();
        Ok((removed, true))
    })
}

pub fn clear() -> Result<usize> {
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    clear_in(store)
}

pub(crate) fn replace_all_in(
    store: &JsonStore<TaskRunRecord>,
    mut items: Vec<TaskRunRecord>,
) -> Result<()> {
    items.truncate(MAX_TASK_HISTORY_RECORDS);
    store.replace_all(items)
}

pub fn replace_all(items: Vec<TaskRunRecord>) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    replace_all_in(store, items)
}

pub(crate) fn merge_records_in(
    store: &JsonStore<TaskRunRecord>,
    incoming: Vec<TaskRunRecord>,
) -> Result<usize> {
    store.transaction(|items| {
        let mut seen: HashSet<String> = items.iter().map(|item| item.id.clone()).collect();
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
            items.sort_by(|left, right| {
                match (
                    finished_at_millis(&left.finished_at),
                    finished_at_millis(&right.finished_at),
                ) {
                    (Some(left_ms), Some(right_ms)) => right_ms.cmp(&left_ms),
                    _ => right.finished_at.cmp(&left.finished_at),
                }
                .then_with(|| right.finished_at.cmp(&left.finished_at))
                .then_with(|| right.id.cmp(&left.id))
            });
            items.truncate(MAX_TASK_HISTORY_RECORDS);
        }
        Ok((added, added > 0))
    })
}

pub fn merge_records(incoming: Vec<TaskRunRecord>) -> Result<usize> {
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    merge_records_in(store, incoming)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpa::run_flow::PlatformKind;

    fn sample_record(id: &str, platform: &str, finished_at: &str) -> TaskRunRecord {
        TaskRunRecord {
            id: id.to_string(),
            platform: platform.to_string(),
            mode: "job_hunting".to_string(),
            status: "succeeded".to_string(),
            profile_id: Some("default".to_string()),
            profile_name: Some("Rust 后端".to_string()),
            created_at: "2026-12-03T08:00:00.000Z".to_string(),
            started_at: Some("2026-12-03T08:00:02.000Z".to_string()),
            finished_at: finished_at.to_string(),
            duration_ms: 15_000,
            error: None,
            progress: Some(TaskProgress {
                phase: "已完成".to_string(),
                scanned: 12,
                greeted: 4,
                round_budget: 20,
                skip_outsourcing: 2,
                ..TaskProgress::default()
            }),
        }
    }

    fn sample_task_info(
        platform: PlatformKind,
        mode: FlowMode,
        status: JobTaskState,
    ) -> JobTaskInfo {
        JobTaskInfo {
            task_id: "task-abc".to_string(),
            platform,
            mode,
            status,
            created_at: "2026-12-03T10:00:00.000Z".to_string(),
            started_at: Some("2026-12-03T10:00:05.000Z".to_string()),
            finished_at: Some("2026-12-03T10:01:05.500Z".to_string()),
            error: None,
            auth_pause_reason: None,
            profile_id: Some("rust".to_string()),
            profile_name: Some("Rust 后端".to_string()),
            profile_snapshot_id: Some("snap-1".to_string()),
            plan: None,
            progress: Some(TaskProgress {
                phase: "扫描完成".to_string(),
                scanned: 10,
                greeted: 3,
                skip_outsourcing: 1,
                ..TaskProgress::default()
            }),
        }
    }

    #[test]
    fn record_in_prepends_newest_deduplicates_same_id_and_caps_at_200() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<TaskRunRecord>::new(tmp.path(), HISTORY_FILE_NAME).unwrap();

        for idx in 0..(MAX_TASK_HISTORY_RECORDS + 25) {
            let rec = sample_record(
                &format!("task-{idx}"),
                "boss",
                &format!("2026-12-03T08:{:02}:{:02}.000Z", idx / 60, idx % 60),
            );
            record_in(&store, rec).unwrap();
        }

        let all = list_in(&store, None, None).unwrap();
        assert_eq!(all.len(), MAX_TASK_HISTORY_RECORDS);
        assert_eq!(all[0].id, format!("task-{}", MAX_TASK_HISTORY_RECORDS + 24));
        assert_eq!(all[MAX_TASK_HISTORY_RECORDS - 1].id, "task-25");
        assert!(all.iter().all(|item| item.id != "task-0"));

        // Re-recording an existing ID deduplicates it and moves the updated record to index 0
        let mut updated = sample_record("task-50", "boss", "2026-12-03T12:00:00.000Z");
        updated.status = "failed".to_string();
        updated.error = Some("重新落盘".to_string());
        record_in(&store, updated).unwrap();

        let after_dedup = list_in(&store, None, None).unwrap();
        assert_eq!(after_dedup.len(), MAX_TASK_HISTORY_RECORDS);
        assert_eq!(after_dedup[0].id, "task-50");
        assert_eq!(after_dedup[0].status, "failed");
        assert_eq!(after_dedup[0].error.as_deref(), Some("重新落盘"));
        assert_eq!(
            after_dedup.iter().filter(|item| item.id == "task-50").count(),
            1
        );
    }

    #[test]
    fn list_in_filters_by_platform_and_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<TaskRunRecord>::new(tmp.path(), HISTORY_FILE_NAME).unwrap();

        record_in(&store, sample_record("t-1", "boss", "2026-12-03T08:01:00.000Z")).unwrap();
        record_in(&store, sample_record("t-2", "liepin", "2026-12-03T08:02:00.000Z")).unwrap();
        record_in(&store, sample_record("t-3", "51job", "2026-12-03T08:03:00.000Z")).unwrap();
        record_in(&store, sample_record("t-4", "boss", "2026-12-03T08:04:00.000Z")).unwrap();

        let boss = list_in(&store, Some("BOSS"), None).unwrap();
        assert_eq!(
            boss.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["t-4", "t-1"]
        );

        let job51 = list_in(&store, Some(" 51job "), None).unwrap();
        assert_eq!(
            job51.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["t-3"]
        );

        let all_limited = list_in(&store, Some("all"), Some(2)).unwrap();
        assert_eq!(
            all_limited.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["t-4", "t-3"]
        );

        let empty_platform = list_in(&store, Some("  "), Some(3)).unwrap();
        assert_eq!(empty_platform.len(), 3);
    }

    #[test]
    fn clear_in_returns_removed_count_and_empties_store() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<TaskRunRecord>::new(tmp.path(), HISTORY_FILE_NAME).unwrap();

        assert_eq!(clear_in(&store).unwrap(), 0);

        record_in(&store, sample_record("t-1", "boss", "2026-12-03T08:01:00.000Z")).unwrap();
        record_in(&store, sample_record("t-2", "liepin", "2026-12-03T08:02:00.000Z")).unwrap();

        assert_eq!(clear_in(&store).unwrap(), 2);
        assert!(list_in(&store, None, None).unwrap().is_empty());
        assert_eq!(clear_in(&store).unwrap(), 0);
    }

    #[test]
    fn from_task_info_guards_terminal_states_maps_snake_case_and_computes_duration() {
        for non_terminal in [
            JobTaskState::Queued,
            JobTaskState::Starting,
            JobTaskState::Running,
            JobTaskState::PausedForAuth,
            JobTaskState::Stopping,
        ] {
            let info = sample_task_info(PlatformKind::Boss, FlowMode::JobHunting, non_terminal);
            assert!(
                from_task_info(&info).is_none(),
                "非终态 {non_terminal:?} 不得落盘为历史记录"
            );
        }

        // Succeeded with started_at -> finished_at = 60_500ms
        let ok_info = sample_task_info(
            PlatformKind::Boss,
            FlowMode::PeriodicJobHunting,
            JobTaskState::Succeeded,
        );
        let ok_rec = from_task_info(&ok_info).expect("Succeeded 应生成历史记录");
        assert_eq!(ok_rec.id, "task-abc");
        assert_eq!(ok_rec.platform, "boss");
        assert_eq!(ok_rec.mode, "periodic_job_hunting");
        assert_eq!(ok_rec.status, "succeeded");
        assert_eq!(ok_rec.duration_ms, 60_500);
        assert_eq!(ok_rec.profile_id.as_deref(), Some("rust"));
        assert_eq!(ok_rec.profile_name.as_deref(), Some("Rust 后端"));
        assert_eq!(ok_rec.progress.as_ref().map(|p| p.skip_outsourcing), Some(1));

        // Cancelled queued task (started_at is None) falls back to created_at -> finished_at
        let mut queued_cancelled = sample_task_info(
            PlatformKind::Job51,
            FlowMode::SyncChatHistory,
            JobTaskState::Cancelled,
        );
        queued_cancelled.started_at = None;
        queued_cancelled.finished_at = Some("2026-12-03T10:00:08.250Z".to_string());
        let cancel_rec = from_task_info(&queued_cancelled).unwrap();
        assert_eq!(cancel_rec.platform, "51job");
        assert_eq!(cancel_rec.mode, "sync_chat_history");
        assert_eq!(cancel_rec.status, "cancelled");
        assert_eq!(cancel_rec.duration_ms, 8_250);

        // Failed with negative / unparseable timestamps clamps duration_ms to 0
        let mut neg_info = sample_task_info(
            PlatformKind::Liepin,
            FlowMode::PollingReply,
            JobTaskState::Failed,
        );
        neg_info.error = Some("浏览器连接中断".to_string());
        neg_info.started_at = Some("2026-12-03T10:05:00.000Z".to_string());
        neg_info.finished_at = Some("2026-12-03T10:01:00.000Z".to_string());
        let neg_rec = from_task_info(&neg_info).unwrap();
        assert_eq!(neg_rec.platform, "liepin");
        assert_eq!(neg_rec.mode, "polling_reply");
        assert_eq!(neg_rec.status, "failed");
        assert_eq!(neg_rec.error.as_deref(), Some("浏览器连接中断"));
        assert_eq!(neg_rec.duration_ms, 0);

        let mut bad_ts = sample_task_info(
            PlatformKind::Boss,
            FlowMode::ReplyUnread,
            JobTaskState::Succeeded,
        );
        bad_ts.started_at = Some("not-a-timestamp".to_string());
        let bad_rec = from_task_info(&bad_ts).unwrap();
        assert_eq!(bad_rec.mode, "reply_unread");
        assert_eq!(bad_rec.duration_ms, 0);

        // Verify exact snake_case parity with serde serialization of enums
        assert_eq!(
            serde_json::to_value(PlatformKind::Job51).unwrap(),
            serde_json::Value::String(cancel_rec.platform)
        );
        assert_eq!(
            serde_json::to_value(FlowMode::PeriodicJobHunting).unwrap(),
            serde_json::Value::String(ok_rec.mode)
        );
        assert_eq!(
            serde_json::to_value(JobTaskState::Failed).unwrap(),
            serde_json::Value::String(neg_rec.status)
        );
    }

    #[test]
    fn merge_records_in_deduplicates_sorts_newest_finished_at_first_and_caps_at_200() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<TaskRunRecord>::new(tmp.path(), HISTORY_FILE_NAME).unwrap();

        let local = sample_record("task-local", "boss", "2026-12-03T23:59:59.000Z");
        replace_all_in(&store, vec![local]).unwrap();

        let mut incoming = Vec::with_capacity(MAX_TASK_HISTORY_RECORDS + 15);
        // Duplicate ID with different finished_at should be skipped in favor of local copy
        incoming.push(sample_record("task-local", "boss", "2026-12-01T00:00:00.000Z"));
        // Blank ID should be ignored
        incoming.push(sample_record("   ", "boss", "2026-12-04T00:00:00.000Z"));
        for idx in 0..(MAX_TASK_HISTORY_RECORDS + 10) {
            let mins = idx / 60;
            let secs = idx % 60;
            incoming.push(sample_record(
                &format!("task-inc-{idx}"),
                "liepin",
                &format!("2026-12-03T10:{mins:02}:{secs:02}.000Z"),
            ));
        }

        let added = merge_records_in(&store, incoming).unwrap();
        assert_eq!(added, MAX_TASK_HISTORY_RECORDS + 10);

        let all = list_all_in(&store).unwrap();
        assert_eq!(all.len(), MAX_TASK_HISTORY_RECORDS);
        assert_eq!(all[0].id, "task-local");
        assert_eq!(all[0].finished_at, "2026-12-03T23:59:59.000Z");
        assert_eq!(
            all[1].id,
            format!("task-inc-{}", MAX_TASK_HISTORY_RECORDS + 9)
        );
    }
}
