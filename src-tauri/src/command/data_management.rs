use crate::command::base::CommandResult;
use crate::dao::{
    analysis_dao, auto_reply_log_dao, chat_message_dao, company_history_dao, decision_audit_dao,
    job_detail_dao, llm_usage_dao, manual_review_dao, model::*, processed_job_dao,
    profile_snapshot_dao, store::BatchResult, sync_state_dao, task_history_dao,
};
use crate::storage::atomic::{atomic_write, atomic_write_with};
use crate::storage::migration::UserResumes;
use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tauri::Manager;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupStats {
    pub job_details_count: usize,
    pub chat_messages_count: usize,
    pub interview_analyses_count: usize,
    pub user_resumes_count: usize,
    #[serde(default)]
    pub job_profile_snapshots_count: usize,
    #[serde(default)]
    pub manual_reviews_count: usize,
    #[serde(default)]
    pub auto_reply_logs_count: usize,
    #[serde(default)]
    pub processed_job_ids_count: usize,
    #[serde(default)]
    pub company_history_count: usize,
    #[serde(default)]
    pub llm_usage_records_count: usize,
    #[serde(default)]
    pub decision_audit_records_count: usize,
    #[serde(default)]
    pub task_history_records_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportManifest {
    pub version: String,
    pub app_version: String,
    pub exported_at: String,
    pub stats: BackupStats,
    pub includes_config: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportResultStats {
    pub job_details_added: usize,
    pub job_details_updated: usize,
    pub chat_messages_added: usize,
    pub interview_analyses_added: usize,
    pub interview_analyses_updated: usize,
    pub user_resumes_added: usize,
    pub config_imported: bool,
    #[serde(default)]
    pub job_profile_snapshots_added: usize,
    #[serde(default)]
    pub job_profile_snapshots_updated: usize,
    #[serde(default)]
    pub manual_reviews_added: usize,
    #[serde(default)]
    pub manual_reviews_updated: usize,
    #[serde(default)]
    pub auto_reply_logs_added: usize,
    #[serde(default)]
    pub processed_job_ids_added: usize,
    #[serde(default)]
    pub company_history_added: usize,
    #[serde(default)]
    pub company_history_updated: usize,
    #[serde(default)]
    pub llm_usage_records_added: usize,
    #[serde(default)]
    pub llm_usage_records_updated: usize,
    #[serde(default)]
    pub decision_audit_records_added: usize,
    #[serde(default)]
    pub task_history_records_added: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportStrategy {
    Merge,
    Overwrite,
}

pub(crate) const MAX_BACKUP_ENTRY_BYTES: usize = 64 * 1024 * 1024;

fn user_resumes_path(data_dir: &Path) -> PathBuf {
    data_dir.join("data").join("user_resumes.json")
}

trait BackupStoreOps {
    fn list_jobs(&self) -> Result<Vec<JobDetail>>;
    fn list_chats(&self) -> Result<Vec<ChatMessageRecord>>;
    fn list_analyses(&self) -> Result<Vec<InterviewJobAnalysis>>;
    fn list_snapshots(&self) -> Result<Vec<JobProfileSnapshot>>;
    fn export_sync_state(&self) -> Result<sync_state_dao::SyncStateFile>;
    fn list_manual_reviews(&self) -> Result<Vec<ManualReviewRecord>>;
    fn list_auto_reply_logs(&self) -> Result<Vec<AutoReplyLogRecord>>;
    fn list_processed_jobs(&self) -> Result<Vec<processed_job_dao::ProcessedJobId>>;
    fn list_company_history(&self) -> Result<Vec<company_history_dao::CompanyHistoryRecord>>;
    fn list_llm_usage(&self) -> Result<Vec<llm_usage_dao::LlmUsageRecord>>;
    fn list_decision_audit(&self) -> Result<Vec<decision_audit_dao::DecisionAuditRecord>>;
    fn list_task_history(&self) -> Result<Vec<task_history_dao::TaskRunRecord>>;

    fn clear_caches(&self) {}

    fn replace_jobs(&self, items: Vec<JobDetail>) -> Result<()>;
    fn merge_jobs(&self, items: Vec<JobDetail>) -> Result<BatchResult>;
    fn replace_chats(&self, items: Vec<ChatMessageRecord>) -> Result<()>;
    fn insert_new_chats(&self, items: Vec<ChatMessageRecord>) -> Result<usize>;
    fn replace_analyses(&self, items: Vec<InterviewJobAnalysis>) -> Result<()>;
    fn merge_analyses(&self, items: Vec<InterviewJobAnalysis>) -> Result<BatchResult>;
    fn replace_snapshots(&self, items: Vec<JobProfileSnapshot>) -> Result<()>;
    fn merge_snapshots(&self, items: Vec<JobProfileSnapshot>) -> Result<BatchResult>;
    fn replace_sync_state(&self, state: sync_state_dao::SyncStateFile) -> Result<()>;
    fn merge_sync_state(&self, state: sync_state_dao::SyncStateFile) -> Result<usize>;
    fn replace_manual_reviews(&self, items: Vec<ManualReviewRecord>) -> Result<()>;
    fn merge_manual_reviews(&self, items: Vec<ManualReviewRecord>) -> Result<BatchResult>;
    fn replace_auto_reply_logs(&self, items: Vec<AutoReplyLogRecord>) -> Result<()>;
    fn insert_new_auto_reply_logs(&self, items: Vec<AutoReplyLogRecord>) -> Result<usize>;
    fn replace_processed_jobs(&self, items: Vec<processed_job_dao::ProcessedJobId>) -> Result<()>;
    fn insert_new_processed_jobs(
        &self,
        items: Vec<processed_job_dao::ProcessedJobId>,
    ) -> Result<usize>;
    fn replace_company_history(
        &self,
        items: Vec<company_history_dao::CompanyHistoryRecord>,
    ) -> Result<()>;
    fn merge_company_history(
        &self,
        items: Vec<company_history_dao::CompanyHistoryRecord>,
    ) -> Result<BatchResult>;
    fn replace_llm_usage(&self, items: Vec<llm_usage_dao::LlmUsageRecord>) -> Result<()>;
    fn merge_llm_usage(&self, items: Vec<llm_usage_dao::LlmUsageRecord>) -> Result<BatchResult>;
    fn replace_decision_audit(
        &self,
        items: Vec<decision_audit_dao::DecisionAuditRecord>,
    ) -> Result<()>;
    fn merge_decision_audit(
        &self,
        items: Vec<decision_audit_dao::DecisionAuditRecord>,
    ) -> Result<usize>;
    fn replace_task_history(&self, items: Vec<task_history_dao::TaskRunRecord>) -> Result<()>;
    fn merge_task_history(&self, items: Vec<task_history_dao::TaskRunRecord>) -> Result<usize>;
}

struct GlobalDaoOps;

impl BackupStoreOps for GlobalDaoOps {
    fn list_jobs(&self) -> Result<Vec<JobDetail>> {
        job_detail_dao::list().context("读取岗位数据 (job_details.json) 失败")
    }
    fn list_chats(&self) -> Result<Vec<ChatMessageRecord>> {
        chat_message_dao::list().context("读取聊天记录 (chat_messages.json) 失败")
    }
    fn list_analyses(&self) -> Result<Vec<InterviewJobAnalysis>> {
        analysis_dao::list().context("读取岗位分析 (interview_analyses.json) 失败")
    }
    fn list_snapshots(&self) -> Result<Vec<JobProfileSnapshot>> {
        profile_snapshot_dao::list().context("读取求职方案快照 (job_profile_snapshots.json) 失败")
    }
    fn export_sync_state(&self) -> Result<sync_state_dao::SyncStateFile> {
        sync_state_dao::export_state_checked().context("读取同步状态 (sync_state.json) 失败")
    }
    fn list_manual_reviews(&self) -> Result<Vec<ManualReviewRecord>> {
        manual_review_dao::list().context("读取待人工处理记录 (manual_review.json) 失败")
    }
    fn list_auto_reply_logs(&self) -> Result<Vec<AutoReplyLogRecord>> {
        auto_reply_log_dao::list().context("读取自动回复流水 (auto_reply_log.json) 失败")
    }
    fn list_processed_jobs(&self) -> Result<Vec<processed_job_dao::ProcessedJobId>> {
        processed_job_dao::list().context("读取已处理岗位记录 (processed_job_ids.json) 失败")
    }
    fn list_company_history(&self) -> Result<Vec<company_history_dao::CompanyHistoryRecord>> {
        company_history_dao::list().context("读取公司冷却台账 (company_history.json) 失败")
    }
    fn list_llm_usage(&self) -> Result<Vec<llm_usage_dao::LlmUsageRecord>> {
        llm_usage_dao::list().context("读取大模型用量账本 (llm_usage_ledger.json) 失败")
    }
    fn list_decision_audit(&self) -> Result<Vec<decision_audit_dao::DecisionAuditRecord>> {
        decision_audit_dao::list_all().context("读取决策审计记录 (decision_audit.json) 失败")
    }
    fn list_task_history(&self) -> Result<Vec<task_history_dao::TaskRunRecord>> {
        task_history_dao::list_all().context("读取任务运行历史 (task_history.json) 失败")
    }

    fn replace_jobs(&self, items: Vec<JobDetail>) -> Result<()> {
        job_detail_dao::replace_all(items)
    }
    fn merge_jobs(&self, items: Vec<JobDetail>) -> Result<BatchResult> {
        job_detail_dao::batch_upsert(items, |existing, incoming| {
            incoming.updated_at >= existing.updated_at
        })
    }
    fn replace_chats(&self, items: Vec<ChatMessageRecord>) -> Result<()> {
        chat_message_dao::replace_all(items)
    }
    fn insert_new_chats(&self, items: Vec<ChatMessageRecord>) -> Result<usize> {
        chat_message_dao::batch_insert_new(items)
    }
    fn replace_analyses(&self, items: Vec<InterviewJobAnalysis>) -> Result<()> {
        analysis_dao::replace_all(items)
    }
    fn merge_analyses(&self, items: Vec<InterviewJobAnalysis>) -> Result<BatchResult> {
        analysis_dao::batch_upsert(items, |existing, incoming| {
            incoming.analyzed_at >= existing.analyzed_at
        })
    }
    fn replace_snapshots(&self, items: Vec<JobProfileSnapshot>) -> Result<()> {
        profile_snapshot_dao::replace_all(items)
    }
    fn merge_snapshots(&self, items: Vec<JobProfileSnapshot>) -> Result<BatchResult> {
        profile_snapshot_dao::batch_upsert(items)
    }
    fn replace_sync_state(&self, state: sync_state_dao::SyncStateFile) -> Result<()> {
        sync_state_dao::replace_state(state)
    }
    fn merge_sync_state(&self, state: sync_state_dao::SyncStateFile) -> Result<usize> {
        sync_state_dao::merge_state(state)
    }
    fn replace_manual_reviews(&self, items: Vec<ManualReviewRecord>) -> Result<()> {
        manual_review_dao::replace_all(items)
    }
    fn merge_manual_reviews(&self, items: Vec<ManualReviewRecord>) -> Result<BatchResult> {
        manual_review_dao::batch_upsert(items, |existing, incoming| {
            incoming.updated_at >= existing.updated_at
        })
    }
    fn replace_auto_reply_logs(&self, items: Vec<AutoReplyLogRecord>) -> Result<()> {
        auto_reply_log_dao::replace_all(items)
    }
    fn insert_new_auto_reply_logs(&self, items: Vec<AutoReplyLogRecord>) -> Result<usize> {
        auto_reply_log_dao::batch_insert_new(items)
    }
    fn replace_processed_jobs(&self, items: Vec<processed_job_dao::ProcessedJobId>) -> Result<()> {
        processed_job_dao::replace_all(items)
    }
    fn insert_new_processed_jobs(
        &self,
        items: Vec<processed_job_dao::ProcessedJobId>,
    ) -> Result<usize> {
        processed_job_dao::batch_insert_new(items)
    }
    fn replace_company_history(
        &self,
        items: Vec<company_history_dao::CompanyHistoryRecord>,
    ) -> Result<()> {
        company_history_dao::replace_all(items)
    }
    fn merge_company_history(
        &self,
        items: Vec<company_history_dao::CompanyHistoryRecord>,
    ) -> Result<BatchResult> {
        company_history_dao::batch_upsert(items, |existing, incoming| {
            let existing_ts = existing.greeted_at.max(existing.rejected_at.unwrap_or(0));
            let incoming_ts = incoming.greeted_at.max(incoming.rejected_at.unwrap_or(0));
            incoming_ts > existing_ts
                || (existing.rejected_at.is_none() && incoming.rejected_at.is_some())
        })
    }
    fn replace_llm_usage(&self, items: Vec<llm_usage_dao::LlmUsageRecord>) -> Result<()> {
        llm_usage_dao::replace_all(items)
    }
    fn merge_llm_usage(&self, items: Vec<llm_usage_dao::LlmUsageRecord>) -> Result<BatchResult> {
        llm_usage_dao::batch_upsert_records(items)
    }
    fn replace_decision_audit(
        &self,
        items: Vec<decision_audit_dao::DecisionAuditRecord>,
    ) -> Result<()> {
        decision_audit_dao::replace_all(items)
    }
    fn merge_decision_audit(
        &self,
        items: Vec<decision_audit_dao::DecisionAuditRecord>,
    ) -> Result<usize> {
        decision_audit_dao::merge_records(items)
    }
    fn replace_task_history(&self, items: Vec<task_history_dao::TaskRunRecord>) -> Result<()> {
        task_history_dao::replace_all(items)
    }
    fn merge_task_history(&self, items: Vec<task_history_dao::TaskRunRecord>) -> Result<usize> {
        task_history_dao::merge_records(items)
    }
}

#[tauri::command]
pub async fn export_data_bundle(
    app_handle: tauri::AppHandle,
    path: String,
    include_config: bool,
) -> CommandResult<ExportManifest> {
    match tokio::task::spawn_blocking(move || {
        export_data_bundle_inner(&app_handle, &path, include_config)
    })
    .await
    {
        Ok(Ok(manifest)) => CommandResult::ok(manifest),
        Ok(Err(err)) => CommandResult::err(err),
        Err(join_err) => CommandResult::err(format!("导出数据备份任务异常退出: {join_err}")),
    }
}

fn validate_export_bundle_path(target_path: &str) -> Result<PathBuf> {
    if target_path.contains('\0') {
        anyhow::bail!("导出路径包含非法字符");
    }
    let trimmed = target_path.trim();
    if trimmed.is_empty() {
        anyhow::bail!("导出路径不能为空");
    }
    let path = PathBuf::from(trimmed);
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        anyhow::bail!("导出路径不能包含上级目录跳转 (..)");
    }
    if path.file_name().is_none() {
        anyhow::bail!("导出路径必须指定文件名");
    }
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("zip" | "fjbackup")) {
        anyhow::bail!("导出备份文件仅支持 .zip 或 .fjbackup 扩展名");
    }
    Ok(path)
}

fn sanitize_config_yaml_for_export(raw_yaml: &str) -> Result<String> {
    let mut value: serde_yaml::Value =
        serde_yaml::from_str(raw_yaml).context("解析待导出的应用配置 (config.yaml) 失败")?;
    if let Some(root) = value.as_mapping_mut() {
        let notif_key = serde_yaml::Value::String("notification_config".to_string());
        if let Some(notif) = root.get_mut(&notif_key).and_then(|v| v.as_mapping_mut()) {
            let webhook_key = serde_yaml::Value::String("webhook_url".to_string());
            if notif.contains_key(&webhook_key) {
                notif.insert(webhook_key, serde_yaml::Value::String(String::new()));
            }
        }
        let llm_key = serde_yaml::Value::String("llm_config".to_string());
        if let Some(llm) = root.get_mut(&llm_key).and_then(|v| v.as_mapping_mut()) {
            llm.remove(serde_yaml::Value::String("api_key".to_string()));
        }
    }
    serde_yaml::to_string(&value).context("序列化脱敏后的应用配置失败")
}

fn export_data_bundle_inner(
    app_handle: &tauri::AppHandle,
    target_path: &str,
    include_config: bool,
) -> Result<ExportManifest> {
    let _validated_target = validate_export_bundle_path(target_path)?;
    let data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| anyhow::anyhow!("无法获取 app_data_dir: {}", e))?;

    let _exclusive = crate::storage::write_lock();
    let config_content = if include_config {
        match crate::config::config_path(app_handle) {
            Ok(cfg_path) if cfg_path.exists() => Some(
                fs::read_to_string(&cfg_path)
                    .with_context(|| format!("读取应用配置失败：{}", cfg_path.display()))?,
            ),
            Ok(_) => None,
            Err(err) => return Err(anyhow::anyhow!("定位应用配置失败：{}", err)),
        }
    } else {
        None
    };

    export_bundle_with_ops(&GlobalDaoOps, &data_dir, target_path, config_content)
}

fn export_bundle_with_ops(
    ops: &impl BackupStoreOps,
    data_dir: &Path,
    target_path: &str,
    config_content: Option<String>,
) -> Result<ExportManifest> {
    let validated_target = validate_export_bundle_path(target_path)?;
    let sanitized_config = config_content
        .as_deref()
        .map(sanitize_config_yaml_for_export)
        .transpose()?;

    let _exclusive = crate::storage::write_lock();

    let jobs = ops.list_jobs()?;
    let chats = ops.list_chats()?;
    let analyses = ops.list_analyses()?;
    let profile_snapshots = ops.list_snapshots()?;
    let sync_state = ops.export_sync_state()?;
    let manual_reviews = ops.list_manual_reviews()?;
    let auto_reply_logs = ops.list_auto_reply_logs()?;
    let processed_jobs = ops.list_processed_jobs()?;
    let company_history = ops.list_company_history()?;
    let llm_usage = ops.list_llm_usage()?;
    let decision_audit = ops.list_decision_audit()?;
    let task_history = ops.list_task_history()?;

    let user_resumes_file = user_resumes_path(data_dir);
    let (user_resumes_content, user_resumes_count) = if user_resumes_file.exists() {
        let raw = fs::read_to_string(&user_resumes_file)
            .with_context(|| format!("读取简历数据失败：{}", user_resumes_file.display()))?;
        if raw.trim().is_empty() {
            ("{}".to_string(), 0)
        } else {
            let parsed: UserResumes = serde_json::from_str(&raw)
                .with_context(|| format!("解析简历数据失败：{}", user_resumes_file.display()))?;
            (raw, parsed.len())
        }
    } else {
        ("{}".to_string(), 0)
    };

    let stats = BackupStats {
        job_details_count: jobs.len(),
        chat_messages_count: chats.len(),
        interview_analyses_count: analyses.len(),
        user_resumes_count,
        job_profile_snapshots_count: profile_snapshots.len(),
        manual_reviews_count: manual_reviews.len(),
        auto_reply_logs_count: auto_reply_logs.len(),
        processed_job_ids_count: processed_jobs.len(),
        company_history_count: company_history.len(),
        llm_usage_records_count: llm_usage.len(),
        decision_audit_records_count: decision_audit.len(),
        task_history_records_count: task_history.len(),
    };

    let manifest = ExportManifest {
        version: "1.0".to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        exported_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        stats,
        includes_config: sanitized_config.is_some(),
    };

    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    let jobs_bytes = serde_json::to_vec_pretty(&jobs)?;
    let chats_bytes = serde_json::to_vec_pretty(&chats)?;
    let analyses_bytes = serde_json::to_vec_pretty(&analyses)?;
    let snapshots_bytes = serde_json::to_vec_pretty(&profile_snapshots)?;
    let sync_state_bytes = serde_json::to_vec_pretty(&sync_state)?;
    let manual_reviews_bytes = serde_json::to_vec_pretty(&manual_reviews)?;
    let auto_reply_bytes = serde_json::to_vec_pretty(&auto_reply_logs)?;
    let processed_jobs_bytes = serde_json::to_vec_pretty(&processed_jobs)?;
    let company_history_bytes = serde_json::to_vec_pretty(&company_history)?;
    let llm_usage_bytes = serde_json::to_vec_pretty(&llm_usage)?;
    let decision_audit_bytes = serde_json::to_vec_pretty(&decision_audit)?;
    let task_history_bytes = serde_json::to_vec_pretty(&task_history)?;

    atomic_write_with(&validated_target, |temp_file| {
        let mut zip = ZipWriter::new(temp_file);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        let write_entry =
            |zip: &mut ZipWriter<&mut File>, name: &str, bytes: &[u8]| -> std::io::Result<()> {
                zip.start_file(name, options)
                    .map_err(std::io::Error::other)?;
                zip.write_all(bytes)
            };

        write_entry(&mut zip, "manifest.json", &manifest_bytes)?;
        write_entry(&mut zip, "data/job_details.json", &jobs_bytes)?;
        write_entry(&mut zip, "data/chat_messages.json", &chats_bytes)?;
        write_entry(&mut zip, "data/interview_analyses.json", &analyses_bytes)?;
        write_entry(
            &mut zip,
            "data/job_profile_snapshots.json",
            &snapshots_bytes,
        )?;
        write_entry(&mut zip, "data/sync_state.json", &sync_state_bytes)?;
        write_entry(&mut zip, "data/manual_review.json", &manual_reviews_bytes)?;
        write_entry(&mut zip, "data/auto_reply_log.json", &auto_reply_bytes)?;
        write_entry(&mut zip, "data/processed_job_ids.json", &processed_jobs_bytes)?;
        write_entry(&mut zip, "data/company_history.json", &company_history_bytes)?;
        write_entry(&mut zip, "data/llm_usage_ledger.json", &llm_usage_bytes)?;
        write_entry(&mut zip, "data/decision_audit.json", &decision_audit_bytes)?;
        write_entry(&mut zip, "data/task_history.json", &task_history_bytes)?;
        write_entry(
            &mut zip,
            "data/user_resumes.json",
            user_resumes_content.as_bytes(),
        )?;

        if let Some(ref cfg_content) = sanitized_config {
            write_entry(&mut zip, "config.yaml", cfg_content.as_bytes())?;
        }

        zip.finish().map(|_| ()).map_err(std::io::Error::other)
    })
    .context("无法安全写入导出备份文件")?;

    Ok(manifest)
}

#[tauri::command]
pub async fn inspect_data_bundle(path: String) -> CommandResult<ExportManifest> {
    match tokio::task::spawn_blocking(move || inspect_data_bundle_inner(&path)).await {
        Ok(Ok(manifest)) => CommandResult::ok(manifest),
        Ok(Err(err)) => CommandResult::err(err),
        Err(join_err) => CommandResult::err(format!("读取备份信息任务异常退出: {join_err}")),
    }
}

fn read_zip_entry_bounded(
    file: &mut zip::read::ZipFile<'_>,
    name: &str,
    max_bytes: usize,
) -> Result<String> {
    if file.size() > max_bytes as u64 {
        anyhow::bail!(
            "备份条目 {name} 超过大小限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        );
    }
    let mut buf = Vec::new();
    file.by_ref()
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .with_context(|| format!("读取备份条目 {name} 失败"))?;
    if buf.len() > max_bytes {
        anyhow::bail!(
            "备份条目 {name} 解压后超过大小限制（最大 {} MB）",
            max_bytes / (1024 * 1024)
        );
    }
    String::from_utf8(buf).with_context(|| format!("备份条目 {name} 不是有效的 UTF-8 文本"))
}

fn inspect_data_bundle_inner(archive_path: &str) -> Result<ExportManifest> {
    let file = File::open(archive_path).context("无法打开备份归档文件")?;
    let mut zip = ZipArchive::new(file).context("无效的备份压缩包格式")?;

    let mut manifest_file = zip
        .by_name("manifest.json")
        .context("备份包缺少 manifest.json")?;
    let content = read_zip_entry_bounded(&mut manifest_file, "manifest.json", MAX_BACKUP_ENTRY_BYTES)?;

    let manifest: ExportManifest = serde_json::from_str(&content).context("解析备份元数据失败")?;
    Ok(manifest)
}

#[tauri::command]
pub async fn import_data_bundle(
    app_handle: tauri::AppHandle,
    path: String,
    strategy: ImportStrategy,
    import_config: bool,
) -> CommandResult<ImportResultStats> {
    match tokio::task::spawn_blocking(move || {
        import_data_bundle_inner(&app_handle, &path, strategy, import_config)
    })
    .await
    {
        Ok(Ok(stats)) => CommandResult::ok(stats),
        Ok(Err(err)) => CommandResult::err(err),
        Err(join_err) => CommandResult::err(format!("导入数据备份任务异常退出: {join_err}")),
    }
}

fn read_optional_zip_entry(zip: &mut ZipArchive<File>, name: &str) -> Result<Option<String>> {
    match zip.by_name(name) {
        Ok(mut file) => Ok(Some(read_zip_entry_bounded(
            &mut file,
            name,
            MAX_BACKUP_ENTRY_BYTES,
        )?)),
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("打开备份条目 {name} 失败")),
    }
}

enum StoreSnapshot<T> {
    Items(Vec<T>),
    RawFile {
        path: PathBuf,
        bytes: Option<Vec<u8>>,
    },
}

enum SyncStateSnapshot {
    State(sync_state_dao::SyncStateFile),
    RawFile {
        path: PathBuf,
        bytes: Option<Vec<u8>>,
    },
}

struct PreImportSnapshot {
    jobs: StoreSnapshot<JobDetail>,
    chats: StoreSnapshot<ChatMessageRecord>,
    analyses: StoreSnapshot<InterviewJobAnalysis>,
    snapshots: StoreSnapshot<JobProfileSnapshot>,
    sync_state: SyncStateSnapshot,
    manual_reviews: StoreSnapshot<ManualReviewRecord>,
    auto_reply_logs: StoreSnapshot<AutoReplyLogRecord>,
    processed_jobs: StoreSnapshot<processed_job_dao::ProcessedJobId>,
    company_history: StoreSnapshot<company_history_dao::CompanyHistoryRecord>,
    llm_usage: StoreSnapshot<llm_usage_dao::LlmUsageRecord>,
    decision_audit: StoreSnapshot<decision_audit_dao::DecisionAuditRecord>,
    task_history: StoreSnapshot<task_history_dao::TaskRunRecord>,
    user_resumes_path: PathBuf,
    user_resumes_bytes: Option<Vec<u8>>,
    app_config_backup: Option<(PathBuf, Option<Vec<u8>>)>,
}

fn read_optional_raw_file(path: &Path) -> Result<Option<Vec<u8>>> {
    if !path.exists() {
        return Ok(None);
    }
    fs::read(path)
        .map(Some)
        .with_context(|| format!("预备份文件失败：{}", path.display()))
}

fn restore_raw_file(path: &Path, bytes: &Option<Vec<u8>>) -> Result<()> {
    match bytes {
        Some(raw) => atomic_write(path, raw)
            .map_err(anyhow::Error::from)
            .with_context(|| format!("回滚文件失败：{}", path.display())),
        None => {
            if path.exists() {
                fs::remove_file(path)
                    .with_context(|| format!("清理回滚前新增文件失败：{}", path.display()))?;
            }
            Ok(())
        }
    }
}

fn capture_store_snapshot<T, F>(
    strategy: &ImportStrategy,
    file_path: PathBuf,
    load: F,
) -> Result<StoreSnapshot<T>>
where
    F: FnOnce() -> Result<Vec<T>>,
{
    match load() {
        Ok(items) => Ok(StoreSnapshot::Items(items)),
        Err(_err) if matches!(strategy, ImportStrategy::Overwrite) => {
            let bytes = read_optional_raw_file(&file_path)?;
            Ok(StoreSnapshot::RawFile {
                path: file_path,
                bytes,
            })
        }
        Err(err) => Err(err),
    }
}

fn restore_store_snapshot<T, F>(snapshot: StoreSnapshot<T>, replace: F) -> Result<()>
where
    F: FnOnce(Vec<T>) -> Result<()>,
{
    match snapshot {
        StoreSnapshot::Items(items) => replace(items),
        StoreSnapshot::RawFile { path, bytes } => restore_raw_file(&path, &bytes),
    }
}

impl PreImportSnapshot {
    fn capture(
        ops: &impl BackupStoreOps,
        data_dir: &Path,
        config_file_path: Option<&Path>,
        strategy: &ImportStrategy,
    ) -> Result<Self> {
        let store_dir = data_dir.join("data");
        let sync_state = match ops.export_sync_state() {
            Ok(state) => SyncStateSnapshot::State(state),
            Err(_err) if matches!(strategy, ImportStrategy::Overwrite) => {
                let path = store_dir.join("sync_state.json");
                let bytes = read_optional_raw_file(&path)?;
                SyncStateSnapshot::RawFile { path, bytes }
            }
            Err(err) => return Err(err),
        };
        let user_resumes_file = user_resumes_path(data_dir);
        let user_resumes_bytes = read_optional_raw_file(&user_resumes_file)?;
        let app_config_backup = match config_file_path {
            Some(path) => Some((path.to_path_buf(), read_optional_raw_file(path)?)),
            None => None,
        };

        Ok(Self {
            jobs: capture_store_snapshot(strategy, store_dir.join("job_details.json"), || {
                ops.list_jobs()
            })?,
            chats: capture_store_snapshot(strategy, store_dir.join("chat_messages.json"), || {
                ops.list_chats()
            })?,
            analyses: capture_store_snapshot(
                strategy,
                store_dir.join("interview_analyses.json"),
                || ops.list_analyses(),
            )?,
            snapshots: capture_store_snapshot(
                strategy,
                store_dir.join("job_profile_snapshots.json"),
                || ops.list_snapshots(),
            )?,
            sync_state,
            manual_reviews: capture_store_snapshot(
                strategy,
                store_dir.join("manual_review.json"),
                || ops.list_manual_reviews(),
            )?,
            auto_reply_logs: capture_store_snapshot(
                strategy,
                store_dir.join("auto_reply_log.json"),
                || ops.list_auto_reply_logs(),
            )?,
            processed_jobs: capture_store_snapshot(
                strategy,
                store_dir.join("processed_job_ids.json"),
                || ops.list_processed_jobs(),
            )?,
            company_history: capture_store_snapshot(
                strategy,
                store_dir.join("company_history.json"),
                || ops.list_company_history(),
            )?,
            llm_usage: capture_store_snapshot(
                strategy,
                store_dir.join("llm_usage_ledger.json"),
                || ops.list_llm_usage(),
            )?,
            decision_audit: capture_store_snapshot(
                strategy,
                store_dir.join("decision_audit.json"),
                || ops.list_decision_audit(),
            )?,
            task_history: capture_store_snapshot(
                strategy,
                store_dir.join("task_history.json"),
                || ops.list_task_history(),
            )?,
            user_resumes_path: user_resumes_file,
            user_resumes_bytes,
            app_config_backup,
        })
    }

    fn restore(self, ops: &impl BackupStoreOps) -> Vec<String> {
        let mut failures = Vec::new();
        let mut record = |label: &str, result: Result<()>| {
            if let Err(err) = result {
                failures.push(format!("{label}: {err}"));
            }
        };

        record(
            "job_details",
            restore_store_snapshot(self.jobs, |items| ops.replace_jobs(items)),
        );
        record(
            "chat_messages",
            restore_store_snapshot(self.chats, |items| ops.replace_chats(items)),
        );
        record(
            "interview_analyses",
            restore_store_snapshot(self.analyses, |items| ops.replace_analyses(items)),
        );
        record(
            "job_profile_snapshots",
            restore_store_snapshot(self.snapshots, |items| ops.replace_snapshots(items)),
        );
        record(
            "sync_state",
            match self.sync_state {
                SyncStateSnapshot::State(state) => ops.replace_sync_state(state),
                SyncStateSnapshot::RawFile { path, bytes } => restore_raw_file(&path, &bytes),
            },
        );
        record(
            "manual_review",
            restore_store_snapshot(self.manual_reviews, |items| ops.replace_manual_reviews(items)),
        );
        record(
            "auto_reply_log",
            restore_store_snapshot(self.auto_reply_logs, |items| {
                ops.replace_auto_reply_logs(items)
            }),
        );
        record(
            "processed_job_ids",
            restore_store_snapshot(self.processed_jobs, |items| ops.replace_processed_jobs(items)),
        );
        record(
            "company_history",
            restore_store_snapshot(self.company_history, |items| {
                ops.replace_company_history(items)
            }),
        );
        record(
            "llm_usage_ledger",
            restore_store_snapshot(self.llm_usage, |items| ops.replace_llm_usage(items)),
        );
        record(
            "decision_audit",
            restore_store_snapshot(self.decision_audit, |items| ops.replace_decision_audit(items)),
        );
        record(
            "task_history",
            restore_store_snapshot(self.task_history, |items| ops.replace_task_history(items)),
        );
        record(
            "user_resumes",
            restore_raw_file(&self.user_resumes_path, &self.user_resumes_bytes),
        );
        if let Some((cfg_path, cfg_bytes)) = self.app_config_backup {
            record("app_config", restore_raw_file(&cfg_path, &cfg_bytes));
            crate::config::invalidate_config_cache();
        }

        ops.clear_caches();
        failures
    }
}

fn import_data_bundle_inner(
    app_handle: &tauri::AppHandle,
    archive_path: &str,
    strategy: ImportStrategy,
    import_config: bool,
) -> Result<ImportResultStats> {
    let data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| anyhow::anyhow!("无法获取 app_data_dir: {}", e))?;
    let config_file_path = crate::config::config_path(app_handle).ok();

    import_bundle_with_ops_inner(
        &GlobalDaoOps,
        &data_dir,
        config_file_path.as_deref(),
        archive_path,
        strategy,
        import_config,
        |cfg| {
            crate::config::ensure_browser_user_data_dir(app_handle, cfg)
                .context("修复浏览器数据目录失败")?;
            crate::config::ensure_browser_exe_path(cfg);
            Ok(())
        },
        |cfg| {
            crate::config::save_app_config_inner(app_handle.clone(), cfg)
                .context("导入应用配置失败")?;
            Ok(())
        },
    )
}

#[cfg(test)]
fn import_bundle_with_ops<F>(
    ops: &impl BackupStoreOps,
    data_dir: &Path,
    archive_path: &str,
    strategy: ImportStrategy,
    import_config: bool,
    save_config: F,
) -> Result<ImportResultStats>
where
    F: FnOnce(crate::config::AppRuntimeConfig) -> Result<()>,
{
    import_bundle_with_ops_inner(
        ops,
        data_dir,
        None,
        archive_path,
        strategy,
        import_config,
        |_| Ok(()),
        save_config,
    )
}

#[allow(clippy::too_many_arguments)]
fn import_bundle_with_ops_inner<P, F>(
    ops: &impl BackupStoreOps,
    data_dir: &Path,
    config_file_path: Option<&Path>,
    archive_path: &str,
    strategy: ImportStrategy,
    import_config: bool,
    prepare_config: P,
    save_config: F,
) -> Result<ImportResultStats>
where
    P: FnOnce(&mut crate::config::AppRuntimeConfig) -> Result<()>,
    F: FnOnce(crate::config::AppRuntimeConfig) -> Result<()>,
{
    let file = File::open(archive_path).context("无法打开备份归档文件")?;
    let mut zip = ZipArchive::new(file).context("无效的备份压缩包格式")?;

    // 先完成所有条目的解析与校验，任一文件损坏即立刻中止，避免半覆盖本地数据
    let incoming_jobs = read_optional_zip_entry(&mut zip, "data/job_details.json")?
        .map(|content| {
            serde_json::from_str::<Vec<JobDetail>>(&content)
                .context("解析备份中的岗位数据 (job_details.json) 失败")
        })
        .transpose()?;
    let incoming_chats = read_optional_zip_entry(&mut zip, "data/chat_messages.json")?
        .map(|content| {
            serde_json::from_str::<Vec<ChatMessageRecord>>(&content)
                .context("解析备份中的聊天记录 (chat_messages.json) 失败")
        })
        .transpose()?;
    let incoming_analyses = read_optional_zip_entry(&mut zip, "data/interview_analyses.json")?
        .map(|content| {
            serde_json::from_str::<Vec<InterviewJobAnalysis>>(&content)
                .context("解析备份中的岗位分析 (interview_analyses.json) 失败")
        })
        .transpose()?;
    let incoming_snapshots = read_optional_zip_entry(&mut zip, "data/job_profile_snapshots.json")?
        .map(|content| {
            serde_json::from_str::<Vec<JobProfileSnapshot>>(&content)
                .context("解析备份中的求职方案快照 (job_profile_snapshots.json) 失败")
        })
        .transpose()?;
    let incoming_sync_state = read_optional_zip_entry(&mut zip, "data/sync_state.json")?
        .map(|content| {
            serde_json::from_str::<sync_state_dao::SyncStateFile>(&content)
                .context("解析备份中的同步状态 (sync_state.json) 失败")
        })
        .transpose()?;
    let incoming_manual_reviews = read_optional_zip_entry(&mut zip, "data/manual_review.json")?
        .map(|content| {
            serde_json::from_str::<Vec<ManualReviewRecord>>(&content)
                .context("解析备份中的待人工处理记录 (manual_review.json) 失败")
        })
        .transpose()?;
    let incoming_auto_reply_logs = read_optional_zip_entry(&mut zip, "data/auto_reply_log.json")?
        .map(|content| {
            serde_json::from_str::<Vec<AutoReplyLogRecord>>(&content)
                .context("解析备份中的自动回复流水 (auto_reply_log.json) 失败")
        })
        .transpose()?;
    let incoming_processed_jobs =
        read_optional_zip_entry(&mut zip, "data/processed_job_ids.json")?
            .map(|content| {
                serde_json::from_str::<Vec<processed_job_dao::ProcessedJobId>>(&content)
                    .context("解析备份中的已处理岗位记录 (processed_job_ids.json) 失败")
            })
            .transpose()?;
    let incoming_company_history =
        read_optional_zip_entry(&mut zip, "data/company_history.json")?
            .map(|content| {
                serde_json::from_str::<Vec<company_history_dao::CompanyHistoryRecord>>(&content)
                    .context("解析备份中的公司冷却台账 (company_history.json) 失败")
            })
            .transpose()?;
    let incoming_llm_usage =
        read_optional_zip_entry(&mut zip, "data/llm_usage_ledger.json")?
            .map(|content| {
                serde_json::from_str::<Vec<llm_usage_dao::LlmUsageRecord>>(&content)
                    .context("解析备份中的大模型用量账本 (llm_usage_ledger.json) 失败")
            })
            .transpose()?;
    let incoming_decision_audit =
        read_optional_zip_entry(&mut zip, "data/decision_audit.json")?
            .map(|content| {
                serde_json::from_str::<Vec<decision_audit_dao::DecisionAuditRecord>>(&content)
                    .context("解析备份中的决策审计记录 (decision_audit.json) 失败")
            })
            .transpose()?;
    let incoming_task_history = read_optional_zip_entry(&mut zip, "data/task_history.json")?
        .map(|content| {
            serde_json::from_str::<Vec<task_history_dao::TaskRunRecord>>(&content)
                .context("解析备份中的任务运行历史 (task_history.json) 失败")
        })
        .transpose()?;
    let incoming_resumes = read_optional_zip_entry(&mut zip, "data/user_resumes.json")?
        .map(|content| {
            if content.trim().is_empty() {
                Ok(UserResumes::new())
            } else {
                serde_json::from_str::<UserResumes>(&content)
                    .context("解析备份中的简历数据 (user_resumes.json) 失败")
            }
        })
        .transpose()?;
    let incoming_config = if import_config {
        read_optional_zip_entry(&mut zip, "config.yaml")?
            .map(|content| {
                // 统一走应用自己的兼容解析器。直接反序列化 v0-v2 备份会得到空的
                // job_profiles，随后被 v3 校验拒绝，也无法把旧五块策略迁移为默认方案。
                let mut cfg = crate::config::parse_config_content(&content).map_err(|error| {
                    anyhow::anyhow!("解析备份中的应用配置 (config.yaml) 失败：{error}")
                })?;
                // 配置校验与路径规范化必须在任何写盘之前完成，避免前序表已改写后再失败。
                crate::config::validate_and_normalize(&mut cfg)
                    .map_err(|error| anyhow::anyhow!("备份中的应用配置校验失败：{error}"))?;
                prepare_config(&mut cfg)?;
                crate::config::validate_llm_config_for_persistence(&cfg)
                    .map_err(|error| anyhow::anyhow!("备份中的大模型配置校验失败：{error}"))?;
                Ok::<_, anyhow::Error>(cfg)
            })
            .transpose()?
    } else {
        None
    };

    // 获取全局独占写锁，防止备份导入与运行中的 RPA 写入发生竞态；
    // 同时暂缓所有中途事件发射，待全部写盘完成并释放独占锁后再统一通知前端。
    let exclusive = crate::storage::write_lock();
    let mut event_guard = crate::dao::suppress_job_data_changed();

    // 写盘前捕获全部受影响表、简历与配置文件快照，任一步骤失败立即原子回滚。
    let snapshot = PreImportSnapshot::capture(ops, data_dir, config_file_path, &strategy)?;

    let apply_result: Result<ImportResultStats> = (|| {
        let mut result_stats = ImportResultStats::default();

        // 1. 导入/合并 JobDetails — 批量操作，只读写各一次
        if let Some(incoming_jobs) = incoming_jobs {
            match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming_jobs.len();
                    ops.replace_jobs(incoming_jobs)?;
                    result_stats.job_details_added = count;
                }
                ImportStrategy::Merge => {
                    let batch = ops.merge_jobs(incoming_jobs)?;
                    result_stats.job_details_added = batch.added;
                    result_stats.job_details_updated = batch.updated;
                }
            }
        }

        // 2. 导入/合并 ChatMessages — 批量插入不存在的记录
        if let Some(incoming_chats) = incoming_chats {
            match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming_chats.len();
                    ops.replace_chats(incoming_chats)?;
                    result_stats.chat_messages_added = count;
                }
                ImportStrategy::Merge => {
                    let added = ops.insert_new_chats(incoming_chats)?;
                    result_stats.chat_messages_added = added;
                }
            }
        }

        // 3. 导入/合并 InterviewAnalyses — 批量操作
        if let Some(incoming_analyses) = incoming_analyses {
            match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming_analyses.len();
                    ops.replace_analyses(incoming_analyses)?;
                    result_stats.interview_analyses_added = count;
                }
                ImportStrategy::Merge => {
                    let batch = ops.merge_analyses(incoming_analyses)?;
                    result_stats.interview_analyses_added = batch.added;
                    result_stats.interview_analyses_updated = batch.updated;
                }
            }
        }

        // 4. 导入不可变求职方案快照。老备份不含此文件，保持向后兼容。
        if let Some(incoming) = incoming_snapshots {
            match strategy {
                ImportStrategy::Overwrite => {
                    result_stats.job_profile_snapshots_added = incoming.len();
                    ops.replace_snapshots(incoming)?;
                }
                ImportStrategy::Merge => {
                    let batch = ops.merge_snapshots(incoming)?;
                    result_stats.job_profile_snapshots_added = batch.added;
                    result_stats.job_profile_snapshots_updated = batch.updated;
                }
            }
        }

        // 5. 导入/合并同步状态（老版本备份不含 sync_state.json，覆盖恢复时需清空本地陈旧信号）
        match incoming_sync_state {
            Some(incoming_state) => match strategy {
                ImportStrategy::Overwrite => {
                    ops.replace_sync_state(incoming_state)?;
                }
                ImportStrategy::Merge => {
                    ops.merge_sync_state(incoming_state)?;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_sync_state(sync_state_dao::SyncStateFile::default())?;
            }
            None => {}
        }

        // 6. 导入/合并待人工处理列表（老版本备份不含此文件，覆盖恢复时清空本地残留项）
        match incoming_manual_reviews {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming.len();
                    ops.replace_manual_reviews(incoming)?;
                    result_stats.manual_reviews_added = count;
                }
                ImportStrategy::Merge => {
                    let batch = ops.merge_manual_reviews(incoming)?;
                    result_stats.manual_reviews_added = batch.added;
                    result_stats.manual_reviews_updated = batch.updated;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_manual_reviews(Vec::new())?;
            }
            None => {}
        }

        // 7. 导入/合并自动回复发送流水
        match incoming_auto_reply_logs {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming.len();
                    ops.replace_auto_reply_logs(incoming)?;
                    result_stats.auto_reply_logs_added = count;
                }
                ImportStrategy::Merge => {
                    let added = ops.insert_new_auto_reply_logs(incoming)?;
                    result_stats.auto_reply_logs_added = added;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_auto_reply_logs(Vec::new())?;
            }
            None => {}
        }

        // 8. 导入/合并已处理岗位去重集
        match incoming_processed_jobs {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming
                        .iter()
                        .filter(|item| !item.id.trim().is_empty())
                        .map(|item| item.id.as_str())
                        .collect::<std::collections::HashSet<_>>()
                        .len();
                    ops.replace_processed_jobs(incoming)?;
                    result_stats.processed_job_ids_added = count;
                }
                ImportStrategy::Merge => {
                    let added = ops.insert_new_processed_jobs(incoming)?;
                    result_stats.processed_job_ids_added = added;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_processed_jobs(Vec::new())?;
            }
            None => {}
        }

        // 8.5 导入/合并公司冷却与跨平台历史台账（老备份不含此文件，覆盖恢复时清空本地陈旧台账）
        match incoming_company_history {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming.len();
                    ops.replace_company_history(incoming)?;
                    result_stats.company_history_added = count;
                }
                ImportStrategy::Merge => {
                    let batch = ops.merge_company_history(incoming)?;
                    result_stats.company_history_added = batch.added;
                    result_stats.company_history_updated = batch.updated;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_company_history(Vec::new())?;
            }
            None => {}
        }

        // 8.6 导入/合并大模型用量账本（老备份不含此文件，覆盖恢复时清空本地陈旧账本）
        match incoming_llm_usage {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming.len();
                    ops.replace_llm_usage(incoming)?;
                    result_stats.llm_usage_records_added = count;
                }
                ImportStrategy::Merge => {
                    let batch = ops.merge_llm_usage(incoming)?;
                    result_stats.llm_usage_records_added = batch.added;
                    result_stats.llm_usage_records_updated = batch.updated;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_llm_usage(Vec::new())?;
            }
            None => {}
        }

        // 8.7 导入/合并投递决策审计记录（老备份不含此文件，覆盖恢复时清空本地陈旧记录）
        match incoming_decision_audit {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming
                        .len()
                        .min(decision_audit_dao::MAX_AUDIT_RECORDS);
                    ops.replace_decision_audit(incoming)?;
                    result_stats.decision_audit_records_added = count;
                }
                ImportStrategy::Merge => {
                    let added = ops.merge_decision_audit(incoming)?;
                    result_stats.decision_audit_records_added = added;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_decision_audit(Vec::new())?;
            }
            None => {}
        }

        // 8.8 导入/合并任务运行历史（老备份不含此文件，覆盖恢复时清空本地陈旧记录）
        match incoming_task_history {
            Some(incoming) => match strategy {
                ImportStrategy::Overwrite => {
                    let count = incoming
                        .len()
                        .min(task_history_dao::MAX_TASK_HISTORY_RECORDS);
                    ops.replace_task_history(incoming)?;
                    result_stats.task_history_records_added = count;
                }
                ImportStrategy::Merge => {
                    let added = ops.merge_task_history(incoming)?;
                    result_stats.task_history_records_added = added;
                }
            },
            None if matches!(strategy, ImportStrategy::Overwrite) => {
                ops.replace_task_history(Vec::new())?;
            }
            None => {}
        }

        // 9. 导入/合并 UserResumes
        if let Some(incoming_resumes) = incoming_resumes {
            let target_file = user_resumes_path(data_dir);
            let mut local_resumes: UserResumes = if matches!(strategy, ImportStrategy::Overwrite) {
                UserResumes::new()
            } else if target_file.exists() {
                let text = fs::read_to_string(&target_file)
                    .with_context(|| format!("读取本地简历数据失败：{}", target_file.display()))?;
                if text.trim().is_empty() {
                    UserResumes::new()
                } else {
                    serde_json::from_str(&text)
                        .with_context(|| format!("解析本地简历数据失败：{}", target_file.display()))?
                }
            } else {
                UserResumes::new()
            };

            for (key, val) in incoming_resumes {
                if !local_resumes.contains_key(&key)
                    || matches!(strategy, ImportStrategy::Overwrite)
                {
                    local_resumes.insert(key, val);
                    result_stats.user_resumes_added += 1;
                }
            }
            let serialized = serde_json::to_string_pretty(&local_resumes)?;
            atomic_write(&target_file, serialized.as_bytes()).context("写入简历数据失败")?;
        }

        // 10. 可选导入应用配置（跨设备恢复时自动修复缺失或异机浏览器路径）
        if let Some(cfg) = incoming_config {
            save_config(cfg)?;
            result_stats.config_imported = true;
        }

        Ok(result_stats)
    })();

    match apply_result {
        Ok(stats) => {
            // 先释放独占写锁，再统一发出一次数据变更通知，避免前端在写锁持有期并发读阻塞或中途撕裂
            drop(exclusive);
            event_guard.discard();
            drop(event_guard);
            crate::dao::notify_job_data_changed();
            Ok(stats)
        }
        Err(err) => {
            let rollback_failures = snapshot.restore(ops);
            event_guard.discard();
            drop(exclusive);
            drop(event_guard);
            if !rollback_failures.is_empty() {
                let _ = crate::logger::error(format!(
                    "[data_management] 备份导入失败后回滚部分出错：{}",
                    rollback_failures.join("; ")
                ));
                return Err(err.context(format!(
                    "回滚时存在次级错误（{}）",
                    rollback_failures.join("; ")
                )));
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dao::processed_job_dao::ProcessedJobId;
    use crate::dao::store::JsonStore;
    use std::sync::Mutex;

    struct TempDirDaoOps {
        jobs: JsonStore<JobDetail>,
        chats: JsonStore<ChatMessageRecord>,
        analyses: JsonStore<InterviewJobAnalysis>,
        snapshots: JsonStore<JobProfileSnapshot>,
        sync_state: Mutex<sync_state_dao::SyncStateFile>,
        manual_reviews: JsonStore<ManualReviewRecord>,
        auto_reply_logs: JsonStore<AutoReplyLogRecord>,
        processed_jobs: JsonStore<ProcessedJobId>,
        company_history: JsonStore<company_history_dao::CompanyHistoryRecord>,
        llm_usage: JsonStore<llm_usage_dao::LlmUsageRecord>,
        decision_audit: JsonStore<decision_audit_dao::DecisionAuditRecord>,
        task_history: JsonStore<task_history_dao::TaskRunRecord>,
    }

    impl TempDirDaoOps {
        fn new(dir: &Path) -> Self {
            Self {
                jobs: JsonStore::new(dir, "job_details.json").unwrap(),
                chats: JsonStore::new(dir, "chat_messages.json").unwrap(),
                analyses: JsonStore::new(dir, "interview_analyses.json").unwrap(),
                snapshots: JsonStore::new(dir, "job_profile_snapshots.json").unwrap(),
                sync_state: Mutex::new(sync_state_dao::SyncStateFile::default()),
                manual_reviews: JsonStore::new(dir, "manual_review.json").unwrap(),
                auto_reply_logs: JsonStore::new(dir, "auto_reply_log.json").unwrap(),
                processed_jobs: JsonStore::new(dir, "processed_job_ids.json").unwrap(),
                company_history: JsonStore::new(dir, "company_history.json").unwrap(),
                llm_usage: JsonStore::new(dir, "llm_usage_ledger.json").unwrap(),
                decision_audit: JsonStore::new(dir, "decision_audit.json").unwrap(),
                task_history: JsonStore::new(dir, "task_history.json").unwrap(),
            }
        }
    }

    impl BackupStoreOps for TempDirDaoOps {
        fn list_jobs(&self) -> Result<Vec<JobDetail>> {
            self.jobs.load_all()
        }
        fn list_chats(&self) -> Result<Vec<ChatMessageRecord>> {
            self.chats.load_all()
        }
        fn list_analyses(&self) -> Result<Vec<InterviewJobAnalysis>> {
            self.analyses.load_all()
        }
        fn list_snapshots(&self) -> Result<Vec<JobProfileSnapshot>> {
            self.snapshots.load_all()
        }
        fn export_sync_state(&self) -> Result<sync_state_dao::SyncStateFile> {
            Ok(self.sync_state.lock().unwrap().clone())
        }
        fn list_manual_reviews(&self) -> Result<Vec<ManualReviewRecord>> {
            self.manual_reviews.load_all()
        }
        fn list_auto_reply_logs(&self) -> Result<Vec<AutoReplyLogRecord>> {
            self.auto_reply_logs.load_all()
        }
        fn list_processed_jobs(&self) -> Result<Vec<ProcessedJobId>> {
            self.processed_jobs.load_all()
        }
        fn list_company_history(&self) -> Result<Vec<company_history_dao::CompanyHistoryRecord>> {
            self.company_history.load_all()
        }
        fn list_llm_usage(&self) -> Result<Vec<llm_usage_dao::LlmUsageRecord>> {
            llm_usage_dao::list_in(&self.llm_usage)
        }
        fn list_decision_audit(&self) -> Result<Vec<decision_audit_dao::DecisionAuditRecord>> {
            decision_audit_dao::list_all_in(&self.decision_audit)
        }
        fn list_task_history(&self) -> Result<Vec<task_history_dao::TaskRunRecord>> {
            task_history_dao::list_all_in(&self.task_history)
        }

        fn clear_caches(&self) {
            self.jobs.clear_cache();
            self.chats.clear_cache();
            self.analyses.clear_cache();
            self.snapshots.clear_cache();
            self.manual_reviews.clear_cache();
            self.auto_reply_logs.clear_cache();
            self.processed_jobs.clear_cache();
            self.company_history.clear_cache();
            self.llm_usage.clear_cache();
            self.decision_audit.clear_cache();
            self.task_history.clear_cache();
        }

        fn replace_jobs(&self, items: Vec<JobDetail>) -> Result<()> {
            self.jobs.replace_all(items)
        }
        fn merge_jobs(&self, items: Vec<JobDetail>) -> Result<BatchResult> {
            self.jobs.batch_upsert(items, |existing, incoming| {
                incoming.updated_at >= existing.updated_at
            })
        }
        fn replace_chats(&self, items: Vec<ChatMessageRecord>) -> Result<()> {
            self.chats.replace_all(items)
        }
        fn insert_new_chats(&self, items: Vec<ChatMessageRecord>) -> Result<usize> {
            self.chats.batch_insert_new(items)
        }
        fn replace_analyses(&self, items: Vec<InterviewJobAnalysis>) -> Result<()> {
            self.analyses.replace_all(items)
        }
        fn merge_analyses(&self, items: Vec<InterviewJobAnalysis>) -> Result<BatchResult> {
            self.analyses.batch_upsert(items, |existing, incoming| {
                incoming.analyzed_at >= existing.analyzed_at
            })
        }
        fn replace_snapshots(&self, items: Vec<JobProfileSnapshot>) -> Result<()> {
            self.snapshots.replace_all(items)
        }
        fn merge_snapshots(&self, items: Vec<JobProfileSnapshot>) -> Result<BatchResult> {
            self.snapshots
                .batch_upsert(items, |existing, incoming| existing != incoming)
        }
        fn replace_sync_state(&self, state: sync_state_dao::SyncStateFile) -> Result<()> {
            *self.sync_state.lock().unwrap() = state;
            Ok(())
        }
        fn merge_sync_state(&self, state: sync_state_dao::SyncStateFile) -> Result<usize> {
            let mut guard = self.sync_state.lock().unwrap();
            let mut count = 0;
            for (k, v) in state.platforms {
                guard.platforms.insert(k, v);
                count += 1;
            }
            for (k, v) in state.signals {
                guard.signals.insert(k, v);
                count += 1;
            }
            Ok(count)
        }
        fn replace_manual_reviews(&self, items: Vec<ManualReviewRecord>) -> Result<()> {
            self.manual_reviews.replace_all(items)
        }
        fn merge_manual_reviews(&self, items: Vec<ManualReviewRecord>) -> Result<BatchResult> {
            self.manual_reviews.batch_upsert(items, |existing, incoming| {
                incoming.updated_at >= existing.updated_at
            })
        }
        fn replace_auto_reply_logs(&self, items: Vec<AutoReplyLogRecord>) -> Result<()> {
            self.auto_reply_logs.replace_all(items)
        }
        fn insert_new_auto_reply_logs(&self, items: Vec<AutoReplyLogRecord>) -> Result<usize> {
            self.auto_reply_logs.batch_insert_new(items)
        }
        fn replace_processed_jobs(&self, items: Vec<ProcessedJobId>) -> Result<()> {
            let mut seen = std::collections::HashSet::new();
            let deduped = items
                .into_iter()
                .filter(|item| !item.id.trim().is_empty() && seen.insert(item.id.clone()))
                .collect();
            self.processed_jobs.replace_all(deduped)
        }
        fn insert_new_processed_jobs(&self, items: Vec<ProcessedJobId>) -> Result<usize> {
            let cleaned = items
                .into_iter()
                .filter(|item| !item.id.trim().is_empty())
                .collect();
            self.processed_jobs.batch_insert_new(cleaned)
        }
        fn replace_company_history(
            &self,
            items: Vec<company_history_dao::CompanyHistoryRecord>,
        ) -> Result<()> {
            self.company_history.replace_all(items)
        }
        fn merge_company_history(
            &self,
            items: Vec<company_history_dao::CompanyHistoryRecord>,
        ) -> Result<BatchResult> {
            self.company_history.batch_upsert(items, |existing, incoming| {
                let existing_ts = existing.greeted_at.max(existing.rejected_at.unwrap_or(0));
                let incoming_ts = incoming.greeted_at.max(incoming.rejected_at.unwrap_or(0));
                incoming_ts > existing_ts
                    || (existing.rejected_at.is_none() && incoming.rejected_at.is_some())
            })
        }
        fn replace_llm_usage(&self, items: Vec<llm_usage_dao::LlmUsageRecord>) -> Result<()> {
            llm_usage_dao::replace_all_in(&self.llm_usage, items)
        }
        fn merge_llm_usage(
            &self,
            items: Vec<llm_usage_dao::LlmUsageRecord>,
        ) -> Result<BatchResult> {
            llm_usage_dao::merge_in(&self.llm_usage, items)
        }
        fn replace_decision_audit(
            &self,
            items: Vec<decision_audit_dao::DecisionAuditRecord>,
        ) -> Result<()> {
            decision_audit_dao::replace_all_in(&self.decision_audit, items)
        }
        fn merge_decision_audit(
            &self,
            items: Vec<decision_audit_dao::DecisionAuditRecord>,
        ) -> Result<usize> {
            decision_audit_dao::merge_in(&self.decision_audit, items)
        }
        fn replace_task_history(&self, items: Vec<task_history_dao::TaskRunRecord>) -> Result<()> {
            task_history_dao::replace_all_in(&self.task_history, items)
        }
        fn merge_task_history(&self, items: Vec<task_history_dao::TaskRunRecord>) -> Result<usize> {
            task_history_dao::merge_records_in(&self.task_history, items)
        }
    }

    fn sample_job(id: &str) -> JobDetail {
        JobDetail {
            source_kind: None,
            resume_delivery_pending: false,
            source_url: Some(format!("https://www.zhipin.com/job_detail/{id}.html")),
            id: id.into(),
            platform: "boss".into(),
            source_task_id: None,
            profile_id: None,
            profile_name: None,
            profile_snapshot_id: None,
            search_query: None,
            greet_mode: None,
            greet_variant: None,
            title: format!("Rust {id}"),
            company_name: "星辰科技".into(),
            detail: "JD".into(),
            salary: "30-45K".into(),
            location: Some("上海".into()),
            is_reply: false,
            is_send_resume: false,
            pipeline_stage: None,
            notes: None,
            interview_at: None,
            interview_rounds: Vec::new(),
            offer_package: None,
            tags: Vec::new(),
            recruiter_active_time: None,
            pre_match_score: None,
            pre_match_reason: None,
            created_at: "2026-12-01 10:00:00".into(),
            resume_sent_at: None,
            updated_at: "2026-12-01 10:00:00".into(),
        }
    }

    fn sample_review(cid: &str, job_id: &str, updated_at: i64, detail: &str) -> ManualReviewRecord {
        ManualReviewRecord {
            id: ManualReviewRecord::build_id("boss", cid),
            platform: "boss".into(),
            conversation_id: cid.into(),
            job_id: job_id.into(),
            job_name: "Rust".into(),
            company_name: "星辰科技".into(),
            reason: ManualReviewReason::RiskKeyword,
            detail: detail.into(),
            last_message: "请提供身份证号".into(),
            created_at: 100,
            updated_at,
            hit_count: 1,
        }
    }

    fn sample_auto_reply(cid: &str, job_id: &str, sent_at: i64) -> AutoReplyLogRecord {
        AutoReplyLogRecord {
            id: AutoReplyLogRecord::build_id("boss", cid, sent_at),
            platform: "boss".into(),
            conversation_id: cid.into(),
            job_id: job_id.into(),
            action: AutoReplyAction::Reply,
            sent_at,
            chars: 24,
        }
    }

    #[test]
    fn round_trip_export_and_import_preserves_all_stores_in_overwrite_and_merge_modes() {
        let src_dir = tempfile::tempdir().unwrap();
        let src = TempDirDaoOps::new(src_dir.path());
        src.jobs.insert(sample_job("job-1")).unwrap();
        src.chats
            .insert(ChatMessageRecord {
                id: ChatMessageRecord::build_id("boss", "job-1", 1),
                job_id: "job-1".into(),
                platform: "boss".into(),
                conversation_id: "job-1".into(),
                mid: 1,
                received: true,
                text: "发份简历看看".into(),
                time: 1_000,
                from_name: "HR".into(),
            })
            .unwrap();
        src.analyses
            .insert(InterviewJobAnalysis {
                job_id: "job-1".into(),
                analyzed_at: "2026-12-01 11:00:00".into(),
                fit_summary: "很契合".into(),
                match_score: 88,
                strengths: vec!["Rust".into()],
                risks: vec![],
                skill_matrix: vec![],
                likely_questions: vec![],
                questions_to_ask_interviewer: vec![],
                search_summary: String::new(),
                search_sources: vec![],
                chat_context: String::new(),
                raw_response: "{}".into(),
                parse_error: None,
                prep_pack: None,
            })
            .unwrap();
        src.manual_reviews
            .insert(sample_review("c-1", "job-1", 500, "备份版本"))
            .unwrap();
        src.auto_reply_logs
            .insert(sample_auto_reply("c-1", "job-1", 2_000))
            .unwrap();
        src.processed_jobs
            .insert(ProcessedJobId { id: "job-1".into() })
            .unwrap();
        src.processed_jobs
            .insert(ProcessedJobId { id: "job-2".into() })
            .unwrap();
        src.company_history
            .insert(company_history_dao::CompanyHistoryRecord {
                id: "job-1".into(),
                canonical_company: "星辰".into(),
                raw_company_name: "星辰科技有限公司".into(),
                normalized_title: "rust开发".into(),
                raw_title: "Rust 开发".into(),
                job_id: "job-1".into(),
                platform: "boss".into(),
                greeted_at: 1_000,
                rejected_at: Some(2_000),
            })
            .unwrap();
        src.llm_usage
            .insert(llm_usage_dao::LlmUsageRecord {
                id: llm_usage_dao::LlmUsageRecord::build_id(
                    "2026-12-02",
                    "job_match",
                    "deepseek",
                    "deepseek-chat",
                ),
                date: "2026-12-02".into(),
                task_kind: "job_match".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 4,
                prompt_tokens: 2_000,
                completion_tokens: 500,
                estimated_calls: 0,
            })
            .unwrap();
        src.decision_audit
            .insert(decision_audit_dao::DecisionAuditRecord {
                id: "audit-1".into(),
                job_id: "job-1".into(),
                platform: "boss".into(),
                title: "Rust".into(),
                company_name: "星辰".into(),
                salary: "30-45K".into(),
                location: Some("上海".into()),
                source_url: None,
                profile_id: None,
                task_id: None,
                outcome: "skipped".into(),
                category: "keyword".into(),
                reason: "命中过滤词".into(),
                matched_rule: Some("外包".into()),
                ai_score: None,
                created_at: 5_000,
            })
            .unwrap();
        src.task_history
            .insert(task_history_dao::TaskRunRecord {
                id: "task-1".into(),
                platform: "boss".into(),
                mode: "job_hunting".into(),
                status: "succeeded".into(),
                profile_id: Some("default".into()),
                profile_name: Some("Rust 后端".into()),
                created_at: "2026-12-03T10:00:00.000Z".into(),
                started_at: Some("2026-12-03T10:00:01.000Z".into()),
                finished_at: "2026-12-03T10:01:01.000Z".into(),
                duration_ms: 60_000,
                error: None,
                progress: Some(crate::task::TaskProgress {
                    phase: "已完成".into(),
                    scanned: 10,
                    greeted: 3,
                    skip_outsourcing: 2,
                    ..crate::task::TaskProgress::default()
                }),
            })
            .unwrap();

        let archive_dir = tempfile::tempdir().unwrap();
        let zip_path = archive_dir.path().join("backup.zip");
        let zip_str = zip_path.to_string_lossy().to_string();

        let manifest = export_bundle_with_ops(&src, src_dir.path(), &zip_str, None).unwrap();
        assert_eq!(manifest.stats.job_details_count, 1);
        assert_eq!(manifest.stats.manual_reviews_count, 1);
        assert_eq!(manifest.stats.auto_reply_logs_count, 1);
        assert_eq!(manifest.stats.processed_job_ids_count, 2);
        assert_eq!(manifest.stats.company_history_count, 1);
        assert_eq!(manifest.stats.llm_usage_records_count, 1);
        assert_eq!(manifest.stats.decision_audit_records_count, 1);
        assert_eq!(manifest.stats.task_history_records_count, 1);

        let inspected = inspect_data_bundle_inner(&zip_str).unwrap();
        assert_eq!(inspected.stats.manual_reviews_count, 1);
        assert_eq!(inspected.stats.auto_reply_logs_count, 1);
        assert_eq!(inspected.stats.processed_job_ids_count, 2);
        assert_eq!(inspected.stats.company_history_count, 1);
        assert_eq!(inspected.stats.llm_usage_records_count, 1);
        assert_eq!(inspected.stats.decision_audit_records_count, 1);
        assert_eq!(inspected.stats.task_history_records_count, 1);

        // Overwrite into destination with stale local items
        let dst_dir = tempfile::tempdir().unwrap();
        let dst = TempDirDaoOps::new(dst_dir.path());
        dst.manual_reviews
            .insert(sample_review("c-stale", "stale", 100, "旧待办"))
            .unwrap();
        dst.auto_reply_logs
            .insert(sample_auto_reply("c-stale", "stale", 100))
            .unwrap();
        dst.processed_jobs
            .insert(ProcessedJobId { id: "stale".into() })
            .unwrap();
        dst.company_history
            .insert(company_history_dao::CompanyHistoryRecord {
                id: "stale".into(),
                canonical_company: "旧司".into(),
                raw_company_name: "旧司".into(),
                normalized_title: "旧岗".into(),
                raw_title: "旧岗".into(),
                job_id: "stale".into(),
                platform: "boss".into(),
                greeted_at: 50,
                rejected_at: None,
            })
            .unwrap();
        dst.llm_usage
            .insert(llm_usage_dao::LlmUsageRecord {
                id: llm_usage_dao::LlmUsageRecord::build_id(
                    "2026-11-01",
                    "greet",
                    "openai",
                    "gpt-4o-mini",
                ),
                date: "2026-11-01".into(),
                task_kind: "greet".into(),
                provider: "openai".into(),
                model: "gpt-4o-mini".into(),
                calls: 1,
                prompt_tokens: 100,
                completion_tokens: 20,
                estimated_calls: 0,
            })
            .unwrap();
        dst.decision_audit
            .insert(decision_audit_dao::DecisionAuditRecord {
                id: "audit-stale".into(),
                job_id: "stale".into(),
                platform: "boss".into(),
                title: "旧岗".into(),
                company_name: "旧司".into(),
                salary: "10K".into(),
                location: None,
                source_url: None,
                profile_id: None,
                task_id: None,
                outcome: "skipped".into(),
                category: "salary".into(),
                reason: "旧记录".into(),
                matched_rule: None,
                ai_score: None,
                created_at: 100,
            })
            .unwrap();
        dst.task_history
            .insert(task_history_dao::TaskRunRecord {
                id: "task-stale".into(),
                platform: "liepin".into(),
                mode: "reply_unread".into(),
                status: "failed".into(),
                profile_id: None,
                profile_name: None,
                created_at: "2026-11-01T08:00:00.000Z".into(),
                started_at: None,
                finished_at: "2026-11-01T08:00:05.000Z".into(),
                duration_ms: 5_000,
                error: Some("旧失败".into()),
                progress: None,
            })
            .unwrap();

        let overwrite_stats = import_bundle_with_ops(
            &dst,
            dst_dir.path(),
            &zip_str,
            ImportStrategy::Overwrite,
            false,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(overwrite_stats.manual_reviews_added, 1);
        assert_eq!(overwrite_stats.auto_reply_logs_added, 1);
        assert_eq!(overwrite_stats.processed_job_ids_added, 2);
        assert_eq!(overwrite_stats.company_history_added, 1);
        assert_eq!(overwrite_stats.llm_usage_records_added, 1);
        assert_eq!(overwrite_stats.decision_audit_records_added, 1);
        assert_eq!(overwrite_stats.task_history_records_added, 1);
        assert_eq!(dst.list_manual_reviews().unwrap().len(), 1);
        assert_eq!(dst.list_manual_reviews().unwrap()[0].detail, "备份版本");
        assert_eq!(dst.list_auto_reply_logs().unwrap().len(), 1);
        assert_eq!(dst.list_processed_jobs().unwrap().len(), 2);
        assert_eq!(dst.list_company_history().unwrap().len(), 1);
        assert_eq!(dst.list_company_history().unwrap()[0].rejected_at, Some(2_000));
        assert_eq!(dst.list_llm_usage().unwrap().len(), 1);
        assert_eq!(dst.list_llm_usage().unwrap()[0].calls, 4);
        assert_eq!(dst.list_decision_audit().unwrap().len(), 1);
        assert_eq!(dst.list_decision_audit().unwrap()[0].id, "audit-1");
        assert_eq!(dst.list_task_history().unwrap().len(), 1);
        assert_eq!(dst.list_task_history().unwrap()[0].id, "task-1");
        assert_eq!(
            dst.list_task_history().unwrap()[0]
                .progress
                .as_ref()
                .map(|p| p.skip_outsourcing),
            Some(2)
        );

        // Merge into destination with an older review for c-1 + a local-only item
        let merge_dir = tempfile::tempdir().unwrap();
        let merge_dst = TempDirDaoOps::new(merge_dir.path());
        merge_dst
            .manual_reviews
            .insert(sample_review("c-1", "job-1", 200, "本地旧版本"))
            .unwrap();
        merge_dst
            .manual_reviews
            .insert(sample_review("c-local", "job-local", 300, "本地独有"))
            .unwrap();
        merge_dst
            .auto_reply_logs
            .insert(sample_auto_reply("c-local", "job-local", 1_500))
            .unwrap();
        merge_dst
            .processed_jobs
            .insert(ProcessedJobId { id: "job-1".into() })
            .unwrap();
        merge_dst
            .processed_jobs
            .insert(ProcessedJobId { id: "job-local".into() })
            .unwrap();
        merge_dst
            .company_history
            .insert(company_history_dao::CompanyHistoryRecord {
                id: "job-1".into(),
                canonical_company: "星辰".into(),
                raw_company_name: "星辰科技".into(),
                normalized_title: "rust开发".into(),
                raw_title: "Rust 开发".into(),
                job_id: "job-1".into(),
                platform: "boss".into(),
                greeted_at: 1_000,
                rejected_at: None,
            })
            .unwrap();
        merge_dst
            .llm_usage
            .insert(llm_usage_dao::LlmUsageRecord {
                id: llm_usage_dao::LlmUsageRecord::build_id(
                    "2026-12-02",
                    "job_match",
                    "deepseek",
                    "deepseek-chat",
                ),
                date: "2026-12-02".into(),
                task_kind: "job_match".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 2,
                prompt_tokens: 900,
                completion_tokens: 100,
                estimated_calls: 0,
            })
            .unwrap();
        merge_dst
            .decision_audit
            .insert(decision_audit_dao::DecisionAuditRecord {
                id: "audit-local".into(),
                job_id: "job-local".into(),
                platform: "boss".into(),
                title: "Go".into(),
                company_name: "本地司".into(),
                salary: "20K".into(),
                location: None,
                source_url: None,
                profile_id: None,
                task_id: None,
                outcome: "skipped".into(),
                category: "keyword".into(),
                reason: "本地独有".into(),
                matched_rule: None,
                ai_score: None,
                created_at: 3_000,
            })
            .unwrap();
        merge_dst
            .task_history
            .insert(task_history_dao::TaskRunRecord {
                id: "task-local".into(),
                platform: "51job".into(),
                mode: "sync_chat_history".into(),
                status: "cancelled".into(),
                profile_id: None,
                profile_name: None,
                created_at: "2026-12-02T09:00:00.000Z".into(),
                started_at: None,
                finished_at: "2026-12-02T09:00:03.000Z".into(),
                duration_ms: 3_000,
                error: None,
                progress: None,
            })
            .unwrap();

        let merge_stats = import_bundle_with_ops(
            &merge_dst,
            merge_dir.path(),
            &zip_str,
            ImportStrategy::Merge,
            false,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(merge_stats.manual_reviews_added, 0);
        assert_eq!(merge_stats.manual_reviews_updated, 1);
        assert_eq!(merge_stats.auto_reply_logs_added, 1);
        assert_eq!(merge_stats.processed_job_ids_added, 1);
        assert_eq!(merge_stats.company_history_added, 0);
        assert_eq!(merge_stats.company_history_updated, 1);
        assert_eq!(merge_stats.llm_usage_records_added, 0);
        assert_eq!(merge_stats.llm_usage_records_updated, 1);
        assert_eq!(merge_stats.decision_audit_records_added, 1);
        assert_eq!(merge_stats.task_history_records_added, 1);
        assert_eq!(merge_dst.list_llm_usage().unwrap()[0].calls, 4);
        assert_eq!(merge_dst.list_decision_audit().unwrap().len(), 2);
        assert_eq!(merge_dst.list_decision_audit().unwrap()[0].id, "audit-1");
        assert_eq!(merge_dst.list_task_history().unwrap().len(), 2);
        assert_eq!(merge_dst.list_task_history().unwrap()[0].id, "task-1");
        assert_eq!(merge_dst.list_task_history().unwrap()[1].id, "task-local");
        assert_eq!(merge_dst.list_company_history().unwrap()[0].rejected_at, Some(2_000));
        assert_eq!(merge_dst.list_manual_reviews().unwrap().len(), 2);
        assert_eq!(
            merge_dst
                .list_manual_reviews()
                .unwrap()
                .iter()
                .find(|r| r.conversation_id == "c-1")
                .unwrap()
                .detail,
            "备份版本"
        );
        assert_eq!(merge_dst.list_auto_reply_logs().unwrap().len(), 2);
        assert_eq!(merge_dst.list_processed_jobs().unwrap().len(), 3);
    }

    #[test]
    fn legacy_backup_without_new_stores_imports_gracefully_in_merge_and_overwrite_modes() {
        let archive_dir = tempfile::tempdir().unwrap();
        let zip_path = archive_dir.path().join("legacy.zip");
        let zip_str = zip_path.to_string_lossy().to_string();

        // Build a legacy archive lacking manual_review, auto_reply_log, processed_job_ids
        // and lacking the 3 new manifest count fields.
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = SimpleFileOptions::default();

            let legacy_manifest = serde_json::json!({
                "version": "1.0",
                "app_version": "0.3.0",
                "exported_at": "2026-10-01 10:00:00",
                "stats": {
                    "job_details_count": 1,
                    "chat_messages_count": 0,
                    "interview_analyses_count": 0,
                    "user_resumes_count": 0
                },
                "includes_config": false
            });
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(legacy_manifest.to_string().as_bytes())
                .unwrap();

            zip.start_file("data/job_details.json", options).unwrap();
            zip.write_all(
                serde_json::to_string(&vec![sample_job("legacy-job")])
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
            zip.finish().unwrap();
        }

        // Legacy manifest deserializes cleanly via #[serde(default)]
        let manifest = inspect_data_bundle_inner(&zip_str).unwrap();
        assert_eq!(manifest.stats.job_details_count, 1);
        assert_eq!(manifest.stats.manual_reviews_count, 0);
        assert_eq!(manifest.stats.auto_reply_logs_count, 0);
        assert_eq!(manifest.stats.processed_job_ids_count, 0);
        assert_eq!(manifest.stats.company_history_count, 0);
        assert_eq!(manifest.stats.llm_usage_records_count, 0);
        assert_eq!(manifest.stats.decision_audit_records_count, 0);
        assert_eq!(manifest.stats.task_history_records_count, 0);

        // Merge preserves existing local manual_review / auto_reply_log / processed_job_ids / llm_usage / decision_audit / task_history
        let merge_dir = tempfile::tempdir().unwrap();
        let merge_dst = TempDirDaoOps::new(merge_dir.path());
        merge_dst
            .manual_reviews
            .insert(sample_review("c-1", "keep", 100, "本地待办"))
            .unwrap();
        merge_dst
            .auto_reply_logs
            .insert(sample_auto_reply("c-1", "keep", 200))
            .unwrap();
        merge_dst
            .processed_jobs
            .insert(ProcessedJobId { id: "keep".into() })
            .unwrap();
        merge_dst
            .llm_usage
            .insert(llm_usage_dao::LlmUsageRecord {
                id: "2026-12-01|greet|deepseek|deepseek-chat".into(),
                date: "2026-12-01".into(),
                task_kind: "greet".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 2,
                prompt_tokens: 100,
                completion_tokens: 50,
                estimated_calls: 0,
            })
            .unwrap();
        merge_dst
            .decision_audit
            .insert(decision_audit_dao::DecisionAuditRecord {
                id: "audit-keep".into(),
                job_id: "keep".into(),
                platform: "boss".into(),
                title: "Rust".into(),
                company_name: "星辰".into(),
                salary: "25K".into(),
                location: None,
                source_url: None,
                profile_id: None,
                task_id: None,
                outcome: "skipped".into(),
                category: "keyword".into(),
                reason: "保留".into(),
                matched_rule: None,
                ai_score: None,
                created_at: 100,
            })
            .unwrap();
        merge_dst
            .task_history
            .insert(task_history_dao::TaskRunRecord {
                id: "task-keep".into(),
                platform: "boss".into(),
                mode: "job_hunting".into(),
                status: "succeeded".into(),
                profile_id: None,
                profile_name: None,
                created_at: "2026-12-01T10:00:00.000Z".into(),
                started_at: None,
                finished_at: "2026-12-01T10:00:10.000Z".into(),
                duration_ms: 10_000,
                error: None,
                progress: None,
            })
            .unwrap();

        import_bundle_with_ops(
            &merge_dst,
            merge_dir.path(),
            &zip_str,
            ImportStrategy::Merge,
            false,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(merge_dst.list_jobs().unwrap().len(), 1);
        assert_eq!(merge_dst.list_manual_reviews().unwrap().len(), 1);
        assert_eq!(merge_dst.list_auto_reply_logs().unwrap().len(), 1);
        assert_eq!(merge_dst.list_processed_jobs().unwrap().len(), 1);
        assert_eq!(merge_dst.list_llm_usage().unwrap().len(), 1);
        assert_eq!(merge_dst.list_decision_audit().unwrap().len(), 1);
        assert_eq!(merge_dst.list_task_history().unwrap().len(), 1);

        // Overwrite clears stale local records cleanly when legacy backup omits the new stores
        import_bundle_with_ops(
            &merge_dst,
            merge_dir.path(),
            &zip_str,
            ImportStrategy::Overwrite,
            false,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(merge_dst.list_jobs().unwrap().len(), 1);
        assert!(merge_dst.list_manual_reviews().unwrap().is_empty());
        assert!(merge_dst.list_auto_reply_logs().unwrap().is_empty());
        assert!(merge_dst.list_processed_jobs().unwrap().is_empty());
        assert!(merge_dst.list_llm_usage().unwrap().is_empty());
        assert!(merge_dst.list_decision_audit().unwrap().is_empty());
        assert!(merge_dst.list_task_history().unwrap().is_empty());
    }

    #[test]
    fn import_and_inspect_enforce_max_backup_entry_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("bomb.fjbackup");
        let zip_str = zip_path.to_string_lossy().to_string();

        // 1. Oversized data entry rejected by import_bundle_with_ops without touching destination stores
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("data/job_details.json", options).unwrap();
            let huge = vec![b' '; MAX_BACKUP_ENTRY_BYTES + 1024];
            zip.write_all(&huge).unwrap();
            zip.finish().unwrap();
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst = TempDirDaoOps::new(dst_dir.path());
        dst.jobs.insert(sample_job("keep-local")).unwrap();

        let err = import_bundle_with_ops(
            &dst,
            dst_dir.path(),
            &zip_str,
            ImportStrategy::Overwrite,
            false,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("超过大小限制"),
            "unexpected error: {err}"
        );
        assert_eq!(dst.list_jobs().unwrap().len(), 1);
        assert_eq!(dst.list_jobs().unwrap()[0].id, "keep-local");

        // 2. Oversized manifest.json rejected by inspect_data_bundle_inner
        let manifest_bomb = dir.path().join("manifest_bomb.fjbackup");
        {
            let file = File::create(&manifest_bomb).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("manifest.json", options).unwrap();
            let huge = vec![b' '; MAX_BACKUP_ENTRY_BYTES + 1024];
            zip.write_all(&huge).unwrap();
            zip.finish().unwrap();
        }
        let inspect_err =
            inspect_data_bundle_inner(&manifest_bomb.to_string_lossy()).unwrap_err();
        assert!(
            inspect_err.to_string().contains("超过大小限制"),
            "unexpected error: {inspect_err}"
        );
    }

    #[test]
    fn import_rejects_invalid_user_resumes_schema_without_mutating_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("bad_resumes.fjbackup");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = SimpleFileOptions::default();

            zip.start_file("data/job_details.json", options).unwrap();
            zip.write_all(
                serde_json::to_string(&vec![sample_job("incoming-job")])
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();

            zip.start_file("data/user_resumes.json", options).unwrap();
            zip.write_all(br#"{"broken": 42}"#).unwrap();
            zip.finish().unwrap();
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst = TempDirDaoOps::new(dst_dir.path());
        dst.jobs.insert(sample_job("existing-job")).unwrap();
        let resume_file = user_resumes_path(dst_dir.path());
        fs::create_dir_all(resume_file.parent().unwrap()).unwrap();
        fs::write(
            &resume_file,
            r#"{"default":{"content":"原始简历","thumbnail":null}}"#.as_bytes(),
        )
        .unwrap();

        let err = import_bundle_with_ops(
            &dst,
            dst_dir.path(),
            &zip_path.to_string_lossy(),
            ImportStrategy::Overwrite,
            false,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("user_resumes.json"),
            "unexpected error: {err}"
        );
        assert_eq!(dst.list_jobs().unwrap().len(), 1);
        assert_eq!(dst.list_jobs().unwrap()[0].id, "existing-job");
        assert!(fs::read_to_string(&resume_file)
            .unwrap()
            .contains("原始简历"));
    }

    #[test]
    fn export_bundle_writes_atomically_and_rejects_invalid_paths() {
        let src_dir = tempfile::tempdir().unwrap();
        let src = TempDirDaoOps::new(src_dir.path());
        src.jobs.insert(sample_job("atomic-job")).unwrap();

        assert!(export_bundle_with_ops(&src, src_dir.path(), "   ", None).is_err());
        assert!(export_bundle_with_ops(&src, src_dir.path(), "/tmp/bad\0.fjbackup", None).is_err());

        let out_dir = tempfile::tempdir().unwrap();
        let nested_zip = out_dir.path().join("nested").join("archive.fjbackup");
        let manifest = export_bundle_with_ops(
            &src,
            src_dir.path(),
            &nested_zip.to_string_lossy(),
            None,
        )
        .unwrap();
        assert_eq!(manifest.stats.job_details_count, 1);
        assert!(nested_zip.exists());

        let leftover_tmps: Vec<_> = fs::read_dir(nested_zip.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".tmp"))
            })
            .collect();
        assert!(leftover_tmps.is_empty());
    }

    #[test]
    fn backup_roundtrip_preserves_dry_run_and_notification_toggles() {
        // T3-27: config.yaml round-trip with dry_run=false, enable_interview_reminder=true, enable_daily_digest=true
        let src_dir = tempfile::tempdir().unwrap();
        let src = TempDirDaoOps::new(src_dir.path());

        let mut cfg = crate::config::default_app_config();
        cfg.replay_config.dry_run = false;
        cfg.notification_config.enable_interview_reminder = true;
        cfg.notification_config.enable_daily_digest = true;
        cfg.notification_config.daily_digest_time = "20:45".to_string();
        let yaml = serde_yaml::to_string(&cfg).unwrap();

        let archive_dir = tempfile::tempdir().unwrap();
        let archive_path = archive_dir.path().join("settings_roundtrip.fjbackup");
        let manifest = export_bundle_with_ops(
            &src,
            src_dir.path(),
            &archive_path.to_string_lossy(),
            Some(yaml),
        )
        .unwrap();
        assert!(manifest.includes_config);

        let dst_dir = tempfile::tempdir().unwrap();
        let dst = TempDirDaoOps::new(dst_dir.path());
        let mut restored_cfg: Option<crate::config::AppRuntimeConfig> = None;
        let stats = import_bundle_with_ops(
            &dst,
            dst_dir.path(),
            &archive_path.to_string_lossy(),
            ImportStrategy::Overwrite,
            true,
            |imported| {
                restored_cfg = Some(imported);
                Ok(())
            },
        )
        .unwrap();
        assert!(stats.config_imported);

        let restored = restored_cfg.expect("config callback must be invoked");
        assert!(!restored.replay_config.dry_run);
        assert!(restored.notification_config.enable_interview_reminder);
        assert!(restored.notification_config.enable_daily_digest);
        assert_eq!(restored.notification_config.daily_digest_time, "20:45");
    }

    #[test]
    fn import_rolls_back_all_prior_stores_and_config_when_step_10_fails() {
        let src_dir = tempfile::tempdir().unwrap();
        let src = TempDirDaoOps::new(src_dir.path());
        src.jobs.insert(sample_job("incoming-job")).unwrap();
        src.chats
            .insert(ChatMessageRecord {
                id: ChatMessageRecord::build_id("boss", "incoming-job", 9),
                job_id: "incoming-job".into(),
                platform: "boss".into(),
                conversation_id: "incoming-job".into(),
                mid: 9,
                received: true,
                text: "来自备份的新消息".into(),
                time: 9_000,
                from_name: "HR".into(),
            })
            .unwrap();
        src.manual_reviews
            .insert(sample_review("c-incoming", "incoming-job", 900, "备份待办"))
            .unwrap();
        src.auto_reply_logs
            .insert(sample_auto_reply("c-incoming", "incoming-job", 9_000))
            .unwrap();
        src.processed_jobs
            .insert(ProcessedJobId {
                id: "incoming-job".into(),
            })
            .unwrap();
        src.company_history
            .insert(company_history_dao::CompanyHistoryRecord {
                id: "incoming-job".into(),
                canonical_company: "新司".into(),
                raw_company_name: "新司科技".into(),
                normalized_title: "rust".into(),
                raw_title: "Rust".into(),
                job_id: "incoming-job".into(),
                platform: "boss".into(),
                greeted_at: 9_000,
                rejected_at: Some(9_500),
            })
            .unwrap();
        {
            let mut st = src.sync_state.lock().unwrap();
            st.signals.insert(
                "incoming-job".into(),
                sync_state_dao::SyncedJobSignal {
                    job_id: "incoming-job".into(),
                    platform: "boss".into(),
                    unread_count: 3,
                    ..Default::default()
                },
            );
        }
        let src_resumes = user_resumes_path(src_dir.path());
        fs::create_dir_all(src_resumes.parent().unwrap()).unwrap();
        fs::write(
            &src_resumes,
            r#"{"default":{"content":"备份简历","thumbnail":null}}"#,
        )
        .unwrap();

        let cfg_yaml = serde_yaml::to_string(&crate::config::default_app_config()).unwrap();
        let archive_dir = tempfile::tempdir().unwrap();
        let archive_path = archive_dir.path().join("rollback_case.zip");
        export_bundle_with_ops(
            &src,
            src_dir.path(),
            &archive_path.to_string_lossy(),
            Some(cfg_yaml),
        )
        .unwrap();

        for strategy in [ImportStrategy::Overwrite, ImportStrategy::Merge] {
            let dst_dir = tempfile::tempdir().unwrap();
            let dst = TempDirDaoOps::new(dst_dir.path());
            dst.jobs.insert(sample_job("local-keep")).unwrap();
            dst.chats
                .insert(ChatMessageRecord {
                    id: ChatMessageRecord::build_id("boss", "local-keep", 1),
                    job_id: "local-keep".into(),
                    platform: "boss".into(),
                    conversation_id: "local-keep".into(),
                    mid: 1,
                    received: true,
                    text: "本地原始消息".into(),
                    time: 1_000,
                    from_name: "HR".into(),
                })
                .unwrap();
            dst.manual_reviews
                .insert(sample_review("c-local", "local-keep", 100, "本地待办"))
                .unwrap();
            dst.auto_reply_logs
                .insert(sample_auto_reply("c-local", "local-keep", 1_000))
                .unwrap();
            dst.processed_jobs
                .insert(ProcessedJobId {
                    id: "local-keep".into(),
                })
                .unwrap();
            dst.company_history
                .insert(company_history_dao::CompanyHistoryRecord {
                    id: "local-keep".into(),
                    canonical_company: "老司".into(),
                    raw_company_name: "老司科技".into(),
                    normalized_title: "go".into(),
                    raw_title: "Go".into(),
                    job_id: "local-keep".into(),
                    platform: "boss".into(),
                    greeted_at: 1_000,
                    rejected_at: None,
                })
                .unwrap();
            {
                let mut st = dst.sync_state.lock().unwrap();
                st.signals.insert(
                    "local-keep".into(),
                    sync_state_dao::SyncedJobSignal {
                        job_id: "local-keep".into(),
                        platform: "boss".into(),
                        unread_count: 1,
                        ..Default::default()
                    },
                );
            }
            let dst_resumes = user_resumes_path(dst_dir.path());
            fs::create_dir_all(dst_resumes.parent().unwrap()).unwrap();
            fs::write(
                &dst_resumes,
                r#"{"default":{"content":"本地原始简历","thumbnail":null}}"#,
            )
            .unwrap();
            let dst_cfg = dst_dir.path().join("app_config.yaml");
            fs::write(&dst_cfg, "original_marker: keep\n").unwrap();

            let err = import_bundle_with_ops_inner(
                &dst,
                dst_dir.path(),
                Some(&dst_cfg),
                &archive_path.to_string_lossy(),
                strategy,
                true,
                |_| Ok(()),
                |_cfg| {
                    // 模拟第 10 步写配置时先改写后报错或校验失败
                    fs::write(&dst_cfg, "corrupted_half_write: true\n").unwrap();
                    anyhow::bail!("模拟第 10 步配置落盘失败")
                },
            )
            .unwrap_err();
            assert!(
                err.to_string().contains("模拟第 10 步配置落盘失败"),
                "unexpected error: {err}"
            );

            // 前 9 表 + 简历 + 配置文件全部完整回滚到导入前状态
            let jobs = dst.list_jobs().unwrap();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].id, "local-keep");

            let chats = dst.list_chats().unwrap();
            assert_eq!(chats.len(), 1);
            assert_eq!(chats[0].job_id, "local-keep");

            let reviews = dst.list_manual_reviews().unwrap();
            assert_eq!(reviews.len(), 1);
            assert_eq!(reviews[0].detail, "本地待办");

            let logs = dst.list_auto_reply_logs().unwrap();
            assert_eq!(logs.len(), 1);
            assert_eq!(logs[0].job_id, "local-keep");

            let processed = dst.list_processed_jobs().unwrap();
            assert_eq!(processed.len(), 1);
            assert_eq!(processed[0].id, "local-keep");

            let history = dst.list_company_history().unwrap();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].id, "local-keep");

            let sync_state = dst.export_sync_state().unwrap();
            assert_eq!(sync_state.signals.len(), 1);
            assert!(sync_state.signals.contains_key("local-keep"));

            assert!(fs::read_to_string(&dst_resumes)
                .unwrap()
                .contains("本地原始简历"));
            assert_eq!(
                fs::read_to_string(&dst_cfg).unwrap(),
                "original_marker: keep\n"
            );
        }
    }

    #[test]
    fn import_rejects_invalid_llm_config_before_mutating_any_store() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("invalid_llm.zip");
        let mut bad_cfg = crate::config::default_app_config();
        bad_cfg.llm_config = Some(crate::config::LlmConfig {
            provider: crate::config::LlmProviderPreset::OpenAi,
            base_url: "https://api.example.com/v1".to_string(),
            model: "   ".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        let bad_yaml = serde_yaml::to_string(&bad_cfg).unwrap();

        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            zip.start_file("data/job_details.json", options).unwrap();
            zip.write_all(
                serde_json::to_string(&vec![sample_job("should-not-write")])
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
            zip.start_file("config.yaml", options).unwrap();
            zip.write_all(bad_yaml.as_bytes()).unwrap();
            zip.finish().unwrap();
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst = TempDirDaoOps::new(dst_dir.path());
        dst.jobs.insert(sample_job("untouched-job")).unwrap();

        let err = import_bundle_with_ops(
            &dst,
            dst_dir.path(),
            &zip_path.to_string_lossy(),
            ImportStrategy::Overwrite,
            true,
            |_| panic!("非法配置必须在任何写盘前被拒绝，不应调用 save_config"),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("模型名称不能为空")
                || err.to_string().contains("配置校验失败"),
            "unexpected error: {err}"
        );
        let jobs = dst.list_jobs().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, "untouched-job");
    }

    #[test]
    fn export_aborts_with_error_when_any_store_or_resumes_is_corrupt() {
        let src_dir = tempfile::tempdir().unwrap();
        let src = TempDirDaoOps::new(src_dir.path());
        src.jobs.insert(sample_job("good-job")).unwrap();
        fs::write(src.jobs.file_path(), b"{broken-json").unwrap();
        src.jobs.clear_cache();

        let out_dir = tempfile::tempdir().unwrap();
        let out_zip = out_dir.path().join("corrupt_export.zip");
        let err = export_bundle_with_ops(&src, src_dir.path(), &out_zip.to_string_lossy(), None)
            .unwrap_err();
        assert!(
            err.to_string().contains("解析 JSON 数据失败"),
            "unexpected error: {err}"
        );
        assert!(!out_zip.exists(), "导出报错时不应落盘生成空/残缺压缩包");

        // 恢复 job_details 后，再破坏 user_resumes.json 验证同样中止报错
        src.jobs.replace_all(vec![sample_job("good-job")]).unwrap();
        let resume_file = user_resumes_path(src_dir.path());
        fs::create_dir_all(resume_file.parent().unwrap()).unwrap();
        fs::write(&resume_file, b"{broken-resumes").unwrap();
        let err = export_bundle_with_ops(&src, src_dir.path(), &out_zip.to_string_lossy(), None)
            .unwrap_err();
        assert!(
            err.to_string().contains("解析简历数据失败"),
            "unexpected error: {err}"
        );
        assert!(!out_zip.exists());
    }

    #[test]
    fn export_redacts_webhook_url_and_blocks_traversal_and_invalid_extensions() {
        let src_dir = tempfile::tempdir().unwrap();
        let src = TempDirDaoOps::new(src_dir.path());
        let out_dir = tempfile::tempdir().unwrap();

        // 路径遍历与非法扩展名均应拒绝
        let traversal = out_dir.path().join("sub").join("..").join("escape.zip");
        assert!(export_bundle_with_ops(&src, src_dir.path(), &traversal.to_string_lossy(), None)
            .is_err());
        let bad_ext = out_dir.path().join("backup.txt");
        assert!(
            export_bundle_with_ops(&src, src_dir.path(), &bad_ext.to_string_lossy(), None).is_err()
        );
        let no_ext = out_dir.path().join("backup");
        assert!(
            export_bundle_with_ops(&src, src_dir.path(), &no_ext.to_string_lossy(), None).is_err()
        );

        let mut cfg = crate::config::default_app_config();
        cfg.replay_config.dry_run = false;
        cfg.notification_config.webhook_url =
            "https://open.feishu.cn/open-apis/bot/v2/hook/top-secret-token-xyz".to_string();
        let raw_yaml = serde_yaml::to_string(&cfg).unwrap();

        let zip_path = out_dir.path().join("sanitized.zip");
        let manifest = export_bundle_with_ops(
            &src,
            src_dir.path(),
            &zip_path.to_string_lossy(),
            Some(raw_yaml),
        )
        .unwrap();
        assert!(manifest.includes_config);

        let file = File::open(&zip_path).unwrap();
        let mut zip = ZipArchive::new(file).unwrap();
        let mut cfg_entry = zip.by_name("config.yaml").unwrap();
        let mut exported_yaml = String::new();
        cfg_entry.read_to_string(&mut exported_yaml).unwrap();
        assert!(
            !exported_yaml.contains("top-secret-token-xyz"),
            "导出备份内的 config.yaml 不得泄漏 webhook_url"
        );
        let parsed = crate::config::parse_config_content(&exported_yaml).unwrap();
        assert!(parsed.notification_config.webhook_url.is_empty());
        assert!(!parsed.replay_config.dry_run);
    }
}
