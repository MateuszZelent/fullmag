//! Unified Analysis Run Catalog (`GET /v2/analysis/runs`), Fail-Closed Run
//! Deletion (`DELETE /v2/analysis/runs/:run_id`), and Per-Run Frequency-Domain
//! Read Endpoints (`fourier-spectrum.v1`, `magnetic-sweep`, `fmr/peaks`).
//!
//! Enables every Analyze module (Dispersion, Eigensolve, FMR/Resonance,
//! Hysteresis, Time & Tables, Postprocess, Runs & Sweeps) to list, switch
//! between, compare, and safely delete multiple calculation runs stored in the
//! session store without being restricted to `/v2/sessions/current`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    Json,
};
use fullmag_application::{WorkerEvent, WorkerEventEnvelope};
use fullmag_session::{
    FmsCoordinatorJournalDirection, FmsTaskLifecycle, RunDeletionBlocked, SessionStore,
    StoreWriterBusy,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::accepted_study_worker::recovered_modal_publication::{
    recover_modal_publication, RecoverModalPublicationRequest, RecoverModalPublicationResponse,
};
use crate::error::ApiError;
use crate::modal_artifact_source::{
    resolve_cas_modal_source_for_run, resolve_run_or_folder_modal_source, ModalArtifactSource,
    MAX_MODAL_MANIFEST_CONTROL_BYTES,
};
use crate::router_v2::handlers::analysis::frequency_domain::{
    decode_frequency_domain_artifact_payload, evaluate_fourier_k_query_from_source,
    EigenFourierKQueryParams, EigenFourierKQueryResponse,
    FrequencyDomainArtifactGenerationStatus, FrequencyDomainJsonArtifactResource,
};
use crate::router_v2::handlers::analysis::results::{
    resolve_worker_attempt_analysis_dir, MAX_RESULT_ARTIFACT_BYTES,
};
use crate::schemas::analysis_sessionless::RunScopedFolderQuery;
use crate::types::AppState;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisRunCapabilities {
    pub has_fourier_spectrum: bool,
    pub has_eigenmodes: bool,
    pub has_response: bool,
    pub has_hysteresis: bool,
    pub has_tables: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisRunTaskSummary {
    pub task_id: String,
    pub lifecycle: String,
    pub artifact_count: usize,
}

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListAnalysisRunsQuery {
    /// Optional live session ID of the requesting Control Room tab.
    /// When provided, `active_session_run_id` and `is_active_session_run`
    /// resolve against that session rather than the default live slot.
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisRunCatalogItem {
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<String>,
    pub lifecycle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precision: Option<String>,
    pub is_active_session_run: bool,
    pub can_delete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_blocked_reason: Option<String>,
    pub capabilities: AnalysisRunCapabilities,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_mode_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_mode_indices: Option<Vec<usize>>,
    /// Backed raw magnetization indices for each sample. An empty map records spectrum-only output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_mode_indices_by_sample: Option<BTreeMap<String, Vec<u32>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub k_point_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameter_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_generation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stage_kinds: Vec<String>,
    pub tasks: Vec<AnalysisRunTaskSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisRunCatalogResponse {
    pub schema_version: String,
    pub total_runs: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_session_run_id: Option<String>,
    pub runs: Vec<AnalysisRunCatalogItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeletedAnalysisRunResponse {
    pub schema_version: String,
    pub run_id: String,
    pub deleted: bool,
    pub deleted_solution_sets: usize,
    pub removed_bytes_estimate: u64,
    pub cleared_active_session: bool,
}

fn lifecycle_label(lifecycle: FmsTaskLifecycle) -> &'static str {
    match lifecycle {
        FmsTaskLifecycle::Accepted => "accepted",
        FmsTaskLifecycle::Queued => "queued",
        FmsTaskLifecycle::Preparing => "preparing",
        FmsTaskLifecycle::Running => "running",
        FmsTaskLifecycle::Stopping => "stopping",
        FmsTaskLifecycle::Succeeded => "succeeded",
        FmsTaskLifecycle::Failed => "failed",
        FmsTaskLifecycle::Cancelled => "cancelled",
        FmsTaskLifecycle::Interrupted => "interrupted",
    }
}

fn aggregate_run_lifecycle(tasks: &[fullmag_session::FmsTaskCatalogEntry]) -> &'static str {
    if tasks.is_empty() {
        return "queued";
    }
    if tasks.iter().any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Running)) {
        return "running";
    }
    if tasks.iter().any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Preparing)) {
        return "preparing";
    }
    if tasks.iter().any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Stopping)) {
        return "stopping";
    }
    if tasks.iter().all(|t| matches!(t.lifecycle, FmsTaskLifecycle::Succeeded)) {
        return "succeeded";
    }
    if tasks.iter().any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Failed)) {
        return "failed";
    }
    if tasks.iter().any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Cancelled)) {
        return "cancelled";
    }
    if tasks.iter().any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Interrupted)) {
        return "interrupted";
    }
    if tasks
        .iter()
        .any(|t| matches!(t.lifecycle, FmsTaskLifecycle::Accepted | FmsTaskLifecycle::Queued))
    {
        return "queued";
    }
    "unknown"
}

struct ModalSourceSummary {
    capabilities: AnalysisRunCapabilities,
    mode_count: Option<usize>,
    saved_mode_count: Option<usize>,
    saved_mode_indices: Option<Vec<usize>>,
    saved_mode_indices_by_sample: Option<BTreeMap<String, Vec<u32>>>,
    k_point_count: Option<usize>,
}

fn empty_modal_source_summary() -> ModalSourceSummary {
    ModalSourceSummary {
        capabilities: AnalysisRunCapabilities {
            has_fourier_spectrum: false,
            has_eigenmodes: false,
            has_response: false,
            has_hysteresis: false,
            has_tables: false,
        },
        mode_count: None,
        saved_mode_count: None,
        saved_mode_indices: None,
        saved_mode_indices_by_sample: None,
        k_point_count: None,
    }
}

fn mode_metadata_coordinates(path: &str) -> Option<(u32, u32)> {
    let (sample, mode) = path.strip_prefix("eigen/modes/sample_")?.split_once("/mode_")?;
    let sample = sample.parse::<u32>().ok()?;
    let mode = mode.strip_suffix(".json")?.parse::<u32>().ok()?;
    (path == format!("eigen/modes/sample_{sample:04}/mode_{mode:04}.json")).then_some((sample, mode))
}

fn inspect_analysis_dir_summary(analysis_dir: &Path) -> ModalSourceSummary {
    let Ok(source) = ModalArtifactSource::from_local_root(analysis_dir.to_path_buf()) else {
        return empty_modal_source_summary();
    };
    inspect_modal_source_summary(&source)
}

fn inspect_modal_source_summary(source: &ModalArtifactSource) -> ModalSourceSummary {
    let mut caps = AnalysisRunCapabilities {
        has_fourier_spectrum: false,
        has_eigenmodes: false,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
    };
    let mut mode_count: Option<usize> = None;
    let mut k_point_count: Option<usize> = None;

    for fourier_rel in [
        "eigen/fourier_spectrum.v2.json",
        "eigen/fourier_spectrum.v1.json",
        "eigen/fourier-spectrum.v1.json",
    ] {
        if let Ok(Some((fourier_val, _))) =
            source.read_member_json(fourier_rel, MAX_MODAL_MANIFEST_CONTROL_BYTES)
        {
            caps.has_fourier_spectrum = true;
            caps.has_eigenmodes = true;
            if let Some(modes) = fourier_val.get("modes").and_then(serde_json::Value::as_array) {
                mode_count = Some(modes.len());
            }
            if let Some(kvecs) = fourier_val
                .get("k_vectors_rad_per_m")
                .and_then(serde_json::Value::as_array)
            {
                k_point_count = Some(kvecs.len());
            }
            break;
        }
    }

    for spec_rel in ["eigen/spectrum.v3.json", "eigen/spectrum.v2.json"] {
        if let Ok(Some((spec_val, _))) =
            source.read_member_json(spec_rel, MAX_MODAL_MANIFEST_CONTROL_BYTES)
        {
            caps.has_eigenmodes = true;
            if mode_count.is_none() {
                if let Some(modes) = spec_val.get("modes").and_then(serde_json::Value::as_array) {
                    mode_count = Some(modes.len());
                } else if let Some(samples) =
                    spec_val.get("samples").and_then(serde_json::Value::as_array)
                {
                    let total: usize = samples
                        .iter()
                        .filter_map(|s| s.get("modes").and_then(serde_json::Value::as_array))
                        .map(Vec::len)
                        .sum();
                    if total > 0 {
                        mode_count = Some(total);
                    }
                    if k_point_count.is_none() && !samples.is_empty() {
                        k_point_count = Some(samples.len());
                    }
                }
            }
        }
    }

    if !caps.has_eigenmodes {
        for rel in [
            "eigen/branches.v2.json",
            "eigen/dispersion.csv",
            "eigen/field_sweep.v1.json",
        ] {
            if source.contains_member(rel) {
                caps.has_eigenmodes = true;
                break;
            }
        }
        if !caps.has_eigenmodes {
            if let Ok(Some((manifest, _))) = source.read_member_json(
                "frequency_domain/manifest.v1.json",
                MAX_MODAL_MANIFEST_CONTROL_BYTES,
            ) {
                if manifest.get("study_product").and_then(serde_json::Value::as_str)
                    == Some("modal_eigen")
                {
                    caps.has_eigenmodes = true;
                }
            }
        }
    }

    include_non_modal_capabilities(&mut caps, source);

    let metadata = source.list_member_paths_under("eigen/modes/");
    let observed = caps.has_eigenmodes || !metadata.is_empty()
        || source.contains_member("eigen/mode_output_selection.v1.json")
        || !source.list_member_paths_under("eigen/mode_fields/").is_empty()
        || !source.list_member_paths_under("eigen/mode_fields.zarr/").is_empty();
    let saved_mode_indices_by_sample = observed.then(|| {
        let mut pairs = BTreeMap::<String, Vec<u32>>::new();
        for (sample, mode) in metadata.iter().filter_map(|path| mode_metadata_coordinates(path)) {
            if crate::router_v2::handlers::data::fields::has_stored_eigen_magnetization(source, sample, mode) {
                pairs.entry(sample.to_string()).or_default().push(mode);
            }
        }
        for indices in pairs.values_mut() {
            indices.sort_unstable();
        }
        pairs
    });
    let saved_mode_count = saved_mode_indices_by_sample.as_ref().map(|samples| samples.values().map(Vec::len).sum());
    let saved_mode_indices = saved_mode_indices_by_sample.as_ref().map(|samples| {
        samples.values().flatten().map(|index| *index as usize).collect::<BTreeSet<_>>().into_iter().collect()
    });

    ModalSourceSummary {
        capabilities: caps,
        mode_count,
        saved_mode_count,
        saved_mode_indices,
        saved_mode_indices_by_sample,
        k_point_count,
    }
}

fn include_non_modal_capabilities(caps: &mut AnalysisRunCapabilities, source: &ModalArtifactSource) {
    for rel in [
        "response/magnetic_response_sweep.v3.json",
        "response/magnetic_response_sweep.v2.json",
        "response/magnetic_response_sweep.v1.json",
    ] {
        if source.contains_member(rel) {
            caps.has_response = true;
            break;
        }
    }

    if let Some(analysis_dir) = source.local_root() {
        if analysis_dir.join("hysteresis_points.json").is_file()
            || analysis_dir.join("hysteresis").is_dir()
        {
            caps.has_hysteresis = true;
        }

        if analysis_dir.join("scalars.csv").is_file() || analysis_dir.join("table.txt").is_file() {
            caps.has_tables = true;
        }
    }
}

fn extract_run_failure_reason(
    store: &SessionStore,
    run_id: &str,
    tasks: &[fullmag_session::FmsTaskCatalogEntry],
) -> Option<String> {
    if let Ok(mut receipts) = store.list_worker_process_exit_receipts(run_id) {
        receipts.sort_by(|a, b| {
            a.observed_at
                .cmp(&b.observed_at)
                .then_with(|| a.ownership_epoch.cmp(&b.ownership_epoch))
                .then_with(|| a.receipt_id.cmp(&b.receipt_id))
        });
        for receipt in receipts.iter().rev() {
            if let Some(reason) = receipt
                .failure_reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(reason.to_string());
            }
            if !receipt.status_success {
                if receipt.timed_out {
                    return Some("worker process timed out".to_string());
                }
                if receipt.stop_requested {
                    return Some("worker process stopped before completion".to_string());
                }
                if let Some(code) = receipt.exit_code {
                    return Some(format!("worker exited with code {code}"));
                }
            }
        }
    }

    let failed_task_ids: std::collections::HashSet<&str> = tasks
        .iter()
        .filter(|task| task.lifecycle == FmsTaskLifecycle::Failed)
        .map(|task| task.task_id.as_str())
        .collect();
    if !failed_task_ids.is_empty() {
        if let Ok(mut entries) = store.read_coordinator_journal(run_id) {
            entries.sort_by(|a, b| {
                a.created_at
                    .cmp(&b.created_at)
                    .then_with(|| a.ownership_epoch.cmp(&b.ownership_epoch))
                    .then_with(|| a.sequence.cmp(&b.sequence))
            });
            for entry in entries.iter().rev() {
                if !failed_task_ids.contains(entry.task_id.as_str())
                    || entry.direction != FmsCoordinatorJournalDirection::Event
                {
                    continue;
                }
                if let Ok(envelope) = serde_json::from_value::<WorkerEventEnvelope>(entry.payload.clone()) {
                    if let WorkerEvent::Failed { reason, .. } = envelope.event {
                        let trimmed = reason.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_string());
                        }
                    }
                }
            }
        }
    }

    for task in tasks.iter().rev() {
        if task.lifecycle != FmsTaskLifecycle::Failed {
            continue;
        }
        if let fullmag_session::FmsTaskReadiness::Blocked { reason } = &task.readiness {
            let trimmed = reason.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    None
}

fn detect_run_tables_on_disk(run_dir: &Path) -> bool {
    if run_dir.join("scalars.csv").is_file() || run_dir.join("table.txt").is_file() {
        return true;
    }
    let attempts = run_dir.join("worker-attempts");
    if let Ok(tasks) = std::fs::read_dir(&attempts) {
        for task in tasks.flatten() {
            if let Ok(atts) = std::fs::read_dir(task.path()) {
                for att in atts.flatten() {
                    if let Ok(epochs) = std::fs::read_dir(att.path()) {
                        for ep in epochs.flatten() {
                            if ep.path().join("scalars.csv").is_file() {
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

fn build_parameter_summary(
    backend: Option<&str>,
    device: Option<&str>,
    mode_count: Option<usize>,
    k_point_count: Option<usize>,
    saved_mode_count: Option<usize>,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    match (backend, device) {
        (Some(b), Some(d)) => parts.push(format!("{} {}", b.to_ascii_uppercase(), d.to_ascii_uppercase())),
        (Some(b), None) => parts.push(b.to_ascii_uppercase()),
        (None, Some(d)) => parts.push(d.to_ascii_uppercase()),
        (None, None) => {}
    }
    if let Some(m) = mode_count {
        parts.push(format!("{m} modes"));
    }
    if let Some(k) = k_point_count {
        parts.push(format!("{k} k-pts"));
    }
    if let Some(s) = saved_mode_count {
        parts.push(format!("{s} 3D"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

#[derive(Debug, Deserialize)]
struct ProjectDefinitionNameOnly {
    #[serde(default)]
    name: Option<String>,
}

fn extract_run_stage_kinds_and_project_name(
    store: &SessionStore,
    intent: &fullmag_session::FmsRunIntent,
    need_project_name: bool,
) -> (Vec<String>, Option<String>) {
    let mut kinds = Vec::new();
    let mut project_name: Option<String> = None;
    if intent.study_object_ref.is_some() {
        if let Ok(specification) = serde_json::from_value::<fullmag_application::RunSpecification>(
            intent.specification.clone(),
        ) {
            if let Ok(accepted) = fullmag_runtime_control::load_accepted_study_snapshot(
                store,
                &specification.run_id,
                &specification.snapshot.project_id,
            ) {
                if need_project_name {
                    if let Ok(def) = serde_json::from_slice::<ProjectDefinitionNameOnly>(
                        &accepted.run.definition_bytes,
                    ) {
                        project_name = def
                            .name
                            .map(|n| n.trim().to_string())
                            .filter(|n| !n.is_empty());
                    }
                }
                for step in &accepted.lowered.steps {
                    if let fullmag_authoring::StudyStepKind::Primitive { stage_kind } = &step.kind {
                        if let Ok(serde_json::Value::String(label)) =
                            serde_json::to_value(stage_kind)
                        {
                            if !label.is_empty() && !kinds.contains(&label) {
                                kinds.push(label);
                            }
                        }
                    }
                }
            }
        }
    }
    if kinds.is_empty() {
        if let Some(study_kind) = intent
            .specification
            .get("study")
            .and_then(|s| s.get("kind"))
            .and_then(serde_json::Value::as_str)
        {
            let label = study_kind.to_ascii_lowercase();
            if !label.is_empty() && !kinds.contains(&label) {
                kinds.push(label);
            }
        }
    }
    (kinds, project_name)
}

#[derive(Debug, Clone)]
struct LiveSessionRunSnapshot {
    session_id: String,
    run_id: Option<String>,
    is_running: bool,
    artifact_dir: Option<PathBuf>,
    problem_name: Option<String>,
    stage_kinds: Vec<String>,
}

fn summarize_live_session_snapshot(
    snapshot: &crate::types::SessionStateResponse,
) -> LiveSessionRunSnapshot {
    let run_id = snapshot
        .run
        .as_ref()
        .map(|r| r.run_id.clone())
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            let sid_run = snapshot.session.run_id.trim();
            (!sid_run.is_empty()).then(|| sid_run.to_string())
        });
    let status_code = crate::session::effective_runtime_status_code(snapshot);
    let is_running = matches!(
        status_code.as_str(),
        "running" | "preparing" | "starting" | "stopping"
    );
    let artifact_dir = crate::session::current_artifact_dir(snapshot);
    let problem_name = (!snapshot.session.problem_name.trim().is_empty())
        .then(|| snapshot.session.problem_name.trim().to_string());
    let mut stage_kinds = Vec::new();
    if let Some(exec) = snapshot.stage_execution.as_ref() {
        for stage in &exec.stages {
            if let Some(kind) = stage.kind.as_deref() {
                let normalized = kind.trim().to_ascii_lowercase();
                if !normalized.is_empty() && !stage_kinds.contains(&normalized) {
                    stage_kinds.push(normalized);
                }
            }
        }
    }
    LiveSessionRunSnapshot {
        session_id: snapshot.session.session_id.clone(),
        run_id,
        is_running,
        artifact_dir,
        problem_name,
        stage_kinds,
    }
}

/// `GET /v2/analysis/runs` — list all durable runs in the SessionStore (newest
/// first) with their capabilities, lifecycle, mode/k-point counts, active
/// session binding, session/problem names, and safe-deletion eligibility.
#[utoipa::path(
    get,
    path = "/v2/analysis/runs",
    params(ListAnalysisRunsQuery),
    responses(
        (status = 200, description = "Catalog of all calculation runs available for Analyze modules", body = AnalysisRunCatalogResponse),
    ),
    tag = "analysis"
)]
pub async fn list_analysis_runs(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ListAnalysisRunsQuery>,
) -> Result<Json<AnalysisRunCatalogResponse>, ApiError> {
    let requested_session_id = query
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != "current")
        .map(ToOwned::to_owned);

    let mut session_snapshots: HashMap<String, LiveSessionRunSnapshot> = HashMap::new();
    let mut session_names_by_id: HashMap<String, String> = HashMap::new();
    let mut active_in_any_session: HashSet<String> = HashSet::new();

    for (sid, ctx) in state.all_live_sessions() {
        if let Some(snapshot) = ctx.current_live_state.read().await.as_ref() {
            let summary = summarize_live_session_snapshot(snapshot);
            if summary.is_running {
                if let Some(run_id) = summary.run_id.as_ref() {
                    active_in_any_session.insert(run_id.clone());
                }
            }
            if let Some(name) = summary.problem_name.as_ref() {
                session_names_by_id.insert(sid.clone(), name.clone());
                if !summary.session_id.is_empty() {
                    session_names_by_id.insert(summary.session_id.clone(), name.clone());
                }
            }
            if !summary.session_id.is_empty() && summary.session_id != sid {
                session_snapshots.insert(summary.session_id.clone(), summary.clone());
            }
            session_snapshots.insert(sid, summary);
        }
    }

    let default_live_summary = {
        let guard = state.current_live_state.read().await;
        guard.as_ref().map(summarize_live_session_snapshot)
    };
    if let Some(summary) = default_live_summary.as_ref() {
        if summary.is_running {
            if let Some(run_id) = summary.run_id.as_ref() {
                active_in_any_session.insert(run_id.clone());
            }
        }
        if let Some(name) = summary.problem_name.as_ref() {
            if !summary.session_id.is_empty() {
                session_names_by_id
                    .entry(summary.session_id.clone())
                    .or_insert_with(|| name.clone());
            }
        }
        if !summary.session_id.is_empty() {
            session_snapshots
                .entry(summary.session_id.clone())
                .or_insert_with(|| summary.clone());
        }
    }

    let selected_live = match requested_session_id.as_deref() {
        Some(target_sid) => session_snapshots.get(target_sid).cloned(),
        None => default_live_summary,
    };

    let (
        active_session_run_id,
        active_run_is_running,
        active_live_artifact_dir,
        active_session_name,
        active_live_stage_kinds,
        active_live_session_id,
    ) = if let Some(summary) = selected_live {
        (
            summary.run_id,
            summary.is_running,
            summary.artifact_dir,
            summary.problem_name,
            summary.stage_kinds,
            (!summary.session_id.is_empty()).then_some(summary.session_id),
        )
    } else {
        (None, false, None, None, Vec::new(), requested_session_id)
    };

    let store_root = state.submit_store_root.clone();
    let active_run_clone = active_session_run_id.clone();
    let selected_session = active_live_session_id.clone();
    let active_session_name_for_task = active_session_name.clone();

    let mut runs = tokio::task::spawn_blocking(move || -> Result<Vec<AnalysisRunCatalogItem>, ApiError> {
        let Some(store_root) = store_root.filter(|p| p.is_dir()) else {
            return Ok(Vec::new());
        };
        let store = Arc::new(match SessionStore::open_existing(&store_root) {
            Ok(s) => s,
            Err(_) => return Ok(Vec::new()),
        });
        let intents = store.list_run_intents().unwrap_or_default();
        let mut out = Vec::with_capacity(intents.len());

        for intent in intents {
            let run_id = intent.run_id.clone();
            let run_dir = store_root.join("runs").join(&run_id);
            let catalog = store.read_run_catalog(&run_id).ok().flatten();
            let tasks_raw = catalog.as_ref().map(|c| c.tasks.as_slice()).unwrap_or(&[]);
            let lifecycle = aggregate_run_lifecycle(tasks_raw).to_string();
            let tasks: Vec<AnalysisRunTaskSummary> = tasks_raw
                .iter()
                .map(|t| AnalysisRunTaskSummary {
                    task_id: t.task_id.clone(),
                    lifecycle: lifecycle_label(t.lifecycle).to_string(),
                    artifact_count: t.artifact_ids.len(),
                })
                .collect();

            let project_id = intent
                .specification
                .get("snapshot")
                .and_then(|s| s.get("project_id"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let session_id = intent
                .specification
                .get("parameters")
                .and_then(|p| p.get("live_workspace"))
                .and_then(|lw| lw.get("session_id"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let spec_session_name = intent
                .specification
                .pointer("/parameters/live_workspace/problem_name")
                .or_else(|| intent.specification.pointer("/snapshot/problem_name"))
                .or_else(|| intent.specification.pointer("/snapshot/name"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let live_session_name = session_id
                .as_deref()
                .and_then(|sid| session_names_by_id.get(sid))
                .cloned();
            let req_exec = intent.specification.get("requested_execution");
            let backend = req_exec
                .and_then(|r| r.get("backend"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let device = req_exec
                .and_then(|r| r.get("device"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let precision = req_exec
                .and_then(|r| r.get("precision"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);

            let cas_resolved = match resolve_cas_modal_source_for_run(&store, &run_id) {
                Ok(resolved) => resolved,
                Err(error) => {
                    tracing::warn!(
                        run_id = %run_id,
                        error = %error,
                        "CAS modal source resolution failed while listing analysis runs; falling back to local inspection"
                    );
                    None
                }
            };
            let (recovery_status, recovered_generation_id) = cas_resolved
                .as_ref()
                .filter(|resolved| resolved.source.is_recovered())
                .map(|resolved| {
                    (
                        Some("recovered".to_string()),
                        resolved.source.generation_id().map(ToOwned::to_owned),
                    )
                })
                .unwrap_or((None, None));
            let failure_reason = if lifecycle == "failed" {
                extract_run_failure_reason(&store, &run_id, tasks_raw)
            } else {
                None
            };

            let analysis_dir = resolve_worker_attempt_analysis_dir(&run_dir)
                .or_else(|| {
                    if run_dir.join("artifacts").is_dir() {
                        Some(run_dir.join("artifacts"))
                    } else {
                        Some(run_dir.clone())
                    }
                });
            let ModalSourceSummary {
                mut capabilities,
                mode_count,
                saved_mode_count,
                saved_mode_indices,
                saved_mode_indices_by_sample,
                k_point_count,
            } = if let Some(resolved) = cas_resolved.as_ref() {
                let mut cas_summary = inspect_modal_source_summary(&resolved.source);
                if let Some(local_dir) = analysis_dir.as_deref().filter(|p| p.is_dir()) {
                    if let Ok(local) = ModalArtifactSource::from_local_root(local_dir.to_path_buf()) {
                        include_non_modal_capabilities(&mut cas_summary.capabilities, &local);
                    }
                }
                cas_summary
            } else {
                analysis_dir
                    .as_deref()
                    .map(inspect_analysis_dir_summary)
                    .unwrap_or_else(empty_modal_source_summary)
            };
            if !capabilities.has_tables && detect_run_tables_on_disk(&run_dir) {
                capabilities.has_tables = true;
            }

            let is_active_session_run = active_run_clone.as_deref() == Some(run_id.as_str())
                && !matches!((&session_id, &selected_session), (Some(owner), Some(selected)) if owner != selected);
            let mut session_name = live_session_name.or(spec_session_name).or_else(|| {
                if is_active_session_run {
                    active_session_name_for_task.clone()
                } else {
                    None
                }
            });
            let (stage_kinds, def_project_name) =
                extract_run_stage_kinds_and_project_name(&store, &intent, session_name.is_none());
            if session_name.is_none() {
                session_name = def_project_name;
            }

            let lifecycle_computing = matches!(
                lifecycle.as_str(),
                "running" | "preparing" | "stopping"
            );
            let session_actively_computing = active_in_any_session.contains(&run_id)
                || (is_active_session_run && active_run_is_running);

            let (can_delete, delete_blocked_reason) = if lifecycle_computing {
                (
                    false,
                    Some(format!("Run is currently {lifecycle}; stop or wait before deleting.")),
                )
            } else if session_actively_computing {
                (
                    false,
                    Some(
                        "Run is currently active in a running session; stop or wait before deleting."
                            .to_string(),
                    ),
                )
            } else {
                (true, None)
            };

            let short_id = run_id
                .strip_prefix("run-live-")
                .unwrap_or(&run_id)
                .chars()
                .take(8)
                .collect::<String>();
            let label = if is_active_session_run {
                session_name
                    .clone()
                    .or_else(|| active_session_name_for_task.clone())
                    .unwrap_or_else(|| format!("Run {short_id}"))
            } else {
                format!("Run {short_id}")
            };
            let parameter_summary = build_parameter_summary(
                backend.as_deref(),
                device.as_deref(),
                mode_count,
                k_point_count,
                saved_mode_count,
            );

            out.push(AnalysisRunCatalogItem {
                run_id,
                project_id,
                session_id,
                session_name,
                label,
                accepted_at: Some(intent.accepted_at.to_rfc3339()),
                lifecycle,
                backend,
                device,
                precision,
                is_active_session_run,
                can_delete,
                delete_blocked_reason,
                capabilities,
                mode_count,
                saved_mode_count,
                saved_mode_indices,
                saved_mode_indices_by_sample,
                k_point_count,
                parameter_summary,
                recovery_status,
                recovered_generation_id,
                failure_reason,
                stage_kinds,
                tasks,
            });
        }
        Ok(out)
    })
    .await
    .map_err(|e| ApiError::internal(format!("list analysis runs task failed: {e}")))??;

    // Include an in-memory live run if not backed by submit_store_root (e.g. non-Docker local runs).
    if let Some(active_id) = active_session_run_id.as_ref() {
        if !runs.iter().any(|r| &r.run_id == active_id) {
            if let Some(dir) = active_live_artifact_dir.as_deref() {
                let ModalSourceSummary {
                    capabilities,
                    mode_count,
                    saved_mode_count,
                    saved_mode_indices,
                    saved_mode_indices_by_sample,
                    k_point_count,
                } = inspect_analysis_dir_summary(dir);
                runs.insert(
                    0,
                    AnalysisRunCatalogItem {
                        run_id: active_id.clone(),
                        project_id: None,
                        session_id: active_live_session_id,
                        session_name: active_session_name.clone(),
                        label: active_session_name
                            .clone()
                            .unwrap_or_else(|| {
                                format!("Active Run ({})", &active_id[..active_id.len().min(12)])
                            }),
                        accepted_at: None,
                        lifecycle: if active_run_is_running {
                            "running".to_string()
                        } else {
                            "succeeded".to_string()
                        },
                        backend: None,
                        device: None,
                        precision: None,
                        is_active_session_run: true,
                        can_delete: false,
                        delete_blocked_reason: Some(
                            "Run is not backed by a deletable SessionStore entry.".to_string(),
                        ),
                        capabilities,
                        mode_count,
                        saved_mode_count,
                        saved_mode_indices,
                        saved_mode_indices_by_sample,
                        k_point_count,
                        parameter_summary: build_parameter_summary(
                            None,
                            None,
                            mode_count,
                            k_point_count,
                            saved_mode_count,
                        ),
                        recovery_status: None,
                        recovered_generation_id: None,
                        failure_reason: None,
                        stage_kinds: active_live_stage_kinds,
                        tasks: Vec::new(),
                    },
                );
            }
        }
    }

    let total_runs = runs.len();
    Ok(Json(AnalysisRunCatalogResponse {
        schema_version: "analysis_run_catalog.v1".to_string(),
        total_runs,
        active_session_run_id,
        runs,
    }))
}

/// `DELETE /v2/analysis/runs/:run_id` (and `/v2/sessions/current/analysis/runs/:run_id`) —
/// Fail-closed deletion of a completed/failed/cancelled run and all of its
/// associated eigenmodes, spatial fields, and solution-set records.
#[utoipa::path(
    delete,
    path = "/v2/analysis/runs/{run_id}",
    params(("run_id" = String, Path)),
    responses(
        (status = 200, description = "Run and associated modal/field artifacts deleted", body = DeletedAnalysisRunResponse),
        (status = 400, description = "Invalid run_id"),
        (status = 404, description = "Run not found"),
        (status = 409, description = "Run is active, leased, or read-only and cannot be deleted"),
    ),
    tag = "analysis"
)]
pub async fn delete_analysis_run(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<DeletedAnalysisRunResponse>, ApiError> {
    if run_id == "current"
        || run_id == "run:current"
        || fullmag_session::repository_path::validate_store_id(&run_id).is_err()
    {
        return Err(ApiError::bad_request(format!(
            "invalid run_id for deletion: '{run_id}'"
        )));
    }

    let Some(store_root) = state.submit_store_root.clone().filter(|p| p.is_dir()) else {
        return Err(ApiError::not_found(format!(
            "run '{run_id}' cannot be deleted because persistent session storage is not configured"
        )));
    };

    // Refuse if this run lives in the read-only archive rather than writable submit_store_root.
    if let Some(readonly_archive) = state.readonly_result_archive.as_ref() {
        let in_writable = store_root.join("runs").join(&run_id).exists();
        if !in_writable && readonly_archive.contains_run(&run_id) {
            return Err(ApiError::conflict(format!(
                "run '{run_id}' belongs to a read-only archive and cannot be deleted"
            )));
        }
    }

    // Acquire session transition lock in canonical order so no live compute
    // submission or status transition races with our active-run check + cleanup.
    let _registry_guard = state.session_registry_transition.lock().await;
    let sessions = state.all_live_sessions();

    // Check every live session for in-flight compute preparation or active execution of `run_id`.
    let mut is_waiting_active_session_run = false;
    for (_, ctx) in &sessions {
        let _tx_guard = ctx.current_live_session_transition.lock().await;
        let mut session_matches_run = false;
        if let Some(snapshot) = ctx.current_live_state.read().await.as_ref() {
            let matches_run = snapshot
                .run
                .as_ref()
                .is_some_and(|r| r.run_id == run_id)
                || snapshot.session.run_id == run_id;
            if matches_run {
                session_matches_run = true;
                let status_code = crate::session::effective_runtime_status_code(snapshot);
                if matches!(
                    status_code.as_str(),
                    "running" | "preparing" | "starting" | "stopping"
                ) {
                    return Err(ApiError::conflict(format!(
                        "run '{run_id}' is actively {status_code} in a live session and cannot be deleted"
                    )));
                }
                if status_code == "waiting_for_compute" {
                    is_waiting_active_session_run = true;
                }
            }
        }
        let receipt_matches_run = ctx
            .current_live_preparation_receipt
            .read()
            .await
            .as_ref()
            .is_some_and(|r| r.run_id == run_id);
        let has_pending_prep = !ctx.current_live_compute_preparations.lock().await.is_empty();
        if has_pending_prep && (session_matches_run || receipt_matches_run) {
            return Err(ApiError::conflict(format!(
                "run '{run_id}' has an in-flight compute preparation and cannot be deleted"
            )));
        }
    }

    // Perform fail-closed disk deletion under SessionStore WRITER.lock.
    let run_id_for_disk = run_id.clone();
    let store_root_for_disk = store_root.clone();
    let allow_inactive_queued = !is_waiting_active_session_run;
    let deleted_summary = tokio::task::spawn_blocking(move || {
        let store = SessionStore::open_existing(&store_root_for_disk)?;
        store.delete_terminal_run(&run_id_for_disk, allow_inactive_queued)
    })
    .await
    .map_err(|e| ApiError::internal(format!("delete run task panicked: {e}")))?
    .map_err(|err| {
        if err.chain().any(|c| c.is::<RunDeletionBlocked>()) {
            ApiError::with_status_and_code(
                StatusCode::CONFLICT,
                "run_deletion_blocked",
                format!("{err:#}"),
            )
        } else if err.chain().any(|c| c.is::<StoreWriterBusy>()) {
            ApiError::with_status_and_code(
                StatusCode::CONFLICT,
                "run_store_busy",
                format!("{err:#}"),
            )
        } else {
            ApiError::internal(format!("failed to delete run '{run_id}': {err:#}"))
        }
    })?;

    let Some(summary) = deleted_summary else {
        return Err(ApiError::not_found(format!(
            "RESULT_RUN_NOT_FOUND: run '{run_id}' does not exist"
        )));
    };

    // Cleanly detach any live session that was pointing at the deleted run so
    // `/v2/sessions/current/status` and background projectors remain 100% valid.
    let mut cleared_active_session = false;
    let deleted_run_prefix = store_root.join("runs").join(&run_id);
    for (_, ctx) in &sessions {
        let _tx_guard = ctx.current_live_session_transition.lock().await;
        let mut clear_prep_receipt = false;
        {
            let mut guard = ctx.current_live_state.write().await;
            if let Some(snapshot) = guard.as_mut() {
                let run_matches = snapshot
                    .run
                    .as_ref()
                    .is_some_and(|r| r.run_id == run_id)
                    || snapshot.session.run_id == run_id
                    || crate::session::current_artifact_dir(snapshot)
                        .is_some_and(|d| d.starts_with(&deleted_run_prefix));
                if run_matches {
                    snapshot.run = None;
                    snapshot.session.run_id.clear();
                    snapshot.session.artifact_dir.clear();
                    snapshot.stage_execution = None;
                    snapshot.artifacts.clear();
                    snapshot.scalar_rows.clear();
                    snapshot.latest_scalar_source = None;
                    snapshot.live_state = None;
                    snapshot.preclaim_cancelled_run_id = None;
                    snapshot.accepted_terminal_field_generation = None;
                    snapshot.runtime_status = crate::session::build_runtime_status_view("idle");
                    snapshot.state_version = snapshot.state_version.saturating_add(1);
                    snapshot.scalar_revision = snapshot.scalar_revision.saturating_add(1);
                    snapshot.field_catalog_revision =
                        snapshot.field_catalog_revision.saturating_add(1);
                    snapshot.field_samples_revision =
                        snapshot.field_samples_revision.saturating_add(1);
                    clear_prep_receipt = true;
                    cleared_active_session = true;
                }
            }
        }
        if clear_prep_receipt {
            let mut prep = ctx.current_live_preparation_receipt.write().await;
            if prep.as_ref().is_some_and(|r| r.run_id == run_id) {
                *prep = None;
            }
            let mut reattach = ctx.accepted_run_reattach_identity.write().await;
            if reattach.as_ref().is_some_and(|r| r.run_id == run_id) {
                *reattach = None;
            }
        }
    }

    // Evict in-memory data-plane caches so deleted modes/meshes are never served from cache.
    state.quantity_data_plane.clear_all().await;

    Ok(Json(DeletedAnalysisRunResponse {
        schema_version: "deleted_analysis_run.v1".to_string(),
        run_id: summary.run_id,
        deleted: true,
        deleted_solution_sets: summary.deleted_solution_sets,
        removed_bytes_estimate: summary.removed_bytes_estimate,
        cleared_active_session,
    }))
}

#[utoipa::path(
    post,
    path = "/v2/analysis/runs/{run_id}/recover-modal-publication",
    params(
        ("run_id" = String, Path, description = "Target accepted analysis run ID")
    ),
    request_body = RecoverModalPublicationRequest,
    responses(
        (
            status = 200,
            description = "Recovered modal generation published or replayed as closed failed SolutionSet",
            body = RecoverModalPublicationResponse
        ),
        (status = 400, description = "Invalid run_id or recovery request parameters"),
        (status = 404, description = "Persistent session store or run_id not found"),
        (status = 409, description = "Recovery preconditions failed, lease or generation verification failed, or conflicting recovery exists")
    ),
    tag = "analysis"
)]
pub async fn recover_modal_publication_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Json(request): Json<RecoverModalPublicationRequest>,
) -> Result<Json<RecoverModalPublicationResponse>, ApiError> {
    if run_id == "current"
        || run_id == "run:current"
        || run_id.ends_with(":current")
        || fullmag_session::repository_path::validate_store_id(&run_id).is_err()
    {
        return Err(ApiError::bad_request(format!(
            "invalid run_id for modal publication recovery: '{run_id}'"
        )));
    }
    if fullmag_session::repository_path::validate_store_id(&request.task_id).is_err()
        || fullmag_session::repository_path::validate_store_id(&request.attempt_id).is_err()
        || request.ownership_epoch == 0
        || request.reason.trim().is_empty()
        || request.reason.trim() != request.reason
        || request.reason.len() > 1024
        || request.reason.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request(
            "invalid modal publication recovery request parameters",
        ));
    }

    let Some(store_root) = state.submit_store_root.clone().filter(|p| p.is_dir()) else {
        return Err(ApiError::not_found(format!(
            "run '{run_id}' cannot be recovered because persistent session storage is not configured"
        )));
    };
    if !store_root.join("runs").join(&run_id).is_dir() {
        return Err(ApiError::not_found(format!(
            "analysis run '{run_id}' not found in persistent session storage"
        )));
    }

    let run_id_clone = run_id.clone();
    let response = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let store = SessionStore::open_existing(&store_root)?;
        recover_modal_publication(&store, &run_id_clone, &request)
    })
    .await
    .map_err(|err| ApiError::internal(format!("modal publication recovery task panicked: {err}")))?
    .map_err(|err| {
        if err.chain().any(|cause| cause.is::<StoreWriterBusy>()) {
            ApiError::conflict_with_code(
                "store_writer_busy",
                format!("session store writer is busy during modal publication recovery: {err:#}"),
            )
        } else {
            ApiError::conflict(format!("{err:#}"))
        }
    })?;

    Ok(Json(response))
}

async fn read_run_scoped_frequency_domain_json(
    state: &Arc<AppState>,
    run_id: &str,
    query: &RunScopedFolderQuery,
    schema_version: &str,
    artifact_paths: &[&str],
    resource_key_suffix: &str,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    let targets_driven_response = artifact_paths
        .iter()
        .any(|path| path.starts_with("response/") || path.starts_with("fmr/"));
    let source = if targets_driven_response {
        let dir = crate::router_v2::handlers::analysis::sessionless_data::resolve_run_or_folder_artifact_dir(
            state,
            run_id,
            query.folder_path.as_deref(),
            query.project_id.as_deref(),
        )
        .await?;
        tokio::task::spawn_blocking(move || ModalArtifactSource::from_local_root(dir))
            .await
            .map_err(|e| {
                ApiError::internal(format!("capture local driven-response source failed: {e}"))
            })??
    } else {
        resolve_run_or_folder_modal_source(
            state,
            run_id,
            query.folder_path.as_deref(),
            query.project_id.as_deref(),
        )
        .await?
    };

    let run_id_owned = run_id.to_string();
    let schema_owned = schema_version.to_string();
    let paths_owned: Vec<String> = artifact_paths.iter().map(|s| (*s).to_string()).collect();
    let resource_key = format!("/v2/analysis/runs/{run_id}/{resource_key_suffix}");

    tokio::task::spawn_blocking(move || -> Result<FrequencyDomainJsonArtifactResource, ApiError> {
        for rel in &paths_owned {
            if let Some((payload_value, content_digest)) =
                source.read_member_json(rel, MAX_RESULT_ARTIFACT_BYTES)?
            {
                let payload = decode_frequency_domain_artifact_payload(rel, payload_value)?;
                let generation_id = source.generation_id().map(ToOwned::to_owned);
                let generation_status = Some(if let Some(manifest) = source.cas_manifest() {
                    if manifest.owner.run_id == run_id_owned {
                        FrequencyDomainArtifactGenerationStatus::MemberVerifiedOwnerBound
                    } else {
                        FrequencyDomainArtifactGenerationStatus::MemberVerifiedUnbound
                    }
                } else if generation_id.is_some() {
                    FrequencyDomainArtifactGenerationStatus::MemberVerifiedUnbound
                } else {
                    FrequencyDomainArtifactGenerationStatus::LegacyUnverified
                });
                let artifact_set_id = source
                    .generation_id()
                    .map(ToOwned::to_owned)
                    .or_else(|| source.local_root().map(|p| p.to_string_lossy().to_string()));
                return Ok(FrequencyDomainJsonArtifactResource {
                    schema_version: schema_owned,
                    status: "ready".to_string(),
                    artifact_path: rel.clone(),
                    resource_key,
                    payload: Some(payload),
                    revision: Some(content_digest.clone()),
                    generation_id,
                    generation_status,
                    content_digest: Some(content_digest),
                    artifact_set_id,
                    session_id: source
                        .cas_manifest()
                        .map(|m| m.owner.session_id.clone()),
                    run_id: Some(run_id_owned),
                    stage_id: source.cas_manifest().map(|m| m.owner.step_id.clone()),
                    mesh_generation_id: None,
                    missing_reason: None,
                });
            }
        }
        Err(ApiError::not_found(format!(
            "frequency-domain artifact '{}' not found for run '{}'",
            paths_owned.join(" | "),
            run_id_owned
        )))
    })
    .await
    .map_err(|e| ApiError::internal(format!("run-scoped frequency-domain read failed: {e}")))?
    .map(Json)
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/eigen/fourier-spectrum.v1`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/eigen/fourier-spectrum.v1",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Run-scoped FEM Fourier dispersion spectrum I(k, f)", body = FrequencyDomainJsonArtifactResource),
        (status = 404, description = "Run or Fourier spectrum not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_eigen_fourier_spectrum_v1(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    read_run_scoped_frequency_domain_json(
        &state,
        &run_id,
        &query,
        "frequency_domain_eigen_fourier_spectrum.v1",
        &["eigen/fourier_spectrum.v1.json"],
        "frequency-domain/eigen/fourier-spectrum.v1",
    )
    .await
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/eigen/fourier-spectrum.v2`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/eigen/fourier-spectrum.v2",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Run-scoped FEM normalized Fourier dispersion spectrum v2 I(k, f)", body = FrequencyDomainJsonArtifactResource),
        (status = 404, description = "Run or Fourier spectrum v2 not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_eigen_fourier_spectrum_v2(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    read_run_scoped_frequency_domain_json(
        &state,
        &run_id,
        &query,
        "frequency_domain_eigen_fourier_spectrum.v2",
        &["eigen/fourier_spectrum.v2.json"],
        "frequency-domain/eigen/fourier-spectrum.v2",
    )
    .await
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunScopedFourierKQuery {
    #[serde(default)]
    pub folder_path: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kx: f64,
    pub ky: f64,
    pub kz: f64,
    #[serde(default)]
    pub f_min_hz: Option<f64>,
    #[serde(default)]
    pub f_max_hz: Option<f64>,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub cluster_tol_hz: Option<f64>,
    #[serde(default)]
    pub generation_id: Option<String>,
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/eigen/fourier-query`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/eigen/fourier-query",
    params(("run_id" = String, Path), RunScopedFolderQuery, EigenFourierKQueryParams),
    responses(
        (status = 200, description = "Run-scoped generation-pinned wavevector k mode candidate ranking", body = EigenFourierKQueryResponse),
        (status = 404, description = "Run or Fourier spectrum not found"),
        (status = 409, description = "Requested generation_id does not match run generation"),
    ),
    tag = "analysis"
)]
pub async fn query_sessionless_run_eigen_fourier_k(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFourierKQuery>,
) -> Result<Json<EigenFourierKQueryResponse>, ApiError> {
    let source = resolve_run_or_folder_modal_source(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let run_id_owned = run_id.clone();
    let k_params = EigenFourierKQueryParams {
        kx: query.kx,
        ky: query.ky,
        kz: query.kz,
        f_min_hz: query.f_min_hz,
        f_max_hz: query.f_max_hz,
        component: query.component,
        cluster_tol_hz: query.cluster_tol_hz,
        generation_id: query.generation_id,
    };
    tokio::task::spawn_blocking(move || -> Result<EigenFourierKQueryResponse, ApiError> {
        evaluate_fourier_k_query_from_source(&source, Some(run_id_owned), &k_params)
    })
    .await
    .map_err(|e| ApiError::internal(format!("run-scoped fourier k-query failed: {e}")))?
    .map(Json)
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/eigen/spectrum.v2`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/eigen/spectrum.v2",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Run-scoped eigen spectrum v2 resource", body = FrequencyDomainJsonArtifactResource),
        (status = 404, description = "Run or eigen spectrum v2 not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_eigen_spectrum_v2(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    read_run_scoped_frequency_domain_json(
        &state,
        &run_id,
        &query,
        "frequency_domain_eigen_spectrum.v1",
        &["eigen/spectrum.v2.json"],
        "frequency-domain/eigen/spectrum.v2",
    )
    .await
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/eigen/diagnostics/solver.v1`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/eigen/diagnostics/solver.v1",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Run-scoped modal solver diagnostics v1 resource", body = FrequencyDomainJsonArtifactResource),
        (status = 404, description = "Run or modal solver diagnostics not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_eigen_solver_diagnostics_v1(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    read_run_scoped_frequency_domain_json(
        &state,
        &run_id,
        &query,
        "frequency_domain_eigen_solver_diagnostics.v1",
        &["eigen/diagnostics/solver.v1.json"],
        "frequency-domain/eigen/diagnostics/solver.v1",
    )
    .await
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/response/magnetic-sweep`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/response/magnetic-sweep",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Run-scoped driven frequency-response susceptibility sweep", body = FrequencyDomainJsonArtifactResource),
        (status = 404, description = "Run or magnetic sweep not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_response_magnetic_sweep(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    read_run_scoped_frequency_domain_json(
        &state,
        &run_id,
        &query,
        "frequency_domain_response_sweep_resource.v1",
        &[
            "response/magnetic_response_sweep.v3.json",
            "response/magnetic_response_sweep.v2.json",
            "response/magnetic_response_sweep.v1.json",
        ],
        "frequency-domain/response/magnetic-sweep",
    )
    .await
}

/// `GET /v2/analysis/runs/:run_id/frequency-domain/fmr/peaks`
#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/frequency-domain/fmr/peaks",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Run-scoped FMR peak summary", body = FrequencyDomainJsonArtifactResource),
        (status = 404, description = "Run or FMR peaks not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_fmr_peaks(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<FrequencyDomainJsonArtifactResource>, ApiError> {
    read_run_scoped_frequency_domain_json(
        &state,
        &run_id,
        &query,
        "frequency_domain_fmr_peaks_resource.v1",
        &["fmr/peaks.v1.json", "response/fmr_peaks.v1.json"],
        "frequency-domain/fmr/peaks",
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{Method, Request, StatusCode},
    };
    use fullmag_session::{
        FmsRunCatalog, FmsRunIntent, FmsTaskCatalogEntry, FmsTaskLifecycle, FmsTaskReadiness,
        FMS_RUN_CATALOG_SCHEMA,
    };
    use serde_json::json;
    use tower::ServiceExt;

    use crate::router_v2::build_v2_router;

    fn write_cartesian_mode(dir: &Path, sample: u32, mode: u32, length: usize) -> PathBuf {
        let metadata = dir.join(format!("eigen/modes/sample_{sample:04}/mode_{mode:04}.json"));
        let chunk = format!("eigen/mode_fields.zarr/sample_{sample:04}/mode_{mode:04}/vector_xyz_complex/0.0.0");
        let bytes = serde_json::to_vec(&json!({
            "sample_index": sample, "raw_mode_index": mode, "component_count": 3,
            "complex_pair_count": 3, "payload_value_count": 6,
            "component_basis": "global_xyz", "zarr_chunk_path": chunk,
            "source_mesh_identity": {"topology_fingerprint": "fixture", "indexing": "full_domain_node_order", "node_count": 1},
            "available_views": ["complex", "real", "imag", "phase", "abs", "phase_rotated_real"],
            "default_view": "complex", "default_phase_rad": 0.0
        })).unwrap();
        let payload = dir.join(chunk);
        std::fs::create_dir_all(metadata.parent().unwrap()).unwrap();
        std::fs::create_dir_all(payload.parent().unwrap()).unwrap();
        std::fs::write(&metadata, bytes).unwrap();
        std::fs::write(payload, vec![0u8; length]).unwrap();
        metadata
    }

    fn seed_run_with_fourier(
        store: &SessionStore,
        store_path: &Path,
        run_id: &str,
        lifecycle: FmsTaskLifecycle,
        n_modes: usize,
    ) {
        let intent = FmsRunIntent::new(
            run_id,
            format!("intent-{run_id}"),
            json!({
                "run_id": run_id,
                "snapshot": { "project_id": "proj-cofeb" },
                "requested_execution": { "backend": "fem", "device": "gpu", "precision": "double" }
            }),
        );
        store.commit_run_intent(&intent).unwrap();

        let task_id = format!("task-eigen-{run_id}");
        let catalog = FmsRunCatalog {
            schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
            run_id: run_id.into(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            tasks: vec![FmsTaskCatalogEntry {
                task_id: task_id.clone(),
                input_fingerprint: "a".repeat(64),
                lifecycle,
                readiness: FmsTaskReadiness::Ready,
                observation: None,
                attempt_id: Some("attempt-1".into()),
                ownership_epoch: Some(1),
                resolved_input_fingerprint: None,
                artifact_ids: Vec::new(),
                resource_id: None,
                coordinator_watermark: None,
                coordinator_genesis: None,
            }],
        };
        store.commit_run_catalog(&catalog).unwrap();

        let analysis_dir = store_path
            .join("runs")
            .join(run_id)
            .join("worker-attempts")
            .join(&task_id)
            .join("attempt-1")
            .join("epoch-1")
            .join("analysis");
        let eigen_dir = analysis_dir.join("eigen");
        std::fs::create_dir_all(&eigen_dir).unwrap();

        let modes: Vec<serde_json::Value> = (0..n_modes)
            .map(|i| {
                json!({
                    "mode_index": i,
                    "frequency_hz": (1.05 + 0.05 * i as f64) * 1e9,
                    "intensity_total": [0.1, 1.0, 0.1],
                    "intensity_by_component": { "x": [0.1, 1.0, 0.1] }
                })
            })
            .collect();
        let fourier = json!({
            "schema_version": "eigen_fourier_spectrum.v1",
            "weighting": "fem_volume",
            "components": ["x"],
            "k_vectors_rad_per_m": [[-10.0e6, 0.0, 0.0], [0.0, 0.0, 0.0], [10.0e6, 0.0, 0.0]],
            "modes": modes
        });
        std::fs::write(
            eigen_dir.join("fourier_spectrum.v1.json"),
            serde_json::to_vec(&fourier).unwrap(),
        )
        .unwrap();
        std::fs::write(
            eigen_dir.join("mode_output_selection.v1.json"),
            serde_json::to_vec(&json!({ "saved_mode_indices": [0, 1] })).unwrap(),
        )
        .unwrap();
        for mode in [0, 1] {
            write_cartesian_mode(eigen_dir.parent().unwrap(), 0, mode, 48);
        }
    }

    #[tokio::test]
    async fn list_read_and_delete_multi_run_analysis_catalog_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("session-store");
        let store = SessionStore::open(&store_path).unwrap();

        seed_run_with_fourier(&store, &store_path, "run-done-a", FmsTaskLifecycle::Succeeded, 4);
        seed_run_with_fourier(&store, &store_path, "run-done-b", FmsTaskLifecycle::Succeeded, 8);
        seed_run_with_fourier(&store, &store_path, "run-active-c", FmsTaskLifecycle::Running, 2);

        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store_path.clone());
        let app = build_v2_router().with_state(state);

        // 1. GET /v2/analysis/runs lists all 3 runs with capabilities & safe deletion flags
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body: AnalysisRunCatalogResponse =
            serde_json::from_slice(&to_bytes(list_resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(list_body.total_runs, 3);
        let run_a = list_body.runs.iter().find(|r| r.run_id == "run-done-a").unwrap();
        assert!(run_a.capabilities.has_fourier_spectrum);
        assert_eq!(run_a.mode_count, Some(4));
        assert_eq!(run_a.saved_mode_count, Some(2));
        assert_eq!(run_a.k_point_count, Some(3));
        assert!(run_a.can_delete);
        let run_c = list_body.runs.iter().find(|r| r.run_id == "run-active-c").unwrap();
        assert!(!run_c.can_delete);

        // 2. GET per-run fourier-spectrum.v1 bridges worker-attempts/<task>/.../analysis
        let spec_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs/run-done-b/frequency-domain/eigen/fourier-spectrum.v1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(spec_resp.status(), StatusCode::OK);
        let spec_val: serde_json::Value =
            serde_json::from_slice(&to_bytes(spec_resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(spec_val["status"], "ready");
        assert_eq!(spec_val["payload"]["modes"].as_array().unwrap().len(), 8);

        // 3. DELETE running run is rejected with 409 Conflict
        let conflict_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/v2/analysis/runs/run-active-c")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
        assert!(store_path.join("runs").join("run-active-c").is_dir());

        // 4. DELETE completed run succeeds (200 OK) and removes disk files
        let del_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/v2/analysis/runs/run-done-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        let del_body: DeletedAnalysisRunResponse =
            serde_json::from_slice(&to_bytes(del_resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert!(del_body.deleted);
        assert!(del_body.removed_bytes_estimate > 0);
        assert!(!store_path.join("runs").join("run-done-a").exists());

        // 5. Re-deleting removed run returns 404 Not Found
        let not_found_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/v2/analysis/runs/run-done-a")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(not_found_resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn run_scoped_fourier_k_query_parses_numeric_query_and_detects_mode_field_available() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("session-store");
        let store = SessionStore::open(&store_path).unwrap();
        seed_run_with_fourier(&store, &store_path, "run-kquery", FmsTaskLifecycle::Succeeded, 2);

        let eigen_dir = store_path
            .join("runs")
            .join("run-kquery")
            .join("worker-attempts")
            .join("task-eigen-run-kquery")
            .join("attempt-1")
            .join("epoch-1")
            .join("analysis")
            .join("eigen");
        // Clear seeded Zarr mode files so only mode 0 has a backed field (via vector.bin)
        // while mode 1 remains strictly spectrum-only.
        let _ = std::fs::remove_dir_all(eigen_dir.join("mode_fields.zarr"));
        let _ = std::fs::remove_file(eigen_dir.join("modes/sample_0000/mode_0001.json"));
        std::fs::write(
            eigen_dir.join("spectrum.v2.json"),
            serde_json::to_vec(&json!({
                "schema_version": "eigen_spectrum.v2",
                "samples": [{
                    "sample_index": 0,
                    "modes": [
                        { "index": 0, "mode_field_available": true, "mode_field_id": "analysis:eigen:sample-0000:mode-0000" },
                        { "index": 1, "mode_field_available": false }
                    ]
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mode_dir = eigen_dir.join("mode_fields/sample_0000/mode_0000");
        std::fs::create_dir_all(&mode_dir).unwrap();
        let vector: Vec<u8> = [1.0_f64, 0.0, 0.0, 0.0, 0.0, 0.0]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect();
        std::fs::write(mode_dir.join("vector.bin"), vector).unwrap();
        let metadata_dir = eigen_dir.join("modes/sample_0000");
        std::fs::create_dir_all(&metadata_dir).unwrap();
        std::fs::write(
            metadata_dir.join("mode_0000.json"),
            serde_json::to_vec(&json!({
                "value_kind": "complex_spatial_vector",
                "component_basis": "global_xyz",
                "component_count": 3,
                "complex_pair_count": 3,
                "payload_value_count": 6,
                "compatibility_binary_payload_path": "eigen/mode_fields/sample_0000/mode_0000/vector.bin"
            })).unwrap(),
        ).unwrap();

        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store_path.clone());
        let app = build_v2_router().with_state(state);

        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs/run-kquery/frequency-domain/eigen/fourier-query?kx=10000000&ky=0&kz=0&component=total")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(body["status"], "ready");
        assert_eq!(body["run_id"], "run-kquery");
        let candidates = body["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        let m0 = candidates.iter().find(|c| c["mode_index"] == 0).unwrap();
        let m1 = candidates.iter().find(|c| c["mode_index"] == 1).unwrap();
        assert_eq!(m0["field_available"], true);
        assert_eq!(m1["field_available"], false);
    }

    #[tokio::test]
    async fn http_post_recover_modal_publication_recovers_gpu_run_and_maps_errors() {
        let fx = crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt(true);
        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state).unwrap().submit_store_root =
            Some(fx.store.root().to_path_buf());
        let app = build_v2_router().with_state(state);

        let payload = serde_json::to_vec(&RecoverModalPublicationRequest {
            task_id: fx.task_id.clone(),
            attempt_id: fx.attempt_id.clone(),
            ownership_epoch: fx.ownership_epoch,
            reason: "HTTP GPU modal publication recovery test".into(),
        })
        .unwrap();

        // 1. First POST recovers GPU modal generation with already_recovered == false.
        let first_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v2/analysis/runs/{}/recover-modal-publication", fx.run_id))
                    .header("content-type", "application/json")
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first_resp.status(), StatusCode::OK);
        let first_body: RecoverModalPublicationResponse =
            serde_json::from_slice(&to_bytes(first_resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert!(!first_body.already_recovered);
        assert_eq!(first_body.generation_id, fx.generation_id);
        assert!(first_body.solution_set_id.starts_with("recovered-modal-"));

        // 2. Second POST is idempotent with already_recovered == true.
        let second_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v2/analysis/runs/{}/recover-modal-publication", fx.run_id))
                    .header("content-type", "application/json")
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second_resp.status(), StatusCode::OK);
        let second_body: RecoverModalPublicationResponse =
            serde_json::from_slice(&to_bytes(second_resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert!(second_body.already_recovered);
        assert_eq!(second_body.solution_set_id, first_body.solution_set_id);

        // 3. Invalid symbolic run_id returns 400 Bad Request; unknown run returns 404 Not Found.
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/analysis/runs/current/recover-modal-publication")
                    .header("content-type", "application/json")
                    .body(Body::from(payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        let missing_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/analysis/runs/run-does-not-exist/recover-modal-publication")
                    .header("content-type", "application/json")
                    .body(Body::from(payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

        // 4. Tampered generation member on disk returns 409 Conflict via HTTP.
        let tampered_fx = crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt(true);
        let gen_hex = tampered_fx.generation_id.strip_prefix("sha256:").unwrap();
        let member_path = tampered_fx
            .attempt_dir
            .join("frequency_domain/generations")
            .join(gen_hex)
            .join("eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0");
        let mut bytes = std::fs::read(&member_path).unwrap();
        bytes[0] ^= 0xff;
        std::fs::write(&member_path, bytes).unwrap();
        let mut tampered_state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut tampered_state).unwrap().submit_store_root =
            Some(tampered_fx.store.root().to_path_buf());
        let tampered_app = build_v2_router().with_state(tampered_state);
        let tampered_payload = serde_json::to_vec(&RecoverModalPublicationRequest {
            task_id: tampered_fx.task_id.clone(),
            attempt_id: tampered_fx.attempt_id.clone(),
            ownership_epoch: tampered_fx.ownership_epoch,
            reason: "tampered HTTP test".into(),
        })
        .unwrap();
        let conflict_resp = tampered_app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!(
                        "/v2/analysis/runs/{}/recover-modal-publication",
                        tampered_fx.run_id
                    ))
                    .header("content-type", "application/json")
                    .body(Body::from(tampered_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);

        // 5. OpenAPI v2 contract exposes path and request/response schemas.
        let openapi = crate::openapi_v2::openapi_json();
        assert!(openapi["paths"]["/v2/analysis/runs/{run_id}/recover-modal-publication"]["post"]
            .is_object());
        assert!(openapi["components"]["schemas"]["RecoverModalPublicationRequest"].is_object());
        assert!(openapi["components"]["schemas"]["RecoverModalPublicationResponse"].is_object());
    }

    #[tokio::test]
    async fn cas_modal_runs_serve_catalog_fourier_current_and_fmvp5_when_attempt_dir_deleted_and_delete_frees_cas() {
        use crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt;
        use fullmag_application::MODAL_EIGEN_MANIFEST_SCHEMA_V2;
        use fullmag_runner::artifact_generation::{publish_immutable, PublicationOwner};
        use fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;

        let fixture = setup_failed_modal_attempt(false);
        let gen_hex = fixture
            .generation_id
            .strip_prefix("sha256:")
            .expect("prefixed generation id");
        let gen_dir = fixture
            .generation_root
            .join(GENERATION_DIRECTORY)
            .join(gen_hex);

        // Build a matching 4-node FEM mesh + mode metadata + Zarr chunk + Fourier spectrum
        // so both FMVP v5 field vector, FMMT v2 mesh, Fourier, and spectrum endpoints serve end-to-end.
        let fem_mesh = fullmag_runner::FemMeshPayload {
            mesh_name: "cas-modal-mesh".into(),
            mesh_id: "mesh:cas-modal-mesh".into(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: Some("mesh-gen-cas-1".into()),
            per_domain_quality: std::collections::HashMap::new(),
            build_report: None,
        };
        let mesh_fp = fullmag_runner::fem_mesh_topology_fingerprint(&fem_mesh);
        let mesh_bytes = serde_json::to_vec(&fem_mesh).unwrap();

        // 4 nodes * 3 components * 2 (real, imag) f64 = 24 f64 = 192 bytes.
        let mut zarr_bytes = Vec::with_capacity(24 * 8);
        for i in 0..24 {
            zarr_bytes.extend_from_slice(&((i + 1) as f64 * 0.25).to_le_bytes());
        }
        let zarr_rel = "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0";
        let mode_meta_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_mode_artifact.v2",
            "sample_index": 0,
            "mode_index": 0,
            "component_count": 3,
            "complex_pair_count": 12,
            "payload_value_count": 24,
            "available_views": ["complex", "amplitude", "real", "imag", "phase", "phase_rotated_real"],
            "default_view": "phase_rotated_real",
            "default_phase_rad": 0.0,
            "component_basis": "global_xyz",
            "zarr_chunk_path": zarr_rel,
            "source_mesh_identity": {
                "indexing": "full_domain_node_order",
                "topology_fingerprint": mesh_fp,
                "node_count": 4
            }
        }))
        .unwrap();
        let fourier_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_fourier_spectrum.v1",
            "weighting": "fem_volume",
            "components": ["x"],
            "k_vectors_rad_per_m": [[0.0, 0.0, 0.0], [1.0e6, 0.0, 0.0]],
            "modes": [
                {"mode_index": 0, "frequency_hz": 1.1e9, "intensity_total": [1.0, 0.5], "intensity_by_component": {"x": [1.0, 0.5]}},
                {"mode_index": 1, "frequency_hz": 2.3e9, "intensity_total": [0.2, 0.9], "intensity_by_component": {"x": [0.2, 0.9]}}
            ]
        }))
        .unwrap();
        let sel_bytes = serde_json::to_vec(&json!({ "saved_mode_indices": [0] })).unwrap();

        let owner = PublicationOwner {
            run_id: fixture.run_id.clone(),
            stage_id: fixture.step_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        let augmented_commit = publish_immutable(
            &fixture.generation_root,
            Some(owner),
            vec![
                (
                    "frequency_domain/manifest.v1.json".into(),
                    std::fs::read(gen_dir.join("frequency_domain/manifest.v1.json")).unwrap(),
                ),
                (
                    "eigen/diagnostics/solver.v1.json".into(),
                    std::fs::read(gen_dir.join("eigen/diagnostics/solver.v1.json")).unwrap(),
                ),
                (
                    "eigen/spectrum.v2.json".into(),
                    std::fs::read(gen_dir.join("eigen/spectrum.v2.json")).unwrap(),
                ),
                ("eigen/fourier_spectrum.v1.json".into(), fourier_bytes.clone()),
                ("eigen/mode_output_selection.v1.json".into(), sel_bytes),
                ("eigen/modes/sample_0000/mode_0000.json".into(), mode_meta_bytes),
                (zarr_rel.into(), zarr_bytes.clone()),
                ("metadata.json".into(), mesh_bytes),
            ],
        )
        .expect("republish augmented immutable modal generation");

        let recovery = recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "recover full modal generation before attempt dir deletion".into(),
            },
        )
        .expect("recover modal publication");
        assert_eq!(recovery.generation_id, augmented_commit.generation_id);

        // Identify the member CAS blobs before removing worker-attempts/.
        let zarr_hash = fullmag_session::hex_sha256(&zarr_bytes);
        let fourier_hash = fullmag_session::hex_sha256(&fourier_bytes);
        let solution_set = fixture
            .store
            .solution_sets()
            .read(&recovery.solution_set_id)
            .unwrap()
            .expect("recovered solution set must exist");
        let manifest_object_ref = solution_set.members[0]
            .artifacts
            .iter()
            .find(|a| {
                a.schema_id == format!(
                    "{}@{}",
                    fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID,
                    fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_VERSION
                )
            })
            .expect("modal manifest ref in SolutionSet")
            .object_ref
            .clone();
        let manifest_bytes = fixture.store.cas().get(&manifest_object_ref).unwrap().unwrap();
        let manifest_val: serde_json::Value = serde_json::from_slice(&manifest_bytes).unwrap();
        assert_eq!(manifest_val["schema_version"], MODAL_EIGEN_MANIFEST_SCHEMA_V2);

        // Delete the entire worker-attempts/ directory on disk!
        let worker_attempts_dir = fixture
            .store
            .root()
            .join("runs")
            .join(&fixture.run_id)
            .join("worker-attempts");
        std::fs::remove_dir_all(&worker_attempts_dir).expect("delete worker-attempts directory");
        assert!(!worker_attempts_dir.exists());

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let state = {
            let mut s = (*state).clone();
            s.submit_store_root = Some(fixture.store.root().to_path_buf());
            // Bind active current session to the recovered failed modal run WITHOUT any local artifact_dir.
            let mut snap = state.current_live_state.read().await.clone().unwrap();
            snap.session.session_id = fixture.session_id.clone();
            snap.session.run_id = fixture.run_id.clone();
            snap.run = Some(crate::types::RunManifest {
                run_id: fixture.run_id.clone(),
                session_id: fixture.session_id.clone(),
                status: "failed".into(),
                total_steps: 0,
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir: String::new(),
            });
            snap.fem_mesh = Some(crate::shared_mesh::SharedFemMesh::from(fem_mesh.clone()));
            *s.current_live_state.write().await = Some(snap);
            Arc::new(s)
        };
        let app = build_v2_router().with_state(state.clone());

        // 1. GET /v2/analysis/runs lists recovered run with recovery fields & CAS-derived capabilities.
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_bytes = to_bytes(list_resp.into_body(), 1024 * 1024).await.unwrap();
        let catalog: AnalysisRunCatalogResponse = serde_json::from_slice(&list_bytes).unwrap();
        let item = catalog
            .runs
            .iter()
            .find(|r| r.run_id == fixture.run_id)
            .expect("recovered run must appear in catalog");
        assert_eq!(item.lifecycle, "failed");
        assert_eq!(item.recovery_status.as_deref(), Some("recovered"));
        assert_eq!(
            item.recovered_generation_id.as_deref(),
            Some(augmented_commit.generation_id.as_str())
        );
        assert!(item.failure_reason.as_deref().is_some_and(|s| s.contains("modal completion")));
        assert!(item.capabilities.has_eigenmodes);
        assert!(item.capabilities.has_fourier_spectrum);
        assert_eq!(item.mode_count, Some(2));
        assert_eq!(item.saved_mode_count, Some(1));
        assert_eq!(item.saved_mode_indices_by_sample, Some(BTreeMap::from([("0".into(), vec![0])])));
        assert_eq!(item.k_point_count, Some(2));

        // 2. Run-scoped Fourier spectrum, datasets, and FMVP v5 / FMMT v2 endpoints serve from CAS.
        let fourier_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/{}/frequency-domain/eigen/fourier-spectrum.v1",
                        fixture.run_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fourier_resp.status(), StatusCode::OK);

        let query_path = format!(
            "/v2/analysis/runs/{}/frequency-domain/eigen/fourier-query?kx=1000000&ky=0&kz=0&component=x",
            fixture.run_id
        );
        let get_query = |generation: &str| {
            Request::builder()
                .uri(format!("{query_path}&generation_id={generation}"))
                .body(Body::empty())
                .unwrap()
        };
        let response = app.clone()
            .oneshot(get_query(&augmented_commit.generation_id))
            .await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let query: serde_json::Value = serde_json::from_slice(
            &to_bytes(response.into_body(), 1024 * 1024).await.unwrap()
        ).unwrap();
        assert_eq!(query["generation_id"], augmented_commit.generation_id);
        assert_eq!(query["resolved_k_index"], 1);
        assert_eq!(query["candidates"][0]["mode_index"], 1);
        let stale = app.clone()
            .oneshot(get_query(&format!("sha256:{}", "0".repeat(64))))
            .await.unwrap();
        assert_eq!(stale.status(), StatusCode::CONFLICT);

        let datasets_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v2/analysis/runs/{}/datasets", fixture.run_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(datasets_resp.status(), StatusCode::OK);

        let fmvp_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/{}/fields/analysis:eigen:sample-0000:mode-0000/samples/vector",
                        fixture.run_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fmvp_resp.status(), StatusCode::OK);
        let fmvp_bytes = to_bytes(fmvp_resp.into_body(), 1024 * 1024).await.unwrap();
        assert!(fmvp_bytes.starts_with(b"FMVP"), "expected FMVP binary frame");

        let fmmt_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/{}/fields/analysis:eigen:sample-0000:mode-0000/mesh",
                        fixture.run_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fmmt_resp.status(), StatusCode::OK);

        // 3. Current-session endpoints ALSO serve the recovered run from CAS when worker-attempts/ is gone.
        for path in [
            "/v2/sessions/current/analysis/eigen/spectrum.v2",
            "/v2/sessions/current/analysis/frequency-domain/eigen/fourier-spectrum.v1",
            "/v2/sessions/current/analysis/frequency-domain/eigen/mode-field/0/0/meta",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::GET)
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "GET {path} should succeed from CAS");
        }
        let cur_vec_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/sessions/current/data/fields/analysis:eigen:sample-0000:mode-0000/samples/vector?expected_artifact_generation_id={}",
                        augmented_commit.generation_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cur_vec_resp.status(), StatusCode::OK);

        // 4. Clear active session run binding so DELETE /v2/analysis/runs/{run_id} is allowed,
        // delete the run, and verify gc_preview() flags member CAS blobs as reclaimable.
        {
            let mut guard = state.current_live_state.write().await;
            if let Some(snap) = guard.as_mut() {
                snap.run = None;
                snap.session.run_id.clear();
            }
        }
        let delete_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/v2/analysis/runs/{}", fixture.run_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(delete_resp.status(), StatusCode::OK);

        let gc_plan = fixture.store.gc_preview().expect("gc_preview after delete");
        assert!(
            gc_plan.candidates.iter().any(|h| h == &zarr_hash),
            "Zarr chunk CAS object must be reclaimable after deleting run"
        );
        assert!(
            gc_plan.candidates.iter().any(|h| h == &fourier_hash),
            "Fourier spectrum CAS object must be reclaimable after deleting run"
        );
        assert!(
            gc_plan.candidates.iter().any(|h| h == &manifest_object_ref),
            "Modal manifest v2 CAS object must be reclaimable after deleting run"
        );
    }

    #[tokio::test]
    async fn cas_modal_runs_serve_spectrum_v2_and_solver_diagnostics_v1_from_cas() {
        use crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt;
        use fullmag_runner::artifact_generation::{publish_immutable, PublicationOwner};
        use fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;

        let fixture = setup_failed_modal_attempt(false);
        let gen_hex = fixture
            .generation_id
            .strip_prefix("sha256:")
            .expect("prefixed generation id");
        let gen_dir = fixture
            .generation_root
            .join(GENERATION_DIRECTORY)
            .join(gen_hex);

        let mut solver_diag: serde_json::Value = serde_json::from_slice(
            &std::fs::read(gen_dir.join("eigen/diagnostics/solver.v1.json")).unwrap(),
        )
        .unwrap();
        solver_diag["schema_version"] =
            json!("frequency_domain_modal_solver_diagnostics.v1");
        solver_diag["window_complete"] = json!(false);
        solver_diag["frequency_window_complete"] = json!(false);
        solver_diag["truncated_by_requested_count"] = json!(true);
        solver_diag["certified_mode_count"] = json!(230);
        solver_diag["accepted_mode_count"] = json!(160);
        solver_diag["requested_mode_count"] = json!(160);
        solver_diag["spectrum_completeness"] = json!("incomplete_window");
        solver_diag["mode_count"] = json!(160);

        let mut spectrum_v2: serde_json::Value = serde_json::from_slice(
            &std::fs::read(gen_dir.join("eigen/spectrum.v2.json")).unwrap(),
        )
        .unwrap();
        spectrum_v2["window_complete"] = json!(false);
        spectrum_v2["spectrum_completeness"] = json!("incomplete_window");
        spectrum_v2["mode_count"] = json!(160);

        let owner = PublicationOwner {
            run_id: fixture.run_id.clone(),
            stage_id: fixture.step_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        let commit = publish_immutable(
            &fixture.generation_root,
            Some(owner),
            vec![
                (
                    "frequency_domain/manifest.v1.json".into(),
                    std::fs::read(gen_dir.join("frequency_domain/manifest.v1.json")).unwrap(),
                ),
                (
                    "eigen/diagnostics/solver.v1.json".into(),
                    serde_json::to_vec(&solver_diag).unwrap(),
                ),
                (
                    "eigen/spectrum.v2.json".into(),
                    serde_json::to_vec(&spectrum_v2).unwrap(),
                ),
            ],
        )
        .expect("republish modal generation with incomplete-window diagnostics");

        let recovery = recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "recover incomplete-window modal generation".into(),
            },
        )
        .expect("recover modal publication");
        assert_eq!(recovery.generation_id, commit.generation_id);

        std::fs::remove_dir_all(
            fixture
                .store
                .root()
                .join("runs")
                .join(&fixture.run_id)
                .join("worker-attempts"),
        )
        .expect("delete worker-attempts directory");

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let state = {
            let mut s = (*state).clone();
            s.submit_store_root = Some(fixture.store.root().to_path_buf());
            let mut snap = state.current_live_state.read().await.clone().unwrap();
            snap.session.session_id = fixture.session_id.clone();
            snap.session.run_id = fixture.run_id.clone();
            snap.run = Some(crate::types::RunManifest {
                run_id: fixture.run_id.clone(),
                session_id: fixture.session_id.clone(),
                status: "failed".into(),
                total_steps: 0,
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir: String::new(),
            });
            *s.current_live_state.write().await = Some(snap);
            Arc::new(s)
        };
        let app = build_v2_router().with_state(state);

        let run_spec_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/{}/frequency-domain/eigen/spectrum.v2",
                        fixture.run_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(run_spec_resp.status(), StatusCode::OK);
        let run_spec_json: serde_json::Value = serde_json::from_slice(
            &to_bytes(run_spec_resp.into_body(), 1024 * 1024).await.unwrap(),
        )
        .unwrap();
        assert_eq!(run_spec_json["status"], "ready");
        assert_eq!(run_spec_json["payload"]["window_complete"], false);
        assert_eq!(
            run_spec_json["payload"]["spectrum_completeness"],
            "incomplete_window"
        );
        assert_eq!(run_spec_json["payload"]["mode_count"], 160);

        for uri in [
            format!(
                "/v2/analysis/runs/{}/frequency-domain/eigen/diagnostics/solver.v1",
                fixture.run_id
            ),
            "/v2/analysis/runs/current/frequency-domain/eigen/diagnostics/solver.v1".to_string(),
            "/v2/analysis/runs/run:current/frequency-domain/eigen/diagnostics/solver.v1".to_string(),
            "/v2/sessions/current/analysis/frequency-domain/eigen/diagnostics/solver.v1"
                .to_string(),
        ] {
            let diag_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::GET)
                        .uri(&uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(diag_resp.status(), StatusCode::OK, "GET {uri} should return 200");
            let diag_json: serde_json::Value = serde_json::from_slice(
                &to_bytes(diag_resp.into_body(), 1024 * 1024).await.unwrap(),
            )
            .unwrap();
            assert_eq!(diag_json["status"], "ready");
            assert_eq!(diag_json["payload"]["window_complete"], false);
            assert_eq!(diag_json["payload"]["truncated_by_requested_count"], true);
            assert_eq!(diag_json["payload"]["certified_mode_count"], 230);
            assert_eq!(diag_json["payload"]["accepted_mode_count"], 160);
        }

        // Also verify current / run:current aliases resolve CAS-only v2/recovered spectrum.v2!
        for alias_uri in [
            "/v2/analysis/runs/current/frequency-domain/eigen/spectrum.v2",
            "/v2/analysis/runs/run:current/frequency-domain/eigen/spectrum.v2",
        ] {
            let alias_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::GET)
                        .uri(alias_uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(alias_resp.status(), StatusCode::OK, "GET {alias_uri} should return 200");
        }
    }

    #[test]
    fn driven_response_manifest_is_not_classified_as_has_eigenmodes() {
        let dir = tempfile::tempdir().unwrap();
        let fd_dir = dir.path().join("frequency_domain");
        std::fs::create_dir_all(&fd_dir).unwrap();
        std::fs::write(
            fd_dir.join("manifest.v1.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": "frequency_domain_manifest.v1",
                "study_product": "driven_response",
            }))
            .unwrap(),
        )
        .unwrap();
        let resp_dir = dir.path().join("response");
        std::fs::create_dir_all(&resp_dir).unwrap();
        std::fs::write(
            resp_dir.join("magnetic_response_sweep.v3.json"),
            b"{}",
        )
        .unwrap();

        let source = ModalArtifactSource::from_local_root(dir.path().to_path_buf()).unwrap();
        let caps = inspect_modal_source_summary(&source).capabilities;
        assert!(caps.has_response);
        assert!(
            !caps.has_eigenmodes,
            "driven_response manifest.v1.json must not mark run as has_eigenmodes"
        );
    }

    #[tokio::test]
    async fn cas_modal_run_preserves_coexisting_driven_response_in_catalog_and_endpoint() {
        use crate::accepted_study_worker::recovered_modal_publication::{
            recover_modal_publication, tests::setup_failed_modal_attempt,
            RecoverModalPublicationRequest,
        };
        use axum::body::Body;
        use axum::http::{Method, Request, StatusCode};
        use tower::ServiceExt;

        let fixture = setup_failed_modal_attempt(false);
        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify modal + driven response coexistence".into(),
            },
        )
        .expect("recover modal publication");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete modal attempt dir");

        // Place a local driven-response sweep alongside the CAS modal run.
        let local_resp_dir = fixture
            .store
            .root()
            .join("runs")
            .join(&fixture.run_id)
            .join("artifacts");
        std::fs::create_dir_all(local_resp_dir.join("response")).unwrap();
        std::fs::write(
            local_resp_dir.join("response/magnetic_response_sweep.v3.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": "magnetic_response_sweep.v3",
                "points": [{
                    "frequency_index": 0,
                    "frequency_hz": 5.0e9,
                    "chi_xx_real": 1.0,
                    "chi_xx_imag": 0.25,
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let base_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let state = {
            let mut s = (*base_state).clone();
            s.submit_store_root = Some(fixture.store.root().to_path_buf());
            Arc::new(s)
        };
        let app = crate::router_v2::build_v2_app(state);

        // 1. Run catalog reports BOTH has_eigenmodes AND has_response plus stage_kinds.
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_bytes = axum::body::to_bytes(list_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let catalog: AnalysisRunCatalogResponse = serde_json::from_slice(&list_bytes).unwrap();
        let item = catalog
            .runs
            .iter()
            .find(|r| r.run_id == fixture.run_id)
            .expect("run present in catalog");
        assert!(item.capabilities.has_eigenmodes, "CAS modal capability preserved");
        assert!(item.capabilities.has_response, "local driven-response capability preserved");
        assert!(
            item.stage_kinds.iter().any(|k| k == "eigenmodes"),
            "stage_kinds should record eigenmodes, got {:?}",
            item.stage_kinds
        );

        // 2. Driven-response endpoint is NOT shadowed by the CAS modal manifest.
        let sweep_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/{}/frequency-domain/response/magnetic-sweep",
                        fixture.run_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            sweep_resp.status(),
            StatusCode::OK,
            "driven response sweep must not be shadowed by CAS modal manifest"
        );
    }

    #[tokio::test]
    async fn list_analysis_runs_resolves_multi_session_active_run_and_session_names() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("session-store");
        let store = SessionStore::open(&store_path).unwrap();

        let seed_session_run = |run_id: &str, session_id: &str, project_id: &str| {
            let intent = FmsRunIntent::new(
                run_id,
                format!("intent-{run_id}"),
                json!({
                    "run_id": run_id,
                    "snapshot": { "project_id": project_id },
                    "parameters": {
                        "live_workspace": { "session_id": session_id }
                    },
                    "requested_execution": { "backend": "fem", "device": "gpu", "precision": "double" }
                }),
            );
            store.commit_run_intent(&intent).unwrap();
            let catalog = FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: vec![FmsTaskCatalogEntry {
                    task_id: format!("task-{run_id}"),
                    input_fingerprint: "b".repeat(64),
                    lifecycle: FmsTaskLifecycle::Succeeded,
                    readiness: FmsTaskReadiness::Ready,
                    observation: None,
                    attempt_id: Some("attempt-1".into()),
                    ownership_epoch: Some(1),
                    resolved_input_fingerprint: None,
                    artifact_ids: Vec::new(),
                    resource_id: None,
                    coordinator_watermark: None,
                    coordinator_genesis: None,
                }],
            };
            store.commit_run_catalog(&catalog).unwrap();
        };

        seed_session_run("run-live-1hole", "session-1hole", "proj-1hole");
        seed_session_run("run-live-2holes", "session-2holes", "proj-2holes");

        let template_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let template_snapshot = template_state
            .current_live_state
            .read()
            .await
            .clone()
            .expect("template live snapshot");

        let make_session_ctx = |session_id: &str, problem_name: &str, run_id: &str| {
            let ctx = Arc::new(crate::types::LiveSessionContext::new(16, 1));
            let mut snap = template_snapshot.clone();
            snap.session.session_id = session_id.to_string();
            snap.session.problem_name = problem_name.to_string();
            snap.session.run_id = run_id.to_string();
            if let Some(run) = snap.run.as_mut() {
                run.run_id = run_id.to_string();
            }
            ctx.current_live_state.try_write().unwrap().replace(snap);
            ctx
        };

        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store_path.clone());
        {
            let mut sessions = state.live_sessions.write().unwrap();
            sessions.insert(
                "session-1hole".to_string(),
                make_session_ctx("session-1hole", "cofeb_2300x700_1hole_h16", "run-live-1hole"),
            );
            sessions.insert(
                "session-2holes".to_string(),
                make_session_ctx("session-2holes", "cofeb_2300x700_2holes_h16", "run-live-2holes"),
            );
            sessions.insert(
                "session-copy".to_string(),
                make_session_ctx("session-copy", "external-copy", "run-live-2holes"),
            );
        }
        let app = build_v2_router().with_state(state);

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs?session_id=session-2holes")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let catalog: AnalysisRunCatalogResponse =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();

        assert_eq!(
            catalog.active_session_run_id.as_deref(),
            Some("run-live-2holes"),
            "active_session_run_id must resolve to the queried session"
        );
        let run_2h = catalog
            .runs
            .iter()
            .find(|r| r.run_id == "run-live-2holes")
            .unwrap();
        let run_1h = catalog
            .runs
            .iter()
            .find(|r| r.run_id == "run-live-1hole")
            .unwrap();
        assert!(run_2h.is_active_session_run);
        assert_eq!(
            run_2h.session_name.as_deref(),
            Some("cofeb_2300x700_2holes_h16")
        );
        assert!(!run_1h.is_active_session_run);
        assert_eq!(
            run_1h.session_name.as_deref(),
            Some("cofeb_2300x700_1hole_h16")
        );

        let copy = app
            .oneshot(Request::builder()
                .uri("/v2/analysis/runs?session_id=session-copy")
                .body(Body::empty()).unwrap())
            .await.unwrap();
        assert_eq!(copy.status(), StatusCode::OK);
        let copy: AnalysisRunCatalogResponse =
            serde_json::from_slice(&to_bytes(copy.into_body(), 1024 * 1024).await.unwrap()).unwrap();
        assert_eq!(copy.active_session_run_id.as_deref(), Some("run-live-2holes"));
        let original = copy.runs.iter().find(|r| r.session_id.as_deref() == Some("session-2holes")).unwrap();
        assert!(!original.is_active_session_run);
    }

    #[test]
    fn mode_availability_requires_backed_cartesian_data_at_the_same_sample_and_mode() {
        // 1. Real runner `eigen_mode_output_selection.v1` using `"payloads"` array.
        let dir1 = tempfile::tempdir().unwrap();
        let eigen1 = dir1.path().join("eigen");
        std::fs::create_dir_all(&eigen1).unwrap();
        std::fs::write(
            eigen1.join("mode_output_selection.v1.json"),
            serde_json::to_vec(&json!({
                "schema_version": "eigen_mode_output_selection.v1",
                "payload_semantics": "full_complex_delta_m",
                "payloads": [
                    { "field": "mode", "sample_index": 0, "raw_mode_index": 0 },
                    { "field": "mode_complex", "sample_index": 0, "raw_mode_index": 0 },
                    { "field": "mode", "sample_index": 0, "raw_mode_index": 3 }
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let summary1 = inspect_analysis_dir_summary(dir1.path());
        assert_eq!(summary1.saved_mode_count, Some(0));
        assert_eq!(summary1.saved_mode_indices_by_sample, Some(BTreeMap::new()));

        // 2. Spectrum v3 fallback when `mode_output_selection.v1.json` is absent.
        let dir2 = tempfile::tempdir().unwrap();
        let eigen2 = dir2.path().join("eigen");
        std::fs::create_dir_all(&eigen2).unwrap();
        std::fs::write(
            eigen2.join("spectrum.v3.json"),
            serde_json::to_vec(&json!({
                "schema_version": "eigen_spectrum.v3",
                "samples": [{
                    "sample_id": "sample-0000",
                    "sample_index": 0,
                    "modes": [
                        { "raw_mode_index": 0, "frequency_hz": 4.0e8, "mode_field_available": true },
                        { "raw_mode_index": 1, "frequency_hz": 5.0e8, "mode_field_available": false },
                        { "raw_mode_index": 2, "frequency_hz": 6.0e8, "mode_field_available": false }
                    ]
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let summary2 = inspect_analysis_dir_summary(dir2.path());
        assert_eq!(summary2.mode_count, Some(3));
        assert_eq!(summary2.saved_mode_count, Some(0));
        assert_eq!(summary2.saved_mode_indices_by_sample, Some(BTreeMap::new()));

        // 3. Local `eigen/mode_fields.zarr/` fallback requires BOTH metadata and a real vector chunk
        //    (matching `fields.rs` — `.zgroup` alone or an orphaned chunk without metadata must NOT
        //    report 3D field readiness).
        let dir3 = tempfile::tempdir().unwrap();
        let zarr_mode0 = dir3
            .path()
            .join("eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex");
        std::fs::create_dir_all(&zarr_mode0).unwrap();
        std::fs::write(
            dir3.path().join("eigen/mode_fields.zarr/sample_0000/mode_0000/.zgroup"),
            b"{}",
        )
        .unwrap();
        std::fs::write(zarr_mode0.join("0.0.0"), vec![0u8; 48]).unwrap();
        let incomplete_summary = inspect_analysis_dir_summary(dir3.path());
        assert_eq!(incomplete_summary.saved_mode_count, Some(0));
        assert_eq!(incomplete_summary.saved_mode_indices, Some(vec![]));

        let mode_meta_dir = dir3.path().join("eigen/modes/sample_0000");
        std::fs::create_dir_all(&mode_meta_dir).unwrap();
        std::fs::write(mode_meta_dir.join("mode_0000.json"), b"{}").unwrap();
        assert_eq!(inspect_analysis_dir_summary(dir3.path()).saved_mode_count, Some(0));
        write_cartesian_mode(dir3.path(), 0, 0, 48);
        write_cartesian_mode(dir3.path(), 2, 0, 48);
        write_cartesian_mode(dir3.path(), 2, 3, 48);
        write_cartesian_mode(dir3.path(), 1, 3, 16); // truncated Cartesian vector
        let potential = write_cartesian_mode(dir3.path(), 3, 0, 48);
        let mut mode: serde_json::Value = serde_json::from_slice(&std::fs::read(&potential).unwrap()).unwrap();
        let path = "eigen/mode_fields/sample_0003/mode_0000/potential_real_split.bin";
        let old = mode["zarr_chunk_path"].as_str().unwrap();
        std::fs::create_dir_all(dir3.path().join(path).parent().unwrap()).unwrap();
        std::fs::rename(dir3.path().join(old), dir3.path().join(path)).unwrap();
        mode["zarr_chunk_path"] = json!(path);
        std::fs::write(potential, serde_json::to_vec(&mode).unwrap()).unwrap();
        let complete_summary = inspect_analysis_dir_summary(dir3.path());
        assert_eq!(complete_summary.saved_mode_count, Some(3));
        assert_eq!(complete_summary.saved_mode_indices, Some(vec![0, 3]));
        assert_eq!(complete_summary.saved_mode_indices_by_sample,
            Some(BTreeMap::from([("0".into(), vec![0]), ("2".into(), vec![0, 3])])));
        let document = crate::openapi_v2::openapi_json();
        let properties = &document["components"]["schemas"]["AnalysisRunCatalogItem"]["properties"];
        assert_eq!(properties["saved_mode_indices_by_sample"]["propertyNames"]["type"], "string");
    }

    #[test]
    fn immutable_catalog_requires_the_declared_magnetization_file_at_its_captured_length() {
        use fullmag_runner::artifact_generation::publish_immutable;
        use fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;
        let fixture = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        write_cartesian_mode(fixture.path(), 2, 3, 48);
        let metadata = "eigen/modes/sample_0002/mode_0003.json";
        let chunk = "eigen/mode_fields.zarr/sample_0002/mode_0003/vector_xyz_complex/0.0.0";
        let members: Vec<_> = [metadata, chunk].into_iter().map(|p| {
            (p.to_string(), std::fs::read(fixture.path().join(p)).unwrap())
        }).collect();
        let commit = publish_immutable(root.path(), None, members).unwrap();
        let source = ModalArtifactSource::from_local_root(root.path().to_path_buf()).unwrap();
        assert_eq!(inspect_modal_source_summary(&source).saved_mode_count, Some(1));
        let physical = root.path().join(GENERATION_DIRECTORY)
            .join(commit.generation_id.strip_prefix("sha256:").unwrap()).join(chunk);
        std::fs::write(physical, [0; 8]).unwrap();
        assert!(source.contains_member(chunk));
        assert_eq!(inspect_modal_source_summary(&source).saved_mode_indices_by_sample, Some(BTreeMap::new()));
    }

}
