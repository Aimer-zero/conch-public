//! Request, report, coverage, finding, and blocker schemas for `conch_search_logs`.

use super::super::log_intelligence::ExceptionGroup;
use serde::{Deserialize, Serialize};

pub(super) const MAX_CONTAINERS_PER_HOST: usize = 36;
pub(super) const MAX_SYSTEMD_PER_HOST: usize = 10;
pub(super) const MAX_MOUNTED_LOG_FILES_PER_HOST: usize = 6;
pub(super) const MAX_DISPLAY_LIMIT: usize = 500;
pub(super) const DEFAULT_DISPLAY_LIMIT: usize = 50;

pub(super) const DEFAULT_ERROR_KEYWORDS: &[&str] = &[
    "ERROR",
    "Exception",
    "FATAL",
    "PANIC",
    "Traceback",
    "OutOfMemory",
    "OOMKilled",
    "502",
    "503",
    "504",
    "timeout",
    "timed out",
    "ECONNREFUSED",
    "connection refused",
    "failed",
];

#[derive(Debug, Clone, Default)]
pub struct SearchLogsRequest {
    pub sid: Option<String>,
    pub group: Option<String>,
    pub host_ids: Vec<i64>,
    pub host_aliases: Vec<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub query: Vec<String>,
    pub exclude: Vec<String>,
    /// `"search"` (default) or `"errors"` (built-in multi-pattern error triage across the group)
    pub mode: Option<String>,
    /// `"all"` (default for search) or `"any"` (automatic for `mode="errors"`)
    pub include_mode: Option<String>,
    pub case_insensitive: bool,
    pub limit: usize,
    pub services: Vec<String>,
    pub kube_context: Option<String>,
    pub kube_namespace: Option<String>,
    pub connection_id: Option<String>,
    pub include_systemd: bool,
    pub include_mounted_logs: bool,
    pub deduplicate: bool,
    pub group_by_exception: bool,
    pub include_stacktrace: bool,
    pub context_before: usize,
    pub context_after: usize,
    pub sort_by: Option<String>,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogsWindow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    pub effective_since: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_until: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogsScope {
    pub resolved_from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub mode: String,
    pub include_mode: String,
    pub window: SearchLogsWindow,
    pub query: Vec<String>,
    pub exclude: Vec<String>,
    pub case_insensitive: bool,
    pub limit: usize,
}

fn is_false_bool(v: &bool) -> bool {
    !*v
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogMatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<i64>,
    pub service: String,
    pub source_type: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stacktrace: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exception_type: Option<String>,
    #[serde(default, skip_serializing_if = "is_false_bool")]
    pub noise_flag: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relevance_score: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoricalSourceCheck {
    pub host: String,
    pub service: String,
    /// `"docker_exited" | "mounted_log_file" | "kube_previous_container" | "kube_old_replicaset"`
    pub source_type: String,
    pub source_ref: String,
    /// `"complete" | "empty_window" | "window_not_covered" | "permission_denied" | "unavailable" | "error"`
    pub read_status: String,
    pub scanned_lines: usize,
    pub matched_count: usize,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogSourceCoverage {
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<i64>,
    pub service: String,
    /// `"docker" | "kubernetes" | "systemd" | "file" | "database_instance"`
    pub source_type: String,
    /// `"complete" | "empty_window" | "window_not_covered" | "timeout" | "permission_denied" | "host_unreachable" | "not_searchable_boundary" | "error"`
    pub read_status: String,
    pub status_detail: String,
    pub scanned_lines: usize,
    pub matched_count: usize,
    pub returned_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_read_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_read_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_match_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_match_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub historical_sources_checked: Vec<HistoricalSourceCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogHostStatus {
    pub host_id: i64,
    pub alias: String,
    pub host: String,
    pub env: String,
    /// `"complete" | "partial" | "unreachable" | "timeout" | "denied"`
    pub status: String,
    pub sources_checked: usize,
    pub scanned_lines: usize,
    pub matched_count: usize,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncompleteHostItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<i64>,
    pub alias: String,
    pub host: String,
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredInstanceItem {
    pub host: String,
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub state: String,
    pub status: String,
    pub searchable_note: String,
}

/// Unified auto-discovered source catalog entry: clearly separates "service discovered" from
/// "we have read permission", states which tool reads it, what time range is covered, and
/// (for authorized MongoDB/SQL connections) which collections/tables are visible.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSourceEntry {
    pub host: String,
    pub service: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_reachable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_readonly_connection: Option<bool>,
    pub readable: bool,
    pub access_status: String,
    pub recommended_tool: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_collections: Vec<String>,
    pub note: String,
}

/// Clustered error/match finding answering: when, which service, likely cause, and log source.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogFinding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    pub host: String,
    pub service: String,
    pub source_type: String,
    pub count: usize,
    pub likely_cause: String,
    pub sample_message: String,
}

/// Exact step where log collection or data-source access was blocked, with actionable remediation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogBlocker {
    /// `"scope_auth" | "credential_unlock" | "ssh_connect" | "service_discovery" | "log_read" | "log_coverage" | "data_source_config"`
    pub step: String,
    pub target: String,
    pub reason: String,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogsSummary {
    /// `"complete_with_matches" | "complete_no_match" | "partial_incomplete" | "window_not_covered" | "blocked"`
    pub verdict: String,
    pub headline: String,
    pub hosts_total: usize,
    pub hosts_checked: usize,
    pub hosts_incomplete: usize,
    pub sources_total: usize,
    pub sources_complete: usize,
    pub sources_empty_window: usize,
    pub sources_window_not_covered: usize,
    pub sources_permission_denied: usize,
    pub sources_timeout: usize,
    pub sources_error: usize,
    pub total_scanned_lines: usize,
    pub total_matched: usize,
    pub returned_matches: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchLogsReport {
    pub scope: SearchLogsScope,
    pub summary: SearchLogsSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<SearchLogFinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exception_groups: Vec<ExceptionGroup>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub deduplicated_removed_count: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub noise_demoted_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<SearchLogBlocker>,
    pub matches: Vec<SearchLogMatch>,
    pub hosts: Vec<SearchLogHostStatus>,
    pub incomplete_hosts: Vec<IncompleteHostItem>,
    pub sources: Vec<SearchLogSourceCoverage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_catalog: Vec<DiscoveredSourceEntry>,
    pub historical_sources_checked: Vec<HistoricalSourceCheck>,
    pub discovered_instances: Vec<DiscoveredInstanceItem>,
    pub discovery_boundaries: Vec<String>,
    pub elapsed_ms: u64,
}
