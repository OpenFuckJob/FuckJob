use serde::{Deserialize, Serialize};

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
}
