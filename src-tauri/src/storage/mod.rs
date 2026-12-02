pub mod atomic;
pub mod migration;

use once_cell::sync::Lazy;
use std::cell::Cell;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

static DATA_LOCK: Lazy<RwLock<()>> = Lazy::new(|| RwLock::new(()));

thread_local! {
    static READ_DEPTH: Cell<usize> = const { Cell::new(0) };
    static EXCLUSIVE_DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub struct ReadLockGuard {
    inner: Option<RwLockReadGuard<'static, ()>>,
}

impl Drop for ReadLockGuard {
    fn drop(&mut self) {
        self.inner.take();
        READ_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_sub(1));
        });
    }
}

pub struct WriteLockGuard {
    inner: Option<RwLockWriteGuard<'static, ()>>,
}

impl Drop for WriteLockGuard {
    fn drop(&mut self) {
        self.inner.take();
        EXCLUSIVE_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_sub(1));
        });
    }
}

pub fn read_lock() -> ReadLockGuard {
    let already_held = EXCLUSIVE_DEPTH.with(|depth| depth.get() > 0)
        || READ_DEPTH.with(|depth| depth.get() > 0);
    let inner = if already_held {
        None
    } else {
        Some(
            DATA_LOCK
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    };
    READ_DEPTH.with(|depth| depth.set(depth.get() + 1));
    ReadLockGuard { inner }
}

pub fn write_lock() -> WriteLockGuard {
    let already_exclusive = EXCLUSIVE_DEPTH.with(|depth| depth.get() > 0);
    debug_assert!(
        already_exclusive || READ_DEPTH.with(|depth| depth.get() == 0),
        "cannot upgrade read_lock to write_lock on the same thread"
    );
    let inner = if already_exclusive {
        None
    } else {
        Some(
            DATA_LOCK
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    };
    EXCLUSIVE_DEPTH.with(|depth| depth.set(depth.get() + 1));
    WriteLockGuard { inner }
}

#[cfg(test)]
mod tests {
    use super::{read_lock, write_lock};
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn exclusive_lock_blocks_ordinary_writer() {
        let exclusive = write_lock();
        let (tx, rx) = mpsc::channel();
        let writer = thread::spawn(move || {
            let _ordinary = read_lock();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(exclusive);
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
        writer.join().unwrap();
    }

    #[test]
    fn exclusive_lock_is_reentrant_for_same_thread_dao_writes_while_blocking_other_threads() {
        let exclusive = write_lock();
        {
            let _nested_read = read_lock();
            let _nested_write = write_lock();
            let _nested_read_again = read_lock();
        }
        let (tx, rx) = mpsc::channel();
        let other = thread::spawn(move || {
            let _ordinary = read_lock();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(exclusive);
        rx.recv_timeout(Duration::from_secs(1)).unwrap();
        other.join().unwrap();
    }
}
