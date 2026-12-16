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
use std::cell::Cell;
use std::marker::PhantomData;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const JOB_DATA_EVENT_DEBOUNCE: Duration = Duration::from_millis(300);
const TRAY_REFRESH_DEBOUNCE: Duration = Duration::from_millis(1200);

thread_local! {
    static SUPPRESS_EVENT_DEPTH: Cell<usize> = const { Cell::new(0) };
    static SUPPRESSED_EVENT_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// 在批量跨表写入（如备份导入）期间暂缓发射 `job-data-changed` 与托盘刷新，
/// 避免写锁未释放前触发前端并发读撕裂与事件风暴。
pub(crate) struct SuppressJobDataEventsGuard {
    discard: bool,
    _not_send: PhantomData<Rc<()>>,
}

impl SuppressJobDataEventsGuard {
    /// 回滚/取消路径使用：丢弃期间累积的脏标记，退出作用域时不补发变更事件。
    pub(crate) fn discard(&mut self) {
        self.discard = true;
        SUPPRESSED_EVENT_PENDING.with(|pending| pending.set(false));
    }
}

impl Drop for SuppressJobDataEventsGuard {
    fn drop(&mut self) {
        let should_emit = SUPPRESS_EVENT_DEPTH.with(|depth| {
            let next = depth.get().saturating_sub(1);
            depth.set(next);
            if next == 0 {
                let pending = SUPPRESSED_EVENT_PENDING.with(|flag| flag.replace(false));
                !self.discard && pending
            } else {
                false
            }
        });
        if should_emit {
            notify_job_data_changed();
        }
    }
}

pub(crate) fn suppress_job_data_changed() -> SuppressJobDataEventsGuard {
    SUPPRESS_EVENT_DEPTH.with(|depth| depth.set(depth.get() + 1));
    SuppressJobDataEventsGuard {
        discard: false,
        _not_send: PhantomData,
    }
}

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

static JOB_DATA_EVENT_DEBOUNCER: DebouncerState = DebouncerState::new();
static TRAY_REFRESH_DEBOUNCER: DebouncerState = DebouncerState::new();

pub(crate) fn notify_job_data_changed() {
    let suppressed = SUPPRESS_EVENT_DEPTH.with(|depth| depth.get() > 0);
    if suppressed {
        SUPPRESSED_EVENT_PENDING.with(|pending| pending.set(true));
        return;
    }

    use tauri::Emitter;
    if let Some(handle) = crate::browser::app_handle() {
        let handle_for_event = handle.clone();
        JOB_DATA_EVENT_DEBOUNCER.trigger(
            JOB_DATA_EVENT_DEBOUNCE,
            "job-data-event-debouncer",
            move || {
                let _ = handle_for_event.emit("job-data-changed", ());
            },
        );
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

    #[test]
    fn suppress_guard_batches_and_discard_clears_pending_flag() {
        assert_eq!(JOB_DATA_EVENT_DEBOUNCE, Duration::from_millis(300));
        SUPPRESSED_EVENT_PENDING.with(|flag| flag.set(false));

        {
            let _guard = suppress_job_data_changed();
            notify_job_data_changed();
            notify_job_data_changed();
            assert!(SUPPRESSED_EVENT_PENDING.with(Cell::get));
        }
        assert!(!SUPPRESSED_EVENT_PENDING.with(Cell::get));

        {
            let mut guard = suppress_job_data_changed();
            notify_job_data_changed();
            assert!(SUPPRESSED_EVENT_PENDING.with(Cell::get));
            guard.discard();
            assert!(!SUPPRESSED_EVENT_PENDING.with(Cell::get));
        }
        assert!(!SUPPRESSED_EVENT_PENDING.with(Cell::get));
    }
}
