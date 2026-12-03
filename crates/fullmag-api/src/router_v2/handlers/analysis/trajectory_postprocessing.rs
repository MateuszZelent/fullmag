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
use std::time::UNIX_EPOCH;

use axum::{extract::State, http::StatusCode, Json};
use flate2::read::{GzDecoder, ZlibDecoder};
use rustfft::{num_complex::Complex, FftPlanner};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::error::ApiError;
use crate::router_v2::handlers::analysis::results::dir_has_saved_result_artifacts;
use crate::router_v2::handlers::analysis::sessionless_data::{
    canonicalize_validated_host_entry, canonicalize_validated_host_path,
};
use crate::schemas::trajectory_postprocessing::{
    DetectedSweepParameter, FolderScanMember, FolderScanMemberKind, TrajectoryArrayInfo,
    TrajectoryBaseline, TrajectoryComponent, TrajectoryCoreTrajectory, TrajectoryFileSummary,
    TrajectoryFolderScanRequest, TrajectoryFolderScanResponse, TrajectoryFormat,
    TrajectoryFrameRequest, TrajectoryFrameResponse, TrajectoryHeatmap2D, TrajectoryInspectRequest,
    TrajectoryInspectResponse, TrajectoryListResponse, TrajectoryModeSlice2D, TrajectoryOperation,
    TrajectoryPipelineSpec, TrajectoryPostprocessResult, TrajectorySpectralPeak,
    TrajectorySurface3D, TrajectoryWindow,
};
use crate::types::AppState;

const MAX_SCAN_DEPTH: usize = 5;
const MAX_SCAN_ENTRIES: usize = 4096;
const MAX_PREVIEW_FRAMES: usize = 64;
const SMALL_TRAJECTORY_ELEMENTS: usize = 512_000;
const DEFAULT_MAX_FRAME_CELLS: usize = 262_144;
const MAX_CACHE_ENTRIES: usize = 32;
const MAX_CHUNK_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_DISPERSION_3D_K_SIDE: usize = 64;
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
    Json(spec): Json<TrajectoryPipelineSpec>,
) -> Result<Json<TrajectoryPostprocessResult>, ApiError> {
    let resolved = resolve_trajectory_path(&state, &spec.path).await?;
    let artifact_dir = current_session_artifact_dir(&state).await;
    let result = tokio::task::spawn_blocking(move || {
        run_trajectory_pipeline_on_disk(&resolved, &spec, artifact_dir.as_deref())
    })
    .await
    .map_err(|error| ApiError::internal(format!("trajectory pipeline task failed: {error}")))??;
    Ok(Json(result))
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
    Json(request): Json<TrajectoryFolderScanRequest>,
) -> Result<Json<TrajectoryFolderScanResponse>, ApiError> {
    let root = canonicalize_validated_host_path(&request.folder_path, true)?;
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
    let mut explicit_name: Option<String> = None;
    let mut explicit_unit = String::new();
    let mut explicit_vals = Vec::with_capacity(maps.len());
    let mut all_explicit = true;
    for maybe_map in maps {
        let Some(map) = maybe_map else {
            all_explicit = false;
            break;
        };
        let name = map
            .get("sweep_param_name")
            .or_else(|| map.get("sweep_parameter"))
            .or_else(|| map.get("parameter_name"))
            .and_then(Value::as_str);
        let val = map
            .get("sweep_param_value")
            .or_else(|| map.get("parameter_value"))
            .and_then(Value::as_f64);
        if let (Some(n), Some(v)) = (name, val) {
            if v.is_finite() {
                explicit_name.get_or_insert_with(|| n.to_string());
                if explicit_unit.is_empty() {
                    if let Some(u) = map
                        .get("sweep_param_unit")
                        .or_else(|| map.get("parameter_unit"))
                        .and_then(Value::as_str)
                    {
                        explicit_unit = u.to_string();
                    }
                }
                explicit_vals.push(v);
                continue;
            }
        }
        all_explicit = false;
        break;
    }
    if all_explicit && explicit_vals.len() == maps.len() {
        if let Some(name) = explicit_name {
            let labels = explicit_vals
                .iter()
                .map(|v| {
                    if explicit_unit.is_empty() {
                        format!("{v}")
                    } else {
                        format!("{v} {explicit_unit}")
                    }
                })
                .collect();
            return Some(DetectedSweepParameter {
                name,
                unit: explicit_unit,
                source: source.to_string(),
                values: explicit_vals,
                labels,
            });
        }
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
            let values: Vec<f64> = doc
                .get("values")?
                .as_array()?
                .iter()
                .filter_map(Value::as_f64)
                .collect();
            if values.len() == members.len() {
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
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut push_root = |label: &str, path: PathBuf| {
        if !path.is_dir() {
            return;
        }
        let canonical = path.canonicalize().unwrap_or(path);
        if seen.insert(canonical.clone()) {
            roots.push((label.to_string(), canonical));
        }
    };

    if let Some(artifact_dir) = current_session_artifact_dir(state).await {
        push_root("current_session", artifact_dir.clone());
        if let Some(parent) = artifact_dir.parent() {
            if is_structured_project_dir(parent) {
                push_root("project_output", parent.to_path_buf());
            }
        }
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
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        // Call C path security policy: reject `..`, broken symlinks, and unreadable targets.
        return canonicalize_validated_host_entry(trimmed);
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
    if let Some(artifact_dir) = current_session_artifact_dir(state).await {
        search_roots.push(artifact_dir);
    }
    search_roots.push(state.current_workspace_root.clone());
    if let Some(store_root) = state.submit_store_root.as_ref() {
        search_roots.push(store_root.clone());
    }

    for root in search_roots {
        let joined = root.join(candidate);
        if joined.exists() {
            return canonicalize_validated_host_entry(&joined.to_string_lossy());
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
        }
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
        // Detect if all archive paths share a single root folder prefix (e.g. "run.zarr/...").
        let mut common_root: Option<String> = None;
        let mut has_root_metadata = false;
        for idx in 0..archive.len() {
            if let Some(name) = archive.name_for_index(idx) {
                let norm = name.trim_start_matches("./").trim_end_matches('/');
                if norm.is_empty() {
                    continue;
                }
                if matches!(norm, ".zgroup" | ".zarray" | ".zattrs" | "zarr.json") {
                    has_root_metadata = true;
                    break;
                }
                if let Some((first, rest)) = norm.split_once('/') {
                    if matches!(rest, ".zgroup" | ".zarray" | ".zattrs" | "zarr.json") {
                        common_root = Some(first.to_string());
                        break;
                    }
                }
            }
        }
        let root_prefix = if has_root_metadata {
            String::new()
        } else {
            common_root.unwrap_or_default()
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

fn index_zarr_store(
    source: &mut ZarrSource,
    format_hint: TrajectoryFormat,
) -> Result<ZarrStoreIndex, ApiError> {
    let mut root_attrs = Map::new();
    let mut group_attrs = BTreeMap::new();
    let mut arrays = Vec::new();
    let mut detected_format = format_hint;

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
                    if let Some(doc) = source.read_json_optional(entry)? {
                        let attrs = zattrs_map.get(&prefix).cloned().unwrap_or_default();
                        arrays.push(parse_zarr_v2_array(&prefix, &doc, attrs)?);
                    }
                } else if entry.ends_with("zarr.json") {
                    let prefix = entry
                        .strip_suffix("/zarr.json")
                        .or_else(|| entry.strip_suffix("zarr.json"))
                        .unwrap_or("")
                        .to_string();
                    if let Some(doc) = source.read_json_optional(entry)? {
                        let node_type = doc
                            .get("node_type")
                            .and_then(Value::as_str)
                            .unwrap_or("group");
                        if node_type == "array" {
                            arrays.push(parse_zarr_v3_array(&prefix, &doc)?);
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

fn walk_zarr_dir_metadata(
    root: &Path,
    current: &Path,
    depth: usize,
    detected_format: &mut TrajectoryFormat,
    root_attrs: &mut Map<String, Value>,
    group_attrs: &mut BTreeMap<String, Map<String, Value>>,
    arrays: &mut Vec<ZarrArrayMeta>,
) -> Result<(), ApiError> {
    if depth > 8 {
        return Ok(());
    }
    let rel = current
        .strip_prefix(root)
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .replace('\\', "/");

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
            arrays.push(parse_zarr_v3_array(&rel, &doc)?);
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
        arrays.push(parse_zarr_v2_array(&rel, &doc, local_attrs)?);
        return Ok(());
    }

    // Otherwise it's a group directory: recurse only into non-chunk subdirectories.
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
        if name.starts_with('.') || name == "c" {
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
            Some(other) => {
                return Err(ApiError::bad_request(format!(
                    "unsupported Zarr v2 compressor '{other}'; supported codecs are uncompressed, gzip, and zlib"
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

#[derive(Debug, Clone, Copy)]
struct SpatialLayout {
    nt: usize,
    nx: usize,
    ny: usize,
    nz: usize,
    nc: usize,
}

impl SpatialLayout {
    fn from_shape_and_attrs(shape: &[usize], attrs: &Map<String, Value>) -> Result<Self, ApiError> {
        if shape.is_empty() || shape[0] == 0 {
            return Err(ApiError::bad_request(
                "trajectory array must have at least 1 time sample along axis 0",
            ));
        }
        let nt = shape[0];
        let grid_hint = attrs
            .get("grid_shape")
            .or_else(|| attrs.get("spatial_shape"))
            .and_then(Value::as_array)
            .and_then(|arr| {
                if arr.len() == 3 {
                    Some([
                        arr[0].as_u64()? as usize,
                        arr[1].as_u64()? as usize,
                        arr[2].as_u64()? as usize,
                    ])
                } else {
                    None
                }
            });

        match shape.len() {
            5 => Ok(Self {
                nt,
                nx: shape[1].max(1),
                ny: shape[2].max(1),
                nz: shape[3].max(1),
                nc: shape[4].max(1),
            }),
            4 => Ok(Self {
                nt,
                nx: shape[1].max(1),
                ny: shape[2].max(1),
                nz: 1,
                nc: shape[3].max(1),
            }),
            3 => {
                let n_sp = shape[1].max(1);
                let nc = shape[2].max(1);
                if let Some([gx, gy, gz]) = grid_hint {
                    if gx.saturating_mul(gy).saturating_mul(gz) == n_sp {
                        return Ok(Self {
                            nt,
                            nx: gx,
                            ny: gy,
                            nz: gz,
                            nc,
                        });
                    }
                }
                Ok(Self {
                    nt,
                    nx: n_sp,
                    ny: 1,
                    nz: 1,
                    nc,
                })
            }
            2 => {
                let width = shape[1].max(1);
                if width == 3 {
                    return Ok(Self {
                        nt,
                        nx: 1,
                        ny: 1,
                        nz: 1,
                        nc: 3,
                    });
                }
                if let Some([gx, gy, gz]) = grid_hint {
                    if gx.saturating_mul(gy).saturating_mul(gz).saturating_mul(3) == width {
                        return Ok(Self {
                            nt,
                            nx: gx,
                            ny: gy,
                            nz: gz,
                            nc: 3,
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
                    })
                } else {
                    Ok(Self {
                        nt,
                        nx: width,
                        ny: 1,
                        nz: 1,
                        nc: 1,
                    })
                }
            }
            1 => Ok(Self {
                nt,
                nx: 1,
                ny: 1,
                nz: 1,
                nc: 1,
            }),
            other => Err(ApiError::bad_request(format!(
                "unsupported trajectory tensor rank {other}; expected 1D..5D"
            ))),
        }
    }
}

fn select_primary_array<'a>(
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

fn resolve_cell_size_m(array: &ZarrArrayMeta, index: &ZarrStoreIndex) -> [f64; 3] {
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
    let dx = lookup_attr_value(array, index, &["dx_m", "dx"])
        .and_then(Value::as_f64)
        .filter(|&v| v > 0.0)
        .unwrap_or(DEFAULT_CELL_SIZE_M[0]);
    let dy = lookup_attr_value(array, index, &["dy_m", "dy"])
        .and_then(Value::as_f64)
        .filter(|&v| v > 0.0)
        .unwrap_or(DEFAULT_CELL_SIZE_M[1]);
    let dz = lookup_attr_value(array, index, &["dz_m", "dz"])
        .and_then(Value::as_f64)
        .filter(|&v| v > 0.0)
        .unwrap_or(DEFAULT_CELL_SIZE_M[2]);
    [dx, dy, dz]
}

fn resolve_dt_attr(array: &ZarrArrayMeta, index: &ZarrStoreIndex) -> Option<f64> {
    lookup_attr_value(
        array,
        index,
        &["dt_s", "dt", "time_step_s", "sampling_dt_s", "delta_t_s"],
    )
    .and_then(Value::as_f64)
    .filter(|&v| v.is_finite() && v > 0.0)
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

fn read_time_axis(
    source: &mut ZarrSource,
    index: &ZarrStoreIndex,
    primary: &ZarrArrayMeta,
) -> Result<(Vec<f64>, f64, bool), ApiError> {
    let nt = primary.shape[0];
    let parent_prefix = primary
        .rel_prefix
        .rsplit_once('/')
        .map(|(p, _)| p)
        .unwrap_or("");
    let time_candidates = ["time_s", "t", "times", "time"];
    let time_meta = time_candidates.iter().find_map(|cand| {
        let same_group = if parent_prefix.is_empty() {
            (*cand).to_string()
        } else {
            format!("{parent_prefix}/{cand}")
        };
        index
            .arrays
            .iter()
            .find(|a| a.shape == [nt] && (a.name == same_group || a.name == *cand))
            .cloned()
    });

    if let Some(meta) = time_meta {
        let mut reader = ZarrChunkReader::new(source, &meta);
        let times = reader.read_all_1d()?;
        let (dt_s, uniform) = analyze_time_axis(&times, resolve_dt_attr(primary, index));
        return Ok((times, dt_s, uniform));
    }

    let dt_s = resolve_dt_attr(primary, index).unwrap_or(DEFAULT_DT_S);
    let times = (0..nt).map(|i| i as f64 * dt_s).collect();
    Ok((times, dt_s, true))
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
    if layout.nc >= 3 {
        let count = cells.min(frame.len() / layout.nc);
        for i in 0..count {
            let base = i * layout.nc;
            sum[0] += frame[base];
            sum[1] += frame[base + 1];
            sum[2] += frame[base + 2];
        }
        let inv = 1.0 / (count.max(1) as f64);
        [sum[0] * inv, sum[1] * inv, sum[2] * inv]
    } else {
        let count = cells.min(frame.len());
        let mean = frame.iter().take(count).sum::<f64>() / (count.max(1) as f64);
        [0.0, 0.0, mean]
    }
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
            let primary = select_primary_array(&index.arrays, array_name)?.clone();
            let layout = SpatialLayout::from_shape_and_attrs(&primary.shape, &primary.attrs)?;
            let cell_size_m = resolve_cell_size_m(&primary, &index);
            let (times, dt_s, uniform_sampling) = read_time_axis(&mut source, &index, &primary)?;
            let nyquist_hz = if dt_s > 0.0 { 0.5 / dt_s } else { 0.0 };
            let k_max_rad_per_m = compute_k_max(layout, cell_size_m);

            // Build bounded time & mean_m preview (zero full-tensor load!).
            let total_elems: usize = primary.shape.iter().product();
            let stride = if total_elems <= SMALL_TRAJECTORY_ELEMENTS && layout.nt <= 256 {
                1usize
            } else {
                layout.nt.div_ceil(MAX_PREVIEW_FRAMES).max(1)
            };
            let preview_indices: Vec<usize> = (0..layout.nt).step_by(stride).collect();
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

            Ok(TrajectoryInspectResponse {
                format: index.format,
                path: path.to_string_lossy().into_owned(),
                selected_array: primary.name,
                arrays: index.arrays.iter().map(ZarrArrayMeta::info).collect(),
                dt_s,
                uniform_sampling,
                nyquist_hz,
                k_max_rad_per_m,
                cell_size_m,
                time_s_preview,
                mean_m_preview: [mean_x, mean_y, mean_z],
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
                let src_cell = (ix * layout.ny + iy) * layout.nz + iz;
                let src_base = src_cell * layout.nc;
                let dst_base = ((oz * out_ny + oy) * out_nx + ox) * 3;
                if layout.nc >= 3 && src_base + 2 < frame.len() {
                    vectors[dst_base] = frame[src_base] as f32;
                    vectors[dst_base + 1] = frame[src_base + 1] as f32;
                    vectors[dst_base + 2] = frame[src_base + 2] as f32;
                } else if layout.nc == 2 && src_base + 1 < frame.len() {
                    vectors[dst_base] = frame[src_base] as f32;
                    vectors[dst_base + 1] = frame[src_base + 1] as f32;
                } else if src_base < frame.len() {
                    vectors[dst_base + 2] = frame[src_base] as f32;
                }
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
            let primary = select_primary_array(&index.arrays, array_name)?.clone();
            let layout = SpatialLayout::from_shape_and_attrs(&primary.shape, &primary.attrs)?;
            if frame_index >= layout.nt {
                return Err(ApiError::bad_request(format!(
                    "frame_index {frame_index} out of bounds for trajectory with {} frames",
                    layout.nt
                )));
            }
            let cell_size_m = resolve_cell_size_m(&primary, &index);
            let (times, dt_s, _) = read_time_axis(&mut source, &index, &primary)?;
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
    let selected = if let Some(req) = array_name.map(str::trim).filter(|s| !s.is_empty()) {
        arrays
            .iter()
            .find(|a| a.name == req || a.name.ends_with(&format!("/{req}")))
            .ok_or_else(|| ApiError::not_found(format!("HDF5 dataset '{req}' not found")))?
            .clone()
    } else {
        arrays
            .iter()
            .find(|a| matches!(a.name.rsplit('/').next(), Some("m_t" | "m" | "magnetization")))
            .or_else(|| arrays.iter().max_by_key(|a| a.size_bytes))
            .cloned()
            .ok_or_else(|| ApiError::bad_request("HDF5 file contains no datasets"))?
    };

    let ds = file.dataset(&selected.name).map_err(|error| {
        ApiError::bad_request(format!("failed to open dataset '{}': {error}", selected.name))
    })?;
    let layout = SpatialLayout::from_shape_and_attrs(&selected.shape, &Map::new())?;
    if frame_index >= layout.nt {
        return Err(ApiError::bad_request(format!(
            "frame_index {frame_index} out of bounds for trajectory with {} frames",
            layout.nt
        )));
    }
    let cell_size_m = hdf5_cell_size_m(&file, &ds);
    let dt_attr = hdf5_attr_f64(&file, &ds, &["dt_s", "dt", "time_step_s"]);
    let (times, dt_s) = if let Ok(t_ds) = file.dataset("time_s") {
        let t_vals = t_ds.read_raw::<f64>().unwrap_or_default();
        if t_vals.len() == layout.nt {
            let (dt, _) = analyze_time_axis(&t_vals, dt_attr);
            (t_vals, dt)
        } else {
            let dt = dt_attr.unwrap_or(DEFAULT_DT_S);
            ((0..layout.nt).map(|i| i as f64 * dt).collect(), dt)
        }
    } else {
        let dt = dt_attr.unwrap_or(DEFAULT_DT_S);
        ((0..layout.nt).map(|i| i as f64 * dt).collect(), dt)
    };
    let time_s = times
        .get(frame_index)
        .copied()
        .unwrap_or_else(|| frame_index as f64 * dt_s);
    let raw_all = ds
        .read_raw::<f64>()
        .map_err(|error| ApiError::bad_request(format!("failed to read HDF5 dataset: {error}")))?;
    let frame_len = layout.nx * layout.ny * layout.nz * layout.nc;
    let start = frame_index * frame_len;
    let end = (start + frame_len).min(raw_all.len());
    let frame = &raw_all[start..end];
    let mean_m = frame_mean_vector(frame, layout);
    let (grid_shape, scaled_cell_size_m, vectors) =
        pack_frame_vectors_zyx(frame, layout, cell_size_m, max_cells);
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
            collect_hdf5_datasets(&sub, &full_name, out)?;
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
    let selected = if let Some(req) = array_name.map(str::trim).filter(|s| !s.is_empty()) {
        arrays
            .iter()
            .find(|a| a.name == req || a.name.ends_with(&format!("/{req}")))
            .ok_or_else(|| ApiError::not_found(format!("HDF5 dataset '{req}' not found")))?
            .clone()
    } else {
        arrays
            .iter()
            .find(|a| matches!(a.name.rsplit('/').next(), Some("m_t" | "m" | "magnetization")))
            .or_else(|| arrays.iter().max_by_key(|a| a.size_bytes))
            .cloned()
            .ok_or_else(|| ApiError::bad_request("HDF5 file contains no datasets"))?
    };

    let ds = file.dataset(&selected.name).map_err(|error| {
        ApiError::bad_request(format!("failed to open dataset '{}': {error}", selected.name))
    })?;
    let layout = SpatialLayout::from_shape_and_attrs(&selected.shape, &Map::new())?;
    let cell_size_m = hdf5_cell_size_m(&file, &ds);
    let dt_attr = hdf5_attr_f64(&file, &ds, &["dt_s", "dt", "time_step_s"]);
    let (times, dt_s, uniform_sampling) = if let Ok(t_ds) = file.dataset("time_s") {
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

    let raw_all = ds
        .read_raw::<f64>()
        .map_err(|error| ApiError::bad_request(format!("failed to read HDF5 dataset: {error}")))?;
    let frame_len = layout.nx * layout.ny * layout.nz * layout.nc;
    let stride = layout.nt.div_ceil(MAX_PREVIEW_FRAMES).max(1);
    let preview_indices: Vec<usize> = (0..layout.nt).step_by(stride).collect();
    let time_s_preview = preview_indices.iter().map(|&i| times[i]).collect();
    let mut mx = Vec::with_capacity(preview_indices.len());
    let mut my = Vec::with_capacity(preview_indices.len());
    let mut mz = Vec::with_capacity(preview_indices.len());
    for &ti in &preview_indices {
        let start = ti * frame_len;
        let end = (start + frame_len).min(raw_all.len());
        let mean = frame_mean_vector(&raw_all[start..end], layout);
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
        uniform_sampling,
        nyquist_hz: if dt_s > 0.0 { 0.5 / dt_s } else { 0.0 },
        k_max_rad_per_m: compute_k_max(layout, cell_size_m),
        cell_size_m,
        time_s_preview,
        mean_m_preview: [mx, my, mz],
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
struct InMemoryFrameProvider {
    raw: Vec<f64>,
    frame_len: usize,
}

#[cfg(feature = "stage-autosave-hdf5")]
impl FrameProvider for InMemoryFrameProvider {
    fn read_frame(&mut self, t: usize) -> Result<Vec<f64>, ApiError> {
        let start = t * self.frame_len;
        let end = (start + self.frame_len).min(self.raw.len());
        Ok(self.raw[start..end].to_vec())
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
) -> Result<SpatialRoi, ApiError> {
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
            z0: 0,
            z1: layout.nz,
        });
    }

    if !roi_crop_absorber {
        return Ok(SpatialRoi {
            x0: 0,
            x1: layout.nx,
            y0: 0,
            y1: layout.ny,
            z0: 0,
            z1: layout.nz,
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
        z0: 0,
        z1: layout.nz,
    })
}

fn validate_pipeline_spec(spec: &TrajectoryPipelineSpec) -> Result<(), ApiError> {
    if !matches!(spec.zero_pad_factor, 1 | 2 | 4) {
        return Err(ApiError::bad_request(format!(
            "zero_pad_factor must be 1, 2, or 4 (got {})",
            spec.zero_pad_factor
        )));
    }
    if let (Some(t0), Some(t1)) = (spec.t_start_s, spec.t_end_s) {
        if !t0.is_finite() || !t1.is_finite() || t1 <= t0 {
            return Err(ApiError::bad_request(
                "t_end_s must be finite and strictly greater than t_start_s",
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
    Ok(())
}

fn compute_cache_key(path: &Path, spec: &TrajectoryPipelineSpec) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.to_string_lossy().as_bytes());
    hasher.update(b"|");
    if let Ok(meta) = fs::metadata(path) {
        hasher.update(meta.len().to_le_bytes());
        if let Some(ms) = modified_unix_ms(&meta) {
            hasher.update(ms.to_le_bytes());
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

pub(crate) fn run_trajectory_pipeline_on_disk(
    path: &Path,
    spec: &TrajectoryPipelineSpec,
    artifact_dir: Option<&Path>,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    validate_pipeline_spec(spec)?;
    let format = detect_trajectory_format(path)?;
    let cache_key = compute_cache_key(path, spec);

    // 1. Check in-memory cache first.
    if let Ok(guard) = result_cache().read() {
        if let Some(mut hit) = guard.get(&cache_key) {
            hit.cached = true;
            if spec.persist_to_results && hit.persisted_artifact_path.is_none() {
                if let Some(dir) = artifact_dir {
                    hit.persisted_artifact_path = Some(persist_result_artifact(dir, &hit)?);
                }
            }
            return Ok(hit);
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
                    return Ok(hit);
                }
            }
        }
    }

    // 3. Execute out-of-core transform.
    let mut result = match format {
        TrajectoryFormat::Hdf5 => run_hdf5_pipeline(path, spec, &cache_key)?,
        TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 | TrajectoryFormat::ZarrZip => {
            let mut source = if format == TrajectoryFormat::ZarrZip {
                ZarrSource::open_zip(path)?
            } else {
                ZarrSource::open_dir(path)
            };
            let index = index_zarr_store(&mut source, format)?;
            let primary = select_primary_array(&index.arrays, spec.array_name.as_deref())?.clone();
            let layout = SpatialLayout::from_shape_and_attrs(&primary.shape, &primary.attrs)?;
            let cell_size_m = resolve_cell_size_m(&primary, &index);
            let absorber_hint = resolve_absorber_cells_attr(&primary, &index);
            let (times, dt_s, _) = read_time_axis(&mut source, &index, &primary)?;
            let mut provider = ZarrFrameProvider {
                reader: ZarrChunkReader::new(&mut source, &primary),
            };
            execute_transform_pipeline(
                &mut provider,
                path,
                index.format,
                &primary.name,
                layout,
                &times,
                dt_s,
                cell_size_m,
                absorber_hint,
                spec,
                &cache_key,
            )?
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
    Ok(result)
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
    let shape = ds.shape();
    let layout = SpatialLayout::from_shape_and_attrs(&shape, &Map::new())?;
    let (times, dt_s): (Vec<f64>, f64) = if let Ok(t_ds) = file.dataset("time_s") {
        let vals = t_ds.read_raw::<f64>().unwrap_or_default();
        if vals.len() == layout.nt {
            let (measured_dt, _) = analyze_time_axis(&vals, Some(inspect.dt_s));
            (vals, measured_dt)
        } else {
            ((0..layout.nt).map(|i| i as f64 * inspect.dt_s).collect(), inspect.dt_s)
        }
    } else {
        ((0..layout.nt).map(|i| i as f64 * inspect.dt_s).collect(), inspect.dt_s)
    };
    let raw = ds
        .read_raw::<f64>()
        .map_err(|error| ApiError::bad_request(format!("failed to read HDF5 dataset: {error}")))?;
    let mut provider = InMemoryFrameProvider {
        raw,
        frame_len: layout.nx * layout.ny * layout.nz * layout.nc,
    };
    execute_transform_pipeline(
        &mut provider,
        path,
        TrajectoryFormat::Hdf5,
        &inspect.selected_array,
        layout,
        &times,
        dt_s,
        inspect.cell_size_m,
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
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let (t_idx_start, t_idx_end) = resolve_time_window_indices(times, spec.t_start_s, spec.t_end_s)?;
    let n_t = t_idx_end - t_idx_start;
    if n_t < 2 {
        return Err(ApiError::bad_request(
            "selected time window [t_start_s, t_end_s] must contain at least 2 frames",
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
            return Err(ApiError::bad_request(
                "trajectory time_s axis must be strictly increasing and finite for spectral FFT",
            ));
        }
        if !window_uniform {
            return Err(ApiError::bad_request(
                "trajectory time_s axis has non-uniform sampling (>0.1% step deviation); resample onto a uniform time grid before spectral FFT",
            ));
        }
    }
    let eff_dt_s = if strictly_increasing && measured_dt_s.is_finite() && measured_dt_s > 0.0 {
        measured_dt_s
    } else {
        dt_s
    };

    let roi = compute_spatial_roi(
        layout,
        spec.roi_crop_absorber,
        spec.absorber_margin_cells.or(absorber_hint),
        spec.roi_box,
    )?;
    let nx = roi.nx();
    let ny = roi.ny();
    let n_xy = nx * ny;
    let first_frame = provider.read_frame(t_idx_start)?;
    let basis = compute_transverse_basis(&first_frame, layout, roi);

    let python_script = generate_python_script(
        path,
        format,
        array_name,
        spec,
        eff_dt_s,
        cell_size_m,
        times[t_idx_start],
        times[t_idx_end - 1],
    );

    match spec.operation {
        TrajectoryOperation::TemporalFft => run_temporal_fft(
            provider,
            layout,
            roi,
            &first_frame,
            basis,
            t_idx_start,
            n_t,
            eff_dt_s,
            spec,
            cache_key,
            python_script,
        ),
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
            spec,
            cache_key,
            python_script,
        ),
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
            spec,
            cache_key,
            python_script,
        ),
        TrajectoryOperation::Stft => run_stft(
            provider,
            layout,
            roi,
            &first_frame,
            basis,
            times,
            t_idx_start,
            n_t,
            eff_dt_s,
            spec,
            cache_key,
            python_script,
        ),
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
                eff_dt_s,
                cell_size_m,
                spec,
                cache_key,
                python_script,
            )
        }
    }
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
    e1: [f64; 3],
    e2: [f64; 3],
}

fn compute_transverse_basis(frame: &[f64], layout: SpatialLayout, roi: SpatialRoi) -> TransverseBasis {
    let mut sum = [0.0f64; 3];
    let mut count = 0usize;
    if layout.nc >= 3 {
        for ix in roi.x0..roi.x1 {
            for iy in roi.y0..roi.y1 {
                for iz in roi.z0..roi.z1 {
                    let base = ((ix * layout.ny + iy) * layout.nz + iz) * layout.nc;
                    if base + 2 < frame.len() {
                        sum[0] += frame[base];
                        sum[1] += frame[base + 1];
                        sum[2] += frame[base + 2];
                        count += 1;
                    }
                }
            }
        }
    }
    let m0 = if count > 0 {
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
    TransverseBasis { e1, e2 }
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
                let base = ((gx * layout.ny + gy) * layout.nz + iz) * layout.nc;
                if layout.nc >= 3 && base + 2 < frame.len() {
                    let v = [frame[base], frame[base + 1], frame[base + 2]];
                    match component {
                        TrajectoryComponent::Mx => acc1 += v[0],
                        TrajectoryComponent::My => acc1 += v[1],
                        TrajectoryComponent::Mz => acc1 += v[2],
                        TrajectoryComponent::Transverse => {
                            acc1 += dot3(v, basis.e1);
                            acc2 += dot3(v, basis.e2);
                        }
                    }
                } else if base < frame.len() {
                    acc1 += frame[base];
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

fn build_window(kind: TrajectoryWindow, n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![1.0; n];
    }
    let denom = (n - 1) as f64;
    match kind {
        TrajectoryWindow::Rect => vec![1.0; n],
        TrajectoryWindow::Hann => (0..n)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos()))
            .collect(),
        TrajectoryWindow::BlackmanHarris => (0..n)
            .map(|i| {
                let a = 2.0 * PI * i as f64 / denom;
                0.35875 - 0.48829 * a.cos() + 0.14128 * (2.0 * a).cos() - 0.01168 * (3.0 * a).cos()
            })
            .collect(),
        TrajectoryWindow::Kaiser => {
            let denom_i0 = bessel_i0(KAISER_BETA);
            (0..n)
                .map(|i| {
                    let r = 2.0 * (i as f64) / denom - 1.0;
                    let arg = KAISER_BETA * (1.0 - r * r).max(0.0).sqrt();
                    bessel_i0(arg) / denom_i0
                })
                .collect()
        }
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

fn apply_baseline_1d(trace: &mut [f64], baseline: TrajectoryBaseline) {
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
    }
}

// ----------------------------------------------------------------------------
// Operation 1: Temporal FFT (PSD + chi'/chi'' + Peaks + 2D Spatial Mode Slice)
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
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let nx = roi.nx();
    let ny = roi.ny();
    let n_xy = nx * ny;
    let inv_xy = 1.0 / (n_xy.max(1) as f64);

    // Pass 1: spatially-averaged trace over ROI (O(Nt) RAM).
    let mut trace1 = Vec::with_capacity(n_t);
    let mut trace2 = matches!(spec.component, TrajectoryComponent::Transverse)
        .then(|| Vec::with_capacity(n_t));

    for step in 0..n_t {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        let (p1, p2) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
        trace1.push(p1.iter().sum::<f64>() * inv_xy);
        if let (Some(t2), Some(s2)) = (trace2.as_mut(), p2) {
            t2.push(s2.iter().sum::<f64>() * inv_xy);
        }
    }

    apply_baseline_1d(&mut trace1, spec.baseline);
    if let Some(t2) = trace2.as_mut() {
        apply_baseline_1d(t2, spec.baseline);
    }

    let window = build_window(spec.window, n_t);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let w_sum = window.iter().sum::<f64>().max(1.0e-30);
    let n_fft = n_t * spec.zero_pad_factor as usize;
    let df_hz = 1.0 / (n_fft as f64 * dt_s);
    let n_freq = n_fft / 2 + 1;
    let has_nyquist = n_fft % 2 == 0;

    let mut frequencies_hz = Vec::with_capacity(n_freq);
    let mut psd = Vec::with_capacity(n_freq);
    let mut power_spectrum = Vec::with_capacity(n_freq);
    let mut amplitude_spectrum = Vec::with_capacity(n_freq);
    let mut chi_real = Vec::with_capacity(n_freq);
    let mut chi_imag = Vec::with_capacity(n_freq);

    if let Some(t2) = trace2.as_ref() {
        // Right-handed complex transverse signal z(t) = (dm·e1) + i*(dm·e2) perpendicular to m0.
        let spec_z = fft_1d_complex_forward_padded(&trace1, t2, &window, n_fft);
        for k in 0..n_freq {
            frequencies_hz.push(k as f64 * df_hz);
            let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
            let one_sided = if is_edge { 1.0 } else { 2.0 };
            let neg_idx = (n_fft - k) % n_fft;
            let p_sq = if is_edge {
                spec_z[k].norm_sqr()
            } else {
                spec_z[k].norm_sqr() + spec_z[neg_idx].norm_sqr()
            };
            // Exact one-sided total transverse PSD [1/Hz] = dt * (|Z[k]|^2 + |Z[N-k]|^2) / sum(w^2)
            let p_hz = dt_s * p_sq / w_power;
            psd.push(p_hz);
            power_spectrum.push(p_hz * df_hz);
            amplitude_spectrum.push(p_sq.sqrt() / w_sum);
            // Primary tangent uncalibrated Fourier magnetization m_tilde(f) under exp(+i*omega*t):
            let x1 = (spec_z[k] + spec_z[neg_idx].conj()) * 0.5;
            chi_real.push(x1.re * (one_sided / w_sum));
            chi_imag.push(-x1.im * (one_sided / w_sum));
        }
    } else {
        let spec1 = fft_1d_forward_padded(&trace1, &window, n_fft);
        for k in 0..n_freq {
            frequencies_hz.push(k as f64 * df_hz);
            let is_edge = k == 0 || (has_nyquist && k == n_freq - 1);
            let one_sided = if is_edge { 1.0 } else { 2.0 };
            let p_sq = spec1[k].norm_sqr();
            // Exact one-sided PSD [1/Hz] = s_k * dt * |X_k|^2 / sum(w^2)
            let p_hz = one_sided * dt_s * p_sq / w_power;
            psd.push(p_hz);
            power_spectrum.push(p_hz * df_hz);
            amplitude_spectrum.push(one_sided * p_sq.sqrt() / w_sum);
            // Uncalibrated Fourier magnetization spectrum m_tilde(f) under exp(+i*omega*t):
            chi_real.push(spec1[k].re * (one_sided / w_sum));
            chi_imag.push(-spec1[k].im * (one_sided / w_sum));
        }
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let focus_freq_hz = spec
        .focus_frequency_hz
        .filter(|&f| f.is_finite() && f >= 0.0)
        .unwrap_or_else(|| peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0));

    // Pass 2 (streaming O(Nx * Ny) memory!): exact windowed DFT at focus_freq_hz
    // to extract 2D spatial mode amplitude & phase without ever holding [Nt, Nx, Ny] in RAM.
    let (base_p0, _) = extract_roi_2d_scalar(first_frame, layout, roi, spec.component, basis);
    let mut dft_accum = vec![Complex::new(0.0f64, 0.0f64); n_xy];
    let mut mean_accum = vec![0.0f64; n_xy];
    let mut window_dft = Complex::new(0.0f64, 0.0f64);

    for step in 0..n_t {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        let (p1, _) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
        let angle = -2.0 * PI * focus_freq_hz * (step as f64 * dt_s);
        let phase_factor = Complex::new(angle.cos(), angle.sin()) * window[step];
        window_dft += phase_factor;

        for idx in 0..n_xy {
            let val = match spec.baseline {
                TrajectoryBaseline::Initial => p1[idx] - base_p0[idx],
                TrajectoryBaseline::Mean => {
                    mean_accum[idx] += p1[idx];
                    p1[idx]
                }
                TrajectoryBaseline::Raw => p1[idx],
            };
            dft_accum[idx] += phase_factor * val;
        }
    }

    if spec.baseline == TrajectoryBaseline::Mean {
        let inv_nt = 1.0 / (n_t as f64);
        for idx in 0..n_xy {
            dft_accum[idx] -= window_dft * (mean_accum[idx] * inv_nt);
        }
    }

    let amp_scale = 2.0 / w_sum;
    let mut amplitude = Vec::with_capacity(n_xy);
    let mut phase = Vec::with_capacity(n_xy);
    for c in dft_accum {
        let scaled = c * amp_scale;
        amplitude.push(scaled.norm());
        phase.push(scaled.im.atan2(scaled.re));
    }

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
        mode_slice_2d: Some(TrajectoryModeSlice2D {
            amplitude,
            phase,
            nx,
            ny,
            focus_frequency_hz: focus_freq_hz,
        }),
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(dt_s),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: Some(amplitude_spectrum),
        power_spectrum: Some(power_spectrum),
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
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

fn fft2d_forward_shifted(
    grid_yx: &[f64],
    nx: usize,
    ny: usize,
    planner: &mut FftPlanner<f64>,
) -> Vec<Complex<f64>> {
    // Input is row-major [iy * nx + ix].
    let fft_x = planner.plan_fft_forward(nx);
    let fft_y = planner.plan_fft_forward(ny);
    let mut data: Vec<Complex<f64>> = grid_yx.iter().map(|&v| Complex::new(v, 0.0)).collect();

    // FFT along x for every row y.
    if nx > 1 {
        for iy in 0..ny {
            let row = &mut data[iy * nx..(iy + 1) * nx];
            fft_x.process(row);
        }
    }
    // FFT along y for every col x.
    if ny > 1 {
        let mut col = vec![Complex::new(0.0, 0.0); ny];
        for ix in 0..nx {
            for iy in 0..ny {
                col[iy] = data[iy * nx + ix];
            }
            fft_y.process(&mut col);
            for iy in 0..ny {
                data[iy * nx + ix] = col[iy];
            }
        }
    }

    // Return fftshifted in [ikx * ny + iky] order (k1 = kx, k2 = ky).
    let half_x = (nx / 2) as isize;
    let half_y = (ny / 2) as isize;
    let mut shifted = vec![Complex::new(0.0, 0.0); nx * ny];
    for ikx in 0..nx {
        let sx = ikx as isize - half_x;
        let bx = if sx >= 0 { sx as usize } else { (sx + nx as isize) as usize };
        for iky in 0..ny {
            let sy = iky as isize - half_y;
            let by = if sy >= 0 { sy as usize } else { (sy + ny as isize) as usize };
            shifted[ikx * ny + iky] = data[by * nx + bx];
        }
    }
    shifted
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
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let nx = roi.nx();
    let ny = roi.ny();
    let angle_deg = spec.axis_angle_deg.unwrap_or(0.0);
    let theta = angle_deg.to_radians();
    let cos_t = theta.cos();
    let sin_t = theta.sin();

    // Determine propagation mode: pure X (0 deg), pure Y (90 deg), or arbitrary ray in 2D k-space.
    let use_pure_x = ny == 1 || sin_t.abs() < 1.0e-5;
    let use_pure_y = !use_pure_x && nx > 1 && ny > 1 && cos_t.abs() < 1.0e-5;

    let (base_p0, _) = extract_roi_2d_scalar(first_frame, layout, roi, spec.component, basis);

    let (k_axis_rad_per_m, mut k_time_series): (Vec<f64>, Vec<Vec<Complex<f64>>>) = if use_pure_x {
        let n_k = nx;
        let k_axis = fftshift_k_axis(n_k, cell_size_m[0]);
        let mut planner = FftPlanner::<f64>::new();
        let fft_x = planner.plan_fft_forward(n_k);
        let mut series = vec![vec![Complex::new(0.0, 0.0); n_t]; n_k];
        let mut buf = vec![Complex::new(0.0, 0.0); n_k];
        let inv_ny = 1.0 / (ny as f64);

        for step in 0..n_t {
            let frame_owned;
            let frame_ref = if step == 0 {
                first_frame
            } else {
                frame_owned = provider.read_frame(t_idx_start + step)?;
                &frame_owned
            };
            let (p1, _) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
            for ix in 0..nx {
                let mut sum = 0.0f64;
                for iy in 0..ny {
                    let idx = iy * nx + ix;
                    let v = if spec.baseline == TrajectoryBaseline::Initial {
                        p1[idx] - base_p0[idx]
                    } else {
                        p1[idx]
                    };
                    sum += v;
                }
                buf[ix] = Complex::new(sum * inv_ny, 0.0);
            }
            if n_k > 1 {
                fft_x.process(&mut buf);
            }
            let shifted = fftshift_1d_slice(&buf);
            for ik in 0..n_k {
                series[ik][step] = shifted[ik];
            }
        }
        (k_axis, series)
    } else if use_pure_y {
        let n_k = ny;
        let k_axis = fftshift_k_axis(n_k, cell_size_m[1]);
        let mut planner = FftPlanner::<f64>::new();
        let fft_y = planner.plan_fft_forward(n_k);
        let mut series = vec![vec![Complex::new(0.0, 0.0); n_t]; n_k];
        let mut buf = vec![Complex::new(0.0, 0.0); n_k];
        let inv_nx = 1.0 / (nx as f64);

        for step in 0..n_t {
            let frame_owned;
            let frame_ref = if step == 0 {
                first_frame
            } else {
                frame_owned = provider.read_frame(t_idx_start + step)?;
                &frame_owned
            };
            let (p1, _) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
            for iy in 0..ny {
                let mut sum = 0.0f64;
                for ix in 0..nx {
                    let idx = iy * nx + ix;
                    let v = if spec.baseline == TrajectoryBaseline::Initial {
                        p1[idx] - base_p0[idx]
                    } else {
                        p1[idx]
                    };
                    sum += v;
                }
                buf[iy] = Complex::new(sum * inv_nx, 0.0);
            }
            if n_k > 1 {
                fft_y.process(&mut buf);
            }
            let shifted = fftshift_1d_slice(&buf);
            for ik in 0..n_k {
                series[ik][step] = shifted[ik];
            }
        }
        (k_axis, series)
    } else {
        // Arbitrary propagation angle theta_k: sample along ray k*(cos(theta), sin(theta)) in 2D k-space.
        let kx_axis = fftshift_k_axis(nx, cell_size_m[0]);
        let ky_axis = fftshift_k_axis(ny, cell_size_m[1]);
        let kx_max = PI / cell_size_m[0];
        let ky_max = PI / cell_size_m[1];
        let k_ray_max = (kx_max / cos_t.abs().max(1.0e-6)).min(ky_max / sin_t.abs().max(1.0e-6));
        let n_k = nx.max(ny);
        let k_axis: Vec<f64> = (0..n_k)
            .map(|i| {
                if n_k <= 1 {
                    0.0
                } else {
                    -k_ray_max + 2.0 * k_ray_max * (i as f64) / ((n_k - 1) as f64)
                }
            })
            .collect();
        let mut planner = FftPlanner::<f64>::new();
        let mut series = vec![vec![Complex::new(0.0, 0.0); n_t]; n_k];
        let mut grid_buf = vec![0.0f64; nx * ny];
        let dkx = if nx > 1 { kx_axis[1] - kx_axis[0] } else { 1.0 };
        let dky = if ny > 1 { ky_axis[1] - ky_axis[0] } else { 1.0 };

        for step in 0..n_t {
            let frame_owned;
            let frame_ref = if step == 0 {
                first_frame
            } else {
                frame_owned = provider.read_frame(t_idx_start + step)?;
                &frame_owned
            };
            let (p1, _) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
            for idx in 0..(nx * ny) {
                grid_buf[idx] = if spec.baseline == TrajectoryBaseline::Initial {
                    p1[idx] - base_p0[idx]
                } else {
                    p1[idx]
                };
            }
            let k2d = fft2d_forward_shifted(&grid_buf, nx, ny, &mut planner);
            for (ik, &k_val) in k_axis.iter().enumerate() {
                let kx = k_val * cos_t;
                let ky = k_val * sin_t;
                let ix = (((kx - kx_axis[0]) / dkx).round() as isize)
                    .clamp(0, (nx - 1) as isize) as usize;
                let iy = (((ky - ky_axis[0]) / dky).round() as isize)
                    .clamp(0, (ny - 1) as isize) as usize;
                series[ik][step] = k2d[ix * ny + iy];
            }
        }
        (k_axis, series)
    };

    // Apply temporal mean baseline in k-space (linear!) if requested.
    if spec.baseline == TrajectoryBaseline::Mean {
        let inv_nt = 1.0 / (n_t as f64);
        for col in &mut k_time_series {
            let mean = col.iter().copied().fold(Complex::new(0.0, 0.0), |a, b| a + b) * inv_nt;
            for v in col.iter_mut() {
                *v -= mean;
            }
        }
    }

    // Temporal inverse FFT (exp(+i*omega*t)) so right-propagating cos(k0*x - w0*t) peaks at (+k0, +f0)!
    let n_k = k_axis_rad_per_m.len();
    let window = build_window(spec.window, n_t);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let n_fft = n_t * spec.zero_pad_factor as usize;
    let df_hz = 1.0 / (n_fft as f64 * dt_s);
    let n_freq = n_fft / 2 + 1;
    let frequencies_hz: Vec<f64> = (0..n_freq).map(|i| i as f64 * df_hz).collect();

    let mut planner = FftPlanner::<f64>::new();
    let ifft_t = planner.plan_fft_inverse(n_fft);
    let mut heatmap = vec![0.0f64; n_freq * n_k];
    let mut psd = vec![0.0f64; n_freq];
    let norm_base = dt_s / (((n_k * n_k) as f64) * w_power).max(1.0e-30);
    let has_nyquist = n_fft % 2 == 0;

    let mut t_buf = vec![Complex::new(0.0, 0.0); n_fft];
    for ik in 0..n_k {
        for v in &mut t_buf {
            *v = Complex::new(0.0, 0.0);
        }
        for step in 0..n_t {
            t_buf[step] = k_time_series[ik][step] * window[step];
        }
        ifft_t.process(&mut t_buf);
        for f_idx in 0..n_freq {
            let one_sided = if f_idx == 0 || (has_nyquist && f_idx == n_freq - 1) {
                1.0
            } else {
                2.0
            };
            let p = one_sided * t_buf[f_idx].norm_sqr() * norm_base;
            heatmap[f_idx * n_k + ik] = p;
            psd[f_idx] += p / (n_k.max(1) as f64);
        }
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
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
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(dt_s),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
    })
}

// ----------------------------------------------------------------------------
// Operation 3: 3D Space-Time FFT -> S(kx, ky, f), Ridge Surface f(kx, ky) & IFC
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
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let nx = roi.nx();
    let ny = roi.ny();
    let full_kx = fftshift_k_axis(nx, cell_size_m[0]);
    let full_ky = fftshift_k_axis(ny, cell_size_m[1]);

    // Keep centered k-window bounded to <= 64x64 for crisp JSON & fast temporal FFTs.
    let (kx_start, nkx) = centered_subrange(nx, MAX_DISPERSION_3D_K_SIDE);
    let (ky_start, nky) = centered_subrange(ny, MAX_DISPERSION_3D_K_SIDE);
    let k_axis_rad_per_m = full_kx[kx_start..kx_start + nkx].to_vec();
    let k2_axis_rad_per_m = full_ky[ky_start..ky_start + nky].to_vec();

    let (base_p0, _) = extract_roi_2d_scalar(first_frame, layout, roi, spec.component, basis);
    let mut k_vol = vec![vec![Complex::new(0.0, 0.0); n_t]; nkx * nky];
    let mut grid_buf = vec![0.0f64; nx * ny];
    let mut planner = FftPlanner::<f64>::new();

    for step in 0..n_t {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        let (p1, _) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
        for idx in 0..(nx * ny) {
            grid_buf[idx] = if spec.baseline == TrajectoryBaseline::Initial {
                p1[idx] - base_p0[idx]
            } else {
                p1[idx]
            };
        }
        let k2d = fft2d_forward_shifted(&grid_buf, nx, ny, &mut planner);
        for ix in 0..nkx {
            let src_x = kx_start + ix;
            for iy in 0..nky {
                let src_y = ky_start + iy;
                k_vol[ix * nky + iy][step] = k2d[src_x * ny + src_y];
            }
        }
    }

    if spec.baseline == TrajectoryBaseline::Mean {
        let inv_nt = 1.0 / (n_t as f64);
        for col in &mut k_vol {
            let mean = col.iter().copied().fold(Complex::new(0.0, 0.0), |a, b| a + b) * inv_nt;
            for v in col.iter_mut() {
                *v -= mean;
            }
        }
    }

    let window = build_window(spec.window, n_t);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let n_fft = n_t * spec.zero_pad_factor as usize;
    let df_hz = 1.0 / (n_fft as f64 * dt_s);
    let n_freq = n_fft / 2 + 1;
    let frequencies_hz: Vec<f64> = (0..n_freq).map(|i| i as f64 * df_hz).collect();

    let ifft_t = planner.plan_fft_inverse(n_fft);
    let mut psd = vec![0.0f64; n_freq];
    let mut ridge_freq_hz = vec![0.0f64; nkx * nky];
    let mut spectra_power = vec![vec![0.0f64; n_freq]; nkx * nky];
    let norm_base = dt_s / (((nx * ny) as f64).powi(2) * w_power).max(1.0e-30);
    let has_nyquist = n_fft % 2 == 0;

    let mut t_buf = vec![Complex::new(0.0, 0.0); n_fft];
    for cell in 0..(nkx * nky) {
        for v in &mut t_buf {
            *v = Complex::new(0.0, 0.0);
        }
        for step in 0..n_t {
            t_buf[step] = k_vol[cell][step] * window[step];
        }
        ifft_t.process(&mut t_buf);

        let mut best_f_idx = if n_freq > 1 { 1 } else { 0 };
        let mut best_p = -1.0f64;
        for f_idx in 0..n_freq {
            let one_sided = if f_idx == 0 || (has_nyquist && f_idx == n_freq - 1) {
                1.0
            } else {
                2.0
            };
            let p = one_sided * t_buf[f_idx].norm_sqr() * norm_base;
            spectra_power[cell][f_idx] = p;
            psd[f_idx] += p / ((nkx * nky).max(1) as f64);
            if (f_idx > 0 || n_freq == 1) && p > best_p {
                best_p = p;
                best_f_idx = f_idx;
            }
        }
        // Parabolic sub-bin ridge refinement.
        let refined_freq = if best_f_idx > 0 && best_f_idx + 1 < n_freq {
            let yl = spectra_power[cell][best_f_idx - 1];
            let yc = spectra_power[cell][best_f_idx];
            let yr = spectra_power[cell][best_f_idx + 1];
            let denom = yl - 2.0 * yc + yr;
            let delta = if denom.abs() > 1.0e-30 {
                (0.5 * (yl - yr) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            (frequencies_hz[best_f_idx] + delta * df_hz).max(0.0)
        } else {
            frequencies_hz[best_f_idx]
        };
        ridge_freq_hz[cell] = refined_freq;
    }

    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let focus_freq_hz = spec
        .focus_frequency_hz
        .filter(|&f| f.is_finite() && f >= 0.0)
        .unwrap_or_else(|| peaks.first().map(|p| p.frequency_hz).unwrap_or(0.0));
    let focus_bin = ((focus_freq_hz / df_hz).round() as isize).clamp(0, (n_freq - 1) as isize) as usize;
    let ifc_slice: Vec<f64> = spectra_power.iter().map(|s| s[focus_bin]).collect();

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
        stft_times_s: Vec::new(),
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(dt_s),
        n_fft: Some(n_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
    })
}

fn centered_subrange(total: usize, max_len: usize) -> (usize, usize) {
    if total <= max_len {
        (0, total)
    } else {
        let start = (total - max_len) / 2;
        (start, max_len)
    }
}

// ----------------------------------------------------------------------------
// Operation 4: STFT Spectrogram P(t, f)
// ----------------------------------------------------------------------------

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
    dt_s: f64,
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    let n_xy = roi.nx() * roi.ny();
    let inv_xy = 1.0 / (n_xy.max(1) as f64);
    let mut trace = Vec::with_capacity(n_t);
    let mut trace2 = matches!(spec.component, TrajectoryComponent::Transverse)
        .then(|| Vec::with_capacity(n_t));
    for step in 0..n_t {
        let frame_owned;
        let frame_ref = if step == 0 {
            first_frame
        } else {
            frame_owned = provider.read_frame(t_idx_start + step)?;
            &frame_owned
        };
        let (p1, p2) = extract_roi_2d_scalar(frame_ref, layout, roi, spec.component, basis);
        trace.push(p1.iter().sum::<f64>() * inv_xy);
        if let (Some(t2), Some(s2)) = (trace2.as_mut(), p2) {
            t2.push(s2.iter().sum::<f64>() * inv_xy);
        }
    }
    apply_baseline_1d(&mut trace, spec.baseline);
    if let Some(t2) = trace2.as_mut() {
        apply_baseline_1d(t2, spec.baseline);
    }

    let seg_len = spec
        .stft_window_samples
        .unwrap_or_else(|| (n_t / 4).clamp(8, 128))
        .clamp(4, n_t);
    let hop = spec
        .stft_hop_samples
        .unwrap_or_else(|| (seg_len / 4).max(1))
        .max(1);
    let window = build_window(spec.window, seg_len);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let seg_fft = seg_len * spec.zero_pad_factor as usize;
    let df_hz = 1.0 / (seg_fft as f64 * dt_s);
    let n_freq = seg_fft / 2 + 1;
    let has_nyquist = seg_fft % 2 == 0;
    let frequencies_hz: Vec<f64> = (0..n_freq).map(|i| i as f64 * df_hz).collect();

    let mut starts = Vec::new();
    let mut pos = 0usize;
    while pos + seg_len <= n_t {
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
        let center_t = times[t_idx_start + start] + 0.5 * (seg_len as f64) * dt_s;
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
                let p = dt_s * p_sq / w_power;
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
                let p = one_sided * dt_s * spectrum[f_idx].norm_sqr() / w_power;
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
        stft_times_s,
        core_trajectory: None,
        python_script,
        persisted_artifact_path: None,
        dt_s_effective: Some(dt_s),
        n_fft: Some(seg_fft),
        psd_unit: Some("1/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("magnetization_fft_uncalibrated".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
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
    dt_s: f64,
    cell_size_m: [f64; 3],
    spec: &TrajectoryPipelineSpec,
    cache_key: &str,
    python_script: String,
) -> Result<TrajectoryPostprocessResult, ApiError> {
    if layout.nc < 3 {
        return Err(ApiError::bad_request(
            "core_tracking requires a 3-component vector magnetization trajectory",
        ));
    }
    let nx = roi.nx();
    let ny = roi.ny();
    let nz = roi.nz().max(1);
    let inv_nz = 1.0 / (nz as f64);

    let mut t_s = Vec::with_capacity(n_t);
    let mut x_m = Vec::with_capacity(n_t);
    let mut y_m = Vec::with_capacity(n_t);
    let mut topological_charge = Vec::with_capacity(n_t);
    let mut spins = vec![[0.0f64; 3]; nx * ny];

    for step in 0..n_t {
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
                for iz in roi.z0..roi.z1 {
                    let base = ((gx * layout.ny + gy) * layout.nz + iz) * layout.nc;
                    if base + 2 < frame_ref.len() {
                        acc[0] += frame_ref[base];
                        acc[1] += frame_ref[base + 1];
                        acc[2] += frame_ref[base + 2];
                    }
                }
                acc[0] *= inv_nz;
                acc[1] *= inv_nz;
                acc[2] *= inv_nz;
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

    // Gyrotropic orbit FFT on (x(t) - <x>, y(t) - <y>).
    let mut dx_trace = x_m.clone();
    let mut dy_trace = y_m.clone();
    apply_baseline_1d(&mut dx_trace, TrajectoryBaseline::Mean);
    apply_baseline_1d(&mut dy_trace, TrajectoryBaseline::Mean);
    let window = build_window(spec.window, n_t);
    let w_power = window.iter().map(|w| w * w).sum::<f64>().max(1.0e-30);
    let n_fft = n_t * spec.zero_pad_factor as usize;
    let df_hz = 1.0 / (n_fft as f64 * dt_s);
    let n_freq = n_fft / 2 + 1;
    let sx = fft_1d_forward_padded(&dx_trace, &window, n_fft);
    let sy = fft_1d_forward_padded(&dy_trace, &window, n_fft);

    let mut frequencies_hz = Vec::with_capacity(n_freq);
    let mut psd = Vec::with_capacity(n_freq);
    for k in 0..n_freq {
        frequencies_hz.push(k as f64 * df_hz);
        let one_sided = if k == 0 || (n_fft % 2 == 0 && k == n_freq - 1) {
            1.0
        } else {
            2.0
        };
        psd.push(one_sided * dt_s * (sx[k].norm_sqr() + sy[k].norm_sqr()) / w_power);
    }
    let peaks = detect_spectral_peaks(&frequencies_hz, &psd);
    let gyrotropic_frequency_hz = peaks.first().map(|p| p.frequency_hz);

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
        dt_s_effective: Some(dt_s),
        n_fft: Some(n_fft),
        psd_unit: Some("m^2/Hz".to_string()),
        amplitude_spectrum: None,
        power_spectrum: None,
        spectrum_quantity: Some("core_orbit_psd".to_string()),
        time_sampling_method: Some("uniform_measured".to_string()),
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
    dt_s: f64,
    cell_size_m: [f64; 3],
    t_start_s: f64,
    t_end_s: f64,
) -> String {
    let escaped_path = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let loader_block = match format {
        TrajectoryFormat::Hdf5 => format!(
            "import h5py\nwith h5py.File(PATH, \"r\") as f:\n    data = np.asarray(f[\"{array_name}\"], dtype=np.float64)\n    time_s = np.asarray(f[\"time_s\"], dtype=np.float64) if \"time_s\" in f else np.arange(data.shape[0]) * DT_S"
        ),
        TrajectoryFormat::ZarrZip => format!(
            "import zarr\nstore = zarr.ZipStore(PATH, mode=\"r\")\nroot = zarr.open(store, mode=\"r\")\ndata = np.asarray(root[\"{array_name}\"], dtype=np.float64)\ntime_s = np.asarray(root[\"time_s\"], dtype=np.float64) if \"time_s\" in root else np.arange(data.shape[0]) * DT_S"
        ),
        TrajectoryFormat::ZarrV2 | TrajectoryFormat::ZarrV3 => format!(
            "import zarr\nroot = zarr.open(PATH, mode=\"r\")\ndata = np.asarray(root[\"{array_name}\"], dtype=np.float64)\ntime_s = np.asarray(root[\"time_s\"], dtype=np.float64) if \"time_s\" in root else np.arange(data.shape[0]) * DT_S"
        ),
    };

    let comp_expr = match spec.component {
        TrajectoryComponent::Mx => "sig = roi[..., 0]",
        TrajectoryComponent::My => "sig = roi[..., 1]",
        TrajectoryComponent::Mz => "sig = roi[..., 2]",
        TrajectoryComponent::Transverse => {
            "m0 = roi[0].mean(axis=tuple(range(roi[0].ndim - 1)))\nm0_norm = float(np.linalg.norm(m0))\nm0 = m0 / m0_norm if m0_norm > 1e-12 else np.array([0.0, 0.0, 1.0])\nref = np.array([0.0, 0.0, 1.0]) if abs(m0[2]) < 0.9 else np.array([1.0, 0.0, 0.0])\ne1 = np.cross(ref, m0); e1 /= max(float(np.linalg.norm(e1)), 1e-15)\ne2 = np.cross(m0, e1); e2 /= max(float(np.linalg.norm(e2)), 1e-15)\nsig = np.tensordot(roi, e1, axes=([-1], [0])) + 1j * np.tensordot(roi, e2, axes=([-1], [0]))"
        }
    };

    let baseline_expr = match spec.baseline {
        TrajectoryBaseline::Initial => "sig = sig - sig[0:1]",
        TrajectoryBaseline::Mean => "sig = sig - sig.mean(axis=0, keepdims=True)",
        TrajectoryBaseline::Raw => "# baseline: raw (no subtraction)",
    };

    let win_expr = match spec.window {
        TrajectoryWindow::Hann => "win = signal.windows.hann(n_t, sym=True)",
        TrajectoryWindow::BlackmanHarris => "win = signal.windows.blackmanharris(n_t, sym=True)",
        TrajectoryWindow::Kaiser => "win = signal.windows.kaiser(n_t, beta=6.0, sym=True)",
        TrajectoryWindow::Rect => "win = np.ones(n_t, dtype=np.float64)",
    };

    let is_complex = matches!(spec.component, TrajectoryComponent::Transverse);
    let op_block = match spec.operation {
        TrajectoryOperation::TemporalFft => {
            if is_complex {
                format!(
                    "trace = sig.mean(axis=tuple(range(1, sig.ndim)))\nn_fft = n_t * {pad}\ndf_hz = 1.0 / (n_fft * dt_eff)\nw_sum = max(float(np.sum(win)), 1e-30)\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nspec_c = np.fft.fft(trace * win, n=n_fft)\nn_freq = n_fft // 2 + 1\nfreq_hz = np.arange(n_freq, dtype=np.float64) * df_hz\np_sq = np.abs(spec_c[:n_freq]) ** 2\ninterior_end = n_freq - 1 if (n_fft % 2 == 0) else n_freq\np_sq[1:interior_end] += np.abs(spec_c[n_fft - np.arange(1, interior_end)]) ** 2\npsd = dt_eff * p_sq / w_sq  # [1/Hz]\npower = psd * df_hz         # [m^2]\namplitude = np.sqrt(p_sq) / w_sum",
                    pad = spec.zero_pad_factor
                )
            } else {
                format!(
                    "trace = sig.mean(axis=tuple(range(1, sig.ndim)))\nn_fft = n_t * {pad}\ndf_hz = 1.0 / (n_fft * dt_eff)\nw_sum = max(float(np.sum(win)), 1e-30)\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.fft.rfftfreq(n_fft, d=dt_eff)\nspec_c = np.fft.rfft(trace * win, n=n_fft)\none_sided = np.full(len(freq_hz), 2.0, dtype=np.float64)\none_sided[0] = 1.0\nif n_fft % 2 == 0:\n    one_sided[-1] = 1.0\npsd = one_sided * dt_eff * (np.abs(spec_c) ** 2) / w_sq  # [1/Hz]\npower = psd * df_hz                                      # [m^2]\namplitude = one_sided * np.abs(spec_c) / w_sum\nm_tilde_real = np.real(spec_c) * (one_sided / w_sum)\nm_tilde_imag = -np.imag(spec_c) * (one_sided / w_sum)",
                    pad = spec.zero_pad_factor
                )
            }
        }
        TrajectoryOperation::Dispersion1d => format!(
            "prof = sig.mean(axis=2) if sig.ndim >= 3 else sig\nn_fft = n_t * {pad}\nn_k = prof.shape[1]\nn_freq = n_fft // 2 + 1\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.arange(n_freq, dtype=np.float64) / (n_fft * dt_eff)\nk_rad_m = np.fft.fftshift(2.0 * np.pi * np.fft.fftfreq(n_k, d=CELL_SIZE_M[0]))\nk_t = np.fft.fftshift(np.fft.fft(prof, axis=1), axes=1)\nspec_kf = np.fft.ifft(k_t * win[:, None], n=n_fft, axis=0) * n_fft\none_sided = np.full((n_freq, 1), 2.0, dtype=np.float64)\none_sided[0, 0] = 1.0\nif n_fft % 2 == 0:\n    one_sided[-1, 0] = 1.0\ns_kf = one_sided * dt_eff * (np.abs(spec_kf[:n_freq]) ** 2) / max((n_k * n_k) * w_sq, 1e-30)",
            pad = spec.zero_pad_factor
        ),
        TrajectoryOperation::Dispersion3d => format!(
            "n_fft = n_t * {pad}\nnkx, nky = sig.shape[1], sig.shape[2]\nn_freq = n_fft // 2 + 1\nw_sq = max(float(np.sum(win ** 2)), 1e-30)\nfreq_hz = np.arange(n_freq, dtype=np.float64) / (n_fft * dt_eff)\nk2_t = np.fft.fftshift(np.fft.fft2(sig, axes=(1, 2)), axes=(1, 2))\nspec_kkf = np.fft.ifft(k2_t * win[:, None, None], n=n_fft, axis=0) * n_fft\none_sided = np.full((n_freq, 1, 1), 2.0, dtype=np.float64)\none_sided[0, 0, 0] = 1.0\nif n_fft % 2 == 0:\n    one_sided[-1, 0, 0] = 1.0\ns_kkf = one_sided * dt_eff * (np.abs(spec_kkf[:n_freq]) ** 2) / max(((nkx * nky) ** 2) * w_sq, 1e-30)\nridge_ghz = freq_hz[1 + np.argmax(s_kkf[1:], axis=0)] * 1e-9",
            pad = spec.zero_pad_factor
        ),
        TrajectoryOperation::Stft => {
            let win_arg = match spec.window {
                TrajectoryWindow::Rect => "\"boxcar\"",
                TrajectoryWindow::BlackmanHarris => "\"blackmanharris\"",
                TrajectoryWindow::Kaiser => "(\"kaiser\", 6.0)",
                TrajectoryWindow::Hann => "\"hann\"",
            };
            let nperseg_expr = match spec.stft_window_samples {
                Some(v) => format!("min({v}, n_t)"),
                None => "min(128, max(8, n_t // 4))".to_string(),
            };
            let hop_expr = match spec.stft_hop_samples {
                Some(v) => format!("max(1, {v})"),
                None => "max(1, seg_len // 4)".to_string(),
            };
            format!(
                "trace = sig.mean(axis=tuple(range(1, sig.ndim)))\nseg_len = {nperseg_expr}\nseg_hop = {hop_expr}\nseg_fft = seg_len * {pad}\nf_stft, t_stft, zxx = signal.stft(trace, fs=1.0 / dt_eff, window={win_arg}, nperseg=seg_len, noverlap=max(0, seg_len - seg_hop), nfft=seg_fft, detrend=False, boundary=None, padded=False, scaling=\"psd\", return_onesided={onesided})\none_sided = np.full((len(f_stft), 1), 2.0, dtype=np.float64)\none_sided[0, 0] = 1.0\nif seg_fft % 2 == 0:\n    one_sided[-1, 0] = 1.0\nstft_psd = (np.abs(zxx) ** 2) if {is_c} else one_sided * (np.abs(zxx) ** 2)",
                pad = spec.zero_pad_factor,
                onesided = if is_complex { "False" } else { "True" },
                is_c = if is_complex { "True" } else { "False" },
            )
        }
        TrajectoryOperation::CoreTracking => {
            "# Berg-Luscher topological charge Q(t) and core orbit (x_c, y_c)\ndef berg_luscher_q(m2d):\n    s00, s10, s11, s01 = m2d[:-1, :-1], m2d[1:, :-1], m2d[1:, 1:], m2d[:-1, 1:]\n    def tri(a, b, c):\n        num = np.einsum(\"ijk,ijk->ij\", a, np.cross(b, c))\n        den = 1.0 + np.einsum(\"ijk,ijk->ij\", a, b) + np.einsum(\"ijk,ijk->ij\", b, c) + np.einsum(\"ijk,ijk->ij\", c, a)\n        return np.arctan2(num, den) / (2.0 * np.pi)\n    return tri(s00, s10, s11) + tri(s00, s11, s01)\nqs = np.array([berg_luscher_q(frame).sum() for frame in roi])".to_string()
        }
    };

    let roi_box_py = match spec.roi_box {
        Some([x0, x1, y0, y1]) => format!("({x0}, {x1}, {y0}, {y1})"),
        None => "None".to_string(),
    };

    format!(
        r#"#!/usr/bin/env python3
"""Reproducible Fullmag trajectory postprocessing script."""
import numpy as np
from scipy import signal

PATH = "{escaped_path}"
DT_S = {dt_s:.6e}
CELL_SIZE_M = ({dx:.6e}, {dy:.6e}, {dz:.6e})
T_START_S = {t_start_s:.6e}
T_END_S = {t_end_s:.6e}
ROI_CROP_ABSORBER = {roi_crop}
ROI_BOX = {roi_box_py}

{loader_block}

mask = (time_s >= T_START_S - 1e-18) & (time_s <= T_END_S + 1e-18)
t_win = time_s[mask]
if len(t_win) >= 2:
    _dts = np.diff(t_win)
    if not np.all(np.isfinite(_dts)) or np.any(_dts <= 0.0):
        raise ValueError("trajectory time_s axis must be strictly increasing and finite")
    dt_eff = float(np.mean(_dts))
else:
    dt_eff = DT_S
roi = data[mask]
if roi.ndim == 5:
    roi = roi.mean(axis=3)  # average over thickness Nz
if ROI_BOX is not None and roi.ndim >= 4:
    x0, x1, y0, y1 = ROI_BOX
    roi = roi[:, x0:x1, y0:y1, :]
elif ROI_CROP_ABSORBER and roi.ndim >= 4:
    mx = max(1, roi.shape[1] // 8) if roi.shape[1] >= 8 else 0
    my = max(1, roi.shape[2] // 8) if roi.shape[2] >= 8 else 0
    roi = roi[:, mx:roi.shape[1]-mx, my:roi.shape[2]-my, :]

n_t = roi.shape[0]
{comp_expr}
{baseline_expr}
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
            baseline: TrajectoryBaseline::Mean,
            roi_crop_absorber: false,
            roi_box: None,
            window: TrajectoryWindow::Hann,
            zero_pad_factor: 2,
            component: TrajectoryComponent::Mz,
            operation,
            axis_angle_deg: Some(0.0),
            focus_frequency_hz: None,
            persist_to_results: false,
            stft_window_samples: None,
            stft_hop_samples: None,
            absorber_margin_cells: None,
        }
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
}
