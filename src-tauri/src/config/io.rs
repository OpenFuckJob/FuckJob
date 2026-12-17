use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
use tauri::Manager;

use crate::{
    error::AppError,
    storage::{atomic::atomic_write, read_lock},
};

use super::{
    migration::{
        ensure_browser_exe_path, ensure_browser_user_data_dir, is_invalid_user_data_dir,
        load_default_config_from_yaml, load_repairs_can_be_persisted, parse_config_content,
        validate_and_normalize,
    },
    schema::{AppRuntimeConfig, CURRENT_SCHEMA_VERSION},
};

const CONFIG_FILE_NAME: &str = "app_config.yaml";
pub const MAX_CONFIG_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// 配置文件读写互斥锁。
///
/// 严守锁序：`DATA_LOCK` (`storage::read_lock` / `write_lock`) -> `CONFIG_LOCK` -> `CONFIG_CACHE`，
/// 防止备份还原独占写锁与配置并发读写之间出现死锁。
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigFileStamp {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
}

#[derive(Debug, Clone)]
struct CachedAppConfig {
    stamp: ConfigFileStamp,
    config: AppRuntimeConfig,
}

static CONFIG_CACHE: Mutex<Option<CachedAppConfig>> = Mutex::new(None);

fn read_file_stamp(path: &Path) -> Option<ConfigFileStamp> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    Some(ConfigFileStamp {
        path: path.to_path_buf(),
        len: meta.len(),
        modified,
    })
}

fn cache_get(stamp: &ConfigFileStamp) -> Option<AppRuntimeConfig> {
    let cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .as_ref()
        .filter(|entry| &entry.stamp == stamp)
        .map(|entry| entry.config.clone())
}

fn cache_put(path: &Path, config: &AppRuntimeConfig) {
    let entry = read_file_stamp(path).map(|stamp| CachedAppConfig {
        stamp,
        config: config.clone(),
    });
    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = entry;
}

pub(crate) fn invalidate_config_cache() {
    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = None;
}

fn invalidate_config_cache_for_path(path: &Path) {
    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.as_ref().is_some_and(|entry| entry.stamp.path == path) {
        *cache = None;
    }
}

pub fn config_path(app_handle: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    let config_dir = app_handle.path().app_config_dir().map_err(|error| {
        AppError::configuration("无法定位应用配置目录").with_detail(error.to_string())
    })?;
    Ok(config_dir.join(CONFIG_FILE_NAME))
}

pub fn load_app_config(
    app_handle: tauri::AppHandle,
) -> crate::command::base::CommandResult<AppRuntimeConfig> {
    match load_app_config_inner(app_handle) {
        Ok(cfg) => crate::command::base::CommandResult::ok(cfg),
        Err(err) => crate::command::base::CommandResult::err(err),
    }
}

pub fn load_app_config_inner(app_handle: tauri::AppHandle) -> Result<AppRuntimeConfig, AppError> {
    let path = config_path(&app_handle)?;
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load_app_config_locked(&app_handle, &path)
}

fn load_app_config_locked(
    app_handle: &tauri::AppHandle,
    path: &Path,
) -> Result<AppRuntimeConfig, AppError> {
    if let Some(stamp) = read_file_stamp(path) {
        if let Some(cached) = cache_get(&stamp) {
            return Ok(cached);
        }
    }

    if !path.exists() {
        let mut config = load_default_config_from_yaml();
        ensure_browser_user_data_dir(app_handle, &mut config)?;
        ensure_browser_exe_path(&mut config);
        return save_app_config_to_path_locked(path, config);
    }

    let mut config = read_config_file(path)?;
    let needs_save = is_invalid_user_data_dir(&config.browser_config.user_data_dir)
        || config
            .browser_config
            .chrome_exe_path
            .as_ref()
            .is_none_or(|p| p.trim().is_empty() || p.trim() == "null" || p.trim() == "None");

    ensure_browser_user_data_dir(app_handle, &mut config)?;
    ensure_browser_exe_path(&mut config);

    // 历史版本可能已把缺少模型名的草稿写入文件。此时即使浏览器路径
    // 需要自动修复，也不能为了写回路径就把整份配置送进严格保存并阻断启动。
    // 先保留内存中已修复的路径，等用户补全 LLM 配置后再一并落盘。
    if needs_save && load_repairs_can_be_persisted(&config) {
        return save_app_config_to_path_locked(path, config);
    }

    cache_put(path, &config);
    Ok(config)
}

/// 原子读-改-写应用配置，在单次 `DATA_LOCK -> CONFIG_LOCK` 持有期内完成加载、修改与落盘，
/// 消除并发配置写入时的丢失更新（lost update）。
pub fn update_app_config<F>(
    app_handle: tauri::AppHandle,
    mutate: F,
) -> Result<AppRuntimeConfig, AppError>
where
    F: FnOnce(&mut AppRuntimeConfig) -> Result<(), AppError>,
{
    let path = config_path(&app_handle)?;
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut config = load_app_config_locked(&app_handle, &path)?;
    mutate(&mut config)?;
    save_app_config_to_path_locked(&path, config)
}

/// 保存并返回落盘后的配置，细节见 [`save_app_config_unlocked`]
pub fn save_app_config_inner(
    app_handle: tauri::AppHandle,
    config: AppRuntimeConfig,
) -> Result<AppRuntimeConfig, AppError> {
    let _permit = read_lock();
    save_app_config_unlocked(app_handle, config)
}

/// 保存并返回**落盘后的**配置。
///
/// 返回规整结果而不是 `()`：`validate_and_normalize` 会做迁移、夹取上下界、
/// 补生成人格种子，落盘的内容和调用方提交的那份并不相同。不把它交回去，
/// 前端手里就一直是提交前的旧值，下次保存又原样提交一遍——对夹取类字段只是
/// 显示不同步，对人格种子则是每保存一次就换一套人格，「稳定随机」直接失效
pub(crate) fn save_app_config_unlocked(
    app_handle: tauri::AppHandle,
    config: AppRuntimeConfig,
) -> Result<AppRuntimeConfig, AppError> {
    let path = config_path(&app_handle)?;
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    save_app_config_to_path_locked(&path, config)
}

fn save_app_config_to_path_locked(
    path: &Path,
    mut config: AppRuntimeConfig,
) -> Result<AppRuntimeConfig, AppError> {
    validate_and_normalize(&mut config).map_err(AppError::validation)?;
    config.schema_version = CURRENT_SCHEMA_VERSION;
    let content = serde_yaml::to_string(&config).map_err(|error| {
        AppError::configuration("无法序列化应用配置").with_detail(error.to_string())
    })?;
    atomic_write(path, content.as_bytes())?;
    cache_put(path, &config);
    Ok(config)
}

fn read_config_file(path: &Path) -> Result<AppRuntimeConfig, AppError> {
    read_config_file_with_limit(path, MAX_CONFIG_FILE_BYTES)
}

fn read_config_file_with_limit(
    path: &Path,
    max_bytes: u64,
) -> Result<AppRuntimeConfig, AppError> {
    use std::io::Read;

    let meta = fs::metadata(path).map_err(|error| {
        AppError::storage("无法读取应用配置").with_detail(format!("{}: {error}", path.display()))
    })?;
    if !meta.is_file() {
        return Err(AppError::validation("请选择有效的配置文件"));
    }
    if meta.len() > max_bytes {
        return Err(AppError::validation(format!(
            "配置文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        )));
    }
    let file = fs::File::open(path).map_err(|error| {
        AppError::storage("无法读取应用配置").with_detail(format!("{}: {error}", path.display()))
    })?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| {
            AppError::storage("无法读取应用配置")
                .with_detail(format!("{}: {error}", path.display()))
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(AppError::validation(format!(
            "配置文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        )));
    }
    let content = String::from_utf8(bytes).map_err(|error| {
        AppError::configuration("应用配置文件不是有效的 UTF-8 文本")
            .with_detail(format!("{}: {error}", path.display()))
    })?;
    parse_config_content(&content).map_err(|error| {
        AppError::configuration("应用配置格式无效")
            .with_detail(format!("{}: {error}", path.display()))
    })
}

fn validate_export_config_path(raw_path: &str) -> Result<PathBuf, AppError> {
    if raw_path.contains('\0') {
        return Err(AppError::validation("导出路径包含非法字符"));
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("导出路径不能为空"));
    }
    let path = PathBuf::from(trimmed);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(AppError::validation("导出路径不能包含上级目录跳转 (..)"));
    }
    if path.file_name().is_none() {
        return Err(AppError::validation("导出路径必须指定文件名"));
    }
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("yaml" | "yml")) {
        return Err(AppError::validation("导出配置文件仅支持 .yaml 或 .yml 扩展名"));
    }
    Ok(path)
}

pub fn import_app_config_inner(
    app_handle: tauri::AppHandle,
    path: &str,
) -> Result<AppRuntimeConfig, AppError> {
    if path.contains('\0') {
        return Err(AppError::validation("导入路径包含非法字符"));
    }
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("导入路径不能为空"));
    }
    let mut config = read_config_file_with_limit(Path::new(trimmed), MAX_CONFIG_FILE_BYTES)?;
    ensure_browser_user_data_dir(&app_handle, &mut config)?;
    ensure_browser_exe_path(&mut config);
    save_app_config_inner(app_handle, config)
}

pub fn export_app_config_inner(path: &str, mut config: AppRuntimeConfig) -> Result<(), AppError> {
    let validated_path = validate_export_config_path(path)?;
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    validate_and_normalize(&mut config).map_err(AppError::validation)?;
    config.schema_version = CURRENT_SCHEMA_VERSION;
    let content = serde_yaml::to_string(&config).map_err(|error| {
        AppError::configuration("无法序列化应用配置").with_detail(error.to_string())
    })?;
    atomic_write(&validated_path, content.as_bytes())?;
    invalidate_config_cache_for_path(&validated_path);
    Ok(())
}

#[cfg(test)]
fn load_cached_or_read_config_with<F>(
    path: &Path,
    mut read_from_disk: F,
) -> Result<AppRuntimeConfig, AppError>
where
    F: FnMut(&Path) -> Result<AppRuntimeConfig, AppError>,
{
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(stamp) = read_file_stamp(path) {
        if let Some(cached) = cache_get(&stamp) {
            return Ok(cached);
        }
    }
    let config = read_from_disk(path)?;
    cache_put(path, &config);
    Ok(config)
}

#[cfg(test)]
fn update_app_config_at_path<F>(path: &Path, mutate: F) -> Result<AppRuntimeConfig, AppError>
where
    F: FnOnce(&mut AppRuntimeConfig) -> Result<(), AppError>,
{
    let _permit = read_lock();
    let _config_guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut config = if let Some(stamp) = read_file_stamp(path) {
        match cache_get(&stamp) {
            Some(cached) => cached,
            None => read_config_file(path)?,
        }
    } else {
        read_config_file(path)?
    };
    mutate(&mut config)?;
    save_app_config_to_path_locked(path, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_app_config;

    #[test]
    fn read_config_file_rejects_missing_and_malformed_yaml_without_touching_existing_file() {
        // T2-CF20-05
        let dir = tempfile::tempdir().unwrap();
        let missing_path = dir.path().join("does_not_exist.yaml");
        let missing_err = read_config_file(&missing_path).unwrap_err();
        assert_eq!(missing_err.code, crate::error::AppErrorCode::Storage);

        let existing_path = dir.path().join("config.yaml");
        let valid_yaml = serde_yaml::to_string(&default_app_config()).unwrap();
        fs::write(&existing_path, &valid_yaml).unwrap();

        let malformed_path = dir.path().join("malformed.yaml");
        fs::write(&malformed_path, "llm_config: [:::").unwrap();
        let parse_err = read_config_file(&malformed_path).unwrap_err();
        assert_eq!(parse_err.code, crate::error::AppErrorCode::Configuration);

        assert!(parse_config_content("llm_config: [:::").is_err());
        assert_eq!(fs::read_to_string(&existing_path).unwrap(), valid_yaml);
    }

    static CONFIG_CACHE_TEST_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn config_cache_hits_on_matching_stamp_invalidates_on_change_and_isolates_paths() {
        let _guard = CONFIG_CACHE_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let path_a = dir_a.path().join("app_config.yaml");
        let path_b = dir_b.path().join("app_config.yaml");

        let mut cfg_a = default_app_config();
        cfg_a.global_company_blacklist = vec!["甲公司".to_string()];
        let mut cfg_b = default_app_config();
        cfg_b.global_company_blacklist = vec!["乙公司".to_string()];

        export_app_config_inner(path_a.to_str().unwrap(), cfg_a).unwrap();
        export_app_config_inner(path_b.to_str().unwrap(), cfg_b).unwrap();
        invalidate_config_cache();

        let mut disk_reads = 0usize;
        let first = load_cached_or_read_config_with(&path_a, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 1);
        assert_eq!(first.global_company_blacklist, vec!["甲公司"]);

        // Second read on same unchanged file must hit memory cache without touching disk parser
        let second = load_cached_or_read_config_with(&path_a, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 1);
        assert_eq!(second.global_company_blacklist, vec!["甲公司"]);

        // Reading a different temp path must NOT return path_a's cached config
        let other = load_cached_or_read_config_with(&path_b, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 2);
        assert_eq!(other.global_company_blacklist, vec!["乙公司"]);

        // External write changing file length invalidates cache immediately
        let mut updated_b = other.clone();
        updated_b.global_company_blacklist.push("丙公司长名称".to_string());
        let yaml = serde_yaml::to_string(&updated_b).unwrap();
        fs::write(&path_b, yaml).unwrap();
        let reloaded = load_cached_or_read_config_with(&path_b, |p| {
            disk_reads += 1;
            read_config_file(p)
        })
        .unwrap();
        assert_eq!(disk_reads, 3);
        assert_eq!(
            reloaded.global_company_blacklist,
            vec!["乙公司", "丙公司长名称"]
        );
    }

    #[test]
    fn update_app_config_serializes_concurrent_read_modify_writes_without_lost_updates() {
        let _guard = CONFIG_CACHE_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app_config.yaml");
        export_app_config_inner(path.to_str().unwrap(), default_app_config()).unwrap();
        invalidate_config_cache();

        let workers = 8usize;
        let mut handles = Vec::with_capacity(workers);
        for idx in 0..workers {
            let worker_path = path.clone();
            handles.push(std::thread::spawn(move || {
                update_app_config_at_path(&worker_path, |cfg| {
                    cfg.global_company_blacklist.push(format!("并发公司-{idx}"));
                    Ok(())
                })
                .unwrap();
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let final_cfg = read_config_file(&path).unwrap();
        assert_eq!(final_cfg.global_company_blacklist.len(), workers);
        for idx in 0..workers {
            assert!(
                final_cfg
                    .global_company_blacklist
                    .contains(&format!("并发公司-{idx}")),
                "missing concurrent update {idx}"
            );
        }
    }

    #[test]
    fn export_and_import_config_enforce_path_extension_traversal_and_size_limits() {
        use crate::error::AppErrorCode;

        let dir = tempfile::tempdir().unwrap();
        let cfg = default_app_config();

        // Reject traversal, empty, null byte, and non-yaml extensions
        for bad_path in [
            "",
            "   ",
            "bad\0.yaml",
            "../escape.yaml",
            "/tmp/../escape.yml",
            dir.path().join("config.txt").to_str().unwrap(),
            dir.path().join("config.json").to_str().unwrap(),
            dir.path().join("no_ext").to_str().unwrap(),
        ] {
            let err = export_app_config_inner(bad_path, cfg.clone()).unwrap_err();
            assert_eq!(
                err.code,
                AppErrorCode::Validation,
                "expected validation error for export path `{bad_path}`"
            );
        }

        // Accept .yaml and .yml (case-insensitive)
        let yaml_path = dir.path().join("exported.YAML");
        let yml_path = dir.path().join("exported.yml");
        export_app_config_inner(yaml_path.to_str().unwrap(), cfg.clone()).unwrap();
        export_app_config_inner(yml_path.to_str().unwrap(), cfg).unwrap();
        assert!(yaml_path.exists());
        assert!(yml_path.exists());

        // Reject > 4 MB config file cleanly before parsing
        let huge_yaml = dir.path().join("huge.yaml");
        let file = fs::File::create(&huge_yaml).unwrap();
        file.set_len(MAX_CONFIG_FILE_BYTES + 1).unwrap();
        drop(file);
        let size_err = read_config_file_with_limit(&huge_yaml, MAX_CONFIG_FILE_BYTES).unwrap_err();
        assert_eq!(size_err.code, AppErrorCode::Validation);
        assert!(size_err.message.contains("超过限制"));
    }
}
