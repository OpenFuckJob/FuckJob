#[cfg(test)]
use std::net::TcpListener;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    fs,
    future::Future,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    pin::Pin,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        LazyLock, Mutex, RwLock,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};
use rust_drission::{cdp::CdpClient, stealth_inject, ChromiumPage, Page};
use serde::{Deserialize, Serialize};
use tauri::Manager;
use uuid::Uuid;

use crate::config::{self, BrowserConfig};

const MAX_RETAINED_TASK_TABS: usize = 64;

#[derive(Default)]
struct RetainedTabRegistry {
    ids: std::collections::HashSet<String>,
    order: std::collections::VecDeque<String>,
}

impl RetainedTabRegistry {
    fn insert(&mut self, id: String) {
        if self.ids.insert(id.clone()) {
            self.order.push_back(id);
            while self.order.len() > MAX_RETAINED_TASK_TABS {
                if let Some(oldest) = self.order.pop_front() {
                    self.ids.remove(&oldest);
                }
            }
        }
    }

    fn filter_to_close<T>(&mut self, tabs: Vec<T>, key: impl Fn(&T) -> String) -> Vec<T> {
        let remaining = tabs_to_close(tabs, &mut self.ids, key);
        self.order.retain(|id| self.ids.contains(id));
        remaining
    }
}

static RETAINED_TASK_TABS: LazyLock<Mutex<RetainedTabRegistry>> =
    LazyLock::new(|| Mutex::new(RetainedTabRegistry::default()));

/// Keep a verification page open after its task exits so it can be handled in Chrome.
pub fn retain_task_tab(page: &Page) -> Result<()> {
    RETAINED_TASK_TABS
        .lock()
        .map_err(|error| anyhow!("保留任务页面失败: {error}"))?
        .insert(page.tab_id().to_owned());
    Ok(())
}

fn tabs_to_close<T>(tabs: Vec<T>, retained: &mut std::collections::HashSet<String>, key: impl Fn(&T) -> String) -> Vec<T> {
    tabs.into_iter().filter(|tab| !retained.remove(&key(tab))).collect()
}

// ================================
// 浏览器环境检测
// ================================

#[derive(Serialize, Debug, Clone)]
pub struct BrowserEnvStatus {
    pub browser_found: bool,
    pub browser_name: Option<String>,
    pub browser_path: Option<String>,
    pub user_data_dir_ok: bool,
    pub user_data_dir: Option<String>,
}

/// 检测系统中已安装的浏览器路径，优先级：Chrome > Edge
pub fn detect_browser_path() -> Option<(&'static str, PathBuf)> {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[
            (
                "Chrome",
                &["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
            ),
            (
                "Edge",
                &["/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"],
            ),
        ]
    } else if cfg!(target_os = "windows") {
        &[
            (
                "Chrome",
                &[
                    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                    r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
                ],
            ),
            (
                "Edge",
                &[
                    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
                    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                ],
            ),
        ]
    } else {
        &[
            (
                "Chrome",
                &[
                    "/usr/bin/google-chrome",
                    "/usr/bin/google-chrome-stable",
                    "/usr/bin/chromium-browser",
                    "/usr/bin/chromium",
                ],
            ),
            (
                "Edge",
                &["/usr/bin/microsoft-edge", "/usr/bin/microsoft-edge-stable"],
            ),
        ]
    };

    for (name, paths) in candidates {
        for path_str in *paths {
            let path = PathBuf::from(path_str);
            if path.exists() {
                return Some((*name, path));
            }
        }
    }
    None
}

pub fn check_browser_env_status(config: &BrowserConfig) -> BrowserEnvStatus {
    let detected = detect_browser_path();
    let has_explicit_path = config
        .chrome_exe_path
        .as_ref()
        .is_some_and(|p| !p.trim().is_empty() && p.trim() != "null" && p.trim() != "None");

    let (browser_found, browser_name, browser_path) = if has_explicit_path {
        let path = config.chrome_exe_path.as_ref().unwrap();
        (
            PathBuf::from(path).exists(),
            Some("自定义路径".to_string()),
            Some(path.clone()),
        )
    } else if let Some((name, path)) = detected {
        (
            true,
            Some(name.to_string()),
            Some(path.to_string_lossy().to_string()),
        )
    } else {
        (false, None, None)
    };

    let user_data_dir_ok = !config.user_data_dir.trim().is_empty()
        && config.user_data_dir.trim() != "null"
        && config.user_data_dir.trim() != "None";
    let user_data_dir = if user_data_dir_ok {
        Some(config.user_data_dir.clone())
    } else {
        None
    };

    BrowserEnvStatus {
        browser_found,
        browser_name,
        browser_path,
        user_data_dir_ok,
        user_data_dir,
    }
}

static BROWSER_SESSION: LazyLock<RwLock<BrowserSession>> =
    LazyLock::new(|| RwLock::new(BrowserSession::Empty));
static APP_HANDLE: LazyLock<RwLock<Option<tauri::AppHandle>>> = LazyLock::new(|| RwLock::new(None));
static ACTIVE_DEBUG_PORT: LazyLock<RwLock<Option<u16>>> = LazyLock::new(|| RwLock::new(None));
/// Serializes the check-and-launch sequence. `BROWSER_SESSION` also protects its
/// own state, but this lock additionally closes the race between ensuring the
/// managed process and establishing a task-scoped CDP connection.
static MANAGED_BROWSER_START_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
static ACTIVE_TASK_BROWSER_LEASES: AtomicUsize = AtomicUsize::new(0);

const DEFAULT_RPA_DEBUG_PORT: u16 = 9876;
/// 默认端口被无关进程占用时，依次尝试的备用端口个数。9876 是 ddns-go 等常见
/// 工具的默认监听端口，固定单端口会让本应用在这些环境里完全无法启动浏览器。
const FALLBACK_RPA_DEBUG_PORT_COUNT: u16 = 4;
const BROWSER_START_ATTEMPTS: usize = 3;
const CDP_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
/// 探测响应的读取上限。非 CDP 服务（如管理后台）可能返回很大的 HTML 页面，
/// 判定所需的信息只在头部，读满即可停止。
const CDP_PROBE_MAX_BYTES: usize = 16 * 1024;
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// CDP `Browser.close` 后轮询端口与进程退出的最大次数（10 * 50ms = 500ms）。
const GRACEFUL_SHUTDOWN_MAX_POLLS: usize = 10;
/// 强杀托管进程后等待操作系统回收退出的最大轮询次数（10 * 50ms = 500ms）。
const FORCE_SHUTDOWN_MAX_POLLS: usize = 10;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 调试端口的占用情况。仅凭 TCP 握手无法区分后两者，而它们需要完全不同的处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DebugPortProbe {
    /// 无人监听，可用于启动浏览器。
    Free,
    /// 监听方是可用的 Chrome CDP 端点。
    Cdp,
    /// 端口被非 CDP 进程占用（例如 ddns-go 的 Web 管理端）。
    Occupied,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManagedBrowserRecord {
    pid: u32,
    port: u16,
    user_data_dir: String,
}

enum BrowserSession {
    Empty,
    Ready(ChromiumPage),
    InUse { close_requested: bool },
}

/// Tabs created through a task lease. Keeping ownership explicit is important:
/// taking a before/after snapshot of all Chrome tabs is racy when two tasks
/// create tabs at the same time.
struct TaskOwnedTabs<T> {
    tabs: Vec<T>,
}

impl<T> Default for TaskOwnedTabs<T> {
    fn default() -> Self {
        Self { tabs: Vec::new() }
    }
}

impl<T> TaskOwnedTabs<T> {
    fn register(&mut self, tab: T) {
        self.tabs.push(tab);
    }

    fn drain(&mut self) -> Vec<T> {
        std::mem::take(&mut self.tabs)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.tabs.len()
    }
}

/// A task-isolated CDP connection and the tabs created through it.
///
/// The underlying `ChromiumPage` is deliberately only exposed by shared
/// reference. This prevents task code from calling `close_browser()`, while
/// still allowing it to create listeners and use browser-level read APIs.
pub struct TaskBrowserLease {
    browser: ChromiumPage,
    main_tab: Page,
    owned_tabs: Mutex<TaskOwnedTabs<Page>>,
    counted_active: bool,
}

impl TaskBrowserLease {
    /// The task's dedicated initial tab.
    pub fn tab(&self) -> &Page {
        &self.main_tab
    }

    /// The task's independent CDP connection. Only a shared reference is
    /// returned, so this lease cannot terminate the managed Chrome process.
    pub fn browser(&self) -> &ChromiumPage {
        &self.browser
    }

    /// Create another stealth tab owned by this task. It will be closed along
    /// with the main tab when the lease finishes.
    pub fn new_stealth_tab(&self) -> Result<Page> {
        let tab = new_stealth_tab(&self.browser)?;
        self.owned_tabs
            .lock()
            .map_err(|e| anyhow!("获取任务标签页锁失败: {}", e))?
            .register(tab.clone());
        Ok(tab)
    }

    fn close_owned_tabs(&self) -> Result<()> {
        let tabs = self
            .owned_tabs
            .lock()
            .map_err(|e| anyhow!("获取任务标签页锁失败: {}", e))?
            .drain();
        let tabs = {
            let mut retained = RETAINED_TASK_TABS
                .lock()
                .map_err(|error| anyhow!("保留任务页面失败: {error}"))?;
            retained.filter_to_close(tabs, |page| page.tab_id().to_owned())
        };
        close_task_owned_tabs(tabs)
    }
}

impl Drop for TaskBrowserLease {
    fn drop(&mut self) {
        // Best-effort fallback for cancellation/panic paths. `with_task_browser`
        // performs the same cleanup explicitly so it can report an error.
        let _ = self.close_owned_tabs();
        if self.counted_active {
            ACTIVE_TASK_BROWSER_LEASES.fetch_sub(1, Ordering::AcqRel);
            self.counted_active = false;
        }
    }
}

pub fn init_app_handle(app_handle: tauri::AppHandle) -> Result<()> {
    let mut handle = APP_HANDLE
        .write()
        .map_err(|e| anyhow!("获取应用句柄写锁失败: {}", e))?;
    *handle = Some(app_handle);
    Ok(())
}

pub fn app_handle() -> Option<tauri::AppHandle> {
    APP_HANDLE.read().ok().and_then(|h| h.clone())
}

fn load_browser_config() -> Result<BrowserConfig> {
    let app_handle = APP_HANDLE
        .read()
        .map_err(|e| anyhow!("获取应用句柄读锁失败: {}", e))?
        .clone()
        .ok_or_else(|| anyhow!("应用句柄尚未初始化"))?;

    let config = config::load_app_config_inner(app_handle).map_err(|e| anyhow!(e))?;
    Ok(config.browser_config)
}

/// 初始化浏览器会话
pub fn init_browser_session(config: &BrowserConfig) -> Result<()> {
    let mut session = BROWSER_SESSION
        .write()
        .map_err(|e| anyhow!("获取浏览器会话写锁失败: {}", e))?;

    match &*session {
        BrowserSession::Ready(browser) => {
            if is_browser_session_usable(browser) {
                return Ok(());
            } else {
                *session = BrowserSession::Empty;
            }
        }
        BrowserSession::InUse { .. } => {
            // A legacy `with_browser` caller currently owns the anchor
            // connection. Task-scoped callers can still attach through CDP;
            // never reset the anchor here because that would race its later
            // restore and could launch/attach a second session unnecessarily.
            let active_port = ACTIVE_DEBUG_PORT
                .read()
                .ok()
                .and_then(|port| *port)
                .filter(|&port| port > 0)
                .is_some_and(is_cdp_port_active);
            if active_port {
                return Ok(());
            }
            return Err(anyhow!("浏览器会话正在初始化或使用中，请稍后重试"));
        }
        BrowserSession::Empty => {}
    }

    let previous_session = std::mem::replace(
        &mut *session,
        BrowserSession::InUse {
            close_requested: false,
        },
    );
    let previous_session = match previous_session {
        BrowserSession::Ready(_) => BrowserSession::Empty,
        previous => previous,
    };

    let browser = match create_browser(config) {
        Ok(browser) => browser,
        Err(err) => {
            *session = previous_session;
            return Err(err);
        }
    };

    *session = BrowserSession::Ready(browser);

    Ok(())
}

enum CdpFetchOutcome {
    Unreachable,
    Response(Vec<u8>),
    ReadTimedOut(Vec<u8>),
}

/// 向调试端口发起一次 `GET /json/version`，区分连接失败、正常返回与读超时。
///
/// 这里不复用 `ChromiumPage::connect`：探测失败是正常分支而非异常，走 CDP 客户端
/// 会额外承担建立 WebSocket 的开销与噪音日志。CDP 的 HTTP 端点是明文 HTTP/1.1，
/// 手写请求即可，也避免为一次探活引入 HTTP 客户端依赖。
fn fetch_cdp_version_outcome(port: u16) -> CdpFetchOutcome {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, CDP_PROBE_TIMEOUT) else {
        return CdpFetchOutcome::Unreachable;
    };
    if stream.set_read_timeout(Some(CDP_PROBE_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(CDP_PROBE_TIMEOUT)).is_err()
    {
        return CdpFetchOutcome::Unreachable;
    }

    // Chrome 会校验 Host 头必须是 IP 或 localhost，这里固定用回环地址。
    let request = format!(
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return CdpFetchOutcome::Unreachable;
    }

    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut timed_out = false;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                response.extend_from_slice(&chunk[..read]);
                if response.len() >= CDP_PROBE_MAX_BYTES {
                    break;
                }
            }
            Err(err) => {
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    timed_out = true;
                }
                // 读超时或连接被对端重置时，已读到的部分同样足够判定。
                break;
            }
        }
    }

    if timed_out {
        CdpFetchOutcome::ReadTimedOut(response)
    } else {
        CdpFetchOutcome::Response(response)
    }
}

fn fetch_cdp_version_response(port: u16) -> Option<Vec<u8>> {
    match fetch_cdp_version_outcome(port) {
        CdpFetchOutcome::Unreachable => None,
        CdpFetchOutcome::Response(response) | CdpFetchOutcome::ReadTimedOut(response) => {
            Some(response)
        }
    }
}

/// 判断响应是否来自 Chrome 的 CDP 端点。
///
/// `webSocketDebuggerUrl` 是 CDP 独有字段，ddns-go 这类 Web 服务对
/// `/json/version` 只会返回 302／404／HTML，都无法通过这里的校验。
fn is_cdp_version_response(response: &[u8]) -> bool {
    let Some(separator) = response.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let (head, body) = response.split_at(separator);
    let Ok(head) = std::str::from_utf8(head) else {
        return false;
    };
    let status_ok = head.lines().next().is_some_and(|status_line| {
        status_line.starts_with("HTTP/1.") && status_line.contains(" 200")
    });
    if !status_ok {
        return false;
    }

    let Ok(body) = std::str::from_utf8(&body[4..]) else {
        return false;
    };
    if let Ok(payload) = serde_json::from_str::<serde_json::Value>(body.trim()) {
        return payload
            .get("webSocketDebuggerUrl")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|url| url.starts_with("ws://"));
    }
    // 传输层编码（如 chunked）会让整体解析失败。此时退化为特征匹配：该字段仍是
    // CDP 独有的，不会把普通 Web 服务误判成浏览器。
    body.contains("\"webSocketDebuggerUrl\"") && body.contains("ws://")
}

/// Extract the browser-level WebSocket URL used for commands such as
/// `Target.createTarget`. Unlike the feature probe above, callers need the
/// exact URL, so a loosely matched or chunked payload is not sufficient here.
fn parse_cdp_websocket_url(response: &[u8]) -> Option<String> {
    let separator = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")?;
    let (head, body) = response.split_at(separator);
    let head = std::str::from_utf8(head).ok()?;
    let status_ok = head.lines().next().is_some_and(|status_line| {
        status_line.starts_with("HTTP/1.") && status_line.contains(" 200")
    });
    if !status_ok {
        return None;
    }

    serde_json::from_slice::<serde_json::Value>(&body[4..])
        .ok()?
        .get("webSocketDebuggerUrl")?
        .as_str()
        .filter(|url| url.starts_with("ws://") || url.starts_with("wss://"))
        .map(str::to_string)
}

fn connect_browser_cdp(port: u16) -> Result<CdpClient> {
    let response =
        fetch_cdp_version_response(port).ok_or_else(|| anyhow!("无法读取浏览器调试端口 {port}"))?;
    let websocket_url = parse_cdp_websocket_url(&response)
        .ok_or_else(|| anyhow!("浏览器调试端口 {port} 未返回可用的 WebSocket 地址"))?;
    Ok(CdpClient::connect(&websocket_url)?)
}

fn probe_debug_port(port: u16) -> DebugPortProbe {
    match fetch_cdp_version_outcome(port) {
        CdpFetchOutcome::Unreachable => DebugPortProbe::Free,
        CdpFetchOutcome::Response(response) => {
            if is_cdp_version_response(&response) {
                DebugPortProbe::Cdp
            } else {
                DebugPortProbe::Occupied
            }
        }
        CdpFetchOutcome::ReadTimedOut(response) => {
            if is_cdp_version_response(&response) {
                return DebugPortProbe::Cdp;
            }
            // Chrome 短暂高负载时单次读取可能超时，重试一次后再判定为非 CDP 占用
            std::thread::sleep(Duration::from_millis(150));
            match fetch_cdp_version_outcome(port) {
                CdpFetchOutcome::Unreachable => DebugPortProbe::Free,
                CdpFetchOutcome::Response(retry) | CdpFetchOutcome::ReadTimedOut(retry) => {
                    if is_cdp_version_response(&retry) {
                        DebugPortProbe::Cdp
                    } else {
                        DebugPortProbe::Occupied
                    }
                }
            }
        }
    }
}

fn looks_like_browser_process_cmd(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    let candidate = if trimmed.starts_with('"') {
        // Windows `tasklist /FO CSV /NH`: `"chrome.exe","1234",...`
        trimmed
            .split(',')
            .next()
            .map(|col| col.trim().trim_matches('"'))
            .unwrap_or_default()
    } else {
        // Unix `ps -p <pid> -o command=`: strip CLI flags first so arguments mentioning
        // "chrome" (e.g. `grep chrome`) cannot spoof a browser process.
        let before_flags = trimmed
            .split(" --")
            .next()
            .unwrap_or(trimmed)
            .split(" -")
            .next()
            .unwrap_or(trimmed)
            .trim();
        let lower_prefix = before_flags.to_ascii_lowercase();
        if lower_prefix.contains(".app/") || lower_prefix.contains(".exe") {
            before_flags
        } else {
            before_flags.split_whitespace().next().unwrap_or_default()
        }
    };
    let lower = candidate.to_ascii_lowercase();
    [
        "chrome",
        "chromium",
        "msedge",
        "microsoft edge",
        "microsoft-edge",
        "brave",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[cfg(any(windows, test))]
fn tasklist_csv_matches_browser_pid(stdout: &str, pid: u32) -> bool {
    let pid_str = pid.to_string();
    stdout.lines().any(|line| {
        let mut cols = line.split(',');
        let image = cols.next().unwrap_or_default();
        let row_pid = cols
            .next()
            .map(|col| col.trim().trim_matches('"'))
            .unwrap_or_default();
        row_pid == pid_str && looks_like_browser_process_cmd(image)
    })
}

fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && looks_like_browser_process_cmd(&String::from_utf8_lossy(&output.stdout))
            })
    }
    #[cfg(windows)]
    {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && tasklist_csv_matches_browser_pid(&String::from_utf8_lossy(&output.stdout), pid)
            })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

fn terminate_process(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

fn is_cdp_port_active(port: u16) -> bool {
    probe_debug_port(port) == DebugPortProbe::Cdp
}

fn should_connect_to_existing_browser(probe: DebugPortProbe) -> bool {
    probe == DebugPortProbe::Cdp
}

/// 候选调试端口：已记录的活跃端口优先，其后是默认端口及其备用端口。
fn candidate_debug_ports(active_port: Option<u16>) -> Vec<u16> {
    let mut ports = Vec::new();
    if let Some(port) = active_port {
        ports.push(port);
    }
    for offset in 0..=FALLBACK_RPA_DEBUG_PORT_COUNT {
        let port = DEFAULT_RPA_DEBUG_PORT.saturating_add(offset);
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    ports
}

fn cdp_connection_requires_stealth_injection() -> bool {
    true
}

fn managed_browser_can_be_reused(
    record: &ManagedBrowserRecord,
    config: &BrowserConfig,
    port: u16,
    cdp_port_active: bool,
) -> bool {
    // 端口必须一并比对：记录只保存最近一次由本应用管理的浏览器，若它已退出而
    // 同一端口上换成了用户自己开的 Chrome，只比对 user_data_dir 会误判为可复用。
    cdp_port_active && record.port == port && record.user_data_dir == config.user_data_dir
}

fn managed_browser_record_path() -> Result<PathBuf> {
    let app_handle = app_handle().ok_or_else(|| anyhow!("应用句柄尚未初始化"))?;
    Ok(app_handle.path().app_data_dir()?.join("rpa-browser.json"))
}

fn load_managed_browser_record() -> Option<ManagedBrowserRecord> {
    let path = managed_browser_record_path().ok()?;
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn save_managed_browser_record(record: &ManagedBrowserRecord) -> Result<()> {
    let path = managed_browser_record_path()?;
    let content = serde_json::to_vec(record)?;
    fs::write(path, content)?;
    Ok(())
}

fn remove_managed_browser_record_at(path: &std::path::Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {}
    }
}

fn remove_managed_browser_record() {
    if let Ok(path) = managed_browser_record_path() {
        remove_managed_browser_record_at(&path);
    }
}

fn browser_executable(config: &BrowserConfig) -> Result<PathBuf> {
    if let Some(path) = config
        .chrome_exe_path
        .as_ref()
        .filter(|path| !path.trim().is_empty())
    {
        return Ok(PathBuf::from(path));
    }
    detect_browser_path()
        .map(|(_, path)| path)
        .ok_or_else(|| anyhow!("未找到可用的 Chrome 或 Edge"))
}

fn connect_to_browser(port: u16) -> Result<ChromiumPage> {
    let endpoint = format!("127.0.0.1:{port}");
    let browser = ChromiumPage::connect(&endpoint)?;
    // ChromiumPage::connect() 不会像 ChromiumPage::new() 一样自动注入。
    // 必须在任何 BOSS 页面导航前注册新文档脚本，避免首个页面加载暴露自动化特征。
    if cdp_connection_requires_stealth_injection() {
        stealth_inject(browser.tab())?;
    }
    if is_browser_session_usable(&browser) {
        Ok(browser)
    } else {
        Err(anyhow!("浏览器调试端口 {port} 的会话不可用"))
    }
}

/// Establish a connection for one task without touching the tab selected by
/// `ChromiumPage::connect`. The caller immediately creates its own tab below.
fn connect_task_browser(port: u16) -> Result<ChromiumPage> {
    let endpoint = format!("127.0.0.1:{port}");
    let browser = ChromiumPage::connect(&endpoint)?;
    if is_browser_session_usable(&browser) {
        Ok(browser)
    } else {
        Err(anyhow!("浏览器调试端口 {port} 的任务连接不可用"))
    }
}

fn managed_browser_args(config: &BrowserConfig, port: u16) -> Vec<String> {
    vec![
        format!("--remote-debugging-port={port}"),
        format!("--user-data-dir={}", config.user_data_dir),
        "--window-size=1920,1080".to_string(),
        "--start-minimized".to_string(),
        "--disable-background-timer-throttling".to_string(),
        "--disable-backgrounding-occluded-windows".to_string(),
        "--disable-renderer-backgrounding".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-suggestions-ui".to_string(),
        "--no-first-run".to_string(),
        "--disable-infobars".to_string(),
        "--disable-popup-blocking".to_string(),
        "--hide-crash-restore-bubble".to_string(),
        "--disable-features=PrivacySandboxSettings4".to_string(),
        "--disable-blink-features=AutomationControlled".to_string(),
        "--no-sandbox".to_string(),
    ]
}

/// 在后台轻线程回收已拉起 Chrome 的退出状态，避免 Unix 下 `Child` 被丢弃产生 `<defunct>` 僵尸进程。
fn reap_child_in_background(mut child: Child) {
    let pid = child.id();
    let _ = std::thread::Builder::new()
        .name(format!("browser-reaper-{pid}"))
        .spawn(move || {
            let _ = child.wait();
        });
}

fn launch_managed_browser(config: &BrowserConfig, port: u16) -> Result<ChromiumPage> {
    fs::create_dir_all(&config.user_data_dir)?;
    let executable = browser_executable(config)?;
    let mut child = Command::new(executable)
        .args(managed_browser_args(config, port))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    let mut child_exited = false;
    for _ in 0..BROWSER_START_ATTEMPTS * 20 {
        if is_cdp_port_active(port) {
            if let Ok(browser) = connect_to_browser(port) {
                if let Err(err) = save_managed_browser_record(&ManagedBrowserRecord {
                    pid: child.id(),
                    port,
                    user_data_dir: config.user_data_dir.clone(),
                }) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
                reap_child_in_background(child);
                return Ok(browser);
            }
        }
        if child.try_wait()?.is_some() {
            child_exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    if !child_exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    Err(anyhow!("Chrome 启动后未能建立 CDP 连接"))
}

fn create_browser(config: &BrowserConfig) -> Result<ChromiumPage> {
    // 候选端口列表：优先检查已记录的活跃端口、默认固定端口(9876)及附近备用端口
    let active_port = ACTIVE_DEBUG_PORT.read().ok().and_then(|guard| *guard);
    let candidate_ports = candidate_debug_ports(active_port);
    let managed_record = load_managed_browser_record();

    // 第一个可直接用于启动浏览器的空闲端口。
    let mut launch_port = None;
    // 已被占用且不可复用的端口，仅在全部候选端口都不可用时用于组装错误信息。
    let mut unavailable_ports = Vec::new();

    for &port in &candidate_ports {
        let probe = probe_debug_port(port);

        // 1. 端口上存在真实 CDP 时必须只连接已有 Chrome，不能用 ChromiumPage::new()
        // 再次 launch 会删除同一 user-data-dir 的 Singleton 锁并启动第二个 Chrome，
        // 导致 macOS 上出现“打开您的个人资料时出了点问题”。即使窗口被用户关闭，
        // 只要 CDP 进程仍在，ChromiumPage::connect 会复用它并按需新建标签页。
        if should_connect_to_existing_browser(probe) {
            let record_matches = managed_record
                .as_ref()
                .map(|record| managed_browser_can_be_reused(record, config, port, true))
                .unwrap_or(port == DEFAULT_RPA_DEBUG_PORT);
            if !record_matches {
                // 非当前 profile 的浏览器：既不接管也不共用端口，换端口自建即可，
                // 不同的 user-data-dir 之间没有 Singleton 锁冲突。
                unavailable_ports.push(port);
                continue;
            }
            match connect_to_browser(port) {
                Ok(browser) => {
                    if let Ok(mut guard) = ACTIVE_DEBUG_PORT.write() {
                        *guard = Some(port);
                    }
                    if managed_record.is_none() {
                        let _ = save_managed_browser_record(&ManagedBrowserRecord {
                            pid: 0,
                            port,
                            user_data_dir: config.user_data_dir.clone(),
                        });
                    }
                    return Ok(browser);
                }
                Err(error) => return Err(anyhow!("检测到浏览器调试端口 {port}，但无法连接：{error}。已拒绝启动第二个浏览器以保护个人资料")),
            }
        }

        // 2. 被 ddns-go 等非 CDP 进程占用的端口既不能连接也不能用于启动，
        // 顺延到下一个候选端口。
        if probe == DebugPortProbe::Occupied {
            unavailable_ports.push(port);
            continue;
        }

        if launch_port.is_none() {
            launch_port = Some(port);
        }
    }

    // 3. 在拉起新 Chrome 之前，先确认同 user_data_dir 的托管进程是否仍然存活。
    // 若仍存活，说明调试端口可能短暂未就绪，等待并重探原端口而不是重复拉起第二个 Chrome。
    if let Some(record) = managed_record
        .as_ref()
        .filter(|record| record.user_data_dir == config.user_data_dir && is_process_alive(record.pid))
    {
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(500));
            if is_cdp_port_active(record.port) {
                let browser = connect_to_browser(record.port)?;
                if let Ok(mut guard) = ACTIVE_DEBUG_PORT.write() {
                    *guard = Some(record.port);
                }
                return Ok(browser);
            }
            if !is_process_alive(record.pid) {
                break;
            }
        }
        if is_process_alive(record.pid) {
            return Err(anyhow!(
                "检测到已有托管浏览器进程（PID {}，端口 {}）正在使用当前用户数据目录，但调试端口暂未响应；已拒绝启动第二个浏览器以保护个人资料",
                record.pid,
                record.port
            ));
        }
    }

    // 4. 没有可复用的 CDP 实例时，由应用直接启动并记录 PID。不能交给
    // rust_drission::ChromiumPage::new()，它会删除 profile 锁文件。
    let target_port = launch_port.ok_or_else(|| {
        anyhow!(
            "浏览器调试端口 {} 均已被其它程序占用（ddns-go 等工具默认监听 {DEFAULT_RPA_DEBUG_PORT}），请修改对方监听端口后重试",
            format_port_list(&unavailable_ports)
        )
    })?;
    let browser = launch_managed_browser(config, target_port)?;
    if let Ok(mut guard) = ACTIVE_DEBUG_PORT.write() {
        *guard = Some(target_port);
    }
    Ok(browser)
}

fn format_port_list(ports: &[u16]) -> String {
    ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join("、")
}

#[cfg(test)]
fn allocate_browser_debug_port() -> Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| anyhow!("无法分配浏览器调试端口：{error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| anyhow!("无法读取浏览器调试端口：{error}"))?
        .port();
    drop(listener);
    Ok(port)
}

#[cfg(test)]
fn is_browser_start_retryable(error: &str) -> bool {
    error.contains("Chrome did not become ready within 5 seconds after launch")
}

fn is_browser_session_usable(browser: &ChromiumPage) -> bool {
    browser.url().is_ok()
}

pub async fn with_browser<T, F>(f: F) -> Result<T>
where
    F: for<'a> FnOnce(&'a ChromiumPage) -> Pin<Box<dyn Future<Output = Result<T>> + 'a>>,
{
    let config = load_browser_config()?;
    init_browser_session(&config)?;

    let browser = take_browser_session()?;

    let result = f(&browser).await;
    restore_browser_session(browser, result.as_ref().err())?;

    result
}

/// Run one RPA task on an independent CDP connection and an independently
/// owned main tab.
///
/// Calls may run concurrently. Chrome/profile startup is serialized, but the
/// lock is released before the task begins. Cleanup closes only tabs registered
/// to this lease; it never closes Chrome or tabs belonging to another task.
pub async fn with_task_browser<T, F>(op: F) -> Result<T>
where
    F: for<'a> FnOnce(&'a ChromiumPage, &'a Page) -> Pin<Box<dyn Future<Output = Result<T>> + 'a>>,
{
    let config = load_browser_config()?;
    let start_guard = MANAGED_BROWSER_START_LOCK
        .lock()
        .map_err(|e| anyhow!("获取浏览器启动锁失败: {}", e))?;
    let port = ensure_managed_browser_for_task(&config)?;
    // Count the task while still holding the lifecycle lock. This closes the
    // gap in which an explicit browser-close request could otherwise arrive
    // after startup but before the lease became visible.
    ACTIVE_TASK_BROWSER_LEASES.fetch_add(1, Ordering::AcqRel);
    drop(start_guard);

    let browser = match connect_task_browser(port) {
        Ok(browser) => browser,
        Err(error) => {
            ACTIVE_TASK_BROWSER_LEASES.fetch_sub(1, Ordering::AcqRel);
            invalidate_browser_session_if_disconnected(&error);
            return Err(error);
        }
    };
    let main_tab = match new_stealth_tab(&browser) {
        Ok(tab) => tab,
        Err(error) => {
            ACTIVE_TASK_BROWSER_LEASES.fetch_sub(1, Ordering::AcqRel);
            invalidate_browser_session_if_disconnected(&error);
            return Err(error);
        }
    };
    let mut owned_tabs = TaskOwnedTabs::default();
    owned_tabs.register(main_tab.clone());

    let lease = TaskBrowserLease {
        browser,
        main_tab,
        owned_tabs: Mutex::new(owned_tabs),
        counted_active: true,
    };
    let result = op(lease.browser(), lease.tab()).await;
    if let Err(ref err) = result {
        invalidate_browser_session_if_disconnected(err);
    }
    // Closing a tab after its renderer/browser has already exited is benign
    // for task cleanup. Never turn an otherwise successful RPA task into a
    // failure solely because best-effort teardown could not close a dead tab.
    let _ = lease.close_owned_tabs();

    result
}

fn ensure_managed_browser_for_task(config: &BrowserConfig) -> Result<u16> {
    // The legacy session owns no task connection. It remains as the process
    // health anchor for environment/login APIs and also serializes launch with
    // callers that have not migrated to task leases yet.
    init_browser_session(config)?;

    let port = ACTIVE_DEBUG_PORT
        .read()
        .map_err(|e| anyhow!("获取浏览器调试端口读锁失败: {}", e))?
        .filter(|&port| port > 0)
        .ok_or_else(|| anyhow!("浏览器已初始化但调试端口未知"))?;
    if !is_cdp_port_active(port) {
        return Err(anyhow!("浏览器调试端口 {port} 不可用"));
    }
    Ok(port)
}

fn close_task_owned_tabs(tabs: Vec<Page>) -> Result<()> {
    close_owned_items(tabs, |tab| close_task_target(&tab))
}

/// Close every owned resource even when one close fails. Returning the first
/// error preserves useful diagnostics without leaking the remaining tabs.
fn close_owned_items<T, F>(items: Vec<T>, mut close: F) -> Result<()>
where
    F: FnMut(T) -> Result<()>,
{
    let mut first_error = None;
    for item in items {
        if let Err(error) = close(item) {
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn take_browser_session() -> Result<ChromiumPage> {
    let mut session = BROWSER_SESSION
        .write()
        .map_err(|e| anyhow!("获取浏览器会话写锁失败: {}", e))?;

    match std::mem::replace(
        &mut *session,
        BrowserSession::InUse {
            close_requested: false,
        },
    ) {
        BrowserSession::Ready(browser) => Ok(browser),
        BrowserSession::Empty => {
            *session = BrowserSession::Empty;
            Err(anyhow!("浏览器尚未初始化"))
        }
        BrowserSession::InUse { close_requested } => {
            *session = BrowserSession::InUse { close_requested };
            Err(anyhow!("浏览器正在使用中"))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserShutdownOutcome {
    /// 调试端口与受管进程均已确认退出（或原本未运行），可安全清理元数据。
    Stopped,
    /// 尝试优雅关闭与强杀后端口或进程仍存活，必须保留元数据以防同 `user_data_dir` 重复拉起。
    StillRunning {
        port_active: bool,
        process_alive: bool,
    },
}

fn shutdown_managed_browser_with<FClose, FPort, FAlive, FKill, FSleep>(
    active_port: Option<u16>,
    managed_record: Option<&ManagedBrowserRecord>,
    mut send_browser_close: FClose,
    mut is_port_active: FPort,
    mut is_pid_alive: FAlive,
    mut kill_pid: FKill,
    mut sleep: FSleep,
) -> BrowserShutdownOutcome
where
    FClose: FnMut(u16) -> Result<()>,
    FPort: FnMut(u16) -> bool,
    FAlive: FnMut(u32) -> bool,
    FKill: FnMut(u32),
    FSleep: FnMut(Duration),
{
    let managed_pid = managed_record.map(|record| record.pid).filter(|&pid| pid > 0);
    let mut process_alive = managed_pid.is_some_and(&mut is_pid_alive);
    let target_port = active_port.filter(|&port| port > 0).or_else(|| {
        managed_record
            .filter(|record| record.port > 0 && record.pid > 0 && process_alive)
            .map(|record| record.port)
    });

    if let Some(port) = target_port {
        let _ = send_browser_close(port);
    }

    let mut port_active = target_port.is_some_and(&mut is_port_active);
    if process_alive {
        process_alive = managed_pid.is_some_and(&mut is_pid_alive);
    }

    for _ in 0..GRACEFUL_SHUTDOWN_MAX_POLLS {
        if !port_active && !process_alive {
            return BrowserShutdownOutcome::Stopped;
        }
        sleep(SHUTDOWN_POLL_INTERVAL);
        if port_active {
            port_active = target_port.is_some_and(&mut is_port_active);
        }
        if process_alive {
            process_alive = managed_pid.is_some_and(&mut is_pid_alive);
        }
    }

    if process_alive {
        if let Some(pid) = managed_pid {
            kill_pid(pid);
            for _ in 0..FORCE_SHUTDOWN_MAX_POLLS {
                sleep(SHUTDOWN_POLL_INTERVAL);
                process_alive = is_pid_alive(pid);
                if port_active {
                    port_active = target_port.is_some_and(&mut is_port_active);
                }
                if !process_alive && !port_active {
                    return BrowserShutdownOutcome::Stopped;
                }
            }
        }
    }

    if !port_active && !process_alive {
        BrowserShutdownOutcome::Stopped
    } else {
        BrowserShutdownOutcome::StillRunning {
            port_active,
            process_alive,
        }
    }
}

/// 统一的受管浏览器关闭流程：
/// 1. 通过 CDP `Browser.close` 请求优雅退出（`ChromiumPage::connect` 模式下 `ChromiumPage::close_browser` 实为空操作）；
/// 2. 轮询等待端口关闭与托管进程退出，最多 500ms；
/// 3. 若托管进程（`pid > 0`）仍存活，则调用 `terminate_process` 强杀并再次确认退出。
fn shutdown_managed_browser(
    active_port: Option<u16>,
    managed_record: Option<&ManagedBrowserRecord>,
) -> BrowserShutdownOutcome {
    shutdown_managed_browser_with(
        active_port,
        managed_record,
        |port| {
            let client = connect_browser_cdp(port)?;
            let _ = client.send("Browser.close", None);
            Ok(())
        },
        is_cdp_port_active,
        is_process_alive,
        terminate_process,
        std::thread::sleep,
    )
}

fn finalize_managed_browser_shutdown(
    active_port: Option<u16>,
    managed_record: Option<&ManagedBrowserRecord>,
    context: &str,
) -> BrowserShutdownOutcome {
    let outcome = shutdown_managed_browser(active_port, managed_record);
    match outcome {
        BrowserShutdownOutcome::Stopped => {
            if let Ok(mut guard) = ACTIVE_DEBUG_PORT.write() {
                *guard = None;
            }
            remove_managed_browser_record();
        }
        BrowserShutdownOutcome::StillRunning {
            port_active,
            process_alive,
        } => {
            let port_label = active_port
                .or_else(|| managed_record.map(|record| record.port))
                .map(|port| port.to_string())
                .unwrap_or_else(|| "未知".to_string());
            let pid_label = managed_record
                .map(|record| record.pid)
                .filter(|&pid| pid > 0)
                .map(|pid| pid.to_string())
                .unwrap_or_else(|| "未知".to_string());
            let _ = crate::logger::warning(format!(
                "{context}：受管浏览器未能确认退出（端口 {port_label} 存活={port_active}，PID {pid_label} 存活={process_alive}），已保留元数据以防重复拉起同一用户数据目录"
            ));
        }
    }
    outcome
}

fn restore_browser_session(browser: ChromiumPage, error: Option<&anyhow::Error>) -> Result<()> {
    let mut session = BROWSER_SESSION
        .write()
        .map_err(|e| anyhow!("获取浏览器会话写锁失败: {}", e))?;

    let close_requested = matches!(
        &*session,
        BrowserSession::InUse {
            close_requested: true
        }
    );
    let task_leases_active = ACTIVE_TASK_BROWSER_LEASES.load(Ordering::Acquire) > 0;
    let mut should_shutdown_now = false;
    *session = if !task_leases_active && close_requested {
        drop(browser);
        should_shutdown_now = true;
        BrowserSession::Empty
    } else if error.is_some_and(|err| !reuse_browser_session_after_error(err)) {
        // Discard the broken CDP connection, but do not terminate the managed
        // Chrome process: another task may be between connection setup and
        // lease publication. The next initialization can reconnect by port.
        BrowserSession::Empty
    } else {
        BrowserSession::Ready(browser)
    };
    drop(session);

    if should_shutdown_now {
        let _lifecycle_guard = MANAGED_BROWSER_START_LOCK
            .lock()
            .map_err(|e| anyhow!("获取浏览器生命周期锁失败: {}", e))?;
        let still_idle = ACTIVE_TASK_BROWSER_LEASES.load(Ordering::Acquire) == 0
            && BROWSER_SESSION
                .read()
                .map(|guard| matches!(&*guard, BrowserSession::Empty))
                .unwrap_or(false);
        if still_idle {
            let active_port = ACTIVE_DEBUG_PORT.read().ok().and_then(|guard| *guard);
            let managed_record = load_managed_browser_record();
            let _ = finalize_managed_browser_shutdown(
                active_port,
                managed_record.as_ref(),
                "回收浏览器会话",
            );
        }
    }

    Ok(())
}

pub fn active_browser_leases() -> usize {
    ACTIVE_TASK_BROWSER_LEASES.load(Ordering::Acquire)
}

pub fn close_browser_session() -> Result<()> {
    let _lifecycle_guard = MANAGED_BROWSER_START_LOCK
        .lock()
        .map_err(|e| anyhow!("获取浏览器生命周期锁失败: {}", e))?;
    if ACTIVE_TASK_BROWSER_LEASES.load(Ordering::Acquire) > 0 {
        return Err(anyhow!("仍有自动化任务正在使用浏览器，暂不能关闭"));
    }
    let mut session = BROWSER_SESSION
        .write()
        .map_err(|e| anyhow!("获取浏览器会话写锁失败: {}", e))?;

    let mut should_shutdown_now = false;
    match std::mem::replace(&mut *session, BrowserSession::Empty) {
        BrowserSession::Ready(browser) => {
            drop(browser);
            should_shutdown_now = true;
        }
        BrowserSession::InUse { .. } => {
            *session = BrowserSession::InUse {
                close_requested: true,
            };
        }
        BrowserSession::Empty => {
            // 即使锚点会话已因断连或重启清空，只要仍有活跃端口或托管记录也要实际关闭 Chrome。
            should_shutdown_now = true;
        }
    }
    drop(session);

    if should_shutdown_now {
        let active_port = ACTIVE_DEBUG_PORT.read().ok().and_then(|guard| *guard);
        let managed_record = load_managed_browser_record();
        if let BrowserShutdownOutcome::StillRunning {
            port_active,
            process_alive,
        } = finalize_managed_browser_shutdown(
            active_port,
            managed_record.as_ref(),
            "关闭浏览器",
        ) {
            return Err(anyhow!(
                "托管浏览器未能确认退出（端口存活={port_active}，进程存活={process_alive}），已保留元数据，请稍后重试或手动关闭"
            ));
        }
    }

    Ok(())
}

/// 应用退出时的强制浏览器清理：
/// 1. 释放当前锚点连接，并通过统一的 `shutdown_managed_browser` 优雅关闭或强杀受管 Chrome；
/// 2. 仅在确认端口与进程退出后清理端口状态与 `rpa-browser.json`，避免遗留孤儿进程或破坏备用端口元数据。
pub fn force_close_browser_session() -> Result<()> {
    let active_port = ACTIVE_DEBUG_PORT.read().ok().and_then(|guard| *guard);
    let managed_record = load_managed_browser_record();

    if let Ok(mut session) = BROWSER_SESSION.try_write() {
        match std::mem::replace(&mut *session, BrowserSession::Empty) {
            BrowserSession::Ready(browser) => {
                drop(browser);
            }
            BrowserSession::InUse { .. } => {
                *session = BrowserSession::InUse {
                    close_requested: true,
                };
            }
            BrowserSession::Empty => {}
        }
    }

    let _ = finalize_managed_browser_shutdown(
        active_port,
        managed_record.as_ref(),
        "强制关闭浏览器",
    );

    Ok(())
}

fn create_background_target(client: &CdpClient, url: &str) -> Result<String> {
    client
        .send("Target.createTarget", Some(background_target_params(url)))?
        .get("targetId")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("后台标签页创建成功，但 CDP 未返回 targetId"))
}

fn background_target_url(token: &str) -> String {
    format!("about:blank#offer-flow-{token}")
}

fn background_target_params(url: &str) -> serde_json::Value {
    serde_json::json!({
        "url": url,
        "background": true
    })
}

fn attach_background_target(browser: &ChromiumPage, url: &str, target_id: &str) -> Result<Page> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match browser
            .browser()
            .get_tab("offer-flow-background", None, Some(url), Some("page"))
        {
            Ok(Some(tab)) => {
                // Verify the attached session, not just the URL filter in rust_drission.
                let info = tab.run_cdp("Target.getTargetInfo", None)?;
                if info.pointer("/targetInfo/targetId").and_then(serde_json::Value::as_str)
                    != Some(target_id)
                {
                    return Err(anyhow!("后台标签页会话与创建的 targetId 不一致"));
                }
                return Ok(tab);
            }
            Ok(None) if Instant::now() < deadline => {}
            Ok(None) => return Err(anyhow!("无法附加到后台标签页 {url}")),
            Err(error) if Instant::now() < deadline => {
                let _ = error;
            }
            Err(error) => return Err(error.into()),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn close_target(client: &CdpClient, target_id: &str) -> Result<()> {
    let response = client.send(
        "Target.closeTarget",
        Some(serde_json::json!({ "targetId": target_id })),
    )?;
    if response.get("success").and_then(serde_json::Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(anyhow!("Chrome 未确认关闭后台标签页 {target_id}"))
    }
}

pub(crate) fn close_managed_target(target_id: &str) -> Result<()> {
    let port = ACTIVE_DEBUG_PORT
        .read()
        .map_err(|e| anyhow!("获取浏览器调试端口读锁失败: {}", e))?
        .ok_or_else(|| anyhow!("浏览器调试端口未知，无法回收后台标签页"))?;
    close_target(&connect_browser_cdp(port)?, target_id)
}

fn close_target_with_fallback(
    target_id: &str,
    primary: impl FnOnce() -> Result<()>,
    fallback: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    match primary() {
        Ok(()) => Ok(()),
        Err(_) => fallback(target_id),
    }
}

pub(crate) fn close_task_target(page: &Page) -> Result<()> {
    let target_id = page.tab_id().to_owned();
    close_target_with_fallback(
        &target_id,
        || page.close().map_err(anyhow::Error::from),
        close_managed_target,
    )
}

/// 创建一个不会被激活的业务标签，并在首个文档加载前注册反检测脚本。
///
/// `rust_drission::new_tab()` 没有传入 CDP 的 `background` 参数，Chrome 会
/// 选中每个新岗位标签，自动招呼时便反复把浏览器抢到前台。这里先通过
/// browser-level CDP 创建后台 target，再附加到这个精确的 target。
pub fn new_stealth_tab(browser: &ChromiumPage) -> Result<Page> {
    let port = ACTIVE_DEBUG_PORT
        .read()
        .map_err(|e| anyhow!("获取浏览器调试端口读锁失败: {}", e))?
        .ok_or_else(|| anyhow!("浏览器调试端口未知，无法创建后台标签页"))?;
    let client = connect_browser_cdp(port)?;
    let target_url = background_target_url(&Uuid::new_v4().simple().to_string());
    let target_id = create_background_target(&client, &target_url)?;
    let tab = match attach_background_target(browser, &target_url, &target_id) {
        Ok(tab) => tab,
        Err(error) => {
            let _ = close_target(&client, &target_id);
            return Err(error);
        }
    };
    if let Err(error) = stealth_inject(&tab) {
        let _ = close_target(&client, &target_id);
        return Err(error.into());
    }
    Ok(tab)
}

/// RAII 标签页守卫：离开作用域时自动通过 `close_task_target` 关闭标签页，
/// 除非调用方显式调用 [`Self::retain`]（例如保留安全验证页面供人工处理）。
pub struct ScopedTab {
    page: Option<Page>,
    retained: bool,
}

impl ScopedTab {
    pub fn new(page: Page) -> Self {
        Self {
            page: Some(page),
            retained: false,
        }
    }

    pub fn page(&self) -> &Page {
        self.page
            .as_ref()
            .expect("ScopedTab page is always present before drop")
    }

    pub fn retain(&mut self) {
        self.retained = true;
        if let Some(ref page) = self.page {
            let _ = retain_task_tab(page);
        }
    }
}

impl Drop for ScopedTab {
    fn drop(&mut self) {
        if !self.retained {
            if let Some(page) = self.page.take() {
                let _ = close_task_target(&page);
            }
        }
    }
}

/// 带有限次重试的页面导航，缓解瞬时网络抖动或渲染器短时未响应。
/// 遇到浏览器断连或任务已请求停止时立即退出，不盲目重试。
pub fn navigate_with_retry(page: &Page, url: &str, attempts: usize) -> Result<()> {
    retry_navigation(
        attempts,
        || page.get(url).map(|_| ()).map_err(anyhow::Error::from),
        crate::rpa::run_flow::is_job_task_stop_requested,
        |delay| std::thread::sleep(delay),
    )
}

fn retry_navigation<Op, Stop, Sleep>(
    attempts: usize,
    mut op: Op,
    stop_requested: Stop,
    mut sleep: Sleep,
) -> Result<()>
where
    Op: FnMut() -> Result<()>,
    Stop: Fn() -> bool,
    Sleep: FnMut(Duration),
{
    let total = attempts.max(1);
    for attempt in 1..=total {
        match op() {
            Ok(()) => return Ok(()),
            Err(err) => {
                if attempt >= total || is_browser_disconnected_error(&err) || stop_requested() {
                    return Err(err);
                }
                let backoff_secs = (attempt as u64).min(2);
                sleep(Duration::from_secs(backoff_secs));
                if stop_requested() {
                    return Err(err);
                }
            }
        }
    }
    unreachable!("total is at least 1")
}

// 开启一个独立标签页执行 op 后关闭（即使其他调用方正持有 with_browser 锚点，也直接经由活跃 CDP 端口连接）
pub async fn with_new_tab<T, F>(op: F) -> Result<T>
where
    F: for<'a> FnOnce(&'a Page) -> Pin<Box<dyn Future<Output = Result<T>> + 'a>>,
{
    with_task_browser(|_, tab| op(tab)).await
}

fn invalidate_browser_session_if_disconnected(error: &anyhow::Error) {
    if !is_browser_disconnected_error(error) {
        return;
    }
    if let Ok(mut session) = BROWSER_SESSION.write() {
        if matches!(&*session, BrowserSession::Ready(_)) {
            *session = BrowserSession::Empty;
        }
    }
}

fn reuse_browser_session_after_error(error: &anyhow::Error) -> bool {
    !is_browser_disconnected_error(error)
}

pub fn is_browser_disconnected_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        if matches!(
            cause.downcast_ref::<rust_drission::cdp::CdpError>(),
            Some(rust_drission::cdp::CdpError::Send(_)
                | rust_drission::cdp::CdpError::Recv(_)
                | rust_drission::cdp::CdpError::Connect(_))
        ) {
            return true;
        }
        let message = cause.to_string().to_ascii_lowercase();
        [
            "connection closed",
            "closed connection",
            "connection reset",
            "broken pipe",
            "os error 10053",
            "os error 10054",
            "session with given id not found",
            "code=-32001",
        ]
        .iter()
        .any(|pattern| message.contains(pattern))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_target_close_skips_fallback_after_primary_success() {
        let mut fallback_calls = 0;

        close_target_with_fallback(
            "target-1",
            || Ok(()),
            |_| {
                fallback_calls += 1;
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(fallback_calls, 0);
    }

    #[test]
    fn task_target_close_falls_back_once_with_the_exact_target_id() {
        let mut fallback_ids = Vec::new();

        close_target_with_fallback(
            "target-42",
            || Err(anyhow!("task connection closed")),
            |target_id| {
                fallback_ids.push(target_id.to_string());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(fallback_ids, vec!["target-42"]);
    }

    #[test]
    fn transport_errors_discard_browser_session_even_when_wrapped() {
        for message in [
            "你的主机中的软件中止了一个已建立的连接。 (os error 10053)",
            "远程主机强迫关闭了一个现有的连接。 (os error 10054)",
            "Connection reset without closing handshake",
        ] {
            let error = anyhow::Error::new(rust_drission::cdp::CdpError::Send(message.into()))
                .context("打开沟通页面失败");
            assert!(!reuse_browser_session_after_error(&error), "{error:#}");
        }
    }

    #[test]
    fn disconnected_connection_errors_discard_browser_session() {
        let error = anyhow!("Connection closed");

        assert!(!reuse_browser_session_after_error(&error));
    }

    #[test]
    fn closed_connection_errors_discard_browser_session() {
        let error = anyhow!("Trying to work with closed connection");

        assert!(!reuse_browser_session_after_error(&error));
    }

    #[test]
    fn stale_cdp_session_errors_discard_browser_session() {
        let error = anyhow!(
            "CDP error: id=Some(11), code=-32001, message=Session with given id not found."
        );

        assert!(!reuse_browser_session_after_error(&error));
    }

    #[test]
    fn normal_operation_errors_keep_browser_session() {
        let error = anyhow!("登录失败");

        assert!(reuse_browser_session_after_error(&error));
    }

    #[test]
    fn allocates_a_nonzero_local_debug_port() {
        let port = allocate_browser_debug_port().expect("allocate browser debug port");

        assert_ne!(port, 0);
        let _listener = TcpListener::bind(("127.0.0.1", port))
            .expect("allocated browser debug port should be available");
    }

    #[test]
    fn retries_only_browser_readiness_timeout() {
        assert!(is_browser_start_retryable(
            "HTTP request failed: Chrome did not become ready within 5 seconds after launch"
        ));
        assert!(!is_browser_start_retryable(
            "Failed to launch Chrome: No such file or directory"
        ));
    }

    #[test]
    fn active_cdp_port_uses_connection_instead_of_launching_a_second_browser() {
        assert!(should_connect_to_existing_browser(DebugPortProbe::Cdp));
        assert!(!should_connect_to_existing_browser(DebugPortProbe::Free));
        assert!(!should_connect_to_existing_browser(
            DebugPortProbe::Occupied
        ));
    }

    #[test]
    fn live_managed_browser_is_reused_even_when_no_page_is_open() {
        let config = BrowserConfig {
            user_data_dir: "/tmp/offer-flow-profile".to_string(),
            chrome_exe_path: None,
            max_parallel_tasks: 2,
        };
        let record = ManagedBrowserRecord {
            pid: 123,
            port: DEFAULT_RPA_DEBUG_PORT,
            user_data_dir: config.user_data_dir.clone(),
        };

        assert!(managed_browser_can_be_reused(
            &record,
            &config,
            DEFAULT_RPA_DEBUG_PORT,
            true
        ));
        assert!(!managed_browser_can_be_reused(
            &record,
            &config,
            DEFAULT_RPA_DEBUG_PORT,
            false
        ));
    }

    #[test]
    fn managed_browser_record_is_not_reused_on_a_different_port() {
        let config = BrowserConfig {
            user_data_dir: "/tmp/offer-flow-profile".to_string(),
            chrome_exe_path: None,
            max_parallel_tasks: 2,
        };
        let record = ManagedBrowserRecord {
            pid: 123,
            port: DEFAULT_RPA_DEBUG_PORT,
            user_data_dir: config.user_data_dir.clone(),
        };

        assert!(!managed_browser_can_be_reused(
            &record,
            &config,
            DEFAULT_RPA_DEBUG_PORT + 1,
            true
        ));
    }

    #[test]
    fn chrome_version_response_is_recognized_as_cdp() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=UTF-8\r\nContent-Length: 123\r\n\r\n{\"Browser\":\"Chrome/131.0.6778.86\",\"Protocol-Version\":\"1.3\",\"webSocketDebuggerUrl\":\"ws://127.0.0.1:9876/devtools/browser/abcd\"}";

        assert!(is_cdp_version_response(response));
        assert_eq!(
            parse_cdp_websocket_url(response).as_deref(),
            Some("ws://127.0.0.1:9876/devtools/browser/abcd")
        );
    }

    #[test]
    fn business_tabs_are_requested_without_foreground_activation() {
        let url = background_target_url("probe");
        let params = background_target_params(&url);

        assert_eq!(
            params.get("url").and_then(serde_json::Value::as_str),
            Some("about:blank#offer-flow-probe")
        );
        assert_eq!(
            params
                .get("background")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
    }

    #[test]
    fn background_tab_lookup_is_filtered_by_its_unique_url() {
        let source = include_str!("browser.rs");
        let start = source.find("fn attach_background_target").unwrap();
        let end = source[start..].find("fn close_target").unwrap() + start;
        let body = &source[start..end];

        assert!(body.contains("Some(url)"));
        assert!(!body.contains("get_tab(&target_id, None, None"));
    }

    #[test]
    fn managed_browser_starts_minimized_without_throttling_background_work() {
        let config = BrowserConfig {
            user_data_dir: "test-profile".to_string(),
            chrome_exe_path: None,
            max_parallel_tasks: 2,
        };
        let args = managed_browser_args(&config, DEFAULT_RPA_DEBUG_PORT);

        for required in [
            "--start-minimized",
            "--disable-background-timer-throttling",
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
    }

    #[test]
    fn ddns_go_style_responses_are_not_mistaken_for_cdp() {
        // ddns-go 在 9876 上跑的是自己的 Web 管理端，对 /json/version 只会
        // 给出跳转、404 或 HTML，任何一种都不能被当成可接管的浏览器。
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: /login\r\nContent-Length: 0\r\n\r\n";
        let not_found = b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot found";
        let html = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<!DOCTYPE html><html><body>ddns-go</body></html>";

        assert!(!is_cdp_version_response(redirect));
        assert!(!is_cdp_version_response(not_found));
        assert!(!is_cdp_version_response(html));
    }

    #[test]
    fn malformed_responses_are_not_mistaken_for_cdp() {
        assert!(!is_cdp_version_response(b""));
        assert!(!is_cdp_version_response(b"HTTP/1.1 200 OK\r\n\r\n"));
        // 合法 JSON 但缺少 CDP 独有字段，同样不可接管。
        assert!(!is_cdp_version_response(
            b"HTTP/1.1 200 OK\r\n\r\n{\"status\":\"ok\"}"
        ));
    }

    #[test]
    fn a_port_serving_no_listener_is_free_for_launching() {
        let port = allocate_browser_debug_port().expect("allocate browser debug port");

        assert_eq!(probe_debug_port(port), DebugPortProbe::Free);
    }

    #[test]
    fn a_port_held_by_a_non_cdp_service_is_reported_as_occupied() {
        // 用一个只接受连接、不回应任何数据的监听端模拟被占用的端口。
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind stub service");
        let port = listener.local_addr().expect("stub service addr").port();

        assert_eq!(probe_debug_port(port), DebugPortProbe::Occupied);
    }

    #[test]
    fn candidate_ports_fall_back_past_the_default_port() {
        let ports = candidate_debug_ports(None);

        assert_eq!(ports.first(), Some(&DEFAULT_RPA_DEBUG_PORT));
        assert_eq!(ports.len(), FALLBACK_RPA_DEBUG_PORT_COUNT as usize + 1);
        assert!(ports.contains(&(DEFAULT_RPA_DEBUG_PORT + 1)));
    }

    #[test]
    fn candidate_ports_check_the_recorded_active_port_first_without_duplicates() {
        let ports = candidate_debug_ports(Some(DEFAULT_RPA_DEBUG_PORT + 2));

        assert_eq!(ports.first(), Some(&(DEFAULT_RPA_DEBUG_PORT + 2)));
        assert_eq!(
            ports
                .iter()
                .filter(|&&port| port == DEFAULT_RPA_DEBUG_PORT + 2)
                .count(),
            1
        );
    }

    #[test]
    fn cdp_connections_install_stealth_before_the_next_navigation() {
        assert!(cdp_connection_requires_stealth_injection());
    }

    #[test]
    fn task_owned_tabs_track_only_explicitly_registered_tabs() {
        let mut owned = TaskOwnedTabs::default();
        owned.register("task-main");
        owned.register("task-child");

        assert_eq!(owned.len(), 2);
        assert_eq!(owned.drain(), vec!["task-main", "task-child"]);
        assert_eq!(owned.len(), 0);
    }

    #[test]
    fn task_cleanup_attempts_every_owned_tab_and_reports_first_error() {
        let mut closed = Vec::new();
        let result = close_owned_items(vec![1, 2, 3], |tab_id| {
            closed.push(tab_id);
            if tab_id == 2 {
                Err(anyhow!("tab 2 close failed"))
            } else {
                Ok(())
            }
        });

        assert!(result.is_err());
        assert_eq!(result.unwrap_err().to_string(), "tab 2 close failed");
        assert_eq!(closed, vec![1, 2, 3]);
    }

    #[test]
    fn task_cleanup_with_no_owned_tabs_is_a_noop() {
        let mut close_called = false;
        let result = close_owned_items(Vec::<u8>::new(), |_| {
            close_called = true;
            Ok(())
        });

        assert!(result.is_ok());
        assert!(!close_called);
    }

    #[test]
    fn cleanup_preserves_verification_tabs_without_consuming_another_workers_marker() {
        let mut retained=std::collections::HashSet::from(["verification".to_owned(),"other-worker".to_owned()]);
        let close=tabs_to_close(vec!["finished","verification"],&mut retained,|tab|(*tab).to_owned());
        assert_eq!(close,vec!["finished"]);
        assert_eq!(retained,std::collections::HashSet::from(["other-worker".to_owned()]));
    }

    #[test]
    fn retained_tab_registry_caps_size_and_evicts_oldest() {
        let mut registry = RetainedTabRegistry::default();
        for idx in 0..(MAX_RETAINED_TASK_TABS + 5) {
            registry.insert(format!("tab-{idx}"));
        }
        assert_eq!(registry.ids.len(), MAX_RETAINED_TASK_TABS);
        assert!(!registry.ids.contains("tab-0"));
        assert!(!registry.ids.contains("tab-4"));
        assert!(registry.ids.contains("tab-5"));
        assert!(registry
            .ids
            .contains(&format!("tab-{}", MAX_RETAINED_TASK_TABS + 4)));
    }

    #[test]
    fn retry_navigation_retries_transient_errors_with_backoff_and_stops_on_disconnect() {
        let mut attempts = 0usize;
        let mut sleeps = Vec::new();
        retry_navigation(
            3,
            || {
                attempts += 1;
                if attempts < 3 {
                    Err(anyhow!("navigation timeout"))
                } else {
                    Ok(())
                }
            },
            || false,
            |delay| sleeps.push(delay),
        )
        .unwrap();
        assert_eq!(attempts, 3);
        assert_eq!(sleeps, vec![Duration::from_secs(1), Duration::from_secs(2)]);

        let mut disconnect_attempts = 0usize;
        let err = retry_navigation(
            3,
            || {
                disconnect_attempts += 1;
                Err(anyhow!("Connection closed"))
            },
            || false,
            |_| panic!("断连错误不应重试睡眠"),
        )
        .unwrap_err();
        assert_eq!(disconnect_attempts, 1);
        assert!(is_browser_disconnected_error(&err));

        let mut stop_attempts = 0usize;
        let err = retry_navigation(
            3,
            || {
                stop_attempts += 1;
                Err(anyhow!("temporary timeout"))
            },
            || true,
            |_| panic!("停止请求已发出时不应重试睡眠"),
        )
        .unwrap_err();
        assert_eq!(stop_attempts, 1);
        assert!(err.to_string().contains("temporary timeout"));
    }

    #[test]
    fn is_process_alive_rejects_zero_and_non_browser_reused_pids() {
        assert!(!is_process_alive(0));
        // Current test runner PID is not a browser process; PID reuse by another app must not block Chrome launch.
        assert!(!is_process_alive(std::process::id()));
    }

    #[test]
    fn looks_like_browser_process_cmd_matches_chromium_browsers_only() {
        for browser_cmd in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --remote-debugging-port=9876",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge --user-data-dir=/tmp/p",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser --no-first-run",
            "/usr/bin/google-chrome-stable --remote-debugging-port=9876",
            "/usr/bin/chromium-browser --no-sandbox",
            "/usr/bin/microsoft-edge --remote-debugging-port=9876",
            "/usr/bin/brave-browser --remote-debugging-port=9876",
            "\"chrome.exe\",\"4321\",\"Console\",\"1\",\"120,000 K\"",
            "\"msedge.exe\",\"4321\",\"Console\",\"1\",\"98,000 K\"",
            "\"chromium.exe\",\"4321\",\"Console\",\"1\",\"80,000 K\"",
            "\"brave.exe\",\"4321\",\"Console\",\"1\",\"110,000 K\"",
        ] {
            assert!(
                looks_like_browser_process_cmd(browser_cmd),
                "should match browser command: {browser_cmd}"
            );
        }

        for non_browser_cmd in [
            "",
            "   ",
            "/usr/sbin/syslogd",
            "/bin/zsh -c ls",
            "node /Users/dev/chrome-helper.js",
            "grep -i chrome /var/log/system.log",
            "cargo test -- browser::chrome",
            "\"notepad.exe\",\"4321\",\"Console\",\"1\",\"5,000 K\"",
            "\"svchost.exe\",\"4321\",\"Services\",\"0\",\"15,000 K\"",
            "INFO: No tasks are running which match the specified criteria.",
        ] {
            assert!(
                !looks_like_browser_process_cmd(non_browser_cmd),
                "should reject non-browser command: {non_browser_cmd}"
            );
        }
    }

    #[test]
    fn remove_managed_browser_record_at_deletes_file_and_ignores_missing() {
        let dir = tempfile::tempdir().unwrap();
        let record_path = dir.path().join("rpa-browser.json");
        fs::write(
            &record_path,
            serde_json::to_vec(&ManagedBrowserRecord {
                pid: 4242,
                port: DEFAULT_RPA_DEBUG_PORT,
                user_data_dir: "/tmp/profile".to_string(),
            })
            .unwrap(),
        )
        .unwrap();
        assert!(record_path.exists());

        remove_managed_browser_record_at(&record_path);
        assert!(!record_path.exists());

        // Second removal on missing file must be a clean no-op.
        remove_managed_browser_record_at(&record_path);
        assert!(!record_path.exists());
    }

    #[test]
    fn tasklist_csv_matcher_requires_exact_pid_and_browser_image() {
        let chrome_row = "\"chrome.exe\",\"4321\",\"Console\",\"1\",\"120,000 K\"\r\n";
        assert!(tasklist_csv_matches_browser_pid(chrome_row, 4321));
        assert!(!tasklist_csv_matches_browser_pid(chrome_row, 432));

        let edge_row = "\"msedge.exe\",\"9900\",\"Console\",\"1\",\"90,000 K\"\r\n";
        assert!(tasklist_csv_matches_browser_pid(edge_row, 9900));

        let reused_row = "\"notepad.exe\",\"4321\",\"Console\",\"1\",\"5,000 K\"\r\n";
        assert!(!tasklist_csv_matches_browser_pid(reused_row, 4321));
        assert!(!tasklist_csv_matches_browser_pid(
            "INFO: No tasks are running which match the specified criteria.",
            4321
        ));
    }

    #[test]
    fn shutdown_managed_browser_exits_gracefully_without_force_kill() {
        let record = ManagedBrowserRecord {
            pid: 4321,
            port: DEFAULT_RPA_DEBUG_PORT + 1,
            user_data_dir: "/tmp/profile".to_string(),
        };
        let mut closed_ports = Vec::new();
        let mut killed_pids = Vec::new();
        let mut port_checks = 0usize;
        let mut pid_checks = 0usize;
        let mut sleeps = 0usize;

        let outcome = shutdown_managed_browser_with(
            Some(record.port),
            Some(&record),
            |port| {
                closed_ports.push(port);
                Ok(())
            },
            |_| {
                port_checks += 1;
                port_checks < 2
            },
            |_| {
                pid_checks += 1;
                // 1st check before Browser.close, 2nd right after, 3rd after 1 sleep -> exits
                pid_checks < 3
            },
            |pid| killed_pids.push(pid),
            |_| sleeps += 1,
        );

        assert_eq!(outcome, BrowserShutdownOutcome::Stopped);
        assert_eq!(closed_ports, vec![DEFAULT_RPA_DEBUG_PORT + 1]);
        assert!(killed_pids.is_empty());
        assert_eq!(sleeps, 1);
    }

    #[test]
    fn shutdown_managed_browser_falls_back_to_terminate_after_500ms_and_recovers_from_empty_session() {
        let record = ManagedBrowserRecord {
            pid: 9876,
            port: DEFAULT_RPA_DEBUG_PORT + 2,
            user_data_dir: "/tmp/profile".to_string(),
        };
        let mut closed_ports = Vec::new();
        let mut killed_pids = Vec::new();
        let killed = std::cell::Cell::new(false);
        let mut sleeps = 0usize;

        // active_port = None simulates BrowserSession::Empty (e.g. after disconnect or restart)
        // on a fallback port: shutdown must still resolve record.port and stop the process.
        let outcome = shutdown_managed_browser_with(
            None,
            Some(&record),
            |port| {
                closed_ports.push(port);
                Ok(())
            },
            |_| !killed.get(),
            |_| !killed.get(),
            |pid| {
                killed_pids.push(pid);
                killed.set(true);
            },
            |_| sleeps += 1,
        );

        assert_eq!(outcome, BrowserShutdownOutcome::Stopped);
        assert_eq!(closed_ports, vec![DEFAULT_RPA_DEBUG_PORT + 2]);
        assert_eq!(killed_pids, vec![9876]);
        assert_eq!(sleeps, GRACEFUL_SHUTDOWN_MAX_POLLS + 1);
    }

    #[test]
    fn shutdown_managed_browser_reports_still_running_when_terminate_fails() {
        let record = ManagedBrowserRecord {
            pid: 5555,
            port: DEFAULT_RPA_DEBUG_PORT + 1,
            user_data_dir: "/tmp/profile".to_string(),
        };
        let mut killed_pids = Vec::new();

        let outcome = shutdown_managed_browser_with(
            Some(record.port),
            Some(&record),
            |_| Ok(()),
            |_| true,
            |_| true,
            |pid| killed_pids.push(pid),
            |_| {},
        );

        assert_eq!(
            outcome,
            BrowserShutdownOutcome::StillRunning {
                port_active: true,
                process_alive: true,
            }
        );
        assert_eq!(killed_pids, vec![5555]);
    }

    #[test]
    fn shutdown_managed_browser_does_not_touch_untracked_pid_zero_without_active_port() {
        let record = ManagedBrowserRecord {
            pid: 0,
            port: DEFAULT_RPA_DEBUG_PORT,
            user_data_dir: "/tmp/profile".to_string(),
        };
        let mut closed_ports = Vec::new();
        let mut killed_pids = Vec::new();

        let outcome = shutdown_managed_browser_with(
            None,
            Some(&record),
            |port| {
                closed_ports.push(port);
                Ok(())
            },
            |_| panic!("should not probe port when active_port is None and pid == 0"),
            |_| panic!("should not check pid when pid == 0"),
            |pid| killed_pids.push(pid),
            |_| panic!("should not sleep when nothing is targeted"),
        );

        assert_eq!(outcome, BrowserShutdownOutcome::Stopped);
        assert!(closed_ports.is_empty());
        assert!(killed_pids.is_empty());
    }

    #[test]
    fn browser_close_paths_never_rely_on_noop_close_browser_and_reap_children() {
        let source = include_str!("browser.rs");
        let prod_code = source.split("mod tests {").next().unwrap_or(source);
        assert!(
            !prod_code.contains(".close_browser()"),
            "production code must use shutdown_managed_browser instead of noop browser.close_browser()"
        );
        assert!(prod_code.contains("reap_child_in_background(child)"));
        assert!(prod_code.contains("creation_flags(CREATE_NO_WINDOW)"));
    }
}
