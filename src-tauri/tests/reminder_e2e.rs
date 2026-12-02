use std::collections::HashSet;

use chrono::{DateTime, Local, TimeZone};
use offer_flow_lib::dao::llm_usage_dao::{LlmUsageDailyBucket, LlmUsageSummary};
use offer_flow_lib::dao::model::{InterviewRound, JobDetail, JobPipelineStage};
use offer_flow_lib::dao::sync_state_dao::PlatformSyncMeta;
use offer_flow_lib::reminder::{build_daily_digest, collect_due_interview_reminders};
use serde_json::json;

fn local_dt(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .expect("valid local datetime")
}

fn sample_job(id: &str, platform: &str, company: &str, title: &str) -> JobDetail {
    serde_json::from_value(json!({
        "id": id,
        "platform": platform,
        "title": title,
        "company_name": company,
        "detail": "JD",
        "salary": "25-40K",
        "location": "上海",
        "is_reply": false,
        "is_send_resume": true,
        "created_at": "2026-12-01 10:00:00",
        "resume_sent_at": "2026-12-01 10:00:00",
        "updated_at": "2026-12-01 10:00:00"
    }))
    .expect("valid JobDetail")
}

fn empty_usage() -> LlmUsageSummary {
    LlmUsageSummary {
        days: 1,
        total_calls: 0,
        total_prompt_tokens: 0,
        total_completion_tokens: 0,
        total_tokens: 0,
        total_cost_cny: 0.0,
        today_tokens: 0,
        today_cost_cny: 0.0,
        daily_budget_cny: None,
        budget_exceeded: false,
        daily: Vec::new(),
        by_task: Vec::new(),
        by_model: Vec::new(),
    }
}

#[test]
fn reminder_collects_interview_at_and_active_rounds_and_deduplicates_keys() {
    // T1-CF16-01, T1-CF16-02, T3-01, T3-02, T4-02
    let now = local_dt(2026, 12, 2, 14, 0, 0);

    let mut job1 = sample_job("job-1", "boss", "星辰科技", "Rust 工程师");
    job1.interview_at = Some("2026-12-02 14:25".to_string());

    let mut job2 = sample_job("job-2", "liepin", "深蓝智能", "架构师");
    job2.interview_rounds = vec![
        InterviewRound {
            id: "r1".to_string(),
            round_name: "一面".to_string(),
            scheduled_at: Some("2026-12-02 14:05".to_string()),
            outcome: Some("passed".to_string()),
            ..Default::default()
        },
        InterviewRound {
            id: "r2".to_string(),
            round_name: "二面".to_string(),
            scheduled_at: Some("2026-12-02 14:15".to_string()),
            meeting_link: Some("https://meeting.tencent.com/j/888".to_string()),
            outcome: Some("scheduled".to_string()),
            ..Default::default()
        },
    ];

    let notified_empty = HashSet::new();
    let due = collect_due_interview_reminders(&[job1.clone(), job2.clone()], now, 30, &notified_empty);
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].dedup_key, "job-2|2026-12-02 14:15");
    assert_eq!(due[0].round_name, "二面");
    assert!(due[0].body.contains("https://meeting.tencent.com/j/888"));
    assert_eq!(due[1].dedup_key, "job-1|2026-12-02 14:25");

    // T1-CF16-02: notified set skips job-1|2026-12-02 14:25 while still returning job-2
    let mut notified = HashSet::new();
    notified.insert("job-1|2026-12-02 14:25".to_string());
    let second = collect_due_interview_reminders(&[job1, job2], now, 30, &notified);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].dedup_key, "job-2|2026-12-02 14:15");
}

#[test]
fn reminder_enforces_exact_window_boundaries_status_filters_and_timestamp_dedup() {
    // T2-CF16-01, T2-CF16-02, T2-CF16-03
    let now_exact = local_dt(2026, 12, 2, 14, 0, 0);
    let now_minus_1s = local_dt(2026, 12, 2, 13, 59, 59);
    let empty = HashSet::new();

    // 1. Exact boundary timestamps around [now + 1s ..= now + lead_minutes]
    let mut at_1400 = sample_job("b-1400", "boss", "A公司", "研发");
    at_1400.interview_at = Some("2026-12-02 14:00".to_string());
    let mut at_1430 = sample_job("b-1430", "boss", "B公司", "研发");
    at_1430.interview_at = Some("2026-12-02 14:30".to_string());

    // At 14:00:00 with lead=30: 14:00 (now + 0s) is excluded; 14:30 (now + 30m) is included
    let at_exact = collect_due_interview_reminders(&[at_1400.clone(), at_1430.clone()], now_exact, 30, &empty);
    assert_eq!(at_exact.len(), 1);
    assert_eq!(at_exact[0].job_id, "b-1430");

    // At 13:59:59 with lead=30: 14:00 (now + 1s) is included; 14:30 (now + 30m + 1s) is excluded
    let at_1s = collect_due_interview_reminders(&[at_1400.clone(), at_1430.clone()], now_minus_1s, 30, &empty);
    assert_eq!(at_1s.len(), 1);
    assert_eq!(at_1s[0].job_id, "b-1400");

    // lead_minutes = 0 disables all reminders
    assert!(collect_due_interview_reminders(&[at_1400, at_1430], now_minus_1s, 0, &empty).is_empty());

    // 2. T2-CF16-01: Rejected/Archived jobs and passed/rejected rounds are skipped
    let mut rejected_job = sample_job("rejected-job", "boss", "甲公司", "工程师");
    rejected_job.pipeline_stage = Some(JobPipelineStage::Rejected);
    rejected_job.interview_rounds = vec![InterviewRound {
        id: "rj".to_string(),
        round_name: "一面".to_string(),
        scheduled_at: Some("2026-12-02 14:10".to_string()),
        outcome: Some("scheduled".to_string()),
        ..Default::default()
    }];

    let mut archived_job = sample_job("archived-job", "boss", "乙公司", "工程师");
    archived_job.pipeline_stage = Some(JobPipelineStage::Archived);
    archived_job.interview_at = Some("2026-12-02 14:15".to_string());

    let mut active_multi = sample_job("active-multi", "boss", "丙公司", "工程师");
    active_multi.interview_rounds = vec![
        InterviewRound {
            id: "r1".to_string(),
            round_name: "一面".to_string(),
            scheduled_at: Some("2026-12-02 14:10".to_string()),
            outcome: Some("passed".to_string()),
            ..Default::default()
        },
        InterviewRound {
            id: "r2".to_string(),
            round_name: "二面".to_string(),
            scheduled_at: Some("2026-12-02 14:12".to_string()),
            outcome: Some("rejected".to_string()),
            ..Default::default()
        },
        InterviewRound {
            id: "r3".to_string(),
            round_name: "三面".to_string(),
            scheduled_at: Some("2026-12-02 14:20".to_string()),
            outcome: Some("scheduled".to_string()),
            ..Default::default()
        },
    ];

    let filtered = collect_due_interview_reminders(
        &[rejected_job, archived_job, active_multi],
        now_exact,
        30,
        &empty,
    );
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].job_id, "active-multi");
    assert_eq!(filtered[0].round_name, "三面");

    // 3. T2-CF16-03: Identical interview_at and interview_rounds[0].scheduled_at deduplicated to 1
    let mut dup_ts_job = sample_job("dup-ts", "boss", "丁公司", "架构师");
    dup_ts_job.interview_at = Some("2026-12-02 14:20".to_string());
    dup_ts_job.interview_rounds = vec![InterviewRound {
        id: "r1".to_string(),
        round_name: "终面".to_string(),
        scheduled_at: Some("2026-12-02 14:20".to_string()),
        outcome: Some("scheduled".to_string()),
        ..Default::default()
    }];
    let deduped = collect_due_interview_reminders(&[dup_ts_job], now_exact, 30, &empty);
    assert_eq!(deduped.len(), 1);
    assert_eq!(deduped[0].dedup_key, "dup-ts|2026-12-02 14:20");
    assert_eq!(deduped[0].round_name, "终面");
}

#[test]
fn daily_digest_formats_active_metrics_and_suppresses_quiet_day_auto_push() {
    // T1-CF16-03, T2-CF16-04, T4-11
    let now = local_dt(2026, 12, 2, 21, 0, 0);

    // Quiet day: has_activity() == false while body remains informative for manual trigger
    let quiet = build_daily_digest(&[], &[], &empty_usage(), now);
    assert!(!quiet.has_activity());
    assert!(quiet.body.contains("今日打招呼：0 次"));
    assert!(quiet.body.contains("48 小时内面试：暂无"));

    // Active day: 15 greets, 4 replies, 1 upcoming interview, 0.80 CNY LLM cost
    let mut jobs = Vec::new();
    for i in 0..15usize {
        let mut j = sample_job(
            &format!("boss:{i}"),
            "boss",
            &format!("公司{i}"),
            "Rust 工程师",
        );
        j.created_at = "2026-12-02 10:00:00".to_string();
        j.updated_at = "2026-12-02 15:00:00".to_string();
        if i < 4 {
            j.is_reply = true;
        }
        if i == 0 {
            j.interview_rounds = vec![InterviewRound {
                id: "r1".to_string(),
                round_name: "一面".to_string(),
                scheduled_at: Some("2026-12-03 14:30".to_string()),
                outcome: Some("scheduled".to_string()),
                ..Default::default()
            }];
        }
        jobs.push(j);
    }

    let sync_meta = vec![PlatformSyncMeta {
        platform: "boss".to_string(),
        last_unread_total: 2,
        ..Default::default()
    }];
    let usage = LlmUsageSummary {
        days: 1,
        total_calls: 10,
        total_prompt_tokens: 10_000,
        total_completion_tokens: 5_000,
        total_tokens: 15_000,
        total_cost_cny: 0.8,
        today_tokens: 15_000,
        today_cost_cny: 0.8,
        daily_budget_cny: None,
        budget_exceeded: false,
        daily: vec![LlmUsageDailyBucket {
            date: "2026-12-02".to_string(),
            calls: 10,
            prompt_tokens: 10_000,
            completion_tokens: 5_000,
            total_tokens: 15_000,
            estimated_cost_cny: 0.8,
        }],
        by_task: Vec::new(),
        by_model: Vec::new(),
    };

    let active = build_daily_digest(&jobs, &sync_meta, &usage, now);
    assert!(active.has_activity());
    assert_eq!(active.today_greets, 15);
    assert_eq!(active.today_replies, 4);
    assert_eq!(active.upcoming_interviews.len(), 1);
    assert!(active.body.contains("今日打招呼：15 次"));
    assert!(active.body.contains("今日新回复 4 · 未读会话 2"));
    assert!(active.body.contains("48 小时内面试：1 场"));
    assert!(active.body.contains("AI 用量：10 次 · 15.0K tokens · 预估 ¥0.80"));
}
