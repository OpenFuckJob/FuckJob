mod dom;
mod greet;
mod parser;

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::{
    auto_analysis, browser,
    config::{AnalysisTrigger, AppRuntimeConfig, BossFilterConfig, JobFilterConfig},
    dao::{
        company_history_dao::{self, CompanyGuardBlock},
        job_detail_dao,
    },
    llm::JobSemanticMatch,
    logger,
    rpa::{
        boss::model::GreetJob,
        common::{record_decision_audit, AuditJobRef},
        error::RpaFlowError,
        human_input,
        human_pace::GreetPacer,
        run_flow::{
            current_job_task_id, is_fatal_risk_or_auth_error, is_job_task_stop_requested,
            is_platform_daily_cap_error, PlatformKind,
        },
        schedule::RoundBudget,
    },
    utils::salary::decode_salary,
    verify,
};
use rust_drission::{utils::sleep_random_ms, ChromiumPage, Element, Page};

use dom::{
    detect_boss_guard_url_on_page, drain_listener_packets, is_headhunter_job_card,
    page_text_snippet, read_card_recruiter_active_time, read_detail_text,
    read_recruiter_active_time, scroll_bottom_probe, wait_for_new_detail_text,
};
use greet::handle_greet;
use parser::{
    budget_stop_reason, build_job_detail, build_job_search_url_for, build_search_pairs,
    card_failure_message, classify_pre_filter_skip, extract_job_id, greet_failure_message,
    inactive_recruiter_skip_reason, job_list_wait_flow_error, next_rotation_start,
    parse_joblist_response, should_continue_after_greet_failure, should_log_skip_progress,
    PairSource, RoundStats, SearchPair, SkipReason, StopReason,
};

pub(crate) use parser::evaluate_recruiter_active_skip_reason;

static BOSS_ROTATION_CURSOR: LazyLock<Mutex<HashMap<String, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// BOSS 推荐位页面；页面自身会以 geekGetJob?tag=5 拉取推荐卡片流
const BOSS_RECOMMEND_URL: &str = "https://www.zhipin.com/web/geek/recommend";
/// 推荐位接口路径片段（listen_url 子串匹配用）
const RECOMMEND_LIST_API: &str = "geekGetJob";
/// 写入 JobDetail.source_kind 的来源维度值
const SOURCE_KIND_RECOMMEND: &str = "recommend";
/// 岗位列表首屏等待超时时间。BOSS 首屏偶尔要十几秒才渲染完，5 秒过短会误判为失败。
const JOB_LIST_WAIT_TIMEOUT: Duration = Duration::from_secs(20);
/// 搜索页偶发不渲染推荐列表；重载重试可避免周期任务因一次超时终止。
const JOB_LIST_LOAD_ATTEMPTS: u32 = 3;
/// 连续「无新岗位 / 接口超时」多少次后结束本轮
const MAX_NO_NEW_RETRY: u32 = 3;

fn take_boss_rotation_start(config: &AppRuntimeConfig, count: usize) -> usize {
    if count <= 1 {
        return 0;
    }
    let cursor_key = current_job_task_id()
        .or_else(|| config.active_job_profile.as_ref().map(|p| p.id.clone()))
        .unwrap_or_else(|| "default".to_string());
    BOSS_ROTATION_CURSOR
        .lock()
        .map(|mut cursors| next_rotation_start(&mut cursors, &cursor_key, count))
        .unwrap_or(0)
}

/// Run the BOSS job-hunting flow on the task-owned main tab.
pub async fn position_say_hello_on_page(
    connection: &ChromiumPage,
    page: &Page,
    app_runtime_config: &AppRuntimeConfig,
    budget: RoundBudget,
) -> Result<(), anyhow::Error> {
    let app_runtime_config = app_runtime_config.clone();
    let round_started = Instant::now();
    crate::task::reset_current_task_round_progress(budget.max_greets, "扫描岗位中");
    let mut search_pairs = build_search_pairs(&app_runtime_config.job_filter_config);
    let rotation_start = take_boss_rotation_start(&app_runtime_config, search_pairs.len());
    search_pairs.rotate_left(rotation_start);
    // 推荐位对追加在末尾：不参与搜索轮转；加载失败时只跳过自身（continue 'pairs）
    search_pairs.push(SearchPair {
        query: String::new(),
        city: None,
        source: PairSource::Recommend,
    });

    // 加载本地已处理的岗位ID，用于去重
    let mut processed_job_ids: HashSet<String> = job_detail_dao::list()
        .unwrap_or_default()
        .into_iter()
        .map(|job| job.id)
        .chain(crate::dao::processed_job_dao::ids().unwrap_or_default())
        .collect();
    logger::info(format!("本地已存储 {} 条岗位记录", processed_job_ids.len()))?;

    let mut stats = RoundStats::default();
    // 休息节奏从用户设的单轮上限派生。拟人化关着时它是个空壳，
    // 停顿仍是改造前那段 3-5 秒
    let mut pacer = GreetPacer::new(&app_runtime_config.humanize_config, budget.max_greets);
    // 撞上平台每日沟通上限之后打招呼会一条接一条地失败，而列表还能一直往下滚。
    // 这个计数是那种「零产出却停不下来」的唯一出口
    let mut consecutive_greet_failures = 0u32;
    let mut final_stop_reason = StopReason::EmptyList;

    // 整轮仅保留单个 CDP 监听器并按当前来源切换 URL 过滤，避免每组合/每翻页新建 OS 线程与 WebSocket 泄漏
    let mut joblist_listener = page.listen()?;

    'pairs: for (pair_idx, pair) in search_pairs.iter().enumerate() {
        if is_job_task_stop_requested() {
            final_stop_reason = StopReason::UserStopped;
            break 'pairs;
        }
        if let Some(reason) =
            budget_stop_reason(&budget, &stats, round_started, consecutive_greet_failures)
        {
            final_stop_reason = reason;
            break 'pairs;
        }

        let (search_url, list_api, wait_selector, source_kind, pair_active_query) =
            match pair.source {
                PairSource::Search => (
                    build_job_search_url_for(
                        &app_runtime_config.job_filter_config,
                        &pair.query,
                        pair.city,
                    ),
                    "wapi/zpgeek/search/joblist.json",
                    ".rec-job-list",
                    None,
                    Some(pair.query.as_str()),
                ),
                PairSource::Recommend => (
                    BOSS_RECOMMEND_URL.to_string(),
                    RECOMMEND_LIST_API,
                    // ponytail: 推荐页卡片容器未经真机核实，候选并集兜底；首轮真机若空容器按日志修正
                    ".rec-job-list, .job-list-box, .card-area",
                    Some(SOURCE_KIND_RECOMMEND),
                    None,
                ),
            };
        if search_pairs.len() > 1 {
            let city_label = pair
                .city
                .and_then(crate::utils::site::get_name_by_code)
                .unwrap_or_else(|| "不限".to_string());
            let query_label = match pair.source {
                PairSource::Recommend => "推荐位",
                PairSource::Search => {
                    if pair.query.trim().is_empty() {
                        "不限"
                    } else {
                        pair.query.as_str()
                    }
                }
            };
            logger::info(format!(
                "BOSS 切换搜索条件（{}/{}）：关键词「{}」· 城市「{}」",
                pair_idx + 1,
                search_pairs.len(),
                query_label,
                city_label
            ))?;
        }

        // 复用同一监听器并按当前来源（搜索页 / 推荐位）切换 list_api 过滤
        joblist_listener = joblist_listener.filter_url(list_api.to_string());

        let mut list_loaded = true;
        for attempt in 1..=JOB_LIST_LOAD_ATTEMPTS {
            // 在导航前排空上一来源或上一次重载积压的旧数据包
            drain_listener_packets(&joblist_listener);
            browser::navigate_with_retry(page, &search_url, 2)?;
            if page.wait(wait_selector, JOB_LIST_WAIT_TIMEOUT).is_ok() {
                break;
            }
            if attempt == JOB_LIST_LOAD_ATTEMPTS {
                if pair.source == PairSource::Recommend {
                    // 推荐位是附加来源：加载失败不熔断整轮，记日志后跳过继续搜索对
                    logger::warning(format!(
                        "推荐位加载失败（{JOB_LIST_LOAD_ATTEMPTS} 次重载后仍无卡片容器），跳过该来源"
                    ))?;
                    list_loaded = false;
                    break;
                }
                // 直接把 CDP 超时抛给用户没有任何可操作性，这里补齐当前页面上下文再给中文提示
                let current_url = page.url().unwrap_or_else(|_| "未知 URL".to_string());
                let page_text = page_text_snippet(page);
                return Err(job_list_wait_flow_error(
                    &current_url,
                    &page_text,
                    "连续重载后仍未加载岗位列表",
                ));
            }
            logger::warning(format!(
                "岗位列表加载超时，正在重载（第 {attempt}/{} 次）",
                JOB_LIST_LOAD_ATTEMPTS
            ))?;
        }
        if !list_loaded {
            continue 'pairs;
        }

        // 消费首次导航触发的 joblist 响应，初始化 seen_job_ids 并检测风控状态码
        let mut seen_job_ids: HashSet<String> = HashSet::new();
        if let Ok(Some(packet)) = joblist_listener.wait(Duration::from_secs(10)) {
            let parsed = parse_joblist_response(&packet);
            if let Some(risk_err) = parsed.risk_flow_error() {
                return Err(risk_err);
            }
            seen_job_ids.extend(parsed.job_ids);
        }
        let mut no_new_count = 0u32;

        let pair_stop_reason = 'outer: loop {
            if is_job_task_stop_requested() {
                break 'outer StopReason::UserStopped;
            }
            if let Some(reason) =
                budget_stop_reason(&budget, &stats, round_started, consecutive_greet_failures)
            {
                break 'outer reason;
            }

            let jeb_card_area_eles = page.eles(".card-area")?;
            logger::info(format!("页面加载到{}条岗位卡片", jeb_card_area_eles.len()))?;
            if jeb_card_area_eles.is_empty() {
                break 'outer StopReason::EmptyList;
            }

            // 记录进入本页时的累计值，页末据此算出“本页”增量
            let round_base = stats.clone();

            for job_card_area_ele in jeb_card_area_eles {
                if is_job_task_stop_requested() {
                    break 'outer StopReason::UserStopped;
                }
                if let Some(reason) =
                    budget_stop_reason(&budget, &stats, round_started, consecutive_greet_failures)
                {
                    break 'outer reason;
                }
                stats.scanned += 1;
                crate::task::update_current_task_progress(|progress| {
                    progress.phase = "扫描岗位中".to_string();
                    progress.scanned += 1;
                });
                let profile_id = app_runtime_config
                    .active_job_profile
                    .as_ref()
                    .map(|profile| profile.id.as_str());
                let greet_job = match read_job_card(
                    page,
                    &job_card_area_ele,
                    &mut processed_job_ids,
                    &app_runtime_config.job_filter_config,
                    &app_runtime_config.global_company_blacklist,
                    &app_runtime_config.platform_filter_config.boss,
                    profile_id,
                    &mut pacer,
                ) {
                    Ok(CardOutcome::Ready(greet_job)) => *greet_job,
                    Ok(CardOutcome::Skipped(reason)) => {
                        stats.record_skip(reason);
                        crate::task::update_current_task_progress(|progress| match reason {
                            SkipReason::AlreadyViewed | SkipReason::AlreadyProcessed => {
                                progress.skip_existing += 1;
                            }
                            SkipReason::Headhunter => {
                                progress.skip_headhunter += 1;
                            }
                            SkipReason::PreFilteredSalary => {
                                progress.skip_salary += 1;
                            }
                            SkipReason::PreFilteredCompany => {
                                progress.skip_company += 1;
                            }
                            SkipReason::PreFilteredKeyword => {
                                progress.skip_keyword += 1;
                            }
                            SkipReason::PreFilteredOutsourcing => {
                                progress.record_filter_skip("命中外包/派遣特征");
                            }
                            SkipReason::PreFilteredInactive => {
                                progress.skip_inactive += 1;
                            }
                            SkipReason::Humanized => {}
                        });
                        // 全静默会让用户以为程序卡死，这里按批次给出进度提示
                        let skipped = stats.skipped_known() - round_base.skipped_known();
                        if reason == SkipReason::Headhunter {
                            logger::info("检测到猎头岗位，已按配置跳过".to_string())?;
                        }
                        if should_log_skip_progress(skipped) {
                            logger::info(format!(
                                "已跳过 {} 条已浏览/已投递岗位，继续扫描",
                                skipped
                            ))?;
                        }
                        continue;
                    }
                    Err(error) => {
                        if browser::is_browser_disconnected_error(&error) {
                            return Err(error.context(RpaFlowError::BrowserDisconnected(
                                "BOSS 浏览器连接已断开，本轮结束；下一次操作重新连接".to_string(),
                            )));
                        }
                        if let Some(guard_err) = detect_boss_guard_url_on_page(page, "岗位列表页") {
                            let _ = browser::retain_task_tab(page);
                            return Err(guard_err);
                        }
                        stats.read_failed += 1;
                        logger::warning(card_failure_message(&error))?;
                        continue;
                    }
                };

                logger::info(format!(
                    "当前处理岗位:{} 公司:{}",
                    greet_job.title, greet_job.company_name
                ))?;

                if let Some(reason) = inactive_recruiter_skip_reason(
                    &greet_job.recruiter_active_time,
                    &app_runtime_config.platform_filter_config.boss,
                ) {
                    stats.skipped_inactive += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.skip_inactive += 1;
                    });
                    logger::info(format!("岗位招聘者活跃度不满足要求，跳过：{reason}"))?;
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(
                            &greet_job,
                            &greet_job.platform_job_id,
                            profile_id,
                        ),
                        "skipped",
                        "inactive",
                        reason,
                        None,
                        None,
                    );
                    processed_job_ids.insert(greet_job.platform_job_id.clone());
                    reject_job(&greet_job.platform_job_id);
                    if !pacer.after_detail_view().await {
                        break 'outer StopReason::UserStopped;
                    }
                    continue;
                }

                let filter_decision = verify::filter_decision(&greet_job, &app_runtime_config);
                if !filter_decision.matched {
                    stats.skipped_rule += 1;
                    crate::task::update_current_task_progress(|progress| {
                        progress.record_filter_skip(&filter_decision.reason);
                    });
                    logger::info(format!("岗位不匹配，跳过：{}", filter_decision.reason))?;
                    let (category, matched_rule) =
                        verify::classify_filter_reason(&filter_decision.reason);
                    record_decision_audit(
                        AuditJobRef::from_rpa_job(
                            &greet_job,
                            &greet_job.platform_job_id,
                            profile_id,
                        ),
                        "skipped",
                        category,
                        filter_decision.reason,
                        matched_rule,
                        None,
                    );
                    processed_job_ids.insert(greet_job.platform_job_id.clone());
                    reject_job(&greet_job.platform_job_id);
                    if !pacer.after_detail_view().await {
                        break 'outer StopReason::UserStopped;
                    }
                    continue;
                }
                let mut pre_match: Option<JobSemanticMatch> = None;
                if app_runtime_config.job_filter_config.enable_semantic_filter {
                    match crate::llm::evaluate_job_match(&app_runtime_config, &greet_job).await {
                        Ok(decision) if decision.matched => {
                            logger::info(format!(
                                "AI 岗位复核通过（{}分）：{}",
                                decision.score, decision.reason
                            ))?;
                            pre_match = Some(decision);
                        }
                        Ok(decision) => {
                            stats.skipped_ai += 1;
                            crate::task::update_current_task_progress(|progress| {
                                progress.skip_ai += 1;
                            });
                            logger::info(format!(
                                "AI 岗位复核未通过，跳过（{}分）：{}",
                                decision.score, decision.reason
                            ))?;
                            record_decision_audit(
                                AuditJobRef::from_rpa_job(
                                    &greet_job,
                                    &greet_job.platform_job_id,
                                    profile_id,
                                ),
                                "skipped",
                                "ai",
                                decision.reason,
                                None,
                                Some(decision.score),
                            );
                            processed_job_ids.insert(greet_job.platform_job_id.clone());
                            reject_job(&greet_job.platform_job_id);
                            if !pacer.after_detail_view().await {
                                break 'outer StopReason::UserStopped;
                            }
                            continue;
                        }
                        Err(error) => {
                            stats.skipped_ai += 1;
                            crate::task::update_current_task_progress(|progress| {
                                progress.skip_ai += 1;
                            });
                            logger::warning(format!("AI 岗位复核失败，为避免误投已跳过：{}", error))?;
                            record_decision_audit(
                                AuditJobRef::from_rpa_job(
                                    &greet_job,
                                    &greet_job.platform_job_id,
                                    profile_id,
                                ),
                                "skipped",
                                "ai",
                                format!("AI 岗位复核失败：{error}"),
                                None,
                                None,
                            );
                            if !pacer.after_detail_view().await {
                                break 'outer StopReason::UserStopped;
                            }
                            continue;
                        }
                    }
                }
                // 「筛选通过即分析」不关心后面招呼发没发出去，所以在进入打招呼之前就登记
                auto_analysis::schedule(
                    &build_job_detail(
                        &greet_job.platform_job_id,
                        &greet_job,
                        &app_runtime_config,
                        pair_active_query,
                        pre_match.as_ref(),
                        None,
                        source_kind,
                    ),
                    AnalysisTrigger::FilterPassed,
                    &app_runtime_config,
                );
                match handle_greet(
                    connection,
                    greet_job.clone(),
                    app_runtime_config.clone(),
                    pair.query.as_str(),
                    pre_match,
                    source_kind,
                )
                .await
                {
                    Ok(true) => consecutive_greet_failures = 0,
                    Ok(false) => {
                        consecutive_greet_failures = 0;
                        processed_job_ids.insert(greet_job.platform_job_id.clone());
                        if !pacer.after_greet(false).await {
                            break 'outer StopReason::UserStopped;
                        }
                        continue;
                    }
                    Err(error) => {
                        if browser::is_browser_disconnected_error(&error) {
                            return Err(error.context(RpaFlowError::BrowserDisconnected(
                                "BOSS 浏览器连接已断开，当前消息发送状态未确认；下一次操作重新连接"
                                    .to_string(),
                            )));
                        }
                        if is_platform_daily_cap_error(&error) {
                            break 'outer StopReason::PlatformDailyCap;
                        }
                        if is_fatal_risk_or_auth_error(&error) {
                            return Err(error);
                        }
                        stats.greet_failed += 1;
                        consecutive_greet_failures += 1;
                        logger::warning(greet_failure_message(
                            &greet_job.title,
                            &greet_job.company_name,
                            &error,
                        ))?;
                        if should_continue_after_greet_failure() {
                            if !pacer.after_greet(false).await {
                                break 'outer StopReason::UserStopped;
                            }
                            continue;
                        }
                        // 目前 should_continue_after_greet_failure 恒为 true，
                        // 这里仅作为“单次失败即终止”策略的兜底出口
                        break 'outer StopReason::GreetFailureAborted;
                    }
                }
                if is_job_task_stop_requested() {
                    break 'outer StopReason::UserStopped;
                }

                stats.greet_success += 1;
                crate::task::update_current_task_progress(|progress| {
                    progress.greeted += 1;
                    progress.phase = "拟人停顿中".to_string();
                });
                logger::info(format!("{} 初次沟通成功", greet_job.title))?;
                processed_job_ids.insert(greet_job.platform_job_id.clone());
                // 停顿、以及连投若干条之后的休息都在这里面。收到停止请求时立即收尾，
                // 不能让用户等完一段十几分钟的休息
                if !pacer.after_greet(true).await {
                    break 'outer StopReason::UserStopped;
                }
                crate::task::set_current_task_phase("扫描岗位中");
            }

            // 本页处理结果汇总：一条都没进入打招呼流程时给出聚合提示，避免界面长时间无输出
            let round = stats.since(&round_base);
            if round.scanned > 0 {
                if round.engaged() == 0 {
                    logger::info(format!(
                        "本页 {} 条岗位均已处理过或不匹配，继续向下加载",
                        round.scanned
                    ))?;
                } else {
                    logger::info(format!("本页处理完成：{}", round.summary()))?;
                }
            }

            if let Some(reason) =
                budget_stop_reason(&budget, &stats, round_started, consecutive_greet_failures)
            {
                break 'outer reason;
            }

            // 检查是否已触底
            if page.ele(".loading-wait")?.is_none() {
                break 'outer StopReason::ReachedBottom;
            }

            // 排空本页扫描期间积压的旧包 → 滚动 → 等待当前来源列表 API 响应，检测是否有新岗位
            drain_listener_packets(&joblist_listener);
            let scroll_probe = scroll_bottom_probe(page)?;

            match joblist_listener.wait(Duration::from_secs(10)) {
                Ok(Some(packet)) => {
                    let parsed = parse_joblist_response(&packet);
                    if let Some(risk_err) = parsed.risk_flow_error() {
                        return Err(risk_err);
                    }
                    let api_ids = parsed.job_ids;
                    let has_more = parsed.has_more;

                    if !has_more {
                        break 'outer StopReason::NoMoreFromApi;
                    }

                    let new_ids: HashSet<String> = api_ids
                        .into_iter()
                        .filter(|id| !seen_job_ids.contains(id))
                        .collect();

                    if new_ids.is_empty() {
                        no_new_count += 1;
                        if no_new_count >= MAX_NO_NEW_RETRY {
                            break 'outer StopReason::NoNewJobs;
                        }
                        logger::info(format!(
                            "第 {}/{} 次滚动未加载到新岗位，重试中",
                            no_new_count, MAX_NO_NEW_RETRY
                        ))?;
                        continue;
                    }

                    no_new_count = 0;
                    seen_job_ids.extend(new_ids);
                }
                _ => {
                    no_new_count += 1;
                    if no_new_count >= MAX_NO_NEW_RETRY {
                        break 'outer StopReason::ApiTimeout;
                    }
                    logger::info(format!(
                        "第 {}/{} 次等待岗位接口响应超时，重试中（{}）",
                        no_new_count,
                        MAX_NO_NEW_RETRY,
                        scroll_probe.describe()
                    ))?;
                    continue;
                }
            }
        };

        final_stop_reason = pair_stop_reason;
        match pair_stop_reason {
            StopReason::ReachedBottom
            | StopReason::NoMoreFromApi
            | StopReason::NoNewJobs
            | StopReason::ApiTimeout
            | StopReason::EmptyList => continue 'pairs,
            StopReason::UserStopped
            | StopReason::GreetFailureAborted
            | StopReason::GreetQuotaReached
            | StopReason::TimeLimitReached
            | StopReason::TooManyGreetFailures
            | StopReason::PlatformDailyCap => break 'pairs,
        }
    }

    let stop_reason = final_stop_reason;
    logger::info(format!(
        "本轮求职任务结束：{}。{}",
        stop_reason.describe(),
        stats.total_summary()
    ))?;
    if let Some(summary) = pacer.summary() {
        logger::info(summary)?;
    }
    if stop_reason == StopReason::PlatformDailyCap {
        crate::notification::notify_current(
            crate::notification::NotificationEvent::RiskAlert,
            "BOSS 今日沟通人数已达上限",
            format!("{}。{}", stop_reason.describe(), stats.total_summary()),
        );
        return Err(RpaFlowError::platform_daily_cap(
            "BOSS 今日沟通人数已达上限，已冻结今日投递",
        ));
    }
    if stop_reason == StopReason::TooManyGreetFailures {
        crate::notification::notify_current(
            crate::notification::NotificationEvent::RiskAlert,
            "BOSS 求职任务连续打招呼失败熔断",
            format!("{}。{}", stop_reason.describe(), stats.total_summary()),
        );
        return Err(anyhow::anyhow!(
            "BOSS 连续打招呼失败已达熔断上限，本轮中止"
        ));
    }

    Ok(())
}

/// 读取一张岗位卡片的结果
#[derive(Debug)]
enum CardOutcome {
    Skipped(SkipReason),
    Ready(Box<GreetJob>),
}

#[allow(clippy::too_many_arguments)]
fn read_job_card(
    page: &Page,
    job_card_area_ele: &Element,
    processed_job_ids: &mut HashSet<String>,
    job_filter_config: &JobFilterConfig,
    global_company_blacklist: &[String],
    boss_filter_config: &BossFilterConfig,
    profile_id: Option<&str>,
    pacer: &mut GreetPacer,
) -> Result<CardOutcome, anyhow::Error> {
    if job_card_area_ele.attr("class")?.contains("is-seen") {
        return Ok(CardOutcome::Skipped(SkipReason::AlreadyViewed));
    }

    let job_card_ele = job_card_area_ele
        .element(".job-card-box")?
        .ok_or_else(|| anyhow::anyhow!("未找到岗位卡片主体"))?;

    let job_name_ele = job_card_ele
        .element(".job-name")?
        .ok_or_else(|| anyhow::anyhow!("未找到岗位名称链接"))?;
    let job_href = job_name_ele.attr("href").unwrap_or_default();
    let job_detail_url = if job_href.trim().is_empty() {
        String::new()
    } else {
        format!("https://www.zhipin.com{}", job_href)
    };

    let job_id = extract_job_id(&job_detail_url).map(|s| s.to_string());
    if let Some(ref id) = job_id {
        if processed_job_ids.contains(id.as_str()) {
            return Ok(CardOutcome::Skipped(SkipReason::AlreadyProcessed));
        }
    }

    let card_location = job_card_ele
        .element(".company-location")
        .ok()
        .flatten()
        .and_then(|ele| ele.text_content().ok());

    if boss_filter_config.exclude_headhunter_jobs && is_headhunter_job_card(&job_card_ele)? {
        let title_preview = job_name_ele.text_content().unwrap_or_default();
        let company_preview = job_card_ele
            .element(".boss-name")
            .ok()
            .flatten()
            .and_then(|ele| ele.text_content().ok())
            .unwrap_or_default();
        let salary_preview = job_card_ele
            .element(".job-salary")
            .ok()
            .flatten()
            .and_then(|ele| ele.text_content().ok())
            .map(|raw| decode_salary(&raw))
            .unwrap_or_default();
        record_decision_audit(
            AuditJobRef {
                job_id: job_id.as_deref().unwrap_or(""),
                platform: "boss",
                title: &title_preview,
                company_name: &company_preview,
                salary: &salary_preview,
                location: card_location.as_deref(),
                source_url: (!job_detail_url.is_empty()).then_some(job_detail_url.as_str()),
                profile_id,
            },
            "skipped",
            "headhunter",
            "检测到猎头岗位，已按配置跳过",
            Some("exclude_headhunter_jobs".to_string()),
            None,
        );
        if let Some(ref id) = job_id {
            processed_job_ids.insert(id.clone());
            reject_job(id);
        }
        return Ok(CardOutcome::Skipped(SkipReason::Headhunter));
    }

    // 零点击前置过滤：在点击展开详情之前，先用列表卡片上的标题、公司、薪资、
    // 同公司冷却/跨平台去重/建联上限及卡片级活跃度筛掉明显不匹配的岗位，大幅降低详情页浏览频次。
    let job_name = job_name_ele.text_content()?;
    let salary_text = job_card_ele
        .element(".job-salary")?
        .ok_or_else(|| anyhow::anyhow!("未找到岗位薪资"))?
        .text_content()?;
    let decoded_salary = decode_salary(&salary_text);
    let company_text = job_card_ele
        .element(".boss-name")?
        .ok_or_else(|| anyhow::anyhow!("未找到公司名称"))?
        .text_content()?;

    let pre_decision = verify::pre_filter_decision_with_global(
        &job_name,
        &company_text,
        &decoded_salary,
        job_filter_config,
        global_company_blacklist,
    );
    if !pre_decision.matched {
        let _ = logger::info(format!(
            "列表前置过滤跳过：{} - {}（{}）",
            job_name.trim(),
            company_text.trim(),
            pre_decision.reason
        ));
        let (category, matched_rule) = verify::classify_filter_reason(&pre_decision.reason);
        record_decision_audit(
            AuditJobRef {
                job_id: job_id.as_deref().unwrap_or(""),
                platform: "boss",
                title: &job_name,
                company_name: &company_text,
                salary: &decoded_salary,
                location: card_location.as_deref(),
                source_url: (!job_detail_url.is_empty()).then_some(job_detail_url.as_str()),
                profile_id,
            },
            "skipped",
            category,
            pre_decision.reason.clone(),
            matched_rule,
            None,
        );
        if let Some(ref id) = job_id {
            processed_job_ids.insert(id.clone());
            reject_job(id);
        }
        return Ok(CardOutcome::Skipped(classify_pre_filter_skip(
            &pre_decision.reason,
        )));
    }

    if let Some(block) = company_history_dao::check_company_guard(
        &company_text,
        &job_name,
        "boss",
        job_filter_config,
        chrono::Utc::now().timestamp_millis(),
    ) {
        let reason = block.reason(&company_text);
        let _ = logger::info(format!(
            "列表前置过滤跳过：{} - {}（{}）",
            job_name.trim(),
            company_text.trim(),
            reason
        ));
        record_decision_audit(
            AuditJobRef {
                job_id: job_id.as_deref().unwrap_or(""),
                platform: "boss",
                title: &job_name,
                company_name: &company_text,
                salary: &decoded_salary,
                location: card_location.as_deref(),
                source_url: (!job_detail_url.is_empty()).then_some(job_detail_url.as_str()),
                profile_id,
            },
            "skipped",
            block.category(),
            reason,
            block.matched_rule(),
            None,
        );
        if let Some(ref id) = job_id {
            processed_job_ids.insert(id.clone());
            if matches!(block, CompanyGuardBlock::CrossPlatformDuplicate { .. }) {
                reject_job(id);
            }
        }
        return Ok(CardOutcome::Skipped(SkipReason::PreFilteredCompany));
    }

    if job_filter_config.max_greets_per_company > 0 {
        let existing_company_greets =
            job_detail_dao::count_by_company_normalized(&company_text).unwrap_or(0);
        if let Some(reason) = verify::company_greet_limit_reason(
            &company_text,
            existing_company_greets,
            job_filter_config.max_greets_per_company,
        ) {
            let _ = logger::info(format!(
                "列表前置过滤跳过：{} - {}（{}）",
                job_name.trim(),
                company_text.trim(),
                reason
            ));
            record_decision_audit(
                AuditJobRef {
                    job_id: job_id.as_deref().unwrap_or(""),
                    platform: "boss",
                    title: &job_name,
                    company_name: &company_text,
                    salary: &decoded_salary,
                    location: card_location.as_deref(),
                    source_url: (!job_detail_url.is_empty()).then_some(job_detail_url.as_str()),
                    profile_id,
                },
                "skipped",
                "company_cap",
                reason,
                Some(format!(
                    "max_greets_per_company={}",
                    job_filter_config.max_greets_per_company
                )),
                None,
            );
            if let Some(ref id) = job_id {
                processed_job_ids.insert(id.clone());
                reject_job(id);
            }
            return Ok(CardOutcome::Skipped(SkipReason::PreFilteredCompany));
        }
    }

    // 若列表卡片本身已展示招聘者活跃度且低于阈值，直接跳过不点详情。
    // 若卡片未展示活跃度标签，留到点击后的详情面板再判，避免误杀。
    let card_active_time = read_card_recruiter_active_time(&job_card_ele)?;
    if card_active_time.is_some() {
        if let Some(reason) = inactive_recruiter_skip_reason(&card_active_time, boss_filter_config)
        {
            let _ = logger::info(format!(
                "列表前置过滤跳过：{} - {}（{}）",
                job_name.trim(),
                company_text.trim(),
                reason
            ));
            record_decision_audit(
                AuditJobRef {
                    job_id: job_id.as_deref().unwrap_or(""),
                    platform: "boss",
                    title: &job_name,
                    company_name: &company_text,
                    salary: &decoded_salary,
                    location: card_location.as_deref(),
                    source_url: (!job_detail_url.is_empty()).then_some(job_detail_url.as_str()),
                    profile_id,
                },
                "skipped",
                "inactive",
                reason,
                None,
                None,
            );
            if let Some(ref id) = job_id {
                processed_job_ids.insert(id.clone());
                reject_job(id);
            }
            return Ok(CardOutcome::Skipped(SkipReason::PreFilteredInactive));
        }
    }

    // 「每个岗位都点开看」是人做不到的事：真人扫列表时就会凭标题划过去一些。
    //
    // 这一判断必须赶在点击之前。BOSS 会给点开过的卡片打上 is-seen，下一轮扫描
    // 直接跳过——放在点开之后跳过，等于把这个岗位永久放弃掉，而拟人化的本意
    // 只是「这次先不投」
    if pacer.should_skim() {
        return Ok(CardOutcome::Skipped(SkipReason::Humanized));
    }

    let previous_detail_text = read_detail_text(page).unwrap_or_default();
    human_input::click(page, &job_card_ele)?;
    sleep_random_ms(800, 1200);

    let job_detail_text = wait_for_new_detail_text(
        page,
        &previous_detail_text,
        job_id.as_deref(),
    )?;
    let company_location = job_card_ele
        .element(".company-location")?
        .ok_or_else(|| anyhow::anyhow!("未找到公司地址"))?
        .text_content()?;
    let recruiter_active_time = match card_active_time {
        Some(active) => Some(active),
        None => read_recruiter_active_time(page, &job_card_ele)?,
    };

    let job_detail_url = format!("https://www.zhipin.com{}", job_href);
    let platform_job_id = extract_job_id(&job_detail_url)
        .unwrap_or(&job_detail_url)
        .to_string();

    Ok(CardOutcome::Ready(Box::new(GreetJob {
        platform: PlatformKind::Boss,
        platform_job_id,
        title: job_name,
        company_name: company_text,
        detail: job_detail_text,
        salary: decoded_salary,
        location: Some(company_location),
        recruiter_active_time,
        detail_url: job_detail_url,
    })))
}

fn reject_job(job_id: &str) {
    if let Err(error) = crate::dao::processed_job_dao::record(job_id) {
        let _ = logger::warning(format!("持久化已拒绝岗位失败，可能重复复核：{error}"));
    }
}

#[cfg(test)]
mod tests {
    /// 拟人化跳过必须发生在点开卡片之前。
    ///
    /// BOSS 会给点开过的卡片打上 is-seen，下一轮扫描直接跳过——顺序反了，
    /// 「这次先不投」就变成了「永久放弃这个岗位」。
    #[test]
    fn the_humanized_skip_happens_before_the_card_is_opened() {
        let source = include_str!("position_say_hello.rs");

        let skim = source
            .find("pacer.should_skim()")
            .expect("跳过判断已被移除");
        let open = source
            .find("human_input::click(page, &job_card_ele)")
            .expect("卡片点击已被改写");

        assert!(skim < open, "拟人化跳过跑到了点开卡片之后");
    }

    #[test]
    fn position_say_hello_reuses_single_listener_with_list_api_filter_and_drain() {
        let source = include_str!("position_say_hello.rs");
        let prod_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let fn_start = prod_code
            .find("pub async fn position_say_hello_on_page(")
            .expect("position_say_hello_on_page must exist");
        let fn_body = &prod_code[fn_start..];
        let fn_end = fn_body.find("\nfn ").unwrap_or(fn_body.len());
        let fn_body = &fn_body[..fn_end];

        assert!(
            !fn_body.contains("listen_url("),
            "must not spawn new page.listen_url() listeners inside loops"
        );
        assert_eq!(
            fn_body.matches("page.listen()?").count(),
            1,
            "should create exactly one shared Listener outside loops"
        );
        let listen_pos = fn_body.find("page.listen()?").unwrap();
        let pairs_pos = fn_body.find("'pairs: for").unwrap();
        assert!(listen_pos < pairs_pos, "listener must be created outside 'pairs loop");
        assert!(fn_body.contains("filter_url(list_api.to_string())"));
        assert!(fn_body.matches("drain_listener_packets(&joblist_listener)").count() >= 2);
    }
}
