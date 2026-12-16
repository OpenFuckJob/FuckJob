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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use tokio::sync::Semaphore;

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
    ANALYZED_IN_TASK.store(0, Ordering::SeqCst);
}

pub fn analyzed_in_task() -> usize {
    ANALYZED_IN_TASK.load(Ordering::SeqCst)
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
    if !should_analyze_with_budget(
        job_id,
        trigger,
        config,
        analysis_dao::get_by_job_id,
        budget_exceeded,
    ) {
        return false;
    }

    let Some(rt) = runtime() else {
        let _ = logger::warning(format!(
            "岗位「{job_title}」的自动分析已跳过：后台运行时不可用"
        ));
        return false;
    };

    // 计数在登记时就加，后台任务排队期间不会被同一批岗位穿透限额
    ANALYZED_IN_TASK.fetch_add(1, Ordering::SeqCst);
    let task = task_factory();
    rt.spawn(async move {
        let _permit = match gate().acquire().await {
            Ok(permit) => permit,
            Err(_) => return,
        };
        task.await;
    });
    true
}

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
    let job_clone = job.clone();
    let config_clone = config.clone();
    schedule_with(&job.id, &job.title, trigger, config, move || async move {
        run_once(&job_clone, &config_clone).await;
    });
}

/// 只拿得到岗位 id 的触发点（例如自动回复）用这个入口，岗位数据从本地库读。
pub fn schedule_by_id(job_id: &str, trigger: AnalysisTrigger, config: &AppRuntimeConfig) {
    if !should_analyze(job_id, trigger, config) {
        return;
    }
    match job_detail_dao::get_by_id(job_id) {
        Ok(Some(job)) => schedule(&job, trigger, config),
        // 岗位不在本地库里，说明这条会话还没建立岗位记录，下一轮同步后再说
        Ok(None) => {}
        Err(error) => {
            let _ = logger::warning(format!("岗位 {job_id} 自动分析失败，读取岗位出错：{error}"));
        }
    }
}

async fn run_once(job: &JobDetail, config: &AppRuntimeConfig) {
    if is_daily_budget_exceeded(config) {
        let _ = logger::warning(DAILY_BUDGET_PAUSE_WARNING);
        return;
    }

    let title = job.title.clone();

    match crate::command::job::analyze_job(job, config).await {
        Ok(analysis) if analysis.parse_error.is_none() => {
            let _ = logger::info(format!(
                "已自动分析岗位「{title}」，匹配度 {} 分",
                analysis.match_score
            ));
        }
        Ok(_) => {
            let _ = logger::warning(format!("岗位「{title}」自动分析完成，但模型输出解析不完整"));
        }
        Err(error) => {
            let _ = logger::warning(format!("岗位「{title}」自动分析失败：{error}"));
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
}
