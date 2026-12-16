//! 可选的实时 Webhook 通知模块（飞书 / 企业微信 / 钉钉 / Bark / 自定义 JSON）。
//!
//! 隐私边界：默认完全关闭；仅在用户主动启用并填写目标 Webhook URL 后，
//! 才向用户显式配置的地址发送轻量通知（待人工处理 / 风控中断 / 收到 HR 回复）。

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::Emitter;
use tauri_plugin_notification::NotificationExt;

use crate::config::{NotificationConfig, NotificationProvider};

static APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();
static HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static NOTIFY_WORKER: OnceLock<std::sync::mpsc::SyncSender<NotifyJob>> = OnceLock::new();

const NOTIFY_QUEUE_CAPACITY: usize = 64;
const MAX_WEBHOOK_RESPONSE_BYTES: usize = 64 * 1024;

struct NotifyJob {
    provider: NotificationProvider,
    url: String,
    event: NotificationEvent,
    title: String,
    body: String,
    log_ctx: crate::logger::LogContext,
}

struct SafeWebhookDnsResolver;

impl reqwest::dns::Resolve for SafeWebhookDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = resolve_and_validate_webhook_host(&host).await.map_err(|msg| {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    msg,
                )) as Box<dyn std::error::Error + Send + Sync>
            })?;
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn validate_resolved_addrs(addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, String> {
    if addrs.is_empty() {
        return Err("Webhook 域名解析无有效地址".to_string());
    }
    if addrs.iter().any(|addr| is_blocked_webhook_ip(addr.ip())) {
        return Err("Webhook 地址不允许指向本机或链路本地地址".to_string());
    }
    Ok(addrs)
}

async fn resolve_and_validate_webhook_host(host: &str) -> Result<Vec<SocketAddr>, String> {
    if is_blocked_webhook_host(host) {
        return Err("Webhook 地址不允许指向本机或链路本地地址".to_string());
    }
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, 0))
        .await
        .map_err(|error| format!("Webhook 域名解析失败：{error}"))?
        .collect();
    validate_resolved_addrs(resolved)
}

fn shared_http_client() -> &'static reqwest::Client {
    HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .dns_resolver(Arc::new(SafeWebhookDnsResolver))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 {
                    attempt.error("Webhook 重定向次数过多")
                } else if is_blocked_webhook_url(attempt.url()) {
                    attempt.error("Webhook 重定向目标不允许指向本机或链路本地地址")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("构建 Webhook HTTP 客户端失败")
    })
}

fn notify_worker() -> &'static std::sync::mpsc::SyncSender<NotifyJob> {
    NOTIFY_WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<NotifyJob>(NOTIFY_QUEUE_CAPACITY);
        let _ = std::thread::Builder::new()
            .name("offerflow-notify".to_string())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                while let Ok(job) = rx.recv() {
                    let _log_guard =
                        crate::logger::scoped_context(job.log_ctx.task_id, job.log_ctx.platform);
                    if let Err(error) = runtime.block_on(send_webhook(
                        job.provider,
                        &job.url,
                        job.event,
                        &job.title,
                        &job.body,
                    )) {
                        let _ = crate::logger::warning(format!("推送实时通知失败：{error}"));
                    }
                }
            });
        tx
    })
}

/// 安装桌面端应用句柄，供原生系统通知与前端事件广播使用。
pub fn init_app_handle(handle: tauri::AppHandle) {
    let _ = APP_HANDLE.set(handle);
}

/// 通知事件类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEvent {
    ManualReview,
    RiskAlert,
    HrReply,
    InterviewInvite,
    InterviewReminder,
    DailyDigest,
    Test,
}

impl NotificationEvent {
    pub fn tag(self) -> &'static str {
        match self {
            Self::ManualReview => "待人工处理",
            Self::RiskAlert => "风控/异常提醒",
            Self::HrReply => "收到 HR 回复",
            Self::InterviewInvite => "收到约面邀请",
            Self::InterviewReminder => "面试即将开始",
            Self::DailyDigest => "今日求职日报",
            Self::Test => "连接测试",
        }
    }
}

/// 判断系统原生桌面通知在当前配置下是否应当触发。
pub fn should_send_desktop(
    desktop_enabled: bool,
    config: &NotificationConfig,
    event: NotificationEvent,
) -> bool {
    if !desktop_enabled || event == NotificationEvent::Test {
        return false;
    }
    match event {
        NotificationEvent::InterviewReminder => config.enable_interview_reminder,
        NotificationEvent::DailyDigest => config.enable_daily_digest,
        _ => true,
    }
}

fn show_desktop_notification(
    handle: &tauri::AppHandle,
    event: NotificationEvent,
    title: &str,
    body: &str,
) {
    let trimmed_title = title.trim();
    let trimmed_body = body.trim();
    let display_title = if trimmed_title.is_empty() {
        format!("OfferFlow · {}", event.tag())
    } else {
        format!("{} · {}", event.tag(), trimmed_title)
    };
    let display_body = if trimmed_body.is_empty() {
        display_title.as_str()
    } else {
        trimmed_body
    };

    let _ = handle
        .notification()
        .builder()
        .title(&display_title)
        .body(display_body)
        .show();

    let _ = handle.emit(
        "desktop-notification-triggered",
        json!({
            "event": event.tag(),
            "title": trimmed_title,
            "body": trimmed_body,
        }),
    );
}

/// 发送零配置系统原生桌面通知，并向前端广播通知事件。失败时静默忽略，绝不阻断 RPA。
pub fn send_desktop_notification(event: NotificationEvent, title: &str, body: &str) {
    if event == NotificationEvent::Test {
        return;
    }
    let Some(handle) = APP_HANDLE.get() else {
        return;
    };
    let allowed = match crate::config::load_app_config_inner(handle.clone()) {
        Ok(cfg) => should_send_desktop(
            cfg.desktop_notifications_enabled,
            &cfg.notification_config,
            event,
        ),
        Err(_) => should_send_desktop(true, &NotificationConfig::default(), event),
    };
    if !allowed {
        return;
    }

    show_desktop_notification(handle, event, title, body);
}

/// 手动触发类桌面通知（如用户主动点击立即发送日报），仅受 `desktop_notifications_enabled` 总开关控制。
pub fn send_desktop_notification_direct(
    handle: &tauri::AppHandle,
    event: NotificationEvent,
    title: &str,
    body: &str,
) {
    if event == NotificationEvent::Test {
        return;
    }
    let enabled = crate::config::load_app_config_inner(handle.clone())
        .map(|cfg| cfg.desktop_notifications_enabled)
        .unwrap_or(true);
    if !enabled {
        return;
    }

    show_desktop_notification(handle, event, title, body);
}

/// 按提供商拼装 Webhook 请求体。纯函数，便于单测验证各平台格式。
pub fn build_webhook_payload(
    provider: NotificationProvider,
    event: NotificationEvent,
    title: &str,
    body: &str,
) -> Value {
    let headline = format!("【OfferFlow · {}】{}", event.tag(), title.trim());
    let content = if body.trim().is_empty() {
        headline.clone()
    } else {
        format!("{headline}\n{}", body.trim())
    };

    match provider {
        NotificationProvider::Feishu => json!({
            "msg_type": "text",
            "content": { "text": content }
        }),
        NotificationProvider::Wecom | NotificationProvider::Dingtalk => json!({
            "msgtype": "text",
            "text": { "content": content }
        }),
        NotificationProvider::Bark => {
            let trimmed_body = body.trim();
            json!({
                "title": headline,
                "body": if trimmed_body.is_empty() { headline.clone() } else { trimmed_body.to_string() },
                "group": "OfferFlow"
            })
        }
        NotificationProvider::Generic => json!({
            "source": "OfferFlow",
            "event": event.tag(),
            "title": title.trim(),
            "body": body.trim(),
            "text": content
        }),
    }
}

/// 判断该事件在当前通知配置下是否应当发送。
pub fn should_send(config: &NotificationConfig, event: NotificationEvent) -> bool {
    if !should_send_webhook_direct(config) {
        return false;
    }
    match event {
        NotificationEvent::ManualReview => config.notify_manual_review,
        NotificationEvent::RiskAlert => config.notify_risk_alert,
        NotificationEvent::HrReply | NotificationEvent::InterviewInvite => config.notify_hr_reply,
        NotificationEvent::InterviewReminder => config.enable_interview_reminder,
        NotificationEvent::DailyDigest => config.enable_daily_digest,
        NotificationEvent::Test => true,
    }
}

/// 判断手动触发类通知（例如立即发送日报）是否具备可用的 Webhook 配置。
pub fn should_send_webhook_direct(config: &NotificationConfig) -> bool {
    config.enabled && !config.webhook_url.trim().is_empty()
}

fn is_blocked_webhook_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_webhook_ip(std::net::IpAddr::V4(mapped));
            }
            let is_link_local = (v6.segments()[0] & 0xffc0) == 0xfe80;
            v6.is_loopback() || v6.is_unspecified() || is_link_local || v6.is_multicast()
        }
    }
}

fn is_blocked_webhook_host(host: &str) -> bool {
    let trimmed = host.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        return true;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if lowered == "localhost" || lowered.ends_with(".localhost") {
        return true;
    }
    let candidate = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let candidate = candidate.split('%').next().unwrap_or(candidate);
    if let Ok(ip) = candidate.parse::<std::net::IpAddr>() {
        return is_blocked_webhook_ip(ip);
    }
    false
}

fn is_blocked_webhook_url(url: &reqwest::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return true;
    }
    match url.host_str() {
        Some(host) => is_blocked_webhook_host(host),
        None => true,
    }
}

fn validate_webhook_url_inner(raw: &str, allow_local: bool) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请先填写 Webhook 地址".to_string());
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| "Webhook 地址格式无效".to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Webhook 地址仅支持 http:// 或 https://".to_string());
    }
    if !allow_local && is_blocked_webhook_url(&url) {
        return Err("Webhook 地址不允许指向本机或链路本地地址".to_string());
    }
    Ok(trimmed.to_string())
}

/// 校验 Webhook URL 合法性（只允许 http/https，拒绝本机回环与链路本地地址）。
pub fn validate_webhook_url(raw: &str) -> Result<String, String> {
    validate_webhook_url_inner(raw, false)
}

fn normalize_webhook_url_inner(
    provider: NotificationProvider,
    raw: &str,
    allow_local: bool,
) -> Result<String, String> {
    let validated = validate_webhook_url_inner(raw, allow_local)?;
    if provider == NotificationProvider::Bark {
        if let Ok(mut parsed) = reqwest::Url::parse(&validated) {
            let path = parsed.path().to_string();
            if path.len() > 1 && path.ends_with('/') {
                let trimmed_path = path.trim_end_matches('/');
                parsed.set_path(if trimmed_path.is_empty() {
                    "/"
                } else {
                    trimmed_path
                });
                return Ok(parsed.into());
            }
        }
    }
    Ok(validated)
}

/// 校验并按提供商规整 Webhook URL（Bark 去除非根路径末尾 `/` 以兼容严格反向代理）。
pub(crate) fn normalize_webhook_url(
    provider: NotificationProvider,
    raw: &str,
) -> Result<String, String> {
    normalize_webhook_url_inner(provider, raw, false)
}

/// 校验 HTTP 2xx 响应中的平台业务状态码（飞书 / 企业微信 / 钉钉 / Bark 常用 200 包裹业务错误）。
pub(crate) fn check_provider_response(
    provider: NotificationProvider,
    body: &str,
) -> Result<(), String> {
    if provider == NotificationProvider::Generic {
        return Ok(());
    }
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return Ok(());
    };
    let Some(obj) = json.as_object() else {
        return Ok(());
    };

    match provider {
        NotificationProvider::Feishu => {
            if let Some(code) = obj.get("code").and_then(Value::as_i64) {
                if code != 0 {
                    let detail = obj
                        .get("msg")
                        .or_else(|| obj.get("StatusMessage"))
                        .and_then(Value::as_str)
                        .unwrap_or("未知错误");
                    return Err(format!("飞书 Webhook 返回业务错误（code={code}）：{detail}"));
                }
            }
            if let Some(status_code) = obj.get("StatusCode").and_then(Value::as_i64) {
                if status_code != 0 {
                    let detail = obj
                        .get("StatusMessage")
                        .or_else(|| obj.get("msg"))
                        .and_then(Value::as_str)
                        .unwrap_or("未知错误");
                    return Err(format!(
                        "飞书 Webhook 返回业务错误（StatusCode={status_code}）：{detail}"
                    ));
                }
            }
        }
        NotificationProvider::Wecom | NotificationProvider::Dingtalk => {
            if let Some(errcode) = obj.get("errcode").and_then(Value::as_i64) {
                if errcode != 0 {
                    let label = match provider {
                        NotificationProvider::Wecom => "企业微信",
                        NotificationProvider::Dingtalk => "钉钉",
                        _ => "Webhook",
                    };
                    let detail = obj
                        .get("errmsg")
                        .and_then(Value::as_str)
                        .unwrap_or("未知错误");
                    return Err(format!(
                        "{label} Webhook 返回业务错误（errcode={errcode}）：{detail}"
                    ));
                }
            }
        }
        NotificationProvider::Bark => {
            if let Some(code) = obj.get("code").and_then(Value::as_i64) {
                if code != 200 {
                    let detail = obj
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("未知错误");
                    return Err(format!("Bark 返回业务错误（code={code}）：{detail}"));
                }
            }
        }
        NotificationProvider::Generic => {}
    }

    Ok(())
}

async fn read_response_text_limited(mut response: reqwest::Response, max_bytes: usize) -> String {
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        if chunk.len() <= remaining {
            buf.extend_from_slice(&chunk);
        } else {
            buf.extend_from_slice(&chunk[..remaining]);
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

async fn send_webhook_with_client(
    client: &reqwest::Client,
    provider: NotificationProvider,
    url: &str,
    event: NotificationEvent,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let payload = build_webhook_payload(provider, event, title, body);
    let response = client
        .post(url)
        .json(&payload)
        .send()
        .await
        .map_err(|error| format!("发送通知失败：{}", error.without_url()))?;
    if !response.status().is_success() {
        let status = response.status();
        let detail = read_response_text_limited(response, MAX_WEBHOOK_RESPONSE_BYTES).await;
        let snippet: String = detail.chars().take(120).collect();
        return Err(format!("通知接口返回错误状态 {status}：{snippet}"));
    }
    let response_body = read_response_text_limited(response, MAX_WEBHOOK_RESPONSE_BYTES).await;
    check_provider_response(provider, &response_body)?;
    Ok(())
}

async fn send_webhook_normalized(
    provider: NotificationProvider,
    url: &str,
    event: NotificationEvent,
    title: &str,
    body: &str,
) -> Result<(), String> {
    send_webhook_with_client(shared_http_client(), provider, url, event, title, body).await
}

/// 异步发送一条 Webhook 通知并返回可读结果（测试按钮用）。
pub async fn send_webhook(
    provider: NotificationProvider,
    webhook_url: &str,
    event: NotificationEvent,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let url = normalize_webhook_url(provider, webhook_url)?;
    send_webhook_normalized(provider, &url, event, title, body).await
}

#[cfg(test)]
async fn send_webhook_unchecked(
    provider: NotificationProvider,
    webhook_url: &str,
    event: NotificationEvent,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let url = normalize_webhook_url_inner(provider, webhook_url, true)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("build test webhook client");
    send_webhook_with_client(&client, provider, &url, event, title, body).await
}

fn enqueue_webhook(
    config: &NotificationConfig,
    event: NotificationEvent,
    title: String,
    body: String,
) {
    let job = NotifyJob {
        provider: config.provider,
        url: config.webhook_url.clone(),
        event,
        title,
        body,
        log_ctx: crate::logger::current_context(),
    };
    match notify_worker().try_send(job) {
        Ok(()) => {}
        Err(std::sync::mpsc::TrySendError::Full(_)) => {
            let _ = crate::logger::warning("实时通知队列已满，已跳过一条待推送通知");
        }
        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
            let _ = crate::logger::warning("实时通知后台线程不可用，已跳过一条待推送通知");
        }
    }
}

/// 在后台线程中非阻塞地触发通知；失败只打警告日志，绝不阻断求职主流程。
pub fn notify_async(
    config: &NotificationConfig,
    event: NotificationEvent,
    title: impl Into<String>,
    body: impl Into<String>,
) {
    if !should_send(config, event) {
        return;
    }
    enqueue_webhook(config, event, title.into(), body.into());
}

/// 按当前通知配置异步推送一条 Webhook 事件（遵守各事件分项开关）。
pub fn notify_webhook_event(
    config: &NotificationConfig,
    event: NotificationEvent,
    title: impl Into<String>,
    body: impl Into<String>,
) {
    notify_async(config, event, title, body);
}

/// 手动触发 Webhook 推送（只要启用了 Webhook 且地址非空即推送，不受定时分项开关限制）。
pub fn notify_webhook_direct(
    config: &NotificationConfig,
    event: NotificationEvent,
    title: impl Into<String>,
    body: impl Into<String>,
) {
    if !should_send_webhook_direct(config) {
        return;
    }
    enqueue_webhook(config, event, title.into(), body.into());
}

thread_local! {
    static CURRENT_NOTIFICATION: std::cell::RefCell<Option<NotificationConfig>> =
        const { std::cell::RefCell::new(None) };
    static LAST_RISK_ALERT_AT: std::cell::Cell<Option<Instant>> =
        const { std::cell::Cell::new(None) };
}

pub struct NotificationGuard {
    previous: Option<NotificationConfig>,
}

impl Drop for NotificationGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT_NOTIFICATION.with(|slot| *slot.borrow_mut() = previous);
        LAST_RISK_ALERT_AT.with(|slot| slot.set(None));
    }
}

/// 在当前任务工作线程上安装实时通知配置，离开作用域后自动摘除（与 logger/humanize 一致）。
#[must_use]
pub fn scoped_notification(config: NotificationConfig) -> NotificationGuard {
    let previous = CURRENT_NOTIFICATION.with(|slot| slot.replace(Some(config)));
    LAST_RISK_ALERT_AT.with(|slot| slot.set(None));
    NotificationGuard { previous }
}

/// 检查当前工作线程是否在最近 `window` 内已经推送过风控告警，避免同一中断事件重复触发两次 Webhook。
pub(crate) fn risk_alert_sent_recently(window: Duration) -> bool {
    LAST_RISK_ALERT_AT.with(|slot| {
        slot.get()
            .is_some_and(|at| at.elapsed() <= window)
    })
}

/// 使用当前线程绑定的通知配置发送通知；同时优先推送零配置系统原生桌面通知。
pub fn notify_current(
    event: NotificationEvent,
    title: impl Into<String>,
    body: impl Into<String>,
) {
    let title = title.into();
    let body = body.into();
    if event == NotificationEvent::RiskAlert {
        LAST_RISK_ALERT_AT.with(|slot| slot.set(Some(Instant::now())));
    }
    if event != NotificationEvent::Test {
        send_desktop_notification(event, &title, &body);
    }
    let maybe_config = CURRENT_NOTIFICATION.with(|slot| slot.borrow().clone());
    if let Some(config) = maybe_config {
        notify_async(&config, event, title, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_or_blank_config_never_sends() {
        let mut config = NotificationConfig::default();
        assert!(!should_send(&config, NotificationEvent::ManualReview));

        config.enabled = true;
        assert!(!should_send(&config, NotificationEvent::ManualReview));

        config.webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/test".to_string();
        assert!(should_send(&config, NotificationEvent::ManualReview));
        config.notify_manual_review = false;
        assert!(!should_send(&config, NotificationEvent::ManualReview));
        assert!(should_send(&config, NotificationEvent::RiskAlert));
    }

    #[test]
    fn builds_provider_specific_webhook_payloads() {
        let feishu = build_webhook_payload(
            NotificationProvider::Feishu,
            NotificationEvent::ManualReview,
            "Rust 后端 · 示例公司",
            "对方询问期望薪资",
        );
        assert_eq!(feishu["msg_type"], "text");
        assert!(feishu["content"]["text"]
            .as_str()
            .unwrap()
            .contains("待人工处理"));

        let wecom = build_webhook_payload(
            NotificationProvider::Wecom,
            NotificationEvent::RiskAlert,
            "BOSS 任务中断",
            "检测到安全验证",
        );
        assert_eq!(wecom["msgtype"], "text");
        assert!(wecom["text"]["content"]
            .as_str()
            .unwrap()
            .contains("检测到安全验证"));

        let bark = build_webhook_payload(
            NotificationProvider::Bark,
            NotificationEvent::HrReply,
            "收到新消息",
            "约个时间面试",
        );
        assert_eq!(bark["group"], "OfferFlow");
        assert_eq!(bark["body"], "约个时间面试");

        let invite = build_webhook_payload(
            NotificationProvider::Feishu,
            NotificationEvent::InterviewInvite,
            "BOSS 收到约面邀请",
            "识别到 1 条约面信号",
        );
        assert!(invite["content"]["text"]
            .as_str()
            .unwrap()
            .contains("收到约面邀请"));
    }

    #[test]
    fn interview_invite_respects_hr_reply_webhook_toggle() {
        let mut config = NotificationConfig::default();
        config.enabled = true;
        config.webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/test".to_string();
        assert!(should_send(&config, NotificationEvent::InterviewInvite));
        config.notify_hr_reply = false;
        assert!(!should_send(&config, NotificationEvent::InterviewInvite));
    }

    #[test]
    fn rejects_non_http_webhook_urls() {
        assert!(validate_webhook_url("").is_err());
        assert!(validate_webhook_url("file:///etc/passwd").is_err());
        assert!(validate_webhook_url("javascript:alert(1)").is_err());
        assert!(validate_webhook_url("https://example.com/hook").is_ok());
    }

    #[test]
    fn bark_falls_back_to_headline_when_body_is_empty() {
        let bark = build_webhook_payload(
            NotificationProvider::Bark,
            NotificationEvent::RiskAlert,
            "BOSS 检测到安全验证",
            "   ",
        );
        assert_eq!(bark["title"], "【OfferFlow · 风控/异常提醒】BOSS 检测到安全验证");
        assert_eq!(bark["body"], bark["title"]);
    }

    #[test]
    fn bark_trims_trailing_slash_on_non_root_path() {
        assert_eq!(
            normalize_webhook_url(NotificationProvider::Bark, "https://api.day.app/KEY/").unwrap(),
            "https://api.day.app/KEY"
        );
        assert_eq!(
            normalize_webhook_url(NotificationProvider::Bark, "https://api.day.app/KEY///?sound=alarm")
                .unwrap(),
            "https://api.day.app/KEY?sound=alarm"
        );
        assert_eq!(
            normalize_webhook_url(NotificationProvider::Bark, "https://api.day.app/").unwrap(),
            "https://api.day.app/"
        );
        assert_eq!(
            normalize_webhook_url(NotificationProvider::Feishu, "https://open.feishu.cn/hook/")
                .unwrap(),
            "https://open.feishu.cn/hook/"
        );
    }

    #[test]
    fn check_provider_response_rejects_http_200_business_errors_and_accepts_success() {
        // Feishu
        assert!(check_provider_response(
            NotificationProvider::Feishu,
            r#"{"code":0,"msg":"success"}"#
        )
        .is_ok());
        assert!(check_provider_response(
            NotificationProvider::Feishu,
            r#"{"StatusCode":0,"StatusMessage":"success"}"#
        )
        .is_ok());
        let feishu_err = check_provider_response(
            NotificationProvider::Feishu,
            r#"{"code":19024,"msg":"Key Words Not Found"}"#,
        )
        .unwrap_err();
        assert!(feishu_err.contains("19024"));
        assert!(feishu_err.contains("Key Words Not Found"));
        let feishu_status_err = check_provider_response(
            NotificationProvider::Feishu,
            r#"{"StatusCode":19021,"StatusMessage":"sign match fail"}"#,
        )
        .unwrap_err();
        assert!(feishu_status_err.contains("19021"));

        // WeCom
        assert!(check_provider_response(
            NotificationProvider::Wecom,
            r#"{"errcode":0,"errmsg":"ok"}"#
        )
        .is_ok());
        let wecom_err = check_provider_response(
            NotificationProvider::Wecom,
            r#"{"errcode":93000,"errmsg":"invalid webhook url"}"#,
        )
        .unwrap_err();
        assert!(wecom_err.contains("93000"));

        // DingTalk
        assert!(check_provider_response(
            NotificationProvider::Dingtalk,
            r#"{"errcode":0,"errmsg":"ok"}"#
        )
        .is_ok());
        let dingtalk_err = check_provider_response(
            NotificationProvider::Dingtalk,
            r#"{"errcode":310000,"errmsg":"keywords not in content"}"#,
        )
        .unwrap_err();
        assert!(dingtalk_err.contains("310000"));

        // Bark
        assert!(check_provider_response(
            NotificationProvider::Bark,
            r#"{"code":200,"message":"success","timestamp":1700000000}"#
        )
        .is_ok());
        let bark_err = check_provider_response(
            NotificationProvider::Bark,
            r#"{"code":400,"message":"failed to get device token"}"#,
        )
        .unwrap_err();
        assert!(bark_err.contains("400"));

        // Generic always accepts 2xx
        assert!(check_provider_response(
            NotificationProvider::Generic,
            r#"{"code":500,"errcode":99}"#
        )
        .is_ok());
    }

    #[test]
    fn shared_http_client_reuses_single_instance() {
        assert!(std::ptr::eq(shared_http_client(), shared_http_client()));
    }

    #[test]
    fn interview_reminder_and_daily_digest_tags_payloads_and_toggles() {
        assert_eq!(NotificationEvent::InterviewReminder.tag(), "面试即将开始");
        assert_eq!(NotificationEvent::DailyDigest.tag(), "今日求职日报");

        let reminder_feishu = build_webhook_payload(
            NotificationProvider::Feishu,
            NotificationEvent::InterviewReminder,
            "星辰科技 · Rust 后端工程师",
            "距离一面开始还有约 25 分钟（14:30）",
        );
        let reminder_text = reminder_feishu["content"]["text"].as_str().unwrap();
        assert!(reminder_text.contains("【OfferFlow · 面试即将开始】星辰科技 · Rust 后端工程师"));
        assert!(reminder_text.contains("距离一面开始还有约 25 分钟"));

        let digest_generic = build_webhook_payload(
            NotificationProvider::Generic,
            NotificationEvent::DailyDigest,
            "2026-12-02",
            "投递打招呼：10 次",
        );
        assert_eq!(digest_generic["event"], "今日求职日报");
        assert_eq!(digest_generic["title"], "2026-12-02");
        assert!(digest_generic["text"]
            .as_str()
            .unwrap()
            .contains("【OfferFlow · 今日求职日报】2026-12-02"));

        let mut config = NotificationConfig::default();
        assert!(should_send_desktop(
            true,
            &config,
            NotificationEvent::InterviewReminder
        ));
        assert!(!should_send_desktop(
            false,
            &config,
            NotificationEvent::InterviewReminder
        ));
        assert!(!should_send_desktop(
            true,
            &config,
            NotificationEvent::DailyDigest
        ));

        config.enabled = true;
        config.webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/test".to_string();
        assert!(should_send(&config, NotificationEvent::InterviewReminder));
        assert!(!should_send(&config, NotificationEvent::DailyDigest));
        assert!(should_send_webhook_direct(&config));

        config.enable_interview_reminder = false;
        config.enable_daily_digest = true;
        assert!(!should_send(&config, NotificationEvent::InterviewReminder));
        assert!(!should_send_desktop(
            true,
            &config,
            NotificationEvent::InterviewReminder
        ));
        assert!(should_send(&config, NotificationEvent::DailyDigest));
        assert!(should_send_desktop(
            true,
            &config,
            NotificationEvent::DailyDigest
        ));
    }

    fn spawn_mock_webhook_server(
        response_status: &str,
        response_body: String,
    ) -> (
        String,
        std::sync::mpsc::Receiver<Value>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral localhost port");
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/hook");
        let status_line = response_status.to_string();
        let (tx, rx) = std::sync::mpsc::channel();

        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept webhook connection");
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap_or(0);
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(rest) = lower.strip_prefix("content-length:") {
                    content_length = rest.trim().parse::<usize>().unwrap_or(0);
                }
            }
            let mut body_bytes = vec![0u8; content_length];
            if content_length > 0 {
                reader.read_exact(&mut body_bytes).unwrap();
            }
            let parsed: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
            let _ = tx.send(parsed);

            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        (url, rx, handle)
    }

    #[tokio::test]
    async fn send_webhook_delivers_provider_schemas_and_surfaces_http_200_business_errors() {
        // T1-CF02-04: all 5 providers succeed against ephemeral HTTP 200 mock server
        let cases = [
            (
                NotificationProvider::Feishu,
                r#"{"code":0,"msg":"success"}"#,
            ),
            (
                NotificationProvider::Wecom,
                r#"{"errcode":0,"errmsg":"ok"}"#,
            ),
            (
                NotificationProvider::Dingtalk,
                r#"{"errcode":0,"errmsg":"ok"}"#,
            ),
            (
                NotificationProvider::Bark,
                r#"{"code":200,"message":"success"}"#,
            ),
            (NotificationProvider::Generic, r#"{"ok":true}"#),
        ];

        for (provider, resp_body) in cases {
            let (url, rx, handle) =
                spawn_mock_webhook_server("200 OK", resp_body.to_string());
            let res = send_webhook_unchecked(
                provider,
                &url,
                NotificationEvent::Test,
                "标题",
                "正文内容",
            )
            .await;
            assert!(res.is_ok(), "provider {provider:?} failed: {res:?}");
            let received = rx.recv().unwrap();
            match provider {
                NotificationProvider::Feishu => {
                    assert_eq!(received["msg_type"], "text");
                    assert!(received["content"]["text"].as_str().unwrap().contains("正文内容"));
                }
                NotificationProvider::Wecom | NotificationProvider::Dingtalk => {
                    assert_eq!(received["msgtype"], "text");
                    assert!(received["text"]["content"].as_str().unwrap().contains("正文内容"));
                }
                NotificationProvider::Bark => {
                    assert_eq!(received["group"], "OfferFlow");
                    assert_eq!(received["body"], "正文内容");
                }
                NotificationProvider::Generic => {
                    assert_eq!(received["source"], "OfferFlow");
                    assert_eq!(received["title"], "标题");
                    assert_eq!(received["body"], "正文内容");
                }
            }
            handle.join().unwrap();
        }

        // T2-CF02-01: HTTP 200 with business error {"errcode":9499,"errmsg":"rate limit"} returns Err
        let (err_url, _rx, err_handle) = spawn_mock_webhook_server(
            "200 OK",
            r#"{"errcode":9499,"errmsg":"rate limit"}"#.to_string(),
        );
        let err = send_webhook_unchecked(
            NotificationProvider::Wecom,
            &err_url,
            NotificationEvent::RiskAlert,
            "风控",
            "触发限流",
        )
        .await
        .unwrap_err();
        assert!(err.contains("9499"));
        assert!(err.contains("rate limit"));
        err_handle.join().unwrap();
    }

    #[tokio::test]
    async fn desktop_disabled_suppresses_os_notification_while_allowing_webhook() {
        // T2-CF02-03
        let (url, rx, handle) =
            spawn_mock_webhook_server("200 OK", r#"{"code":0,"msg":"success"}"#.to_string());
        let mut cfg = NotificationConfig::default();
        cfg.enabled = true;
        cfg.provider = NotificationProvider::Feishu;
        cfg.webhook_url = url.clone();

        for event in [
            NotificationEvent::ManualReview,
            NotificationEvent::RiskAlert,
            NotificationEvent::HrReply,
            NotificationEvent::InterviewInvite,
            NotificationEvent::InterviewReminder,
        ] {
            assert!(!should_send_desktop(false, &cfg, event));
            assert!(should_send(&cfg, event));
        }

        send_webhook_unchecked(
            cfg.provider,
            &cfg.webhook_url,
            NotificationEvent::HrReply,
            "HR 回复",
            "方便约面吗",
        )
        .await
        .unwrap();
        let payload = rx.recv().unwrap();
        assert_eq!(payload["msg_type"], "text");
        handle.join().unwrap();
    }

    #[tokio::test]
    async fn webhook_ssrf_guard_rejects_loopback_link_local_and_unspecified_hosts() {
        let blocked_urls = [
            "http://localhost:9876/json/version",
            "http://LOCALHOST.:9876/json",
            "http://cdp.localhost:9876/json",
            "http://127.0.0.1:9876/json/version",
            "http://127.0.0.2:9876/hook",
            "http://127.1:9876/hook",
            "http://2130706433:9876/hook",
            "http://[::1]:9876/json",
            "http://[::ffff:127.0.0.1]:9876/json",
            "http://169.254.169.254/latest/meta-data/",
            "http://[fe80::1]/hook",
            "http://0.0.0.0:9876/json",
            "http://[::]:9876/json",
        ];
        for blocked in blocked_urls {
            assert!(
                validate_webhook_url(blocked).is_err(),
                "validate_webhook_url must reject {blocked}"
            );
            assert!(
                send_webhook(
                    NotificationProvider::Generic,
                    blocked,
                    NotificationEvent::Test,
                    "测试",
                    "正文",
                )
                .await
                .is_err(),
                "send_webhook must reject {blocked}"
            );
        }

        for allowed in [
            "https://open.feishu.cn/open-apis/bot/v2/hook/test",
            "https://api.day.app/KEY",
            "http://192.168.1.50:8080/hook",
        ] {
            assert!(
                validate_webhook_url(allowed).is_ok(),
                "validate_webhook_url should allow {allowed}"
            );
        }
    }

    #[test]
    fn dns_ssrf_guard_rejects_blocked_and_mixed_resolved_addresses() {
        let public_addr: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let loopback_v4: SocketAddr = "127.0.0.1:9876".parse().unwrap();
        let loopback_v6: SocketAddr = "[::1]:9876".parse().unwrap();
        let mapped_v6: SocketAddr = "[::ffff:127.0.0.1]:9876".parse().unwrap();
        let link_local_v4: SocketAddr = "169.254.169.254:80".parse().unwrap();
        let link_local_v6: SocketAddr = "[fe80::1]:80".parse().unwrap();
        let unspecified: SocketAddr = "0.0.0.0:80".parse().unwrap();

        assert!(validate_resolved_addrs(vec![public_addr]).is_ok());
        assert!(validate_resolved_addrs(vec![]).is_err());

        for blocked in [
            loopback_v4,
            loopback_v6,
            mapped_v6,
            link_local_v4,
            link_local_v6,
            unspecified,
        ] {
            assert!(
                validate_resolved_addrs(vec![blocked]).is_err(),
                "must reject resolved addr {blocked}"
            );
            assert!(
                validate_resolved_addrs(vec![public_addr, blocked]).is_err(),
                "must reject mixed DNS answer containing {blocked}"
            );
        }
    }

    #[tokio::test]
    async fn custom_dns_resolver_rejects_localhost_and_error_omits_webhook_secret_url() {
        use reqwest::dns::Resolve;
        use std::str::FromStr;

        let resolver = SafeWebhookDnsResolver;
        let localhost_name = reqwest::dns::Name::from_str("localhost").unwrap();
        assert!(resolver.resolve(localhost_name).await.is_err());

        // Trigger a real connection error via shared_http_client and verify secret URL is stripped
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let secret_url = format!(
            "http://localhost:{port}/cgi-bin/webhook/send?key=super-secret-wecom-token-999"
        );
        let err = send_webhook_with_client(
            shared_http_client(),
            NotificationProvider::Wecom,
            &secret_url,
            NotificationEvent::Test,
            "测试",
            "正文",
        )
        .await
        .unwrap_err();
        assert!(
            !err.contains("super-secret-wecom-token-999"),
            "webhook secret leaked in error: {err}"
        );
    }

    #[tokio::test]
    async fn webhook_response_body_is_truncated_to_limit() {
        let oversized_tail = "x".repeat(MAX_WEBHOOK_RESPONSE_BYTES + 32 * 1024);
        let (url, _rx, handle) =
            spawn_mock_webhook_server("500 Internal Server Error", oversized_tail);

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        let response = client.post(&url).json(&json!({})).send().await.unwrap();
        let limited = read_response_text_limited(response, MAX_WEBHOOK_RESPONSE_BYTES).await;
        assert_eq!(limited.len(), MAX_WEBHOOK_RESPONSE_BYTES);
        let _ = handle.join();
    }
}
