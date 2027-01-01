//! Autonomous MicroLab parallel headless (`mode: "remote-controlled"`) pool orchestrator.
//!
//! Dispatches `M` canonical Fullmag simulation shards (such as `eigensolve` across external
//! magnetic field `B_ext` points with pre-relaxed state artifacts) over `N` warm MicroLab
//! worker daemons using dynamic work-stealing, strict GPU lane provenance, confined local
//! storage I/O, transient tunnel recovery, and automatic Slurm worker teardown.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::{DefaultBodyLimit, Extension, Path as AxumPath},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post, MethodRouter},
    Json,
};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use uuid::Uuid;

use super::{
    assert_session_current, no_store, queue::Partition, registry_unavailable, session_handle,
    unix_time_ms, workspace, BoxFuture, MicroLabSessions,
};
pub(super) use crate::router_v2::handlers::sessions::fmr_study::{FmrBand, FmrPoint};
#[path = "pools_fmr_transport.rs"]
mod fmr_transport;
use crate::{error::ApiError, server_mode::ServerDeploymentMode};

const QUEUE_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag";
const WORKLOAD_ORIGIN: &str = "https://workloads.amucontainers.orion.zfns.eu.org";
pub const SESSION_SCOPE_HEADER: &str = "x-fullmag-session-scope";

const MAX_POOLS_IN_REGISTRY: usize = 128;
const MAX_POOL_WORKERS: usize = 32;
pub(super) const MIN_PCSS_CPUS: u32 = 10;
pub(super) const MIN_PCSS_MEMORY_GB: u32 = 24;

pub(super) fn meets_pcss_resource_minimum(num_cpus: u32, memory_gb: u32) -> bool {
    num_cpus >= MIN_PCSS_CPUS && memory_gb >= MIN_PCSS_MEMORY_GB
}

pub(super) const MAX_POOL_TASKS: usize = 1000;
pub(super) const MAX_SCRIPT_BYTES: usize = 1024 * 1024;
pub(super) const MAX_INPUT_FILE_BYTES: usize = 128 * 1024 * 1024;
const MAX_SHARD_ATTEMPTS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RequestedDevice {
    Auto,
    Gpu,
    Cpu,
}

impl RequestedDevice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    #[default]
    ContinueIndependent,
    StopOnFirstError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PoolStatus {
    Provisioning,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl PoolStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShardStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl ShardStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PoolControlAction {
    Pause,
    Resume,
    Cancel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PoolControlRequest {
    action: PoolControlAction,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PoolInputFile {
    pub remote_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_utf8: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ShardArtifactCarrySpec {
    pub source_shard_id: String,
    pub source_relative_path: String,
    pub target_remote_name: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PoolTaskSpec {
    pub shard_id: String,
    pub label: String,
    pub script_source: String,
    #[serde(default)]
    pub input_files: Vec<PoolInputFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on_shards: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carry_artifacts_from: Vec<ShardArtifactCarrySpec>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePoolRequest {
    pub name: String,
    pub project_id: u64,
    pub partition: Partition,
    pub max_workers: usize,
    pub num_cpus: u32,
    pub memory_gb: u32,
    pub time_limit: String,
    pub requested_device: RequestedDevice,
    #[serde(default)]
    pub failure_policy: FailurePolicy,
    #[serde(default)]
    pub output_directory: Option<String>,
    #[serde(default)]
    pub shared_files: Vec<PoolInputFile>,
    pub tasks: Vec<PoolTaskSpec>,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct PoolOutputFile {
    pub path: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct PoolWorkerStatus {
    pub slot: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<u64>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_shard_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct PoolShardStatus {
    pub shard_id: String,
    pub label: String,
    pub status: ShardStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_task_id: Option<u64>,
    pub attempts: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_execution: Option<serde_json::Value>,
    pub output_files: Vec<PoolOutputFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_details: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct MicroLabPoolSummary {
    pub pool_id: String,
    pub name: String,
    pub status: PoolStatus,
    pub project_id: u64,
    pub partition: Partition,
    pub requested_device: RequestedDevice,
    pub failure_policy: FailurePolicy,
    pub max_workers: usize,
    pub num_cpus: u32,
    pub memory_gb: u32,
    pub time_limit: String,
    pub total_tasks: usize,
    pub completed_tasks: usize,
    pub running_tasks: usize,
    pub failed_tasks: usize,
    pub queued_tasks: usize,
    pub output_directory: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct ListPoolsResponse {
    pub(super) pools: Vec<MicroLabPoolSummary>,
}

#[derive(Clone, Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct MicroLabPoolDetail {
    pub pool_id: String,
    pub name: String,
    pub status: PoolStatus,
    pub project_id: u64,
    pub partition: Partition,
    pub requested_device: RequestedDevice,
    pub failure_policy: FailurePolicy,
    pub max_workers: usize,
    pub num_cpus: u32,
    pub memory_gb: u32,
    pub time_limit: String,
    pub total_tasks: usize,
    pub completed_tasks: usize,
    pub running_tasks: usize,
    pub failed_tasks: usize,
    pub queued_tasks: usize,
    pub output_directory: String,
    pub workers: Vec<PoolWorkerStatus>,
    pub shards: Vec<PoolShardStatus>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
}

pub type ShardCompletionHook = Arc<dyn Fn(&str, &PoolShardStatus) + Send + Sync + 'static>;

#[derive(Clone)]
pub(super) struct ResolvedStagedFile {
    pub(super) remote_rel_path: String,
    pub(super) target_dir: String,
    pub(super) file_name: String,
    pub(super) bytes: Arc<Vec<u8>>,
    pub(super) sha256: String,
}

#[derive(Clone)]
struct ResolvedCarrySpec {
    source_shard_idx: usize,
    source_shard_id: String,
    source_relative_path: String,
    target_remote_rel_path: String,
    target_dir: String,
    target_file_name: String,
    required: bool,
}

#[derive(Clone)]
struct ResolvedShardSpec {
    shard_id: String,
    label: String,
    script_source: String,
    script_sha256: String,
    backend_hint: &'static str,
    input_files: Vec<ResolvedStagedFile>,
    depends_on_indices: Vec<usize>,
    carry_artifacts_from: Vec<ResolvedCarrySpec>,
    fmr_parameters: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct WorkerGrant {
    pub ready: bool,
    pub base_url: String,
    pub token: String,
}

pub(super) struct ShardExecutionOutcome {
    pub(super) resolved_execution: serde_json::Value,
    pub(super) output_files: Vec<PoolOutputFile>,
}

#[derive(Debug)]
pub(super) enum ShardExecError {
    Transient(String),
    Deterministic { summary: String, details: String },
    ExecutionLaneViolation { summary: String, details: String },
    Cancelled,
}

struct ActiveWorkerSession {
    backend_hint: &'static str,
    requested_device: RequestedDevice,
    session_scope: Option<String>,
    effective_execution: serde_json::Value,
    portable_fem_relax_handoff_ready: bool,
    imported_relax: Option<fmr_transport::ImportedRelax>,
    uploaded_shared_files: HashSet<(String, String)>,
}

#[derive(Clone)]
pub struct PoolTimingConfig {
    pub connect_poll_interval: Duration,
    pub max_connect_polls: usize,
    pub command_initial_poll: Duration,
    pub command_max_poll: Duration,
    pub max_command_polls: usize,
}

impl Default for PoolTimingConfig {
    fn default() -> Self {
        Self {
            connect_poll_interval: Duration::from_secs(2),
            max_connect_polls: 900, // up to 30 minutes waiting for Slurm allocation
            command_initial_poll: Duration::from_millis(150),
            command_max_poll: Duration::from_secs(2),
            max_command_polls: 7200,
        }
    }
}

#[derive(Clone)]
pub struct PoolFsPolicy {
    allowed_roots: Vec<PathBuf>,
    default_pool_base: Option<PathBuf>,
}

impl PoolFsPolicy {
    pub fn from_env() -> Self {
        let mut candidates = Vec::new();
        if let Some(script_out) = std::env::var_os("FULLMAG_SCRIPT_OUTPUT_DIRECTORY")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            candidates.push(script_out);
        }
        candidates.push(PathBuf::from("/opt/fullmag/script-output"));
        if let Some(ws_dir) = std::env::var_os("FULLMAG_WORKSPACE_STATE_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            candidates.push(ws_dir);
        }
        candidates.push(PathBuf::from("/user-data"));
        candidates.push(PathBuf::from("/state"));
        if let Some(storage_root) = std::env::var_os("FULLMAG_PROJECT_STORAGE_ROOT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            candidates.push(storage_root.join("user-data"));
            candidates.push(storage_root.join("results"));
        }
        if let Ok(state_dir) = fullmag_workspace::state_dir() {
            candidates.push(state_dir);
        }

        let mut allowed_roots = Vec::new();
        for candidate in candidates {
            if candidate.is_absolute() && !is_symlink(&candidate) {
                if let Ok(canon) = fs::canonicalize(&candidate) {
                    if !allowed_roots.contains(&canon) {
                        allowed_roots.push(canon);
                    }
                }
            }
        }
        let default_pool_base = allowed_roots
            .first()
            .map(|root| root.join("microlab-pools"));
        Self {
            allowed_roots,
            default_pool_base,
        }
    }

    pub fn for_roots(roots: Vec<PathBuf>) -> Self {
        let allowed_roots: Vec<PathBuf> = roots
            .into_iter()
            .filter_map(|p| fs::canonicalize(p).ok())
            .collect();
        let default_pool_base = allowed_roots
            .first()
            .map(|root| root.join("microlab-pools"));
        Self {
            allowed_roots,
            default_pool_base,
        }
    }

    #[cfg(test)]
    pub(super) fn for_tests(roots: Vec<PathBuf>) -> Self {
        Self::for_roots(roots)
    }

    fn resolve_confined_read_file(&self, raw_path: &str) -> Result<Vec<u8>, ApiError> {
        let candidate = PathBuf::from(raw_path.trim());
        if !candidate.is_absolute() || has_parent_dir(&candidate) || is_symlink(&candidate) {
            return Err(fs_confinement_error(
                "Input local_path must be an absolute non-symlink path inside permitted Fullmag user storage.",
            ));
        }
        let canon = fs::canonicalize(&candidate).map_err(|_| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "microlab_pool_input_not_found",
                "A referenced pool input file does not exist or is unreadable.",
            )
        })?;
        if !self.is_within_allowed_roots(&canon) {
            return Err(fs_confinement_error(
                "Input local_path is outside permitted Fullmag user storage roots.",
            ));
        }
        read_nofollow_bounded(&canon, MAX_INPUT_FILE_BYTES)
    }

    pub(super) fn resolve_confined_output_dir(
        &self,
        requested: Option<&str>,
        pool_id: &str,
    ) -> Result<PathBuf, ApiError> {
        let target = match requested.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let path = PathBuf::from(raw);
                if !path.is_absolute() || has_parent_dir(&path) {
                    return Err(fs_confinement_error(
                        "Pool output_directory must be an absolute path without '..' traversal.",
                    ));
                }
                path
            }
            None => self
                .default_pool_base
                .as_ref()
                .map(|base| base.join(pool_id))
                .ok_or_else(|| {
                    fs_confinement_error("No writable Fullmag user storage root is configured.")
                })?,
        };

        for ancestor in target.ancestors() {
            if ancestor.as_os_str().is_empty() {
                break;
            }
            if fs::symlink_metadata(ancestor).is_ok() && is_symlink(ancestor) {
                return Err(fs_confinement_error(
                    "Pool output_directory cannot traverse symbolic links.",
                ));
            }
        }

        // Find the deepest existing ancestor to verify confinement before creating subdirectories.
        let mut existing_ancestor = target.as_path();
        while !existing_ancestor.exists() {
            existing_ancestor = existing_ancestor.parent().ok_or_else(|| {
                fs_confinement_error("Pool output_directory has no valid existing parent.")
            })?;
        }
        let canon_ancestor = fs::canonicalize(existing_ancestor).map_err(|_| {
            fs_confinement_error("Pool output_directory parent could not be resolved.")
        })?;
        if !self.is_within_allowed_roots(&canon_ancestor) {
            return Err(fs_confinement_error(
                "Pool output_directory must reside inside permitted Fullmag user storage roots.",
            ));
        }

        fs::create_dir_all(&target).map_err(|_| {
            ApiError::with_status_and_code(
                StatusCode::INTERNAL_SERVER_ERROR,
                "microlab_pool_output_dir_failed",
                "Fullmag could not create the pool output directory.",
            )
        })?;
        let canon_target = fs::canonicalize(&target).map_err(|_| {
            fs_confinement_error("Pool output_directory could not be verified after creation.")
        })?;
        if !self.is_within_allowed_roots(&canon_target) {
            return Err(fs_confinement_error(
                "Resolved pool output_directory escaped permitted Fullmag user storage roots.",
            ));
        }
        Ok(canon_target)
    }

    fn is_within_allowed_roots(&self, canonical_path: &Path) -> bool {
        self.allowed_roots
            .iter()
            .any(|root| canonical_path.starts_with(root))
    }
}

/// Only ambiguous admissions retain their credential-free submission for reconciliation.
#[derive(Debug)]
pub struct SubmissionError {
    pub message: String,
    pub unresolved: Option<serde_json::Value>,
}

impl From<String> for SubmissionError {
    fn from(message: String) -> Self {
        Self { message, unresolved: None }
    }
}

fn admission_receipt(
    payload: &serde_json::Value,
    operation: &str,
) -> Result<Option<u64>, String> {
    if payload["operation"] == operation {
        match payload["ids"].as_array().map(Vec::as_slice) {
            Some([id]) if id.as_u64().is_some_and(|id| id > 0) => return Ok(id.as_u64()),
            Some([]) if operation == "resolve_engine" => return Ok(None),
            _ => {}
        }
    }
    Err("MicroLab did not return a valid single-worker receipt.".to_owned())
}

pub trait PoolControlDriver: Send + Sync + 'static {
    fn is_local(&self) -> bool { false }
    fn release_catalog<'a>(&'a self, _token: &'a str) -> BoxFuture<'a, Option<Vec<serde_json::Value>>> {
        Box::pin(async { None })
    }
    fn finish_pool<'a>(&'a self, _pool_id: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    fn resolve_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _submission: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<Option<u64>, String>> {
        Box::pin(async { Err("Engine submission lookup is unavailable.".to_owned()) })
    }

    fn enqueue_worker<'a>(
        &'a self,
        access_token: &'a str,
        project_id: Option<u64>,
        name: &'a str,
        partition: Partition,
        num_cpus: u32,
        memory_gb: u32,
        time_limit: &'a str,
        request_id: Uuid,
    ) -> BoxFuture<'a, Result<u64, SubmissionError>>;

    fn connect_worker<'a>(
        &'a self,
        access_token: &'a str,
        username: &'a str,
        task_id: u64,
    ) -> BoxFuture<'a, Result<WorkerGrant, String>>;

    fn cancel_worker<'a>(
        &'a self,
        access_token: &'a str,
        user_id: i64,
        task_id: u64,
    ) -> BoxFuture<'a, Result<(), String>>;

    fn worker_http_client(&self) -> Result<&reqwest::Client, String>;

    fn validate_worker_url(&self, base_url: &str, username: &str, task_id: u64) -> bool {
        base_url == format!("{WORKLOAD_ORIGIN}/@{username}/fullmag-worker-{task_id}")
    }
}

pub(super) struct ReqwestPoolControlDriver {
    temporary_engine: bool,
    microlab_client: Result<reqwest::Client, ()>,
    worker_client: Result<reqwest::Client, ()>,
}

impl ReqwestPoolControlDriver {
    pub(super) fn temporary_engine() -> Self {
        Self { temporary_engine: true, ..Self::new() }
    }

    pub(super) fn new() -> Self {
        let build = |https_only: bool| {
            reqwest::Client::builder()
                .https_only(https_only)
                .no_proxy()
                .redirect(Policy::none())
                .user_agent("Fullmag-PoolOrchestrator")
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(|_| ())
        };
        Self {
            temporary_engine: false,
            microlab_client: build(true),
            worker_client: build(true),
        }
    }

    fn microlab_client(&self) -> Result<&reqwest::Client, String> {
        self.microlab_client
            .as_ref()
            .map_err(|_| "MicroLab HTTPS client is unavailable.".to_string())
    }
}

fn worker_enqueue_body(
    temporary_engine: bool,
    project_id: Option<u64>,
    name: &str,
    partition: Partition,
    num_cpus: u32,
    memory_gb: u32,
    time_limit: &str,
    request_id: Uuid,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "operation": "enqueue",
        "project_id": project_id,
        "name": name,
        "mode": "remote-controlled",
        "scripts": [],
        "partition": partition,
        "num_cpus": num_cpus,
        "memory_gb": memory_gb,
        "time_limit": time_limit,
        "request_id": request_id.to_string(),
    });
    // Older MicroLab versions reject unknown fields on ordinary pool requests.
    if temporary_engine {
        body["workspace"] = "temporary".into();
    }
    body
}

fn format_upstream_http_error(action: &str, status: StatusCode, body: &[u8]) -> String {
    let prefix = format!("MicroLab {action} returned HTTP {status}.");
    let detail = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|json| extract_upstream_error_detail(&json))
        .or_else(|| {
            let text = String::from_utf8_lossy(body);
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.starts_with('<') {
                None
            } else {
                Some(trimmed.to_string())
            }
        });
    match detail.and_then(|raw| workspace::redact_and_truncate(Some(raw), 240)) {
        Some(reason) if !reason.is_empty() => format!("{prefix} {reason}"),
        _ => prefix,
    }
}

fn extract_upstream_error_detail(payload: &serde_json::Value) -> Option<String> {
    if let Some(detail) = payload.get("detail") {
        if let Some(text) = detail.as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        if let Some(message) = detail.get("message").and_then(|value| value.as_str()) {
            let message = message.trim();
            if !message.is_empty() {
                return Some(message.to_owned());
            }
        }
        if let Some(items) = detail.as_array() {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| {
                    if let Some(s) = item.as_str() {
                        let t = s.trim();
                        return (!t.is_empty()).then(|| t.to_string());
                    }
                    let obj = item.as_object()?;
                    let msg = obj.get("msg").and_then(|v| v.as_str())?.trim();
                    if msg.is_empty() {
                        return None;
                    }
                    let loc = obj
                        .get("loc")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|part| {
                                    part.as_str()
                                        .map(str::to_string)
                                        .or_else(|| part.as_u64().map(|n| n.to_string()))
                                })
                                .filter(|part| part != "body")
                                .collect::<Vec<_>>()
                                .join(".")
                        })
                        .filter(|s| !s.is_empty());
                    Some(match loc {
                        Some(field) => format!("{field}: {msg}"),
                        None => msg.to_string(),
                    })
                })
                .take(4)
                .collect();
            if !parts.is_empty() {
                return Some(parts.join("; "));
            }
        }
    }
    for key in ["message", "error"] {
        if let Some(text) = payload.get(key).and_then(|v| v.as_str()) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

async fn read_bounded_queue_reply(mut resp: reqwest::Response) -> Vec<u8> {
    const MAX_ERR_BYTES: usize = 4096;
    let mut body = Vec::new();
    while body.len() < MAX_ERR_BYTES {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                let len = chunk.len().min(MAX_ERR_BYTES - body.len());
                body.extend_from_slice(&chunk[..len]);
            }
            Ok(None) => break,
            Err(_) => return Vec::new(),
        }
    }
    body
}

fn cancellation_confirmed(reply: &serde_json::Value) -> Option<bool> {
    if reply["operation"] != "cancel" { return None; }
    match (reply["status"].as_str()?, reply["cancelled"].as_bool()?) {
        ("CANCELLED", true) | ("FAILED" | "COMPLETED" | "TIMEOUT", false) => Some(true),
        ("cancellation_requested", false) => Some(false),
        _ => None,
    }
}

// Only an owner-scoped project worker can close a pending receipt.
// Absence from the bounded catalog is never evidence of release.
fn apply_release_receipt(worker: &mut PoolWorkerStatus, project: u64, rows: &[serde_json::Value]) -> bool {
    let Some(task) = worker.task_id else { return false };
    if worker.status != "release_unconfirmed" || worker.current_shard_id.is_some() {
        return false;
    }
    let mut matching = rows.iter().filter(|row| row["id"].as_u64() == Some(task));
    let Some(row) = matching.next() else { return false };
    if matching.next().is_some() || row["project_id"].as_u64() != Some(project)
        || !matches!(row["status"].as_str(), Some("CANCELLED" | "COMPLETED" | "FAILED" | "TIMEOUT"))
    {
        return false;
    }
    worker.status = "released".into();
    worker.last_error = None;
    true
}

impl PoolControlDriver for ReqwestPoolControlDriver {
    fn release_catalog<'a>(&'a self, token: &'a str) -> BoxFuture<'a, Option<Vec<serde_json::Value>>> {
        Box::pin(async move {
            if self.temporary_engine { return None; }
            let mut response = self.microlab_client().ok()?.post(QUEUE_URL)
                .bearer_auth(token).json(&serde_json::json!({"operation":"catalog"}))
                .timeout(Duration::from_secs(15)).send().await.ok()?;
            if !response.status().is_success() { return None; }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if bytes.len() + chunk.len() > 4 * 1024 * 1024 { return None; }
                bytes.extend_from_slice(&chunk);
            }
            #[derive(Deserialize)]
            struct Catalog { operation: String, workers: Vec<serde_json::Value> }
            let catalog: Catalog = serde_json::from_slice(&bytes).ok()?;
            (catalog.operation == "catalog").then_some(catalog.workers)
        })
    }

    fn resolve_worker<'a>(
        &'a self,
        access_token: &'a str,
        submission: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<Option<u64>, String>> {
        Box::pin(async move {
            if !self.temporary_engine || submission["workspace"] != "temporary" {
                return Err("Only a temporary worker has a Compute Engine receipt.".into());
            }
            let resp = self.microlab_client()?
                .post(QUEUE_URL)
                .bearer_auth(access_token)
                .header(header::ACCEPT, "application/json")
                .json(&serde_json::json!({"operation":"resolve_engine","submission":submission}))
                .send()
                .await
                .map_err(|_| "Could not read the MicroLab submission receipt.".to_owned())?;
            let status = resp.status();
            let bytes = read_bounded_queue_reply(resp).await;
            if !status.is_success() {
                return Err(format_upstream_http_error("resolve_engine", status, &bytes));
            }
            let payload = serde_json::from_slice(&bytes)
                .map_err(|_| "Invalid MicroLab submission receipt.".to_owned())?;
            admission_receipt(&payload, "resolve_engine")
        })
    }

    fn enqueue_worker<'a>(
        &'a self,
        access_token: &'a str,
        project_id: Option<u64>,
        name: &'a str,
        partition: Partition,
        num_cpus: u32,
        memory_gb: u32,
        time_limit: &'a str,
        request_id: Uuid,
    ) -> BoxFuture<'a, Result<u64, SubmissionError>> {
        Box::pin(async move {
            if project_id == Some(0) || (!self.temporary_engine && project_id.is_none()) {
                return Err("A project-backed pool requires a positive project ID.".to_owned().into());
            }
            let client = self.microlab_client()?;
            if self.temporary_engine {
                super::queue::require_temporary_engine(access_token, partition).await?;
            }
            let body = worker_enqueue_body(
                self.temporary_engine, project_id, name, partition, num_cpus, memory_gb, time_limit, request_id,
            );
            let reply = client
                .post(QUEUE_URL)
                .bearer_auth(access_token)
                .header(header::ACCEPT, "application/json")
                .json(&body)
                .send()
                .await;
            let message = match reply {
                Ok(resp) => {
                    let status = resp.status();
                    let bytes = read_bounded_queue_reply(resp).await;
                    if status.is_success() {
                        if let Ok(payload) = serde_json::from_slice(&bytes) {
                            if let Ok(Some(task)) = admission_receipt(&payload, "enqueue") {
                                return Ok(task);
                            }
                        }
                        "MicroLab returned an incomplete submission receipt.".to_string()
                    } else {
                        let error = format_upstream_http_error("enqueue", status, &bytes);
                        if status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT {
                            return Err(error.into());
                        }
                        error
                    }
                }
                Err(error) if error.is_connect() => {
                    return Err("Could not connect to the MicroLab queue.".to_string().into());
                }
                Err(_) => "Lost the response from the MicroLab queue.".to_string(),
            };
            if !self.temporary_engine {
                // A lost or incomplete reply may still have created the task.
                // Keep only the request identity for reconciliation.
                return Err(SubmissionError {
                    message,
                    unresolved: Some(serde_json::json!({"request_id": request_id})),
                });
            }
            // Only a read is safe after an ambiguous response. Never enqueue
            // another allocation speculatively, including on an HTTP timeout.
            if let Ok(Some(task)) = self.resolve_worker(access_token, &body).await {
                return Ok(task);
            }
            Err(SubmissionError {
                message: format!("Submission {request_id} unconfirmed. Verify Remote Tasks before retrying. {message}"),
                unresolved: Some(body),
            })
        })
    }

    fn connect_worker<'a>(
        &'a self,
        access_token: &'a str,
        username: &'a str,
        task_id: u64,
    ) -> BoxFuture<'a, Result<WorkerGrant, String>> {
        Box::pin(async move {
            let client = self.microlab_client()?;
            let resp = client
                .post(QUEUE_URL)
                .bearer_auth(access_token)
                .header(header::ACCEPT, "application/json")
                .json(&serde_json::json!({
                    "operation": "connect",
                    "task_id": task_id,
                }))
                .send()
                .await
                .map_err(|_| "Failed to poll MicroLab worker tunnel readiness.".to_string())?;
            if !resp.status().is_success() {
                let status = resp.status();
                let err_body = read_bounded_queue_reply(resp).await;
                return Err(format_upstream_http_error("connect", status, &err_body));
            }
            let payload: serde_json::Value = resp
                .json()
                .await
                .map_err(|_| "MicroLab connect returned invalid JSON.".to_string())?;
            let ready = payload["ready"]
                .as_bool()
                .ok_or_else(|| "MicroLab connect response missing boolean 'ready'.".to_string())?;
            if !ready {
                return Ok(WorkerGrant { ready, base_url: String::new(), token: String::new() });
            }
            let base_url = payload["base_url"]
                .as_str()
                .ok_or_else(|| "MicroLab connect response missing 'base_url'.".to_string())?
                .to_owned();
            let token = payload["token"]
                .as_str()
                .ok_or_else(|| "MicroLab connect response missing 'token'.".to_string())?
                .to_owned();
            if !self.validate_worker_url(&base_url, username, task_id) {
                return Err("MicroLab connect returned an untrusted worker URL.".to_string());
            }
            if ready {
                let token_valid = (32..=1024).contains(&token.len())
                    && token
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c));
                if !token_valid {
                    return Err("MicroLab connect returned an invalid worker token.".to_string());
                }
            }
            Ok(WorkerGrant {
                ready,
                base_url,
                token,
            })
        })
    }

    fn cancel_worker<'a>(
        &'a self,
        access_token: &'a str,
        _user_id: i64,
        task_id: u64,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let client = self.microlab_client()?;
            // Only the signed owner/attempt-aware bridge may cancel an engine.
            // A successful HTTP exchange does not imply a terminal Slurm state.
            for attempt in 0..10 {
                let response = client.post(QUEUE_URL)
                    .bearer_auth(access_token)
                    .header(header::ACCEPT, "application/json")
                    .json(&serde_json::json!({"operation":"cancel", "task_id":task_id}))
                    .send().await.map_err(|_| format!("Could not confirm cancellation of task #{task_id}."))?;
                if !response.status().is_success() {
                    let status = response.status();
                    let body = read_bounded_queue_reply(response).await;
                    return Err(format_upstream_http_error("cancel", status, &body));
                }
                let reply: serde_json::Value = response.json().await
                    .map_err(|_| "Invalid worker cancellation reply.".to_string())?;
                match cancellation_confirmed(&reply) {
                    Some(true) => return Ok(()),
                    Some(false) if attempt < 9 => tokio::time::sleep(Duration::from_secs(2)).await,
                    _ => break,
                }
            }
            Err(format!("MicroLab did not confirm that task #{task_id} stopped. Check the queue before retrying."))
        })
    }

    fn worker_http_client(&self) -> Result<&reqwest::Client, String> {
        self.worker_client
            .as_ref()
            .map_err(|_| "Worker HTTP client is unavailable.".to_string())
    }
}

struct PoolInner {
    pool_id: String,
    owner_id: i64,
    username: String,
    access_token: String,
    renewal_handle: Option<String>,
    name: String,
    status: PoolStatus,
    project_id: u64,
    partition: Partition,
    requested_device: RequestedDevice,
    failure_policy: FailurePolicy,
    max_workers: usize,
    num_cpus: u32,
    memory_gb: u32,
    time_limit: String,
    output_directory: PathBuf,
    workers: Vec<PoolWorkerStatus>,
    shards: Vec<PoolShardStatus>,
    created_at_ms: u64,
    updated_at_ms: u64,
    ended_at_ms: Option<u64>,
    pause_requested: bool,
    cancel_requested: bool,
    stop_claiming: bool,
    publication_complete: bool,
    checkpoint_receipts_reconcilable: bool,
    release_receipts_synced: bool,
}

impl PoolInner {
    fn summary(&self) -> MicroLabPoolSummary {
        let (completed, running, failed, queued) = self.counts();
        MicroLabPoolSummary {
            pool_id: self.pool_id.clone(),
            name: self.name.clone(),
            status: self.status,
            project_id: self.project_id,
            partition: self.partition,
            requested_device: self.requested_device,
            failure_policy: self.failure_policy,
            max_workers: self.max_workers,
            num_cpus: self.num_cpus,
            memory_gb: self.memory_gb,
            time_limit: self.time_limit.clone(),
            total_tasks: self.shards.len(),
            completed_tasks: completed,
            running_tasks: running,
            failed_tasks: failed,
            queued_tasks: queued,
            output_directory: self.output_directory.to_string_lossy().into_owned(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            ended_at_ms: self.ended_at_ms,
        }
    }

    fn detail(&self) -> MicroLabPoolDetail {
        let (completed, running, failed, queued) = self.counts();
        MicroLabPoolDetail {
            pool_id: self.pool_id.clone(),
            name: self.name.clone(),
            status: self.status,
            project_id: self.project_id,
            partition: self.partition,
            requested_device: self.requested_device,
            failure_policy: self.failure_policy,
            max_workers: self.max_workers,
            num_cpus: self.num_cpus,
            memory_gb: self.memory_gb,
            time_limit: self.time_limit.clone(),
            total_tasks: self.shards.len(),
            completed_tasks: completed,
            running_tasks: running,
            failed_tasks: failed,
            queued_tasks: queued,
            output_directory: self.output_directory.to_string_lossy().into_owned(),
            workers: self.workers.clone(),
            shards: self.shards.clone(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            ended_at_ms: self.ended_at_ms,
        }
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        let mut completed = 0;
        let mut running = 0;
        let mut failed = 0;
        let mut queued = 0;
        for shard in &self.shards {
            match shard.status {
                ShardStatus::Completed => completed += 1,
                ShardStatus::Running => running += 1,
                ShardStatus::Failed => failed += 1,
                ShardStatus::Queued => queued += 1,
                ShardStatus::Cancelled => {}
            }
        }
        (completed, running, failed, queued)
    }

    fn touch(&mut self) {
        self.updated_at_ms = unix_time_ms();
    }

    fn recompute_status(&mut self) {
        if self.status.is_terminal() {
            return;
        }
        if self.cancel_requested {
            self.status = PoolStatus::Cancelled;
            self.ended_at_ms.get_or_insert_with(unix_time_ms);
            self.touch();
            return;
        }
        let all_terminal = self.shards.iter().all(|s| s.status.is_terminal());
        if all_terminal {
            let any_failed = self.shards.iter().any(|s| s.status == ShardStatus::Failed);
            self.status = if any_failed {
                PoolStatus::Failed
            } else {
                PoolStatus::Completed
            };
            self.ended_at_ms.get_or_insert_with(unix_time_ms);
            self.touch();
            return;
        }
        if self.pause_requested {
            self.status = PoolStatus::Paused;
        } else if self
            .workers
            .iter()
            .any(|w| matches!(w.status.as_str(), "ready" | "running"))
        {
            self.status = PoolStatus::Running;
        } else {
            self.status = PoolStatus::Provisioning;
        }
        self.touch();
    }
}

struct PoolEntry {
    driver: Arc<dyn PoolControlDriver>,
    fmr_map: Option<Arc<super::study_dag_orchestrator::fmr_map::FmrMap>>,
    inner: Mutex<PoolInner>,
    shared_files: Arc<Vec<ResolvedStagedFile>>,
    shard_specs: Arc<Vec<ResolvedShardSpec>>,
    on_shard_completed: Option<ShardCompletionHook>,
    notify: Notify,
}

pub struct PoolManager {
    sessions: Option<Arc<MicroLabSessions>>,
    driver: Arc<dyn PoolControlDriver>,
    fs_policy: PoolFsPolicy,
    timings: PoolTimingConfig,
    pools: Mutex<HashMap<String, Arc<PoolEntry>>>,
}

impl PoolManager {
    pub(super) fn new(sessions: Arc<MicroLabSessions>) -> Self {
        Self {
            sessions: Some(sessions),
            driver: Arc::new(ReqwestPoolControlDriver::new()),
            fs_policy: PoolFsPolicy::from_env(),
            timings: PoolTimingConfig::default(),
            pools: Mutex::default(),
        }
    }

    pub fn with_driver_and_policy(
        driver: Arc<dyn PoolControlDriver>,
        fs_policy: PoolFsPolicy,
        timings: PoolTimingConfig,
    ) -> Self {
        Self {
            sessions: None,
            driver,
            fs_policy,
            timings,
            pools: Mutex::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_test_dependencies(
        sessions: Arc<MicroLabSessions>,
        driver: Arc<dyn PoolControlDriver>,
        fs_policy: PoolFsPolicy,
        timings: PoolTimingConfig,
    ) -> Self {
        Self {
            sessions: Some(sessions),
            driver,
            fs_policy,
            timings,
            pools: Mutex::default(),
        }
    }

    pub fn fs_policy(&self) -> &PoolFsPolicy {
        &self.fs_policy
    }

    fn invalidate_owner_history(&self, owner_id: i64) {
        if let Some(sessions) = &self.sessions {
            sessions.invalidate_history_cache(owner_id);
        }
    }

    fn ensure_local_mode(&self) -> Result<(), ApiError> {
        let Some(sessions) = &self.sessions else {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "microlab_pool_unavailable",
                "Autonomous MicroLab pools are available only on local Fullmag deployments.",
            ));
        };
        if !sessions.vault.is_local_mode()
            || ServerDeploymentMode::from_env() != Ok(ServerDeploymentMode::Local)
        {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "microlab_pool_unavailable",
                "Autonomous MicroLab pools are available only on local Fullmag deployments.",
            ));
        }
        Ok(())
    }

    pub(super) async fn authenticate_request(
        &self,
        headers: &HeaderMap,
    ) -> Result<(String, i64, String, String), ApiError> {
        self.authenticate(headers).await
    }

    async fn authenticate(
        &self,
        headers: &HeaderMap,
    ) -> Result<(String, i64, String, String), ApiError> {
        self.ensure_local_mode()?;
        let sessions = self.sessions.as_ref().ok_or_else(registry_unavailable)?;
        let handle = session_handle(headers)?;
        let (session, user) = sessions.revalidate_session(&handle).await?;
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, &handle, &session)?;
        Ok((
            handle,
            user.id,
            user.username,
            session.access_token.clone(),
        ))
    }

    async fn list_pools(&self, headers: &HeaderMap) -> Result<ListPoolsResponse, ApiError> {
        let (_, user_id, _, _) = self.authenticate(headers).await?;
        let entries: Vec<Arc<PoolEntry>> = self
            .pools
            .lock()
            .map_err(|_| pool_registry_error())?
            .values()
            .cloned()
            .collect();
        let mut summaries = Vec::new();
        for entry in entries {
            if let Ok(guard) = entry.inner.lock() {
                if guard.owner_id == user_id {
                    summaries.push(guard.summary());
                }
            }
        }
        summaries.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.pool_id.cmp(&a.pool_id))
        });
        Ok(ListPoolsResponse { pools: summaries })
    }

    // A missing entry was retired through prune_finished_pools, the only removal path.
    // A poisoned registry or an owner mismatch must never authorize retirement.
    pub(super) fn can_prune_sweep_pool(&self, pool_id: &str, owner_id: i64) -> bool {
        let Ok(map) = self.pools.lock() else { return false; };
        let Some(entry) = map.get(pool_id) else { return true; };
        let Ok(guard) = entry.inner.lock() else { return false; };
        guard.owner_id == owner_id && pool_entry_prunable(entry, &guard)
    }

    pub fn get_pool_direct(
        &self,
        pool_id: &str,
        owner_id: i64,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        let entry = self.lookup_owned_pool(pool_id, owner_id)?;
        let guard = entry.inner.lock().map_err(|_| pool_registry_error())?;
        Ok(guard.detail())
    }

    async fn get_pool(
        &self,
        headers: &HeaderMap,
        pool_id: &str,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        let (_, user_id, _, _) = self.authenticate(headers).await?;
        self.get_pool_direct(pool_id, user_id)
    }

    async fn control_pool(
        &self,
        headers: &HeaderMap,
        pool_id: &str,
        action: PoolControlAction,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        let (_, user_id, _, access_token) = self.authenticate(headers).await?;
        self.control_pool_direct(user_id, access_token, pool_id, action).await
    }

    pub(super) async fn control_pool_direct(
        &self,
        user_id: i64,
        access_token: String,
        pool_id: &str,
        action: PoolControlAction,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        let entry = self.lookup_owned_pool(pool_id, user_id)?;
        let mut tasks_to_cancel = Vec::new();
        let mut cancelled_shards = Vec::new();
        let detail = {
            let mut guard = entry.inner.lock().map_err(|_| pool_registry_error())?;
            guard.access_token = access_token.clone();
            match action {
                PoolControlAction::Pause => {
                    if !guard.status.is_terminal() {
                        guard.pause_requested = true;
                        guard.recompute_status();
                    }
                }
                PoolControlAction::Resume => {
                    if !guard.status.is_terminal() {
                        guard.pause_requested = false;
                        guard.recompute_status();
                    }
                }
                PoolControlAction::Cancel => {
                    if guard.status.is_terminal() {
                        for worker in guard.workers.iter_mut().filter(|w|w.status=="release_unconfirmed") {
                            if let Some(tid) = worker.task_id {
                                tasks_to_cancel.push(tid);
                                worker.status = "cancelling".into();
                            }
                        }
                    } else {
                        guard.cancel_requested = true;
                        guard.pause_requested = false;
                        guard.stop_claiming = true;
                        for shard in &mut guard.shards {
                            if shard.status == ShardStatus::Queued {
                                shard.status = ShardStatus::Cancelled;
                                cancelled_shards.push(shard.clone());
                            }
                        }
                        for worker in &mut guard.workers {
                            mark_worker_cancelling(worker, entry.driver.is_local(), &mut tasks_to_cancel);
                        }
                        guard.recompute_status();
                    }
                }
            }
            guard.detail()
        };
        if !cancelled_shards.is_empty() {
            notify_shard_hook(&entry, pool_id, &cancelled_shards);
        }
        entry.notify.notify_waiters();

        if !tasks_to_cancel.is_empty() {
            let driver = entry.driver.clone();
            let sessions = self.sessions.clone();
            let entry_clone = entry.clone();
            tokio::spawn(async move {
                for tid in tasks_to_cancel {
                    let result = driver.cancel_worker(&access_token, user_id, tid).await;
                    if let Ok(mut guard) = entry_clone.inner.lock() {
                        if let Some(worker) = guard.workers.iter_mut().find(|w| w.task_id == Some(tid)
                            && matches!(w.status.as_str(), "cancelling" | "release_unconfirmed")) {
                            match result {
                                Ok(()) => {
                                    worker.status = "cancelled".into();
                                    worker.last_error = None;
                                }
                                Err(error) => {
                                    worker.status = "release_unconfirmed".into();
                                    worker.last_error = workspace::redact_and_truncate(Some(error),256);
                                }
                            }
                            guard.touch();
                        }
                    }
                    sync_fmr_release_receipts(&entry_clone);
                }
                if let Some(sessions) = sessions {
                    sessions.invalidate_history_cache(user_id);
                }
            });
        }

        Ok(detail)
    }

    async fn create_pool(
        self: &Arc<Self>,
        headers: &HeaderMap,
        req: CreatePoolRequest,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        let (_, user_id, username, access_token) = self.authenticate(headers).await?;
        self.create_pool_direct(user_id, username, access_token, req, None)
            .await
    }

    pub async fn create_pool_direct(
        self: &Arc<Self>,
        user_id: i64,
        username: String,
        access_token: String,
        req: CreatePoolRequest,
        on_shard_completed: Option<ShardCompletionHook>,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        self.create_sweep_pool_direct(user_id, username, access_token, req, on_shard_completed, None).await
    }

    pub async fn create_sweep_pool_direct(
        self: &Arc<Self>,
        user_id: i64,
        username: String,
        access_token: String,
        req: CreatePoolRequest,
        on_shard_completed: Option<ShardCompletionHook>,
        fmr_map: Option<Arc<super::study_dag_orchestrator::fmr_map::FmrMap>>,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        self.create_pool_with_driver(user_id, username, access_token, req, on_shard_completed, self.driver.clone(), fmr_map).await
    }

    pub async fn create_pool_with_driver(
        self: &Arc<Self>,
        user_id: i64,
        username: String,
        access_token: String,
        req: CreatePoolRequest,
        on_shard_completed: Option<ShardCompletionHook>,
        driver: Arc<dyn PoolControlDriver>,
        fmr_map: Option<Arc<super::study_dag_orchestrator::fmr_map::FmrMap>>,
    ) -> Result<MicroLabPoolDetail, ApiError> {
        // 1. Validate GPU partition rule (never silently fall back to CPU!).
        if !driver.is_local() && req.requested_device == RequestedDevice::Gpu && req.partition != Partition::Proxima {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "microlab_gpu_partition_required",
                "Requested GPU execution requires a GPU-enabled MicroLab partition ('proxima'); Fullmag never falls back silently to CPU.",
            ));
        }

        let name = req.name.trim().to_string();
        if name.is_empty() || name.len() > 128 {
            return Err(invalid_pool_request(
                "Pool name must contain 1 to 128 characters.",
            ));
        }
        if !driver.is_local() && req.project_id == 0 {
            return Err(invalid_pool_request("project_id must be positive."));
        }
        if !(1..=MAX_POOL_WORKERS).contains(&req.max_workers) {
            return Err(invalid_pool_request(
                "max_workers must be between 1 and 32.",
            ));
        }
        if !driver.is_local() && (!meets_pcss_resource_minimum(req.num_cpus, req.memory_gb)
            || req.num_cpus > 256
            || req.memory_gb > 2048)
        {
            return Err(invalid_pool_request(
                "New PCSS pools require 10..=256 CPUs and 24..=2048 GB of memory.",
            ));
        }
        if !driver.is_local() && !is_valid_slurm_time_limit(&req.time_limit) {
            return Err(invalid_pool_request(
                "time_limit must match HH:MM:SS or D-HH:MM:SS.",
            ));
        }
        if req.tasks.is_empty() || req.tasks.len() > MAX_POOL_TASKS {
            return Err(invalid_pool_request(
                "Pool tasks must contain between 1 and 1000 shards.",
            ));
        }

        let shared_files = resolve_staged_files(&req.shared_files, &self.fs_policy)?;
        let shared_rel_paths: HashSet<String> = shared_files
            .iter()
            .map(|f| f.remote_rel_path.clone())
            .collect();

        // Pass 1: validate shard IDs, labels, scripts, and staged files.
        let mut shard_index_by_id: HashMap<String, usize> =
            HashMap::with_capacity(req.tasks.len());
        let mut raw_deps: Vec<(Vec<String>, Vec<ShardArtifactCarrySpec>)> =
            Vec::with_capacity(req.tasks.len());
        let mut shard_specs = Vec::with_capacity(req.tasks.len());
        let mut initial_shards = Vec::with_capacity(req.tasks.len());

        for (idx, task) in req.tasks.into_iter().enumerate() {
            let shard_id = validate_shard_id(&task.shard_id)?;
            if shard_index_by_id.insert(shard_id.clone(), idx).is_some() {
                return Err(invalid_pool_request("Duplicate shard_id in pool tasks."));
            }
            let label = task.label.trim().to_string();
            if label.is_empty() || label.len() > 256 {
                return Err(invalid_pool_request(
                    "Each task label must contain 1 to 256 characters.",
                ));
            }
            if task.script_source.trim().is_empty() || task.script_source.len() > MAX_SCRIPT_BYTES {
                return Err(invalid_pool_request(
                    "Each task script_source must be non-empty and at most 1 MiB.",
                ));
            }
            let fmr_parameters = task.parameters.as_ref()
                .filter(|p| p.get("fmr_map").and_then(serde_json::Value::as_bool) == Some(true))
                .cloned();
            let mut input_files = resolve_staged_files(&task.input_files, &self.fs_policy)?;
            if let Some(params) = task.parameters {
                let bytes = serde_json::to_vec_pretty(&params).map_err(|_| {
                    invalid_pool_request("Task parameters could not be serialized.")
                })?;
                let sha256 = sha256_hex(&bytes);
                input_files.push(ResolvedStagedFile {
                    remote_rel_path: "fullmag_shard_parameters.json".to_string(),
                    target_dir: String::new(),
                    file_name: "fullmag_shard_parameters.json".to_string(),
                    bytes: Arc::new(bytes),
                    sha256,
                });
            }
            let script_sha256 = sha256_hex(task.script_source.as_bytes());
            let backend_hint = infer_script_backend(&task.script_source);
            initial_shards.push(PoolShardStatus {
                shard_id: shard_id.clone(),
                label: label.clone(),
                status: ShardStatus::Queued,
                worker_task_id: None,
                attempts: 0,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                resolved_execution: None,
                output_files: Vec::new(),
                error_summary: None,
                error_details: None,
            });
            raw_deps.push((task.depends_on_shards, task.carry_artifacts_from));
            shard_specs.push(ResolvedShardSpec {
                shard_id,
                label,
                script_source: task.script_source,
                script_sha256,
                backend_hint,
                input_files,
                fmr_parameters,
                depends_on_indices: Vec::new(),
                carry_artifacts_from: Vec::new(),
            });
        }

        // Pass 2: fail-closed DAG dependency & carry-artifact validation + cycle detection.
        for (idx, (deps, carries)) in raw_deps.into_iter().enumerate() {
            let shard_id = shard_specs[idx].shard_id.clone();
            let mut dep_indices = Vec::new();
            let mut dep_seen = HashSet::new();
            for dep_raw in deps {
                let dep_id = dep_raw.trim();
                let Some(&dep_idx) = shard_index_by_id.get(dep_id) else {
                    return Err(pool_dag_invalid(format!(
                        "Shard '{shard_id}' depends on unknown upstream shard '{dep_id}'."
                    )));
                };
                if dep_idx == idx {
                    return Err(pool_dag_invalid(format!(
                        "Shard '{shard_id}' cannot depend on itself."
                    )));
                }
                if dep_seen.insert(dep_idx) {
                    dep_indices.push(dep_idx);
                }
            }

            let mut existing_targets: HashSet<String> = shared_rel_paths.clone();
            for input in &shard_specs[idx].input_files {
                existing_targets.insert(input.remote_rel_path.clone());
            }
            let mut resolved_carries = Vec::with_capacity(carries.len());
            for carry in carries {
                let src_id = carry.source_shard_id.trim();
                let Some(&src_idx) = shard_index_by_id.get(src_id) else {
                    return Err(pool_dag_invalid(format!(
                        "Shard '{shard_id}' carry_artifacts_from references unknown upstream shard '{src_id}'."
                    )));
                };
                if src_idx == idx {
                    return Err(pool_dag_invalid(format!(
                        "Shard '{shard_id}' cannot carry artifacts from itself."
                    )));
                }
                let src_rel = carry.source_relative_path.trim();
                output_path_parts(src_rel).map_err(|_| {
                    pool_dag_invalid(format!(
                        "Shard '{shard_id}' carry_artifacts_from has unsafe source_relative_path '{src_rel}'."
                    ))
                })?;
                let (target_dir, target_file_name) =
                    validate_remote_rel_path(&carry.target_remote_name).map_err(|_| {
                        pool_dag_invalid(format!(
                            "Shard '{shard_id}' carry_artifacts_from has unsafe target_remote_name '{}'.",
                            carry.target_remote_name
                        ))
                    })?;
                let target_remote_rel_path = if target_dir.is_empty() {
                    target_file_name.clone()
                } else {
                    format!("{target_dir}/{target_file_name}")
                };
                if target_remote_rel_path == "shard.py"
                    || !existing_targets.insert(target_remote_rel_path.clone())
                {
                    return Err(pool_dag_invalid(format!(
                        "Shard '{shard_id}' carry_artifacts_from target '{target_remote_rel_path}' collides with an existing input or reserved file."
                    )));
                }
                if dep_seen.insert(src_idx) {
                    dep_indices.push(src_idx);
                }
                resolved_carries.push(ResolvedCarrySpec {
                    source_shard_idx: src_idx,
                    source_shard_id: src_id.to_owned(),
                    source_relative_path: src_rel.to_owned(),
                    target_remote_rel_path,
                    target_dir,
                    target_file_name,
                    required: carry.required,
                });
            }

            shard_specs[idx].depends_on_indices = dep_indices;
            shard_specs[idx].carry_artifacts_from = resolved_carries;
        }
        validate_pool_dag_acyclic(&shard_specs)?;

        let pool_id = Uuid::new_v4().to_string();
        // Take the journal write reservation before creating any result directories.
        // On any subsequent error, dropping it rolls the insert back.
        let admission = fmr_map
            .as_ref()
            .map(|map| map.begin_admission(user_id, &pool_id))
            .transpose()?
            .flatten();
        let output_directory = self
            .fs_policy
            .resolve_confined_output_dir(req.output_directory.as_deref(), &pool_id)?;
        if let Some(map) = &fmr_map {
            map.prepare(&output_directory).map_err(ApiError::bad_request)?;
        }

        let worker_count = req.max_workers.min(shard_specs.len());
        let workers: Vec<PoolWorkerStatus> = (0..worker_count)
            .map(|slot| PoolWorkerStatus {
                slot,
                task_id: None,
                status: "enqueueing".to_string(),
                current_shard_id: None,
                last_error: None,
            })
            .collect();

        let now_ms = unix_time_ms();
        let entry = Arc::new(PoolEntry {
            driver,
            fmr_map,
            inner: Mutex::new(PoolInner {
                pool_id: pool_id.clone(),
                owner_id: user_id,
                username,
                access_token,
                renewal_handle: None,
                name,
                status: PoolStatus::Provisioning,
                project_id: req.project_id,
                partition: req.partition,
                requested_device: req.requested_device,
                failure_policy: req.failure_policy,
                max_workers: worker_count,
                num_cpus: req.num_cpus,
                memory_gb: req.memory_gb,
                time_limit: req.time_limit,
                output_directory,
                workers,
                shards: initial_shards,
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
                ended_at_ms: None,
                pause_requested: false,
                cancel_requested: false,
                stop_claiming: false,
                publication_complete: false,
                checkpoint_receipts_reconcilable: false,
                release_receipts_synced: false,
            }),
            shared_files: Arc::new(shared_files),
            shard_specs: Arc::new(shard_specs),
            on_shard_completed,
            notify: Notify::new(),
        });

        {
            let mut map = self.pools.lock().map_err(|_| pool_registry_error())?;
            if map.len() >= MAX_POOLS_IN_REGISTRY {
                prune_finished_pools(&mut map);
            }
            if map.len() >= MAX_POOLS_IN_REGISTRY {
                return Err(ApiError::with_status_and_code(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "microlab_pool_capacity_reached",
                    "Too many MicroLab pools are currently retained in memory.",
                ));
            }
            if let Some(admission) = admission {
                admission.commit()?;
            }
            map.insert(pool_id.clone(), entry.clone());
        }

        let detail = entry
            .inner
            .lock()
            .map_err(|_| pool_registry_error())?
            .detail();

        let manager = Arc::clone(self);
        tokio::spawn(async move {
            manager.run_pool_orchestrator(entry).await;
        });

        Ok(detail)
    }

    fn lookup_owned_pool(&self, pool_id: &str, user_id: i64) -> Result<Arc<PoolEntry>, ApiError> {
        let map = self.pools.lock().map_err(|_| pool_registry_error())?;
        let entry = map.get(pool_id).cloned().ok_or_else(pool_not_found_error)?;
        let owner_matches = entry
            .inner
            .lock()
            .map(|g| g.owner_id == user_id)
            .unwrap_or(false);
        if !owner_matches {
            return Err(pool_not_found_error());
        }
        Ok(entry)
    }

    // Bind only the authenticated owner of this remote map. Never put a
    // session handle in the durable sweep journal or in worker metadata.
    pub(super) fn observe_sweep_session(&self, id: &str, owner: i64, headers: &HeaderMap) {
        let Ok(entry) = self.lookup_owned_pool(id, owner) else { return };
        if entry.fmr_map.is_none() || entry.driver.is_local() { return; }
        let Some((handle, token)) = self.sweep_session(owner, headers) else { return };
        let Ok(mut pool) = entry.inner.lock() else { return };
        if !pool.status.is_terminal() || pool.workers.iter().any(|w| w.status == "release_unconfirmed") {
            pool.access_token = token;
            pool.renewal_handle = Some(handle);
        }
    }

    fn sweep_session(&self, owner: i64, headers: &HeaderMap) -> Option<(String, String)> {
        let handle = session_handle(headers).ok()?;
        let session = self.sessions.as_ref()?.registry.lock().ok()?.session(&handle).ok()?;
        (session.user_id == owner).then(|| (handle, session.access_token.clone()))
    }

    async fn renew_sweep_session(&self, entry: &PoolEntry) {
        let Some(sessions) = &self.sessions else { return };
        let Some((handle, previous)) = entry.inner.lock().ok().and_then(|pool| {
            pool.renewal_handle.clone().map(|h| (h, pool.access_token.clone()))
        }) else { return };
        let Ok(token) = sessions.ensure_fresh_access_token(&handle, &previous).await else { return };
        let Ok(mut pool) = entry.inner.lock() else { return };
        // A newer authenticated request or manual cancellation wins the race.
        if pool.renewal_handle.as_ref() == Some(&handle) && pool.access_token == previous {
            pool.access_token = token;
        }
    }

    async fn run_pool_orchestrator(self: Arc<Self>, entry: Arc<PoolEntry>) {
        let worker_count = match entry.inner.lock() {
            Ok(guard) => guard.workers.len(),
            Err(_) => return,
        };

        let mut handles = Vec::with_capacity(worker_count);
        for slot in 0..worker_count {
            let manager = Arc::clone(&self);
            let entry_clone = Arc::clone(&entry);
            handles.push(tokio::spawn(async move {
                manager.run_worker_slot(entry_clone, slot).await;
            }));
        }

        let workers = async {
            for handle in handles {
                let _ = handle.await;
            }
        };
        tokio::pin!(workers);
        loop {
            tokio::select! {
                _ = &mut workers => break,
                _ = tokio::time::sleep(Duration::from_secs(180)),
                    if entry.fmr_map.is_some() && !entry.driver.is_local() => {
                        self.renew_sweep_session(&entry).await;
                    }
            }
        }

        // Finalize any remaining queued shards if all worker slots failed to provision.
        let mut owner_to_invalidate = None;
        let mut pool_id_for_hook = String::new();
        let mut finalized_shards = Vec::new();
        if let Ok(mut guard) = entry.inner.lock() {
            owner_to_invalidate = Some(guard.owner_id);
            pool_id_for_hook = guard.pool_id.clone();
            if !guard.status.is_terminal() {
                if guard.cancel_requested {
                    for shard in &mut guard.shards {
                        if !shard.status.is_terminal() {
                            shard.status = ShardStatus::Cancelled;
                            finalized_shards.push(shard.clone());
                        }
                    }
                    guard.status = PoolStatus::Cancelled;
                } else {
                    let last_worker_err = guard
                        .workers
                        .iter()
                        .find_map(|w| w.last_error.clone())
                        .unwrap_or_else(|| "No MicroLab workers remained available.".to_string());
                    for shard in &mut guard.shards {
                        if shard.status == ShardStatus::Queued {
                            let now = unix_time_ms();
                            shard.status = ShardStatus::Failed;
                            shard.ended_at_ms = Some(now);
                            shard.elapsed_ms = Some(0);
                            shard.error_summary = Some(last_worker_err.clone());
                            finalized_shards.push(shard.clone());
                        }
                    }
                    let any_failed = guard.shards.iter().any(|s| s.status == ShardStatus::Failed);
                    guard.status = if any_failed {
                        PoolStatus::Failed
                    } else {
                        PoolStatus::Completed
                    };
                }
                guard.ended_at_ms.get_or_insert_with(unix_time_ms);
                guard.touch();
            }
        }
        if !finalized_shards.is_empty() {
            notify_shard_hook(&entry, &pool_id_for_hook, &finalized_shards);
        }
        if let Some(uid) = owner_to_invalidate {
            self.invalidate_owner_history(uid);
        }
        let mut checkpoint_published = entry.fmr_map.is_none();
        if let Some(fmr) = &entry.fmr_map {
            let detail = entry.inner.lock().ok().map(|guard| guard.detail());
            if let Some(detail) = detail {
                if fmr.finish(&detail).is_err() {
                    tracing::error!(pool_id = %pool_id_for_hook, "FMR checkpoint failed. Reconcile this pool before resubmission.");
                } else {
                    checkpoint_published = true;
                    if let Ok(mut guard) = entry.inner.lock() {
                        guard.checkpoint_receipts_reconcilable = checkpoint_can_reconcile(&detail);
                    }
                    // A concurrent cancellation may have confirmed release while
                    // the terminal checkpoint was being written.
                    sync_fmr_release_receipts(&entry);
                }
            }
        }
        entry.driver.finish_pool(&pool_id_for_hook).await;
        if checkpoint_published {
            if let Ok(mut guard) = entry.inner.lock() {
                guard.publication_complete = true;
            }
        }
        if entry.fmr_map.is_some() && !entry.driver.is_local() {
            self.reconcile_fmr_releases(&entry).await;
        }
    }

    // The scheduler can take a full five-minute cycle to publish accounting.
    // Poll once per pool after publication, without issuing another cancellation.
    async fn reconcile_fmr_releases(&self, entry: &PoolEntry) {
        for delay in [5, 10, 15, 30, 45, 60, 60, 60, 60, 60] {
            let pending = || entry.inner.lock().ok().and_then(|guard| {
                guard.workers.iter().any(|w| w.status == "release_unconfirmed")
                    .then(|| (guard.owner_id, guard.access_token.clone()))
            });
            if pending().is_none() { return; }
            tokio::time::sleep(Duration::from_secs(delay)).await;
            let Some((owner, token)) = pending() else { return };
            let Some(rows) = entry.driver.release_catalog(&token).await else { continue };
            let mut changed = false;
            if let Ok(mut guard) = entry.inner.lock() {
                let project = guard.project_id;
                for worker in &mut guard.workers {
                    changed |= apply_release_receipt(worker, project, &rows);
                }
                if changed { guard.touch(); }
            }
            if changed {
                sync_fmr_release_receipts(entry);
                self.invalidate_owner_history(owner);
            }
        }
    }

    async fn run_worker_slot(&self, entry: Arc<PoolEntry>, slot: usize) {
        let (
            pool_id,
            owner_id,
            username,
            access_token,
            project_id,
            worker_name,
            partition,
            num_cpus,
            memory_gb,
            time_limit,
            requested_device,
            output_dir,
        ) = {
            let Ok(mut guard) = entry.inner.lock() else {
                return;
            };
            if guard.cancel_requested || guard.stop_claiming {
                // No enqueue was attempted for this slot. A concurrent cancellation
                // can otherwise leave the slot in "cancelling" forever.
                if let Some(worker) = guard.workers.get_mut(slot) {
                    worker.status = "cancelled".into();
                }
                return;
            }
            (
                guard.pool_id.clone(),
                guard.owner_id,
                guard.username.clone(),
                guard.access_token.clone(),
                guard.project_id,
                format!(
                    "{}-w{}",
                    sanitize_worker_label(&guard.name),
                    slot.saturating_add(1)
                ),
                guard.partition,
                guard.num_cpus,
                guard.memory_gb,
                guard.time_limit.clone(),
                guard.requested_device,
                guard.output_directory.clone(),
            )
        };

        let request_id = Uuid::new_v4();
        let task_id = match entry
            .driver
            .enqueue_worker(
                &access_token,
                Some(project_id),
                &worker_name,
                partition,
                num_cpus,
                memory_gb,
                &time_limit,
                request_id,
            )
            .await
        {
            Ok(id) => id,
            Err(err) => {
                if let Ok(mut guard) = entry.inner.lock() {
                    if let Some(w) = guard.workers.get_mut(slot) {
                        if err.unresolved.is_some() {
                            w.status = "submission_unconfirmed".into();
                            w.last_error = Some(format!(
                                "Submission {request_id} is unconfirmed. Reconcile the original reservation before retrying."
                            ));
                        } else {
                            w.status = "failed".to_string();
                            w.last_error = workspace::redact_and_truncate(Some(err.message), 256);
                        }
                    }
                    guard.touch();
                }
                return;
            }
        };

        self.invalidate_owner_history(owner_id);
        let should_cancel_immediately = {
            let Ok(mut guard) = entry.inner.lock() else {
                return;
            };
            if let Some(w) = guard.workers.get_mut(slot) {
                w.task_id = Some(task_id);
                w.status = "waiting_slurm".to_string();
            }
            guard.touch();
            guard.cancel_requested || guard.stop_claiming || !has_queued_shards(&guard)
        };

        if should_cancel_immediately {
            self.finish_allocation(&entry, slot, &access_token, owner_id, task_id, "released", None).await;
            return;
        }

        // Wait for Slurm allocation + workload tunnel readiness (`connect -> ready: true`).
        let mut active_grant: Option<WorkerGrant> = None;
        let mut failures = 0;
        let mut failure = "Timed out waiting for Slurm worker tunnel readiness.".to_string();
        for _ in 0..self.timings.max_connect_polls {
            if self.should_abort_provisioning(&entry) {
                self.finish_allocation(&entry, slot, &access_token, owner_id, task_id, "released", None).await;
                return;
            }
            match entry
                .driver
                .connect_worker(&access_token, &username, task_id)
                .await
            {
                Ok(grant) if grant.ready => {
                    active_grant = Some(grant);
                    break;
                }
                Ok(_) => failures = 0,
                Err(err) => {
                    failures += 1;
                    if failures >= 3 {
                        failure = format!("Slurm worker tunnel unavailable: {err}");
                        break;
                    }
                    if let Ok(mut guard) = entry.inner.lock() {
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.last_error = workspace::redact_and_truncate(Some(err), 256);
                        }
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(self.timings.connect_poll_interval) => {}
                _ = entry.notify.notified() => {}
            }
        }

        let Some(mut grant) = active_grant else {
            self.finish_allocation(&entry,slot,&access_token,owner_id,task_id,"failed",Some(failure)).await;
            return;
        };

        if let Ok(mut guard) = entry.inner.lock() {
            if let Some(w) = guard.workers.get_mut(slot) {
                w.status = "ready".to_string();
                w.last_error = None;
            }
            guard.recompute_status();
        }

        // Active warm worker session retained across sequential shards on this worker so
        // `shared_files` (such as a pinned nominal mesh) are uploaded at most once per worker.
        let mut active_session: Option<ActiveWorkerSession> = None;

        // Dynamic DAG-aware work-stealing loop: immediately claim ready queued shards even while
        // other slots wait on Slurm, and wait cleanly when queued shards are blocked on running predecessors.
        loop {
            let mut cascade_notifications: Vec<PoolShardStatus> = Vec::new();
            let claimed_idx = loop {
                enum NextAction {
                    Claim(usize),
                    WaitPaused,
                    WaitBlocked,
                    Exit,
                }
                // Register Notify waiter BEFORE locking Mutex so no concurrent notify_waiters() can be missed.
                let notified = entry.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();

                let next = {
                    let Ok(mut guard) = entry.inner.lock() else {
                        break None;
                    };
                    cascade_notifications.extend(propagate_blocked_dependencies(
                        &mut guard,
                        &entry.shard_specs,
                    ));
                    if !cascade_notifications.is_empty() {
                        guard.recompute_status();
                    }

                    if guard.cancel_requested || guard.stop_claiming {
                        NextAction::Exit
                    } else if guard.pause_requested {
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.status = "paused".to_string();
                            w.current_shard_id = None;
                        }
                        guard.recompute_status();
                        NextAction::WaitPaused
                    } else if let Some(idx) = find_next_ready_shard(&guard, &entry.shard_specs) {
                        let started = unix_time_ms();
                        let shard_id = guard.shards[idx].shard_id.clone();
                        let shard = &mut guard.shards[idx];
                        shard.status = ShardStatus::Running;
                        shard.worker_task_id = Some(task_id);
                        shard.attempts = shard.attempts.saturating_add(1);
                        shard.started_at_ms = Some(started);
                        shard.ended_at_ms = None;
                        shard.elapsed_ms = None;
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.status = "running".to_string();
                            w.current_shard_id = Some(shard_id);
                        }
                        guard.recompute_status();
                        NextAction::Claim(idx)
                    } else if has_queued_shards(&guard) && has_running_shards(&guard) {
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.status = "ready".to_string();
                            w.current_shard_id = None;
                        }
                        guard.recompute_status();
                        NextAction::WaitBlocked
                    } else {
                        if has_queued_shards(&guard) {
                            let now = unix_time_ms();
                            for shard in &mut guard.shards {
                                if shard.status == ShardStatus::Queued {
                                    shard.status = ShardStatus::Failed;
                                    shard.ended_at_ms = Some(now);
                                    shard.elapsed_ms = Some(0);
                                    shard.error_summary = Some(
                                        "Shard dependencies could not be satisfied (no running upstream shard)."
                                            .to_string(),
                                    );
                                    cascade_notifications.push(shard.clone());
                                }
                            }
                            guard.recompute_status();
                        }
                        NextAction::Exit
                    }
                };
                if !cascade_notifications.is_empty() {
                    notify_shard_hook(&entry, &pool_id, &cascade_notifications);
                    cascade_notifications.clear();
                    entry.notify.notify_waiters();
                }
                match next {
                    NextAction::Claim(idx) => break Some(idx),
                    NextAction::WaitPaused | NextAction::WaitBlocked => {
                        notified.await;
                    }
                    NextAction::Exit => break None,
                }
            };

            let Some(shard_idx) = claimed_idx else {
                break;
            };

            let spec = &entry.shard_specs[shard_idx];
            let shard_out_dir = shard_output_dir(&output_dir, &spec.shard_id);
            // Never block the async control plane on handoff file I/O and hashing.
            let inputs = if spec.carry_artifacts_from.is_empty() {
                Ok(Vec::new())
            } else {
                let source = entry.clone();
                let directory = output_dir.clone();
                tokio::task::spawn_blocking(move || {
                    resolve_carried_artifacts(&source, &directory, &source.shard_specs[shard_idx])
                }).await.unwrap_or_else(|_| Err(ShardExecError::Transient(
                    "The carried input reader stopped before verification.".into(),
                )))
            };
            let outcome = match inputs {
                Ok(carried_files) => {
                    self.execute_shard_with_worker(
                        &entry,
                        &pool_id,
                        &access_token,
                        &username,
                        task_id,
                        &mut grant,
                        requested_device,
                        &entry.shared_files,
                        &mut active_session,
                        &carried_files,
                        spec,
                        &shard_out_dir,
                    )
                    .await
                }
                Err(err) => Err(err),
            };
            let outcome = if let (Ok(done), Some(map)) = (&outcome, &entry.fmr_map) {
                let map = map.clone();
                let output_dir = output_dir.clone();
                let shard_id = spec.shard_id.clone();
                let outputs = done.output_files.clone();
                match tokio::task::spawn_blocking(move || map.commit(&output_dir, &shard_id, &outputs)).await {
                    Ok(Ok(())) => outcome,
                    result => Err(ShardExecError::Deterministic {
                        summary: "FMR map publication failed.".into(),
                        details: format!("{result:?}"),
                    }),
                }
            } else {
                outcome
            };

            let mut worker_unusable = false;
            let mut completed_notifications: Vec<PoolShardStatus> = Vec::new();
            {
                let Ok(mut guard) = entry.inner.lock() else {
                    break;
                };
                let now = unix_time_ms();
                let started = guard.shards[shard_idx].started_at_ms.unwrap_or(now);
                let attempts = guard.shards[shard_idx].attempts;
                match outcome {
                    Ok(done) => {
                        let shard = &mut guard.shards[shard_idx];
                        shard.status = ShardStatus::Completed;
                        shard.ended_at_ms = Some(now);
                        shard.elapsed_ms = Some(now.saturating_sub(started));
                        shard.resolved_execution = Some(done.resolved_execution);
                        shard.output_files = done.output_files;
                        shard.error_summary = None;
                        shard.error_details = None;
                        completed_notifications.push(shard.clone());
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.status = "ready".to_string();
                            w.current_shard_id = None;
                            w.last_error = None;
                        }
                    }
                    Err(ShardExecError::Cancelled) => {
                        let shard = &mut guard.shards[shard_idx];
                        shard.status = ShardStatus::Cancelled;
                        shard.ended_at_ms = Some(now);
                        shard.elapsed_ms = Some(now.saturating_sub(started));
                        completed_notifications.push(shard.clone());
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.current_shard_id = None;
                        }
                    }
                    Err(ShardExecError::Transient(msg)) => {
                        let clean_msg =
                            workspace::redact_and_truncate(Some(msg), 512).unwrap_or_default();
                        if !guard.cancel_requested && attempts < MAX_SHARD_ATTEMPTS {
                            // Re-queue shard so a refreshed tunnel or healthy peer worker can steal it.
                            let shard = &mut guard.shards[shard_idx];
                            shard.status = ShardStatus::Queued;
                            shard.error_summary = Some(clean_msg.clone());
                            if let Some(w) = guard.workers.get_mut(slot) {
                                w.current_shard_id = None;
                                w.last_error = Some(clean_msg);
                            }
                            if !grant.ready {
                                worker_unusable = true;
                            }
                        } else {
                            let shard = &mut guard.shards[shard_idx];
                            shard.status = ShardStatus::Failed;
                            shard.ended_at_ms = Some(now);
                            shard.elapsed_ms = Some(now.saturating_sub(started));
                            shard.error_summary = Some(clean_msg.clone());
                            shard.error_details = Some(clean_msg.clone());
                            completed_notifications.push(shard.clone());
                            if guard.failure_policy == FailurePolicy::StopOnFirstError {
                                guard.stop_claiming = true;
                                for other in &mut guard.shards {
                                    if other.status == ShardStatus::Queued {
                                        other.status = ShardStatus::Cancelled;
                                        other.ended_at_ms = Some(now);
                                        other.elapsed_ms = Some(0);
                                        completed_notifications.push(other.clone());
                                    }
                                }
                            }
                            worker_unusable = true;
                        }
                    }
                    Err(ShardExecError::Deterministic { summary, details }) => {
                        let shard = &mut guard.shards[shard_idx];
                        shard.status = ShardStatus::Failed;
                        shard.ended_at_ms = Some(now);
                        shard.elapsed_ms = Some(now.saturating_sub(started));
                        shard.error_summary = workspace::redact_and_truncate(Some(summary), 512);
                        shard.error_details = workspace::redact_and_truncate(Some(details), 8192);
                        completed_notifications.push(shard.clone());
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.status = "ready".to_string();
                            w.current_shard_id = None;
                        }
                        if guard.failure_policy == FailurePolicy::StopOnFirstError {
                            guard.stop_claiming = true;
                            for other in &mut guard.shards {
                                if other.status == ShardStatus::Queued {
                                    other.status = ShardStatus::Cancelled;
                                    other.ended_at_ms = Some(now);
                                    other.elapsed_ms = Some(0);
                                    completed_notifications.push(other.clone());
                                }
                            }
                        }
                    }
                    Err(ShardExecError::ExecutionLaneViolation { summary, details }) => {
                        let clean_summary = workspace::redact_and_truncate(Some(summary), 512);
                        let shard = &mut guard.shards[shard_idx];
                        shard.status = ShardStatus::Failed;
                        shard.ended_at_ms = Some(now);
                        shard.elapsed_ms = Some(now.saturating_sub(started));
                        shard.error_summary = clean_summary.clone();
                        shard.error_details = workspace::redact_and_truncate(Some(details), 8192);
                        completed_notifications.push(shard.clone());
                        if let Some(w) = guard.workers.get_mut(slot) {
                            w.status = "failed".to_string();
                            w.current_shard_id = None;
                            w.last_error = clean_summary;
                        }
                        if guard.failure_policy == FailurePolicy::StopOnFirstError {
                            guard.stop_claiming = true;
                            for other in &mut guard.shards {
                                if other.status == ShardStatus::Queued {
                                    other.status = ShardStatus::Cancelled;
                                    other.ended_at_ms = Some(now);
                                    other.elapsed_ms = Some(0);
                                    completed_notifications.push(other.clone());
                                }
                            }
                        }
                        // Retire this misconfigured worker slot so it cannot claim further shards.
                        worker_unusable = true;
                    }
                }
                completed_notifications.extend(propagate_blocked_dependencies(
                    &mut guard,
                    &entry.shard_specs,
                ));
                guard.recompute_status();
            }
            if !completed_notifications.is_empty() {
                notify_shard_hook(&entry, &pool_id, &completed_notifications);
            }
            entry.notify.notify_waiters();

            if worker_unusable {
                break;
            }
        }

        let final_worker_state = if entry
            .inner
            .lock()
            .map(|g| g.cancel_requested)
            .unwrap_or(false)
        {
            "cancelled"
        } else {
            "released"
        };
        self.finish_allocation(&entry, slot, &access_token, owner_id, task_id, final_worker_state, None).await;
    }

    async fn finish_allocation(
        &self, entry:&PoolEntry, slot:usize, token:&str, owner:i64, task:u64, status:&str, error:Option<String>,
    ) {
        let current = entry.inner.lock().ok().map(|pool| pool.access_token.clone());
        let released = entry.driver.cancel_worker(current.as_deref().unwrap_or(token),owner,task).await;
        self.invalidate_owner_history(owner);
        match released {
            Ok(()) => self.mark_worker_finished(
                entry, slot, if status == "failed" { "released" } else { status }, error,
            ),
            Err(reason) => {
                let message = format!("Task #{task} release unconfirmed: {reason}. {}",error.unwrap_or_default());
                self.mark_worker_finished(entry,slot,"release_unconfirmed",Some(message));
            }
        }
    }

    fn should_abort_provisioning(&self, entry: &PoolEntry) -> bool {
        let Ok(guard) = entry.inner.lock() else {
            return true;
        };
        guard.cancel_requested || guard.stop_claiming || !has_queued_shards(&guard)
    }

    fn mark_worker_finished(
        &self,
        entry: &PoolEntry,
        slot: usize,
        status: &str,
        error: Option<String>,
    ) {
        if let Ok(mut guard) = entry.inner.lock() {
            if let Some(w) = guard.workers.get_mut(slot) {
                if status == "release_unconfirmed" && matches!(w.status.as_str(), "released" | "cancelled") {
                    return;
                }
                w.status = status.to_string();
                w.current_shard_id = None;
                if let Some(err) = error {
                    w.last_error = workspace::redact_and_truncate(Some(err), 256);
                }
            }
            guard.recompute_status();
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_shard_with_worker(
        &self,
        entry: &PoolEntry,
        pool_id: &str,
        access_token: &str,
        username: &str,
        task_id: u64,
        grant: &mut WorkerGrant,
        requested_device: RequestedDevice,
        shared_files: &[ResolvedStagedFile],
        active_session: &mut Option<ActiveWorkerSession>,
        carried_files: &[ResolvedStagedFile],
        spec: &ResolvedShardSpec,
        shard_out_dir: &Path,
    ) -> Result<ShardExecutionOutcome, ShardExecError> {
        let mut local_session = None;
        let mut res = self
            .execute_shard_once(
                entry,
                pool_id,
                grant,
                requested_device,
                shared_files,
                active_session,
                carried_files,
                spec,
                shard_out_dir,
                &mut local_session,
            )
            .await;
        if let Some((session_id, scope)) = local_session {
            *active_session = None;
            if let Some(client) = entry.driver.worker_http_client().ok() {
                let mut req = client.delete(format!("{}/v2/sessions/{session_id}", grant.base_url.trim_end_matches('/')))
                    .bearer_auth(&grant.token);
                if let Some(scope) = scope { req = req.header(SESSION_SCOPE_HEADER, scope); }
                let cleanup = super::local_pool::dispatch_worker_request(req).await;
                if !matches!(cleanup, Ok(ref response) if response.status().is_success()) {
                    res = Err(ShardExecError::Deterministic {
                        summary: "Local worker session cleanup failed.".into(),
                        details: format!("Session {session_id} could not be released."),
                    });
                }
            }
        }
        if res.is_err() {
            // Drop cached warm session on any failure so the next shard recreates a clean session.
            *active_session = None;
        }
        if let Err(ShardExecError::Transient(_)) = &res {
            // A long-running pool may have renewed its login since allocation.
            let current = entry.inner.lock().ok().map(|pool| pool.access_token.clone());
            let access_token = current.as_deref().unwrap_or(access_token);
            // Refresh tunnel token via `connect` before returning so next retry has a fresh grant.
            match entry
                .driver
                .connect_worker(access_token, username, task_id)
                .await
            {
                Ok(refreshed) if refreshed.ready => {
                    *grant = refreshed;
                }
                _ => {
                    grant.ready = false;
                }
            }
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_shard_once(
        &self,
        entry: &PoolEntry,
        pool_id: &str,
        grant: &WorkerGrant,
        requested_device: RequestedDevice,
        shared_files: &[ResolvedStagedFile],
        active_session: &mut Option<ActiveWorkerSession>,
        carried_files: &[ResolvedStagedFile],
        spec: &ResolvedShardSpec,
        shard_out_dir: &Path,
        local_session: &mut Option<(String, Option<String>)>,
    ) -> Result<ShardExecutionOutcome, ShardExecError> {
        if self.is_cancelled(entry) {
            return Err(ShardExecError::Cancelled);
        }
        let client = entry
            .driver
            .worker_http_client()
            .map_err(ShardExecError::Transient)?;
        let base_url = grant.base_url.trim_end_matches('/');
        let token = &grant.token;

        // 1. Reuse the warm worker session when `(backend_hint, requested_device)` matches and
        //    non-shared files from the previous shard can be cleaned cleanly; otherwise create a
        //    fresh worker scratch session (`POST /v2/sessions` with `replace_current: true`).
        let mut reused_session = active_session
            .take()
            .filter(|s| s.backend_hint == spec.backend_hint
                && s.requested_device == requested_device
                && (entry.driver.is_local() || spec.fmr_parameters.is_none()
                    || s.portable_fem_relax_handoff_ready));

        if let Some(ref mut sess) = reused_session {
            if cleanup_worker_session_files(
                client,
                base_url,
                token,
                &mut sess.session_scope,
                shared_files,
                &mut sess.uploaded_shared_files,
            )
            .await
            .is_err()
            {
                reused_session = None;
            }
        }

        let mut worker_sess = if let Some(sess) = reused_session {
            sess
        } else {
            let mut session_scope: Option<String> = None;
            let create_resp = send_worker_request(
                client
                    .post(format!("{base_url}/v2/sessions"))
                    .bearer_auth(token)
                    .header(header::ACCEPT, "application/json")
                    .json(&serde_json::json!({
                        "name": format!("{pool_id} :: {} ({})", spec.label, spec.shard_id),
                        "backend": spec.backend_hint,
                        "device": requested_device.as_str(),
                        "precision": "double",
                        "replace_current": !entry.driver.is_local(),
                        "create_new_slot": entry.driver.is_local(),
                    })),
                &mut session_scope,
            )
            .await?;
            let stage = if entry.driver.is_local() { "session create" } else { REMOTE_SESSION_CREATE };
            let create_doc: serde_json::Value = parse_worker_json(create_resp, stage).await?;
            let session_id = create_doc["session_id"].as_str().filter(|s| !s.is_empty())
                .ok_or_else(|| ShardExecError::Deterministic {
                    summary: "Worker did not publish its session identity.".into(),
                    details: "Session creation response lacks session_id.".into(),
                })?;
            if entry.driver.is_local() {
                *local_session = Some((session_id.to_owned(), session_scope.clone()));
            }
            // Current Fullmag returns execution resolution in the create response.
            // Its status endpoint supplies the canonical session scope and readiness.
            // Older workers may instead return effective_execution in /status.
            let create_status = &create_doc["status"];
            validate_remote_fmr_handoff_readiness(
                entry.driver.is_local(),
                spec.fmr_parameters.is_some(),
                create_status,
            )?;
            if !create_status["effective_execution"].is_null() && session_scope.is_none() {
                let id = crate::router_v2::middleware::session_scope::encode_uri_component(session_id);
                let req = client.get(format!("{base_url}/v2/sessions/{id}/status"))
                    .bearer_auth(token).header(header::ACCEPT, "application/json");
                let response = send_worker_request(req, &mut session_scope).await?;
                let status: serde_json::Value = parse_worker_json(response, "created session status").await?;
                session_scope = Some(worker_scope_from_status(&status, session_id)?);
            }

            // 2. Verify active session readiness & execution lane provenance (`GET /v2/sessions/current/status`).
            let mut effective_execution = serde_json::Value::Null;
            let mut status_fallback = serde_json::Value::Null;
            for _ in 0..20 {
                let mut req = client
                    .get(format!("{base_url}/v2/sessions/current/status"))
                    .bearer_auth(token)
                    .header(header::ACCEPT, "application/json");
                if let Some(ref scope) = session_scope {
                    req = req.header(SESSION_SCOPE_HEADER, scope);
                }
                let resp = send_worker_request(req, &mut session_scope).await?;
                if resp.status() == StatusCode::NOT_FOUND {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    continue;
                }
                let status_doc: serde_json::Value =
                    parse_worker_json(resp, "session status").await?;
                if let Some(id) = status_doc.pointer("/session/session_id").and_then(serde_json::Value::as_str) {
                    if id != session_id {
                        return Err(ShardExecError::Deterministic {
                            summary: "Worker status belongs to a different session.".into(),
                            details: "Session identity changed during worker negotiation.".into(),
                        });
                    }
                }
                (effective_execution, status_fallback) =
                    worker_execution_resolution(&create_doc, &status_doc)?;
                break;
            }
            if effective_execution.is_null() {
                return Err(ShardExecError::Transient(
                    "Worker session did not publish /v2/sessions/current/status in time."
                        .to_string(),
                ));
            }

            // Hard GPU provenance rule: never allow forced GPU to execute on CPU or fallback!
            if requested_device == RequestedDevice::Gpu {
                verify_gpu_execution_provenance(
                    &effective_execution,
                    Some(&status_fallback),
                    "effective_execution",
                )?;
            }

            ActiveWorkerSession {
                backend_hint: spec.backend_hint,
                requested_device,
                session_scope,
                effective_execution,
                portable_fem_relax_handoff_ready: create_status["portable_fem_relax_handoff_ready"]
                    .as_bool().unwrap_or(false),
                imported_relax: None,
                uploaded_shared_files: HashSet::new(),
            }
        };

        let session_scope = &mut worker_sess.session_scope;
        let effective_execution = worker_sess.effective_execution.clone();

        // 3. Upload shared_files (at most once per warm worker session) + per-shard input_files +
        //    carried upstream artifacts + shard.py via `/v2/sessions/current/files/upload`
        //    and verify every SHA-256 digest!
        let mut staged_paths = HashSet::new();
        for staged in shared_files {
            // Always register shared_files in staged_paths so collect_worker_outputs never downloads them back.
            staged_paths.insert(staged.remote_rel_path.clone());
            let cache_key = (staged.remote_rel_path.clone(), staged.sha256.clone());
            if worker_sess.uploaded_shared_files.contains(&cache_key) {
                continue;
            }
            if self.is_cancelled(entry) {
                return Err(ShardExecError::Cancelled);
            }
            upload_verified_file(
                client,
                base_url,
                token,
                session_scope,
                &staged.target_dir,
                &staged.file_name,
                staged.bytes.as_slice(),
                &staged.sha256,
            )
            .await?;
            worker_sess.uploaded_shared_files.insert(cache_key);
        }
        for staged in spec.input_files.iter().chain(carried_files.iter()) {
            if self.is_cancelled(entry) {
                return Err(ShardExecError::Cancelled);
            }
            // The handoff is imported into CAS by bind_script. It must not be
            // uploaded a second time as an ordinary session file.
            if spec.script_source.contains("__FULLMAG_RELAX_HANDOFF_ARTIFACT_ID__")
                && matches!(staged.remote_rel_path.as_str(), "m_seed.json" | "m_equilibrium.json")
            {
                continue;
            }
            upload_verified_file(
                client,
                base_url,
                token,
                session_scope,
                &staged.target_dir,
                &staged.file_name,
                staged.bytes.as_slice(),
                &staged.sha256,
            )
            .await?;
            staged_paths.insert(staged.remote_rel_path.clone());
        }

        let (script_source, imported_pin) = fmr_transport::bind_script(
            client, base_url, token, session_scope, spec, carried_files, entry.driver.is_local(),
            &mut worker_sess.imported_relax,
        ).await?;
        let script_sha256 = sha256_hex(script_source.as_bytes());
        let uploaded_script = upload_verified_file(
            client,
            base_url,
            token,
            session_scope,
            "",
            "shard.py",
            script_source.as_bytes(),
            &script_sha256,
        )
        .await?;
        staged_paths.insert("shard.py".to_string());

        // 4. Bind & apply `shard.py` with R3 explicit SHA-256 execution consent.
        let (binding_id, binding_rev) = bind_worker_script(
            client,
            base_url,
            token,
            session_scope,
            &uploaded_script.absolute_path,
        )
        .await?;

        let mut apply_req = client
            .post(format!("{base_url}/v2/sessions/current/model/script/apply"))
            .bearer_auth(token)
            .header(header::ACCEPT, "application/json")
            .json(&serde_json::json!({
                "source": script_source,
                "consent": {
                    "executed_by_user": true,
                    "script_sha256": script_sha256,
                    "script_binding_id": binding_id,
                    "binding_revision": binding_rev,
                }
            }));
        if let Some(ref scope) = *session_scope {
            apply_req = apply_req.header(SESSION_SCOPE_HEADER, scope);
        }
        let apply_resp = send_worker_request(apply_req, session_scope).await?;
        ensure_worker_success(apply_resp, "script apply").await?;

        // 5. Submit `{"kind": "solve"}` and poll thin command status with exponential backoff.
        let mut resolved_execution = serde_json::json!({
            "requested_device": requested_device.as_str(),
            "effective_execution": effective_execution,
        });

        let mut solve_req = client
            .post(format!(
                "{base_url}/v2/sessions/current/simulation/commands"
            ))
            .bearer_auth(token)
            .header(header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "kind": "solve" }));
        if let Some(ref scope) = *session_scope {
            solve_req = solve_req.header(SESSION_SCOPE_HEADER, scope);
        }
        let solve_resp = send_worker_request(solve_req, session_scope).await?;
        let mut completed_command_id = None;
        if solve_resp.status().is_success() {
            let cmd_doc: serde_json::Value =
                parse_worker_json(solve_resp, "submit solve").await?;
            if let Some(err_msg) = cmd_doc["error"].as_str().filter(|s| !s.is_empty()) {
                return Err(ShardExecError::Deterministic {
                    summary: err_msg.to_string(),
                    details: cmd_doc.to_string(),
                });
            }
            let command_id = cmd_doc["command_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ShardExecError::Transient(
                        "Worker solve submission returned no command_id.".to_string(),
                    )
                })?
                .to_owned();
            completed_command_id = Some(command_id.clone());

            let mut delay = self.timings.command_initial_poll;
            let mut finished = false;
            let mut interrupted_reads = 0;
            for poll_index in 0..self.timings.max_command_polls {
                if self.is_cancelled(entry) {
                    let mut stop_req = client
                        .post(format!(
                            "{base_url}/v2/sessions/current/simulation/commands"
                        ))
                        .bearer_auth(token)
                        .json(&serde_json::json!({ "kind": "stop" }));
                    if let Some(ref scope) = *session_scope {
                        stop_req = stop_req.header(SESSION_SCOPE_HEADER, scope);
                    }
                    let _ = super::local_pool::dispatch_worker_request(stop_req).await;
                    return Err(ShardExecError::Cancelled);
                }

                let mut poll_req = client
                    .get(format!(
                        "{base_url}/v2/sessions/current/simulation/commands/{command_id}"
                    ))
                    .bearer_auth(token)
                    .header(header::ACCEPT, "application/json");
                if let Some(ref scope) = *session_scope {
                    poll_req = poll_req.header(SESSION_SCOPE_HEADER, scope);
                }
                // Do not turn a broken status read into another Solve. Keep the
                // original scope and command ID until the worker responds.
                let mut observed_scope = session_scope.clone();
                let response = send_worker_request(poll_req, &mut observed_scope).await;
                let poll_resp = match response {
                    Ok(resp) if !entry.driver.is_local()
                        && matches!(resp.status().as_u16(), 500 | 502 | 503 | 504) =>
                    {
                        Err(classify_http_failure(resp, REMOTE_COMMAND_READ).await)
                    }
                    other => other,
                };
                let poll_resp = match poll_resp {
                    Ok(resp) => {
                        *session_scope = observed_scope;
                        resp
                    }
                    Err(ShardExecError::Transient(_)) if !entry.driver.is_local() => {
                        interrupted_reads += 1;
                        if interrupted_reads > 3 || poll_index + 1 == self.timings.max_command_polls {
                            return Err(ShardExecError::Deterministic {
                                summary: "Lost contact with the accepted worker command.".into(),
                                details: "Could not confirm Solve status after repeated reads.".into(),
                            });
                        }
                        tokio::time::sleep(self.timings.command_max_poll).await;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                interrupted_reads = 0;
                let detail: serde_json::Value =
                    parse_worker_json(poll_resp, "poll command").await?;
                if detail["command_id"].as_str().is_some_and(|id| id != command_id) {
                    return Err(ShardExecError::Deterministic {
                        summary: "Worker returned a different command.".into(),
                        details: "Command identity changed during polling.".into(),
                    });
                }
                let status_str = detail["status"].as_str().unwrap_or("");
                match status_str.to_ascii_lowercase().as_str() {
                    "completed" | "succeeded" | "done" => {
                        if detail["completion_status"].as_str().is_some_and(|status|
                            !matches!(status.to_ascii_lowercase().as_str(), "succeeded" | "completed" | "done"))
                            || detail["error"].as_str().is_some_and(|error| !error.is_empty())
                        {
                            return Err(ShardExecError::Deterministic {
                                summary: "Remote solve did not complete successfully.".into(),
                                details: detail.to_string(),
                            });
                        }
                        if requested_device == RequestedDevice::Gpu {
                            verify_gpu_execution_provenance(
                                &detail["resolved_execution"],
                                detail
                                    .get("resolved_fallback")
                                    .or_else(|| detail.get("fallback")),
                                "command.resolved_execution",
                            )?;
                        }
                        if !detail["resolved_execution"].is_null() {
                            resolved_execution["command_resolved_execution"] =
                                detail["resolved_execution"].clone();
                        }
                        if !detail["requested_execution"].is_null() {
                            resolved_execution["command_requested_execution"] =
                                detail["requested_execution"].clone();
                        }
                        finished = true;
                        break;
                    }
                    "failed" | "error" | "rejected" | "aborted" | "cancelled" => {
                        let summary = detail["error"]
                            .as_str()
                            .or_else(|| detail["completion_status"].as_str())
                            .unwrap_or("Remote solve command failed.")
                            .to_string();
                        return Err(ShardExecError::Deterministic {
                            summary,
                            details: detail.to_string(),
                        });
                    }
                    _ => {}
                }

                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = entry.notify.notified() => {}
                }
                delay = (delay * 2).min(self.timings.command_max_poll);
            }

            if !finished {
                return Err(ShardExecError::Transient(
                    "Timed out polling remote worker solve command.".to_string(),
                ));
            }
        } else {
            ensure_worker_success(solve_resp, "submit solve").await?;
        }

        // 6. Download generated output files into `<pool_output_dir>/<shard_id>/`.
        let output_files = if let Some(parameters) = &spec.fmr_parameters {
            let command_id = completed_command_id.as_deref().ok_or_else(|| ShardExecError::Deterministic {
                summary: "FMR command has no accepted identity.".into(),
                details: "Cannot export an unbound result.".into(),
            })?;
            fmr_transport::export_output(client, base_url, token, session_scope, command_id,
                parameters, entry.driver.is_local(), shard_out_dir, imported_pin.as_deref()).await?
        } else { collect_worker_outputs(
            client,
            base_url,
            token,
            session_scope,
            &staged_paths,
            shard_out_dir,
        )
        .await? };

        // Retain the healthy warm worker session for the next shard on this worker slot.
        *active_session = Some(worker_sess);

        Ok(ShardExecutionOutcome {
            resolved_execution,
            output_files,
        })
    }

    fn is_cancelled(&self, entry: &PoolEntry) -> bool {
        entry
            .inner
            .lock()
            .map(|g| g.cancel_requested)
            .unwrap_or(true)
    }
}

pub(super) struct UploadedFileMeta {
    pub(super) absolute_path: String,
}

pub(super) fn verify_gpu_execution_provenance(
    exec: &serde_json::Value,
    fallback_field: Option<&serde_json::Value>,
    context: &str,
) -> Result<(), ShardExecError> {
    if exec.is_null() {
        return Err(ShardExecError::ExecutionLaneViolation {
            summary: format!(
                "ExecutionLaneViolation: worker returned null {context} when GPU was requested (fail-closed)."
            ),
            details: format!("requested_device='gpu', {context}=null"),
        });
    }
    let dev = exec
        .get("device")
        .and_then(|v| v.as_str())
        .or_else(|| exec.get("effective_device").and_then(|v| v.as_str()))
        .unwrap_or("");
    let fallback_used = exec
        .get("fallback_used")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || exec
            .get("resolved_fallback")
            .and_then(|f| f.get("occurred"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        || fallback_field
            .and_then(|f| {
                f.get("occurred")
                    .and_then(|v| v.as_bool())
                    .or_else(|| f.as_bool())
            })
            .unwrap_or(false)
        || fallback_field.is_some_and(|f| match f {
            serde_json::Value::Null | serde_json::Value::Bool(false) => false,
            serde_json::Value::Object(_) => f.get("occurred").and_then(|v| v.as_bool()) != Some(false),
            _ => true,
        });
    if !dev.eq_ignore_ascii_case("gpu") || fallback_used {
        return Err(ShardExecError::ExecutionLaneViolation {
            summary: format!(
                "ExecutionLaneViolation: worker resolved non-GPU or fallback execution in {context} when GPU was requested (fail-closed)."
            ),
            details: format!(
                "requested_device='gpu', {context}={exec}, fallback={}",
                fallback_field.unwrap_or(&serde_json::Value::Null)
            ),
        });
    }
    Ok(())
}

fn validate_remote_fmr_handoff_readiness(
    is_local: bool,
    is_fmr: bool,
    create_status: &serde_json::Value,
) -> Result<(), ShardExecError> {
    if !is_local && is_fmr
        && create_status["portable_fem_relax_handoff_ready"].as_bool() != Some(true)
    {
        return Err(ShardExecError::Deterministic {
            summary: "Remote FMR worker cannot provide a portable Relax handoff.".into(),
            details: "Use a worker supporting portable handoffs and configure its FULLMAG_FEM_RELAX_HANDOFF_KEY with at least 32 bytes. All remote servers exchanging handoffs must share the same trusted key.".into(),
        });
    }
    Ok(())
}

fn worker_execution_resolution(
    create: &serde_json::Value,
    status: &serde_json::Value,
) -> Result<(serde_json::Value, serde_json::Value), ShardExecError> {
    let created = &create["status"]["effective_execution"];
    let legacy = &status["effective_execution"];
    if !created.is_null() && !legacy.is_null()
        && ["backend", "device", "precision"].iter().any(|key|
            created[*key].as_str().zip(legacy[*key].as_str()).is_some_and(|(a, b)| a != b))
    {
        return Err(ShardExecError::Deterministic {
            summary: "Worker execution resolution changed during negotiation.".into(),
            details: "Create and status responses disagree.".into(),
        });
    }
    let execution = if created.is_null() { legacy } else { created };
    // Preserve either source's fallback, including the current API's string form.
    let fallback = if !create["status"]["fallback"].is_null() {
        &create["status"]["fallback"]
    } else {
        &status["fallback"]
    };
    if !status["fallback"].is_null() && !create["status"]["fallback"].is_null()
        && status["fallback"] != create["status"]["fallback"]
    {
        return Err(ShardExecError::Deterministic {
            summary: "Worker fallback resolution changed during negotiation.".into(),
            details: "Create and status responses disagree.".into(),
        });
    }
    Ok((execution.clone(), fallback.clone()))
}

fn worker_scope_from_status(
    status: &serde_json::Value,
    session_id: &str,
) -> Result<String, ShardExecError> {
    let session = &status["session"];
    let epoch = session["session_epoch"].as_str().filter(|s| !s.is_empty());
    let request_epoch = session["request_scope_epoch"].as_str().filter(|s| !s.is_empty());
    let (Some(epoch), Some(request_epoch)) = (epoch, request_epoch) else {
        return Err(ShardExecError::Deterministic {
            summary: "Worker status lacks the canonical session scope.".into(),
            details: "The created session cannot be safely bound.".into(),
        });
    };
    if session["session_id"].as_str() != Some(session_id) {
        return Err(ShardExecError::Deterministic {
            summary: "Worker status belongs to a different session.".into(),
            details: "The created session cannot be safely bound.".into(),
        });
    }
    let encode = crate::router_v2::middleware::session_scope::encode_uri_component;
    Ok(format!("session={}&epoch={}&request_scope_epoch={}", encode(session_id), encode(epoch), encode(request_epoch)))
}

/// Cleans per-shard files/directories from a warm worker session while preserving verified
/// `shared_files`. Returns `Err(())` if cleanup cannot be verified (for example when the worker
/// does not support `DELETE /v2/sessions/current/files`), causing the caller to fall back cleanly
/// to creating a fresh session and re-uploading `shared_files`.
async fn cleanup_worker_session_files(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    session_scope: &mut Option<String>,
    shared_files: &[ResolvedStagedFile],
    uploaded_shared_files: &mut HashSet<(String, String)>,
) -> Result<(), ()> {
    let keep_files: HashMap<&str, (&str, u64)> = shared_files
        .iter()
        .map(|f| (f.remote_rel_path.as_str(), (f.sha256.as_str(), f.bytes.len() as u64)))
        .collect();
    let mut keep_dirs: HashSet<String> = HashSet::new();
    for f in shared_files {
        let mut cursor = f.remote_rel_path.as_str();
        while let Some((parent, _)) = cursor.rsplit_once('/') {
            if !parent.is_empty() {
                keep_dirs.insert(parent.to_owned());
            }
            cursor = parent;
        }
    }

    let mut verified_present_shared: HashSet<(String, String)> = HashSet::new();
    let mut pending = vec![String::new()];
    let mut visited_dirs: HashSet<String> = HashSet::new();

    while let Some(directory) = pending.pop() {
        if !visited_dirs.insert(directory.clone()) {
            continue;
        }
        let mut req = client
            .get(format!("{base_url}/v2/sessions/current/files"))
            .bearer_auth(token)
            .header(header::ACCEPT, "application/json");
        if !directory.is_empty() {
            req = req.query(&[("path", &directory)]);
        }
        if let Some(ref scope) = *session_scope {
            req = req.header(SESSION_SCOPE_HEADER, scope);
        }
        let resp = send_worker_request(req, session_scope).await.map_err(|_| ())?;
        if !resp.status().is_success() {
            return Err(());
        }
        let doc: serde_json::Value = resp.json().await.map_err(|_| ())?;
        if doc["truncated"] == true || !doc["next_cursor"].is_null() {
            return Err(());
        }
        let entries = doc["entries"].as_array().ok_or(())?;
        for item in entries {
            let rel = item["relative_path"].as_str().ok_or(())?;
            if output_path_parts(rel).is_err() {
                return Err(());
            }
            let is_dir = item
                .get("kind")
                .and_then(|v| v.as_str())
                .is_some_and(|k| k.eq_ignore_ascii_case("dir"))
                || item
                    .get("size_bytes")
                    .is_some_and(serde_json::Value::is_null);
            if is_dir {
                if keep_dirs.contains(rel) {
                    pending.push(rel.to_owned());
                    continue;
                }
            } else if let Some(&(expected_sha, expected_size)) = keep_files.get(rel) {
                let size_ok = item["size_bytes"].as_u64() == Some(expected_size);
                let sha_ok = item["sha256"]
                    .as_str()
                    .map_or(true, |s| s.eq_ignore_ascii_case(expected_sha));
                let key = (rel.to_owned(), expected_sha.to_owned());
                if size_ok && sha_ok && uploaded_shared_files.contains(&key) {
                    verified_present_shared.insert(key);
                    continue;
                }
            }

            let mut del_req = client
                .delete(format!("{base_url}/v2/sessions/current/files"))
                .bearer_auth(token)
                .header(header::ACCEPT, "application/json")
                .query(&[("path", rel), ("recursive", "true")]);
            if let Some(ref scope) = *session_scope {
                del_req = del_req.header(SESSION_SCOPE_HEADER, scope);
            }
            let del_resp = send_worker_request(del_req, session_scope)
                .await
                .map_err(|_| ())?;
            if !del_resp.status().is_success() && del_resp.status() != StatusCode::NOT_FOUND {
                return Err(());
            }
        }
    }

    *uploaded_shared_files = verified_present_shared;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn upload_verified_file(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    session_scope: &mut Option<String>,
    target_dir: &str,
    file_name: &str,
    bytes: &[u8],
    expected_sha256: &str,
) -> Result<UploadedFileMeta, ShardExecError> {
    let (content_type, body) = build_session_upload_multipart(target_dir, file_name, bytes);
    let mut req = client
        .post(format!("{base_url}/v2/sessions/current/files/upload"))
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT, "application/json")
        .body(body);
    if let Some(ref scope) = *session_scope {
        req = req.header(SESSION_SCOPE_HEADER, scope);
    }
    let resp = send_worker_request(req, session_scope).await?;
    let doc: serde_json::Value = parse_worker_json(resp, "file upload").await?;
    let item = doc["uploaded"]
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or_else(|| {
            ShardExecError::Transient("Worker upload returned empty 'uploaded' list.".to_string())
        })?;
    let remote_sha = item["sha256"].as_str().unwrap_or("");
    if !remote_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(ShardExecError::Deterministic {
            summary: format!("SHA-256 mismatch after uploading '{file_name}'."),
            details: format!("expected {expected_sha256}, worker reported {remote_sha}"),
        });
    }
    let absolute_path = item["absolute_path"]
        .as_str()
        .unwrap_or(file_name)
        .to_owned();
    Ok(UploadedFileMeta { absolute_path })
}

pub(super) async fn bind_worker_script(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    session_scope: &mut Option<String>,
    server_path: &str,
) -> Result<(String, u64), ShardExecError> {
    let mut bind_req = client
        .post(format!("{base_url}/v2/sessions/current/model/script/bind"))
        .bearer_auth(token)
        .header(header::ACCEPT, "application/json")
        .json(&serde_json::json!({ "server_path": server_path }));
    if let Some(ref scope) = *session_scope {
        bind_req = bind_req.header(SESSION_SCOPE_HEADER, scope);
    }
    let bind_resp = send_worker_request(bind_req, session_scope).await?;
    if bind_resp.status().is_success() {
        let doc: serde_json::Value = parse_worker_json(bind_resp, "script bind").await?;
        let id = doc["script_binding_id"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let rev = doc["binding_revision"].as_u64().unwrap_or(0);
        if !id.is_empty() {
            return Ok((id, rev));
        }
    }

    // Fallback to reading current script binding metadata (`GET /v2/sessions/current/model/script`).
    let mut get_req = client
        .get(format!("{base_url}/v2/sessions/current/model/script"))
        .bearer_auth(token)
        .header(header::ACCEPT, "application/json");
    if let Some(ref scope) = *session_scope {
        get_req = get_req.header(SESSION_SCOPE_HEADER, scope);
    }
    let get_resp = send_worker_request(get_req, session_scope).await?;
    let doc: serde_json::Value = parse_worker_json(get_resp, "get script binding").await?;
    let id = doc["script_binding_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ShardExecError::Deterministic {
            summary: "Worker did not return a valid script_binding_id.".to_string(),
            details: doc.to_string(),
        })?
        .to_owned();
    let rev = doc["binding_revision"].as_u64().unwrap_or(0);
    Ok((id, rev))
}

fn invalid_artifact(detail: impl Into<String>) -> ShardExecError {
    ShardExecError::Deterministic {
        summary: "Worker returned an incomplete or unsafe artifact listing.".into(),
        details: detail.into(),
    }
}

/// Output trees include nested Zarr arrays. The four-component *upload* policy
/// is intentionally not used to filter solver output.
pub(super) fn output_path_parts(path: &str) -> Result<(&str, &str), ShardExecError> {
    if path.len() > 4096
        || path.split('/').count() > 65
        || path.split('/').any(|part| {
            part.is_empty()
                || part.len() > 255
                || matches!(part, "." | ".." | ".fullmag")
                || part.contains(['\\', ':'])
                || part.chars().any(char::is_control)
                || part.ends_with(['.', ' '])
        })
    {
        return Err(invalid_artifact("Invalid relative output path"));
    }
    Ok(path.rsplit_once('/').unwrap_or(("", path)))
}

pub(super) async fn persist_worker_download(
    response: reqwest::Response,
    directory: &Path,
    name: &str,
    expected_size: u64,
    expected_hash: Option<&str>,
) -> Result<String, ShardExecError> {
    let mut response = Some(response);
    persist_download_parts(directory, name, expected_size, expected_hash, u64::MAX, move |_| {
        std::future::ready(response.take().ok_or_else(|| invalid_artifact("Unexpected artifact part")))
    }).await
}

/// Publish a single file only after verifying all bytes in order, even when
/// the proxy requires multiple bounded responses for the same artifact.
pub(super) async fn persist_download_parts<F, Fut>(
    directory: &Path,
    name: &str,
    expected_size: u64,
    expected_hash: Option<&str>,
    part_bytes: u64,
    mut fetch: F,
) -> Result<String, ShardExecError>
where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = Result<reqwest::Response, ShardExecError>>,
{
    use tokio::io::AsyncWriteExt;
    if part_bytes == 0 {
        return Err(invalid_artifact("Invalid artifact part size"));
    }
    let failure = |e: std::io::Error| ShardExecError::Deterministic {
        summary: format!("Cannot persist output artifact '{name}'."),
        details: e.to_string(),
    };
    let (temporary, target) = prepare_output_file(directory, name).map_err(failure)?;
    let (file, pending) = temporary.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0u64;
    let mut hasher = Sha256::new();
    loop {
        let mut response = fetch(size).await?;
        if response.status() != StatusCode::OK {
            return Err(classify_http_failure(response, "download artifact").await);
        }
        let end = size.saturating_add(part_bytes).min(expected_size);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| ShardExecError::Transient(format!("Download interrupted: {}", e.without_url())))?
        {
            size = size.checked_add(chunk.len() as u64)
                .filter(|&n| n <= end)
                .ok_or_else(|| invalid_artifact("Artifact exceeds declared length"))?;
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(failure)?;
        }
        if size != end {
            return Err(ShardExecError::Transient(format!(
                "Short artifact download ({size}/{end} bytes)."
            )));
        }
        if size == expected_size {
            break;
        }
    }
    let digest = format!("{:x}", hasher.finalize());
    if expected_hash.is_some_and(|s| !s.eq_ignore_ascii_case(&digest)) {
        return Err(invalid_artifact("Artifact SHA-256 mismatch"));
    }
    file.flush().await.map_err(failure)?;
    file.sync_data().await.map_err(failure)?;
    drop(file);
    pending.persist(target).map_err(|e| failure(e.error))?;
    sync_output_directory(directory).map_err(failure)?;
    Ok(digest)
}

pub(super) async fn collect_worker_outputs(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    session_scope: &mut Option<String>,
    staged_paths: &HashSet<String>,
    shard_out_dir: &Path,
) -> Result<Vec<PoolOutputFile>, ShardExecError> {
    let mut pending = vec![String::new()];
    let mut seen = HashSet::new();
    let mut collected = Vec::new();
    while let Some(directory) = pending.pop() {
        let mut req = client
            .get(format!("{base_url}/v2/sessions/current/files"))
            .bearer_auth(token)
            .header(header::ACCEPT, "application/json");
        if !directory.is_empty() {
            req = req.query(&[("path", &directory)]);
        }
        if let Some(ref scope) = *session_scope {
            req = req.header(SESSION_SCOPE_HEADER, scope);
        }
        let resp = send_worker_request(req, session_scope).await?;
        let doc: serde_json::Value = parse_worker_json(resp, "list session files").await?;
        let entries = doc["entries"].as_array().ok_or_else(|| invalid_artifact("Missing entries"))?;
        if doc["truncated"] == true || !doc["next_cursor"].is_null() {
            return Err(invalid_artifact("Incomplete directory listing"));
        }
        for item in entries {
            let path = item["relative_path"].as_str().ok_or_else(|| invalid_artifact("Missing path"))?;
            let (parent, name) = output_path_parts(path)?;
            if staged_paths.contains(path) {
                continue;
            }
            if parent != directory || !seen.insert(path.to_owned()) || item["readable"] == false {
                return Err(invalid_artifact("Unexpected, duplicate or unreadable entry"));
            }
            if seen.len() > 1_000_000 {
                return Err(invalid_artifact("Output tree exceeds one million entries"));
            }
            if item.get("size_bytes").is_some_and(serde_json::Value::is_null) {
                pending.push(path.to_owned());
                continue;
            }
            let size = item["size_bytes"].as_u64().ok_or_else(|| invalid_artifact("Missing size"))?;
            let mut download = client
                .get(format!("{base_url}/v2/sessions/current/files/download"))
                .query(&[("path", path)])
                .bearer_auth(token);
            if let Some(ref scope) = *session_scope {
                download = download.header(SESSION_SCOPE_HEADER, scope);
            }
            let response = send_worker_request(download, session_scope).await?;
            let digest = persist_worker_download(
                response, &shard_out_dir.join(parent), name, size, item["sha256"].as_str(),
            ).await?;
            collected.push(PoolOutputFile { path: path.into(), size, sha256: Some(digest) });
        }
    }
    Ok(collected)
}

pub(super) async fn send_worker_request(
    builder: reqwest::RequestBuilder,
    session_scope: &mut Option<String>,
) -> Result<reqwest::Response, ShardExecError> {
    let resp = super::local_pool::dispatch_worker_request(builder).await?;
    if let Some(scope) = resp
        .headers()
        .get(SESSION_SCOPE_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
    {
        *session_scope = Some(scope.to_owned());
    }
    Ok(resp)
}

pub(super) async fn ensure_worker_success(
    resp: reqwest::Response,
    stage: &'static str,
) -> Result<(), ShardExecError> {
    if resp.status().is_success() {
        return Ok(());
    }
    Err(classify_http_failure(resp, stage).await)
}

pub(super) async fn parse_worker_json<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    stage: &'static str,
) -> Result<T, ShardExecError> {
    if !resp.status().is_success() {
        return Err(classify_http_failure(resp, stage).await);
    }
    resp.json::<T>()
        .await
        .map_err(|err| ShardExecError::Transient(format!("Invalid JSON during {stage}: {err}")))
}

const REMOTE_COMMAND_READ: &str = "remote command read";
const REMOTE_SESSION_CREATE: &str = "remote session create";

async fn classify_http_failure(resp: reqwest::Response, stage: &'static str) -> ShardExecError {
    let status = resp.status();
    let is_transient = matches!(
        status,
        StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
            | StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::UNAUTHORIZED
    );
    let body_text = resp.text().await.unwrap_or_default();
    // MicroLab can report a connected tunnel before its upstream speaks HTTP.
    // A GET may be repeated in place. Only an empty session creation
    // may use the shard retry budget for this bare proxy failure.
    if matches!(stage, REMOTE_COMMAND_READ | REMOTE_SESSION_CREATE) && status == StatusCode::INTERNAL_SERVER_ERROR
        && body_text.trim() == "Internal Server Error"
    {
        if stage == REMOTE_COMMAND_READ {
            return ShardExecError::Transient("Remote worker status read interrupted.".into());
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        return ShardExecError::Transient("Remote worker disconnected during session creation.".into());
    }
    let redacted =
        workspace::redact_and_truncate(Some(body_text), 4096).unwrap_or_else(|| status.to_string());
    if is_transient {
        ShardExecError::Transient(format!("Worker {stage} returned HTTP {status}: {redacted}"))
    } else {
        let summary = serde_json::from_str::<serde_json::Value>(&redacted)
            .ok()
            .and_then(|v| {
                v["message"]
                    .as_str()
                    .or_else(|| v["error"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("Worker {stage} failed with HTTP {status}"));
        ShardExecError::Deterministic {
            summary,
            details: redacted,
        }
    }
}

fn build_session_upload_multipart(
    target_dir: &str,
    file_name: &str,
    contents: &[u8],
) -> (String, Vec<u8>) {
    let boundary = format!("----FullmagPoolUpload{}", Uuid::new_v4().simple());
    let mut body = Vec::with_capacity(contents.len() + 512);

    let push_text_field = |buf: &mut Vec<u8>, name: &str, val: &str| {
        let _ = write!(
            buf,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n"
        );
    };

    push_text_field(&mut body, "conflict_policy", "overwrite");
    if !target_dir.is_empty() {
        push_text_field(&mut body, "target_dir", target_dir);
    }
    let _ = write!(
        &mut body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    body.extend_from_slice(contents);
    let _ = write!(&mut body, "\r\n--{boundary}--\r\n");

    (format!("multipart/form-data; boundary={boundary}"), body)
}

pub(super) fn resolve_staged_files(
    specs: &[PoolInputFile],
    fs_policy: &PoolFsPolicy,
) -> Result<Vec<ResolvedStagedFile>, ApiError> {
    if specs.len() > 64 {
        return Err(invalid_pool_request(
            "At most 64 staged input files may be attached per pool or shard.",
        ));
    }
    let mut seen = HashSet::with_capacity(specs.len());
    let mut resolved = Vec::with_capacity(specs.len());
    for item in specs {
        let (target_dir, file_name) = validate_remote_rel_path(&item.remote_name)?;
        let remote_rel_path = if target_dir.is_empty() {
            file_name.clone()
        } else {
            format!("{target_dir}/{file_name}")
        };
        if remote_rel_path == "shard.py" || !seen.insert(remote_rel_path.clone()) {
            return Err(invalid_pool_request(
                "Duplicate or reserved remote_name in staged input files.",
            ));
        }

        let sources = usize::from(item.local_path.is_some())
            + usize::from(item.content_utf8.is_some())
            + usize::from(item.content_base64.is_some());
        if sources != 1 {
            return Err(invalid_pool_request(
                "Each PoolInputFile must set exactly one of local_path, content_utf8, or content_base64.",
            ));
        }

        let bytes = if let Some(ref utf8) = item.content_utf8 {
            if utf8.len() > MAX_INPUT_FILE_BYTES {
                return Err(invalid_pool_request("Inline input file exceeds size limit."));
            }
            utf8.as_bytes().to_vec()
        } else if let Some(ref b64) = item.content_base64 {
            let decoded = BASE64_STANDARD
                .decode(b64.trim())
                .map_err(|_| invalid_pool_request("Invalid base64 in content_base64."))?;
            if decoded.len() > MAX_INPUT_FILE_BYTES {
                return Err(invalid_pool_request("Decoded base64 file exceeds size limit."));
            }
            decoded
        } else if let Some(ref local_path) = item.local_path {
            fs_policy.resolve_confined_read_file(local_path)?
        } else {
            unreachable!()
        };

        let actual_sha = sha256_hex(&bytes);
        if let Some(ref expected) = item.expected_sha256 {
            if !expected.trim().eq_ignore_ascii_case(&actual_sha) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "microlab_pool_input_sha256_mismatch",
                    "Staged input file SHA-256 did not match expected_sha256.",
                ));
            }
        }

        resolved.push(ResolvedStagedFile {
            remote_rel_path,
            target_dir,
            file_name,
            bytes: Arc::new(bytes),
            sha256: actual_sha,
        });
    }
    Ok(resolved)
}

fn validate_remote_rel_path(raw: &str) -> Result<(String, String), ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 200
        || trimmed.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return Err(invalid_pool_request(
            "remote_name must be a clean relative path without leading '/' or '\\'.",
        ));
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.is_empty() || segments.len() > 4 {
        return Err(invalid_pool_request(
            "remote_name may contain at most 4 relative path segments.",
        ));
    }
    for seg in &segments {
        if seg.is_empty()
            || *seg == "."
            || *seg == ".."
            || *seg == ".fullmag"
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(invalid_pool_request(
                "remote_name contains an unsafe path segment.",
            ));
        }
    }
    let file_name = (*segments.last().unwrap()).to_owned();
    let subdir = if segments.len() > 1 {
        segments[..segments.len() - 1].join("/")
    } else {
        String::new()
    };
    Ok((subdir, file_name))
}

pub(super) fn validate_shard_id(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed == "."
        || trimmed.contains("..")
        || trimmed.starts_with(':')
        || trimmed.ends_with(':')
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        return Err(invalid_pool_request(
            "shard_id must contain 1 to 128 ASCII alphanumeric, '.', '_', '-', or internal ':' characters.",
        ));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn shard_output_dir(output_dir: &Path, shard_id: &str) -> PathBuf {
    #[cfg(windows)]
    {
        output_dir.join(shard_id.replace(':', "__"))
    }
    #[cfg(not(windows))]
    {
        output_dir.join(shard_id)
    }
}

pub(super) fn find_carried_output_file<'a>(
    outputs: &'a [PoolOutputFile],
    source_relative_path: &str,
) -> Option<&'a PoolOutputFile> {
    if let Some(exact) = outputs.iter().find(|f| f.path == source_relative_path) {
        return Some(exact);
    }
    if !source_relative_path.contains('/') {
        let artifacts_candidate = format!("results.zarr/artifacts/{source_relative_path}");
        if let Some(found) = outputs.iter().find(|f| f.path == artifacts_candidate) {
            return Some(found);
        }
    }
    None
}

fn validate_pool_dag_acyclic(shard_specs: &[ResolvedShardSpec]) -> Result<(), ApiError> {
    let n = shard_specs.len();
    let mut in_degree = vec![0usize; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (idx, spec) in shard_specs.iter().enumerate() {
        in_degree[idx] = spec.depends_on_indices.len();
        for &dep_idx in &spec.depends_on_indices {
            dependents[dep_idx].push(idx);
        }
    }
    let mut ready: VecDeque<usize> = in_degree
        .iter()
        .enumerate()
        .filter_map(|(idx, &deg)| (deg == 0).then_some(idx))
        .collect();
    let mut visited = 0usize;
    while let Some(node) = ready.pop_front() {
        visited += 1;
        for &dependent in &dependents[node] {
            in_degree[dependent] -= 1;
            if in_degree[dependent] == 0 {
                ready.push_back(dependent);
            }
        }
    }
    if visited != n {
        return Err(pool_dag_invalid(
            "Pool shard dependency graph contains a cycle.".to_string(),
        ));
    }
    Ok(())
}

fn find_next_ready_shard(guard: &PoolInner, shard_specs: &[ResolvedShardSpec]) -> Option<usize> {
    guard.shards.iter().enumerate().find_map(|(idx, shard)| {
        if shard.status != ShardStatus::Queued {
            return None;
        }
        let all_deps_completed = shard_specs[idx]
            .depends_on_indices
            .iter()
            .all(|&dep| guard.shards[dep].status == ShardStatus::Completed);
        all_deps_completed.then_some(idx)
    })
}

fn propagate_blocked_dependencies(
    guard: &mut PoolInner,
    shard_specs: &[ResolvedShardSpec],
) -> Vec<PoolShardStatus> {
    let mut transitioned = Vec::new();
    loop {
        let mut round_changed = false;
        let now = unix_time_ms();
        for idx in 0..guard.shards.len() {
            if guard.shards[idx].status != ShardStatus::Queued {
                continue;
            }
            if let Some(&failed_dep) = shard_specs[idx]
                .depends_on_indices
                .iter()
                .find(|&&dep| guard.shards[dep].status == ShardStatus::Failed)
            {
                let dep_id = guard.shards[failed_dep].shard_id.clone();
                let shard = &mut guard.shards[idx];
                shard.status = ShardStatus::Failed;
                shard.ended_at_ms = Some(now);
                shard.elapsed_ms = Some(0);
                shard.error_summary = Some(format!("Upstream dependency shard '{dep_id}' failed."));
                shard.error_details = Some(format!(
                    "Blocked deterministically because upstream dependency shard '{dep_id}' failed."
                ));
                transitioned.push(shard.clone());
                round_changed = true;
                continue;
            }
            if let Some(&cancelled_dep) = shard_specs[idx]
                .depends_on_indices
                .iter()
                .find(|&&dep| guard.shards[dep].status == ShardStatus::Cancelled)
            {
                let dep_id = guard.shards[cancelled_dep].shard_id.clone();
                let shard = &mut guard.shards[idx];
                shard.status = ShardStatus::Cancelled;
                shard.ended_at_ms = Some(now);
                shard.elapsed_ms = Some(0);
                shard.error_summary =
                    Some(format!("Upstream dependency shard '{dep_id}' was cancelled."));
                transitioned.push(shard.clone());
                round_changed = true;
            }
        }
        if !round_changed {
            break;
        }
    }
    transitioned
}

pub(super) fn mark_worker_cancelling(worker: &mut PoolWorkerStatus, local: bool, tasks: &mut Vec<u64>) {
    // Never re-cancel released tasks or invent an allocation for a rejected enqueue.
    if matches!(worker.status.as_str(), "released" | "cancelled" | "submission_unconfirmed")
        || (worker.status == "failed" && worker.task_id.is_none())
    {
        return;
    }
    // Local workers finish their shard cleanup before their session is released.
    if let Some(task) = worker.task_id.filter(|_| !local) {
        tasks.push(task);
    }
    worker.status = "cancelling".into();
}

fn sync_fmr_release_receipts(entry: &PoolEntry) {
    let Some(map) = &entry.fmr_map else { return; };
    if !map.is_finalized() { return; }
    let Some(detail) = entry.inner.lock().ok().map(|guard| guard.detail()) else { return; };
    match map.sync_confirmed_releases(&detail) {
        Ok(()) if pool_releases_confirmed(&detail) => {
            if let Ok(mut guard) = entry.inner.lock() {
                if guard.checkpoint_receipts_reconcilable {
                    guard.release_receipts_synced = true;
                }
            }
        }
        Ok(()) => {}
        Err(error) => {
            tracing::warn!(pool_id = %detail.pool_id, %error, "FMR release receipt synchronization failed");
        }
    }
}

fn notify_shard_hook(entry: &PoolEntry, pool_id: &str, completed: &[PoolShardStatus]) {
    if let Some(hook) = &entry.on_shard_completed {
        for shard in completed {
            hook(pool_id, shard);
        }
    }
}

fn resolve_carried_artifacts(
    entry: &PoolEntry,
    output_dir: &Path,
    spec: &ResolvedShardSpec,
) -> Result<Vec<ResolvedStagedFile>, ShardExecError> {
    if spec.carry_artifacts_from.is_empty() {
        return Ok(Vec::new());
    }
    let source_metadata: Vec<(ResolvedCarrySpec, Option<PoolOutputFile>)> = {
        let guard = entry
            .inner
            .lock()
            .map_err(|_| ShardExecError::Transient("Pool registry mutex poisoned.".to_string()))?;
        let mut out = Vec::with_capacity(spec.carry_artifacts_from.len());
        for carry in &spec.carry_artifacts_from {
            let src_shard = guard.shards.get(carry.source_shard_idx).ok_or_else(|| {
                ShardExecError::Deterministic {
                    summary: format!(
                        "Carried artifact source shard '{}' does not exist.",
                        carry.source_shard_id
                    ),
                    details: format!(
                        "target_remote_name='{}', source_relative_path='{}'",
                        carry.target_remote_rel_path, carry.source_relative_path
                    ),
                }
            })?;
            if src_shard.status != ShardStatus::Completed {
                return Err(ShardExecError::Deterministic {
                    summary: format!(
                        "Upstream dependency shard '{}' is not completed.",
                        carry.source_shard_id
                    ),
                    details: format!("status={:?}", src_shard.status),
                });
            }
            let matched =
                find_carried_output_file(&src_shard.output_files, &carry.source_relative_path);
            out.push((carry.clone(), matched.cloned()));
        }
        out
    };

    let mut carried = Vec::with_capacity(source_metadata.len());
    for (carry, matched_opt) in source_metadata {
        let Some(matched) = matched_opt else {
            if carry.required {
                return Err(ShardExecError::Deterministic {
                    summary: format!(
                        "Required carried artifact '{}' from shard '{}' was not produced.",
                        carry.source_relative_path, carry.source_shard_id
                    ),
                    details: format!(
                        "Expected '{}' in completed outputs of '{}'.",
                        carry.source_relative_path, carry.source_shard_id
                    ),
                });
            }
            continue;
        };
        let expected_sha = matched.sha256.as_deref().ok_or_else(|| {
            ShardExecError::Deterministic {
                summary: format!(
                    "Carried artifact '{}' from shard '{}' lacks verified SHA-256 digest.",
                    matched.path, carry.source_shard_id
                ),
                details: "Refusing to transfer unverified inter-shard artifact.".to_string(),
            }
        })?;
        let canon_output_dir = fs::canonicalize(output_dir).map_err(|err| {
            ShardExecError::Deterministic {
                summary: format!(
                    "Pool output directory could not be canonicalized for carried artifact '{}'.",
                    matched.path
                ),
                details: err.to_string(),
            }
        })?;
        let disk_path = shard_output_dir(output_dir, &carry.source_shard_id).join(&matched.path);
        let rel_from_output = disk_path.strip_prefix(output_dir).map_err(|_| {
            ShardExecError::Deterministic {
                summary: format!(
                    "Carried artifact '{}' from shard '{}' escaped pool output directory.",
                    matched.path, carry.source_shard_id
                ),
                details: "strip_prefix(output_dir) failed".to_string(),
            }
        })?;
        let mut cursor = output_dir.to_path_buf();
        for comp in rel_from_output.components() {
            match comp {
                Component::Normal(seg) => {
                    cursor.push(seg);
                    if is_symlink(&cursor) {
                        return Err(ShardExecError::Deterministic {
                            summary: format!(
                                "Carried artifact '{}' from shard '{}' traverses a symbolic link (fail-closed).",
                                matched.path, carry.source_shard_id
                            ),
                            details: format!(
                                "symbolic link rejected at path segment '{}'",
                                seg.to_string_lossy()
                            ),
                        });
                    }
                }
                _ => {
                    return Err(ShardExecError::Deterministic {
                        summary: format!(
                            "Carried artifact '{}' from shard '{}' contains an unsafe path component.",
                            matched.path, carry.source_shard_id
                        ),
                        details: format!("unexpected component {:?}", comp),
                    });
                }
            }
        }
        let canon_disk_path = fs::canonicalize(&disk_path).map_err(|err| {
            ShardExecError::Deterministic {
                summary: format!(
                    "Could not canonicalize carried artifact '{}' from shard '{}'.",
                    matched.path, carry.source_shard_id
                ),
                details: err.to_string(),
            }
        })?;
        if !canon_disk_path.starts_with(&canon_output_dir) {
            return Err(ShardExecError::Deterministic {
                summary: format!(
                    "Carried artifact '{}' from shard '{}' resolved outside pool output directory (fail-closed).",
                    matched.path, carry.source_shard_id
                ),
                details: "canonical carried artifact path escaped pool output_dir".to_string(),
            });
        }
        let bytes = read_nofollow_bounded(&canon_disk_path, MAX_INPUT_FILE_BYTES).map_err(|err| {
            ShardExecError::Deterministic {
                summary: format!(
                    "Could not read carried artifact '{}' from shard '{}'.",
                    matched.path, carry.source_shard_id
                ),
                details: err.message,
            }
        })?;
        let actual_sha = sha256_hex(&bytes);
        if !actual_sha.eq_ignore_ascii_case(expected_sha) {
            return Err(ShardExecError::Deterministic {
                summary: format!(
                    "SHA-256 verification failed for carried artifact '{}' from shard '{}'.",
                    matched.path, carry.source_shard_id
                ),
                details: format!("expected {expected_sha}, computed {actual_sha}"),
            });
        }
        carried.push(ResolvedStagedFile {
            remote_rel_path: carry.target_remote_rel_path,
            target_dir: carry.target_dir,
            file_name: carry.target_file_name,
            bytes: Arc::new(bytes),
            sha256: actual_sha,
        });
    }
    Ok(carried)
}

pub fn is_valid_slurm_time_limit(raw: &str) -> bool {
    let trimmed = raw.trim();
    let hms_part = match trimmed.split_once('-') {
        Some((days, rest)) => {
            if days.is_empty() || days.len() > 3 || !days.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            rest
        }
        None => trimmed,
    };
    let parts: Vec<&str> = hms_part.split(':').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn infer_script_backend(source: &str) -> &'static str {
    let lower = source.to_ascii_lowercase();
    let compact: String = lower.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.contains("backend=\"fdm\"")
        || compact.contains("backend='fdm'")
        || compact.contains("engine(\"fdm\"")
        || compact.contains("engine('fdm'")
        || lower.contains("fdmgrid")
    {
        "fdm"
    } else {
        "fem"
    }
}

pub(super) fn sanitize_worker_label(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(36)
        .collect();
    if out.trim_matches('-').is_empty() {
        out = "fullmag-pool".to_string();
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn has_queued_shards(inner: &PoolInner) -> bool {
    inner.shards.iter().any(|s| s.status == ShardStatus::Queued)
}

fn has_running_shards(inner: &PoolInner) -> bool {
    inner.shards.iter().any(|s| s.status == ShardStatus::Running)
}

pub(super) fn pool_releases_confirmed(detail: &MicroLabPoolDetail) -> bool {
    detail.status.is_terminal()
        && detail.shards.iter().all(|shard| shard.status.is_terminal())
        && detail.workers.iter().all(|worker| match worker.status.as_str() {
            "released" | "cancelled" => true,
            "failed" => worker.task_id.is_none(),
            _ => false,
        })
}

// The journal can update release_unconfirmed receipts after publication.
fn checkpoint_can_reconcile(detail: &MicroLabPoolDetail) -> bool {
    detail.status.is_terminal()
        && detail.shards.iter().all(|shard| shard.status.is_terminal())
        && detail.workers.iter().all(|worker| match worker.status.as_str() {
            "released" | "cancelled" => true,
            "release_unconfirmed" => worker.task_id.is_some(),
            "failed" => worker.task_id.is_none(),
            _ => false,
        })
}

fn pool_retention_ready(publication_complete: bool, detail: &MicroLabPoolDetail) -> bool {
    publication_complete && pool_releases_confirmed(detail)
}

fn pool_entry_prunable(entry: &PoolEntry, guard: &PoolInner) -> bool {
    // Terminal status can precede worker joins, local cleanup and publication.
    if !guard.publication_complete || !guard.status.is_terminal() {
        return false;
    }
    let detail = guard.detail();
    if !pool_retention_ready(guard.publication_complete, &detail) {
        return false;
    }
    // Never take a journal write lock while holding the pool registry lock.
    // The publication path records successful receipt synchronization.
    if let Some(map) = &entry.fmr_map {
        if !map.is_finalized() || !guard.release_receipts_synced {
            return false;
        }
    }
    true
}

fn prune_finished_pools(map: &mut HashMap<String, Arc<PoolEntry>>) {
    let mut terminal_ids: Vec<(u64, String)> = map
        .iter()
        .filter_map(|(id, entry)| {
            let guard = entry.inner.lock().ok()?;
            pool_entry_prunable(entry, &guard).then_some((guard.updated_at_ms, id.clone()))
        })
        .collect();
    terminal_ids.sort_by_key(|(ts, _)| *ts);
    for (_, id) in terminal_ids.into_iter().take(32) {
        map.remove(&id);
    }
}

pub(super) fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn has_parent_dir(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

pub(super) fn read_nofollow_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, ApiError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).map_err(|_| {
        fs_confinement_error("Input file could not be opened safely (symlink or permission denied).")
    })?;
    let meta = file.metadata().map_err(|_| {
        fs_confinement_error("Input file metadata could not be read.")
    })?;
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        return Err(invalid_pool_request(
            "Staged input path is not a regular file or exceeds 128 MiB.",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| fs_confinement_error("Failed reading staged input file."))?;
    if buf.len() > max_bytes {
        return Err(invalid_pool_request("Staged input file exceeds 128 MiB."));
    }
    Ok(buf)
}

/// Keep an open handle to the private file until the verified stream commits.
/// Both the shared runner and the project queue split the writer from the
/// rename operation. Neither should have to remember a separate ACL step.
pub(super) struct ResultTransfer(fs::File, PendingResult);

impl ResultTransfer {
    pub(super) fn into_parts(self) -> (fs::File, PendingResult) {
        (self.0, self.1)
    }
}

pub(super) struct PendingResult(tempfile::NamedTempFile);

impl PendingResult {
    pub(super) fn persist(self, target: PathBuf) -> Result<fs::File, tempfile::PersistError> {
        self.persist_with(target, super::result_access::publish)
    }

    fn persist_with(
        self,
        target: PathBuf,
        admit: impl FnOnce(&fs::File) -> std::io::Result<()>,
    ) -> Result<fs::File, tempfile::PersistError> {
        let pending = self.0;
        // Never follow a replacement path or grant access to a different file.
        // Leave an unrecognized entry alone, even when the error is dropped.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let same_file = pending.as_file().metadata().and_then(|fd| {
                let entry = fs::symlink_metadata(pending.path())?;
                if !entry.is_file() || (entry.dev(), entry.ino()) != (fd.dev(), fd.ino()) {
                    return Err(std::io::Error::other("Result transfer file was replaced"));
                }
                Ok(())
            });
            if let Err(error) = same_file {
                let mut pending = pending;
                pending.disable_cleanup(true);
                return Err(tempfile::PersistError { error, file: pending });
            }
        }
        let file = pending.as_file();
        if let Err(error) = admit(file).and_then(|()| file.sync_all()) {
            return Err(tempfile::PersistError { error, file: pending });
        }
        pending.persist(target)
    }
}

pub(super) fn prepare_output_file(
    dest_dir: &Path,
    file_name: &str,
) -> std::io::Result<(ResultTransfer, PathBuf)> {
    let (pending, target) = prepare_transfer_file(dest_dir, file_name)?;
    let writer = pending.as_file().try_clone()?;
    Ok((ResultTransfer(writer, PendingResult(pending)), target))
}

fn prepare_transfer_file(
    dest_dir: &Path,
    file_name: &str,
) -> std::io::Result<(tempfile::NamedTempFile, PathBuf)> {
    if !matches!(Path::new(file_name).components().collect::<Vec<_>>().as_slice(),
                 [Component::Normal(n)] if *n == file_name) {
        return Err(std::io::Error::other("expected a single output file name"));
    }
    for ancestor in dest_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        if fs::symlink_metadata(ancestor).is_ok() && is_symlink(ancestor) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "output directory ancestor is a symlink",
            ));
        }
    }
    fs::create_dir_all(dest_dir)?;
    let target = dest_dir.join(file_name);
    if fs::symlink_metadata(&target).is_ok() && is_symlink(&target) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "target output file is a symlink",
        ));
    }
    Ok((tempfile::Builder::new().prefix(".fullmag-transfer-").tempfile_in(dest_dir)?, target))
}

fn sync_output_directory(directory: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    fs::File::open(directory)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

pub(super) fn write_confined_output_atomic(
    dest_dir: &Path,
    file_name: &str,
    contents: &[u8],
) -> std::io::Result<()> {
    persist_atomic(dest_dir, file_name, contents, false)
}

/// Only for user-facing results. Coordinator state stays private.
pub(super) fn write_result_atomic(
    dest_dir: &Path,
    file_name: &str,
    contents: &[u8],
) -> std::io::Result<()> {
    persist_atomic(dest_dir, file_name, contents, true)
}

fn persist_atomic(
    dest_dir: &Path,
    file_name: &str,
    contents: &[u8],
    user_result: bool,
) -> std::io::Result<()> {
    let (mut file, target) = prepare_transfer_file(dest_dir, file_name)?;
    file.write_all(contents)?;
    if user_result {
        super::result_access::publish(file.as_file())?;
    }
    file.as_file().sync_all()?;
    file.persist(target).map_err(|e| e.error)?;
    sync_output_directory(dest_dir)
}

fn fs_confinement_error(message: &'static str) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::FORBIDDEN,
        "microlab_pool_path_forbidden",
        message,
    )
}

fn invalid_pool_request(message: &'static str) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_REQUEST,
        "microlab_pool_request_invalid",
        message,
    )
}

fn pool_dag_invalid(message: String) -> ApiError {
    ApiError::with_status_and_code(StatusCode::BAD_REQUEST, "microlab_pool_dag_invalid", message)
}

fn pool_not_found_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::NOT_FOUND,
        "microlab_pool_not_found",
        "The requested MicroLab pool does not exist.",
    )
}

fn pool_registry_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "microlab_pool_registry_unavailable",
        "Fullmag cannot access the MicroLab pool registry right now.",
    )
}

pub(super) fn routes<S>(manager: Arc<PoolManager>) -> (MethodRouter<S>, MethodRouter<S>, MethodRouter<S>)
where
    S: Clone + Send + Sync + 'static,
{
    let collection = get(list_pools_handler)
        .post(create_pool_handler)
        .route_layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .route_layer(Extension(manager.clone()))
        .route_layer(axum::middleware::from_fn(no_store));

    let detail = get(get_pool_handler)
        .route_layer(Extension(manager.clone()))
        .route_layer(axum::middleware::from_fn(no_store));

    let control = post(control_pool_handler)
        .route_layer(DefaultBodyLimit::max(16 * 1024))
        .route_layer(Extension(manager))
        .route_layer(axum::middleware::from_fn(no_store));

    (collection, detail, control)
}

async fn list_pools_handler(
    Extension(manager): Extension<Arc<PoolManager>>,
    headers: HeaderMap,
) -> Result<Json<ListPoolsResponse>, ApiError> {
    manager.list_pools(&headers).await.map(Json)
}

async fn create_pool_handler(
    Extension(manager): Extension<Arc<PoolManager>>,
    headers: HeaderMap,
    Json(req): Json<CreatePoolRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let created = manager.create_pool(&headers, req).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn get_pool_handler(
    Extension(manager): Extension<Arc<PoolManager>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
) -> Result<Json<MicroLabPoolDetail>, ApiError> {
    manager.get_pool(&headers, &pool_id).await.map(Json)
}

async fn control_pool_handler(
    Extension(manager): Extension<Arc<PoolManager>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
    Json(req): Json<PoolControlRequest>,
) -> Result<Json<MicroLabPoolDetail>, ApiError> {
    manager
        .control_pool(&headers, &pool_id, req.action)
        .await
        .map(Json)
}

#[cfg(test)]
mod tests {
    use super::super::{MicroLabAuthenticator, MicroLabUser, UpstreamError, UpstreamToken, SESSION_HEADER};
    use super::*;

    #[tokio::test]
    async fn sweep_session_cannot_switch_owners_or_reuse_a_signed_out_handle() {
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockPoolAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let manager = PoolManager::new(sessions.clone());
        let mut headers = HeaderMap::new();
        assert!(manager.sweep_session(TEST_USER_ID, &headers).is_none());
        headers.insert(SESSION_HEADER, login.session_handle.parse().unwrap());
        assert!(manager.sweep_session(TEST_USER_ID + 1, &headers).is_none());
        let (handle, token) = manager.sweep_session(TEST_USER_ID, &headers).unwrap();
        assert_eq!(handle, login.session_handle);
        assert_eq!(token, "mock-pool-access-token");
        sessions.sign_out(&handle).unwrap();
        assert!(manager.sweep_session(TEST_USER_ID, &headers).is_none());
    }

    #[test]
    fn remote_fmr_requires_explicit_portable_handoff_readiness() {
        let missing = serde_json::json!({});
        let disabled = serde_json::json!({"portable_fem_relax_handoff_ready": false});
        let ready = serde_json::json!({"portable_fem_relax_handoff_ready": true});
        assert!(validate_remote_fmr_handoff_readiness(false, true, &missing).is_err());
        assert!(validate_remote_fmr_handoff_readiness(false, true, &disabled).is_err());
        assert!(validate_remote_fmr_handoff_readiness(false, true, &ready).is_ok());
        assert!(validate_remote_fmr_handoff_readiness(true, true, &missing).is_ok());
        assert!(validate_remote_fmr_handoff_readiness(false, false, &missing).is_ok());
    }

    #[test]
    fn worker_negotiation_uses_create_resolution_and_binds_the_exact_session() {
        let create = serde_json::json!({
            "session_id":"session-1",
            "status":{"effective_execution":{"backend":"fem","device":"gpu","precision":"double"},"fallback":null}
        });
        let status = serde_json::json!({
            "session":{"session_id":"session-1","session_epoch":"7","request_scope_epoch":"instance:7"},
            "solver":{"state":"idle"}
        });
        let (execution, fallback) = worker_execution_resolution(&create, &status).unwrap();
        assert_eq!(execution["device"], "gpu");
        verify_gpu_execution_provenance(&execution, Some(&fallback), "test").unwrap();
        let scope = worker_scope_from_status(&status, "session-1").unwrap();
        assert_eq!(scope, "session=session-1&epoch=7&request_scope_epoch=instance%3A7");
        assert!(worker_scope_from_status(&status, "other-session").is_err());
        assert!(worker_scope_from_status(&serde_json::json!({}), "session-1").is_err());

        let legacy = serde_json::json!({"effective_execution":{"device":"gpu"},"fallback":null});
        assert_eq!(worker_execution_resolution(&serde_json::json!({"session_id":"s1"}), &legacy).unwrap().0["device"], "gpu");
        let fallback_create = serde_json::json!({
            "status":{"effective_execution":{"device":"gpu"},"fallback":"CPU fallback occurred"}
        });
        let (execution, fallback) = worker_execution_resolution(&fallback_create, &status).unwrap();
        assert!(verify_gpu_execution_provenance(&execution, Some(&fallback), "test").is_err());
        let conflicting = serde_json::json!({"effective_execution":{"device":"cpu"}});
        assert!(worker_execution_resolution(&create, &conflicting).is_err());
    }
    use axum::{
        body::{to_bytes, Body},
        extract::{Multipart, Query, State as AxumState},
        http::Request,
        Router,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use tower::ServiceExt;

    const TEST_CLI_TOKEN: &str = "A_valid_cli_token-123";
    const TEST_USER_ID: i64 = 17;

    #[test]
    fn pool_retention_waits_for_publication_and_confirmed_worker_release() {
        let mut detail: MicroLabPoolDetail = serde_json::from_value(serde_json::json!({
            "pool_id":"p","name":"test","status":"cancelled","project_id":44,
            "partition":"proxima-cpu","requested_device":"cpu","failure_policy":"continue_independent",
            "max_workers":1,"num_cpus":10,"memory_gb":24,"time_limit":"01:00:00",
            "total_tasks":0,"completed_tasks":0,"running_tasks":0,"failed_tasks":0,
            "queued_tasks":0,"output_directory":"/results","shards":[],
            "workers":[{"slot":0,"task_id":17,"status":"released"}],
            "created_at_ms":1,"updated_at_ms":2
        })).unwrap();
        assert!(pool_retention_ready(true, &detail));
        assert!(checkpoint_can_reconcile(&detail));
        assert!(!pool_retention_ready(false, &detail));
        for status in ["running", "cancelling", "release_unconfirmed", "submission_unconfirmed", "failed"] {
            detail.workers[0].status = status.into();
            assert!(!pool_retention_ready(true, &detail), "{status}");
        }
        detail.workers[0].status = "release_unconfirmed".into();
        assert!(checkpoint_can_reconcile(&detail));
        detail.workers[0].status = "cancelling".into();
        assert!(!checkpoint_can_reconcile(&detail));
        detail.workers[0].status = "failed".into();
        detail.workers[0].task_id = None;
        assert!(pool_retention_ready(true, &detail)); // Failed before acquiring a task.
        let mut tasks = Vec::new();
        mark_worker_cancelling(&mut detail.workers[0], false, &mut tasks);
        assert!(tasks.is_empty());
        assert!(pool_retention_ready(true, &detail));
        detail.workers[0].task_id = Some(17);
        detail.workers[0].status = "released".into();
        mark_worker_cancelling(&mut detail.workers[0], false, &mut tasks);
        assert!(tasks.is_empty());
        detail.workers[0].task_id = None;
        detail.workers[0].status = "submission_unconfirmed".into();
        assert!(!pool_retention_ready(true, &detail));
        detail.workers[0].status = "cancelled".into();
        detail.status = PoolStatus::Running;
        assert!(!pool_retention_ready(true, &detail));
    }

    #[test]
    fn pcss_resource_minimum_accepts_the_boundary_and_rejects_smaller_requests() {
        assert!(meets_pcss_resource_minimum(10, 24));
        assert!(meets_pcss_resource_minimum(256, 2048));
        assert!(!meets_pcss_resource_minimum(9, 24));
        assert!(!meets_pcss_resource_minimum(10, 23));
        assert!(!meets_pcss_resource_minimum(0, 0));
    }

    #[test]
    fn result_transfer_keeps_the_old_target_until_access_is_granted() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let target = dir.join("field");
        fs::write(&target, b"old").unwrap();
        let (output, path) = prepare_output_file(dir, "field").unwrap();
        let (mut writer, pending) = output.into_parts();
        writer.write_all(b"new").unwrap();
        drop(writer);
        let err = pending.persist_with(path, |file| {
            assert_eq!(file.metadata()?.len(), 3);
            assert_eq!(fs::read(&target)?, b"old");
            Err(std::io::ErrorKind::PermissionDenied.into())
        }).unwrap_err();
        assert_eq!(err.error.kind(), std::io::ErrorKind::PermissionDenied);
        drop(err);
        assert_eq!(fs::read(target).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn result_transfer_does_not_publish_a_replaced_temporary_path() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let (output, path) = prepare_output_file(dir, "field").unwrap();
        let (mut writer, pending) = output.into_parts();
        writer.write_all(b"real").unwrap();
        drop(writer);
        let staging = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
        fs::remove_file(&staging).unwrap();
        fs::write(&staging, b"replacement").unwrap();
        assert!(pending.persist(path.clone()).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(staging).unwrap(), b"replacement");
    }

    #[tokio::test]
    async fn artifact_stream_verifies_length_and_digest_before_atomic_publish() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let target = dir.join("data");
        fs::write(&target, b"old").unwrap();
        for (size, hash) in [(2, None), (6, None), (3, Some("bad"))] {
            let response = axum::http::Response::new("new").into();
            assert!(persist_worker_download(response, dir, "data", size, hash).await.is_err());
            assert_eq!(fs::read(&target).unwrap(), b"old");
            assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        }
        let response = axum::http::Response::new("new").into();
        let actual = persist_worker_download(response, dir, "data", 3, Some(&sha256_hex(b"new"))).await.unwrap();
        assert_eq!(actual, sha256_hex(b"new"));
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(prepare_output_file(dir, "../escape").is_err());
    }

    #[tokio::test]
    async fn multipart_download_verifies_boundaries_before_replacing_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("precious.bin");
        fs::write(&target, b"old").unwrap();
        for (middle, ok) in [("", false), ("defg", false), ("dxf", false), ("def", true)] {
            let hash = sha256_hex(b"abcdefgh");
            let result = persist_download_parts(
                temp.path(), "precious.bin", 8, Some(&hash), 3,
                |offset| async move {
                    let part = match offset {
                        0 => "abc",
                        3 => middle,
                        6 => "gh",
                        _ => panic!("unexpected offset: {offset}"),
                    };
                    Ok(axum::http::Response::new(part).into())
                },
            ).await;
            assert_eq!(result.is_ok(), ok);
            assert_eq!(
                fs::read(&target).unwrap(),
                if ok { b"abcdefgh".as_slice() } else { b"old".as_slice() }
            );
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        }
    }

    #[tokio::test]
    async fn bare_proxy_500_is_retryable_only_for_remote_session_start_or_status_read() {
        for (stage, body, retry) in [
            (REMOTE_SESSION_CREATE, "Internal Server Error", true),
            (REMOTE_COMMAND_READ, "Internal Server Error", true),
            (REMOTE_SESSION_CREATE, r#"{"message":"Internal Server Error"}"#, false),
            ("session create", "Internal Server Error", false),
            ("solve", "Internal Server Error", false),
        ] {
            let response = axum::http::Response::builder().status(500).body(body).unwrap();
            let failure = classify_http_failure(response.into(), stage).await;
            assert_eq!(matches!(failure, ShardExecError::Transient(_)), retry);
        }
    }

    #[tokio::test]
    async fn artifact_tree_retains_all_chunks_beyond_old_file_and_depth_limits() {
        let dir = tempfile::tempdir().unwrap();
        let app = Router::new()
            .route("/v2/sessions/current/files", get(|Query(q): Query<HashMap<String, String>>| async move {
                let parent = q.get("path").map(String::as_str).unwrap_or("");
                let entries = if parent == "run.zarr/a/b/c/d/e" {
                    (0..513).map(|i| serde_json::json!({
                        "relative_path": format!("{parent}/{i}"), "size_bytes": 1, "kind": "file",
                    })).collect::<Vec<_>>()
                } else {
                    let child = ["run.zarr", "run.zarr/a", "run.zarr/a/b", "run.zarr/a/b/c", "run.zarr/a/b/c/d", "run.zarr/a/b/c/d/e"]
                        .into_iter().find(|p| output_path_parts(p).unwrap().0 == parent).unwrap();
                    vec![serde_json::json!({"relative_path":child, "size_bytes":null, "kind":"dir"})]
                };
                Json(serde_json::json!({"entries": entries}))
            }))
            .route("/v2/sessions/current/files/download", get(|| async { "x" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let result = collect_worker_outputs(
            &reqwest::Client::builder().no_proxy().build().unwrap(), &base, "test",
            &mut None, &HashSet::new(), dir.path(),
        ).await.unwrap();
        server.abort();
        assert_eq!(result.len(), 513);
        assert_eq!(fs::read(dir.path().join("run.zarr/a/b/c/d/e/512")).unwrap(), b"x");
        for bad in ["../out", "a//b", "/abs", "C:/file", ".fullmag/hidden"] {
            assert!(output_path_parts(bad).is_err());
        }
    }

    #[test]
    fn delayed_release_requires_a_unique_terminal_project_worker() {
        let row = serde_json::json!({"id": 7909, "project_id": 26, "status": "CANCELLED"});
        let mut worker = PoolWorkerStatus {
            slot: 1, task_id: Some(7909), status: "release_unconfirmed".into(),
            current_shard_id: None, last_error: Some("release not confirmed".into()),
        };
        for rows in [
            serde_json::json!([]),
            serde_json::json!([row, row]),
            serde_json::json!([{"id":7909,"project_id":26,"status":"RUNNING"}]),
            serde_json::json!([{"id":7910,"project_id":26,"status":"CANCELLED"}]),
            serde_json::json!([{"id":7909,"project_id":27,"status":"CANCELLED"}]),
        ] {
            assert!(!apply_release_receipt(&mut worker, 26, rows.as_array().unwrap()));
            assert!(worker.last_error.is_some());
        }
        assert!(apply_release_receipt(&mut worker, 26, &[row.clone()]));
        assert_eq!(worker.status, "released");
        assert_eq!(worker.last_error, None);
        worker.status = "cancelling".into();
        assert!(!apply_release_receipt(&mut worker, 26, &[row]));
    }

    #[test]
    fn release_requires_a_terminal_result_from_the_signed_bridge() {
        let reply = |status, cancelled| serde_json::json!({"operation":"cancel","status":status,"cancelled":cancelled});
        assert_eq!(cancellation_confirmed(&reply("CANCELLED", true)), Some(true));
        assert_eq!(cancellation_confirmed(&reply("CANCELLED", false)), None);
        assert_eq!(cancellation_confirmed(&reply("cancellation_requested", false)), Some(false));
        assert_eq!(cancellation_confirmed(&reply("RUNNING", true)), None);
        assert_eq!(cancellation_confirmed(&serde_json::json!({})), None);
    }

    #[test]
    fn worker_receipt_requires_one_valid_id_or_an_explicit_empty_lookup() {
        let reply = |ids| serde_json::json!({"operation":"resolve_engine","ids":ids});
        assert_eq!(admission_receipt(&reply(vec![7]), "resolve_engine").unwrap(), Some(7));
        assert_eq!(admission_receipt(&reply(vec![]), "resolve_engine").unwrap(), None);
        for ids in [vec![0], vec![7,8]] {
            assert!(admission_receipt(&reply(ids), "resolve_engine").is_err());
        }
        assert!(admission_receipt(&reply(vec![7]), "enqueue").is_err());
        assert!(admission_receipt(&serde_json::json!({"operation":"enqueue","ids":[]}), "enqueue").is_err());
    }

    #[test]
    fn interactive_worker_enqueue_preserves_uuid_and_has_no_headless_scripts() {
        let id = Uuid::new_v4();
        for (partition, wire_name) in [
            (Partition::Proxima, "proxima"),
            (Partition::ProximaCpu, "proxima-cpu"),
            (Partition::Standard, "standard"),
        ] {
            let body = worker_enqueue_body(true, Some(1), "test-engine", partition, 8, 32, "01:00:00", id);
            assert_eq!(body["workspace"], "temporary");
            let personal = worker_enqueue_body(true, None, "personal", partition, 8, 32, "01:00:00", id);
            assert_eq!(personal["workspace"], "temporary");
            assert_eq!(personal.get("project_id"), Some(&serde_json::Value::Null));
            let ordinary = worker_enqueue_body(false, Some(1), "pool", partition, 8, 32, "01:00:00", id);
            assert!(ordinary.get("workspace").is_none());
            assert_eq!(body["operation"], "enqueue");
            assert_eq!(body["mode"], "remote-controlled");
            assert_eq!(body["partition"], wire_name);
            assert_eq!(body["scripts"], serde_json::json!([]));
            assert_eq!(Uuid::parse_str(body["request_id"].as_str().unwrap()).unwrap(), id);
        }
    }

    struct MockPoolAuth;

    impl MicroLabAuthenticator for MockPoolAuth {
        fn cli_login<'a>(
            &'a self,
            _cli_token: &'a str,
        ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>> {
            Box::pin(async {
                Ok(UpstreamToken {
                    access_token: "mock-pool-access-token".to_string(),
                    expires_at_ms: unix_time_ms() + 120_000,
                })
            })
        }

        fn current_user<'a>(
            &'a self,
            _access_token: &'a str,
        ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>> {
            Box::pin(async {
                Ok(MicroLabUser {
                    id: TEST_USER_ID,
                    username: "researcher".to_string(),
                    is_active: true,
                    requires_two_fa_setup: false,
                })
            })
        }

        fn active_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            _skip: usize,
            _limit: usize,
        ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::Unavailable) })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::Unavailable) })
        }
    }

    #[derive(Default)]
    struct MockWorkerSessionState {
        device: String,
        files: HashMap<String, Vec<u8>>,
        applied_script: String,
        solve_failed: Option<String>,
        hold_solve: bool,
    }

    struct MockRemoteWorkerServerState {
        expected_bearer: String,
        inject_transient_503_once: AtomicBool,
        hold_solve_mode: AtomicBool,
        solve_hold_notify: Notify,
        uploaded_file_names: Mutex<Vec<String>>,
        session: Mutex<MockWorkerSessionState>,
    }

    async fn spawn_mock_worker_http_server(
        expected_bearer: &str,
    ) -> (String, Arc<MockRemoteWorkerServerState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(MockRemoteWorkerServerState {
            expected_bearer: expected_bearer.to_owned(),
            inject_transient_503_once: AtomicBool::new(false),
            hold_solve_mode: AtomicBool::new(false),
            solve_hold_notify: Notify::new(),
            uploaded_file_names: Mutex::default(),
            session: Mutex::default(),
        });

        let check_auth = |headers: &HeaderMap, expected: &str| -> Result<(), StatusCode> {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth == format!("Bearer {expected}") {
                Ok(())
            } else {
                Err(StatusCode::UNAUTHORIZED)
            }
        };

        let router = Router::new()
            .route(
                "/v2/sessions",
                post({
                    let check_auth = check_auth;
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap,
                          Json(body): Json<serde_json::Value>| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        if st.inject_transient_503_once.swap(false, Ordering::SeqCst) {
                            return Err(StatusCode::SERVICE_UNAVAILABLE);
                        }
                        let mut sess = st.session.lock().unwrap();
                        sess.device = body["device"].as_str().unwrap_or("cpu").to_owned();
                        sess.files.clear();
                        sess.applied_script.clear();
                        sess.solve_failed = None;
                        sess.hold_solve = false;
                        Ok::<_, StatusCode>((
                            StatusCode::CREATED,
                            [(SESSION_SCOPE_HEADER, "session=s1&epoch=1&request_scope_epoch=1")],
                            Json(serde_json::json!({"session_id": "s1"})),
                        ))
                    }
                }),
            )
            .route(
                "/v2/sessions/current/status",
                get(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        let dev = st.session.lock().unwrap().device.clone();
                        let eff_dev = if dev == "auto" { "gpu".to_string() } else { dev.clone() };
                        Ok::<_, StatusCode>(Json(serde_json::json!({
                            "requested_execution": {"backend": "fem", "device": dev, "precision": "double"},
                            "effective_execution": {"backend": "fem", "device": eff_dev, "precision": "double"},
                            "fallback": null
                        })))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/files/upload",
                post(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap,
                          mut multipart: Multipart| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        let mut target_dir = String::new();
                        let mut uploaded = Vec::new();
                        while let Some(field) = multipart.next_field().await.unwrap() {
                            let name = field.name().unwrap_or("").to_owned();
                            if name == "target_dir" {
                                target_dir = field.text().await.unwrap();
                            } else if name == "file" {
                                let fname = field.file_name().unwrap().to_owned();
                                let data = field.bytes().await.unwrap().to_vec();
                                let sha = sha256_hex(&data);
                                let rel = if target_dir.is_empty() {
                                    fname.clone()
                                } else {
                                    format!("{target_dir}/{fname}")
                                };
                                st.uploaded_file_names.lock().unwrap().push(rel.clone());
                                st.session
                                    .lock()
                                    .unwrap()
                                    .files
                                    .insert(rel.clone(), data.clone());
                                uploaded.push(serde_json::json!({
                                    "relative_path": rel,
                                    "absolute_path": format!("/worker-session/{rel}"),
                                    "name": fname,
                                    "size_bytes": data.len(),
                                    "sha256": sha,
                                    "kind": "file",
                                    "invalidated_bound_script": false
                                }));
                            }
                        }
                        Ok::<_, StatusCode>((
                            StatusCode::CREATED,
                            Json(serde_json::json!({
                                "session_id": "s1",
                                "session_dir": "/worker-session",
                                "uploaded": uploaded,
                                "session_files_revision": 1
                            })),
                        ))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/model/script/bind",
                post(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        Ok::<_, StatusCode>(Json(serde_json::json!({
                            "script_binding_id": "bind-1",
                            "binding_revision": 1,
                            "script_revision": 1
                        })))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/model/script/apply",
                post(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap,
                          Json(body): Json<serde_json::Value>| async move {
                        if let Err(code) = check_auth(&headers, &st.expected_bearer) {
                            return code.into_response();
                        }
                        let src = body["source"].as_str().unwrap_or("").to_owned();
                        if src.contains("RAISE_BUDGET_EXHAUSTED") {
                            return (
                                StatusCode::UNPROCESSABLE_ENTITY,
                                Json(serde_json::json!({
                                    "message": "RelaxHandoffBudgetExhausted: equilibrium did not converge"
                                })),
                            )
                                .into_response();
                        }
                        st.session.lock().unwrap().applied_script = src;
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "scene_revision": 1,
                                "script_revision": 1,
                                "script_binding_id": "bind-1",
                                "binding_revision": 1,
                                "source_sha256": body["consent"]["script_sha256"]
                            })),
                        )
                            .into_response()
                    },
                ),
            )
            .route(
                "/v2/sessions/current/simulation/commands",
                post(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap,
                          Json(body): Json<serde_json::Value>| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        if body["kind"] == "stop" {
                            st.hold_solve_mode.store(false, Ordering::SeqCst);
                            st.solve_hold_notify.notify_waiters();
                            return Ok::<_, StatusCode>(Json(serde_json::json!({
                                "accepted": true,
                                "command_id": "cmd-stop"
                            })));
                        }
                        {
                            let mut sess = st.session.lock().unwrap();
                            if sess.applied_script.contains("FAIL_SOLVE") {
                                sess.solve_failed = Some(
                                    "EigenSolverError: ARPACK shift-invert breakdown".to_string(),
                                );
                            } else if st.hold_solve_mode.load(Ordering::SeqCst) {
                                sess.hold_solve = true;
                            } else {
                                let has_relaxed = sess.files.contains_key("relaxed_state.zarr.zip");
                                let out = serde_json::to_vec(&serde_json::json!({
                                    "frequencies_ghz": [4.25, 6.80],
                                    "used_relaxed_handoff": has_relaxed,
                                    "script": sess.applied_script,
                                }))
                                .unwrap();
                                sess.files
                                    .insert("eigen_spectrum.json".to_string(), out);
                            }
                        }
                        Ok(Json(serde_json::json!({
                            "accepted": true,
                            "command_id": "cmd-1"
                        })))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/simulation/commands/:command_id",
                get(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        let (failed, holding, dev) = {
                            let sess = st.session.lock().unwrap();
                            (
                                sess.solve_failed.clone(),
                                sess.hold_solve && st.hold_solve_mode.load(Ordering::SeqCst),
                                sess.device.clone(),
                            )
                        };
                        if holding {
                            return Ok::<_, StatusCode>(Json(serde_json::json!({
                                "command_id": "cmd-1",
                                "status": "running"
                            })));
                        }
                        if let Some(err) = failed {
                            return Ok(Json(serde_json::json!({
                                "command_id": "cmd-1",
                                "status": "failed",
                                "error": err
                            })));
                        }
                        let resolved_dev = if dev == "auto" { "gpu" } else { dev.as_str() };
                        Ok(Json(serde_json::json!({
                            "command_id": "cmd-1",
                            "status": "completed",
                            "requested_execution": {"backend": "fem", "device": dev},
                            "resolved_execution": {"backend": "fem", "device": resolved_dev}
                        })))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/files",
                get(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        let sess = st.session.lock().unwrap();
                        let entries: Vec<serde_json::Value> = sess
                            .files
                            .iter()
                            .map(|(rel, bytes)| {
                                serde_json::json!({
                                    "name": rel.rsplit('/').next().unwrap_or(rel),
                                    "relative_path": rel,
                                    "absolute_path": format!("/worker-session/{rel}"),
                                    "kind": "file",
                                    "size_bytes": bytes.len(),
                                    "readable": true,
                                    "writable": true
                                })
                            })
                            .collect();
                        Ok::<_, StatusCode>(Json(serde_json::json!({
                            "session_id": "s1",
                            "session_dir": "/worker-session",
                            "current_rel_path": "",
                            "parent_rel_path": null,
                            "entries": entries,
                            "total_bytes": 0,
                            "max_upload_bytes": 104857600,
                            "session_files_revision": 2
                        })))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/files/download",
                get(
                    move |AxumState(st): AxumState<Arc<MockRemoteWorkerServerState>>,
                          headers: HeaderMap,
                          Query(q): Query<HashMap<String, String>>| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        let path = q.get("path").cloned().unwrap_or_default();
                        let bytes = st
                            .session
                            .lock()
                            .unwrap()
                            .files
                            .get(&path)
                            .cloned()
                            .ok_or(StatusCode::NOT_FOUND)?;
                        Ok::<_, StatusCode>((
                            [(header::CONTENT_TYPE, "application/octet-stream")],
                            bytes,
                        ))
                    },
                ),
            )
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (format!("http://{addr}"), state, handle)
    }

    struct MockControlDriver {
        next_task_id: AtomicU64,
        workers: Mutex<HashMap<u64, (String, String, usize)>>, // task_id -> (base_url, token, polls_until_ready)
        connect_calls: AtomicUsize,
        cancelled_tasks: Mutex<Vec<u64>>,
        http_client: reqwest::Client,
        endpoints: Vec<(String, String, usize)>,
    }

    impl MockControlDriver {
        fn new(endpoints: Vec<(String, String, usize)>) -> Self {
            Self {
                next_task_id: AtomicU64::new(1000),
                workers: Mutex::default(),
                connect_calls: AtomicUsize::new(0),
                cancelled_tasks: Mutex::default(),
                http_client: reqwest::Client::builder()
                    .no_proxy()
                    .redirect(Policy::none())
                    .build()
                    .unwrap(),
                endpoints,
            }
        }
    }

    impl PoolControlDriver for MockControlDriver {
        fn enqueue_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _project_id: Option<u64>,
            _name: &'a str,
            _partition: Partition,
            _num_cpus: u32,
            _memory_gb: u32,
            _time_limit: &'a str,
            _request_id: Uuid,
        ) -> BoxFuture<'a, Result<u64, SubmissionError>> {
            Box::pin(async move {
                let idx = (self.next_task_id.fetch_add(1, Ordering::SeqCst) - 1000) as usize;
                let tid = 1001 + idx as u64;
                let slot_cfg = self.endpoints[idx % self.endpoints.len()].clone();
                self.workers.lock().unwrap().insert(tid, slot_cfg);
                Ok(tid)
            })
        }

        fn connect_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _username: &'a str,
            task_id: u64,
        ) -> BoxFuture<'a, Result<WorkerGrant, String>> {
            Box::pin(async move {
                self.connect_calls.fetch_add(1, Ordering::SeqCst);
                let mut guard = self.workers.lock().unwrap();
                let (url, token, remaining) = guard
                    .get_mut(&task_id)
                    .ok_or_else(|| "unknown worker task".to_string())?;
                if *remaining > 0 {
                    *remaining -= 1;
                    return Ok(WorkerGrant {
                        ready: false,
                        base_url: url.clone(),
                        token: String::new(),
                    });
                }
                Ok(WorkerGrant {
                    ready: true,
                    base_url: url.clone(),
                    token: token.clone(),
                })
            })
        }

        fn cancel_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _user_id: i64,
            task_id: u64,
        ) -> BoxFuture<'a, Result<(), String>> {
            Box::pin(async move {
                self.cancelled_tasks.lock().unwrap().push(task_id);
                Ok(())
            })
        }

        fn worker_http_client(&self) -> Result<&reqwest::Client, String> {
            Ok(&self.http_client)
        }

        fn validate_worker_url(&self, base_url: &str, _username: &str, _task_id: u64) -> bool {
            base_url.starts_with("http://127.0.0.1:")
        }
    }

    fn fast_test_timings() -> PoolTimingConfig {
        PoolTimingConfig {
            connect_poll_interval: Duration::from_millis(10),
            max_connect_polls: 100,
            command_initial_poll: Duration::from_millis(10),
            command_max_poll: Duration::from_millis(40),
            max_command_polls: 200,
        }
    }

    #[tokio::test]
    async fn rejects_gpu_device_on_cpu_partition_and_unconfined_paths_fail_closed() {
        let temp = tempfile::tempdir().unwrap();
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockPoolAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let driver = Arc::new(MockControlDriver::new(Vec::new()));
        let manager = Arc::new(PoolManager::with_test_dependencies(
            sessions,
            driver,
            PoolFsPolicy::for_tests(vec![temp.path().to_path_buf()]),
            fast_test_timings(),
        ));
        let (col, det, ctl) = routes(manager);
        let app = Router::new()
            .route("/pools", col)
            .route("/pools/:pool_id", det)
            .route("/pools/:pool_id/control", ctl);

        // 1) GPU requested on proxima-cpu must fail closed with 400 microlab_gpu_partition_required!
        let gpu_mismatch = app
            .clone()
            .oneshot(
                Request::post("/pools")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "eigensolve-gpu-sweep",
                            "project_id": 44,
                            "partition": "proxima-cpu",
                            "max_workers": 2,
                            "num_cpus": 10,
                            "memory_gb": 32,
                            "time_limit": "01:00:00",
                            "requested_device": "gpu",
                            "tasks": [{
                                "shard_id": "b_000",
                                "label": "B = 0 mT",
                                "script_source": "import fullmag as fm\n"
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gpu_mismatch.status(), StatusCode::BAD_REQUEST);
        let err_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(gpu_mismatch.into_body(), 4096).await.unwrap())
                .unwrap();
        assert_eq!(err_json["code"], "microlab_gpu_partition_required");

        // 2) Path outside permitted user storage root must fail closed with 403!
        let unconfined = app
            .oneshot(
                Request::post("/pools")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "escape-attempt",
                            "project_id": 44,
                            "partition": "proxima",
                            "max_workers": 1,
                            "num_cpus": 10,
                            "memory_gb": 24,
                            "time_limit": "01:00:00",
                            "requested_device": "gpu",
                            "output_directory": "/tmp/unconfined-outside-root",
                            "tasks": [{
                                "shard_id": "b_000",
                                "label": "B = 0 mT",
                                "script_source": "import fullmag as fm\n"
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unconfined.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn work_steals_across_parallel_workers_uploads_relaxed_state_recovers_503_and_releases_slurm() {
        let temp = tempfile::tempdir().unwrap();
        let relaxed_path = temp.path().join("relaxed_eq.zarr.zip");
        fs::write(&relaxed_path, b"FMMRHL01-certified-equilibrium-bundle").unwrap();

        let token_1 = "w1_bearer_token_0123456789abcdef0123456789";
        let token_2 = "w2_bearer_token_fedcba9876543210fedcba9876";
        let (url_1, state_1, h1) = spawn_mock_worker_http_server(token_1).await;
        let (url_2, state_2, h2) = spawn_mock_worker_http_server(token_2).await;

        // Inject one transient 503 on worker 1 to verify automatic tunnel refresh + retry!
        state_1
            .inject_transient_503_once
            .store(true, Ordering::SeqCst);

        // Worker 1 becomes ready immediately (0 connect polls); Worker 2 is staggered (4 polls).
        let driver = Arc::new(MockControlDriver::new(vec![
            (url_1, token_1.to_string(), 0),
            (url_2, token_2.to_string(), 4),
        ]));
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockPoolAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let manager = Arc::new(PoolManager::with_test_dependencies(
            sessions,
            driver.clone(),
            PoolFsPolicy::for_tests(vec![temp.path().to_path_buf()]),
            fast_test_timings(),
        ));
        let (col, det, ctl) = routes(manager);
        let app = Router::new()
            .route("/pools", col)
            .route("/pools/:pool_id", det)
            .route("/pools/:pool_id/control", ctl);

        let create_resp = app
            .clone()
            .oneshot(
                Request::post("/pools")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "b-ext-eigensolve-loop",
                            "project_id": 44,
                            "partition": "proxima",
                            "max_workers": 2,
                            "num_cpus": 10,
                            "memory_gb": 64,
                            "time_limit": "02:00:00",
                            "requested_device": "gpu",
                            "failure_policy": "continue_independent",
                            "shared_files": [{
                                "remote_name": "disk_mesh.msh",
                                "content_utf8": "$MeshFormat\n2.2 0 8\n$EndMeshFormat\n"
                            }],
                            "tasks": [
                                {
                                    "shard_id": "field_10mT",
                                    "label": "B_ext = 10 mT",
                                    "script_source": "import fullmag as fm\n# B=10mT\n",
                                    "input_files": [{
                                        "remote_name": "relaxed_state.zarr.zip",
                                        "local_path": relaxed_path.to_str().unwrap()
                                    }],
                                    "parameters": {"b_ext_mt": 10.0}
                                },
                                {
                                    "shard_id": "field_20mT",
                                    "label": "B_ext = 20 mT",
                                    "script_source": "import fullmag as fm\n# B=20mT\n",
                                    "input_files": [{
                                        "remote_name": "relaxed_state.zarr.zip",
                                        "local_path": relaxed_path.to_str().unwrap()
                                    }]
                                },
                                {
                                    "shard_id": "field_30mT_bad_eq",
                                    "label": "B_ext = 30 mT (unconverged)",
                                    "script_source": "RAISE_BUDGET_EXHAUSTED\n"
                                },
                                {
                                    "shard_id": "field_40mT",
                                    "label": "B_ext = 40 mT",
                                    "script_source": "import fullmag as fm\n# B=40mT\n",
                                    "input_files": [{
                                        "remote_name": "relaxed_state.zarr.zip",
                                        "local_path": relaxed_path.to_str().unwrap()
                                    }]
                                }
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created: serde_json::Value =
            serde_json::from_slice(&to_bytes(create_resp.into_body(), 32 * 1024).await.unwrap())
                .unwrap();
        let pool_id = created["pool_id"].as_str().unwrap().to_owned();

        // Poll GET /pools/{pool_id} until terminal status.
        let mut final_detail = serde_json::Value::Null;
        for _ in 0..200 {
            let poll = app
                .clone()
                .oneshot(
                    Request::get(format!("/pools/{pool_id}"))
                        .header(SESSION_HEADER, &login.session_handle)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(poll.status(), StatusCode::OK);
            let doc: serde_json::Value =
                serde_json::from_slice(&to_bytes(poll.into_body(), 64 * 1024).await.unwrap())
                    .unwrap();
            let st = doc["status"].as_str().unwrap();
            if matches!(st, "completed" | "failed" | "cancelled") {
                final_detail = doc;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // 3 shards succeeded (including retry after transient 503!), 1 deterministic failure captured without retry.
        assert_eq!(final_detail["status"], "failed");
        assert_eq!(final_detail["completed_tasks"], 3);
        assert_eq!(final_detail["failed_tasks"], 1);
        assert_eq!(final_detail["queued_tasks"], 0);

        let shards = final_detail["shards"].as_array().unwrap();
        assert_eq!(shards[0]["status"], "completed");
        assert_eq!(
            shards[0]["resolved_execution"]["requested_device"],
            "gpu"
        );
        assert_eq!(
            shards[0]["resolved_execution"]["command_resolved_execution"]["device"],
            "gpu"
        );
        assert_eq!(shards[0]["output_files"][0]["path"], "eigen_spectrum.json");

        // Deterministic RelaxHandoffBudgetExhausted failed closed on attempt 1 (zero wasteful retries!).
        assert_eq!(shards[2]["status"], "failed");
        assert_eq!(shards[2]["attempts"], 1);
        assert!(shards[2]["error_summary"]
            .as_str()
            .unwrap()
            .contains("RelaxHandoffBudgetExhausted"));

        // Output files were collected back onto the local host under <output_directory>/<shard_id>/!
        let out_root = PathBuf::from(final_detail["output_directory"].as_str().unwrap());
        let spectrum_bytes =
            fs::read(out_root.join("field_10mT").join("eigen_spectrum.json")).unwrap();
        let spectrum_json: serde_json::Value = serde_json::from_slice(&spectrum_bytes).unwrap();
        assert_eq!(spectrum_json["used_relaxed_handoff"], true);

        // Shared mesh + relaxed state were uploaded via multipart with verified SHA-256.
        let uploaded_w1 = state_1.uploaded_file_names.lock().unwrap().clone();
        let uploaded_w2 = state_2.uploaded_file_names.lock().unwrap().clone();
        let all_uploaded: Vec<String> = uploaded_w1.into_iter().chain(uploaded_w2).collect();
        assert!(all_uploaded.contains(&"disk_mesh.msh".to_string()));
        assert!(all_uploaded.contains(&"relaxed_state.zarr.zip".to_string()));

        // Both allocated Slurm workers (1001, 1002) were automatically cancelled/released on completion!
        let mut cancelled = driver.cancelled_tasks.lock().unwrap().clone();
        cancelled.sort_unstable();
        cancelled.dedup();
        assert_eq!(cancelled, vec![1001, 1002]);

        h1.abort();
        h2.abort();
    }

    #[tokio::test]
    async fn pool_control_cancel_stops_active_worker_cancels_queued_shards_and_tears_down_slurm() {
        let temp = tempfile::tempdir().unwrap();
        let token = "w_cancel_bearer_token_0123456789abcdef01234";
        let (url, state, h) = spawn_mock_worker_http_server(token).await;
        state.hold_solve_mode.store(true, Ordering::SeqCst);

        let driver = Arc::new(MockControlDriver::new(vec![(url, token.to_string(), 0)]));
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockPoolAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let manager = Arc::new(PoolManager::with_test_dependencies(
            sessions,
            driver.clone(),
            PoolFsPolicy::for_tests(vec![temp.path().to_path_buf()]),
            fast_test_timings(),
        ));
        let (col, det, ctl) = routes(manager);
        let app = Router::new()
            .route("/pools", col)
            .route("/pools/:pool_id", det)
            .route("/pools/:pool_id/control", ctl);

        let create_resp = app
            .clone()
            .oneshot(
                Request::post("/pools")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(
                        serde_json::json!({
                            "name": "cancellable-pool",
                            "project_id": 44,
                            "partition": "proxima-cpu",
                            "max_workers": 1,
                            "num_cpus": 10,
                            "memory_gb": 24,
                            "time_limit": "01:00:00",
                            "requested_device": "cpu",
                            "tasks": [
                                {"shard_id": "s1", "label": "Shard 1", "script_source": "import fullmag as fm\n"},
                                {"shard_id": "s2", "label": "Shard 2", "script_source": "import fullmag as fm\n"}
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created: serde_json::Value =
            serde_json::from_slice(&to_bytes(create_resp.into_body(), 16 * 1024).await.unwrap())
                .unwrap();
        let pool_id = created["pool_id"].as_str().unwrap().to_owned();

        // Wait until shard 1 enters running state.
        for _ in 0..100 {
            let poll = app
                .clone()
                .oneshot(
                    Request::get(format!("/pools/{pool_id}"))
                        .header(SESSION_HEADER, &login.session_handle)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let doc: serde_json::Value =
                serde_json::from_slice(&to_bytes(poll.into_body(), 16 * 1024).await.unwrap())
                    .unwrap();
            if doc["running_tasks"] == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Send POST /pools/{pool_id}/control {"action": "cancel"}
        let cancel_resp = app
            .clone()
            .oneshot(
                Request::post(format!("/pools/{pool_id}/control"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"action":"cancel"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cancel_resp.status(), StatusCode::OK);
        let cancelled_doc: serde_json::Value =
            serde_json::from_slice(&to_bytes(cancel_resp.into_body(), 16 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(cancelled_doc["status"], "cancelled");
        assert_eq!(cancelled_doc["queued_tasks"], 0);

        for _ in 0..50 {
            if !driver.cancelled_tasks.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(driver.cancelled_tasks.lock().unwrap().contains(&1001));

        h.abort();
    }

    #[test]
    fn shows_micro_lab_project_root_message_without_dumping_the_response() {
        let body = br#"{"detail":{"code":"FULLMAG_PROJECT_ROOT_UNAVAILABLE","message":"Project workspace unavailable.","path":"/private/path"}}"#;
        let msg = format_upstream_http_error("enqueue", StatusCode::CONFLICT, body);
        assert!(msg.contains("Project workspace unavailable."));
        assert!(!msg.contains("/private/path"));
    }

    #[test]
    fn format_upstream_http_error_extracts_fastapi_422_detail_and_redacts_tokens() {
        let body = br#"{"detail":[{"loc":["body","scripts"],"msg":"remote-controlled tasks must not pass scripts"},{"loc":["body","request_id"],"msg":"invalid uuid Bearer secret_token_1234567890"}]}"#;
        let msg = format_upstream_http_error("enqueue", StatusCode::UNPROCESSABLE_ENTITY, body);
        assert!(msg.contains("HTTP 422 Unprocessable Entity"));
        assert!(msg.contains("scripts: remote-controlled tasks must not pass scripts"));
        assert!(msg.contains("request_id:"));
        assert!(!msg.contains("secret_token_1234567890"));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_carried_artifacts_rejects_symlinked_ancestor_directory() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let output_dir = temp.path().join("pool-out");
        let outside_dir = temp.path().join("outside");
        fs::create_dir_all(&output_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let payload = b"{\"secret\":true}";
        let payload_sha = sha256_hex(payload);
        fs::write(outside_dir.join("m_final.json"), payload).unwrap();

        // Replace shard_0 output directory with a symlink pointing outside output_dir!
        let symlinked_shard_dir = shard_output_dir(&output_dir, "case_0000::relax");
        symlink(&outside_dir, &symlinked_shard_dir).unwrap();

        let spec = ResolvedShardSpec {
            shard_id: "case_0001::relax".to_string(),
            label: "case 1".to_string(),
            script_source: "import fullmag as fm\n".to_string(),
            script_sha256: sha256_hex(b"import fullmag as fm\n"),
            backend_hint: "fem",
            input_files: Vec::new(),
            fmr_parameters: None,
            depends_on_indices: vec![0],
            carry_artifacts_from: vec![ResolvedCarrySpec {
                source_shard_idx: 0,
                source_shard_id: "case_0000::relax".to_string(),
                source_relative_path: "m_final.json".to_string(),
                target_remote_rel_path: "m_seed.json".to_string(),
                target_dir: String::new(),
                target_file_name: "m_seed.json".to_string(),
                required: true,
            }],
        };

        let now = unix_time_ms();
        let entry = PoolEntry {
            driver: Arc::new(MockControlDriver::new(Vec::new())),
            fmr_map: None,
            inner: Mutex::new(PoolInner {
                pool_id: "p-symlink".to_string(),
                owner_id: 1,
                username: "u".to_string(),
                access_token: "t".to_string(),
                renewal_handle: None,
                name: "symlink-test".to_string(),
                status: PoolStatus::Running,
                project_id: 1,
                partition: Partition::Proxima,
                requested_device: RequestedDevice::Gpu,
                failure_policy: FailurePolicy::ContinueIndependent,
                max_workers: 1,
                num_cpus: 1,
                memory_gb: 4,
                time_limit: "01:00:00".to_string(),
                output_directory: output_dir.clone(),
                workers: Vec::new(),
                shards: vec![
                    PoolShardStatus {
                        shard_id: "case_0000::relax".to_string(),
                        label: "c0".to_string(),
                        status: ShardStatus::Completed,
                        worker_task_id: None,
                        attempts: 1,
                        started_at_ms: Some(now),
                        ended_at_ms: Some(now),
                        elapsed_ms: Some(1),
                        resolved_execution: None,
                        output_files: vec![PoolOutputFile {
                            path: "m_final.json".to_string(),
                            size: payload.len() as u64,
                            sha256: Some(payload_sha),
                        }],
                        error_summary: None,
                        error_details: None,
                    },
                    PoolShardStatus {
                        shard_id: "case_0001::relax".to_string(),
                        label: "c1".to_string(),
                        status: ShardStatus::Running,
                        worker_task_id: None,
                        attempts: 1,
                        started_at_ms: Some(now),
                        ended_at_ms: None,
                        elapsed_ms: None,
                        resolved_execution: None,
                        output_files: Vec::new(),
                        error_summary: None,
                        error_details: None,
                    },
                ],
                created_at_ms: now,
                updated_at_ms: now,
                ended_at_ms: None,
                pause_requested: false,
                cancel_requested: false,
                stop_claiming: false,
                publication_complete: false,
                checkpoint_receipts_reconcilable: false,
                release_receipts_synced: false,
            }),
            shared_files: Arc::new(Vec::new()),
            shard_specs: Arc::new(Vec::new()),
            on_shard_completed: None,
            notify: Notify::new(),
        };

        let Err(err) = resolve_carried_artifacts(&entry, &output_dir, &spec) else {
            panic!("symlinked ancestor directory must fail closed");
        };
        match err {
            ShardExecError::Deterministic { summary, .. } => {
                assert!(
                    summary.contains("symbolic link"),
                    "expected symlink error, got: {summary}"
                );
            }
            other => panic!("expected deterministic symlink error, got: {other:?}"),
        }
    }

    #[test]
    fn infer_script_backend_detects_fdm_variants_and_defaults_to_fem() {
        for fdm_src in [
            r#"study = fm.study(backend="fdm")"#,
            r#"study = fm.study(backend='fdm')"#,
            r#"BACKEND = "fdm""#,
            r#"BACKEND = 'fdm'"#,
            r#"study.engine("fdm")"#,
            r#"study.engine('fdm')"#,
            r#"grid = fm.FdmGrid((10, 10, 1), (5e-9, 5e-9, 5e-9))"#,
        ] {
            assert_eq!(
                infer_script_backend(fdm_src),
                "fdm",
                "expected fdm for source: {fdm_src}"
            );
        }
        for fem_src in [
            r#"study = fm.study(backend="fem")"#,
            r#"BACKEND = "fem""#,
            r#"import fullmag as fm"#,
        ] {
            assert_eq!(
                infer_script_backend(fem_src),
                "fem",
                "expected fem for source: {fem_src}"
            );
        }
    }
}
