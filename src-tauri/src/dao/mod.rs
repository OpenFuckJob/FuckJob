pub mod analysis_dao;
pub mod auto_reply_log_dao;
pub mod chat_message_dao;
pub mod company_history_dao;
pub mod decision_audit_dao;
pub mod job_detail_dao;
pub mod llm_usage_dao;
pub mod manual_review_dao;
pub mod model;
pub mod processed_job_dao;
pub mod profile_snapshot_dao;
pub mod store;
pub mod sync_state_dao;
pub mod task_history_dao;

use anyhow::Result;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const TRAY_REFRESH_DEBOUNCE: Duration = Duration::from_millis(1200);

struct DebouncerState {
    dirty: AtomicBool,
    scheduled: AtomicBool,
}

impl DebouncerState {
    const fn new() -> Self {
        Self {
            dirty: AtomicBool::new(false),
            scheduled: AtomicBool::new(false),
        }
    }

    fn trigger<F>(&'static self, delay: Duration, thread_name: &str, action: F)
    where
        F: Fn() + Send + 'static,
    {
        self.dirty.store(true, Ordering::SeqCst);
        if self
            .scheduled
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let spawned = std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || loop {
                std::thread::sleep(delay);
                self.dirty.store(false, Ordering::SeqCst);
                action();
                if self.dirty.load(Ordering::SeqCst) {
                    continue;
                }
                self.scheduled.store(false, Ordering::SeqCst);
                if self.dirty.load(Ordering::SeqCst)
                    && self
                        .scheduled
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                {
                    continue;
                }
                break;
            });

        if spawned.is_err() {
            self.scheduled.store(false, Ordering::SeqCst);
        }
    }
}

static TRAY_REFRESH_DEBOUNCER: DebouncerState = DebouncerState::new();

pub(crate) fn notify_job_data_changed() {
    use tauri::Emitter;
    if let Some(handle) = crate::browser::app_handle() {
        let _ = handle.emit("job-data-changed", ());
        TRAY_REFRESH_DEBOUNCER.trigger(TRAY_REFRESH_DEBOUNCE, "tray-refresh-debouncer", move || {
            crate::tray::refresh_tray_status(&handle);
        });
    }
}

pub fn init(data_dir: &Path) -> Result<()> {
    job_detail_dao::init(data_dir)?;
    analysis_dao::init(data_dir)?;
    chat_message_dao::init(data_dir)?;
    profile_snapshot_dao::init(data_dir)?;
    auto_reply_log_dao::init(data_dir)?;
    manual_review_dao::init(data_dir)?;
    processed_job_dao::init(data_dir)?;
    sync_state_dao::init(data_dir)?;
    company_history_dao::init(data_dir)?;
    decision_audit_dao::init(data_dir)?;
    llm_usage_dao::init(data_dir)?;
    task_history_dao::init(data_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    #[test]
    fn debouncer_coalesces_burst_triggers_into_single_refresh() {
        static TEST_DEBOUNCER: DebouncerState = DebouncerState::new();
        let runs = Arc::new(AtomicUsize::new(0));

        for _ in 0..25 {
            let runs = Arc::clone(&runs);
            TEST_DEBOUNCER.trigger(Duration::from_millis(40), "test-debouncer", move || {
                runs.fetch_add(1, Ordering::SeqCst);
            });
        }

        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // Subsequent trigger after idle period fires again cleanly.
        let runs_second = Arc::clone(&runs);
        TEST_DEBOUNCER.trigger(Duration::from_millis(40), "test-debouncer", move || {
            runs_second.fetch_add(1, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }
}
