//! Out-of-core Time-Domain Zarr/HDF5 Trajectory Postprocessing engine.
//!
//! Provides metadata-first (< 50 ms) inspection of `.zarr` (v2 & v3),
//! `.zarr.zip`, and `.h5`/`.hdf5` trajectories, chunked streaming reads,
//! interactive preprocessing, 5 spectral/dispersion/STFT/topological
//! transforms backed by `rustfft`, deterministic caching, and reproducible
//! Python (`zarr`/`h5py`) script generation.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::f64::consts::PI;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Instant, UNIX_EPOCH};

use axum::{extract::State, http::StatusCode, response::{IntoResponse, Response}, Json};
use flate2::read::{GzDecoder, ZlibDecoder};
use rayon::prelude::*;
use rustfft::{num_complex::Complex, FftPlanner};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

#[path = "trajectory_target_scope.rs"]
mod target_scope;
#[path = "trajectory_mode_projection.rs"]
mod mode_projection;

use crate::error::ApiError;
use crate::router_v2::handlers::analysis::results::dir_has_saved_result_artifacts;
use crate::router_v2::handlers::analysis::sessionless_data::{
    canonicalize_host_entry_with_policy, canonicalize_host_path_with_policy,
};
use crate::router_v2::handlers::data::fields::{
    load_run_scoped_fem_mesh, magnetic_node_index_set, serialize_analysis_field_vector_binary_for_run_mesh,
    RunScopedFemMesh,
};
use crate::router_v2::handlers::fs::active_session_dir_for_state;
use crate::router_v2::handlers::analysis::trajectory_postprocessing_native::{
    baseline_to_ffi, component_channel_names, component_mask_to_ffi, detrend_to_ffi,
    cached_postprocess_device_info, device_policy_label, execute_als_baseline,
    execute_fem_dispersion, query_postprocess_device_info,
    try_native_dispersion, try_native_temporal_fft, window_to_ffi, NativeDispersionParams,
    NativeTemporalFftParams,
};
use crate::schemas::trajectory_postprocessing::{
    AlsBaselineRequest, AlsBaselineResponse, AnalysisTargetKind, AnalysisTargetScope,
    DetectedSweepParameter, FemDispersionRequest, FemDispersionResponse, FolderScanMember,
    FolderScanMemberKind, PhysicalRoiBoxM, PostprocessComputeTelemetry, PostprocessDeviceInfo,
    ResolvedTargetScopeSummary, SimulationExecutionProvenance, TargetCoordinateFrame,
    TargetDiscretizationKind, TargetWeightRule, TrajectoryArrayInfo, TrajectoryBaseline,
    TrajectoryComponent, TrajectoryComputeDevice, TrajectoryCoreTrajectory, TrajectoryDetrend,
    TrajectoryFftMethod, TrajectoryFileSummary, TrajectoryFolderScanRequest,
    TrajectoryFolderScanResponse, TrajectoryFoldAgg, TrajectoryFormat, TrajectoryFrameRequest,
    TrajectoryFrameResponse, TrajectoryHeatmap2D, TrajectoryInspectRequest,
    TrajectoryInspectResponse, TrajectoryListResponse, TrajectoryModeSlice2D,
    TrajectoryModeVolume3D, TrajectoryOperation, TrajectoryOrthAvgMode, TrajectoryPipelineSpec,
    TrajectoryPostprocessResult, TrajectorySpectralPeak, TrajectorySurface3D,
    TrajectoryTargetCatalog, TrajectoryWindow,
};
use crate::types::AppState;

const MAX_SCAN_DEPTH: usize = 6;
const MAX_SCAN_ENTRIES: usize = 4096;
const MAX_PREVIEW_FRAMES: usize = 64;
const SMALL_TRAJECTORY_ELEMENTS: usize = 512_000;
const DEFAULT_MAX_FRAME_CELLS: usize = 262_144;
const MAX_CACHE_ENTRIES: usize = 32;
const MAX_CHUNK_CACHE_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_DT_S: f64 = 1.0e-12;
const DEFAULT_CELL_SIZE_M: [f64; 3] = [5.0e-9, 5.0e-9, 5.0e-9];
const KAISER_BETA: f64 = 6.0;

struct ResultCacheState {
    entries: HashMap<String, TrajectoryPostprocessResult>,
    order: VecDeque<String>,
}

impl ResultCacheState {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, key: &str) -> Option<TrajectoryPostprocessResult> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: String, value: TrajectoryPostprocessResult) {
        if !self.entries.contains_key(&key) {
            if self.order.len() >= MAX_CACHE_ENTRIES {
                if let Some(evict) = self.order.pop_front() {
                    self.entries.remove(&evict);
                }
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(key, value);
    }
}

static RESULT_CACHE: OnceLock<RwLock<ResultCacheState>> = OnceLock::new();

fn result_cache() -> &'static RwLock<ResultCacheState> {
    RESULT_CACHE.get_or_init(|| RwLock::new(ResultCacheState::new()))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/postprocessing/trajectories/list",
    responses((status = 200, description = "Available trajectory files", body = TrajectoryListResponse)),
    tag = "analysis"
)]
pub async fn list_postprocessing_trajectories(
    State(state): State<Arc<AppState>>,
) -> Result<Json<TrajectoryListResponse>, ApiError> {
    let roots = collect_scan_roots(&state).await;
    let response = tokio::task::spawn_blocking(move || scan_trajectory_roots(&roots))
        .await
        .map_err(|error| ApiError::internal(format!("trajectory scan task failed: {error}")))?;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/analysis/postprocessing/trajectories/inspect",
    request_body = TrajectoryInspectRequest,
    responses(
        (status = 200, description = "Metadata-first trajectory inspection", body = TrajectoryInspectResponse),
        (status = 400, description = "Invalid trajectory path or format"),
        (status = 404, description = "Trajectory not found"),
        (status = 501, description = "HDF5 support disabled at build time")
    ),
    tag = "analysis"
)]
pub async fn inspect_postprocessing_trajectory(
    State(state): State<Arc<AppState>>,
    Json(request): Json<TrajectoryInspectRequest>,
) -> Result<Json<TrajectoryInspectResponse>, ApiError> {
    let resolved = resolve_trajectory_path(&state, &request.path).await?;
    let array_name = request.array_name.clone();
    let response =
        tokio::task::spawn_blocking(move || inspect_trajectory_on_disk(&resolved, array_name.as_deref()))
            .await
            .map_err(|error| ApiError::internal(format!("trajectory inspect task failed: {error}")))??;
    Ok(Json(response))
}

fn resolve_owning_persistence_artifact_dir(
    resolved_trajectory: &Path,
    session_artifact_dir: Option<&Path>,
) -> Option<PathBuf> {
    let dir = session_artifact_dir?;
    let canon_traj = fs::canonicalize(resolved_trajectory).unwrap_or_else(|_| resolved_trajectory.to_path_buf());
    let canon_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if canon_traj.starts_with(&canon_dir) {
        return Some(dir.to_path_buf());
    }
    // Also accept trajectories stored inside the same run root as the active session's analysis dir
    // (e.g. `<run_dir>/trajectories/*.zarr` alongside `<run_dir>/analysis`).
    if let Some(run_root) = canon_dir.parent() {
        let is_analysis_subdir = canon_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "analysis");
        if is_analysis_subdir && canon_traj.starts_with(run_root) {
            return Some(dir.to_path_buf());
        }
    }
    None
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/analysis/postprocessing/trajectories/run",
    request_body = TrajectoryPipelineSpec,
    responses(
        (status = 200, description = "Trajectory postprocessing result", body = TrajectoryPostprocessResult),
        (status = 400, description = "Invalid pipeline specification"),
        (status = 404, description = "Trajectory or array not found"),
        (status = 501, description = "HDF5 support disabled at build time")
    ),
    tag = "analysis"
)]
pub async fn run_postprocessing_trajectory(
    State(state): State<Arc<AppState>>,
    Json(mut spec): Json<TrajectoryPipelineSpec>,
) -> Result<Json<TrajectoryPostprocessResult>, ApiError> {
    let resolved = resolve_trajectory_path(&state, &spec.path).await?;
    if let Some(ref_raw) = spec
        .reference_m0_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let raw_p = PathBuf::from(ref_raw);
        let validated_ref = if raw_p.is_absolute() {
            resolve_trajectory_path(&state, ref_raw).await?
        } else {
            let next_to_traj = resolved.parent().map(|parent| parent.join(&raw_p));
            if let Some(candidate) = next_to_traj.filter(|path| path.exists()) {
                resolve_trajectory_path(&state, &candidate.to_string_lossy()).await?
            } else {
                resolve_trajectory_path(&state, ref_raw).await?
            }
        };
        spec.reference_m0_path = Some(validated_ref.to_string_lossy().into_owned());
    }
    let session_artifact_dir = current_session_artifact_dir(&state).await;
    let artifact_dir =
        resolve_owning_persistence_artifact_dir(&resolved, session_artifact_dir.as_deref());
    if spec.persist_to_results && artifact_dir.is_none() {
        return Err(ApiError::conflict(
            "cannot persist trajectory postprocessing result into the active session because the source trajectory does not belong to the active run",
        ));
    }
    let result = tokio::task::spawn_blocking(move || {
        run_trajectory_pipeline_on_disk(&resolved, &spec, artifact_dir.as_deref())
    })
    .await
    .map_err(|error| ApiError::internal(format!("trajectory pipeline task failed: {error}")))??;
    Ok(Json(result))
}

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/trajectories/fem-mode",
    request_body = TrajectoryPipelineSpec,
    responses(
        (status = 200, description = "One focused FEM mode. Little-endian u32 FMMT length, FMMT v2 or FMMT v3 topology, then FMVP v5 with six interleaved Re/Im components per magnetic node.", content_type = "application/octet-stream"),
        (status = 400, description = "A FEM magnetization trajectory and one focus frequency are required"),
        (status = 409, description = "FEM geometry or canonical node ordering could not be established")
    ),
    tag = "analysis"
)]
pub async fn get_postprocessing_trajectory_fem_mode(
    State(state): State<Arc<AppState>>,
    Json(mut spec): Json<TrajectoryPipelineSpec>,
) -> Result<Response, ApiError> {
    let path = resolve_trajectory_path(&state, &spec.path).await?;
    if spec.operation != TrajectoryOperation::TemporalFft
        || !spec.focus_frequency_hz.is_some_and(|f| f.is_finite() && f > 0.0)
        || !spec.focus_frequencies_hz.is_empty()
    {
        return Err(ApiError::bad_request("FEM mode requires a single positive temporal FFT focus frequency"));
    }
    if let Some(raw) = spec.reference_m0_path.as_deref().filter(|value| !value.trim().is_empty()) {
        let candidate = Path::new(raw);
        let reference = if candidate.is_absolute() {
            candidate.to_owned()
        } else {
            path.parent().unwrap_or(&path).join(candidate)
        };
        let resolved = resolve_trajectory_path(&state, &reference.to_string_lossy()).await?;
        spec.reference_m0_path = Some(resolved.to_string_lossy().into_owned());
    }
    let mut live_meshes = Vec::new();
    if let Some(snapshot) = state.current_live_state.read().await.as_ref() {
        if let Some(mesh) = snapshot.fem_mesh.as_ref() {
            live_meshes.push((mesh.clone(), snapshot.mesh_revision.max(1)));
        }
    }
    for (_, ctx) in state.all_live_sessions() {
        if let Some(snapshot) = ctx.current_live_state.read().await.as_ref() {
            if let Some(mesh) = snapshot.fem_mesh.as_ref() {
                live_meshes.push((mesh.clone(), snapshot.mesh_revision.max(1)));
            }
        }
    }
    let submit_store_root = state.submit_store_root.clone();
    let body = tokio::task::spawn_blocking(move || {
        let linked_attempt = linked_trajectory_attempt(&path, submit_store_root.as_deref());
        let mut input = read_fem_mode_support(&path, spec.array_name.as_deref(), linked_attempt.as_deref())?;
        if input.mesh.is_none() {
            if let Some(expected) = input.topology_fingerprint.as_deref() {
                input.mesh = live_meshes.into_iter().find_map(|(mesh, revision)| {
                    let fingerprint = mesh.topology_fingerprint().to_owned();
                    fem_mesh_matches_fingerprint(&mesh, &fingerprint, expected).then(|| RunScopedFemMesh {
                        payload: (*mesh).clone(),
                        mesh_revision: revision,
                        topology_fingerprint: fingerprint,
                    })
                });
            }
        }
        let mesh = input.mesh.ok_or_else(|| ApiError::conflict(
            "The trajectory has no available FEM mesh with matching canonical node ordering.",
        ))?;
        spec.component = TrajectoryComponent::All;
        spec.extract_mode_3d = true;
        spec.persist_to_results = false;
        spec.array_name = Some(input.array_name);
        let (result, active_fem_nodes) =
            run_trajectory_pipeline_core(&path, &spec, None, true, Some(&mesh))?;
        let mode = result.mode_volumes_3d.as_ref().and_then(|modes| modes.first())
            .ok_or_else(|| ApiError::conflict("FEM mode extraction returned no nodal values"))?;
        let active_override = spec
            .target_scope
            .as_ref()
            .and(active_fem_nodes.as_deref());
        encode_fem_mode_for_nodes(&mesh, input.magnetic_mask.as_deref(), active_override, mode)
    }).await.map_err(|error| ApiError::internal(format!("FEM trajectory mode task failed: {error}")))??;

    Ok(([("content-type", "application/octet-stream"), ("cache-control", "no-store")], body).into_response())
}

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/trajectories/scan-folder",
    request_body = TrajectoryFolderScanRequest,
    responses(
        (status = 200, description = "Metadata-first folder scan of trajectories, run dirs, and detected sweep parameter", body = TrajectoryFolderScanResponse),
        (status = 400, description = "Invalid folder path, relative '..' traversal, broken symlink, or non-directory"),
        (status = 403, description = "Folder is unreadable"),
    ),
    tag = "analysis"
)]
pub async fn scan_postprocessing_folder(
    State(state): State<Arc<AppState>>,
    Json(request): Json<TrajectoryFolderScanRequest>,
) -> Result<Json<TrajectoryFolderScanResponse>, ApiError> {
    let session_dir = active_session_dir_for_state(&state, None).await;
    let root = canonicalize_host_path_with_policy(
        &request.folder_path,
        true,
        &state.data_root_policy,
        session_dir.as_deref(),
        state.submit_store_root.as_deref(),
    )?;
    let recursive = request.recursive.unwrap_or(true);
    let glob = request
        .glob
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(str::to_string);
    let response = tokio::task::spawn_blocking(move || {
        scan_folder_metadata_first(&root, recursive, glob.as_deref())
    })
    .await
    .map_err(|error| ApiError::internal(format!("folder scan task failed: {error}")))?;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/trajectories/frame",
    request_body = TrajectoryFrameRequest,
    responses(
        (status = 200, description = "Single time-frame spatial magnetization snapshot from .zarr/.h5 trajectory", body = TrajectoryFrameResponse),
        (status = 400, description = "Invalid trajectory path, format, or out-of-bounds frame index"),
        (status = 404, description = "Trajectory or array not found"),
        (status = 501, description = "HDF5 support disabled at build time")
    ),
    tag = "analysis"
)]
pub async fn get_postprocessing_trajectory_frame(
    State(state): State<Arc<AppState>>,
    Json(request): Json<TrajectoryFrameRequest>,
) -> Result<Json<TrajectoryFrameResponse>, ApiError> {
    let resolved = resolve_trajectory_path(&state, &request.path).await?;
    let array_name = request.array_name.clone();
    let frame_index = request.frame_index;
    let max_cells = request.max_cells;
    let response = tokio::task::spawn_blocking(move || {
        read_trajectory_frame_on_disk(&resolved, array_name.as_deref(), frame_index, max_cells)
    })
    .await
    .map_err(|error| ApiError::internal(format!("trajectory frame task failed: {error}")))??;
    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/postprocessing/device-info",
    responses(
        (status = 200, description = "Postprocessing GPU/CPU hardware capabilities and free VRAM", body = PostprocessDeviceInfo)
    ),
    tag = "analysis"
)]
pub async fn get_postprocessing_device_info() -> Result<Json<PostprocessDeviceInfo>, ApiError> {
    let info = tokio::task::spawn_blocking(query_postprocess_device_info)
        .await
        .map_err(|error| ApiError::internal(format!("device info task failed: {error}")))?;
    Ok(Json(info))
}

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/fem-dispersion",
    request_body = FemDispersionRequest,
    responses(
        (status = 200, description = "FEM unstructured-mesh spin-wave dispersion S(f, k)", body = FemDispersionResponse),
        (status = 400, description = "Invalid FEM dispersion inputs")
    ),
    tag = "analysis"
)]
pub async fn run_postprocessing_fem_dispersion(
    Json(request): Json<FemDispersionRequest>,
) -> Result<Json<FemDispersionResponse>, ApiError> {
    let response = tokio::task::spawn_blocking(move || execute_fem_dispersion(&request))
        .await
        .map_err(|error| ApiError::internal(format!("fem dispersion task failed: {error}")))??;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/als-baseline",
    request_body = AlsBaselineRequest,
    responses(
        (status = 200, description = "1D/2D Asymmetric Least Squares baseline removal", body = AlsBaselineResponse),
        (status = 400, description = "Invalid ALS baseline inputs")
    ),
    tag = "analysis"
)]
pub async fn run_postprocessing_als_baseline(
    Json(request): Json<AlsBaselineRequest>,
) -> Result<Json<AlsBaselineResponse>, ApiError> {
    let response = tokio::task::spawn_blocking(move || execute_als_baseline(&request))
        .await
        .map_err(|error| ApiError::internal(format!("als baseline task failed: {error}")))??;
    Ok(Json(response))
}

const FOLDER_SCAN_MAX_DEPTH: usize = 4;
const FOLDER_SCAN_MAX_ENTRIES: usize = 2048;

fn glob_matches(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn scan_folder_metadata_first(
    root: &Path,
    recursive: bool,
    glob: Option<&str>,
) -> TrajectoryFolderScanResponse {
    let mut members = Vec::new();
    let mut warnings = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut visited = 0usize;

    walk_folder_scan(
        root,
        root,
        0,
        recursive,
        glob,
        &mut visited,
        &mut seen_paths,
        &mut members,
        &mut warnings,
    );

    members.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    let detected_sweep = detect_sweep_parameter_for_members(root, &mut members);

    // When a numeric sweep was detected for all members, sort monotonically by sweep value.
    if detected_sweep.is_some() && members.iter().all(|m| m.sweep_value.is_some()) {
        let mut indexed: Vec<(usize, FolderScanMember)> = members.into_iter().enumerate().collect();
        indexed.sort_by(|a, b| {
            a.1.sweep_value
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.1.sweep_value.unwrap_or(f64::INFINITY))
                .then_with(|| a.1.name.cmp(&b.1.name))
        });
        members = indexed.into_iter().map(|(_, m)| m).collect();
        if let Some(mut sweep) = detected_sweep {
            sweep.values = members.iter().filter_map(|m| m.sweep_value).collect();
            sweep.labels = members
                .iter()
                .map(|m| m.sweep_label.clone().unwrap_or_else(|| m.name.clone()))
                .collect();
            return TrajectoryFolderScanResponse {
                root_path: root.to_string_lossy().into_owned(),
                members,
                detected_sweep: Some(sweep),
                warnings,
            };
        }
    }

    TrajectoryFolderScanResponse {
        root_path: root.to_string_lossy().into_owned(),
        members,
        detected_sweep,
        warnings,
    }
}

fn detect_run_dir_discretization(dir: &Path) -> Option<String> {
    if dir.join("fem_mesh.json").is_file()
        || dir.join("mesh/fem_mesh.json").is_file()
        || dir.join("eigen/source_mesh.json").is_file()
    {
        return Some("fem".to_string());
    }
    for manifest_name in ["manifest.json", "run_manifest.json", "playback.json"] {
        let candidate = dir.join(manifest_name);
        if candidate.is_file() {
            if let Ok(bytes) = fs::read(&candidate) {
                if let Ok(doc) = serde_json::from_slice::<Value>(&bytes) {
                    if doc.get("fem_mesh").is_some_and(|v| !v.is_null()) {
                        return Some("fem".to_string());
                    }
                    if doc.get("grid_cells_xyz").is_some_and(|v| !v.is_null()) {
                        return Some("fdm".to_string());
                    }
                    if let Some(backend) = doc
                        .get("backend")
                        .or_else(|| doc.pointer("/execution/backend"))
                        .and_then(Value::as_str)
                    {
                        let lower = backend.to_ascii_lowercase();
                        if lower.contains("fem") {
                            return Some("fem".to_string());
                        }
                        if lower.contains("fdm") {
                            return Some("fdm".to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn walk_folder_scan(
    root: &Path,
    dir: &Path,
    depth: usize,
    recursive: bool,
    glob: Option<&str>,
    visited: &mut usize,
    seen_paths: &mut BTreeSet<PathBuf>,
    members: &mut Vec<FolderScanMember>,
    warnings: &mut Vec<String>,
) {
    if depth > FOLDER_SCAN_MAX_DEPTH || *visited >= FOLDER_SCAN_MAX_ENTRIES {
        return;
    }
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(error) => {
            warnings.push(format!("unreadable directory '{}': {error}", dir.display()));
            return;
        }
    };

    for entry in read_dir.flatten() {
        if *visited >= FOLDER_SCAN_MAX_ENTRIES {
            warnings.push(format!(
                "folder scan truncated at {FOLDER_SCAN_MAX_ENTRIES} entries"
            ));
            break;
        }
        *visited += 1;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
            continue;
        };
        if matches!(
            name,
            ".git" | "node_modules" | "target" | "dist" | ".venv" | "__pycache__"
        ) {
            continue;
        }
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(error) => {
                warnings.push(format!("skipped unreadable entry '{}': {error}", path.display()));
                continue;
            }
        };
        let lower = name.to_ascii_lowercase();
        let rel_str = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let matches_glob = glob.is_none_or(|pat| glob_matches(pat, name) || glob_matches(pat, &rel_str));

        if meta.is_dir() {
            if lower.ends_with(".zarr") {
                if let Ok(format) = detect_zarr_dir_format(&path) {
                    if matches_glob {
                        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                        if seen_paths.insert(canonical.clone()) {
                            members.push(FolderScanMember {
                                path: canonical.to_string_lossy().into_owned(),
                                name: name.to_string(),
                                kind: FolderScanMemberKind::Trajectory,
                                format: Some(format),
                                size_bytes: estimate_zarr_dir_size_fast(&canonical),
                                modified_unix_ms: modified_unix_ms(&meta),
                                sweep_value: None,
                                sweep_label: None,
                                discretization: Some("fdm".to_string()),
                            });
                        }
                    }
                } else {
                    warnings.push(format!(
                        "directory '{}' ends with .zarr but has no Zarr v2/v3 metadata",
                        path.display()
                    ));
                }
                continue;
            }

            let is_run_dir = dir_has_saved_result_artifacts(&path)
                || (path.join("artifacts").is_dir()
                    && dir_has_saved_result_artifacts(&path.join("artifacts")))
                || path.join("playback.json").is_file();
            if is_run_dir && matches_glob {
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                if seen_paths.insert(canonical.clone()) {
                    members.push(FolderScanMember {
                        path: canonical.to_string_lossy().into_owned(),
                        name: name.to_string(),
                        kind: FolderScanMemberKind::RunDir,
                        format: None,
                        size_bytes: 0,
                        modified_unix_ms: modified_unix_ms(&meta),
                        sweep_value: None,
                        sweep_label: None,
                        discretization: detect_run_dir_discretization(&canonical),
                    });
                }
            }

            if recursive && depth < FOLDER_SCAN_MAX_DEPTH {
                walk_folder_scan(
                    root,
                    &path,
                    depth + 1,
                    recursive,
                    glob,
                    visited,
                    seen_paths,
                    members,
                    warnings,
                );
            }
        } else if meta.is_file() {
            let format = if lower.ends_with(".zarr.zip") {
                Some(TrajectoryFormat::ZarrZip)
            } else if lower.ends_with(".h5") || lower.ends_with(".hdf5") {
                Some(TrajectoryFormat::Hdf5)
            } else {
                None
            };
            if let Some(format) = format {
                if matches_glob {
                    let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                    if seen_paths.insert(canonical.clone()) {
                        members.push(FolderScanMember {
                            path: canonical.to_string_lossy().into_owned(),
                            name: name.to_string(),
                            kind: FolderScanMemberKind::Trajectory,
                            format: Some(format),
                            size_bytes: meta.len(),
                            modified_unix_ms: modified_unix_ms(&meta),
                            sweep_value: None,
                            sweep_label: None,
                            discretization: None,
                        });
                    }
                }
            }
        }
    }
}

fn read_member_zarr_attrs(member: &FolderScanMember) -> Option<Map<String, Value>> {
    let path = Path::new(&member.path);
    match member.format? {
        TrajectoryFormat::ZarrV2 => {
            let bytes = fs::read(path.join(".zattrs")).ok()?;
            serde_json::from_slice::<Value>(&bytes).ok()?.as_object().cloned()
        }
        TrajectoryFormat::ZarrV3 => {
            let bytes = fs::read(path.join("zarr.json")).ok()?;
            serde_json::from_slice::<Value>(&bytes)
                .ok()?
                .get("attributes")?
                .as_object()
                .cloned()
        }
        TrajectoryFormat::ZarrZip => {
            let mut src = ZarrSource::open_zip(path).ok()?;
            if let Ok(Some(Value::Object(map))) = src.read_json_optional(".zattrs") {
                return Some(map);
            }
            if let Ok(Some(doc)) = src.read_json_optional("zarr.json") {
                return doc.get("attributes").and_then(Value::as_object).cloned();
            }
            None
        }
        TrajectoryFormat::Hdf5 => None,
    }
}

#[cfg(feature = "stage-autosave-hdf5")]
fn read_member_hdf5_numeric_attrs(path: &Path) -> Option<Map<String, Value>> {
    let file = hdf5::File::open(path).ok()?;
    let mut map = Map::new();
    for attr_name in file.attr_names().ok()? {
        if let Ok(attr) = file.attr(&attr_name) {
            if let Ok(val) = attr.read_scalar::<f64>() {
                if val.is_finite() {
                    map.insert(attr_name, Value::from(val));
                }
            } else if let Ok(val) = attr.read_scalar::<hdf5::types::VarLenUnicode>() {
                map.insert(attr_name, Value::from(val.as_str()));
            }
        }
    }
    (!map.is_empty()).then_some(map)
}

#[cfg(not(feature = "stage-autosave-hdf5"))]
fn read_member_hdf5_numeric_attrs(_path: &Path) -> Option<Map<String, Value>> {
    None
}

fn read_member_manifest_attrs(member: &FolderScanMember) -> Option<Map<String, Value>> {
    let base = Path::new(&member.path);
    let search_dir = if base.is_dir() { base } else { base.parent()? };
    for name in ["manifest.json", "run_manifest.json"] {
        let candidate = search_dir.join(name);
        if candidate.is_file() {
            if let Ok(bytes) = fs::read(&candidate) {
                if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
                    return Some(map);
                }
            }
        }
    }
    None
}

fn infer_unit_from_attr_key(key: &str) -> (String, String) {
    const SUFFIXES: &[(&str, &str)] = &[
        ("_mT", "mT"),
        ("_mt", "mT"),
        ("_T", "T"),
        ("_Oe", "Oe"),
        ("_GHz", "GHz"),
        ("_ghz", "GHz"),
        ("_MHz", "MHz"),
        ("_Hz", "Hz"),
        ("_deg", "deg"),
        ("_rad", "rad"),
        ("_nm", "nm"),
        ("_um", "um"),
        ("_K", "K"),
        ("_ns", "ns"),
        ("_ps", "ps"),
        ("_A_per_m2", "A/m^2"),
        ("_A_per_m", "A/m"),
    ];
    for (suffix, unit) in SUFFIXES {
        if let Some(stem) = key.strip_suffix(suffix) {
            return (stem.to_string(), (*unit).to_string());
        }
    }
    (key.to_string(), String::new())
}

fn detect_sweep_from_attr_maps(
    maps: &[Option<Map<String, Value>>],
    source: &str,
) -> Option<DetectedSweepParameter> {
    if maps.len() < 2 {
        return None;
    }

    // 1. Check explicit `sweep_param_name` + `sweep_param_value`.
    let explicit_keys = ["sweep_param_name", "sweep_parameter", "parameter_name",
        "sweep_param_value", "parameter_value", "sweep_param_unit", "parameter_unit"];
    if maps.iter().flatten().any(|map| explicit_keys.iter().any(|key| map.contains_key(*key))) {
        let mut identity = None;
        let mut values = Vec::with_capacity(maps.len());
        for member in maps {
            let map = member.as_ref()?;
            let name = map.get("sweep_param_name").or_else(|| map.get("sweep_parameter"))
                .or_else(|| map.get("parameter_name"))?.as_str()?.trim();
            let unit = match map.get("sweep_param_unit").or_else(|| map.get("parameter_unit")) {
                Some(unit) => unit.as_str()?.trim(),
                None => "",
            };
            let value = map.get("sweep_param_value").or_else(|| map.get("parameter_value"))?.as_f64()?;
            if name.is_empty() || !value.is_finite() || identity.is_some_and(|id| id != (name, unit)) {
                return None;
            }
            identity = Some((name, unit));
            values.push(value);
        }
        let (name, unit) = identity?;
        let labels = values.iter().map(|value| format!("{value} {unit}").trim_end().to_owned()).collect();
        return Some(DetectedSweepParameter {
            name: name.into(),
            unit: unit.into(),
            source: source.to_string(),
            values,
            labels,
        });
    }

    // 2. Check known varying numeric physics keys present across all members.
    const CANDIDATE_KEYS: &[&str] = &[
        "B_ext_mT",
        "H_mT",
        "H0_mT",
        "field_mT",
        "H_ext_mT",
        "B_ext_T",
        "H_T",
        "H0_T",
        "field_T",
        "f_GHz",
        "freq_GHz",
        "theta_deg",
        "phi_deg",
        "angle_deg",
        "T_K",
        "temperature_K",
        "J_A_per_m2",
        "d_nm",
        "D_mJ_m2",
    ];
    for key in CANDIDATE_KEYS {
        let mut vals = Vec::with_capacity(maps.len());
        let mut ok = true;
        for maybe_map in maps {
            let v = maybe_map
                .as_ref()
                .and_then(|m| {
                    m.get(*key)
                        .or_else(|| m.get("parameters").and_then(|p| p.get(*key)))
                })
                .and_then(Value::as_f64);
            match v {
                Some(v) if v.is_finite() => vals.push(v),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && vals.len() == maps.len() {
            let first = vals[0];
            if vals.iter().any(|v| (*v - first).abs() > 1e-12) {
                let (name, unit) = infer_unit_from_attr_key(key);
                let labels = vals
                    .iter()
                    .map(|v| {
                        if unit.is_empty() {
                            format!("{v}")
                        } else {
                            format!("{v} {unit}")
                        }
                    })
                    .collect();
                return Some(DetectedSweepParameter {
                    name,
                    unit,
                    source: source.to_string(),
                    values: vals,
                    labels,
                });
            }
        }
    }

    None
}

fn strip_trajectory_extension(name: &str) -> &str {
    for suffix in [".zarr.zip", ".zarr", ".hdf5", ".h5"] {
        if name.len() > suffix.len()
            && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            return &name[..name.len() - suffix.len()];
        }
    }
    name
}

/// Parse a token like `010mT`, `-50.5mT`, `12.5GHz`, `45deg`, `H010mT` into `(prefix, value, unit)`.
fn parse_numeric_unit_token(token: &str) -> Option<(String, f64, String)> {
    let bytes = token.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    // Find where numeric portion starts (optional leading alphabetic prefix like `H` in `H010mT`).
    let mut num_start = 0usize;
    while num_start < bytes.len() && bytes[num_start].is_ascii_alphabetic() {
        num_start += 1;
    }
    if num_start >= bytes.len() {
        return None;
    }
    let prefix = &token[..num_start];
    let rest = &token[num_start..];
    let rbytes = rest.as_bytes();
    let mut idx = 0usize;
    if rbytes[idx] == b'+' || rbytes[idx] == b'-' {
        idx += 1;
    }
    let digits_start = idx;
    let mut saw_dot = false;
    while idx < rbytes.len() {
        if rbytes[idx].is_ascii_digit() {
            idx += 1;
        } else if rbytes[idx] == b'.' && !saw_dot {
            saw_dot = true;
            idx += 1;
        } else {
            break;
        }
    }
    if idx == digits_start || (saw_dot && idx == digits_start + 1) {
        return None;
    }
    let num_str = &rest[..idx];
    let value = num_str.parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    let unit = rest[idx..].trim().to_string();
    if !unit.is_empty() && !unit.chars().all(|c| c.is_ascii_alphanumeric() || c == '%') {
        return None;
    }
    Some((prefix.to_string(), value, unit))
}

fn detect_sweep_from_filenames(members: &[FolderScanMember]) -> Option<DetectedSweepParameter> {
    if members.len() < 2 {
        return None;
    }
    let tokenized: Vec<Vec<&str>> = members
        .iter()
        .map(|m| {
            let stem = strip_trajectory_extension(&m.name);
            stem.split(['_', '='])
                .filter(|seg| !seg.is_empty())
                .collect()
        })
        .collect();

    let min_parts = tokenized.iter().map(Vec::len).min().unwrap_or(0);
    if min_parts == 0 {
        return None;
    }

    for pos in 0..min_parts {
        let mut parsed = Vec::with_capacity(members.len());
        let mut ok = true;
        for parts in &tokenized {
            match parse_numeric_unit_token(parts[pos]) {
                Some(entry) => parsed.push(entry),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        let first_val = parsed[0].1;
        if !parsed.iter().any(|(_, v, _)| (*v - first_val).abs() > 1e-12) {
            continue;
        }
        // Check consistent unit across members.
        let unit = parsed[0].2.clone();
        if !parsed.iter().all(|(_, _, u)| *u == unit) {
            continue;
        }
        // Determine parameter name from inline prefix or preceding token.
        let inline_prefix = parsed[0].0.clone();
        let name = if !inline_prefix.is_empty()
            && parsed.iter().all(|(p, _, _)| *p == inline_prefix)
        {
            inline_prefix
        } else if pos > 0 {
            let prev = tokenized[0][pos - 1];
            if tokenized.iter().all(|parts| parts[pos - 1] == prev) {
                prev.to_string()
            } else {
                "param".to_string()
            }
        } else {
            "param".to_string()
        };
        let values: Vec<f64> = parsed.iter().map(|(_, v, _)| *v).collect();
        let labels = values
            .iter()
            .map(|v| {
                if unit.is_empty() {
                    format!("{v}")
                } else {
                    format!("{v} {unit}")
                }
            })
            .collect();
        return Some(DetectedSweepParameter {
            name,
            unit,
            source: "filename".to_string(),
            values,
            labels,
        });
    }

    None
}

fn detect_sweep_parameter_for_members(
    root: &Path,
    members: &mut [FolderScanMember],
) -> Option<DetectedSweepParameter> {
    if members.len() < 2 {
        return None;
    }

    // 1. Zarr `.zattrs` / `zarr.json` attributes.
    let zarr_maps: Vec<Option<Map<String, Value>>> =
        members.iter().map(read_member_zarr_attrs).collect();
    let detected = detect_sweep_from_attr_maps(&zarr_maps, "zattrs")
        // 2. HDF5 root attributes (when enabled).
        .or_else(|| {
            let h5_maps: Vec<Option<Map<String, Value>>> = members
                .iter()
                .map(|m| {
                    if m.format == Some(TrajectoryFormat::Hdf5) {
                        read_member_hdf5_numeric_attrs(Path::new(&m.path))
                    } else {
                        None
                    }
                })
                .collect();
            detect_sweep_from_attr_maps(&h5_maps, "hdf5_attrs")
        })
        // 3. Per-member `manifest.json` / `run_manifest.json` or root `sweep_manifest.json`.
        .or_else(|| {
            let manifest_maps: Vec<Option<Map<String, Value>>> =
                members.iter().map(read_member_manifest_attrs).collect();
            detect_sweep_from_attr_maps(&manifest_maps, "manifest")
        })
        .or_else(|| {
            let root_manifest = root.join("sweep_manifest.json");
            let bytes = fs::read(root_manifest).ok()?;
            let doc = serde_json::from_slice::<Value>(&bytes).ok()?;
            let name = doc.get("name").or_else(|| doc.get("parameter"))?.as_str()?.to_string();
            let unit = doc
                .get("unit")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let values: Vec<f64> = doc.get("values")?.as_array()?.iter()
                .map(Value::as_f64).collect::<Option<_>>()?;
            if !name.trim().is_empty() && values.len() == members.len() && values.iter().all(|v| v.is_finite()) {
                let labels = values
                    .iter()
                    .map(|v| {
                        if unit.is_empty() {
                            format!("{v}")
                        } else {
                            format!("{v} {unit}")
                        }
                    })
                    .collect();
                Some(DetectedSweepParameter {
                    name,
                    unit,
                    source: "manifest".to_string(),
                    values,
                    labels,
                })
            } else {
                None
            }
        })
        // 4. Filename pattern (e.g. `H_010mT.zarr`, `H_020mT.zarr`).
        .or_else(|| detect_sweep_from_filenames(members));

    if let Some(ref sweep) = detected {
        for (idx, member) in members.iter_mut().enumerate() {
            member.sweep_value = sweep.values.get(idx).copied();
            member.sweep_label = sweep.labels.get(idx).cloned();
        }
    }
    detected
}

async fn current_session_artifact_dir(state: &Arc<AppState>) -> Option<PathBuf> {
    let guard = state.current_live_state.read().await;
    guard
        .as_ref()
        .and_then(crate::session::current_artifact_dir)
}

async fn collect_scan_roots(state: &Arc<AppState>) -> Vec<(String, PathBuf)> {
    let policy = &state.data_root_policy;
    let session_dir = active_session_dir_for_state(state, None).await;
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut push_root = |label: &str, path: PathBuf| {
        if !path.is_dir() {
            return;
        }
        let canonical = path.canonicalize().unwrap_or(path);
        if policy.is_locked()
            && !policy.is_path_within_policy(&canonical, session_dir.as_deref())
            && !state.submit_store_root.as_ref().is_some_and(|sr| {
                let cs = sr.canonicalize().unwrap_or_else(|_| sr.clone());
                canonical.starts_with(&cs)
            })
        {
            return;
        }
        if seen.insert(canonical.clone()) {
            roots.push((label.to_string(), canonical));
        }
    };

    if let Some(sdir) = session_dir.clone() {
        push_root("current_session", sdir);
    }

    if let Some(artifact_dir) = current_session_artifact_dir(state).await {
        push_root("current_session", artifact_dir.clone());
        if let Some(parent) = artifact_dir.parent() {
            if is_structured_project_dir(parent) {
                push_root("project_output", parent.to_path_buf());
            }
        }
    }

    push_root("data_root", policy.primary_data_root().to_path_buf());
    push_root("project_output", policy.default_output_parent());
    for extra in policy.extra_data_roots() {
        push_root("extra_data_root", extra.clone());
    }

    let workspace_root = state.current_workspace_root.clone();
    if workspace_root.is_dir() && !is_temp_dir_root(&workspace_root) {
        push_root("workspace", workspace_root.clone());
        for sub in ["output", "outputs", "runs", "results", "trajectories"] {
            let candidate = workspace_root.join(sub);
            if candidate.is_dir() {
                push_root("project_output", candidate);
            }
        }
    }

    if let Some(store_root) = state.submit_store_root.as_ref() {
        if store_root.is_dir() {
            push_root("saved_run", store_root.clone());
        }
    }

    if let Some(project_storage) = std::env::var_os("FULLMAG_PROJECT_STORAGE_ROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        for (label, candidate) in [
            ("project_output", project_storage.join("runs").join("projects")),
            ("project_output", project_storage.join("projects")),
            ("project_output", project_storage.join("runs")),
        ] {
            if candidate.is_dir() {
                push_root(label, candidate);
            }
        }
    }

    if let Some(runs_root) = std::env::var_os("FULLMAG_RUNS_ROOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        if runs_root.is_dir() {
            push_root("project_output", runs_root);
        }
    }

    roots
}

fn is_temp_dir_root(path: &Path) -> bool {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let temp = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir());
    canonical == temp
}

fn is_structured_project_dir(path: &Path) -> bool {
    if is_temp_dir_root(path) {
        return false;
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    matches!(
        name.as_str(),
        "runs" | "results" | "output" | "outputs" | "trajectories"
    ) || path.join("runs").is_dir()
}

fn scan_trajectory_roots(roots: &[(String, PathBuf)]) -> TrajectoryListResponse {
    let mut trajectories = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut scanned_roots = Vec::new();
    let mut visited = 0usize;

    for (source, root) in roots {
        scanned_roots.push(root.to_string_lossy().into_owned());
        scan_dir_for_trajectories(
            root,
            source,
            0,
            &mut visited,
            &mut seen_paths,
            &mut trajectories,
        );
    }

    trajectories.sort_by(|lhs, rhs| {
        rhs.modified_unix_ms
            .cmp(&lhs.modified_unix_ms)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });

    TrajectoryListResponse {
        trajectories,
        scanned_roots,
    }
}

fn scan_dir_for_trajectories(
    dir: &Path,
    source: &str,
    depth: usize,
    visited: &mut usize,
    seen_paths: &mut BTreeSet<PathBuf>,
    out: &mut Vec<TrajectoryFileSummary>,
) {
    if depth > MAX_SCAN_DEPTH || *visited >= MAX_SCAN_ENTRIES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *visited >= MAX_SCAN_ENTRIES {
            break;
        }
        *visited += 1;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if matches!(
            name,
            ".git" | "node_modules" | "target" | "dist" | ".venv" | "__pycache__"
        ) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if lower.ends_with(".zarr") {
                if let Ok(format) = detect_zarr_dir_format(&path) {
                    let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                    if seen_paths.insert(canonical.clone()) {
                        out.push(TrajectoryFileSummary {
                            path: canonical.to_string_lossy().into_owned(),
                            name: name.to_string(),
                            format,
                            size_bytes: estimate_zarr_dir_size_fast(&canonical),
                            source: source.to_string(),
                            modified_unix_ms: modified_unix_ms(&meta),
                        });
                    }
                }
                continue;
            }
            scan_dir_for_trajectories(&path, source, depth + 1, visited, seen_paths, out);
        } else if meta.is_file() {
            let format = if lower.ends_with(".zarr.zip") {
                Some(TrajectoryFormat::ZarrZip)
            } else if lower.ends_with(".h5") || lower.ends_with(".hdf5") {
                Some(TrajectoryFormat::Hdf5)
            } else {
                None
            };
            if let Some(format) = format {
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                if seen_paths.insert(canonical.clone()) {
                    out.push(TrajectoryFileSummary {
                        path: canonical.to_string_lossy().into_owned(),
                        name: name.to_string(),
                        format,
                        size_bytes: meta.len(),
                        source: source.to_string(),
                        modified_unix_ms: modified_unix_ms(&meta),
                    });
                }
            }
        }
    }
}

fn modified_unix_ms(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
        .map(|dur| dur.as_millis() as u64)
}

async fn resolve_trajectory_path(state: &Arc<AppState>, raw: &str) -> Result<PathBuf, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("trajectory path must not be empty"));
    }
    let session_dir = active_session_dir_for_state(state, None).await;
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        // Enforce Call C path security + DataRootPolicy jail when locked.
        return canonicalize_host_entry_with_policy(
            trimmed,
            &state.data_root_policy,
            session_dir.as_deref(),
            state.submit_store_root.as_deref(),
        );
    }

    // Relative path: reject parent-directory traversal.
    for comp in candidate.components() {
        if matches!(comp, Component::ParentDir | Component::Prefix(_)) {
            return Err(ApiError::bad_request(
                "relative trajectory path must not contain '..'",
            ));
        }
    }

    let mut search_roots = Vec::new();
    if let Some(sdir) = session_dir.clone() {
        search_roots.push(sdir);
    }
    if let Some(artifact_dir) = current_session_artifact_dir(state).await {
        search_roots.push(artifact_dir);
    }
    search_roots.push(state.data_root_policy.primary_data_root().to_path_buf());
    if !state.data_root_policy.is_locked() {
        search_roots.push(state.current_workspace_root.clone());
    }
    if let Some(store_root) = state.submit_store_root.as_ref() {
        search_roots.push(store_root.clone());
    }

    for root in search_roots {
        let joined = root.join(candidate);
        if joined.exists() {
            return canonicalize_host_entry_with_policy(
                &joined.to_string_lossy(),
                &state.data_root_policy,
                session_dir.as_deref(),
                state.submit_store_root.as_deref(),
            );
        }
    }

    Err(ApiError::not_found(format!(
        "trajectory path was not found in active session or workspace: {trimmed}"
    )))
}

fn detect_trajectory_format(path: &Path) -> Result<TrajectoryFormat, ApiError> {
    let lower = path
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if path.is_file() {
        if lower.ends_with(".zarr.zip") || lower.ends_with(".zip") {
            return Ok(TrajectoryFormat::ZarrZip);
        }
        if lower.ends_with(".h5") || lower.ends_with(".hdf5") {
            return Ok(TrajectoryFormat::Hdf5);
        }
        return Err(ApiError::bad_request(format!(
            "unsupported trajectory file format: '{}'; expected .zarr, .zarr.zip, .h5, or .hdf5",
            path.display()
        )));
    }
    if path.is_dir() {
        return detect_zarr_dir_format(path);
    }
    Err(ApiError::not_found(format!(
        "trajectory path does not exist: '{}'",
        path.display()
    )))
}

fn detect_zarr_dir_format(dir: &Path) -> Result<TrajectoryFormat, ApiError> {
    if dir.join("zarr.json").is_file() {
        return Ok(TrajectoryFormat::ZarrV3);
    }
    if dir.join(".zgroup").is_file() || dir.join(".zarray").is_file() {
        return Ok(TrajectoryFormat::ZarrV2);
    }
    // Check immediate children for a v3 or v2 marker without descending into chunks.
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let child = entry.path();
            if child.is_dir() {
                if child.join("zarr.json").is_file() {
                    return Ok(TrajectoryFormat::ZarrV3);
                }
                if child.join(".zarray").is_file() || child.join(".zgroup").is_file() {
                    return Ok(TrajectoryFormat::ZarrV2);
                }
            }
        }
    }
    Err(ApiError::bad_request(format!(
        "directory '{}' is not a valid Zarr v2 or Zarr v3 store",
        dir.display()
    )))
}

// ============================================================================
// Zarr v2 / v3 / .zarr.zip Metadata & Out-of-Core Chunk Reader
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarDtype {
    F32Le,
    F32Be,
    F64Le,
    F64Be,
}

impl ScalarDtype {
    fn parse(raw: &str) -> Result<Self, ApiError> {
        let trimmed = raw.trim();
        match trimmed {
            "<f4" | "|f4" | "f4" | "float32" => Ok(Self::F32Le),
            ">f4" => Ok(Self::F32Be),
            "<f8" | "|f8" | "f8" | "float64" => Ok(Self::F64Le),
            ">f8" => Ok(Self::F64Be),
            _ => Err(ApiError::bad_request(format!(
                "unsupported Zarr dtype '{trimmed}'; expected float32/float64 (<f4, >f4, <f8, >f8)"
            ))),
        }
    }

    fn item_size(self) -> usize {
        match self {
            Self::F32Le | Self::F32Be => 4,
            Self::F64Le | Self::F64Be => 8,
        }
    }

    fn decode(self, bytes: &[u8], expected_len: usize) -> Result<Vec<f64>, ApiError> {
        let item = self.item_size();
        if bytes.len() < expected_len.saturating_mul(item) {
            return Err(ApiError::bad_request(format!(
                "truncated Zarr chunk payload: got {} bytes, expected at least {} bytes",
                bytes.len(),
                expected_len.saturating_mul(item)
            )));
        }
        let mut out = Vec::with_capacity(expected_len);
        for chunk in bytes.chunks_exact(item).take(expected_len) {
            let value = match self {
                Self::F32Le => f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f64,
                Self::F32Be => f32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f64,
                Self::F64Le => f64::from_le_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                ]),
                Self::F64Be => f64::from_be_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                ]),
            };
            out.push(value);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ZarrCompressor {
    None,
    Gzip,
    Zlib,
    Blosc,
}

impl ZarrCompressor {
    fn decompress(self, raw: &[u8]) -> Result<Vec<u8>, ApiError> {
        match self {
            Self::None => Ok(raw.to_vec()),
            Self::Gzip => {
                let mut decoder = GzDecoder::new(raw);
                let mut out = Vec::new();
                decoder.read_to_end(&mut out).map_err(|error| {
                    ApiError::bad_request(format!("failed to gunzip Zarr chunk: {error}"))
                })?;
                Ok(out)
            }
            Self::Zlib => {
                let mut decoder = ZlibDecoder::new(raw);
                let mut out = Vec::new();
                decoder.read_to_end(&mut out).map_err(|error| {
                    ApiError::bad_request(format!("failed to inflate zlib Zarr chunk: {error}"))
                })?;
                Ok(out)
            }
            Self::Blosc => decompress_blosc1(raw),
        }
    }
}

/// Pure-Rust Blosc1 chunk decompressor supporting memcpy, LZ4/LZ4HC, and Zlib blocks
/// with optional byte-shuffle and bit-shuffle (enabling direct MuMax3/Pyzfn/mmpp `.zarr` reads).
fn decompress_blosc1(raw: &[u8]) -> Result<Vec<u8>, ApiError> {
    if raw.len() < 16 {
        return Err(ApiError::bad_request(
            "truncated Blosc1 Zarr chunk header (< 16 bytes)",
        ));
    }
    let flags = raw[2];
    let typesize = raw[3] as usize;
    let nbytes = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let blocksize = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
    let cbytes = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
    if cbytes > raw.len() {
        return Err(ApiError::bad_request(format!(
            "truncated Blosc1 chunk: header cbytes={cbytes} > buffer len={}",
            raw.len()
        )));
    }
    if nbytes == 0 {
        return Ok(Vec::new());
    }
    let byte_shuffle = (flags & 0x01) != 0;
    let pure_memcpy = (flags & 0x02) != 0;
    let bit_shuffle = (flags & 0x04) != 0;
    let split_blocks = (flags & 0x10) != 0;
    let comp_code = flags >> 5;

    if pure_memcpy {
        if raw.len() < 16 + nbytes {
            return Err(ApiError::bad_request("truncated Blosc1 memcpy chunk"));
        }
        return Ok(raw[16..16 + nbytes].to_vec());
    }
    if blocksize == 0 || typesize == 0 {
        return Err(ApiError::bad_request("invalid Blosc1 blocksize or typesize"));
    }

    let nblocks = nbytes.div_ceil(blocksize);
    let bstarts_end = 16 + nblocks * 4;
    if bstarts_end > raw.len() {
        return Err(ApiError::bad_request("truncated Blosc1 block offset table"));
    }
    let mut out = vec![0u8; nbytes];
    for blk in 0..nblocks {
        let off = 16 + blk * 4;
        let bstart = u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]) as usize;
        let dst_start = blk * blocksize;
        let blk_uncomp = (nbytes - dst_start).min(blocksize);
        let mut blk_buf = vec![0u8; blk_uncomp];

        if split_blocks {
            let nsplits = typesize;
            let mut pos = bstart;
            let mut written = 0usize;
            for sp in 0..nsplits {
                let sp_len = blk_uncomp / nsplits + usize::from(sp < blk_uncomp % nsplits);
                if pos + 4 > raw.len() {
                    return Err(ApiError::bad_request("truncated Blosc1 split block header"));
                }
                let csz = i32::from_le_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]);
                pos += 4;
                let part = decompress_blosc_stream(raw, &mut pos, csz, sp_len, comp_code)?;
                blk_buf[written..written + sp_len].copy_from_slice(&part[..sp_len]);
                written += sp_len;
            }
        } else {
            let mut pos = bstart;
            if pos + 4 > raw.len() {
                return Err(ApiError::bad_request("truncated Blosc1 block length"));
            }
            let csz = i32::from_le_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]);
            pos += 4;
            let part = decompress_blosc_stream(raw, &mut pos, csz, blk_uncomp, comp_code)?;
            blk_buf[..blk_uncomp].copy_from_slice(&part[..blk_uncomp]);
        }

        let dst_slice = &mut out[dst_start..dst_start + blk_uncomp];
        if byte_shuffle && typesize > 1 {
            blosc_byte_unshuffle(&blk_buf, dst_slice, typesize);
        } else if bit_shuffle && typesize > 1 {
            blosc_bit_unshuffle(&blk_buf, dst_slice, typesize);
        } else {
            dst_slice.copy_from_slice(&blk_buf);
        }
    }
    Ok(out)
}

fn decompress_blosc_stream(
    raw: &[u8],
    pos: &mut usize,
    csz: i32,
    expected_len: usize,
    comp_code: u8,
) -> Result<Vec<u8>, ApiError> {
    if csz < 0 {
        // Negative compressed size in Blosc means run-length repeated single byte (or uncompressed)
        let rle_len = (-csz) as usize;
        if *pos + 1 > raw.len() {
            return Err(ApiError::bad_request("truncated Blosc1 RLE stream"));
        }
        let val = raw[*pos];
        *pos += 1;
        return Ok(vec![val; expected_len.max(rle_len)]);
    }
    let clen = csz as usize;
    if *pos + clen > raw.len() {
        return Err(ApiError::bad_request("truncated Blosc1 compressed stream"));
    }
    let slice = &raw[*pos..*pos + clen];
    *pos += clen;
    if clen == expected_len {
        return Ok(slice.to_vec());
    }
    match comp_code {
        1 => lz4_decompress_block(slice, expected_len), // LZ4 / LZ4HC
        4 => {
            let mut dec = ZlibDecoder::new(slice);
            let mut buf = Vec::with_capacity(expected_len);
            dec.read_to_end(&mut buf).map_err(|error| {
                ApiError::bad_request(format!("failed to inflate Blosc1 zlib block: {error}"))
            })?;
            if buf.len() != expected_len {
                return Err(ApiError::bad_request("Blosc1 zlib block size mismatch"));
            }
            Ok(buf)
        }
        other => Err(ApiError::bad_request(format!(
            "unsupported Blosc1 sub-codec id {other} (supported: LZ4/LZ4HC=1, Zlib=4, memcpy); re-save with gzip/zlib/lz4"
        ))),
    }
}

fn lz4_decompress_block(src: &[u8], expected_len: usize) -> Result<Vec<u8>, ApiError> {
    let mut dst = Vec::with_capacity(expected_len);
    let mut ip = 0usize;
    while ip < src.len() {
        let token = src[ip];
        ip += 1;
        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            loop {
                if ip >= src.len() {
                    return Err(ApiError::bad_request("truncated LZ4 literal length"));
                }
                let b = src[ip] as usize;
                ip += 1;
                lit_len += b;
                if b != 255 {
                    break;
                }
            }
        }
        if ip + lit_len > src.len() {
            return Err(ApiError::bad_request("truncated LZ4 literal bytes"));
        }
        dst.extend_from_slice(&src[ip..ip + lit_len]);
        ip += lit_len;
        if ip >= src.len() {
            break;
        }
        if ip + 2 > src.len() {
            return Err(ApiError::bad_request("truncated LZ4 match offset"));
        }
        let offset = u16::from_le_bytes([src[ip], src[ip + 1]]) as usize;
        ip += 2;
        if offset == 0 || offset > dst.len() {
            return Err(ApiError::bad_request("invalid LZ4 match offset"));
        }
        let mut match_len = ((token & 0x0F) as usize) + 4;
        if (token & 0x0F) == 15 {
            loop {
                if ip >= src.len() {
                    return Err(ApiError::bad_request("truncated LZ4 match length"));
                }
                let b = src[ip] as usize;
                ip += 1;
                match_len += b;
                if b != 255 {
                    break;
                }
            }
        }
        let mut match_pos = dst.len() - offset;
        for _ in 0..match_len {
            let b = dst[match_pos];
            dst.push(b);
            match_pos += 1;
        }
    }
    if dst.len() != expected_len {
        return Err(ApiError::bad_request(format!(
            "LZ4 block size mismatch: decoded {} bytes, expected {expected_len}",
            dst.len()
        )));
    }
    Ok(dst)
}

fn blosc_byte_unshuffle(src: &[u8], dst: &mut [u8], typesize: usize) {
    let nelems = src.len() / typesize;
    let rem_start = nelems * typesize;
    for i in 0..nelems {
        for j in 0..typesize {
            dst[i * typesize + j] = src[j * nelems + i];
        }
    }
    if rem_start < src.len() {
        dst[rem_start..].copy_from_slice(&src[rem_start..]);
    }
}

fn blosc_bit_unshuffle(src: &[u8], dst: &mut [u8], typesize: usize) {
    let nelems_aligned = (src.len() / (8 * typesize)) * 8;
    let aligned_bytes = nelems_aligned * typesize;
    dst[..aligned_bytes].fill(0);
    let total_bits = typesize * 8;
    let bytes_per_bit = nelems_aligned / 8;
    for bit_idx in 0..total_bits {
        let byte_in_elem = bit_idx / 8;
        let bit_in_byte = bit_idx % 8;
        let src_bit_base = bit_idx * bytes_per_bit;
        for elem in 0..nelems_aligned {
            let sb = src[src_bit_base + (elem / 8)];
            if ((sb >> (elem % 8)) & 1) != 0 {
                dst[elem * typesize + byte_in_elem] |= 1u8 << bit_in_byte;
            }
        }
    }
    if aligned_bytes < src.len() {
        dst[aligned_bytes..].copy_from_slice(&src[aligned_bytes..]);
    }
}

#[derive(Debug, Clone)]
struct ZarrArrayMeta {
    name: String,
    rel_prefix: String,
    zarr_version: u8,
    shape: Vec<usize>,
    chunks: Vec<usize>,
    dtype: ScalarDtype,
    dtype_str: String,
    compressor: ZarrCompressor,
    order_f: bool,
    dimension_separator: String,
    v3_chunk_prefix: bool,
    fill_value: f64,
    attrs: Map<String, Value>,
}

impl ZarrArrayMeta {
    fn logical_size_bytes(&self) -> u64 {
        let elements = self
            .shape
            .iter()
            .fold(1u64, |acc, &dim| acc.saturating_mul(dim as u64));
        elements.saturating_mul(self.dtype.item_size() as u64)
    }

    fn info(&self) -> TrajectoryArrayInfo {
        TrajectoryArrayInfo {
            name: self.name.clone(),
            shape: self.shape.clone(),
            chunks: self.chunks.clone(),
            dtype: self.dtype_str.clone(),
            size_bytes: self.logical_size_bytes(),
        }
    }

    fn chunk_key(&self, chunk_coords: &[usize]) -> String {
        let joined = if chunk_coords.is_empty() {
            "0".to_string()
        } else {
            chunk_coords
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(&self.dimension_separator)
        };
        let tail = if self.zarr_version == 3 && self.v3_chunk_prefix {
            format!("c{}{}", self.dimension_separator, joined)
        } else {
            joined
        };
        if self.rel_prefix.is_empty() {
            tail
        } else {
            format!("{}/{}", self.rel_prefix, tail)
        }
    }
}

enum ZarrSource {
    Dir(PathBuf),
    Zip {
        archive: ZipArchive<File>,
        root_prefix: String,
    },
}

impl ZarrSource {
    fn open_dir(path: &Path) -> Self {
        Self::Dir(path.to_path_buf())
    }

    fn open_zip(path: &Path) -> Result<Self, ApiError> {
        let file = File::open(path).map_err(|error| {
            ApiError::not_found(format!("failed to open '{}': {error}", path.display()))
        })?;
        let archive = ZipArchive::new(file).map_err(|error| {
            ApiError::bad_request(format!("invalid .zarr.zip archive '{}': {error}", path.display()))
        })?;
        // Detect if ALL archive paths share a single root folder prefix (e.g. "run.zarr/...").
        // Never break on the first nested `.zarray` because a top-level array directory (e.g. `step/.zarray`)
        // in an unprefixed archive would otherwise be misclassified as the store root!
        let mut shared_top_dir: Option<String> = None;
        let mut all_share_top_dir = true;
        let mut has_root_metadata = false;
        let mut has_nested_root_metadata = false;
        for idx in 0..archive.len() {
            if let Some(name) = archive.name_for_index(idx) {
                let norm = name.trim_start_matches("./").trim_end_matches('/');
                if norm.is_empty() {
                    continue;
                }
                if matches!(norm, ".zgroup" | ".zarray" | ".zattrs" | "zarr.json") {
                    has_root_metadata = true;
                    all_share_top_dir = false;
                    break;
                }
                if let Some((first, rest)) = norm.split_once('/') {
                    match &shared_top_dir {
                        None => shared_top_dir = Some(first.to_string()),
                        Some(existing) if existing != first => all_share_top_dir = false,
                        _ => {}
                    }
                    if matches!(rest, ".zgroup" | ".zarray" | ".zattrs" | "zarr.json") {
                        has_nested_root_metadata = true;
                    }
                } else {
                    all_share_top_dir = false;
                }
            }
        }
        let root_prefix = if !has_root_metadata && all_share_top_dir && has_nested_root_metadata {
            shared_top_dir.unwrap_or_default()
        } else {
            String::new()
        };
        Ok(Self::Zip {
            archive,
            root_prefix,
        })
    }

    fn read_optional_bytes(&mut self, rel_path: &str) -> Result<Option<Vec<u8>>, ApiError> {
        let clean = rel_path.trim_start_matches('/');
        match self {
            Self::Dir(root) => {
                let full = root.join(clean);
                match fs::read(&full) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(ApiError::internal(format!(
                        "failed to read '{}': {error}",
                        full.display()
                    ))),
                }
            }
            Self::Zip {
                archive,
                root_prefix,
            } => {
                let candidate = if root_prefix.is_empty() {
                    clean.to_string()
                } else {
                    format!("{root_prefix}/{clean}")
                };
                match archive.by_name(&candidate) {
                    Ok(mut entry) => {
                        let mut buf = Vec::with_capacity(entry.size() as usize);
                        entry.read_to_end(&mut buf).map_err(|error| {
                            ApiError::bad_request(format!(
                                "failed to read zip entry '{candidate}': {error}"
                            ))
                        })?;
                        Ok(Some(buf))
                    }
                    Err(zip::result::ZipError::FileNotFound) => Ok(None),
                    Err(error) => Err(ApiError::bad_request(format!(
                        "failed to open zip entry '{candidate}': {error}"
                    ))),
                }
            }
        }
    }

    fn read_json_optional(&mut self, rel_path: &str) -> Result<Option<Value>, ApiError> {
        let Some(bytes) = self.read_optional_bytes(rel_path)? else {
            return Ok(None);
        };
        let value = serde_json::from_slice::<Value>(&bytes).map_err(|error| {
            ApiError::bad_request(format!("invalid Zarr JSON metadata '{rel_path}': {error}"))
        })?;
        Ok(Some(value))
    }
}

struct ZarrStoreIndex {
    format: TrajectoryFormat,
    root_attrs: Map<String, Value>,
    group_attrs: BTreeMap<String, Map<String, Value>>,
    arrays: Vec<ZarrArrayMeta>,
}

fn estimate_zarr_dir_size_fast(dir: &Path) -> u64 {
    let mut source = ZarrSource::open_dir(dir);
    let Ok(index) = index_zarr_store(&mut source, TrajectoryFormat::ZarrV2) else {
        return 0;
    };
    index.arrays.iter().map(ZarrArrayMeta::logical_size_bytes).sum()
}

fn is_auxiliary_domain_zarr_path(rel_path: &str) -> bool {
    let trimmed = rel_path.trim_matches('/');
    trimmed == "domains"
        || trimmed.starts_with("domains/")
        || trimmed.ends_with("/domains")
        || trimmed.contains("/domains/")
}

fn is_unsupported_zarr_dtype_error(err: &ApiError) -> bool {
    err.message.contains("unsupported Zarr dtype")
}

fn index_zarr_store(
    source: &mut ZarrSource,
    format_hint: TrajectoryFormat,
) -> Result<ZarrStoreIndex, ApiError> {
    let mut root_attrs = Map::new();
    let mut group_attrs = BTreeMap::new();
    let mut arrays = Vec::new();
    let mut detected_format = format_hint;
    let mut first_skipped_dtype_error: Option<ApiError> = None;

    match source {
        ZarrSource::Dir(root) => {
            let root_clone = root.clone();
            walk_zarr_dir_metadata(
                &root_clone,
                &root_clone,
                0,
                &mut detected_format,
                &mut root_attrs,
                &mut group_attrs,
                &mut arrays,
                &mut first_skipped_dtype_error,
            )?;
        }
        ZarrSource::Zip { .. } => {
            let meta_entries: Vec<String> = match source {
                ZarrSource::Zip {
                    archive,
                    root_prefix,
                } => {
                    let prefix_slash = if root_prefix.is_empty() {
                        String::new()
                    } else {
                        format!("{root_prefix}/")
                    };
                    let mut list = Vec::new();
                    for idx in 0..archive.len() {
                        if let Some(raw_name) = archive.name_for_index(idx) {
                            let stripped = raw_name
                                .trim_start_matches("./")
                                .strip_prefix(&prefix_slash)
                                .unwrap_or(raw_name.trim_start_matches("./"));
                            let file_name = stripped.rsplit('/').next().unwrap_or(stripped);
                            if matches!(file_name, ".zarray" | ".zattrs" | "zarr.json") {
                                list.push(stripped.to_string());
                            }
                        }
                    }
                    list
                }
                _ => Vec::new(),
            };
            let mut zattrs_map: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
            for entry in &meta_entries {
                if entry.ends_with(".zattrs") {
                    let prefix = entry
                        .strip_suffix("/.zattrs")
                        .or_else(|| entry.strip_suffix(".zattrs"))
                        .unwrap_or("")
                        .to_string();
                    if is_auxiliary_domain_zarr_path(&prefix) {
                        continue;
                    }
                    if let Some(Value::Object(map)) = source.read_json_optional(entry)? {
                        if prefix.is_empty() {
                            root_attrs = map.clone();
                        }
                        zattrs_map.insert(prefix, map);
                    }
                }
            }
            for entry in &meta_entries {
                if entry.ends_with(".zarray") {
                    let prefix = entry
                        .strip_suffix("/.zarray")
                        .or_else(|| entry.strip_suffix(".zarray"))
                        .unwrap_or("")
                        .to_string();
                    if is_auxiliary_domain_zarr_path(&prefix) {
                        continue;
                    }
                    if let Some(doc) = source.read_json_optional(entry)? {
                        let attrs = zattrs_map.get(&prefix).cloned().unwrap_or_default();
                        match parse_zarr_v2_array(&prefix, &doc, attrs) {
                            Ok(meta) => arrays.push(meta),
                            Err(err) if is_unsupported_zarr_dtype_error(&err) => {
                                if first_skipped_dtype_error.is_none() {
                                    first_skipped_dtype_error = Some(err);
                                }
                            }
                            Err(err) => return Err(err),
                        }
                    }
                } else if entry.ends_with("zarr.json") {
                    let prefix = entry
                        .strip_suffix("/zarr.json")
                        .or_else(|| entry.strip_suffix("zarr.json"))
                        .unwrap_or("")
                        .to_string();
                    if is_auxiliary_domain_zarr_path(&prefix) {
                        continue;
                    }
                    if let Some(doc) = source.read_json_optional(entry)? {
                        let node_type = doc
                            .get("node_type")
                            .and_then(Value::as_str)
                            .unwrap_or("group");
                        if node_type == "array" {
                            match parse_zarr_v3_array(&prefix, &doc) {
                                Ok(meta) => arrays.push(meta),
                                Err(err) if is_unsupported_zarr_dtype_error(&err) => {
                                    if first_skipped_dtype_error.is_none() {
                                        first_skipped_dtype_error = Some(err);
                                    }
                                }
                                Err(err) => return Err(err),
                            }
                        } else if let Some(Value::Object(map)) = doc.get("attributes") {
                            if prefix.is_empty() {
                                root_attrs = map.clone();
                            }
                            group_attrs.insert(prefix, map.clone());
                        }
                    }
                }
            }
            for (k, v) in zattrs_map {
                group_attrs.entry(k).or_insert(v);
            }
        }
    }

    arrays.sort_by(|a, b| a.name.cmp(&b.name));
    if arrays.is_empty() {
        if let Some(err) = first_skipped_dtype_error {
            return Err(err);
        }
        return Err(ApiError::bad_request(
            "no Zarr arrays were found in the specified store",
        ));
    }

    Ok(ZarrStoreIndex {
        format: detected_format,
        root_attrs,
        group_attrs,
        arrays,
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_zarr_dir_metadata(
    root: &Path,
    current: &Path,
    depth: usize,
    detected_format: &mut TrajectoryFormat,
    root_attrs: &mut Map<String, Value>,
    group_attrs: &mut BTreeMap<String, Map<String, Value>>,
    arrays: &mut Vec<ZarrArrayMeta>,
    first_skipped_dtype_error: &mut Option<ApiError>,
) -> Result<(), ApiError> {
    if depth > 8 {
        return Ok(());
    }
    let rel = current
        .strip_prefix(root)
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .replace('\\', "/");
    if is_auxiliary_domain_zarr_path(&rel) {
        return Ok(());
    }

    // Check Zarr v3 metadata FIRST: if this directory is a v3 array, NEVER scan chunks!
    let zarr_json_path = current.join("zarr.json");
    if zarr_json_path.is_file() {
        *detected_format = TrajectoryFormat::ZarrV3;
        let bytes = fs::read(&zarr_json_path).map_err(|error| {
            ApiError::bad_request(format!(
                "failed to read '{}': {error}",
                zarr_json_path.display()
            ))
        })?;
        let doc: Value = serde_json::from_slice(&bytes).map_err(|error| {
            ApiError::bad_request(format!(
                "invalid zarr.json '{}': {error}",
                zarr_json_path.display()
            ))
        })?;
        let node_type = doc
            .get("node_type")
            .and_then(Value::as_str)
            .unwrap_or("group");
        if node_type == "array" {
            match parse_zarr_v3_array(&rel, &doc) {
                Ok(meta) => arrays.push(meta),
                Err(err) if is_unsupported_zarr_dtype_error(&err) => {
                    if first_skipped_dtype_error.is_none() {
                        *first_skipped_dtype_error = Some(err);
                    }
                }
                Err(err) => return Err(err),
            }
            return Ok(());
        }
        if let Some(Value::Object(map)) = doc.get("attributes") {
            if rel.is_empty() {
                *root_attrs = map.clone();
            }
            group_attrs.insert(rel.clone(), map.clone());
        }
    }

    // Check Zarr v2 .zattrs
    let zattrs_path = current.join(".zattrs");
    let mut local_attrs = Map::new();
    if zattrs_path.is_file() {
        if let Ok(bytes) = fs::read(&zattrs_path) {
            if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
                if rel.is_empty() {
                    *root_attrs = map.clone();
                }
                group_attrs.insert(rel.clone(), map.clone());
                local_attrs = map;
            }
        }
    }

    // Check Zarr v2 .zarray: if present, stop IMMEDIATELY without calling read_dir on chunk files!
    let zarray_path = current.join(".zarray");
    if zarray_path.is_file() {
        if *detected_format != TrajectoryFormat::ZarrZip {
            *detected_format = TrajectoryFormat::ZarrV2;
        }
        let bytes = fs::read(&zarray_path).map_err(|error| {
            ApiError::bad_request(format!(
                "failed to read '{}': {error}",
                zarray_path.display()
            ))
        })?;
        let doc: Value = serde_json::from_slice(&bytes).map_err(|error| {
            ApiError::bad_request(format!(
                "invalid .zarray '{}': {error}",
                zarray_path.display()
            ))
        })?;
        match parse_zarr_v2_array(&rel, &doc, local_attrs) {
            Ok(meta) => arrays.push(meta),
            Err(err) if is_unsupported_zarr_dtype_error(&err) => {
                if first_skipped_dtype_error.is_none() {
                    *first_skipped_dtype_error = Some(err);
                }
            }
            Err(err) => return Err(err),
        }
        return Ok(());
    }

    // Otherwise it's a group directory: recurse only into non-chunk, non-domain subdirectories.
    let Ok(entries) = fs::read_dir(current) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let child = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let Some(name) = child.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name == "c" || name == "domains" {
            continue;
        }
        walk_zarr_dir_metadata(
            root,
            &child,
            depth + 1,
            detected_format,
            root_attrs,
            group_attrs,
            arrays,
            first_skipped_dtype_error,
        )?;
    }
    Ok(())
}

fn parse_zarr_v2_array(
    rel_prefix: &str,
    doc: &Value,
    attrs: Map<String, Value>,
) -> Result<ZarrArrayMeta, ApiError> {
    let shape = parse_usize_vec(doc.get("shape"), "shape")?;
    let chunks = parse_usize_vec(doc.get("chunks"), "chunks")?;
    if shape.len() != chunks.len() || chunks.iter().any(|&c| c == 0) {
        return Err(ApiError::bad_request(format!(
            "invalid Zarr v2 shape/chunks in '{rel_prefix}'"
        )));
    }
    let dtype_str = doc
        .get("dtype")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("missing Zarr v2 dtype"))?
        .to_string();
    let dtype = ScalarDtype::parse(&dtype_str)?;
    let compressor = match doc.get("compressor") {
        None | Some(Value::Null) => ZarrCompressor::None,
        Some(Value::Object(obj)) => match obj.get("id").and_then(Value::as_str) {
            Some("gzip") => ZarrCompressor::Gzip,
            Some("zlib") => ZarrCompressor::Zlib,
            Some("blosc") => ZarrCompressor::Blosc,
            Some(other) => {
                return Err(ApiError::bad_request(format!(
                    "unsupported Zarr v2 compressor '{other}'; supported codecs are uncompressed, gzip, zlib, and blosc"
                )));
            }
            None => ZarrCompressor::None,
        },
        _ => {
            return Err(ApiError::bad_request(
                "invalid Zarr v2 compressor descriptor",
            ))
        }
    };
    let order_f = doc
        .get("order")
        .and_then(Value::as_str)
        .is_some_and(|order| order.eq_ignore_ascii_case("F"));
    let dimension_separator = doc
        .get("dimension_separator")
        .and_then(Value::as_str)
        .unwrap_or(".")
        .to_string();
    let fill_value = parse_fill_value(doc.get("fill_value"));
    let name = if rel_prefix.is_empty() {
        "root".to_string()
    } else {
        rel_prefix.to_string()
    };
    Ok(ZarrArrayMeta {
        name,
        rel_prefix: rel_prefix.to_string(),
        zarr_version: 2,
        shape,
        chunks,
        dtype,
        dtype_str,
        compressor,
        order_f,
        dimension_separator,
        v3_chunk_prefix: false,
        fill_value,
        attrs,
    })
}

fn parse_zarr_v3_array(rel_prefix: &str, doc: &Value) -> Result<ZarrArrayMeta, ApiError> {
    let shape = parse_usize_vec(doc.get("shape"), "shape")?;
    let chunks = parse_usize_vec(
        doc.pointer("/chunk_grid/configuration/chunk_shape"),
        "chunk_grid.configuration.chunk_shape",
    )?;
    if shape.len() != chunks.len() || chunks.iter().any(|&c| c == 0) {
        return Err(ApiError::bad_request(format!(
            "invalid Zarr v3 shape/chunk_shape in '{rel_prefix}'"
        )));
    }
    let dtype_str = doc
        .get("data_type")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("missing Zarr v3 data_type"))?
        .to_string();
    let mut dtype = ScalarDtype::parse(&dtype_str)?;
    let mut compressor = ZarrCompressor::None;
    let mut order_f = false;

    if let Some(codecs) = doc.get("codecs").and_then(Value::as_array) {
        for codec in codecs {
            let name = codec.get("name").and_then(Value::as_str).unwrap_or("");
            match name {
                "bytes" => {
                    if let Some(endian) = codec
                        .pointer("/configuration/endian")
                        .and_then(Value::as_str)
                    {
                        if endian == "big" {
                            dtype = match dtype {
                                ScalarDtype::F32Le | ScalarDtype::F32Be => ScalarDtype::F32Be,
                                ScalarDtype::F64Le | ScalarDtype::F64Be => ScalarDtype::F64Be,
                            };
                        }
                    }
                }
                "gzip" => compressor = ZarrCompressor::Gzip,
                "zlib" => compressor = ZarrCompressor::Zlib,
                "blosc" => compressor = ZarrCompressor::Blosc,
                "transpose" => {
                    if let Some(order) = codec
                        .pointer("/configuration/order")
                        .and_then(Value::as_array)
                    {
                        let nums: Vec<usize> = order
                            .iter()
                            .filter_map(|v| v.as_u64().map(|n| n as usize))
                            .collect();
                        if nums.len() == shape.len()
                            && nums.iter().enumerate().all(|(i, &v)| v == shape.len() - 1 - i)
                        {
                            order_f = true;
                        }
                    }
                }
                "" => {}
                other => {
                    return Err(ApiError::bad_request(format!(
                        "unsupported Zarr v3 codec '{other}'; supported codecs are bytes, gzip, and zlib"
                    )));
                }
            }
        }
    }

    let encoding_name = doc
        .pointer("/chunk_key_encoding/name")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let v3_chunk_prefix = encoding_name != "v2";
    let dimension_separator = doc
        .pointer("/chunk_key_encoding/configuration/separator")
        .and_then(Value::as_str)
        .unwrap_or(if v3_chunk_prefix { "/" } else { "." })
        .to_string();
    let fill_value = parse_fill_value(doc.get("fill_value"));
    let attrs = doc
        .get("attributes")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let name = if rel_prefix.is_empty() {
        "root".to_string()
    } else {
        rel_prefix.to_string()
    };

    Ok(ZarrArrayMeta {
        name,
        rel_prefix: rel_prefix.to_string(),
        zarr_version: 3,
        shape,
        chunks,
        dtype,
        dtype_str,
        compressor,
        order_f,
        dimension_separator,
        v3_chunk_prefix,
        fill_value,
        attrs,
    })
}

fn parse_usize_vec(value: Option<&Value>, field: &str) -> Result<Vec<usize>, ApiError> {
    let arr = value
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::bad_request(format!("missing Zarr '{field}' array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(n) = item.as_u64() else {
            return Err(ApiError::bad_request(format!(
                "invalid non-integer dimension in Zarr '{field}'"
            )));
        };
        out.push(n as usize);
    }
    Ok(out)
}

fn parse_fill_value(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => match s.as_str() {
            "NaN" => f64::NAN,
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            _ => 0.0,
        },
        _ => 0.0,
    }
}

struct ZarrChunkReader<'a> {
    source: &'a mut ZarrSource,
    meta: &'a ZarrArrayMeta,
    cache: HashMap<Vec<usize>, Vec<f64>>,
    cache_order: VecDeque<Vec<usize>>,
    cache_bytes: usize,
}

impl<'a> ZarrChunkReader<'a> {
    fn new(source: &'a mut ZarrSource, meta: &'a ZarrArrayMeta) -> Self {
        Self {
            source,
            meta,
            cache: HashMap::new(),
            cache_order: VecDeque::new(),
            cache_bytes: 0,
        }
    }

    fn load_chunk(&mut self, chunk_coords: &[usize]) -> Result<&[f64], ApiError> {
        let key = chunk_coords.to_vec();
        if !self.cache.contains_key(&key) {
            let chunk_elems: usize = self.meta.chunks.iter().product();
            let rel_key = self.meta.chunk_key(chunk_coords);
            let mut decoded = match self.source.read_optional_bytes(&rel_key)? {
                Some(raw) => {
                    let decompressed = self.meta.compressor.decompress(&raw)?;
                    self.meta.dtype.decode(&decompressed, chunk_elems)?
                }
                None => vec![self.meta.fill_value; chunk_elems],
            };
            if self.meta.order_f && self.meta.chunks.len() > 1 {
                decoded = reorder_fortran_to_c(&decoded, &self.meta.chunks);
            }
            let bytes = decoded.len() * std::mem::size_of::<f64>();
            while self.cache_bytes + bytes > MAX_CHUNK_CACHE_BYTES {
                let Some(evict) = self.cache_order.pop_front() else {
                    break;
                };
                if let Some(removed) = self.cache.remove(&evict) {
                    self.cache_bytes = self
                        .cache_bytes
                        .saturating_sub(removed.len() * std::mem::size_of::<f64>());
                }
            }
            self.cache_bytes += bytes;
            self.cache_order.push_back(key.clone());
            self.cache.insert(key.clone(), decoded);
        }
        Ok(self.cache.get(&key).map(Vec::as_slice).unwrap_or(&[]))
    }

    fn read_all_1d(&mut self) -> Result<Vec<f64>, ApiError> {
        if self.meta.shape.len() != 1 {
            return Err(ApiError::bad_request("expected 1D array"));
        }
        let n = self.meta.shape[0];
        let c0 = self.meta.chunks[0];
        let mut out = Vec::with_capacity(n);
        let n_chunks = n.div_ceil(c0);
        for ci in 0..n_chunks {
            let chunk = self.load_chunk(&[ci])?;
            let remaining = n - out.len();
            let take = remaining.min(chunk.len());
            out.extend_from_slice(&chunk[..take]);
        }
        Ok(out)
    }

    fn read_time_frame(&mut self, t: usize) -> Result<Vec<f64>, ApiError> {
        let rank = self.meta.shape.len();
        if rank == 0 || t >= self.meta.shape[0] {
            return Err(ApiError::bad_request(format!(
                "time frame index {t} out of bounds for shape {:?}",
                self.meta.shape
            )));
        }
        if rank == 1 {
            let ct = t / self.meta.chunks[0];
            let lt = t % self.meta.chunks[0];
            let chunk = self.load_chunk(&[ct])?;
            return Ok(vec![chunk.get(lt).copied().unwrap_or(0.0)]);
        }

        let frame_dims = &self.meta.shape[1..];
        let chunk_rest = &self.meta.chunks[1..];
        let frame_len: usize = frame_dims.iter().product();
        let mut frame = vec![0.0f64; frame_len];

        let ct = t / self.meta.chunks[0];
        let lt = t % self.meta.chunks[0];
        let chunk_frame_stride: usize = chunk_rest.iter().product();
        let chunk_t_offset = lt * chunk_frame_stride;

        // Precompute C-order strides for destination frame and spatial portion of chunk.
        let frame_strides = c_strides(frame_dims);
        let chunk_strides = c_strides(chunk_rest);

        // Enumerate all spatial chunk coordinates.
        let rest_chunk_counts: Vec<usize> = frame_dims
            .iter()
            .zip(chunk_rest.iter())
            .map(|(&d, &c)| d.div_ceil(c))
            .collect();
        let total_spatial_chunks: usize = rest_chunk_counts.iter().product();

        let mut chunk_coords = vec![0usize; rank];
        chunk_coords[0] = ct;

        for spatial_chunk_linear in 0..total_spatial_chunks {
            let mut rem = spatial_chunk_linear;
            for d in (0..rest_chunk_counts.len()).rev() {
                chunk_coords[d + 1] = rem % rest_chunk_counts[d];
                rem /= rest_chunk_counts[d];
            }
            let chunk_data = self.load_chunk(&chunk_coords)?;
            let slice_start = chunk_t_offset;
            let slice_end = (slice_start + chunk_frame_stride).min(chunk_data.len());
            if slice_start >= slice_end {
                continue;
            }
            let spatial_slice = &chunk_data[slice_start..slice_end];

            // Determine valid bounds within this spatial chunk.
            let mut valid_extents = Vec::with_capacity(frame_dims.len());
            let mut dst_origins = Vec::with_capacity(frame_dims.len());
            for d in 0..frame_dims.len() {
                let origin = chunk_coords[d + 1] * chunk_rest[d];
                let extent = (frame_dims[d].saturating_sub(origin)).min(chunk_rest[d]);
                dst_origins.push(origin);
                valid_extents.push(extent);
            }

            // Fast path when chunk covers entire frame dimensions cleanly.
            if total_spatial_chunks == 1 && valid_extents == chunk_rest {
                let copy_len = frame_len.min(spatial_slice.len());
                frame[..copy_len].copy_from_slice(&spatial_slice[..copy_len]);
                continue;
            }

            // General N-D copy over valid inner box (copying contiguous innermost runs).
            let inner_dim = frame_dims.len() - 1;
            let inner_len = valid_extents[inner_dim];
            let outer_total: usize = valid_extents[..inner_dim].iter().product();
            for outer_linear in 0..outer_total.max(1) {
                let mut src_off = 0usize;
                let mut dst_off = 0usize;
                let mut r = outer_linear;
                for d in (0..inner_dim).rev() {
                    let coord = r % valid_extents[d];
                    r /= valid_extents[d];
                    src_off += coord * chunk_strides[d];
                    dst_off += (dst_origins[d] + coord) * frame_strides[d];
                }
                dst_off += dst_origins[inner_dim] * frame_strides[inner_dim];
                if src_off + inner_len <= spatial_slice.len()
                    && dst_off + inner_len <= frame.len()
                {
                    frame[dst_off..dst_off + inner_len]
                        .copy_from_slice(&spatial_slice[src_off..src_off + inner_len]);
                }
            }
        }

        Ok(frame)
    }
}

fn c_strides(dims: &[usize]) -> Vec<usize> {
    let mut strides = vec![1usize; dims.len()];
    for i in (0..dims.len().saturating_sub(1)).rev() {
        strides[i] = strides[i + 1] * dims[i + 1];
    }
    strides
}

fn reorder_fortran_to_c(data: &[f64], shape: &[usize]) -> Vec<f64> {
    let total: usize = shape.iter().product();
    let mut out = vec![0.0f64; total];
    let c_str = c_strides(shape);
    for (f_idx, &val) in data.iter().take(total).enumerate() {
        let mut rem = f_idx;
        let mut c_idx = 0usize;
        for d in 0..shape.len() {
            let coord = rem % shape[d];
            rem /= shape[d];
            c_idx += coord * c_str[d];
        }
        out[c_idx] = val;
    }
    out
}

// ============================================================================
// Spatial Layout & Attribute Resolution
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpatialAxisOrder {
    /// Legacy Fullmag / test layout: `[Nt, Nx, Ny, Nz, Nc]` or `[Nt, Nx, Ny, Nc]` (`((ix * ny + iy) * nz + iz) * nc`).
    LegacyTXYZC,
    /// MuMax3 / Pyzfn / mmpp layout: `[Nt, Nz, Ny, Nx, Nc]` (`((iz * ny + iy) * nx + ix) * nc`).
    MmppTZYXC,
    /// Fullmag `ZarrFieldSeriesWriter` SoA layout: `[Nt, Nc, Ncell]` with z-major cell `(iz * ny + iy) * nx + ix`.
    FullmagSoaTCCell,
    /// Flattened cell-major layout: `[Nt, Ncell, Nc]` or `[Nt, Ncell * Nc]` (e.g. `ZarrAutosaveWriter` / `Hdf5AutosaveWriter`), z-major cell.
    FlatTCellC,
}

#[derive(Debug, Clone, Copy)]
struct SpatialLayout {
    nt: usize,
    nx: usize,
    ny: usize,
    nz: usize,
    nc: usize,
    axis_order: SpatialAxisOrder,
}

impl SpatialLayout {
    fn axis_order_label(self) -> &'static str {
        match self.axis_order {
            SpatialAxisOrder::LegacyTXYZC => "t_x_y_z_c",
            SpatialAxisOrder::MmppTZYXC => "t_z_y_x_c",
            SpatialAxisOrder::FullmagSoaTCCell => "soa_t_c_cell",
            SpatialAxisOrder::FlatTCellC => "flat_t_cell_c",
        }
    }

    /// Read canonical `[mx, my, mz]` (or `[0, 0, scalar]` when `nc == 1`) at logical grid coordinate `(ix, iy, iz)`.
    #[inline]
    fn cell_vector(self, frame: &[f64], ix: usize, iy: usize, iz: usize) -> [f64; 3] {
        let n_cells = self.nx.saturating_mul(self.ny).saturating_mul(self.nz);
        match self.axis_order {
            SpatialAxisOrder::FullmagSoaTCCell => {
                let cell = (iz * self.ny + iy) * self.nx + ix;
                if self.nc >= 3 && 2 * n_cells + cell < frame.len() {
                    [frame[cell], frame[n_cells + cell], frame[2 * n_cells + cell]]
                } else if self.nc == 2 && n_cells + cell < frame.len() {
                    [frame[cell], frame[n_cells + cell], 0.0]
                } else if cell < frame.len() {
                    [0.0, 0.0, frame[cell]]
                } else {
                    [0.0; 3]
                }
            }
            SpatialAxisOrder::MmppTZYXC | SpatialAxisOrder::FlatTCellC => {
                let cell = (iz * self.ny + iy) * self.nx + ix;
                let base = cell * self.nc;
                if self.nc >= 3 && base + 2 < frame.len() {
                    [frame[base], frame[base + 1], frame[base + 2]]
                } else if self.nc == 2 && base + 1 < frame.len() {
                    [frame[base], frame[base + 1], 0.0]
                } else if base < frame.len() {
                    [0.0, 0.0, frame[base]]
                } else {
                    [0.0; 3]
                }
            }
            SpatialAxisOrder::LegacyTXYZC => {
                let cell = (ix * self.ny + iy) * self.nz + iz;
                let base = cell * self.nc;
                if self.nc >= 3 && base + 2 < frame.len() {
                    [frame[base], frame[base + 1], frame[base + 2]]
                } else if self.nc == 2 && base + 1 < frame.len() {
                    [frame[base], frame[base + 1], 0.0]
                } else if base < frame.len() {
                    [0.0, 0.0, frame[base]]
                } else {
                    [0.0; 3]
                }
            }
        }
    }

    #[allow(dead_code)]
    fn from_shape_and_attrs(shape: &[usize], attrs: &Map<String, Value>) -> Result<Self, ApiError> {
        Self::from_shape_attrs_and_hint(shape, attrs, None)
    }

    fn from_shape_attrs_and_hint(
        shape: &[usize],
        attrs: &Map<String, Value>,
        external_grid_hint: Option<[usize; 3]>,
    ) -> Result<Self, ApiError> {
        if shape.is_empty() || shape[0] == 0 {
            return Err(ApiError::bad_request(
                "trajectory array must have at least 1 time sample along axis 0",
            ));
        }
        let nt = shape[0];
        let parse_u3 = |val: Option<&Value>| -> Option<[usize; 3]> {
            let arr = val?.as_array()?;
            if arr.len() >= 3 {
                Some([
                    arr[0].as_u64()? as usize,
                    arr[1].as_u64()? as usize,
                    arr[2].as_u64()? as usize,
                ])
            } else {
                None
            }
        };
        let grid_hint = parse_u3(attrs.get("grid_shape"))
            .or_else(|| parse_u3(attrs.get("spatial_shape")))
            .or_else(|| parse_u3(attrs.get("grid_cells")))
            .or_else(|| parse_u3(attrs.get("layout").and_then(|l| l.get("grid_cells"))))
            .or_else(|| parse_u3(attrs.get("layout").and_then(|l| l.get("common_cells"))))
            .or(external_grid_hint);

        let axes_vec: Vec<String> = attrs
            .get("axes")
            .or_else(|| attrs.get("axis_order"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_ascii_lowercase()))
                    .collect()
            })
            .unwrap_or_default();
        let storage_layout = attrs
            .get("storage_layout")
            .and_then(Value::as_str)
            .unwrap_or("");

        // 1. Explicit Fullmag `ZarrFieldSeriesWriter` 3D SoA: [sample, component, cell]
        if shape.len() == 3
            && (storage_layout.eq_ignore_ascii_case("soa_component_major")
                || (axes_vec.len() == 3 && axes_vec[1] == "component" && axes_vec[2] == "cell"))
        {
            let nc = shape[1].max(1);
            let n_cell = shape[2].max(1);
            if let Some([gx, gy, gz]) = grid_hint {
                if gx.saturating_mul(gy).saturating_mul(gz) == n_cell {
                    return Ok(Self {
                        nt,
                        nx: gx.max(1),
                        ny: gy.max(1),
                        nz: gz.max(1),
                        nc,
                        axis_order: SpatialAxisOrder::FullmagSoaTCCell,
                    });
                }
            }
            return Ok(Self {
                nt,
                nx: n_cell,
                ny: 1,
                nz: 1,
                nc,
                axis_order: SpatialAxisOrder::FullmagSoaTCCell,
            });
        }

        match shape.len() {
            5 => {
                // Detect MuMax3 / Pyzfn / mmpp `[Nt, Nz, Ny, Nx, Nc]` vs legacy `[Nt, Nx, Ny, Nz, Nc]`.
                let explicit_tzyxc = axes_vec.len() >= 4
                    && axes_vec[1] == "z"
                    && axes_vec[2] == "y"
                    && axes_vec[3] == "x";
                let explicit_txyzc = axes_vec.len() >= 4
                    && axes_vec[1] == "x"
                    && axes_vec[2] == "y"
                    && axes_vec[3] == "z";
                let has_mumax_attrs = attrs.contains_key("Tx")
                    || attrs.contains_key("Dx")
                    || attrs.contains_key("t_sampl")
                    || attrs.contains_key("t_sample")
                    || attrs.contains_key("pyzfn_version");
                let heuristic_tzyxc = !explicit_txyzc
                    && (explicit_tzyxc
                        || has_mumax_attrs
                        || (shape[1] == 1 && shape[3] > 1 && shape[2] > 1));
                if heuristic_tzyxc {
                    Ok(Self {
                        nt,
                        nz: shape[1].max(1),
                        ny: shape[2].max(1),
                        nx: shape[3].max(1),
                        nc: shape[4].max(1),
                        axis_order: SpatialAxisOrder::MmppTZYXC,
                    })
                } else {
                    Ok(Self {
                        nt,
                        nx: shape[1].max(1),
                        ny: shape[2].max(1),
                        nz: shape[3].max(1),
                        nc: shape[4].max(1),
                        axis_order: SpatialAxisOrder::LegacyTXYZC,
                    })
                }
            }
            4 => Ok(Self {
                nt,
                nx: shape[1].max(1),
                ny: shape[2].max(1),
                nz: 1,
                nc: shape[3].max(1),
                axis_order: SpatialAxisOrder::LegacyTXYZC,
            }),
            3 => {
                let n_sp = shape[1].max(1);
                let nc = shape[2].max(1);
                if let Some([gx, gy, gz]) = grid_hint {
                    if gx.saturating_mul(gy).saturating_mul(gz) == n_sp {
                        return Ok(Self {
                            nt,
                            nx: gx.max(1),
                            ny: gy.max(1),
                            nz: gz.max(1),
                            nc,
                            axis_order: SpatialAxisOrder::FlatTCellC,
                        });
                    }
                }
                Ok(Self {
                    nt,
                    nx: n_sp,
                    ny: 1,
                    nz: 1,
                    nc,
                    axis_order: SpatialAxisOrder::LegacyTXYZC,
                })
            }
            2 => {
                let width = shape[1].max(1);
                let axis_order = if storage_layout.eq_ignore_ascii_case("soa_component_major") {
                    SpatialAxisOrder::FullmagSoaTCCell
                } else {
                    SpatialAxisOrder::FlatTCellC
                };
                if width == 3 {
                    return Ok(Self {
                        nt,
                        nx: 1,
                        ny: 1,
                        nz: 1,
                        nc: 3,
                        axis_order,
                    });
                }
                if let Some([gx, gy, gz]) = grid_hint {
                    if gx.saturating_mul(gy).saturating_mul(gz).saturating_mul(3) == width {
                        return Ok(Self {
                            nt,
                            nx: gx.max(1),
                            ny: gy.max(1),
                            nz: gz.max(1),
                            nc: 3,
                            axis_order,
                        });
                    }
                    if gx.saturating_mul(gy).saturating_mul(gz) == width {
                        return Ok(Self {
                            nt,
                            nx: gx.max(1),
                            ny: gy.max(1),
                            nz: gz.max(1),
                            nc: 1,
                            axis_order,
                        });
                    }
                }
                if width % 3 == 0 {
                    Ok(Self {
                        nt,
                        nx: width / 3,
                        ny: 1,
                        nz: 1,
                        nc: 3,
                        axis_order,
                    })
                } else {
                    Ok(Self {
                        nt,
                        nx: width,
                        ny: 1,
                        nz: 1,
                        nc: 1,
                        axis_order: SpatialAxisOrder::FlatTCellC,
                    })
                }
            }
            1 => Ok(Self {
                nt,
                nx: 1,
                ny: 1,
                nz: 1,
                nc: 1,
                axis_order: SpatialAxisOrder::LegacyTXYZC,
            }),
            other => Err(ApiError::bad_request(format!(
                "unsupported trajectory tensor rank {other}; expected 1D..5D"
            ))),
        }
    }
}

fn select_primary_array<'a>(
    index: &'a ZarrStoreIndex,
    requested: Option<&str>,
) -> Result<&'a ZarrArrayMeta, ApiError> {
    let primary = find_primary_array(&index.arrays, requested)?;
    let schema = lookup_attr_value(primary, index, &["provenance"])
        .and_then(|provenance| provenance.get("schema_version"))
        .and_then(Value::as_str);
    if schema == Some("fullmag.nonlinear_spin_wave_orbit.v1") {
        return Err(ApiError::bad_request(
            "Nonlinear spin-wave orbit data requires FEM mesh-aware analysis; regular-grid trajectory analysis is unavailable.",
        ));
    }
    Ok(primary)
}

fn find_primary_array<'a>(
    arrays: &'a [ZarrArrayMeta],
    requested: Option<&str>,
) -> Result<&'a ZarrArrayMeta, ApiError> {
    if let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = arrays.iter().find(|a| a.name == req || a.rel_prefix == req) {
            return Ok(found);
        }
        // Also allow matching by suffix (e.g. "m_t" matching "group/m_t").
        if let Some(found) = arrays.iter().find(|a| a.name.ends_with(&format!("/{req}"))) {
            return Ok(found);
        }
        return Err(ApiError::not_found(format!(
            "array '{req}' not found; available arrays: {}",
            arrays
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }

    let preferred_names = ["m_t", "m", "magnetization", "fields/m"];
    for pref in preferred_names {
        if let Some(found) = arrays
            .iter()
            .find(|a| a.name == pref || a.name.ends_with(&format!("/{pref}")))
        {
            return Ok(found);
        }
    }
    if let Some(found) = arrays
        .iter()
        .filter(|a| !is_aux_array_name(&a.name))
        .max_by_key(|a| (a.shape.len(), a.logical_size_bytes()))
    {
        return Ok(found);
    }
    arrays
        .first()
        .ok_or_else(|| ApiError::bad_request("store contains no arrays"))
}

fn is_aux_array_name(name: &str) -> bool {
    let tail = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    matches!(
        tail.as_str(),
        "time_s" | "t" | "time" | "times" | "coords" | "x" | "y" | "z" | "positions" | "mean_m" | "table"
    )
}

fn lookup_attr_value<'a>(
    array: &'a ZarrArrayMeta,
    index: &'a ZarrStoreIndex,
    keys: &[&str],
) -> Option<&'a Value> {
    for &key in keys {
        if let Some(val) = array.attrs.get(key) {
            return Some(val);
        }
    }
    // Walk parent groups up to root.
    let mut prefix = array.rel_prefix.as_str();
    while let Some((parent, _)) = prefix.rsplit_once('/') {
        if let Some(attrs) = index.group_attrs.get(parent) {
            for &key in keys {
                if let Some(val) = attrs.get(key) {
                    return Some(val);
                }
            }
        }
        prefix = parent;
    }
    for &key in keys {
        if let Some(val) = index.root_attrs.get(key) {
            return Some(val);
        }
    }
    None
}

fn resolve_grid_hint_from_zarr(
    array: &ZarrArrayMeta,
    index: &ZarrStoreIndex,
    source: &mut ZarrSource,
) -> Option<[usize; 3]> {
    let parse_u3 = |val: Option<&Value>| -> Option<[usize; 3]> {
        let arr = val?.as_array()?;
        if arr.len() >= 3 {
            Some([
                arr[0].as_u64()? as usize,
                arr[1].as_u64()? as usize,
                arr[2].as_u64()? as usize,
            ])
        } else {
            None
        }
    };
    if let Some(g) = parse_u3(lookup_attr_value(
        array,
        index,
        &["grid_shape", "spatial_shape", "grid_cells"],
    )) {
        return Some(g);
    }
    if let Some(layout_val) = lookup_attr_value(array, index, &["layout"]) {
        if let Some(g) =
            parse_u3(layout_val.get("grid_cells")).or_else(|| parse_u3(layout_val.get("common_cells")))
        {
            return Some(g);
        }
    }
    // Check sibling `manifest.json` or `stage.json` inside Fullmag ZarrAutosaveWriter stores.
    let mut prefix = array.rel_prefix.as_str();
    loop {
        for cand in ["manifest.json", "stage.json"] {
            let rel = if prefix.is_empty() {
                cand.to_string()
            } else {
                format!("{prefix}/{cand}")
            };
            if let Ok(Some(doc)) = source.read_json_optional(&rel) {
                if let Some(g) = parse_u3(doc.pointer("/layout/grid_cells"))
                    .or_else(|| parse_u3(doc.pointer("/provenance/layout/grid_cells")))
                    .or_else(|| parse_u3(doc.get("grid_cells")))
                {
                    return Some(g);
                }
            }
        }
        match prefix.rsplit_once('/') {
            Some((parent, _)) => prefix = parent,
            None => break,
        }
    }
    None
}

fn resolve_cell_size_m(
    array: &ZarrArrayMeta,
    index: &ZarrStoreIndex,
    fallback: [f64; 3],
) -> [f64; 3] {
    if let Some(arr) = lookup_attr_value(
        array,
        index,
        &["cell_size_m", "cell_size", "dx_dy_dz_m", "grid_spacing_m", "spacing_m"],
    )
    .and_then(Value::as_array)
    {
        if arr.len() >= 3 {
            if let (Some(dx), Some(dy), Some(dz)) = (arr[0].as_f64(), arr[1].as_f64(), arr[2].as_f64()) {
                if dx > 0.0 && dy > 0.0 && dz > 0.0 {
                    return [dx, dy, dz];
                }
            }
        }
    }
    if let Some(layout_val) = lookup_attr_value(array, index, &["layout"]) {
        if let Some(arr) = layout_val.get("cell_size").and_then(Value::as_array) {
            if arr.len() >= 3 {
                if let (Some(dx), Some(dy), Some(dz)) =
                    (arr[0].as_f64(), arr[1].as_f64(), arr[2].as_f64())
                {
                    if dx > 0.0 && dy > 0.0 && dz > 0.0 {
                        return [dx, dy, dz];
                    }
                }
            }
        }
    }
    let dx = lookup_attr_value(array, index, &["dx_m", "dx", "Dx"])
        .and_then(Value::as_f64)
        .filter(|&v| v > 0.0)
        .unwrap_or(fallback[0]);
    let dy = lookup_attr_value(array, index, &["dy_m", "dy", "Dy"])
        .and_then(Value::as_f64)
        .filter(|&v| v > 0.0)
        .unwrap_or(fallback[1]);
    let dz = lookup_attr_value(array, index, &["dz_m", "dz", "Dz"])
        .and_then(Value::as_f64)
        .filter(|&v| v > 0.0)
        .unwrap_or(fallback[2]);
    [dx, dy, dz]
}

fn positive_dt(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|v| v.is_finite() && *v > 0.0)
}

fn resolve_dt_attr(array: &ZarrArrayMeta, index: &ZarrStoreIndex) -> Option<f64> {
    positive_dt(lookup_attr_value(
        array,
        index,
        &["dt_s", "dt", "time_step_s", "sampling_dt_s", "delta_t_s", "t_sampl", "t_sample"],
    ))
}

fn stage_field_path(array: &ZarrArrayMeta) -> Option<(&str, &str)> {
    let (stage, quantity) = array.rel_prefix.rsplit_once("/fields/")?;
    (!quantity.is_empty() && !quantity.contains('/')).then_some((stage, quantity))
}

fn autosave_field_interval(doc: &Value, stage: &str, quantity: &str) -> Option<f64> {
    let stage_policy = doc.get("stages").and_then(Value::as_array).and_then(|stages| {
        stages.iter().find(|entry| {
            let id = entry.get("stage_id").or_else(|| entry.get("id")).and_then(Value::as_str);
            let name = stage.rsplit('/').next().unwrap_or(stage);
            id.is_some_and(|id| name == id || name.get(10..) == Some(id))
        })
    });
    let policy = stage_policy.unwrap_or(doc);
    let autosave = policy.get("autosave")
        .or_else(|| policy.pointer("/sampling/stage_autosave"))?;
    let Some(fields) = autosave.get("fields") else {
        return positive_dt(autosave.get("every_seconds").or_else(|| autosave.get("interval_s")));
    };
    let field = fields.as_array()?.iter()
        .find(|f| f.get("quantity").and_then(Value::as_str) == Some(quantity))?;
    positive_dt(field.get("every_seconds").or_else(|| field.get("interval_s")).or_else(|| field.pointer("/schedule/interval_s")))
}

fn declared_zarr_dt(
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
) -> Option<f64> {
    resolve_dt_attr(primary, index).or_else(|| {
        let (stage, quantity) = stage_field_path(primary)?;
        let stage_manifest = source.read_json_optional(&format!("{stage}/manifest.json")).ok().flatten();
        if let Some(dt) = stage_manifest.as_ref().and_then(|doc| {
            positive_dt(doc.get("dt_s")).or_else(|| autosave_field_interval(doc, stage, quantity))
        }) {
            return Some(dt);
        }
        let manifest = source.read_json_optional("fullmag-run.json").ok().flatten().or_else(|| {
            let ZarrSource::Dir(root) = source else { return None };
            let path = root.parent()?.join("fullmag-run.json");
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || meta.len() > 1024 * 1024 {
                return None;
            }
            serde_json::from_slice(&fs::read(path).ok()?).ok()
        })?;
        autosave_field_interval(&manifest, stage, quantity)
    })
}

fn merged_zarr_attrs(primary: &ZarrArrayMeta, index: &ZarrStoreIndex) -> Map<String, Value> {
    let mut merged = index.root_attrs.clone();
    for (k, v) in &primary.attrs {
        merged.insert(k.clone(), v.clone());
    }
    merged
}

fn resolve_absorber_cells_attr(array: &ZarrArrayMeta, index: &ZarrStoreIndex) -> Option<usize> {
    lookup_attr_value(
        array,
        index,
        &["absorber_cells", "absorber_margin", "abc_cells"],
    )
    .and_then(Value::as_u64)
    .map(|v| v as usize)
}

fn parse_samples_csv_times(bytes: &[u8], expected_nt: usize) -> Option<Vec<f64>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = lines.next()?;
    let cols: Vec<&str> = header.split(',').map(str::trim).collect();
    let time_col = cols
        .iter()
        .position(|&c| matches!(c, "time" | "time_s" | "t" | "t_s"))?;
    let mut times = Vec::with_capacity(expected_nt);
    for line in lines {
        let parts: Vec<&str> = line.split(',').collect();
        if let Some(raw) = parts.get(time_col) {
            if let Ok(v) = raw.trim().parse::<f64>() {
                if v.is_finite() {
                    times.push(v);
                }
            }
        }
    }
    if times.len() == expected_nt {
        Some(times)
    } else {
        None
    }
}

fn read_small_local_json(path: &Path) -> Option<Value> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn run_manifest_near_trajectory(path: &Path) -> Option<Value> {
    if path.is_dir() {
        if let Some(doc) = read_small_local_json(&path.join("fullmag-run.json")) {
            return Some(doc);
        }
    }
    read_small_local_json(&path.parent()?.join("fullmag-run.json"))
}

fn zarr_fem_magnetization(
    path: &Path,
    source: &mut ZarrSource,
    primary: &ZarrArrayMeta,
    index: &ZarrStoreIndex,
) -> bool {
    let compatible = matches!(primary.shape.as_slice(), [_, width] if *width > 0 && width % 3 == 0)
        || matches!(primary.shape.as_slice(), [_, _, 3]);
    if !compatible || !matches!(primary.name.rsplit('/').next(), Some("m" | "m_t" | "magnetization")) {
        return false;
    }
    // Layout and target membership must refer to the same versioned document.
    if let Some(domains) = target_scope::read_zarr_target_domains(source, primary) {
        let disc = &domains.doc.discretization;
        if disc.eq_ignore_ascii_case("fem") {
            return true;
        }
        if disc.to_ascii_lowercase().starts_with("fdm") {
            return false;
        }
    }
    let provenance = lookup_attr_value(primary, index, &["provenance"]);
    let execution = provenance.and_then(|doc| {
        doc.pointer("/execution_resolution/resolved_execution/backend")
            .or_else(|| doc.get("execution_engine"))
    });
    let backend = execution.or_else(|| lookup_attr_value(primary, index, &["backend"]))
        .and_then(Value::as_str);
    if let Some(backend) = backend {
        return backend.to_ascii_lowercase().starts_with("fem");
    }
    if let Some(doc) = run_manifest_near_trajectory(path) {
        if let Some(backend) = doc.pointer("/resolved/backend").and_then(Value::as_str) {
            return backend.eq_ignore_ascii_case("fem");
        }
    }
    let has_fdm_grid_attrs = lookup_attr_value(
        primary,
        index,
        &["grid_cells", "grid_shape", "spatial_shape"],
    )
    .is_some()
        || lookup_attr_value(primary, index, &["layout"]).is_some_and(|l| {
            l.get("grid_cells").is_some() || l.get("common_cells").is_some()
        });
    // A standalone store may carry its own solver mesh but no run manifest.
    stage_field_path(primary).is_some_and(|(stage, _)| path.join(stage).join("fem_mesh.json").is_file())
        || (!has_fdm_grid_attrs && lookup_attr_value(primary, index, &["topology_fingerprint"]).is_some())
        || path.join("fem_mesh.json").is_file()
        || path.join("mesh/fem_mesh.json").is_file()
        || path.parent().is_some_and(|dir| {
            dir.join("fem_mesh.json").is_file() || dir.join("mesh/fem_mesh.json").is_file()
        })
}

/// A live results bundle can contain several solver attempts with identical
/// field lengths. Only the manifest owning this particular store can supply
/// its missing grid. Never infer dimensions from the cell count or FFT padding.
fn bundled_fdm_grid(
    source: &ZarrSource,
    primary: &ZarrArrayMeta,
    index: &ZarrStoreIndex,
) -> Option<([usize; 3], [f64; 3])> {
    let ZarrSource::Dir(root) = source else { return None };
    let [_, width] = primary.shape.as_slice() else { return None };
    let (stage, "m") = stage_field_path(primary)? else { return None };
    if lookup_attr_value(primary, index, &["scope"]).is_some_and(|v| v != "full")
        || lookup_attr_value(primary, index, &["component_count"]).is_some_and(|v| v != 3)
    {
        return None;
    }
    let (store, _) = stage.rsplit_once("/stages/")?;
    let store = Path::new(store);
    let name = store.file_name()?.to_str()?;
    let mut owner = root.clone();
    for component in store.parent()?.components() {
        let std::path::Component::Normal(dir) = component else { return None };
        owner.push(dir);
        if !fs::symlink_metadata(&owner).ok()?.is_dir() {
            return None;
        }
    }
    let manifest = read_small_local_json(&owner.join("fullmag-run.json"))?;
    let outputs = manifest.get("outputs")?.as_array()?;
    let declares = |kind: &str, path: &str| {
        outputs.iter().any(|entry| entry["kind"] == kind && entry["path"] == path)
    };
    if manifest.get("schema")? != "fullmag.run_manifest.v1"
        || manifest.pointer("/resolved/backend")? != "fdm"
        || !declares("zarr_store", name)
        || !declares("field", "solver/m_final.json")
        || !fs::symlink_metadata(owner.join("solver")).ok()?.is_dir()
    {
        return None;
    }
    let field = read_small_local_json(&owner.join("solver/m_final.json"))?;
    if let Some(hash) = lookup_attr_value(primary, index, &["provenance"])
        .and_then(|v| v.get("source_hash"))
    {
        if field.pointer("/provenance/source_hash")? != hash {
            return None;
        }
    }
    let layout = field.get("layout")?;
    let grid: [usize; 3] = serde_json::from_value(layout.get("grid_cells")?.clone()).ok()?;
    let spacing: [f64; 3] = serde_json::from_value(layout.get("cell_size")?.clone()).ok()?;
    (layout.get("backend")? == "fdm"
        && !grid.contains(&0)
        && grid.into_iter().try_fold(3usize, usize::checked_mul) == Some(*width)
        && spacing.iter().all(|d| d.is_finite() && *d > 0.0))
        .then_some((grid, spacing))
}

struct ResolvedZarrLayout {
    layout: SpatialLayout,
    fem_nodal: bool,
    cell_size_m: [f64; 3],
}

fn resolve_zarr_spatial_layout(
    path: &Path,
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
) -> Result<ResolvedZarrLayout, ApiError> {
    if zarr_fem_magnetization(path, source, primary, index) {
        let legacy_component_major = stage_field_path(primary).is_some()
            && matches!(primary.shape.as_slice(), [_, _]);
        let component_major = lookup_attr_value(primary, index, &["storage_layout"])
            .and_then(Value::as_str)
            .map_or(legacy_component_major, |layout| layout == "soa_component_major");
        let layout = SpatialLayout {
            nt: primary.shape[0],
            nx: if primary.shape.len() == 2 { primary.shape[1] / 3 } else { primary.shape[1] },
            ny: 1,
            nz: 1,
            nc: 3,
            axis_order: if component_major {
                SpatialAxisOrder::FullmagSoaTCCell
            } else {
                SpatialAxisOrder::FlatTCellC
            },
        };
        return Ok(ResolvedZarrLayout {
            layout,
            fem_nodal: true,
            cell_size_m: resolve_cell_size_m(primary, index, DEFAULT_CELL_SIZE_M),
        });
    }
    let mut grid_hint = resolve_grid_hint_from_zarr(primary, index, source);
    let mut spacing = DEFAULT_CELL_SIZE_M;
    if grid_hint.is_none() {
        if let Some((grid, cell_size)) = bundled_fdm_grid(source, primary, index) {
            grid_hint = Some(grid);
            spacing = cell_size;
        }
    }
    let attrs = merged_zarr_attrs(primary, index);
    Ok(ResolvedZarrLayout {
        layout: SpatialLayout::from_shape_attrs_and_hint(&primary.shape, &attrs, grid_hint)?,
        fem_nodal: false,
        cell_size_m: resolve_cell_size_m(primary, index, spacing),
    })
}

struct FemModeSupport {
    array_name: String,
    topology_fingerprint: Option<String>,
    magnetic_mask: Option<Vec<bool>>,
    mesh: Option<RunScopedFemMesh>,
}

fn fem_mesh_matches_fingerprint(
    mesh: &fullmag_runner::FemMeshPayload,
    binary_fingerprint: &str,
    expected: &str,
) -> bool {
    binary_fingerprint == expected
        || fullmag_ir::fem_mesh_topology_fingerprint_v2_with_geometry(
            &mesh.nodes, &mesh.cells, &mesh.element_markers, &mesh.facets,
            &mesh.boundary_markers, &mesh.periodic_boundary_pairs, &mesh.periodic_node_pairs,
            mesh.quadratic_geometry.as_ref(),
        ) == expected
}

fn read_fem_plan_mesh_with_source_fingerprint(root: &Path, fingerprint: &str) -> Option<RunScopedFemMesh> {
    let path = root.join("metadata.json");
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file()
        || metadata.len() > crate::router_v2::handlers::data::fields::MAX_CAS_FEM_MESH_JSON_BYTES
    {
        return None;
    }
    let doc: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let plan = crate::shared_json::SharedJson::from(doc).execution_plan()?;
    let fullmag_ir::BackendPlanIR::Fem(fem) = &plan.backend_plan else { return None };
    // Final magnetization records the solver's raw (periodic v6) mesh. FMVP and
    // FMMT bind the normalized display mesh using the mixed topology v3 digest.
    if fem.mesh.topology_fingerprint_v6() != fingerprint {
        return None;
    }
    let payload = fullmag_runner::FemMeshPayload::from(fem);
    let topology_fingerprint = fullmag_runner::fem_mesh_topology_fingerprint(&payload);
    Some(RunScopedFemMesh { payload, mesh_revision: 1, topology_fingerprint })
}

fn linked_trajectory_attempt(path: &Path, submit_store_root: Option<&Path>) -> Option<PathBuf> {
    let store_runs = fs::canonicalize(submit_store_root?.join("runs")).ok()?;
    let publication = read_small_local_json(&path.parent()?.join("run.json"))?;
    if publication.get("schema").and_then(Value::as_str) != Some("fullmag.accepted_project_output.v1") {
        return None;
    }
    let attempt = PathBuf::from(publication.get("attempt_receipt_directory")?.as_str()?);
    if !attempt.is_absolute() {
        return None;
    }
    let attempt = fs::canonicalize(attempt).ok()?;
    (attempt.is_dir() && attempt != store_runs && attempt.starts_with(store_runs)).then_some(attempt)
}

fn read_fem_mode_support(
    path: &Path,
    array_name: Option<&str>,
    linked_attempt: Option<&Path>,
) -> Result<FemModeSupport, ApiError> {
    let format = detect_trajectory_format(path)?;
    let mut source = match format {
        TrajectoryFormat::Hdf5 => return Err(ApiError::bad_request("FEM mode requires a Zarr trajectory")),
        TrajectoryFormat::ZarrZip => ZarrSource::open_zip(path)?,
        _ => ZarrSource::open_dir(path),
    };
    let index = index_zarr_store(&mut source, format)?;
    let primary = select_primary_array(&index, array_name)?;
    if !zarr_fem_magnetization(path, &mut source, primary, &index) {
        return Err(ApiError::bad_request("FEM mode requires a nodal magnetization trajectory"));
    }
    let mut expected = lookup_attr_value(primary, &index, &["topology_fingerprint"])
        .and_then(Value::as_str).map(str::to_owned);
    let mut magnetic_mask = None;
    let mut mesh = None;
    let mut roots = vec![(path.to_path_buf(), true)];
    if let Some(parent) = path.parent() {
        let manifest_owns_store = run_manifest_near_trajectory(path)
            .and_then(|doc| doc.get("outputs").and_then(Value::as_array).cloned())
            .is_some_and(|outputs| outputs.iter().any(|entry| {
                entry.get("path").and_then(Value::as_str).map(Path::new) == path.file_name().map(Path::new)
            }));
        if manifest_owns_store || stage_field_path(primary).is_some() {
            if let Some(doc) = read_small_local_json(&parent.join("solver/m_final.json")) {
                let final_fingerprint = doc.pointer("/layout/topology_fingerprint").and_then(Value::as_str);
                let final_layout_matches = doc.pointer("/layout/n_nodes").and_then(Value::as_u64)
                    .is_some_and(|n| Some(n as usize) == primary.shape[1..].iter().try_fold(1usize, |a, b| a.checked_mul(*b)).map(|width| width / 3))
                    && final_fingerprint.is_some()
                    && expected.as_deref().is_none_or(|fingerprint| final_fingerprint == Some(fingerprint));
                if final_layout_matches {
                    expected = final_fingerprint.map(str::to_owned);
                    magnetic_mask = doc.pointer("/layout/field_semantics/active_node_mask")
                        .and_then(Value::as_array)
                        .and_then(|items| items.iter().map(Value::as_bool).collect());
                }
            }
        }
        roots.push((parent.to_path_buf(), manifest_owns_store));
        roots.push((parent.join("artifacts"), manifest_owns_store));
    }
    if let Some(attempt) = linked_attempt {
        // This reference crosses the output directory boundary, so it always
        // requires a topology fingerprint from the selected trajectory or its final state.
        roots.push((attempt.to_path_buf(), false));
    }
    let mesh_member = stage_field_path(primary).map(|(stage, _)| format!("{stage}/fem_mesh.json"));
    for member in mesh_member.as_deref().into_iter().chain(["fem_mesh.json"]) {
        let Ok(Some(bytes)) = source.read_optional_bytes(member) else { continue };
        if let Ok(payload) = serde_json::from_slice::<fullmag_runner::FemMeshPayload>(&bytes) {
            let fingerprint = fullmag_runner::fem_mesh_topology_fingerprint(&payload);
            if expected.as_deref().is_none_or(|value| fem_mesh_matches_fingerprint(&payload, &fingerprint, value)) {
                mesh = Some(RunScopedFemMesh { payload, mesh_revision: 1, topology_fingerprint: fingerprint });
                break;
            }
        }
    }
    for (root, owns) in roots {
        if mesh.is_some() || (!owns && expected.is_none()) || !root.is_dir() {
            continue;
        }
        if let Some(candidate) = load_run_scoped_fem_mesh(&root)? {
            if expected.as_deref().is_none_or(|fingerprint| {
                fem_mesh_matches_fingerprint(&candidate.payload, &candidate.topology_fingerprint, fingerprint)
            }) {
                mesh = Some(candidate);
            }
        }
        if mesh.is_none() {
            mesh = expected.as_deref().and_then(|fingerprint| {
                read_fem_plan_mesh_with_source_fingerprint(&root, fingerprint)
            });
        }
    }
    Ok(FemModeSupport {
        array_name: primary.name.clone(),
        topology_fingerprint: expected,
        magnetic_mask,
        mesh,
    })
}

fn magnetic_fem_mode_values(
    mesh: &RunScopedFemMesh,
    magnetic_mask: Option<&[bool]>,
    mode: &TrajectoryModeVolume3D,
) -> Result<(Vec<u32>, Vec<f64>), ApiError> {
    magnetic_fem_mode_values_for_nodes(mesh, magnetic_mask, None, mode)
}

fn magnetic_fem_mode_values_for_nodes(
    mesh: &RunScopedFemMesh,
    magnetic_mask: Option<&[bool]>,
    active_nodes_override: Option<&[usize]>,
    mode: &TrajectoryModeVolume3D,
) -> Result<(Vec<u32>, Vec<f64>), ApiError> {
    let full_count = mesh.payload.nodes.len();
    let mut magnetic = magnetic_node_index_set(&mesh.payload);
    if let Some(mask) = magnetic_mask {
        if mask.len() != full_count {
            return Err(ApiError::conflict("FEM magnetic mask does not match the mesh node count"));
        }
        let from_mask: BTreeSet<_> = (0..full_count).filter(|&node| mask[node]).collect();
        if !magnetic.is_empty() && from_mask != magnetic {
            return Err(ApiError::conflict("FEM magnetic mask disagrees with the saved topology"));
        }
        magnetic = from_mask;
    }
    if magnetic.is_empty() && mesh.payload.element_markers.is_empty() {
        magnetic.extend(0..full_count);
    }
    if let Some(override_nodes) = active_nodes_override {
        let mut selected = BTreeSet::new();
        for &nid in override_nodes {
            if nid >= full_count {
                return Err(ApiError::conflict(
                    "FEM target active node index exceeds mesh node count",
                ));
            }
            selected.insert(nid);
        }
        if selected.is_empty() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "FEM target scope produced zero active nodes for mode export.",
            ));
        }
        magnetic = selected;
    }
    let full_domain = mode.nx == full_count;
    let magnetic_prefix = magnetic.len() == mode.nx && magnetic.iter().copied().eq(0..mode.nx);
    let scalar_count = mode.nx.checked_mul(3).unwrap_or(0);
    if magnetic.is_empty() || magnetic.last().is_some_and(|&index| index >= full_count)
        || !(full_domain || magnetic_prefix) || mode.ny != 1 || mode.nz != 1
        || mode.components != ["mx", "my", "mz"]
        || mode.re.len() != scalar_count || mode.im.len() != scalar_count
    {
        return Err(ApiError::conflict("FEM mode values do not match the canonical node layout"));
    }
    let mut indices = Vec::with_capacity(magnetic.len());
    let mut values = Vec::with_capacity(magnetic.len() * 6);
    // Autosave uses canonical node ordinals within each component block. Periodic
    // core classes constrain the solve but are never used as trajectory row indices.
    for index in magnetic {
        indices.push(u32::try_from(index).map_err(|_| ApiError::conflict("FEM node index exceeds FMVP capacity"))?);
        for i in index * 3..index * 3 + 3 {
            values.extend([mode.re[i], mode.im[i]]);
        }
    }
    Ok((indices, values))
}

#[allow(dead_code)]
fn encode_fem_mode(
    mesh: &RunScopedFemMesh,
    magnetic_mask: Option<&[bool]>,
    mode: &TrajectoryModeVolume3D,
) -> Result<Vec<u8>, ApiError> {
    encode_fem_mode_for_nodes(mesh, magnetic_mask, None, mode)
}

fn encode_fem_mode_for_nodes(
    mesh: &RunScopedFemMesh,
    magnetic_mask: Option<&[bool]>,
    active_nodes_override: Option<&[usize]>,
    mode: &TrajectoryModeVolume3D,
) -> Result<Vec<u8>, ApiError> {
    let (indices, values) =
        magnetic_fem_mode_values_for_nodes(mesh, magnetic_mask, active_nodes_override, mode)?;
    let topology = crate::field_store::serialize_fem_mesh_topology_binary_v2(&mesh.payload)
        .map_err(ApiError::unprocessable)?;
    let domain = mesh.payload.generation_id.as_deref().unwrap_or(&mesh.topology_fingerprint);
    let field = serialize_analysis_field_vector_binary_for_run_mesh(
        domain, Some(mesh), "trajectory/mode", 6,
        [u32::try_from(indices.len()).map_err(|_| ApiError::conflict("FEM mode is too large"))?, 1, 1],
        &values, Some(&indices),
    )?;
    let size = u32::try_from(topology.len()).map_err(|_| ApiError::conflict("FEM mesh is too large"))?;
    let mut payload = Vec::with_capacity(4 + topology.len() + field.bytes.len());
    payload.extend_from_slice(&size.to_le_bytes());
    payload.extend(topology);
    payload.extend(field.bytes);
    Ok(payload)
}

const TIME_NAMES: [&str; 4] = ["time_s", "t", "times", "time"];
const ASSUMED_SAMPLING: &str = "assumed_1ps";

fn parse_continuous_index_jsonl_times(
    bytes: &[u8],
    primary: &ZarrArrayMeta,
) -> Option<Vec<f64>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let nt = primary.shape[0];
    let mut times = vec![None; nt];
    let mut legacy_times = Vec::new();
    let prefix = format!("{}/", primary.rel_prefix);
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).ok()?;
        if let Some(payload) = entry.get("payload_ref").and_then(Value::as_str) {
            let Some(row) = payload.strip_prefix(&prefix).and_then(|row| row.parse::<usize>().ok()) else {
                continue;
            };
            let Some(slot) = times.get_mut(row) else { continue };
            let coordinate = entry.get("coordinate")?;
            if coordinate.get("kind").and_then(Value::as_str) != Some("physical_time") || slot.is_some() {
                return None;
            }
            *slot = Some(coordinate.get("time_s")?.as_f64()?);
        } else if let Some(time) = TIME_NAMES.iter().find_map(|name| entry.get(*name)?.as_f64()) {
            legacy_times.push(time);
        }
    }
    if times.iter().any(Option::is_some) {
        times.into_iter().collect()
    } else {
        (legacy_times.len() == nt && stage_field_path(primary).is_none()).then_some(legacy_times)
    }
}

fn read_stage_table_axis(
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
) -> Result<Option<Vec<f64>>, ApiError> {
    let Some((stage, _)) = stage_field_path(primary) else { return Ok(None) };
    let nt = primary.shape[0];
    let path = format!("{stage}/table");
    let Some(table) = index.arrays.iter().find(|a| a.rel_prefix == path) else { return Ok(None) };
    let [rows, width] = table.shape.as_slice() else { return Ok(None) };
    if *rows != nt || *width == 0 { return Ok(None); }
    let columns = ["quantities", "table_quantities_json", "table_quantities", "columns"]
        .iter().find_map(|key| table.attrs.get(*key))
        .cloned()
        .or_else(|| source.read_json_optional(&format!("{stage}/table_quantities_json")).ok().flatten())
        .or_else(|| source.read_json_optional(&format!("{stage}/table_quantities_json.json")).ok().flatten());
    let column = match columns {
        Some(columns) => {
            let columns = if let Some(text) = columns.as_str() {
                serde_json::from_str(text).ok()
            } else {
                Some(columns)
            };
            let Some(column) = columns.as_ref().and_then(Value::as_array).and_then(|names| {
                names.iter().position(|name| {
                    name.as_str().is_some_and(|name| {
                        TIME_NAMES.iter().any(|key| name.trim().eq_ignore_ascii_case(key))
                    })
                })
            }) else { return Ok(None) };
            column
        }
        None => 0,
    };
    if column >= *width { return Ok(None); }

    let mut reader = ZarrChunkReader::new(source, table);
    let [chunk_rows, chunk_cols] = [table.chunks[0], table.chunks[1]];
    let mut times = Vec::with_capacity(nt);
    for row in 0..nt {
        let chunk = reader.load_chunk(&[row / chunk_rows, column / chunk_cols])?;
        times.push(chunk[(row % chunk_rows) * chunk_cols + column % chunk_cols]);
    }
    Ok(Some(times))
}

struct ZarrTimeAxis {
    times: Vec<f64>,
    dt_s: f64,
    uniform: bool,
    method: &'static str,
}

fn read_time_axis(
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
) -> Result<ZarrTimeAxis, ApiError> {
    let nt = primary.shape[0];
    let parent = primary.rel_prefix.rsplit_once('/').map_or("", |(parent, _)| parent);
    let stage = stage_field_path(primary).map(|(stage, _)| stage);
    let join = |group: &str, name: &str| {
        if group.is_empty() { name.to_owned() } else { format!("{group}/{name}") }
    };
    let declared_dt = declared_zarr_dt(source, index, primary);
    let measured = |times: Vec<f64>, method| {
        let (dt_s, uniform) = analyze_time_axis(&times, declared_dt);
        ZarrTimeAxis { times, dt_s, uniform, method }
    };

    if let Some(times) = primary.attrs.get("time_s").and_then(Value::as_array)
        .filter(|times| times.len() == nt)
        .and_then(|times| times.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
    {
        return Ok(measured(times, "field_time_attribute"));
    }
    for group in [Some(primary.rel_prefix.as_str()), Some(parent), stage, stage.is_none().then_some("")]
        .into_iter().flatten()
    {
        for name in TIME_NAMES {
            let path = join(group, name);
            if let Some(meta) = index.arrays.iter().find(|a| a.shape == [nt] && a.rel_prefix == path) {
                let times = ZarrChunkReader::new(source, meta).read_all_1d()?;
                return Ok(measured(times, "time_array"));
            }
        }
    }

    let sample_csv = primary.attrs.get("sample_index_file").and_then(Value::as_str)
        .filter(|name| Path::new(name).components().count() == 1
            && matches!(Path::new(name).components().next(), Some(Component::Normal(_))))
        .unwrap_or("samples.csv");
    for group in [Some(primary.rel_prefix.as_str()), Some(parent), stage].into_iter().flatten() {
        if let Ok(Some(bytes)) = source.read_optional_bytes(&join(group, sample_csv)) {
            if let Some(times) = parse_samples_csv_times(&bytes, nt) {
                return Ok(measured(times, "samples_csv"));
            }
        }
    }
    for group in [stage, Some("")].into_iter().flatten() {
        if let Ok(Some(bytes)) = source.read_optional_bytes(&join(group, "continuous/index.jsonl")) {
            if let Some(times) = parse_continuous_index_jsonl_times(&bytes, primary) {
                return Ok(measured(times, "continuous_index"));
            }
        }
    }
    if let Some(times) = read_stage_table_axis(source, index, primary)? {
        return Ok(measured(times, "stage_table"));
    }
    if let ZarrSource::Dir(root) = source {
        if stage.is_none() {
            for ancestor in root.ancestors().skip(1).take(2) {
                if let Ok(bytes) = fs::read(ancestor.join(sample_csv)) {
                    if let Some(times) = parse_samples_csv_times(&bytes, nt) {
                        return Ok(measured(times, "samples_csv"));
                    }
                }
                if let Ok(bytes) = fs::read(ancestor.join("continuous/index.jsonl")) {
                    if let Some(times) = parse_continuous_index_jsonl_times(&bytes, primary) {
                        return Ok(measured(times, "continuous_index"));
                    }
                }
            }
        }
    }

    let dt_s = declared_dt.unwrap_or(DEFAULT_DT_S);
    let method = if declared_dt.is_some() { "declared_interval" } else { ASSUMED_SAMPLING };
    let times = (0..nt).map(|i| i as f64 * dt_s).collect();
    Ok(ZarrTimeAxis { times, dt_s, uniform: true, method })
}

fn analyze_time_axis(times: &[f64], dt_attr: Option<f64>) -> (f64, bool) {
    if times.len() < 2 {
        return (dt_attr.unwrap_or(DEFAULT_DT_S), true);
    }
    let mut diffs = Vec::with_capacity(times.len() - 1);
    let mut strictly_increasing = true;
    for pair in times.windows(2) {
        let dt = pair[1] - pair[0];
        if dt.is_finite() && dt > 0.0 {
            diffs.push(dt);
        } else {
            strictly_increasing = false;
        }
    }
    if diffs.is_empty() {
        return (dt_attr.unwrap_or(DEFAULT_DT_S), false);
    }
    let mean_dt = diffs.iter().sum::<f64>() / diffs.len() as f64;
    let max_dev = diffs
        .iter()
        .map(|&d| (d - mean_dt).abs())
        .fold(0.0f64, f64::max);
    let uniform = strictly_increasing
        && diffs.len() == times.len() - 1
        && mean_dt.is_finite()
        && mean_dt > 0.0
        && max_dev <= mean_dt * 1.0e-3;
    // Always prefer the measured time_s axis step over a potentially stale dt_s attribute!
    (mean_dt, uniform)
}

fn compute_k_max(layout: SpatialLayout, cell_size_m: [f64; 3]) -> f64 {
    let mut min_dx = f64::INFINITY;
    if layout.nx > 1 && cell_size_m[0] > 0.0 {
        min_dx = min_dx.min(cell_size_m[0]);
    }
    if layout.ny > 1 && cell_size_m[1] > 0.0 {
        min_dx = min_dx.min(cell_size_m[1]);
    }
    if !min_dx.is_finite() {
        min_dx = cell_size_m[0].max(1.0e-12);
    }
    PI / min_dx
}

fn frame_mean_vector(frame: &[f64], layout: SpatialLayout) -> [f64; 3] {
    let cells = layout.nx * layout.ny * layout.nz;
    if cells == 0 || frame.is_empty() {
        return [0.0; 3];
    }
    let mut sum = [0.0f64; 3];
    for iz in 0..layout.nz {
        for iy in 0..layout.ny {
            for ix in 0..layout.nx {
                let v = layout.cell_vector(frame, ix, iy, iz);
                sum[0] += v[0];
                sum[1] += v[1];
                sum[2] += v[2];
            }
        }
    }
    let inv = 1.0 / (cells.max(1) as f64);
    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
}

// ============================================================================
// Inspection Entrypoint (Metadata-First < 50 ms)
// ============================================================================

pub(crate) fn inspect_trajectory_on_disk(
    path: &Path,
    array_name: Option<&str>,
) -> Result<TrajectoryInspectResponse, ApiError> {
    let format = detect_trajectory_format(path)?;
    match format {
        TrajectoryFormat::Hdf5 => inspect_hdf5_on_disk(path, array_name),
        TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 | TrajectoryFormat::ZarrZip => {
            let mut source = if format == TrajectoryFormat::ZarrZip {
                ZarrSource::open_zip(path)?
            } else {
                ZarrSource::open_dir(path)
            };
            let index = index_zarr_store(&mut source, format)?;
            let primary = select_primary_array(&index, array_name)?.clone();
            let ResolvedZarrLayout { layout, fem_nodal, cell_size_m } =
                resolve_zarr_spatial_layout(path, &mut source, &index, &primary)?;
            let ZarrTimeAxis { times, dt_s, uniform: uniform_sampling, method } =
                read_time_axis(&mut source, &index, &primary)?;
            let nyquist_hz = if dt_s > 0.0 { 0.5 / dt_s } else { 0.0 };
            let k_max_rad_per_m = if fem_nodal { 0.0 } else { compute_k_max(layout, cell_size_m) };

            // Build bounded time & mean_m preview (zero full-tensor load!).
            let total_elems: usize = primary.shape.iter().product();
            let estimated_full_bytes = (total_elems as u64).saturating_mul(8);
            let stride = if total_elems <= SMALL_TRAJECTORY_ELEMENTS && layout.nt <= 256 {
                1usize
            } else {
                layout.nt.div_ceil(MAX_PREVIEW_FRAMES - 1).max(1)
            };
            let mut preview_indices: Vec<usize> = (0..layout.nt).step_by(stride).collect();
            if let Some(last) = layout.nt.checked_sub(1) {
                if preview_indices.last().copied() != Some(last) {
                    preview_indices.push(last);
                }
            }
            let time_s_preview: Vec<f64> = preview_indices.iter().map(|&i| times[i]).collect();

            // Prefer precomputed `mean_m` [Nt, 3] if present for O(1) preview.
            let mut mean_x = Vec::with_capacity(preview_indices.len());
            let mut mean_y = Vec::with_capacity(preview_indices.len());
            let mut mean_z = Vec::with_capacity(preview_indices.len());
            if let Some(mean_meta) = index
                .arrays
                .iter()
                .find(|a| a.name == "mean_m" && a.shape == [layout.nt, 3])
                .cloned()
            {
                let mut reader = ZarrChunkReader::new(&mut source, &mean_meta);
                for &ti in &preview_indices {
                    let row = reader.read_time_frame(ti)?;
                    mean_x.push(row.first().copied().unwrap_or(0.0));
                    mean_y.push(row.get(1).copied().unwrap_or(0.0));
                    mean_z.push(row.get(2).copied().unwrap_or(0.0));
                }
            } else {
                let mut reader = ZarrChunkReader::new(&mut source, &primary);
                for &ti in &preview_indices {
                    let frame = reader.read_time_frame(ti)?;
                    let mean = frame_mean_vector(&frame, layout);
                    mean_x.push(mean[0]);
                    mean_y.push(mean[1]);
                    mean_z.push(mean[2]);
                }
            }

            let loaded_domains = target_scope::read_zarr_target_domains(&mut source, &primary);
            let simulation_provenance = target_scope::extract_simulation_provenance(
                path,
                &primary,
                &index,
                fem_nodal,
                loaded_domains.as_ref(),
            );
            let target_catalog = target_scope::build_target_catalog(
                path,
                &mut source,
                &index,
                &primary,
                layout,
                fem_nodal,
                cell_size_m,
                loaded_domains.as_ref(),
            );

            Ok(TrajectoryInspectResponse {
                format: index.format,
                path: path.to_string_lossy().into_owned(),
                selected_array: primary.name,
                arrays: index.arrays.iter().map(ZarrArrayMeta::info).collect(),
                dt_s,
                time_sampling_method: Some(method.to_owned()),
                uniform_sampling,
                nyquist_hz,
                k_max_rad_per_m,
                cell_size_m,
                time_s_preview,
                mean_m_preview: [mean_x, mean_y, mean_z],
                grid_shape: [layout.nx, layout.ny, layout.nz],
                total_frames: layout.nt,
                axis_order: if fem_nodal { "fem_nodal" } else { layout.axis_order_label() }.to_string(),
                estimated_full_bytes,
                device_info: cached_postprocess_device_info(),
                target_catalog: Some(target_catalog),
                simulation_provenance: Some(simulation_provenance),
            })
        }
    }
}

fn pack_frame_vectors_zyx(
    frame: &[f64],
    layout: SpatialLayout,
    cell_size_m: [f64; 3],
    max_cells: Option<usize>,
) -> ([usize; 3], [f64; 3], Vec<f32>) {
    let cap = max_cells
        .unwrap_or(DEFAULT_MAX_FRAME_CELLS)
        .clamp(1, 2_097_152);
    let mut stride = [1usize, 1usize, 1usize];
    let out_dim = |n: usize, s: usize| n.div_ceil(s).max(1);
    while out_dim(layout.nx, stride[0])
        .saturating_mul(out_dim(layout.ny, stride[1]))
        .saturating_mul(out_dim(layout.nz, stride[2]))
        > cap
    {
        let ox = out_dim(layout.nx, stride[0]);
        let oy = out_dim(layout.ny, stride[1]);
        let oz = out_dim(layout.nz, stride[2]);
        if ox >= oy && ox >= oz && ox > 1 {
            stride[0] *= 2;
        } else if oy >= ox && oy >= oz && oy > 1 {
            stride[1] *= 2;
        } else if oz > 1 {
            stride[2] *= 2;
        } else {
            break;
        }
    }

    let out_nx = out_dim(layout.nx, stride[0]);
    let out_ny = out_dim(layout.ny, stride[1]);
    let out_nz = out_dim(layout.nz, stride[2]);
    let mut vectors = vec![0.0f32; out_nx * out_ny * out_nz * 3];

    for oz in 0..out_nz {
        let iz = (oz * stride[2]).min(layout.nz.saturating_sub(1));
        for oy in 0..out_ny {
            let iy = (oy * stride[1]).min(layout.ny.saturating_sub(1));
            for ox in 0..out_nx {
                let ix = (ox * stride[0]).min(layout.nx.saturating_sub(1));
                let v = layout.cell_vector(frame, ix, iy, iz);
                let dst_base = ((oz * out_ny + oy) * out_nx + ox) * 3;
                vectors[dst_base] = v[0] as f32;
                vectors[dst_base + 1] = v[1] as f32;
                vectors[dst_base + 2] = v[2] as f32;
            }
        }
    }

    let scaled_cell = [
        cell_size_m[0] * stride[0] as f64,
        cell_size_m[1] * stride[1] as f64,
        cell_size_m[2] * stride[2] as f64,
    ];
    ([out_nx, out_ny, out_nz], scaled_cell, vectors)
}

pub(crate) fn read_trajectory_frame_on_disk(
    path: &Path,
    array_name: Option<&str>,
    frame_index: usize,
    max_cells: Option<usize>,
) -> Result<TrajectoryFrameResponse, ApiError> {
    let format = detect_trajectory_format(path)?;
    match format {
        TrajectoryFormat::Hdf5 => read_hdf5_frame_on_disk(path, array_name, frame_index, max_cells),
        TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 | TrajectoryFormat::ZarrZip => {
            let mut source = if format == TrajectoryFormat::ZarrZip {
                ZarrSource::open_zip(path)?
            } else {
                ZarrSource::open_dir(path)
            };
            let index = index_zarr_store(&mut source, format)?;
            let primary = select_primary_array(&index, array_name)?.clone();
            let ResolvedZarrLayout { layout, cell_size_m, .. } =
                resolve_zarr_spatial_layout(path, &mut source, &index, &primary)?;
            if frame_index >= layout.nt {
                return Err(ApiError::bad_request(format!(
                    "frame_index {frame_index} out of bounds for trajectory with {} frames",
                    layout.nt
                )));
            }
            let ZarrTimeAxis { times, dt_s, .. } = read_time_axis(&mut source, &index, &primary)?;
            let time_s = times
                .get(frame_index)
                .copied()
                .unwrap_or_else(|| frame_index as f64 * dt_s);
            let mut reader = ZarrChunkReader::new(&mut source, &primary);
            let frame = reader.read_time_frame(frame_index)?;
            let mean_m = frame_mean_vector(&frame, layout);
            let (grid_shape, scaled_cell_size_m, vectors) =
                pack_frame_vectors_zyx(&frame, layout, cell_size_m, max_cells);
            Ok(TrajectoryFrameResponse {
                format: index.format,
                path: path.to_string_lossy().into_owned(),
                selected_array: primary.name,
                frame_index,
                total_frames: layout.nt,
                time_s,
                dt_s,
                grid_shape,
                source_grid_shape: [layout.nx, layout.ny, layout.nz],
                cell_size_m: scaled_cell_size_m,
                mean_m,
                vectors,
            })
        }
    }
}

#[cfg(not(feature = "stage-autosave-hdf5"))]
fn read_hdf5_frame_on_disk(
    _path: &Path,
    _array_name: Option<&str>,
    _frame_index: usize,
    _max_cells: Option<usize>,
) -> Result<TrajectoryFrameResponse, ApiError> {
    Err(hdf5_disabled_error())
}

#[cfg(feature = "stage-autosave-hdf5")]
fn select_hdf5_dataset(
    arrays: &[TrajectoryArrayInfo],
    array_name: Option<&str>,
) -> Result<TrajectoryArrayInfo, ApiError> {
    if let Some(req) = array_name.map(str::trim).filter(|s| !s.is_empty()) {
        return arrays
            .iter()
            .find(|a| a.name == req || a.name.ends_with(&format!("/{req}")))
            .ok_or_else(|| ApiError::not_found(format!("HDF5 dataset '{req}' not found")))
            .cloned();
    }
    arrays
        .iter()
        .filter(|a| matches!(a.name.rsplit('/').next(), Some("m_t" | "m" | "magnetization")))
        .max_by_key(|a| (a.shape.first().copied().unwrap_or(0), a.size_bytes))
        .or_else(|| arrays.iter().max_by_key(|a| a.size_bytes))
        .cloned()
        .ok_or_else(|| ApiError::bad_request("HDF5 file contains no numeric datasets"))
}

#[cfg(feature = "stage-autosave-hdf5")]
fn read_hdf5_json_dataset(file: &hdf5::File, path: &str) -> Option<Value> {
    let ds = file.dataset(path).ok()?;
    let bytes = ds.read_raw::<u8>().ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(any(feature = "stage-autosave-hdf5", test))]
fn extract_grid_and_cell_from_json(doc: &Value) -> (Option<[usize; 3]>, Option<[f64; 3]>) {
    let parse_u3 = |val: Option<&Value>| -> Option<[usize; 3]> {
        let arr = val?.as_array()?;
        if arr.len() >= 3 {
            let a = arr[0].as_u64()? as usize;
            let b = arr[1].as_u64()? as usize;
            let c = arr[2].as_u64()? as usize;
            if a > 0 && b > 0 && c > 0 {
                return Some([a, b, c]);
            }
        }
        None
    };
    let parse_f3 = |val: Option<&Value>| -> Option<[f64; 3]> {
        let arr = val?.as_array()?;
        if arr.len() >= 3 {
            let a = arr[0].as_f64()?;
            let b = arr[1].as_f64()?;
            let c = arr[2].as_f64()?;
            if a > 0.0 && b > 0.0 && c > 0.0 && a.is_finite() && b.is_finite() && c.is_finite() {
                return Some([a, b, c]);
            }
        }
        None
    };
    let grid = parse_u3(doc.pointer("/layout/grid_cells"))
        .or_else(|| parse_u3(doc.pointer("/layout/common_cells")))
        .or_else(|| parse_u3(doc.pointer("/provenance/layout/grid_cells")))
        .or_else(|| parse_u3(doc.pointer("/provenance/grid_cells")))
        .or_else(|| parse_u3(doc.pointer("/certificate/counts")))
        .or_else(|| parse_u3(doc.pointer("/grid/cells")))
        .or_else(|| parse_u3(doc.pointer("/mesh/grid_cells")))
        .or_else(|| parse_u3(doc.pointer("/study/grid/cells")))
        .or_else(|| parse_u3(doc.get("grid_cells_xyz")))
        .or_else(|| parse_u3(doc.get("grid_cells")))
        .or_else(|| parse_u3(doc.get("grid_shape")))
        .or_else(|| parse_u3(doc.get("counts")))
        .or_else(|| parse_u3(doc.get("cells")));
    let cell = parse_f3(doc.pointer("/layout/cell_size"))
        .or_else(|| parse_f3(doc.pointer("/layout/cell_size_m")))
        .or_else(|| parse_f3(doc.pointer("/provenance/layout/cell_size")))
        .or_else(|| parse_f3(doc.pointer("/provenance/cell_size_m")))
        .or_else(|| parse_f3(doc.pointer("/certificate/cell_m")))
        .or_else(|| parse_f3(doc.pointer("/grid/cell_size")))
        .or_else(|| parse_f3(doc.pointer("/grid/cell_size_m")))
        .or_else(|| parse_f3(doc.pointer("/mesh/cell_size_m")))
        .or_else(|| parse_f3(doc.get("cell_size_m")))
        .or_else(|| parse_f3(doc.get("cell_size")))
        .or_else(|| parse_f3(doc.get("cell_m")))
        .or_else(|| parse_f3(doc.get("cell_size_xyz")));
    (grid, cell)
}

#[cfg(feature = "stage-autosave-hdf5")]
struct ResolvedHdf5Context {
    layout: SpatialLayout,
    cell_size_m: [f64; 3],
    times: Vec<f64>,
    dt_s: f64,
    uniform_sampling: bool,
}

#[cfg(feature = "stage-autosave-hdf5")]
fn resolve_hdf5_dataset_context(
    file: &hdf5::File,
    path: &Path,
    selected_name: &str,
    ds: &hdf5::Dataset,
) -> Result<ResolvedHdf5Context, ApiError> {
    let shape = ds.shape();
    let nt = shape.first().copied().unwrap_or(0);
    let mut attrs = Map::new();
    let mut grid_hint: Option<[usize; 3]> = None;
    let mut cell_hint: Option<[f64; 3]> = None;

    // 1. Check direct HDF5 attributes on dataset / file.
    for key in ["grid_cells", "grid_shape", "spatial_shape"] {
        if let Ok(attr) = ds.attr(key).or_else(|_| file.attr(key)) {
            if let Ok(vals) = attr.read_raw::<u64>() {
                if vals.len() >= 3 && vals[0] > 0 && vals[1] > 0 && vals[2] > 0 {
                    grid_hint = Some([vals[0] as usize, vals[1] as usize, vals[2] as usize]);
                    break;
                }
            }
        }
    }
    for key in ["cell_size_m", "cell_size", "dx_dy_dz_m"] {
        if let Ok(attr) = ds.attr(key).or_else(|_| file.attr(key)) {
            if let Ok(vals) = attr.read_raw::<f64>() {
                if vals.len() >= 3 && vals[0] > 0.0 && vals[1] > 0.0 && vals[2] > 0.0 {
                    cell_hint = Some([vals[0], vals[1], vals[2]]);
                    break;
                }
            }
        }
    }

    // 2. Detect Fullmag Hdf5AutosaveWriter layout (`stages/stage_XXXX_<id>/fields/<qty>`).
    let trimmed_name = selected_name.trim_start_matches('/');
    let mut fullmag_times: Option<Vec<f64>> = None;
    if let Some((stage_group, qty_tail)) = trimmed_name.split_once("/fields/") {
        if shape.len() == 2 {
            // Files written before the attribute existed are component-major.
            let layout = ds
                .attr("storage_layout")
                .and_then(|attr| attr.read_scalar::<hdf5::types::VarLenUnicode>())
                .map_or_else(|_| "soa_component_major".to_string(), |text| text.to_string());
            attrs.insert("storage_layout".to_string(), Value::String(layout));
        }
        if let Ok(times) = file.dataset(&format!("{stage_group}/field_times/{qty_tail}")) {
            fullmag_times = times.read_raw::<f64>().ok().filter(|times| times.len() == nt);
        }
        let mut manifest_padded_counts: Option<[usize; 3]> = None;
        if let Some(manifest_doc) = read_hdf5_json_dataset(file, &format!("{stage_group}/manifest_json")) {
            let (g, c) = extract_grid_and_cell_from_json(&manifest_doc);
            if grid_hint.is_none() {
                grid_hint = g;
            }
            if cell_hint.is_none() {
                cell_hint = c;
            }
            if let Some(arr) = manifest_doc
                .pointer("/provenance/fdm_fft_execution/padded_counts")
                .and_then(Value::as_array)
            {
                if arr.len() >= 3 {
                    if let (Some(px), Some(py), Some(pz)) = (
                        arr[0].as_u64().filter(|&v| v > 0),
                        arr[1].as_u64().filter(|&v| v > 0),
                        arr[2].as_u64().filter(|&v| v > 0),
                    ) {
                        manifest_padded_counts = Some([px as usize, py as usize, pz as usize]);
                    }
                }
            }
        }
        // Check sibling `run.json` (`attempt_receipt_directory`) for certified FDM grid metadata.
        if (grid_hint.is_none() || cell_hint.is_none())
            && path.parent().is_some_and(|dir| dir.join("run.json").is_file())
        {
            if let Some(dir) = path.parent() {
                if let Ok(bytes) = fs::read(dir.join("run.json")) {
                    if let Ok(run_doc) = serde_json::from_slice::<Value>(&bytes) {
                        if let Some(receipt_dir) = run_doc
                            .get("attempt_receipt_directory")
                            .and_then(Value::as_str)
                            .map(PathBuf::from)
                        {
                            for cert_rel in [
                                "mesh/fdm_grid_certificate.json",
                                "fdm_grid_certificate.json",
                            ] {
                                let cert_path = receipt_dir.join(cert_rel);
                                if let Ok(cert_bytes) = fs::read(&cert_path) {
                                    if let Ok(cert_doc) = serde_json::from_slice::<Value>(&cert_bytes) {
                                        let (g, c) = extract_grid_and_cell_from_json(&cert_doc);
                                        if grid_hint.is_none() {
                                            grid_hint = g;
                                        }
                                        if cell_hint.is_none() {
                                            cell_hint = c;
                                        }
                                        if grid_hint.is_some() && cell_hint.is_some() {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Fallback for standalone Fullmag HDF5 files without sibling receipts:
        // recover open-boundary Newell FFT demag counts when 2x unpadding matches `n_cells`.
        if grid_hint.is_none() && shape.len() == 2 && shape[1] > 0 && shape[1] % 3 == 0 {
            if let Some([px, py, pz]) = manifest_padded_counts {
                let n_cells = shape[1] / 3;
                let unpad = |p: usize| if p > 1 && p % 2 == 0 { p / 2 } else { p };
                let cand = [unpad(px), unpad(py), unpad(pz)];
                if cand[0]
                    .saturating_mul(cand[1])
                    .saturating_mul(cand[2])
                    == n_cells
                {
                    grid_hint = Some(cand);
                }
            }
        }
        if let Some(stage_leaf) = stage_group.rsplit('/').next() {
            // stage_leaf has form `stage_0001_run_1` -> prefix `stage_0001`
            let mut parts = stage_leaf.splitn(3, '_');
            if let (Some(p0), Some(p1)) = (parts.next(), parts.next()) {
                let idx_candidates = [
                    format!("{stage_group}/index_json"),
                    format!("continuous/{p0}_{p1}_index_json"),
                ];
                for idx_path in &idx_candidates {
                    if fullmag_times.is_some() {
                        break;
                    }
                    if let Some(Value::Array(entries)) = read_hdf5_json_dataset(file, idx_path) {
                        let qty_prefix = format!("fields/{qty_tail}");
                        let mut field_times = Vec::new();
                        for entry in entries {
                            let is_field = entry.get("sample_kind").and_then(Value::as_str) == Some("field");
                            if !is_field {
                                continue;
                            }
                            let payload_ref = entry
                                .get("payload_ref")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if !payload_ref.is_empty()
                                && !payload_ref.contains(&qty_prefix)
                                && payload_ref != qty_tail
                            {
                                continue;
                            }
                            if let Some(t_s) = entry
                                .pointer("/coordinate/time_s")
                                .and_then(Value::as_f64)
                                .filter(|v| v.is_finite())
                            {
                                field_times.push(t_s);
                            }
                        }
                        if field_times.len() == nt && nt > 0 {
                            fullmag_times = Some(field_times);
                        }
                    }
                }
                if fullmag_times.is_none() && nt > 0 {
                    let tq_path = format!("{stage_group}/table_quantities_json");
                    let tbl_path = format!("{stage_group}/table");
                    if let (Some(Value::Array(cols)), Ok(tbl_ds)) = (
                        read_hdf5_json_dataset(file, &tq_path),
                        file.dataset(&tbl_path),
                    ) {
                        if let Some(t_col) = cols.iter().position(|c| {
                            matches!(c.as_str(), Some("t") | Some("time") | Some("time_s"))
                        }) {
                            let tbl_shape = tbl_ds.shape();
                            if tbl_shape.len() == 2 && tbl_shape[0] == nt && t_col < tbl_shape[1] {
                                if let Ok(raw) = tbl_ds.read_raw::<f64>() {
                                    let ncols = tbl_shape[1];
                                    let t_vals: Vec<f64> = (0..nt)
                                        .map(|r| raw[r * ncols + t_col])
                                        .collect();
                                    if t_vals.iter().all(|v| v.is_finite()) {
                                        fullmag_times = Some(t_vals);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Walk up to 3 parent directories for sibling Fullmag run metadata
    //    (e.g. `fields/m/.zattrs`, `playback.json`, `run_manifest.json`, `problem.json`).
    if grid_hint.is_none() || cell_hint.is_none() || fullmag_times.is_none() {
        let qty = trimmed_name.rsplit('/').next().unwrap_or("m");
        let mut dir_opt = path.parent();
        for _ in 0..4 {
            let Some(dir) = dir_opt else { break };
            let candidates = [
                dir.join("fields").join(qty).join(".zattrs"),
                dir.join("fields").join(qty).join("zarr.json"),
                dir.join("mesh").join("fdm_grid_certificate.json"),
                dir.join("fdm_grid_certificate.json"),
                dir.join("playback.json"),
                dir.join("run_manifest.json"),
                dir.join("manifest.json"),
                dir.join("artifact_manifest.json"),
                dir.join("problem.json"),
            ];
            for cand in &candidates {
                if grid_hint.is_some() && cell_hint.is_some() {
                    break;
                }
                if let Ok(bytes) = fs::read(cand) {
                    if let Ok(doc) = serde_json::from_slice::<Value>(&bytes) {
                        let target_doc = doc.get("attributes").unwrap_or(&doc);
                        let (g, c) = extract_grid_and_cell_from_json(target_doc);
                        if grid_hint.is_none() {
                            grid_hint = g;
                        }
                        if cell_hint.is_none() {
                            cell_hint = c;
                        }
                    }
                }
            }
            if fullmag_times.is_none() {
                let samples_csv = dir.join("fields").join(qty).join("samples.csv");
                if let Ok(bytes) = fs::read(&samples_csv) {
                    if let Some(parsed) = parse_samples_csv_times(&bytes, nt) {
                        fullmag_times = Some(parsed);
                    }
                }
            }
            if grid_hint.is_some() && cell_hint.is_some() && fullmag_times.is_some() {
                break;
            }
            dir_opt = dir.parent();
        }
    }

    let layout = SpatialLayout::from_shape_attrs_and_hint(&shape, &attrs, grid_hint)?;
    let cell_size_m = cell_hint.unwrap_or_else(|| hdf5_cell_size_m(file, ds));
    let dt_attr = hdf5_attr_f64(file, ds, &["dt_s", "dt", "time_step_s"]);
    let (times, dt_s, uniform_sampling) = if let Some(t_vals) = fullmag_times {
        let (dt, uni) = analyze_time_axis(&t_vals, dt_attr);
        (t_vals, dt, uni)
    } else if let Ok(t_ds) = file.dataset("time_s") {
        let t_vals = t_ds.read_raw::<f64>().unwrap_or_default();
        if t_vals.len() == layout.nt {
            let (dt, uni) = analyze_time_axis(&t_vals, dt_attr);
            (t_vals, dt, uni)
        } else {
            let dt = dt_attr.unwrap_or(DEFAULT_DT_S);
            ((0..layout.nt).map(|i| i as f64 * dt).collect(), dt, true)
        }
    } else {
        let dt = dt_attr.unwrap_or(DEFAULT_DT_S);
        ((0..layout.nt).map(|i| i as f64 * dt).collect(), dt, true)
    };

    Ok(ResolvedHdf5Context {
        layout,
        cell_size_m,
        times,
        dt_s,
        uniform_sampling,
    })
}

#[cfg(feature = "stage-autosave-hdf5")]
fn read_hdf5_frame_on_disk(
    path: &Path,
    array_name: Option<&str>,
    frame_index: usize,
    max_cells: Option<usize>,
) -> Result<TrajectoryFrameResponse, ApiError> {
    let file = hdf5::File::open(path).map_err(|error| {
        ApiError::bad_request(format!("failed to open HDF5 file '{}': {error}", path.display()))
    })?;
    let mut arrays = Vec::new();
    collect_hdf5_datasets(&file, "", &mut arrays)?;
    if arrays.is_empty() {
        return Err(ApiError::bad_request(
            "HDF5 file contains no numeric datasets",
        ));
    }
    let selected = select_hdf5_dataset(&arrays, array_name)?;

    let ds = file.dataset(&selected.name).map_err(|error| {
        ApiError::bad_request(format!("failed to open dataset '{}': {error}", selected.name))
    })?;
    let ctx = resolve_hdf5_dataset_context(&file, path, &selected.name, &ds)?;
    let layout = ctx.layout;
    if frame_index >= layout.nt {
        return Err(ApiError::bad_request(format!(
            "frame_index {frame_index} out of bounds for trajectory with {} frames",
            layout.nt
        )));
    }
    let cell_size_m = ctx.cell_size_m;
    let dt_s = ctx.dt_s;
    let time_s = ctx
        .times
        .get(frame_index)
        .copied()
        .unwrap_or_else(|| frame_index as f64 * dt_s);
    let frame = read_hdf5_frame_slice(&ds, frame_index)?;
    let mean_m = frame_mean_vector(&frame, layout);
    let (grid_shape, scaled_cell_size_m, vectors) =
        pack_frame_vectors_zyx(&frame, layout, cell_size_m, max_cells);
    Ok(TrajectoryFrameResponse {
        format: TrajectoryFormat::Hdf5,
        path: path.to_string_lossy().into_owned(),
        selected_array: selected.name,
        frame_index,
        total_frames: layout.nt,
        time_s,
        dt_s,
        grid_shape,
        source_grid_shape: [layout.nx, layout.ny, layout.nz],
        cell_size_m: scaled_cell_size_m,
        mean_m,
        vectors,
    })
}

// ============================================================================
// HDF5 Support (cleanly feature-gated via `stage-autosave-hdf5`)
// ============================================================================

#[cfg(not(feature = "stage-autosave-hdf5"))]
fn hdf5_disabled_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::NOT_IMPLEMENTED,
        "hdf5_feature_disabled",
        "HDF5 (.h5/.hdf5) trajectory postprocessing is unavailable because fullmag-api was built without the 'stage-autosave-hdf5' feature. Export to Zarr (.zarr / .zarr.zip) or rebuild with --features stage-autosave-hdf5.",
    )
}

#[cfg(not(feature = "stage-autosave-hdf5"))]
fn inspect_hdf5_on_disk(
    _path: &Path,
    _array_name: Option<&str>,
) -> Result<TrajectoryInspectResponse, ApiError> {
    Err(hdf5_disabled_error())
}

#[cfg(feature = "stage-autosave-hdf5")]
fn collect_hdf5_datasets(
    group: &hdf5::Group,
    prefix: &str,
    out: &mut Vec<TrajectoryArrayInfo>,
) -> Result<(), ApiError> {
    let names = group
        .member_names()
        .map_err(|error| ApiError::bad_request(format!("failed to list HDF5 group: {error}")))?;
    for name in names {
        let full_name = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if let Ok(ds) = group.dataset(&name) {
            // Skip Fullmag JSON metadata byte datasets (`manifest_json`, `*_index_json`, etc.).
            if name.ends_with("_json") {
                continue;
            }
            let shape = ds.shape();
            let chunks = ds.chunk().unwrap_or_else(|| shape.clone());
            let dtype = ds
                .dtype()
                .map(|d| format!("{d:?}"))
                .unwrap_or_else(|_| "float64".to_string());
            let elem_bytes = ds.dtype().map(|d| d.size() as u64).unwrap_or(8);
            let size_bytes = shape
                .iter()
                .fold(1u64, |acc, &d| acc.saturating_mul(d as u64))
                .saturating_mul(elem_bytes);
            out.push(TrajectoryArrayInfo {
                name: full_name,
                shape,
                chunks,
                dtype,
                size_bytes,
            });
        } else if let Ok(sub) = group.group(&name) {
            // `field_times` holds the time axis of the arrays in `fields`.
            if name != "field_times" {
                collect_hdf5_datasets(&sub, &full_name, out)?;
            }
        }
    }
    Ok(())
}

#[cfg(feature = "stage-autosave-hdf5")]
fn hdf5_attr_f64(file: &hdf5::File, ds: &hdf5::Dataset, keys: &[&str]) -> Option<f64> {
    for &key in keys {
        if let Ok(attr) = ds.attr(key) {
            if let Ok(val) = attr.read_scalar::<f64>() {
                if val.is_finite() && val > 0.0 {
                    return Some(val);
                }
            }
        }
        if let Ok(attr) = file.attr(key) {
            if let Ok(val) = attr.read_scalar::<f64>() {
                if val.is_finite() && val > 0.0 {
                    return Some(val);
                }
            }
        }
    }
    None
}

#[cfg(feature = "stage-autosave-hdf5")]
fn hdf5_cell_size_m(file: &hdf5::File, ds: &hdf5::Dataset) -> [f64; 3] {
    for key in ["cell_size_m", "cell_size", "dx_dy_dz_m"] {
        if let Ok(attr) = ds.attr(key).or_else(|_| file.attr(key)) {
            if let Ok(vals) = attr.read_raw::<f64>() {
                if vals.len() >= 3 && vals[0] > 0.0 && vals[1] > 0.0 && vals[2] > 0.0 {
                    return [vals[0], vals[1], vals[2]];
                }
            }
        }
    }
    let dx = hdf5_attr_f64(file, ds, &["dx_m", "dx"]).unwrap_or(DEFAULT_CELL_SIZE_M[0]);
    let dy = hdf5_attr_f64(file, ds, &["dy_m", "dy"]).unwrap_or(DEFAULT_CELL_SIZE_M[1]);
    let dz = hdf5_attr_f64(file, ds, &["dz_m", "dz"]).unwrap_or(DEFAULT_CELL_SIZE_M[2]);
    [dx, dy, dz]
}

#[cfg(feature = "stage-autosave-hdf5")]
fn read_hdf5_frame_slice(ds: &hdf5::Dataset, frame_index: usize) -> Result<Vec<f64>, ApiError> {
    let shape = ds.shape();
    if shape.is_empty() || frame_index >= shape[0] {
        return Err(ApiError::bad_request(format!(
            "HDF5 frame_index {frame_index} out of bounds for shape {:?}",
            shape
        )));
    }
    let full_dim = |end: usize| hdf5::SliceOrIndex::SliceTo {
        start: 0,
        step: 1,
        end,
        block: 1,
    };
    let map_err = |error: hdf5::Error| {
        ApiError::bad_request(format!(
            "failed to stream HDF5 frame {frame_index}: {error}"
        ))
    };
    match shape.len() {
        1 => {
            let selection = hdf5::Selection::Hyperslab(hdf5::Hyperslab::from(vec![
                hdf5::SliceOrIndex::SliceCount {
                    start: frame_index,
                    step: 1,
                    count: 1,
                    block: 1,
                },
            ]));
            let arr = ds.read_slice_1d::<f64, _>(selection).map_err(map_err)?;
            Ok(arr.iter().copied().collect())
        }
        2 => {
            let selection = hdf5::Selection::Hyperslab(hdf5::Hyperslab::from(vec![
                hdf5::SliceOrIndex::Index(frame_index),
                full_dim(shape[1]),
            ]));
            let arr = ds.read_slice_1d::<f64, _>(selection).map_err(map_err)?;
            Ok(arr.iter().copied().collect())
        }
        3 => {
            let selection = hdf5::Selection::Hyperslab(hdf5::Hyperslab::from(vec![
                hdf5::SliceOrIndex::Index(frame_index),
                full_dim(shape[1]),
                full_dim(shape[2]),
            ]));
            let arr = ds.read_slice_2d::<f64, _>(selection).map_err(map_err)?;
            Ok(arr.iter().copied().collect())
        }
        4 => {
            let frame_elems: usize = shape[1..].iter().product();
            let mut out = Vec::with_capacity(frame_elems);
            for i1 in 0..shape[1] {
                let selection = hdf5::Selection::Hyperslab(hdf5::Hyperslab::from(vec![
                    hdf5::SliceOrIndex::Index(frame_index),
                    hdf5::SliceOrIndex::Index(i1),
                    full_dim(shape[2]),
                    full_dim(shape[3]),
                ]));
                let arr = ds.read_slice_2d::<f64, _>(selection).map_err(map_err)?;
                out.extend(arr.iter().copied());
            }
            Ok(out)
        }
        5 => {
            let frame_elems: usize = shape[1..].iter().product();
            let mut out = Vec::with_capacity(frame_elems);
            for i1 in 0..shape[1] {
                for i2 in 0..shape[2] {
                    let selection = hdf5::Selection::Hyperslab(hdf5::Hyperslab::from(vec![
                        hdf5::SliceOrIndex::Index(frame_index),
                        hdf5::SliceOrIndex::Index(i1),
                        hdf5::SliceOrIndex::Index(i2),
                        full_dim(shape[3]),
                        full_dim(shape[4]),
                    ]));
                    let arr = ds.read_slice_2d::<f64, _>(selection).map_err(map_err)?;
                    out.extend(arr.iter().copied());
                }
            }
            Ok(out)
        }
        _ => {
            let raw = ds.read_raw::<f64>().map_err(map_err)?;
            let frame_elems: usize = shape[1..].iter().product();
            let start = frame_index.saturating_mul(frame_elems);
            let end = start.saturating_add(frame_elems).min(raw.len());
            Ok(raw[start..end].to_vec())
        }
    }
}

#[cfg(feature = "stage-autosave-hdf5")]
fn inspect_hdf5_on_disk(
    path: &Path,
    array_name: Option<&str>,
) -> Result<TrajectoryInspectResponse, ApiError> {
    let file = hdf5::File::open(path).map_err(|error| {
        ApiError::bad_request(format!("failed to open HDF5 file '{}': {error}", path.display()))
    })?;
    let mut arrays = Vec::new();
    collect_hdf5_datasets(&file, "", &mut arrays)?;
    if arrays.is_empty() {
        return Err(ApiError::bad_request(
            "HDF5 file contains no numeric datasets",
        ));
    }
    let selected = select_hdf5_dataset(&arrays, array_name)?;

    let ds = file.dataset(&selected.name).map_err(|error| {
        ApiError::bad_request(format!("failed to open dataset '{}': {error}", selected.name))
    })?;
    let ctx = resolve_hdf5_dataset_context(&file, path, &selected.name, &ds)?;
    let layout = ctx.layout;
    let cell_size_m = ctx.cell_size_m;
    let times = ctx.times;
    let dt_s = ctx.dt_s;
    let uniform_sampling = ctx.uniform_sampling;

    let total_elems: usize = selected.shape.iter().product();
    let estimated_full_bytes = (total_elems as u64).saturating_mul(8);
    let stride = layout.nt.div_ceil(MAX_PREVIEW_FRAMES).max(1);
    let preview_indices: Vec<usize> = (0..layout.nt).step_by(stride).collect();
    let time_s_preview = preview_indices.iter().map(|&i| times[i]).collect();
    let mut mx = Vec::with_capacity(preview_indices.len());
    let mut my = Vec::with_capacity(preview_indices.len());
    let mut mz = Vec::with_capacity(preview_indices.len());
    for &ti in &preview_indices {
        let frame = read_hdf5_frame_slice(&ds, ti)?;
        let mean = frame_mean_vector(&frame, layout);
        mx.push(mean[0]);
        my.push(mean[1]);
        mz.push(mean[2]);
    }

    Ok(TrajectoryInspectResponse {
        format: TrajectoryFormat::Hdf5,
        path: path.to_string_lossy().into_owned(),
        selected_array: selected.name,
        arrays,
        dt_s,
        time_sampling_method: None,
        uniform_sampling,
        nyquist_hz: if dt_s > 0.0 { 0.5 / dt_s } else { 0.0 },
        k_max_rad_per_m: compute_k_max(layout, cell_size_m),
        cell_size_m,
        time_s_preview,
        mean_m_preview: [mx, my, mz],
        grid_shape: [layout.nx, layout.ny, layout.nz],
        total_frames: layout.nt,
        axis_order: layout.axis_order_label().to_string(),
        estimated_full_bytes,
        device_info: cached_postprocess_device_info(),
        target_catalog: None,
        simulation_provenance: None,
    })
}

// ============================================================================
// Pipeline Execution Engine + Deterministic Cache + Python Script Generator
// ============================================================================

trait FrameProvider {
    fn read_frame(&mut self, t: usize) -> Result<Vec<f64>, ApiError>;
}

struct ZarrFrameProvider<'a> {
    reader: ZarrChunkReader<'a>,
}

impl FrameProvider for ZarrFrameProvider<'_> {
    fn read_frame(&mut self, t: usize) -> Result<Vec<f64>, ApiError> {
        self.reader.read_time_frame(t)
    }
}

#[cfg(feature = "stage-autosave-hdf5")]
struct Hdf5StreamingFrameProvider {
    ds: hdf5::Dataset,
}

#[cfg(feature = "stage-autosave-hdf5")]
impl FrameProvider for Hdf5StreamingFrameProvider {
    fn read_frame(&mut self, t: usize) -> Result<Vec<f64>, ApiError> {
        read_hdf5_frame_slice(&self.ds, t)
    }
}

#[derive(Debug, Clone, Copy)]
struct SpatialRoi {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    z0: usize,
    z1: usize,
}

impl SpatialRoi {
    fn nx(self) -> usize {
        self.x1 - self.x0
    }
    fn ny(self) -> usize {
        self.y1 - self.y0
    }
    fn nz(self) -> usize {
        self.z1 - self.z0
    }
}

fn compute_spatial_roi(
    layout: SpatialLayout,
    roi_crop_absorber: bool,
    margin_override: Option<usize>,
    roi_box: Option<[usize; 4]>,
    z_range: Option<[usize; 2]>,
) -> Result<SpatialRoi, ApiError> {
    let (z0, z1) = if let Some([rz0, rz1]) = z_range {
        let lo = rz0.min(layout.nz);
        let hi = rz1.min(layout.nz);
        if lo >= hi {
            return Err(ApiError::bad_request(format!(
                "z_range [{rz0}, {rz1}] does not overlap trajectory depth (nz={})",
                layout.nz
            )));
        }
        (lo, hi)
    } else {
        (0, layout.nz)
    };

    if let Some([bx0, bx1, by0, by1]) = roi_box {
        let x0 = bx0.min(layout.nx);
        let x1 = bx1.min(layout.nx);
        let y0 = by0.min(layout.ny);
        let y1 = by1.min(layout.ny);
        if x0 >= x1 || y0 >= y1 {
            return Err(ApiError::bad_request(format!(
                "roi_box [{bx0}, {bx1}, {by0}, {by1}] does not overlap trajectory grid ({}x{})",
                layout.nx, layout.ny
            )));
        }
        return Ok(SpatialRoi {
            x0,
            x1,
            y0,
            y1,
            z0,
            z1,
        });
    }

    if !roi_crop_absorber {
        return Ok(SpatialRoi {
            x0: 0,
            x1: layout.nx,
            y0: 0,
            y1: layout.ny,
            z0,
            z1,
        });
    }
    let crop_axis = |n: usize| -> (usize, usize) {
        if n < 8 {
            return (0, n);
        }
        let default_margin = (n / 8).max(1);
        let margin = margin_override.unwrap_or(default_margin).min((n - 4) / 2);
        (margin, n - margin)
    };
    let (x0, x1) = crop_axis(layout.nx);
    let (y0, y1) = crop_axis(layout.ny);
    Ok(SpatialRoi {
        x0,
        x1,
        y0,
        y1,
        z0,
        z1,
    })
}

fn validate_pipeline_spec(spec: &TrajectoryPipelineSpec) -> Result<(), ApiError> {
    mode_projection::validate_selection(spec)?;
    if !matches!(spec.zero_pad_factor, 1 | 2 | 4 | 8) {
        return Err(ApiError::bad_request(format!(
            "zero_pad_factor must be 1, 2, 4, or 8 (got {})",
            spec.zero_pad_factor
        )));
    }
    if !matches!(spec.k_zero_pad_factor, 1 | 2 | 4) {
        return Err(ApiError::bad_request(format!(
            "k_zero_pad_factor must be 1, 2, or 4 (got {})",
            spec.k_zero_pad_factor
        )));
    }
    if let (Some(t0), Some(t1)) = (spec.t_start_s, spec.t_end_s) {
        if !t0.is_finite() || !t1.is_finite() || t1 <= t0 {
            return Err(ApiError::bad_request(
                "t_end_s must be finite and strictly greater than t_start_s",
            ));
        }
    }
    if let (Some(f0), Some(f1)) = (spec.frame_start, spec.frame_end) {
        if f1 <= f0 {
            return Err(ApiError::bad_request(
                "frame_end must be strictly greater than frame_start",
            ));
        }
    }
    if let Some([x0, x1, y0, y1]) = spec.roi_box {
        if x0 >= x1 || y0 >= y1 {
            return Err(ApiError::bad_request(format!(
                "roi_box [{x0}, {x1}, {y0}, {y1}] must satisfy x0 < x1 and y0 < y1"
            )));
        }
    }
    if let Some([z0, z1]) = spec.z_range {
        if z0 >= z1 {
            return Err(ApiError::bad_request(format!(
                "z_range [{z0}, {z1}] must satisfy z0 < z1"
            )));
        }
    }
    if let Some(st) = spec.strides {
        if st.iter().any(|&s| s == 0) {
            return Err(ApiError::bad_request(
                "strides [st, sz, sy, sx] must all be >= 1",
            ));
        }
    }
    if let Some(ds) = spec.downsample_shape {
        if ds.iter().any(|&d| d == 0) {
            return Err(ApiError::bad_request(
                "downsample_shape [tz, ty, tx] entries must all be >= 1",
            ));
        }
    }
    if let (Some(lo), Some(hi)) = (spec.f_min_hz, spec.f_max_hz) {
        if !lo.is_finite() || !hi.is_finite() || hi <= lo {
            return Err(ApiError::bad_request(
                "f_max_hz must be finite and strictly greater than f_min_hz",
            ));
        }
    }
    if let Some(period) = spec.fold_period_m {
        if !period.is_finite() || period <= 0.0 {
            return Err(ApiError::bad_request(
                "fold_period_m must be finite and > 0",
            ));
        }
    }
    if let Some(wp) = spec.window_param {
        if !wp.is_finite() {
            return Err(ApiError::bad_request("window_param must be finite"));
        }
    }
    if let Some(swp) = spec.space_window_param {
        if !swp.is_finite() {
            return Err(ApiError::bad_request("space_window_param must be finite"));
        }
    }
    if let Some(ang) = spec.axis_angle_deg {
        if !ang.is_finite() {
            return Err(ApiError::bad_request("axis_angle_deg must be finite"));
        }
    }
    if let Some(lam) = spec.als_lambda {
        if !lam.is_finite() || lam <= 0.0 {
            return Err(ApiError::bad_request("als_lambda must be finite and > 0"));
        }
    }
    if let Some(p) = spec.als_p {
        if !p.is_finite() || p <= 0.0 || p >= 1.0 {
            return Err(ApiError::bad_request("als_p must be finite and in (0, 1)"));
        }
    }
    if let Some(win) = spec.stft_window_samples {
        if win < 2 {
            return Err(ApiError::bad_request("stft_window_samples must be >= 2"));
        }
    }
    if let Some(hop) = spec.stft_hop_samples {
        if hop == 0 {
            return Err(ApiError::bad_request("stft_hop_samples must be >= 1"));
        }
    }
    Ok(())
}

fn compute_cache_key(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    zarr: Option<(&ZarrTimeAxis, &ResolvedZarrLayout)>,
) -> String {
    compute_cache_key_with_target(path, spec, zarr, None)
}

fn compute_cache_key_with_target(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    zarr: Option<(&ZarrTimeAxis, &ResolvedZarrLayout)>,
    resolved_target: Option<&ResolvedTargetScopeSummary>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"trajectory-postprocess-v3|");
    if let Some((axis, spatial)) = zarr {
        let layout = spatial.layout;
        hasher.update(layout.axis_order_label().as_bytes());
        for len in [layout.nx, layout.ny, layout.nz, layout.nc] {
            hasher.update((len as u64).to_le_bytes());
        }
        for step in spatial.cell_size_m {
            hasher.update(step.to_le_bytes());
        }
        hasher.update(axis.method.as_bytes());
        hasher.update(axis.dt_s.to_le_bytes());
        for time in &axis.times {
            hasher.update(time.to_le_bytes());
        }
    }
    if let Some(target) = resolved_target {
        hasher.update(b"|target:");
        hasher.update(target.domain_source.as_bytes());
        hasher.update((target.active_sample_count as u64).to_le_bytes());
        if let Some(fp) = target.topology_fingerprint.as_deref() {
            hasher.update(b"|fp:");
            hasher.update(fp.as_bytes());
        }
        if let Some(mh) = target.mask_sha256.as_deref() {
            hasher.update(b"|mask:");
            hasher.update(mh.as_bytes());
        }
        if let Ok(rule_bytes) = serde_json::to_vec(&target.weighting_rule) {
            hasher.update(b"|rule:");
            hasher.update(&rule_bytes);
        }
    }
    hasher.update(path.to_string_lossy().as_bytes());
    hasher.update(b"|");
    if let Ok(meta) = fs::metadata(path) {
        hasher.update(meta.len().to_le_bytes());
        if let Some(ms) = modified_unix_ms(&meta) {
            hasher.update(ms.to_le_bytes());
        }
    }
    // Also hash external reference_m0_path file metadata so modified snapshots bust cache cleanly.
    if let Some(ref_str) = spec.reference_m0_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let raw_ref = PathBuf::from(ref_str);
        let candidate = if raw_ref.is_absolute() {
            raw_ref
        } else if let Some(parent) = path.parent() {
            parent.join(raw_ref)
        } else {
            raw_ref
        };
        hasher.update(b"|ref:");
        if let Ok(meta) = fs::metadata(&candidate) {
            hasher.update(meta.len().to_le_bytes());
            if let Some(ms) = modified_unix_ms(&meta) {
                hasher.update(ms.to_le_bytes());
            }
        }
    }
    // Include normalized spec fields (excluding persist_to_results so cache hits cleanly).
    let mut normalized = spec.clone();
    normalized.path = path.to_string_lossy().into_owned();
    normalized.persist_to_results = false;
    if let Ok(bytes) = serde_json::to_vec(&normalized) {
        hasher.update(&bytes);
    }
    let digest = format!("{:x}", hasher.finalize());
    format!("traj-sha256:{}", &digest[..24])
}

fn slice_multilayer_frame(
    raw_frame: &[f64],
    full_layout: SpatialLayout,
    slice: &target_scope::MultilayerLayerSlice,
) -> Vec<f64> {
    let total_cells = full_layout
        .nx
        .saturating_mul(full_layout.ny)
        .saturating_mul(full_layout.nz);
    let nc = full_layout.nc;
    let off = slice.value_offset;
    let cnt = slice.value_count;
    match full_layout.axis_order {
        SpatialAxisOrder::FullmagSoaTCCell => {
            let mut out = vec![0.0f64; nc * cnt];
            for c in 0..nc {
                let src_start = c * total_cells + off;
                let src_end = (src_start + cnt).min(raw_frame.len());
                if src_start < src_end {
                    let take = src_end - src_start;
                    out[c * cnt..c * cnt + take].copy_from_slice(&raw_frame[src_start..src_end]);
                }
            }
            out
        }
        _ => {
            let src_start = off * nc;
            let src_end = (src_start + cnt * nc).min(raw_frame.len());
            let mut out = vec![0.0f64; cnt * nc];
            if src_start < src_end {
                let take = src_end - src_start;
                out[..take].copy_from_slice(&raw_frame[src_start..src_end]);
            }
            out
        }
    }
}

struct MultilayerSliceFrameProvider<'a> {
    inner: &'a mut dyn FrameProvider,
    full_layout: SpatialLayout,
    slice: target_scope::MultilayerLayerSlice,
}

impl FrameProvider for MultilayerSliceFrameProvider<'_> {
    fn read_frame(&mut self, t: usize) -> Result<Vec<f64>, ApiError> {
        let raw = self.inner.read_frame(t)?;
        Ok(slice_multilayer_frame(&raw, self.full_layout, &self.slice))
    }
}

pub(crate) fn run_trajectory_pipeline_on_disk(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    artifact_dir: Option<&Path>,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    run_trajectory_pipeline_inner(path, spec, artifact_dir, false)
}

fn run_trajectory_pipeline_inner(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    artifact_dir: Option<&Path>,
    include_fem_mode: bool,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    Ok(run_trajectory_pipeline_core(path, spec, artifact_dir, include_fem_mode, None)?.0)
}

fn run_trajectory_pipeline_core(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    artifact_dir: Option<&Path>,
    include_fem_mode: bool,
    preloaded_fem_mesh: Option<&RunScopedFemMesh>,
) -> Result<(TrajectoryPostprocessResult, Option<Vec<usize>>), ApiError> {
    validate_pipeline_spec(spec)?;
    let format = detect_trajectory_format(path)?;
    // Validate the selected Zarr array and resolve target_scope BEFORE accepting any cached transform.
    let zarr_input = match format {
        TrajectoryFormat::Hdf5 => None,
        TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 | TrajectoryFormat::ZarrZip => {
            let mut source = if format == TrajectoryFormat::ZarrZip {
                ZarrSource::open_zip(path)?
            } else {
                ZarrSource::open_dir(path)
            };
            let index = index_zarr_store(&mut source, format)?;
            let primary = select_primary_array(&index, spec.array_name.as_deref())?.clone();
            let axis = read_time_axis(&mut source, &index, &primary)?;
            let spatial = resolve_zarr_spatial_layout(path, &mut source, &index, &primary)?;
            if spec.mode_wavevector_rad_per_m.is_some() && spatial.fem_nodal {
                return Err(ApiError::bad_request("Mode isolation requires a regular spatial grid"));
            }
            if include_fem_mode && !spatial.fem_nodal {
                return Err(ApiError::conflict(
                    "The selected trajectory no longer identifies a FEM magnetization field",
                ));
            }
            let loaded_domains = target_scope::read_zarr_target_domains(&mut source, &primary);
            let sim_prov = target_scope::extract_simulation_provenance(
                path,
                &primary,
                &index,
                spatial.fem_nodal,
                loaded_domains.as_ref(),
            );
            let (eff_layout, eff_cell_size, eff_roi, resolved_target) = if spatial.fem_nodal {
                let target = target_scope::resolve_fem_execution_target(
                    path,
                    &primary,
                    spatial.layout,
                    spec,
                    loaded_domains.as_ref(),
                    preloaded_fem_mesh,
                )?;
                let full_roi = SpatialRoi {
                    x0: 0,
                    x1: spatial.layout.nx,
                    y0: 0,
                    y1: spatial.layout.ny,
                    z0: 0,
                    z1: spatial.layout.nz,
                };
                (spatial.layout, spatial.cell_size_m, full_roi, target)
            } else {
                target_scope::resolve_fdm_execution_target(
                    &mut source,
                    &index,
                    &primary,
                    spatial.layout,
                    spatial.cell_size_m,
                    spec,
                    loaded_domains.as_ref(),
                )?
            };
            Some((
                source,
                index,
                primary,
                axis,
                spatial,
                sim_prov,
                eff_layout,
                eff_cell_size,
                eff_roi,
                resolved_target,
            ))
        }
    };
    let active_fem_nodes_out = zarr_input
        .as_ref()
        .and_then(|z| z.9.fem_active_nodes.clone());
    let cache_key = compute_cache_key_with_target(
        path,
        spec,
        zarr_input
            .as_ref()
            .map(|(_, _, _, axis, spatial, _, _, _, _, _)| (axis, spatial)),
        zarr_input
            .as_ref()
            .map(|(_, _, _, _, _, _, _, _, _, target)| &target.summary),
    );

    let cache_key = if include_fem_mode {
        format!("{cache_key}:fem-mode")
    } else {
        cache_key
    };

    // 1. Check in-memory cache first.
    if let Ok(guard) = result_cache().read() {
        if let Some(mut hit) = guard.get(&cache_key) {
            hit.cached = true;
            if spec.persist_to_results && hit.persisted_artifact_path.is_none() {
                if let Some(dir) = artifact_dir {
                    hit.persisted_artifact_path = Some(persist_result_artifact(dir, &hit)?);
                }
            }
            return Ok((hit, active_fem_nodes_out));
        }
    }

    // 2. Check persisted disk cache if artifact_dir is available.
    if let Some(dir) = artifact_dir {
        let disk_path = cached_artifact_file(dir, &cache_key);
        if disk_path.is_file() {
            if let Ok(bytes) = fs::read(&disk_path) {
                if let Ok(mut hit) = serde_json::from_slice::<TrajectoryPostprocessResult>(&bytes) {
                    hit.cached = true;
                    hit.persisted_artifact_path =
                        Some(format!("analysis/postprocessing/trajectories/{cache_key}.json"));
                    if let Ok(mut guard) = result_cache().write() {
                        guard.insert(cache_key.clone(), hit.clone());
                    }
                    return Ok((hit, active_fem_nodes_out));
                }
            }
        }
    }

    // 3. Execute out-of-core transform.
    let mut result = match zarr_input {
        None => run_hdf5_pipeline(path, spec, &cache_key)?,
        Some((
            mut source,
            index,
            primary,
            axis,
            spatial,
            sim_prov,
            eff_layout,
            eff_cell_size,
            eff_roi,
            resolved_target,
        )) => {
            let ResolvedZarrLayout {
                layout: full_layout,
                fem_nodal,
                ..
            } = spatial;
            let absorber_hint = resolve_absorber_cells_attr(&primary, &index);
            let mut base_provider = ZarrFrameProvider {
                reader: ZarrChunkReader::new(&mut source, &primary),
            };
            let mut result = if let Some(ml_slice) = resolved_target.multilayer_slice.clone() {
                let mut ml_provider = MultilayerSliceFrameProvider {
                    inner: &mut base_provider,
                    full_layout,
                    slice: ml_slice,
                };
                execute_transform_pipeline(
                    &mut ml_provider,
                    path,
                    index.format,
                    &primary.name,
                    eff_layout,
                    &axis.times,
                    axis.dt_s,
                    eff_cell_size,
                    absorber_hint,
                    Some(eff_roi),
                    Some(&resolved_target),
                    spec,
                    &cache_key,
                )?
            } else {
                execute_transform_pipeline(
                    &mut base_provider,
                    path,
                    index.format,
                    &primary.name,
                    eff_layout,
                    &axis.times,
                    axis.dt_s,
                    eff_cell_size,
                    absorber_hint,
                    Some(eff_roi),
                    Some(&resolved_target),
                    spec,
                    &cache_key,
                )?
            };
            result.fem_nodal = fem_nodal.then_some(true);
            result.resolved_target = Some(resolved_target.summary);
            result.simulation_provenance = Some(sim_prov);
            if fem_nodal {
                result.mode_slice_2d = None;
                if !include_fem_mode {
                    result.mode_volumes_3d = None;
                }
                result.effective_grid_shape = None;
                result.effective_cell_size_m = None;
            }
            if result.time_sampling_method.as_deref() == Some("uniform_measured") {
                result.time_sampling_method = Some(axis.method.to_owned());
            }
            result
        }
    };

    if spec.persist_to_results {
        if let Some(dir) = artifact_dir {
            result.persisted_artifact_path = Some(persist_result_artifact(dir, &result)?);
        }
    }

    if let Ok(mut guard) = result_cache().write() {
        guard.insert(cache_key, result.clone());
    }
    Ok((result, active_fem_nodes_out))
}

#[cfg(not(feature = "stage-autosave-hdf5"))]
fn run_hdf5_pipeline(
    _path: &Path,
    _spec: &TrajectoryPipelineSpec,
    _cache_key: &str,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    Err(hdf5_disabled_error())
}

#[cfg(feature = "stage-autosave-hdf5")]
fn run_hdf5_pipeline(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let inspect = inspect_hdf5_on_disk(path, spec.array_name.as_deref())?;
    let file = hdf5::File::open(path).map_err(|error| {
        ApiError::bad_request(format!("failed to open HDF5 file '{}': {error}", path.display()))
    })?;
    let ds = file.dataset(&inspect.selected_array).map_err(|error| {
        ApiError::bad_request(format!(
            "failed to open HDF5 dataset '{}': {error}",
            inspect.selected_array
        ))
    })?;
    let ctx = resolve_hdf5_dataset_context(&file, path, &inspect.selected_array, &ds)?;
    let mut provider = Hdf5StreamingFrameProvider { ds };
    execute_transform_pipeline(
        &mut provider,
        path,
        TrajectoryFormat::Hdf5,
        &inspect.selected_array,
        ctx.layout,
        &ctx.times,
        ctx.dt_s,
        ctx.cell_size_m,
        None,
        None,
        None,
        spec,
        cache_key,
    )
}

fn cached_artifact_file(artifact_dir: &Path, cache_key: &str) -> PathBuf {
    let safe_key = cache_key.replace(':', "_");
    artifact_dir
        .join("analysis")
        .join("postprocessing")
        .join("trajectories")
        .join(format!("{safe_key}.json"))
}

fn persist_result_artifact(
    artifact_dir: &Path,
    result: &TrajectoryPostprocessResult,
) -> Result<String, ApiError> {
    let safe_key = result.cache_key.replace(':', "_");
    let rel = format!("analysis/postprocessing/trajectories/{safe_key}.json");
    let full = artifact_dir.join(&rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            ApiError::internal(format!(
                "failed to create trajectory cache directory '{}': {error}",
                parent.display()
            ))
        })?;
    }
    let bytes = serde_json::to_vec_pretty(result)
        .map_err(|error| ApiError::internal(format!("failed to serialize trajectory result: {error}")))?;
    fs::write(&full, bytes).map_err(|error| {
        ApiError::internal(format!(
            "failed to persist trajectory result '{}': {error}",
            full.display()
        ))
    })?;
    Ok(rel)
}

#[allow(clippy::too_many_arguments)]
fn execute_transform_pipeline(
    provider: &mut dyn FrameProvider,
    path: &Path,
    format: TrajectoryFormat,
    array_name: &str,
    layout: SpatialLayout,
    times: &[f64],
    dt_s: f64,
    cell_size_m: [f64; 3],
    absorber_hint: Option<usize>,
    precomputed_roi: Option<SpatialRoi>,
    resolved_target: Option<&target_scope::ResolvedExecutionTarget>,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let (t_idx_start, t_idx_end) = if spec.frame_start.is_some() || spec.frame_end.is_some() {
        let s = spec.frame_start.unwrap_or(0).min(times.len());
        let e = spec.frame_end.unwrap_or(times.len()).min(times.len());
        if s >= e {
            return Err(ApiError::bad_request(format!(
                "frame range [{s}, {e}) does not overlap trajectory length {}",
                times.len()
            )));
        }
        (s, e)
    } else {
        resolve_time_window_indices(times, spec.t_start_s, spec.t_end_s)?
    };
    let n_t = t_idx_end - t_idx_start;
    let [stride_t, stride_z, stride_y, stride_x] = spec.strides.unwrap_or([1, 1, 1, 1]);
    let n_t_strided = n_t.div_ceil(stride_t);
    if n_t_strided < 2 {
        return Err(ApiError::bad_request(
            "selected time window after temporal striding must contain at least 2 frames",
        ));
    }

    // Validate strict monotonicity & uniform sampling on the active time window before any FFT!
    let window_times = &times[t_idx_start..t_idx_end];
    let strictly_increasing = window_times
        .windows(2)
        .all(|pair| pair[0].is_finite() && pair[1].is_finite() && pair[1] > pair[0]);
    let (measured_dt_s, window_uniform) = analyze_time_axis(window_times, Some(dt_s));
    let requires_uniform_fft = !matches!(spec.operation, TrajectoryOperation::CoreTracking);
    if requires_uniform_fft {
        if !strictly_increasing {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "non_monotonic_time_axis",
                "trajectory time_s axis must be strictly increasing and finite for spectral FFT",
            ));
        }
        if !window_uniform {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "non_uniform_time_sampling",
                "trajectory time_s axis has non-uniform sampling (>0.1% step deviation); resample onto a uniform time grid before spectral FFT",
            ));
        }
    }
    let eff_dt_s = if strictly_increasing && measured_dt_s.is_finite() && measured_dt_s > 0.0 {
        measured_dt_s
    } else {
        dt_s
    };

    let roi = match precomputed_roi {
        Some(r) => r,
        None => compute_spatial_roi(
            layout,
            spec.roi_crop_absorber,
            spec.absorber_margin_cells.or(absorber_hint),
            spec.roi_box,
            spec.z_range,
        )?,
    };
    let nx = roi.nx();
    let ny = roi.ny();
    let n_xy = nx * ny;
    let first_frame = provider.read_frame(t_idx_start)?;
    let fdm_mask_roi = resolved_target.and_then(|t| t.fdm_active_mask_roi.as_deref());
    let fem_weights = resolved_target.and_then(|t| t.fem_normalized_weights.as_deref());
    let ml_slice = resolved_target.and_then(|t| t.multilayer_slice.as_ref());
    let basis = compute_transverse_basis(&first_frame, layout, roi, fdm_mask_roi, fem_weights);

    // Optional external relaxation / equilibrium reference m0 snapshot [nz_roi * ny_roi * nx_roi * 3]
    let reference_m0_roi = if spec.baseline == TrajectoryBaseline::ReferenceM0 {
        if let Some(ref_path_str) = spec
            .reference_m0_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(load_reference_m0_roi_zyxc(
                path,
                ref_path_str,
                spec.array_name.as_deref(),
                roi,
                ml_slice,
            )?)
        } else {
            // Fall back cleanly to first frame of current trajectory if reference_m0_path was omitted
            Some(pack_single_frame_roi_zyxc(&first_frame, layout, roi))
        }
    } else {
        None
    };

    let python_script = generate_python_script(
        path,
        format,
        array_name,
        spec,
        resolved_target.map(|t| &t.summary),
        dt_s,
        cell_size_m,
        t_idx_start,
        t_idx_end,
    );

    let mut result = match spec.operation {
        TrajectoryOperation::TemporalFft => run_temporal_fft(
            provider,
            layout,
            roi,
            &first_frame,
            basis,
            t_idx_start,
            n_t,
            eff_dt_s,
            cell_size_m,
            [stride_t, stride_z, stride_y, stride_x],
            reference_m0_roi.as_deref(),
            fdm_mask_roi,
            fem_weights,
            spec,
            cache_key,
            python_script,
        )?,
        TrajectoryOperation::Dispersion1d => run_dispersion_1d(
            provider,
            layout,
            roi,
            &first_frame,
            basis,
            t_idx_start,
            n_t,
            eff_dt_s,
            cell_size_m,
            [stride_t, stride_z, stride_y, stride_x],
            reference_m0_roi.as_deref(),
            fdm_mask_roi,
            spec,
            cache_key,
            python_script,
        )?,
        TrajectoryOperation::Dispersion3d => run_dispersion_3d(
            provider,
            layout,
            roi,
            &first_frame,
            basis,
            t_idx_start,
            n_t,
            eff_dt_s,
            cell_size_m,
            [stride_t, stride_z, stride_y, stride_x],
            reference_m0_roi.as_deref(),
            fdm_mask_roi,
            spec,
            cache_key,
            python_script,
        )?,
        TrajectoryOperation::Stft => run_stft(
            provider,
            layout,
            roi,
            &first_frame,
            basis,
            times,
            t_idx_start,
            n_t,
            stride_t,
            eff_dt_s,
            fdm_mask_roi,
            fem_weights,
            spec,
            cache_key,
            python_script,
        )?,
        TrajectoryOperation::CoreTracking => {
            if n_xy < 4 {
                return Err(ApiError::bad_request(
                    "core_tracking requires a 2D spatial grid with at least 2x2 cells",
                ));
            }
            run_core_tracking(
                provider,
                layout,
                roi,
                &first_frame,
                times,
                t_idx_start,
                n_t,
                stride_t,
                eff_dt_s,
                strictly_increasing && window_uniform,
                cell_size_m,
                fdm_mask_roi,
                spec,
                cache_key,
                python_script,
            )?
        }
    };

    // Optional ALS (Asymmetric Least Squares / Tikhonov) background removal on output PSD.
    if spec.apply_als_baseline && result.psd.len() >= 3 {
        let als_req = AlsBaselineRequest {
            rows: 1,
            cols: result.psd.len(),
            values: result.psd.clone(),
            lambda: spec.als_lambda.unwrap_or(1.0e4),
            p_asymmetry: spec.als_p.unwrap_or(0.01),
            n_iterations: 10,
            compute_device: spec.compute_device,
            vram_budget_mb: spec.vram_budget_mb,
        };
        if let Ok(als_res) = execute_als_baseline(&als_req) {
            result.psd = als_res.corrected.iter().map(|&v| v.max(0.0)).collect();
            if result.power_spectrum.is_some() {
                let df_hz = if result.frequencies_hz.len() >= 2 {
                    (result.frequencies_hz[1] - result.frequencies_hz[0]).abs()
                } else if let (Some(dt), Some(n_fft)) = (result.dt_s_effective, result.n_fft) {
                    if dt > 0.0 && n_fft > 0 { 1.0 / (dt * n_fft as f64) } else { 0.0 }
                } else {
                    0.0
                };
                if df_hz > 0.0 {
                    result.power_spectrum = Some(result.psd.iter().map(|&p| p * df_hz).collect());
                }
            }
            result.als_baseline = Some(als_res.baseline);
            result.peaks = detect_spectral_peaks(&result.frequencies_hz, &result.psd);
        }
    }

    Ok(result)
}

fn pack_single_frame_roi_zyxc(frame: &[f64], layout: SpatialLayout, roi: SpatialRoi) -> Vec<f64> {
    let nz = roi.nz();
    let ny = roi.ny();
    let nx = roi.nx();
    let mut out = vec![0.0f64; nz * ny * nx * 3];
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let v = layout.cell_vector(frame, roi.x0 + ix, roi.y0 + iy, roi.z0 + iz);
                let dst = ((iz * ny + iy) * nx + ix) * 3;
                out[dst] = v[0];
                out[dst + 1] = v[1];
                out[dst + 2] = v[2];
            }
        }
    }
    out
}

fn load_reference_m0_roi_zyxc(
    trajectory_path: &Path,
    ref_path_str: &str,
    array_name: Option<&str>,
    roi: SpatialRoi,
    multilayer_slice: Option<&target_scope::MultilayerLayerSlice>,
) -> Result<Vec<f64>, ApiError> {
    let raw_p = PathBuf::from(ref_path_str);
    let candidate = if raw_p.is_absolute() {
        raw_p
    } else if let Some(parent) = trajectory_path.parent() {
        parent.join(&raw_p)
    } else {
        raw_p
    };
    let resolved = crate::router_v2::handlers::analysis::canonicalize_validated_host_entry(
        &candidate.to_string_lossy(),
    )?;
    let fmt = detect_trajectory_format(&resolved)?;
    match fmt {
        TrajectoryFormat::Hdf5 => {
            let last_idx = inspect_trajectory_on_disk(&resolved, array_name)?
                .total_frames
                .saturating_sub(1);
            let frame_resp = read_trajectory_frame_on_disk(
                &resolved,
                array_name,
                last_idx,
                Some(usize::MAX / 4),
            )?;
            let [gx, gy, gz] = frame_resp.grid_shape;
            if roi.x1 > gx || roi.y1 > gy || roi.z1 > gz {
                return Err(ApiError::bad_request(format!(
                    "reference_m0 grid ({gx}x{gy}x{gz}) is smaller than ROI"
                )));
            }
            let mut out = vec![0.0f64; roi.nz() * roi.ny() * roi.nx() * 3];
            for iz in 0..roi.nz() {
                for iy in 0..roi.ny() {
                    for ix in 0..roi.nx() {
                        let src = (((roi.z0 + iz) * gy + (roi.y0 + iy)) * gx + (roi.x0 + ix)) * 3;
                        let dst = ((iz * roi.ny() + iy) * roi.nx() + ix) * 3;
                        out[dst] = frame_resp.vectors[src] as f64;
                        out[dst + 1] = frame_resp.vectors[src + 1] as f64;
                        out[dst + 2] = frame_resp.vectors[src + 2] as f64;
                    }
                }
            }
            Ok(out)
        }
        TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 | TrajectoryFormat::ZarrZip => {
            let mut source = if fmt == TrajectoryFormat::ZarrZip {
                ZarrSource::open_zip(&resolved)?
            } else {
                ZarrSource::open_dir(&resolved)
            };
            let index = index_zarr_store(&mut source, fmt)?;
            let primary = select_primary_array(&index, array_name)?.clone();
            let ref_layout =
                resolve_zarr_spatial_layout(&resolved, &mut source, &index, &primary)?.layout;
            let last_t = ref_layout.nt.saturating_sub(1);
            let mut reader = ZarrChunkReader::new(&mut source, &primary);
            let raw_frame = reader.read_time_frame(last_t)?;
            let (eff_layout, eff_frame) = if let Some(slice) = multilayer_slice {
                let axis_order = match ref_layout.axis_order {
                    SpatialAxisOrder::FullmagSoaTCCell => SpatialAxisOrder::FullmagSoaTCCell,
                    _ => SpatialAxisOrder::FlatTCellC,
                };
                let sliced_layout = SpatialLayout {
                    nt: ref_layout.nt,
                    nx: slice.native_grid[0],
                    ny: slice.native_grid[1],
                    nz: slice.native_grid[2],
                    nc: ref_layout.nc,
                    axis_order,
                };
                (
                    sliced_layout,
                    slice_multilayer_frame(&raw_frame, ref_layout, slice),
                )
            } else {
                (ref_layout, raw_frame)
            };
            if roi.x1 > eff_layout.nx || roi.y1 > eff_layout.ny || roi.z1 > eff_layout.nz {
                return Err(ApiError::bad_request(format!(
                    "reference_m0 grid ({}x{}x{}) is smaller than ROI",
                    eff_layout.nx, eff_layout.ny, eff_layout.nz
                )));
            }
            Ok(pack_single_frame_roi_zyxc(&eff_frame, eff_layout, roi))
        }
    }
}

/// Read strided frames `[t_idx_start .. t_idx_start + n_t]` step `stride_t` directly into
/// canonical `[nt_s, nz_roi, ny_roi, nx_roi, 3]` f64 row-major layout (skipped frames are never read!).
#[allow(clippy::too_many_arguments)]
fn pack_roi_tzyxc_f64(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    roi: SpatialRoi,
    first_frame: &[f64],
    t_idx_start: usize,
    n_t: usize,
    stride_t: usize,
) -> Result<(Vec<f64>, usize), ApiError> {
    let nz = roi.nz();
    let ny = roi.ny();
    let nx = roi.nx();
    let st = stride_t.max(1);
    let nt_s = n_t.div_ceil(st);
    let frame_stride = nz * ny * nx * 3;
    let mut out = vec![0.0f64; nt_s * frame_stride];

    for (ti, step) in (0..n_t).step_by(st).enumerate() {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        let t_base = ti * frame_stride;
        for iz in 0..nz {
            let gz = roi.z0 + iz;
            for iy in 0..ny {
                let gy = roi.y0 + iy;
                for ix in 0..nx {
                    let v = layout.cell_vector(frame_ref, roi.x0 + ix, gy, gz);
                    let dst = t_base + ((iz * ny + iy) * nx + ix) * 3;
                    out[dst] = v[0];
                    out[dst + 1] = v[1];
                    out[dst + 2] = v[2];
                }
            }
        }
    }
    Ok((out, nt_s))
}

#[derive(Debug, Clone)]
struct ResampledGrid {
    nt: usize,
    nz: usize,
    ny: usize,
    nx: usize,
    dt_eff: f64,
    cell_size_eff: [f64; 3],
    /// `[nt * nz * ny * nx * 3]` canonical `[t, z, y, x, c]` f64
    data: Vec<f64>,
    /// Optional `[nz * ny * nx * 3]` resampled reference m0
    ref_m0: Option<Vec<f64>>,
    /// Optional `[nz * ny * nx]` resampled binary active mask
    active_mask: Option<Vec<u8>>,
}

/// Resample a `[nz * ny * nx]` active mask through spatial striding & block-mean downsampling
/// with exact parity to `backends/postprocess/cpu/postprocess_cpu.cpp::resample_to_cell_major`.
fn resample_active_mask_only(
    mask: &[u8],
    nz: usize,
    ny: usize,
    nx: usize,
    spatial_strides: [usize; 3],
    downsample_shape: Option<[usize; 3]>,
) -> Vec<u8> {
    let [sz, sy, sx] = [
        spatial_strides[0].max(1),
        spatial_strides[1].max(1),
        spatial_strides[2].max(1),
    ];
    let nz_s = nz.div_ceil(sz).max(1);
    let ny_s = ny.div_ceil(sy).max(1);
    let nx_s = nx.div_ceil(sx).max(1);
    let (nz_e, ny_e, nx_e) = if let Some([tz, ty, tx]) = downsample_shape {
        (tz.clamp(1, nz_s), ty.clamp(1, ny_s), tx.clamp(1, nx_s))
    } else {
        (nz_s, ny_s, nx_s)
    };
    if sz == 1 && sy == 1 && sx == 1 && nz_e == nz && ny_e == ny && nx_e == nx {
        return mask.to_vec();
    }
    let use_block = downsample_shape.is_some();
    let mut out = vec![0u8; nz_e * ny_e * nx_e];
    for oz in 0..nz_e {
        let (z_lo, z_hi) = if use_block {
            let b0 = (oz * nz_s) / nz_e;
            let b1 = (((oz + 1) * nz_s) / nz_e).max(b0 + 1).min(nz_s);
            (b0, b1)
        } else {
            (oz, oz + 1)
        };
        for oy in 0..ny_e {
            let (y_lo, y_hi) = if use_block {
                let b0 = (oy * ny_s) / ny_e;
                let b1 = (((oy + 1) * ny_s) / ny_e).max(b0 + 1).min(ny_s);
                (b0, b1)
            } else {
                (oy, oy + 1)
            };
            for ox in 0..nx_e {
                let (x_lo, x_hi) = if use_block {
                    let b0 = (ox * nx_s) / nx_e;
                    let b1 = (((ox + 1) * nx_s) / nx_e).max(b0 + 1).min(nx_s);
                    (b0, b1)
                } else {
                    (ox, ox + 1)
                };
                let mut active = false;
                'blk: for bz in z_lo..z_hi {
                    let gz = (bz * sz).min(nz - 1);
                    for by in y_lo..y_hi {
                        let gy = (by * sy).min(ny - 1);
                        for bx in x_lo..x_hi {
                            let gx = (bx * sx).min(nx - 1);
                            if mask.get((gz * ny + gy) * nx + gx).copied().unwrap_or(0) != 0 {
                                active = true;
                                break 'blk;
                            }
                        }
                    }
                }
                out[(oz * ny_e + oy) * nx_e + ox] = u8::from(active);
            }
        }
    }
    out
}

/// Apply spatial striding `[sz, sy, sx]` and optional block-mean downsampling `[tz, ty, tx]`
/// with exact masked parity to `backends/postprocess/cpu/postprocess_cpu.cpp`.
#[allow(clippy::too_many_arguments)]
fn resample_tzyxc_grid(
    raw: &[f64],
    raw_ref_m0: Option<&[f64]>,
    active_mask: Option<&[u8]>,
    nt: usize,
    nz: usize,
    ny: usize,
    nx: usize,
    dt_eff: f64,
    cell_size_m: [f64; 3],
    spatial_strides: [usize; 3],
    downsample_shape: Option<[usize; 3]>,
) -> Result<ResampledGrid, ApiError> {
    let [sz, sy, sx] = [
        spatial_strides[0].max(1),
        spatial_strides[1].max(1),
        spatial_strides[2].max(1),
    ];
    let nz_s = nz.div_ceil(sz).max(1);
    let ny_s = ny.div_ceil(sy).max(1);
    let nx_s = nx.div_ceil(sx).max(1);

    let (nz_e, ny_e, nx_e, dz_e, dy_e, dx_e) = if let Some([tz, ty, tx]) = downsample_shape {
        let ze = tz.clamp(1, nz_s);
        let ye = ty.clamp(1, ny_s);
        let xe = tx.clamp(1, nx_s);
        (
            ze,
            ye,
            xe,
            cell_size_m[2] * (sz as f64) * (nz_s as f64) / (ze as f64),
            cell_size_m[1] * (sy as f64) * (ny_s as f64) / (ye as f64),
            cell_size_m[0] * (sx as f64) * (nx_s as f64) / (xe as f64),
        )
    } else {
        (
            nz_s,
            ny_s,
            nx_s,
            cell_size_m[2] * (sz as f64),
            cell_size_m[1] * (sy as f64),
            cell_size_m[0] * (sx as f64),
        )
    };

    let mask_out = active_mask.map(|m| {
        resample_active_mask_only(m, nz, ny, nx, spatial_strides, downsample_shape)
    });
    if let Some(m) = mask_out.as_ref() {
        if m.iter().all(|&v| v == 0) {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "Target active_mask contains zero active cells after spatial striding/downsampling.",
            ));
        }
    }

    if sz == 1 && sy == 1 && sx == 1 && (nz_e == nz && ny_e == ny && nx_e == nx) {
        return Ok(ResampledGrid {
            nt,
            nz,
            ny,
            nx,
            dt_eff,
            cell_size_eff: cell_size_m,
            data: raw.to_vec(),
            ref_m0: raw_ref_m0.map(|r| r.to_vec()),
            active_mask: mask_out,
        });
    }

    let use_block = downsample_shape.is_some();
    let frame_in = nz * ny * nx * 3;
    let frame_out = nz_e * ny_e * nx_e * 3;
    let mut data = vec![0.0f64; nt * frame_out];
    let mut ref_out = raw_ref_m0.map(|_| vec![0.0f64; frame_out]);

    let sample_frame = |src_frame: &[f64], dst_frame: &mut [f64]| {
        for oz in 0..nz_e {
            let (z_lo, z_hi) = if use_block {
                let b0 = (oz * nz_s) / nz_e;
                let b1 = (((oz + 1) * nz_s) / nz_e).max(b0 + 1).min(nz_s);
                (b0, b1)
            } else {
                (oz, oz + 1)
            };
            for oy in 0..ny_e {
                let (y_lo, y_hi) = if use_block {
                    let b0 = (oy * ny_s) / ny_e;
                    let b1 = (((oy + 1) * ny_s) / ny_e).max(b0 + 1).min(ny_s);
                    (b0, b1)
                } else {
                    (oy, oy + 1)
                };
                for ox in 0..nx_e {
                    let (x_lo, x_hi) = if use_block {
                        let b0 = (ox * nx_s) / nx_e;
                        let b1 = (((ox + 1) * nx_s) / nx_e).max(b0 + 1).min(nx_s);
                        (b0, b1)
                    } else {
                        (ox, ox + 1)
                    };
                    let mut sum = [0.0f64; 3];
                    let mut cnt = 0usize;
                    for bz in z_lo..z_hi {
                        let gz = (bz * sz).min(nz - 1);
                        for by in y_lo..y_hi {
                            let gy = (by * sy).min(ny - 1);
                            for bx in x_lo..x_hi {
                                let gx = (bx * sx).min(nx - 1);
                                let cell_in = (gz * ny + gy) * nx + gx;
                                if active_mask.is_some_and(|m| m.get(cell_in).copied().unwrap_or(0) == 0) {
                                    continue;
                                }
                                let sidx = cell_in * 3;
                                sum[0] += src_frame[sidx];
                                sum[1] += src_frame[sidx + 1];
                                sum[2] += src_frame[sidx + 2];
                                cnt += 1;
                            }
                        }
                    }
                    let didx = ((oz * ny_e + oy) * nx_e + ox) * 3;
                    if cnt > 0 {
                        let inv = 1.0 / (cnt as f64);
                        dst_frame[didx] = sum[0] * inv;
                        dst_frame[didx + 1] = sum[1] * inv;
                        dst_frame[didx + 2] = sum[2] * inv;
                    } else {
                        dst_frame[didx] = 0.0;
                        dst_frame[didx + 1] = 0.0;
                        dst_frame[didx + 2] = 0.0;
                    }
                }
            }
        }
    };

    data.par_chunks_mut(frame_out)
        .enumerate()
        .for_each(|(t, dst_f)| {
            sample_frame(&raw[t * frame_in..(t + 1) * frame_in], dst_f);
        });
    if let (Some(src_r), Some(dst_r)) = (raw_ref_m0, ref_out.as_mut()) {
        sample_frame(src_r, dst_r);
    }

    Ok(ResampledGrid {
        nt,
        nz: nz_e,
        ny: ny_e,
        nx: nx_e,
        dt_eff,
        cell_size_eff: [dx_e, dy_e, dz_e],
        data,
        ref_m0: ref_out,
        active_mask: mask_out,
    })
}

fn fold_1d_dispersion_rust(
    heat_fk: &[f64],
    k_axis: &[f64],
    n_freq: usize,
    period_m: f64,
    agg: TrajectoryFoldAgg,
) -> Option<(Vec<f64>, Vec<f64>)> {
    let nk = k_axis.len();
    if nk < 2 || !period_m.is_finite() || period_m <= 0.0 {
        return None;
    }
    let g_bz = 2.0 * PI / period_m;
    let k_half = 0.5 * g_bz;
    let dk = (k_axis[1] - k_axis[0]).abs();
    if dk <= 0.0 {
        return None;
    }
    let folded_nk = ((g_bz / dk).round() as usize).clamp(2, nk.max(2));
    let fk: Vec<f64> = (0..folded_nk)
        .map(|i| -k_half + g_bz * (i as f64 + 0.5) / (folded_nk as f64))
        .collect();
    let mut fh = vec![0.0f64; n_freq * folded_nk];
    for (ik, &kv) in k_axis.iter().enumerate() {
        let mut kf = (kv + k_half).rem_euclid(g_bz) - k_half;
        if kf >= k_half {
            kf -= g_bz;
        }
        let frac = ((kf + k_half) / g_bz).clamp(0.0, 1.0 - 1.0e-12);
        let dst = ((frac * (folded_nk as f64)).floor() as usize).min(folded_nk - 1);
        for f in 0..n_freq {
            let v = heat_fk[f * nk + ik];
            let slot = &mut fh[f * folded_nk + dst];
            match agg {
                TrajectoryFoldAgg::Max => {
                    if v > *slot {
                        *slot = v;
                    }
                }
                TrajectoryFoldAgg::Sum => *slot += v,
            }
        }
    }
    Some((fk, fh))
}

fn resolve_time_window_indices(
    times: &[f64],
    t_start_s: Option<f64>,
    t_end_s: Option<f64>,
) -> Result<(usize, usize), ApiError> {
    if times.is_empty() {
        return Err(ApiError::bad_request("trajectory has zero time frames"));
    }
    let start = match t_start_s {
        Some(t0) => times.iter().position(|&t| t >= t0 - 1.0e-18).unwrap_or(times.len()),
        None => 0,
    };
    let end = match t_end_s {
        Some(t1) => times
            .iter()
            .rposition(|&t| t <= t1 + 1.0e-18)
            .map(|idx| idx + 1)
            .unwrap_or(0),
        None => times.len(),
    };
    if start >= end {
        return Err(ApiError::bad_request(
            "selected time window [t_start_s, t_end_s] does not overlap trajectory timestamps",
        ));
    }
    Ok((start, end))
}

#[derive(Debug, Clone, Copy)]
struct TransverseBasis {
    m0: [f64; 3],
    e1: [f64; 3],
    e2: [f64; 3],
}

fn compute_transverse_basis(
    frame: &[f64],
    layout: SpatialLayout,
    roi: SpatialRoi,
    active_mask_roi: Option<&[u8]>,
    fem_weights: Option<&[f64]>,
) -> TransverseBasis {
    let mut sum = [0.0f64; 3];
    let mut weight_sum = 0.0f64;
    if layout.nc >= 3 {
        if let Some(weights) = fem_weights {
            for (ix, &w) in weights.iter().enumerate().take(layout.nx) {
                if w > 0.0 && w.is_finite() {
                    let v = layout.cell_vector(frame, ix, 0, 0);
                    sum[0] += w * v[0];
                    sum[1] += w * v[1];
                    sum[2] += w * v[2];
                    weight_sum += w;
                }
            }
        } else {
            let ny = roi.ny();
            let nx = roi.nx();
            for iz in 0..roi.nz() {
                let gz = roi.z0 + iz;
                for iy in 0..ny {
                    let gy = roi.y0 + iy;
                    for ix in 0..nx {
                        let gx = roi.x0 + ix;
                        let cell = (iz * ny + iy) * nx + ix;
                        if active_mask_roi.is_some_and(|m| m.get(cell).copied().unwrap_or(0) == 0) {
                            continue;
                        }
                        let v = layout.cell_vector(frame, gx, gy, gz);
                        sum[0] += v[0];
                        sum[1] += v[1];
                        sum[2] += v[2];
                        weight_sum += 1.0;
                    }
                }
            }
        }
    }
    let m0 = if weight_sum > 0.0 {
        let norm = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        if norm > 1.0e-12 {
            [sum[0] / norm, sum[1] / norm, sum[2] / norm]
        } else {
            [0.0, 0.0, 1.0]
        }
    } else {
        [0.0, 0.0, 1.0]
    };
    let ref_vec = if m0[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let e1 = normalize3(cross3(ref_vec, m0));
    let e2 = normalize3(cross3(m0, e1));
    TransverseBasis { m0, e1, e2 }
}

fn select_chi_channel(channels: &[usize], e1: [f64; 3], e2: [f64; 3]) -> usize {
    if channels.len() <= 1 {
        return 0;
    }
    let e1_n2 = dot3(e1, e1);
    let e2_n2 = dot3(e2, e2);
    if e1_n2 < 1.0e-12 || e2_n2 < 1.0e-12 {
        return 0;
    }
    let mut best_idx = 0usize;
    let mut best_score = -1.0f64;
    for (i, &ax) in channels.iter().enumerate() {
        if ax >= 3 {
            continue;
        }
        let score = (e1[ax] * e1[ax] + e2[ax] * e2[ax]) + 1.0e-6 * (e1[ax] * e1[ax]);
        if score > best_score + 1.0e-12 {
            best_score = score;
            best_idx = i;
        }
    }
    best_idx
}

/// Extract thickness-averaged 2D spatial grid `[y * nx + x]` (row-major in `y`, col `x`)
/// for the requested component. For `Transverse`, returns `(primary e1, quadrature e2)`.
fn extract_roi_2d_scalar(
    frame: &[f64],
    layout: SpatialLayout,
    roi: SpatialRoi,
    component: TrajectoryComponent,
    basis: TransverseBasis,
) -> (Vec<f64>, Option<Vec<f64>>) {
    let nx = roi.nx();
    let ny = roi.ny();
    let nz = roi.nz().max(1);
    let inv_nz = 1.0 / (nz as f64);
    let mut primary = vec![0.0f64; ny * nx];
    let mut secondary = matches!(component, TrajectoryComponent::Transverse)
        .then(|| vec![0.0f64; ny * nx]);

    for iy in 0..ny {
        let gy = roi.y0 + iy;
        for ix in 0..nx {
            let gx = roi.x0 + ix;
            let mut acc1 = 0.0f64;
            let mut acc2 = 0.0f64;
            for iz in roi.z0..roi.z1 {
                let v = layout.cell_vector(frame, gx, gy, iz);
                match component {
                    TrajectoryComponent::Mx => acc1 += v[0],
                    TrajectoryComponent::My => acc1 += v[1],
                    TrajectoryComponent::Mz | TrajectoryComponent::All => acc1 += v[2],
                    TrajectoryComponent::MxMy => acc1 += 0.5 * (v[0] + v[1]),
                    TrajectoryComponent::MxMz => acc1 += 0.5 * (v[0] + v[2]),
                    TrajectoryComponent::MyMz => acc1 += 0.5 * (v[1] + v[2]),
                    TrajectoryComponent::Transverse => {
                        acc1 += dot3(v, basis.e1);
                        acc2 += dot3(v, basis.e2);
                    }
                }
            }
            let idx = iy * nx + ix;
            primary[idx] = acc1 * inv_nz;
            if let Some(sec) = secondary.as_mut() {
                sec[idx] = acc2 * inv_nz;
            }
        }
    }
    (primary, secondary)
}

fn build_window_with_param(kind: TrajectoryWindow, n: usize, param: Option<f64>) -> Vec<f64> {
    if n <= 1 {
        return vec![1.0; n];
    }
    let denom = (n - 1) as f64;
    match kind {
        TrajectoryWindow::Rect => vec![1.0; n],
        TrajectoryWindow::Hann => (0..n)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos()))
            .collect(),
        TrajectoryWindow::Hamming => (0..n)
            .map(|i| 0.54 - 0.46 * (2.0 * PI * i as f64 / denom).cos())
            .collect(),
        TrajectoryWindow::BlackmanHarris => (0..n)
            .map(|i| {
                let a = 2.0 * PI * i as f64 / denom;
                0.35875 - 0.48829 * a.cos() + 0.14128 * (2.0 * a).cos() - 0.01168 * (3.0 * a).cos()
            })
            .collect(),
        TrajectoryWindow::Kaiser => {
            let beta = param.filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(KAISER_BETA);
            let denom_i0 = bessel_i0(beta);
            (0..n)
                .map(|i| {
                    let r = 2.0 * (i as f64) / denom - 1.0;
                    let arg = beta * (1.0 - r * r).max(0.0).sqrt();
                    bessel_i0(arg) / denom_i0
                })
                .collect()
        }
        TrajectoryWindow::Tukey => {
            let alpha = param.filter(|v| v.is_finite()).unwrap_or(0.5).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                return vec![1.0; n];
            }
            if alpha >= 1.0 {
                return build_window_with_param(TrajectoryWindow::Hann, n, None);
            }
            (0..n)
                .map(|i| {
                    let x = (i as f64) / denom;
                    if x < 0.5 * alpha {
                        0.5 * (1.0 + (PI * (2.0 * x / alpha - 1.0)).cos())
                    } else if x <= 1.0 - 0.5 * alpha {
                        1.0
                    } else {
                        0.5 * (1.0 + (PI * (2.0 * x / alpha - 2.0 / alpha + 1.0)).cos())
                    }
                })
                .collect()
        }
        TrajectoryWindow::Flattop => (0..n)
            .map(|i| {
                let a = 2.0 * PI * i as f64 / denom;
                0.21557895
                    - 0.41663158 * a.cos()
                    + 0.277263158 * (2.0 * a).cos()
                    - 0.083578947 * (3.0 * a).cos()
                    + 0.006947368 * (4.0 * a).cos()
            })
            .collect(),
    }
}

fn bessel_i0(x: f64) -> f64 {
    let half_x_sq = 0.25 * x * x;
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    for k in 1..=30 {
        term *= half_x_sq / ((k * k) as f64);
        sum += term;
        if term < 1.0e-16 * sum {
            break;
        }
    }
    sum
}

fn detect_spectral_peaks(frequencies_hz: &[f64], psd: &[f64]) -> Vec<TrajectorySpectralPeak> {
    let n = frequencies_hz.len().min(psd.len());
    if n < 3 {
        return Vec::new();
    }
    let max_psd = psd[1..n]
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0f64, f64::max);
    if max_psd <= 0.0 {
        return Vec::new();
    }
    let threshold = max_psd * 0.05;
    let mut peaks = Vec::new();
    for i in 1..(n - 1) {
        let p = psd[i];
        if !p.is_finite() || p < threshold {
            continue;
        }
        if p >= psd[i - 1] && p > psd[i + 1] {
            // Quadratic sub-bin peak refinement.
            let y_l = psd[i - 1];
            let y_c = p;
            let y_r = psd[i + 1];
            let denom = y_l - 2.0 * y_c + y_r;
            let delta = if denom.abs() > 1.0e-30 {
                (0.5 * (y_l - y_r) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let df = frequencies_hz[i] - frequencies_hz[i - 1];
            let freq_hz = (frequencies_hz[i] + delta * df).max(0.0);

            // Half-maximum FWHM estimate.
            let half_max = 0.5 * y_c;
            let mut left_f = frequencies_hz[i];
            for j in (1..=i).rev() {
                if psd[j - 1] <= half_max {
                    let frac = ((half_max - psd[j - 1]) / (psd[j] - psd[j - 1]).max(1.0e-30))
                        .clamp(0.0, 1.0);
                    left_f = frequencies_hz[j - 1] + frac * (frequencies_hz[j] - frequencies_hz[j - 1]);
                    break;
                }
            }
            let mut right_f = frequencies_hz[i];
            for j in i..(n - 1) {
                if psd[j + 1] <= half_max {
                    let frac = ((half_max - psd[j + 1]) / (psd[j] - psd[j + 1]).max(1.0e-30))
                        .clamp(0.0, 1.0);
                    right_f = frequencies_hz[j + 1] - frac * (frequencies_hz[j + 1] - frequencies_hz[j]);
                    break;
                }
            }
            let fwhm = (right_f - left_f).max(0.0);
            let (fwhm_hz, q_factor) = if fwhm > 0.0 && freq_hz > 0.0 {
                (Some(fwhm), Some(freq_hz / fwhm))
            } else {
                (None, None)
            };

            peaks.push(TrajectorySpectralPeak {
                frequency_hz: freq_hz,
                power: y_c,
                fwhm_hz,
                q_factor,
            });
        }
    }
    peaks.sort_by(|a, b| b.power.total_cmp(&a.power));
    peaks.truncate(12);
    peaks
}

fn fft_1d_forward_padded(signal: &[f64], window: &[f64], n_fft: usize) -> Vec<Complex<f64>> {
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];
    for i in 0..signal.len().min(window.len()) {
        buf[i].re = signal[i] * window[i];
    }
    fft.process(&mut buf);
    buf
}

fn fft_1d_complex_forward_padded(
    signal_re: &[f64],
    signal_im: &[f64],
    window: &[f64],
    n_fft: usize,
) -> Vec<Complex<f64>> {
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];
    let len = signal_re.len().min(signal_im.len()).min(window.len());
    for i in 0..len {
        buf[i] = Complex::new(signal_re[i] * window[i], signal_im[i] * window[i]);
    }
    fft.process(&mut buf);
    buf
}

fn apply_baseline_and_detrend_1d(
    trace: &mut [f64],
    baseline: TrajectoryBaseline,
    detrend: TrajectoryDetrend,
    ref_m0: f64,
) {
    if trace.is_empty() {
        return;
    }
    match baseline {
        TrajectoryBaseline::Raw => {}
        TrajectoryBaseline::Initial => {
            let v0 = trace[0];
            for v in trace.iter_mut() {
                *v -= v0;
            }
        }
        TrajectoryBaseline::Mean => {
            let mean = trace.iter().sum::<f64>() / trace.len() as f64;
            for v in trace.iter_mut() {
                *v -= mean;
            }
        }
        TrajectoryBaseline::InitialAndMean => {
            let v0 = trace[0];
            let mut sum = 0.0f64;
            for v in trace.iter_mut() {
                *v -= v0;
                sum += *v;
            }
            let mean = sum / trace.len() as f64;
            for v in trace.iter_mut() {
                *v -= mean;
            }
        }
        TrajectoryBaseline::ReferenceM0 => {
            for v in trace.iter_mut() {
                *v -= ref_m0;
            }
        }
    }
    match detrend {
        TrajectoryDetrend::None => {}
        TrajectoryDetrend::Mean => {
            let mean = trace.iter().sum::<f64>() / trace.len() as f64;
            for v in trace.iter_mut() {
                *v -= mean;
            }
        }
        TrajectoryDetrend::Linear if trace.len() >= 2 => {
            let n = trace.len() as f64;
            let t_bar = 0.5 * (n - 1.0);
            let y_bar = trace.iter().sum::<f64>() / n;
            let mut num = 0.0f64;
            let mut den = 0.0f64;
            for (i, &y) in trace.iter().enumerate() {
                let d = i as f64 - t_bar;
                num += d * (y - y_bar);
                den += d * d;
            }
            let slope = if den > 1.0e-30 { num / den } else { 0.0 };
            for (i, y) in trace.iter_mut().enumerate() {
                *y -= y_bar + slope * (i as f64 - t_bar);
            }
        }
        TrajectoryDetrend::Linear => {}
    }
}

fn apply_baseline_1d(trace: &mut [f64], baseline: TrajectoryBaseline) {
    apply_baseline_and_detrend_1d(trace, baseline, TrajectoryDetrend::None, 0.0);
}

fn resolve_component_indices(component: TrajectoryComponent, nc: usize) -> (Vec<usize>, bool) {
    if nc <= 1 {
        return (vec![0], false);
    }
    match component {
        TrajectoryComponent::Mx => (vec![0], false),
        TrajectoryComponent::My => (vec![1.min(nc - 1)], false),
        TrajectoryComponent::Mz => (vec![2.min(nc - 1)], false),
        TrajectoryComponent::Transverse => (vec![0, 1], true),
        TrajectoryComponent::All => ((0..nc.min(3)).collect(), false),
        TrajectoryComponent::MxMy => (vec![0, 1.min(nc - 1)], false),
        TrajectoryComponent::MxMz => (vec![0, 2.min(nc - 1)], false),
        TrajectoryComponent::MyMz => (vec![1.min(nc - 1), 2.min(nc - 1)], false),
    }
}

fn component_name_str(component: TrajectoryComponent) -> &'static str {
    match component {
        TrajectoryComponent::Mx => "mx",
        TrajectoryComponent::My => "my",
        TrajectoryComponent::Mz => "mz",
        TrajectoryComponent::Transverse => "transverse",
        TrajectoryComponent::All => "all",
        TrajectoryComponent::MxMy => "mx_my",
        TrajectoryComponent::MxMz => "mx_mz",
        TrajectoryComponent::MyMz => "my_mz",
    }
}

fn build_ffi_grid_and_pre(
    nt_packed: usize,
    roi: SpatialRoi,
    dt_packed: f64,
    cell_size_m: [f64; 3],
    spatial_strides: [usize; 3],
    basis: TransverseBasis,
    spec: &TrajectoryPipelineSpec,
) -> (
    fullmag_postprocess_sys::fullmag_pp_slice_grid_v1,
    fullmag_postprocess_sys::fullmag_pp_preprocess_v1,
) {
    let [ds_z, ds_y, ds_x] = spec.downsample_shape.unwrap_or([0, 0, 0]);
    let grid = fullmag_postprocess_sys::fullmag_pp_slice_grid_v1 {
        nt: nt_packed as u64,
        nz: roi.nz() as u64,
        ny: roi.ny() as u64,
        nx: roi.nx() as u64,
        nc: 3,
        dt_s: dt_packed,
        dx_m: cell_size_m[0],
        dy_m: cell_size_m[1],
        dz_m: cell_size_m[2],
        // Temporal stride was already applied while streaming frames from disk!
        stride_t: 1,
        stride_z: spatial_strides[0].max(1) as u64,
        stride_y: spatial_strides[1].max(1) as u64,
        stride_x: spatial_strides[2].max(1) as u64,
        downsample_z: ds_z as u64,
        downsample_y: ds_y as u64,
        downsample_x: ds_x as u64,
    };
    let pre = fullmag_postprocess_sys::fullmag_pp_preprocess_v1 {
        component_mask: component_mask_to_ffi(spec.component),
        baseline_mode: baseline_to_ffi(spec.baseline),
        detrend_mode: detrend_to_ffi(spec.detrend),
        window_kind: window_to_ffi(spec.window),
        window_param: spec.window_param.unwrap_or(-1.0),
        remove_dc_bin: u32::from(spec.remove_dc_bin),
        zero_pad_factor: spec.zero_pad_factor as u32,
        explicit_n_fft: 0,
        f_min_hz: spec.f_min_hz.unwrap_or(0.0),
        f_max_hz: spec.f_max_hz.unwrap_or(0.0),
        e1: basis.e1,
        e2: basis.e2,
    };
    (grid, pre)
}

#[allow(clippy::too_many_arguments)]
fn build_mode_outputs_from_packed(
    focus_freqs: &[f64],
    modes_re: &mut [f64],
    modes_im: &mut [f64],
    active_mask_eff: Option<&[u8]>,
    nx: usize,
    ny: usize,
    nz: usize,
    n_ch: usize,
    cell_size_eff: [f64; 3],
    basis: TransverseBasis,
    spec: &TrajectoryPipelineSpec,
) -> Result<(Option<TrajectoryModeSlice2D>, Option<Vec<TrajectoryModeVolume3D>>), ApiError> {
    mode_projection::project_spatial_mode(
        spec, [nx, ny, nz], cell_size_eff, active_mask_eff, n_ch, modes_re, modes_im,
    )?;
    let component = spec.component;
    if focus_freqs.is_empty() || modes_re.is_empty() || nx == 0 || ny == 0 || nz == 0 || n_ch == 0 {
        return Ok((None, None));
    }
    let n_cells = nz * ny * nx;
    let n_xy = ny * nx;
    let comp_names = component_channel_names(component, 3);

    // Choose the dominant dynamic channel in focus_freqs[0] across active cells only.
    let mut best_ch = 0usize;
    if n_ch > 1 {
        let mut best_energy = -1.0f64;
        for ch in 0..n_ch {
            let mut energy = 0.0f64;
            for cell in 0..n_cells {
                if active_mask_eff.is_some_and(|m| m.get(cell).copied().unwrap_or(0) == 0) {
                    continue;
                }
                let idx = cell * n_ch + ch;
                if idx < modes_re.len() && idx < modes_im.len() {
                    let re = modes_re[idx];
                    let im = modes_im[idx];
                    energy += re * re + im * im;
                }
            }
            if energy > best_energy {
                best_energy = energy;
                best_ch = ch;
            }
        }
    }

    // Build primary 2D slice (thickness-averaged strictly over active z-cells of focus_freqs[0]).
    let mut amplitude = Vec::with_capacity(n_xy);
    let mut phase = Vec::with_capacity(n_xy);
    for iy in 0..ny {
        for ix in 0..nx {
            let mut sum_re = 0.0f64;
            let mut sum_im = 0.0f64;
            let mut active_z = 0usize;
            for iz in 0..nz {
                let cell = (iz * ny + iy) * nx + ix;
                if active_mask_eff.is_some_and(|m| m.get(cell).copied().unwrap_or(0) == 0) {
                    continue;
                }
                let idx = cell * n_ch + best_ch;
                sum_re += modes_re[idx];
                sum_im += modes_im[idx];
                active_z += 1;
            }
            let (re, im) = if active_z > 0 {
                let inv = 1.0 / (active_z as f64);
                (sum_re * inv, sum_im * inv)
            } else {
                (0.0, 0.0)
            };
            amplitude.push((re * re + im * im).sqrt());
            phase.push(im.atan2(re));
        }
    }
    let slice_comp_label = if n_ch == 1 {
        component_name_str(component).to_string()
    } else if matches!(component, TrajectoryComponent::Transverse) {
        if best_ch == 0 {
            "transverse_1".to_string()
        } else {
            "transverse_2".to_string()
        }
    } else {
        comp_names
            .get(best_ch)
            .cloned()
            .unwrap_or_else(|| component_name_str(component).to_string())
    };
    let slice_2d = TrajectoryModeSlice2D {
        amplitude,
        phase,
        nx,
        ny,
        focus_frequency_hz: focus_freqs[0],
        mode_wavevector_rad_per_m: spec.mode_wavevector_rad_per_m.clone(),
        cell_size_m: Some(cell_size_eff),
        component: Some(slice_comp_label),
        m0_dir: Some(basis.m0),
    };

    let volumes_3d = if spec.extract_mode_3d || focus_freqs.len() > 1 {
        let stride = n_cells * n_ch;
        let vols = focus_freqs
            .iter()
            .enumerate()
            .map(|(fi, &f_hz)| {
                let start = fi * stride;
                let end = (start + stride).min(modes_re.len());
                TrajectoryModeVolume3D {
                    focus_frequency_hz: f_hz,
                    mode_wavevector_rad_per_m: spec.mode_wavevector_rad_per_m.clone(),
                    nx,
                    ny,
                    nz,
                    cell_size_m: cell_size_eff,
                    components: comp_names.clone(),
                    re: modes_re[start..end].to_vec(),
                    im: modes_im[start..end].to_vec(),
                    m0_dir: Some(basis.m0),
                }
            })
            .collect();
        Some(vols)
    } else {
        None
    };

    Ok((Some(slice_2d), volumes_3d))
}

#[allow(clippy::too_many_arguments)]
fn run_fem_weighted_temporal_fft(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    first_frame: &[f64],
    basis: TransverseBasis,
    t_idx_start: usize,
    n_t: usize,
    dt_s: f64,
    stride_t: usize,
    reference_m0_roi: Option<&[f64]>,
    fem_weights: &[f64],
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let t_start_wall = Instant::now();
    if spec.compute_device == TrajectoryComputeDevice::Gpu {
        return Err(ApiError::with_status_and_code(
            StatusCode::UNPROCESSABLE_ENTITY,
            "gpu_unsupported_for_operation",
            "Weighted FEM temporal_fft does not yet support compute_device='gpu'; select 'cpu' or 'auto'.",
        ));
    }

    let n_nodes = layout.nx;
    let mut active_nodes: Vec<(usize, f64)> = Vec::new();
    let mut w_total = 0.0f64;
    for (nid, &w) in fem_weights.iter().enumerate().take(n_nodes) {
        if w > 0.0 && w.is_finite() {
            active_nodes.push((nid, w));
            w_total += w;
        }
    }
    if active_nodes.is_empty() || w_total <= 0.0 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "empty_target_mask",
            "Selected FEM target scope has zero active weighted nodes.",
        ));
    }
    for (_, w) in &mut active_nodes {
        *w /= w_total;
    }

    let st = stride_t.max(1);
    let nt = n_t.div_ceil(st);
    let dt_eff = dt_s * (st as f64);
    let (channels, is_transverse) = resolve_component_indices(spec.component, 3);
    let n_ch = channels.len();
    let chi_ch = select_chi_channel(&channels, basis.e1, basis.e2);
    let n_active = active_nodes.len();

    // Filter FEM DOFs BEFORE allocating traces: stream only active nodes!
    let mut active_traces = vec![0.0f64; n_active * n_ch * nt];
    for (ti, step) in (0..n_t).step_by(st).enumerate() {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        for (ai, &(nid, _)) in active_nodes.iter().enumerate() {
            let v = layout.cell_vector(frame_ref, nid, 0, 0);
            for ch_i in 0..n_ch {
                let sample = if is_transverse {
                    if ch_i == 0 {
                        dot3(v, basis.e1)
                    } else {
                        dot3(v, basis.e2)
                    }
                } else {
                    v[channels[ch_i]]
                };
                active_traces[(ai * n_ch + ch_i) * nt + ti] = sample;
            }
        }
    }

    active_traces
        .par_chunks_mut(n_ch * nt)
        .enumerate()
        .for_each(|(ai, dst)| {
            let nid = active_nodes[ai].0;
            for ch_i in 0..n_ch {
                let tr = &mut dst[ch_i * nt..(ch_i + 1) * nt];
                let r0 = reference_m0_roi.map_or(0.0, |ref_v| {
                    let rb = nid * 3;
                    if rb + 2 < ref_v.len() {
                        let rv = [ref_v[rb], ref_v[rb + 1], ref_v[rb + 2]];
                        if is_transverse {
                            if ch_i == 0 {
                                dot3(rv, basis.e1)
                            } else {
                                dot3(rv, basis.e2)
                            }
                        } else {
                            rv[channels[ch_i]]
                        }
                    } else {
                        0.0
                    }
                });
                apply_baseline_and_detrend_1d(tr, spec.baseline, spec.detrend, r0);
            }
        });

    let window = build_window_with_param(spec.window, nt, spec.window_param);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let w_sum = window.iter().sum::<f64>().max(1.0e-30);
    let n_fft = nt * (spec.zero_pad_factor as usize);
    let df_hz = 1.0 / (n_fft as f64 * dt_eff);
    let n_freq = n_fft / 2 + 1;
    let has_nyquist = n_fft % 2 == 0;

    let frequencies_hz: Vec<f64> = (0..n_freq).map(|k| k as f64 * df_hz).collect();
    let mut psd = vec![0.0f64; n_freq];
    let mut power_spectrum = vec![0.0f64; n_freq];
    let mut amplitude_spectrum = vec![0.0f64; n_freq];
    let mut chi_real = vec![0.0f64; n_freq];
    let mut chi_imag = vec![0.0f64; n_freq];

    if spec.fft_method == TrajectoryFftMethod::CoherentMean {
        let mut mean_tr = vec![vec![0.0f64; nt]; n_ch];
        for (ai, &(_, w)) in active_nodes.iter().enumerate() {
            for ch_i in 0..n_ch {
                let tr = &active_traces[(ai * n_ch + ch_i) * nt..(ai * n_ch + ch_i + 1) * nt];
                for t in 0..nt {
                    mean_tr[ch_i][t] += w * tr[t];
                }
            }
        }
        if is_transverse {
            let spec_z = fft_1d_complex_forward_padded(&mean_tr[0], &mean_tr[1], &window, n_fft);
            for k in 0..n_freq {
                let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                let one_sided = if is_edge { 1.0 } else { 2.0 };
                let neg_idx = (n_fft - k) % n_fft;
                let p_sq = if is_edge {
                    spec_z[k].norm_sqr()
                } else {
                    spec_z[k].norm_sqr() + spec_z[neg_idx].norm_sqr()
                };
                psd[k] = dt_eff * p_sq / w_power;
                power_spectrum[k] = psd[k] * df_hz;
                amplitude_spectrum[k] = p_sq.sqrt() / w_sum;
                let x1 = (spec_z[k] + spec_z[neg_idx].conj()) * 0.5;
                chi_real[k] = x1.re * (one_sided / w_sum);
                chi_imag[k] = -x1.im * (one_sided / w_sum);
            }
        } else {
            let mut amp_sq = vec![0.0f64; n_freq];
            for ch_i in 0..n_ch {
                let sp = fft_1d_forward_padded(&mean_tr[ch_i], &window, n_fft);
                for k in 0..n_freq {
                    let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                    let one_sided = if is_edge { 1.0 } else { 2.0 };
                    let p_sq = sp[k].norm_sqr();
                    psd[k] += one_sided * dt_eff * p_sq / w_power;
                    amp_sq[k] += (one_sided * one_sided) * p_sq / (w_sum * w_sum);
                    if ch_i == chi_ch {
                        chi_real[k] = sp[k].re * (one_sided / w_sum);
                        chi_imag[k] = -sp[k].im * (one_sided / w_sum);
                    }
                }
            }
            for k in 0..n_freq {
                power_spectrum[k] = psd[k] * df_hz;
                amplitude_spectrum[k] = amp_sq[k].max(0.0).sqrt();
            }
        }
    } else {
        let mut planner = FftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(n_fft);
        let (acc_psd, acc_amp2, acc_cr, acc_ci) = (0..n_active)
            .into_par_iter()
            .fold(
                || {
                    (
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![Complex::new(0.0, 0.0); n_fft],
                    )
                },
                |(mut lp, mut la, mut lcr, mut lci, mut buf), ai| {
                    let w = active_nodes[ai].1;
                    if is_transverse {
                        let tr0 = &active_traces[(ai * n_ch) * nt..(ai * n_ch + 1) * nt];
                        let tr1 = &active_traces[(ai * n_ch + 1) * nt..(ai * n_ch + 2) * nt];
                        buf.fill(Complex::new(0.0, 0.0));
                        for t in 0..nt {
                            buf[t] = Complex::new(tr0[t] * window[t], tr1[t] * window[t]);
                        }
                        fft.process(&mut buf);
                        for k in 0..n_freq {
                            let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                            let one_sided = if is_edge { 1.0 } else { 2.0 };
                            let neg_idx = (n_fft - k) % n_fft;
                            let p_sq = if is_edge {
                                buf[k].norm_sqr()
                            } else {
                                buf[k].norm_sqr() + buf[neg_idx].norm_sqr()
                            };
                            lp[k] += (dt_eff * p_sq / w_power) * w;
                            la[k] += (p_sq / (w_sum * w_sum)) * w;
                            let x1 = (buf[k] + buf[neg_idx].conj()) * 0.5;
                            lcr[k] += x1.re * (one_sided / w_sum) * w;
                            lci[k] += -x1.im * (one_sided / w_sum) * w;
                        }
                    } else {
                        for ch_i in 0..n_ch {
                            let tr = &active_traces[(ai * n_ch + ch_i) * nt..(ai * n_ch + ch_i + 1) * nt];
                            buf.fill(Complex::new(0.0, 0.0));
                            for t in 0..nt {
                                buf[t] = Complex::new(tr[t] * window[t], 0.0);
                            }
                            fft.process(&mut buf);
                            for k in 0..n_freq {
                                let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                                let one_sided = if is_edge { 1.0 } else { 2.0 };
                                let p_sq = buf[k].norm_sqr();
                                lp[k] += (one_sided * dt_eff * p_sq / w_power) * w;
                                la[k] += ((one_sided * one_sided) * p_sq / (w_sum * w_sum)) * w;
                                if ch_i == chi_ch {
                                    lcr[k] += buf[k].re * (one_sided / w_sum) * w;
                                    lci[k] += -buf[k].im * (one_sided / w_sum) * w;
                                }
                            }
                        }
                    }
                    (lp, la, lcr, lci, buf)
                },
            )
            .map(|(p, a, cr, ci, _)| (p, a, cr, ci))
            .reduce(
                || {
                    (
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                    )
                },
                |(mut ap, mut aa, mut acr, mut aci), (bp, ba, bcr, bci)| {
                    for k in 0..n_freq {
                        ap[k] += bp[k];
                        aa[k] += ba[k];
                        acr[k] += bcr[k];
                        aci[k] += bci[k];
                    }
                    (ap, aa, acr, aci)
                },
            );
        for k in 0..n_freq {
            psd[k] = acc_psd[k];
            power_spectrum[k] = acc_psd[k] * df_hz;
            amplitude_spectrum[k] = acc_amp2[k].max(0.0).sqrt();
            chi_real[k] = acc_cr[k];
            chi_imag[k] = acc_ci[k];
        }
    }

    for k in 0..n_freq {
        let f_hz = frequencies_hz[k];
        let suppress = (spec.remove_dc_bin && k == 0)
            || spec.f_min_hz.is_some_and(|lo| f_hz < lo)
            || spec.f_max_hz.is_some_and(|hi| f_hz > hi);
        if suppress {
            psd[k] = 0.0;
            power_spectrum[k] = 0.0;
            amplitude_spectrum[k] = 0.0;
            chi_real[k] = 0.0;
            chi_imag[k] = 0.0;
        }
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let explicit_focus: Vec<f64> = if !spec.focus_frequencies_hz.is_empty() {
        spec.focus_frequencies_hz
            .iter()
            .copied()
            .filter(|f| f.is_finite() && *f >= 0.0)
            .collect()
    } else if let Some(f) = spec.focus_frequency_hz.filter(|f| f.is_finite() && *f >= 0.0) {
        vec![f]
    } else {
        Vec::new()
    };
    let focus_used: Vec<f64> = if !explicit_focus.is_empty() {
        explicit_focus
    } else {
        vec![peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0)]
    };

    let mode_volumes_3d = if spec.extract_mode_3d || focus_used.len() > 1 {
        let f_nyq = 0.5 / dt_eff;
        let comp_names = component_channel_names(spec.component, 3);
        let vols: Vec<TrajectoryModeVolume3D> = focus_used
            .iter()
            .map(|&f0| {
                let is_edge =
                    f0.abs() <= 0.5 * df_hz || (has_nyquist && (f0 - f_nyq).abs() <= 0.5 * df_hz);
                let sc = (if is_edge { 1.0 } else { 2.0 }) / w_sum;
                let ph: Vec<Complex<f64>> = (0..nt)
                    .map(|t| {
                        let ang = -2.0 * PI * f0 * (t as f64) * dt_eff;
                        Complex::new(ang.cos(), ang.sin()) * window[t]
                    })
                    .collect();
                let active_vals: Vec<(usize, Vec<f64>, Vec<f64>)> = (0..n_active)
                    .into_par_iter()
                    .map(|ai| {
                        let nid = active_nodes[ai].0;
                        let mut re_v = vec![0.0f64; n_ch];
                        let mut im_v = vec![0.0f64; n_ch];
                        for ch_i in 0..n_ch {
                            let tr = &active_traces[(ai * n_ch + ch_i) * nt..(ai * n_ch + ch_i + 1) * nt];
                            let mut acc = Complex::new(0.0f64, 0.0f64);
                            for t in 0..nt {
                                acc += ph[t] * tr[t];
                            }
                            let scaled = acc * sc;
                            re_v[ch_i] = scaled.re;
                            im_v[ch_i] = scaled.im;
                        }
                        (nid, re_v, im_v)
                    })
                    .collect();
                let mut re = vec![0.0f64; n_nodes * n_ch];
                let mut im = vec![0.0f64; n_nodes * n_ch];
                for (nid, re_v, im_v) in active_vals {
                    for ch_i in 0..n_ch {
                        re[nid * n_ch + ch_i] = re_v[ch_i];
                        im[nid * n_ch + ch_i] = im_v[ch_i];
                    }
                }
                TrajectoryModeVolume3D {
                    focus_frequency_hz: f0,
                    mode_wavevector_rad_per_m: None,
                    nx: n_nodes,
                    ny: 1,
                    nz: 1,
                    cell_size_m: DEFAULT_CELL_SIZE_M,
                    components: comp_names.clone(),
                    re,
                    im,
                    m0_dir: Some(basis.m0),
                }
            })
            .collect();
        Some(vols)
    } else {
        None
    };

    let elapsed_ms = t_start_wall.elapsed().as_secs_f64() * 1000.0;
    Ok(TrajectoryPostprocessResult {
        cache_key: cache_key.to_string(),
        cached: false,
        operation: TrajectoryOperation::TemporalFft,
        frequencies_hz,
        psd,
        chi_real,
        chi_imag,
        peaks,
        k_axis_rad_per_m: Vec::new(),
        k2_axis_rad_per_m: Vec::new(),
        heatmap_2d: None,
        surface_3d_freq_hz: None,
        mode_slice_2d: None,
        mode_volumes_3d,
        fem_nodal: Some(true),
        folded_k_axis_rad_per_m: None,
        folded_heatmap_2d: None,
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(dt_eff),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: Some(amplitude_spectrum),
        power_spectrum: Some(power_spectrum),
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
        effective_grid_shape: None,
        effective_cell_size_m: None,
        effective_nt: Some(nt),
        als_baseline: None,
        compute_telemetry: Some(PostprocessComputeTelemetry {
            requested_device: device_policy_label(spec.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_rayon_fem_weighted_fft".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: None,
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms,
        }),
        resolved_target: None,
        simulation_provenance: None,
    })
}

// ----------------------------------------------------------------------------
// Operation 1: Temporal FFT (Method 1 & 2 + GPU/CPU VRAM-guarded + 2D/3D Modes)
// ----------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn run_temporal_fft(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    roi: SpatialRoi,
    first_frame: &[f64],
    basis: TransverseBasis,
    t_idx_start: usize,
    n_t: usize,
    dt_s: f64,
    cell_size_m: [f64; 3],
    strides: [usize; 4],
    reference_m0_roi: Option<&[f64]>,
    fdm_active_mask_roi: Option<&[u8]>,
    fem_weights: Option<&[f64]>,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    if let Some(weights) = fem_weights {
        return run_fem_weighted_temporal_fft(
            provider,
            layout,
            first_frame,
            basis,
            t_idx_start,
            n_t,
            dt_s,
            strides[0],
            reference_m0_roi,
            weights,
            spec,
            cache_key,
            python_script,
        );
    }

    let t_start_wall = Instant::now();
    let [stride_t, stride_z, stride_y, stride_x] = strides;
    let dt_packed = dt_s * (stride_t.max(1) as f64);

    // Stream strided frames once into canonical [nt_s, nz_roi, ny_roi, nx_roi, 3] f64.
    let (packed_raw, nt_packed) = pack_roi_tzyxc_f64(
        provider,
        layout,
        roi,
        first_frame,
        t_idx_start,
        n_t,
        stride_t,
    )?;

    let explicit_focus: Vec<f64> = if !spec.focus_frequencies_hz.is_empty() {
        spec.focus_frequencies_hz
            .iter()
            .copied()
            .filter(|f| f.is_finite() && *f >= 0.0)
            .collect()
    } else if let Some(f) = spec.focus_frequency_hz.filter(|f| f.is_finite() && *f >= 0.0) {
        vec![f]
    } else {
        Vec::new()
    };

    let (ffi_grid, ffi_pre) = build_ffi_grid_and_pre(
        nt_packed,
        roi,
        dt_packed,
        cell_size_m,
        [stride_z, stride_y, stride_x],
        basis,
        spec,
    );
    let native_params = NativeTemporalFftParams {
        grid: ffi_grid,
        pre: ffi_pre,
        fft_method: spec.fft_method,
        compute_device: spec.compute_device,
        vram_budget_override_bytes: spec
            .vram_budget_mb
            .map_or(0, |mb| mb.saturating_mul(1024 * 1024)),
    };

    // Fast path: Native C++/CUDA cuFFT engine (automatically GPU full -> GPU tiled -> CPU OpenMP/MKL).
    if let Some(mut native) = try_native_temporal_fft(
        &native_params,
        &packed_raw,
        reference_m0_roi,
        fdm_active_mask_roi,
        &explicit_focus,
    )? {
        let peaks = detect_spectral_peaks(&native.frequencies_hz, &native.psd);
        let (focus_used, mut modes_re, mut modes_im) = if !explicit_focus.is_empty() {
            (explicit_focus, native.modes_re, native.modes_im)
        } else {
            let auto_focus = peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0);
            let focus_list = vec![auto_focus];
            if let Some(mode_pass) = try_native_temporal_fft(
                &native_params,
                &packed_raw,
                reference_m0_roi,
                fdm_active_mask_roi,
                &focus_list,
            )? {
                native.telemetry.elapsed_ms += mode_pass.telemetry.elapsed_ms;
                (focus_list, mode_pass.modes_re, mode_pass.modes_im)
            } else {
                (focus_list, Vec::new(), Vec::new())
            }
        };

        let active_mask_eff = fdm_active_mask_roi.map(|m| {
            resample_active_mask_only(
                m,
                roi.nz(),
                roi.ny(),
                roi.nx(),
                [stride_z, stride_y, stride_x],
                spec.downsample_shape,
            )
        });
        let (mode_slice_2d, mode_volumes_3d) = build_mode_outputs_from_packed(
            &focus_used,
            &mut modes_re,
            &mut modes_im,
            active_mask_eff.as_deref(),
            native.nx_eff,
            native.ny_eff,
            native.nz_eff,
            native.n_out_components,
            native.cell_size_eff_m,
            basis,
            spec,
        )?;

        return Ok(TrajectoryPostprocessResult {
            cache_key: cache_key.to_string(),
            cached: false,
            operation: TrajectoryOperation::TemporalFft,
            frequencies_hz: native.frequencies_hz,
            psd: native.psd,
            chi_real: native.chi_real,
            chi_imag: native.chi_imag,
            peaks,
            k_axis_rad_per_m: Vec::new(),
            k2_axis_rad_per_m: Vec::new(),
            heatmap_2d: None,
            surface_3d_freq_hz: None,
            mode_slice_2d,
            mode_volumes_3d,
            fem_nodal: None,
            folded_k_axis_rad_per_m: None,
            folded_heatmap_2d: None,
            stft_times_s: Vec::new(),
            core_trajectory: None,
            python_script,
            persisted_artifact_path: None,
            dt_s_effective: Some(native.dt_eff_s),
            n_fft: Some(native.n_fft),
            psd_unit: Some("1/Hz".to_string()),
            amplitude_spectrum: Some(native.amplitude_spectrum),
            power_spectrum: Some(native.power_spectrum),
            spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
            time_sampling_method: Some("uniform_measured".to_string()),
            effective_grid_shape: Some([native.nx_eff, native.ny_eff, native.nz_eff]),
            effective_cell_size_m: Some(native.cell_size_eff_m),
            effective_nt: Some(native.nt_eff),
            als_baseline: None,
            compute_telemetry: Some(native.telemetry),
            resolved_target: None,
            simulation_provenance: None,
        });
    }

    // Rayon multi-threaded Rust fallback (100% mathematical parity with C++/CUDA engine).
    let rs = resample_tzyxc_grid(
        &packed_raw,
        reference_m0_roi,
        fdm_active_mask_roi,
        nt_packed,
        roi.nz(),
        roi.ny(),
        roi.nx(),
        dt_packed,
        cell_size_m,
        [stride_z, stride_y, stride_x],
        spec.downsample_shape,
    )?;
    let nt = rs.nt;
    let nz = rs.nz;
    let ny = rs.ny;
    let nx = rs.nx;
    let n_cells = nz * ny * nx;
    let active_mask = rs.active_mask.as_deref();
    let n_active = active_mask.map_or(n_cells, |m| m.iter().filter(|&&v| v != 0).count());
    if n_active == 0 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "empty_target_mask",
            "Target active_mask contains zero active cells.",
        ));
    }
    let (channels, is_transverse) = resolve_component_indices(spec.component, 3);
    let n_ch = channels.len();
    let chi_ch = select_chi_channel(&channels, basis.e1, basis.e2);

    // Extract per-cell traces [n_cells * n_ch * nt] and apply baseline + detrend in parallel (active cells only).
    let mut cell_traces = vec![0.0f64; n_cells * n_ch * nt];
    let frame_stride = n_cells * 3;
    cell_traces
        .par_chunks_mut(n_ch * nt)
        .enumerate()
        .for_each(|(cell, dst)| {
            if active_mask.is_some_and(|m| m[cell] == 0) {
                return;
            }
            for ch_i in 0..n_ch {
                let tr = &mut dst[ch_i * nt..(ch_i + 1) * nt];
                for t in 0..nt {
                    let base = t * frame_stride + cell * 3;
                    let v = [rs.data[base], rs.data[base + 1], rs.data[base + 2]];
                    tr[t] = if is_transverse {
                        if ch_i == 0 {
                            dot3(v, basis.e1)
                        } else {
                            dot3(v, basis.e2)
                        }
                    } else {
                        v[channels[ch_i]]
                    };
                }
                let r0 = if let Some(ref_v) = rs.ref_m0.as_ref() {
                    let rb = cell * 3;
                    let rv = [ref_v[rb], ref_v[rb + 1], ref_v[rb + 2]];
                    if is_transverse {
                        if ch_i == 0 {
                            dot3(rv, basis.e1)
                        } else {
                            dot3(rv, basis.e2)
                        }
                    } else {
                        rv[channels[ch_i]]
                    }
                } else {
                    0.0
                };
                apply_baseline_and_detrend_1d(tr, spec.baseline, spec.detrend, r0);
            }
        });

    let window = build_window_with_param(spec.window, nt, spec.window_param);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let w_sum = window.iter().sum::<f64>().max(1.0e-30);
    let n_fft = nt * (spec.zero_pad_factor as usize);
    let df_hz = 1.0 / (n_fft as f64 * rs.dt_eff);
    let n_freq = n_fft / 2 + 1;
    let has_nyquist = n_fft % 2 == 0;
    let inv_active = 1.0 / (n_active as f64);

    let frequencies_hz: Vec<f64> = (0..n_freq).map(|k| k as f64 * df_hz).collect();
    let mut psd = vec![0.0f64; n_freq];
    let mut power_spectrum = vec![0.0f64; n_freq];
    let mut amplitude_spectrum = vec![0.0f64; n_freq];
    let mut chi_real = vec![0.0f64; n_freq];
    let mut chi_imag = vec![0.0f64; n_freq];

    if spec.fft_method == TrajectoryFftMethod::CoherentMean {
        let mut mean_tr = vec![vec![0.0f64; nt]; n_ch];
        for cell in 0..n_cells {
            if active_mask.is_some_and(|m| m[cell] == 0) {
                continue;
            }
            for ch_i in 0..n_ch {
                let tr = &cell_traces[(cell * n_ch + ch_i) * nt..(cell * n_ch + ch_i + 1) * nt];
                for t in 0..nt {
                    mean_tr[ch_i][t] += tr[t] * inv_active;
                }
            }
        }
        if is_transverse {
            let spec_z = fft_1d_complex_forward_padded(&mean_tr[0], &mean_tr[1], &window, n_fft);
            for k in 0..n_freq {
                let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                let one_sided = if is_edge { 1.0 } else { 2.0 };
                let neg_idx = (n_fft - k) % n_fft;
                let p_sq = if is_edge {
                    spec_z[k].norm_sqr()
                } else {
                    spec_z[k].norm_sqr() + spec_z[neg_idx].norm_sqr()
                };
                psd[k] = rs.dt_eff * p_sq / w_power;
                power_spectrum[k] = psd[k] * df_hz;
                amplitude_spectrum[k] = p_sq.sqrt() / w_sum;
                let x1 = (spec_z[k] + spec_z[neg_idx].conj()) * 0.5;
                chi_real[k] = x1.re * (one_sided / w_sum);
                chi_imag[k] = -x1.im * (one_sided / w_sum);
            }
        } else {
            let mut amp_sq = vec![0.0f64; n_freq];
            for ch_i in 0..n_ch {
                let sp = fft_1d_forward_padded(&mean_tr[ch_i], &window, n_fft);
                for k in 0..n_freq {
                    let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                    let one_sided = if is_edge { 1.0 } else { 2.0 };
                    let p_sq = sp[k].norm_sqr();
                    psd[k] += one_sided * rs.dt_eff * p_sq / w_power;
                    amp_sq[k] += (one_sided * one_sided) * p_sq / (w_sum * w_sum);
                    if ch_i == chi_ch {
                        chi_real[k] = sp[k].re * (one_sided / w_sum);
                        chi_imag[k] = -sp[k].im * (one_sided / w_sum);
                    }
                }
            }
            for k in 0..n_freq {
                power_spectrum[k] = psd[k] * df_hz;
                amplitude_spectrum[k] = amp_sq[k].max(0.0).sqrt();
            }
        }
    } else {
        // Method 2: Incoherent power <|FFT(m(r, t))|^2>_r using Rayon across active spatial cells!
        let mut planner = FftPlanner::<f64>::new();
        let fft = planner.plan_fft_forward(n_fft);
        let (acc_psd, acc_amp2, acc_cr, acc_ci) = (0..n_cells)
            .into_par_iter()
            .fold(
                || {
                    (
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![Complex::new(0.0, 0.0); n_fft],
                    )
                },
                |(mut lp, mut la, mut lcr, mut lci, mut buf), cell| {
                    if active_mask.is_some_and(|m| m[cell] == 0) {
                        return (lp, la, lcr, lci, buf);
                    }
                    if is_transverse {
                        let tr0 = &cell_traces[(cell * n_ch) * nt..(cell * n_ch + 1) * nt];
                        let tr1 = &cell_traces[(cell * n_ch + 1) * nt..(cell * n_ch + 2) * nt];
                        buf.fill(Complex::new(0.0, 0.0));
                        for t in 0..nt {
                            buf[t] = Complex::new(tr0[t] * window[t], tr1[t] * window[t]);
                        }
                        fft.process(&mut buf);
                        for k in 0..n_freq {
                            let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                            let one_sided = if is_edge { 1.0 } else { 2.0 };
                            let neg_idx = (n_fft - k) % n_fft;
                            let p_sq = if is_edge {
                                buf[k].norm_sqr()
                            } else {
                                buf[k].norm_sqr() + buf[neg_idx].norm_sqr()
                            };
                            lp[k] += (rs.dt_eff * p_sq / w_power) * inv_active;
                            la[k] += (p_sq / (w_sum * w_sum)) * inv_active;
                            let x1 = (buf[k] + buf[neg_idx].conj()) * 0.5;
                            lcr[k] += x1.re * (one_sided / w_sum) * inv_active;
                            lci[k] += -x1.im * (one_sided / w_sum) * inv_active;
                        }
                    } else {
                        for ch_i in 0..n_ch {
                            let tr = &cell_traces[(cell * n_ch + ch_i) * nt..(cell * n_ch + ch_i + 1) * nt];
                            buf.fill(Complex::new(0.0, 0.0));
                            for t in 0..nt {
                                buf[t] = Complex::new(tr[t] * window[t], 0.0);
                            }
                            fft.process(&mut buf);
                            for k in 0..n_freq {
                                let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
                                let one_sided = if is_edge { 1.0 } else { 2.0 };
                                let p_sq = buf[k].norm_sqr();
                                lp[k] += (one_sided * rs.dt_eff * p_sq / w_power) * inv_active;
                                la[k] += ((one_sided * one_sided) * p_sq / (w_sum * w_sum)) * inv_active;
                                if ch_i == chi_ch {
                                    lcr[k] += buf[k].re * (one_sided / w_sum) * inv_active;
                                    lci[k] += -buf[k].im * (one_sided / w_sum) * inv_active;
                                }
                            }
                        }
                    }
                    (lp, la, lcr, lci, buf)
                },
            )
            .map(|(p, a, cr, ci, _)| (p, a, cr, ci))
            .reduce(
                || {
                    (
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                        vec![0.0f64; n_freq],
                    )
                },
                |(mut ap, mut aa, mut acr, mut aci), (bp, ba, bcr, bci)| {
                    for k in 0..n_freq {
                        ap[k] += bp[k];
                        aa[k] += ba[k];
                        acr[k] += bcr[k];
                        aci[k] += bci[k];
                    }
                    (ap, aa, acr, aci)
                },
            );
        for k in 0..n_freq {
            psd[k] = acc_psd[k];
            power_spectrum[k] = acc_psd[k] * df_hz;
            amplitude_spectrum[k] = acc_amp2[k].max(0.0).sqrt();
            chi_real[k] = acc_cr[k];
            chi_imag[k] = acc_ci[k];
        }
    }

    // Apply optional DC bin suppression & frequency band cutoffs
    for k in 0..n_freq {
        let f_hz = frequencies_hz[k];
        let suppress = (spec.remove_dc_bin && k == 0)
            || spec.f_min_hz.is_some_and(|lo| f_hz < lo)
            || spec.f_max_hz.is_some_and(|hi| f_hz > hi);
        if suppress {
            psd[k] = 0.0;
            power_spectrum[k] = 0.0;
            amplitude_spectrum[k] = 0.0;
            chi_real[k] = 0.0;
            chi_imag[k] = 0.0;
        }
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let focus_used: Vec<f64> = if !explicit_focus.is_empty() {
        explicit_focus
    } else {
        vec![peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0)]
    };

    // Extract simultaneous 3D complex vector modes at every focus frequency using Rayon (active cells only)!
    let f_nyq = 0.5 / rs.dt_eff;
    let n_focus = focus_used.len();
    let amp_scales: Vec<f64> = focus_used
        .iter()
        .map(|&f0| {
            let is_edge =
                f0.abs() <= 0.5 * df_hz || (has_nyquist && (f0 - f_nyq).abs() <= 0.5 * df_hz);
            (if is_edge { 1.0 } else { 2.0 }) / w_sum
        })
        .collect();
    let phase_tables: Vec<Vec<Complex<f64>>> = focus_used
        .iter()
        .map(|&f0| {
            (0..nt)
                .map(|t| {
                    let ang = -2.0 * PI * f0 * (t as f64) * rs.dt_eff;
                    Complex::new(ang.cos(), ang.sin()) * window[t]
                })
                .collect()
        })
        .collect();

    let mut modes_re = vec![0.0f64; n_focus * n_cells * n_ch];
    let mut modes_im = vec![0.0f64; n_focus * n_cells * n_ch];
    for fi in 0..n_focus {
        let ph = &phase_tables[fi];
        let sc = amp_scales[fi];
        let base_f = fi * n_cells * n_ch;
        let out_slice_re = &mut modes_re[base_f..base_f + n_cells * n_ch];
        let out_slice_im = &mut modes_im[base_f..base_f + n_cells * n_ch];
        out_slice_re
            .par_chunks_mut(n_ch)
            .zip(out_slice_im.par_chunks_mut(n_ch))
            .enumerate()
            .for_each(|(cell, (re_c, im_c))| {
                if active_mask.is_some_and(|m| m[cell] == 0) {
                    return;
                }
                for ch_i in 0..n_ch {
                    let tr = &cell_traces[(cell * n_ch + ch_i) * nt..(cell * n_ch + ch_i + 1) * nt];
                    let mut acc = Complex::new(0.0f64, 0.0f64);
                    for t in 0..nt {
                        acc += ph[t] * tr[t];
                    }
                    let scaled = acc * sc;
                    re_c[ch_i] = scaled.re;
                    im_c[ch_i] = scaled.im;
                }
            });
    }

    let (mode_slice_2d, mode_volumes_3d) = build_mode_outputs_from_packed(
        &focus_used,
        &mut modes_re,
        &mut modes_im,
        active_mask,
        nx,
        ny,
        nz,
        n_ch,
        rs.cell_size_eff,
        basis,
        spec,
    )?;

    let elapsed_ms = t_start_wall.elapsed().as_secs_f64() * 1000.0;
    Ok(TrajectoryPostprocessResult {
        cache_key: cache_key.to_string(),
        cached: false,
        operation: TrajectoryOperation::TemporalFft,
        frequencies_hz,
        psd,
        chi_real,
        chi_imag,
        peaks,
        k_axis_rad_per_m: Vec::new(),
        k2_axis_rad_per_m: Vec::new(),
        heatmap_2d: None,
        surface_3d_freq_hz: None,
        mode_slice_2d,
        mode_volumes_3d,
        fem_nodal: None,
        folded_k_axis_rad_per_m: None,
        folded_heatmap_2d: None,
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(rs.dt_eff),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: Some(amplitude_spectrum),
        power_spectrum: Some(power_spectrum),
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
        effective_grid_shape: Some([nx, ny, nz]),
        effective_cell_size_m: Some(rs.cell_size_eff),
        effective_nt: Some(nt),
        als_baseline: None,
        compute_telemetry: Some(PostprocessComputeTelemetry {
            requested_device: device_policy_label(spec.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_rayon_rustfft".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: (spec.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "native_postprocess_unlinked".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms,
        }),
        resolved_target: None,
        simulation_provenance: None,
    })
}

// ----------------------------------------------------------------------------
// Operation 2: 2D Space-Time FFT -> 1D Dispersion S(k, f)
// ----------------------------------------------------------------------------

fn fftshift_k_axis(n: usize, dx: f64) -> Vec<f64> {
    let half = (n / 2) as isize;
    let denom = (n as f64) * dx.max(1.0e-18);
    (0..n)
        .map(|j| {
            let signed = j as isize - half;
            2.0 * PI * (signed as f64) / denom
        })
        .collect()
}

fn fftshift_1d_slice(src: &[Complex<f64>]) -> Vec<Complex<f64>> {
    let n = src.len();
    let half = (n / 2) as isize;
    (0..n)
        .map(|j| {
            let signed = j as isize - half;
            let bin = if signed >= 0 {
                signed as usize
            } else {
                (signed + n as isize) as usize
            };
            src[bin]
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn run_dispersion_1d(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    roi: SpatialRoi,
    first_frame: &[f64],
    basis: TransverseBasis,
    t_idx_start: usize,
    n_t: usize,
    dt_s: f64,
    cell_size_m: [f64; 3],
    strides: [usize; 4],
    reference_m0_roi: Option<&[f64]>,
    fdm_active_mask_roi: Option<&[u8]>,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let t_start_wall = Instant::now();
    let [stride_t, stride_z, stride_y, stride_x] = strides;
    let dt_packed = dt_s * (stride_t.max(1) as f64);
    let angle_deg = spec.axis_angle_deg.unwrap_or(0.0);
    let k_zp = spec.k_zero_pad_factor.max(1) as usize;

    let (packed_raw, nt_packed) = pack_roi_tzyxc_f64(
        provider,
        layout,
        roi,
        first_frame,
        t_idx_start,
        n_t,
        stride_t,
    )?;

    let (ffi_grid, ffi_pre) = build_ffi_grid_and_pre(
        nt_packed,
        roi,
        dt_packed,
        cell_size_m,
        [stride_z, stride_y, stride_x],
        basis,
        spec,
    );
    let native_params = NativeDispersionParams {
        grid: ffi_grid,
        pre: ffi_pre,
        dim_mode: 1,
        axis_angle_deg: angle_deg,
        space_window: spec.space_window,
        space_window_param: spec.space_window_param.unwrap_or(-1.0),
        k_zero_pad_factor: k_zp as u32,
        orth_avg_mode: spec.orth_avg_mode,
        fold_period_m: spec.fold_period_m.unwrap_or(0.0),
        fold_agg: spec.fold_agg,
        focus_freq_hz: spec.focus_frequency_hz.unwrap_or(0.0),
        compute_device: spec.compute_device,
        vram_budget_override_bytes: spec
            .vram_budget_mb
            .map_or(0, |mb| mb.saturating_mul(1024 * 1024)),
    };

    if let Some(native) = try_native_dispersion(
        &native_params,
        &packed_raw,
        reference_m0_roi,
        fdm_active_mask_roi,
    )? {
        let n_freq = native.frequencies_hz.len();
        let peaks = detect_spectral_peaks(&native.frequencies_hz, &native.psd);
        let folded_heatmap_2d = native.folded_k_axis.as_ref().zip(native.folded_heatmap.as_ref()).map(
            |(fk, fh)| TrajectoryHeatmap2D {
                values: fh.clone(),
                shape: [n_freq, fk.len()],
            },
        );
        return Ok(TrajectoryPostprocessResult {
            cache_key: cache_key.to_string(),
            cached: false,
            operation: TrajectoryOperation::Dispersion1d,
            frequencies_hz: native.frequencies_hz,
            psd: native.psd,
            chi_real: Vec::new(),
            chi_imag: Vec::new(),
            peaks,
            k_axis_rad_per_m: native.k1_axis,
            k2_axis_rad_per_m: Vec::new(),
            heatmap_2d: Some(TrajectoryHeatmap2D {
                values: native.heatmap_2d,
                shape: [n_freq, native.nk1],
            }),
            surface_3d_freq_hz: None,
            mode_slice_2d: None,
            mode_volumes_3d: None,
            fem_nodal: None,
            folded_k_axis_rad_per_m: native.folded_k_axis,
            folded_heatmap_2d,
            stft_times_s: Vec::new(),
            core_trajectory: None,
            python_script,
            persisted_artifact_path: None,
            dt_s_effective: Some(native.dt_eff_s),
            n_fft: Some(native.n_fft),
            psd_unit: Some("1/Hz".to_string()),
            amplitude_spectrum: None,
            power_spectrum: None,
            spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
            time_sampling_method: Some("uniform_measured".to_string()),
            effective_grid_shape: Some([native.nx_eff, native.ny_eff, native.nz_eff]),
            effective_cell_size_m: Some(native.cell_size_eff_m),
            effective_nt: Some(native.nt_eff),
            als_baseline: None,
            compute_telemetry: Some(native.telemetry),
            resolved_target: None,
            simulation_provenance: None,
        });
    }

    // Rayon multi-threaded Rust fallback (matches C++/CUDA engine conventions).
    let rs = resample_tzyxc_grid(
        &packed_raw,
        reference_m0_roi,
        fdm_active_mask_roi,
        nt_packed,
        roi.nz(),
        roi.ny(),
        roi.nx(),
        dt_packed,
        cell_size_m,
        [stride_z, stride_y, stride_x],
        spec.downsample_shape,
    )?;
    let nt = rs.nt;
    let nz = rs.nz;
    let ny = rs.ny;
    let nx = rs.nx;
    let n_cells = nz * ny * nx;
    let active_mask = rs.active_mask.as_deref();
    let (channels, is_transverse) = resolve_component_indices(spec.component, 3);
    let n_ch = channels.len();
    let frame_stride = n_cells * 3;

    // Preprocess every active cell along time in parallel; inactive cells remain strictly zero.
    let mut cell_traces = vec![0.0f64; n_cells * n_ch * nt];
    cell_traces
        .par_chunks_mut(n_ch * nt)
        .enumerate()
        .for_each(|(cell, dst)| {
            if active_mask.is_some_and(|m| m[cell] == 0) {
                return;
            }
            for ch_i in 0..n_ch {
                let tr = &mut dst[ch_i * nt..(ch_i + 1) * nt];
                for t in 0..nt {
                    let b = t * frame_stride + cell * 3;
                    let v = [rs.data[b], rs.data[b + 1], rs.data[b + 2]];
                    tr[t] = if is_transverse {
                        if ch_i == 0 { dot3(v, basis.e1) } else { dot3(v, basis.e2) }
                    } else {
                        v[channels[ch_i]]
                    };
                }
                let r0 = rs.ref_m0.as_ref().map_or(0.0, |rv| {
                    let rb = cell * 3;
                    let v = [rv[rb], rv[rb + 1], rv[rb + 2]];
                    if is_transverse {
                        if ch_i == 0 { dot3(v, basis.e1) } else { dot3(v, basis.e2) }
                    } else {
                        v[channels[ch_i]]
                    }
                });
                apply_baseline_and_detrend_1d(tr, spec.baseline, spec.detrend, r0);
            }
        });

    let is_cell_active = |iz: usize, iy: usize, ix: usize| -> bool {
        let cell = (iz * ny + iy) * nx + ix;
        active_mask.is_none_or(|m| m[cell] != 0)
    };

    // Treat transverse as two real orthogonal channels (e1, e2) whose one-sided powers sum,
    // preserving right-handed LLG precession branches at (+k, +omega) instead of mapping them to -omega!
    let read_cell_t = |iz: usize, iy: usize, ix: usize, ch_i: usize, t: usize| -> Complex<f64> {
        let cell = (iz * ny + iy) * nx + ix;
        Complex::new(cell_traces[(cell * n_ch + ch_i) * nt + t], 0.0)
    };

    let n_eff_ch = n_ch;
    let window = build_window_with_param(spec.window, nt, spec.window_param);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let n_fft = nt * (spec.zero_pad_factor as usize);
    let df_hz = 1.0 / (n_fft as f64 * rs.dt_eff);
    let n_freq = n_fft / 2 + 1;
    let has_nyquist = n_fft % 2 == 0;
    let frequencies_hz: Vec<f64> = (0..n_freq).map(|i| i as f64 * df_hz).collect();

    let theta = angle_deg.to_radians();
    let cos_t = theta.cos();
    let sin_t = theta.sin();
    let use_pure_x = ny == 1 || sin_t.abs() < 1.0e-5;
    let use_pure_y = !use_pure_x && ny > 1 && cos_t.abs() < 1.0e-5;

    let mut planner = FftPlanner::<f64>::new();
    let ifft_t = planner.plan_fft_inverse(n_fft);

    let (k_axis_rad_per_m, mut heatmap) = if use_pure_x || use_pure_y {
        let n_prop = if use_pure_x { nx } else { ny };
        let n_orth_xy = if use_pure_x { ny } else { nx };
        let d_prop = if use_pure_x { rs.cell_size_eff[0] } else { rs.cell_size_eff[1] };
        let nk = n_prop * k_zp;
        let k_axis = fftshift_k_axis(nk, d_prop);
        let sw = build_window_with_param(spec.space_window, n_prop, spec.space_window_param);
        let sw_power = sw.iter().map(|v| v * v).sum::<f64>().max(1.0e-30);
        let norm_base = rs.dt_eff / (sw_power * (n_prop as f64) * w_power);
        let fft_k = planner.plan_fft_forward(nk);
        let incoherent_orth = spec.orth_avg_mode == TrajectoryOrthAvgMode::IncoherentPower;
        let active_lines: Vec<(usize, usize)> = if incoherent_orth {
            let mut lines = Vec::new();
            for iz in 0..nz {
                for io in 0..n_orth_xy {
                    let has_any = (0..n_prop).any(|ip| {
                        let (ix, iy) = if use_pure_x { (ip, io) } else { (io, ip) };
                        is_cell_active(iz, iy, ix)
                    });
                    if has_any {
                        lines.push((iz, io));
                    }
                }
            }
            if lines.is_empty() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "empty_target_mask",
                    "Target active_mask contains zero active propagation lines.",
                ));
            }
            lines
        } else {
            vec![(0, 0)]
        };
        let inv_lines = 1.0 / (active_lines.len().max(1) as f64);
        let mut heat = vec![0.0f64; n_freq * nk];

        for ch_i in 0..n_eff_ch {
            for &(iz_sel, io_sel) in &active_lines {
                let k_rows: Vec<Vec<Complex<f64>>> = (0..nt)
                    .into_par_iter()
                    .map(|t| {
                        let mut buf = vec![Complex::new(0.0, 0.0); nk];
                        for ip in 0..n_prop {
                            let v = if incoherent_orth {
                                let (ix, iy) = if use_pure_x { (ip, io_sel) } else { (io_sel, ip) };
                                if is_cell_active(iz_sel, iy, ix) {
                                    read_cell_t(iz_sel, iy, ix, ch_i, t)
                                } else {
                                    Complex::new(0.0, 0.0)
                                }
                            } else {
                                let mut s = Complex::new(0.0, 0.0);
                                let mut active_cnt = 0usize;
                                for iz in 0..nz {
                                    for io in 0..n_orth_xy {
                                        let (ix, iy) = if use_pure_x { (ip, io) } else { (io, ip) };
                                        if is_cell_active(iz, iy, ix) {
                                            s += read_cell_t(iz, iy, ix, ch_i, t);
                                            active_cnt += 1;
                                        }
                                    }
                                }
                                if active_cnt > 0 {
                                    s / (active_cnt as f64)
                                } else {
                                    Complex::new(0.0, 0.0)
                                }
                            };
                            buf[ip] = v * sw[ip];
                        }
                        if nk > 1 {
                            fft_k.process(&mut buf);
                        }
                        fftshift_1d_slice(&buf)
                    })
                    .collect();

                let cols_p: Vec<Vec<f64>> = (0..nk)
                    .into_par_iter()
                    .map(|ik| {
                        let mut tbuf = vec![Complex::new(0.0, 0.0); n_fft];
                        for t in 0..nt {
                            tbuf[t] = k_rows[t][ik] * window[t];
                        }
                        ifft_t.process(&mut tbuf);
                        (0..n_freq)
                            .map(|f| {
                                let one_sided = if f == 0 || (has_nyquist && f == n_freq - 1) {
                                    1.0
                                } else {
                                    2.0
                                };
                                one_sided * tbuf[f].norm_sqr() * norm_base * inv_lines
                            })
                            .collect()
                    })
                    .collect();

                for ik in 0..nk {
                    for f in 0..n_freq {
                        heat[f * nk + ik] += cols_p[ik][f];
                    }
                }
            }
        }
        (k_axis, heat)
    } else {
        // Arbitrary angle ray in 2D k-space
        let nkx = nx * k_zp;
        let nky = ny * k_zp;
        let kx_axis = fftshift_k_axis(nkx, rs.cell_size_eff[0]);
        let ky_axis = fftshift_k_axis(nky, rs.cell_size_eff[1]);
        let kx_max = PI / rs.cell_size_eff[0];
        let ky_max = PI / rs.cell_size_eff[1];
        let k_ray_max = (kx_max / cos_t.abs().max(1.0e-6)).min(ky_max / sin_t.abs().max(1.0e-6));
        let nk = nkx.max(nky);
        let k_axis: Vec<f64> = (0..nk)
            .map(|i| {
                if nk <= 1 {
                    0.0
                } else {
                    -k_ray_max + 2.0 * k_ray_max * (i as f64) / ((nk - 1) as f64)
                }
            })
            .collect();
        let dkx = if nkx > 1 { kx_axis[1] - kx_axis[0] } else { 1.0 };
        let dky = if nky > 1 { ky_axis[1] - ky_axis[0] } else { 1.0 };
        let swx = build_window_with_param(spec.space_window, nx, spec.space_window_param);
        let swy = build_window_with_param(spec.space_window, ny, spec.space_window_param);
        let mut swp = 0.0f64;
        for &vy in &swy {
            for &vx in &swx {
                swp += (vx * vy) * (vx * vy);
            }
        }
        let incoherent_z = spec.orth_avg_mode == TrajectoryOrthAvgMode::IncoherentPower && nz > 1;
        let active_z_planes: Vec<usize> = if incoherent_z {
            let planes: Vec<usize> = (0..nz)
                .filter(|&iz| {
                    (0..ny).any(|iy| (0..nx).any(|ix| is_cell_active(iz, iy, ix)))
                })
                .collect();
            if planes.is_empty() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "empty_target_mask",
                    "Target active_mask contains zero active z-planes.",
                ));
            }
            planes
        } else {
            vec![0]
        };
        let norm_base = rs.dt_eff
            / (swp.max(1.0e-30) * ((nx * ny) as f64) * w_power * (active_z_planes.len().max(1) as f64));
        let fft_x = planner.plan_fft_forward(nkx);
        let fft_y = planner.plan_fft_forward(nky);
        let hx = (nkx / 2) as isize;
        let hy = (nky / 2) as isize;
        let mut heat = vec![0.0f64; n_freq * nk];

        for ch_i in 0..n_eff_ch {
            for &zp in &active_z_planes {
                let k_rows: Vec<Vec<Complex<f64>>> = (0..nt)
                    .into_par_iter()
                    .map(|t| {
                        let mut plane = vec![Complex::new(0.0, 0.0); nky * nkx];
                        for iy in 0..ny {
                            for ix in 0..nx {
                                let val = if incoherent_z {
                                    if is_cell_active(zp, iy, ix) {
                                        read_cell_t(zp, iy, ix, ch_i, t)
                                    } else {
                                        Complex::new(0.0, 0.0)
                                    }
                                } else {
                                    let mut s = Complex::new(0.0, 0.0);
                                    let mut active_z = 0usize;
                                    for iz in 0..nz {
                                        if is_cell_active(iz, iy, ix) {
                                            s += read_cell_t(iz, iy, ix, ch_i, t);
                                            active_z += 1;
                                        }
                                    }
                                    if active_z > 0 {
                                        s / (active_z as f64)
                                    } else {
                                        Complex::new(0.0, 0.0)
                                    }
                                };
                                plane[iy * nkx + ix] = val * (swx[ix] * swy[iy]);
                            }
                        }
                        if nkx > 1 {
                            for iy in 0..ny {
                                fft_x.process(&mut plane[iy * nkx..(iy + 1) * nkx]);
                            }
                        }
                        if nky > 1 {
                            let mut col = vec![Complex::new(0.0, 0.0); nky];
                            for ix in 0..nkx {
                                for iy in 0..nky {
                                    col[iy] = plane[iy * nkx + ix];
                                }
                                fft_y.process(&mut col);
                                for iy in 0..nky {
                                    plane[iy * nkx + ix] = col[iy];
                                }
                            }
                        }
                        k_axis
                            .iter()
                            .map(|&kv| {
                                let ix_s = (((kv * cos_t - kx_axis[0]) / dkx).round() as isize)
                                    .clamp(0, (nkx - 1) as isize);
                                let iy_s = (((kv * sin_t - ky_axis[0]) / dky).round() as isize)
                                    .clamp(0, (nky - 1) as isize);
                                let sbx = ix_s - hx;
                                let sby = iy_s - hy;
                                let bx = if sbx >= 0 { sbx as usize } else { (sbx + nkx as isize) as usize };
                                let by = if sby >= 0 { sby as usize } else { (sby + nky as isize) as usize };
                                plane[by * nkx + bx]
                            })
                            .collect()
                    })
                    .collect();

                let cols_p: Vec<Vec<f64>> = (0..nk)
                    .into_par_iter()
                    .map(|ik| {
                        let mut tbuf = vec![Complex::new(0.0, 0.0); n_fft];
                        for t in 0..nt {
                            tbuf[t] = k_rows[t][ik] * window[t];
                        }
                        ifft_t.process(&mut tbuf);
                        (0..n_freq)
                            .map(|f| {
                                let one_sided = if f == 0 || (has_nyquist && f == n_freq - 1) {
                                    1.0
                                } else {
                                    2.0
                                };
                                one_sided * tbuf[f].norm_sqr() * norm_base
                            })
                            .collect()
                    })
                    .collect();

                for ik in 0..nk {
                    for f in 0..n_freq {
                        heat[f * nk + ik] += cols_p[ik][f];
                    }
                }
            }
        }
        (k_axis, heat)
    };

    let n_k = k_axis_rad_per_m.len();
    let parseval_scale = if use_pure_x || use_pure_y {
        let n_prop = if use_pure_x { nx } else { ny };
        (n_prop as f64) / (n_k.max(1) as f64)
    } else {
        1.0 / (n_k.max(1) as f64)
    };
    let mut psd = vec![0.0f64; n_freq];
    for f in 0..n_freq {
        let f_hz = frequencies_hz[f];
        let suppress = (spec.remove_dc_bin && f == 0)
            || spec.f_min_hz.is_some_and(|lo| f_hz < lo)
            || spec.f_max_hz.is_some_and(|hi| f_hz > hi);
        let mut rsum = 0.0f64;
        for ik in 0..n_k {
            if suppress {
                heatmap[f * n_k + ik] = 0.0;
            }
            rsum += heatmap[f * n_k + ik];
        }
        psd[f] = rsum * parseval_scale;
    }

    let (folded_k_axis_rad_per_m, folded_heatmap_2d) = if let Some(period_m) = spec.fold_period_m {
        if let Some((fk, fh)) =
            fold_1d_dispersion_rust(&heatmap, &k_axis_rad_per_m, n_freq, period_m, spec.fold_agg)
        {
            let fnk = fk.len();
            (
                Some(fk),
                Some(TrajectoryHeatmap2D {
                    values: fh,
                    shape: [n_freq, fnk],
                }),
            )
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let elapsed_ms = t_start_wall.elapsed().as_secs_f64() * 1000.0;
    Ok(TrajectoryPostprocessResult {
        cache_key: cache_key.to_string(),
        cached: false,
        operation: TrajectoryOperation::Dispersion1d,
        frequencies_hz,
        psd,
        chi_real: Vec::new(),
        chi_imag: Vec::new(),
        peaks,
        k_axis_rad_per_m,
        k2_axis_rad_per_m: Vec::new(),
        heatmap_2d: Some(TrajectoryHeatmap2D {
            values: heatmap,
            shape: [n_freq, n_k],
        }),
        surface_3d_freq_hz: None,
        mode_slice_2d: None,
        mode_volumes_3d: None,
        fem_nodal: None,
        folded_k_axis_rad_per_m,
        folded_heatmap_2d,
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(rs.dt_eff),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
        effective_grid_shape: Some([nx, ny, nz]),
        effective_cell_size_m: Some(rs.cell_size_eff),
        effective_nt: Some(nt),
        als_baseline: None,
        compute_telemetry: Some(PostprocessComputeTelemetry {
            requested_device: device_policy_label(spec.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_rayon_rustfft".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: (spec.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "native_postprocess_unlinked".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms,
        }),
        resolved_target: None,
        simulation_provenance: None,
    })
}

// ----------------------------------------------------------------------------
// Operation 3: Full 2D k-space Space-Time FFT -> S(kx, ky, f), Ridge & IFC
// ----------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn run_dispersion_3d(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    roi: SpatialRoi,
    first_frame: &[f64],
    basis: TransverseBasis,
    t_idx_start: usize,
    n_t: usize,
    dt_s: f64,
    cell_size_m: [f64; 3],
    strides: [usize; 4],
    reference_m0_roi: Option<&[f64]>,
    fdm_active_mask_roi: Option<&[u8]>,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let t_start_wall = Instant::now();
    let [stride_t, stride_z, stride_y, stride_x] = strides;
    let dt_packed = dt_s * (stride_t.max(1) as f64);
    let k_zp = spec.k_zero_pad_factor.max(1) as usize;

    let (packed_raw, nt_packed) = pack_roi_tzyxc_f64(
        provider,
        layout,
        roi,
        first_frame,
        t_idx_start,
        n_t,
        stride_t,
    )?;

    let (ffi_grid, ffi_pre) = build_ffi_grid_and_pre(
        nt_packed,
        roi,
        dt_packed,
        cell_size_m,
        [stride_z, stride_y, stride_x],
        basis,
        spec,
    );
    let native_params = NativeDispersionParams {
        grid: ffi_grid,
        pre: ffi_pre,
        dim_mode: 2,
        axis_angle_deg: 0.0,
        space_window: spec.space_window,
        space_window_param: spec.space_window_param.unwrap_or(-1.0),
        k_zero_pad_factor: k_zp as u32,
        orth_avg_mode: spec.orth_avg_mode,
        fold_period_m: 0.0,
        fold_agg: spec.fold_agg,
        focus_freq_hz: spec.focus_frequency_hz.unwrap_or(0.0),
        compute_device: spec.compute_device,
        vram_budget_override_bytes: spec
            .vram_budget_mb
            .map_or(0, |mb| mb.saturating_mul(1024 * 1024)),
    };

    if let Some(native) = try_native_dispersion(
        &native_params,
        &packed_raw,
        reference_m0_roi,
        fdm_active_mask_roi,
    )? {
        let peaks = detect_spectral_peaks(&native.frequencies_hz, &native.psd);
        let focus_freq_hz = spec
            .focus_frequency_hz
            .filter(|&f| f.is_finite() && f >= 0.0)
            .unwrap_or_else(|| peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0));
        return Ok(TrajectoryPostprocessResult {
            cache_key: cache_key.to_string(),
            cached: false,
            operation: TrajectoryOperation::Dispersion3d,
            frequencies_hz: native.frequencies_hz,
            psd: native.psd,
            chi_real: Vec::new(),
            chi_imag: Vec::new(),
            peaks,
            k_axis_rad_per_m: native.k1_axis,
            k2_axis_rad_per_m: native.k2_axis,
            heatmap_2d: Some(TrajectoryHeatmap2D {
                values: native.heatmap_2d.clone(),
                shape: [native.nk1, native.nk2],
            }),
            surface_3d_freq_hz: Some(TrajectorySurface3D {
                values: native.ridge_freq_hz,
                shape: [native.nk1, native.nk2],
                ifc_slice_values: native.heatmap_2d,
                focus_frequency_hz: focus_freq_hz,
            }),
            mode_slice_2d: None,
            mode_volumes_3d: None,
            fem_nodal: None,
            folded_k_axis_rad_per_m: None,
            folded_heatmap_2d: None,
            stft_times_s: Vec::new(),
            core_trajectory: None,
            python_script,
            persisted_artifact_path: None,
            dt_s_effective: Some(native.dt_eff_s),
            n_fft: Some(native.n_fft),
            psd_unit: Some("1/Hz".to_string()),
            amplitude_spectrum: None,
            power_spectrum: None,
            spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
            time_sampling_method: Some("uniform_measured".to_string()),
            effective_grid_shape: Some([native.nx_eff, native.ny_eff, native.nz_eff]),
            effective_cell_size_m: Some(native.cell_size_eff_m),
            effective_nt: Some(native.nt_eff),
            als_baseline: None,
            compute_telemetry: Some(native.telemetry),
            resolved_target: None,
            simulation_provenance: None,
        });
    }

    // Rayon multi-threaded Rust fallback (NO 64x64 k-space truncation!).
    let rs = resample_tzyxc_grid(
        &packed_raw,
        reference_m0_roi,
        fdm_active_mask_roi,
        nt_packed,
        roi.nz(),
        roi.ny(),
        roi.nx(),
        dt_packed,
        cell_size_m,
        [stride_z, stride_y, stride_x],
        spec.downsample_shape,
    )?;
    let nt = rs.nt;
    let nz = rs.nz;
    let ny = rs.ny;
    let nx = rs.nx;
    let n_cells = nz * ny * nx;
    let active_mask = rs.active_mask.as_deref();
    let nkx = nx * k_zp;
    let nky = ny * k_zp;
    let n_kcells = nkx * nky;
    let k_axis_rad_per_m = fftshift_k_axis(nkx, rs.cell_size_eff[0]);
    let k2_axis_rad_per_m = fftshift_k_axis(nky, rs.cell_size_eff[1]);

    let (channels, is_transverse) = resolve_component_indices(spec.component, 3);
    let n_ch = channels.len();
    let frame_stride = n_cells * 3;
    let mut cell_traces = vec![0.0f64; n_cells * n_ch * nt];
    cell_traces
        .par_chunks_mut(n_ch * nt)
        .enumerate()
        .for_each(|(cell, dst)| {
            if active_mask.is_some_and(|m| m[cell] == 0) {
                return;
            }
            for ch_i in 0..n_ch {
                let tr = &mut dst[ch_i * nt..(ch_i + 1) * nt];
                for t in 0..nt {
                    let b = t * frame_stride + cell * 3;
                    let v = [rs.data[b], rs.data[b + 1], rs.data[b + 2]];
                    tr[t] = if is_transverse {
                        if ch_i == 0 { dot3(v, basis.e1) } else { dot3(v, basis.e2) }
                    } else {
                        v[channels[ch_i]]
                    };
                }
                let r0 = rs.ref_m0.as_ref().map_or(0.0, |rv| {
                    let rb = cell * 3;
                    let v = [rv[rb], rv[rb + 1], rv[rb + 2]];
                    if is_transverse {
                        if ch_i == 0 { dot3(v, basis.e1) } else { dot3(v, basis.e2) }
                    } else {
                        v[channels[ch_i]]
                    }
                });
                apply_baseline_and_detrend_1d(tr, spec.baseline, spec.detrend, r0);
            }
        });

    let is_cell_active = |iz: usize, iy: usize, ix: usize| -> bool {
        let cell = (iz * ny + iy) * nx + ix;
        active_mask.is_none_or(|m| m[cell] != 0)
    };

    // Treat transverse as two real orthogonal channels (e1, e2) whose one-sided powers sum,
    // preserving right-handed LLG precession branches at (+k, +omega) instead of mapping them to -omega!
    let read_cell_t = |iz: usize, iy: usize, ix: usize, ch_i: usize, t: usize| -> Complex<f64> {
        let cell = (iz * ny + iy) * nx + ix;
        Complex::new(cell_traces[(cell * n_ch + ch_i) * nt + t], 0.0)
    };

    let n_eff_ch = n_ch;
    let swx = build_window_with_param(spec.space_window, nx, spec.space_window_param);
    let swy = build_window_with_param(spec.space_window, ny, spec.space_window_param);
    let mut swp = 0.0f64;
    for &vy in &swy {
        for &vx in &swx {
            swp += (vx * vy) * (vx * vy);
        }
    }
    let window = build_window_with_param(spec.window, nt, spec.window_param);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let n_fft = nt * (spec.zero_pad_factor as usize);
    let df_hz = 1.0 / (n_fft as f64 * rs.dt_eff);
    let n_freq = n_fft / 2 + 1;
    let has_nyquist = n_fft % 2 == 0;
    let frequencies_hz: Vec<f64> = (0..n_freq).map(|i| i as f64 * df_hz).collect();

    let incoherent_z = spec.orth_avg_mode == TrajectoryOrthAvgMode::IncoherentPower && nz > 1;
    let active_z_planes: Vec<usize> = if incoherent_z {
        let planes: Vec<usize> = (0..nz)
            .filter(|&iz| {
                (0..ny).any(|iy| (0..nx).any(|ix| is_cell_active(iz, iy, ix)))
            })
            .collect();
        if planes.is_empty() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "Target active_mask contains zero active z-planes.",
            ));
        }
        planes
    } else {
        vec![0]
    };
    let norm_base = rs.dt_eff
        / (swp.max(1.0e-30) * ((nx * ny) as f64) * w_power * (active_z_planes.len().max(1) as f64));

    let mut planner = FftPlanner::<f64>::new();
    let fft_x = planner.plan_fft_forward(nkx);
    let fft_y = planner.plan_fft_forward(nky);
    let ifft_t = planner.plan_fft_inverse(n_fft);
    let hx = (nkx / 2) as isize;
    let hy = (nky / 2) as isize;

    let mut cube = vec![0.0f64; n_kcells * n_freq];
    for ch_i in 0..n_eff_ch {
        for &zp in &active_z_planes {
            let k_planes: Vec<Vec<Complex<f64>>> = (0..nt)
                .into_par_iter()
                .map(|t| {
                    let mut plane = vec![Complex::new(0.0, 0.0); nky * nkx];
                    for iy in 0..ny {
                        for ix in 0..nx {
                            let val = if incoherent_z {
                                if is_cell_active(zp, iy, ix) {
                                    read_cell_t(zp, iy, ix, ch_i, t)
                                } else {
                                    Complex::new(0.0, 0.0)
                                }
                            } else {
                                let mut s = Complex::new(0.0, 0.0);
                                let mut active_z = 0usize;
                                for iz in 0..nz {
                                    if is_cell_active(iz, iy, ix) {
                                        s += read_cell_t(iz, iy, ix, ch_i, t);
                                        active_z += 1;
                                    }
                                }
                                if active_z > 0 {
                                    s / (active_z as f64)
                                } else {
                                    Complex::new(0.0, 0.0)
                                }
                            };
                            plane[iy * nkx + ix] = val * (swx[ix] * swy[iy]);
                        }
                    }
                    if nkx > 1 {
                        for iy in 0..ny {
                            fft_x.process(&mut plane[iy * nkx..(iy + 1) * nkx]);
                        }
                    }
                    if nky > 1 {
                        let mut col = vec![Complex::new(0.0, 0.0); nky];
                        for ix in 0..nkx {
                            for iy in 0..nky {
                                col[iy] = plane[iy * nkx + ix];
                            }
                            fft_y.process(&mut col);
                            for iy in 0..nky {
                                plane[iy * nkx + ix] = col[iy];
                            }
                        }
                    }
                    let mut shifted = vec![Complex::new(0.0, 0.0); n_kcells];
                    for ikx in 0..nkx {
                        let sbx = ikx as isize - hx;
                        let bx = if sbx >= 0 { sbx as usize } else { (sbx + nkx as isize) as usize };
                        for iky in 0..nky {
                            let sby = iky as isize - hy;
                            let by = if sby >= 0 { sby as usize } else { (sby + nky as isize) as usize };
                            shifted[ikx * nky + iky] = plane[by * nkx + bx];
                        }
                    }
                    shifted
                })
                .collect();

            cube.par_chunks_mut(n_freq)
                .enumerate()
                .for_each(|(kc, dst_f)| {
                    let mut tbuf = vec![Complex::new(0.0, 0.0); n_fft];
                    for t in 0..nt {
                        tbuf[t] = k_planes[t][kc] * window[t];
                    }
                    ifft_t.process(&mut tbuf);
                    for f in 0..n_freq {
                        let one_sided = if f == 0 || (has_nyquist && f == n_freq - 1) {
                            1.0
                        } else {
                            2.0
                        };
                        dst_f[f] += one_sided * tbuf[f].norm_sqr() * norm_base;
                    }
                });
        }
    }

    let mut psd = vec![0.0f64; n_freq];
    let parseval_k2 = ((nx * ny) as f64) / (n_kcells.max(1) as f64);
    let mut global_max_p = 0.0f64;
    for kc in 0..n_kcells {
        for f in 0..n_freq {
            let f_hz = frequencies_hz[f];
            let suppress = (spec.remove_dc_bin && f == 0)
                || spec.f_min_hz.is_some_and(|lo| f_hz < lo)
                || spec.f_max_hz.is_some_and(|hi| f_hz > hi);
            if suppress {
                cube[kc * n_freq + f] = 0.0;
            }
            let p = cube[kc * n_freq + f];
            psd[f] += p * parseval_k2;
            if f > 0 || n_freq == 1 {
                global_max_p = global_max_p.max(p);
            }
        }
    }
    let ridge_floor = global_max_p * 1.0e-12;
    let mut ridge_freq_hz = vec![0.0f64; n_kcells];
    for kc in 0..n_kcells {
        let mut best_f = if n_freq > 1 { 1 } else { 0 };
        let mut best_p = -1.0f64;
        for f in 0..n_freq {
            let p = cube[kc * n_freq + f];
            if (f > 0 || n_freq == 1) && p > best_p {
                best_p = p;
                best_f = f;
            }
        }
        if best_p > ridge_floor {
            let mut refined = frequencies_hz[best_f];
            if best_f > 0 && best_f + 1 < n_freq {
                let yl = cube[kc * n_freq + best_f - 1];
                let yc = cube[kc * n_freq + best_f];
                let yr = cube[kc * n_freq + best_f + 1];
                let denom = yl - 2.0 * yc + yr;
                let denom_tol = (yc.abs() * 1.0e-12).max(1.0e-300);
                let delta = if denom.abs() > denom_tol {
                    (0.5 * (yl - yr) / denom).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                refined = (refined + delta * df_hz).max(0.0);
            }
            ridge_freq_hz[kc] = refined;
        }
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let focus_freq_hz = spec
        .focus_frequency_hz
        .filter(|&f| f.is_finite() && f >= 0.0)
        .unwrap_or_else(|| peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0));
    let focus_bin =
        ((focus_freq_hz / df_hz).round() as isize).clamp(0, (n_freq - 1) as isize) as usize;
    let ifc_slice: Vec<f64> = (0..n_kcells)
        .map(|kc| cube[kc * n_freq + focus_bin])
        .collect();

    let elapsed_ms = t_start_wall.elapsed().as_secs_f64() * 1000.0;
    Ok(TrajectoryPostprocessResult {
        cache_key: cache_key.to_string(),
        cached: false,
        operation: TrajectoryOperation::Dispersion3d,
        frequencies_hz,
        psd,
        chi_real: Vec::new(),
        chi_imag: Vec::new(),
        peaks,
        k_axis_rad_per_m,
        k2_axis_rad_per_m,
        heatmap_2d: Some(TrajectoryHeatmap2D {
            values: ifc_slice.clone(),
            shape: [nkx, nky],
        }),
        surface_3d_freq_hz: Some(TrajectorySurface3D {
            values: ridge_freq_hz,
            shape: [nkx, nky],
            ifc_slice_values: ifc_slice,
            focus_frequency_hz: focus_freq_hz,
        }),
        mode_slice_2d: None,
        mode_volumes_3d: None,
        fem_nodal: None,
        folded_k_axis_rad_per_m: None,
        folded_heatmap_2d: None,
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(rs.dt_eff),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
        effective_grid_shape: Some([nx, ny, nz]),
        effective_cell_size_m: Some(rs.cell_size_eff),
        effective_nt: Some(nt),
        als_baseline: None,
        compute_telemetry: Some(PostprocessComputeTelemetry {
            requested_device: device_policy_label(spec.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_rayon_rustfft".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: (spec.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "native_postprocess_unlinked".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms,
        }),
        resolved_target: None,
        simulation_provenance: None,
    })
}

// ----------------------------------------------------------------------------
// Operation 4: STFT Spectrogram P(t, f)
// ----------------------------------------------------------------------------

#[inline]
fn project_vector_for_stft(
    v: [f64; 3],
    component: TrajectoryComponent,
    basis: TransverseBasis,
) -> (f64, f64) {
    match component {
        TrajectoryComponent::Mx => (v[0], 0.0),
        TrajectoryComponent::My => (v[1], 0.0),
        TrajectoryComponent::Mz | TrajectoryComponent::All => (v[2], 0.0),
        TrajectoryComponent::MxMy => (0.5 * (v[0] + v[1]), 0.0),
        TrajectoryComponent::MxMz => (0.5 * (v[0] + v[2]), 0.0),
        TrajectoryComponent::MyMz => (0.5 * (v[1] + v[2]), 0.0),
        TrajectoryComponent::Transverse => (dot3(v, basis.e1), dot3(v, basis.e2)),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_stft(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    roi: SpatialRoi,
    first_frame: &[f64],
    basis: TransverseBasis,
    times: &[f64],
    t_idx_start: usize,
    n_t: usize,
    stride_t: usize,
    dt_s: f64,
    fdm_active_mask_roi: Option<&[u8]>,
    fem_weights: Option<&[f64]>,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let t_wall = Instant::now();
    if spec.compute_device == TrajectoryComputeDevice::Gpu {
        return Err(ApiError::with_status_and_code(
            StatusCode::UNPROCESSABLE_ENTITY,
            "gpu_unsupported_for_operation",
            "compute_device='gpu' is not supported for STFT; select 'auto' or 'cpu'",
        ));
    }
    let st = stride_t.max(1);
    let dt_eff = dt_s * (st as f64);
    let n_xy = roi.nx() * roi.ny();
    let inv_xy = 1.0 / (n_xy.max(1) as f64);
    let mut trace = Vec::new();
    let mut trace2 = matches!(spec.component, TrajectoryComponent::Transverse).then(Vec::new);
    let mut sampled_times = Vec::new();
    for step in (0..n_t).step_by(st) {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        sampled_times.push(times[t_idx_start + step]);
        if let Some(weights) = fem_weights {
            let mut s1 = 0.0f64;
            let mut s2 = 0.0f64;
            let mut w_sum = 0.0f64;
            for (nid, &w) in weights.iter().enumerate().take(layout.nx) {
                if w > 0.0 && w.is_finite() {
                    let v = layout.cell_vector(frame_ref, nid, 0, 0);
                    let (p1, p2) = project_vector_for_stft(v, spec.component, basis);
                    s1 += w * p1;
                    s2 += w * p2;
                    w_sum += w;
                }
            }
            if w_sum <= 0.0 {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "empty_target_mask",
                    "FEM target scope contains zero active weights for STFT.",
                ));
            }
            trace.push(s1 / w_sum);
            if let Some(t2) = trace2.as_mut() {
                t2.push(s2 / w_sum);
            }
        } else if let Some(mask) = fdm_active_mask_roi {
            let nz = roi.nz();
            let ny = roi.ny();
            let nx = roi.nx();
            let mut s1 = 0.0f64;
            let mut s2 = 0.0f64;
            let mut cnt = 0usize;
            for iz in 0..nz {
                let gz = roi.z0 + iz;
                for iy in 0..ny {
                    let gy = roi.y0 + iy;
                    for ix in 0..nx {
                        let cell = (iz * ny + iy) * nx + ix;
                        if mask.get(cell).copied().unwrap_or(0) == 0 {
                            continue;
                        }
                        let v = layout.cell_vector(frame_ref, roi.x0 + ix, gy, gz);
                        let (p1, p2) = project_vector_for_stft(v, spec.component, basis);
                        s1 += p1;
                        s2 += p2;
                        cnt += 1;
                    }
                }
            }
            if cnt == 0 {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "empty_target_mask",
                    "FDM target scope contains zero active cells for STFT.",
                ));
            }
            let inv = 1.0 / (cnt as f64);
            trace.push(s1 * inv);
            if let Some(t2) = trace2.as_mut() {
                t2.push(s2 * inv);
            }
        } else {
            let (p1, p2) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
            trace.push(p1.iter().sum::<f64>() * inv_xy);
            if let (Some(t2), Some(s2)) = (trace2.as_mut(), p2) {
                t2.push(s2.iter().sum::<f64>() * inv_xy);
            }
        }
    }
    let n_t_eff = trace.len();
    if n_t_eff < 4 {
        return Err(ApiError::bad_request(
            "STFT requires at least 4 frames in the selected time window after temporal striding",
        ));
    }
    apply_baseline_and_detrend_1d(&mut trace, spec.baseline, spec.detrend, 0.0);
    if let Some(t2) = trace2.as_mut() {
        apply_baseline_and_detrend_1d(t2, spec.baseline, spec.detrend, 0.0);
    }

    let seg_len = spec
        .stft_window_samples
        .unwrap_or_else(|| (n_t_eff / 4).clamp(8, 128))
        .clamp(4, n_t_eff);
    let hop = spec
        .stft_hop_samples
        .unwrap_or_else(|| (seg_len / 4).max(1))
        .max(1);
    let window = build_window_with_param(spec.window, seg_len, spec.window_param);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let seg_fft = seg_len * spec.zero_pad_factor as usize;
    let df_hz = 1.0 / (seg_fft as f64 * dt_eff);
    let n_freq = seg_fft / 2 + 1;
    let has_nyquist = seg_fft % 2 == 0;
    let frequencies_hz: Vec<f64> = (0..n_freq).map(|i| i as f64 * df_hz).collect();

    let mut starts = Vec::new();
    let mut pos = 0usize;
    while pos + seg_len <= n_t_eff {
        starts.push(pos);
        pos += hop;
    }
    if starts.is_empty() {
        starts.push(0);
    }
    let n_windows = starts.len();
    let mut stft_times_s = Vec::with_capacity(n_windows);
    let mut heatmap = vec![0.0f64; n_freq * n_windows];
    let mut psd = vec![0.0f64; n_freq];

    for (w_idx, &start) in starts.iter().enumerate() {
        let center_t = sampled_times[start] + 0.5 * (seg_len as f64) * dt_eff;
        stft_times_s.push(center_t);
        let seg = &trace[start..start + seg_len];
        if let Some(t2) = trace2.as_ref() {
            let seg2 = &t2[start..start + seg_len];
            let spec_z = fft_1d_complex_forward_padded(seg, seg2, &window, seg_fft);
            for f_idx in 0..n_freq {
                let is_edge = f_idx == 0 || (has_nyquist && f_idx == n_freq - 1);
                let neg_idx = (seg_fft - f_idx) % seg_fft;
                let p_sq = if is_edge {
                    spec_z[f_idx].norm_sqr()
                } else {
                    spec_z[f_idx].norm_sqr() + spec_z[neg_idx].norm_sqr()
                };
                let suppress = (spec.remove_dc_bin && f_idx == 0)
                    || spec.f_min_hz.is_some_and(|lo| frequencies_hz[f_idx] < lo)
                    || spec.f_max_hz.is_some_and(|hi| frequencies_hz[f_idx] > hi);
                let p = if suppress { 0.0 } else { dt_eff * p_sq / w_power };
                heatmap[f_idx * n_windows + w_idx] = p;
                psd[f_idx] += p / (n_windows as f64);
            }
        } else {
            let spectrum = fft_1d_forward_padded(seg, &window, seg_fft);
            for f_idx in 0..n_freq {
                let one_sided = if f_idx == 0 || (has_nyquist && f_idx == n_freq - 1) {
                    1.0
                } else {
                    2.0
                };
                let suppress = (spec.remove_dc_bin && f_idx == 0)
                    || spec.f_min_hz.is_some_and(|lo| frequencies_hz[f_idx] < lo)
                    || spec.f_max_hz.is_some_and(|hi| frequencies_hz[f_idx] > hi);
                let p = if suppress {
                    0.0
                } else {
                    one_sided * dt_eff * spectrum[f_idx].norm_sqr() / w_power
                };
                heatmap[f_idx * n_windows + w_idx] = p;
                psd[f_idx] += p / (n_windows as f64);
            }
        }
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    Ok(TrajectoryPostprocessResult {
        cache_key: cache_key.to_string(),
        cached: false,
        operation: TrajectoryOperation::Stft,
        frequencies_hz,
        psd,
        chi_real: Vec::new(),
        chi_imag: Vec::new(),
        peaks,
        k_axis_rad_per_m: Vec::new(),
        k2_axis_rad_per_m: Vec::new(),
        heatmap_2d: Some(TrajectoryHeatmap2D {
            values: heatmap,
            shape: [n_freq, n_windows],
        }),
        surface_3d_freq_hz: None,
        mode_slice_2d: None,
        mode_volumes_3d: None,
        fem_nodal: None,
        folded_k_axis_rad_per_m: None,
        folded_heatmap_2d: None,
        stft_times_s,
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(dt_eff),
        n_fft: Some(seg_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
        effective_grid_shape: Some([roi.nx(), roi.ny(), roi.nz()]),
        effective_cell_size_m: None,
        effective_nt: Some(n_t_eff),
        als_baseline: None,
        compute_telemetry: Some(PostprocessComputeTelemetry {
            requested_device: device_policy_label(spec.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_stft".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: (spec.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "stft executes on CPU".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms: t_wall.elapsed().as_secs_f64() * 1000.0,
        }),
        resolved_target: None,
        simulation_provenance: None,
    })
}

// ----------------------------------------------------------------------------
// Operation 5: Core / Skyrmion Tracking (x_c(t), y_c(t), Berg-Lüscher Q(t))
// ----------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn run_core_tracking(
    provider: &mut dyn FrameProvider,
    layout: SpatialLayout,
    roi: SpatialRoi,
    first_frame: &[f64],
    times: &[f64],
    t_idx_start: usize,
    n_t: usize,
    stride_t: usize,
    dt_s: f64,
    is_uniform_time: bool,
    cell_size_m: [f64; 3],
    fdm_active_mask_roi: Option<&[u8]>,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let t_wall = Instant::now();
    if spec.compute_device == TrajectoryComputeDevice::Gpu {
        return Err(ApiError::with_status_and_code(
            StatusCode::UNPROCESSABLE_ENTITY,
            "gpu_unsupported_for_operation",
            "compute_device='gpu' is not supported for core_tracking; select 'auto' or 'cpu'",
        ));
    }
    if layout.nc < 3 {
        return Err(ApiError::bad_request(
            "core_tracking requires a 3-component vector magnetization trajectory",
        ));
    }
    let st = stride_t.max(1);
    let dt_eff = dt_s * (st as f64);
    let nx = roi.nx();
    let ny = roi.ny();
    let nz = roi.nz().max(1);

    let mut t_s = Vec::new();
    let mut x_m = Vec::new();
    let mut y_m = Vec::new();
    let mut topological_charge = Vec::new();
    let mut spins = vec![[0.0f64; 3]; nx * ny];

    for step in (0..n_t).step_by(st) {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        t_s.push(times[t_idx_start + step]);

        for iy in 0..ny {
            let gy = roi.y0 + iy;
            for ix in 0..nx {
                let gx = roi.x0 + ix;
                let mut acc = [0.0f64; 3];
                let mut active_z = 0usize;
                for iz in 0..nz {
                    let cell = (iz * ny + iy) * nx + ix;
                    if fdm_active_mask_roi.is_some_and(|m| m.get(cell).copied().unwrap_or(0) == 0) {
                        continue;
                    }
                    let v = layout.cell_vector(frame_ref, gx, gy, roi.z0 + iz);
                    acc[0] += v[0];
                    acc[1] += v[1];
                    acc[2] += v[2];
                    active_z += 1;
                }
                if active_z == 0 {
                    spins[iy * nx + ix] = [0.0, 0.0, 0.0];
                    continue;
                }
                let inv_z = 1.0 / (active_z as f64);
                acc[0] *= inv_z;
                acc[1] *= inv_z;
                acc[2] *= inv_z;
                let norm = (acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2]).sqrt();
                spins[iy * nx + ix] = if norm > 1.0e-12 {
                    [acc[0] / norm, acc[1] / norm, acc[2] / norm]
                } else {
                    [0.0, 0.0, 0.0]
                };
            }
        }

        // Exact Berg-Lüscher lattice topological charge + charge-density-weighted centroid.
        let mut q_total = 0.0f64;
        let mut q_abs_sum = 0.0f64;
        let mut q_wx = 0.0f64;
        let mut q_wy = 0.0f64;

        for iy in 0..(ny - 1) {
            for ix in 0..(nx - 1) {
                let s00 = spins[iy * nx + ix];
                let s10 = spins[iy * nx + (ix + 1)];
                let s11 = spins[(iy + 1) * nx + (ix + 1)];
                let s01 = spins[(iy + 1) * nx + ix];
                let q_plaq =
                    berg_luscher_triangle_charge(s00, s10, s11) + berg_luscher_triangle_charge(s00, s11, s01);
                q_total += q_plaq;
                let w = q_plaq.abs();
                if w > 0.0 {
                    let px = ((roi.x0 + ix) as f64 + 0.5) * cell_size_m[0];
                    let py = ((roi.y0 + iy) as f64 + 0.5) * cell_size_m[1];
                    q_abs_sum += w;
                    q_wx += w * px;
                    q_wy += w * py;
                }
            }
        }

        let (cx, cy) = if q_abs_sum > 1.0e-4 {
            (q_wx / q_abs_sum, q_wy / q_abs_sum)
        } else {
            // Fallback to out-of-plane m_z^4 core weight for planar vortices / trivial textures.
            let mut w_sum = 0.0f64;
            let mut wx = 0.0f64;
            let mut wy = 0.0f64;
            for iy in 0..ny {
                for ix in 0..nx {
                    let mz = spins[iy * nx + ix][2];
                    let w = mz.powi(4);
                    w_sum += w;
                    wx += w * ((roi.x0 + ix) as f64) * cell_size_m[0];
                    wy += w * ((roi.y0 + iy) as f64) * cell_size_m[1];
                }
            }
            if w_sum > 1.0e-12 {
                (wx / w_sum, wy / w_sum)
            } else {
                (
                    (roi.x0 as f64 + 0.5 * nx as f64) * cell_size_m[0],
                    (roi.y0 as f64 + 0.5 * ny as f64) * cell_size_m[1],
                )
            }
        };

        x_m.push(cx);
        y_m.push(cy);
        topological_charge.push(q_total);
    }

    // Gyrotropic orbit FFT on (x(t) - <x>, y(t) - <y>) — ONLY when time axis is strictly
    // increasing and uniformly sampled (never fabricate a uniform FFT over irregular steps).
    let n_t_eff = x_m.len();
    let (frequencies_hz, psd, peaks, gyrotropic_frequency_hz, n_fft_opt, dt_eff_opt, sampling_method) =
        if is_uniform_time && dt_eff.is_finite() && dt_eff > 0.0 && n_t_eff >= 2 {
            let mut dx_trace = x_m.clone();
            let mut dy_trace = y_m.clone();
            apply_baseline_1d(&mut dx_trace, TrajectoryBaseline::Mean);
            apply_baseline_1d(&mut dy_trace, TrajectoryBaseline::Mean);
            let window = build_window_with_param(spec.window, n_t_eff, spec.window_param);
            let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
            let n_fft = n_t_eff * spec.zero_pad_factor as usize;
            let df_hz = 1.0 / (n_fft as f64 * dt_eff);
            let n_freq = n_fft / 2 + 1;
            let sx = fft_1d_forward_padded(&dx_trace, &window, n_fft);
            let sy = fft_1d_forward_padded(&dy_trace, &window, n_fft);

            let mut freqs = Vec::with_capacity(n_freq);
            let mut orbit_psd = Vec::with_capacity(n_freq);
            for k in 0..n_freq {
                freqs.push(k as f64 * df_hz);
                let one_sided = if k == 0 || (n_fft % 2 == 0 && k == n_freq - 1) {
                    1.0
                } else {
                    2.0
                };
                orbit_psd.push(one_sided * dt_eff * (sx[k].norm_sqr() + sy[k].norm_sqr()) / w_power);
            }
            let detected = detect_spectral_peaks(&freqs, &orbit_psd);
            let gyro = detected.first().map(|p| p.frequency_hz);
            (
                freqs,
                orbit_psd,
                detected,
                gyro,
                Some(n_fft),
                Some(dt_eff),
                "uniform_measured".to_string(),
            )
        } else {
            (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                None,
                None,
                None,
                "non_uniform_no_fft".to_string(),
            )
        };

    Ok(TrajectoryPostprocessResult {
        cache_key: cache_key.to_string(),
        cached: false,
        operation: TrajectoryOperation::CoreTracking,
        frequencies_hz,
        psd,
        chi_real: Vec::new(),
        chi_imag: Vec::new(),
        peaks,
        k_axis_rad_per_m: Vec::new(),
        k2_axis_rad_per_m: Vec::new(),
        heatmap_2d: None,
        surface_3d_freq_hz: None,
        mode_slice_2d: None,
        mode_volumes_3d: None,
        fem_nodal: None,
        folded_k_axis_rad_per_m: None,
        folded_heatmap_2d: None,
        stft_times_s: Vec::new(),
        core_trajectory: Some(TrajectoryCoreTrajectory {
            t_s,
            x_m,
            y_m,
            topological_charge,
            gyrotropic_frequency_hz,
        }),
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: dt_eff_opt,
        n_fft: n_fft_opt,
        psd_unit: n_fft_opt.map(|_| "m^2/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: n_fft_opt.map(|_| "core_orbit_psd".to_string()),
        time_sampling_method: Some(sampling_method),
        effective_grid_shape: Some([nx, ny, nz]),
        effective_cell_size_m: Some(cell_size_m),
        effective_nt: Some(n_t_eff),
        als_baseline: None,
        compute_telemetry: Some(PostprocessComputeTelemetry {
            requested_device: device_policy_label(spec.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_core_tracking".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: (spec.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "core_tracking executes on CPU".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms: t_wall.elapsed().as_secs_f64() * 1000.0,
        }),
        resolved_target: None,
        simulation_provenance: None,
    })
}

fn berg_luscher_triangle_charge(n1: [f64; 3], n2: [f64; 3], n3: [f64; 3]) -> f64 {
    if norm_sq3(n1) < 1.0e-12 || norm_sq3(n2) < 1.0e-12 || norm_sq3(n3) < 1.0e-12 {
        return 0.0;
    }
    let num = dot3(n1, cross3(n2, n3));
    let den = 1.0 + dot3(n1, n2) + dot3(n2, n3) + dot3(n3, n1);
    if num.abs() < 1.0e-14 && den.abs() < 1.0e-14 {
        return 0.0;
    }
    num.atan2(den) / (2.0 * PI)
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm_sq3(a: [f64; 3]) -> f64 {
    dot3(a, a)
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(a: [f64; 3]) -> [f64; 3] {
    let n = norm_sq3(a).sqrt();
    if n > 1.0e-15 {
        [a[0] / n, a[1] / n, a[2] / n]
    } else {
        [1.0, 0.0, 0.0]
    }
}

// ============================================================================
// Reproducible Python (`zarr` / `h5py`) Script Generator
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn generate_python_script(
    path: &Path,
    format: TrajectoryFormat,
    array_name: &str,
    spec: &TrajectoryPipelineSpec,
    target_summary: Option<&ResolvedTargetScopeSummary>,
    dt_s: f64,
    cell_size_m: [f64; 3],
    frame_start: usize,
    frame_end: usize,
) -> String {
    let escaped_path = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let array_name_py = serde_json::to_string(array_name).expect("array name is serializable");
    let zarr_loader = || {
        let helper = include_str!("trajectory_time_axis.py");
        format!("import json\nfrom pathlib import Path\nimport zarr\n{helper}\nARRAY_NAME = {array_name_py}\nroot = _open_zarr(PATH)\nARRAY_NAME, array = _select_zarr_array(root, ARRAY_NAME)\ndata = np.asarray(array, dtype=np.float64)\ntime_s = _zarr_time_axis(root, array, ARRAY_NAME, PATH)\nif data.ndim == 2 and ARRAY_NAME.endswith('/fields/m') and data.shape[1] % 3 == 0:\n    fem = _stage_field_is_component_major(root, array, ARRAY_NAME)\n    data = data.reshape(data.shape[0], 3, -1).transpose(0, 2, 1) if fem else data.reshape(data.shape[0], -1, 3)")
    };
    let loader_block = match format {
        TrajectoryFormat::Hdf5 => format!(
            "import h5py\nwith h5py.File(PATH, \"r\") as f:\n    data = np.asarray(f[\"{array_name}\"], dtype=np.float64)\n    time_s = np.asarray(f[\"time_s\"], dtype=np.float64) if \"time_s\" in f else np.arange(data.shape[0]) * DT_S"
        ),
        TrajectoryFormat::ZarrZip | TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 => zarr_loader(),
    };

    let is_transverse = matches!(spec.component, TrajectoryComponent::Transverse);
    let comp_expr = match spec.component {
        TrajectoryComponent::Mx => "sig = roi[..., 0:1]",
        TrajectoryComponent::My => "sig = roi[..., 1:2]",
        TrajectoryComponent::Mz => "sig = roi[..., 2:3]",
        TrajectoryComponent::All => "sig = roi[..., :3]",
        TrajectoryComponent::MxMy => "sig = roi[..., [0, 1]]",
        TrajectoryComponent::MxMz => "sig = roi[..., [0, 2]]",
        TrajectoryComponent::MyMz => "sig = roi[..., [1, 2]]",
        TrajectoryComponent::Transverse => {
            "m0 = roi[0].mean(axis=tuple(range(roi[0].ndim - 1)))\nm0_norm = float(np.linalg.norm(m0))\nm0 = m0 / m0_norm if m0_norm > 1e-12 else np.array([0.0, 0.0, 1.0])\nref = np.array([0.0, 0.0, 1.0]) if abs(m0[2]) < 0.9 else np.array([1.0, 0.0, 0.0])\ne1 = np.cross(ref, m0); e1 /= max(float(np.linalg.norm(e1)), 1e-15)\ne2 = np.cross(m0, e1); e2 /= max(float(np.linalg.norm(e2)), 1e-15)\nsig = np.stack([np.tensordot(roi, e1, axes=([-1], [0])), np.tensordot(roi, e2, axes=([-1], [0]))], axis=-1)"
        }
    };

    let baseline_expr = match spec.baseline {
        TrajectoryBaseline::Initial => "sig = sig - sig[0:1]".to_string(),
        TrajectoryBaseline::Mean => "sig = sig - sig.mean(axis=0, keepdims=True)".to_string(),
        TrajectoryBaseline::InitialAndMean => "sig = sig - sig[0:1]; sig = sig - sig.mean(axis=0, keepdims=True)".to_string(),
        TrajectoryBaseline::ReferenceM0 => {
            if let Some(ref_path) = spec
                .reference_m0_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let escaped_ref = ref_path.replace('\\', "\\\\").replace('"', "\\\"");
                format!(
                    "# baseline: subtract external reference_m0 snapshot\nREF_M0_PATH = \"{escaped_ref}\"\nref_root = zarr.open(REF_M0_PATH, mode=\"r\") if not REF_M0_PATH.endswith((\".h5\", \".hdf5\")) else None\nif ref_root is not None:\n    ref_arr = np.asarray(ref_root[\"{array_name}\"], dtype=np.float64) if \"{array_name}\" in ref_root else np.asarray(next(iter(ref_root.arrays()))[1], dtype=np.float64)\nelse:\n    import h5py as _h5\n    with _h5.File(REF_M0_PATH, \"r\") as _rf:\n        ref_arr = np.asarray(_rf[\"{array_name}\"], dtype=np.float64) if \"{array_name}\" in _rf else np.asarray(next(iter(_rf.values())), dtype=np.float64)\nref_m0 = ref_arr[-1] if ref_arr.ndim == roi.ndim else ref_arr\nsig = sig - ref_m0[None, ...][..., :sig.shape[-1]]"
                )
            } else {
                "# baseline: reference_m0 requested without reference_m0_path (fallback: t=0)\nsig = sig - sig[0:1]".to_string()
            }
        }
        TrajectoryBaseline::Raw => "# baseline: raw (no subtraction)".to_string(),
    };

    let detrend_expr = match spec.detrend {
        TrajectoryDetrend::None => "",
        TrajectoryDetrend::Mean => "\nsig = sig - sig.mean(axis=0, keepdims=True)",
        TrajectoryDetrend::Linear => "\nsig = signal.detrend(sig, axis=0, type=\"linear\")",
    };

    let kaiser_beta = spec.window_param.filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(6.0);
    let tukey_alpha = spec.window_param.filter(|v| v.is_finite()).unwrap_or(0.5).clamp(0.0, 1.0);
    let win_expr = match spec.window {
        TrajectoryWindow::Hann => "win = signal.windows.hann(n_t, sym=True)".to_string(),
        TrajectoryWindow::Hamming => "win = signal.windows.hamming(n_t, sym=True)".to_string(),
        TrajectoryWindow::BlackmanHarris => "win = signal.windows.blackmanharris(n_t, sym=True)".to_string(),
        TrajectoryWindow::Kaiser => format!("win = signal.windows.kaiser(n_t, beta={kaiser_beta}, sym=True)"),
        TrajectoryWindow::Tukey => format!("win = signal.windows.tukey(n_t, alpha={tukey_alpha}, sym=True)"),
        TrajectoryWindow::Flattop => "win = signal.windows.flattop(n_t, sym=True)".to_string(),
        TrajectoryWindow::Rect => "win = np.ones(n_t, dtype=np.float64)".to_string(),
    };

    let band_mask_expr = {
        let mut conds: Vec<String> = Vec::new();
        if spec.remove_dc_bin {
            conds.push("(np.arange(len(freq_hz)) == 0)".to_string());
        }
        if let Some(lo) = spec.f_min_hz.filter(|v| v.is_finite()) {
            conds.push(format!("(freq_hz < {lo:.6e})"));
        }
        if let Some(hi) = spec.f_max_hz.filter(|v| v.is_finite()) {
            conds.push(format!("(freq_hz > {hi:.6e})"));
        }
        if conds.is_empty() {
            String::new()
        } else {
            format!("suppress_mask = {}", conds.join(" | "))
        }
    };

    let op_block = match spec.operation {
        TrajectoryOperation::TemporalFft => {
            let dc_tail = if band_mask_expr.is_empty() {
                String::new()
            } else {
                format!(
                    "\n{band_mask_expr}\npsd[suppress_mask] = 0.0\npower[suppress_mask] = 0.0\namplitude[suppress_mask] = 0.0"
                )
            };
            format!(
                "n_fft = n_t * {pad}\ndf_hz = 1.0 / (n_fft * dt_eff)\nw_sum = max(float(np.sum(win)), 1e-30)\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.fft.rfftfreq(n_fft, d=dt_eff)\none_sided = np.full(len(freq_hz), 2.0, dtype=np.float64)\none_sided[0] = 1.0\nif n_fft % 2 == 0:\n    one_sided[-1] = 1.0\nspatial_axes = tuple(range(1, sig.ndim - 1))\nif FFT_METHOD == \"incoherent_power\" and len(spatial_axes) > 0:\n    cells = sig.reshape(n_t, -1, sig.shape[-1])\n    spec_c = np.fft.rfft(cells * win[:, None, None], n=n_fft, axis=0)\n    p_sq = np.mean(np.sum(np.abs(spec_c) ** 2, axis=-1), axis=1)\n    psd = one_sided * dt_eff * p_sq / w_sq\n    amplitude = one_sided * np.sqrt(p_sq) / w_sum\nelse:\n    trace = sig.mean(axis=spatial_axes) if len(spatial_axes) > 0 else sig\n    spec_c = np.fft.rfft(trace * win[:, None], n=n_fft, axis=0)\n    p_sq = np.sum(np.abs(spec_c) ** 2, axis=-1)\n    psd = one_sided * dt_eff * p_sq / w_sq  # [1/Hz]\n    amplitude = one_sided * np.sqrt(p_sq) / w_sum\npower = psd * df_hz  # [m^2]{dc_tail}",
                pad = spec.zero_pad_factor
            )
        }
        TrajectoryOperation::Dispersion1d => {
            let dc_tail = if band_mask_expr.is_empty() {
                String::new()
            } else {
                format!("\n{band_mask_expr}\ns_kf[suppress_mask, :] = 0.0\npsd[suppress_mask] = 0.0")
            };
            format!(
                "# Sum one-sided power over orthogonal real channels (preserves right-handed LLG +k/+omega branch)\nprof = sig.mean(axis=2) if sig.ndim >= 4 else sig  # (nt, nx, n_ch)\nn_fft = n_t * {pad}\nn_prop = prof.shape[1]\nn_k = n_prop * {k_zp}\nn_freq = n_fft // 2 + 1\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.arange(n_freq, dtype=np.float64) / (n_fft * dt_eff)\nk_rad_m = np.fft.fftshift(2.0 * np.pi * np.fft.fftfreq(n_k, d=cell_size_eff[0]))\nk_t = np.fft.fftshift(np.fft.fft(prof, n=n_k, axis=1), axes=1)\nspec_kf = np.fft.ifft(k_t * win[:, None, None], n=n_fft, axis=0) * n_fft\none_sided = np.full((n_freq, 1), 2.0, dtype=np.float64)\none_sided[0, 0] = 1.0\nif n_fft % 2 == 0:\n    one_sided[-1, 0] = 1.0\ns_kf = one_sided * dt_eff * np.sum(np.abs(spec_kf[:n_freq]) ** 2, axis=-1) / max((n_prop * n_prop) * w_sq, 1e-30)\npsd = np.sum(s_kf, axis=1) * (n_prop / max(1, n_k)){dc_tail}",
                pad = spec.zero_pad_factor,
                k_zp = spec.k_zero_pad_factor.max(1)
            )
        }
        TrajectoryOperation::Dispersion3d => {
            let dc_tail = if band_mask_expr.is_empty() {
                String::new()
            } else {
                format!("\n{band_mask_expr}\ns_kkf[suppress_mask, :, :] = 0.0\npsd[suppress_mask] = 0.0")
            };
            format!(
                "n_fft = n_t * {pad}\nnx, ny = sig.shape[1], sig.shape[2]\nnkx, nky = nx * {k_zp}, ny * {k_zp}\nn_freq = n_fft // 2 + 1\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.arange(n_freq, dtype=np.float64) / (n_fft * dt_eff)\nkx_rad_m = np.fft.fftshift(2.0 * np.pi * np.fft.fftfreq(nkx, d=cell_size_eff[0]))\nky_rad_m = np.fft.fftshift(2.0 * np.pi * np.fft.fftfreq(nky, d=cell_size_eff[1]))\nk2_t = np.fft.fftshift(np.fft.fft2(sig, s=(nkx, nky), axes=(1, 2)), axes=(1, 2))\nspec_kkf = np.fft.ifft(k2_t * win[:, None, None, None], n=n_fft, axis=0) * n_fft\none_sided = np.full((n_freq, 1, 1), 2.0, dtype=np.float64)\none_sided[0, 0, 0] = 1.0\nif n_fft % 2 == 0:\n    one_sided[-1, 0, 0] = 1.0\ns_kkf = one_sided * dt_eff * np.sum(np.abs(spec_kkf[:n_freq]) ** 2, axis=-1) / max(((nx * ny) ** 2) * w_sq, 1e-30)\npsd = np.sum(s_kkf, axis=(1, 2)) * ((nx * ny) / max(1, nkx * nky)){dc_tail}\nridge_ghz = freq_hz[1 + np.argmax(s_kkf[1:], axis=0)] * 1e-9",
                pad = spec.zero_pad_factor,
                k_zp = spec.k_zero_pad_factor.max(1)
            )
        }
        TrajectoryOperation::Stft => {
            let win_arg = match spec.window {
                TrajectoryWindow::Rect => "\"boxcar\"".to_string(),
                TrajectoryWindow::Hamming => "\"hamming\"".to_string(),
                TrajectoryWindow::BlackmanHarris => "\"blackmanharris\"".to_string(),
                TrajectoryWindow::Kaiser => format!("(\"kaiser\", {kaiser_beta})"),
                TrajectoryWindow::Tukey => format!("(\"tukey\", {tukey_alpha})"),
                TrajectoryWindow::Flattop => "\"flattop\"".to_string(),
                TrajectoryWindow::Hann => "\"hann\"".to_string(),
            };
            let nperseg_expr = match spec.stft_window_samples {
                Some(v) => format!("min({v}, n_t)"),
                None => "min(128, max(8, n_t // 4))".to_string(),
            };
            let hop_expr = match spec.stft_hop_samples {
                Some(v) => format!("max(1, {v})"),
                None => "max(1, seg_len // 4)".to_string(),
            };
            let dc_tail = if band_mask_expr.is_empty() {
                String::new()
            } else {
                format!("\n{band_mask_expr}\nstft_psd[suppress_mask, :] = 0.0")
            };
            format!(
                "spatial_axes = tuple(range(1, sig.ndim - 1))\ntrace = sig.mean(axis=spatial_axes) if len(spatial_axes) > 0 else sig\nseg_len = {nperseg_expr}\nseg_hop = {hop_expr}\nseg_fft = seg_len * {pad}\nfreq_hz, t_stft, zxx = signal.stft(trace, fs=1.0 / dt_eff, window={win_arg}, nperseg=seg_len, noverlap=max(0, seg_len - seg_hop), nfft=seg_fft, detrend=False, boundary=None, padded=False, scaling=\"psd\", return_onesided=True, axis=0)\none_sided = np.full((len(freq_hz), 1), 2.0, dtype=np.float64)\none_sided[0, 0] = 1.0\nif seg_fft % 2 == 0:\n    one_sided[-1, 0] = 1.0\nstft_psd = one_sided * np.sum(np.abs(zxx) ** 2, axis=1){dc_tail}",
                pad = spec.zero_pad_factor,
            )
        }
        TrajectoryOperation::CoreTracking => {
            format!(
                "# Berg-Luscher topological charge Q(t), charge-weighted centroid (x_c, y_c), and orbit FFT\ndef berg_luscher_plaq(m2d):\n    s00, s10, s11, s01 = m2d[:-1, :-1], m2d[1:, :-1], m2d[1:, 1:], m2d[:-1, 1:]\n    def tri(a, b, c):\n        num = np.einsum(\"ijk,ijk->ij\", a, np.cross(b, c))\n        den = 1.0 + np.einsum(\"ijk,ijk->ij\", a, b) + np.einsum(\"ijk,ijk->ij\", b, c) + np.einsum(\"ijk,ijk->ij\", c, a)\n        return np.arctan2(num, den) / (2.0 * np.pi)\n    return tri(s00, s10, s11) + tri(s00, s11, s01)\nqs, x_c, y_c = [], [], []\nfor frame in roi:\n    m2d = frame.mean(axis=2) if frame.ndim == 4 else frame\n    norms = np.linalg.norm(m2d, axis=-1, keepdims=True)\n    m2d = np.where(norms > 1e-12, m2d / np.maximum(norms, 1e-12), 0.0)\n    qp = berg_luscher_plaq(m2d)\n    qs.append(float(qp.sum()))\n    w = np.abs(qp)\n    w_sum = float(w.sum())\n    if w_sum > 1e-4:\n        ix = (np.arange(qp.shape[0])[:, None] + 0.5) * cell_size_eff[0]\n        iy = (np.arange(qp.shape[1])[None, :] + 0.5) * cell_size_eff[1]\n        x_c.append(float((w * ix).sum() / w_sum))\n        y_c.append(float((w * iy).sum() / w_sum))\n    else:\n        mz4 = m2d[..., 2] ** 4\n        m_sum = float(mz4.sum())\n        ix = np.arange(m2d.shape[0])[:, None] * cell_size_eff[0]\n        iy = np.arange(m2d.shape[1])[None, :] * cell_size_eff[1]\n        x_c.append(float((mz4 * ix).sum() / m_sum) if m_sum > 1e-12 else 0.5 * m2d.shape[0] * cell_size_eff[0])\n        y_c.append(float((mz4 * iy).sum() / m_sum) if m_sum > 1e-12 else 0.5 * m2d.shape[1] * cell_size_eff[1])\nqs, x_c, y_c = np.asarray(qs), np.asarray(x_c), np.asarray(y_c)\nn_fft = len(x_c) * {pad}\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.fft.rfftfreq(n_fft, d=dt_eff)\nsx = np.fft.rfft((x_c - x_c.mean()) * win, n=n_fft)\nsy = np.fft.rfft((y_c - y_c.mean()) * win, n=n_fft)\norbit_psd = 2.0 * dt_eff * (np.abs(sx) ** 2 + np.abs(sy) ** 2) / w_sq\ngyrotropic_frequency_hz = float(freq_hz[1 + np.argmax(orbit_psd[1:])]) if len(freq_hz) > 1 else None",
                pad = spec.zero_pad_factor,
            )
        }
    };
    let _ = is_transverse;

    let strides_py = match spec.strides {
        Some([st, sz, sy, sx]) => format!("({st}, {sz}, {sy}, {sx})"),
        None => "(1, 1, 1, 1)".to_string(),
    };
    let downsample_py = match spec.downsample_shape {
        Some([tz, ty, tx]) => format!("({tz}, {ty}, {tx})"),
        None => "None".to_string(),
    };
    let fft_method_py = match spec.fft_method {
        TrajectoryFftMethod::CoherentMean => "coherent_mean",
        TrajectoryFftMethod::IncoherentPower => "incoherent_power",
    };

    let roi_box_py = match spec.roi_box {
        Some([x0, x1, y0, y1]) => format!("({x0}, {x1}, {y0}, {y1})"),
        None => "None".to_string(),
    };
    let target_scope_json = target_summary
        .and_then(|s| serde_json::to_string(s).ok())
        .or_else(|| spec.target_scope.as_ref().and_then(|s| serde_json::to_string(s).ok()))
        .map(|s| format!("r'''{}'''", s.replace("'''", "\\'\\'\\'")))
        .unwrap_or_else(|| "None".to_string());

    format!(
        r#"#!/usr/bin/env python3
"""Reproducible Fullmag trajectory postprocessing script."""
import numpy as np
from scipy import signal

PATH = "{escaped_path}"
DT_S = {dt_s:.6e}
CELL_SIZE_M = ({dx:.6e}, {dy:.6e}, {dz:.6e})
FRAME_START = {frame_start}
FRAME_END = {frame_end}
ROI_CROP_ABSORBER = {roi_crop}
ROI_BOX = {roi_box_py}
TARGET_SCOPE_JSON = {target_scope_json}
STRIDES_TZYX = {strides_py}
DOWNSAMPLE_ZYX = {downsample_py}
FFT_METHOD = "{fft_method_py}"

{loader_block}

t_win = time_s[FRAME_START:FRAME_END:STRIDES_TZYX[0]]
if len(t_win) >= 2:
    _dts = np.diff(t_win)
    if not np.all(np.isfinite(_dts)) or np.any(_dts <= 0.0):
        raise ValueError("trajectory time_s axis must be strictly increasing and finite")
    dt_eff = float(np.mean(_dts))
else:
    dt_eff = DT_S * STRIDES_TZYX[0]

roi = data[FRAME_START:FRAME_END:STRIDES_TZYX[0]]
# 1) Apply ROI crop BEFORE spatial striding/downsampling (matches Fullmag backend)
if ROI_BOX is not None and roi.ndim >= 4:
    x0, x1, y0, y1 = ROI_BOX
    roi = roi[:, x0:x1, y0:y1, ...]
elif ROI_CROP_ABSORBER and roi.ndim >= 4:
    mx = max(1, roi.shape[1] // 8) if roi.shape[1] >= 8 else 0
    my = max(1, roi.shape[2] // 8) if roi.shape[2] >= 8 else 0
    roi = roi[:, mx:roi.shape[1]-mx, my:roi.shape[2]-my, ...]

# 2) Apply spatial decimation strides & track effective cell spacing
dx_eff = CELL_SIZE_M[0] * STRIDES_TZYX[3]
dy_eff = CELL_SIZE_M[1] * STRIDES_TZYX[2]
dz_eff = CELL_SIZE_M[2] * STRIDES_TZYX[1]
if roi.ndim == 5:
    roi = roi[:, ::STRIDES_TZYX[3], ::STRIDES_TZYX[2], ::STRIDES_TZYX[1], :]
elif roi.ndim == 4:
    roi = roi[:, ::STRIDES_TZYX[3], ::STRIDES_TZYX[2], :]

# 3) Optional block-mean spatial downsampling [tz, ty, tx]
if DOWNSAMPLE_ZYX is not None and roi.ndim >= 4:
    tz, ty, tx = DOWNSAMPLE_ZYX
    nx_s, ny_s = roi.shape[1], roi.shape[2]
    tx = max(1, min(tx, nx_s))
    ty = max(1, min(ty, ny_s))
    dx_eff *= nx_s / tx
    dy_eff *= ny_s / ty
    x_bins = [(i * nx_s // tx, max(i * nx_s // tx + 1, (i + 1) * nx_s // tx)) for i in range(tx)]
    y_bins = [(j * ny_s // ty, max(j * ny_s // ty + 1, (j + 1) * ny_s // ty)) for j in range(ty)]
    if roi.ndim == 5:
        nz_s = roi.shape[3]
        tz = max(1, min(tz, nz_s))
        dz_eff *= nz_s / tz
        z_bins = [(k * nz_s // tz, max(k * nz_s // tz + 1, (k + 1) * nz_s // tz)) for k in range(tz)]
        ds = np.empty((roi.shape[0], tx, ty, tz, roi.shape[4]), dtype=np.float64)
        for i, (xa, xb) in enumerate(x_bins):
            for j, (ya, yb) in enumerate(y_bins):
                for k, (za, zb) in enumerate(z_bins):
                    ds[:, i, j, k, :] = roi[:, xa:xb, ya:yb, za:zb, :].mean(axis=(1, 2, 3))
        roi = ds
    else:
        ds = np.empty((roi.shape[0], tx, ty, roi.shape[3]), dtype=np.float64)
        for i, (xa, xb) in enumerate(x_bins):
            for j, (ya, yb) in enumerate(y_bins):
                ds[:, i, j, :] = roi[:, xa:xb, ya:yb, :].mean(axis=(1, 2))
        roi = ds

if roi.ndim == 5:
    roi = roi.mean(axis=3)
cell_size_eff = (dx_eff, dy_eff, dz_eff)

n_t = roi.shape[0]
{comp_expr}
{baseline_expr}{detrend_expr}
{win_expr}

{op_block}
"#,
        dx = cell_size_m[0],
        dy = cell_size_m[1],
        dz = cell_size_m[2],
        roi_crop = if spec.roi_crop_absorber { "True" } else { "False" },
    )
}

// ============================================================================
// Comprehensive Unit Tests (Zarr v2, Zarr v3, .zarr.zip, 5 Transforms, Cache)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use serde_json::json;
    use std::io::Write;
    use std::time::Instant;
    use tempfile::TempDir;
    use zip::write::SimpleFileOptions;

    #[test]
    fn texture_series_requires_consistent_explicit_parameters_and_units() {
        let member = |key: &str, unit: &str, value: f64| {
            json!({"parameter_name": key, "parameter_unit": unit, "parameter_value": value,
                   "B_ext_mT": value}).as_object().cloned()
        };
        let scan = |second| detect_sweep_from_attr_maps(&[member("field", "mT", 10.0), second], "manifest");
        assert!(scan(member("current", "mT", 20.0)).is_none());
        assert!(scan(member("field", "T", 20.0)).is_none());
        assert!(scan(member("field", "", 20.0)).is_none());
        assert!(scan(None).is_none());
        assert_eq!(scan(member("field", "mT", 20.0)).unwrap().values, vec![10.0, 20.0]);
    }

    fn write_zarr_v2_store(
        root: &Path,
        shape: [usize; 5],
        chunks: [usize; 5],
        dt_s: f64,
        cell_size_m: [f64; 3],
        gzip: bool,
        generator: impl Fn(usize, usize, usize, usize) -> [f32; 3],
    ) {
        let [nt, nx, ny, nz, nc] = shape;
        let [ct, cx, cy, cz, cc] = chunks;
        assert_eq!(nc, 3);
        fs::create_dir_all(root.join("m_t")).unwrap();
        fs::write(root.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(
            root.join(".zattrs"),
            serde_json::to_vec_pretty(&json!({
                "dt_s": dt_s,
                "cell_size_m": cell_size_m
            }))
            .unwrap(),
        )
        .unwrap();

        let compressor = if gzip {
            json!({"id": "gzip", "level": 1})
        } else {
            Value::Null
        };
        fs::write(
            root.join("m_t/.zarray"),
            serde_json::to_vec_pretty(&json!({
                "zarr_format": 2,
                "shape": shape,
                "chunks": chunks,
                "dtype": "<f4",
                "compressor": compressor,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();

        for itc in 0..nt.div_ceil(ct) {
            for ixc in 0..nx.div_ceil(cx) {
                for iyc in 0..ny.div_ceil(cy) {
                    for izc in 0..nz.div_ceil(cz) {
                        let mut raw = Vec::with_capacity(ct * cx * cy * cz * cc * 4);
                        for lt in 0..ct {
                            let t = itc * ct + lt;
                            for lx in 0..cx {
                                let x = ixc * cx + lx;
                                for ly in 0..cy {
                                    let y = iyc * cy + ly;
                                    for lz in 0..cz {
                                        let z = izc * cz + lz;
                                        let v = if t < nt && x < nx && y < ny && z < nz {
                                            generator(t, x, y, z)
                                        } else {
                                            [0.0; 3]
                                        };
                                        for c in 0..cc {
                                            raw.extend_from_slice(&v[c].to_le_bytes());
                                        }
                                    }
                                }
                            }
                        }
                        let payload = if gzip {
                            let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
                            enc.write_all(&raw).unwrap();
                            enc.finish().unwrap()
                        } else {
                            raw
                        };
                        let key = format!("{itc}.{ixc}.{iyc}.{izc}.0");
                        fs::write(root.join("m_t").join(key), payload).unwrap();
                    }
                }
            }
        }
    }

    fn base_spec(path: &Path, operation: TrajectoryOperation) -> TrajectoryPipelineSpec {
        TrajectoryPipelineSpec {
            path: path.to_string_lossy().into_owned(),
            array_name: Some("m_t".to_string()),
            t_start_s: None,
            t_end_s: None,
            frame_start: None,
            frame_end: None,
            baseline: TrajectoryBaseline::Mean,
            reference_m0_path: None,
            detrend: TrajectoryDetrend::None,
            roi_crop_absorber: false,
            roi_box: None,
            z_range: None,
            strides: None,
            downsample_shape: None,
            window: TrajectoryWindow::Hann,
            window_param: None,
            remove_dc_bin: false,
            f_min_hz: None,
            f_max_hz: None,
            zero_pad_factor: 2,
            component: TrajectoryComponent::Mz,
            fft_method: TrajectoryFftMethod::CoherentMean,
            operation,
            axis_angle_deg: Some(0.0),
            focus_frequency_hz: None,
            focus_frequencies_hz: Vec::new(),
            mode_wavevector_rad_per_m: None,
            extract_mode_3d: false,
            space_window: TrajectoryWindow::Rect,
            space_window_param: None,
            k_zero_pad_factor: 1,
            orth_avg_mode: TrajectoryOrthAvgMode::CoherentMagnetization,
            fold_period_m: None,
            fold_agg: TrajectoryFoldAgg::Sum,
            apply_als_baseline: false,
            als_lambda: None,
            als_p: None,
            compute_device: TrajectoryComputeDevice::Auto,
            vram_budget_mb: None,
            persist_to_results: false,
            stft_window_samples: None,
            stft_hop_samples: None,
            absorber_margin_cells: None,
            target_scope: None,
        }
    }

    #[test]
    fn trajectory_readers_reject_nonlinear_fem_orbits_before_cache_lookup() {
        let tmp = TempDir::new().unwrap();
        let bundle = tmp.path().join("run.zarr");
        let store = bundle.join("artifacts/nonlinear_orbit.zarr");
        write_zarr_v2_store(
            &store,
            [8, 1, 1, 1, 3],
            [8, 1, 1, 1, 3],
            1.0e-12,
            [1.0e-9; 3],
            false,
            |t, _, _, _| [0.0, 0.0, (t as f32).sin()],
        );
        fs::write(bundle.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(
            bundle.join(".zattrs"),
            r#"{"schema_version":"fullmag.project_results.v1"}"#,
        )
        .unwrap();
        let mut spec = base_spec(&bundle, TrajectoryOperation::TemporalFft);
        spec.compute_device = TrajectoryComputeDevice::Cpu;
        let cached_key = compute_cache_key(&bundle, &spec, None);
        run_trajectory_pipeline_on_disk(&bundle, &spec, None).unwrap();
        assert!(
            run_trajectory_pipeline_on_disk(&bundle, &spec, None)
                .unwrap()
                .cached
        );

        for method in ["hbm_s2", "tw_bloch_s2"] {
            fs::write(
                store.join(".zattrs"),
                serde_json::to_vec(&json!({
                    "schema_version": "fullmag.stage_autosave.v1",
                    "target": "nonlinear_orbit",
                    "provenance": {
                        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
                        "method": method,
                    },
                }))
                .unwrap(),
            )
            .unwrap();
            for path in [&store, &bundle] {
                let inspect = inspect_trajectory_on_disk(path, None);
                assert!(
                    matches!(inspect, Err(error) if error.message.contains("FEM mesh-aware analysis"))
                );
                let frame = read_trajectory_frame_on_disk(path, None, 0, None);
                assert!(
                    matches!(frame, Err(error) if error.message.contains("FEM mesh-aware analysis"))
                );
            }
            assert_eq!(compute_cache_key(&bundle, &spec, None), cached_key);
            let transform = run_trajectory_pipeline_on_disk(&bundle, &spec, None);
            assert!(
                matches!(transform, Err(error) if error.message.contains("FEM mesh-aware analysis"))
            );
        }
    }

    #[test]
    fn stage_domain_metadata_shadows_root_even_when_unreadable_or_unsupported() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let stage = root.join("stages/relax");
        fs::create_dir_all(&stage).unwrap();
        let primary = parse_zarr_v2_array(
            "stages/relax/fields/m",
            &json!({"shape": [4, 12], "chunks": [4, 12], "dtype": "<f4"}),
            Map::from_iter([("backend".to_string(), json!("fdm"))]),
        ).unwrap();
        let index = ZarrStoreIndex {
            format: TrajectoryFormat::ZarrV2,
            root_attrs: Map::new(),
            group_attrs: BTreeMap::new(),
            arrays: vec![primary.clone()],
        };
        let mut source = ZarrSource::open_dir(root);
        let canonical = json!({
            "schema_version": "fullmag.zarr_target_domains.v1",
            "discretization": "fem",
        });
        fs::write(root.join("target_domains.json"), canonical.to_string()).unwrap();
        let read = |source: &mut ZarrSource| target_scope::read_zarr_target_domains(source, &primary);
        assert_eq!(read(&mut source).unwrap().base_prefix, "");
        assert!(zarr_fem_magnetization(root, &mut source, &primary, &index));

        let local = stage.join("target_domains.json");
        fs::create_dir(&local).unwrap();
        assert!(read(&mut source).is_none());
        assert!(!zarr_fem_magnetization(root, &mut source, &primary, &index));
        fs::remove_dir(&local).unwrap();
        for contents in [
            "{".to_string(),
            json!({"schema_version": "fullmag.target_domains.v1", "discretization": "fem"}).to_string(),
            json!({"schema_version": "fullmag.zarr_target_domains.v1"}).to_string(),
        ] {
            fs::write(&local, contents).unwrap();
            assert!(read(&mut source).is_none());
            assert!(!zarr_fem_magnetization(root, &mut source, &primary, &index));
        }
        // A prefixed ZIP must resolve the same stage as an unpacked store.
        let zip_path = root.join("run.zarr.zip");
        let mut writer = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        let opts = SimpleFileOptions::default();
        for (name, contents) in [
            ("run.zarr/.zgroup", json!({"zarr_format": 2})),
            ("run.zarr/target_domains.json", canonical.clone()),
            ("run.zarr/stages/relax/target_domains.json", json!({
                "schema_version": "fullmag.target_domains.v1",
                "discretization": "fem",
            })),
        ] {
            writer.start_file(name, opts).unwrap();
            writer.write_all(contents.to_string().as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        let mut zip = ZarrSource::open_zip(&zip_path).unwrap();
        assert!(read(&mut zip).is_none());
        assert!(!zarr_fem_magnetization(&zip_path, &mut zip, &primary, &index));

        let mut current = canonical;
        current["discretization"] = json!("fdm");
        fs::write(&local, current.to_string()).unwrap();
        assert_eq!(read(&mut source).unwrap().base_prefix, "stages/relax");
        assert!(!zarr_fem_magnetization(root, &mut source, &primary, &index));
    }

    #[test]
    fn inspect_zarr_v2_is_fast_and_reports_exact_physics_limits() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("fmr_run.zarr");
        let dt_s = 2.0e-12; // f_Nyq = 250 GHz
        let dx = 4.0e-9; // k_max = pi / 4 nm
        write_zarr_v2_store(
            &store,
            [64, 8, 8, 1, 3],
            [16, 8, 8, 1, 3],
            dt_s,
            [dx, dx, 2.0e-9],
            true,
            |t, _x, _y, _z| {
                let phase = 2.0 * PI * 12.5e9 * (t as f64 * dt_s);
                [1.0, 0.05 * phase.cos() as f32, 0.05 * phase.sin() as f32]
            },
        );

        let started = Instant::now();
        let info = inspect_trajectory_on_disk(&store, None).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(info.format, TrajectoryFormat::ZarrV2);
        assert_eq!(info.selected_array, "m_t");
        assert_eq!(info.arrays.len(), 1);
        assert_eq!(info.arrays[0].shape, vec![64, 8, 8, 1, 3]);
        assert_eq!(info.arrays[0].chunks, vec![16, 8, 8, 1, 3]);
        assert!((info.dt_s - dt_s).abs() < 1.0e-18);
        assert!(info.uniform_sampling);
        assert!((info.nyquist_hz - 250.0e9).abs() < 1.0);
        assert!((info.k_max_rad_per_m - (PI / dx)).abs() < 1.0);
        assert_eq!(info.cell_size_m, [dx, dx, 2.0e-9]);
        assert!(!info.time_s_preview.is_empty());
        assert_eq!(info.mean_m_preview[0].len(), info.time_s_preview.len());
        assert!(
            elapsed.as_millis() < 50,
            "metadata-first inspect took {} ms, expected < 50 ms",
            elapsed.as_millis()
        );
    }

    #[test]
    fn fem_stage_zarr_fft_uses_the_named_table_time_column_and_preserves_nodal_phase() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("results.zarr");
        let stage = store.join("stages/stage_0001_ringdown");
        let array_name = "stages/stage_0001_ringdown/fields/m";
        let nt = 10_000usize;
        let dt = 10e-12;
        let f1 = 7.80e9;
        let f2 = 10.39e9;
        let nodes = 5;
        let write_array = |path: &Path, width: usize, attrs: Value, values: Vec<f64>| {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join(".zarray"), serde_json::to_vec(&serde_json::json!({
                "zarr_format": 2, "shape": [nt, width], "chunks": [nt, width],
                "dtype": "<f8", "compressor": null, "fill_value": null, "filters": null,
                "order": "C", "dimension_separator": "."
            })).unwrap()).unwrap();
            fs::write(path.join(".zattrs"), serde_json::to_vec(&attrs).unwrap()).unwrap();
            fs::write(path.join("0.0"), values.into_iter().flat_map(f64::to_le_bytes).collect::<Vec<_>>()).unwrap();
        };
        fs::create_dir_all(&stage).unwrap();
        fs::write(store.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        let table = (0..nt).flat_map(|it| [it as f64, 0.3e-9 + it as f64 * dt]).collect();
        write_array(&stage.join("table"), 2, serde_json::json!({"quantities":["step","t"]}), table);
        let mut frames = Vec::new();
        for it in 0..nt {
            let time = it as f64 * dt;
            let a = 2.0 * PI * f1 * time;
            let b = 2.0 * PI * f2 * time;
            // Each component is contiguous. The last node belongs only to air.
            frames.extend((0..nodes).map(|node| (node + 1) as f64 * a.cos()));
            frames.extend((0..nodes).map(|node| (node + 1) as f64 * a.sin()));
            frames.extend((0..nodes).map(|node| if node < 4 { 2.0 * a.cos() + b.cos() } else { 0.0 }));
        }
        write_array(&store.join(array_name), nodes * 3, serde_json::json!({
            "quantity":"m", "dt_s": 1.0e-12, "provenance": {"execution_engine":"fem_native_gpu"}
        }), frames);
        let payload = fullmag_runner::FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "ringdown".into(),
            mesh_id: "ringdown:test".into(),
            nodes: vec![[0.,0.,0.], [1e-9,0.,0.], [0.,1e-9,0.], [0.,0.,1e-9], [0.,0.,-1e-9]],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0,1,2,3], [0,2,1,4]]),
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0,1,3], [0,2,4]]),
            element_markers: vec![1,0],
            boundary_markers: vec![1, 0],
            periodic_boundary_pairs: vec![],
            periodic_node_pairs: vec![],
            object_segments: vec![],
            mesh_parts: vec![],
            domain_mesh_mode: Some("shared_domain_mesh_with_air".into()),
            domain_frame: None,
            generation_id: Some("ringdown:test".into()),
            per_domain_quality: Default::default(),
            build_report: None,
        };
        fs::write(stage.join("fem_mesh.json"), serde_json::to_vec(&payload).unwrap()).unwrap();
        let meta = inspect_trajectory_on_disk(&store, Some(array_name)).unwrap();
        assert_eq!(meta.axis_order, "fem_nodal");
        assert_eq!(meta.time_sampling_method.as_deref(), Some("stage_table"));
        assert!((meta.dt_s - dt).abs() < 1e-22);
        let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec.array_name = Some(array_name.to_owned());
        spec.window = TrajectoryWindow::Rect;
        spec.zero_pad_factor = 1;
        spec.compute_device = TrajectoryComputeDevice::Cpu;
        let result = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        assert!((result.dt_s_effective.unwrap() - dt).abs() < 1e-22);
        assert!(result.fem_nodal.unwrap());
        assert!(result.mode_slice_2d.is_none() && result.mode_volumes_3d.is_none());
        assert!(result.peaks.iter().any(|peak| (peak.frequency_hz - f1).abs() < 1.0));
        assert!(result.peaks.iter().any(|peak| (peak.frequency_hz - f2).abs() < 1.0));

        spec.focus_frequency_hz = Some(f1);
        spec.extract_mode_3d = true;
        spec.component = TrajectoryComponent::All;
        let mode = run_trajectory_pipeline_inner(&store, &spec, None, true).unwrap()
            .mode_volumes_3d.unwrap().remove(0);
        let support = read_fem_mode_support(&store, Some(array_name), None).unwrap();
        let mesh = support.mesh.unwrap();
        let (indices, values) = magnetic_fem_mode_values(&mesh, None, &mode).unwrap();
        assert_eq!(indices, [0, 1, 2, 3]);
        for (index, node) in values.chunks_exact(6).enumerate() {
            let amplitude = (index + 1) as f64;
            for (actual, expected) in node.iter().zip([amplitude, 0., 0., -amplitude, 2., 0.]) {
                assert!((actual - expected).abs() < 1e-7, "node {index}: {node:?}");
            }
        }
        let bytes = encode_fem_mode(&mesh, None, &mode).unwrap();
        let topology_len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(&bytes[4..8], b"FMMT");
        assert_eq!(&bytes[4+topology_len..8+topology_len], b"FMVP");
    }

    #[test]
    fn zarr_field_index_selects_only_the_requested_stage_and_quantity() {
        let primary = parse_zarr_v2_array("stages/stage_0001_ringdown/fields/m", &serde_json::json!({
            "shape":[2,6], "chunks":[1,6], "dtype":"<f8"
        }), Map::new()).unwrap();
        let bytes = br#"{"payload_ref":"stages/stage_0000_relax/fields/m/0","coordinate":{"kind":"physical_time","time_s":0.0}}
{"payload_ref":"stages/stage_0001_ringdown/fields/h/0","coordinate":{"kind":"physical_time","time_s":0.1}}
{"payload_ref":"stages/stage_0001_ringdown/fields/m/1","coordinate":{"kind":"physical_time","time_s":0.3}}
{"payload_ref":"stages/stage_0001_ringdown/fields/m/0","coordinate":{"kind":"physical_time","time_s":0.2}}"#;
        assert_eq!(parse_continuous_index_jsonl_times(bytes, &primary), Some(vec![0.2, 0.3]));
    }

    #[test]
    fn temporal_fft_extracts_exact_peak_spatial_mode_and_hits_cache() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("modes.zarr");
        let artifact_dir = tmp.path().join("artifacts");
        fs::create_dir_all(&artifact_dir).unwrap();

        let nt = 128usize;
        let nx = 8usize;
        let ny = 8usize;
        let dt_s = 2.0e-12;
        let f_target = 15.625e9; // exact bin: 15.625 GHz = 4 / (128 * 2 ps)

        write_zarr_v2_store(
            &store,
            [nt, nx, ny, 1, 3],
            [32, nx, ny, 1, 3],
            dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, x, y, _z| {
                // Spatial profile stronger in right half (x >= 4) with uniform phase.
                let amp = if x >= 4 { 0.4 } else { 0.1 };
                let phase_shift = if y >= 4 { 0.5 } else { 0.0 };
                let mz = amp * (2.0 * PI * f_target * (t as f64 * dt_s) + phase_shift).sin();
                [1.0, 0.0, mz as f32]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec.persist_to_results = true;
        spec.zero_pad_factor = 4;

        let res1 = run_trajectory_pipeline_on_disk(&store, &spec, Some(&artifact_dir)).unwrap();
        assert!(!res1.cached);
        assert!(res1.persisted_artifact_path.is_some());
        assert!(!res1.peaks.is_empty());
        let f_peak = res1.peaks[0].frequency_hz;
        assert!(
            (f_peak - f_target).abs() < 0.5e9,
            "expected peak near {f_target:.3e} Hz, got {f_peak:.3e} Hz"
        );
        assert_eq!(res1.chi_real.len(), res1.frequencies_hz.len());
        assert_eq!(res1.chi_imag.len(), res1.frequencies_hz.len());
        assert!(res1.python_script.contains("import zarr"));

        let slice = res1.mode_slice_2d.as_ref().expect("mode_slice_2d present");
        assert_eq!((slice.nx, slice.ny), (nx, ny));
        assert_eq!(slice.amplitude.len(), nx * ny);
        // Right half (x=6) must have ~4x amplitude of left half (x=1).
        let left_amp = slice.amplitude[1 * nx + 1];
        let right_amp = slice.amplitude[1 * nx + 6];
        assert!(
            right_amp > left_amp * 2.5,
            "expected right_amp ({right_amp}) >> left_amp ({left_amp})"
        );

        // Second run with identical spec hits deterministic cache!
        let res2 = run_trajectory_pipeline_on_disk(&store, &spec, Some(&artifact_dir)).unwrap();
        assert!(res2.cached);
        assert_eq!(res1.cache_key, res2.cache_key);
        assert_eq!(res1.peaks, res2.peaks);
    }

    #[test]
    fn dispersion_1d_recovers_positive_k_traveling_wave_peak() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("wave1d.zarr");
        let nt = 64usize;
        let nx = 32usize;
        let ny = 4usize;
        let dt_s = 2.0e-12;
        let dx = 5.0e-9;
        let k_bin = 4.0;
        let f_bin = 5.0;
        let k0 = 2.0 * PI * k_bin / (nx as f64 * dx);
        let f0 = f_bin / (nt as f64 * dt_s);

        write_zarr_v2_store(
            &store,
            [nt, nx, ny, 1, 3],
            [16, nx, ny, 1, 3],
            dt_s,
            [dx, dx, 5.0e-9],
            false,
            |t, x, _y, _z| {
                let arg = k0 * (x as f64 * dx) - 2.0 * PI * f0 * (t as f64 * dt_s);
                [1.0, 0.0, arg.cos() as f32]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::Dispersion1d);
        spec.zero_pad_factor = 1;
        spec.window = TrajectoryWindow::Rect;

        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        let hm = res.heatmap_2d.as_ref().unwrap();
        let [nf, nk] = hm.shape;
        assert_eq!(nf, res.frequencies_hz.len());
        assert_eq!(nk, res.k_axis_rad_per_m.len());

        // Find argmax in S(k, f).
        let (max_idx, _) = hm
            .values
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap();
        let best_f = res.frequencies_hz[max_idx / nk];
        let best_k = res.k_axis_rad_per_m[max_idx % nk];
        assert!(
            (best_f - f0).abs() < 1.0e8,
            "expected f0={f0:.3e}, got {best_f:.3e}"
        );
        assert!(
            (best_k - k0).abs() < 1.0e6,
            "expected +k0={k0:.3e}, got {best_k:.3e}"
        );
    }

    #[test]
    fn selected_wavevector_separates_counterpropagating_modes_before_thickness_average() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("two-waves.zarr");
        let (nt, nx, ny, nz) = (64usize, 32usize, 3usize, 2usize);
        let (dt, dx) = (2e-12, 2e-9);
        write_zarr_v2_store(
            &store,
            [nt, nx, ny, nz, 3],
            [16, nx, ny, nz, 3],
            dt,
            [dx, 5e-9, 3e-9],
            false,
            |t, x, y, z| {
                let w = 2.0 * PI * 5.0 * t as f64 / nt as f64;
                let p = 2.0 * PI * x as f64 / nx as f64;
                let a = 0.12 + 0.02 * z as f64 + 0.003 * y as f64;
                let mz = a * (4.0 * p - w + 0.3 * z as f64).cos() + 0.07 * (-3.0 * p - w).cos();
                [1.0, 0.0, mz as f32]
            },
        );
        let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec.focus_frequency_hz = Some(5.0 / (nt as f64 * dt));
        spec.extract_mode_3d = true;
        spec.component = TrajectoryComponent::Mz;
        spec.compute_device = TrajectoryComputeDevice::Cpu;
        spec.window = TrajectoryWindow::Rect;
        spec.zero_pad_factor = 1;
        let mut keys = BTreeSet::new();
        for bin in [4.0, -3.0] {
            let k = 2.0 * PI * bin / (nx as f64 * dx);
            spec.mode_wavevector_rad_per_m = Some(vec![k]);
            let result = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
            assert!(keys.insert(result.cache_key));
            let volume = &result.mode_volumes_3d.as_ref().unwrap()[0];
            let slice = result.mode_slice_2d.as_ref().unwrap();
            assert_eq!(volume.mode_wavevector_rad_per_m, spec.mode_wavevector_rad_per_m);
            assert_eq!(slice.mode_wavevector_rad_per_m, spec.mode_wavevector_rad_per_m);
            for y in 0..ny {
                for x in 0..nx {
                    let mut mean = Complex::new(0.0, 0.0);
                    for z in 0..nz {
                        let i = (z * ny + y) * nx + x;
                        let (amplitude, phase) = if bin > 0.0 {
                            (0.12 + 0.02 * z as f64 + 0.003 * y as f64, 0.3 * z as f64)
                        } else {
                            (0.07, 0.0)
                        };
                        let expected = Complex::from_polar(amplitude, -k * dx * x as f64 - phase);
                        let actual = Complex::new(volume.re[i], volume.im[i]);
                        assert!((actual - expected).norm() < 1e-5);
                        mean += expected / nz as f64;
                    }
                    let j = y * nx + x;
                    let actual = Complex::from_polar(slice.amplitude[j], slice.phase[j]);
                    assert!((actual - mean).norm() < 1e-5);
                }
            }
        }
        spec.mode_wavevector_rad_per_m = None;
        let profile = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        assert!(keys.insert(profile.cache_key));
        assert!((profile.mode_volumes_3d.unwrap()[0].re[0] - 0.19).abs() < 1e-5);
    }

    #[test]
    fn single_k_projection_preserves_the_mask_and_rejects_bad_selection() {
        let mut spec = base_spec(Path::new("grid.zarr"), TrajectoryOperation::TemporalFft);
        spec.mode_wavevector_rad_per_m = Some(vec![0.0, 0.0]);
        assert!(validate_pipeline_spec(&spec).is_err());
        spec.focus_frequency_hz = Some(1e9);
        let mut re = vec![1.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut im = vec![0.0; 8];
        let grid = [2, 2, 2];
        let mask = [1, 0, 1, 0, 0, 0, 0, 0];
        mode_projection::project_spatial_mode(
            &spec, grid, [1.0; 3], Some(&mask), 1, &mut re, &mut im,
        ).unwrap();
        assert_eq!(re, [1.5, 0.0, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0]);
        spec.mode_wavevector_rad_per_m = Some(vec![4.0]);
        assert!(mode_projection::project_spatial_mode(
            &spec, grid, [1.0; 3], None, 1, &mut re, &mut im,
        ).is_err());
        spec.focus_frequencies_hz = vec![1e9];
        assert!(validate_pipeline_spec(&spec).is_err());
    }

    #[test]
    fn dispersion_y_only_recovers_the_signed_fft_bin() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("wave_y.zarr");
        let (nt, ny) = (64usize, 32usize);
        let (dt, dy) = (2.0e-12, 5.0e-9);
        let k0 = 2.0 * PI * 4.0 / (ny as f64 * dy);
        let f0 = 5.0 / (nt as f64 * dt);
        write_zarr_v2_store(
            &store,
            [nt, 1, ny, 1, 3],
            [16, 1, ny, 1, 3],
            dt,
            [2.0e-9, dy, 3.0e-9],
            false,
            |t, _x, y, _z| {
                let phase = k0 * dy * y as f64 - 2.0 * PI * f0 * dt * t as f64;
                [1.0, 0.0, phase.cos() as f32]
            },
        );
        let mut spec = base_spec(&store, TrajectoryOperation::Dispersion1d);
        spec.axis_angle_deg = Some(90.0);
        spec.zero_pad_factor = 1;
        spec.window = TrajectoryWindow::Rect;
        spec.component = TrajectoryComponent::Mz;
        spec.compute_device = TrajectoryComputeDevice::Cpu;
        let result = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        let map = result.heatmap_2d.as_ref().unwrap();
        assert_eq!(map.shape, [nt / 2 + 1, ny]);
        let (peak, amplitude) = map
            .values
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap();
        assert!(*amplitude > 0.0);
        assert!((result.frequencies_hz[peak / ny] - f0).abs() < 1.0);
        assert!((result.k_axis_rad_per_m[peak % ny] - k0).abs() < 1.0);
    }

    #[test]
    fn dispersion_3d_recovers_2d_ridge_and_ifc_slice() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("wave3d.zarr");
        let nt = 32usize;
        let nx = 16usize;
        let ny = 16usize;
        let dt_s = 2.0e-12;
        let dx = 5.0e-9;
        let kx0 = 2.0 * PI * 2.0 / (nx as f64 * dx);
        let ky0 = 2.0 * PI * 3.0 / (ny as f64 * dx);
        let f0 = 4.0 / (nt as f64 * dt_s);

        write_zarr_v2_store(
            &store,
            [nt, nx, ny, 1, 3],
            [16, nx, ny, 1, 3],
            dt_s,
            [dx, dx, 5.0e-9],
            false,
            |t, x, y, _z| {
                let arg = kx0 * (x as f64 * dx) + ky0 * (y as f64 * dx)
                    - 2.0 * PI * f0 * (t as f64 * dt_s);
                [0.0, 0.0, arg.cos() as f32]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::Dispersion3d);
        spec.zero_pad_factor = 1;
        spec.window = TrajectoryWindow::Rect;
        spec.focus_frequency_hz = Some(f0);

        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        let surf = res.surface_3d_freq_hz.as_ref().unwrap();
        assert_eq!(surf.shape, [nx, ny]);
        assert_eq!(surf.values.len(), nx * ny);
        assert_eq!(surf.ifc_slice_values.len(), nx * ny);

        let (best_cell, _) = surf
            .ifc_slice_values
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap();
        let best_kx = res.k_axis_rad_per_m[best_cell / ny];
        let best_ky = res.k2_axis_rad_per_m[best_cell % ny];
        assert!((best_kx - kx0).abs() < 1.0e6);
        assert!((best_ky - ky0).abs() < 1.0e6);
        assert!((surf.values[best_cell] - f0).abs() < 1.0e8);
    }

    #[test]
    fn stft_tracks_chirp_frequency_evolution() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("chirp.zarr");
        let nt = 128usize;
        let dt_s = 2.0e-12;
        let f_early = 20.0e9;
        let f_late = 60.0e9;

        write_zarr_v2_store(
            &store,
            [nt, 4, 4, 1, 3],
            [32, 4, 4, 1, 3],
            dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _x, _y, _z| {
                let freq = if t < nt / 2 { f_early } else { f_late };
                let mz = (2.0 * PI * freq * (t as f64 * dt_s)).sin() as f32;
                [1.0, 0.0, mz]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::Stft);
        spec.stft_window_samples = Some(32);
        spec.stft_hop_samples = Some(16);
        spec.zero_pad_factor = 2;

        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        let hm = res.heatmap_2d.as_ref().unwrap();
        let [nf, nw] = hm.shape;
        assert_eq!(nw, res.stft_times_s.len());
        assert!(nw >= 5);

        let peak_freq_at_col = |col: usize| -> f64 {
            let (best_f, _) = (1..nf)
                .map(|f| (f, hm.values[f * nw + col]))
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .unwrap();
            res.frequencies_hz[best_f]
        };
        let f0 = peak_freq_at_col(0);
        let f_last = peak_freq_at_col(nw - 1);
        assert!(
            (f0 - f_early).abs() < 8.0e9 && (f_last - f_late).abs() < 8.0e9,
            "expected STFT shift from {f_early:.2e} to {f_late:.2e}, got {f0:.2e} -> {f_last:.2e}"
        );
    }

    #[test]
    fn core_tracking_measures_skyrmion_charge_and_orbit() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("skyrmion.zarr");
        let nt = 24usize;
        let nx = 24usize;
        let ny = 24usize;
        let dt_s = 10.0e-12;
        let dx = 2.0e-9;
        let r_sk = 6.0e-9;
        let f_gyro = 1.0 / (nt as f64 * dt_s);
        let orbit_r = 4.0e-9;
        let cx0 = 12.0 * dx;
        let cy0 = 12.0 * dx;

        write_zarr_v2_store(
            &store,
            [nt, nx, ny, 1, 3],
            [8, nx, ny, 1, 3],
            dt_s,
            [dx, dx, 2.0e-9],
            false,
            |t, x, y, _z| {
                let theta_t = 2.0 * PI * f_gyro * (t as f64 * dt_s);
                let xc = cx0 + orbit_r * theta_t.cos();
                let yc = cy0 + orbit_r * theta_t.sin();
                let rx = (x as f64) * dx - xc;
                let ry = (y as f64) * dx - yc;
                let r = (rx * rx + ry * ry).sqrt();
                let phi = ry.atan2(rx);
                let polar = 2.0 * (r_sk / r.max(1.0e-15)).atan();
                [
                    (polar.sin() * phi.cos()) as f32,
                    (polar.sin() * phi.sin()) as f32,
                    polar.cos() as f32,
                ]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::CoreTracking);
        spec.zero_pad_factor = 1;
        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        let core = res.core_trajectory.as_ref().unwrap();
        assert_eq!(core.t_s.len(), nt);
        // Belavin-Polyakov skyrmion inside finite box carries |Q| close to 1.
        let mean_abs_q = core.topological_charge.iter().map(|q| q.abs()).sum::<f64>() / nt as f64;
        assert!(
            mean_abs_q > 0.75 && mean_abs_q <= 1.05,
            "expected skyrmion |Q| near 1.0, got {mean_abs_q:.3}"
        );
        // Check tracked core follows the analytical orbit within 1 cell (dx).
        for step in 0..nt {
            let theta_t = 2.0 * PI * f_gyro * (step as f64 * dt_s);
            let exp_x = cx0 + orbit_r * theta_t.cos();
            let exp_y = cy0 + orbit_r * theta_t.sin();
            assert!(
                (core.x_m[step] - exp_x).abs() < 1.5 * dx
                    && (core.y_m[step] - exp_y).abs() < 1.5 * dx,
                "step {step}: expected ({exp_x:.2e}, {exp_y:.2e}), got ({:.2e}, {:.2e})",
                core.x_m[step],
                core.y_m[step]
            );
        }
    }

    #[test]
    fn zarr_v3_and_zarr_zip_are_supported_cleanly() {
        let tmp = TempDir::new().unwrap();
        // 1) Zarr v3 directory
        let v3_dir = tmp.path().join("v3_run.zarr");
        fs::create_dir_all(v3_dir.join("m_t/c/0/0/0/0")).unwrap();
        fs::write(
            v3_dir.join("zarr.json"),
            serde_json::to_vec(&json!({
                "zarr_format": 3,
                "node_type": "group",
                "attributes": {"dt_s": 1.0e-12, "cell_size_m": [5.0e-9, 5.0e-9, 5.0e-9]}
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            v3_dir.join("m_t/zarr.json"),
            serde_json::to_vec(&json!({
                "zarr_format": 3,
                "node_type": "array",
                "shape": [8, 2, 2, 1, 3],
                "data_type": "float64",
                "chunk_grid": {"name": "regular", "configuration": {"chunk_shape": [8, 2, 2, 1, 3]}},
                "chunk_key_encoding": {"name": "default", "configuration": {"separator": "/"}},
                "codecs": [{"name": "bytes", "configuration": {"endian": "little"}}],
                "fill_value": 0.0
            }))
            .unwrap(),
        )
        .unwrap();
        let mut raw = Vec::with_capacity(8 * 2 * 2 * 1 * 3 * 8);
        for t in 0..8 {
            let val = (t as f64) * 0.1;
            for _ in 0..4 {
                for v in [1.0f64, 0.0, val] {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        fs::write(v3_dir.join("m_t/c/0/0/0/0/0"), &raw).unwrap();

        let v3_info = inspect_trajectory_on_disk(&v3_dir, None).unwrap();
        assert_eq!(v3_info.format, TrajectoryFormat::ZarrV3);
        assert_eq!(v3_info.arrays[0].shape, vec![8, 2, 2, 1, 3]);

        // 2) .zarr.zip archive
        let zip_path = tmp.path().join("packed.zarr.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            writer.start_file(".zgroup", opts).unwrap();
            writer.write_all(br#"{"zarr_format":2}"#).unwrap();
            writer.start_file(".zattrs", opts).unwrap();
            writer
                .write_all(br#"{"dt_s":2e-12,"cell_size_m":[5e-9,5e-9,5e-9]}"#)
                .unwrap();
            writer.start_file("m_t/.zarray", opts).unwrap();
            writer
                .write_all(
                    serde_json::to_vec(&json!({
                        "zarr_format": 2,
                        "shape": [8, 2, 2, 1, 3],
                        "chunks": [8, 2, 2, 1, 3],
                        "dtype": "<f8",
                        "compressor": null,
                        "fill_value": 0.0,
                        "order": "C",
                        "filters": null,
                        "dimension_separator": "."
                    }))
                    .unwrap()
                    .as_slice(),
                )
                .unwrap();
            writer.start_file("m_t/0.0.0.0.0", opts).unwrap();
            writer.write_all(&raw).unwrap();
            writer.finish().unwrap();
        }

        let zip_info = inspect_trajectory_on_disk(&zip_path, None).unwrap();
        assert_eq!(zip_info.format, TrajectoryFormat::ZarrZip);
        assert_eq!(zip_info.arrays[0].shape, vec![8, 2, 2, 1, 3]);
        assert!((zip_info.nyquist_hz - 250.0e9).abs() < 1.0);
    }

    #[test]
    #[cfg(not(feature = "stage-autosave-hdf5"))]
    fn hdf5_without_feature_returns_clean_501_error() {
        let tmp = TempDir::new().unwrap();
        let h5_path = tmp.path().join("traj.h5");
        fs::write(&h5_path, b"placeholder").unwrap();
        let err = inspect_trajectory_on_disk(&h5_path, None).unwrap_err();
        assert_eq!(err.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(err.code.as_deref(), Some("hdf5_feature_disabled"));
    }

    #[tokio::test]
    async fn router_v2_trajectory_postprocessing_endpoints_work_end_to_end() {
        use axum::body::{to_bytes, Body};
        use axum::http::Request;
        use tower::ServiceExt;

        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("output/http_test.zarr");
        let dt_s = 2.0e-12;
        write_zarr_v2_store(
            &store,
            [32, 4, 4, 1, 3],
            [16, 4, 4, 1, 3],
            dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _x, _y, _z| {
                let mz = (2.0 * PI * 31.25e9 * (t as f64 * dt_s)).sin() as f32;
                [1.0, 0.0, mz]
            },
        );

        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state).unwrap().current_workspace_root = tmp.path().to_path_buf();
        let app = crate::router_v2::build_v2_router().with_state(state);

        // 1) GET .../trajectories/list
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v2/sessions/current/analysis/postprocessing/trajectories/list")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body = to_bytes(list_resp.into_body(), 1024 * 1024).await.unwrap();
        let list: TrajectoryListResponse = serde_json::from_slice(&list_body).unwrap();
        assert!(
            list.trajectories.iter().any(|item| item.name == "http_test.zarr"),
            "expected http_test.zarr in {:?}",
            list.trajectories
        );

        // 2) POST .../trajectories/inspect
        let inspect_req = serde_json::to_vec(&json!({
            "path": store.to_string_lossy(),
            "array_name": "m_t"
        }))
        .unwrap();
        let inspect_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions/current/analysis/postprocessing/trajectories/inspect")
                    .header("content-type", "application/json")
                    .body(Body::from(inspect_req))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(inspect_resp.status(), StatusCode::OK);
        let inspect_body = to_bytes(inspect_resp.into_body(), 1024 * 1024).await.unwrap();
        let inspected: TrajectoryInspectResponse = serde_json::from_slice(&inspect_body).unwrap();
        assert_eq!(inspected.format, TrajectoryFormat::ZarrV2);
        assert_eq!(inspected.arrays[0].shape, vec![32, 4, 4, 1, 3]);

        // 3) POST .../trajectories/run
        let run_req = serde_json::to_vec(&json!({
            "path": store.to_string_lossy(),
            "array_name": "m_t",
            "baseline": "mean",
            "roi_crop_absorber": false,
            "window": "hann",
            "zero_pad_factor": 2,
            "component": "mz",
            "operation": "temporal_fft",
            "persist_to_results": false
        }))
        .unwrap();
        let run_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions/current/analysis/postprocessing/trajectories/run")
                    .header("content-type", "application/json")
                    .body(Body::from(run_req))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(run_resp.status(), StatusCode::OK);
        let run_body = to_bytes(run_resp.into_body(), 1024 * 1024).await.unwrap();
        let result: TrajectoryPostprocessResult = serde_json::from_slice(&run_body).unwrap();
        assert_eq!(result.operation, TrajectoryOperation::TemporalFft);
        assert!(!result.peaks.is_empty());
        assert!(result.mode_slice_2d.is_some());
    }

    #[test]
    fn trajectory_run_roi_box_changes_cache_key_and_crops_spatial_window() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("roi_crop_test.zarr");
        let dt_s = 1.0e-12;
        let f_hz = 25.0e9;
        write_zarr_v2_store(
            &store,
            [32, 8, 8, 1, 3],
            [16, 8, 8, 1, 3],
            dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |it, ix, iy, _iz| {
                let t = it as f64 * dt_s;
                let spatial = if (2..6).contains(&ix) && (2..6).contains(&iy) {
                    1.0
                } else {
                    0.1
                };
                let mz = (spatial * (2.0 * PI * f_hz * t).sin()) as f32;
                [1.0, 0.0, mz]
            },
        );

        let full_spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        let mut roi_spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        roi_spec.roi_box = Some([2, 6, 2, 6]);

        let full_res = run_trajectory_pipeline_on_disk(&store, &full_spec, None).unwrap();
        let roi_res = run_trajectory_pipeline_on_disk(&store, &roi_spec, None).unwrap();

        assert_ne!(
            full_res.cache_key, roi_res.cache_key,
            "distinct roi_box must produce a distinct SHA-256 cache_key"
        );
        let full_slice = full_res.mode_slice_2d.expect("full mode slice");
        let roi_slice = roi_res.mode_slice_2d.expect("cropped mode slice");
        assert_eq!((full_slice.nx, full_slice.ny), (8, 8));
        assert_eq!((roi_slice.nx, roi_slice.ny), (4, 4));
        assert_eq!(roi_slice.amplitude.len(), 16);
        assert!(roi_res.python_script.contains("ROI_BOX = (2, 6, 2, 6)"));

        // Verify cache hit on second run with identical roi_box.
        let roi_cached = run_trajectory_pipeline_on_disk(&store, &roi_spec, None).unwrap();
        assert!(roi_cached.cached);
        assert_eq!(roi_cached.cache_key, roi_res.cache_key);

        // Verify invalid roi_box is rejected.
        let mut bad_spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        bad_spec.roi_box = Some([6, 2, 2, 6]);
        let err = run_trajectory_pipeline_on_disk(&store, &bad_spec, None)
            .expect_err("inverted roi_box must fail");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn read_trajectory_frame_reorders_to_zyx_and_respects_bounds() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("frame_slice.zarr");
        let nt = 6usize;
        let nx = 4usize;
        let ny = 3usize;
        let nz = 2usize;
        let dt_s = 5.0e-12;
        write_zarr_v2_store(
            &store,
            [nt, nx, ny, nz, 3],
            [2, nx, ny, nz, 3],
            dt_s,
            [4.0e-9, 5.0e-9, 6.0e-9],
            false,
            |t, x, y, z| {
                [
                    (t as f32) * 0.1 + (x as f32) * 0.01,
                    (y as f32) * 0.1,
                    (z as f32) * 0.25 - 0.5,
                ]
            },
        );

        let frame = read_trajectory_frame_on_disk(&store, None, 3, None).unwrap();
        assert_eq!(frame.frame_index, 3);
        assert_eq!(frame.total_frames, nt);
        assert!((frame.time_s - 15.0e-12).abs() < 1.0e-18);
        assert_eq!(frame.grid_shape, [nx, ny, nz]);
        assert_eq!(frame.source_grid_shape, [nx, ny, nz]);
        assert_eq!(frame.vectors.len(), nx * ny * nz * 3);

        // Verify canonical z-major indexing ((iz * ny + iy) * nx + ix) * 3.
        let (ix, iy, iz) = (2usize, 1usize, 1usize);
        let base = ((iz * ny + iy) * nx + ix) * 3;
        assert!((frame.vectors[base] - 0.32).abs() < 1.0e-5);
        assert!((frame.vectors[base + 1] - 0.1).abs() < 1.0e-5);
        assert!((frame.vectors[base + 2] - (-0.25)).abs() < 1.0e-5);

        let err = read_trajectory_frame_on_disk(&store, None, nt, None)
            .expect_err("out-of-bounds frame_index must fail");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn time_axis_prefers_measured_dt_over_stale_attr_and_rejects_nonuniform_fft() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("stale_dt.zarr");
        let nt = 64usize;
        let true_dt_s = 1.0e-12;
        let stale_attr_dt_s = 2.0e-12;
        let f_hz = 125.0e9; // exact bin 8 at true_dt_s = 1 ps
        write_zarr_v2_store(
            &store,
            [nt, 2, 2, 1, 3],
            [nt, 2, 2, 1, 3],
            stale_attr_dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _x, _y, _z| [1.0, 0.0, (2.0 * PI * f_hz * (t as f64 * true_dt_s)).cos() as f32],
        );
        // Write explicit uniform 1 ps time_s array conflicting with stale 2 ps attr
        fs::create_dir_all(store.join("time_s")).unwrap();
        fs::write(
            store.join("time_s/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [nt],
                "chunks": [nt],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        let mut t_bytes = Vec::with_capacity(nt * 8);
        for i in 0..nt {
            t_bytes.extend_from_slice(&(i as f64 * true_dt_s).to_le_bytes());
        }
        fs::write(store.join("time_s/0"), &t_bytes).unwrap();

        let inspected = inspect_trajectory_on_disk(&store, None).unwrap();
        assert!((inspected.dt_s - true_dt_s).abs() < 1.0e-18);
        assert!(inspected.uniform_sampling);

        let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec.window = TrajectoryWindow::Rect;
        spec.zero_pad_factor = 1;
        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        assert!((res.dt_s_effective.unwrap() - true_dt_s).abs() < 1.0e-18);
        assert!((res.peaks[0].frequency_hz - f_hz).abs() < 1.0e7);
        assert_eq!(res.psd_unit.as_deref(), Some("1/Hz"));
        assert_eq!(
            res.spectrum_quantity.as_deref(),
            Some("magnetization_fft_uncalibrated")
        );
        // Exact unit cosine at bin 8 with Rect window: amplitude=1.0, power=0.5, psd=0.5/df
        let amps = res.amplitude_spectrum.as_ref().unwrap();
        let powers = res.power_spectrum.as_ref().unwrap();
        assert!((amps[8] - 1.0).abs() < 1.0e-5, "amp[8]={}", amps[8]);
        assert!((powers[8] - 0.5).abs() < 1.0e-5, "power[8]={}", powers[8]);

        // Now write non-uniform time_s and verify spectral FFT returns 400 Bad Request
        let store_nu = tmp.path().join("nonuniform.zarr");
        write_zarr_v2_store(
            &store_nu,
            [16, 2, 2, 1, 3],
            [16, 2, 2, 1, 3],
            true_dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _x, _y, _z| [1.0, 0.0, (t as f32) * 0.05],
        );
        fs::create_dir_all(store_nu.join("time_s")).unwrap();
        fs::write(
            store_nu.join("time_s/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [16],
                "chunks": [16],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        let mut nu_bytes = Vec::with_capacity(16 * 8);
        for i in 0..16 {
            let t = (i as f64) * true_dt_s + if i >= 8 { 5.0e-12 } else { 0.0 };
            nu_bytes.extend_from_slice(&t.to_le_bytes());
        }
        fs::write(store_nu.join("time_s/0"), &nu_bytes).unwrap();
        let nu_spec = base_spec(&store_nu, TrajectoryOperation::TemporalFft);
        let err = run_trajectory_pipeline_on_disk(&store_nu, &nu_spec, None)
            .expect_err("non-uniform time_s must be rejected for FFT");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn transverse_tangent_basis_is_rotationally_invariant_across_x_y_z_equilibria() {
        let tmp = TempDir::new().unwrap();
        let nt = 130usize;
        let dt_s = 2.0e-12;
        let f0 = 25.0e9;

        let run_for_orientation = |name: &str, gen: fn(f64) -> [f32; 3]| {
            let store = tmp.path().join(format!("{name}.zarr"));
            write_zarr_v2_store(
                &store,
                [nt, 2, 2, 1, 3],
                [nt, 2, 2, 1, 3],
                dt_s,
                [5.0e-9, 5.0e-9, 5.0e-9],
                false,
                |t, _x, _y, _z| gen(2.0 * PI * f0 * (t as f64 * dt_s)),
            );
            let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
            spec.component = TrajectoryComponent::Transverse;
            spec.window = TrajectoryWindow::Hann;
            spec.zero_pad_factor = 2; // exact NFFT = 260
            run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap()
        };

        let res_x = run_for_orientation("eq_x", |ph| [1.0, 0.1 * ph.cos() as f32, 0.1 * ph.sin() as f32]);
        let res_y = run_for_orientation("eq_y", |ph| [0.1 * ph.sin() as f32, 1.0, 0.1 * ph.cos() as f32]);
        let res_z = run_for_orientation("eq_z", |ph| [0.1 * ph.cos() as f32, 0.1 * ph.sin() as f32, 1.0]);

        assert_eq!(res_x.n_fft, Some(260));
        assert_eq!(res_x.frequencies_hz.len(), 131);
        for k in 0..res_x.psd.len() {
            let px = res_x.psd[k];
            let py = res_y.psd[k];
            let pz = res_z.psd[k];
            let scale = px.abs().max(1.0e-20);
            assert!(
                (px - py).abs() / scale < 1.0e-5 && (px - pz).abs() / scale < 1.0e-5,
                "bin {k}: transverse PSD mismatch across m0=x,y,z: {px} vs {py} vs {pz}"
            );
        }
    }

    fn write_flat_soa_m(path: &Path) {
        fs::create_dir_all(path).unwrap();
        let metadata = json!({
            "zarr_format": 2, "shape": [2, 24], "chunks": [2, 24],
            "dtype": "<f8", "compressor": null, "fill_value": null, "filters": null,
            "order": "C", "dimension_separator": "."
        });
        let attrs = json!({
            "quantity": "m", "dimension_order": ["sample", "value"],
            "component_count": 3, "component_order": "xyz",
            "storage_layout": "soa_component_major", "time_s": [0.0, 2.0e-11]
        });
        fs::write(path.join(".zarray"), serde_json::to_vec(&metadata).unwrap()).unwrap();
        fs::write(path.join(".zattrs"), serde_json::to_vec(&attrs).unwrap()).unwrap();

        // Each frame stores eight x values, then eight y values, then eight z values.
        let components = [
            [1., 1., 1., 1., 0., 0., 0., 0.],
            [0., 0., 0., 0., 1., 1., 0., 0.],
            [0., 0., 0., 0., 0., 0., -1., -1.],
            [-1., -1., 0., 0., 0., 0., 0., 0.],
            [0., 0., 1., 1., 1., 1., 0., 0.],
            [0., 0., 0., 0., 0., 0., 1., 1.],
        ];
        let bytes: Vec<u8> = components
            .into_iter()
            .flatten()
            .flat_map(f64::to_le_bytes)
            .collect();
        fs::write(path.join("0.0"), bytes).unwrap();
    }

    #[test]
    fn flat_soa_fdm_results_read_grid_from_owning_attempt() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("results.zarr");
        let run = format!("run-live-{}", "1".repeat(64));
        let run_dir = store.join(&run);
        fs::create_dir_all(&run_dir).unwrap();
        for group in [&store, &run_dir] {
            fs::write(group.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        }

        // A prior stage has the same run ID and cell count but no trajectory.
        let cell_size = [4.0e-9, 5.0e-9, 6.0e-9];
        let write_attempt = |key: &str, grid: [usize; 3], spacing: [f64; 3], has_field: bool| {
            let attempt = run_dir.join(format!("script-execution-{}-attempt-1", key.repeat(64)));
            fs::create_dir_all(attempt.join("solver")).unwrap();
            fs::write(attempt.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
            let mut outputs = vec![json!({"kind": "field", "path": "solver/m_final.json"})];
            if has_field {
                outputs.push(json!({"kind": "zarr_store", "path": "excite.zarr"}));
            }
            let manifest = json!({
                "schema": "fullmag.run_manifest.v1", "run_id": format!("{run}-1"),
                "resolved": {"backend": "fdm"}, "outputs": outputs
            });
            let field = json!({
                "layout": {"backend": "fdm", "grid_cells": grid, "cell_size": spacing}
            });
            fs::write(attempt.join("fullmag-run.json"), serde_json::to_vec(&manifest).unwrap())
                .unwrap();
            fs::write(attempt.join("solver/m_final.json"), serde_json::to_vec(&field).unwrap())
                .unwrap();
            attempt
        };
        write_attempt("1", [4, 2, 1], [1.0e-9; 3], false);
        let owner = write_attempt("d", [2, 2, 2], cell_size, true);
        let excite = owner.join("excite.zarr");
        let stages = excite.join("stages");
        let stage = stages.join("stage_0000_excite");
        let fields = stage.join("fields");
        write_flat_soa_m(&fields.join("m"));
        for group in [&excite, &stages, &stage, &fields] {
            fs::write(group.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        }
        fs::write(
            excite.join(".zattrs"),
            r#"{"schema_version":"fullmag.stage_autosave.v1","provenance":{"execution_engine":"cuda_fdm"}}"#,
        )
        .unwrap();

        let info = inspect_trajectory_on_disk(&store, None).unwrap();
        assert_eq!(info.grid_shape, [2, 2, 2]);
        assert_eq!(info.cell_size_m, cell_size);
        assert_eq!(info.mean_m_preview, [vec![0.5, -0.25], vec![0.25, 0.5], vec![-0.25, 0.25]]);
        let frame =
            read_trajectory_frame_on_disk(&store, Some(&info.selected_array), 1, None).unwrap();
        assert_eq!(frame.source_grid_shape, [2, 2, 2]);
        assert_eq!(frame.grid_shape, [2, 2, 2]);
        assert_eq!(frame.cell_size_m, cell_size);
        assert_eq!(frame.mean_m, [-0.25, 0.5, 0.25]);
        assert_eq!(&frame.vectors[0..3], &[-1., 0., 0.]);
        assert_eq!(&frame.vectors[12..15], &[0., 1., 0.]);
        assert_eq!(&frame.vectors[21..24], &[0., 0., 1.]);

        // A stale field with a mismatched width must not reshape this trajectory.
        write_attempt("d", [3, 2, 2], cell_size, true);
        let stale = inspect_trajectory_on_disk(&store, None).unwrap();
        assert_eq!(stale.grid_shape, [8, 1, 1]);
        assert_eq!(stale.mean_m_preview, info.mean_m_preview);
    }

    #[test]
    fn flat_soa_without_grid_hint_preserves_component_means() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("m.zarr");
        write_flat_soa_m(&store);

        let info = inspect_trajectory_on_disk(&store, None).unwrap();
        assert_eq!(info.mean_m_preview, [vec![0.5, -0.25], vec![0.25, 0.5], vec![-0.25, 0.25]]);
        let frame = read_trajectory_frame_on_disk(&store, None, 0, None).unwrap();
        assert_eq!(frame.mean_m, [0.5, 0.25, -0.25]);
        assert_eq!(&frame.vectors[21..24], &[0., 0., -1.]);
    }

    #[test]
    fn fullmag_3d_soa_zarr_with_samples_csv_inspects_and_runs_fft() {
        let tmp = TempDir::new().unwrap();
        let stage_dir = tmp.path().join("stage_0");
        let fields_dir = stage_dir.join("fields");
        let zarr_dir = fields_dir.join("m.zarr");
        fs::create_dir_all(&zarr_dir).unwrap();

        let nt = 64usize;
        let nx = 8usize;
        let ny = 4usize;
        let nz = 2usize;
        let n_cells = nx * ny * nz;
        let dt_s = 2.0e-12;
        let f_hz = 62.5e9; // exact bin 8 (df = 1 / (64 * 2e-12) = 7.8125 GHz)

        // Write sibling samples.csv (Fullmag FieldSeries format)
        let mut csv = String::from("sample,time_s\n");
        for t in 0..nt {
            csv.push_str(&format!("{t},{:.15e}\n", t as f64 * dt_s));
        }
        fs::write(stage_dir.join("samples.csv"), csv).unwrap();

        // Write 3D SoA [sample, component, cell] Zarr v2 array at root of m.zarr
        fs::write(
            zarr_dir.join(".zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [nt, 3, n_cells],
                "chunks": [nt, 3, n_cells],
                "dtype": "<f4",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            zarr_dir.join(".zattrs"),
            serde_json::to_vec(&json!({
                "storage_layout": "soa_component_major",
                "axes": ["sample", "component", "cell"],
                "layout": {
                    "grid_cells": [nx, ny, nz],
                    "cell_size": [4.0e-9, 5.0e-9, 6.0e-9]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut buf = Vec::with_capacity(nt * 3 * n_cells * 4);
        for t in 0..nt {
            let phase = 2.0 * PI * f_hz * (t as f64 * dt_s);
            let mz_val = (0.25 * phase.cos()) as f32;
            // SoA: component 0 (mx), component 1 (my), component 2 (mz)
            for _cell in 0..n_cells {
                buf.extend_from_slice(&1.0f32.to_le_bytes());
            }
            for _cell in 0..n_cells {
                buf.extend_from_slice(&0.0f32.to_le_bytes());
            }
            for _cell in 0..n_cells {
                buf.extend_from_slice(&mz_val.to_le_bytes());
            }
        }
        fs::write(zarr_dir.join("0.0.0"), &buf).unwrap();

        let inspected = inspect_trajectory_on_disk(&zarr_dir, None).unwrap();
        assert_eq!(inspected.grid_shape, [nx, ny, nz]);
        assert_eq!(inspected.total_frames, nt);
        assert_eq!(inspected.axis_order.as_str(), "soa_t_c_cell");
        assert!((inspected.dt_s - dt_s).abs() < 1.0e-18);
        assert!((inspected.cell_size_m[0] - 4.0e-9).abs() < 1.0e-15);

        let mut spec = base_spec(&zarr_dir, TrajectoryOperation::TemporalFft);
        spec.array_name = None;
        spec.window = TrajectoryWindow::Rect;
        spec.zero_pad_factor = 1;
        spec.extract_mode_3d = true;
        let res = run_trajectory_pipeline_on_disk(&zarr_dir, &spec, None).unwrap();
        assert!(!res.peaks.is_empty());
        assert!((res.peaks[0].frequency_hz - f_hz).abs() < 1.0e7);
        assert_eq!(res.effective_grid_shape, Some([nx, ny, nz]));
        let vols = res.mode_volumes_3d.as_ref().expect("mode_volumes_3d");
        assert_eq!(vols.len(), 1);
        assert_eq!((vols[0].nx, vols[0].ny, vols[0].nz), (nx, ny, nz));
        assert_eq!(vols[0].re.len(), n_cells * vols[0].components.len());
    }

    #[test]
    fn mumax3_tzyxc_blosc_lz4_decodes_and_runs_fft() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("mumax_mmpp.zarr");
        fs::create_dir_all(store.join("m")).unwrap();
        fs::write(store.join(".zgroup"), br#"{"zarr_format":2}"#).unwrap();

        let nt = 64usize;
        let nz = 2usize;
        let ny = 4usize;
        let nx = 8usize;
        let dt_s = 2.0e-12;
        let f_hz = 46.875e9; // exact bin 6

        // MuMax3 / Pyzfn / mmpp convention: [T, Nz, Ny, Nx, 3] with Dx/Dy/Dz/t_sampl
        fs::write(
            store.join(".zattrs"),
            serde_json::to_vec(&json!({
                "Dx": 5.0e-9,
                "Dy": 5.0e-9,
                "Dz": 10.0e-9,
                "t_sampl": dt_s
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            store.join("m/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [nt, nz, ny, nx, 3],
                "chunks": [nt, nz, ny, nx, 3],
                "dtype": "<f4",
                "compressor": {
                    "id": "blosc",
                    "cname": "lz4",
                    "clevel": 5,
                    "shuffle": 1,
                    "blocksize": 0
                },
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            store.join("m/.zattrs"),
            serde_json::to_vec(&json!({
                "t": (0..nt).map(|i| i as f64 * dt_s).collect::<Vec<f64>>()
            }))
            .unwrap(),
        )
        .unwrap();

        // Build raw payload in [T, Nz, Ny, Nx, 3] order
        let mut raw = Vec::with_capacity(nt * nz * ny * nx * 3 * 4);
        for t in 0..nt {
            let mz = (0.3 * (2.0 * PI * f_hz * (t as f64 * dt_s)).sin()) as f32;
            for _z in 0..nz {
                for _y in 0..ny {
                    for _x in 0..nx {
                        raw.extend_from_slice(&1.0f32.to_le_bytes());
                        raw.extend_from_slice(&0.0f32.to_le_bytes());
                        raw.extend_from_slice(&mz.to_le_bytes());
                    }
                }
            }
        }
        // Encode minimal single-block Blosc1 (LZ4 + byte-shuffle) frame
        let typesize = 4usize;
        let nbytes = raw.len();
        let n_elems = nbytes / typesize;
        let mut shuffled = vec![0u8; nbytes];
        for i in 0..n_elems {
            for b in 0..typesize {
                shuffled[b * n_elems + i] = raw[i * typesize + b];
            }
        }
        // Encode a valid LZ4 block (literal sequence token + extended length + payload)
        let mut lz4_block = Vec::with_capacity(shuffled.len() + 64);
        if shuffled.len() < 15 {
            lz4_block.push((shuffled.len() as u8) << 4);
        } else {
            lz4_block.push(0xF0);
            let mut rem = shuffled.len() - 15;
            while rem >= 255 {
                lz4_block.push(255);
                rem -= 255;
            }
            lz4_block.push(rem as u8);
        }
        lz4_block.extend_from_slice(&shuffled);

        let blocksize = nbytes as u32;
        let mut blosc = Vec::with_capacity(16 + 4 + 4 + lz4_block.len());
        let flags: u8 = 0x01 | (1u8 << 5); // byte-shuffle (bit 0) + LZ4 codec id=1 in bits 5..7
        blosc.extend_from_slice(&[2u8, 1u8, flags, typesize as u8]);
        blosc.extend_from_slice(&(nbytes as u32).to_le_bytes());
        blosc.extend_from_slice(&blocksize.to_le_bytes());
        let cbytes_offset = blosc.len();
        blosc.extend_from_slice(&0u32.to_le_bytes()); // placeholder cbytes
        // 1 block offset table entry pointing immediately after offset table (byte 20)
        blosc.extend_from_slice(&20u32.to_le_bytes());
        // Single block prefixed by compressed size (i32)
        blosc.extend_from_slice(&(lz4_block.len() as i32).to_le_bytes());
        blosc.extend_from_slice(&lz4_block);
        let total_cbytes = blosc.len() as u32;
        blosc[cbytes_offset..cbytes_offset + 4].copy_from_slice(&total_cbytes.to_le_bytes());
        fs::write(store.join("m/0.0.0.0.0"), &blosc).unwrap();

        let inspected = inspect_trajectory_on_disk(&store, Some("m")).unwrap();
        assert_eq!(inspected.grid_shape, [nx, ny, nz]);
        assert_eq!(inspected.axis_order.as_str(), "t_z_y_x_c");
        assert!((inspected.dt_s - dt_s).abs() < 1.0e-18);

        let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec.array_name = Some("m".to_string());
        spec.window = TrajectoryWindow::Hann;
        spec.zero_pad_factor = 1;
        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        assert!(!res.peaks.is_empty());
        assert!(
            (res.peaks[0].frequency_hz - f_hz).abs() < 1.5e9,
            "expected ~46.875 GHz, got {}",
            res.peaks[0].frequency_hz
        );
    }

    #[test]
    fn striding_and_block_mean_downsampling_scale_cell_size_and_preserve_frequency() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("downsample_test.zarr");
        let nt = 128usize;
        let nx = 32usize;
        let ny = 32usize;
        let dt_s = 1.0e-12;
        let f_hz = 31.25e9; // exact bin 4 at dt=1ps, N=128; also exact bin 4 at stride_t=2 (dt=2ps, N=64)

        write_zarr_v2_store(
            &store,
            [nt, nx, ny, 1, 3],
            [64, nx, ny, 1, 3],
            dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |it, _ix, _iy, _iz| {
                let mz = (0.2 * (2.0 * PI * f_hz * (it as f64 * dt_s)).cos()) as f32;
                [1.0, 0.0, mz]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec.strides = Some([2, 1, 1, 1]); // [::2, ::1, ::1, ::1]
        spec.downsample_shape = Some([1, 8, 8]); // [tz, ty, tx]: 32x32x1 -> 8x8x1 (4x block-mean)
        spec.window = TrajectoryWindow::Rect;
        spec.zero_pad_factor = 1;
        spec.remove_dc_bin = true;

        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        assert_eq!(res.effective_nt, Some(64));
        assert_eq!(res.effective_grid_shape, Some([8, 8, 1]));
        assert!((res.dt_s_effective.unwrap() - 2.0e-12).abs() < 1.0e-18);
        assert_eq!(res.psd[0], 0.0, "DC bin must be zeroed when remove_dc_bin=true");
        assert!((res.peaks[0].frequency_hz - f_hz).abs() < 1.0e7);
        let slice = res.mode_slice_2d.expect("downsampled mode slice");
        assert_eq!((slice.nx, slice.ny), (8, 8));
        let cell_m = slice.cell_size_m.expect("effective cell_size_m");
        assert!((cell_m[0] - 20.0e-9).abs() < 1.0e-15);
        assert!((cell_m[1] - 20.0e-9).abs() < 1.0e-15);
        assert!(res.compute_telemetry.is_some());
    }

    #[test]
    fn method2_incoherent_power_recovers_antisymmetric_mode_and_3d_volume() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("antisym_mode.zarr");
        let nt = 64usize;
        let nx = 8usize;
        let ny = 4usize;
        let nz = 2usize;
        let dt_s = 2.0e-12;
        let f_hz = 62.5e9; // exact bin 8

        // Antisymmetric spatial profile across x: left half +cos, right half -cos -> spatial mean = 0!
        write_zarr_v2_store(
            &store,
            [nt, nx, ny, nz, 3],
            [nt, nx, ny, nz, 3],
            dt_s,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |it, ix, _iy, _iz| {
                let sign = if ix < nx / 2 { 1.0 } else { -1.0 };
                let mz = (sign * 0.4 * (2.0 * PI * f_hz * (it as f64 * dt_s)).cos()) as f32;
                [1.0, 0.0, mz]
            },
        );

        let mut spec1 = base_spec(&store, TrajectoryOperation::TemporalFft);
        spec1.window = TrajectoryWindow::Rect;
        spec1.zero_pad_factor = 1;
        spec1.fft_method = TrajectoryFftMethod::CoherentMean;
        let res1 = run_trajectory_pipeline_on_disk(&store, &spec1, None).unwrap();

        let mut spec2 = spec1.clone();
        spec2.fft_method = TrajectoryFftMethod::IncoherentPower;
        spec2.extract_mode_3d = true;
        let res2 = run_trajectory_pipeline_on_disk(&store, &spec2, None).unwrap();

        assert!(
            res1.psd[8] < 1.0e-18,
            "Method 1 coherent mean must cancel antisymmetric mode, got {}",
            res1.psd[8]
        );
        assert!(
            res2.psd[8] > 1.0e-14,
            "Method 2 incoherent <|FFT|^2> must detect antisymmetric mode, got {}",
            res2.psd[8]
        );
        assert!((res2.peaks[0].frequency_hz - f_hz).abs() < 1.0e7);
        let vols2 = res2.mode_volumes_3d.as_ref().expect("mode_volumes_3d");
        assert_eq!(vols2.len(), 1);
        assert_eq!((vols2[0].nx, vols2[0].ny, vols2[0].nz), (nx, ny, nz));
    }

    #[test]
    fn dispersion_1d_spatial_window_and_bz_folding_work() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("disp1d_bz.zarr");
        let nt = 64usize;
        let nx = 32usize;
        let ny = 4usize;
        let dt_s = 2.0e-12;
        let dx_m = 5.0e-9;
        let k_target = 2.0 * PI / (8.0 * dx_m); // lambda = 8 cells = 40 nm
        let f_target = 62.5e9;

        write_zarr_v2_store(
            &store,
            [nt, nx, ny, 1, 3],
            [nt, nx, ny, 1, 3],
            dt_s,
            [dx_m, dx_m, dx_m],
            false,
            |it, ix, _iy, _iz| {
                let x = ix as f64 * dx_m;
                let t = it as f64 * dt_s;
                let mz = (0.3 * (k_target * x - 2.0 * PI * f_target * t).cos()) as f32;
                [1.0, 0.0, mz]
            },
        );

        let mut spec = base_spec(&store, TrajectoryOperation::Dispersion1d);
        spec.window = TrajectoryWindow::Hann;
        spec.space_window = TrajectoryWindow::Hann;
        spec.k_zero_pad_factor = 2;
        spec.orth_avg_mode = TrajectoryOrthAvgMode::IncoherentPower;
        spec.fold_period_m = Some(4.0 * dx_m); // magnonic crystal period a = 20 nm
        spec.fold_agg = TrajectoryFoldAgg::Sum;

        let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
        assert_eq!(res.k_axis_rad_per_m.len(), nx * 2);
        assert!(res.heatmap_2d.is_some());
        assert!(
            res.folded_heatmap_2d.is_some(),
            "folded_heatmap_2d must be populated when fold_period_m is set"
        );
        let folded_k = res.folded_k_axis_rad_per_m.as_ref().expect("folded_k_axis");
        assert!(!folded_k.is_empty());
        let k_bz_max = PI / (4.0 * dx_m);
        for &kf in folded_k {
            assert!(kf.abs() <= k_bz_max * 1.01);
        }
    }

    #[tokio::test]
    async fn router_v2_device_info_fem_dispersion_and_als_baseline_endpoints_work() {
        use axum::body::{to_bytes, Body};
        use axum::http::Request;
        use tower::ServiceExt;

        let state = crate::router_v2::tests::test_app_state();
        let app = crate::router_v2::build_v2_router().with_state(state);

        // 1) GET .../postprocessing/device-info
        let dev_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v2/analysis/postprocessing/device-info")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dev_resp.status(), StatusCode::OK);
        let dev_body = to_bytes(dev_resp.into_body(), 1024 * 1024).await.unwrap();
        let dev_info: PostprocessDeviceInfo = serde_json::from_slice(&dev_body).unwrap();
        assert!(dev_info.cpu_threads >= 1);

        // 2) POST .../postprocessing/als-baseline (1D)
        let signal: Vec<f64> = (0..64)
            .map(|i| {
                let x = i as f64 / 64.0;
                let bg = 0.4 + 0.3 * x;
                let peak = if i == 32 { 2.0 } else { 0.0 };
                bg + peak
            })
            .collect();
        let als_req = serde_json::to_vec(&json!({
            "rows": 1,
            "cols": 64,
            "values": signal,
            "lambda": 1.0e4,
            "p_asymmetry": 0.01,
            "n_iterations": 12
        }))
        .unwrap();
        let als_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/analysis/postprocessing/als-baseline")
                    .header("content-type", "application/json")
                    .body(Body::from(als_req))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(als_resp.status(), StatusCode::OK);
        let als_body = to_bytes(als_resp.into_body(), 1024 * 1024).await.unwrap();
        let als_out: AlsBaselineResponse = serde_json::from_slice(&als_body).unwrap();
        assert_eq!(als_out.baseline.len(), 64);
        assert_eq!(als_out.corrected.len(), 64);
        assert!(
            als_out.corrected[32] > 1.5,
            "ALS must preserve positive spectral peak, got {}",
            als_out.corrected[32]
        );

        // 3) POST .../postprocessing/fem-dispersion (n_nodes=16, n_freq=4, n_k=3)
        let n_nodes = 16usize;
        let n_freq = 4usize;
        let dx = 5.0e-9;
        let k_target = 2.0 * PI / (8.0 * dx);
        let mut positions_m = Vec::with_capacity(n_nodes * 3);
        let weights = vec![1.0 / (n_nodes as f64); n_nodes];
        let mut spectra_re = vec![0.0f64; n_nodes * n_freq];
        let mut spectra_im = vec![0.0f64; n_nodes * n_freq];
        for i in 0..n_nodes {
            let x = i as f64 * dx;
            positions_m.extend_from_slice(&[x, 0.0, 0.0]);
            // Plane wave e^{+i k_target x} at frequency bin 2
            let ph = k_target * x;
            spectra_re[i * n_freq + 2] = ph.cos();
            spectra_im[i * n_freq + 2] = ph.sin();
        }
        let k_vectors: Vec<f64> = vec![
            0.0, 0.0, 0.0,
            k_target, 0.0, 0.0,
            -k_target, 0.0, 0.0,
        ];
        let fem_req = serde_json::to_vec(&json!({
            "n_nodes": n_nodes,
            "n_freq": n_freq,
            "n_components": 1,
            "positions_m": positions_m,
            "weights": weights,
            "k_vectors_rad_per_m": k_vectors,
            "spectra_re": spectra_re,
            "spectra_im": spectra_im
        }))
        .unwrap();
        let fem_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/analysis/postprocessing/fem-dispersion")
                    .header("content-type", "application/json")
                    .body(Body::from(fem_req))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fem_resp.status(), StatusCode::OK);
        let fem_body = to_bytes(fem_resp.into_body(), 1024 * 1024).await.unwrap();
        let fem_out: FemDispersionResponse = serde_json::from_slice(&fem_body).unwrap();
        assert_eq!(fem_out.shape, [n_freq, 3]);
        // At f_bin=2, k=+k_target (ik=1) should strongly dominate k=0 (ik=0) and k=-k_target (ik=2)
        let p_pos = fem_out.power_fk[2 * 3 + 1];
        let p_neg = fem_out.power_fk[2 * 3 + 2];
        assert!(
            p_pos > p_neg * 10.0,
            "FEM dispersion must resolve +k ({p_pos}) over -k ({p_neg})"
        );
    }

    #[test]
    fn trajectory_operation_serde_accepts_snake_case_and_legacy_aliases() {
        let op_1d: TrajectoryOperation = serde_json::from_str("\"dispersion_1d\"").unwrap();
        assert_eq!(op_1d, TrajectoryOperation::Dispersion1d);
        assert_eq!(
            serde_json::from_str::<TrajectoryOperation>("\"dispersion1d\"").unwrap(),
            TrajectoryOperation::Dispersion1d
        );
        assert_eq!(serde_json::to_string(&op_1d).unwrap(), "\"dispersion_1d\"");

        let op_3d: TrajectoryOperation = serde_json::from_str("\"dispersion_3d\"").unwrap();
        assert_eq!(op_3d, TrajectoryOperation::Dispersion3d);
        assert_eq!(
            serde_json::from_str::<TrajectoryOperation>("\"dispersion3d\"").unwrap(),
            TrajectoryOperation::Dispersion3d
        );
        assert_eq!(serde_json::to_string(&op_3d).unwrap(), "\"dispersion_3d\"");
    }

    #[cfg(feature = "stage-autosave-hdf5")]
    #[test]
    fn extract_grid_and_cell_reads_fdm_grid_certificate() {
        let cert = json!({
            "schema_version": "fdm_grid_certificate.v1",
            "certificate": {
                "counts": [400, 40, 1],
                "cell_m": [5e-9, 5e-9, 5e-9],
                "active_cells": 16000
            }
        });
        let (grid, cell) = extract_grid_and_cell_from_json(&cert);
        assert_eq!(grid, Some([400, 40, 1]));
        assert_eq!(cell, Some([5e-9, 5e-9, 5e-9]));
    }

    #[test]
    fn stft_rejects_forced_gpu_and_short_window_without_panic() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("short_stft.zarr");
        write_zarr_v2_store(
            &store,
            [3, 2, 2, 1, 3],
            [3, 2, 2, 1, 3],
            1.0e-12,
            [4.0e-9, 4.0e-9, 2.0e-9],
            false,
            |t, _, _, _| [1.0, 0.0, (t as f32) * 0.1],
        );

        // 1. Short window (3 frames < 4) must return BadRequest instead of panicking in clamp(4, n_t_eff).
        let mut short_spec = base_spec(&store, TrajectoryOperation::Stft);
        short_spec.compute_device = TrajectoryComputeDevice::Cpu;
        let short_err = run_trajectory_pipeline_on_disk(&store, &short_spec, None)
            .expect_err("STFT with 3 frames must return explicit error, not panic");
        assert!(
            short_err.message.contains("at least 4 frames"),
            "unexpected error: {}",
            short_err.message
        );

        // 2. Forced GPU on STFT must fail closed (never silently run on CPU).
        let store_ok = tmp.path().join("ok_stft.zarr");
        write_zarr_v2_store(
            &store_ok,
            [16, 2, 2, 1, 3],
            [16, 2, 2, 1, 3],
            1.0e-12,
            [4.0e-9, 4.0e-9, 2.0e-9],
            false,
            |t, _, _, _| [1.0, 0.0, (t as f32 * 0.2).sin()],
        );
        let mut gpu_spec = base_spec(&store_ok, TrajectoryOperation::Stft);
        gpu_spec.compute_device = TrajectoryComputeDevice::Gpu;
        let gpu_err = run_trajectory_pipeline_on_disk(&store_ok, &gpu_spec, None)
            .expect_err("forced GPU on STFT must fail closed");
        assert!(
            gpu_err.message.contains("not supported"),
            "unexpected error: {}",
            gpu_err.message
        );
    }

    #[test]
    fn core_tracking_rejects_forced_gpu_and_skips_fft_on_nonuniform_time_axis() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("nonuniform_core.zarr");
        write_zarr_v2_store(
            &store,
            [8, 4, 4, 1, 3],
            [8, 4, 4, 1, 3],
            1.0e-12,
            [4.0e-9, 4.0e-9, 2.0e-9],
            false,
            |t, x, y, _| {
                let dx = x as f64 - (1.5 + 0.2 * (t as f64).sin());
                let dy = y as f64 - 1.5;
                let r = (dx * dx + dy * dy + 0.25).sqrt();
                [(dx / r) as f32, (dy / r) as f32, (0.5 / r) as f32]
            },
        );
        // Write an explicit non-uniform strictly-increasing `time_s` Zarr v2 array.
        let irregular_times: [f64; 8] = [
            0.0, 1.0e-12, 5.0e-12, 6.0e-12, 14.0e-12, 15.0e-12, 27.0e-12, 28.0e-12,
        ];
        fs::create_dir_all(store.join("time_s")).unwrap();
        fs::write(
            store.join("time_s/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [8],
                "chunks": [8],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        let mut t_bytes = Vec::with_capacity(8 * 8);
        for v in irregular_times {
            t_bytes.extend_from_slice(&v.to_le_bytes());
        }
        fs::write(store.join("time_s/0"), &t_bytes).unwrap();

        // 1. Forced GPU must fail closed.
        let mut gpu_spec = base_spec(&store, TrajectoryOperation::CoreTracking);
        gpu_spec.compute_device = TrajectoryComputeDevice::Gpu;
        assert!(run_trajectory_pipeline_on_disk(&store, &gpu_spec, None).is_err());

        // 2. Non-uniform time axis must still return x(t), y(t), Q(t) but MUST NOT fabricate a uniform orbit FFT.
        let mut cpu_spec = base_spec(&store, TrajectoryOperation::CoreTracking);
        cpu_spec.compute_device = TrajectoryComputeDevice::Cpu;
        let res = run_trajectory_pipeline_on_disk(&store, &cpu_spec, None).unwrap();
        let core = res.core_trajectory.as_ref().expect("core_trajectory present");
        assert_eq!(core.t_s.len(), 8);
        assert!(core.gyrotropic_frequency_hz.is_none());
        assert!(res.frequencies_hz.is_empty());
        assert!(res.psd.is_empty());
        assert_eq!(res.time_sampling_method.as_deref(), Some("non_uniform_no_fft"));
    }

    #[test]
    fn resolve_owning_persistence_artifact_dir_blocks_cross_run_contamination() {
        let tmp = TempDir::new().unwrap();
        let run_a_dir = tmp.path().join("runs").join("run-a").join("analysis");
        let run_b_dir = tmp.path().join("runs").join("run-b").join("analysis");
        fs::create_dir_all(&run_a_dir).unwrap();
        fs::create_dir_all(&run_b_dir).unwrap();
        let traj_a = tmp.path().join("runs").join("run-a").join("m_t.zarr");
        fs::create_dir_all(&traj_a).unwrap();

        // Trajectory from run-a MUST NOT persist into active run-b's artifact_dir!
        assert!(resolve_owning_persistence_artifact_dir(&traj_a, Some(&run_b_dir)).is_none());
        // Trajectory from run-a MAY persist into run-a's own analysis dir!
        assert_eq!(
            resolve_owning_persistence_artifact_dir(&traj_a, Some(&run_a_dir)),
            Some(run_a_dir)
        );
    }

    fn write_domain_u32_array(dir: &Path, shape_zyx: [usize; 3], data: &[u32]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join(".zarray"),
            serde_json::to_vec_pretty(&json!({
                "zarr_format": 2,
                "shape": shape_zyx,
                "chunks": shape_zyx,
                "dtype": "<u4",
                "compressor": null,
                "fill_value": u32::MAX,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(dir.join("0.0.0"), bytes).unwrap();
    }

    fn write_domain_u8_array(dir: &Path, shape_zyx: [usize; 3], data: &[u8]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join(".zarray"),
            serde_json::to_vec_pretty(&json!({
                "zarr_format": 2,
                "shape": shape_zyx,
                "chunks": shape_zyx,
                "dtype": "|u1",
                "compressor": null,
                "fill_value": 0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(dir.join("0.0.0"), data).unwrap();
    }

    fn write_two_layer_fdm_fixture(root: &Path, axis_order: SpatialAxisOrder) {
        let nt = 128usize;
        let nx = 8usize;
        let ny = 4usize;
        let nz = 2usize;
        let dt_s = 2.0e-12; // df = 1 / (128 * 2ps) = 3.90625 GHz
        let f_a = 4.0 / (nt as f64 * dt_s); // 15.625 GHz (bin 4)
        let f_b = 8.0 / (nt as f64 * dt_s); // 31.250 GHz (bin 8)
        let f_air = 16.0 / (nt as f64 * dt_s); // 62.500 GHz (bin 16)
        let cell_size_m = [5.0e-9, 5.0e-9, 5.0e-9];
        let dx = cell_size_m[0];
        let k_a = 2.0 * PI * 2.0 / (nx as f64 * dx);

        let sample_vec = |t: usize, x: usize, _y: usize, z: usize| -> [f64; 3] {
            let ts = t as f64 * dt_s;
            if x == 0 {
                // Air / inactive column with huge spurious 62.5 GHz oscillation
                return [0.0, 0.0, 2.0 * (2.0 * PI * f_air * ts).cos()];
            }
            if z == 0 {
                // Layer A: equilibrium m0 = +x, amplitude 0.2 at f_a (uniform + spatial phase)
                let mz = 0.2 * (2.0 * PI * f_a * ts).cos();
                let my = 0.1 * (k_a * (x as f64 * dx) - 2.0 * PI * f_a * ts).cos();
                [1.0, my, mz]
            } else {
                // Layer B: equilibrium m0 = +y, amplitude 0.5 at f_b
                let mz = 0.5 * (2.0 * PI * f_b * ts).cos();
                [0.0, 1.0, mz]
            }
        };

        fs::create_dir_all(root.join("m_t")).unwrap();
        fs::write(root.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(
            root.join(".zattrs"),
            serde_json::to_vec_pretty(&json!({
                "dt_s": dt_s,
                "cell_size_m": cell_size_m,
                "grid_cells": [nx, ny, nz],
                "origin_m": [0.0, 0.0, 0.0],
                "topology_fingerprint": "fdm-two-layer-fp-v1",
                "provenance": {
                    "execution_engine": "fdm_native_gpu",
                    "execution_resolution": {
                        "authored_request": {"backend": "fdm", "device": "auto"},
                        "resolved_execution": {"backend": "fdm_native_gpu", "device": "gpu", "precision": "f32"}
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let n_cells = nx * ny * nz;
        match axis_order {
            SpatialAxisOrder::LegacyTXYZC => {
                fs::write(
                    root.join("m_t/.zarray"),
                    serde_json::to_vec_pretty(&json!({
                        "zarr_format": 2,
                        "shape": [nt, nx, ny, nz, 3],
                        "chunks": [nt, nx, ny, nz, 3],
                        "dtype": "<f8",
                        "compressor": null,
                        "fill_value": 0.0,
                        "order": "C",
                        "filters": null,
                        "dimension_separator": "."
                    }))
                    .unwrap(),
                )
                .unwrap();
                fs::write(
                    root.join("m_t/.zattrs"),
                    serde_json::to_vec(&json!({"axes": ["t", "x", "y", "z", "c"]})).unwrap(),
                )
                .unwrap();
                let mut raw = Vec::with_capacity(nt * n_cells * 3 * 8);
                for t in 0..nt {
                    for x in 0..nx {
                        for y in 0..ny {
                            for z in 0..nz {
                                for c in sample_vec(t, x, y, z) {
                                    raw.extend_from_slice(&c.to_le_bytes());
                                }
                            }
                        }
                    }
                }
                fs::write(root.join("m_t/0.0.0.0.0"), raw).unwrap();
            }
            SpatialAxisOrder::MmppTZYXC => {
                fs::write(
                    root.join("m_t/.zarray"),
                    serde_json::to_vec_pretty(&json!({
                        "zarr_format": 2,
                        "shape": [nt, nz, ny, nx, 3],
                        "chunks": [nt, nz, ny, nx, 3],
                        "dtype": "<f8",
                        "compressor": null,
                        "fill_value": 0.0,
                        "order": "C",
                        "filters": null,
                        "dimension_separator": "."
                    }))
                    .unwrap(),
                )
                .unwrap();
                fs::write(
                    root.join("m_t/.zattrs"),
                    serde_json::to_vec(&json!({"axes": ["t", "z", "y", "x", "c"]})).unwrap(),
                )
                .unwrap();
                let mut raw = Vec::with_capacity(nt * n_cells * 3 * 8);
                for t in 0..nt {
                    for z in 0..nz {
                        for y in 0..ny {
                            for x in 0..nx {
                                for c in sample_vec(t, x, y, z) {
                                    raw.extend_from_slice(&c.to_le_bytes());
                                }
                            }
                        }
                    }
                }
                fs::write(root.join("m_t/0.0.0.0.0"), raw).unwrap();
            }
            SpatialAxisOrder::FullmagSoaTCCell => {
                fs::write(
                    root.join("m_t/.zarray"),
                    serde_json::to_vec_pretty(&json!({
                        "zarr_format": 2,
                        "shape": [nt, 3, n_cells],
                        "chunks": [nt, 3, n_cells],
                        "dtype": "<f8",
                        "compressor": null,
                        "fill_value": 0.0,
                        "order": "C",
                        "filters": null,
                        "dimension_separator": "."
                    }))
                    .unwrap(),
                )
                .unwrap();
                fs::write(
                    root.join("m_t/.zattrs"),
                    serde_json::to_vec(&json!({
                        "storage_layout": "soa_component_major",
                        "axes": ["sample", "component", "cell"],
                        "grid_cells": [nx, ny, nz]
                    }))
                    .unwrap(),
                )
                .unwrap();
                let mut raw = Vec::with_capacity(nt * n_cells * 3 * 8);
                for t in 0..nt {
                    for comp in 0..3 {
                        for z in 0..nz {
                            for y in 0..ny {
                                for x in 0..nx {
                                    raw.extend_from_slice(&sample_vec(t, x, y, z)[comp].to_le_bytes());
                                }
                            }
                        }
                    }
                }
                fs::write(root.join("m_t/0.0.0"), raw).unwrap();
            }
            SpatialAxisOrder::FlatTCellC => {
                fs::write(
                    root.join("m_t/.zarray"),
                    serde_json::to_vec_pretty(&json!({
                        "zarr_format": 2,
                        "shape": [nt, n_cells, 3],
                        "chunks": [nt, n_cells, 3],
                        "dtype": "<f8",
                        "compressor": null,
                        "fill_value": 0.0,
                        "order": "C",
                        "filters": null,
                        "dimension_separator": "."
                    }))
                    .unwrap(),
                )
                .unwrap();
                fs::write(
                    root.join("m_t/.zattrs"),
                    serde_json::to_vec(&json!({"grid_cells": [nx, ny, nz]})).unwrap(),
                )
                .unwrap();
                let mut raw = Vec::with_capacity(nt * n_cells * 3 * 8);
                for t in 0..nt {
                    for z in 0..nz {
                        for y in 0..ny {
                            for x in 0..nx {
                                for c in sample_vec(t, x, y, z) {
                                    raw.extend_from_slice(&c.to_le_bytes());
                                }
                            }
                        }
                    }
                }
                fs::write(root.join("m_t/0.0.0"), raw).unwrap();
            }
        }

        // Write canonical [nz, ny, nx] domain arrays and target_domains.json
        let mut membership = vec![u32::MAX; n_cells];
        let mut active = vec![0u8; n_cells];
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let idx = (z * ny + y) * nx + x;
                    if x >= 1 {
                        membership[idx] = if z == 0 { 1 } else { 2 };
                        active[idx] = 1;
                    }
                }
            }
        }
        write_domain_u32_array(&root.join("domains/region_membership"), [nz, ny, nx], &membership);
        write_domain_u8_array(&root.join("domains/active_mask"), [nz, ny, nx], &active);
        fs::write(
            root.join("target_domains.json"),
            serde_json::to_vec_pretty(&json!({
                "schema_version": "fullmag.zarr_target_domains.v1",
                "discretization": "fdm",
                "topology_fingerprint": "fdm-two-layer-fp-v1",
                "sample_order": "z_major_zyx",
                "coordinate_frame": "world_cartesian_m",
                "empty_cell_encoding": "u32_max",
                "grid_cells": [nx, ny, nz],
                "cell_size_m": cell_size_m,
                "origin_m": [0.0, 0.0, 0.0],
                "bounds_min_m": [5.0e-9, 0.0, 0.0],
                "bounds_max_m": [40.0e-9, 20.0e-9, 10.0e-9],
                "total_sample_count": n_cells,
                "magnetic_sample_count": 56,
                "membership_array_path": "domains/region_membership",
                "active_mask_array_path": "domains/active_mask",
                "objects": [
                    {
                        "object_id": "obj_a",
                        "name": "Free Layer A",
                        "presentation_type": "ferromagnet",
                        "numeric_ids": [1],
                        "active_sample_count": 28,
                        "bounds_min_m": [5.0e-9, 0.0, 0.0],
                        "bounds_max_m": [40.0e-9, 20.0e-9, 5.0e-9]
                    },
                    {
                        "object_id": "obj_b",
                        "name": "Pinned Layer B",
                        "presentation_type": "ferromagnet",
                        "numeric_ids": [2],
                        "active_sample_count": 28,
                        "bounds_min_m": [5.0e-9, 0.0, 5.0e-9],
                        "bounds_max_m": [40.0e-9, 20.0e-9, 10.0e-9]
                    }
                ],
                "regions": [
                    {
                        "region_id": "reg_a",
                        "object_id": "obj_a",
                        "name": "Layer A Core",
                        "numeric_id": 1,
                        "active_sample_count": 28,
                        "bounds_min_m": [5.0e-9, 0.0, 0.0],
                        "bounds_max_m": [40.0e-9, 20.0e-9, 5.0e-9]
                    }
                ],
                "layers": []
            }))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn target_scope_two_layer_fdm_isolates_distinct_frequencies_modes_basis_and_dispersion() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("two_layer_fdm.zarr");
        write_two_layer_fdm_fixture(&store, SpatialAxisOrder::MmppTZYXC);

        let inspected = inspect_trajectory_on_disk(&store, Some("m_t")).unwrap();
        let catalog = inspected.target_catalog.as_ref().expect("target_catalog");
        assert_eq!(catalog.discretization, TargetDiscretizationKind::Fdm);
        assert_eq!(catalog.domain_source, "zarr_target_domains");
        assert_eq!(catalog.magnetic_sample_count, 56);
        assert_eq!(catalog.objects.len(), 2);
        let sim_prov = inspected
            .simulation_provenance
            .as_ref()
            .expect("simulation_provenance");
        assert_eq!(sim_prov.resolved_backend.as_deref(), Some("fdm_native_gpu"));
        assert_eq!(sim_prov.requested_device.as_deref(), Some("auto"));
        assert_eq!(sim_prov.resolved_device.as_deref(), Some("gpu"));

        let scope_a = AnalysisTargetScope {
            kind: AnalysisTargetKind::Ferromagnet,
            object_id: Some("obj_a".to_string()),
            region_id: None,
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        };
        let scope_b = AnalysisTargetScope {
            object_id: Some("obj_b".to_string()),
            ..scope_a.clone()
        };

        for method in [
            TrajectoryFftMethod::CoherentMean,
            TrajectoryFftMethod::IncoherentPower,
        ] {
            let mut spec_a = base_spec(&store, TrajectoryOperation::TemporalFft);
            spec_a.window = TrajectoryWindow::Rect;
            spec_a.zero_pad_factor = 1;
            spec_a.component = TrajectoryComponent::Mz;
            spec_a.fft_method = method;
            spec_a.extract_mode_3d = true;
            spec_a.compute_device = TrajectoryComputeDevice::Cpu;
            spec_a.target_scope = Some(scope_a.clone());

            let res_a = run_trajectory_pipeline_on_disk(&store, &spec_a, None).unwrap();
            assert!(
                res_a.psd[4] > 0.0 && res_a.psd[8] < res_a.psd[4] * 1.0e-12,
                "method {method:?}: Layer A leaked Layer B peak: p4={} p8={}",
                res_a.psd[4],
                res_a.psd[8]
            );
            assert!(
                res_a.psd[16] < res_a.psd[4] * 1.0e-12,
                "method {method:?}: Layer A leaked air column noise: p16={}",
                res_a.psd[16]
            );
            let amp_a = res_a.amplitude_spectrum.as_ref().unwrap()[4];
            assert!(
                (amp_a - 0.2).abs() < 1.0e-6,
                "method {method:?}: expected Layer A exact amplitude 0.2, got {amp_a}"
            );
            let slice_a = res_a.mode_slice_2d.as_ref().expect("mode_slice_2d");
            assert!(
                (slice_a.amplitude[1 * 8 + 3] - 0.2).abs() < 1.0e-6,
                "mode_slice_2d must average only over active z cells (0.2, not 0.1), got {}",
                slice_a.amplitude[1 * 8 + 3]
            );
            assert!(
                slice_a.amplitude[1 * 8].abs() < 1.0e-12,
                "inactive air column must have zero mode_slice_2d amplitude"
            );
            let vol_a = &res_a.mode_volumes_3d.as_ref().unwrap()[0];
            // Layer B cells (iz = 1) must be strictly zeroed
            for iy in 0..4 {
                for ix in 0..8 {
                    let cell = (1 * 4 + iy) * 8 + ix;
                    assert!(
                        vol_a.re[cell].abs() < 1.0e-12 && vol_a.im[cell].abs() < 1.0e-12,
                        "inactive layer B cell ({ix},{iy},1) must be zero in mode_volumes_3d"
                    );
                }
            }
            let rt_a = res_a.resolved_target.as_ref().expect("resolved_target");
            assert_eq!(rt_a.active_sample_count, 28);
            assert!(rt_a.mask_sha256.is_some());
            assert_eq!(
                res_a
                    .simulation_provenance
                    .as_ref()
                    .and_then(|p| p.resolved_device.as_deref()),
                Some("gpu")
            );
            assert_eq!(
                res_a
                    .compute_telemetry
                    .as_ref()
                    .and_then(|t| t.resolved_device.as_deref()),
                Some("cpu")
            );

            let mut spec_b = spec_a.clone();
            spec_b.target_scope = Some(scope_b.clone());
            let res_b = run_trajectory_pipeline_on_disk(&store, &spec_b, None).unwrap();
            assert_ne!(res_a.cache_key, res_b.cache_key);
            assert!(res_b.psd[8] > 0.0 && res_b.psd[4] < res_b.psd[8] * 1.0e-12);
            let amp_b = res_b.amplitude_spectrum.as_ref().unwrap()[8];
            assert!((amp_b - 0.5).abs() < 1.0e-6);
        }

        // Masked transverse basis must recover +x for Layer A and +y for Layer B
        let mut trans_a = base_spec(&store, TrajectoryOperation::TemporalFft);
        trans_a.component = TrajectoryComponent::Transverse;
        trans_a.compute_device = TrajectoryComputeDevice::Cpu;
        trans_a.target_scope = Some(scope_a.clone());
        let m0_a = run_trajectory_pipeline_on_disk(&store, &trans_a, None)
            .unwrap()
            .mode_slice_2d
            .unwrap()
            .m0_dir
            .unwrap();
        assert!(m0_a[0] > 0.95 && m0_a[1].abs() < 0.05, "m0_a={m0_a:?}");

        let mut trans_b = trans_a.clone();
        trans_b.target_scope = Some(scope_b.clone());
        let m0_b = run_trajectory_pipeline_on_disk(&store, &trans_b, None)
            .unwrap()
            .mode_slice_2d
            .unwrap()
            .m0_dir
            .unwrap();
        assert!(m0_b[1] > 0.85 && m0_b[0].abs() < 1.0e-6, "m0_b={m0_b:?}");

        // Dispersion 1D (both Coherent & Incoherent), Dispersion 3D (Incoherent), and STFT must isolate Layer A
        for op in [
            TrajectoryOperation::Dispersion1d,
            TrajectoryOperation::Dispersion3d,
            TrajectoryOperation::Stft,
        ] {
            let mut sp = base_spec(&store, op);
            sp.window = TrajectoryWindow::Rect;
            sp.zero_pad_factor = 1;
            sp.component = TrajectoryComponent::Mz;
            sp.orth_avg_mode = TrajectoryOrthAvgMode::IncoherentPower;
            sp.compute_device = TrajectoryComputeDevice::Cpu;
            sp.target_scope = Some(scope_a.clone());
            if op == TrajectoryOperation::Stft {
                sp.stft_window_samples = Some(64);
                sp.stft_hop_samples = Some(32);
            }
            let r = run_trajectory_pipeline_on_disk(&store, &sp, None).unwrap();
            let bin_a = if op == TrajectoryOperation::Stft { 2 } else { 4 };
            let bin_b = if op == TrajectoryOperation::Stft { 4 } else { 8 };
            assert!(
                r.psd[bin_a] > 0.0 && r.psd[bin_b] < r.psd[bin_a] * 1.0e-10,
                "op {op:?} leaked Layer B into Layer A: pA={} pB={}",
                r.psd[bin_a],
                r.psd[bin_b]
            );
        }
    }

    #[test]
    fn target_scope_fdm_multilayer_isolates_native_layer_and_rejects_whole_dispersion() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("multilayer.zarr");
        let nt = 64usize;
        let dt_s = 2.0e-12;
        let f_a = 4.0 / (nt as f64 * dt_s); // bin 4 = 31.25 GHz
        let f_b = 10.0 / (nt as f64 * dt_s); // bin 10 = 78.125 GHz
        let l0_cells = 8 * 2 * 1;
        let l1_cells = 4 * 4 * 1;
        let total = l0_cells + l1_cells;
        let dx0 = 5.0e-9;
        let k_a = 2.0 * PI * 2.0 / (8.0 * dx0);

        fs::create_dir_all(store.join("m")).unwrap();
        fs::write(store.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(
            store.join(".zattrs"),
            serde_json::to_vec_pretty(&json!({
                "dt_s": dt_s,
                "provenance": {"execution_engine": "fdm_multilayer_cpu"}
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            store.join("m/.zarray"),
            serde_json::to_vec_pretty(&json!({
                "zarr_format": 2,
                "shape": [nt, total * 3],
                "chunks": [nt, total * 3],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            store.join("m/.zattrs"),
            serde_json::to_vec(&json!({"storage_layout": "soa_component_major"})).unwrap(),
        )
        .unwrap();

        let mut raw = Vec::with_capacity(nt * total * 3 * 8);
        for t in 0..nt {
            let ts = t as f64 * dt_s;
            let mut mx = vec![1.0f64; total];
            let mut my = vec![0.0f64; total];
            let mut mz = vec![0.0f64; total];
            for iy in 0..2 {
                for ix in 0..8 {
                    let i = iy * 8 + ix;
                    mz[i] = 0.25 * (k_a * (ix as f64 * dx0) - 2.0 * PI * f_a * ts).cos();
                }
            }
            for i in 0..l1_cells {
                mx[l0_cells + i] = 0.0;
                my[l0_cells + i] = 1.0;
                mz[l0_cells + i] = 0.6 * (2.0 * PI * f_b * ts).cos();
            }
            for comp in [&mx, &my, &mz] {
                for &v in comp {
                    raw.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        fs::write(store.join("m/0.0"), raw).unwrap();

        write_domain_u8_array(&store.join("domains/layers/layer_0/active_mask"), [1, 2, 8], &vec![1u8; l0_cells]);
        write_domain_u8_array(&store.join("domains/layers/layer_1/active_mask"), [1, 4, 4], &vec![1u8; l1_cells]);
        fs::write(
            store.join("target_domains.json"),
            serde_json::to_vec_pretty(&json!({
                "schema_version": "fullmag.zarr_target_domains.v1",
                "discretization": "fdm_multilayer",
                "topology_fingerprint": "ml-fp-v1",
                "sample_order": "z_major_native_layer_concatenated",
                "coordinate_frame": "world_cartesian_m",
                "total_sample_count": total,
                "magnetic_sample_count": total,
                "objects": [
                    {
                        "object_id": "obj_bot",
                        "name": "Bottom Layer",
                        "layer_id": "layer_0",
                        "active_sample_count": l0_cells,
                        "bounds_min_m": [0.0, 0.0, 0.0],
                        "bounds_max_m": [40.0e-9, 10.0e-9, 5.0e-9]
                    },
                    {
                        "object_id": "obj_top",
                        "name": "Top Layer",
                        "layer_id": "layer_1",
                        "active_sample_count": l1_cells,
                        "bounds_min_m": [0.0, 0.0, 10.0e-9],
                        "bounds_max_m": [40.0e-9, 40.0e-9, 15.0e-9]
                    }
                ],
                "regions": [],
                "layers": [
                    {
                        "layer_id": "layer_0",
                        "object_id": "obj_bot",
                        "name": "Bottom Layer",
                        "native_grid": [8, 2, 1],
                        "native_cell_size_m": [5.0e-9, 5.0e-9, 5.0e-9],
                        "native_origin_m": [0.0, 0.0, 0.0],
                        "value_offset": 0,
                        "value_count": l0_cells,
                        "active_sample_count": l0_cells,
                        "active_mask_array_path": "domains/layers/layer_0/active_mask",
                        "region_legend": []
                    },
                    {
                        "layer_id": "layer_1",
                        "object_id": "obj_top",
                        "name": "Top Layer",
                        "native_grid": [4, 4, 1],
                        "native_cell_size_m": [10.0e-9, 10.0e-9, 5.0e-9],
                        "native_origin_m": [0.0, 0.0, 10.0e-9],
                        "value_offset": l0_cells,
                        "value_count": l1_cells,
                        "active_sample_count": l1_cells,
                        "active_mask_array_path": "domains/layers/layer_1/active_mask",
                        "region_legend": []
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let insp = inspect_trajectory_on_disk(&store, Some("m")).unwrap();
        let cat = insp.target_catalog.as_ref().unwrap();
        assert_eq!(cat.discretization, TargetDiscretizationKind::FdmMultilayer);
        assert_eq!(cat.objects[0].native_grid_shape, Some([8, 2, 1]));
        assert_eq!(cat.objects[1].native_grid_shape, Some([4, 4, 1]));

        // Whole-multilayer Dispersion1d must fail closed
        let mut whole_disp = base_spec(&store, TrajectoryOperation::Dispersion1d);
        whole_disp.array_name = Some("m".to_string());
        whole_disp.compute_device = TrajectoryComputeDevice::Cpu;
        let err = run_trajectory_pipeline_on_disk(&store, &whole_disp, None).unwrap_err();
        assert_eq!(err.code.as_deref(), Some("multilayer_requires_layer_scope"));

        // Selecting obj_bot runs Dispersion1d on its native [8,2,1] grid and isolates +k_a, f_a
        let mut bot_disp = whole_disp.clone();
        bot_disp.window = TrajectoryWindow::Rect;
        bot_disp.zero_pad_factor = 1;
        bot_disp.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::Ferromagnet,
            object_id: Some("obj_bot".to_string()),
            region_id: None,
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        });
        let res_bot = run_trajectory_pipeline_on_disk(&store, &bot_disp, None).unwrap();
        assert_eq!(res_bot.effective_grid_shape, Some([8, 2, 1]));
        assert!(res_bot.psd[4] > 0.0 && res_bot.psd[10] < res_bot.psd[4] * 1.0e-12);
        let hm = res_bot.heatmap_2d.as_ref().unwrap();
        let (max_idx, _) = hm
            .values
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap();
        let best_k = res_bot.k_axis_rad_per_m[max_idx % hm.shape[1]];
        assert!((best_k - k_a).abs() < 1.0e6);

        // Selecting obj_top runs TemporalFft and isolates f_b only
        let mut top_fft = base_spec(&store, TrajectoryOperation::TemporalFft);
        top_fft.array_name = Some("m".to_string());
        top_fft.window = TrajectoryWindow::Rect;
        top_fft.zero_pad_factor = 1;
        top_fft.compute_device = TrajectoryComputeDevice::Cpu;
        top_fft.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::Ferromagnet,
            object_id: Some("obj_top".to_string()),
            region_id: None,
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        });
        let res_top = run_trajectory_pipeline_on_disk(&store, &top_fft, None).unwrap();
        assert!(res_top.psd[10] > 0.0 && res_top.psd[4] < res_top.psd[10] * 1.0e-12);
        assert!((res_top.amplitude_spectrum.as_ref().unwrap()[10] - 0.6).abs() < 1.0e-6);
    }

    #[test]
    fn target_scope_roi_intersection_empty_mask_legacy_fallback_and_transposed_axis_orders() {
        let tmp = TempDir::new().unwrap();

        // 1. All 4 transposed axis orders must produce identical spectra, active counts, and modes
        let mut ref_res: Option<TrajectoryPostprocessResult> = None;
        for (name, order) in [
            ("txyzc", SpatialAxisOrder::LegacyTXYZC),
            ("tzyxc", SpatialAxisOrder::MmppTZYXC),
            ("soa", SpatialAxisOrder::FullmagSoaTCCell),
            ("flat", SpatialAxisOrder::FlatTCellC),
        ] {
            let store = tmp.path().join(format!("order_{name}.zarr"));
            write_two_layer_fdm_fixture(&store, order);
            let mut spec = base_spec(&store, TrajectoryOperation::TemporalFft);
            spec.window = TrajectoryWindow::Rect;
            spec.zero_pad_factor = 1;
            spec.component = TrajectoryComponent::Mz;
            spec.compute_device = TrajectoryComputeDevice::Cpu;
            spec.roi_box = Some([1, 5, 0, 3]);
            spec.target_scope = Some(AnalysisTargetScope {
                kind: AnalysisTargetKind::Region,
                object_id: Some("obj_a".to_string()),
                region_id: Some("reg_a".to_string()),
                layer_id: None,
                physical_roi_m: Some(PhysicalRoiBoxM {
                    min_m: [10.0e-9, 0.0, 0.0],
                    max_m: [25.0e-9, 15.0e-9, 5.0e-9],
                    coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                    reference_object_id: None,
                }),
                coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                topology_fingerprint: None,
                weight_rule: TargetWeightRule::Auto,
                custom_indices: None,
            });
            let res = run_trajectory_pipeline_on_disk(&store, &spec, None).unwrap();
            // x in [2,3,4] (3 cells) x y in [0,1,2] (3 cells) x z=0 (1 cell) = 9 active cells
            assert_eq!(res.resolved_target.as_ref().unwrap().active_sample_count, 9);
            assert!((res.amplitude_spectrum.as_ref().unwrap()[4] - 0.2).abs() < 1.0e-6);
            if let Some(prev) = ref_res.as_ref() {
                for (a, b) in prev.psd.iter().zip(res.psd.iter()) {
                    assert!((a - b).abs() <= 1.0e-12 * a.abs().max(1.0));
                }
                assert_eq!(
                    prev.resolved_target.as_ref().unwrap().mask_sha256,
                    res.resolved_target.as_ref().unwrap().mask_sha256
                );
            } else {
                ref_res = Some(res);
            }
        }

        // 2. Empty intersection (region on z=0 intersected with z_range=[1,2] or air-only roi_box=[0,1,0,2]) -> 400 empty_target_mask
        let store = tmp.path().join("order_tzyxc.zarr");
        let mut empty_spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        empty_spec.roi_box = Some([0, 1, 0, 2]); // x=0 is air only!
        empty_spec.compute_device = TrajectoryComputeDevice::Cpu;
        empty_spec.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::Region,
            object_id: Some("obj_a".to_string()),
            region_id: Some("reg_a".to_string()),
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        });
        let err = run_trajectory_pipeline_on_disk(&store, &empty_spec, None).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(err.code.as_deref(), Some("empty_target_mask"));

        // 3. Legacy archive without target_domains.json: allows all_recorded_samples, rejects ferromagnet/entire_magnetic_domain
        let legacy = tmp.path().join("legacy.zarr");
        write_zarr_v2_store(
            &legacy,
            [32, 4, 4, 1, 3],
            [32, 4, 4, 1, 3],
            2.0e-12,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _, _, _| [1.0, 0.0, (0.2 * (t as f64 * 0.5).cos()) as f32],
        );
        let leg_insp = inspect_trajectory_on_disk(&legacy, Some("m_t")).unwrap();
        let leg_cat = leg_insp.target_catalog.as_ref().unwrap();
        assert_eq!(leg_cat.domain_source, "legacy_samples_only");
        assert_eq!(leg_cat.default_target_kind, AnalysisTargetKind::AllRecordedSamples);

        let mut leg_bad = base_spec(&legacy, TrajectoryOperation::TemporalFft);
        leg_bad.compute_device = TrajectoryComputeDevice::Cpu;
        leg_bad.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::EntireMagneticDomain,
            object_id: None,
            region_id: None,
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        });
        let leg_err = run_trajectory_pipeline_on_disk(&legacy, &leg_bad, None).unwrap_err();
        assert_eq!(leg_err.status, StatusCode::CONFLICT);
        assert_eq!(leg_err.code.as_deref(), Some("target_domain_map_missing"));

        let mut leg_ok = leg_bad.clone();
        leg_ok.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::AllRecordedSamples,
            ..leg_bad.target_scope.unwrap()
        });
        let ok_res = run_trajectory_pipeline_on_disk(&legacy, &leg_ok, None).unwrap();
        assert_eq!(
            ok_res.resolved_target.as_ref().unwrap().weighting_rule,
            TargetWeightRule::UniformAllRecordedSamples
        );
    }

    #[test]
    fn fem_physical_roi_clipped_weights_conservation_additivity_and_linear_mean_across_all_cell_types() {
        let make_mesh = |nodes: Vec<[f64; 3]>, cells: fullmag_ir::FemConnectivityIR| {
            fullmag_runner::FemMeshPayload {
                quadratic_geometry: None,
                mesh_name: "unit".into(),
                mesh_id: "unit:test".into(),
                nodes,
                cells,
                facets: fullmag_ir::FemFacetConnectivityIR::empty(),
                element_markers: vec![1],
                boundary_markers: vec![],
                periodic_boundary_pairs: vec![],
                periodic_node_pairs: vec![],
                object_segments: vec![],
                mesh_parts: vec![],
                domain_mesh_mode: None,
                domain_frame: None,
                generation_id: None,
                per_domain_quality: Default::default(),
                build_report: None,
            }
        };

        // 1) Tet4: exact volume 7/48, exact linear mean 55/14, and exact subdivision additivity
        let tet_mesh = make_mesh(
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        );
        let tet_w = target_scope::compute_fem_target_weights(
            &tet_mesh,
            &[0],
            Some(([0.0, 0.0, 0.0], [0.5, 1.0, 1.0])),
        )
        .unwrap();
        assert!((tet_w.total_volume_m3 - 7.0 / 48.0).abs() < 1.0e-12);
        assert!(tet_w.raw_volumes_m3.iter().all(|&v| v >= 0.0));
        let f_lin = |p: [f64; 3]| 3.0 + 2.0 * p[0] - 5.0 * p[1] + 7.0 * p[2];
        let recovered_mean: f64 = tet_mesh
            .nodes
            .iter()
            .zip(tet_w.normalized_weights.iter())
            .map(|(&p, &w)| w * f_lin(p))
            .sum();
        assert!(
            (recovered_mean - 55.0 / 14.0).abs() < 1.0e-12,
            "expected exact linear mean 55/14, got {recovered_mean}"
        );
        let tet_r = target_scope::compute_fem_target_weights(
            &tet_mesh,
            &[0],
            Some(([0.5, 0.0, 0.0], [1.0, 1.0, 1.0])),
        )
        .unwrap();
        let tet_full = target_scope::compute_fem_target_weights(&tet_mesh, &[0], None).unwrap();
        for i in 0..4 {
            assert!(
                (tet_w.raw_volumes_m3[i] + tet_r.raw_volumes_m3[i] - tet_full.raw_volumes_m3[i])
                    .abs()
                    < 1.0e-12
            );
        }

        // Grazing-plane zero-volume box must fail closed with empty_target_mask
        let grazing = target_scope::compute_fem_target_weights(
            &tet_mesh,
            &[0],
            Some(([1.0, 0.0, 0.0], [2.0, 1.0, 1.0])),
        )
        .unwrap_err();
        assert_eq!(grazing.code.as_deref(), Some("empty_target_mask"));

        // 2) Prism6: exact clipped volume 0.375 * 0.6 = 0.225 + subdivision additivity
        let prism_mesh = make_mesh(
            vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [0., 1., 0.],
                [0., 0., 1.],
                [1., 0., 1.],
                [0., 1., 1.],
            ],
            fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Prism6],
                offsets: vec![0, 6],
                nodes: vec![0, 1, 2, 3, 4, 5],
                global_ordinals: Vec::new(),
                mesh_parts: Vec::new(),
            },
        );
        let p_clip = target_scope::compute_fem_target_weights(
            &prism_mesh,
            &[0],
            Some(([0.0, 0.0, 0.2], [0.5, 1.0, 0.8])),
        )
        .unwrap();
        assert!(
            (p_clip.total_volume_m3 - 0.225).abs() < 1.0e-12,
            "prism vol={}",
            p_clip.total_volume_m3
        );
        let p_l = target_scope::compute_fem_target_weights(
            &prism_mesh,
            &[0],
            Some(([0.0, 0.0, 0.0], [0.4, 1.0, 1.0])),
        )
        .unwrap();
        let p_r = target_scope::compute_fem_target_weights(
            &prism_mesh,
            &[0],
            Some(([0.4, 0.0, 0.0], [1.0, 1.0, 1.0])),
        )
        .unwrap();
        let p_all = target_scope::compute_fem_target_weights(&prism_mesh, &[0], None).unwrap();
        for i in 0..6 {
            assert!(
                (p_l.raw_volumes_m3[i] + p_r.raw_volumes_m3[i] - p_all.raw_volumes_m3[i]).abs()
                    < 1.0e-12
            );
        }

        // 3) Pyramid5: exact total volume 1/3 + subdivision additivity across x=0.4
        let pyr_mesh = make_mesh(
            vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [1., 1., 0.],
                [0., 1., 0.],
                [0.5, 0.5, 1.],
            ],
            fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Pyramid5],
                offsets: vec![0, 5],
                nodes: vec![0, 1, 2, 3, 4],
                global_ordinals: Vec::new(),
                mesh_parts: Vec::new(),
            },
        );
        let pyr_l = target_scope::compute_fem_target_weights(
            &pyr_mesh,
            &[0],
            Some(([0.0, 0.0, 0.0], [0.4, 1.0, 1.0])),
        )
        .unwrap();
        let pyr_r = target_scope::compute_fem_target_weights(
            &pyr_mesh,
            &[0],
            Some(([0.4, 0.0, 0.0], [1.0, 1.0, 1.0])),
        )
        .unwrap();
        let pyr_all = target_scope::compute_fem_target_weights(&pyr_mesh, &[0], None).unwrap();
        assert!((pyr_all.total_volume_m3 - 1.0 / 3.0).abs() < 1.0e-12);
        for i in 0..5 {
            assert!(
                (pyr_l.raw_volumes_m3[i] + pyr_r.raw_volumes_m3[i] - pyr_all.raw_volumes_m3[i])
                    .abs()
                    < 1.0e-12
            );
        }

        // 4) Hex8: exact clipped volume 0.7*0.6*0.7 = 0.294 + subdivision additivity
        let hex_mesh = make_mesh(
            vec![
                [0., 0., 0.],
                [1., 0., 0.],
                [1., 1., 0.],
                [0., 1., 0.],
                [0., 0., 1.],
                [1., 0., 1.],
                [1., 1., 1.],
                [0., 1., 1.],
            ],
            fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Hex8],
                offsets: vec![0, 8],
                nodes: vec![0, 1, 2, 3, 4, 5, 6, 7],
                global_ordinals: Vec::new(),
                mesh_parts: Vec::new(),
            },
        );
        let h_clip = target_scope::compute_fem_target_weights(
            &hex_mesh,
            &[0],
            Some(([0.2, 0.1, 0.3], [0.9, 0.7, 1.0])),
        )
        .unwrap();
        assert!(
            (h_clip.total_volume_m3 - 0.294).abs() < 1.0e-12,
            "hex vol={}",
            h_clip.total_volume_m3
        );
        let h_l = target_scope::compute_fem_target_weights(
            &hex_mesh,
            &[0],
            Some(([0.0, 0.0, 0.0], [0.35, 1.0, 1.0])),
        )
        .unwrap();
        let h_r = target_scope::compute_fem_target_weights(
            &hex_mesh,
            &[0],
            Some(([0.35, 0.0, 0.0], [1.0, 1.0, 1.0])),
        )
        .unwrap();
        let h_all = target_scope::compute_fem_target_weights(&hex_mesh, &[0], None).unwrap();
        for i in 0..8 {
            assert!(
                (h_l.raw_volumes_m3[i] + h_r.raw_volumes_m3[i] - h_all.raw_volumes_m3[i]).abs()
                    < 1.0e-12
            );
        }
    }

    #[test]
    fn fem_carbon3_two_region_shared_boundary_physical_roi_mode_export_and_fail_closed_errors() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("fem_two_region.zarr");
        let stage = store.join("stages/stage_0001_ringdown");
        let array_name = "stages/stage_0001_ringdown/fields/m";
        let nt = 128usize;
        let dt_s = 2.0e-12;
        let f_a = 4.0 / (nt as f64 * dt_s); // 15.625 GHz (bin 4)
        let f_b = 8.0 / (nt as f64 * dt_s); // 31.250 GHz (bin 8)
        let f_air = 16.0 / (nt as f64 * dt_s); // 62.500 GHz (bin 16)

        // Conformal 2-region Tet4 mesh sharing interface x = 10 nm (nodes 4,5,6,7) + air node 12!
        // Cube A: [0,10nm]^3 (nodes 0..8), Cube B: [10nm,20nm]x[0,10nm]^2 (nodes 4..12), Air tet on nodes [0,1,2,12].
        let s = 10.0e-9;
        let nodes = vec![
            [0., 0., 0.], [0., s, 0.], [0., 0., s], [0., s, s],       // 0..4 (x=0, A-only)
            [s, 0., 0.], [s, s, 0.], [s, 0., s], [s, s, s],           // 4..8 (x=10nm, shared A/B)
            [2.*s, 0., 0.], [2.*s, s, 0.], [2.*s, 0., s], [2.*s, s, s], // 8..12 (x=20nm, B-only)
            [-s, 0., 0.],                                             // 12 (air-only)
        ];
        // 5-tet decomposition of Cube A + 5-tet decomposition of Cube B + 1 air tet
        let tets = vec![
            // Cube A (indices 0..5, marker 1)
            [0, 4, 1, 2], [4, 5, 1, 7], [4, 2, 6, 7], [1, 2, 3, 7], [4, 1, 2, 7],
            // Cube B (indices 5..10, marker 2)
            [4, 8, 5, 6], [8, 9, 5, 11], [8, 6, 10, 11], [5, 6, 7, 11], [8, 5, 6, 11],
            // Airbox (index 10, marker 0)
            [0, 2, 1, 12],
        ];
        let payload = fullmag_runner::FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "two_region".into(),
            mesh_id: "two_region:test".into(),
            nodes: nodes.clone(),
            cells: fullmag_ir::FemConnectivityIR::from_tet4(tets),
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            element_markers: vec![1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 0],
            boundary_markers: vec![1],
            periodic_boundary_pairs: vec![],
            periodic_node_pairs: vec![],
            object_segments: vec![],
            mesh_parts: vec![
                fullmag_runner::FemMeshPartPayload {
                    id: "obj_a".into(),
                    label: "Region A".into(),
                    role: "magnetic_object".into(),
                    object_id: Some("obj_a".into()),
                    geometry_id: None,
                    material_id: None,
                    element_start: 0,
                    element_count: 5,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 0,
                    node_count: 8,
                    node_indices: (0..8).collect(),
                    facet_global_ordinals: Vec::new(),
                    bounds_min: Some([0.0, 0.0, 0.0]),
                    bounds_max: Some([s, s, s]),
                },
                fullmag_runner::FemMeshPartPayload {
                    id: "obj_b".into(),
                    label: "Region B".into(),
                    role: "magnetic_object".into(),
                    object_id: Some("obj_b".into()),
                    geometry_id: None,
                    material_id: None,
                    element_start: 5,
                    element_count: 5,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 4,
                    node_count: 8,
                    node_indices: (4..12).collect(),
                    facet_global_ordinals: Vec::new(),
                    bounds_min: Some([s, 0.0, 0.0]),
                    bounds_max: Some([2.0 * s, s, s]),
                },
            ],
            domain_mesh_mode: Some("shared_domain_mesh_with_air".into()),
            domain_frame: None,
            generation_id: Some("two_region:test".into()),
            per_domain_quality: Default::default(),
            build_report: None,
        };
        let mesh_fp = fullmag_runner::fem_mesh_topology_fingerprint(&payload);

        // Verify shared-interface volume conservation: w_i(A) + w_i(B) == w_i(A U B) and w_air == 0!
        let w_a = target_scope::compute_fem_target_weights(&payload, &(0..5).collect::<Vec<_>>(), None).unwrap();
        let w_b = target_scope::compute_fem_target_weights(&payload, &(5..10).collect::<Vec<_>>(), None).unwrap();
        let w_ab = target_scope::compute_fem_target_weights(&payload, &(0..10).collect::<Vec<_>>(), None).unwrap();
        assert_eq!(w_ab.raw_volumes_m3[12], 0.0, "air-only node must get zero weight");
        assert!((w_a.total_volume_m3 - s.powi(3)).abs() < 1.0e-33);
        assert!((w_b.total_volume_m3 - s.powi(3)).abs() < 1.0e-33);
        for nid in 0..13 {
            assert!(
                (w_a.raw_volumes_m3[nid] + w_b.raw_volumes_m3[nid] - w_ab.raw_volumes_m3[nid]).abs()
                    < 1.0e-33
            );
        }

        // Write FEM Zarr store (nodes 0..8 oscillate at f_a, nodes 8..12 oscillate at f_b, air node 12 at f_air)
        fs::create_dir_all(stage.join("fields/m")).unwrap();
        fs::write(store.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(stage.join("fem_mesh.json"), serde_json::to_vec(&payload).unwrap()).unwrap();
        fs::write(
            stage.join("target_domains.json"),
            serde_json::to_vec_pretty(&json!({
                "schema_version": "fullmag.zarr_target_domains.v1",
                "discretization": "fem",
                "topology_fingerprint": mesh_fp,
                "sample_order": "canonical_fem_node_ordinal",
                "coordinate_frame": "world_cartesian_m",
                "total_sample_count": 13,
                "magnetic_sample_count": 12,
                "objects": [
                    {
                        "object_id": "obj_a",
                        "name": "Region A",
                        "element_markers": [1],
                        "mesh_part_ids": ["obj_a"],
                        "active_sample_count": 8,
                        "bounds_min_m": [0.0, 0.0, 0.0],
                        "bounds_max_m": [s, s, s]
                    },
                    {
                        "object_id": "obj_b",
                        "name": "Region B",
                        "element_markers": [2],
                        "mesh_part_ids": ["obj_b"],
                        "active_sample_count": 8,
                        "bounds_min_m": [s, 0.0, 0.0],
                        "bounds_max_m": [2.0*s, s, s]
                    }
                ],
                "regions": [],
                "layers": []
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            stage.join("fields/m/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [nt, 13 * 3],
                "chunks": [nt, 13 * 3],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            stage.join("fields/m/.zattrs"),
            serde_json::to_vec(&json!({
                "quantity": "m",
                "dt_s": dt_s,
                "storage_layout": "soa_component_major",
                "topology_fingerprint": mesh_fp,
                "provenance": {
                    "execution_engine": "fem_native_gpu",
                    "execution_resolution": {
                        "authored_request": {"backend": "fem", "device": "auto"},
                        "resolved_execution": {"backend": "fem_native_gpu", "device": "gpu", "precision": "f64"}
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut frames = Vec::with_capacity(nt * 13 * 3);
        for it in 0..nt {
            let ts = it as f64 * dt_s;
            // mx
            frames.extend((0..13).map(|n| if n < 8 { 1.0 } else if n < 12 { 0.0 } else { 0.0 }));
            // my
            frames.extend((0..13).map(|n| if n < 8 { 0.0 } else if n < 12 { 1.0 } else { 0.0 }));
            // mz
            frames.extend((0..13).map(|n| {
                if n < 8 {
                    0.2 * (2.0 * PI * f_a * ts).cos()
                } else if n < 12 {
                    0.5 * (2.0 * PI * f_b * ts).cos()
                } else {
                    3.0 * (2.0 * PI * f_air * ts).cos()
                }
            }));
        }
        fs::write(
            stage.join("fields/m/0.0"),
            frames.into_iter().flat_map(f64::to_le_bytes).collect::<Vec<_>>(),
        )
        .unwrap();

        // 1) Inspect reports fem_nodal, supports_index_roi=false, supports_physical_roi=true, separate provenance
        let insp = inspect_trajectory_on_disk(&store, Some(array_name)).unwrap();
        let cat = insp.target_catalog.as_ref().unwrap();
        assert_eq!(cat.discretization, TargetDiscretizationKind::FemNodal);
        assert!(!cat.supports_index_roi);
        assert!(cat.supports_physical_roi);
        assert_eq!(cat.magnetic_sample_count, 12);
        assert_eq!(
            insp.simulation_provenance.as_ref().unwrap().resolved_device.as_deref(),
            Some("gpu")
        );

        // 2) Physical ROI clipped inside [0, 8nm]x[0, 10nm]^2 (strictly inside Region A): suppresses f_b & air!
        let mut roi_spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        roi_spec.array_name = Some(array_name.to_string());
        roi_spec.window = TrajectoryWindow::Rect;
        roi_spec.zero_pad_factor = 1;
        roi_spec.component = TrajectoryComponent::Mz;
        roi_spec.compute_device = TrajectoryComputeDevice::Auto;
        roi_spec.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::EntireMagneticDomain,
            object_id: None,
            region_id: None,
            layer_id: None,
            physical_roi_m: Some(PhysicalRoiBoxM {
                min_m: [0.0, 0.0, 0.0],
                max_m: [8.0e-9, s, s],
                coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                reference_object_id: None,
            }),
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: Some(mesh_fp.clone()),
            weight_rule: TargetWeightRule::FemP1LumpedVolumeClipped,
            custom_indices: None,
        });
        let roi_res = run_trajectory_pipeline_on_disk(&store, &roi_spec, None).unwrap();
        assert!(roi_res.psd[4] > 0.0 && roi_res.psd[8] < roi_res.psd[4] * 1.0e-12);
        assert!(roi_res.psd[16] < roi_res.psd[4] * 1.0e-12);
        assert!((roi_res.amplitude_spectrum.as_ref().unwrap()[4] - 0.2).abs() < 1.0e-6);
        let rt = roi_res.resolved_target.as_ref().unwrap();
        assert_eq!(rt.active_sample_count, 8);
        assert!(rt.clipped_element_count.unwrap() > 0);
        assert!((rt.effective_volume_m3.unwrap() - 0.8 * s.powi(3)).abs() < 1.0e-33);
        // Auto provenance preserved separately from simulation provenance
        let ct = roi_res.compute_telemetry.as_ref().unwrap();
        assert_eq!(ct.requested_device, "auto");
        assert_eq!(ct.resolved_device.as_deref(), Some("cpu"));
        assert_eq!(
            roi_res.simulation_provenance.as_ref().unwrap().resolved_device.as_deref(),
            Some("gpu")
        );

        // 3) FEM mode binary export with target_scope exports ONLY active nodes (0..8) and zeroes inactive
        let mut mode_spec = roi_spec.clone();
        mode_spec.component = TrajectoryComponent::All;
        mode_spec.focus_frequency_hz = Some(f_a);
        mode_spec.extract_mode_3d = true;
        let (mode_res, active_nodes) =
            run_trajectory_pipeline_core(&store, &mode_spec, None, true, None).unwrap();
        let active_nodes = active_nodes.expect("active fem nodes");
        assert_eq!(active_nodes, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        let mode_vol = &mode_res.mode_volumes_3d.as_ref().unwrap()[0];
        for inactive_nid in 8..13 {
            assert!(mode_vol.re[inactive_nid * 3 + 2].abs() < 1.0e-12);
        }
        let support = read_fem_mode_support(&store, Some(array_name), None).unwrap();
        let (fmvp_indices, _) = magnetic_fem_mode_values_for_nodes(
            support.mesh.as_ref().unwrap(),
            None,
            Some(&active_nodes),
            mode_vol,
        )
        .unwrap();
        assert_eq!(fmvp_indices, vec![0, 1, 2, 3, 4, 5, 6, 7]);

        // 4) Fail-closed Carbon #3 rejections!
        // 4a) Index roi_box on FEM -> 400 fem_index_roi_unsupported
        let mut bad_idx = roi_spec.clone();
        bad_idx.roi_box = Some([0, 2, 0, 2]);
        let err_idx = run_trajectory_pipeline_on_disk(&store, &bad_idx, None).unwrap_err();
        assert_eq!(err_idx.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_idx.code.as_deref(), Some("fem_index_roi_unsupported"));

        // 4b) Regular-grid z_range on FEM -> 400 fem_regular_grid_option_unsupported
        let mut bad_z = roi_spec.clone();
        bad_z.z_range = Some([0, 1]);
        let err_z = run_trajectory_pipeline_on_disk(&store, &bad_z, None).unwrap_err();
        assert_eq!(err_z.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_z.code.as_deref(), Some("fem_regular_grid_option_unsupported"));

        // 4c) Regular-grid Dispersion1d on FEM -> 400 fem_operation_unsupported
        let mut bad_op = roi_spec.clone();
        bad_op.operation = TrajectoryOperation::Dispersion1d;
        let err_op = run_trajectory_pipeline_on_disk(&store, &bad_op, None).unwrap_err();
        assert_eq!(err_op.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_op.code.as_deref(), Some("fem_operation_unsupported"));

        // 4d) Mismatched topology_fingerprint -> 409 topology_fingerprint_mismatch
        let mut bad_fp = roi_spec.clone();
        bad_fp.target_scope.as_mut().unwrap().topology_fingerprint = Some("wrong-fp".to_string());
        let err_fp = run_trajectory_pipeline_on_disk(&store, &bad_fp, None).unwrap_err();
        assert_eq!(err_fp.status, StatusCode::CONFLICT);
        assert_eq!(err_fp.code.as_deref(), Some("topology_fingerprint_mismatch"));

        // 4e) Disjoint physical ROI -> 400 empty_target_mask (never expands!)
        let mut bad_empty = roi_spec.clone();
        bad_empty.target_scope.as_mut().unwrap().physical_roi_m = Some(PhysicalRoiBoxM {
            min_m: [100.0e-9, 0.0, 0.0],
            max_m: [120.0e-9, s, s],
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            reference_object_id: None,
        });
        let err_empty = run_trajectory_pipeline_on_disk(&store, &bad_empty, None).unwrap_err();
        assert_eq!(err_empty.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_empty.code.as_deref(), Some("empty_target_mask"));

        // 4f) ObjectLocalM without reference object -> 400 coordinate_frame_mismatch
        let mut bad_frame = roi_spec.clone();
        bad_frame.target_scope.as_mut().unwrap().physical_roi_m = Some(PhysicalRoiBoxM {
            min_m: [0.0, 0.0, 0.0],
            max_m: [5.0e-9, 5.0e-9, 5.0e-9],
            coordinate_frame: TargetCoordinateFrame::ObjectLocalM,
            reference_object_id: None,
        });
        bad_frame.target_scope.as_mut().unwrap().kind = AnalysisTargetKind::AllRecordedSamples;
        let err_frame = run_trajectory_pipeline_on_disk(&store, &bad_frame, None).unwrap_err();
        assert_eq!(err_frame.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_frame.code.as_deref(), Some("coordinate_frame_mismatch"));

        // 4g) Forced GPU on weighted FEM temporal_fft -> 422 gpu_unsupported_for_operation (NEVER silent CPU fallback!)
        let mut bad_gpu = roi_spec.clone();
        bad_gpu.compute_device = TrajectoryComputeDevice::Gpu;
        let err_gpu = run_trajectory_pipeline_on_disk(&store, &bad_gpu, None).unwrap_err();
        assert_eq!(err_gpu.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err_gpu.code.as_deref(), Some("gpu_unsupported_for_operation"));

        // 4h) Missing fem_mesh.json -> 409 fem_mesh_missing (never expands!)
        fs::remove_file(stage.join("fem_mesh.json")).unwrap();
        let err_missing = run_trajectory_pipeline_on_disk(&store, &roi_spec, None).unwrap_err();
        assert_eq!(err_missing.status, StatusCode::CONFLICT);
        assert_eq!(err_missing.code.as_deref(), Some("fem_mesh_missing"));
    }

    #[test]
    fn stage2_irregular_time_sampling_and_assumed_1ps_provenance() {
        let tmp = TempDir::new().unwrap();

        // 1) Irregular time_s (>0.1% dt jitter) must fail closed with typed `non_uniform_time_sampling`
        //    across ALL 4 spectral ops: TemporalFft, Dispersion1d, Dispersion3d, Stft.
        let jitter_store = tmp.path().join("jitter.zarr");
        write_zarr_v2_store(
            &jitter_store,
            [16, 4, 4, 1, 3],
            [16, 4, 4, 1, 3],
            1.0e-12,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _, _, _| [1.0, 0.0, (0.2 * (t as f64 * 0.4).sin()) as f32],
        );
        let jitter_times: Vec<f64> = (0..16)
            .map(|i| {
                let base = i as f64 * 1.0e-12;
                if i % 2 == 1 {
                    base + 0.15e-12
                } else {
                    base
                }
            })
            .collect();
        fs::create_dir_all(jitter_store.join("time_s")).unwrap();
        fs::write(
            jitter_store.join("time_s/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [16],
                "chunks": [16],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        let t_bytes: Vec<u8> = jitter_times.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(jitter_store.join("time_s/0"), t_bytes).unwrap();

        for op in [
            TrajectoryOperation::TemporalFft,
            TrajectoryOperation::Dispersion1d,
            TrajectoryOperation::Dispersion3d,
            TrajectoryOperation::Stft,
        ] {
            let mut sp = base_spec(&jitter_store, op);
            sp.compute_device = TrajectoryComputeDevice::Cpu;
            let err = run_trajectory_pipeline_on_disk(&jitter_store, &sp, None)
                .expect_err("non-uniform time_s must fail closed");
            assert_eq!(err.status, StatusCode::BAD_REQUEST);
            assert_eq!(
                err.code.as_deref(),
                Some("non_uniform_time_sampling"),
                "op {op:?} returned unexpected error code: {:?}",
                err.code
            );
        }

        // Non-monotonic time_s must fail closed with typed `non_monotonic_time_axis`
        let mut bad_mono = jitter_times.clone();
        bad_mono[5] = bad_mono[4];
        let mono_bytes: Vec<u8> = bad_mono.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(jitter_store.join("time_s/0"), mono_bytes).unwrap();
        let mut mono_spec = base_spec(&jitter_store, TrajectoryOperation::TemporalFft);
        mono_spec.compute_device = TrajectoryComputeDevice::Cpu;
        let mono_err = run_trajectory_pipeline_on_disk(&jitter_store, &mono_spec, None).unwrap_err();
        assert_eq!(mono_err.status, StatusCode::BAD_REQUEST);
        assert_eq!(mono_err.code.as_deref(), Some("non_monotonic_time_axis"));

        // 2) Archive with NO time metadata must consistently report `assumed_1ps` in both inspect & run
        //    and explicitly mark `spectrum_quantity == "magnetization_fft_uncalibrated"`.
        let assumed_store = tmp.path().join("no_dt_meta.zarr");
        write_zarr_v2_store(
            &assumed_store,
            [32, 4, 4, 1, 3],
            [32, 4, 4, 1, 3],
            1.0e-12,
            [5.0e-9, 5.0e-9, 5.0e-9],
            false,
            |t, _, _, _| [1.0, 0.0, (0.2 * (2.0 * PI * 0.125 * t as f64).cos()) as f32],
        );
        // Strip dt_s from root .zattrs so no physical time scale is declared
        fs::write(
            assumed_store.join(".zattrs"),
            serde_json::to_vec(&json!({"cell_size_m": [5.0e-9, 5.0e-9, 5.0e-9]})).unwrap(),
        )
        .unwrap();

        let insp = inspect_trajectory_on_disk(&assumed_store, Some("m_t")).unwrap();
        assert_eq!(insp.time_sampling_method.as_deref(), Some("assumed_1ps"));
        let mut run_spec = base_spec(&assumed_store, TrajectoryOperation::TemporalFft);
        run_spec.compute_device = TrajectoryComputeDevice::Cpu;
        let res = run_trajectory_pipeline_on_disk(&assumed_store, &run_spec, None).unwrap();
        assert_eq!(res.time_sampling_method.as_deref(), Some("assumed_1ps"));
        assert_eq!(
            res.spectrum_quantity.as_deref(),
            Some("magnetization_fft_uncalibrated")
        );
    }

    #[test]
    fn stage2_target_scope_dispersion_coherent_oblique_and_fem_stft_parity() {
        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("two_layer_stage2.zarr");
        write_two_layer_fdm_fixture(&store, SpatialAxisOrder::MmppTZYXC);

        let scope_a = AnalysisTargetScope {
            kind: AnalysisTargetKind::Ferromagnet,
            object_id: Some("obj_a".to_string()),
            region_id: None,
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        };

        // 1) CoherentMagnetization Dispersion1d (0 deg AND oblique 45 deg) + Dispersion3d isolate Layer A
        for (op, angle_deg) in [
            (TrajectoryOperation::Dispersion1d, Some(0.0)),
            (TrajectoryOperation::Dispersion1d, Some(45.0)),
            (TrajectoryOperation::Dispersion3d, None),
        ] {
            let mut sp = base_spec(&store, op);
            sp.window = TrajectoryWindow::Rect;
            sp.zero_pad_factor = 1;
            sp.component = TrajectoryComponent::Mz;
            sp.orth_avg_mode = TrajectoryOrthAvgMode::CoherentMagnetization;
            sp.axis_angle_deg = angle_deg;
            sp.compute_device = TrajectoryComputeDevice::Cpu;
            sp.target_scope = Some(scope_a.clone());
            let r = run_trajectory_pipeline_on_disk(&store, &sp, None).unwrap();
            assert!(
                r.psd[4] > 0.0 && r.psd[8] < r.psd[4] * 1.0e-10,
                "coherent op {op:?} (angle={angle_deg:?}) leaked Layer B: p4={} p8={}",
                r.psd[4],
                r.psd[8]
            );
            assert!(
                r.psd[16] < r.psd[4] * 1.0e-10,
                "coherent op {op:?} leaked air column: p16={}",
                r.psd[16]
            );
        }

        // 2) FEM physical ROI STFT isolates Region A and rejects foreign Region B + air
        let fem_store = tmp.path().join("fem_stft.zarr");
        let stage = fem_store.join("stages/stage_0001_ringdown");
        let nt = 64usize;
        let dt_s = 2.0e-12;
        let f_a = 2.0 / (32.0 * dt_s); // bin 2 on seg_len=32
        let f_b = 6.0 / (32.0 * dt_s); // bin 6 on seg_len=32
        let s = 10.0e-9;
        let nodes = vec![
            [0., 0., 0.], [s, 0., 0.], [0., s, 0.], [0., 0., s], // Tet A (marker 1)
            [2. * s, 0., 0.], [3. * s, 0., 0.], [2. * s, s, 0.], [2. * s, 0., s], // Tet B (marker 2)
        ];
        let payload = fullmag_runner::FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "stft_fem".into(),
            mesh_id: "stft_fem:test".into(),
            nodes,
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            element_markers: vec![1, 2],
            boundary_markers: vec![],
            periodic_boundary_pairs: vec![],
            periodic_node_pairs: vec![],
            object_segments: vec![],
            mesh_parts: vec![],
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: None,
            per_domain_quality: Default::default(),
            build_report: None,
        };
        fs::create_dir_all(stage.join("fields/m")).unwrap();
        fs::write(fem_store.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(stage.join("fem_mesh.json"), serde_json::to_vec(&payload).unwrap()).unwrap();
        fs::write(
            stage.join("fields/m/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [nt, 8 * 3],
                "chunks": [nt, 8 * 3],
                "dtype": "<f8",
                "compressor": null,
                "fill_value": 0.0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            stage.join("fields/m/.zattrs"),
            serde_json::to_vec(&json!({
                "quantity": "m",
                "dt_s": dt_s,
                "storage_layout": "soa_component_major",
                "provenance": {"execution_engine": "fem_native_cpu"}
            }))
            .unwrap(),
        )
        .unwrap();
        let mut frames = Vec::with_capacity(nt * 8 * 3);
        for it in 0..nt {
            let ts = it as f64 * dt_s;
            frames.extend([1.0f64; 8]);
            frames.extend([0.0f64; 8]);
            frames.extend((0..8).map(|n| {
                if n < 4 {
                    0.25 * (2.0 * PI * f_a * ts).cos()
                } else {
                    0.8 * (2.0 * PI * f_b * ts).cos()
                }
            }));
        }
        fs::write(
            stage.join("fields/m/0.0"),
            frames.into_iter().flat_map(f64::to_le_bytes).collect::<Vec<_>>(),
        )
        .unwrap();

        let mut stft_spec = base_spec(&fem_store, TrajectoryOperation::Stft);
        stft_spec.array_name = Some("stages/stage_0001_ringdown/fields/m".to_string());
        stft_spec.window = TrajectoryWindow::Rect;
        stft_spec.zero_pad_factor = 1;
        stft_spec.stft_window_samples = Some(32);
        stft_spec.stft_hop_samples = Some(16);
        stft_spec.compute_device = TrajectoryComputeDevice::Cpu;
        stft_spec.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::EntireMagneticDomain,
            object_id: None,
            region_id: None,
            layer_id: None,
            physical_roi_m: Some(PhysicalRoiBoxM {
                min_m: [0.0, 0.0, 0.0],
                max_m: [1.5 * s, s, s],
                coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
                reference_object_id: None,
            }),
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::FemP1LumpedVolumeClipped,
            custom_indices: None,
        });
        let stft_res = run_trajectory_pipeline_on_disk(&fem_store, &stft_spec, None).unwrap();
        assert!(
            stft_res.psd[2] > 0.0 && stft_res.psd[6] < stft_res.psd[2] * 1.0e-12,
            "FEM physical ROI STFT leaked Tet B: p2={} p6={}",
            stft_res.psd[2],
            stft_res.psd[6]
        );
        assert_eq!(
            stft_res.resolved_target.as_ref().unwrap().active_sample_count,
            4
        );
    }

    #[test]
    fn zarr_inspect_and_fft_skips_integer_domain_and_step_auxiliary_arrays() {
        use std::io::Write as _;

        let tmp = TempDir::new().unwrap();
        let store = tmp.path().join("with_domains_and_step.zarr");
        write_two_layer_fdm_fixture(&store, SpatialAxisOrder::MmppTZYXC);

        // Add an integer `<u8` auxiliary `step` array alongside `<u4` domains/region_membership & `|u1` domains/active_mask
        let step_dir = store.join("step");
        fs::create_dir_all(&step_dir).unwrap();
        fs::write(
            step_dir.join(".zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [128],
                "chunks": [128],
                "dtype": "<u8",
                "compressor": null,
                "fill_value": 0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            step_dir.join("0"),
            (0u64..128u64)
                .flat_map(u64::to_le_bytes)
                .collect::<Vec<u8>>(),
        )
        .unwrap();

        // 1) Directory Zarr store inspects cleanly, exposes target_catalog, and hides domains/* & step from float arrays
        let dir_insp = inspect_trajectory_on_disk(&store, Some("m_t")).unwrap();
        assert!(dir_insp.target_catalog.is_some());
        assert!(
            !dir_insp
                .arrays
                .iter()
                .any(|a| a.name.contains("domains") || a.name == "step"),
            "auxiliary integer/domain arrays must not appear in trajectory float array list: {:?}",
            dir_insp.arrays.iter().map(|a| &a.name).collect::<Vec<_>>()
        );
        let mut fft_spec = base_spec(&store, TrajectoryOperation::TemporalFft);
        fft_spec.array_name = Some("m_t".to_string());
        fft_spec.window = TrajectoryWindow::Rect;
        fft_spec.zero_pad_factor = 1;
        fft_spec.component = TrajectoryComponent::Mz;
        fft_spec.compute_device = TrajectoryComputeDevice::Cpu;
        fft_spec.target_scope = Some(AnalysisTargetScope {
            kind: AnalysisTargetKind::Ferromagnet,
            object_id: Some("obj_a".to_string()),
            region_id: None,
            layer_id: None,
            physical_roi_m: None,
            coordinate_frame: TargetCoordinateFrame::WorldCartesianM,
            topology_fingerprint: None,
            weight_rule: TargetWeightRule::Auto,
            custom_indices: None,
        });
        let dir_fft = run_trajectory_pipeline_on_disk(&store, &fft_spec, None).unwrap();
        assert!(dir_fft.psd[4] > 0.0 && dir_fft.psd[8] < dir_fft.psd[4] * 1.0e-12);

        // 2) Same store archived as `.zarr.zip` inspects & runs FFT cleanly with target_scope intact
        let zip_path = tmp.path().join("with_domains_and_step.zarr.zip");
        {
            let file = fs::File::create(&zip_path).unwrap();
            let mut zip_writer = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            fn pack_dir(
                base: &Path,
                cur: &Path,
                writer: &mut zip::ZipWriter<fs::File>,
                opts: zip::write::SimpleFileOptions,
            ) {
                for entry in fs::read_dir(cur).unwrap().flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        pack_dir(base, &p, writer, opts);
                    } else if p.is_file() {
                        let rel = p
                            .strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/");
                        writer.start_file(rel, opts).unwrap();
                        writer.write_all(&fs::read(&p).unwrap()).unwrap();
                    }
                }
            }
            pack_dir(&store, &store, &mut zip_writer, opts);
            zip_writer.finish().unwrap();
        }
        let zip_insp = inspect_trajectory_on_disk(&zip_path, Some("m_t")).unwrap();
        assert!(zip_insp.target_catalog.is_some());
        assert!(!zip_insp
            .arrays
            .iter()
            .any(|a| a.name.contains("domains") || a.name == "step"));
        let mut zip_fft_spec = fft_spec.clone();
        zip_fft_spec.path = zip_path.display().to_string();
        let zip_fft = run_trajectory_pipeline_on_disk(&zip_path, &zip_fft_spec, None).unwrap();
        assert!(zip_fft.psd[4] > 0.0 && zip_fft.psd[8] < zip_fft.psd[4] * 1.0e-12);

        // 3) Store containing ONLY an unsupported integer dtype still fails closed with unsupported dtype error
        let only_int = tmp.path().join("only_int.zarr");
        fs::create_dir_all(only_int.join("m")).unwrap();
        fs::write(only_int.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
        fs::write(
            only_int.join("m/.zarray"),
            serde_json::to_vec(&json!({
                "zarr_format": 2,
                "shape": [4],
                "chunks": [4],
                "dtype": "<u4",
                "compressor": null,
                "fill_value": 0,
                "order": "C",
                "filters": null,
                "dimension_separator": "."
            }))
            .unwrap(),
        )
        .unwrap();
        let err = inspect_trajectory_on_disk(&only_int, None).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains("unsupported Zarr dtype"),
            "unexpected error: {}",
            err.message
        );
    }
}
