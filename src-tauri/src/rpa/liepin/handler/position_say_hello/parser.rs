//! 猎聘岗位打招呼的纯规则、URL/筛选映射、卡片解析、弹窗分类与统计模型。

use std::{collections::HashMap, time::Instant};

use chrono::Local;
use serde::Deserialize;
use serde_json::Value;
use urlencoding::encode;

use crate::{
    config::{AppRuntimeConfig, JobFilterConfig},
    dao::{company_history_dao, job_detail_dao, model::JobDetail},
    llm::JobSemanticMatch,
    logger,
    rpa::{
        common::{record_decision_audit, AuditJobRef, RpaJob},
        error::RpaFlowError,
        liepin::LIEPIN_SITE_URL,
        run_flow::current_job_task_id,
        schedule::{BudgetVerdict, RoundBudget},
    },
    utils::salary::decode_salary,
};

pub(super) fn build_search_pairs(job_filter_config: &JobFilterConfig) -> Vec<(String, Option<i64>)> {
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
            pairs.push((query.clone(), city));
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

pub(super) fn report_liepin_security_challenge() -> anyhow::Error {
    const MESSAGE: &str =
        "猎聘出现安全验证，已停止本轮并保留验证页面；完成验证后请手动恢复任务";
    let _ = logger::warning(MESSAGE);
    crate::notification::notify_current(
        crate::notification::NotificationEvent::RiskAlert,
        "猎聘触发安全验证",
        MESSAGE,
    );
    RpaFlowError::risk_verification(MESSAGE)
}

pub(super) fn report_liepin_auth_expired(detail: &str) -> anyhow::Error {
    let message = format!(
        "猎聘登录态已失效（{detail}），已停止本轮并保留页面；请重新登录后手动恢复任务"
    );
    let _ = logger::warning(&message);
    RpaFlowError::auth_expired(message)
}

pub(super) fn is_liepin_login_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("/simple-login")
        || lower.contains("/passport")
        || lower.contains("/account/login")
}

pub(super) fn is_liepin_headhunter_job(
    detail_url: &str,
    title: &str,
    company_name: &str,
    card_text: &str,
) -> bool {
    let url_is_headhunter = tauri::Url::parse(detail_url)
        .ok()
        .is_some_and(|parsed| parsed.path().starts_with("/a/") || parsed.path().contains("/a/"))
        || detail_url.trim().starts_with("/a/");
    if url_is_headhunter {
        return true;
    }
    if company_name.contains("猎头") {
        return true;
    }
    // Check card metadata outside the job title so direct employer titles like
    // "猎头系统开发工程师" on `/job/` URLs are not misclassified.
    let trimmed_title = title.trim();
    let card_without_title = if !trimmed_title.is_empty() {
        card_text
            .strip_prefix(trimmed_title)
            .unwrap_or(card_text)
    } else {
        card_text
    };
    card_without_title.contains("猎头")
}

/// 把预算判定翻译成本轮的结束语。预算还够时返回 None。
pub(super) fn budget_stop_reason(
    budget: &RoundBudget,
    round_greeted: u32,
    round_started: Instant,
    consecutive_greet_failures: u32,
) -> Option<(BudgetVerdict, &'static str)> {
    let verdict = budget.check(
        round_greeted,
        round_started.elapsed(),
        consecutive_greet_failures,
    );
    match verdict {
        BudgetVerdict::Continue => None,
        BudgetVerdict::GreetLimit => Some((
            verdict,
            "猎聘本轮打招呼条数已达设定上限，提前结束本轮；周期投递会在下一轮继续",
        )),
        BudgetVerdict::TimeLimit => Some((
            verdict,
            "猎聘本轮运行时长已达设定上限，提前结束本轮；周期投递会在下一轮继续",
        )),
        BudgetVerdict::FailureLimit => Some((
            verdict,
            "猎聘连续多次打招呼失败，可能已达平台每日沟通上限或触发了安全验证，本轮提前结束",
        )),
    }
}

/// 本页岗位处理统计。跳过类逐条打日志会把有效信息淹掉，改为汇总一条。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RoundStats {
    pub(super) scanned: u32,
    /// 本地库已有记录，之前沟通过
    pub(super) skipped_processed: u32,
    pub(super) skipped_seen_this_round: u32,
    /// 招聘者活跃度过低或无法识别
    pub(super) skipped_inactive: u32,
    /// 猎聘猎头岗位过滤跳过
    pub(super) skipped_headhunter: u32,
    /// 确定性规则未通过
    pub(super) skipped_rule: u32,
    /// AI 语义复核未通过或失败
    pub(super) skipped_ai: u32,
    pub(super) skipped_detail: u32,
    /// 被拟人化随机跳过（「只看不投」）
    pub(super) skipped_humanize: u32,
    /// 内容通过了复核，但发送前被闸门整轮拦下（例如模型判断不该投）
    pub(super) skipped_hold: u32,
    pub(super) greeted: u32,
    pub(super) greet_failed: u32,
}

impl RoundStats {
    pub(super) fn summary(&self) -> String {
        format!(
            "猎聘本页 {} 条岗位：打招呼成功 {} 条，失败 {} 条；已沟通跳过 {} 条，本轮已检查跳过 {} 条，活跃度跳过 {} 条，猎头岗位跳过 {} 条，规则过滤跳过 {} 条，AI 复核跳过 {} 条，职责读取失败跳过 {} 条，拟人化跳过 {} 条，发送闸门拦下 {} 条",
            self.scanned,
            self.greeted,
            self.greet_failed,
            self.skipped_processed,
            self.skipped_seen_this_round,
            self.skipped_inactive,
            self.skipped_headhunter,
            self.skipped_rule,
            self.skipped_ai,
            self.skipped_detail,
            self.skipped_humanize,
            self.skipped_hold
        )
    }
}

#[cfg(test)]
fn build_job_search_url(config: &AppRuntimeConfig) -> String {
    build_job_search_url_for(
        config,
        config.job_filter_config.query.as_deref().unwrap_or_default(),
        config.job_filter_config.city,
    )
}

pub(super) fn build_job_search_url_for(
    config: &AppRuntimeConfig,
    query: &str,
    city: Option<i64>,
) -> String {
    let query = query.trim();

    let liepin_filter = resolve_liepin_filter_for(config, city);
    let mut params = vec!["inputFrom=".to_string()];

    if !query.is_empty() {
        params.push(format!("key={}", encode(query)));
    }
    push_optional_param(&mut params, "dq", liepin_filter.dq.as_deref());
    push_optional_param(
        &mut params,
        "salaryCode",
        liepin_filter.salary_code.as_deref(),
    );
    push_optional_param(&mut params, "pubTime", liepin_filter.pub_time.as_deref());
    push_optional_param(
        &mut params,
        "workYearCode",
        liepin_filter.work_year_code.as_deref(),
    );
    push_vec_param(&mut params, "compTag", &liepin_filter.comp_tag);

    if !params
        .iter()
        .any(|param| param.starts_with("workYearCode="))
    {
        params.push("workYearCode=0".to_string());
    }

    format!("{}/zhaopin/?{}", LIEPIN_SITE_URL, params.join("&"))
}

#[derive(Debug, Clone, Default)]
pub(super) struct ResolvedLiepinFilter {
    pub(super) dq: Option<String>,
    pub(super) salary_code: Option<String>,
    pub(super) pub_time: Option<String>,
    pub(super) work_year_code: Option<String>,
    pub(super) comp_tag: Vec<String>,
}

pub(super) fn resolve_liepin_filter_for(
    config: &AppRuntimeConfig,
    city: Option<i64>,
) -> ResolvedLiepinFilter {
    let common = &config.job_filter_config;
    let override_filter = &config.platform_filter_config.liepin;

    ResolvedLiepinFilter {
        dq: city
            .and_then(map_common_city_to_liepin_dq)
            .or_else(|| override_filter.dq.clone()),
        salary_code: override_filter
            .salary_code
            .clone()
            .or_else(|| map_common_salary_to_liepin_salary_code(common.salary)),
        pub_time: override_filter.pub_time.clone(),
        work_year_code: override_filter
            .work_year_code
            .clone()
            .or_else(|| map_common_experience_to_liepin_work_year_code(&common.experience)),
        comp_tag: override_filter.comp_tag.clone(),
    }
}

fn map_common_city_to_liepin_dq(city: i64) -> Option<String> {
    let code = match city {
        101010000 | 101010100 => "010",
        101020000 | 101020100 => "020",
        101030000 | 101030100 => "030",
        101040000 | 101040100 => "040",
        101280100 => "050020",
        101280600 => "050090",
        101190400 => "060080",
        101190100 => "060020",
        101210100 => "070020",
        101070200 => "210040",
        101270100 => "280020",
        101200100 => "170020",
        101110100 => "270020",
        _ => return None,
    };
    Some(code.to_string())
}

fn map_common_salary_to_liepin_salary_code(salary: i64) -> Option<String> {
    let code = match salary {
        402..=404 => "1",
        405 => "3",
        406 => "5",
        407 => "7",
        _ => return None,
    };
    Some(code.to_string())
}

fn map_common_experience_to_liepin_work_year_code(experience: &[i64]) -> Option<String> {
    let selected = experience
        .iter()
        .copied()
        .find(|code| *code != 0 && *code != 101)?;
    let code = match selected {
        102 => "1",
        108 => "2",
        103 => "0$1",
        104 => "1$3",
        105 => "3$5",
        106 => "5$10",
        107 => "10$999",
        _ => return None,
    };
    Some(code.to_string())
}

fn push_optional_param(params: &mut Vec<String>, key: &str, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        params.push(format!("{}={}", key, encode(value)));
    }
}

fn push_vec_param(params: &mut Vec<String>, key: &str, values: &[String]) {
    if values.is_empty() {
        return;
    }
    let value = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if !value.is_empty() {
        params.push(format!("{}={}", key, encode(&value)));
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LiepinJobCandidate {
    pub(super) link_text: String,
    pub(super) card_text: String,
    pub(super) href: String,
}

pub(super) fn job_card_selectors() -> &'static [&'static str] {
    &[
        "[data-tlg-elem-id='c_pc_search_job_listcard']",
        "div.job-card-pc-container",
        "div[class*='job-card-pc-container']",
    ]
}

pub(super) fn candidate_to_rpa_job(candidate: LiepinJobCandidate) -> Option<RpaJob> {
    let detail_url = normalize_url(&candidate.href);
    let platform_job_id = extract_job_id(&detail_url)?;
    let title = parse_title_from_link_text(&candidate.link_text);
    if title.is_empty() {
        return None;
    }

    Some(RpaJob {
        platform: crate::rpa::run_flow::PlatformKind::Liepin,
        platform_job_id,
        title,
        company_name: parse_company_from_card_text(&candidate.card_text, &candidate.link_text)
            .unwrap_or_else(|| "未知公司".to_string()),
        detail: candidate.card_text.clone(),
        salary: decode_salary(&parse_salary_from_link_text(&candidate.link_text)),
        location: parse_location_from_link_text(&candidate.link_text),
        recruiter_active_time: parse_recruiter_active_time_from_card_text(&candidate.card_text),
        detail_url,
    })
}

fn parse_recruiter_active_time_from_card_text(card_text: &str) -> Option<String> {
    card_text
        .split_whitespace()
        .rev()
        .find(|value| value.contains("在线") || value.contains("活跃"))
        .map(str::to_string)
}

fn parse_title_from_link_text(link_text: &str) -> String {
    link_text
        .split('【')
        .next()
        .unwrap_or(link_text)
        .trim()
        .to_string()
}

fn parse_location_from_link_text(link_text: &str) -> Option<String> {
    let start = link_text.find('【')? + '【'.len_utf8();
    let end = link_text[start..].find('】')? + start;
    non_empty(link_text[start..end].trim().to_string())
}

fn looks_like_salary_token(token: &str) -> bool {
    let decoded = decode_salary(token);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("面议") {
        return true;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if !chars[0].is_ascii_digit() {
        return false;
    }
    for (idx, ch) in chars.iter().enumerate() {
        if idx == 0 {
            continue;
        }
        let is_unit = matches!(ch, 'k' | 'K' | '千' | '万' | 'w' | 'W' | '元');
        if !is_unit || !chars[idx - 1].is_ascii_digit() {
            continue;
        }
        let next = chars.get(idx + 1).copied();
        let valid_after = match ch {
            'k' | 'K' | 'w' | 'W' => next.is_none_or(|c| {
                matches!(c, '-' | '~' | '～' | '—' | '–' | '·' | '•' | '/' | '薪')
                    || !c.is_ascii_alphanumeric()
            }),
            _ => true,
        };
        if valid_after {
            return true;
        }
    }
    false
}

fn parse_salary_from_link_text(link_text: &str) -> String {
    let after_location = link_text
        .split_once('】')
        .map(|(_, rest)| rest)
        .unwrap_or(link_text);
    after_location
        .split_whitespace()
        .find(|token| looks_like_salary_token(token))
        .or_else(|| {
            link_text
                .split_whitespace()
                .find(|token| looks_like_salary_token(token))
        })
        .unwrap_or_default()
        .to_string()
}

fn parse_company_from_card_text(card_text: &str, link_text: &str) -> Option<String> {
    let remaining = card_text
        .strip_prefix(link_text)
        .unwrap_or(card_text)
        .trim();
    remaining
        .split_whitespace()
        .find(|value| {
            !value.contains('·')
                && !value.ends_with("在线")
                && !value.ends_with("广告")
                && !value.chars().all(|c| c.is_ascii_digit())
        })
        .map(str::to_string)
}

/// 区分岗位未读到职责、规则过滤拒绝、明确语义拒绝、瞬时语义复核失败与发送闸门拦截，
/// 避免把瞬时 LLM 失败永久记进已处理黑名单或统计为已沟通。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum GreetOutcome {
    Held,
    DetailMissing,
    RuleRejected(String),
    SemanticRejected,
    SemanticFailed,
    Greeted,
}

impl GreetOutcome {
    #[cfg(test)]
    pub(super) fn should_record_as_rejected(&self) -> bool {
        matches!(self, Self::RuleRejected(_) | Self::SemanticRejected)
    }
}

pub(super) fn greet_failure_message(
    title: &str,
    company_name: &str,
    error: &anyhow::Error,
) -> String {
    format!(
        "猎聘岗位打招呼失败：{} - {}，错误：{}。跳过该岗位，继续处理下一个",
        title, company_name, error
    )
}

pub(super) fn format_seen_requests(seen: &[String]) -> String {
    if seen.is_empty() {
        return "，期间页面没有发出任何 POST 请求".to_string();
    }
    format!("，期间的 POST 请求：{}", seen.join("；"))
}

pub(super) fn unwrap_runtime_value(value: Value) -> Result<Value, anyhow::Error> {
    if value.get("subtype").and_then(Value::as_str) == Some("error") {
        let class_name = value
            .get("className")
            .and_then(Value::as_str)
            .unwrap_or("JavaScriptError");
        let description = value
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("页面脚本未返回详情");
        return Err(anyhow::anyhow!(
            "猎聘页面脚本异常：{class_name}: {description}"
        ));
    }
    Ok(value.get("value").cloned().unwrap_or(value))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiepinBlockedModalKind {
    AuthExpired,
    SecurityVerification,
}

pub(super) fn classify_liepin_blocked_modal(reason: &str) -> Option<LiepinBlockedModalKind> {
    let modal_text = reason.strip_prefix("blocked-modal:")?.trim();
    let lower = modal_text.to_ascii_lowercase();
    const VERIFY_PRIORITY_HINTS: &[&str] = &[
        "安全验证",
        "滑块",
        "滑动验证",
        "人机验证",
        "访问异常",
        "账号异常",
        "账号风险",
        "风险提示",
        "风控",
        "captcha",
    ];
    const AUTH_HINTS: &[&str] = &[
        "登录",
        "扫码",
        "手机号",
        "密码",
        "登录已失效",
        "重新登录",
        "账号登录",
    ];
    if VERIFY_PRIORITY_HINTS
        .iter()
        .any(|hint| modal_text.contains(hint) || lower.contains(hint))
    {
        return Some(LiepinBlockedModalKind::SecurityVerification);
    }
    if AUTH_HINTS.iter().any(|hint| modal_text.contains(hint)) {
        return Some(LiepinBlockedModalKind::AuthExpired);
    }
    Some(LiepinBlockedModalKind::SecurityVerification)
}

pub(super) fn format_liepin_blocked_modal_error(
    kind: LiepinBlockedModalKind,
    reason: &str,
) -> anyhow::Error {
    let snippet: String = reason
        .strip_prefix("blocked-modal:")
        .unwrap_or(reason)
        .trim()
        .chars()
        .take(160)
        .collect();
    match kind {
        LiepinBlockedModalKind::AuthExpired => RpaFlowError::auth_expired(format!(
            "猎聘登录态已失效，发送消息被登录弹窗拦截（{snippet}），已保留页面等待重新登录"
        )),
        LiepinBlockedModalKind::SecurityVerification => RpaFlowError::risk_verification(format!(
            "猎聘安全验证弹窗拦截（{snippet}），已保留页面；请完成验证或重新登录后手动恢复任务"
        )),
    }
}

pub(crate) fn is_liepin_daily_cap_text(text: &str) -> bool {
    const CAP_PHRASES: &[&str] = &[
        "今日沟通人数已达上限",
        "今日沟通次数已达上限",
        "今日沟通已达上限",
        "今日沟通数已达上限",
        "沟通次数已达上限",
        "今日打招呼已达上限",
        "今日打招呼次数已达上限",
        "打招呼已达上限",
        "打招呼次数已达上限",
        "次数已用完",
    ];
    let normalized: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if CAP_PHRASES.iter().any(|phrase| normalized.contains(phrase)) {
        return true;
    }
    (normalized.contains("今日沟通") && normalized.contains("上限"))
        || (normalized.contains("今日打招呼") && normalized.contains("上限"))
        || (normalized.contains("打招呼") && normalized.contains("上限"))
}

pub(super) fn greet_mode_label(config: &AppRuntimeConfig) -> String {
    if config.greet_config.llm_resource_ready() && config.llm_active() {
        "llm".to_string()
    } else {
        "static".to_string()
    }
}

/// 按当前任务上下文拼出岗位记录。
pub(super) fn build_job_detail(
    job: &RpaJob,
    config: &AppRuntimeConfig,
    resume_sent: bool,
    active_query: Option<&str>,
    pre_match: Option<&JobSemanticMatch>,
    greet_variant: Option<&str>,
) -> JobDetail {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let active = config.active_job_profile.as_ref();
    let search_query = active_query
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_string)
        .or_else(|| {
            config
                .job_filter_config
                .query
                .as_deref()
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .map(str::to_string)
        });
    let greet_variant = greet_variant
        .map(str::trim)
        .filter(|variant| !variant.is_empty())
        .map(str::to_string);
    JobDetail {
        source_kind: None,
        resume_delivery_pending: false,
        source_url: Some(job.detail_url.clone()),
        id: format!("liepin:{}", job.platform_job_id),
        platform: "liepin".to_string(),
        source_task_id: current_job_task_id(),
        profile_id: active.map(|profile| profile.id.clone()),
        profile_name: active.map(|profile| profile.name.clone()),
        profile_snapshot_id: active.map(|profile| profile.snapshot_id.clone()),
        title: job.title.clone(),
        company_name: job.company_name.clone(),
        detail: job.detail.clone(),
        salary: job.salary.clone(),
        location: job.location.clone(),
        is_reply: false,
        is_send_resume: resume_sent,
        recruiter_active_time: job.recruiter_active_time.clone(),
        pre_match_score: pre_match.map(|m| m.score),
        pre_match_reason: pre_match.map(|m| m.reason.clone()),
        created_at: now.clone(),
        resume_sent_at: resume_sent.then(|| now.clone()),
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
    }
}

pub(super) fn save_job_detail(
    job: &RpaJob,
    config: &AppRuntimeConfig,
    resume_sent: bool,
    active_query: Option<&str>,
    pre_match: Option<&JobSemanticMatch>,
    greet_variant: Option<&str>,
) -> JobDetail {
    let job_detail = build_job_detail(
        job,
        config,
        resume_sent,
        active_query,
        pre_match,
        greet_variant,
    );

    if let Err(e) = job_detail_dao::create(job_detail.clone()) {
        let _ = logger::warning(format!("保存猎聘岗位数据失败: {}", e));
    }
    let _ = company_history_dao::record_greet(
        &job_detail.id,
        "liepin",
        &job_detail.company_name,
        &job_detail.title,
        chrono::Utc::now().timestamp_millis(),
    );
    record_decision_audit(
        AuditJobRef::from_rpa_job(
            job,
            &job_detail.id,
            config.active_job_profile.as_ref().map(|p| p.id.as_str()),
        ),
        "greeted",
        "greeted",
        pre_match
            .map(|m| m.reason.clone())
            .unwrap_or_else(|| "猎聘初次沟通成功".to_string()),
        None,
        pre_match.map(|m| m.score),
    );
    job_detail
}

pub(super) fn entry_sends_resume(selector: &str) -> bool {
    selector.contains("apply") && !selector.contains("apply-ats")
}

pub(super) fn resume_delivery_label_confirmed(label: &str) -> bool {
    matches!(label.trim(), "已投递" | "已投递简历" | "已申请")
}

fn normalize_url(href: &str) -> String {
    if href.starts_with("http") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{}", href)
    } else if href.starts_with('/') {
        format!("{}{}", LIEPIN_SITE_URL, href)
    } else {
        format!("{}/{}", LIEPIN_SITE_URL, href)
    }
}

fn extract_job_id(url: &str) -> Option<String> {
    url.split(['/', '?', '&'])
        .find(|part| part.chars().any(|c| c.is_ascii_digit()) && part.len() >= 6)
        .map(str::to_string)
}

fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{default_app_config, ReplayResourceType},
        rpa::{
            error::downcast_rpa_flow_error,
            run_flow::{
                classify_reply_error, is_auth_expired_error, is_fatal_risk_or_auth_error,
                ReplyErrorDisposition,
            },
        },
    };

    #[test]
    fn build_job_search_url_uses_liepin_search_results_page() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("java".to_string());

        let url = build_job_search_url(&config);

        assert!(url.starts_with("https://www.liepin.com/zhaopin/?"));
        assert!(url.contains("key=java"));
        assert!(url.contains("workYearCode=0"));
        assert!(!url.contains("/zhaogongzuo/"));
    }

    #[test]
    fn build_job_search_url_includes_liepin_platform_filters() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("大模型应用".to_string());
        config.platform_filter_config.liepin.dq = Some("020".to_string());
        config.platform_filter_config.liepin.salary_code = Some("4".to_string());
        config.platform_filter_config.liepin.pub_time = Some("7".to_string());
        config.platform_filter_config.liepin.work_year_code = Some("3$5".to_string());
        config.platform_filter_config.liepin.comp_tag =
            vec!["qua_0001".to_string(), "qua_0008".to_string()];

        let url = build_job_search_url(&config);

        assert!(url.contains("key=%E5%A4%A7%E6%A8%A1%E5%9E%8B%E5%BA%94%E7%94%A8"));
        assert!(url.contains("dq=020"));
        assert!(url.contains("salaryCode=4"));
        assert!(url.contains("pubTime=7"));
        assert!(url.contains("workYearCode=3%245"));
        assert!(url.contains("compTag=qua_0001%2Cqua_0008"));
    }

    #[test]
    fn build_job_search_url_maps_common_filter_to_liepin_params() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("大模型应用".to_string());
        config.job_filter_config.city = Some(101020100);
        config.job_filter_config.salary = 406;
        config.job_filter_config.experience = vec![105];

        let url = build_job_search_url(&config);

        assert!(url.contains("key=%E5%A4%A7%E6%A8%A1%E5%9E%8B%E5%BA%94%E7%94%A8"));
        assert!(url.contains("dq=020"));
        assert!(url.contains("salaryCode=5"));
        assert!(url.contains("workYearCode=3%245"));
    }

    #[test]
    fn common_city_overrides_hidden_liepin_dq_when_present() {
        let mut config = default_app_config();
        config.job_filter_config.city = Some(101200100);
        config.job_filter_config.salary = 406;
        config.job_filter_config.experience = vec![105];
        config.platform_filter_config.liepin.dq = Some("020".to_string());
        config.platform_filter_config.liepin.salary_code = Some("4".to_string());
        config.platform_filter_config.liepin.work_year_code = Some("1$3".to_string());

        let url = build_job_search_url(&config);

        assert!(url.contains("dq=170020"));
        assert!(url.contains("salaryCode=4"));
        assert!(url.contains("workYearCode=1%243"));
        assert!(!url.contains("dq=020"));
        assert!(!url.contains("salaryCode=5"));
        assert!(!url.contains("workYearCode=3%245"));
    }

    #[test]
    fn runtime_errors_keep_the_cdp_description() {
        let error = unwrap_runtime_value(serde_json::json!({
            "type": "object",
            "subtype": "error",
            "className": "SyntaxError",
            "description": "SyntaxError: Identifier already declared"
        }))
        .unwrap_err();

        assert!(error.to_string().contains("SyntaxError"));
        assert!(error.to_string().contains("already declared"));
    }

    #[test]
    fn only_apply_entries_are_resume_attempts() {
        assert!(entry_sends_resume("a[data-selector='apply-job']"));
        assert!(entry_sends_resume(".btn-apply"));
        assert!(!entry_sends_resume("a[data-selector='chat-chat']"));
        assert!(!entry_sends_resume("a.btn-chat"));
    }

    #[test]
    fn resume_delivery_requires_an_explicit_completed_status() {
        for label in ["投简历", "继续聊", "投递中", "投递失败", "", "未投递"] {
            assert!(!resume_delivery_label_confirmed(label), "{label}");
        }
        for label in ["已投递", "已投递简历", " 已申请 "] {
            assert!(resume_delivery_label_confirmed(label), "{label}");
        }
    }

    #[test]
    fn applied_job_records_resume_delivery_time() {
        let candidate = LiepinJobCandidate {
            link_text: "AI应用工程师 【 深圳 】 15-25k 应届 本科".to_string(),
            card_text: "AI应用工程师 【 深圳 】 15-25k 应届 本科 示例公司 2天前在线".to_string(),
            href: "https://www.liepin.com/lptjob/12345678".to_string(),
        };
        let job = candidate_to_rpa_job(candidate).unwrap();
        let pre_match = JobSemanticMatch {
            matched: true,
            score: 85,
            reason: "Agent 经验匹配".to_string(),
        };

        let detail = build_job_detail(
            &job,
            &default_app_config(),
            true,
            Some("AI应用工程师"),
            Some(&pre_match),
            Some("技术深度"),
        );

        assert!(detail.is_send_resume);
        assert!(detail.resume_sent_at.is_some());
        assert_eq!(detail.search_query.as_deref(), Some("AI应用工程师"));
        assert_eq!(detail.greet_mode.as_deref(), Some("static"));
        assert_eq!(detail.greet_variant.as_deref(), Some("技术深度"));
        assert_eq!(detail.recruiter_active_time.as_deref(), Some("2天前在线"));
        assert_eq!(detail.pre_match_score, Some(85));
        assert_eq!(detail.pre_match_reason.as_deref(), Some("Agent 经验匹配"));

        let no_variant = build_job_detail(&job, &default_app_config(), false, None, None, None);
        assert!(no_variant.greet_variant.is_none());

        let mut llm_cfg = default_app_config();
        llm_cfg.llm_config = Some(crate::config::LlmConfig {
            provider: crate::config::LlmProviderPreset::DeepSeek,
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-chat".to_string(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        llm_cfg.greet_config.enable_llm = true;
        llm_cfg.greet_config.reply_prompt = Some("请生成开场白".to_string());
        llm_cfg.greet_config.default_template = vec![crate::config::GreetResource {
            enabled: false,
            resource_type: ReplayResourceType::LLM,
            content: String::new(),
        }];
        assert_eq!(greet_mode_label(&llm_cfg), "static");

        llm_cfg.greet_config.default_template[0].enabled = true;
        assert_eq!(greet_mode_label(&llm_cfg), "llm");
    }

    #[test]
    fn job_card_selectors_exclude_hot_job_category_items() {
        let selectors = job_card_selectors();

        assert!(selectors
            .iter()
            .any(|selector| selector.contains("c_pc_search_job_listcard")));
        assert!(!selectors.contains(&"div[class*='job-card']"));
        assert!(!selectors.contains(&"li[class*='job']"));
    }

    #[test]
    fn parses_liepin_card_text_into_job_fields() {
        let candidate = LiepinJobCandidate {
            link_text:
                "大模型应用工程师(J11355) 【 上海-浦东新区 】 15-30k·13薪 2年以上 统招本科"
                    .to_string(),
            card_text:
                "大模型应用工程师(J11355) 【 上海-浦东新区 】 15-30k·13薪 2年以上 统招本科 皓元医药 制药2000-5000人 张女士·HRBP经理 2天前在线"
                    .to_string(),
            href: "https://www.liepin.com/job/1979771045.shtml".to_string(),
        };

        let job = candidate_to_rpa_job(candidate).unwrap();

        assert_eq!(job.title, "大模型应用工程师(J11355)");
        assert_eq!(job.location, Some("上海-浦东新区".to_string()));
        assert_eq!(job.salary, "15-30k·13薪");
        assert_eq!(job.company_name, "皓元医药");
        assert_eq!(job.platform_job_id, "1979771045.shtml");
    }

    #[test]
    fn round_summary_replaces_per_job_skip_logs_with_one_line() {
        let stats = RoundStats {
            scanned: 42,
            skipped_processed: 28,
            skipped_seen_this_round: 3,
            skipped_inactive: 2,
            skipped_headhunter: 1,
            skipped_rule: 8,
            skipped_ai: 3,
            skipped_detail: 2,
            skipped_humanize: 2,
            skipped_hold: 4,
            greeted: 2,
            greet_failed: 1,
        };

        let summary = stats.summary();

        assert!(summary.contains("42 条岗位"));
        assert!(summary.contains("成功 2 条"));
        assert!(summary.contains("失败 1 条"));
        assert!(summary.contains("已沟通跳过 28 条"));
        assert!(summary.contains("本轮已检查跳过 3 条"));
        assert!(summary.contains("活跃度跳过 2 条"));
        assert!(summary.contains("猎头岗位跳过 1 条"));
        assert!(summary.contains("规则过滤跳过 8 条"));
        assert!(summary.contains("AI 复核跳过 3 条"));
        assert!(summary.contains("职责读取失败跳过 2 条"));
        assert!(summary.contains("拟人化跳过 2 条"));
        assert!(summary.contains("发送闸门拦下 4 条"));
    }

    #[test]
    fn formats_greet_failure_message_with_job_context_and_continue_hint() {
        let error = anyhow::anyhow!("发送失败");

        let message = greet_failure_message("大模型应用工程师", "皓元医药", &error);

        assert!(message.contains("大模型应用工程师"));
        assert!(message.contains("皓元医药"));
        assert!(message.contains("发送失败"));
        assert!(message.contains("跳过该岗位，继续处理下一个"));
    }

    #[test]
    fn parse_salary_from_link_text_ignores_tech_keywords_and_preserves_negotiable_and_daily() {
        assert_eq!(
            parse_salary_from_link_text("K8s 运维工程师 【 上海 】 20-35k·14薪 3年以上"),
            "20-35k·14薪"
        );
        assert_eq!(
            parse_salary_from_link_text("Kafka / Spark / Kotlin / Fullstack 开发 【 北京 】 薪资面议 5年以上"),
            "薪资面议"
        );
        assert_eq!(
            parse_salary_from_link_text("K8s 实习生 【 深圳 】 200元/天 在校生"),
            "200元/天"
        );
        assert_eq!(
            parse_salary_from_link_text("K8s Kafka Spark Kotlin Fullstack 工程师 【 杭州 】 3年以上 本科"),
            ""
        );
        assert_eq!(
            parse_salary_from_link_text("Spark 架构师 【 上海 】 1.5-2.5万/月"),
            "1.5-2.5万/月"
        );
    }

    #[test]
    fn liepin_daily_cap_text_matches_cap_phrases_and_ignores_ordinary_errors() {
        for text in [
            "今日沟通人数已达上限",
            "您的沟通次数已达上限，请明天再来",
            "今日打招呼已达上限",
            "打招呼次数已达上限",
            "今日免费沟通次数已用完",
        ] {
            assert!(
                is_liepin_daily_cap_text(text),
                "expected daily cap match for: {text}"
            );
        }
        for normal in [
            "send-button-missing",
            "chat-composer-timeout",
            "priority-modal-close-timeout",
            "blocked-modal:安全验证",
            "",
        ] {
            assert!(
                !is_liepin_daily_cap_text(normal),
                "unexpected daily cap match for: {normal}"
            );
        }
    }

    #[test]
    fn liepin_search_pairs_rotate_round_robin_and_build_pair_urls() {
        let mut config = default_app_config();
        config.job_filter_config.query = Some("大模型应用, Rust".to_string());
        config.job_filter_config.cities = vec![101020100, 101280600];
        let pairs = build_search_pairs(&config.job_filter_config);
        assert_eq!(
            pairs,
            vec![
                ("大模型应用".to_string(), Some(101020100)),
                ("大模型应用".to_string(), Some(101280600)),
                ("Rust".to_string(), Some(101020100)),
                ("Rust".to_string(), Some(101280600)),
            ]
        );

        let mut cursors = HashMap::new();
        assert_eq!(next_rotation_start(&mut cursors, "lp-task", 3), 0);
        assert_eq!(next_rotation_start(&mut cursors, "lp-task", 3), 1);
        assert_eq!(next_rotation_start(&mut cursors, "lp-task", 3), 2);
        assert_eq!(next_rotation_start(&mut cursors, "lp-task", 3), 0);

        let url = build_job_search_url_for(&config, "Rust 开发", Some(101280600));
        assert!(url.contains("key=Rust"));
        assert!(url.contains("dq=050090"));
    }

    #[test]
    fn liepin_blocked_modal_routes_auth_and_security_verification_distinctly() {
        assert_eq!(
            classify_liepin_blocked_modal("blocked-modal:请使用猎聘App扫码登录"),
            Some(LiepinBlockedModalKind::AuthExpired)
        );
        assert_eq!(
            classify_liepin_blocked_modal("blocked-modal:手机号验证码登录"),
            Some(LiepinBlockedModalKind::AuthExpired)
        );
        assert_eq!(
            classify_liepin_blocked_modal("blocked-modal:安全验证 请拖动滑块完成验证"),
            Some(LiepinBlockedModalKind::SecurityVerification)
        );
        assert_eq!(
            classify_liepin_blocked_modal("blocked-modal:账号存在异常风险，请完成验证"),
            Some(LiepinBlockedModalKind::SecurityVerification)
        );
        assert_eq!(classify_liepin_blocked_modal("send-button-missing"), None);

        let auth_err = format_liepin_blocked_modal_error(
            LiepinBlockedModalKind::AuthExpired,
            "blocked-modal:请扫码登录",
        );
        let verify_err = format_liepin_blocked_modal_error(
            LiepinBlockedModalKind::SecurityVerification,
            "blocked-modal:安全验证",
        );

        assert!(matches!(
            downcast_rpa_flow_error(&auth_err),
            Some(RpaFlowError::AuthExpired(_))
        ));
        assert!(is_auth_expired_error(&auth_err));
        assert_eq!(
            classify_reply_error(&auth_err),
            ReplyErrorDisposition::PauseForAuth
        );

        // 安全验证即便文案包含“重新登录”，也必须精准路由到 RiskVerification/AbortFatalRisk 而非登录过期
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
    fn liepin_headhunter_detection_matches_a_urls_and_card_markers_without_title_false_positives() {
        assert!(is_liepin_headhunter_job(
            "https://www.liepin.com/a/54321098.shtml",
            "Rust 后端架构师",
            "某知名互联网公司",
            "Rust 后端架构师 【 上海 】 40-60k 某知名互联网公司 张女士·顾问 2天前在线",
        ));
        assert!(is_liepin_headhunter_job(
            "https://www.liepin.com/job/1979771045.shtml",
            "Rust 后端架构师",
            "某科技公司",
            "Rust 后端架构师 【 上海 】 40-60k 某科技公司 张女士·资深猎头顾问 刚刚在线",
        ));
        assert!(!is_liepin_headhunter_job(
            "https://www.liepin.com/job/1979771045.shtml",
            "大模型应用工程师",
            "皓元医药",
            "大模型应用工程师 【 上海-浦东新区 】 15-30k 皓元医药 张女士·HRBP经理 2天前在线",
        ));
        assert!(!is_liepin_headhunter_job(
            "https://www.liepin.com/job/1979771045.shtml",
            "猎头业务系统后端工程师",
            "星辰科技",
            "猎头业务系统后端工程师 【 北京 】 25-40k 星辰科技 李先生·技术总监 当前在线",
        ));
    }
}
