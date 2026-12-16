use crate::command::base::CommandResult;
use crate::dao::model::{ChatMessageRecord, InterviewJobAnalysis, JobDetail};
use crate::dao::{analysis_dao, chat_message_dao, job_detail_dao};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use super::export::format_offer_package_summary;
use super::normalized_job_platform;

const DEFAULT_SEARCH_LIMIT: usize = 30;
const MIN_SEARCH_LIMIT: usize = 1;
const MAX_SEARCH_LIMIT: usize = 100;
const SAME_FIELD_ALL_TOKENS_BONUS: u32 = 15;
const SNIPPET_MAX_CHARS: usize = 120;
const SNIPPET_LEAD_CHARS: usize = 40;

const SCORE_TITLE: u32 = 100;
const SCORE_COMPANY: u32 = 95;
const SCORE_TAGS: u32 = 90;
const SCORE_NOTES: u32 = 85;
const SCORE_ROUND_NOTES: u32 = 82;
const SCORE_OFFER: u32 = 80;
const SCORE_CHAT: u32 = 75;
const SCORE_ANALYSIS: u32 = 65;
const SCORE_JD: u32 = 60;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchHit {
    pub job_id: String,
    pub title: String,
    pub company_name: String,
    pub platform: String,
    /// "title" | "company" | "tags" | "notes" | "round_notes" | "offer" | "chat" | "jd" | "analysis"
    pub match_field: String,
    pub snippet: String,
    pub score: u32,
    pub updated_at: String,
}

fn tokenize_query(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for raw in query.split_whitespace() {
        let lower = raw.to_lowercase();
        if !lower.is_empty() && seen.insert(lower.clone()) {
            tokens.push(lower);
        }
    }
    tokens
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 在已折叠空白的字符串中定位任意命中 token 的最早字符下标（全程基于 char 映射，避免 Unicode 大小写字节长度变化导致越界）。
fn find_first_token_char_index(collapsed: &str, tokens: &[String]) -> Option<usize> {
    if collapsed.is_empty() || tokens.is_empty() {
        return None;
    }
    let mut lowered = String::with_capacity(collapsed.len());
    let mut byte_to_orig_char: Vec<(usize, usize)> = Vec::new();
    for (orig_char_idx, ch) in collapsed.chars().enumerate() {
        let start_byte = lowered.len();
        for lc in ch.to_lowercase() {
            lowered.push(lc);
        }
        byte_to_orig_char.push((start_byte, orig_char_idx));
    }

    let first_match_byte = tokens
        .iter()
        .filter_map(|token| lowered.find(token.as_str()))
        .min()?;

    let char_idx = match byte_to_orig_char.binary_search_by_key(&first_match_byte, |&(b, _)| b) {
        Ok(pos) => byte_to_orig_char[pos].1,
        Err(pos) => byte_to_orig_char[pos.saturating_sub(1)].1,
    };
    Some(char_idx)
}

/// 以首个命中 token 为中心截取不超过 `SNIPPET_MAX_CHARS` 字符的 UTF-8 安全摘要。
fn build_centered_snippet(raw_text: &str, tokens: &[String]) -> String {
    let collapsed = collapse_whitespace(raw_text);
    let chars: Vec<char> = collapsed.chars().collect();
    let total = chars.len();
    if total <= SNIPPET_MAX_CHARS {
        return collapsed;
    }

    let match_char_idx = find_first_token_char_index(&collapsed, tokens).unwrap_or(0);
    // 预留至多 2 个省略号字符位，确保最终字符数严格 <= SNIPPET_MAX_CHARS
    let body_budget = SNIPPET_MAX_CHARS.saturating_sub(2);
    let mut start = match_char_idx.saturating_sub(SNIPPET_LEAD_CHARS);
    let mut end = (start + body_budget).min(total);
    if end == total {
        start = total.saturating_sub(body_budget);
    }
    if start == 0 {
        // 没有前省略号时可多利用 1 个字符
        end = (SNIPPET_MAX_CHARS.saturating_sub(1)).min(total);
    } else if end == total {
        // 没有后省略号时可多利用 1 个字符
        start = total.saturating_sub(SNIPPET_MAX_CHARS.saturating_sub(1));
    }

    let mut snippet = String::with_capacity(SNIPPET_MAX_CHARS * 3);
    if start > 0 {
        snippet.push('…');
    }
    for &ch in &chars[start..end] {
        snippet.push(ch);
    }
    if end < total {
        snippet.push('…');
    }
    snippet
}

struct FieldMatch {
    match_field: &'static str,
    base_score: u32,
    score: u32,
    matched_count: usize,
    best_text: String,
}

fn evaluate_field_entries(
    match_field: &'static str,
    base_score: u32,
    entries: &[String],
    tokens: &[String],
    job_token_hits: &mut [bool],
) -> Option<FieldMatch> {
    let mut field_token_hits = vec![false; tokens.len()];
    let mut best_entry: Option<(usize, &str)> = None;

    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lowered = trimmed.to_lowercase();
        let mut entry_hits = 0usize;
        for (idx, token) in tokens.iter().enumerate() {
            if lowered.contains(token.as_str()) {
                entry_hits += 1;
                field_token_hits[idx] = true;
                job_token_hits[idx] = true;
            }
        }
        if entry_hits > 0
            && best_entry.is_none_or(|(best_count, _)| entry_hits > best_count)
        {
            best_entry = Some((entry_hits, trimmed));
        }
    }

    let (_, best_text) = best_entry?;
    let matched_count = field_token_hits.iter().filter(|&&hit| hit).count();
    let all_matched_in_field = matched_count == tokens.len();
    let score = base_score
        + if all_matched_in_field {
            SAME_FIELD_ALL_TOKENS_BONUS
        } else {
            0
        };

    Some(FieldMatch {
        match_field,
        base_score,
        score,
        matched_count,
        best_text: best_text.to_string(),
    })
}

fn collect_round_entries(job: &JobDetail) -> Vec<String> {
    job.interview_rounds
        .iter()
        .filter_map(|round| {
            let mut parts = Vec::new();
            let name = round.round_name.trim();
            if !name.is_empty() {
                parts.push(name.to_string());
            }
            if let Some(interviewer) = round
                .interviewer
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                parts.push(format!("面试官:{interviewer}"));
            }
            if let Some(notes) = round
                .notes
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                parts.push(notes.to_string());
            }
            (!parts.is_empty()).then(|| parts.join(" · "))
        })
        .collect()
}

fn collect_analysis_entries(analysis: &InterviewJobAnalysis) -> Vec<String> {
    let mut parts = Vec::new();
    if analysis.parse_error.is_none() {
        if !analysis.fit_summary.trim().is_empty() {
            parts.push(analysis.fit_summary.trim().to_string());
        }
        for item in &analysis.strengths {
            if !item.trim().is_empty() {
                parts.push(item.trim().to_string());
            }
        }
        for item in &analysis.risks {
            if !item.trim().is_empty() {
                parts.push(item.trim().to_string());
            }
        }
    }

    if let Some(pack) = analysis.prep_pack.as_ref() {
        if !pack.target_round.trim().is_empty() {
            parts.push(format!("冲刺轮次:{}", pack.target_round.trim()));
        }
        if !pack.salary_anchor.trim().is_empty() {
            parts.push(format!("谈薪锚点:{}", pack.salary_anchor.trim()));
        }
        for focus in &pack.next_round_focus {
            if !focus.trim().is_empty() {
                parts.push(focus.trim().to_string());
            }
        }
        for question in &pack.interviewer_questions {
            if !question.trim().is_empty() {
                parts.push(question.trim().to_string());
            }
        }
        for pitch in &pack.star_pitches {
            let mut pitch_parts = Vec::new();
            if !pitch.topic.trim().is_empty() {
                pitch_parts.push(pitch.topic.trim().to_string());
            }
            if !pitch.pitch_2min.trim().is_empty() {
                pitch_parts.push(pitch.pitch_2min.trim().to_string());
            }
            if !pitch_parts.is_empty() {
                parts.push(pitch_parts.join(" · "));
            }
        }
        for diff in &pack.resume_tailor_diffs {
            let mut diff_parts = Vec::new();
            if !diff.section.trim().is_empty() {
                diff_parts.push(diff.section.trim().to_string());
            }
            if !diff.after.trim().is_empty() {
                diff_parts.push(diff.after.trim().to_string());
            }
            if !diff.rationale.trim().is_empty() {
                diff_parts.push(diff.rationale.trim().to_string());
            }
            if !diff_parts.is_empty() {
                parts.push(diff_parts.join(" · "));
            }
        }
    }

    // 把分析条目同时提供单条与拼接视图：既保留最紧致单段摘要，也能在跨小节命中多词时展示关联上下文
    if parts.len() > 1 {
        let joined = parts.join(" · ");
        parts.push(joined);
    }
    parts
}

/// 纯函数工作台全文检索核心（无全局 DAO 状态依赖，供单测直接调用）。
pub(super) fn search_workspace_records(
    query: &str,
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    analyses: &[InterviewJobAnalysis],
    limit: Option<usize>,
) -> Vec<WorkspaceSearchHit> {
    search_workspace_records_with_jd_cleaner(
        query,
        jobs,
        messages,
        analyses,
        limit,
        crate::job_description::clean_text,
    )
}

fn search_workspace_records_with_jd_cleaner<F>(
    query: &str,
    jobs: &[JobDetail],
    messages: &[ChatMessageRecord],
    analyses: &[InterviewJobAnalysis],
    limit: Option<usize>,
    mut clean_jd: F,
) -> Vec<WorkspaceSearchHit>
where
    F: FnMut(&str, &str) -> String,
{
    let tokens = tokenize_query(query);
    if tokens.is_empty() || jobs.is_empty() {
        return Vec::new();
    }
    let max_hits = limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(MIN_SEARCH_LIMIT, MAX_SEARCH_LIMIT);

    let mut messages_by_job_id: HashMap<&str, Vec<&ChatMessageRecord>> = HashMap::new();
    for msg in messages {
        if !msg.job_id.is_empty() && !msg.text.trim().is_empty() {
            messages_by_job_id
                .entry(msg.job_id.as_str())
                .or_default()
                .push(msg);
        }
    }
    for list in messages_by_job_id.values_mut() {
        // 最新消息排在前面，同分时优先展示最新沟通内容
        list.sort_by(|left, right| (right.time, right.mid).cmp(&(left.time, left.mid)));
    }

    let analyses_by_job_id: HashMap<&str, &InterviewJobAnalysis> = analyses
        .iter()
        .map(|analysis| (analysis.job_id.as_str(), analysis))
        .collect();

    let mut best_by_job_id: HashMap<String, WorkspaceSearchHit> = HashMap::new();

    for job in jobs {
        let mut job_token_hits = vec![false; tokens.len()];
        let mut candidates: Vec<FieldMatch> = Vec::new();

        let title_entries = [job.title.clone()];
        if let Some(m) = evaluate_field_entries(
            "title",
            SCORE_TITLE,
            &title_entries,
            &tokens,
            &mut job_token_hits,
        ) {
            candidates.push(m);
        }

        let company_entries = [job.company_name.clone()];
        if let Some(m) = evaluate_field_entries(
            "company",
            SCORE_COMPANY,
            &company_entries,
            &tokens,
            &mut job_token_hits,
        ) {
            candidates.push(m);
        }

        if !job.tags.is_empty() {
            let joined = job
                .tags
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            if !joined.is_empty() {
                let tag_entries = [joined];
                if let Some(m) = evaluate_field_entries(
                    "tags",
                    SCORE_TAGS,
                    &tag_entries,
                    &tokens,
                    &mut job_token_hits,
                ) {
                    candidates.push(m);
                }
            }
        }

        if let Some(notes) = job.notes.as_deref().filter(|s| !s.trim().is_empty()) {
            let notes_entries = [notes.to_string()];
            if let Some(m) = evaluate_field_entries(
                "notes",
                SCORE_NOTES,
                &notes_entries,
                &tokens,
                &mut job_token_hits,
            ) {
                candidates.push(m);
            }
        }

        let round_entries = collect_round_entries(job);
        if !round_entries.is_empty() {
            if let Some(m) = evaluate_field_entries(
                "round_notes",
                SCORE_ROUND_NOTES,
                &round_entries,
                &tokens,
                &mut job_token_hits,
            ) {
                candidates.push(m);
            }
        }

        if let Some(offer) = job.offer_package.as_ref() {
            let summary = format_offer_package_summary(offer);
            if !summary.is_empty() {
                let offer_entries = [summary];
                if let Some(m) = evaluate_field_entries(
                    "offer",
                    SCORE_OFFER,
                    &offer_entries,
                    &tokens,
                    &mut job_token_hits,
                ) {
                    candidates.push(m);
                }
            }
        }

        if let Some(job_msgs) = messages_by_job_id.get(job.id.as_str()) {
            let chat_entries: Vec<String> = job_msgs.iter().map(|m| m.text.clone()).collect();
            if let Some(m) = evaluate_field_entries(
                "chat",
                SCORE_CHAT,
                &chat_entries,
                &tokens,
                &mut job_token_hits,
            ) {
                candidates.push(m);
            }
        }

        if let Some(analysis) = analyses_by_job_id.get(job.id.as_str()) {
            let analysis_entries = collect_analysis_entries(analysis);
            if !analysis_entries.is_empty() {
                if let Some(m) = evaluate_field_entries(
                    "analysis",
                    SCORE_ANALYSIS,
                    &analysis_entries,
                    &tokens,
                    &mut job_token_hits,
                ) {
                    candidates.push(m);
                }
            }
        }

        // 轻字段（标题/公司/标签/备注/轮次/Offer/聊天/分析）已集齐全部 query token 且
        // 当前最高分已超过 JD 可能达到的上限（SCORE_JD + SAME_FIELD_ALL_TOKENS_BONUS）时，
        // 跳过昂贵的 JD 清洗，避免热查询对全部岗位重复执行正则清洗。
        let all_tokens_hit = job_token_hits.iter().all(|&hit| hit);
        let jd_can_win = candidates
            .iter()
            .map(|m| m.score)
            .max()
            .is_none_or(|best| best <= SCORE_JD + SAME_FIELD_ALL_TOKENS_BONUS);
        if !job.detail.trim().is_empty() && (!all_tokens_hit || jd_can_win) {
            let cleaned_jd = clean_jd(&job.detail, &job.platform);
            let jd_text = if cleaned_jd.trim().is_empty() {
                job.detail.clone()
            } else {
                cleaned_jd
            };
            let jd_entries = [jd_text];
            if let Some(m) = evaluate_field_entries(
                "jd",
                SCORE_JD,
                &jd_entries,
                &tokens,
                &mut job_token_hits,
            ) {
                candidates.push(m);
            }
        }

        // 所有查询词必须在该岗位的聚合可搜索文本中全部命中
        if !job_token_hits.iter().all(|&hit| hit) {
            continue;
        }

        let Some(winner) = candidates.into_iter().max_by(|left, right| {
            left.score
                .cmp(&right.score)
                .then_with(|| left.matched_count.cmp(&right.matched_count))
                .then_with(|| left.base_score.cmp(&right.base_score))
        }) else {
            continue;
        };

        let hit = WorkspaceSearchHit {
            job_id: job.id.clone(),
            title: job.title.clone(),
            company_name: job.company_name.clone(),
            platform: normalized_job_platform(job).to_string(),
            match_field: winner.match_field.to_string(),
            snippet: build_centered_snippet(&winner.best_text, &tokens),
            score: winner.score,
            updated_at: job.updated_at.clone(),
        };

        match best_by_job_id.get(&hit.job_id) {
            Some(existing)
                if (existing.score, existing.updated_at.as_str())
                    >= (hit.score, hit.updated_at.as_str()) => {}
            _ => {
                best_by_job_id.insert(hit.job_id.clone(), hit);
            }
        }
    }

    let mut hits: Vec<WorkspaceSearchHit> = best_by_job_id.into_values().collect();
    hits.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| right.updated_at.cmp(&left.updated_at))
            .then_with(|| left.job_id.cmp(&right.job_id))
    });
    hits.truncate(max_hits);
    hits
}

/// 跨岗位标题/公司/笔记/轮次复盘/Offer/聊天记录/AI分析/JD 全文检索，供全局命令面板实时搜索。
#[tauri::command]
pub async fn search_job_workspace(
    query: String,
    limit: Option<usize>,
) -> CommandResult<Vec<WorkspaceSearchHit>> {
    if query.trim().is_empty() {
        return CommandResult::ok(Vec::new());
    }
    match tokio::task::spawn_blocking(move || {
        let jobs = job_detail_dao::try_list_shared();
        let messages = chat_message_dao::try_list_shared();
        let analyses = analysis_dao::try_list_shared();
        search_workspace_records(&query, &jobs, &messages, &analyses, limit)
    })
    .await
    {
        Ok(hits) => CommandResult::ok(hits),
        Err(join_err) => CommandResult::err(format!("工作台检索任务异常退出: {join_err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dao::model::{InterviewPrepPack, InterviewRound, OfferPackage};

    fn job(id: &str, title: &str, company: &str, updated_at: &str) -> JobDetail {
        JobDetail {
            source_kind: None,
            resume_delivery_pending: false,
            source_url: None,
            id: id.into(),
            platform: "boss".into(),
            source_task_id: None,
            profile_id: None,
            profile_name: None,
            profile_snapshot_id: None,
            search_query: None,
            greet_mode: None,
            greet_variant: None,
            title: title.into(),
            company_name: company.into(),
            detail: String::new(),
            salary: "30-45K".into(),
            location: Some("上海".into()),
            is_reply: false,
            is_send_resume: false,
            created_at: updated_at.into(),
            resume_sent_at: None,
            updated_at: updated_at.into(),
            pipeline_stage: None,
            notes: None,
            interview_at: None,
            interview_rounds: Vec::new(),
            offer_package: None,
            tags: Vec::new(),
            recruiter_active_time: None,
            pre_match_score: None,
            pre_match_reason: None,
        }
    }

    fn message(job_id: &str, mid: i64, text: &str, time: i64) -> ChatMessageRecord {
        ChatMessageRecord {
            id: ChatMessageRecord::build_id("boss", job_id, mid),
            job_id: job_id.into(),
            platform: "boss".into(),
            conversation_id: job_id.into(),
            mid,
            received: true,
            text: text.into(),
            time,
            from_name: "HR".into(),
        }
    }

    fn analysis_with_prep(
        job_id: &str,
        fit_summary: &str,
        salary_anchor: &str,
        focus: &[&str],
    ) -> InterviewJobAnalysis {
        InterviewJobAnalysis {
            job_id: job_id.into(),
            analyzed_at: "2026-12-03 10:00:00".into(),
            fit_summary: fit_summary.into(),
            match_score: 88,
            strengths: vec!["熟悉异步 IO 调度".into()],
            risks: vec!["缺少跨洋多活经验".into()],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".into(),
            parse_error: None,
            prep_pack: Some(InterviewPrepPack {
                generated_at: "2026-12-03 11:00:00".into(),
                target_round: "二面".into(),
                salary_anchor: salary_anchor.into(),
                next_round_focus: focus.iter().map(|s| (*s).to_string()).collect(),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn empty_and_blank_queries_return_empty_and_limit_clamps_strictly() {
        let jobs: Vec<JobDetail> = (0..120)
            .map(|idx| {
                job(
                    &format!("j-{idx:03}"),
                    "Rust 高级后端工程师",
                    "星辰科技",
                    &format!("2026-12-03 10:{:02}:00", idx % 60),
                )
            })
            .collect();

        assert!(search_workspace_records("", &jobs, &[], &[], None).is_empty());
        assert!(search_workspace_records("   \n\t ", &jobs, &[], &[], Some(10)).is_empty());

        // 默认上限 30
        assert_eq!(search_workspace_records("rust", &jobs, &[], &[], None).len(), 30);
        // 下限 clamp 到 1
        assert_eq!(search_workspace_records("rust", &jobs, &[], &[], Some(0)).len(), 1);
        // 上限 clamp 到 100
        assert_eq!(
            search_workspace_records("rust", &jobs, &[], &[], Some(500)).len(),
            100
        );
    }

    #[test]
    fn ranks_all_eight_fields_and_applies_same_field_multi_token_bonus() {
        // 8 个岗位分别只在单一字段命中 "k8s"，验证严格排序：
        // title(100) > company(95) > notes(85) > round_notes(82) > offer(80) > chat(75) > analysis(65) > jd(60)
        let j_title = job("j-title", "K8S 平台工程师", "甲公司", "2026-12-01 10:00:00");
        let j_company = job("j-company", "后端工程师", "K8S云科技", "2026-12-01 10:00:00");

        let mut j_notes = job("j-notes", "后端工程师", "丙公司", "2026-12-01 10:00:00");
        j_notes.notes = Some("二面重点聊 K8S 调度器扩展".into());

        let mut j_round = job("j-round", "后端工程师", "丁公司", "2026-12-01 10:00:00");
        j_round.interview_rounds = vec![InterviewRound {
            id: "r1".into(),
            round_name: "技术一面".into(),
            interviewer: Some("王工".into()),
            notes: Some("深入追问了 k8s Operator 控制器".into()),
            ..Default::default()
        }];

        let mut j_offer = job("j-offer", "后端工程师", "戊公司", "2026-12-01 10:00:00");
        j_offer.offer_package = Some(OfferPackage {
            base_monthly_k: Some(40.0),
            months: Some(15.0),
            bonus_note: Some("K8S专项绩效奖金".into()),
            ..Default::default()
        });

        let j_chat = job("j-chat", "后端工程师", "己公司", "2026-12-01 10:00:00");
        let j_analysis = job("j-analysis", "后端工程师", "庚公司", "2026-12-01 10:00:00");
        let mut j_jd = job("j-jd", "后端工程师", "辛公司", "2026-12-01 10:00:00");
        j_jd.detail = "岗位要求：熟悉 k8s 集群治理与云原生监控".into();

        let jobs = vec![
            j_jd, j_analysis, j_chat, j_offer, j_round, j_notes, j_company, j_title,
        ];
        let msgs = vec![
            message("j-chat", 1, "旧消息：您好", 1_000),
            message("j-chat", 2, "我们团队核心在做 k8s 多集群联邦", 2_000),
        ];
        let analyses = vec![analysis_with_prep(
            "j-analysis",
            "云原生经验契合",
            "40K*15",
            &["k8s CRD 设计"],
        )];

        let hits = search_workspace_records("K8S", &jobs, &msgs, &analyses, None);
        let ordered_fields: Vec<&str> = hits.iter().map(|h| h.match_field.as_str()).collect();
        assert_eq!(
            ordered_fields,
            vec![
                "title",
                "company",
                "notes",
                "round_notes",
                "offer",
                "chat",
                "analysis",
                "jd"
            ]
        );
        assert_eq!(hits[0].score, 115);
        assert_eq!(hits[7].score, 75);

        // 同字段全词命中 +15 加分测试：
        // "星辰" 命中 company (95) 且 "tokio" 命中 jd (60) -> 分数 95（跨字段无 +15）
        // 另一岗位 notes 同时包含 "星辰" 与 "tokio" -> 85 + 15 = 100，应排在前面！
        let mut cross_field = job("j-cross", "系统工程师", "星辰科技", "2026-12-03 12:00:00");
        cross_field.detail = "熟练使用 Tokio 异步框架".into();
        let mut same_field = job("j-same", "研发工程师", "极光科技", "2026-12-02 12:00:00");
        same_field.notes = Some("和星辰对比：重点准备 Tokio 协程调度".into());

        let multi_hits =
            search_workspace_records("星辰 TOKIO", &[cross_field, same_field], &[], &[], None);
        assert_eq!(multi_hits.len(), 2);
        assert_eq!(multi_hits[0].job_id, "j-same");
        assert_eq!(multi_hits[0].match_field, "notes");
        assert_eq!(multi_hits[0].score, 100);
        assert_eq!(multi_hits[1].job_id, "j-cross");
        assert_eq!(multi_hits[1].match_field, "company");
        assert_eq!(multi_hits[1].score, 95);
    }

    #[test]
    fn requires_all_tokens_deduplicates_job_id_and_sorts_ties_by_updated_at_desc() {
        let mut j1 = job("liepin:1001", "Rust 工程师", "星辰科技", "2026-12-01 09:00:00");
        j1.platform = "liepin".into();
        j1.interview_rounds = vec![InterviewRound {
            id: "r1".into(),
            round_name: "一面".into(),
            interviewer: Some("陈总监".into()),
            notes: Some("探讨分布式锁".into()),
            ..Default::default()
        }];

        let mut j2 = job("51job:2002", "Rust 工程师", "星辰科技", "2026-12-03 18:00:00");
        j2.platform = "51job".into();

        // j3 只命中 "rust"，未命中 "星辰" -> 必须被排除
        let j3 = job("boss-3", "Rust 工程师", "无关公司", "2026-12-03 23:00:00");

        // 传入重复的 job_id 也只能保留 1 条最高分结果
        let hits = search_workspace_records(
            "星辰 rust",
            &[j1.clone(), j1, j2, j3],
            &[],
            &[],
            None,
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].job_id, "51job:2002");
        assert_eq!(hits[0].platform, "51job");
        assert_eq!(hits[1].job_id, "liepin:1001");
        assert_eq!(hits[1].platform, "liepin");

        // 搜索面试官姓名命中 round_notes
        let interviewer_hits =
            search_workspace_records("陈总监 分布式锁", &[job("x", "A", "B", "2026-12-01"), {
                let mut r = job("liepin:1001", "Rust 工程师", "星辰科技", "2026-12-01 09:00:00");
                r.interview_rounds = vec![InterviewRound {
                    id: "r1".into(),
                    round_name: "一面".into(),
                    interviewer: Some("陈总监".into()),
                    notes: Some("探讨分布式锁".into()),
                    ..Default::default()
                }];
                r
            }], &[], &[], None);
        assert_eq!(interviewer_hits.len(), 1);
        assert_eq!(interviewer_hits[0].match_field, "round_notes");
        assert!(interviewer_hits[0].snippet.contains("陈总监"));
    }

    #[test]
    fn snippet_is_utf8_safe_collapses_whitespace_and_centers_around_multibyte_match() {
        let prefix = "前置说明文字🚀\n\n   ".repeat(20);
        let suffix = "   \t后续补充内容🔥🎯".repeat(20);
        // 包含在 to_lowercase() 下字节数会变化的土耳其语大写 İ 以及中文与四字节 Emoji
        let raw = format!("{prefix}İstanbul 关键目标词TOKIO调度器{suffix}");

        let snippet = build_centered_snippet(&raw, &["tokio".to_string()]);
        assert!(snippet.chars().count() <= SNIPPET_MAX_CHARS);
        assert!(snippet.contains("TOKIO"));
        assert!(!snippet.contains('\n'));
        assert!(!snippet.contains('\t'));
        assert!(!snippet.contains("  "));
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with('…'));

        // 短文本原样折叠后返回，不加省略号
        let short = build_centered_snippet("你好\n\t世界  Rust", &["rust".to_string()]);
        assert_eq!(short, "你好 世界 Rust");
    }

    #[test]
    fn searches_custom_tags_with_tags_field_score_and_cross_token_company_queries() {
        let j_company = job("j-company", "后端工程师", "内推严选科技", "2026-12-03 10:00:00");

        let mut j_tags = job("j-tags", "Rust 工程师", "星辰科技", "2026-12-03 10:00:00");
        j_tags.tags = vec!["内推".into(), "高薪".into(), "核心组".into()];

        let mut j_notes = job("j-notes", "后端工程师", "丙公司", "2026-12-03 10:00:00");
        j_notes.notes = Some("朋友内推的岗位".into());

        // Single-token query "内推": company(95+15=110) > tags(90+15=105) > notes(85+15=100)
        let hits = search_workspace_records(
            "内推",
            &[j_notes.clone(), j_tags.clone(), j_company.clone()],
            &[],
            &[],
            None,
        );
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].match_field, "company");
        assert_eq!(hits[1].job_id, "j-tags");
        assert_eq!(hits[1].match_field, "tags");
        assert_eq!(hits[1].score, SCORE_TAGS + SAME_FIELD_ALL_TOKENS_BONUS);
        assert_eq!(hits[1].snippet, "内推 · 高薪 · 核心组");
        assert_eq!(hits[2].match_field, "notes");

        // Multi-token same-field tag query
        let tag_multi = search_workspace_records("内推 高薪", &[j_tags.clone(), j_notes], &[], &[], None);
        assert_eq!(tag_multi.len(), 1);
        assert_eq!(tag_multi[0].job_id, "j-tags");
        assert_eq!(tag_multi[0].match_field, "tags");
        assert_eq!(tag_multi[0].score, SCORE_TAGS + SAME_FIELD_ALL_TOKENS_BONUS);

        // Cross-token tag + company query
        let cross = search_workspace_records("星辰 核心组", &[j_tags, j_company], &[], &[], None);
        assert_eq!(cross.len(), 1);
        assert_eq!(cross[0].job_id, "j-tags");
        assert_eq!(cross[0].match_field, "company");
        assert_eq!(cross[0].score, SCORE_COMPANY);
    }

    #[test]
    fn lazily_skips_jd_cleaning_when_light_fields_already_match_all_tokens() {
        let mut light_hit = job("j-light", "Rust 系统工程师", "星辰科技", "2026-12-03 10:00:00");
        light_hit.detail = "冗长的 JD 正文，包含 Rust 与星辰".into();

        let mut partial_light = job("j-partial", "Rust 工程师", "极光科技", "2026-12-03 10:00:00");
        partial_light.detail = "岗位要求：星辰分布式存储内核经验".into();

        let mut clean_calls = Vec::new();
        let hits = search_workspace_records_with_jd_cleaner(
            "rust 星辰",
            &[light_hit, partial_light],
            &[],
            &[],
            None,
            |detail, platform| {
                clean_calls.push(detail.to_string());
                crate::job_description::clean_text(detail, platform)
            },
        );

        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].job_id, "j-light");
        assert_eq!(hits[1].job_id, "j-partial");
        // Only j-partial lacked "星辰" in light fields, so clean_text ran once instead of twice
        assert_eq!(clean_calls.len(), 1);
        assert!(clean_calls[0].contains("极光") || clean_calls[0].contains("星辰分布式"));
    }
}
