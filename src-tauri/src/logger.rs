use std::{
    cell::RefCell,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    marker::PhantomData,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{LazyLock, Mutex, RwLock},
};

use anyhow::{anyhow, Result};
use chrono::Local;
use regex::Regex;
use tauri::Manager;

use crate::rpa::run_flow::PlatformKind;

const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;
const TAIL_READ_CHUNK_BYTES: usize = 64 * 1024;

static LOG_FILE_PATH: LazyLock<RwLock<Option<PathBuf>>> = LazyLock::new(|| RwLock::new(None));
static LOG_IO_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

static AUTH_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(authorization\s*[:=]\s*)(?:(?:bearer|basic|token|digest)\s+)?([^\s,;}'"\r\n]+)"#)
        .expect("compile AUTH_HEADER_RE")
});
static CREDENTIAL_KV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b((?:x-api-key|api[_-]?key|access[_-]?token|refresh[_-]?token|token|cookie|secret|password|passwd)\s*[:=]\s*)([^\s,;}&'"\r\n]+)"#,
    )
    .expect("compile CREDENTIAL_KV_RE")
});
static URL_QUERY_SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)([?&](?:key|access_token|token|secret|api_key|apikey|sign|password)=)([^&\s,;}'"\r\n]+)"#)
        .expect("compile URL_QUERY_SECRET_RE")
});
static WEBHOOK_PATH_SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)((?:/open-apis/bot/v\d+/hook/|https?://api\.day\.app/))([^/?#\s,;}'"\r\n]+)"#)
        .expect("compile WEBHOOK_PATH_SECRET_RE")
});
static BARE_SK_KEY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bsk-[A-Za-z0-9_-]{8,}\b"#).expect("compile BARE_SK_KEY_RE"));
static JSON_SENSITIVE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)("(?:x-api-key|api[_-]?key|authorization|access[_-]?token|token|cookie|secret|password|resume_content|chat_body|prompt)"\s*:\s*")[^"]*(")"#,
    )
    .expect("compile JSON_SENSITIVE_RE")
});
static SENSITIVE_BODY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b((?:resume_content|resume|chat_body|chat_messages|prompt)\s*[:=]\s*)(?:Some\("[^"]*"\)|"[^"]*"|[^,;}]+)"#,
    )
    .expect("compile SENSITIVE_BODY_RE")
});

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LogContext {
    pub task_id: Option<String>,
    pub platform: Option<PlatformKind>,
}

thread_local! {
    /// Logging context belongs to the task's dedicated worker thread. Keeping it
    /// thread-local prevents concurrent BOSS and Liepin workers from overwriting
    /// each other's labels.
    static CURRENT_CONTEXT: RefCell<LogContext> = RefCell::new(LogContext::default());
}

/// Restores the previous context when a scoped logging operation finishes.
/// The marker makes the guard non-Send so it cannot be dropped on another thread.
pub struct LogContextGuard {
    previous: Option<LogContext>,
    _thread_bound: PhantomData<Rc<()>>,
}

impl Drop for LogContextGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            CURRENT_CONTEXT.with(|current| *current.borrow_mut() = previous);
        }
    }
}

pub fn init(app_handle: &tauri::AppHandle) -> Result<()> {
    let data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| anyhow!("获取应用数据目录失败: {}", e))?;
    std::fs::create_dir_all(&data_dir)?;
    let log_path = data_dir.join("rpa.log");
    let mut path = LOG_FILE_PATH
        .write()
        .map_err(|e| anyhow!("获取日志路径写锁失败: {}", e))?;
    *path = Some(log_path);
    Ok(())
}

pub fn path() -> Result<PathBuf> {
    LOG_FILE_PATH
        .read()
        .map_err(|e| anyhow!("获取日志路径读锁失败: {}", e))?
        .clone()
        .ok_or_else(|| anyhow!("日志文件路径未初始化"))
}

fn rotated_log_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

pub fn clear() -> Result<()> {
    let _io = LOG_IO_LOCK
        .lock()
        .map_err(|e| anyhow!("获取日志文件锁失败: {}", e))?;
    let path = path()?;
    if path.exists() {
        fs::write(&path, "")?;
    }
    let backup = rotated_log_path(&path);
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }
    Ok(())
}

pub fn set_platform(platform: Option<PlatformKind>) -> Result<()> {
    CURRENT_CONTEXT.with(|current| current.borrow_mut().platform = platform);
    Ok(())
}

pub fn set_task_id(task_id: Option<String>) -> Result<()> {
    CURRENT_CONTEXT.with(|current| current.borrow_mut().task_id = task_id);
    Ok(())
}

/// Installs a complete context for the current worker thread and restores the
/// prior context when the returned guard is dropped.
pub fn scoped_context(task_id: Option<String>, platform: Option<PlatformKind>) -> LogContextGuard {
    let context = LogContext { task_id, platform };
    let previous = CURRENT_CONTEXT.with(|current| current.replace(context));
    LogContextGuard {
        previous: Some(previous),
        _thread_bound: PhantomData,
    }
}

pub fn current_context() -> LogContext {
    CURRENT_CONTEXT.with(|current| current.borrow().clone())
}

pub fn info(msg: impl ToString) -> Result<()> {
    write_log("INFO", &msg.to_string())
}

pub fn warning(msg: impl ToString) -> Result<()> {
    write_log("WARN", &msg.to_string())
}

pub fn error(msg: impl ToString) -> Result<()> {
    write_log("ERROR", &msg.to_string())
}

fn write_log_to_path(path: &Path, level: &str, msg: &str, max_bytes: u64) -> Result<()> {
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S");
    let context = current_context();
    let task_prefix = context
        .task_id
        .as_ref()
        .map(|task_id| format!("[task={task_id}] "))
        .unwrap_or_default();
    let platform_prefix = context
        .platform
        .map(|platform| format!("[{}] ", platform_log_label(platform)))
        .unwrap_or_default();
    let line = format!(
        "[{}] [{}] {}{}{}\n",
        timestamp,
        level,
        task_prefix,
        platform_prefix,
        redact(msg)
    );

    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > 0 && meta.len().saturating_add(line.len() as u64) > max_bytes {
            let backup = rotated_log_path(path);
            let _ = fs::remove_file(&backup);
            fs::rename(path, &backup)?;
        }
    }

    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(line.as_bytes())?;
    Ok(())
}

fn write_log(level: &str, msg: &str) -> Result<()> {
    let _io = LOG_IO_LOCK
        .lock()
        .map_err(|e| anyhow!("获取日志文件锁失败: {}", e))?;
    let path = path()?;
    write_log_to_path(&path, level, msg, MAX_LOG_FILE_BYTES)
}

fn platform_log_label(platform: PlatformKind) -> &'static str {
    match platform {
        PlatformKind::Boss => "BOSS",
        PlatformKind::Liepin => "猎聘",
        PlatformKind::Job51 => "51job",
    }
}

fn read_tail_lines_from_path(path: &Path, n: usize, chunk_size: usize) -> Result<String> {
    if n == 0 || !path.exists() {
        return Ok(String::new());
    }
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        return Ok(String::new());
    }

    let step = chunk_size.max(1);
    let mut offset = file_len;
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut newline_count = 0usize;
    let mut ends_with_newline: Option<bool> = None;

    while offset > 0 {
        let to_read = (offset as usize).min(step);
        offset -= to_read as u64;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf)?;

        if ends_with_newline.is_none() {
            ends_with_newline = Some(buf.last() == Some(&b'\n'));
        }
        newline_count += buf.iter().filter(|&&b| b == b'\n').count();
        chunks.push(buf);

        let needed_newlines = if ends_with_newline == Some(true) {
            n.saturating_add(1)
        } else {
            n
        };
        if newline_count >= needed_newlines {
            break;
        }
    }

    let total_len: usize = chunks.iter().map(Vec::len).sum();
    let mut combined = Vec::with_capacity(total_len);
    for chunk in chunks.into_iter().rev() {
        combined.extend_from_slice(&chunk);
    }

    // If we stopped mid-file, drop the partial leading line before UTF-8 decoding so we
    // never split a multi-byte UTF-8 sequence at a chunk boundary.
    let slice = if offset > 0 {
        match combined.iter().position(|&b| b == b'\n') {
            Some(pos) => &combined[pos + 1..],
            None => &combined[..],
        }
    } else {
        &combined[..]
    };

    let content = String::from_utf8_lossy(slice);
    let all_lines: Vec<&str> = content.lines().collect();
    let start = all_lines.len().saturating_sub(n);
    Ok(all_lines[start..].join("\n"))
}

pub fn read_tail_lines(n: usize) -> Result<String> {
    let _io = LOG_IO_LOCK
        .lock()
        .map_err(|e| anyhow!("获取日志文件锁失败: {}", e))?;
    let path = path()?;
    read_tail_lines_from_path(&path, n, TAIL_READ_CHUNK_BYTES)
}

pub fn redact(message: &str) -> String {
    let mut safe = AUTH_HEADER_RE.replace_all(message, "$1[REDACTED]").into_owned();
    safe = CREDENTIAL_KV_RE.replace_all(&safe, "$1[REDACTED]").into_owned();
    safe = URL_QUERY_SECRET_RE.replace_all(&safe, "$1[REDACTED]").into_owned();
    safe = WEBHOOK_PATH_SECRET_RE.replace_all(&safe, "$1[REDACTED]").into_owned();
    safe = BARE_SK_KEY_RE.replace_all(&safe, "[REDACTED]").into_owned();
    safe = JSON_SENSITIVE_RE.replace_all(&safe, "$1[REDACTED]$2").into_owned();
    safe = SENSITIVE_BODY_RE.replace_all(&safe, "$1[REDACTED]").into_owned();
    safe
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpa::run_flow::PlatformKind;
    use std::sync::{Arc, Barrier, Mutex as TestMutex};

    static TEST_LOG_LOCK: TestMutex<()> = TestMutex::new(());

    fn use_temp_log_file() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("create temp dir");
        let path = dir.path().join("rpa.log");
        *LOG_FILE_PATH.write().expect("lock log path") = Some(path);
        set_platform(Some(PlatformKind::Liepin)).expect("set platform");
        dir
    }

    #[test]
    fn prefixes_logs_with_current_platform_and_clears_context() {
        let _test_guard = TEST_LOG_LOCK.lock().expect("lock logger test");
        let _dir = use_temp_log_file();

        info("开始处理岗位").expect("write platform log");
        set_platform(None).expect("clear platform");
        info("无平台日志").expect("write unscoped log");

        let content = read_tail_lines(10).expect("read log");

        assert!(content.contains("[猎聘] 开始处理岗位"));
        assert!(content.contains("[INFO] 无平台日志"));
        assert!(!content.contains("[猎聘] 无平台日志"));
    }

    #[test]
    fn redacts_credentials_and_sensitive_bodies() {
        let input = r#"Authorization: Bearer standard-secret api_key=sk-live cookie=session123 {"resume_content":"my resume","prompt":"private prompt"}"#;
        let safe = redact(input);
        assert!(!safe.contains("Bearer-secret"));
        assert!(!safe.contains("sk-live"));
        assert!(!safe.contains("session123"));
        assert!(!safe.contains("my resume"));
        assert!(!safe.contains("private prompt"));
        assert!(!safe.contains("standard-secret"));
    }

    #[test]
    fn concurrent_thread_contexts_do_not_cross_contaminate_logs() {
        let _test_guard = TEST_LOG_LOCK.lock().expect("lock logger test");
        let _dir = use_temp_log_file();
        set_platform(None).expect("clear test thread platform");

        let start = Arc::new(Barrier::new(2));
        let boss_start = Arc::clone(&start);
        let boss = std::thread::spawn(move || {
            let _context = scoped_context(Some("boss-1".into()), Some(PlatformKind::Boss));
            boss_start.wait();
            for index in 0..20 {
                info(format!("boss-message-{index}")).expect("write boss log");
                std::thread::yield_now();
            }
        });

        let liepin_start = Arc::clone(&start);
        let liepin = std::thread::spawn(move || {
            let _context = scoped_context(Some("liepin-2".into()), Some(PlatformKind::Liepin));
            liepin_start.wait();
            for index in 0..20 {
                info(format!("liepin-message-{index}")).expect("write liepin log");
                std::thread::yield_now();
            }
        });

        boss.join().expect("boss worker");
        liepin.join().expect("liepin worker");

        let content = read_tail_lines(100).expect("read concurrent log");
        for line in content.lines() {
            if line.contains("boss-message-") {
                assert!(line.contains("[task=boss-1] [BOSS]"), "{line}");
                assert!(!line.contains("猎聘"), "{line}");
            }
            if line.contains("liepin-message-") {
                assert!(line.contains("[task=liepin-2] [猎聘]"), "{line}");
                assert!(!line.contains("BOSS"), "{line}");
            }
        }
    }

    #[test]
    fn scoped_context_restores_previous_thread_context() {
        let _test_guard = TEST_LOG_LOCK.lock().expect("lock logger test");
        set_platform(Some(PlatformKind::Boss)).expect("set outer platform");
        set_task_id(Some("outer".into())).expect("set outer task");

        {
            let _context = scoped_context(Some("inner".into()), Some(PlatformKind::Liepin));
            assert_eq!(
                current_context(),
                LogContext {
                    task_id: Some("inner".into()),
                    platform: Some(PlatformKind::Liepin),
                }
            );
        }

        assert_eq!(
            current_context(),
            LogContext {
                task_id: Some("outer".into()),
                platform: Some(PlatformKind::Boss),
            }
        );
        set_task_id(None).expect("clear outer task");
        set_platform(None).expect("clear outer platform");
    }

    #[test]
    fn redacts_webhook_urls_bare_sk_keys_headers_and_preserves_trailing_context() {
        let input = concat!(
            "Authorization: Bearer top-secret-jwt status=401 ",
            "x-api-key: raw-hdr-key secret=my-sec password=pw123 ",
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=wecom-key-1&debug=1 ",
            "https://oapi.dingtalk.com/robot/send?access_token=ding-tok-2&timestamp=100 ",
            "https://example.com/hook?token=url-tok-3 ",
            "https://open.feishu.cn/open-apis/bot/v2/hook/feishu-uuid-4 ",
            "https://api.day.app/bark-device-key-5/notify ",
            "bare=sk-ant-api03-1234567890abcdef"
        );
        let safe = redact(input);

        for leaked in [
            "top-secret-jwt",
            "raw-hdr-key",
            "my-sec",
            "pw123",
            "wecom-key-1",
            "ding-tok-2",
            "url-tok-3",
            "feishu-uuid-4",
            "bark-device-key-5",
            "sk-ant-api03-1234567890abcdef",
        ] {
            assert!(!safe.contains(leaked), "leaked {leaked} in: {safe}");
        }
        // Tightened Authorization regex must preserve trailing non-secret context
        assert!(safe.contains("status=401"), "trailing context stripped: {safe}");
        assert!(safe.contains("&debug=1"), "non-secret query param stripped: {safe}");
    }

    #[test]
    fn rotates_log_file_when_exceeding_max_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("rpa.log");
        let backup_path = rotated_log_path(&log_path);

        write_log_to_path(&log_path, "INFO", "first-entry-1234567890", 120).unwrap();
        write_log_to_path(&log_path, "INFO", "second-entry-1234567890", 120).unwrap();
        write_log_to_path(&log_path, "INFO", "third-entry-triggers-rotation", 120).unwrap();

        assert!(backup_path.exists(), "expected rotated rpa.log.1");
        let rotated = fs::read_to_string(&backup_path).unwrap();
        let active = fs::read_to_string(&log_path).unwrap();
        assert!(rotated.contains("first-entry-1234567890"));
        assert!(active.contains("third-entry-triggers-rotation"));
        assert!(!active.contains("first-entry-1234567890"));
    }

    #[test]
    fn read_tail_lines_reads_backwards_across_small_chunks_and_utf8_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("rpa.log");
        let mut lines = Vec::new();
        for idx in 1..=50 {
            lines.push(format!("[INFO] 第{idx:02}行：中文日志内容测试-abcdef"));
        }
        fs::write(&log_path, format!("{}\n", lines.join("\n"))).unwrap();

        // Force tiny 17-byte chunks to split multi-byte UTF-8 characters mid-sequence
        let tail = read_tail_lines_from_path(&log_path, 5, 17).unwrap();
        let got: Vec<&str> = tail.lines().collect();
        assert_eq!(got.len(), 5);
        assert_eq!(got[0], "[INFO] 第46行：中文日志内容测试-abcdef");
        assert_eq!(got[4], "[INFO] 第50行：中文日志内容测试-abcdef");

        // Requesting more lines than exist returns all lines cleanly
        let all = read_tail_lines_from_path(&log_path, 200, 19).unwrap();
        assert_eq!(all.lines().count(), 50);
        assert_eq!(read_tail_lines_from_path(&log_path, 0, 17).unwrap(), "");
    }
}
