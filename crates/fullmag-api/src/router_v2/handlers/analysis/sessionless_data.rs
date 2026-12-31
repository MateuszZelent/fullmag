//! Sessionless Analysis Data-Plane, Call C Host Path Validation, and
//! `.fullmag-analysis.json` Folder Sidecar Persistence.
//!
//! Serves run/folder-scoped datasets, `FMVP v5` vector fields, `FMMT v2/v3` FEM
//! meshes, and hysteresis results without requiring an active live session.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};

use crate::data_root::DataRootPolicy;
use crate::error::ApiError;
use crate::router_v2::handlers::fs::active_session_dir_for_state;
use crate::router_v2::handlers::analysis::hysteresis::{
    read_hysteresis_branches_in_dir, read_hysteresis_metrics_in_dir,
    read_hysteresis_minor_loops_in_dir, read_hysteresis_point_by_id_in_dir,
    read_hysteresis_points_in_dir, read_hysteresis_supervisor_log_in_dir, stage_index_from_id,
};
use crate::router_v2::handlers::analysis::results::{
    get_analysis_result_dataset_catalog, get_analysis_result_dataset_manifest_with_scope,
    resolve_saved_run_artifact_dir_with_project, resolve_saved_run_candidate,
    AnalysisResultDatasetCatalogResource, AnalysisResultDatasetManifestResource,
};
use crate::router_v2::handlers::data::fields::RunScopedFemMesh;
use crate::router_v2::handlers::data::tables::table_column_meta;
use crate::schemas::analysis_sessionless::{
    AnalysisSidecarDocument, AnalysisSidecarQuery, RunScopedFieldQuery, RunScopedFolderQuery,
    RunScopedTableRowsQuery,
};
use crate::schemas::hysteresis::{
    HysteresisBranchesResource, HysteresisMetricsResource, HysteresisMinorLoopsResource,
    HysteresisPointSchema, HysteresisPointsResource, HysteresisSupervisorLogResource,
};
use crate::schemas::tables::{
    TableColumnMeta, TableDecimationMeta, TableListResource, TableResource, TableRowsResource,
};
use crate::types::AppState;

const SIDECAR_FILENAME: &str = ".fullmag-analysis.json";
const SIDECAR_V1_BACKUP_FILENAME: &str = ".fullmag-analysis.v1.backup.json";
const MAX_SIDECAR_BYTES: usize = 8 * 1024 * 1024;
const MAX_SESSIONLESS_TABLE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SESSIONLESS_TABLES_PER_DIR: usize = 32;

// ============================================================================
// Call C Host Path Validator
// ============================================================================

/// Check whether `candidate` or any of its ancestor components is a broken symlink.
fn detect_broken_symlink(candidate: &Path) -> Result<(), ApiError> {
    let mut prefix = PathBuf::new();
    for component in candidate.components() {
        prefix.push(component);
        match fs::symlink_metadata(&prefix) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    match fs::metadata(&prefix) {
                        Ok(_) => {}
                        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                            return Err(ApiError::with_status_and_code(
                                StatusCode::FORBIDDEN,
                                "path_unreadable",
                                format!("path is not readable: '{}'", prefix.display()),
                            ));
                        }
                        Err(_) => {
                            return Err(ApiError::with_status_and_code(
                                StatusCode::BAD_REQUEST,
                                "broken_symlink",
                                format!("path contains a broken symlink: '{}'", prefix.display()),
                            ));
                        }
                    }
                }
            }
            Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_unreadable",
                    format!("path is not readable: '{}'", prefix.display()),
                ));
            }
            Err(_) => {
                // Non-existent suffix; handled by canonicalize below.
                break;
            }
        }
    }
    Ok(())
}

fn validate_and_canonicalize_common(raw: &str) -> Result<PathBuf, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_host_path",
            "host path must not be empty",
        ));
    }
    if trimmed.contains('\0') || trimmed.chars().any(char::is_control) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_host_path",
            "host path contains control characters",
        ));
    }

    let candidate = Path::new(trimmed);
    if candidate
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "path_traversal_rejected",
            "path must not contain '..' parent-directory traversal components",
        ));
    }
    if !candidate.is_absolute() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_host_path",
            format!("path must be an explicit absolute host path: '{trimmed}'"),
        ));
    }

    detect_broken_symlink(candidate)?;

    let canonical = fs::canonicalize(candidate).map_err(|error| match error.kind() {
        ErrorKind::PermissionDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_unreadable",
            format!("host path is not readable: '{trimmed}' ({error})"),
        ),
        ErrorKind::NotFound => ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "path_not_found",
            format!("host path does not exist: '{trimmed}'"),
        ),
        _ => ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_host_path",
            format!("failed to canonicalize host path '{trimmed}': {error}"),
        ),
    })?;

    Ok(canonical)
}

/// Call C path validator: allows explicit canonicalized absolute host paths while
/// rejecting relative `..` traversal, broken symlinks, unreadable paths, and
/// mismatched directory/file kinds with HTTP 400 or 403.
pub(crate) fn canonicalize_validated_host_path(
    raw: &str,
    expect_dir: bool,
) -> Result<PathBuf, ApiError> {
    let canonical = validate_and_canonicalize_common(raw)?;
    if expect_dir {
        if !canonical.is_dir() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "path_not_directory",
                format!("expected a directory path, got '{}'", canonical.display()),
            ));
        }
        fs::read_dir(&canonical).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("directory is not readable: '{}' ({error})", canonical.display()),
            )
        })?;
    } else {
        if !canonical.is_file() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "path_not_file",
                format!("expected a regular file path, got '{}'", canonical.display()),
            ));
        }
        fs::File::open(&canonical).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("file is not readable: '{}' ({error})", canonical.display()),
            )
        })?;
    }
    Ok(canonical)
}

/// Variant of the Call C validator for entries that may be either a readable
/// directory (e.g. `.zarr` store) or a readable regular file (e.g. `.zarr.zip`, `.h5`).
pub(crate) fn canonicalize_validated_host_entry(raw: &str) -> Result<PathBuf, ApiError> {
    let canonical = validate_and_canonicalize_common(raw)?;
    if canonical.is_dir() {
        fs::read_dir(&canonical).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("directory is not readable: '{}' ({error})", canonical.display()),
            )
        })?;
        Ok(canonical)
    } else if canonical.is_file() {
        fs::File::open(&canonical).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("file is not readable: '{}' ({error})", canonical.display()),
            )
        })?;
        Ok(canonical)
    } else {
        Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_host_path",
            format!("path is neither a file nor directory: '{}'", canonical.display()),
        ))
    }
}

/// Variant of `canonicalize_validated_host_path` enforcing `DataRootPolicy`
/// (+ optional active `session_dir` and `submit_store_root`) when locked.
pub(crate) fn canonicalize_host_path_with_policy(
    raw: &str,
    expect_dir: bool,
    policy: &DataRootPolicy,
    session_dir: Option<&Path>,
    submit_store_root: Option<&Path>,
) -> Result<PathBuf, ApiError> {
    let canonical = canonicalize_validated_host_path(raw, expect_dir)?;
    ensure_canonical_allowed_for_analysis(&canonical, policy, session_dir, submit_store_root)?;
    Ok(canonical)
}

/// Variant of `canonicalize_validated_host_entry` enforcing `DataRootPolicy`
/// (+ optional active `session_dir` and `submit_store_root`) when locked.
pub(crate) fn canonicalize_host_entry_with_policy(
    raw: &str,
    policy: &DataRootPolicy,
    session_dir: Option<&Path>,
    submit_store_root: Option<&Path>,
) -> Result<PathBuf, ApiError> {
    let canonical = canonicalize_validated_host_entry(raw)?;
    ensure_canonical_allowed_for_analysis(&canonical, policy, session_dir, submit_store_root)?;
    Ok(canonical)
}

fn ensure_canonical_allowed_for_analysis(
    canonical: &Path,
    policy: &DataRootPolicy,
    session_dir: Option<&Path>,
    submit_store_root: Option<&Path>,
) -> Result<(), ApiError> {
    if !policy.is_locked() {
        return Ok(());
    }
    if policy.is_path_within_policy(canonical, session_dir) {
        return Ok(());
    }
    if let Some(store_root) = submit_store_root {
        let canonical_store = fs::canonicalize(store_root).unwrap_or_else(|_| store_root.to_path_buf());
        if canonical.starts_with(&canonical_store) {
            return Ok(());
        }
    }
    Err(ApiError::with_status_and_code(
        StatusCode::FORBIDDEN,
        "path_outside_data_root",
        format!(
            "path '{}' lies outside the server data_root policy",
            canonical.display()
        ),
    ))
}

// ============================================================================
// Run / Folder Resolution Helper (Sessionless-First)
// ============================================================================

fn live_snapshot_run_id(snapshot: &crate::types::SessionStateResponse) -> &str {
    snapshot
        .run
        .as_ref()
        .map(|r| r.run_id.as_str())
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(snapshot.session.run_id.as_str())
}

fn live_snapshot_matches_run_id(
    snapshot: &crate::types::SessionStateResponse,
    run_id: &str,
    allow_current_alias: bool,
) -> bool {
    if allow_current_alias && (run_id == "current" || run_id == "run:current") {
        return true;
    }
    let live_id = live_snapshot_run_id(snapshot);
    !live_id.is_empty() && live_id == run_id
}

async fn find_live_session_by_run_id<T, F>(
    state: &Arc<AppState>,
    run_id: &str,
    extractor: F,
) -> Option<T>
where
    F: Fn(&crate::types::SessionStateResponse) -> Option<T>,
{
    if let Some((_, ctx)) = state.current_live_session_entry() {
        let guard = ctx.current_live_state.read().await;
        if let Some(snapshot) = guard.as_ref() {
            if live_snapshot_matches_run_id(snapshot, run_id, true) {
                if let Some(value) = extractor(snapshot) {
                    return Some(value);
                }
            }
        }
    }
    {
        let guard = state.current_live_state.read().await;
        if let Some(snapshot) = guard.as_ref() {
            if live_snapshot_matches_run_id(snapshot, run_id, true) {
                if let Some(value) = extractor(snapshot) {
                    return Some(value);
                }
            }
        }
    }
    if run_id == "current" || run_id == "run:current" || run_id.trim().is_empty() {
        return None;
    }
    for (_sid, ctx) in state.all_live_sessions() {
        let guard = ctx.current_live_state.read().await;
        if let Some(snapshot) = guard.as_ref() {
            if live_snapshot_matches_run_id(snapshot, run_id, false) {
                if let Some(value) = extractor(snapshot) {
                    return Some(value);
                }
            }
        }
    }
    None
}

async fn active_live_snapshot_run_and_artifact_dir(
    state: &Arc<AppState>,
) -> Option<(String, PathBuf)> {
    if let Some((_, ctx)) = state.current_live_session_entry() {
        let guard = ctx.current_live_state.read().await;
        if let Some(found) = guard.as_ref().and_then(|snapshot| {
            let active_id = live_snapshot_run_id(snapshot).to_string();
            let dir = crate::session::current_artifact_dir(snapshot)?;
            Some((active_id, dir))
        }) {
            return Some(found);
        }
    }
    let guard = state.current_live_state.read().await;
    guard.as_ref().and_then(|snapshot| {
        let active_id = live_snapshot_run_id(snapshot).to_string();
        let dir = crate::session::current_artifact_dir(snapshot)?;
        Some((active_id, dir))
    })
}

pub(crate) async fn find_live_session_artifact_dir(
    state: &Arc<AppState>,
    run_id: &str,
    project_id: Option<&str>,
) -> Option<PathBuf> {
    find_live_session_by_run_id(state, run_id, |snapshot| {
        let dir = crate::session::current_artifact_dir(snapshot)?;
        project_id.is_none_or(|pid| super::results::saved_run_dir_matches_project(state, run_id, &dir, pid))
            .then_some(dir)
    }).await
}

pub(crate) async fn resolve_run_or_folder_artifact_dir(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<PathBuf, ApiError> {
    if let Some(raw_folder) = folder_path.map(str::trim).filter(|p| !p.is_empty()) {
        let session_dir = active_session_dir_for_state(state, None).await;
        let canonical = canonicalize_host_path_with_policy(
            raw_folder,
            true,
            &state.data_root_policy,
            session_dir.as_deref(),
            state.submit_store_root.as_deref(),
        )?;
        if let Some(resolved) = resolve_saved_run_candidate(&canonical) {
            return Ok(resolved);
        }
        return Ok(canonical);
    }

    let active_snapshot = active_live_snapshot_run_and_artifact_dir(state).await;

    if let Some(project) = project_id.map(str::trim).filter(|id| !id.is_empty()) {
        let requested = if matches!(run_id, "run:current" | "current") {
            active_snapshot.as_ref().map(|(id, _)| id.as_str()).unwrap_or_default()
        } else {
            run_id
        };
        let active_dir = active_snapshot.as_ref().map(|(_, dir)| dir.as_path());
        if let Some(saved) = resolve_saved_run_artifact_dir_with_project(state, active_dir, requested, Some(project)) {
            return Ok(saved);
        }
        if let Some(dir) = find_live_session_artifact_dir(state, requested, Some(project)).await {
            return Ok(dir);
        }
        return Err(ApiError::not_found(format!("RESULT_RUN_NOT_FOUND: run '{run_id}' was not found in project '{project}'")));
    }

    if run_id == "run:current"
        || run_id == "current"
        || active_snapshot
            .as_ref()
            .is_some_and(|(active_id, _)| active_id == run_id)
    {
        if let Some((_, dir)) = active_snapshot {
            return Ok(dir);
        }
        return Err(ApiError::not_found(format!(
            "RESULT_RUN_NOT_FOUND: run '{run_id}' requires an active session or explicit folder_path"
        )));
    }

    if let Some(live_dir) = find_live_session_artifact_dir(state, run_id, None).await {
        return Ok(live_dir);
    }

    let active_dir = active_snapshot.as_ref().map(|(_, dir)| dir.as_path());
    resolve_saved_run_artifact_dir_with_project(state, active_dir, run_id, project_id).ok_or_else(
        || {
            ApiError::not_found(format!(
                "RESULT_RUN_NOT_FOUND: run '{run_id}' was not found in saved run storage"
            ))
        },
    )
}

// ============================================================================
// Sessionless Run Datasets
// ============================================================================

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/datasets",
    params(("run_id" = String, Path), crate::router_v2::handlers::analysis::results::AnalysisResultPageQuery),
    responses((status = 200, description = "Sessionless run/folder-scoped result dataset catalog", body = AnalysisResultDatasetCatalogResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_run_datasets(
    state: State<Arc<AppState>>,
    run_id: AxumPath<String>,
    query: Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultDatasetCatalogResource>, ApiError> {
    get_analysis_result_dataset_catalog(state, run_id, query).await
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/datasets/{dataset_id}",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), RunScopedFolderQuery),
    responses((status = 200, description = "Sessionless run/folder-scoped result dataset manifest", body = AnalysisResultDatasetManifestResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_run_dataset_manifest(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<AnalysisResultDatasetManifestResource>, ApiError> {
    get_analysis_result_dataset_manifest_with_scope(
        &state,
        &run_id,
        &dataset_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await
}

// ============================================================================
// Sessionless Run-Scoped Binary Fields (FMVP v5) & Mesh (FMMT v2/v3)
// ============================================================================

async fn active_session_mesh_for_live_run_scope(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Option<RunScopedFemMesh> {
    // Strictly isolate saved-run / host-folder reads from any active live session's mesh.
    if folder_path.map(str::trim).is_some_and(|p| !p.is_empty())
        || project_id.map(str::trim).is_some_and(|p| !p.is_empty())
    {
        return None;
    }
    find_live_session_by_run_id(state, run_id, |snapshot| {
        let mesh = snapshot.fem_mesh.as_ref()?;
        let payload: fullmag_runner::FemMeshPayload = (**mesh).clone();
        let topology_fingerprint = fullmag_runner::fem_mesh_topology_fingerprint(&payload);
        Some(RunScopedFemMesh {
            payload,
            mesh_revision: snapshot.mesh_revision.max(1),
            topology_fingerprint,
        })
    })
    .await
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/fields/{quantity_id}/samples/vector",
    params(("run_id" = String, Path), ("quantity_id" = String, Path), RunScopedFieldQuery),
    responses(
        (status = 200, description = "Sessionless run-scoped FMVP v5 binary field vector validated against the run's mesh", content_type = "application/octet-stream"),
        (status = 400, description = "Invalid host folder path or field parameter"),
        (status = 404, description = "Run or field payload not found"),
        (status = 409, description = "Field payload does not match the run's FEM mesh identity"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_field_vector(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, quantity_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFieldQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let is_eigen_mode_field =
        crate::router_v2::handlers::data::fields::parse_analysis_eigen_mode_field_id(&quantity_id)
            .is_some();
    let source = if is_eigen_mode_field {
        crate::modal_artifact_source::resolve_run_or_folder_modal_source_for_stage(
            &state,
            &run_id,
            query.folder_path.as_deref(),
            query.project_id.as_deref(),
            query.stage_id.as_deref(),
        )
        .await?
    } else {
        let dir = resolve_run_or_folder_artifact_dir(
            &state,
            &run_id,
            query.folder_path.as_deref(),
            query.project_id.as_deref(),
        )
        .await?;
        tokio::task::spawn_blocking(move || {
            crate::modal_artifact_source::ModalArtifactSource::from_local_root(dir)
        })
        .await
        .map_err(|error| {
            ApiError::internal(format!("capture local run field source failed: {error}"))
        })??
    };
    let active_mesh = active_session_mesh_for_live_run_scope(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await;
    tokio::task::spawn_blocking(move || {
        crate::router_v2::handlers::data::fields::build_run_scoped_field_vector_response_with_fallback_mesh_and_source(
            &source,
            &run_id,
            &quantity_id,
            &query,
            &headers,
            active_mesh,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("run-scoped vector field task failed: {error}")))?
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/fields/{quantity_id}/mesh",
    params(("run_id" = String, Path), ("quantity_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Sessionless run-scoped FEM mesh (FMMT v2 or FMMT v3)", content_type = "application/octet-stream"),
        (status = 400, description = "Invalid host folder path"),
        (status = 404, description = "Run or FEM mesh not found"),
        (status = 409, description = "Run FEM mesh does not match field metadata identity"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_field_mesh(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, quantity_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let is_eigen_mode_field =
        crate::router_v2::handlers::data::fields::parse_analysis_eigen_mode_field_id(&quantity_id)
            .is_some();
    let source = if is_eigen_mode_field {
        crate::modal_artifact_source::resolve_run_or_folder_modal_source(
            &state,
            &run_id,
            query.folder_path.as_deref(),
            query.project_id.as_deref(),
        )
        .await?
    } else {
        let dir = resolve_run_or_folder_artifact_dir(
            &state,
            &run_id,
            query.folder_path.as_deref(),
            query.project_id.as_deref(),
        )
        .await?;
        tokio::task::spawn_blocking(move || {
            crate::modal_artifact_source::ModalArtifactSource::from_local_root(dir)
        })
        .await
        .map_err(|error| {
            ApiError::internal(format!("capture local run field source failed: {error}"))
        })??
    };
    let active_mesh = active_session_mesh_for_live_run_scope(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await;
    tokio::task::spawn_blocking(move || {
        crate::router_v2::handlers::data::fields::build_run_scoped_field_mesh_response_with_fallback_mesh_and_source(
            &source,
            &run_id,
            &quantity_id,
            &headers,
            active_mesh,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("run-scoped mesh task failed: {error}")))?
}

// ============================================================================
// Sessionless Run-Scoped Hysteresis Endpoints
// ============================================================================

async fn resolve_sessionless_hysteresis_scope(
    state: &Arc<AppState>,
    run_id: &str,
    stage_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<(PathBuf, String), ApiError> {
    let has_explicit_scope = folder_path.map(str::trim).is_some_and(|p| !p.is_empty())
        || project_id.map(str::trim).is_some_and(|id| !id.is_empty());

    if !has_explicit_scope {
        if let Some((dir, resolved_stage_id)) =
            super::hysteresis::resolve_live_hysteresis_scope_for_run(state, run_id, stage_id).await
        {
            return Ok((dir, resolved_stage_id));
        }
    }

    let artifact_dir =
        resolve_run_or_folder_artifact_dir(state, run_id, folder_path, project_id).await?;
    Ok((artifact_dir, stage_id.to_owned()))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/points",
    params(("run_id" = String, Path), ("stage_id" = String, Path), RunScopedFolderQuery),
    responses((status = 200, description = "Sessionless hysteresis sweep points", body = HysteresisPointsResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_hysteresis_points(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, stage_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<HysteresisPointsResource>, ApiError> {
    let (artifact_dir, resolved_stage_id) = resolve_sessionless_hysteresis_scope(
        &state,
        &run_id,
        &stage_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let folder_for_links = query.folder_path.clone();
    let stage_id_clone = resolved_stage_id.clone();
    let points = tokio::task::spawn_blocking(move || {
        read_hysteresis_points_in_dir(
            &artifact_dir,
            &run_id,
            &stage_id_clone,
            folder_for_links.as_deref(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("hysteresis points task failed: {error}")))??;
    Ok(Json(HysteresisPointsResource {
        revision: 1,
        stage_index: stage_index_from_id(&resolved_stage_id),
        stage_id: resolved_stage_id,
        points,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/metrics",
    params(("run_id" = String, Path), ("stage_id" = String, Path), RunScopedFolderQuery),
    responses((status = 200, description = "Sessionless hysteresis loop metrics", body = HysteresisMetricsResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_hysteresis_metrics(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, stage_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<HysteresisMetricsResource>, ApiError> {
    let (artifact_dir, resolved_stage_id) = resolve_sessionless_hysteresis_scope(
        &state,
        &run_id,
        &stage_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let folder_for_links = query.folder_path.clone();
    let stage_id_clone = resolved_stage_id.clone();
    let metrics = tokio::task::spawn_blocking(move || {
        read_hysteresis_metrics_in_dir(
            &artifact_dir,
            &run_id,
            &stage_id_clone,
            folder_for_links.as_deref(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("hysteresis metrics task failed: {error}")))??;
    Ok(Json(HysteresisMetricsResource {
        revision: 1,
        stage_index: stage_index_from_id(&resolved_stage_id),
        stage_id: resolved_stage_id,
        metrics,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/branches",
    params(("run_id" = String, Path), ("stage_id" = String, Path), RunScopedFolderQuery),
    responses((status = 200, description = "Sessionless hysteresis loop branches", body = HysteresisBranchesResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_hysteresis_branches(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, stage_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<HysteresisBranchesResource>, ApiError> {
    let (artifact_dir, resolved_stage_id) = resolve_sessionless_hysteresis_scope(
        &state,
        &run_id,
        &stage_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let folder_for_links = query.folder_path.clone();
    let stage_id_clone = resolved_stage_id.clone();
    let branches = tokio::task::spawn_blocking(move || {
        read_hysteresis_branches_in_dir(
            &artifact_dir,
            &run_id,
            &stage_id_clone,
            folder_for_links.as_deref(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("hysteresis branches task failed: {error}")))??;
    Ok(Json(HysteresisBranchesResource {
        revision: 1,
        stage_index: stage_index_from_id(&resolved_stage_id),
        stage_id: resolved_stage_id,
        branches,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/minor-loops",
    params(("run_id" = String, Path), ("stage_id" = String, Path), RunScopedFolderQuery),
    responses((status = 200, description = "Sessionless hysteresis minor loops", body = HysteresisMinorLoopsResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_hysteresis_minor_loops(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, stage_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<HysteresisMinorLoopsResource>, ApiError> {
    let (artifact_dir, resolved_stage_id) = resolve_sessionless_hysteresis_scope(
        &state,
        &run_id,
        &stage_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let folder_for_links = query.folder_path.clone();
    let stage_id_clone = resolved_stage_id.clone();
    let minor_loops = tokio::task::spawn_blocking(move || {
        read_hysteresis_minor_loops_in_dir(
            &artifact_dir,
            &run_id,
            &stage_id_clone,
            folder_for_links.as_deref(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("hysteresis minor-loops task failed: {error}")))??;
    Ok(Json(HysteresisMinorLoopsResource {
        revision: 1,
        stage_index: stage_index_from_id(&resolved_stage_id),
        stage_id: resolved_stage_id,
        minor_loops,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/supervisor-log",
    params(("run_id" = String, Path), ("stage_id" = String, Path), RunScopedFolderQuery),
    responses((status = 200, description = "Sessionless hysteresis supervisor decision log and summary", body = HysteresisSupervisorLogResource)),
    tag = "analysis"
)]
pub async fn get_sessionless_hysteresis_supervisor_log(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, stage_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<HysteresisSupervisorLogResource>, ApiError> {
    let (artifact_dir, resolved_stage_id) = resolve_sessionless_hysteresis_scope(
        &state,
        &run_id,
        &stage_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let stage_id_clone = resolved_stage_id.clone();
    let (summary, events, live) = tokio::task::spawn_blocking(move || {
        read_hysteresis_supervisor_log_in_dir(&artifact_dir, &stage_id_clone)
    })
    .await
    .map_err(|error| {
        ApiError::internal(format!("hysteresis supervisor-log task failed: {error}"))
    })??;
    let revision = events
        .last()
        .map(|ev| ev.seq.saturating_add(1))
        .unwrap_or(1);
    Ok(Json(HysteresisSupervisorLogResource {
        schema_version: "fullmag.hysteresis_supervisor_log.v1".to_owned(),
        revision,
        stage_index: stage_index_from_id(&resolved_stage_id),
        stage_id: resolved_stage_id,
        live,
        summary,
        events,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/steps/{point_id}",
    params(
        ("run_id" = String, Path),
        ("stage_id" = String, Path),
        ("point_id" = usize, Path),
        RunScopedFolderQuery
    ),
    responses((status = 200, description = "Sessionless hysteresis point detail", body = HysteresisPointSchema)),
    tag = "analysis"
)]
pub async fn get_sessionless_hysteresis_point_by_id(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, stage_id, point_id)): AxumPath<(String, String, usize)>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<HysteresisPointSchema>, ApiError> {
    let (artifact_dir, resolved_stage_id) = resolve_sessionless_hysteresis_scope(
        &state,
        &run_id,
        &stage_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;
    let folder_for_links = query.folder_path.clone();
    let point = tokio::task::spawn_blocking(move || {
        read_hysteresis_point_by_id_in_dir(
            &artifact_dir,
            &run_id,
            &resolved_stage_id,
            point_id,
            folder_for_links.as_deref(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("hysteresis step task failed: {error}")))??;
    Ok(Json(point))
}

// ============================================================================
// Sessionless Run-Scoped Scalar Tables (CSV / TSV / MuMax3 table.txt / JSON)
// ============================================================================

#[derive(Debug, Clone)]
struct DiscoveredDiskTable {
    table_id: String,
    path: PathBuf,
}

#[derive(Debug, Clone)]
struct ParsedDiskTable {
    columns: Vec<TableColumnMeta>,
    rows: Vec<Vec<f64>>,
}

fn infer_table_column_meta(raw_header: &str) -> TableColumnMeta {
    let trimmed = raw_header.trim().trim_matches('"').trim();
    // Parse optional trailing parenthesized unit, e.g. `t (s)`, `mx ()`, `B_extx (T)`.
    let (id_part, explicit_unit) = if let Some(open_idx) = trimmed.rfind('(') {
        if trimmed.ends_with(')') && open_idx > 0 {
            let name = trimmed[..open_idx].trim();
            let unit_raw = trimmed[open_idx + 1..trimmed.len() - 1].trim();
            (name, Some(unit_raw))
        } else {
            (trimmed, None)
        }
    } else {
        (trimmed, None)
    };

    let column_id = if id_part.is_empty() {
        trimmed.to_string()
    } else {
        id_part.to_string()
    };

    if let Some(mut known) = table_column_meta(&column_id) {
        if let Some(u) = explicit_unit.filter(|u| !u.is_empty()) {
            known.unit = u.to_string();
        }
        return known;
    }

    let lower = column_id.to_ascii_lowercase();
    let (unit, dimension, component) = if let Some(u) = explicit_unit {
        let dim = match u {
            "s" | "ns" | "ps" => "time",
            "T" | "mT" | "Oe" => "magnetic_field",
            "A/m" => "effective_field",
            "J" | "J/m^3" | "J/m3" => "energy",
            "1/s" | "Hz" | "GHz" => "rate",
            "" | "1" => "dimensionless",
            _ => "scalar",
        };
        let normalized_unit = if u.is_empty() { "1" } else { u };
        (normalized_unit.to_string(), dim.to_string(), None)
    } else if lower == "t" || lower == "time" || lower == "time_s" {
        ("s".to_string(), "time".to_string(), None)
    } else if lower.starts_with("b_ext") || lower.starts_with("h_ext") || lower.starts_with("b_") {
        let comp = if lower.ends_with('x') {
            Some("x".to_string())
        } else if lower.ends_with('y') {
            Some("y".to_string())
        } else if lower.ends_with('z') {
            Some("z".to_string())
        } else {
            None
        };
        ("T".to_string(), "magnetic_field".to_string(), comp)
    } else if lower.starts_with("e_") {
        ("J".to_string(), "energy".to_string(), None)
    } else if lower == "m_norm" || lower == "|m|" || lower.starts_with("m_") {
        ("1".to_string(), "normalized_magnetization".to_string(), None)
    } else {
        ("1".to_string(), "scalar".to_string(), None)
    };

    TableColumnMeta {
        column_id: column_id.clone(),
        quantity_id: column_id.clone(),
        label: column_id,
        unit,
        dimension,
        component,
        reduction: None,
        value_type: "float".to_string(),
        scope: "global".to_string(),
        object_id: None,
        expression_id: None,
        weighting: None,
    }
}

fn split_delimited_line<'a>(line: &'a str, delimiter: Option<char>) -> Vec<&'a str> {
    match delimiter {
        Some(delim) => line.split(delim).map(str::trim).collect(),
        None => line.split_whitespace().collect(),
    }
}

fn parse_delimited_table(text: &str) -> Result<ParsedDiskTable, ApiError> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());

    let Some(first_line) = lines.next() else {
        return Ok(ParsedDiskTable {
            columns: Vec::new(),
            rows: Vec::new(),
        });
    };

    let is_comment_header = first_line.starts_with('#');
    let header_candidate = if is_comment_header {
        first_line.trim_start_matches('#').trim()
    } else {
        first_line
    };

    let delimiter = if header_candidate.contains('\t') {
        Some('\t')
    } else if header_candidate.contains(',') {
        Some(',')
    } else if header_candidate.contains(';') {
        Some(';')
    } else {
        None
    };

    let raw_headers: Vec<&str> = if delimiter.is_none() && header_candidate.contains('(') {
        // MuMax3 whitespace-separated header like `t (s)  mx ()  my ()` — split on 2+ spaces or tabs,
        // or merge trailing `(unit)` tokens back onto the preceding identifier.
        let tokens: Vec<&str> = header_candidate.split_whitespace().collect();
        let mut merged = Vec::new();
        let mut i = 0usize;
        while i < tokens.len() {
            if i + 1 < tokens.len()
                && tokens[i + 1].starts_with('(')
                && tokens[i + 1].ends_with(')')
            {
                // Push slice via original string? Easier: allocate below.
                merged.push(format!("{} {}", tokens[i], tokens[i + 1]));
                i += 2;
            } else {
                merged.push(tokens[i].to_string());
                i += 1;
            }
        }
        return parse_delimited_table_with_headers(merged, delimiter, lines);
    } else {
        split_delimited_line(header_candidate, delimiter)
            .into_iter()
            .filter(|tok| !tok.is_empty())
            .collect()
    };

    let first_row_all_numeric = !is_comment_header
        && !raw_headers.is_empty()
        && raw_headers
            .iter()
            .all(|tok| tok.trim_matches('"').parse::<f64>().is_ok());

    if first_row_all_numeric {
        let headers: Vec<String> = (0..raw_headers.len())
            .map(|idx| format!("col_{idx}"))
            .collect();
        let mut parsed = parse_delimited_table_with_headers(headers, delimiter, lines)?;
        let first_vals: Vec<f64> = raw_headers
            .iter()
            .map(|tok| tok.trim_matches('"').parse::<f64>().unwrap_or(f64::NAN))
            .collect();
        parsed.rows.insert(0, first_vals);
        return Ok(parsed);
    }

    let headers: Vec<String> = raw_headers.into_iter().map(str::to_string).collect();
    parse_delimited_table_with_headers(headers, delimiter, lines)
}

fn parse_delimited_table_with_headers<'a>(
    headers: Vec<String>,
    delimiter: Option<char>,
    lines: impl Iterator<Item = &'a str>,
) -> Result<ParsedDiskTable, ApiError> {
    if headers.is_empty() {
        return Ok(ParsedDiskTable {
            columns: Vec::new(),
            rows: Vec::new(),
        });
    }
    let columns: Vec<TableColumnMeta> = headers
        .iter()
        .map(|h| infer_table_column_meta(h))
        .collect();
    let expected = columns.len();
    let mut rows = Vec::new();
    for line in lines {
        if line.starts_with('#') {
            continue;
        }
        let tokens = split_delimited_line(line, delimiter);
        if tokens.is_empty() {
            continue;
        }
        let mut row = Vec::with_capacity(expected);
        let mut any_finite = false;
        for col_idx in 0..expected {
            let val = tokens
                .get(col_idx)
                .and_then(|tok| tok.trim_matches('"').parse::<f64>().ok())
                .unwrap_or(f64::NAN);
            if val.is_finite() {
                any_finite = true;
            }
            row.push(val);
        }
        if any_finite {
            rows.push(row);
        }
    }
    Ok(ParsedDiskTable { columns, rows })
}

fn parse_json_table(text: &str) -> Result<ParsedDiskTable, ApiError> {
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|err| ApiError::bad_request(format!("failed to parse table JSON: {err}")))?;

    if let Some(obj) = value.as_object() {
        if let (Some(cols_val), Some(rows_val)) =
            (obj.get("columns").and_then(|v| v.as_array()), obj.get("rows").and_then(|v| v.as_array()))
        {
            let mut columns = Vec::with_capacity(cols_val.len());
            for c in cols_val {
                if let Some(name) = c.as_str() {
                    columns.push(infer_table_column_meta(name));
                } else if let Some(cid) = c
                    .get("column_id")
                    .or_else(|| c.get("id"))
                    .or_else(|| c.get("name"))
                    .and_then(|v| v.as_str())
                {
                    let mut meta = infer_table_column_meta(cid);
                    if let Some(lbl) = c.get("label").and_then(|v| v.as_str()) {
                        meta.label = lbl.to_string();
                    }
                    if let Some(unit) = c.get("unit").and_then(|v| v.as_str()) {
                        meta.unit = unit.to_string();
                    }
                    columns.push(meta);
                }
            }
            let expected = columns.len();
            let mut rows = Vec::with_capacity(rows_val.len());
            for r in rows_val {
                if let Some(arr) = r.as_array() {
                    let mut row = Vec::with_capacity(expected);
                    for i in 0..expected {
                        row.push(arr.get(i).and_then(|v| v.as_f64()).unwrap_or(f64::NAN));
                    }
                    rows.push(row);
                }
            }
            return Ok(ParsedDiskTable { columns, rows });
        }
    }

    if let Some(items) = value.as_array() {
        let mut col_ids: Vec<String> = Vec::new();
        for item in items {
            if let Some(obj) = item.as_object() {
                for (k, v) in obj {
                    if v.is_number() && !col_ids.iter().any(|existing| existing == k) {
                        col_ids.push(k.clone());
                    }
                }
            }
        }
        let columns: Vec<TableColumnMeta> = col_ids
            .iter()
            .map(|id| infer_table_column_meta(id))
            .collect();
        let mut rows = Vec::with_capacity(items.len());
        for item in items {
            if let Some(obj) = item.as_object() {
                let row: Vec<f64> = col_ids
                    .iter()
                    .map(|id| obj.get(id).and_then(|v| v.as_f64()).unwrap_or(f64::NAN))
                    .collect();
                rows.push(row);
            }
        }
        return Ok(ParsedDiskTable { columns, rows });
    }

    Err(ApiError::bad_request(
        "unsupported table JSON layout: expected array of objects or { columns, rows }",
    ))
}

fn read_disk_table_file(path: &Path) -> Result<ParsedDiskTable, ApiError> {
    let meta = fs::metadata(path).map_err(|err| {
        ApiError::not_found(format!("table file '{}' not found: {err}", path.display()))
    })?;
    if meta.len() > MAX_SESSIONLESS_TABLE_BYTES {
        return Err(ApiError::bad_request(format!(
            "table file '{}' exceeds maximum supported size ({} MiB)",
            path.display(),
            MAX_SESSIONLESS_TABLE_BYTES / (1024 * 1024)
        )));
    }
    let text = fs::read_to_string(path).map_err(|err| {
        ApiError::bad_request(format!(
            "failed to read table file '{}': {err}",
            path.display()
        ))
    })?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "json" {
        parse_json_table(&text)
    } else {
        parse_delimited_table(&text)
    }
}

fn discover_disk_tables(target: &Path) -> Vec<DiscoveredDiskTable> {
    if target.is_file() {
        let stem = target
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_string();
        return vec![DiscoveredDiskTable {
            table_id: stem,
            path: target.to_path_buf(),
        }];
    }

    let mut found: Vec<DiscoveredDiskTable> = Vec::new();
    let mut seen_ids = std::collections::HashSet::<String>::new();

    // 1) Fullmag runner autosave layout: `<run_dir>/tables/<table_id>/{table.csv, table.json}`
    let tables_dir = target.join("tables");
    if tables_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&tables_dir) {
            let mut subdirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|entry| entry.path()))
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            // Ensure `default` is listed first when present.
            if let Some(pos) = subdirs
                .iter()
                .position(|p| p.file_name().and_then(|n| n.to_str()) == Some("default"))
            {
                let def = subdirs.remove(pos);
                subdirs.insert(0, def);
            }
            for subdir in subdirs {
                let Some(id) = subdir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
                else {
                    continue;
                };
                let csv = subdir.join("table.csv");
                let json = subdir.join("table.json");
                let chosen = if csv.is_file() {
                    Some(csv)
                } else if json.is_file() {
                    Some(json)
                } else {
                    None
                };
                if let Some(path) = chosen {
                    if seen_ids.insert(id.clone()) {
                        found.push(DiscoveredDiskTable { table_id: id, path });
                    }
                }
            }
        }
    }

    // 2) Well-known top-level table files (Fullmag / MuMax3 / OOMMF / scripts)
    for candidate in [
        "table.csv",
        "table.txt",
        "table.tsv",
        "scalars.csv",
        "table.json",
    ] {
        let path = target.join(candidate);
        if path.is_file() {
            let id = if !seen_ids.contains("default") {
                "default".to_string()
            } else {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("table")
                    .to_string()
            };
            if seen_ids.insert(id.clone()) {
                found.push(DiscoveredDiskTable { table_id: id, path });
            }
        }
    }

    // 3) Any other top-level *.csv / *.tsv files in the directory (bounded)
    if let Ok(entries) = fs::read_dir(target) {
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for file_path in files {
            if found.len() >= MAX_SESSIONLESS_TABLES_PER_DIR {
                break;
            }
            let Some(name) = file_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let ext = file_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext != "csv" && ext != "tsv" {
                continue;
            }
            if found.iter().any(|existing| existing.path == file_path) {
                continue;
            }
            let stem = file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("table")
                .to_string();
            if seen_ids.insert(stem.clone()) {
                found.push(DiscoveredDiskTable {
                    table_id: stem,
                    path: file_path,
                });
            }
        }
    }

    found
}

fn decimate_disk_table_indices(
    rows: &[Vec<f64>],
    selected_indices: &[usize],
    tracked_cols: &[usize],
    target_points: Option<u64>,
) -> (Vec<usize>, Option<TableDecimationMeta>) {
    let source_count = selected_indices.len();
    let Some(budget_u64) = target_points.filter(|&n| n >= 4) else {
        return (selected_indices.to_vec(), None);
    };
    let budget = budget_u64 as usize;
    if source_count <= budget {
        return (selected_indices.to_vec(), None);
    }

    // Preserve endpoints + true per-column min/max envelope per bucket across tracked
    // Y columns so opposing channels or different units never cancel out.
    let inner = &selected_indices[1..source_count - 1];
    let col_count = rows
        .get(selected_indices[0])
        .map(|r| r.len())
        .unwrap_or(0);
    let fallback_cols: Vec<usize> = if tracked_cols.is_empty() {
        if col_count > 1 {
            (1..col_count).collect()
        } else {
            (0..col_count).collect()
        }
    } else {
        Vec::new()
    };
    let active_cols: &[usize] = if tracked_cols.is_empty() {
        &fallback_cols
    } else {
        tracked_cols
    };
    let max_per_bucket = (2 * active_cols.len().max(1)).max(2);
    let bucket_count = ((budget.saturating_sub(2)) / max_per_bucket).max(1);
    let mut kept = Vec::with_capacity(budget + 2);
    kept.push(selected_indices[0]);

    let step = (inner.len() as f64) / (bucket_count as f64);
    let mut bucket_extrema: Vec<usize> = Vec::with_capacity(max_per_bucket);
    for b in 0..bucket_count {
        let start = (b as f64 * step).floor() as usize;
        let end = (((b + 1) as f64 * step).floor() as usize)
            .max(start + 1)
            .min(inner.len());
        if start >= end {
            continue;
        }
        let slice = &inner[start..end];
        bucket_extrema.clear();
        for &col in active_cols {
            let mut min_idx = None;
            let mut max_idx = None;
            let mut min_val = f64::INFINITY;
            let mut max_val = f64::NEG_INFINITY;
            for &row_idx in slice {
                if let Some(&val) = rows.get(row_idx).and_then(|r| r.get(col)) {
                    if !val.is_finite() {
                        continue;
                    }
                    if val < min_val {
                        min_val = val;
                        min_idx = Some(row_idx);
                    }
                    if val > max_val {
                        max_val = val;
                        max_idx = Some(row_idx);
                    }
                }
            }
            if let Some(i) = min_idx {
                bucket_extrema.push(i);
            }
            if let Some(i) = max_idx {
                bucket_extrema.push(i);
            }
        }
        if bucket_extrema.is_empty() {
            bucket_extrema.push(slice[0]);
        }
        bucket_extrema.sort_unstable();
        bucket_extrema.dedup();
        for &idx in &bucket_extrema {
            if kept.last() != Some(&idx) {
                kept.push(idx);
            }
        }
    }
    let last = *selected_indices.last().unwrap();
    if kept.last() != Some(&last) {
        kept.push(last);
    }

    let meta = TableDecimationMeta {
        mode: "minmax_per_column".to_string(),
        source_rows: source_count as u64,
        target_points: budget_u64,
        returned_points: kept.len() as u64,
        endpoints_preserved: true,
        extrema_preserved: true,
    };
    (kept, Some(meta))
}

fn live_scalar_rows_as_parsed_table(
    rows: &[crate::types::ScalarRow],
) -> ParsedDiskTable {
    let col_ids = [
        "step",
        "t",
        "dt",
        "mx",
        "my",
        "mz",
        "e_ex",
        "e_demag",
        "e_ext",
        "e_ani",
        "e_dmi",
        "e_total",
        "max_dm_dt",
        "max_torque_Apm",
        "max_torque_T",
    ];
    let columns: Vec<TableColumnMeta> = col_ids
        .iter()
        .map(|id| infer_table_column_meta(id))
        .collect();
    let data_rows: Vec<Vec<f64>> = rows
        .iter()
        .map(|row| {
            vec![
                row.step as f64,
                row.time,
                row.solver_dt,
                row.mx,
                row.my,
                row.mz,
                row.e_ex,
                row.e_demag,
                row.e_ext,
                row.e_ani,
                row.e_dmi,
                row.e_total,
                row.max_dm_dt,
                row.max_torque_Apm,
                row.max_torque_T,
            ]
        })
        .collect();
    ParsedDiskTable {
        columns,
        rows: data_rows,
    }
}

async fn resolve_table_source_path(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<Option<PathBuf>, ApiError> {
    if let Some(raw_path) = folder_path.map(str::trim).filter(|s| !s.is_empty()) {
        let session_dir = active_session_dir_for_state(state, None).await;
        let canonical = canonicalize_host_entry_with_policy(
            raw_path,
            &state.data_root_policy,
            session_dir.as_deref(),
            state.submit_store_root.as_deref(),
        )?;
        return Ok(Some(canonical));
    }
    match resolve_run_or_folder_artifact_dir(state, run_id, None, project_id).await {
        Ok(dir) => Ok(Some(dir)),
        Err(err) if project_id.map(str::trim).is_none_or(str::is_empty)
            && (run_id == "active-study" || run_id == "current") => {
            let has_live = state.current_live_state.read().await.is_some();
            if has_live {
                Ok(None)
            } else {
                Err(err)
            }
        }
        Err(err) if project_id.map(str::trim).is_none_or(str::is_empty) => {
            if find_live_session_by_run_id(state, run_id, |_| Some(())).await.is_some() {
                Ok(None)
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/tables",
    params(("run_id" = String, Path), RunScopedFolderQuery),
    responses(
        (status = 200, description = "Sessionless run/folder-scoped scalar tables list", body = TableListResource),
        (status = 400, description = "Invalid host path"),
        (status = 404, description = "Run or folder not found"),
    ),
    tag = "analysis"
)]
pub async fn list_sessionless_run_tables(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<RunScopedFolderQuery>,
) -> Result<Json<TableListResource>, ApiError> {
    let target = resolve_table_source_path(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;

    let mut tables = if let Some(path) = target {
        let run_id_clone = run_id.clone();
        tokio::task::spawn_blocking(move || -> Result<Vec<TableResource>, ApiError> {
            let discovered = discover_disk_tables(&path);
            let mut out = Vec::with_capacity(discovered.len());
            for item in discovered {
                let parsed = match read_disk_table_file(&item.path) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                if parsed.columns.is_empty() {
                    continue;
                }
                let total_rows = parsed.rows.len() as u64;
                let base_href = format!(
                    "/v2/analysis/runs/{run_id_clone}/tables/{}",
                    item.table_id
                );
                out.push(TableResource {
                    table_id: item.table_id,
                    revision: total_rows,
                    schema_revision: 1,
                    total_rows,
                    columns: parsed.columns,
                    rows_href: format!("{base_href}/rows"),
                    columns_href: format!("{base_href}/rows"),
                    binary_rows_href: format!("{base_href}/rows"),
                });
            }
            Ok(out)
        })
        .await
        .map_err(|error| ApiError::internal(format!("sessionless table list task failed: {error}")))??
    } else {
        Vec::new()
    };

    // Fallback to matching live session scalar rows ONLY when the requested run matches
    // an open live run (prevents cross-run scalar leakage for historical runs).
    if tables.is_empty()
        && query.folder_path.is_none()
        && query.project_id.as_deref().map(str::trim).is_none_or(str::is_empty)
    {
        if let Some(parsed) = find_live_session_by_run_id(&state, &run_id, |snapshot| {
            (!snapshot.scalar_rows.is_empty())
                .then(|| live_scalar_rows_as_parsed_table(&snapshot.scalar_rows))
        })
        .await
        {
            let total_rows = parsed.rows.len() as u64;
            tables.push(TableResource {
                table_id: "default".to_string(),
                revision: total_rows,
                schema_revision: 1,
                total_rows,
                columns: parsed.columns,
                rows_href: format!("/v2/analysis/runs/{run_id}/tables/default/rows"),
                columns_href: format!("/v2/analysis/runs/{run_id}/tables/default/rows"),
                binary_rows_href: format!("/v2/analysis/runs/{run_id}/tables/default/rows"),
            });
        }
    }

    let revision = tables.iter().map(|t| t.total_rows).sum();
    Ok(Json(TableListResource { revision, tables }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/runs/{run_id}/tables/{table_id}/rows",
    params(("run_id" = String, Path), ("table_id" = String, Path), RunScopedTableRowsQuery),
    responses(
        (status = 200, description = "Sessionless run/folder-scoped scalar table rows", body = TableRowsResource),
        (status = 400, description = "Invalid host path or query"),
        (status = 404, description = "Run or table not found"),
    ),
    tag = "analysis"
)]
pub async fn get_sessionless_run_table_rows(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, table_id)): AxumPath<(String, String)>,
    Query(query): Query<RunScopedTableRowsQuery>,
) -> Result<Json<TableRowsResource>, ApiError> {
    let target = resolve_table_source_path(
        &state,
        &run_id,
        query.folder_path.as_deref(),
        query.project_id.as_deref(),
    )
    .await?;

    let parsed_opt = if let Some(path) = target {
        let table_id_clone = table_id.clone();
        tokio::task::spawn_blocking(move || -> Result<Option<ParsedDiskTable>, ApiError> {
            let discovered = discover_disk_tables(&path);
            let chosen = discovered
                .iter()
                .find(|t| t.table_id == table_id_clone)
                .or_else(|| {
                    (table_id_clone == "default")
                        .then(|| discovered.first())
                        .flatten()
                });
            match chosen {
                Some(item) => Ok(Some(read_disk_table_file(&item.path)?)),
                None => Ok(None),
            }
        })
        .await
        .map_err(|error| ApiError::internal(format!("sessionless table rows task failed: {error}")))??
    } else {
        None
    };

    let parsed = match parsed_opt {
        Some(p) => p,
        None => {
            if query.folder_path.is_none()
                && query.project_id.as_deref().map(str::trim).is_none_or(str::is_empty)
                && table_id == "default"
            {
                if let Some(live_parsed) =
                    find_live_session_by_run_id(&state, &run_id, |snapshot| {
                        Some(live_scalar_rows_as_parsed_table(&snapshot.scalar_rows))
                    })
                    .await
                {
                    live_parsed
                } else {
                    return Err(ApiError::not_found(format!(
                        "table '{table_id}' not found for run '{run_id}'"
                    )));
                }
            } else {
                return Err(ApiError::not_found(format!(
                    "table '{table_id}' not found for run '{run_id}'"
                )));
            }
        }
    };

    let total_rows = parsed.rows.len() as u64;
    let time_col_idx = parsed
        .columns
        .iter()
        .position(|c| matches!(c.column_id.as_str(), "t" | "time" | "time_s"));

    // Resolve requested columns (preserving requested order or all columns when omitted).
    let selected_col_indices: Vec<usize> = if let Some(raw_cols) =
        query.columns.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        let mut indices = Vec::new();
        for requested in raw_cols.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(pos) = parsed
                .columns
                .iter()
                .position(|c| c.column_id == requested || c.quantity_id == requested)
            {
                if !indices.contains(&pos) {
                    indices.push(pos);
                }
            }
        }
        if indices.is_empty() {
            (0..parsed.columns.len()).collect()
        } else {
            indices
        }
    } else {
        (0..parsed.columns.len()).collect()
    };

    // Apply optional time range filter & hard limit.
    let mut row_indices: Vec<usize> = (0..parsed.rows.len())
        .filter(|&idx| {
            if let Some(tc) = time_col_idx {
                let t = parsed.rows[idx][tc];
                if let Some(min_t) = query.from_t {
                    if t < min_t {
                        return false;
                    }
                }
                if let Some(max_t) = query.to_t {
                    if t > max_t {
                        return false;
                    }
                }
            }
            true
        })
        .collect();

    if let Some(limit) = query.limit.filter(|&n| n > 0) {
        row_indices.truncate(limit as usize);
    }

    let tracked_decimation_cols: Vec<usize> = selected_col_indices
        .iter()
        .copied()
        .filter(|&idx| Some(idx) != time_col_idx)
        .collect();
    let (kept_indices, decimation) = decimate_disk_table_indices(
        &parsed.rows,
        &row_indices,
        &tracked_decimation_cols,
        query.target_points,
    );

    let columns: Vec<TableColumnMeta> = selected_col_indices
        .iter()
        .map(|&ci| {
            let src = &parsed.columns[ci];
            TableColumnMeta {
                column_id: src.column_id.clone(),
                quantity_id: src.quantity_id.clone(),
                label: src.label.clone(),
                unit: src.unit.clone(),
                dimension: src.dimension.clone(),
                component: src.component.clone(),
                reduction: src.reduction.clone(),
                value_type: src.value_type.clone(),
                scope: src.scope.clone(),
                object_id: src.object_id.clone(),
                expression_id: src.expression_id.clone(),
                weighting: src.weighting.clone(),
            }
        })
        .collect();

    let rows: Vec<Vec<f64>> = kept_indices
        .iter()
        .map(|&ri| {
            let src_row = &parsed.rows[ri];
            selected_col_indices
                .iter()
                .map(|&ci| src_row.get(ci).copied().unwrap_or(f64::NAN))
                .collect()
        })
        .collect();

    let returned_rows = rows.len() as u64;
    let cursor_start = kept_indices.first().map(|&i| i as u64 + 1).unwrap_or(0);
    let cursor_end = kept_indices.last().map(|&i| i as u64 + 1).unwrap_or(0);

    Ok(Json(TableRowsResource {
        table_id,
        revision: total_rows,
        schema_revision: 1,
        cursor_start,
        cursor_end,
        total_rows,
        returned_rows,
        series: None,
        columns,
        rows,
        decimation,
        resync_required: false,
    }))
}

// ============================================================================
// Sidecar Persistence (`.fullmag-analysis.json`)
// ============================================================================

#[utoipa::path(
    get,
    path = "/v2/analysis/persistence/sidecar",
    params(AnalysisSidecarQuery),
    responses(
        (status = 200, description = "Folder analysis sidecar document (.fullmag-analysis.json)", body = AnalysisSidecarDocument),
        (status = 400, description = "Invalid folder path or malformed sidecar JSON"),
        (status = 403, description = "Folder or sidecar file is unreadable"),
    ),
    tag = "analysis"
)]
pub async fn get_analysis_sidecar(
    State(state): State<Arc<AppState>>,
    Query(query): Query<AnalysisSidecarQuery>,
) -> Result<Json<AnalysisSidecarDocument>, ApiError> {
    let session_dir = active_session_dir_for_state(&state, None).await;
    let folder = canonicalize_host_path_with_policy(
        &query.folder_path,
        true,
        &state.data_root_policy,
        session_dir.as_deref(),
        state.submit_store_root.as_deref(),
    )?;
    let doc = tokio::task::spawn_blocking(move || read_sidecar_document(&folder))
        .await
        .map_err(|error| ApiError::internal(format!("sidecar read task failed: {error}")))??;
    Ok(Json(doc))
}

#[utoipa::path(
    put,
    path = "/v2/analysis/persistence/sidecar",
    params(AnalysisSidecarQuery),
    request_body = AnalysisSidecarDocument,
    responses(
        (status = 200, description = "Saved folder analysis sidecar document", body = AnalysisSidecarDocument),
        (status = 400, description = "Invalid folder path or sidecar payload"),
        (status = 403, description = "Folder is read-only, outside data_root, or not writable"),
        (status = 409, description = "Sidecar revision conflict"),
    ),
    tag = "analysis"
)]
pub async fn put_analysis_sidecar(
    State(state): State<Arc<AppState>>,
    Query(query): Query<AnalysisSidecarQuery>,
    Json(mut document): Json<AnalysisSidecarDocument>,
) -> Result<Json<AnalysisSidecarDocument>, ApiError> {
    let session_dir = active_session_dir_for_state(&state, None).await;
    let folder = canonicalize_host_path_with_policy(
        &query.folder_path,
        true,
        &state.data_root_policy,
        session_dir.as_deref(),
        state.submit_store_root.as_deref(),
    )?;
    if document.schema_version.trim().is_empty() {
        document.schema_version = "1".to_string();
    }
    let saved = tokio::task::spawn_blocking(move || write_sidecar_document(&folder, document))
        .await
        .map_err(|error| ApiError::internal(format!("sidecar write task failed: {error}")))??;
    Ok(Json(saved))
}

fn validate_sidecar_document(document: &AnalysisSidecarDocument) -> Result<(), ApiError> {
    use crate::schemas::postprocessing_definitions::AnalysisInputRef;
    use std::collections::{BTreeMap, BTreeSet};

    if !matches!(document.schema_version.as_str(), "1" | "2") {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "sidecar_invalid_schema_version",
            format!(
                "unsupported sidecar schema_version '{}' (expected \"1\" or \"2\")",
                document.schema_version
            ),
        ));
    }
    if let Some(doc_id) = document.document_id.as_deref() {
        if doc_id.trim().is_empty() {
            return Err(ApiError::bad_request(
                "sidecar document_id must be non-empty when present",
            ));
        }
    }

    let mut source_ids = BTreeSet::new();
    for (idx, source) in document.sources.iter().enumerate() {
        if source.source_id.trim().is_empty() || !source_ids.insert(source.source_id.as_str()) {
            return Err(ApiError::bad_request(format!(
                "sources[{idx}].source_id must be non-empty and unique"
            )));
        }
        if source.kind.trim().is_empty() || source.label.trim().is_empty() {
            return Err(ApiError::bad_request(format!(
                "sources[{idx}] kind and label must be non-empty"
            )));
        }
    }

    let mut by_id = BTreeMap::new();
    for (idx, record) in document.records.iter().enumerate() {
        let context = format!("records[{idx}]");
        if record.record_id.trim().is_empty()
            || by_id.insert(record.record_id.as_str(), record).is_some()
        {
            return Err(ApiError::bad_request(format!(
                "{context}.record_id must be non-empty and unique"
            )));
        }
        for (field, val) in [
            ("kind", &record.kind),
            ("module_id", &record.module_id),
            ("label", &record.label),
            ("updated_at_iso", &record.updated_at_iso),
        ] {
            if val.trim().is_empty() {
                return Err(ApiError::bad_request(format!(
                    "{context}.{field} must be non-empty"
                )));
            }
        }
        if let Some(folder_id) = record.folder_id.as_deref() {
            if folder_id.trim().is_empty() {
                return Err(ApiError::bad_request(format!(
                    "{context}.folder_id must be non-empty when present"
                )));
            }
        }
        if let Some(sid) = record.source_id.as_deref() {
            if sid.trim().is_empty() {
                return Err(ApiError::bad_request(format!(
                    "{context}.source_id must be non-empty when present"
                )));
            }
            if matches!(
                record.record_role.as_deref(),
                Some("analysis_folder" | "analytical_model_instance")
            ) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "conflicting_v1_v2_fields",
                    format!(
                        "{context} conflicting v1/v2 fields: {} must not carry legacy source_id",
                        record.record_role.as_deref().unwrap_or("")
                    ),
                ));
            }
        } else if record.record_role.is_none()
            && record.input_refs.is_empty()
            && record.data_ref.is_none()
        {
            return Err(ApiError::bad_request(format!(
                "{context} legacy v1 sidecar record requires source_id"
            )));
        }

        let scene_data_ref: Option<fullmag_authoring::ScenePostprocessingDataRef> =
            record.data_ref.clone().map(Into::into);
        let scene_input_refs: Vec<fullmag_authoring::SceneAnalysisInputRef> =
            record.input_refs.iter().cloned().map(Into::into).collect();
        // Legacy v1 sidecar records use `source_id` rather than `data_ref`; skip the
        // scene-only `data_ref required` check when `source_id` is present on a v1 record.
        let effective_role_for_check = if record.record_role.is_none()
            && record.data_ref.is_none()
            && record.input_refs.is_empty()
            && record.source_id.is_some()
        {
            Some("analysis_instance")
        } else {
            record.record_role.as_deref()
        };
        fullmag_authoring::validate_postprocessing_data_ref_and_inputs(
            effective_role_for_check,
            scene_data_ref.as_ref(),
            &scene_input_refs,
            &context,
        )
        .map_err(|err| {
            let msg = err.to_string();
            let code = if msg.contains("conflicting v1/v2") {
                "conflicting_v1_v2_fields"
            } else {
                "invalid_sidecar_record"
            };
            ApiError::with_status_and_code(StatusCode::BAD_REQUEST, code, msg)
        })?;

        // Sidecar v1/v2 coexistence guard: if both legacy `source_id` and `input_refs` are
        // present, they must agree (never flatten multi-source/non-source v2 records into one source_id).
        if let Some(sid) = record.source_id.as_deref() {
            if !record.input_refs.is_empty() {
                let source_inputs: Vec<_> = record
                    .input_refs
                    .iter()
                    .filter_map(|item| match item {
                        AnalysisInputRef::SourceDataset {
                            run_id,
                            source_id,
                            source_path,
                            ..
                        } => Some((run_id.as_str(), source_id.as_deref(), source_path.as_deref())),
                        _ => None,
                    })
                    .collect();
                if source_inputs.len() != 1 || source_inputs.len() != record.input_refs.len() {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "conflicting_v1_v2_fields",
                        format!(
                            "{context} conflicting v1/v2 fields: legacy source_id '{sid}' cannot coexist with non-single-source input_refs"
                        ),
                    ));
                }
                let (run_id, input_source_id, source_path) = source_inputs[0];
                let agrees = if let Some(explicit_sid) = input_source_id {
                    explicit_sid == sid
                } else {
                    sid == run_id
                        || sid.ends_with(&format!(":{run_id}"))
                        || source_path.is_some_and(|p| sid == p || sid.ends_with(p))
                };
                if !agrees {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "conflicting_v1_v2_fields",
                        format!(
                            "{context} conflicting v1/v2 fields: source_id '{sid}' disagrees with input_refs[0] (run_id='{run_id}')"
                        ),
                    ));
                }
            }
        }

        if matches!(
            record.record_role.as_deref(),
            Some("analysis_folder" | "analytical_model_instance")
        ) && !record.analytical_refs.is_empty()
        {
            return Err(ApiError::bad_request(format!(
                "{context} {} must not declare analytical_refs",
                record.record_role.as_deref().unwrap_or("")
            )));
        }
        let mut ref_ids = BTreeSet::new();
        for (ref_idx, binding) in record.analytical_refs.iter().enumerate() {
            let ref_ctx = format!("{context}.analytical_refs[{ref_idx}]");
            if !ref_ids.insert(binding.reference_id.as_str()) {
                return Err(ApiError::bad_request(format!(
                    "{ref_ctx}.reference_id must be unique within the record"
                )));
            }
            let scene_binding: fullmag_authoring::SceneAnalyticalReferenceBinding =
                binding.clone().into();
            fullmag_authoring::validate_analytical_reference_binding(&scene_binding, &ref_ctx)
                .map_err(|err| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "invalid_analytical_reference",
                        err.to_string(),
                    )
                })?;
        }
        if !record.payload.is_null() && !record.payload.is_object() {
            return Err(ApiError::bad_request(format!(
                "{context}.payload must be a JSON object or null"
            )));
        }
    }

    // Folder hierarchy existence, role, and acyclicity (separate from compute DAG).
    for (idx, record) in document.records.iter().enumerate() {
        let mut current_folder = record.folder_id.as_deref();
        let mut visited = BTreeSet::new();
        visited.insert(record.record_id.as_str());
        while let Some(folder_id) = current_folder {
            if !visited.insert(folder_id) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "sidecar_folder_cycle",
                    format!("records[{idx}] folder hierarchy is cyclic at '{folder_id}'"),
                ));
            }
            let Some(folder_rec) = by_id.get(folder_id) else {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "sidecar_dangling_reference",
                    format!("records[{idx}].folder_id '{folder_id}' does not exist"),
                ));
            };
            if folder_rec.record_role.as_deref() != Some("analysis_folder") {
                return Err(ApiError::bad_request(format!(
                    "records[{idx}].folder_id '{folder_id}' must reference an analysis_folder record"
                )));
            }
            current_folder = folder_rec.folder_id.as_deref();
        }
    }

    // Cross-record input_refs & analytical_refs target checks + compute DAG cycle detection.
    let mut compute_edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (idx, record) in document.records.iter().enumerate() {
        let context = format!("records[{idx}]");
        let edges = compute_edges.entry(record.record_id.as_str()).or_default();
        for (input_idx, input_ref) in record.input_refs.iter().enumerate() {
            let input_ctx = format!("{context}.input_refs[{input_idx}]");
            match input_ref {
                AnalysisInputRef::InstanceOutput { instance_id, .. } => {
                    if instance_id == &record.record_id {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "sidecar_compute_cycle",
                            format!(
                                "{input_ctx} computational cycle: '{}' cannot reference its own output",
                                record.record_id
                            ),
                        ));
                    }
                    let Some(producer) = by_id.get(instance_id.as_str()) else {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "sidecar_dangling_reference",
                            format!("{input_ctx} dangling reference: instance_id '{instance_id}' does not exist"),
                        ));
                    };
                    if matches!(
                        producer.record_role.as_deref(),
                        Some("analysis_folder" | "analytical_model_instance")
                    ) {
                        return Err(ApiError::bad_request(format!(
                            "{input_ctx} role mismatch: instance_id '{instance_id}' is not an analysis instance"
                        )));
                    }
                    edges.push(producer.record_id.as_str());
                }
                AnalysisInputRef::AnalyticalModel {
                    model_instance_id, ..
                } => {
                    if model_instance_id == &record.record_id {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "sidecar_compute_cycle",
                            format!(
                                "{input_ctx} computational cycle: '{}' cannot reference itself",
                                record.record_id
                            ),
                        ));
                    }
                    let Some(model_rec) = by_id.get(model_instance_id.as_str()) else {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "sidecar_dangling_reference",
                            format!(
                                "{input_ctx} dangling reference: model_instance_id '{model_instance_id}' does not exist"
                            ),
                        ));
                    };
                    if model_rec.record_role.as_deref() != Some("analytical_model_instance") {
                        return Err(ApiError::bad_request(format!(
                            "{input_ctx} role mismatch: model_instance_id '{model_instance_id}' must have record_role 'analytical_model_instance'"
                        )));
                    }
                    edges.push(model_rec.record_id.as_str());
                }
                AnalysisInputRef::SourceDataset { .. }
                | AnalysisInputRef::ImportedReference { .. } => {}
            }
        }
        for (ref_idx, binding) in record.analytical_refs.iter().enumerate() {
            if binding.binding_mode == "link" {
                let target_id = binding
                    .target_model_instance_id
                    .as_deref()
                    .unwrap_or_default();
                let Some(model_rec) = by_id.get(target_id) else {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "sidecar_dangling_reference",
                        format!(
                            "{context}.analytical_refs[{ref_idx}] dangling reference: target_model_instance_id '{target_id}' does not exist"
                        ),
                    ));
                };
                if model_rec.record_role.as_deref() != Some("analytical_model_instance") {
                    return Err(ApiError::bad_request(format!(
                        "{context}.analytical_refs[{ref_idx}] role mismatch: target_model_instance_id '{target_id}' must have record_role 'analytical_model_instance'"
                    )));
                }
            }
        }
    }

    let mut color: BTreeMap<&str, u8> = BTreeMap::new();
    fn visit_sidecar_dag<'a>(
        node: &'a str,
        edges: &BTreeMap<&'a str, Vec<&'a str>>,
        color: &mut BTreeMap<&'a str, u8>,
    ) -> Result<(), ApiError> {
        color.insert(node, 1);
        if let Some(deps) = edges.get(node) {
            for &dep in deps {
                match color.get(dep).copied().unwrap_or(0) {
                    1 => {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "sidecar_compute_cycle",
                            format!(
                                "computational dependency cycle detected involving '{node}' -> '{dep}'"
                            ),
                        ));
                    }
                    0 => visit_sidecar_dag(dep, edges, color)?,
                    _ => {}
                }
            }
        }
        color.insert(node, 2);
        Ok(())
    }
    for &node in compute_edges.keys() {
        if color.get(node).copied().unwrap_or(0) == 0 {
            visit_sidecar_dag(node, &compute_edges, &mut color)?;
        }
    }

    let mut result_ids = BTreeSet::new();
    for (idx, persisted) in document.persisted_results.iter().enumerate() {
        if persisted.result_id.trim().is_empty()
            || !result_ids.insert(persisted.result_id.as_str())
        {
            return Err(ApiError::bad_request(format!(
                "persisted_results[{idx}].result_id must be non-empty and unique"
            )));
        }
        for (field, val) in [
            ("producer_instance_id", &persisted.producer_instance_id),
            ("output_id", &persisted.output_id),
            ("output_revision", &persisted.output_revision),
            ("artifact_path", &persisted.artifact_path),
        ] {
            if val.trim().is_empty() {
                return Err(ApiError::bad_request(format!(
                    "persisted_results[{idx}].{field} must be non-empty"
                )));
            }
        }
        let Some(producer) = by_id.get(persisted.producer_instance_id.as_str()) else {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "sidecar_dangling_reference",
                format!(
                    "persisted_results[{idx}].producer_instance_id '{}' does not exist",
                    persisted.producer_instance_id
                ),
            ));
        };
        if producer.record_role.as_deref() == Some("analysis_folder") {
            return Err(ApiError::bad_request(format!(
                "persisted_results[{idx}].producer_instance_id '{}' cannot reference an analysis_folder",
                persisted.producer_instance_id
            )));
        }
    }

    Ok(())
}

fn atomic_write_sidecar_bytes(
    folder: &Path,
    target_filename: &str,
    bytes: &[u8],
) -> Result<(), ApiError> {
    use std::io::Write;

    let target = folder.join(target_filename);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "sidecar_symlink_rejected",
                format!("refusing to write through a symlinked {target_filename}"),
            ));
        }
    }

    let tmp_name = format!("{target_filename}.tmp-{}", crate::uuid_v4_hex());
    let tmp_path = folder.join(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(match error.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "sidecar_read_only",
                    format!("folder is not writable for sidecar persistence: {error}"),
                )
            }
            _ => ApiError::internal(format!("failed to write sidecar temp file: {error}")),
        });
    }
    if let Err(error) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(match error.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "sidecar_read_only",
                    format!("folder is not writable for sidecar persistence: {error}"),
                )
            }
            _ => ApiError::internal(format!("failed to commit sidecar file: {error}")),
        });
    }
    Ok(())
}

fn read_sidecar_document(folder: &Path) -> Result<AnalysisSidecarDocument, ApiError> {
    let path = folder.join(SIDECAR_FILENAME);
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(AnalysisSidecarDocument::default()),
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "sidecar_unreadable",
                format!("sidecar file is unreadable: '{}'", path.display()),
            ));
        }
        Err(err) => {
            return Err(ApiError::internal(format!(
                "failed to stat sidecar '{}': {err}",
                path.display()
            )));
        }
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "sidecar_symlink_rejected",
                    "analysis sidecar file must not be a symlink",
                ));
            }
            if meta.len() as usize > MAX_SIDECAR_BYTES {
                return Err(ApiError::bad_request(
                    "analysis sidecar file exceeds 8 MiB limit",
                ));
            }
        }
    }

    let bytes = fs::read(&path).map_err(|error| match error.kind() {
        ErrorKind::PermissionDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "sidecar_unreadable",
            format!("sidecar file is unreadable: '{error}'"),
        ),
        _ => ApiError::internal(format!("failed to read sidecar: {error}")),
    })?;
    serde_json::from_slice::<AnalysisSidecarDocument>(&bytes).map_err(|error| {
        ApiError::unprocessable(format!(
            "malformed .fullmag-analysis.json sidecar: {error}"
        ))
    })
}

fn write_sidecar_document(
    folder: &Path,
    mut document: AnalysisSidecarDocument,
) -> Result<AnalysisSidecarDocument, ApiError> {
    validate_sidecar_document(&document)?;

    let target = folder.join(SIDECAR_FILENAME);
    let mut existing_raw: Option<Vec<u8>> = None;
    let mut existing_doc: Option<AnalysisSidecarDocument> = None;

    match fs::symlink_metadata(&target) {
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "sidecar_read_only",
                format!("folder or sidecar is not accessible: '{err}'"),
            ));
        }
        Err(err) => {
            return Err(ApiError::internal(format!(
                "failed to stat existing sidecar '{}': {err}",
                target.display()
            )));
        }
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "sidecar_symlink_rejected",
                    "refusing to write through a symlinked .fullmag-analysis.json",
                ));
            }
            if meta.len() as usize <= MAX_SIDECAR_BYTES {
                if let Ok(raw) = fs::read(&target) {
                    if let Ok(parsed) = serde_json::from_slice::<AnalysisSidecarDocument>(&raw) {
                        existing_doc = Some(parsed);
                    }
                    existing_raw = Some(raw);
                }
            }
        }
    }

    let current_revision = existing_doc.as_ref().map_or(0, |doc| doc.revision);
    if let Some(expected) = document.expected_revision {
        if expected != current_revision {
            return Err(ApiError::conflict_with_code(
                "sidecar_revision_conflict",
                format!(
                    "sidecar revision conflict: expected {expected}, current {current_revision}"
                ),
            ));
        }
    }

    let next_revision = current_revision.checked_add(1).ok_or_else(|| {
        ApiError::conflict_with_code(
            "sidecar_revision_overflow",
            "sidecar document revision cannot be incremented",
        )
    })?;
    document.revision = next_revision;
    document.expected_revision = None;

    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| ApiError::bad_request(format!("failed to serialize sidecar: {error}")))?;
    if bytes.len() > MAX_SIDECAR_BYTES {
        return Err(ApiError::bad_request(
            "analysis sidecar payload exceeds 8 MiB limit",
        ));
    }

    // Spec 36 §8 & masterplan 1A: preserve original v1 sidecar untouched before the first v2 write.
    if document.schema_version == "2" {
        if let (Some(prev_doc), Some(prev_bytes)) = (existing_doc.as_ref(), existing_raw.as_deref()) {
            if prev_doc.schema_version == "1" {
                let backup_path = folder.join(SIDECAR_V1_BACKUP_FILENAME);
                if fs::symlink_metadata(&backup_path).is_err() {
                    atomic_write_sidecar_bytes(folder, SIDECAR_V1_BACKUP_FILENAME, prev_bytes)?;
                }
            }
        }
    }

    atomic_write_sidecar_bytes(folder, SIDECAR_FILENAME, &bytes)?;

    Ok(document)
}

// ============================================================================
// Unit & End-to-End Router Tests (Review Focus #1)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router_v2::build_v2_router;
    use crate::schemas::analysis_sessionless::{
        SavedAnalysisRecordDto, WorkspaceBrowseEntryKind, WorkspaceBrowseResponse,
    };
    use crate::schemas::trajectory_postprocessing::TrajectoryFolderScanResponse;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use fullmag_runner::{FemMeshPartPayload, FemMeshPayload};
    use serde_json::json;
    use std::time::Instant;
    use tempfile::TempDir;
    use tower::ServiceExt;

    fn write_minimal_zarr_v2_dir(dir: &Path, extra_attrs: serde_json::Value) {
        fs::create_dir_all(dir.join("m_t")).unwrap();
        fs::write(dir.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        let mut attrs = json!({
            "dt_s": 1.0e-12,
            "cell_size_m": [5.0e-9, 5.0e-9, 5.0e-9]
        });
        if let (Some(dst), Some(src)) = (attrs.as_object_mut(), extra_attrs.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        fs::write(dir.join(".zattrs"), serde_json::to_vec(&attrs).unwrap()).unwrap();
        fs::write(
            dir.join("m_t/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [8, 4, 4, 1, 3],
                "chunks": [8, 4, 4, 1, 3],
                "dtype": "<f4",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null
            }))
            .unwrap(),
        )
        .unwrap();
    }

    fn single_tet_fem_mesh(generation_id: &str, scale: f64) -> FemMeshPayload {
        FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: format!("test-tet-{generation_id}"),
            mesh_id: format!("mesh-{generation_id}"),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [scale, 0.0, 0.0],
                [0.0, scale, 0.0],
                [0.0, 0.0, scale],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                [0, 1, 2],
                [0, 1, 3],
                [0, 2, 3],
                [1, 2, 3],
            ]),
            boundary_markers: vec![1, 1, 1, 1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: vec![FemMeshPartPayload {
                id: "disk".to_string(),
                label: "Disk".to_string(),
                role: "magnetic_object".to_string(),
                object_id: Some("disk".to_string()),
                geometry_id: Some("disk".to_string()),
                material_id: None,
                element_start: 0,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 4,
                boundary_face_indices: vec![0, 1, 2, 3],
                node_start: 0,
                node_count: 4,
                node_indices: vec![0, 1, 2, 3],
                facet_global_ordinals: Vec::new(),
                bounds_min: Some([0.0, 0.0, 0.0]),
                bounds_max: Some([scale, scale, scale]),
            }],
            domain_mesh_mode: Some("single_domain".to_string()),
            domain_frame: None,
            generation_id: Some(generation_id.to_string()),
            per_domain_quality: HashMap::new(),
            build_report: None,
        }
    }

    #[tokio::test]
    async fn browse_and_scan_folder_rejects_relative_traversal_and_broken_symlinks() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();

        // Populate sweep trajectories + a regular file + a broken symlink.
        write_minimal_zarr_v2_dir(&root.join("H_010mT.zarr"), json!({}));
        write_minimal_zarr_v2_dir(&root.join("H_020mT.zarr"), json!({}));
        let plain_file = root.join("notes.txt");
        fs::write(&plain_file, b"hello").unwrap();

        #[cfg(unix)]
        let broken_link = {
            let link = root.join("broken_link");
            std::os::unix::fs::symlink(root.join("does_not_exist_target"), &link).unwrap();
            link
        };

        let app = build_v2_router().with_state(crate::router_v2::tests::test_app_state());

        // 1. Browse rejects relative `../etc`.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/workspace/browse?path=../etc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            matches!(resp.status(), StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
            "expected 400/403 for ../etc, got {}",
            resp.status()
        );

        // 2. Scan-folder rejects `../../secret`.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/analysis/postprocessing/trajectories/scan-folder")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&json!({ "folder_path": "../../secret" })).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            matches!(resp.status(), StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
            "expected 400/403 for ../../secret, got {}",
            resp.status()
        );

        // 3. Broken symlink target is rejected with 400/403 on both browse and scan-folder.
        #[cfg(unix)]
        {
            let encoded = crate::router_v2::middleware::session_scope::encode_uri_component(
                &broken_link.to_string_lossy(),
            );
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::GET)
                        .uri(format!("/v2/workspace/browse?path={encoded}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(
                matches!(resp.status(), StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
                "expected 400/403 for broken symlink browse, got {}",
                resp.status()
            );

            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v2/analysis/postprocessing/trajectories/scan-folder")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::to_vec(&json!({
                                "folder_path": broken_link.to_string_lossy()
                            }))
                            .unwrap(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(
                matches!(resp.status(), StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
                "expected 400/403 for broken symlink scan-folder, got {}",
                resp.status()
            );
        }

        // 4. Non-directory file path is rejected with 400/403.
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/analysis/postprocessing/trajectories/scan-folder")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "folder_path": plain_file.to_string_lossy()
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            matches!(resp.status(), StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
            "expected 400/403 for non-directory file path, got {}",
            resp.status()
        );

        // 5. Valid canonicalized absolute host path succeeds on browse.
        let encoded_root = crate::router_v2::middleware::session_scope::encode_uri_component(
            &root.to_string_lossy(),
        );
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v2/workspace/browse?path={encoded_root}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let browse: WorkspaceBrowseResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(browse.current_path, root.to_string_lossy());
        assert!(browse.parent_path.is_some());
        assert!(browse
            .entries
            .iter()
            .any(|e| e.name == "H_010mT.zarr" && e.kind == WorkspaceBrowseEntryKind::Zarr));
        assert!(browse
            .entries
            .iter()
            .any(|e| e.name == "notes.txt" && e.kind == WorkspaceBrowseEntryKind::File));

        // 6. Valid canonicalized absolute host path succeeds on scan-folder in < 150 ms
        //    and detects sweep param H (mT) -> [10.0, 20.0].
        let t0 = Instant::now();
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/analysis/postprocessing/trajectories/scan-folder")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "folder_path": root.to_string_lossy()
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let elapsed_ms = t0.elapsed().as_millis();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(
            elapsed_ms < 150,
            "scan-folder took {elapsed_ms} ms, expected < 150 ms"
        );
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let scan: TrajectoryFolderScanResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(scan.root_path, root.to_string_lossy());
        assert_eq!(scan.members.len(), 2);
        assert_eq!(scan.members[0].name, "H_010mT.zarr");
        assert_eq!(scan.members[1].name, "H_020mT.zarr");
        let sweep = scan
            .detected_sweep
            .expect("sweep parameter H_010mT / H_020mT must be auto-detected");
        assert_eq!(sweep.name, "H");
        assert_eq!(sweep.unit, "mT");
        assert_eq!(sweep.values, vec![10.0, 20.0]);

        // 7. Compatibility alias under /v2/sessions/current/... also returns 200 OK.
        let alias_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/analysis/postprocessing/trajectories/scan-folder")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "folder_path": root.to_string_lossy()
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(alias_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn sessionless_run_field_and_hysteresis_load_with_partial_files() {
        let tmp = TempDir::new().unwrap();
        let run_dir = tmp.path().canonicalize().unwrap();

        // 1. Write run-local FEM mesh + eigenmode metadata + binary complex vector (4 nodes * 6 f64).
        let run_mesh = single_tet_fem_mesh("run-gen-01", 10.0e-9);
        let run_fp = fullmag_runner::fem_mesh_topology_fingerprint(&run_mesh);
        fs::write(
            run_dir.join("fem_mesh.json"),
            serde_json::to_vec(&run_mesh).unwrap(),
        )
        .unwrap();

        let mode_meta_dir = run_dir.join("eigen/modes/sample_0000");
        let mode_bin_dir = run_dir.join("eigen/mode_fields/sample_0000/mode_0000");
        fs::create_dir_all(&mode_meta_dir).unwrap();
        fs::create_dir_all(&mode_bin_dir).unwrap();

        let mut complex_bytes = Vec::with_capacity(4 * 6 * 8);
        for node in 0..4usize {
            let vals: [f64; 6] = [
                (node as f64 + 1.0) * 0.1,
                0.05,
                0.2,
                -0.1,
                0.0,
                0.01 * node as f64,
            ];
            for v in vals {
                complex_bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        fs::write(mode_bin_dir.join("vector.bin"), &complex_bytes).unwrap();
        fs::write(
            mode_meta_dir.join("mode_0000.json"),
            serde_json::to_vec(&json!({
                "component_count": 3,
                "complex_pair_count": 12,
                "payload_value_count": 24,
                "available_views": ["complex", "real", "imag", "abs", "amplitude", "phase", "phase_rotated_real"],
                "default_view": "complex",
                "default_phase_rad": 0.0,
                "component_basis": "global_cartesian_xyz",
                "source_mesh_identity": {
                    "mesh_generation_id": "run-gen-01",
                    "mesh_revision": 1,
                    "topology_fingerprint": run_fp,
                    "indexing": "full_domain_node_order",
                    "node_count": 4
                }
            }))
            .unwrap(),
        )
        .unwrap();

        // 2. Write partial hysteresis folder (ONLY hysteresis_points.json — no metrics/minor-loops!).
        fs::write(
            run_dir.join("hysteresis_points.json"),
            serde_json::to_vec(&json!([
                {
                    "point_id": 0,
                    "field_value_mT": 100.0,
                    "m_parallel": 0.98,
                    "m_oop": 0.0,
                    "m_ip": 0.98,
                    "m_avg": [0.98, 0.0, 0.0],
                    "status": "converged"
                },
                {
                    "point_id": 1,
                    "field_value_mT": 0.0,
                    "m_parallel": 0.65,
                    "m_oop": 0.0,
                    "m_ip": 0.65,
                    "m_avg": [0.65, 0.0, 0.0],
                    "status": "converged"
                },
                {
                    "point_id": 2,
                    "field_value_mT": -20.0,
                    "m_parallel": -0.55,
                    "m_oop": 0.0,
                    "m_ip": -0.55,
                    "m_avg": [-0.55, 0.0, 0.0],
                    "status": "converged"
                },
                {
                    "point_id": 3,
                    "field_value_mT": 25.0,
                    "m_parallel": 0.60,
                    "m_oop": 0.0,
                    "m_ip": 0.60,
                    "m_avg": [0.60, 0.0, 0.0],
                    "status": "converged"
                }
            ]))
            .unwrap(),
        )
        .unwrap();

        // Build empty-session router (state.current_live_state == None!).
        let state = crate::router_v2::tests::test_app_state();
        assert!(state.current_live_state.read().await.is_none());
        let app = build_v2_router().with_state(state);
        let encoded_folder = crate::router_v2::middleware::session_scope::encode_uri_component(
            &run_dir.to_string_lossy(),
        );

        // A. Run-scoped datasets loads cleanly without an active session.
        let ds_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/ext-fem-run/datasets?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ds_resp.status(), StatusCode::OK);

        // B. Run-scoped FMVP v5 eigenmode vector loads cleanly and validates against run's mesh.
        let vec_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/ext-fem-run/fields/analysis:eigen:sample-0:mode-0/samples/vector?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(vec_resp.status(), StatusCode::OK);
        assert_eq!(
            vec_resp
                .headers()
                .get("x-fullmag-encoding")
                .and_then(|v| v.to_str().ok()),
            Some("FMVP;version=5")
        );
        assert_eq!(
            vec_resp
                .headers()
                .get("x-fullmag-mesh-topology-hash")
                .and_then(|v| v.to_str().ok()),
            Some(run_fp.as_str())
        );
        let vec_bytes = axum::body::to_bytes(vec_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(&vec_bytes[0..4], b"FMVP");
        assert_eq!(vec_bytes[4], 5);

        // C. Run-scoped FMMT v2 mesh loads cleanly.
        let mesh_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/ext-fem-run/fields/analysis:eigen:sample-0:mode-0/mesh?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mesh_resp.status(), StatusCode::OK);
        assert_eq!(
            mesh_resp
                .headers()
                .get("x-fullmag-encoding")
                .and_then(|v| v.to_str().ok()),
            Some("FMMT;version=2")
        );
        let mesh_bytes = axum::body::to_bytes(mesh_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(&mesh_bytes[0..4], b"FMMT");

        // D. Sessionless hysteresis endpoints load with partial files (points, branches, metrics, minor-loops, step).
        for suffix in ["points", "branches", "metrics", "minor-loops", "steps/1"] {
            let h_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::GET)
                        .uri(format!(
                            "/v2/analysis/runs/ext-fem-run/hysteresis/stage_0/{suffix}?folder_path={encoded_folder}"
                        ))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                h_resp.status(),
                StatusCode::OK,
                "sessionless hysteresis /{suffix} failed with {}",
                h_resp.status()
            );
        }

        // E. `.fullmag-analysis.json` sidecar GET (empty default) -> PUT -> GET round-trip.
        let get_empty = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/persistence/sidecar?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_empty.status(), StatusCode::OK);
        let empty_doc: AnalysisSidecarDocument = serde_json::from_slice(
            &axum::body::to_bytes(get_empty.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(empty_doc.schema_version, "1");
        assert!(empty_doc.records.is_empty());

        let doc_to_save = AnalysisSidecarDocument {
            schema_version: "1".to_string(),
            records: vec![SavedAnalysisRecordDto {
                record_id: "rec-1".to_string(),
                kind: "postprocess-recipe".to_string(),
                source_id: Some("saved-run:ext-fem-run".to_string()),
                module_id: "analysis.postprocess".to_string(),
                label: "FMR FFT Recipe".to_string(),
                schema_version: "1".to_string(),
                record_role: None,
                folder_id: None,
                sort_order: None,
                data_ref: None,
                input_refs: Vec::new(),
                analytical_refs: Vec::new(),
                payload: json!({ "operation": "temporal_fft", "window": "hann" }),
                updated_at_iso: "2026-11-26T00:00:00Z".to_string(),
            }],
            ..AnalysisSidecarDocument::default()
        };
        let put_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!(
                        "/v2/analysis/persistence/sidecar?folder_path={encoded_folder}"
                    ))
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&doc_to_save).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_resp.status(), StatusCode::OK);
        let saved_doc: AnalysisSidecarDocument = serde_json::from_slice(
            &axum::body::to_bytes(put_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(saved_doc.revision, 1);
        assert!(run_dir.join(".fullmag-analysis.json").is_file());

        let get_saved = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/persistence/sidecar?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_saved.status(), StatusCode::OK);
        let roundtrip: AnalysisSidecarDocument = serde_json::from_slice(
            &axum::body::to_bytes(get_saved.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(roundtrip, saved_doc);
        assert_eq!(roundtrip.records, doc_to_save.records);

        // F. Mesh identity validation fails closed (409) when the run's mesh does NOT match mode metadata.
        let wrong_mesh = single_tet_fem_mesh("wrong-gen", 99.0e-9);
        fs::write(
            run_dir.join("fem_mesh.json"),
            serde_json::to_vec(&wrong_mesh).unwrap(),
        )
        .unwrap();
        let mismatch_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/ext-fem-run/fields/analysis:eigen:sample-0:mode-0/samples/vector?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mismatch_resp.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn sessionless_run_field_validates_against_run_mesh_not_active_session_mesh() {
        let tmp = TempDir::new().unwrap();
        let run_dir = tmp.path().canonicalize().unwrap();

        let run_mesh = single_tet_fem_mesh("saved-run-mesh", 15.0e-9);
        let run_fp = fullmag_runner::fem_mesh_topology_fingerprint(&run_mesh);
        fs::write(
            run_dir.join("fem_mesh.json"),
            serde_json::to_vec(&run_mesh).unwrap(),
        )
        .unwrap();

        let mode_meta_dir = run_dir.join("eigen/modes/sample_0000");
        let mode_bin_dir = run_dir.join("eigen/mode_fields/sample_0000/mode_0000");
        fs::create_dir_all(&mode_meta_dir).unwrap();
        fs::create_dir_all(&mode_bin_dir).unwrap();
        let bytes: Vec<u8> = (0..(4 * 6))
            .flat_map(|i| ((i as f64) * 0.05).to_le_bytes())
            .collect();
        fs::write(mode_bin_dir.join("vector.bin"), &bytes).unwrap();
        fs::write(
            mode_meta_dir.join("mode_0000.json"),
            serde_json::to_vec(&json!({
                "component_count": 3,
                "complex_pair_count": 12,
                "payload_value_count": 24,
                "available_views": ["complex", "real", "imag", "abs", "amplitude", "phase", "phase_rotated_real"],
                "default_view": "complex",
                "default_phase_rad": 0.0,
                "component_basis": "global_cartesian_xyz",
                "source_mesh_identity": {
                    "mesh_generation_id": "saved-run-mesh",
                    "mesh_revision": 1,
                    "topology_fingerprint": run_fp,
                    "indexing": "full_domain_node_order",
                    "node_count": 4
                }
            }))
            .unwrap(),
        )
        .unwrap();

        // Active live session carries a COMPLETELY DIFFERENT FEM mesh.
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut live = state.current_live_state.write().await;
            let snapshot = live.as_mut().unwrap();
            let active_mesh = single_tet_fem_mesh("unrelated-active-mesh", 999.0e-9);
            assert_ne!(
                fullmag_runner::fem_mesh_topology_fingerprint(&active_mesh),
                run_fp
            );
            snapshot.fem_mesh = Some(active_mesh.into());
        }

        let app = build_v2_router().with_state(state);
        let encoded_folder = crate::router_v2::middleware::session_scope::encode_uri_component(
            &run_dir.to_string_lossy(),
        );
        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/saved-fem/fields/analysis:eigen:sample-0:mode-0/samples/vector?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("x-fullmag-mesh-topology-hash")
                .and_then(|v| v.to_str().ok()),
            Some(run_fp.as_str())
        );
    }

    #[tokio::test]
    async fn sessionless_run_tables_reads_fullmag_csv_and_mumax3_tsv_with_decimation() {
        let tmp = TempDir::new().unwrap();
        let run_dir = tmp.path().join("llg_run");
        fs::create_dir_all(run_dir.join("tables/default")).unwrap();

        let mut csv_lines = vec!["step,t,mx,my,mz,e_total".to_string()];
        for i in 0..40 {
            let t = (i as f64) * 1.0e-11;
            let mx = (t * 1.0e10).cos();
            let my = (t * 1.0e10).sin();
            csv_lines.push(format!("{i},{t:.6e},{mx:.6},{my:.6},0.0,-1.5e-18"));
        }
        fs::write(run_dir.join("tables/default/table.csv"), csv_lines.join("\n")).unwrap();

        // Also write a MuMax3-style TSV file alongside it.
        fs::write(
            run_dir.join("mumax_extra.tsv"),
            "# t (s)\tmx ()\tB_extx (T)\n0.0\t1.0\t0.05\n1.0e-11\t0.8\t0.02\n",
        )
        .unwrap();

        let state = crate::router_v2::tests::test_app_state();
        let app = build_v2_router().with_state(state);
        let encoded_folder = crate::router_v2::middleware::session_scope::encode_uri_component(
            &run_dir.to_string_lossy(),
        );

        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/llg_run/tables?folder_path={encoded_folder}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body = axum::body::to_bytes(list_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let list: TableListResource = serde_json::from_slice(&list_body).unwrap();
        assert_eq!(list.tables.len(), 2);
        assert_eq!(list.tables[0].table_id, "default");
        assert_eq!(list.tables[0].total_rows, 40);
        assert_eq!(list.tables[1].table_id, "mumax_extra");
        assert_eq!(list.tables[1].columns[2].column_id, "B_extx");
        assert_eq!(list.tables[1].columns[2].unit, "T");

        // Fetch decimated rows from default table.
        let rows_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/v2/analysis/runs/llg_run/tables/default/rows?folder_path={encoded_folder}&columns=t,mx,my&target_points=12"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rows_resp.status(), StatusCode::OK);
        let rows_body = axum::body::to_bytes(rows_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let rows: TableRowsResource = serde_json::from_slice(&rows_body).unwrap();
        assert_eq!(rows.total_rows, 40);
        assert_eq!(rows.columns.len(), 3);
        assert!(rows.decimation.is_some());
        assert!(rows.rows.len() <= 14 && rows.rows.len() >= 4);
        // Endpoints preserved.
        assert!((rows.rows[0][0] - 0.0).abs() < 1e-18);
        assert!((rows.rows.last().unwrap()[0] - 39.0e-11).abs() < 1e-18);
    }

    #[test]
    fn decimate_disk_table_indices_preserves_opposing_column_extrema() {
        // Construct 60 rows where row 23 has opposing spikes (+100 in col 1, -100 in col 2)
        // whose row-sum is 0. Per-column min/max decimation MUST preserve row 23!
        let mut rows: Vec<Vec<f64>> = (0..60)
            .map(|i| vec![i as f64 * 1e-12, 0.0, 0.0])
            .collect();
        rows[23] = vec![23.0e-12, 100.0, -100.0];
        let all: Vec<usize> = (0..60).collect();
        let (kept, meta) = decimate_disk_table_indices(&rows, &all, &[1, 2], Some(16));
        assert!(meta.as_ref().is_some_and(|m| m.extrema_preserved && m.endpoints_preserved));
        assert_eq!(kept.first(), Some(&0));
        assert_eq!(kept.last(), Some(&59));
        assert!(
            kept.contains(&23),
            "opposing column spike at row 23 must be preserved despite zero column sum (kept={kept:?})"
        );
    }

    #[tokio::test]
    async fn sessionless_endpoints_resolve_non_default_open_live_session_by_run_id() {
        let tmp = TempDir::new().unwrap();
        let dir_a = tmp.path().join("session_a_artifacts");
        let dir_b = tmp.path().join("session_b_artifacts");
        fs::create_dir_all(dir_a.join("tables/default")).unwrap();
        fs::create_dir_all(dir_b.join("tables/default")).unwrap();
        fs::write(
            dir_a.join("tables/default/table.csv"),
            "step,t,mx,my,mz\n0,0.0,1.0,0.0,0.0\n",
        )
        .unwrap();
        fs::write(
            dir_b.join("tables/default/table.csv"),
            "step,t,mx,my,mz\n0,0.0,-0.5,0.5,0.707\n1,1e-11,-0.4,0.6,0.692\n",
        )
        .unwrap();

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let template_snap = state
            .current_live_state
            .read()
            .await
            .clone()
            .expect("template live snapshot");

        let mut snap_a = template_snap.clone();
        snap_a.session.session_id = "session-1hole".to_string();
        snap_a.session.run_id = "run-live-1hole".to_string();
        snap_a.session.artifact_dir = dir_a.to_string_lossy().to_string();
        if let Some(run) = snap_a.run.as_mut() {
            run.run_id = "run-live-1hole".to_string();
            run.artifact_dir = dir_a.to_string_lossy().to_string();
        }
        snap_a.fem_mesh = None;
        *state.current_live_state.write().await = Some(snap_a.clone());

        let mut snap_b = template_snap;
        snap_b.session.session_id = "session-2holes".to_string();
        snap_b.session.run_id = "run-live-2holes".to_string();
        snap_b.session.artifact_dir = dir_b.to_string_lossy().to_string();
        if let Some(run) = snap_b.run.as_mut() {
            run.run_id = "run-live-2holes".to_string();
            run.artifact_dir = dir_b.to_string_lossy().to_string();
        }
        let mesh_b = single_tet_fem_mesh("two-holes-mesh", 20.0e-9);
        let expected_fp_b = fullmag_runner::fem_mesh_topology_fingerprint(&mesh_b);
        snap_b.fem_mesh = Some(mesh_b.into());

        let ctx_a = Arc::new(crate::types::LiveSessionContext::new(16, 1));
        ctx_a.current_live_state.try_write().unwrap().replace(snap_a);
        let ctx_b = Arc::new(crate::types::LiveSessionContext::new(16, 1));
        ctx_b.current_live_state.try_write().unwrap().replace(snap_b);
        {
            let mut sessions = state.live_sessions.write().unwrap();
            sessions.insert("session-1hole".to_string(), ctx_a);
            sessions.insert("session-2holes".to_string(), ctx_b);
        }

        // 1. Artifact directory lookup resolves non-default session B by concrete run_id.
        let resolved_b = resolve_run_or_folder_artifact_dir(&state, "run-live-2holes", None, None)
            .await
            .expect("must resolve session-2holes artifact_dir from live_sessions");
        assert_eq!(resolved_b, dir_b);

        // 2. FEM mesh lookup resolves non-default session B's in-memory mesh by concrete run_id.
        let mesh_scope_b =
            active_session_mesh_for_live_run_scope(&state, "run-live-2holes", None, None)
                .await
                .expect("must resolve session-2holes fem_mesh from live_sessions");
        assert_eq!(mesh_scope_b.topology_fingerprint, expected_fp_b);

        // 3. Sessionless /tables endpoint returns session B's 2-row table, not session A's 1-row table.
        let app = build_v2_router().with_state(state);
        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/analysis/runs/run-live-2holes/tables")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let list: TableListResource = serde_json::from_slice(&body).unwrap();
        assert_eq!(list.tables.len(), 1);
        assert_eq!(list.tables[0].total_rows, 2);
    }

    #[tokio::test]
    async fn explicit_project_resolves_its_own_run_even_when_the_default_session_uses_the_same_id() {
        let tmp = TempDir::new().unwrap();
        let run = "run-shared-name";
        let selected = tmp.path().join("projects/project-saved/runs").join(run);
        let other = tmp.path().join("projects/project-live/runs").join(run);
        for dir in [&selected, &other] {
            fs::create_dir_all(dir.join("eigen")).unwrap();
            fs::write(dir.join("eigen/spectrum.v2.json"), br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#).unwrap();
        }
        let base = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut state = (*base).clone();
        state.current_workspace_root = tmp.path().to_path_buf();
        let state = Arc::new(state);
        {
            let mut slot = state.current_live_state.write().await;
            let snapshot = slot.as_mut().unwrap();
            snapshot.session.run_id = run.to_owned();
            snapshot.session.artifact_dir = other.to_string_lossy().to_string();
            if let Some(active) = &mut snapshot.run {
                active.run_id = run.to_owned();
                active.artifact_dir = snapshot.session.artifact_dir.clone();
            }
        }
        // A second open session can also own this same external run_id without having
        // published a copy into the projects index. Check each candidate's ownership.
        let second = tmp.path().join("other-live-artifacts");
        fs::create_dir_all(&second).unwrap();
        fs::write(second.join("manifest.json"), br#"{"project_id":"project-other-live"}"#).unwrap();
        let mut snapshot = state.current_live_state.read().await.clone().unwrap();
        snapshot.session.session_id = "other-open-session".into();
        snapshot.session.artifact_dir = second.to_string_lossy().to_string();
        if let Some(active) = &mut snapshot.run { active.artifact_dir = snapshot.session.artifact_dir.clone(); }
        let ctx = Arc::new(crate::types::LiveSessionContext::new(16, 1));
        *ctx.current_live_state.write().await = Some(snapshot);
        state.live_sessions.write().unwrap().insert("other-open-session".into(), ctx);
        let app = build_v2_router().with_state(state.clone());
        for id in [run, "current", "run:current"] {
            assert_eq!(resolve_run_or_folder_artifact_dir(&state, id, None, Some("project-other-live")).await.unwrap(), second);
            assert_eq!(resolve_run_or_folder_artifact_dir(&state, id, None, Some("project-saved")).await.unwrap(), selected);
            let err = resolve_run_or_folder_artifact_dir(&state, id, None, Some("project-absent")).await.unwrap_err();
            assert_eq!(err.status, StatusCode::NOT_FOUND);
            for resource in ["datasets", "tables"] {
                let url = format!("/v2/analysis/runs/{id}/{resource}?project_id=project-absent");
                let response = app.clone().oneshot(Request::builder().uri(url).body(Body::empty()).unwrap()).await.unwrap();
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
            }
        }
        assert_eq!(resolve_run_or_folder_artifact_dir(&state, run, None, None).await.unwrap(), other);
    }

    #[tokio::test]
    async fn sidecar_v2_preserves_v1_backup_validates_dag_conflicts_pin_revisions_limits_and_403() {
        let tmp = TempDir::new().unwrap();
        let folder = tmp.path().join("study-folder");
        fs::create_dir_all(&folder).unwrap();
        let encoded = crate::router_v2::middleware::session_scope::encode_uri_component(
            &folder.to_string_lossy(),
        );

        let base = crate::router_v2::tests::test_app_state();
        let app = build_v2_router().with_state(base.clone());

        // 1. Seed a legacy v1 sidecar on disk directly (with `source_id`, no `revision`).
        let legacy_v1_json = serde_json::to_vec_pretty(&json!({
            "schema_version": "1",
            "records": [{
                "record_id": "legacy-fft-1",
                "kind": "postprocess-recipe",
                "source_id": "saved-run:run-a",
                "module_id": "analysis.postprocess",
                "label": "Legacy v1 FFT",
                "schema_version": "1",
                "payload": { "operation": "temporal_fft", "window": "hann" },
                "updated_at_iso": "2026-11-26T00:00:00Z"
            }]
        }))
        .unwrap();
        fs::write(folder.join(SIDECAR_FILENAME), &legacy_v1_json).unwrap();

        // Read legacy v1 document via GET.
        let get_v1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_v1.status(), StatusCode::OK);
        let parsed_v1: AnalysisSidecarDocument = serde_json::from_slice(
            &axum::body::to_bytes(get_v1.into_body(), 1024 * 1024).await.unwrap(),
        )
        .unwrap();
        assert_eq!(parsed_v1.schema_version, "1");
        assert_eq!(parsed_v1.revision, 0);
        assert_eq!(parsed_v1.records[0].source_id.as_deref(), Some("saved-run:run-a"));

        // 2. Write a rich v2 sidecar (coexisting v1 record + folder + sourceless draft + analytical model + 2-run comparison + Carbon #2 IDs).
        let v2_payload = json!({
            "schema_version": "2",
            "document_id": "doc-fmr-01",
            "expected_revision": 0,
            "sources": [
                { "source_id": "src:run-a", "kind": "saved-run", "label": "Run A", "run_id": "run-a", "stage_id": "ringdown", "dataset_revision": "r1" },
                { "source_id": "src:run-b", "kind": "saved-run", "label": "Run B", "run_id": "run-b", "stage_id": "ringdown", "dataset_revision": "r2" }
            ],
            "records": [
                {
                    "record_id": "legacy-fft-1",
                    "kind": "postprocess-recipe",
                    "source_id": "saved-run:run-a",
                    "module_id": "analysis.postprocess",
                    "label": "Legacy v1 FFT",
                    "schema_version": "1",
                    "payload": { "operation": "temporal_fft" },
                    "updated_at_iso": "2026-11-26T00:00:00Z"
                },
                {
                    "record_id": "folder-fmr",
                    "kind": "postprocess-recipe",
                    "module_id": "analysis.workspace",
                    "label": "FMR Study",
                    "schema_version": "analysis.workspace.folder.v2",
                    "record_role": "analysis_folder",
                    "sort_order": 0,
                    "payload": {},
                    "updated_at_iso": "2026-12-30T00:00:00Z"
                },
                {
                    "record_id": "amodel-kittel",
                    "kind": "reference-overlay",
                    "module_id": "analysis.analytical-model",
                    "label": "Kittel · Free Layer",
                    "schema_version": "analysis.workspace.analytical_model.v2",
                    "record_role": "analytical_model_instance",
                    "folder_id": "folder-fmr",
                    "sort_order": 1,
                    "payload": { "model_id": "fmr.kittel" },
                    "updated_at_iso": "2026-12-30T00:00:00Z"
                },
                {
                    "record_id": "draft-sourceless",
                    "kind": "postprocess-recipe",
                    "module_id": "analysis.analytical-study",
                    "label": "Standalone Draft",
                    "schema_version": "analysis.workspace.instance.v2",
                    "record_role": "analysis_instance",
                    "folder_id": "folder-fmr",
                    "sort_order": 2,
                    "payload": {},
                    "updated_at_iso": "2026-12-30T00:00:00Z"
                },
                {
                    "record_id": "cmp-two-runs",
                    "kind": "postprocess-recipe",
                    "module_id": "analysis.comparison",
                    "label": "Run A vs Run B + Kittel",
                    "schema_version": "analysis.workspace.instance.v2",
                    "record_role": "analysis_instance",
                    "folder_id": "folder-fmr",
                    "sort_order": 3,
                    "input_refs": [
                        {
                            "kind": "source_dataset",
                            "run_id": "run-a",
                            "stage_id": "ringdown",
                            "source_id": "src:run-a",
                            "dataset_id": "fft-spectrum",
                            "dataset_revision": "r1",
                            "role": "series_a",
                            "sample_id": "sample-0001",
                            "item_id": "item-0001",
                            "branch_id": "branch-fmr-0",
                            "field_id": "field-m",
                            "mode_id": "mode-0001"
                        },
                        {
                            "kind": "source_dataset",
                            "run_id": "run-b",
                            "stage_id": "ringdown",
                            "source_id": "src:run-b",
                            "dataset_id": "fft-spectrum",
                            "dataset_revision": "r2",
                            "role": "series_b",
                            "branch_id": "branch-fmr-1",
                            "mode_id": "mode-0002"
                        },
                        {
                            "kind": "analytical_model",
                            "model_instance_id": "amodel-kittel",
                            "model_revision": "1",
                            "role": "theory",
                            "quantity_id": "f0_scalar",
                            "branch_id": "kittel-main",
                            "mode_id": "kittel-m0",
                            "sample_id": "kittel-s0"
                        }
                    ],
                    "analytical_refs": [
                        {
                            "reference_id": "ref-link-1",
                            "binding_mode": "link",
                            "quantity_id": "f0_scalar",
                            "target_model_instance_id": "amodel-kittel",
                            "branch_id": "kittel-main",
                            "mode_id": "kittel-m0",
                            "sample_id": "kittel-s0",
                            "presentation": { "visible": true, "color_token": "--fm-chart-peach", "line_style": "dashed" }
                        },
                        {
                            "reference_id": "ref-pin-1",
                            "binding_mode": "pin",
                            "quantity_id": "f0_scalar",
                            "branch_id": "kittel-main",
                            "mode_id": "kittel-m0",
                            "sample_id": "kittel-s0",
                            "pinned_snapshot": {
                                "model_id": "fmr.kittel",
                                "model_version": "1.0.0",
                                "f0_hz": 8.88e9
                            },
                            "presentation": { "visible": true, "line_style": "dotted" }
                        }
                    ],
                    "payload": {},
                    "updated_at_iso": "2026-12-30T00:00:00Z"
                }
            ]
        });

        let put_v2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                    .header("content-type", "application/json")
                    .body(Body::from(v2_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_v2.status(), StatusCode::OK);
        let saved_v2: AnalysisSidecarDocument = serde_json::from_slice(
            &axum::body::to_bytes(put_v2.into_body(), 1024 * 1024).await.unwrap(),
        )
        .unwrap();
        assert_eq!(saved_v2.schema_version, "2");
        assert_eq!(saved_v2.revision, 1);
        assert_eq!(saved_v2.records.len(), 5);

        // Original v1 recovery backup MUST exist byte-for-byte intact.
        let backup_bytes = fs::read(folder.join(SIDECAR_V1_BACKUP_FILENAME))
            .expect("v1 recovery backup must be preserved on first v2 write");
        assert_eq!(backup_bytes, legacy_v1_json);

        // Re-read verifies IDs, roles, and Carbon #2 selection identities survive round-trip.
        let get_v2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_v2.status(), StatusCode::OK);
        let reread_v2: AnalysisSidecarDocument = serde_json::from_slice(
            &axum::body::to_bytes(get_v2.into_body(), 1024 * 1024).await.unwrap(),
        )
        .unwrap();
        assert_eq!(reread_v2, saved_v2);

        // 3. Stale `expected_revision` must return 409 Conflict without touching disk.
        let mut stale_payload = v2_payload.clone();
        stale_payload["expected_revision"] = json!(0);
        let conflict_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                    .header("content-type", "application/json")
                    .body(Body::from(stale_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);

        // 4. Reject compute cycle, folder cycle, dangling ref, conflicting v1/v2, and invalid pin.
        let invalid_cases = vec![
            (
                "compute_cycle",
                json!({
                    "schema_version": "2",
                    "expected_revision": 1,
                    "records": [
                        {
                            "record_id": "a", "kind": "postprocess-recipe", "module_id": "analysis.fft-spectrum",
                            "label": "A", "schema_version": "2", "record_role": "analysis_instance",
                            "input_refs": [{ "kind": "instance_output", "instance_id": "b", "output_id": "s", "output_revision": "1" }],
                            "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                        },
                        {
                            "record_id": "b", "kind": "postprocess-recipe", "module_id": "analysis.comparison",
                            "label": "B", "schema_version": "2", "record_role": "analysis_instance",
                            "input_refs": [{ "kind": "instance_output", "instance_id": "a", "output_id": "s", "output_revision": "1" }],
                            "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                        }
                    ]
                }),
            ),
            (
                "folder_cycle",
                json!({
                    "schema_version": "2",
                    "expected_revision": 1,
                    "records": [
                        {
                            "record_id": "f1", "kind": "postprocess-recipe", "module_id": "analysis.workspace",
                            "label": "F1", "schema_version": "2", "record_role": "analysis_folder",
                            "folder_id": "f2", "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                        },
                        {
                            "record_id": "f2", "kind": "postprocess-recipe", "module_id": "analysis.workspace",
                            "label": "F2", "schema_version": "2", "record_role": "analysis_folder",
                            "folder_id": "f1", "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                        }
                    ]
                }),
            ),
            (
                "dangling_ref",
                json!({
                    "schema_version": "2",
                    "expected_revision": 1,
                    "records": [{
                        "record_id": "cmp-dangling", "kind": "postprocess-recipe", "module_id": "analysis.comparison",
                        "label": "Bad", "schema_version": "2", "record_role": "analysis_instance",
                        "input_refs": [{ "kind": "instance_output", "instance_id": "missing-inst", "output_id": "s", "output_revision": "1" }],
                        "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                    }]
                }),
            ),
            (
                "conflicting_v1_v2",
                json!({
                    "schema_version": "2",
                    "expected_revision": 1,
                    "records": [{
                        "record_id": "bad-mix", "kind": "postprocess-recipe", "module_id": "analysis.fft-spectrum",
                        "label": "Bad Mix", "schema_version": "2", "record_role": "analysis_instance",
                        "source_id": "src:run-a",
                        "input_refs": [{ "kind": "source_dataset", "run_id": "run-b", "source_id": "src:run-b", "dataset_id": "traj", "dataset_revision": "r2" }],
                        "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                    }]
                }),
            ),
            (
                "invalid_pin_empty",
                json!({
                    "schema_version": "2",
                    "expected_revision": 1,
                    "records": [{
                        "record_id": "bad-pin", "kind": "postprocess-recipe", "module_id": "analysis.fft-spectrum",
                        "label": "Bad Pin", "schema_version": "2", "record_role": "analysis_instance",
                        "analytical_refs": [{
                            "reference_id": "pin-1",
                            "binding_mode": "pin",
                            "pinned_snapshot": { "model_id": "fmr.kittel" }
                        }],
                        "payload": {}, "updated_at_iso": "2026-12-30T00:00:00Z"
                    }]
                }),
            ),
        ];

        for (label, bad_doc) in invalid_cases {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::PUT)
                        .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                        .header("content-type", "application/json")
                        .body(Body::from(bad_doc.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "expected 400 for {label}");
        }

        // 5. Over-8 MiB payload must fail cleanly (413 at HTTP layer or 400 in writer) with zero
        // partial write; existing v2 file stays intact.
        let oversized_blob = "x".repeat(MAX_SIDECAR_BYTES + 1024);
        let oversized_doc = json!({
            "schema_version": "2",
            "expected_revision": 1,
            "records": [{
                "record_id": "big-draft",
                "kind": "postprocess-recipe",
                "module_id": "analysis.analytical-study",
                "label": "Oversized",
                "schema_version": "2",
                "record_role": "analysis_instance",
                "payload": { "blob": oversized_blob },
                "updated_at_iso": "2026-12-30T00:00:00Z"
            }]
        });
        let oversized_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                    .header("content-type", "application/json")
                    .body(Body::from(oversized_doc.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(oversized_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        // Also verify write_sidecar_document itself rejects > 8 MiB serialized output with 400.
        let oversized_parsed: AnalysisSidecarDocument =
            serde_json::from_value(oversized_doc).unwrap();
        let writer_err = write_sidecar_document(&folder, oversized_parsed)
            .expect_err("writer must reject >8 MiB sidecar");
        assert_eq!(writer_err.status, StatusCode::BAD_REQUEST);
        // Verify no leftover temp files and on-disk document is completely intact.
        let tmp_leftovers: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(tmp_leftovers.is_empty(), "no temp files should remain after failed write");
        let after_failed: AnalysisSidecarDocument =
            serde_json::from_slice(&fs::read(folder.join(SIDECAR_FILENAME)).unwrap()).unwrap();
        assert_eq!(after_failed, saved_v2);

        // 6. Locked data_root outside policy must return 403 Forbidden.
        let allowed_root = tmp.path().join("allowed-only");
        fs::create_dir_all(&allowed_root).unwrap();
        let mut locked_state = (*base).clone();
        locked_state.data_root_policy = Arc::new(DataRootPolicy::locked_for_test(&allowed_root));
        let locked_app = build_v2_router().with_state(Arc::new(locked_state));
        let forbidden_resp = locked_app
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/v2/analysis/persistence/sidecar?folder_path={encoded}"))
                    .header("content-type", "application/json")
                    .body(Body::from(v2_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
    }

}
