use crate::command::base::CommandResult;
use crate::dao::analysis_dao;
use crate::dao::model::InterviewJobAnalysis;

/// 列表视图无需返回大模型原始响应与长沟通上下文，避免高频 `analysis_list` IPC 序列化膨胀；
/// 完整字段仍由 `analysis_get_by_job_id` 按需返回。
fn strip_heavy_analysis_fields(mut analysis: InterviewJobAnalysis) -> InterviewJobAnalysis {
    analysis.raw_response.clear();
    analysis.chat_context.clear();
    analysis
}

#[tauri::command]
pub fn analysis_list() -> CommandResult<Vec<InterviewJobAnalysis>> {
    match analysis_dao::list() {
        Ok(list) => CommandResult::ok(list.into_iter().map(strip_heavy_analysis_fields).collect()),
        Err(e) => CommandResult::err(e.to_string()),
    }
}

#[tauri::command]
pub fn analysis_get_by_job_id(job_id: String) -> CommandResult<InterviewJobAnalysis> {
    match analysis_dao::get_by_job_id(&job_id) {
        Ok(Some(analysis)) => CommandResult::ok(analysis),
        Ok(None) => CommandResult::err(format!("分析结果不存在: {}", job_id)),
        Err(e) => CommandResult::err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dao::model::{InterviewPrepPack, InterviewQuestion, SkillEvidence};

    #[test]
    fn strip_heavy_analysis_fields_clears_raw_and_chat_while_preserving_summary_fields() {
        let full = InterviewJobAnalysis {
            job_id: "boss-1".into(),
            analyzed_at: "2026-12-16 18:00:00".into(),
            fit_summary: "核心栈契合".into(),
            match_score: 91,
            strengths: vec!["Rust".into()],
            risks: vec!["跨城".into()],
            skill_matrix: vec![SkillEvidence {
                requirement: "Rust 3 年+".into(),
                resume_evidence: "5 年".into(),
                gap: String::new(),
                prep_action: String::new(),
            }],
            likely_questions: vec![InterviewQuestion {
                category: "技术".into(),
                question: "异步调度原理".into(),
                ..Default::default()
            }],
            questions_to_ask_interviewer: vec!["团队规模".into()],
            search_summary: "概览".into(),
            search_sources: vec![],
            chat_context: "很长的历史对话".repeat(500),
            raw_response: "{\"raw\":true}".repeat(500),
            parse_error: Some("partial".into()),
            prep_pack: Some(InterviewPrepPack {
                target_round: "一面".into(),
                generated_at: "2026-12-16 18:05:00".into(),
                ..Default::default()
            }),
        };

        let slim = strip_heavy_analysis_fields(full);
        assert!(slim.raw_response.is_empty());
        assert!(slim.chat_context.is_empty());
        assert_eq!(slim.job_id, "boss-1");
        assert_eq!(slim.analyzed_at, "2026-12-16 18:00:00");
        assert_eq!(slim.fit_summary, "核心栈契合");
        assert_eq!(slim.match_score, 91);
        assert_eq!(slim.parse_error.as_deref(), Some("partial"));
        assert!(slim.prep_pack.is_some());
        assert_eq!(slim.skill_matrix.len(), 1);
    }
}
