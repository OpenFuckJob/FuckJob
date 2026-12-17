//! BOSS 岗位打招呼的纯规则、URL/接口响应解析、招聘者活跃度判定与统计模型。

use std::{collections::HashMap, time::Instant};

use chrono::Local;
use rust_drission::DataPacket;
use urlencoding::encode;

use crate::{
    config::{AppRuntimeConfig, BossFilterConfig, BossRecruiterActiveThreshold, JobFilterConfig},
    dao::{company_history_dao, job_detail_dao, model::JobDetail},
    llm::JobSemanticMatch,
    logger,
    rpa::{
        boss::model::GreetJob,
        common::{record_decision_audit, AuditJobRef},
        error::RpaFlowError,
        run_flow::current_job_task_id,
        schedule::{BudgetVerdict, RoundBudget},
    },
};

/// 投递对的来源：搜索结果页或平台推荐位（geekGetJob?tag=5）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PairSource {
    Search,
    Recommend,
}

/// 一个投递对 = 搜索条件（关键词 × 城市）+ 来源；推荐位对 query/city 恒为空
#[derive(Debug, PartialEq)]
pub(super) struct SearchPair {
    pub(super) query: String,
    pub(super) city: Option<i64>,
    pub(super) source: PairSource,
}

/// 每跳过多少条已处理岗位打一次进度日志
pub(super) const SKIP_PROGRESS_STEP: u32 = 10;

pub(super) fn build_search_pairs(job_filter_config: &JobFilterConfig) -> Vec<SearchPair> {
    let queries = job_filter_config.effective_queries();
    let cities = job_filter_config.effective_cities();
    let queries = if queries.is_empty() {
        vec![String::new()]
    } else {
        queries
    };
    let cities = if cities.is_empty() {
        vec![None]
    } else {
        cities
    };
    let mut pairs = Vec::with_capacity(queries.len() * cities.len());
    for query in &queries {
        for &city in &cities {
            pairs.push(SearchPair {
                query: query.clone(),
                city,
                source: PairSource::Search,
            });
        }
    }
    pairs
}

pub(super) fn next_rotation_start(
    cursors: &mut HashMap<String, usize>,
    cursor_key: &str,
    count: usize,
) -> usize {
    if count <= 1 {
        return 0;
    }
    if cursors.len() > 256 && !cursors.contains_key(cursor_key) {
        cursors.clear();
    }
    let entry = cursors.entry(cursor_key.to_string()).or_insert(0);
    let start = *entry % count;
    *entry = (start + 1) % count;
    start
}

/// 岗位卡片被跳过的原因，用于区分统计
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SkipReason {
    /// 卡片带 is-seen 类，页面上已浏览过
    AlreadyViewed,
    /// 岗位 ID 已存在于本地库，之前已投递
    AlreadyProcessed,
    /// 卡片带猎头标识，按配置跳过
    Headhunter,
    /// 点击详情前已在列表卡片完成零点击前置过滤（薪资/面议）
    PreFilteredSalary,
    /// 点击详情前已在列表卡片完成零点击前置过滤（公司/同公司上限）
    PreFilteredCompany,
    /// 点击详情前已在列表卡片完成零点击前置过滤（关键词/正则规则）
    PreFilteredKeyword,
    /// 点击详情前已在列表卡片完成零点击前置过滤（外包/劳务派遣/OD）
    PreFilteredOutsourcing,
    /// 点击详情前已在列表卡片检测到招聘者活跃度不足
    PreFilteredInactive,
    /// 拟人化随机跳过：扫一眼标题就划过去了，没点开
    Humanized,
}

pub(super) fn classify_pre_filter_skip(reason: &str) -> SkipReason {
    if reason.contains("全局屏蔽名单") || reason.contains("公司名称命中排除关键词") {
        SkipReason::PreFilteredCompany
    } else if reason.contains("命中外包/派遣特征") {
        SkipReason::PreFilteredOutsourcing
    } else if reason.contains("薪资")
        || reason.contains("面议")
        || reason.contains("月薪")
        || reason.contains("日薪")
        || reason.contains("时薪")
    {
        SkipReason::PreFilteredSalary
    } else if reason.contains("公司") {
        SkipReason::PreFilteredCompany
    } else if reason.contains("关键词") || reason.contains("拒绝规则") || reason.contains("接受规则") {
        SkipReason::PreFilteredKeyword
    } else if reason.contains("外包") || reason.contains("派遣") {
        SkipReason::PreFilteredOutsourcing
    } else {
        SkipReason::PreFilteredKeyword
    }
}

/// 本轮（或本页）岗位处理统计
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RoundStats {
    /// 扫描到的岗位卡片数
    pub(super) scanned: u32,
    /// 因页面已浏览而跳过
    pub(super) skipped_viewed: u32,
    /// 因本地库已存在而跳过
    pub(super) skipped_processed: u32,
    /// 因确定性规则不匹配而跳过
    pub(super) skipped_rule: u32,
    /// 因 AI 语义复核未通过或失败而跳过
    pub(super) skipped_ai: u32,
    /// 因招聘者活跃度过低或无法识别而跳过
    pub(super) skipped_inactive: u32,
    /// 因 BOSS 猎头岗位过滤而跳过
    pub(super) skipped_headhunter: u32,
    /// 被拟人化随机跳过（「只看不投」）
    pub(super) skipped_humanize: u32,
    /// 卡片读取失败
    pub(super) read_failed: u32,
    /// 打招呼成功
    pub(super) greet_success: u32,
    /// 打招呼失败
    pub(super) greet_failed: u32,
}

impl RoundStats {
    pub(super) fn record_skip(&mut self, reason: SkipReason) {
        match reason {
            SkipReason::AlreadyViewed => self.skipped_viewed += 1,
            SkipReason::AlreadyProcessed => self.skipped_processed += 1,
            SkipReason::Headhunter => self.skipped_headhunter += 1,
            SkipReason::PreFilteredSalary
            | SkipReason::PreFilteredCompany
            | SkipReason::PreFilteredKeyword
            | SkipReason::PreFilteredOutsourcing => self.skipped_rule += 1,
            SkipReason::PreFilteredInactive => self.skipped_inactive += 1,
            SkipReason::Humanized => self.skipped_humanize += 1,
        }
    }

    /// 已浏览 + 已投递的跳过总数
    pub(super) fn skipped_known(&self) -> u32 {
        self.skipped_viewed + self.skipped_processed
    }

    /// 真正进入过打招呼流程的岗位数
    pub(super) fn engaged(&self) -> u32 {
        self.greet_success + self.greet_failed
    }

    /// 相对基准快照的增量，用于从累计值中还原出「本页」数据
    pub(super) fn since(&self, base: &Self) -> Self {
        Self {
            scanned: self.scanned.saturating_sub(base.scanned),
            skipped_viewed: self.skipped_viewed.saturating_sub(base.skipped_viewed),
            skipped_processed: self
                .skipped_processed
                .saturating_sub(base.skipped_processed),
            skipped_rule: self.skipped_rule.saturating_sub(base.skipped_rule),
            skipped_ai: self.skipped_ai.saturating_sub(base.skipped_ai),
            skipped_inactive: self.skipped_inactive.saturating_sub(base.skipped_inactive),
            skipped_headhunter: self.skipped_headhunter.saturating_sub(base.skipped_headhunter),
            skipped_humanize: self.skipped_humanize.saturating_sub(base.skipped_humanize),
            read_failed: self.read_failed.saturating_sub(base.read_failed),
            greet_success: self.greet_success.saturating_sub(base.greet_success),
            greet_failed: self.greet_failed.saturating_sub(base.greet_failed),
        }
    }

    pub(super) fn summary(&self) -> String {
        format!(
            "共扫描 {} 条岗位，已浏览跳过 {} 条，已投递跳过 {} 条，活跃度跳过 {} 条，猎头岗位跳过 {} 条，规则过滤跳过 {} 条，AI 复核跳过 {} 条，拟人化跳过 {} 条，读取失败 {} 条，打招呼成功 {} 条，打招呼失败 {} 条",
            self.scanned,
            self.skipped_viewed,
            self.skipped_processed,
            self.skipped_inactive,
            self.skipped_headhunter,
            self.skipped_rule,
            self.skipped_ai,
            self.skipped_humanize,
            self.read_failed,
            self.greet_success,
            self.greet_failed,
        )
    }

    /// 整轮结束时的累计摘要。每次滚动加载后外层都会把页面上的全部卡片重新扫一遍，
    /// 因此 scanned 与已浏览/已投递跳过数含重复扫描，措辞上必须与「本页」明确区分，
    /// 否则「共扫描 90 条岗位」会被误读成真的看过 90 个不同岗位。
    pub(super) fn total_summary(&self) -> String {
        format!(
            "打招呼成功 {} 条，失败 {} 条；活跃度跳过 {} 条，猎头岗位跳过 {} 条，规则过滤跳过 {} 条，AI 复核跳过 {} 条，拟人化跳过 {} 条，读取失败 {} 条；累计扫描岗位卡片 {} 次（含滚动后的重复扫描），其中因已浏览或已投递而跳过 {} 次",
            self.greet_success,
            self.greet_failed,
            self.skipped_inactive,
            self.skipped_headhunter,
            self.skipped_rule,
            self.skipped_ai,
            self.skipped_humanize,
            self.read_failed,
            self.scanned,
            self.skipped_known(),
        )
    }
}

/// 本轮任务的结束原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopReason {
    /// 岗位列表已触底
    ReachedBottom,
    /// 接口明确返回无更多岗位
    NoMoreFromApi,
    /// 连续多次滚动都没有加载出新岗位
    NoNewJobs,
    /// 连续多次等待岗位接口响应超时
    ApiTimeout,
    /// 用户主动停止
    UserStopped,
    /// 页面上没有任何岗位卡片
    EmptyList,
    /// 打招呼失败且策略要求立即终止
    GreetFailureAborted,
    /// 本轮打招呼条数达到设定上限
    GreetQuotaReached,
    /// 本轮耗时达到设定上限
    TimeLimitReached,
    /// 连续多次打招呼失败，本轮熔断
    TooManyGreetFailures,
    /// 命中平台每日沟通人数/次数上限
    PlatformDailyCap,
}

impl StopReason {
    pub(super) fn describe(&self) -> &'static str {
        match self {
            StopReason::ReachedBottom => "岗位列表已触底，该搜索条件下的岗位已全部浏览完毕",
            StopReason::NoMoreFromApi => "接口返回无更多岗位，该搜索条件下的岗位已全部浏览完毕",
            StopReason::GreetQuotaReached => {
                "本轮打招呼条数已达设定上限，提前结束本轮；周期投递会在下一轮继续"
            }
            StopReason::TimeLimitReached => {
                "本轮运行时长已达设定上限，提前结束本轮；周期投递会在下一轮继续"
            }
            StopReason::TooManyGreetFailures => {
                "连续多次打招呼失败，可能已达平台每日沟通上限或触发了安全验证，本轮提前结束"
            }
            StopReason::PlatformDailyCap => "BOSS 今日沟通人数已达上限，已冻结今日投递",
            StopReason::NoNewJobs => {
                "连续多次滚动均未加载到新岗位，判定已到列表末尾，这是正常结束、不是程序崩溃；可更换岗位关键词/城市，或改用周期投递持续跟进"
            }
            StopReason::ApiTimeout => {
                "连续多次等待岗位接口响应超时，已停止继续加载，这是正常结束、不是程序崩溃；可更换岗位关键词/城市，或改用周期投递持续跟进"
            }
            StopReason::UserStopped => "用户已手动停止求职任务",
            StopReason::EmptyList => "当前筛选条件下暂无岗位列表，建议放宽筛选条件后重试",
            StopReason::GreetFailureAborted => "打招呼失败已终止本轮任务",
        }
    }
}

/// 把预算判定翻译成本轮的结束原因。预算还够时返回 None
pub(super) fn budget_stop_reason(
    budget: &RoundBudget,
    stats: &RoundStats,
    round_started: Instant,
    consecutive_greet_failures: u32,
) -> Option<StopReason> {
    match budget.check(
        stats.greet_success,
        round_started.elapsed(),
        consecutive_greet_failures,
    ) {
        BudgetVerdict::Continue => None,
        BudgetVerdict::GreetLimit => Some(StopReason::GreetQuotaReached),
        BudgetVerdict::TimeLimit => Some(StopReason::TimeLimitReached),
        BudgetVerdict::FailureLimit => Some(StopReason::TooManyGreetFailures),
    }
}

/// 跳过计数达到步长时才打进度日志，避免刷屏
pub(super) fn should_log_skip_progress(skipped_in_round: u32) -> bool {
    skipped_in_round > 0 && skipped_in_round.is_multiple_of(SKIP_PROGRESS_STEP)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BossGuardKind {
    LoginExpired,
    SecurityCheck,
}

pub(super) fn classify_boss_guard_url(url: &str) -> Option<BossGuardKind> {
    let lower_url = url.to_ascii_lowercase();
    const LOGIN_URL_HINTS: &[&str] = &["login.zhipin.com", "/web/user/", "/login", "sign-in"];
    const SECURITY_URL_HINTS: &[&str] = &["security-check", "/safe/", "verify", "captcha"];
    if LOGIN_URL_HINTS.iter().any(|hint| lower_url.contains(hint)) {
        return Some(BossGuardKind::LoginExpired);
    }
    if SECURITY_URL_HINTS
        .iter()
        .any(|hint| lower_url.contains(hint))
    {
        return Some(BossGuardKind::SecurityCheck);
    }
    None
}

pub(super) fn classify_boss_guard(url: &str, page_text: &str) -> Option<BossGuardKind> {
    if let Some(kind) = classify_boss_guard_url(url) {
        return Some(kind);
    }
    const SECURITY_TEXT_HINTS: &[&str] = &[
        "安全问题",
        "安全验证",
        "验证码",
        "请完成验证",
        "滑块",
        "人机验证",
        "访问异常",
    ];
    const LOGIN_TEXT_HINTS: &[&str] = &[
        "请登录",
        "登录后查看",
        "登录已失效",
        "重新登录",
        "扫码登录",
        "验证码登录",
        "立即登录",
    ];
    if SECURITY_TEXT_HINTS
        .iter()
        .any(|hint| page_text.contains(hint))
    {
        return Some(BossGuardKind::SecurityCheck);
    }
    if LOGIN_TEXT_HINTS.iter().any(|hint| page_text.contains(hint)) {
        return Some(BossGuardKind::LoginExpired);
    }
    None
}

pub(super) fn format_boss_guard_error(
    stage: &str,
    kind: BossGuardKind,
    url: &str,
) -> anyhow::Error {
    match kind {
        BossGuardKind::LoginExpired => RpaFlowError::auth_expired(format!(
            "BOSS {stage}检测到登录态已失效，需要重新登录（当前页面：{url}），已保留页面"
        )),
        BossGuardKind::SecurityCheck => RpaFlowError::risk_verification(format!(
            "BOSS {stage}触发安全验证，需要重新登录或完成安全验证（当前页面：{url}），已保留页面"
        )),
    }
}

/// 判断岗位列表加载超时是否疑似由 BOSS 安全验证 / 登录失效引起
pub(super) fn looks_like_boss_guard(url: &str, page_text: &str) -> bool {
    const URL_HINTS: [&str; 5] = ["safe", "verify", "captcha", "login", "sign-in"];
    const TEXT_HINTS: [&str; 8] = [
        "安全问题",
        "安全验证",
        "验证码",
        "请完成验证",
        "滑块",
        "请登录",
        "登录已失效",
        "重新登录",
    ];

    let lower_url = url.to_lowercase();
    URL_HINTS.iter().any(|hint| lower_url.contains(hint))
        || TEXT_HINTS.iter().any(|hint| page_text.contains(hint))
}

/// 岗位列表等待超时时给用户的中文提示
pub(super) fn job_list_wait_error(url: &str, page_text: &str, source: &str) -> String {
    if looks_like_boss_guard(url, page_text) {
        format!(
            "岗位列表加载超时，可能触发了 BOSS 安全验证或登录已失效，请点击『检查BOSS环境』重新登录后重试（当前页面：{url}，原始错误：{source}）"
        )
    } else {
        format!(
            "岗位列表加载超时，请检查网络后重试；若持续失败，请点击『检查BOSS环境』确认登录状态（当前页面：{url}，原始错误：{source}）"
        )
    }
}

pub(super) fn job_list_wait_flow_error(
    url: &str,
    page_text: &str,
    source: &str,
) -> anyhow::Error {
    let message = job_list_wait_error(url, page_text, source);
    match classify_boss_guard(url, page_text) {
        Some(BossGuardKind::SecurityCheck) => RpaFlowError::risk_verification(message),
        Some(BossGuardKind::LoginExpired) => RpaFlowError::auth_expired(message),
        None => anyhow::anyhow!(message),
    }
}

pub(super) fn card_failure_message(error: &anyhow::Error) -> String {
    format!("处理岗位卡片失败，跳过当前岗位，继续处理：{error}")
}

pub(super) fn is_headhunter_tag_alt(value: &str) -> bool {
    value.trim() == "猎头"
}

pub(super) fn extract_recruiter_active_text(text: &str) -> Option<String> {
    const PATTERNS: &[&str] = &[
        "当前在线",
        "在线",
        "刚刚活跃",
        "今日活跃",
        "今天活跃",
        "3日内活跃",
        "三日内活跃",
        "3天内活跃",
        "三天内活跃",
        "本周活跃",
        "近一周活跃",
        "7日内活跃",
        "7天内活跃",
        "一周内活跃",
        "本月活跃",
        "2周内活跃",
        "两周内活跃",
        "二周内活跃",
        "近半月活跃",
        "半月内活跃",
        "15日内活跃",
        "十五日内活跃",
        "15天内活跃",
        "十五天内活跃",
        "一个月内活跃",
        "1个月内活跃",
        "30日内活跃",
        "30天内活跃",
        "2月内活跃",
        "2个月内活跃",
        "3月内活跃",
        "3个月内活跃",
        "4月内活跃",
        "4个月内活跃",
        "5月内活跃",
        "5个月内活跃",
        "近半年活跃",
        "半年内活跃",
        "半月前活跃",
        "一个月前活跃",
        "1个月前活跃",
        "两个月前活跃",
        "2个月前活跃",
        "半年前活跃",
    ];
    if let Some(pattern) = PATTERNS.iter().find(|pattern| text.contains(**pattern)) {
        return Some((*pattern).to_string());
    }

    let normalized = text.split_whitespace().collect::<Vec<_>>().join("");
    let Ok(regex) = regex::Regex::new(
        r"([0-9一二两三四五六七八九十半个]+)(分钟|小时|天|日|周|星期|个月|月|年)(?:前|内)活跃",
    ) else {
        return None;
    };
    regex
        .captures(&normalized)
        .and_then(|captures| captures.get(0).map(|m| m.as_str().to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RecruiterActiveRank {
    Online,
    JustActive,
    ThreeDays,
    ThisWeek,
    TwoWeeks,
    ThisMonth,
    TwoMonths,
    ThreeMonths,
    FourMonths,
    FiveMonths,
    HalfYear,
    Older,
}

fn active_threshold_rank(threshold: BossRecruiterActiveThreshold) -> Option<RecruiterActiveRank> {
    match threshold {
        BossRecruiterActiveThreshold::Online => Some(RecruiterActiveRank::Online),
        BossRecruiterActiveThreshold::JustActive => Some(RecruiterActiveRank::JustActive),
        BossRecruiterActiveThreshold::ThreeDays => Some(RecruiterActiveRank::ThreeDays),
        BossRecruiterActiveThreshold::ThisWeek
        | BossRecruiterActiveThreshold::SevenDays
        | BossRecruiterActiveThreshold::SevenDaysText => Some(RecruiterActiveRank::ThisWeek),
        BossRecruiterActiveThreshold::TwoWeeks => Some(RecruiterActiveRank::TwoWeeks),
        BossRecruiterActiveThreshold::ThisMonth => Some(RecruiterActiveRank::ThisMonth),
        BossRecruiterActiveThreshold::TwoMonths => Some(RecruiterActiveRank::TwoMonths),
        BossRecruiterActiveThreshold::ThreeMonths => Some(RecruiterActiveRank::ThreeMonths),
        BossRecruiterActiveThreshold::FourMonths => Some(RecruiterActiveRank::FourMonths),
        BossRecruiterActiveThreshold::FiveMonths => Some(RecruiterActiveRank::FiveMonths),
        BossRecruiterActiveThreshold::HalfYear | BossRecruiterActiveThreshold::HalfYearAgo => {
            Some(RecruiterActiveRank::HalfYear)
        }
        BossRecruiterActiveThreshold::Disabled => None,
    }
}

fn classify_recruiter_active_text(text: &str) -> RecruiterActiveRank {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join("");
    if text.contains("刚刚活跃")
        || text.contains("刚刚在线")
        || text.contains("今日活跃")
        || text.contains("今天活跃")
        || text.contains("今日在线")
        || text.contains("今天在线")
    {
        return RecruiterActiveRank::JustActive;
    }
    if matches!(normalized.as_str(), "在线" | "当前在线" | "实时在线")
        || (text.contains("在线")
            && !normalized.contains("分钟前")
            && !normalized.contains("小时前")
            && !normalized.contains("天前")
            && !normalized.contains("日前")
            && !normalized.contains("周前")
            && !normalized.contains("星期前")
            && !normalized.contains("月前")
            && !normalized.contains("年前")
            && !normalized.contains('内')
            && !normalized.contains("本周")
            && !normalized.contains("本月")
            && !normalized.contains("半年"))
    {
        return RecruiterActiveRank::Online;
    }
    if text.contains("3日内") || text.contains("三日内") {
        return RecruiterActiveRank::ThreeDays;
    }
    if text.contains("3天内") || text.contains("三天内") {
        return RecruiterActiveRank::ThreeDays;
    }
    if text.contains("本周")
        || text.contains("近一周")
        || text.contains("7日内")
        || text.contains("7天内")
        || text.contains("一周内")
    {
        return RecruiterActiveRank::ThisWeek;
    }
    if text.contains("2周内") || text.contains("两周内") || text.contains("二周内") {
        return RecruiterActiveRank::TwoWeeks;
    }
    if text.contains("本月")
        || text.contains("半月内")
        || text.contains("近半月")
        || text.contains("15日内")
        || text.contains("十五日内")
        || text.contains("15天内")
        || text.contains("十五天内")
        || text.contains("一个月内")
        || text.contains("1个月内")
        || text.contains("30日内")
        || text.contains("30天内")
    {
        return RecruiterActiveRank::ThisMonth;
    }
    if text.contains("2月内") || text.contains("2个月内") || text.contains("两月内") {
        return RecruiterActiveRank::TwoMonths;
    }
    if text.contains("3月内") || text.contains("3个月内") || text.contains("三月内") {
        return RecruiterActiveRank::ThreeMonths;
    }
    if text.contains("4月内") || text.contains("4个月内") || text.contains("四月内") {
        return RecruiterActiveRank::FourMonths;
    }
    if text.contains("5月内") || text.contains("5个月内") || text.contains("五月内") {
        return RecruiterActiveRank::FiveMonths;
    }
    if text.contains("近半年") || text.contains("半年内") || text.contains("半年前") {
        return RecruiterActiveRank::HalfYear;
    }

    if normalized.contains("分钟前") || normalized.contains("小时前") {
        return RecruiterActiveRank::JustActive;
    }
    if let Some(rank) = classify_relative_active_text(&normalized) {
        return rank;
    }
    if normalized.contains("天前") || normalized.contains("日前") {
        let days = parse_chinese_or_ascii_number(
            normalized
                .split_once('天')
                .or_else(|| normalized.split_once('日'))
                .map(|(value, _)| value)
                .unwrap_or_default(),
        )
        .unwrap_or(31);
        return classify_day_amount(days);
    }
    if normalized.contains("周前") || normalized.contains("星期前") {
        return RecruiterActiveRank::Older;
    }
    if normalized.contains("半月前")
        || normalized.contains("个月前")
        || normalized.contains("月前")
        || normalized.contains("年前")
    {
        return RecruiterActiveRank::Older;
    }

    RecruiterActiveRank::Older
}

fn classify_relative_active_text(text: &str) -> Option<RecruiterActiveRank> {
    let regex = regex::Regex::new(
        r"([0-9一二两三四五六七八九十半个]+)(分钟|小时|天|日|周|星期|个月|月|年)(前|内)(?:活跃|在线)",
    )
    .ok()?;
    let captures = regex.captures(text)?;
    let amount_text = captures.get(1).map(|m| m.as_str()).unwrap_or_default();
    let unit = captures.get(2).map(|m| m.as_str()).unwrap_or_default();
    let direction = captures.get(3).map(|m| m.as_str()).unwrap_or_default();
    let amount = parse_chinese_or_ascii_number(amount_text).unwrap_or_else(|| {
        if amount_text.contains('半') {
            1
        } else {
            u32::MAX
        }
    });

    match (unit, direction) {
        ("分钟" | "小时", _) => Some(RecruiterActiveRank::JustActive),
        ("天" | "日", "内" | "前") => Some(classify_day_amount(amount)),
        ("周" | "星期", "内" | "前") => Some(classify_week_amount(amount)),
        ("个月" | "月", "内" | "前") => Some(classify_month_amount(amount)),
        ("年", "内") if amount_text.contains('半') => Some(RecruiterActiveRank::HalfYear),
        ("年", "前") if amount_text.contains('半') => Some(RecruiterActiveRank::HalfYear),
        _ => Some(RecruiterActiveRank::Older),
    }
}

fn classify_day_amount(amount: u32) -> RecruiterActiveRank {
    match amount {
        0..=3 => RecruiterActiveRank::ThreeDays,
        4..=7 => RecruiterActiveRank::ThisWeek,
        8..=14 => RecruiterActiveRank::TwoWeeks,
        15..=31 => RecruiterActiveRank::ThisMonth,
        _ => RecruiterActiveRank::Older,
    }
}

fn classify_week_amount(amount: u32) -> RecruiterActiveRank {
    match amount {
        0 | 1 => RecruiterActiveRank::ThisWeek,
        2 => RecruiterActiveRank::TwoWeeks,
        3 | 4 => RecruiterActiveRank::ThisMonth,
        5..=8 => RecruiterActiveRank::TwoMonths,
        9..=13 => RecruiterActiveRank::ThreeMonths,
        14..=17 => RecruiterActiveRank::FourMonths,
        18..=22 => RecruiterActiveRank::FiveMonths,
        23..=26 => RecruiterActiveRank::HalfYear,
        _ => RecruiterActiveRank::Older,
    }
}

fn classify_month_amount(amount: u32) -> RecruiterActiveRank {
    match amount {
        0 | 1 => RecruiterActiveRank::ThisMonth,
        2 => RecruiterActiveRank::TwoMonths,
        3 => RecruiterActiveRank::ThreeMonths,
        4 => RecruiterActiveRank::FourMonths,
        5 => RecruiterActiveRank::FiveMonths,
        6 => RecruiterActiveRank::HalfYear,
        _ => RecruiterActiveRank::Older,
    }
}

fn parse_chinese_or_ascii_number(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Some(prefix) = value.strip_suffix('个') {
        return parse_chinese_or_ascii_number(prefix);
    }
    if let Ok(number) = value.parse::<u32>() {
        return Some(number);
    }
    if let Some(number) = parse_simple_chinese_number(value) {
        return Some(number);
    }
    None
}

fn parse_simple_chinese_number(value: &str) -> Option<u32> {
    fn digit(value: &str) -> Option<u32> {
        match value {
            "" => Some(0),
            "一" | "1" => Some(1),
            "二" | "两" | "2" => Some(2),
            "三" | "3" => Some(3),
            "四" | "4" => Some(4),
            "五" | "5" => Some(5),
            "六" | "6" => Some(6),
            "七" | "7" => Some(7),
            "八" | "8" => Some(8),
            "九" | "9" => Some(9),
            _ => None,
        }
    }

    if let Some((tens, ones)) = value.split_once('十') {
        let tens = if tens.is_empty() { 1 } else { digit(tens)? };
        return Some(tens * 10 + digit(ones)?);
    }

    match value {
        "一" | "1" => Some(1),
        "二" | "两" | "2" => Some(2),
        "三" | "3" => Some(3),
        "四" | "4" => Some(4),
        "五" | "5" => Some(5),
        "六" | "6" => Some(6),
        "七" | "7" => Some(7),
        "八" | "8" => Some(8),
        "九" | "9" => Some(9),
        "十" | "10" => Some(10),
        _ => None,
    }
}

pub(crate) fn evaluate_recruiter_active_skip_reason(
    active_text: &Option<String>,
    enabled: bool,
    threshold_setting: BossRecruiterActiveThreshold,
) -> Option<String> {
    if !enabled {
        return None;
    }
    let threshold = active_threshold_rank(threshold_setting)?;
    let Some(active_text) = active_text
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    else {
        return Some("未识别到招聘者活跃度".to_string());
    };

    let rank = classify_recruiter_active_text(active_text);
    (rank > threshold).then(|| {
        format!(
            "招聘者活跃度「{}」低于阈值「{}」",
            active_text,
            describe_active_threshold(threshold_setting)
        )
    })
}

pub(super) fn inactive_recruiter_skip_reason(
    active_text: &Option<String>,
    config: &BossFilterConfig,
) -> Option<String> {
    evaluate_recruiter_active_skip_reason(
        active_text,
        config.active_filter_enabled,
        config.active_threshold,
    )
}

fn describe_active_threshold(threshold: BossRecruiterActiveThreshold) -> &'static str {
    match threshold {
        BossRecruiterActiveThreshold::Online => "在线",
        BossRecruiterActiveThreshold::JustActive => "刚刚活跃",
        BossRecruiterActiveThreshold::ThreeDays => "3日内活跃",
        BossRecruiterActiveThreshold::ThisWeek => "本周活跃",
        BossRecruiterActiveThreshold::SevenDays => "7日内活跃",
        BossRecruiterActiveThreshold::SevenDaysText => "7天内活跃",
        BossRecruiterActiveThreshold::TwoWeeks => "2周内活跃",
        BossRecruiterActiveThreshold::ThisMonth => "本月活跃",
        BossRecruiterActiveThreshold::TwoMonths => "2月内活跃",
        BossRecruiterActiveThreshold::ThreeMonths => "3月内活跃",
        BossRecruiterActiveThreshold::FourMonths => "4月内活跃",
        BossRecruiterActiveThreshold::FiveMonths => "5月内活跃",
        BossRecruiterActiveThreshold::HalfYear => "近半年活跃",
        BossRecruiterActiveThreshold::HalfYearAgo => "半年前活跃",
        BossRecruiterActiveThreshold::Disabled => "不筛选",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct JobListResponse {
    pub(super) job_ids: Vec<String>,
    pub(super) has_more: bool,
    pub(super) code: Option<i64>,
    pub(super) message: Option<String>,
}

impl Default for JobListResponse {
    fn default() -> Self {
        Self {
            job_ids: Vec::new(),
            has_more: true,
            code: None,
            message: None,
        }
    }
}

impl JobListResponse {
    /// 检测 BOSS 搜索接口返回的风控/异常状态码（典型如 code=37 行为异常限制）。
    /// 一旦命中立刻熔断本轮，避免继续高频请求把轻度校验拖成临时封号。
    pub(super) fn risk_error(&self) -> Option<String> {
        let code = self.code?;
        if code == 0 {
            return None;
        }
        let message = self
            .message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("接口返回异常状态");
        if code == 37 {
            Some(format!(
                "检测到 BOSS 风控熔断（code=37：{message}），已立即停止本轮投递以保护账号；请在浏览器中检查账号状态并冷却 1~2 小时后再继续，同时建议降低每日上限或开启拟人化节奏"
            ))
        } else {
            Some(format!(
                "BOSS 岗位列表接口返回异常（code={code}：{message}），为保护账号已暂停本轮，请点击『检查BOSS环境』确认登录与验证状态"
            ))
        }
    }

    pub(super) fn risk_flow_error(&self) -> Option<anyhow::Error> {
        let code = self.code?;
        let text = self.risk_error()?;
        if code == 37 {
            return Some(RpaFlowError::soft_risk_cooldown(text));
        }
        let raw_message = self.message.as_deref().unwrap_or_default();
        if raw_message.contains("安全验证")
            || raw_message.contains("风控")
            || raw_message.contains("滑块")
            || raw_message.contains("验证码")
        {
            return Some(RpaFlowError::risk_verification(text));
        }
        if code == 1 || raw_message.contains("登录") {
            return Some(RpaFlowError::auth_expired(text));
        }
        Some(RpaFlowError::risk_verification(text))
    }
}

/// 从 joblist API 响应中提取 encryptJobId、hasMore 及风控状态码
pub(super) fn parse_joblist_response_str(body_str: &str) -> JobListResponse {
    let root: serde_json::Value = match serde_json::from_str(body_str) {
        Ok(v) => v,
        Err(_) => return JobListResponse::default(),
    };

    let code = root.get("code").and_then(|v| v.as_i64());
    let message = root
        .get("message")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let has_more = root
        .pointer("/zpData/hasMore")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let job_ids = root
        .pointer("/zpData/jobList")
        // geekGetJob（推荐位）返回 cardList 而非 jobList，两者结构一致
        .or_else(|| root.pointer("/zpData/cardList"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|job| {
                    job.get("encryptJobId")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();

    JobListResponse {
        job_ids,
        has_more,
        code,
        message,
    }
}

pub(super) fn parse_joblist_response(packet: &DataPacket) -> JobListResponse {
    let Some(body) = &packet.body else {
        return JobListResponse::default();
    };
    let Ok(body_str) = String::from_utf8(body.clone()) else {
        return JobListResponse::default();
    };
    parse_joblist_response_str(&body_str)
}

fn join_vec(values: &[i64]) -> Option<String> {
    if values.is_empty() {
        None
    } else {
        Some(
            values
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    }
}

// https://www.zhipin.com/web/geek/jobs?city=101290100&position=100121,101313&jobType=1901&salary=405&experience=102,101&degree=208,202,206&industry=100007,100003,100028&scale=302,303&stage=803,805,804&query=Python
pub(super) fn build_job_search_url_for(
    job_filter_config: &JobFilterConfig,
    query: &str,
    city: Option<i64>,
) -> String {
    let base_url = "https://www.zhipin.com/web/geek/jobs";

    let mut params: Vec<String> = Vec::new();

    if let Some(city) = city {
        params.push(format!("city={}", city));
    }
    if job_filter_config.job_type > 0 {
        params.push(format!("jobType={}", job_filter_config.job_type));
    }
    if job_filter_config.salary > 0 {
        params.push(format!("salary={}", job_filter_config.salary));
    }
    if let Some(experience) = join_vec(&job_filter_config.experience) {
        params.push(format!("experience={}", experience));
    }
    if let Some(degree) = join_vec(&job_filter_config.dgree) {
        params.push(format!("degree={}", degree));
    }
    if let Some(industry) = join_vec(&job_filter_config.industry) {
        params.push(format!("industry={}", industry));
    }
    if let Some(scale) = join_vec(&job_filter_config.scale) {
        params.push(format!("scale={}", scale));
    }
    if let Some(stage) = join_vec(&job_filter_config.stage) {
        params.push(format!("stage={}", stage));
    }

    let trimmed_query = query.trim();
    if !trimmed_query.is_empty() {
        params.push(format!("query={}", encode(trimmed_query)));
    }

    if params.is_empty() {
        base_url.to_string()
    } else {
        format!("{}?{}", base_url, params.join("&"))
    }
}

pub(super) fn extract_job_id(url: &str) -> Option<&str> {
    let prefix = "/job_detail/";
    let suffix = ".html";

    let start = url.find(prefix)? + prefix.len();
    let end = url[start..].find(suffix)? + start;

    Some(&url[start..end])
}

pub(super) fn greet_mode_label(config: &AppRuntimeConfig) -> String {
    if config.greet_config.llm_resource_ready() && config.llm_active() {
        "llm".to_string()
    } else {
        "static".to_string()
    }
}

/// 按当前任务上下文拼出岗位记录。
/// 打招呼后落库和「筛选通过即分析」共用它——后者触发时岗位还没入库，只能拿这份内存数据去分析。
pub(super) fn build_job_detail(
    job_id: &str,
    greet_job: &GreetJob,
    config: &AppRuntimeConfig,
    active_query: Option<&str>,
    pre_match: Option<&JobSemanticMatch>,
    greet_variant: Option<&str>,
    source_kind: Option<&str>,
) -> JobDetail {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let active = config.active_job_profile.as_ref();
    let search_query = active_query
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_string)
        // 推荐位岗位没有搜索词：来源维度由 source_kind 承载，不让主搜索词回填污染归因
        .or_else(|| {
            if source_kind.is_some() {
                return None;
            }
            let primary = config
                .job_filter_config
                .query
                .as_deref()?
                .trim();
            (!primary.is_empty()).then(|| primary.to_string())
        });
    let greet_variant = greet_variant
        .map(str::trim)
        .filter(|variant| !variant.is_empty())
        .map(str::to_string);
    JobDetail {
        resume_delivery_pending: false,
        source_url: Some(greet_job.detail_url.clone()),
        id: job_id.to_string(),
        platform: "boss".to_string(),
        source_task_id: current_job_task_id(),
        profile_id: active.map(|profile| profile.id.clone()),
        profile_name: active.map(|profile| profile.name.clone()),
        profile_snapshot_id: active.map(|profile| profile.snapshot_id.clone()),
        title: greet_job.title.clone(),
        company_name: greet_job.company_name.clone(),
        detail: greet_job.detail.clone(),
        salary: greet_job.salary.clone(),
        location: greet_job.location.clone(),
        is_reply: false,
        is_send_resume: false,
        recruiter_active_time: greet_job.recruiter_active_time.clone(),
        pre_match_score: pre_match.map(|m| m.score),
        pre_match_reason: pre_match.map(|m| m.reason.clone()),
        created_at: now.clone(),
        resume_sent_at: None,
        updated_at: now,
        pipeline_stage: None,
        notes: None,
        interview_at: None,
        interview_rounds: Vec::new(),
        offer_package: None,
        tags: Vec::new(),
        search_query,
        greet_mode: Some(greet_mode_label(config)),
        greet_variant,
        source_kind: source_kind.map(str::to_string),
    }
}

pub(super) fn save_job_detail(
    job_id: &str,
    greet_job: &GreetJob,
    config: &AppRuntimeConfig,
    active_query: Option<&str>,
    pre_match: Option<&JobSemanticMatch>,
    greet_variant: Option<&str>,
    source_kind: Option<&str>,
) -> JobDetail {
    let job_detail = build_job_detail(
        job_id,
        greet_job,
        config,
        active_query,
        pre_match,
        greet_variant,
        source_kind,
    );

    if let Err(e) = job_detail_dao::create(job_detail.clone()) {
        let _ = logger::warning(format!("保存岗位数据失败: {}", e));
    }
    let _ = company_history_dao::record_greet(
        &job_detail.id,
        "boss",
        &job_detail.company_name,
        &job_detail.title,
        chrono::Utc::now().timestamp_millis(),
    );
    record_decision_audit(
        AuditJobRef::from_rpa_job(
            greet_job,
            &job_detail.id,
            config.active_job_profile.as_ref().map(|p| p.id.as_str()),
        ),
        "greeted",
        "greeted",
        pre_match
            .map(|m| m.reason.clone())
            .unwrap_or_else(|| "初次沟通成功".to_string()),
        None,
        pre_match.map(|m| m.score),
    );
    job_detail
}

pub(super) fn greet_failure_message(title: &str, company_name: &str, error: &anyhow::Error) -> String {
    format!(
        "岗位打招呼失败：{} - {}，错误：{}。跳过当前岗位，继续处理",
        title, company_name, error
    )
}

fn clean_html_url(url: &str) -> String {
    url.replace("&amp;", "&")
}

pub(super) fn greet_button_matches_job(
    data_url: &str,
    redirect_url: &str,
    ka: &str,
    job_id: &str,
) -> bool {
    let data_url = clean_html_url(data_url);
    let redirect_url = clean_html_url(redirect_url);
    data_url.contains(job_id) || redirect_url.contains(job_id) || ka.contains(job_id)
}

pub(super) fn absolute_boss_url(url: &str) -> Option<String> {
    let cleaned = clean_html_url(url);
    let url = cleaned.trim();
    if url.is_empty() || url.starts_with("javascript:") {
        None
    } else if url.starts_with("https://") || url.starts_with("http://") {
        Some(url.to_string())
    } else if url.starts_with("//") {
        Some(format!("https:{url}"))
    } else if url.starts_with('/') {
        Some(format!("https://www.zhipin.com{url}"))
    } else {
        Some(format!("https://www.zhipin.com/{url}"))
    }
}

pub(super) fn is_chat_page_url(url: &str) -> bool {
    url.contains("/web/geek/chat")
}

pub(super) fn valid_chat_redirect_url(url: &str) -> Option<String> {
    let url = absolute_boss_url(url)?;

    is_chat_page_url(&url).then_some(url)
}

pub(super) fn is_greet_success_dialog_text(text: &str) -> bool {
    text.contains("已向BOSS发送消息")
}

pub(crate) fn is_boss_daily_cap_text(text: &str) -> bool {
    const CAP_PHRASES: &[&str] = &[
        "今日沟通人数已达上限",
        "今日沟通次数已达上限",
        "今日沟通已达上限",
        "今日沟通数已达上限",
        "沟通人数已达上限",
        "沟通次数已用完",
        "已达今日上限",
    ];
    let normalized: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    CAP_PHRASES.iter().any(|phrase| normalized.contains(phrase))
}

pub(super) fn should_continue_after_greet_failure() -> bool {
    true
}

pub(super) fn work_tab_navigation_url(greet_job: &GreetJob) -> &str {
    &greet_job.detail_url
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpa::{
        error::downcast_rpa_flow_error,
        run_flow::{
            classify_reply_error, is_auth_expired_error, is_fatal_risk_or_auth_error, PlatformKind,
            ReplyErrorDisposition,
        },
    };

    #[test]
    fn chat_redirect_does_not_require_the_current_job_id() {
        assert_eq!(valid_chat_redirect_url(""), None);
        assert_eq!(
            valid_chat_redirect_url("/web/geek/chat"),
            Some("https://www.zhipin.com/web/geek/chat".to_string())
        );
        assert_eq!(
            valid_chat_redirect_url("/web/geek/chat?id=conversation-123"),
            Some("https://www.zhipin.com/web/geek/chat?id=conversation-123".to_string())
        );
        assert_eq!(valid_chat_redirect_url("/web/geek/jobs"), None);
    }

    #[test]
    fn current_page_navigation_to_chat_is_a_success_signal() {
        assert!(is_chat_page_url("https://www.zhipin.com/web/geek/chat"));
        assert!(is_chat_page_url(
            "https://www.zhipin.com/web/geek/chat?id=conversation-123"
        ));
        assert!(!is_chat_page_url("https://www.zhipin.com/web/geek/jobs"));
    }

    #[test]
    fn a_single_greet_failure_does_not_stop_the_job_loop() {
        assert!(should_continue_after_greet_failure());
    }

    #[test]
    fn greeting_success_dialog_is_not_treated_as_a_failure() {
        assert!(is_greet_success_dialog_text("已向BOSS发送消息"));
        assert!(is_greet_success_dialog_text(
            "提示：已向BOSS发送消息，请等待回复"
        ));
        assert!(!is_greet_success_dialog_text("今日沟通次数已达上限"));
    }

    #[test]
    fn work_tab_navigates_to_job_detail_page_directly() {
        let job = GreetJob {
            platform: PlatformKind::Boss,
            platform_job_id: "a5de0e2bc67cb6a90nFz3925FlpZ".to_string(),
            title: "AI应用开发工程师".to_string(),
            company_name: "示例科技".to_string(),
            detail: "岗位描述".to_string(),
            salary: "30-60K".to_string(),
            location: Some("深圳".to_string()),
            recruiter_active_time: Some("本周活跃".to_string()),
            detail_url: "https://www.zhipin.com/job_detail/a5de0e2bc67cb6a90nFz3925FlpZ.html"
                .to_string(),
        };

        assert_eq!(
            work_tab_navigation_url(&job),
            "https://www.zhipin.com/job_detail/a5de0e2bc67cb6a90nFz3925FlpZ.html"
        );
    }

    #[test]
    fn formats_greet_failure_message_with_job_context_and_continue_hint() {
        let error = anyhow::anyhow!("发送按钮不可用");

        let message = greet_failure_message("后端工程师", "示例科技", &error);

        assert!(message.contains("后端工程师"));
        assert!(message.contains("示例科技"));
        assert!(message.contains("发送按钮不可用"));
        assert!(message.contains("跳过当前岗位，继续处理"));
    }

    #[test]
    fn card_failure_message_includes_error_and_continue_hint() {
        let error = anyhow::anyhow!("未加载岗位详情");

        let message = card_failure_message(&error);

        assert!(message.contains("未加载岗位详情"));
        assert!(message.contains("跳过当前岗位"));
        assert!(message.contains("继续处理"));
    }

    #[test]
    fn matches_current_job_from_start_chat_button_urls() {
        let job_id = "ec828fa57528b93e0nd83NW7FlRX";

        assert!(greet_button_matches_job(
            "/wapi/zpgeek/friend/add.json?jobId=ec828fa57528b93e0nd83NW7FlRX",
            "",
            "",
            job_id,
        ));
        assert!(greet_button_matches_job(
            "",
            "/web/geek/chat?id=abc&jobId=ec828fa57528b93e0nd83NW7FlRX",
            "",
            job_id,
        ));
        assert!(greet_button_matches_job(
            "",
            "",
            "cpc_job_list_chat_ec828fa57528b93e0nd83NW7FlRX",
            job_id,
        ));
        assert!(!greet_button_matches_job(
            "/wapi/zpgeek/friend/add.json?jobId=another-job",
            "/web/geek/chat?jobId=another-job",
            "cpc_job_list_chat_another-job",
            job_id,
        ));
    }

    #[test]
    fn normalizes_boss_chat_redirect_urls() {
        assert_eq!(
            absolute_boss_url("/web/geek/chat?id=abc"),
            Some("https://www.zhipin.com/web/geek/chat?id=abc".to_string())
        );
        assert_eq!(
            absolute_boss_url("https://www.zhipin.com/web/geek/chat?id=abc"),
            Some("https://www.zhipin.com/web/geek/chat?id=abc".to_string())
        );
        assert_eq!(absolute_boss_url("javascript:;"), None);
        assert_eq!(absolute_boss_url("  "), None);
    }

    #[test]
    fn job_list_timeout_hints_at_boss_security_check() {
        let message = job_list_wait_error(
            "https://www.zhipin.com/web/common/security-check.html?seed=x",
            "请完成验证后继续访问",
            "CDP error: Timed out while waiting for element: .rec-job-list",
        );

        assert!(message.contains("BOSS 安全验证或登录已失效"));
        assert!(message.contains("检查BOSS环境"));
        assert!(message.contains("Timed out while waiting for element"));

        let typed = job_list_wait_flow_error(
            "https://www.zhipin.com/web/common/security-check.html?seed=x",
            "请完成验证后继续访问",
            "CDP error: Timed out",
        );
        assert!(matches!(
            downcast_rpa_flow_error(&typed),
            Some(RpaFlowError::RiskVerification(_))
        ));
        assert!(!is_auth_expired_error(&typed));
        assert!(is_fatal_risk_or_auth_error(&typed));
    }

    #[test]
    fn job_list_timeout_detects_guard_from_login_url_only() {
        assert!(looks_like_boss_guard(
            "https://login.zhipin.com/?ka=header-login",
            "岗位列表"
        ));
        assert!(looks_like_boss_guard(
            "https://www.zhipin.com/web/geek/jobs",
            "抱歉，请登录后查看岗位"
        ));
        assert!(!looks_like_boss_guard(
            "https://www.zhipin.com/web/geek/jobs?city=101280600&query=Rust",
            "推荐职位 全部职位"
        ));
    }

    #[test]
    fn job_list_timeout_without_guard_signal_suggests_network_retry() {
        let message = job_list_wait_error(
            "https://www.zhipin.com/web/geek/jobs?query=Rust",
            "推荐职位",
            "CDP error: Timed out",
        );

        assert!(message.contains("请检查网络后重试"));
        assert!(!message.contains("可能触发了 BOSS 安全验证"));
    }

    #[test]
    fn round_stats_summary_covers_every_bucket() {
        let stats = RoundStats {
            scanned: 30,
            skipped_viewed: 12,
            skipped_processed: 15,
            skipped_rule: 1,
            skipped_ai: 1,
            skipped_inactive: 2,
            skipped_headhunter: 3,
            skipped_humanize: 2,
            read_failed: 0,
            greet_success: 1,
            greet_failed: 0,
        };

        let summary = stats.summary();

        assert!(summary.contains("共扫描 30 条岗位"));
        assert!(summary.contains("已浏览跳过 12 条"));
        assert!(summary.contains("已投递跳过 15 条"));
        assert!(summary.contains("活跃度跳过 2 条"));
        assert!(summary.contains("猎头岗位跳过 3 条"));
        assert!(summary.contains("规则过滤跳过 1 条"));
        assert!(summary.contains("AI 复核跳过 1 条"));
        assert!(summary.contains("拟人化跳过 2 条"));
        assert!(summary.contains("打招呼成功 1 条"));
        assert!(summary.contains("打招呼失败 0 条"));
    }

    #[test]
    fn humanized_skips_are_counted_separately_from_rule_skips() {
        let stats = RoundStats {
            scanned: 10,
            skipped_rule: 3,
            skipped_humanize: 2,
            greet_success: 5,
            ..RoundStats::default()
        };

        let summary = stats.total_summary();

        assert!(summary.contains("规则过滤跳过 3 条"));
        assert!(summary.contains("拟人化跳过 2 条"));
        assert_eq!(stats.engaged(), 5);
    }

    #[test]
    fn total_summary_marks_rescans_instead_of_claiming_distinct_jobs() {
        let stats = RoundStats {
            scanned: 90,
            skipped_viewed: 87,
            skipped_processed: 3,
            ..RoundStats::default()
        };

        let summary = stats.total_summary();

        assert!(summary.contains("累计扫描岗位卡片 90 次（含滚动后的重复扫描）"));
        assert!(summary.contains("因已浏览或已投递而跳过 90 次"));
        assert!(summary.contains("打招呼成功 0 条"));
        assert!(!summary.contains("共扫描 90 条岗位"));
    }

    #[test]
    fn a_humanized_skip_is_counted_on_its_own() {
        let mut stats = RoundStats::default();
        stats.record_skip(SkipReason::Humanized);
        stats.record_skip(SkipReason::AlreadyViewed);

        assert_eq!(stats.skipped_humanize, 1);
        assert_eq!(stats.skipped_known(), 1);
        assert_eq!(stats.engaged(), 0);
    }

    #[test]
    fn active_filter_accepts_this_week_but_skips_stale_recruiters() {
        let config = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::ThisWeek,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("在线".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("刚刚活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("本周活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("7天前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("2周内活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("半月前活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("近半年活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&None, &config).is_some());
    }

    #[test]
    fn active_filter_online_requires_explicit_online_status() {
        let config = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::Online,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("在线".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("当前在线".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("刚刚活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("今日活跃".to_string()), &config).is_some());
        assert!(
            inactive_recruiter_skip_reason(&Some("1小时前活跃".to_string()), &config).is_some()
        );
    }

    #[test]
    fn active_filter_classifies_days_ago_with_elapsed_days() {
        let seven_days = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::SevenDays,
            ..BossFilterConfig::default()
        };
        let two_weeks = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::TwoWeeks,
            ..BossFilterConfig::default()
        };
        let this_month = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::ThisMonth,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("7天前活跃".to_string()), &seven_days).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("七日前活跃".to_string()), &seven_days).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("8天前活跃".to_string()), &seven_days).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("8天前活跃".to_string()), &two_weeks).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("十四天前活跃".to_string()), &two_weeks).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("15天前活跃".to_string()), &two_weeks).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("31天前活跃".to_string()), &this_month).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("三十一日前活跃".to_string()), &this_month).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("32天前活跃".to_string()), &this_month).is_some());
    }

    #[test]
    fn active_filter_accepts_two_weeks_when_threshold_is_this_month() {
        let config = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::ThisMonth,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("2周内活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("1周前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("2周前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("四星期前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("半月前活跃".to_string()), &config).is_none());
        assert!(
            inactive_recruiter_skip_reason(&Some("一个月内活跃".to_string()), &config).is_none()
        );
        assert!(inactive_recruiter_skip_reason(&Some("5周前活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("2月内活跃".to_string()), &config).is_some());
    }

    #[test]
    fn active_filter_classifies_months_ago_with_elapsed_months() {
        let config = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::TwoMonths,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("一个月前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("1个月前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("两个月前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("2个月前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("三个月前活跃".to_string()), &config).is_some());
    }

    #[test]
    fn active_filter_accepts_real_boss_activity_thresholds() {
        let config = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::FiveMonths,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("5月内活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("5个月前活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("六个月前活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("近半年活跃".to_string()), &config).is_some());
        assert!(inactive_recruiter_skip_reason(&Some("半年前活跃".to_string()), &config).is_some());
    }

    #[test]
    fn active_filter_accepts_half_year_threshold() {
        let config = BossFilterConfig {
            active_filter_enabled: true,
            active_threshold: BossRecruiterActiveThreshold::HalfYear,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&Some("近半年活跃".to_string()), &config).is_none());
        assert!(inactive_recruiter_skip_reason(&Some("半年前活跃".to_string()), &config).is_none());
    }

    #[test]
    fn active_filter_can_be_disabled() {
        let config = BossFilterConfig {
            active_filter_enabled: false,
            active_threshold: BossRecruiterActiveThreshold::ThisWeek,
            ..BossFilterConfig::default()
        };

        assert!(inactive_recruiter_skip_reason(&None, &config).is_none());
        assert!(
            inactive_recruiter_skip_reason(&Some("一个月前活跃".to_string()), &config).is_none()
        );
    }

    #[test]
    fn extracts_recruiter_active_text_from_boss_copy() {
        assert_eq!(
            extract_recruiter_active_text("张三 HR 本周活跃").as_deref(),
            Some("本周活跃")
        );
        assert_eq!(
            extract_recruiter_active_text("张三 HR 7天前活跃").as_deref(),
            Some("7天前活跃")
        );
    }

    #[test]
    fn extracts_recruiter_active_text_from_real_boss_dom() {
        let html = r#"
            <span data-v-759013b4="" class="boss-online-tag">在线</span>
            <span data-v-759013b4="" class="boss-active-time">刚刚活跃</span>
            <div data-v-759013b4="" class="job-boss-info">
                <h2 data-v-759013b4="" class="name">
                    邱瑞轩
                    <i data-v-759013b4="" class="icon-vip"></i>
                    <span data-v-759013b4="" class="boss-active-time">刚刚活跃</span>
                </h2>
                <div data-v-759013b4="" class="boss-info-attr"> 中企云软 · 经理 </div>
            </div>
        "#;

        assert_eq!(extract_recruiter_active_text(html).as_deref(), Some("在线"));
        assert_eq!(
            extract_recruiter_active_text(
                r#"<span data-v-759013b4="" class="boss-active-time">刚刚活跃</span>"#
            )
            .as_deref(),
            Some("刚刚活跃")
        );
    }

    #[test]
    fn round_stats_distinguishes_viewed_and_processed_skips() {
        let mut stats = RoundStats::default();
        stats.record_skip(SkipReason::AlreadyViewed);
        stats.record_skip(SkipReason::AlreadyProcessed);
        stats.record_skip(SkipReason::AlreadyProcessed);
        stats.record_skip(SkipReason::Headhunter);

        assert_eq!(stats.skipped_viewed, 1);
        assert_eq!(stats.skipped_processed, 2);
        assert_eq!(stats.skipped_headhunter, 1);
        assert_eq!(stats.skipped_known(), 3);
        assert_eq!(stats.engaged(), 0);
    }

    #[test]
    fn headhunter_job_tag_requires_exact_alt_text() {
        assert!(is_headhunter_tag_alt("猎头"));
        assert!(is_headhunter_tag_alt(" 猎头 "));
        assert!(!is_headhunter_tag_alt(""));
        assert!(!is_headhunter_tag_alt("猎头岗位"));
        assert!(!is_headhunter_tag_alt("急聘"));
    }

    #[test]
    fn round_stats_since_yields_current_page_delta() {
        let base = RoundStats {
            scanned: 30,
            skipped_processed: 30,
            ..RoundStats::default()
        };
        let mut total = base.clone();
        total.scanned += 15;
        total.skipped_processed += 13;
        total.greet_success += 2;

        let round = total.since(&base);

        assert_eq!(round.scanned, 15);
        assert_eq!(round.skipped_processed, 13);
        assert_eq!(round.greet_success, 2);
        assert_eq!(round.engaged(), 2);
    }

    #[test]
    fn skip_progress_is_logged_in_batches_instead_of_every_card() {
        assert!(!should_log_skip_progress(0));
        assert!(!should_log_skip_progress(9));
        assert!(should_log_skip_progress(10));
        assert!(!should_log_skip_progress(11));
        assert!(should_log_skip_progress(30));
    }

    #[test]
    fn stop_reason_explains_normal_endings_with_next_steps() {
        assert!(StopReason::ReachedBottom.describe().contains("已触底"));
        assert!(StopReason::NoMoreFromApi.describe().contains("无更多岗位"));
        assert!(StopReason::UserStopped.describe().contains("手动停止"));
        assert!(StopReason::EmptyList.describe().contains("暂无岗位列表"));

        for reason in [StopReason::NoNewJobs, StopReason::ApiTimeout] {
            let text = reason.describe();
            assert!(text.contains("正常结束、不是程序崩溃"), "{text}");
            assert!(text.contains("周期投递"), "{text}");
        }
    }

    #[test]
    fn an_unlimited_budget_never_ends_the_round_early() {
        let stats = RoundStats {
            greet_success: 500,
            ..RoundStats::default()
        };

        assert_eq!(
            budget_stop_reason(&RoundBudget::unlimited(), &stats, Instant::now(), 99),
            None
        );
    }

    #[test]
    fn budget_limits_map_to_their_own_stop_reasons() {
        let budget = RoundBudget {
            max_greets: 3,
            max_minutes: 0,
            max_consecutive_greet_failures: 5,
        };
        let fresh = RoundStats::default();
        let spent = RoundStats {
            greet_success: 3,
            ..RoundStats::default()
        };

        assert_eq!(budget_stop_reason(&budget, &fresh, Instant::now(), 0), None);
        assert_eq!(
            budget_stop_reason(&budget, &spent, Instant::now(), 0),
            Some(StopReason::GreetQuotaReached)
        );
        assert_eq!(
            budget_stop_reason(&budget, &fresh, Instant::now(), 5),
            Some(StopReason::TooManyGreetFailures)
        );
    }

    #[test]
    fn budget_stop_reasons_read_as_normal_endings() {
        assert!(StopReason::GreetQuotaReached
            .describe()
            .contains("下一轮继续"));
        assert!(StopReason::TimeLimitReached
            .describe()
            .contains("下一轮继续"));
        assert!(StopReason::TooManyGreetFailures
            .describe()
            .contains("每日沟通上限"));
    }

    #[test]
    fn joblist_response_detects_boss_code_37_risk_control() {
        let ok_resp = parse_joblist_response_str(
            r#"{"code":0,"message":"Success","zpData":{"hasMore":true,"jobList":[{"encryptJobId":"j1"}]}}"#,
        );
        assert!(ok_resp.risk_error().is_none());
        assert!(ok_resp.risk_flow_error().is_none());
        assert_eq!(ok_resp.job_ids, vec!["j1".to_string()]);
        assert!(ok_resp.has_more);

        // 推荐位 geekGetJob 返回 cardList 而非 jobList
        let rec_resp = parse_joblist_response_str(
            r#"{"code":0,"message":"Success","zpData":{"hasMore":false,"cardList":[{"encryptJobId":"rec-1"},{"encryptJobId":"rec-2"}]}}"#,
        );
        assert!(rec_resp.risk_error().is_none());
        assert_eq!(
            rec_resp.job_ids,
            vec!["rec-1".to_string(), "rec-2".to_string()]
        );
        assert!(!rec_resp.has_more);

        let risk_resp = parse_joblist_response_str(
            r#"{"code":37,"message":"您的访问行为异常","zpData":{}}"#,
        );
        let err = risk_resp.risk_error().expect("code=37 must trigger circuit breaker");
        assert!(err.contains("code=37"));
        assert!(err.contains("风控熔断"));
        let typed_risk = risk_resp.risk_flow_error().unwrap();
        assert!(matches!(
            downcast_rpa_flow_error(&typed_risk),
            Some(RpaFlowError::SoftRiskCooldown(_))
        ));

        let other_err = parse_joblist_response_str(
            r#"{"code":1,"message":"登录态失效"}"#,
        );
        assert!(other_err.risk_error().unwrap().contains("code=1"));
        let typed_auth = other_err.risk_flow_error().unwrap();
        assert!(matches!(
            downcast_rpa_flow_error(&typed_auth),
            Some(RpaFlowError::AuthExpired(_))
        ));

        let verify_with_relogin = parse_joblist_response_str(
            r#"{"code":99,"message":"触发安全验证，请完成验证或重新登录"}"#,
        );
        let typed_verify = verify_with_relogin.risk_flow_error().unwrap();
        assert!(matches!(
            downcast_rpa_flow_error(&typed_verify),
            Some(RpaFlowError::RiskVerification(_))
        ));
        assert!(!is_auth_expired_error(&typed_verify));
        assert!(is_fatal_risk_or_auth_error(&typed_verify));
    }

    #[test]
    fn boss_daily_cap_text_detects_known_cap_phrases_and_ignores_normal_dialogs() {
        for phrase in [
            "今日沟通人数已达上限，明天再来吧",
            "提示：今日沟通次数已达上限",
            "今日沟通已达上限",
            "今日沟通数已达上限",
            "您今日沟通人数\n已达上限，请明日继续",
            "沟通人数已达上限",
            "免费沟通次数已用完",
            "您的打招呼已达今日上限",
        ] {
            assert!(is_boss_daily_cap_text(phrase), "expected cap match for: {phrase}");
        }

        for normal in [
            "已向BOSS发送消息",
            "确定要继续沟通吗？",
            "今日活跃",
            "欢迎投递简历",
            "",
        ] {
            assert!(!is_boss_daily_cap_text(normal), "unexpected cap match for: {normal}");
        }
    }

    #[test]
    fn boss_search_pairs_cross_queries_and_cities_and_rotate_round_robin() {
        let mut config = crate::config::default_app_config();
        config.job_filter_config.query = Some("Rust, Go".to_string());
        config.job_filter_config.cities = vec![101010100, 101280600];

        let pairs = build_search_pairs(&config.job_filter_config);
        assert_eq!(
            pairs,
            vec![
                SearchPair {
                    query: "Rust".to_string(),
                    city: Some(101010100),
                    source: PairSource::Search,
                },
                SearchPair {
                    query: "Rust".to_string(),
                    city: Some(101280600),
                    source: PairSource::Search,
                },
                SearchPair {
                    query: "Go".to_string(),
                    city: Some(101010100),
                    source: PairSource::Search,
                },
                SearchPair {
                    query: "Go".to_string(),
                    city: Some(101280600),
                    source: PairSource::Search,
                },
            ]
        );

        config.job_filter_config.query = None;
        let city_only_pairs = build_search_pairs(&config.job_filter_config);
        assert_eq!(
            city_only_pairs,
            vec![
                SearchPair {
                    query: String::new(),
                    city: Some(101010100),
                    source: PairSource::Search,
                },
                SearchPair {
                    query: String::new(),
                    city: Some(101280600),
                    source: PairSource::Search,
                },
            ]
        );

        let mut cursors = HashMap::new();
        assert_eq!(next_rotation_start(&mut cursors, "task-a", 4), 0);
        assert_eq!(next_rotation_start(&mut cursors, "task-a", 4), 1);
        assert_eq!(next_rotation_start(&mut cursors, "task-a", 4), 2);
        assert_eq!(next_rotation_start(&mut cursors, "task-a", 4), 3);
        assert_eq!(next_rotation_start(&mut cursors, "task-a", 4), 0);
        assert_eq!(next_rotation_start(&mut cursors, "task-b", 4), 0);
        assert_eq!(next_rotation_start(&mut cursors, "task-b", 1), 0);

        let url = build_job_search_url_for(&config.job_filter_config, "Rust 后端", Some(101280600));
        assert!(url.contains("city=101280600"));
        assert!(url.contains("query=Rust"));
    }

    #[test]
    fn boss_build_job_detail_records_active_query_and_greet_mode() {
        let mut config = crate::config::default_app_config();
        config.greet_config.enable_llm = false;
        let job = GreetJob {
            platform: PlatformKind::Boss,
            platform_job_id: "job-xyz".to_string(),
            title: "Rust 后端工程师".to_string(),
            company_name: "示例科技".to_string(),
            detail: "岗位职责".to_string(),
            salary: "25-40K".to_string(),
            location: Some("深圳".to_string()),
            recruiter_active_time: Some("刚刚活跃".to_string()),
            detail_url: "https://www.zhipin.com/job_detail/job-xyz.html".to_string(),
        };

        let pre_match = JobSemanticMatch {
            matched: true,
            score: 88,
            reason: "Rust 分布式系统经验高度契合".to_string(),
        };
        let detail = build_job_detail(
            "job-xyz",
            &job,
            &config,
            Some("Rust 工程师"),
            Some(&pre_match),
            Some("成果导向"),
            None,
        );
        assert_eq!(detail.search_query.as_deref(), Some("Rust 工程师"));
        assert_eq!(detail.greet_mode.as_deref(), Some("static"));
        assert_eq!(detail.greet_variant.as_deref(), Some("成果导向"));
        assert_eq!(detail.recruiter_active_time.as_deref(), Some("刚刚活跃"));
        assert_eq!(detail.pre_match_score, Some(88));
        assert_eq!(
            detail.pre_match_reason.as_deref(),
            Some("Rust 分布式系统经验高度契合")
        );

        let no_variant = build_job_detail("job-xyz", &job, &config, None, None, None, None);
        assert!(no_variant.greet_variant.is_none());

        let recommend =
            build_job_detail("job-rec", &job, &config, None, None, None, Some("recommend"));
        assert_eq!(recommend.source_kind.as_deref(), Some("recommend"));
        assert!(recommend.search_query.is_none());

        config.llm_config = Some(crate::config::LlmConfig {
            provider: crate::config::LlmProviderPreset::DeepSeek,
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-chat".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        config.greet_config.enable_llm = true;
        config.greet_config.reply_prompt = Some("生成开场白".to_string());
        config.greet_config.default_template = vec![crate::config::GreetResource {
            enabled: false,
            resource_type: crate::config::ReplayResourceType::LLM,
            content: String::new(),
        }];
        assert_eq!(greet_mode_label(&config), "static");

        config.greet_config.default_template[0].enabled = true;
        assert_eq!(greet_mode_label(&config), "llm");

        config.greet_config.reply_prompt = Some("   ".to_string());
        assert_eq!(greet_mode_label(&config), "static");
    }

    #[test]
    fn boss_detail_and_chat_guard_redirects_route_auth_and_security_check_distinctly() {
        assert_eq!(
            classify_boss_guard_url("https://login.zhipin.com/?ka=header-login"),
            Some(BossGuardKind::LoginExpired)
        );
        assert_eq!(
            classify_boss_guard_url("https://www.zhipin.com/web/user/?ka=header-login"),
            Some(BossGuardKind::LoginExpired)
        );
        assert_eq!(
            classify_boss_guard_url("https://www.zhipin.com/web/common/security-check.html?seed=1"),
            Some(BossGuardKind::SecurityCheck)
        );
        assert_eq!(
            classify_boss_guard_url("https://www.zhipin.com/job_detail/abc123.html"),
            None
        );

        assert_eq!(
            classify_boss_guard("https://www.zhipin.com/web/geek/chat", "登录已失效，请重新登录"),
            Some(BossGuardKind::LoginExpired)
        );
        assert_eq!(
            classify_boss_guard("https://www.zhipin.com/web/geek/chat", "请完成安全验证后继续"),
            Some(BossGuardKind::SecurityCheck)
        );

        let login_err = format_boss_guard_error(
            "岗位详情页",
            BossGuardKind::LoginExpired,
            "https://login.zhipin.com/",
        );
        let verify_err = format_boss_guard_error(
            "沟通页",
            BossGuardKind::SecurityCheck,
            "https://www.zhipin.com/web/common/security-check.html",
        );

        assert!(matches!(
            downcast_rpa_flow_error(&login_err),
            Some(RpaFlowError::AuthExpired(_))
        ));
        assert!(is_auth_expired_error(&login_err));
        assert_eq!(
            classify_reply_error(&login_err),
            ReplyErrorDisposition::PauseForAuth
        );

        // 安全验证即便文案包含“重新登录”，也必须路由到 RiskVerification/AbortFatalRisk 而非 AuthExpired
        assert!(matches!(
            downcast_rpa_flow_error(&verify_err),
            Some(RpaFlowError::RiskVerification(_))
        ));
        assert!(!is_auth_expired_error(&verify_err));
        assert!(is_fatal_risk_or_auth_error(&verify_err));
        assert_eq!(
            classify_reply_error(&verify_err),
            ReplyErrorDisposition::AbortFatalRisk
        );
    }

    #[test]
    fn shared_recruiter_active_evaluator_handles_liepin_online_phrases() {
        assert!(evaluate_recruiter_active_skip_reason(
            &Some("当前在线".to_string()),
            true,
            BossRecruiterActiveThreshold::Online
        )
        .is_none());
        assert!(evaluate_recruiter_active_skip_reason(
            &Some("2天前在线".to_string()),
            true,
            BossRecruiterActiveThreshold::Online
        )
        .is_some());
        assert!(evaluate_recruiter_active_skip_reason(
            &Some("2天前在线".to_string()),
            true,
            BossRecruiterActiveThreshold::ThreeDays
        )
        .is_none());
        assert!(evaluate_recruiter_active_skip_reason(
            &Some("10天前在线".to_string()),
            true,
            BossRecruiterActiveThreshold::ThisWeek
        )
        .is_some());
        assert!(evaluate_recruiter_active_skip_reason(
            &Some("1个月前在线".to_string()),
            true,
            BossRecruiterActiveThreshold::ThisWeek
        )
        .is_some());
        assert!(evaluate_recruiter_active_skip_reason(
            &Some("1个月前在线".to_string()),
            true,
            BossRecruiterActiveThreshold::ThisMonth
        )
        .is_none());
    }

    #[test]
    fn boss_pre_filter_classifies_outsourcing_separately_from_company_and_keyword() {
        assert_eq!(
            classify_pre_filter_skip("命中外包/派遣特征“软通动力”"),
            SkipReason::PreFilteredOutsourcing
        );
        assert_eq!(
            classify_pre_filter_skip("命中外包/派遣特征“某外包公司”"),
            SkipReason::PreFilteredOutsourcing
        );
        assert_eq!(
            classify_pre_filter_skip("公司名称命中排除关键词“外包”"),
            SkipReason::PreFilteredCompany
        );
        assert_eq!(
            classify_pre_filter_skip("岗位标题命中排除关键词“外包”"),
            SkipReason::PreFilteredKeyword
        );
        assert_eq!(
            classify_pre_filter_skip("岗位薪资（10-15K）最高未达期望月薪 20K"),
            SkipReason::PreFilteredSalary
        );
        let mut stats = RoundStats::default();
        stats.record_skip(SkipReason::PreFilteredOutsourcing);
        assert_eq!(stats.skipped_rule, 1);
    }
}
