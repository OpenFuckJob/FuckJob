use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::anyhow;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rust_drission::Page;
use serde::{Deserialize, Serialize};

use super::run_flow::{current_job_task_id, PlatformKind};

/// 轻量登录预检结论：仅在拿到明确未登录证据时返回 `LoggedOut`，
/// 网络抖动或 5xx 等不明确状态归为 `Unknown` 以免误暂停已登录任务。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoginPreflightVerdict {
    LoggedIn,
    LoggedOut(String),
    Unknown(String),
}

static AUDIT_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) struct AuditJobRef<'a> {
    pub job_id: &'a str,
    pub platform: &'a str,
    pub title: &'a str,
    pub company_name: &'a str,
    pub salary: &'a str,
    pub location: Option<&'a str>,
    pub source_url: Option<&'a str>,
    pub profile_id: Option<&'a str>,
}

impl<'a> AuditJobRef<'a> {
    pub fn from_rpa_job(job: &'a RpaJob, job_id: &'a str, profile_id: Option<&'a str>) -> Self {
        Self {
            job_id,
            platform: job.platform.as_str(),
            title: &job.title,
            company_name: &job.company_name,
            salary: &job.salary,
            location: job.location.as_deref(),
            source_url: (!job.detail_url.trim().is_empty()).then_some(job.detail_url.as_str()),
            profile_id,
        }
    }
}

pub(crate) fn record_decision_audit(
    job: AuditJobRef<'_>,
    outcome: &str,
    category: &str,
    reason: impl Into<String>,
    matched_rule: Option<String>,
    ai_score: Option<u8>,
) {
    let created_at = chrono::Utc::now().timestamp_millis();
    let seq = AUDIT_SEQ.fetch_add(1, Ordering::Relaxed);
    crate::dao::decision_audit_dao::record(crate::dao::decision_audit_dao::DecisionAuditRecord {
        id: format!("da-{created_at}-{seq}"),
        job_id: job.job_id.trim().to_string(),
        platform: job.platform.trim().to_string(),
        title: job.title.trim().to_string(),
        company_name: job.company_name.trim().to_string(),
        salary: job.salary.trim().to_string(),
        location: job
            .location
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        source_url: job
            .source_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        profile_id: job
            .profile_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        task_id: current_job_task_id(),
        outcome: outcome.to_string(),
        category: category.to_string(),
        reason: reason.into(),
        matched_rule,
        ai_score,
        created_at,
    });
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpaJob {
    pub platform: PlatformKind,
    pub platform_job_id: String,
    pub title: String,
    pub company_name: String,
    pub detail: String,
    pub salary: String,
    pub location: Option<String>,
    #[serde(default)]
    pub recruiter_active_time: Option<String>,
    pub detail_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub mid: i64,
    pub received: bool,
    pub text: String,
    pub time: i64,
    pub from_name: String,
}

/// 解包 CDP `Runtime.evaluate` 返回的 `RemoteObject`（`{"type": "...", "value": ...}`）。
///
/// - 当 `subtype == "error"` 时返回带错误类名与描述的 `Err`；
/// - 含 `value` 字段时返回内部真实值；
/// - 含 `type` 但无 `value`（如 `{"type": "undefined"}` 或无值 `null`/函数句柄）时返回 `Value::Null`，
///   避免把包装壳本身当成有效对象误用。
pub(crate) fn unwrap_cdp_remote_object(
    raw: serde_json::Value,
) -> Result<serde_json::Value, anyhow::Error> {
    if raw.get("subtype").and_then(serde_json::Value::as_str) == Some("error") {
        let class_name = raw
            .get("className")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("JavaScriptError");
        let description = raw
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("页面脚本未返回详情");
        return Err(anyhow!("页面脚本异常：{class_name}: {description}"));
    }
    if let Some(value) = raw.get("value") {
        return Ok(value.clone());
    }
    if raw
        .get("type")
        .and_then(serde_json::Value::as_str)
        .is_some()
    {
        return Ok(serde_json::Value::Null);
    }
    Ok(raw)
}

/// 执行页面 JS（支持 Promise）并返回已解包的真实值；若脚本抛出异常则返回 `Err`。
pub fn eval_js_value(page: &Page, script: &str) -> Result<serde_json::Value, anyhow::Error> {
    let raw = page.run_js_await(script)?;
    unwrap_cdp_remote_object(raw)
}

/// 图片投递到上传控件的结果。
#[derive(Debug, Clone, Default)]
pub struct ImageUploadOutcome {
    pub success: bool,
    pub message: String,
    /// 实际命中的选择器，便于排查各平台 DOM 变化
    pub matched_selector: String,
    /// 命中 input 的 accept 属性原文
    pub accept: String,
    /// 前端上传组件是否确实接管了 change 事件（input 被重建或 files 被清空）
    pub handled: bool,
}

/// 把本地图片写入页面的 file input 并派发 change 事件。
///
/// 各平台上传控件的属性差异很大：Boss 是 `accept="image/*"`，猎聘是
/// `accept="jpg, jpeg, png, bmp"`（不含 image 字样），所以选择器不能写死，
/// 由调用方按优先级传入，命中第一个可用的即停止。
pub fn upload_image_to_file_input(
    page: &Page,
    image_path: &Path,
    input_selectors: &[&str],
) -> Result<ImageUploadOutcome, anyhow::Error> {
    let file_data = std::fs::read(image_path)
        .map_err(|e| anyhow!("读取图片失败 {}: {}", image_path.display(), e))?;
    let base64_data = STANDARD.encode(&file_data);

    let extension = image_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase();
    let mime_type = match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "image/png",
    };
    let filename = image_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload.png");

    let script = build_upload_image_script(
        input_selectors,
        &format!("data:{};base64,{}", mime_type, base64_data),
        filename,
    );
    let result = eval_js_value(page, &script)?;

    Ok(ImageUploadOutcome {
        success: result
            .get("success")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        message: result
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        matched_selector: result
            .get("matchedSelector")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        accept: result
            .get("accept")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        handled: result
            .get("handled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    })
}

fn build_upload_image_script(input_selectors: &[&str], data_url: &str, filename: &str) -> String {
    let selectors_json =
        serde_json::to_string(input_selectors).unwrap_or_else(|_| "[]".to_string());
    let filename_json =
        serde_json::to_string(filename).unwrap_or_else(|_| "\"upload.png\"".to_string());

    format!(
        r#"
        (async () => {{
            const selectors = {selectors_json};
            const dataUrl = "{data_url}";
            const filename = {filename_json};
            const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
            const usable = (el) => el instanceof HTMLInputElement && el.type === "file" && !el.disabled;

            let input = null;
            let matchedSelector = "";
            for (const selector of selectors) {{
                const found = Array.from(document.querySelectorAll(selector)).find(usable);
                if (found) {{
                    input = found;
                    matchedSelector = selector;
                    break;
                }}
            }}
            if (!input) {{
                return {{ success: false, message: "未找到图片上传输入框", matchedSelector: "" }};
            }}

            const accept = input.getAttribute("accept") || "";
            const parts = dataUrl.split(",");
            const mime = (parts[0].match(/:(.*?);/) || [])[1] || "image/png";
            const binary = atob(parts[1]);
            const bytes = new Uint8Array(binary.length);
            for (let i = 0; i < binary.length; i += 1) {{
                bytes[i] = binary.charCodeAt(i);
            }}

            const transfer = new DataTransfer();
            transfer.items.add(new File([bytes], filename, {{ type: mime }}));
            input.files = transfer.files;
            // file input 不受 React value tracker 影响，原生 change 即可触发 onChange
            input.dispatchEvent(new Event("change", {{ bubbles: true }}));
            await sleep(600);

            // rc-upload 接管后会重建 input（uid 变化）或清空已选文件，以此判断事件是否被消费
            const handled = !document.contains(input) || input.files.length === 0 || !input.value;
            return {{ success: true, message: "已投递到上传控件", matchedSelector, accept, handled }};
        }})()
        "#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_script_builds_file_from_data_url_and_dispatches_change() {
        let script = build_upload_image_script(
            &[".im-ui-upload-container input[type='file']"],
            "data:image/png;base64,AAAA",
            "hello.png",
        );

        assert!(script.contains(".im-ui-upload-container input[type='file']"));
        assert!(script.contains("new DataTransfer()"));
        assert!(script.contains("input.files = transfer.files"));
        assert!(script.contains("new Event(\"change\", { bubbles: true })"));
        assert!(script.contains("未找到图片上传输入框"));
        assert!(script.contains("const handled ="));
    }

    #[test]
    fn upload_script_escapes_filename_with_quotes() {
        let script = build_upload_image_script(
            &["input[type='file']"],
            "data:image/png;base64,AA",
            "a\"b.png",
        );

        assert!(script.contains(r#"const filename = "a\"b.png""#));
    }

    #[test]
    fn unwrap_cdp_remote_object_extracts_wrapped_values() {
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "boolean",
                "value": true
            }))
            .unwrap(),
            serde_json::json!(true)
        );
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "string",
                "value": "继续沟通"
            }))
            .unwrap(),
            serde_json::json!("继续沟通")
        );
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "object",
                "value": { "ok": true, "count": 2 }
            }))
            .unwrap(),
            serde_json::json!({ "ok": true, "count": 2 })
        );
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "object",
                "subtype": "null",
                "value": null
            }))
            .unwrap(),
            serde_json::Value::Null
        );
    }

    #[test]
    fn unwrap_cdp_remote_object_rejects_error_remote_objects() {
        let err = unwrap_cdp_remote_object(serde_json::json!({
            "type": "object",
            "subtype": "error",
            "className": "TypeError",
            "description": "TypeError: Cannot read properties of null"
        }))
        .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("TypeError"), "{message}");
        assert!(message.contains("Cannot read properties of null"), "{message}");

        let fallback_err = unwrap_cdp_remote_object(serde_json::json!({
            "subtype": "error"
        }))
        .unwrap_err();
        assert!(fallback_err.to_string().contains("JavaScriptError"));
    }

    #[test]
    fn unwrap_cdp_remote_object_returns_null_when_remote_object_has_no_value() {
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "undefined"
            }))
            .unwrap(),
            serde_json::Value::Null
        );
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "object",
                "subtype": "null"
            }))
            .unwrap(),
            serde_json::Value::Null
        );
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::json!({
                "type": "function",
                "className": "Function"
            }))
            .unwrap(),
            serde_json::Value::Null
        );
        assert_eq!(
            unwrap_cdp_remote_object(serde_json::Value::Null).unwrap(),
            serde_json::Value::Null
        );
    }
}
