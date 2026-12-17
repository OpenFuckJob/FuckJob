//! BOSS 岗位列表/详情页的 DOM 读取、JS 滚动探测、弹窗识别与监听包排空辅助。

use std::time::{Duration, Instant};

use rust_drission::{utils::sleep_random_ms, Element, Listener, Page};
use serde_json::Value;

use crate::rpa::{common::eval_js_value, error::RpaFlowError, human_input};

use super::parser::{
    classify_boss_guard, classify_boss_guard_url, extract_recruiter_active_text,
    format_boss_guard_error, is_boss_daily_cap_text, is_headhunter_tag_alt,
};

/// 单次排空积压监听包的最大匹配条数，防止极端高频页面请求导致循环不收敛
pub(super) const MAX_DRAIN_MATCHING_PACKETS: usize = 64;
/// 点击岗位后等待详情面板刷新为新内容的上限
pub(super) const JOB_DETAIL_REFRESH_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) const GREET_BUTTON_SELECTOR: &str = "a.op-btn.op-btn-chat, a.btn.btn-startchat";
pub(super) const GREET_CONFIRM_SELECTOR: &str = "span.btn.btn-sure[ka=\"dialog_confirm\"], \
    .chat-block-container .sure-btn, .greet-boss-container .sure-btn";
pub(super) const GREET_CONFIRM_DIALOG_CONTAINERS: &str =
    ".greet-boss-container, .greet-boss-dialog, .chat-block-container, .dialog-container, [role='dialog']";

pub(super) fn drain_pending_packets<T, E, F>(mut next_packet: F) -> usize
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

pub(super) fn drain_listener_packets(listener: &Listener) -> usize {
    drain_pending_packets(|| listener.try_recv())
}

pub(super) fn detect_boss_guard_url_on_page(page: &Page, stage: &str) -> Option<anyhow::Error> {
    let current_url = page.url().unwrap_or_default();
    let kind = classify_boss_guard_url(&current_url)?;
    Some(format_boss_guard_error(stage, kind, &current_url))
}

pub(super) fn detect_boss_guard_on_page(page: &Page, stage: &str) -> Option<anyhow::Error> {
    let current_url = page.url().unwrap_or_default();
    let page_text = page_text_snippet(page);
    let kind = classify_boss_guard(&current_url, &page_text)?;
    Some(format_boss_guard_error(stage, kind, &current_url))
}

/// 抓取页面可见文本片段，仅用于超时诊断，失败时返回空串
pub(super) fn page_text_snippet(page: &Page) -> String {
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

pub(super) fn read_detail_text(page: &Page) -> Result<String, anyhow::Error> {
    if let Some(element) = page.ele(".job-detail-body")? {
        return Ok(element.text_content()?);
    }
    Ok(String::new())
}

pub(super) fn wait_for_new_detail_text(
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

pub(super) fn detail_panel_contains_job(page: &Page, job_id: &str) -> Result<bool, anyhow::Error> {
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

pub(super) fn is_headhunter_job_card(job_card_ele: &Element) -> Result<bool, anyhow::Error> {
    for tag_icon in job_card_ele.elements(".job-tag-icon")? {
        if is_headhunter_tag_alt(&tag_icon.attr("alt").unwrap_or_default()) {
            return Ok(true);
        }
    }

    Ok(false)
}

pub(super) fn read_card_recruiter_active_time(
    job_card_ele: &Element,
) -> Result<Option<String>, anyhow::Error> {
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

pub(super) fn read_recruiter_active_time(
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

pub(super) fn recruiter_detail_scope_selectors() -> &'static [&'static str] {
    &[
        ".job-detail-box .job-boss-info",
        ".job-detail-container .job-boss-info",
        ".job-detail-op .job-boss-info",
        ".job-boss-info",
    ]
}

pub(super) fn build_greet_confirm_click_script() -> String {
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

pub(super) fn detect_boss_daily_cap_dialog(page: &Page) -> Option<String> {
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

pub(super) fn chat_wait_error(page: &Page, source: impl std::fmt::Display) -> anyhow::Error {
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
        return RpaFlowError::platform_daily_cap(format!(
            "BOSS 今日沟通人数已达上限，已冻结今日投递（页面提示：{dialog_text}）"
        ));
    }
    let combined_text = format!("{dialog_text} {}", page_text_snippet(page));
    if let Some(kind) = classify_boss_guard(&current_url, &combined_text) {
        return format_boss_guard_error("沟通页", kind, &current_url);
    }
    anyhow::anyhow!(
        "聊天输入区未就绪，当前页面: {current_url}，页面提示: {dialog_text}，原始错误: {source}"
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

/// 一次滚动前后的页面高度，作为“是否加载了新内容”的辅助信号
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ScrollProbe {
    pub(super) height_before: f64,
    pub(super) height_after: f64,
}

impl ScrollProbe {
    /// 页面高度是否真的增长（留 1px 容差，规避浏览器亚像素抖动）
    pub(super) fn grew(&self) -> bool {
        self.height_after > self.height_before + 1.0
    }

    pub(super) fn describe(&self) -> String {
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

/// 滚动到底部并返回滚动前后的页面高度。
/// 分两步执行 JS（先上滚、再下滚），中间用 `sleep_random_ms` 留出真实间隔，
/// 比在 JS 里写 setTimeout 更可控，也更贴近真人操作。
pub(super) fn scroll_bottom_probe(page: &Page) -> Result<ScrollProbe, anyhow::Error> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(SCROLL_NUDGE_UP_SCRIPT.contains("scrollContainer.scrollTop - 520"));
        assert!(SCROLL_BOTTOM_SCRIPT
            .contains("scrollContainer.scrollTop = scrollContainer.scrollHeight"));
        assert!(SCROLL_NUDGE_UP_SCRIPT.contains("scrollHeight"));
        assert!(SCROLL_HEIGHT_SCRIPT.contains("scrollHeight"));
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

        let source = include_str!("dom.rs");
        let prod_code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let detail_start = prod_code
            .find("fn detail_panel_contains_job(")
            .expect("detail_panel_contains_job must exist");
        let detail_end = prod_code[detail_start..]
            .find("\npub(super) fn ")
            .map(|offset| detail_start + offset)
            .unwrap_or(prod_code.len());
        let detail_body = &prod_code[detail_start..detail_end];
        assert!(detail_body.contains("eval_js_value("));
        assert!(!detail_body.contains("run_js_await("));
    }
}
