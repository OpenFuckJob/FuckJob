use crate::dao::model::JobDetail;

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// 将原始平台标识（含 `job51` 别名及 `51job:` / `liepin:` ID 前缀）归一为标准平台键：
/// `"51job"` | `"liepin"` | `"boss"`。
pub fn normalize_platform(raw: &str) -> &'static str {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("51job")
        || trimmed.eq_ignore_ascii_case("job51")
        || starts_with_ignore_ascii_case(trimmed, "51job:")
    {
        "51job"
    } else if trimmed.eq_ignore_ascii_case("liepin")
        || starts_with_ignore_ascii_case(trimmed, "liepin:")
    {
        "liepin"
    } else {
        "boss"
    }
}

/// 根据 `JobDetail` 的 `platform` 字段与 `id` 前缀（兼容早期未显式写 `platform` 的记录）
/// 归一返回标准平台键：`"51job"` | `"liepin"` | `"boss"`。
pub fn normalize_job_platform(job: &JobDetail) -> &'static str {
    let platform = job.platform.trim();
    if platform.eq_ignore_ascii_case("51job")
        || platform.eq_ignore_ascii_case("job51")
        || starts_with_ignore_ascii_case(&job.id, "51job:")
    {
        "51job"
    } else if platform.eq_ignore_ascii_case("liepin")
        || starts_with_ignore_ascii_case(&job.id, "liepin:")
    {
        "liepin"
    } else {
        "boss"
    }
}

/// 返回标准平台的中文展示名。
pub fn platform_display_name(raw_platform: &str) -> &'static str {
    match normalize_platform(raw_platform) {
        "51job" => "前程无忧",
        "liepin" => "猎聘",
        _ => "BOSS 直聘",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(id: &str, platform: &str) -> JobDetail {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "platform": platform,
            "title": "Rust 工程师",
            "company_name": "星辰科技",
            "detail": "",
            "salary": "",
            "location": null,
            "is_reply": false,
            "is_send_resume": false,
            "created_at": "2026-12-01 10:00:00",
            "resume_sent_at": null,
            "updated_at": "2026-12-01 10:00:00"
        }))
        .expect("valid sample JobDetail")
    }

    #[test]
    fn normalizes_platform_strings_aliases_and_prefixes_safely() {
        assert_eq!(normalize_platform("51job"), "51job");
        assert_eq!(normalize_platform("51JOB"), "51job");
        assert_eq!(normalize_platform(" job51 "), "51job");
        assert_eq!(normalize_platform("51job:12345"), "51job");
        assert_eq!(normalize_platform("liepin"), "liepin");
        assert_eq!(normalize_platform("LIEPIN:98765"), "liepin");
        assert_eq!(normalize_platform("boss"), "boss");
        assert_eq!(normalize_platform(""), "boss");
        // Multi-byte UTF-8 input must never slice mid-char
        assert_eq!(normalize_platform("前程无忧"), "boss");
    }

    #[test]
    fn normalizes_job_platform_from_field_and_legacy_id_prefix() {
        assert_eq!(normalize_job_platform(&sample_job("abc", "boss")), "boss");
        assert_eq!(normalize_job_platform(&sample_job("abc", "LIEPIN")), "liepin");
        assert_eq!(normalize_job_platform(&sample_job("abc", "51JOB")), "51job");
        assert_eq!(normalize_job_platform(&sample_job("abc", "job51")), "51job");
        // Legacy records with default "boss" platform but prefixed ID
        assert_eq!(normalize_job_platform(&sample_job("51job:1001", "boss")), "51job");
        assert_eq!(normalize_job_platform(&sample_job("liepin:2002", "boss")), "liepin");
        assert_eq!(normalize_job_platform(&sample_job("liepin:2002", "")), "liepin");
    }

    #[test]
    fn formats_platform_display_names_consistently() {
        assert_eq!(platform_display_name("51job"), "前程无忧");
        assert_eq!(platform_display_name("job51"), "前程无忧");
        assert_eq!(platform_display_name("liepin"), "猎聘");
        assert_eq!(platform_display_name("boss"), "BOSS 直聘");
    }
}
