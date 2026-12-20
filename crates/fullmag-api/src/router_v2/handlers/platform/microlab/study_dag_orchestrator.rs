//! `Study DAG -> MicroLab Execution Graph` compiler & orchestrator (ADR 0093,
//! Parametric Study Loops Specification v1 §2.3 & §5.1).
//!
//! Compiles a committed `SceneDocument`'s `SweepLoopNode` into a DAG-aware
//! `PoolManager` execution graph supporting `Independent`, `Continuation`,
//! `PipelinedContinuation`, `pilot_only` sizing runs, and selective case retry,
//! while enforcing strict fail-closed GPU lane provenance and inter-case causality.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{
    extract::{DefaultBodyLimit, Extension, Path as AxumPath, State as AxumState},
    http::{HeaderMap, StatusCode},
    routing::{get, post, MethodRouter},
    Json,
};
use fullmag_authoring::{
    SceneDocument, StudyPipelineNode, StudyPrimitiveStageKind, SweepInvalidationScope,
    SweepLoopNode, SweepStatePolicy,
};
use fullmag_plan::sweep_invalidation::{
    classify_sweep_invalidation_scope, expand_sweep_execution_dag, ExpandedSweepCase,
    ExpandedSweepDag, SweepDagStageNode, PURE_CONTINUATION_CLAMPING_REASON,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    no_store,
    pools::{
        find_carried_output_file, is_valid_slurm_time_limit, shard_output_dir, CreatePoolRequest,
        FailurePolicy, MicroLabPoolDetail, PoolInputFile, PoolManager, PoolShardStatus, PoolStatus,
        PoolTaskSpec, RequestedDevice, ShardArtifactCarrySpec, ShardCompletionHook, ShardStatus,
    },
    queue::Partition,
    remote_engine::EngineHost,
    unix_time_ms,
};
use crate::error::ApiError;

const MAX_SWEEP_RUN_RECORDS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SweepStatePolicyKind {
    Independent,
    Continuation,
    PipelinedContinuation,
}

impl From<&SweepStatePolicy> for SweepStatePolicyKind {
    fn from(policy: &SweepStatePolicy) -> Self {
        match policy {
            SweepStatePolicy::Independent { .. } => Self::Independent,
            SweepStatePolicy::Continuation { .. } => Self::Continuation,
            SweepStatePolicy::PipelinedContinuation { .. } => Self::PipelinedContinuation,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SubmitStudySweepDagRequest {
    pub session_id: String,
    pub scene_revision: u64,
    #[schema(value_type = String, format = "uuid")]
    pub request_id: Uuid,
    pub project_id: u64,
    pub partition: Partition,
    pub requested_device: RequestedDevice,
    pub max_workers: usize,
    pub num_cpus: u32,
    pub memory_gb: u32,
    pub time_limit: String,
    #[serde(default)]
    pub pilot_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_case_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_override: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_directory: Option<String>,
    #[serde(default)]
    pub shared_mesh_files: Vec<PoolInputFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StudySweepDagPlanPreview {
    pub sweep_node_id: String,
    pub total_cases: usize,
    pub effective_max_workers: usize,
    pub requested_max_workers: usize,
    pub shared_mesh_pinned: bool,
    pub invalidation_scope: SweepInvalidationScope,
    pub state_policy: SweepStatePolicyKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clamping_reason: Option<String>,
    pub stages_per_case: usize,
    pub total_dag_shards: usize,
    pub pilot_only: bool,
    pub requested_device: RequestedDevice,
    pub partition: Partition,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PilotSizingEstimate {
    pub pilot_case_id: String,
    pub measured_wall_ms: u64,
    pub recommended_memory_gb: u32,
    pub recommended_time_limit: String,
    pub recommended_workers: usize,
    pub estimated_full_sweep_wall_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StudySweepDagRunResponse {
    pub pool_id: String,
    pub plan: StudySweepDagPlanPreview,
    pub pool: MicroLabPoolDetail,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pilot_sizing: Option<PilotSizingEstimate>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RetryStudySweepCasesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_gb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_workers: Option<usize>,
}

/// Pure dry-run planner: validates GPU lane constraints, continuation causality,
/// and DAG invalidation scope without allocating any Slurm resources.
pub fn plan_study_sweep_dag(
    scene: &SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<StudySweepDagPlanPreview, ApiError> {
    let (preview, _, _) = build_plan_and_dag(scene, req)?;
    Ok(preview)
}

/// Compiles a committed `SceneDocument`'s active `SweepLoopNode` into both a
/// `StudySweepDagPlanPreview` and a ready-to-submit DAG-aware `CreatePoolRequest`.
pub fn compile_study_sweep_pool_request(
    scene: &SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<(StudySweepDagPlanPreview, CreatePoolRequest), ApiError> {
    let (preview, sweep_node, dag) = build_plan_and_dag(scene, req)?;

    let selected_case_ids: HashSet<String> = if req.pilot_only {
        dag.cases
            .first()
            .map(|c| HashSet::from([c.case_id.clone()]))
            .unwrap_or_default()
    } else if let Some(ref retry_ids) = req.retry_case_ids {
        retry_ids.iter().cloned().collect()
    } else {
        dag.cases.iter().map(|c| c.case_id.clone()).collect()
    };

    let selected_nodes: Vec<&SweepDagStageNode> = dag
        .dag_nodes
        .iter()
        .filter(|node| selected_case_ids.contains(&node.case_id))
        .collect();

    let included_shard_ids: HashSet<&str> = selected_nodes
        .iter()
        .map(|node| node.node_id.as_str())
        .collect();
    let node_by_id: HashMap<&str, &SweepDagStageNode> = dag
        .dag_nodes
        .iter()
        .map(|node| (node.node_id.as_str(), node))
        .collect();
    let case_by_index: HashMap<u32, &ExpandedSweepCase> = dag
        .cases
        .iter()
        .map(|case| (case.case_index, case))
        .collect();

    let backend_hint = resolve_scene_backend(scene);
    let mut tasks = Vec::with_capacity(selected_nodes.len());

    for node in selected_nodes {
        let case = case_by_index.get(&node.case_index).ok_or_else(|| {
            sweep_invalid(format!(
                "Expanded DAG node '{}' references unknown case_index {}.",
                node.node_id, node.case_index
            ))
        })?;

        if req.retry_case_ids.is_some() {
            if let Some(missing_pred) = node
                .predecessors
                .iter()
                .find(|pred| !included_shard_ids.contains(pred.as_str()))
            {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "microlab_study_sweep_missing_upstream_case",
                    format!(
                        "Cannot submit direct retry_case_ids for '{}' without completed upstream checkpoint '{}'; use POST /v2/platform/microlab/study-sweeps/runs/{{pool_id}}/retry to carry verified artifacts.",
                        node.node_id, missing_pred
                    ),
                ));
            }
        }

        let depends_on_shards: Vec<String> = node
            .predecessors
            .iter()
            .filter(|pred| included_shard_ids.contains(pred.as_str()))
            .cloned()
            .collect();

        let carry_artifacts_from =
            derive_carry_specs(node, &depends_on_shards, &node_by_id);

        let stage_kind_str = serde_json::to_value(node.stage_kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "relax".to_string());

        let carry_inputs: Vec<&str> = carry_artifacts_from
            .iter()
            .map(|c| c.target_remote_name.as_str())
            .collect();

        let parameters = serde_json::json!({
            "sweep_id": dag.sweep_id,
            "shard_id": node.node_id,
            "case_index": case.case_index,
            "case_id": case.case_id,
            "tuple_indices": case.tuple_indices,
            "stage_id": node.stage_id,
            "stage_kind": stage_kind_str,
            "axis_values_si": case.axis_values_si,
            "invalidation_scope": dag.invalidation_scope,
            "state_policy": preview.state_policy,
            "shared_mesh_pinned": preview.shared_mesh_pinned,
            "carry_inputs": carry_inputs,
        });

        let script_source = render_shard_script(
            backend_hint,
            req.requested_device,
            &dag.sweep_id,
            case,
            node,
            &stage_kind_str,
            &carry_artifacts_from,
            preview.shared_mesh_pinned,
            &req.shared_mesh_files,
        );

        let label = format!("{} :: {} ({})", sweep_node.label, case.case_id, node.stage_id);
        let label_trimmed = if label.len() > 256 {
            label.chars().take(256).collect()
        } else {
            label
        };

        tasks.push(PoolTaskSpec {
            shard_id: node.node_id.clone(),
            label: label_trimmed,
            script_source,
            input_files: Vec::new(),
            parameters: Some(parameters),
            depends_on_shards,
            carry_artifacts_from,
        });
    }

    let pool_name = if req.pilot_only {
        format!("pilot-{}", sweep_node.id)
    } else {
        format!("sweep-{}", sweep_node.id)
    };
    let pool_name = pool_name.chars().take(128).collect();

    let shared_files = if preview.shared_mesh_pinned {
        req.shared_mesh_files.clone()
    } else {
        Vec::new()
    };

    let pool_req = CreatePoolRequest {
        name: pool_name,
        project_id: req.project_id,
        partition: req.partition,
        max_workers: preview.effective_max_workers,
        num_cpus: req.num_cpus,
        memory_gb: req.memory_gb,
        time_limit: req.time_limit.clone(),
        requested_device: req.requested_device,
        failure_policy: FailurePolicy::ContinueIndependent,
        output_directory: req.output_directory.clone(),
        shared_files,
        tasks,
    };

    Ok((preview, pool_req))
}

/// Computes Slurm resource-sizing recommendations once a `pilot_only` run finishes.
pub fn estimate_pilot_sizing(
    plan: &StudySweepDagPlanPreview,
    detail: &MicroLabPoolDetail,
) -> Option<PilotSizingEstimate> {
    if !plan.pilot_only || detail.status != PoolStatus::Completed || detail.shards.is_empty() {
        return None;
    }
    if !detail
        .shards
        .iter()
        .all(|shard| shard.status == ShardStatus::Completed)
    {
        return None;
    }

    let pilot_case_id = detail.shards[0]
        .shard_id
        .split("::")
        .next()
        .unwrap_or("case_0000")
        .to_string();

    let shard_sum_ms: u64 = detail
        .shards
        .iter()
        .map(|shard| shard.elapsed_ms.unwrap_or(0))
        .sum();
    let pool_span_ms = detail
        .ended_at_ms
        .map(|end| end.saturating_sub(detail.created_at_ms))
        .unwrap_or(0);
    let measured_wall_ms = if shard_sum_ms > 0 {
        shard_sum_ms
    } else {
        pool_span_ms.max(1)
    };

    let observed_peak_gb = detail
        .shards
        .iter()
        .filter_map(|shard| {
            let exec = shard.resolved_execution.as_ref()?;
            exec.get("peak_memory_gb")
                .and_then(|v| v.as_f64())
                .map(|gb| gb.ceil().max(1.0) as u32)
                .or_else(|| {
                    exec.get("peak_rss_mb")
                        .and_then(|v| v.as_f64())
                        .map(|mb| (mb / 1024.0).ceil().max(1.0) as u32)
                })
        })
        .max()
        .unwrap_or(detail.memory_gb);

    // 25% safety headroom rounded up via exact integer arithmetic: ceil(base * 5 / 4).
    let recommended_memory_gb = observed_peak_gb
        .saturating_mul(5)
        .saturating_add(3)
        .saturating_div(4)
        .clamp(1, 2048);

    let total_cases = plan.total_cases.max(1);
    let recommended_workers = match plan.state_policy {
        SweepStatePolicyKind::Continuation => 1,
        SweepStatePolicyKind::Independent | SweepStatePolicyKind::PipelinedContinuation => {
            plan.requested_max_workers.min(total_cases).clamp(1, 32)
        }
    };

    let waves = (total_cases as u64).div_ceil(recommended_workers as u64);
    let estimated_full_sweep_wall_ms = waves.saturating_mul(measured_wall_ms);
    let estimated_full_sweep_wall_s = estimated_full_sweep_wall_ms.div_ceil(1000).max(1);

    // 50% walltime margin + 5 min minimum Slurm startup/staging buffer, capped at 7 days.
    let buffered_s = estimated_full_sweep_wall_s
        .saturating_mul(3)
        .div_ceil(2)
        .max(300)
        .min(7 * 86_400);
    let recommended_time_limit = format_slurm_time_limit(buffered_s);

    Some(PilotSizingEstimate {
        pilot_case_id,
        measured_wall_ms,
        recommended_memory_gb,
        recommended_time_limit,
        recommended_workers,
        estimated_full_sweep_wall_s,
    })
}

fn format_slurm_time_limit(total_seconds: u64) -> String {
    let clamped = total_seconds.max(60);
    let days = clamped / 86_400;
    let rem = clamped % 86_400;
    let hours = rem / 3600;
    let minutes = (rem % 3600) / 60;
    let seconds = rem % 60;
    if days > 0 {
        format!("{days}-{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    }
}

fn build_plan_and_dag<'a>(
    scene: &'a SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<(StudySweepDagPlanPreview, &'a SweepLoopNode, ExpandedSweepDag), ApiError> {
    // 1. Fail-closed GPU partition rule (zero silent CPU fallback).
    if req.requested_device == RequestedDevice::Gpu && req.partition != Partition::Proxima {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_gpu_partition_required",
            "Requested GPU execution requires the 'proxima' GPU partition; Fullmag never falls back silently to CPU.",
        ));
    }
    if !(1..=32).contains(&req.max_workers) {
        return Err(sweep_invalid("max_workers must be between 1 and 32."));
    }
    if req.project_id == 0 {
        return Err(sweep_invalid("project_id must be positive."));
    }
    if !(1..=256).contains(&req.num_cpus) || !(1..=2048).contains(&req.memory_gb) {
        return Err(sweep_invalid(
            "num_cpus (1..=256) or memory_gb (1..=2048) is out of range.",
        ));
    }
    if !is_valid_slurm_time_limit(&req.time_limit) {
        return Err(sweep_invalid(
            "time_limit must match HH:MM:SS or D-HH:MM:SS.",
        ));
    }

    // 2. Locate the active SweepLoopNode in the scene's StudyPipelineDocument.
    let sweep_node = find_active_sweep_node(scene, req.sweep_node_id.as_deref())?;

    // 3. Classify invalidation scope and expand the deterministic execution DAG.
    let invalidation_scope =
        classify_sweep_invalidation_scope(sweep_node).map_err(|err| sweep_invalid(err.to_string()))?;
    let dag = expand_sweep_execution_dag(sweep_node).map_err(|err| sweep_invalid(err.to_string()))?;

    let state_policy = SweepStatePolicyKind::from(&dag.state_policy);

    // 4. Hard physical causality rule: never allow parallel_override on stateful Continuation.
    if state_policy == SweepStatePolicyKind::Continuation && req.parallel_override == Some(true) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "sweep_continuation_parallel_override_forbidden",
            "Cannot force parallel dispatch on a stateful Continuation sweep loop; inter-case hysteresis causality requires strictly serial execution.",
        ));
    }

    let shared_mesh_pinned = matches!(
        invalidation_scope,
        SweepInvalidationScope::SpectralOnly | SweepInvalidationScope::EquilibriumFixedMesh
    );
    if !shared_mesh_pinned && !req.shared_mesh_files.is_empty() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_study_sweep_shared_mesh_invalidated",
            "GeometryAndMesh sweeps mutate mesh topology per case and cannot attach pinned shared_mesh_files.",
        ));
    }

    let total_cases = dag.cases.len();
    let stages_per_case = dag
        .dag_nodes
        .iter()
        .filter(|node| node.case_index == 0)
        .count();

    let (selected_cases_count, total_dag_shards) = if req.pilot_only {
        (1usize.min(total_cases), stages_per_case)
    } else if let Some(ref retry_ids) = req.retry_case_ids {
        if retry_ids.is_empty() {
            return Err(sweep_invalid(
                "retry_case_ids must not be empty when specified.",
            ));
        }
        let known_case_ids: HashSet<&str> =
            dag.cases.iter().map(|c| c.case_id.as_str()).collect();
        let mut unique_selected = HashSet::new();
        for cid in retry_ids {
            if !known_case_ids.contains(cid.as_str()) {
                return Err(sweep_invalid(format!(
                    "Unknown case_id '{cid}' in retry_case_ids."
                )));
            }
            unique_selected.insert(cid.as_str());
        }
        let shard_count = dag
            .dag_nodes
            .iter()
            .filter(|n| unique_selected.contains(n.case_id.as_str()))
            .count();
        (unique_selected.len(), shard_count)
    } else {
        (total_cases, dag.dag_nodes.len())
    };

    let (effective_max_workers, clamping_reason) = if req.pilot_only {
        (1, Some("pilot_only_single_case".to_string()))
    } else if dag.effective_max_parallelism == 1
        && dag.clamping_reason.as_deref() == Some(PURE_CONTINUATION_CLAMPING_REASON)
    {
        (1, Some(PURE_CONTINUATION_CLAMPING_REASON.to_string()))
    } else {
        let legal_cap = dag.effective_max_parallelism.min(selected_cases_count).max(1);
        let clamped = req.max_workers.min(legal_cap).max(1);
        let reason = if clamped < req.max_workers {
            dag.clamping_reason
                .clone()
                .or_else(|| Some(format!("dag_effective_max_parallelism:{legal_cap}")))
        } else {
            dag.clamping_reason.clone()
        };
        (clamped, reason)
    };

    let preview = StudySweepDagPlanPreview {
        sweep_node_id: sweep_node.id.clone(),
        total_cases,
        effective_max_workers,
        requested_max_workers: req.max_workers,
        shared_mesh_pinned,
        invalidation_scope,
        state_policy,
        clamping_reason,
        stages_per_case,
        total_dag_shards,
        pilot_only: req.pilot_only,
        requested_device: req.requested_device,
        partition: req.partition,
    };

    Ok((preview, sweep_node, dag))
}

fn find_active_sweep_node<'a>(
    scene: &'a SceneDocument,
    requested_id: Option<&str>,
) -> Result<&'a SweepLoopNode, ApiError> {
    let pipeline = scene.study.study_pipeline.as_ref().ok_or_else(|| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_study_sweep_not_found",
            "Active scene does not contain a study_pipeline with a SweepLoopNode.",
        )
    })?;

    fn walk<'a>(nodes: &'a [StudyPipelineNode], out: &mut Vec<&'a SweepLoopNode>) {
        for node in nodes {
            match node {
                StudyPipelineNode::Sweep(sweep) if sweep.enabled => out.push(sweep),
                StudyPipelineNode::Group(group) if group.enabled => walk(&group.children, out),
                _ => {}
            }
        }
    }

    let mut sweeps = Vec::new();
    walk(&pipeline.nodes, &mut sweeps);

    if let Some(target_id) = requested_id.map(str::trim).filter(|s| !s.is_empty()) {
        sweeps
            .into_iter()
            .find(|s| s.id == target_id)
            .ok_or_else(|| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "microlab_study_sweep_not_found",
                    format!("Active enabled SweepLoopNode '{target_id}' was not found in study_pipeline."),
                )
            })
    } else {
        sweeps.into_iter().next().ok_or_else(|| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "microlab_study_sweep_not_found",
                "No enabled SweepLoopNode was found in study_pipeline.",
            )
        })
    }
}

fn derive_carry_specs(
    node: &SweepDagStageNode,
    depends_on_shards: &[String],
    node_by_id: &HashMap<&str, &SweepDagStageNode>,
) -> Vec<ShardArtifactCarrySpec> {
    let mut carried = Vec::new();
    let mut used_targets = HashSet::new();

    for pred_id in depends_on_shards {
        let Some(pred_node) = node_by_id.get(pred_id.as_str()) else {
            continue;
        };
        let target_remote_name = if pred_node.case_index != node.case_index {
            // Inter-case continuation state handoff (case_{i-1} -> case_i).
            "m_seed.json"
        } else if is_equilibrium_consumer_stage(node.stage_kind) {
            // Intra-case relaxed equilibrium -> stateless spectral consumer (eigenmodes / FMR).
            "m_equilibrium.json"
        } else if matches!(
            pred_node.stage_kind,
            StudyPrimitiveStageKind::Relax | StudyPrimitiveStageKind::Run
        ) {
            "m_seed.json"
        } else {
            continue;
        };

        if used_targets.insert(target_remote_name) {
            carried.push(ShardArtifactCarrySpec {
                source_shard_id: pred_id.clone(),
                source_relative_path: "m_final.json".to_string(),
                target_remote_name: target_remote_name.to_string(),
                required: true,
            });
        }
    }

    carried
}

fn is_equilibrium_consumer_stage(kind: StudyPrimitiveStageKind) -> bool {
    matches!(
        kind,
        StudyPrimitiveStageKind::Eigenmodes
            | StudyPrimitiveStageKind::FrequencyResponse
            | StudyPrimitiveStageKind::NonlinearDispersion
            | StudyPrimitiveStageKind::FloquetStability
            | StudyPrimitiveStageKind::DispersiveNep
    )
}

fn resolve_scene_backend(scene: &SceneDocument) -> &'static str {
    let raw = scene
        .study
        .backend
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(scene.study.requested_backend.as_str());
    if raw.eq_ignore_ascii_case("fdm") {
        "fdm"
    } else {
        "fem"
    }
}

#[allow(clippy::too_many_arguments)]
fn render_shard_script(
    backend_hint: &str,
    requested_device: RequestedDevice,
    sweep_id: &str,
    case: &ExpandedSweepCase,
    node: &SweepDagStageNode,
    stage_kind: &str,
    carry_specs: &[ShardArtifactCarrySpec],
    shared_mesh_pinned: bool,
    shared_mesh_files: &[PoolInputFile],
) -> String {
    let mut lines = Vec::new();
    lines.push("import json".to_string());
    lines.push("from pathlib import Path".to_string());
    lines.push("import fullmag as fm".to_string());
    lines.push(String::new());
    lines.push(format!(
        "# Auto-compiled Fullmag Study DAG shard: sweep={} case={} stage={} ({})",
        sweep_id, case.case_id, node.stage_id, stage_kind
    ));
    lines.push(format!("BACKEND = \"{backend_hint}\""));
    lines.push(format!("DEVICE = \"{}\"", requested_device.as_str()));
    lines.push(format!(
        "SHARD_ID = {}",
        serde_json::to_string(&node.node_id).unwrap_or_else(|_| "\"shard\"".to_string())
    ));
    lines.push(format!(
        "CASE_ID = {}",
        serde_json::to_string(&case.case_id).unwrap_or_else(|_| "\"case_0000\"".to_string())
    ));
    lines.push(format!(
        "STAGE_ID = {}",
        serde_json::to_string(&node.stage_id).unwrap_or_else(|_| "\"stage\"".to_string())
    ));
    lines.push(format!(
        "STAGE_KIND = {}",
        serde_json::to_string(stage_kind).unwrap_or_else(|_| "\"relax\"".to_string())
    ));
    lines.push(format!(
        "AXIS_VALUES_SI = {}",
        serde_json::to_string(&case.axis_values_si).unwrap_or_else(|_| "{}".to_string())
    ));
    lines.push(format!(
        "SHARED_MESH_PINNED = {}",
        if shared_mesh_pinned { "True" } else { "False" }
    ));
    let mesh_names: Vec<&str> = shared_mesh_files
        .iter()
        .map(|f| f.remote_name.as_str())
        .collect();
    lines.push(format!(
        "SHARED_MESH_FILES = {}",
        serde_json::to_string(&mesh_names).unwrap_or_else(|_| "[]".to_string())
    ));
    let carry_names: Vec<&str> = carry_specs
        .iter()
        .map(|c| c.target_remote_name.as_str())
        .collect();
    lines.push(format!(
        "CARRIED_INPUTS = {}",
        serde_json::to_string(&carry_names).unwrap_or_else(|_| "[]".to_string())
    ));
    lines.push(String::new());
    lines.push("PARAMS_PATH = Path(\"fullmag_shard_parameters.json\")".to_string());
    lines.push(
        "PARAMS = json.loads(PARAMS_PATH.read_text(encoding=\"utf-8\")) if PARAMS_PATH.exists() else {}"
            .to_string(),
    );
    lines.push(format!(
        "# Execution contract: backend=\"{backend_hint}\", device=\"{}\"",
        requested_device.as_str()
    ));
    lines.join("\n") + "\n"
}

struct StudySweepRunRecord {
    owner_id: i64,
    scene: SceneDocument,
    original_request: SubmitStudySweepDagRequest,
    plan: StudySweepDagPlanPreview,
    compiled_pool_request: CreatePoolRequest,
    output_directory: PathBuf,
    created_at_ms: u64,
    last_shard_events: Arc<Mutex<Vec<(String, ShardStatus)>>>,
}

pub struct StudyDagOrchestrator {
    pool_manager: Arc<PoolManager>,
    runs: Mutex<HashMap<String, StudySweepRunRecord>>,
}

impl StudyDagOrchestrator {
    pub fn new(pool_manager: Arc<PoolManager>) -> Self {
        Self {
            pool_manager,
            runs: Mutex::default(),
        }
    }

    pub fn pool_manager(&self) -> &Arc<PoolManager> {
        &self.pool_manager
    }

    /// Compiles and submits a `SceneDocument` sweep directly onto the underlying
    /// `PoolManager` (used by both HTTP routes and in-process integration tests).
    pub async fn submit_scene_sweep_direct(
        &self,
        scene: &SceneDocument,
        req: SubmitStudySweepDagRequest,
        owner_id: i64,
        username: String,
        access_token: String,
    ) -> Result<StudySweepDagRunResponse, ApiError> {
        let (plan, pool_req) = compile_study_sweep_pool_request(scene, &req)?;
        let shard_events: Arc<Mutex<Vec<(String, ShardStatus)>>> = Arc::new(Mutex::default());
        let events_for_hook = Arc::clone(&shard_events);
        let hook: ShardCompletionHook = Arc::new(move |_pool_id: &str, shard: &PoolShardStatus| {
            if let Ok(mut log) = events_for_hook.lock() {
                log.push((shard.shard_id.clone(), shard.status));
            }
        });

        let pool = self
            .pool_manager
            .create_pool_direct(owner_id, username, access_token, pool_req.clone(), Some(hook))
            .await?;
        let pool_id = pool.pool_id.clone();
        let output_directory = PathBuf::from(&pool.output_directory);
        let pilot_sizing = estimate_pilot_sizing(&plan, &pool);

        let record = StudySweepRunRecord {
            owner_id,
            scene: scene.clone(),
            original_request: req,
            plan: plan.clone(),
            compiled_pool_request: pool_req,
            output_directory,
            created_at_ms: unix_time_ms(),
            last_shard_events: shard_events,
        };
        {
            let mut runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            if runs.len() >= MAX_SWEEP_RUN_RECORDS {
                prune_old_sweep_records(&mut runs, &self.pool_manager);
            }
            runs.insert(pool_id.clone(), record);
        }

        Ok(StudySweepDagRunResponse {
            pool_id,
            plan,
            pool,
            pilot_sizing,
        })
    }

    /// Reads the latest thin status snapshot for a study sweep run, attaching
    /// `PilotSizingEstimate` automatically once a `pilot_only` run completes.
    pub fn get_run_direct(
        &self,
        pool_id: &str,
        owner_id: i64,
    ) -> Result<StudySweepDagRunResponse, ApiError> {
        let plan = {
            let runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            let record = runs
                .get(pool_id)
                .filter(|r| r.owner_id == owner_id)
                .ok_or_else(sweep_run_not_found)?;
            record.plan.clone()
        };
        let pool = self.pool_manager.get_pool_direct(pool_id, owner_id)?;
        let pilot_sizing = estimate_pilot_sizing(&plan, &pool);
        Ok(StudySweepDagRunResponse {
            pool_id: pool_id.to_string(),
            plan,
            pool,
            pilot_sizing,
        })
    }

    /// Selectively retries only failed/requested cases (plus any incomplete upstream
    /// dependencies) in a new pool while preserving already-completed shard outputs
    /// inside the original `<pool_output_dir>` and re-attaching verified SHA-256
    /// carried artifacts from completed predecessors.
    pub async fn retry_run_direct(
        &self,
        pool_id: &str,
        owner_id: i64,
        username: String,
        access_token: String,
        retry_req: RetryStudySweepCasesRequest,
    ) -> Result<StudySweepDagRunResponse, ApiError> {
        let (scene, orig_req, orig_plan, orig_pool_req, orig_output_dir) = {
            let runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            let record = runs
                .get(pool_id)
                .filter(|r| r.owner_id == owner_id)
                .ok_or_else(sweep_run_not_found)?;
            (
                record.scene.clone(),
                record.original_request.clone(),
                record.plan.clone(),
                record.compiled_pool_request.clone(),
                record.output_directory.clone(),
            )
        };

        let prev_detail = self.pool_manager.get_pool_direct(pool_id, owner_id)?;
        if !prev_detail.status.is_terminal() {
            return Err(ApiError::conflict_with_code(
                "microlab_study_sweep_still_running",
                "Cannot retry a study sweep run while its worker pool is still active.",
            ));
        }

        let prev_shard_by_id: HashMap<&str, &PoolShardStatus> = prev_detail
            .shards
            .iter()
            .map(|s| (s.shard_id.as_str(), s))
            .collect();
        let orig_task_by_id: HashMap<&str, &PoolTaskSpec> = orig_pool_req
            .tasks
            .iter()
            .map(|t| (t.shard_id.as_str(), t))
            .collect();

        // Determine seed shard IDs to retry.
        let mut selected_shards: HashSet<String> = HashSet::new();
        if let Some(ref explicit_cases) = retry_req.case_ids {
            if explicit_cases.is_empty() {
                return Err(sweep_invalid(
                    "case_ids must not be empty when explicitly specified for retry.",
                ));
            }
            let valid_cases: HashSet<&str> = orig_pool_req
                .tasks
                .iter()
                .map(|t| shard_case_id(&t.shard_id))
                .collect();
            for cid in explicit_cases {
                if !valid_cases.contains(cid.as_str()) {
                    return Err(sweep_invalid(format!(
                        "Unknown case_id '{cid}' in retry request."
                    )));
                }
            }
            let explicit_set: HashSet<&str> = explicit_cases.iter().map(String::as_str).collect();
            for task in &orig_pool_req.tasks {
                if explicit_set.contains(shard_case_id(&task.shard_id)) {
                    selected_shards.insert(task.shard_id.clone());
                }
            }
        } else {
            for shard in &prev_detail.shards {
                if shard.status != ShardStatus::Completed {
                    selected_shards.insert(shard.shard_id.clone());
                }
            }
            if selected_shards.is_empty() {
                return Err(ApiError::conflict_with_code(
                    "microlab_study_sweep_no_retryable_cases",
                    "All shards in this study sweep already completed; there are no failed cases to retry.",
                ));
            }
        }

        // Pull in any incomplete upstream dependency shards so the retry subgraph is self-contained.
        let mut queue: VecDeque<String> = selected_shards.iter().cloned().collect();
        while let Some(shard_id) = queue.pop_front() {
            if let Some(task) = orig_task_by_id.get(shard_id.as_str()) {
                for dep in &task.depends_on_shards {
                    let dep_completed = prev_shard_by_id
                        .get(dep.as_str())
                        .is_some_and(|s| s.status == ShardStatus::Completed);
                    if !dep_completed && selected_shards.insert(dep.clone()) {
                        queue.push_back(dep.clone());
                    }
                }
            }
        }

        // Apply and validate optional resource overrides.
        let memory_gb = retry_req.memory_gb.unwrap_or(orig_pool_req.memory_gb);
        if !(1..=2048).contains(&memory_gb) {
            return Err(sweep_invalid("retry memory_gb must be between 1 and 2048."));
        }
        let time_limit = retry_req
            .time_limit
            .clone()
            .unwrap_or_else(|| orig_pool_req.time_limit.clone());
        if !is_valid_slurm_time_limit(&time_limit) {
            return Err(sweep_invalid(
                "retry time_limit must match HH:MM:SS or D-HH:MM:SS.",
            ));
        }
        let requested_workers = retry_req
            .max_workers
            .unwrap_or(orig_plan.requested_max_workers);
        if !(1..=32).contains(&requested_workers) {
            return Err(sweep_invalid("retry max_workers must be between 1 and 32."));
        }

        // Rebuild task specs for ONLY the selected retry shards, converting completed
        // upstream carry_artifacts_from into verified local PoolInputFiles!
        let mut retry_tasks = Vec::new();
        let mut retry_cases_seen = HashSet::new();
        for orig_task in &orig_pool_req.tasks {
            if !selected_shards.contains(&orig_task.shard_id) {
                continue;
            }
            retry_cases_seen.insert(shard_case_id(&orig_task.shard_id).to_string());
            let mut task = orig_task.clone();
            task.depends_on_shards
                .retain(|dep| selected_shards.contains(dep));

            let mut retained_carries = Vec::new();
            for carry in std::mem::take(&mut task.carry_artifacts_from) {
                if selected_shards.contains(&carry.source_shard_id) {
                    retained_carries.push(carry);
                    continue;
                }
                // Upstream producer already completed in the previous pool -> verify and stage from disk!
                let prev_src = prev_shard_by_id
                    .get(carry.source_shard_id.as_str())
                    .filter(|s| s.status == ShardStatus::Completed)
                    .ok_or_else(|| {
                        sweep_invalid(format!(
                            "Cannot retry '{}' because upstream shard '{}' has no completed output.",
                            task.shard_id, carry.source_shard_id
                        ))
                    })?;
                if let Some(matched) =
                    find_carried_output_file(&prev_src.output_files, &carry.source_relative_path)
                {
                    let disk_path =
                        shard_output_dir(&orig_output_dir, &carry.source_shard_id).join(&matched.path);
                    task.input_files.push(PoolInputFile {
                        remote_name: carry.target_remote_name,
                        local_path: Some(disk_path.to_string_lossy().into_owned()),
                        content_utf8: None,
                        content_base64: None,
                        expected_sha256: matched.sha256.clone(),
                    });
                } else if carry.required {
                    return Err(sweep_invalid(format!(
                        "Cannot retry '{}': required artifact '{}' from completed shard '{}' is missing.",
                        task.shard_id, carry.source_relative_path, carry.source_shard_id
                    )));
                }
            }
            task.carry_artifacts_from = retained_carries;
            retry_tasks.push(task);
        }

        let effective_max_workers = if orig_plan.state_policy == SweepStatePolicyKind::Continuation
            && orig_plan.effective_max_workers == 1
        {
            1
        } else {
            requested_workers
                .min(retry_cases_seen.len().max(1))
                .min(retry_tasks.len().max(1))
                .max(1)
        };

        let retry_pool_req = CreatePoolRequest {
            name: format!("{}-retry", orig_pool_req.name)
                .chars()
                .take(128)
                .collect(),
            project_id: orig_pool_req.project_id,
            partition: orig_pool_req.partition,
            max_workers: effective_max_workers,
            num_cpus: orig_pool_req.num_cpus,
            memory_gb,
            time_limit: time_limit.clone(),
            requested_device: orig_pool_req.requested_device,
            failure_policy: orig_pool_req.failure_policy,
            output_directory: Some(orig_output_dir.to_string_lossy().into_owned()),
            shared_files: orig_pool_req.shared_files.clone(),
            tasks: retry_tasks,
        };

        let retry_plan = StudySweepDagPlanPreview {
            sweep_node_id: orig_plan.sweep_node_id.clone(),
            total_cases: orig_plan.total_cases,
            effective_max_workers,
            requested_max_workers: requested_workers,
            shared_mesh_pinned: orig_plan.shared_mesh_pinned,
            invalidation_scope: orig_plan.invalidation_scope,
            state_policy: orig_plan.state_policy,
            clamping_reason: if effective_max_workers == 1
                && orig_plan.state_policy == SweepStatePolicyKind::Continuation
            {
                Some(PURE_CONTINUATION_CLAMPING_REASON.to_string())
            } else {
                orig_plan.clamping_reason.clone()
            },
            stages_per_case: orig_plan.stages_per_case,
            total_dag_shards: retry_pool_req.tasks.len(),
            pilot_only: orig_plan.pilot_only,
            requested_device: orig_plan.requested_device,
            partition: orig_plan.partition,
        };

        let shard_events: Arc<Mutex<Vec<(String, ShardStatus)>>> = Arc::new(Mutex::default());
        let events_for_hook = Arc::clone(&shard_events);
        let hook: ShardCompletionHook = Arc::new(move |_pid: &str, shard: &PoolShardStatus| {
            if let Ok(mut log) = events_for_hook.lock() {
                log.push((shard.shard_id.clone(), shard.status));
            }
        });

        let new_pool = self
            .pool_manager
            .create_pool_direct(
                owner_id,
                username,
                access_token,
                retry_pool_req.clone(),
                Some(hook),
            )
            .await?;
        let new_pool_id = new_pool.pool_id.clone();
        let pilot_sizing = estimate_pilot_sizing(&retry_plan, &new_pool);

        let mut updated_req = orig_req;
        updated_req.memory_gb = memory_gb;
        updated_req.time_limit = time_limit;
        updated_req.max_workers = requested_workers;
        updated_req.retry_case_ids = Some(retry_cases_seen.into_iter().collect());

        let new_record = StudySweepRunRecord {
            owner_id,
            scene,
            original_request: updated_req,
            plan: retry_plan.clone(),
            compiled_pool_request: retry_pool_req,
            output_directory: orig_output_dir,
            created_at_ms: unix_time_ms(),
            last_shard_events: shard_events,
        };
        {
            let mut runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            if runs.len() >= MAX_SWEEP_RUN_RECORDS {
                prune_old_sweep_records(&mut runs, &self.pool_manager);
            }
            runs.insert(new_pool_id.clone(), new_record);
        }

        Ok(StudySweepDagRunResponse {
            pool_id: new_pool_id,
            plan: retry_plan,
            pool: new_pool,
            pilot_sizing,
        })
    }

    pub fn recorded_shard_events(&self, pool_id: &str, owner_id: i64) -> Option<Vec<(String, ShardStatus)>> {
        let runs = self.runs.lock().ok()?;
        let record = runs.get(pool_id).filter(|r| r.owner_id == owner_id)?;
        record.last_shard_events.lock().ok().map(|v| v.clone())
    }
}

fn shard_case_id(shard_id: &str) -> &str {
    shard_id.split("::").next().unwrap_or(shard_id)
}

fn prune_old_sweep_records(
    runs: &mut HashMap<String, StudySweepRunRecord>,
    pool_manager: &PoolManager,
) {
    let mut candidates: Vec<(u64, String)> = runs
        .iter()
        .filter_map(|(id, record)| {
            let terminal = pool_manager
                .get_pool_direct(id, record.owner_id)
                .map(|d| d.status.is_terminal())
                .unwrap_or(true);
            terminal.then_some((record.created_at_ms, id.clone()))
        })
        .collect();
    candidates.sort_by_key(|(ts, _)| *ts);
    for (_, id) in candidates.into_iter().take(32) {
        runs.remove(&id);
    }
}

// ---------------------------------------------------------------------------
// HTTP v2 Route Handlers
// ---------------------------------------------------------------------------

#[inline(never)]
pub(super) fn router<S: EngineHost>(orchestrator: Arc<StudyDagOrchestrator>) -> axum::Router<S> {
    let wrap = |router: MethodRouter<S>, body_limit: usize| {
        router
            .route_layer(DefaultBodyLimit::max(body_limit))
            .route_layer(Extension(orchestrator.clone()))
            .route_layer(axum::middleware::from_fn(no_store))
    };
    axum::Router::new()
        .route(
            "/v2/platform/microlab/study-sweeps/plan",
            wrap(post(post_study_sweep_plan::<S>), 16 * 1024 * 1024),
        )
        .route(
            "/v2/platform/microlab/study-sweeps/runs",
            wrap(post(post_study_sweep_run::<S>), 16 * 1024 * 1024),
        )
        .route(
            "/v2/platform/microlab/study-sweeps/runs/:pool_id",
            wrap(get(get_study_sweep_run), 64 * 1024),
        )
        .route(
            "/v2/platform/microlab/study-sweeps/runs/:pool_id/retry",
            wrap(post(post_study_sweep_retry), 64 * 1024),
        )
}

async fn capture_live_scene_for_sweep(
    app: &crate::AppState,
    session_id: &str,
    scene_revision: u64,
) -> Result<SceneDocument, ApiError> {
    let stale = || {
        ApiError::conflict_with_code(
            "remote_engine_stale_study",
            "The study changed. Refresh before computing.",
        )
    };
    let session = app.get_live_session(session_id).ok_or_else(stale)?;
    let bound = app.with_live_session(Arc::clone(&session));
    let context = crate::capture_current_live_read_context(&bound).await?;
    if context.session_id != session_id {
        return Err(stale());
    }
    let scene =
        crate::get_or_load_current_live_scene_document_for_context(&bound, &context).await?;
    if scene.revision != scene_revision {
        return Err(stale());
    }
    Ok(scene)
}

async fn post_study_sweep_plan<S: EngineHost>(
    AxumState(host): AxumState<S>,
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    Json(req): Json<SubmitStudySweepDagRequest>,
) -> Result<Json<StudySweepDagPlanPreview>, ApiError> {
    let _ = orchestrator.pool_manager.authenticate_request(&headers).await?;
    let app = host.engine_app().ok_or_else(|| {
        sweep_invalid("Live session host is unavailable for study sweep planning.")
    })?;
    let scene = capture_live_scene_for_sweep(app, &req.session_id, req.scene_revision).await?;
    plan_study_sweep_dag(&scene, &req).map(Json)
}

async fn post_study_sweep_run<S: EngineHost>(
    AxumState(host): AxumState<S>,
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    Json(req): Json<SubmitStudySweepDagRequest>,
) -> Result<(StatusCode, Json<StudySweepDagRunResponse>), ApiError> {
    let (_, user_id, username, access_token) =
        orchestrator.pool_manager.authenticate_request(&headers).await?;
    let app = host.engine_app().ok_or_else(|| {
        sweep_invalid("Live session host is unavailable for study sweep submission.")
    })?;
    let scene = capture_live_scene_for_sweep(app, &req.session_id, req.scene_revision).await?;
    let response = orchestrator
        .submit_scene_sweep_direct(&scene, req, user_id, username, access_token)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn get_study_sweep_run(
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
) -> Result<Json<StudySweepDagRunResponse>, ApiError> {
    let (_, user_id, _, _) = orchestrator.pool_manager.authenticate_request(&headers).await?;
    orchestrator.get_run_direct(&pool_id, user_id).map(Json)
}

async fn post_study_sweep_retry(
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
    Json(retry_req): Json<RetryStudySweepCasesRequest>,
) -> Result<(StatusCode, Json<StudySweepDagRunResponse>), ApiError> {
    let (_, user_id, username, access_token) =
        orchestrator.pool_manager.authenticate_request(&headers).await?;
    let response = orchestrator
        .retry_run_direct(&pool_id, user_id, username, access_token, retry_req)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(response)))
}

fn sweep_invalid(message: impl Into<String>) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_REQUEST,
        "microlab_study_sweep_invalid",
        message.into(),
    )
}

fn sweep_run_not_found() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::NOT_FOUND,
        "microlab_study_sweep_run_not_found",
        "The requested MicroLab study sweep run does not exist.",
    )
}

fn sweep_registry_unavailable() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "microlab_study_sweep_registry_unavailable",
        "Fullmag cannot access the MicroLab study sweep registry right now.",
    )
}
