mod dom;
mod greet;
mod parser;

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::{
    browser,
    config::AppRuntimeConfig,
    dao::{
        company_history_dao::{self, CompanyGuardBlock},
        job_detail_dao,
    },
    logger,
    rpa::{
        common::{record_decision_audit, AuditJobRef},
        error::RpaFlowError,
        human_pace::GreetPacer,
        run_flow::{
            current_job_task_id, is_fatal_risk_or_auth_error, is_job_task_stop_requested,
            is_platform_daily_cap_error,
        },
        schedule::{BudgetVerdict, RoundBudget},
    },
    verify,
};
use rust_drission::{utils::sleep_random_ms, ChromiumPage, Page};

use dom::{
    apply_liepin_filters_for, collect_jobs, liepin_login_redirect_present,
    liepin_security_challenge_present, scroll_next,
};
use greet::greet_job;
use parser::{
    budget_stop_reason, build_job_search_url_for, build_search_pairs, greet_failure_message,
    is_liepin_headhunter_job, next_rotation_start, report_liepin_auth_expired,
    report_liepin_security_challenge, GreetOutcome, RoundStats,
};

pub(crate) use dom::install_request_recorder;
pub(crate) use greet::send_resources;

static LIEPIN_ROTATION_CURSOR: LazyLock<Mutex<HashMap<String, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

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
                            logger::warning(
                                "猎聘连续 3 个岗位未读取到职责，已停止本轮以避免重复访问",
                            )?;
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
                            return Err(error.context(RpaFlowError::BrowserDisconnected(
                                "猎聘浏览器连接已断开，当前消息发送状态未确认；下一次操作重新连接"
                                    .to_string(),
                            )));
                        }
                        if is_platform_daily_cap_error(&error) {
                            let cap_err = RpaFlowError::platform_daily_cap(
                                "猎聘今日沟通已达上限，已冻结今日投递",
                            );
                            let message = cap_err.to_string();
                            logger::warning(&message)?;
                            crate::notification::notify_current(
                                crate::notification::NotificationEvent::RiskAlert,
                                "猎聘今日沟通已达上限",
                                &message,
                            );
                            return Err(cap_err);
                        }
                        if is_fatal_risk_or_auth_error(&error) {
                            if error.to_string() == "猎聘安全验证" {
                                return Err(report_liepin_security_challenge());
                            }
                            return Err(error);
                        }
                        stats.greet_failed += 1;
                        consecutive_greet_failures += 1;
                        logger::warning(greet_failure_message(
                            &job.title,
                            &job.company_name,
                            &error,
                        ))?;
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

#[cfg(test)]
mod tests {
    use super::parser::GreetOutcome;

    #[test]
    fn liepin_security_challenge_retains_search_page_tab() {
        let source = include_str!("position_say_hello.rs");
        let prod_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let start = prod_code
            .find("pub async fn position_say_hello_on_page")
            .unwrap();
        let body = &prod_code[start..];
        let challenge_checks: Vec<_> = body
            .match_indices("liepin_security_challenge_present(page)")
            .collect();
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
