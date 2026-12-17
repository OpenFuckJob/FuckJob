//! BOSS 岗位详情页建联、确认弹窗处理与聊天页发送开场白执行流。

use std::time::Duration;

use rust_drission::{utils::sleep_random_ms, ChromiumPage, Page};

use crate::{
    auto_analysis, browser,
    config::{AnalysisTrigger, AppRuntimeConfig, ReplyResource},
    llm::JobSemanticMatch,
    logger,
    rpa::{
        boss::{handler::send_messages, model::GreetJob},
        common::{eval_js_value, record_decision_audit, AuditJobRef},
        conversation::SendVerdict,
        error::RpaFlowError,
        greet::{
            apply_greet_variant, build_greet_resources, pick_greet_variant_for_runtime,
            resolve_sent_variant_name,
        },
        human_input,
        run_flow::{is_fatal_risk_or_auth_error, is_job_task_stop_requested},
    },
};

use super::{
    dom::{
        build_greet_confirm_click_script, chat_wait_error, detect_boss_daily_cap_dialog,
        detect_boss_guard_on_page, detect_boss_guard_url_on_page, GREET_BUTTON_SELECTOR,
        GREET_CONFIRM_SELECTOR,
    },
    parser::{
        classify_boss_guard_url, format_boss_guard_error, greet_button_matches_job,
        is_chat_page_url, is_greet_success_dialog_text, save_job_detail, valid_chat_redirect_url,
        work_tab_navigation_url,
    },
};

pub(super) async fn handle_greet(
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
        if is_fatal_risk_or_auth_error(err) {
            work_tab.retain();
        }
    }
    result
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
            return Err(RpaFlowError::platform_daily_cap(format!(
                "BOSS 今日沟通人数已达上限，已冻结今日投递（页面提示：{cap_detail}）"
            )));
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
        return Err(RpaFlowError::platform_daily_cap(format!(
            "BOSS 今日沟通人数已达上限，已冻结今日投递（页面提示：{cap_detail}）"
        )));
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
        if is_fatal_risk_or_auth_error(err) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn handle_greet_on_work_tab_unwraps_cdp_values_via_eval_js_value() {
        let source = include_str!("greet.rs");
        let prod_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let greet_start = prod_code
            .find("async fn handle_greet_on_work_tab(")
            .expect("handle_greet_on_work_tab must exist");
        let greet_end = prod_code[greet_start..]
            .find("\nasync fn handle_send_message_on_chat_page(")
            .map(|offset| greet_start + offset)
            .unwrap_or(prod_code.len());
        let greet_body = &prod_code[greet_start..greet_end];
        assert!(greet_body.contains("eval_js_value(work_page, &click_script)"));
        assert!(!greet_body.contains("work_page.run_js_await(click_script)"));
    }
}
