use std::collections::{HashMap, HashSet};

use chrono::Local;
use serde::Serialize;

use crate::command::base::CommandResult;
use crate::config;
use crate::dao::model::{InterviewJobAnalysis, InterviewPrepPack, InterviewRound, JobDetail};
use crate::dao::{analysis_dao, chat_message_dao, job_detail_dao, sync_state_dao};

use super::export::format_offer_package_summary;
use super::{format_chat_context, resolve_job_profile_configs};

#[tauri::command]
pub async fn job_analyze(
    app_handle: tauri::AppHandle,
    job_id: String,
) -> CommandResult<InterviewJobAnalysis> {
    let job = match job_detail_dao::get_by_id(&job_id) {
        Ok(Some(j)) => j,
        Ok(None) => return CommandResult::err(format!("岗位不存在: {}", job_id)),
        Err(e) => return CommandResult::err(e.to_string()),
    };

    let app_config = match config::load_app_config_inner(app_handle) {
        Ok(c) => c,
        Err(e) => return CommandResult::err(format!("加载配置失败: {}", e)),
    };

    match analyze_job(&job, &app_config).await {
        Ok(analysis) => CommandResult::ok(analysis),
        Err(error) => CommandResult::err(error.to_string()),
    }
}

const BATCH_ANALYSIS_CONCURRENCY: usize = 3;
pub const BATCH_ANALYSIS_PROGRESS_EVENT: &str = "job-analyze-batch-progress";

#[derive(Debug, Default, Serialize)]
pub struct BatchAnalysisResult {
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    /// 「岗位名：原因」形式的失败摘要，界面直接展示
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BatchAnalysisProgress {
    pub completed: usize,
    pub total: usize,
    pub analyzed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub current_job_id: String,
    pub current_job_title: String,
    pub budget_exceeded: bool,
}

fn is_budget_exceeded_error_message(message: &str) -> bool {
    message.contains("每日预算上限") || message.contains("预算上限")
}

#[cfg(test)]
async fn run_batch_analysis_with<L, A, F, Fut>(
    job_ids: Vec<String>,
    skip_analyzed: bool,
    load_job: L,
    load_analysis: A,
    run_analyze: F,
) -> BatchAnalysisResult
where
    L: Fn(&str) -> anyhow::Result<Option<JobDetail>>,
    A: Fn(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    F: Fn(JobDetail) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<InterviewJobAnalysis>>,
{
    run_batch_analysis_with_progress(
        job_ids,
        skip_analyzed,
        BATCH_ANALYSIS_CONCURRENCY,
        load_job,
        load_analysis,
        run_analyze,
        |_| {},
    )
    .await
}

async fn run_batch_analysis_with_progress<L, A, F, Fut, P>(
    job_ids: Vec<String>,
    skip_analyzed: bool,
    concurrency: usize,
    load_job: L,
    load_analysis: A,
    run_analyze: F,
    on_progress: P,
) -> BatchAnalysisResult
where
    L: Fn(&str) -> anyhow::Result<Option<JobDetail>>,
    A: Fn(&str) -> anyhow::Result<Option<InterviewJobAnalysis>>,
    F: Fn(JobDetail) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<InterviewJobAnalysis>>,
    P: Fn(BatchAnalysisProgress),
{
    use futures::stream::{self, StreamExt};
    use std::sync::atomic::{AtomicBool, Ordering};

    enum BatchItemOutcome {
        Analyzed {
            job_id: String,
            job_title: String,
        },
        Skipped {
            job_id: String,
            job_title: String,
        },
        Failed {
            index: usize,
            job_id: String,
            job_title: String,
            reason: String,
            budget_exceeded: bool,
        },
    }

    let total = job_ids.len();
    if total == 0 {
        return BatchAnalysisResult::default();
    }

    let effective_concurrency = concurrency.max(1);
    let budget_tripped = AtomicBool::new(false);
    let load_job = &load_job;
    let load_analysis = &load_analysis;
    let run_analyze = &run_analyze;
    let budget_tripped_ref = &budget_tripped;

    let mut stream = stream::iter(job_ids.into_iter().enumerate())
        .map(|(index, job_id)| async move {
            if budget_tripped_ref.load(Ordering::SeqCst) {
                return BatchItemOutcome::Skipped {
                    job_id,
                    job_title: String::new(),
                };
            }
            let job = match load_job(&job_id) {
                Ok(Some(job)) => job,
                Ok(None) => {
                    return BatchItemOutcome::Failed {
                        index,
                        job_title: String::new(),
                        reason: format!("{job_id}：岗位不存在"),
                        job_id,
                        budget_exceeded: false,
                    };
                }
                Err(error) => {
                    return BatchItemOutcome::Failed {
                        index,
                        job_title: String::new(),
                        reason: format!("{job_id}：{error}"),
                        job_id,
                        budget_exceeded: false,
                    };
                }
            };
            let job_title = job.title.clone();
            if skip_analyzed
                && matches!(
                    load_analysis(&job_id),
                    Ok(Some(existing))
                        if existing.parse_error.is_none()
                            && !existing.fit_summary.trim().is_empty()
                )
            {
                return BatchItemOutcome::Skipped { job_id, job_title };
            }
            // 与后台 auto_analysis 共用进程内在途去重守卫，避免同一岗位并发撞单
            let Some(_in_flight_guard) = crate::auto_analysis::try_acquire_in_flight(&job.id)
            else {
                return BatchItemOutcome::Skipped { job_id, job_title };
            };
            if budget_tripped_ref.load(Ordering::SeqCst) {
                return BatchItemOutcome::Skipped { job_id, job_title };
            }
            match run_analyze(job).await {
                Ok(analysis) if analysis.parse_error.is_none() => {
                    let _ = crate::logger::info(format!(
                        "已分析岗位「{}」，匹配度 {} 分",
                        job_title, analysis.match_score
                    ));
                    BatchItemOutcome::Analyzed { job_id, job_title }
                }
                Ok(_) => BatchItemOutcome::Failed {
                    index,
                    job_id,
                    reason: format!("{job_title}：模型输出解析不完整"),
                    job_title,
                    budget_exceeded: false,
                },
                Err(error) => {
                    let err_text = error.to_string();
                    let hit_budget = is_budget_exceeded_error_message(&err_text);
                    if hit_budget {
                        budget_tripped_ref.store(true, Ordering::SeqCst);
                    }
                    BatchItemOutcome::Failed {
                        index,
                        job_id,
                        reason: format!("{job_title}：{err_text}"),
                        job_title,
                        budget_exceeded: hit_budget,
                    }
                }
            }
        })
        .buffer_unordered(effective_concurrency);

    let mut result = BatchAnalysisResult::default();
    let mut indexed_failures: Vec<(usize, String)> = Vec::new();
    let mut completed = 0usize;
    let mut any_budget_exceeded = false;

    while let Some(outcome) = stream.next().await {
        completed += 1;
        let (current_job_id, current_job_title) = match outcome {
            BatchItemOutcome::Analyzed { job_id, job_title } => {
                result.analyzed += 1;
                (job_id, job_title)
            }
            BatchItemOutcome::Skipped { job_id, job_title } => {
                result.skipped += 1;
                (job_id, job_title)
            }
            BatchItemOutcome::Failed {
                index,
                job_id,
                job_title,
                reason,
                budget_exceeded,
            } => {
                result.failed += 1;
                indexed_failures.push((index, reason));
                if budget_exceeded {
                    any_budget_exceeded = true;
                }
                (job_id, job_title)
            }
        };

        on_progress(BatchAnalysisProgress {
            completed,
            total,
            analyzed: result.analyzed,
            skipped: result.skipped,
            failed: result.failed,
            current_job_id,
            current_job_title,
            budget_exceeded: any_budget_exceeded || budget_tripped.load(Ordering::SeqCst),
        });
    }

    indexed_failures.sort_by_key(|(index, _)| *index);
    result.failures = indexed_failures
        .into_iter()
        .map(|(_, reason)| reason)
        .collect();
    result
}

/// 批量分析选中的岗位。
///
/// 采用受控低并发（上限 3），并与后台自动分析共用进程内在途去重；
/// 命中每日预算上限时立即熔断剩余队列，并通过 `job-analyze-batch-progress` 实时上报进度。
#[tauri::command]
pub async fn job_analyze_batch(
    app_handle: tauri::AppHandle,
    job_ids: Vec<String>,
    skip_analyzed: Option<bool>,
) -> CommandResult<BatchAnalysisResult> {
    use tauri::Emitter;

    let app_config = match config::load_app_config_inner(app_handle.clone()) {
        Ok(c) => c,
        Err(e) => return CommandResult::err(format!("加载配置失败: {}", e)),
    };
    if app_config.llm_chain().is_empty() {
        return CommandResult::err(if app_config.llm_configured() {
            "大模型已停用，请先启用模型服务".to_string()
        } else {
            "请先配置大模型服务".to_string()
        });
    }
    let skip_analyzed = skip_analyzed.unwrap_or(true);
    let emitter = app_handle.clone();
    let result = run_batch_analysis_with_progress(
        job_ids,
        skip_analyzed,
        BATCH_ANALYSIS_CONCURRENCY,
        |job_id| job_detail_dao::get_by_id(job_id),
        |job_id| analysis_dao::get_by_job_id(job_id),
        |job| {
            let cfg = &app_config;
            async move { analyze_job(&job, cfg).await }
        },
        move |progress| {
            let _ = emitter.emit(BATCH_ANALYSIS_PROGRESS_EVENT, progress);
        },
    )
    .await;

    CommandResult::ok(result)
}

const PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS: usize = 4_000;

/// 保留沟通上下文末尾（最近）不超过 `max_chars` 个字符，按 UTF-8 字符边界安全截断。
fn truncate_chat_context_tail(text: &str, max_chars: usize) -> String {
    if max_chars == 0 || text.is_empty() {
        return String::new();
    }
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text.to_string();
    }
    let skip_chars = total_chars - max_chars;
    let byte_start = text
        .char_indices()
        .nth(skip_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    text[byte_start..].to_string()
}

fn build_persisted_analysis(
    job_id: String,
    analyzed_at: String,
    output: crate::agent::tasks::JobAnalysisOutput,
    chat_context: &str,
    raw_response: String,
    parse_error: Option<String>,
) -> InterviewJobAnalysis {
    let persisted_raw = if parse_error.is_some() {
        raw_response
    } else {
        String::new()
    };
    let persisted_chat_context =
        truncate_chat_context_tail(chat_context, PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS);
    InterviewJobAnalysis {
        job_id,
        analyzed_at,
        fit_summary: output.fit_summary,
        match_score: output.match_score,
        strengths: output.strengths,
        risks: output.risks,
        skill_matrix: output.skill_matrix,
        likely_questions: output.likely_questions,
        questions_to_ask_interviewer: output.questions_to_ask_interviewer,
        search_summary: String::new(),
        search_sources: vec![],
        chat_context: persisted_chat_context,
        raw_response: persisted_raw,
        parse_error,
        prep_pack: None,
    }
}

/// 跑一次岗位分析并落库。
///
/// 界面手动触发和 RPA 自动触发共用这条路径，区别只在于谁提供配置快照——
/// 自动触发时配置来自任务绑定的方案快照，不能再回头去读当前界面上的配置。
pub async fn analyze_job(
    job: &JobDetail,
    app_config: &config::AppRuntimeConfig,
) -> anyhow::Result<InterviewJobAnalysis> {
    let job_id = job.id.clone();
    let (resume_config, replay_config) = resolve_job_profile_configs(job, app_config);
    let resume_context = resume_config.resume_content.clone().unwrap_or_default();
    let background_context = replay_config.background_context.clone().unwrap_or_default();
    let chat_messages = match chat_message_dao::find_by_job_id(&job_id) {
        Ok(mut messages) => {
            messages.sort_by_key(|message| message.time);
            messages
        }
        Err(e) => anyhow::bail!("加载沟通记录失败: {}", e),
    };
    let chat_context = format_chat_context(&chat_messages);

    // 走专用 JobAnalysisTask：单趟替换外部文本避免 `{{var}}` 炸渲染，
    // 内置 `extract_json` + `#[serde(default)]` + Agent 2 轮自动返工自愈。
    let task = crate::agent::tasks::JobAnalysisTask::new(
        job,
        &resume_context,
        &background_context,
        &chat_context,
    );
    let outcome = match crate::agent::run(&task, app_config).await {
        Ok(outcome) => outcome,
        Err(e) => anyhow::bail!("生成分析失败: {}", e),
    };
    let analyzed_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let analysis = build_persisted_analysis(
        job_id.clone(),
        analyzed_at,
        outcome.output,
        &chat_context,
        outcome.raw,
        None,
    );

    let saved = analysis_dao::upsert_analysis(analysis)
        .map_err(|e| anyhow::anyhow!("保存分析结果失败: {}", e))?;

    Ok(saved)
}

fn format_prior_rounds_feedback(rounds: &[InterviewRound]) -> String {
    rounds
        .iter()
        .filter_map(|round| {
            let notes = round.notes.as_deref().map(str::trim).unwrap_or("");
            let outcome = round.outcome.as_deref().map(str::trim).unwrap_or("");
            let interviewer = round.interviewer.as_deref().map(str::trim).unwrap_or("");
            let scheduled_at = round.scheduled_at.as_deref().map(str::trim).unwrap_or("");
            let has_feedback = !notes.is_empty() || matches!(outcome, "passed" | "rejected");
            if !has_feedback {
                return None;
            }
            let round_name = if round.round_name.trim().is_empty() {
                "历史轮次"
            } else {
                round.round_name.trim()
            };
            let mut parts = vec![format!("轮次：{round_name}")];
            if !scheduled_at.is_empty() {
                parts.push(format!("时间：{scheduled_at}"));
            }
            if !interviewer.is_empty() {
                parts.push(format!("面试官：{interviewer}"));
            }
            if !outcome.is_empty() {
                parts.push(format!("结果：{outcome}"));
            }
            if !notes.is_empty() {
                parts.push(format!("复盘笔记：{notes}"));
            }
            Some(parts.join("｜"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_target_round(job: &JobDetail, requested: Option<&str>) -> String {
    if let Some(explicit) = requested.map(str::trim).filter(|value| !value.is_empty()) {
        return explicit.to_string();
    }
    if let Some(upcoming) = job.interview_rounds.iter().find(|round| {
        matches!(
            round.outcome.as_deref().map(str::trim),
            None | Some("") | Some("scheduled") | Some("pending")
        ) && !round.round_name.trim().is_empty()
    }) {
        return upcoming.round_name.trim().to_string();
    }
    let passed_count = job
        .interview_rounds
        .iter()
        .filter(|round| round.outcome.as_deref().map(str::trim) == Some("passed"))
        .count();
    match passed_count {
        0 => "一面".to_string(),
        1 => "二面".to_string(),
        2 => "三面".to_string(),
        _ => "终面 / HR面".to_string(),
    }
}

#[cfg(test)]
fn persist_prep_pack_in(
    store: &crate::dao::store::JsonStore<InterviewJobAnalysis>,
    job_id: &str,
    pack: &InterviewPrepPack,
) -> anyhow::Result<()> {
    analysis_dao::upsert_prep_pack_in(store, job_id, pack)
}

fn persist_prep_pack(job_id: &str, pack: &InterviewPrepPack) -> anyhow::Result<()> {
    analysis_dao::upsert_prep_pack(job_id, pack)
}

/// 按需为指定岗位和面试轮次生成 AI 面试准备包，并持久化到 `InterviewJobAnalysis.prep_pack`。
#[tauri::command]
pub async fn job_generate_interview_prep(
    app_handle: tauri::AppHandle,
    job_id: String,
    target_round: Option<String>,
) -> CommandResult<InterviewPrepPack> {
    let job = match job_detail_dao::get_by_id(&job_id) {
        Ok(Some(job)) => job,
        Ok(None) => return CommandResult::err(format!("岗位不存在: {}", job_id)),
        Err(error) => return CommandResult::err(error.to_string()),
    };

    let app_config = match config::load_app_config_inner(app_handle) {
        Ok(cfg) => cfg,
        Err(error) => return CommandResult::err(format!("加载配置失败: {}", error)),
    };

    let (resume_config, replay_config) = resolve_job_profile_configs(&job, &app_config);
    let resume_context = resume_config.resume_content.clone().unwrap_or_default();
    let mut background_context = replay_config.background_context.clone().unwrap_or_default();
    if let Some(notes) = job.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !background_context.trim().is_empty() {
            background_context.push_str("\n\n");
        }
        background_context.push_str("岗位个人备注：");
        background_context.push_str(notes);
    }

    let mut chat_messages = chat_message_dao::find_by_job_id(&job_id).unwrap_or_default();
    chat_messages.sort_by_key(|message| (message.time, message.mid));
    let recent_start = chat_messages.len().saturating_sub(20);
    let mut chat_context = format_chat_context(&chat_messages[recent_start..]);
    if chat_context.trim().is_empty() {
        if let Some(preview) = sync_state_dao::get_signal(&job_id)
            .and_then(|s| s.last_message_preview)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
        {
            chat_context = format!("最近同步消息预览：{preview}");
        }
    }

    let prior_notes = format_prior_rounds_feedback(&job.interview_rounds);
    let prior_round_feedback_used = !prior_notes.is_empty();
    let resolved_round = resolve_target_round(&job, target_round.as_deref());

    let task = crate::agent::tasks::InterviewPrepTask::new(
        &job,
        &resolved_round,
        &resume_context,
        &background_context,
        &chat_context,
        &prior_notes,
    );
    let outcome = match crate::agent::run(&task, &app_config).await {
        Ok(outcome) => outcome,
        Err(error) => return CommandResult::err(format!("生成面试准备包失败: {}", error)),
    };

    let generated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let output = outcome.output;
    let pack = InterviewPrepPack {
        generated_at,
        target_round: resolved_round,
        resume_tailor_diffs: output.resume_tailor_diffs,
        star_pitches: output.star_pitches,
        salary_anchor: output.salary_anchor,
        next_round_focus: output.next_round_focus,
        interviewer_questions: output.interviewer_questions,
        prior_round_feedback_used,
    };

    if let Err(error) = persist_prep_pack(&job_id, &pack) {
        return CommandResult::err(format!("保存面试准备包失败: {}", error));
    }

    CommandResult::ok(pack)
}

const MAX_OFFER_ADVISOR_JOBS: usize = 8;
const OFFER_ADVISOR_RESUME_MAX_CHARS: usize = 2_500;

fn build_offer_advisor_context(
    jobs: &[JobDetail],
    analyses: &[InterviewJobAnalysis],
    job_ids: &[String],
    target_job_id: Option<&str>,
) -> Result<(String, String, JobDetail), crate::error::AppError> {
    let mut seen = HashSet::new();
    let mut ordered_ids = Vec::new();
    for raw in job_ids {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            ordered_ids.push(trimmed.to_string());
            if ordered_ids.len() >= MAX_OFFER_ADVISOR_JOBS {
                break;
            }
        }
    }
    if ordered_ids.is_empty() {
        return Err(crate::error::AppError::validation(
            "请至少选择 1 个 Offer 岗位进行对比分析",
        ));
    }

    let jobs_by_id: HashMap<&str, &JobDetail> =
        jobs.iter().map(|job| (job.id.as_str(), job)).collect();
    let analyses_by_id: HashMap<&str, &InterviewJobAnalysis> = analyses
        .iter()
        .filter(|analysis| {
            analysis.parse_error.is_none() && !analysis.fit_summary.trim().is_empty()
        })
        .map(|analysis| (analysis.job_id.as_str(), analysis))
        .collect();

    let selected: Vec<&JobDetail> = ordered_ids
        .iter()
        .filter_map(|id| jobs_by_id.get(id.as_str()).copied())
        .collect();
    if selected.is_empty() {
        return Err(crate::error::AppError::validation(
            "未找到可对比的 Offer 岗位",
        ));
    }

    let target_job = target_job_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .and_then(|tid| selected.iter().copied().find(|job| job.id == tid))
        .unwrap_or(selected[0]);

    let target_company_name = if target_job.company_name.trim().is_empty() {
        "目标公司"
    } else {
        target_job.company_name.trim()
    };
    let target_company = if target_job.title.trim().is_empty() {
        format!("{target_company_name}（job_id: {}）", target_job.id)
    } else {
        format!(
            "{target_company_name} · {}（job_id: {}）",
            target_job.title.trim(),
            target_job.id
        )
    };

    let mut sections = Vec::with_capacity(selected.len());
    for (idx, job) in selected.iter().enumerate() {
        let company = if job.company_name.trim().is_empty() {
            "未命名公司"
        } else {
            job.company_name.trim()
        };
        let title = if job.title.trim().is_empty() {
            "未命名岗位"
        } else {
            job.title.trim()
        };
        let mut lines = vec![format!(
            "### Offer {}: {} — {}（job_id: {}）",
            idx + 1,
            company,
            title,
            job.id
        )];
        if !job.salary.trim().is_empty() {
            lines.push(format!("- JD 标示薪资：{}", job.salary.trim()));
        }
        if let Some(loc) = job
            .location
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            lines.push(format!("- 工作地点：{loc}"));
        }
        if let Some(offer) = job.offer_package.as_ref() {
            let summary = format_offer_package_summary(offer);
            if !summary.is_empty() {
                lines.push(format!("- Offer 方案：{summary}"));
            }
        } else {
            lines.push("- Offer 方案：尚未录入详细薪资结构".to_string());
        }
        if let Some(analysis) = analyses_by_id.get(job.id.as_str()) {
            lines.push(format!(
                "- AI 匹配度：{} 分｜结论：{}",
                analysis.match_score,
                analysis.fit_summary.trim()
            ));
            let strengths: Vec<&str> = analysis
                .strengths
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .take(4)
                .collect();
            if !strengths.is_empty() {
                lines.push(format!("- 岗位优势：{}", strengths.join("；")));
            }
            let risks: Vec<&str> = analysis
                .risks
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .take(4)
                .collect();
            if !risks.is_empty() {
                lines.push(format!("- 潜在风险：{}", risks.join("；")));
            }
        }
        let tags: Vec<&str> = job
            .tags
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect();
        if !tags.is_empty() {
            lines.push(format!("- 自定义标签：{}", tags.join(" / ")));
        }
        if let Some(notes) = job
            .notes
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            lines.push(format!("- 个人备注：{notes}"));
        }
        sections.push(lines.join("\n"));
    }

    Ok((sections.join("\n\n"), target_company, target_job.clone()))
}

async fn generate_offer_advice_with_config(
    jobs: &[JobDetail],
    analyses: &[InterviewJobAnalysis],
    job_ids: &[String],
    target_job_id: Option<&str>,
    cfg: &config::AppRuntimeConfig,
) -> Result<crate::agent::tasks::OfferAdvisorReport, crate::error::AppError> {
    let (offers_summary, target_company, target_job) =
        build_offer_advisor_context(jobs, analyses, job_ids, target_job_id)?;

    if cfg.llm_chain().is_empty() {
        return Err(if cfg.llm_configured() && !cfg.llm_active() {
            crate::error::AppError::configuration("大模型已停用，请先启用模型服务")
        } else {
            crate::error::AppError::configuration("请先配置大模型服务")
        });
    }

    let (resume_config, _) = resolve_job_profile_configs(&target_job, cfg);
    let resume_excerpt: String = resume_config
        .resume_content
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .chars()
        .take(OFFER_ADVISOR_RESUME_MAX_CHARS)
        .collect();

    let task = crate::agent::tasks::OfferAdvisorTask::new(
        &offers_summary,
        &target_company,
        &resume_excerpt,
    );
    let outcome = crate::llm::service::with_task_kind(
        "offer_advisor",
        crate::agent::AgentRunner::new(cfg).run(&task),
    )
    .await?;
    Ok(outcome.output)
}

/// 按需对选中的多个 Offer 进行综合权衡分析，并针对目标公司生成只读谈薪话术。
#[tauri::command]
pub async fn job_generate_offer_advice(
    app_handle: tauri::AppHandle,
    job_ids: Vec<String>,
    target_job_id: Option<String>,
) -> CommandResult<crate::agent::tasks::OfferAdvisorReport> {
    let jobs = job_detail_dao::try_list_shared();
    let analyses = analysis_dao::try_list_shared();
    let cfg = match config::load_app_config_inner(app_handle) {
        Ok(cfg) => cfg,
        Err(error) => return CommandResult::err(error),
    };
    match generate_offer_advice_with_config(
        &jobs,
        &analyses,
        &job_ids,
        target_job_id.as_deref(),
        &cfg,
    )
    .await
    {
        Ok(report) => CommandResult::ok(report),
        Err(error) => CommandResult::err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::job::overview::build_job_search_overview_from;
    use crate::command::job::test_fixtures::job;
    use crate::dao::model::OfferPackage;
    use crate::dao::store::JsonStore;
    use crate::utils::cn_datetime::parse_local_datetime;

    #[test]
    fn multi_profile_resume_resolution_picks_job_profile_id_and_falls_back_to_default() {
        let mut cfg = crate::config::default_app_config();
        cfg.job_profiles[0].resume_config.resume_content = Some("默认简历：Java 架构".into());
        cfg.job_profiles[0].replay_config.background_context = Some("默认背景".into());
        cfg.resume_config = cfg.job_profiles[0].resume_config.clone();
        cfg.replay_config = cfg.job_profiles[0].replay_config.clone();

        let mut rust_profile = cfg.job_profiles[0].clone();
        rust_profile.id = "profile-rust".into();
        rust_profile.name = "Rust 方向".into();
        rust_profile.resume_config.resume_content = Some("Rust 简历：Tokio 与分布式系统".into());
        rust_profile.replay_config.background_context = Some("Rust 期望薪资 40K".into());
        cfg.job_profiles.push(rust_profile);

        // Matches job.profile_id
        let mut rust_job = job("j-rust");
        rust_job.profile_id = Some("profile-rust".into());
        let (resume, replay) = resolve_job_profile_configs(&rust_job, &cfg);
        assert_eq!(
            resume.resume_content.as_deref(),
            Some("Rust 简历：Tokio 与分布式系统")
        );
        assert_eq!(
            replay.background_context.as_deref(),
            Some("Rust 期望薪资 40K")
        );

        // Missing profile_id falls back to default
        let no_profile_job = job("j-default");
        let (resume, replay) = resolve_job_profile_configs(&no_profile_job, &cfg);
        assert_eq!(
            resume.resume_content.as_deref(),
            Some("默认简历：Java 架构")
        );
        assert_eq!(replay.background_context.as_deref(), Some("默认背景"));

        // Unknown profile_id falls back to default
        let mut unknown_job = job("j-unknown");
        unknown_job.profile_id = Some("deleted-profile".into());
        let (resume, _) = resolve_job_profile_configs(&unknown_job, &cfg);
        assert_eq!(
            resume.resume_content.as_deref(),
            Some("默认简历：Java 架构")
        );
    }

    #[test]
    fn persist_prep_pack_creates_shell_and_updates_existing_without_inflating_overview() {
        let dir = tempfile::tempdir().unwrap();
        let analyses_store =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();

        let pack = InterviewPrepPack {
            generated_at: "2026-12-02 15:30:00".into(),
            target_round: "二面".into(),
            salary_anchor: "建议锚定 42K*15 薪".into(),
            next_round_focus: vec!["分布式一致性".into()],
            interviewer_questions: vec!["团队今年重点技术债是什么？".into()],
            prior_round_feedback_used: true,
            ..Default::default()
        };

        // 1. 尚无分析记录时，自动创建壳记录承载 prep_pack
        persist_prep_pack_in(&analyses_store, "j-shell", &pack).unwrap();
        let shell = analyses_store.get_by_id("j-shell").unwrap().unwrap();
        assert_eq!(shell.prep_pack.as_ref(), Some(&pack));
        assert!(shell.fit_summary.is_empty());

        // 壳记录不应被计入总览已分析数
        let now = parse_local_datetime("2026-12-02 16:00:00").unwrap();
        let mut shell_job = job("j-shell");
        shell_job.created_at = "2026-12-02 10:00:00".into();
        shell_job.updated_at = "2026-12-02 10:00:00".into();
        let overview = build_job_search_overview_from(
            &[shell_job],
            &[],
            &[shell],
            &HashMap::new(),
            7,
            80,
            now,
        );
        assert_eq!(overview.metrics.analyzed_jobs, 0);
        assert_eq!(overview.metrics.high_match_jobs, 0);

        // 2. 已有完整分析记录时，仅更新 prep_pack，完整保留原匹配分与总结
        analyses_store
            .insert(InterviewJobAnalysis {
                job_id: "j-existing".into(),
                analyzed_at: "2026-12-02 11:00:00".into(),
                fit_summary: "核心经历高度契合".into(),
                match_score: 91,
                strengths: vec!["Rust".into()],
                risks: vec![],
                skill_matrix: vec![],
                likely_questions: vec![],
                questions_to_ask_interviewer: vec![],
                search_summary: String::new(),
                search_sources: vec![],
                chat_context: String::new(),
                raw_response: "{}".into(),
                parse_error: None,
                prep_pack: None,
            })
            .unwrap();
        persist_prep_pack_in(&analyses_store, "j-existing", &pack).unwrap();
        let updated = analyses_store.get_by_id("j-existing").unwrap().unwrap();
        assert_eq!(updated.match_score, 91);
        assert_eq!(updated.fit_summary, "核心经历高度契合");
        assert_eq!(updated.prep_pack.as_ref(), Some(&pack));

        // 3. 验证历史轮次反馈格式化与目标轮次推断
        let mut round_job = job("j-rounds");
        round_job.interview_rounds = vec![
            InterviewRound {
                id: "r1".into(),
                round_name: "一面".into(),
                scheduled_at: Some("2026-12-01 14:00".into()),
                interviewer: Some("李工".into()),
                meeting_link: None,
                outcome: Some("passed".into()),
                notes: Some("深入追问了异步运行时与内存模型".into()),
            },
            InterviewRound {
                id: "r2".into(),
                round_name: "二面架构".into(),
                scheduled_at: Some("2026-12-03 15:00".into()),
                interviewer: None,
                meeting_link: None,
                outcome: Some("scheduled".into()),
                notes: None,
            },
        ];
        let feedback = format_prior_rounds_feedback(&round_job.interview_rounds);
        assert!(feedback.contains("一面"));
        assert!(feedback.contains("异步运行时与内存模型"));
        assert!(!feedback.contains("二面架构"));
        assert_eq!(resolve_target_round(&round_job, None), "二面架构");
        assert_eq!(resolve_target_round(&round_job, Some("HR面")), "HR面");
    }

    #[tokio::test]
    async fn run_batch_analysis_with_aggregates_partial_failures_and_preserves_success() {
        // T2-CF11-04
        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let analyses_store =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();

        for id in ["j-ok", "j-timeout", "j-unconfigured"] {
            jobs_store.insert(job(id)).unwrap();
        }

        let res = run_batch_analysis_with(
            vec![
                "j-ok".to_string(),
                "j-timeout".to_string(),
                "j-unconfigured".to_string(),
            ],
            true,
            |id| jobs_store.get_by_id(id),
            |id| analyses_store.get_by_id(id),
            |candidate| {
                let analyses = &analyses_store;
                async move {
                    match candidate.id.as_str() {
                        "j-ok" => {
                            let saved = crate::dao::analysis_dao::upsert_analysis_in(
                                analyses,
                                InterviewJobAnalysis {
                                    job_id: candidate.id,
                                    analyzed_at: "2026-12-02 15:00:00".into(),
                                    fit_summary: "核心经验高度匹配".into(),
                                    match_score: 90,
                                    strengths: vec!["Rust".into()],
                                    risks: vec![],
                                    skill_matrix: vec![],
                                    likely_questions: vec![],
                                    questions_to_ask_interviewer: vec![],
                                    search_summary: String::new(),
                                    search_sources: vec![],
                                    chat_context: String::new(),
                                    raw_response: "{}".into(),
                                    parse_error: None,
                                    prep_pack: None,
                                },
                            )?;
                            Ok(saved)
                        }
                        "j-timeout" => anyhow::bail!("请求超时"),
                        _ => anyhow::bail!("请先配置大模型服务"),
                    }
                }
            },
        )
        .await;

        assert_eq!(res.analyzed, 1);
        assert_eq!(res.skipped, 0);
        assert_eq!(res.failed, 2);
        assert_eq!(res.failures.len(), 2);
        assert!(res.failures[0].contains("请求超时"));
        assert!(res.failures[1].contains("请先配置大模型服务"));
        let persisted = analyses_store.get_by_id("j-ok").unwrap().unwrap();
        assert_eq!(persisted.match_score, 90);
        assert!(analyses_store.get_by_id("j-timeout").unwrap().is_none());
    }

    #[tokio::test]
    async fn batch_analysis_runs_with_bounded_concurrency_dedups_in_flight_emits_progress_and_stops_on_budget() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Mutex,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        let analyses_store =
            JsonStore::<InterviewJobAnalysis>::new(dir.path(), "interview_analyses.json").unwrap();

        let ids: Vec<String> = (1..=6).map(|i| format!("batch-conc-{i}")).collect();
        for id in &ids {
            jobs_store.insert(job(id)).unwrap();
        }

        // 1. 受控低并发（上限 3）+ 在途去重 + 实时进度回调
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let progress_events = Mutex::new(Vec::new());
        let held_guard = crate::auto_analysis::try_acquire_in_flight("batch-conc-2")
            .expect("提前占用 batch-conc-2 模拟后台 auto_analysis 在途");

        let res = run_batch_analysis_with_progress(
            ids.clone(),
            true,
            3,
            |id| jobs_store.get_by_id(id),
            |id| analyses_store.get_by_id(id),
            |candidate| {
                let active = &active;
                let peak = &peak;
                async move {
                    let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now_active, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(45)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    Ok(InterviewJobAnalysis {
                        job_id: candidate.id,
                        analyzed_at: "2026-12-03 10:00:00".into(),
                        fit_summary: "匹配".into(),
                        match_score: 85,
                        strengths: vec![],
                        risks: vec![],
                        skill_matrix: vec![],
                        likely_questions: vec![],
                        questions_to_ask_interviewer: vec![],
                        search_summary: String::new(),
                        search_sources: vec![],
                        chat_context: String::new(),
                        raw_response: "{}".into(),
                        parse_error: None,
                        prep_pack: None,
                    })
                }
            },
            |progress| {
                progress_events.lock().unwrap().push(progress);
            },
        )
        .await;
        drop(held_guard);

        assert_eq!(res.analyzed, 5);
        assert_eq!(res.skipped, 1, "在途岗位 batch-conc-2 必须被跳过");
        assert_eq!(res.failed, 0);
        assert!(
            peak.load(Ordering::SeqCst) >= 2 && peak.load(Ordering::SeqCst) <= 3,
            "并发度应被限制在 [2, 3]，实际峰值：{}",
            peak.load(Ordering::SeqCst)
        );
        let events = progress_events.into_inner().unwrap();
        assert_eq!(events.len(), 6);
        assert_eq!(events.last().unwrap().completed, 6);
        assert_eq!(events.last().unwrap().total, 6);
        assert!(!events.last().unwrap().budget_exceeded);

        // 2. 遇每日预算超限错误时立即熔断剩余队列，不再调用后续岗位
        let invoked = AtomicUsize::new(0);
        let budget_events = Mutex::new(Vec::new());
        let budget_ids: Vec<String> = (1..=5).map(|i| format!("batch-budget-{i}")).collect();
        for id in &budget_ids {
            jobs_store.insert(job(id)).unwrap();
        }
        let budget_res = run_batch_analysis_with_progress(
            budget_ids,
            true,
            1,
            |id| jobs_store.get_by_id(id),
            |id| analyses_store.get_by_id(id),
            |_candidate| {
                let invoked = &invoked;
                async move {
                    invoked.fetch_add(1, Ordering::SeqCst);
                    anyhow::bail!(
                        "生成分析失败: 今日 AI 费用（¥5.10）已达每日预算上限（¥5.00），已暂停调用大模型"
                    )
                }
            },
            |progress| {
                budget_events.lock().unwrap().push(progress);
            },
        )
        .await;

        assert_eq!(
            invoked.load(Ordering::SeqCst),
            1,
            "命中每日预算上限后必须立即熔断剩余队列"
        );
        assert_eq!(budget_res.failed, 1);
        assert_eq!(budget_res.skipped, 4);
        assert_eq!(budget_res.analyzed, 0);
        assert!(budget_events
            .into_inner()
            .unwrap()
            .last()
            .unwrap()
            .budget_exceeded);
    }

    #[test]
    fn resolve_target_round_and_feedback_handle_jd_only_passed_round_and_missing_job() {
        // T2-CF15-03: JD-only job (0 rounds) -> "一面" & empty prior feedback
        let jd_only = job("j-jd-only");
        assert_eq!(resolve_target_round(&jd_only, None), "一面");
        assert!(format_prior_rounds_feedback(&jd_only.interview_rounds).is_empty());

        // T1-CF15-02: R1 passed with notes -> "二面" & formatted feedback
        let mut after_r1 = job("j-after-r1");
        after_r1.interview_rounds = vec![InterviewRound {
            id: "r1".into(),
            round_name: "一面".into(),
            outcome: Some("passed".into()),
            notes: Some("Redis持久化追问".into()),
            ..Default::default()
        }];
        assert_eq!(resolve_target_round(&after_r1, None), "二面");
        let feedback = format_prior_rounds_feedback(&after_r1.interview_rounds);
        assert!(feedback.contains("Redis持久化追问"));

        // T2-CF15-02: missing job lookup returns Ok(None) cleanly without corrupting store
        let dir = tempfile::tempdir().unwrap();
        let jobs_store = JsonStore::<JobDetail>::new(dir.path(), "job_details.json").unwrap();
        assert!(jobs_store.get_by_id("missing:404").unwrap().is_none());
    }

    #[tokio::test]
    async fn offer_advisor_validates_inputs_formats_offers_and_checks_llm_configuration() {
        let mut offer_a = job("offer-a");
        offer_a.company_name = "星辰科技".into();
        offer_a.title = "Rust 架构师".into();
        offer_a.salary = "40-50K".into();
        offer_a.location = Some("上海".into());
        offer_a.tags = vec!["核心组".into(), "内推".into()];
        offer_a.notes = Some("团队技术氛围极好".into());
        offer_a.offer_package = Some(OfferPackage {
            base_monthly_k: Some(45.0),
            months: Some(15.0),
            bonus_note: Some("绩效 2-3 个月".into()),
            equity_note: Some("RSU 15万/4年".into()),
            sign_on_note: Some("5万".into()),
            commute_note: Some("地铁25分钟".into()),
            deadline: Some("2026-12-10".into()),
        });

        let mut offer_b = job("offer-b");
        offer_b.company_name = "极光云".into();
        offer_b.title = "分布式研发专家".into();
        offer_b.offer_package = Some(OfferPackage {
            base_monthly_k: Some(42.0),
            months: Some(16.0),
            deadline: Some("2026-12-12".into()),
            ..Default::default()
        });

        let analyses = vec![InterviewJobAnalysis {
            job_id: "offer-a".into(),
            analyzed_at: "2026-12-03 10:00:00".into(),
            fit_summary: "核心架构方向高度匹配".into(),
            match_score: 92,
            strengths: vec!["Rust 经验扎实".into()],
            risks: vec!["跨地域协作较多".into()],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".into(),
            parse_error: None,
            prep_pack: None,
        }];

        let jobs = vec![offer_a, offer_b];

        // Context builder formats offer package, match score, tags, notes, and selects target
        let (summary, target_company, target_job) = build_offer_advisor_context(
            &jobs,
            &analyses,
            &["offer-a".into(), "offer-b".into()],
            Some("offer-b"),
        )
        .unwrap();
        assert_eq!(target_job.id, "offer-b");
        assert!(target_company.contains("极光云"));
        assert!(summary.contains("45.0K*15.0薪(约67.5万/年)"));
        assert!(summary.contains("92 分"));
        assert!(summary.contains("核心组 / 内推"));
        assert!(summary.contains("团队技术氛围极好"));
        assert!(summary.contains("42.0K*16.0薪(约67.2万/年)"));

        // Empty or missing job_ids fail with validation error
        let default_cfg = crate::config::default_app_config();
        let empty_err = generate_offer_advice_with_config(&jobs, &analyses, &[], None, &default_cfg)
            .await
            .unwrap_err();
        assert_eq!(empty_err.code, crate::error::AppErrorCode::Validation);

        let missing_err = generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &["missing-id".into()],
            None,
            &default_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, crate::error::AppErrorCode::Validation);

        // Unconfigured LLM returns configuration error
        let unconfigured_err = generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &["offer-a".into()],
            None,
            &default_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(
            unconfigured_err.code,
            crate::error::AppErrorCode::Configuration
        );
        assert!(unconfigured_err.message.contains("配置大模型"));

        // Disabled LLM returns disabled configuration error
        let mut disabled_cfg = crate::config::default_app_config();
        disabled_cfg.llm_enabled = Some(false);
        disabled_cfg.llm_config = Some(crate::config::LlmConfig {
            provider: crate::config::LlmProviderPreset::OpenAi,
            base_url: "https://api.example.com/v1".into(),
            model: "gpt-4o-mini".into(),
            insecure: false,
            daily_budget_cny: None,
            model_pricing: Vec::new(),
        });
        let disabled_err = generate_offer_advice_with_config(
            &jobs,
            &analyses,
            &["offer-a".into()],
            None,
            &disabled_cfg,
        )
        .await
        .unwrap_err();
        assert_eq!(disabled_err.code, crate::error::AppErrorCode::Configuration);
        assert!(disabled_err.message.contains("已停用"));
    }

    #[test]
    fn truncate_chat_context_tail_keeps_recent_utf8_chars_safely() {
        assert_eq!(truncate_chat_context_tail("短消息", 10), "短消息");
        assert_eq!(truncate_chat_context_tail("一二三四五六七八", 3), "六七八");
        assert_eq!(truncate_chat_context_tail("abc中文xyz", 5), "中文xyz");
        assert_eq!(truncate_chat_context_tail("abc", 0), "");
    }

    #[test]
    fn build_persisted_analysis_clears_raw_response_on_success_and_truncates_chat_context() {
        let output = crate::agent::tasks::JobAnalysisOutput {
            fit_summary: "高度匹配".into(),
            match_score: 88,
            strengths: vec!["Rust".into()],
            risks: vec![],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
        };
        let long_chat = format!(
            "{}尾部关键沟通",
            "甲".repeat(PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS + 200)
        );

        let ok_record = build_persisted_analysis(
            "job-ok".into(),
            "2026-12-16 18:00:00".into(),
            output.clone(),
            &long_chat,
            "{\"huge\":\"raw\"}".into(),
            None,
        );
        assert!(ok_record.raw_response.is_empty());
        assert_eq!(
            ok_record.chat_context.chars().count(),
            PERSISTED_ANALYSIS_CHAT_CONTEXT_MAX_CHARS
        );
        assert!(ok_record.chat_context.ends_with("尾部关键沟通"));

        let err_record = build_persisted_analysis(
            "job-err".into(),
            "2026-12-16 18:00:00".into(),
            output,
            &long_chat,
            "raw-for-debug".into(),
            Some("json parse failed".into()),
        );
        assert_eq!(err_record.raw_response, "raw-for-debug");
        assert_eq!(err_record.parse_error.as_deref(), Some("json parse failed"));
    }
}
