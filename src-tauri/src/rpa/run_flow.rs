use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Local};
use rust_drission::{ChromiumPage, Page};
use serde::{Deserialize, Serialize};

use super::{
    boss,
    common::LoginPreflightVerdict,
    error::{downcast_rpa_flow_error, FlowErrorInput, RpaFlowError},
    humanize, job51, liepin, polling,
    schedule::{self, PeriodicPlan, PeriodicState, RoundBudget},
};
use crate::{config::AppRuntimeConfig, logger};

static JOB_TASK_RUNNING: AtomicBool = AtomicBool::new(false);
static JOB_TASK_STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static SYNC_BOSS_RUNNING: AtomicBool = AtomicBool::new(false);
static SYNC_LIEPIN_RUNNING: AtomicBool = AtomicBool::new(false);
static SYNC_JOB51_RUNNING: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) static PLATFORM_SYNC_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub struct PlatformSyncGuard(&'static AtomicBool);

impl Drop for PlatformSyncGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub fn try_acquire_platform_sync_guard(
    platform: PlatformKind,
) -> Result<PlatformSyncGuard, String> {
    let (flag, label) = match platform {
        PlatformKind::Boss => (&SYNC_BOSS_RUNNING, "BOSS 直聘"),
        PlatformKind::Liepin => (&SYNC_LIEPIN_RUNNING, "猎聘"),
        PlatformKind::Job51 => (&SYNC_JOB51_RUNNING, "前程无忧"),
    };
    if flag
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(format!("{label} 正在同步中，请稍后再试"));
    }
    Ok(PlatformSyncGuard(flag))
}

#[cfg(test)]
pub(crate) fn is_platform_sync_running(platform: PlatformKind) -> bool {
    let flag = match platform {
        PlatformKind::Boss => &SYNC_BOSS_RUNNING,
        PlatformKind::Liepin => &SYNC_LIEPIN_RUNNING,
        PlatformKind::Job51 => &SYNC_JOB51_RUNNING,
    };
    flag.load(Ordering::SeqCst)
}

thread_local! {
    /// Cancellation is scoped to the dedicated worker thread. Existing handler call sites can
    /// keep using `is_job_task_stop_requested` without sharing a process-wide stop flag.
    static CURRENT_JOB_TASK: RefCell<Option<(String, Arc<AtomicBool>)>> = const { RefCell::new(None) };
}

// --- Types ---

#[derive(Serialize, Deserialize, Debug, Clone, Copy)]
pub struct JobTaskStatus {
    pub running: bool,
    pub stopping: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnvCheckStep {
    Browser,
    PlatformLogin,
    Completed,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnvCheckStatus {
    LoginRequired,
    Completed,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct EnvCheckResult {
    pub platform: PlatformKind,
    pub current_step: EnvCheckStep,
    pub status: EnvCheckStatus,
    pub qr_code_base64: Option<String>,
    pub message: String,
}

impl EnvCheckResult {
    pub fn completed(platform: PlatformKind) -> Self {
        Self {
            platform,
            current_step: EnvCheckStep::Completed,
            status: EnvCheckStatus::Completed,
            qr_code_base64: None,
            message: "环境检查完成".to_string(),
        }
    }

    pub fn login_required(platform: PlatformKind, qr_code_base64: String, message: String) -> Self {
        Self {
            platform,
            current_step: EnvCheckStep::PlatformLogin,
            status: EnvCheckStatus::LoginRequired,
            qr_code_base64: Some(qr_code_base64),
            message,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PlatformKind {
    Boss,
    Liepin,
    #[serde(rename = "51job")]
    Job51,
}

impl PlatformKind {
    /// 落库与解析规则里用的平台标识，与 `JobDetail.platform` 保持一致
    pub fn as_str(self) -> &'static str {
        match self {
            PlatformKind::Boss => "boss",
            PlatformKind::Liepin => "liepin",
            PlatformKind::Job51 => "51job",
        }
    }

    pub fn login_message(self) -> &'static str {
        match self {
            PlatformKind::Boss => "请使用 BOSS 直聘 App 扫码登录",
            PlatformKind::Liepin => "请使用猎聘 App 扫码登录",
            PlatformKind::Job51 => "请使用前程无忧 App 或微信扫码登录",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlowMode {
    JobHunting,
    ReplyUnread,
    SyncChatHistory,
    PeriodicJobHunting,
    PollingReply,
}

impl FlowMode {
    /// 是否是永不自然结束、只能由用户停止的长驻任务
    pub fn is_long_running(self) -> bool {
        matches!(self, Self::PeriodicJobHunting | Self::PollingReply)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::JobHunting => "单轮自动求职",
            Self::ReplyUnread => "回复未读",
            Self::SyncChatHistory => "读取聊天消息",
            Self::PeriodicJobHunting => "周期投递",
            Self::PollingReply => "轮询回复",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessLevel {
    Ready,
    Warning,
    Blocked,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ReadinessItem {
    pub key: String,
    pub label: String,
    pub level: ReadinessLevel,
    pub message: String,
    pub config_group: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ReadinessReport {
    pub ready: bool,
    pub platform: PlatformKind,
    pub mode: FlowMode,
    pub items: Vec<ReadinessItem>,
    pub summary: Vec<String>,
}

pub fn inspect_readiness(
    platform: PlatformKind,
    mode: FlowMode,
    config: &AppRuntimeConfig,
) -> ReadinessReport {
    let mut items = Vec::new();
    let browser = crate::browser::check_browser_env_status(&config.browser_config);
    items.push(ReadinessItem {
        key: "browser".to_string(),
        label: "浏览器环境".to_string(),
        level: if browser.browser_found && browser.user_data_dir_ok {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Blocked
        },
        message: if browser.browser_found && browser.user_data_dir_ok {
            "浏览器与用户数据目录可用".to_string()
        } else {
            "请先配置可用的浏览器路径和用户数据目录".to_string()
        },
        config_group: Some("browser".to_string()),
    });

    let query = config
        .job_filter_config
        .query
        .as_deref()
        .unwrap_or_default()
        .trim();
    let effective_queries = config.job_filter_config.effective_queries();
    let needs_job_filter = matches!(mode, FlowMode::JobHunting | FlowMode::PeriodicJobHunting);
    items.push(ReadinessItem {
        key: "job_filter".to_string(),
        label: "岗位筛选".to_string(),
        level: if !needs_job_filter || !effective_queries.is_empty() {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Blocked
        },
        message: if !needs_job_filter {
            "当前模式无需岗位搜索条件".to_string()
        } else if effective_queries.is_empty() {
            "请填写岗位关键词".to_string()
        } else {
            format!("岗位关键词：{query}")
        },
        config_group: Some("job".to_string()),
    });

    let resume_ready = config
        .resume_config
        .resume_content
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    items.push(ReadinessItem {
        key: "resume".to_string(),
        label: "简历".to_string(),
        level: if resume_ready {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Warning
        },
        message: if resume_ready {
            "已配置简历内容".to_string()
        } else {
            "未配置简历，AI 上下文和投递内容可能不完整".to_string()
        },
        config_group: Some("resume".to_string()),
    });

    let needs_greet = needs_job_filter && platform != PlatformKind::Job51;
    let greet_prompt_missing = config.greet_config.enable_llm
        && config.greet_config.has_enabled_llm_resource()
        && !config.greet_config.prompt_ready();
    let greet_ready = !greet_prompt_missing && config.greet_config.has_sendable_resource();
    items.push(ReadinessItem {
        key: "greet".to_string(),
        label: "打招呼话术".to_string(),
        level: if !needs_greet || greet_ready {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Blocked
        },
        message: if !needs_greet {
            "当前模式不使用打招呼话术".to_string()
        } else if greet_ready {
            "打招呼资源已配置".to_string()
        } else if greet_prompt_missing {
            "已启用 LLM 打招呼，请填写主动沟通提示词".to_string()
        } else {
            "请至少启用并配置一条有效的打招呼内容".to_string()
        },
        config_group: Some("greet".to_string()),
    });

    let needs_reply_config = matches!(mode, FlowMode::ReplyUnread | FlowMode::PollingReply);
    let replay_configs = config
        .job_profiles
        .iter()
        .map(|profile| &profile.replay_config)
        .collect::<Vec<_>>();
    // LLM 回复和正则模板是两条独立路径，任一开启就算启用了自动回复。
    // 只看模板开关会把「只开 LLM」的方案判成未启用，进而漏掉它对模型服务的依赖
    let auto_reply_configs = replay_configs
        .iter()
        .copied()
        .filter(|replay| replay.auto_reply_enabled())
        .collect::<Vec<_>>();
    let any_auto_reply = !auto_reply_configs.is_empty();
    let reply_prompt_missing = auto_reply_configs
        .iter()
        .any(|replay| replay.enable_llm && !replay.prompt_ready());
    let reply_ready = !needs_reply_config
        || (!reply_prompt_missing
            && auto_reply_configs
                .iter()
                .all(|replay| replay.enable_llm || replay.has_sendable_template()));
    items.push(ReadinessItem {
        key: "reply".to_string(),
        label: "自动回复".to_string(),
        level: if reply_ready {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Blocked
        },
        message: if !needs_reply_config {
            "当前模式不使用自动回复".to_string()
        } else if !any_auto_reply {
            "所有求职方案均未启用自动回复".to_string()
        } else if reply_ready {
            "自动回复资源已配置".to_string()
        } else if reply_prompt_missing {
            "已启用 AI 回复，请填写自动回复提示词".to_string()
        } else {
            "选择了仅规则回复，但没有配置可发送的话术".to_string()
        },
        config_group: Some("reply".to_string()),
    });

    let semantic_filter_needed =
        matches!(mode, FlowMode::JobHunting | FlowMode::PeriodicJobHunting)
            && config.job_filter_config.enable_semantic_filter;
    let semantic_intent_ready = !semantic_filter_needed
        || config
            .job_filter_config
            .semantic_filter_intent
            .as_deref()
            .is_some_and(|intent| !intent.trim().is_empty());
    items.push(ReadinessItem {
        key: "job_intent".to_string(),
        label: "岗位意图复核".to_string(),
        level: if semantic_intent_ready {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Blocked
        },
        message: if !semantic_filter_needed {
            "AI 岗位意图复核未启用".to_string()
        } else if semantic_intent_ready {
            "目标岗位要求已配置".to_string()
        } else {
            "AI 岗位意图复核已启用，请填写目标岗位要求".to_string()
        },
        config_group: Some("job".to_string()),
    });

    let llm_needed = match mode {
        FlowMode::ReplyUnread | FlowMode::PollingReply => {
            auto_reply_configs.iter().any(|replay| replay.enable_llm)
        }
        FlowMode::JobHunting | FlowMode::PeriodicJobHunting => {
            config.job_filter_config.enable_semantic_filter
                || platform == PlatformKind::Job51 || config.greet_config.llm_resource_ready()
        }
        FlowMode::SyncChatHistory => false,
    };
    items.push(ReadinessItem {
        key: "llm".to_string(),
        label: "大模型".to_string(),
        level: if !llm_needed || config.llm_active() {
            ReadinessLevel::Ready
        } else {
            ReadinessLevel::Blocked
        },
        message: if !llm_needed {
            "当前模式不依赖大模型".to_string()
        } else if config.llm_active() {
            "大模型服务已配置".to_string()
        } else if config.llm_configured() {
            "大模型已停用，请先启用模型服务".to_string()
        } else {
            "当前功能使用了大模型，请先配置模型服务".to_string()
        },
        config_group: Some("llm".to_string()),
    });

    if platform == PlatformKind::Job51 {
        let mode_supported = needs_job_filter || mode == FlowMode::SyncChatHistory;
        items.push(ReadinessItem {
            key: "platform_mode".into(),
            label: "平台功能".into(),
            level: if mode_supported {
                ReadinessLevel::Ready
            } else {
                ReadinessLevel::Blocked
            },
            message: "51job 支持单轮/周期投递与投递状态同步，不支持聊天".into(),
            config_group: None,
        });
        if needs_job_filter && !resume_ready {
            if let Some(item) = items.iter_mut().find(|item| item.key == "resume") {
                item.level = ReadinessLevel::Blocked;
                item.message = "请配置简历正文，用于直接投递的置信度判断".into();
            }
        }
    }
    let ready = !items
        .iter()
        .any(|item| item.level == ReadinessLevel::Blocked);
    let summary = vec![
        format!(
            "平台：{}",
            match platform {
                PlatformKind::Boss => "BOSS 直聘",
                PlatformKind::Liepin => "猎聘",
                PlatformKind::Job51 => "前程无忧",
            }
        ),
        format!("模式：{}", mode.display_name()),
        if query.is_empty() {
            "岗位关键词：未设置".to_string()
        } else {
            format!("岗位关键词：{query}")
        },
    ];

    ReadinessReport {
        ready,
        platform,
        mode,
        items,
        summary,
    }
}

// --- Job Task State ---

pub struct JobTaskRunningGuard;

impl Drop for JobTaskRunningGuard {
    fn drop(&mut self) {
        JOB_TASK_STOP_REQUESTED.store(false, Ordering::SeqCst);
        JOB_TASK_RUNNING.store(false, Ordering::SeqCst);
    }
}

pub fn get_job_task_status() -> JobTaskStatus {
    JobTaskStatus {
        running: JOB_TASK_RUNNING.load(Ordering::SeqCst),
        stopping: JOB_TASK_STOP_REQUESTED.load(Ordering::SeqCst),
    }
}

pub fn is_job_task_running() -> bool {
    JOB_TASK_RUNNING.load(Ordering::SeqCst)
}

pub fn stop_job_task() -> Result<(), String> {
    if !JOB_TASK_RUNNING.load(Ordering::SeqCst) {
        return Err("求职任务未在运行".to_string());
    }

    JOB_TASK_STOP_REQUESTED.store(true, Ordering::SeqCst);
    Ok(())
}

pub fn is_job_task_stop_requested() -> bool {
    CURRENT_JOB_TASK
        .with(|current| {
            current
                .borrow()
                .as_ref()
                .map(|(_, cancelled)| cancelled.load(Ordering::SeqCst))
        })
        .unwrap_or_else(|| JOB_TASK_STOP_REQUESTED.load(Ordering::SeqCst))
}

/// Stops only the worker owning the obstructed page; other platforms keep running.
pub fn request_current_job_task_stop() {
    let managed = CURRENT_JOB_TASK.with(|current| {
        if let Some((_, cancelled)) = current.borrow().as_ref() {
            cancelled.store(true, Ordering::SeqCst);
            true
        } else { false }
    });
    if !managed { JOB_TASK_STOP_REQUESTED.store(true, Ordering::SeqCst); }
}

/// Installs the cancellation state for one dedicated task worker.
///
/// The guard deliberately is not `Send`: it must be dropped on the worker thread that installed
/// it, at which point the thread-local context is cleared.
pub struct JobTaskContextGuard;

impl Drop for JobTaskContextGuard {
    fn drop(&mut self) {
        crate::rpa::resume_delivery::clear_task_cache();
        CURRENT_JOB_TASK.with(|current| *current.borrow_mut() = None);
    }
}

pub fn enter_job_task_context(task_id: String, cancelled: Arc<AtomicBool>) -> JobTaskContextGuard {
    CURRENT_JOB_TASK.with(|current| *current.borrow_mut() = Some((task_id, cancelled)));
    JobTaskContextGuard
}

/// 当前队列 worker 的任务标识。非队列兼容入口返回 None。
pub fn current_job_task_id() -> Option<String> {
    CURRENT_JOB_TASK.with(|current| {
        current
            .borrow()
            .as_ref()
            .map(|(task_id, _)| task_id.clone())
    })
}

fn has_managed_job_task_context() -> bool {
    CURRENT_JOB_TASK.with(|current| current.borrow().is_some())
}

pub fn try_start_job_task() -> Result<JobTaskRunningGuard, String> {
    let Ok(_) = JOB_TASK_RUNNING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
    else {
        return Err("求职任务正在运行".to_string());
    };
    JOB_TASK_STOP_REQUESTED.store(false, Ordering::SeqCst);
    // 自动分析的限额按「一次求职任务」计，新任务开始时归零
    crate::auto_analysis::reset_task_counter();
    Ok(JobTaskRunningGuard)
}

// --- Check Env ---

pub async fn check_env(platform: PlatformKind) -> Result<EnvCheckResult, anyhow::Error> {
    let result = match platform {
        PlatformKind::Boss => boss::handler::login_check().await?,
        PlatformKind::Liepin => liepin::handler::login_check().await?,
        PlatformKind::Job51 => job51::login_check().await?,
    };
    let success = result
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if success {
        Ok(EnvCheckResult::completed(platform))
    } else {
        let qr_base64 = match platform {
            PlatformKind::Boss => boss::handler::login().await?,
            PlatformKind::Liepin => liepin::handler::login().await?,
            PlatformKind::Job51 => job51::login().await?,
        };
        Ok(EnvCheckResult::login_required(
            platform,
            qr_base64,
            platform.login_message().to_string(),
        ))
    }
}

// --- RPA Flow ---

pub async fn execute_rpa_flow(
    platform: PlatformKind,
    mode: FlowMode,
    plan: Option<PeriodicPlan>,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    execute_rpa_flow_with_rotation(platform, mode, plan, config, &[]).await
}

pub async fn execute_rpa_flow_with_rotation(
    platform: PlatformKind,
    mode: FlowMode,
    plan: Option<PeriodicPlan>,
    config: &AppRuntimeConfig,
    rotation_configs: &[AppRuntimeConfig],
) -> Result<(), anyhow::Error> {
    if has_managed_job_task_context()
        && matches!(mode, FlowMode::ReplyUnread | FlowMode::SyncChatHistory)
    {
        let config = config.clone();
        return crate::browser::with_task_browser(|connection, main_tab| {
            Box::pin(async move {
                execute_rpa_flow_with_browser(connection, main_tab, platform, mode, plan, &config)
                    .await
            })
        })
        .await;
    }

    match mode {
        FlowMode::JobHunting => run_single_round_job_hunting(platform, config).await,
        FlowMode::ReplyUnread => {
            execute_reply_unread(platform, config).await?;
            Ok(())
        }
        FlowMode::SyncChatHistory => {
            let _sync_guard = try_acquire_platform_sync_guard(platform)
                .map_err(|msg| anyhow::anyhow!(msg))?;
            match platform {
                PlatformKind::Boss => {
                    boss::handler::sync_chat_history().await?;
                }
                PlatformKind::Liepin => {
                    liepin::handler::sync_chat_status().await?;
                }
                PlatformKind::Job51 => {
                    job51::sync_delivery_status().await?;
                }
            }
            Ok(())
        }
        FlowMode::PeriodicJobHunting => {
            let plan =
                schedule::resolve_plan(plan, Local::now()).map_err(|e| anyhow::anyhow!(e))?;
            periodic_job_hunting(
                &PeriodicTarget::NewTab(platform),
                config,
                &plan,
                rotation_configs,
            )
            .await
        }
        FlowMode::PollingReply => polling_reply(&ReplyTarget::NewTab(platform), config).await,
    }
}

/// Execute a queued task on its independent CDP connection and owned main tab.
pub async fn execute_rpa_flow_with_browser(
    connection: &ChromiumPage,
    main_tab: &Page,
    platform: PlatformKind,
    mode: FlowMode,
    plan: Option<PeriodicPlan>,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    match mode {
        FlowMode::JobHunting => {
            run_single_round_job_hunting_with(platform, config, |budget| async move {
                execute_job_hunting_on_page(connection, main_tab, platform, config, budget).await
            })
            .await
        }
        FlowMode::ReplyUnread => execute_reply_unread_on_page(main_tab, platform, config).await,
        FlowMode::SyncChatHistory => {
            let _sync_guard = try_acquire_platform_sync_guard(platform)
                .map_err(|msg| anyhow::anyhow!(msg))?;
            match platform {
                PlatformKind::Boss => {
                    boss::handler::sync_chat_history_on_page(main_tab).await?;
                }
                PlatformKind::Liepin => {
                    liepin::handler::sync_chat_status_on_page(main_tab).await?;
                }
                PlatformKind::Job51 => {
                    job51::sync_delivery_status_on_page(main_tab).await?;
                }
            }
            Ok(())
        }
        FlowMode::PeriodicJobHunting => {
            let plan =
                schedule::resolve_plan(plan, Local::now()).map_err(|e| anyhow::anyhow!(e))?;
            periodic_job_hunting(
                &PeriodicTarget::NewTab(platform),
                config,
                &plan,
                &[],
            )
            .await
        }
        FlowMode::PollingReply => {
            polling_reply(&ReplyTarget::NewTab(platform), config).await
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SingleRoundErrorAction {
    PlatformDailyCap,
    AuthExpired,
    SoftRiskCooldown,
    Other,
}

fn classify_single_round_error<E: FlowErrorInput + ?Sized>(error: &E) -> SingleRoundErrorAction {
    if let Some(flow_err) = error.rpa_flow_error() {
        return match flow_err {
            RpaFlowError::PlatformDailyCap(_) => SingleRoundErrorAction::PlatformDailyCap,
            RpaFlowError::AuthExpired(_) => SingleRoundErrorAction::AuthExpired,
            RpaFlowError::SoftRiskCooldown(_) => SingleRoundErrorAction::SoftRiskCooldown,
            RpaFlowError::RiskVerification(_) | RpaFlowError::BrowserDisconnected(_) => {
                SingleRoundErrorAction::Other
            }
        };
    }
    if is_platform_daily_cap_error(error) {
        SingleRoundErrorAction::PlatformDailyCap
    } else if is_soft_risk_cooldown_error(error) {
        SingleRoundErrorAction::SoftRiskCooldown
    } else if is_auth_expired_error(error) {
        SingleRoundErrorAction::AuthExpired
    } else {
        SingleRoundErrorAction::Other
    }
}

async fn run_single_round_job_hunting(
    platform: PlatformKind,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    run_single_round_job_hunting_with(platform, config, |budget| async move {
        execute_job_hunting(platform, config, budget).await
    })
    .await
}

async fn run_single_round_job_hunting_with<F, Fut>(
    platform: PlatformKind,
    config: &AppRuntimeConfig,
    mut run_once: F,
) -> Result<(), anyhow::Error>
where
    F: FnMut(RoundBudget) -> Fut,
    Fut: std::future::Future<Output = Result<(), anyhow::Error>>,
{
    let platform_str = platform.as_str();
    loop {
        if is_job_task_stop_requested() {
            logger::info("单轮求职任务已结束")?;
            return Ok(());
        }

        // 1. 平台每日沟通/投递上限跨日冻结检查（与周期投递统一）
        if crate::dao::sync_state_dao::is_daily_cap_hit_today(platform_str) {
            logger::warning(format!(
                "{platform_str} 今日已触发平台每日沟通/投递上限，本次单轮投递已跳过（次日自动恢复，或可在工作台手动解除保护状态）"
            ))?;
            crate::task::set_current_task_phase("今日平台上限已达 · 已跳过");
            return Ok(());
        }

        // 2. 软风控冷却期检查（如 code=37 触发的 2 小时冷却）
        if let Some(until_ms) = crate::dao::sync_state_dao::active_cooldown_until_ms(platform_str) {
            let cooldown_until = local_datetime_from_millis(until_ms).unwrap_or_else(|| {
                Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS)
            });
            logger::warning(format!(
                "{platform_str} 正处于风控冷却期至 {}，本次单轮投递已跳过（冷却结束后自动恢复，或可手动解除保护状态）",
                cooldown_until.format("%m-%d %H:%M")
            ))?;
            crate::task::set_current_task_phase(format!(
                "风控冷却中 · {}",
                cooldown_until.format("%H:%M")
            ));
            return Ok(());
        }

        // 3. 本地每日安全上限检查
        let daily_limit = config.periodic_delivery_config.max_greets_per_day;
        let today_count =
            crate::dao::job_detail_dao::count_today_for_platform(platform_str).unwrap_or(0);
        let Some(budget) = RoundBudget::for_single_round(daily_limit, today_count) else {
            logger::info(format!(
                "今日 {} 已建联 {} 条，已达每日安全上限 {} 条，本次单轮投递跳过（可在「运行与防封」调整每日上限）",
                platform_str, today_count, daily_limit
            ))?;
            crate::task::set_current_task_phase("已达今日上限 · 已跳过");
            return Ok(());
        };

        match run_once(budget).await {
            Ok(()) => return Ok(()),
            Err(error) => {
                let error_text = format!("{error:#}");
                match classify_single_round_error(&error) {
                    SingleRoundErrorAction::PlatformDailyCap => {
                        let today = Local::now().format("%Y-%m-%d").to_string();
                        let _ = crate::dao::sync_state_dao::mark_daily_cap_hit(platform_str, &today);
                        logger::warning(format!(
                            "{platform_str} 触发平台每日沟通/投递上限，已记录今日冻结标记：{error_text}"
                        ))?;
                        return Err(error);
                    }
                    SingleRoundErrorAction::AuthExpired => {
                        logger::warning(format!(
                            "检测到登录态失效，单轮求职已暂停等待人工重新登录：{error_text}"
                        ))?;
                        if !crate::notification::risk_alert_sent_recently(Duration::from_secs(5)) {
                            crate::notification::notify_current(
                                crate::notification::NotificationEvent::RiskAlert,
                                format!(
                                    "{platform_str} 单轮求职检测到登录态失效，已暂停等待重新登录"
                                ),
                                error_text.clone(),
                            );
                        }
                        if current_job_task_id().is_some() {
                            crate::task::pause_current_for_auth(error_text);
                            if !crate::task::wait_while_current_auth_paused() {
                                logger::info("单轮求职任务已结束")?;
                                return Ok(());
                            }
                            logger::info("检测到人工恢复指令，继续执行单轮求职")?;
                            continue;
                        }
                        return Err(error.context("检测到登录态失效，单轮求职已中止"));
                    }
                    SingleRoundErrorAction::SoftRiskCooldown => {
                        let cooldown_until =
                            Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS);
                        let _ = crate::dao::sync_state_dao::set_cooldown_until(
                            platform_str,
                            cooldown_until.timestamp_millis(),
                        );
                        logger::warning(format!(
                            "{platform_str} 触发风控限制（code=37），已记录 2 小时冷却至 {}：{error_text}",
                            cooldown_until.format("%m-%d %H:%M")
                        ))?;
                        return Err(error);
                    }
                    SingleRoundErrorAction::Other => return Err(error),
                }
            }
        }
    }
}

async fn execute_job_hunting(
    platform: PlatformKind,
    config: &AppRuntimeConfig,
    budget: RoundBudget,
) -> Result<(), anyhow::Error> {
    let config = config.clone();
    crate::browser::with_task_browser(|connection, main_tab| {
        Box::pin(async move {
            execute_job_hunting_on_page(connection, main_tab, platform, &config, budget).await
        })
    })
    .await
}

async fn execute_reply_unread(
    platform: PlatformKind,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    let config = config.clone();
    crate::browser::with_task_browser(|_, main_tab| {
        Box::pin(async move { execute_reply_unread_on_page(main_tab, platform, &config).await })
    })
    .await
}

fn platform_display_name(platform: PlatformKind) -> &'static str {
    match platform {
        PlatformKind::Boss => "BOSS 直聘",
        PlatformKind::Liepin => "猎聘",
        PlatformKind::Job51 => "前程无忧",
    }
}

fn evaluate_login_preflight(
    platform: PlatformKind,
    verdict: LoginPreflightVerdict,
) -> Result<(), anyhow::Error> {
    let label = platform_display_name(platform);
    match verdict {
        LoginPreflightVerdict::LoggedIn => Ok(()),
        LoginPreflightVerdict::LoggedOut(reason) => Err(RpaFlowError::auth_expired(format!(
            "{label} 登录态已失效，已跳过本轮搜索与筛选（{reason}），请重新登录后恢复任务"
        ))),
        LoginPreflightVerdict::Unknown(reason) => {
            let _ = logger::warning(format!(
                "{label} 登录预检未获得明确结论（{reason}），继续进入岗位扫描"
            ));
            Ok(())
        }
    }
}

async fn preflight_login_on_page(
    main_tab: &Page,
    platform: PlatformKind,
) -> Result<(), anyhow::Error> {
    crate::task::set_current_task_phase("检查登录状态");
    let verdict = match platform {
        PlatformKind::Boss => boss::handler::preflight_login_on_page(main_tab)?,
        PlatformKind::Liepin => liepin::handler::preflight_login_on_page(main_tab)?,
        PlatformKind::Job51 => job51::preflight_login_on_page(main_tab).await?,
    };
    evaluate_login_preflight(platform, verdict)
}

async fn execute_job_hunting_on_page(
    connection: &ChromiumPage,
    main_tab: &Page,
    platform: PlatformKind,
    config: &AppRuntimeConfig,
    budget: RoundBudget,
) -> Result<(), anyhow::Error> {
    preflight_login_on_page(main_tab, platform).await?;
    if is_job_task_stop_requested() {
        return Ok(());
    }
    match platform {
        PlatformKind::Boss => {
            boss::handler::position_say_hello_on_page(connection, main_tab, config, budget).await
        }
        PlatformKind::Liepin => {
            liepin::handler::position_say_hello_on_page(connection, main_tab, config, budget).await
        }
        PlatformKind::Job51 => job51::deliver_on_page(connection, main_tab, config, budget).await,
    }
}

async fn execute_reply_unread_on_page(
    main_tab: &Page,
    platform: PlatformKind,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    match platform {
        PlatformKind::Boss => {
            boss::handler::reply_unread_on_page(main_tab, config).await?;
        }
        PlatformKind::Liepin => {
            liepin::handler::reply_unread_on_page(main_tab, config).await?;
        }
        PlatformKind::Job51 => anyhow::bail!("51job 不支持聊天任务"),
    }
    Ok(())
}

pub const PLATFORM_DAILY_CAP_PREFIX: &str = "[PLATFORM_DAILY_CAP]";

const SOFT_RISK_COOLDOWN_SECS: i64 = 2 * 60 * 60;

/// 判断错误是否表示平台侧每日沟通/投递上限已满（应冻结投递至次日首个时段，而非终止长驻任务）。
/// 优先识别强类型 [`RpaFlowError`]，对未包装字符串保留兼容兜底。
pub(crate) fn is_platform_daily_cap_error<E: FlowErrorInput + ?Sized>(error: &E) -> bool {
    if let Some(flow_err) = error.rpa_flow_error() {
        return matches!(flow_err, RpaFlowError::PlatformDailyCap(_));
    }
    let error_text = error.error_message();
    let lower = error_text.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "[platform_daily_cap]",
        "今日沟通人数已达上限",
        "今日沟通次数已达上限",
        "今日沟通已达上限",
        "51job详情页要求处理：limit",
        "51job投递中断：limit",
        "投递上限",
        "沟通次数已用完",
    ];
    KEYWORDS.iter().any(|keyword| lower.contains(keyword))
}

fn is_auth_expired_error_text(error_text: &str) -> bool {
    let lower = error_text.to_ascii_lowercase();
    // 沟通页冷加载超时文案带有“页面可能未登录或未加载完成”诊断提示，不是确凿的登录失效信号
    const LOAD_TIMEOUT_EXCLUSIONS: &[&str] = &[
        "可能未登录或未加载完成",
        "等待会话列表加载超时",
        "等待会话分类标签超时",
    ];
    if LOAD_TIMEOUT_EXCLUSIONS
        .iter()
        .any(|pattern| lower.contains(pattern))
    {
        return false;
    }
    // 安全验证 / 风控提示文案有时会附带“请完成验证或重新登录”之类人工指引，
    // 绝不能因命中“重新登录”而被误路由为登录失效。
    const RISK_VERIFICATION_EXCLUSIONS: &[&str] = &[
        "安全验证",
        "滑块",
        "滑动验证",
        "人机验证",
        "访问验证",
        "网页验证",
        "blocked-modal",
        "风控",
        "captcha",
        "code=37",
    ];
    if RISK_VERIFICATION_EXCLUSIONS
        .iter()
        .any(|pattern| lower.contains(pattern))
    {
        return false;
    }
    const KEYWORDS: &[&str] = &[
        "登录态已失效",
        "登录态失效",
        "登录已失效",
        "需要重新扫码",
        "未检测到登录",
        "未登录",
        "重新登录",
        "请确认已登录",
        "请先确认已登录",
        "停留在猎聘登录入口",
        "要求处理：login",
        "投递中断：login",
        "需要处理\"login\"",
    ];
    KEYWORDS.iter().any(|keyword| lower.contains(keyword))
}

/// 判断错误是否属于登录态失效（应暂停任务等待用户重新登录后手动恢复）。
/// 优先识别强类型 [`RpaFlowError`]，对未包装字符串保留兼容兜底。
pub(crate) fn is_auth_expired_error<E: FlowErrorInput + ?Sized>(error: &E) -> bool {
    if let Some(flow_err) = error.rpa_flow_error() {
        return matches!(flow_err, RpaFlowError::AuthExpired(_));
    }
    is_auth_expired_error_text(&error.error_message())
}

fn is_soft_risk_cooldown_error<E: FlowErrorInput + ?Sized>(error: &E) -> bool {
    if let Some(flow_err) = error.rpa_flow_error() {
        return matches!(flow_err, RpaFlowError::SoftRiskCooldown(_));
    }
    error.error_message().to_ascii_lowercase().contains("code=37")
}

fn is_browser_disconnected_flow_error(error: &anyhow::Error) -> bool {
    matches!(
        downcast_rpa_flow_error(error),
        Some(RpaFlowError::BrowserDisconnected(_))
    ) || crate::browser::is_browser_disconnected_error(error)
}

fn local_datetime_from_millis(ts_ms: i64) -> Option<DateTime<Local>> {
    chrono::DateTime::from_timestamp_millis(ts_ms).map(|dt| dt.with_timezone(&Local))
}

/// 判断错误是否属于需要立即告警（并在周期投递中立即熔断）的风控、安全验证或登录失效异常。
/// 优先识别强类型 [`RpaFlowError`]，对未包装字符串保留兼容兜底。
pub(crate) fn is_fatal_risk_or_auth_error<E: FlowErrorInput + ?Sized>(error: &E) -> bool {
    if let Some(flow_err) = error.rpa_flow_error() {
        return matches!(
            flow_err,
            RpaFlowError::AuthExpired(_)
                | RpaFlowError::RiskVerification(_)
                | RpaFlowError::SoftRiskCooldown(_)
        );
    }
    let error_text = error.error_message();
    if is_auth_expired_error_text(&error_text) {
        return true;
    }
    let lower = error_text.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "code=37",
        "风控",
        "安全验证",
        "网页验证",
        "滑块",
        "滑动验证",
        "人机验证",
        "访问验证",
        "验证码",
        "captcha",
        "blocked-modal",
        "要求处理：blocked",
        "投递中断：blocked",
    ];
    KEYWORDS.iter().any(|keyword| lower.contains(keyword))
}

/// 判断回复未读链路中单个会话或发送步骤抛出的错误是否必须立即中断整轮并向上透传
/// （浏览器断连、登录态失效、风控/安全验证拦截或平台每日上限）。
pub(crate) fn should_abort_reply_round(error: &anyhow::Error) -> bool {
    if downcast_rpa_flow_error(error).is_some() {
        return true;
    }
    if crate::browser::is_browser_disconnected_error(error) {
        return true;
    }
    is_platform_daily_cap_error(error)
        || is_auth_expired_error(error)
        || is_soft_risk_cooldown_error(error)
        || is_fatal_risk_or_auth_error(error)
}

const MAX_CONSECUTIVE_REPLY_FAILURES: u32 = 5;
const REPLY_FAILURE_BACKOFF_MAX_SECS: u64 = 30 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdlePolicy {
    /// 正常轮间/非投递时段空闲：允许间歇状态同步与自动回复。
    NormalWithChat,
    /// 今日已达投递/沟通上限：冻结投递，空闲期仍可同步状态与回复已有未读会话。
    DailyCapChatOnly,
    /// 风控冷却期（如 BOSS code=37）：严格静默休眠，零浏览器与接口请求。
    RiskCooldownSilent,
}

impl IdlePolicy {
    fn allows_chat_activity(self, supports_chat: bool) -> bool {
        supports_chat && !matches!(self, Self::RiskCooldownSilent)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplyErrorDisposition {
    /// 登录态失效：暂停任务等待人工重新登录（无任务上下文时中止）。
    PauseForAuth,
    /// 软风控限流（如 BOSS code=37）：记录冷却期并静默休眠，零请求。
    SoftRiskCooldown,
    /// 致命风控/安全验证（滑块、验证码、安全验证弹窗等）：立即告警并中止，绝不吞掉重撞。
    AbortFatalRisk,
    /// 平台每日沟通/投递上限：记录今日冻结标记，避免同日继续空转重撞。
    PlatformDailyCap,
    /// 普通瞬时错误（超时、网络抖动等）：计数并指数退避，超过熔断上限后中止。
    RetryWithBackoff,
}

pub(crate) fn classify_reply_error<E: FlowErrorInput + ?Sized>(error: &E) -> ReplyErrorDisposition {
    if let Some(flow_err) = error.rpa_flow_error() {
        return match flow_err {
            RpaFlowError::PlatformDailyCap(_) => ReplyErrorDisposition::PlatformDailyCap,
            RpaFlowError::AuthExpired(_) => ReplyErrorDisposition::PauseForAuth,
            RpaFlowError::SoftRiskCooldown(_) => ReplyErrorDisposition::SoftRiskCooldown,
            RpaFlowError::RiskVerification(_) => ReplyErrorDisposition::AbortFatalRisk,
            RpaFlowError::BrowserDisconnected(_) => ReplyErrorDisposition::RetryWithBackoff,
        };
    }
    if is_platform_daily_cap_error(error) {
        ReplyErrorDisposition::PlatformDailyCap
    } else if is_soft_risk_cooldown_error(error) {
        ReplyErrorDisposition::SoftRiskCooldown
    } else if is_auth_expired_error(error) {
        ReplyErrorDisposition::PauseForAuth
    } else if is_fatal_risk_or_auth_error(error) {
        ReplyErrorDisposition::AbortFatalRisk
    } else {
        ReplyErrorDisposition::RetryWithBackoff
    }
}

/// 连续普通失败时的退避等待秒数（指数退避，上限 30 分钟）。
/// 在常规轮询间隔 `base_wake_secs` 基础上按 2^failures 放大，避免固定频率反复重试。
fn reply_failure_sleep_seconds(base_wake_secs: u64, consecutive_failures: u32) -> u64 {
    if consecutive_failures == 0 {
        return base_wake_secs;
    }
    let multiplier = 1u64 << consecutive_failures.min(4);
    let base = base_wake_secs.max(30);
    base.saturating_mul(multiplier)
        .min(REPLY_FAILURE_BACKOFF_MAX_SECS)
        .max(base_wake_secs)
}

enum ReplyTarget {
    NewTab(PlatformKind),
}

impl ReplyTarget {
    fn platform(&self) -> PlatformKind {
        match self {
            Self::NewTab(platform) => *platform,
        }
    }
}

async fn run_reply_round(
    target: &ReplyTarget,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    // 回复同样要拟人：给 HR 打字这件事比投递更该像人，对面是个真人在看。
    // 这里自己装而不是沿用投递那份——空闲期的回复跑在投递的节奏器之外，
    // 独立轮询任务更是压根没有投递循环
    let _persona = humanize::scoped_persona(humanize::Persona::today(&config.humanize_config, 0));
    match target {
        ReplyTarget::NewTab(platform) => execute_reply_unread(*platform, config).await,
    }
}

/// 只轮询回复、不投递的长驻任务。
///
/// 偶发瞬时超时允许指数退避重试，但遇到登录失效、软风控冷却（code=37）、安全验证/致命风控、
/// 平台每日上限或连续失败达到熔断上限时必须立即暂停/静默冷却/中止，绝不吞错高频重撞。
async fn polling_reply(
    target: &ReplyTarget,
    config: &AppRuntimeConfig,
) -> Result<(), anyhow::Error> {
    // 不在活跃时段时每分钟醒一次重新判断。每次都打日志的话，挂一夜就是几百条噪声，
    // 真正有用的回复记录会被冲得找不到，所以只在活跃状态翻转的那一次打。
    //
    // 初值取 true 而不是 None：任务刚启动就打一句「恢复轮询」读着像是从中断里
    // 爬起来，而这时它才刚开始。真正该说话的是第一次停下来
    let mut was_active = true;
    let mut consecutive_failures = 0u32;
    let platform_str = target.platform().as_str();

    loop {
        if is_job_task_stop_requested() {
            logger::info("轮询回复任务已结束")?;
            return Ok(());
        }

        if let Some(until_ms) = crate::dao::sync_state_dao::active_cooldown_until_ms(platform_str) {
            let cooldown_until = local_datetime_from_millis(until_ms).unwrap_or_else(|| {
                Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS)
            });
            logger::info(format!(
                "{platform_str} 正处于风控冷却期，轮询回复静默休眠至 {}",
                cooldown_until.format("%m-%d %H:%M")
            ))?;
            crate::task::set_current_task_phase(format!(
                "风控冷却中 · {}",
                cooldown_until.format("%H:%M")
            ));
            if !sleep_until_interruptible(cooldown_until).await {
                logger::info("轮询回复任务已结束")?;
                return Ok(());
            }
            continue;
        }

        if polling::is_active_now(&config.reply_polling_config) {
            crate::task::set_current_task_phase("轮询未读回复中");
            match run_reply_round(target, config).await {
                Ok(()) => {
                    consecutive_failures = 0;
                }
                Err(error) => {
                    let error_text = format!("{error:#}");
                    match classify_reply_error(&error) {
                        ReplyErrorDisposition::PauseForAuth => {
                            logger::warning(format!(
                                "检测到登录态失效，轮询回复已暂停等待重新登录：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{platform_str} 轮询回复检测到登录态失效，已暂停等待重新登录"
                                    ),
                                    error_text.clone(),
                                );
                            }
                            if current_job_task_id().is_some() {
                                crate::task::pause_current_for_auth(error_text);
                                if !crate::task::wait_while_current_auth_paused() {
                                    logger::info("轮询回复任务已结束")?;
                                    return Ok(());
                                }
                                consecutive_failures = 0;
                                logger::info("检测到人工恢复指令，继续执行轮询回复")?;
                                continue;
                            }
                            return Err(error.context("检测到登录态失效，轮询回复已中止"));
                        }
                        ReplyErrorDisposition::SoftRiskCooldown => {
                            let cooldown_until =
                                Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS);
                            let _ = crate::dao::sync_state_dao::set_cooldown_until(
                                platform_str,
                                cooldown_until.timestamp_millis(),
                            );
                            consecutive_failures = 0;
                            logger::warning(format!(
                                "{platform_str} 轮询回复触发风控限制（code=37），已进入 2 小时静默冷却至 {}（冷却期零请求）：{error_text}",
                                cooldown_until.format("%m-%d %H:%M")
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{platform_str} 轮询回复触发风控冷却（code=37），静默冷却至 {}",
                                        cooldown_until.format("%m-%d %H:%M")
                                    ),
                                    error_text,
                                );
                            }
                            crate::task::set_current_task_phase(format!(
                                "风控冷却中 · {}",
                                cooldown_until.format("%H:%M")
                            ));
                            if !sleep_until_interruptible(cooldown_until).await {
                                logger::info("轮询回复任务已结束")?;
                                return Ok(());
                            }
                            continue;
                        }
                        ReplyErrorDisposition::AbortFatalRisk => {
                            logger::error(format!(
                                "轮询回复检测到风控/安全验证，任务已立即中止：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!("{platform_str} 轮询回复触发风控/验证中断"),
                                    error_text,
                                );
                            }
                            return Err(
                                error.context("检测到风控/安全验证，轮询回复已立即中止")
                            );
                        }
                        ReplyErrorDisposition::PlatformDailyCap => {
                            let today = Local::now().format("%Y-%m-%d").to_string();
                            let _ =
                                crate::dao::sync_state_dao::mark_daily_cap_hit(platform_str, &today);
                            logger::error(format!(
                                "{platform_str} 轮询回复触发平台每日沟通上限，已中止任务：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!("{platform_str} 轮询回复触发平台每日上限"),
                                    error_text,
                                );
                            }
                            return Err(error.context("触发平台每日沟通上限，轮询回复已中止"));
                        }
                        ReplyErrorDisposition::RetryWithBackoff => {
                            consecutive_failures += 1;
                            if consecutive_failures >= MAX_CONSECUTIVE_REPLY_FAILURES {
                                logger::error(format!(
                                    "轮询回复连续 {MAX_CONSECUTIVE_REPLY_FAILURES} 轮失败，已触发熔断中止任务：{error_text}"
                                ))?;
                                if !crate::notification::risk_alert_sent_recently(
                                    Duration::from_secs(5),
                                ) {
                                    crate::notification::notify_current(
                                        crate::notification::NotificationEvent::RiskAlert,
                                        format!(
                                            "{platform_str} 轮询回复连续失败熔断"
                                        ),
                                        error_text,
                                    );
                                }
                                return Err(error.context(format!(
                                    "轮询回复连续 {MAX_CONSECUTIVE_REPLY_FAILURES} 轮失败，已触发熔断中止任务"
                                )));
                            }
                            logger::warning(format!(
                                "本轮自动回复失败（连续第 {consecutive_failures}/{MAX_CONSECUTIVE_REPLY_FAILURES} 次），将指数退避后重试: {error_text}"
                            ))?;
                        }
                    }
                }
            }
        }

        let wake = polling::next_wake_now(&config.reply_polling_config);
        let active = matches!(wake, polling::NextWake::Sleep(_));
        if was_active != active {
            logger::info(if active {
                "已进入自动回复时段，恢复轮询"
            } else {
                "当前不在自动回复时段，暂停轮询"
            })?;
            was_active = active;
        }

        let sleep_secs = if active {
            reply_failure_sleep_seconds(wake.seconds(), consecutive_failures)
        } else {
            wake.seconds()
        };
        let wake_at =
            Local::now() + chrono::Duration::seconds(sleep_secs.min(i64::MAX as u64) as i64);
        crate::task::set_current_task_phase(if active {
            format!("等待下轮 · {}", wake_at.format("%H:%M"))
        } else {
            format!("等待回复时段 · {}", wake_at.format("%H:%M"))
        });

        if !sleep_interruptible(sleep_secs).await {
            logger::info("轮询回复任务已结束")?;
            return Ok(());
        }
    }
}

/// 连续多少轮投递失败即终止整个周期任务。
///
/// 单轮失败不该拖垮长驻任务——岗位列表加载超时、平台偶发风控这类错误下一轮多半
/// 就好了。但连着失败就不是偶发，多半是登录失效或触发了安全验证，再转下去只是空转
const MAX_CONSECUTIVE_ROUND_FAILURES: u32 = 3;

enum PeriodicTarget {
    NewTab(PlatformKind),
}

impl PeriodicTarget {
    fn platform(&self) -> PlatformKind {
        match self {
            Self::NewTab(platform) => *platform,
        }
    }
    fn supports_chat(&self) -> bool { !matches!(self, Self::NewTab(PlatformKind::Job51)) }
    fn reply_target(&self) -> ReplyTarget {
        match self {
            Self::NewTab(platform) => ReplyTarget::NewTab(*platform),
        }
    }

    async fn deliver(
        &self,
        config: &AppRuntimeConfig,
        budget: RoundBudget,
    ) -> Result<(), anyhow::Error> {
        match self {
            Self::NewTab(platform) => execute_job_hunting(*platform, config, budget).await,
        }
    }

    async fn sync_chat_history(&self) -> Result<(), anyhow::Error> {
        let Ok(_sync_guard) = try_acquire_platform_sync_guard(self.platform()) else {
            let _ = logger::info("已有状态同步在运行，跳过本次周期间歇同步");
            return Ok(());
        };
        match self {
            Self::NewTab(PlatformKind::Boss) => {
                crate::browser::with_task_browser(|_, main_tab| {
                    Box::pin(async move {
                        boss::handler::sync_chat_history_on_page(main_tab).await?;
                        Ok(())
                    })
                })
                .await
            }
            Self::NewTab(PlatformKind::Liepin) => {
                crate::browser::with_task_browser(|_, main_tab| {
                    Box::pin(async move {
                        liepin::handler::sync_chat_status_on_page(main_tab).await?;
                        Ok(())
                    })
                })
                .await
            }
            Self::NewTab(PlatformKind::Job51) => {
                crate::browser::with_task_browser(|_, main_tab| {
                    Box::pin(async move {
                        job51::sync_delivery_status_on_page(main_tab).await?;
                        Ok(())
                    })
                })
                .await
            }
        }
    }
}

fn resolve_periodic_rotation_configs(
    config: &AppRuntimeConfig,
    plan: &PeriodicPlan,
    rotation_configs: &[AppRuntimeConfig],
) -> Vec<AppRuntimeConfig> {
    if !rotation_configs.is_empty() {
        return rotation_configs.to_vec();
    }
    if !plan.profile_ids.is_empty() {
        let mut resolved: Vec<AppRuntimeConfig> = plan
            .profile_ids
            .iter()
            .filter_map(|pid| {
                crate::config::resolve_job_profile(config, Some(pid.as_str()))
                    .ok()
                    .map(|resolved| resolved.config)
            })
            .collect();
        if let Some(active) = config.active_job_profile.as_ref() {
            if let Some(pos) = resolved.iter().position(|cfg| {
                cfg.active_job_profile
                    .as_ref()
                    .is_some_and(|item| item.id == active.id)
            }) {
                let first = resolved.remove(pos);
                resolved.insert(0, first);
            } else {
                resolved.insert(0, config.clone());
            }
        }
        if !resolved.is_empty() {
            return resolved;
        }
    }
    vec![config.clone()]
}

fn local_daily_cap_freeze_until(plan: &PeriodicPlan, now: DateTime<Local>) -> DateTime<Local> {
    schedule::next_day_first_window_start(plan, now)
}

/// 浏览器断连重试前重算剩余预算：
/// 1. 扣除断连前本轮已落库的投递数（`today_after.saturating_sub(today_before)`），避免单轮上限翻倍；
/// 2. 再按最新 `today_after` 重新对齐 `daily_limit`，防止断连重试突破当日安全上限。
/// 返回 `None` 表示本轮或当日配额已耗尽，应跳过重连重试。
fn retry_budget_after_disconnect(
    initial_budget: RoundBudget,
    daily_limit: u32,
    today_before: u32,
    today_after: u32,
) -> Option<RoundBudget> {
    let spent_in_attempt = today_after.saturating_sub(today_before);
    let remaining_round_budget = if initial_budget.max_greets > 0 {
        let left = initial_budget.max_greets.saturating_sub(spent_in_attempt);
        if left == 0 {
            return None;
        }
        RoundBudget {
            max_greets: left,
            ..initial_budget
        }
    } else {
        initial_budget
    };
    remaining_round_budget.clamp_to_daily_limit(daily_limit, today_after)
}

/// 周期投递主循环。
///
/// 每次转到循环顶部都重新问一遍计划「现在该干嘛」，而不是自己记状态：任务可能
/// 一挂就是几天，跨过午夜、跨过投递时段边界，靠增量推算迟早会算歪
async fn periodic_job_hunting(
    target: &PeriodicTarget,
    config: &AppRuntimeConfig,
    plan: &PeriodicPlan,
    rotation_configs: &[AppRuntimeConfig],
) -> Result<(), anyhow::Error> {
    let base_budget = RoundBudget::from_plan(plan);
    let effective_rotation = resolve_periodic_rotation_configs(config, plan, rotation_configs);
    let platform_str = target.platform().as_str();
    let mut consecutive_failures = 0u32;
    // 时段外每轮都播报一次「暂停中」会把日志刷满，只在刚进入暂停时说一次
    let mut pause_announced = false;
    let mut force_cautious_humanize = false;
    let mut round_idx = 0usize;

    loop {
        if is_job_task_stop_requested() {
            logger::info("周期性投递任务已结束")?;
            return Ok(());
        }

        match schedule::plan_state(plan, Local::now()) {
            PeriodicState::Finished => {
                logger::info("已到设定的结束时间，周期投递任务结束")?;
                return Ok(());
            }
            PeriodicState::Idle(open_at) => {
                if !pause_announced {
                    logger::info(format!(
                        "当前不在投递时段（{}），暂停投递，{} 恢复",
                        schedule::describe_windows(&plan.windows),
                        open_at.format("%m-%d %H:%M"),
                    ))?;
                    pause_announced = true;
                }
                let idle_phase = format!("等待投递时段 · {}", open_at.format("%H:%M"));
                if !idle_until(
                    target,
                    config,
                    open_at,
                    &idle_phase,
                    IdlePolicy::NormalWithChat,
                )
                .await?
                {
                    logger::info("周期性投递任务已结束")?;
                    return Ok(());
                }
            }
            PeriodicState::Deliver => {
                pause_announced = false;
                let active_config = &effective_rotation[round_idx % effective_rotation.len()];
                let mut round_config = active_config.clone();
                if force_cautious_humanize {
                    round_config.humanize_config.enabled = true;
                    round_config.humanize_config.intensity =
                        crate::config::HumanizeIntensity::Cautious;
                    if round_config.humanize_config.persona_seed == 0 {
                        round_config.humanize_config.persona_seed = 0x5f37_59df_u64;
                    }
                }

                // 1. 平台每日沟通/投递上限跨日冻结检查
                if crate::dao::sync_state_dao::is_daily_cap_hit_today(platform_str) {
                    let next_day_at = schedule::next_day_first_window_start(plan, Local::now());
                    logger::info(format!(
                        "{} 今日已触发平台每日沟通上限，冻结投递至 {}（等待期间继续处理未读消息）",
                        platform_str,
                        next_day_at.format("%m-%d %H:%M")
                    ))?;
                    if !idle_until(
                        target,
                        &round_config,
                        next_day_at,
                        "已达今日上限 · 仅盯回复",
                        IdlePolicy::DailyCapChatOnly,
                    )
                    .await?
                    {
                        logger::info("周期性投递任务已结束")?;
                        return Ok(());
                    }
                    continue;
                }

                // 2. 软风控冷却期检查（如 code=37 触发的 2 小时静默冷却）
                if let Some(until_ms) =
                    crate::dao::sync_state_dao::active_cooldown_until_ms(platform_str)
                {
                    let mut cooldown_until = local_datetime_from_millis(until_ms).unwrap_or_else(
                        || Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS),
                    );
                    if let Some(deadline) = plan.run_until {
                        cooldown_until = cooldown_until.min(deadline);
                    }
                    logger::info(format!(
                        "{} 正处于风控冷却期，静默休眠至 {}（冷却期零请求，暂停同步与自动回复）",
                        platform_str,
                        cooldown_until.format("%m-%d %H:%M")
                    ))?;
                    let cooldown_phase = format!("风控冷却中 · {}", cooldown_until.format("%H:%M"));
                    if !idle_until(
                        target,
                        &round_config,
                        cooldown_until,
                        &cooldown_phase,
                        IdlePolicy::RiskCooldownSilent,
                    )
                    .await?
                    {
                        logger::info("周期性投递任务已结束")?;
                        return Ok(());
                    }
                    continue;
                }

                let daily_limit = plan.max_greets_per_day;
                let today_count = crate::dao::job_detail_dao::count_today_for_platform(
                    platform_str,
                )
                .unwrap_or(0);

                // 每轮重新掷一次：用户设的 30 条是量级不是配额，每轮都精确停在
                // 第 30 条、每次都隔整 30 分钟，这个「精确」本身就是机器特征。
                // 抖动只作用于本轮，计划快照始终保持用户提交时的样子
                let persona =
                    humanize::Persona::today(&round_config.humanize_config, base_budget.max_greets);
                let shaped_budget = match persona.as_ref() {
                    Some(persona) => persona.shape_budget(base_budget, humanize::roll()),
                    None => base_budget,
                };
                let Some(budget) = shaped_budget.clamp_to_daily_limit(daily_limit, today_count) else {
                    let next_day_at = local_daily_cap_freeze_until(plan, Local::now());
                    logger::info(format!(
                        "今日已建联 {} 条，已达每日安全上限 {} 条，冻结投递至 {}（等待期间继续处理未读消息）",
                        today_count,
                        daily_limit,
                        next_day_at.format("%m-%d %H:%M")
                    ))?;
                    if !idle_until(
                        target,
                        &round_config,
                        next_day_at,
                        "已达今日上限 · 仅盯回复",
                        IdlePolicy::DailyCapChatOnly,
                    )
                    .await?
                    {
                        logger::info("周期性投递任务已结束")?;
                        return Ok(());
                    }
                    continue;
                };
                if effective_rotation.len() > 1 {
                    let profile_label = round_config
                        .active_job_profile
                        .as_ref()
                        .map(|profile| profile.name.as_str())
                        .unwrap_or("默认求职方案");
                    logger::info(format!(
                        "开始执行第 {} 轮周期性投递（轮转方案 {}/{}：{}）",
                        round_idx + 1,
                        (round_idx % effective_rotation.len()) + 1,
                        effective_rotation.len(),
                        profile_label
                    ))?;
                } else {
                    logger::info("开始执行本轮周期性投递")?;
                }
                let started = Instant::now();
                let delivery_result = match target.deliver(&round_config, budget).await {
                    Ok(()) => Ok(()),
                    Err(first_error)
                        if is_browser_disconnected_flow_error(&first_error)
                            && !is_job_task_stop_requested() =>
                    {
                        logger::warning(format!(
                            "检测到浏览器连接断开，2 秒后自动重连并重试本轮投递：{first_error:#}"
                        ))?;
                        if !sleep_interruptible(2).await {
                            logger::info("周期性投递任务已结束")?;
                            return Ok(());
                        }
                        let retry_today_count =
                            crate::dao::job_detail_dao::count_today_for_platform(platform_str)
                                .unwrap_or(today_count);
                        match retry_budget_after_disconnect(
                            budget,
                            daily_limit,
                            today_count,
                            retry_today_count,
                        ) {
                            Some(retry_budget) => {
                                target.deliver(&round_config, retry_budget).await
                            }
                            None => {
                                logger::info(format!(
                                    "浏览器断连前今日 {} 已建联 {} 条，剩余配额已耗尽，跳过重连重试",
                                    platform_str, retry_today_count
                                ))?;
                                Ok(())
                            }
                        }
                    }
                    Err(error) => Err(error),
                };

                match delivery_result {
                    Ok(()) => {
                        consecutive_failures = 0;
                        round_idx = round_idx.wrapping_add(1);
                    }
                    Err(error) => {
                        let error_text = format!("{error:#}");
                        if is_platform_daily_cap_error(&error) {
                            let today = Local::now().format("%Y-%m-%d").to_string();
                            let _ = crate::dao::sync_state_dao::mark_daily_cap_hit(
                                platform_str,
                                &today,
                            );
                            let next_day_at =
                                schedule::next_day_first_window_start(plan, Local::now());
                            consecutive_failures = 0;
                            logger::warning(format!(
                                "{} 触发平台每日沟通/投递上限，已自动冻结投递至 {}（等待期间继续处理未读消息）：{error_text}",
                                platform_str,
                                next_day_at.format("%m-%d %H:%M")
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{} 今日沟通上限已满，冻结投递至 {}",
                                        platform_str,
                                        next_day_at.format("%m-%d %H:%M")
                                    ),
                                    error_text,
                                );
                            }
                            if !idle_until(
                                target,
                                &round_config,
                                next_day_at,
                                "已达今日上限 · 仅盯回复",
                                IdlePolicy::DailyCapChatOnly,
                            )
                            .await?
                            {
                                logger::info("周期性投递任务已结束")?;
                                return Ok(());
                            }
                            continue;
                        }
                        if is_auth_expired_error(&error) {
                            logger::warning(format!(
                                "检测到登录态失效，周期投递已暂停等待人工重新登录：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{} 周期投递检测到登录态失效，已暂停等待重新登录",
                                        platform_str
                                    ),
                                    error_text.clone(),
                                );
                            }
                            if current_job_task_id().is_some() {
                                crate::task::pause_current_for_auth(error_text);
                                if !crate::task::wait_while_current_auth_paused() {
                                    logger::info("周期性投递任务已结束")?;
                                    return Ok(());
                                }
                                consecutive_failures = 0;
                                logger::info("检测到人工恢复指令，继续执行周期性投递")?;
                                continue;
                            }
                            return Err(error.context("检测到登录态失效，周期投递已中止"));
                        }
                        if is_soft_risk_cooldown_error(&error) {
                            let mut cooldown_until =
                                Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS);
                            if let Some(deadline) = plan.run_until {
                                cooldown_until = cooldown_until.min(deadline);
                            }
                            let _ = crate::dao::sync_state_dao::set_cooldown_until(
                                platform_str,
                                cooldown_until.timestamp_millis(),
                            );
                            force_cautious_humanize = true;
                            consecutive_failures = 0;
                            logger::warning(format!(
                                "{} 触发风控限制（code=37），已进入 2 小时静默冷却至 {}（冷却期零请求，后续轮次自动降档为谨慎模式）：{error_text}",
                                platform_str,
                                cooldown_until.format("%m-%d %H:%M")
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{} 触发风控冷却（code=37），静默冷却至 {}",
                                        platform_str,
                                        cooldown_until.format("%m-%d %H:%M")
                                    ),
                                    error_text,
                                );
                            }
                            let cooldown_phase =
                                format!("风控冷却中 · {}", cooldown_until.format("%H:%M"));
                            if !idle_until(
                                target,
                                &round_config,
                                cooldown_until,
                                &cooldown_phase,
                                IdlePolicy::RiskCooldownSilent,
                            )
                            .await?
                            {
                                logger::info("周期性投递任务已结束")?;
                                return Ok(());
                            }
                            continue;
                        }
                        if is_fatal_risk_or_auth_error(&error) {
                            logger::error(format!(
                                "检测到风控/安全验证或登录失效，周期投递已立即中止：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{} 周期投递触发风控/验证中断",
                                        platform_str
                                    ),
                                    error_text,
                                );
                            }
                            return Err(error
                                .context("检测到风控/安全验证或登录失效，周期投递已立即中止"));
                        }
                        consecutive_failures += 1;
                        round_idx = round_idx.wrapping_add(1);
                        if consecutive_failures >= MAX_CONSECUTIVE_ROUND_FAILURES {
                            return Err(error.context(format!(
                                "周期投递连续 {MAX_CONSECUTIVE_ROUND_FAILURES} 轮失败，已终止任务"
                            )));
                        }
                        logger::warning(format!(
                            "本轮投递失败（连续第 {consecutive_failures} 次），等待下一轮重试：{error_text}"
                        ))?;
                        crate::notification::notify_current(
                            crate::notification::NotificationEvent::RiskAlert,
                            format!(
                                "{} 周期投递第 {consecutive_failures} 轮失败",
                                platform_str
                            ),
                            error_text,
                        );
                    }
                }

                if is_job_task_stop_requested() {
                    logger::info("周期性投递任务已结束")?;
                    return Ok(());
                }

                // 间隔同样只向上抖：抖短了等于替用户提高投递密度，拟人化没这个资格
                let interval = match persona.as_ref() {
                    Some(persona) => {
                        persona.shape_interval_minutes(plan.interval_minutes, humanize::roll())
                    }
                    None => plan.interval_minutes,
                };
                let next_at = schedule::next_delivery_at_after(plan, Local::now(), interval);
                logger::info(format!(
                    "本轮投递用时 {} 分钟，下一轮 {} 开始",
                    started.elapsed().as_secs() / 60,
                    next_at.format("%m-%d %H:%M"),
                ))?;
                let next_phase = format!("等待下轮 · {}", next_at.format("%H:%M"));
                if !idle_until(
                    target,
                    &round_config,
                    next_at,
                    &next_phase,
                    IdlePolicy::NormalWithChat,
                )
                .await?
                {
                    logger::info("周期性投递任务已结束")?;
                    return Ok(());
                }
            }
        }
    }
}

/// 周期投递的空闲期：两轮之间的等待，以及投递时段之外的暂停。
///
/// 这段时间本来是纯空闲——投递间隔通常半小时起步，而调度器对每个平台只放行一个任务，
/// 另起一个轮询任务只会跟投递互抢浏览器。所以把空闲期交给自动回复，一个任务就同时
/// 具备投递和回复两条能力。
///
/// 用绝对的 deadline 而不是倒扣剩余秒数：回复本身要花时间（默认单轮最多 10 个会话，
/// 每个还带拟人延迟），倒扣的写法把这段耗时算在周期之外，实际周期会被撑成
/// 「间隔 + N×回复耗时」，投递节奏跟着漂。返回 false 表示中途收到停止请求
async fn idle_until(
    target: &PeriodicTarget,
    config: &AppRuntimeConfig,
    deadline: DateTime<Local>,
    idle_phase: &str,
    policy: IdlePolicy,
) -> Result<bool, anyhow::Error> {
    crate::task::set_current_task_phase(idle_phase);
    if !policy.allows_chat_activity(target.supports_chat()) {
        return Ok(sleep_until_interruptible(deadline).await);
    }

    let platform_str = target.platform().as_str();
    if let Some(until_ms) = crate::dao::sync_state_dao::active_cooldown_until_ms(platform_str) {
        let cooldown_until = local_datetime_from_millis(until_ms)
            .unwrap_or_else(|| Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS));
        let silent_until = cooldown_until.min(deadline);
        crate::task::set_current_task_phase(format!(
            "风控冷却中 · {}",
            silent_until.format("%H:%M")
        ));
        if !sleep_until_interruptible(silent_until).await {
            return Ok(false);
        }
        if Local::now() >= deadline {
            return Ok(true);
        }
        crate::task::set_current_task_phase(idle_phase);
    }

    // 同步历史对话放在空闲期之内而不是之外：它一样要占用浏览器，摆在外面等于
    // 每轮都在周期预算之上再加一笔，投递间隔就名不副实了
    if let Err(error) = target.sync_chat_history().await {
        let error_text = format!("{error:#}");
        match classify_reply_error(&error) {
            ReplyErrorDisposition::PauseForAuth => {
                logger::warning(format!(
                    "周期间歇同步检测到登录态失效，任务已暂停等待重新登录：{error_text}"
                ))?;
                if !crate::notification::risk_alert_sent_recently(Duration::from_secs(5)) {
                    crate::notification::notify_current(
                        crate::notification::NotificationEvent::RiskAlert,
                        format!("{platform_str} 间歇状态同步检测到登录态失效，已暂停等待重新登录"),
                        error_text.clone(),
                    );
                }
                if current_job_task_id().is_some() {
                    crate::task::pause_current_for_auth(error_text);
                    if !crate::task::wait_while_current_auth_paused() {
                        return Ok(false);
                    }
                    logger::info("检测到人工恢复指令，继续周期空闲期")?;
                } else {
                    return Err(error.context("周期间歇状态同步检测到登录态失效，任务已中止"));
                }
            }
            ReplyErrorDisposition::SoftRiskCooldown => {
                let cooldown_until =
                    Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS);
                let _ = crate::dao::sync_state_dao::set_cooldown_until(
                    platform_str,
                    cooldown_until.timestamp_millis(),
                );
                logger::warning(format!(
                    "{platform_str} 周期间歇同步触发风控冷却（code=37），本空闲期转入静默休眠：{error_text}"
                ))?;
                if !crate::notification::risk_alert_sent_recently(Duration::from_secs(5)) {
                    crate::notification::notify_current(
                        crate::notification::NotificationEvent::RiskAlert,
                        format!(
                            "{platform_str} 间歇状态同步触发风控冷却（code=37），静默冷却至 {}",
                            cooldown_until.format("%m-%d %H:%M")
                        ),
                        error_text,
                    );
                }
                crate::task::set_current_task_phase(format!(
                    "风控冷却中 · {}",
                    cooldown_until.min(deadline).format("%H:%M")
                ));
                return Ok(sleep_until_interruptible(deadline).await);
            }
            ReplyErrorDisposition::AbortFatalRisk => {
                logger::error(format!(
                    "周期间歇状态同步检测到风控/安全验证，周期任务已立即中止：{error_text}"
                ))?;
                if !crate::notification::risk_alert_sent_recently(Duration::from_secs(5)) {
                    crate::notification::notify_current(
                        crate::notification::NotificationEvent::RiskAlert,
                        format!("{platform_str} 间歇状态同步触发风控/验证中断"),
                        error_text,
                    );
                }
                return Err(error.context("周期间歇状态同步检测到风控/安全验证，周期任务已立即中止"));
            }
            ReplyErrorDisposition::PlatformDailyCap => {
                let today = Local::now().format("%Y-%m-%d").to_string();
                let _ = crate::dao::sync_state_dao::mark_daily_cap_hit(platform_str, &today);
                logger::warning(format!(
                    "周期间歇同步检测到平台每日上限，已记录冻结标记：{error_text}"
                ))?;
            }
            ReplyErrorDisposition::RetryWithBackoff => {
                logger::warning(format!("周期间歇同步历史对话失败，本轮继续：{error_text}"))?;
            }
        }
    }

    let mut was_active = true;
    let mut consecutive_failures = 0u32;
    loop {
        if is_job_task_stop_requested() {
            return Ok(false);
        }
        let mut remaining = schedule::seconds_until(deadline, Local::now());
        if remaining == 0 {
            return Ok(true);
        }

        // 先回一轮再睡。刚投完正是对方可能已经回消息的时候；更要紧的是空闲期短于
        // 轮询间隔时（投递间隔 10 分钟撞上默认 5 分钟轮询加 120 秒抖动就会发生），
        // 先睡的写法会让这一整段空闲期一次都不回复
        if polling::is_active_now(&config.reply_polling_config) {
            crate::task::set_current_task_phase("轮询未读回复中");
            match run_reply_round(&target.reply_target(), config).await {
                Ok(()) => {
                    consecutive_failures = 0;
                }
                Err(error) => {
                    let error_text = format!("{error:#}");
                    match classify_reply_error(&error) {
                        ReplyErrorDisposition::PauseForAuth => {
                            logger::warning(format!(
                                "周期间歇自动回复检测到登录态失效，任务已暂停等待重新登录：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{platform_str} 间歇自动回复检测到登录态失效，已暂停等待重新登录"
                                    ),
                                    error_text.clone(),
                                );
                            }
                            if current_job_task_id().is_some() {
                                crate::task::pause_current_for_auth(error_text);
                                if !crate::task::wait_while_current_auth_paused() {
                                    return Ok(false);
                                }
                                consecutive_failures = 0;
                                logger::info("检测到人工恢复指令，继续周期间歇自动回复")?;
                            } else {
                                return Err(error.context(
                                    "周期间歇自动回复检测到登录态失效，周期任务已中止",
                                ));
                            }
                        }
                        ReplyErrorDisposition::SoftRiskCooldown => {
                            let cooldown_until =
                                Local::now() + chrono::Duration::seconds(SOFT_RISK_COOLDOWN_SECS);
                            let _ = crate::dao::sync_state_dao::set_cooldown_until(
                                platform_str,
                                cooldown_until.timestamp_millis(),
                            );
                            logger::warning(format!(
                                "{platform_str} 周期间歇自动回复触发风控冷却（code=37），转入静默休眠：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!(
                                        "{platform_str} 间歇自动回复触发风控冷却（code=37），静默冷却至 {}",
                                        cooldown_until.format("%m-%d %H:%M")
                                    ),
                                    error_text,
                                );
                            }
                            crate::task::set_current_task_phase(format!(
                                "风控冷却中 · {}",
                                cooldown_until.min(deadline).format("%H:%M")
                            ));
                            return Ok(sleep_until_interruptible(deadline).await);
                        }
                        ReplyErrorDisposition::AbortFatalRisk => {
                            logger::error(format!(
                                "周期间歇自动回复检测到风控/安全验证，周期任务已立即中止：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!("{platform_str} 间歇自动回复触发风控/验证中断"),
                                    error_text,
                                );
                            }
                            return Err(error.context(
                                "周期间歇自动回复检测到风控/安全验证，周期任务已立即中止",
                            ));
                        }
                        ReplyErrorDisposition::PlatformDailyCap => {
                            let today = Local::now().format("%Y-%m-%d").to_string();
                            let _ =
                                crate::dao::sync_state_dao::mark_daily_cap_hit(platform_str, &today);
                            logger::warning(format!(
                                "{platform_str} 周期间歇自动回复触发平台每日沟通上限，本空闲期暂停自动回复：{error_text}"
                            ))?;
                            if !crate::notification::risk_alert_sent_recently(Duration::from_secs(
                                5,
                            )) {
                                crate::notification::notify_current(
                                    crate::notification::NotificationEvent::RiskAlert,
                                    format!("{platform_str} 间歇自动回复触发平台每日上限"),
                                    error_text,
                                );
                            }
                            crate::task::set_current_task_phase(idle_phase);
                            return Ok(sleep_until_interruptible(deadline).await);
                        }
                        ReplyErrorDisposition::RetryWithBackoff => {
                            consecutive_failures += 1;
                            if consecutive_failures >= MAX_CONSECUTIVE_REPLY_FAILURES {
                                logger::error(format!(
                                    "周期间歇自动回复连续 {MAX_CONSECUTIVE_REPLY_FAILURES} 轮失败，已触发熔断中止任务：{error_text}"
                                ))?;
                                if !crate::notification::risk_alert_sent_recently(
                                    Duration::from_secs(5),
                                ) {
                                    crate::notification::notify_current(
                                        crate::notification::NotificationEvent::RiskAlert,
                                        format!("{platform_str} 间歇自动回复连续失败熔断"),
                                        error_text,
                                    );
                                }
                                return Err(error.context(format!(
                                    "周期间歇自动回复连续 {MAX_CONSECUTIVE_REPLY_FAILURES} 轮失败，已触发熔断中止任务"
                                )));
                            }
                            logger::warning(format!(
                                "周期间歇自动回复失败（连续第 {consecutive_failures}/{MAX_CONSECUTIVE_REPLY_FAILURES} 次），指数退避后重试：{error_text}"
                            ))?;
                        }
                    }
                }
            }
            remaining = schedule::seconds_until(deadline, Local::now());
            if remaining == 0 {
                return Ok(true);
            }
        }

        let wake = polling::next_wake_now(&config.reply_polling_config);
        let active = matches!(wake, polling::NextWake::Sleep(_));
        if was_active != active {
            logger::info(if active {
                "已进入自动回复时段，空闲期恢复回复未读"
            } else {
                "当前不在自动回复时段，空闲期暂停回复"
            })?;
            was_active = active;
        }

        let planned_secs = if active {
            reply_failure_sleep_seconds(wake.seconds(), consecutive_failures)
        } else {
            wake.seconds()
        };
        let wake_secs = planned_secs.min(remaining).min(i64::MAX as u64) as i64;
        let wake_deadline = (Local::now() + chrono::Duration::seconds(wake_secs)).min(deadline);
        crate::task::set_current_task_phase(idle_phase);
        if !sleep_until_interruptible(wake_deadline).await {
            return Ok(false);
        }
    }
}

/// 基于挂钟时间的打断式等待：等待直到 `Local::now() >= deadline`。
/// 返回 `true` 表示到达目标时刻，`false` 表示中途收到停止请求。
///
/// 相比按次累加 1 秒睡眠，系统盒盖休眠唤醒后会直接对比系统挂钟并立即恢复。
pub(crate) async fn sleep_until_interruptible(deadline: DateTime<Local>) -> bool {
    loop {
        if is_job_task_stop_requested() {
            return false;
        }
        let now = Local::now();
        if now >= deadline {
            return true;
        }
        let remaining_ms = (deadline - now).num_milliseconds().max(0) as u64;
        let tick_ms = remaining_ms.min(1000).max(1);
        tokio::time::sleep(Duration::from_millis(tick_ms)).await;
    }
}

/// 可被停止请求打断的睡眠。返回 true 表示睡满了，false 表示中途收到停止请求。
///
/// 每秒醒一次而不是一觉睡到底：用户点了停止之后，任务得在一秒内响应，
/// 且使用挂钟截止时间避免系统休眠拉长等待周期
async fn sleep_interruptible(seconds: u64) -> bool {
    if seconds == 0 {
        return !is_job_task_stop_requested();
    }
    let deadline = Local::now() + chrono::Duration::seconds(seconds.min(i64::MAX as u64) as i64);
    sleep_until_interruptible(deadline).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_app_config, GreetResource, ReplayResourceType};

    fn find_item<'a>(report: &'a ReadinessReport, key: &str) -> &'a ReadinessItem {
        report
            .items
            .iter()
            .find(|item| item.key == key)
            .unwrap_or_else(|| panic!("未找到就绪项 {key}"))
    }

    fn job_hunting_report(config: &AppRuntimeConfig) -> ReadinessReport {
        inspect_readiness(PlatformKind::Boss, FlowMode::JobHunting, config)
    }

    #[test]
    fn greet_is_blocked_when_llm_enabled_without_prompt() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("Rust 工程师".to_string());
        config.greet_config.enable_llm = true;
        config.greet_config.reply_prompt = Some("   ".to_string());
        config.greet_config.default_template = vec![GreetResource {
            enabled: true,
            resource_type: ReplayResourceType::LLM,
            content: String::new(),
        }];

        let report = job_hunting_report(&config);
        let greet = find_item(&report, "greet");

        assert_eq!(greet.level, ReadinessLevel::Blocked);
        assert_eq!(greet.message, "已启用 LLM 打招呼，请填写主动沟通提示词");
    }

    #[test]
    fn greet_is_blocked_when_no_send_sequence_item_exists() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("Rust 工程师".to_string());
        config.greet_config.enable_llm = true;
        config.greet_config.reply_prompt = Some("请生成打招呼内容".to_string());

        let report = job_hunting_report(&config);
        let greet = find_item(&report, "greet");

        assert_eq!(greet.level, ReadinessLevel::Blocked);
        assert_eq!(greet.message, "请至少启用并配置一条有效的打招呼内容");
    }

    #[test]
    fn llm_is_required_when_enabled_llm_item_is_ready() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("Rust 工程师".to_string());
        config.greet_config.enable_llm = true;
        config.greet_config.reply_prompt = Some("请生成打招呼内容".to_string());
        config.greet_config.default_template = vec![GreetResource {
            enabled: true,
            resource_type: ReplayResourceType::LLM,
            content: String::new(),
        }];

        let report = job_hunting_report(&config);
        let llm = find_item(&report, "llm");

        assert_eq!(llm.level, ReadinessLevel::Blocked);
        assert_eq!(llm.message, "当前功能使用了大模型，请先配置模型服务");
    }

    #[test]
    fn disabled_llm_item_does_not_require_model_service() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("Rust 工程师".to_string());
        config.greet_config.enable_llm = true;
        config.greet_config.reply_prompt = Some("请生成打招呼内容".to_string());
        config.greet_config.default_template = vec![GreetResource {
            enabled: false,
            resource_type: ReplayResourceType::LLM,
            content: String::new(),
        }];

        let report = job_hunting_report(&config);
        let llm = find_item(&report, "llm");

        assert_eq!(llm.level, ReadinessLevel::Ready);
        assert_eq!(llm.message, "当前模式不依赖大模型");
    }

    #[test]
    fn llm_is_not_required_when_greet_llm_disabled() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("Rust 工程师".to_string());
        config.greet_config.enable_llm = false;
        config.greet_config.reply_prompt = Some("请生成打招呼内容".to_string());
        config.greet_config.default_template = vec![GreetResource {
            enabled: true,
            resource_type: ReplayResourceType::Text,
            content: "您好".to_string(),
        }];

        let report = job_hunting_report(&config);
        let llm = find_item(&report, "llm");

        assert_eq!(llm.level, ReadinessLevel::Ready);
        assert_eq!(llm.message, "当前模式不依赖大模型");
    }

    #[test]
    fn reply_readiness_checks_all_profile_routes_instead_of_only_default() {
        let mut config = default_app_config();
        config.job_profiles[0].replay_config.enable_template_reply = false;
        let mut routed = config.job_profiles[0].clone();
        routed.id = "routed".to_string();
        routed.name = "需要 AI 的历史方案".to_string();
        routed.replay_config.enable_template_reply = true;
        routed.replay_config.enable_llm = true;
        routed.replay_config.reply_prompt = Some("请根据对话生成回复".to_string());
        config.job_profiles.push(routed);

        let report = inspect_readiness(PlatformKind::Boss, FlowMode::ReplyUnread, &config);

        assert_eq!(find_item(&report, "reply").level, ReadinessLevel::Ready);
        assert_eq!(find_item(&report, "llm").level, ReadinessLevel::Blocked);
    }

    /// LLM 回复和正则模板是两个独立开关。只开 LLM 的方案照样要回复，
    /// 也照样依赖模型服务——此前它被判成「未启用自动回复」，
    /// 于是模型服务没配也放行，真跑起来才发现整条链路被跳过
    #[test]
    fn llm_reply_alone_counts_as_enabled_and_requires_the_model_service() {
        let mut config = default_app_config();
        let replay = &mut config.job_profiles[0].replay_config;
        replay.enable_template_reply = false;
        replay.enable_llm = true;
        replay.reply_prompt = Some("请根据对话生成回复".to_string());

        let report = inspect_readiness(PlatformKind::Boss, FlowMode::ReplyUnread, &config);

        assert_eq!(find_item(&report, "reply").level, ReadinessLevel::Ready);
        assert_eq!(find_item(&report, "reply").message, "自动回复资源已配置");
        assert_eq!(find_item(&report, "llm").level, ReadinessLevel::Blocked);
    }

    /// 开了 LLM 回复却没写提示词，运行期会在生成那一步直接报错，
    /// 不如在开跑之前就说清楚缺什么
    #[test]
    fn reply_is_blocked_when_llm_is_on_without_a_prompt() {
        let mut config = default_app_config();
        let replay = &mut config.job_profiles[0].replay_config;
        replay.enable_llm = true;
        replay.reply_prompt = Some("   ".to_string());

        let report = inspect_readiness(PlatformKind::Boss, FlowMode::ReplyUnread, &config);

        assert_eq!(find_item(&report, "reply").level, ReadinessLevel::Blocked);
        assert_eq!(
            find_item(&report, "reply").message,
            "已启用 AI 回复，请填写自动回复提示词"
        );
    }

    #[test]
    fn reply_readiness_allows_a_sync_run_when_every_profile_disables_auto_reply() {
        let mut config = default_app_config();
        config.job_profiles[0].replay_config.enable_template_reply = false;

        let report = inspect_readiness(PlatformKind::Boss, FlowMode::ReplyUnread, &config);

        assert_eq!(find_item(&report, "reply").level, ReadinessLevel::Ready);
        assert_eq!(
            find_item(&report, "reply").message,
            "所有求职方案均未启用自动回复"
        );
        assert_eq!(find_item(&report, "llm").level, ReadinessLevel::Ready);
    }

    #[test]
    fn flow_mode_deserializes_periodic_job_hunting() {
        let mode: FlowMode = serde_json::from_str("\"periodic_job_hunting\"").unwrap();

        assert_eq!(mode, FlowMode::PeriodicJobHunting);
    }

    #[test]
    fn flow_mode_deserializes_polling_reply() {
        let mode: FlowMode = serde_json::from_str("\"polling_reply\"").unwrap();

        assert_eq!(mode, FlowMode::PollingReply);
    }

    /// 长驻判定直接决定「同平台不许开第二个」这条约束覆盖到谁，
    /// 漏掉一个模式的后果是两个无限循环任务互抢浏览器
    #[test]
    fn only_endless_modes_are_treated_as_long_running() {
        assert!(FlowMode::PeriodicJobHunting.is_long_running());
        assert!(FlowMode::PollingReply.is_long_running());
        assert!(!FlowMode::JobHunting.is_long_running());
        assert!(!FlowMode::ReplyUnread.is_long_running());
        assert!(!FlowMode::SyncChatHistory.is_long_running());
    }

    /// 轮询回复只是把「回复未读」放进循环，两者的就绪判定一旦漂移，
    /// 用户会遇到手动跑得动、开轮询却被拦下来的怪事
    #[test]
    fn polling_reply_readiness_matches_reply_unread_item_by_item() {
        let mut config = default_app_config();
        let replay = &mut config.job_profiles[0].replay_config;
        replay.enable_llm = true;
        replay.reply_prompt = Some("请根据对话生成回复".to_string());

        let once = inspect_readiness(PlatformKind::Boss, FlowMode::ReplyUnread, &config);
        let polling = inspect_readiness(PlatformKind::Boss, FlowMode::PollingReply, &config);

        assert_eq!(polling.items, once.items);
        assert_eq!(polling.ready, once.ready);
        assert!(polling.summary.contains(&"模式：轮询回复".to_string()));
    }

    #[test]
    fn flow_mode_deserializes_sync_chat_history() {
        let mode: FlowMode = serde_json::from_str("\"sync_chat_history\"").unwrap();

        assert_eq!(mode, FlowMode::SyncChatHistory);
    }

    #[test]
    fn platform_kind_deserializes_supported_platforms() {
        let boss: PlatformKind = serde_json::from_str("\"boss\"").unwrap();
        let liepin: PlatformKind = serde_json::from_str("\"liepin\"").unwrap();

        assert_eq!(boss, PlatformKind::Boss);
        assert_eq!(liepin, PlatformKind::Liepin);
    }

    /// 周期投递的计划校验发生在真正开跑之前。这里只钉住「run_flow 确实走了校验」，
    /// 各种边界由 `schedule` 的单测覆盖
    #[test]
    fn periodic_plan_is_validated_before_the_loop_starts() {
        let now = Local::now();

        assert_eq!(
            schedule::resolve_plan(Some(PeriodicPlan::every(10)), now)
                .unwrap()
                .interval_minutes,
            10
        );
        assert!(schedule::resolve_plan(Some(PeriodicPlan::every(0)), now).is_err());
        assert!(schedule::resolve_plan(None, now).is_err());
    }

    #[test]
    fn env_check_completed_result_has_completed_step() {
        let result = EnvCheckResult::completed(PlatformKind::Boss);

        assert_eq!(result.platform, PlatformKind::Boss);
        assert_eq!(result.current_step, EnvCheckStep::Completed);
        assert_eq!(result.status, EnvCheckStatus::Completed);
        assert_eq!(result.qr_code_base64, None);
        assert_eq!(result.message, "环境检查完成");
    }

    #[test]
    fn env_check_login_required_result_uses_platform_login_step() {
        let result = EnvCheckResult::login_required(
            PlatformKind::Liepin,
            "abc123".to_string(),
            "请使用猎聘 App 扫码登录".to_string(),
        );

        assert_eq!(result.current_step, EnvCheckStep::PlatformLogin);
        assert_eq!(result.status, EnvCheckStatus::LoginRequired);
        assert_eq!(result.qr_code_base64, Some("abc123".to_string()));
        assert_eq!(result.message, "请使用猎聘 App 扫码登录");
        assert_eq!(result.platform, PlatformKind::Liepin);
    }

    #[test]
    fn stop_job_task_requests_running_task_to_stop() {
        JOB_TASK_RUNNING.store(true, Ordering::SeqCst);
        JOB_TASK_STOP_REQUESTED.store(false, Ordering::SeqCst);

        let result = stop_job_task();

        assert!(result.is_ok());
        assert!(is_job_task_stop_requested());
        assert!(JOB_TASK_RUNNING.load(Ordering::SeqCst));
        assert!(get_job_task_status().stopping);

        JOB_TASK_RUNNING.store(false, Ordering::SeqCst);
        JOB_TASK_STOP_REQUESTED.store(false, Ordering::SeqCst);
    }

    #[test]
    fn job_task_status_reflects_running_flag() {
        JOB_TASK_RUNNING.store(false, Ordering::SeqCst);
        assert!(!get_job_task_status().running);

        JOB_TASK_RUNNING.store(true, Ordering::SeqCst);
        assert!(get_job_task_status().running);

        JOB_TASK_RUNNING.store(false, Ordering::SeqCst);
    }

    #[test]
    fn detects_fatal_risk_and_auth_errors_without_false_positives() {
        assert!(is_fatal_risk_or_auth_error(
            "检测到 BOSS 风控熔断（code=37：您的账号存在异常行为）"
        ));
        assert!(is_fatal_risk_or_auth_error(
            "页面出现安全验证，已暂停当前任务并保留验证页面"
        ));
        assert!(is_fatal_risk_or_auth_error("猎聘登录态已失效，需要重新扫码"));
        assert!(is_fatal_risk_or_auth_error("检测到滑块验证码"));
        assert!(!is_fatal_risk_or_auth_error("打开 BOSS 沟通页面失败：timeout"));
        assert!(!is_fatal_risk_or_auth_error("等待 historyMsg 响应超时"));
    }

    #[test]
    fn detects_platform_daily_cap_errors() {
        assert!(is_platform_daily_cap_error(&format!(
            "{PLATFORM_DAILY_CAP_PREFIX} BOSS 今日沟通已满"
        )));
        assert!(is_platform_daily_cap_error("今日沟通人数已达上限"));
        assert!(is_platform_daily_cap_error("今日沟通次数已达上限"));
        assert!(is_platform_daily_cap_error("今日沟通已达上限"));
        assert!(is_platform_daily_cap_error("51job详情页要求处理：limit"));
        assert!(is_platform_daily_cap_error("51job投递中断：limit"));
        assert!(is_platform_daily_cap_error("已达到平台投递上限"));
        assert!(is_platform_daily_cap_error("今日沟通次数已用完"));
        assert!(!is_platform_daily_cap_error("等待岗位列表加载超时"));
    }

    #[test]
    fn detects_auth_expired_errors() {
        // 真实登录失效信号
        assert!(is_auth_expired_error("BOSS 登录态已失效"));
        assert!(is_auth_expired_error("BOSS 岗位列表接口返回异常（code=1：登录态失效）"));
        assert!(is_auth_expired_error("账号登录已失效，请重试"));
        assert!(is_auth_expired_error("需要重新扫码验证身份"));
        assert!(is_auth_expired_error("当前页面未登录"));
        assert!(is_auth_expired_error("未检测到登录信息"));
        assert!(is_auth_expired_error("请重新登录账号"));
        assert!(is_auth_expired_error("停留在猎聘登录入口"));
        assert!(is_auth_expired_error("没找到猎聘沟通入口，请确认已登录候选人端"));
        assert!(is_auth_expired_error("未找到猎聘沟通入口，请先确认已登录猎聘"));
        assert!(is_auth_expired_error("51job详情页要求处理：login"));
        assert!(is_auth_expired_error("51job投递中断：login"));
        assert!(is_auth_expired_error("51job公开详情需要处理\"login\"，已保留页面"));

        // 明确不能误判为登录失效的超时或风控错误
        assert!(!is_auth_expired_error(
            "等待会话分类标签超时，页面可能未登录或未加载完成"
        ));
        assert!(!is_auth_expired_error(
            "BOSS 沟通页两次加载均未就绪；首次等待：等待会话分类标签超时，页面可能未登录或未加载完成"
        ));
        assert!(!is_auth_expired_error("等待会话列表加载超时"));
        assert!(!is_auth_expired_error("页面可能未登录或未加载完成"));
        assert!(!is_fatal_risk_or_auth_error(
            "等待会话分类标签超时，页面可能未登录或未加载完成"
        ));
        assert!(!is_auth_expired_error("检测到滑块验证码"));
        assert!(!is_auth_expired_error("打开沟通页面超时"));
    }

    #[test]
    fn classifies_single_round_errors_consistently_with_periodic_mode() {
        assert_eq!(
            classify_single_round_error("[PLATFORM_DAILY_CAP] BOSS 今日沟通人数已达上限"),
            SingleRoundErrorAction::PlatformDailyCap
        );
        assert_eq!(
            classify_single_round_error("BOSS 岗位列表接口返回异常（code=1：登录态失效）"),
            SingleRoundErrorAction::AuthExpired
        );
        assert_eq!(
            classify_single_round_error("检测到 BOSS 风控熔断（code=37：您的账号存在异常行为）"),
            SingleRoundErrorAction::SoftRiskCooldown
        );
        assert_eq!(
            classify_single_round_error("等待会话分类标签超时，页面可能未登录或未加载完成"),
            SingleRoundErrorAction::Other
        );
    }

    #[test]
    fn local_daily_cap_freezes_until_next_day_first_window_not_next_interval() {
        use chrono::TimeZone;

        let now = Local.with_ymd_and_hms(2026, 12, 2, 10, 15, 0).unwrap();
        let plan = PeriodicPlan {
            interval_minutes: 30,
            windows: vec![
                schedule::DailyWindow::new(9 * 60 + 30, 12 * 60),
                schedule::DailyWindow::new(14 * 60, 18 * 60),
            ],
            run_until: None,
            max_greets_per_round: 10,
            max_round_minutes: 20,
            max_greets_per_day: 40,
            profile_ids: Vec::new(),
        };

        let budget = RoundBudget::from_plan(&plan);
        assert!(budget.clamp_to_daily_limit(plan.max_greets_per_day, 40).is_none());

        let freeze_until = local_daily_cap_freeze_until(&plan, now);
        assert_eq!(
            freeze_until,
            Local.with_ymd_and_hms(2026, 12, 3, 9, 30, 0).unwrap()
        );

        // 若设置了更早的 run_until，则按 run_until 夹紧
        let capped_plan = PeriodicPlan {
            run_until: Some(Local.with_ymd_and_hms(2026, 12, 2, 20, 0, 0).unwrap()),
            ..plan
        };
        assert_eq!(
            local_daily_cap_freeze_until(&capped_plan, now),
            Local.with_ymd_and_hms(2026, 12, 2, 20, 0, 0).unwrap()
        );
    }

    #[test]
    fn periodic_rotation_configs_prioritize_active_profile_when_fallback_resolving() {
        let mut config = default_app_config();
        let mut second = config.job_profiles[0].clone();
        second.id = "profile-b".to_string();
        second.name = "方案 B".to_string();
        config.job_profiles.push(second);

        let resolved_b = crate::config::resolve_job_profile(&config, Some("profile-b"))
            .unwrap()
            .config;
        let mut plan = PeriodicPlan::every(30);
        plan.profile_ids = vec![config.job_profiles[0].id.clone(), "profile-b".to_string()];

        let rotation = resolve_periodic_rotation_configs(&resolved_b, &plan, &[]);
        let ids: Vec<&str> = rotation
            .iter()
            .filter_map(|cfg| cfg.active_job_profile.as_ref().map(|p| p.id.as_str()))
            .collect();
        assert_eq!(ids, vec!["profile-b", config.job_profiles[0].id.as_str()]);
    }

    #[test]
    fn sleep_until_interruptible_respects_wall_clock_deadline_and_cancellation() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let cancelled = Arc::new(AtomicBool::new(false));
        let _guard = enter_job_task_context("test-sleep-wall-clock".into(), Arc::clone(&cancelled));

        // 已经过去的挂钟时间立即返回 true
        let past = Local::now() - chrono::Duration::seconds(5);
        assert!(rt.block_on(sleep_until_interruptible(past)));

        // 短暂的未来挂钟时间等待到点后返回 true
        let shortly = Local::now() + chrono::Duration::milliseconds(40);
        assert!(rt.block_on(sleep_until_interruptible(shortly)));
        assert!(Local::now() >= shortly);

        // 已请求停止时，即便 deadline 在很久以后也立即返回 false
        cancelled.store(true, Ordering::SeqCst);
        let far_future = Local::now() + chrono::Duration::seconds(120);
        assert!(!rt.block_on(sleep_until_interruptible(far_future)));
    }

    #[test]
    fn login_preflight_logged_out_triggers_auth_pause_while_unknown_allows_proceeding() {
        for platform in [PlatformKind::Boss, PlatformKind::Liepin, PlatformKind::Job51] {
            assert!(evaluate_login_preflight(platform, LoginPreflightVerdict::LoggedIn).is_ok());
            assert!(evaluate_login_preflight(
                platform,
                LoginPreflightVerdict::Unknown("network timeout".to_string())
            )
            .is_ok());

            let err = evaluate_login_preflight(
                platform,
                LoginPreflightVerdict::LoggedOut("HTTP 401".to_string()),
            )
            .unwrap_err();
            assert!(
                matches!(downcast_rpa_flow_error(&err), Some(RpaFlowError::AuthExpired(_))),
                "{platform:?} preflight logout must return typed RpaFlowError::AuthExpired"
            );
            let err_text = err.to_string();
            assert!(
                is_auth_expired_error(&err),
                "{platform:?} preflight logout must match is_auth_expired_error: {err_text}"
            );
            assert_eq!(
                classify_single_round_error(&err),
                SingleRoundErrorAction::AuthExpired
            );
        }
    }

    #[test]
    fn job51_readiness_allows_delivery_status_sync_but_blocks_chat_modes() {
        let mut config = default_app_config();
        config.browser_config.user_data_dir = "/tmp/test-profile".to_string();
        config.browser_config.chrome_exe_path = Some("/bin/sh".to_string());

        let sync_report = inspect_readiness(PlatformKind::Job51, FlowMode::SyncChatHistory, &config);
        assert_eq!(
            find_item(&sync_report, "platform_mode").level,
            ReadinessLevel::Ready
        );
        assert!(sync_report.ready);

        let reply_report = inspect_readiness(PlatformKind::Job51, FlowMode::ReplyUnread, &config);
        assert_eq!(
            find_item(&reply_report, "platform_mode").level,
            ReadinessLevel::Blocked
        );
        assert!(!reply_report.ready);
    }

    #[test]
    fn shared_platform_sync_guard_blocks_periodic_and_manual_overlap_and_releases_on_drop() {
        let _lock = PLATFORM_SYNC_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let manual_guard =
            try_acquire_platform_sync_guard(PlatformKind::Boss).expect("manual boss guard");
        assert!(is_platform_sync_running(PlatformKind::Boss));
        assert!(try_acquire_platform_sync_guard(PlatformKind::Boss).is_err());

        // Periodic sync skips cleanly without touching CDP while manual sync holds the same platform guard
        let periodic = PeriodicTarget::NewTab(PlatformKind::Boss);
        rt.block_on(periodic.sync_chat_history())
            .expect("periodic sync should skip cleanly when guard is held");
        assert!(is_platform_sync_running(PlatformKind::Boss));

        // Other platforms remain independent
        let liepin_guard =
            try_acquire_platform_sync_guard(PlatformKind::Liepin).expect("liepin guard ok");
        assert!(is_platform_sync_running(PlatformKind::Liepin));

        drop(manual_guard);
        assert!(!is_platform_sync_running(PlatformKind::Boss));
        assert!(try_acquire_platform_sync_guard(PlatformKind::Boss).is_ok());

        drop(liepin_guard);
        assert!(!is_platform_sync_running(PlatformKind::Liepin));
    }

    #[test]
    fn idle_policy_disables_all_chat_and_sync_during_risk_cooldown() {
        assert!(IdlePolicy::NormalWithChat.allows_chat_activity(true));
        assert!(!IdlePolicy::NormalWithChat.allows_chat_activity(false));
        assert!(IdlePolicy::DailyCapChatOnly.allows_chat_activity(true));
        assert!(!IdlePolicy::DailyCapChatOnly.allows_chat_activity(false));
        assert!(!IdlePolicy::RiskCooldownSilent.allows_chat_activity(true));
        assert!(!IdlePolicy::RiskCooldownSilent.allows_chat_activity(false));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let config = default_app_config();
        let target = PeriodicTarget::NewTab(PlatformKind::Boss);

        // Even for a chat-capable platform (BOSS), RiskCooldownSilent returns cleanly without
        // touching sync_chat_history or browser/CDP when deadline has passed.
        let cancelled = Arc::new(AtomicBool::new(false));
        let _guard = enter_job_task_context(
            "test-risk-cooldown-silent".into(),
            Arc::clone(&cancelled),
        );
        let past = Local::now() - chrono::Duration::seconds(1);
        assert!(rt
            .block_on(idle_until(
                &target,
                &config,
                past,
                "风控冷却中",
                IdlePolicy::RiskCooldownSilent,
            ))
            .expect("RiskCooldownSilent must not fail or touch browser"));

        // Cancellation interrupts silent cooldown immediately without touching browser.
        cancelled.store(true, Ordering::SeqCst);
        let future = Local::now() + chrono::Duration::hours(2);
        assert!(!rt
            .block_on(idle_until(
                &target,
                &config,
                future,
                "风控冷却中",
                IdlePolicy::RiskCooldownSilent,
            ))
            .expect("cancelled RiskCooldownSilent returns Ok(false)"));
    }

    #[test]
    fn reply_error_classification_separates_auth_cooldown_fatal_cap_and_backoff() {
        assert_eq!(
            classify_reply_error("[PLATFORM_DAILY_CAP] 猎聘今日沟通已达上限"),
            ReplyErrorDisposition::PlatformDailyCap
        );
        assert_eq!(
            classify_reply_error("BOSS 登录态已失效，请重新登录"),
            ReplyErrorDisposition::PauseForAuth
        );
        assert_eq!(
            classify_reply_error("historyMsg 接口业务错误: code=37, message=您的账号存在异常行为"),
            ReplyErrorDisposition::SoftRiskCooldown
        );
        assert_eq!(
            classify_reply_error("页面出现安全验证，已暂停当前任务并保留验证页面"),
            ReplyErrorDisposition::AbortFatalRisk
        );
        assert_eq!(
            classify_reply_error("51job 人工安全验证等待超时（已超过 10 分钟），已保留验证页面"),
            ReplyErrorDisposition::AbortFatalRisk
        );
        assert_eq!(
            classify_reply_error("51job 需要完成网页验证"),
            ReplyErrorDisposition::AbortFatalRisk
        );
        assert_eq!(
            classify_reply_error("消息发送失败：blocked-modal:请完成滑块验证"),
            ReplyErrorDisposition::AbortFatalRisk
        );
        assert_eq!(
            classify_reply_error("打开 BOSS 沟通页面失败：timeout"),
            ReplyErrorDisposition::RetryWithBackoff
        );

        // Exponential backoff scales above base interval and caps at 30 minutes
        assert_eq!(reply_failure_sleep_seconds(300, 0), 300);
        assert_eq!(reply_failure_sleep_seconds(300, 1), 600);
        assert_eq!(reply_failure_sleep_seconds(300, 2), 1200);
        assert_eq!(reply_failure_sleep_seconds(300, 3), 1800);
        assert_eq!(reply_failure_sleep_seconds(300, 4), 1800);
        assert_eq!(reply_failure_sleep_seconds(60, 1), 120);
        assert_eq!(reply_failure_sleep_seconds(60, 2), 240);
        assert_eq!(reply_failure_sleep_seconds(3600, 1), 3600);
        // Typed RpaFlowError routing takes precedence over message keywords, preventing
        // security verification prompts mentioning "重新登录" from being misrouted as AuthExpired.
        let risk_with_relogin_copy = RpaFlowError::risk_verification(
            "猎聘安全验证弹窗拦截（请完成滑块验证），已保留页面；请完成验证或重新登录后手动恢复任务",
        );
        assert!(!is_auth_expired_error(&risk_with_relogin_copy));
        assert!(is_fatal_risk_or_auth_error(&risk_with_relogin_copy));
        assert!(should_abort_reply_round(&risk_with_relogin_copy));
        assert_eq!(
            classify_reply_error(&risk_with_relogin_copy),
            ReplyErrorDisposition::AbortFatalRisk
        );
        assert_eq!(
            classify_single_round_error(&risk_with_relogin_copy),
            SingleRoundErrorAction::Other
        );
        // Unwrapped string fallback also guards against security-verification copy containing "重新登录".
        assert!(!is_auth_expired_error(
            "BOSS 沟通页触发安全验证，需要重新登录或完成安全验证（当前页面：https://www.zhipin.com/web/common/security-check.html），已保留页面"
        ));
        assert_eq!(
            classify_reply_error(
                "猎聘安全验证弹窗拦截（请完成滑块验证），已保留页面；请完成验证或重新登录后手动恢复任务"
            ),
            ReplyErrorDisposition::AbortFatalRisk
        );

        let typed_auth = RpaFlowError::auth_expired("平台会话凭证失效");
        assert!(is_auth_expired_error(&typed_auth));
        assert!(is_fatal_risk_or_auth_error(&typed_auth));
        assert_eq!(
            classify_reply_error(&typed_auth),
            ReplyErrorDisposition::PauseForAuth
        );
        assert_eq!(
            classify_single_round_error(&typed_auth),
            SingleRoundErrorAction::AuthExpired
        );

        let typed_cooldown = RpaFlowError::soft_risk_cooldown("触发行为异常冷却");
        assert!(is_soft_risk_cooldown_error(&typed_cooldown));
        assert!(is_fatal_risk_or_auth_error(&typed_cooldown));
        assert!(!is_auth_expired_error(&typed_cooldown));
        assert_eq!(
            classify_reply_error(&typed_cooldown),
            ReplyErrorDisposition::SoftRiskCooldown
        );
        assert_eq!(
            classify_single_round_error(&typed_cooldown),
            SingleRoundErrorAction::SoftRiskCooldown
        );

        let typed_cap = RpaFlowError::platform_daily_cap("今日配额已满");
        assert!(is_platform_daily_cap_error(&typed_cap));
        assert!(!is_auth_expired_error(&typed_cap));
        assert_eq!(
            classify_reply_error(&typed_cap),
            ReplyErrorDisposition::PlatformDailyCap
        );
        assert_eq!(
            classify_single_round_error(&typed_cap),
            SingleRoundErrorAction::PlatformDailyCap
        );

        let typed_disconnect = RpaFlowError::browser_disconnected("CDP websocket closed");
        assert!(is_browser_disconnected_flow_error(&typed_disconnect));
        assert!(should_abort_reply_round(&typed_disconnect));
        assert_eq!(
            classify_reply_error(&typed_disconnect),
            ReplyErrorDisposition::RetryWithBackoff
        );
    }

    #[test]
    fn disconnect_retry_recomputes_remaining_daily_and_round_quota() {
        let initial = RoundBudget {
            max_greets: 10,
            max_minutes: 20,
            max_consecutive_greet_failures: 5,
        };

        // Sent 8 out of remaining 10 before disconnect (30 -> 38 against daily_limit 40) -> only 2 left
        let trimmed = retry_budget_after_disconnect(initial, 40, 30, 38).unwrap();
        assert_eq!(trimmed.max_greets, 2);
        assert_eq!(trimmed.max_minutes, 20);

        // Reached daily cap before disconnect -> skip retry cleanly
        assert!(retry_budget_after_disconnect(initial, 40, 30, 40).is_none());
        assert!(retry_budget_after_disconnect(initial, 40, 30, 42).is_none());

        // No greets sent before disconnect -> full retry budget preserved
        let unchanged = retry_budget_after_disconnect(initial, 40, 10, 10).unwrap();
        assert_eq!(unchanged.max_greets, 10);

        // Daily limit is 0 (unlimited) but round cap still deducts greets sent before disconnect
        let round_only = retry_budget_after_disconnect(initial, 0, 5, 11).unwrap();
        assert_eq!(round_only.max_greets, 4);
        assert!(retry_budget_after_disconnect(initial, 0, 5, 15).is_none());

        // Unlimited round budget with daily cap still clamps to fresh remaining daily quota
        let daily_only = RoundBudget {
            max_greets: 0,
            max_minutes: 0,
            max_consecutive_greet_failures: 5,
        };
        let clamped = retry_budget_after_disconnect(daily_only, 40, 30, 37).unwrap();
        assert_eq!(clamped.max_greets, 3);
        assert!(retry_budget_after_disconnect(daily_only, 40, 30, 40).is_none());
    }
}
