//! 岗位自动分析的后台调度。
//!
//! 一次分析是一次完整的大模型调用，比 RPA 流程里的任何一步都慢，所以永远不在主流程里等它：
//! 触发点只负责登记，真正的调用放到后台串行执行。分析失败只写运行日志，不影响求职任务本身——
//! 岗位有没有分析报告，和这个岗位该不该打招呼、该不该回复是两件事。

#[cfg(test)]
use crate::config::ModelPricingRule;
use crate::config::{AnalysisTrigger, AppRuntimeConfig};
use crate::dao::llm_usage_dao;
#[cfg(test)]
use crate::dao::llm_usage_dao::LlmUsageSummary;
use crate::dao::model::{InterviewJobAnalysis, JobDetail};
use crate::dao::{analysis_dao, job_detail_dao};
use crate::logger;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use tokio::sync::Semaphore;

/// 自动分析后台队列上限（含在途任务），防止高频投递场景下无限堆积后台 Future。
pub const MAX_QUEUED: usize = 50;

static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static QUEUED_COUNT: AtomicUsize = AtomicUsize::new(0);
static TASK_EPOCH: AtomicU64 = AtomicU64::new(0);

fn in_flight() -> &'static Mutex<HashSet<String>> {
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 进程内岗位分析在途去重守卫；Drop 时自动从 `IN_FLIGHT` 释放 `job_id`。
#[derive(Debug)]
pub struct InFlightGuard {
    job_id: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut guard = in_flight()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(&self.job_id);
    }
}

/// 尝试为指定岗位占用「分析在途」标记，供后台自动分析与手动批量分析共用，避免重复撞单。
pub fn try_acquire_in_flight(job_id: &str) -> Option<InFlightGuard> {
    let mut guard = in_flight()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.insert(job_id.to_string()) {
        Some(InFlightGuard {
            job_id: job_id.to_string(),
        })
    } else {
        None
    }
}

fn is_in_flight(job_id: &str) -> bool {
    in_flight()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(job_id)
}

struct QueueSlotGuard;

impl Drop for QueueSlotGuard {
    fn drop(&mut self) {
        QUEUED_COUNT.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire_queue_slot(max_queued: usize) -> Option<QueueSlotGuard> {
    QUEUED_COUNT
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
            (current < max_queued).then_some(current + 1)
        })
        .ok()
        .map(|_| QueueSlotGuard)
}

#[cfg(test)]
fn queued_count() -> usize {
    QUEUED_COUNT.load(Ordering::SeqCst)
}

/// 串行闸门：同一时刻只跑一个自动分析，避免和 RPA 自身的模型调用抢配额
fn gate() -> &'static Semaphore {
    static GATE: OnceLock<Semaphore> = OnceLock::new();
    GATE.get_or_init(|| Semaphore::new(1))
}

/// 独立后台分析运行时：与单次求职任务 worker 的短命 current-thread 运行时解耦，
/// 避免任务结束退出 `block_on` 后把排队中的自动分析一并中止。
fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("offerflow-auto-analysis")
                .enable_all()
                .build()
                .map_err(|error| {
                    let _ = logger::warning(format!("初始化自动分析后台运行时失败：{error}"));
                    error
                })
                .ok()
        })
        .as_ref()
}

/// 本轮求职任务已经自动分析的岗位数，用于 `max_per_task` 限额
static ANALYZED_IN_TASK: AtomicUsize = AtomicUsize::new(0);

/// 求职任务开始时清零限额计数
pub fn reset_task_counter() {
    TASK_EPOCH.fetch_add(1, Ordering::SeqCst);
    ANALYZED_IN_TASK.store(0, Ordering::SeqCst);
}

pub fn analyzed_in_task() -> usize {
    ANALYZED_IN_TASK.load(Ordering::SeqCst)
}

fn try_reserve_task_slot(max_per_task: usize) -> Option<u64> {
    let epoch = TASK_EPOCH.load(Ordering::SeqCst);
    ANALYZED_IN_TASK
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
            (max_per_task == 0 || current < max_per_task).then_some(current + 1)
        })
        .ok()
        .map(|_| epoch)
}

fn release_task_slot(reserved_epoch: u64) {
    if TASK_EPOCH.load(Ordering::SeqCst) != reserved_epoch {
        return;
    }
    let _ = ANALYZED_IN_TASK.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
        Some(current.saturating_sub(1))
    });
}

/// 只看策略本身，不碰存储：时机是否命中、有没有可用模型、限额是否用尽。
fn strategy_allows(trigger: AnalysisTrigger, config: &AppRuntimeConfig) -> bool {
    let analysis = &config.analysis_config;
    if !analysis.triggers_on(trigger) {
        return false;
    }
    // 分析走的是和其他 AI 功能同一条降级链，主用服务没配就没有可用链路
    if config.llm_chain().is_empty() {
        return false;
    }
    if analysis.max_per_task > 0 && analyzed_in_task() >= analysis.max_per_task {
        return false;
    }
    true
}

const DAILY_BUDGET_PAUSE_WARNING: &str = "今日 AI 费用已达预算上限，已暂停后台自动分析";

/// 仅当解析无错误且存在实质评估摘要时才视为已完成分析（排除仅含面试准备包的空壳记录）。
fn is_analysis_complete(analysis: &InterviewJobAnalysis) -> bool {
    analysis.parse_error.is_none() && !analysis.fit_summary.trim().is_empty()
}

#[cfg(test)]
fn is_daily_budget_exceeded_with<F>(config: &AppRuntimeConfig, summarize_usage: F) -> bool
where
    F: FnOnce(f64, &[ModelPricingRule]) -> LlmUsageSummary,
{
    let Some(llm) = config.llm_config.as_ref() else {
        return false;
    };
    let Some(budget) = llm
        .daily_budget_cny
        .filter(|limit| limit.is_finite() && *limit > 0.0)
    else {
        return false;
    };
    summarize_usage(budget, &llm.model_pricing).budget_exceeded
}

fn is_daily_budget_exceeded(config: &AppRuntimeConfig) -> bool {
    let Some(llm) = config.llm_config.as_ref() else {
        return false;
    };
    llm_usage_dao::is_daily_budget_exceeded(llm.daily_budget_cny, &llm.model_pricing)
}

fn should_analyze_with_budget<F, B>(
    job_id: &str,
    trigger: AnalysisTrigger,
    config: &AppRuntimeConfig,
    lookup_existing: F,
    budget_exceeded: B,
) -> bool
where
    F: FnOnce(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    B: FnOnce(&AppRuntimeConfig) -> bool,
{
    if !strategy_allows(trigger, config) {
        return false;
    }
    if is_in_flight(job_id) {
        return false;
    }
    // 解析失败或仅有准备包空壳的旧记录不算数，没有完整分析内容时值得再跑一次
    if config.analysis_config.skip_analyzed
        && matches!(lookup_existing(job_id), Ok(Some(existing)) if is_analysis_complete(&existing))
    {
        return false;
    }
    if budget_exceeded(config) {
        let _ = logger::warning(DAILY_BUDGET_PAUSE_WARNING);
        return false;
    }
    true
}

fn should_analyze_with<F>(
    job_id: &str,
    trigger: AnalysisTrigger,
    config: &AppRuntimeConfig,
    lookup_existing: F,
) -> bool
where
    F: FnOnce(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
{
    should_analyze_with_budget(
        job_id,
        trigger,
        config,
        lookup_existing,
        is_daily_budget_exceeded,
    )
}

/// 判断这次触发是否该真的去分析。同步、便宜，放在主流程里执行。
fn should_analyze(job_id: &str, trigger: AnalysisTrigger, config: &AppRuntimeConfig) -> bool {
    should_analyze_with(job_id, trigger, config, analysis_dao::get_by_job_id)
}

/// 在已完成 `should_analyze` 判定后直接登记队列（供 `schedule` 与 `schedule_by_id` 共用，避免重复判定）。
fn enqueue_checked<F>(
    job_id: &str,
    job_title: &str,
    config: &AppRuntimeConfig,
    max_queued: usize,
    task_factory: impl FnOnce() -> F,
) -> bool
where
    F: std::future::Future<Output = bool> + Send + 'static,
{
    let Some(rt) = runtime() else {
        let _ = logger::warning(format!(
            "岗位「{job_title}」的自动分析已跳过：后台运行时不可用"
        ));
        return false;
    };

    let Some(in_flight_guard) = try_acquire_in_flight(job_id) else {
        return false;
    };
    let Some(queue_guard) = try_acquire_queue_slot(max_queued) else {
        let _ = logger::warning(format!(
            "岗位「{job_title}」的自动分析已跳过：后台排队已达上限（{max_queued}）"
        ));
        return false;
    };

    // 通过 fetch_update 原子占位，防止并发穿透 max_per_task；若后台任务跳过或失败则回滚计数
    let Some(reserved_epoch) = try_reserve_task_slot(config.analysis_config.max_per_task) else {
        return false;
    };

    let task = task_factory();
    rt.spawn(async move {
        let _in_flight = in_flight_guard;
        let _queue = queue_guard;
        let _permit = match gate().acquire().await {
            Ok(permit) => permit,
            Err(_) => {
                release_task_slot(reserved_epoch);
                return;
            }
        };
        let succeeded = task.await;
        if !succeeded {
            release_task_slot(reserved_epoch);
        }
    });
    true
}

#[cfg(test)]
fn schedule_with_budget_and_outcome<F, B>(
    job_id: &str,
    job_title: &str,
    trigger: AnalysisTrigger,
    config: &AppRuntimeConfig,
    max_queued: usize,
    budget_exceeded: B,
    task_factory: impl FnOnce() -> F,
) -> bool
where
    F: std::future::Future<Output = bool> + Send + 'static,
    B: FnOnce(&AppRuntimeConfig) -> bool,
{
    if !should_analyze_with_budget(
        job_id,
        trigger,
        config,
        analysis_dao::get_by_job_id,
        budget_exceeded,
    ) {
        return false;
    }

    enqueue_checked(job_id, job_title, config, max_queued, task_factory)
}

#[cfg(test)]
fn schedule_with_budget<F, B>(
    job_id: &str,
    job_title: &str,
    trigger: AnalysisTrigger,
    config: &AppRuntimeConfig,
    budget_exceeded: B,
    task_factory: impl FnOnce() -> F,
) -> bool
where
    F: std::future::Future<Output = ()> + Send + 'static,
    B: FnOnce(&AppRuntimeConfig) -> bool,
{
    schedule_with_budget_and_outcome(
        job_id,
        job_title,
        trigger,
        config,
        MAX_QUEUED,
        budget_exceeded,
        move || {
            let fut = task_factory();
            async move {
                fut.await;
                true
            }
        },
    )
}

#[cfg(test)]
fn schedule_with<F>(
    job_id: &str,
    job_title: &str,
    trigger: AnalysisTrigger,
    config: &AppRuntimeConfig,
    task_factory: impl FnOnce() -> F,
) -> bool
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    schedule_with_budget(
        job_id,
        job_title,
        trigger,
        config,
        is_daily_budget_exceeded,
        task_factory,
    )
}

/// 在某个时机登记一次自动分析，立即返回。
///
/// 调用方直接给出岗位数据而不是 id：筛选刚通过时岗位还没入库，这条路径必须也能用。
/// 不满足策略条件时这里什么都不做，调用方不需要自己判断。
pub fn schedule(job: &JobDetail, trigger: AnalysisTrigger, config: &AppRuntimeConfig) {
    if !should_analyze(&job.id, trigger, config) {
        return;
    }
    let job_clone = job.clone();
    let config_clone = config.clone();
    enqueue_checked(&job.id, &job.title, config, MAX_QUEUED, move || async move {
        run_once(&job_clone, &config_clone).await
    });
}

fn schedule_by_id_with<L, A, F>(
    job_id: &str,
    trigger: AnalysisTrigger,
    config: &AppRuntimeConfig,
    lookup_existing: A,
    load_job: L,
    task_factory: impl FnOnce(JobDetail) -> F,
) -> bool
where
    A: FnOnce(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    L: FnOnce(&str) -> anyhow::Result<Option<JobDetail>>,
    F: std::future::Future<Output = bool> + Send + 'static,
{
    if !should_analyze_with(job_id, trigger, config, lookup_existing) {
        return false;
    }
    match load_job(job_id) {
        Ok(Some(job)) => {
            let id = job.id.clone();
            let title = job.title.clone();
            enqueue_checked(&id, &title, config, MAX_QUEUED, move || task_factory(job))
        }
        // 岗位不在本地库里，说明这条会话还没建立岗位记录，下一轮同步后再说
        Ok(None) => false,
        Err(error) => {
            let _ = logger::warning(format!("岗位 {job_id} 自动分析失败，读取岗位出错：{error}"));
            false
        }
    }
}

/// 只拿得到岗位 id 的触发点（例如自动回复）用这个入口，岗位数据从本地库读。
/// 只执行一次 `should_analyze` 判定，避免重复查库与重复判定。
pub fn schedule_by_id(job_id: &str, trigger: AnalysisTrigger, config: &AppRuntimeConfig) {
    let config_clone = config.clone();
    schedule_by_id_with(
        job_id,
        trigger,
        config,
        analysis_dao::get_by_job_id,
        job_detail_dao::get_by_id,
        move |job| async move { run_once(&job, &config_clone).await },
    );
}

async fn run_once(job: &JobDetail, config: &AppRuntimeConfig) -> bool {
    if is_daily_budget_exceeded(config) {
        let _ = logger::warning(DAILY_BUDGET_PAUSE_WARNING);
        return false;
    }
    if config.analysis_config.skip_analyzed
        && matches!(
            analysis_dao::get_by_job_id(&job.id),
            Ok(Some(existing)) if is_analysis_complete(&existing)
        )
    {
        return false;
    }

    let title = job.title.clone();

    match crate::command::job::analyze_job(job, config).await {
        Ok(analysis) if analysis.parse_error.is_none() => {
            let _ = logger::info(format!(
                "已自动分析岗位「{title}」，匹配度 {} 分",
                analysis.match_score
            ));
            true
        }
        Ok(_) => {
            let _ = logger::warning(format!("岗位「{title}」自动分析完成，但模型输出解析不完整"));
            false
        }
        Err(error) => {
            let _ = logger::warning(format!("岗位「{title}」自动分析失败：{error}"));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_app_config, AnalysisTrigger, LlmConfig, LlmProviderPreset};
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn config_with(trigger: AnalysisTrigger, llm: bool) -> AppRuntimeConfig {
        let mut config = default_app_config();
        config.analysis_config.trigger = trigger;
        config.analysis_config.skip_analyzed = false;
        if llm {
            config.llm_config = Some(LlmConfig {
                provider: LlmProviderPreset::DeepSeek,
                base_url: "https://api.deepseek.com".to_string(),
                model: "deepseek-chat".to_string(),
                insecure: false,
                daily_budget_cny: None,
                model_pricing: Vec::new(),
            });
        }
        config
    }

    #[test]
    fn off_never_triggers() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let config = config_with(AnalysisTrigger::Off, true);
        assert!(!strategy_allows(AnalysisTrigger::GreetSent, &config));
        assert!(!strategy_allows(AnalysisTrigger::Off, &config));
    }

    #[test]
    fn only_the_configured_moment_triggers() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let config = config_with(AnalysisTrigger::GreetSent, true);
        assert!(strategy_allows(AnalysisTrigger::GreetSent, &config));
        assert!(!strategy_allows(AnalysisTrigger::FilterPassed, &config));
        assert!(!strategy_allows(AnalysisTrigger::ReplyReceived, &config));
    }

    /// 没有可用模型链路时开着策略也不该触发，否则每个岗位都会白跑一次失败
    #[test]
    fn without_a_model_chain_nothing_is_analyzed() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let config = config_with(AnalysisTrigger::GreetSent, false);
        assert!(!strategy_allows(AnalysisTrigger::GreetSent, &config));
    }

    #[test]
    fn per_task_limit_stops_further_analysis() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut config = config_with(AnalysisTrigger::GreetSent, true);
        config.analysis_config.max_per_task = 2;
        ANALYZED_IN_TASK.store(2, Ordering::SeqCst);
        assert!(!strategy_allows(AnalysisTrigger::GreetSent, &config));

        // 0 表示不限额，计数再高也照跑
        config.analysis_config.max_per_task = 0;
        assert!(strategy_allows(AnalysisTrigger::GreetSent, &config));
        reset_task_counter();
    }

    #[test]
    fn reset_task_counter_re_enables_scheduling_after_cap() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let mut config = config_with(AnalysisTrigger::GreetSent, true);
        config.analysis_config.max_per_task = 2;

        let (tx, rx) = mpsc::channel();
        for idx in 0..2 {
            let tx_clone = tx.clone();
            assert!(schedule_with(
                &format!("job-{idx}"),
                "Rust 工程师",
                AnalysisTrigger::GreetSent,
                &config,
                move || async move {
                    let _ = tx_clone.send(idx);
                },
            ));
        }
        assert_eq!(analyzed_in_task(), 2);

        // 达到单任务上限后，不再继续登记
        assert!(!schedule_with(
            "job-overflow",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            || async {},
        ));
        assert_eq!(analyzed_in_task(), 2);

        // 新任务开始时清零计数，恢复可调度
        reset_task_counter();
        assert_eq!(analyzed_in_task(), 0);
        let tx_after_reset = tx.clone();
        assert!(schedule_with(
            "job-after-reset",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            move || async move {
                let _ = tx_after_reset.send(99);
            },
        ));
        assert_eq!(analyzed_in_task(), 1);

        let mut received = vec![
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        ];
        received.sort_unstable();
        assert_eq!(received, vec![0, 1, 99]);
        reset_task_counter();
    }

    #[test]
    fn scheduled_analysis_survives_ephemeral_worker_runtime_exit() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let config = config_with(AnalysisTrigger::GreetSent, true);
        let (tx, rx) = mpsc::channel();

        // 模拟 worker 的短命 current-thread 运行时：登记后立刻退出并销毁运行时
        let ephemeral = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        ephemeral.block_on(async {
            let tx_clone = tx.clone();
            assert!(schedule_with(
                "job-ephemeral",
                "后端开发",
                AnalysisTrigger::GreetSent,
                &config,
                move || async move {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    let thread_name = std::thread::current()
                        .name()
                        .unwrap_or_default()
                        .to_string();
                    let _ = tx_clone.send(thread_name);
                },
            ));
        });
        drop(ephemeral);

        let worker_thread_name = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("后台分析应在短命 worker 运行时退出后继续完成");
        assert_eq!(worker_thread_name, "offerflow-auto-analysis");
        reset_task_counter();
    }

    #[test]
    fn skip_analyzed_does_not_skip_prep_pack_shell_or_parse_error() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();

        let dir = tempfile::tempdir().unwrap();
        let store =
            crate::dao::store::JsonStore::<InterviewJobAnalysis>::new(dir.path(), "analyses.json")
                .unwrap();

        let pack = crate::dao::model::InterviewPrepPack {
            generated_at: "2026-12-02 10:00:00".to_string(),
            target_round: "一面".to_string(),
            resume_tailor_diffs: vec![],
            star_pitches: vec![],
            salary_anchor: "35-45K".to_string(),
            next_round_focus: vec!["系统设计".to_string()],
            interviewer_questions: vec![],
            prior_round_feedback_used: false,
        };
        analysis_dao::upsert_prep_pack_in(&store, "boss:prep-only", &pack).unwrap();

        let mut config = config_with(AnalysisTrigger::GreetSent, true);
        config.analysis_config.skip_analyzed = true;

        // 1. 仅含 prep_pack 的空壳（fit_summary 为空、parse_error 为 None）不得被跳过
        assert!(should_analyze_with(
            "boss:prep-only",
            AnalysisTrigger::GreetSent,
            &config,
            |id| store.get_by_id(id),
        ));

        // 2. 存在 parse_error 的失败记录不得被跳过
        let failed = InterviewJobAnalysis {
            job_id: "boss:parse-error".to_string(),
            analyzed_at: "2026-12-02 10:05:00".to_string(),
            fit_summary: "半截摘要".to_string(),
            match_score: 0,
            strengths: vec![],
            risks: vec![],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{broken".to_string(),
            parse_error: Some("invalid json".to_string()),
            prep_pack: None,
        };
        analysis_dao::upsert_analysis_in(&store, failed).unwrap();
        assert!(should_analyze_with(
            "boss:parse-error",
            AnalysisTrigger::GreetSent,
            &config,
            |id| store.get_by_id(id),
        ));

        // 3. 完整分析（parse_error 为 None 且 fit_summary 非空）在 skip_analyzed=true 时跳过，false 时不跳过
        let complete = InterviewJobAnalysis {
            job_id: "boss:complete".to_string(),
            analyzed_at: "2026-12-02 10:10:00".to_string(),
            fit_summary: "高度匹配".to_string(),
            match_score: 88,
            strengths: vec![],
            risks: vec![],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".to_string(),
            parse_error: None,
            prep_pack: None,
        };
        analysis_dao::upsert_analysis_in(&store, complete).unwrap();
        assert!(!should_analyze_with(
            "boss:complete",
            AnalysisTrigger::GreetSent,
            &config,
            |id| store.get_by_id(id),
        ));

        config.analysis_config.skip_analyzed = false;
        assert!(should_analyze_with(
            "boss:complete",
            AnalysisTrigger::GreetSent,
            &config,
            |id| store.get_by_id(id),
        ));
    }

    #[test]
    fn daily_budget_exceeded_suppresses_auto_analysis_while_under_budget_allows_it() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();

        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        // Using custom pricing: 10 CNY per 1M prompt tokens -> 100_000 prompt tokens = 1.0 CNY
        let pricing = vec![ModelPricingRule {
            model_pattern: "deepseek-chat".to_string(),
            input_per_million_cny: 10.0,
            output_per_million_cny: 10.0,
        }];
        let records = vec![llm_usage_dao::LlmUsageRecord {
            id: llm_usage_dao::LlmUsageRecord::build_id(
                "2026-12-02",
                "job_analysis",
                "deepseek",
                "deepseek-chat",
            ),
            date: "2026-12-02".to_string(),
            task_kind: "job_analysis".to_string(),
            provider: "deepseek".to_string(),
            model: "deepseek-chat".to_string(),
            calls: 5,
            prompt_tokens: 100_000,
            completion_tokens: 0,
            estimated_calls: 0,
        }];

        let mut config = config_with(AnalysisTrigger::GreetSent, true);
        config.llm_config.as_mut().unwrap().model_pricing = pricing;

        // Budget = 0.8 CNY < today cost 1.0 CNY -> budget exceeded -> suppressed
        config.llm_config.as_mut().unwrap().daily_budget_cny = Some(0.8);
        let check_budget = |cfg: &AppRuntimeConfig| {
            is_daily_budget_exceeded_with(cfg, |budget, rules| {
                llm_usage_dao::summarize_records(&records, today, 1, Some(budget), rules)
            })
        };
        assert!(check_budget(&config));
        assert!(!schedule_with_budget(
            "boss:over-budget",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            check_budget,
            || async {},
        ));
        assert_eq!(analyzed_in_task(), 0);

        // Budget = 2.0 CNY > today cost 1.0 CNY -> under budget -> allowed and executed
        config.llm_config.as_mut().unwrap().daily_budget_cny = Some(2.0);
        assert!(!check_budget(&config));
        let (tx, rx) = mpsc::channel();
        assert!(schedule_with_budget(
            "boss:under-budget",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            check_budget,
            move || async move {
                let _ = tx.send("ran");
            },
        ));
        assert_eq!(analyzed_in_task(), 1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "ran");

        // No budget (None) or non-positive (Some(0.0)) -> never suppressed
        config.llm_config.as_mut().unwrap().daily_budget_cny = None;
        assert!(!check_budget(&config));
        config.llm_config.as_mut().unwrap().daily_budget_cny = Some(0.0);
        assert!(!check_budget(&config));

        reset_task_counter();
    }

    #[test]
    fn in_flight_dedup_prevents_duplicate_scheduling_and_releases_via_raii() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let config = config_with(AnalysisTrigger::GreetSent, true);

        let held = try_acquire_in_flight("job-inflight-1").expect("首次占位应成功");
        assert!(
            try_acquire_in_flight("job-inflight-1").is_none(),
            "同一 job_id 在途期间不得重复占位"
        );
        // 外部（如 job_analyze_batch）占位期间，auto_analysis 必须跳过且不消耗限额计数
        assert!(!schedule_with(
            "job-inflight-1",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            || async {},
        ));
        assert_eq!(analyzed_in_task(), 0);

        drop(held);
        let (tx, rx) = mpsc::channel();
        assert!(schedule_with(
            "job-inflight-1",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            move || async move {
                let _ = tx.send("ok");
            },
        ));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "ok");
        reset_task_counter();
    }

    #[test]
    fn bounded_queue_and_counter_rollback_on_failure_work_deterministically() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let mut config = config_with(AnalysisTrigger::GreetSent, true);
        config.analysis_config.max_per_task = 1;

        // 1. 当任务跳过/失败返回 false 时，ANALYZED_IN_TASK 必须回滚释放额度
        let (fail_tx, fail_rx) = mpsc::channel();
        assert!(schedule_with_budget_and_outcome(
            "job-rollback-1",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            MAX_QUEUED,
            |_| false,
            move || async move {
                let _ = fail_tx.send(());
                false
            },
        ));
        fail_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // 等待后台任务完成回滚
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while analyzed_in_task() != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(analyzed_in_task(), 0, "失败/跳过后应回滚 ANALYZED_IN_TASK");

        // 回滚后应允许再次调度新岗位
        let (ok_tx, ok_rx) = mpsc::channel();
        assert!(schedule_with_budget_and_outcome(
            "job-rollback-2",
            "Rust 工程师",
            AnalysisTrigger::GreetSent,
            &config,
            MAX_QUEUED,
            |_| false,
            move || async move {
                let _ = ok_tx.send(());
                true
            },
        ));
        ok_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(analyzed_in_task(), 1);

        // 2. 有界排队上限：占满自定义上限 2 后，第 3 个被拒绝，释放后恢复
        reset_task_counter();
        config.analysis_config.max_per_task = 10;
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let (started_tx, started_rx) = mpsc::channel();
        assert!(enqueue_checked(
            "job-q-1",
            "Q1",
            &config,
            2,
            move || async move {
                let _ = started_tx.send(());
                let _ = release_rx.await;
                true
            },
        ));
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(enqueue_checked("job-q-2", "Q2", &config, 2, || async { true }));
        assert!(
            !enqueue_checked("job-q-3", "Q3", &config, 2, || async { true }),
            "排队达到上限后应拒绝新入队"
        );
        let _ = release_tx.send(());
        let drain_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while queued_count() > 0 && std::time::Instant::now() < drain_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(queued_count(), 0);
        reset_task_counter();
    }

    #[test]
    fn schedule_by_id_checks_should_analyze_only_once() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_task_counter();
        let mut config = config_with(AnalysisTrigger::ReplyReceived, true);
        config.analysis_config.skip_analyzed = true;

        let lookup_calls = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel();
        let scheduled = schedule_by_id_with(
            "job-single-check",
            AnalysisTrigger::ReplyReceived,
            &config,
            |_id| {
                lookup_calls.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            },
            |id| {
                let detail: JobDetail = serde_json::from_value(serde_json::json!({
                    "id": id,
                    "platform": "boss",
                    "title": "Rust 工程师",
                    "company_name": "星辰科技",
                    "detail": "Tokio",
                    "salary": "30-45K",
                    "location": "上海",
                    "is_reply": true,
                    "is_send_resume": false,
                    "created_at": "2026-12-03 10:00:00",
                    "resume_sent_at": null,
                    "updated_at": "2026-12-03 10:00:00"
                }))
                .unwrap();
                Ok(Some(detail))
            },
            move |job| async move {
                let _ = tx.send(job.id);
                true
            },
        );
        assert!(scheduled);
        assert_eq!(
            lookup_calls.load(Ordering::SeqCst),
            1,
            "schedule_by_id 不得重复执行 should_analyze 查库"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "job-single-check"
        );
        reset_task_counter();
    }
}
