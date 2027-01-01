//! `Study DAG -> MicroLab Execution Graph` compiler & orchestrator (ADR 0093,
//! Parametric Study Loops Specification v1 §2.3 & §5.1).
//!
//! Compiles a committed `SceneDocument`'s `SweepLoopNode` into a DAG-aware
//! `PoolManager` execution graph supporting `Independent`, `Continuation`,
//! `PipelinedContinuation`, `pilot_only` sizing runs, and selective case retry,
//! while enforcing strict fail-closed GPU lane provenance and inter-case causality.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    path::{Component, Path, PathBuf},
    sync::{atomic::{AtomicUsize, Ordering}, Arc, Mutex},
};

use axum::{
    extract::{DefaultBodyLimit, Extension, Path as AxumPath, State as AxumState},
    http::{HeaderMap, StatusCode},
    routing::{get, post, MethodRouter},
    Json,
};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use fullmag_application::ProposedBisectionPoint;
use fullmag_authoring::{
    PrimitiveStageNode, SceneDocument, ScriptBuilderThermalNoiseState, StudyPipelineDocument,
    StudyPipelineNode, StudyPrimitiveStageKind, SweepAxisSpec, SweepInvalidationScope,
    SweepLoopNode, SweepStatePolicy,
};
use fullmag_plan::sweep_invalidation::{
    expand_sweep_execution_dag_for_pool,
    slice_sweep_frequency_band, ExpandedSweepCase, ExpandedSweepDag, MAX_SWEEP_FREQUENCY_BAND_SIZE,
    SweepDagStageNode,
    PURE_CONTINUATION_CLAMPING_REASON,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    no_store,
    pools::{
        find_carried_output_file, is_symlink, is_valid_slurm_time_limit,
        meets_pcss_resource_minimum, read_nofollow_bounded, sha256_hex, shard_output_dir,
        validate_shard_id, verify_gpu_execution_provenance, CreatePoolRequest, FailurePolicy, PoolControlAction,
        MicroLabPoolDetail, PoolControlDriver, PoolInputFile, PoolManager, PoolShardStatus, PoolStatus, PoolTaskSpec,
        RequestedDevice, ShardArtifactCarrySpec, ShardCompletionHook, ShardExecError, ShardStatus,
        MAX_INPUT_FILE_BYTES, MAX_POOL_TASKS, MIN_PCSS_CPUS, MIN_PCSS_MEMORY_GB,
    },
    queue::Partition,
    unix_time_ms, BoxFuture,
};
use crate::error::ApiError;

pub(super) mod fmr_map;
mod fmr_journal;

const MAX_SWEEP_RUN_RECORDS: usize = 128;
const MU_0_SI: f64 = 4.0e-7 * std::f64::consts::PI;

// Parallel sweep workers execute independent shards, not ranks of one distributed study.
fn validate_sweep_worker_layout(resources: Option<&fullmag_ir::ComputeResourcesIR>) -> Result<(), ApiError> {
    use fullmag_ir::compute_resources::ComputeParallelismIR;
    if resources.is_some_and(|r| matches!(r.parallelism, ComputeParallelismIR::Distributed { .. })) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_study_sweep_mpi_unsupported",
            "A sweep worker cannot execute a distributed study. Each shard needs its own MPI allocation.",
        ));
    }
    Ok(())
}

fn validate_retry_worker_layout(task: &PoolTaskSpec) -> Result<(), ApiError> {
    // Retries use the original pinned shard, even when the live study has since changed.
    #[derive(Deserialize)]
    struct Layout {
        compute_resources: Option<fullmag_ir::ComputeResourcesIR>,
    }
    #[derive(Deserialize)]
    struct PinnedScene {
        study: Layout,
    }
    let source = task.input_files.iter()
        .find(|f| f.remote_name == "fullmag_shard_scene.json")
        .and_then(|f| f.content_utf8.as_deref())
        .ok_or_else(|| sweep_invalid("Missing pinned sweep scene."))?;
    let scene: PinnedScene = serde_json::from_str(source)
        .map_err(|_| sweep_invalid("Invalid resource request in the pinned sweep scene."))?;
    validate_sweep_worker_layout(scene.study.compute_resources.as_ref())
}

fn validate_sweep_pcss_resources(num_cpus: u32, memory_gb: u32) -> Result<(), ApiError> {
    if !meets_pcss_resource_minimum(num_cpus, memory_gb) || num_cpus > 256 || memory_gb > 2048 {
        return Err(sweep_invalid(
            "New PCSS sweeps require 10..=256 CPUs and 24..=2048 GB of memory.",
        ));
    }
    Ok(())
}

fn resolve_retry_pcss_resources(
    original_num_cpus: u32,
    original_memory_gb: u32,
    memory_override_gb: Option<u32>,
) -> Result<(u32, u32), ApiError> {
    let num_cpus = original_num_cpus.max(MIN_PCSS_CPUS);
    let memory_gb = memory_override_gb.unwrap_or(original_memory_gb.max(MIN_PCSS_MEMORY_GB));
    if !meets_pcss_resource_minimum(num_cpus, memory_gb) || num_cpus > 256 || memory_gb > 2048 {
        return Err(sweep_invalid(
            "New sweep retries require 10..=256 CPUs and 24..=2048 GB of memory.",
        ));
    }
    Ok((num_cpus, memory_gb))
}

/// Host boundary for capturing a live committed `SceneDocument`.
pub trait StudySweepHost: Clone + Send + Sync + 'static {
    fn capture_scene<'a>(
        &'a self,
        session_id: &'a str,
        scene_revision: u64,
    ) -> BoxFuture<'a, Result<SceneDocument, ApiError>>;

    fn local_pool_driver(&self) -> Result<Option<Arc<dyn PoolControlDriver>>, ApiError> {
        Ok(None)
    }

    fn local_runtime_capacity(&self, _device: RequestedDevice) -> BoxFuture<'_, (usize, String)> {
        Box::pin(async { (1, "local_runtime_parallelism_unverified".into()) })
    }
}

impl StudySweepHost for Arc<crate::AppState> {
    fn capture_scene<'a>(
        &'a self,
        session_id: &'a str,
        scene_revision: u64,
    ) -> BoxFuture<'a, Result<SceneDocument, ApiError>> {
        Box::pin(async move {
            capture_live_scene_for_sweep(self, session_id, scene_revision).await
        })
    }

    fn local_pool_driver(&self) -> Result<Option<Arc<dyn PoolControlDriver>>, ApiError> {
        let driver = super::local_pool::LocalPoolControlDriver::start(self.clone())?;
        Ok(Some(driver))
    }

    fn local_runtime_capacity(&self, device: RequestedDevice) -> BoxFuture<'_, (usize, String)> {
        Box::pin(super::local_pool::runtime_capacity(self.submit_store_root.clone(), device))
    }
}

#[cfg(test)]
impl StudySweepHost for () {
    fn capture_scene<'a>(
        &'a self,
        _session_id: &'a str,
        _scene_revision: u64,
    ) -> BoxFuture<'a, Result<SceneDocument, ApiError>> {
        Box::pin(async {
            Err(sweep_invalid(
                "Live session host is unavailable for study sweep operations.",
            ))
        })
    }
}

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
#[serde(deny_unknown_fields)]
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
    pub local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmr_max_band_size: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmr_mesh_nodes: Option<usize>,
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
    #[serde(default)]
    pub dag_effective_max_parallelism: usize,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sequential_prefix_stage_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fmr_frequency_bands: Vec<FmrFrequencyBandPreview>,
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
    /// Relative to pool.output_directory. Each attempt owns its own map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmr_map_directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pilot_sizing: Option<PilotSizingEstimate>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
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
/// task limits, shard IDs, retry upstream completeness, and DAG invalidation scope
/// without allocating any Slurm resources.
pub fn plan_study_sweep_dag(
    scene: &SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<StudySweepDagPlanPreview, ApiError> {
    let (preview, _, _, _) = build_plan_and_dag(scene, req)?;
    Ok(preview)
}

/// Compiles a committed `SceneDocument`'s active `SweepLoopNode` into both a
/// `StudySweepDagPlanPreview` and a ready-to-submit DAG-aware `CreatePoolRequest`.
pub fn compile_study_sweep_pool_request(
    scene: &SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<(StudySweepDagPlanPreview, CreatePoolRequest), ApiError> {
    let (preview, pool_req, _) = compile_study_sweep_with_scenes(scene, req)?;
    Ok((preview, pool_req))
}

/// Index ranges are half open. Frequencies are the original samples in SI.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FmrFrequencyBandPreview {
    pub start_index: usize,
    pub end_index_exclusive: usize,
    pub total_count: usize,
    pub first_hz: f64,
    pub last_hz: f64,
}

fn fmr_plan(
    scene: &SceneDocument,
    sweep: &SweepLoopNode,
    dag: &ExpandedSweepDag,
) -> Result<Vec<FmrFrequencyBandPreview>, ApiError> {
    let SweepStatePolicy::PipelinedContinuation { sequential_prefix_until_stage_id, carry_ports, .. } =
        &sweep.state_policy else { return Ok(Vec::new()) };
    let mut stages = Vec::new();
    collect_direct_executable_stages(&sweep.children, &mut stages);
    let [relax, rf] = stages.as_slice() else { return Ok(Vec::new()) };
    if relax.stage_kind != StudyPrimitiveStageKind::Relax
        || rf.stage_kind != StudyPrimitiveStageKind::FrequencyResponse
        || rf.payload.get("frequency_equilibrium_source").and_then(Value::as_str) != Some("relax")
    {
        return Ok(Vec::new());
    }
    if sweep.axes.len() != 1 || sweep.axes[0].si_unit != "A/m"
        || sequential_prefix_until_stage_id != &relax.id
        || carry_ports.iter().any(|rule| rule.from_stage_id != relax.id
            || rule.to_stage_id != relax.id || rule.from_port != "final_state"
            || rule.to_port != "initial_state")
    {
        return Err(sweep_invalid("FMR continuation needs one field axis in A/m and the Relax final_state -> initial_state chain."));
    }
    if resolve_scene_backend(scene) != "fem" || scene.study.fem_magnetization_order.unwrap_or(1) != 1
        || scene.study.requested_precision != "double" || scene.study.requested_mode != "strict"
    {
        return Err(sweep_invalid("Certified FMR continuation requires a strict double-precision FEM P1 model."));
    }
    let component = (0..3).find(|i| sweep.axes[0].target_path
        == format!("interactions.zeeman.field_a_per_m[{i}]"))
        .ok_or_else(|| sweep_invalid("FMR requires a Cartesian Zeeman field axis."))?;
    if sweep.children.iter().any(|node| match node {
        StudyPipelineNode::Primitive(p) => p.enabled
            && p.stage_kind.is_pipeline_input_configuration()
            && p.stage_kind != StudyPrimitiveStageKind::SetField,
        _ => true,
    }) {
        return Err(sweep_invalid("FMR supports a direct SetField, Relax and RF sequence."));
    }
    let field_at = |stage_id: &str, case: &ExpandedSweepCase| -> Result<[f64; 3], ApiError> {
        let field = case.axis_values_si.get(&sweep.axes[0].name)
            .ok_or_else(|| sweep_invalid("FMR field coordinate missing."))?;
        let mut applied = scene.study.external_field.unwrap_or([0.0; 3]);
        applied[component] = field * MU_0_SI;
        for child in &sweep.children {
            let StudyPipelineNode::Primitive(stage) = child else { continue };
            if !stage.enabled { continue; }
            if stage.id == stage_id { break; }
            if stage.stage_kind == StudyPrimitiveStageKind::SetField {
                applied = evaluate_set_field_node_si(stage, &case.axis_values_si)?.map(|x| x * MU_0_SI);
            }
        }
        if applied[component] != field * MU_0_SI || !applied.iter().all(|v| v.is_finite()) {
            return Err(sweep_invalid("Applied field disagrees with the FMR coordinate."));
        }
        Ok(applied)
    };
    for case in &dag.cases {
        if field_at(&relax.id, case)? != field_at(&rf.id, case)? {
            return Err(sweep_invalid("FMR Relax and RF must use the same applied field."));
        }
    }
    for key in ["frequency_k_vector", "k_vector"] {
        if let Some(value) = rf.payload.get(key) {
            let zero = match value {
                Value::Null => true,
                Value::String(s) if s.trim().is_empty() => true,
                Value::String(s) => s.split(',').count() == 3
                    && s.split(',').all(|v| v.trim().parse::<f64>() == Ok(0.0)),
                Value::Array(a) => a.len() == 3 && a.iter().all(|v| v.as_f64() == Some(0.0)),
                _ => false,
            };
            if !zero { return Err(sweep_invalid("FMR power maps require k = 0.")); }
        }
    }
    if rf.payload.get("frequency_observable").and_then(Value::as_str)
        .is_some_and(|observable| observable != "absorbed_power_density")
    {
        return Err(sweep_invalid("A field-resolved FMR power map requires absorbed_power_density."));
    }
    let bands = dag.dag_nodes.iter().filter(|n| n.case_index == 0 && n.stage_id == rf.id)
        .filter_map(|n| n.frequency_band.as_ref());
    let mut previews = Vec::new();
    for band in bands {
        let payload = slice_sweep_frequency_band(&rf.payload, band).map_err(sweep_invalid)?;
        let values = payload["frequency_values_hz"].as_array()
            .ok_or_else(|| sweep_invalid("FMR band is missing a numeric grid."))?;
        let hz = |value: Option<&Value>| value.and_then(Value::as_f64)
            .ok_or_else(|| sweep_invalid("Invalid FMR band boundary."));
        previews.push(FmrFrequencyBandPreview {
            start_index: band.start_index,
            end_index_exclusive: band.end_index_exclusive,
            total_count: band.total_count,
            first_hz: hz(values.first())?,
            last_hz: hz(values.last())?,
        });
    }
    if previews.is_empty() {
        return Err(sweep_invalid("A field-resolved FMR map needs an explicit frequency grid."));
    }
    Ok(previews)
}

fn bind_fmr_shard(
    node: &SweepDagStageNode,
    scene: &SceneDocument,
    carries: &[ShardArtifactCarrySpec],
    params: &mut Value,
    script: &mut String,
) -> Result<(), ApiError> {
    let is_rf = node.stage_kind == StudyPrimitiveStageKind::FrequencyResponse;
    let stage = if is_rf { "rf" } else { "relax" };
    let needs_state = is_rf || node.case_index != 0;
    let input = if is_rf { "m_equilibrium.json" } else { "m_seed.json" };
    if carries.len() != usize::from(needs_state)
        || carries.iter().any(|c| !c.required || c.target_remote_name != input)
    {
        return Err(sweep_invalid("FMR shard is missing its unique upstream Relax output."));
    }
    params["fmr_map"] = true.into();
    params["fmr_stage"] = stage.into();
    if let Some(band) = &node.frequency_band {
        let Some(StudyPipelineNode::Primitive(rf)) =
            scene.study.study_pipeline.as_ref().and_then(|p| p.nodes.first())
            else { return Err(sweep_invalid("Missing materialized FMR response.")) };
        params["frequency_band"] = serde_json::json!(band);
        params["fmr_frequencies_hz"] = rf.payload["frequency_values_hz"].clone();
        params["fmr_frequency_indices"] =
            serde_json::json!((band.start_index..band.end_index_exclusive).collect::<Vec<_>>());
    } else if is_rf {
        return Err(sweep_invalid("Missing FMR frequency indices."));
    }
    // Only the worker that imported and verified the upstream handoff can fill
    // these placeholders. The substituted script is bound by its own digest.
    let pin = if needs_state {
        r#"{"kind":"pinned_artifact","artifact_id":"__FULLMAG_RELAX_HANDOFF_ARTIFACT_ID__","content_sha256":"__FULLMAG_RELAX_HANDOFF_CONTENT_SHA256__"}"#
    } else { "None" };
    // Capture the pin before the DSL snapshots the stage and its ProblemIR.
    script.insert_str(0, &format!(
        "import fullmag as _fm\n_fm.runtime_metadata('fmr_map', {{'stage': '{stage}', 'relax_handoff': {pin}}})\n"
    ));
    Ok(())
}

fn compile_study_sweep_with_scenes(
    scene: &SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<(StudySweepDagPlanPreview, CreatePoolRequest, Vec<SceneDocument>), ApiError> {
    let (preview, sweep_node, dag, selected_case_ids) = build_plan_and_dag(scene, req)?;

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

    let leaf_sweep = leaf_sweep_node(sweep_node);
    let backend_hint = resolve_scene_backend(scene);
    let mut tasks = Vec::with_capacity(selected_nodes.len());
    let mut shard_scenes = Vec::with_capacity(selected_nodes.len());

    for node in selected_nodes {
        let case = case_by_index.get(&node.case_index).ok_or_else(|| {
            sweep_invalid(format!(
                "Expanded DAG node '{}' references unknown case_index {}.",
                node.node_id, node.case_index
            ))
        })?;

        let mut depends_on_shards: Vec<String> = node
            .predecessors
            .iter()
            .filter(|pred| included_shard_ids.contains(pred.as_str()))
            .cloned()
            .collect();

        let carry_artifacts_from = derive_carry_specs(
            &leaf_sweep.state_policy,
            &dag.dag_nodes,
            node,
            &depends_on_shards,
            &node_by_id,
            &included_shard_ids,
        );
        for carry in &carry_artifacts_from {
            if !depends_on_shards.contains(&carry.source_shard_id) {
                depends_on_shards.push(carry.source_shard_id.clone());
            }
        }

        // Certified handoffs enter the accepted pipeline through a pinned
        // artifact. Never load the envelope as a bare magnetization file.
        let fmr_map = !preview.fmr_frequency_bands.is_empty();
        let mut shard_scene = materialize_shard_scene_document(
            scene, sweep_node, case, node, if fmr_map { &[] } else { &carry_artifacts_from },
        )?;
        if fmr_map && node.stage_kind == StudyPrimitiveStageKind::FrequencyResponse {
            if let Some(StudyPipelineNode::Primitive(rf)) =
                shard_scene.study.study_pipeline.as_mut().and_then(|p| p.nodes.first_mut())
            {
                rf.payload.remove("equilibrium_source");
                rf.payload.remove("equilibrium_artifact");
                rf.payload.remove("frequency_equilibrium_artifact");
                rf.payload.insert("frequency_equilibrium_source".into(), "provided".into());
            }
        }
        if fmr_map {
            // Generated FEM meshes must be materialized before the stage snapshots
            // the ProblemIR. Explicit/persisted mesh sources keep their own loader.
            if shard_scene.study.fem_domain_mesh.is_none()
                && shard_scene.study.shared_domain_mesh.domain_mesh_source.is_none()
            {
                shard_scene.study.shared_domain_mesh.build_requested = Some(true);
            }
            // Imported scripts can carry wait_for_solve on both the study and
            // individual stages. A dispatched shard must execute immediately.
            if let Some(StudyPipelineNode::Primitive(stage)) =
                shard_scene.study.study_pipeline.as_mut().and_then(|p| p.nodes.first_mut())
            {
                stage.payload.remove("wait_for_solve");
                stage.payload.remove("interactive_session_requested");
            }
        }
        apply_shard_requested_device(&mut shard_scene, req.requested_device)?;

        let shard_scene_json = serde_json::to_string_pretty(&shard_scene).map_err(|err| {
            sweep_invalid(format!(
                "Failed to serialize materialized shard SceneDocument for '{}': {err}",
                node.node_id
            ))
        })?;
        let shard_scene_sha256 = sha256_hex(shard_scene_json.as_bytes());

        let stage_kind_str = serde_json::to_value(node.stage_kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "relax".to_string());

        let carry_inputs: Vec<&str> = carry_artifacts_from
            .iter()
            .map(|c| c.target_remote_name.as_str())
            .collect();

        let external_field_t = shard_scene.study.external_field;
        let external_field_a_per_m =
            external_field_t.map(|b| [b[0] / MU_0_SI, b[1] / MU_0_SI, b[2] / MU_0_SI]);

        let mut parameters = serde_json::json!({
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
            "external_field_t": external_field_t,
            "external_field_a_per_m": external_field_a_per_m,
        });

        let mut script_source = render_shard_script(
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

        if fmr_map {
            bind_fmr_shard(node, &shard_scene, &carry_artifacts_from, &mut parameters, &mut script_source)?;
        }

        let label = format!("{} :: {} ({})", sweep_node.label, case.case_id, node.stage_id);
        let label_trimmed = if label.len() > 256 {
            label.chars().take(256).collect()
        } else {
            label
        };

        let input_files = vec![PoolInputFile {
            remote_name: "fullmag_shard_scene.json".to_string(),
            local_path: None,
            content_utf8: Some(shard_scene_json),
            content_base64: None,
            expected_sha256: Some(shard_scene_sha256),
        }];

        tasks.push(PoolTaskSpec {
            shard_id: node.node_id.clone(),
            label: label_trimmed,
            script_source,
            input_files,
            parameters: Some(parameters),
            depends_on_shards,
            carry_artifacts_from,
        });
        shard_scenes.push(shard_scene);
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

    Ok((preview, pool_req, shard_scenes))
}

/// Compiles `AdaptiveBisection` midpoint proposals (`case_ref_{depth}_{ordinal:04}`)
/// into ready-to-submit `PoolTaskSpec`s for a warm MicroLab worker pool before teardown
/// (Parametric Study Loops Specification v1 §2.4 & §7.2):
/// - `Independent`: compiles parallel refinement shards with zero inter-case
///   dependencies and no carried seed.
/// - `Continuation` / `PipelinedContinuation`: enforces strict hysteresis causality by
///   seeding ONLY from the accepted left-endpoint `m_final.json` (never the right
///   endpoint across a switching discontinuity), verifies canonical path confinement
///   (zero symlink traversal) and SHA-256 integrity inside `completed_output_dir`,
///   embeds `m_seed.json`, injects a declarative `LoadState` stage into the materialized
///   shard `SceneDocument`, enforces GPU execution-lane provenance fail-closed, and
///   preserves `requires_continuation_reverify` plus refinement metadata in `parameters`.
pub fn compile_adaptive_refinement_tasks(
    scene: &SceneDocument,
    sweep_node: &SweepLoopNode,
    proposals: &[ProposedBisectionPoint],
    existing_case_ids: &[String],
    completed_output_dir: &Path,
    existing_pool_detail: &MicroLabPoolDetail,
) -> Result<Vec<PoolTaskSpec>, ApiError> {
    validate_sweep_worker_layout(scene.study.compute_resources.as_ref())?;
    // 1. Fail-closed GPU execution-lane checks (strict parity with Task 5 / pools.rs).
    let scene_requests_gpu = scene
        .study
        .requested_device
        .trim()
        .eq_ignore_ascii_case("gpu");
    let gpu_required =
        scene_requests_gpu || existing_pool_detail.requested_device == RequestedDevice::Gpu;

    if scene_requests_gpu && existing_pool_detail.requested_device != RequestedDevice::Gpu {
        return Err(execution_lane_violation(
            "ExecutionLaneViolation: scene requests GPU execution, but the MicroLab pool is not configured for GPU (fail-closed; no silent CPU fallback).",
        ));
    }
    if existing_pool_detail.requested_device == RequestedDevice::Gpu
        && existing_pool_detail.partition != Partition::Proxima
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_gpu_partition_required",
            "Requested GPU execution requires the 'proxima' GPU partition; Fullmag never falls back silently to CPU.",
        ));
    }
    if gpu_required {
        for shard in &existing_pool_detail.shards {
            if shard.status == ShardStatus::Completed {
                verify_completed_shard_gpu_provenance(shard)?;
            }
        }
    }

    // 2. Validate sweep_node and enforce single-axis (1D) adaptive bisection contract.
    let dag = expand_sweep_execution_dag_for_pool(sweep_node, None, MAX_POOL_TASKS, false)
        .map_err(|err| sweep_invalid(err.to_string()))?;
    if leaf_sweep_node(sweep_node).id != sweep_node.id {
        return Err(sweep_invalid(format!(
            "Adaptive bisection refinement requires a single 1D SweepLoopNode; nested sweep '{}' is not supported.",
            sweep_node.id
        )));
    }
    if sweep_node.axes.len() != 1 {
        return Err(sweep_invalid(format!(
            "Adaptive bisection refinement requires a single 1D sweep axis on '{}', found {} axes.",
            sweep_node.id,
            sweep_node.axes.len()
        )));
    }
    let axis = &sweep_node.axes[0];

    let mut direct_stages: Vec<&PrimitiveStageNode> = Vec::new();
    collect_direct_executable_stages(&sweep_node.children, &mut direct_stages);
    if direct_stages.is_empty() {
        return Err(sweep_invalid(format!(
            "SweepLoopNode '{}' has no enabled executable child stages for adaptive refinement.",
            sweep_node.id
        )));
    }

    if proposals.is_empty() {
        return Ok(Vec::new());
    }

    let total_tasks = proposals
        .len()
        .checked_mul(direct_stages.len())
        .ok_or_else(|| sweep_invalid("Adaptive refinement task count overflow."))?;
    if total_tasks > MAX_POOL_TASKS {
        return Err(sweep_invalid(format!(
            "Adaptive refinement produces {total_tasks} shards, exceeding the supported pool limit of 1..={MAX_POOL_TASKS}."
        )));
    }

    let state_policy_kind = SweepStatePolicyKind::from(&sweep_node.state_policy);
    let shared_mesh_pinned = matches!(
        dag.invalidation_scope,
        SweepInvalidationScope::SpectralOnly | SweepInvalidationScope::EquilibriumFixedMesh
    );
    let backend_hint = resolve_scene_backend(scene);

    // 3. Resolve inter-case left-endpoint seed producer -> receiver stage bindings
    //    and PipelinedContinuation sequential prefix boundary.
    let seed_receiver_to_producer: HashMap<&str, &str> = match &sweep_node.state_policy {
        SweepStatePolicy::Independent { .. } => HashMap::new(),
        SweepStatePolicy::Continuation { carry_ports, .. }
        | SweepStatePolicy::PipelinedContinuation { carry_ports, .. } => {
            resolve_continuation_seed_bindings(&direct_stages, carry_ports)?
        }
    };
    let pipelined_prefix_idx: Option<usize> = match &sweep_node.state_policy {
        SweepStatePolicy::PipelinedContinuation {
            sequential_prefix_until_stage_id,
            ..
        } => {
            let idx = direct_stages
                .iter()
                .position(|s| s.id == *sequential_prefix_until_stage_id)
                .ok_or_else(|| {
                    sweep_invalid(format!(
                        "PipelinedContinuation sequential_prefix_until_stage_id '{}' was not found among executable stages of sweep '{}'.",
                        sequential_prefix_until_stage_id, sweep_node.id
                    ))
                })?;
            Some(idx)
        }
        SweepStatePolicy::Independent { .. } | SweepStatePolicy::Continuation { .. } => None,
    };

    let existing_case_set: HashSet<&str> =
        existing_case_ids.iter().map(String::as_str).collect();
    let existing_shard_set: HashSet<&str> = existing_pool_detail
        .shards
        .iter()
        .map(|s| s.shard_id.as_str())
        .collect();
    let shard_by_id: HashMap<&str, &PoolShardStatus> = existing_pool_detail
        .shards
        .iter()
        .map(|s| (s.shard_id.as_str(), s))
        .collect();

    let mut seen_ref_case_ids: HashSet<&str> = HashSet::with_capacity(proposals.len());
    let mut seen_intervals: HashSet<(usize, usize)> = HashSet::with_capacity(proposals.len());
    let mut tasks = Vec::with_capacity(total_tasks);

    for (proposal_idx, proposal) in proposals.iter().enumerate() {
        // Validate proposal coordinates, depth, indices, and collision-free case ID.
        if !proposal.midpoint_si.is_finite()
            || !proposal.left_coord_si.is_finite()
            || !proposal.right_coord_si.is_finite()
        {
            return Err(sweep_invalid(format!(
                "Adaptive refinement proposal '{}' contains non-finite coordinates.",
                proposal.refinement_case_id
            )));
        }
        let (lo, hi) = if proposal.left_coord_si <= proposal.right_coord_si {
            (proposal.left_coord_si, proposal.right_coord_si)
        } else {
            (proposal.right_coord_si, proposal.left_coord_si)
        };
        if !(lo < proposal.midpoint_si && proposal.midpoint_si < hi) {
            return Err(sweep_invalid(format!(
                "Adaptive refinement proposal '{}' midpoint_si ({}) must lie strictly between left_coord_si ({}) and right_coord_si ({}).",
                proposal.refinement_case_id,
                proposal.midpoint_si,
                proposal.left_coord_si,
                proposal.right_coord_si
            )));
        }
        if !(1..=8).contains(&proposal.next_depth) {
            return Err(sweep_invalid(format!(
                "Adaptive refinement proposal '{}' has next_depth={} outside [1, 8].",
                proposal.refinement_case_id, proposal.next_depth
            )));
        }
        if proposal.refinement_case_id.contains("::") {
            return Err(sweep_invalid(format!(
                "Adaptive refinement case ID '{}' must not contain '::'.",
                proposal.refinement_case_id
            )));
        }
        validate_shard_id(&proposal.refinement_case_id)?;
        if existing_case_set.contains(proposal.refinement_case_id.as_str()) {
            return Err(sweep_invalid(format!(
                "Adaptive refinement case ID '{}' collides with an existing case_id.",
                proposal.refinement_case_id
            )));
        }
        if !seen_ref_case_ids.insert(proposal.refinement_case_id.as_str()) {
            return Err(sweep_invalid(format!(
                "Duplicate adaptive refinement case ID '{}' in proposals.",
                proposal.refinement_case_id
            )));
        }
        if proposal.left_sample_index.checked_add(1) != Some(proposal.right_sample_index)
            || proposal.right_sample_index >= existing_case_ids.len()
        {
            return Err(sweep_invalid(format!(
                "Adaptive refinement proposal '{}' must target an adjacent scan-order sample interval (i, i+1), got ({}, {}) for {} existing cases.",
                proposal.refinement_case_id,
                proposal.left_sample_index,
                proposal.right_sample_index,
                existing_case_ids.len()
            )));
        }
        if !seen_intervals.insert((proposal.left_sample_index, proposal.right_sample_index)) {
            return Err(sweep_invalid(format!(
                "Duplicate adaptive refinement interval ({}, {}) in proposals.",
                proposal.left_sample_index, proposal.right_sample_index
            )));
        }

        let left_case_id = &existing_case_ids[proposal.left_sample_index];
        let right_case_id = &existing_case_ids[proposal.right_sample_index];

        // Enforce state-policy causality rules fail-closed.
        match &sweep_node.state_policy {
            SweepStatePolicy::Independent { .. } => {
                if proposal.seed_from_left_case_index.is_some() {
                    return Err(sweep_invalid(format!(
                        "Independent sweep '{}' cannot accept refinement proposal '{}' with seed_from_left_case_index={:?}.",
                        sweep_node.id,
                        proposal.refinement_case_id,
                        proposal.seed_from_left_case_index
                    )));
                }
                if proposal.requires_continuation_reverify {
                    return Err(sweep_invalid(format!(
                        "Independent sweep '{}' cannot accept refinement proposal '{}' with requires_continuation_reverify=true.",
                        sweep_node.id, proposal.refinement_case_id
                    )));
                }
            }
            SweepStatePolicy::Continuation { .. }
            | SweepStatePolicy::PipelinedContinuation { .. } => match proposal.seed_from_left_case_index {
                Some(idx) if idx == proposal.left_sample_index => {}
                Some(wrong_idx) => {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "sweep_continuation_causality_violation",
                        format!(
                            "Hysteresis causality violation on '{}': continuation refinement MUST seed strictly from left endpoint {} ('{}'), never sample {} (right endpoint is {}).",
                            proposal.refinement_case_id,
                            proposal.left_sample_index,
                            left_case_id,
                            wrong_idx,
                            proposal.right_sample_index
                        ),
                    ));
                }
                None => {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "sweep_continuation_causality_violation",
                        format!(
                            "Hysteresis causality violation on '{}': continuation refinement MUST provide seed_from_left_case_index=Some({}).",
                            proposal.refinement_case_id, proposal.left_sample_index
                        ),
                    ));
                }
            },
        }

        let refinement_case_index = u32::try_from(existing_case_ids.len() + proposal_idx)
            .map_err(|_| sweep_invalid("Refinement case index overflow."))?;
        let mut axis_values_si = BTreeMap::new();
        axis_values_si.insert(axis.name.clone(), proposal.midpoint_si);
        let synthetic_case = ExpandedSweepCase {
            case_index: refinement_case_index,
            case_id: proposal.refinement_case_id.clone(),
            axis_values_si,
            tuple_indices: vec![refinement_case_index as usize],
        };

        let mut stage_nodes: Vec<SweepDagStageNode> = Vec::with_capacity(direct_stages.len());
        for (stage_idx, stage) in direct_stages.iter().enumerate() {
            let shard_id = format!("{}::{}", proposal.refinement_case_id, stage.id);
            validate_shard_id(&shard_id)?;
            if existing_shard_set.contains(shard_id.as_str()) {
                return Err(sweep_invalid(format!(
                    "Adaptive refinement shard_id '{}' already exists in pool '{}'.",
                    shard_id, existing_pool_detail.pool_id
                )));
            }
            let predecessors = if let Some(prefix_idx) = pipelined_prefix_idx {
                if stage_idx == 0 {
                    Vec::new()
                } else if stage_idx <= prefix_idx {
                    vec![stage_nodes[stage_idx - 1].node_id.clone()]
                } else {
                    // Downstream stateless consumers fan out in parallel from the prefix stage.
                    vec![stage_nodes[prefix_idx].node_id.clone()]
                }
            } else if stage_idx > 0 {
                vec![stage_nodes[stage_idx - 1].node_id.clone()]
            } else {
                Vec::new()
            };
            stage_nodes.push(SweepDagStageNode {
                node_id: shard_id,
                case_index: refinement_case_index,
                case_id: proposal.refinement_case_id.clone(),
                stage_id: stage.id.clone(),
                stage_kind: stage.stage_kind,
                predecessors,
                route_target: None,
                frequency_band: None,
            });
        }

        for (stage_idx, (stage, stage_node)) in
            direct_stages.iter().zip(stage_nodes.iter()).enumerate()
        {
            let mut depends_on_shards = stage_node.predecessors.clone();
            let mut intra_carries: Vec<ShardArtifactCarrySpec> = Vec::new();
            let mut materialize_carries: Vec<ShardArtifactCarrySpec> = Vec::new();
            let mut extra_input_files: Vec<PoolInputFile> = Vec::new();
            let mut seed_source_shard_id: Option<String> = None;
            let mut seed_sha256: Option<String> = None;

            // Attach verified left-endpoint m_seed.json for continuation seed receivers.
            if let Some(&producer_stage_id) = seed_receiver_to_producer.get(stage.id.as_str()) {
                let source_shard_id = format!("{left_case_id}::{producer_stage_id}");
                validate_shard_id(&source_shard_id)?;
                let (seed_file, verified_sha) = load_verified_left_seed_input(
                    &source_shard_id,
                    &shard_by_id,
                    completed_output_dir,
                    gpu_required,
                )?;
                materialize_carries.push(ShardArtifactCarrySpec {
                    source_shard_id: source_shard_id.clone(),
                    source_relative_path: "m_final.json".to_string(),
                    target_remote_name: "m_seed.json".to_string(),
                    required: true,
                });
                extra_input_files.push(seed_file);
                seed_source_shard_id = Some(source_shard_id);
                seed_sha256 = Some(verified_sha);
            }

            // Intra-case handoff from nearest preceding state-producing stage in this refinement case.
            let nearest_intra_producer = stage_nodes[..stage_idx]
                .iter()
                .rev()
                .find(|cand| is_state_producing_stage(cand.stage_kind));
            if let Some(producer) = nearest_intra_producer {
                if is_equilibrium_consumer_stage(stage.stage_kind) {
                    let carry = ShardArtifactCarrySpec {
                        source_shard_id: producer.node_id.clone(),
                        source_relative_path: "m_final.json".to_string(),
                        target_remote_name: "m_equilibrium.json".to_string(),
                        required: true,
                    };
                    materialize_carries.push(carry.clone());
                    intra_carries.push(carry);
                } else if is_state_producing_stage(stage.stage_kind)
                    && seed_source_shard_id.is_none()
                {
                    let carry = ShardArtifactCarrySpec {
                        source_shard_id: producer.node_id.clone(),
                        source_relative_path: "m_final.json".to_string(),
                        target_remote_name: "m_seed.json".to_string(),
                        required: true,
                    };
                    materialize_carries.push(carry.clone());
                    intra_carries.push(carry);
                }
            }
            for carry in &intra_carries {
                if !depends_on_shards.contains(&carry.source_shard_id) {
                    depends_on_shards.push(carry.source_shard_id.clone());
                }
            }

            let mut shard_scene = materialize_shard_scene_document(
                scene,
                sweep_node,
                &synthetic_case,
                stage_node,
                &materialize_carries,
            )?;
            apply_shard_requested_device(&mut shard_scene, existing_pool_detail.requested_device)?;

            let shard_scene_json = serde_json::to_string_pretty(&shard_scene).map_err(|err| {
                sweep_invalid(format!(
                    "Failed to serialize materialized adaptive refinement SceneDocument for '{}': {err}",
                    stage_node.node_id
                ))
            })?;
            let shard_scene_sha256 = sha256_hex(shard_scene_json.as_bytes());

            let stage_kind_str = serde_json::to_value(stage_node.stage_kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "relax".to_string());

            let carry_inputs: Vec<&str> = materialize_carries
                .iter()
                .map(|c| c.target_remote_name.as_str())
                .collect();

            let external_field_t = shard_scene.study.external_field;
            let external_field_a_per_m =
                external_field_t.map(|b| [b[0] / MU_0_SI, b[1] / MU_0_SI, b[2] / MU_0_SI]);

            let parameters = serde_json::json!({
                "sweep_id": sweep_node.id,
                "shard_id": stage_node.node_id,
                "case_index": refinement_case_index,
                "case_id": proposal.refinement_case_id,
                "tuple_indices": synthetic_case.tuple_indices,
                "stage_id": stage_node.stage_id,
                "stage_kind": stage_kind_str,
                "axis_values_si": synthetic_case.axis_values_si,
                "invalidation_scope": dag.invalidation_scope,
                "state_policy": state_policy_kind,
                "shared_mesh_pinned": shared_mesh_pinned,
                "carry_inputs": carry_inputs,
                "external_field_t": external_field_t,
                "external_field_a_per_m": external_field_a_per_m,
                "adaptive_refinement": true,
                "refinement_depth": proposal.next_depth,
                "left_sample_index": proposal.left_sample_index,
                "right_sample_index": proposal.right_sample_index,
                "left_case_id": left_case_id,
                "right_case_id": right_case_id,
                "left_coord_si": proposal.left_coord_si,
                "right_coord_si": proposal.right_coord_si,
                "midpoint_si": proposal.midpoint_si,
                "seed_from_left_case_index": proposal.seed_from_left_case_index,
                "seed_source_shard_id": seed_source_shard_id,
                "seed_sha256": seed_sha256,
                "requires_continuation_reverify": proposal.requires_continuation_reverify,
                "triggers": proposal.triggers,
            });

            let script_source = render_shard_script(
                backend_hint,
                existing_pool_detail.requested_device,
                &sweep_node.id,
                &synthetic_case,
                stage_node,
                &stage_kind_str,
                &materialize_carries,
                shared_mesh_pinned,
                &[],
            );

            let label = format!(
                "{} :: {} [ref d={}] ({})",
                sweep_node.label, proposal.refinement_case_id, proposal.next_depth, stage.id
            );
            let label_trimmed = if label.len() > 256 {
                label.chars().take(256).collect()
            } else {
                label
            };

            let mut input_files = Vec::with_capacity(1 + extra_input_files.len());
            input_files.push(PoolInputFile {
                remote_name: "fullmag_shard_scene.json".to_string(),
                local_path: None,
                content_utf8: Some(shard_scene_json),
                content_base64: None,
                expected_sha256: Some(shard_scene_sha256),
            });
            input_files.extend(extra_input_files);

            tasks.push(PoolTaskSpec {
                shard_id: stage_node.node_id.clone(),
                label: label_trimmed,
                script_source,
                input_files,
                parameters: Some(parameters),
                depends_on_shards,
                carry_artifacts_from: intra_carries,
            });
        }
    }

    Ok(tasks)
}

fn collect_direct_executable_stages<'a>(
    nodes: &'a [StudyPipelineNode],
    out: &mut Vec<&'a PrimitiveStageNode>,
) {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive(p)
                if p.enabled && !p.stage_kind.is_pipeline_input_configuration() =>
            {
                out.push(p);
            }
            StudyPipelineNode::Group(g) if g.enabled => {
                collect_direct_executable_stages(&g.children, out);
            }
            _ => {}
        }
    }
}

fn resolve_continuation_seed_bindings<'a>(
    direct_stages: &[&'a PrimitiveStageNode],
    carry_ports: &[fullmag_authoring::PortCarryRule],
) -> Result<HashMap<&'a str, &'a str>, ApiError> {
    let stage_by_id: HashMap<&str, &PrimitiveStageNode> = direct_stages
        .iter()
        .map(|s| (s.id.as_str(), *s))
        .collect();
    let mut bindings: HashMap<&'a str, &'a str> = HashMap::new();

    if !carry_ports.is_empty() {
        for rule in carry_ports {
            let Some(&src) = stage_by_id.get(rule.from_stage_id.as_str()) else {
                continue;
            };
            let Some(&dst) = stage_by_id.get(rule.to_stage_id.as_str()) else {
                continue;
            };
            if is_state_producing_stage(src.stage_kind) && is_state_producing_stage(dst.stage_kind)
            {
                bindings.entry(dst.id.as_str()).or_insert(src.id.as_str());
            }
        }
        if bindings.is_empty() {
            return Err(sweep_invalid(
                "Continuation carry_ports do not bind any state-producing (Relax/Run) stage for adaptive refinement seed handoff.",
            ));
        }
        return Ok(bindings);
    }

    let first_state = direct_stages
        .iter()
        .find(|s| is_state_producing_stage(s.stage_kind))
        .copied();
    let last_state = direct_stages
        .iter()
        .rev()
        .find(|s| is_state_producing_stage(s.stage_kind))
        .copied();
    match (first_state, last_state) {
        (Some(dst), Some(src)) => {
            bindings.insert(dst.id.as_str(), src.id.as_str());
            Ok(bindings)
        }
        _ => Err(sweep_invalid(
            "Continuation sweep has no state-producing (Relax/Run) stage to carry m_seed.json for adaptive refinement.",
        )),
    }
}

fn verify_completed_shard_gpu_provenance(shard: &PoolShardStatus) -> Result<(), ApiError> {
    let Some(exec) = shard.resolved_execution.as_ref() else {
        return Err(execution_lane_violation(format!(
            "ExecutionLaneViolation: completed shard '{}' lacks resolved_execution provenance when GPU was requested (fail-closed).",
            shard.shard_id
        )));
    };
    if exec.is_null() {
        return Err(execution_lane_violation(format!(
            "ExecutionLaneViolation: completed shard '{}' recorded null resolved_execution when GPU was requested (fail-closed).",
            shard.shard_id
        )));
    }
    let top_fallback = exec
        .get("resolved_fallback")
        .or_else(|| exec.get("fallback"));
    let top_fallback_used = exec
        .get("fallback_used")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || top_fallback
            .and_then(|f| {
                f.get("occurred")
                    .and_then(|v| v.as_bool())
                    .or_else(|| f.as_bool())
            })
            .unwrap_or(false);
    if top_fallback_used {
        return Err(execution_lane_violation(format!(
            "ExecutionLaneViolation: completed shard '{}' recorded fallback execution when GPU was requested (fail-closed).",
            shard.shard_id
        )));
    }

    let eff = exec.get("effective_execution");
    let cmd = exec.get("command_resolved_execution");
    let map_lane_err = |err: ShardExecError| match err {
        ShardExecError::ExecutionLaneViolation { summary, .. } => execution_lane_violation(summary),
        ShardExecError::Deterministic { summary, .. } => execution_lane_violation(summary),
        ShardExecError::Transient(msg) => execution_lane_violation(msg),
        ShardExecError::Cancelled => execution_lane_violation("Shard execution was cancelled."),
    };

    if eff.is_some() || cmd.is_some() {
        if let Some(eff_val) = eff {
            verify_gpu_execution_provenance(eff_val, top_fallback, "shard.effective_execution")
                .map_err(map_lane_err)?;
        }
        if let Some(cmd_val) = cmd {
            verify_gpu_execution_provenance(
                cmd_val,
                top_fallback,
                "shard.command_resolved_execution",
            )
            .map_err(map_lane_err)?;
        }
    } else {
        verify_gpu_execution_provenance(exec, top_fallback, "shard.resolved_execution")
            .map_err(map_lane_err)?;
    }

    Ok(())
}

fn load_verified_left_seed_input(
    source_shard_id: &str,
    shard_by_id: &HashMap<&str, &PoolShardStatus>,
    completed_output_dir: &Path,
    gpu_required: bool,
) -> Result<(PoolInputFile, String), ApiError> {
    let src_shard = shard_by_id
        .get(source_shard_id)
        .copied()
        .filter(|s| s.status == ShardStatus::Completed)
        .ok_or_else(|| {
            sweep_invalid(format!(
                "Cannot seed adaptive refinement: left-endpoint shard '{source_shard_id}' is missing or not completed."
            ))
        })?;

    if gpu_required {
        verify_completed_shard_gpu_provenance(src_shard)?;
    }

    let matched = find_carried_output_file(&src_shard.output_files, "m_final.json").ok_or_else(
        || {
            sweep_invalid(format!(
                "Cannot seed adaptive refinement: completed left-endpoint shard '{source_shard_id}' did not produce m_final.json."
            ))
        },
    )?;

    let expected_sha = matched.sha256.as_deref().ok_or_else(|| {
        sweep_invalid(format!(
            "Cannot seed adaptive refinement: completed left-endpoint artifact '{}' from shard '{source_shard_id}' lacks a verified SHA-256 digest.",
            matched.path
        ))
    })?;

    if !completed_output_dir.is_absolute() {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_pool_path_forbidden",
            format!(
                "completed_output_dir must be an absolute path for left-endpoint seed '{source_shard_id}' (fail-closed)."
            ),
        ));
    }
    if completed_output_dir
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_pool_path_forbidden",
            format!(
                "completed_output_dir must not contain '..' components for left-endpoint seed '{source_shard_id}' (fail-closed)."
            ),
        ));
    }
    for ancestor in completed_output_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        if fs::symlink_metadata(ancestor).is_ok() && is_symlink(ancestor) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "microlab_pool_path_forbidden",
                format!(
                    "completed_output_dir cannot be or traverse a symbolic link for left-endpoint seed '{source_shard_id}' (fail-closed)."
                ),
            ));
        }
    }

    let canon_output_dir = fs::canonicalize(completed_output_dir).map_err(|err| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_pool_path_forbidden",
            format!(
                "Could not canonicalize completed_output_dir for left-endpoint seed '{source_shard_id}': {err}"
            ),
        )
    })?;

    let disk_path = shard_output_dir(completed_output_dir, source_shard_id).join(&matched.path);
    let rel_from_output = disk_path.strip_prefix(completed_output_dir).map_err(|_| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_pool_path_forbidden",
            format!(
                "Left-endpoint seed '{}' from shard '{source_shard_id}' escaped completed_output_dir (fail-closed).",
                matched.path
            ),
        )
    })?;

    let mut cursor = completed_output_dir.to_path_buf();
    for comp in rel_from_output.components() {
        match comp {
            Component::Normal(seg) => {
                cursor.push(seg);
                if is_symlink(&cursor) {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "microlab_pool_path_forbidden",
                        format!(
                            "Left-endpoint seed '{}' from shard '{source_shard_id}' traverses a symbolic link at '{}' (fail-closed).",
                            matched.path,
                            seg.to_string_lossy()
                        ),
                    ));
                }
            }
            _ => {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "microlab_pool_path_forbidden",
                    format!(
                        "Left-endpoint seed '{}' from shard '{source_shard_id}' contains an unsafe path component (fail-closed).",
                        matched.path
                    ),
                ));
            }
        }
    }

    let canon_disk_path = fs::canonicalize(&disk_path).map_err(|err| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_pool_path_forbidden",
            format!(
                "Could not canonicalize left-endpoint seed '{}' from shard '{source_shard_id}': {err}",
                matched.path
            ),
        )
    })?;
    if !canon_disk_path.starts_with(&canon_output_dir) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_pool_path_forbidden",
            format!(
                "Left-endpoint seed '{}' from shard '{source_shard_id}' resolved outside completed_output_dir (fail-closed).",
                matched.path
            ),
        ));
    }

    let bytes = read_nofollow_bounded(&canon_disk_path, MAX_INPUT_FILE_BYTES)?;
    let actual_sha = sha256_hex(&bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha.trim()) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_pool_input_sha256_mismatch",
            format!(
                "SHA-256 verification failed for left-endpoint seed '{}' from shard '{source_shard_id}': expected {expected_sha}, computed {actual_sha}.",
                matched.path
            ),
        ));
    }

    let input_file = match String::from_utf8(bytes) {
        Ok(utf8) => PoolInputFile {
            remote_name: "m_seed.json".to_string(),
            local_path: None,
            content_utf8: Some(utf8),
            content_base64: None,
            expected_sha256: Some(actual_sha.clone()),
        },
        Err(err) => PoolInputFile {
            remote_name: "m_seed.json".to_string(),
            local_path: None,
            content_utf8: None,
            content_base64: Some(BASE64_STANDARD.encode(err.into_bytes())),
            expected_sha256: Some(actual_sha.clone()),
        },
    };

    Ok((input_file, actual_sha))
}

fn execution_lane_violation(message: impl Into<String>) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_REQUEST,
        "microlab_execution_lane_violation",
        message.into(),
    )
}

/// Materializes an isolated per-shard `SceneDocument` from the committed scene and
/// active `SweepLoopNode`:
/// - Applies every enclosing sweep axis `target_path` mutation for `case.axis_values_si`
///   (converting SI magnetic field `A/m` to Tesla `T` for `SceneDocument.study.external_field`).
/// - Evaluates preceding companion `set_field` nodes in pure SI `A/m` (`h_ext_a_per_m_expr`
///   and spherical `h_ext_spherical_si_expr`) and stores `B_ext = mu_0 * H_ext` in Tesla (`T`)
///   inside `study.external_field`.
/// - Isolates `study.study_pipeline` to the single target stage `node.stage_id` (prepended by
///   a declarative `LoadState` stage when `m_seed.json` is carried, never touching
///   `study.initial_state` which would eagerly open the file at render time), substituting any
///   `$sw.<axis>` payload expressions and binding carried `m_equilibrium.json` artifacts while
///   preserving all scene objects, materials, and physics modules.
pub fn materialize_shard_scene_document(
    scene: &SceneDocument,
    sweep_node: &SweepLoopNode,
    case: &ExpandedSweepCase,
    node: &SweepDagStageNode,
    carry_inputs: &[ShardArtifactCarrySpec],
) -> Result<SceneDocument, ApiError> {
    let mut shard_scene = scene.clone();
    shard_scene.study.wait_for_solve = Some(false);
    shard_scene.study.interactive_session_requested = Some(false);
    shard_scene.study.output_storage = None;

    let mut axes: Vec<&SweepAxisSpec> = Vec::new();
    let mut active_set_fields: Vec<&PrimitiveStageNode> = Vec::new();
    let mut target_stage: Option<PrimitiveStageNode> = None;

    collect_shard_context_from_sweep(
        sweep_node,
        &node.stage_id,
        &mut axes,
        &mut active_set_fields,
        &mut target_stage,
    );

    let mut stage = target_stage.ok_or_else(|| {
        sweep_invalid(format!(
            "Target primitive stage '{}' for shard '{}' was not found inside SweepLoopNode '{}'.",
            node.stage_id, node.node_id, sweep_node.id
        ))
    })?;

    // 1. Apply all axis target_path mutations in declared outer-to-inner order.
    for axis in &axes {
        let &val = case.axis_values_si.get(&axis.name).ok_or_else(|| {
            sweep_invalid(format!(
                "Expanded case '{}' is missing SI coordinate for axis '{}'.",
                case.case_id, axis.name
            ))
        })?;
        if !val.is_finite() {
            return Err(sweep_invalid(format!(
                "Axis '{}' has non-finite SI value in case '{}'.",
                axis.name, case.case_id
            )));
        }
        apply_axis_target_mutation(&mut shard_scene, &mut stage, axis, val)?;
    }

    // 2. Evaluate preceding companion `set_field` nodes in pure SI `A/m` and store
    //    `B_ext = mu_0 * H_ext` in Tesla (`T`) inside `study.external_field` per
    //    Fullmag's `SceneDocument.study.external_field` contract (`study.b_ext`).
    for sf in active_set_fields {
        let h_ext = evaluate_set_field_node_si(sf, &case.axis_values_si)?;
        shard_scene.study.external_field = Some([
            h_ext[0] * MU_0_SI,
            h_ext[1] * MU_0_SI,
            h_ext[2] * MU_0_SI,
        ]);
    }

    // 3. Substitute any `$sw.<axis>` tokens inside target stage payload.
    let mut resolved_payload = BTreeMap::new();
    for (k, v) in stage.payload {
        resolved_payload.insert(k, substitute_sweep_refs_in_value(&v, &case.axis_values_si)?);
    }
    stage.payload = match &node.frequency_band {
        Some(band) => slice_sweep_frequency_band(&resolved_payload, band).map_err(sweep_invalid)?,
        None => resolved_payload,
    };

    // 4. Bind carried upstream state artifacts:
    //    - `m_seed.json`: prepend a declarative `LoadState` stage before the target stage
    //      (never mutate `study.initial_state`, which eagerly opens the file on script render).
    //    - `m_equilibrium.json`: wire the canonical stage equilibrium artifact fields.
    //    Note: `Relax` / `Run` runners automatically emit `RUNNER_FINAL_STATE_FILE` (`m_final.json`).
    let mut pipeline_nodes = Vec::with_capacity(2);
    for carry in carry_inputs {
        match carry.target_remote_name.as_str() {
            "m_seed.json" => {
                let mut load_payload = BTreeMap::new();
                load_payload.insert(
                    "state_path".to_string(),
                    Value::String("m_seed.json".to_string()),
                );
                load_payload.insert("format".to_string(), Value::String("json".to_string()));
                pipeline_nodes.push(StudyPipelineNode::Primitive(PrimitiveStageNode {
                    id: format!("{}_load_seed", stage.id),
                    label: format!("Load Seed State ({})", stage.id),
                    enabled: true,
                    notes: None,
                    source: stage.source,
                    stage_kind: StudyPrimitiveStageKind::LoadState,
                    payload: load_payload,
                }));
            }
            "m_equilibrium.json" => match stage.stage_kind {
                StudyPrimitiveStageKind::Eigenmodes => {
                    stage.payload.insert(
                        "eigen_equilibrium_source".to_string(),
                        Value::String("artifact".to_string()),
                    );
                    stage.payload.insert(
                        "eigen_equilibrium_artifact".to_string(),
                        Value::String("m_equilibrium.json".to_string()),
                    );
                }
                StudyPrimitiveStageKind::FrequencyResponse => {
                    stage.payload.insert(
                        "frequency_equilibrium_source".to_string(),
                        Value::String("artifact".to_string()),
                    );
                    stage.payload.insert(
                        "frequency_equilibrium_artifact".to_string(),
                        Value::String("m_equilibrium.json".to_string()),
                    );
                }
                _ => {
                    stage.payload.insert(
                        "equilibrium_source".to_string(),
                        Value::String("artifact".to_string()),
                    );
                    stage.payload.insert(
                        "equilibrium_artifact".to_string(),
                        Value::String("m_equilibrium.json".to_string()),
                    );
                }
            },
            _ => {}
        }
    }
    let has_assignments = stage.payload.contains_key("magnetization_assignments")
        || stage.payload.contains_key("stage_magnetization_assignments");
    pipeline_nodes.push(StudyPipelineNode::Primitive(stage));

    // 5. Replace study_pipeline / stages with the isolated shard pipeline.
    shard_scene.study.stages.clear();
    shard_scene.study.study_pipeline = Some(StudyPipelineDocument {
        // The loop is fully expanded. The single-stage capture contract
        // uses v2 for authored assignments and v1 for ordinary stages.
        version: if has_assignments { "study_pipeline.v2" } else { "study_pipeline.v1" }.into(),
        nodes: pipeline_nodes,
    });

    Ok(shard_scene)
}

fn collect_shard_context_from_sweep<'a>(
    sweep: &'a SweepLoopNode,
    target_stage_id: &str,
    axes: &mut Vec<&'a SweepAxisSpec>,
    set_fields: &mut Vec<&'a PrimitiveStageNode>,
    target_stage: &mut Option<PrimitiveStageNode>,
) {
    axes.extend(sweep.axes.iter());
    fn walk<'a>(
        nodes: &'a [StudyPipelineNode],
        target_stage_id: &str,
        axes: &mut Vec<&'a SweepAxisSpec>,
        set_fields: &mut Vec<&'a PrimitiveStageNode>,
        target_stage: &mut Option<PrimitiveStageNode>,
    ) {
        for node in nodes {
            if target_stage.is_some() {
                return;
            }
            match node {
                StudyPipelineNode::Primitive(p) if p.enabled => {
                    if p.stage_kind == StudyPrimitiveStageKind::SetField {
                        set_fields.push(p);
                    } else if p.id == target_stage_id {
                        *target_stage = Some(p.clone());
                        return;
                    }
                }
                StudyPipelineNode::Group(g) if g.enabled => {
                    walk(&g.children, target_stage_id, axes, set_fields, target_stage);
                }
                StudyPipelineNode::Sweep(child) if child.enabled => {
                    collect_shard_context_from_sweep(
                        child,
                        target_stage_id,
                        axes,
                        set_fields,
                        target_stage,
                    );
                }
                _ => {}
            }
        }
    }
    walk(&sweep.children, target_stage_id, axes, set_fields, target_stage);
}

fn evaluate_set_field_node_si(
    node: &PrimitiveStageNode,
    axis_values_si: &BTreeMap<String, f64>,
) -> Result<[f64; 3], ApiError> {
    let has_cart = node.payload.contains_key("h_ext_a_per_m_expr");
    let has_sph = node.payload.contains_key("h_ext_spherical_si_expr");
    if has_cart && has_sph {
        return Err(sweep_invalid(format!(
            "set_field stage '{}' cannot specify both h_ext_a_per_m_expr and h_ext_spherical_si_expr.",
            node.id
        )));
    }
    if let Some(sph) = node.payload.get("h_ext_spherical_si_expr") {
        let obj = sph.as_object().ok_or_else(|| {
            sweep_invalid(format!(
                "set_field stage '{}' h_ext_spherical_si_expr must be a JSON object.",
                node.id
            ))
        })?;
        let mag_val = obj.get("magnitude_a_per_m").ok_or_else(|| {
            sweep_invalid(format!(
                "set_field stage '{}' h_ext_spherical_si_expr is missing 'magnitude_a_per_m'.",
                node.id
            ))
        })?;
        let theta_val = obj.get("theta_rad").ok_or_else(|| {
            sweep_invalid(format!(
                "set_field stage '{}' h_ext_spherical_si_expr is missing 'theta_rad'.",
                node.id
            ))
        })?;
        let phi_val = obj.get("phi_rad").ok_or_else(|| {
            sweep_invalid(format!(
                "set_field stage '{}' h_ext_spherical_si_expr is missing 'phi_rad'.",
                node.id
            ))
        })?;
        let mag = resolve_sweep_scalar_expr(mag_val, axis_values_si, &node.id)?;
        let theta = resolve_sweep_scalar_expr(theta_val, axis_values_si, &node.id)?;
        let phi = resolve_sweep_scalar_expr(phi_val, axis_values_si, &node.id)?;
        let (sin_t, cos_t) = theta.sin_cos();
        let (sin_p, cos_p) = phi.sin_cos();
        let vec = [mag * sin_t * cos_p, mag * sin_t * sin_p, mag * cos_t];
        if !vec.iter().all(|v| v.is_finite()) {
            return Err(sweep_invalid(format!(
                "set_field stage '{}' spherical SI evaluation produced a non-finite field component.",
                node.id
            )));
        }
        return Ok(vec);
    }
    if let Some(cart) = node.payload.get("h_ext_a_per_m_expr") {
        let arr = cart
            .as_array()
            .filter(|a| a.len() == 3)
            .ok_or_else(|| {
                sweep_invalid(format!(
                    "set_field stage '{}' h_ext_a_per_m_expr must be a 3-element array.",
                    node.id
                ))
            })?;
        let hx = resolve_sweep_scalar_expr(&arr[0], axis_values_si, &node.id)?;
        let hy = resolve_sweep_scalar_expr(&arr[1], axis_values_si, &node.id)?;
        let hz = resolve_sweep_scalar_expr(&arr[2], axis_values_si, &node.id)?;
        return Ok([hx, hy, hz]);
    }
    Err(sweep_invalid(format!(
        "set_field stage '{}' requires either h_ext_a_per_m_expr or h_ext_spherical_si_expr.",
        node.id
    )))
}

fn resolve_sweep_scalar_expr(
    val: &Value,
    axis_values_si: &BTreeMap<String, f64>,
    stage_id: &str,
) -> Result<f64, ApiError> {
    if let Some(num) = val.as_f64() {
        if num.is_finite() {
            return Ok(num);
        }
        return Err(sweep_invalid(format!(
            "Stage '{stage_id}' contains a non-finite numeric expression."
        )));
    }
    if let Some(s) = val.as_str() {
        if let Some(axis_name) = s.strip_prefix("$sw.") {
            let &resolved = axis_values_si.get(axis_name).ok_or_else(|| {
                sweep_invalid(format!(
                    "Stage '{stage_id}' references unknown sweep axis '{s}'."
                ))
            })?;
            if resolved.is_finite() {
                return Ok(resolved);
            }
            return Err(sweep_invalid(format!(
                "Stage '{stage_id}' resolved non-finite value for axis '{s}'."
            )));
        }
        if let Ok(parsed) = s.trim().parse::<f64>() {
            if parsed.is_finite() {
                return Ok(parsed);
            }
        }
    }
    Err(sweep_invalid(format!(
        "Stage '{stage_id}' contains unsupported scalar expression {val}."
    )))
}

fn substitute_sweep_refs_in_value(
    val: &Value,
    axis_values_si: &BTreeMap<String, f64>,
) -> Result<Value, ApiError> {
    match val {
        Value::String(s) => {
            if let Some(axis_name) = s.strip_prefix("$sw.") {
                let &resolved = axis_values_si.get(axis_name).ok_or_else(|| {
                    sweep_invalid(format!("Stage payload references unknown sweep axis '{s}'."))
                })?;
                if !resolved.is_finite() {
                    return Err(sweep_invalid(format!(
                        "Sweep axis '{s}' resolved to a non-finite value."
                    )));
                }
                Ok(serde_json::json!(resolved))
            } else {
                Ok(Value::String(s.clone()))
            }
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(substitute_sweep_refs_in_value(item, axis_values_si)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), substitute_sweep_refs_in_value(v, axis_values_si)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn split_segment_index(segment: &str) -> (&str, Option<&str>) {
    if let Some(pos) = segment.find('[') {
        if segment.ends_with(']') {
            let base = &segment[..pos];
            let inner = segment[pos + 1..segment.len() - 1]
                .trim_matches(|c| c == '"' || c == '\'');
            return (base, Some(inner));
        }
    }
    (segment, None)
}

fn apply_axis_target_mutation(
    scene: &mut SceneDocument,
    stage: &mut PrimitiveStageNode,
    axis: &SweepAxisSpec,
    val_si: f64,
) -> Result<(), ApiError> {
    let raw_segments: Vec<&str> = axis.target_path.trim().split('.').collect();
    if raw_segments.is_empty() {
        return Err(sweep_invalid(format!(
            "Axis '{}' has empty target_path.",
            axis.name
        )));
    }
    let parsed: Vec<(&str, Option<&str>)> = raw_segments
        .iter()
        .map(|seg| split_segment_index(seg))
        .collect();
    let head = parsed[0].0;

    // 1. External / Zeeman field mutations -> `scene.study.external_field` in Tesla (`T`),
    //    matching Fullmag's `SceneDocument.study.external_field` (`study.b_ext`) contract.
    if (head == "interactions" && parsed.get(1).is_some_and(|p| p.0 == "zeeman"))
        || head == "zeeman"
        || head.starts_with("h_ext")
        || head.starts_with("b_ext")
    {
        let b_val = if axis.si_unit.eq_ignore_ascii_case("T") {
            val_si
        } else {
            val_si * MU_0_SI
        };
        let (last_name, last_idx) = *parsed.last().unwrap();
        let component_idx = match last_idx {
            Some("0") | Some("x") | Some("X") => Some(0usize),
            Some("1") | Some("y") | Some("Y") => Some(1usize),
            Some("2") | Some("z") | Some("Z") => Some(2usize),
            _ => match last_name.to_ascii_lowercase().as_str() {
                "x" | "hx" | "bx" | "h_ext_x" | "b_ext_x" => Some(0),
                "y" | "hy" | "by" | "h_ext_y" | "b_ext_y" => Some(1),
                "z" | "hz" | "bz" | "h_ext_z" | "b_ext_z" => Some(2),
                _ => None,
            },
        };
        let field = scene.study.external_field.get_or_insert([0.0, 0.0, 0.0]);
        if let Some(ci) = component_idx {
            field[ci] = b_val;
        } else {
            let norm = (field[0] * field[0] + field[1] * field[1] + field[2] * field[2]).sqrt();
            if norm > 0.0 {
                let scale = b_val / norm;
                field[0] *= scale;
                field[1] *= scale;
                field[2] *= scale;
            } else {
                *field = [b_val, 0.0, 0.0];
            }
        }
        return Ok(());
    }

    // 2. Material / DMI / Anisotropy / Exchange mutations -> `scene.materials[...].properties`.
    if head == "material"
        || head == "materials"
        || (head == "objects" && parsed.get(2).is_some_and(|p| p.0 == "material"))
        || head == "dmi"
        || head == "anisotropy"
        || (head == "interactions"
            && parsed
                .get(1)
                .is_some_and(|p| matches!(p.0, "dmi" | "anisotropy" | "exchange")))
    {
        let prop_name = parsed.last().map(|p| p.0).unwrap_or("");
        if prop_name.eq_ignore_ascii_case("rotated_interfacial_dmi") {
            scene.study.rotated_interfacial_dmi = Some(val_si);
            return Ok(());
        }
        let target_material_ids: Option<HashSet<String>> = if head == "objects" {
            let obj_sel = parsed[0].1.or_else(|| parsed.get(1).map(|p| p.0));
            if let Some(sel) = obj_sel {
                let ids: HashSet<String> = scene
                    .objects
                    .iter()
                    .enumerate()
                    .filter(|(idx, obj)| {
                        obj.id == sel
                            || obj.name == sel
                            || sel.parse::<usize>().ok() == Some(*idx)
                    })
                    .map(|(_, obj)| obj.material_ref.clone())
                    .collect();
                Some(ids)
            } else {
                None
            }
        } else if head == "materials" {
            let mat_sel = parsed[0].1.or_else(|| {
                (parsed.len() >= 3).then_some(parsed[1].0)
            });
            if let Some(sel) = mat_sel {
                let ids: HashSet<String> = scene
                    .materials
                    .iter()
                    .enumerate()
                    .filter(|(idx, mat)| {
                        mat.id == sel
                            || mat.name == sel
                            || sel.parse::<usize>().ok() == Some(*idx)
                    })
                    .map(|(_, mat)| mat.id.clone())
                    .collect();
                Some(ids)
            } else {
                None
            }
        } else {
            None
        };

        for mat in &mut scene.materials {
            if let Some(ref allowed) = target_material_ids {
                if !allowed.contains(&mat.id) {
                    continue;
                }
            }
            apply_material_property_si(&mut mat.properties, prop_name, val_si);
        }
        return Ok(());
    }

    // 3. Temperature mutations -> `scene.study.thermal_noise`.
    if head.starts_with("temperature") {
        let existing_seed = scene
            .study
            .thermal_noise
            .as_ref()
            .and_then(|inner| inner.as_ref())
            .and_then(|tn| tn.seed.clone());
        scene.study.thermal_noise = Some(Some(ScriptBuilderThermalNoiseState {
            temperature: val_si,
            seed: existing_seed,
        }));
        return Ok(());
    }

    // 4. Geometry / Object / Mesh mutations -> `scene.objects` & `scene.study.mesh_defaults`.
    if head == "mesh" {
        let field = parsed.last().map(|p| p.0).unwrap_or("");
        let text = format!("{val_si:.12e}");
        match field.to_ascii_lowercase().as_str() {
            "hmax" | "max_edge" | "cell_size" | "maximum_element_size" => {
                scene.study.mesh_defaults.hmax = text.clone();
                scene.study.mesh_defaults.maximum_element_size = Some(text.clone());
                scene.study.shared_domain_mesh.hmax = text.clone();
                scene.study.shared_domain_mesh.maximum_element_size = Some(text);
            }
            "hmin" | "min_edge" | "minimum_element_size" => {
                scene.study.mesh_defaults.hmin = text.clone();
                scene.study.mesh_defaults.minimum_element_size = Some(text.clone());
                scene.study.shared_domain_mesh.hmin = text.clone();
                scene.study.shared_domain_mesh.minimum_element_size = Some(text);
            }
            "size_factor" => {
                scene.study.mesh_defaults.size_factor = val_si;
                scene.study.shared_domain_mesh.size_factor = val_si;
            }
            _ => {}
        }
        return Ok(());
    }

    if head == "geometry" || head == "objects" {
        let selector = if head == "objects" {
            parsed[0].1.or_else(|| parsed.get(1).map(|p| p.0))
        } else {
            (parsed.len() >= 3).then_some(parsed[1].0)
        };
        let (param_name, param_idx) = *parsed.last().unwrap();
        let canonical_key = param_name.trim_end_matches("_m");
        for (idx, obj) in scene.objects.iter_mut().enumerate() {
            if let Some(sel) = selector {
                let matches = obj.id == sel
                    || obj.name == sel
                    || obj.geometry.geometry_kind == sel
                    || obj.geometry.geometry_name.as_deref() == Some(sel)
                    || sel.parse::<usize>().ok() == Some(idx);
                if !matches {
                    continue;
                }
            }
            if parsed.iter().any(|p| p.0 == "transform") {
                if let Some(ci) = param_idx.and_then(|s| s.parse::<usize>().ok()).filter(|&i| i < 3) {
                    if param_name.contains("scale") {
                        obj.transform.scale[ci] = val_si;
                    } else {
                        obj.transform.translation[ci] = val_si;
                    }
                }
            } else if let Some(map) = obj.geometry.geometry_params.as_object_mut() {
                if map.contains_key(param_name) {
                    map.insert(param_name.to_string(), serde_json::json!(val_si));
                } else {
                    map.insert(canonical_key.to_string(), serde_json::json!(val_si));
                }
            }
        }
        return Ok(());
    }

    // 5. Canonical spectral / drive stage mutations -> write ONLY canonical keys accepted
    //    by `direct_problem.py` (`eigen_k_vector`, `eigen_target_frequency`,
    //    `frequency_k_vector`, `frequency_values_hz`, `frequency_excitation_field_au_per_m`)
    //    and fail closed on unsupported stage target paths!
    let (last_name, last_idx) = *parsed.last().unwrap();
    let last_lower = last_name.to_ascii_lowercase();
    let vec3_component = match last_idx {
        Some("0") | Some("x") | Some("X") => Some(0usize),
        Some("1") | Some("y") | Some("Y") => Some(1usize),
        Some("2") | Some("z") | Some("Z") => Some(2usize),
        _ => match last_lower.as_str() {
            "x" | "kx" | "k_x" | "hx" | "h_x" => Some(0),
            "y" | "ky" | "k_y" | "hy" | "h_y" => Some(1),
            "z" | "kz" | "k_z" | "hz" | "h_z" => Some(2),
            _ => None,
        },
    };

    if head == "k_sampling" || (head == "eigen" && last_lower.starts_with("k_")) {
        let Some(ci) = vec3_component else {
            return Err(sweep_invalid(format!(
                "Unsupported k-vector sweep target_path '{}' on axis '{}': expected a component selector ([0..2], k_x, k_y, or k_z).",
                axis.target_path, axis.name
            )));
        };
        let key = match stage.stage_kind {
            StudyPrimitiveStageKind::Eigenmodes => Some("eigen_k_vector"),
            StudyPrimitiveStageKind::FrequencyResponse => Some("frequency_k_vector"),
            _ => None,
        };
        if let Some(payload_key) = key {
            let mut vec = stage
                .payload
                .get(payload_key)
                .and_then(Value::as_array)
                .filter(|a| a.len() == 3)
                .map(|a| {
                    [
                        a[0].as_f64().unwrap_or(0.0),
                        a[1].as_f64().unwrap_or(0.0),
                        a[2].as_f64().unwrap_or(0.0),
                    ]
                })
                .unwrap_or([0.0, 0.0, 0.0]);
            vec[ci] = val_si;
            stage
                .payload
                .insert(payload_key.to_string(), serde_json::json!(vec));
        }
        return Ok(());
    }

    let is_frequency_target = head == "frequency_hz"
        || (head == "eigen" && matches!(last_lower.as_str(), "frequency_hz" | "target_frequency"))
        || (head == "drive" && last_lower.starts_with("frequency"))
        || (head == "frequency_response" && last_lower.starts_with("frequency"));
    if is_frequency_target {
        match stage.stage_kind {
            StudyPrimitiveStageKind::Eigenmodes => {
                stage
                    .payload
                    .insert("eigen_target_frequency".to_string(), serde_json::json!(val_si));
            }
            StudyPrimitiveStageKind::FrequencyResponse => {
                stage
                    .payload
                    .insert("frequency_values_hz".to_string(), serde_json::json!([val_si]));
            }
            _ => {}
        }
        return Ok(());
    }

    let is_rf_amplitude_target = head == "rf_drive_amplitude"
        || head == "small_signal_excitation"
        || (head == "drive" && last_lower.starts_with("rf_drive_amplitude"))
        || (head == "frequency_response" && last_lower == "drive");
    if is_rf_amplitude_target {
        if stage.stage_kind == StudyPrimitiveStageKind::FrequencyResponse {
            let mut exc = stage
                .payload
                .get("frequency_excitation_field_au_per_m")
                .and_then(Value::as_array)
                .filter(|a| a.len() == 3)
                .map(|a| {
                    [
                        a[0].as_f64().unwrap_or(0.0),
                        a[1].as_f64().unwrap_or(0.0),
                        a[2].as_f64().unwrap_or(0.0),
                    ]
                })
                .unwrap_or([0.0, 0.0, 0.0]);
            let ci = vec3_component.unwrap_or(0);
            exc[ci] = val_si;
            stage.payload.insert(
                "frequency_excitation_field_au_per_m".to_string(),
                serde_json::json!(exc),
            );
        }
        return Ok(());
    }

    Err(sweep_invalid(format!(
        "Unsupported stage mutation target_path '{}' on axis '{}': no canonical SceneDocument mapping exists (fail-closed).",
        axis.target_path, axis.name
    )))
}

fn apply_material_property_si(
    props: &mut fullmag_authoring::ScriptBuilderMaterialState,
    prop_name: &str,
    val_si: f64,
) {
    match prop_name.to_ascii_lowercase().as_str() {
        "ms" | "m_s" | "saturation_magnetization" => props.ms = Some(val_si),
        "aex" | "a_ex" | "exchange_stiffness" => props.aex = Some(val_si),
        "a_perp" | "aex_perp" | "exchange_stiffness_perp" => props.a_perp = Some(val_si),
        "tc" | "curie_temperature" => props.tc = Some(val_si),
        "alpha" | "damping" | "gilbert_damping" => props.alpha = Some(val_si),
        "dind" | "d_ind" | "dmi_interfacial" | "interfacial" => props.dind = Some(val_si),
        "dbulk" | "d_bulk" | "dmi_bulk" | "bulk" => props.dbulk = Some(val_si),
        "ku1" | "k_u1" | "uniaxial" => props.ku1 = Some(val_si),
        "ku2" | "k_u2" => props.ku2 = Some(val_si),
        "kc1" | "k_c1" | "cubic" => props.kc1 = Some(val_si),
        "kc2" | "k_c2" => props.kc2 = Some(val_si),
        "kc3" | "k_c3" => props.kc3 = Some(val_si),
        _ => {}
    }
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

    let shard_sum_ms = detail.shards.iter().try_fold(0u64, |sum, shard| {
        sum.checked_add(shard.elapsed_ms.unwrap_or(0))
    })?;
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
        .filter_map(|shard| shard.resolved_execution.as_ref().and_then(extract_peak_memory_gb))
        .max()
        .unwrap_or(detail.memory_gb);

    // 25% safety headroom rounded up via exact integer arithmetic: ceil(base * 5 / 4).
    let recommended_memory_gb = observed_peak_gb
        .saturating_mul(5)
        .saturating_add(3)
        .saturating_div(4)
        .clamp(1, 2048);

    let total_cases = plan.total_cases.max(1);
    let dag_max_parallelism = if plan.dag_effective_max_parallelism > 0 {
        plan.dag_effective_max_parallelism
    } else {
        match plan.state_policy {
            SweepStatePolicyKind::Continuation => 1,
            SweepStatePolicyKind::Independent | SweepStatePolicyKind::PipelinedContinuation => {
                total_cases
            }
        }
    };
    let worker_limit = plan.requested_max_workers.min(dag_max_parallelism).clamp(1, 32);
    let (recommended_workers, estimated_full_sweep_wall_ms) = if plan.fmr_frequency_bands.is_empty() {
        estimate_case_schedule(plan, detail, measured_wall_ms, worker_limit)
    } else {
        estimate_fmr_schedule(plan, detail, worker_limit)?
    };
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

// The FMR compiler emits one Relax followed by its independent bands per visit.
// Replay the pool's first-ready dispatch order with the pilot timings. The next
// Relax depends only on the previous Relax, never on the completion of its bands.
fn estimate_fmr_schedule(
    plan: &StudySweepDagPlanPreview,
    detail: &MicroLabPoolDetail,
    worker_limit: usize,
) -> Option<(usize, u64)> {
    use std::{cmp::Reverse, collections::BinaryHeap};

    if plan.total_cases == 0
        || detail.shards.len() != plan.fmr_frequency_bands.len() + 1
        || plan.total_cases.checked_mul(detail.shards.len())? > MAX_POOL_TASKS
    {
        return None;
    }
    let times = detail.shards.iter()
        .map(|s| s.elapsed_ms.filter(|&ms| ms > 0))
        .collect::<Option<Vec<_>>>()?;
    let (&relax_ms, bands) = times.split_first()?;
    // A one-worker local pilot alone does not establish disjoint resource offers.
    let cap = if detail.project_id == 0 { 1 } else { worker_limit };
    let mut best = None;
    for workers in 1..=cap {
        let mut available = BinaryHeap::from(vec![Reverse(0u64); workers]);
        let mut relaxed = 0;
        let mut end = 0;
        for _ in 0..plan.total_cases {
            let Reverse(free) = available.pop()?;
            relaxed = free.max(relaxed).checked_add(relax_ms)?;
            available.push(Reverse(relaxed));
            for &ms in bands {
                let Reverse(free) = available.pop()?;
                let finish = free.max(relaxed).checked_add(ms)?;
                end = end.max(finish);
                available.push(Reverse(finish));
            }
        }
        // Prefer the smallest allocation at the same predicted duration.
        best = Some(best.map_or((end, workers), |old| std::cmp::min(old, (end, workers))));
    }
    best.map(|(end, workers)| (workers, end))
}

fn estimate_case_schedule(
    plan: &StudySweepDagPlanPreview,
    detail: &MicroLabPoolDetail,
    measured_wall_ms: u64,
    worker_limit: usize,
) -> (usize, u64) {
    let total_cases = plan.total_cases.max(1);
    let recommended_workers = worker_limit.min(total_cases);
    let waves = (total_cases as u64).div_ceil(recommended_workers as u64);
    let wave_wall_ms = waves.saturating_mul(measured_wall_ms);

    let estimated_full_sweep_wall_ms = match plan.state_policy {
        SweepStatePolicyKind::PipelinedContinuation => {
            let prefix_ids: HashSet<&str> = plan
                .sequential_prefix_stage_ids
                .iter()
                .map(String::as_str)
                .collect();
            let prefix_wall_ms: u64 = if !prefix_ids.is_empty() {
                detail
                    .shards
                    .iter()
                    .filter(|s| {
                        s.shard_id
                            .split("::")
                            .nth(1)
                            .is_some_and(|sid| prefix_ids.contains(sid))
                    })
                    .map(|s| s.elapsed_ms.unwrap_or(0))
                    .sum()
            } else {
                detail
                    .shards
                    .first()
                    .and_then(|s| s.elapsed_ms)
                    .unwrap_or(0)
            };
            let tail_wall_ms = measured_wall_ms.saturating_sub(prefix_wall_ms);
            // Sequential prefix cannot parallelize across cases: minimum walltime is
            // N * t_prefix + t_tail (final case's downstream consumer).
            let sequential_prefix_floor_ms = (total_cases as u64)
                .saturating_mul(prefix_wall_ms)
                .saturating_add(tail_wall_ms);
            let consumer_workers = recommended_workers.saturating_sub(1).max(1) as u64;
            let consumer_waves_ms = prefix_wall_ms.saturating_add(
                (total_cases as u64)
                    .div_ceil(consumer_workers)
                    .saturating_mul(tail_wall_ms),
            );
            wave_wall_ms
                .max(sequential_prefix_floor_ms)
                .max(consumer_waves_ms)
        }
        SweepStatePolicyKind::Independent | SweepStatePolicyKind::Continuation => wave_wall_ms,
    };

    (recommended_workers, estimated_full_sweep_wall_ms)
}

fn extract_peak_memory_gb(exec: &Value) -> Option<u32> {
    let candidates = [
        Some(exec),
        exec.get("effective_execution"),
        exec.get("command_resolved_execution"),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter_map(|obj| {
            obj.get("peak_memory_gb")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|gb| gb.ceil().max(1.0) as u32)
                .or_else(|| {
                    obj.get("peak_rss_mb")
                        .and_then(|v| v.as_f64())
                        .filter(|v| v.is_finite() && *v > 0.0)
                        .map(|mb| (mb / 1024.0).ceil().max(1.0) as u32)
                })
        })
        .max()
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

fn sweep_tree_has_stateful_continuation(sweep_node: &SweepLoopNode) -> bool {
    if matches!(
        sweep_node.state_policy,
        SweepStatePolicy::Continuation { .. } | SweepStatePolicy::PipelinedContinuation { .. }
    ) {
        return true;
    }
    fn walk_children(nodes: &[StudyPipelineNode]) -> bool {
        for node in nodes {
            match node {
                StudyPipelineNode::Sweep(child) if child.enabled => {
                    if sweep_tree_has_stateful_continuation(child) {
                        return true;
                    }
                }
                StudyPipelineNode::Group(group) if group.enabled => {
                    if walk_children(&group.children) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }
    walk_children(&sweep_node.children)
}

fn leaf_sweep_node(sweep_node: &SweepLoopNode) -> &SweepLoopNode {
    fn find_nested<'a>(nodes: &'a [StudyPipelineNode]) -> Option<&'a SweepLoopNode> {
        for node in nodes {
            match node {
                StudyPipelineNode::Sweep(child) if child.enabled => return Some(child),
                StudyPipelineNode::Group(group) if group.enabled => {
                    if let Some(found) = find_nested(&group.children) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    match find_nested(&sweep_node.children) {
        Some(child) => leaf_sweep_node(child),
        None => sweep_node,
    }
}

fn collect_sequential_prefix_stage_ids(leaf_sweep: &SweepLoopNode) -> Vec<String> {
    let SweepStatePolicy::PipelinedContinuation {
        sequential_prefix_until_stage_id,
        ..
    } = &leaf_sweep.state_policy
    else {
        return Vec::new();
    };
    fn collect_direct_stage_ids<'a>(nodes: &'a [StudyPipelineNode], out: &mut Vec<&'a str>) {
        for node in nodes {
            match node {
                StudyPipelineNode::Primitive(p)
                    if p.enabled && !p.stage_kind.is_pipeline_input_configuration() =>
                {
                    out.push(p.id.as_str());
                }
                StudyPipelineNode::Group(g) if g.enabled => {
                    collect_direct_stage_ids(&g.children, out);
                }
                _ => {}
            }
        }
    }
    let mut stage_ids = Vec::new();
    collect_direct_stage_ids(&leaf_sweep.children, &mut stage_ids);
    let mut prefix = Vec::new();
    for sid in stage_ids {
        prefix.push(sid.to_string());
        if sid == sequential_prefix_until_stage_id {
            break;
        }
    }
    prefix
}

/// Mirror the dense writer floor in accepted_artifacts. The full prepared
/// native plan still performs authoritative memory, workspace and disk checks.
fn fmr_band_limit(req: &SubmitStudySweepDagRequest) -> Result<usize, ApiError> {
    let mut limit = req.fmr_max_band_size.unwrap_or(MAX_SWEEP_FREQUENCY_BAND_SIZE);
    if limit == 0 || limit > MAX_SWEEP_FREQUENCY_BAND_SIZE {
        return Err(sweep_invalid("fmr_max_band_size must be in 1..=252."));
    }
    if let Some(nodes) = req.fmr_mesh_nodes {
        if nodes == 0 || req.memory_gb == 0 {
            return Err(sweep_invalid("FMR memory sizing needs positive mesh nodes and memory."));
        }
        let bytes = u64::from(req.memory_gb) << 30;
        let per_sample = (nodes as u64).checked_mul(204)
            .and_then(|n| n.checked_add(16_384))
            .and_then(|n| n.checked_mul(8))
            .ok_or_else(|| sweep_invalid("FMR mesh size overflows the memory bound."))?;
        let capacity = (bytes / 2).saturating_sub(1 << 20) / per_sample;
        if capacity == 0 {
            return Err(sweep_invalid("One driven-response point exceeds this worker's memory budget."));
        }
        limit = limit.min(capacity as usize);
    }
    Ok(limit)
}

fn build_plan_and_dag<'a>(
    scene: &'a SceneDocument,
    req: &SubmitStudySweepDagRequest,
) -> Result<
    (
        StudySweepDagPlanPreview,
        &'a SweepLoopNode,
        ExpandedSweepDag,
        HashSet<String>,
    ),
    ApiError,
> {
    validate_sweep_worker_layout(scene.study.compute_resources.as_ref())?;
    // 1. Fail-closed GPU partition rule (zero silent CPU fallback).
    if req.requested_device == RequestedDevice::Gpu && req.partition != Partition::Proxima {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_gpu_partition_required",
            "Requested GPU execution requires the 'proxima' GPU partition; Fullmag never falls back silently to CPU.",
        ));
    }
    if req.pilot_only && req.retry_case_ids.is_some() {
        return Err(sweep_invalid(
            "Cannot combine pilot_only=true with retry_case_ids.",
        ));
    }
    if !(1..=32).contains(&req.max_workers) {
        return Err(sweep_invalid("max_workers must be between 1 and 32."));
    }
    if req.local {
        if req.project_id != 0 {
            return Err(sweep_invalid("Local sweeps require project_id=0."));
        }
    } else {
        if req.project_id == 0 {
            return Err(sweep_invalid("project_id must be positive."));
        }
        validate_sweep_pcss_resources(req.num_cpus, req.memory_gb)?;
        if !is_valid_slurm_time_limit(&req.time_limit) {
            return Err(sweep_invalid(
                "time_limit must match HH:MM:SS or D-HH:MM:SS.",
            ));
        }
    }

    // 2. Locate the active SweepLoopNode in the scene's StudyPipelineDocument.
    let sweep_node = find_active_sweep_node(scene, req.sweep_node_id.as_deref())?;

    // 3. Expand the deterministic execution DAG (also classifies invalidation scope).
    let dag = expand_sweep_execution_dag_for_pool(
        sweep_node, Some(fmr_band_limit(req)?), MAX_POOL_TASKS, req.pilot_only,
    ).map_err(|err| sweep_invalid(err.to_string()))?;
    let invalidation_scope = dag.invalidation_scope;
    let state_policy = SweepStatePolicyKind::from(&dag.state_policy);

    // 4. Hard physical causality rule: recursively reject parallel_override=true whenever any
    //    active loop in the tree carries a stateful Continuation or PipelinedContinuation chain.
    if req.parallel_override == Some(true) && sweep_tree_has_stateful_continuation(sweep_node) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "sweep_continuation_parallel_override_forbidden",
            "Cannot force parallel dispatch on a sweep containing a stateful Continuation or PipelinedContinuation chain; inter-case hysteresis causality requires preserving sequential dependencies.",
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

    let selected_case_ids: HashSet<String> = if req.pilot_only {
        dag.cases
            .first()
            .map(|c| HashSet::from([c.case_id.clone()]))
            .unwrap_or_default()
    } else if let Some(ref retry_ids) = req.retry_case_ids {
        if retry_ids.is_empty() {
            return Err(sweep_invalid(
                "retry_case_ids must not be empty when specified.",
            ));
        }
        let known_case_ids: HashSet<&str> =
            dag.cases.iter().map(|c| c.case_id.as_str()).collect();
        let mut unique_selected = HashSet::with_capacity(retry_ids.len());
        for cid in retry_ids {
            if !known_case_ids.contains(cid.as_str()) {
                return Err(sweep_invalid(format!(
                    "Unknown case_id '{cid}' in retry_case_ids."
                )));
            }
            unique_selected.insert(cid.clone());
        }
        unique_selected
    } else {
        dag.cases.iter().map(|c| c.case_id.clone()).collect()
    };

    let selected_nodes: Vec<&SweepDagStageNode> = dag
        .dag_nodes
        .iter()
        .filter(|node| selected_case_ids.contains(&node.case_id))
        .collect();
    let total_dag_shards = selected_nodes.len();
    if total_dag_shards == 0 || total_dag_shards > MAX_POOL_TASKS {
        return Err(sweep_invalid(format!(
            "Expanded study sweep DAG produces {total_dag_shards} shards, outside the supported pool limit of 1..={MAX_POOL_TASKS}."
        )));
    }

    let included_shard_ids: HashSet<&str> = selected_nodes
        .iter()
        .map(|node| node.node_id.as_str())
        .collect();
    for node in &selected_nodes {
        validate_shard_id(&node.node_id)?;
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
    }

    let fmr_frequency_bands = fmr_plan(scene, sweep_node, &dag)?;
    let selected_cases_count = selected_case_ids.len();
    if !fmr_frequency_bands.is_empty() && req.retry_case_ids.is_some()
        && selected_cases_count != total_cases
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_fmr_retry_requires_checkpoint",
            "A partial FMR sweep requires a verified checkpoint. Use POST /v2/platform/microlab/study-sweeps/runs/{pool_id}/retry.",
        ));
    }
    let dag_effective_max_parallelism = dag.effective_max_parallelism.max(1);
    let (effective_max_workers, clamping_reason) = if req.pilot_only {
        (1, Some("pilot_only_single_case".to_string()))
    } else if dag.effective_max_parallelism == 1
        && dag.clamping_reason.as_deref() == Some(PURE_CONTINUATION_CLAMPING_REASON)
    {
        (1, Some(PURE_CONTINUATION_CLAMPING_REASON.to_string()))
    } else {
        let legal_cap = dag_effective_max_parallelism
            .min(selected_cases_count.saturating_mul(fmr_frequency_bands.len().max(1)))
            .max(1);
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

    let leaf_sweep = leaf_sweep_node(sweep_node);
    let sequential_prefix_stage_ids = collect_sequential_prefix_stage_ids(leaf_sweep);

    let preview = StudySweepDagPlanPreview {
        sweep_node_id: sweep_node.id.clone(),
        total_cases,
        effective_max_workers,
        requested_max_workers: req.max_workers,
        dag_effective_max_parallelism,
        shared_mesh_pinned,
        invalidation_scope,
        state_policy,
        clamping_reason,
        stages_per_case,
        total_dag_shards,
        pilot_only: req.pilot_only,
        requested_device: req.requested_device,
        partition: req.partition,
        sequential_prefix_stage_ids,
        fmr_frequency_bands,
    };

    Ok((preview, sweep_node, dag, selected_case_ids))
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

fn is_state_producing_stage(kind: StudyPrimitiveStageKind) -> bool {
    matches!(
        kind,
        StudyPrimitiveStageKind::Relax | StudyPrimitiveStageKind::Run
    )
}

fn derive_carry_specs(
    leaf_policy: &SweepStatePolicy,
    dag_nodes: &[SweepDagStageNode],
    node: &SweepDagStageNode,
    depends_on_shards: &[String],
    node_by_id: &HashMap<&str, &SweepDagStageNode>,
    included_shard_ids: &HashSet<&str>,
) -> Vec<ShardArtifactCarrySpec> {
    let mut carried = Vec::new();
    let mut used_targets = HashSet::new();

    let inter_case_preds: Vec<&SweepDagStageNode> = depends_on_shards
        .iter()
        .filter_map(|pred_id| node_by_id.get(pred_id.as_str()).copied())
        .filter(|pred| pred.case_index != node.case_index)
        .collect();

    // 1. Inter-case continuation state handoff (`m_seed.json`), strictly from a
    //    state-producing stage (`Relax | Run`) into a state-producing receiver.
    if is_state_producing_stage(node.stage_kind) && !inter_case_preds.is_empty() {
        let explicit_carry_ports = match leaf_policy {
            SweepStatePolicy::Continuation { carry_ports, .. }
            | SweepStatePolicy::PipelinedContinuation { carry_ports, .. } => carry_ports.as_slice(),
            SweepStatePolicy::Independent { .. } => &[],
        };

        if !explicit_carry_ports.is_empty() {
            for rule in explicit_carry_ports {
                if rule.to_stage_id != node.stage_id {
                    continue;
                }
                let matched_pred = inter_case_preds
                    .iter()
                    .copied()
                    .find(|pred| {
                        pred.stage_id == rule.from_stage_id
                            && is_state_producing_stage(pred.stage_kind)
                    })
                    .or_else(|| {
                        let prev_case_idx = inter_case_preds.iter().map(|p| p.case_index).max()?;
                        dag_nodes.iter().find(|cand| {
                            cand.case_index == prev_case_idx
                                && cand.stage_id == rule.from_stage_id
                                && included_shard_ids.contains(cand.node_id.as_str())
                                && is_state_producing_stage(cand.stage_kind)
                        })
                    });
                if let Some(src) = matched_pred {
                    if used_targets.insert("m_seed.json") {
                        carried.push(ShardArtifactCarrySpec {
                            source_shard_id: src.node_id.clone(),
                            source_relative_path: "m_final.json".to_string(),
                            target_remote_name: "m_seed.json".to_string(),
                            required: true,
                        });
                    }
                    break;
                }
            }
        } else {
            let has_earlier_intra_state = dag_nodes
                .iter()
                .take_while(|cand| cand.node_id != node.node_id)
                .any(|cand| {
                    cand.case_index == node.case_index
                        && included_shard_ids.contains(cand.node_id.as_str())
                        && is_state_producing_stage(cand.stage_kind)
                });
            if !has_earlier_intra_state {
                if let Some(prev_case_idx) = inter_case_preds.iter().map(|p| p.case_index).max() {
                    if let Some(src) = dag_nodes
                        .iter()
                        .filter(|cand| {
                            cand.case_index == prev_case_idx
                                && included_shard_ids.contains(cand.node_id.as_str())
                                && is_state_producing_stage(cand.stage_kind)
                        })
                        .last()
                    {
                        if used_targets.insert("m_seed.json") {
                            carried.push(ShardArtifactCarrySpec {
                                source_shard_id: src.node_id.clone(),
                                source_relative_path: "m_final.json".to_string(),
                                target_remote_name: "m_seed.json".to_string(),
                                required: true,
                            });
                        }
                    }
                }
            }
        }
    }

    // 2. Intra-case equilibrium / seed handoff strictly from the nearest preceding
    //    state-producing stage (`Relax | Run`) in the same case (never from `Eigenmodes`,
    //    `FrequencyResponse`, or non-state stages).
    let nearest_intra_state_producer = dag_nodes
        .iter()
        .take_while(|cand| cand.node_id != node.node_id)
        .filter(|cand| {
            cand.case_index == node.case_index
                && included_shard_ids.contains(cand.node_id.as_str())
                && is_state_producing_stage(cand.stage_kind)
        })
        .last();

    if let Some(producer) = nearest_intra_state_producer {
        if is_equilibrium_consumer_stage(node.stage_kind) {
            if used_targets.insert("m_equilibrium.json") {
                carried.push(ShardArtifactCarrySpec {
                    source_shard_id: producer.node_id.clone(),
                    source_relative_path: "m_final.json".to_string(),
                    target_remote_name: "m_equilibrium.json".to_string(),
                    required: true,
                });
            }
        } else if is_state_producing_stage(node.stage_kind) && used_targets.insert("m_seed.json") {
            carried.push(ShardArtifactCarrySpec {
                source_shard_id: producer.node_id.clone(),
                source_relative_path: "m_final.json".to_string(),
                target_remote_name: "m_seed.json".to_string(),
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

fn apply_shard_requested_device(
    shard_scene: &mut SceneDocument,
    requested_device: RequestedDevice,
) -> Result<(), ApiError> {
    shard_scene.study.requested_device = requested_device.as_str().to_string();
    if shard_scene.study.execution_profile.is_none() {
        return Ok(());
    }

    // When `requested_device == Auto`, preserve the authored profile/layers device intent
    // without injecting a conflicting Submit-layer override, and still validate replay.
    if requested_device != RequestedDevice::Auto {
        let ir_device = match requested_device {
            RequestedDevice::Auto => unreachable!(),
            RequestedDevice::Cpu => fullmag_ir::ExecutionDevice::Cpu,
            RequestedDevice::Gpu => fullmag_ir::ExecutionDevice::Gpu,
        };

        let apply_patch = |request: &mut fullmag_ir::ExecutionRequestPatchIR| {
            request.device = fullmag_ir::FieldPatch::Value(ir_device);
            if requested_device == RequestedDevice::Cpu {
                match &mut request.resources {
                    fullmag_ir::FieldPatch::Value(res) => {
                        res.gpu = fullmag_ir::FieldPatch::Value(None);
                    }
                    fullmag_ir::FieldPatch::Absent => {
                        request.resources = fullmag_ir::FieldPatch::Value(
                            fullmag_ir::ComputeResourcePatchIR {
                                gpu: fullmag_ir::FieldPatch::Value(None),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        };

        if let Some(existing_submit_or_cli) =
            shard_scene.study.execution_layers.iter_mut().find(|l| {
                matches!(
                    l.origin.kind,
                    fullmag_ir::ExecutionOriginKindIR::Submit
                        | fullmag_ir::ExecutionOriginKindIR::Cli
                )
            })
        {
            apply_patch(&mut existing_submit_or_cli.request);
        } else {
            let mut request = fullmag_ir::ExecutionRequestPatchIR::default();
            apply_patch(&mut request);
            shard_scene
                .study
                .execution_layers
                .push(fullmag_ir::ExecutionRequestLayerIR {
                    origin: fullmag_ir::ExecutionFieldOriginIR {
                        kind: fullmag_ir::ExecutionOriginKindIR::Submit,
                        location: "microlab.study_sweep.submit".to_string(),
                    },
                    request,
                });
        }
    }

    fullmag_ir::materialize_execution_request(
        shard_scene.study.execution_profile.clone(),
        shard_scene.study.execution_layers.clone(),
    )
    .map_err(|err| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_execution_intent_conflict",
            format!(
                "MicroLab submit requested_device='{}' conflicts with scene execution_profile/layers: {err}",
                requested_device.as_str()
            ),
        )
    })?;
    Ok(())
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
    } else if raw.eq_ignore_ascii_case("auto") {
        "auto"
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
    lines.push(
        "from fullmag.runtime.script_builder.render import render_scene_document_as_script"
            .to_string(),
    );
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
    lines.push(
        "SHARD_DIR = Path(__file__).resolve().parent if \"__file__\" in globals() else Path.cwd()"
            .to_string(),
    );
    lines.push("PARAMS_PATH = SHARD_DIR / \"fullmag_shard_parameters.json\"".to_string());
    lines.push(
        "PARAMS = json.loads(PARAMS_PATH.read_text(encoding=\"utf-8\")) if PARAMS_PATH.exists() else {}"
            .to_string(),
    );
    lines.push("SCENE_PATH = SHARD_DIR / \"fullmag_shard_scene.json\"".to_string());
    lines.push(
        "SHARD_SCENE = json.loads(SCENE_PATH.read_text(encoding=\"utf-8\"))".to_string(),
    );
    lines.push(String::new());
    lines.push(
        "# Render the isolated per-shard SceneDocument into canonical Fullmag DSL and execute it"
            .to_string(),
    );
    lines.push(
        "# in this module namespace so load_problem_from_script / model/script/apply captures it."
            .to_string(),
    );
    lines.push(format!(
        "# Execution contract: backend=\"{backend_hint}\", device=\"{}\"",
        requested_device.as_str()
    ));
    lines.push("_RENDERED_SHARD_SOURCE = render_scene_document_as_script(".to_string());
    lines.push("    SHARD_SCENE,".to_string());
    lines.push("    include_authored_stages=True,".to_string());
    lines.push("    _source_root=SHARD_DIR,".to_string());
    lines.push(")".to_string());
    lines.push("exec(".to_string());
    lines.push("    compile(_RENDERED_SHARD_SOURCE, str(SHARD_DIR / \"shard_scene.py\"), \"exec\"),".to_string());
    lines.push("    globals(),".to_string());
    lines.push(")".to_string());
    lines.join("\n") + "\n"
}

struct SweepRunReservation<'a>(&'a AtomicUsize);

impl Drop for SweepRunReservation<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

struct StudySweepRunRecord {
    owner_id: i64,
    recovered: Option<MicroLabPoolDetail>,
    original_request: SubmitStudySweepDagRequest,
    fmr_map: Option<Arc<fmr_map::FmrMap>>,
    plan: StudySweepDagPlanPreview,
    dag_effective_max_parallelism: usize,
    compiled_pool_request: CreatePoolRequest,
    output_directory: PathBuf,
    created_at_ms: u64,
    last_shard_events: Arc<Mutex<Vec<(String, ShardStatus)>>>,
}

fn fmr_attempt_output_dir(base: &Path) -> PathBuf {
    base.join(format!("fmr-attempt-{}", Uuid::new_v4()))
}

pub struct StudyDagOrchestrator {
    pool_manager: Arc<PoolManager>,
    runs: Mutex<HashMap<String, StudySweepRunRecord>>,
    pending_runs: AtomicUsize,
    persistent: bool,
}

impl StudyDagOrchestrator {
    pub(super) fn persistent(pool_manager: Arc<PoolManager>) -> Self {
        let mut orchestrator = Self::new(pool_manager);
        orchestrator.persistent = true;
        orchestrator
    }

    fn reserve_run(&self) -> Result<SweepRunReservation<'_>, ApiError> {
        let mut runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
        let pending = self.pending_runs.load(Ordering::Relaxed);
        if runs.len().saturating_add(pending) >= MAX_SWEEP_RUN_RECORDS {
            prune_old_sweep_records(&mut runs, &self.pool_manager);
        }
        if runs.len().saturating_add(pending) >= MAX_SWEEP_RUN_RECORDS {
            return Err(ApiError::with_status_and_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "microlab_study_sweep_capacity_reached",
                "Too many MicroLab study sweep runs are currently retained.",
            ));
        }
        self.pending_runs.fetch_add(1, Ordering::Relaxed);
        Ok(SweepRunReservation(&self.pending_runs))
    }

    fn journal_path(&self) -> Result<Option<PathBuf>, ApiError> {
        if !self.persistent { return Ok(None); }
        let mut path = fullmag_workspace::default_database_path().map_err(|_| sweep_registry_unavailable())?;
        path.set_file_name("fmr-sweeps-v1.sqlite3");
        Ok(Some(path))
    }

    fn restore_if_needed(&self, pool_id: &str, owner: i64) -> Result<(), ApiError> {
        if self.runs.lock().map_err(|_| sweep_registry_unavailable())?.contains_key(pool_id) {
            return Ok(());
        }
        let Some(path) = self.journal_path()? else { return Ok(()) };
        let (request, plan, compiled_pool_request, detail, snapshot) =
            fmr_journal::load(&path, owner, pool_id)?;
        if detail.pool_id != pool_id || !detail.status.is_terminal() || request.local != (owner == -1) {
            return Err(sweep_registry_unavailable());
        }
        let output_directory = PathBuf::from(&detail.output_directory);
        let map = fmr_map::FmrMap::recover(&output_directory, &snapshot)?;
        let record = StudySweepRunRecord {
            owner_id: owner,
            original_request: request,
            fmr_map: Some(map),
            compiled_pool_request, output_directory,
            dag_effective_max_parallelism: plan.dag_effective_max_parallelism.max(1),
            plan, created_at_ms: detail.created_at_ms,
            recovered: Some(detail),
            last_shard_events: Arc::new(Mutex::default()),
        };
        let _reservation = self.reserve_run()?;
        let mut runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
        runs.entry(pool_id.into()).or_insert(record);
        Ok(())
    }

    fn pool_detail(&self, pool_id: &str, owner_id: i64) -> Result<MicroLabPoolDetail, ApiError> {
        let recovered = self.runs.lock().map_err(|_| sweep_registry_unavailable())?
            .get(pool_id).filter(|r| r.owner_id == owner_id).and_then(|r| r.recovered.clone());
        if let Some(detail) = recovered { return Ok(recovered_pool_view(detail)); }
        self.pool_manager.get_pool_direct(pool_id, owner_id)
    }

    fn run_is_local(&self, pool_id: &str) -> bool {
        self.runs.lock().ok()
            .and_then(|runs| runs.get(pool_id).map(|record| record.original_request.local))
            .unwrap_or_else(|| self.journal_path().ok().flatten().is_some_and(|path| fmr_journal::is_local(&path, pool_id)))
    }

    fn run_requested_device(&self, pool_id: &str) -> Option<RequestedDevice> {
        self.runs.lock().ok()
            .and_then(|runs| runs.get(pool_id).map(|record| record.original_request.requested_device))
    }

    pub fn new(pool_manager: Arc<PoolManager>) -> Self {
        Self {
            pool_manager,
            runs: Mutex::default(),
            pending_runs: AtomicUsize::new(0),
            persistent: false,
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
        let (plan, pool_req, _) = compile_study_sweep_with_scenes(scene, &req)?;
        self.submit_compiled_sweep_direct(
            scene,
            req,
            plan,
            pool_req,
            owner_id,
            username,
            access_token,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn submit_compiled_sweep_direct(
        &self,
        _scene: &SceneDocument,
        req: SubmitStudySweepDagRequest,
        plan: StudySweepDagPlanPreview,
        mut pool_req: CreatePoolRequest,
        owner_id: i64,
        username: String,
        access_token: String,
        local_driver: Option<Arc<dyn PoolControlDriver>>,
    ) -> Result<StudySweepDagRunResponse, ApiError> {
        let fmr_map = fmr_map::FmrMap::from_tasks(&plan, &pool_req.tasks)?;
        // Explicit output roots may be shared by independent submissions.
        // Keep each FMR attempt's shard outputs immutable and isolated.
        if fmr_map.is_some() {
            if let Some(base) = pool_req.output_directory.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                pool_req.output_directory = Some(fmr_attempt_output_dir(Path::new(base)).to_string_lossy().into_owned());
            }
        }
        let shard_events: Arc<Mutex<Vec<(String, ShardStatus)>>> = Arc::new(Mutex::default());
        let events_for_hook = Arc::clone(&shard_events);
        let hook: ShardCompletionHook = Arc::new(move |_pool_id: &str, shard: &PoolShardStatus| {
            if let Ok(mut log) = events_for_hook.lock() {
                log.push((shard.shard_id.clone(), shard.status));
            }
        });

        let _reservation = self.reserve_run()?;
        if let Some(map) = &fmr_map {
            map.set_registration(self.journal_path()?.as_deref(), &req, &plan, &pool_req)?;
        }
        let pool = if req.local {
            let driver = local_driver.ok_or_else(|| sweep_invalid("Local sweep host is unavailable."))?;
            self.pool_manager.create_pool_with_driver(
                owner_id, username, access_token, pool_req.clone(), Some(hook), driver, fmr_map.clone(),
            ).await?
        } else {
            self.pool_manager.create_sweep_pool_direct(
                owner_id, username, access_token, pool_req.clone(), Some(hook), fmr_map.clone(),
            ).await?
        };
        let pool_id = pool.pool_id.clone();
        let output_directory = PathBuf::from(&pool.output_directory);
        let pilot_sizing = estimate_pilot_sizing(&plan, &pool);

        let fmr_map_directory = fmr_map.as_ref().map(|map| map.directory.clone());
        let record = StudySweepRunRecord {
            owner_id,
            recovered: None,
            original_request: req,
            fmr_map,
            dag_effective_max_parallelism: plan.dag_effective_max_parallelism.max(1),
            plan: plan.clone(),
            compiled_pool_request: pool_req,
            output_directory,
            created_at_ms: unix_time_ms(),
            last_shard_events: shard_events,
        };
        {
            let mut runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            runs.insert(pool_id.clone(), record);
        }

        Ok(StudySweepDagRunResponse {
            fmr_map_directory,
            pool_id,
            plan,
            pool,
            pilot_sizing,
        })
    }

    fn run_map(&self, pool_id: &str, owner_id: i64) -> Result<Option<Arc<fmr_map::FmrMap>>, ApiError> {
        self.restore_if_needed(pool_id, owner_id)?;
        self.runs.lock().map_err(|_| sweep_registry_unavailable())?.get(pool_id)
            .filter(|record| record.owner_id == owner_id)
            .map(|record| record.fmr_map.clone()).ok_or_else(sweep_run_not_found)
    }

    /// Reads the latest thin status snapshot for a study sweep run, attaching
    /// `PilotSizingEstimate` automatically once a `pilot_only` run completes.
    pub fn get_run_direct(
        &self,
        pool_id: &str,
        owner_id: i64,
    ) -> Result<StudySweepDagRunResponse, ApiError> {
        self.restore_if_needed(pool_id, owner_id)?;
        let (plan, fmr_map_directory) = {
            let runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            let record = runs
                .get(pool_id)
                .filter(|r| r.owner_id == owner_id)
                .ok_or_else(sweep_run_not_found)?;
            (record.plan.clone(), record.fmr_map.as_ref().map(|map| map.directory.clone()))
        };
        let pool = self.pool_detail(pool_id, owner_id)?;
        let pilot_sizing = estimate_pilot_sizing(&plan, &pool);
        Ok(StudySweepDagRunResponse {
            fmr_map_directory,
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
        self.retry_run_with_state(pool_id, owner_id, username, access_token, retry_req, None, None).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn retry_run_with_state(
        &self,
        pool_id: &str,
        owner_id: i64,
        username: String,
        access_token: String,
        retry_req: RetryStudySweepCasesRequest,
        local_driver: Option<Arc<dyn PoolControlDriver>>,
        local_capacity: Option<(usize, String)>,
    ) -> Result<StudySweepDagRunResponse, ApiError> {
        self.restore_if_needed(pool_id, owner_id)?;
        let (orig_req, orig_plan, orig_dag_max_parallelism, orig_pool_req, orig_output_dir) = {
            let runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            let record = runs
                .get(pool_id)
                .filter(|r| r.owner_id == owner_id)
                .ok_or_else(sweep_run_not_found)?;
            (
                record.original_request.clone(),
                record.plan.clone(),
                record.dag_effective_max_parallelism.max(1),
                record.compiled_pool_request.clone(),
                record.output_directory.clone(),
            )
        };

        let prev_detail = self.pool_detail(pool_id, owner_id)?;
        let fmr_map = self.run_map(pool_id, owner_id)?;
        if let Some(map) = &fmr_map {
            // Cancelled may be visible before the slot tasks have joined and
            // before the durable checkpoint is written.
            if !map.is_finalized() || !fmr_retry_releases_confirmed(&prev_detail) {
                return Err(ApiError::conflict_with_code(
                    "microlab_fmr_reconciliation_required",
                    "Wait for FMR worker cleanup. If release remains unconfirmed, reconcile the original pool before retrying.",
                ));
            }
            map.sync_confirmed_releases(&prev_detail)?;
        }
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
                .map(task_case_id)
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
                if explicit_set.contains(task_case_id(task)) {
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

        if !orig_plan.fmr_frequency_bands.is_empty() {
            // An explicit rerun of an equilibrium changes the seed for every
            // subsequent visit. A failed RF band alone never expands this set.
            let first_relax = orig_pool_req.tasks.iter()
                .filter(|t| selected_shards.contains(&t.shard_id))
                .filter_map(|t| t.parameters.as_ref())
                .filter(|p| p["fmr_stage"] == "relax")
                .filter_map(|p| p["case_index"].as_u64()).min();
            if let Some(first) = first_relax {
                selected_shards.extend(orig_pool_req.tasks.iter().filter(|t|
                    t.parameters.as_ref().and_then(|p| p["case_index"].as_u64())
                        .is_some_and(|row| row >= first)).map(|t| t.shard_id.clone()));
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

        // A retry is a new allocation. Upgrade inherited legacy resources while rejecting an
        // explicit override below the current PCSS floor.
        let (num_cpus, memory_gb) = if orig_req.local {
            (orig_pool_req.num_cpus, retry_req.memory_gb.unwrap_or(orig_pool_req.memory_gb))
        } else {
            resolve_retry_pcss_resources(
                orig_pool_req.num_cpus, orig_pool_req.memory_gb, retry_req.memory_gb,
            )?
        };
        let time_limit = retry_req
            .time_limit
            .clone()
            .unwrap_or_else(|| orig_pool_req.time_limit.clone());
        if !orig_req.local && !is_valid_slurm_time_limit(&time_limit) {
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
            retry_cases_seen.insert(task_case_id(orig_task).to_string());
            validate_retry_worker_layout(orig_task)?;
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
                    let verified_sha = matched.sha256.clone().ok_or_else(|| {
                        sweep_invalid(format!(
                            "Cannot retry '{}': completed upstream artifact '{}' from shard '{}' lacks a verified SHA-256 digest.",
                            task.shard_id, matched.path, carry.source_shard_id
                        ))
                    })?;
                    let disk_path =
                        shard_output_dir(&orig_output_dir, &carry.source_shard_id).join(&matched.path);
                    task.input_files.push(PoolInputFile {
                        remote_name: carry.target_remote_name,
                        local_path: Some(disk_path.to_string_lossy().into_owned()),
                        content_utf8: None,
                        content_base64: None,
                        expected_sha256: Some(verified_sha),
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

        // Preserve the DAG's legal parallelism cap (covers pure Continuation = 1,
        // nested Independent-over-Continuation = N_outer, and compute_routing.max_workers).
        let legal_cap = orig_dag_max_parallelism
            .min(retry_cases_seen.len().saturating_mul(orig_plan.fmr_frequency_bands.len().max(1)).max(1))
            .min(retry_tasks.len().max(1))
            .max(1);
        let structural_workers = requested_workers.min(legal_cap).max(1);
        let effective_max_workers = local_capacity.as_ref()
            .map_or(structural_workers, |(cap, _)| structural_workers.min((*cap).max(1)));

        // FMR outputs are immutable inputs to later visits and retries. Give
        // each retry its own directory, including concurrent retries of the
        // same pool. Carried input paths above still point to the verified
        // source attempt and retain its expected SHA-256.
        let retry_output_dir = if orig_plan.fmr_frequency_bands.is_empty() {
            orig_output_dir.clone()
        } else {
            fmr_attempt_output_dir(&orig_output_dir)
        };
        let retry_pool_req = CreatePoolRequest {
            name: format!("{}-retry", orig_pool_req.name)
                .chars()
                .take(128)
                .collect(),
            project_id: orig_pool_req.project_id,
            partition: orig_pool_req.partition,
            max_workers: effective_max_workers,
            num_cpus,
            memory_gb,
            time_limit: time_limit.clone(),
            requested_device: orig_pool_req.requested_device,
            failure_policy: orig_pool_req.failure_policy,
            output_directory: Some(retry_output_dir.to_string_lossy().into_owned()),
            shared_files: orig_pool_req.shared_files.clone(),
            tasks: retry_tasks,
        };

        let retry_clamping_reason = if effective_max_workers < structural_workers {
            local_capacity.as_ref().map(|(_, reason)| reason.clone())
        } else if orig_dag_max_parallelism == 1
            && orig_plan.clamping_reason.as_deref() == Some(PURE_CONTINUATION_CLAMPING_REASON)
        {
            Some(PURE_CONTINUATION_CLAMPING_REASON.to_string())
        } else if effective_max_workers < requested_workers {
            orig_plan
                .clamping_reason
                .clone()
                .or_else(|| Some(format!("dag_effective_max_parallelism:{legal_cap}")))
        } else {
            orig_plan.clamping_reason.clone()
        };

        let retry_plan = StudySweepDagPlanPreview {
            sweep_node_id: orig_plan.sweep_node_id.clone(),
            total_cases: orig_plan.total_cases,
            effective_max_workers,
            requested_max_workers: requested_workers,
            dag_effective_max_parallelism: orig_dag_max_parallelism,
            shared_mesh_pinned: orig_plan.shared_mesh_pinned,
            invalidation_scope: orig_plan.invalidation_scope,
            state_policy: orig_plan.state_policy,
            clamping_reason: retry_clamping_reason,
            stages_per_case: orig_plan.stages_per_case,
            total_dag_shards: retry_pool_req.tasks.len(),
            pilot_only: orig_plan.pilot_only,
            requested_device: orig_plan.requested_device,
            partition: orig_plan.partition,
            sequential_prefix_stage_ids: orig_plan.sequential_prefix_stage_ids.clone(),
            fmr_frequency_bands: orig_plan.fmr_frequency_bands.clone(),
        };

        let mut updated_req = orig_req.clone();
        updated_req.request_id = Uuid::new_v4();
        updated_req.num_cpus = num_cpus;
        updated_req.memory_gb = memory_gb;
        updated_req.time_limit = time_limit;
        updated_req.max_workers = requested_workers;
        updated_req.retry_case_ids = Some(retry_cases_seen.into_iter().collect());
        let fmr_map = fmr_map
            .map(|map| map.for_retry(&selected_shards, &updated_req)).transpose()?;
        let shard_events: Arc<Mutex<Vec<(String, ShardStatus)>>> = Arc::new(Mutex::default());
        let events_for_hook = Arc::clone(&shard_events);
        let hook: ShardCompletionHook = Arc::new(move |_pid: &str, shard: &PoolShardStatus| {
            if let Ok(mut log) = events_for_hook.lock() {
                log.push((shard.shard_id.clone(), shard.status));
            }
        });

        let _reservation = self.reserve_run()?;
        if let Some(map) = &fmr_map {
            map.set_registration(self.journal_path()?.as_deref(), &updated_req, &retry_plan, &retry_pool_req)?;
        }
        let new_pool = if orig_req.local {
            let driver = local_driver.ok_or_else(|| sweep_invalid("Local sweep host is unavailable."))?;
            self.pool_manager.create_pool_with_driver(
                owner_id, username, access_token, retry_pool_req.clone(), Some(hook), driver, fmr_map.clone(),
            ).await?
        } else {
            self.pool_manager.create_sweep_pool_direct(
                owner_id, username, access_token, retry_pool_req.clone(), Some(hook), fmr_map.clone(),
            ).await?
        };
        let new_pool_id = new_pool.pool_id.clone();
        let pilot_sizing = estimate_pilot_sizing(&retry_plan, &new_pool);


        let fmr_map_directory = fmr_map.as_ref().map(|map| map.directory.clone());
        let new_record = StudySweepRunRecord {
            owner_id,
            recovered: None,
            original_request: updated_req,
            fmr_map,
            plan: retry_plan.clone(),
            dag_effective_max_parallelism: orig_dag_max_parallelism,
            compiled_pool_request: retry_pool_req,
            output_directory: retry_output_dir,
            created_at_ms: unix_time_ms(),
            last_shard_events: shard_events,
        };
        {
            let mut runs = self.runs.lock().map_err(|_| sweep_registry_unavailable())?;
            runs.insert(new_pool_id.clone(), new_record);
        }

        Ok(StudySweepDagRunResponse {
            fmr_map_directory,
            pool_id: new_pool_id,
            plan: retry_plan,
            pool: new_pool,
            pilot_sizing,
        })
    }

    pub fn recorded_shard_events(
        &self,
        pool_id: &str,
        owner_id: i64,
    ) -> Option<Vec<(String, ShardStatus)>> {
        let runs = self.runs.lock().ok()?;
        let record = runs.get(pool_id).filter(|r| r.owner_id == owner_id)?;
        record.last_shard_events.lock().ok().map(|v| v.clone())
    }
}

const RELEASE_RECONCILIATION_REQUIRED: &str = "release_reconciliation_required";

// A restored terminal snapshot has no live PoolManager entry. Only project
// this distinction onto the response copy. The journal keeps the exact receipt.
fn recovered_pool_view(mut detail: MicroLabPoolDetail) -> MicroLabPoolDetail {
    for worker in &mut detail.workers {
        if matches!(worker.status.as_str(), "release_unconfirmed" | "cancelling") {
            worker.status = RELEASE_RECONCILIATION_REQUIRED.into();
        }
    }
    detail
}

fn ensure_pool_can_cancel(detail: &MicroLabPoolDetail) -> Result<(), ApiError> {
    if detail.workers.iter().any(|w| w.status == RELEASE_RECONCILIATION_REQUIRED) {
        return Err(ApiError::conflict_with_code(
            "microlab_fmr_reconciliation_required",
            "The saved pool has no live workers under this API. Check the original task IDs before retrying.",
        ));
    }
    Ok(())
}

fn fmr_retry_releases_confirmed(detail: &MicroLabPoolDetail) -> bool {
    super::pools::pool_releases_confirmed(detail)
}

fn task_case_id(task: &PoolTaskSpec) -> &str {
    // Band IDs can be hashed to satisfy the pool's identifier limit.
    task.parameters.as_ref().and_then(|p| p.get("case_id")).and_then(Value::as_str)
        .unwrap_or_else(|| task.shard_id.split("::").next().unwrap_or(&task.shard_id))
}

fn prune_old_sweep_records(
    runs: &mut HashMap<String, StudySweepRunRecord>,
    pool_manager: &PoolManager,
) {
    let mut candidates: Vec<(u64, String)> = runs
        .iter()
        .filter_map(|(id, record)| {
            let prunable = if let Some(detail) = &record.recovered {
                fmr_retry_releases_confirmed(detail)
                    && record.fmr_map.as_ref().is_some_and(|map| map.is_finalized())
            } else {
                pool_manager.can_prune_sweep_pool(id, record.owner_id)
            };
            prunable.then_some((record.created_at_ms, id.clone()))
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
pub fn router<S: StudySweepHost>(orchestrator: Arc<StudyDagOrchestrator>) -> axum::Router<S> {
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
            "/v2/platform/microlab/study-sweeps/runs/:pool_id/fmr-map",
            wrap(get(get_study_sweep_fmr_map), 64 * 1024),
        )
        .route(
            "/v2/platform/microlab/study-sweeps/runs/:pool_id/retry",
            wrap(post(post_study_sweep_retry::<S>), 64 * 1024),
        )
        .route(
            "/v2/platform/microlab/study-sweeps/runs/:pool_id/cancel",
            wrap(post(post_study_sweep_cancel), 64 * 1024),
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

async fn post_study_sweep_plan<S: StudySweepHost>(
    AxumState(host): AxumState<S>,
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    Json(req): Json<SubmitStudySweepDagRequest>,
) -> Result<Json<StudySweepDagPlanPreview>, ApiError> {
    let _ = authenticate_sweep_request(&orchestrator, &headers, req.local).await?;
    let scene = host.capture_scene(&req.session_id, req.scene_revision).await?;
    let mut plan = plan_study_sweep_dag(&scene, &req)?;
    if req.local && plan.effective_max_workers > 1 {
        apply_local_capacity(&mut plan, host.local_runtime_capacity(req.requested_device).await);
    }
    Ok(Json(plan))
}

fn apply_local_capacity(plan: &mut StudySweepDagPlanPreview, (capacity, reason): (usize, String)) {
    let capacity = capacity.max(1);
    if plan.effective_max_workers > capacity {
        plan.effective_max_workers = capacity;
        plan.clamping_reason = Some(reason);
    }
}

async fn post_study_sweep_run<S: StudySweepHost>(
    AxumState(host): AxumState<S>,
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    Json(req): Json<SubmitStudySweepDagRequest>,
) -> Result<(StatusCode, Json<StudySweepDagRunResponse>), ApiError> {
    let (user_id, username, access_token) =
        authenticate_sweep_request(&orchestrator, &headers, req.local).await?;
    let scene = host.capture_scene(&req.session_id, req.scene_revision).await?;
    let (mut plan, mut pool_req, _) = compile_study_sweep_with_scenes(&scene, &req)?;
    if req.local && plan.effective_max_workers > 1 {
        apply_local_capacity(&mut plan, host.local_runtime_capacity(req.requested_device).await);
        pool_req.max_workers = plan.effective_max_workers;
    }
    let local_driver = if req.local { host.local_pool_driver()? } else { None };
    let response = orchestrator
        .submit_compiled_sweep_direct(&scene, req, plan, pool_req, user_id, username, access_token, local_driver)
        .await?;
    orchestrator.pool_manager.observe_sweep_session(&response.pool_id, user_id, &headers);
    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn get_study_sweep_fmr_map(
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    let (owner, _, _) = authenticate_sweep_request(
        &orchestrator, &headers, orchestrator.run_is_local(&pool_id),
    ).await?;
    let map = orchestrator.run_map(&pool_id, owner)?.ok_or_else(sweep_run_not_found)?;
    let blob = tokio::task::spawn_blocking(move || map.binary()).await
        .map_err(|_| sweep_registry_unavailable())??;
    Ok(([(axum::http::header::CONTENT_TYPE, "application/octet-stream")], blob))
}

async fn get_study_sweep_run(
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
) -> Result<Json<StudySweepDagRunResponse>, ApiError> {
    let (user_id, _, _) =
        authenticate_sweep_request(&orchestrator, &headers, orchestrator.run_is_local(&pool_id)).await?;
    let run = orchestrator.get_run_direct(&pool_id, user_id)?;
    orchestrator.pool_manager.observe_sweep_session(&pool_id, user_id, &headers);
    Ok(Json(run))
}

async fn post_study_sweep_cancel(
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
) -> Result<Json<StudySweepDagRunResponse>, ApiError> {
    let (owner, _, access_token) = authenticate_sweep_request(
        &orchestrator, &headers, orchestrator.run_is_local(&pool_id),
    ).await?;
    // Restrict this endpoint to registered Study Sweeps before accessing the pool.
    let run = orchestrator.get_run_direct(&pool_id, owner)?;
    ensure_pool_can_cancel(&run.pool)?;
    orchestrator.pool_manager.control_pool_direct(
        owner, access_token, &pool_id, PoolControlAction::Cancel,
    ).await?;
    orchestrator.get_run_direct(&pool_id, owner).map(Json)
}

async fn post_study_sweep_retry<S: StudySweepHost>(
    AxumState(host): AxumState<S>,
    Extension(orchestrator): Extension<Arc<StudyDagOrchestrator>>,
    headers: HeaderMap,
    AxumPath(pool_id): AxumPath<String>,
    Json(retry_req): Json<RetryStudySweepCasesRequest>,
) -> Result<(StatusCode, Json<StudySweepDagRunResponse>), ApiError> {
    let local = orchestrator.run_is_local(&pool_id);
    let (user_id, username, access_token) =
        authenticate_sweep_request(&orchestrator, &headers, local).await?;
    orchestrator.restore_if_needed(&pool_id, user_id)?;
    let local_driver = if local { host.local_pool_driver()? } else { None };
    let local_capacity = if local {
        match orchestrator.run_requested_device(&pool_id) {
            Some(device) => Some(host.local_runtime_capacity(device).await),
            None => None,
        }
    } else { None };
    let response = orchestrator
        .retry_run_with_state(&pool_id, user_id, username, access_token, retry_req, local_driver, local_capacity)
        .await?;
    orchestrator.pool_manager.observe_sweep_session(&response.pool_id, user_id, &headers);
    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn authenticate_sweep_request(
    orchestrator: &StudyDagOrchestrator,
    headers: &HeaderMap,
    local: bool,
) -> Result<(i64, String, String), ApiError> {
    if local {
        super::local_pool::require_local_mode()?;
        // Local API authentication is applied by the server before this router.
        // Negative ownership cannot collide with a MicroLab user ID.
        return Ok((-1, "local".to_string(), String::new()));
    }
    let (_, user_id, username, access_token) =
        orchestrator.pool_manager.authenticate_request(headers).await?;
    Ok((user_id, username, access_token))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router_v2::handlers::platform::microlab::{
        pools::{PoolControlDriver, PoolFsPolicy, PoolTimingConfig, SubmissionError, WorkerGrant},
        workspace::{ActiveJobsPage, ActiveTasksPage},
        MicroLabAuthenticator, MicroLabSessions, MicroLabUser, UpstreamError, UpstreamToken,
        SESSION_HEADER,
    };
    use axum::{
        body::{to_bytes, Body},
        http::{header, Request},
        routing::get as axum_get,
        Router,
    };
    use fullmag_authoring::{
        ModalFieldRetentionPolicy, SweepAxisGenerator, SweepCombinator, SweepInitialStateSeed,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;
    use tower::ServiceExt;

    const CLI_TOKEN_ALICE: &str = "alice_cli_token_0123456789abcdef";
    const CLI_TOKEN_BOB: &str = "bob_cli_token_fedcba9876543210ab";

    struct MultiUserMockAuth;

    impl MicroLabAuthenticator for MultiUserMockAuth {
        fn cli_login<'a>(
            &'a self,
            cli_token: &'a str,
        ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>> {
            Box::pin(async move {
                let token = match cli_token {
                    CLI_TOKEN_ALICE => "jwt-alice-1",
                    CLI_TOKEN_BOB => "jwt-bob-2",
                    _ => return Err(UpstreamError::InvalidCredentials),
                };
                Ok(UpstreamToken {
                    access_token: token.to_string(),
                    expires_at_ms: unix_time_ms() + 3_600_000,
                })
            })
        }

        fn current_user<'a>(
            &'a self,
            access_token: &'a str,
        ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>> {
            Box::pin(async move {
                match access_token {
                    "jwt-alice-1" => Ok(MicroLabUser {
                        id: 42,
                        username: "alice".to_string(),
                        is_active: true,
                        requires_two_fa_setup: false,
                    }),
                    "jwt-bob-2" => Ok(MicroLabUser {
                        id: 99,
                        username: "bob".to_string(),
                        is_active: true,
                        requires_two_fa_setup: false,
                    }),
                    _ => Err(UpstreamError::InvalidCredentials),
                }
            })
        }

        fn active_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            _skip: usize,
            _limit: usize,
        ) -> BoxFuture<'a, Result<ActiveJobsPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::Unavailable) })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> BoxFuture<'a, Result<ActiveTasksPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::Unavailable) })
        }
    }

    #[derive(Clone)]
    struct MockSweepSceneHost {
        session_id: String,
        scene: Arc<Mutex<SceneDocument>>,
    }

    impl StudySweepHost for MockSweepSceneHost {
        fn capture_scene<'a>(
            &'a self,
            session_id: &'a str,
            scene_revision: u64,
        ) -> BoxFuture<'a, Result<SceneDocument, ApiError>> {
            let expected_sid = self.session_id.clone();
            let scene = self.scene.lock().unwrap().clone();
            Box::pin(async move {
                if session_id != expected_sid || scene.revision != scene_revision {
                    return Err(ApiError::conflict_with_code(
                        "remote_engine_stale_study",
                        "The study changed. Refresh before computing.",
                    ));
                }
                Ok(scene)
            })
        }
    }

    struct HttpTestWorkerState {
        expected_bearer: String,
        hold_solve: AtomicBool,
        fail_case_0001_once: AtomicBool,
        files: Mutex<HashMap<String, Vec<u8>>>,
        current_shard: Mutex<String>,
        solve_failed: Mutex<Option<String>>,
    }

    async fn spawn_http_test_worker(
        bearer: &str,
    ) -> (String, Arc<HttpTestWorkerState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(HttpTestWorkerState {
            expected_bearer: bearer.to_string(),
            hold_solve: AtomicBool::new(false),
            fail_case_0001_once: AtomicBool::new(false),
            files: Mutex::default(),
            current_shard: Mutex::default(),
            solve_failed: Mutex::default(),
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
                post(
                    move |AxumState(st): AxumState<Arc<HttpTestWorkerState>>,
                          headers: HeaderMap| async move {
                        check_auth(&headers, &st.expected_bearer)?;
                        st.files.lock().unwrap().clear();
                        *st.solve_failed.lock().unwrap() = None;
                        Ok::<_, StatusCode>((
                            StatusCode::CREATED,
                            Json(serde_json::json!({"session_id": "s1"})),
                        ))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/status",
                axum_get(|| async {
                    Json(serde_json::json!({
                        "effective_execution": {"backend": "fem", "device": "gpu", "precision": "double"},
                        "fallback": null
                    }))
                }),
            )
            .route(
                "/v2/sessions/current/files/upload",
                post(
                    |AxumState(st): AxumState<Arc<HttpTestWorkerState>>,
                     mut mp: axum::extract::Multipart| async move {
                        let mut uploaded = Vec::new();
                        while let Some(field) = mp.next_field().await.unwrap() {
                            if field.name() == Some("file") {
                                let fname = field.file_name().unwrap().to_owned();
                                let data = field.bytes().await.unwrap().to_vec();
                                let sha = sha256_hex(&data);
                                if fname == "fullmag_shard_parameters.json" {
                                    if let Ok(v) = serde_json::from_slice::<Value>(&data) {
                                        if let Some(sid) = v["shard_id"].as_str() {
                                            *st.current_shard.lock().unwrap() = sid.to_string();
                                        }
                                    }
                                }
                                st.files.lock().unwrap().insert(fname.clone(), data.clone());
                                uploaded.push(serde_json::json!({
                                    "relative_path": fname,
                                    "absolute_path": format!("/ws/{fname}"),
                                    "name": fname,
                                    "size_bytes": data.len(),
                                    "sha256": sha,
                                    "kind": "file"
                                }));
                            }
                        }
                        (
                            StatusCode::CREATED,
                            Json(serde_json::json!({"uploaded": uploaded})),
                        )
                    },
                ),
            )
            .route(
                "/v2/sessions/current/model/script/bind",
                post(|| async {
                    Json(serde_json::json!({"script_binding_id": "b1", "binding_revision": 1}))
                }),
            )
            .route(
                "/v2/sessions/current/model/script/apply",
                post(|| async { Json(serde_json::json!({"ok": true})) }),
            )
            .route(
                "/v2/sessions/current/simulation/commands",
                post(
                    |AxumState(st): AxumState<Arc<HttpTestWorkerState>>,
                     Json(body): Json<Value>| async move {
                        if body["kind"] == "stop" {
                            return Json(serde_json::json!({"accepted": true, "command_id": "stop"}));
                        }
                        let sid = st.current_shard.lock().unwrap().clone();
                        if sid == "case_0001::relax"
                            && st.fail_case_0001_once.swap(false, Ordering::SeqCst)
                        {
                            *st.solve_failed.lock().unwrap() =
                                Some("Injected HTTP retry test failure".to_string());
                        } else {
                            *st.solve_failed.lock().unwrap() = None;
                            st.files
                                .lock()
                                .unwrap()
                                .insert("m_final.json".to_string(), format!("{{\"sid\":\"{sid}\"}}").into_bytes());
                        }
                        Json(serde_json::json!({"accepted": true, "command_id": "cmd-1"}))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/simulation/commands/:id",
                axum_get(|AxumState(st): AxumState<Arc<HttpTestWorkerState>>| async move {
                    if st.hold_solve.load(Ordering::SeqCst) {
                        return Json(serde_json::json!({"command_id": "cmd-1", "status": "running"}));
                    }
                    if let Some(err) = st.solve_failed.lock().unwrap().clone() {
                        return Json(serde_json::json!({"command_id": "cmd-1", "status": "failed", "error": err}));
                    }
                    Json(serde_json::json!({
                        "command_id": "cmd-1",
                        "status": "completed",
                        "requested_execution": {"backend": "fem", "device": "gpu"},
                        "resolved_execution": {"backend": "fem", "device": "gpu"}
                    }))
                }),
            )
            .route(
                "/v2/sessions/current/files",
                axum_get(|AxumState(st): AxumState<Arc<HttpTestWorkerState>>| async move {
                    let entries: Vec<Value> = st
                        .files
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| {
                            serde_json::json!({
                                "name": k,
                                "relative_path": k,
                                "kind": "file",
                                "size_bytes": v.len(),
                                "sha256": sha256_hex(v),
                                "readable": true
                            })
                        })
                        .collect();
                    Json(serde_json::json!({"entries": entries}))
                })
                .delete(
                    |AxumState(st): AxumState<Arc<HttpTestWorkerState>>,
                     axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| async move {
                        let path = q.get("path").cloned().unwrap_or_default();
                        st.files.lock().unwrap().remove(&path);
                        Json(serde_json::json!({"deleted_rel_path": path, "was_dir": false, "session_files_revision": 2}))
                    },
                ),
            )
            .route(
                "/v2/sessions/current/files/download",
                axum_get(
                    |AxumState(st): AxumState<Arc<HttpTestWorkerState>>,
                     axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| async move {
                        let path = q.get("path").cloned().unwrap_or_default();
                        let bytes = st.files.lock().unwrap().get(&path).cloned().unwrap_or_default();
                        ([(header::CONTENT_TYPE, "application/octet-stream")], bytes)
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

    struct SingleWorkerMockDriver {
        url: String,
        bearer: String,
        next_tid: AtomicU64,
        client: reqwest::Client,
    }

    impl PoolControlDriver for SingleWorkerMockDriver {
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
            Box::pin(async move { Ok(self.next_tid.fetch_add(1, Ordering::SeqCst) + 1) })
        }

        fn connect_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _username: &'a str,
            _task_id: u64,
        ) -> BoxFuture<'a, Result<WorkerGrant, String>> {
            Box::pin(async move {
                Ok(WorkerGrant {
                    ready: true,
                    base_url: self.url.clone(),
                    token: self.bearer.clone(),
                })
            })
        }

        fn cancel_worker<'a>(
            &'a self,
            _access_token: &'a str,
            _user_id: i64,
            _task_id: u64,
        ) -> BoxFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn worker_http_client(&self) -> Result<&reqwest::Client, String> {
            Ok(&self.client)
        }

        fn validate_worker_url(&self, base_url: &str, _username: &str, _task_id: u64) -> bool {
            base_url.starts_with("http://127.0.0.1:")
        }
    }

    fn sample_scene(revision: u64) -> SceneDocument {
        let gen = SweepAxisGenerator::Linspace {
            start_si: 1000.0,
            stop_si: 2000.0,
            count: 2,
        };
        let values_si = gen.expand_values_si().unwrap();
        let sweep = SweepLoopNode {
            id: "http_sweep".to_string(),
            label: "HTTP Sweep".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![SweepAxisSpec {
                name: "B_ext_x".to_string(),
                target_path: "interactions.zeeman.field_a_per_m[0]".to_string(),
                expression: None,
                generator: gen,
                si_unit: "A/m".to_string(),
                display_unit: Some("T".to_string()),
                values_si,
            }],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::Independent {
                seed: SweepInitialStateSeed::AuthoredInitialState,
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "relax".to_string(),
                label: "Relax".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Relax,
                payload: BTreeMap::new(),
            })],
        };
        let mut scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "revision": revision,
            "study": { "backend": "fem", "requested_backend": "fem", "requested_device": "gpu" }
        }))
        .unwrap();
        scene.study.study_pipeline = Some(StudyPipelineDocument {
            version: fullmag_authoring::STUDY_PIPELINE_VERSION_V3.to_string(),
            nodes: vec![StudyPipelineNode::Sweep(sweep)],
        });
        scene
    }

    fn field_map_fixture() -> (SceneDocument, SubmitStudySweepDagRequest) {
        let mut scene = sample_scene(7);
        let StudyPipelineNode::Sweep(sweep) =
            &mut scene.study.study_pipeline.as_mut().unwrap().nodes[0] else { unreachable!() };
        sweep.state_policy = SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![fullmag_authoring::PortCarryRule {
                from_stage_id: "relax".into(),
                from_port: "final_state".into(),
                to_stage_id: "relax".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "relax".into(),
        };
        let frequencies: Vec<_> = (0..=300).map(|j| 1e9 + f64::from(j) * 1e7).collect();
        sweep.children.push(StudyPipelineNode::Primitive(PrimitiveStageNode {
            id: "rf".into(),
            label: "Driven FMR".into(),
            enabled: true,
            notes: None,
            source: None,
            stage_kind: StudyPrimitiveStageKind::FrequencyResponse,
            payload: BTreeMap::from([
                ("frequency_values_hz".into(), serde_json::json!(frequencies)),
                ("frequency_equilibrium_source".into(), "relax".into()),
                ("frequency_observable".into(), "absorbed_power_density".into()),
            ]),
        }));
        let req = serde_json::from_value(serde_json::json!({
            "session_id": "sess-test-1", "scene_revision": 7, "request_id": Uuid::new_v4(),
            "project_id": 44, "partition": "proxima-cpu", "requested_device": "cpu",
            "max_workers": 2, "num_cpus": 10, "memory_gb": 24, "time_limit": "01:00:00"
        })).unwrap();
        (scene, req)
    }

    #[test]
    fn direct_partial_fmr_submission_requires_checkpoint() {
        let (scene, mut req) = field_map_fixture();
        let (_, pool, _) = compile_study_sweep_with_scenes(&scene, &req).unwrap();
        req.retry_case_ids = Some(vec![task_case_id(&pool.tasks[0]).to_owned()]);
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
    }

    #[test]
    fn sweep_reservations_enforce_capacity_and_release_on_drop() {
        let driver = Arc::new(SingleWorkerMockDriver {
            url: String::new(),
            bearer: String::new(),
            next_tid: AtomicU64::new(0),
            client: reqwest::Client::new(),
        });
        let manager = Arc::new(PoolManager::with_driver_and_policy(
            driver, PoolFsPolicy::for_tests(Vec::new()), PoolTimingConfig::default(),
        ));
        let orchestrator = StudyDagOrchestrator::new(manager);
        let mut reservations: Vec<_> = (0..MAX_SWEEP_RUN_RECORDS)
            .map(|_| orchestrator.reserve_run().unwrap())
            .collect();
        assert!(orchestrator.reserve_run().is_err());
        reservations.pop();
        assert!(orchestrator.reserve_run().is_ok());
        drop(reservations);
        assert!(orchestrator.reserve_run().is_ok());
    }

    #[test]
    fn fmr_retry_requires_terminal_shards_and_confirmed_worker_release() {
        let mut detail: MicroLabPoolDetail = serde_json::from_value(serde_json::json!({
            "pool_id":"p","name":"test","status":"cancelled","project_id":44,
            "partition":"proxima-cpu","requested_device":"cpu","failure_policy":"continue_independent",
            "max_workers":1,"num_cpus":10,"memory_gb":24,"time_limit":"01:00:00",
            "total_tasks":0,"completed_tasks":0,"running_tasks":0,"failed_tasks":0,
            "queued_tasks":0,"output_directory":"/results","shards":[],
            "workers":[{"slot":0,"task_id":17,"status":"release_unconfirmed"}],
            "created_at_ms":1,"updated_at_ms":2
        })).unwrap();
        assert!(!fmr_retry_releases_confirmed(&detail));
        let saved = recovered_pool_view(detail.clone());
        assert_eq!(detail.workers[0].status, "release_unconfirmed");
        assert_eq!(saved.workers[0].task_id, Some(17));
        assert_eq!(saved.workers[0].status, "release_reconciliation_required");
        assert!(!fmr_retry_releases_confirmed(&saved));
        assert!(ensure_pool_can_cancel(&saved).is_err());
        assert!(ensure_pool_can_cancel(&detail).is_ok());
        detail.workers[0].status = "cancelling".into();
        assert!(!fmr_retry_releases_confirmed(&detail));
        detail.workers[0].status = "submission_unconfirmed".into();
        detail.workers[0].task_id = None;
        let mut tasks = Vec::new();
        super::super::pools::mark_worker_cancelling(&mut detail.workers[0], false, &mut tasks);
        assert!(tasks.is_empty());
        assert_eq!(detail.workers[0].status, "submission_unconfirmed");
        assert!(!fmr_retry_releases_confirmed(&detail));
        detail.workers[0].task_id = Some(17);
        detail.workers[0].status = "failed".into();
        assert!(!fmr_retry_releases_confirmed(&detail));
        detail.workers[0].status = "cancelled".into();
        assert!(fmr_retry_releases_confirmed(&detail));
        detail.workers[0].status = "released".into();
        assert!(fmr_retry_releases_confirmed(&detail));
        assert!(fmr_retry_releases_confirmed(&recovered_pool_view(detail)));
    }

    #[test]
    fn fmr_attempts_use_distinct_children_of_the_requested_output_root() {
        let root = Path::new("/data/fullmag-results");
        let first = fmr_attempt_output_dir(root);
        let second = fmr_attempt_output_dir(root);
        assert_ne!(first, second);
        assert_eq!(first.parent(), Some(root));
        assert_eq!(second.parent(), Some(root));
        for path in [first, second] {
            let name = path.file_name().unwrap().to_str().unwrap();
            assert!(Uuid::parse_str(name.strip_prefix("fmr-attempt-").unwrap()).is_ok());
        }
    }

    #[test]
    fn local_sweep_plans_without_pcss_resources() {
        let (scene, mut req) = field_map_fixture();
        req.local = true;
        req.project_id = 0;
        req.num_cpus = 1;
        req.memory_gb = 1;
        req.time_limit.clear();
        assert!(plan_study_sweep_dag(&scene, &req).is_ok());
        req.local = false;
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
        req.local = true;
        req.project_id = 42;
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
    }

    #[test]
    fn fmr_partial_map_retries_only_the_gap_and_rejects_mixed_equilibria() {
        use super::super::pools::{FmrBand, FmrPoint, PoolOutputFile};
        let (scene, mut req) = field_map_fixture();
        req.fmr_mesh_nodes = Some(52_500);
        req.memory_gb = 96;
        let (plan, pool) = compile_study_sweep_pool_request(&scene, &req).unwrap();
        let map = fmr_map::FmrMap::from_tasks(&plan, &pool.tasks).unwrap().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        map.prepare(dir).unwrap();
        let store = |id: &str, file: &str, bytes: Vec<u8>| {
            let path = shard_output_dir(dir, id);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join(file), &bytes).unwrap();
            PoolOutputFile {
                path: file.to_string(), size: bytes.len() as u64, sha256: Some(sha256_hex(&bytes)),
            }
        };
        let write_band = |index: usize, equilibrium: &str| {
            let task = &pool.tasks[index];
            let p = task.parameters.as_ref().unwrap();
            let row = index / 3;
            let first = p["frequency_band"]["start_index"].as_u64().unwrap() as usize;
            let points = p["fmr_frequencies_hz"].as_array().unwrap().iter().enumerate()
                .map(|(i, hz)| FmrPoint {
                    frequency_index: first + i, frequency_hz: hz.as_f64().unwrap(),
                    absorbed_power_density: (row * 301 + first + i) as f64,
                    physical_power_density: true, susceptibility_re: 0.1, susceptibility_im: 0.2,
                    susceptibility_provenance: Value::Null, absorption_provenance: Value::Null,
                    relative_residual_l2_norm: 1e-10, solver_relative_tolerance: 1e-8, converged: true,
                }).collect();
            let band = FmrBand {
                schema_version:"fullmag.fmr.band.v1".into(), run_id:format!("run-{index}"),
                command_id:format!("cmd-{index}"), stage_id:"rf".into(), case_index:row,
                generation_id:"gen-1".into(), source_content_sha256:"d".repeat(64),
                equilibrium_sha256:equilibrium.repeat(64), handoff_sha256:sha256_hex(&[row as u8]),
                resolved_execution: serde_json::json!({
                    "resolved_device": "cpu",
                    "response_parameters": {
                        "bias_a_per_m": [1000.0 * (row + 1) as f64, 50.0, 0.0],
                        "alpha": 0.02, "gamma0_m_per_a_s": 2.211e5,
                        "excitation": {"field_au_per_m": [0.0, 0.0, 1.0], "phase_rad": 0.0},
                    },
                }), points,
            };
            store(&task.shard_id, "fmr_band.json", serde_json::to_vec(&band).unwrap())
        };
        let publish = |target: &fmr_map::FmrMap, index: usize, output| {
            target.commit(dir, &pool.tasks[index].shard_id, &[output])
        };
        for index in [0, 3] {
            let pin = serde_json::json!({
                "content_sha256":sha256_hex(&[(index / 3) as u8]),"artifact_id":format!("eq-{index}"),
            });
            let file = store(&pool.tasks[index].shard_id, "m_final.json", serde_json::to_vec(&pin).unwrap());
            publish(&map, index, file).unwrap();
        }
        // Independent workers can finish in any order, even after the next field.
        for (index, state) in [(5,"b"), (2,"a"), (4,"b")] {
            publish(&map, index, write_band(index,state)).unwrap();
        }
        let partial = map.binary().unwrap();
        let partial_mask = &partial[partial.len() - 602..];
        assert_eq!(&partial_mask[..151], vec![0_u8;151]);
        assert!(partial_mask[151..].iter().all(|&v| v == 1));
        assert!(publish(&map, 1, write_band(1, "b")).is_err());
        let manifest: Value = serde_json::from_slice(
            &fs::read(dir.join(&map.directory).join("manifest/0.json")).unwrap()
        ).unwrap();
        let response = &manifest["bands"][0]["resolved_execution"]["response_parameters"];
        assert_eq!(response["bias_a_per_m"], serde_json::json!([1000.0, 50.0, 0.0]));
        assert_eq!(response["excitation"]["field_au_per_m"][2], 1.0);
        // Equal equilibrium and frequency coordinates do not imply equal RF drive.
        write_band(1, "a");
        let shard = &pool.tasks[1].shard_id;
        let mut wrong: FmrBand = serde_json::from_slice(
            &fs::read(shard_output_dir(dir, shard).join("fmr_band.json")).unwrap()
        ).unwrap();
        // Residual convergence alone cannot qualify negative passive absorption.
        wrong.points[0].absorbed_power_density = -1.0;
        let negative = store(shard, "fmr_band.json", serde_json::to_vec(&wrong).unwrap());
        assert!(publish(&map, 1, negative).is_err());
        assert_eq!(map.binary().unwrap(), partial);
        // A consistent older checkpoint is still useful for inspecting the job
        // and replacing the bad band. It cannot certify or republish that band.
        let legacy = map.for_retry(&HashSet::new(), &req).unwrap();
        legacy.seed_legacy_band(wrong.clone());
        let archive = tempfile::tempdir().unwrap();
        legacy.prepare(archive.path()).unwrap();
        let restored = fmr_map::FmrMap::recover(archive.path(), &legacy.snapshot().unwrap()).unwrap();
        assert!(restored.binary().unwrap_err().message.contains("Negative absorbed power"));
        let unaffected = HashSet::from([pool.tasks[2].shard_id.clone()]);
        assert!(restored.for_retry(&unaffected, &req).is_err());
        let repair = restored.for_retry(&HashSet::from([pool.tasks[1].shard_id.clone()]), &req).unwrap();
        assert_eq!(repair.binary().unwrap(), partial);
        assert!(restored.binary().is_err());
        wrong.points[0].absorbed_power_density = 0.0;
        wrong.resolved_execution["response_parameters"]["excitation"]["phase_rad"] = 0.5.into();
        let file = store(shard, "fmr_band.json", serde_json::to_vec(&wrong).unwrap());
        assert!(publish(&map, 1, file).is_err());
        let mut tampered = write_band(1, "a");
        tampered.sha256 = Some("0".repeat(64));
        assert!(publish(&map, 1, tampered).is_err());
        assert_eq!(map.binary().unwrap(), partial);
        let checkpoint = map.snapshot().unwrap();
        let recovered = fmr_map::FmrMap::recover(dir, &checkpoint).unwrap();
        assert_eq!(recovered.binary().unwrap(), partial);
        // A crash between chunk replacement and the manifest must fail closed.
        let root = dir.join(&map.directory);
        for file in ["mask/c/0/0", "absorbed_power_density/c/1/0", "manifest/0.json", "frequency/c/0"] {
            let path = root.join(file);
            let mut original = fs::read(&path).unwrap();
            original[0] ^= 1;
            fs::write(&path, &original).unwrap();
            assert!(fmr_map::FmrMap::recover(dir, &checkpoint).is_err(), "{file}");
            original[0] ^= 1;
            fs::write(path, original).unwrap();
        }
        // A 150-point budget can replay the shorter band even when a
        // different, already verified band contains 151 points.
        let mut smaller = req.clone();
        smaller.memory_gb = 24;
        assert_eq!(fmr_band_limit(&smaller).unwrap(), 150);
        let gap = HashSet::from([pool.tasks[1].shard_id.clone()]);
        assert!(recovered.for_retry(&gap, &smaller).is_err());
        let shorter = HashSet::from([pool.tasks[2].shard_id.clone()]);
        assert!(recovered.for_retry(&shorter, &smaller).is_ok());
        assert_eq!(partial, recovered.binary().unwrap());
        let retry = recovered.for_retry(&gap, &req).unwrap();
        retry.prepare(dir).unwrap();
        assert_eq!(partial, retry.binary().unwrap());
        publish(&retry, 1, write_band(1, "a")).unwrap();
        publish(&retry, 1, write_band(1, "a")).unwrap();
        let bytes = retry.binary().unwrap();
        assert_eq!(&bytes[..8], b"FMFMR001");
        assert_eq!(bytes.len(), 16 + (2 + 301) * 8 + 602 * 9);
        let offset = 16 + (2 + 301) * 8;
        for i in 0..602 {
            let pos = offset + 8*i;
            assert_eq!(f64::from_le_bytes(bytes[pos..pos+8].try_into().unwrap()), i as f64);
            assert_eq!(bytes[offset + 8*602 + i], 1);
        }
        assert_eq!(partial, map.binary().unwrap());
        assert!(map.for_retry(&HashSet::from([pool.tasks[0].shard_id.clone()]), &req).is_err());
        let generations = fs::read_dir(dir).unwrap().flatten()
            .filter(|e| e.path().extension().is_some_and(|s| s == "zarr")).count();
        assert_eq!(generations, 2);
        fs::write(dir.join(&map.directory).join("provenance/0-151.json"), b"tampered").unwrap();
        assert!(fmr_map::FmrMap::recover(dir, &checkpoint).is_err());
    }

    #[test]
    fn fmr_map_rejects_mismatched_drive_or_field_before_submission() {
        let (mut scene, req) = field_map_fixture();
        scene.study.requested_precision = "single".into();
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
        scene.study.requested_precision = "double".into();
        let StudyPipelineNode::Sweep(sweep) =
            &mut scene.study.study_pipeline.as_mut().unwrap().nodes[0] else { unreachable!() };
        let StudyPipelineNode::Primitive(rf) = &mut sweep.children[1] else { unreachable!() };
        rf.payload.insert("frequency_k_vector".into(), serde_json::json!([0.0, 0.1, 0.0]));
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
        let (mut scene, req) = field_map_fixture();
        let StudyPipelineNode::Sweep(sweep) =
            &mut scene.study.study_pipeline.as_mut().unwrap().nodes[0] else { unreachable!() };
        let StudyPipelineNode::Primitive(mut field) = sweep.children[0].clone() else { unreachable!() };
        field.stage_kind = StudyPrimitiveStageKind::SetField;
        field.id = "override".into();
        field.payload.insert("h_ext_a_per_m_expr".into(), serde_json::json!(["$sw.B_ext_x", 1.0, 0.0]));
        sweep.children.insert(1, StudyPipelineNode::Primitive(field));
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
    }

    #[test]
    fn fmr_pilot_expands_only_the_first_field_but_retains_full_axis_size() {
        let (scene, mut req) = field_map_fixture();
        req.pilot_only = true;
        req.fmr_max_band_size = Some(1);
        let (preview, _, dag, selected) = build_plan_and_dag(&scene, &req).unwrap();
        assert_eq!(preview.total_cases, 2);
        assert_eq!(selected.len(), 1);
        assert_eq!(dag.cases.len(), 2);
        assert_eq!(dag.dag_nodes.len(), 302);
        assert_eq!(preview.fmr_frequency_bands.len(), 301);
        assert_eq!(preview.total_dag_shards, 302);
        assert!(dag.dag_nodes.iter().all(|node| node.case_index == 0));
    }

    #[test]
    fn fmr_scaling_uses_identical_eight_bands_at_each_worker_count() {
        let (scene, mut req) = field_map_fixture();
        req.fmr_max_band_size = Some(38);
        for workers in [1, 2, 4] {
            req.max_workers = workers;
            let plan = plan_study_sweep_dag(&scene, &req).unwrap();
            assert_eq!(plan.total_dag_shards, 18);
            assert_eq!(plan.fmr_frequency_bands.len(), 8);
            let mut cursor = 0;
            for band in plan.fmr_frequency_bands {
                assert_eq!(band.start_index, cursor);
                assert!((37..=38).contains(&(band.end_index_exclusive - cursor)));
                cursor = band.end_index_exclusive;
            }
            assert_eq!(cursor, 301);
        }
    }

    #[test]
    fn fmr_sizing_applies_the_dense_writer_floor_before_scheduling() {
        let (scene, mut req) = field_map_fixture();
        req.fmr_mesh_nodes = Some(100_000);
        let preview = plan_study_sweep_dag(&scene, &req).unwrap();
        assert_eq!(preview.fmr_frequency_bands.len(), 4);
        assert!(preview.fmr_frequency_bands.iter().all(|b| b.end_index_exclusive - b.start_index <= 78));
        req.fmr_mesh_nodes = Some(100_000_000);
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
        req.fmr_mesh_nodes = None;
        req.fmr_max_band_size = Some(0);
        assert!(plan_study_sweep_dag(&scene, &req).is_err());
    }

    #[test]
    fn fmr_two_fields_materialize_exact_bands_from_one_relaxation_per_visit() {
        let (scene, req) = field_map_fixture();
        let original = scene.clone();
        let (preview, pool, scenes) = compile_study_sweep_with_scenes(&scene, &req).unwrap();
        assert_eq!(preview.total_dag_shards, 6);
        assert_eq!(preview.stages_per_case, 3);
        assert!(scenes.iter().all(|scene| scene.study.shared_domain_mesh.build_requested == Some(true)));
        for shard in &scenes {
            let pipeline = shard.study.study_pipeline.as_ref().unwrap();
            assert_eq!(pipeline.version, "study_pipeline.v1");
            assert!(matches!(pipeline.nodes.as_slice(), [StudyPipelineNode::Primitive(_)]));
        }
        assert_eq!(scene.study.study_pipeline.as_ref().unwrap().version,
            fullmag_authoring::STUDY_PIPELINE_VERSION_V3);
        assert_eq!(preview.fmr_frequency_bands[0].last_hz, 2.5e9);
        assert_eq!(preview.fmr_frequency_bands[1].first_hz, 2.51e9);
        assert_eq!(preview.fmr_frequency_bands[1].last_hz, 4e9);
        assert_eq!(preview.effective_max_workers, 2);
        let mut prior = None;
        for (i, field) in [1000.0, 2000.0].iter().enumerate() {
            let eq = &pool.tasks[3 * i];
            assert_eq!(eq.depends_on_shards, prior.iter().cloned().collect::<Vec<String>>());
            if let Some(ref previous) = prior {
                assert_eq!(&eq.carry_artifacts_from[0].source_shard_id, previous);
                assert_eq!(eq.carry_artifacts_from[0].target_remote_name, "m_seed.json");
            }
            prior = Some(eq.shard_id.clone());
            let mut merged = Vec::new();
            for offset in 1..=2 {
                let idx = 3 * i + offset;
                let task = &pool.tasks[idx];
                let params = task.parameters.as_ref().unwrap();
                assert_eq!(params["fmr_map"], true);
                assert_eq!(params["fmr_stage"], "rf");
                assert!(task.script_source.contains("__FULLMAG_RELAX_HANDOFF_ARTIFACT_ID__"));
                assert_eq!(params["frequency_band"]["start_index"], merged.len());
                assert_eq!(task.depends_on_shards, [eq.shard_id.clone()]);
                assert_eq!(task.carry_artifacts_from[0].source_shard_id, eq.shard_id);
                let stage = &scenes[idx].study.study_pipeline.as_ref().unwrap().nodes[0];
                let StudyPipelineNode::Primitive(rf) = stage else { unreachable!() };
                let fs = rf.payload["frequency_values_hz"].as_array().unwrap();
                assert_eq!(fs.len(), if offset == 1 { 151 } else { 150 });
                merged.extend(fs.iter().map(|f| f.as_f64().unwrap()));
                assert_eq!(params["frequency_band"]["end_index_exclusive"], merged.len());
                let b = scenes[idx].study.external_field.unwrap();
                assert!((b[0] / MU_0_SI - field).abs() < 1e-10);
                assert_eq!(b, scenes[3 * i].study.external_field.unwrap());
            }
            let expected: Vec<_> = (0..=300).map(|j| 1e9 + f64::from(j) * 1e7).collect();
            assert_eq!(merged, expected);
        }
        assert_eq!(scene, original);
    }

    #[test]
    fn sweep_workers_reject_distributed_studies_before_launch_and_retry() {
        let mut scene = sample_scene(7);
        scene.study.requested_device = "cpu".into();
        let mut request: SubmitStudySweepDagRequest = serde_json::from_value(serde_json::json!({
            "session_id": "sess-test-1", "scene_revision": 7, "request_id": Uuid::new_v4(),
            "project_id": 44, "partition": "proxima-cpu", "requested_device": "cpu",
            "max_workers": 2, "num_cpus": 10, "memory_gb": 24, "time_limit": "01:00:00"
        })).unwrap();
        let (_, pool) = compile_study_sweep_pool_request(&scene, &request).unwrap();
        let mut task = pool.tasks[0].clone();
        validate_retry_worker_layout(&task).unwrap();
        let expected = Some("microlab_study_sweep_mpi_unsupported");
        scene.study.compute_resources = Some(serde_json::from_value(serde_json::json!({
            "schema_version": "compute_resources.v1",
            "target": {"kind":"pool", "id":"example"},
            "parallelism": {"kind":"distributed", "ranks":5, "ranks_per_node":1,
                            "threads_per_rank":6, "gpus_per_rank":0}
        })).unwrap());
        for pilot in [false, true] {
            request.pilot_only = pilot;
            assert_eq!(plan_study_sweep_dag(&scene, &request).unwrap_err().code.as_deref(), expected);
            let error = compile_study_sweep_pool_request(&scene, &request).err().unwrap();
            assert_eq!(error.code.as_deref(), expected);
        }
        let input = task.input_files.iter_mut()
            .find(|f| f.remote_name == "fullmag_shard_scene.json").unwrap();
        input.content_utf8 = Some(serde_json::to_string(&scene).unwrap());
        assert_eq!(validate_retry_worker_layout(&task).unwrap_err().code.as_deref(), expected);
        task.input_files.clear();
        assert!(validate_retry_worker_layout(&task).is_err());
    }

    #[test]
    fn sweep_resource_floor_applies_to_new_requests_and_upgrades_legacy_retries() {
        assert!(validate_sweep_pcss_resources(10, 24).is_ok());
        assert!(validate_sweep_pcss_resources(256, 2048).is_ok());
        assert!(validate_sweep_pcss_resources(9, 24).is_err());
        assert!(validate_sweep_pcss_resources(10, 23).is_err());

        assert_eq!(resolve_retry_pcss_resources(4, 16, None).unwrap(), (10, 24));
        assert_eq!(resolve_retry_pcss_resources(8, 32, None).unwrap(), (10, 32));
        assert_eq!(
            resolve_retry_pcss_resources(10, 24, Some(24)).unwrap(),
            (10, 24)
        );
        assert!(resolve_retry_pcss_resources(10, 24, Some(23)).is_err());
    }

    #[tokio::test]
    async fn http_router_enforces_auth_no_store_owner_isolation_stale_revision_and_retry_errors() {
        let temp = tempfile::tempdir().unwrap();
        let bearer = "http_worker_bearer_0123456789abcdef0123456";
        let (worker_url, worker_state, worker_handle) = spawn_http_test_worker(bearer).await;

        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(
            MultiUserMockAuth,
        )));
        let alice = sessions.create(CLI_TOKEN_ALICE).await.unwrap();
        let bob = sessions.create(CLI_TOKEN_BOB).await.unwrap();

        let driver = Arc::new(SingleWorkerMockDriver {
            url: worker_url,
            bearer: bearer.to_string(),
            next_tid: AtomicU64::new(5000),
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        });
        let pool_manager = Arc::new(PoolManager::with_test_dependencies(
            sessions,
            driver,
            PoolFsPolicy::for_tests(vec![temp.path().to_path_buf()]),
            PoolTimingConfig {
                connect_poll_interval: Duration::from_millis(5),
                max_connect_polls: 100,
                command_initial_poll: Duration::from_millis(5),
                command_max_poll: Duration::from_millis(15),
                max_command_polls: 300,
            },
        ));
        let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));
        let host = MockSweepSceneHost {
            session_id: "live-sess-1".to_string(),
            scene: Arc::new(Mutex::new(sample_scene(7))),
        };
        let app = router(orchestrator).with_state(host);

        let valid_body = serde_json::json!({
            "session_id": "live-sess-1",
            "scene_revision": 7,
            "request_id": Uuid::new_v4(),
            "project_id": 44,
            "partition": "proxima",
            "requested_device": "gpu",
            "max_workers": 1,
            "num_cpus": MIN_PCSS_CPUS,
            "memory_gb": MIN_PCSS_MEMORY_GB,
            "time_limit": "01:00:00"
        });

        // 1. Missing session header -> 401 + Cache-Control: no-store
        let unauth = app
            .clone()
            .oneshot(
                Request::post("/v2/platform/microlab/study-sweeps/plan")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(valid_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            unauth.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 2. Unknown JSON field rejected fail-closed (`deny_unknown_fields`)
        let mut unknown_field_body = valid_body.clone();
        unknown_field_body["unexpected_extra_field"] = serde_json::json!(true);
        let bad_json = app
            .clone()
            .oneshot(
                Request::post("/v2/platform/microlab/study-sweeps/plan")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &alice.session_handle)
                    .body(Body::from(unknown_field_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            matches!(bad_json.status(), StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY),
            "expected 400/422 for unknown field, got {}",
            bad_json.status()
        );

        // 3. Stale scene revision -> 409 remote_engine_stale_study + Cache-Control: no-store
        let mut stale_body = valid_body.clone();
        stale_body["scene_revision"] = serde_json::json!(6);
        let stale_resp = app
            .clone()
            .oneshot(
                Request::post("/v2/platform/microlab/study-sweeps/plan")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &alice.session_handle)
                    .body(Body::from(stale_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale_resp.status(), StatusCode::CONFLICT);
        assert_eq!(
            stale_resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let stale_json: Value =
            serde_json::from_slice(&to_bytes(stale_resp.into_body(), 8192).await.unwrap()).unwrap();
        assert_eq!(stale_json["code"], "remote_engine_stale_study");

        // 4. Valid /plan -> 200 OK + Cache-Control: no-store
        let plan_resp = app
            .clone()
            .oneshot(
                Request::post("/v2/platform/microlab/study-sweeps/plan")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &alice.session_handle)
                    .body(Body::from(valid_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(plan_resp.status(), StatusCode::OK);
        assert_eq!(
            plan_resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 5. Valid /runs while holding worker solve -> 202 ACCEPTED + no-store + host renderer invoked
        worker_state.hold_solve.store(true, Ordering::SeqCst);
        worker_state.fail_case_0001_once.store(true, Ordering::SeqCst);
        let run_resp = app
            .clone()
            .oneshot(
                Request::post("/v2/platform/microlab/study-sweeps/runs")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &alice.session_handle)
                    .body(Body::from(valid_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(run_resp.status(), StatusCode::ACCEPTED);
        assert_eq!(
            run_resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let run_doc: Value =
            serde_json::from_slice(&to_bytes(run_resp.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        let pool_id = run_doc["pool_id"].as_str().unwrap().to_string();

        // 6. Owner isolation: Bob gets 404 on GET and POST /retry!
        let bob_get = app
            .clone()
            .oneshot(
                Request::get(format!("/v2/platform/microlab/study-sweeps/runs/{pool_id}"))
                    .header(SESSION_HEADER, &bob.session_handle)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bob_get.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            bob_get.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let bob_retry = app
            .clone()
            .oneshot(
                Request::post(format!(
                    "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .header(SESSION_HEADER, &bob.session_handle)
                .body(Body::from("{}"))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bob_retry.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            bob_retry.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 7. Retry while pool is still active -> 409 microlab_study_sweep_still_running
        let active_retry = app
            .clone()
            .oneshot(
                Request::post(format!(
                    "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .header(SESSION_HEADER, &alice.session_handle)
                .body(Body::from("{}"))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(active_retry.status(), StatusCode::CONFLICT);
        let active_err: Value =
            serde_json::from_slice(&to_bytes(active_retry.into_body(), 8192).await.unwrap())
                .unwrap();
        assert_eq!(active_err["code"], "microlab_study_sweep_still_running");

        // Release worker solve so pool finishes with case_0001 failed!
        worker_state.hold_solve.store(false, Ordering::SeqCst);
        let mut final_status = String::new();
        for _ in 0..200 {
            let poll = app
                .clone()
                .oneshot(
                    Request::get(format!("/v2/platform/microlab/study-sweeps/runs/{pool_id}"))
                        .header(SESSION_HEADER, &alice.session_handle)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(poll.status(), StatusCode::OK);
            assert_eq!(
                poll.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
            let doc: Value =
                serde_json::from_slice(&to_bytes(poll.into_body(), 64 * 1024).await.unwrap())
                    .unwrap();
            let st = doc["pool"]["status"].as_str().unwrap_or("");
            if matches!(st, "completed" | "failed" | "cancelled") {
                final_status = st.to_string();
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(final_status, "failed");

        // 8. Retry validation errors (unknown case_ids, bad memory_gb, bad time_limit, bad max_workers)
        for bad_retry in [
            serde_json::json!({"case_ids": ["case_9999"]}),
            serde_json::json!({"memory_gb": 0}),
            serde_json::json!({"memory_gb": 9999}),
            serde_json::json!({"time_limit": "not-a-duration"}),
            serde_json::json!({"max_workers": 0}),
            serde_json::json!({"max_workers": 64}),
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::post(format!(
                        "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry"
                    ))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &alice.session_handle)
                    .body(Body::from(bad_retry.to_string()))
                    .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::BAD_REQUEST,
                "expected 400 for invalid retry payload {bad_retry}"
            );
        }

        // 9. Valid retry -> 202 ACCEPTED + Cache-Control: no-store
        let retry_ok = app
            .clone()
            .oneshot(
                Request::post(format!(
                    "/v2/platform/microlab/study-sweeps/runs/{pool_id}/retry"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .header(SESSION_HEADER, &alice.session_handle)
                .body(Body::from(r#"{"memory_gb": 24, "time_limit": "02:00:00", "max_workers": 2}"#))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retry_ok.status(), StatusCode::ACCEPTED);
        assert_eq!(
            retry_ok.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let retry_doc: Value =
            serde_json::from_slice(&to_bytes(retry_ok.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        let retry_pool_id = retry_doc["pool_id"].as_str().unwrap().to_string();

        // Wait for retry pool to complete, then verify retrying a fully completed run returns 409!
        for _ in 0..200 {
            let poll = app
                .clone()
                .oneshot(
                    Request::get(format!(
                        "/v2/platform/microlab/study-sweeps/runs/{retry_pool_id}"
                    ))
                    .header(SESSION_HEADER, &alice.session_handle)
                    .body(Body::empty())
                    .unwrap(),
                )
                .await
                .unwrap();
            let doc: Value =
                serde_json::from_slice(&to_bytes(poll.into_body(), 64 * 1024).await.unwrap())
                    .unwrap();
            if doc["pool"]["status"].as_str() == Some("completed") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let no_retryable = app
            .oneshot(
                Request::post(format!(
                    "/v2/platform/microlab/study-sweeps/runs/{retry_pool_id}/retry"
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .header(SESSION_HEADER, &alice.session_handle)
                .body(Body::from("{}"))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_retryable.status(), StatusCode::CONFLICT);
        let no_retry_json: Value =
            serde_json::from_slice(&to_bytes(no_retryable.into_body(), 8192).await.unwrap())
                .unwrap();
        assert_eq!(
            no_retry_json["code"],
            "microlab_study_sweep_no_retryable_cases"
        );

        worker_handle.abort();
    }
}
