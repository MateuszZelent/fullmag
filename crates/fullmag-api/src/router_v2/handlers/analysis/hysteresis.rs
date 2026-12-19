//! Hysteresis endpoints — points, metrics, branches, and minor loops.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use crate::schemas::hysteresis::{
    HysteresisAdaptiveRefinementResource, HysteresisAdaptiveRefinementSchema,
    HysteresisAngularFamilyResource, HysteresisAngularFamilySeriesSchema,
    HysteresisBookmarkPointRequest, HysteresisBookmarkSchema, HysteresisBookmarksResource,
    HysteresisBranchSchema, HysteresisBranchesResource, HysteresisMetricsResource,
    HysteresisMetricsSchema, HysteresisMinorLoopSchema, HysteresisMinorLoopsResource,
    HysteresisPointSchema, HysteresisPointsResource, HysteresisReversalFieldsResource,
    HysteresisSaturationResource, HysteresisSaturationResultSchema,
    HysteresisSettleTraceEntrySchema, HysteresisSettleTraceResource,
    HysteresisSupervisorComparisonVariantRequest, HysteresisSupervisorComparisonVariantResponse,
    HysteresisSupervisorEventSchema, HysteresisSupervisorLogResource,
    HysteresisSupervisorSummarySchema,
};
use axum::extract::{Path, State};
use axum::Json;
use serde_json::Value;

use crate::artifacts::require_current_live_artifact_dir;
use crate::error::ApiError;
use crate::router_v2::handlers::simulation::runtime::resolve_hysteresis_scene_stage;
use crate::session::unix_time_millis_now;
use crate::types::{
    AppState, HysteresisBookmarkStageStore, StageExecutionState, StageLifecycleState,
};

const HYSTERESIS_ZARR_STORE: &str = "hysteresis.zarr";
const HYSTERESIS_STORAGE_FORMAT: &str = "zarr_v2_json_fallback";

#[derive(Debug, serde::Deserialize)]
struct HysteresisAngularFamilyArtifact {
    family_id: String,
    label: String,
    active_variant_id: Option<String>,
    variants: Vec<HysteresisAngularFamilyVariantArtifact>,
}

#[derive(Debug, serde::Deserialize)]
struct HysteresisAngularFamilyVariantArtifact {
    variant_id: String,
    label: String,
    orientation: Value,
    measurement_axis: Value,
    data_status: String,
    point_count: usize,
    points_path: Option<String>,
    metrics_path: Option<String>,
}

async fn resolve_stage_artifact_path(
    state: &Arc<AppState>,
    stage_id: &str,
    filename: &str,
) -> Result<PathBuf, ApiError> {
    let artifact_dir = require_current_live_artifact_dir(state).await?;
    let guard = state.current_live_state.read().await;
    if let Some(snapshot) = guard.as_ref() {
        if let Some(ref stage_exec) = snapshot.stage_execution {
            for (idx, record) in stage_exec.stages.iter().enumerate() {
                if stage_identifier_matches(record, idx, stage_id) {
                    if !is_hysteresis_stage_at(stage_exec, idx, record) {
                        return Err(ApiError::not_found(format!(
                            "stage {} is not a hysteresis stage",
                            stage_id
                        )));
                    }
                    if let Some(path) = resolve_hysteresis_artifact_refs(
                        &artifact_dir,
                        &record.artifact_refs,
                        filename,
                    )? {
                        return Ok(path);
                    }
                    if sole_hysteresis_stage_index(stage_exec) == Some(idx) {
                        if let Some(path) = resolve_flat_hysteresis_artifact(&artifact_dir, filename)
                        {
                            return Ok(path);
                        }
                    }
                    if let Some(path) =
                        resolve_stage_artifact_path_in_dir(&artifact_dir, stage_id, filename)?
                    {
                        return Ok(path);
                    }
                    return Err(ApiError::not_found(format!(
                        "stage artifact '{}' not found for stage {}",
                        filename, stage_id
                    )));
                }
            }
            return Err(ApiError::not_found(format!(
                "hysteresis stage {} not found",
                stage_id
            )));
        }
    }
    // Legacy single-stage runs wrote analysis artifacts directly into the run
    // artifact directory before per-stage artifact refs existed.
    if !is_legacy_default_stage_id(stage_id) {
        return Err(ApiError::not_found(format!(
            "hysteresis stage {} not found",
            stage_id
        )));
    }
    let direct = artifact_dir.join(filename);
    if direct.exists() {
        Ok(direct)
    } else if let Some(path) =
        resolve_stage_artifact_path_in_dir(&artifact_dir, stage_id, filename)?
    {
        Ok(path)
    } else {
        Err(ApiError::not_found(format!(
            "stage artifact '{}' not found for stage {}",
            filename, stage_id
        )))
    }
}

/// Published `hysteresis_points.json` files of every hysteresis stage in the
/// current run, keyed by the producing stage id (not the active stage).
#[derive(Debug, Clone)]
pub(crate) struct HysteresisStagePointArtifact {
    pub stage_id: String,
    pub path: PathBuf,
    pub lifecycle: Option<StageLifecycleState>,
}

#[derive(Debug, Clone)]
struct HysteresisStagePointArtifactCandidate {
    stage_id: String,
    artifact_refs: Vec<String>,
    lifecycle: Option<StageLifecycleState>,
}

pub(crate) async fn hysteresis_stage_point_artifacts(
    state: &Arc<AppState>,
) -> Result<Vec<HysteresisStagePointArtifact>, ApiError> {
    let artifact_dir = require_current_live_artifact_dir(state).await?;
    let candidates = {
        let guard = state.current_live_state.read().await;
        let Some(stage_exec) = guard.as_ref().and_then(|snapshot| snapshot.stage_execution.as_ref())
        else {
            return Ok(Vec::new());
        };
        hysteresis_stage_point_artifact_candidates(stage_exec)
    };
    let mut artifacts = Vec::new();
    let allow_flat_fallback = candidates.len() == 1;
    for candidate in candidates {
        let path = resolve_hysteresis_artifact_refs(
            &artifact_dir,
            &candidate.artifact_refs,
            "hysteresis_points.json",
        )?;
        let path = path.or_else(|| {
            allow_flat_fallback
                .then(|| resolve_flat_hysteresis_artifact(&artifact_dir, "hysteresis_points.json"))
                .flatten()
        });
        if let Some(path) = path.filter(|path| path.is_file()) {
            artifacts.push(HysteresisStagePointArtifact {
                stage_id: candidate.stage_id,
                path,
                lifecycle: candidate.lifecycle,
            });
        }
    }
    Ok(artifacts)
}

fn hysteresis_stage_point_artifact_candidates(
    stage_exec: &StageExecutionState,
) -> Vec<HysteresisStagePointArtifactCandidate> {
    stage_exec
        .stages
        .iter()
        .enumerate()
        .filter(|(index, record)| is_hysteresis_stage_at(stage_exec, *index, record))
        .map(|(index, record)| HysteresisStagePointArtifactCandidate {
            stage_id: record
                .stage_id
                .clone()
                .unwrap_or_else(|| format!("stage-{index:03}")),
            artifact_refs: record.artifact_refs.clone(),
            lifecycle: Some(record.status),
        })
        .collect()
}

pub(crate) fn is_hysteresis_stage_at(
    stage_exec: &StageExecutionState,
    index: usize,
    record: &crate::types::StageExecutionRecord,
) -> bool {
    if let Some(kind) = record.kind.as_deref() {
        return is_hysteresis_stage_kind(Some(kind));
    }
    stage_kind_for_index(stage_exec, index)
        .as_deref()
        .is_some_and(|kind| is_hysteresis_stage_kind(Some(kind)))
}

fn sole_hysteresis_stage_index(stage_exec: &StageExecutionState) -> Option<usize> {
    let mut hysteresis_indices = stage_exec
        .stages
        .iter()
        .enumerate()
        .filter(|(index, record)| is_hysteresis_stage_at(stage_exec, *index, record))
        .map(|(index, _)| index);
    let only = hysteresis_indices.next()?;
    hysteresis_indices.next().is_none().then_some(only)
}

fn resolve_flat_hysteresis_artifact(artifact_dir: &FsPath, filename: &str) -> Option<PathBuf> {
    let direct = artifact_dir.join(filename);
    direct.is_file().then_some(direct)
}

fn is_legacy_default_stage_id(stage_id: &str) -> bool {
    matches!(stage_id, "0" | "stage_0")
}

fn is_hysteresis_stage_kind(kind: Option<&str>) -> bool {
    matches!(kind, Some("hysteresis" | "flat_hysteresis"))
}

fn stage_kind_for_index(stage: &crate::types::StageExecutionState, index: usize) -> Option<String> {
    if stage.active_stage_index == Some(index) {
        return stage.active_stage_kind.clone();
    }
    None
}

fn resolve_hysteresis_artifact_refs(
    artifact_dir: &FsPath,
    artifact_refs: &[String],
    filename: &str,
) -> Result<Option<PathBuf>, ApiError> {
    for ref_path in artifact_refs {
        if let Some(path) = resolve_hysteresis_artifact_ref(artifact_dir, ref_path, filename)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

struct HysteresisResourceStageMetadata {
    revision: u64,
    stage_id: String,
    stage_index: u32,
}

async fn resolve_hysteresis_resource_stage_metadata(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<HysteresisResourceStageMetadata, ApiError> {
    if let Ok(stage) = resolve_hysteresis_scene_stage(state, stage_id).await {
        return Ok(HysteresisResourceStageMetadata {
            revision: stage.revision,
            stage_id: stage.stage_id,
            stage_index: stage.stage_index,
        });
    }

    let guard = state.current_live_state.read().await;
    let Some(snapshot) = guard.as_ref() else {
        return Err(ApiError::not_found("no active workspace"));
    };
    if let Some(stage_exec) = snapshot.stage_execution.as_ref() {
        for (index, record) in stage_exec.stages.iter().enumerate() {
            if stage_identifier_matches(record, index, stage_id) {
                return Ok(HysteresisResourceStageMetadata {
                    revision: snapshot.state_version,
                    stage_id: record
                        .stage_id
                        .clone()
                        .unwrap_or_else(|| format!("stage-{index:03}")),
                    stage_index: index as u32,
                });
            }
        }
    }
    if is_legacy_default_stage_id(stage_id) {
        return Ok(HysteresisResourceStageMetadata {
            revision: snapshot.state_version,
            stage_id: "stage-000".to_string(),
            stage_index: 0,
        });
    }
    Err(ApiError::not_found(format!(
        "hysteresis stage '{}' not found",
        stage_id
    )))
}

fn resolve_hysteresis_artifact_ref(
    artifact_dir: &FsPath,
    ref_path: &str,
    filename: &str,
) -> Result<Option<PathBuf>, ApiError> {
    let candidate = FsPath::new(ref_path);
    let full_path = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        let relative = crate::artifacts::sanitize_artifact_relative_path(ref_path)?;
        artifact_dir.join(relative)
    };

    let expected_root = artifact_dir
        .parent()
        .map(FsPath::to_path_buf)
        .unwrap_or_else(|| artifact_dir.to_path_buf());
    if full_path.is_absolute() && !full_path.starts_with(&expected_root) {
        return Err(ApiError::bad_request(
            "stage artifact path must stay under the active workspace",
        ));
    }

    if full_path.is_file()
        && full_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == filename)
    {
        return Ok(Some(full_path));
    }
    if full_path.is_dir() {
        let nested = full_path.join(filename);
        if nested.exists() {
            return Ok(Some(nested));
        }
    }
    Ok(None)
}

async fn read_typed_stage_artifact<T: serde::de::DeserializeOwned>(
    state: &Arc<AppState>,
    stage_id: &str,
    filename: &str,
) -> Result<T, ApiError> {
    let path = resolve_stage_artifact_path(state, stage_id, filename).await?;
    let content = std::fs::read_to_string(&path)
        .map_err(|error| ApiError::internal(format!("failed to read stage artifact: {}", error)))?;
    serde_json::from_str(&content).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse stage artifact '{}': {}",
            filename, error
        ))
    })
}

async fn read_optional_typed_stage_artifact_with_path<T: serde::de::DeserializeOwned>(
    state: &Arc<AppState>,
    stage_id: &str,
    filename: &str,
) -> Result<Option<(PathBuf, T)>, ApiError> {
    let path = match resolve_stage_artifact_path(state, stage_id, filename).await {
        Ok(path) => path,
        Err(error) if is_missing_stage_artifact(&error, filename) => return Ok(None),
        Err(error) => return Err(error),
    };
    let content = std::fs::read_to_string(&path)
        .map_err(|error| ApiError::internal(format!("failed to read stage artifact: {}", error)))?;
    let value = serde_json::from_str(&content).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse stage artifact '{}': {}",
            filename, error
        ))
    })?;
    Ok(Some((path, value)))
}

fn read_typed_hysteresis_artifact_relative_to<T: serde::de::DeserializeOwned>(
    base_dir: &FsPath,
    relative_path: &str,
) -> Result<T, ApiError> {
    let relative = crate::artifacts::sanitize_artifact_relative_path(relative_path)?;
    let path = base_dir.join(relative);
    let content = std::fs::read_to_string(&path).map_err(|error| {
        ApiError::internal(format!(
            "failed to read hysteresis artifact '{}': {}",
            path.display(),
            error
        ))
    })?;
    serde_json::from_str(&content).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse hysteresis artifact '{}': {}",
            path.display(),
            error
        ))
    })
}

async fn read_hysteresis_family_variant_points(
    state: &Arc<AppState>,
    stage_id: &str,
    variant_id: &str,
) -> Result<Vec<HysteresisPointSchema>, ApiError> {
    let stage = resolve_hysteresis_scene_stage(state, stage_id).await?;
    if let Some((manifest_path, artifact)) =
        read_optional_typed_stage_artifact_with_path::<HysteresisAngularFamilyArtifact>(
            state,
            &stage.stage_id,
            "hysteresis_angular_family.json",
        )
        .await?
    {
        let manifest_base_dir = manifest_path.parent().unwrap_or_else(|| FsPath::new(""));
        let active_variant_id = artifact.active_variant_id.as_deref();
        let Some(variant) = artifact
            .variants
            .into_iter()
            .find(|variant| variant.variant_id == variant_id)
        else {
            return Err(ApiError::not_found(format!(
                "hysteresis angular family variant '{}' not found for stage {}",
                variant_id, stage.stage_id
            )));
        };
        if let Some(points_path) = variant.points_path.as_deref() {
            return Ok(annotate_hysteresis_points(
                read_typed_hysteresis_artifact_relative_to(manifest_base_dir, points_path)?,
                manifest_base_dir,
                Some(&stage.stage_id),
            ));
        }
        if active_variant_id.is_some_and(|active| active == variant_id) {
            return read_hysteresis_points(state, &stage.stage_id).await;
        }
        return Ok(Vec::new());
    }

    let Some(family_value) = stage.value.get("angular_family") else {
        return Err(ApiError::not_found(format!(
            "hysteresis stage '{}' has no angular family",
            stage.stage_id
        )));
    };
    let Some(variants) = family_value.get("variants").and_then(Value::as_array) else {
        return Err(ApiError::internal(
            "hysteresis angular_family.variants is not an array",
        ));
    };
    let active_orientation = stage.value.get("orientation");
    for variant in variants {
        let Some(variant_obj) = variant.as_object() else {
            return Err(ApiError::internal(
                "hysteresis angular_family variant is not an object",
            ));
        };
        let current_variant_id = variant_obj
            .get("variant_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ApiError::internal("hysteresis angular_family variant_id is not a string")
            })?;
        if current_variant_id != variant_id {
            continue;
        }
        let is_active = variant_obj.get("orientation").is_some_and(|orientation| {
            active_orientation.is_some_and(|active| active == orientation)
        });
        return if is_active {
            read_hysteresis_points(state, &stage.stage_id).await
        } else {
            Ok(Vec::new())
        };
    }
    Err(ApiError::not_found(format!(
        "hysteresis angular family variant '{}' not found for stage {}",
        variant_id, stage.stage_id
    )))
}

fn hysteresis_family_variant_points_resource_ref(stage_id: &str, variant_id: &str) -> String {
    format!(
        "/v2/sessions/current/analysis/hysteresis-family/{stage_id}/variants/{variant_id}/points"
    )
}

pub(crate) async fn read_hysteresis_saturation_result(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<HysteresisSaturationResultSchema, ApiError> {
    read_typed_stage_artifact(state, stage_id, "hysteresis_saturation.json").await
}

pub(crate) async fn read_hysteresis_adaptive_refinement(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<HysteresisAdaptiveRefinementSchema, ApiError> {
    read_typed_stage_artifact(state, stage_id, "hysteresis_adaptive_refinement.json").await
}

pub(crate) async fn read_hysteresis_points_if_available(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<Vec<HysteresisPointSchema>, ApiError> {
    match read_optional_typed_stage_artifact_with_path::<Vec<HysteresisPointSchema>>(
        state,
        stage_id,
        "hysteresis_points.json",
    )
    .await?
    {
        Some((path, points)) => Ok(annotate_hysteresis_points(
            points,
            path.parent().unwrap_or_else(|| FsPath::new("")),
            Some(stage_id),
        )),
        None => Ok(Vec::new()),
    }
}

pub(crate) async fn read_hysteresis_minor_loops_if_available(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<Vec<HysteresisMinorLoopSchema>, ApiError> {
    match read_optional_typed_stage_artifact_with_path::<Vec<HysteresisMinorLoopSchema>>(
        state,
        stage_id,
        "hysteresis_minor_loops.json",
    )
    .await?
    {
        Some((_path, minor_loops)) => Ok(minor_loops),
        None => Ok(Vec::new()),
    }
}

pub(crate) async fn read_hysteresis_settle_trace_if_available(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<Vec<HysteresisSettleTraceEntrySchema>, ApiError> {
    match read_optional_typed_stage_artifact_with_path::<Vec<HysteresisSettleTraceEntrySchema>>(
        state,
        stage_id,
        "hysteresis_settle_trace.json",
    )
    .await?
    {
        Some((_path, trace)) => Ok(trace),
        None => Ok(Vec::new()),
    }
}

async fn read_hysteresis_points(
    state: &Arc<AppState>,
    stage_id: &str,
) -> Result<Vec<HysteresisPointSchema>, ApiError> {
    let points_artifact = match read_optional_typed_stage_artifact_with_path::<
        Vec<HysteresisPointSchema>,
    >(state, stage_id, "hysteresis_points.json")
    .await
    {
        Ok(artifact) => artifact,
        Err(error) if is_missing_stage_artifact(&error, "hysteresis_points.json") => {
            if stage_reports_completed_hysteresis_points(state, stage_id).await {
                return Err(ApiError::conflict(format!(
                    "stage {} reports completed hysteresis points but hysteresis_points.json is missing",
                    stage_id
                )));
            }
            None
        }
        Err(error) => return Err(error),
    };
    let Some((path, points)) = points_artifact else {
        if stage_reports_completed_hysteresis_points(state, stage_id).await {
            return Err(ApiError::conflict(format!(
                "stage {} reports completed hysteresis points but hysteresis_points.json is missing",
                stage_id
            )));
        }
        return Ok(Vec::new());
    };
    Ok(annotate_hysteresis_points(
        points,
        path.parent().unwrap_or_else(|| FsPath::new("")),
        Some(stage_id),
    ))
}

async fn stage_reports_completed_hysteresis_points(state: &Arc<AppState>, stage_id: &str) -> bool {
    let guard = state.current_live_state.read().await;
    let Some(snapshot) = guard.as_ref() else {
        return false;
    };
    let Some(stage_exec) = snapshot.stage_execution.as_ref() else {
        return false;
    };
    stage_exec
        .stages
        .iter()
        .enumerate()
        .find(|(idx, record)| stage_identifier_matches(record, *idx, stage_id))
        .is_some_and(|(_, record)| {
            matches!(
                record.status,
                crate::types::StageLifecycleState::Completed
                    | crate::types::StageLifecycleState::Skipped
            ) || record
                .current_point_index
                .is_some_and(|point_index| point_index > 0)
        })
}

fn stage_identifier_matches(
    record: &crate::types::StageExecutionRecord,
    idx: usize,
    stage_id: &str,
) -> bool {
    let record_stage_id = record.stage_id.as_deref().unwrap_or("");
    let authored_stage_id = record.authored_stage_id.as_deref().unwrap_or("");
    record_stage_id == stage_id
        || (!authored_stage_id.is_empty() && authored_stage_id == stage_id)
        || format!("stage_{}", idx) == stage_id
        || format!("stage-{idx:03}") == stage_id
        || idx.to_string() == stage_id
}

fn is_missing_stage_artifact(error: &ApiError, filename: &str) -> bool {
    error.status == axum::http::StatusCode::NOT_FOUND
        && error.message.starts_with(&format!(
            "stage artifact '{}' not found for stage ",
            filename
        ))
}

fn annotate_hysteresis_points(
    points: Vec<HysteresisPointSchema>,
    artifact_base_dir: &FsPath,
    stage_id: Option<&str>,
) -> Vec<HysteresisPointSchema> {
    annotate_hysteresis_points_with_scope(points, artifact_base_dir, stage_id, None)
}

fn annotate_hysteresis_points_with_scope(
    mut points: Vec<HysteresisPointSchema>,
    artifact_base_dir: &FsPath,
    stage_id: Option<&str>,
    run_scope: Option<(&str, Option<&str>)>,
) -> Vec<HysteresisPointSchema> {
    let branch_segments = infer_hysteresis_branch_segments(&points);
    let inferred_virgin = is_inferred_virgin_branch_segments(&branch_segments);
    let mut branch_ids_by_point: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let mut primary_branch_by_point: BTreeMap<usize, (String, String, u32, String, String)> =
        BTreeMap::new();

    for (branch_index, direction, branch_points) in branch_segments {
        let is_virgin_seg = inferred_virgin && branch_index == 0;
        let branch_id = if is_virgin_seg {
            "virgin".to_string()
        } else {
            branch_id_for_direction(direction).to_string()
        };
        let branch_role = if is_virgin_seg {
            "virgin".to_string()
        } else {
            branch_role_for_direction(direction).to_string()
        };
        let segment_id = if is_virgin_seg {
            "virgin_0".to_string()
        } else {
            format!("{branch_role}_{branch_index}")
        };
        let loop_id = if is_virgin_seg {
            "virgin".to_string()
        } else {
            "major_loop_0".to_string()
        };
        let last_pos = branch_points.len().saturating_sub(1);
        for (pos, point) in branch_points.into_iter().enumerate() {
            branch_ids_by_point
                .entry(point.point_id)
                .or_default()
                .insert(branch_id.clone());
            if is_virgin_seg && pos == last_pos {
                continue;
            }
            primary_branch_by_point.entry(point.point_id).or_insert((
                branch_id.clone(),
                branch_role.clone(),
                branch_index,
                segment_id.clone(),
                loop_id.clone(),
            ));
        }
    }

    for point in &mut points {
        if point.is_reversal_field.is_none() {
            point.is_reversal_field = Some(false);
        }
        if point.branch_ids.is_none() {
            if let Some(branch_ids) = branch_ids_by_point.get(&point.point_id) {
                point.branch_ids = Some(branch_ids.iter().cloned().collect());
            }
        }
        if let Some((branch_id, branch_role, branch_index, segment_id, loop_id)) =
            primary_branch_by_point.get(&point.point_id)
        {
            if point.branch_id.is_none() {
                point.branch_id = Some(branch_id.clone());
            }
            if point.protocol_role.is_none() {
                point.protocol_role = Some(branch_role.clone());
            }
            if point.segment_id.is_none() {
                point.segment_id = Some(segment_id.clone());
            }
            if point.loop_id.is_none() {
                point.loop_id = Some(loop_id.clone());
            }
            if point.branch_index.is_none() {
                point.branch_index = Some(*branch_index);
            }
        }
        if let Some(snapshot_id) = point.snapshot_id.clone() {
            annotate_hysteresis_snapshot_refs_with_scope(
                point,
                &snapshot_id,
                artifact_base_dir,
                stage_id,
                run_scope,
            );
        }
    }
    points
}

fn annotate_hysteresis_snapshot_refs(
    point: &mut HysteresisPointSchema,
    snapshot_id: &str,
    artifact_base_dir: &FsPath,
    stage_id: Option<&str>,
) {
    annotate_hysteresis_snapshot_refs_with_scope(point, snapshot_id, artifact_base_dir, stage_id, None);
}

fn annotate_hysteresis_snapshot_refs_with_scope(
    point: &mut HysteresisPointSchema,
    snapshot_id: &str,
    artifact_base_dir: &FsPath,
    stage_id: Option<&str>,
    run_scope: Option<(&str, Option<&str>)>,
) {
    let stage_param = stage_id
        .filter(|stage_id| !stage_id.trim().is_empty())
        .map(|stage_id| format!("&stage_id={stage_id}"))
        .unwrap_or_default();
    let vector_resource_ref = if let Some((run_id, folder_path)) = run_scope {
        let folder_param = folder_path
            .filter(|p| !p.trim().is_empty())
            .map(|p| {
                format!(
                    "&folder_path={}",
                    crate::router_v2::middleware::session_scope::encode_uri_component(p)
                )
            })
            .unwrap_or_default();
        format!(
            "/v2/analysis/runs/{run_id}/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id={snapshot_id}{stage_param}{folder_param}"
        )
    } else {
        format!(
            "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id={snapshot_id}{stage_param}"
        )
    };
    point.snapshot_resource_ref = Some(vector_resource_ref.clone());
    point.snapshot_vector_resource_ref = Some(vector_resource_ref);
    if point.snapshot_json_artifact_ref.is_none() {
        point.snapshot_json_artifact_ref =
            Some(format!("hysteresis_snapshots/{snapshot_id}/m.json"));
    }
    if point.snapshot_zarr_store_ref.is_none() {
        point.snapshot_zarr_store_ref = Some(HYSTERESIS_ZARR_STORE.to_string());
    }
    if point.snapshot_storage_format.is_none() {
        point.snapshot_storage_format = Some(HYSTERESIS_STORAGE_FORMAT.to_string());
    }
    if point.snapshot_storage_status.is_none() || point.snapshot_storage_reason.is_none() {
        let (status, reason) = hysteresis_snapshot_storage_status(artifact_base_dir, snapshot_id);
        point.snapshot_storage_status.get_or_insert(status);
        point.snapshot_storage_reason.get_or_insert(reason);
    }
}

fn hysteresis_snapshot_storage_status(
    artifact_base_dir: &FsPath,
    snapshot_id: &str,
) -> (String, String) {
    if artifact_base_dir.as_os_str().is_empty() {
        return (
            "unknown".to_string(),
            "artifact directory is unavailable for snapshot storage verification".to_string(),
        );
    }
    if hysteresis_zarr_sample_exists(artifact_base_dir, snapshot_id) {
        return (
            "available_zarr".to_string(),
            "snapshot found in hysteresis.zarr".to_string(),
        );
    }
    if artifact_base_dir
        .join("hysteresis_snapshots")
        .join(snapshot_id)
        .join("m.json")
        .is_file()
    {
        return (
            "available_json_fallback".to_string(),
            "snapshot found in hysteresis_snapshots JSON fallback".to_string(),
        );
    }
    (
        "missing".to_string(),
        "snapshot payload not found in hysteresis.zarr or JSON fallback".to_string(),
    )
}

fn hysteresis_zarr_sample_exists(artifact_base_dir: &FsPath, snapshot_id: &str) -> bool {
    let samples_path = artifact_base_dir
        .join(HYSTERESIS_ZARR_STORE)
        .join("fields")
        .join("m")
        .join("samples.csv");
    let Ok(file) = std::fs::File::open(samples_path) else {
        return false;
    };
    BufReader::new(file).lines().skip(1).any(|line| {
        let Ok(line) = line else {
            return false;
        };
        line.split(',')
            .nth(1)
            .is_some_and(|candidate| candidate == snapshot_id)
    })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/points",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned hysteresis sweep points resource", body = HysteresisPointsResource),
        (status = 404, description = "Hysteresis points not found"),
    ),
    tag = "analysis"
)]
pub async fn get_points(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisPointsResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let points = read_hysteresis_points(&state, &stage_id).await?;
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisPointsResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        points,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/metrics",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned hysteresis loop metrics resource", body = HysteresisMetricsResource),
        (status = 404, description = "Hysteresis metrics not found"),
    ),
    tag = "analysis"
)]
pub async fn get_metrics(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisMetricsResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let metrics = read_typed_stage_artifact(&state, &stage_id, "hysteresis_metrics.json").await?;
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisMetricsResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        metrics,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/saturation",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned hysteresis saturation probe resource", body = HysteresisSaturationResource),
        (status = 404, description = "Hysteresis saturation probe result not found"),
    ),
    tag = "analysis"
)]
pub async fn get_saturation(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisSaturationResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let saturation = read_hysteresis_saturation_result(&state, &stage_id).await?;
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisSaturationResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        saturation,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/adaptive-refinement",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned executed hysteresis adaptive refinement resource", body = HysteresisAdaptiveRefinementResource),
        (status = 404, description = "Hysteresis adaptive refinement artifact not found"),
    ),
    tag = "analysis"
)]
pub async fn get_adaptive_refinement(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisAdaptiveRefinementResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let adaptive_refinement = read_hysteresis_adaptive_refinement(&state, &stage_id).await?;
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisAdaptiveRefinementResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        adaptive_refinement,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/branches",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned hysteresis loop branches grouped by sweep direction", body = HysteresisBranchesResource),
        (status = 404, description = "Hysteresis points not found"),
    ),
    tag = "analysis"
)]
pub async fn get_branches(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisBranchesResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let points = read_hysteresis_points(&state, &stage_id).await?;
    let mut branches = Vec::new();
    if !points.is_empty() {
        for (branch_index, direction, branch_points) in infer_hysteresis_branch_segments(&points) {
            branches.push(build_branch_schema(
                branch_index,
                direction,
                branch_points,
                Some(&stage_id),
            ));
        }
    }
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisBranchesResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        branches,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/bookmarks",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Session-owned hysteresis point bookmarks", body = HysteresisBookmarksResource),
        (status = 404, description = "Hysteresis stage not found"),
    ),
    tag = "analysis"
)]
pub async fn get_bookmarks(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisBookmarksResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let stage = resolve_hysteresis_scene_stage(&state, &stage_id).await?;
    let resource = hysteresis_bookmarks_resource(&state, &stage).await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/bookmarks",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    request_body = HysteresisBookmarkPointRequest,
    responses(
        (status = 200, description = "Updated session-owned hysteresis point bookmarks", body = HysteresisBookmarksResource),
        (status = 404, description = "Hysteresis stage or point not found"),
    ),
    tag = "analysis"
)]
pub async fn post_bookmark(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
    Json(request): Json<HysteresisBookmarkPointRequest>,
) -> Result<Json<HysteresisBookmarksResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let stage = resolve_hysteresis_scene_stage(&state, &stage_id).await?;
    let points = read_hysteresis_points(&state, &stage.stage_id).await?;
    let point = points
        .into_iter()
        .find(|point| u32::try_from(point.point_id).ok() == Some(request.point_id))
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "hysteresis point {} not found for stage {}",
                request.point_id, stage.stage_id
            ))
        })?;
    let bookmark_id = hysteresis_bookmark_id(&stage.stage_id, request.point_id);
    let label = request
        .label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "Point {} ({:.3} mT)",
                request.point_id, point.field_value_m_t
            )
        });
    let bookmark = HysteresisBookmarkSchema {
        bookmark_id: bookmark_id.clone(),
        stage_id: stage.stage_id.clone(),
        point_id: request.point_id,
        label,
        resource_ref: format!(
            "/v2/sessions/current/analysis/hysteresis/{}/steps/{}",
            stage.stage_id, request.point_id
        ),
        selection_ref: format!(
            "hysteresis-bookmark:{}:{}",
            stage.stage_id, request.point_id
        ),
        created_at_unix_ms: unix_time_millis_now().to_string(),
        field_value_m_t: point.field_value_m_t,
        status: point.status,
        snapshot_id: point.snapshot_id,
        snapshot_resource_ref: point
            .snapshot_vector_resource_ref
            .or(point.snapshot_resource_ref),
        field_orientation: point.field_orientation,
        measurement_axis: point.measurement_axis,
    };

    // Serialize the final mutation with session transitions. The first
    // validation rejects a stale read before it reaches the store, while the
    // transition guard closes the race between validation and the write.
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let mut guard = state.current_hysteresis_bookmarks.write().await;
    let store =
        guard
            .entry(stage.stage_id.clone())
            .or_insert_with(|| HysteresisBookmarkStageStore {
                revision: stage.revision,
                bookmarks: BTreeMap::new(),
            });
    store.revision = store.revision.max(stage.revision).saturating_add(1);
    store.bookmarks.insert(bookmark_id, bookmark);
    let resource = hysteresis_bookmarks_resource_from_store(&stage, Some(&*store));
    drop(guard);
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

pub(crate) async fn hysteresis_bookmarks_resource(
    state: &Arc<AppState>,
    stage: &crate::router_v2::handlers::simulation::runtime::HysteresisSceneStage,
) -> HysteresisBookmarksResource {
    let guard = state.current_hysteresis_bookmarks.read().await;
    hysteresis_bookmarks_resource_from_store(stage, guard.get(&stage.stage_id))
}

fn hysteresis_bookmarks_resource_from_store(
    stage: &crate::router_v2::handlers::simulation::runtime::HysteresisSceneStage,
    store: Option<&HysteresisBookmarkStageStore>,
) -> HysteresisBookmarksResource {
    HysteresisBookmarksResource {
        revision: store.map_or(stage.revision, |store| store.revision.max(stage.revision)),
        stage_id: stage.stage_id.clone(),
        stage_index: stage.stage_index,
        bookmarks: store
            .map(|store| store.bookmarks.values().cloned().collect())
            .unwrap_or_default(),
    }
}

fn hysteresis_bookmark_id(stage_id: &str, point_id: u32) -> String {
    format!("{stage_id}:bookmark:{point_id}")
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis-family/{stage_id}",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Angular hysteresis family series grouped by orientation", body = HysteresisAngularFamilyResource),
        (status = 404, description = "Angular hysteresis family not found"),
    ),
    tag = "analysis"
)]
pub async fn get_angular_family(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisAngularFamilyResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let stage = resolve_hysteresis_scene_stage(&state, &stage_id).await?;
    let metrics = match read_typed_stage_artifact::<HysteresisMetricsSchema>(
        &state,
        &stage.stage_id,
        "hysteresis_metrics.json",
    )
    .await
    {
        Ok(metrics) => Some(metrics),
        Err(error) if is_missing_stage_artifact(&error, "hysteresis_metrics.json") => None,
        Err(error) => return Err(error),
    };
    if let Some((manifest_path, artifact)) =
        read_optional_typed_stage_artifact_with_path::<HysteresisAngularFamilyArtifact>(
            &state,
            &stage.stage_id,
            "hysteresis_angular_family.json",
        )
        .await?
    {
        let manifest_base_dir = manifest_path.parent().unwrap_or_else(|| FsPath::new(""));
        let active_variant_id = artifact.active_variant_id.clone();
        let mut series = Vec::new();
        for variant in artifact.variants.into_iter() {
            let is_active_variant = active_variant_id
                .as_deref()
                .is_some_and(|active| active == variant.variant_id);
            let variant_points = if let Some(points_path) = variant.points_path.as_deref() {
                annotate_hysteresis_points(
                    read_typed_hysteresis_artifact_relative_to(manifest_base_dir, points_path)?,
                    manifest_base_dir,
                    Some(&stage.stage_id),
                )
            } else if is_active_variant {
                read_hysteresis_points_if_available(&state, &stage.stage_id).await?
            } else {
                Vec::new()
            };
            let variant_metrics = if let Some(metrics_path) = variant.metrics_path.as_deref() {
                Some(read_typed_hysteresis_artifact_relative_to(
                    manifest_base_dir,
                    metrics_path,
                )?)
            } else if is_active_variant {
                metrics.clone()
            } else {
                None
            };
            series.push(HysteresisAngularFamilySeriesSchema {
                points_resource_ref: hysteresis_family_variant_points_resource_ref(
                    &stage.stage_id,
                    &variant.variant_id,
                ),
                variant_id: variant.variant_id,
                label: (!variant.label.is_empty()).then_some(variant.label),
                orientation: variant.orientation,
                measurement_axis: Some(variant.measurement_axis),
                data_status: variant.data_status,
                point_count: if !variant_points.is_empty() {
                    variant_points.len() as u32
                } else {
                    variant.point_count as u32
                },
                metrics: variant_metrics,
                points: variant_points,
            });
        }
        let resource = HysteresisAngularFamilyResource {
            revision: stage.revision,
            stage_id: stage.stage_id,
            stage_index: stage.stage_index,
            family_id: artifact.family_id,
            label: (!artifact.label.is_empty()).then_some(artifact.label),
            active_variant_id,
            series,
        };
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(Json(resource));
    }

    let Some(family_value) = stage.value.get("angular_family") else {
        return Err(ApiError::not_found(format!(
            "hysteresis stage '{}' has no angular family",
            stage.stage_id
        )));
    };
    let points = read_hysteresis_points(&state, &stage.stage_id).await?;
    let Some(family) = family_value.as_object() else {
        return Err(ApiError::internal(
            "hysteresis angular_family is not an object",
        ));
    };
    let Some(variants) = family.get("variants").and_then(Value::as_array) else {
        return Err(ApiError::internal(
            "hysteresis angular_family.variants is not an array",
        ));
    };
    let active_orientation = stage.value.get("orientation");
    let active_variant_id = variants.iter().find_map(|variant| {
        let variant = variant.as_object()?;
        let orientation = variant.get("orientation")?;
        if active_orientation.is_some_and(|active| active == orientation) {
            variant
                .get("variant_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        }
    });

    let mut series = Vec::new();
    for variant in variants {
        let Some(variant) = variant.as_object() else {
            return Err(ApiError::internal(
                "hysteresis angular_family variant is not an object",
            ));
        };
        let variant_id = variant
            .get("variant_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ApiError::internal("hysteresis angular_family variant_id is not a string")
            })?
            .to_string();
        let orientation = variant.get("orientation").cloned().ok_or_else(|| {
            ApiError::internal("hysteresis angular_family variant orientation is missing")
        })?;
        let is_active_variant = active_variant_id
            .as_deref()
            .is_some_and(|active| active == variant_id);
        let variant_points = if is_active_variant {
            points.clone()
        } else {
            Vec::new()
        };
        series.push(HysteresisAngularFamilySeriesSchema {
            points_resource_ref: hysteresis_family_variant_points_resource_ref(
                &stage.stage_id,
                &variant_id,
            ),
            variant_id,
            label: variant
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string),
            orientation,
            measurement_axis: variant.get("measurement_axis").cloned(),
            data_status: if is_active_variant {
                "computed_active_stage".to_string()
            } else {
                "pending_run".to_string()
            },
            point_count: variant_points.len() as u32,
            metrics: if is_active_variant {
                metrics.clone()
            } else {
                None
            },
            points: variant_points,
        });
    }

    let resource = HysteresisAngularFamilyResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        family_id: family
            .get("family_id")
            .and_then(Value::as_str)
            .unwrap_or("angular_family")
            .to_string(),
        label: family
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_string),
        active_variant_id,
        series,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis-family/{stage_id}/variants/{variant_id}/points",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
        ("variant_id" = String, Path, description = "Angular family variant identifier"),
    ),
    responses(
        (status = 200, description = "Hysteresis points for one angular-family variant", body = Vec<HysteresisPointSchema>),
        (status = 404, description = "Angular hysteresis family variant not found"),
    ),
    tag = "analysis"
)]
pub async fn get_angular_family_variant_points(
    State(state): State<Arc<AppState>>,
    Path((stage_id, variant_id)): Path<(String, String)>,
) -> Result<Json<Vec<HysteresisPointSchema>>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let points = read_hysteresis_family_variant_points(&state, &stage_id, &variant_id).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(points))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/minor-loops",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned minor loops resource", body = HysteresisMinorLoopsResource),
    ),
    tag = "analysis"
)]
pub async fn get_minor_loops(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisMinorLoopsResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let minor_loops = match read_optional_typed_stage_artifact_with_path::<
        Vec<HysteresisMinorLoopSchema>,
    >(&state, &stage_id, "hysteresis_minor_loops.json")
    .await
    {
        Ok(Some((path, minor_loops))) => {
            let stage_points = read_hysteresis_points(&state, &stage_id).await?;
            annotate_minor_loops(
                minor_loops,
                &stage_points,
                path.parent().unwrap_or_else(|| FsPath::new("")),
                Some(&stage_id),
            )
        }
        Ok(None) => Vec::new(),
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => Vec::new(),
        Err(error) => return Err(error),
    };
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisMinorLoopsResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        minor_loops,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/reversal-fields",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned reversal fields resource", body = HysteresisReversalFieldsResource),
    ),
    tag = "analysis"
)]
pub async fn get_reversal_fields(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisReversalFieldsResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let points = read_hysteresis_points(&state, &stage_id).await?;
    let mut reversal_fields = Vec::new();
    if points.len() >= 3 {
        for i in 1..(points.len() - 1) {
            let prev = points[i - 1].field_value_m_t;
            let curr = points[i].field_value_m_t;
            let next = points[i + 1].field_value_m_t;
            if (curr - prev) * (next - curr) < 0.0 {
                let mut point = points[i].clone();
                point.is_reversal_field = Some(true);
                point.reversal_index = Some(reversal_fields.len() as u32);
                point.recoil_start_point_id = Some(point.point_id);
                reversal_fields.push(point);
            }
        }
    }
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisReversalFieldsResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        reversal_fields,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/steps/{point_id}",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
        ("point_id" = usize, Path, description = "Hysteresis point index"),
    ),
    responses(
        (status = 200, description = "Hysteresis point details", body = HysteresisPointSchema),
        (status = 404, description = "Hysteresis point not found"),
    ),
    tag = "analysis"
)]
pub async fn get_point_by_id(
    State(state): State<Arc<AppState>>,
    Path((stage_id, point_id)): Path<(String, usize)>,
) -> Result<Json<HysteresisPointSchema>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let points = read_hysteresis_points(&state, &stage_id).await?;
    let point = points.into_iter().find(|point| point.point_id == point_id);
    let point = point.ok_or_else(|| {
        ApiError::not_found(format!(
            "point {} not found in stage {}",
            point_id, stage_id
        ))
    })?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(point))
}

fn branch_id_for_direction(direction: i32) -> &'static str {
    if direction == 1 {
        "ascending"
    } else if direction == -1 {
        "descending"
    } else {
        "unknown"
    }
}

fn infer_hysteresis_branch_segments(
    points: &[HysteresisPointSchema],
) -> Vec<(u32, i32, Vec<HysteresisPointSchema>)> {
    if points.is_empty() {
        return Vec::new();
    }

    let mut branches = Vec::new();
    let mut current_points = Vec::new();
    let mut current_direction = 0; // 1 = ascending, -1 = descending, 0 = unknown

    for (idx, point) in points.iter().enumerate() {
        let field_val = point.field_value_m_t;
        if idx == 0 {
            current_points.push(point.clone());
        } else {
            let prev_field_val = points[idx - 1].field_value_m_t;
            let dir = if field_val > prev_field_val {
                1
            } else if field_val < prev_field_val {
                -1
            } else {
                0
            };
            if dir != 0 {
                if current_direction == 0 {
                    current_direction = dir;
                } else if dir != current_direction {
                    branches.push((branches.len() as u32, current_direction, current_points));
                    current_points = points
                        .get(idx.saturating_sub(1))
                        .cloned()
                        .into_iter()
                        .collect();
                    current_direction = dir;
                }
            }
            current_points.push(point.clone());
        }
    }
    if !current_points.is_empty() {
        branches.push((branches.len() as u32, current_direction, current_points));
    }
    branches
}

fn is_virgin_point_schema(point: &HysteresisPointSchema) -> bool {
    point
        .protocol_role
        .as_deref()
        .is_some_and(|role| role.to_ascii_lowercase().contains("virgin") || role.eq_ignore_ascii_case("initial"))
        || point
            .segment_id
            .as_deref()
            .is_some_and(|seg| seg.to_ascii_lowercase().starts_with("virgin") || seg.to_ascii_lowercase().starts_with("initial"))
        || point
            .branch_id
            .as_deref()
            .is_some_and(|bid| bid.to_ascii_lowercase().contains("virgin") || bid.to_ascii_lowercase().contains("initial"))
}

fn is_inferred_virgin_branch_segments(
    segments: &[(u32, i32, Vec<HysteresisPointSchema>)],
) -> bool {
    if segments.len() < 3 {
        return false;
    }
    let (_, dir0, pts0) = &segments[0];
    let (_, dir1, pts1) = &segments[1];
    let (_, dir2, pts2) = &segments[2];
    if *dir0 == 0 || *dir1 != -*dir0 || *dir2 != *dir0 || pts0.len() < 2 || pts1.len() < 2 || pts2.len() < 2 {
        return false;
    }
    let max_abs = segments
        .iter()
        .flat_map(|(_, _, pts)| pts.iter().map(|p| p.field_value_m_t.abs()))
        .fold(0.0_f64, f64::max);
    if max_abs <= 1e-12 {
        return false;
    }
    let h_start = pts0.first().map(|p| p.field_value_m_t).unwrap_or(0.0);
    let h_peak1 = pts0.last().map(|p| p.field_value_m_t).unwrap_or(0.0);
    let h_peak2 = pts1.last().map(|p| p.field_value_m_t).unwrap_or(0.0);
    let h_end = pts2.last().map(|p| p.field_value_m_t).unwrap_or(0.0);
    h_start.abs() <= 0.05 * max_abs
        && h_peak1.abs() >= 0.8 * max_abs
        && h_peak1 * h_peak2 < 0.0
        && (h_end - h_peak1).abs() <= 0.25 * (h_peak1 - h_peak2).abs()
}

fn build_branch_schema(
    branch_index: u32,
    direction: i32,
    mut points: Vec<HysteresisPointSchema>,
    stage_id: Option<&str>,
) -> HysteresisBranchSchema {
    let explicit_virgin = points.iter().take(points.len().saturating_sub(1).max(1)).any(is_virgin_point_schema);
    let branch_id = if explicit_virgin {
        "virgin".to_string()
    } else {
        branch_id_for_direction(direction).to_string()
    };
    let branch_role = if explicit_virgin {
        "virgin".to_string()
    } else {
        branch_role_for_direction(direction).to_string()
    };
    let default_segment_id = if explicit_virgin {
        "virgin_0".to_string()
    } else {
        format!("{branch_role}_{branch_index}")
    };
    let default_loop_id = if explicit_virgin {
        "virgin".to_string()
    } else {
        "major_loop_0".to_string()
    };
    for point in &mut points {
        point.branch_id = Some(branch_id.clone());
        point.branch_index = Some(branch_index);
        if explicit_virgin || !is_virgin_point_schema(point) {
            point.protocol_role = Some(branch_role.clone());
        } else {
            point.protocol_role = Some(branch_role.clone());
        }
        if point.segment_id.is_none() {
            point.segment_id = Some(default_segment_id.clone());
        }
        if point.loop_id.is_none() {
            point.loop_id = Some(default_loop_id.clone());
        }
        point.branch_ids = Some(vec![branch_id.clone()]);
        if let Some(snapshot_id) = point.snapshot_id.clone() {
            annotate_hysteresis_snapshot_refs(point, &snapshot_id, FsPath::new(""), stage_id);
        }
    }
    let first = points.first();
    let last = points.last();
    HysteresisBranchSchema {
        branch_id,
        branch_index,
        branch_role,
        direction,
        point_count: points.len() as u32,
        start_point_id: first.map(|point| point.point_id).unwrap_or_default(),
        end_point_id: last.map(|point| point.point_id).unwrap_or_default(),
        start_field_m_t: first.map(|point| point.field_value_m_t).unwrap_or_default(),
        end_field_m_t: last.map(|point| point.field_value_m_t).unwrap_or_default(),
        parent_branch_id: None,
        minor_loop_id: None,
        points,
    }
}

fn branch_role_for_direction(direction: i32) -> &'static str {
    if direction == 1 {
        "forward"
    } else if direction == -1 {
        "return"
    } else {
        "unknown"
    }
}

fn annotate_minor_loops(
    minor_loops: Vec<HysteresisMinorLoopSchema>,
    stage_points: &[HysteresisPointSchema],
    artifact_base_dir: &FsPath,
    stage_id: Option<&str>,
) -> Vec<HysteresisMinorLoopSchema> {
    minor_loops
        .into_iter()
        .map(|mut loop_result| {
            let loop_id = loop_result.loop_id.clone();
            let mut points =
                annotate_hysteresis_points(loop_result.points, artifact_base_dir, stage_id);
            for point in &mut points {
                point.minor_loop_id = Some(loop_id.clone());
                point.protocol_role = Some("minor".to_string());
            }

            let reversal_point_id = loop_result
                .reversal_point_id
                .or_else(|| points.first().map(|point| point.point_id));
            let return_point_id = loop_result
                .return_point_id
                .or_else(|| points.last().map(|point| point.point_id));
            let closure_status = loop_result.closure_status.or_else(|| {
                points.last().map(|last| {
                    if same_m_t(last.field_value_m_t, loop_result.return_field_m_t) {
                        "returned".to_string()
                    } else {
                        "open".to_string()
                    }
                })
            });
            let closure_error_m_parallel = loop_result
                .closure_error_m_parallel
                .or_else(|| minor_loop_closure_error_m_parallel(&points));
            let recoil_susceptibility = loop_result
                .recoil_susceptibility
                .or_else(|| minor_loop_recoil_susceptibility(&points));
            let minor_loop_area = loop_result
                .minor_loop_area
                .or_else(|| minor_loop_area_m_parallel(&points));

            loop_result.parent_branch_id = loop_result.parent_branch_id.or_else(|| {
                reversal_point_id
                    .and_then(|point_id| {
                        stage_points
                            .iter()
                            .find(|point| point.point_id == point_id)
                            .and_then(|point| point.branch_id.clone())
                    })
                    .or_else(|| points.first().and_then(|point| point.branch_id.clone()))
            });
            loop_result.reversal_point_id = reversal_point_id;
            loop_result.return_point_id = return_point_id;
            loop_result.policy = loop_result
                .policy
                .or_else(|| Some("branch_only".to_string()));
            loop_result.closure_status = closure_status;
            loop_result.closure_error_m_parallel = closure_error_m_parallel;
            loop_result.recoil_susceptibility = recoil_susceptibility;
            loop_result.minor_loop_area = minor_loop_area;
            loop_result.points = points;
            loop_result
        })
        .collect()
}

fn minor_loop_closure_error_m_parallel(points: &[HysteresisPointSchema]) -> Option<f64> {
    let first = points.first()?;
    let last = points.last()?;
    Some((last.m_parallel - first.m_parallel).abs())
}

fn minor_loop_recoil_susceptibility(points: &[HysteresisPointSchema]) -> Option<f64> {
    let first = points.first()?;
    let second = points.get(1)?;
    let delta_h = second.field_value_m_t - first.field_value_m_t;
    if delta_h.abs() <= 1e-12 {
        None
    } else {
        Some((second.m_parallel - first.m_parallel) / delta_h)
    }
}

fn minor_loop_area_m_parallel(points: &[HysteresisPointSchema]) -> Option<f64> {
    if points.len() < 2 {
        return None;
    }
    let area = points
        .windows(2)
        .map(|window| {
            let left = &window[0];
            let right = &window[1];
            0.5 * (left.m_parallel + right.m_parallel)
                * (right.field_value_m_t - left.field_value_m_t)
        })
        .sum::<f64>()
        .abs();
    Some(area)
}

fn same_m_t(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-9
}

// ============================================================================
// Sessionless / Run-Scoped Hysteresis Readers (No Active Live Session Required)
// ============================================================================

pub(crate) fn stage_index_from_id(stage_id: &str) -> u32 {
    if let Ok(idx) = stage_id.parse::<u32>() {
        return idx;
    }
    if let Some(rest) = stage_id
        .strip_prefix("stage_")
        .or_else(|| stage_id.strip_prefix("stage-"))
    {
        if let Ok(idx) = rest.parse::<u32>() {
            return idx;
        }
    }
    0
}

fn validate_stage_id_segment(stage_id: &str) -> Result<(), ApiError> {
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
            "invalid hysteresis stage_id '{stage_id}'"
        )));
    }
    Ok(())
}

fn explicit_stage_index_from_id(stage_id: &str) -> Option<u32> {
    if let Ok(idx) = stage_id.parse::<u32>() {
        return Some(idx);
    }
    if let Some(rest) = stage_id
        .strip_prefix("stage_")
        .or_else(|| stage_id.strip_prefix("stage-"))
    {
        let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if !digits.is_empty() {
            if let Ok(idx) = digits.parse::<u32>() {
                return Some(idx);
            }
        }
    }
    None
}

fn artifact_search_roots(artifact_dir: &FsPath) -> Vec<PathBuf> {
    let mut roots = vec![artifact_dir.to_path_buf()];
    if artifact_dir.file_name().and_then(|name| name.to_str()) == Some("artifacts") {
        if let Some(parent) = artifact_dir.parent() {
            if parent != artifact_dir {
                roots.push(parent.to_path_buf());
            }
        }
    }
    roots
}

fn stage_dir_matches_explicit_index(dir_name: &str, idx: u32) -> bool {
    let prefixes = [
        format!("stage_{idx:02}_"),
        format!("stage_{idx:04}_"),
        format!("stage_{idx}_"),
        format!("stage-{idx:03}"),
    ];
    dir_name == format!("stage_{idx:02}")
        || dir_name == format!("stage_{idx:04}")
        || dir_name == format!("stage_{idx}")
        || dir_name == format!("stage-{idx:03}")
        || prefixes.iter().any(|prefix| dir_name.starts_with(prefix))
}

pub(crate) fn resolve_stage_artifact_path_in_dir(
    artifact_dir: &FsPath,
    stage_id: &str,
    filename: &str,
) -> Result<Option<PathBuf>, ApiError> {
    validate_stage_id_segment(stage_id)?;
    let roots = artifact_search_roots(artifact_dir);
    let mut direct_candidates = Vec::new();
    for root in &roots {
        direct_candidates.push(root.join("stages").join(stage_id).join(filename));
        direct_candidates.push(root.join("hysteresis").join(stage_id).join(filename));
        direct_candidates.push(root.join(stage_id).join(filename));
        direct_candidates.push(root.join(filename));
    }
    for candidate in direct_candidates {
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }

    // Collect nested stage directories (including sibling `<run_root>/stages/stage_XX_*`
    // when `artifact_dir` points at `<run_root>/artifacts`).
    let mut nested_matches: Vec<(String, PathBuf)> = Vec::new();
    for root in &roots {
        for container in ["stages", "hysteresis"] {
            let parent = root.join(container);
            let Ok(entries) = std::fs::read_dir(&parent) else {
                continue;
            };
            let mut dir_entries: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect();
            dir_entries.sort();
            for dir_path in dir_entries {
                let candidate = dir_path.join(filename);
                if candidate.is_file() {
                    if let Some(dir_name) = dir_path.file_name().and_then(|n| n.to_str()) {
                        nested_matches.push((dir_name.to_owned(), candidate));
                    }
                }
            }
        }
    }

    // 1. Exact or suffix match on stage directory leaf (e.g. `stage_01_hysteresis-1`).
    let suffix_under = format!("_{stage_id}");
    let suffix_dash = format!("-{stage_id}");
    if let Some((_, path)) = nested_matches.iter().find(|(name, _)| {
        name == stage_id || name.ends_with(&suffix_under) || name.ends_with(&suffix_dash)
    }) {
        return Ok(Some(path.clone()));
    }

    // 2. Explicit numeric stage index match (e.g. `stage_1` / `1` -> `stage_01_flat_hysteresis`).
    if let Some(idx) = explicit_stage_index_from_id(stage_id) {
        if let Some((_, path)) = nested_matches
            .iter()
            .find(|(name, _)| stage_dir_matches_explicit_index(name, idx))
        {
            return Ok(Some(path.clone()));
        }
    }

    // 3. Support sole nested stage directory fallback for generic or hysteresis stage ids.
    let allow_sole_fallback = matches!(
        stage_id,
        "0" | "stage_0" | "stage-000" | "stage:hysteresis" | "default" | "hysteresis"
    ) || stage_id.starts_with("hysteresis-")
        || stage_id.starts_with("hysteresis_")
        || stage_id.starts_with("hyst_");
    if allow_sole_fallback && nested_matches.len() == 1 {
        return Ok(Some(nested_matches.remove(0).1));
    }

    Ok(None)
}

fn read_json_artifact_in_dir<T: serde::de::DeserializeOwned>(
    artifact_dir: &FsPath,
    stage_id: &str,
    filename: &str,
) -> Result<Option<(PathBuf, T)>, ApiError> {
    let Some(path) = resolve_stage_artifact_path_in_dir(artifact_dir, stage_id, filename)? else {
        return Ok(None);
    };
    let content = std::fs::read_to_string(&path).map_err(|error| {
        ApiError::internal(format!(
            "failed to read hysteresis artifact '{}': {error}",
            path.display()
        ))
    })?;
    let parsed = serde_json::from_str::<T>(&content).map_err(|error| {
        ApiError::unprocessable(format!(
            "failed to parse hysteresis artifact '{}': {error}",
            filename
        ))
    })?;
    Ok(Some((path, parsed)))
}

pub(crate) fn read_hysteresis_points_in_dir(
    artifact_dir: &FsPath,
    run_id: &str,
    stage_id: &str,
    folder_path: Option<&str>,
) -> Result<Vec<HysteresisPointSchema>, ApiError> {
    let Some((path, points)) = read_json_artifact_in_dir::<Vec<HysteresisPointSchema>>(
        artifact_dir,
        stage_id,
        "hysteresis_points.json",
    )?
    else {
        return Ok(Vec::new());
    };
    let base_dir = path.parent().unwrap_or(artifact_dir);
    Ok(annotate_hysteresis_points_with_scope(
        points,
        base_dir,
        Some(stage_id),
        Some((run_id, folder_path)),
    ))
}

fn synthesize_partial_hysteresis_metrics(
    points: &[HysteresisPointSchema],
) -> HysteresisMetricsSchema {
    let mut h_c_plus: Option<f64> = None;
    let mut h_c_minus: Option<f64> = None;
    let mut m_r_plus: Option<f64> = None;
    let mut m_r_minus: Option<f64> = None;

    for pair in points.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        if (a.m_parallel <= 0.0 && b.m_parallel >= 0.0)
            || (a.m_parallel >= 0.0 && b.m_parallel <= 0.0)
        {
            let dm = b.m_parallel - a.m_parallel;
            let h_cross = if dm.abs() > 1e-12 {
                a.field_value_m_t - a.m_parallel * (b.field_value_m_t - a.field_value_m_t) / dm
            } else {
                0.5 * (a.field_value_m_t + b.field_value_m_t)
            };
            if h_cross >= 0.0 {
                h_c_plus.get_or_insert(h_cross);
            } else {
                h_c_minus.get_or_insert(h_cross);
            }
        }
        if (a.field_value_m_t <= 0.0 && b.field_value_m_t >= 0.0)
            || (a.field_value_m_t >= 0.0 && b.field_value_m_t <= 0.0)
        {
            let dh = b.field_value_m_t - a.field_value_m_t;
            let m_zero = if dh.abs() > 1e-12 {
                a.m_parallel - a.field_value_m_t * (b.m_parallel - a.m_parallel) / dh
            } else {
                0.5 * (a.m_parallel + b.m_parallel)
            };
            if m_zero >= 0.0 {
                m_r_plus.get_or_insert(m_zero);
            } else {
                m_r_minus.get_or_insert(m_zero);
            }
        }
    }

    let h_c = match (h_c_plus, h_c_minus) {
        (Some(p), Some(m)) => Some(0.5 * (p - m)),
        (Some(p), None) => Some(p.abs()),
        (None, Some(m)) => Some(m.abs()),
        (None, None) => None,
    };
    let h_eb = match (h_c_plus, h_c_minus) {
        (Some(p), Some(m)) => Some(0.5 * (p + m)),
        _ => None,
    };
    let loop_area = minor_loop_area_m_parallel(points).unwrap_or(0.0);

    HysteresisMetricsSchema {
        h_c_plus,
        h_c_minus,
        h_c,
        h_eb,
        m_r_plus,
        m_r_minus,
        loop_area,
        magnetization_average_weighting: "uniform_sample_average".to_string(),
        saturation_status: "partial".to_string(),
        saturation_preparation_field_m_t: None,
        metric_statuses: BTreeMap::new(),
        loop_closure_summary: None,
        max_differential_susceptibility: None,
        switching_field_candidates: Vec::new(),
        warnings: vec![
            "hysteresis_metrics.json missing; metrics derived from partial hysteresis_points.json"
                .to_string(),
        ],
        convergence_quality_summary: None,
        auto_field_resolution: None,
    }
}

pub(crate) fn read_hysteresis_metrics_in_dir(
    artifact_dir: &FsPath,
    run_id: &str,
    stage_id: &str,
    folder_path: Option<&str>,
) -> Result<HysteresisMetricsSchema, ApiError> {
    if let Some((_path, metrics)) = read_json_artifact_in_dir::<HysteresisMetricsSchema>(
        artifact_dir,
        stage_id,
        "hysteresis_metrics.json",
    )? {
        return Ok(metrics);
    }
    let points = read_hysteresis_points_in_dir(artifact_dir, run_id, stage_id, folder_path)?;
    if !points.is_empty() {
        return Ok(synthesize_partial_hysteresis_metrics(&points));
    }
    Err(ApiError::not_found(format!(
        "hysteresis metrics not found for stage '{stage_id}' in run '{run_id}'"
    )))
}

pub(crate) fn read_hysteresis_branches_in_dir(
    artifact_dir: &FsPath,
    run_id: &str,
    stage_id: &str,
    folder_path: Option<&str>,
) -> Result<Vec<HysteresisBranchSchema>, ApiError> {
    let points = read_hysteresis_points_in_dir(artifact_dir, run_id, stage_id, folder_path)?;
    let mut branches = Vec::new();
    if !points.is_empty() {
        for (branch_index, direction, branch_points) in infer_hysteresis_branch_segments(&points) {
            let mut branch = build_branch_schema(branch_index, direction, branch_points, Some(stage_id));
            for point in &mut branch.points {
                if let Some(snapshot_id) = point.snapshot_id.clone() {
                    annotate_hysteresis_snapshot_refs_with_scope(
                        point,
                        &snapshot_id,
                        artifact_dir,
                        Some(stage_id),
                        Some((run_id, folder_path)),
                    );
                }
            }
            branches.push(branch);
        }
    }
    Ok(branches)
}

pub(crate) fn read_hysteresis_minor_loops_in_dir(
    artifact_dir: &FsPath,
    run_id: &str,
    stage_id: &str,
    folder_path: Option<&str>,
) -> Result<Vec<HysteresisMinorLoopSchema>, ApiError> {
    let Some((path, minor_loops)) = read_json_artifact_in_dir::<Vec<HysteresisMinorLoopSchema>>(
        artifact_dir,
        stage_id,
        "hysteresis_minor_loops.json",
    )?
    else {
        return Ok(Vec::new());
    };
    let stage_points = read_hysteresis_points_in_dir(artifact_dir, run_id, stage_id, folder_path)?;
    let base_dir = path.parent().unwrap_or(artifact_dir);
    let mut annotated = annotate_minor_loops(minor_loops, &stage_points, base_dir, Some(stage_id));
    for minor_loop in &mut annotated {
        for point in &mut minor_loop.points {
            if let Some(snapshot_id) = point.snapshot_id.clone() {
                annotate_hysteresis_snapshot_refs_with_scope(
                    point,
                    &snapshot_id,
                    base_dir,
                    Some(stage_id),
                    Some((run_id, folder_path)),
                );
            }
        }
    }
    Ok(annotated)
}

pub(crate) fn read_hysteresis_point_by_id_in_dir(
    artifact_dir: &FsPath,
    run_id: &str,
    stage_id: &str,
    point_id: usize,
    folder_path: Option<&str>,
) -> Result<HysteresisPointSchema, ApiError> {
    let points = read_hysteresis_points_in_dir(artifact_dir, run_id, stage_id, folder_path)?;
    points
        .into_iter()
        .find(|point| point.point_id == point_id)
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "point {point_id} not found in stage '{stage_id}' of run '{run_id}'"
            ))
        })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/settle-trace",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned stage-level settle trace resource", body = HysteresisSettleTraceResource),
        (status = 404, description = "Settle trace not found"),
    ),
    tag = "analysis"
)]
pub async fn get_stage_settle_trace(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisSettleTraceResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let settle_trace: Vec<HysteresisSettleTraceEntrySchema> =
        read_typed_stage_artifact(&state, &stage_id, "hysteresis_settle_trace.json").await?;
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let resource = HysteresisSettleTraceResource {
        revision: stage.revision,
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        settle_trace,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/steps/{point_id}/settle-trace",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
        ("point_id" = usize, Path, description = "Hysteresis point index"),
    ),
    responses(
        (status = 200, description = "Settle trace for a point", body = Vec<HysteresisSettleTraceEntrySchema>),
    ),
    tag = "analysis"
)]
pub async fn get_settle_trace(
    State(state): State<Arc<AppState>>,
    Path((stage_id, point_id)): Path<(String, usize)>,
) -> Result<Json<Vec<HysteresisSettleTraceEntrySchema>>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let trace: Vec<HysteresisSettleTraceEntrySchema> =
        read_typed_stage_artifact(&state, &stage_id, "hysteresis_settle_trace.json").await?;
    let point_trace = trace
        .into_iter()
        .filter(|entry| entry.point_id == Some(point_id))
        .collect::<Vec<_>>();
    if point_trace.is_empty() {
        return Err(ApiError::not_found(format!(
            "settle trace for point {} not found in stage {}",
            point_id, stage_id
        )));
    }
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(point_trace))
}

const HYSTERESIS_SUPERVISOR_LOG_SCHEMA_VERSION: &str = "fullmag.hysteresis_supervisor_log.v1";
const HYSTERESIS_SUPERVISOR_SUMMARY_SCHEMA_VERSION: &str =
    "fullmag.hysteresis_supervisor_summary.v1";
const HYSTERESIS_SUPERVISOR_VARIANT_SCHEMA_VERSION: &str =
    "fullmag.hysteresis_supervisor_comparison_variant.v1";

#[derive(Debug, serde::Deserialize)]
struct PersistedSupervisorLogWrapper {
    #[allow(dead_code)]
    #[serde(default)]
    schema_version: Option<String>,
    #[serde(default)]
    events: Vec<HysteresisSupervisorEventSchema>,
}

fn parse_supervisor_log_json(raw: &str) -> Result<Vec<HysteresisSupervisorEventSchema>, ApiError> {
    if let Ok(wrapped) = serde_json::from_str::<PersistedSupervisorLogWrapper>(raw) {
        return Ok(wrapped.events);
    }
    serde_json::from_str::<Vec<HysteresisSupervisorEventSchema>>(raw).map_err(|error| {
        ApiError::unprocessable(format!(
            "failed to parse hysteresis_supervisor_log.json: {error}"
        ))
    })
}

fn parse_supervisor_live_jsonl(raw: &str) -> Vec<HysteresisSupervisorEventSchema> {
    raw.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            serde_json::from_str::<HysteresisSupervisorEventSchema>(trimmed).ok()
        })
        .collect()
}

fn synthesize_live_supervisor_summary(
    events: &[HysteresisSupervisorEventSchema],
) -> Option<HysteresisSupervisorSummarySchema> {
    if events.is_empty() {
        return None;
    }
    let mut summary = HysteresisSupervisorSummarySchema {
        schema_version: HYSTERESIS_SUPERVISOR_SUMMARY_SCHEMA_VERSION.to_owned(),
        mode: "live".to_owned(),
        regime: "deterministic_zero_k".to_owned(),
        energy_lyapunov_enabled: true,
        energy_lyapunov_disabled_reason: None,
        thermal_kick_qualified: false,
        thermal_kick_unavailable_reason: None,
        preflight_symmetry_risk: false,
        preflight_realism_applied: Vec::new(),
        rollbacks: 0,
        step_shrinks: 0,
        step_grows: 0,
        solver_escalations: 0,
        saddle_probes: 0,
        saddle_escapes: 0,
        minima_certified: 0,
        thermal_kicks: 0,
        advisories: 0,
        estimated_points_saved: 0,
        restarts: 0,
        accepted_points: 0,
        rejected_candidates: 0,
        budget_caps_hit: 0,
        ring_buffer_slot_count: 0,
        log_path: None,
        summary_path: None,
        live_sidecar_path: Some("hysteresis_supervisor_live.jsonl".to_owned()),
    };
    for event in events {
        if event.detector == "isothermal" {
            summary.regime = "finite_temperature_isothermal".to_owned();
            summary.energy_lyapunov_enabled = false;
        }
        if event.detector == "preflight" && event.outcome == "advisory" {
            summary.preflight_symmetry_risk = true;
        }
        match event.action.as_str() {
            "rollback_and_shrink" => {
                summary.rollbacks += 1;
                summary.step_shrinks += 1;
            }
            "accelerate_step" => {
                summary.step_grows += 1;
            }
            "escalate_solver" => {
                summary.solver_escalations += 1;
            }
            "perturbation_probe" => {
                summary.saddle_probes += 1;
            }
            "thermal_kick_quench" => {
                summary.thermal_kicks += 1;
                summary.thermal_kick_qualified = true;
            }
            "advise" => {
                summary.advisories += 1;
            }
            "restart_with_realism" => {
                summary.restarts += 1;
            }
            "budget_cap" => {
                summary.budget_caps_hit += 1;
            }
            _ => {}
        }
        match event.outcome.as_str() {
            "accepted" => summary.accepted_points += 1,
            "rejected" => summary.rejected_candidates += 1,
            "saddle_escaped" => summary.saddle_escapes += 1,
            "minimum_certified" => summary.minima_certified += 1,
            "advisory" if event.action != "advise" => summary.advisories += 1,
            _ => {}
        }
    }
    Some(summary)
}

pub(crate) fn read_hysteresis_supervisor_log_in_dir(
    artifact_dir: &FsPath,
    stage_id: &str,
) -> Result<
    (
        Option<HysteresisSupervisorSummarySchema>,
        Vec<HysteresisSupervisorEventSchema>,
        bool,
    ),
    ApiError,
> {
    let persisted_log = resolve_stage_artifact_path_in_dir(
        artifact_dir,
        stage_id,
        "hysteresis_supervisor_log.json",
    )?;
    let persisted_summary = resolve_stage_artifact_path_in_dir(
        artifact_dir,
        stage_id,
        "hysteresis_supervisor_summary.json",
    )?;
    let live_sidecar = resolve_stage_artifact_path_in_dir(
        artifact_dir,
        stage_id,
        "hysteresis_supervisor_live.jsonl",
    )?;

    let summary = match persisted_summary {
        Some(path) => {
            let content = std::fs::read_to_string(&path).map_err(|error| {
                ApiError::internal(format!(
                    "failed to read hysteresis supervisor summary '{}': {error}",
                    path.display()
                ))
            })?;
            Some(
                serde_json::from_str::<HysteresisSupervisorSummarySchema>(&content).map_err(
                    |error| {
                        ApiError::unprocessable(format!(
                            "failed to parse hysteresis_supervisor_summary.json: {error}"
                        ))
                    },
                )?,
            )
        }
        None => None,
    };

    let persisted_events = match persisted_log {
        Some(path) => {
            let content = std::fs::read_to_string(&path).map_err(|error| {
                ApiError::internal(format!(
                    "failed to read hysteresis supervisor log '{}': {error}",
                    path.display()
                ))
            })?;
            Some(parse_supervisor_log_json(&content)?)
        }
        None => None,
    };

    let live_events = match live_sidecar {
        Some(path) => std::fs::read_to_string(&path)
            .ok()
            .map(|content| parse_supervisor_live_jsonl(&content)),
        None => None,
    };

    match (persisted_events, live_events) {
        (Some(persisted), Some(live)) if persisted.len() >= live.len() => {
            Ok((summary.or_else(|| synthesize_live_supervisor_summary(&persisted)), persisted, false))
        }
        (_, Some(live)) => {
            let synth = summary.or_else(|| synthesize_live_supervisor_summary(&live));
            Ok((synth, live, true))
        }
        (Some(persisted), None) => {
            Ok((summary.or_else(|| synthesize_live_supervisor_summary(&persisted)), persisted, false))
        }
        (None, None) => Ok((summary, Vec::new(), false)),
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-log",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    responses(
        (status = 200, description = "Revisioned hysteresis supervisor decision log and summary", body = HysteresisSupervisorLogResource),
        (status = 404, description = "Hysteresis stage not found"),
    ),
    tag = "analysis"
)]
pub async fn get_supervisor_log(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
) -> Result<Json<HysteresisSupervisorLogResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let stage = resolve_hysteresis_resource_stage_metadata(&state, &stage_id).await?;
    let stage_active = {
        let guard = state.current_live_state.read().await;
        guard
            .as_ref()
            .and_then(|snapshot| snapshot.stage_execution.as_ref())
            .is_some_and(|exec| {
                exec.stages.iter().enumerate().any(|(idx, record)| {
                    stage_identifier_matches(record, idx, &stage_id)
                        && record.status == StageLifecycleState::Running
                })
            })
    };
    let artifact_dir = require_current_live_artifact_dir(&state).await.ok();
    let (summary, events, sidecar_live) = match artifact_dir {
        Some(dir) => read_hysteresis_supervisor_log_in_dir(&dir, &stage_id)?,
        None => (None, Vec::new(), false),
    };
    let event_revision = events
        .last()
        .map(|ev| ev.seq.saturating_add(1))
        .unwrap_or(0);
    let resource = HysteresisSupervisorLogResource {
        schema_version: HYSTERESIS_SUPERVISOR_LOG_SCHEMA_VERSION.to_owned(),
        revision: stage.revision.max(event_revision),
        stage_id: stage.stage_id,
        stage_index: stage.stage_index,
        live: stage_active || sidecar_live,
        summary,
        events,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource))
}

fn default_comparison_grains_preset() -> Value {
    serde_json::json!({
        "grain_size_m": 25e-9,
        "seed": 1337,
        "ms_std_rel": 0.03,
        "ku1_std_rel": 0.05,
        "axis_distribution": "cone",
        "cone_angle_rad": 0.05,
        "gb_exchange_scale": 1.0,
    })
}

fn default_comparison_nucleation_spot() -> Value {
    serde_json::json!({
        "position_frac": [0.25, 0.25, 0.5],
        "radius_m": 20e-9,
        "parameter": "auto",
        "scale": 0.85,
    })
}

fn apply_comparison_variant_to_stage_object(
    stage_obj: &mut serde_json::Map<String, Value>,
    req: &HysteresisSupervisorComparisonVariantRequest,
) -> Result<(), ApiError> {
    let mut supervisor = stage_obj
        .get("supervisor")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            let mut map = serde_json::Map::new();
            map.insert("mode".to_owned(), Value::String("auto".to_owned()));
            map
        });
    match req.recommended_tool.as_str() {
        "voronoi_grains" => {
            supervisor.insert("mode".to_owned(), Value::String("custom".to_owned()));
            supervisor.insert(
                "grains_policy".to_owned(),
                Value::String("preflight_auto".to_owned()),
            );
            supervisor.insert(
                "grains_preset".to_owned(),
                req.grains_preset
                    .clone()
                    .unwrap_or_else(default_comparison_grains_preset),
            );
        }
        "nucleation_spot" => {
            supervisor.insert("mode".to_owned(), Value::String("custom".to_owned()));
            supervisor.insert(
                "nucleation_spot_policy".to_owned(),
                Value::String("preflight_auto".to_owned()),
            );
            supervisor.insert(
                "nucleation_spot".to_owned(),
                req.nucleation_spot
                    .clone()
                    .unwrap_or_else(default_comparison_nucleation_spot),
            );
        }
        "bias_field_mT" => {
            let bias = req.bias_field_m_t.unwrap_or([0.0, 0.5, 0.0]);
            stage_obj.insert("bias_field_mT".to_owned(), serde_json::json!(bias));
        }
        "perturbation_probe" => {
            supervisor.insert("mode".to_owned(), Value::String("custom".to_owned()));
            let mut probe = supervisor
                .get("perturbation_probe")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            probe.insert("policy".to_owned(), Value::String("auto".to_owned()));
            supervisor.insert("perturbation_probe".to_owned(), Value::Object(probe));
        }
        "solver_escalation" => {
            supervisor.insert("mode".to_owned(), Value::String("custom".to_owned()));
            supervisor.insert(
                "solver_escalation".to_owned(),
                Value::String("auto".to_owned()),
            );
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "unsupported comparison variant recommended_tool '{other}'"
            )));
        }
    }
    stage_obj.insert("supervisor".to_owned(), Value::Object(supervisor));
    Ok(())
}

fn patch_cloned_scene_for_comparison_variant(
    scene: &fullmag_authoring::SceneDocument,
    stage_id: &str,
    req: &HysteresisSupervisorComparisonVariantRequest,
) -> Result<fullmag_authoring::SceneDocument, ApiError> {
    let mut scene_value = serde_json::to_value(scene).map_err(|error| {
        ApiError::internal(format!("failed to serialize scene for variant: {error}"))
    })?;
    let mut matched = false;

    if let Some(stages) = scene_value
        .pointer_mut("/study/stages")
        .and_then(Value::as_array_mut)
    {
        for (idx, stage) in stages.iter_mut().enumerate() {
            let Some(obj) = stage.as_object_mut() else {
                continue;
            };
            let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("");
            if !is_hysteresis_stage_kind(Some(kind)) {
                continue;
            }
            let sid = obj
                .get("stage_id")
                .or_else(|| obj.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if sid == stage_id
                || format!("stage_{idx}") == stage_id
                || format!("stage-{idx:03}") == stage_id
                || idx.to_string() == stage_id
                || stage_id == "hysteresis"
                || stage_id == "default"
            {
                apply_comparison_variant_to_stage_object(obj, req)?;
                matched = true;
                break;
            }
        }
    }

    if let Some(nodes) = scene_value
        .pointer_mut("/study/study_pipeline/nodes")
        .and_then(Value::as_array_mut)
    {
        fn patch_nodes(
            nodes: &mut [Value],
            stage_id: &str,
            req: &HysteresisSupervisorComparisonVariantRequest,
        ) -> Result<bool, ApiError> {
            for node in nodes {
                let Some(obj) = node.as_object_mut() else {
                    continue;
                };
                if obj.get("node_kind").and_then(Value::as_str) == Some("group") {
                    if let Some(children) = obj.get_mut("children").and_then(Value::as_array_mut) {
                        if patch_nodes(children, stage_id, req)? {
                            return Ok(true);
                        }
                    }
                    continue;
                }
                if obj.get("stage_kind").and_then(Value::as_str) == Some("hysteresis") {
                    let nid = obj.get("id").and_then(Value::as_str).unwrap_or("");
                    if nid == stage_id || stage_id == "hysteresis" || stage_id == "default" {
                        if let Some(payload) =
                            obj.get_mut("payload").and_then(Value::as_object_mut)
                        {
                            apply_comparison_variant_to_stage_object(payload, req)?;
                            return Ok(true);
                        }
                    }
                }
            }
            Ok(false)
        }
        if patch_nodes(nodes, stage_id, req)? {
            matched = true;
        }
    }

    if !matched {
        return Err(ApiError::not_found(format!(
            "hysteresis stage '{stage_id}' not found in current scene for comparison variant"
        )));
    }

    serde_json::from_value(scene_value).map_err(|error| {
        ApiError::internal(format!("failed to decode cloned comparison scene: {error}"))
    })
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-comparison-variant",
    params(
        ("stage_id" = String, Path, description = "Hysteresis stage index or stage identifier"),
    ),
    request_body = HysteresisSupervisorComparisonVariantRequest,
    responses(
        (status = 200, description = "Launched isolated comparison variant run without mutating baseline", body = HysteresisSupervisorComparisonVariantResponse),
        (status = 400, description = "Invalid comparison variant request"),
        (status = 404, description = "No active workspace or hysteresis stage not found"),
    ),
    tag = "analysis"
)]
pub async fn launch_supervisor_comparison_variant(
    State(state): State<Arc<AppState>>,
    Path(stage_id): Path<String>,
    Json(req): Json<HysteresisSupervisorComparisonVariantRequest>,
) -> Result<Json<HysteresisSupervisorComparisonVariantResponse>, ApiError> {
    validate_stage_id_segment(&stage_id)?;
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let baseline_scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    let variant_scene =
        patch_cloned_scene_for_comparison_variant(&baseline_scene, &stage_id, &req)?;

    let session_dir =
        crate::router_v2::handlers::fs::active_session_dir_for_state(&state, None)
            .await
            .or_else(|| {
                state
                    .submit_store_root
                    .as_ref()
                    .map(|root| root.join("comparison_variants_root"))
            })
            .ok_or_else(|| {
                ApiError::conflict("active session storage directory is unavailable for variant run")
            })?;

    let now_ms = unix_time_millis_now();
    let tool_slug: String = req
        .recommended_tool
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    let variant_run_id = format!("hyst_variant_{tool_slug}_{now_ms}");
    let variant_dir = session_dir.join("comparison_variants").join(&variant_run_id);
    std::fs::create_dir_all(&variant_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to create comparison variant directory '{}': {error}",
            variant_dir.display()
        ))
    })?;

    let label = req.label.clone().unwrap_or_else(|| {
        format!(
            "Comparison ({}) · {}",
            req.recommended_tool.replace('_', " "),
            stage_id
        )
    });
    let run_manifest_path = variant_dir.join("fullmag-run.json");
    let write_manifest = |status: &str, detail: Option<&str>| {
        let manifest = serde_json::json!({
            "schema_version": "fullmag.run_manifest.v1",
            "run_id": variant_run_id,
            "label": label,
            "status": status,
            "stage_id": stage_id,
            "comparison_variant": {
                "recommended_tool": req.recommended_tool,
                "baseline_mutated": false,
                "created_at_unix_ms": now_ms,
                "detail": detail,
            },
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&manifest) {
            let _ = std::fs::write(&run_manifest_path, bytes);
        }
    };
    write_manifest("running", None);

    let repo_root = state.repo_root.clone();
    let workspace_dir = variant_dir.clone();
    let stage_id_bg = stage_id.clone();
    let variant_run_id_bg = variant_run_id.clone();
    let label_bg = label.clone();
    let tool_bg = req.recommended_tool.clone();

    let requested_execution = fullmag_application::RequestedExecution {
        backend: variant_scene.study.requested_backend.clone(),
        device: variant_scene.study.requested_device.clone(),
        precision: variant_scene.study.requested_precision.clone(),
        mode: variant_scene.study.requested_mode.clone(),
        minimum_resources: None,
    };

    tokio::task::spawn_blocking(move || {
        let outcome = (|| -> Result<(), String> {
            let config = crate::script::scene_document_to_prepared_script_config_with_asset_root(
                &repo_root,
                &workspace_dir,
                None,
                &variant_scene,
                &requested_execution,
            )
            .map_err(|error| error.message)?;
            let target_problem = config
                .stages
                .iter()
                .find(|stage| matches!(stage.ir.study, fullmag_ir::StudyIR::Hysteresis { .. }))
                .map(|stage| stage.ir.clone())
                .unwrap_or(config.ir);
            let plan = fullmag_plan::plan(&target_problem).map_err(|error| error.to_string())?;
            fullmag_runner::run_planned_problem_with_hysteresis_stage_id(
                &target_problem,
                &plan,
                0.0,
                &workspace_dir,
                Some(stage_id_bg.as_str()),
            )
            .map_err(|error| error.to_string())?;
            Ok(())
        })();
        let status = if outcome.is_ok() { "completed" } else { "failed" };
        let detail = outcome.err();
        let manifest = serde_json::json!({
            "schema_version": "fullmag.run_manifest.v1",
            "run_id": variant_run_id_bg,
            "label": label_bg,
            "status": status,
            "stage_id": stage_id_bg,
            "comparison_variant": {
                "recommended_tool": tool_bg,
                "baseline_mutated": false,
                "created_at_unix_ms": now_ms,
                "detail": detail,
            },
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&manifest) {
            let _ = std::fs::write(workspace_dir.join("fullmag-run.json"), bytes);
        }
    });

    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(HysteresisSupervisorComparisonVariantResponse {
        schema_version: HYSTERESIS_SUPERVISOR_VARIANT_SCHEMA_VERSION.to_owned(),
        variant_run_id,
        stage_id,
        label,
        recommended_tool: req.recommended_tool,
        folder_path: variant_dir.to_string_lossy().into_owned(),
        status: "launched".to_owned(),
        baseline_mutated: false,
        message: "Comparison variant cloned and launched without mutating baseline.".to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{RuntimeLifecycleState, StageExecutionRecord, StageExecutionState};
    use serde_json::json;

    fn stage_record(
        stage_id: &str,
        kind: Option<&str>,
        status: StageLifecycleState,
        artifact_ref: &str,
    ) -> StageExecutionRecord {
        serde_json::from_value(json!({
            "stage_id": stage_id,
            "kind": kind,
            "status": status.as_str(),
            "artifact_refs": [artifact_ref],
        }))
        .expect("stage record fixture")
    }

    fn stage_execution(
        stages: Vec<StageExecutionRecord>,
        active_stage_index: Option<usize>,
        active_stage_kind: Option<&str>,
    ) -> StageExecutionState {
        StageExecutionState {
            total_stages: stages.len(),
            completed_stage_indexes: Vec::new(),
            stages,
            stage_statuses: Vec::new(),
            active_stage_index,
            active_stage_kind: active_stage_kind.map(str::to_string),
            runtime_state: RuntimeLifecycleState::Running,
        }
    }

    #[test]
    fn active_stage_kind_only_identifies_the_matching_stage() {
        let stage_exec = stage_execution(
            vec![
                stage_record(
                    "producer",
                    None,
                    StageLifecycleState::Completed,
                    "artifacts/producer",
                ),
                stage_record(
                    "active",
                    None,
                    StageLifecycleState::Running,
                    "artifacts/active",
                ),
            ],
            Some(1),
            Some("hysteresis"),
        );

        let candidates = hysteresis_stage_point_artifact_candidates(&stage_exec);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].stage_id, "active");
        assert_eq!(candidates[0].artifact_refs[0].as_str(), "artifacts/active");
        assert_eq!(candidates[0].lifecycle, Some(StageLifecycleState::Running));
        assert_eq!(sole_hysteresis_stage_index(&stage_exec), Some(1));
    }

    #[test]
    fn explicit_stage_kind_wins_over_conflicting_active_kind() {
        let stage_exec = stage_execution(
            vec![
                stage_record(
                    "producer",
                    Some("hysteresis"),
                    StageLifecycleState::Completed,
                    "artifacts/producer",
                ),
                stage_record(
                    "active",
                    Some("relax"),
                    StageLifecycleState::Running,
                    "artifacts/active",
                ),
            ],
            Some(1),
            Some("hysteresis"),
        );

        let candidates = hysteresis_stage_point_artifact_candidates(&stage_exec);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].stage_id, "producer");
        assert_eq!(candidates[0].artifact_refs[0].as_str(), "artifacts/producer");
        assert_eq!(sole_hysteresis_stage_index(&stage_exec), Some(0));
    }

    #[test]
    fn run_level_artifact_fallback_is_ambiguous_with_multiple_hysteresis_stages() {
        let stage_exec = stage_execution(
            vec![
                stage_record(
                    "first",
                    Some("hysteresis"),
                    StageLifecycleState::Completed,
                    "artifacts/first",
                ),
                stage_record(
                    "second",
                    Some("hysteresis"),
                    StageLifecycleState::Running,
                    "artifacts/second",
                ),
            ],
            Some(1),
            Some("hysteresis"),
        );

        assert_eq!(sole_hysteresis_stage_index(&stage_exec), None);
    }

    #[test]
    fn resolves_sibling_stage_xx_hysteresis_artifacts_from_artifacts_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let artifacts_dir = dir.path().join("artifacts");
        let relax_stage = dir.path().join("stages/stage_00_flat_relax");
        let hyst_stage = dir.path().join("stages/stage_01_flat_hysteresis");
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        std::fs::create_dir_all(&relax_stage).unwrap();
        std::fs::create_dir_all(&hyst_stage).unwrap();
        let expected = hyst_stage.join("hysteresis_points.json");
        std::fs::write(&expected, "[]").unwrap();

        for stage_id in [
            "stage_01_flat_hysteresis",
            "stage_1",
            "stage-001",
            "1",
            "hysteresis",
            "hysteresis-1",
            "stage_0",
            "0",
        ] {
            let resolved = resolve_stage_artifact_path_in_dir(
                &artifacts_dir,
                stage_id,
                "hysteresis_points.json",
            )
            .expect("resolve without error");
            assert_eq!(
                resolved.as_deref(),
                Some(expected.as_path()),
                "failed to resolve sibling stage artifact for stage_id={stage_id}"
            );
        }
    }

    #[test]
    fn supervisor_log_reader_prefers_live_jsonl_and_reads_persisted_summary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let stage_dir = dir.path().join("stages/stage_01_flat_hysteresis");
        std::fs::create_dir_all(&stage_dir).unwrap();

        let live_line_1 = json!({
            "schema_version": "fullmag.hysteresis_supervisor_log.v1",
            "seq": 1,
            "timestamp_ms": 1700000001000u64,
            "branch_id": "descending",
            "field_mT": -6.0,
            "step_mT_before": 4.0,
            "step_mT_after": 2.0,
            "detector": "overshoot_jump",
            "action": "rollback_and_shrink",
            "outcome": "step_shrunk",
            "metrics": { "dm": 0.14, "delta_e_tot_j": -1.2e-18 },
            "message": "Overshoot detected; rolled back and halved step"
        });
        let live_line_2 = json!({
            "schema_version": "fullmag.hysteresis_supervisor_log.v1",
            "seq": 2,
            "timestamp_ms": 1700000002000u64,
            "branch_id": "descending",
            "field_mT": -12.0,
            "detector": "saddle_lock_in",
            "action": "perturbation_probe",
            "outcome": "saddle_escaped",
            "metrics": { "e_base_j": -5.0e-18, "e_probe_j": -7.5e-18, "delta_e_tot_j": -2.5e-18 },
            "message": "Saddle escaped via low-k perturbation probe"
        });
        // Include a truncated trailing line to verify live NDJSON resilience.
        std::fs::write(
            stage_dir.join("hysteresis_supervisor_live.jsonl"),
            format!("{live_line_1}\n{live_line_2}\n{{\"seq\":3,\"partial\":"),
        )
        .unwrap();

        let artifacts_dir = dir.path().join("artifacts");
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        let (live_summary, live_events, is_live) =
            read_hysteresis_supervisor_log_in_dir(&artifacts_dir, "hysteresis")
                .expect("read live sidecar");
        assert!(is_live);
        assert_eq!(live_events.len(), 2);
        let live_summary = live_summary.expect("synthesized live summary");
        assert_eq!(live_summary.rollbacks, 1);
        assert_eq!(live_summary.saddle_escapes, 1);

        std::fs::write(
            stage_dir.join("hysteresis_supervisor_log.json"),
            serde_json::to_string(&json!({
                "schema_version": "fullmag.hysteresis_supervisor_log.v1",
                "events": [live_line_1, live_line_2],
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            stage_dir.join("hysteresis_supervisor_summary.json"),
            serde_json::to_string(&json!({
                "schema_version": "fullmag.hysteresis_supervisor_summary.v1",
                "mode": "auto",
                "regime": "deterministic_zero_k",
                "energy_lyapunov_enabled": true,
                "thermal_kick_qualified": true,
                "preflight_symmetry_risk": false,
                "preflight_realism_applied": [],
                "rollbacks": 1,
                "step_shrinks": 1,
                "step_grows": 3,
                "solver_escalations": 0,
                "saddle_probes": 1,
                "saddle_escapes": 1,
                "minima_certified": 0,
                "thermal_kicks": 0,
                "advisories": 0,
                "estimated_points_saved": 18,
                "restarts": 0,
                "accepted_points": 42,
                "rejected_candidates": 1,
                "budget_caps_hit": 0,
                "ring_buffer_slot_count": 3,
            }))
            .unwrap(),
        )
        .unwrap();

        let (persisted_summary, persisted_events, is_live_after) =
            read_hysteresis_supervisor_log_in_dir(&artifacts_dir, "hysteresis")
                .expect("read persisted supervisor log");
        assert!(!is_live_after);
        assert_eq!(persisted_events.len(), 2);
        assert_eq!(persisted_summary.expect("summary").estimated_points_saved, 18);
    }

    #[test]
    fn comparison_variant_patch_clones_scene_without_mutating_baseline() {
        let mut baseline = fullmag_authoring::SceneDocument::default();
        baseline.study.stages = vec![serde_json::from_value(json!({
            "kind": "hysteresis",
            "entrypoint_kind": "flat_hysteresis",
            "stage_id": "hysteresis-1",
            "field_min_mT": -50.0,
            "field_max_mT": 50.0,
            "field_step_mT": 5.0
        }))
        .expect("hysteresis scene stage")];

        let req = HysteresisSupervisorComparisonVariantRequest {
            recommended_tool: "voronoi_grains".to_owned(),
            label: Some("3% Voronoi grains".to_owned()),
            grains_preset: None,
            nucleation_spot: None,
            bias_field_m_t: None,
        };
        let cloned = patch_cloned_scene_for_comparison_variant(&baseline, "hysteresis-1", &req)
            .expect("patch cloned scene");

        let baseline_json = serde_json::to_value(&baseline).unwrap();
        let cloned_json = serde_json::to_value(&cloned).unwrap();
        assert!(baseline_json.pointer("/study/stages/0/supervisor").is_none());
        assert_eq!(
            cloned_json
                .pointer("/study/stages/0/supervisor/grains_policy")
                .and_then(Value::as_str),
            Some("preflight_auto")
        );
        assert!(cloned_json
            .pointer("/study/stages/0/supervisor/grains_preset/grain_size_m")
            .is_some());
    }

    #[test]
    fn openapi_v2_registers_hysteresis_supervisor_endpoints_and_schemas() {
        let spec = crate::openapi_v2::openapi_json();
        let paths = spec["paths"].as_object().expect("openapi paths");
        assert!(paths.contains_key("/v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-log"));
        assert!(paths.contains_key("/v2/sessions/current/analysis/hysteresis/{stage_id}/supervisor-comparison-variant"));
        assert!(paths.contains_key("/v2/analysis/runs/{run_id}/hysteresis/{stage_id}/supervisor-log"));

        let schemas = spec["components"]["schemas"]
            .as_object()
            .expect("openapi schemas");
        for name in [
            "HysteresisSupervisorEventMetricsSchema",
            "HysteresisSupervisorEventSchema",
            "HysteresisSupervisorSummarySchema",
            "HysteresisSupervisorLogResource",
            "HysteresisSupervisorComparisonVariantRequest",
            "HysteresisSupervisorComparisonVariantResponse",
        ] {
            assert!(schemas.contains_key(name), "missing OpenAPI schema {name}");
        }
    }
}
