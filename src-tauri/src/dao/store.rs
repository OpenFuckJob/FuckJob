use crate::dao::model::{
    AutoReplyLogRecord, ChatMessageRecord, InterviewJobAnalysis, JobDetail, JobProfileSnapshot,
    ManualReviewRecord,
};
use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

/// 批量操作结果
#[derive(Debug, Default, Clone, Copy)]
pub struct BatchResult {
    pub added: usize,
    pub updated: usize,
}

/// 可标识 trait，统一主键访问
pub trait Identifiable {
    fn id(&self) -> &str;
}

impl Identifiable for JobDetail {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Identifiable for InterviewJobAnalysis {
    fn id(&self) -> &str {
        &self.job_id
    }
}

impl Identifiable for ChatMessageRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Identifiable for JobProfileSnapshot {
    fn id(&self) -> &str {
        &self.snapshot_id
    }
}

impl Identifiable for AutoReplyLogRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

impl Identifiable for ManualReviewRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileStamp {
    fn from_metadata(meta: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                modified: meta.modified().ok(),
                len: meta.len(),
                dev: meta.dev(),
                ino: meta.ino(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                modified: meta.modified().ok(),
                len: meta.len(),
            }
        }
    }
}

struct CachedSnapshot<T> {
    stamp: FileStamp,
    items: Arc<Vec<T>>,
}

/// 通用 JSON 文件存储引擎
pub struct JsonStore<T> {
    file_path: PathBuf,
    /// Serializes a complete read-modify-write transaction for this store.
    /// Read-only operations intentionally do not take this lock.
    mutation_lock: Mutex<()>,
    /// Typed in-memory read cache validated against file metadata `(mtime, len, inode/ctime)`.
    cache: RwLock<Option<CachedSnapshot<T>>>,
    #[cfg(test)]
    disk_reads: std::sync::atomic::AtomicUsize,
}

impl<T: Serialize + DeserializeOwned + Identifiable + Clone> JsonStore<T> {
    /// 创建存储实例
    /// `data_dir` 为 app_data_dir，文件将存放在 `{data_dir}/data/{file_name}` 下
    pub fn new(data_dir: &Path, file_name: &str) -> Result<Self> {
        let dir = data_dir.join("data");
        fs::create_dir_all(&dir).with_context(|| format!("创建数据目录失败: {}", dir.display()))?;
        Ok(Self {
            file_path: dir.join(file_name),
            mutation_lock: Mutex::new(()),
            cache: RwLock::new(None),
            #[cfg(test)]
            disk_reads: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// 主动清空当前存储实例的内存读缓存
    pub fn clear_cache(&self) {
        let mut guard = self
            .cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = None;
    }

    #[cfg(test)]
    pub(crate) fn file_path(&self) -> &Path {
        &self.file_path
    }

    #[cfg(test)]
    fn disk_read_count(&self) -> usize {
        self.disk_reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 读取全部数据
    pub fn load_all(&self) -> Result<Vec<T>> {
        Ok((*self.load_all_arc_unlocked()?).clone())
    }

    /// 零拷贝共享读取全部数据：命中内存缓存时直接返回 `Arc<Vec<T>>`，避免深拷贝整张表。
    pub fn load_all_shared(&self) -> Result<Arc<Vec<T>>> {
        self.load_all_arc_unlocked()
    }

    fn load_all_arc_unlocked(&self) -> Result<Arc<Vec<T>>> {
        let _permit = crate::storage::read_lock();
        let meta = match fs::metadata(&self.file_path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                self.clear_cache();
                return Ok(Arc::new(Vec::new()));
            }
            Err(err) => return Err(err).with_context(|| "读取数据文件失败"),
        };
        let stamp_before = FileStamp::from_metadata(&meta);

        {
            let guard = self
                .cache
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(cached) = guard.as_ref() {
                if cached.stamp == stamp_before {
                    return Ok(Arc::clone(&cached.items));
                }
            }
        }

        #[cfg(test)]
        self.disk_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let content = match fs::read_to_string(&self.file_path) {
            Ok(content) => content,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                self.clear_cache();
                return Ok(Arc::new(Vec::new()));
            }
            Err(err) => return Err(err).with_context(|| "读取数据文件失败"),
        };
        let parsed: Vec<T> = if content.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&content).with_context(|| "解析 JSON 数据失败")?
        };
        let items = Arc::new(parsed);

        // Only populate cache when metadata remained unchanged across the read,
        // preventing a concurrent atomic replace from leaving stale data under a newer stamp.
        if let Ok(meta_after) = fs::metadata(&self.file_path) {
            if FileStamp::from_metadata(&meta_after) == stamp_before {
                let mut guard = self
                    .cache
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                *guard = Some(CachedSnapshot {
                    stamp: stamp_before,
                    items: Arc::clone(&items),
                });
            }
        }

        Ok(items)
    }

    /// 写入全部数据（调用方须已依次持有 `storage::read_lock()` 与 `self.mutation_lock`）
    fn save_all_unlocked(&self, items: Vec<T>) -> Result<()> {
        let _permit = crate::storage::read_lock();
        let content = serde_json::to_vec(&items).with_context(|| "序列化数据失败")?;
        crate::storage::atomic::atomic_write(&self.file_path, &content)
            .map_err(anyhow::Error::from)
            .with_context(|| "写入数据文件失败")?;

        let items_arc = Arc::new(items);
        let mut guard = self
            .cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match fs::metadata(&self.file_path) {
            Ok(meta) => {
                *guard = Some(CachedSnapshot {
                    stamp: FileStamp::from_metadata(&meta),
                    items: items_arc,
                });
            }
            Err(_) => {
                *guard = None;
            }
        }
        Ok(())
    }

    /// 新增一条记录
    pub fn insert(&self, item: T) -> Result<()> {
        self.transaction(|items| {
            items.push(item);
            Ok(((), true))
        })
    }

    /// 按 ID 查询
    pub fn get_by_id(&self, id: &str) -> Result<Option<T>> {
        let items = self.load_all_arc_unlocked()?;
        Ok(items.iter().find(|item| item.id() == id).cloned())
    }

    /// 更新指定 ID 的记录
    pub fn update_by_id(&self, id: &str, updated: T) -> Result<bool> {
        self.transaction(
            |items| match items.iter().position(|item| item.id() == id) {
                Some(i) => {
                    items[i] = updated;
                    Ok((true, true))
                }
                None => Ok((false, false)),
            },
        )
    }

    /// 删除指定 ID 的记录
    pub fn delete_by_id(&self, id: &str) -> Result<bool> {
        self.transaction(|items| {
            let original_len = items.len();
            items.retain(|item| item.id() != id);
            let changed = items.len() < original_len;
            Ok((changed, changed))
        })
    }

    /// 条件查询
    pub fn query<F>(&self, predicate: F) -> Result<Vec<T>>
    where
        F: Fn(&T) -> bool,
    {
        let items = self.load_all_arc_unlocked()?;
        Ok(items.iter().filter(|item| predicate(item)).cloned().collect())
    }

    /// 批量 upsert：一次读、内存合并、一次写
    /// `should_update` 决定当 incoming 与 existing 的 id 相同时，是否用 incoming 替换 existing
    pub fn batch_upsert<F>(&self, incoming: Vec<T>, should_update: F) -> Result<BatchResult>
    where
        F: Fn(&T, &T) -> bool,
    {
        self.transaction(|items| {
            let mut index_map: HashMap<String, usize> = items
                .iter()
                .enumerate()
                .map(|(i, item)| (item.id().to_string(), i))
                .collect();

            let mut result = BatchResult::default();

            for incoming_item in incoming {
                let id = incoming_item.id().to_string();
                if let Some(&idx) = index_map.get(&id) {
                    if should_update(&items[idx], &incoming_item) {
                        items[idx] = incoming_item;
                        result.updated += 1;
                    }
                } else {
                    index_map.insert(id, items.len());
                    items.push(incoming_item);
                    result.added += 1;
                }
            }

            let changed = result.added > 0 || result.updated > 0;
            Ok((result, changed))
        })
    }

    /// 批量插入不存在的记录（跳过已存在的 ID）
    pub fn batch_insert_new(&self, incoming: Vec<T>) -> Result<usize> {
        self.transaction(|items| {
            let mut existing_ids: std::collections::HashSet<String> =
                items.iter().map(|item| item.id().to_string()).collect();

            let mut added = 0usize;
            for item in incoming {
                if existing_ids.insert(item.id().to_string()) {
                    items.push(item);
                    added += 1;
                }
            }

            Ok((added, added > 0))
        })
    }

    /// 批量写入（覆盖）
    pub fn replace_all(&self, items: Vec<T>) -> Result<()> {
        let _permit = crate::storage::read_lock();
        let _guard = self
            .mutation_lock
            .lock()
            .map_err(|error| anyhow::anyhow!("获取数据写锁失败: {error}"))?;
        self.save_all_unlocked(items)
    }

    /// 在同一个互斥区内完成读取、修改和按需写回。
    ///
    /// 闭包返回值中的 `bool` 表示数据是否发生变化；仅在为 `true` 时写入文件。
    /// 传给闭包的集合已在锁内读取，闭包中不要再次调用本 store 的写方法，
    /// 否则会尝试重复获取同一把非重入锁。
    pub fn transaction<R, F>(&self, mutation: F) -> Result<R>
    where
        F: FnOnce(&mut Vec<T>) -> Result<(R, bool)>,
    {
        let _permit = crate::storage::read_lock();
        let _guard = self
            .mutation_lock
            .lock()
            .map_err(|error| anyhow::anyhow!("获取数据事务锁失败: {error}"))?;
        let mut items = (*self.load_all_arc_unlocked()?).clone();
        let (result, changed) = mutation(&mut items)?;
        if changed {
            self.save_all_unlocked(items)?;
        }
        Ok(result)
    }

    /// 统计记录数
    pub fn count(&self) -> Result<usize> {
        Ok(self.load_all_arc_unlocked()?.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[derive(Serialize, Deserialize, Debug, Clone)]
    struct TestItem {
        id: String,
        name: String,
    }

    impl Identifiable for TestItem {
        fn id(&self) -> &str {
            &self.id
        }
    }

    fn setup(tmp: &Path) -> JsonStore<TestItem> {
        JsonStore::new(tmp, "test_items.json").unwrap()
    }

    #[test]
    fn test_insert_and_load() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();

        let items = store.load_all().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Alice");
    }

    #[test]
    fn test_get_by_id() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();

        let found = store.get_by_id("1").unwrap().unwrap();
        assert_eq!(found.name, "Alice");

        assert!(store.get_by_id("999").unwrap().is_none());
    }

    #[test]
    fn test_update_by_id() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();

        let updated = store
            .update_by_id(
                "1",
                TestItem {
                    id: "1".into(),
                    name: "Bob".into(),
                },
            )
            .unwrap();
        assert!(updated);

        let items = store.load_all().unwrap();
        assert_eq!(items[0].name, "Bob");
    }

    #[test]
    fn test_delete_by_id() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();
        store
            .insert(TestItem {
                id: "2".into(),
                name: "Bob".into(),
            })
            .unwrap();

        assert!(store.delete_by_id("1").unwrap());
        assert_eq!(store.count().unwrap(), 1);
        assert!(!store.delete_by_id("999").unwrap());
    }

    #[test]
    fn test_query() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();
        store
            .insert(TestItem {
                id: "2".into(),
                name: "Bob".into(),
            })
            .unwrap();

        let result = store.query(|item| item.name.starts_with('A')).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "Alice");
    }

    #[test]
    fn test_load_empty_file() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        let items = store.load_all().unwrap();
        assert!(items.is_empty());
    }

    #[test]
    fn concurrent_inserts_do_not_lose_updates() {
        const THREADS: usize = 8;
        const INSERTS_PER_THREAD: usize = 25;

        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(setup(tmp.path()));
        let start = Arc::new(Barrier::new(THREADS));
        let mut workers = Vec::new();

        for worker_id in 0..THREADS {
            let store = Arc::clone(&store);
            let start = Arc::clone(&start);
            workers.push(thread::spawn(move || {
                start.wait();
                for item_id in 0..INSERTS_PER_THREAD {
                    store
                        .insert(TestItem {
                            id: format!("{worker_id}:{item_id}"),
                            name: format!("worker-{worker_id}"),
                        })
                        .unwrap();
                }
            }));
        }

        for worker in workers {
            worker.join().unwrap();
        }

        let items = store.load_all().unwrap();
        assert_eq!(items.len(), THREADS * INSERTS_PER_THREAD);
        let unique_ids: std::collections::HashSet<_> =
            items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(unique_ids.len(), THREADS * INSERTS_PER_THREAD);
    }

    #[test]
    fn concurrent_batch_inserts_do_not_overwrite_each_other() {
        const THREADS: usize = 4;

        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(setup(tmp.path()));
        let start = Arc::new(Barrier::new(THREADS));
        let workers: Vec<_> = (0..THREADS)
            .map(|worker_id| {
                let store = Arc::clone(&store);
                let start = Arc::clone(&start);
                thread::spawn(move || {
                    let batch: Vec<_> = (0..20)
                        .map(|item_id| TestItem {
                            id: format!("batch-{worker_id}:{item_id}"),
                            name: format!("batch-{worker_id}"),
                        })
                        .collect();
                    start.wait();
                    assert_eq!(store.batch_insert_new(batch).unwrap(), 20);
                })
            })
            .collect();

        for worker in workers {
            worker.join().unwrap();
        }

        assert_eq!(store.count().unwrap(), THREADS * 20);
    }

    #[test]
    fn cache_hits_avoid_disk_reads_and_writes_update_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        // Write populates cache directly after atomic write.
        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();
        assert_eq!(store.disk_read_count(), 0);

        // Repeated reads hit in-memory cache with zero disk reads.
        assert_eq!(store.load_all().unwrap().len(), 1);
        assert_eq!(store.get_by_id("1").unwrap().unwrap().name, "Alice");
        assert_eq!(store.count().unwrap(), 1);
        assert_eq!(store.disk_read_count(), 0);

        // Clearing cache forces exactly one disk read, then hits cache again.
        store.clear_cache();
        assert_eq!(store.load_all().unwrap()[0].name, "Alice");
        assert_eq!(store.disk_read_count(), 1);
        assert_eq!(store.load_all().unwrap()[0].name, "Alice");
        assert_eq!(store.disk_read_count(), 1);

        // Subsequent update refreshes cache immediately without extra disk reads.
        assert!(store
            .update_by_id(
                "1",
                TestItem {
                    id: "1".into(),
                    name: "Bob".into(),
                },
            )
            .unwrap());
        assert_eq!(store.get_by_id("1").unwrap().unwrap().name, "Bob");
        assert_eq!(store.disk_read_count(), 1);
    }

    #[test]
    fn external_modification_and_deletion_invalidate_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();
        assert_eq!(store.get_by_id("1").unwrap().unwrap().name, "Alice");
        assert_eq!(store.disk_read_count(), 0);

        // External write bypassing JsonStore changes metadata (length/mtime/inode).
        let replacement = vec![
            TestItem {
                id: "1".into(),
                name: "Alice-External".into(),
            },
            TestItem {
                id: "2".into(),
                name: "Charlie".into(),
            },
        ];
        crate::storage::atomic::atomic_write(
            store.file_path(),
            serde_json::to_string_pretty(&replacement).unwrap().as_bytes(),
        )
        .unwrap();

        let reloaded = store.load_all().unwrap();
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded[0].name, "Alice-External");
        assert_eq!(reloaded[1].name, "Charlie");
        assert_eq!(store.disk_read_count(), 1);

        // Next read hits refreshed cache without re-reading disk.
        assert_eq!(store.count().unwrap(), 2);
        assert_eq!(store.disk_read_count(), 1);

        // External deletion invalidates cache and returns empty collection.
        fs::remove_file(store.file_path()).unwrap();
        assert!(store.load_all().unwrap().is_empty());
        assert_eq!(store.count().unwrap(), 0);
    }

    #[test]
    fn transaction_err_rolls_back_cache_and_disk_state() {
        // T2-CF24-03
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());
        store
            .insert(TestItem {
                id: "1".into(),
                name: "Initial".into(),
            })
            .unwrap();
        let disk_before = fs::read_to_string(store.file_path()).unwrap();

        let err = store
            .transaction(|items| {
                items.push(TestItem {
                    id: "2".into(),
                    name: "Uncommitted".into(),
                });
                items[0].name = "Mutated".into();
                Err::<((), bool), _>(anyhow::anyhow!("abort"))
            })
            .unwrap_err();
        assert!(err.to_string().contains("abort"));

        // Both cache and disk remain unchanged
        let cached = store.load_all().unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].id, "1");
        assert_eq!(cached[0].name, "Initial");
        assert_eq!(fs::read_to_string(store.file_path()).unwrap(), disk_before);

        store.clear_cache();
        let from_disk = store.load_all().unwrap();
        assert_eq!(from_disk.len(), 1);
        assert_eq!(from_disk[0].name, "Initial");
    }

    #[test]
    fn load_all_handles_missing_vs_corrupt_truncated_json_without_wiping_disk() {
        // T2-CF24-04
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());
        assert!(store.load_all().unwrap().is_empty());

        let corrupt_payload = "{\"bad";
        fs::write(store.file_path(), corrupt_payload).unwrap();

        let err = store.load_all().unwrap_err();
        assert!(!err.to_string().is_empty());
        assert_eq!(
            fs::read_to_string(store.file_path()).unwrap(),
            corrupt_payload,
            "corrupt JSON on disk must not be wiped on load_all error"
        );
    }

    #[test]
    fn load_all_shared_reuses_arc_on_cache_hit_and_allocates_fresh_arc_after_write() {
        let tmp = tempfile::tempdir().unwrap();
        let store = setup(tmp.path());

        store
            .insert(TestItem {
                id: "1".into(),
                name: "Alice".into(),
            })
            .unwrap();

        let first = store.load_all_shared().unwrap();
        let second = store.load_all_shared().unwrap();
        assert!(
            Arc::ptr_eq(&first, &second),
            "consecutive load_all_shared cache hits must share the exact same Arc<Vec<T>>"
        );
        assert_eq!(store.disk_read_count(), 0);

        // After a write, load_all_shared must return a fresh Arc reflecting the updated items
        store
            .insert(TestItem {
                id: "2".into(),
                name: "Bob".into(),
            })
            .unwrap();
        let after_write_1 = store.load_all_shared().unwrap();
        let after_write_2 = store.load_all_shared().unwrap();
        assert!(
            !Arc::ptr_eq(&first, &after_write_1),
            "write must publish a fresh Arc<Vec<T>> snapshot"
        );
        assert!(
            Arc::ptr_eq(&after_write_1, &after_write_2),
            "consecutive reads after write must share the new Arc<Vec<T>>"
        );
        assert_eq!(first.len(), 1);
        assert_eq!(after_write_1.len(), 2);
        assert_eq!(store.disk_read_count(), 0);
    }

    #[test]
    fn save_all_writes_compact_json_and_reads_block_while_exclusive_write_lock_is_held() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(setup(tmp.path()));

        store
            .insert(TestItem {
                id: "compact-1".into(),
                name: "Alice".into(),
            })
            .unwrap();
        let raw = fs::read_to_string(store.file_path()).unwrap();
        assert!(!raw.contains('\n'), "JsonStore 应落盘紧凑 JSON 减少写放大: {raw}");
        assert_eq!(store.get_by_id("compact-1").unwrap().unwrap().name, "Alice");

        // 持有全局写锁时，跨线程读路径必须等待写锁释放（防止备份恢复中途读撕裂）
        let exclusive = crate::storage::write_lock();
        let (tx, rx) = std::sync::mpsc::channel();
        let store_reader = Arc::clone(&store);
        let reader = thread::spawn(move || {
            let items = store_reader.load_all_shared().unwrap();
            tx.send(items.len()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(50)).is_err());

        // 同线程可重入读/写不会死锁
        store
            .insert(TestItem {
                id: "compact-2".into(),
                name: "Bob".into(),
            })
            .unwrap();
        assert_eq!(store.load_all_shared().unwrap().len(), 2);

        drop(exclusive);
        let seen_len = rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap();
        assert_eq!(seen_len, 2);
        reader.join().unwrap();
    }
}
