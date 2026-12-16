use std::sync::{Mutex, OnceLock};

use offer_flow_lib::command::job::{
    job_archive_stale, job_batch_update_stage, job_export, job_sync_status, job_update_crm,
    JobCrmPatch,
};
use offer_flow_lib::command::manual_review::{manual_review_clear, manual_review_resolve};
use offer_flow_lib::dao::manual_review_dao::ReviewRequest;
use offer_flow_lib::dao::model::{
    InterviewRound, JobDetail, JobPipelineStage, ManualReviewReason, OfferPackage,
};
use offer_flow_lib::dao::sync_state_dao::PlatformSyncMeta;
use offer_flow_lib::dao::{
    self, chat_message_dao, company_history_dao, job_detail_dao, manual_review_dao, sync_state_dao,
};
use offer_flow_lib::rpa::common::ChatMessage;
use serde_json::json;
use tempfile::TempDir;

static DATA_DIR: OnceLock<TempDir> = OnceLock::new();
static GLOBAL_DAO_MUTEX: Mutex<()> = Mutex::new(());

fn ensure_dao_init() {
    DATA_DIR.get_or_init(|| {
        let dir = tempfile::tempdir().expect("create temp dao dir");
        dao::init(dir.path()).expect("init DAOs for crm_dao_e2e");
        dir
    });
}

fn sample_job(id: &str, platform: &str, company: &str, title: &str, updated_at: &str) -> JobDetail {
    serde_json::from_value(json!({
        "id": id,
        "platform": platform,
        "title": title,
        "company_name": company,
        "detail": "负责核心后端服务研发",
        "salary": "30-45K",
        "location": "北京",
        "is_reply": false,
        "is_send_resume": false,
        "created_at": updated_at,
        "resume_sent_at": null,
        "updated_at": updated_at
    }))
    .expect("valid sample JobDetail")
}

#[test]
fn job_sync_status_returns_platform_meta_and_preserves_watermark_on_auth_error() {
    let _guard = GLOBAL_DAO_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    ensure_dao_init();

    // T1-CF12-03: seed BOSS & Liepin sync metadata and verify job_sync_status projection
    sync_state_dao::save_platform_meta(PlatformSyncMeta {
        platform: "boss".to_string(),
        last_synced_at: Some("2026-12-02 10:00:00".to_string()),
        watermark_ms: 1_732_690_000_000,
        last_scanned: 12,
        last_updated: 4,
        last_unread_total: 3,
        last_error: None,
        ..Default::default()
    })
    .unwrap();
    sync_state_dao::save_platform_meta(PlatformSyncMeta {
        platform: "liepin".to_string(),
        last_synced_at: Some("2026-12-02 10:05:00".to_string()),
        watermark_ms: 1_732_690_500_000,
        last_scanned: 8,
        last_updated: 2,
        last_unread_total: 1,
        last_error: None,
        ..Default::default()
    })
    .unwrap();

    let res = job_sync_status();
    assert!(res.success);
    let metas = res.data.unwrap();
    let boss = metas.iter().find(|m| m.platform == "boss").unwrap();
    assert_eq!(boss.last_synced_at.as_deref(), Some("2026-12-02 10:00:00"));
    assert_eq!(boss.watermark_ms, 1_732_690_000_000);
    assert_eq!(boss.last_unread_total, 3);

    let liepin = metas.iter().find(|m| m.platform == "liepin").unwrap();
    assert_eq!(
        liepin.last_synced_at.as_deref(),
        Some("2026-12-02 10:05:00")
    );
    assert_eq!(liepin.watermark_ms, 1_732_690_500_000);
    assert_eq!(liepin.last_unread_total, 1);

    // T2-CF12-05: recording auth-required error preserves prior watermark_ms
    let mut auth_err_meta = sync_state_dao::get_platform_meta("boss");
    auth_err_meta.last_error = Some("登录已失效，请重新扫码".to_string());
    sync_state_dao::save_platform_meta(auth_err_meta).unwrap();

    let after = job_sync_status().data.unwrap();
    let boss_after = after.iter().find(|m| m.platform == "boss").unwrap();
    assert_eq!(boss_after.watermark_ms, 1_732_690_000_000);
    assert_eq!(
        boss_after.last_error.as_deref(),
        Some("登录已失效，请重新扫码")
    );
}

#[test]
fn manual_review_resolve_and_clear_handle_missing_and_existing_items() {
    let _guard = GLOBAL_DAO_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    ensure_dao_init();
    assert!(manual_review_clear().success);

    // T2-CF09-02: resolve missing item returns Ok(false) while keeping seeded item intact
    manual_review_dao::upsert(ReviewRequest {
        platform: "boss",
        conversation_id: "t-cf09-02:rev-1",
        job_id: "t-cf09-02:boss:1",
        job_name: "Rust 工程师",
        company_name: "星辰科技",
        reason: ManualReviewReason::RiskKeyword,
        detail: "对方请求交换微信".to_string(),
        last_message: "方便加个微信吗".to_string(),
    })
    .unwrap();

    assert!(!manual_review_dao::resolve("boss", "t-cf09-02:gone-id").unwrap());
    assert_eq!(manual_review_dao::list().unwrap().len(), 1);

    // Command-level resolve is idempotent on missing IDs and removes matching IDs
    assert!(manual_review_resolve("boss".into(), "t-cf09-02:gone-id".into()).success);
    assert_eq!(manual_review_dao::list().unwrap().len(), 1);

    assert!(manual_review_resolve("boss".into(), "t-cf09-02:rev-1".into()).success);
    assert!(manual_review_dao::list().unwrap().is_empty());

    // manual_review_clear empties remaining records
    manual_review_dao::upsert(ReviewRequest {
        platform: "liepin",
        conversation_id: "t-cf09-02:rev-2",
        job_id: "t-cf09-02:liepin:2",
        job_name: "系统架构师",
        company_name: "极光云",
        reason: ManualReviewReason::VetRejected,
        detail: "询问期望薪资".to_string(),
        last_message: "期望年薪多少".to_string(),
    })
    .unwrap();
    assert_eq!(manual_review_dao::list().unwrap().len(), 1);
    assert!(manual_review_clear().success);
    assert!(manual_review_dao::list().unwrap().is_empty());
}

#[test]
fn unmapped_liepin_chat_messages_persist_and_query_by_conversation() {
    let _guard = GLOBAL_DAO_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    ensure_dao_init();

    // T2-CF12-04: unmapped Liepin IM message (job_id = "") keyed by liepin:{imid}:{mid}
    let key = chat_message_dao::ConversationKey {
        platform: "liepin",
        conversation_id: "t-cf12-04:imid-900",
        job_id: "",
    };
    let save_res = chat_message_dao::upsert_incremental(
        key,
        &[
            ChatMessage {
                mid: 202,
                received: true,
                text: "方便发份最新简历吗".to_string(),
                time: 2_000,
                from_name: "张HR".to_string(),
            },
            ChatMessage {
                mid: 201,
                received: false,
                text: "您好，对该岗位很感兴趣".to_string(),
                time: 1_000,
                from_name: "我".to_string(),
            },
        ],
    )
    .unwrap();
    assert_eq!(save_res.inserted, 2);

    let history = chat_message_dao::find_by_conversation("liepin", "t-cf12-04:imid-900").unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].mid, 201);
    assert_eq!(history[1].mid, 202);

    let all_records = chat_message_dao::list().unwrap();
    assert!(all_records
        .iter()
        .any(|r| r.id == "liepin:t-cf12-04:imid-900:201" && r.job_id.is_empty()));
}

#[tokio::test]
async fn crm_patch_batch_stage_archive_stale_and_export_work_end_to_end() {
    let _guard = GLOBAL_DAO_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    ensure_dao_init();

    let mut active = sample_job(
        "t-crm-life:active",
        "boss",
        "星辰科技",
        "Rust 架构师",
        "2026-10-01 09:00:00",
    );
    active.is_reply = true;
    active.is_send_resume = true;
    active.resume_sent_at = Some("2026-10-01 09:05:00".to_string());

    let stale = sample_job(
        "t-crm-life:stale",
        "boss",
        "旧梦科技",
        "后端开发",
        "2026-10-01 09:00:00",
    );
    let batch_target = sample_job(
        "t-crm-life:batch",
        "liepin",
        "远航网络",
        "Go 工程师",
        "2026-12-02 10:00:00",
    );

    job_detail_dao::create(active).unwrap();
    job_detail_dao::create(stale).unwrap();
    job_detail_dao::create(batch_target).unwrap();

    // 1. Async job_update_crm preserves RPA flags while updating CRM fields
    let patch: JobCrmPatch = serde_json::from_value(json!({
        "pipeline_stage": "interview_scheduled",
        "interview_at": "2026-12-10 14:30",
        "notes": "重点准备异步运行时",
        "interview_rounds": [
            InterviewRound {
                id: "r1".to_string(),
                round_name: "一面".to_string(),
                scheduled_at: Some("2026-12-10 14:30".to_string()),
                outcome: Some("scheduled".to_string()),
                notes: Some("一面邀约".to_string()),
                ..Default::default()
            }
        ],
        "offer_package": OfferPackage {
            base_monthly_k: Some(42.0),
            months: Some(15.0),
            deadline: Some("2026-12-20".to_string()),
            ..Default::default()
        }
    }))
    .unwrap();
    let crm_res = job_update_crm("t-crm-life:active".into(), patch).await;
    assert!(crm_res.success, "job_update_crm failed: {:?}", crm_res.error);
    let updated = crm_res.data.unwrap();
    assert!(updated.is_reply);
    assert!(updated.is_send_resume);
    assert_eq!(
        updated.resume_sent_at.as_deref(),
        Some("2026-10-01 09:05:00")
    );
    assert_eq!(
        updated.pipeline_stage,
        Some(JobPipelineStage::InterviewScheduled)
    );
    assert_eq!(updated.interview_rounds.len(), 1);
    assert_eq!(
        updated.offer_package.as_ref().and_then(|o| o.base_monthly_k),
        Some(42.0)
    );

    // 2. job_batch_update_stage updates stage & records rejection in company_history_dao
    let batch_res = job_batch_update_stage(
        vec!["t-crm-life:batch".to_string()],
        JobPipelineStage::Rejected,
    );
    assert!(batch_res.success);
    assert_eq!(batch_res.data, Some(1));
    assert_eq!(
        job_detail_dao::get_by_id("t-crm-life:batch")
            .unwrap()
            .unwrap()
            .pipeline_stage,
        Some(JobPipelineStage::Rejected)
    );
    assert!(company_history_dao::list()
        .unwrap()
        .iter()
        .any(|h| h.job_id == "t-crm-life:batch"));

    // 3. job_archive_stale archives stale unreplied job while protecting active replied/interview job
    let archive_res = job_archive_stale(Some(14));
    assert!(archive_res.success);
    assert!(archive_res.data.unwrap() >= 1);
    assert_eq!(
        job_detail_dao::get_by_id("t-crm-life:stale")
            .unwrap()
            .unwrap()
            .pipeline_stage,
        Some(JobPipelineStage::Archived)
    );
    assert_eq!(
        job_detail_dao::get_by_id("t-crm-life:active")
            .unwrap()
            .unwrap()
            .pipeline_stage,
        Some(JobPipelineStage::InterviewScheduled)
    );

    // 4. job_export writes CSV & Markdown to TempDir atomically
    let export_dir = tempfile::tempdir().unwrap();
    let csv_path = export_dir.path().join("crm_export.csv");
    let md_path = export_dir.path().join("crm_export.md");

    let csv_res = job_export(
        csv_path.to_string_lossy().to_string(),
        "csv".to_string(),
        Some(vec!["t-crm-life:active".to_string()]),
    );
    assert!(csv_res.success);
    assert_eq!(csv_res.data, Some(1));
    let csv_text = std::fs::read_to_string(&csv_path).unwrap();
    assert!(csv_text.starts_with('\u{FEFF}'));
    assert!(csv_text.contains("重点准备异步运行时"));
    assert!(csv_text.contains("42.0K*15.0薪"));

    let md_res = job_export(
        md_path.to_string_lossy().to_string(),
        "markdown".to_string(),
        Some(vec!["t-crm-life:active".to_string()]),
    );
    assert!(md_res.success);
    assert_eq!(md_res.data, Some(1));
    let md_text = std::fs::read_to_string(&md_path).unwrap();
    assert!(md_text.contains("### 面试轮次"));
    assert!(md_text.contains("### Offer 方案"));
}
