//! 猎聘岗位详情页打招呼、文本/图片资源发送与风控弹窗拦截执行流。

use std::path::Path;

use rust_drission::{utils::sleep_random_ms, ChromiumPage, Page};

use crate::{
    auto_analysis, browser,
    config::{AnalysisTrigger, AppRuntimeConfig, ReplayResourceType, ReplyResource},
    llm::JobSemanticMatch,
    logger,
    rpa::{
        common::{record_decision_audit, upload_image_to_file_input, AuditJobRef, RpaJob},
        conversation::SendVerdict,
        error::RpaFlowError,
        greet::{
            apply_greet_variant, build_greet_resources, pick_greet_variant_for_runtime,
            resolve_sent_variant_name,
        },
        human_input,
        run_flow::{is_fatal_risk_or_auth_error, is_job_task_stop_requested},
    },
    verify,
};

use super::{
    dom::{
        build_mark_chat_input_script, build_send_text_script, click_first, confirm_resume_delivery,
        install_request_recorder, is_external_apply_only, liepin_login_redirect_present,
        liepin_security_challenge_present, text_from_first, wait_for_image_delivery,
        CHAT_INPUT_MARKER_SELECTOR, LIEPIN_CONTACT_ENTRY_SELECTORS,
    },
    parser::{
        build_job_detail, classify_liepin_blocked_modal, entry_sends_resume,
        format_liepin_blocked_modal_error, format_seen_requests, is_liepin_daily_cap_text,
        report_liepin_auth_expired, save_job_detail, unwrap_runtime_value, GreetOutcome,
    },
};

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

pub(super) async fn greet_job(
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
                return Err(RpaFlowError::risk_verification("猎聘安全验证"));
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

            let (resume_sent, greet_variant_name) =
                match build_greet_resources(&effective_config, &job).await? {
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
                            if is_fatal_risk_or_auth_error(&error) {
                                let _ = browser::retain_task_tab(page);
                                retain_for_challenge = true;
                            }
                            return Err(error);
                        }
                        let resume_sent = confirm_resume_delivery(page)?;
                        if !resume_sent {
                            logger::warning(
                                "猎聘消息已发送，但尚未确认简历投递，保留简历未投递状态",
                            )?;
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

    let since = install_request_recorder(page)?;
    let outcome = upload_image_to_file_input(page, path, LIEPIN_IMAGE_INPUT_SELECTORS)?;
    if !outcome.success {
        return Err(anyhow::anyhow!("找不到图片上传入口（{}）", outcome.message));
    }

    let delivery = wait_for_image_delivery(page, since)?;
    if !delivery.uploaded {
        return Err(anyhow::anyhow!(
            "{} 秒内没有观察到图片上传请求{}",
            delivery.waited_ms / 1000,
            format_seen_requests(&delivery.seen)
        ));
    }
    if !delivery.sent {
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
        return Err(RpaFlowError::platform_daily_cap(format!(
            "猎聘今日沟通已达上限，已冻结今日投递{}",
            if detail.trim().is_empty() {
                String::new()
            } else {
                format!("（{}）", detail.trim())
            }
        )));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_is_generated_before_opening_the_chat_window() {
        let source = include_str!("greet.rs");
        let decision = source.find("match build_greet_resources").unwrap();
        let click = source[decision..].find("click_first").unwrap() + decision;

        assert!(decision < click);
    }

    #[test]
    fn send_text_resource_checks_stop_after_human_input() {
        let source = include_str!("greet.rs");
        let start = source.find("fn send_text_resource").unwrap();
        let end = source[start..].find("#[cfg(test)]").unwrap() + start;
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
        let source = include_str!("greet.rs");
        let start = source.find("async fn greet_job").unwrap();
        let end = source[start..].find("pub(crate) fn send_resources").unwrap() + start;
        let body = &source[start..end];
        assert!(!body.contains("Page.bringToFront"));
        assert!(!body.contains("Target.activateTarget"));
        assert!(body.contains("browser::ScopedTab::new"));
    }

    #[test]
    fn image_input_selectors_match_liepin_ant_im_upload_instead_of_accept_image() {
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
}
