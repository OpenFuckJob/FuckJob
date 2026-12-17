//! The two sites share selection policy and cleanup; their preview transports stay separate.
use std::{cell::RefCell, collections::{HashMap, HashSet}, time::{Duration, Instant}};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rust_drission::Page;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use crate::{agent::{AgentRunner, AgentTask, output, prompts}, config::AppRuntimeConfig, dao::{manual_review_dao, model::ManualReviewReason}, error::AppError, logger,
    rpa::{conversation::{self, ConversationContext, ResumeState}, run_flow::{current_job_task_id, is_job_task_stop_requested}}};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Candidate { pub index: usize, pub name: String, pub version: String }
#[derive(Deserialize)]
struct UiState { kind: String, candidates: Vec<Candidate> }
#[derive(Deserialize, PartialEq)]
struct Proof { conversation: String, cards: Vec<Value> }
thread_local! {
    // ponytail: one worker-local cache per task; no disk cache or signed URLs persisted.
    static CACHE: RefCell<(Option<String>, HashMap<String, String>)> = RefCell::new((None, HashMap::new()));
}
pub fn clear_task_cache() {
    CACHE.with(|cache| *cache.borrow_mut() = (None, HashMap::new()));
}

pub fn ui(page: &Page, expression: &str) -> Result<Value> {
    let source = include_str!("resume_ui.js").replace("export function ", "function ");
    let result = page.run_js_await(&format!("(() => {{\n{source}\nreturn {expression};\n}})()"))?;
    if result.get("subtype").and_then(Value::as_str) == Some("error") { bail!("附件页面脚本执行失败"); }
    Ok(result.get("value").cloned().unwrap_or(result))
}
fn state(page: &Page, platform: &str) -> Result<UiState> {
    serde_json::from_value(ui(page, &format!("readResumeUi(document, {})", json!(platform)))?).context("读取附件弹窗失败")
}
fn marked_click(page: &Page, platform: &str, action: &str, candidate: Option<&Candidate>) -> Result<bool> {
    let found = ui(page, &format!("markResumeUi(document, {}, {}, {})", json!(platform), json!(action), json!(candidate)))?.as_bool().unwrap_or(false);
    if found { page.click("[data-fj-resume-action='1']")?; }
    Ok(found)
}
pub fn cleanup(page: &Page, platform: &str) -> Result<()> {
    cleanup_inner(page, platform)
}
fn abort_on_security_blocked(platform: &str) -> Result<()> {
    crate::rpa::run_flow::request_current_job_task_stop();
    if !crate::notification::risk_alert_sent_recently(Duration::from_secs(5)) {
        crate::notification::notify_current(
            crate::notification::NotificationEvent::RiskAlert,
            format!("{platform} 检测到安全验证"),
            "页面出现安全验证，已暂停当前任务并保留验证页面，请在浏览器中完成验证",
        );
    }
    bail!("页面出现安全验证，已暂停当前任务并保留验证页面");
}

fn cleanup_inner(page: &Page, platform: &str) -> Result<()> {
    if ui(page, "resumeSecurityBlocked(document)")?.as_bool()==Some(true) {
        let _ = crate::browser::retain_task_tab(page);
        return abort_on_security_blocked(platform);
    }
    for action in ["close-preview", "close"] {
        if marked_click(page, platform, action, None)? {
            let end = Instant::now() + Duration::from_secs(3);
            loop {
                let kind = if action == "close-preview" { "preview" } else { "selection" };
                if ui(page, &format!("resumeDialog(document, {}) === null", json!(kind)))?.as_bool() == Some(true) { break; }
                if Instant::now() >= end { bail!("附件弹窗关闭超时，已暂停任务以免遮罩影响其他会话"); }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    if state(page, platform)?.kind != "none" || ui(page, "resumeDialog(document, 'preview') !== null || resumeMaskPresent(document)")?.as_bool() == Some(true) {
        bail!("附件弹窗仍在页面上，已暂停任务");
    }
    Ok(())
}
fn proof(page: &Page, platform: &str) -> Result<Proof> {
    Ok(serde_json::from_value(ui(page, &format!("resumeProof(document, {})", json!(platform)))?)?)
}
pub fn explicit_request(context: &ConversationContext) -> bool {
    context.resume_state == ResumeState::RequestedByPeer || context.last_received().is_some_and(|msg| {
        msg.text.contains("简历") && ["发", "给", "提供", "上传", "传", "想要", "要一份", "索要"].iter().any(|word| msg.text.contains(word))
        && !["不用", "不需要", "不要", "不合适", "不匹配", "已收到", "已经收到"].iter().any(|word| msg.text.contains(word))
    })
}
pub fn claims_delivery(text: &str) -> bool {
    text.contains("简历") && ["已发送", "已发", "发送了", "发过去了", "已投递", "已经发"]
        .iter().any(|phrase| text.contains(phrase))
}

/// A pending record is written before the irreversible click. A crash or timeout keeps it
/// pending so polling cannot resubmit the same conversation until the user resolves it.
pub async fn deliver(
    page: &Page,
    platform: &str,
    requested: Option<&str>,
    config: &AppRuntimeConfig,
    context: &ConversationContext,
) -> Result<bool> {
    if !explicit_request(context) {
        return Ok(false);
    }
    deliver_inner(page, platform, requested, config, context).await
}

/// 模型决策经 `reconcile` 批准为 `ReplyAndSendResume` 后的主动投递入口。
/// 与显式索要路径共用同一套附件选择、防重投锁与送达回执校验，但仅在 `Sendable` 状态下放行。
pub async fn deliver_proactive(
    page: &Page,
    platform: &str,
    requested: Option<&str>,
    config: &AppRuntimeConfig,
    context: &ConversationContext,
) -> Result<bool> {
    if context.resume_state != ResumeState::Sendable {
        return Ok(false);
    }
    deliver_inner(page, platform, requested, config, context).await
}

async fn deliver_inner(
    page: &Page,
    platform: &str,
    requested: Option<&str>,
    config: &AppRuntimeConfig,
    context: &ConversationContext,
) -> Result<bool> {
    if !config.replay_config.enable_auto_send_resume || config.replay_config.dry_run {
        return Ok(false);
    }
    if manual_review_dao::get(platform, &context.conversation_id)?
        .is_some_and(|held| held.reason == ManualReviewReason::ResumeDelivery)
    {
        logger::info("附件投递待办尚未处理，本轮保留，避免重复提交")?;
        return Ok(false);
    }
    cleanup(page, platform)?;
    let result = attempt(page, platform, requested, config, context).await;
    // Always finish cleanup before returning control to the outer conversation loop.
    cleanup(page, platform)?;
    match result {
        Ok(true) => {
            let _ = manual_review_dao::resolve(platform, &context.conversation_id);
            Ok(true)
        }
        Ok(false) => {
            hold(
                context,
                platform,
                "简历提交结果未确认，保留待办，禁止自动重投".into(),
            )?;
            Ok(false)
        }
        Err(error) => {
            logger::warning(format!("附件投递失败：{error}；已关闭本次弹窗"))?;
            hold(context, platform, error.to_string())?;
            Ok(false)
        }
    }
}
fn hold_with_notify(
    context: &ConversationContext,
    platform: &str,
    detail: String,
    notify: bool,
) -> Result<()> {
    let draft = conversation::review_draft(context.job.as_ref(), &context.messages);
    let title = if draft.job_name.is_empty() {
        format!("{platform} · {}", ManualReviewReason::ResumeDelivery.label())
    } else if draft.company_name.is_empty() {
        format!("{} · {}", draft.job_name, ManualReviewReason::ResumeDelivery.label())
    } else {
        format!("{} - {}", draft.company_name, draft.job_name)
    };
    let body = if draft.last_message.is_empty() {
        detail.clone()
    } else {
        format!("{detail}\n对方消息：{}", draft.last_message)
    };
    manual_review_dao::upsert(draft.to_request(
        platform,
        &context.conversation_id,
        ManualReviewReason::ResumeDelivery,
        detail,
    ))?;
    if notify {
        crate::notification::notify_current(
            crate::notification::NotificationEvent::ManualReview,
            title,
            body,
        );
    }
    Ok(())
}
fn hold(context: &ConversationContext, platform: &str, detail: String) -> Result<()> {
    hold_with_notify(context, platform, detail, true)
}

async fn attempt(page: &Page, platform: &str, requested: Option<&str>, config: &AppRuntimeConfig, context: &ConversationContext) -> Result<bool> {
    let before = proof(page, platform)?;
    if before.conversation.is_empty() { bail!("当前聊天对象标识缺失，待人工核对"); }
    if !marked_click(page, platform, "open", None)? { bail!("发简历入口未就绪"); }
    let end = Instant::now() + Duration::from_secs(8);
    let (chosen, confirm_only) = loop {
        let current = state(page, platform)?;
        if current.kind == "list" { break (choose(page, platform, requested, config, context, &current.candidates).await?, false); }
        if current.kind == "confirm" && platform == "boss" {
            // Read the actual attachment inventory on a task-owned page; chat history
            // file names are not an attachment inventory.
            let config = config.clone();
            let context = context.clone();
            let requested = requested.map(str::to_string);
            let chosen = crate::browser::with_new_tab(move |inventory| Box::pin(async move {
                inventory.get("https://www.zhipin.com/web/geek/resume")?;
                let end = Instant::now() + Duration::from_secs(8);
                let rows = loop {
                    let current = state(inventory, "boss")?;
                    if current.kind == "inventory" { break current.candidates; }
                    if Instant::now() >= end { bail!("BOSS 附件管理页加载超时"); }
                    std::thread::sleep(Duration::from_millis(100));
                };
                if rows.len()!=1 { bail!("简单确认框与附件数量不一致，待人工确认"); }
                choose(inventory, "boss", requested.as_deref(), &config, &context, &rows).await
            })).await?;
            break (chosen, true);
        }
        if current.kind == "confirm" { bail!("单附件确认框未展示附件身份，待人工核对附件列表"); }
        if Instant::now() >= end { bail!("附件列表加载超时"); }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !confirm_only && !marked_click(page, platform, "select", Some(&chosen))? { bail!("附件列表已变化，选中失败"); }
    // Controlled components update the submit button asynchronously.
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        if is_job_task_stop_requested() { bail!("任务已停止"); }
        if proof(page, platform)?.conversation != before.conversation { bail!("聊天对象已变化，已取消附件提交"); }
        let expression = if confirm_only { format!("resumeSubmitReady(document, {})",json!(platform)) }
            else {format!("resumeSelectionReady(document, {}, {})", json!(platform),json!(chosen))};
        let ready = ui(page, &expression)?.as_bool().unwrap_or(false);
        if ready { break; }
        if Instant::now() >= end { bail!("附件发送按钮未启用"); }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Persist before clicking; a missing record must stop the submission.
    hold_with_notify(context, platform, format!("附件「{}」正在提交，结果未确认前禁止重投", chosen.name), false)?;
    if !marked_click(page, platform, "submit", None)? { bail!("附件提交按钮已变化"); }
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let after = proof(page, platform)?;
        if confirmed(&before, &after, platform, &chosen.name) { logger::info(format!("附件「{}」已由新会话卡片确认发送", chosen.name))?; return Ok(true); }
        if after.conversation != before.conversation { return Ok(false); }
        if Instant::now() >= end { return Ok(false); }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn resolve_deterministic_choice(
    platform: &str,
    requested: Option<&str>,
    config: &AppRuntimeConfig,
    context: &ConversationContext,
    candidates: &[Candidate],
) -> Result<Option<(Candidate, bool)>> {
    if let Some(routed) = context.job.as_ref().and_then(|job| {
        config
            .resume_config
            .resolve_routed_resume_name(platform, &job.title, &job.detail)
    }) {
        if let Some(candidate) = exact_choice(candidates, Some(routed))? {
            return Ok(Some((candidate, true)));
        }
    }
    Ok(exact_choice(candidates, requested)?.map(|candidate| (candidate, false)))
}

async fn choose(page: &Page, platform: &str, requested: Option<&str>, config: &AppRuntimeConfig,
    context: &ConversationContext, candidates: &[Candidate]) -> Result<Candidate> {
    if let Some((candidate, from_rule)) =
        resolve_deterministic_choice(platform, requested, config, context, candidates)?
    {
        if from_rule {
            logger::info(format!("命中简历路由规则，选定附件「{}」", candidate.name))?;
        }
        return Ok(candidate);
    }
    logger::info("指定附件名称未匹配或未填写，正在读取附件预览进行岗位匹配")?;
    let job = context.job.as_ref().filter(|job| !job.title.trim().is_empty() && !job.detail.trim().is_empty())
        .context("缺少可靠关联的岗位职责，预览匹配待人工核对")?;
    let mut contents = Vec::new();
    for candidate in candidates {
        if is_job_task_stop_requested() { bail!("任务已停止"); }
        contents.push(read_preview(page, platform, candidate)?);
    }
    let task = SelectionTask { job: format!("{}\n{}", job.title, job.detail), candidates, contents: &contents };
    let decision = AgentRunner::new(config).with_cancel(is_job_task_stop_requested).run(&task).await?;
    validate_selection(candidates, &decision.output)?;
    candidates.iter().find(|row| row.index == decision.output.index).cloned().context("匹配结果不在附件列表内")
}

fn exact_choice(rows: &[Candidate], requested: Option<&str>) -> Result<Option<Candidate>> {
    if rows.is_empty() || rows.iter().any(|row| row.name.is_empty()) { bail!("附件列表为空或名称缺失"); }
    if let Some(name) = requested.map(str::trim).filter(|name| !name.is_empty()) {
        let matches: Vec<_> = rows.iter().filter(|row| row.name == name).collect();
        if matches.len() == 1 { return Ok(Some(matches[0].clone())); }
        if matches.len() > 1 { bail!("指定附件名称重复，待人工确认"); }
        // A typo, including a wrong extension, deliberately falls back to preview matching.
        return Ok(None);
    }
    Ok((rows.len() == 1).then(|| rows[0].clone()))
}
fn confirmed(before: &Proof, after: &Proof, platform: &str, name: &str) -> bool {
    if before.conversation != after.conversation { return false; }
    after.cards.iter().enumerate().any(|(index, card)| {
        let old_count = before.cards.iter().filter(|old| *old == card).count();
        let new_count = after.cards[..=index].iter().filter(|new| *new == card).count();
        // BOSS can abbreviate the filename in its outgoing delivery receipt. The
        // exact selected row was verified before submission, so this *new* receipt
        // in the unchanged conversation is also proof; an old receipt is not.
        new_count > old_count && (platform == "liepin" || card.get("text").and_then(Value::as_str)
            .is_some_and(|text| text.contains(name) || (text.contains("您的附件简历") && text.contains("已发送给Boss"))))
    })
}

fn read_preview(page: &Page, platform: &str, candidate: &Candidate) -> Result<String> {
    let task = current_job_task_id();
    let key = format!("{platform}:{}:{}", candidate.name, candidate.version);
    if let Some(text) = CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0 != task || task.is_none() { cache.0 = task.clone(); cache.1.clear(); }
        cache.1.get(&key).cloned()
    }) { return Ok(text); }
    let before_targets = page.run_cdp("Target.getTargets", None)?;
    let ids: HashSet<String> = before_targets["targetInfos"].as_array().into_iter().flatten()
        .filter_map(|target| target["targetId"].as_str().map(str::to_string)).collect();
    if !marked_click(page, platform, "preview", Some(candidate))? { bail!("附件预览入口未就绪"); }
    let mut owned_target = None;
    let result = (|| -> Result<String> {
        let end = Instant::now() + Duration::from_secs(8);
        let url = loop {
            if platform == "boss" {
                let value = page.run_js_await("Array.from(document.querySelectorAll('iframe')).map(el => el.src).find(src => src.includes('/bzl-office/pdf-viewer')) || ''")?;
                let src = value.get("value").and_then(Value::as_str).unwrap_or_default();
                if !src.is_empty() { break src.to_string(); }
            } else {
                let targets = page.run_cdp("Target.getTargets", None)?;
                if let Some(target) = targets["targetInfos"].as_array().into_iter().flatten().find(|target| {
                    target["targetId"].as_str().is_some_and(|id| !ids.contains(id))
                        && target["openerId"].as_str() == Some(page.tab_id())
                }) {
                    owned_target = target["targetId"].as_str().map(str::to_string);
                    if let Some(url) = target["url"].as_str().filter(|url|url.starts_with("https://wow.liepin.com/")) {
                        break url.to_string();
                    }
                }
            }
            if Instant::now() >= end { bail!("附件预览未加载，正文未读取"); }
            std::thread::sleep(Duration::from_millis(100));
        };
        let url_json = json!(url);
        let expression = format!(r#"(async () => {{
            const preview = new URL({url_json}, location.href);
            const source = preview.searchParams.get({key});
            if (!source) throw new Error('missing preview source');
            const url = new URL(source, location.href);
            if ({boss} ? url.origin !== location.origin : url.hostname !== 'tdoss.liepin.com') throw new Error('unexpected preview origin');
            const response = await fetch(url.href, {{ credentials: {credentials}, signal: AbortSignal.timeout(8000) }});
            if (!response.ok) throw new Error('preview fetch failed');
            const bytes = new Uint8Array(await response.arrayBuffer());
            if (bytes.length > 8 * 1024 * 1024) throw new Error('preview exceeds 8 MiB');
            let result = ''; for (let i = 0; i < bytes.length; i += 8192) result += String.fromCharCode(...bytes.subarray(i, i + 8192));
            return btoa(result);
        }})()"#, key=json!(if platform=="boss" {"url"} else {"file"}), boss=platform=="boss", credentials=json!(if platform=="boss" {"same-origin"} else {"omit"}));
        let value = page.run_js_await(&expression)?;
        let encoded = value.get("value").and_then(Value::as_str).context("预览正文读取失败")?;
        let bytes = STANDARD.decode(encoded).context("预览文件读取失败")?;
        let text = kreuzberg::pdf::text::extract_text_from_pdf(&bytes).map_err(|_| anyhow::anyhow!("预览 PDF 正文解析失败"))?;
        if text.trim().is_empty() { bail!("预览未包含可读取文字"); }
        Ok(text)
    })();
    if let Some(target_id) = owned_target {
        let close = page.run_cdp("Target.closeTarget", Some(json!({"targetId":target_id})));
        if close.as_ref().ok().and_then(|value|value["success"].as_bool()) != Some(true) {
            crate::rpa::run_flow::request_current_job_task_stop();
            bail!("附件预览标签页关闭失败，已暂停当前任务");
        }
    }
    if platform == "boss" { marked_click(page, platform, "close-preview", None)?;
        let end=Instant::now()+Duration::from_secs(3);
        while ui(page,"resumeDialog(document, 'preview') !== null")?.as_bool()==Some(true) {
            if Instant::now()>=end { bail!("附件预览关闭失败"); } std::thread::sleep(Duration::from_millis(100));
        }
    }
    let text = result?;
    if task.is_some() && !candidate.version.is_empty() { CACHE.with(|cache| { cache.borrow_mut().1.insert(key, text.clone()); }); }
    Ok(text)
}

const SELECTION_ATTACHMENT_MAX_CHARS: usize = 2_500;

#[derive(Deserialize)]
struct Selection { index: usize, confidence: u8 }
struct SelectionTask<'a> { job: String, candidates: &'a [Candidate], contents: &'a [String] }
impl AgentTask for SelectionTask<'_> {
    type Output = Selection;
    fn name(&self) -> &'static str { "附件简历匹配" }
    fn prompt_template(&self) -> Result<String, AppError> { Ok(prompts::with_shared(prompts::RESUME_SELECTION)) }
    fn params(&self) -> Result<Value, AppError> { Ok(json!({"job_description":self.job.chars().take(8000).collect::<String>(),"resume":self.candidates.iter().zip(self.contents).map(|(row,content)|json!({"index":row.index,"content":content.chars().take(SELECTION_ATTACHMENT_MAX_CHARS).collect::<String>()})).collect::<Vec<_>>()})) }
    fn parse(&self, raw: &str) -> std::result::Result<Selection, String> { output::extract_and_parse_json::<Selection>(raw).map_err(|_| "附件匹配结果格式错误".into()) }
    fn validate(&self, output: &Selection) -> std::result::Result<(), String> { validate_selection(self.candidates,output).map_err(|error| error.to_string()) }
    fn max_rounds(&self) -> u32 { 1 }
    fn temperature(&self) -> Option<f64> { Some(0.1) }
    fn max_tokens(&self) -> Option<u64> { Some(512) }
}
fn validate_selection(rows: &[Candidate], output: &Selection) -> Result<()> {
    if output.confidence<80 || output.confidence>100 || !rows.iter().any(|row|row.index==output.index) { bail!("附件匹配结果置信度不足或超出候选范围"); } Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_prompt_supplies_actual_job_and_preview_content() {
        let rows=vec![Candidate{index:0,name:"附件.docx".into(),version:"v1".into()}];
        let contents=vec!["JUnit5 自动化项目实际经历".into()];
        let task=SelectionTask{job:"测试开发职责与要求".into(),candidates:&rows,contents:&contents};
        let prompt=task.build_prompt().unwrap();
        assert!(prompt.contains("测试开发职责与要求"));
        assert!(prompt.contains("JUnit5 自动化项目实际经历"));
        assert!(prompt.contains(prompts::NO_INJECTION));
        assert!(prompt.contains(prompts::JSON_ONLY));
        assert!(!prompt.contains("{{__"));
        assert!(!prompt.contains("{{job}}"));
        assert_eq!(task.temperature(), Some(0.1));
        assert_eq!(task.max_tokens(), Some(512));

        // 超长附件正文按 2500 字上限截断控本
        let long_content = "简".repeat(12_000);
        let long_contents = vec![long_content];
        let long_task = SelectionTask { job: "后端".into(), candidates: &rows, contents: &long_contents };
        let params = long_task.params().unwrap();
        let clipped = params["resume"][0]["content"].as_str().unwrap();
        assert_eq!(clipped.chars().count(), SELECTION_ATTACHMENT_MAX_CHARS);
    }
    #[test]
    fn typo_requires_preview_even_for_a_single_attachment() {
        let rows=vec![Candidate{index:0,name:"测试.docx".into(),version:"v1".into()}];
        assert_eq!(exact_choice(&rows,Some("测试.pdf")).unwrap(),None);
        assert_eq!(exact_choice(&rows,None).unwrap(),Some(rows[0].clone()));
        assert_eq!(exact_choice(&rows,Some(" 测试.docx ")).unwrap(),Some(rows[0].clone()));
    }
    #[test]
    fn duplicate_names_and_invalid_model_choices_stop_selection() {
        let row=Candidate{index:0,name:"简历.pdf".into(),version:"v1".into()};
        let rows=vec![row.clone(),row];
        assert!(exact_choice(&rows,Some("简历.pdf")).is_err());
        assert!(validate_selection(&rows,&Selection{index:0,confidence:79}).is_err());
        assert!(validate_selection(&rows,&Selection{index:3,confidence:95}).is_err());
    }
    #[test]
    fn historical_cards_and_changed_conversation_do_not_confirm_delivery() {
        let card=json!({"text":"测试.docx 点击预览附件简历"});
        let before=Proof{conversation:"A".into(),cards:vec![card.clone()]};
        assert!(!confirmed(&before,&before,"boss","测试.docx"));
        let after=Proof{conversation:"A".into(),cards:vec![card.clone(),card.clone()]};
        assert!(confirmed(&before,&after,"boss","测试.docx"));
        assert!(!confirmed(&before,&Proof{conversation:"B".into(),cards:vec![card]},"boss","测试.docx"));
        let receipt=Proof{conversation:"A".into(),cards:vec![json!({"text":"您的附件简历 测试... 已发送给Boss"})]};
        assert!(confirmed(&before,&receipt,"boss","测试.docx"));
    }

    #[test]
    fn routing_rule_overrides_platform_default_and_falls_back_when_absent() {
        use crate::{
            config::{default_app_config, ResumeRoutingRule, ResumeRoutingTarget},
            dao::model::JobDetail,
            rpa::run_flow::PlatformKind,
        };

        let mut config = default_app_config();
        config.resume_config.attachment_routing_rules = vec![
            ResumeRoutingRule {
                id: "route-ai".into(),
                name: "AI Agent 专项".into(),
                enabled: true,
                keywords: vec!["agent".into(), "llm".into()],
                match_target: ResumeRoutingTarget::Title,
                platform: Some("boss".into()),
                target_resume_name: "AI算法简历.pdf".into(),
            },
            ResumeRoutingRule {
                id: "route-missing".into(),
                name: "不存在的附件".into(),
                enabled: true,
                keywords: vec!["kubernetes".into()],
                match_target: ResumeRoutingTarget::Jd,
                platform: None,
                target_resume_name: "未上传简历.pdf".into(),
            },
        ];

        let candidates = vec![
            Candidate { index: 0, name: "通用后端简历.pdf".into(), version: "v1".into() },
            Candidate { index: 1, name: "AI算法简历.pdf".into(), version: "v2".into() },
        ];

        let make_context = |title: &str, detail: &str| ConversationContext {
            platform: PlatformKind::Boss,
            conversation_id: "conv-1".into(),
            job: Some(
                serde_json::from_value::<JobDetail>(json!({
                    "id": "boss-1",
                    "platform": "boss",
                    "title": title,
                    "company_name": "星辰科技",
                    "detail": detail,
                    "salary": "30-45K",
                    "location": "上海",
                    "is_reply": true,
                    "is_send_resume": false,
                    "created_at": "2026-12-03 10:00:00",
                    "resume_sent_at": null,
                    "updated_at": "2026-12-03 10:00:00"
                }))
                .unwrap(),
            ),
            messages: Vec::new(),
            resume_state: ResumeState::RequestedByPeer,
            auto_replies_in_window: 0,
        };

        // Routing rule overrides platform default `requested` without reading previews or calling LLM
        let ctx_ai = make_context("AI Agent 开发工程师", "负责多智能体编排");
        let picked = resolve_deterministic_choice(
            "boss",
            Some("通用后端简历.pdf"),
            &config,
            &ctx_ai,
            &candidates,
        )
        .unwrap();
        assert_eq!(picked, Some((candidates[1].clone(), true)));

        // Platform mismatch skips boss-only rule and falls back to `requested`
        let liepin_picked = resolve_deterministic_choice(
            "liepin",
            Some("通用后端简历.pdf"),
            &config,
            &ctx_ai,
            &candidates,
        )
        .unwrap();
        assert_eq!(liepin_picked, Some((candidates[0].clone(), false)));

        // Routed target absent from candidates falls back cleanly to `requested`
        let ctx_k8s = make_context("基础设施工程师", "熟悉 Kubernetes 集群运维");
        let fallback = resolve_deterministic_choice(
            "boss",
            Some("通用后端简历.pdf"),
            &config,
            &ctx_k8s,
            &candidates,
        )
        .unwrap();
        assert_eq!(fallback, Some((candidates[0].clone(), false)));

        // Neither routed nor requested matches among multiple candidates -> None (defer to preview/LLM)
        let deferred = resolve_deterministic_choice(
            "boss",
            None,
            &config,
            &ctx_k8s,
            &candidates,
        )
        .unwrap();
        assert_eq!(deferred, None);
    }

    #[test]
    fn security_blocked_cleanup_requests_current_task_stop_and_returns_fatal_risk_error() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let cancelled = Arc::new(AtomicBool::new(false));
        let _guard = crate::rpa::run_flow::enter_job_task_context(
            "test-resume-security-stop".into(),
            Arc::clone(&cancelled),
        );
        assert!(!is_job_task_stop_requested());

        let err = abort_on_security_blocked("boss").expect_err("security block must return error");
        assert!(
            cancelled.load(Ordering::SeqCst),
            "abort_on_security_blocked must stop the current worker so polling cannot re-enter"
        );
        assert!(is_job_task_stop_requested());
        assert!(crate::rpa::run_flow::is_fatal_risk_or_auth_error(
            &err.to_string()
        ));
        assert!(crate::rpa::run_flow::should_abort_reply_round(&err));
    }
}
