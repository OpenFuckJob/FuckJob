use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::error::AppError;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CommandResult<T> {
    pub data: Option<T>,
    pub success: bool,
    pub error: Option<AppError>,
}

impl<T> CommandResult<T> {
    pub fn ok(data: T) -> Self {
        Self {
            data: Some(data),
            success: true,
            error: None,
        }
    }

    pub fn err(error: impl Into<AppError>) -> Self {
        Self {
            data: None,
            success: false,
            error: Some(error.into()),
        }
    }
}

pub(crate) fn validate_external_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("外部链接不能为空".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("外部链接包含非法控制字符".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "外部链接格式无效".to_string())?;
    let valid_scheme = matches!(parsed.scheme(), "http" | "https");
    let has_host = parsed.host_str().is_some_and(|host| !host.trim().is_empty());
    if !valid_scheme || !has_host {
        return Err("仅支持打开 http:// 或 https:// 外部链接".to_string());
    }
    Ok(parsed.into())
}

#[tauri::command]
pub fn open_external_url(app_handle: tauri::AppHandle, url: String) -> CommandResult<()> {
    let valid_url = match validate_external_url(&url) {
        Ok(valid) => valid,
        Err(error) => return CommandResult::err(AppError::validation(error)),
    };
    match tauri_plugin_opener::OpenerExt::opener(&app_handle).open_url(valid_url, None::<&str>) {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(
            AppError::internal("打开外部链接失败").with_detail(error.to_string()),
        ),
    }
}

const ALLOWED_EXPORT_TEXT_EXTENSIONS: &[&str] = &["ics", "json", "txt", "csv", "md"];

pub(crate) fn validate_export_text_path(raw: &str) -> Result<PathBuf, String> {
    if raw.contains('\0') {
        return Err("导出路径包含非法字符".to_string());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("导出路径不能为空".to_string());
    }
    let path = PathBuf::from(trimmed);
    if path.file_name().is_none() {
        return Err("导出路径必须指向有效文件".to_string());
    }
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("导出路径不能包含上级目录跳转 (..)".to_string());
    }
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    match ext.as_deref() {
        Some(ext) if ALLOWED_EXPORT_TEXT_EXTENSIONS.contains(&ext) => Ok(path),
        _ => Err("仅支持导出 .ics / .json / .txt / .csv / .md 文本文件".to_string()),
    }
}

#[tauri::command]
pub fn write_export_text_file(path: String, content: String) -> CommandResult<()> {
    let target = match validate_export_text_path(&path) {
        Ok(valid) => valid,
        Err(error) => return CommandResult::err(AppError::validation(error)),
    };
    match crate::storage::atomic::atomic_write(&target, content.as_bytes()) {
        Ok(()) => CommandResult::ok(()),
        Err(error) => CommandResult::err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{validate_external_url, CommandResult};
    use crate::error::{AppError, AppErrorCode};
    use serde_json::json;

    #[test]
    fn validate_external_url_accepts_http_and_https_with_host() {
        assert_eq!(
            validate_external_url("https://github.com/OpenFuckJob/FuckJob").unwrap(),
            "https://github.com/OpenFuckJob/FuckJob"
        );
        assert_eq!(
            validate_external_url("  http://example.com:8080/path?a=1#top  ").unwrap(),
            "http://example.com:8080/path?a=1#top"
        );
    }

    #[test]
    fn validate_external_url_rejects_dangerous_or_invalid_schemes() {
        for bad in [
            "",
            "   ",
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "ftp://example.com/file",
            "mailto:user@example.com",
            "about:blank",
            "http://",
            "https://",
            "https://example.com/a\nb",
            "not-a-url",
        ] {
            assert!(
                validate_external_url(bad).is_err(),
                "expected url to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn legacy_errors_are_serialized_as_structured_internal_errors() {
        let result = CommandResult::<()>::err("连接失败");

        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({
                "data": null,
                "success": false,
                "error": {
                    "code": "internal",
                    "message": "连接失败",
                },
            })
        );
    }

    #[test]
    fn command_payload_omits_internal_error_detail() {
        let result = CommandResult::<()>::err(
            AppError::provider("模型服务请求失败").with_detail("echoed-secret-body"),
        );
        let serialized = serde_json::to_string(&result).unwrap();

        assert!(!serialized.contains("detail"));
        assert!(!serialized.contains("echoed-secret-body"));
    }

    #[test]
    fn structured_errors_keep_their_code() {
        let result =
            CommandResult::<()>::err(AppError::new(AppErrorCode::Configuration, "请配置模型"));

        assert_eq!(result.error.unwrap().code, AppErrorCode::Configuration);
    }

    #[test]
    fn validate_export_text_path_accepts_allowed_extensions_case_insensitively() {
        for ok in [
            "calendar.ics",
            "/tmp/export/report.JSON",
            "notes/summary.Md",
            "jobs.CSV",
            "log.txt",
            "  /tmp/nested/offer.ICS  ",
        ] {
            assert!(
                super::validate_export_text_path(ok).is_ok(),
                "expected path to be allowed: {ok:?}"
            );
        }
    }

    #[test]
    fn validate_export_text_path_rejects_empty_nul_and_disallowed_extensions() {
        for bad in [
            "",
            "   ",
            "report.txt\0",
            "/tmp/a\0b.json",
            "no_extension",
            ".json",
            "/tmp/dir/",
            "script.sh",
            "payload.exe",
            "config.yaml",
            "index.html",
            "../secret.csv",
            "/tmp/../secret.md",
        ] {
            assert!(
                super::validate_export_text_path(bad).is_err(),
                "expected path to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn write_export_text_file_creates_parent_dirs_and_writes_utf8_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("calendar.ICS");
        let content = "BEGIN:VCALENDAR\r\nSUMMARY:一面 · 星辰科技\r\nEND:VCALENDAR\r\n";

        let res = super::write_export_text_file(
            target.to_string_lossy().to_string(),
            content.to_string(),
        );
        assert!(res.success, "expected write to succeed: {:?}", res.error);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), content);

        let rejected = super::write_export_text_file(
            dir.path().join("bad.exe").to_string_lossy().to_string(),
            "nope".to_string(),
        );
        assert!(!rejected.success);
        assert_eq!(rejected.error.unwrap().code, AppErrorCode::Validation);
    }
}
