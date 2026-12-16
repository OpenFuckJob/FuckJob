//! Bounded background job queue and scheduler.
//!
//! Browser automation itself remains synchronous from the scheduler's point of view: every
//! dispatched job owns a dedicated OS thread and a current-thread Tokio runtime.  Keeping the
//! scheduling state here makes job cancellation and platform-level exclusion independent from
//! the browser implementation.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
};

use chrono::{SecondsFormat, Utc};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    config::{AppRuntimeConfig, MAX_PARALLEL_TASKS, MIN_PARALLEL_TASKS},
    rpa::{
        run_flow::{self, FlowMode, PlatformKind},
        schedule::PeriodicPlan,
    },
};

const MAX_QUEUED_TASKS: usize = 32;
const FINISHED_TASK_HISTORY_LIMIT: usize = 100;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobTaskState {
    Queued,
    Starting,
    Running,
    PausedForAuth,
    Stopping,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobTaskState {
    fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskProgress {
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub scanned: u32,
    #[serde(default)]
    pub greeted: u32,
    #[serde(default)]
    pub round_budget: u32,
    #[serde(default)]
    pub skip_salary: u32,
    #[serde(default)]
    pub skip_keyword: u32,
    #[serde(default)]
    pub skip_company: u32,
    #[serde(default)]
    pub skip_inactive: u32,
    #[serde(default)]
    pub skip_headhunter: u32,
    #[serde(default)]
    pub skip_outsourcing: u32,
    #[serde(default)]
    pub skip_ai: u32,
    #[serde(default)]
    pub skip_existing: u32,
}

impl TaskProgress {
    /// 按确定性过滤拒绝原因累加到对应跳过桶。
    pub fn record_filter_skip(&mut self, reason: &str) {
        if reason.contains("外包")
            || reason.contains("派遣")
            || reason.contains("驻场")
            || reason.contains("OD")
            || reason.contains("招转培")
        {
            self.skip_outsourcing += 1;
        } else if reason.contains("薪资")
            || reason.contains("面议")
            || reason.contains("月薪")
            || reason.contains("日薪")
            || reason.contains("时薪")
        {
            self.skip_salary += 1;
        } else if reason.contains("公司") {
            self.skip_company += 1;
        } else if reason.contains("关键词") || reason.contains("规则") {
            self.skip_keyword += 1;
        } else {
            self.skip_keyword += 1;
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct JobTaskInfo {
    pub task_id: String,
    pub platform: PlatformKind,
    pub mode: FlowMode,
    pub status: JobTaskState,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub auth_pause_reason: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profile_name: Option<String>,
    #[serde(default)]
    pub profile_snapshot_id: Option<String>,
    /// 周期投递任务提交时固定下来的计划，其他模式为空。
    /// 交给前端格式化而不是在这里拼字符串——启动弹窗本来就要预览同一份摘要
    #[serde(default)]
    pub plan: Option<PeriodicPlan>,
    /// 任务实时运行遥测（扫描数、已打招呼数、跳过归因与阶段提示）。
    #[serde(default)]
    pub progress: Option<TaskProgress>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct JobTaskOverview {
    pub tasks: Vec<JobTaskInfo>,
    pub running_count: usize,
    pub queued_count: usize,
    pub max_parallel_tasks: usize,
}

struct AuthPauseGate {
    paused: Mutex<bool>,
    cv: Condvar,
}

impl AuthPauseGate {
    fn new() -> Self {
        Self {
            paused: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn set_paused(&self, paused: bool) {
        let mut guard = self.paused.lock().unwrap_or_else(|e| e.into_inner());
        *guard = paused;
        if !paused {
            self.cv.notify_all();
        }
    }

    fn wake(&self) {
        let mut guard = self.paused.lock().unwrap_or_else(|e| e.into_inner());
        *guard = false;
        self.cv.notify_all();
    }

    fn wait_until_resumed(&self, cancelled: &AtomicBool) -> bool {
        let mut guard = self.paused.lock().unwrap_or_else(|e| e.into_inner());
        while *guard {
            if cancelled.load(Ordering::SeqCst) {
                return false;
            }
            let (next_guard, _) = self
                .cv
                .wait_timeout(guard, std::time::Duration::from_millis(250))
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
        !cancelled.load(Ordering::SeqCst)
    }
}

struct TaskEntry {
    info: JobTaskInfo,
    plan: Option<PeriodicPlan>,
    config: Arc<AppRuntimeConfig>,
    rotation_configs: Arc<Vec<AppRuntimeConfig>>,
    cancelled: Arc<AtomicBool>,
    auth_gate: Arc<AuthPauseGate>,
}

struct SchedulerState {
    tasks: HashMap<String, TaskEntry>,
    queue: VecDeque<String>,
    running_by_platform: HashMap<PlatformKind, String>,
    running_count: usize,
    max_parallel_tasks: usize,
}

impl SchedulerState {
    fn new(max_parallel_tasks: usize) -> Self {
        Self {
            tasks: HashMap::new(),
            queue: VecDeque::new(),
            running_by_platform: HashMap::new(),
            running_count: 0,
            max_parallel_tasks: normalize_parallelism(max_parallel_tasks),
        }
    }

    #[cfg(test)]
    fn enqueue(
        &mut self,
        platform: PlatformKind,
        mode: FlowMode,
        plan: Option<PeriodicPlan>,
        config: Arc<AppRuntimeConfig>,
        profile: Option<JobTaskProfile>,
    ) -> Result<JobTaskInfo, String> {
        self.enqueue_with_rotation(platform, mode, plan, config, Vec::new(), profile)
    }

    fn enqueue_with_rotation(
        &mut self,
        platform: PlatformKind,
        mode: FlowMode,
        plan: Option<PeriodicPlan>,
        config: Arc<AppRuntimeConfig>,
        rotation_configs: Vec<AppRuntimeConfig>,
        profile: Option<JobTaskProfile>,
    ) -> Result<JobTaskInfo, String> {
        if self.queue.len() >= MAX_QUEUED_TASKS {
            return Err(format!(
                "任务队列已满（最多等待 {MAX_QUEUED_TASKS} 个任务）"
            ));
        }

        // 长驻任务永不自然结束，而平台锁的容量是 1。同平台已有活跃长驻任务时，
        // 无论再提交长驻任务还是短任务（单轮投递/回复未读/同步消息），新任务都会永远停在
        // 队列里等待一个不会结束的任务——当场明确拒绝比让任务永久排队饿死容易排查得多。
        if let Some(holder) = self.tasks.values().find(|entry| {
            entry.info.platform == platform
                && entry.info.mode.is_long_running()
                && !entry.info.status.is_terminal()
        }) {
            return Err(match (holder.info.mode, mode) {
                (FlowMode::PeriodicJobHunting, FlowMode::PollingReply) => {
                    "该平台已有周期投递任务，它的等待期已经在自动回复未读消息，无需另开轮询回复"
                        .to_string()
                }
                (FlowMode::PeriodicJobHunting, FlowMode::ReplyUnread) => {
                    "该平台已有周期投递任务，它的等待期已经在自动回复未读消息；如需手动执行回复未读，请先停止当前周期投递任务"
                        .to_string()
                }
                (existing, _) if existing == mode => format!(
                    "该平台已有{}任务，请先停止后再重新启动",
                    mode.display_name()
                ),
                (existing, _) => format!(
                    "该平台已有{}任务，请先停止后再启动{}",
                    existing.display_name(),
                    mode.display_name()
                ),
            });
        }

        let now = timestamp();
        let task_id = Uuid::new_v4().to_string();
        let info = JobTaskInfo {
            task_id: task_id.clone(),
            platform,
            mode,
            status: JobTaskState::Queued,
            created_at: now,
            started_at: None,
            finished_at: None,
            error: None,
            auth_pause_reason: None,
            profile_id: profile.as_ref().and_then(|value| value.profile_id.clone()),
            profile_name: profile
                .as_ref()
                .and_then(|value| value.profile_name.clone()),
            profile_snapshot_id: profile.and_then(|value| value.profile_snapshot_id),
            plan: plan.clone(),
            progress: None,
        };
        self.tasks.insert(
            task_id.clone(),
            TaskEntry {
                info: info.clone(),
                plan,
                config,
                rotation_configs: Arc::new(rotation_configs),
                cancelled: Arc::new(AtomicBool::new(false)),
                auth_gate: Arc::new(AuthPauseGate::new()),
            },
        );
        self.queue.push_back(task_id);
        Ok(info)
    }

    /// Takes the oldest task whose platform is currently available.
    ///
    /// This preserves FIFO order for every platform while allowing a Liepin task to pass a
    /// waiting Boss task when Boss already has a worker (and vice versa).
    fn take_next_runnable(&mut self) -> Option<WorkerInput> {
        if self.running_count >= self.max_parallel_tasks {
            return None;
        }

        let queue_index = self.queue.iter().position(|task_id| {
            self.tasks
                .get(task_id)
                .is_some_and(|entry| !self.running_by_platform.contains_key(&entry.info.platform))
        })?;
        let task_id = self.queue.remove(queue_index)?;
        let entry = self.tasks.get_mut(&task_id)?;
        entry.info.status = JobTaskState::Starting;
        entry.info.started_at = Some(timestamp());
        self.running_count += 1;
        self.running_by_platform
            .insert(entry.info.platform, task_id.clone());

        Some(WorkerInput {
            task_id,
            platform: entry.info.platform,
            mode: entry.info.mode,
            plan: entry.plan.clone(),
            config: Arc::clone(&entry.config),
            rotation_configs: Arc::clone(&entry.rotation_configs),
            cancelled: Arc::clone(&entry.cancelled),
        })
    }

    fn request_stop(&mut self, task_id: &str) -> Result<Option<JobTaskInfo>, String> {
        let entry = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| "求职任务不存在".to_string())?;
        match entry.info.status {
            JobTaskState::Queued => {
                entry.cancelled.store(true, Ordering::SeqCst);
                entry.info.status = JobTaskState::Cancelled;
                entry.info.auth_pause_reason = None;
                entry.info.finished_at = Some(timestamp());
                entry.auth_gate.wake();
                let cancelled_info = entry.info.clone();
                self.queue.retain(|queued_id| queued_id != task_id);
                Ok(Some(cancelled_info))
            }
            JobTaskState::Starting | JobTaskState::Running | JobTaskState::PausedForAuth => {
                entry.cancelled.store(true, Ordering::SeqCst);
                entry.info.status = JobTaskState::Stopping;
                entry.info.auth_pause_reason = None;
                entry.auth_gate.wake();
                Ok(None)
            }
            JobTaskState::Stopping => {
                entry.auth_gate.wake();
                Ok(None)
            }
            status if status.is_terminal() => Err("求职任务已结束".to_string()),
            _ => unreachable!("all task states are covered"),
        }
    }

    fn pause_for_auth(&mut self, task_id: &str, reason: String) -> bool {
        let Some(entry) = self.tasks.get_mut(task_id) else {
            return false;
        };
        if entry.cancelled.load(Ordering::SeqCst)
            || entry.info.status == JobTaskState::Stopping
            || entry.info.status.is_terminal()
        {
            return false;
        }
        entry.auth_gate.set_paused(true);
        entry.info.status = JobTaskState::PausedForAuth;
        entry.info.auth_pause_reason = Some(reason);
        true
    }

    fn resume_auth_paused(&mut self, task_id: &str) -> Result<JobTaskInfo, String> {
        let entry = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| "求职任务不存在".to_string())?;
        if entry.info.status != JobTaskState::PausedForAuth {
            return Err("该任务当前未处于等待重新登录状态".to_string());
        }
        if entry.cancelled.load(Ordering::SeqCst) {
            return Err("求职任务正在停止，无法恢复".to_string());
        }
        entry.info.status = JobTaskState::Running;
        entry.info.auth_pause_reason = None;
        entry.auth_gate.wake();
        Ok(entry.info.clone())
    }

    fn mark_running(&mut self, task_id: &str) {
        if let Some(entry) = self.tasks.get_mut(task_id) {
            if entry.cancelled.load(Ordering::SeqCst) {
                entry.info.status = JobTaskState::Stopping;
            } else {
                entry.info.status = JobTaskState::Running;
            }
            entry.info.auth_pause_reason = None;
        }
    }

    fn update_progress(&mut self, task_id: &str, patch: impl FnOnce(&mut TaskProgress)) {
        if let Some(entry) = self.tasks.get_mut(task_id) {
            let progress = entry.info.progress.get_or_insert_with(TaskProgress::default);
            patch(progress);
        }
    }

    fn reset_round_progress(&mut self, task_id: &str, round_budget: u32, phase: String) {
        if let Some(entry) = self.tasks.get_mut(task_id) {
            entry.info.progress = Some(TaskProgress {
                phase,
                round_budget,
                ..TaskProgress::default()
            });
        }
    }

    fn finish(&mut self, task_id: &str, result: Result<(), anyhow::Error>) -> Option<JobTaskInfo> {
        let entry = self.tasks.get_mut(task_id)?;
        let platform = entry.info.platform;
        let cancelled = entry.cancelled.load(Ordering::SeqCst);
        entry.info.auth_pause_reason = None;
        entry.auth_gate.wake();
        entry.info.finished_at = Some(timestamp());
        match (cancelled, result) {
            (true, _) => {
                entry.info.status = JobTaskState::Cancelled;
                entry.info.error = None;
            }
            (false, Ok(())) => entry.info.status = JobTaskState::Succeeded,
            (false, Err(error)) => {
                entry.info.status = JobTaskState::Failed;
                entry.info.error = Some(error.to_string());
            }
        }
        let finished_info = entry.info.clone();
        self.running_count = self.running_count.saturating_sub(1);
        if self
            .running_by_platform
            .get(&platform)
            .is_some_and(|running_id| running_id == task_id)
        {
            self.running_by_platform.remove(&platform);
        }
        self.trim_finished_history();
        Some(finished_info)
    }

    fn overview(&self) -> JobTaskOverview {
        let mut tasks = self
            .tasks
            .values()
            .map(|entry| entry.info.clone())
            .collect::<Vec<_>>();
        tasks.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.task_id.cmp(&left.task_id))
        });
        JobTaskOverview {
            tasks,
            running_count: self.running_count,
            queued_count: self.queue.len(),
            max_parallel_tasks: self.max_parallel_tasks,
        }
    }

    fn trim_finished_history(&mut self) {
        let mut finished = self
            .tasks
            .iter()
            .filter(|(_, entry)| entry.info.status.is_terminal())
            .map(|(task_id, entry)| (task_id.clone(), entry.info.finished_at.clone()))
            .collect::<Vec<_>>();
        if finished.len() <= FINISHED_TASK_HISTORY_LIMIT {
            return;
        }
        finished.sort_by(|left, right| left.1.cmp(&right.1));
        let remove_count = finished.len() - FINISHED_TASK_HISTORY_LIMIT;
        for (task_id, _) in finished.into_iter().take(remove_count) {
            self.tasks.remove(&task_id);
        }
    }
}

struct WorkerInput {
    task_id: String,
    platform: PlatformKind,
    mode: FlowMode,
    plan: Option<PeriodicPlan>,
    config: Arc<AppRuntimeConfig>,
    rotation_configs: Arc<Vec<AppRuntimeConfig>>,
    cancelled: Arc<AtomicBool>,
}

struct TaskManagerInner {
    state: Mutex<SchedulerState>,
    wake_scheduler: Condvar,
}

pub struct TaskManager {
    inner: Arc<TaskManagerInner>,
}

impl TaskManager {
    fn new() -> Self {
        let inner = Arc::new(TaskManagerInner {
            state: Mutex::new(SchedulerState::new(3)),
            wake_scheduler: Condvar::new(),
        });
        spawn_scheduler(Arc::clone(&inner));
        Self { inner }
    }

    pub fn submit(
        &self,
        platform: PlatformKind,
        mode: FlowMode,
        plan: Option<PeriodicPlan>,
        config: AppRuntimeConfig,
        profile: Option<JobTaskProfile>,
    ) -> Result<JobTaskInfo, String> {
        self.submit_with_rotation(platform, mode, plan, config, Vec::new(), profile)
    }

    pub fn submit_with_rotation(
        &self,
        platform: PlatformKind,
        mode: FlowMode,
        plan: Option<PeriodicPlan>,
        config: AppRuntimeConfig,
        rotation_configs: Vec<AppRuntimeConfig>,
        profile: Option<JobTaskProfile>,
    ) -> Result<JobTaskInfo, String> {
        let max_parallel_tasks = config.browser_config.max_parallel_tasks;
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.max_parallel_tasks = normalize_parallelism(max_parallel_tasks);
        let info = state.enqueue_with_rotation(
            platform,
            mode,
            plan,
            Arc::new(config),
            rotation_configs,
            profile,
        )?;
        self.inner.wake_scheduler.notify_one();
        drop(state);
        notify_tray_if_ready();
        Ok(info)
    }

    pub fn overview(&self) -> JobTaskOverview {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .overview()
    }

    pub fn stop(&self, task_id: &str) -> Result<(), String> {
        let result = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.request_stop(task_id)
        };
        self.inner.wake_scheduler.notify_one();
        if let Ok(Some(info)) = &result {
            crate::dao::task_history_dao::record_from_task_info(info);
        }
        notify_tray_if_ready();
        result.map(|_| ())
    }

    pub fn stop_all(&self) -> Result<usize, String> {
        let (stopped, cancelled_infos) = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let active_ids: Vec<String> = state
                .tasks
                .values()
                .filter(|entry| !entry.info.status.is_terminal())
                .map(|entry| entry.info.task_id.clone())
                .collect();
            let mut stopped = 0usize;
            let mut cancelled_infos = Vec::new();
            for task_id in active_ids {
                if let Ok(maybe_info) = state.request_stop(&task_id) {
                    stopped += 1;
                    if let Some(info) = maybe_info {
                        cancelled_infos.push(info);
                    }
                }
            }
            self.inner.wake_scheduler.notify_one();
            (stopped, cancelled_infos)
        };
        for info in &cancelled_infos {
            crate::dao::task_history_dao::record_from_task_info(info);
        }
        notify_tray_if_ready();
        Ok(stopped)
    }

    pub fn resume_auth_paused(&self, task_id: &str) -> Result<JobTaskInfo, String> {
        let result = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.resume_auth_paused(task_id)
        };
        notify_tray_if_ready();
        result
    }

    pub(crate) fn pause_for_auth(&self, task_id: &str, reason: String) -> bool {
        let paused = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.pause_for_auth(task_id, reason)
        };
        if paused {
            notify_tray_if_ready();
        }
        paused
    }

    pub(crate) fn update_progress(&self, task_id: &str, patch: impl FnOnce(&mut TaskProgress)) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.update_progress(task_id, patch);
    }

    pub(crate) fn reset_round_progress(&self, task_id: &str, round_budget: u32, phase: String) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.reset_round_progress(task_id, round_budget, phase);
    }

    pub(crate) fn wait_while_auth_paused(&self, task_id: &str) -> bool {
        let pair = {
            let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .tasks
                .get(task_id)
                .map(|entry| (Arc::clone(&entry.auth_gate), Arc::clone(&entry.cancelled)))
        };
        let Some((gate, cancelled)) = pair else {
            return !run_flow::is_job_task_stop_requested();
        };
        gate.wait_until_resumed(&cancelled)
    }
}

/// 将当前 worker 对应的任务置为等待重新登录（`PausedForAuth`）状态。
pub fn pause_current_for_auth(reason: impl Into<String>) {
    if let Some(task_id) = run_flow::current_job_task_id() {
        JOB_TASK_MANAGER.pause_for_auth(&task_id, reason.into());
    }
}

/// 阻塞当前 worker，直到用户点击恢复（返回 `true`）或任务被停止取消（返回 `false`）。
pub fn wait_while_current_auth_paused() -> bool {
    let Some(task_id) = run_flow::current_job_task_id() else {
        return !run_flow::is_job_task_stop_requested();
    };
    JOB_TASK_MANAGER.wait_while_auth_paused(&task_id)
}

/// 更新当前 worker 对应任务的实时执行遥测；非任务线程（如单测）下静默忽略。
pub fn update_current_task_progress(patch: impl FnOnce(&mut TaskProgress)) {
    if let Some(task_id) = run_flow::current_job_task_id() {
        JOB_TASK_MANAGER.update_progress(&task_id, patch);
    }
}

/// 更新当前 worker 对应任务的阶段提示；非任务线程下静默忽略。
pub fn set_current_task_phase(phase: impl Into<String>) {
    let phase = phase.into();
    update_current_task_progress(|progress| {
        progress.phase = phase;
    });
}

/// 新一轮投递开始时重置本轮进度计数，并设置本轮预算与初始阶段。
pub fn reset_current_task_round_progress(round_budget: u32, phase: impl Into<String>) {
    if let Some(task_id) = run_flow::current_job_task_id() {
        JOB_TASK_MANAGER.reset_round_progress(&task_id, round_budget, phase.into());
    }
}

fn notify_tray_if_ready() {
    if let Some(handle) = crate::browser::app_handle() {
        crate::tray::refresh_tray_status(&handle);
    }
}

#[derive(Debug, Clone, Default)]
pub struct JobTaskProfile {
    pub profile_id: Option<String>,
    pub profile_name: Option<String>,
    pub profile_snapshot_id: Option<String>,
}

pub static JOB_TASK_MANAGER: Lazy<TaskManager> = Lazy::new(TaskManager::new);

fn spawn_scheduler(inner: Arc<TaskManagerInner>) {
    thread::Builder::new()
        .name("job-task-scheduler".to_string())
        .spawn(move || loop {
            let worker = {
                let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(worker) = state.take_next_runnable() {
                        break worker;
                    }
                    state = inner
                        .wake_scheduler
                        .wait(state)
                        .unwrap_or_else(|e| e.into_inner());
                }
            };
            spawn_worker(Arc::clone(&inner), worker);
        })
        .expect("failed to start job task scheduler");
}

/// 确保 worker 线程即便发生 panic 也能收尾并唤醒调度器，避免平台队列永久死锁。
struct WorkerFinishGuard {
    inner: Arc<TaskManagerInner>,
    task_id: String,
    finished: bool,
}

impl WorkerFinishGuard {
    fn new(inner: Arc<TaskManagerInner>, task_id: String) -> Self {
        Self {
            inner,
            task_id,
            finished: false,
        }
    }

    fn complete(&mut self, result: Result<(), anyhow::Error>) {
        if self.finished {
            return;
        }
        self.finished = true;
        let finished_info = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let finished_info = state.finish(&self.task_id, result);
            self.inner.wake_scheduler.notify_one();
            finished_info
        };
        if let Some(info) = finished_info {
            crate::dao::task_history_dao::record_from_task_info(&info);
        }
        notify_tray_if_ready();
    }
}

impl Drop for WorkerFinishGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = crate::logger::error("任务执行线程发生意外中断（panic），已自动释放平台锁");
            self.complete(Err(anyhow::anyhow!("任务执行线程异常中断")));
        }
    }
}

fn spawn_worker(inner: Arc<TaskManagerInner>, worker: WorkerInput) {
    let thread_name = format!("job-task-{}", &worker.task_id[..8]);
    thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            let _log_context =
                crate::logger::scoped_context(Some(worker.task_id.clone()), Some(worker.platform));
            let mut finish_guard =
                WorkerFinishGuard::new(Arc::clone(&inner), worker.task_id.clone());
            {
                let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                state.mark_running(&worker.task_id);
            }
            notify_tray_if_ready();

            let _task_context = run_flow::enter_job_task_context(
                worker.task_id.clone(),
                Arc::clone(&worker.cancelled),
            );
            let _notify_guard =
                crate::notification::scoped_notification(worker.config.notification_config.clone());
            let result = if worker.cancelled.load(Ordering::SeqCst) {
                Ok(())
            } else {
                // 自动分析的限额按「一次求职任务」计，每个新任务启动时归零
                crate::auto_analysis::reset_task_counter();
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(run_flow::execute_rpa_flow_with_rotation(
                        worker.platform,
                        worker.mode,
                        worker.plan.clone(),
                        &worker.config,
                        &worker.rotation_configs,
                    )),
                    Err(error) => Err(anyhow::anyhow!("创建任务运行时失败: {error}")),
                }
            };

            // 失败原因此前只进任务状态给前端看，日志里一点痕迹没有，
            // 事后回看日志只能看到任务戛然而止，查不出停在哪一步。
            // `{error:#}` 带上整条 context 链，CDP 那类报错才定位得到具体动作。
            if let Err(error) = &result {
                if !worker.cancelled.load(Ordering::SeqCst) {
                    let _ = crate::logger::error(format!("任务执行失败：{error:#}"));
                    if !crate::notification::risk_alert_sent_recently(
                        std::time::Duration::from_secs(5),
                    ) {
                        crate::notification::notify_current(
                            crate::notification::NotificationEvent::RiskAlert,
                            format!(
                                "{} {} 任务异常中断",
                                worker.platform.as_str(),
                                worker.mode.display_name()
                            ),
                            format!("{error:#}"),
                        );
                    }
                }
            }

            finish_guard.complete(result);
        })
        .expect("failed to start job task worker");
}

fn normalize_parallelism(value: usize) -> usize {
    value.clamp(MIN_PARALLEL_TASKS, MAX_PARALLEL_TASKS)
}

fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_app_config;

    #[cfg(test)]
    fn enqueue(state: &mut SchedulerState, platform: PlatformKind) -> JobTaskInfo {
        state
            .enqueue(
                platform,
                FlowMode::JobHunting,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap()
    }

    #[test]
    fn scheduler_runs_different_platforms_in_parallel_and_queues_same_platform() {
        let mut state = SchedulerState::new(2);
        let boss_first = enqueue(&mut state, PlatformKind::Boss);
        let boss_second = enqueue(&mut state, PlatformKind::Boss);
        let liepin = enqueue(&mut state, PlatformKind::Liepin);

        assert_eq!(
            state.take_next_runnable().unwrap().task_id,
            boss_first.task_id
        );
        assert_eq!(state.take_next_runnable().unwrap().task_id, liepin.task_id);
        assert!(state.take_next_runnable().is_none());
        assert_eq!(state.queue.front(), Some(&boss_second.task_id));
    }

    #[test]
    fn scheduler_runs_all_three_platforms_and_isolates_their_stop_flags() {
        let mut state=SchedulerState::new(3);
        let boss=enqueue(&mut state,PlatformKind::Boss);
        let boss_next=enqueue(&mut state,PlatformKind::Boss);
        let liepin=enqueue(&mut state,PlatformKind::Liepin);
        let job51=enqueue(&mut state,PlatformKind::Job51);
        let first=state.take_next_runnable().unwrap();
        let second=state.take_next_runnable().expect("猎聘必须并发运行");
        let third=state.take_next_runnable().expect("51job必须成为第三个并发worker");
        assert_eq!([first.task_id.clone(),second.task_id.clone(),third.task_id.clone()],[boss.task_id.clone(),liepin.task_id,job51.task_id]);
        assert!(state.take_next_runnable().is_none());
        assert_eq!(state.queue.front(),Some(&boss_next.task_id));
        state.request_stop(&boss.task_id).unwrap();
        assert!(first.cancelled.load(Ordering::SeqCst));
        assert!(!second.cancelled.load(Ordering::SeqCst));
        assert!(!third.cancelled.load(Ordering::SeqCst));
    }

    #[test]
    fn same_platform_tasks_keep_fifo_order() {
        let mut state = SchedulerState::new(2);
        let _first = enqueue(&mut state, PlatformKind::Boss);
        let second = enqueue(&mut state, PlatformKind::Boss);
        let first_worker = state.take_next_runnable().unwrap();
        state.finish(&first_worker.task_id, Ok(()));

        assert_eq!(state.take_next_runnable().unwrap().task_id, second.task_id);
    }

    #[test]
    fn cancelling_one_task_does_not_cancel_another() {
        let mut state = SchedulerState::new(2);
        let boss = enqueue(&mut state, PlatformKind::Boss);
        let liepin = enqueue(&mut state, PlatformKind::Liepin);
        let boss_worker = state.take_next_runnable().unwrap();
        let liepin_worker = state.take_next_runnable().unwrap();

        state.request_stop(&boss.task_id).unwrap();

        assert!(boss_worker.cancelled.load(Ordering::SeqCst));
        assert!(!liepin_worker.cancelled.load(Ordering::SeqCst));
        assert_eq!(
            state.tasks[&boss.task_id].info.status,
            JobTaskState::Stopping
        );
        assert_eq!(
            state.tasks[&liepin.task_id].info.status,
            JobTaskState::Starting
        );
    }

    #[test]
    fn cancelling_queued_task_removes_it_from_queue() {
        let mut state = SchedulerState::new(1);
        let first = enqueue(&mut state, PlatformKind::Boss);
        let queued = enqueue(&mut state, PlatformKind::Liepin);
        let _ = state.take_next_runnable().unwrap();

        state.request_stop(&queued.task_id).unwrap();

        assert!(state.queue.is_empty());
        assert_eq!(
            state.tasks[&queued.task_id].info.status,
            JobTaskState::Cancelled
        );
        assert_eq!(state.running_count, 1);
        assert_eq!(
            state.tasks[&first.task_id].info.status,
            JobTaskState::Starting
        );
    }

    #[test]
    fn duplicate_periodic_task_for_the_same_platform_is_rejected() {
        let mut state = SchedulerState::new(2);
        state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PeriodicJobHunting,
                Some(PeriodicPlan::every(30)),
                Arc::new(default_app_config()),
                None,
            )
            .unwrap();

        let error = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PeriodicJobHunting,
                Some(PeriodicPlan::every(60)),
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();

        assert!(error.contains("已有周期投递任务"));
    }

    #[test]
    fn duplicate_polling_reply_task_for_the_same_platform_is_rejected() {
        let mut state = SchedulerState::new(2);
        let enqueue_polling = |state: &mut SchedulerState| {
            state.enqueue(
                PlatformKind::Boss,
                FlowMode::PollingReply,
                None,
                Arc::new(default_app_config()),
                None,
            )
        };
        enqueue_polling(&mut state).unwrap();

        let error = enqueue_polling(&mut state).unwrap_err();

        assert!(error.contains("已有轮询回复任务"));
    }

    /// 同平台的两个长驻任务不能并存。它们都永不结束，而平台锁只有一个名额，
    /// 放行第二个等于让它永远排队——用户看到的是「任务已提交」却什么都没发生
    #[test]
    fn a_second_long_running_task_is_rejected_even_when_the_mode_differs() {
        let mut state = SchedulerState::new(2);
        state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PollingReply,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap();

        let error = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PeriodicJobHunting,
                Some(PeriodicPlan::every(30)),
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();

        assert!(error.contains("已有轮询回复任务"));
        assert!(error.contains("周期投递"));
    }

    /// 周期投递在跑时想开轮询回复，要说清楚它已经包含了这件事，
    /// 而不是甩一句「请先停止」——用户停掉投递去开回复，反而两头都少了一半
    #[test]
    fn starting_polling_reply_under_a_periodic_task_explains_it_is_already_covered() {
        let mut state = SchedulerState::new(2);
        state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PeriodicJobHunting,
                Some(PeriodicPlan::every(30)),
                Arc::new(default_app_config()),
                None,
            )
            .unwrap();

        let error = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PollingReply,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();

        assert!(error.contains("等待期已经在自动回复"));
    }

    /// 平台之间互不影响：BOSS 在轮询回复，猎聘照样能开自己的长驻任务
    #[test]
    fn long_running_tasks_on_different_platforms_do_not_block_each_other() {
        let mut state = SchedulerState::new(2);
        state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PollingReply,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap();

        assert!(state
            .enqueue(
                PlatformKind::Liepin,
                FlowMode::PollingReply,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .is_ok());
    }

    #[test]
    fn task_info_exposes_bound_profile_metadata() {
        let mut state = SchedulerState::new(1);
        let info = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::JobHunting,
                None,
                Arc::new(default_app_config()),
                Some(JobTaskProfile {
                    profile_id: Some("rust".into()),
                    profile_name: Some("Rust 后端".into()),
                    profile_snapshot_id: Some("fnv-1".into()),
                }),
            )
            .unwrap();

        assert_eq!(info.profile_id.as_deref(), Some("rust"));
        assert_eq!(info.profile_name.as_deref(), Some("Rust 后端"));
        assert_eq!(info.profile_snapshot_id.as_deref(), Some("fnv-1"));
    }

    #[test]
    fn worker_finish_guard_releases_platform_lock_on_panic() {
        let inner = Arc::new(TaskManagerInner {
            state: Mutex::new(SchedulerState::new(2)),
            wake_scheduler: Condvar::new(),
        });
        let (first_id, second_id) = {
            let mut state = inner.state.lock().unwrap();
            let first = enqueue(&mut state, PlatformKind::Boss);
            let second = enqueue(&mut state, PlatformKind::Boss);
            let taken = state.take_next_runnable().unwrap();
            assert_eq!(taken.task_id, first.task_id);
            state.mark_running(&taken.task_id);
            (first.task_id, second.task_id)
        };

        let guard_inner = Arc::clone(&inner);
        let guard_task_id = first_id.clone();
        let handle = thread::spawn(move || {
            let _guard = WorkerFinishGuard::new(guard_inner, guard_task_id);
            panic!("simulated worker panic");
        });
        assert!(handle.join().is_err());

        let mut state = inner.state.lock().unwrap();
        assert_eq!(state.tasks[&first_id].info.status, JobTaskState::Failed);
        assert!(state.tasks[&first_id]
            .info
            .error
            .as_deref()
            .is_some_and(|msg| msg.contains("异常中断")));
        assert_eq!(state.running_count, 0);
        assert!(!state.running_by_platform.contains_key(&PlatformKind::Boss));
        assert_eq!(state.take_next_runnable().unwrap().task_id, second_id);
    }

    #[test]
    fn paused_for_auth_state_serializes_as_snake_case() {
        let serialized = serde_json::to_string(&JobTaskState::PausedForAuth).unwrap();
        assert_eq!(serialized, "\"paused_for_auth\"");
    }

    #[test]
    fn pause_for_auth_and_resume_wakes_worker_cleanly_while_holding_platform_lock() {
        let inner = Arc::new(TaskManagerInner {
            state: Mutex::new(SchedulerState::new(2)),
            wake_scheduler: Condvar::new(),
        });
        let manager = TaskManager {
            inner: Arc::clone(&inner),
        };
        let task_id = {
            let mut state = inner.state.lock().unwrap();
            let info = state
                .enqueue(
                    PlatformKind::Boss,
                    FlowMode::PeriodicJobHunting,
                    Some(PeriodicPlan::every(30)),
                    Arc::new(default_app_config()),
                    None,
                )
                .unwrap();
            let worker = state.take_next_runnable().unwrap();
            state.mark_running(&worker.task_id);
            info.task_id
        };

        assert!(manager.pause_for_auth(&task_id, "登录态已失效，请重新扫码".into()));

        // PausedForAuth 仍占用平台锁，同平台不能再开第二个长驻任务
        {
            let mut state = inner.state.lock().unwrap();
            let entry = &state.tasks[&task_id];
            assert_eq!(entry.info.status, JobTaskState::PausedForAuth);
            assert_eq!(
                entry.info.auth_pause_reason.as_deref(),
                Some("登录态已失效，请重新扫码")
            );
            assert!(state
                .enqueue(
                    PlatformKind::Boss,
                    FlowMode::PeriodicJobHunting,
                    Some(PeriodicPlan::every(30)),
                    Arc::new(default_app_config()),
                    None,
                )
                .is_err());
        }

        let wait_inner = Arc::clone(&inner);
        let wait_task_id = task_id.clone();
        let handle = thread::spawn(move || {
            let worker_mgr = TaskManager { inner: wait_inner };
            worker_mgr.wait_while_auth_paused(&wait_task_id)
        });

        thread::sleep(std::time::Duration::from_millis(30));
        let resumed = manager.resume_auth_paused(&task_id).unwrap();
        assert_eq!(resumed.status, JobTaskState::Running);
        assert_eq!(resumed.auth_pause_reason, None);
        assert!(handle.join().unwrap(), "恢复后应返回 true");
    }

    #[test]
    fn stopping_auth_paused_task_wakes_worker_immediately_and_cancels() {
        let inner = Arc::new(TaskManagerInner {
            state: Mutex::new(SchedulerState::new(2)),
            wake_scheduler: Condvar::new(),
        });
        let manager = TaskManager {
            inner: Arc::clone(&inner),
        };
        let task_id = {
            let mut state = inner.state.lock().unwrap();
            let info = state
                .enqueue(
                    PlatformKind::Liepin,
                    FlowMode::PollingReply,
                    None,
                    Arc::new(default_app_config()),
                    None,
                )
                .unwrap();
            let worker = state.take_next_runnable().unwrap();
            state.mark_running(&worker.task_id);
            info.task_id
        };

        assert!(manager.pause_for_auth(&task_id, "需要重新登录".into()));

        let wait_inner = Arc::clone(&inner);
        let wait_task_id = task_id.clone();
        let handle = thread::spawn(move || {
            let worker_mgr = TaskManager { inner: wait_inner };
            worker_mgr.wait_while_auth_paused(&wait_task_id)
        });

        thread::sleep(std::time::Duration::from_millis(30));
        manager.stop(&task_id).unwrap();
        assert!(!handle.join().unwrap(), "停止后应返回 false");

        let mut state = inner.state.lock().unwrap();
        state.finish(&task_id, Ok(()));
        assert_eq!(state.tasks[&task_id].info.status, JobTaskState::Cancelled);
        assert_eq!(state.tasks[&task_id].info.auth_pause_reason, None);
    }

    #[test]
    fn task_progress_updates_round_reset_and_skip_buckets() {
        let mut state = SchedulerState::new(2);
        let task = enqueue(&mut state, PlatformKind::Boss);
        assert!(state.tasks[&task.task_id].info.progress.is_none());

        state.reset_round_progress(&task.task_id, 20, "扫描岗位中".to_string());
        state.update_progress(&task.task_id, |p| {
            p.scanned += 5;
            p.greeted += 2;
            p.skip_existing += 1;
            p.skip_inactive += 1;
            p.skip_headhunter += 1;
            p.skip_ai += 1;
            p.record_filter_skip("岗位薪资（10-15K）最高未达期望月薪 20K");
            p.record_filter_skip("薪资为「面议」，已按配置跳过");
            p.record_filter_skip("公司名称命中全局屏蔽名单“某司”");
            p.record_filter_skip("同一公司「某司」已建联 1 个岗位");
            p.record_filter_skip("岗位标题命中排除关键词“测试”");
            p.record_filter_skip("命中拒绝规则“排除实习”");
            p.record_filter_skip("命中外包/派遣特征“软通动力”");
            p.record_filter_skip("公司名称命中全局屏蔽名单“外包”");
        });

        let progress = state.tasks[&task.task_id].info.progress.clone().unwrap();
        assert_eq!(progress.phase, "扫描岗位中");
        assert_eq!(progress.round_budget, 20);
        assert_eq!(progress.scanned, 5);
        assert_eq!(progress.greeted, 2);
        assert_eq!(progress.skip_salary, 2);
        assert_eq!(progress.skip_company, 2);
        assert_eq!(progress.skip_keyword, 2);
        assert_eq!(progress.skip_outsourcing, 2);
        assert_eq!(progress.skip_inactive, 1);
        assert_eq!(progress.skip_headhunter, 1);
        assert_eq!(progress.skip_ai, 1);
        assert_eq!(progress.skip_existing, 1);

        // 非 worker 线程下调用线程绑定辅助函数应静默 no-op，绝不 panic
        reset_current_task_round_progress(10, "扫描岗位中");
        update_current_task_progress(|p| p.scanned += 1);
        set_current_task_phase("等待下轮 · 14:30");
    }

    #[test]
    fn record_filter_skip_classifies_outsourcing_before_company_and_keyword() {
        let mut progress = TaskProgress::default();
        progress.record_filter_skip("命中外包/派遣特征“软通动力”");
        progress.record_filter_skip("公司名称命中驻场黑名单");
        progress.record_filter_skip("岗位关键词包含 OD 岗");
        progress.record_filter_skip("疑似招转培机构");
        progress.record_filter_skip("命中拒绝规则“排除外包”");

        assert_eq!(progress.skip_outsourcing, 5);
        assert_eq!(progress.skip_company, 0);
        assert_eq!(progress.skip_keyword, 0);
        assert_eq!(progress.skip_salary, 0);
    }

    #[test]
    fn finish_and_queued_request_stop_return_terminal_task_info() {
        let mut state = SchedulerState::new(1);
        let first = enqueue(&mut state, PlatformKind::Boss);
        let queued = enqueue(&mut state, PlatformKind::Liepin);
        let running = state.take_next_runnable().unwrap();
        assert_eq!(running.task_id, first.task_id);

        // Stopping a queued task immediately transitions to Cancelled and returns terminal JobTaskInfo
        let cancelled = state
            .request_stop(&queued.task_id)
            .unwrap()
            .expect("取消排队中任务应直接返回终态 JobTaskInfo");
        assert_eq!(cancelled.task_id, queued.task_id);
        assert_eq!(cancelled.status, JobTaskState::Cancelled);
        assert!(cancelled.finished_at.is_some());

        // Stopping an active task returns Ok(None) because worker will emit terminal info in finish()
        assert!(state.request_stop(&first.task_id).unwrap().is_none());

        // Another task that fails returns Some(JobTaskInfo) with Failed status and error message
        let failing = enqueue(&mut state, PlatformKind::Job51);
        let cancelled_worker = state.finish(&first.task_id, Ok(())).unwrap();
        assert_eq!(cancelled_worker.status, JobTaskState::Cancelled);
        assert_eq!(cancelled_worker.error, None);

        let failing_worker = state.take_next_runnable().unwrap();
        assert_eq!(failing_worker.task_id, failing.task_id);
        let failed = state
            .finish(&failing.task_id, Err(anyhow::anyhow!("登录已过期")))
            .expect("失败任务 finish 应返回终态 JobTaskInfo");
        assert_eq!(failed.task_id, failing.task_id);
        assert_eq!(failed.status, JobTaskState::Failed);
        assert_eq!(failed.error.as_deref(), Some("登录已过期"));
        assert!(failed.finished_at.is_some());
    }

    #[test]
    fn short_tasks_are_rejected_on_platform_with_active_long_running_task() {
        let mut state = SchedulerState::new(3);
        let periodic = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::PeriodicJobHunting,
                Some(PeriodicPlan::every(30)),
                Arc::new(default_app_config()),
                None,
            )
            .unwrap();
        let worker = state.take_next_runnable().unwrap();
        state.mark_running(&worker.task_id);

        // Same-platform short tasks must be rejected immediately rather than starving in queue
        let hunt_err = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::JobHunting,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();
        assert!(hunt_err.contains("已有周期投递任务"));
        assert!(hunt_err.contains("单轮自动求职"));

        let reply_err = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::ReplyUnread,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();
        assert!(reply_err.contains("等待期已经在自动回复"));

        let sync_err = state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::SyncChatHistory,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();
        assert!(sync_err.contains("已有周期投递任务"));
        assert!(sync_err.contains("读取聊天消息"));
        assert!(state.queue.is_empty());

        // Different platform remains unaffected
        let liepin_short = state.enqueue(
            PlatformKind::Liepin,
            FlowMode::JobHunting,
            None,
            Arc::new(default_app_config()),
            None,
        );
        assert!(liepin_short.is_ok());

        // PollingReply also blocks same-platform short tasks
        let polling = state
            .enqueue(
                PlatformKind::Job51,
                FlowMode::PollingReply,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap();
        let job51_err = state
            .enqueue(
                PlatformKind::Job51,
                FlowMode::JobHunting,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .unwrap_err();
        assert!(job51_err.contains("已有轮询回复任务"));

        // Once the long-running task ends, short tasks on that platform are accepted again
        state.finish(&periodic.task_id, Ok(()));
        assert!(state
            .enqueue(
                PlatformKind::Boss,
                FlowMode::JobHunting,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .is_ok());
        state.request_stop(&polling.task_id).unwrap();
        assert!(state
            .enqueue(
                PlatformKind::Job51,
                FlowMode::JobHunting,
                None,
                Arc::new(default_app_config()),
                None,
            )
            .is_ok());
    }
}
