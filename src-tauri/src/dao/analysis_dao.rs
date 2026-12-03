use crate::dao::model::{InterviewJobAnalysis, InterviewPrepPack};
use crate::dao::store::{BatchResult, JsonStore};
use anyhow::Result;
use std::path::Path;
use std::sync::{Arc, OnceLock};

static STORE: OnceLock<JsonStore<InterviewJobAnalysis>> = OnceLock::new();

pub fn init(data_dir: &Path) -> Result<()> {
    let store = JsonStore::new(data_dir, "interview_analyses.json")?;
    STORE
        .set(store)
        .map_err(|_| anyhow::anyhow!("AnalysisDao 已经初始化"))?;
    Ok(())
}

fn store() -> &'static JsonStore<InterviewJobAnalysis> {
    STORE.get().expect("AnalysisDao 未初始化")
}

pub fn list() -> Result<Vec<InterviewJobAnalysis>> {
    store().load_all()
}

/// 在初始化前也能安全调用的零拷贝只读列表（供工作台全文检索等只读扫描使用）。
pub fn try_list_shared() -> Arc<Vec<InterviewJobAnalysis>> {
    STORE
        .get()
        .and_then(|store| store.load_all_shared().ok())
        .unwrap_or_else(|| Arc::new(Vec::new()))
}

pub fn get_by_job_id(job_id: &str) -> Result<Option<InterviewJobAnalysis>> {
    store().get_by_id(job_id)
}

pub fn create(analysis: InterviewJobAnalysis) -> Result<()> {
    store().insert(analysis)?;
    super::notify_job_data_changed();
    Ok(())
}

pub fn update(job_id: &str, analysis: InterviewJobAnalysis) -> Result<bool> {
    let changed=store().update_by_id(job_id, analysis)?;
    if changed { super::notify_job_data_changed(); }
    Ok(changed)
}

pub(crate) fn upsert_analysis_in(
    store: &JsonStore<InterviewJobAnalysis>,
    mut analysis: InterviewJobAnalysis,
) -> Result<InterviewJobAnalysis> {
    store.transaction(|items| {
        if let Some(existing) = items.iter_mut().find(|item| item.job_id == analysis.job_id) {
            if analysis.prep_pack.is_none() {
                analysis.prep_pack = existing.prep_pack.clone();
            }
            *existing = analysis.clone();
            Ok((analysis, true))
        } else {
            items.push(analysis.clone());
            Ok((analysis, true))
        }
    })
}

pub fn upsert_analysis(analysis: InterviewJobAnalysis) -> Result<InterviewJobAnalysis> {
    let saved = upsert_analysis_in(store(), analysis)?;
    super::notify_job_data_changed();
    Ok(saved)
}

pub(crate) fn upsert_prep_pack_in(
    store: &JsonStore<InterviewJobAnalysis>,
    job_id: &str,
    pack: &InterviewPrepPack,
) -> Result<()> {
    store.transaction(|items| {
        if let Some(existing) = items.iter_mut().find(|item| item.job_id == job_id) {
            existing.prep_pack = Some(pack.clone());
        } else {
            items.push(InterviewJobAnalysis {
                job_id: job_id.to_string(),
                analyzed_at: pack.generated_at.clone(),
                fit_summary: String::new(),
                match_score: 0,
                strengths: Vec::new(),
                risks: Vec::new(),
                skill_matrix: Vec::new(),
                likely_questions: Vec::new(),
                questions_to_ask_interviewer: Vec::new(),
                search_summary: String::new(),
                search_sources: Vec::new(),
                chat_context: String::new(),
                raw_response: String::new(),
                parse_error: None,
                prep_pack: Some(pack.clone()),
            });
        }
        Ok(((), true))
    })
}

pub fn upsert_prep_pack(job_id: &str, pack: &InterviewPrepPack) -> Result<()> {
    upsert_prep_pack_in(store(), job_id, pack)?;
    super::notify_job_data_changed();
    Ok(())
}

pub fn delete(job_id: &str) -> Result<bool> {
    let changed=store().delete_by_id(job_id)?;
    if changed { super::notify_job_data_changed(); }
    Ok(changed)
}

pub(crate) fn delete_by_job_ids_in(
    store: &JsonStore<InterviewJobAnalysis>,
    job_ids: &[String],
) -> Result<usize> {
    let id_set: std::collections::HashSet<&str> = job_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty())
        .collect();
    if id_set.is_empty() {
        return Ok(0);
    }
    store.transaction(|all| {
        let original_len = all.len();
        all.retain(|analysis| !id_set.contains(analysis.job_id.as_str()));
        let removed = original_len.saturating_sub(all.len());
        Ok((removed, removed > 0))
    })
}

pub fn delete_by_job_ids(job_ids: &[String]) -> Result<usize> {
    let removed = delete_by_job_ids_in(store(), job_ids)?;
    if removed > 0 {
        super::notify_job_data_changed();
    }
    Ok(removed)
}

pub fn batch_upsert<F>(items: Vec<InterviewJobAnalysis>, should_update: F) -> Result<BatchResult>
where
    F: Fn(&InterviewJobAnalysis, &InterviewJobAnalysis) -> bool,
{
    let result=store().batch_upsert(items, should_update)?;
    super::notify_job_data_changed();
    Ok(result)
}

pub fn replace_all(items: Vec<InterviewJobAnalysis>) -> Result<()> {
    store().replace_all(items)?;
    super::notify_job_data_changed();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn sample_analysis(job_id: &str, score: u8, summary: &str) -> InterviewJobAnalysis {
        InterviewJobAnalysis {
            job_id: job_id.to_string(),
            analyzed_at: "2026-12-02 10:00:00".to_string(),
            fit_summary: summary.to_string(),
            match_score: score,
            strengths: vec!["Rust".to_string()],
            risks: vec![],
            skill_matrix: vec![],
            likely_questions: vec![],
            questions_to_ask_interviewer: vec![],
            search_summary: String::new(),
            search_sources: vec![],
            chat_context: String::new(),
            raw_response: "{}".to_string(),
            parse_error: None,
            prep_pack: None,
        }
    }

    fn sample_pack(round: &str) -> InterviewPrepPack {
        InterviewPrepPack {
            generated_at: "2026-12-02 11:00:00".to_string(),
            target_round: round.to_string(),
            salary_anchor: "40K*15".to_string(),
            next_round_focus: vec!["异步调度".to_string()],
            interviewer_questions: vec!["核心瓶颈".to_string()],
            prior_round_feedback_used: false,
            ..Default::default()
        }
    }

    #[test]
    fn upsert_analysis_in_creates_and_updates_while_preserving_existing_prep_pack() {
        let tmp = tempfile::tempdir().unwrap();
        let store =
            JsonStore::<InterviewJobAnalysis>::new(tmp.path(), "interview_analyses.json").unwrap();

        let pack = sample_pack("二面");
        upsert_prep_pack_in(&store, "job-1", &pack).unwrap();

        let saved = upsert_analysis_in(&store, sample_analysis("job-1", 89, "非常匹配")).unwrap();
        assert_eq!(saved.match_score, 89);
        assert_eq!(saved.prep_pack.as_ref(), Some(&pack));

        let stored = store.load_all().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].fit_summary, "非常匹配");
        assert_eq!(stored[0].prep_pack.as_ref(), Some(&pack));
    }

    #[test]
    fn upsert_prep_pack_in_creates_shell_when_missing_and_updates_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let store =
            JsonStore::<InterviewJobAnalysis>::new(tmp.path(), "interview_analyses.json").unwrap();

        let pack_one = sample_pack("一面");
        upsert_prep_pack_in(&store, "job-shell", &pack_one).unwrap();
        let shell = store.get_by_id("job-shell").unwrap().unwrap();
        assert!(shell.fit_summary.is_empty());
        assert_eq!(shell.match_score, 0);
        assert_eq!(shell.prep_pack.as_ref(), Some(&pack_one));

        upsert_analysis_in(&store, sample_analysis("job-full", 92, "核心契合")).unwrap();
        let pack_two = sample_pack("终面");
        upsert_prep_pack_in(&store, "job-full", &pack_two).unwrap();
        let updated = store.get_by_id("job-full").unwrap().unwrap();
        assert_eq!(updated.match_score, 92);
        assert_eq!(updated.fit_summary, "核心契合");
        assert_eq!(updated.prep_pack.as_ref(), Some(&pack_two));
        assert_eq!(store.load_all().unwrap().len(), 2);
    }

    #[test]
    fn delete_by_job_ids_in_removes_matching_and_ignores_empty_or_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let store =
            JsonStore::<InterviewJobAnalysis>::new(tmp.path(), "interview_analyses.json").unwrap();

        upsert_analysis_in(&store, sample_analysis("job-1", 80, "A")).unwrap();
        upsert_analysis_in(&store, sample_analysis("job-2", 85, "B")).unwrap();
        upsert_analysis_in(&store, sample_analysis("job-3", 90, "C")).unwrap();

        assert_eq!(
            delete_by_job_ids_in(&store, &["".to_string(), "missing".to_string()]).unwrap(),
            0
        );
        assert_eq!(
            delete_by_job_ids_in(&store, &["job-1".to_string(), "job-3".to_string()]).unwrap(),
            2
        );
        let remaining = store.load_all().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].job_id, "job-2");
    }

    #[test]
    fn concurrent_upsert_analysis_and_prep_pack_preserve_both_without_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(
            JsonStore::<InterviewJobAnalysis>::new(tmp.path(), "interview_analyses.json").unwrap(),
        );
        let barrier = Arc::new(Barrier::new(2));

        let store_a = Arc::clone(&store);
        let barrier_a = Arc::clone(&barrier);
        let handle_a = thread::spawn(move || {
            barrier_a.wait();
            upsert_analysis_in(&store_a, sample_analysis("race-job", 94, "并发分析结论")).unwrap();
        });

        let store_b = Arc::clone(&store);
        let barrier_b = Arc::clone(&barrier);
        let handle_b = thread::spawn(move || {
            barrier_b.wait();
            upsert_prep_pack_in(&store_b, "race-job", &sample_pack("二面")).unwrap();
        });

        handle_a.join().unwrap();
        handle_b.join().unwrap();

        let all = store.load_all().unwrap();
        assert_eq!(all.len(), 1, "并发写入同一 job_id 不得产生重复记录");
        assert_eq!(all[0].match_score, 94);
        assert_eq!(all[0].fit_summary, "并发分析结论");
        assert!(all[0].prep_pack.is_some());
        assert_eq!(all[0].prep_pack.as_ref().unwrap().target_round, "二面");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn fifty_round_barrier_concurrent_analysis_and_prep_pack_never_clobber() {
        // T2-CF24-02 & T4-05: 50 rounds of Barrier-synchronized upsert_analysis_in vs upsert_prep_pack_in
        for round in 0..50usize {
            let tmp = tempfile::tempdir().unwrap();
            let store = Arc::new(
                JsonStore::<InterviewJobAnalysis>::new(tmp.path(), "interview_analyses.json")
                    .unwrap(),
            );
            let mut seed = sample_analysis("boss:race-2", 70, "初版分析");
            seed.prep_pack = None;
            upsert_analysis_in(&store, seed).unwrap();

            let barrier = Arc::new(tokio::sync::Barrier::new(3));
            let store_a = Arc::clone(&store);
            let barrier_a = Arc::clone(&barrier);
            let task_a = tokio::spawn(async move {
                barrier_a.wait().await;
                upsert_analysis_in(&store_a, sample_analysis("boss:race-2", 92, "高度匹配"))
                    .unwrap();
            });

            let store_b = Arc::clone(&store);
            let barrier_b = Arc::clone(&barrier);
            let task_b = tokio::spawn(async move {
                barrier_b.wait().await;
                upsert_prep_pack_in(&store_b, "boss:race-2", &sample_pack("二面")).unwrap();
            });

            barrier.wait().await;
            task_a.await.unwrap();
            task_b.await.unwrap();

            let all = store.load_all().unwrap();
            assert_eq!(
                all.len(),
                1,
                "round {round}: concurrent upsert must not create duplicate records"
            );
            assert_eq!(all[0].match_score, 92, "round {round}: analysis lost");
            assert_eq!(
                all[0].fit_summary, "高度匹配",
                "round {round}: fit_summary lost"
            );
            let pack = all[0]
                .prep_pack
                .as_ref()
                .unwrap_or_else(|| panic!("round {round}: prep_pack clobbered"));
            assert_eq!(pack.target_round, "二面");
        }
    }
}
