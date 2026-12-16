export interface BackupStats {
  job_details_count: number;
  chat_messages_count: number;
  interview_analyses_count: number;
  user_resumes_count: number;
  job_profile_snapshots_count?: number;
  manual_reviews_count?: number;
  auto_reply_logs_count?: number;
  processed_job_ids_count?: number;
  company_history_count?: number;
  llm_usage_records_count?: number;
  decision_audit_records_count?: number;
  task_history_records_count?: number;
}

export interface ExportManifest {
  version: string;
  app_version: string;
  exported_at: string;
  stats: BackupStats;
  includes_config: boolean;
}

export interface ImportResultStats {
  job_details_added: number;
  job_details_updated: number;
  chat_messages_added: number;
  interview_analyses_added: number;
  interview_analyses_updated: number;
  user_resumes_added: number;
  config_imported: boolean;
  job_profile_snapshots_added?: number;
  job_profile_snapshots_updated?: number;
  manual_reviews_added?: number;
  manual_reviews_updated?: number;
  auto_reply_logs_added?: number;
  processed_job_ids_added?: number;
  company_history_added?: number;
  company_history_updated?: number;
  llm_usage_records_added?: number;
  llm_usage_records_updated?: number;
  decision_audit_records_added?: number;
  task_history_records_added?: number;
}

export type ImportStrategy = "merge" | "overwrite";
