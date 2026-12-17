use std::{fs, path::Path};

pub const MAX_RESUME_PDF_BYTES: u64 = 25 * 1024 * 1024;

pub fn parse_resume_pdf_inner(path: &str) -> Result<String, String> {
    parse_resume_pdf_inner_with_limit(path, MAX_RESUME_PDF_BYTES)
}

pub(crate) fn parse_resume_pdf_inner_with_limit(
    path: &str,
    max_bytes: u64,
) -> Result<String, String> {
    use std::io::Read;

    let path = Path::new(path);
    let is_pdf = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"));

    if !is_pdf {
        return Err("请选择 PDF 格式的简历文件".to_string());
    }

    let meta = fs::metadata(path).map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("请选择有效的 PDF 简历文件".to_string());
    }
    if meta.len() > max_bytes {
        return Err(format!(
            "PDF 文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        ));
    }

    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "PDF 文件大小超过限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        ));
    }

    let content =
        kreuzberg::pdf::text::extract_text_from_pdf(&bytes).map_err(|error| error.to_string())?;

    Ok(content.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_resume_pdf_rejects_non_pdf_file() {
        let result = parse_resume_pdf_inner("/tmp/resume.txt");
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "请选择 PDF 格式的简历文件");
    }

    #[test]
    fn parse_resume_pdf_rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let pdf_path = dir.path().join("huge.pdf");
        let file = fs::File::create(&pdf_path).unwrap();
        file.set_len(MAX_RESUME_PDF_BYTES + 1).unwrap();
        drop(file);

        let result = parse_resume_pdf_inner(&pdf_path.to_string_lossy());
        assert!(result.is_err());
        assert!(
            result.as_ref().unwrap_err().contains("超过限制"),
            "unexpected error: {result:?}"
        );

        let small_path = dir.path().join("custom_limit.pdf");
        fs::write(&small_path, vec![b'x'; 2_048]).unwrap();
        let custom_err =
            parse_resume_pdf_inner_with_limit(&small_path.to_string_lossy(), 1_024).unwrap_err();
        assert!(custom_err.contains("超过限制"));
    }
}
