use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};

/// 单个平台的同步元数据（上次同步时间 + 增量水位线）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct PlatformSyncMeta {
    pub platform: String,
    #[serde(default)]
    pub last_synced_at: Option<String>,
    /// 已同步到的最新消息毫秒时间戳；下次增量扫描命中此水位线即可提前截断。
    #[serde(default)]
    pub watermark_ms: i64,
    #[serde(default)]
    pub last_scanned: usize,
    #[serde(default)]
    pub last_updated: usize,
    #[serde(default)]
    pub last_unread_total: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    /// 平台侧触发每日沟通/投递上限的本地日期（YYYY-MM-DD），次日自动失效。
    #[serde(default)]
    pub daily_cap_hit_date: Option<String>,
    /// 平台侧软风控冷却截止时刻（毫秒时间戳），过期自动失效。
    #[serde(default)]
    pub cooldown_until_ms: Option<i64>,
}

/// 零点击列表同步采集到的单岗位实时信号（不覆盖 `JobDetail` 主结构，保证完全向后兼容）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SyncedJobSignal {
    pub job_id: String,
    pub platform: String,
    #[serde(default)]
    pub unread_count: u32,
    #[serde(default)]
    pub last_message_preview: Option<String>,
    #[serde(default)]
    pub last_message_at: Option<i64>,
    #[serde(default)]
    pub last_message_received: Option<bool>,
    #[serde(default)]
    pub platform_status_tag: Option<String>,
    #[serde(default)]
    pub interview_invited: bool,
    #[serde(default)]
    pub rejected_by_platform: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncStateFile {
    #[serde(default)]
    pub platforms: HashMap<String, PlatformSyncMeta>,
    #[serde(default)]
    pub signals: HashMap<String, SyncedJobSignal>,
}

struct SyncStateStore {
    path: PathBuf,
    state: Mutex<SyncStateFile>,
}

static STORE: OnceLock<SyncStateStore> = OnceLock::new();

fn target_path(data_dir: &Path) -> PathBuf {
    data_dir.join("data").join("sync_state.json")
}

fn legacy_path(data_dir: &Path) -> PathBuf {
    data_dir.join("sync_state.json")
}

fn load_or_migrate_state(data_dir: &Path) -> (PathBuf, SyncStateFile) {
    let target = target_path(data_dir);
    let legacy = legacy_path(data_dir);

    if target.exists() {
        let raw = fs::read_to_string(&target).unwrap_or_default();
        let state = serde_json::from_str::<SyncStateFile>(&raw).unwrap_or_default();
        return (target, state);
    }

    if legacy.exists() {
        let loaded = fs::read_to_string(&legacy)
            .ok()
            .and_then(|raw| serde_json::from_str::<SyncStateFile>(&raw).ok());
        if let Some(state) = loaded {
            if persist_locked(&target, &state).is_ok() {
                let _ = fs::remove_file(&legacy);
            }
            return (target, state);
        }
        return (target, SyncStateFile::default());
    }

    (target, SyncStateFile::default())
}

pub fn init(data_dir: &Path) -> Result<()> {
    let (path, loaded) = load_or_migrate_state(data_dir);
    let _ = STORE.set(SyncStateStore {
        path,
        state: Mutex::new(loaded),
    });
    Ok(())
}

fn persist_locked(path: &Path, state: &SyncStateFile) -> Result<()> {
    let _permit = crate::storage::read_lock();
    let json = serde_json::to_string_pretty(state).context("序列化同步状态失败")?;
    crate::storage::atomic::atomic_write(path, json.as_bytes())
        .map_err(anyhow::Error::from)
        .context("写入同步状态文件失败")
}

pub fn export_state() -> SyncStateFile {
    let Some(store) = STORE.get() else {
        return SyncStateFile::default();
    };
    let guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
    guard.clone()
}

pub fn replace_state(state: SyncStateFile) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        *guard = state;
        persist_locked(&store.path, &guard)?;
    }
    super::notify_job_data_changed();
    Ok(())
}

pub fn merge_state(incoming: SyncStateFile) -> Result<usize> {
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let changed = {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = 0usize;

        for (key, mut meta) in incoming.platforms {
            let platform = if meta.platform.trim().is_empty() {
                key.trim().to_string()
            } else {
                meta.platform.trim().to_string()
            };
            if platform.is_empty() {
                continue;
            }
            meta.platform = platform.clone();
            let should_replace = match guard.platforms.get(&platform) {
                None => true,
                Some(existing) => {
                    if meta.daily_cap_hit_date.is_none() {
                        meta.daily_cap_hit_date = existing.daily_cap_hit_date.clone();
                    }
                    if meta.cooldown_until_ms.is_none() {
                        meta.cooldown_until_ms = existing.cooldown_until_ms;
                    }
                    meta.watermark_ms > existing.watermark_ms
                        || (meta.watermark_ms == existing.watermark_ms
                            && meta.last_synced_at > existing.last_synced_at)
                        || meta.daily_cap_hit_date > existing.daily_cap_hit_date
                        || meta.cooldown_until_ms > existing.cooldown_until_ms
                }
            };
            if should_replace {
                guard.platforms.insert(platform, meta);
                count += 1;
            }
        }

        for (key, mut sig) in incoming.signals {
            if sig.job_id.trim().is_empty() {
                sig.job_id = key.trim().to_string();
            }
            if sig.job_id.trim().is_empty() {
                continue;
            }
            let next = match guard.signals.get(&sig.job_id) {
                Some(existing) => {
                    let merged = merge_signal(existing, sig);
                    if signal_semantically_eq(existing, &merged) {
                        continue;
                    }
                    SyncedJobSignal {
                        updated_at: if merged.updated_at.trim().is_empty() {
                            now.clone()
                        } else {
                            merged.updated_at
                        },
                        ..merged
                    }
                }
                None => {
                    if sig.updated_at.trim().is_empty() {
                        sig.updated_at = now.clone();
                    }
                    sig
                }
            };
            guard.signals.insert(next.job_id.clone(), next);
            count += 1;
        }

        if count > 0 {
            persist_locked(&store.path, &guard)?;
        }
        count
    };
    if changed > 0 {
        super::notify_job_data_changed();
    }
    Ok(changed)
}

pub fn remove_signals(job_ids: &[String]) -> Result<usize> {
    if job_ids.is_empty() {
        return Ok(0);
    }
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    let removed = {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = 0usize;
        for id in job_ids {
            if guard.signals.remove(id).is_some() {
                count += 1;
            }
        }
        if count > 0 {
            persist_locked(&store.path, &guard)?;
        }
        count
    };
    if removed > 0 {
        super::notify_job_data_changed();
    }
    Ok(removed)
}

pub fn list_platform_meta() -> Vec<PlatformSyncMeta> {
    let Some(store) = STORE.get() else {
        return Vec::new();
    };
    let guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
    let mut items: Vec<PlatformSyncMeta> = guard.platforms.values().cloned().collect();
    items.sort_by(|a, b| a.platform.cmp(&b.platform));
    items
}

pub fn get_platform_meta(platform: &str) -> PlatformSyncMeta {
    let Some(store) = STORE.get() else {
        return PlatformSyncMeta {
            platform: platform.to_string(),
            ..Default::default()
        };
    };
    let guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .platforms
        .get(platform)
        .cloned()
        .unwrap_or_else(|| PlatformSyncMeta {
            platform: platform.to_string(),
            ..Default::default()
        })
}

fn upsert_platform_meta_in(state: &mut SyncStateFile, mut meta: PlatformSyncMeta) {
    if let Some(existing) = state.platforms.get(&meta.platform) {
        if meta.daily_cap_hit_date.is_none() {
            meta.daily_cap_hit_date = existing.daily_cap_hit_date.clone();
        }
        if meta.cooldown_until_ms.is_none() {
            meta.cooldown_until_ms = existing.cooldown_until_ms;
        }
    }
    state.platforms.insert(meta.platform.clone(), meta);
}

fn mark_daily_cap_hit_in(state: &mut SyncStateFile, platform: &str, date: &str) {
    let entry = state
        .platforms
        .entry(platform.to_string())
        .or_insert_with(|| PlatformSyncMeta {
            platform: platform.to_string(),
            ..Default::default()
        });
    entry.daily_cap_hit_date = Some(date.trim().to_string());
}

fn is_daily_cap_hit_on(meta: &PlatformSyncMeta, today: &str) -> bool {
    meta.daily_cap_hit_date.as_deref() == Some(today)
}

fn set_cooldown_until_in(state: &mut SyncStateFile, platform: &str, until_ms: i64) {
    let entry = state
        .platforms
        .entry(platform.to_string())
        .or_insert_with(|| PlatformSyncMeta {
            platform: platform.to_string(),
            ..Default::default()
        });
    entry.cooldown_until_ms = Some(until_ms);
}

fn active_cooldown_from(meta: &PlatformSyncMeta, now_ms: i64) -> Option<i64> {
    meta.cooldown_until_ms.filter(|&ts| ts > now_ms)
}

fn clear_guard_state_in(state: &mut SyncStateFile, platform: &str) -> PlatformSyncMeta {
    let entry = state
        .platforms
        .entry(platform.to_string())
        .or_insert_with(|| PlatformSyncMeta {
            platform: platform.to_string(),
            ..Default::default()
        });
    entry.daily_cap_hit_date = None;
    entry.cooldown_until_ms = None;
    entry.clone()
}

fn clear_guard_state_in_store(store: &SyncStateStore, platform: &str) -> Result<PlatformSyncMeta> {
    let _permit = crate::storage::read_lock();
    let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
    let updated = clear_guard_state_in(&mut guard, platform);
    persist_locked(&store.path, &guard)?;
    Ok(updated)
}

pub fn clear_guard_state(platform: &str) -> Result<PlatformSyncMeta> {
    let trimmed = platform.trim();
    if trimmed.is_empty() {
        anyhow::bail!("平台标识不能为空");
    }
    let Some(store) = STORE.get() else {
        return Ok(PlatformSyncMeta {
            platform: trimmed.to_string(),
            ..Default::default()
        });
    };
    let updated = clear_guard_state_in_store(store, trimmed)?;
    super::notify_job_data_changed();
    Ok(updated)
}

pub fn save_platform_meta(meta: PlatformSyncMeta) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        upsert_platform_meta_in(&mut guard, meta);
        persist_locked(&store.path, &guard)?;
    }
    super::notify_job_data_changed();
    Ok(())
}

pub fn mark_daily_cap_hit(platform: &str, date: &str) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    let trimmed = date.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        mark_daily_cap_hit_in(&mut guard, platform, trimmed);
        persist_locked(&store.path, &guard)?;
    }
    super::notify_job_data_changed();
    Ok(())
}

pub fn is_daily_cap_hit_today(platform: &str) -> bool {
    let today = Local::now().format("%Y-%m-%d").to_string();
    let meta = get_platform_meta(platform);
    is_daily_cap_hit_on(&meta, &today)
}

pub fn set_cooldown_until(platform: &str, until_ms: i64) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        set_cooldown_until_in(&mut guard, platform, until_ms);
        persist_locked(&store.path, &guard)?;
    }
    super::notify_job_data_changed();
    Ok(())
}

pub fn active_cooldown_until_ms(platform: &str) -> Option<i64> {
    let now_ms = Local::now().timestamp_millis();
    let meta = get_platform_meta(platform);
    active_cooldown_from(&meta, now_ms)
}

pub fn list_signals() -> HashMap<String, SyncedJobSignal> {
    let Some(store) = STORE.get() else {
        return HashMap::new();
    };
    let guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
    guard.signals.clone()
}

pub(crate) fn signal_semantically_eq(a: &SyncedJobSignal, b: &SyncedJobSignal) -> bool {
    a.job_id == b.job_id
        && a.platform == b.platform
        && a.unread_count == b.unread_count
        && a.last_message_preview == b.last_message_preview
        && a.last_message_at == b.last_message_at
        && a.last_message_received == b.last_message_received
        && a.platform_status_tag == b.platform_status_tag
        && a.interview_invited == b.interview_invited
        && a.rejected_by_platform == b.rejected_by_platform
}

/// 批量写入零点击采集的岗位信号；同一岗位仅在语义字段发生变化时写盘。
pub fn upsert_signals(items: Vec<SyncedJobSignal>) -> Result<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    let Some(store) = STORE.get() else {
        return Ok(0);
    };
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let changed = {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = 0usize;

        for mut incoming in items {
            if incoming.job_id.trim().is_empty() {
                continue;
            }
            let next = match guard.signals.get(&incoming.job_id) {
                Some(existing) => {
                    let merged = merge_signal(existing, incoming);
                    if signal_semantically_eq(existing, &merged) {
                        continue;
                    }
                    SyncedJobSignal {
                        updated_at: now.clone(),
                        ..merged
                    }
                }
                None => {
                    incoming.updated_at = now.clone();
                    incoming
                }
            };
            guard.signals.insert(next.job_id.clone(), next);
            count += 1;
        }

        if count > 0 {
            persist_locked(&store.path, &guard)?;
        }
        count
    };

    if changed > 0 {
        super::notify_job_data_changed();
    }
    Ok(changed)
}

/// 当某个岗位已经被点开处理未读后，清零本地记录的未读角标。
pub fn clear_unread_for_job(job_id: &str) {
    let Some(store) = STORE.get() else {
        return;
    };
    let changed = {
        let _permit = crate::storage::read_lock();
        let mut guard = store.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(signal) = guard.signals.get_mut(job_id) {
            if signal.unread_count > 0 {
                signal.unread_count = 0;
                let _ = persist_locked(&store.path, &guard);
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if changed {
        super::notify_job_data_changed();
    }
}

pub(crate) fn merge_signal(
    existing: &SyncedJobSignal,
    incoming: SyncedJobSignal,
) -> SyncedJobSignal {
    let existing_ts = existing.last_message_at.unwrap_or(0);
    let incoming_ts = incoming.last_message_at.unwrap_or(0);
    let existing_has_ts = existing.last_message_at.is_some_and(|ts| ts > 0);
    let incoming_has_ts = incoming.last_message_at.is_some_and(|ts| ts > 0);
    let incoming_is_timeless_over_dated = existing_has_ts && !incoming_has_ts;
    let incoming_is_newer = !incoming_is_timeless_over_dated && incoming_ts >= existing_ts;

    let unread_count = if incoming_is_timeless_over_dated {
        // 无时间戳的 DOM 兜底信号不得清零已记录的未读数，但可叠加更高的未读观测
        existing.unread_count.max(incoming.unread_count)
    } else if incoming_is_newer || !existing_has_ts {
        // 未读数以本次最新列表观测为准（列表上未读清零代表用户已在手机/网页端读过）
        incoming.unread_count
    } else {
        existing.unread_count
    };

    SyncedJobSignal {
        job_id: incoming.job_id,
        platform: incoming.platform,
        unread_count,
        last_message_preview: if incoming_is_newer {
            incoming
                .last_message_preview
                .or_else(|| existing.last_message_preview.clone())
        } else {
            existing
                .last_message_preview
                .clone()
                .or(incoming.last_message_preview)
        },
        last_message_at: Some(existing_ts.max(incoming_ts)).filter(|ts| *ts > 0),
        last_message_received: if incoming_is_newer {
            incoming
                .last_message_received
                .or(existing.last_message_received)
        } else {
            existing
                .last_message_received
                .or(incoming.last_message_received)
        },
        platform_status_tag: if incoming_is_newer {
            incoming
                .platform_status_tag
                .or_else(|| existing.platform_status_tag.clone())
        } else {
            existing
                .platform_status_tag
                .clone()
                .or(incoming.platform_status_tag)
        },
        // 面试邀约与平台拒绝属于正向累积信号，一旦确认不会因旧列表回退
        interview_invited: existing.interview_invited || incoming.interview_invited,
        rejected_by_platform: existing.rejected_by_platform || incoming.rejected_by_platform,
        updated_at: if incoming.updated_at.is_empty() {
            existing.updated_at.clone()
        } else {
            incoming.updated_at
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_signal_keeps_newer_preview_and_updates_unread_count() {
        let old = SyncedJobSignal {
            job_id: "job-1".into(),
            platform: "boss".into(),
            unread_count: 2,
            last_message_preview: Some("你好，可以发简历吗".into()),
            last_message_at: Some(1_000),
            last_message_received: Some(true),
            platform_status_tag: None,
            interview_invited: false,
            rejected_by_platform: false,
            updated_at: "t1".into(),
        };
        let next = SyncedJobSignal {
            job_id: "job-1".into(),
            platform: "boss".into(),
            unread_count: 0,
            last_message_preview: Some("约明天下午 3 点面试方便吗？".into()),
            last_message_at: Some(2_000),
            last_message_received: Some(true),
            platform_status_tag: Some("约面试".into()),
            interview_invited: true,
            rejected_by_platform: false,
            updated_at: "t2".into(),
        };

        let merged = merge_signal(&old, next);
        assert_eq!(merged.unread_count, 0);
        assert_eq!(
            merged.last_message_preview.as_deref(),
            Some("约明天下午 3 点面试方便吗？")
        );
        assert!(merged.interview_invited);
        assert_eq!(merged.platform_status_tag.as_deref(), Some("约面试"));
    }

    #[test]
    fn signal_semantically_eq_ignores_updated_at() {
        let a = SyncedJobSignal {
            job_id: "job-1".into(),
            platform: "boss".into(),
            unread_count: 1,
            last_message_preview: Some("您好".into()),
            last_message_at: Some(1_000),
            last_message_received: Some(true),
            platform_status_tag: Some("1 条未读".into()),
            interview_invited: false,
            rejected_by_platform: false,
            updated_at: "2026-11-28 10:00:00".into(),
        };
        let mut b = a.clone();
        b.updated_at = "2026-11-28 10:05:00".into();
        assert!(signal_semantically_eq(&a, &b));

        b.unread_count = 0;
        assert!(!signal_semantically_eq(&a, &b));
    }

    #[test]
    fn timeless_dom_signal_preserves_dated_status_tag_and_unread_count() {
        let dated = SyncedJobSignal {
            job_id: "job-1".into(),
            platform: "boss".into(),
            unread_count: 2,
            last_message_preview: Some("约明天下午面试".into()),
            last_message_at: Some(5_000),
            last_message_received: Some(true),
            platform_status_tag: Some("收到约面".into()),
            interview_invited: true,
            rejected_by_platform: false,
            updated_at: "t1".into(),
        };
        let dom_zero = SyncedJobSignal {
            job_id: "job-1".into(),
            platform: "boss".into(),
            unread_count: 0,
            last_message_preview: Some("较弱的DOM摘要".into()),
            last_message_at: None,
            last_message_received: None,
            platform_status_tag: Some("沟通中".into()),
            interview_invited: false,
            rejected_by_platform: false,
            updated_at: "t2".into(),
        };

        let merged = merge_signal(&dated, dom_zero);
        assert_eq!(merged.unread_count, 2);
        assert_eq!(merged.last_message_at, Some(5_000));
        assert_eq!(merged.last_message_preview.as_deref(), Some("约明天下午面试"));
        assert_eq!(merged.platform_status_tag.as_deref(), Some("收到约面"));
        assert!(merged.interview_invited);

        // If timeless DOM sees higher unread count, keep the max without clobbering status tag
        let dom_higher = SyncedJobSignal {
            job_id: "job-1".into(),
            platform: "boss".into(),
            unread_count: 3,
            last_message_preview: None,
            last_message_at: None,
            last_message_received: Some(true),
            platform_status_tag: Some("3 条未读".into()),
            interview_invited: false,
            rejected_by_platform: false,
            updated_at: "t3".into(),
        };
        let merged_higher = merge_signal(&dated, dom_higher);
        assert_eq!(merged_higher.unread_count, 3);
        assert_eq!(merged_higher.platform_status_tag.as_deref(), Some("收到约面"));
    }

    #[test]
    fn daily_cap_hit_matches_only_today_and_survives_meta_sync_updates() {
        let mut state = SyncStateFile::default();
        mark_daily_cap_hit_in(&mut state, "boss", "2026-12-02");

        let meta = state.platforms.get("boss").unwrap();
        assert!(is_daily_cap_hit_on(meta, "2026-12-02"));
        assert!(!is_daily_cap_hit_on(meta, "2026-12-03"));

        // 同步聊天历史写回基础元数据时不应误清今日上限标记与冷却时间
        upsert_platform_meta_in(
            &mut state,
            PlatformSyncMeta {
                platform: "boss".into(),
                last_synced_at: Some("2026-12-02 12:00:00".into()),
                watermark_ms: 999,
                last_scanned: 10,
                last_updated: 2,
                last_unread_total: 1,
                last_error: None,
                daily_cap_hit_date: None,
                cooldown_until_ms: None,
            },
        );
        let preserved = state.platforms.get("boss").unwrap();
        assert!(is_daily_cap_hit_on(preserved, "2026-12-02"));
        assert_eq!(preserved.watermark_ms, 999);
    }

    #[test]
    fn cooldown_expires_once_current_time_reaches_or_passes_deadline() {
        let mut state = SyncStateFile::default();
        set_cooldown_until_in(&mut state, "boss", 10_000);

        let meta = state.platforms.get("boss").unwrap();
        assert_eq!(active_cooldown_from(meta, 9_999), Some(10_000));
        assert_eq!(active_cooldown_from(meta, 10_000), None);
        assert_eq!(active_cooldown_from(meta, 15_000), None);

        // 向后兼容反序列化：缺少新字段时默认均为 None
        let legacy: PlatformSyncMeta =
            serde_json::from_str(r#"{"platform":"boss","watermark_ms":42}"#).unwrap();
        assert_eq!(legacy.daily_cap_hit_date, None);
        assert_eq!(legacy.cooldown_until_ms, None);
    }

    #[test]
    fn migrates_legacy_sync_state_into_data_subdir_and_removes_legacy_file() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("sync_state.json");
        let target = dir.path().join("data").join("sync_state.json");

        let mut expected = SyncStateFile::default();
        expected.platforms.insert(
            "boss".into(),
            PlatformSyncMeta {
                platform: "boss".into(),
                watermark_ms: 123_456,
                ..Default::default()
            },
        );
        expected.signals.insert(
            "boss:job-1".into(),
            SyncedJobSignal {
                job_id: "boss:job-1".into(),
                platform: "boss".into(),
                unread_count: 2,
                ..Default::default()
            },
        );
        fs::write(&legacy, serde_json::to_string_pretty(&expected).unwrap()).unwrap();

        let (resolved_path, loaded) = load_or_migrate_state(dir.path());

        assert_eq!(resolved_path, target);
        assert!(target.exists());
        assert!(!legacy.exists());
        assert_eq!(loaded.platforms.get("boss").unwrap().watermark_ms, 123_456);
        assert_eq!(loaded.signals.get("boss:job-1").unwrap().unread_count, 2);

        let persisted: SyncStateFile =
            serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(persisted.platforms.get("boss").unwrap().watermark_ms, 123_456);
    }

    #[test]
    fn keeps_corrupt_legacy_sync_state_intact_and_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("sync_state.json");
        let target = dir.path().join("data").join("sync_state.json");
        fs::write(&legacy, "{not valid json").unwrap();

        let (resolved_path, loaded) = load_or_migrate_state(dir.path());

        assert_eq!(resolved_path, target);
        assert!(legacy.exists());
        assert!(!target.exists());
        assert!(loaded.platforms.is_empty());
        assert!(loaded.signals.is_empty());
    }

    #[test]
    fn prefers_target_sync_state_when_both_target_and_legacy_exist() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("sync_state.json");
        let target = dir.path().join("data").join("sync_state.json");
        fs::create_dir_all(target.parent().unwrap()).unwrap();

        let mut legacy_state = SyncStateFile::default();
        legacy_state.platforms.insert(
            "boss".into(),
            PlatformSyncMeta {
                platform: "boss".into(),
                watermark_ms: 100,
                ..Default::default()
            },
        );
        let mut target_state = SyncStateFile::default();
        target_state.platforms.insert(
            "boss".into(),
            PlatformSyncMeta {
                platform: "boss".into(),
                watermark_ms: 999,
                ..Default::default()
            },
        );
        fs::write(&legacy, serde_json::to_string(&legacy_state).unwrap()).unwrap();
        fs::write(&target, serde_json::to_string(&target_state).unwrap()).unwrap();

        let (resolved_path, loaded) = load_or_migrate_state(dir.path());

        assert_eq!(resolved_path, target);
        assert_eq!(loaded.platforms.get("boss").unwrap().watermark_ms, 999);
    }

    #[test]
    fn clear_guard_state_clears_cap_and_cooldown_and_persists_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let path = target_path(dir.path());
        let mut initial = SyncStateFile::default();
        initial.platforms.insert(
            "boss".into(),
            PlatformSyncMeta {
                platform: "boss".into(),
                last_synced_at: Some("2026-12-02 10:00:00".into()),
                watermark_ms: 88_888,
                last_scanned: 12,
                last_updated: 3,
                last_unread_total: 2,
                last_error: None,
                daily_cap_hit_date: Some("2026-12-02".into()),
                cooldown_until_ms: Some(9_999_999_999_999),
            },
        );
        let store = SyncStateStore {
            path: path.clone(),
            state: Mutex::new(initial),
        };

        let updated = clear_guard_state_in_store(&store, "boss").unwrap();
        assert_eq!(updated.platform, "boss");
        assert_eq!(updated.daily_cap_hit_date, None);
        assert_eq!(updated.cooldown_until_ms, None);
        // Preserves unrelated sync metadata fields
        assert_eq!(updated.watermark_ms, 88_888);
        assert_eq!(updated.last_scanned, 12);

        // Immediately persisted to disk
        let persisted: SyncStateFile =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let disk_meta = persisted.platforms.get("boss").unwrap();
        assert_eq!(disk_meta.daily_cap_hit_date, None);
        assert_eq!(disk_meta.cooldown_until_ms, None);
        assert_eq!(disk_meta.watermark_ms, 88_888);

        // Blank platform rejected by public entrypoint
        assert!(clear_guard_state("   ").is_err());
    }
}
