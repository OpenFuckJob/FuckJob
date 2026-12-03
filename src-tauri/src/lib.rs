pub mod agent;
pub mod auto_analysis;
pub mod browser;
pub mod command;
pub mod config;
pub mod credential;
pub mod dao;
pub mod error;
pub mod job_description;
pub mod llm;
pub mod logger;
pub mod notification;
pub mod reminder;
pub mod rpa;
pub mod storage;
pub mod task;
pub mod tray;
pub mod utils;
pub mod verify;
use tauri::Manager;

#[doc(hidden)]
pub fn app_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            let data_dir = handle.path().app_data_dir().map_err(|e| e.to_string())?;
            let config_path = config::config_path(&handle).map_err(|e| e.to_string())?;
            storage::migration::migrate_to_current(
                &storage::migration::MigrationPaths::new(config_path, data_dir.clone()),
                &credential::KeyringCredentialBackend::default(),
            )
            .map_err(|e| e.to_string())?;
            browser::init_app_handle(handle.clone()).map_err(|e| e.to_string())?;
            notification::init_app_handle(handle.clone());
            logger::init(&handle).map_err(|e| e.to_string())?;
            dao::init(&data_dir).map_err(|e| e.to_string())?;
            reminder::start_scheduler(handle.clone());
            tray::setup_tray(app).map_err(|e| e.to_string())?;
            tray::refresh_tray_status(&handle);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && tray::should_hide_on_close(window.app_handle()) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            command::base::open_external_url,
            command::base::write_export_text_file,
            command::config::load_app_config,
            command::config::save_app_config,
            command::config::import_app_config,
            command::config::export_app_config,
            command::config::parse_resume_pdf,
            command::config::bootstrap_profile_from_resume,
            command::config::check_browser_env,
            command::rpa::run_flow::check_env,
            command::rpa::run_flow::get_readiness_report,
            command::rpa::run_flow::start_job_task,
            command::rpa::run_flow::get_job_task_status,
            command::rpa::run_flow::stop_job_task,
            command::rpa::run_flow::resume_auth_paused_task,
            command::rpa::run_flow::sync_platform_status,
            command::rpa::run_flow::read_log_file,
            command::job::job_list,
            command::job::job_open_source,
            command::job::job_list_with_status,
            command::job::job_sync_status,
            command::job::job_search_overview,
            command::job::job_today_greet_counts,
            command::job::clear_platform_guard_state,
            command::job::job_update,
            command::job::job_update_crm,
            command::job::job_delete,
            command::job::job_batch_delete,
            command::job::job_export,
            command::job::export_weekly_review_markdown,
            command::job::export_job_interview_cheat_sheet,
            command::job::search_job_workspace,
            command::job::job_analyze,
            command::job::job_analyze_batch,
            command::job::job_description_view,
            command::job::chat_messages_by_job,
            command::job::draft_followup_message,
            command::job::draft_followup_result,
            command::job::job_generate_interview_prep,
            command::job::job_generate_offer_advice,
            command::job::job_batch_update_stage,
            command::job::job_batch_update_tags,
            command::job::list_interview_conflicts,
            command::job::job_archive_stale,
            command::job::job_batch_blacklist_companies,
            command::manual_review::manual_review_list,
            command::manual_review::manual_review_resolve,
            command::manual_review::manual_review_clear,
            command::manual_review::job51_resolve_delivery,
            command::analysis::analysis_list,
            command::analysis::analysis_get_by_job_id,
            command::llm::generate_job_filter_rules,
            command::llm::parse_job_keyword_filters,
            command::notification::test_notification_webhook,
            reminder::send_daily_digest_now,
            command::llm_provider::get_llm_credential_status,
            command::llm_provider::set_llm_api_key,
            command::llm_provider::clear_llm_api_key,
            command::llm_provider::list_llm_models,
            command::llm_provider::test_llm_connection,
            command::llm_provider::get_llm_credential_status_for,
            command::llm_provider::set_llm_api_key_for,
            command::llm_provider::clear_llm_api_key_for,
            command::llm_provider::list_llm_credential_status,
            command::llm_provider::swap_llm_credentials,
            command::llm_provider::test_llm_entry_connection,
            command::llm_provider::list_llm_models_for,
            command::data_management::export_data_bundle,
            command::data_management::inspect_data_bundle,
            command::data_management::import_data_bundle,
            command::audit::list_decision_audit,
            command::audit::clear_decision_audit,
            command::audit::list_task_history,
            command::audit::clear_task_history,
            command::audit::unskip_processed_job,
            command::audit::get_llm_usage_summary,
            command::audit::clear_llm_usage_ledger,
            command::audit::list_agent_traces,
            command::audit::clear_agent_traces,
            command::audit::preview_greet_prompt,
            command::audit::preview_reply_prompt
        ])
        .build(app_context())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } => {
                if !has_visible_windows {
                    tray::show_main_window(app_handle);
                }
            }
            tauri::RunEvent::ExitRequested { .. } => {
                tray::prepare_app_exit();
            }
            _ => {}
        }
        #[cfg(not(target_os = "macos"))]
        let _ = app_handle;
    });
}
