//! 猎聘页面的 DOM 操作、JS 筛选/抓卡/滚动脚本、请求记录器与发送脚本拼装。

use std::time::{Duration, Instant};

use rust_drission::Page;

use crate::{config::AppRuntimeConfig, logger, rpa::common::RpaJob};

use super::parser::{
    candidate_to_rpa_job, is_liepin_login_url, job_card_selectors, resolve_liepin_filter_for,
    resume_delivery_label_confirmed, LiepinJobCandidate,
};

/// 聊天窗可能还在加载，这些超时只是异常上限，元素一就绪就立刻继续
pub(super) const INPUT_READY_TIMEOUT_MS: u32 = 15000;
pub(super) const SEND_BUTTON_READY_TIMEOUT_MS: u32 = 15000;
pub(super) const INPUT_CLEARED_TIMEOUT_MS: u32 = 8000;
pub(super) const CHAT_INPUT_MARKER_SELECTOR: &str = "[data-fj-liepin-chat-input='1']";
pub(super) const LIEPIN_CONTACT_ENTRY_SELECTORS: &[&str] = &[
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
pub(super) const LIEPIN_EXTERNAL_APPLY_SELECTOR: &str = "a[data-selector='apply-ats']";

/// 可点击元素的等待上限。慢网络下聊天入口渲染得晚，
/// 扫一遍就判死会让整个岗位白跑（含已花掉的 AI 复核）。
const CLICKABLE_READY_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) fn liepin_login_redirect_present(page: &Page) -> bool {
    page.url()
        .ok()
        .is_some_and(|url| is_liepin_login_url(&url))
}

/// 安全验证出现时不能继续滚动、访问详情页或重试发送。保留页面让用户自行验证。
pub(super) fn liepin_security_challenge_present(page: &Page) -> Result<bool, anyhow::Error> {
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
    Ok(value
        .get("value")
        .and_then(|value| value.as_bool())
        .or_else(|| value.as_bool())
        .unwrap_or(false))
}

pub(super) fn apply_liepin_filters_for(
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

#[cfg(test)]
fn build_apply_liepin_filter_script(config: &AppRuntimeConfig) -> String {
    build_apply_liepin_filter_script_for(config, config.job_filter_config.city)
}

pub(super) fn build_apply_liepin_filter_script_for(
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

pub(super) fn collect_jobs(page: &Page) -> Result<Vec<RpaJob>, anyhow::Error> {
    let value = page.run_js_await(&build_collect_jobs_script())?;
    let raw = value.get("value").cloned().unwrap_or(value);
    let candidates = serde_json::from_value::<Vec<LiepinJobCandidate>>(raw)?;

    Ok(candidates
        .into_iter()
        .filter_map(candidate_to_rpa_job)
        .collect())
}

pub(super) fn build_collect_jobs_script() -> String {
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
pub(super) struct ImageDelivery {
    /// 文件已传到 file.liepin.com
    pub(super) uploaded: bool,
    /// 已经通过 IM 接口发成消息。只上传不发送是实测出现过的失败形态
    pub(super) sent: bool,
    /// 是否补点过发送按钮
    pub(super) clicked: bool,
    pub(super) waited_ms: i64,
    /// 判定失败时把期间的 POST 请求带回来，接口改版时能直接看出新地址
    pub(super) seen: Vec<String>,
}

/// 轮询请求记录，直到图片既传上去、又发成了消息。
pub(super) fn wait_for_image_delivery(page: &Page, since: f64) -> Result<ImageDelivery, anyhow::Error> {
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

pub(super) fn build_wait_image_delivery_script(since: f64) -> String {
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

pub(super) fn is_external_apply_only(page: &Page) -> Result<bool, anyhow::Error> {
    for selector in LIEPIN_CONTACT_ENTRY_SELECTORS {
        if page.ele(selector)?.is_some() {
            return Ok(false);
        }
    }
    Ok(page.ele(LIEPIN_EXTERNAL_APPLY_SELECTOR)?.is_some())
}

fn liepin_send_script_source() -> String {
    include_str!("../../send_text.js")
        .replace("export { markLiepinChatInput, runLiepinSend };", "")
}

pub(super) fn build_mark_chat_input_script() -> String {
    let mut script = String::from("(() => {\n");
    script.push_str(&liepin_send_script_source());
    script.push_str("\nreturn markLiepinChatInput(document);\n})()");
    script
}

pub(super) fn build_send_text_script(text: &str) -> String {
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

pub(super) fn scroll_next(page: &Page) -> Result<bool, anyhow::Error> {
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

pub(super) fn text_from_first(page: &Page, selectors: &[&str]) -> Result<String, anyhow::Error> {
    for selector in selectors {
        if let Some(ele) = page.ele(selector)? {
            return Ok(ele.text_content()?);
        }
    }
    Ok(String::new())
}

pub(super) fn confirm_resume_delivery(page: &Page) -> Result<bool, anyhow::Error> {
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

pub(super) fn click_first<'a>(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_app_config;
    use super::super::parser::format_seen_requests;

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
    fn generated_send_scripts_are_scoped_independently() {
        let mark = build_mark_chat_input_script();
        let send = build_send_text_script("你好");

        assert!(mark.trim_start().starts_with("(() => {"));
        assert!(mark.trim_end().ends_with("})()"));
        assert!(send.trim_start().starts_with("(async () => {"));
        assert!(send.trim_end().ends_with("})()"));
    }

    #[test]
    fn contact_entry_selectors_prefer_chat_and_exclude_external_apply() {
        assert_eq!(LIEPIN_CONTACT_ENTRY_SELECTORS[0], "a[data-selector='chat-chat']");
        assert_eq!(LIEPIN_CONTACT_ENTRY_SELECTORS[1], "a.btn-chat");
        assert!(LIEPIN_CONTACT_ENTRY_SELECTORS.contains(&"a[data-selector='apply-job']"));
        assert_eq!(LIEPIN_EXTERNAL_APPLY_SELECTOR, "a[data-selector='apply-ats']");
    }

    #[test]
    fn collect_jobs_script_uses_real_liepin_card_container() {
        let script = build_collect_jobs_script();

        assert!(script.contains("c_pc_search_job_listcard"));
        assert!(script.contains("job-card-pc-container"));
        assert!(script.contains("a[href*='/job/'], a[href*='/a/']"));
    }

    #[test]
    fn delivery_is_confirmed_by_the_real_liepin_endpoints() {
        let script = build_wait_image_delivery_script(1234.5);

        assert!(script.contains("const since = 1234.5"));
        assert!(script.contains("item.status >= 200 && item.status < 300"));
        assert!(script.contains(r"/\/upload\/|file\.liepin\.com/i"));
        assert!(script.contains(r"/chat\.send-push|chat\.send|send-push/i"));
    }

    #[test]
    fn uploaded_but_unsent_image_is_a_failure_not_a_success() {
        let script = build_wait_image_delivery_script(0.0);

        assert!(script.contains("uploaded: true, sent: true"));
        assert!(script.contains("sent: false"));
        assert!(script.contains("clicked = clickSendIfEnabled()"));
    }

    #[test]
    fn missing_delivery_reports_the_post_requests_it_saw() {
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
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT.contains("if (!window.__fjRecorderInstalled)"));
        assert!(INSTALL_REQUEST_RECORDER_SCRIPT.contains("return { now: performance.now() }"));
    }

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
    fn send_text_script_includes_daily_cap_detection() {
        let script = build_send_text_script("你好");
        assert!(script.contains("DAILY_CAP_RE"));
        assert!(script.contains("reason: \"daily_cap\""));
    }
}
