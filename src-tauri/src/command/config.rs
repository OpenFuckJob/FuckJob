use crate::browser::{self, BrowserEnvStatus};
use crate::command::base::CommandResult;
use crate::config::{self, AppRuntimeConfig};

#[tauri::command]
pub fn load_app_config(app_handle: tauri::AppHandle) -> CommandResult<AppRuntimeConfig> {
    match config::load_app_config_inner(app_handle) {
        Ok(cfg) => CommandResult::ok(cfg),
        Err(err) => CommandResult::err(err),
    }
}

/// 保存配置，并把**落盘后**的那份交回前端。
///
/// 保存路径上会做迁移、夹取、补生成人格种子，落盘内容与提交内容并不相同。
/// 前端拿这个返回值刷新自己手里的配置，才不会带着旧值继续编辑
#[tauri::command]
pub fn save_app_config(
    app_handle: tauri::AppHandle,
    config: AppRuntimeConfig,
) -> CommandResult<AppRuntimeConfig> {
    match config::save_app_config_inner(app_handle, config) {
        Ok(saved) => CommandResult::ok(saved),
        Err(err) => CommandResult::err(err),
    }
}

#[tauri::command]
pub fn import_app_config(
    app_handle: tauri::AppHandle,
    path: String,
) -> CommandResult<AppRuntimeConfig> {
    match config::import_app_config_inner(app_handle, &path) {
        Ok(cfg) => CommandResult::ok(cfg),
        Err(err) => CommandResult::err(err),
    }
}

#[tauri::command]
pub fn export_app_config(path: String, config: AppRuntimeConfig) -> CommandResult<()> {
    match config::export_app_config_inner(&path, config) {
        Ok(()) => CommandResult::ok(()),
        Err(err) => CommandResult::err(err),
    }
}

#[tauri::command]
pub async fn parse_resume_pdf(path: String) -> CommandResult<String> {
    match tokio::task::spawn_blocking(move || config::parse_resume_pdf_inner(&path)).await {
        Ok(Ok(content)) => CommandResult::ok(content),
        Ok(Err(err)) => CommandResult::err(err),
        Err(join_err) => CommandResult::err(format!("解析 PDF 任务异常退出: {join_err}")),
    }
}

#[tauri::command]
pub fn check_browser_env(app_handle: tauri::AppHandle) -> CommandResult<BrowserEnvStatus> {
    match config::load_app_config_inner(app_handle) {
        Ok(cfg) => CommandResult::ok(browser::check_browser_env_status(&cfg.browser_config)),
        Err(err) => CommandResult::err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_resume_pdf;
    use std::fs;

    fn build_minimal_pdf(text: &str) -> Vec<u8> {
        let stream_body = format!("BT\n/F1 12 Tf\n72 720 Td\n({text}) Tj\nET\n");
        let obj1 = b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n";
        let obj2 = b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n";
        let obj3 = b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n";
        let obj4 = format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
            stream_body.len(),
            stream_body
        );
        let obj5 = b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n";

        let mut pdf = Vec::from(&b"%PDF-1.4\n"[..]);
        let mut offsets = Vec::new();
        for obj in [
            obj1.as_slice(),
            obj2.as_slice(),
            obj3.as_slice(),
            obj4.as_bytes(),
            obj5.as_slice(),
        ] {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n")
                .as_bytes(),
        );
        pdf
    }

    #[tokio::test]
    async fn parse_resume_pdf_command_extracts_valid_pdf_and_rejects_invalid_inputs() {
        let dir = tempfile::tempdir().unwrap();

        // T1-CF20-03: valid minimal PDF extracts non-empty UTF-8 text via spawn_blocking
        let valid_pdf = dir.path().join("resume.pdf");
        fs::write(&valid_pdf, build_minimal_pdf("OfferFlow Rust Resume")).unwrap();
        let ok_res = parse_resume_pdf(valid_pdf.to_string_lossy().to_string()).await;
        assert!(ok_res.success, "expected valid PDF parse, got {:?}", ok_res.error);
        let extracted = ok_res.data.unwrap();
        assert!(
            extracted.contains("OfferFlow") && extracted.contains("Resume"),
            "unexpected extracted text: {extracted}"
        );

        // Non-PDF extension rejected
        let txt_res = parse_resume_pdf(dir.path().join("not_a_pdf.txt").to_string_lossy().to_string()).await;
        assert!(!txt_res.success);
        assert_eq!(txt_res.error.unwrap().message, "请选择 PDF 格式的简历文件");

        // T2-CF20-01: .txt disguised as .pdf rejected cleanly
        let fake_pdf = dir.path().join("disguised.pdf");
        fs::write(&fake_pdf, b"plain text pretending to be pdf").unwrap();
        let fake_res = parse_resume_pdf(fake_pdf.to_string_lossy().to_string()).await;
        assert!(!fake_res.success);

        // Nonexistent .pdf rejected cleanly
        let missing_res = parse_resume_pdf(dir.path().join("missing.pdf").to_string_lossy().to_string()).await;
        assert!(!missing_res.success);

        // Oversized (> 25 MB) sparse .pdf rejected cleanly before loading into memory
        let huge_pdf = dir.path().join("huge.pdf");
        let file = fs::File::create(&huge_pdf).unwrap();
        file.set_len(crate::config::MAX_RESUME_PDF_BYTES + 1).unwrap();
        drop(file);
        let huge_res = parse_resume_pdf(huge_pdf.to_string_lossy().to_string()).await;
        assert!(!huge_res.success);
        assert!(huge_res.error.unwrap().message.contains("超过限制"));
    }
}
