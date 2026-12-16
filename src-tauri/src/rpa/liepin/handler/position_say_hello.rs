use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{
    auto_analysis, browser,
    config::{
        AnalysisTrigger, AppRuntimeConfig, JobFilterConfig, ReplayResourceType, ReplyResource,
    },
    dao::{
        company_history_dao::{self, CompanyGuardBlock},
        job_detail_dao,
        model::JobDetail,
    },
    llm::JobSemanticMatch,
    logger,
    rpa::{
        common::{record_decision_audit, upload_image_to_file_input, AuditJobRef, RpaJob},
        conversation::SendVerdict,
        greet::{
            apply_greet_variant, build_greet_resources, pick_greet_variant_for_runtime,
            resolve_sent_variant_name,
        },
        human_input,
        human_pace::GreetPacer,
        liepin::LIEPIN_SITE_URL,
        run_flow::{current_job_task_id, is_job_task_stop_requested, PLATFORM_DAILY_CAP_PREFIX},
        schedule::{BudgetVerdict, RoundBudget},
    },
    utils::salary::decode_salary,
    verify,
};
use chrono::Local;
use once_cell::sync::Lazy;
use rust_drission::{utils::sleep_random_ms, ChromiumPage, Page};
use serde::Deserialize;
use serde_json::Value;
use urlencoding::encode;

static LIEPIN_ROTATION_CURSOR: Lazy<Mutex<HashMap<String, usize>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn build_search_pairs(job_filter_config: &JobFilterConfig) -> Vec<(String, Option<i64>)> {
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

fn next_rotation_start(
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

fn take_liepin_rotation_start(config: &AppRuntimeConfig, count: usize) -> usize {
    if count <= 1 {
        return 0;
    }
    let cursor_key = current_job_task_id()
        .or_else(|| config.active_job_profile.as_ref().map(|p| p.id.clone()))
        .unwrap_or_else(|| "default".to_string());
    LIEPIN_ROTATION_CURSOR
        .lock()
        .map(|mut cursors| next_rotation_start(&mut cursors, &cursor_key, count))
        .unwrap_or(0)
}

pub async fn position_say_hello(
    config: &AppRuntimeConfig,
    budget: RoundBudget,
) -> Result<(), anyhow::Error> {
    let config = config.clone();
    browser::with_browser(|connection| {
        Box::pin(async move {
            position_say_hello_on_page(connection, connection.tab(), &config, budget).await
        })
    })
    .await
}

/// Run the Liepin job-hunting flow on the task-owned main tab.
pub async fn position_say_hello_on_page(
    connection: &ChromiumPage,
    page: &Page,
    config: &AppRuntimeConfig,
    budget: RoundBudget,
) -> Result<(), anyhow::Error> {
    let config = config.clone();
    let round_started = Instant::now();
    crate::task::reset_current_task_round_progress(budget.max_greets, "扫描岗位中");
    // 页级 RoundStats 每页都会重置，而预算按整轮算，所以另攒两个整轮计数
    let mut round_greeted = 0u32;
    let mut consecutive_greet_failures = 0u32;
    let mut consecutive_detail_failures = 0u32;
    let mut search_pairs = build_search_pairs(&config.job_filter_config);
    let rotation_start = take_liepin_rotation_start(&config, search_pairs.len());
    search_pairs.rotate_left(rotation_start);

    let mut processed_job_ids: HashSet<String> = job_detail_dao::list()
        .unwrap_or_default()
        .into_iter()
        .map(|j| j.id)
        .chain(crate::dao::processed_job_dao::ids().unwrap_or_default())
        .collect();
    logger::info(format!(
        "猎聘本地已存储 {} 条岗位记录",
        processed_job_ids.len()
    ))?;

    let mut seen_job_ids: HashSet<String> = HashSet::new();
    // 休息节奏从用户设的单轮上限派生。拟人化关着时它是个空壳，
    // 停顿仍是改造前那段固定间隔
    let mut pacer = GreetPacer::new(&config.humanize_config, budget.max_greets);

    for (pair_idx, (active_query, active_city)) in search_pairs.iter().enumerate() {
        if is_job_task_stop_requested() {
            logger::info("猎聘求职任务已结束")?;
            return Ok(());
        }
        if let Some((verdict, reason)) = budget_stop_reason(
            &budget,
            round_greeted,
            round_started,
            consecutive_greet_failures,
        ) {
            logger::info(reason)?;
            if verdict == BudgetVerdict::FailureLimit {
                crate::notification::notify_current(
                    crate::notification::NotificationEvent::RiskAlert,
                    "猎聘求职任务连续打招呼失败熔断",
                    reason,
                );
                return Err(anyhow::anyhow!("{reason}"));
            }
            return Ok(());
        }

        let search_url = build_job_search_url_for(&config, active_query, *active_city);
        if search_pairs.len() > 1 {
            let city_label = active_city
                .and_then(crate::utils::site::get_name_by_code)
                .unwrap_or_else(|| "不限".to_string());
            let query_label = if active_query.trim().is_empty() {
                "不限"
            } else {
                active_query.as_str()
            };
            logger::info(format!(
                "猎聘切换搜索条件（{}/{}）：关键词「{}」· 城市「{}」",
                pair_idx + 1,
                search_pairs.len(),
                query_label,
                city_label
            ))?;
        }
        logger::info(format!("正在打开猎聘职位搜索页: {}", search_url))?;
        browser::navigate_with_retry(page, &search_url, 2)?;
        sleep_random_ms(1200, 2000);
        if liepin_login_redirect_present(page) {
            let _ = browser::retain_task_tab(page);
            return Err(report_liepin_auth_expired("猎聘搜索页跳转至登录入口"));
        }
        if liepin_security_challenge_present(page)? {
            let _ = browser::retain_task_tab(page);
            return Err(report_liepin_security_challenge());
        }
        apply_liepin_filters_for(page, &config, *active_city)?;
        sleep_random_ms(1200, 1800);

        let mut consecutive_pages_without_new_jobs = 0u32;

        loop {
            if is_job_task_stop_requested() {
                logger::info("猎聘求职任务已结束")?;
                return Ok(());
            }
            if let Some((verdict, reason)) = budget_stop_reason(
                &budget,
                round_greeted,
                round_started,
                consecutive_greet_failures,
            ) {
                logger::info(reason)?;
                if verdict == BudgetVerdict::FailureLimit {
                    crate::notification::notify_current(
                        crate::notification::NotificationEvent::RiskAlert,
                        "猎聘求职任务连续打招呼失败熔断",
                        reason,
                    );
                    return Err(anyhow::anyhow!("{reason}"));
                }
                return Ok(());
            }
            if liepin_login_redirect_present(page) {
                let _ = browser::retain_task_tab(page);
                return Err(report_liepin_auth_expired("猎聘列表页跳转至登录入口"));
            }
            if liepin_security_challenge_present(page)? {
                let _ = browser::retain_task_tab(page);
                return Err(report_liepin_security_challenge());
            }

            let jobs = collect_jobs(page)?;
            if jobs.is_empty() {
                logger::info("猎聘暂无可处理岗位")?;
                break;
            }

            logger::info(format!("猎聘当前加载到{}条岗位", jobs.len()))?;
            let mut stats = RoundStats::default();
            let mut found_new_job = false;
            for job in jobs {
                if is_job_task_stop_requested() {
                    logger::info("猎聘求职任务已结束")?;
                    return Ok(());
                }
                if let Some((verdict, reason)) = budget_stop_reason(
                    &budget,
                    round_greeted,
                    round_started,
                    consecutive_greet_failures,
                ) {
                    logger::info(stats.summary())?;
                    logger::info(reason)?;
                    if verdict == BudgetVerdict::FailureLimit {
                        crate::notification::notify_current(
                            crate::notification::NotificationEvent::RiskAlert,
                            "猎聘求职任务连续打招呼失败熔断",
                            reason,
                        );
                        return Err(anyhow::anyhow!("{reason}"));
                    }
                    return Ok(());
                }

                stats.scanned += 1;
                crate::task::update_current_task_progress(|progress| {
                    progress.phase = "扫描岗位中".to_string();
                    progress.scanned += 1;
                });
                let db_id = format!("liepin:{}", job.platform_job_id);
                if processed_job_ids.contains(&db_id)
                    || processed_job_ids.contains(&job.platform_job_id)
                {
                    // 逐条打会把日志刷满，这里只计数，本页结束时汇总
                    stats.skipped_processed += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.skip_existing += 1;
                    });
                    continue;
                }
                if seen_job_ids.contains(&job.platform_job_id) {
                    stats.skipped_seen_this_round += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.skip_existing += 1;
                    });
                    continue;
                }
                seen_job_ids.insert(job.platform_job_id.clone());
                found_new_job = true;

                let profile_id = config.active_job_profile.as_ref().map(|p| p.id.as_str());
                if config.platform_filter_config.liepin.exclude_headhunter_jobs
                    && is_liepin_headhunter_job(
                        &job.detail_url,
                        &job.title,
                        &job.company_name,
                        &job.detail,
                    )
                {
                    stats.skipped_headhunter += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.skip_headhunter += 1;
                    });
                    logger::info(format!(
                        "猎聘检测到猎头岗位，已按配置跳过：{} - {}",
                        job.title, job.company_name
                    ))?;
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                        "skipped",
                        "headhunter",
                        "检测到猎头岗位，已按配置跳过",
                        Some("exclude_headhunter_jobs".to_string()),
                        None,
                    );
                    processed_job_ids.insert(db_id.clone());
                    let _ = crate::dao::processed_job_dao::record(&db_id);
                    continue;
                }
                if let Some(reason) = crate::rpa::boss::handler::evaluate_recruiter_active_skip_reason(
                    &job.recruiter_active_time,
                    config.platform_filter_config.liepin.active_filter_enabled,
                    config.platform_filter_config.liepin.active_threshold,
                ) {
                    stats.skipped_inactive += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.skip_inactive += 1;
                    });
                    logger::info(format!(
                        "猎聘招聘者活跃度不满足要求，跳过 {}：{}",
                        job.title, reason
                    ))?;
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                        "skipped",
                        "inactive",
                        reason,
                        None,
                        None,
                    );
                    processed_job_ids.insert(db_id.clone());
                    let _ = crate::dao::processed_job_dao::record(&db_id);
                    continue;
                }
                let pre_decision = verify::pre_filter_decision_with_global(
                    &job.title,
                    &job.company_name,
                    &job.salary,
                    &config.job_filter_config,
                    &config.global_company_blacklist,
                );
                if !pre_decision.matched {
                    stats.skipped_rule += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.record_filter_skip(&pre_decision.reason);
                    });
                    let (category, matched_rule) =
                        verify::classify_filter_reason(&pre_decision.reason);
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                        "skipped",
                        category,
                        pre_decision.reason,
                        matched_rule,
                        None,
                    );
                    processed_job_ids.insert(db_id.clone());
                    let _ = crate::dao::processed_job_dao::record(&db_id);
                    continue;
                }
                if let Some(block) = company_history_dao::check_company_guard(
                    &job.company_name,
                    &job.title,
                    "liepin",
                    &config.job_filter_config,
                    chrono::Utc::now().timestamp_millis(),
                ) {
                    let reason = block.reason(&job.company_name);
                    stats.skipped_rule += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.skip_company += 1;
                    });
                    logger::info(format!("猎聘跳过 {}：{}", job.title, reason))?;
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                        "skipped",
                        block.category(),
                        reason,
                        block.matched_rule(),
                        None,
                    );
                    processed_job_ids.insert(db_id.clone());
                    if matches!(block, CompanyGuardBlock::CrossPlatformDuplicate { .. }) {
                        let _ = crate::dao::processed_job_dao::record(&db_id);
                    }
                    continue;
                }
                if config.job_filter_config.max_greets_per_company > 0 {
                    let existing_company_greets =
                        job_detail_dao::count_by_company_normalized(&job.company_name).unwrap_or(0);
                    if let Some(reason) = verify::company_greet_limit_reason(
                        &job.company_name,
                        existing_company_greets,
                        config.job_filter_config.max_greets_per_company,
                    ) {
                        stats.skipped_rule += 1;
                        crate::task::update_current_task_progress(|progress| {
                            progress.skip_company += 1;
                        });
                        logger::info(format!("猎聘跳过 {}：{}", job.title, reason))?;
                        record_decision_audit(
                            AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                            "skipped",
                            "company_cap",
                            reason,
                            Some(format!(
                                "max_greets_per_company={}",
                                config.job_filter_config.max_greets_per_company
                            )),
                            None,
                        );
                        processed_job_ids.insert(db_id.clone());
                        let _ = crate::dao::processed_job_dao::record(&db_id);
                        continue;
                    }
                }
                // 「每个符合条件的岗位都投」是人做不到的事。放在语义复核之前，
                // 跳过的岗位不烧模型额度
                if pacer.should_skim() {
                    stats.skipped_humanize += 1;
                    logger::info(format!("拟人化跳过本岗位：{}", job.title))?;
                    continue;
                }

                logger::info(format!(
                    "猎聘处理岗位：{} - {}",
                    job.title, job.company_name
                ))?;
                let greeted = match greet_job(
                    connection,
                    job.clone(),
                    config.clone(),
                    active_query.as_str(),
                )
                .await
                {
                    Ok(GreetOutcome::Held) => {
                        stats.skipped_hold += 1;
                        consecutive_greet_failures = 0;
                        false
                    }
                    Ok(GreetOutcome::DetailMissing) => {
                        stats.skipped_detail += 1;
                        consecutive_greet_failures = 0;
                        consecutive_detail_failures += 1;
                        if consecutive_detail_failures >= 3 {
                            logger::warning("猎聘连续 3 个岗位未读取到职责，已停止本轮以避免重复访问")?;
                            return Ok(());
                        }
                        false
                    }
                    Ok(GreetOutcome::RuleRejected(reason)) => {
                        stats.skipped_rule += 1;
                        crate::task::update_current_task_progress(|progress| {
                            progress.record_filter_skip(&reason);
                        });
                        consecutive_greet_failures = 0;
                        consecutive_detail_failures = 0;
                        processed_job_ids.insert(db_id.clone());
                        let _ = crate::dao::processed_job_dao::record(&db_id);
                        false
                    }
                    Ok(GreetOutcome::SemanticRejected) => {
                        stats.skipped_ai += 1;
                        crate::task::update_current_task_progress(|progress| {
                            progress.skip_ai += 1;
                        });
                        consecutive_greet_failures = 0;
                        processed_job_ids.insert(db_id.clone());
                        let _ = crate::dao::processed_job_dao::record(&db_id);
                        false
                    }
                    Ok(GreetOutcome::SemanticFailed) => {
                        // 与 BOSS 对齐：瞬时 LLM 复核报错仅本轮跳过，不写入 processed_job_dao，留待下轮重试
                        stats.skipped_ai += 1;
                        crate::task::update_current_task_progress(|progress| {
                            progress.skip_ai += 1;
                        });
                        consecutive_greet_failures = 0;
                        false
                    }
                    Ok(GreetOutcome::Greeted) => {
                        stats.greeted += 1;
                        round_greeted += 1;
                        crate::task::update_current_task_progress(|progress| {
                            progress.greeted += 1;
                            progress.phase = "拟人停顿中".to_string();
                        });
                        consecutive_greet_failures = 0;
                        consecutive_detail_failures = 0;
                        processed_job_ids.insert(format!("liepin:{}", job.platform_job_id));
                        processed_job_ids.insert(job.platform_job_id.clone());
                        true
                    }
                    Err(error) => {
                        if browser::is_browser_disconnected_error(&error) {
                            return Err(error.context("猎聘浏览器连接已断开，当前消息发送状态未确认；下一次操作重新连接"));
                        }
                        if error.to_string().contains(PLATFORM_DAILY_CAP_PREFIX) {
                            let message = format!(
                                "{} 猎聘今日沟通已达上限，已冻结今日投递",
                                PLATFORM_DAILY_CAP_PREFIX
                            );
                            logger::warning(&message)?;
                            crate::notification::notify_current(
                                crate::notification::NotificationEvent::RiskAlert,
                                "猎聘今日沟通已达上限",
                                &message,
                            );
                            return Err(anyhow::anyhow!(message));
                        }
                        if crate::rpa::run_flow::is_auth_expired_error(&error.to_string()) {
                            return Err(error);
                        }
                        if error.to_string().contains("猎聘安全验证") {
                            return Err(report_liepin_security_challenge());
                        }
                        stats.greet_failed += 1;
                        consecutive_greet_failures += 1;
                        logger::warning(greet_failure_message(&job.title, &job.company_name, &error))?;
                        false
                    }
                };
                // 停顿、以及连投若干条之后的休息都在这里面。收到停止请求时立即收尾，
                // 不能让用户等完一段十几分钟的休息
                if !pacer.after_greet(greeted).await {
                    logger::info(stats.summary())?;
                    logger::info("猎聘求职任务已结束")?;
                    return Ok(());
                }
                crate::task::set_current_task_phase("扫描岗位中");
            }

            logger::info(stats.summary())?;
            if let Some(summary) = pacer.summary() {
                logger::info(summary)?;
            }

            if let Some((verdict, reason)) = budget_stop_reason(
                &budget,
                round_greeted,
                round_started,
                consecutive_greet_failures,
            ) {
                logger::info(reason)?;
                if verdict == BudgetVerdict::FailureLimit {
                    crate::notification::notify_current(
                        crate::notification::NotificationEvent::RiskAlert,
                        "猎聘求职任务连续打招呼失败熔断",
                        reason,
                    );
                    return Err(anyhow::anyhow!("{reason}"));
                }
                return Ok(());
            }

            if found_new_job {
                consecutive_pages_without_new_jobs = 0;
            } else {
                consecutive_pages_without_new_jobs += 1;
                if consecutive_pages_without_new_jobs >= 2 {
                    logger::info("猎聘连续两次滚动未加载新岗位，结束当前搜索条件扫描")?;
                    break;
                }
            }

            if !scroll_next(page)? {
                logger::info("猎聘岗位列表已触底")?;
                break;
            }
        }
    }

    Ok(())
}

fn report_liepin_security_challenge() -> anyhow::Error {
    const MESSAGE: &str =
        "猎聘出现安全验证，已停止本轮并保留验证页面；完成验证后请手动恢复任务";
    let _ = logger::warning(MESSAGE);
    crate::notification::notify_current(
        crate::notification::NotificationEvent::RiskAlert,
        "猎聘触发安全验证",
        MESSAGE,
    );
    anyhow::anyhow!(MESSAGE)
}

fn report_liepin_auth_expired(detail: &str) -> anyhow::Error {
    let message = format!(
        "猎聘登录态已失效（{detail}），已停止本轮并保留页面；请重新登录后手动恢复任务"
    );
    let _ = logger::warning(&message);
    anyhow::anyhow!(message)
}

fn is_liepin_login_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("/simple-login")
        || lower.contains("/passport")
        || lower.contains("/account/login")
}

fn liepin_login_redirect_present(page: &Page) -> bool {
    page.url()
        .ok()
        .is_some_and(|url| is_liepin_login_url(&url))
}

fn is_liepin_headhunter_job(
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
///
/// 提前结束不是故障，文案必须说清楚「下一轮还会继续」，否则用户会以为投递挂了
fn budget_stop_reason(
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
struct RoundStats {
    scanned: u32,
    /// 本地库已有记录，之前沟通过
    skipped_processed: u32,
    skipped_seen_this_round: u32,
    /// 招聘者活跃度过低或无法识别
    skipped_inactive: u32,
    /// 猎聘猎头岗位过滤跳过
    skipped_headhunter: u32,
    /// 确定性规则未通过
    skipped_rule: u32,
    /// AI 语义复核未通过或失败
    skipped_ai: u32,
    skipped_detail: u32,
    /// 被拟人化随机跳过（「只看不投」）
    skipped_humanize: u32,
    /// 内容通过了复核，但发送前被闸门整轮拦下（例如模型判断不该投）
    skipped_hold: u32,
    greeted: u32,
    greet_failed: u32,
}

impl RoundStats {
    fn summary(&self) -> String {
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

#[allow(dead_code)]
fn build_job_search_url(config: &AppRuntimeConfig) -> String {
    build_job_search_url_for(
        config,
        config.job_filter_config.query.as_deref().unwrap_or_default(),
        config.job_filter_config.city,
    )
}

fn build_job_search_url_for(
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
struct ResolvedLiepinFilter {
    dq: Option<String>,
    salary_code: Option<String>,
    pub_time: Option<String>,
    work_year_code: Option<String>,
    comp_tag: Vec<String>,
}

#[allow(dead_code)]
fn resolve_liepin_filter(config: &AppRuntimeConfig) -> ResolvedLiepinFilter {
    resolve_liepin_filter_for(config, config.job_filter_config.city)
}

fn resolve_liepin_filter_for(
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

#[allow(dead_code)]
fn apply_liepin_filters(page: &Page, config: &AppRuntimeConfig) -> Result<(), anyhow::Error> {
    apply_liepin_filters_for(page, config, config.job_filter_config.city)
}

fn apply_liepin_filters_for(
    page: &Page,
    config: &AppRuntimeConfig,
    city: Option<i64>,
) -> Result<(), anyhow::Error> {
    let value = page.run_js_await(&build_apply_liepin_filter_script_for(config, city))?;
    let result = value.get("value").cloned().unwrap_or(value);

    // 顺利应用时不必汇报，只有页面上没找到对应筛选项才值得提醒
    let missing = result
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("status").and_then(|v| v.as_str()) == Some("missing"))
                .filter_map(|item| item.get("key").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !missing.is_empty() {
        logger::warning(format!(
            "猎聘页面上未找到筛选项 {}，该条件改由搜索链接参数生效",
            missing.join("、")
        ))?;
    }

    Ok(())
}

#[allow(dead_code)]
fn build_apply_liepin_filter_script(config: &AppRuntimeConfig) -> String {
    build_apply_liepin_filter_script_for(config, config.job_filter_config.city)
}

fn build_apply_liepin_filter_script_for(
    config: &AppRuntimeConfig,
    city: Option<i64>,
) -> String {
    let filter = resolve_liepin_filter_for(config, city);
    let mut items: Vec<(&str, &str)> = Vec::new();

    if let Some(value) = filter
        .dq
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        items.push(("dq", value.trim()));
    }
    if let Some(value) = filter
        .salary_code
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        items.push(("salaryCode", value.trim()));
    }
    if let Some(value) = filter
        .pub_time
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        items.push(("pubTime", value.trim()));
    }
    if let Some(value) = filter
        .work_year_code
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        items.push(("workYearCode", value.trim()));
    }
    for value in filter.comp_tag.iter().map(|value| value.trim()) {
        if !value.is_empty() {
            items.push(("compTag", value));
        }
    }

    let items_json = serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string());

    format!(
        r#"
        (async () => {{
            const filters = {items_json};
            const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
            const cssEscape = (value) => {{
                if (window.CSS && CSS.escape) return CSS.escape(value);
                return String(value).replace(/["\\]/g, "\\$&");
            }};
            const results = [];

            for (const [key, code] of filters) {{
                const selector = `[data-nick="search-jobs-filter-options-item"][data-key="${{cssEscape(key)}}"][data-code="${{cssEscape(code)}}"]`;
                const option = document.querySelector(selector);
                if (!option) {{
                    results.push({{ key, code, status: "missing" }});
                    continue;
                }}
                if (option.classList.contains("selected")) {{
                    results.push({{ key, code, status: "already_selected" }});
                    continue;
                }}
                option.click();
                results.push({{ key, code, status: "clicked", text: (option.innerText || "").trim() }});
                await sleep(700);
            }}

            return results;
        }})()
        "#
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiepinJobCandidate {
    link_text: String,
    card_text: String,
    href: String,
}

fn job_card_selectors() -> &'static [&'static str] {
    &[
        "[data-tlg-elem-id='c_pc_search_job_listcard']",
        "div.job-card-pc-container",
        "div[class*='job-card-pc-container']",
    ]
}

fn collect_jobs(page: &Page) -> Result<Vec<RpaJob>, anyhow::Error> {
    let value = page.run_js_await(&build_collect_jobs_script())?;
    let raw = value.get("value").cloned().unwrap_or(value);
    let candidates = serde_json::from_value::<Vec<LiepinJobCandidate>>(raw)?;

    Ok(candidates
        .into_iter()
        .filter_map(candidate_to_rpa_job)
        .collect())
}

fn build_collect_jobs_script() -> String {
    let selectors = job_card_selectors()
        .iter()
        .map(|selector| serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".to_string()))
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"
        (() => {{
            const selectors = [{selectors}];
            const seen = new Set();
            const text = (el) => (el?.innerText || el?.textContent || "").trim().replace(/\s+/g, " ");
            const cards = selectors.flatMap((selector) => Array.from(document.querySelectorAll(selector)));
            return cards.filter((card) => {{
                const key = card.getAttribute("data-tlg-scm")
                    || card.getAttribute("data-tlg-ext")
                    || text(card);
                if (!key || seen.has(key)) return false;
                seen.add(key);
                return true;
            }}).map((card) => {{
                const link = card.querySelector("a[href*='/job/'], a[href*='/a/'], a[href*='job']");
                return {{
                    linkText: text(link),
                    cardText: text(card),
                    href: link ? (link.href || link.getAttribute("href") || "") : ""
                }};
            }}).filter((item) => item.href && item.linkText);
        }})()
        "#
    )
}

fn candidate_to_rpa_job(candidate: LiepinJobCandidate) -> Option<RpaJob> {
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
enum GreetOutcome {
    Held,
    DetailMissing,
    RuleRejected(String),
    SemanticRejected,
    SemanticFailed,
    Greeted,
}

impl GreetOutcome {
    #[cfg(test)]
    fn should_record_as_rejected(&self) -> bool {
        matches!(self, Self::RuleRejected(_) | Self::SemanticRejected)
    }
}

async fn greet_job(
    browser_page: &ChromiumPage,
    mut job: RpaJob,
    config: AppRuntimeConfig,
    active_query: &str,
) -> Result<GreetOutcome, anyhow::Error> {
    if job.detail_url.is_empty() {
        logger::warning("猎聘岗位缺少详情链接，跳过")?;
        return Ok(GreetOutcome::DetailMissing);
    }

    let mut scoped_tab = browser::ScopedTab::new(browser::new_stealth_tab(browser_page)?);
    let mut retain_for_challenge = false;
    let result = {
        let page = scoped_tab.page();
        async {
            browser::navigate_with_retry(page, &job.detail_url, 2)?;
            sleep_random_ms(1200, 2000);
            if liepin_login_redirect_present(page) {
                let _ = browser::retain_task_tab(page);
                retain_for_challenge = true;
                return Err(report_liepin_auth_expired("猎聘详情页跳转至登录入口"));
            }
            if liepin_security_challenge_present(page)? {
                let _ = browser::retain_task_tab(page);
                retain_for_challenge = true;
                anyhow::bail!("猎聘安全验证")
            }

            job.detail = text_from_first(
                page,
                &[
                    ".job-intro-container",
                    ".job-detail-box",
                    ".job-description",
                    "[class*='job-intro']",
                    "[class*='description']",
                ],
            )?;
            if job.detail.trim().is_empty() {
                logger::warning(format!("猎聘岗位 {} 未读取到职责，跳过", job.title))?;
                return Ok(GreetOutcome::DetailMissing);
            }

            let db_id = format!("liepin:{}", job.platform_job_id);
            let profile_id = config.active_job_profile.as_ref().map(|p| p.id.as_str());
            let filter_decision = verify::filter_decision(&job, &config);
            if !filter_decision.matched {
                logger::info(format!(
                    "猎聘岗位规则筛选未通过，跳过：{}（{}）",
                    job.title, filter_decision.reason
                ))?;
                let (category, matched_rule) =
                    verify::classify_filter_reason(&filter_decision.reason);
                record_decision_audit(
                    AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                    "skipped",
                    category,
                    filter_decision.reason.clone(),
                    matched_rule,
                    None,
                );
                return Ok(GreetOutcome::RuleRejected(filter_decision.reason));
            }

            let mut pre_match: Option<JobSemanticMatch> = None;
            if config.job_filter_config.enable_semantic_filter {
                match crate::llm::evaluate_job_match(&config, &job).await {
                    Ok(decision) if decision.matched => {
                        logger::info(format!(
                            "猎聘 AI 岗位复核通过（{}分）：{}",
                            decision.score, decision.reason
                        ))?;
                        pre_match = Some(decision);
                    }
                    Ok(decision) => {
                        logger::info(format!(
                            "猎聘 AI 岗位复核未通过，跳过（{}分）：{}",
                            decision.score, decision.reason
                        ))?;
                        record_decision_audit(
                            AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                            "skipped",
                            "ai",
                            decision.reason,
                            None,
                            Some(decision.score),
                        );
                        return Ok(GreetOutcome::SemanticRejected);
                    }
                    Err(error) => {
                        logger::warning(format!(
                            "猎聘 AI 岗位复核失败，为避免误投已跳过：{}",
                            error
                        ))?;
                        record_decision_audit(
                            AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                            "skipped",
                            "ai",
                            format!("AI 岗位复核失败：{error}"),
                            None,
                            None,
                        );
                        return Ok(GreetOutcome::SemanticFailed);
                    }
                }
            }

            auto_analysis::schedule(
                &build_job_detail(
                    &job,
                    &config,
                    false,
                    Some(active_query),
                    pre_match.as_ref(),
                    None,
                ),
                AnalysisTrigger::FilterPassed,
                &config,
            );

            if is_external_apply_only(page)? {
                logger::info(format!(
                    "猎聘跳过 {}，该岗位仅支持外部网申，未生成或发送站内消息",
                    job.title
                ))?;
                record_decision_audit(
                    AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                    "skipped",
                    "greet_skip",
                    "该岗位仅支持外部网申，未生成或发送站内消息",
                    Some("external_apply_only".to_string()),
                    pre_match.as_ref().map(|m| m.score),
                );
                return Ok(GreetOutcome::Held);
            }

            let picked_variant = pick_greet_variant_for_runtime(&config);
            let effective_config = match picked_variant.as_ref() {
                Some(variant) => apply_greet_variant(&config, variant),
                None => config.clone(),
            };

            let (resume_sent, greet_variant_name) = match build_greet_resources(&effective_config, &job).await? {
                // 整轮取消：既不发文本也不发图片，也不记为已沟通
                SendVerdict::Hold(reason) => {
                    logger::info(format!("猎聘跳过 {}，未发送任何内容：{reason}", job.title))?;
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(&job, &db_id, profile_id),
                        "skipped",
                        "greet_skip",
                        reason,
                        None,
                        pre_match.as_ref().map(|m| m.score),
                    );
                    return Ok(GreetOutcome::Held);
                }
                SendVerdict::Send(resources) => {
                    let attributed = resolve_sent_variant_name(
                        &config.greet_config,
                        picked_variant.as_ref(),
                        &resources,
                    );
                    let entry = click_first(page, LIEPIN_CONTACT_ENTRY_SELECTORS)?;
                    if entry_sends_resume(entry) {
                        logger::info("猎聘已点击投简历入口，继续发送招呼消息")?;
                    }
                    sleep_random_ms(800, 1200);
                    if let Err(error) = send_resources(page, resources) {
                        let err_text = error.to_string();
                        if crate::rpa::run_flow::is_auth_expired_error(&err_text)
                            || err_text.contains("猎聘安全验证")
                        {
                            let _ = browser::retain_task_tab(page);
                            retain_for_challenge = true;
                        }
                        return Err(error);
                    }
                    let resume_sent = confirm_resume_delivery(page)?;
                    if !resume_sent {
                        logger::warning("猎聘消息已发送，但尚未确认简历投递，保留简历未投递状态")?;
                    }
                    (resume_sent, attributed)
                }
            };
            let saved = save_job_detail(
                &job,
                &effective_config,
                resume_sent,
                Some(active_query),
                pre_match.as_ref(),
                greet_variant_name.as_deref(),
            );
            auto_analysis::schedule(&saved, AnalysisTrigger::GreetSent, &config);
            logger::info(format!("猎聘 {} 初次沟通成功", job.title))?;
            Ok(GreetOutcome::Greeted)
        }
        .await
    };
    if retain_for_challenge {
        scoped_tab.retain();
    }
    result
}

fn greet_failure_message(title: &str, company_name: &str, error: &anyhow::Error) -> String {
    format!(
        "猎聘岗位打招呼失败：{} - {}，错误：{}。跳过该岗位，继续处理下一个",
        title, company_name, error
    )
}

pub(crate) fn send_resources(
    page: &Page,
    resources: Vec<ReplyResource>,
) -> Result<(), anyhow::Error> {
    for resource in resources {
        if resource.content.trim().is_empty() {
            continue;
        }

        match resource.resource_type {
            ReplayResourceType::Text | ReplayResourceType::LLM => {
                send_text_resource(page, &resource.content)?;
            }
            // 图片属于附加内容，失败只告警不中断，避免因一张图让整个岗位打招呼判失败
            ReplayResourceType::Image => {
                if let Err(error) = send_image_resource(page, &resource.content) {
                    logger::warning(format!("猎聘图片发送失败，已跳过该条：{}", error))?;
                }
            }
        }
    }

    Ok(())
}

/// 猎聘聊天窗的上传控件是 rc-upload（`ant-im-upload`），
/// input 写的是 `accept="jpg, jpeg, png, bmp"`，不含 image 字样，
/// 因此不能沿用 Boss 的 `accept*="image"` 选择器。
const LIEPIN_IMAGE_INPUT_SELECTORS: &[&str] = &[
    ".im-ui-upload-container input[type='file']",
    ".ant-im-upload input[type='file']",
    "input[type='file'][accept*='jpg']",
    "input[type='file'][accept*='png']",
    "input[type='file'][accept*='image']",
];

/// 与猎聘上传控件 accept 保持一致，其余格式它不接收
const LIEPIN_SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "bmp"];

fn ensure_supported_image(image_path: &Path) -> Result<(), anyhow::Error> {
    let extension = image_path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !LIEPIN_SUPPORTED_IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        return Err(anyhow::anyhow!(
            "猎聘仅支持 jpg/jpeg/png/bmp 图片，当前文件格式为 {}",
            if extension.is_empty() {
                "(无扩展名)"
            } else {
                extension.as_str()
            }
        ));
    }

    if !image_path.is_file() {
        return Err(anyhow::anyhow!("图片文件不存在: {}", image_path.display()));
    }

    Ok(())
}

fn send_image_resource(page: &Page, image_path: &str) -> Result<(), anyhow::Error> {
    let path = Path::new(image_path.trim());
    ensure_supported_image(path)?;

    // 上传成不成功由真实的网络响应说了算。先在页面里挂上请求记录器，
    // 再触发上传，最后读记录——不再靠“等几秒看看 DOM 变没变”这种猜测。
    let since = install_request_recorder(page)?;
    let outcome = upload_image_to_file_input(page, path, LIEPIN_IMAGE_INPUT_SELECTORS)?;
    if !outcome.success {
        return Err(anyhow::anyhow!("找不到图片上传入口（{}）", outcome.message));
    }

    // 成功路径只说结果；诊断细节留给失败分支，避免刷屏
    let delivery = wait_for_image_delivery(page, since)?;
    if !delivery.uploaded {
        return Err(anyhow::anyhow!(
            "{} 秒内没有观察到图片上传请求{}",
            delivery.waited_ms / 1000,
            format_seen_requests(&delivery.seen)
        ));
    }
    if !delivery.sent {
        // 文件传上去了但没发成消息，这是实测出现过的情况，必须报出来
        return Err(anyhow::anyhow!(
            "图片已上传但未发出消息{}{}",
            if delivery.clicked {
                "（已补点发送按钮仍未发出）"
            } else {
                ""
            },
            format_seen_requests(&delivery.seen)
        ));
    }

    logger::info("猎聘图片已发送")?;

    Ok(())
}

fn format_seen_requests(seen: &[String]) -> String {
    if seen.is_empty() {
        return "，期间页面没有发出任何 POST 请求".to_string();
    }
    format!("，期间的 POST 请求：{}", seen.join("；"))
}

/// 在页面里挂 fetch / XMLHttpRequest 记录器，返回本次的时间基准。
///
/// 重复注入是安全的（第二次直接复用），标签页关闭后自然消失，
/// 不像 CDP 监听那样会留下后台线程和连接。
pub(crate) fn install_request_recorder(page: &Page) -> Result<f64, anyhow::Error> {
    let value = page.run_js_await(INSTALL_REQUEST_RECORDER_SCRIPT)?;
    let result = value.get("value").cloned().unwrap_or(value);
    Ok(result
        .get("now")
        .and_then(|value| value.as_f64())
        .unwrap_or_default())
}

const INSTALL_REQUEST_RECORDER_SCRIPT: &str = r#"
    (() => {
        if (!window.__fjRequestRecords) {
            window.__fjRequestRecords = [];
        }
        const push = (url, status, body) => {
            const address = String(url || "");
            // 判断发送成败只要个开头就够；但 IM 的会话列表和聊天记录要整段留下来给解析用，
            // 截断会直接把 JSON 弄坏
            const limit = /com\.liepin\.im\./.test(address) ? 400000 : 4000;
            window.__fjRequestRecords.push({
                url: address,
                status: Number(status) || 0,
                body: String(body || "").slice(0, limit),
                at: performance.now()
            });
            // 只留最近的记录，避免长会话里无限增长
            if (window.__fjRequestRecords.length > 60) {
                window.__fjRequestRecords.splice(0, window.__fjRequestRecords.length - 60);
            }
        };

        if (!window.__fjRecorderInstalled) {
            const originalFetch = window.fetch;
            if (typeof originalFetch === "function") {
                window.fetch = function (...args) {
                    const request = args[0];
                    const url = typeof request === "string" ? request : (request && request.url) || "";
                    const method = String(
                        (args[1] && args[1].method) || (request && request.method) || "GET"
                    ).toUpperCase();
                    return originalFetch.apply(this, args).then((response) => {
                        if (method === "POST") {
                            response.clone().text()
                                .then((text) => push(url, response.status, text))
                                .catch(() => push(url, response.status, ""));
                        }
                        return response;
                    });
                };
            }

            const originalOpen = XMLHttpRequest.prototype.open;
            const originalSend = XMLHttpRequest.prototype.send;
            XMLHttpRequest.prototype.open = function (method, url, ...rest) {
                this.__fjMethod = String(method || "").toUpperCase();
                this.__fjUrl = url;
                return originalOpen.call(this, method, url, ...rest);
            };
            XMLHttpRequest.prototype.send = function (...args) {
                this.addEventListener("loadend", () => {
                    if (this.__fjMethod === "POST") {
                        let text = "";
                        try {
                            text = this.responseType === "" || this.responseType === "text"
                                ? this.responseText
                                : JSON.stringify(this.response);
                        } catch (error) {
                            text = "";
                        }
                        push(this.__fjUrl, this.status, text);
                    }
                });
                return originalSend.apply(this, args);
            };

            window.__fjRecorderInstalled = true;
        }

        return { now: performance.now() };
    })()
"#;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ImageDelivery {
    /// 文件已传到 file.liepin.com
    uploaded: bool,
    /// 已经通过 IM 接口发成消息。只上传不发送是实测出现过的失败形态
    sent: bool,
    /// 是否补点过发送按钮
    clicked: bool,
    waited_ms: i64,
    /// 判定失败时把期间的 POST 请求带回来，接口改版时能直接看出新地址
    seen: Vec<String>,
}

/// 轮询请求记录，直到图片既传上去、又发成了消息。
///
/// 实测猎聘分两步：`file.liepin.com/upload/public-file.json` 传文件，
/// `api-c.liepin.com/api/com.liepin.im.c.chat.send-push` 发消息。
/// 只有上传成功而消息没发出的情况真实出现过，所以两步都要确认。
fn wait_for_image_delivery(page: &Page, since: f64) -> Result<ImageDelivery, anyhow::Error> {
    let value = page.run_js_await(&build_wait_image_delivery_script(since))?;
    let result = value.get("value").cloned().unwrap_or(value);
    let flag = |key: &str| {
        result
            .get(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    };

    Ok(ImageDelivery {
        uploaded: flag("uploaded"),
        sent: flag("sent"),
        clicked: flag("clicked"),
        waited_ms: result
            .get("waitedMs")
            .and_then(|value| value.as_i64())
            .unwrap_or_default(),
        seen: result
            .get("seen")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn build_wait_image_delivery_script(since: f64) -> String {
    format!(
        r#"
        (async () => {{
            const since = {since};
            const stepMs = 200;
            // 仅作异常上限：两步都确认到就立刻返回，不会等满
            const maxAttempts = 90;
            // 上传完成后消息迟迟没发出，就补点一次发送按钮
            const clickFallbackAfterMs = 2500;
            const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
            const recent = () => (window.__fjRequestRecords || []).filter((item) => item.at > since);
            const ok = (item) => item.status >= 200 && item.status < 300;
            // 按接口地址判定，而不是猜返回体结构
            const isUpload = (item) => ok(item) && /\/upload\/|file\.liepin\.com/i.test(item.url);
            const isSend = (item) => ok(item) && /chat\.send-push|chat\.send|send-push/i.test(item.url);

            const visible = (el) => {{
                if (!el) return false;
                const rect = el.getBoundingClientRect();
                const style = window.getComputedStyle(el);
                return rect.width > 0 && rect.height > 0
                    && style.visibility !== "hidden"
                    && style.display !== "none";
            }};
            const isDisabled = (el) => {{
                const className = el.getAttribute("class") || "";
                return Boolean(el.disabled)
                    || el.getAttribute("aria-disabled") === "true"
                    || className.includes("disabled")
                    || className.includes("ant-im-btn-disabled");
            }};
            const clickSendIfEnabled = () => {{
                const antImButtons = Array.from(document.querySelectorAll(".ant-im-btn")).filter(visible);
                const button = antImButtons[1] || Array
                    .from(document.querySelectorAll("button.im-ui-basic-send-btn, button.ant-im-btn-primary, .btn-send, .send-btn"))
                    .filter(visible)
                    .find((el) => {{
                        const text = (el.innerText || el.textContent || "").trim();
                        const className = el.getAttribute("class") || "";
                        return text.includes("发送") || /send/i.test(className);
                    }});
                if (!button || isDisabled(button)) return false;
                button.click();
                return true;
            }};

            let uploaded = false;
            let uploadedAtMs = -1;
            let clicked = false;

            for (let attempt = 0; attempt < maxAttempts; attempt += 1) {{
                const waitedMs = attempt * stepMs;
                const records = recent();

                if (!uploaded && records.some(isUpload)) {{
                    uploaded = true;
                    uploadedAtMs = waitedMs;
                }}
                if (uploaded && records.some(isSend)) {{
                    return {{ uploaded: true, sent: true, clicked, waitedMs }};
                }}
                // 传完了却没发出去：按钮一旦可用就补点一次救回来。
                // 不可用只说明此刻还不能点，下一轮继续看，点成功一次即止。
                if (uploaded && !clicked && waitedMs - uploadedAtMs >= clickFallbackAfterMs) {{
                    clicked = clickSendIfEnabled();
                }}

                await sleep(stepMs);
            }}

            return {{
                uploaded,
                sent: false,
                clicked,
                waitedMs: maxAttempts * stepMs,
                seen: recent().map((item) => item.url + " -> " + item.status)
            }};
        }})()
        "#
    )
}

/// 聊天窗可能还在加载，这些超时只是异常上限，元素一就绪就立刻继续
const INPUT_READY_TIMEOUT_MS: u32 = 15000;
const SEND_BUTTON_READY_TIMEOUT_MS: u32 = 15000;
const INPUT_CLEARED_TIMEOUT_MS: u32 = 8000;
const CHAT_INPUT_MARKER_SELECTOR: &str = "[data-fj-liepin-chat-input='1']";
const LIEPIN_CONTACT_ENTRY_SELECTORS: &[&str] = &[
    "a[data-selector='chat-chat']",
    "a.btn-chat",
    "a[data-selector='apply-job']",
    ".btn-apply",
    ".apply-btn",
    "button[class*='apply']",
    "a[class*='apply']",
    "button[class*='chat']",
    "a[class*='chat']",
];
const LIEPIN_EXTERNAL_APPLY_SELECTOR: &str = "a[data-selector='apply-ats']";

fn is_external_apply_only(page: &Page) -> Result<bool, anyhow::Error> {
    for selector in LIEPIN_CONTACT_ENTRY_SELECTORS {
        if page.ele(selector)?.is_some() {
            return Ok(false);
        }
    }
    Ok(page.ele(LIEPIN_EXTERNAL_APPLY_SELECTOR)?.is_some())
}

fn send_text_resource(page: &Page, text: &str) -> Result<(), anyhow::Error> {
    install_request_recorder(page)?;
    unwrap_runtime_value(page.run_js_await(&build_mark_chat_input_script())?)?;
    if let Some(input) = page.ele(CHAT_INPUT_MARKER_SELECTOR)? {
        if matches!(
            human_input::type_text(page, &input, text),
            Ok(human_input::TypeTextOutcome::Stopped)
        ) {
            return Err(anyhow::anyhow!("任务已停止，本条猎聘消息未发送"));
        }
    }
    if is_job_task_stop_requested() {
        return Err(anyhow::anyhow!("任务已停止，本条猎聘消息未发送"));
    }
    let result = unwrap_runtime_value(page.run_js_await(&build_send_text_script(text))?)?;
    let success = result
        .get("success")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let reason = result
        .get("reason")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let detail = result
        .get("detail")
        .and_then(|value| value.as_str())
        .unwrap_or("");

    if reason == "daily_cap" || is_liepin_daily_cap_text(detail) || is_liepin_daily_cap_text(reason)
    {
        return Err(anyhow::anyhow!(
            "{} 猎聘今日沟通已达上限，已冻结今日投递{}",
            PLATFORM_DAILY_CAP_PREFIX,
            if detail.trim().is_empty() {
                String::new()
            } else {
                format!("（{}）", detail.trim())
            }
        ));
    }

    if let Some(kind) = classify_liepin_blocked_modal(reason) {
        let _ = browser::retain_task_tab(page);
        return Err(format_liepin_blocked_modal_error(kind, reason));
    }

    if !success {
        return Err(anyhow::anyhow!("消息发送失败：{}", reason));
    }

    logger::info(format!(
        "猎聘文本发送确认：尝试 {} 次，弹窗关闭 {}，请求确认 {}，气泡确认 {}",
        result
            .get("attempts")
            .and_then(|value| value.as_u64())
            .unwrap_or_default(),
        result
            .get("popupClosed")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        result
            .get("requestSucceeded")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
        result
            .get("bubbleSeen")
            .and_then(|value| value.as_bool())
            .unwrap_or(false),
    ))?;
    Ok(())
}

fn unwrap_runtime_value(value: Value) -> Result<Value, anyhow::Error> {
    if value.get("subtype").and_then(Value::as_str) == Some("error") {
        let class_name = value
            .get("className")
            .and_then(Value::as_str)
            .unwrap_or("JavaScriptError");
        let description = value
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("页面脚本未返回详情");
        return Err(anyhow::anyhow!("猎聘页面脚本异常：{class_name}: {description}"));
    }
    Ok(value.get("value").cloned().unwrap_or(value))
}

fn liepin_send_script_source() -> String {
    include_str!("../send_text.js")
        .replace("export { markLiepinChatInput, runLiepinSend };", "")
}

fn build_mark_chat_input_script() -> String {
    let mut script = String::from("(() => {\n");
    script.push_str(&liepin_send_script_source());
    script.push_str("\nreturn markLiepinChatInput(document);\n})()");
    script
}

fn build_send_text_script(text: &str) -> String {
    let text_json = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    let mut script = String::from("(async () => {\n");
    script.push_str(&liepin_send_script_source());
    script.push_str(&format!(
        r#"
        return await runLiepinSend(document, {{
            message: {text_json},
            inputTimeoutMs: {INPUT_READY_TIMEOUT_MS},
            buttonTimeoutMs: {SEND_BUTTON_READY_TIMEOUT_MS},
            proofTimeoutMs: {INPUT_CLEARED_TIMEOUT_MS},
            requestSince: performance.now()
        }});
        }})()
        "#
    ));
    script
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiepinBlockedModalKind {
    AuthExpired,
    SecurityVerification,
}

fn classify_liepin_blocked_modal(reason: &str) -> Option<LiepinBlockedModalKind> {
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

fn format_liepin_blocked_modal_error(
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
        LiepinBlockedModalKind::AuthExpired => anyhow::anyhow!(
            "猎聘登录态已失效，发送消息被登录弹窗拦截（{snippet}），已保留页面等待重新登录"
        ),
        LiepinBlockedModalKind::SecurityVerification => anyhow::anyhow!(
            "猎聘安全验证弹窗拦截（{snippet}），已保留页面；请完成验证或重新登录后手动恢复任务"
        ),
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

fn greet_mode_label(config: &AppRuntimeConfig) -> String {
    if config.greet_config.llm_resource_ready() && config.llm_active() {
        "llm".to_string()
    } else {
        "static".to_string()
    }
}

/// 按当前任务上下文拼出岗位记录。
/// 打招呼后落库和「筛选通过即分析」共用它——后者触发时岗位还没入库，只能拿这份内存数据去分析。
fn build_job_detail(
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

fn save_job_detail(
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

fn scroll_next(page: &Page) -> Result<bool, anyhow::Error> {
    let before =
        page.run_js_await("document.documentElement.scrollTop || document.body.scrollTop")?;
    page.run_js_await(
        r#"
        (() => {
            const html = document.documentElement;
            const body = document.body;
            const scrollContainer = html.scrollHeight > html.clientHeight ? html : body;
            scrollContainer.scrollTop += Math.max(window.innerHeight, 600);
            return scrollContainer.scrollTop;
        })()
        "#,
    )?;
    std::thread::sleep(Duration::from_millis(800));
    let after =
        page.run_js_await("document.documentElement.scrollTop || document.body.scrollTop")?;
    Ok(before != after)
}

pub(crate) fn text_from_first(page: &Page, selectors: &[&str]) -> Result<String, anyhow::Error> {
    for selector in selectors {
        if let Some(ele) = page.ele(selector)? {
            return Ok(ele.text_content()?);
        }
    }
    Ok(String::new())
}

/// 可点击元素的等待上限。慢网络下聊天入口渲染得晚，
/// 扫一遍就判死会让整个岗位白跑（含已花掉的 AI 复核）。
const CLICKABLE_READY_TIMEOUT: Duration = Duration::from_secs(15);

/// 等待任一选择器出现并点击：命中立刻返回，没出现就继续等到上限。
fn entry_sends_resume(selector: &str) -> bool {
    selector.contains("apply") && !selector.contains("apply-ats")
}

/// 安全验证出现时不能继续滚动、访问详情页或重试发送。保留页面让用户自行验证。
fn liepin_security_challenge_present(page: &Page) -> Result<bool, anyhow::Error> {
    let value = page.run_js_await(
        r#"(() => {
            const visible = (el) => {
                const style = getComputedStyle(el);
                return !el.hidden && style.display !== "none" && style.visibility !== "hidden";
            };
            return Array.from(document.querySelectorAll("[role=dialog], .ant-modal, [class*=captcha], [class*=verify]"))
                .filter(visible)
                .some((el) => /(安全验证|滑块|验证码|访问异常)/.test((el.innerText || el.textContent || "").trim()));
        })()"#,
    )?;
    Ok(value.get("value").and_then(|value| value.as_bool()).or_else(|| value.as_bool()).unwrap_or(false))
}

fn resume_delivery_label_confirmed(label: &str) -> bool {
    matches!(label.trim(), "已投递" | "已投递简历" | "已申请")
}

fn confirm_resume_delivery(page: &Page) -> Result<bool, anyhow::Error> {
    // Clicking the application entry can merely open a dialog. Only the
    // job's own application status is evidence of delivery.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(entry) = page.ele("a[data-selector='apply-job']")? {
            if resume_delivery_label_confirmed(&entry.text_content()?) {
                return Ok(true);
            }
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub(crate) fn click_first<'a>(
    page: &Page,
    selectors: &'a [&'a str],
) -> Result<&'a str, anyhow::Error> {
    let deadline = Instant::now() + CLICKABLE_READY_TIMEOUT;
    loop {
        for selector in selectors {
            // 页面正在导航时 ele 会短暂报错，这属于“还没就绪”而不是失败
            if let Ok(Some(ele)) = page.ele(selector) {
                ele.click()?;
                return Ok(selector);
            }
        }

        if Instant::now() >= deadline {
            return Err(anyhow::anyhow!(
                "{} 秒内未出现可点击元素: {}",
                CLICKABLE_READY_TIMEOUT.as_secs(),
                selectors.join(", ")
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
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
    use crate::config::default_app_config;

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
    fn apply_liepin_filter_script_clicks_options_by_data_key_and_code() {
        let mut config = default_app_config();
        config.platform_filter_config.liepin.dq = Some("020".to_string());
        config.platform_filter_config.liepin.salary_code = Some("4".to_string());
        config.platform_filter_config.liepin.pub_time = Some("7".to_string());
        config.platform_filter_config.liepin.work_year_code = Some("3$5".to_string());
        config.platform_filter_config.liepin.comp_tag = vec!["qua_0001".to_string()];

        let script = build_apply_liepin_filter_script(&config);

        assert!(script.contains("data-key"));
        assert!(script.contains("data-code"));
        assert!(script.contains("\"dq\""));
        assert!(script.contains("\"020\""));
        assert!(script.contains("\"salaryCode\""));
        assert!(script.contains("\"4\""));
        assert!(script.contains("\"pubTime\""));
        assert!(script.contains("\"7\""));
        assert!(script.contains("\"workYearCode\""));
        assert!(script.contains("\"3$5\""));
        assert!(script.contains("\"compTag\""));
        assert!(script.contains("\"qua_0001\""));
    }

    #[test]
    fn apply_liepin_filter_script_uses_common_filter_mapping() {
        let mut config = default_app_config();
        config.job_filter_config.city = Some(101020100);
        config.job_filter_config.salary = 405;
        config.job_filter_config.experience = vec![104];

        let script = build_apply_liepin_filter_script(&config);

        assert!(script.contains("\"dq\""));
        assert!(script.contains("\"020\""));
        assert!(script.contains("\"salaryCode\""));
        assert!(script.contains("\"3\""));
        assert!(script.contains("\"workYearCode\""));
        assert!(script.contains("\"1$3\""));
    }

    #[test]
    fn send_text_script_dispatches_input_and_clicks_send_button() {
        let script = build_send_text_script("你好，想进一步沟通");

        assert!(script.contains("InputEvent(\"input\""));
        assert!(script.contains("textOf(node).includes(\"发送\")"));
        assert!(script.contains("button.im-ui-basic-send-btn"));
        assert!(script.contains("button.ant-im-btn-primary"));
        assert!(script.contains("im-ui-msg-list-content"));
        assert!(!script.contains("antImButtons[1]"));
        assert!(!script.contains("[class*='send']"));
        assert!(script.contains("activeButton.click()"));
        assert!(script.contains("send-push"));
    }

    #[test]
    fn send_text_script_waits_for_elements_instead_of_sleeping_a_fixed_time() {
        // “等 500ms 再查一次，查不到就判失败”会在页面慢时误报“未找到可用发送按钮”
        let script = build_send_text_script("你好");

        assert!(!script.contains("await sleep(500)"));
        assert!(script.contains("inputTimeoutMs: 15000"));
        assert!(script.contains("buttonTimeoutMs: 15000"));
        assert!(script.contains("proofTimeoutMs: 8000"));
        assert!(script.contains("observeSendState"));
    }

    #[test]
    fn send_text_script_confirms_delivery_by_waiting_for_the_input_to_clear() {
        let script = build_send_text_script("你好");

        assert!(script.contains("inputCleared"));
        assert!(script.contains("requestSucceeded"));
        assert!(script.contains("input-cleared-without-proof"));
    }

    #[test]
    fn send_text_script_does_not_choose_buttons_by_page_order() {
        let script = build_send_text_script("你好");

        assert!(!script.contains("antImButtons[1]"));
        assert!(!script.contains("[class*='send']"));
        assert!(script.contains("im-ui-msg-list-content"));
    }

    #[test]
    fn greeting_is_generated_before_opening_the_chat_window() {
        let source = include_str!("position_say_hello.rs");
        let decision = source.find("match build_greet_resources").unwrap();
        let click = source[decision..].find("click_first").unwrap() + decision;

        assert!(decision < click);
    }

    #[test]
    fn send_text_resource_checks_stop_after_human_input() {
        let source = include_str!("position_say_hello.rs");
        let start = source.find("fn send_text_resource").unwrap();
        let end = source[start..].find("fn build_send_text_script").unwrap() + start;
        let body = &source[start..end];
        let typed = body.find("human_input::type_text").unwrap();
        let stopped = body[typed..]
            .find("is_job_task_stop_requested")
            .unwrap()
            + typed;
        let send = body[stopped..].find("build_send_text_script").unwrap() + stopped;

        assert!(typed < stopped && stopped < send);
    }

    #[test]
    fn greeting_cleanup_does_not_raise_the_browser_window() {
        let source = include_str!("position_say_hello.rs");
        let start = source.find("async fn greet_job").unwrap();
        let end = source[start..].find("fn greet_failure_message").unwrap() + start;
        let body = &source[start..end];
        assert!(!body.contains("Page.bringToFront"));
        assert!(!body.contains("Target.activateTarget"));
        assert!(body.contains("browser::ScopedTab::new"));
    }

    #[test]
    fn generated_send_scripts_are_scoped_independently() {
        let mark = build_mark_chat_input_script();
        let send = build_send_text_script("你好");

        assert!(mark.trim_start().starts_with("(() => {"));
        assert!(mark.trim_end().ends_with("})()"));
        assert!(send.trim_start().starts_with("(async () => {"));
        assert!(send.trim_end().ends_with("})()"));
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
    fn contact_entry_selectors_prefer_chat_and_exclude_external_apply() {
        assert_eq!(LIEPIN_CONTACT_ENTRY_SELECTORS[0], "a[data-selector='chat-chat']");
        assert_eq!(LIEPIN_CONTACT_ENTRY_SELECTORS[1], "a.btn-chat");
        assert!(LIEPIN_CONTACT_ENTRY_SELECTORS.contains(&"a[data-selector='apply-job']"));
        assert_eq!(LIEPIN_EXTERNAL_APPLY_SELECTOR, "a[data-selector='apply-ats']");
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

        // 即使 enable_llm=true 且模型已激活，若未就绪（缺 LLM 槽位或提示词）仍应为 static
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
    fn collect_jobs_script_uses_real_liepin_card_container() {
        let script = build_collect_jobs_script();

        assert!(script.contains("c_pc_search_job_listcard"));
        assert!(script.contains("job-card-pc-container"));
        assert!(script.contains("a[href*='/job/'], a[href*='/a/']"));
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
    fn image_input_selectors_match_liepin_ant_im_upload_instead_of_accept_image() {
        // 猎聘 input 写的是 accept="jpg, jpeg, png, bmp"，Boss 那套 accept*="image" 命中不到
        assert_eq!(
            LIEPIN_IMAGE_INPUT_SELECTORS[0],
            ".im-ui-upload-container input[type='file']"
        );
        assert!(LIEPIN_IMAGE_INPUT_SELECTORS
            .iter()
            .any(|selector| selector.contains("ant-im-upload")));
        assert!(LIEPIN_IMAGE_INPUT_SELECTORS
            .iter()
            .any(|selector| selector.contains("accept*='jpg'")));
    }

    #[test]
    fn rejects_image_formats_liepin_upload_does_not_accept() {
        let error = ensure_supported_image(Path::new("C:/tmp/demo.gif")).unwrap_err();

        assert!(error.to_string().contains("jpg/jpeg/png/bmp"));
        assert!(error.to_string().contains("gif"));
    }

    #[test]
    fn reports_missing_file_for_supported_extension() {
        let error =
            ensure_supported_image(Path::new("./__not_exists__/liepin-greet.png")).unwrap_err();

        assert!(error.to_string().contains("图片文件不存在"));
    }

    #[test]
    fn delivery_is_confirmed_by_the_real_liepin_endpoints() {
        let script = build_wait_image_delivery_script(1234.5);

        assert!(script.contains("const since = 1234.5"));
        assert!(script.contains("item.status >= 200 && item.status < 300"));
        // 实测接口：file.liepin.com 传文件，chat.send-push 发消息
        assert!(script.contains(r"/\/upload\/|file\.liepin\.com/i"));
        assert!(script.contains(r"/chat\.send-push|chat\.send|send-push/i"));
    }

    #[test]
    fn uploaded_but_unsent_image_is_a_failure_not_a_success() {
        // 实测出现过：文件传上去了，但没有 send-push，图片其实没发出去
        let script = build_wait_image_delivery_script(0.0);

        assert!(script.contains("uploaded: true, sent: true"));
        assert!(script.contains("sent: false"));
        assert!(script.contains("clicked = clickSendIfEnabled()"));
    }

    #[test]
    fn missing_delivery_reports_the_post_requests_it_saw() {
        // 接口改版时把期间的 POST 请求带回日志，能直接看出新地址
        let script = build_wait_image_delivery_script(0.0);

        assert!(script.contains("seen: recent().map((item) => item.url + \" -> \" + item.status)"));
        assert!(format_seen_requests(&[]).contains("没有发出任何 POST 请求"));
        assert!(format_seen_requests(&[
            "https://file.liepin.com/upload/public-file.json -> 200".to_string()
        ])
        .contains("public-file.json"));
    }

    #[test]
    fn request_recorder_hooks_both_fetch_and_xhr_and_is_idempotent() {
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT.contains("window.fetch = function"));
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT.contains("XMLHttpRequest.prototype.send"));
        // 同一标签页发多张图会重复注入，必须幂等
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT.contains("if (!window.__fjRecorderInstalled)"));
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT.contains("return { now: performance.now() }"));
    }

    /// 会话列表实测 30KB、聊天记录 6KB，按 4000 截断会直接把 JSON 弄坏，
    /// 沟通那边就只能退回刮 DOM
    #[test]
    fn im_responses_are_recorded_in_full_while_others_stay_truncated() {
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT
            .contains(r#"/com\.liepin\.im\./.test(address) ? 400000 : 4000"#));
    }

    #[test]
    fn send_button_fallback_only_clicks_when_enabled() {
        let script = build_wait_image_delivery_script(0.0);

        assert!(script.contains("ant-im-btn-disabled"));
        assert!(script.contains("if (!button || isDisabled(button)) return false;"));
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
        // 拟人化跳过必须和「规则不匹配」分开记，否则用户会以为自己筛选条件写错了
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
    fn send_text_script_includes_daily_cap_detection() {
        let script = build_send_text_script("你好");
        assert!(script.contains("DAILY_CAP_RE"));
        assert!(script.contains("reason: \"daily_cap\""));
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
    fn liepin_blocked_modal_classifies_auth_and_verification_for_auth_pause() {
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
        assert!(crate::rpa::run_flow::is_auth_expired_error(
            &auth_err.to_string()
        ));
        assert!(crate::rpa::run_flow::is_auth_expired_error(
            &verify_err.to_string()
        ));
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
        // Direct employer hiring for a system mentioning "猎头" in title should not be misclassified.
        assert!(!is_liepin_headhunter_job(
            "https://www.liepin.com/job/1979771045.shtml",
            "猎头业务系统后端工程师",
            "星辰科技",
            "猎头业务系统后端工程师 【 北京 】 25-40k 星辰科技 李先生·技术总监 当前在线",
        ));
    }

    #[test]
    fn liepin_security_challenge_retains_search_page_tab() {
        let source = include_str!("position_say_hello.rs");
        let start = source.find("pub async fn position_say_hello_on_page").unwrap();
        let end = source[start..].find("fn report_liepin_security_challenge").unwrap() + start;
        let body = &source[start..end];
        let challenge_checks: Vec<_> = body.match_indices("liepin_security_challenge_present(page)").collect();
        assert!(challenge_checks.len() >= 2);
        for (idx, _) in challenge_checks {
            let window = &body[idx..(idx + 220).min(body.len())];
            assert!(
                window.contains("retain_task_tab(page)"),
                "security challenge check must retain tab before returning: {window}"
            );
        }
    }

    #[test]
    fn transient_semantic_llm_error_is_distinct_from_semantic_rejection_and_not_persisted() {
        assert!(GreetOutcome::SemanticRejected.should_record_as_rejected());
        assert!(!GreetOutcome::SemanticFailed.should_record_as_rejected());
        assert!(!GreetOutcome::Held.should_record_as_rejected());
        assert!(!GreetOutcome::DetailMissing.should_record_as_rejected());

        let source = include_str!("position_say_hello.rs");
        let start = source.find("Ok(GreetOutcome::SemanticFailed) =>").unwrap();
        let end = source[start..].find("Ok(GreetOutcome::Greeted) =>").unwrap() + start;
        let failed_arm = &source[start..end];
        assert!(
            !failed_arm.contains("processed_job_dao::record"),
            "transient LLM failure must not permanently blacklist job in processed_job_dao"
        );
        assert!(
            !failed_arm.contains("processed_job_ids.insert"),
            "transient LLM failure must not insert into processed_job_ids"
        );
    }
}
