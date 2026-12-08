use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use anyhow::Context;
use chrono::{Local, TimeZone};
use rust_drission::{utils::sleep_random_ms, Page};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    browser,
    command::job::{is_explicit_rejection, is_interview_invite},
    dao::{
        job_detail_dao,
        model::JobDetail,
        sync_state_dao::{self, PlatformSyncMeta, SyncedJobSignal},
    },
    logger,
    rpa::{
        liepin::{
            handler::position_say_hello::install_request_recorder,
            LIEPIN_USER_HOME_URL,
        },
        run_flow::is_job_task_stop_requested,
    },
};

const PLATFORM: &str = "liepin";
const CHAT_ENTRY: &str = ".im-ui-basic-entry";
const CONTACT_ITEM: &str = ".im-ui-contact-list-item";
const CONTACT_LIST_API: &str = "com.liepin.im.c.contact.get-contact-list";
const MAX_SCROLL_PAGES: usize = 6;
const OPEN_DRAWER_RETRIES: usize = 3;
const API_WAIT_MS: u32 = 8000;
const SCROLL_API_WAIT_MS: u32 = 3000;
const STAGNANT_SCROLL_API_WAIT_MS: u32 = 800;

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct LiepinStatusSyncResult {
    pub scanned: usize,
    pub matched_jobs: usize,
    pub jobs_inserted: usize,
    pub jobs_updated: usize,
    pub unread_total: u32,
    pub interview_detected: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct LiepinListEntry {
    pub imid: String,
    pub job_id: Option<String>,
    pub company: String,
    pub job_title: String,
    pub salary: Option<String>,
    pub location: Option<String>,
    pub unread_count: u32,
    pub last_message: Option<String>,
    pub last_message_at: i64,
    pub last_message_received: Option<bool>,
    pub from_api: bool,
}

fn normalize_timestamp_ms(raw: i64) -> i64 {
    if raw <= 0 {
        0
    } else if raw < 10_000_000_000 {
        raw * 1000
    } else {
        raw
    }
}

fn read_str_any(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = obj
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(val.to_string());
        }
    }
    None
}

fn read_id_any(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(v) = obj.get(*key) else {
            continue;
        };
        if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        if let Some(n) = v.as_i64().filter(|n| *n > 0) {
            return Some(n.to_string());
        }
        if let Some(n) = v.as_u64().filter(|n| *n > 0) {
            return Some(n.to_string());
        }
    }
    None
}

fn read_i64_any(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> i64 {
    for key in keys {
        if let Some(v) = obj.get(*key) {
            if let Some(n) = v.as_i64() {
                return n;
            }
            if let Some(s) = v.as_str().and_then(|s| s.trim().parse::<i64>().ok()) {
                return s;
            }
        }
    }
    0
}

/// 宽松解析 `com.liepin.im.c.contact.get-contact-list` 响应，提取每个会话的零点击状态摘要。
pub(crate) fn parse_liepin_contact_list(body: &str) -> Result<Vec<LiepinListEntry>, anyhow::Error> {
    let root: Value = serde_json::from_str(body).context("猎聘会话列表响应不是合法 JSON")?;
    let Some(list) = root
        .pointer("/data/list")
        .or_else(|| root.pointer("/data/contacts"))
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };

    let mut entries = Vec::new();
    for item in list {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let imid = read_str_any(obj, &["oppositeImId", "imId", "toImId"]).unwrap_or_default();
        if imid.is_empty() {
            continue;
        }
        let job_id = read_id_any(obj, &["jobId", "ejobId", "encodeJobId", "positionId"]);
        let unread_count = read_i64_any(obj, &["unReadCnt", "unreadCount", "unreadNum"]).max(0) as u32;
        let company = read_str_any(obj, &["company", "compName", "companyName"]).unwrap_or_default();
        let job_title = read_str_any(obj, &["jobTitle", "title", "positionName"]).unwrap_or_default();
        let salary = read_str_any(obj, &["salary", "salaryShow", "jobSalary"]);
        let location = read_str_any(obj, &["dqName", "city", "jobCity", "cityName", "location"]);
        let last_message = read_str_any(
            obj,
            &[
                "lastMsg",
                "lastMsgContent",
                "latestMsg",
                "lastMessage",
                "msgContent",
                "msg",
            ],
        );
        let last_message_at = normalize_timestamp_ms(read_i64_any(
            obj,
            &["lastMsgTime", "latestMsgTime", "msgTime", "updateTime"],
        ));
        let last_message_received = match read_str_any(obj, &["direction", "lastDirection"]).as_deref() {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => {
                if unread_count > 0 {
                    Some(true)
                } else {
                    None
                }
            }
        };

        entries.push(LiepinListEntry {
            imid,
            job_id,
            company,
            job_title,
            salary,
            location,
            unread_count,
            last_message,
            last_message_at,
            last_message_received,
            from_api: true,
        });
    }

    Ok(entries)
}

#[derive(Debug, Deserialize)]
struct DomLiepinContact {
    imid: String,
    company: String,
    unread_count: u32,
    preview: String,
}

fn collect_liepin_contacts_from_dom(page: &Page) -> Result<Vec<LiepinListEntry>, anyhow::Error> {
    let value = page
        .run_js_await(
            r#"
            (() => {
                const items = Array.from(document.querySelectorAll(".im-ui-contact-list-item"));
                return items.map((item) => {
                    let ext = {};
                    try {
                        ext = JSON.parse(decodeURIComponent(item.getAttribute("data-tlg-ext") || "")) || {};
                    } catch (e) {}
                    const imid = String(ext.to_imid || "");
                    if (!imid) return null;
                    const badgeEl = item.querySelector(".ant-im-badge-count");
                    const badgeText = badgeEl ? (badgeEl.innerText || "").trim() : "";
                    const parsedBadge = parseInt(badgeText.replace(/\D/g, ""), 10);
                    const unread_count = Number.isFinite(parsedBadge) && parsedBadge > 0
                        ? parsedBadge
                        : (badgeEl || ext.unread === true ? 1 : 0);
                    const info = item.querySelector(".im-ui-contact-item-info");
                    const lines = ((info && info.innerText) || "")
                        .split("\n")
                        .map((line) => line.trim())
                        .filter(Boolean);
                    const company = lines.length >= 3 ? lines[1] : "";
                    const preview = lines.length >= 2 ? lines[lines.length - 1] : "";
                    return { imid, company, unread_count, preview };
                }).filter(Boolean);
            })()
            "#,
        )
        .context("零点击读取猎聘会话列表 DOM 失败")?;

    let raw = value.get("value").cloned().unwrap_or(value);
    let dom_items: Vec<DomLiepinContact> = serde_json::from_value(raw).unwrap_or_default();
    Ok(dom_items
        .into_iter()
        .map(|item| LiepinListEntry {
            imid: item.imid,
            job_id: None,
            company: item.company,
            job_title: String::new(),
            salary: None,
            location: None,
            unread_count: item.unread_count,
            last_message: (!item.preview.is_empty()).then_some(item.preview),
            last_message_at: 0,
            last_message_received: (item.unread_count > 0).then_some(true),
            from_api: false,
        })
        .collect())
}

fn liepin_backfill_job_id(entry: &LiepinListEntry) -> Option<String> {
    if let Some(raw_job_id) = entry
        .job_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(if raw_job_id.starts_with("liepin:") {
            raw_job_id.to_string()
        } else {
            format!("liepin:{raw_job_id}")
        });
    }
    let imid = entry.imid.trim();
    (!imid.is_empty()).then(|| format!("liepin:im:{imid}"))
}

/// 从历史消息时间推导同步补录岗位的 `created_at`，避免历史会话被计入今日打招呼配额。
pub(crate) fn synced_job_created_at(last_message_at_ms: i64) -> String {
    if last_message_at_ms > 0 {
        if let chrono::LocalResult::Single(dt) = Local.timestamp_millis_opt(last_message_at_ms) {
            return dt.format("%Y-%m-%d %H:%M:%S").to_string();
        }
    }
    "2000-01-01 00:00:00".to_string()
}

fn fill_if_empty_or_placeholder(
    target: &mut String,
    value: Option<&str>,
    placeholders: &[&str],
) -> bool {
    let current = target.trim();
    if !current.is_empty() && !placeholders.contains(&current) {
        return false;
    }
    let Some(value) = value
        .map(str::trim)
        .filter(|value| !value.is_empty() && !placeholders.contains(value))
    else {
        return false;
    };
    if current == value {
        return false;
    }
    *target = value.to_string();
    true
}

fn build_backfill_liepin_job(
    entry: &LiepinListEntry,
    is_replied: bool,
    resume_sent: bool,
    now: &str,
) -> Option<JobDetail> {
    if !entry.from_api {
        return None;
    }
    let job_id = liepin_backfill_job_id(entry)?;
    let title = entry.job_title.trim();
    let company = entry.company.trim();
    if title.is_empty() && company.is_empty() {
        return None;
    }
    let created_at = synced_job_created_at(entry.last_message_at);
    Some(JobDetail {
        source_kind: None,
        resume_delivery_pending: false,
        source_url: None,
        id: job_id,
        platform: PLATFORM.to_string(),
        source_task_id: None,
        profile_id: None,
        profile_name: None,
        profile_snapshot_id: None,
        title: if title.is_empty() {
            "猎聘沟通岗位".to_string()
        } else {
            title.to_string()
        },
        company_name: if company.is_empty() {
            "猎聘会话".to_string()
        } else {
            company.to_string()
        },
        detail: String::new(),
        salary: entry.salary.clone().unwrap_or_default(),
        location: entry.location.clone(),
        is_reply: is_replied,
        is_send_resume: resume_sent,
        pipeline_stage: None,
        notes: None,
        interview_at: None,
        interview_rounds: Vec::new(),
        offer_package: None,
        tags: Vec::new(),
        recruiter_active_time: None,
        pre_match_score: None,
        pre_match_reason: None,
        search_query: None,
        greet_mode: None,
        greet_variant: None,
        created_at: created_at.clone(),
        resume_sent_at: resume_sent.then_some(created_at),
        updated_at: now.to_string(),
    })
}

fn titles_conflict(a: &str, b: &str) -> bool {
    let a = a.trim().to_lowercase();
    let b = b.trim().to_lowercase();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    !(a == b || a.contains(&b) || b.contains(&a))
}

fn match_local_liepin_job(entry: &LiepinListEntry, local_jobs: &[JobDetail]) -> Option<JobDetail> {
    if let Some(ref raw_job_id) = entry.job_id {
        let trimmed = raw_job_id.trim();
        let canonical = trimmed.strip_prefix("liepin:").unwrap_or(trimmed);
        if !canonical.is_empty() {
            if let Some(found) = local_jobs.iter().find(|job| {
                job.platform.eq_ignore_ascii_case(PLATFORM) && {
                    let local_raw = job.id.strip_prefix("liepin:").unwrap_or(&job.id);
                    local_raw == canonical
                        || local_raw.strip_suffix(".shtml") == Some(canonical)
                        || canonical.strip_suffix(".shtml") == Some(local_raw)
                }
            }) {
                return Some(found.clone());
            }
        }
    }
    if !entry.imid.trim().is_empty() {
        let im_id = format!("liepin:im:{}", entry.imid.trim());
        if let Some(found) = local_jobs.iter().find(|job| {
            job.platform.eq_ignore_ascii_case(PLATFORM) && job.id == im_id
        }) {
            return Some(found.clone());
        }
    }

    let company = crate::verify::normalize_company_name(&entry.company);
    if company.is_empty() {
        return None;
    }
    let title_hint = entry.job_title.trim();
    let candidates: Vec<&JobDetail> = local_jobs
        .iter()
        .filter(|job| {
            job.platform.eq_ignore_ascii_case(PLATFORM)
                && crate::verify::normalize_company_name(&job.company_name) == company
                && !titles_conflict(&job.title, title_hint)
        })
        .collect();

    if candidates.len() == 1 {
        return Some(candidates[0].clone());
    }

    let title_lower = title_hint.to_lowercase();
    let msg_hint = entry.last_message.as_deref().unwrap_or("").to_lowercase();
    let refined: Vec<&JobDetail> = candidates
        .into_iter()
        .filter(|job| {
            let t = job.title.trim().to_lowercase();
            !t.is_empty()
                && ((!title_lower.is_empty()
                    && (t == title_lower || t.contains(&title_lower) || title_lower.contains(&t)))
                    || (!msg_hint.is_empty() && msg_hint.contains(&t)))
        })
        .collect();

    (refined.len() == 1).then(|| refined[0].clone())
}

fn contact_api_wait_ms(scroll_round: usize, stagnant_dom_scrolls: usize) -> u32 {
    if scroll_round == 0 {
        API_WAIT_MS
    } else if stagnant_dom_scrolls >= 1 {
        STAGNANT_SCROLL_API_WAIT_MS
    } else {
        SCROLL_API_WAIT_MS
    }
}

#[cfg(test)]
fn build_read_recorded_contact_body_script(since: f64) -> String {
    build_read_recorded_contact_body_script_with_wait(since, API_WAIT_MS)
}

fn build_read_recorded_contact_body_script_with_wait(since: f64, wait_ms: u32) -> String {
    format!(
        r#"
        (async () => {{
            const since = {since};
            const api = {api};
            const deadline = performance.now() + {wait_ms};
            const pick = () => (window.__fjRequestRecords || [])
                .filter((item) => item.at > since
                    && item.status >= 200 && item.status < 300
                    && String(item.url || "").includes(api)
                    && item.body)
                .pop();

            let hit = pick();
            while (!hit && performance.now() < deadline) {{
                await new Promise((resolve) => setTimeout(resolve, 200));
                hit = pick();
            }}
            return hit ? String(hit.body) : "";
        }})()
        "#,
        since = since,
        wait_ms = wait_ms,
        api = serde_json::to_string(CONTACT_LIST_API).unwrap_or_else(|_| "\"\"".to_string()),
    )
}

fn read_recorded_contact_body(
    page: &Page,
    since: f64,
    wait_ms: u32,
) -> Result<Option<String>, anyhow::Error> {
    let script = build_read_recorded_contact_body_script_with_wait(since, wait_ms);
    let value = page.run_js_await(&script)?;
    let raw = value.get("value").cloned().unwrap_or(value);
    let body = raw.as_str().unwrap_or_default().to_string();
    Ok(if body.is_empty() { None } else { Some(body) })
}

/// 打开右侧会话抽屉并返回抓包时间基准；与 reply_unread 保持一致的水合等待与重试。
fn open_chat_drawer(page: &Page) -> Result<f64, anyhow::Error> {
    for attempt in 1..=OPEN_DRAWER_RETRIES {
        page.wait(CHAT_ENTRY, Duration::from_secs(15))
            .context("未找到猎聘沟通入口，请先确认已登录猎聘")?;
        sleep_random_ms(1200, 1800);

        let since = install_request_recorder(page)?;
        page.click(CHAT_ENTRY)?;

        if page.wait(CONTACT_ITEM, Duration::from_secs(10)).is_ok() {
            sleep_random_ms(600, 1000);
            return Ok(since);
        }

        logger::warning(format!(
            "猎聘会话列表没打开（第 {}/{} 次），重试",
            attempt, OPEN_DRAWER_RETRIES
        ))?;
    }

    Err(anyhow::anyhow!("猎聘会话抽屉打不开，已重试多次"))
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
struct ScrollOutcome {
    #[serde(default)]
    scrolled: bool,
    #[serde(default)]
    before_count: usize,
    #[serde(default)]
    after_count: usize,
}

fn scroll_contact_list(page: &Page) -> Result<ScrollOutcome, anyhow::Error> {
    let value = page.run_js_await(
        r#"
        (async () => {
            const itemsBefore = document.querySelectorAll(".im-ui-contact-list-item");
            const before_count = itemsBefore.length;
            const item = itemsBefore[0];
            if (!item) return { scrolled: false, before_count, after_count: before_count };
            let el = item;
            while (el && el.scrollHeight <= el.clientHeight + 5) el = el.parentElement;
            if (!el) return { scrolled: false, before_count, after_count: before_count };
            const before = el.scrollTop;
            el.scrollTop += el.clientHeight;
            await new Promise((resolve) => setTimeout(resolve, 650));
            const after_count = document.querySelectorAll(".im-ui-contact-list-item").length;
            return { scrolled: el.scrollTop !== before, before_count, after_count };
        })()
        "#,
    )?;
    let raw = value.get("value").cloned().unwrap_or(value);
    Ok(serde_json::from_value(raw).unwrap_or_default())
}

fn is_resume_preview(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("简历") && (lower.contains("已发送") || lower.contains(".pdf") || lower.contains("附件"))
}

fn build_liepin_sync_signal(
    job_id: &str,
    entry: &LiepinListEntry,
    rejected: bool,
    invited: bool,
) -> SyncedJobSignal {
    let tag = if rejected {
        Some("不合适".to_string())
    } else if invited {
        Some("收到约面".to_string())
    } else if entry.unread_count > 0 {
        Some(format!("{} 条未读", entry.unread_count))
    } else {
        None
    };

    SyncedJobSignal {
        job_id: job_id.to_string(),
        platform: PLATFORM.to_string(),
        unread_count: entry.unread_count,
        last_message_preview: entry.last_message.clone(),
        last_message_at: (entry.last_message_at > 0).then_some(entry.last_message_at),
        last_message_received: entry.last_message_received,
        platform_status_tag: tag,
        interview_invited: invited,
        rejected_by_platform: rejected,
        hr_read: false,
        updated_at: String::new(),
    }
}

fn effective_sync_watermark_ms(meta: &PlatformSyncMeta) -> i64 {
    if meta.backfill_completed {
        meta.watermark_ms
    } else {
        0
    }
}

fn next_backfill_completed(
    prev_completed: bool,
    stopped: bool,
    scan_completed_cleanly: bool,
    scanned: usize,
) -> bool {
    prev_completed || (!stopped && (scan_completed_cleanly || scanned > 0))
}

fn apply_liepin_entry_to_job(
    job: &mut JobDetail,
    entry: &LiepinListEntry,
    is_replied: bool,
    resume_sent: bool,
    now: &str,
) -> bool {
    let mut changed = false;
    if is_replied && !job.is_reply {
        job.is_reply = true;
        changed = true;
    }
    if resume_sent && !job.is_send_resume {
        job.is_send_resume = true;
        if job.resume_sent_at.is_none() {
            job.resume_sent_at = Some(now.to_string());
        }
        changed = true;
    }
    changed |= fill_if_empty_or_placeholder(&mut job.title, Some(&entry.job_title), &["猎聘沟通岗位"]);
    changed |= fill_if_empty_or_placeholder(
        &mut job.company_name,
        Some(&entry.company),
        &["猎聘会话"],
    );
    changed |= fill_if_empty_or_placeholder(&mut job.salary, entry.salary.as_deref(), &[]);
    if job.location.as_deref().is_none_or(str::is_empty) && entry.location.is_some() {
        job.location = entry.location.clone();
        changed = true;
    }
    if changed {
        job.updated_at = now.to_string();
    }
    changed
}

fn should_update_liepin_job(existing: &JobDetail, incoming: &JobDetail) -> bool {
    existing.is_reply != incoming.is_reply
        || existing.is_send_resume != incoming.is_send_resume
        || existing.resume_sent_at != incoming.resume_sent_at
        || existing.title != incoming.title
        || existing.company_name != incoming.company_name
        || existing.salary != incoming.salary
        || existing.location != incoming.location
}

/// 猎聘零点击列表状态同步：打开沟通抽屉并被动抓取会话列表，不点开任何会话卡片，完全保留未读红点。
pub async fn sync_chat_status() -> Result<LiepinStatusSyncResult, anyhow::Error> {
    browser::with_new_tab(|page| Box::pin(async move { sync_chat_status_on_page(page).await })).await
}

pub async fn sync_chat_status_on_page(page: &Page) -> Result<LiepinStatusSyncResult, anyhow::Error> {
    logger::info("开始猎聘零点击状态同步（不打开会话，保留未读红点）")?;
    let prev_meta = sync_state_dao::get_platform_meta(PLATFORM);
    let watermark_ms = effective_sync_watermark_ms(&prev_meta);

    browser::navigate_with_retry(page, LIEPIN_USER_HOME_URL, 2).context("打开猎聘个人中心失败")?;
    let mut since = open_chat_drawer(page)?;

    let mut local_jobs = (*job_detail_dao::try_list_shared()).clone();
    let mut pending_local_unread: HashSet<String> = sync_state_dao::list_signals()
        .into_values()
        .filter(|sig| {
            sig.platform.eq_ignore_ascii_case(PLATFORM)
                && sig.unread_count > 0
                && sig.last_message_at.unwrap_or(0) <= watermark_ms
        })
        .map(|sig| sig.job_id)
        .collect();
    let mut result = LiepinStatusSyncResult::default();
    let mut seen_imids: HashSet<String> = HashSet::new();
    let mut signals_to_save: Vec<SyncedJobSignal> = Vec::new();
    let mut pending_job_upserts: HashMap<String, JobDetail> = HashMap::new();
    let mut max_seen_ts = prev_meta.watermark_ms;
    let mut scan_completed_cleanly = false;
    let mut stagnant_dom_scrolls = 0usize;

    for scroll_round in 0..MAX_SCROLL_PAGES {
        if is_job_task_stop_requested() {
            break;
        }
        let wait_ms = contact_api_wait_ms(scroll_round, stagnant_dom_scrolls);
        let batch = match read_recorded_contact_body(page, since, wait_ms)? {
            Some(body) => match parse_liepin_contact_list(&body) {
                Ok(entries) => entries,
                Err(_) => collect_liepin_contacts_from_dom(page)?,
            },
            None => collect_liepin_contacts_from_dom(page)?,
        };

        let mut new_in_batch = 0usize;
        let mut last_timestamp_in_batch: Option<i64> = None;

        for entry in batch {
            if !seen_imids.insert(entry.imid.clone()) {
                continue;
            }
            new_in_batch += 1;
            result.scanned += 1;
            result.unread_total = result.unread_total.saturating_add(entry.unread_count);

            if entry.last_message_at > 0 {
                last_timestamp_in_batch = Some(entry.last_message_at);
                if entry.last_message_at > max_seen_ts {
                    max_seen_ts = entry.last_message_at;
                }
            }

            let preview = entry.last_message.as_deref().unwrap_or("");
            let is_replied = entry.unread_count > 0 || entry.last_message_received == Some(true);
            let rejected = is_replied && is_explicit_rejection(preview);
            let invited = is_replied && is_interview_invite(preview);
            let resume_sent = is_resume_preview(preview);
            let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

            let resolved_job = if let Some(mut local_job) = match_local_liepin_job(&entry, &local_jobs) {
                pending_local_unread.remove(&local_job.id);
                result.matched_jobs += 1;

                if apply_liepin_entry_to_job(&mut local_job, &entry, is_replied, resume_sent, &now) {
                    if let Some(slot) = local_jobs.iter_mut().find(|item| item.id == local_job.id) {
                        *slot = local_job.clone();
                    }
                    pending_job_upserts.insert(local_job.id.clone(), local_job.clone());
                }
                Some(local_job)
            } else if let Some(backfilled) =
                build_backfill_liepin_job(&entry, is_replied, resume_sent, &now)
            {
                local_jobs.push(backfilled.clone());
                pending_job_upserts.insert(backfilled.id.clone(), backfilled.clone());
                Some(backfilled)
            } else {
                None
            };

            let Some(target_job) = resolved_job else {
                continue;
            };

            if rejected {
                let rejected_ts = if entry.last_message_at > 0 {
                    entry.last_message_at
                } else {
                    chrono::Utc::now().timestamp_millis()
                };
                let _ = crate::dao::company_history_dao::mark_rejected(
                    &target_job.id,
                    &target_job.company_name,
                    PLATFORM,
                    &target_job.title,
                    rejected_ts,
                );
            }
            if invited {
                result.interview_detected += 1;
            }

            signals_to_save.push(build_liepin_sync_signal(
                &target_job.id,
                &entry,
                rejected,
                invited,
            ));
        }

        let crossed_watermark = watermark_ms > 0
            && last_timestamp_in_batch.is_some_and(|ts| ts < watermark_ms)
            && pending_local_unread.is_empty();
        if new_in_batch == 0 || crossed_watermark {
            scan_completed_cleanly = true;
            break;
        }
        since = install_request_recorder(page)?;
        let scroll = scroll_contact_list(page)?;
        if scroll.after_count <= scroll.before_count {
            stagnant_dom_scrolls += 1;
        } else {
            stagnant_dom_scrolls = 0;
        }
        if !scroll.scrolled && scroll.after_count <= scroll.before_count {
            scan_completed_cleanly = true;
            break;
        }
    }

    if !pending_job_upserts.is_empty() {
        let batch_res = job_detail_dao::batch_upsert(
            pending_job_upserts.into_values().collect(),
            should_update_liepin_job,
        )?;
        result.jobs_inserted = batch_res.added;
        result.jobs_updated = batch_res.updated;
    }

    let signals_changed = sync_state_dao::upsert_signals(signals_to_save)?;
    result.jobs_updated = result.jobs_updated.max(signals_changed);

    let stopped = is_job_task_stop_requested();
    let backfill_done = next_backfill_completed(
        prev_meta.backfill_completed,
        stopped,
        scan_completed_cleanly,
        result.scanned,
    );
    let next_watermark_ms = if scan_completed_cleanly || (!stopped && !prev_meta.backfill_completed) {
        max_seen_ts
    } else {
        prev_meta.watermark_ms
    };
    sync_state_dao::save_platform_meta(PlatformSyncMeta {
        platform: PLATFORM.to_string(),
        last_synced_at: Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
        watermark_ms: next_watermark_ms,
        last_scanned: result.scanned,
        last_updated: result.jobs_updated + result.jobs_inserted,
        last_unread_total: result.unread_total,
        last_error: None,
        backfill_completed: backfill_done,
        ..Default::default()
    })?;

    logger::info(format!(
        "猎聘零点击同步完成：扫描 {} 个会话，匹配 {} 个岗位，补录 {} 条，更新 {} 条，未读 {} 条",
        result.scanned,
        result.matched_jobs,
        result.jobs_inserted,
        result.jobs_updated,
        result.unread_total
    ))?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn liepin_job(id: &str, company: &str, title: &str) -> JobDetail {
        JobDetail {
            source_kind: None,
            resume_delivery_pending: false,
            source_url: None,
            id: id.into(),
            platform: "liepin".into(),
            source_task_id: None,
            profile_id: None,
            profile_name: None,
            profile_snapshot_id: None,
            title: title.into(),
            company_name: company.into(),
            detail: String::new(),
            salary: String::new(),
            location: None,
            is_reply: false,
            is_send_resume: false,
            pipeline_stage: None,
            notes: None,
            interview_at: None,
            interview_rounds: Vec::new(),
            offer_package: None,
            tags: Vec::new(),
            recruiter_active_time: None,
            pre_match_score: None,
            pre_match_reason: None,
            search_query: None,
            greet_mode: None,
            greet_variant: None,
            created_at: String::new(),
            resume_sent_at: None,
            updated_at: String::new(),
        }
    }

    #[test]
    fn parses_liepin_contact_list_with_unread_and_preview() {
        let body = r#"{
            "flag": 1,
            "data": {
                "list": [
                    {
                        "oppositeImId": "im-001",
                        "unReadCnt": 2,
                        "name": "张女士",
                        "company": "星辰科技",
                        "jobTitle": "前端专家",
                        "lastMsg": "您好，邀请您参加明天下午3点的视频面试",
                        "lastMsgTime": 1732690000,
                        "direction": "1"
                    }
                ]
            }
        }"#;
        let entries = parse_liepin_contact_list(body).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].imid, "im-001");
        assert_eq!(entries[0].unread_count, 2);
        assert_eq!(entries[0].last_message_at, 1_732_690_000_000);
        assert_eq!(entries[0].last_message_received, Some(true));
        assert!(is_interview_invite(entries[0].last_message.as_deref().unwrap()));
    }

    #[test]
    fn recorded_contact_script_reads_fj_request_records_with_at_and_2xx_filter() {
        let script = build_read_recorded_contact_body_script(123.5);
        assert!(script.contains("window.__fjRequestRecords"));
        assert!(!script.contains("__liepinRequests"));
        assert!(script.contains("item.at > since"));
        assert!(script.contains("item.status >= 200 && item.status < 300"));
    }

    #[test]
    fn match_local_liepin_job_requires_normalized_company_non_conflicting_title_and_uniqueness() {
        let jobs = vec![
            liepin_job("liepin:1", "星辰 科技", "前端专家"),
            liepin_job("liepin:2", "星辰科技", "后端专家"),
        ];

        // Ambiguous company with no title hint must return None
        let ambiguous = LiepinListEntry {
            imid: "im-1".into(),
            job_id: None,
            company: "星辰科技".into(),
            job_title: String::new(),
            salary: None,
            location: None,
            unread_count: 1,
            last_message: Some("方便聊聊吗".into()),
            last_message_at: 1_000,
            last_message_received: Some(true),
            from_api: true,
        };
        assert!(match_local_liepin_job(&ambiguous, &jobs).is_none());

        // Matching title disambiguates uniquely
        let matched = LiepinListEntry {
            job_title: "前端专家".into(),
            ..ambiguous.clone()
        };
        assert_eq!(
            match_local_liepin_job(&matched, &jobs).map(|j| j.id),
            Some("liepin:1".into())
        );

        // Single company job with conflicting non-empty title must be rejected
        let single_job = vec![liepin_job("liepin:1", "星辰科技", "前端专家")];
        let conflicting = LiepinListEntry {
            job_title: "Java 架构师".into(),
            ..ambiguous
        };
        assert!(match_local_liepin_job(&conflicting, &single_job).is_none());
    }

    #[test]
    fn build_liepin_sync_signal_preserves_unread_and_maps_status_tags() {
        // T1-CF12-02: unread badge count and watermark timestamp preserved
        let entry = LiepinListEntry {
            imid: "im-unread".into(),
            job_id: None,
            company: "星辰科技".into(),
            job_title: "Rust 后端".into(),
            salary: None,
            location: None,
            unread_count: 3,
            last_message: Some("您好，请发份简历".into()),
            last_message_at: 1_732_690_123_000,
            last_message_received: Some(true),
            from_api: true,
        };
        let signal = build_liepin_sync_signal("liepin:1", &entry, false, false);
        assert_eq!(signal.job_id, "liepin:1");
        assert_eq!(signal.platform, "liepin");
        assert_eq!(signal.unread_count, 3);
        assert_eq!(signal.last_message_at, Some(1_732_690_123_000));
        assert_eq!(signal.last_message_received, Some(true));
        assert_eq!(signal.platform_status_tag.as_deref(), Some("3 条未读"));
        assert!(!signal.interview_invited);
        assert!(!signal.rejected_by_platform);

        let invited_sig = build_liepin_sync_signal("liepin:2", &entry, false, true);
        assert_eq!(invited_sig.platform_status_tag.as_deref(), Some("收到约面"));
        assert!(invited_sig.interview_invited);
        assert_eq!(invited_sig.unread_count, 3);

        let rejected_sig = build_liepin_sync_signal("liepin:3", &entry, true, false);
        assert_eq!(rejected_sig.platform_status_tag.as_deref(), Some("不合适"));
        assert!(rejected_sig.rejected_by_platform);
    }

    #[test]
    fn liepin_backfill_creates_stable_id_without_task_attribution_and_matches_idempotently() {
        // Contact without jobId gets stable `liepin:im:<imid>` ID
        let api_contact = LiepinListEntry {
            imid: "mobile-9001".into(),
            job_id: None,
            company: "星云智能".into(),
            job_title: "高级 Rust 工程师".into(),
            salary: Some("30-45k".into()),
            location: Some("上海".into()),
            unread_count: 2,
            last_message: Some("方便约个面试吗".into()),
            last_message_at: 1_700_000_000_000,
            last_message_received: Some(true),
            from_api: true,
        };
        let created =
            build_backfill_liepin_job(&api_contact, true, false, "2026-12-03 10:00:00").unwrap();
        assert_eq!(created.id, "liepin:im:mobile-9001");
        assert_eq!(created.platform, "liepin");
        assert_eq!(created.source_task_id, None);
        assert_eq!(created.greet_mode, None);
        assert!(created.is_reply);
        assert!(!created.created_at.starts_with("2026-12-03"));

        // Subsequent sync matches the backfilled job by exact stable ID even if another company job exists
        let local_jobs = vec![
            created.clone(),
            liepin_job("liepin:other-1", "星云智能", "前端工程师"),
        ];
        let matched = match_local_liepin_job(&api_contact, &local_jobs).unwrap();
        assert_eq!(matched.id, "liepin:im:mobile-9001");

        // Contact with parsed jobId uses `liepin:<jobId>` and matches `.shtml` OfferFlow records
        let body_with_job_id = r#"{
            "flag": 1,
            "data": {
                "list": [
                    {
                        "oppositeImId": "im-777",
                        "jobId": 1979771045,
                        "company": "皓元医药",
                        "jobTitle": "AI 工程师",
                        "lastMsg": "您好",
                        "lastMsgTime": 0,
                        "unReadCnt": 0
                    }
                ]
            }
        }"#;
        let parsed = parse_liepin_contact_list(body_with_job_id).unwrap();
        assert_eq!(parsed[0].job_id.as_deref(), Some("1979771045"));
        let created_with_jid =
            build_backfill_liepin_job(&parsed[0], false, false, "2026-12-03 10:00:00").unwrap();
        assert_eq!(created_with_jid.id, "liepin:1979771045");
        assert_eq!(created_with_jid.created_at, "2000-01-01 00:00:00");

        let shtml_local = vec![liepin_job("liepin:1979771045.shtml", "皓元医药", "AI 工程师")];
        assert_eq!(
            match_local_liepin_job(&parsed[0], &shtml_local).map(|j| j.id),
            Some("liepin:1979771045.shtml".to_string())
        );

        // DOM fallback entries must not backfill phantom jobs
        let dom_only = LiepinListEntry {
            from_api: false,
            ..api_contact
        };
        assert!(build_backfill_liepin_job(&dom_only, true, false, "2026-12-03 10:00:00").is_none());
    }

    #[test]
    fn contact_api_wait_ms_shortens_after_stagnant_scrolls() {
        assert_eq!(contact_api_wait_ms(0, 0), API_WAIT_MS);
        assert_eq!(contact_api_wait_ms(1, 0), SCROLL_API_WAIT_MS);
        assert_eq!(contact_api_wait_ms(2, 1), STAGNANT_SCROLL_API_WAIT_MS);
        assert!(STAGNANT_SCROLL_API_WAIT_MS < SCROLL_API_WAIT_MS);
        assert!(SCROLL_API_WAIT_MS < API_WAIT_MS);
    }

    #[test]
    fn liepin_backfill_ignores_legacy_watermark_once_and_batches_job_upserts() {
        // Legacy meta (backfill_completed = false) ignores legacy watermark_ms so full backfill runs once
        let legacy_meta = PlatformSyncMeta {
            platform: "liepin".into(),
            watermark_ms: 1_732_690_000_000,
            backfill_completed: false,
            ..Default::default()
        };
        assert_eq!(effective_sync_watermark_ms(&legacy_meta), 0);

        // Once backfill_completed = true, incremental watermark_ms takes effect
        let completed_meta = PlatformSyncMeta {
            backfill_completed: true,
            ..legacy_meta
        };
        assert_eq!(
            effective_sync_watermark_ms(&completed_meta),
            1_732_690_000_000
        );

        // Backfill completion transitions cleanly unless task was stopped early
        assert!(!next_backfill_completed(false, true, false, 10));
        assert!(next_backfill_completed(false, false, true, 0));
        assert!(next_backfill_completed(false, false, false, 5));
        assert!(next_backfill_completed(true, true, false, 0));

        // Contact loop mutates in-memory & batch_upserts once instead of per-contact disk writes
        let mut existing = liepin_job("liepin:100", "猎聘会话", "猎聘沟通岗位");
        let entry = LiepinListEntry {
            imid: "im-100".into(),
            job_id: Some("100".into()),
            company: "星辰科技".into(),
            job_title: "Rust 架构师".into(),
            salary: Some("35-50K".into()),
            location: Some("上海".into()),
            unread_count: 1,
            last_message: Some("简历.pdf 已发送".into()),
            last_message_at: 1_732_690_100_000,
            last_message_received: Some(true),
            from_api: true,
        };
        let original = existing.clone();
        assert!(apply_liepin_entry_to_job(
            &mut existing,
            &entry,
            true,
            true,
            "2026-12-03 12:00:00"
        ));
        assert!(should_update_liepin_job(&original, &existing));
        assert!(!should_update_liepin_job(&existing, &existing));
        assert!(existing.is_reply);
        assert!(existing.is_send_resume);
        assert_eq!(existing.company_name, "星辰科技");
        assert_eq!(existing.title, "Rust 架构师");
        assert_eq!(existing.salary, "35-50K");
        assert_eq!(existing.location.as_deref(), Some("上海"));

        // Verify sync_chat_status_on_page uses batch_upsert and no per-contact job_detail_dao::create/patch_by_id
        let source = include_str!("sync_chat_history.rs");
        let fn_start = source.find("pub async fn sync_chat_status_on_page").unwrap();
        let fn_end = source[fn_start..].find("#[cfg(test)]").unwrap() + fn_start;
        let fn_body = &source[fn_start..fn_end];
        assert!(fn_body.contains("job_detail_dao::batch_upsert"));
        assert!(!fn_body.contains("job_detail_dao::create("));
        assert!(!fn_body.contains("job_detail_dao::patch_by_id("));
    }
}
