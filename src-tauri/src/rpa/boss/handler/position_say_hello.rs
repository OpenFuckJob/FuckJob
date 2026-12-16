use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{
    auto_analysis, browser,
    config::{
        AnalysisTrigger, AppRuntimeConfig, BossFilterConfig, BossRecruiterActiveThreshold,
        JobFilterConfig, ReplyResource,
    },
    dao::{
        company_history_dao::{self, CompanyGuardBlock},
        job_detail_dao,
        model::JobDetail,
    },
    llm::JobSemanticMatch,
    logger,
    rpa::{
        boss::{handler::send_messages, model::GreetJob},
        common::{eval_js_value, record_decision_audit, AuditJobRef},
        conversation::SendVerdict,
        greet::{
            apply_greet_variant, build_greet_resources, pick_greet_variant_for_runtime,
            resolve_sent_variant_name,
        },
        human_input,
        human_pace::GreetPacer,
        run_flow::{
            current_job_task_id, is_job_task_stop_requested, PlatformKind,
            PLATFORM_DAILY_CAP_PREFIX,
        },
        schedule::{BudgetVerdict, RoundBudget},
    },
    utils::salary::decode_salary,
    verify,
};
use chrono::Local;
use once_cell::sync::Lazy;
use rust_drission::{utils::sleep_random_ms, ChromiumPage, DataPacket, Element, Listener, Page};
use serde_json::Value;
use urlencoding::encode;

static BOSS_ROTATION_CURSOR: Lazy<Mutex<HashMap<String, usize>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// 投递对的来源：搜索结果页或平台推荐位（geekGetJob?tag=5）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairSource {
    Search,
    Recommend,
}

/// 一个投递对 = 搜索条件（关键词 × 城市）+ 来源；推荐位对 query/city 恒为空
#[derive(Debug, PartialEq)]
struct SearchPair {
    query: String,
    city: Option<i64>,
    source: PairSource,
}

/// BOSS 推荐位页面；页面自身会以 geekGetJob?tag=5 拉取推荐卡片流
const BOSS_RECOMMEND_URL: &str = "https://www.zhipin.com/web/geek/recommend";
/// 推荐位接口路径片段（listen_url 子串匹配用）
const RECOMMEND_LIST_API: &str = "geekGetJob";
/// 写入 JobDetail.source_kind 的来源维度值
const SOURCE_KIND_RECOMMEND: &str = "recommend";
/// 单次排空积压监听包的最大匹配条数，防止极端高频页面请求导致循环不收敛
const MAX_DRAIN_MATCHING_PACKETS: usize = 64;

fn drain_pending_packets<T, E, F>(mut next_packet: F) -> usize
where
    F: FnMut() -> Result<Option<T>, E>,
{
    let mut drained = 0;
    while drained < MAX_DRAIN_MATCHING_PACKETS {
        match next_packet() {
            Ok(Some(_)) => drained += 1,
            Ok(None) | Err(_) => break,
        }
    }
    drained
}

fn drain_listener_packets(listener: &Listener) -> usize {
    drain_pending_packets(|| listener.try_recv())
}

fn build_search_pairs(job_filter_config: &JobFilterConfig) -> Vec<SearchPair> {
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

// 岗位打招呼轰炸
pub async fn position_say_hello(
    app_runtime_config: &AppRuntimeConfig,
    budget: RoundBudget,
) -> Result<(), anyhow::Error> {
    let app_runtime_config = app_runtime_config.clone();
    browser::with_browser(|connection| {
        Box::pin(async move {
            position_say_hello_on_page(connection, connection.tab(), &app_runtime_config, budget)
                .await
        })
    })
    .await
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
                return Err(anyhow::anyhow!(job_list_wait_error(
                    &current_url,
                    &page_text,
                    "连续重载后仍未加载岗位列表",
                )));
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
            if let Some(risk_err) = parsed.risk_error() {
                return Err(anyhow::anyhow!(risk_err));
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
                            return Err(error.context("BOSS 浏览器连接已断开，本轮结束；下一次操作重新连接"));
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
                            return Err(error.context("BOSS 浏览器连接已断开，当前消息发送状态未确认；下一次操作重新连接"));
                        }
                        if error.to_string().contains(PLATFORM_DAILY_CAP_PREFIX) {
                            break 'outer StopReason::PlatformDailyCap;
                        }
                        if crate::rpa::run_flow::is_auth_expired_error(&error.to_string()) {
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
                    if let Some(risk_err) = parsed.risk_error() {
                        return Err(anyhow::anyhow!(risk_err));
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
        return Err(anyhow::anyhow!(
            "{} BOSS 今日沟通人数已达上限，已冻结今日投递",
            PLATFORM_DAILY_CAP_PREFIX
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

/// 岗位列表首屏等待超时时间。BOSS 首屏偶尔要十几秒才渲染完，5 秒过短会误判为失败。
const JOB_LIST_WAIT_TIMEOUT: Duration = Duration::from_secs(20);
/// 搜索页偶发不渲染推荐列表；重载重试可避免周期任务因一次超时终止。
const JOB_LIST_LOAD_ATTEMPTS: u32 = 3;
/// 点击岗位后等待详情面板刷新为新内容的上限。
const JOB_DETAIL_REFRESH_TIMEOUT: Duration = Duration::from_secs(3);
/// 连续「无新岗位 / 接口超时」多少次后结束本轮
const MAX_NO_NEW_RETRY: u32 = 3;
/// 每跳过多少条已处理岗位打一次进度日志
const SKIP_PROGRESS_STEP: u32 = 10;

/// 岗位卡片被跳过的原因，用于区分统计
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipReason {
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

fn classify_pre_filter_skip(reason: &str) -> SkipReason {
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

/// 读取一张岗位卡片的结果
#[derive(Debug)]
enum CardOutcome {
    Skipped(SkipReason),
    Ready(Box<GreetJob>),
}

/// 本轮（或本页）岗位处理统计
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RoundStats {
    /// 扫描到的岗位卡片数
    scanned: u32,
    /// 因页面已浏览而跳过
    skipped_viewed: u32,
    /// 因本地库已存在而跳过
    skipped_processed: u32,
    /// 因确定性规则不匹配而跳过
    skipped_rule: u32,
    /// 因 AI 语义复核未通过或失败而跳过
    skipped_ai: u32,
    /// 因招聘者活跃度过低或无法识别而跳过
    skipped_inactive: u32,
    /// 因 BOSS 猎头岗位过滤而跳过
    skipped_headhunter: u32,
    /// 被拟人化随机跳过（「只看不投」）
    skipped_humanize: u32,
    /// 卡片读取失败
    read_failed: u32,
    /// 打招呼成功
    greet_success: u32,
    /// 打招呼失败
    greet_failed: u32,
}

impl RoundStats {
    fn record_skip(&mut self, reason: SkipReason) {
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
    fn skipped_known(&self) -> u32 {
        self.skipped_viewed + self.skipped_processed
    }

    /// 真正进入过打招呼流程的岗位数
    fn engaged(&self) -> u32 {
        self.greet_success + self.greet_failed
    }

    /// 相对基准快照的增量，用于从累计值中还原出「本页」数据
    fn since(&self, base: &Self) -> Self {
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

    fn summary(&self) -> String {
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
    fn total_summary(&self) -> String {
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
enum StopReason {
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
    fn describe(&self) -> &'static str {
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
fn budget_stop_reason(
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
fn should_log_skip_progress(skipped_in_round: u32) -> bool {
    skipped_in_round > 0 && skipped_in_round.is_multiple_of(SKIP_PROGRESS_STEP)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BossGuardKind {
    LoginExpired,
    SecurityCheck,
}

fn classify_boss_guard_url(url: &str) -> Option<BossGuardKind> {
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

fn classify_boss_guard(url: &str, page_text: &str) -> Option<BossGuardKind> {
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

fn format_boss_guard_error(stage: &str, kind: BossGuardKind, url: &str) -> anyhow::Error {
    match kind {
        BossGuardKind::LoginExpired => anyhow::anyhow!(
            "BOSS {stage}检测到登录态已失效，需要重新登录（当前页面：{url}），已保留页面"
        ),
        BossGuardKind::SecurityCheck => anyhow::anyhow!(
            "BOSS {stage}触发安全验证，需要重新登录或完成安全验证（当前页面：{url}），已保留页面"
        ),
    }
}

fn detect_boss_guard_url_on_page(page: &Page, stage: &str) -> Option<anyhow::Error> {
    let current_url = page.url().unwrap_or_default();
    let kind = classify_boss_guard_url(&current_url)?;
    Some(format_boss_guard_error(stage, kind, &current_url))
}

fn detect_boss_guard_on_page(page: &Page, stage: &str) -> Option<anyhow::Error> {
    let current_url = page.url().unwrap_or_default();
    let page_text = page_text_snippet(page);
    let kind = classify_boss_guard(&current_url, &page_text)?;
    Some(format_boss_guard_error(stage, kind, &current_url))
}

/// 判断岗位列表加载超时是否疑似由 BOSS 安全验证 / 登录失效引起
fn looks_like_boss_guard(url: &str, page_text: &str) -> bool {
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
fn job_list_wait_error(url: &str, page_text: &str, source: &str) -> String {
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

/// 抓取页面可见文本片段，仅用于超时诊断，失败时返回空串
fn page_text_snippet(page: &Page) -> String {
    page.ele("body")
        .ok()
        .flatten()
        .and_then(|element| element.text_content().ok())
        .map(|text| {
            let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
            normalized.chars().take(300).collect::<String>()
        })
        .unwrap_or_default()
}

fn card_failure_message(error: &anyhow::Error) -> String {
    format!("处理岗位卡片失败，跳过当前岗位，继续处理：{error}")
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

fn read_detail_text(page: &Page) -> Result<String, anyhow::Error> {
    if let Some(element) = page.ele(".job-detail-body")? {
        return Ok(element.text_content()?);
    }
    Ok(String::new())
}

fn wait_for_new_detail_text(
    page: &Page,
    previous_detail_text: &str,
    job_id: Option<&str>,
) -> Result<String, anyhow::Error> {
    let deadline = Instant::now() + JOB_DETAIL_REFRESH_TIMEOUT;
    while Instant::now() < deadline {
        let detail_text = read_detail_text(page)?;
        let detail_matches_job = match job_id {
            Some(job_id) => detail_panel_contains_job(page, job_id)?,
            None => false,
        };
        if !detail_text.trim().is_empty()
            && (detail_matches_job || detail_text != previous_detail_text)
        {
            return Ok(detail_text);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("岗位详情刷新超时，为避免使用上一条岗位的 JD 已跳过")
}

fn detail_panel_contains_job(page: &Page, job_id: &str) -> Result<bool, anyhow::Error> {
    let job_id_json = serde_json::to_string(job_id)?;
    let value = eval_js_value(
        page,
        &format!(
            r#"(() => {{
                const selector = '.job-detail-container a[href], .job-detail-box a[href]';
                return Array.from(document.querySelectorAll(selector)).some((link) => {{
                    const href = link.getAttribute('href') || '';
                    return href.includes('/job_detail/' + {job_id_json} + '.html');
                }});
            }})()"#
        ),
    )?;
    Ok(value.as_bool().unwrap_or(false))
}

fn reject_job(job_id: &str) {
    if let Err(error) = crate::dao::processed_job_dao::record(job_id) {
        let _ = logger::warning(format!("持久化已拒绝岗位失败，可能重复复核：{error}"));
    }
}

fn is_headhunter_job_card(job_card_ele: &Element) -> Result<bool, anyhow::Error> {
    for tag_icon in job_card_ele.elements(".job-tag-icon")? {
        if is_headhunter_tag_alt(&tag_icon.attr("alt").unwrap_or_default()) {
            return Ok(true);
        }
    }

    Ok(false)
}

fn is_headhunter_tag_alt(value: &str) -> bool {
    value.trim() == "猎头"
}

fn read_card_recruiter_active_time(job_card_ele: &Element) -> Result<Option<String>, anyhow::Error> {
    // 只读取当前岗位卡片内的 badge。不能在整页上查 `.boss-active-time`，
    // 否则当前卡片缺失时可能拿到其他岗位卡片的招聘者活跃度。
    for selector in [".boss-online-tag", ".boss-active-time"] {
        if let Some(text) = job_card_ele
            .element(selector)?
            .and_then(|element| element.text_content().ok())
            .and_then(|text| extract_recruiter_active_text(&text))
        {
            return Ok(Some(text));
        }
    }

    if let Some(text) = job_card_ele
        .text_content()
        .ok()
        .and_then(|text| extract_recruiter_active_text(&text))
    {
        return Ok(Some(text));
    }

    Ok(None)
}

fn read_recruiter_active_time(
    page: &Page,
    job_card_ele: &Element,
) -> Result<Option<String>, anyhow::Error> {
    if let Some(text) = read_card_recruiter_active_time(job_card_ele)? {
        return Ok(Some(text));
    }

    // 详情页只允许读取当前招聘者信息容器，缺失时返回未知。
    // 不能扫 `.job-detail-body` 或 body 文本，岗位描述里的“在线办公”等词会造成误判。
    for selector in recruiter_detail_scope_selectors() {
        let Some(detail_boss_info) = page.ele(selector)? else {
            continue;
        };

        for activity_selector in [".boss-online-tag", ".boss-active-time"] {
            if let Some(text) = detail_boss_info
                .element(activity_selector)?
                .and_then(|element| element.text_content().ok())
                .and_then(|text| extract_recruiter_active_text(&text))
            {
                return Ok(Some(text));
            }
        }

        if let Some(text) = detail_boss_info
            .text_content()
            .ok()
            .and_then(|text| extract_recruiter_active_text(&text))
        {
            return Ok(Some(text));
        }
    }

    Ok(None)
}

fn recruiter_detail_scope_selectors() -> &'static [&'static str] {
    &[
        ".job-detail-box .job-boss-info",
        ".job-detail-container .job-boss-info",
        ".job-detail-op .job-boss-info",
        ".job-boss-info",
    ]
}

fn extract_recruiter_active_text(text: &str) -> Option<String> {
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

fn inactive_recruiter_skip_reason(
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
struct JobListResponse {
    job_ids: Vec<String>,
    has_more: bool,
    code: Option<i64>,
    message: Option<String>,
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
    fn risk_error(&self) -> Option<String> {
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
}

/// 从 joblist API 响应中提取 encryptJobId、hasMore 及风控状态码
fn parse_joblist_response_str(body_str: &str) -> JobListResponse {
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

fn parse_joblist_response(packet: &DataPacket) -> JobListResponse {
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
#[allow(dead_code)]
fn build_job_search_url(job_filter_config: &JobFilterConfig) -> String {
    build_job_search_url_for(
        job_filter_config,
        job_filter_config.query.as_deref().unwrap_or_default(),
        job_filter_config.city,
    )
}

fn build_job_search_url_for(
    job_filter_config: &JobFilterConfig,
    query: &str,
    city: Option<i64>,
) -> String {
    let base_url = "https://www.zhipin.com/web/geek/jobs";

    let mut params: Vec<String> = Vec::new();

    // city
    if let Some(city) = city {
        params.push(format!("city={}", city));
    }

    // jobType
    if job_filter_config.job_type > 0 {
        params.push(format!("jobType={}", job_filter_config.job_type));
    }

    // salary
    if job_filter_config.salary > 0 {
        params.push(format!("salary={}", job_filter_config.salary));
    }

    // experience
    if let Some(experience) = join_vec(&job_filter_config.experience) {
        params.push(format!("experience={}", experience));
    }

    // degree
    if let Some(degree) = join_vec(&job_filter_config.dgree) {
        params.push(format!("degree={}", degree));
    }

    // industry
    if let Some(industry) = join_vec(&job_filter_config.industry) {
        params.push(format!("industry={}", industry));
    }

    // scale
    if let Some(scale) = join_vec(&job_filter_config.scale) {
        params.push(format!("scale={}", scale));
    }

    // stage
    if let Some(stage) = join_vec(&job_filter_config.stage) {
        params.push(format!("stage={}", stage));
    }

    // query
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

fn extract_job_id(url: &str) -> Option<&str> {
    let prefix = "/job_detail/";
    let suffix = ".html";

    let start = url.find(prefix)? + prefix.len();
    let end = url[start..].find(suffix)? + start;

    Some(&url[start..end])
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

fn save_job_detail(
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

fn greet_failure_message(title: &str, company_name: &str, error: &anyhow::Error) -> String {
    format!(
        "岗位打招呼失败：{} - {}，错误：{}。跳过当前岗位，继续处理",
        title, company_name, error
    )
}

const GREET_BUTTON_SELECTOR: &str = "a.op-btn.op-btn-chat, a.btn.btn-startchat";
const GREET_CONFIRM_SELECTOR: &str = "span.btn.btn-sure[ka=\"dialog_confirm\"], \
    .chat-block-container .sure-btn, .greet-boss-container .sure-btn";
const GREET_CONFIRM_DIALOG_CONTAINERS: &str =
    ".greet-boss-container, .greet-boss-dialog, .chat-block-container, .dialog-container, [role='dialog']";

fn build_greet_confirm_click_script() -> String {
    format!(
        r#"
            (() => {{
                const visible = (el) => {{
                    if (!el) return false;
                    const style = window.getComputedStyle(el);
                    return style.display !== "none"
                        && style.visibility !== "hidden"
                        && style.opacity !== "0"
                        && el.offsetHeight > 0
                        && el.offsetWidth > 0;
                }};
                const containers = Array.from(document.querySelectorAll("{GREET_CONFIRM_DIALOG_CONTAINERS}"))
                    .filter(visible);
                for (const container of containers) {{
                    const candidates = Array.from(container.querySelectorAll("a, button, span, div, p"));
                    for (const el of candidates) {{
                        if (!visible(el)) continue;
                        const text = (el.innerText || el.textContent || "").trim();
                        if (text === "继续沟通" || text === "确定" || text === "好") {{
                            el.click();
                            return text;
                        }}
                    }}
                }}
                return null;
            }})()
        "#
    )
}
/// 先向上回滚一段，制造真实的滚动位移。
/// 页面已经停在底部时，直接给 scrollTop 赋 scrollHeight 不会产生任何位移，
/// BOSS 的懒加载观察器不会被唤醒，joblist 接口也就永远不会再请求。
const SCROLL_NUDGE_UP_SCRIPT: &str = r#"
(() => {
    const html = document.documentElement;
    const body = document.body;
    const scrollContainer = html.scrollHeight > html.clientHeight ? html : body;
    const scrollHeight = scrollContainer.scrollHeight;
    const target = Math.max(0, scrollContainer.scrollTop - 520);
    scrollContainer.scrollTop = target;
    window.dispatchEvent(new Event('scroll'));
    return { scrollHeight: scrollHeight, scrollTop: scrollContainer.scrollTop };
})();
"#;

/// 回滚之后再滚回底部，触发懒加载
const SCROLL_BOTTOM_SCRIPT: &str = r#"
(() => {
    const html = document.documentElement;
    const body = document.body;
    const scrollContainer = html.scrollHeight > html.clientHeight ? html : body;
    scrollContainer.scrollTop = scrollContainer.scrollHeight;
    window.dispatchEvent(new Event('scroll'));
    return { scrollHeight: scrollContainer.scrollHeight, scrollTop: scrollContainer.scrollTop };
})();
"#;

/// 只读取当前滚动容器高度，用于判断页面是否真的长高了
const SCROLL_HEIGHT_SCRIPT: &str = r#"
(() => {
    const html = document.documentElement;
    const body = document.body;
    const scrollContainer = html.scrollHeight > html.clientHeight ? html : body;
    return { scrollHeight: scrollContainer.scrollHeight, scrollTop: scrollContainer.scrollTop };
})();
"#;

fn clean_html_url(url: &str) -> String {
    url.replace("&amp;", "&")
}

fn greet_button_matches_job(data_url: &str, redirect_url: &str, ka: &str, job_id: &str) -> bool {
    let data_url = clean_html_url(data_url);
    let redirect_url = clean_html_url(redirect_url);
    data_url.contains(job_id) || redirect_url.contains(job_id) || ka.contains(job_id)
}

fn absolute_boss_url(url: &str) -> Option<String> {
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

fn is_chat_page_url(url: &str) -> bool {
    url.contains("/web/geek/chat")
}

fn valid_chat_redirect_url(url: &str) -> Option<String> {
    let url = absolute_boss_url(url)?;

    is_chat_page_url(&url).then_some(url)
}

fn is_greet_success_dialog_text(text: &str) -> bool {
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

fn detect_boss_daily_cap_dialog(page: &Page) -> Option<String> {
    let script = r#"
        (() => {
            const selectors = [
                '.greet-boss-container',
                '.greet-boss-dialog',
                '.chat-block-container',
                '.dialog-container',
                '.dialog-layer',
                '.dialog-wrap',
                '.boss-popup',
                '.boss-dialog',
                '.el-message',
                '.el-message-box',
                '.toast',
                '[role="dialog"]',
                '[role="alert"]'
            ];
            const visible = (el) => {
                if (!el) return false;
                const style = window.getComputedStyle(el);
                return style.display !== 'none'
                    && style.visibility !== 'hidden'
                    && style.opacity !== '0'
                    && (el.offsetHeight > 0 || el.offsetWidth > 0);
            };
            const texts = [];
            for (const sel of selectors) {
                for (const el of document.querySelectorAll(sel)) {
                    if (!visible(el)) continue;
                    const text = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
                    if (text) texts.push(text);
                }
            }
            return texts.join('\n');
        })()
    "#;
    let value = eval_js_value(page, script).ok()?;
    let text = value.as_str()?.trim();
    if !text.is_empty() && is_boss_daily_cap_text(text) {
        Some(text.chars().take(200).collect())
    } else {
        None
    }
}

fn should_continue_after_greet_failure() -> bool {
    true
}

fn chat_wait_error(page: &Page, source: impl std::fmt::Display) -> anyhow::Error {
    let current_url = page.url().unwrap_or_else(|_| "未知 URL".to_string());
    let dialog_text = page
        .ele(".greet-boss-container, .chat-block-container, .dialog-container, .boss-popup")
        .ok()
        .flatten()
        .and_then(|element| element.text_content().ok())
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "未检测到弹窗".to_string());
    if is_boss_daily_cap_text(&dialog_text) {
        return anyhow::anyhow!(
            "{} BOSS 今日沟通人数已达上限，已冻结今日投递（页面提示：{dialog_text}）",
            PLATFORM_DAILY_CAP_PREFIX
        );
    }
    let combined_text = format!("{dialog_text} {}", page_text_snippet(page));
    if let Some(kind) = classify_boss_guard(&current_url, &combined_text) {
        return format_boss_guard_error("沟通页", kind, &current_url);
    }
    anyhow::anyhow!(
        "聊天输入区未就绪，当前页面: {current_url}，页面提示: {dialog_text}，原始错误: {source}"
    )
}

async fn handle_greet(
    browser_page: &ChromiumPage,
    greet_job: GreetJob,
    config: AppRuntimeConfig,
    active_query: &str,
    pre_match: Option<JobSemanticMatch>,
    source_kind: Option<&str>,
) -> Result<bool, anyhow::Error> {
    // 工作标签直接打开已知岗位详情，避免重新定位列表中的分页卡片；ScopedTab 保证异常退出不泄漏标签。
    let mut work_tab = browser::ScopedTab::new(browser::new_stealth_tab(browser_page)?);
    let result = {
        let work_page = work_tab.page();
        work_page.goto(work_tab_navigation_url(&greet_job))?;
        if let Some(guard_err) = detect_boss_guard_url_on_page(work_page, "岗位详情页") {
            Err(guard_err)
        } else if let Err(wait_err) = work_page.wait(GREET_BUTTON_SELECTOR, Duration::from_secs(30))
        {
            if let Some(guard_err) = detect_boss_guard_on_page(work_page, "岗位详情页") {
                Err(guard_err)
            } else {
                Err(wait_err.into())
            }
        } else {
            sleep_random_ms(500, 800);
            handle_greet_on_work_tab(
                browser_page,
                work_page,
                greet_job,
                config,
                active_query,
                pre_match,
                source_kind,
            )
            .await
        }
    };
    if let Err(ref err) = result {
        if crate::rpa::run_flow::is_auth_expired_error(&err.to_string()) {
            work_tab.retain();
        }
    }
    result
}

fn work_tab_navigation_url(greet_job: &GreetJob) -> &str {
    &greet_job.detail_url
}

async fn handle_greet_on_work_tab(
    browser_page: &ChromiumPage,
    work_page: &Page,
    greet_job: GreetJob,
    config: AppRuntimeConfig,
    active_query: &str,
    pre_match: Option<JobSemanticMatch>,
    source_kind: Option<&str>,
) -> Result<bool, anyhow::Error> {
    // 1. 在工作标签的岗位详情页中等待并匹配沟通按钮
    let mut current_job_ready = false;
    let mut target_btn = None;

    for _ in 0..30 {
        if let Some(btn) = work_page.ele(GREET_BUTTON_SELECTOR)? {
            let data_url = btn.attr("data-url").unwrap_or_default();
            let redirect_url = btn.attr("redirect-url").unwrap_or_default();
            let ka = btn.attr("ka").unwrap_or_default();
            if greet_button_matches_job(&data_url, &redirect_url, &ka, &greet_job.platform_job_id) {
                current_job_ready = true;
                target_btn = Some(btn);
                break;
            }
        }
        sleep_random_ms(400, 600);
    }

    if !current_job_ready {
        if let Some(guard_err) = detect_boss_guard_on_page(work_page, "岗位详情页") {
            return Err(guard_err);
        }
        return Err(anyhow::anyhow!(
            "工作标签岗位详情页未找到当前岗位的立即沟通按钮: {}",
            greet_job.platform_job_id
        ));
    }

    let btn = target_btn.ok_or_else(|| anyhow::anyhow!("未找到当前岗位的立即沟通按钮"))?;
    let chat_redirect_url = btn.attr("redirect-url").unwrap_or_default();
    let mut chat_redirect_url = valid_chat_redirect_url(&chat_redirect_url);

    let data_isfriend = btn
        .attr("data-isfriend")
        .map(|v| v == "true")
        .unwrap_or(false);
    if data_isfriend {
        logger::info("岗位已打过招呼 跳过")?;
        return Ok(false);
    }

    // 2. BOSS 的建联按钮使用站内 JavaScript 路由，会将当前工作标签切换到聊天页。
    human_input::click(work_page, &btn)?;
    if is_job_task_stop_requested() {
        logger::info("求职任务已结束")?;
        return Ok(false);
    }

    // 3. 在岗位详情页处理确认弹窗（例如“继续沟通”、“确定”、“好”）
    let mut last_confirm_text = String::new();
    let mut confirm_dialog_handled = false;
    let mut greet_success_seen = false;
    for _ in 0..15 {
        if is_job_task_stop_requested() {
            logger::info("求职任务已结束")?;
            return Ok(false);
        }

        // BOSS 可能直接将当前工作标签导航到聊天页，并不会给出二次确认
        // 弹窗或带岗位 ID 的 URL。这是可用的建联成功信号。
        let current_url = work_page.url()?;
        if is_chat_page_url(&current_url) {
            logger::info("工作标签已进入聊天页，正在发送招呼")?;
            return handle_send_message_on_chat_page(
                work_page,
                greet_job,
                config,
                active_query,
                pre_match,
                source_kind,
            )
            .await;
        }
        if let Some(kind) = classify_boss_guard_url(&current_url) {
            return Err(format_boss_guard_error("沟通跳转页", kind, &current_url));
        }

        if let Ok(Some(dialog_title)) = work_page.ele(".greet-boss-dialog h3") {
            if is_greet_success_dialog_text(&dialog_title.text_content()?) {
                greet_success_seen = true;
            }
        }

        // 在点击任何通用“确定”/“好”按钮前，先识别 BOSS 每日沟通上限弹窗或提示，
        // 避免误点关掉上限提示后继续盲目尝试触发风控。
        if let Some(cap_detail) = detect_boss_daily_cap_dialog(work_page) {
            logger::warning(format!("检测到 BOSS 每日沟通上限提示：{cap_detail}"))?;
            return Err(anyhow::anyhow!(
                "{} BOSS 今日沟通人数已达上限，已冻结今日投递（页面提示：{cap_detail}）",
                PLATFORM_DAILY_CAP_PREFIX
            ));
        }

        // 仅在可见弹窗容器内查找并点击确认按钮，避免扫描整页误点非弹窗元素
        let click_script = build_greet_confirm_click_script();

        if let Ok(val) = eval_js_value(work_page, &click_script) {
            if let Some(clicked_text) = val.as_str().filter(|s| !s.is_empty()) {
                if clicked_text != last_confirm_text {
                    logger::info(format!("检测到沟通确认提示，已自动点击“{clicked_text}”"))?;
                    last_confirm_text = clicked_text.to_string();
                    confirm_dialog_handled = true;
                    sleep_random_ms(600, 1000);
                }
            }
        }

        if let Ok(Some(confirm_btn)) = work_page.ele(GREET_CONFIRM_SELECTOR) {
            if let Ok(text) = confirm_btn.text_content() {
                let text = text.trim();
                if !text.is_empty() && text != last_confirm_text {
                    logger::info(format!("检测到沟通确认提示，正在点击“{text}”"))?;
                    let _ = confirm_btn.click();
                    last_confirm_text = text.to_string();
                    confirm_dialog_handled = true;
                    sleep_random_ms(600, 1000);
                }
            }
        }

        // 站点可能在点击后才异步写入 redirect-url；没有弹窗时也必须等待，
        // 避免在请求尚未完成时就把 15 次轮询耗尽。
        if let Some(current_btn) = work_page.ele(GREET_BUTTON_SELECTOR)? {
            let data_url = current_btn.attr("data-url").unwrap_or_default();
            let redirect_url = current_btn.attr("redirect-url").unwrap_or_default();
            let ka = current_btn.attr("ka").unwrap_or_default();
            if greet_button_matches_job(&data_url, &redirect_url, &ka, &greet_job.platform_job_id) {
                chat_redirect_url = valid_chat_redirect_url(&redirect_url).or(chat_redirect_url);
                if current_btn
                    .attr("data-isfriend")
                    .map(|value| value == "true")
                    .unwrap_or(false)
                {
                    logger::info("岗位建联状态已确认")?;
                    break;
                }
            }
        }

        sleep_random_ms(300, 500);
    }

    if is_job_task_stop_requested() {
        logger::info("求职任务已结束")?;
        return Ok(false);
    }

    // 已显示成功提示但站点没有跳转聊天页时，默认招呼已经真实发出；不能误判为失败。
    if greet_success_seen {
        logger::info("站点已确认向 BOSS 发送消息，未跳转聊天页，当前岗位视为建联成功")?;
        let saved = save_job_detail(
            &greet_job.platform_job_id,
            &greet_job,
            &config,
            Some(active_query),
            pre_match.as_ref(),
            None,
            source_kind,
        );
        auto_analysis::schedule(&saved, AnalysisTrigger::GreetSent, &config);
        return Ok(true);
    }

    if let Some(cap_detail) = detect_boss_daily_cap_dialog(work_page) {
        logger::warning(format!("检测到 BOSS 每日沟通上限提示：{cap_detail}"))?;
        return Err(anyhow::anyhow!(
            "{} BOSS 今日沟通人数已达上限，已冻结今日投递（页面提示：{cap_detail}）",
            PLATFORM_DAILY_CAP_PREFIX
        ));
    }

    // 4. 当前页未自动进入聊天时，使用按钮真实提供的聊天地址打开新 Tab。
    // 不生成任何通用聊天页兜底地址，以免无目标会话被误当作成功。
    let chat_url = match chat_redirect_url {
        Some(url) => url,
        None => {
            let confirm_status = if confirm_dialog_handled {
                "已处理确认弹窗"
            } else {
                "未检测到确认弹窗"
            };
            return Err(anyhow::anyhow!(
                "点击后页面未进入聊天区且未获得可用聊天地址（{confirm_status}，岗位 ID: {}）",
                greet_job.platform_job_id
            ));
        }
    };

    let mut chat_tab = browser::ScopedTab::new(browser::new_stealth_tab(browser_page)?);
    let chat_result = {
        let page = chat_tab.page();
        page.goto(&chat_url)?;
        if let Some(guard_err) = detect_boss_guard_url_on_page(page, "沟通页") {
            Err(guard_err)
        } else {
            handle_send_message_on_chat_page(
                page,
                greet_job,
                config,
                active_query,
                pre_match,
                source_kind,
            )
            .await
        }
    };
    if let Err(ref err) = chat_result {
        if crate::rpa::run_flow::is_auth_expired_error(&err.to_string()) {
            chat_tab.retain();
        }
    }
    chat_result
}

async fn handle_send_message_on_chat_page(
    page: &Page,
    greet_job: GreetJob,
    config: AppRuntimeConfig,
    active_query: &str,
    pre_match: Option<JobSemanticMatch>,
    source_kind: Option<&str>,
) -> Result<bool, anyhow::Error> {
    if is_job_task_stop_requested() {
        logger::info("求职任务已结束")?;
        return Ok(false);
    }

    // 等待聊天输入区与发送按钮加载完成
    page.wait("#chat-input", Duration::from_secs(30))
        .map_err(|error| chat_wait_error(page, error))?;
    page.wait(".chat-op .btn-send", Duration::from_secs(15))
        .map_err(|error| chat_wait_error(page, error))?;

    // 若启用了打招呼 A/B 变体，本轮按轮询临时套用变体提示词/模板，仅在变体真正产出发送内容时归因
    let picked_variant = pick_greet_variant_for_runtime(&config);
    let effective_config = match picked_variant.as_ref() {
        Some(variant) => apply_greet_variant(&config, variant),
        None => config.clone(),
    };

    // 构建招呼资源：优先 LLM 生成，否则使用默认模板
    let greet_variant_name = match build_greet_resources(&effective_config, &greet_job).await? {
        // 整轮取消：既不发文本也不发图片，也不记为已沟通——我们并没有联系过对方
        SendVerdict::Hold(reason) => {
            logger::info(format!(
                "跳过 {}，未发送任何内容：{reason}",
                greet_job.title
            ))?;
            record_decision_audit(
                AuditJobRef::from_rpa_job(
                    &greet_job,
                    &greet_job.platform_job_id,
                    config.active_job_profile.as_ref().map(|p| p.id.as_str()),
                ),
                "skipped",
                "greet_skip",
                reason,
                None,
                pre_match.as_ref().map(|m| m.score),
            );
            return Ok(false);
        }
        SendVerdict::Send(resources) => {
            let attributed = resolve_sent_variant_name(
                &config.greet_config,
                picked_variant.as_ref(),
                &resources,
            );
            if !send_if_any(resources, |resources| send_messages(page, resources))? {
                return Ok(false);
            }
            attributed
        }
    };

    // 保存该岗位至本地数据库
    let saved = save_job_detail(
        &greet_job.platform_job_id,
        &greet_job,
        &effective_config,
        Some(active_query),
        pre_match.as_ref(),
        greet_variant_name.as_deref(),
        source_kind,
    );
    auto_analysis::schedule(&saved, AnalysisTrigger::GreetSent, &config);

    sleep_random_ms(1200, 2000);

    Ok(true)
}

fn send_if_any<F>(resources: Vec<ReplyResource>, send: F) -> Result<bool, anyhow::Error>
where
    F: FnOnce(Vec<ReplyResource>) -> Result<bool, anyhow::Error>,
{
    if resources.is_empty() {
        return Ok(false);
    }
    if !send(resources)? {
        anyhow::bail!("BOSS 消息发送未确认，保留未投递状态");
    }
    Ok(true)
}

/// 一次滚动前后的页面高度，作为“是否加载了新内容”的辅助信号
#[derive(Debug, Clone, Copy, PartialEq)]
struct ScrollProbe {
    height_before: f64,
    height_after: f64,
}

impl ScrollProbe {
    /// 页面高度是否真的增长（留 1px 容差，规避浏览器亚像素抖动）
    fn grew(&self) -> bool {
        self.height_after > self.height_before + 1.0
    }

    fn describe(&self) -> String {
        if self.grew() {
            format!(
                "页面高度已从 {:.0} 增长到 {:.0}，疑似已渲染新内容但未捕获到接口响应",
                self.height_before, self.height_after
            )
        } else {
            format!("页面高度仍为 {:.0}，未检测到新内容", self.height_after)
        }
    }
}

/// 从 JS 返回值里取出 scrollHeight，兼容 `{value: {...}}` 包装与裸数值
fn scroll_height_from_value(value: &Value) -> Option<f64> {
    let raw = value.get("value").unwrap_or(value);
    raw.get("scrollHeight")
        .and_then(Value::as_f64)
        .or_else(|| raw.as_f64())
}

// 滚动到底部（兼容旧签名的包装，忽略高度探测结果）
#[allow(dead_code)]
pub fn scroll_bottom(page: &Page) -> Result<(), anyhow::Error> {
    scroll_bottom_probe(page).map(|_| ())
}

/// 滚动到底部并返回滚动前后的页面高度。
/// 分两步执行 JS（先上滚、再下滚），中间用 `sleep_random_ms` 留出真实间隔，
/// 比在 JS 里写 setTimeout 更可控，也更贴近真人操作。
fn scroll_bottom_probe(page: &Page) -> Result<ScrollProbe, anyhow::Error> {
    let nudged = page.run_js_await(SCROLL_NUDGE_UP_SCRIPT)?;
    let height_before = scroll_height_from_value(&nudged).unwrap_or_default();

    sleep_random_ms(200, 400);
    // 拟人化开着时分几段滚下去：一脚从当前位置踩到 scrollHeight 是滚轮和触控板
    // 都做不出来的位移。没开时仍走原来那一下
    if human_input::scroll_to_bottom(page)?.is_none() {
        page.run_js_await(SCROLL_BOTTOM_SCRIPT)?;
    }

    // 懒加载是异步追加 DOM 的，稍等一下再量高度才有意义
    sleep_random_ms(500, 800);
    let settled = page.run_js_await(SCROLL_HEIGHT_SCRIPT)?;
    let height_after = scroll_height_from_value(&settled).unwrap_or(height_before);

    Ok(ScrollProbe {
        height_before,
        height_after,
    })
}

fn _is_bottom_value(value: &Value) -> Result<bool, anyhow::Error> {
    value
        .get("value")
        .and_then(Value::as_bool)
        .or_else(|| value.as_bool())
        .ok_or_else(|| anyhow::anyhow!("页面滚动状态返回值非布尔值"))
}

// 判断是否到底部
pub fn _is_bottom(page: &Page) -> Result<bool, anyhow::Error> {
    let script: &str = r#"
(()=>{
const html = document.documentElement;
    const body = document.body;
    const scrollContainer = html.scrollHeight > html.clientHeight ? html : body;
    const tolerance = 5; // 允许误差
    const scrollPosition = scrollContainer.scrollTop + window.innerHeight;
    const totalHeight = scrollContainer.scrollHeight;
    return scrollPosition >= totalHeight - tolerance;
})();
    "#;

    let value = page.run_js_await(script)?;

    _is_bottom_value(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn scroll_probe_reports_page_growth() {
        let grew = ScrollProbe {
            height_before: 12000.0,
            height_after: 18000.0,
        };
        let flat = ScrollProbe {
            height_before: 12000.0,
            height_after: 12000.0,
        };

        assert!(grew.grew());
        assert!(grew.describe().contains("疑似已渲染新内容"));
        assert!(!flat.grew());
        assert!(flat.describe().contains("未检测到新内容"));
    }

    #[test]
    fn reads_scroll_height_from_wrapped_and_plain_js_results() {
        let wrapped = serde_json::json!({"value": {"scrollHeight": 4200, "scrollTop": 3900}});
        let plain = serde_json::json!({"scrollHeight": 4200.5});
        let bare = serde_json::json!(4200);

        assert_eq!(scroll_height_from_value(&wrapped), Some(4200.0));
        assert_eq!(scroll_height_from_value(&plain), Some(4200.5));
        assert_eq!(scroll_height_from_value(&bare), Some(4200.0));
        assert_eq!(
            scroll_height_from_value(&serde_json::json!({"foo": "bar"})),
            None
        );
    }

    #[test]
    fn scroll_script_moves_up_before_returning_to_the_bottom() {
        // 已经在底部时必须先产生反向位移，否则懒加载观察器不会被唤醒
        assert!(SCROLL_NUDGE_UP_SCRIPT.contains("scrollContainer.scrollTop - 520"));
        assert!(SCROLL_BOTTOM_SCRIPT
            .contains("scrollContainer.scrollTop = scrollContainer.scrollHeight"));
        assert!(SCROLL_NUDGE_UP_SCRIPT.contains("scrollHeight"));
        assert!(SCROLL_HEIGHT_SCRIPT.contains("scrollHeight"));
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

    /// 拟人化跳过要和「规则不匹配」分开记：前者是这轮先不投，后者是压根不该投。
    /// 混在一起的话，用户会以为自己的筛选条件写错了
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
        // 三轮滚动重扫同一页 30 张卡片：累计值不能被读成「看过 90 个不同岗位」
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

    /// 拟人化跳过必须发生在点开卡片之前。
    ///
    /// BOSS 会给点开过的卡片打上 is-seen，下一轮扫描直接跳过——顺序反了，
    /// 「这次先不投」就变成了「永久放弃这个岗位」。这是纯粹的位置关系，
    /// 编译器和运行时都不会报错，只会静默地少投一批岗位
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

    /// 拟人化跳过不该混进「已浏览/已投递」那两个桶：那两个是「以前处理过」，
    /// 而这个是「这次故意没看」，混在一起进度日志会虚报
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
    fn recruiter_active_scope_never_uses_global_badges_or_job_body() {
        let selectors = recruiter_detail_scope_selectors();

        assert!(selectors
            .iter()
            .all(|selector| selector.contains(".job-boss-info")));
        assert!(!selectors.contains(&".boss-online-tag"));
        assert!(!selectors.contains(&".boss-active-time"));
        assert!(!selectors.iter().any(|selector| selector.contains("body")));
        assert!(!selectors
            .iter()
            .any(|selector| selector.contains(".job-detail-body")));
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

    /// 不设上界时行为必须与改造前完全一致，否则「单轮自动求职」会莫名其妙提前收工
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

    /// 提前结束不是故障，文案必须说清楚「下一轮还会继续」，
    /// 否则用户会以为周期投递挂了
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
    fn generation_failure_with_no_explicit_fallback_never_calls_send() {
        let calls = std::cell::Cell::new(0);
        let sent = send_if_any(Vec::new(), |_| {
            calls.set(calls.get() + 1);
            Ok(true)
        })
        .unwrap();

        assert!(!sent);
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn unconfirmed_message_send_is_an_error() {
        let resource = ReplyResource {
            resource_type: crate::config::ReplayResourceType::Text,
            content: "你好".to_string(),
        };
        assert!(send_if_any(vec![resource], |_| Ok(false)).is_err());
    }

    #[test]
    fn joblist_response_detects_boss_code_37_risk_control() {
        let ok_resp = parse_joblist_response_str(
            r#"{"code":0,"message":"Success","zpData":{"hasMore":true,"jobList":[{"encryptJobId":"j1"}]}}"#,
        );
        assert!(ok_resp.risk_error().is_none());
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

        let other_err = parse_joblist_response_str(
            r#"{"code":1,"message":"登录态失效"}"#,
        );
        assert!(other_err.risk_error().unwrap().contains("code=1"));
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

        // City-only browse when query is empty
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

        // 推荐位岗位：无搜索词时不得用主搜索词回填，来源由 source_kind 承载
        let recommend =
            build_job_detail("job-rec", &job, &config, None, None, None, Some("recommend"));
        assert_eq!(recommend.source_kind.as_deref(), Some("recommend"));
        assert!(recommend.search_query.is_none());

        // 即使启用 enable_llm 且配置了模型，只要缺少提示词或未启用 LLM 槽位，仍应归因为 static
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
    fn boss_detail_and_chat_guard_redirects_classify_as_auth_expired_for_pause() {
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
        assert!(crate::rpa::run_flow::is_auth_expired_error(
            &login_err.to_string()
        ));
        assert!(crate::rpa::run_flow::is_auth_expired_error(
            &verify_err.to_string()
        ));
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

    #[test]
    fn drain_pending_packets_clears_stale_items_and_stops_on_empty_or_error() {
        let mut queue = std::collections::VecDeque::from([
            Ok::<Option<u8>, &'static str>(Some(1)),
            Ok(Some(2)),
            Ok(None),
            Ok(Some(3)),
        ]);
        let drained = drain_pending_packets(|| queue.pop_front().unwrap_or(Ok(None)));
        assert_eq!(drained, 2);
        assert_eq!(queue.len(), 1);

        let mut err_queue = std::collections::VecDeque::from([
            Ok::<Option<u8>, &'static str>(Some(1)),
            Err("disconnected"),
            Ok(Some(2)),
        ]);
        let drained_before_err =
            drain_pending_packets(|| err_queue.pop_front().unwrap_or(Ok(None)));
        assert_eq!(drained_before_err, 1);

        let mut calls = 0usize;
        let capped = drain_pending_packets(|| -> Result<Option<usize>, ()> {
            calls += 1;
            Ok(Some(calls))
        });
        assert_eq!(capped, MAX_DRAIN_MATCHING_PACKETS);
    }

    #[test]
    fn position_say_hello_reuses_single_listener_with_list_api_filter_and_drain() {
        let source = include_str!("position_say_hello.rs");
        let prod_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let fn_start = prod_code
            .find("pub async fn position_say_hello_on_page(")
            .expect("position_say_hello_on_page must exist");
        let fn_body = &prod_code[fn_start..];
        let fn_end = fn_body
            .find("\nfn ")
            .unwrap_or(fn_body.len());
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

    #[test]
    fn greet_confirm_click_script_scopes_to_visible_dialog_containers_and_unwraps_cdp_values() {
        let script = build_greet_confirm_click_script();
        for container in [
            ".greet-boss-container",
            ".greet-boss-dialog",
            ".dialog-container",
            "[role='dialog']",
        ] {
            assert!(
                script.contains(container),
                "missing dialog container selector: {container}"
            );
        }
        assert!(script.contains("container.querySelectorAll(\"a, button, span, div, p\")"));
        assert!(!script.contains("document.querySelectorAll(\"a, button, span, div, p\")"));

        let source = include_str!("position_say_hello.rs");
        let prod_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let detail_start = prod_code
            .find("fn detail_panel_contains_job(")
            .expect("detail_panel_contains_job must exist");
        let detail_end = prod_code[detail_start..]
            .find("\nfn ")
            .map(|offset| detail_start + offset)
            .unwrap_or(prod_code.len());
        let detail_body = &prod_code[detail_start..detail_end];
        assert!(detail_body.contains("eval_js_value("));
        assert!(!detail_body.contains("run_js_await("));

        let greet_start = prod_code
            .find("async fn handle_greet_on_work_tab(")
            .expect("handle_greet_on_work_tab must exist");
        let greet_end = prod_code[greet_start..]
            .find("\nfn ")
            .map(|offset| greet_start + offset)
            .unwrap_or(prod_code.len());
        let greet_body = &prod_code[greet_start..greet_end];
        assert!(greet_body.contains("eval_js_value(work_page, &click_script)"));
        assert!(!greet_body.contains("work_page.run_js_await(click_script)"));
    }
}
