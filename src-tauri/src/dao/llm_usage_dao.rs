//! 大模型用量与成本持久化账本。
//!
//! 仅记录按 `(date, task_kind, provider, model)` 原地聚合后的调用次数与 Token 统计，
//! 并按 180 天滚动窗口自动裁剪旧日历史行，不落盘任何提示词、简历、岗位原文或密钥，
//! 文件体积长期保持在数十至百余行以内。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use anyhow::Result;
use chrono::{Duration, Local, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::config::ModelPricingRule;
use crate::dao::store::{BatchResult, Identifiable, JsonStore};

const LEDGER_FILE_NAME: &str = "llm_usage_ledger.json";
/// 账本按自然日滚动保留窗口（天）：写入聚合与启动初始化时自动裁剪超过该天数的旧日统计行。
pub const RETENTION_DAYS: i64 = 180;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LlmUsageRecord {
    #[serde(default)]
    pub id: String,
    /// 本地日历日期 `YYYY-MM-DD`
    pub date: String,
    pub task_kind: String,
    pub provider: String,
    pub model: String,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    #[serde(default)]
    pub estimated_calls: u64,
}

impl LlmUsageRecord {
    pub fn build_id(date: &str, task_kind: &str, provider: &str, model: &str) -> String {
        format!("{date}|{task_kind}|{provider}|{model}")
    }
}

impl Identifiable for LlmUsageRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LlmUsageDailyBucket {
    pub date: String,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_cny: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LlmUsageTaskBucket {
    pub task_kind: String,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_cny: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LlmUsageModelBucket {
    pub model: String,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_cny: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LlmUsageSummary {
    pub days: u32,
    pub total_calls: u64,
    pub total_prompt_tokens: u64,
    pub total_completion_tokens: u64,
    pub total_tokens: u64,
    pub total_cost_cny: f64,
    pub today_tokens: u64,
    pub today_cost_cny: f64,
    pub daily_budget_cny: Option<f64>,
    pub budget_exceeded: bool,
    pub daily: Vec<LlmUsageDailyBucket>,
    pub by_task: Vec<LlmUsageTaskBucket>,
    pub by_model: Vec<LlmUsageModelBucket>,
}

static STORE: OnceLock<JsonStore<LlmUsageRecord>> = OnceLock::new();
static TODAY_CACHE: OnceLock<Mutex<TodayUsageCache>> = OnceLock::new();

/// 进程内当日 Token 聚合缓存：按 `(provider, model)` 记录当日累计 `(prompt_tokens, completion_tokens)`，
/// 跨日自动清空重载，避免每次预算校验都全表读取 `llm_usage_ledger.json`，
/// 且实时响应用户对 `custom_pricing` 的修改。
#[derive(Debug, Default)]
struct TodayUsageCache {
    date: Option<String>,
    buckets: HashMap<(String, String), (u64, u64)>,
}

impl TodayUsageCache {
    fn reset_for_date(&mut self, date: &str) {
        self.date = Some(date.to_string());
        self.buckets.clear();
    }

    fn hydrate_from_records(&mut self, today: &str, records: &[LlmUsageRecord]) {
        self.reset_for_date(today);
        for record in records {
            if record.date == today {
                self.add_tokens(
                    today,
                    &record.provider,
                    &record.model,
                    record.prompt_tokens,
                    record.completion_tokens,
                );
            }
        }
    }

    fn add_tokens(
        &mut self,
        today: &str,
        provider: &str,
        model: &str,
        prompt_tokens: u64,
        completion_tokens: u64,
    ) {
        if self.date.as_deref() != Some(today) {
            self.reset_for_date(today);
        }
        let key = (normalize_provider(provider).to_string(), normalize_model(model).to_string());
        let entry = self.buckets.entry(key).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(prompt_tokens);
        entry.1 = entry.1.saturating_add(completion_tokens);
    }

    fn invalidate(&mut self) {
        self.date = None;
        self.buckets.clear();
    }

    fn cost_cny(&self, custom_pricing: &[ModelPricingRule]) -> f64 {
        self.buckets
            .iter()
            .map(|((provider, model), (prompt_tokens, completion_tokens))| {
                estimate_cost_cny(
                    provider,
                    model,
                    *prompt_tokens,
                    *completion_tokens,
                    custom_pricing,
                )
            })
            .sum()
    }
}

fn today_cache() -> &'static Mutex<TodayUsageCache> {
    TODAY_CACHE.get_or_init(|| Mutex::new(TodayUsageCache::default()))
}

fn invalidate_today_cache() {
    let mut cache = today_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.invalidate();
}

fn normalize_provider(provider: &str) -> &str {
    let trimmed = provider.trim();
    if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    }
}

fn normalize_model(model: &str) -> &str {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    }
}

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::<LlmUsageRecord>::new(data_dir, LEDGER_FILE_NAME)?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("LlmUsageDao 已经初始化"))?;
    if let Some(store) = STORE.get() {
        let _ = prune_older_than_in(store, Local::now().date_naive(), RETENTION_DAYS);
    }
    invalidate_today_cache();
    Ok(())
}

/// 按基准自然日裁剪早于滚动保留窗口的历史统计行，返回被移除条数。
///
/// 保留 `date >= anchor_date - retention_days`（含基准日与恰好满 `retention_days` 天的边界日）；
/// 无法解析为 `YYYY-MM-DD` 的历史畸形行不做静默删除。
fn prune_records_older_than(
    records: &mut Vec<LlmUsageRecord>,
    anchor_date: NaiveDate,
    retention_days: i64,
) -> usize {
    let cutoff = anchor_date - Duration::days(retention_days.max(0));
    let original = records.len();
    records.retain(|item| {
        NaiveDate::parse_from_str(&item.date, "%Y-%m-%d")
            .map(|parsed| parsed >= cutoff)
            .unwrap_or(true)
    });
    original - records.len()
}

pub(crate) fn prune_older_than_in(
    store: &JsonStore<LlmUsageRecord>,
    anchor_date: NaiveDate,
    retention_days: i64,
) -> Result<usize> {
    store.transaction(|records| {
        let removed = prune_records_older_than(records, anchor_date, retention_days);
        Ok((removed, removed > 0))
    })
}

/// 按中英文混合经验公式估算文本 Token 数（无上游 `usage` 字段时的兜底）。
///
/// CJK 字符约 1.5 token/字（~0.7 字/token），ASCII 约 0.25 token/字符（~4 字符/token），
/// 其他非 ASCII 字符按 1.0 token 计。
pub fn estimate_tokens_from_text(text: &str) -> u64 {
    if text.trim().is_empty() {
        return 0;
    }

    let mut cjk_chars: u64 = 0;
    let mut other_non_ascii: u64 = 0;
    let mut ascii_chars: u64 = 0;

    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars += 1;
        } else if is_cjk_char(ch) {
            cjk_chars += 1;
        } else {
            other_non_ascii += 1;
        }
    }

    let estimate = (cjk_chars as f64) * 1.5 + (other_non_ascii as f64) + (ascii_chars as f64) / 4.0;
    estimate.ceil().max(1.0) as u64
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F // CJK 标点符号
            | 0x3040..=0x30FF // 平假名、片假名
            | 0x3400..=0x4DBF // CJK 扩展 A
            | 0x4E00..=0x9FFF // CJK 统一表意文字
            | 0xAC00..=0xD7AF // 韩文音节
            | 0xF900..=0xFAFF // CJK 兼容表意文字
            | 0xFF00..=0xFFEF // 全角符号与字母
    )
}

/// 解析指定服务商与模型的参考人民币单价（单位：元 / 100 万 tokens，`(input, output)`）。
/// 优先命中用户自定义 `custom_pricing`；本地 `ollama` 服务未命中自定义单价时按免费 `(0.0, 0.0)` 计费；
/// 其余按内置表大小写不敏感子串匹配（具体型号优先于通配系列）。
pub fn resolve_model_pricing_for_provider(
    provider: &str,
    model: &str,
    custom_pricing: &[ModelPricingRule],
) -> (f64, f64) {
    let lower = model.trim().to_ascii_lowercase();

    for rule in custom_pricing {
        let pattern = rule.model_pattern.trim().to_ascii_lowercase();
        if pattern.is_empty() {
            continue;
        }
        if lower.contains(&pattern)
            && rule.input_per_million_cny.is_finite()
            && rule.output_per_million_cny.is_finite()
            && rule.input_per_million_cny >= 0.0
            && rule.output_per_million_cny >= 0.0
        {
            return (rule.input_per_million_cny, rule.output_per_million_cny);
        }
    }

    if provider.trim().eq_ignore_ascii_case("ollama") {
        return (0.0, 0.0);
    }

    if lower.contains("deepseek-reasoner") || lower.contains("deepseek-r1") {
        return (4.0, 16.0);
    }
    if lower.contains("deepseek") {
        return (2.0, 8.0);
    }
    if lower.contains("gpt-4o-mini") {
        return (1.1, 4.4);
    }
    if lower.contains("gpt-4o") {
        return (18.0, 72.0);
    }
    if lower.contains("claude-3-5-haiku") || lower.contains("claude-haiku") {
        return (6.0, 29.0);
    }
    if lower.contains("claude") {
        return (22.0, 110.0);
    }
    if lower.contains("qwen-turbo") || lower.contains("qwen-flash") {
        return (0.3, 0.6);
    }
    if lower.contains("qwen-max") {
        return (2.4, 9.6);
    }
    if lower.contains("qwen") {
        return (0.8, 2.0);
    }
    if lower.contains("glm-4-flash") {
        return (0.1, 0.1);
    }
    if lower.contains("glm") {
        return (5.0, 5.0);
    }
    if lower.contains("gemini-2.5-flash") || lower.contains("gemini-2.0-flash") {
        return (1.1, 4.4);
    }
    if lower.contains("gemini") {
        return (9.0, 72.0);
    }
    if lower.contains("doubao") {
        return (0.8, 2.0);
    }
    if lower.contains("moonshot") || lower.contains("kimi") {
        return (4.0, 16.0);
    }
    if lower.contains("r1") {
        return (4.0, 16.0);
    }
    if lower.contains("flash") {
        return (1.1, 4.4);
    }
    (2.0, 6.0)
}

/// 解析指定模型的参考人民币单价（不区分服务商的兼容入口）。
pub fn resolve_model_pricing(model: &str, custom_pricing: &[ModelPricingRule]) -> (f64, f64) {
    resolve_model_pricing_for_provider("", model, custom_pricing)
}

pub fn estimate_cost_cny(
    provider: &str,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    custom_pricing: &[ModelPricingRule],
) -> f64 {
    let (in_rate, out_rate) = resolve_model_pricing_for_provider(provider, model, custom_pricing);
    (prompt_tokens as f64 / 1_000_000.0) * in_rate
        + (completion_tokens as f64 / 1_000_000.0) * out_rate
}

pub(crate) fn record_usage_on_date_in(
    store: &JsonStore<LlmUsageRecord>,
    date: &str,
    task_kind: &str,
    provider: &str,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    estimated: bool,
) -> Result<()> {
    let task_kind = {
        let trimmed = task_kind.trim();
        if trimmed.is_empty() {
            "other"
        } else {
            trimmed
        }
    };
    let provider = {
        let trimmed = provider.trim();
        if trimmed.is_empty() {
            "unknown"
        } else {
            trimmed
        }
    };
    let model = {
        let trimmed = model.trim();
        if trimmed.is_empty() {
            "unknown"
        } else {
            trimmed
        }
    };
    let key_id = LlmUsageRecord::build_id(date, task_kind, provider, model);
    let estimated_inc = u64::from(estimated);

    store.transaction(|records| {
        if let Some(existing) = records.iter_mut().find(|item| {
            item.date == date
                && item.task_kind == task_kind
                && item.provider == provider
                && item.model == model
        }) {
            if existing.id.is_empty() {
                existing.id = key_id;
            }
            existing.calls = existing.calls.saturating_add(1);
            existing.prompt_tokens = existing.prompt_tokens.saturating_add(prompt_tokens);
            existing.completion_tokens = existing.completion_tokens.saturating_add(completion_tokens);
            existing.estimated_calls = existing.estimated_calls.saturating_add(estimated_inc);
        } else {
            records.push(LlmUsageRecord {
                id: key_id,
                date: date.to_string(),
                task_kind: task_kind.to_string(),
                provider: provider.to_string(),
                model: model.to_string(),
                calls: 1,
                prompt_tokens,
                completion_tokens,
                estimated_calls: estimated_inc,
            });
        }
        if let Ok(anchor_date) = NaiveDate::parse_from_str(date, "%Y-%m-%d") {
            prune_records_older_than(records, anchor_date, RETENTION_DAYS);
        }
        Ok(((), true))
    })
}

/// 记录一次已完成的大模型调用，原地聚合进当日账本。
/// 写盘失败只记日志，不影响调用结果返回。
pub fn record_usage(
    task_kind: &str,
    provider: &str,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    estimated: bool,
) {
    let Some(store) = STORE.get() else {
        return;
    };
    let today = Local::now().format("%Y-%m-%d").to_string();
    if let Err(error) = record_usage_on_date_in(
        store,
        &today,
        task_kind,
        provider,
        model,
        prompt_tokens,
        completion_tokens,
        estimated,
    ) {
        let _ = crate::logger::warning(format!("记录大模型用量账本失败：{error}"));
    } else {
        let mut cache = today_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.date.as_deref() == Some(today.as_str()) {
            cache.add_tokens(&today, provider, model, prompt_tokens, completion_tokens);
        } else {
            // 跨日或尚未初始化缓存时标记失效，下次预算查询一次性从账本水合，避免丢漏当日早先记录。
            cache.invalidate();
        }
    }
}

/// 读取进程内当日累计估算花费（元 CNY）。仅在首次或跨日时从账本水合一次，后续全程走内存缓存。
pub fn today_cost_cny(custom_pricing: &[ModelPricingRule]) -> f64 {
    let Some(store) = STORE.get() else {
        return 0.0;
    };
    let today = Local::now().format("%Y-%m-%d").to_string();
    let mut cache = today_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.date.as_deref() != Some(today.as_str()) {
        let records = store.load_all().unwrap_or_default();
        cache.hydrate_from_records(&today, &records);
    }
    cache.cost_cny(custom_pricing)
}

/// 基于进程内当日缓存判断今日费用是否已达预算上限；`None` 或 `<= 0.0` 恒返回 `false`。
pub fn is_daily_budget_exceeded(
    daily_budget_cny: Option<f64>,
    custom_pricing: &[ModelPricingRule],
) -> bool {
    let Some(limit) = daily_budget_cny.filter(|limit| limit.is_finite() && *limit > 0.0) else {
        return false;
    };
    today_cost_cny(custom_pricing) >= limit
}

pub(crate) fn summarize_records(
    records: &[LlmUsageRecord],
    today: NaiveDate,
    days: u32,
    daily_budget_cny: Option<f64>,
    custom_pricing: &[ModelPricingRule],
) -> LlmUsageSummary {
    let today_str = today.format("%Y-%m-%d").to_string();
    let window_start = if days > 0 {
        Some(today - Duration::days(i64::from(days.saturating_sub(1))))
    } else {
        None
    };

    let mut total_calls: u64 = 0;
    let mut total_prompt_tokens: u64 = 0;
    let mut total_completion_tokens: u64 = 0;
    let mut total_cost_cny: f64 = 0.0;
    let mut today_tokens: u64 = 0;
    let mut today_cost_cny: f64 = 0.0;

    let mut daily_map: BTreeMap<String, LlmUsageDailyBucket> = BTreeMap::new();
    let mut task_map: BTreeMap<String, LlmUsageTaskBucket> = BTreeMap::new();
    let mut model_map: BTreeMap<String, LlmUsageModelBucket> = BTreeMap::new();

    for record in records {
        let cost = estimate_cost_cny(
            &record.provider,
            &record.model,
            record.prompt_tokens,
            record.completion_tokens,
            custom_pricing,
        );
        let tokens = record.prompt_tokens.saturating_add(record.completion_tokens);

        if record.date == today_str {
            today_tokens = today_tokens.saturating_add(tokens);
            today_cost_cny += cost;
        }

        if let Some(start) = window_start {
            let Ok(parsed_date) = NaiveDate::parse_from_str(&record.date, "%Y-%m-%d") else {
                continue;
            };
            if parsed_date < start || parsed_date > today {
                continue;
            }
        }

        total_calls = total_calls.saturating_add(record.calls);
        total_prompt_tokens = total_prompt_tokens.saturating_add(record.prompt_tokens);
        total_completion_tokens = total_completion_tokens.saturating_add(record.completion_tokens);
        total_cost_cny += cost;

        let daily_entry = daily_map
            .entry(record.date.clone())
            .or_insert_with(|| LlmUsageDailyBucket {
                date: record.date.clone(),
                calls: 0,
                prompt_tokens: 0,
                completion_tokens: 0,
                total_tokens: 0,
                estimated_cost_cny: 0.0,
            });
        daily_entry.calls = daily_entry.calls.saturating_add(record.calls);
        daily_entry.prompt_tokens = daily_entry.prompt_tokens.saturating_add(record.prompt_tokens);
        daily_entry.completion_tokens = daily_entry
            .completion_tokens
            .saturating_add(record.completion_tokens);
        daily_entry.total_tokens = daily_entry.total_tokens.saturating_add(tokens);
        daily_entry.estimated_cost_cny += cost;

        let task_entry = task_map
            .entry(record.task_kind.clone())
            .or_insert_with(|| LlmUsageTaskBucket {
                task_kind: record.task_kind.clone(),
                calls: 0,
                prompt_tokens: 0,
                completion_tokens: 0,
                total_tokens: 0,
                estimated_cost_cny: 0.0,
            });
        task_entry.calls = task_entry.calls.saturating_add(record.calls);
        task_entry.prompt_tokens = task_entry.prompt_tokens.saturating_add(record.prompt_tokens);
        task_entry.completion_tokens = task_entry
            .completion_tokens
            .saturating_add(record.completion_tokens);
        task_entry.total_tokens = task_entry.total_tokens.saturating_add(tokens);
        task_entry.estimated_cost_cny += cost;

        let model_entry = model_map
            .entry(record.model.clone())
            .or_insert_with(|| LlmUsageModelBucket {
                model: record.model.clone(),
                calls: 0,
                prompt_tokens: 0,
                completion_tokens: 0,
                total_tokens: 0,
                estimated_cost_cny: 0.0,
            });
        model_entry.calls = model_entry.calls.saturating_add(record.calls);
        model_entry.prompt_tokens = model_entry.prompt_tokens.saturating_add(record.prompt_tokens);
        model_entry.completion_tokens = model_entry
            .completion_tokens
            .saturating_add(record.completion_tokens);
        model_entry.total_tokens = model_entry.total_tokens.saturating_add(tokens);
        model_entry.estimated_cost_cny += cost;
    }

    let daily: Vec<LlmUsageDailyBucket> = daily_map.into_values().collect();
    let mut by_task: Vec<LlmUsageTaskBucket> = task_map.into_values().collect();
    by_task.sort_by(|a, b| {
        b.estimated_cost_cny
            .total_cmp(&a.estimated_cost_cny)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| a.task_kind.cmp(&b.task_kind))
    });

    let mut by_model: Vec<LlmUsageModelBucket> = model_map.into_values().collect();
    by_model.sort_by(|a, b| {
        b.estimated_cost_cny
            .total_cmp(&a.estimated_cost_cny)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| a.model.cmp(&b.model))
    });

    let normalized_budget = daily_budget_cny.filter(|limit| limit.is_finite() && *limit > 0.0);
    let budget_exceeded = normalized_budget.is_some_and(|limit| today_cost_cny >= limit);

    LlmUsageSummary {
        days,
        total_calls,
        total_prompt_tokens,
        total_completion_tokens,
        total_tokens: total_prompt_tokens.saturating_add(total_completion_tokens),
        total_cost_cny,
        today_tokens,
        today_cost_cny,
        daily_budget_cny: normalized_budget,
        budget_exceeded,
        daily,
        by_task,
        by_model,
    }
}

pub fn summarize(
    days: u32,
    daily_budget_cny: Option<f64>,
    custom_pricing: &[ModelPricingRule],
) -> LlmUsageSummary {
    let today = Local::now().date_naive();
    let records = STORE
        .get()
        .and_then(|store| store.load_all().ok())
        .unwrap_or_default();
    summarize_records(&records, today, days, daily_budget_cny, custom_pricing)
}

pub(crate) fn list_in(store: &JsonStore<LlmUsageRecord>) -> Result<Vec<LlmUsageRecord>> {
    let mut items = store.load_all()?;
    for item in &mut items {
        if item.id.trim().is_empty() {
            item.id =
                LlmUsageRecord::build_id(&item.date, &item.task_kind, &item.provider, &item.model);
        }
    }
    Ok(items)
}

pub fn list() -> Result<Vec<LlmUsageRecord>> {
    let Some(store) = STORE.get() else {
        return Ok(Vec::new());
    };
    list_in(store)
}

pub(crate) fn replace_all_in(
    store: &JsonStore<LlmUsageRecord>,
    mut items: Vec<LlmUsageRecord>,
) -> Result<()> {
    for item in &mut items {
        if item.id.trim().is_empty() {
            item.id =
                LlmUsageRecord::build_id(&item.date, &item.task_kind, &item.provider, &item.model);
        }
    }
    store.replace_all(items)
}

pub fn replace_all(items: Vec<LlmUsageRecord>) -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    let result = replace_all_in(store, items);
    invalidate_today_cache();
    result
}

pub(crate) fn merge_in(
    store: &JsonStore<LlmUsageRecord>,
    mut incoming: Vec<LlmUsageRecord>,
) -> Result<BatchResult> {
    for item in &mut incoming {
        if item.id.trim().is_empty() {
            item.id =
                LlmUsageRecord::build_id(&item.date, &item.task_kind, &item.provider, &item.model);
        }
    }
    store.batch_upsert(incoming, |existing, incoming| {
        incoming.calls > existing.calls
            || (incoming.calls == existing.calls
                && incoming
                    .prompt_tokens
                    .saturating_add(incoming.completion_tokens)
                    > existing
                        .prompt_tokens
                        .saturating_add(existing.completion_tokens))
    })
}

pub fn batch_upsert_records(incoming: Vec<LlmUsageRecord>) -> Result<BatchResult> {
    let Some(store) = STORE.get() else {
        return Ok(BatchResult::default());
    };
    let result = merge_in(store, incoming);
    invalidate_today_cache();
    result
}

pub(crate) fn clear_in(store: &JsonStore<LlmUsageRecord>) -> Result<()> {
    store.replace_all(Vec::new())
}

pub fn clear() -> Result<()> {
    let Some(store) = STORE.get() else {
        return Ok(());
    };
    let result = clear_in(store);
    invalidate_today_cache();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn estimate_tokens_handles_empty_ascii_and_cjk() {
        assert_eq!(estimate_tokens_from_text(""), 0);
        assert_eq!(estimate_tokens_from_text("   \n\t  "), 0);
        assert_eq!(estimate_tokens_from_text("OK"), 1);
        // 28 ASCII chars -> 7 tokens
        assert_eq!(estimate_tokens_from_text("Hello world, this is a test."), 7);
        // 4 CJK chars -> 6 tokens
        assert_eq!(estimate_tokens_from_text("你好世界"), 6);
        // Mixed: 4 CJK (6.0) + 8 ASCII (2.0) = 8 tokens
        assert_eq!(estimate_tokens_from_text("岗位要求RustLang"), 8);
    }

    #[test]
    fn builtin_and_custom_pricing_resolution_handles_specificity_and_overrides() {
        assert_eq!(resolve_model_pricing("deepseek-reasoner", &[]), (4.0, 16.0));
        assert_eq!(resolve_model_pricing("deepseek-r1-distill", &[]), (4.0, 16.0));
        assert_eq!(resolve_model_pricing("deepseek-chat", &[]), (2.0, 8.0));
        assert_eq!(resolve_model_pricing("gpt-4o-mini", &[]), (1.1, 4.4));
        assert_eq!(resolve_model_pricing("gpt-4o-2024-11-20", &[]), (18.0, 72.0));
        assert_eq!(resolve_model_pricing("claude-3-5-haiku-latest", &[]), (6.0, 29.0));
        assert_eq!(resolve_model_pricing("claude-sonnet-4", &[]), (22.0, 110.0));
        assert_eq!(resolve_model_pricing("gemini-2.5-flash", &[]), (1.1, 4.4));
        assert_eq!(resolve_model_pricing("gemini-2.5-pro", &[]), (9.0, 72.0));
        assert_eq!(resolve_model_pricing("qwen-flash", &[]), (0.3, 0.6));
        assert_eq!(resolve_model_pricing("qwen-turbo", &[]), (0.3, 0.6));
        assert_eq!(resolve_model_pricing("qwen-max", &[]), (2.4, 9.6));
        assert_eq!(resolve_model_pricing("qwen-plus", &[]), (0.8, 2.0));
        assert_eq!(resolve_model_pricing("glm-4-flash", &[]), (0.1, 0.1));
        assert_eq!(resolve_model_pricing("glm-4-plus", &[]), (5.0, 5.0));
        assert_eq!(resolve_model_pricing("doubao-1-5-pro", &[]), (0.8, 2.0));
        assert_eq!(resolve_model_pricing("kimi-k2", &[]), (4.0, 16.0));
        assert_eq!(resolve_model_pricing("moonshot-v1-8k", &[]), (4.0, 16.0));
        assert_eq!(resolve_model_pricing("custom-local-llama", &[]), (2.0, 6.0));

        // User custom pricing takes precedence over built-in rules
        let custom = vec![ModelPricingRule {
            model_pattern: "deepseek".to_string(),
            input_per_million_cny: 1.0,
            output_per_million_cny: 3.0,
        }];
        assert_eq!(
            resolve_model_pricing("DeepSeek-Chat", &custom),
            (1.0, 3.0)
        );
    }

    #[test]
    fn record_usage_aggregates_in_place_by_date_task_provider_model() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<LlmUsageRecord>::new(tmp.path(), LEDGER_FILE_NAME).unwrap();

        record_usage_on_date_in(
            &store,
            "2026-12-02",
            "job_match",
            "deepseek",
            "deepseek-chat",
            1_000,
            200,
            false,
        )
        .unwrap();
        record_usage_on_date_in(
            &store,
            "2026-12-02",
            "job_match",
            "deepseek",
            "deepseek-chat",
            1_500,
            300,
            true,
        )
        .unwrap();
        record_usage_on_date_in(
            &store,
            "2026-12-02",
            "greet",
            "deepseek",
            "deepseek-chat",
            500,
            100,
            false,
        )
        .unwrap();

        let rows = store.load_all().unwrap();
        assert_eq!(rows.len(), 2, "同键记录应原地合并而不膨胀行数");

        let job_match = rows.iter().find(|r| r.task_kind == "job_match").unwrap();
        assert_eq!(job_match.calls, 2);
        assert_eq!(job_match.prompt_tokens, 2_500);
        assert_eq!(job_match.completion_tokens, 500);
        assert_eq!(job_match.estimated_calls, 1);

        clear_in(&store).unwrap();
        let after_clear = store.load_all().unwrap();
        assert!(after_clear.is_empty());

        // T1-CF22-05: summarize_records after clear returns 0 calls / 0 tokens / 0.0 CNY
        let cleared_summary = summarize_records(
            &after_clear,
            NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
            7,
            Some(5.0),
            &[],
        );
        assert_eq!(cleared_summary.total_calls, 0);
        assert_eq!(cleared_summary.total_tokens, 0);
        assert!(approx_eq(cleared_summary.total_cost_cny, 0.0));
        assert_eq!(cleared_summary.today_tokens, 0);
        assert!(approx_eq(cleared_summary.today_cost_cny, 0.0));
    }

    #[test]
    fn summarize_respects_day_window_custom_pricing_and_daily_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<LlmUsageRecord>::new(tmp.path(), LEDGER_FILE_NAME).unwrap();

        // Today: 2026-12-02 -> 1M in + 500K out on deepseek-chat = 2.0 + 4.0 = 6.0 CNY
        record_usage_on_date_in(
            &store,
            "2026-12-02",
            "job_match",
            "deepseek",
            "deepseek-chat",
            1_000_000,
            500_000,
            false,
        )
        .unwrap();
        // 3 days ago: 2026-11-29 -> 1M in + 0 out on gpt-4o-mini = 1.1 CNY
        record_usage_on_date_in(
            &store,
            "2026-11-29",
            "greet",
            "openai",
            "gpt-4o-mini",
            1_000_000,
            0,
            false,
        )
        .unwrap();
        // 10 days ago: 2026-11-22 -> outside 7-day window, inside all-time (days == 0)
        record_usage_on_date_in(
            &store,
            "2026-11-22",
            "job_analysis",
            "openai",
            "gpt-4o",
            500_000,
            0,
            false,
        )
        .unwrap();

        let records = store.load_all().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();

        // 7-day window includes 2026-11-26..=2026-12-02 (excludes 2026-11-22)
        let week = summarize_records(&records, today, 7, Some(5.0), &[]);
        assert_eq!(week.days, 7);
        assert_eq!(week.total_calls, 2);
        assert_eq!(week.total_tokens, 2_500_000);
        assert!(approx_eq(week.total_cost_cny, 7.1));
        assert_eq!(week.today_tokens, 1_500_000);
        assert!(approx_eq(week.today_cost_cny, 6.0));
        assert_eq!(week.daily_budget_cny, Some(5.0));
        assert!(week.budget_exceeded, "今日 6.0 元超过 5.0 元预算上限");
        assert_eq!(week.daily.len(), 2);
        assert_eq!(week.daily[0].date, "2026-11-29");
        assert_eq!(week.daily[1].date, "2026-12-02");
        assert_eq!(week.by_task[0].task_kind, "job_match");
        assert_eq!(week.by_model[0].model, "deepseek-chat");

        // All-time (days == 0) includes all 3 dates, and higher budget is not exceeded
        let all_time = summarize_records(&records, today, 0, Some(10.0), &[]);
        assert_eq!(all_time.total_calls, 3);
        assert_eq!(all_time.daily.len(), 3);
        // 6.0 + 1.1 + 9.0 (500K * 18.0/1M) = 16.1
        assert!(approx_eq(all_time.total_cost_cny, 16.1));
        assert!(!all_time.budget_exceeded, "今日 6.0 元未超 10.0 元预算上限");

        // Custom pricing override lowers deepseek-chat today cost below 5.0 budget
        let cheap_custom = vec![ModelPricingRule {
            model_pattern: "deepseek-chat".to_string(),
            input_per_million_cny: 1.0,
            output_per_million_cny: 2.0,
        }];
        let overridden = summarize_records(&records, today, 7, Some(5.0), &cheap_custom);
        // Today = 1.0 + 1.0 = 2.0 CNY
        assert!(approx_eq(overridden.today_cost_cny, 2.0));
        assert!(!overridden.budget_exceeded);
    }

    #[test]
    fn list_replace_and_merge_handle_legacy_empty_ids_and_keep_higher_bucket() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<LlmUsageRecord>::new(tmp.path(), LEDGER_FILE_NAME).unwrap();

        replace_all_in(
            &store,
            vec![LlmUsageRecord {
                id: String::new(),
                date: "2026-12-01".into(),
                task_kind: "job_match".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 3,
                prompt_tokens: 1_000,
                completion_tokens: 200,
                estimated_calls: 0,
            }],
        )
        .unwrap();

        let listed = list_in(&store).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "2026-12-01|job_match|deepseek|deepseek-chat");

        let batch = merge_in(
            &store,
            vec![
                LlmUsageRecord {
                    id: String::new(),
                    date: "2026-12-01".into(),
                    task_kind: "job_match".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 5,
                    prompt_tokens: 2_000,
                    completion_tokens: 400,
                    estimated_calls: 1,
                },
                LlmUsageRecord {
                    id: String::new(),
                    date: "2026-12-02".into(),
                    task_kind: "greet".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 2,
                    prompt_tokens: 400,
                    completion_tokens: 100,
                    estimated_calls: 0,
                },
            ],
        )
        .unwrap();
        assert_eq!(batch.added, 1);
        assert_eq!(batch.updated, 1);

        // Stale lower-count incoming record must not downgrade existing bucket
        let stale = merge_in(
            &store,
            vec![LlmUsageRecord {
                id: String::new(),
                date: "2026-12-01".into(),
                task_kind: "job_match".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 2,
                prompt_tokens: 500,
                completion_tokens: 50,
                estimated_calls: 0,
            }],
        )
        .unwrap();
        assert_eq!(stale.added, 0);
        assert_eq!(stale.updated, 0);
        assert_eq!(list_in(&store).unwrap()[0].calls, 5);
    }

    #[test]
    fn ollama_provider_is_free_by_default_and_honors_custom_pricing_override() {
        assert!(approx_eq(
            estimate_cost_cny("ollama", "llama3.2", 1_000_000, 1_000_000, &[]),
            0.0
        ));
        assert!(approx_eq(
            estimate_cost_cny("OLLAMA", "qwen2.5:14b", 2_000_000, 1_000_000, &[]),
            0.0
        ));

        let custom = vec![ModelPricingRule {
            model_pattern: "qwen2.5".to_string(),
            input_per_million_cny: 1.5,
            output_per_million_cny: 3.0,
        }];
        assert!(approx_eq(
            estimate_cost_cny("ollama", "qwen2.5:14b", 1_000_000, 500_000, &custom),
            3.0
        ));

        // 汇总中 ollama 本地模型不触发预算超限
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let records = vec![LlmUsageRecord {
            id: LlmUsageRecord::build_id("2026-12-16", "job_match", "ollama", "qwen2.5:14b"),
            date: "2026-12-16".into(),
            task_kind: "job_match".into(),
            provider: "ollama".into(),
            model: "qwen2.5:14b".into(),
            calls: 100,
            prompt_tokens: 5_000_000,
            completion_tokens: 2_000_000,
            estimated_calls: 0,
        }];
        let summary = summarize_records(&records, today, 1, Some(0.01), &[]);
        assert!(approx_eq(summary.today_cost_cny, 0.0));
        assert!(!summary.budget_exceeded);
    }

    #[test]
    fn today_usage_cache_hydrates_increments_and_resets_across_dates() {
        let mut cache = TodayUsageCache::default();
        let records = vec![
            LlmUsageRecord {
                id: LlmUsageRecord::build_id("2026-12-15", "greet", "deepseek", "deepseek-chat"),
                date: "2026-12-15".into(),
                task_kind: "greet".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 1,
                prompt_tokens: 1_000_000,
                completion_tokens: 0,
                estimated_calls: 0,
            },
            LlmUsageRecord {
                id: LlmUsageRecord::build_id("2026-12-16", "greet", "deepseek", "deepseek-chat"),
                date: "2026-12-16".into(),
                task_kind: "greet".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 1,
                prompt_tokens: 500_000,
                completion_tokens: 0,
                estimated_calls: 0,
            },
        ];

        // 仅水合当日 2026-12-16：500K * 2.0/1M = 1.0 CNY
        cache.hydrate_from_records("2026-12-16", &records);
        assert!(approx_eq(cache.cost_cny(&[]), 1.0));

        // 增量追加同日调用 + 免费 ollama 调用
        cache.add_tokens("2026-12-16", "deepseek", "deepseek-chat", 500_000, 250_000);
        cache.add_tokens("2026-12-16", "ollama", "llama3.2", 2_000_000, 1_000_000);
        // deepseek-chat: 1M * 2.0 + 250K * 8.0 = 4.0 CNY; ollama: 0.0 CNY
        assert!(approx_eq(cache.cost_cny(&[]), 4.0));

        // 自定义定价立即生效，无需重建缓存
        let custom = vec![ModelPricingRule {
            model_pattern: "deepseek-chat".to_string(),
            input_per_million_cny: 1.0,
            output_per_million_cny: 4.0,
        }];
        assert!(approx_eq(cache.cost_cny(&custom), 2.0));

        // 跨日自动清零旧日累计
        cache.add_tokens("2026-12-17", "deepseek", "deepseek-chat", 500_000, 0);
        assert!(approx_eq(cache.cost_cny(&[]), 1.0));

        cache.invalidate();
        assert!(approx_eq(cache.cost_cny(&[]), 0.0));
        assert_eq!(cache.date, None);
    }

    #[test]
    fn record_usage_prunes_records_older_than_retention_window_without_affecting_today_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<LlmUsageRecord>::new(tmp.path(), LEDGER_FILE_NAME).unwrap();

        let anchor = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        let day_200_ago = (anchor - Duration::days(200)).format("%Y-%m-%d").to_string();
        let day_181_ago = (anchor - Duration::days(181)).format("%Y-%m-%d").to_string();
        let day_180_ago = (anchor - Duration::days(180)).format("%Y-%m-%d").to_string();
        let day_30_ago = (anchor - Duration::days(30)).format("%Y-%m-%d").to_string();
        let today = anchor.format("%Y-%m-%d").to_string();

        replace_all_in(
            &store,
            vec![
                LlmUsageRecord {
                    id: LlmUsageRecord::build_id(&day_200_ago, "greet", "deepseek", "deepseek-chat"),
                    date: day_200_ago.clone(),
                    task_kind: "greet".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 3,
                    prompt_tokens: 1_000_000,
                    completion_tokens: 0,
                    estimated_calls: 0,
                },
                LlmUsageRecord {
                    id: LlmUsageRecord::build_id(&day_181_ago, "job_match", "deepseek", "deepseek-chat"),
                    date: day_181_ago.clone(),
                    task_kind: "job_match".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 2,
                    prompt_tokens: 500_000,
                    completion_tokens: 0,
                    estimated_calls: 0,
                },
                LlmUsageRecord {
                    id: LlmUsageRecord::build_id(&day_180_ago, "job_match", "deepseek", "deepseek-chat"),
                    date: day_180_ago.clone(),
                    task_kind: "job_match".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 1,
                    prompt_tokens: 250_000,
                    completion_tokens: 0,
                    estimated_calls: 0,
                },
                LlmUsageRecord {
                    id: LlmUsageRecord::build_id(&day_30_ago, "reply", "openai", "gpt-4o-mini"),
                    date: day_30_ago.clone(),
                    task_kind: "reply".into(),
                    provider: "openai".into(),
                    model: "gpt-4o-mini".into(),
                    calls: 4,
                    prompt_tokens: 100_000,
                    completion_tokens: 50_000,
                    estimated_calls: 0,
                },
                LlmUsageRecord {
                    id: LlmUsageRecord::build_id(&today, "greet", "deepseek", "deepseek-chat"),
                    date: today.clone(),
                    task_kind: "greet".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 1,
                    prompt_tokens: 500_000,
                    completion_tokens: 0,
                    estimated_calls: 0,
                },
            ],
        )
        .unwrap();

        // 先水合当日内存缓存：500K * 2.0/1M = 1.0 CNY
        let mut cache = TodayUsageCache::default();
        cache.hydrate_from_records(&today, &store.load_all().unwrap());
        assert!(approx_eq(cache.cost_cny(&[]), 1.0));

        // 写入当日新记录：触发 180 天滚动裁剪，同时增量更新当日缓存
        record_usage_on_date_in(
            &store,
            &today,
            "greet",
            "deepseek",
            "deepseek-chat",
            500_000,
            250_000,
            false,
        )
        .unwrap();
        cache.add_tokens(&today, "deepseek", "deepseek-chat", 500_000, 250_000);

        let rows = store.load_all().unwrap();
        let dates: Vec<&str> = rows.iter().map(|row| row.date.as_str()).collect();
        assert!(!dates.contains(&day_200_ago.as_str()), "超过 180 天的旧记录应被裁剪");
        assert!(!dates.contains(&day_181_ago.as_str()), "181 天前的边界外记录应被裁剪");
        assert!(dates.contains(&day_180_ago.as_str()), "恰好 180 天边界记录应保留");
        assert!(dates.contains(&day_30_ago.as_str()), "近期 30 天记录应保留");
        assert!(dates.contains(&today.as_str()), "当日记录应保留");
        assert_eq!(rows.len(), 3);

        let today_row = rows.iter().find(|row| row.date == today).unwrap();
        assert_eq!(today_row.calls, 2);
        assert_eq!(today_row.prompt_tokens, 1_000_000);
        assert_eq!(today_row.completion_tokens, 250_000);

        // 当日缓存（增量更新与重新从裁剪后的账本水合）完全一致：1M * 2.0 + 250K * 8.0 = 4.0 CNY
        assert!(approx_eq(cache.cost_cny(&[]), 4.0));
        let mut rehydrated = TodayUsageCache::default();
        rehydrated.hydrate_from_records(&today, &rows);
        assert!(approx_eq(rehydrated.cost_cny(&[]), 4.0));
    }

    #[test]
    fn prune_older_than_in_handles_noop_and_preserves_unparseable_dates() {
        let tmp = tempfile::tempdir().unwrap();
        let store = JsonStore::<LlmUsageRecord>::new(tmp.path(), LEDGER_FILE_NAME).unwrap();
        let anchor = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();

        replace_all_in(
            &store,
            vec![
                LlmUsageRecord {
                    id: "2026-12-10|greet|deepseek|deepseek-chat".into(),
                    date: "2026-12-10".into(),
                    task_kind: "greet".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 1,
                    prompt_tokens: 100,
                    completion_tokens: 20,
                    estimated_calls: 0,
                },
                LlmUsageRecord {
                    id: "legacy-malformed|greet|deepseek|deepseek-chat".into(),
                    date: "legacy-malformed".into(),
                    task_kind: "greet".into(),
                    provider: "deepseek".into(),
                    model: "deepseek-chat".into(),
                    calls: 1,
                    prompt_tokens: 100,
                    completion_tokens: 20,
                    estimated_calls: 0,
                },
            ],
        )
        .unwrap();

        assert_eq!(prune_older_than_in(&store, anchor, RETENTION_DAYS).unwrap(), 0);
        assert_eq!(store.load_all().unwrap().len(), 2);

        // 再插入一条过期记录后显式裁剪
        merge_in(
            &store,
            vec![LlmUsageRecord {
                id: "2025-01-01|greet|deepseek|deepseek-chat".into(),
                date: "2025-01-01".into(),
                task_kind: "greet".into(),
                provider: "deepseek".into(),
                model: "deepseek-chat".into(),
                calls: 1,
                prompt_tokens: 100,
                completion_tokens: 20,
                estimated_calls: 0,
            }],
        )
        .unwrap();
        assert_eq!(prune_older_than_in(&store, anchor, RETENTION_DAYS).unwrap(), 1);
        let remaining = store.load_all().unwrap();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().any(|row| row.date == "legacy-malformed"));
    }
}
