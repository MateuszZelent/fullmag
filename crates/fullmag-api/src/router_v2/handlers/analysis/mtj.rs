//! MTJ sweep analysis resources and spatial FFT binary FMVP endpoints.

use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::Value;

use crate::artifacts::sanitize_artifact_relative_path;
use crate::error::ApiError;
use crate::field_store::serialize_field_vector_binary_v2;
use crate::schemas::mtj::{
    MtjBiasCurrentSweepPointSchema, MtjBiasCurrentSweepResource, MtjIvSweepPointSchema,
    MtjIvSweepResource, MtjRfFrequencySweepResource, MtjSpatialFftMetadataResource,
    MtjSpatialFftPointSummary, MtjSpinDiodeSweepPointSchema, MtjSweepManifestSchema,
};
use crate::types::{AppState, CurrentLiveRequestContext, StageExecutionRecord, StageExecutionState};

const IV_SWEEP_POINTS_FILE: &str = "iv_sweep_points.json";
const BIAS_CURRENT_SWEEP_POINTS_FILE: &str = "bias_current_sweep_points.json";
const SPIN_DIODE_SWEEP_POINTS_FILE: &str = "spin_diode_sweep_points.json";
const MTJ_SWEEP_MANIFEST_FILE: &str = "mtj_sweep_manifest.v1.json";
const SPIN_DIODE_ZARR_STORE: &str = "spin_diode_sweep.zarr";
const SPATIAL_FFT_PREMATERIALIZED_FILE: &str = "spatial_fft_modes.fmvp";
const MTJ_SPATIAL_FFT_QUANTITY_ID: &str = "mtj_spatial_fft";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MtjSpatialFftQuery {
    #[serde(default)]
    pub point_index: Option<usize>,
    #[serde(default)]
    pub frequency_hz: Option<f64>,
    #[serde(default)]
    pub window_function: Option<String>,
    #[serde(default)]
    pub source_component: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemporalWindowKind {
    Hann,
    Rectangular,
}

impl TemporalWindowKind {
    fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        match raw.map(str::trim).filter(|value| !value.is_empty()) {
            None | Some("hann") => Ok(Self::Hann),
            Some("rectangular") | Some("rect") => Ok(Self::Rectangular),
            Some(other) => Err(ApiError::bad_request(format!(
                "unsupported spatial-fft window_function '{}'; expected 'hann' or 'rectangular'",
                other
            ))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Hann => "hann",
            Self::Rectangular => "rectangular",
        }
    }

    fn weight(self, index: usize, total: usize) -> f64 {
        match self {
            Self::Rectangular => 1.0,
            Self::Hann => {
                if total <= 1 {
                    1.0
                } else {
                    0.5 * (1.0 - (2.0 * PI * (index as f64) / ((total - 1) as f64)).cos())
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpatialFftSourceComponent {
    Mx,
    My,
    Mz,
    Amplitude,
}

impl SpatialFftSourceComponent {
    fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        match raw.map(str::trim).filter(|value| !value.is_empty()) {
            None | Some("mz") => Ok(Self::Mz),
            Some("mx") => Ok(Self::Mx),
            Some("my") => Ok(Self::My),
            Some("amplitude") => Ok(Self::Amplitude),
            Some(other) => Err(ApiError::bad_request(format!(
                "unsupported spatial-fft source_component '{}'; expected 'mx', 'my', 'mz', or 'amplitude'",
                other
            ))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Mx => "mx",
            Self::My => "my",
            Self::Mz => "mz",
            Self::Amplitude => "amplitude",
        }
    }

    fn project(self, m: [f64; 3]) -> f64 {
        match self {
            Self::Mx => m[0],
            Self::My => m[1],
            Self::Mz => m[2],
            Self::Amplitude => (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ZarrArrayMeta {
    shape: Vec<usize>,
    chunks: Vec<usize>,
    dtype: String,
    #[serde(default)]
    compressor: Value,
}

struct StageLookup {
    artifact_dir: PathBuf,
    request_context: CurrentLiveRequestContext,
    artifact_refs: Vec<String>,
    stage_index: Option<usize>,
    allow_flat_fallback: bool,
}

fn validate_stage_id(stage_id: &str) -> Result<(), ApiError> {
    let trimmed = stage_id.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request(format!(
            "invalid MTJ stage_id '{}'",
            stage_id
        )));
    }
    Ok(())
}

fn is_generic_stage_id(stage_id: &str) -> bool {
    matches!(stage_id, "0" | "stage_0" | "stage-000" | "default")
}

fn stage_record_matches(record: &StageExecutionRecord, idx: usize, stage_id: &str) -> bool {
    record.stage_id.as_deref() == Some(stage_id)
        || format!("stage_{idx}") == stage_id
        || format!("stage-{idx:03}") == stage_id
        || idx.to_string() == stage_id
}

fn match_stage_execution(
    stage_exec: &StageExecutionState,
    stage_id: &str,
) -> (Option<(usize, Vec<String>)>, bool) {
    let total_stages = stage_exec.stages.len();
    for (idx, record) in stage_exec.stages.iter().enumerate() {
        if stage_record_matches(record, idx, stage_id) {
            return (Some((idx, record.artifact_refs.clone())), total_stages <= 1);
        }
    }
    if total_stages <= 1 && is_generic_stage_id(stage_id) {
        let refs = stage_exec
            .stages
            .first()
            .map(|record| record.artifact_refs.clone())
            .unwrap_or_default();
        return (Some((0, refs)), true);
    }
    (None, false)
}

async fn begin_stage_lookup(state: &Arc<AppState>, stage_id: &str) -> Result<StageLookup, ApiError> {
    validate_stage_id(stage_id)?;
    let request_context = crate::capture_current_live_request_context(state).await?;
    let (artifact_dir, matched, allow_flat_fallback) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        let artifact_dir = crate::session::current_artifact_dir(snapshot)
            .ok_or_else(|| ApiError::not_found("no artifact directory for the active workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        match snapshot.stage_execution.as_ref() {
            Some(stage_exec) => {
                let (matched, allow_flat) = match_stage_execution(stage_exec, stage_id);
                (artifact_dir, matched, allow_flat)
            }
            None => (artifact_dir, None, true),
        }
    };
    let (stage_index, artifact_refs) = match matched {
        Some((idx, refs)) => (Some(idx), refs),
        None => (None, Vec::new()),
    };
    Ok(StageLookup {
        artifact_dir,
        request_context,
        artifact_refs,
        stage_index,
        allow_flat_fallback,
    })
}

fn candidate_stage_dirs(lookup: &StageLookup, stage_id: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let expected_root = lookup
        .artifact_dir
        .parent()
        .unwrap_or(&lookup.artifact_dir);
    for ref_path in &lookup.artifact_refs {
        let candidate = FsPath::new(ref_path);
        let full = if candidate.is_absolute() {
            if !candidate.starts_with(expected_root) {
                continue;
            }
            candidate.to_path_buf()
        } else if let Ok(rel) = sanitize_artifact_relative_path(ref_path) {
            lookup.artifact_dir.join(rel)
        } else {
            continue;
        };
        if full.is_dir() {
            dirs.push(full);
        } else if full.is_file() {
            if let Some(parent) = full.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
    }

    if let Some(idx) = lookup.stage_index {
        dirs.push(
            lookup
                .artifact_dir
                .join(format!("stage_{idx:04}_{stage_id}")),
        );
        dirs.push(
            lookup
                .artifact_dir
                .join("stages")
                .join(format!("stage_{idx:04}_{stage_id}")),
        );
    }
    dirs.push(lookup.artifact_dir.join("stages").join(stage_id));
    dirs.push(lookup.artifact_dir.join("mtj").join(stage_id));
    dirs.push(lookup.artifact_dir.join(stage_id));

    if is_generic_stage_id(stage_id) {
        for container in ["stages", "mtj"] {
            let parent = lookup.artifact_dir.join(container);
            if let Ok(entries) = std::fs::read_dir(&parent) {
                let subdirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect();
                if subdirs.len() == 1 {
                    dirs.extend(subdirs);
                }
            }
        }
    }

    if lookup.allow_flat_fallback {
        dirs.push(lookup.artifact_dir.clone());
    }
    dirs
}

fn find_stage_file(lookup: &StageLookup, stage_id: &str, filename: &str) -> Option<PathBuf> {
    candidate_stage_dirs(lookup, stage_id)
        .into_iter()
        .map(|dir| dir.join(filename))
        .find(|path| path.is_file())
}

fn find_stage_dir_entry(lookup: &StageLookup, stage_id: &str, dirname: &str) -> Option<PathBuf> {
    candidate_stage_dirs(lookup, stage_id)
        .into_iter()
        .map(|dir| dir.join(dirname))
        .find(|path| path.is_dir())
}

fn read_json_file<T: serde::de::DeserializeOwned>(path: &FsPath) -> Result<T, ApiError> {
    let raw = std::fs::read_to_string(path).map_err(|error| {
        ApiError::internal(format!(
            "failed to read MTJ artifact '{}': {}",
            path.display(),
            error
        ))
    })?;
    serde_json::from_str(&raw).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse MTJ artifact '{}': {}",
            path.display(),
            error
        ))
    })
}

fn read_optional_manifest(
    lookup: &StageLookup,
    stage_id: &str,
    preferred_dir: Option<&FsPath>,
) -> Result<Option<MtjSweepManifestSchema>, ApiError> {
    if let Some(dir) = preferred_dir {
        let local = dir.join(MTJ_SWEEP_MANIFEST_FILE);
        if local.is_file() {
            return read_json_file(&local).map(Some);
        }
    }
    match find_stage_file(lookup, stage_id, MTJ_SWEEP_MANIFEST_FILE) {
        Some(path) => read_json_file(&path).map(Some),
        None => Ok(None),
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/iv-sweep/{stage_id}",
    params(("stage_id" = String, Path, description = "Study stage identifier")),
    responses(
        (status = 200, body = MtjIvSweepResource),
        (status = 404, description = "MTJ I-V sweep artifact not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mtj_iv_sweep(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<MtjIvSweepResource>, ApiError> {
    let lookup = begin_stage_lookup(&state, &stage_id).await?;
    let points_path = find_stage_file(&lookup, &stage_id, IV_SWEEP_POINTS_FILE).ok_or_else(|| {
        ApiError::not_found(format!(
            "MTJ I-V sweep artifact '{}' not found for stage '{}'",
            IV_SWEEP_POINTS_FILE, stage_id
        ))
    })?;
    let manifest = read_optional_manifest(&lookup, &stage_id, points_path.parent())?;
    let points: Vec<MtjIvSweepPointSchema> = read_json_file(&points_path)?;
    crate::validate_current_live_request_context(&state, &lookup.request_context).await?;
    Ok(Json(MtjIvSweepResource {
        stage_id,
        manifest,
        points,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/bias-current-sweep/{stage_id}",
    params(("stage_id" = String, Path, description = "Study stage identifier")),
    responses(
        (status = 200, body = MtjBiasCurrentSweepResource),
        (status = 404, description = "MTJ bias-current sweep artifact not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mtj_bias_current_sweep(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<MtjBiasCurrentSweepResource>, ApiError> {
    let lookup = begin_stage_lookup(&state, &stage_id).await?;
    let points_path =
        find_stage_file(&lookup, &stage_id, BIAS_CURRENT_SWEEP_POINTS_FILE).ok_or_else(|| {
            ApiError::not_found(format!(
                "MTJ bias-current sweep artifact '{}' not found for stage '{}'",
                BIAS_CURRENT_SWEEP_POINTS_FILE, stage_id
            ))
        })?;
    let manifest = read_optional_manifest(&lookup, &stage_id, points_path.parent())?;
    let points: Vec<MtjBiasCurrentSweepPointSchema> = read_json_file(&points_path)?;
    crate::validate_current_live_request_context(&state, &lookup.request_context).await?;
    Ok(Json(MtjBiasCurrentSweepResource {
        stage_id,
        manifest,
        points,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/rf-frequency-sweep/{stage_id}",
    params(("stage_id" = String, Path, description = "Study stage identifier")),
    responses(
        (status = 200, body = MtjRfFrequencySweepResource),
        (status = 404, description = "MTJ RF spin-diode sweep artifact not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mtj_rf_frequency_sweep(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<MtjRfFrequencySweepResource>, ApiError> {
    let lookup = begin_stage_lookup(&state, &stage_id).await?;
    let points_path =
        find_stage_file(&lookup, &stage_id, SPIN_DIODE_SWEEP_POINTS_FILE).ok_or_else(|| {
            ApiError::not_found(format!(
                "MTJ RF spin-diode sweep artifact '{}' not found for stage '{}'",
                SPIN_DIODE_SWEEP_POINTS_FILE, stage_id
            ))
        })?;
    let manifest = read_optional_manifest(&lookup, &stage_id, points_path.parent())?;
    let points: Vec<MtjSpinDiodeSweepPointSchema> = read_json_file(&points_path)?;
    crate::validate_current_live_request_context(&state, &lookup.request_context).await?;
    Ok(Json(MtjRfFrequencySweepResource {
        stage_id,
        manifest,
        points,
    }))
}

fn validate_optional_frequency(frequency_hz: Option<f64>) -> Result<Option<f64>, ApiError> {
    if let Some(freq) = frequency_hz {
        if !freq.is_finite() || freq <= 0.0 {
            return Err(ApiError::bad_request(
                "spatial-fft frequency_hz query must be a positive finite scalar",
            ));
        }
    }
    Ok(frequency_hz)
}

fn read_zarr_f64_array(array_dir: &FsPath) -> Result<(Vec<usize>, Vec<f64>), ApiError> {
    let meta: ZarrArrayMeta = read_json_file(&array_dir.join(".zarray"))?;
    if !meta.compressor.is_null() {
        return Err(ApiError::internal(format!(
            "unsupported compressed Zarr array at '{}'",
            array_dir.display()
        )));
    }
    if meta.dtype != "<f8" && meta.dtype != "float64" {
        return Err(ApiError::internal(format!(
            "unsupported Zarr dtype '{}' at '{}' (expected '<f8')",
            meta.dtype,
            array_dir.display()
        )));
    }
    if meta.shape.is_empty() {
        return Err(ApiError::internal(format!(
            "Zarr array '{}' has empty shape",
            array_dir.display()
        )));
    }
    let total_elems: usize = meta.shape.iter().try_fold(1usize, |acc, &d| {
        acc.checked_mul(d)
    }).ok_or_else(|| {
        ApiError::internal(format!("Zarr array '{}' element count overflows", array_dir.display()))
    })?;

    if meta.chunks == meta.shape || meta.chunks.iter().zip(&meta.shape).all(|(&c, &s)| c >= s.max(1))
    {
        let chunk_key = vec!["0"; meta.shape.len()].join(".");
        let raw = std::fs::read(array_dir.join(&chunk_key)).map_err(|error| {
            ApiError::not_found(format!(
                "Zarr chunk '{}' not found under '{}': {}",
                chunk_key,
                array_dir.display(),
                error
            ))
        })?;
        let expected_bytes = total_elems * 8;
        if raw.len() != expected_bytes {
            return Err(ApiError::internal(format!(
                "Zarr chunk '{}' size mismatch: expected {} bytes, got {}",
                chunk_key,
                expected_bytes,
                raw.len()
            )));
        }
        let mut out = Vec::with_capacity(total_elems);
        for chunk in raw.chunks_exact(8) {
            out.push(f64::from_le_bytes(chunk.try_into().unwrap()));
        }
        return Ok((meta.shape, out));
    }

    // General multi-chunk Zarr v2 reader (C-order strides).
    let ndim = meta.shape.len();
    let chunk_counts: Vec<usize> = meta
        .shape
        .iter()
        .zip(&meta.chunks)
        .map(|(&s, &c)| s.div_ceil(c.max(1)))
        .collect();
    let mut out_strides = vec![1usize; ndim];
    for dim in (0..ndim.saturating_sub(1)).rev() {
        out_strides[dim] = out_strides[dim + 1] * meta.shape[dim + 1];
    }
    let chunk_elems: usize = meta.chunks.iter().product();
    let mut chunk_strides = vec![1usize; ndim];
    for dim in (0..ndim.saturating_sub(1)).rev() {
        chunk_strides[dim] = chunk_strides[dim + 1] * meta.chunks[dim + 1];
    }
    let mut out = vec![0.0_f64; total_elems];
    let total_chunks: usize = chunk_counts.iter().product();
    for flat_chunk_idx in 0..total_chunks {
        let mut rem = flat_chunk_idx;
        let mut chunk_coords = vec![0usize; ndim];
        for dim in (0..ndim).rev() {
            let count = chunk_counts[dim].max(1);
            chunk_coords[dim] = rem % count;
            rem /= count;
        }
        let chunk_key = chunk_coords
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let raw = std::fs::read(array_dir.join(&chunk_key)).map_err(|error| {
            ApiError::not_found(format!(
                "Zarr chunk '{}' not found under '{}': {}",
                chunk_key,
                array_dir.display(),
                error
            ))
        })?;
        if raw.len() != chunk_elems * 8 {
            return Err(ApiError::internal(format!(
                "Zarr chunk '{}' byte length mismatch: expected {}, got {}",
                chunk_key,
                chunk_elems * 8,
                raw.len()
            )));
        }
        for local_flat in 0..chunk_elems {
            let mut local_rem = local_flat;
            let mut global_idx = 0usize;
            let mut in_bounds = true;
            for dim in (0..ndim).rev() {
                let c_dim = meta.chunks[dim];
                let local_coord = local_rem % c_dim;
                local_rem /= c_dim;
                let global_coord = chunk_coords[dim] * c_dim + local_coord;
                if global_coord >= meta.shape[dim] {
                    in_bounds = false;
                    break;
                }
                global_idx += global_coord * out_strides[dim];
            }
            if in_bounds {
                let byte_offset = local_flat * 8;
                out[global_idx] =
                    f64::from_le_bytes(raw[byte_offset..byte_offset + 8].try_into().unwrap());
            }
        }
    }
    Ok((meta.shape, out))
}

fn collect_zarr_available_points(
    lookup: &StageLookup,
    stage_id: &str,
    zarr_dir: &FsPath,
) -> Result<Vec<MtjSpatialFftPointSummary>, ApiError> {
    let mut points = Vec::new();
    let mut seen = BTreeSet::new();

    if let Some(points_path) = zarr_dir
        .parent()
        .map(|parent| parent.join(SPIN_DIODE_SWEEP_POINTS_FILE))
        .filter(|path| path.is_file())
        .or_else(|| find_stage_file(lookup, stage_id, SPIN_DIODE_SWEEP_POINTS_FILE))
    {
        if let Ok(rows) = read_json_file::<Vec<MtjSpinDiodeSweepPointSchema>>(&points_path) {
            for row in rows {
                if let Some(group) = row.snapshot_zarr_group {
                    if zarr_dir.join(&group).is_dir() && seen.insert(row.point_index) {
                        points.push(MtjSpatialFftPointSummary {
                            point_index: row.point_index,
                            frequency_hz: row.frequency_hz,
                            rf_power_dbm: row.rf_power_dbm,
                            snapshot_zarr_group: group,
                        });
                    }
                }
            }
        }
    }

    let snapshots_dir = zarr_dir.join("snapshots");
    if snapshots_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&snapshots_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name_str) = name.to_str() else {
                    continue;
                };
                let Some(idx_str) = name_str.strip_prefix("pt_") else {
                    continue;
                };
                let Ok(point_index) = idx_str.parse::<usize>() else {
                    continue;
                };
                if !seen.insert(point_index) {
                    continue;
                }
                let attrs_path = entry.path().join(".zattrs");
                if !attrs_path.is_file() {
                    continue;
                }
                let attrs: Value = read_json_file(&attrs_path)?;
                let frequency_hz = attrs
                    .get("frequency_hz")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let rf_power_dbm = attrs
                    .get("rf_power_dbm")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                points.push(MtjSpatialFftPointSummary {
                    point_index,
                    frequency_hz,
                    rf_power_dbm,
                    snapshot_zarr_group: format!("snapshots/{name_str}"),
                });
            }
        }
    }

    points.sort_by_key(|item| item.point_index);
    Ok(points)
}

fn spatial_fft_binary_url(
    stage_id: &str,
    point_index: usize,
    frequency_hz: f64,
    window: TemporalWindowKind,
    component: SpatialFftSourceComponent,
) -> String {
    format!(
        "/v2/sessions/current/analysis/spatial-fft/{}/field.bin?point_index={}&frequency_hz={}&window_function={}&source_component={}",
        stage_id,
        point_index,
        frequency_hz,
        window.as_str(),
        component.as_str()
    )
}

struct PreparedSpatialFft {
    metadata: MtjSpatialFftMetadataResource,
    fmvp_bytes: Vec<u8>,
}

fn try_read_prematerialized_fmvp(
    lookup: &StageLookup,
    stage_id: &str,
    query: &MtjSpatialFftQuery,
    window: TemporalWindowKind,
    component: SpatialFftSourceComponent,
) -> Result<Option<PreparedSpatialFft>, ApiError> {
    let Some(fmvp_path) = find_stage_file(lookup, stage_id, SPATIAL_FFT_PREMATERIALIZED_FILE)
    else {
        return Ok(None);
    };
    if query.point_index.is_some_and(|idx| idx != 0)
        || query.frequency_hz.is_some()
        || query.window_function.is_some()
        || query.source_component.is_some()
    {
        return Ok(None);
    }
    let bytes = std::fs::read(&fmvp_path).map_err(|error| {
        ApiError::internal(format!(
            "failed to read pre-materialized spatial FFT artifact '{}': {}",
            fmvp_path.display(),
            error
        ))
    })?;
    if bytes.len() < 48 || &bytes[0..4] != b"FMVP" {
        return Err(ApiError::internal(format!(
            "invalid pre-materialized FMVP file '{}'",
            fmvp_path.display()
        )));
    }
    let version = bytes[4];
    let kind = bytes[5];
    if version != 2 || kind != 1 {
        return Err(ApiError::internal(format!(
            "unsupported pre-materialized spatial FFT FMVP format (version={}, kind={})",
            version, kind
        )));
    }
    let n_comp = bytes[6];
    let nx = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let ny = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let nz = u32::from_le_bytes(bytes[28..32].try_into().unwrap());
    let qid = std::str::from_utf8(&bytes[32..48])
        .unwrap_or(MTJ_SPATIAL_FFT_QUANTITY_ID)
        .trim_end_matches('\0')
        .to_string();
    let sample_count = (nx as u64) * (ny as u64) * (nz as u64);

    let (default_freq_hz, available_points) = if let Some(points_path) =
        find_stage_file(lookup, stage_id, SPIN_DIODE_SWEEP_POINTS_FILE)
    {
        let rows: Vec<MtjSpinDiodeSweepPointSchema> = read_json_file(&points_path)?;
        let freq = rows.first().map(|row| row.frequency_hz).unwrap_or(1.0e9);
        let pts = rows
            .into_iter()
            .filter_map(|row| {
                row.snapshot_zarr_group.map(|group| MtjSpatialFftPointSummary {
                    point_index: row.point_index,
                    frequency_hz: row.frequency_hz,
                    rf_power_dbm: row.rf_power_dbm,
                    snapshot_zarr_group: group,
                })
            })
            .collect();
        (freq, pts)
    } else {
        (1.0e9, Vec::new())
    };

    Ok(Some(PreparedSpatialFft {
        metadata: MtjSpatialFftMetadataResource {
            stage_id: stage_id.to_string(),
            point_index: 0,
            frequency_hz: default_freq_hz,
            window_function: window.as_str().to_string(),
            source_component: component.as_str().to_string(),
            layer_object_id: None,
            layer_index: None,
            grid_xyz: [nx, ny, nz],
            sample_count,
            time_sample_count: 1,
            n_comp,
            quantity_id: if qid.is_empty() {
                MTJ_SPATIAL_FFT_QUANTITY_ID.to_string()
            } else {
                qid
            },
            binary_url: spatial_fft_binary_url(stage_id, 0, default_freq_hz, window, component),
            available_points,
        },
        fmvp_bytes: bytes,
    }))
}

fn prepare_spatial_fft(
    lookup: &StageLookup,
    stage_id: &str,
    query: &MtjSpatialFftQuery,
    compute_binary: bool,
) -> Result<PreparedSpatialFft, ApiError> {
    let window = TemporalWindowKind::parse(query.window_function.as_deref())?;
    let component = SpatialFftSourceComponent::parse(query.source_component.as_deref())?;
    let requested_freq_hz = validate_optional_frequency(query.frequency_hz)?;

    let Some(zarr_dir) = find_stage_dir_entry(lookup, stage_id, SPIN_DIODE_ZARR_STORE) else {
        if let Some(prematerialized) =
            try_read_prematerialized_fmvp(lookup, stage_id, query, window, component)?
        {
            return Ok(prematerialized);
        }
        return Err(ApiError::not_found(format!(
            "MTJ spatial-FFT artifact '{}' not found for stage '{}'",
            SPIN_DIODE_ZARR_STORE, stage_id
        )));
    };

    let available_points = collect_zarr_available_points(lookup, stage_id, &zarr_dir)?;
    let selected_point = match query.point_index {
        Some(idx) => available_points
            .iter()
            .find(|item| item.point_index == idx)
            .cloned()
            .or_else(|| {
                let fallback_group = format!("snapshots/pt_{idx}");
                zarr_dir.join(&fallback_group).is_dir().then_some(
                    MtjSpatialFftPointSummary {
                        point_index: idx,
                        frequency_hz: 0.0,
                        rf_power_dbm: 0.0,
                        snapshot_zarr_group: fallback_group,
                    },
                )
            })
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "spatial-FFT snapshot point_index={} not found in '{}'",
                    idx,
                    zarr_dir.display()
                ))
            })?,
        None => available_points
            .first()
            .cloned()
            .ok_or_else(|| {
                if zarr_dir.join("snapshots/pt_0").is_dir() {
                    return ApiError::internal("unreachable");
                }
                ApiError::not_found(format!(
                    "no spatial-FFT snapshot points recorded in '{}'",
                    zarr_dir.display()
                ))
            })
            .or_else(|err| {
                if zarr_dir.join("snapshots/pt_0").is_dir() {
                    Ok(MtjSpatialFftPointSummary {
                        point_index: 0,
                        frequency_hz: 0.0,
                        rf_power_dbm: 0.0,
                        snapshot_zarr_group: "snapshots/pt_0".to_string(),
                    })
                } else {
                    Err(err)
                }
            })?,
    };

    let group_rel = sanitize_artifact_relative_path(&selected_point.snapshot_zarr_group)?;
    let snapshot_dir = zarr_dir.join(group_rel);
    if !snapshot_dir.is_dir() {
        return Err(ApiError::not_found(format!(
            "spatial-FFT Zarr snapshot group '{}' does not exist",
            snapshot_dir.display()
        )));
    }
    let attrs: Value = read_json_file(&snapshot_dir.join(".zattrs"))?;
    let attr_freq_hz = attrs
        .get("frequency_hz")
        .and_then(Value::as_f64)
        .unwrap_or(selected_point.frequency_hz);
    let target_freq_hz = requested_freq_hz.unwrap_or(attr_freq_hz);
    if !target_freq_hz.is_finite() || target_freq_hz <= 0.0 {
        return Err(ApiError::bad_request(
            "snapshot frequency_hz is invalid; specify positive finite ?frequency_hz=...",
        ));
    }

    let layer_object_id = attrs
        .get("layer_object_id")
        .or_else(|| attrs.get("layer_id"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let layer_index = attrs
        .get("layer_index")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());

    let m_meta: ZarrArrayMeta = read_json_file(&snapshot_dir.join("m/.zarray"))?;
    let ts_meta: ZarrArrayMeta = read_json_file(&snapshot_dir.join("timestamps_s/.zarray"))?;
    let time_sample_count = ts_meta
        .shape
        .first()
        .copied()
        .or_else(|| m_meta.shape.first().copied())
        .unwrap_or(0);

    let grid_xyz: [u32; 3] = if let Some(arr) = attrs.get("grid_xyz").and_then(Value::as_array) {
        if arr.len() != 3 {
            return Err(ApiError::internal(
                "Zarr snapshot grid_xyz must have length 3",
            ));
        }
        [
            arr[0].as_u64().unwrap_or(1) as u32,
            arr[1].as_u64().unwrap_or(1) as u32,
            arr[2].as_u64().unwrap_or(1) as u32,
        ]
    } else if m_meta.shape.len() == 5 {
        // [n_t, nz, ny, nx, 3]
        [
            u32::try_from(m_meta.shape[3]).unwrap_or(1),
            u32::try_from(m_meta.shape[2]).unwrap_or(1),
            u32::try_from(m_meta.shape[1]).unwrap_or(1),
        ]
    } else if let Some(node_count) = attrs.get("node_count").and_then(Value::as_u64) {
        [
            u32::try_from(node_count).map_err(|_| {
                ApiError::internal("FEM snapshot node_count exceeds u32 capacity")
            })?,
            1,
            1,
        ]
    } else if m_meta.shape.len() == 3 {
        // [n_t, n_nodes, 3]
        [
            u32::try_from(m_meta.shape[1]).map_err(|_| {
                ApiError::internal("FEM snapshot n_nodes exceeds u32 capacity")
            })?,
            1,
            1,
        ]
    } else {
        return Err(ApiError::internal(format!(
            "unsupported Zarr magnetization shape {:?} in '{}'",
            m_meta.shape,
            snapshot_dir.display()
        )));
    };

    let sample_count = (grid_xyz[0] as u64) * (grid_xyz[1] as u64) * (grid_xyz[2] as u64);

    let fmvp_bytes = if compute_binary {
        let (ts_shape, timestamps) = read_zarr_f64_array(&snapshot_dir.join("timestamps_s"))?;
        let (m_shape, m_data) = read_zarr_f64_array(&snapshot_dir.join("m"))?;
        let n_t = ts_shape.first().copied().unwrap_or(0);
        if n_t == 0 || m_shape.first().copied() != Some(n_t) || *m_shape.last().unwrap_or(&0) != 3 {
            return Err(ApiError::internal(format!(
                "inconsistent Zarr time series shapes timestamps={:?}, m={:?}",
                ts_shape, m_shape
            )));
        }
        let n_spatial = usize::try_from(sample_count).map_err(|_| {
            ApiError::internal("spatial-FFT sample count exceeds usize")
        })?;
        if m_data.len() != n_t * n_spatial * 3 {
            return Err(ApiError::internal(format!(
                "Zarr m array length mismatch: expected {}, got {}",
                n_t * n_spatial * 3,
                m_data.len()
            )));
        }

        let weights: Vec<f64> = (0..n_t).map(|k| window.weight(k, n_t)).collect();
        let weight_sum: f64 = weights.iter().sum::<f64>().max(1.0e-30);
        let scale = 2.0 / weight_sum;
        let cos_wt: Vec<f64> = timestamps
            .iter()
            .zip(&weights)
            .map(|(&t, &w)| w * (2.0 * PI * target_freq_hz * t).cos())
            .collect();
        let sin_wt: Vec<f64> = timestamps
            .iter()
            .zip(&weights)
            .map(|(&t, &w)| w * (2.0 * PI * target_freq_hz * t).sin())
            .collect();

        let mut means = vec![0.0_f64; n_spatial];
        let stride_t = n_spatial * 3;
        for t_idx in 0..n_t {
            let t_base = t_idx * stride_t;
            for r in 0..n_spatial {
                let base = t_base + r * 3;
                means[r] += component.project([m_data[base], m_data[base + 1], m_data[base + 2]]);
            }
        }
        for mean in &mut means {
            *mean /= n_t as f64;
        }

        let mut re_acc = vec![0.0_f64; n_spatial];
        let mut im_acc = vec![0.0_f64; n_spatial];
        for t_idx in 0..n_t {
            let t_base = t_idx * stride_t;
            let c = cos_wt[t_idx];
            let s = sin_wt[t_idx];
            for r in 0..n_spatial {
                let base = t_base + r * 3;
                let sample =
                    component.project([m_data[base], m_data[base + 1], m_data[base + 2]]) - means[r];
                re_acc[r] += sample * c;
                im_acc[r] -= sample * s;
            }
        }

        let mut out_values = Vec::with_capacity(n_spatial * 2);
        for r in 0..n_spatial {
            let re = re_acc[r] * scale;
            let im = im_acc[r] * scale;
            out_values.push((re * re + im * im).sqrt());
            out_values.push(im.atan2(re));
        }

        serialize_field_vector_binary_v2(MTJ_SPATIAL_FFT_QUANTITY_ID, 2, grid_xyz, &out_values)
            .map_err(ApiError::internal)?
    } else {
        Vec::new()
    };

    let metadata = MtjSpatialFftMetadataResource {
        stage_id: stage_id.to_string(),
        point_index: selected_point.point_index,
        frequency_hz: target_freq_hz,
        window_function: window.as_str().to_string(),
        source_component: component.as_str().to_string(),
        layer_object_id,
        layer_index,
        grid_xyz,
        sample_count,
        time_sample_count,
        n_comp: 2,
        quantity_id: MTJ_SPATIAL_FFT_QUANTITY_ID.to_string(),
        binary_url: spatial_fft_binary_url(
            stage_id,
            selected_point.point_index,
            target_freq_hz,
            window,
            component,
        ),
        available_points,
    };

    Ok(PreparedSpatialFft {
        metadata,
        fmvp_bytes,
    })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/spatial-fft/{stage_id}",
    params(
        ("stage_id" = String, Path, description = "Study stage identifier"),
        ("point_index" = Option<usize>, Query, description = "Optional RF sweep point index (defaults to 0)"),
        ("frequency_hz" = Option<f64>, Query, description = "Optional target frequency in Hz (defaults to point RF frequency)"),
        ("window_function" = Option<String>, Query, description = "Temporal window function: hann | rectangular"),
        ("source_component" = Option<String>, Query, description = "Magnetization component: mx | my | mz | amplitude"),
    ),
    responses(
        (status = 200, body = MtjSpatialFftMetadataResource),
        (status = 400, description = "Invalid query parameter"),
        (status = 404, description = "MTJ spatial FFT snapshot artifact not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mtj_spatial_fft_metadata(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
    Query(query): Query<MtjSpatialFftQuery>,
) -> Result<Json<MtjSpatialFftMetadataResource>, ApiError> {
    let lookup = begin_stage_lookup(&state, &stage_id).await?;
    let prepared = prepare_spatial_fft(&lookup, &stage_id, &query, false)?;
    crate::validate_current_live_request_context(&state, &lookup.request_context).await?;
    Ok(Json(prepared.metadata))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/spatial-fft/{stage_id}/field.bin",
    params(
        ("stage_id" = String, Path, description = "Study stage identifier"),
        ("point_index" = Option<usize>, Query, description = "Optional RF sweep point index (defaults to 0)"),
        ("frequency_hz" = Option<f64>, Query, description = "Optional target frequency in Hz (defaults to point RF frequency)"),
        ("window_function" = Option<String>, Query, description = "Temporal window function: hann | rectangular"),
        ("source_component" = Option<String>, Query, description = "Magnetization component: mx | my | mz | amplitude"),
    ),
    responses(
        (status = 200, description = "FMVP v2 binary spatial-FFT field ([amplitude, phase_rad])", content_type = "application/octet-stream"),
        (status = 400, description = "Invalid query parameter"),
        (status = 404, description = "MTJ spatial FFT snapshot artifact not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mtj_spatial_fft_field_binary(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
    Query(query): Query<MtjSpatialFftQuery>,
) -> Result<Response, ApiError> {
    let lookup = begin_stage_lookup(&state, &stage_id).await?;
    let prepared = prepare_spatial_fft(&lookup, &stage_id, &query, true)?;
    crate::validate_current_live_request_context(&state, &lookup.request_context).await?;
    Ok((
        [(header::CONTENT_TYPE, "application/octet-stream")],
        prepared.fmvp_bytes,
    )
        .into_response())
}
