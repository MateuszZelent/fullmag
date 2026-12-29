#![allow(non_snake_case)]
use crate::dispatch;
use crate::fem;
use crate::hysteresis_stability::{
    descend_along_mode, stability_lane_unsupported_reason, test_tangent_stability, FieldEvaluator,
    StabilityReport, StabilityVerdict, TangentSystem,
};
use crate::types::{
    ExecutedRun, LiveStepConsumer, RunError, RunResult, RunStatus, StepAction, StepStats,
    StepUpdate,
};
use fullmag_ir::{
    AdaptiveRefinementIR, BackendPlanIR, ExecutionPlanIR, FieldOrientationIR, FieldScheduleIR,
    FieldWindowIR, HysteresisAngularFamilyIR, MeasurementAxisIR, ProblemIR, RelaxStopIR,
    RelaxationAlgorithmIR, RelaxationControlIR, SettlePipelineIR, SettleStepIR, StageCompletionIR,
    StageStopReason, StudyIR,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const HYSTERESIS_SETTLE_STEP_DT_SECONDS: f64 = 1.0e-13;
const MU0_H_PER_M: f64 = 1.256_637_061_435_917_2e-6;
const HYSTERESIS_ZARR_STORE: &str = "hysteresis.zarr";
const HYSTERESIS_ZARR_M_FIELD: &str = "fields/m";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisPoint {
    pub point_id: usize,
    pub field_value_mT: f64,
    pub m_parallel: f64,
    pub m_oop: f64,
    pub m_ip: f64,
    pub m_avg: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_layer_m_avg: Option<BTreeMap<String, [f64; 3]>>,
    pub status: String,
    pub run_status: String,
    pub settle_status: String,
    pub has_non_converged_steps: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_settle_reason: Option<String>,
    pub warning_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_branch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minor_loop_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_resource_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_vector_resource_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_json_artifact_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_zarr_store_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_storage_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_vector_A_per_m: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_orientation: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measurement_axis: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_display_unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_reversal_field: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reversal_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recoil_start_point_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adaptive_inserted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refinement_reason: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refinement_parent_left_point_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refinement_parent_right_point_id: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_resistance_ohm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_conductance_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_voltage_v: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_current_a: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_tmr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_joule_power_w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_breakdown_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_x_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_y_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_polarity: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_chirality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_radius_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_core_local_energy_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vortex_multi_core_detected: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HysteresisPointQuality {
    run_status: String,
    settle_status: String,
    has_non_converged_steps: bool,
    terminal_settle_reason: Option<String>,
    warning_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisAdaptiveRefinementArtifact {
    pub kind: String,
    pub status: String,
    pub enabled: bool,
    pub source_point_count: usize,
    pub max_passes: u32,
    pub max_insertions_per_pass: u32,
    pub candidates: Vec<HysteresisAdaptiveRefinementCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<HysteresisPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settle_trace: Vec<HysteresisSettleTraceEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisAdaptiveRefinementCandidate {
    pub candidate_id: String,
    pub pass_index: u32,
    pub field_value_mT: f64,
    pub parent_left_point_id: usize,
    pub parent_right_point_id: usize,
    pub parent_left_field_mT: f64,
    pub parent_right_field_mT: f64,
    pub dm_dh_per_mT: f64,
    pub reasons: Vec<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisAngularFamilyArtifact {
    pub kind: String,
    pub family_id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_variant_id: Option<String>,
    pub variants: Vec<HysteresisAngularFamilyVariantArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisAngularFamilyVariantArtifact {
    pub variant_id: String,
    pub label: String,
    pub orientation: serde_json::Value,
    pub measurement_axis: serde_json::Value,
    pub data_status: String,
    pub point_count: usize,
    pub points_resource_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settle_trace_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisElectricalMetrics {
    pub r_min_ohm: f64,
    pub r_max_ohm: f64,
    pub r_p_ref_ohm: f64,
    pub tmr_loop_ratio: f64,
    pub dc_bias_current_a: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub circuit_id: Option<String>,
    pub max_breakdown_ratio: f64,
    pub recorded_point_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisMetrics {
    pub H_c_plus: Option<f64>,
    pub H_c_minus: Option<f64>,
    pub H_c: Option<f64>,
    pub H_eb: Option<f64>,
    pub M_r_plus: Option<f64>,
    pub M_r_minus: Option<f64>,
    pub loop_area: f64,
    pub magnetization_average_weighting: String,
    pub saturation_status: String,
    pub saturation_preparation_field_mT: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metric_statuses: BTreeMap<String, HysteresisMetricStatus>,
    pub loop_closure_summary: HysteresisLoopClosureSummary,
    pub max_differential_susceptibility: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub switching_field_candidates: Vec<HysteresisSwitchingFieldCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub convergence_quality_summary: HysteresisConvergenceQualitySummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electrical_metrics: Option<HysteresisElectricalMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias_field_mT: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias_field_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_field_resolution: Option<HysteresisAutoFieldResolution>,
}

/// Auditable resolution provenance for physics-based automatic hysteresis field schedules.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)]
pub struct HysteresisAutoFieldResolution {
    pub requested: fullmag_ir::AutoFieldScheduleIR,
    pub analytical_estimate: fullmag_plan::hysteresis_auto::HysteresisAutoFieldEstimate,
    pub probe_executed: bool,
    pub probe_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_verified_h_sat_pos_mT: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_verified_h_sat_neg_mT: Option<f64>,
    pub probe_point_count: usize,
    pub resolved_field_min_mT: f64,
    pub resolved_field_max_mT: f64,
    pub resolved_field_step_mT: f64,
    pub synthesized_adaptive_refinement: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_adaptive_min_step_mT: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisMetricStatus {
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisLoopClosureSummary {
    pub status: String,
    pub field_gap_mT: f64,
    pub m_parallel_gap: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisSwitchingFieldCandidate {
    pub field_value_mT: f64,
    pub susceptibility_per_mT: f64,
    pub point_id_before: usize,
    pub point_id_after: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisConvergenceQualitySummary {
    pub status: String,
    pub total_points: usize,
    pub converged_points: usize,
    pub warning_points: usize,
    pub non_converged_points: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisSaturationProbePoint {
    pub probe_index: usize,
    pub field_value_mT: f64,
    pub m_parallel: f64,
    pub m_transverse: f64,
    pub torque: Option<f64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisSaturationResult {
    pub status: String,
    pub reason: String,
    pub direction: i32,
    pub max_probe_field_mT: f64,
    pub preparation_field_mT: Option<f64>,
    pub susceptibility_threshold: f64,
    pub transverse_threshold: f64,
    pub points: Vec<HysteresisSaturationProbePoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisMinorLoop {
    pub loop_id: String,
    pub reversal_field_mT: f64,
    pub return_field_mT: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_branch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reversal_point_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_point_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closure_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closure_error_m_parallel: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recoil_susceptibility: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minor_loop_area: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settle_trace: Vec<HysteresisSettleTraceEntry>,
    pub points: Vec<HysteresisPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HysteresisSettleTraceEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point_id: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_role: Option<String>,
    pub field_value_mT: f64,
    pub step_index: usize,
    /// Local solver step at the end of this attempt, before sweep renumbering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_steps: Option<u64>,
    /// Includes backend setup. Excludes the subsequent point snapshot write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solve_wall_time_ns: Option<u64>,
    pub algorithm_id: String,
    pub method: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metric_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    pub fallback_reason: Option<String>,
    pub retry_attempt: u32,
    pub resolved_timestep_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_parameters: Option<serde_json::Value>,
    pub torque: Option<f64>,
    pub energy: Option<f64>,
}

#[derive(Debug, Clone)]
struct PlannedSettleStep {
    step: SettleStepIR,
    run_condition: PlannedSettleStepCondition,
    fallback_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlannedSettleStepCondition {
    Always,
    OnPreviousNonConverged,
}

#[derive(Debug)]
struct SettledFieldRun {
    executed_run: ExecutedRun,
    trace: Vec<HysteresisSettleTraceEntry>,
}

#[derive(Debug)]
struct HysteresisSaturationProbeRun {
    result: HysteresisSaturationResult,
    final_magnetization: Vec<[f64; 3]>,
    steps: Vec<StepStats>,
    trace: Vec<HysteresisSettleTraceEntry>,
    status: RunStatus,
    execution_provenance: crate::types::ExecutionProvenance,
}

#[derive(Debug, Clone)]
struct HysteresisMajorPointState {
    point: HysteresisPoint,
    magnetization: Vec<[f64; 3]>,
}

#[derive(Debug)]
struct HysteresisMinorLoopRun {
    loops: Vec<HysteresisMinorLoop>,
    steps: Vec<StepStats>,
    status: RunStatus,
    execution_provenance: crate::types::ExecutionProvenance,
}

#[derive(Debug)]
struct HysteresisAngularFamilyVariantRun {
    point_count: usize,
    points_path: String,
    metrics_path: String,
    settle_trace_path: String,
    status: RunStatus,
    steps: Vec<StepStats>,
    execution_provenance: crate::types::ExecutionProvenance,
}

#[derive(Debug)]
struct HysteresisAdaptiveRefinementRun {
    artifact: HysteresisAdaptiveRefinementArtifact,
    steps: Vec<StepStats>,
    status: RunStatus,
    execution_provenance: crate::types::ExecutionProvenance,
}

#[derive(Debug, Clone)]
struct HysteresisAveragingContext {
    weights: Option<Vec<f64>>,
    weighting: String,
}

#[derive(Debug, Clone, Copy)]
struct HysteresisSnapshotDecisionContext {
    point_idx: usize,
    field_value_mT: f64,
    previous_field_value_mT: Option<f64>,
    next_field_value_mT: Option<f64>,
    m_parallel: f64,
    previous_m_parallel: Option<f64>,
    status: RunStatus,
    non_converged: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct HysteresisSnapshotIndexMetadata<'a> {
    branch_id: Option<&'a str>,
    protocol_role: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct HysteresisMagnetizationSnapshot<'a> {
    quantity_id: &'static str,
    snapshot_id: &'a str,
    point_id: usize,
    field_value_mT: f64,
    layout: HysteresisSnapshotLayout,
    values: &'a [[f64; 3]],
}

#[derive(Debug, Deserialize)]
struct HysteresisMagnetizationSnapshotOwned {
    quantity_id: String,
    snapshot_id: String,
    layout: HysteresisSnapshotLayout,
    values: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct HysteresisSnapshotLayout {
    grid_cells: [u32; 3],
}

#[derive(Debug)]
struct HysteresisZarrSampleRef {
    chunk_key: String,
    cell_count: usize,
}

pub(crate) fn run_planned_hysteresis(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    stage_id: Option<&str>,
) -> Result<RunResult, RunError> {
    let stage_asset = crate::types::StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan);
    let dummy_display = || crate::interactive::DisplaySelectionState::default();
    let mut default_on_step = |_| StepAction::Continue;
    run_planned_hysteresis_with_live_preview(
        problem,
        plan,
        stage_asset.as_ref().map(|asset| &asset.identity),
        until_seconds,
        output_dir,
        u64::MAX,
        &dummy_display,
        None,
        true,
        stage_id,
        &mut default_on_step,
    )
}

pub(crate) fn run_planned_hysteresis_with_callback(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    stage_id: Option<&str>,
    fem_mesh_identity: Option<&crate::types::StageFemMeshIdentity>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
) -> Result<RunResult, RunError> {
    let dummy_display = || crate::interactive::DisplaySelectionState::default();
    run_planned_hysteresis_with_live_preview(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        field_every_n,
        &dummy_display,
        None,
        true,
        stage_id,
        on_step,
    )
}

pub(crate) fn run_planned_hysteresis_with_live_preview(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    fem_mesh_identity: Option<&crate::types::StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
) -> Result<RunResult, RunError> {
    run_planned_hysteresis_with_live_cadence(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        &crate::LiveFieldCadence::every_n_steps(field_every_n),
        display_selection,
        interrupt_requested,
        initial_snapshot,
        stage_id,
        on_step,
    )
}

/// As `run_planned_hysteresis_with_live_preview`, but keeps the wall-clock
/// gate of the caller's cadence for every settle step of every point.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_planned_hysteresis_with_live_cadence(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    fem_mesh_identity: Option<&crate::types::StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_cadence: &crate::LiveFieldCadence,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
) -> Result<RunResult, RunError> {
    crate::validate_execution_plan_mechanics_support(plan)?;
    let mut backend_session = HysteresisBackendSession::new();
    backend_session.live_field_min_interval = field_cadence.min_interval();
    let field_every_n = field_cadence.every_n();
    run_planned_hysteresis_with_live_preview_and_session(
        problem,
        plan,
        fem_mesh_identity,
        until_seconds,
        output_dir,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        stage_id,
        on_step,
        &mut backend_session,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_planned_hysteresis_with_live_preview_and_session(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    fem_mesh_identity: Option<&crate::types::StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    backend_session: &mut HysteresisBackendSession,
) -> Result<RunResult, RunError> {
    crate::validate_execution_plan_mechanics_support(plan)?;
    if let Some(planned_supervisor) = plan
        .hysteresis_supervisor()
        .filter(|sup| sup.active)
        .cloned()
    {
        return run_planned_hysteresis_supervised_inner(
            problem,
            plan,
            fem_mesh_identity,
            until_seconds,
            output_dir,
            field_every_n,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            stage_id,
            on_step,
            backend_session,
            planned_supervisor,
            None,
        );
    }
    let mut performance = crate::run_performance_integration::start(problem, plan, output_dir, "hysteresis_numeric_callbacks");
        let result = (|| {
    let (
        field_min_mT,
        field_max_mT,
        field_step_mT,
        field_values_mT,
        direction,
        orientation,
        measurement_axis,
        angular_family,
        initial_protocol,
        initial_state_ref,
        saturation,
        branch_mode,
        settle_pipeline,
        storage,
        field_schedule,
        schedule_refinements,
        adaptive_refinement,
        auto_field_schedule,
        minor_loops,
        record_electrical,
        per_layer_magnetization_flag,
        dc_bias_current,
        circuit_id,
        sampling,
    ) = if let StudyIR::Hysteresis {
        field_min_mT,
        field_max_mT,
        field_step_mT,
        field_values_mT,
        direction,
        orientation,
        measurement_axis,
        angular_family,
        initial_protocol,
        initial_state_ref,
        saturation,
        branch_mode,
        settle_pipeline,
        storage,
        field_schedule,
        schedule_refinements,
        adaptive_refinement,
        auto_field_schedule,
        minor_loops,
        record_electrical,
        per_layer_magnetization,
        dc_bias_current,
        circuit_id,
        sampling,
        ..
    } = &problem.study
    {
        (
            field_min_mT,
            field_max_mT,
            field_step_mT,
            field_values_mT,
            direction,
            orientation,
            measurement_axis,
            angular_family,
            initial_protocol,
            initial_state_ref,
            saturation,
            branch_mode,
            settle_pipeline,
            storage,
            field_schedule,
            schedule_refinements,
            adaptive_refinement,
            auto_field_schedule,
            minor_loops,
            *record_electrical,
            *per_layer_magnetization,
            *dc_bias_current,
            circuit_id.as_deref(),
            sampling,
        )
    } else {
        return Err(RunError {
            message: "Expected Hysteresis study stage".to_string(),
        });
    };
    let _ = per_layer_magnetization_flag;
    if dc_bias_current != 0.0 {
        for planned_step in materialize_settle_steps(settle_pipeline.as_ref()) {
            let control = settle_step_relaxation_control(&planned_step.step)?;
            if relaxation_algorithm_is_direct_minimizer(control.algorithm) {
                return Err(RunError {
                    message: format!(
                        "{}: hysteresis with nonzero dc_bias_current={dc_bias_current:.3e} A forbids conservative direct minimizer '{}'; use damped LLG settle",
                        fullmag_plan::mtj::ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS,
                        control.algorithm.as_str()
                    ),
                });
            }
        }
    }
    let mtj_electrical_active = match &plan.backend_plan {
        BackendPlanIR::FdmMultilayer(ml) => ml.mtj_transport.is_some(),
        BackendPlanIR::Fem(fem) => fem
            .mtj_interfaces
            .as_ref()
            .and_then(|m| m.tunnel_transport.as_ref())
            .is_some(),
        _ => false,
    } && (record_electrical || dc_bias_current != 0.0);
    let sampling_requests_vortex =
        crate::fdm::multilayer::outputs_request_vortex_core(&sampling.outputs)
            || sampling.table_autosave.as_ref().is_some_and(|t| {
                t.quantities
                    .iter()
                    .any(|q| q == "vortex_core" || q.starts_with("vortex_core_"))
            })
            || sampling
                .stage_autosave
                .as_ref()
                .and_then(|s| s.table.as_ref())
                .is_some_and(|t| {
                    t.quantities
                        .iter()
                        .any(|q| q == "vortex_core" || q.starts_with("vortex_core_"))
                });
    let track_vortex_in_hysteresis = sampling_requests_vortex
        || problem
            .problem_meta
            .runtime_metadata
            .contains_key("vortex_diagnostics");
    let hysteresis_vortex_params = if track_vortex_in_hysteresis {
        Some(match &plan.backend_plan {
            BackendPlanIR::FdmMultilayer(ml) => crate::fdm::multilayer::resolve_vortex_tracker_params(
                ml,
                Some(&problem.problem_meta.runtime_metadata),
            ),
            BackendPlanIR::Fdm(_) | BackendPlanIR::Fem(_) => {
                let (target_object_id, config) =
                    crate::fdm::multilayer::resolve_vortex_tracker_config(Some(
                        &problem.problem_meta.runtime_metadata,
                    ));
                crate::fdm::multilayer::ResolvedVortexTrackerParams {
                    target_layer_index: 0,
                    target_object_id,
                    config,
                }
            }
            _ => {
                let (target_object_id, config) =
                    crate::fdm::multilayer::resolve_vortex_tracker_config(Some(
                        &problem.problem_meta.runtime_metadata,
                    ));
                crate::fdm::multilayer::ResolvedVortexTrackerParams {
                    target_layer_index: 0,
                    target_object_id,
                    config,
                }
            }
        })
    } else {
        None
    };
    let resolved_circuit_id: Option<String> = circuit_id.map(str::to_string).or_else(|| match &plan.backend_plan {
        BackendPlanIR::FdmMultilayer(ml) => ml
            .mtj_circuit
            .as_ref()
            .filter(|c| c.id != "__implicit_4t_probe__")
            .map(|c| c.id.clone()),
        BackendPlanIR::Fem(fem) => fem
            .mtj_interfaces
            .as_ref()
            .and_then(|m| m.tunnel_transport.as_ref())
            .and_then(|tr| tr.external_circuit.as_ref())
            .filter(|c| c.id != "__implicit_4t_probe__")
            .map(|c| c.id.clone()),
        _ => None,
    });
    let fem_mesh_generation_id =
        fem_mesh_identity.map(|identity| identity.generation_id().to_string());

    let u_H = hysteresis_field_axis(orientation.as_ref(), *direction);
    let u_meas = hysteresis_measurement_axis(measurement_axis, u_H, plan)?;

    let mut current_m = match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => fdm.initial_magnetization.clone(),
        BackendPlanIR::FdmMultilayer(multilayer) => multilayer
            .layers
            .iter()
            .flat_map(|layer| layer.initial_magnetization.iter().copied())
            .collect(),
        BackendPlanIR::Fem(fem) => fem.initial_magnetization.clone(),
        _ => {
            return Err(RunError {
                message: "Unsupported backend for hysteresis sweep".to_string(),
            });
        }
    };
    if initial_protocol == "checkpoint" {
        let Some(initial_state_ref) = initial_state_ref.as_deref() else {
            return Err(RunError {
                message: "Hysteresis checkpoint start requires initial_state_ref".to_string(),
            });
        };
        current_m = load_hysteresis_checkpoint_magnetization(
            output_dir,
            initial_state_ref,
            current_m.len(),
        )?;
    }
    let family_initial_m = current_m.clone();

    let mut hysteresis_points = Vec::new();
    let mut settle_trace = Vec::new();
    let mut steps_stats = Vec::new();
    let mut global_step_count = 0;
    let mut final_status = RunStatus::Completed;
    let mut final_execution_provenance = crate::types::ExecutionProvenance::default();
    let mut saturation_result: Option<HysteresisSaturationResult> = None;
    let mut stop_after_saturation_probe = false;
    let averaging = hysteresis_averaging_context(&plan.backend_plan);
    let resolved_bias = resolve_hysteresis_bias(problem, &plan.backend_plan);

    let mut effective_field_min_mT = *field_min_mT;
    let mut effective_field_max_mT = *field_max_mT;
    let mut effective_field_step_mT = *field_step_mT;
    let mut effective_adaptive_refinement = adaptive_refinement.clone();
    let mut auto_field_resolution: Option<HysteresisAutoFieldResolution> = None;

    if let Some(auto_cfg) = auto_field_schedule.as_ref() {
        let shared_family_axes: Option<Vec<[f64; 3]>> = angular_family
            .as_ref()
            .filter(|_| auto_cfg.angular_policy == "shared_envelope")
            .map(|family| {
                let mut axes = vec![u_H];
                for variant in &family.variants {
                    axes.push(hysteresis_field_axis(Some(&variant.orientation), None));
                }
                axes
            });
        let auto_run = resolve_hysteresis_auto_field_runtime(
            &plan.backend_plan,
            &fem_mesh_generation_id,
            problem,
            &current_m,
            u_H,
            shared_family_axes.as_deref(),
            resolved_bias.bias_field_mT,
            *field_min_mT,
            *field_max_mT,
            *field_step_mT,
            initial_protocol,
            branch_mode,
            saturation.as_ref(),
            effective_adaptive_refinement.as_ref(),
            auto_cfg,
            settle_pipeline.as_ref(),
            until_seconds,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            on_step,
            &mut performance,
            backend_session,
        )?;
        effective_field_min_mT = Some(auto_run.resolution.resolved_field_min_mT);
        effective_field_max_mT = Some(auto_run.resolution.resolved_field_max_mT);
        effective_field_step_mT = Some(auto_run.resolution.resolved_field_step_mT);
        if effective_adaptive_refinement.is_none() {
            effective_adaptive_refinement = auto_run.synthesized_adaptive_refinement;
        }
        final_status = combine_run_status(final_status, auto_run.status);
        merge_hysteresis_execution_provenance(
            &mut final_execution_provenance,
            &auto_run.execution_provenance,
        );
        append_stage_steps(&mut steps_stats, &mut global_step_count, auto_run.steps);
        settle_trace.extend(auto_run.trace);
        if saturation.is_none() && auto_run.saturation_result.is_some() {
            saturation_result = auto_run.saturation_result;
        }
        auto_field_resolution = Some(auto_run.resolution);
    }

    let sweep_plan = materialize_hysteresis_field_plan(
        effective_field_min_mT,
        effective_field_max_mT,
        effective_field_step_mT,
        field_values_mT.as_deref(),
        field_schedule.as_ref(),
        schedule_refinements.as_deref(),
        branch_mode,
    );
    let sweep_values_mT: Vec<f64> = sweep_plan.iter().map(|entry| entry.field_value_mT).collect();
    let needs_branch_parent_states = minor_loops.is_some()
        || effective_adaptive_refinement
            .as_ref()
            .is_some_and(|policy| policy.enabled);
    let mut major_point_states = needs_branch_parent_states.then(Vec::new);
    let mut preparation_field_mT =
        hysteresis_preparation_field_mT(initial_protocol, saturation.as_ref(), &sweep_values_mT);

    if matches!(
        initial_protocol.as_str(),
        "positive_saturation" | "negative_saturation"
    ) && saturation.is_some()
    {
        let sign = if initial_protocol == "negative_saturation" {
            -1.0
        } else {
            1.0
        };
        let probe_run = run_hysteresis_saturation_probe(
            &plan.backend_plan,
            &fem_mesh_generation_id,
            problem,
            &current_m,
            u_H,
            sign,
            saturation.as_ref().expect("checked saturation is present"),
            settle_pipeline.as_ref(),
            until_seconds,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            on_step,
            &mut performance,
            backend_session,
        )?;
        current_m = probe_run.final_magnetization;
        final_status = probe_run.status;
        merge_hysteresis_execution_provenance(
            &mut final_execution_provenance,
            &probe_run.execution_provenance,
        );
        preparation_field_mT = probe_run.result.preparation_field_mT;
        append_stage_steps(&mut steps_stats, &mut global_step_count, probe_run.steps);
        settle_trace.extend(probe_run.trace);
        stop_after_saturation_probe = saturation_probe_should_stop_stage(
            saturation.as_ref().expect("checked saturation is present"),
            &probe_run.result,
        );
        saturation_result = Some(probe_run.result);
    } else if let Some(preparation_field_mT) = preparation_field_mT {
        let preparation_field_Apm = field_mT_to_h_apm(preparation_field_mT);
        let solve_res = run_settle_at_field_with_session(
            &plan.backend_plan,
            &fem_mesh_generation_id,
            problem,
            &current_m,
            hysteresis_applied_field(
                preparation_field_Apm,
                u_H,
                resolved_bias.bias_h_apm,
            ),
            Some(HysteresisProgressContext {
                point_idx: None,
                field_m_t: preparation_field_mT,
                point_role: "preparation",
                branch_id: None,
            }),
            settle_pipeline.as_ref(),
            until_seconds,
            field_every_n,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            on_step,
            &mut performance,
            backend_session,
        )?;
        final_status = solve_res.executed_run.result.status;
        merge_hysteresis_execution_provenance(
            &mut final_execution_provenance,
            &solve_res.executed_run.provenance,
        );
        append_stage_steps(
            &mut steps_stats,
            &mut global_step_count,
            solve_res.executed_run.result.steps.clone(),
        );
        settle_trace.extend(solve_res.trace);
        current_m = solve_res.executed_run.result.final_magnetization.clone();
    }

    let mut mtj_runtime: Option<HysteresisMtjRuntime> = if mtj_electrical_active {
        match &plan.backend_plan {
            BackendPlanIR::FdmMultilayer(ref multilayer) => Some(HysteresisMtjRuntime::create(
                problem,
                multilayer,
                &current_m,
                settle_pipeline.as_ref(),
                dc_bias_current,
                circuit_id,
                track_vortex_in_hysteresis,
            )?),
            BackendPlanIR::Fem(ref fem_plan) => Some(HysteresisMtjRuntime::create_fem(
                problem,
                fem_plan,
                &current_m,
                settle_pipeline.as_ref(),
                dc_bias_current,
                circuit_id,
                track_vortex_in_hysteresis,
            )?),
            _ => None,
        }
    } else {
        None
    };
    let mut mtj_r_p_ref_ohm = 0.0_f64;

    if !stop_after_saturation_probe {
        for (point_idx, H_mT) in sweep_values_mT.iter().copied().enumerate() {
            let H_Apm = field_mT_to_h_apm(H_mT);
            let H_ext = hysteresis_applied_field(H_Apm, u_H, resolved_bias.bias_h_apm);
            let field_vector_A_per_m = H_ext;
            let planned_entry = sweep_plan.get(point_idx);
            let index_metadata = planned_entry
                .map(|entry| HysteresisSnapshotIndexMetadata {
                    branch_id: Some(entry.branch_id),
                    protocol_role: Some(entry.protocol_role),
                })
                .unwrap_or_else(|| {
                    primary_hysteresis_snapshot_index_metadata(&sweep_values_mT, point_idx)
                });

            let (
                point_status,
                point_trace,
                point_steps,
                point_stats,
                m_avg,
                point_per_layer_m_avg,
                point_mtj_electrical,
                point_vortex_core,
                settled_on_persistent_mtj,
            ) = if let Some(runtime) = mtj_runtime
                .as_mut()
                .filter(|rt| rt.settle_on_session)
            {
                let progress_ctx = HysteresisProgressContext {
                    point_idx: Some(point_idx),
                    field_m_t: H_mT,
                    point_role: index_metadata.protocol_role.unwrap_or("major"),
                    branch_id: index_metadata.branch_id.map(str::to_string),
                };
                let settled = runtime.settle_point(
                    problem,
                    &plan.backend_plan,
                    H_ext,
                    &progress_ctx,
                    until_seconds,
                    interrupt_requested,
                    on_step,
                    &mut performance,
                )?;
                mtj_r_p_ref_ohm = settled.r_p_ref_ohm;
                merge_hysteresis_execution_provenance(
                    &mut final_execution_provenance,
                    &settled.provenance,
                );
                let elec = settled.final_stats.mtj_electrical.clone();
                let vc = settled.final_stats.vortex_core.clone();
                let m_avg_val = [
                    settled.final_stats.mx,
                    settled.final_stats.my,
                    settled.final_stats.mz,
                ];
                (
                    settled.status,
                    settled.trace,
                    settled.steps,
                    settled.final_stats,
                    m_avg_val,
                    Some(settled.per_layer_m_avg),
                    elec,
                    vc,
                    true,
                )
            } else {
                let point_run = run_settle_at_field_with_session_and_vortex(
                    &plan.backend_plan,
                    &fem_mesh_generation_id,
                    problem,
                    &current_m,
                    H_ext,
                    Some(HysteresisProgressContext {
                        point_idx: Some(point_idx),
                        field_m_t: H_mT,
                        point_role: index_metadata.protocol_role.unwrap_or("major"),
                        branch_id: index_metadata.branch_id.map(str::to_string),
                    }),
                    settle_pipeline.as_ref(),
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    initial_snapshot && point_idx == 0,
                    on_step,
                    &mut performance,
                    backend_session,
                    hysteresis_vortex_params.as_ref(),
                )?;
                current_m = point_run.executed_run.result.final_magnetization.clone();
                merge_hysteresis_execution_provenance(
                    &mut final_execution_provenance,
                    &point_run.executed_run.provenance,
                );
                let mut point_stats = point_run
                    .executed_run
                    .result
                    .steps
                    .last()
                    .cloned()
                    .unwrap_or_else(|| StepStats {
                        step: global_step_count,
                        ..StepStats::default()
                    });
                let (elec, vc) = if let Some(runtime) = mtj_runtime.as_mut() {
                    let (e_opt, v_opt, r_p_ref) = runtime.probe_state(&current_m, H_ext)?;
                    mtj_r_p_ref_ohm = r_p_ref;
                    point_stats.mtj_electrical = e_opt.clone();
                    point_stats.vortex_core = v_opt.clone();
                    (e_opt, v_opt)
                } else {
                    (None, point_stats.vortex_core.clone())
                };
                let m_avg_val = average_hysteresis_magnetization(&current_m, &averaging);
                let per_layer = compute_per_layer_m_avg(
                    &plan.backend_plan,
                    &current_m,
                    averaging.weights.as_deref(),
                );
                (
                    point_run.executed_run.result.status,
                    point_run.trace,
                    point_run.executed_run.result.steps,
                    point_stats,
                    m_avg_val,
                    per_layer,
                    elec,
                    vc,
                    false,
                )
            };

            final_status = point_status;
            let point_non_converged = point_trace
                .iter()
                .any(|entry| entry.status == "non_converged");
            let point_quality = hysteresis_point_quality(point_status, &point_trace);
            settle_trace.extend(point_trace);

            let m_parallel = hysteresis_project_m_parallel(m_avg, u_meas);
            let (m_oop, m_ip) = hysteresis_oop_ip_components(m_avg, hysteresis_sample_normal());

            append_stage_steps(&mut steps_stats, &mut global_step_count, point_steps);

            let snapshot_context = HysteresisSnapshotDecisionContext {
                point_idx,
                field_value_mT: H_mT,
                previous_field_value_mT: point_idx
                    .checked_sub(1)
                    .and_then(|idx| sweep_values_mT.get(idx).copied()),
                next_field_value_mT: sweep_values_mT.get(point_idx + 1).copied(),
                m_parallel,
                previous_m_parallel: hysteresis_points
                    .last()
                    .map(|point: &HysteresisPoint| point.m_parallel),
                status: point_status,
                non_converged: point_non_converged,
            };
            let snapshot_id =
                if should_store_hysteresis_snapshot(storage.as_ref(), snapshot_context) {
                    Some(format!("hysteresis_point_{:03}", point_idx + 1))
                } else {
                    None
                };
            if settled_on_persistent_mtj
                && (snapshot_id.is_some()
                    || needs_branch_parent_states
                    || field_every_n != u64::MAX)
            {
                if let Some(runtime) = mtj_runtime.as_ref() {
                    current_m = runtime.session.copy_final_m()?;
                }
            }
            if let Some(snapshot_id) = snapshot_id.as_deref() {
                write_hysteresis_magnetization_snapshot(
                    output_dir,
                    snapshot_id,
                    point_idx,
                    H_mT,
                    hysteresis_magnetization_grid(plan, &current_m),
                    &current_m,
                    &averaging.weighting,
                    averaging.weights.as_deref(),
                    storage
                        .as_ref()
                        .map(|policy| policy.magnetization.as_str())
                        .unwrap_or("unspecified"),
                    index_metadata,
                )?;
            }

            let elec_ref = point_mtj_electrical.as_ref();
            let vc_ref = point_vortex_core.as_ref();
            let point = HysteresisPoint {
                point_id: point_idx,
                field_value_mT: H_mT,
                m_parallel,
                m_oop,
                m_ip,
                m_avg,
                per_layer_m_avg: point_per_layer_m_avg,
                status: point_quality.run_status.clone(),
                run_status: point_quality.run_status,
                settle_status: point_quality.settle_status,
                has_non_converged_steps: point_quality.has_non_converged_steps,
                terminal_settle_reason: point_quality.terminal_settle_reason,
                warning_count: point_quality.warning_count,
                snapshot_id,
                protocol_role: planned_entry.map(|entry| entry.protocol_role.to_string()),
                segment_id: planned_entry.map(|entry| entry.segment_id.clone()),
                loop_id: planned_entry.map(|entry| entry.loop_id.clone()),
                branch_id: planned_entry.map(|entry| entry.branch_id.to_string()),
                branch_ids: planned_entry.and_then(|entry| entry.branch_ids.clone()),
                branch_index: planned_entry.map(|entry| entry.branch_index),
                parent_branch_id: None,
                minor_loop_id: None,
                snapshot_resource_ref: None,
                snapshot_vector_resource_ref: None,
                snapshot_json_artifact_ref: None,
                snapshot_zarr_store_ref: None,
                snapshot_storage_format: None,
                field_vector_A_per_m: Some(field_vector_A_per_m),
                field_orientation: Some(hysteresis_point_field_orientation_value(
                    orientation.as_ref(),
                    u_H,
                )),
                measurement_axis: Some(hysteresis_point_measurement_axis_value(measurement_axis)),
                field_display_unit: Some("mT".to_string()),
                is_reversal_field: None,
                reversal_index: None,
                recoil_start_point_id: None,
                adaptive_inserted: None,
                refinement_reason: None,
                refinement_parent_left_point_id: None,
                refinement_parent_right_point_id: None,
                mtj_resistance_ohm: elec_ref.map(|e| e.mtj_resistance_ohm),
                mtj_conductance_s: elec_ref.map(|e| e.mtj_conductance_s),
                mtj_voltage_v: elec_ref.map(|e| e.mtj_voltage_v),
                mtj_current_a: elec_ref.map(|e| e.mtj_current_a),
                mtj_tmr: elec_ref.map(|e| e.mtj_tmr_ratio),
                mtj_joule_power_w: elec_ref.map(|e| e.mtj_joule_power_w),
                mtj_breakdown_ratio: elec_ref.map(|e| e.mtj_breakdown_ratio),
                vortex_core_x_m: vc_ref.map(|v| v.x_m),
                vortex_core_y_m: vc_ref.map(|v| v.y_m),
                vortex_core_polarity: vc_ref.map(|v| v.polarity),
                vortex_core_chirality: vc_ref.map(|v| v.chirality),
                vortex_core_radius_m: vc_ref.map(|v| v.core_radius_m),
                vortex_core_local_energy_j: vc_ref.map(|v| v.core_local_energy_j),
                vortex_multi_core_detected: vc_ref.map(|v| v.multi_core_detected),
            };
            if let Some(states) = major_point_states.as_mut() {
                states.push(HysteresisMajorPointState {
                    point: point.clone(),
                    magnetization: current_m.clone(),
                });
            }
            hysteresis_points.push(point);

            let mut partial_metrics = calculate_metrics_with_saturation_result(
                &hysteresis_points,
                initial_protocol,
                saturation.as_ref(),
                preparation_field_mT,
                &averaging.weighting,
                saturation_result.as_ref(),
            );
            attach_hysteresis_electrical_metrics(
                &mut partial_metrics,
                &hysteresis_points,
                mtj_r_p_ref_ohm,
                dc_bias_current,
                resolved_circuit_id.as_deref(),
            );
            attach_hysteresis_bias_provenance(&mut partial_metrics, resolved_bias);
            partial_metrics.auto_field_resolution = auto_field_resolution.clone();
            write_hysteresis_progress_artifacts(
                output_dir,
                &hysteresis_points,
                &partial_metrics,
                &settle_trace,
                effective_adaptive_refinement.as_ref(),
                stage_id,
            )?;

            let published_step = steps_stats
                .last()
                .map(|step| step.step)
                .unwrap_or(global_step_count);
            (*on_step)(StepUpdate {
                coupled_checkpoint: None,
                stats: StepStats {
                    step: published_step,
                    magnetization_source_step: Some(published_step),
                    magnetization_source_revision: Some(published_step),
                    mx: m_avg[0],
                    my: m_avg[1],
                    mz: m_avg[2],
                    e_total: point_stats.e_total,
                    ..point_stats
                },
                grid: hysteresis_magnetization_grid(plan, &current_m),
                fem_mesh_generation_id: fem_mesh_generation_id.clone(),
                magnetization: if field_every_n == u64::MAX {
                    None
                } else {
                    Some(current_m.iter().flat_map(|v| v.iter().copied()).collect())
                },
                preview_field: None,
                cached_preview_fields: None,
                hysteresis_field_m_t: Some(H_mT),
                hysteresis_point_index: Some(point_idx as u32),
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: true,
                terminal_field_snapshot: false,
                finished: point_idx == sweep_values_mT.len() - 1,
                magnetization_carrier: None,
            });
        }
        if let Some(runtime) = mtj_runtime.as_ref().filter(|rt| rt.settle_on_session) {
            current_m = runtime.session.copy_final_m()?;
        }
    }

    let mut metrics = calculate_metrics_with_saturation_result(
        &hysteresis_points,
        initial_protocol,
        saturation.as_ref(),
        preparation_field_mT,
        &averaging.weighting,
        saturation_result.as_ref(),
    );
    attach_hysteresis_electrical_metrics(
        &mut metrics,
        &hysteresis_points,
        mtj_r_p_ref_ohm,
        dc_bias_current,
        resolved_circuit_id.as_deref(),
    );
    attach_hysteresis_bias_provenance(&mut metrics, resolved_bias);
    metrics.auto_field_resolution = auto_field_resolution.clone();

    annotate_hysteresis_points_for_artifact(&mut hysteresis_points, stage_id);
    if let Some(states) = major_point_states.as_mut() {
        for state in states {
            if let Some(annotated) = hysteresis_points
                .iter()
                .find(|point| point.point_id == state.point.point_id)
            {
                state.point = annotated.clone();
            }
        }
    }

    write_hysteresis_progress_artifacts(
        output_dir,
        &hysteresis_points,
        &metrics,
        &settle_trace,
        effective_adaptive_refinement.as_ref(),
        stage_id,
    )?;
    let mut angular_family_variant_runs: Vec<(String, HysteresisAngularFamilyVariantRun)> =
        Vec::new();
    if !stop_after_saturation_probe {
        if let Some(family) = angular_family.as_ref() {
            let active_variant_id =
                active_hysteresis_angular_variant_id(family, orientation.as_ref());
            for variant in &family.variants {
                if active_variant_id
                    .as_deref()
                    .is_some_and(|active_id| active_id == variant.variant_id)
                {
                    continue;
                }
                let variant_sweep_values: Vec<f64> = if let Some(auto_cfg) = auto_field_schedule
                    .as_ref()
                    .filter(|cfg| cfg.angular_policy == "per_variant")
                {
                    let variant_axis = hysteresis_field_axis(Some(&variant.orientation), None);
                    let variant_auto = resolve_hysteresis_auto_field_runtime(
                        &plan.backend_plan,
                        &fem_mesh_generation_id,
                        problem,
                        &family_initial_m,
                        variant_axis,
                        None,
                        resolved_bias.bias_field_mT,
                        *field_min_mT,
                        *field_max_mT,
                        *field_step_mT,
                        initial_protocol,
                        branch_mode,
                        saturation.as_ref(),
                        effective_adaptive_refinement.as_ref(),
                        auto_cfg,
                        settle_pipeline.as_ref(),
                        until_seconds,
                        display_selection,
                        interrupt_requested,
                        false,
                        on_step,
                        &mut performance,
                        backend_session,
                    )?;
                    final_status = combine_run_status(final_status, variant_auto.status);
                    merge_hysteresis_execution_provenance(
                        &mut final_execution_provenance,
                        &variant_auto.execution_provenance,
                    );
                    append_stage_steps(
                        &mut steps_stats,
                        &mut global_step_count,
                        variant_auto.steps,
                    );
                    materialize_hysteresis_field_plan(
                        Some(variant_auto.resolution.resolved_field_min_mT),
                        Some(variant_auto.resolution.resolved_field_max_mT),
                        Some(variant_auto.resolution.resolved_field_step_mT),
                        None,
                        None,
                        schedule_refinements.as_deref(),
                        branch_mode,
                    )
                    .into_iter()
                    .map(|entry| entry.field_value_mT)
                    .collect()
                } else {
                    sweep_values_mT.clone()
                };
                let variant_run = run_hysteresis_angular_family_variant(
                    variant,
                    plan,
                    &fem_mesh_generation_id,
                    problem,
                    output_dir,
                    &family_initial_m,
                    &variant_sweep_values,
                    measurement_axis,
                    storage.as_ref(),
                    settle_pipeline.as_ref(),
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    stage_id,
                    on_step,
                    &mut performance,
                    backend_session,
                )?;
                final_status = combine_run_status(final_status, variant_run.status);
                merge_hysteresis_execution_provenance(
                    &mut final_execution_provenance,
                    &variant_run.execution_provenance,
                );
                append_stage_steps(
                    &mut steps_stats,
                    &mut global_step_count,
                    variant_run.steps.clone(),
                );
                angular_family_variant_runs.push((variant.variant_id.clone(), variant_run));
            }
        }
    }

    if !stop_after_saturation_probe {
        if let (Some(policy), Some(states)) = (
            effective_adaptive_refinement.as_ref(),
            major_point_states.as_deref(),
        ) {
            let adaptive_run = run_hysteresis_adaptive_refinement(
                policy,
                states,
                plan,
                &fem_mesh_generation_id,
                problem,
                output_dir,
                u_H,
                u_meas,
                &averaging,
                storage.as_ref(),
                settle_pipeline.as_ref(),
                until_seconds,
                field_every_n,
                display_selection,
                interrupt_requested,
                stage_id,
                on_step,
                &mut performance,
                backend_session,
            )?;
            final_status = combine_run_status(final_status, adaptive_run.status);
            merge_hysteresis_execution_provenance(
                &mut final_execution_provenance,
                &adaptive_run.execution_provenance,
            );
            if policy.include_in_metrics {
                let metric_points = hysteresis_points_with_adaptive_refinement(
                    &hysteresis_points,
                    &adaptive_run.artifact.points,
                );
                metrics = calculate_metrics_with_saturation_result(
                    &metric_points,
                    initial_protocol,
                    saturation.as_ref(),
                    preparation_field_mT,
                    &averaging.weighting,
                    saturation_result.as_ref(),
                );
                attach_hysteresis_electrical_metrics(
                    &mut metrics,
                    &metric_points,
                    mtj_r_p_ref_ohm,
                    dc_bias_current,
                    resolved_circuit_id.as_deref(),
                );
                attach_hysteresis_bias_provenance(&mut metrics, resolved_bias);
                metrics.auto_field_resolution = auto_field_resolution.clone();
                write_hysteresis_json_artifact(output_dir, "hysteresis_metrics.json", &metrics)?;
            }
            append_stage_steps(&mut steps_stats, &mut global_step_count, adaptive_run.steps);
            write_hysteresis_json_artifact(
                output_dir,
                "hysteresis_adaptive_refinement.json",
                &adaptive_run.artifact,
            )?;
        }
    }

    if !stop_after_saturation_probe {
        if let Some(minor_loops) = minor_loops.as_deref() {
            let artifact = if let Some(states) = major_point_states.as_deref() {
                let minor_run = run_hysteresis_minor_loops(
                    minor_loops,
                    states,
                    &plan,
                    &fem_mesh_generation_id,
                    problem,
                    output_dir,
                    u_H,
                    u_meas,
                    &averaging,
                    storage.as_ref(),
                    settle_pipeline.as_ref(),
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    stage_id,
                    on_step,
                    &mut performance,
                    backend_session,
                )?;
                final_status = combine_run_status(final_status, minor_run.status);
                merge_hysteresis_execution_provenance(
                    &mut final_execution_provenance,
                    &minor_run.execution_provenance,
                );
                append_stage_steps(&mut steps_stats, &mut global_step_count, minor_run.steps);
                minor_run.loops
            } else {
                build_hysteresis_minor_loops(minor_loops, &hysteresis_points, stage_id)
            };
            if let Ok(json) = serde_json::to_string_pretty(&artifact) {
                fs::write(output_dir.join("hysteresis_minor_loops.json"), json).ok();
            }
        }
    }
    if let Some(saturation_result) = saturation_result {
        if let Ok(json) = serde_json::to_string_pretty(&saturation_result) {
            fs::write(output_dir.join("hysteresis_saturation.json"), json).ok();
        }
    }
    if let Some(family) = angular_family.as_ref() {
        let artifact = build_hysteresis_angular_family_artifact(
            family,
            orientation.as_ref(),
            measurement_axis,
            &hysteresis_points,
            &angular_family_variant_runs,
            stage_id,
        );
        write_hysteresis_json_artifact(output_dir, "hysteresis_angular_family.json", &artifact)?;
    }

    if (record_electrical || track_vortex_in_hysteresis) && !hysteresis_points.is_empty() {
        write_hysteresis_electrical_observables_zarr(output_dir, &hysteresis_points)?;
    }

    finalize_hysteresis_execution_provenance(problem, &mut final_execution_provenance)?;
    write_hysteresis_json_artifact(
        output_dir,
        "hysteresis_execution_provenance.json",
        &final_execution_provenance,
    )?;

    if mtj_electrical_active {
        let mut hysteresis_executed = ExecutedRun {
            result: RunResult {
                status: final_status,
                steps: steps_stats.clone(),
                final_magnetization: current_m.clone(),
                completion: None,
            },
            initial_magnetization: family_initial_m,
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: final_execution_provenance.clone(),
        };
        crate::attach_plan_integrator_resolution(&mut hysteresis_executed, plan);
        crate::physics_graph_execution::attach_executed_module_ids(
            problem,
            &mut hysteresis_executed,
        )?;
        crate::artifacts::write_artifacts(
            output_dir,
            problem,
            plan,
            &hysteresis_executed,
            None,
        )
        .map_err(|error| RunError {
            message: format!("Failed to write MTJ hysteresis metadata artifacts: {error}"),
        })?;
    }

    Ok(RunResult {
        status: final_status,
        steps: steps_stats,
        final_magnetization: current_m,
        completion: None,
    })
        })();
        crate::run_performance_integration::finish(&mut performance, &result);
        result
}

// ---------------------------------------------------------------------------
// Online Supervised Hysteresis Execution Engine
// ---------------------------------------------------------------------------

struct SupervisedCandidateOutcome {
    status: RunStatus,
    trace: Vec<HysteresisSettleTraceEntry>,
    steps: Vec<StepStats>,
    final_stats: StepStats,
    m_avg: [f64; 3],
    per_layer_m_avg: Option<BTreeMap<String, [f64; 3]>>,
    mtj_electrical: Option<fullmag_quantities::step_data::MtjElectricalObservablesRow>,
    vortex_core: Option<fullmag_quantities::step_data::VortexCoreObservablesRow>,
    provenance: crate::types::ExecutionProvenance,
    non_converged: bool,
    converged_step_1: bool,
    stop_stage_requested: bool,
    used_device_resident: bool,
}

#[derive(Debug, Clone)]
struct SupervisedAcceptedMeta {
    snapshot: crate::hysteresis_supervisor::PointEnergySnapshot,
    point_id: usize,
    probed_or_not_locked: bool,
    settle_trace_start: usize,
    steps_stats_start: usize,
    global_step_count_start: u64,
    snapshot_rel_path: Option<PathBuf>,
}

fn remove_trailing_zarr_csv_row_for_snapshot(
    csv_path: &Path,
    snapshot_id: &str,
) -> Result<Option<(String, Option<usize>, usize)>, RunError> {
    if !csv_path.exists() {
        return Ok(None);
    }
    let contents = fs::read_to_string(csv_path).map_err(|error| RunError {
        message: format!(
            "Failed to read hysteresis Zarr index '{}' during rollback: {error}",
            csv_path.display()
        ),
    })?;
    let mut lines = contents.lines();
    let Some(header) = lines.next() else {
        return Ok(None);
    };
    let mut rows: Vec<&str> = lines.filter(|line| !line.trim().is_empty()).collect();
    let Some(last_row) = rows.last().copied() else {
        return Ok(None);
    };
    let cols: Vec<&str> = last_row.split(',').collect();
    if cols.get(1).copied() != Some(snapshot_id) {
        return Ok(None);
    }
    let chunk_key = cols.get(5).copied().unwrap_or("").to_string();
    let cell_count = cols.get(8).and_then(|val| val.parse::<usize>().ok());
    rows.pop();
    let remaining_count = rows.len();
    let mut updated = String::with_capacity(contents.len());
    updated.push_str(header);
    updated.push('\n');
    for row in rows {
        updated.push_str(row);
        updated.push('\n');
    }
    fs::write(csv_path, updated).map_err(|error| RunError {
        message: format!(
            "Failed to rewrite hysteresis Zarr index '{}' during rollback: {error}",
            csv_path.display()
        ),
    })?;
    Ok(Some((chunk_key, cell_count, remaining_count)))
}

fn remove_rolled_back_hysteresis_snapshot(
    output_dir: &Path,
    snapshot_rel_path: &Path,
) -> Result<(), RunError> {
    let full_path = output_dir.join(snapshot_rel_path);
    if full_path.is_dir() {
        match fs::remove_dir_all(&full_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(RunError {
                    message: format!(
                        "Failed to remove rolled-back hysteresis snapshot directory '{}': {error}",
                        full_path.display()
                    ),
                });
            }
        }
    } else if full_path.exists() {
        match fs::remove_file(&full_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(RunError {
                    message: format!(
                        "Failed to remove rolled-back hysteresis snapshot file '{}': {error}",
                        full_path.display()
                    ),
                });
            }
        }
    }

    if let Some(snapshot_id) = snapshot_rel_path.file_name().and_then(|name| name.to_str()) {
        let store_dir = output_dir.join(HYSTERESIS_ZARR_STORE);
        let field_dir = store_dir.join(HYSTERESIS_ZARR_M_FIELD);
        if let Some((chunk_key, cell_count, remaining_count)) =
            remove_trailing_zarr_csv_row_for_snapshot(&field_dir.join("samples.csv"), snapshot_id)?
        {
            if !chunk_key.is_empty() {
                let chunk_path = field_dir.join(&chunk_key);
                match fs::remove_file(&chunk_path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(RunError {
                            message: format!(
                                "Failed to remove rolled-back hysteresis Zarr chunk '{}': {error}",
                                chunk_path.display()
                            ),
                        });
                    }
                }
            }
            if let Some(cells) = cell_count {
                write_hysteresis_zarray_metadata(&field_dir, remaining_count, cells)?;
            }
        }
        let _ =
            remove_trailing_zarr_csv_row_for_snapshot(&store_dir.join("points.csv"), snapshot_id)?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn pop_last_accepted_point(
    history: &mut crate::hysteresis_supervisor::SupervisorRingHistory<SupervisedAcceptedMeta>,
    hysteresis_points: &mut Vec<HysteresisPoint>,
    major_point_states: &mut Option<Vec<HysteresisMajorPointState>>,
    settle_trace: &mut Vec<HysteresisSettleTraceEntry>,
    steps_stats: &mut Vec<StepStats>,
    global_step_count: &mut u64,
    branch_accepted_points: &mut u32,
    recorder: &mut crate::hysteresis_supervisor::HysteresisSupervisorRecorder,
    output_dir: &Path,
) -> Result<Option<SupervisedAcceptedMeta>, RunError> {
    if *branch_accepted_points == 0 {
        return Ok(None);
    }
    let Some((_, popped)) = history.pop_latest() else {
        return Ok(None);
    };
    debug_assert_eq!(
        hysteresis_points.last().map(|p| p.point_id),
        Some(popped.point_id)
    );
    hysteresis_points.pop();
    if let Some(states) = major_point_states.as_mut() {
        states.pop();
    }
    settle_trace.truncate(popped.settle_trace_start);
    steps_stats.truncate(popped.steps_stats_start);
    *global_step_count = popped.global_step_count_start;
    *branch_accepted_points = branch_accepted_points.saturating_sub(1);
    recorder.summary.accepted_points = recorder.summary.accepted_points.saturating_sub(1);
    if let Some(rel_path) = popped.snapshot_rel_path.as_deref() {
        remove_rolled_back_hysteresis_snapshot(output_dir, rel_path)?;
    }
    Ok(Some(popped))
}

fn clean_hysteresis_output_dir_for_restart(output_dir: &Path) -> Result<(), RunError> {
    for dir_name in ["hysteresis_snapshots", HYSTERESIS_ZARR_STORE] {
        let dir_path = output_dir.join(dir_name);
        if dir_path.exists() {
            match fs::remove_dir_all(&dir_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(RunError {
                        message: format!(
                            "Failed to clean stale restart directory '{}': {error}",
                            dir_path.display()
                        ),
                    });
                }
            }
        }
    }
    for file_name in [
        "hysteresis_points.json",
        "hysteresis_settle_trace.json",
        "hysteresis_metrics.json",
        "hysteresis_adaptive_refinement.json",
    ] {
        let file_path = output_dir.join(file_name);
        if file_path.exists() {
            match fs::remove_file(&file_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(RunError {
                        message: format!(
                            "Failed to clean stale restart artifact '{}': {error}",
                            file_path.display()
                        ),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Outcome of a saddle probe that found no lower state. `None`: no stability test ran.
fn unescaped_probe_outcome(verdict: Option<StabilityVerdict>) -> &'static str {
    match verdict {
        Some(StabilityVerdict::Minimum) => "minimum_certified",
        Some(StabilityVerdict::Saddle) => "saddle_not_escaped",
        Some(StabilityVerdict::Marginal) => "stability_marginal",
        Some(StabilityVerdict::Undetermined) => "stability_undetermined",
        None => "no_escape_found",
    }
}

fn record_stability_metrics(
    metrics: &mut crate::hysteresis_supervisor::HysteresisSupervisorEventMetrics,
    report: &StabilityReport,
) {
    metrics.lambda_min_apm = Some(report.lambda_min_apm);
    metrics.lambda_residual_apm = Some(report.residual_apm);
    metrics.lambda_tolerance_apm = Some(report.tolerance_apm);
    metrics.hessian_applications = Some(report.hessian_applications);
    metrics.stability_verdict = Some(report.verdict.as_str().to_string());
}

fn saddle_probe_needs_torque_escalation(
    outcome: &SupervisedCandidateOutcome,
    torque_tol_apm: Option<f64>,
) -> bool {
    outcome.non_converged
        || torque_tol_apm.is_some_and(|tol| {
            tol.is_finite()
                && tol > 0.0
                && outcome.final_stats.max_torque_Apm.is_finite()
                && outcome.final_stats.max_torque_Apm > tol
        })
}

fn primary_pipeline_torque_tolerance_apm(pipeline: Option<&SettlePipelineIR>) -> Option<f64> {
    let steps = materialize_settle_steps(pipeline);
    steps.first().and_then(|planned| match &planned.step {
        SettleStepIR::Relax {
            torque_tolerance, ..
        } => Some(*torque_tolerance),
        SettleStepIR::Minimize {
            torque_tolerance, ..
        } => Some(*torque_tolerance),
        SettleStepIR::DynamicsSettle { .. } => None,
    })
}

fn cfl_safe_overdamped_escalation_dt_s(backend_plan: &BackendPlanIR, base_dt_s: f64) -> f64 {
    let BackendPlanIR::Fdm(fdm) = backend_plan else {
        return base_dt_s;
    };
    if fdm.interfacial_dmi.is_some()
        || fdm.bulk_dmi.is_some()
        || fdm.rotated_interfacial_dmi.is_some()
        || fdm.material.a_field.is_some()
        || fdm.material.ms_field.is_some()
    {
        return base_dt_s;
    }
    let ms = fdm.material.saturation_magnetisation;
    let gamma = fdm.gyromagnetic_ratio;
    if !ms.is_finite() || ms <= 0.0 || !gamma.is_finite() || gamma <= 0.0 {
        return base_dt_s;
    }
    let mu0 = crate::MU0;
    let h_ex_max = if fdm.enable_exchange && fdm.material.exchange_stiffness > 0.0 {
        let mut inv_dx2_sum = 0.0_f64;
        for axis in 0..3 {
            if fdm.grid.cells[axis] > 1 {
                let d = fdm.cell_size[axis];
                if d.is_finite() && d > 0.0 {
                    inv_dx2_sum += 4.0 / (d * d);
                }
            }
        }
        (2.0 * fdm.material.exchange_stiffness / (mu0 * ms)) * inv_dx2_sum
    } else {
        0.0
    };
    let ku1_max = fdm
        .material
        .ku1_field
        .as_ref()
        .map(|f| f.iter().copied().map(f64::abs).fold(0.0_f64, f64::max))
        .unwrap_or_else(|| fdm.material.uniaxial_anisotropy_ku1.map(f64::abs).unwrap_or(0.0));
    let h_ani_max = (2.0 * ku1_max / (mu0 * ms))
        + fdm
            .material
            .cubic_anisotropy_kc1
            .map(|k| 4.0 * k.abs() / (mu0 * ms))
            .unwrap_or(0.0);
    // Conservative field bound: exchange + Ms (demag) + anisotropy + 250 mT external headroom.
    let h_max = h_ex_max + ms + h_ani_max + 2.0e5;
    // Pure-damping max rate for alpha = 0.5: gamma * alpha / (1 + alpha^2) = 0.4 * gamma.
    let lambda_max = 0.4 * gamma * h_max;
    if !lambda_max.is_finite() || lambda_max <= 0.0 {
        return base_dt_s;
    }
    // Explicit Heun stability limit is 2 / lambda_max; use a conservative 15% margin (0.30 / lambda_max),
    // capped at 1.0 ps so overdamped escalation stays fast without sacrificing numerical stability.
    let dt_safe = (0.30 / lambda_max).min(1.0e-12);
    if dt_safe > base_dt_s {
        dt_safe
    } else {
        base_dt_s
    }
}

fn primary_pipeline_base_limits(
    backend_plan: &BackendPlanIR,
    pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
) -> (Option<f64>, u64, f64, Option<f64>) {
    let steps = materialize_settle_steps(pipeline);
    if let Some(first) = steps.first() {
        let torque_tol = match &first.step {
            SettleStepIR::Relax {
                torque_tolerance, ..
            }
            | SettleStepIR::Minimize {
                torque_tolerance, ..
            } => Some(*torque_tolerance),
            SettleStepIR::DynamicsSettle { .. } => None,
        };
        let max_steps = settle_step_max_steps(&first.step) as u64;
        let resolved_dt = resolved_settle_timestep(backend_plan, &first.step, None);
        let dt = if settle_step_timestep_s(&first.step).is_none() {
            cfl_safe_overdamped_escalation_dt_s(backend_plan, resolved_dt)
        } else {
            resolved_dt
        };
        let max_time = settle_step_max_physical_time_s(&first.step)
            .or_else(|| settle_step_max_pseudotime_s(&first.step))
            .or_else(|| (until_seconds.is_finite() && until_seconds > 0.0).then_some(until_seconds));
        (torque_tol, max_steps.max(1_000), dt, max_time)
    } else {
        let dt = match backend_plan {
            BackendPlanIR::Fdm(fdm) => fdm.fixed_timestep.unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
            BackendPlanIR::FdmMultilayer(ml) => {
                ml.fixed_timestep.unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS)
            }
            BackendPlanIR::Fem(fem) => fem.fixed_timestep.unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
            _ => HYSTERESIS_SETTLE_STEP_DT_SECONDS,
        };
        let dt = cfl_safe_overdamped_escalation_dt_s(backend_plan, dt);
        (
            Some(1.0),
            10_000,
            dt,
            (until_seconds.is_finite() && until_seconds > 0.0).then_some(until_seconds),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn build_supervised_branch_specs(
    sweep_plan: &[PlannedHysteresisFieldPoint],
    field_min_mT: Option<f64>,
    field_max_mT: Option<f64>,
    field_step_mT: Option<f64>,
    field_values_mT: Option<&[f64]>,
    field_schedule: Option<&FieldScheduleIR>,
    schedule_refinements: Option<&[FieldWindowIR]>,
    minor_loops: Option<&[fullmag_ir::MinorLoopIR]>,
    branch_mode: &str,
    adaptive: &fullmag_ir::AdaptiveFieldStepIR,
) -> Vec<crate::hysteresis_supervisor::AdaptiveBranchSpec> {
    use crate::hysteresis_supervisor::AdaptiveBranchSpec;

    let windows = schedule_refinements.unwrap_or(&[]);
    let fixed_mode = field_values_mT.is_some() || (!adaptive.enable_shrink && !adaptive.enable_grow);

    if fixed_mode {
        // Partition `sweep_plan` into contiguous segments by `(branch_index, segment_id)`.
        let mut specs = Vec::new();
        let mut idx = 0usize;
        while idx < sweep_plan.len() {
            let head = &sweep_plan[idx];
            let mut end = idx + 1;
            while end < sweep_plan.len()
                && sweep_plan[end].branch_index == head.branch_index
                && sweep_plan[end].segment_id == head.segment_id
            {
                end += 1;
            }
            let slice = &sweep_plan[idx..end];
            let fields: Vec<f64> = slice.iter().map(|p| p.field_value_mT).collect();
            let start_mT = fields.first().copied().unwrap_or(0.0);
            let end_mT = fields.last().copied().unwrap_or(start_mT);
            let direction = if end_mT >= start_mT { 1.0 } else { -1.0 };
            let nominal_step = fields
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .find(|d| *d > 1.0e-9)
                .or(field_step_mT.map(f64::abs))
                .unwrap_or(5.0);
            let (min_step, max_step) = AdaptiveBranchSpec::resolve_step_bounds(adaptive, nominal_step);
            specs.push(AdaptiveBranchSpec {
                start_mT,
                end_mT,
                direction,
                nominal_step_mT: nominal_step,
                min_step_mT: min_step,
                max_step_mT: max_step,
                protocol_role: head.protocol_role,
                branch_id: head.branch_id,
                branch_ids_start: head.branch_ids.clone(),
                branch_index: head.branch_index,
                segment_id: head.segment_id.clone(),
                loop_id: head.loop_id.clone(),
                skip_duplicate_start: false,
                pinned_fields_mT: vec![end_mT],
                dense_windows: Vec::new(),
                fixed_fields_mT: Some(fields),
                nominal_point_count: slice.len(),
            });
            idx = end;
        }
        return specs;
    }

    let make_leg = |start_mT: f64,
                    end_mT: f64,
                    nominal_step_mT: f64,
                    protocol_role: &'static str,
                    branch_id: &'static str,
                    branch_ids_start: Option<Vec<String>>,
                    branch_index: u32,
                    segment_id: String,
                    loop_id: String,
                    skip_duplicate_start: bool| {
        let direction = if end_mT >= start_mT { 1.0 } else { -1.0 };
        let step_abs = nominal_step_mT.abs().max(1.0e-4);
        let (min_step_mT, max_step_mT) =
            AdaptiveBranchSpec::resolve_step_bounds(adaptive, step_abs);
        let pinned_fields_mT = AdaptiveBranchSpec::collect_pinned_fields(
            start_mT,
            end_mT,
            direction,
            &adaptive.preserve_exact_fields_mT,
            windows,
            minor_loops,
        );
        let nominal_pts = apply_dense_field_windows(
            materialize_field_segment(start_mT, end_mT, step_abs * direction),
            windows,
        )
        .len();
        let nominal_point_count = if skip_duplicate_start {
            nominal_pts.saturating_sub(1)
        } else {
            nominal_pts
        };
        AdaptiveBranchSpec {
            start_mT,
            end_mT,
            direction,
            nominal_step_mT: step_abs,
            min_step_mT,
            max_step_mT,
            protocol_role,
            branch_id,
            branch_ids_start,
            branch_index,
            segment_id,
            loop_id,
            skip_duplicate_start,
            pinned_fields_mT,
            dense_windows: windows.to_vec(),
            fixed_fields_mT: None,
            nominal_point_count,
        }
    };

    if let Some(schedule) = field_schedule {
        let mut specs = Vec::new();
        let mut prev_end: Option<f64> = None;
        for (seg_idx, segment) in schedule.segments.iter().enumerate() {
            let dir = if segment.stop >= segment.start { 1 } else { -1 };
            let role = branch_role_for_direction(dir);
            let bid = branch_id_for_direction(dir);
            let skip_dup = match segment.endpoint_policy.as_str() {
                "skip_start" => true,
                "include_both" => false,
                _ => prev_end.is_some_and(|p| same_field_value(p, segment.start)),
            };
            let seg_id = if segment.segment_id.trim().is_empty() {
                format!("{role}_{seg_idx}")
            } else {
                segment.segment_id.clone()
            };
            specs.push(make_leg(
                segment.start,
                segment.stop,
                segment.step,
                role,
                bid,
                None,
                seg_idx as u32,
                seg_id,
                "major_loop_0".to_string(),
                skip_dup,
            ));
            prev_end = Some(segment.stop);
        }
        return specs;
    }

    let min = field_min_mT.unwrap_or(-100.0);
    let max = field_max_mT.unwrap_or(100.0);
    let step = field_step_mT.unwrap_or(5.0).abs().max(1.0e-4);

    match branch_mode {
        "virgin_curve" => vec![make_leg(
            0.0,
            max,
            step,
            "virgin",
            "virgin",
            None,
            0,
            "virgin_0".to_string(),
            "virgin".to_string(),
            false,
        )],
        "virgin_then_major_loop" => vec![
            make_leg(
                0.0,
                max,
                step,
                "virgin",
                "virgin",
                None,
                0,
                "virgin_0".to_string(),
                "virgin".to_string(),
                false,
            ),
            make_leg(
                max,
                min,
                step,
                "major_descending",
                "descending",
                Some(vec!["descending".to_string(), "virgin".to_string()]),
                1,
                "major_descending_0".to_string(),
                "major_loop_0".to_string(),
                true,
            ),
            make_leg(
                min,
                max,
                step,
                "major_ascending",
                "ascending",
                Some(vec!["ascending".to_string(), "descending".to_string()]),
                2,
                "major_ascending_0".to_string(),
                "major_loop_0".to_string(),
                true,
            ),
        ],
        "major_loop" | "major_with_minor_loops" => vec![
            make_leg(
                max,
                min,
                step,
                "major_descending",
                "descending",
                None,
                0,
                "major_descending_0".to_string(),
                "major_loop_0".to_string(),
                false,
            ),
            make_leg(
                min,
                max,
                step,
                "major_ascending",
                "ascending",
                Some(vec!["ascending".to_string(), "descending".to_string()]),
                1,
                "major_ascending_0".to_string(),
                "major_loop_0".to_string(),
                true,
            ),
        ],
        _ => {
            let dir = if max >= min { 1 } else { -1 };
            let role = branch_role_for_direction(dir);
            let bid = branch_id_for_direction(dir);
            vec![make_leg(
                min,
                max,
                step,
                role,
                bid,
                None,
                0,
                format!("{role}_0"),
                "major_loop_0".to_string(),
                false,
            )]
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_supervised_point_settle(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    cpu_m: &mut Vec<[f64; 3]>,
    device_state_synced: &mut bool,
    H_ext: [f64; 3],
    progress: &HysteresisProgressContext,
    pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    averaging: &HysteresisAveragingContext,
    intercept_stop_stage: bool,
    thermal_zero_override: Option<(f64, u64)>,
) -> Result<SupervisedCandidateOutcome, RunError> {
    let steps = materialize_settle_steps(pipeline);
    let mut accumulated_steps = Vec::new();
    let mut final_status = RunStatus::Completed;
    let mut final_provenance = crate::types::ExecutionProvenance::default();
    let mut trace = Vec::new();
    let mut previous_non_converged = false;
    let mut pending_fallback_reason: Option<String> = None;
    let mut stop_stage_requested = false;
    let mut used_device_resident = false;

    let pipeline_common_alpha: Option<f64> = {
        let mut common_bits: Option<u64> = None;
        let mut mismatch = false;
        for planned_step in &steps {
            let alpha_opt = match &planned_step.step {
                SettleStepIR::Relax { alpha, .. } => Some(*alpha),
                SettleStepIR::DynamicsSettle { damping, .. } => Some(*damping),
                SettleStepIR::Minimize { .. } => None,
            };
            if let Some(alpha) = alpha_opt.filter(|v| v.is_finite() && *v > 0.0) {
                let bits = alpha.to_bits();
                if let Some(prev) = common_bits {
                    if prev != bits {
                        mismatch = true;
                        break;
                    }
                } else {
                    common_bits = Some(bits);
                }
            }
        }
        if mismatch {
            None
        } else {
            common_bits.map(f64::from_bits)
        }
    };

    for (settle_idx, planned_step) in steps.into_iter().enumerate() {
        if planned_step.run_condition == PlannedSettleStepCondition::OnPreviousNonConverged
            && !previous_non_converged
        {
            continue;
        }
        let step = planned_step.step;
        if !settle_step_applies_to_context(&step, progress) {
            trace.push(settle_trace_entry(
                progress.point_idx,
                Some(progress.point_role),
                progress.field_m_t,
                settle_idx,
                &step,
                "skipped".to_string(),
                Some(format!("applies_to_not_matching_{}", progress.point_role)),
                0,
                Some(resolved_settle_timestep(backend_plan, &step, None)),
                None,
                None,
            ));
            continue;
        }
        let fallback_reason = planned_step.fallback_reason.clone().or_else(|| {
            if previous_non_converged {
                pending_fallback_reason.take()
            } else {
                None
            }
        });
        let control = settle_step_relaxation_control(&step)?;
        let mut retry_attempt = 0u32;
        let mut retry_timestep_override = None;
        let mut last_fallback_reason = fallback_reason;

        let executed_run = loop {
            let step_until_seconds =
                settle_step_until_seconds(&step, until_seconds, retry_timestep_override);
            let resolved_timestep =
                resolved_settle_timestep(backend_plan, &step, retry_timestep_override);
            let timestep_override =
                retry_timestep_override.or_else(|| settle_step_timestep_s(&step));
            let step_alpha_override = match &step {
                SettleStepIR::Relax { alpha, .. } => {
                    Some(*alpha).filter(|v| v.is_finite() && *v > 0.0)
                }
                SettleStepIR::DynamicsSettle { damping, .. } => {
                    Some(*damping).filter(|v| v.is_finite() && *v > 0.0)
                }
                SettleStepIR::Minimize { .. } => pipeline_common_alpha,
            };
            let solve_start = std::time::Instant::now();
            let options = SupervisorStepOptions {
                device_resident_no_download: true,
                use_device_state: *device_state_synced
                    && backend_session.has_active_persistent_device_backend(backend_plan),
                thermal_override: thermal_zero_override,
                integrator_override: None,
                disable_relaxation_for_heun_dynamics: false,
            };
            let exec_res = execute_settle_step_at_field_with_options(
                backend_plan,
                fem_mesh_generation_id,
                problem,
                cpu_m,
                H_ext,
                control.clone(),
                step_until_seconds,
                timestep_override,
                step_alpha_override,
                u64::MAX,
                display_selection,
                interrupt_requested,
                false,
                Some((progress.point_idx, progress.field_m_t, settle_idx, &step)),
                on_step,
                performance,
                backend_session,
                terminal_vortex,
                options,
            );
            let mut executed_run = match exec_res {
                Ok(run) => run,
                Err(err) => {
                    let is_minimizer_line_search_failure =
                        matches!(step, SettleStepIR::Minimize { .. })
                            && (err.message.contains("Armijo line search")
                                || err.message.contains("line search")
                                || err.message.contains("direct-minimizer"));
                    let policy = settle_step_on_non_convergence(&step);
                    let recoverable = is_minimizer_line_search_failure
                        && (policy == "run_next_algorithm"
                            || policy == "continue_with_warning"
                            || intercept_stop_stage);
                    if !recoverable {
                        return Err(err);
                    }
                    let solve_wall_time_ns = solve_start.elapsed().as_nanos() as u64;
                    let mut entry = settle_trace_entry(
                        progress.point_idx,
                        Some(progress.point_role),
                        progress.field_m_t,
                        settle_idx,
                        &step,
                        "non_converged".to_string(),
                        Some(err.message),
                        retry_attempt,
                        Some(resolved_timestep),
                        None,
                        accumulated_steps.last(),
                    );
                    entry.solve_wall_time_ns = Some(solve_wall_time_ns);
                    trace.push(entry);
                    break ExecutedRun {
                        result: RunResult {
                            status: RunStatus::Completed,
                            steps: Vec::new(),
                            final_magnetization: Vec::new(),
                            completion: Some(StageCompletionIR {
                                status: "non_converged".to_string(),
                                converged: false,
                                reason: Some(StageStopReason::BackendError),
                                metric: None,
                                metric_name: None,
                                metric_value: None,
                                threshold: None,
                            }),
                        },
                        initial_magnetization: Vec::new(),
                        field_snapshots: Vec::new(),
                        field_snapshot_count: 0,
                        auxiliary_artifacts: Vec::new(),
                        provenance: crate::types::ExecutionProvenance::default(),
                    };
                }
            };
            let solve_wall_time_ns = solve_start.elapsed().as_nanos() as u64;
            // Under supervised execution, direct-minimizer NumericalStagnation
            // at zero-gradient stationary states (exact equilibrium or symmetric
            // saddle with max_torque <= torque_tolerance) must not abort the
            // sweep on RunStatus::Failed: treat already-stationary states as
            // converged (so Detectors 4 and 5 operate cleanly) and genuine
            // high-torque stagnation as recoverable non_converged (so Detector 2
            // escalates in-place to overdamped LLG).
            if let SettleStepIR::Minimize {
                torque_tolerance, ..
            } = &step
            {
                let is_stagnation = executed_run
                    .result
                    .completion
                    .as_ref()
                    .is_some_and(|c| {
                        c.metric == Some(fullmag_ir::StageMetricKind::NumericalStagnation)
                    });
                if executed_run.result.status == RunStatus::Failed && is_stagnation {
                    let terminal_torque = executed_run
                        .result
                        .steps
                        .last()
                        .map(|s| s.max_torque_Apm);
                    executed_run.result.status = RunStatus::Completed;
                    if let Some(torque) = terminal_torque
                        .filter(|t| t.is_finite() && *t <= *torque_tolerance)
                    {
                        executed_run.result.completion = Some(StageCompletionIR {
                            status: "completed".to_string(),
                            converged: true,
                            reason: Some(StageStopReason::Torque),
                            metric: Some(fullmag_ir::StageMetricKind::MaxTorqueApm),
                            metric_name: Some("max_torque_Apm".to_string()),
                            metric_value: Some(torque),
                            threshold: Some(*torque_tolerance),
                        });
                    } else {
                        executed_run.result.completion = Some(StageCompletionIR {
                            status: "non_converged".to_string(),
                            converged: false,
                            reason: Some(StageStopReason::BackendError),
                            metric: Some(fullmag_ir::StageMetricKind::NumericalStagnation),
                            metric_name: Some("numerical_stagnation".to_string()),
                            metric_value: Some(1.0),
                            threshold: Some(0.0),
                        });
                    }
                }
            }
            if executed_run
                .result
                .steps
                .iter()
                .any(|stats| stats.step > 0 || stats.rhs_evals > 0)
            {
                let context = crate::physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_backend_plan(
                    problem,
                    backend_plan,
                )?;
                if relaxation_algorithm_is_direct_minimizer(control.algorithm) {
                    context.observe_energy_evaluation(&mut executed_run.provenance);
                } else {
                    context.observe_workflow(&mut executed_run.provenance);
                }
            }
            merge_hysteresis_execution_provenance(&mut final_provenance, &executed_run.provenance);
            let settle_status = settle_status_for_step(&step, &executed_run.result);
            let mut entry = settle_trace_entry(
                progress.point_idx,
                Some(progress.point_role),
                progress.field_m_t,
                settle_idx,
                &step,
                settle_status.to_string(),
                last_fallback_reason.clone(),
                retry_attempt,
                Some(resolved_timestep),
                executed_run.result.completion.as_ref(),
                executed_run.result.steps.last(),
            );
            entry.solve_wall_time_ns = Some(solve_wall_time_ns);
            trace.push(entry);

            if !executed_run.result.final_magnetization.is_empty() {
                *cpu_m = executed_run.result.final_magnetization.clone();
                *device_state_synced =
                    backend_session.has_active_persistent_device_backend(backend_plan);
                used_device_resident = false;
            } else {
                *device_state_synced =
                    backend_session.has_active_persistent_device_backend(backend_plan);
                used_device_resident = *device_state_synced;
            }

            if settle_status != "non_converged"
                || settle_step_on_non_convergence(&step) != "retry_with_smaller_dt"
                || retry_attempt >= settle_step_retry_max_attempts(&step)
            {
                break executed_run;
            }
            retry_attempt += 1;
            retry_timestep_override =
                Some(resolved_timestep * settle_step_retry_timestep_scale(&step)?);
            last_fallback_reason = Some("retry_with_smaller_dt".to_string());
        };

        accumulated_steps.extend(executed_run.result.steps.clone());
        final_status = executed_run.result.status;
        if final_status != RunStatus::Completed {
            break;
        }
        let settle_st = settle_status_for_step(&step, &executed_run.result);
        previous_non_converged = settle_st == "non_converged";
        if previous_non_converged {
            match settle_step_on_non_convergence(&step) {
                "continue_with_warning" | "retry_with_smaller_dt" => break,
                "run_next_algorithm" => {
                    pending_fallback_reason = Some("previous_step_non_converged".to_string());
                }
                "stop_stage" => {
                    if intercept_stop_stage {
                        stop_stage_requested = true;
                        break;
                    }
                    return Err(RunError {
                        message: format!(
                            "Hysteresis settle step {} did not converge and requested stop_stage",
                            settle_idx
                        ),
                    });
                }
                other => {
                    return Err(RunError {
                        message: format!(
                            "Unsupported hysteresis on_non_convergence policy '{}'",
                            other
                        ),
                    });
                }
            }
        }
    }

    let final_stats = accumulated_steps.last().cloned().unwrap_or_default();
    let m_avg = if used_device_resident {
        [final_stats.mx, final_stats.my, final_stats.mz]
    } else {
        average_hysteresis_magnetization(cpu_m, averaging)
    };
    let per_layer_m_avg = if used_device_resident {
        None
    } else {
        compute_per_layer_m_avg(backend_plan, cpu_m, averaging.weights.as_deref())
    };
    let non_converged = previous_non_converged
        || trace.last().is_some_and(|e| e.status == "non_converged");
    let converged_step_1 = !non_converged
        && trace
            .iter()
            .filter(|e| e.status != "skipped")
            .all(|e| {
                e.status != "non_converged"
                    && e.retry_attempt == 0
                    && e.fallback_reason.is_none()
            });
    let vortex_core = final_stats.vortex_core.clone();

    Ok(SupervisedCandidateOutcome {
        status: final_status,
        trace,
        steps: accumulated_steps,
        final_stats,
        m_avg,
        per_layer_m_avg,
        mtj_electrical: None,
        vortex_core,
        provenance: final_provenance,
        non_converged,
        converged_step_1,
        stop_stage_requested,
        used_device_resident,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_supervised_escalation_step(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    cpu_m: &mut Vec<[f64; 3]>,
    device_state_synced: &mut bool,
    H_ext: [f64; 3],
    progress: &HysteresisProgressContext,
    level: crate::hysteresis_supervisor::EscalationLevel,
    base_torque_tol: Option<f64>,
    base_max_steps: u64,
    base_dt_s: f64,
    base_max_time_s: Option<f64>,
    until_seconds: f64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    averaging: &HysteresisAveragingContext,
    thermal_zero_override: Option<(f64, u64)>,
) -> Result<SupervisedCandidateOutcome, RunError> {
    let (control, alpha, dt, step_ir) = level
        .build_override(base_torque_tol, base_max_steps, base_dt_s, base_max_time_s)
        .ok_or_else(|| RunError {
            message: "Invalid supervisor escalation level".to_string(),
        })?;
    let _ = until_seconds;
    let step_until = settle_step_until_seconds(&step_ir, 0.0, Some(dt));
    let solve_start = std::time::Instant::now();
    let options = SupervisorStepOptions {
        device_resident_no_download: true,
        use_device_state: *device_state_synced
            && backend_session.has_active_persistent_device_backend(backend_plan),
        thermal_override: thermal_zero_override,
        integrator_override: None,
        disable_relaxation_for_heun_dynamics: false,
    };
    let mut executed = execute_settle_step_at_field_with_options(
        backend_plan,
        fem_mesh_generation_id,
        problem,
        cpu_m,
        H_ext,
        control,
        step_until,
        Some(dt),
        Some(alpha),
        u64::MAX,
        display_selection,
        interrupt_requested,
        false,
        Some((progress.point_idx, progress.field_m_t, 99, &step_ir)),
        on_step,
        performance,
        backend_session,
        terminal_vortex,
        options,
    )?;
    let solve_wall_time_ns = solve_start.elapsed().as_nanos() as u64;
    if executed
        .result
        .steps
        .iter()
        .any(|stats| stats.step > 0 || stats.rhs_evals > 0)
    {
        let context = crate::physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_backend_plan(
            problem,
            backend_plan,
        )?;
        context.observe_workflow(&mut executed.provenance);
    }
    let settle_st = settle_status_for_step(&step_ir, &executed.result);
    let mut entry = settle_trace_entry(
        progress.point_idx,
        Some(progress.point_role),
        progress.field_m_t,
        0,
        &step_ir,
        settle_st.to_string(),
        Some(format!("supervisor_escalation:{}", level.label())),
        0,
        Some(dt),
        executed.result.completion.as_ref(),
        executed.result.steps.last(),
    );
    entry.solve_wall_time_ns = Some(solve_wall_time_ns);
    let used_device_resident = if !executed.result.final_magnetization.is_empty() {
        *cpu_m = executed.result.final_magnetization.clone();
        *device_state_synced = backend_session.has_active_persistent_device_backend(backend_plan);
        false
    } else {
        *device_state_synced = backend_session.has_active_persistent_device_backend(backend_plan);
        *device_state_synced
    };
    let final_stats = executed.result.steps.last().cloned().unwrap_or_default();
    let m_avg = if used_device_resident {
        [final_stats.mx, final_stats.my, final_stats.mz]
    } else {
        average_hysteresis_magnetization(cpu_m, averaging)
    };
    let per_layer_m_avg = if used_device_resident {
        None
    } else {
        compute_per_layer_m_avg(backend_plan, cpu_m, averaging.weights.as_deref())
    };
    let vortex_core = final_stats.vortex_core.clone();
    Ok(SupervisedCandidateOutcome {
        status: executed.result.status,
        trace: vec![entry],
        steps: executed.result.steps,
        final_stats,
        m_avg,
        per_layer_m_avg,
        mtj_electrical: None,
        vortex_core,
        provenance: executed.provenance,
        non_converged: settle_st == "non_converged",
        converged_step_1: false,
        stop_stage_requested: false,
        used_device_resident,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_supervised_thermal_kick_and_quench(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    cpu_m: &mut Vec<[f64; 3]>,
    device_state_synced: &mut bool,
    H_ext: [f64; 3],
    progress: &HysteresisProgressContext,
    kick: &fullmag_ir::ThermalKickPolicyIR,
    kick_seed: u64,
    pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    averaging: &HysteresisAveragingContext,
    allow_quench_escalation: bool,
) -> Result<SupervisedCandidateOutcome, RunError> {
    // 1. Run short fixed-step Heun thermal kick at T = kick.temperature_K in-place (0 rebuilds!).
    let dummy_control = RelaxationControlIR {
        algorithm: RelaxationAlgorithmIR::LlgOverdamped,
        stop: RelaxStopIR {
            torque_tolerance_apm: None,
            energy_tolerance_j: None,
            max_steps: None,
            max_relaxation_time_s: Some(kick.duration_s),
        },
    };
    let kick_options = SupervisorStepOptions {
        device_resident_no_download: true,
        use_device_state: *device_state_synced
            && backend_session.has_active_persistent_device_backend(backend_plan),
        thermal_override: Some((kick.temperature_K, kick_seed)),
        integrator_override: Some(fullmag_ir::IntegratorChoice::Heun),
        disable_relaxation_for_heun_dynamics: true,
    };
    let kick_res = execute_settle_step_at_field_with_options(
        backend_plan,
        fem_mesh_generation_id,
        problem,
        cpu_m,
        H_ext,
        dummy_control,
        kick.duration_s,
        Some(kick.timestep_s),
        None,
        u64::MAX,
        display_selection,
        interrupt_requested,
        false,
        None,
        on_step,
        performance,
        backend_session,
        None,
        kick_options,
    );
    // 2. Immediately disable thermal noise in-place (T = 0, seed = 0) unconditionally,
    //    even if the kick step failed, so persistent GPU/CPU sessions never leak T > 0.
    let reset_res = backend_session.supervisor_set_thermal(backend_plan, 0.0, 0);
    let kick_run = kick_res?;
    reset_res?;
    if !kick_run.result.final_magnetization.is_empty() {
        *cpu_m = kick_run.result.final_magnetization;
    }
    *device_state_synced = backend_session.has_active_persistent_device_backend(backend_plan);

    // 3. Deterministic T=0 quench back to local equilibrium.
    let mut quench = execute_supervised_point_settle(
        backend_plan,
        fem_mesh_generation_id,
        problem,
        cpu_m,
        device_state_synced,
        H_ext,
        progress,
        pipeline,
        until_seconds,
        display_selection,
        interrupt_requested,
        on_step,
        performance,
        backend_session,
        terminal_vortex,
        averaging,
        allow_quench_escalation,
        Some((0.0, 0)),
    )?;
    merge_hysteresis_execution_provenance(&mut quench.provenance, &kick_run.provenance);
    if allow_quench_escalation {
        let (base_tol, base_max_steps, base_dt, base_max_time) =
            primary_pipeline_base_limits(backend_plan, pipeline, until_seconds);
        for level in [
            crate::hysteresis_supervisor::EscalationLevel::LlgAlpha05,
            crate::hysteresis_supervisor::EscalationLevel::LlgAlpha01HalfDt,
        ] {
            if !saddle_probe_needs_torque_escalation(&quench, base_tol) {
                break;
            }
            let esc = execute_supervised_escalation_step(
                backend_plan,
                fem_mesh_generation_id,
                problem,
                cpu_m,
                device_state_synced,
                H_ext,
                progress,
                level,
                base_tol,
                base_max_steps,
                base_dt,
                base_max_time,
                until_seconds,
                display_selection,
                interrupt_requested,
                on_step,
                performance,
                backend_session,
                terminal_vortex,
                averaging,
                Some((0.0, 0)),
            )?;
            merge_hysteresis_execution_provenance(&mut quench.provenance, &esc.provenance);
            quench.trace.extend(esc.trace);
            quench.steps.extend(esc.steps);
            quench.final_stats = esc.final_stats;
            quench.m_avg = esc.m_avg;
            quench.per_layer_m_avg = esc.per_layer_m_avg;
            quench.vortex_core = esc.vortex_core;
            quench.non_converged = esc.non_converged;
            quench.used_device_resident = esc.used_device_resident;
            quench.status = combine_run_status(quench.status, esc.status);
        }
    }
    Ok(quench)
}

#[allow(clippy::too_many_arguments)]
fn execute_supervised_isothermal_dwell(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    cpu_m: &mut Vec<[f64; 3]>,
    device_state_synced: &mut bool,
    H_ext: [f64; 3],
    progress: &HysteresisProgressContext,
    iso: &fullmag_ir::IsothermalPolicyIR,
    branch_index: u32,
    attempt_counter: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    averaging: &HysteresisAveragingContext,
) -> Result<SupervisedCandidateOutcome, RunError> {
    use crate::hysteresis_supervisor::derive_supervisor_seed;

    let dummy_control = RelaxationControlIR {
        algorithm: RelaxationAlgorithmIR::LlgOverdamped,
        stop: RelaxStopIR {
            torque_tolerance_apm: None,
            energy_tolerance_j: None,
            max_steps: None,
            max_relaxation_time_s: Some(iso.dwell_time_s),
        },
    };
    let mut all_steps = Vec::new();
    let mut provenance = crate::types::ExecutionProvenance::default();
    let mut status = RunStatus::Completed;
    let mut used_device_resident = false;
    let solve_start = std::time::Instant::now();

    let t_therm = (iso.dwell_time_s - iso.average_window_s).max(0.0);
    if t_therm > 0.5 * iso.timestep_s {
        let therm_seed = derive_supervisor_seed(
            iso.seed,
            branch_index,
            attempt_counter.saturating_mul(32),
            progress.field_m_t,
        );
        let opts = SupervisorStepOptions {
            device_resident_no_download: true,
            use_device_state: *device_state_synced
                && backend_session.has_active_persistent_device_backend(backend_plan),
            thermal_override: Some((iso.temperature_K, therm_seed)),
            integrator_override: Some(fullmag_ir::IntegratorChoice::Heun),
            disable_relaxation_for_heun_dynamics: true,
        };
        let run = execute_settle_step_at_field_with_options(
            backend_plan,
            fem_mesh_generation_id,
            problem,
            cpu_m,
            H_ext,
            dummy_control.clone(),
            t_therm,
            Some(iso.timestep_s),
            None,
            u64::MAX,
            display_selection,
            interrupt_requested,
            false,
            None,
            on_step,
            performance,
            backend_session,
            None,
            opts,
        )?;
        status = combine_run_status(status, run.result.status);
        merge_hysteresis_execution_provenance(&mut provenance, &run.provenance);
        if !run.result.final_magnetization.is_empty() {
            *cpu_m = run.result.final_magnetization;
        }
        *device_state_synced = backend_session.has_active_persistent_device_backend(backend_plan);
        all_steps.extend(run.result.steps);
        if status != RunStatus::Completed {
            let last_stats = all_steps.last().cloned().unwrap_or_default();
            let m_avg = [last_stats.mx, last_stats.my, last_stats.mz];
            return Ok(SupervisedCandidateOutcome {
                status,
                trace: Vec::new(),
                steps: all_steps,
                final_stats: last_stats,
                m_avg,
                per_layer_m_avg: None,
                mtj_electrical: None,
                vortex_core: None,
                provenance,
                non_converged: false,
                converged_step_1: false,
                stop_stage_requested: false,
                used_device_resident: *device_state_synced,
            });
        }
    }

    let total_avg_steps = (iso.average_window_s / iso.timestep_s).round().max(1.0) as usize;
    let n_chunks = total_avg_steps.clamp(1, 10);
    let chunk_duration = iso.average_window_s / (n_chunks as f64);
    let mut m_sum = [0.0_f64; 3];
    let mut e_ex_sum = 0.0_f64;
    let mut e_demag_sum = 0.0_f64;
    let mut e_ani_sum = 0.0_f64;
    let mut e_dmi_sum = 0.0_f64;
    let mut e_ext_sum = 0.0_f64;
    let mut e_tot_sum = 0.0_f64;
    let mut sample_count = 0usize;
    let mut last_stats = StepStats::default();

    for chunk_idx in 0..n_chunks {
        let chunk_seed = derive_supervisor_seed(
            iso.seed,
            branch_index,
            attempt_counter
                .saturating_mul(32)
                .saturating_add(1 + chunk_idx as u64),
            progress.field_m_t,
        );
        let is_last = chunk_idx + 1 == n_chunks;
        let opts = SupervisorStepOptions {
            device_resident_no_download: true,
            use_device_state: *device_state_synced
                && backend_session.has_active_persistent_device_backend(backend_plan),
            thermal_override: Some((iso.temperature_K, chunk_seed)),
            integrator_override: Some(fullmag_ir::IntegratorChoice::Heun),
            disable_relaxation_for_heun_dynamics: true,
        };
        let run = execute_settle_step_at_field_with_options(
            backend_plan,
            fem_mesh_generation_id,
            problem,
            cpu_m,
            H_ext,
            dummy_control.clone(),
            chunk_duration,
            Some(iso.timestep_s),
            None,
            u64::MAX,
            display_selection,
            interrupt_requested,
            false,
            None,
            on_step,
            performance,
            backend_session,
            if is_last { terminal_vortex } else { None },
            opts,
        )?;
        status = combine_run_status(status, run.result.status);
        merge_hysteresis_execution_provenance(&mut provenance, &run.provenance);
        used_device_resident = if !run.result.final_magnetization.is_empty() {
            *cpu_m = run.result.final_magnetization;
            *device_state_synced =
                backend_session.has_active_persistent_device_backend(backend_plan);
            false
        } else {
            *device_state_synced =
                backend_session.has_active_persistent_device_backend(backend_plan);
            *device_state_synced
        };
        if let Some(st) = run.result.steps.last() {
            let chunk_m = if used_device_resident {
                [st.mx, st.my, st.mz]
            } else {
                average_hysteresis_magnetization(cpu_m, averaging)
            };
            m_sum[0] += chunk_m[0];
            m_sum[1] += chunk_m[1];
            m_sum[2] += chunk_m[2];
            e_ex_sum += st.e_ex;
            e_demag_sum += st.e_demag;
            e_ani_sum += st.e_ani;
            e_dmi_sum += st.e_dmi;
            e_ext_sum += st.e_ext;
            e_tot_sum += st.e_total;
            sample_count += 1;
            last_stats = st.clone();
        }
        all_steps.extend(run.result.steps);
        if status != RunStatus::Completed {
            break;
        }
    }

    if sample_count > 0 {
        let inv = 1.0 / (sample_count as f64);
        last_stats.mx = m_sum[0] * inv;
        last_stats.my = m_sum[1] * inv;
        last_stats.mz = m_sum[2] * inv;
        last_stats.e_ex = e_ex_sum * inv;
        last_stats.e_demag = e_demag_sum * inv;
        last_stats.e_ani = e_ani_sum * inv;
        last_stats.e_dmi = e_dmi_sum * inv;
        last_stats.e_ext = e_ext_sum * inv;
        last_stats.e_total = e_tot_sum * inv;
    }
    let m_avg = [last_stats.mx, last_stats.my, last_stats.mz];
    let per_layer_m_avg = if used_device_resident {
        None
    } else {
        compute_per_layer_m_avg(backend_plan, cpu_m, averaging.weights.as_deref())
    };
    let trace_entry = HysteresisSettleTraceEntry {
        point_id: progress.point_idx,
        protocol_role: Some(progress.point_role.to_string()),
        field_value_mT: progress.field_m_t,
        step_index: 0,
        solver_steps: Some(all_steps.len() as u64),
        solve_wall_time_ns: Some(solve_start.elapsed().as_nanos() as u64),
        algorithm_id: "heun_isothermal_dwell".to_string(),
        method: "heun_isothermal_dwell".to_string(),
        status: if status == RunStatus::Completed {
            "converged".to_string()
        } else {
            run_status_debug(status)
        },
        stop_reason: Some("max_physical_time".to_string()),
        metric_name: None,
        metric_value: None,
        threshold: None,
        fallback_reason: None,
        retry_attempt: 0,
        resolved_timestep_s: Some(iso.timestep_s),
        resolved_parameters: Some(serde_json::json!({
            "temperature_K": iso.temperature_K,
            "dwell_time_s": iso.dwell_time_s,
            "average_window_s": iso.average_window_s,
            "samples": sample_count,
        })),
        torque: Some(last_stats.max_torque_Apm),
        energy: Some(last_stats.e_total),
    };
    let vortex_core = last_stats.vortex_core.clone();
    Ok(SupervisedCandidateOutcome {
        status,
        trace: vec![trace_entry],
        steps: all_steps,
        final_stats: last_stats,
        m_avg,
        per_layer_m_avg,
        mtj_electrical: None,
        vortex_core,
        provenance,
        non_converged: false,
        converged_step_1: true,
        stop_stage_requested: false,
        used_device_resident,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_supervised_branch(
    spec: crate::hysteresis_supervisor::AdaptiveBranchSpec,
    planned_sup: &fullmag_ir::PlannedHysteresisSupervisorIR,
    recorder: &mut crate::hysteresis_supervisor::HysteresisSupervisorRecorder,
    plan: &ExecutionPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    output_dir: &Path,
    u_H: [f64; 3],
    u_meas: [f64; 3],
    resolved_bias: ResolvedHysteresisBias,
    averaging: &HysteresisAveragingContext,
    total_moment_am2: f64,
    orientation: Option<&FieldOrientationIR>,
    measurement_axis: &MeasurementAxisIR,
    initial_protocol: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    preparation_field_mT: Option<f64>,
    saturation_result: Option<&HysteresisSaturationResult>,
    auto_field_resolution: Option<&HysteresisAutoFieldResolution>,
    storage: Option<&fullmag_ir::HysteresisStorageIR>,
    settle_pipeline: Option<&SettlePipelineIR>,
    effective_adaptive_refinement: Option<&AdaptiveRefinementIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    hysteresis_vortex_params: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    mtj_runtime: &mut Option<HysteresisMtjRuntime>,
    mtj_r_p_ref_ohm: &mut f64,
    dc_bias_current: f64,
    resolved_circuit_id: Option<&str>,
    per_layer_magnetization_flag: bool,
    needs_branch_parent_states: bool,
    variant_index: Option<u32>,
    minor_loop_index: Option<u32>,
    write_progress_artifacts: bool,
    current_m: &mut Vec<[f64; 3]>,
    device_state_synced: &mut bool,
    hysteresis_points: &mut Vec<HysteresisPoint>,
    settle_trace: &mut Vec<HysteresisSettleTraceEntry>,
    steps_stats: &mut Vec<StepStats>,
    global_step_count: &mut u64,
    major_point_states: &mut Option<Vec<HysteresisMajorPointState>>,
    final_status: &mut RunStatus,
    final_execution_provenance: &mut crate::types::ExecutionProvenance,
    last_accepted_snapshot: &mut Option<crate::hysteresis_supervisor::PointEnergySnapshot>,
    unescaped_lock_in_hit_budget: &mut bool,
) -> Result<(), RunError> {
    use crate::hysteresis_supervisor::{
        build_event_metrics, build_tool_advisory_payload, check_energy_monotonicity_violation,
        check_overshoot_jump, derive_supervisor_seed, is_anti_aligned_saddle_locked,
        is_clean_flat_step, is_clean_recovery_step, is_hard_axis_unloading_saddle_locked,
        is_variational_escape_accepted, probe_cadence_satisfied, proven_saddle_accept_drop_j,
        resolve_uniform_uniaxial_easy_axis, saddle_detector_enabled, variational_accept_drop_j,
        vector_diff_norm, AdaptiveBranchCursor, EscalationLevel, HysteresisSupervisorEventMetrics,
        PointEnergySnapshot, SupervisorRingHistory, HYSTERESIS_SUPERVISOR_PERTURB_LOW_K_PERIODIC,
        HYSTERESIS_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE,
    };
    use fullmag_ir::ToolPolicyIR;
    let uniform_uniaxial_easy_axis = resolve_uniform_uniaxial_easy_axis(problem);

    let already_at_start = !hysteresis_points.is_empty()
        && spec.skip_duplicate_start
        && hysteresis_points
            .last()
            .is_some_and(|p| same_field_value(p.field_value_mT, spec.start_mT));

    // Promote shared reversal vertex annotations on the last point when skipping duplicate start.
    if already_at_start {
        if let Some(last_pt) = hysteresis_points.last_mut() {
            let mut ids = last_pt
                .branch_ids
                .clone()
                .unwrap_or_else(|| {
                    last_pt
                        .branch_id
                        .clone()
                        .map(|b| vec![b])
                        .unwrap_or_default()
                });
            if !ids.iter().any(|existing| existing == spec.branch_id) {
                ids.push(spec.branch_id.to_string());
                ids.sort();
            }
            last_pt.branch_ids = Some(ids);
            // Shared vertex between virgin leg and major descending belongs primarily to major_loop_0.
            if last_pt.protocol_role.as_deref() == Some("virgin")
                && spec.protocol_role == "major_descending"
            {
                last_pt.protocol_role = Some(spec.protocol_role.to_string());
                last_pt.branch_id = Some(spec.branch_id.to_string());
                last_pt.branch_index = Some(spec.branch_index);
                last_pt.segment_id = Some(spec.segment_id.clone());
                last_pt.loop_id = Some(spec.loop_id.clone());
            }
        }
    }

    let mut cursor = AdaptiveBranchCursor::new(spec, already_at_start);
    let mut history: SupervisorRingHistory<SupervisedAcceptedMeta> =
        SupervisorRingHistory::new(planned_sup.adaptive_step.rollback_depth);

    // Seed slot 0 with the shared start vertex state so 1-point rollback works on step 1 of this branch.
    if already_at_start {
        if let Some(prev_snap) = *last_accepted_snapshot {
            let save_slot = history.next_save_slot();
            backend_session.supervisor_save_slot(&plan.backend_plan, save_slot, current_m)?;
            let last_id = hysteresis_points.last().map(|p| p.point_id).unwrap_or(0);
            history.push_saved(
                save_slot,
                SupervisedAcceptedMeta {
                    snapshot: prev_snap,
                    point_id: last_id,
                    probed_or_not_locked: true,
                    settle_trace_start: settle_trace.len(),
                    steps_stats_start: steps_stats.len(),
                    global_step_count_start: *global_step_count,
                    snapshot_rel_path: None,
                },
            );
        }
    }

    let (base_torque_tol, base_max_steps, base_dt_s, base_max_time_s) =
        primary_pipeline_base_limits(&plan.backend_plan, settle_pipeline, until_seconds);
    let primary_torque_tol = primary_pipeline_torque_tolerance_apm(settle_pipeline);
    let thermal_zero_override = planned_sup.needs_thermal_prealloc.then_some((0.0, 0));
    let restart_auto_armed_for_branch = variant_index.is_none()
        && minor_loop_index.is_none()
        && planned_sup.budget.max_restarts > 0
        && (planned_sup.grains_policy == fullmag_ir::ModelRealismPolicyIR::RestartAuto
            || planned_sup.nucleation_spot_policy == fullmag_ir::ModelRealismPolicyIR::RestartAuto)
        && crate::hysteresis_supervisor::restart_auto_allowed_by_environment();

    let stability_unsupported = planned_sup
        .stability_test_unavailable_reason
        .clone()
        .or_else(|| stability_lane_unsupported_reason(&plan.backend_plan));
    if let Some(reason) = &stability_unsupported {
        recorder.summary.stability_test_qualified = false;
        recorder.summary.stability_test_unavailable_reason = Some(reason.clone());
    }

    let mut branch_rollbacks: u32 = 0;
    let mut branch_probes: u32 = 0;
    let mut branch_accepted_points: u32 = 0;
    let mut budget_rollback_logged = false;
    let mut budget_probe_logged = false;
    let mut flat_streak: u32 = 0;
    let mut recovery_streak: u32 = 0;
    let mut locked_streak: u32 = 0;
    let mut unprobed_locked_since_certified: u32 = 0;
    let mut bisecting_nucleation = false;
    let mut consecutive_rollbacks_at_locus: u32 = 0;
    let mut attempt_counter: u64 = 0;

    'field_loop: while let Some(field_mT) = cursor.peek_next_field_mT() {
        if interrupt_requested
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
        {
            *final_status = RunStatus::Cancelled;
            break;
        }
        if branch_accepted_points >= planned_sup.budget.max_points_per_branch {
            recorder.summary.budget_caps_hit += 1;
            recorder.emit(
                Some(cursor.spec().branch_id),
                variant_index,
                minor_loop_index,
                field_mT,
                Some(cursor.current_step_mT()),
                Some(cursor.current_step_mT()),
                "budget",
                "budget_cap",
                "budget_exhausted",
                HysteresisSupervisorEventMetrics::default(),
                format!(
                    "Reached max_points_per_branch={} on branch '{}'; terminating branch cleanly",
                    planned_sup.budget.max_points_per_branch,
                    cursor.spec().branch_id
                ),
                None,
            );
            break;
        }

        attempt_counter += 1;
        let point_idx = hysteresis_points.len();
        let H_Apm = field_mT_to_h_apm(field_mT);
        let H_ext = hysteresis_applied_field(H_Apm, u_H, resolved_bias.bias_h_apm);
        let progress_ctx = HysteresisProgressContext {
            point_idx: Some(point_idx),
            field_m_t: field_mT,
            point_role: cursor.spec().protocol_role,
            branch_id: Some(cursor.spec().branch_id.to_string()),
        };

        let mtj_session_active = mtj_runtime
            .as_ref()
            .is_some_and(|rt| rt.settle_on_session);

        // Execute candidate solve.
        let mut cand = if let Some(iso) = planned_sup.isothermal.as_ref() {
            execute_supervised_isothermal_dwell(
                &plan.backend_plan,
                fem_mesh_generation_id,
                problem,
                current_m,
                device_state_synced,
                H_ext,
                &progress_ctx,
                iso,
                cursor.spec().branch_index,
                attempt_counter,
                display_selection,
                interrupt_requested,
                on_step,
                performance,
                backend_session,
                hysteresis_vortex_params,
                averaging,
            )?
        } else if mtj_session_active {
            let runtime = mtj_runtime.as_mut().expect("checked mtj session active");
            let settled = runtime.settle_point(
                problem,
                &plan.backend_plan,
                H_ext,
                &progress_ctx,
                until_seconds,
                interrupt_requested,
                on_step,
                performance,
            )?;
            *mtj_r_p_ref_ohm = settled.r_p_ref_ohm;
            let m_avg = [
                settled.final_stats.mx,
                settled.final_stats.my,
                settled.final_stats.mz,
            ];
            let elec = settled.final_stats.mtj_electrical.clone();
            let vc = settled.final_stats.vortex_core.clone();
            let non_conv = settled.trace.iter().any(|e| e.status == "non_converged");
            SupervisedCandidateOutcome {
                status: settled.status,
                trace: settled.trace,
                steps: settled.steps,
                final_stats: settled.final_stats,
                m_avg,
                per_layer_m_avg: Some(settled.per_layer_m_avg),
                mtj_electrical: elec,
                vortex_core: vc,
                provenance: settled.provenance,
                non_converged: non_conv,
                converged_step_1: !non_conv,
                stop_stage_requested: false,
                used_device_resident: false,
            }
        } else {
            execute_supervised_point_settle(
                &plan.backend_plan,
                fem_mesh_generation_id,
                problem,
                current_m,
                device_state_synced,
                H_ext,
                &progress_ctx,
                settle_pipeline,
                until_seconds,
                display_selection,
                interrupt_requested,
                on_step,
                performance,
                backend_session,
                hysteresis_vortex_params,
                averaging,
                planned_sup.solver_escalation == ToolPolicyIR::Auto,
                thermal_zero_override,
            )?
        };

        merge_hysteresis_execution_provenance(final_execution_provenance, &cand.provenance);
        if cand.status != RunStatus::Completed {
            *final_status = cand.status;
            break;
        }

        let mut cand_m_parallel = hysteresis_project_m_parallel(cand.m_avg, u_meas);
        let mut cand_snapshot = PointEnergySnapshot::from_step_stats(
            field_mT,
            H_ext,
            cand.m_avg,
            cand_m_parallel,
            &cand.final_stats,
        );
        let mut had_intervention = false;
        let mut escalation_level = EscalationLevel::Authored;
        let prev_entry = history.latest().map(|(s, m)| (s, m.clone()));

        // Helper closure-style rollback for 1-point restore (including MTJ upload when active).
        let restore_prev_state =
            |slot: u32,
             backend_session: &mut HysteresisBackendSession,
             current_m: &mut Vec<[f64; 3]>,
             mtj_runtime: &mut Option<HysteresisMtjRuntime>|
             -> Result<(), RunError> {
                if let Some(runtime) = mtj_runtime.as_mut().filter(|rt| rt.settle_on_session) {
                    if let Some(ring) = backend_session.cpu_ring.as_ref() {
                        ring.restore_slot(slot, current_m)?;
                    }
                    runtime.session.upload_flat_magnetization(current_m)?;
                    Ok(())
                } else {
                    backend_session.supervisor_restore_slot(&plan.backend_plan, slot, current_m)
                }
            };

        // -------------------------------------------------------------------
        // DETECTOR 1: Energy Monotonicity Guard (T=0 conservative only)
        // -------------------------------------------------------------------
        if planned_sup.energy_lyapunov_enabled && planned_sup.isothermal.is_none() && !mtj_session_active {
            if let Some((prev_slot, ref prev_meta)) = prev_entry {
                while let Some((e_prev_at_cand, excess_j)) = check_energy_monotonicity_violation(
                    &prev_meta.snapshot,
                    &cand_snapshot,
                    total_moment_am2,
                ) {
                    had_intervention = true;
                    let mut ev_metrics = build_event_metrics(
                        &cand_snapshot,
                        Some(&prev_meta.snapshot),
                        total_moment_am2,
                    );
                    ev_metrics.e_base_j = Some(e_prev_at_cand);
                    ev_metrics.delta_e_tot_j = Some(excess_j);

                    if planned_sup.solver_escalation == ToolPolicyIR::Auto {
                        if let Some(next_level) = escalation_level.next() {
                            escalation_level = next_level;
                            restore_prev_state(prev_slot, backend_session, current_m, mtj_runtime)?;
                            recorder.summary.solver_escalations += 1;
                            recorder.emit(
                                Some(cursor.spec().branch_id),
                                variant_index,
                                minor_loop_index,
                                field_mT,
                                Some(cursor.current_step_mT()),
                                Some(cursor.current_step_mT()),
                                "energy_monotonicity",
                                "escalate_solver",
                                "escalated",
                                ev_metrics,
                                format!(
                                    "Energy rose by +{excess_j:.3e} J above E(m_{{i-1}}; h_cand); escalating in-place to {}",
                                    next_level.label()
                                ),
                                None,
                            );
                            let esc = execute_supervised_escalation_step(
                                &plan.backend_plan,
                                fem_mesh_generation_id,
                                problem,
                                current_m,
                                device_state_synced,
                                H_ext,
                                &progress_ctx,
                                next_level,
                                base_torque_tol,
                                base_max_steps,
                                base_dt_s,
                                base_max_time_s,
                                until_seconds,
                                display_selection,
                                interrupt_requested,
                                on_step,
                                performance,
                                backend_session,
                                hysteresis_vortex_params,
                                averaging,
                                thermal_zero_override,
                            )?;
                            merge_hysteresis_execution_provenance(
                                final_execution_provenance,
                                &esc.provenance,
                            );
                            cand.trace.extend(esc.trace);
                            cand.steps.extend(esc.steps);
                            cand.final_stats = esc.final_stats;
                            cand.m_avg = esc.m_avg;
                            cand.per_layer_m_avg = esc.per_layer_m_avg;
                            cand.vortex_core = esc.vortex_core;
                            cand.non_converged = esc.non_converged;
                            cand.converged_step_1 = false;
                            cand.used_device_resident = esc.used_device_resident;
                            cand.status = combine_run_status(cand.status, esc.status);
                            cand_m_parallel = hysteresis_project_m_parallel(cand.m_avg, u_meas);
                            cand_snapshot = PointEnergySnapshot::from_step_stats(
                                field_mT,
                                H_ext,
                                cand.m_avg,
                                cand_m_parallel,
                                &cand.final_stats,
                            );
                            continue;
                        }
                    } else if planned_sup.solver_escalation == ToolPolicyIR::Advise {
                        recorder.summary.advisories += 1;
                        recorder.emit(
                            Some(cursor.spec().branch_id),
                            variant_index,
                            minor_loop_index,
                            field_mT,
                            Some(cursor.current_step_mT()),
                            Some(cursor.current_step_mT()),
                            "energy_monotonicity",
                            "advise",
                            "advisory",
                            ev_metrics.clone(),
                            format!(
                                "Energy rose by +{excess_j:.3e} J above E(m_{{i-1}}; h_cand); consider solver escalation"
                            ),
                            Some(build_tool_advisory_payload(
                                "solver_escalation",
                                vec![format!("Energy rose by +{excess_j:.3e} J at H={field_mT:.3} mT")],
                            )),
                        );
                    }

                    // Escalation exhausted (or disabled): shrink step if permitted.
                    if planned_sup.adaptive_step.enable_shrink
                        && cursor.can_shrink()
                        && branch_rollbacks < planned_sup.budget.max_rollbacks_per_branch
                    {
                        restore_prev_state(prev_slot, backend_session, current_m, mtj_runtime)?;
                        let (step_before, step_after) =
                            cursor.shrink_step(planned_sup.adaptive_step.shrink_factor);
                        branch_rollbacks += 1;
                        consecutive_rollbacks_at_locus += 1;
                        flat_streak = 0;
                        recovery_streak = 0;
                        recorder.summary.rollbacks += 1;
                        recorder.summary.step_shrinks += 1;
                        recorder.summary.rejected_candidates += 1;
                        recorder.emit(
                            Some(cursor.spec().branch_id),
                            variant_index,
                            minor_loop_index,
                            field_mT,
                            Some(step_before),
                            Some(step_after),
                            "energy_monotonicity",
                            "rollback_and_shrink",
                            "rejected",
                            ev_metrics,
                            format!(
                                "Energy still rose (+{excess_j:.3e} J) after escalation; rolling back and shrinking dH {step_before:.3} -> {step_after:.3} mT"
                            ),
                            None,
                        );
                        continue 'field_loop;
                    }
                    break;
                }
            }
        }

        // -------------------------------------------------------------------
        // DETECTOR 2: Stall / Non-Convergence Guard (precedes StopStage)
        // -------------------------------------------------------------------
        if cand.non_converged || cand.stop_stage_requested {
            had_intervention = true;
            if planned_sup.solver_escalation == ToolPolicyIR::Auto && !mtj_session_active {
                while let Some(next_level) = escalation_level.next() {
                    escalation_level = next_level;
                    if let Some((prev_slot, _)) = prev_entry {
                        restore_prev_state(prev_slot, backend_session, current_m, mtj_runtime)?;
                    }
                    let ev_metrics = build_event_metrics(
                        &cand_snapshot,
                        prev_entry.as_ref().map(|(_, m)| &m.snapshot),
                        total_moment_am2,
                    );
                    recorder.summary.solver_escalations += 1;
                    recorder.emit(
                        Some(cursor.spec().branch_id),
                        variant_index,
                        minor_loop_index,
                        field_mT,
                        Some(cursor.current_step_mT()),
                        Some(cursor.current_step_mT()),
                        "stall_non_convergence",
                        "escalate_solver",
                        "escalated",
                        ev_metrics,
                        format!(
                            "Settle did not converge at H={field_mT:.3} mT; escalating in-place to {}",
                            next_level.label()
                        ),
                        None,
                    );
                    let esc = execute_supervised_escalation_step(
                        &plan.backend_plan,
                        fem_mesh_generation_id,
                        problem,
                        current_m,
                        device_state_synced,
                        H_ext,
                        &progress_ctx,
                        next_level,
                        base_torque_tol,
                        base_max_steps,
                        base_dt_s,
                        base_max_time_s,
                        until_seconds,
                        display_selection,
                        interrupt_requested,
                        on_step,
                        performance,
                        backend_session,
                        hysteresis_vortex_params,
                        averaging,
                        thermal_zero_override,
                    )?;
                    merge_hysteresis_execution_provenance(
                        final_execution_provenance,
                        &esc.provenance,
                    );
                    cand.trace.extend(esc.trace);
                    cand.steps.extend(esc.steps);
                    cand.final_stats = esc.final_stats;
                    cand.m_avg = esc.m_avg;
                    cand.per_layer_m_avg = esc.per_layer_m_avg;
                    cand.vortex_core = esc.vortex_core;
                    cand.non_converged = esc.non_converged;
                    cand.converged_step_1 = false;
                    cand.used_device_resident = esc.used_device_resident;
                    cand.status = combine_run_status(cand.status, esc.status);
                    cand_m_parallel = hysteresis_project_m_parallel(cand.m_avg, u_meas);
                    cand_snapshot = PointEnergySnapshot::from_step_stats(
                        field_mT,
                        H_ext,
                        cand.m_avg,
                        cand_m_parallel,
                        &cand.final_stats,
                    );
                    if !cand.non_converged {
                        cand.stop_stage_requested = false;
                        break;
                    }
                }
            } else if planned_sup.solver_escalation == ToolPolicyIR::Advise {
                recorder.summary.advisories += 1;
                recorder.emit(
                    Some(cursor.spec().branch_id),
                    variant_index,
                    minor_loop_index,
                    field_mT,
                    Some(cursor.current_step_mT()),
                    Some(cursor.current_step_mT()),
                    "stall_non_convergence",
                    "advise",
                    "advisory",
                    build_event_metrics(
                        &cand_snapshot,
                        prev_entry.as_ref().map(|(_, m)| &m.snapshot),
                        total_moment_am2,
                    ),
                    format!("Settle did not converge at H={field_mT:.3} mT; consider solver_escalation='auto'"),
                    Some(build_tool_advisory_payload(
                        "solver_escalation",
                        vec![format!("Non-converged settle at H={field_mT:.3} mT")],
                    )),
                );
            }

            if cand.non_converged {
                if planned_sup.adaptive_step.enable_shrink && cursor.can_shrink() {
                    if let Some((prev_slot, ref prev_meta)) = prev_entry {
                        if branch_rollbacks < planned_sup.budget.max_rollbacks_per_branch {
                            restore_prev_state(prev_slot, backend_session, current_m, mtj_runtime)?;
                            let (step_before, step_after) =
                                cursor.shrink_step(planned_sup.adaptive_step.shrink_factor);
                            branch_rollbacks += 1;
                            consecutive_rollbacks_at_locus += 1;
                            flat_streak = 0;
                            recovery_streak = 0;
                            recorder.summary.rollbacks += 1;
                            recorder.summary.step_shrinks += 1;
                            recorder.summary.rejected_candidates += 1;
                            recorder.emit(
                                Some(cursor.spec().branch_id),
                                variant_index,
                                minor_loop_index,
                                field_mT,
                                Some(step_before),
                                Some(step_after),
                                "stall_non_convergence",
                                "rollback_and_shrink",
                                "rejected",
                                build_event_metrics(
                                    &cand_snapshot,
                                    Some(&prev_meta.snapshot),
                                    total_moment_am2,
                                ),
                                format!(
                                    "Still non-converged after escalation; rolling back and shrinking dH {step_before:.3} -> {step_after:.3} mT"
                                ),
                                None,
                            );
                            continue 'field_loop;
                        }
                    }
                }
                if cand.stop_stage_requested {
                    return Err(RunError {
                        message: format!(
                            "Hysteresis settle at H={field_mT:.3} mT did not converge after supervisor escalation and requested stop_stage"
                        ),
                    });
                }
            }
        }

        // -------------------------------------------------------------------
        // DETECTOR 3: Overshoot & Switching Jump Detector
        // -------------------------------------------------------------------
        if planned_sup.adaptive_step.enable_shrink && cursor.can_shrink() {
            if let Some((prev_slot, ref prev_meta)) = prev_entry {
                let check_struct_energy =
                    planned_sup.isothermal.is_none() && planned_sup.energy_lyapunov_enabled;
                let ov = check_overshoot_jump(
                    &prev_meta.snapshot,
                    &cand_snapshot,
                    &planned_sup.adaptive_step,
                    total_moment_am2,
                    check_struct_energy,
                );
                if ov.triggered {
                    if branch_rollbacks < planned_sup.budget.max_rollbacks_per_branch {
                        let do_two_point = consecutive_rollbacks_at_locus >= 1
                            && planned_sup.adaptive_step.rollback_depth >= 2
                            && branch_accepted_points >= 2
                            && history.second_latest().is_some();
                        let (step_before, step_after) =
                            cursor.shrink_step(planned_sup.adaptive_step.shrink_factor);
                        let ev_metrics = build_event_metrics(
                            &cand_snapshot,
                            Some(&prev_meta.snapshot),
                            total_moment_am2,
                        );
                        if do_two_point {
                            let _ = pop_last_accepted_point(
                                &mut history,
                                hysteresis_points,
                                major_point_states,
                                settle_trace,
                                steps_stats,
                                global_step_count,
                                &mut branch_accepted_points,
                                recorder,
                                output_dir,
                            )?;
                            if let Some((slot_m2, meta_m2)) =
                                history.latest().map(|(s, m)| (s, m.clone()))
                            {
                                restore_prev_state(
                                    slot_m2,
                                    backend_session,
                                    current_m,
                                    mtj_runtime,
                                )?;
                                cursor.rewind_to_field(meta_m2.snapshot.field_mT);
                                *last_accepted_snapshot = Some(meta_m2.snapshot);
                            }
                            unprobed_locked_since_certified =
                                history.trailing_count(|m| !m.probed_or_not_locked);
                            locked_streak = 0;
                        } else {
                            restore_prev_state(prev_slot, backend_session, current_m, mtj_runtime)?;
                        }
                        branch_rollbacks += 1;
                        consecutive_rollbacks_at_locus += 1;
                        flat_streak = 0;
                        recovery_streak = 0;
                        recorder.summary.rollbacks += 1;
                        recorder.summary.step_shrinks += 1;
                        recorder.summary.rejected_candidates += 1;
                        recorder.emit(
                            Some(cursor.spec().branch_id),
                            variant_index,
                            minor_loop_index,
                            field_mT,
                            Some(step_before),
                            Some(step_after),
                            "overshoot_jump",
                            "rollback_and_shrink",
                            "rejected",
                            ev_metrics,
                            format!(
                                "Overshoot/switching jump (dm={:.4}, angle={:.1} deg, dE_struct_rel={:.4}); {} rollback and shrink dH {step_before:.3} -> {step_after:.3} mT",
                                ov.dm,
                                ov.angle_deg,
                                ov.delta_e_struct_rel,
                                if do_two_point { "2-point" } else { "1-point" }
                            ),
                            None,
                        );
                        continue 'field_loop;
                    } else if !budget_rollback_logged {
                        budget_rollback_logged = true;
                        recorder.summary.budget_caps_hit += 1;
                        recorder.emit(
                            Some(cursor.spec().branch_id),
                            variant_index,
                            minor_loop_index,
                            field_mT,
                            Some(cursor.current_step_mT()),
                            Some(cursor.current_step_mT()),
                            "budget",
                            "budget_cap",
                            "budget_exhausted",
                            build_event_metrics(
                                &cand_snapshot,
                                Some(&prev_meta.snapshot),
                                total_moment_am2,
                            ),
                            format!(
                                "Reached max_rollbacks_per_branch={} on branch '{}'; accepting point",
                                planned_sup.budget.max_rollbacks_per_branch,
                                cursor.spec().branch_id
                            ),
                            None,
                        );
                    }
                }
            }
        }

        // -------------------------------------------------------------------
        // DETECTOR 4: Saddle / PBC Lock-In Detector (T=0 conservative only)
        // -------------------------------------------------------------------
        let mut cand_is_anti_aligned_locked = false;
        let mut cand_probed_or_not_locked = true;
        if saddle_detector_enabled(planned_sup) && !mtj_session_active {
            let min_probe_h = cursor
                .min_step_mT()
                .min(cursor.spec().nominal_step_mT)
                .max(1.0e-3);
            let is_locked = is_anti_aligned_saddle_locked(
                &cand_snapshot,
                cursor.spec().direction,
                u_H,
                min_probe_h,
                primary_torque_tol,
                !cand.non_converged,
            ) || (prev_entry.is_some()
                && is_hard_axis_unloading_saddle_locked(
                    &cand_snapshot,
                    cursor.spec().direction,
                    u_H,
                    uniform_uniaxial_easy_axis,
                    primary_torque_tol,
                    !cand.non_converged,
                ));
            if is_locked {
                cand_is_anti_aligned_locked = true;
                locked_streak += 1;
                let auto_stage_a = planned_sup.perturbation_probe.policy == ToolPolicyIR::Auto;
                let auto_stage_b = planned_sup.thermal_kick.policy == ToolPolicyIR::Auto
                    && planned_sup.thermal_kick_qualified;
                let active_probe_enabled = auto_stage_a || auto_stage_b;
                let max_unprobed_in_ring = history.rollback_depth().saturating_sub(1);
                let effective_cadence = if bisecting_nucleation && active_probe_enabled {
                    1
                } else {
                    planned_sup.perturbation_probe.probe_every_n_locked.max(1)
                };
                let must_probe_for_ring =
                    active_probe_enabled && unprobed_locked_since_certified >= max_unprobed_in_ring;

                if probe_cadence_satisfied(locked_streak, effective_cadence) || must_probe_for_ring
                {
                    if !active_probe_enabled {
                        recorder.summary.advisories += 1;
                        recorder.emit(
                            Some(cursor.spec().branch_id),
                            variant_index,
                            minor_loop_index,
                            field_mT,
                            Some(cursor.current_step_mT()),
                            Some(cursor.current_step_mT()),
                            "saddle_lock_in",
                            "advise",
                            "advisory",
                            build_event_metrics(
                                &cand_snapshot,
                                prev_entry.as_ref().map(|(_, m)| &m.snapshot),
                                total_moment_am2,
                            ),
                            format!(
                                "Anti-aligned uniform low-torque lock-in detected at H={field_mT:.3} mT; consider perturbation_probe='auto' or Voronoi grains"
                            ),
                            Some(build_tool_advisory_payload(
                                "perturbation_probe",
                                vec![format!(
                                    "Anti-aligned uniform low-torque state at H={field_mT:.3} mT (locked_streak={locked_streak})"
                                )],
                            )),
                        );
                    } else if branch_probes >= planned_sup.budget.max_probes_per_branch {
                        *unescaped_lock_in_hit_budget = true;
                        cand_probed_or_not_locked = false;
                        if !budget_probe_logged {
                            budget_probe_logged = true;
                            recorder.summary.budget_caps_hit += 1;
                            recorder.emit(
                                Some(cursor.spec().branch_id),
                                variant_index,
                                minor_loop_index,
                                field_mT,
                                Some(cursor.current_step_mT()),
                                Some(cursor.current_step_mT()),
                                "budget",
                                "budget_cap",
                                "budget_exhausted",
                                build_event_metrics(
                                    &cand_snapshot,
                                    prev_entry.as_ref().map(|(_, m)| &m.snapshot),
                                    total_moment_am2,
                                ),
                                format!(
                                    "Reached max_probes_per_branch={} while still anti-aligned locked on branch '{}'",
                                    planned_sup.budget.max_probes_per_branch,
                                    cursor.spec().branch_id
                                ),
                                None,
                            );
                        }
                        if restart_auto_armed_for_branch {
                            break 'field_loop;
                        }
                    } else {
                        had_intervention = true;
                        recorder.summary.saddle_probes += 1;

                        let probe_slot = history.probe_scratch_slot();
                        backend_session.supervisor_save_slot(
                            &plan.backend_plan,
                            probe_slot,
                            current_m,
                        )?;
                        let e_base_j = cand_snapshot.e_tot_j;
                        let probe_seed = derive_supervisor_seed(
                            planned_sup.perturbation_probe.seed,
                            cursor.spec().branch_index,
                            attempt_counter,
                            field_mT,
                        );

                        // Stability test: only its minimum verdict certifies a state.
                        let (stability, unstable_mode_start) = if stability_unsupported.is_none() {
                            let (report, start) = backend_session.supervisor_stability_test(
                                &plan.backend_plan,
                                H_ext,
                                current_m,
                                averaging.weights.as_deref(),
                                probe_seed,
                                auto_stage_a,
                            )?;
                            backend_session.supervisor_restore_slot(
                                &plan.backend_plan,
                                probe_slot,
                                current_m,
                            )?;
                            recorder.summary.stability_tests += 1;
                            match report.verdict {
                                StabilityVerdict::Saddle => recorder.summary.saddles_detected += 1,
                                StabilityVerdict::Undetermined => {
                                    recorder.summary.stability_undetermined += 1
                                }
                                StabilityVerdict::Minimum | StabilityVerdict::Marginal => {}
                            }
                            (Some(report), start)
                        } else {
                            (None, None)
                        };
                        let accept_drop_j = if stability.is_some() {
                            proven_saddle_accept_drop_j(&cand_snapshot, total_moment_am2)
                        } else {
                            variational_accept_drop_j(
                                &cand_snapshot,
                                total_moment_am2,
                                planned_sup.perturbation_probe.min_energy_drop_rel,
                                planned_sup.perturbation_probe.min_energy_drop_abs_j,
                            )
                        };
                        let run_search_kick = auto_stage_a && stability.is_none();
                        // A kick crosses real barriers, so it needs lambda_min <= 0.
                        let run_stage_b = auto_stage_b
                            && stability.as_ref().is_some_and(|report| {
                                matches!(
                                    report.verdict,
                                    StabilityVerdict::Saddle | StabilityVerdict::Marginal
                                )
                            });
                        if run_search_kick || unstable_mode_start.is_some() || run_stage_b {
                            branch_probes += 1;
                        }

                        let mut escaped_outcome: Option<(
                            SupervisedCandidateOutcome,
                            PointEnergySnapshot,
                            &'static str,
                        )> = None;
                        let mut last_probe_e_j: Option<f64> = None;
                        let mut last_probe_action = if stability.is_some() {
                            "stability_test"
                        } else {
                            "perturbation_probe"
                        };

                        // Stage A: descent along the unstable Hessian mode, or a
                        // non-certifying search kick on lanes without the test.
                        if run_search_kick || unstable_mode_start.is_some() {
                            if let Some(start) = unstable_mode_start {
                                last_probe_action = "hessian_mode_descent";
                                backend_session.supervisor_set_magnetization(
                                    &plan.backend_plan,
                                    start,
                                    current_m,
                                )?;
                            } else {
                                let mut mode_flags =
                                    HYSTERESIS_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE;
                                if planned_sup.perturbation_probe.include_low_k_modes {
                                    mode_flags |= HYSTERESIS_SUPERVISOR_PERTURB_LOW_K_PERIODIC;
                                }
                                backend_session.supervisor_perturb(
                                    &plan.backend_plan,
                                    current_m,
                                    planned_sup.perturbation_probe.angle_rad,
                                    mode_flags,
                                    probe_seed,
                                )?;
                            }
                            let mut stage_a = execute_supervised_point_settle(
                                &plan.backend_plan,
                                fem_mesh_generation_id,
                                problem,
                                current_m,
                                device_state_synced,
                                H_ext,
                                &progress_ctx,
                                settle_pipeline,
                                until_seconds,
                                display_selection,
                                interrupt_requested,
                                on_step,
                                performance,
                                backend_session,
                                hysteresis_vortex_params,
                                averaging,
                                planned_sup.solver_escalation == ToolPolicyIR::Auto,
                                thermal_zero_override,
                            )?;
                            merge_hysteresis_execution_provenance(
                                final_execution_provenance,
                                &stage_a.provenance,
                            );
                            if planned_sup.solver_escalation == ToolPolicyIR::Auto {
                                for level in [
                                    EscalationLevel::LlgAlpha05,
                                    EscalationLevel::LlgAlpha01HalfDt,
                                ] {
                                    if !saddle_probe_needs_torque_escalation(
                                        &stage_a,
                                        primary_torque_tol,
                                    ) {
                                        break;
                                    }
                                    let esc = execute_supervised_escalation_step(
                                        &plan.backend_plan,
                                        fem_mesh_generation_id,
                                        problem,
                                        current_m,
                                        device_state_synced,
                                        H_ext,
                                        &progress_ctx,
                                        level,
                                        base_torque_tol,
                                        base_max_steps,
                                        base_dt_s,
                                        base_max_time_s,
                                        until_seconds,
                                        display_selection,
                                        interrupt_requested,
                                        on_step,
                                        performance,
                                        backend_session,
                                        hysteresis_vortex_params,
                                        averaging,
                                        thermal_zero_override,
                                    )?;
                                    merge_hysteresis_execution_provenance(
                                        final_execution_provenance,
                                        &esc.provenance,
                                    );
                                    stage_a.trace.extend(esc.trace);
                                    stage_a.steps.extend(esc.steps);
                                    stage_a.final_stats = esc.final_stats;
                                    stage_a.m_avg = esc.m_avg;
                                    stage_a.per_layer_m_avg = esc.per_layer_m_avg;
                                    stage_a.vortex_core = esc.vortex_core;
                                    stage_a.non_converged = esc.non_converged;
                                    stage_a.used_device_resident = esc.used_device_resident;
                                    stage_a.status = combine_run_status(stage_a.status, esc.status);
                                }
                            }
                            let a_m_par = hysteresis_project_m_parallel(stage_a.m_avg, u_meas);
                            let a_snap = PointEnergySnapshot::from_step_stats(
                                field_mT,
                                H_ext,
                                stage_a.m_avg,
                                a_m_par,
                                &stage_a.final_stats,
                            );
                            last_probe_e_j = Some(a_snap.e_tot_j);
                            if is_variational_escape_accepted(
                                e_base_j,
                                a_snap.e_tot_j,
                                accept_drop_j,
                            ) {
                                escaped_outcome = Some((stage_a, a_snap, last_probe_action));
                            }
                        }

                        // Stage B: Thermal Kick + Quench back to T=0 (only at lambda_min <= 0
                        // and if Stage A did not escape)
                        if escaped_outcome.is_none() && run_stage_b {
                            backend_session.supervisor_restore_slot(
                                &plan.backend_plan,
                                probe_slot,
                                current_m,
                            )?;
                            recorder.summary.thermal_kicks += 1;
                            last_probe_action = "thermal_kick_quench";
                            let kick_seed = derive_supervisor_seed(
                                planned_sup.thermal_kick.seed,
                                cursor.spec().branch_index,
                                attempt_counter,
                                field_mT,
                            );
                            let stage_b = execute_supervised_thermal_kick_and_quench(
                                &plan.backend_plan,
                                fem_mesh_generation_id,
                                problem,
                                current_m,
                                device_state_synced,
                                H_ext,
                                &progress_ctx,
                                &planned_sup.thermal_kick,
                                kick_seed,
                                settle_pipeline,
                                until_seconds,
                                display_selection,
                                interrupt_requested,
                                on_step,
                                performance,
                                backend_session,
                                hysteresis_vortex_params,
                                averaging,
                                planned_sup.solver_escalation == ToolPolicyIR::Auto,
                            )?;
                            merge_hysteresis_execution_provenance(
                                final_execution_provenance,
                                &stage_b.provenance,
                            );
                            let b_m_par = hysteresis_project_m_parallel(stage_b.m_avg, u_meas);
                            let b_snap = PointEnergySnapshot::from_step_stats(
                                field_mT,
                                H_ext,
                                stage_b.m_avg,
                                b_m_par,
                                &stage_b.final_stats,
                            );
                            last_probe_e_j = Some(b_snap.e_tot_j);
                            if is_variational_escape_accepted(
                                e_base_j,
                                b_snap.e_tot_j,
                                accept_drop_j,
                            ) {
                                escaped_outcome = Some((stage_b, b_snap, "thermal_kick_quench"));
                            }
                        }

                        // Post-probe variational decision.
                        if let Some((esc_cand, esc_snap, action_name)) = escaped_outcome {
                            recorder.summary.saddle_escapes += 1;
                            locked_streak = 0;
                            let mut ev_metrics = build_event_metrics(
                                &esc_snap,
                                Some(&cand_snapshot),
                                total_moment_am2,
                            );
                            ev_metrics.e_base_j = Some(e_base_j);
                            ev_metrics.e_probe_j = Some(esc_snap.e_tot_j);
                            ev_metrics.delta_e_tot_j = Some(esc_snap.e_tot_j - e_base_j);
                            if let Some(report) = &stability {
                                record_stability_metrics(&mut ev_metrics, report);
                            }
                            recorder.emit(
                                Some(cursor.spec().branch_id),
                                variant_index,
                                minor_loop_index,
                                field_mT,
                                Some(cursor.current_step_mT()),
                                Some(cursor.current_step_mT()),
                                "saddle_lock_in",
                                action_name,
                                "saddle_escaped",
                                ev_metrics,
                                format!(
                                    "Saddle escape via {action_name} at H={field_mT:.3} mT: dE_tot={:.3e} J (< -{accept_drop_j:.3e} J)",
                                    esc_snap.e_tot_j - e_base_j
                                ),
                                None,
                            );

                            // Optional bisection rollback on escape to pinpoint nucleation onset H_nuc.
                            let has_unprobed_prev = prev_entry
                                .as_ref()
                                .is_some_and(|(_, m)| !m.probed_or_not_locked)
                                && history.second_latest().is_some()
                                && branch_accepted_points > 0;
                            let can_bisect = planned_sup.adaptive_step.enable_shrink
                                && !cursor.is_fixed_mode()
                                && (cursor.can_shrink() || has_unprobed_prev)
                                && branch_rollbacks < planned_sup.budget.max_rollbacks_per_branch
                                && branch_probes < planned_sup.budget.max_probes_per_branch;
                            if can_bisect {
                                if let Some((prev_slot, ref prev_meta)) = prev_entry {
                                    let dm_from_prev =
                                        vector_diff_norm(esc_snap.m_avg, prev_meta.snapshot.m_avg);
                                    if dm_from_prev > planned_sup.adaptive_step.max_dm {
                                        if has_unprobed_prev {
                                            let mut popped_count: u32 = 0;
                                            let mut earliest_popped_field =
                                                prev_meta.snapshot.field_mT;
                                            while branch_accepted_points > 0
                                                && history.second_latest().is_some()
                                                && history
                                                    .latest()
                                                    .is_some_and(|(_, m)| !m.probed_or_not_locked)
                                            {
                                                if let Some(popped) = pop_last_accepted_point(
                                                    &mut history,
                                                    hysteresis_points,
                                                    major_point_states,
                                                    settle_trace,
                                                    steps_stats,
                                                    global_step_count,
                                                    &mut branch_accepted_points,
                                                    recorder,
                                                    output_dir,
                                                )? {
                                                    earliest_popped_field =
                                                        popped.snapshot.field_mT;
                                                    popped_count += 1;
                                                } else {
                                                    break;
                                                }
                                            }
                                            if let Some((cert_slot, cert_meta)) =
                                                history.latest().map(|(s, m)| (s, m.clone()))
                                            {
                                                restore_prev_state(
                                                    cert_slot,
                                                    backend_session,
                                                    current_m,
                                                    mtj_runtime,
                                                )?;
                                                cursor.rewind_to_field(cert_meta.snapshot.field_mT);
                                                *last_accepted_snapshot = Some(cert_meta.snapshot);
                                                let span = (earliest_popped_field
                                                    - cert_meta.snapshot.field_mT)
                                                    .abs();
                                                let shrunk_step = cursor.current_step_mT()
                                                    * planned_sup.adaptive_step.shrink_factor;
                                                let target_step = if span > 1.0e-9 {
                                                    (0.5 * span)
                                                        .min(shrunk_step)
                                                        .max(cursor.min_step_mT())
                                                } else {
                                                    shrunk_step.max(cursor.min_step_mT())
                                                };
                                                let (step_before, step_after) =
                                                    cursor.set_step_mT(target_step);
                                                bisecting_nucleation = true;
                                                locked_streak = 0;
                                                unprobed_locked_since_certified = history
                                                    .trailing_count(|m| !m.probed_or_not_locked);
                                                branch_rollbacks += 1;
                                                consecutive_rollbacks_at_locus += 1;
                                                flat_streak = 0;
                                                recovery_streak = 0;
                                                recorder.summary.rollbacks += 1;
                                                if step_after < step_before - 1.0e-12 {
                                                    recorder.summary.step_shrinks += 1;
                                                }
                                                recorder.summary.rejected_candidates += 1;
                                                recorder.emit(
                                                    Some(cursor.spec().branch_id),
                                                    variant_index,
                                                    minor_loop_index,
                                                    field_mT,
                                                    Some(step_before),
                                                    Some(step_after),
                                                    "overshoot_jump",
                                                    "rollback_and_shrink",
                                                    "step_shrunk",
                                                    build_event_metrics(
                                                        &esc_snap,
                                                        Some(&cert_meta.snapshot),
                                                        total_moment_am2,
                                                    ),
                                                    format!(
                                                        "Bisection rollback after saddle escape rewound {popped_count} unprobed locked point(s) to certified H={:.3} mT (dm={dm_from_prev:.4}); shrinking dH {step_before:.3} -> {step_after:.3} mT to resolve nucleation onset",
                                                        cert_meta.snapshot.field_mT
                                                    ),
                                                    None,
                                                );
                                                continue 'field_loop;
                                            }
                                        } else if cursor.can_shrink() {
                                            restore_prev_state(
                                                prev_slot,
                                                backend_session,
                                                current_m,
                                                mtj_runtime,
                                            )?;
                                            let (step_before, step_after) = cursor.shrink_step(
                                                planned_sup.adaptive_step.shrink_factor,
                                            );
                                            bisecting_nucleation = true;
                                            locked_streak = 0;
                                            branch_rollbacks += 1;
                                            consecutive_rollbacks_at_locus += 1;
                                            flat_streak = 0;
                                            recovery_streak = 0;
                                            recorder.summary.rollbacks += 1;
                                            recorder.summary.step_shrinks += 1;
                                            recorder.summary.rejected_candidates += 1;
                                            recorder.emit(
                                                Some(cursor.spec().branch_id),
                                                variant_index,
                                                minor_loop_index,
                                                field_mT,
                                                Some(step_before),
                                                Some(step_after),
                                                "overshoot_jump",
                                                "rollback_and_shrink",
                                                "step_shrunk",
                                                build_event_metrics(
                                                    &esc_snap,
                                                    Some(&prev_meta.snapshot),
                                                    total_moment_am2,
                                                ),
                                                format!(
                                                    "Bisection rollback after saddle escape (dm={dm_from_prev:.4}); shrinking dH {step_before:.3} -> {step_after:.3} mT to resolve nucleation onset"
                                                ),
                                                None,
                                            );
                                            continue 'field_loop;
                                        }
                                    }
                                }
                            }

                            cand_probed_or_not_locked = true;
                            cand = esc_cand;
                            cand_snapshot = esc_snap;
                            cand_m_parallel = cand_snapshot.m_parallel;
                        } else {
                            // Variational criterion not met -> restore bit-exact m_base (zero drift!).
                            backend_session.supervisor_restore_slot(
                                &plan.backend_plan,
                                probe_slot,
                                current_m,
                            )?;
                            let outcome = unescaped_probe_outcome(
                                stability.as_ref().map(|report| report.verdict),
                            );
                            if outcome == "minimum_certified" {
                                recorder.summary.minima_certified += 1;
                            }
                            cand_probed_or_not_locked = true;
                            let mut ev_metrics = build_event_metrics(
                                &cand_snapshot,
                                prev_entry.as_ref().map(|(_, m)| &m.snapshot),
                                total_moment_am2,
                            );
                            ev_metrics.e_base_j = Some(e_base_j);
                            ev_metrics.e_probe_j = last_probe_e_j;
                            ev_metrics.delta_e_tot_j = last_probe_e_j.map(|e| e - e_base_j);
                            let stability_message = match &stability {
                                Some(report) => {
                                    record_stability_metrics(&mut ev_metrics, report);
                                    format!(
                                        "smallest Hessian eigenvalue {:.4e} A/m (residual {:.1e}, tolerance {:.1e}): {}",
                                        report.lambda_min_apm,
                                        report.residual_apm,
                                        report.tolerance_apm,
                                        report.verdict.as_str()
                                    )
                                }
                                None => format!(
                                    "no stability test on this lane ({})",
                                    stability_unsupported.as_deref().unwrap_or("unavailable")
                                ),
                            };
                            let probe_message = last_probe_e_j.map_or_else(String::new, |e| {
                                format!(
                                    "; probe dE_tot={:.3e} J did not drop below -{accept_drop_j:.3e} J",
                                    e - e_base_j
                                )
                            });
                            recorder.emit(
                                Some(cursor.spec().branch_id),
                                variant_index,
                                minor_loop_index,
                                field_mT,
                                Some(cursor.current_step_mT()),
                                Some(cursor.current_step_mT()),
                                "saddle_lock_in",
                                last_probe_action,
                                outcome,
                                ev_metrics,
                                format!(
                                    "Kept m_base at H={field_mT:.3} mT: {stability_message}{probe_message}"
                                ),
                                None,
                            );
                        }
                    }
                } else if active_probe_enabled {
                    cand_probed_or_not_locked = false;
                }
            } else {
                locked_streak = 0;
            }
        }

        // -------------------------------------------------------------------
        // ACCEPT CANDIDATE POINT
        // -------------------------------------------------------------------
        consecutive_rollbacks_at_locus = 0;
        let accepted_still_anti_aligned = cand_is_anti_aligned_locked
            && (is_anti_aligned_saddle_locked(
                &cand_snapshot,
                cursor.spec().direction,
                u_H,
                cursor
                    .min_step_mT()
                    .min(cursor.spec().nominal_step_mT)
                    .max(1.0e-3),
                None,
                true,
            ) || is_hard_axis_unloading_saddle_locked(
                &cand_snapshot,
                cursor.spec().direction,
                u_H,
                uniform_uniaxial_easy_axis,
                None,
                true,
            ));
        if !accepted_still_anti_aligned {
            bisecting_nucleation = false;
        }

        if planned_sup.isothermal.is_some() {
            recorder.emit(
                Some(cursor.spec().branch_id),
                variant_index,
                minor_loop_index,
                field_mT,
                Some(cursor.current_step_mT()),
                Some(cursor.current_step_mT()),
                "isothermal",
                "isothermal_dwell",
                "accepted",
                build_event_metrics(
                    &cand_snapshot,
                    prev_entry.as_ref().map(|(_, m)| &m.snapshot),
                    total_moment_am2,
                ),
                format!(
                    "Accepted isothermal dwell point at H={field_mT:.3} mT (m_par={cand_m_parallel:.4})"
                ),
                None,
            );
        }

        // Save accepted state into the ring buffer (GPU D2D / CPU memcpy, zero alloc).
        let save_slot = history.next_save_slot();
        if mtj_session_active {
            if planned_sup.adaptive_step.enable_shrink
                || needs_branch_parent_states
                || field_every_n != u64::MAX
            {
                if let Some(runtime) = mtj_runtime.as_ref() {
                    *current_m = runtime.session.copy_final_m()?;
                }
                if let Some(ring) = backend_session.cpu_ring.as_mut() {
                    ring.save_slot(save_slot, current_m)?;
                }
            }
        } else {
            backend_session.supervisor_save_slot(&plan.backend_plan, save_slot, current_m)?;
        }
        let settle_trace_start = settle_trace.len();
        let steps_stats_start = steps_stats.len();
        let global_step_count_start = *global_step_count;

        let point_quality = hysteresis_point_quality(cand.status, &cand.trace);
        let point_non_converged = cand.non_converged;
        settle_trace.extend(cand.trace);
        append_stage_steps(steps_stats, global_step_count, cand.steps);
        *final_status = combine_run_status(*final_status, cand.status);

        let (m_oop, m_ip) = hysteresis_oop_ip_components(cand.m_avg, hysteresis_sample_normal());
        let snapshot_context = HysteresisSnapshotDecisionContext {
            point_idx,
            field_value_mT: field_mT,
            previous_field_value_mT: prev_entry.as_ref().map(|(_, m)| m.snapshot.field_mT),
            next_field_value_mT: None,
            m_parallel: cand_m_parallel,
            previous_m_parallel: prev_entry.as_ref().map(|(_, m)| m.snapshot.m_parallel),
            status: cand.status,
            non_converged: point_non_converged,
        };
        let snapshot_id =
            if should_store_hysteresis_snapshot(storage, snapshot_context) {
                Some(format!("hysteresis_point_{:03}", point_idx + 1))
            } else {
                None
            };

        let needs_host_m_now = snapshot_id.is_some()
            || needs_branch_parent_states
            || field_every_n != u64::MAX
            || (mtj_runtime.is_some() && !mtj_session_active)
            || (per_layer_magnetization_flag
                && matches!(plan.backend_plan, BackendPlanIR::FdmMultilayer(_)));
        if needs_host_m_now {
            if mtj_session_active {
                if let Some(runtime) = mtj_runtime.as_ref() {
                    *current_m = runtime.session.copy_final_m()?;
                }
            } else if cand.used_device_resident {
                backend_session
                    .sync_host_magnetization_if_device_resident(&plan.backend_plan, current_m)?;
            }
        }

        // Optional MTJ electrical probe on non-session MTJ runs.
        if !mtj_session_active {
            if let Some(runtime) = mtj_runtime.as_mut() {
                let (e_opt, v_opt, r_p_ref) = runtime.probe_state(current_m, H_ext)?;
                *mtj_r_p_ref_ohm = r_p_ref;
                cand.final_stats.mtj_electrical = e_opt.clone();
                cand.final_stats.vortex_core = v_opt.clone();
                cand.mtj_electrical = e_opt;
                cand.vortex_core = v_opt;
            }
        }
        if cand.per_layer_m_avg.is_none() && needs_host_m_now {
            cand.per_layer_m_avg =
                compute_per_layer_m_avg(&plan.backend_plan, current_m, averaging.weights.as_deref());
        }

        let snapshot_rel_path = snapshot_id
            .as_ref()
            .map(|id| PathBuf::from("hysteresis_snapshots").join(id));
        if let Some(snapshot_id) = snapshot_id.as_deref() {
            write_hysteresis_magnetization_snapshot(
                output_dir,
                snapshot_id,
                point_idx,
                field_mT,
                hysteresis_magnetization_grid(plan, current_m),
                current_m,
                &averaging.weighting,
                averaging.weights.as_deref(),
                storage
                    .map(|policy| policy.magnetization.as_str())
                    .unwrap_or("unspecified"),
                HysteresisSnapshotIndexMetadata {
                    branch_id: Some(cursor.spec().branch_id),
                    protocol_role: Some(cursor.spec().protocol_role),
                },
            )?;
        }
        history.push_saved(
            save_slot,
            SupervisedAcceptedMeta {
                snapshot: cand_snapshot,
                point_id: point_idx,
                probed_or_not_locked: cand_probed_or_not_locked,
                settle_trace_start,
                steps_stats_start,
                global_step_count_start,
                snapshot_rel_path,
            },
        );
        unprobed_locked_since_certified = history.trailing_count(|m| !m.probed_or_not_locked);

        let elec_ref = cand.mtj_electrical.as_ref();
        let vc_ref = cand.vortex_core.as_ref();
        let branch_ids = if branch_accepted_points == 0 {
            cursor
                .spec()
                .branch_ids_start
                .clone()
                .or_else(|| Some(vec![cursor.spec().branch_id.to_string()]))
        } else {
            Some(vec![cursor.spec().branch_id.to_string()])
        };
        let point = HysteresisPoint {
            point_id: point_idx,
            field_value_mT: field_mT,
            m_parallel: cand_m_parallel,
            m_oop,
            m_ip,
            m_avg: cand.m_avg,
            per_layer_m_avg: cand.per_layer_m_avg,
            status: point_quality.run_status.clone(),
            run_status: point_quality.run_status,
            settle_status: point_quality.settle_status,
            has_non_converged_steps: point_quality.has_non_converged_steps,
            terminal_settle_reason: point_quality.terminal_settle_reason,
            warning_count: point_quality.warning_count,
            snapshot_id,
            protocol_role: Some(cursor.spec().protocol_role.to_string()),
            segment_id: Some(cursor.spec().segment_id.clone()),
            loop_id: Some(cursor.spec().loop_id.clone()),
            branch_id: Some(cursor.spec().branch_id.to_string()),
            branch_ids,
            branch_index: Some(cursor.spec().branch_index),
            parent_branch_id: None,
            minor_loop_id: None,
            snapshot_resource_ref: None,
            snapshot_vector_resource_ref: None,
            snapshot_json_artifact_ref: None,
            snapshot_zarr_store_ref: None,
            snapshot_storage_format: None,
            field_vector_A_per_m: Some(H_ext),
            field_orientation: Some(hysteresis_point_field_orientation_value(orientation, u_H)),
            measurement_axis: Some(hysteresis_point_measurement_axis_value(measurement_axis)),
            field_display_unit: Some("mT".to_string()),
            is_reversal_field: None,
            reversal_index: None,
            recoil_start_point_id: None,
            adaptive_inserted: None,
            refinement_reason: None,
            refinement_parent_left_point_id: None,
            refinement_parent_right_point_id: None,
            mtj_resistance_ohm: elec_ref.map(|e| e.mtj_resistance_ohm),
            mtj_conductance_s: elec_ref.map(|e| e.mtj_conductance_s),
            mtj_voltage_v: elec_ref.map(|e| e.mtj_voltage_v),
            mtj_current_a: elec_ref.map(|e| e.mtj_current_a),
            mtj_tmr: elec_ref.map(|e| e.mtj_tmr_ratio),
            mtj_joule_power_w: elec_ref.map(|e| e.mtj_joule_power_w),
            mtj_breakdown_ratio: elec_ref.map(|e| e.mtj_breakdown_ratio),
            vortex_core_x_m: vc_ref.map(|v| v.x_m),
            vortex_core_y_m: vc_ref.map(|v| v.y_m),
            vortex_core_polarity: vc_ref.map(|v| v.polarity),
            vortex_core_chirality: vc_ref.map(|v| v.chirality),
            vortex_core_radius_m: vc_ref.map(|v| v.core_radius_m),
            vortex_core_local_energy_j: vc_ref.map(|v| v.core_local_energy_j),
            vortex_multi_core_detected: vc_ref.map(|v| v.multi_core_detected),
        };
        if let Some(states) = major_point_states.as_mut() {
            states.push(HysteresisMajorPointState {
                point: point.clone(),
                magnetization: current_m.clone(),
            });
        }
        hysteresis_points.push(point);
        cursor.commit_accepted_field(field_mT);
        branch_accepted_points += 1;
        recorder.summary.accepted_points += 1;
        *last_accepted_snapshot = Some(cand_snapshot);

        if write_progress_artifacts {
            let mut partial_metrics = calculate_metrics_with_saturation_result(
                hysteresis_points,
                initial_protocol,
                saturation,
                preparation_field_mT,
                &averaging.weighting,
                saturation_result,
            );
            attach_hysteresis_electrical_metrics(
                &mut partial_metrics,
                hysteresis_points,
                *mtj_r_p_ref_ohm,
                dc_bias_current,
                resolved_circuit_id,
            );
            attach_hysteresis_bias_provenance(&mut partial_metrics, resolved_bias);
            partial_metrics.auto_field_resolution = auto_field_resolution.cloned();
            write_hysteresis_progress_artifacts(
                output_dir,
                hysteresis_points,
                &partial_metrics,
                settle_trace,
                effective_adaptive_refinement,
                stage_id,
            )?;

            let published_step = steps_stats
                .last()
                .map(|step| step.step)
                .unwrap_or(*global_step_count);
            (*on_step)(StepUpdate {
                coupled_checkpoint: None,
                stats: StepStats {
                    step: published_step,
                    magnetization_source_step: Some(published_step),
                    magnetization_source_revision: Some(published_step),
                    mx: cand.m_avg[0],
                    my: cand.m_avg[1],
                    mz: cand.m_avg[2],
                    e_total: cand.final_stats.e_total,
                    ..cand.final_stats
                },
                grid: hysteresis_magnetization_grid(plan, current_m),
                fem_mesh_generation_id: fem_mesh_generation_id.clone(),
                magnetization: if field_every_n == u64::MAX {
                    None
                } else {
                    Some(current_m.iter().flat_map(|v| v.iter().copied()).collect())
                },
                preview_field: None,
                cached_preview_fields: None,
                hysteresis_field_m_t: Some(field_mT),
                hysteresis_point_index: Some(point_idx as u32),
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: true,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
        }

        // -------------------------------------------------------------------
        // DETECTOR 5: Smooth Step Recovery & Flat Plateau Accelerator (post-accept)
        // -------------------------------------------------------------------
        if planned_sup.adaptive_step.enable_grow && cursor.can_grow() && !bisecting_nucleation {
            if let Some((_, ref prev_meta)) = prev_entry {
                let check_struct =
                    planned_sup.isothermal.is_none() && planned_sup.energy_lyapunov_enabled;
                let nominal_step = cursor.spec().nominal_step_mT;
                let below_nominal = cursor.current_step_mT() < nominal_step - 1.0e-12;
                let is_flat = is_clean_flat_step(
                    &prev_meta.snapshot,
                    &cand_snapshot,
                    &planned_sup.adaptive_step,
                    total_moment_am2,
                    check_struct,
                    had_intervention,
                    cand.converged_step_1,
                );
                let is_recovery = below_nominal
                    && is_clean_recovery_step(
                        &prev_meta.snapshot,
                        &cand_snapshot,
                        &planned_sup.adaptive_step,
                        total_moment_am2,
                        check_struct,
                        had_intervention,
                        cand.converged_step_1,
                    );

                if is_flat {
                    flat_streak += 1;
                } else {
                    flat_streak = 0;
                }

                if below_nominal {
                    if is_recovery || is_flat {
                        recovery_streak += 1;
                        let dm_step = vector_diff_norm(cand_snapshot.m_avg, prev_meta.snapshot.m_avg);
                        let fast_post_transition = is_flat
                            || (cursor.current_step_mT() < 0.25 * nominal_step
                                && dm_step * 2.0 < 0.35 * planned_sup.adaptive_step.max_dm);
                        let needed = if fast_post_transition {
                            1
                        } else {
                            planned_sup.adaptive_step.flat_streak.clamp(1, 2)
                        };
                        if recovery_streak >= needed {
                            let factor = if fast_post_transition {
                                planned_sup.adaptive_step.grow_factor.max(2.0)
                            } else {
                                planned_sup.adaptive_step.grow_factor
                            };
                            let (step_before, step_after) =
                                cursor.grow_step_capped(factor, nominal_step);
                            if step_after > step_before + 1.0e-12 {
                                recovery_streak = 0;
                                recorder.summary.step_grows += 1;
                                recorder.emit(
                                    Some(cursor.spec().branch_id),
                                    variant_index,
                                    minor_loop_index,
                                    field_mT,
                                    Some(step_before),
                                    Some(step_after),
                                    "plateau_accelerator",
                                    "accelerate_step",
                                    "step_grown",
                                    build_event_metrics(
                                        &cand_snapshot,
                                        Some(&prev_meta.snapshot),
                                        total_moment_am2,
                                    ),
                                    format!(
                                        "Smooth post-transition recovery ({needed} clean small-jump steps); restoring dH {step_before:.3} -> {step_after:.3} mT toward nominal {nominal_step:.3} mT"
                                    ),
                                    None,
                                );
                            }
                        }
                    } else {
                        recovery_streak = 0;
                    }
                } else {
                    recovery_streak = 0;
                    if flat_streak >= planned_sup.adaptive_step.flat_streak {
                        let (step_before, step_after) =
                            cursor.grow_step(planned_sup.adaptive_step.grow_factor);
                        if step_after > step_before + 1.0e-12 {
                            flat_streak = 0;
                            recorder.summary.step_grows += 1;
                            recorder.emit(
                                Some(cursor.spec().branch_id),
                                variant_index,
                                minor_loop_index,
                                field_mT,
                                Some(step_before),
                                Some(step_after),
                                "plateau_accelerator",
                                "accelerate_step",
                                "step_grown",
                                build_event_metrics(
                                    &cand_snapshot,
                                    Some(&prev_meta.snapshot),
                                    total_moment_am2,
                                ),
                                format!(
                                    "Flat plateau detected ({} consecutive clean steps); accelerating dH {step_before:.3} -> {step_after:.3} mT",
                                    planned_sup.adaptive_step.flat_streak
                                ),
                                None,
                            );
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_planned_hysteresis_supervised_inner(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    fem_mesh_identity: Option<&crate::types::StageFemMeshIdentity>,
    until_seconds: f64,
    output_dir: &Path,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    backend_session: &mut HysteresisBackendSession,
    planned_sup: fullmag_ir::PlannedHysteresisSupervisorIR,
    prior_recorder: Option<crate::hysteresis_supervisor::HysteresisSupervisorRecorder>,
) -> Result<RunResult, RunError> {
    use crate::hysteresis_supervisor::{
        build_realism_advisory_payload, restart_auto_allowed_by_environment,
        total_magnetic_moment_am2, HysteresisSupervisorEventMetrics, HysteresisSupervisorRecorder,
    };
    use fullmag_ir::{ModelRealismPolicyIR, SupervisorBudgetIR};

    crate::validate_execution_plan_mechanics_support(plan)?;
    let mut performance = crate::run_performance_integration::start(
        problem,
        plan,
        output_dir,
        "hysteresis_numeric_callbacks",
    );
    let result = (|| {
        let (
            field_min_mT,
            field_max_mT,
            field_step_mT,
            field_values_mT,
            direction,
            orientation,
            measurement_axis,
            angular_family,
            initial_protocol,
            initial_state_ref,
            saturation,
            branch_mode,
            settle_pipeline,
            storage,
            field_schedule,
            schedule_refinements,
            adaptive_refinement,
            auto_field_schedule,
            minor_loops,
            record_electrical,
            per_layer_magnetization_flag,
            dc_bias_current,
            circuit_id,
            sampling,
        ) = if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            field_values_mT,
            direction,
            orientation,
            measurement_axis,
            angular_family,
            initial_protocol,
            initial_state_ref,
            saturation,
            branch_mode,
            settle_pipeline,
            storage,
            field_schedule,
            schedule_refinements,
            adaptive_refinement,
            auto_field_schedule,
            minor_loops,
            record_electrical,
            per_layer_magnetization,
            dc_bias_current,
            circuit_id,
            sampling,
            ..
        } = &problem.study
        {
            (
                field_min_mT,
                field_max_mT,
                field_step_mT,
                field_values_mT,
                direction,
                orientation,
                measurement_axis,
                angular_family,
                initial_protocol,
                initial_state_ref,
                saturation,
                branch_mode,
                settle_pipeline,
                storage,
                field_schedule,
                schedule_refinements,
                adaptive_refinement,
                auto_field_schedule,
                minor_loops,
                *record_electrical,
                *per_layer_magnetization,
                *dc_bias_current,
                circuit_id.as_deref(),
                sampling,
            )
        } else {
            return Err(RunError {
                message: "Expected Hysteresis study stage".to_string(),
            });
        };

        if dc_bias_current != 0.0 {
            for planned_step in materialize_settle_steps(settle_pipeline.as_ref()) {
                let control = settle_step_relaxation_control(&planned_step.step)?;
                if relaxation_algorithm_is_direct_minimizer(control.algorithm) {
                    return Err(RunError {
                        message: format!(
                            "{}: hysteresis with nonzero dc_bias_current={dc_bias_current:.3e} A forbids conservative direct minimizer '{}'; use damped LLG settle",
                            fullmag_plan::mtj::ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS,
                            control.algorithm.as_str()
                        ),
                    });
                }
            }
        }

        let mtj_electrical_active = match &plan.backend_plan {
            BackendPlanIR::FdmMultilayer(ml) => ml.mtj_transport.is_some(),
            BackendPlanIR::Fem(fem) => fem
                .mtj_interfaces
                .as_ref()
                .and_then(|m| m.tunnel_transport.as_ref())
                .is_some(),
            _ => false,
        } && (record_electrical || dc_bias_current != 0.0);

        let sampling_requests_vortex =
            crate::fdm::multilayer::outputs_request_vortex_core(&sampling.outputs)
                || sampling.table_autosave.as_ref().is_some_and(|t| {
                    t.quantities
                        .iter()
                        .any(|q| q == "vortex_core" || q.starts_with("vortex_core_"))
                })
                || sampling
                    .stage_autosave
                    .as_ref()
                    .and_then(|s| s.table.as_ref())
                    .is_some_and(|t| {
                        t.quantities
                            .iter()
                            .any(|q| q == "vortex_core" || q.starts_with("vortex_core_"))
                    });
        let track_vortex_in_hysteresis = sampling_requests_vortex
            || problem
                .problem_meta
                .runtime_metadata
                .contains_key("vortex_diagnostics");
        let hysteresis_vortex_params = if track_vortex_in_hysteresis {
            Some(match &plan.backend_plan {
                BackendPlanIR::FdmMultilayer(ml) => {
                    crate::fdm::multilayer::resolve_vortex_tracker_params(
                        ml,
                        Some(&problem.problem_meta.runtime_metadata),
                    )
                }
                _ => {
                    let (target_object_id, config) =
                        crate::fdm::multilayer::resolve_vortex_tracker_config(Some(
                            &problem.problem_meta.runtime_metadata,
                        ));
                    crate::fdm::multilayer::ResolvedVortexTrackerParams {
                        target_layer_index: 0,
                        target_object_id,
                        config,
                    }
                }
            })
        } else {
            None
        };
        let resolved_circuit_id: Option<String> = circuit_id.map(str::to_string).or_else(|| {
            match &plan.backend_plan {
                BackendPlanIR::FdmMultilayer(ml) => ml
                    .mtj_circuit
                    .as_ref()
                    .filter(|c| c.id != "__implicit_4t_probe__")
                    .map(|c| c.id.clone()),
                BackendPlanIR::Fem(fem) => fem
                    .mtj_interfaces
                    .as_ref()
                    .and_then(|m| m.tunnel_transport.as_ref())
                    .and_then(|tr| tr.external_circuit.as_ref())
                    .filter(|c| c.id != "__implicit_4t_probe__")
                    .map(|c| c.id.clone()),
                _ => None,
            }
        });
        let fem_mesh_generation_id =
            fem_mesh_identity.map(|identity| identity.generation_id().to_string());

        let u_H = hysteresis_field_axis(orientation.as_ref(), *direction);
        let u_meas = hysteresis_measurement_axis(measurement_axis, u_H, plan)?;

        let mut current_m = match &plan.backend_plan {
            BackendPlanIR::Fdm(fdm) => fdm.initial_magnetization.clone(),
            BackendPlanIR::FdmMultilayer(multilayer) => multilayer
                .layers
                .iter()
                .flat_map(|layer| layer.initial_magnetization.iter().copied())
                .collect(),
            BackendPlanIR::Fem(fem) => fem.initial_magnetization.clone(),
            _ => {
                return Err(RunError {
                    message: "Unsupported backend for hysteresis sweep".to_string(),
                });
            }
        };
        if initial_protocol == "checkpoint" {
            let Some(initial_state_ref) = initial_state_ref.as_deref() else {
                return Err(RunError {
                    message: "Hysteresis checkpoint start requires initial_state_ref".to_string(),
                });
            };
            current_m = load_hysteresis_checkpoint_magnetization(
                output_dir,
                initial_state_ref,
                current_m.len(),
            )?;
        }
        let family_initial_m = current_m.clone();

        // Pre-configure ring buffer slots & thermal pre-allocation ONCE before any session creation.
        backend_session.configure_supervisor(
            planned_sup.ring_buffer_slot_count,
            planned_sup.needs_thermal_prealloc,
            current_m.len(),
        )?;

        let mut hysteresis_points = Vec::new();
        let mut settle_trace = Vec::new();
        let mut steps_stats = Vec::new();
        let mut global_step_count = 0u64;
        let mut final_status = RunStatus::Completed;
        let mut final_execution_provenance = crate::types::ExecutionProvenance::default();
        let mut saturation_result: Option<HysteresisSaturationResult> = None;
        let mut stop_after_saturation_probe = false;
        let averaging = hysteresis_averaging_context(&plan.backend_plan);
        let total_moment_am2 =
            total_magnetic_moment_am2(&plan.backend_plan, averaging.weights.as_deref());
        let resolved_bias = resolve_hysteresis_bias(problem, &plan.backend_plan);

        let mut effective_field_min_mT = *field_min_mT;
        let mut effective_field_max_mT = *field_max_mT;
        let mut effective_field_step_mT = *field_step_mT;
        let mut effective_adaptive_refinement = adaptive_refinement.clone();
        let mut auto_field_resolution: Option<HysteresisAutoFieldResolution> = None;

        // Compose cleanly with auto_field_schedule (do not alter Layer-B saturation probe).
        if let Some(auto_cfg) = auto_field_schedule.as_ref() {
            let shared_family_axes: Option<Vec<[f64; 3]>> = angular_family
                .as_ref()
                .filter(|_| auto_cfg.angular_policy == "shared_envelope")
                .map(|family| {
                    let mut axes = vec![u_H];
                    for variant in &family.variants {
                        axes.push(hysteresis_field_axis(Some(&variant.orientation), None));
                    }
                    axes
                });
            let auto_run = resolve_hysteresis_auto_field_runtime(
                &plan.backend_plan,
                &fem_mesh_generation_id,
                problem,
                &current_m,
                u_H,
                shared_family_axes.as_deref(),
                resolved_bias.bias_field_mT,
                *field_min_mT,
                *field_max_mT,
                *field_step_mT,
                initial_protocol,
                branch_mode,
                saturation.as_ref(),
                effective_adaptive_refinement.as_ref(),
                auto_cfg,
                settle_pipeline.as_ref(),
                until_seconds,
                display_selection,
                interrupt_requested,
                initial_snapshot,
                on_step,
                &mut performance,
                backend_session,
            )?;
            effective_field_min_mT = Some(auto_run.resolution.resolved_field_min_mT);
            effective_field_max_mT = Some(auto_run.resolution.resolved_field_max_mT);
            effective_field_step_mT = Some(auto_run.resolution.resolved_field_step_mT);
            if effective_adaptive_refinement.is_none()
                && !planned_sup.suppress_auto_posthoc_refinement
            {
                effective_adaptive_refinement = auto_run.synthesized_adaptive_refinement;
            }
            final_status = combine_run_status(final_status, auto_run.status);
            merge_hysteresis_execution_provenance(
                &mut final_execution_provenance,
                &auto_run.execution_provenance,
            );
            append_stage_steps(&mut steps_stats, &mut global_step_count, auto_run.steps);
            settle_trace.extend(auto_run.trace);
            if saturation.is_none() && auto_run.saturation_result.is_some() {
                saturation_result = auto_run.saturation_result;
            }
            auto_field_resolution = Some(auto_run.resolution);
        }

        let sweep_plan = materialize_hysteresis_field_plan(
            effective_field_min_mT,
            effective_field_max_mT,
            effective_field_step_mT,
            field_values_mT.as_deref(),
            field_schedule.as_ref(),
            schedule_refinements.as_deref(),
            branch_mode,
        );
        let sweep_values_mT: Vec<f64> =
            sweep_plan.iter().map(|entry| entry.field_value_mT).collect();
        let branch_specs = build_supervised_branch_specs(
            &sweep_plan,
            effective_field_min_mT,
            effective_field_max_mT,
            effective_field_step_mT,
            field_values_mT.as_deref(),
            field_schedule.as_ref(),
            schedule_refinements.as_deref(),
            minor_loops.as_deref(),
            branch_mode,
            &planned_sup.adaptive_step,
        );
        let mut nominal_total_points: usize = branch_specs
            .iter()
            .map(|b| b.nominal_point_count)
            .sum();

        let mut recorder = match prior_recorder {
            Some(prev) => HysteresisSupervisorRecorder::from_prior_restart(prev, &planned_sup),
            None => HysteresisSupervisorRecorder::new(&planned_sup, output_dir)?,
        };
        let initial_field_mT = branch_specs.first().map(|b| b.start_mT).unwrap_or(0.0);
        recorder.emit_preflight_events(&planned_sup, initial_field_mT);

        let needs_branch_parent_states = minor_loops.is_some()
            || effective_adaptive_refinement
                .as_ref()
                .is_some_and(|policy| policy.enabled);
        let mut major_point_states = needs_branch_parent_states.then(Vec::new);
        let mut preparation_field_mT = hysteresis_preparation_field_mT(
            initial_protocol,
            saturation.as_ref(),
            &sweep_values_mT,
        );

        let mut device_state_synced = false;
        if matches!(
            initial_protocol.as_str(),
            "positive_saturation" | "negative_saturation"
        ) && saturation.is_some()
        {
            let sign = if initial_protocol == "negative_saturation" {
                -1.0
            } else {
                1.0
            };
            let probe_run = run_hysteresis_saturation_probe(
                &plan.backend_plan,
                &fem_mesh_generation_id,
                problem,
                &current_m,
                u_H,
                sign,
                saturation.as_ref().expect("checked saturation is present"),
                settle_pipeline.as_ref(),
                until_seconds,
                display_selection,
                interrupt_requested,
                initial_snapshot,
                on_step,
                &mut performance,
                backend_session,
            )?;
            current_m = probe_run.final_magnetization;
            final_status = probe_run.status;
            merge_hysteresis_execution_provenance(
                &mut final_execution_provenance,
                &probe_run.execution_provenance,
            );
            preparation_field_mT = probe_run.result.preparation_field_mT;
            append_stage_steps(&mut steps_stats, &mut global_step_count, probe_run.steps);
            settle_trace.extend(probe_run.trace);
            stop_after_saturation_probe = saturation_probe_should_stop_stage(
                saturation.as_ref().expect("checked saturation is present"),
                &probe_run.result,
            );
            saturation_result = Some(probe_run.result);
            device_state_synced =
                backend_session.has_active_persistent_device_backend(&plan.backend_plan);
        } else if let Some(prep_field_mT) = preparation_field_mT {
            if planned_sup.isothermal.is_none() {
                let preparation_field_Apm = field_mT_to_h_apm(prep_field_mT);
                let solve_res = run_settle_at_field_with_session(
                    &plan.backend_plan,
                    &fem_mesh_generation_id,
                    problem,
                    &current_m,
                    hysteresis_applied_field(
                        preparation_field_Apm,
                        u_H,
                        resolved_bias.bias_h_apm,
                    ),
                    Some(HysteresisProgressContext {
                        point_idx: None,
                        field_m_t: prep_field_mT,
                        point_role: "preparation",
                        branch_id: None,
                    }),
                    settle_pipeline.as_ref(),
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    initial_snapshot,
                    on_step,
                    &mut performance,
                    backend_session,
                )?;
                final_status = solve_res.executed_run.result.status;
                merge_hysteresis_execution_provenance(
                    &mut final_execution_provenance,
                    &solve_res.executed_run.provenance,
                );
                append_stage_steps(
                    &mut steps_stats,
                    &mut global_step_count,
                    solve_res.executed_run.result.steps.clone(),
                );
                settle_trace.extend(solve_res.trace);
                current_m = solve_res.executed_run.result.final_magnetization.clone();
                device_state_synced =
                    backend_session.has_active_persistent_device_backend(&plan.backend_plan);
            }
        }

        let mut mtj_runtime: Option<HysteresisMtjRuntime> = if mtj_electrical_active {
            match &plan.backend_plan {
                BackendPlanIR::FdmMultilayer(ref multilayer) => Some(HysteresisMtjRuntime::create(
                    problem,
                    multilayer,
                    &current_m,
                    settle_pipeline.as_ref(),
                    dc_bias_current,
                    circuit_id,
                    track_vortex_in_hysteresis,
                )?),
                BackendPlanIR::Fem(ref fem_plan) => Some(HysteresisMtjRuntime::create_fem(
                    problem,
                    fem_plan,
                    &current_m,
                    settle_pipeline.as_ref(),
                    dc_bias_current,
                    circuit_id,
                    track_vortex_in_hysteresis,
                )?),
                _ => None,
            }
        } else {
            None
        };
        let mut mtj_r_p_ref_ohm = 0.0_f64;
        let mut last_accepted_snapshot = None;
        let mut unescaped_lock_in_hit_budget = false;

        if !stop_after_saturation_probe {
            let restart_auto_armed = planned_sup.budget.max_restarts > 0
                && (planned_sup.grains_policy == ModelRealismPolicyIR::RestartAuto
                    || planned_sup.nucleation_spot_policy == ModelRealismPolicyIR::RestartAuto)
                && restart_auto_allowed_by_environment();
            for spec in branch_specs {
                run_supervised_branch(
                    spec,
                    &planned_sup,
                    &mut recorder,
                    plan,
                    &fem_mesh_generation_id,
                    problem,
                    output_dir,
                    u_H,
                    u_meas,
                    resolved_bias,
                    &averaging,
                    total_moment_am2,
                    orientation.as_ref(),
                    measurement_axis,
                    initial_protocol,
                    saturation.as_ref(),
                    preparation_field_mT,
                    saturation_result.as_ref(),
                    auto_field_resolution.as_ref(),
                    storage.as_ref(),
                    settle_pipeline.as_ref(),
                    effective_adaptive_refinement.as_ref(),
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    stage_id,
                    on_step,
                    &mut performance,
                    backend_session,
                    hysteresis_vortex_params.as_ref(),
                    &mut mtj_runtime,
                    &mut mtj_r_p_ref_ohm,
                    dc_bias_current,
                    resolved_circuit_id.as_deref(),
                    per_layer_magnetization_flag,
                    needs_branch_parent_states,
                    None,
                    None,
                    true,
                    &mut current_m,
                    &mut device_state_synced,
                    &mut hysteresis_points,
                    &mut settle_trace,
                    &mut steps_stats,
                    &mut global_step_count,
                    &mut major_point_states,
                    &mut final_status,
                    &mut final_execution_provenance,
                    &mut last_accepted_snapshot,
                    &mut unescaped_lock_in_hit_budget,
                )?;
                if final_status != RunStatus::Completed {
                    break;
                }
                if unescaped_lock_in_hit_budget && restart_auto_armed {
                    break;
                }
            }

            // Standalone `restart_auto` (capped at `max_restarts = 1`) when unescaped lock-in persists.
            let wants_restart = unescaped_lock_in_hit_budget
                && planned_sup.budget.max_restarts > 0
                && (planned_sup.grains_policy == ModelRealismPolicyIR::RestartAuto
                    || planned_sup.nucleation_spot_policy == ModelRealismPolicyIR::RestartAuto);
            if wants_restart && final_status == RunStatus::Completed {
                if restart_auto_allowed_by_environment() {
                    recorder.summary.restarts += 1;
                    let restart_field = hysteresis_points
                        .last()
                        .map(|p| p.field_value_mT)
                        .unwrap_or(0.0);
                    recorder.emit(
                        None,
                        None,
                        None,
                        restart_field,
                        None,
                        None,
                        "realism_restart",
                        "restart_with_realism",
                        "aborted_for_realism_restart",
                        HysteresisSupervisorEventMetrics::default(),
                        "Ideal-symmetry lock-in persisted past probe budget; restarting from point 0 with preflight realism lowered (max_restarts=1)",
                        None,
                    );
                    let mut restarted_problem = problem.clone();
                    if let StudyIR::Hysteresis {
                        supervisor: Some(ref mut sup_ir),
                        ..
                    } = restarted_problem.study
                    {
                        if planned_sup.grains_policy == ModelRealismPolicyIR::RestartAuto {
                            sup_ir.grains_policy = Some(ModelRealismPolicyIR::PreflightAuto);
                            if sup_ir.grains_preset.is_none() {
                                sup_ir.grains_preset = planned_sup.grains_preset.clone();
                            }
                        }
                        if planned_sup.nucleation_spot_policy == ModelRealismPolicyIR::RestartAuto {
                            sup_ir.nucleation_spot_policy =
                                Some(ModelRealismPolicyIR::PreflightAuto);
                            if sup_ir.nucleation_spot.is_none() {
                                sup_ir.nucleation_spot = planned_sup.nucleation_spot.clone();
                            }
                        }
                        sup_ir.budget = Some(SupervisorBudgetIR {
                            max_restarts: 0,
                            ..planned_sup.budget.clone()
                        });
                    }
                    let restarted_plan =
                        fullmag_plan::plan(&restarted_problem).map_err(|err| RunError {
                            message: format!(
                                "Hysteresis supervisor restart_auto re-planning failed: {err}"
                            ),
                        })?;
                    let restarted_sup = restarted_plan
                        .hysteresis_supervisor()
                        .cloned()
                        .ok_or_else(|| RunError {
                            message: "Restarted hysteresis plan missing resolved supervisor"
                                .to_string(),
                        })?;
                    let mut fresh_session = HysteresisBackendSession::new();
                    fresh_session.live_field_min_interval = backend_session.live_field_min_interval;
                    let restarted_stage_asset =
                        crate::types::StageFemMeshAsset::build_from_backend_plan(
                            &restarted_plan.backend_plan,
                        );
                    clean_hysteresis_output_dir_for_restart(output_dir)?;
                    return run_planned_hysteresis_supervised_inner(
                        &restarted_problem,
                        &restarted_plan,
                        restarted_stage_asset.as_ref().map(|a| &a.identity).or(fem_mesh_identity),
                        until_seconds,
                        output_dir,
                        field_every_n,
                        display_selection,
                        interrupt_requested,
                        initial_snapshot,
                        stage_id,
                        on_step,
                        &mut fresh_session,
                        restarted_sup,
                        Some(recorder),
                    );
                } else {
                    recorder.summary.advisories += 1;
                    recorder.emit(
                        None,
                        None,
                        None,
                        hysteresis_points.last().map(|p| p.field_value_mT).unwrap_or(0.0),
                        None,
                        None,
                        "realism_restart",
                        "advise",
                        "advisory",
                        HysteresisSupervisorEventMetrics::default(),
                        "CAS-pinned session cannot mutate inputs in-place for restart_auto; launch a comparison variant with realism enabled",
                        Some(build_realism_advisory_payload(
                            &planned_sup,
                            vec![
                                "Unescaped saddle lock-in hit probe budget under restart_auto in CAS-pinned environment".to_string(),
                            ],
                        )),
                    );
                }
            }

            // Sync final host magnetization ONCE after primary sweep completes.
            if let Some(runtime) = mtj_runtime.as_ref().filter(|rt| rt.settle_on_session) {
                current_m = runtime.session.copy_final_m()?;
            } else if device_state_synced {
                backend_session
                    .sync_host_magnetization_if_device_resident(&plan.backend_plan, &mut current_m)?;
            }
        }

        let mut metrics = calculate_metrics_with_saturation_result(
            &hysteresis_points,
            initial_protocol,
            saturation.as_ref(),
            preparation_field_mT,
            &averaging.weighting,
            saturation_result.as_ref(),
        );
        attach_hysteresis_electrical_metrics(
            &mut metrics,
            &hysteresis_points,
            mtj_r_p_ref_ohm,
            dc_bias_current,
            resolved_circuit_id.as_deref(),
        );
        attach_hysteresis_bias_provenance(&mut metrics, resolved_bias);
        metrics.auto_field_resolution = auto_field_resolution.clone();

        annotate_hysteresis_points_for_artifact(&mut hysteresis_points, stage_id);
        if let Some(states) = major_point_states.as_mut() {
            for state in states {
                if let Some(annotated) = hysteresis_points
                    .iter()
                    .find(|point| point.point_id == state.point.point_id)
                {
                    state.point = annotated.clone();
                }
            }
        }

        write_hysteresis_progress_artifacts(
            output_dir,
            &hysteresis_points,
            &metrics,
            &settle_trace,
            effective_adaptive_refinement.as_ref(),
            stage_id,
        )?;

        // Angular family variants (also supervised when present).
        let mut angular_family_variant_runs: Vec<(String, HysteresisAngularFamilyVariantRun)> =
            Vec::new();
        if !stop_after_saturation_probe {
            if let Some(family) = angular_family.as_ref() {
                let active_variant_id =
                    active_hysteresis_angular_variant_id(family, orientation.as_ref());
                for (variant_idx, variant) in family.variants.iter().enumerate() {
                    if active_variant_id
                        .as_deref()
                        .is_some_and(|active_id| active_id == variant.variant_id)
                    {
                        continue;
                    }
                    let variant_dir_name = sanitize_hysteresis_variant_id(&variant.variant_id);
                    let variant_dir = output_dir
                        .join("hysteresis_angular_family")
                        .join(&variant_dir_name);
                    fs::create_dir_all(&variant_dir).map_err(|error| RunError {
                        message: format!(
                            "Failed to create hysteresis angular-family variant directory '{}': {}",
                            variant_dir.display(),
                            error
                        ),
                    })?;
                    let variant_u_H = hysteresis_field_axis(Some(&variant.orientation), None);
                    let variant_meas_axis = variant
                        .measurement_axis
                        .as_ref()
                        .unwrap_or(measurement_axis);
                    let variant_u_meas =
                        hysteresis_measurement_axis(variant_meas_axis, variant_u_H, plan)?;
                    let (v_min, v_max, v_step) = if let Some(auto_cfg) = auto_field_schedule
                        .as_ref()
                        .filter(|cfg| cfg.angular_policy == "per_variant")
                    {
                        let variant_auto = resolve_hysteresis_auto_field_runtime(
                            &plan.backend_plan,
                            &fem_mesh_generation_id,
                            problem,
                            &family_initial_m,
                            variant_u_H,
                            None,
                            resolved_bias.bias_field_mT,
                            *field_min_mT,
                            *field_max_mT,
                            *field_step_mT,
                            initial_protocol,
                            branch_mode,
                            saturation.as_ref(),
                            effective_adaptive_refinement.as_ref(),
                            auto_cfg,
                            settle_pipeline.as_ref(),
                            until_seconds,
                            display_selection,
                            interrupt_requested,
                            false,
                            on_step,
                            &mut performance,
                            backend_session,
                        )?;
                        final_status = combine_run_status(final_status, variant_auto.status);
                        merge_hysteresis_execution_provenance(
                            &mut final_execution_provenance,
                            &variant_auto.execution_provenance,
                        );
                        append_stage_steps(
                            &mut steps_stats,
                            &mut global_step_count,
                            variant_auto.steps,
                        );
                        (
                            Some(variant_auto.resolution.resolved_field_min_mT),
                            Some(variant_auto.resolution.resolved_field_max_mT),
                            Some(variant_auto.resolution.resolved_field_step_mT),
                        )
                    } else {
                        (
                            effective_field_min_mT,
                            effective_field_max_mT,
                            effective_field_step_mT,
                        )
                    };
                    let variant_sweep_plan = materialize_hysteresis_field_plan(
                        v_min,
                        v_max,
                        v_step,
                        field_values_mT.as_deref(),
                        field_schedule.as_ref(),
                        schedule_refinements.as_deref(),
                        branch_mode,
                    );
                    let variant_specs = build_supervised_branch_specs(
                        &variant_sweep_plan,
                        v_min,
                        v_max,
                        v_step,
                        field_values_mT.as_deref(),
                        field_schedule.as_ref(),
                        schedule_refinements.as_deref(),
                        None,
                        branch_mode,
                        &planned_sup.adaptive_step,
                    );
                    nominal_total_points += variant_specs
                        .iter()
                        .map(|b| b.nominal_point_count)
                        .sum::<usize>();
                    let mut variant_m = family_initial_m.clone();
                    let mut variant_synced = false;
                    let mut variant_points = Vec::new();
                    let mut variant_trace = Vec::new();
                    let mut variant_steps = Vec::new();
                    let mut variant_step_count = 0u64;
                    let mut variant_status = RunStatus::Completed;
                    let mut variant_prov = crate::types::ExecutionProvenance::default();
                    let mut variant_last_snap = None;
                    let mut variant_lock_flag = false;
                    let mut variant_mtj: Option<HysteresisMtjRuntime> = None;
                    let mut variant_rp = 0.0;
                    let mut variant_parent_states = None;

                    for v_spec in variant_specs {
                        run_supervised_branch(
                            v_spec,
                            &planned_sup,
                            &mut recorder,
                            plan,
                            &fem_mesh_generation_id,
                            problem,
                            &variant_dir,
                            variant_u_H,
                            variant_u_meas,
                            resolved_bias,
                            &averaging,
                            total_moment_am2,
                            Some(&variant.orientation),
                            variant_meas_axis,
                            "angular_family_variant",
                            None,
                            None,
                            None,
                            None,
                            storage.as_ref(),
                            settle_pipeline.as_ref(),
                            None,
                            until_seconds,
                            field_every_n,
                            display_selection,
                            interrupt_requested,
                            stage_id,
                            on_step,
                            &mut performance,
                            backend_session,
                            None,
                            &mut variant_mtj,
                            &mut variant_rp,
                            0.0,
                            None,
                            per_layer_magnetization_flag,
                            false,
                            Some(variant_idx as u32),
                            None,
                            false,
                            &mut variant_m,
                            &mut variant_synced,
                            &mut variant_points,
                            &mut variant_trace,
                            &mut variant_steps,
                            &mut variant_step_count,
                            &mut variant_parent_states,
                            &mut variant_status,
                            &mut variant_prov,
                            &mut variant_last_snap,
                            &mut variant_lock_flag,
                        )?;
                    }
                    let mut v_metrics = calculate_metrics_with_weighting(
                        &variant_points,
                        "angular_family_variant",
                        None,
                        None,
                        &averaging.weighting,
                    );
                    attach_hysteresis_bias_provenance(&mut v_metrics, resolved_bias);
                    annotate_hysteresis_points_for_artifact(&mut variant_points, stage_id);
                    write_hysteresis_progress_artifacts(
                        &variant_dir,
                        &variant_points,
                        &v_metrics,
                        &variant_trace,
                        None,
                        stage_id,
                    )?;
                    final_status = combine_run_status(final_status, variant_status);
                    merge_hysteresis_execution_provenance(
                        &mut final_execution_provenance,
                        &variant_prov,
                    );
                    append_stage_steps(
                        &mut steps_stats,
                        &mut global_step_count,
                        variant_steps.clone(),
                    );
                    angular_family_variant_runs.push((
                        variant.variant_id.clone(),
                        HysteresisAngularFamilyVariantRun {
                            point_count: variant_points.len(),
                            points_path: format!(
                                "hysteresis_angular_family/{variant_dir_name}/hysteresis_points.json"
                            ),
                            metrics_path: format!(
                                "hysteresis_angular_family/{variant_dir_name}/hysteresis_metrics.json"
                            ),
                            settle_trace_path: format!(
                                "hysteresis_angular_family/{variant_dir_name}/hysteresis_settle_trace.json"
                            ),
                            status: variant_status,
                            steps: variant_steps,
                            execution_provenance: variant_prov,
                        },
                    ));
                }
            }
        }

        // Explicitly user-authored post-hoc adaptive_refinement remains respected.
        if !stop_after_saturation_probe {
            if let (Some(policy), Some(states)) = (
                effective_adaptive_refinement.as_ref(),
                major_point_states.as_deref(),
            ) {
                let adaptive_run = run_hysteresis_adaptive_refinement(
                    policy,
                    states,
                    plan,
                    &fem_mesh_generation_id,
                    problem,
                    output_dir,
                    u_H,
                    u_meas,
                    &averaging,
                    storage.as_ref(),
                    settle_pipeline.as_ref(),
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    stage_id,
                    on_step,
                    &mut performance,
                    backend_session,
                )?;
                final_status = combine_run_status(final_status, adaptive_run.status);
                merge_hysteresis_execution_provenance(
                    &mut final_execution_provenance,
                    &adaptive_run.execution_provenance,
                );
                if policy.include_in_metrics {
                    let metric_points = hysteresis_points_with_adaptive_refinement(
                        &hysteresis_points,
                        &adaptive_run.artifact.points,
                    );
                    metrics = calculate_metrics_with_saturation_result(
                        &metric_points,
                        initial_protocol,
                        saturation.as_ref(),
                        preparation_field_mT,
                        &averaging.weighting,
                        saturation_result.as_ref(),
                    );
                    attach_hysteresis_electrical_metrics(
                        &mut metrics,
                        &metric_points,
                        mtj_r_p_ref_ohm,
                        dc_bias_current,
                        resolved_circuit_id.as_deref(),
                    );
                    attach_hysteresis_bias_provenance(&mut metrics, resolved_bias);
                    metrics.auto_field_resolution = auto_field_resolution.clone();
                    write_hysteresis_json_artifact(output_dir, "hysteresis_metrics.json", &metrics)?;
                }
                append_stage_steps(&mut steps_stats, &mut global_step_count, adaptive_run.steps);
                write_hysteresis_json_artifact(
                    output_dir,
                    "hysteresis_adaptive_refinement.json",
                    &adaptive_run.artifact,
                )?;
            }
        }

        if !stop_after_saturation_probe {
            if let Some(minor_loops) = minor_loops.as_deref() {
                let artifact = if let Some(states) = major_point_states.as_deref() {
                    let minor_run = run_hysteresis_minor_loops(
                        minor_loops,
                        states,
                        plan,
                        &fem_mesh_generation_id,
                        problem,
                        output_dir,
                        u_H,
                        u_meas,
                        &averaging,
                        storage.as_ref(),
                        settle_pipeline.as_ref(),
                        until_seconds,
                        field_every_n,
                        display_selection,
                        interrupt_requested,
                        stage_id,
                        on_step,
                        &mut performance,
                        backend_session,
                    )?;
                    final_status = combine_run_status(final_status, minor_run.status);
                    merge_hysteresis_execution_provenance(
                        &mut final_execution_provenance,
                        &minor_run.execution_provenance,
                    );
                    append_stage_steps(&mut steps_stats, &mut global_step_count, minor_run.steps);
                    minor_run.loops
                } else {
                    build_hysteresis_minor_loops(minor_loops, &hysteresis_points, stage_id)
                };
                if let Ok(json) = serde_json::to_string_pretty(&artifact) {
                    fs::write(output_dir.join("hysteresis_minor_loops.json"), json).ok();
                }
            }
        }

        if let Some(saturation_result) = saturation_result {
            if let Ok(json) = serde_json::to_string_pretty(&saturation_result) {
                fs::write(output_dir.join("hysteresis_saturation.json"), json).ok();
            }
        }
        if let Some(family) = angular_family.as_ref() {
            let artifact = build_hysteresis_angular_family_artifact(
                family,
                orientation.as_ref(),
                measurement_axis,
                &hysteresis_points,
                &angular_family_variant_runs,
                stage_id,
            );
            write_hysteresis_json_artifact(
                output_dir,
                "hysteresis_angular_family.json",
                &artifact,
            )?;
        }
        if (record_electrical || track_vortex_in_hysteresis) && !hysteresis_points.is_empty() {
            write_hysteresis_electrical_observables_zarr(output_dir, &hysteresis_points)?;
        }

        // Persist finalized supervisor log + summary and link from execution provenance.
        recorder.summary.estimated_points_saved =
            (nominal_total_points as i64) - (recorder.summary.accepted_points as i64);
        recorder.flush_artifacts()?;
        final_execution_provenance.hysteresis_supervisor = Some(recorder.summary.clone());

        finalize_hysteresis_execution_provenance(problem, &mut final_execution_provenance)?;
        write_hysteresis_json_artifact(
            output_dir,
            "hysteresis_execution_provenance.json",
            &final_execution_provenance,
        )?;

        if mtj_electrical_active {
            let mut hysteresis_executed = ExecutedRun {
                result: RunResult {
                    status: final_status,
                    steps: steps_stats.clone(),
                    final_magnetization: current_m.clone(),
                    completion: None,
                },
                initial_magnetization: family_initial_m,
                field_snapshots: Vec::new(),
                field_snapshot_count: 0,
                auxiliary_artifacts: Vec::new(),
                provenance: final_execution_provenance.clone(),
            };
            crate::attach_plan_integrator_resolution(&mut hysteresis_executed, plan);
            crate::physics_graph_execution::attach_executed_module_ids(
                problem,
                &mut hysteresis_executed,
            )?;
            crate::artifacts::write_artifacts(
                output_dir,
                problem,
                plan,
                &hysteresis_executed,
                None,
            )
            .map_err(|error| RunError {
                message: format!("Failed to write MTJ hysteresis metadata artifacts: {error}"),
            })?;
        }

        Ok(RunResult {
            status: final_status,
            steps: steps_stats,
            final_magnetization: current_m,
            completion: None,
        })
    })();
    crate::run_performance_integration::finish(&mut performance, &result);
    result
}

struct HysteresisMtjSettledPoint {
    status: RunStatus,
    trace: Vec<HysteresisSettleTraceEntry>,
    steps: Vec<StepStats>,
    final_stats: StepStats,
    per_layer_m_avg: BTreeMap<String, [f64; 3]>,
    r_p_ref_ohm: f64,
    provenance: crate::types::ExecutionProvenance,
}

struct HysteresisMtjRuntime {
    session: crate::mtj_sweeps::MtjSweepSession,
    point_circuit: fullmag_ir::mtj::ResolvedFdmExternalCircuitIR,
    settle_on_session: bool,
    single_step: Option<SettleStepIR>,
    track_vortex: bool,
}

impl HysteresisMtjRuntime {
    fn create(
        problem: &ProblemIR,
        multilayer: &fullmag_ir::FdmMultilayerPlanIR,
        initial_m: &[[f64; 3]],
        settle_pipeline: Option<&SettlePipelineIR>,
        dc_bias_current: f64,
        circuit_id: Option<&str>,
        track_vortex: bool,
    ) -> Result<Self, RunError> {
        let base_circ = multilayer.mtj_circuit.clone().ok_or_else(|| RunError {
            message: "MTJ electrical hysteresis requires a resolved ExternalCircuit in FdmMultilayerPlanIR".to_string(),
        })?;
        if let Some(cid) = circuit_id {
            if base_circ.id != cid && base_circ.id != "__implicit_4t_probe__" {
                return Err(RunError {
                    message: format!(
                        "Hysteresis requested circuit_id='{cid}' but plan resolved '{}'",
                        base_circ.id
                    ),
                });
            }
        }
        let mut point_circuit = base_circ;
        point_circuit.rf_enabled = false;
        point_circuit.rf_power_dbm = None;
        point_circuit.rf_v_th_peak_v = 0.0;
        point_circuit.dc_envelope = None;
        point_circuit.field_line_ext_current_a = None;
        point_circuit.field_line_ext_envelope = None;
        if dc_bias_current != 0.0 {
            point_circuit.dc_source_kind = fullmag_ir::mtj::MtjDcSourceKindIR::Current;
            point_circuit.dc_bias_si = dc_bias_current;
        } else {
            point_circuit.dc_source_kind = fullmag_ir::mtj::MtjDcSourceKindIR::None;
            point_circuit.dc_bias_si = 0.0;
        }

        let planned_steps = materialize_settle_steps(settle_pipeline);
        let single_damped = if planned_steps.len() == 1 {
            let step = &planned_steps[0].step;
            let control = settle_step_relaxation_control(step)?;
            if control.algorithm == RelaxationAlgorithmIR::LlgOverdamped {
                Some(step.clone())
            } else {
                None
            }
        } else {
            None
        };

        let (settle_on_session, pure_damping, alpha_override, explicit_dt) =
            if let Some(ref step) = single_damped {
                let pure_damping = matches!(
                    step,
                    SettleStepIR::Relax { method, .. } if method == "llg_overdamped"
                );
                let alpha = match step {
                    SettleStepIR::Relax { alpha, .. } => Some(*alpha),
                    SettleStepIR::DynamicsSettle { damping, .. } => Some(*damping),
                    SettleStepIR::Minimize { .. } => None,
                };
                let dt = settle_step_timestep_s(step);
                (true, pure_damping, alpha, dt)
            } else {
                (false, false, None, None)
            };

        let mut init_ml = multilayer.clone();
        init_ml.mtj_circuit = Some(point_circuit.clone());
        if let Some(dt) = explicit_dt.filter(|v| v.is_finite() && *v > 0.0) {
            init_ml.fixed_timestep = Some(dt);
        }
        let mut offset = 0usize;
        for layer in &mut init_ml.layers {
            let count = layer.initial_magnetization.len();
            if let Some(slice) = initial_m.get(offset..offset + count) {
                layer.initial_magnetization = slice.to_vec();
            }
            offset += count;
        }

        let session = crate::mtj_sweeps::MtjSweepSession::create(
            problem,
            &init_ml,
            pure_damping,
            alpha_override,
            track_vortex,
            false,
        )?;
        Ok(Self {
            session,
            point_circuit,
            settle_on_session,
            single_step: single_damped,
            track_vortex,
        })
    }

    fn create_fem(
        problem: &ProblemIR,
        fem_plan: &fullmag_ir::FemPlanIR,
        initial_m: &[[f64; 3]],
        settle_pipeline: Option<&SettlePipelineIR>,
        dc_bias_current: f64,
        circuit_id: Option<&str>,
        track_vortex: bool,
    ) -> Result<Self, RunError> {
        let base_circ = fem_plan
            .mtj_interfaces
            .as_ref()
            .and_then(|m| m.tunnel_transport.as_ref())
            .and_then(|tr| tr.external_circuit.as_ref())
            .cloned()
            .ok_or_else(|| RunError {
                message: "FEM MTJ electrical hysteresis requires a resolved ExternalCircuit in FemPlanIR".to_string(),
            })?;
        if let Some(cid) = circuit_id {
            if base_circ.id != cid && base_circ.id != "__implicit_4t_probe__" {
                return Err(RunError {
                    message: format!(
                        "Hysteresis requested circuit_id='{cid}' but FEM plan resolved '{}'",
                        base_circ.id
                    ),
                });
            }
        }
        let mut point_circuit = base_circ;
        point_circuit.rf_enabled = false;
        point_circuit.rf_power_dbm = None;
        point_circuit.rf_v_th_peak_v = 0.0;
        point_circuit.dc_envelope = None;
        point_circuit.field_line_ext_current_a = None;
        point_circuit.field_line_ext_envelope = None;
        if dc_bias_current != 0.0 {
            point_circuit.dc_source_kind = fullmag_ir::mtj::MtjDcSourceKindIR::Current;
            point_circuit.dc_bias_si = dc_bias_current;
        } else {
            point_circuit.dc_source_kind = fullmag_ir::mtj::MtjDcSourceKindIR::None;
            point_circuit.dc_bias_si = 0.0;
        }

        let planned_steps = materialize_settle_steps(settle_pipeline);
        let single_damped = if planned_steps.len() == 1 {
            let step = &planned_steps[0].step;
            let control = settle_step_relaxation_control(step)?;
            if control.algorithm == RelaxationAlgorithmIR::LlgOverdamped {
                Some(step.clone())
            } else {
                None
            }
        } else {
            None
        };

        let (settle_on_session, pure_damping, alpha_override, explicit_dt) =
            if let Some(ref step) = single_damped {
                let pure_damping = matches!(
                    step,
                    SettleStepIR::Relax { method, .. } if method == "llg_overdamped"
                );
                let alpha = match step {
                    SettleStepIR::Relax { alpha, .. } => Some(*alpha),
                    SettleStepIR::DynamicsSettle { damping, .. } => Some(*damping),
                    SettleStepIR::Minimize { .. } => None,
                };
                let dt = settle_step_timestep_s(step);
                (true, pure_damping, alpha, dt)
            } else {
                (false, false, None, None)
            };

        let mut init_fem = fem_plan.clone();
        if let Some(ref mut mtj) = init_fem.mtj_interfaces {
            if let Some(ref mut tr) = mtj.tunnel_transport {
                tr.external_circuit = Some(point_circuit.clone());
            }
        }
        if let Some(dt) = explicit_dt.filter(|v| v.is_finite() && *v > 0.0) {
            init_fem.fixed_timestep = Some(dt);
        }
        if init_fem.initial_magnetization.len() == initial_m.len() {
            init_fem.initial_magnetization = initial_m.to_vec();
        }

        let session = crate::mtj_sweeps::MtjSweepSession::create_fem(
            problem,
            &init_fem,
            pure_damping,
            alpha_override,
            false,
        )?;
        Ok(Self {
            session,
            point_circuit,
            settle_on_session,
            single_step: single_damped,
            track_vortex,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn settle_point(
        &mut self,
        problem: &ProblemIR,
        backend_plan: &BackendPlanIR,
        H_ext: [f64; 3],
        progress: &HysteresisProgressContext,
        until_seconds: f64,
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
        performance: &mut crate::run_performance_integration::PerformanceSession,
    ) -> Result<HysteresisMtjSettledPoint, RunError> {
        performance.begin_hysteresis_segment();
        let step = self
            .single_step
            .clone()
            .expect("settle_point requires single damped step");
        let control = settle_step_relaxation_control(&step)?;
        let dt_s = resolved_settle_timestep(backend_plan, &step, None);
        let max_steps = control.stop.max_steps.unwrap_or(10_000);
        let torque_tol = control.stop.torque_tolerance_apm;
        let max_time_s = control.stop.max_relaxation_time_s.or_else(|| {
            (until_seconds.is_finite() && until_seconds > 0.0).then_some(until_seconds)
        });
        let total_cells = self.session.total_spin_count();

        self.session.reconfigure_circuit(
            &self.point_circuit,
            Some(H_ext),
            true,
            true,
            0.0,
            None,
            0.0,
        )?;

        let mut steps = Vec::new();
        let mut status = RunStatus::Completed;
        let mut stop_reason = StageStopReason::MaxSteps;
        let mut converged = false;
        let mut elapsed_s = 0.0_f64;
        let mut settled_steps = 0u64;

        for s in 1..=max_steps {
            if interrupt_requested
                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
            {
                status = RunStatus::Cancelled;
                stop_reason = StageStopReason::UserCancelled;
                break;
            }
            let step_stats = self.session.step(dt_s, false)?;
            settled_steps = s;
            elapsed_s += dt_s;
            let update = annotate_hysteresis_live_update(
                StepUpdate {
                    coupled_checkpoint: None,
                    stats: step_stats.clone(),
                    grid: [total_cells as u32, 1, 1],
                    fem_mesh_generation_id: None,
                    magnetization: None,
                    preview_field: None,
                    cached_preview_fields: None,
                    hysteresis_field_m_t: None,
                    hysteresis_point_index: None,
                    hysteresis_settle_step_index: None,
                    hysteresis_settle_step_kind: None,
                    hysteresis_settle_step_method: None,
                    scalar_row_due: false,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier: None,
                },
                Some((progress.point_idx, progress.field_m_t, 0, &step)),
            );
            performance.observe_hysteresis_numeric(&update);
            let action = (*on_step)(update);
            let torque_apm = step_stats.max_torque_Apm;
            steps.push(step_stats);
            match action {
                StepAction::Continue => {}
                StepAction::Stop => {
                    status = RunStatus::Cancelled;
                    stop_reason = StageStopReason::UserCancelled;
                    break;
                }
                StepAction::Pause => {
                    status = RunStatus::Paused;
                    stop_reason = StageStopReason::UserCancelled;
                    break;
                }
            }
            if let Some(tol) = torque_tol {
                if s >= 2 && torque_apm <= tol {
                    converged = true;
                    stop_reason = StageStopReason::Torque;
                    break;
                }
            }
            if let Some(t_lim) = max_time_s {
                if elapsed_s >= t_lim - 1.0e-18 {
                    stop_reason = StageStopReason::MaxPhysicalTime;
                    break;
                }
            }
        }

        let final_stats = self.session.snapshot_observables(self.track_vortex)?;
        if let Some(last) = steps.last_mut() {
            last.mtj_electrical = final_stats.mtj_electrical.clone();
            last.vortex_core = final_stats.vortex_core.clone();
        } else {
            steps.push(final_stats.clone());
        }
        let per_layer_m_avg = self.session.per_layer_m_avg()?;
        let (_, _, r_p_ref_ohm) = self.session.electrical_summary_detail()?;

        let completion = StageCompletionIR {
            status: if status == RunStatus::Cancelled {
                "cancelled".to_string()
            } else if converged {
                "converged".to_string()
            } else {
                "non_converged".to_string()
            },
            converged,
            reason: Some(stop_reason),
            metric: None,
            metric_name: torque_tol.map(|_| "max_torque_Apm".to_string()),
            metric_value: Some(final_stats.max_torque_Apm),
            threshold: torque_tol,
        };
        let dummy_res = RunResult {
            status,
            steps: Vec::new(),
            final_magnetization: Vec::new(),
            completion: Some(completion.clone()),
        };
        let settle_st = settle_status_for_step(&step, &dummy_res);
        let trace = vec![settle_trace_entry(
            progress.point_idx,
            Some(progress.point_role),
            progress.field_m_t,
            0,
            &step,
            settle_st.to_string(),
            None,
            0,
            Some(dt_s),
            Some(&completion),
            Some(&final_stats),
        )];

        let mut provenance = self.session.provenance()?;
        if settled_steps > 0 {
            let pg_ctx =
                crate::physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_backend_plan(
                    problem,
                    backend_plan,
                )?;
            pg_ctx.observe_workflow(&mut provenance);
        }

        Ok(HysteresisMtjSettledPoint {
            status,
            trace,
            steps,
            final_stats,
            per_layer_m_avg,
            r_p_ref_ohm,
            provenance,
        })
    }

    fn probe_state(
        &mut self,
        flat_m: &[[f64; 3]],
        H_ext: [f64; 3],
    ) -> Result<
        (
            Option<fullmag_quantities::step_data::MtjElectricalObservablesRow>,
            Option<fullmag_quantities::step_data::VortexCoreObservablesRow>,
            f64,
        ),
        RunError,
    > {
        self.session.upload_flat_magnetization(flat_m)?;
        self.session.reconfigure_circuit(
            &self.point_circuit,
            Some(H_ext),
            true,
            true,
            0.0,
            None,
            0.0,
        )?;
        let stats = self.session.snapshot_observables(self.track_vortex)?;
        let (_, _, r_p_ref_ohm) = self.session.electrical_summary_detail()?;
        Ok((stats.mtj_electrical, stats.vortex_core, r_p_ref_ohm))
    }
}

fn attach_hysteresis_electrical_metrics(
    metrics: &mut HysteresisMetrics,
    points: &[HysteresisPoint],
    r_p_ref_ohm: f64,
    dc_bias_current_a: f64,
    circuit_id: Option<&str>,
) {
    let mut r_min = f64::INFINITY;
    let mut r_max = f64::NEG_INFINITY;
    let mut max_bd = 0.0_f64;
    let mut count = 0usize;
    for pt in points {
        if let Some(r) = pt.mtj_resistance_ohm.filter(|v| v.is_finite() && *v > 0.0) {
            r_min = r_min.min(r);
            r_max = r_max.max(r);
            count += 1;
        }
        if let Some(bd) = pt.mtj_breakdown_ratio.filter(|v| v.is_finite()) {
            max_bd = max_bd.max(bd);
        }
    }
    if count == 0 {
        metrics.electrical_metrics = None;
        return;
    }
    let tmr_loop_ratio = if r_min > 0.0 && r_min.is_finite() && r_max.is_finite() {
        (r_max - r_min) / r_min
    } else {
        0.0
    };
    metrics.electrical_metrics = Some(HysteresisElectricalMetrics {
        r_min_ohm: r_min,
        r_max_ohm: r_max,
        r_p_ref_ohm,
        tmr_loop_ratio,
        dc_bias_current_a,
        circuit_id: circuit_id.map(str::to_string),
        max_breakdown_ratio: max_bd,
        recorded_point_count: count,
    });
}

fn write_hysteresis_electrical_observables_zarr(
    output_dir: &Path,
    points: &[HysteresisPoint],
) -> Result<(), RunError> {
    let store_dir = output_dir.join(HYSTERESIS_ZARR_STORE);
    fs::create_dir_all(&store_dir).map_err(|e| RunError {
        message: format!(
            "Failed to create hysteresis Zarr store '{}': {e}",
            store_dir.display()
        ),
    })?;
    if !store_dir.join(".zgroup").exists() {
        crate::mtj_sweeps::write_zarr_group(&store_dir, None)?;
    }
    let obs_dir = store_dir.join("observables");
    crate::mtj_sweeps::write_zarr_group(
        &obs_dir,
        Some(&serde_json::json!({
            "schema_version": "mtj_hysteresis_observables_zarr.v1",
            "point_count": points.len(),
        })),
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("field_mT"),
        &points.iter().map(|p| p.field_value_mT).collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_resistance_ohm"),
        &points
            .iter()
            .map(|p| p.mtj_resistance_ohm.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_conductance_s"),
        &points
            .iter()
            .map(|p| p.mtj_conductance_s.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_voltage_v"),
        &points
            .iter()
            .map(|p| p.mtj_voltage_v.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_current_a"),
        &points
            .iter()
            .map(|p| p.mtj_current_a.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_tmr"),
        &points
            .iter()
            .map(|p| p.mtj_tmr.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_joule_power_w"),
        &points
            .iter()
            .map(|p| p.mtj_joule_power_w.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_zarr_f64_1d(
        &obs_dir.join("mtj_breakdown_ratio"),
        &points
            .iter()
            .map(|p| p.mtj_breakdown_ratio.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
        None,
    )?;
    crate::mtj_sweeps::write_optional_vortex_zarr(
        &obs_dir,
        &points.iter().map(|p| p.vortex_core_x_m).collect::<Vec<_>>(),
        &points.iter().map(|p| p.vortex_core_y_m).collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_polarity)
            .collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_chirality)
            .collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_radius_m)
            .collect::<Vec<_>>(),
        &points
            .iter()
            .map(|p| p.vortex_core_local_energy_j)
            .collect::<Vec<_>>(),
    )
}

fn build_hysteresis_angular_family_artifact(
    family: &HysteresisAngularFamilyIR,
    active_orientation: Option<&FieldOrientationIR>,
    active_measurement_axis: &MeasurementAxisIR,
    points: &[HysteresisPoint],
    variant_runs: &[(String, HysteresisAngularFamilyVariantRun)],
    stage_id: Option<&str>,
) -> HysteresisAngularFamilyArtifact {
    let active_variant_id = active_hysteresis_angular_variant_id(family, active_orientation);
    let stage_resource_id = stage_id.unwrap_or("stage_0");
    let variants = family
        .variants
        .iter()
        .map(|variant| {
            let is_active = active_variant_id
                .as_deref()
                .is_some_and(|active_id| active_id == variant.variant_id);
            let variant_run = variant_runs
                .iter()
                .find(|(variant_id, _)| *variant_id == variant.variant_id)
                .map(|(_, run)| run);
            let measurement_axis = variant
                .measurement_axis
                .as_ref()
                .unwrap_or(active_measurement_axis);
            HysteresisAngularFamilyVariantArtifact {
                variant_id: variant.variant_id.clone(),
                label: variant.label.clone(),
                orientation: serde_json::to_value(&variant.orientation)
                    .unwrap_or(serde_json::Value::Null),
                measurement_axis: serde_json::to_value(measurement_axis)
                    .unwrap_or(serde_json::Value::Null),
                data_status: if is_active {
                    "computed_active_stage".to_string()
                } else if variant_run.is_some() {
                    "computed_variant_run".to_string()
                } else {
                    "pending_run".to_string()
                },
                point_count: if is_active {
                    points.len()
                } else {
                    variant_run.map(|run| run.point_count).unwrap_or(0)
                },
                points_resource_ref: hysteresis_family_variant_points_resource_ref(
                    stage_resource_id,
                    &variant.variant_id,
                ),
                points_path: if is_active {
                    Some("hysteresis_points.json".to_string())
                } else {
                    variant_run.map(|run| run.points_path.clone())
                },
                metrics_path: if is_active {
                    Some("hysteresis_metrics.json".to_string())
                } else {
                    variant_run.map(|run| run.metrics_path.clone())
                },
                settle_trace_path: if is_active {
                    Some("hysteresis_settle_trace.json".to_string())
                } else {
                    variant_run.map(|run| run.settle_trace_path.clone())
                },
            }
        })
        .collect();

    HysteresisAngularFamilyArtifact {
        kind: family.kind.clone(),
        family_id: family.family_id.clone(),
        label: family.label.clone(),
        active_variant_id,
        variants,
    }
}

fn hysteresis_family_variant_points_resource_ref(stage_id: &str, variant_id: &str) -> String {
    format!(
        "/v2/sessions/current/analysis/hysteresis-family/{stage_id}/variants/{variant_id}/points"
    )
}

fn active_hysteresis_angular_variant_id(
    family: &HysteresisAngularFamilyIR,
    active_orientation: Option<&FieldOrientationIR>,
) -> Option<String> {
    active_orientation.and_then(|orientation| {
        family
            .variants
            .iter()
            .find(|variant| variant.orientation == *orientation)
            .map(|variant| variant.variant_id.clone())
    })
}

fn write_hysteresis_progress_artifacts(
    output_dir: &Path,
    points: &[HysteresisPoint],
    metrics: &HysteresisMetrics,
    settle_trace: &[HysteresisSettleTraceEntry],
    adaptive_refinement: Option<&AdaptiveRefinementIR>,
    stage_id: Option<&str>,
) -> Result<(), RunError> {
    fs::create_dir_all(output_dir).map_err(|error| RunError {
        message: format!(
            "Failed to create hysteresis artifact directory '{}': {}",
            output_dir.display(),
            error
        ),
    })?;

    let mut annotated_points = points.to_vec();
    annotate_hysteresis_points_for_artifact(&mut annotated_points, stage_id);
    write_hysteresis_json_artifact(output_dir, "hysteresis_points.json", &annotated_points)?;
    write_hysteresis_json_artifact(output_dir, "hysteresis_metrics.json", metrics)?;
    write_hysteresis_json_artifact(output_dir, "hysteresis_settle_trace.json", settle_trace)?;
    if let Some(artifact) =
        build_hysteresis_adaptive_refinement_artifact(adaptive_refinement, &annotated_points)
    {
        write_hysteresis_json_artifact(
            output_dir,
            "hysteresis_adaptive_refinement.json",
            &artifact,
        )?;
    }
    Ok(())
}

fn write_hysteresis_json_artifact<T: Serialize + ?Sized>(
    output_dir: &Path,
    filename: &str,
    value: &T,
) -> Result<(), RunError> {
    let json = serde_json::to_string_pretty(value).map_err(|error| RunError {
        message: format!("Failed to serialize hysteresis artifact '{filename}': {error}"),
    })?;
    fs::write(output_dir.join(filename), json).map_err(|error| RunError {
        message: format!("Failed to write hysteresis artifact '{filename}': {error}"),
    })
}

fn finalize_hysteresis_execution_provenance(
    problem: &ProblemIR,
    provenance: &mut crate::types::ExecutionProvenance,
) -> Result<(), RunError> {
    crate::physics_graph_execution::validate_executed_module_ids(problem, provenance)
}

fn merge_hysteresis_execution_provenance(
    accumulated: &mut crate::types::ExecutionProvenance,
    next: &crate::types::ExecutionProvenance,
) {
    let previous_module_ids = std::mem::take(&mut accumulated.executed_physics_module_ids);
    let previous_kinds = std::mem::take(&mut accumulated.executed_physics_kinds);
    let previous_transport = std::mem::take(&mut accumulated.transport_modules);
    let previous_gpu_receipt = accumulated.fem_gpu_execution_receipt.take();
    let previous_gpu_selection = accumulated.gpu_selection.take();
    let previous_fem_poisson_demag = accumulated.fem_poisson_demag.take();
    let previous_supervisor = accumulated.hysteresis_supervisor.take();
    *accumulated = next.clone();

    if accumulated.fem_gpu_execution_receipt.is_none() {
        accumulated.fem_gpu_execution_receipt = previous_gpu_receipt;
    }
    if accumulated.gpu_selection.is_none() {
        accumulated.gpu_selection = previous_gpu_selection;
    }
    if accumulated.fem_poisson_demag.is_none() {
        accumulated.fem_poisson_demag = previous_fem_poisson_demag;
    }
    if accumulated.hysteresis_supervisor.is_none() {
        accumulated.hysteresis_supervisor = previous_supervisor;
    }

    accumulated
        .executed_physics_module_ids
        .extend(previous_module_ids);
    accumulated.executed_physics_module_ids.sort();
    accumulated.executed_physics_module_ids.dedup();

    accumulated.executed_physics_kinds.extend(previous_kinds);
    accumulated.executed_physics_kinds.sort();
    accumulated.executed_physics_kinds.dedup();

    for observation in previous_transport {
        if !accumulated.transport_modules.contains(&observation) {
            accumulated.transport_modules.push(observation);
        }
    }
}

fn should_store_hysteresis_snapshot(
    storage: Option<&fullmag_ir::HysteresisStorageIR>,
    context: HysteresisSnapshotDecisionContext,
) -> bool {
    let Some(storage) = storage else {
        return false;
    };
    match storage.magnetization.as_str() {
        "every_step" => true,
        "every_n" | "selected" => {
            storage.every_n > 0 && context.point_idx % storage.every_n as usize == 0
        }
        "key_events" => storage.key_events && is_hysteresis_key_event(context, storage),
        "none" => false,
        _ => false,
    }
}

fn append_stage_steps(
    target: &mut Vec<StepStats>,
    global_step_count: &mut u64,
    steps: Vec<StepStats>,
) {
    for mut step in steps {
        let global_step = *global_step_count;
        step.step = global_step;
        if step.magnetization_source_step.is_some() {
            step.magnetization_source_step = Some(global_step);
        }
        if step.magnetization_source_revision.is_some() {
            step.magnetization_source_revision = Some(global_step);
        }
        target.push(step);
        *global_step_count += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn run_hysteresis_saturation_probe(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_m: &[[f64; 3]],
    u_H: [f64; 3],
    sign: f64,
    probe: &fullmag_ir::SaturationProbeIR,
    settle_pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
) -> Result<HysteresisSaturationProbeRun, RunError> {
    let mut current_m = initial_m.to_vec();
    let mut all_steps = Vec::new();
    let mut trace = Vec::new();
    let mut probe_points = Vec::new();
    let mut status = RunStatus::Completed;
    let mut execution_provenance = crate::types::ExecutionProvenance::default();

    for (probe_index, field_value_mT) in materialize_saturation_probe_fields_mT(probe, sign)
        .into_iter()
        .enumerate()
    {
        let H_Apm = field_mT_to_h_apm(field_value_mT);
        let resolved_bias = resolve_hysteresis_bias(problem, backend_plan);
        let solve_res = run_settle_at_field_with_session(
            backend_plan,
            fem_mesh_generation_id,
            problem,
            &current_m,
            hysteresis_applied_field(H_Apm, u_H, resolved_bias.bias_h_apm),
            Some(HysteresisProgressContext {
                point_idx: None,
                field_m_t: field_value_mT,
                point_role: "saturation_probe",
                branch_id: None,
            }),
            settle_pipeline,
            until_seconds,
            1,
            display_selection,
            interrupt_requested,
            initial_snapshot,
            on_step,
            performance,
            backend_session,
        )?;
        status = solve_res.executed_run.result.status;
        merge_hysteresis_execution_provenance(
            &mut execution_provenance,
            &solve_res.executed_run.provenance,
        );
        current_m = solve_res.executed_run.result.final_magnetization.clone();
        let averaging = hysteresis_averaging_context(backend_plan);
        let m_avg = average_hysteresis_magnetization(&current_m, &averaging);
        let m_parallel = m_avg[0] * u_H[0] + m_avg[1] * u_H[1] + m_avg[2] * u_H[2];
        let transverse = [
            m_avg[0] - m_parallel * u_H[0],
            m_avg[1] - m_parallel * u_H[1],
            m_avg[2] - m_parallel * u_H[2],
        ];
        let m_transverse = (transverse[0] * transverse[0]
            + transverse[1] * transverse[1]
            + transverse[2] * transverse[2])
            .sqrt();
        let last_step = solve_res.executed_run.result.steps.last();
        let point_status = if status == RunStatus::Completed {
            settle_status(&solve_res.executed_run.result).to_string()
        } else {
            format!("{:?}", status)
        };
        probe_points.push(HysteresisSaturationProbePoint {
            probe_index,
            field_value_mT,
            m_parallel,
            m_transverse,
            torque: last_step.map(|step| step.max_torque_Apm),
            status: point_status,
        });
        trace.extend(solve_res.trace);
        all_steps.extend(solve_res.executed_run.result.steps);
    }

    let (classification, reason) = classify_hysteresis_saturation_probe(&probe_points, probe);
    let result = HysteresisSaturationResult {
        status: classification,
        reason,
        direction: if sign < 0.0 { -1 } else { 1 },
        max_probe_field_mT: probe.max_field_mT,
        preparation_field_mT: probe_points.last().map(|point| point.field_value_mT),
        susceptibility_threshold: probe.susceptibility_threshold,
        transverse_threshold: probe.transverse_threshold,
        points: probe_points,
    };

    Ok(HysteresisSaturationProbeRun {
        result,
        final_magnetization: current_m,
        steps: all_steps,
        trace,
        status,
        execution_provenance,
    })
}

fn materialize_saturation_probe_fields_mT(
    probe: &fullmag_ir::SaturationProbeIR,
    sign: f64,
) -> Vec<f64> {
    let max_field = probe.max_field_mT.abs();
    let sign = if sign < 0.0 { -1.0 } else { 1.0 };
    [max_field / 3.0, 2.0 * max_field / 3.0, max_field]
        .into_iter()
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| sign * value)
        .collect()
}

fn classify_hysteresis_saturation_probe(
    points: &[HysteresisSaturationProbePoint],
    probe: &fullmag_ir::SaturationProbeIR,
) -> (String, String) {
    let Some(last) = points.last() else {
        return (
            "not_evaluated".to_string(),
            "no saturation probe points were executed".to_string(),
        );
    };
    if matches!(
        last.status.as_str(),
        "non_converged" | "failed" | "cancelled" | "paused"
    ) {
        return (
            "capped_by_limit".to_string(),
            "last probe point did not converge before max_probe_field_mT".to_string(),
        );
    }
    let susceptibility = points
        .iter()
        .rev()
        .take(2)
        .collect::<Vec<_>>()
        .as_slice()
        .split_first()
        .and_then(|(last_point, rest)| {
            let previous = rest.first()?;
            let dH = last_point.field_value_mT - previous.field_value_mT;
            if dH.abs() <= 1e-15 {
                None
            } else {
                Some(((last_point.m_parallel - previous.m_parallel) / dH).abs())
            }
        });
    let transverse_ok = last.m_transverse <= probe.transverse_threshold;
    let near_saturation = (1.0 - last.m_parallel.abs()) <= probe.transverse_threshold;
    let susceptibility_ok =
        susceptibility.is_some_and(|value| value <= probe.susceptibility_threshold);

    if susceptibility_ok && transverse_ok && near_saturation {
        return (
            "saturated".to_string(),
            "susceptibility, transverse magnetization, and distance-to-saturation are below thresholds".to_string(),
        );
    }
    if susceptibility_ok && transverse_ok {
        return (
            "probably_saturated".to_string(),
            "susceptibility and transverse magnetization are below thresholds, but distance-to-saturation remains above threshold".to_string(),
        );
    }
    (
        "capped_by_limit".to_string(),
        "max_probe_field_mT reached before saturation criteria were satisfied".to_string(),
    )
}

fn saturation_probe_should_stop_stage(
    probe: &fullmag_ir::SaturationProbeIR,
    result: &HysteresisSaturationResult,
) -> bool {
    probe.on_failure == "stop_stage"
        && result.status != "saturated"
        && result.status != "probably_saturated"
}

struct HysteresisAutoFieldRuntimeRun {
    resolution: HysteresisAutoFieldResolution,
    synthesized_adaptive_refinement: Option<fullmag_ir::AdaptiveRefinementIR>,
    saturation_result: Option<HysteresisSaturationResult>,
    steps: Vec<StepStats>,
    trace: Vec<HysteresisSettleTraceEntry>,
    status: RunStatus,
    execution_provenance: crate::types::ExecutionProvenance,
}

#[allow(clippy::too_many_arguments)]
fn resolve_hysteresis_auto_field_runtime(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_m: &[[f64; 3]],
    u_H: [f64; 3],
    shared_family_axes: Option<&[[f64; 3]]>,
    bias_field_mT: Option<[f64; 3]>,
    explicit_min_mT: Option<f64>,
    explicit_max_mT: Option<f64>,
    explicit_step_mT: Option<f64>,
    initial_protocol: &str,
    branch_mode: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    explicit_adaptive_refinement: Option<&fullmag_ir::AdaptiveRefinementIR>,
    auto_cfg: &fullmag_ir::AutoFieldScheduleIR,
    settle_pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
) -> Result<HysteresisAutoFieldRuntimeRun, RunError> {
    use fullmag_plan::hysteresis_auto::{
        estimate_hysteresis_auto_field, nice_ceil_mT, nice_step_mT, round_clean_mT,
    };

    let mut estimate = estimate_hysteresis_auto_field(
        problem,
        u_H,
        bias_field_mT,
        explicit_min_mT,
        explicit_max_mT,
        auto_cfg,
    );
    if let Some(axes) = shared_family_axes {
        for &axis in axes.iter().skip(1) {
            let other = estimate_hysteresis_auto_field(
                problem,
                axis,
                bias_field_mT,
                explicit_min_mT,
                explicit_max_mT,
                auto_cfg,
            );
            estimate.estimated_field_min_mT =
                estimate.estimated_field_min_mT.min(other.estimated_field_min_mT);
            estimate.estimated_field_max_mT =
                estimate.estimated_field_max_mT.max(other.estimated_field_max_mT);
            estimate.estimated_field_step_mT =
                estimate.estimated_field_step_mT.min(other.estimated_field_step_mT);
            estimate.estimated_adaptive_min_step_mT = estimate
                .estimated_adaptive_min_step_mT
                .min(other.estimated_adaptive_min_step_mT);
            estimate.characteristic_field_mT =
                estimate.characteristic_field_mT.max(other.characteristic_field_mT);
            estimate.softest_layer_field_mT =
                estimate.softest_layer_field_mT.min(other.softest_layer_field_mT);
            estimate.recommended_max_probe_field_mT = estimate
                .recommended_max_probe_field_mT
                .max(other.recommended_max_probe_field_mT);
        }
    }

    let b_parallel = estimate.bias_parallel_offset_mT;
    let mut resolved_min_mT = if auto_cfg.auto_min {
        estimate.estimated_field_min_mT
    } else {
        explicit_min_mT.unwrap_or(estimate.estimated_field_min_mT)
    };
    let mut resolved_max_mT = if auto_cfg.auto_max {
        estimate.estimated_field_max_mT
    } else {
        explicit_max_mT.unwrap_or(estimate.estimated_field_max_mT)
    };

    let mut all_steps = Vec::new();
    let mut all_trace = Vec::new();
    let mut all_probe_points = Vec::new();
    let mut status = RunStatus::Completed;
    let mut execution_provenance = crate::types::ExecutionProvenance::default();
    let mut probe_executed = false;
    let mut probe_status = "not_requested".to_string();
    let mut verified_pos: Option<f64> = None;
    let mut verified_neg: Option<f64> = None;
    let mut saturation_result: Option<HysteresisSaturationResult> = None;

    let run_probe = auto_cfg.mode == "physics_and_probe" && (auto_cfg.auto_min || auto_cfg.auto_max);
    if run_probe {
        probe_executed = true;
        let cap = auto_cfg
            .max_probe_field_mT
            .unwrap_or(estimate.recommended_max_probe_field_mT)
            .max(1.0);
        let eps_sat = saturation
            .map(|p| p.transverse_threshold)
            .unwrap_or(0.01)
            .clamp(1e-4, 0.25);
        let eps_trans = saturation
            .map(|p| p.transverse_threshold)
            .unwrap_or(0.05)
            .clamp(1e-4, 0.5);
        let chi_tol = saturation
            .map(|p| p.susceptibility_threshold)
            .unwrap_or(5e-4)
            .max(1e-7);

        let asymmetric = b_parallel.abs() > 1e-9 || estimate.exchange_bias_field_mT > 1e-9;
        let primary_sign = if initial_protocol == "negative_saturation" {
            -1.0
        } else {
            1.0
        };
        let polarities: Vec<f64> = if auto_cfg.auto_min && auto_cfg.auto_max {
            if asymmetric && branch_mode != "virgin_curve" {
                vec![-primary_sign, primary_sign]
            } else if branch_mode == "virgin_curve" {
                vec![1.0]
            } else {
                vec![primary_sign]
            }
        } else if auto_cfg.auto_max {
            vec![1.0]
        } else {
            vec![-1.0]
        };

        let averaging = hysteresis_averaging_context(backend_plan);
        let resolved_bias = resolve_hysteresis_bias(problem, backend_plan);
        let mut worst_status = "saturated".to_string();

        for sign in polarities {
            let mut probe_m = initial_m.to_vec();
            let mut trial_amp = estimate.characteristic_field_mT.min(cap).max(1.0);
            let mut prev_point: Option<(f64, f64)> = None;
            let mut polarity_sat_amp = trial_amp;
            let mut polarity_status = "capped_by_limit".to_string();

            for attempt in 0..7usize {
                let field_value_mT = round_clean_mT(-b_parallel + sign * trial_amp);
                let h_apm = field_mT_to_h_apm(field_value_mT);
                let solve_res = run_settle_at_field_with_session(
                    backend_plan,
                    fem_mesh_generation_id,
                    problem,
                    &probe_m,
                    hysteresis_applied_field(h_apm, u_H, resolved_bias.bias_h_apm),
                    Some(HysteresisProgressContext {
                        point_idx: None,
                        field_m_t: field_value_mT,
                        point_role: "saturation_probe",
                        branch_id: None,
                    }),
                    settle_pipeline,
                    until_seconds,
                    1,
                    display_selection,
                    interrupt_requested,
                    initial_snapshot,
                    on_step,
                    performance,
                    backend_session,
                )?;
                let run_status = solve_res.executed_run.result.status;
                status = combine_run_status(status, run_status);
                merge_hysteresis_execution_provenance(
                    &mut execution_provenance,
                    &solve_res.executed_run.provenance,
                );
                probe_m = solve_res.executed_run.result.final_magnetization.clone();
                let m_avg = average_hysteresis_magnetization(&probe_m, &averaging);
                let m_parallel = m_avg[0] * u_H[0] + m_avg[1] * u_H[1] + m_avg[2] * u_H[2];
                let transverse = [
                    m_avg[0] - m_parallel * u_H[0],
                    m_avg[1] - m_parallel * u_H[1],
                    m_avg[2] - m_parallel * u_H[2],
                ];
                let m_transverse = (transverse[0] * transverse[0]
                    + transverse[1] * transverse[1]
                    + transverse[2] * transverse[2])
                    .sqrt();
                let last_step = solve_res.executed_run.result.steps.last();
                let pt_status = if run_status == RunStatus::Completed {
                    settle_status(&solve_res.executed_run.result).to_string()
                } else {
                    format!("{:?}", run_status)
                };
                all_probe_points.push(HysteresisSaturationProbePoint {
                    probe_index: all_probe_points.len(),
                    field_value_mT,
                    m_parallel,
                    m_transverse,
                    torque: last_step.map(|s| s.max_torque_Apm),
                    status: pt_status.clone(),
                });
                all_trace.extend(solve_res.trace);
                all_steps.extend(solve_res.executed_run.result.steps);

                let chi = prev_point.and_then(|(prev_h, prev_m)| {
                    let dh = (field_value_mT - prev_h).abs();
                    if dh > 1e-12 {
                        Some(((m_parallel - prev_m) / dh).abs())
                    } else {
                        None
                    }
                });
                prev_point = Some((field_value_mT, m_parallel));

                let aligned = (sign * m_parallel).clamp(-1.0, 1.0);
                let dist_ok = (1.0 - aligned) <= eps_sat;
                let trans_ok = m_transverse <= eps_trans;
                let chi_ok = chi.is_none_or(|val| val <= chi_tol);
                let converged = !matches!(
                    pt_status.as_str(),
                    "non_converged" | "failed" | "cancelled" | "paused"
                );

                if converged && dist_ok && trans_ok && chi_ok {
                    polarity_sat_amp = trial_amp;
                    polarity_status = "saturated".to_string();
                    if attempt == 0
                        && estimate.vortex_regime_weight < 0.25
                        && (1.0 - aligned) <= 0.2 * eps_sat
                        && m_transverse <= 0.2 * eps_trans
                        && trial_amp > 4.0
                    {
                        let half_amp = (0.5 * trial_amp).max(1.0);
                        let half_field_mT = round_clean_mT(-b_parallel + sign * half_amp);
                        let half_res = run_settle_at_field_with_session(
                            backend_plan,
                            fem_mesh_generation_id,
                            problem,
                            initial_m,
                            hysteresis_applied_field(
                                field_mT_to_h_apm(half_field_mT),
                                u_H,
                                resolved_bias.bias_h_apm,
                            ),
                            Some(HysteresisProgressContext {
                                point_idx: None,
                                field_m_t: half_field_mT,
                                point_role: "saturation_probe",
                                branch_id: None,
                            }),
                            settle_pipeline,
                            until_seconds,
                            1,
                            display_selection,
                            interrupt_requested,
                            false,
                            on_step,
                            performance,
                            backend_session,
                        )?;
                        let half_run_status = half_res.executed_run.result.status;
                        status = combine_run_status(status, half_run_status);
                        merge_hysteresis_execution_provenance(
                            &mut execution_provenance,
                            &half_res.executed_run.provenance,
                        );
                        let half_m = half_res.executed_run.result.final_magnetization.clone();
                        let half_avg = average_hysteresis_magnetization(&half_m, &averaging);
                        let half_par =
                            half_avg[0] * u_H[0] + half_avg[1] * u_H[1] + half_avg[2] * u_H[2];
                        let half_trans = [
                            half_avg[0] - half_par * u_H[0],
                            half_avg[1] - half_par * u_H[1],
                            half_avg[2] - half_par * u_H[2],
                        ];
                        let half_trans_norm = (half_trans[0] * half_trans[0]
                            + half_trans[1] * half_trans[1]
                            + half_trans[2] * half_trans[2])
                            .sqrt();
                        let half_pt_status = if half_run_status == RunStatus::Completed {
                            settle_status(&half_res.executed_run.result).to_string()
                        } else {
                            format!("{:?}", half_run_status)
                        };
                        all_probe_points.push(HysteresisSaturationProbePoint {
                            probe_index: all_probe_points.len(),
                            field_value_mT: half_field_mT,
                            m_parallel: half_par,
                            m_transverse: half_trans_norm,
                            torque: half_res
                                .executed_run
                                .result
                                .steps
                                .last()
                                .map(|s| s.max_torque_Apm),
                            status: half_pt_status.clone(),
                        });
                        all_trace.extend(half_res.trace);
                        all_steps.extend(half_res.executed_run.result.steps);
                        let half_aligned = (sign * half_par).clamp(-1.0, 1.0);
                        if half_run_status == RunStatus::Completed
                            && (1.0 - half_aligned) <= 0.5 * eps_sat
                            && half_trans_norm <= 0.5 * eps_trans
                        {
                            polarity_sat_amp = half_amp;
                        }
                    }
                    break;
                }

                if trial_amp >= cap - 1e-9 || attempt == 6 {
                    polarity_sat_amp = trial_amp;
                    polarity_status = if converged && trans_ok && chi_ok {
                        "probably_saturated".to_string()
                    } else {
                        "capped_by_limit".to_string()
                    };
                    break;
                }
                trial_amp = (trial_amp * 2.0).min(cap);
            }

            if sign > 0.0 {
                verified_pos = Some(round_clean_mT(polarity_sat_amp));
            } else {
                verified_neg = Some(round_clean_mT(polarity_sat_amp));
            }
            if polarity_status == "capped_by_limit"
                || (polarity_status == "probably_saturated" && worst_status == "saturated")
            {
                worst_status = polarity_status;
            }
        }

        probe_status = worst_status;
        let h_sat_pos = verified_pos.or(verified_neg).unwrap_or(estimate.characteristic_field_mT);
        let h_sat_neg = verified_neg.or(verified_pos).unwrap_or(estimate.characteristic_field_mT);
        if auto_cfg.auto_max {
            let span_pos = nice_ceil_mT(auto_cfg.margin_factor * h_sat_pos);
            resolved_max_mT = round_clean_mT(-b_parallel + span_pos);
        }
        if auto_cfg.auto_min {
            let span_neg = nice_ceil_mT(auto_cfg.margin_factor * h_sat_neg);
            resolved_min_mT = round_clean_mT(-b_parallel - span_neg);
        }

        let prep_field = all_probe_points.last().map(|pt| pt.field_value_mT);
        saturation_result = Some(HysteresisSaturationResult {
            status: probe_status.clone(),
            reason: format!(
                "auto_field_schedule Layer-B bracketing probe completed ({} probe point(s))",
                all_probe_points.len()
            ),
            direction: if initial_protocol == "negative_saturation" {
                -1
            } else {
                1
            },
            max_probe_field_mT: cap,
            preparation_field_mT: prep_field,
            susceptibility_threshold: chi_tol,
            transverse_threshold: eps_trans,
            points: all_probe_points,
        });
    }

    if resolved_max_mT < resolved_min_mT {
        std::mem::swap(&mut resolved_min_mT, &mut resolved_max_mT);
    }
    let resolved_span = (resolved_max_mT - resolved_min_mT).abs().max(1e-3);
    let denom = auto_cfg.target_points_per_branch.saturating_sub(1).max(2) as f64;
    let resolved_step_mT = if auto_cfg.auto_step {
        nice_step_mT(resolved_span / denom)
    } else {
        explicit_step_mT.unwrap_or(estimate.estimated_field_step_mT)
    };

    let ratio = auto_cfg.adaptive_min_step_ratio.clamp(1e-4, 0.99);
    let soft_span = (2.0 * auto_cfg.margin_factor * estimate.softest_layer_field_mT).max(1e-3);
    let soft_min_step = nice_step_mT((soft_span / denom) * ratio);
    let adaptive_min_step_mT = nice_step_mT(resolved_step_mT * ratio)
        .min(soft_min_step)
        .max(1e-3)
        .min(resolved_step_mT);

    let (synthesized_adaptive, synthesized_flag) =
        if explicit_adaptive_refinement.is_none() && auto_cfg.enable_adaptive_refinement {
            let dm_dh_threshold = (2.0 / (0.25 * resolved_span)).clamp(1e-4, 2.0);
            (
                Some(fullmag_ir::AdaptiveRefinementIR {
                    kind: "adaptive_refinement".to_string(),
                    enabled: true,
                    max_passes: 2,
                    max_insertions_per_pass: 16,
                    dm_dh_threshold_per_mT: round_clean_mT(dm_dh_threshold),
                    max_step_mT: resolved_step_mT,
                    min_step_mT: adaptive_min_step_mT,
                    include_zero_crossings: true,
                    include_high_susceptibility: true,
                    include_in_metrics: true,
                }),
                true,
            )
        } else {
            (None, false)
        };

    let probe_point_count = saturation_result
        .as_ref()
        .map(|res| res.points.len())
        .unwrap_or(0);
    let resolution = HysteresisAutoFieldResolution {
        requested: auto_cfg.clone(),
        analytical_estimate: estimate,
        probe_executed,
        probe_status,
        probe_verified_h_sat_pos_mT: verified_pos,
        probe_verified_h_sat_neg_mT: verified_neg,
        probe_point_count,
        resolved_field_min_mT: resolved_min_mT,
        resolved_field_max_mT: resolved_max_mT,
        resolved_field_step_mT: resolved_step_mT,
        synthesized_adaptive_refinement: synthesized_flag,
        resolved_adaptive_min_step_mT: synthesized_flag.then_some(adaptive_min_step_mT),
    };

    Ok(HysteresisAutoFieldRuntimeRun {
        resolution,
        synthesized_adaptive_refinement: synthesized_adaptive,
        saturation_result,
        steps: all_steps,
        trace: all_trace,
        status,
        execution_provenance,
    })
}

fn is_hysteresis_key_event(
    context: HysteresisSnapshotDecisionContext,
    storage: &fullmag_ir::HysteresisStorageIR,
) -> bool {
    if context.status != RunStatus::Completed || context.non_converged {
        return true;
    }
    if context.field_value_mT.abs() <= 1e-9 {
        return true;
    }
    if is_turning_point(
        context.previous_field_value_mT,
        context.field_value_mT,
        context.next_field_value_mT,
    ) {
        return true;
    }
    if let Some(previous_m_parallel) = context.previous_m_parallel {
        if (context.m_parallel - previous_m_parallel).abs() >= storage.key_event_threshold_dm {
            return true;
        }
    }
    false
}

fn is_turning_point(previous: Option<f64>, current: f64, next: Option<f64>) -> bool {
    let (Some(previous), Some(next)) = (previous, next) else {
        return false;
    };
    let incoming = current - previous;
    let outgoing = next - current;
    incoming.abs() > 1e-9 && outgoing.abs() > 1e-9 && incoming.signum() != outgoing.signum()
}

fn hysteresis_magnetization_grid(plan: &ExecutionPlanIR, magnetization: &[[f64; 3]]) -> [u32; 3] {
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => [fdm.grid.cells[0], fdm.grid.cells[1], fdm.grid.cells[2]],
        BackendPlanIR::FdmMultilayer(_) => [magnetization.len() as u32, 1, 1],
        _ => [magnetization.len() as u32, 1, 1],
    }
}

fn hysteresis_preparation_field_mT(
    initial_protocol: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    sweep_values_mT: &[f64],
) -> Option<f64> {
    match initial_protocol {
        "zero_field_relaxed" => Some(0.0),
        "positive_saturation" => {
            hysteresis_saturation_preparation_amplitude_mT(saturation, sweep_values_mT)
        }
        "negative_saturation" => {
            hysteresis_saturation_preparation_amplitude_mT(saturation, sweep_values_mT)
                .map(|field| -field)
        }
        _ => None,
    }
}

fn hysteresis_saturation_preparation_amplitude_mT(
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    sweep_values_mT: &[f64],
) -> Option<f64> {
    if let Some(max_field_mT) = saturation
        .map(|probe| probe.max_field_mT)
        .filter(|value| value.is_finite() && *value > 0.0)
    {
        return Some(max_field_mT);
    }
    sweep_values_mT
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .map(f64::abs)
        .fold(None, |max_value, value| {
            Some(max_value.map_or(value, |current: f64| current.max(value)))
        })
        .filter(|value| *value > 0.0)
}

fn write_hysteresis_magnetization_snapshot(
    output_dir: &Path,
    snapshot_id: &str,
    point_id: usize,
    field_value_mT: f64,
    grid_cells: [u32; 3],
    magnetization: &[[f64; 3]],
    magnetization_average_weighting: &str,
    average_weights: Option<&[f64]>,
    magnetization_storage_policy: &str,
    index_metadata: HysteresisSnapshotIndexMetadata<'_>,
) -> Result<(), RunError> {
    let snapshot_dir = output_dir.join("hysteresis_snapshots").join(snapshot_id);
    fs::create_dir_all(&snapshot_dir).map_err(|error| RunError {
        message: format!(
            "Failed to create hysteresis snapshot directory '{}': {}",
            snapshot_dir.display(),
            error
        ),
    })?;
    let payload = HysteresisMagnetizationSnapshot {
        quantity_id: "m",
        snapshot_id,
        point_id,
        field_value_mT,
        layout: HysteresisSnapshotLayout { grid_cells },
        values: magnetization,
    };
    let json = serde_json::to_vec_pretty(&payload).map_err(|error| RunError {
        message: format!("Failed to serialize hysteresis snapshot '{snapshot_id}': {error}"),
    })?;
    fs::write(snapshot_dir.join("m.json"), json).map_err(|error| RunError {
        message: format!("Failed to write hysteresis snapshot '{snapshot_id}': {error}"),
    })?;
    write_hysteresis_magnetization_zarr_snapshot(
        output_dir,
        snapshot_id,
        point_id,
        field_value_mT,
        grid_cells,
        magnetization,
        magnetization_average_weighting,
        average_weights,
        magnetization_storage_policy,
        index_metadata,
    )
}

fn write_hysteresis_magnetization_zarr_snapshot(
    output_dir: &Path,
    snapshot_id: &str,
    point_id: usize,
    field_value_mT: f64,
    grid_cells: [u32; 3],
    magnetization: &[[f64; 3]],
    magnetization_average_weighting: &str,
    average_weights: Option<&[f64]>,
    magnetization_storage_policy: &str,
    index_metadata: HysteresisSnapshotIndexMetadata<'_>,
) -> Result<(), RunError> {
    let store_dir = output_dir.join(HYSTERESIS_ZARR_STORE);
    let field_dir = store_dir.join(HYSTERESIS_ZARR_M_FIELD);
    fs::create_dir_all(&field_dir).map_err(|error| RunError {
        message: format!(
            "Failed to create hysteresis Zarr field directory '{}': {}",
            field_dir.display(),
            error
        ),
    })?;

    write_hysteresis_zarr_metadata(
        &store_dir,
        &field_dir,
        magnetization.len(),
        magnetization_average_weighting,
        magnetization_storage_policy,
        average_weights.is_some(),
    )?;
    if let Some(weights) = average_weights {
        write_hysteresis_average_weights_zarr(&field_dir, weights, magnetization.len())?;
    }
    let samples_path = field_dir.join("samples.csv");
    let sample_index = next_hysteresis_zarr_sample_index(&samples_path)?;
    let field_revision = (sample_index + 1) as u64;
    let mesh_identity = hysteresis_snapshot_mesh_identity(grid_cells, magnetization.len());
    let chunk_key = format!("{sample_index}.0.0");
    let chunk_path = field_dir.join(&chunk_key);
    let mut chunk = BufWriter::new(fs::File::create(&chunk_path).map_err(|error| RunError {
        message: format!(
            "Failed to create hysteresis Zarr chunk '{}': {}",
            chunk_path.display(),
            error
        ),
    })?);
    for component in 0..3 {
        for vector in magnetization {
            chunk
                .write_all(&vector[component].to_le_bytes())
                .map_err(|error| RunError {
                    message: format!(
                        "Failed to write hysteresis Zarr chunk '{}': {}",
                        chunk_path.display(),
                        error
                    ),
                })?;
        }
    }
    chunk.flush().map_err(|error| RunError {
        message: format!(
            "Failed to flush hysteresis Zarr chunk '{}': {}",
            chunk_path.display(),
            error
        ),
    })?;

    append_hysteresis_zarr_sample_row(
        &samples_path,
        sample_index,
        snapshot_id,
        point_id,
        field_value_mT,
        &chunk_key,
        magnetization.len(),
        grid_cells,
        index_metadata,
        &mesh_identity,
        field_revision,
    )?;
    append_hysteresis_zarr_sample_row(
        &store_dir.join("points.csv"),
        sample_index,
        snapshot_id,
        point_id,
        field_value_mT,
        &format!("{HYSTERESIS_ZARR_M_FIELD}/{chunk_key}"),
        magnetization.len(),
        grid_cells,
        index_metadata,
        &mesh_identity,
        field_revision,
    )?;
    write_hysteresis_zarray_metadata(&field_dir, sample_index + 1, magnetization.len())
}

fn load_hysteresis_checkpoint_magnetization(
    output_dir: &Path,
    initial_state_ref: &str,
    expected_cell_count: usize,
) -> Result<Vec<[f64; 3]>, RunError> {
    let ref_value = initial_state_ref.trim();
    if ref_value.is_empty() {
        return Err(RunError {
            message: "Hysteresis checkpoint initial_state_ref must not be empty".to_string(),
        });
    }

    let snapshot_id = hysteresis_snapshot_id_from_ref(ref_value)?;
    if let Some(snapshot_id) = snapshot_id.as_deref() {
        if let Some(values) =
            load_hysteresis_zarr_checkpoint_magnetization(output_dir, snapshot_id)?
        {
            validate_hysteresis_checkpoint_cell_count(
                snapshot_id,
                values.len(),
                expected_cell_count,
            )?;
            return Ok(values);
        }
    }

    let json_path = hysteresis_checkpoint_json_path(output_dir, ref_value, snapshot_id.as_deref())?;
    let snapshot: HysteresisMagnetizationSnapshotOwned =
        serde_json::from_slice(&fs::read(&json_path).map_err(|error| RunError {
            message: format!(
                "Failed to read hysteresis checkpoint '{}': {}",
                json_path.display(),
                error
            ),
        })?)
        .map_err(|error| RunError {
            message: format!(
                "Failed to parse hysteresis checkpoint '{}': {}",
                json_path.display(),
                error
            ),
        })?;
    if snapshot.quantity_id != "m" {
        return Err(RunError {
            message: format!(
                "Hysteresis checkpoint '{}' contains quantity '{}', expected 'm'",
                snapshot.snapshot_id, snapshot.quantity_id
            ),
        });
    }
    let grid_cell_count = snapshot
        .layout
        .grid_cells
        .iter()
        .try_fold(1usize, |acc, value| acc.checked_mul(*value as usize))
        .ok_or_else(|| RunError {
            message: format!(
                "Hysteresis checkpoint '{}' grid dimensions overflow",
                snapshot.snapshot_id
            ),
        })?;
    if grid_cell_count != snapshot.values.len() {
        return Err(RunError {
            message: format!(
                "Hysteresis checkpoint '{}' grid does not match magnetization payload",
                snapshot.snapshot_id
            ),
        });
    }
    validate_hysteresis_checkpoint_cell_count(
        &snapshot.snapshot_id,
        snapshot.values.len(),
        expected_cell_count,
    )?;
    Ok(snapshot.values)
}

fn hysteresis_snapshot_id_from_ref(ref_value: &str) -> Result<Option<String>, RunError> {
    if let Some(query_start) = ref_value.find("snapshot_id=") {
        let value_start = query_start + "snapshot_id=".len();
        let value_end = ref_value[value_start..]
            .find(['&', '#'])
            .map(|offset| value_start + offset)
            .unwrap_or(ref_value.len());
        let snapshot_id = &ref_value[value_start..value_end];
        validate_hysteresis_snapshot_id(snapshot_id)?;
        return Ok(Some(snapshot_id.to_string()));
    }
    if let Some(rest) = ref_value.strip_prefix("hysteresis_snapshots/") {
        if let Some(snapshot_id) = rest.strip_suffix("/m.json") {
            validate_hysteresis_snapshot_id(snapshot_id)?;
            return Ok(Some(snapshot_id.to_string()));
        }
    }
    if !ref_value.contains('/') && !ref_value.contains('\\') && !ref_value.ends_with(".json") {
        validate_hysteresis_snapshot_id(ref_value)?;
        return Ok(Some(ref_value.to_string()));
    }
    Ok(None)
}

fn validate_hysteresis_snapshot_id(snapshot_id: &str) -> Result<(), RunError> {
    if snapshot_id.is_empty()
        || snapshot_id == "."
        || snapshot_id == ".."
        || snapshot_id.contains('/')
        || snapshot_id.contains('\\')
    {
        return Err(RunError {
            message: "Hysteresis checkpoint snapshot id must be a single path segment".to_string(),
        });
    }
    Ok(())
}

fn hysteresis_checkpoint_json_path(
    output_dir: &Path,
    ref_value: &str,
    snapshot_id: Option<&str>,
) -> Result<std::path::PathBuf, RunError> {
    if let Some(snapshot_id) = snapshot_id {
        return Ok(output_dir
            .join("hysteresis_snapshots")
            .join(snapshot_id)
            .join("m.json"));
    }
    if ref_value.starts_with("hysteresis_snapshots/")
        && ref_value.ends_with("/m.json")
        && !ref_value.contains("..")
        && !ref_value.contains('\\')
    {
        return Ok(output_dir.join(ref_value));
    }
    Err(RunError {
        message: format!(
            "Unsupported hysteresis checkpoint initial_state_ref '{}'",
            ref_value
        ),
    })
}

fn load_hysteresis_zarr_checkpoint_magnetization(
    output_dir: &Path,
    snapshot_id: &str,
) -> Result<Option<Vec<[f64; 3]>>, RunError> {
    let field_dir = output_dir
        .join(HYSTERESIS_ZARR_STORE)
        .join(HYSTERESIS_ZARR_M_FIELD);
    let Some(sample_ref) =
        find_hysteresis_zarr_checkpoint_sample(&field_dir.join("samples.csv"), snapshot_id)?
    else {
        return Ok(None);
    };
    let chunk_path = field_dir.join(&sample_ref.chunk_key);
    let mut raw = Vec::new();
    fs::File::open(&chunk_path)
        .map_err(|error| RunError {
            message: format!(
                "Failed to open hysteresis Zarr checkpoint chunk '{}': {}",
                chunk_path.display(),
                error
            ),
        })?
        .read_to_end(&mut raw)
        .map_err(|error| RunError {
            message: format!(
                "Failed to read hysteresis Zarr checkpoint chunk '{}': {}",
                chunk_path.display(),
                error
            ),
        })?;
    let expected_bytes = sample_ref.cell_count * 3 * std::mem::size_of::<f64>();
    if raw.len() != expected_bytes {
        return Err(RunError {
            message: format!(
                "Hysteresis Zarr checkpoint chunk '{}' has {} bytes, expected {}",
                chunk_path.display(),
                raw.len(),
                expected_bytes
            ),
        });
    }
    let mut values = vec![[0.0; 3]; sample_ref.cell_count];
    for component in 0..3 {
        for (cell, value) in values.iter_mut().enumerate() {
            let source_offset = (component * sample_ref.cell_count + cell) * 8;
            let mut bytes = [0_u8; 8];
            bytes.copy_from_slice(&raw[source_offset..source_offset + 8]);
            value[component] = f64::from_le_bytes(bytes);
        }
    }
    Ok(Some(values))
}

fn find_hysteresis_zarr_checkpoint_sample(
    samples_path: &Path,
    snapshot_id: &str,
) -> Result<Option<HysteresisZarrSampleRef>, RunError> {
    if !samples_path.exists() {
        return Ok(None);
    }
    let file = fs::File::open(samples_path).map_err(|error| RunError {
        message: format!(
            "Failed to open hysteresis Zarr sample index '{}': {}",
            samples_path.display(),
            error
        ),
    })?;
    for line in BufReader::new(file).lines().skip(1) {
        let line = line.map_err(|error| RunError {
            message: format!(
                "Failed to read hysteresis Zarr sample index '{}': {}",
                samples_path.display(),
                error
            ),
        })?;
        let columns: Vec<&str> = line.split(',').collect();
        if columns.len() < 12 || columns[1] != snapshot_id {
            continue;
        }
        let cell_count = columns[8].parse::<usize>().map_err(|error| RunError {
            message: format!(
                "Invalid hysteresis Zarr cell_count for checkpoint '{snapshot_id}': {error}"
            ),
        })?;
        return Ok(Some(HysteresisZarrSampleRef {
            chunk_key: columns[5].to_string(),
            cell_count,
        }));
    }
    Ok(None)
}

fn validate_hysteresis_checkpoint_cell_count(
    snapshot_id: &str,
    actual: usize,
    expected: usize,
) -> Result<(), RunError> {
    if actual != expected {
        return Err(RunError {
            message: format!(
                "Hysteresis checkpoint '{}' has {} magnetization vectors, expected {} for the current domain",
                snapshot_id, actual, expected
            ),
        });
    }
    Ok(())
}

fn write_hysteresis_zarr_metadata(
    store_dir: &Path,
    field_dir: &Path,
    cell_count: usize,
    magnetization_average_weighting: &str,
    magnetization_storage_policy: &str,
    has_average_weights: bool,
) -> Result<(), RunError> {
    fs::write(
        store_dir.join(".zgroup"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "zarr_format": 2,
        }))
        .map_err(|error| RunError {
            message: format!("Failed to serialize hysteresis Zarr group metadata: {error}"),
        })?,
    )
    .map_err(|error| RunError {
        message: format!("Failed to write hysteresis Zarr group metadata: {error}"),
    })?;
    let mut root_attrs = serde_json::json!({
        "fullmag_kind": "hysteresis_field_sequence",
        "schema_version": 1,
        "preferred_container": "zarr",
        "quantity_ids": ["m"],
        "point_index_file": "points.csv",
        "magnetization_average_weighting": magnetization_average_weighting,
        "magnetization_storage_policy": magnetization_storage_policy,
    });
    let mut field_attrs = serde_json::json!({
        "quantity_id": "m",
        "unit": "1",
        "axes": ["point", "component", "spatial_sample"],
        "component_order": ["x", "y", "z"],
        "storage_layout": "soa_component_major",
        "sample_index_file": "samples.csv",
        "cell_count": cell_count,
        "magnetization_average_weighting": magnetization_average_weighting,
        "magnetization_storage_policy": magnetization_storage_policy,
    });
    if has_average_weights {
        root_attrs["average_weights_ref"] = serde_json::json!("fields/m/average_weights");
        field_attrs["average_weights_ref"] = serde_json::json!("average_weights");
    }

    fs::write(
        store_dir.join(".zattrs"),
        serde_json::to_vec_pretty(&root_attrs).map_err(|error| RunError {
            message: format!("Failed to serialize hysteresis Zarr attrs: {error}"),
        })?,
    )
    .map_err(|error| RunError {
        message: format!("Failed to write hysteresis Zarr attrs: {error}"),
    })?;
    fs::write(
        field_dir.join(".zattrs"),
        serde_json::to_vec_pretty(&field_attrs).map_err(|error| RunError {
            message: format!("Failed to serialize hysteresis Zarr field attrs: {error}"),
        })?,
    )
    .map_err(|error| RunError {
        message: format!("Failed to write hysteresis Zarr field attrs: {error}"),
    })
}

fn write_hysteresis_average_weights_zarr(
    field_dir: &Path,
    weights: &[f64],
    cell_count: usize,
) -> Result<(), RunError> {
    if weights.len() != cell_count {
        return Err(RunError {
            message: format!(
                "Hysteresis average weights length {} does not match magnetization cell count {}",
                weights.len(),
                cell_count
            ),
        });
    }
    let weights_dir = field_dir.join("average_weights");
    fs::create_dir_all(&weights_dir).map_err(|error| RunError {
        message: format!(
            "Failed to create hysteresis average weights directory '{}': {}",
            weights_dir.display(),
            error
        ),
    })?;
    fs::write(
        weights_dir.join(".zarray"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "zarr_format": 2,
            "shape": [cell_count],
            "chunks": [cell_count],
            "dtype": "<f8",
            "compressor": serde_json::Value::Null,
            "fill_value": 0.0,
            "order": "C",
            "filters": serde_json::Value::Null,
            "dimension_separator": ".",
        }))
        .map_err(|error| RunError {
            message: format!(
                "Failed to serialize hysteresis average weights Zarr metadata: {error}"
            ),
        })?,
    )
    .map_err(|error| RunError {
        message: format!("Failed to write hysteresis average weights Zarr metadata: {error}"),
    })?;
    fs::write(
        weights_dir.join(".zattrs"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "quantity_id": "magnetization_average_weight",
            "unit": "A/m*m^3",
            "axis": "spatial_sample",
            "storage_layout": "sample_weight",
            "sample_count": cell_count,
        }))
        .map_err(|error| RunError {
            message: format!("Failed to serialize hysteresis average weights Zarr attrs: {error}"),
        })?,
    )
    .map_err(|error| RunError {
        message: format!("Failed to write hysteresis average weights Zarr attrs: {error}"),
    })?;
    let mut chunk =
        BufWriter::new(
            fs::File::create(weights_dir.join("0")).map_err(|error| RunError {
                message: format!("Failed to create hysteresis average weights chunk: {error}"),
            })?,
        );
    for weight in weights {
        chunk
            .write_all(&weight.to_le_bytes())
            .map_err(|error| RunError {
                message: format!("Failed to write hysteresis average weights chunk: {error}"),
            })?;
    }
    chunk.flush().map_err(|error| RunError {
        message: format!("Failed to flush hysteresis average weights chunk: {error}"),
    })
}

fn write_hysteresis_zarray_metadata(
    field_dir: &Path,
    sample_count: usize,
    cell_count: usize,
) -> Result<(), RunError> {
    fs::write(
        field_dir.join(".zarray"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "zarr_format": 2,
            "shape": [sample_count, 3, cell_count],
            "chunks": [1, 3, cell_count],
            "dtype": "<f8",
            "compressor": serde_json::Value::Null,
            "fill_value": 0.0,
            "order": "C",
            "filters": serde_json::Value::Null,
            "dimension_separator": ".",
        }))
        .map_err(|error| RunError {
            message: format!("Failed to serialize hysteresis Zarr array metadata: {error}"),
        })?,
    )
    .map_err(|error| RunError {
        message: format!("Failed to write hysteresis Zarr array metadata: {error}"),
    })
}

fn next_hysteresis_zarr_sample_index(samples_path: &Path) -> Result<usize, RunError> {
    if !samples_path.exists() {
        return Ok(0);
    }
    let file = fs::File::open(samples_path).map_err(|error| RunError {
        message: format!(
            "Failed to read hysteresis Zarr sample index '{}': {}",
            samples_path.display(),
            error
        ),
    })?;
    let reader = BufReader::new(file);
    Ok(reader
        .lines()
        .skip(1)
        .filter(|line| line.as_ref().is_ok_and(|row| !row.trim().is_empty()))
        .count())
}

fn hysteresis_snapshot_mesh_identity(grid_cells: [u32; 3], cell_count: usize) -> String {
    format!(
        "grid:{}x{}x{};cells:{}",
        grid_cells[0], grid_cells[1], grid_cells[2], cell_count
    )
}

fn append_hysteresis_zarr_sample_row(
    samples_path: &Path,
    sample_index: usize,
    snapshot_id: &str,
    point_id: usize,
    field_value_mT: f64,
    chunk_key: &str,
    cell_count: usize,
    grid_cells: [u32; 3],
    index_metadata: HysteresisSnapshotIndexMetadata<'_>,
    mesh_identity: &str,
    field_revision: u64,
) -> Result<(), RunError> {
    let new_file = !samples_path.exists();
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(samples_path)
        .map_err(|error| RunError {
            message: format!(
                "Failed to open hysteresis Zarr sample index '{}': {}",
                samples_path.display(),
                error
            ),
        })?;
    let mut writer = BufWriter::new(file);
    if new_file {
        writeln!(
            writer,
            "sample_index,snapshot_id,point_id,field_value_mT,quantity_id,chunk_key,grid_x,grid_y,cell_count,grid_z,component_count,dtype,branch_id,protocol_role,mesh_identity,field_revision"
        )
        .map_err(|error| RunError {
            message: format!(
                "Failed to write hysteresis Zarr sample index header '{}': {}",
                samples_path.display(),
                error
            ),
        })?;
    }
    let branch_id = index_metadata.branch_id.unwrap_or("");
    let protocol_role = index_metadata.protocol_role.unwrap_or("");
    writeln!(
        writer,
        "{sample_index},{snapshot_id},{point_id},{field_value_mT:.15e},m,{chunk_key},{},{},{cell_count},{},3,<f8,{branch_id},{protocol_role},{mesh_identity},{field_revision}",
        grid_cells[0],
        grid_cells[1],
        grid_cells[2],
    )
    .map_err(|error| RunError {
        message: format!(
            "Failed to append hysteresis Zarr sample index '{}': {}",
            samples_path.display(),
            error
        ),
    })?;
    writer.flush().map_err(|error| RunError {
        message: format!(
            "Failed to flush hysteresis Zarr sample index '{}': {}",
            samples_path.display(),
            error
        ),
    })
}

fn fem_engine_kind(engine: dispatch::FemEngine) -> fem::engine::FemEngineKind {
    match engine {
        dispatch::FemEngine::CpuNative => fem::engine::FemEngineKind::CpuNative,
        dispatch::FemEngine::NativeGpu => fem::engine::FemEngineKind::NativeGpu,
    }
}

#[derive(Clone)]
struct HysteresisProgressContext {
    point_idx: Option<usize>,
    field_m_t: f64,
    point_role: &'static str,
    branch_id: Option<String>,
}

#[cfg_attr(not(test), allow(dead_code))]
fn run_settle_at_field(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_m: &[[f64; 3]],
    H_ext: [f64; 3],
    hysteresis_progress: Option<HysteresisProgressContext>,
    pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
) -> Result<SettledFieldRun, RunError> {
    let mut backend_session = HysteresisBackendSession::new();
    run_settle_at_field_with_session(
        backend_plan,
        fem_mesh_generation_id,
        problem,
        initial_m,
        H_ext,
        hysteresis_progress,
        pipeline,
        until_seconds,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
        performance,
        &mut backend_session,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_settle_at_field_with_session(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_m: &[[f64; 3]],
    H_ext: [f64; 3],
    hysteresis_progress: Option<HysteresisProgressContext>,
    pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
) -> Result<SettledFieldRun, RunError> {
    run_settle_at_field_with_session_and_vortex(
        backend_plan,
        fem_mesh_generation_id,
        problem,
        initial_m,
        H_ext,
        hysteresis_progress,
        pipeline,
        until_seconds,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        on_step,
        performance,
        backend_session,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_settle_at_field_with_session_and_vortex(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_m: &[[f64; 3]],
    H_ext: [f64; 3],
    hysteresis_progress: Option<HysteresisProgressContext>,
    pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
) -> Result<SettledFieldRun, RunError> {
    let steps = materialize_settle_steps(pipeline);

    let mut current_magnetization = initial_m.to_vec();
    let mut accumulated_steps = Vec::new();
    let mut final_status = RunStatus::Completed;
    let mut final_provenance = crate::types::ExecutionProvenance::default();
    let mut trace = Vec::new();
    let mut previous_non_converged = false;
    let mut pending_fallback_reason: Option<String> = None;
    let mut terminal_completion: Option<StageCompletionIR> = None;
    let pipeline_common_alpha: Option<f64> = {
        let mut common_bits: Option<u64> = None;
        let mut mismatch = false;
        for planned_step in &steps {
            let alpha_opt = match &planned_step.step {
                SettleStepIR::Relax { alpha, .. } => Some(*alpha),
                SettleStepIR::DynamicsSettle { damping, .. } => Some(*damping),
                SettleStepIR::Minimize { .. } => None,
            };
            if let Some(alpha) = alpha_opt.filter(|v| v.is_finite() && *v > 0.0) {
                let bits = alpha.to_bits();
                if let Some(prev) = common_bits {
                    if prev != bits {
                        mismatch = true;
                        break;
                    }
                } else {
                    common_bits = Some(bits);
                }
            }
        }
        if mismatch {
            None
        } else {
            common_bits.map(f64::from_bits)
        }
    };

    for (settle_idx, planned_step) in steps.into_iter().enumerate() {
        if planned_step.run_condition == PlannedSettleStepCondition::OnPreviousNonConverged
            && !previous_non_converged
        {
            continue;
        }
        let step = planned_step.step;
        if let Some(progress) = hysteresis_progress.as_ref() {
            if !settle_step_applies_to_context(&step, progress) {
                trace.push(settle_trace_entry(
                    progress.point_idx,
                    Some(progress.point_role),
                    progress.field_m_t,
                    settle_idx,
                    &step,
                    "skipped".to_string(),
                    Some(format!("applies_to_not_matching_{}", progress.point_role)),
                    0,
                    Some(resolved_settle_timestep(backend_plan, &step, None)),
                    None,
                    None,
                ));
                continue;
            }
        }
        let fallback_reason = planned_step.fallback_reason.clone().or_else(|| {
            if previous_non_converged {
                pending_fallback_reason.take()
            } else {
                None
            }
        });
        if let Some(progress) = hysteresis_progress.as_ref() {
            let averaging = hysteresis_averaging_context(backend_plan);
            let stats = pre_solver_hysteresis_stats(&current_magnetization, H_ext, &averaging);
            let action = (*on_step)(hysteresis_progress_update(
                backend_plan,
                &fem_mesh_generation_id,
                progress.point_idx,
                progress.field_m_t,
                settle_idx,
                &step,
                Some(&current_magnetization),
                Some(&stats),
            ));
            match action {
                StepAction::Continue => {}
                StepAction::Stop => {
                    final_status = RunStatus::Cancelled;
                    trace.push(settle_trace_entry(
                        progress.point_idx,
                        Some(progress.point_role),
                        progress.field_m_t,
                        settle_idx,
                        &step,
                        "cancelled".to_string(),
                        fallback_reason.clone(),
                        0,
                        Some(resolved_settle_timestep(backend_plan, &step, None)),
                        None,
                        None,
                    ));
                    break;
                }
                StepAction::Pause => {
                    final_status = RunStatus::Paused;
                    trace.push(settle_trace_entry(
                        progress.point_idx,
                        Some(progress.point_role),
                        progress.field_m_t,
                        settle_idx,
                        &step,
                        "paused".to_string(),
                        fallback_reason.clone(),
                        0,
                        Some(resolved_settle_timestep(backend_plan, &step, None)),
                        None,
                        None,
                    ));
                    break;
                }
            }
        }
        let control = settle_step_relaxation_control(&step)?;

        let step_input_magnetization = current_magnetization.clone();
        let mut retry_attempt = 0;
        let mut retry_timestep_override = None;
        let mut last_fallback_reason = fallback_reason;
        let executed_run = loop {
            let step_until_seconds =
                settle_step_until_seconds(&step, until_seconds, retry_timestep_override);
            let resolved_timestep =
                resolved_settle_timestep(backend_plan, &step, retry_timestep_override);
            let timestep_override =
                retry_timestep_override.or_else(|| settle_step_timestep_s(&step));
            let step_alpha_override = match &step {
                SettleStepIR::Relax { alpha, .. } => {
                    Some(*alpha).filter(|v| v.is_finite() && *v > 0.0)
                }
                SettleStepIR::DynamicsSettle { damping, .. } => {
                    Some(*damping).filter(|v| v.is_finite() && *v > 0.0)
                }
                SettleStepIR::Minimize { .. } => pipeline_common_alpha,
            };
            let solve_start = std::time::Instant::now();
            let mut executed_run = execute_settle_step_at_field(
                backend_plan,
                fem_mesh_generation_id,
                problem,
                &step_input_magnetization,
                H_ext,
                control.clone(),
                step_until_seconds,
                timestep_override,
                step_alpha_override,
                field_every_n,
                display_selection,
                interrupt_requested,
                initial_snapshot && settle_idx == 0 && retry_attempt == 0,
                hysteresis_progress
                    .as_ref()
                    .map(|progress| (progress.point_idx, progress.field_m_t, settle_idx, &step)),
                on_step,
                performance,
                backend_session,
                terminal_vortex,
            )?;
            let solve_wall_time_ns = solve_start.elapsed().as_nanos() as u64;
            if executed_run
                .result
                .steps
                .iter()
                .any(|stats| stats.step > 0 || stats.rhs_evals > 0)
            {
                let context = crate::physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_backend_plan(
                    problem,
                    backend_plan,
                )?;
                if relaxation_algorithm_is_direct_minimizer(control.algorithm) {
                    context.observe_energy_evaluation(&mut executed_run.provenance);
                } else {
                    context.observe_workflow(&mut executed_run.provenance);
                }
            }
            merge_hysteresis_execution_provenance(&mut final_provenance, &executed_run.provenance);
            let settle_status = settle_status_for_step(&step, &executed_run.result);
            if let Some(progress) = hysteresis_progress.as_ref() {
                let mut entry = settle_trace_entry(
                    progress.point_idx,
                    Some(progress.point_role),
                    progress.field_m_t,
                    settle_idx,
                    &step,
                    settle_status.to_string(),
                    last_fallback_reason.clone(),
                    retry_attempt,
                    Some(resolved_timestep),
                    executed_run.result.completion.as_ref(),
                    executed_run.result.steps.last(),
                );
                entry.solve_wall_time_ns = Some(solve_wall_time_ns);
                trace.push(entry);
            }
            if settle_status != "non_converged"
                || settle_step_on_non_convergence(&step) != "retry_with_smaller_dt"
                || retry_attempt >= settle_step_retry_max_attempts(&step)
            {
                break executed_run;
            }
            retry_attempt += 1;
            retry_timestep_override =
                Some(resolved_timestep * settle_step_retry_timestep_scale(&step)?);
            last_fallback_reason = Some("retry_with_smaller_dt".to_string());
        };

        current_magnetization = executed_run.result.final_magnetization.clone();
        terminal_completion = executed_run.result.completion.clone();
        accumulated_steps.extend(executed_run.result.steps.clone());
        final_status = executed_run.result.status;
        let settle_status = settle_status_for_step(&step, &executed_run.result);
        previous_non_converged = settle_status == "non_converged";
        if let Some(progress) = hysteresis_progress.as_ref() {
            let action = (*on_step)(hysteresis_progress_update(
                backend_plan,
                &fem_mesh_generation_id,
                progress.point_idx,
                progress.field_m_t,
                settle_idx,
                &step,
                Some(&current_magnetization),
                executed_run.result.steps.last(),
            ));
            match action {
                StepAction::Continue => {}
                StepAction::Stop => {
                    final_status = RunStatus::Cancelled;
                    break;
                }
                StepAction::Pause => {
                    final_status = RunStatus::Paused;
                    break;
                }
            }
        }

        if previous_non_converged {
            match settle_step_on_non_convergence(&step) {
                "continue_with_warning" => break,
                "run_next_algorithm" => {
                    pending_fallback_reason = Some("previous_step_non_converged".to_string());
                }
                "retry_with_smaller_dt" => break,
                "stop_stage" => {
                    return Err(RunError {
                        message: format!(
                            "Hysteresis settle step {} did not converge and requested stop_stage",
                            settle_idx
                        ),
                    });
                }
                other => {
                    return Err(RunError {
                        message: format!(
                            "Unsupported hysteresis on_non_convergence policy '{}'",
                            other
                        ),
                    });
                }
            }
        }
    }

    Ok(SettledFieldRun {
        executed_run: ExecutedRun {
            result: RunResult {
                status: final_status,
                steps: accumulated_steps,
                final_magnetization: current_magnetization,
                completion: terminal_completion,
            },
            initial_magnetization: initial_m.to_vec(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: final_provenance,
        },
        trace,
    })
}

fn settle_step_relaxation_control(step: &SettleStepIR) -> Result<RelaxationControlIR, RunError> {
    let control = match step {
        SettleStepIR::Relax {
            method,
            torque_tolerance,
            max_steps,
            max_pseudotime_s,
            max_physical_time_s,
            ..
        } => {
            let algorithm = settle_relaxation_algorithm(method)?;
            RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: Some(*torque_tolerance),
                    energy_tolerance_j: None,
                    max_steps: Some(*max_steps as u64),
                    max_relaxation_time_s: resolve_settle_relaxation_time(
                        algorithm,
                        *max_pseudotime_s,
                        *max_physical_time_s,
                    )?,
                },
            }
        }
        SettleStepIR::Minimize {
            method,
            torque_tolerance,
            energy_tolerance,
            max_steps,
            max_pseudotime_s,
            max_physical_time_s,
            ..
        } => {
            let algorithm = settle_minimize_algorithm(method)?;
            RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: Some(*torque_tolerance),
                    energy_tolerance_j: Some(*energy_tolerance),
                    max_steps: Some(*max_steps as u64),
                    max_relaxation_time_s: resolve_settle_relaxation_time(
                        algorithm,
                        *max_pseudotime_s,
                        *max_physical_time_s,
                    )?,
                },
            }
        }
        SettleStepIR::DynamicsSettle {
            method,
            max_steps,
            max_pseudotime_s,
            max_physical_time_s,
            ..
        } => {
            let algorithm = settle_dynamics_algorithm(method)?;
            RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(*max_steps as u64),
                    max_relaxation_time_s: resolve_settle_relaxation_time(
                        algorithm,
                        *max_pseudotime_s,
                        *max_physical_time_s,
                    )?,
                },
            }
        }
    };
    Ok(control)
}

fn resolve_settle_relaxation_time(
    algorithm: RelaxationAlgorithmIR,
    max_pseudotime_s: Option<f64>,
    max_physical_time_s: Option<f64>,
) -> Result<Option<f64>, RunError> {
    if max_pseudotime_s.is_some()
        && max_physical_time_s.is_some()
        && max_pseudotime_s != max_physical_time_s
    {
        return Err(RunError {
            message: "hysteresis settle max_pseudotime_s conflicts with max_physical_time_s"
                .to_string(),
        });
    }
    if relaxation_algorithm_is_direct_minimizer(algorithm) {
        let alias = if max_pseudotime_s.is_some() {
            "max_pseudotime_s"
        } else if max_physical_time_s.is_some() {
            "max_physical_time_s"
        } else {
            return Ok(None);
        };
        return Err(RunError {
            message: format!(
                "hysteresis settle method '{}' is a direct minimizer and rejects seconds-valued alias {alias}; use max_steps",
                algorithm.as_str()
            ),
        });
    }
    Ok(max_physical_time_s.or(max_pseudotime_s))
}

fn relaxation_algorithm_is_direct_minimizer(algorithm: RelaxationAlgorithmIR) -> bool {
    matches!(
        algorithm,
        RelaxationAlgorithmIR::ProjectedGradientBb
            | RelaxationAlgorithmIR::NonlinearCg
            | RelaxationAlgorithmIR::TangentPlaneImplicit
    )
}

fn settle_relaxation_algorithm(method: &str) -> Result<RelaxationAlgorithmIR, RunError> {
    match method {
        "llg_overdamped" => Ok(RelaxationAlgorithmIR::LlgOverdamped),
        "projected_gradient_bb" => Ok(RelaxationAlgorithmIR::ProjectedGradientBb),
        "nonlinear_cg" => Ok(RelaxationAlgorithmIR::NonlinearCg),
        "tangent_plane_implicit" => Ok(RelaxationAlgorithmIR::TangentPlaneImplicit),
        other => Err(RunError {
            message: format!("unsupported hysteresis relax method '{other}'"),
        }),
    }
}

fn settle_minimize_algorithm(method: &str) -> Result<RelaxationAlgorithmIR, RunError> {
    match method {
        "projected_gradient_bb" => Ok(RelaxationAlgorithmIR::ProjectedGradientBb),
        "nonlinear_cg" => Ok(RelaxationAlgorithmIR::NonlinearCg),
        "tangent_plane_implicit" => Ok(RelaxationAlgorithmIR::TangentPlaneImplicit),
        other => Err(RunError {
            message: format!("unsupported hysteresis minimize method '{other}'"),
        }),
    }
}

fn settle_dynamics_algorithm(method: &str) -> Result<RelaxationAlgorithmIR, RunError> {
    match method {
        "heun_dynamics_settle" | "llg_overdamped" => Ok(RelaxationAlgorithmIR::LlgOverdamped),
        other => Err(RunError {
            message: format!("unsupported hysteresis dynamics_settle method '{other}'"),
        }),
    }
}

fn ensure_fdm_settle_timestep(plan: &mut fullmag_ir::FdmPlanIR) {
    if plan.fixed_timestep.is_none() && plan.adaptive_timestep.is_none() {
        plan.fixed_timestep = Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS);
    }
}

fn ensure_fdm_multilayer_settle_timestep(plan: &mut fullmag_ir::FdmMultilayerPlanIR) {
    if plan.fixed_timestep.is_none() {
        plan.fixed_timestep = Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS);
    }
}

fn ensure_fem_settle_timestep(plan: &mut fullmag_ir::FemPlanIR) {
    if plan.fixed_timestep.is_none() && plan.adaptive_timestep.is_none() {
        plan.fixed_timestep = Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS);
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HysteresisBackendSessionStats {
    fdm_cuda_create_count: usize,
    fdm_cuda_reuse_count: usize,
    fdm_cuda_magnetization_upload_count: usize,
    fdm_cuda_magnetization_upload_skipped_count: usize,
    fdm_multilayer_cuda_create_count: usize,
    fdm_multilayer_cuda_reuse_count: usize,
    fdm_multilayer_cuda_magnetization_upload_count: usize,
    fdm_multilayer_cuda_magnetization_upload_skipped_count: usize,
    fem_native_create_count: usize,
    fem_native_reuse_count: usize,
    fem_native_magnetization_upload_count: usize,
    fem_native_magnetization_upload_skipped_count: usize,
}

struct HysteresisBackendSession {
    #[cfg(feature = "cuda")]
    fdm_cuda: crate::fdm::gpu::cuda::execute::PersistentCudaFdmSession,
    #[cfg(feature = "cuda")]
    fdm_multilayer_cuda: crate::fdm::gpu::cuda::multilayer::PersistentCudaMultilayerSession,
    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    fem_native: crate::native_fem::PersistentNativeFemSession,
    /// Pre-allocated CPU host ring buffer for FDM CPU & non-persistent fallback lanes.
    cpu_ring: Option<crate::hysteresis_supervisor::CpuHostRingBuffer>,
    supervisor_ring_slot_count: u32,
    supervisor_needs_thermal_prealloc: bool,
    /// Wall-clock gate of the caller's live cadence. Every settle step keeps
    /// it, so a fast minimizer does not copy the full field on each iteration.
    live_field_min_interval: std::time::Duration,
}

impl HysteresisBackendSession {
    fn new() -> Self {
        Self {
            live_field_min_interval: std::time::Duration::ZERO,
            #[cfg(feature = "cuda")]
            fdm_cuda: crate::fdm::gpu::cuda::execute::PersistentCudaFdmSession::new(),
            #[cfg(feature = "cuda")]
            fdm_multilayer_cuda:
                crate::fdm::gpu::cuda::multilayer::PersistentCudaMultilayerSession::new(),
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            fem_native: crate::native_fem::PersistentNativeFemSession::new(),
            cpu_ring: None,
            supervisor_ring_slot_count: 0,
            supervisor_needs_thermal_prealloc: false,
        }
    }

    fn configure_supervisor(
        &mut self,
        slot_count: u32,
        needs_thermal_prealloc: bool,
        spin_count: usize,
    ) -> Result<(), RunError> {
        self.supervisor_ring_slot_count = slot_count;
        self.supervisor_needs_thermal_prealloc = needs_thermal_prealloc;
        #[cfg(feature = "cuda")]
        {
            self.fdm_cuda
                .configure_supervisor(slot_count, needs_thermal_prealloc);
            self.fdm_multilayer_cuda
                .configure_supervisor(slot_count, needs_thermal_prealloc);
        }
        #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
        self.fem_native
            .configure_supervisor(slot_count, needs_thermal_prealloc);
        self.cpu_ring = if slot_count > 0 {
            Some(crate::hysteresis_supervisor::CpuHostRingBuffer::new(
                slot_count, spin_count,
            )?)
        } else {
            None
        };
        Ok(())
    }

    fn has_active_persistent_device_backend(&self, backend_plan: &BackendPlanIR) -> bool {
        match backend_plan {
            BackendPlanIR::Fdm(_) => {
                #[cfg(feature = "cuda")]
                {
                    self.fdm_cuda.has_active_backend()
                }
                #[cfg(not(feature = "cuda"))]
                {
                    false
                }
            }
            BackendPlanIR::FdmMultilayer(_) => {
                #[cfg(feature = "cuda")]
                {
                    self.fdm_multilayer_cuda.has_active_backend()
                }
                #[cfg(not(feature = "cuda"))]
                {
                    false
                }
            }
            BackendPlanIR::Fem(_) => {
                #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
                {
                    self.fem_native.has_active_backend()
                }
                #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
                {
                    false
                }
            }
            _ => false,
        }
    }

    fn supervisor_save_slot(
        &mut self,
        backend_plan: &BackendPlanIR,
        slot: u32,
        cpu_m: &[[f64; 3]],
    ) -> Result<(), RunError> {
        match backend_plan {
            #[cfg(feature = "cuda")]
            BackendPlanIR::Fdm(_) if self.fdm_cuda.has_active_backend() => {
                self.fdm_cuda.supervisor_save_slot(slot)
            }
            #[cfg(feature = "cuda")]
            BackendPlanIR::FdmMultilayer(_) if self.fdm_multilayer_cuda.has_active_backend() => {
                self.fdm_multilayer_cuda.supervisor_save_slot(slot)
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            BackendPlanIR::Fem(_) if self.fem_native.has_active_backend() => {
                self.fem_native.supervisor_save_slot(slot)
            }
            _ => {
                let ring = self.cpu_ring.as_mut().ok_or_else(|| RunError {
                    message: "Supervisor CPU ring buffer not configured".to_string(),
                })?;
                ring.save_slot(slot, cpu_m)
            }
        }
    }

    fn supervisor_restore_slot(
        &mut self,
        backend_plan: &BackendPlanIR,
        slot: u32,
        cpu_m: &mut [[f64; 3]],
    ) -> Result<(), RunError> {
        match backend_plan {
            #[cfg(feature = "cuda")]
            BackendPlanIR::Fdm(_) if self.fdm_cuda.has_active_backend() => {
                self.fdm_cuda.supervisor_restore_slot(slot)
            }
            #[cfg(feature = "cuda")]
            BackendPlanIR::FdmMultilayer(_) if self.fdm_multilayer_cuda.has_active_backend() => {
                self.fdm_multilayer_cuda.supervisor_restore_slot(slot)
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            BackendPlanIR::Fem(_) if self.fem_native.has_active_backend() => {
                self.fem_native.supervisor_restore_slot(slot)
            }
            _ => {
                let ring = self.cpu_ring.as_ref().ok_or_else(|| RunError {
                    message: "Supervisor CPU ring buffer not configured".to_string(),
                })?;
                ring.restore_slot(slot, cpu_m)
            }
        }
    }

    fn supervisor_perturb(
        &mut self,
        backend_plan: &BackendPlanIR,
        cpu_m: &mut [[f64; 3]],
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> Result<(), RunError> {
        match backend_plan {
            #[cfg(feature = "cuda")]
            BackendPlanIR::Fdm(_) if self.fdm_cuda.has_active_backend() => {
                self.fdm_cuda.supervisor_perturb(angle_rad, mode_flags, seed)
            }
            #[cfg(feature = "cuda")]
            BackendPlanIR::FdmMultilayer(_) if self.fdm_multilayer_cuda.has_active_backend() => {
                self.fdm_multilayer_cuda
                    .supervisor_perturb(angle_rad, mode_flags, seed)
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            BackendPlanIR::Fem(_) if self.fem_native.has_active_backend() => {
                self.fem_native
                    .supervisor_perturb(angle_rad, mode_flags, seed)
            }
            _ => crate::hysteresis_supervisor::perturb_backend_cpu_magnetization_rayon(
                backend_plan,
                cpu_m,
                angle_rad,
                mode_flags,
                seed,
            ),
        }
    }

    /// Start the next settle from `magnetization` on whichever side owns the state.
    fn supervisor_set_magnetization(
        &mut self,
        backend_plan: &BackendPlanIR,
        magnetization: Vec<[f64; 3]>,
        cpu_m: &mut Vec<[f64; 3]>,
    ) -> Result<(), RunError> {
        match backend_plan {
            #[cfg(feature = "cuda")]
            BackendPlanIR::Fdm(_) if self.fdm_cuda.has_active_backend() => self
                .fdm_cuda
                .supervisor_upload_magnetization(&magnetization),
            BackendPlanIR::Fdm(_) => {
                *cpu_m = magnetization;
                Ok(())
            }
            _ => Err(RunError {
                message: "supervisor_set_magnetization supports single-grid FDM only".to_string(),
            }),
        }
    }

    /// Smallest-eigenvalue stability test of the current state at `H_ext`, plus the
    /// descent start along the unstable mode when `descend` is set and one exists.
    /// On the GPU lane the caller restores the resident state from its ring slot.
    fn supervisor_stability_test(
        &mut self,
        backend_plan: &BackendPlanIR,
        H_ext: [f64; 3],
        cpu_m: &[[f64; 3]],
        moments: Option<&[f64]>,
        seed: u64,
        descend: bool,
    ) -> Result<(StabilityReport, Option<Vec<[f64; 3]>>), RunError> {
        let BackendPlanIR::Fdm(fdm) = backend_plan else {
            return Err(RunError {
                message: "supervisor_stability_test supports single-grid FDM only".to_string(),
            });
        };
        type Outcome = Result<(StabilityReport, Option<Vec<[f64; 3]>>), RunError>;
        let run = |m: &[[f64; 3]], field: &mut FieldEvaluator<'_>| -> Outcome {
            let system = TangentSystem::from_fdm_plan(fdm, m, moments)?;
            let report = test_tangent_stability(&system, field, seed)?;
            let lower_state = if descend
                && matches!(
                    report.verdict,
                    StabilityVerdict::Saddle | StabilityVerdict::Marginal
                ) {
                descend_along_mode(&system, &report.mode, field, seed)?
            } else {
                None
            };
            Ok((report, lower_state))
        };
        #[cfg(feature = "cuda")]
        if self.fdm_cuda.has_active_backend() {
            let resident = self.fdm_cuda.copy_resident_m(cpu_m.len())?;
            return run(&resident, &mut |m| self.fdm_cuda.supervisor_effective_field(m));
        }
        let mut plan = fdm.clone();
        plan.initial_magnetization = cpu_m.to_vec();
        plan.external_field = Some(H_ext);
        plan.temperature = None;
        plan.thermal_seed_config = None;
        let (problem, _) = crate::fdm::cpu::reference::build_snapshot_problem_and_state(&plan)?;
        let mut workspace = problem.create_workspace();
        run(cpu_m, &mut |m| {
            Ok(problem.effective_field_from_vectors_ws(m, &mut workspace))
        })
    }

    fn supervisor_set_thermal(
        &mut self,
        backend_plan: &BackendPlanIR,
        temperature_k: f64,
        seed: u64,
    ) -> Result<(), RunError> {
        match backend_plan {
            #[cfg(feature = "cuda")]
            BackendPlanIR::Fdm(_) if self.fdm_cuda.has_active_backend() => {
                self.fdm_cuda.supervisor_set_thermal(temperature_k, seed)
            }
            #[cfg(feature = "cuda")]
            BackendPlanIR::FdmMultilayer(_) if self.fdm_multilayer_cuda.has_active_backend() => {
                self.fdm_multilayer_cuda
                    .supervisor_set_thermal(temperature_k, seed)
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            BackendPlanIR::Fem(_) if self.fem_native.has_active_backend() => {
                self.fem_native.supervisor_set_thermal(temperature_k, seed)
            }
            _ => Ok(()),
        }
    }

    fn sync_host_magnetization_if_device_resident(
        &self,
        backend_plan: &BackendPlanIR,
        cpu_m: &mut Vec<[f64; 3]>,
    ) -> Result<(), RunError> {
        match backend_plan {
            #[cfg(feature = "cuda")]
            BackendPlanIR::Fdm(fdm) if self.fdm_cuda.has_active_backend() => {
                *cpu_m = self
                    .fdm_cuda
                    .copy_resident_m(fdm.initial_magnetization.len())?;
                Ok(())
            }
            #[cfg(feature = "cuda")]
            BackendPlanIR::FdmMultilayer(ml) if self.fdm_multilayer_cuda.has_active_backend() => {
                *cpu_m = self.fdm_multilayer_cuda.copy_resident_m(ml)?;
                Ok(())
            }
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            BackendPlanIR::Fem(fem) if self.fem_native.has_active_backend() => {
                *cpu_m = self
                    .fem_native
                    .copy_resident_m(fem.initial_magnetization.len())?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn clear_fdm(&mut self) {
        #[cfg(feature = "cuda")]
        {
            self.fdm_cuda.clear();
            self.fdm_multilayer_cuda.clear();
        }
    }

    fn clear_fem(&mut self) {
        #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
        self.fem_native.clear();
    }

    #[cfg(test)]
    fn stats(&self) -> HysteresisBackendSessionStats {
        let mut stats = HysteresisBackendSessionStats::default();
        #[cfg(feature = "cuda")]
        {
            let fdm = self.fdm_cuda.stats();
            stats.fdm_cuda_create_count = fdm.create_count;
            stats.fdm_cuda_reuse_count = fdm.reuse_count;
            stats.fdm_cuda_magnetization_upload_count = fdm.magnetization_upload_count;
            stats.fdm_cuda_magnetization_upload_skipped_count =
                fdm.magnetization_upload_skipped_count;
            let ml = self.fdm_multilayer_cuda.stats();
            stats.fdm_multilayer_cuda_create_count = ml.create_count;
            stats.fdm_multilayer_cuda_reuse_count = ml.reuse_count;
            stats.fdm_multilayer_cuda_magnetization_upload_count = ml.magnetization_upload_count;
            stats.fdm_multilayer_cuda_magnetization_upload_skipped_count =
                ml.magnetization_upload_skipped_count;
        }
        #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
        {
            let fem = self.fem_native.stats();
            stats.fem_native_create_count = fem.create_count;
            stats.fem_native_reuse_count = fem.reuse_count;
            stats.fem_native_magnetization_upload_count = fem.magnetization_upload_count;
            stats.fem_native_magnetization_upload_skipped_count =
                fem.magnetization_upload_skipped_count;
        }
        stats
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct SupervisorStepOptions {
    /// Use device-resident persistent session with `skip_m_download = true` (zero `copy_m`).
    device_resident_no_download: bool,
    /// Persistent backend already holds the current magnetization on device (zero H2D upload).
    use_device_state: bool,
    /// Optional in-place `(temperature_K, thermal_seed)` override for thermal kick / isothermal dwell.
    thermal_override: Option<(f64, u64)>,
    /// Optional in-place integrator override (e.g. `IntegratorChoice::Heun` for thermal sLLG).
    integrator_override: Option<fullmag_ir::IntegratorChoice>,
    /// Run fixed-step dynamics (`relaxation = None`) for thermal kick / isothermal dwell.
    disable_relaxation_for_heun_dynamics: bool,
}

#[allow(clippy::too_many_arguments)]
fn execute_settle_step_at_field(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_magnetization: &[[f64; 3]],
    H_ext: [f64; 3],
    control: RelaxationControlIR,
    until_seconds: f64,
    timestep_override: Option<f64>,
    step_alpha_override: Option<f64>,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_progress: Option<(Option<usize>, f64, usize, &SettleStepIR)>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
) -> Result<ExecutedRun, RunError> {
    execute_settle_step_at_field_with_options(
        backend_plan,
        fem_mesh_generation_id,
        problem,
        initial_magnetization,
        H_ext,
        control,
        until_seconds,
        timestep_override,
        step_alpha_override,
        field_every_n,
        display_selection,
        interrupt_requested,
        initial_snapshot,
        hysteresis_progress,
        on_step,
        performance,
        backend_session,
        terminal_vortex,
        SupervisorStepOptions::default(),
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_settle_step_at_field_with_options(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    initial_magnetization: &[[f64; 3]],
    H_ext: [f64; 3],
    control: RelaxationControlIR,
    until_seconds: f64,
    timestep_override: Option<f64>,
    step_alpha_override: Option<f64>,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    initial_snapshot: bool,
    hysteresis_progress: Option<(Option<usize>, f64, usize, &SettleStepIR)>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
    terminal_vortex: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    options: SupervisorStepOptions,
) -> Result<ExecutedRun, RunError> {
    performance.begin_hysteresis_segment();
    let _ = display_selection;
    match backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            let mut mutated_fdm = fdm.clone();
            if let Some(alpha) = step_alpha_override.filter(|v| v.is_finite() && *v > 0.0) {
                mutated_fdm.material.damping = alpha;
                mutated_fdm.material.alpha_field = None;
            }
            if !options.use_device_state {
                mutated_fdm.initial_magnetization = initial_magnetization.to_vec();
            }
            mutated_fdm.external_field = Some(H_ext);
            mutated_fdm.relaxation = if options.disable_relaxation_for_heun_dynamics {
                None
            } else {
                Some(control)
            };
            if let Some(integrator) = options.integrator_override {
                mutated_fdm.integrator = Some(integrator);
            }
            if let Some((temp_k, seed)) = options.thermal_override {
                if temp_k > 0.0 {
                    mutated_fdm.temperature = Some(temp_k);
                    mutated_fdm.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                        runtime_stream: None,
                        policy: fullmag_ir::SeedPolicy::Fixed,
                        seed: Some(seed),
                    });
                } else {
                    mutated_fdm.temperature = None;
                    mutated_fdm.thermal_seed_config = None;
                }
            }
            ensure_fdm_settle_timestep(&mut mutated_fdm);
            if let Some(dt) = timestep_override {
                mutated_fdm.fixed_timestep = Some(dt);
                mutated_fdm.adaptive_timestep = None;
            }

            let resolution =
                dispatch::resolve_fdm_engine_for_plan_with_trail(problem, &mutated_fdm)?;
            let mut live_on_step = |update: StepUpdate| {
                performance.observe_hysteresis_numeric(&update);
                let update = annotate_hysteresis_live_update(update, hysteresis_progress);
                (*on_step)(update)
            };
            let grid = [fdm.grid.cells[0], fdm.grid.cells[1], fdm.grid.cells[2]];
            let live = LiveStepConsumer {
                grid,
                field_cadence: crate::LiveFieldCadence::new(
                    field_every_n,
                    backend_session.live_field_min_interval,
                )
                .without_full_catalog(),
                initial_snapshot,
                display_selection: None,
                interrupt_requested,
                on_step: &mut live_on_step,
            };
            let requested_device =
                crate::solver_runtime::selection::requested_registry_device_for_fdm(problem);
            let has_dynamic_field_drive = mutated_fdm
                .field_drives
                .iter()
                .any(|drive| !matches!(drive.waveform, fullmag_ir::TimeDependenceIR::Constant));
            let mut executed = match resolution.engine {
                #[cfg(feature = "cuda")]
                dispatch::FdmEngine::CudaFdm
                    if mutated_fdm.spin_transport_plans.is_empty()
                        && mutated_fdm.fdm_gpu_charge_transports.is_empty()
                        && !has_dynamic_field_drive =>
                {
                    if options.device_resident_no_download {
                        backend_session.fdm_cuda.execute_cuda_fdm_device_resident(
                            problem.backend_policy.requested_backend,
                            &requested_device,
                            problem.validation_profile.execution_mode,
                            &mutated_fdm,
                            until_seconds,
                            terminal_vortex.map(|vt| &vt.config),
                            options.use_device_state,
                        )?
                    } else if let Some(vt) = terminal_vortex {
                        backend_session.fdm_cuda.execute_cuda_fdm_with_terminal_vortex(
                            problem.backend_policy.requested_backend,
                            &requested_device,
                            problem.validation_profile.execution_mode,
                            &mutated_fdm,
                            until_seconds,
                            &[],
                            Some(live),
                            None,
                            None,
                            Some(&vt.config),
                        )?
                    } else {
                        backend_session.fdm_cuda.execute_cuda_fdm(
                            problem.backend_policy.requested_backend,
                            &requested_device,
                            problem.validation_profile.execution_mode,
                            &mutated_fdm,
                            until_seconds,
                            &[],
                            Some(live),
                            None,
                            None,
                        )?
                    }
                }
                engine => {
                    backend_session.clear_fdm();
                    if options.use_device_state {
                        mutated_fdm.initial_magnetization = initial_magnetization.to_vec();
                    }
                    if let Some(vt) = terminal_vortex {
                        dispatch::execute_fdm_in_mode_with_terminal_vortex(
                            engine,
                            problem.backend_policy.requested_backend,
                            &requested_device,
                            problem.validation_profile.execution_mode,
                            &mutated_fdm,
                            until_seconds,
                            &[],
                            Some(live),
                            None,
                            Some(&vt.config),
                        )?
                    } else {
                        dispatch::execute_fdm_in_mode(
                            engine,
                            problem.backend_policy.requested_backend,
                            &requested_device,
                            problem.validation_profile.execution_mode,
                            &mutated_fdm,
                            until_seconds,
                            &[],
                            Some(live),
                            None,
                        )?
                    }
                }
            };
            crate::attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            Ok(executed)
        }
        BackendPlanIR::Fem(fem) => {
            let stage_context = crate::types::FemStageExecutionContext::from_mesh_identity(
                crate::types::StageFemMeshIdentity::from_generation_id(
                    fem_mesh_generation_id
                        .clone()
                        .expect("FEM hysteresis stage generation"),
                ),
            );
            let mut mutated_fem = fem.clone();
            if let Some(alpha) = step_alpha_override.filter(|v| v.is_finite() && *v > 0.0) {
                mutated_fem.material.damping = alpha;
                mutated_fem.material.alpha_field = None;
            }
            if !options.use_device_state {
                mutated_fem.initial_magnetization = initial_magnetization.to_vec();
            }
            mutated_fem.external_field = Some(H_ext);
            mutated_fem.relaxation = if options.disable_relaxation_for_heun_dynamics {
                None
            } else {
                Some(control)
            };
            if let Some(integrator) = options.integrator_override {
                mutated_fem.integrator = Some(integrator);
            }
            if let Some((temp_k, seed)) = options.thermal_override {
                if temp_k > 0.0 {
                    mutated_fem.temperature = Some(temp_k);
                    mutated_fem.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                        runtime_stream: None,
                        policy: fullmag_ir::SeedPolicy::Fixed,
                        seed: Some(seed),
                    });
                } else {
                    mutated_fem.temperature = None;
                    mutated_fem.thermal_seed_config = None;
                }
            }
            ensure_fem_settle_timestep(&mut mutated_fem);
            if let Some(dt) = timestep_override {
                mutated_fem.fixed_timestep = Some(dt);
                mutated_fem.adaptive_timestep = None;
            }

            let resolution = dispatch::resolve_fem_engine_for_plan_with_trail(
                problem,
                &mutated_fem,
                field_every_n != u64::MAX,
            )?;
            let mut live_on_step = |update: StepUpdate| {
                performance.observe_hysteresis_numeric(&update);
                let update = annotate_hysteresis_live_update(update, hysteresis_progress);
                (*on_step)(update)
            };
            let grid = [mutated_fem.initial_magnetization.len() as u32, 1, 1];
            let live = LiveStepConsumer {
                grid,
                field_cadence: crate::LiveFieldCadence::new(
                    field_every_n,
                    backend_session.live_field_min_interval,
                )
                .without_full_catalog(),
                initial_snapshot,
                display_selection: None,
                interrupt_requested,
                on_step: &mut live_on_step,
            };
            let engine_kind = fem_engine_kind(resolution.engine);
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            let fem_vortex_tracker = terminal_vortex.and_then(|vt| {
                crate::native_fem::mtj_transport::NativeFemVortexTrackerContext::from_plan(
                    &mutated_fem,
                    Some(vt),
                )
            });
            #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
            if crate::native_fem::PersistentNativeFemSession::is_eligible_with_supervisor(
                &mutated_fem,
                backend_session.supervisor_needs_thermal_prealloc,
            ) {
                let mut executed = if options.device_resident_no_download {
                    backend_session
                        .fem_native
                        .execute_relax_with_context_device_resident(
                            engine_kind,
                            &mutated_fem,
                            &stage_context,
                            until_seconds,
                            fullmag_ir::ExecutionMode::Strict,
                            fem_vortex_tracker.as_ref(),
                            options.use_device_state,
                        )?
                } else if let Some(tracker) = fem_vortex_tracker.as_ref() {
                    backend_session
                        .fem_native
                        .execute_relax_with_context_and_vortex(
                            engine_kind,
                            &mutated_fem,
                            &stage_context,
                            until_seconds,
                            Some(live),
                            fullmag_ir::ExecutionMode::Strict,
                            Some(tracker),
                        )?
                } else {
                    backend_session.fem_native.execute_relax_with_context(
                        engine_kind,
                        &mutated_fem,
                        &stage_context,
                        until_seconds,
                        Some(live),
                        fullmag_ir::ExecutionMode::Strict,
                    )?
                };
                crate::attach_resolved_fallback_to_executed_run(
                    &mut executed,
                    resolution.fallback,
                );
                crate::attach_fem_crossover_decision_to_executed_run(
                    &mut executed,
                    resolution.fem_crossover_decision,
                );
                return Ok(executed);
            }
            backend_session.clear_fem();
            if options.use_device_state {
                mutated_fem.initial_magnetization = initial_magnetization.to_vec();
            }
            let physics_execution_context =
                crate::physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_backend_plan(
                    problem,
                    backend_plan,
                )?;
            let mut executed = fem::relax::execute_fem_relax_with_context_in_mode_and_vortex(
                engine_kind,
                &mutated_fem,
                &stage_context,
                until_seconds,
                &[],
                Some(live),
                None,
                Some(&physics_execution_context),
                fullmag_ir::ExecutionMode::Strict,
                terminal_vortex,
            )?;
            crate::attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            crate::attach_fem_crossover_decision_to_executed_run(
                &mut executed,
                resolution.fem_crossover_decision,
            );
            Ok(executed)
        }
        BackendPlanIR::FdmMultilayer(multilayer) => {
            let dc_bias_current = match &problem.study {
                StudyIR::Hysteresis {
                    dc_bias_current, ..
                } => *dc_bias_current,
                _ => 0.0,
            };
            if dc_bias_current != 0.0
                && !options.disable_relaxation_for_heun_dynamics
                && relaxation_algorithm_is_direct_minimizer(control.algorithm)
            {
                return Err(RunError {
                    message: format!(
                        "{}: nonzero dc_bias_current={dc_bias_current:.3e} A forbids conservative direct minimizer '{}'",
                        fullmag_plan::mtj::ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS,
                        control.algorithm.as_str()
                    ),
                });
            }
            let mut mutated_ml = multilayer.clone();
            if !options.use_device_state {
                let mut offset = 0usize;
                for layer in &mut mutated_ml.layers {
                    let count = layer.initial_magnetization.len();
                    let end = offset.checked_add(count).ok_or_else(|| RunError {
                        message: "Multilayer hysteresis initial magnetization slice overflow"
                            .to_string(),
                    })?;
                    let slice = initial_magnetization.get(offset..end).ok_or_else(|| RunError {
                        message: format!(
                            "Multilayer hysteresis state length mismatch: expected at least {end} cells, got {}",
                            initial_magnetization.len()
                        ),
                    })?;
                    layer.initial_magnetization = slice.to_vec();
                    offset = end;
                }
                if offset != initial_magnetization.len() {
                    return Err(RunError {
                        message: format!(
                            "Multilayer hysteresis state length mismatch: expected {offset} cells, got {}",
                            initial_magnetization.len()
                        ),
                    });
                }
            }
            if let Some(alpha) = step_alpha_override.filter(|v| v.is_finite() && *v > 0.0) {
                for layer in &mut mutated_ml.layers {
                    layer.material.damping = alpha;
                    layer.material.alpha_field = None;
                }
            }
            if let Some(ref mut circ) = mutated_ml.mtj_circuit {
                circ.rf_enabled = false;
                circ.rf_power_dbm = None;
                circ.rf_v_th_peak_v = 0.0;
                circ.dc_envelope = None;
                circ.field_line_ext_current_a = None;
                circ.field_line_ext_envelope = None;
                if dc_bias_current != 0.0 {
                    circ.dc_source_kind = fullmag_ir::mtj::MtjDcSourceKindIR::Current;
                    circ.dc_bias_si = dc_bias_current;
                } else {
                    circ.dc_source_kind = fullmag_ir::mtj::MtjDcSourceKindIR::None;
                    circ.dc_bias_si = 0.0;
                }
            }
            mutated_ml.external_field = Some(H_ext);
            mutated_ml.relaxation = if options.disable_relaxation_for_heun_dynamics {
                None
            } else {
                Some(control)
            };
            if let Some(integrator) = options.integrator_override {
                mutated_ml.integrator = integrator;
            }
            if let Some((temp_k, seed)) = options.thermal_override {
                if temp_k > 0.0 {
                    mutated_ml.temperature = Some(temp_k);
                    mutated_ml.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                        runtime_stream: None,
                        policy: fullmag_ir::SeedPolicy::Fixed,
                        seed: Some(seed),
                    });
                } else {
                    mutated_ml.temperature = None;
                    mutated_ml.thermal_seed_config = None;
                }
            }
            ensure_fdm_multilayer_settle_timestep(&mut mutated_ml);
            if let Some(dt) = timestep_override {
                mutated_ml.fixed_timestep = Some(dt);
            }
            let resolution = dispatch::resolve_fdm_engine_with_trail(problem)?;
            #[cfg(feature = "cuda")]
            backend_session.fdm_cuda.clear();
            let mut live_on_step = |update: StepUpdate| {
                performance.observe_hysteresis_numeric(&update);
                let update = annotate_hysteresis_live_update(update, hysteresis_progress);
                (*on_step)(update)
            };
            let grid = [initial_magnetization.len() as u32, 1, 1];
            let multilayer_vortex_outputs: [fullmag_ir::OutputIR; 1];
            let multilayer_outputs: &[fullmag_ir::OutputIR] = if terminal_vortex.is_some() {
                multilayer_vortex_outputs = [fullmag_ir::OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: 1.0e30,
                }];
                &multilayer_vortex_outputs
            } else {
                &[]
            };
            let live_cadence = crate::LiveFieldCadence::new(
                field_every_n,
                backend_session.live_field_min_interval,
            )
            .without_full_catalog();
            let mut executed = match resolution.engine {
                #[cfg(feature = "cuda")]
                dispatch::FdmEngine::CudaFdm => {
                    if options.device_resident_no_download {
                        backend_session
                            .fdm_multilayer_cuda
                            .execute_cuda_fdm_multilayer_device_resident(
                                &mutated_ml,
                                until_seconds,
                                multilayer_outputs,
                                options.use_device_state,
                            )?
                    } else {
                        backend_session
                            .fdm_multilayer_cuda
                            .execute_cuda_fdm_multilayer(
                                &mutated_ml,
                                until_seconds,
                                multilayer_outputs,
                                Some((&grid, live_cadence, None, &mut live_on_step)),
                                None,
                            )?
                    }
                }
                engine => {
                    backend_session.clear_fdm();
                    if options.use_device_state {
                        let mut offset = 0usize;
                        for layer in &mut mutated_ml.layers {
                            let count = layer.initial_magnetization.len();
                            if let Some(slice) = initial_magnetization.get(offset..offset + count) {
                                layer.initial_magnetization = slice.to_vec();
                            }
                            offset += count;
                        }
                    }
                    dispatch::execute_fdm_multilayer(
                        engine,
                        &mutated_ml,
                        until_seconds,
                        multilayer_outputs,
                        Some((&grid, live_cadence, None, &mut live_on_step)),
                        None,
                    )?
                }
            };
            crate::attach_resolved_fallback_to_executed_run(&mut executed, resolution.fallback);
            Ok(executed)
        }
        _ => Err(RunError {
            message: "Unsupported backend plan in settle step".to_string(),
        }),
    }
}

fn resolved_settle_timestep(
    backend_plan: &BackendPlanIR,
    step: &SettleStepIR,
    timestep_override: Option<f64>,
) -> f64 {
    if let Some(dt) = timestep_override {
        return dt;
    }
    if let Some(dt) = settle_step_timestep_s(step) {
        return dt;
    }
    match backend_plan {
        BackendPlanIR::Fdm(fdm) => fdm
            .fixed_timestep
            .or_else(|| {
                fdm.adaptive_timestep
                    .as_ref()
                    .and_then(|adaptive| adaptive.dt_initial)
            })
            .unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
        BackendPlanIR::FdmMultilayer(ml) => ml
            .fixed_timestep
            .unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
        BackendPlanIR::Fem(fem) => fem
            .fixed_timestep
            .or_else(|| {
                fem.adaptive_timestep
                    .as_ref()
                    .and_then(|adaptive| adaptive.dt_initial)
            })
            .unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
        _ => HYSTERESIS_SETTLE_STEP_DT_SECONDS,
    }
}

fn annotate_hysteresis_live_update(
    mut update: StepUpdate,
    hysteresis_progress: Option<(Option<usize>, f64, usize, &SettleStepIR)>,
) -> StepUpdate {
    let Some((point_idx, H_mT, settle_idx, step)) = hysteresis_progress else {
        return update;
    };
    // Inner settle solvers emit their own local terminal flags and local-step
    // derived field catalogs (`eden_total`, `H_demag`, etc.). Those belong to
    // the sub-solve, not the outer hysteresis stage timeline: forwarding them
    // prematurely marks the stage finished and leaves orphaned derived fields
    // whose local `source_step` does not match the outer stage scalar timeline.
    update.finished = false;
    update.terminal_field_snapshot = false;
    update.preview_field = None;
    update.cached_preview_fields = None;
    update.hysteresis_field_m_t.get_or_insert(H_mT);
    if let Some(point_idx) = point_idx {
        update
            .hysteresis_point_index
            .get_or_insert(point_idx as u32);
    }
    update
        .hysteresis_settle_step_index
        .get_or_insert(settle_idx as u32);
    update
        .hysteresis_settle_step_kind
        .get_or_insert_with(|| hysteresis_settle_step_kind(step).to_string());
    update
        .hysteresis_settle_step_method
        .get_or_insert_with(|| hysteresis_settle_step_method(step).to_string());
    update
}

fn settle_step_until_seconds(
    step: &SettleStepIR,
    requested_until_seconds: f64,
    timestep_override: Option<f64>,
) -> f64 {
    let step_limit = if let Some(max_physical_time_s) = settle_step_max_physical_time_s(step) {
        max_physical_time_s
    } else if let Some(max_pseudotime_s) = settle_step_max_pseudotime_s(step) {
        max_pseudotime_s
    } else {
        f64::from(settle_step_max_steps(step).max(1))
            * timestep_override
                .or_else(|| settle_step_timestep_s(step))
                .unwrap_or(HYSTERESIS_SETTLE_STEP_DT_SECONDS)
    };

    if requested_until_seconds > 0.0 {
        return requested_until_seconds.min(step_limit);
    }

    step_limit
}

fn settle_step_max_steps(step: &SettleStepIR) -> u32 {
    match step {
        SettleStepIR::Relax { max_steps, .. }
        | SettleStepIR::Minimize { max_steps, .. }
        | SettleStepIR::DynamicsSettle { max_steps, .. } => *max_steps,
    }
}

fn settle_step_timestep_s(step: &SettleStepIR) -> Option<f64> {
    match step {
        SettleStepIR::Relax { timestep_s, .. }
        | SettleStepIR::Minimize { timestep_s, .. }
        | SettleStepIR::DynamicsSettle { timestep_s, .. } => *timestep_s,
    }
}

fn settle_step_max_pseudotime_s(step: &SettleStepIR) -> Option<f64> {
    match step {
        SettleStepIR::Relax {
            max_pseudotime_s, ..
        }
        | SettleStepIR::Minimize {
            max_pseudotime_s, ..
        }
        | SettleStepIR::DynamicsSettle {
            max_pseudotime_s, ..
        } => *max_pseudotime_s,
    }
}

fn settle_step_max_physical_time_s(step: &SettleStepIR) -> Option<f64> {
    match step {
        SettleStepIR::Relax {
            max_physical_time_s,
            ..
        }
        | SettleStepIR::Minimize {
            max_physical_time_s,
            ..
        }
        | SettleStepIR::DynamicsSettle {
            max_physical_time_s,
            ..
        } => *max_physical_time_s,
    }
}

fn settle_step_on_non_convergence(step: &SettleStepIR) -> &str {
    match step {
        SettleStepIR::Relax {
            on_non_convergence, ..
        }
        | SettleStepIR::Minimize {
            on_non_convergence, ..
        }
        | SettleStepIR::DynamicsSettle {
            on_non_convergence, ..
        } => on_non_convergence,
    }
}

fn settle_step_applies_to(step: &SettleStepIR) -> Option<&serde_json::Value> {
    match step {
        SettleStepIR::Relax { applies_to, .. }
        | SettleStepIR::Minimize { applies_to, .. }
        | SettleStepIR::DynamicsSettle { applies_to, .. } => applies_to.as_ref(),
    }
}

#[cfg(test)]
fn settle_step_applies_to_point_role(step: &SettleStepIR, point_role: &'static str) -> bool {
    settle_applies_to_matches_context(
        settle_step_applies_to(step),
        &HysteresisProgressContext {
            point_idx: None,
            field_m_t: 0.0,
            point_role,
            branch_id: None,
        },
    )
}

fn settle_step_applies_to_context(
    step: &SettleStepIR,
    context: &HysteresisProgressContext,
) -> bool {
    settle_applies_to_matches_context(settle_step_applies_to(step), context)
}

fn settle_applies_to_matches_context(
    applies_to: Option<&serde_json::Value>,
    context: &HysteresisProgressContext,
) -> bool {
    let Some(applies_to) = applies_to else {
        return true;
    };
    match applies_to {
        serde_json::Value::String(selector) => {
            settle_selector_matches_point_role(selector, context.point_role)
        }
        serde_json::Value::Array(selectors) => selectors
            .iter()
            .any(|selector| settle_applies_to_matches_context(Some(selector), context)),
        serde_json::Value::Object(object) => {
            settle_applies_to_object_matches_context(object, context)
        }
        _ => false,
    }
}

fn settle_applies_to_object_matches_context(
    object: &serde_json::Map<String, serde_json::Value>,
    context: &HysteresisProgressContext,
) -> bool {
    let Some(kind) = object.get("kind").and_then(|value| value.as_str()) else {
        return false;
    };
    match kind {
        "branch_id" => object
            .get("branch_id")
            .and_then(|value| value.as_str())
            .is_some_and(|branch_id| context.branch_id.as_deref() == Some(branch_id)),
        "point_selector" => object
            .get("point_ids")
            .and_then(|value| value.as_array())
            .is_some_and(|point_ids| {
                let Some(point_idx) = context.point_idx else {
                    return false;
                };
                point_ids
                    .iter()
                    .filter_map(|value| value.as_u64())
                    .any(|selected| selected == point_idx as u64)
            }),
        _ => settle_selector_matches_point_role(kind, context.point_role),
    }
}

fn settle_selector_matches_point_role(selector: &str, point_role: &str) -> bool {
    match selector {
        "all_points" => true,
        "major" => matches!(point_role, "major" | "major_descending" | "major_ascending"),
        "major_descending" => point_role == "major_descending",
        "major_ascending" => point_role == "major_ascending",
        "minor" => point_role == "minor",
        "recoil" => point_role == "recoil",
        "key_events" => point_role == "key_event",
        "preparation" => point_role == "preparation",
        "saturation_probe" => point_role == "saturation_probe",
        _ => false,
    }
}

fn settle_step_retry_timestep_scale(step: &SettleStepIR) -> Result<f64, RunError> {
    let scale = match step {
        SettleStepIR::Relax {
            retry_timestep_scale,
            ..
        }
        | SettleStepIR::Minimize {
            retry_timestep_scale,
            ..
        }
        | SettleStepIR::DynamicsSettle {
            retry_timestep_scale,
            ..
        } => *retry_timestep_scale,
    };
    scale.ok_or_else(|| RunError {
        message: "retry_with_smaller_dt requires retry_timestep_scale".to_string(),
    })
}

fn settle_step_retry_max_attempts(step: &SettleStepIR) -> u32 {
    match step {
        SettleStepIR::Relax {
            retry_max_attempts, ..
        }
        | SettleStepIR::Minimize {
            retry_max_attempts, ..
        }
        | SettleStepIR::DynamicsSettle {
            retry_max_attempts, ..
        } => retry_max_attempts.unwrap_or(1),
    }
}

fn settle_status(result: &RunResult) -> &'static str {
    match result.status {
        RunStatus::Failed => return "failed",
        RunStatus::Cancelled => return "cancelled",
        RunStatus::Paused => return "paused",
        RunStatus::Completed => {}
    }

    match result
        .completion
        .as_ref()
        .and_then(|completion| completion.reason)
    {
        Some(StageStopReason::Torque | StageStopReason::Energy | StageStopReason::Gradient) => {
            "converged"
        }
        Some(
            StageStopReason::MaxSteps
            | StageStopReason::MaxPseudotime
            | StageStopReason::MaxPhysicalTime
            | StageStopReason::UserCancelled
            | StageStopReason::BackendError,
        ) => "non_converged",
        None => "completed",
    }
}

fn settle_status_for_step(step: &SettleStepIR, result: &RunResult) -> &'static str {
    let status = settle_status(result);
    if matches!(step, SettleStepIR::DynamicsSettle { .. })
        && status == "non_converged"
        && dynamics_settle_completed_duration(result)
    {
        return "completed_duration";
    }
    status
}

fn dynamics_settle_completed_duration(result: &RunResult) -> bool {
    if result.status != RunStatus::Completed {
        return false;
    }
    matches!(
        result
            .completion
            .as_ref()
            .and_then(|completion| completion.reason),
        Some(
            StageStopReason::MaxSteps
                | StageStopReason::MaxPseudotime
                | StageStopReason::MaxPhysicalTime
        )
    )
}

fn hysteresis_point_quality(
    run_status: RunStatus,
    trace: &[HysteresisSettleTraceEntry],
) -> HysteresisPointQuality {
    let warning_count = trace
        .iter()
        .filter(|entry| entry.status == "non_converged")
        .count() as u32;
    let terminal_settle_reason = trace.last().map(|entry| {
        entry
            .stop_reason
            .clone()
            .unwrap_or_else(|| entry.status.clone())
    });
    let terminal_settle_status = trace.last().map(|entry| entry.status.as_str());
    let settle_status = if warning_count > 0 {
        "non_converged".to_string()
    } else if terminal_settle_status == Some("completed_duration") {
        "completed_duration".to_string()
    } else {
        terminal_settle_reason
            .clone()
            .unwrap_or_else(|| run_status_debug(run_status))
    };

    HysteresisPointQuality {
        run_status: run_status_debug(run_status),
        settle_status,
        has_non_converged_steps: warning_count > 0,
        terminal_settle_reason,
        warning_count,
    }
}

fn run_status_debug(status: RunStatus) -> String {
    format!("{:?}", status)
}

fn settle_trace_entry(
    point_id: Option<usize>,
    protocol_role: Option<&str>,
    field_value_mT: f64,
    step_index: usize,
    step: &SettleStepIR,
    status: String,
    fallback_reason: Option<String>,
    retry_attempt: u32,
    resolved_timestep_s: Option<f64>,
    completion: Option<&StageCompletionIR>,
    stats: Option<&StepStats>,
) -> HysteresisSettleTraceEntry {
    let stop_reason = completion
        .and_then(|completion| completion.reason)
        .map(stage_stop_reason_label)
        .or_else(|| Some(status.clone()));
    let resolved_parameters = Some(settle_trace_resolved_parameters(step, resolved_timestep_s));
    HysteresisSettleTraceEntry {
        point_id,
        protocol_role: protocol_role.map(str::to_string),
        field_value_mT,
        step_index,
        solver_steps: stats.map(|stats| stats.step),
        solve_wall_time_ns: None,
        algorithm_id: format!(
            "settle_step_{:03}_{}",
            step_index,
            hysteresis_settle_step_kind(step)
        ),
        method: hysteresis_settle_step_method(step).to_string(),
        status,
        stop_reason,
        metric_name: completion.and_then(|completion| completion.metric_name.clone()),
        metric_value: completion.and_then(|completion| completion.metric_value),
        threshold: completion.and_then(|completion| completion.threshold),
        fallback_reason,
        retry_attempt,
        resolved_timestep_s,
        resolved_parameters,
        torque: stats.map(|stats| stats.max_torque_Apm),
        energy: stats.map(|stats| stats.e_total),
    }
}

fn stage_stop_reason_label(reason: StageStopReason) -> String {
    match reason {
        StageStopReason::Torque => "Torque",
        StageStopReason::Energy => "Energy",
        StageStopReason::MaxSteps => "MaxSteps",
        StageStopReason::MaxPseudotime => "MaxPseudotime",
        StageStopReason::MaxPhysicalTime => "MaxPhysicalTime",
        StageStopReason::UserCancelled => "UserCancelled",
        StageStopReason::BackendError => "BackendError",
        StageStopReason::Gradient => "Gradient",
    }
    .to_string()
}

fn settle_trace_resolved_parameters(
    step: &SettleStepIR,
    resolved_timestep_s: Option<f64>,
) -> serde_json::Value {
    match step {
        SettleStepIR::Relax {
            method,
            alpha,
            torque_tolerance,
            max_steps,
            applies_to,
            stop_criteria,
            timestep_s,
            max_pseudotime_s,
            max_physical_time_s,
            on_non_convergence,
            retry_timestep_scale,
            retry_max_attempts,
        } => serde_json::json!({
            "kind": "relax",
            "method": method,
            "alpha": alpha,
            "torque_tolerance": torque_tolerance,
            "max_steps": max_steps,
            "applies_to": applies_to.as_ref().cloned().unwrap_or(serde_json::Value::Null),
            "stop_criteria": stop_criteria.as_ref().cloned().unwrap_or(serde_json::Value::Null),
            "timestep_s": timestep_s,
            "resolved_timestep_s": resolved_timestep_s,
            "max_pseudotime_s": max_pseudotime_s,
            "max_physical_time_s": max_physical_time_s,
            "on_non_convergence": on_non_convergence,
            "retry_timestep_scale": retry_timestep_scale,
            "retry_max_attempts": retry_max_attempts,
        }),
        SettleStepIR::Minimize {
            method,
            torque_tolerance,
            energy_tolerance,
            max_steps,
            applies_to,
            stop_criteria,
            timestep_s,
            max_pseudotime_s,
            max_physical_time_s,
            on_non_convergence,
            retry_timestep_scale,
            retry_max_attempts,
        } => serde_json::json!({
            "kind": "minimize",
            "method": method,
            "torque_tolerance": torque_tolerance,
            "energy_tolerance": energy_tolerance,
            "max_steps": max_steps,
            "applies_to": applies_to.as_ref().cloned().unwrap_or(serde_json::Value::Null),
            "stop_criteria": stop_criteria.as_ref().cloned().unwrap_or(serde_json::Value::Null),
            "timestep_s": timestep_s,
            "resolved_timestep_s": resolved_timestep_s,
            "max_pseudotime_s": max_pseudotime_s,
            "max_physical_time_s": max_physical_time_s,
            "on_non_convergence": on_non_convergence,
            "retry_timestep_scale": retry_timestep_scale,
            "retry_max_attempts": retry_max_attempts,
        }),
        SettleStepIR::DynamicsSettle {
            method,
            damping,
            max_steps,
            applies_to,
            stop_criteria,
            timestep_s,
            max_pseudotime_s,
            max_physical_time_s,
            on_non_convergence,
            retry_timestep_scale,
            retry_max_attempts,
        } => serde_json::json!({
            "kind": "dynamics_settle",
            "method": method,
            "damping": damping,
            "max_steps": max_steps,
            "applies_to": applies_to.as_ref().cloned().unwrap_or(serde_json::Value::Null),
            "stop_criteria": stop_criteria.as_ref().cloned().unwrap_or(serde_json::Value::Null),
            "timestep_s": timestep_s,
            "resolved_timestep_s": resolved_timestep_s,
            "max_pseudotime_s": max_pseudotime_s,
            "max_physical_time_s": max_physical_time_s,
            "on_non_convergence": on_non_convergence,
            "retry_timestep_scale": retry_timestep_scale,
            "retry_max_attempts": retry_max_attempts,
        }),
    }
}

fn hysteresis_progress_update(
    backend_plan: &BackendPlanIR,
    fem_mesh_generation_id: &Option<String>,
    point_idx: Option<usize>,
    H_mT: f64,
    settle_idx: usize,
    step: &SettleStepIR,
    magnetization: Option<&[[f64; 3]]>,
    stats: Option<&StepStats>,
) -> StepUpdate {
    let mut stats = stats.cloned().unwrap_or_default();
    if stats.magnetization_source_step.is_some() {
        stats.magnetization_source_step = Some(stats.step);
    }
    if stats.magnetization_source_revision.is_some() {
        stats.magnetization_source_revision = Some(stats.step);
    }
    StepUpdate {
        coupled_checkpoint: None,
        stats,
        grid: hysteresis_progress_grid(backend_plan, magnetization),
        fem_mesh_generation_id: fem_mesh_generation_id.clone(),
        magnetization: magnetization
            .map(|values| values.iter().flat_map(|v| v.iter().copied()).collect()),
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: Some(H_mT),
        hysteresis_point_index: point_idx.map(|idx| idx as u32),
        hysteresis_settle_step_index: Some(settle_idx as u32),
        hysteresis_settle_step_kind: Some(hysteresis_settle_step_kind(step).to_string()),
        hysteresis_settle_step_method: Some(hysteresis_settle_step_method(step).to_string()),
        scalar_row_due: false,
        terminal_field_snapshot: false,
        finished: false,
        magnetization_carrier: None,
    }
}

fn hysteresis_progress_grid(
    backend_plan: &BackendPlanIR,
    magnetization: Option<&[[f64; 3]]>,
) -> [u32; 3] {
    if let Some(magnetization) = magnetization {
        return match backend_plan {
            BackendPlanIR::Fdm(fdm) => [fdm.grid.cells[0], fdm.grid.cells[1], fdm.grid.cells[2]],
            BackendPlanIR::FdmMultilayer(_) => [magnetization.len() as u32, 1, 1],
            _ => [magnetization.len() as u32, 1, 1],
        };
    }
    hysteresis_backend_grid(backend_plan)
}

fn hysteresis_backend_grid(backend_plan: &BackendPlanIR) -> [u32; 3] {
    match backend_plan {
        BackendPlanIR::Fdm(fdm) => [fdm.grid.cells[0], fdm.grid.cells[1], fdm.grid.cells[2]],
        BackendPlanIR::FdmMultilayer(ml) => [
            ml.layers
                .iter()
                .map(|layer| layer.initial_magnetization.len() as u32)
                .sum(),
            1,
            1,
        ],
        BackendPlanIR::Fem(_) => [0, 0, 0],
        _ => [0, 0, 0],
    }
}

fn hysteresis_averaging_context(backend_plan: &BackendPlanIR) -> HysteresisAveragingContext {
    match backend_plan {
        BackendPlanIR::Fdm(fdm) => fdm_hysteresis_averaging_context(fdm),
        BackendPlanIR::FdmMultilayer(ml) => fdm_multilayer_hysteresis_averaging_context(ml),
        BackendPlanIR::Fem(fem) => fem_hysteresis_averaging_context(fem),
        _ => HysteresisAveragingContext {
            weights: None,
            weighting: "uniform_sample_average".to_string(),
        },
    }
}

fn fdm_multilayer_hysteresis_averaging_context(
    multilayer: &fullmag_ir::FdmMultilayerPlanIR,
) -> HysteresisAveragingContext {
    let total_cells = multilayer
        .layers
        .iter()
        .map(|layer| layer.initial_magnetization.len())
        .sum::<usize>();
    if total_cells == 0 {
        return uniform_hysteresis_averaging_context();
    }
    let mut weights = Vec::with_capacity(total_cells);
    for layer in &multilayer.layers {
        let cell_count = layer.initial_magnetization.len();
        let base_ms = layer.material.saturation_magnetisation;
        let cell_volume =
            layer.native_cell_size[0] * layer.native_cell_size[1] * layer.native_cell_size[2];
        if !base_ms.is_finite()
            || base_ms <= 0.0
            || !cell_volume.is_finite()
            || cell_volume <= 0.0
            || layer
                .native_active_mask
                .as_ref()
                .is_some_and(|mask| mask.len() != cell_count)
            || layer
                .material
                .ms_field
                .as_ref()
                .is_some_and(|field| field.len() != cell_count)
        {
            return uniform_hysteresis_averaging_context();
        }
        for idx in 0..cell_count {
            if layer
                .native_active_mask
                .as_ref()
                .is_some_and(|mask| !mask[idx])
            {
                weights.push(0.0);
                continue;
            }
            let ms = layer
                .material
                .ms_field
                .as_ref()
                .map(|field| field[idx])
                .unwrap_or(base_ms);
            if !ms.is_finite() || ms <= 0.0 {
                weights.push(0.0);
            } else {
                weights.push(ms * cell_volume);
            }
        }
    }
    if weights.iter().any(|w| *w > 0.0) {
        HysteresisAveragingContext {
            weights: Some(weights),
            weighting: "volume_ms_weighted_multilayer".to_string(),
        }
    } else {
        uniform_hysteresis_averaging_context()
    }
}

fn compute_per_layer_m_avg(
    backend_plan: &BackendPlanIR,
    magnetization: &[[f64; 3]],
    weights: Option<&[f64]>,
) -> Option<BTreeMap<String, [f64; 3]>> {
    match backend_plan {
        BackendPlanIR::FdmMultilayer(multilayer) => {
            let mut per_layer = BTreeMap::new();
            let mut offset = 0usize;
            for layer in &multilayer.layers {
                let count = layer.initial_magnetization.len();
                let end = offset.checked_add(count)?;
                let slice = magnetization.get(offset..end)?;
                let avg = if let Some(lw) = weights.and_then(|w| w.get(offset..end)) {
                    let mut total = [0.0; 3];
                    let mut weight_sum = 0.0;
                    for (m, weight) in slice.iter().zip(lw.iter()) {
                        if !weight.is_finite()
                            || *weight <= 0.0
                            || !m[0].is_finite()
                            || !m[1].is_finite()
                            || !m[2].is_finite()
                        {
                            continue;
                        }
                        total[0] += m[0] * weight;
                        total[1] += m[1] * weight;
                        total[2] += m[2] * weight;
                        weight_sum += weight;
                    }
                    if weight_sum > 0.0 {
                        [
                            total[0] / weight_sum,
                            total[1] / weight_sum,
                            total[2] / weight_sum,
                        ]
                    } else {
                        crate::scalar_metrics::average_magnetization_components_with_active_mask(
                            slice,
                            layer.native_active_mask.as_deref(),
                        )
                    }
                } else {
                    crate::scalar_metrics::average_magnetization_components_with_active_mask(
                        slice,
                        layer.native_active_mask.as_deref(),
                    )
                };
                let key = if layer.magnet_name.is_empty() {
                    layer.object_id.clone()
                } else {
                    layer.magnet_name.clone()
                };
                per_layer.insert(key, avg);
                offset = end;
            }
            Some(per_layer)
        }
        BackendPlanIR::Fem(fem) => compute_fem_v3_per_layer_m_avg(fem, magnetization),
        _ => None,
    }
}

fn fem_accumulate_moment_weights(
    fem: &fullmag_ir::FemPlanIR,
    marker_filter: Option<u32>,
    weights: &mut [f64],
    mut region_nodes: Option<&mut [bool]>,
) -> Option<()> {
    let node_count = weights.len();
    let element_count = fem.mesh.cell_count();
    let base_ms = fem.material.saturation_magnetisation;
    if !base_ms.is_finite() || base_ms <= 0.0 {
        return None;
    }
    if marker_filter.is_some() && fem.mesh.element_markers.len() != element_count {
        return None;
    }
    let elem_ms_field = fem.ms_element_field.as_deref();
    let nodal_ms_field = if elem_ms_field.is_none() {
        fem.material.ms_field.as_deref()
    } else {
        None
    };
    let effective_elem_ms = elem_ms_field.or_else(|| {
        if nodal_ms_field.is_some() {
            None
        } else {
            fem.mtj_interfaces
                .as_ref()
                .and_then(|m| m.ms_element_field.as_deref())
        }
    });
    if let Some(nodal_ms) = nodal_ms_field {
        if nodal_ms.len() != node_count {
            return None;
        }
    }
    if let Some(elem_ms) = effective_elem_ms {
        if elem_ms.len() != element_count {
            return None;
        }
    }

    for element_idx in 0..element_count {
        match marker_filter {
            Some(target_marker) => {
                if fem.mesh.element_markers[element_idx] != target_marker {
                    continue;
                }
            }
            None => {
                if fem
                    .mesh
                    .element_markers
                    .get(element_idx)
                    .is_some_and(|marker| *marker == 0)
                {
                    continue;
                }
            }
        }
        let cell_type = fem.mesh.cells.types.get(element_idx).copied()?;
        let elem_nodes = fem.mesh.cells.item_nodes(element_idx)?;
        if let Some(flags) = region_nodes.as_deref_mut() {
            for &nid in elem_nodes {
                if let Some(flag) = flags.get_mut(nid as usize) {
                    *flag = true;
                }
            }
        }
        let ms = if nodal_ms_field.is_some() {
            1.0
        } else {
            effective_elem_ms
                .map(|values| values[element_idx])
                .unwrap_or(base_ms)
        };
        if !ms.is_finite() || ms <= 0.0 {
            continue;
        }
        fem_accumulate_cell_nodal_moment_weights(
            &fem.mesh.nodes,
            cell_type,
            elem_nodes,
            ms,
            weights,
        )?;
    }

    if let Some(nodal_ms) = nodal_ms_field {
        for (weight, &ms) in weights.iter_mut().zip(nodal_ms.iter()) {
            *weight = if ms.is_finite() && ms > 0.0 {
                *weight * ms
            } else {
                0.0
            };
        }
    }
    Some(())
}

fn compute_fem_v3_per_layer_m_avg(
    fem: &fullmag_ir::FemPlanIR,
    magnetization: &[[f64; 3]],
) -> Option<BTreeMap<String, [f64; 3]>> {
    let cert = fem
        .mesh_build_report
        .as_ref()
        .and_then(|r| r.mixed_layer_topology_certificate_v3.as_ref())?;
    let node_count = fem.mesh.nodes.len();
    if magnetization.len() != node_count
        || fem.mesh.element_markers.len() != fem.mesh.cell_count()
        || cert.magnetic_regions.is_empty()
    {
        return None;
    }
    let mut per_layer = BTreeMap::new();
    for region in &cert.magnetic_regions {
        let mut region_weights = vec![0.0_f64; node_count];
        let mut region_nodes = vec![false; node_count];
        fem_accumulate_moment_weights(
            fem,
            Some(region.body_marker),
            &mut region_weights,
            Some(&mut region_nodes),
        )?;
        let mut total = [0.0_f64; 3];
        let mut weight_sum = 0.0_f64;
        for (m, &w) in magnetization.iter().zip(region_weights.iter()) {
            if w > 0.0 && w.is_finite() && m[0].is_finite() && m[1].is_finite() && m[2].is_finite()
            {
                total[0] += m[0] * w;
                total[1] += m[1] * w;
                total[2] += m[2] * w;
                weight_sum += w;
            }
        }
        let avg = if weight_sum > 0.0 {
            [
                total[0] / weight_sum,
                total[1] / weight_sum,
                total[2] / weight_sum,
            ]
        } else {
            let mut sum = [0.0_f64; 3];
            let mut count = 0usize;
            for (m, &active) in magnetization.iter().zip(region_nodes.iter()) {
                if active && m[0].is_finite() && m[1].is_finite() && m[2].is_finite() {
                    sum[0] += m[0];
                    sum[1] += m[1];
                    sum[2] += m[2];
                    count += 1;
                }
            }
            if count > 0 {
                let inv = 1.0 / count as f64;
                [sum[0] * inv, sum[1] * inv, sum[2] * inv]
            } else {
                [0.0, 0.0, 0.0]
            }
        };
        per_layer.insert(region.object_id.clone(), avg);
    }
    Some(per_layer)
}

fn fdm_hysteresis_averaging_context(fdm: &fullmag_ir::FdmPlanIR) -> HysteresisAveragingContext {
    let cell_count = fdm.initial_magnetization.len();
    let base_ms = fdm.material.saturation_magnetisation;
    if cell_count == 0 || !base_ms.is_finite() || base_ms <= 0.0 {
        return uniform_hysteresis_averaging_context();
    }

    let volume_fraction = fdm
        .boundary_geometry
        .as_ref()
        .map(|geometry| geometry.volume_fraction.as_slice());
    if volume_fraction.is_some_and(|values| values.len() != cell_count) {
        return uniform_hysteresis_averaging_context();
    }
    if fdm
        .active_mask
        .as_ref()
        .is_some_and(|values| values.len() != cell_count)
    {
        return uniform_hysteresis_averaging_context();
    }
    if fdm
        .material
        .ms_field
        .as_ref()
        .is_some_and(|values| values.len() != cell_count)
    {
        return uniform_hysteresis_averaging_context();
    }

    let mut weights = Vec::with_capacity(cell_count);
    for idx in 0..cell_count {
        if fdm.active_mask.as_ref().is_some_and(|mask| !mask[idx]) {
            weights.push(0.0);
            continue;
        }
        let ms = fdm
            .material
            .ms_field
            .as_ref()
            .map(|values| values[idx])
            .unwrap_or(base_ms);
        let phi = volume_fraction.map(|values| values[idx]).unwrap_or(1.0);
        if !ms.is_finite() || ms <= 0.0 || !phi.is_finite() || phi <= 0.0 {
            weights.push(0.0);
        } else {
            weights.push(ms * phi);
        }
    }

    if weights.iter().any(|weight| *weight > 0.0) {
        HysteresisAveragingContext {
            weights: Some(weights),
            weighting: "moment_weighted_fdm_ms_volume".to_string(),
        }
    } else {
        uniform_hysteresis_averaging_context()
    }
}

fn fem_prism6_nodal_volumes(nodes: &[[f64; 3]], elem_nodes: &[u32]) -> Option<[f64; 6]> {
    if elem_nodes.len() != 6 {
        return None;
    }
    let mut coords = [[0.0_f64; 3]; 6];
    for i in 0..6 {
        coords[i] = *nodes.get(elem_nodes[i] as usize)?;
    }
    // Exact 6-pt degree-4 triangle rule x 3-pt Gauss-Legendre rule on Prism6.
    const A1: f64 = 0.816_847_572_980_459;
    const B1: f64 = 0.091_576_213_509_771;
    const W1: f64 = 0.109_951_743_655_322;
    const A2: f64 = 0.108_103_018_168_070;
    const B2: f64 = 0.445_948_490_915_965;
    const W2: f64 = 0.223_381_589_678_011;
    const TRI_BARY: [[f64; 3]; 6] = [
        [A1, B1, B1],
        [B1, A1, B1],
        [B1, B1, A1],
        [A2, B2, B2],
        [B2, A2, B2],
        [B2, B2, A2],
    ];
    const TRI_W: [f64; 6] = [W1, W1, W1, W2, W2, W2];
    const Z_SQRT35: f64 = 0.774_596_669_241_483_4;
    const ZETA_PTS: [f64; 3] = [-Z_SQRT35, 0.0, Z_SQRT35];
    const ZETA_W: [f64; 3] = [5.0 / 9.0, 8.0 / 9.0, 5.0 / 9.0];

    let mut lumped = [0.0_f64; 6];
    for (ti, &[l0, l1, l2]) in TRI_BARY.iter().enumerate() {
        for (zi, &zeta) in ZETA_PTS.iter().enumerate() {
            let zm = 0.5 * (1.0 - zeta);
            let zp = 0.5 * (1.0 + zeta);
            let phi = [l0 * zm, l1 * zm, l2 * zm, l0 * zp, l1 * zp, l2 * zp];
            let dphi = [
                [-zm, -zm, -0.5 * l0],
                [zm, 0.0, -0.5 * l1],
                [0.0, zm, -0.5 * l2],
                [-zp, -zp, 0.5 * l0],
                [zp, 0.0, 0.5 * l1],
                [0.0, zp, 0.5 * l2],
            ];
            let mut jac = [[0.0_f64; 3]; 3];
            for k in 0..6 {
                for row in 0..3 {
                    for col in 0..3 {
                        jac[row][col] += coords[k][row] * dphi[k][col];
                    }
                }
            }
            let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
                - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
                + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
            let dvol = det.abs() * (0.5 * TRI_W[ti] * ZETA_W[zi]);
            for k in 0..6 {
                lumped[k] += dvol * phi[k];
            }
        }
    }
    Some(lumped)
}

fn fem_hex8_nodal_volumes(nodes: &[[f64; 3]], elem_nodes: &[u32]) -> Option<[f64; 8]> {
    if elem_nodes.len() != 8 {
        return None;
    }
    let mut coords = [[0.0_f64; 3]; 8];
    for i in 0..8 {
        coords[i] = *nodes.get(elem_nodes[i] as usize)?;
    }
    // 2x2x2 Gauss-Legendre rule on [-1, 1]^3 with canonical Hex8 vertex ordering:
    // 0:(-,-,-), 1:(+,-,-), 2:(+,+,-), 3:(-,+,-),
    // 4:(-,-,+), 5:(+,-,+), 6:(+,+,+), 7:(-,+,+).
    const G: f64 = 0.577_350_269_189_625_7; // 1 / sqrt(3)
    const GP: [f64; 2] = [-G, G];
    const SIGNS: [[f64; 3]; 8] = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];

    let mut lumped = [0.0_f64; 8];
    for &xi in &GP {
        for &eta in &GP {
            for &zeta in &GP {
                let mut phi = [0.0_f64; 8];
                let mut jac = [[0.0_f64; 3]; 3];
                for k in 0..8 {
                    let [sx, sy, sz] = SIGNS[k];
                    let fx = 1.0 + sx * xi;
                    let fy = 1.0 + sy * eta;
                    let fz = 1.0 + sz * zeta;
                    phi[k] = 0.125 * fx * fy * fz;
                    let dphi = [
                        0.125 * sx * fy * fz,
                        0.125 * fx * sy * fz,
                        0.125 * fx * fy * sz,
                    ];
                    for row in 0..3 {
                        for col in 0..3 {
                            jac[row][col] += coords[k][row] * dphi[col];
                        }
                    }
                }
                let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
                    - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
                    + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
                let dvol = det.abs();
                for k in 0..8 {
                    lumped[k] += dvol * phi[k];
                }
            }
        }
    }
    Some(lumped)
}

fn fem_accumulate_cell_nodal_moment_weights(
    nodes: &[[f64; 3]],
    cell_type: fullmag_ir::FemCellTypeIR,
    elem_nodes: &[u32],
    ms: f64,
    weights: &mut [f64],
) -> Option<()> {
    match cell_type {
        fullmag_ir::FemCellTypeIR::Tet4 => {
            if elem_nodes.len() != 4 {
                return None;
            }
            let vol = tetra_volume(
                nodes,
                [elem_nodes[0], elem_nodes[1], elem_nodes[2], elem_nodes[3]],
            )?;
            if vol > 0.0 && vol.is_finite() {
                let contribution = ms * vol / 4.0;
                for &nid in elem_nodes {
                    *weights.get_mut(nid as usize)? += contribution;
                }
            }
            Some(())
        }
        fullmag_ir::FemCellTypeIR::Prism6 => {
            let lumped = fem_prism6_nodal_volumes(nodes, elem_nodes)?;
            for (&nid, &vol_i) in elem_nodes.iter().zip(lumped.iter()) {
                if vol_i > 0.0 && vol_i.is_finite() {
                    *weights.get_mut(nid as usize)? += ms * vol_i;
                }
            }
            Some(())
        }
        fullmag_ir::FemCellTypeIR::Pyramid5 => {
            if elem_nodes.len() != 5 {
                return None;
            }
            let t0 = tetra_volume(
                nodes,
                [elem_nodes[0], elem_nodes[1], elem_nodes[2], elem_nodes[4]],
            )?;
            let t1 = tetra_volume(
                nodes,
                [elem_nodes[0], elem_nodes[2], elem_nodes[3], elem_nodes[4]],
            )?;
            let vol = t0 + t1;
            if vol > 0.0 && vol.is_finite() {
                let contribution = ms * vol / 5.0;
                for &nid in elem_nodes {
                    *weights.get_mut(nid as usize)? += contribution;
                }
            }
            Some(())
        }
        fullmag_ir::FemCellTypeIR::Hex8 => {
            let lumped = fem_hex8_nodal_volumes(nodes, elem_nodes)?;
            for (&nid, &vol_i) in elem_nodes.iter().zip(lumped.iter()) {
                if vol_i > 0.0 && vol_i.is_finite() {
                    *weights.get_mut(nid as usize)? += ms * vol_i;
                }
            }
            Some(())
        }
    }
}

fn fem_hysteresis_averaging_context(fem: &fullmag_ir::FemPlanIR) -> HysteresisAveragingContext {
    let node_count = fem.initial_magnetization.len();
    let base_ms = fem.material.saturation_magnetisation;
    if node_count == 0
        || fem.mesh.nodes.len() != node_count
        || !base_ms.is_finite()
        || base_ms <= 0.0
    {
        return uniform_hysteresis_averaging_context();
    }

    let mut weights = vec![0.0; node_count];
    if fem_accumulate_moment_weights(fem, None, &mut weights, None).is_none() {
        return uniform_hysteresis_averaging_context();
    }

    if weights.iter().any(|weight| *weight > 0.0) {
        HysteresisAveragingContext {
            weights: Some(weights),
            weighting: "moment_weighted_fem_p1_lumped_ms_volume".to_string(),
        }
    } else {
        uniform_hysteresis_averaging_context()
    }
}

fn tetra_volume(nodes: &[[f64; 3]], element: [u32; 4]) -> Option<f64> {
    let a = *nodes.get(element[0] as usize)?;
    let b = *nodes.get(element[1] as usize)?;
    let c = *nodes.get(element[2] as usize)?;
    let d = *nodes.get(element[3] as usize)?;
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cross_ac_ad = cross(ac, ad);
    let det = ab[0] * cross_ac_ad[0] + ab[1] * cross_ac_ad[1] + ab[2] * cross_ac_ad[2];
    Some(det.abs() / 6.0)
}

fn uniform_hysteresis_averaging_context() -> HysteresisAveragingContext {
    HysteresisAveragingContext {
        weights: None,
        weighting: "uniform_sample_average".to_string(),
    }
}

fn average_hysteresis_magnetization(
    magnetization: &[[f64; 3]],
    averaging: &HysteresisAveragingContext,
) -> [f64; 3] {
    let Some(weights) = averaging.weights.as_ref() else {
        return crate::scalar_metrics::average_magnetization_components(magnetization);
    };
    if weights.len() != magnetization.len() {
        return crate::scalar_metrics::average_magnetization_components(magnetization);
    }

    let mut total = [0.0; 3];
    let mut weight_sum = 0.0;
    for (m, weight) in magnetization.iter().zip(weights.iter()) {
        if !weight.is_finite()
            || *weight <= 0.0
            || !m[0].is_finite()
            || !m[1].is_finite()
            || !m[2].is_finite()
        {
            continue;
        }
        total[0] += m[0] * weight;
        total[1] += m[1] * weight;
        total[2] += m[2] * weight;
        weight_sum += weight;
    }
    if weight_sum <= 0.0 {
        return crate::scalar_metrics::average_magnetization_components(magnetization);
    }
    [
        total[0] / weight_sum,
        total[1] / weight_sum,
        total[2] / weight_sum,
    ]
}

fn pre_solver_hysteresis_stats(
    magnetization: &[[f64; 3]],
    H_ext: [f64; 3],
    averaging: &HysteresisAveragingContext,
) -> StepStats {
    let m_avg = average_hysteresis_magnetization(magnetization, averaging);
    let h_norm = vector_norm(H_ext);
    let torque = magnetization
        .iter()
        .map(|m| vector_norm(cross(*m, H_ext)))
        .fold(0.0, f64::max);

    StepStats {
        mx: m_avg[0],
        my: m_avg[1],
        mz: m_avg[2],
        max_h_eff: h_norm,
        max_torque_Apm: torque,
        max_torque_T: torque * crate::MU0,
        ..StepStats::default()
    }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn vector_norm(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn hysteresis_settle_step_kind(step: &SettleStepIR) -> &'static str {
    match step {
        SettleStepIR::Relax { .. } => "relax",
        SettleStepIR::Minimize { .. } => "minimize",
        SettleStepIR::DynamicsSettle { .. } => "dynamics_settle",
    }
}

fn hysteresis_settle_step_method(step: &SettleStepIR) -> &str {
    match step {
        SettleStepIR::Relax { method, .. }
        | SettleStepIR::Minimize { method, .. }
        | SettleStepIR::DynamicsSettle { method, .. } => method,
    }
}

fn hysteresis_measurement_axis(
    measurement_axis: &MeasurementAxisIR,
    field_axis: [f64; 3],
    plan: &ExecutionPlanIR,
) -> Result<[f64; 3], RunError> {
    match measurement_axis {
        MeasurementAxisIR::Named(axis) if axis == "field_axis" => Ok(field_axis),
        MeasurementAxisIR::Named(axis) if axis == "sample_normal" => Ok([0.0, 0.0, 1.0]),
        MeasurementAxisIR::Named(axis) if axis == "easy_axis" => Ok(hysteresis_easy_axis(plan)),
        MeasurementAxisIR::Custom { vector, .. } => Ok(normalize_axis(*vector, [0.0, 0.0, 1.0])),
        MeasurementAxisIR::Named(other) => Err(RunError {
            message: format!("unsupported hysteresis measurement_axis '{other}'"),
        }),
    }
}

fn hysteresis_easy_axis(plan: &ExecutionPlanIR) -> [f64; 3] {
    let default_axis = [0.0, 0.0, 1.0];
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => normalize_axis(
            fdm.material.anisotropy_axis.unwrap_or(default_axis),
            default_axis,
        ),
        BackendPlanIR::FdmMultilayer(ml) => normalize_axis(
            ml.layers
                .first()
                .and_then(|layer| layer.material.anisotropy_axis)
                .unwrap_or(default_axis),
            default_axis,
        ),
        BackendPlanIR::Fem(fem) => normalize_axis(
            fem.material.anisotropy_axis.unwrap_or(default_axis),
            default_axis,
        ),
        _ => default_axis,
    }
}

fn hysteresis_field_axis(
    orientation: Option<&FieldOrientationIR>,
    direction: Option<[f64; 3]>,
) -> [f64; 3] {
    let default_axis = [0.0, 0.0, 1.0];
    if let Some(orient) = orientation {
        return match orient {
            FieldOrientationIR::Preset { preset_name } => match preset_name.as_str() {
                "oop_positive" => [0.0, 0.0, 1.0],
                "oop_negative" => [0.0, 0.0, -1.0],
                "in_plane_x" => [1.0, 0.0, 0.0],
                "in_plane_y" => [0.0, 1.0, 0.0],
                _ => default_axis,
            },
            FieldOrientationIR::Sample { theta, phi } => {
                let theta_rad = theta * std::f64::consts::PI / 180.0;
                let phi_rad = phi * std::f64::consts::PI / 180.0;
                [
                    theta_rad.sin() * phi_rad.cos(),
                    theta_rad.sin() * phi_rad.sin(),
                    theta_rad.cos(),
                ]
            }
            FieldOrientationIR::Global { vector } => normalize_axis(*vector, default_axis),
        };
    }

    direction
        .map(|axis| normalize_axis(axis, default_axis))
        .unwrap_or(default_axis)
}

fn normalize_axis(axis: [f64; 3], default_axis: [f64; 3]) -> [f64; 3] {
    let norm = vector_norm(axis);
    if norm > 1e-15 {
        [axis[0] / norm, axis[1] / norm, axis[2] / norm]
    } else {
        default_axis
    }
}

fn hysteresis_project_m_parallel(m_avg: [f64; 3], measurement_axis: [f64; 3]) -> f64 {
    m_avg[0] * measurement_axis[0] + m_avg[1] * measurement_axis[1] + m_avg[2] * measurement_axis[2]
}

fn hysteresis_sample_normal() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}

fn hysteresis_oop_ip_components(m_avg: [f64; 3], sample_normal: [f64; 3]) -> (f64, f64) {
    let normal = normalize_axis(sample_normal, hysteresis_sample_normal());
    let m_oop = hysteresis_project_m_parallel(m_avg, normal);
    let transverse = [
        m_avg[0] - m_oop * normal[0],
        m_avg[1] - m_oop * normal[1],
        m_avg[2] - m_oop * normal[2],
    ];
    (m_oop, vector_norm(transverse))
}

fn hysteresis_point_field_orientation_value(
    orientation: Option<&FieldOrientationIR>,
    field_axis: [f64; 3],
) -> serde_json::Value {
    orientation
        .and_then(|value| serde_json::to_value(value).ok())
        .unwrap_or_else(|| {
            serde_json::json!({
                "kind": "global",
                "vector": field_axis,
                "source": "resolved_field_axis"
            })
        })
}

fn hysteresis_point_measurement_axis_value(
    measurement_axis: &MeasurementAxisIR,
) -> serde_json::Value {
    serde_json::to_value(measurement_axis).unwrap_or_else(|_| serde_json::Value::Null)
}

#[derive(Debug, Clone)]
struct PlannedHysteresisFieldPoint {
    field_value_mT: f64,
    protocol_role: &'static str,
    branch_id: &'static str,
    branch_ids: Option<Vec<String>>,
    branch_index: u32,
    segment_id: String,
    loop_id: String,
}

fn materialize_hysteresis_field_plan(
    field_min_mT: Option<f64>,
    field_max_mT: Option<f64>,
    field_step_mT: Option<f64>,
    field_values_mT: Option<&[f64]>,
    field_schedule: Option<&FieldScheduleIR>,
    schedule_refinements: Option<&[FieldWindowIR]>,
    branch_mode: &str,
) -> Vec<PlannedHysteresisFieldPoint> {
    let windows = schedule_refinements.unwrap_or(&[]);
    let refine_leg = |raw: Vec<f64>| {
        if field_values_mT.is_some() {
            raw
        } else {
            apply_dense_field_windows(raw, windows)
        }
    };

    let mut plan: Vec<PlannedHysteresisFieldPoint> = Vec::new();
    let push_leg = |plan: &mut Vec<PlannedHysteresisFieldPoint>,
                    values: Vec<f64>,
                    protocol_role: &'static str,
                    branch_id: &'static str,
                    branch_index: u32,
                    segment_id: &str,
                    loop_id: &str,
                    skip_duplicate_first: bool,
                    promote_shared_vertex: bool| {
        for (idx, field_value_mT) in values.into_iter().enumerate() {
            if idx == 0
                && skip_duplicate_first
                && plan
                    .last()
                    .is_some_and(|last| same_field_value(last.field_value_mT, field_value_mT))
            {
                if let Some(last) = plan.last_mut() {
                    let mut ids = last
                        .branch_ids
                        .clone()
                        .unwrap_or_else(|| vec![last.branch_id.to_string()]);
                    if !ids.iter().any(|existing| existing == branch_id) {
                        ids.push(branch_id.to_string());
                        ids.sort();
                    }
                    last.branch_ids = Some(ids);
                    if promote_shared_vertex {
                        // Shared reversal peak between virgin leg and major descending leg belongs primarily to major_loop_0
                        last.protocol_role = protocol_role;
                        last.branch_id = branch_id;
                        last.branch_index = branch_index;
                        last.segment_id = segment_id.to_string();
                        last.loop_id = loop_id.to_string();
                    }
                }
                continue;
            }
            plan.push(PlannedHysteresisFieldPoint {
                field_value_mT,
                protocol_role,
                branch_id,
                branch_ids: Some(vec![branch_id.to_string()]),
                branch_index,
                segment_id: segment_id.to_string(),
                loop_id: loop_id.to_string(),
            });
        }
    };

    if field_values_mT.is_none() && field_schedule.is_none() {
        let min = field_min_mT.unwrap_or(-100.0);
        let max = field_max_mT.unwrap_or(100.0);
        let step = field_step_mT.unwrap_or(5.0).abs();

        if branch_mode == "virgin_curve" {
            let virgin = refine_leg(materialize_field_segment(0.0, max, step));
            push_leg(
                &mut plan,
                virgin,
                "virgin",
                "virgin",
                0,
                "virgin_0",
                "virgin",
                false,
                false,
            );
            return plan;
        }
        if branch_mode == "virgin_then_major_loop" {
            let virgin = refine_leg(materialize_field_segment(0.0, max, step));
            let desc = refine_leg(materialize_field_segment(max, min, -step));
            let asc = refine_leg(materialize_field_segment(min, max, step));
            push_leg(
                &mut plan,
                virgin,
                "virgin",
                "virgin",
                0,
                "virgin_0",
                "virgin",
                false,
                false,
            );
            push_leg(
                &mut plan,
                desc,
                "major_descending",
                "descending",
                1,
                "major_descending_0",
                "major_loop_0",
                true,
                true,
            );
            push_leg(
                &mut plan,
                asc,
                "major_ascending",
                "ascending",
                2,
                "major_ascending_0",
                "major_loop_0",
                true,
                false,
            );
            return plan;
        }
        if branch_mode == "major_loop" || branch_mode == "major_with_minor_loops" {
            let desc = refine_leg(materialize_field_segment(max, min, -step));
            let asc = refine_leg(materialize_field_segment(min, max, step));
            push_leg(
                &mut plan,
                desc,
                "major_descending",
                "descending",
                0,
                "major_descending_0",
                "major_loop_0",
                false,
                false,
            );
            push_leg(
                &mut plan,
                asc,
                "major_ascending",
                "ascending",
                1,
                "major_ascending_0",
                "major_loop_0",
                true,
                false,
            );
            return plan;
        }
    }

    // Fallback for explicit field_values_mT, piecewise schedules, or single-sweep branch modes
    let values = materialize_hysteresis_field_values(
        field_min_mT,
        field_max_mT,
        field_step_mT,
        field_values_mT,
        field_schedule,
        schedule_refinements,
        branch_mode,
    );
    let segments = infer_hysteresis_field_value_branch_segments(&values);
    let has_inferred_virgin =
        is_inferred_virgin_then_major_field_segments(&values, &segments);
    for (point_idx, field_value_mT) in values.iter().copied().enumerate() {
        let seg = segments
            .iter()
            .find(|(_, _, start, end)| point_idx >= *start && point_idx <= *end)
            .copied()
            .unwrap_or((0, 0, 0, 0));
        let (branch_index, direction, _, end) = seg;
        let is_virgin_point = has_inferred_virgin && branch_index == 0 && point_idx < end;
        let is_shared_virgin_peak = has_inferred_virgin && branch_index == 0 && point_idx == end;
        let (protocol_role, branch_id, segment_id, loop_id, branch_ids, eff_branch_idx) =
            if is_virgin_point {
                (
                    "virgin",
                    "virgin",
                    "virgin_0".to_string(),
                    "virgin".to_string(),
                    Some(vec!["virgin".to_string()]),
                    0u32,
                )
            } else if is_shared_virgin_peak {
                (
                    "major_descending",
                    "descending",
                    "major_descending_0".to_string(),
                    "major_loop_0".to_string(),
                    Some(vec!["descending".to_string(), "virgin".to_string()]),
                    1u32,
                )
            } else {
                let role = branch_role_for_direction(direction);
                let bid = branch_id_for_direction(direction);
                (
                    role,
                    bid,
                    format!("{role}_{branch_index}"),
                    "major_loop_0".to_string(),
                    Some(vec![bid.to_string()]),
                    branch_index,
                )
            };
        plan.push(PlannedHysteresisFieldPoint {
            field_value_mT,
            protocol_role,
            branch_id,
            branch_ids,
            branch_index: eff_branch_idx,
            segment_id,
            loop_id,
        });
    }
    plan
}

fn is_inferred_virgin_then_major_field_segments(
    fields: &[f64],
    segments: &[(u32, i32, usize, usize)],
) -> bool {
    if segments.len() < 3 || fields.len() < 4 {
        return false;
    }
    let (_, dir0, start0, end0) = segments[0];
    let (_, dir1, _, end1) = segments[1];
    let (_, dir2, _, end2) = segments[2];
    if dir0 == 0 || dir1 != -dir0 || dir2 != dir0 {
        return false;
    }
    let max_abs = fields
        .iter()
        .copied()
        .map(f64::abs)
        .fold(0.0_f64, f64::max);
    if max_abs <= 1e-12 {
        return false;
    }
    let h_start = fields[start0];
    let h_peak1 = fields[end0];
    let h_peak2 = fields[end1];
    let h_end = fields[end2];
    let starts_near_zero = h_start.abs() <= 0.05 * max_abs;
    let first_leg_reaches_extremum = h_peak1.abs() >= 0.8 * max_abs;
    let crosses_opposite_sign = h_peak1 * h_peak2 < 0.0;
    let returns_toward_first_extremum = (h_end - h_peak1).abs() <= 0.25 * (h_peak1 - h_peak2).abs();
    starts_near_zero
        && first_leg_reaches_extremum
        && crosses_opposite_sign
        && returns_toward_first_extremum
}

fn materialize_hysteresis_field_values(
    field_min_mT: Option<f64>,
    field_max_mT: Option<f64>,
    field_step_mT: Option<f64>,
    field_values_mT: Option<&[f64]>,
    field_schedule: Option<&FieldScheduleIR>,
    schedule_refinements: Option<&[FieldWindowIR]>,
    branch_mode: &str,
) -> Vec<f64> {
    let base_values = if let Some(explicit_values) = field_values_mT {
        explicit_values.to_vec()
    } else if let Some(schedule) = field_schedule {
        materialize_piecewise_field_schedule(schedule)
    } else {
        materialize_regular_field_schedule(field_min_mT, field_max_mT, field_step_mT, branch_mode)
    };

    if field_values_mT.is_some() {
        base_values
    } else {
        apply_dense_field_windows(base_values, schedule_refinements.unwrap_or(&[]))
    }
}

fn materialize_piecewise_field_schedule(schedule: &FieldScheduleIR) -> Vec<f64> {
    let mut values = Vec::new();
    for segment in &schedule.segments {
        let segment_values = materialize_field_segment(segment.start, segment.stop, segment.step);
        for (idx, value) in segment_values.into_iter().enumerate() {
            let include = match segment.endpoint_policy.as_str() {
                "skip_start" => idx > 0,
                "include_both" => true,
                _ => {
                    idx > 0
                        || !values
                            .last()
                            .is_some_and(|last| same_field_value(*last, value))
                }
            };
            if include {
                values.push(value);
            }
        }
    }
    values
}

fn materialize_field_segment(start: f64, stop: f64, step: f64) -> Vec<f64> {
    let abs_step = step.abs();
    if abs_step <= 1e-15 {
        return vec![start, stop];
    }
    let direction = if stop >= start { 1.0 } else { -1.0 };
    let signed_step = abs_step * direction;
    let mut values = Vec::new();
    let mut value = start;
    values.push(start);
    loop {
        let next = value + signed_step;
        if (direction > 0.0 && next >= stop - 1e-9) || (direction < 0.0 && next <= stop + 1e-9) {
            break;
        }
        values.push(next);
        value = next;
    }
    if !values
        .last()
        .is_some_and(|last| same_field_value(*last, stop))
    {
        values.push(stop);
    }
    values
}

fn materialize_regular_field_schedule(
    field_min_mT: Option<f64>,
    field_max_mT: Option<f64>,
    field_step_mT: Option<f64>,
    branch_mode: &str,
) -> Vec<f64> {
    let min = field_min_mT.unwrap_or(-100.0);
    let max = field_max_mT.unwrap_or(100.0);
    let step = field_step_mT.unwrap_or(5.0).abs();

    if branch_mode == "major_loop" || branch_mode == "major_with_minor_loops" {
        let mut values = materialize_field_segment(max, min, -step);
        values.extend(
            materialize_field_segment(min, max, step)
                .into_iter()
                .skip(1),
        );
        values
    } else if branch_mode == "virgin_curve" {
        materialize_field_segment(0.0, max, step)
    } else if branch_mode == "virgin_then_major_loop" {
        let mut values = materialize_field_segment(0.0, max, step);
        values.extend(
            materialize_field_segment(max, min, -step)
                .into_iter()
                .skip(1),
        );
        values.extend(
            materialize_field_segment(min, max, step)
                .into_iter()
                .skip(1),
        );
        values
    } else {
        materialize_field_segment(min, max, step)
    }
}

fn apply_dense_field_windows(values: Vec<f64>, windows: &[FieldWindowIR]) -> Vec<f64> {
    if values.len() < 2 || windows.is_empty() {
        return values;
    }

    let mut refined = Vec::new();
    for pair in values.windows(2) {
        let start = pair[0];
        let stop = pair[1];
        if refined
            .last()
            .is_none_or(|last| !same_field_value(*last, start))
        {
            refined.push(start);
        }

        let direction = if stop >= start { 1.0 } else { -1.0 };
        let lo = start.min(stop);
        let hi = start.max(stop);
        let mut inserted = Vec::new();
        for window in windows {
            let window_lo = window.center_mT - window.half_width_mT;
            let window_hi = window.center_mT + window.half_width_mT;
            let overlap_lo = lo.max(window_lo);
            let overlap_hi = hi.min(window_hi);
            if overlap_lo > overlap_hi {
                continue;
            }
            inserted.extend(materialize_field_segment(
                if direction > 0.0 {
                    overlap_lo
                } else {
                    overlap_hi
                },
                if direction > 0.0 {
                    overlap_hi
                } else {
                    overlap_lo
                },
                window.step_mT * direction,
            ));
        }
        inserted.sort_by(|left, right| {
            if direction > 0.0 {
                left.total_cmp(right)
            } else {
                right.total_cmp(left)
            }
        });
        for value in inserted {
            if !same_field_value(value, start)
                && !same_field_value(value, stop)
                && refined
                    .last()
                    .is_none_or(|last| !same_field_value(*last, value))
            {
                refined.push(value);
            }
        }
    }

    if let Some(last) = values.last().copied() {
        if refined
            .last()
            .is_none_or(|existing| !same_field_value(*existing, last))
        {
            refined.push(last);
        }
    }

    refined
}

fn same_field_value(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-9
}

fn build_hysteresis_adaptive_refinement_artifact(
    policy: Option<&AdaptiveRefinementIR>,
    points: &[HysteresisPoint],
) -> Option<HysteresisAdaptiveRefinementArtifact> {
    let policy = policy?;
    let mut artifact = HysteresisAdaptiveRefinementArtifact {
        kind: "adaptive_refinement".to_string(),
        status: if policy.enabled {
            "waiting_for_points".to_string()
        } else {
            "disabled".to_string()
        },
        enabled: policy.enabled,
        source_point_count: points.len(),
        max_passes: policy.max_passes,
        max_insertions_per_pass: policy.max_insertions_per_pass,
        candidates: Vec::new(),
        points: Vec::new(),
        settle_trace: Vec::new(),
    };

    if !policy.enabled || points.len() < 2 {
        return Some(artifact);
    }

    let max_candidates = policy.max_insertions_per_pass as usize;
    for pair in points.windows(2) {
        if artifact.candidates.len() >= max_candidates {
            break;
        }
        let left = &pair[0];
        let right = &pair[1];
        let d_h = right.field_value_mT - left.field_value_mT;
        let abs_d_h = d_h.abs();
        if !d_h.is_finite() || abs_d_h <= policy.min_step_mT {
            continue;
        }

        let dm_dh = (right.m_parallel - left.m_parallel) / d_h;
        let branch_event =
            left.is_reversal_field == Some(true) || right.is_reversal_field == Some(true);
        let non_converged = left.has_non_converged_steps || right.has_non_converged_steps;
        if policy.include_zero_crossings
            && field_interval_contains_zero(left.field_value_mT, right.field_value_mT)
            && !same_field_value(left.field_value_mT, 0.0)
            && !same_field_value(right.field_value_mT, 0.0)
        {
            push_hysteresis_adaptive_candidate(
                &mut artifact.candidates,
                max_candidates,
                left,
                right,
                0.0,
                dm_dh,
                vec!["zero_crossing".to_string()],
            );
        }

        let high_susceptibility =
            policy.include_high_susceptibility && dm_dh.abs() >= policy.dm_dh_threshold_per_mT;
        if high_susceptibility || abs_d_h > policy.max_step_mT || branch_event || non_converged {
            let insert_count = ((abs_d_h / policy.max_step_mT).ceil() as usize)
                .saturating_sub(1)
                .max(if high_susceptibility || branch_event || non_converged {
                    1
                } else {
                    0
                });
            for insert_idx in 1..=insert_count {
                if artifact.candidates.len() >= max_candidates {
                    break;
                }
                let fraction = insert_idx as f64 / (insert_count + 1) as f64;
                let field_value_mT = left.field_value_mT + d_h * fraction;
                if (field_value_mT - left.field_value_mT).abs() < policy.min_step_mT
                    || (field_value_mT - right.field_value_mT).abs() < policy.min_step_mT
                {
                    continue;
                }
                let mut reasons = Vec::new();
                if high_susceptibility {
                    reasons.push("high_susceptibility".to_string());
                }
                if abs_d_h > policy.max_step_mT {
                    reasons.push("max_step".to_string());
                }
                if branch_event {
                    reasons.push("reversal_field".to_string());
                }
                if non_converged {
                    reasons.push("non_convergence".to_string());
                }
                push_hysteresis_adaptive_candidate(
                    &mut artifact.candidates,
                    max_candidates,
                    left,
                    right,
                    field_value_mT,
                    dm_dh,
                    reasons,
                );
            }
        }
    }

    artifact.status = if artifact.candidates.is_empty() {
        "no_candidates".to_string()
    } else {
        "proposed".to_string()
    };
    Some(artifact)
}

fn field_interval_contains_zero(left: f64, right: f64) -> bool {
    (left < 0.0 && right > 0.0) || (left > 0.0 && right < 0.0)
}

fn push_hysteresis_adaptive_candidate(
    candidates: &mut Vec<HysteresisAdaptiveRefinementCandidate>,
    max_candidates: usize,
    left: &HysteresisPoint,
    right: &HysteresisPoint,
    field_value_mT: f64,
    dm_dh_per_mT: f64,
    reasons: Vec<String>,
) {
    if candidates.len() >= max_candidates {
        return;
    }
    if reasons.is_empty() || !field_value_mT.is_finite() || !dm_dh_per_mT.is_finite() {
        return;
    }
    if candidates.iter().any(|candidate| {
        same_field_value(candidate.field_value_mT, field_value_mT)
            && candidate.parent_left_point_id == left.point_id
            && candidate.parent_right_point_id == right.point_id
    }) {
        return;
    }
    candidates.push(HysteresisAdaptiveRefinementCandidate {
        candidate_id: format!("adaptive_candidate_{:03}", candidates.len() + 1),
        pass_index: 1,
        field_value_mT,
        parent_left_point_id: left.point_id,
        parent_right_point_id: right.point_id,
        parent_left_field_mT: left.field_value_mT,
        parent_right_field_mT: right.field_value_mT,
        dm_dh_per_mT,
        reasons,
        status: "proposed".to_string(),
    });
}

fn hysteresis_points_with_adaptive_refinement(
    planned_points: &[HysteresisPoint],
    adaptive_points: &[HysteresisPoint],
) -> Vec<HysteresisPoint> {
    if adaptive_points.is_empty() {
        return planned_points.to_vec();
    }

    let mut merged = Vec::with_capacity(planned_points.len() + adaptive_points.len());
    for point in planned_points {
        merged.push(point.clone());
        append_adaptive_children_for_point(&mut merged, adaptive_points, point);
    }

    merged
}

fn append_adaptive_children_for_point(
    merged: &mut Vec<HysteresisPoint>,
    adaptive_points: &[HysteresisPoint],
    point: &HysteresisPoint,
) {
    let mut inserted = adaptive_points
        .iter()
        .filter(|adaptive| adaptive.refinement_parent_left_point_id == Some(point.point_id))
        .cloned()
        .collect::<Vec<_>>();
    inserted.sort_by(|left, right| {
        let left_delta = (left.field_value_mT - point.field_value_mT).abs();
        let right_delta = (right.field_value_mT - point.field_value_mT).abs();
        left_delta.total_cmp(&right_delta)
    });
    for adaptive in inserted {
        merged.push(adaptive.clone());
        append_adaptive_children_for_point(merged, adaptive_points, &adaptive);
    }
}

fn hysteresis_states_with_adaptive_refinement(
    source_states: &[HysteresisMajorPointState],
    adaptive_states: &[HysteresisMajorPointState],
) -> Vec<HysteresisMajorPointState> {
    if adaptive_states.is_empty() {
        return source_states.to_vec();
    }

    let mut merged = Vec::with_capacity(source_states.len() + adaptive_states.len());
    for state in source_states {
        merged.push(state.clone());
        append_adaptive_states_for_point(&mut merged, adaptive_states, state);
    }

    merged
}

fn append_adaptive_states_for_point(
    merged: &mut Vec<HysteresisMajorPointState>,
    adaptive_states: &[HysteresisMajorPointState],
    state: &HysteresisMajorPointState,
) {
    let mut inserted = adaptive_states
        .iter()
        .filter(|adaptive| {
            adaptive.point.refinement_parent_left_point_id == Some(state.point.point_id)
        })
        .cloned()
        .collect::<Vec<_>>();
    inserted.sort_by(|left, right| {
        let left_delta = (left.point.field_value_mT - state.point.field_value_mT).abs();
        let right_delta = (right.point.field_value_mT - state.point.field_value_mT).abs();
        left_delta.total_cmp(&right_delta)
    });
    for adaptive in inserted {
        merged.push(adaptive.clone());
        append_adaptive_states_for_point(merged, adaptive_states, &adaptive);
    }
}

fn field_mT_to_h_apm(field_mT: f64) -> f64 {
    field_mT * 1.0e-3 / MU0_H_PER_M
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct ResolvedHysteresisBias {
    bias_h_apm: Option<[f64; 3]>,
    bias_field_mT: Option<[f64; 3]>,
    source: Option<&'static str>,
}

/// Resolve the constant bias field H_bias (A/m) for a Hysteresis stage.
///
/// Resolve the constant bias field for a hysteresis stage.
///
/// Precedence (docs/physics/0930-hysteresis-sweep-semantics.md, section 2.1):
/// 1. Any uniform `b_ext` / `EnergyTermIR::Zeeman` authored earlier in the
///    script applies to non-hysteresis stages before/after the sweep and is
///    intentionally ignored during the hysteresis sweep itself, where each
///    point defines its own swept field `h_i u_H`.
/// 2. A constant bias offset `H_bias` is added if and only if the hysteresis
///    stage explicitly specifies `bias_field_mT`.
fn resolve_hysteresis_bias(
    problem: &ProblemIR,
    _backend_plan: &BackendPlanIR,
) -> ResolvedHysteresisBias {
    if let StudyIR::Hysteresis {
        bias_field_mT: Some(bias_mT),
        ..
    } = &problem.study
    {
        if bias_mT.iter().all(|c| *c == 0.0) {
            return ResolvedHysteresisBias {
                bias_h_apm: None,
                bias_field_mT: Some([0.0, 0.0, 0.0]),
                source: Some("explicit_bias_field_mT"),
            };
        }
        return ResolvedHysteresisBias {
            bias_h_apm: Some(bias_mT.map(field_mT_to_h_apm)),
            bias_field_mT: Some(*bias_mT),
            source: Some("explicit_bias_field_mT"),
        };
    }

    ResolvedHysteresisBias::default()
}

fn attach_hysteresis_bias_provenance(
    metrics: &mut HysteresisMetrics,
    resolved_bias: ResolvedHysteresisBias,
) {
    metrics.bias_field_mT = resolved_bias.bias_field_mT;
    metrics.bias_field_source = resolved_bias.source.map(str::to_string);
}

/// Applied field of one sweep point: H_i = H_bias + h_i u_H
/// (docs/physics/0930-hysteresis-sweep-semantics.md, section 2.1).
/// Without a bias the result is exactly h_i u_H, as before the bias existed.
fn hysteresis_applied_field(h_apm: f64, u_H: [f64; 3], bias_h_apm: Option<[f64; 3]>) -> [f64; 3] {
    let swept = [h_apm * u_H[0], h_apm * u_H[1], h_apm * u_H[2]];
    match bias_h_apm {
        Some(bias) => [bias[0] + swept[0], bias[1] + swept[1], bias[2] + swept[2]],
        None => swept,
    }
}

fn materialize_settle_steps(pipeline: Option<&SettlePipelineIR>) -> Vec<PlannedSettleStep> {
    match pipeline {
        Some(SettlePipelineIR::Sequence { steps }) => steps
            .iter()
            .cloned()
            .map(|step| PlannedSettleStep {
                step,
                run_condition: PlannedSettleStepCondition::Always,
                fallback_reason: None,
            })
            .collect(),
        Some(SettlePipelineIR::Tree { default, branches }) => {
            let mut steps = vec![PlannedSettleStep {
                step: default.clone(),
                run_condition: PlannedSettleStepCondition::Always,
                fallback_reason: None,
            }];
            for branch in branches {
                match branch.when.as_str() {
                    "always" => steps.push(PlannedSettleStep {
                        step: branch.run.clone(),
                        run_condition: PlannedSettleStepCondition::Always,
                        fallback_reason: None,
                    }),
                    "non_converged" | "fallback" | "run_next_algorithm" => {
                        steps.push(PlannedSettleStep {
                            step: branch.run.clone(),
                            run_condition: PlannedSettleStepCondition::OnPreviousNonConverged,
                            fallback_reason: Some("previous_step_non_converged".to_string()),
                        });
                    }
                    _ => {}
                }
            }
            steps
        }
        None => vec![PlannedSettleStep {
            step: SettleStepIR::Relax {
                method: "llg_overdamped".to_string(),
                alpha: 1.0,
                torque_tolerance: 1e-5,
                max_steps: 10000,
                applies_to: None,
                stop_criteria: None,
                timestep_s: None,
                max_pseudotime_s: None,
                max_physical_time_s: None,
                on_non_convergence: "continue_with_warning".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            },
            run_condition: PlannedSettleStepCondition::Always,
            fallback_reason: None,
        }],
    }
}

fn is_virgin_hysteresis_point(point: &HysteresisPoint) -> bool {
    if let Some(role) = point.protocol_role.as_deref() {
        let lower = role.to_ascii_lowercase();
        if lower == "virgin" || lower == "initial" || lower.contains("virgin") {
            return true;
        }
    }
    if let Some(seg) = point.segment_id.as_deref() {
        let lower = seg.to_ascii_lowercase();
        if lower.starts_with("virgin") || lower.starts_with("initial") {
            return true;
        }
    }
    if let Some(branch) = point.branch_id.as_deref() {
        let lower = branch.to_ascii_lowercase();
        if lower.contains("virgin") || lower.contains("initial") {
            return true;
        }
    }
    false
}

fn is_minor_hysteresis_point(point: &HysteresisPoint) -> bool {
    point.minor_loop_id.is_some()
        || point
            .protocol_role
            .as_deref()
            .is_some_and(|role| role.eq_ignore_ascii_case("minor"))
}

fn annotate_hysteresis_points_for_artifact(points: &mut [HysteresisPoint], stage_id: Option<&str>) {
    let field_values: Vec<f64> = points.iter().map(|point| point.field_value_mT).collect();
    let field_segments = infer_hysteresis_field_value_branch_segments(&field_values);
    let inferred_virgin = is_inferred_virgin_then_major_field_segments(&field_values, &field_segments);

    let segments = infer_hysteresis_branch_segments(points);
    let mut branch_ids_by_point: std::collections::BTreeMap<usize, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut primary_branch_by_point: std::collections::BTreeMap<
        usize,
        (String, String, u32, String, String),
    > = std::collections::BTreeMap::new();

    for (branch_index, direction, point_ids) in segments {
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
        let last_idx = point_ids.len().saturating_sub(1);
        for (pos, point_id) in point_ids.into_iter().enumerate() {
            let branch_ids = branch_ids_by_point.entry(point_id).or_default();
            if !branch_ids.iter().any(|existing| existing == &branch_id) {
                branch_ids.push(branch_id.clone());
                branch_ids.sort();
            }
            if is_virgin_seg && pos == last_idx {
                // Shared reversal vertex between virgin and major descending will receive primary major_descending on the next segment
                continue;
            }
            primary_branch_by_point.entry(point_id).or_insert_with(|| {
                (
                    branch_id.clone(),
                    branch_role.clone(),
                    branch_index,
                    segment_id.clone(),
                    loop_id.clone(),
                )
            });
        }
    }

    for point in points {
        if let Some(branch_ids) = branch_ids_by_point.get(&point.point_id) {
            if point.branch_ids.is_none() {
                point.branch_ids = Some(branch_ids.clone());
            }
        }
        if let Some((branch_id, branch_role, branch_index, segment_id, loop_id)) =
            primary_branch_by_point.get(&point.point_id)
        {
            point.branch_id.get_or_insert_with(|| branch_id.clone());
            point
                .protocol_role
                .get_or_insert_with(|| branch_role.clone());
            point.segment_id.get_or_insert_with(|| segment_id.clone());
            point.loop_id.get_or_insert_with(|| loop_id.clone());
            point.branch_index.get_or_insert(*branch_index);
        }
        if let Some(snapshot_id) = point.snapshot_id.clone() {
            annotate_hysteresis_snapshot_refs(point, &snapshot_id, stage_id);
        }
        point.is_reversal_field.get_or_insert(false);
    }
}

fn annotate_hysteresis_snapshot_refs(
    point: &mut HysteresisPoint,
    snapshot_id: &str,
    stage_id: Option<&str>,
) {
    let stage_param = stage_id
        .filter(|stage_id| !stage_id.trim().is_empty())
        .map(|stage_id| format!("&stage_id={stage_id}"))
        .unwrap_or_default();
    let vector_resource_ref = format!(
        "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id={snapshot_id}{stage_param}"
    );
    point.snapshot_resource_ref = Some(vector_resource_ref.clone());
    point.snapshot_vector_resource_ref = Some(vector_resource_ref);
    point.snapshot_json_artifact_ref = Some(format!("hysteresis_snapshots/{snapshot_id}/m.json"));
    point.snapshot_zarr_store_ref = Some(HYSTERESIS_ZARR_STORE.to_string());
    point.snapshot_storage_format = Some("zarr_v2_json_fallback".to_string());
}

fn infer_hysteresis_branch_segments(points: &[HysteresisPoint]) -> Vec<(u32, i32, Vec<usize>)> {
    if points.is_empty() {
        return Vec::new();
    }
    if points.len() == 1 {
        return vec![(0, 0, vec![points[0].point_id])];
    }

    let mut segments = Vec::new();
    let mut branch_start = 0usize;
    let mut active_direction = 0i32;

    for index in 1..points.len() {
        let delta = points[index].field_value_mT - points[index - 1].field_value_mT;
        let direction = if same_field_value(delta, 0.0) {
            active_direction
        } else if delta > 0.0 {
            1
        } else {
            -1
        };

        if active_direction == 0 {
            active_direction = direction;
        } else if direction != 0 && direction != active_direction {
            segments.push((active_direction, branch_start, index - 1));
            branch_start = index - 1;
            active_direction = direction;
        }
    }

    segments.push((active_direction, branch_start, points.len() - 1));
    segments
        .into_iter()
        .enumerate()
        .map(|(branch_index, (direction, start, end))| {
            (
                branch_index as u32,
                direction,
                points[start..=end]
                    .iter()
                    .map(|point| point.point_id)
                    .collect(),
            )
        })
        .collect()
}

fn primary_hysteresis_snapshot_index_metadata(
    field_values_mT: &[f64],
    point_idx: usize,
) -> HysteresisSnapshotIndexMetadata<'static> {
    let Some((_, direction, _, _)) = infer_hysteresis_field_value_branch_segments(field_values_mT)
        .into_iter()
        .find(|(_, _, start, end)| point_idx >= *start && point_idx <= *end)
    else {
        return HysteresisSnapshotIndexMetadata::default();
    };
    HysteresisSnapshotIndexMetadata {
        branch_id: Some(branch_id_for_direction(direction)),
        protocol_role: Some(branch_role_for_direction(direction)),
    }
}

fn infer_hysteresis_field_value_branch_segments(
    field_values_mT: &[f64],
) -> Vec<(u32, i32, usize, usize)> {
    if field_values_mT.is_empty() {
        return Vec::new();
    }
    if field_values_mT.len() == 1 {
        return vec![(0, 0, 0, 0)];
    }

    let mut segments = Vec::new();
    let mut branch_start = 0usize;
    let mut active_direction = 0i32;

    for index in 1..field_values_mT.len() {
        let delta = field_values_mT[index] - field_values_mT[index - 1];
        let direction = if same_field_value(delta, 0.0) {
            active_direction
        } else if delta > 0.0 {
            1
        } else {
            -1
        };

        if active_direction == 0 {
            active_direction = direction;
        } else if direction != 0 && direction != active_direction {
            segments.push((active_direction, branch_start, index - 1));
            branch_start = index - 1;
            active_direction = direction;
        }
    }

    segments.push((active_direction, branch_start, field_values_mT.len() - 1));
    segments
        .into_iter()
        .enumerate()
        .map(|(branch_index, (direction, start, end))| (branch_index as u32, direction, start, end))
        .collect()
}

fn branch_id_for_direction(direction: i32) -> &'static str {
    match direction {
        -1 => "descending",
        1 => "ascending",
        _ => "stationary",
    }
}

fn branch_role_for_direction(direction: i32) -> &'static str {
    match direction {
        -1 => "major_descending",
        1 => "major_ascending",
        _ => "major",
    }
}

fn combine_run_status(left: RunStatus, right: RunStatus) -> RunStatus {
    match (left, right) {
        (RunStatus::Failed, _) | (_, RunStatus::Failed) => RunStatus::Failed,
        (RunStatus::Cancelled, _) | (_, RunStatus::Cancelled) => RunStatus::Cancelled,
        (RunStatus::Paused, _) | (_, RunStatus::Paused) => RunStatus::Paused,
        _ => RunStatus::Completed,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_hysteresis_angular_family_variant(
    variant: &fullmag_ir::HysteresisAngularVariantIR,
    plan: &ExecutionPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    output_dir: &Path,
    initial_m: &[[f64; 3]],
    sweep_values_mT: &[f64],
    active_measurement_axis: &MeasurementAxisIR,
    storage: Option<&fullmag_ir::HysteresisStorageIR>,
    settle_pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
) -> Result<HysteresisAngularFamilyVariantRun, RunError> {
    let variant_dir = output_dir
        .join("hysteresis_angular_family")
        .join(sanitize_hysteresis_variant_id(&variant.variant_id));
    fs::create_dir_all(&variant_dir).map_err(|error| RunError {
        message: format!(
            "Failed to create hysteresis angular-family variant directory '{}': {}",
            variant_dir.display(),
            error
        ),
    })?;

    let u_H = hysteresis_field_axis(Some(&variant.orientation), None);
    let measurement_axis = variant
        .measurement_axis
        .as_ref()
        .unwrap_or(active_measurement_axis);
    let u_meas = hysteresis_measurement_axis(measurement_axis, u_H, plan)?;
    let averaging = hysteresis_averaging_context(&plan.backend_plan);
    let resolved_bias = resolve_hysteresis_bias(problem, &plan.backend_plan);
    let mut current_m = initial_m.to_vec();
    let mut points = Vec::new();
    let mut settle_trace = Vec::new();
    let mut steps = Vec::new();
    let mut global_step_count = 0;
    let mut status = RunStatus::Completed;
    let mut execution_provenance = crate::types::ExecutionProvenance::default();

    for (point_idx, H_mT) in sweep_values_mT.iter().copied().enumerate() {
        let H_Apm = field_mT_to_h_apm(H_mT);
        let field_vector_A_per_m =
            hysteresis_applied_field(H_Apm, u_H, resolved_bias.bias_h_apm);
        let point_run = run_settle_at_field_with_session(
            &plan.backend_plan,
            fem_mesh_generation_id,
            problem,
            &current_m,
            field_vector_A_per_m,
            Some(HysteresisProgressContext {
                point_idx: Some(point_idx),
                field_m_t: H_mT,
                point_role: "major",
                branch_id: primary_hysteresis_snapshot_index_metadata(sweep_values_mT, point_idx)
                    .branch_id
                    .map(str::to_string),
            }),
            settle_pipeline,
            until_seconds,
            field_every_n,
            display_selection,
            interrupt_requested,
            false,
            on_step,
            performance,
            backend_session,
        )?;
        current_m = point_run.executed_run.result.final_magnetization.clone();
        status = combine_run_status(status, point_run.executed_run.result.status);
        merge_hysteresis_execution_provenance(
            &mut execution_provenance,
            &point_run.executed_run.provenance,
        );
        let point_non_converged = point_run
            .trace
            .iter()
            .any(|entry| entry.status == "non_converged");
        let point_quality =
            hysteresis_point_quality(point_run.executed_run.result.status, &point_run.trace);
        settle_trace.extend(point_run.trace);
        append_stage_steps(
            &mut steps,
            &mut global_step_count,
            point_run.executed_run.result.steps,
        );

        let m_avg = average_hysteresis_magnetization(&current_m, &averaging);
        let m_parallel = hysteresis_project_m_parallel(m_avg, u_meas);
        let (m_oop, m_ip) = hysteresis_oop_ip_components(m_avg, hysteresis_sample_normal());
        let snapshot_context = HysteresisSnapshotDecisionContext {
            point_idx,
            field_value_mT: H_mT,
            previous_field_value_mT: point_idx
                .checked_sub(1)
                .and_then(|idx| sweep_values_mT.get(idx).copied()),
            next_field_value_mT: sweep_values_mT.get(point_idx + 1).copied(),
            m_parallel,
            previous_m_parallel: points
                .last()
                .map(|point: &HysteresisPoint| point.m_parallel),
            status,
            non_converged: point_non_converged,
        };
        let snapshot_id = if should_store_hysteresis_snapshot(storage, snapshot_context) {
            Some(format!(
                "hysteresis_angular_{}_point_{:03}",
                sanitize_hysteresis_variant_id(&variant.variant_id),
                point_idx + 1
            ))
        } else {
            None
        };
        if let Some(snapshot_id) = snapshot_id.as_deref() {
            let index_metadata =
                primary_hysteresis_snapshot_index_metadata(sweep_values_mT, point_idx);
            write_hysteresis_magnetization_snapshot(
                &variant_dir,
                snapshot_id,
                point_idx,
                H_mT,
                hysteresis_magnetization_grid(plan, &current_m),
                &current_m,
                &averaging.weighting,
                averaging.weights.as_deref(),
                storage
                    .map(|policy| policy.magnetization.as_str())
                    .unwrap_or("unspecified"),
                index_metadata,
            )?;
        }
        points.push(HysteresisPoint {
            point_id: point_idx,
            field_value_mT: H_mT,
            m_parallel,
            m_oop,
            m_ip,
            m_avg,
            per_layer_m_avg: compute_per_layer_m_avg(
                &plan.backend_plan,
                &current_m,
                averaging.weights.as_deref(),
            ),
            status: point_quality.run_status.clone(),
            run_status: point_quality.run_status,
            settle_status: point_quality.settle_status,
            has_non_converged_steps: point_quality.has_non_converged_steps,
            terminal_settle_reason: point_quality.terminal_settle_reason,
            warning_count: point_quality.warning_count,
            snapshot_id,
            protocol_role: None,
            segment_id: None,
            loop_id: None,
            branch_id: None,
            branch_ids: None,
            branch_index: None,
            parent_branch_id: None,
            minor_loop_id: None,
            snapshot_resource_ref: None,
            snapshot_vector_resource_ref: None,
            snapshot_json_artifact_ref: None,
            snapshot_zarr_store_ref: None,
            snapshot_storage_format: None,
            field_vector_A_per_m: Some(field_vector_A_per_m),
            field_orientation: Some(hysteresis_point_field_orientation_value(
                Some(&variant.orientation),
                u_H,
            )),
            measurement_axis: Some(hysteresis_point_measurement_axis_value(measurement_axis)),
            field_display_unit: Some("mT".to_string()),
            is_reversal_field: None,
            reversal_index: None,
            recoil_start_point_id: None,
            adaptive_inserted: None,
            refinement_reason: None,
            refinement_parent_left_point_id: None,
            refinement_parent_right_point_id: None,
            mtj_resistance_ohm: None,
            mtj_conductance_s: None,
            mtj_voltage_v: None,
            mtj_current_a: None,
            mtj_tmr: None,
            mtj_joule_power_w: None,
            mtj_breakdown_ratio: None,
            vortex_core_x_m: None,
            vortex_core_y_m: None,
            vortex_core_polarity: None,
            vortex_core_chirality: None,
            vortex_core_radius_m: None,
            vortex_core_local_energy_j: None,
            vortex_multi_core_detected: None,
        });
    }

    let mut metrics = calculate_metrics_with_weighting(
        &points,
        "angular_family_variant",
        None,
        None,
        &averaging.weighting,
    );
    attach_hysteresis_bias_provenance(&mut metrics, resolved_bias);
    annotate_hysteresis_points_for_artifact(&mut points, stage_id);
    write_hysteresis_progress_artifacts(
        &variant_dir,
        &points,
        &metrics,
        &settle_trace,
        None,
        stage_id,
    )?;

    let variant_dir_name = sanitize_hysteresis_variant_id(&variant.variant_id);
    Ok(HysteresisAngularFamilyVariantRun {
        point_count: points.len(),
        points_path: format!("hysteresis_angular_family/{variant_dir_name}/hysteresis_points.json"),
        metrics_path: format!(
            "hysteresis_angular_family/{variant_dir_name}/hysteresis_metrics.json"
        ),
        settle_trace_path: format!(
            "hysteresis_angular_family/{variant_dir_name}/hysteresis_settle_trace.json"
        ),
        status,
        steps,
        execution_provenance,
    })
}

fn sanitize_hysteresis_variant_id(variant_id: &str) -> String {
    let sanitized: String = variant_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "variant".to_string()
    } else {
        sanitized
    }
}

fn build_hysteresis_minor_loops(
    configured_loops: &[fullmag_ir::MinorLoopIR],
    points: &[HysteresisPoint],
    stage_id: Option<&str>,
) -> Vec<HysteresisMinorLoop> {
    let mut annotated_points = points.to_vec();
    annotate_hysteresis_points_for_artifact(&mut annotated_points, stage_id);

    configured_loops
        .iter()
        .enumerate()
        .map(|(idx, configured)| {
            let selected_points = select_minor_loop_points(
                &annotated_points,
                configured.reversal_mT,
                configured.return_mT,
            );
            enrich_hysteresis_minor_loop(
                format!("minor_loop_{:03}", idx + 1),
                configured.reversal_mT,
                configured.return_mT,
                selected_points,
                &annotated_points,
                stage_id,
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn run_hysteresis_adaptive_refinement(
    policy: &AdaptiveRefinementIR,
    major_states: &[HysteresisMajorPointState],
    plan: &ExecutionPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    output_dir: &Path,
    u_H: [f64; 3],
    u_meas: [f64; 3],
    averaging: &HysteresisAveragingContext,
    storage: Option<&fullmag_ir::HysteresisStorageIR>,
    settle_pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
) -> Result<HysteresisAdaptiveRefinementRun, RunError> {
    let backend_plan = &plan.backend_plan;
    let source_points: Vec<HysteresisPoint> = major_states
        .iter()
        .map(|state| state.point.clone())
        .collect();
    let mut artifact = build_hysteresis_adaptive_refinement_artifact(Some(policy), &source_points)
        .expect("adaptive refinement policy should produce an artifact");
    let mut all_steps = Vec::new();
    let mut status = RunStatus::Completed;
    let mut execution_provenance = crate::types::ExecutionProvenance::default();

    if !policy.enabled {
        return Ok(HysteresisAdaptiveRefinementRun {
            artifact,
            steps: all_steps,
            status,
            execution_provenance,
        });
    }

    artifact.candidates.clear();
    let mut working_states = major_states.to_vec();
    let mut next_point_id = major_states.len();

    for pass_index in 1..=policy.max_passes {
        let pass_source_points: Vec<HysteresisPoint> = working_states
            .iter()
            .map(|state| state.point.clone())
            .collect();
        let Some(pass_artifact) =
            build_hysteresis_adaptive_refinement_artifact(Some(policy), &pass_source_points)
        else {
            break;
        };
        if pass_artifact.candidates.is_empty() {
            break;
        }

        let mut pass_states = Vec::new();
        for mut candidate in pass_artifact.candidates {
            candidate.pass_index = pass_index;
            candidate.candidate_id =
                format!("adaptive_candidate_{:03}", artifact.candidates.len() + 1);

            let Some(parent) = working_states
                .iter()
                .find(|state| state.point.point_id == candidate.parent_left_point_id)
            else {
                artifact.candidates.push(candidate);
                continue;
            };

            let point_id = next_point_id;
            next_point_id += 1;
            let field_Apm = field_mT_to_h_apm(candidate.field_value_mT);
            let resolved_bias = resolve_hysteresis_bias(problem, backend_plan);
            let field_vector_A_per_m =
                hysteresis_applied_field(field_Apm, u_H, resolved_bias.bias_h_apm);
            let solve_res = run_settle_at_field_with_session(
                backend_plan,
                fem_mesh_generation_id,
                problem,
                &parent.magnetization,
                field_vector_A_per_m,
                Some(HysteresisProgressContext {
                    point_idx: Some(point_id),
                    field_m_t: candidate.field_value_mT,
                    point_role: "key_event",
                    branch_id: parent.point.branch_id.clone(),
                }),
                settle_pipeline,
                until_seconds,
                field_every_n,
                display_selection,
                interrupt_requested,
                false,
                on_step,
                performance,
                backend_session,
            )?;
            status = combine_run_status(status, solve_res.executed_run.result.status);
            merge_hysteresis_execution_provenance(
                &mut execution_provenance,
                &solve_res.executed_run.provenance,
            );

            let magnetization = solve_res.executed_run.result.final_magnetization.clone();
            let point_quality =
                hysteresis_point_quality(solve_res.executed_run.result.status, &solve_res.trace);
            let m_avg = average_hysteresis_magnetization(&magnetization, averaging);
            let m_parallel = hysteresis_project_m_parallel(m_avg, u_meas);
            let (m_oop, m_ip) = hysteresis_oop_ip_components(m_avg, hysteresis_sample_normal());
            let point_non_converged = solve_res
                .trace
                .iter()
                .any(|entry| entry.status == "non_converged");
            let snapshot_context = HysteresisSnapshotDecisionContext {
                point_idx: point_id,
                field_value_mT: candidate.field_value_mT,
                previous_field_value_mT: Some(candidate.parent_left_field_mT),
                next_field_value_mT: Some(candidate.parent_right_field_mT),
                m_parallel,
                previous_m_parallel: Some(parent.point.m_parallel),
                status: solve_res.executed_run.result.status,
                non_converged: point_non_converged,
            };
            let snapshot_id = if should_store_hysteresis_snapshot(storage, snapshot_context) {
                Some(format!(
                    "hysteresis_adaptive_{:03}",
                    artifact.points.len() + 1
                ))
            } else {
                None
            };
            if let Some(snapshot_id) = snapshot_id.as_deref() {
                write_hysteresis_magnetization_snapshot(
                    output_dir,
                    snapshot_id,
                    point_id,
                    candidate.field_value_mT,
                    hysteresis_magnetization_grid(plan, &magnetization),
                    &magnetization,
                    &averaging.weighting,
                    averaging.weights.as_deref(),
                    storage
                        .map(|policy| policy.magnetization.as_str())
                        .unwrap_or("unspecified"),
                    HysteresisSnapshotIndexMetadata {
                        branch_id: parent.point.branch_id.as_deref(),
                        protocol_role: Some("adaptive"),
                    },
                )?;
            }

            let point = HysteresisPoint {
                point_id,
                field_value_mT: candidate.field_value_mT,
                m_parallel,
                m_oop,
                m_ip,
                m_avg,
                per_layer_m_avg: compute_per_layer_m_avg(
                    &plan.backend_plan,
                    &magnetization,
                    averaging.weights.as_deref(),
                ),
                status: point_quality.run_status.clone(),
                run_status: point_quality.run_status,
                settle_status: point_quality.settle_status,
                has_non_converged_steps: point_quality.has_non_converged_steps,
                terminal_settle_reason: point_quality.terminal_settle_reason,
                warning_count: point_quality.warning_count,
                snapshot_id,
                protocol_role: Some("adaptive".to_string()),
                segment_id: parent.point.segment_id.clone(),
                loop_id: parent.point.loop_id.clone(),
                branch_id: parent.point.branch_id.clone(),
                branch_ids: parent.point.branch_ids.clone(),
                branch_index: parent.point.branch_index,
                parent_branch_id: parent.point.branch_id.clone(),
                minor_loop_id: None,
                snapshot_resource_ref: None,
                snapshot_vector_resource_ref: None,
                snapshot_json_artifact_ref: None,
                snapshot_zarr_store_ref: None,
                snapshot_storage_format: None,
                field_vector_A_per_m: Some(field_vector_A_per_m),
                field_orientation: parent.point.field_orientation.clone(),
                measurement_axis: parent.point.measurement_axis.clone(),
                field_display_unit: Some("mT".to_string()),
                is_reversal_field: None,
                reversal_index: None,
                recoil_start_point_id: Some(parent.point.point_id),
                adaptive_inserted: Some(true),
                refinement_reason: Some(candidate.reasons.clone()),
                refinement_parent_left_point_id: Some(candidate.parent_left_point_id),
                refinement_parent_right_point_id: Some(candidate.parent_right_point_id),
                mtj_resistance_ohm: None,
                mtj_conductance_s: None,
                mtj_voltage_v: None,
                mtj_current_a: None,
                mtj_tmr: None,
                mtj_joule_power_w: None,
                mtj_breakdown_ratio: None,
                vortex_core_x_m: None,
                vortex_core_y_m: None,
                vortex_core_polarity: None,
                vortex_core_chirality: None,
                vortex_core_radius_m: None,
                vortex_core_local_energy_j: None,
                vortex_multi_core_detected: None,
            };

            candidate.status = "computed".to_string();
            artifact.candidates.push(candidate);
            artifact.points.push(point.clone());
            pass_states.push(HysteresisMajorPointState {
                point,
                magnetization,
            });
            artifact.settle_trace.extend(solve_res.trace);
            all_steps.extend(solve_res.executed_run.result.steps);
        }

        if pass_states.is_empty() {
            break;
        }
        working_states = hysteresis_states_with_adaptive_refinement(&working_states, &pass_states);
    }

    annotate_hysteresis_points_for_artifact(&mut artifact.points, stage_id);

    artifact.status = if artifact.points.is_empty() {
        "no_computed_points".to_string()
    } else {
        "computed".to_string()
    };

    Ok(HysteresisAdaptiveRefinementRun {
        artifact,
        steps: all_steps,
        status,
        execution_provenance,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_hysteresis_minor_loops(
    configured_loops: &[fullmag_ir::MinorLoopIR],
    major_states: &[HysteresisMajorPointState],
    plan: &ExecutionPlanIR,
    fem_mesh_generation_id: &Option<String>,
    problem: &ProblemIR,
    output_dir: &Path,
    u_H: [f64; 3],
    u_meas: [f64; 3],
    averaging: &HysteresisAveragingContext,
    storage: Option<&fullmag_ir::HysteresisStorageIR>,
    settle_pipeline: Option<&SettlePipelineIR>,
    until_seconds: f64,
    field_every_n: u64,
    display_selection: &(dyn Fn() -> crate::interactive::DisplaySelectionState + Send + Sync),
    interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
    stage_id: Option<&str>,
    on_step: &mut (dyn FnMut(StepUpdate) -> StepAction + Send),
    performance: &mut crate::run_performance_integration::PerformanceSession,
    backend_session: &mut HysteresisBackendSession,
) -> Result<HysteresisMinorLoopRun, RunError> {
    let mut loops = Vec::new();
    let mut all_steps = Vec::new();
    let mut status = RunStatus::Completed;
    let mut execution_provenance = crate::types::ExecutionProvenance::default();
    let mut working_states = major_states.to_vec();

    for (idx, configured) in configured_loops.iter().enumerate() {
        let Some(parent) = nearest_hysteresis_major_state(&working_states, configured.reversal_mT)
        else {
            continue;
        };
        let loop_id = format!("minor_loop_{:03}", idx + 1);
        let reversal_field_mT = configured.reversal_mT;
        let reversal_field_Apm = field_mT_to_h_apm(reversal_field_mT);
        let resolved_bias = resolve_hysteresis_bias(problem, &plan.backend_plan);
        let reversal_field_vector_A_per_m =
            hysteresis_applied_field(reversal_field_Apm, u_H, resolved_bias.bias_h_apm);
        let (reversal_magnetization, reversal_point, mut settle_trace) =
            if same_field_value(parent.point.field_value_mT, reversal_field_mT) {
                let mut point = parent.point.clone();
                point.point_id = 0;
                point.minor_loop_id = Some(loop_id.clone());
                point.parent_branch_id = parent.point.branch_id.clone();
                point.recoil_start_point_id = Some(parent.point.point_id);
                point.protocol_role = Some("minor".to_string());
                (parent.magnetization.clone(), point, Vec::new())
            } else {
                let reversal_res = run_settle_at_field_with_session(
                    &plan.backend_plan,
                    fem_mesh_generation_id,
                    problem,
                    &parent.magnetization,
                    reversal_field_vector_A_per_m,
                    Some(HysteresisProgressContext {
                        point_idx: Some(0),
                        field_m_t: reversal_field_mT,
                        point_role: "minor",
                        branch_id: parent.point.branch_id.clone(),
                    }),
                    settle_pipeline,
                    until_seconds,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    false,
                    on_step,
                    performance,
                    backend_session,
                )?;
                status = combine_run_status(status, reversal_res.executed_run.result.status);
                merge_hysteresis_execution_provenance(
                    &mut execution_provenance,
                    &reversal_res.executed_run.provenance,
                );

                let magnetization = reversal_res.executed_run.result.final_magnetization.clone();
                let point_quality = hysteresis_point_quality(
                    reversal_res.executed_run.result.status,
                    &reversal_res.trace,
                );
                let m_avg = average_hysteresis_magnetization(&magnetization, averaging);
                let m_parallel = hysteresis_project_m_parallel(m_avg, u_meas);
                let (m_oop, m_ip) = hysteresis_oop_ip_components(m_avg, hysteresis_sample_normal());
                let point_non_converged = reversal_res
                    .trace
                    .iter()
                    .any(|entry| entry.status == "non_converged");
                let snapshot_context = HysteresisSnapshotDecisionContext {
                    point_idx: 0,
                    field_value_mT: reversal_field_mT,
                    previous_field_value_mT: Some(parent.point.field_value_mT),
                    next_field_value_mT: Some(configured.return_mT),
                    m_parallel,
                    previous_m_parallel: Some(parent.point.m_parallel),
                    status: reversal_res.executed_run.result.status,
                    non_converged: point_non_converged,
                };
                let snapshot_id = if should_store_hysteresis_snapshot(storage, snapshot_context) {
                    Some(format!("hysteresis_{}_reversal_{:03}", loop_id, 1))
                } else {
                    None
                };
                if let Some(snapshot_id) = snapshot_id.as_deref() {
                    write_hysteresis_magnetization_snapshot(
                        output_dir,
                        snapshot_id,
                        0,
                        reversal_field_mT,
                        hysteresis_magnetization_grid(plan, &magnetization),
                        &magnetization,
                        &averaging.weighting,
                        averaging.weights.as_deref(),
                        storage
                            .map(|policy| policy.magnetization.as_str())
                            .unwrap_or("unspecified"),
                        HysteresisSnapshotIndexMetadata {
                            branch_id: parent.point.branch_id.as_deref(),
                            protocol_role: Some("minor"),
                        },
                    )?;
                }

                let point = HysteresisPoint {
                    point_id: 0,
                    field_value_mT: reversal_field_mT,
                    m_parallel,
                    m_oop,
                    m_ip,
                    m_avg,
                    per_layer_m_avg: compute_per_layer_m_avg(
                        &plan.backend_plan,
                        &magnetization,
                        averaging.weights.as_deref(),
                    ),
                    status: point_quality.run_status.clone(),
                    run_status: point_quality.run_status,
                    settle_status: point_quality.settle_status,
                    has_non_converged_steps: point_quality.has_non_converged_steps,
                    terminal_settle_reason: point_quality.terminal_settle_reason,
                    warning_count: point_quality.warning_count,
                    snapshot_id,
                    protocol_role: Some("minor".to_string()),
                    segment_id: Some(format!("{loop_id}_reversal")),
                    loop_id: Some(loop_id.clone()),
                    branch_id: parent.point.branch_id.clone(),
                    branch_ids: parent.point.branch_ids.clone(),
                    branch_index: parent.point.branch_index,
                    parent_branch_id: parent.point.branch_id.clone(),
                    minor_loop_id: Some(loop_id.clone()),
                    snapshot_resource_ref: None,
                    snapshot_vector_resource_ref: None,
                    snapshot_json_artifact_ref: None,
                    snapshot_zarr_store_ref: None,
                    snapshot_storage_format: None,
                    field_vector_A_per_m: Some(reversal_field_vector_A_per_m),
                    field_orientation: parent.point.field_orientation.clone(),
                    measurement_axis: parent.point.measurement_axis.clone(),
                    field_display_unit: Some("mT".to_string()),
                    is_reversal_field: Some(true),
                    reversal_index: Some(0),
                    recoil_start_point_id: Some(parent.point.point_id),
                    adaptive_inserted: None,
                    refinement_reason: None,
                    refinement_parent_left_point_id: None,
                    refinement_parent_right_point_id: None,
                    mtj_resistance_ohm: None,
                    mtj_conductance_s: None,
                    mtj_voltage_v: None,
                    mtj_current_a: None,
                    mtj_tmr: None,
                    mtj_joule_power_w: None,
                    mtj_breakdown_ratio: None,
                    vortex_core_x_m: None,
                    vortex_core_y_m: None,
                    vortex_core_polarity: None,
                    vortex_core_chirality: None,
                    vortex_core_radius_m: None,
                    vortex_core_local_energy_j: None,
                    vortex_multi_core_detected: None,
                };
                all_steps.extend(reversal_res.executed_run.result.steps);
                (magnetization, point, reversal_res.trace)
            };
        let mut target_fields_mT = configured.intermediate_fields_mT.clone();
        target_fields_mT.push(configured.return_mT);
        let mut points = vec![reversal_point];
        let mut previous_magnetization = reversal_magnetization;
        let mut previous_field_mT = reversal_field_mT;
        let mut previous_m_parallel = points[0].m_parallel;
        let mut return_magnetization = previous_magnetization.clone();

        for (target_index, target_field_mT) in target_fields_mT.iter().copied().enumerate() {
            let point_id = target_index + 1;
            let is_return_point = target_index + 1 == target_fields_mT.len();
            let target_field_Apm = field_mT_to_h_apm(target_field_mT);
            let field_vector_A_per_m =
                hysteresis_applied_field(target_field_Apm, u_H, resolved_bias.bias_h_apm);
            let solve_res = run_settle_at_field_with_session(
                &plan.backend_plan,
                fem_mesh_generation_id,
                problem,
                &previous_magnetization,
                field_vector_A_per_m,
                Some(HysteresisProgressContext {
                    point_idx: Some(point_id),
                    field_m_t: target_field_mT,
                    point_role: "minor",
                    branch_id: parent.point.branch_id.clone(),
                }),
                settle_pipeline,
                until_seconds,
                field_every_n,
                display_selection,
                interrupt_requested,
                false,
                on_step,
                performance,
                backend_session,
            )?;
            status = combine_run_status(status, solve_res.executed_run.result.status);
            merge_hysteresis_execution_provenance(
                &mut execution_provenance,
                &solve_res.executed_run.provenance,
            );

            let magnetization = solve_res.executed_run.result.final_magnetization.clone();
            let point_quality =
                hysteresis_point_quality(solve_res.executed_run.result.status, &solve_res.trace);
            let m_avg = average_hysteresis_magnetization(&magnetization, averaging);
            let m_parallel = hysteresis_project_m_parallel(m_avg, u_meas);
            let (m_oop, m_ip) = hysteresis_oop_ip_components(m_avg, hysteresis_sample_normal());
            let point_non_converged = solve_res
                .trace
                .iter()
                .any(|entry| entry.status == "non_converged");
            let snapshot_context = HysteresisSnapshotDecisionContext {
                point_idx: point_id,
                field_value_mT: target_field_mT,
                previous_field_value_mT: Some(previous_field_mT),
                next_field_value_mT: target_fields_mT.get(target_index + 1).copied(),
                m_parallel,
                previous_m_parallel: Some(previous_m_parallel),
                status: solve_res.executed_run.result.status,
                non_converged: point_non_converged,
            };
            let snapshot_id = if should_store_hysteresis_snapshot(storage, snapshot_context) {
                if is_return_point {
                    Some(format!("hysteresis_{}_return_{:03}", loop_id, point_id))
                } else {
                    Some(format!(
                        "hysteresis_{}_intermediate_{:03}",
                        loop_id, point_id
                    ))
                }
            } else {
                None
            };
            if let Some(snapshot_id) = snapshot_id.as_deref() {
                write_hysteresis_magnetization_snapshot(
                    output_dir,
                    snapshot_id,
                    point_id,
                    target_field_mT,
                    hysteresis_magnetization_grid(plan, &magnetization),
                    &magnetization,
                    &averaging.weighting,
                    averaging.weights.as_deref(),
                    storage
                        .map(|policy| policy.magnetization.as_str())
                        .unwrap_or("unspecified"),
                    HysteresisSnapshotIndexMetadata {
                        branch_id: parent.point.branch_id.as_deref(),
                        protocol_role: Some("minor"),
                    },
                )?;
            }

            let point = HysteresisPoint {
                point_id,
                field_value_mT: target_field_mT,
                m_parallel,
                m_oop,
                m_ip,
                m_avg,
                per_layer_m_avg: compute_per_layer_m_avg(
                    &plan.backend_plan,
                    &magnetization,
                    averaging.weights.as_deref(),
                ),
                status: point_quality.run_status.clone(),
                run_status: point_quality.run_status,
                settle_status: point_quality.settle_status,
                has_non_converged_steps: point_quality.has_non_converged_steps,
                terminal_settle_reason: point_quality.terminal_settle_reason,
                warning_count: point_quality.warning_count,
                snapshot_id,
                protocol_role: Some("minor".to_string()),
                segment_id: Some(format!("{loop_id}_return")),
                loop_id: Some(loop_id.clone()),
                branch_id: parent.point.branch_id.clone(),
                branch_ids: parent.point.branch_ids.clone(),
                branch_index: parent.point.branch_index,
                parent_branch_id: parent.point.branch_id.clone(),
                minor_loop_id: Some(loop_id.clone()),
                snapshot_resource_ref: None,
                snapshot_vector_resource_ref: None,
                snapshot_json_artifact_ref: None,
                snapshot_zarr_store_ref: None,
                snapshot_storage_format: None,
                field_vector_A_per_m: Some(field_vector_A_per_m),
                field_orientation: parent.point.field_orientation.clone(),
                measurement_axis: parent.point.measurement_axis.clone(),
                field_display_unit: Some("mT".to_string()),
                is_reversal_field: None,
                reversal_index: None,
                recoil_start_point_id: Some(parent.point.point_id),
                adaptive_inserted: None,
                refinement_reason: None,
                refinement_parent_left_point_id: None,
                refinement_parent_right_point_id: None,
                mtj_resistance_ohm: None,
                mtj_conductance_s: None,
                mtj_voltage_v: None,
                mtj_current_a: None,
                mtj_tmr: None,
                mtj_joule_power_w: None,
                mtj_breakdown_ratio: None,
                vortex_core_x_m: None,
                vortex_core_y_m: None,
                vortex_core_polarity: None,
                vortex_core_chirality: None,
                vortex_core_radius_m: None,
                vortex_core_local_energy_j: None,
                vortex_multi_core_detected: None,
            };

            all_steps.extend(solve_res.executed_run.result.steps);
            settle_trace.extend(solve_res.trace);
            previous_magnetization = magnetization.clone();
            previous_field_mT = target_field_mT;
            previous_m_parallel = m_parallel;
            if is_return_point {
                return_magnetization = magnetization;
            }
            points.push(point);
        }

        annotate_hysteresis_points_for_artifact(&mut points, stage_id);
        let return_point = points
            .last()
            .cloned()
            .expect("minor loop must contain a return point");
        let closure_status = if configured.continuation_policy == "replace_parent" {
            "replaced_parent"
        } else {
            "returned"
        };
        let loop_artifact = HysteresisMinorLoop {
            loop_id,
            reversal_field_mT,
            return_field_mT: configured.return_mT,
            parent_branch_id: parent.point.branch_id.clone(),
            reversal_point_id: Some(0),
            return_point_id: Some(return_point.point_id),
            policy: Some(configured.continuation_policy.clone()),
            closure_status: Some(closure_status.to_string()),
            closure_error_m_parallel: minor_loop_closure_error_m_parallel(&points),
            recoil_susceptibility: minor_loop_recoil_susceptibility(&points),
            minor_loop_area: minor_loop_area_m_parallel(&points),
            settle_trace,
            points,
        };

        if configured.continuation_policy == "replace_parent" {
            replace_hysteresis_parent_state(
                &mut working_states,
                return_point,
                return_magnetization,
            );
        }
        loops.push(loop_artifact);
    }

    Ok(HysteresisMinorLoopRun {
        loops,
        steps: all_steps,
        status,
        execution_provenance,
    })
}

fn replace_hysteresis_parent_state(
    states: &mut Vec<HysteresisMajorPointState>,
    point: HysteresisPoint,
    magnetization: Vec<[f64; 3]>,
) {
    let replacement = HysteresisMajorPointState {
        point,
        magnetization,
    };
    if let Some(existing) = states.iter_mut().find(|state| {
        same_field_value(state.point.field_value_mT, replacement.point.field_value_mT)
    }) {
        *existing = replacement;
    } else {
        states.push(replacement);
    }
}

fn nearest_hysteresis_major_state<'a>(
    states: &'a [HysteresisMajorPointState],
    field_mT: f64,
) -> Option<&'a HysteresisMajorPointState> {
    states.iter().min_by(|left, right| {
        let left_delta = (left.point.field_value_mT - field_mT).abs();
        let right_delta = (right.point.field_value_mT - field_mT).abs();
        left_delta.total_cmp(&right_delta)
    })
}

fn enrich_hysteresis_minor_loop(
    loop_id: String,
    reversal_field_mT: f64,
    return_field_mT: f64,
    mut selected_points: Vec<HysteresisPoint>,
    stage_points: &[HysteresisPoint],
    stage_id: Option<&str>,
) -> HysteresisMinorLoop {
    annotate_hysteresis_points_for_artifact(&mut selected_points, stage_id);

    let reversal_point_id = selected_points.first().map(|point| point.point_id);
    let return_point_id = selected_points.last().map(|point| point.point_id);
    let parent_branch_id = reversal_point_id
        .and_then(|point_id| {
            stage_points
                .iter()
                .find(|point| point.point_id == point_id)
                .and_then(|point| point.branch_id.clone())
        })
        .or_else(|| {
            selected_points
                .first()
                .and_then(|point| point.branch_id.clone())
        });

    for point in &mut selected_points {
        point.minor_loop_id = Some(loop_id.clone());
        point.protocol_role = Some("minor".to_string());
    }

    HysteresisMinorLoop {
        loop_id,
        reversal_field_mT,
        return_field_mT,
        parent_branch_id,
        reversal_point_id,
        return_point_id,
        policy: Some("derived_from_major_loop_window".to_string()),
        closure_status: selected_points.last().map(|point| {
            if same_field_value(point.field_value_mT, return_field_mT) {
                "returned"
            } else {
                "open"
            }
            .to_string()
        }),
        closure_error_m_parallel: minor_loop_closure_error_m_parallel(&selected_points),
        recoil_susceptibility: minor_loop_recoil_susceptibility(&selected_points),
        minor_loop_area: minor_loop_area_m_parallel(&selected_points),
        settle_trace: Vec::new(),
        points: selected_points,
    }
}

fn minor_loop_closure_error_m_parallel(points: &[HysteresisPoint]) -> Option<f64> {
    let first = points.first()?;
    let last = points.last()?;
    Some((last.m_parallel - first.m_parallel).abs())
}

fn minor_loop_recoil_susceptibility(points: &[HysteresisPoint]) -> Option<f64> {
    let first = points.first()?;
    let second = points.get(1)?;
    let field_delta = second.field_value_mT - first.field_value_mT;
    if field_delta.abs() <= 1e-15 {
        return None;
    }
    Some((second.m_parallel - first.m_parallel) / field_delta)
}

fn minor_loop_area_m_parallel(points: &[HysteresisPoint]) -> Option<f64> {
    if points.len() < 2 {
        return None;
    }

    let area = points
        .windows(2)
        .map(|window| {
            0.5 * (window[0].m_parallel + window[1].m_parallel)
                * (window[1].field_value_mT - window[0].field_value_mT)
        })
        .sum::<f64>()
        .abs();
    Some(area)
}

fn select_minor_loop_points(
    points: &[HysteresisPoint],
    reversal_mT: f64,
    return_mT: f64,
) -> Vec<HysteresisPoint> {
    if points.is_empty() {
        return Vec::new();
    }

    let mut best: Option<(usize, usize, f64)> = None;
    for start in 0..points.len() {
        for end in start..points.len() {
            let score = (points[start].field_value_mT - reversal_mT).abs()
                + (points[end].field_value_mT - return_mT).abs();
            if best.is_none_or(|(_, _, best_score)| score < best_score) {
                best = Some((start, end, score));
            }
        }
    }

    let Some((start, end, _)) = best else {
        return Vec::new();
    };
    points[start..=end].to_vec()
}

pub fn calculate_metrics(
    points: &[HysteresisPoint],
    initial_protocol: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    preparation_field_mT: Option<f64>,
) -> HysteresisMetrics {
    calculate_metrics_with_weighting(
        points,
        initial_protocol,
        saturation,
        preparation_field_mT,
        "uniform_sample_average",
    )
}

fn extract_major_loop_slice_indices(points: &[HysteresisPoint]) -> Vec<usize> {
    let explicit_has_virgin = points.iter().any(is_virgin_hysteresis_point);
    if explicit_has_virgin {
        return points
            .iter()
            .enumerate()
            .filter(|(_, pt)| !is_virgin_hysteresis_point(pt) && !is_minor_hysteresis_point(pt))
            .map(|(idx, _)| idx)
            .collect();
    }
    let non_minor: Vec<usize> = points
        .iter()
        .enumerate()
        .filter(|(_, pt)| !is_minor_hysteresis_point(pt))
        .map(|(idx, _)| idx)
        .collect();
    let fields: Vec<f64> = non_minor.iter().map(|&i| points[i].field_value_mT).collect();
    let segments = infer_hysteresis_field_value_branch_segments(&fields);
    if is_inferred_virgin_then_major_field_segments(&fields, &segments) {
        let virgin_end = segments[0].3;
        return non_minor[virgin_end..].to_vec();
    }
    non_minor
}

fn calculate_metrics_with_weighting(
    points: &[HysteresisPoint],
    initial_protocol: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    preparation_field_mT: Option<f64>,
    magnetization_average_weighting: &str,
) -> HysteresisMetrics {
    calculate_metrics_with_saturation_result(
        points,
        initial_protocol,
        saturation,
        preparation_field_mT,
        magnetization_average_weighting,
        None,
    )
}

fn calculate_metrics_with_saturation_result(
    points: &[HysteresisPoint],
    initial_protocol: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    preparation_field_mT: Option<f64>,
    magnetization_average_weighting: &str,
    saturation_result: Option<&HysteresisSaturationResult>,
) -> HysteresisMetrics {
    let major_indices = extract_major_loop_slice_indices(points);
    let major_points: Vec<HysteresisPoint> = major_indices
        .iter()
        .map(|&idx| points[idx].clone())
        .collect();

    let mut H_c_plus = None;
    let mut H_c_minus = None;
    let mut M_r_plus = None;
    let mut M_r_minus = None;
    let mut loop_area = 0.0;

    for i in 1..major_points.len() {
        let p0 = &major_points[i - 1];
        let p1 = &major_points[i];

        loop_area +=
            0.5 * (p0.m_parallel + p1.m_parallel) * (p1.field_value_mT - p0.field_value_mT);

        if p0.m_parallel * p1.m_parallel <= 0.0 && (p1.m_parallel - p0.m_parallel).abs() > 1e-15 {
            let t = (0.0 - p0.m_parallel) / (p1.m_parallel - p0.m_parallel);
            let H_cross = p0.field_value_mT + t * (p1.field_value_mT - p0.field_value_mT);
            if p1.field_value_mT > p0.field_value_mT {
                H_c_plus = Some(H_cross);
            } else {
                H_c_minus = Some(H_cross);
            }
        }

        if p0.field_value_mT * p1.field_value_mT <= 0.0
            && (p1.field_value_mT - p0.field_value_mT).abs() > 1e-15
        {
            let t = (0.0 - p0.field_value_mT) / (p1.field_value_mT - p0.field_value_mT);
            let M_rem = p0.m_parallel + t * (p1.m_parallel - p0.m_parallel);
            if p1.field_value_mT < p0.field_value_mT {
                // Descending from +H_max passes H = 0 at upper remanence M_r+
                M_r_plus = Some(M_rem);
            } else {
                // Ascending from -H_max passes H = 0 at lower remanence M_r-
                M_r_minus = Some(M_rem);
            }
        }
    }

    let H_c = match (H_c_plus, H_c_minus) {
        (Some(hp), Some(hm)) => Some((hp - hm) / 2.0),
        _ => None,
    };

    let H_eb = match (H_c_plus, H_c_minus) {
        (Some(hp), Some(hm)) => Some((hp + hm) / 2.0),
        _ => None,
    };

    let eval_points = if major_points.len() >= 2 {
        major_points.as_slice()
    } else {
        points
    };
    let (max_differential_susceptibility, switching_field_candidates) =
        hysteresis_differential_susceptibility(eval_points);
    let convergence_quality_summary = hysteresis_convergence_quality_summary(points);
    let loop_closure_summary = hysteresis_loop_closure_summary(major_points.as_slice());
    if loop_closure_summary.status != "closed" {
        loop_area = 0.0;
    } else {
        loop_area = loop_area.abs();
    }
    let (saturation_status, resolved_preparation_field_mT) = match saturation_result {
        Some(result) => (result.status.clone(), result.preparation_field_mT),
        None => (
            hysteresis_saturation_status(initial_protocol, saturation, preparation_field_mT),
            preparation_field_mT,
        ),
    };
    let warnings = hysteresis_metric_warnings(
        eval_points,
        H_c_plus,
        H_c_minus,
        M_r_plus,
        M_r_minus,
        &saturation_status,
        &convergence_quality_summary,
        &loop_closure_summary,
    );
    let metric_statuses = hysteresis_metric_statuses(
        H_c_plus,
        H_c_minus,
        H_c,
        H_eb,
        M_r_plus,
        M_r_minus,
        if major_points.len() >= 2 {
            Some(loop_area)
        } else {
            None
        },
        max_differential_susceptibility,
        &saturation_status,
        &convergence_quality_summary,
        &loop_closure_summary,
    );

    HysteresisMetrics {
        H_c_plus,
        H_c_minus,
        H_c,
        H_eb,
        M_r_plus,
        M_r_minus,
        loop_area,
        magnetization_average_weighting: magnetization_average_weighting.to_string(),
        saturation_status,
        saturation_preparation_field_mT: resolved_preparation_field_mT,
        metric_statuses,
        loop_closure_summary,
        max_differential_susceptibility,
        switching_field_candidates,
        warnings,
        convergence_quality_summary,
        electrical_metrics: None,
        bias_field_mT: None,
        bias_field_source: None,
        auto_field_resolution: None,
    }
}

fn hysteresis_metric_statuses(
    H_c_plus: Option<f64>,
    H_c_minus: Option<f64>,
    H_c: Option<f64>,
    H_eb: Option<f64>,
    M_r_plus: Option<f64>,
    M_r_minus: Option<f64>,
    loop_area: Option<f64>,
    max_differential_susceptibility: Option<f64>,
    saturation_status: &str,
    convergence: &HysteresisConvergenceQualitySummary,
    loop_closure: &HysteresisLoopClosureSummary,
) -> BTreeMap<String, HysteresisMetricStatus> {
    let interpretive_warning =
        saturation_status != "saturated" && saturation_status != "not_requested";
    let convergence_warning = convergence.status == "warning";
    let mut statuses = BTreeMap::new();
    insert_metric_status(
        &mut statuses,
        "H_c_plus",
        H_c_plus,
        "positive coercive crossing",
        interpretive_warning,
        convergence_warning,
    );
    insert_metric_status(
        &mut statuses,
        "H_c_minus",
        H_c_minus,
        "negative coercive crossing",
        interpretive_warning,
        convergence_warning,
    );
    insert_metric_status(
        &mut statuses,
        "H_c",
        H_c,
        "both coercive crossings",
        interpretive_warning,
        convergence_warning,
    );
    insert_metric_status(
        &mut statuses,
        "H_eb",
        H_eb,
        "both coercive crossings",
        interpretive_warning,
        convergence_warning,
    );
    insert_metric_status(
        &mut statuses,
        "M_r_plus",
        M_r_plus,
        "positive branch zero-field interpolation",
        interpretive_warning,
        convergence_warning,
    );
    insert_metric_status(
        &mut statuses,
        "M_r_minus",
        M_r_minus,
        "negative branch zero-field interpolation",
        interpretive_warning,
        convergence_warning,
    );
    insert_loop_area_metric_status(&mut statuses, loop_area, convergence_warning, loop_closure);
    insert_metric_status(
        &mut statuses,
        "max_differential_susceptibility",
        max_differential_susceptibility,
        "at least one finite field interval",
        false,
        convergence_warning,
    );
    statuses
}

fn hysteresis_loop_closure_summary(points: &[HysteresisPoint]) -> HysteresisLoopClosureSummary {
    let Some(first) = points.first() else {
        return HysteresisLoopClosureSummary {
            status: "unavailable".to_string(),
            field_gap_mT: 0.0,
            m_parallel_gap: 0.0,
            reason: "Loop closure requires at least two settled points.".to_string(),
        };
    };
    let Some(last) = points.last() else {
        return HysteresisLoopClosureSummary {
            status: "unavailable".to_string(),
            field_gap_mT: 0.0,
            m_parallel_gap: 0.0,
            reason: "Loop closure requires at least two settled points.".to_string(),
        };
    };
    if points.len() < 2 {
        return HysteresisLoopClosureSummary {
            status: "unavailable".to_string(),
            field_gap_mT: 0.0,
            m_parallel_gap: 0.0,
            reason: "Loop closure requires at least two settled points.".to_string(),
        };
    }
    let field_gap_mT = last.field_value_mT - first.field_value_mT;
    let m_parallel_gap = last.m_parallel - first.m_parallel;
    let field_returned = field_gap_mT.abs() <= 1.0e-9;
    let magnetization_returned = m_parallel_gap.abs() <= 5.0e-2;
    let (status, reason) = if field_returned && magnetization_returned {
        (
            "closed",
            "First and last points return to the same field with small m_parallel closure error.",
        )
    } else if field_returned {
        (
            "open",
            "First and last points return to the same field, but m_parallel closure error remains large.",
        )
    } else {
        (
            "open",
            "First and last points do not return to the same applied field.",
        )
    };
    HysteresisLoopClosureSummary {
        status: status.to_string(),
        field_gap_mT,
        m_parallel_gap,
        reason: reason.to_string(),
    }
}

fn insert_loop_area_metric_status(
    statuses: &mut BTreeMap<String, HysteresisMetricStatus>,
    value: Option<f64>,
    convergence_warning: bool,
    loop_closure: &HysteresisLoopClosureSummary,
) {
    let finite = value.is_some_and(f64::is_finite);
    let (status, reason) = if !finite {
        (
            "unavailable",
            "Metric requires at least two settled points, which are unavailable in this loop."
                .to_string(),
        )
    } else if convergence_warning {
        (
            "warning",
            "Metric value exists, but one or more field points have convergence warnings."
                .to_string(),
        )
    } else if loop_closure.status != "closed" {
        (
            "warning",
            format!(
                "Metric value exists, but loop closure is '{}': {}",
                loop_closure.status, loop_closure.reason
            ),
        )
    } else {
        ("available", "Metric value is available.".to_string())
    };
    statuses.insert(
        "loop_area".to_string(),
        HysteresisMetricStatus {
            status: status.to_string(),
            reason,
        },
    );
}

fn insert_metric_status(
    statuses: &mut BTreeMap<String, HysteresisMetricStatus>,
    metric_id: &str,
    value: Option<f64>,
    requirement: &str,
    interpretive_warning: bool,
    convergence_warning: bool,
) {
    let finite = value.is_some_and(f64::is_finite);
    let (status, reason) = if !finite {
        (
            "unavailable",
            format!("Metric requires {requirement}, which is unavailable in this loop."),
        )
    } else if convergence_warning {
        (
            "warning",
            "Metric value exists, but one or more field points have convergence warnings."
                .to_string(),
        )
    } else if interpretive_warning {
        (
            "warning",
            "Metric value exists, but saturation was not verified for this loop.".to_string(),
        )
    } else {
        ("available", "Metric value is available.".to_string())
    };
    statuses.insert(
        metric_id.to_string(),
        HysteresisMetricStatus {
            status: status.to_string(),
            reason,
        },
    );
}

fn hysteresis_differential_susceptibility(
    points: &[HysteresisPoint],
) -> (Option<f64>, Vec<HysteresisSwitchingFieldCandidate>) {
    let mut candidates = Vec::new();
    let mut max_abs = None::<f64>;
    for pair in points.windows(2) {
        let p0 = &pair[0];
        let p1 = &pair[1];
        let d_h = p1.field_value_mT - p0.field_value_mT;
        if !d_h.is_finite() || d_h.abs() <= 1.0e-15 {
            continue;
        }
        let susceptibility = (p1.m_parallel - p0.m_parallel) / d_h;
        if !susceptibility.is_finite() {
            continue;
        }
        let abs_susceptibility = susceptibility.abs();
        max_abs = Some(max_abs.map_or(abs_susceptibility, |current| {
            current.max(abs_susceptibility)
        }));
        candidates.push(HysteresisSwitchingFieldCandidate {
            field_value_mT: 0.5 * (p0.field_value_mT + p1.field_value_mT),
            susceptibility_per_mT: susceptibility,
            point_id_before: p0.point_id,
            point_id_after: p1.point_id,
            branch_id: p0.branch_id.clone().or_else(|| p1.branch_id.clone()),
        });
    }
    candidates.sort_by(|a, b| {
        b.susceptibility_per_mT
            .abs()
            .partial_cmp(&a.susceptibility_per_mT.abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates.truncate(5);
    (max_abs, candidates)
}

fn hysteresis_convergence_quality_summary(
    points: &[HysteresisPoint],
) -> HysteresisConvergenceQualitySummary {
    let total_points = points.len();
    let is_warning = |point: &HysteresisPoint| {
        point.warning_count > 0 || point.status.eq_ignore_ascii_case("warning")
    };
    let is_non_converged = |point: &HysteresisPoint| {
        point.has_non_converged_steps
            || point.settle_status.eq_ignore_ascii_case("failed")
            || point.run_status.eq_ignore_ascii_case("failed")
    };
    let warning_points = points.iter().filter(|point| is_warning(point)).count();
    let non_converged_points = points
        .iter()
        .filter(|point| is_non_converged(point))
        .count();
    let converged_points = points
        .iter()
        .filter(|point| !is_warning(point) && !is_non_converged(point))
        .count();
    let status = if total_points == 0 {
        "empty"
    } else if non_converged_points > 0 {
        "warning"
    } else if warning_points > 0 {
        "warning"
    } else {
        "converged"
    }
    .to_string();
    HysteresisConvergenceQualitySummary {
        status,
        total_points,
        converged_points,
        warning_points,
        non_converged_points,
    }
}

fn hysteresis_metric_warnings(
    points: &[HysteresisPoint],
    H_c_plus: Option<f64>,
    H_c_minus: Option<f64>,
    M_r_plus: Option<f64>,
    M_r_minus: Option<f64>,
    saturation_status: &str,
    convergence: &HysteresisConvergenceQualitySummary,
    loop_closure: &HysteresisLoopClosureSummary,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if points.len() < 3 {
        warnings.push(
            "At least three settled field points are recommended for hysteresis metrics."
                .to_string(),
        );
    }
    if H_c_plus.is_none() {
        warnings.push("Positive coercive crossing is unavailable.".to_string());
    }
    if H_c_minus.is_none() {
        warnings.push("Negative coercive crossing is unavailable.".to_string());
    }
    if M_r_plus.is_none() {
        warnings.push("Positive-branch remanence interpolation is unavailable.".to_string());
    }
    if M_r_minus.is_none() {
        warnings.push("Negative-branch remanence interpolation is unavailable.".to_string());
    }
    if saturation_status != "saturated" && saturation_status != "not_requested" {
        warnings.push(format!(
            "Saturation status is '{saturation_status}', so coercivity and remanence interpretation is limited."
        ));
    }
    if convergence.non_converged_points > 0 {
        warnings.push(format!(
            "{} field point(s) include non-converged settle steps.",
            convergence.non_converged_points
        ));
    } else if convergence.warning_points > 0 {
        warnings.push(format!(
            "{} field point(s) include settle warnings.",
            convergence.warning_points
        ));
    }
    if loop_closure.status != "closed" {
        warnings.push(format!(
            "Loop area is reported with '{}' closure status: {}",
            loop_closure.status, loop_closure.reason
        ));
    }
    warnings
}

fn hysteresis_saturation_status(
    initial_protocol: &str,
    saturation: Option<&fullmag_ir::SaturationProbeIR>,
    preparation_field_mT: Option<f64>,
) -> String {
    match initial_protocol {
        "positive_saturation" | "negative_saturation" => {
            if preparation_field_mT.is_none() {
                "not_evaluated".to_string()
            } else if saturation.is_some() {
                "preparation_applied_unverified".to_string()
            } else {
                "preparation_from_schedule_unverified".to_string()
            }
        }
        _ => "not_requested".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn performance_observes_each_numerical_settle_but_not_hysteresis_progress() {
        let mut problem = minimal_fdm_hysteresis_problem();
        let step = SettleStepIR::DynamicsSettle {
            method: "heun_dynamics_settle".into(), damping: 1.0, max_steps: 2,
            applies_to: None, stop_criteria: None, timestep_s: None,
            max_pseudotime_s: None, max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".into(),
            retry_timestep_scale: None, retry_max_attempts: None,
        };
        if let StudyIR::Hysteresis { field_values_mT, settle_pipeline, .. } = &mut problem.study {
            *field_values_mT = Some(vec![100.0, 90.0]);
            *settle_pipeline = Some(SettlePipelineIR::Sequence { steps: vec![step.clone(), step] });
        }
        let plan = fullmag_plan::plan(&problem).unwrap();
        let output = tempfile::tempdir().unwrap();
        let display = || crate::interactive::DisplaySelectionState::default();
        // Simulate a public callback adapter acquiring first. It must defer
        // ownership; its progress/summary observations must remain inert.
        let mut outer = crate::run_performance_integration::start(
            &problem, &plan, output.path(), "live_callback");
        let mut public_callbacks = 0;
        let mut summaries = 0;
        let mut on_step = |update: StepUpdate| {
            public_callbacks += 1;
            if update.hysteresis_settle_step_index.is_none() { summaries += 1; }
            outer.observe(&update.stats);
            StepAction::Continue
        };
        run_planned_hysteresis_with_live_preview(
            &problem, &plan, None, 0.0, output.path(), u64::MAX,
            &display, None, false, None, &mut on_step,
        ).unwrap();
        assert_eq!(summaries, 2, "public point summaries remain unchanged");
        assert!(public_callbacks > 8, "UI progress still reaches the consumer");
        let summary: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output.path().join("performance/summary.json")).unwrap()).unwrap();
        assert_eq!(summary["coverage"]["unique_step_callback_records"], 8);
        assert_eq!(summary["coverage"]["last_step_index"], 8);
        assert_eq!(summary["coverage"]["out_of_order_step_callbacks_skipped"], 0);
        assert_eq!(summary["coverage"]["first_step_index"], 1);
        assert_eq!(summary["coverage"]["missing_step_indices_not_synthesized"], 0);
    }

    #[test]
    fn hysteresis_settle_step_method_selects_runtime_algorithm() {
        let relax_ncg = SettleStepIR::Relax {
            method: "nonlinear_cg".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 100,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        assert_eq!(
            settle_step_relaxation_control(&relax_ncg)
                .expect("nonlinear_cg relax step should map")
                .algorithm,
            RelaxationAlgorithmIR::NonlinearCg
        );

        let minimize_tpi = SettleStepIR::Minimize {
            method: "tangent_plane_implicit".to_string(),
            torque_tolerance: 1e-5,
            energy_tolerance: 1e-20,
            max_steps: 100,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        assert_eq!(
            settle_step_relaxation_control(&minimize_tpi)
                .expect("tangent_plane_implicit minimize step should map")
                .algorithm,
            RelaxationAlgorithmIR::TangentPlaneImplicit
        );

        let dynamics = SettleStepIR::DynamicsSettle {
            method: "heun_dynamics_settle".to_string(),
            damping: 1.0,
            max_steps: 100,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        assert_eq!(
            settle_step_relaxation_control(&dynamics)
                .expect("heun dynamics settle should map")
                .algorithm,
            RelaxationAlgorithmIR::LlgOverdamped
        );
    }

    #[test]
    fn hysteresis_settle_step_method_rejects_unknown_runtime_algorithm() {
        let step = SettleStepIR::Minimize {
            method: "unknown_method".to_string(),
            torque_tolerance: 1e-5,
            energy_tolerance: 1e-20,
            max_steps: 100,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        let error = settle_step_relaxation_control(&step)
            .expect_err("unknown settle method should fail explicitly");
        assert_eq!(
            error.message,
            "unsupported hysteresis minimize method 'unknown_method'"
        );
    }

    fn minimal_fdm_hysteresis_problem() -> ProblemIR {
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.entrypoint_kind = "flat_hysteresis".to_string();
        problem.geometry = fullmag_ir::GeometryIR {
            entries: vec![fullmag_ir::GeometryEntryIR::Box {
                name: "cell".to_string(),
                size: [2e-9, 2e-9, 2e-9],
            }],
        };
        problem.regions = vec![fullmag_ir::RegionIR {
            name: "cell".to_string(),
            geometry: "cell".to_string(),
        }];
        problem.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("cell".to_string()),
            name: "cell".to_string(),
            region: "cell".to_string(),
            material: "Py".to_string(),
            absorbing_boundary: None,
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
        }];
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [2e-9, 2e-9, 2e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        problem.study = StudyIR::Hysteresis {
            field_min_mT: Some(100.0),
            field_max_mT: Some(100.0),
            field_step_mT: Some(100.0),
            field_values_mT: Some(vec![100.0]),
            field_unit_provenance: None,
            direction: None,
            orientation: Some(FieldOrientationIR::Preset {
                preset_name: "oop_positive".to_string(),
            }),
            measurement_axis: MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "as_authored".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "major_loop".to_string(),
            settle_pipeline: Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-3,
                    max_steps: 4,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            }),
            storage: Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "none".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            }),
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            auto_field_schedule: None,
            minor_loops: None,
            record_electrical: false,
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT: None,
            dynamics: None,
            supervisor: None,
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![fullmag_ir::OutputIR::Scalar {
                    name: "mz".to_string(),
                    every_seconds: 1.0e-13,
                }],
            },
        };
        problem
    }

    fn exact_torque_hysteresis_problem() -> ProblemIR {
        let mut problem = minimal_fdm_hysteresis_problem();
        problem.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::ZhangLi {
            schema_version: Some("zhang_li_torque.v1".to_string()),
            id: Some("torque:cell".to_string()),
            target: Some(fullmag_ir::RegionRefIR {
                object_id: "cell".to_string(),
                region_id: None,
            }),
            formula_version: "zhang_li.mumax3.v1".to_string(),
            operator_version: Some("zl_mumax3_central_v1".to_string()),
            current_density: Some([1.0e12, 0.0, 0.0]),
            current_source: None,
            degree: 1.0,
            beta: 0.05,
            lande_g: Some(2.0),
        }];
        let torque_payload = serde_json::to_value(&problem.spin_torque_modules[0])
            .expect("serialize canonical torque payload");
        problem.physics_graph = Some(serde_json::json!({
            "schema_version": "physics_graph.v1",
            "scene_revision": 49,
            "modules": [{
                "id": "torque:cell",
                "kind": "spin_torque",
                "applies_to": [{"kind": "object", "object_id": "cell"}],
                "solve_domain": [{"object_id": "cell"}],
                "depends_on": [],
                "activation": "active",
                "authored_state": "authored",
                "capability": "reference_executable",
                "source_path": "/spin_torque_modules/0",
                "family_payload": torque_payload
            }],
            "edges": []
        }));
        problem
    }

    fn exact_energy_and_torque_direct_relax_hysteresis_problem() -> ProblemIR {
        let mut problem = exact_torque_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "study_pipeline".to_string(),
            serde_json::json!({
                "version": "study_pipeline.v1",
                "nodes": [{"id": "flat_hysteresis", "enabled": true}]
            }),
        );
        problem.problem_meta.runtime_metadata.insert(
            "active_stage_id".to_string(),
            serde_json::json!("flat_hysteresis"),
        );
        problem.field_drives = vec![fullmag_ir::RegionalFieldDriveIR {
            id: "drive:global".to_string(),
            name: "Global transverse field".to_string(),
            kind: fullmag_ir::FieldDriveKindIR::Regional,
            enabled: true,
            target: fullmag_ir::FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
            waveform: fullmag_ir::TimeDependenceIR::Constant,
            time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
            activation: fullmag_ir::DriveActivationIR::StageIds {
                stage_ids: vec!["flat_hysteresis".to_string()],
            },
            migration: None,
        }];
        if let StudyIR::Hysteresis {
            settle_pipeline: Some(SettlePipelineIR::Sequence { steps }),
            ..
        } = &mut problem.study
        {
            let SettleStepIR::Relax { method, .. } = &mut steps[0] else {
                panic!("exact hysteresis fixture must use Relax")
            };
            *method = "projected_gradient_bb".to_string();
        } else {
            panic!("exact hysteresis fixture must have a settle sequence")
        }
        let torque_payload = serde_json::to_value(&problem.spin_torque_modules[0])
            .expect("serialize canonical torque payload");
        problem.physics_graph = Some(serde_json::json!({
            "schema_version": "physics_graph.v1",
            "scene_revision": 51,
            "modules": [
                {
                    "id": "torque:cell",
                    "kind": "spin_torque",
                    "applies_to": [{"kind": "object", "object_id": "cell"}],
                    "solve_domain": [{"object_id": "cell"}],
                    "depends_on": [],
                    "activation": "active",
                    "authored_state": "authored",
                    "capability": "reference_executable",
                    "source_path": "/spin_torque_modules/0",
                    "family_payload": torque_payload
                },
                {
                    "id": "drive:global",
                    "kind": "regional_field_drive",
                    "applies_to": [{"kind": "global"}],
                    "solve_domain": [{"kind": "global"}],
                    "depends_on": [],
                    "activation": "active",
                    "authored_state": "authored",
                    "capability": "reference_executable",
                    "source_path": "/field_drives/0",
                    "family_payload": {"kind": "regional"}
                }
            ],
            "edges": []
        }));
        problem
    }

    fn test_hysteresis_point(
        point_id: usize,
        field_value_mT: f64,
        m_parallel: f64,
        snapshot_id: Option<&str>,
    ) -> HysteresisPoint {
        HysteresisPoint {
            point_id,
            field_value_mT,
            m_parallel,
            m_oop: m_parallel,
            m_ip: 0.0,
            m_avg: [0.0, 0.0, m_parallel],
            per_layer_m_avg: None,
            status: "Completed".to_string(),
            run_status: "Completed".to_string(),
            settle_status: "converged".to_string(),
            has_non_converged_steps: false,
            terminal_settle_reason: Some("converged".to_string()),
            warning_count: 0,
            snapshot_id: snapshot_id.map(str::to_string),
            protocol_role: None,
            segment_id: None,
            loop_id: None,
            branch_id: None,
            branch_ids: None,
            branch_index: None,
            parent_branch_id: None,
            minor_loop_id: None,
            snapshot_resource_ref: None,
            snapshot_vector_resource_ref: None,
            snapshot_json_artifact_ref: None,
            snapshot_zarr_store_ref: None,
            snapshot_storage_format: None,
            field_vector_A_per_m: None,
            field_orientation: None,
            measurement_axis: None,
            field_display_unit: None,
            is_reversal_field: None,
            reversal_index: None,
            recoil_start_point_id: None,
            adaptive_inserted: None,
            refinement_reason: None,
            refinement_parent_left_point_id: None,
            refinement_parent_right_point_id: None,
            mtj_resistance_ohm: None,
            mtj_conductance_s: None,
            mtj_voltage_v: None,
            mtj_current_a: None,
            mtj_tmr: None,
            mtj_joule_power_w: None,
            mtj_breakdown_ratio: None,
            vortex_core_x_m: None,
            vortex_core_y_m: None,
            vortex_core_polarity: None,
            vortex_core_chirality: None,
            vortex_core_radius_m: None,
            vortex_core_local_energy_j: None,
            vortex_multi_core_detected: None,
        }
    }

    fn assert_axis_close(actual: [f64; 3], expected: [f64; 3]) {
        for i in 0..3 {
            assert!(
                (actual[i] - expected[i]).abs() < 1.0e-12,
                "axis component {i} mismatch: actual={actual:?} expected={expected:?}"
            );
        }
    }

    #[test]
    fn hysteresis_points_with_adaptive_refinement_includes_descendant_points() {
        let planned_points = vec![
            test_hysteresis_point(0, 10.0, 0.1, None),
            test_hysteresis_point(1, -10.0, -0.1, None),
        ];
        let mut first_adaptive = test_hysteresis_point(2, 0.0, 0.0, None);
        first_adaptive.refinement_parent_left_point_id = Some(0);
        first_adaptive.refinement_parent_right_point_id = Some(1);
        let mut second_adaptive = test_hysteresis_point(3, -5.0, -0.05, None);
        second_adaptive.refinement_parent_left_point_id = Some(2);
        second_adaptive.refinement_parent_right_point_id = Some(1);

        let merged = hysteresis_points_with_adaptive_refinement(
            &planned_points,
            &[first_adaptive, second_adaptive],
        );

        assert_eq!(
            merged
                .iter()
                .map(|point| point.point_id)
                .collect::<Vec<_>>(),
            vec![0, 2, 3, 1]
        );
    }

    #[test]
    fn hysteresis_field_axis_resolves_oop_in_plane_and_global_vectors() {
        assert_axis_close(
            hysteresis_field_axis(
                Some(&FieldOrientationIR::Preset {
                    preset_name: "oop_positive".to_string(),
                }),
                None,
            ),
            [0.0, 0.0, 1.0],
        );
        assert_axis_close(
            hysteresis_field_axis(
                Some(&FieldOrientationIR::Preset {
                    preset_name: "oop_negative".to_string(),
                }),
                None,
            ),
            [0.0, 0.0, -1.0],
        );
        assert_axis_close(
            hysteresis_field_axis(
                Some(&FieldOrientationIR::Preset {
                    preset_name: "in_plane_x".to_string(),
                }),
                None,
            ),
            [1.0, 0.0, 0.0],
        );
        assert_axis_close(
            hysteresis_field_axis(
                Some(&FieldOrientationIR::Preset {
                    preset_name: "in_plane_y".to_string(),
                }),
                None,
            ),
            [0.0, 1.0, 0.0],
        );
        assert_axis_close(
            hysteresis_field_axis(
                Some(&FieldOrientationIR::Global {
                    vector: [0.0, 3.0, 4.0],
                }),
                None,
            ),
            [0.0, 0.6, 0.8],
        );
        assert_axis_close(
            hysteresis_field_axis(None, Some([2.0, 0.0, 0.0])),
            [1.0, 0.0, 0.0],
        );
    }

    #[test]
    fn hysteresis_field_axis_resolves_custom_sample_angles_in_degrees() {
        let axis = hysteresis_field_axis(
            Some(&FieldOrientationIR::Sample {
                theta: 90.0,
                phi: 35.0,
            }),
            None,
        );
        let phi_rad = 35.0_f64.to_radians();

        assert_axis_close(axis, [phi_rad.cos(), phi_rad.sin(), 0.0]);
        assert!(
            (vector_norm(axis) - 1.0).abs() < 1.0e-12,
            "custom-angle axis must stay normalized, got {axis:?}"
        );
    }

    #[test]
    fn custom_angle_measurement_projection_uses_selected_axis() {
        let problem = minimal_fdm_hysteresis_problem();
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");
        let field_axis = hysteresis_field_axis(
            Some(&FieldOrientationIR::Sample {
                theta: 90.0,
                phi: 35.0,
            }),
            None,
        );
        let sample_normal = hysteresis_measurement_axis(
            &MeasurementAxisIR::Named("sample_normal".to_string()),
            field_axis,
            &plan,
        )
        .expect("sample_normal measurement axis should resolve");

        assert!(
            (hysteresis_project_m_parallel(field_axis, field_axis) - 1.0).abs() < 1.0e-12,
            "field-axis measurement should project a field-aligned state to one"
        );
        assert!(
            hysteresis_project_m_parallel(field_axis, sample_normal).abs() < 1.0e-12,
            "sample-normal measurement should remain independent from an in-plane custom field"
        );
    }

    #[test]
    fn easy_axis_measurement_projection_uses_material_anisotropy_axis() {
        let mut problem = minimal_fdm_hysteresis_problem();
        let material = problem
            .materials
            .iter_mut()
            .find(|material| material.name == "Py")
            .expect("minimal problem should contain Py material");
        material.anisotropy_axis = Some([0.0, 2.0, 0.0]);
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");
        let field_axis = [1.0, 0.0, 0.0];
        let easy_axis = hysteresis_measurement_axis(
            &MeasurementAxisIR::Named("easy_axis".to_string()),
            field_axis,
            &plan,
        )
        .expect("easy_axis measurement axis should resolve");

        assert_axis_close(easy_axis, [0.0, 1.0, 0.0]);
        assert!(
            hysteresis_project_m_parallel(field_axis, easy_axis).abs() < 1.0e-12,
            "easy-axis measurement should not alias to field_axis"
        );
    }

    #[test]
    fn custom_measurement_axis_uses_explicit_ir_vector() {
        let problem = minimal_fdm_hysteresis_problem();
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");
        let custom_axis = hysteresis_measurement_axis(
            &MeasurementAxisIR::Custom {
                kind: "custom".to_string(),
                vector: [0.0, 3.0, 4.0],
            },
            [1.0, 0.0, 0.0],
            &plan,
        )
        .expect("custom measurement axis should resolve");

        assert_axis_close(custom_axis, [0.0, 0.6, 0.8]);
        assert!(
            hysteresis_project_m_parallel([0.0, 0.6, 0.8], custom_axis) > 0.999_999_999,
            "custom measurement axis should project against its explicit vector"
        );
    }

    #[test]
    fn oop_ip_components_use_resolved_sample_normal() {
        let m_avg = [0.0, 0.6, 0.8];

        let default_components = hysteresis_oop_ip_components(m_avg, hysteresis_sample_normal());
        assert!((default_components.0 - 0.8).abs() < 1.0e-12);
        assert!((default_components.1 - 0.6).abs() < 1.0e-12);

        let tilted_components = hysteresis_oop_ip_components(m_avg, [0.0, 1.0, 0.0]);
        assert!((tilted_components.0 - 0.6).abs() < 1.0e-12);
        assert!((tilted_components.1 - 0.8).abs() < 1.0e-12);
    }

    #[test]
    fn hysteresis_field_mT_converts_to_backend_h_apm() {
        let converted = field_mT_to_h_apm(100.0);

        assert!((converted - 79_577.471_545_947_67).abs() < 1.0e-9);
        assert_eq!(field_mT_to_h_apm(0.0), 0.0);
        assert!((field_mT_to_h_apm(-50.0) + 39_788.735_772_973_84).abs() < 1.0e-9);
    }

    #[test]
    fn hysteresis_live_update_adapter_preserves_backend_payload_and_adds_progress() {
        let step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 10000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let update = StepUpdate {
            coupled_checkpoint: None,
            stats: StepStats {
                step: 42,
                ..StepStats::default()
            },
            grid: [4, 1, 1],
            fem_mesh_generation_id: None,
            magnetization: Some(vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            preview_field: None,
            cached_preview_fields: None,
            hysteresis_field_m_t: None,
            hysteresis_point_index: None,
            hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None,
            hysteresis_settle_step_method: None,
            scalar_row_due: false,
            terminal_field_snapshot: false,
            finished: false,
            magnetization_carrier: None,
        };

        let annotated =
            annotate_hysteresis_live_update(update.clone(), Some((Some(3), -25.0, 1, &step)));

        assert_eq!(annotated.stats.step, 42);
        assert_eq!(annotated.grid, [4, 1, 1]);
        assert_eq!(annotated.magnetization.as_ref().map(Vec::len), Some(6));
        assert_eq!(annotated.hysteresis_field_m_t, Some(-25.0));
        assert_eq!(annotated.hysteresis_point_index, Some(3));
        assert_eq!(annotated.hysteresis_settle_step_index, Some(1));
        assert_eq!(
            annotated.hysteresis_settle_step_kind.as_deref(),
            Some("relax")
        );
        assert_eq!(
            annotated.hysteresis_settle_step_method.as_deref(),
            Some("llg_overdamped")
        );

        let saturation = annotate_hysteresis_live_update(update, Some((None, 300.0, 0, &step)));
        assert_eq!(saturation.hysteresis_field_m_t, Some(300.0));
        assert_eq!(saturation.hysteresis_point_index, None);
        assert_eq!(saturation.hysteresis_settle_step_index, Some(0));

        let inner_terminal = StepUpdate {
            coupled_checkpoint: None,
            stats: StepStats {
                step: 200,
                ..StepStats::default()
            },
            grid: [4, 1, 1],
            fem_mesh_generation_id: None,
            magnetization: Some(vec![1.0, 0.0, 0.0]),
            preview_field: Some(crate::types::LivePreviewField {
                config_revision: 0,
                source_step: 200,
                source_time_seconds: Some(2.0e-11),
                source_revision: 200,
                materialized_at_unix_ms: 0,
                materialization_wall_time_ns: 0,
                quantity: "eden_total".to_string(),
                unit: "J/m^3".to_string(),
                spatial_kind: "mesh".to_string(),
                quantity_domain: "magnetic_only".to_string(),
                preview_grid: [4, 1, 1],
                original_grid: [4, 1, 1],
                vector_field_values: vec![1.0],
                x_chosen_size: 4,
                y_chosen_size: 1,
                applied_x_chosen_size: 4,
                applied_y_chosen_size: 1,
                applied_layer_stride: 1,
                auto_downscaled: false,
                auto_downscale_message: None,
                active_mask: None,
            }),
            cached_preview_fields: Some(Vec::new()),
            hysteresis_field_m_t: None,
            hysteresis_point_index: None,
            hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None,
            hysteresis_settle_step_method: None,
            scalar_row_due: false,
            terminal_field_snapshot: true,
            finished: true,
            magnetization_carrier: None,
        };
        let sanitized =
            annotate_hysteresis_live_update(inner_terminal, Some((Some(0), 100.0, 1, &step)));
        assert!(!sanitized.finished);
        assert!(!sanitized.terminal_field_snapshot);
        assert!(sanitized.preview_field.is_none());
        assert!(sanitized.cached_preview_fields.is_none());

        let mut target = Vec::new();
        let mut global_step = 150u64;
        append_stage_steps(
            &mut target,
            &mut global_step,
            vec![StepStats {
                step: 20,
                magnetization_source_step: Some(20),
                magnetization_source_revision: Some(20),
                ..StepStats::default()
            }],
        );
        assert_eq!(global_step, 151);
        assert_eq!(target[0].step, 150);
        assert_eq!(target[0].magnetization_source_step, Some(150));
        assert_eq!(target[0].magnetization_source_revision, Some(150));
    }

    #[test]
    fn hysteresis_pre_solver_update_reports_active_field_and_magnetization() {
        let step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2000,
            applies_to: Some(serde_json::json!(["key_events", "minor"])),
            stop_criteria: Some(serde_json::json!({
                "kind": "any_of",
                "criteria": ["energy_delta_below", "m_delta_below"],
            })),
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "run_next_algorithm".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let magnetization = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let h_ext = [0.0, field_mT_to_h_apm(100.0), 0.0];
        let averaging = uniform_hysteresis_averaging_context();
        let stats = pre_solver_hysteresis_stats(&magnetization, h_ext, &averaging);
        let problem = minimal_fdm_hysteresis_problem();
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");
        let backend_plan = &plan.backend_plan;

        let update = hysteresis_progress_update(
            backend_plan,
            &None,
            Some(0),
            100.0,
            0,
            &step,
            Some(&magnetization),
            Some(&stats),
        );

        assert_eq!(update.hysteresis_field_m_t, Some(100.0));
        assert_eq!(update.hysteresis_point_index, Some(0));
        assert_eq!(
            update.hysteresis_settle_step_kind.as_deref(),
            Some("minimize")
        );
        assert_eq!(
            update.hysteresis_settle_step_method.as_deref(),
            Some("projected_gradient_bb")
        );
        assert_eq!(update.grid, [1, 1, 1]);
        assert_eq!(update.fem_mesh_generation_id, None);
        assert_eq!(update.magnetization.as_ref().map(Vec::len), Some(6));
        assert!(update.stats.max_h_eff > 79_000.0);
        assert!(update.stats.max_torque_Apm > 79_000.0);
        assert!(update.stats.max_torque_T > 0.09);
        assert_eq!(update.stats.mx, 0.5);
        assert_eq!(update.stats.my, 0.5);
    }

    #[test]
    fn hysteresis_fdm_average_uses_ms_and_volume_fraction_weights() {
        let mut plan = fullmag_ir::FdmPlanIR {
            grid: fullmag_ir::GridDimensions { cells: [2, 1, 1] },
            initial_magnetization: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            material: fullmag_ir::FdmMaterialIR {
                saturation_magnetisation: 2.0,
                ..fullmag_ir::FdmMaterialIR::default()
            },
            ..fullmag_ir::FdmPlanIR::default()
        };
        plan.material.ms_field = Some(vec![2.0, 6.0]);
        plan.boundary_geometry = Some(fullmag_ir::BoundaryGeometryIR {
            volume_fraction: vec![1.0, 0.5],
            face_link_xp: vec![1.0; 2],
            face_link_xm: vec![1.0; 2],
            face_link_yp: vec![1.0; 2],
            face_link_ym: vec![1.0; 2],
            face_link_zp: vec![1.0; 2],
            face_link_zm: vec![1.0; 2],
            delta_xp: vec![0.0; 2],
            delta_xm: vec![0.0; 2],
            delta_yp: vec![0.0; 2],
            delta_ym: vec![0.0; 2],
            delta_zp: vec![0.0; 2],
            delta_zm: vec![0.0; 2],
            demag_corr_target_idx: Vec::new(),
            demag_corr_source_idx: Vec::new(),
            demag_corr_tensor: Vec::new(),
            demag_corr_stencil_size: 0,
        });

        let averaging = hysteresis_averaging_context(&BackendPlanIR::Fdm(plan));
        let m_avg =
            average_hysteresis_magnetization(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &averaging);

        assert_eq!(averaging.weighting, "moment_weighted_fdm_ms_volume");
        assert!((m_avg[0] - 0.4).abs() < 1.0e-12);
        assert!((m_avg[1] - 0.6).abs() < 1.0e-12);
        assert_eq!(m_avg[2], 0.0);
    }

    #[test]
    fn hysteresis_fem_average_uses_p1_lumped_ms_volume_weights() {
        let plan = fullmag_ir::FemPlanIR {
            gpu_bb_preconditioner: None,
            mesh_name: "two_tets".to_string(),
            mesh_source: None,
            mesh: fullmag_ir::MeshIR {
                quadratic_geometry: None,
                mesh_name: "two_tets".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [2.0, 0.0, 0.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 2, 3, 4]]),
                element_markers: vec![1, 1],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(Vec::new()),
                boundary_markers: Vec::new(),
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            },
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
            domain_frame: None,
            fe_order: 1,
            hmax: 1.0,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 5],
            frozen_spins: None,
            material: fullmag_ir::MaterialIR {
                name: "mat".to_string(),
                saturation_magnetisation: 1.0,
                exchange_stiffness: 1.0e-11,
                damping: 0.01,
                uniaxial_anisotropy: None,
                anisotropy_axis: None,
                uniaxial_anisotropy_k2: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            anisotropy_axis_field: None,
            ms_element_field: Some(vec![1.0, 3.0]),
            a_element_field: None,
            region_materials: Vec::new(),
            enable_exchange: true,
            enable_demag: false,
            external_field: None,
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            field_drives: Vec::new(),
            field_drive_geometry_masks: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            current_modules: Vec::new(),
            charge_transport_plans: Vec::new(),
            spin_transport_plans: Vec::new(),
            gyromagnetic_ratio: 2.211e5,
            precision: fullmag_ir::ExecutionPrecision::Double,
            exchange_bc: fullmag_ir::ExchangeBoundaryCondition::Neumann,
            integrator: Some(fullmag_ir::IntegratorChoice::Heun),
            fixed_timestep: Some(1.0e-13),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: None,
            demag_realization: None,
            air_box_config: None,
            interfacial_dmi: None,
            rotated_interfacial_dmi: None,
            dmi_interface_normal: None,
            dmi_normal_field: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            temperature: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            spin_torque_contract: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            magnetoelastic: None,
            mechanics: None,
            demag_solver_policy: None,
            thermal_seed_config: None,
            oersted_realization: None,
            gpu_device_index: None,
            mfem_device_string: None,
            use_consistent_mass: None,
            mtj_interfaces: None,
            voronoi_realizations: Vec::new(),
            exchange_normal_field: None,
            allow_zero_ms: false,
            llb: None,
        };

        crate::types::reset_fem_mesh_fingerprint_count();
        let stage_asset = crate::types::StageFemMeshAsset::build_from_fem_plan(&plan);
        let expected_generation = stage_asset.identity.generation_id().to_string();
        let backend_plan = BackendPlanIR::Fem(plan);
        let step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "fail".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        for (point, retry) in [(0, 0), (1, 0), (1, 1)] {
            let update = hysteresis_progress_update(
                &backend_plan,
                &Some(expected_generation.clone()),
                Some(point),
                10.0 - 20.0 * point as f64,
                retry,
                &step,
                None,
                None,
            );
            assert_eq!(
                update.fem_mesh_generation_id.as_deref(),
                Some(expected_generation.as_str())
            );
            let _retry_context = crate::types::FemStageExecutionContext::from_mesh_identity(
                crate::types::StageFemMeshIdentity::from_generation_id(expected_generation.clone()),
            );
        }
        assert_eq!(crate::types::fem_mesh_fingerprint_count(), 1);
        let averaging = hysteresis_averaging_context(&backend_plan);
        let m_avg = average_hysteresis_magnetization(
            &[
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            &averaging,
        );

        assert_eq!(
            averaging.weighting,
            "moment_weighted_fem_p1_lumped_ms_volume"
        );
        assert!((m_avg[0] - 13.0 / 16.0).abs() < 1.0e-12);
        assert!((m_avg[1] - 3.0 / 16.0).abs() < 1.0e-12);
        assert_eq!(m_avg[2], 0.0);
    }

    #[test]
    fn hysteresis_metrics_report_runtime_average_weighting() {
        let points = vec![
            test_hysteresis_point(0, 100.0, 1.0, None),
            test_hysteresis_point(1, -100.0, -1.0, None),
        ];

        let metrics = calculate_metrics_with_weighting(
            &points,
            "major_loop",
            None,
            None,
            "moment_weighted_fdm_ms_volume",
        );

        assert_eq!(
            metrics.magnetization_average_weighting,
            "moment_weighted_fdm_ms_volume"
        );
    }

    #[test]
    fn hysteresis_metrics_report_switching_candidates_and_warnings() {
        let points = vec![
            test_hysteresis_point(0, 100.0, 0.95, None),
            test_hysteresis_point(1, 20.0, 0.90, None),
            test_hysteresis_point(2, 10.0, 0.10, None),
            test_hysteresis_point(3, 0.0, -0.85, None),
            test_hysteresis_point(4, -100.0, -0.95, None),
        ];

        let metrics = calculate_metrics_with_weighting(
            &points,
            "positive_saturation",
            None,
            None,
            "uniform_sample_average",
        );

        assert!(
            (metrics.max_differential_susceptibility.unwrap() - 0.095).abs() < 1.0e-12,
            "expected strongest finite dm/dH across 10 mT switching interval"
        );
        assert_eq!(metrics.switching_field_candidates[0].point_id_before, 2);
        assert_eq!(metrics.switching_field_candidates[0].point_id_after, 3);
        assert_eq!(metrics.convergence_quality_summary.status, "converged");
        assert_eq!(metrics.metric_statuses["H_c_plus"].status, "unavailable");
        assert_eq!(metrics.metric_statuses["H_c_minus"].status, "warning");
        assert_eq!(
            metrics.metric_statuses["max_differential_susceptibility"].status,
            "available"
        );
        assert_eq!(metrics.loop_closure_summary.status, "open");
        assert_eq!(metrics.metric_statuses["loop_area"].status, "warning");
        assert!(metrics
            .warnings
            .iter()
            .any(|warning| warning.contains("Positive coercive crossing")));
        assert!(metrics
            .warnings
            .iter()
            .any(|warning| warning.contains("Saturation status is 'not_evaluated'")));
        assert!(metrics
            .warnings
            .iter()
            .any(|warning| warning.contains("Loop area is reported with 'open'")));
    }

    #[test]
    fn hysteresis_metrics_mark_loop_area_available_for_closed_loop() {
        let points = vec![
            test_hysteresis_point(0, 100.0, 0.8, None),
            test_hysteresis_point(1, 0.0, 0.0, None),
            test_hysteresis_point(2, -100.0, -0.8, None),
            test_hysteresis_point(3, 0.0, 0.0, None),
            test_hysteresis_point(4, 100.0, 0.82, None),
        ];

        let metrics = calculate_metrics_with_weighting(
            &points,
            "major_loop",
            None,
            None,
            "uniform_sample_average",
        );

        assert_eq!(metrics.loop_closure_summary.status, "closed");
        assert_eq!(metrics.metric_statuses["loop_area"].status, "available");
    }

    #[test]
    fn fdm_settle_uses_step_damping_instead_of_material_damping() {
        let run = |material_alpha: f64, step_alpha: f64| {
            let mut problem = minimal_fdm_hysteresis_problem();
            problem.materials[0].damping = material_alpha;
            let StudyIR::Hysteresis {
                settle_pipeline: Some(SettlePipelineIR::Sequence { steps }),
                ..
            } = &mut problem.study else {
                panic!("expected a hysteresis sequence");
            };
            let SettleStepIR::Relax { alpha, timestep_s, .. } = &mut steps[0] else {
                panic!("expected a relaxation step");
            };
            *alpha = step_alpha;
            *timestep_s = Some(1.0e-12);
            let dir = tempfile::tempdir().unwrap();
            let result = crate::run_problem_with_callback(&problem, 0.0, dir.path(), 1, |_| {
                StepAction::Continue
            })
            .unwrap();
            assert_eq!(problem.materials[0].damping, material_alpha);
            result.final_magnetization[0][2]
        };
        let reference = run(1.0, 1.0);
        assert!(reference > 0.0);
        assert_eq!(run(1.0e-4, 1.0), reference);
        assert!(run(1.0, 0.01) < reference);
    }

    #[test]
    fn fdm_hysteresis_injects_field_and_changes_magnetization() {
        let problem = minimal_fdm_hysteresis_problem();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-runner-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);
        let mut live_fields = Vec::new();

        let result = crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |update| {
            if let Some(field) = update.hysteresis_field_m_t {
                live_fields.push(field);
            }
            StepAction::Continue
        })
        .expect("minimal hysteresis run should complete");

        assert!(
            live_fields
                .iter()
                .any(|field| (*field - 100.0).abs() < 1.0e-12),
            "live hysteresis updates must expose the active applied field, got {live_fields:?}"
        );
        assert!(
            result.steps.iter().any(|step| step.max_h_eff > 1.0),
            "nonzero hysteresis field must reach the backend H_eff path: {:?}",
            result.steps
        );
        assert!(
            result.final_magnetization[0][2] > 1.0e-6,
            "magnetization should rotate toward +z under positive OOP field, got {:?}",
            result.final_magnetization[0]
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[cfg(not(feature = "cuda"))]
    #[test]
    fn auto_fdm_hysteresis_persists_unavailable_cuda_fallback() {
        let mut problem = minimal_fdm_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "auto"}),
        );
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-fdm-fallback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock drift")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("auto FDM hysteresis should execute on CPU when CUDA is unavailable");

        let provenance: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_execution_provenance.json"))
                .expect("hysteresis provenance artifact should be readable"),
        )
        .expect("hysteresis provenance artifact should parse");
        let fallback = &provenance["resolved_fallback"];
        assert_eq!(fallback["original_engine"], "fdm_cuda");
        assert_eq!(fallback["fallback_engine"], "fdm_cpu_reference");
        assert_eq!(fallback["reason"], "fdm_cuda_unavailable");

        std::fs::remove_dir_all(&output_dir)
            .expect("temporary hysteresis artifact directory should be removable");
    }

    #[test]
    fn hysteresis_provenance_records_exact_id_after_settle_evaluation() {
        let problem = exact_torque_hysteresis_problem();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-exact-observation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock drift")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("hysteresis settle should evaluate the exact torque module");

        let provenance: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_execution_provenance.json"))
                .expect("hysteresis provenance artifact should be readable"),
        )
        .expect("hysteresis provenance artifact should parse");
        assert_eq!(
            provenance["executed_physics_module_ids"],
            serde_json::json!(["torque:cell"])
        );

        std::fs::remove_dir_all(&output_dir)
            .expect("temporary hysteresis artifact directory should be removable");
    }

    #[test]
    fn hysteresis_relax_direct_minimizer_records_only_energy_module_id() {
        let problem = exact_energy_and_torque_direct_relax_hysteresis_problem();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-direct-relax-energy-only-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock drift")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("Relax(projected_gradient_bb) hysteresis should execute");

        let provenance: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_execution_provenance.json"))
                .expect("hysteresis provenance artifact should be readable"),
        )
        .expect("hysteresis provenance artifact should parse");
        assert_eq!(
            provenance["executed_physics_module_ids"],
            serde_json::json!(["drive:global"])
        );

        std::fs::remove_dir_all(&output_dir)
            .expect("temporary hysteresis artifact directory should be removable");
    }

    #[test]
    fn hysteresis_stop_after_evaluation_preserves_exact_observation() {
        let problem = exact_torque_hysteresis_problem();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-stop-after-observation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock drift")
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        let result = crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |update| {
            if update.stats.step > 0 {
                StepAction::Stop
            } else {
                StepAction::Continue
            }
        })
        .expect("hysteresis should retain an observation made before Stop");
        assert_eq!(result.status, RunStatus::Cancelled);

        let provenance: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_execution_provenance.json"))
                .expect("hysteresis provenance artifact should be readable"),
        )
        .expect("hysteresis provenance artifact should parse");
        assert_eq!(
            provenance["executed_physics_module_ids"],
            serde_json::json!(["torque:cell"])
        );

        std::fs::remove_dir_all(&output_dir)
            .expect("temporary hysteresis artifact directory should be removable");
    }

    #[test]
    fn hysteresis_provenance_merge_unions_exact_evidence() {
        let mut accumulated = crate::types::ExecutionProvenance {
            executed_physics_module_ids: vec!["drive:first".to_string()],
            ..Default::default()
        };
        let next = crate::types::ExecutionProvenance {
            executed_physics_module_ids: vec!["transport:second".to_string()],
            ..Default::default()
        };

        merge_hysteresis_execution_provenance(&mut accumulated, &next);

        assert_eq!(
            accumulated.executed_physics_module_ids,
            vec!["drive:first", "transport:second"]
        );
    }

    #[test]
    fn hysteresis_retry_merges_each_attempt_before_retry_decision() {
        let source = include_str!("hysteresis.rs");
        let retry_loop = source
            .split("let executed_run = loop {")
            .nth(1)
            .and_then(|tail| tail.split("retry_attempt += 1;").next())
            .expect("hysteresis retry loop");
        let merge = retry_loop
            .find("merge_hysteresis_execution_provenance")
            .expect("every completed retry attempt must merge provenance");
        let retry_decision = retry_loop
            .find("if settle_status != \"non_converged\"")
            .expect("hysteresis retry decision");
        assert!(
            merge < retry_decision,
            "attempt provenance must be merged before deciding to start another retry"
        );

        let evaluated_non_converged = ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps: vec![StepStats {
                    step: 1,
                    rhs_evals: 1,
                    ..Default::default()
                }],
                final_magnetization: Vec::new(),
                completion: Some(StageCompletionIR {
                    status: "completed".to_string(),
                    converged: false,
                    reason: Some(StageStopReason::MaxSteps),
                    metric: Some(fullmag_ir::StageMetricKind::Steps),
                    metric_name: Some("steps".to_string()),
                    metric_value: Some(1.0),
                    threshold: Some(1.0),
                }),
            },
            initial_magnetization: Vec::new(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: crate::types::ExecutionProvenance {
                executed_physics_module_ids: vec!["drive:first-attempt".to_string()],
                ..Default::default()
            },
        };
        let cancelled_before_evaluation = ExecutedRun {
            result: RunResult {
                status: RunStatus::Cancelled,
                steps: Vec::new(),
                final_magnetization: Vec::new(),
                completion: None,
            },
            initial_magnetization: Vec::new(),
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts: Vec::new(),
            provenance: crate::types::ExecutionProvenance::default(),
        };

        assert_eq!(
            settle_status(&evaluated_non_converged.result),
            "non_converged"
        );
        assert_eq!(
            cancelled_before_evaluation.result.status,
            RunStatus::Cancelled
        );
        assert!(cancelled_before_evaluation.result.steps.is_empty());

        let mut accumulated = crate::types::ExecutionProvenance::default();
        merge_hysteresis_execution_provenance(
            &mut accumulated,
            &evaluated_non_converged.provenance,
        );
        merge_hysteresis_execution_provenance(
            &mut accumulated,
            &cancelled_before_evaluation.provenance,
        );
        assert_eq!(
            accumulated.executed_physics_module_ids,
            vec!["drive:first-attempt"]
        );
    }

    #[test]
    fn hysteresis_saturation_stop_stage_blocks_main_sweep_when_capped_by_limit() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            initial_protocol,
            saturation,
            ..
        } = &mut problem.study
        {
            *initial_protocol = "positive_saturation".to_string();
            *saturation = Some(fullmag_ir::SaturationProbeIR {
                mode: "auto".to_string(),
                max_field_mT: 1.0,
                susceptibility_threshold: 1.0e-12,
                transverse_threshold: 1.0e-12,
                on_failure: "stop_stage".to_string(),
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-saturation-stop-stage-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("capped saturation probe with stop_stage should end the stage cleanly");

        let saturation: HysteresisSaturationResult = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_saturation.json"))
                .expect("saturation artifact should be written"),
        )
        .expect("saturation artifact should decode");
        assert_eq!(saturation.status, "capped_by_limit");

        let points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("points artifact should be written"),
        )
        .expect("points artifact should decode");
        assert!(
            points.is_empty(),
            "stop_stage should not write ordinary major-loop points after capped saturation: {points:?}"
        );

        let metrics: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_metrics.json"))
                .expect("metrics artifact should be written"),
        )
        .expect("metrics artifact should decode");
        assert_eq!(metrics.saturation_status, "capped_by_limit");
        assert_eq!(metrics.saturation_preparation_field_mT, Some(1.0));

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn zero_field_relaxed_writes_preparation_settle_trace_without_reindexing_points() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            initial_protocol,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![25.0]);
            *initial_protocol = "zero_field_relaxed".to_string();
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-3,
                    max_steps: 4,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-zero-field-prep-trace-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("zero-field preparation hysteresis run should complete");

        let points_payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("points artifact should be written"),
        )
        .expect("points artifact should decode");
        assert_eq!(points_payload.as_array().map(Vec::len), Some(1));
        assert_eq!(points_payload[0]["point_id"], 0);
        assert_eq!(points_payload[0]["field_value_mT"], 25.0);

        let metrics: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_metrics.json"))
                .expect("metrics artifact should be written"),
        )
        .expect("metrics artifact should decode");
        assert_eq!(metrics.saturation_status, "not_requested");
        assert_eq!(metrics.saturation_preparation_field_mT, Some(0.0));

        let trace_payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_settle_trace.json"))
                .expect("settle trace artifact should be written"),
        )
        .expect("settle trace artifact should decode");
        let trace_entries = trace_payload
            .as_array()
            .expect("settle trace should be an array");
        let preparation = trace_entries
            .iter()
            .find(|entry| entry["protocol_role"] == "preparation")
            .expect("zero-field preparation settle should be recorded in settle trace");
        assert!(preparation.get("point_id").is_none());
        assert_eq!(preparation["field_value_mT"], 0.0);
        assert_eq!(preparation["status"], "converged");

        let measured = trace_entries
            .iter()
            .find(|entry| entry["point_id"] == 0)
            .expect("first measured point settle trace should still use point_id 0");
        assert_eq!(measured["protocol_role"], "major");
        assert_eq!(measured["field_value_mT"], 25.0);

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn positive_saturation_writes_probe_settle_trace_without_reindexing_points() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            initial_protocol,
            saturation,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![25.0]);
            *initial_protocol = "positive_saturation".to_string();
            *saturation = Some(fullmag_ir::SaturationProbeIR {
                mode: "auto".to_string(),
                max_field_mT: 3.0,
                susceptibility_threshold: 1.0e-3,
                transverse_threshold: 1.0e-2,
                on_failure: "continue_with_warning".to_string(),
            });
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-3,
                    max_steps: 1,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-positive-saturation-probe-trace-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("positive-saturation hysteresis run should complete");

        let points_payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("points artifact should be written"),
        )
        .expect("points artifact should decode");
        assert_eq!(points_payload.as_array().map(Vec::len), Some(1));
        assert_eq!(points_payload[0]["point_id"], 0);
        assert_eq!(points_payload[0]["field_value_mT"], 25.0);

        let saturation: HysteresisSaturationResult = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_saturation.json"))
                .expect("saturation artifact should be written"),
        )
        .expect("saturation artifact should decode");
        assert_eq!(saturation.preparation_field_mT, Some(3.0));
        assert_eq!(saturation.points.len(), 3);

        let trace_payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_settle_trace.json"))
                .expect("settle trace artifact should be written"),
        )
        .expect("settle trace artifact should decode");
        let trace_entries = trace_payload
            .as_array()
            .expect("settle trace should be an array");
        let probe_fields = trace_entries
            .iter()
            .filter(|entry| entry["protocol_role"] == "saturation_probe")
            .map(|entry| {
                assert!(entry.get("point_id").is_none());
                entry["field_value_mT"]
                    .as_f64()
                    .expect("probe trace field should be numeric")
            })
            .collect::<Vec<_>>();
        assert_eq!(probe_fields, vec![1.0, 2.0, 3.0]);

        let measured = trace_entries
            .iter()
            .find(|entry| entry["point_id"] == 0)
            .expect("first measured point settle trace should still use point_id 0");
        assert_eq!(measured["protocol_role"], "major");
        assert_eq!(measured["field_value_mT"], 25.0);

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn major_descending_applies_to_runs_only_descending_branch_points() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![100.0, 0.0, -100.0, 0.0, 100.0]);
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-3,
                    max_steps: 1,
                    applies_to: Some(serde_json::json!("major_descending")),
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-major-descending-selector-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("branch-selective hysteresis run should complete");

        let trace_payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_settle_trace.json"))
                .expect("settle trace artifact should be written"),
        )
        .expect("settle trace artifact should decode");
        let trace_entries = trace_payload
            .as_array()
            .expect("settle trace should be an array");
        let executed_descending_fields = trace_entries
            .iter()
            .filter(|entry| entry["protocol_role"] == "major_descending")
            .filter(|entry| entry["status"] != "skipped")
            .map(|entry| {
                entry["field_value_mT"]
                    .as_f64()
                    .expect("trace field should be numeric")
            })
            .collect::<Vec<_>>();
        assert_eq!(executed_descending_fields, vec![100.0, 0.0, -100.0]);

        let skipped_ascending_fields = trace_entries
            .iter()
            .filter(|entry| entry["protocol_role"] == "major_ascending")
            .filter(|entry| entry["status"] == "skipped")
            .map(|entry| {
                assert_eq!(
                    entry["fallback_reason"],
                    "applies_to_not_matching_major_ascending"
                );
                entry["field_value_mT"]
                    .as_f64()
                    .expect("trace field should be numeric")
            })
            .collect::<Vec<_>>();
        assert_eq!(skipped_ascending_fields, vec![0.0, 100.0]);

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn hysteresis_runtime_writes_angular_family_manifest_for_active_variant() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            orientation,
            angular_family,
            ..
        } = &mut problem.study
        {
            let active_orientation = FieldOrientationIR::Preset {
                preset_name: "oop_positive".to_string(),
            };
            *orientation = Some(active_orientation.clone());
            *angular_family = Some(fullmag_ir::HysteresisAngularFamilyIR {
                kind: "angular_family".to_string(),
                family_id: "oop_ip_family".to_string(),
                label: "OOP/IP comparison".to_string(),
                variants: vec![
                    fullmag_ir::HysteresisAngularVariantIR {
                        variant_id: "oop".to_string(),
                        orientation: active_orientation,
                        label: "OOP".to_string(),
                        measurement_axis: None,
                    },
                    fullmag_ir::HysteresisAngularVariantIR {
                        variant_id: "ip_x".to_string(),
                        orientation: FieldOrientationIR::Preset {
                            preset_name: "in_plane_x".to_string(),
                        },
                        label: "IP x".to_string(),
                        measurement_axis: None,
                    },
                ],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-angular-family-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("angular-family hysteresis run should complete");

        let artifact: HysteresisAngularFamilyArtifact = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_angular_family.json"))
                .expect("angular-family artifact should be written"),
        )
        .expect("angular-family artifact should decode");

        assert_eq!(artifact.family_id, "oop_ip_family");
        assert_eq!(artifact.active_variant_id.as_deref(), Some("oop"));
        assert_eq!(artifact.variants.len(), 2);
        let active = artifact
            .variants
            .iter()
            .find(|variant| variant.variant_id == "oop")
            .expect("active variant should be present");
        assert_eq!(active.data_status, "computed_active_stage");
        assert_eq!(active.point_count, 1);
        assert_eq!(
            active.points_path.as_deref(),
            Some("hysteresis_points.json")
        );
        assert_eq!(
            active.points_resource_ref,
            "/v2/sessions/current/analysis/hysteresis-family/stage_0/variants/oop/points"
        );
        assert_eq!(
            active.metrics_path.as_deref(),
            Some("hysteresis_metrics.json")
        );
        assert_eq!(
            active.settle_trace_path.as_deref(),
            Some("hysteresis_settle_trace.json")
        );

        let pending = artifact
            .variants
            .iter()
            .find(|variant| variant.variant_id == "ip_x")
            .expect("additional variant should be present");
        assert_eq!(pending.data_status, "computed_variant_run");
        assert_eq!(pending.point_count, 1);
        assert!(pending.points_path.is_some());
        assert_eq!(
            pending.points_resource_ref,
            "/v2/sessions/current/analysis/hysteresis-family/stage_0/variants/ip_x/points"
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn hysteresis_runtime_computes_additional_angular_family_variants() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            orientation,
            angular_family,
            ..
        } = &mut problem.study
        {
            let active_orientation = FieldOrientationIR::Preset {
                preset_name: "oop_positive".to_string(),
            };
            *orientation = Some(active_orientation.clone());
            *angular_family = Some(fullmag_ir::HysteresisAngularFamilyIR {
                kind: "angular_family".to_string(),
                family_id: "oop_ip_family".to_string(),
                label: "OOP/IP comparison".to_string(),
                variants: vec![
                    fullmag_ir::HysteresisAngularVariantIR {
                        variant_id: "oop".to_string(),
                        orientation: active_orientation,
                        label: "OOP".to_string(),
                        measurement_axis: None,
                    },
                    fullmag_ir::HysteresisAngularVariantIR {
                        variant_id: "ip_x".to_string(),
                        orientation: FieldOrientationIR::Preset {
                            preset_name: "in_plane_x".to_string(),
                        },
                        label: "IP x".to_string(),
                        measurement_axis: None,
                    },
                ],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-angular-family-multirun-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("angular-family hysteresis run should complete");

        let artifact: HysteresisAngularFamilyArtifact = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_angular_family.json"))
                .expect("angular-family artifact should be written"),
        )
        .expect("angular-family artifact should decode");
        let ip_x = artifact
            .variants
            .iter()
            .find(|variant| variant.variant_id == "ip_x")
            .expect("additional variant should be present");

        assert_eq!(ip_x.data_status, "computed_variant_run");
        assert_eq!(ip_x.point_count, 1);
        assert_eq!(
            ip_x.points_resource_ref,
            "/v2/sessions/current/analysis/hysteresis-family/stage_0/variants/ip_x/points"
        );
        let points_path = ip_x
            .points_path
            .as_deref()
            .expect("additional variant should reference its points artifact");
        let points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join(points_path))
                .expect("additional variant points artifact should be written"),
        )
        .expect("additional variant points should decode");
        assert_eq!(points.len(), 1);
        assert!(
            points[0].m_parallel > 0.0,
            "additional in-plane variant should project magnetization on its own field axis: {:?}",
            points[0]
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn sample_normal_measurement_axis_projects_independently_from_field_axis() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            orientation,
            measurement_axis,
            ..
        } = &mut problem.study
        {
            *orientation = Some(FieldOrientationIR::Preset {
                preset_name: "in_plane_x".to_string(),
            });
            *measurement_axis = MeasurementAxisIR::Named("sample_normal".to_string());
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-measurement-axis-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_update| {
            StepAction::Continue
        })
        .expect("minimal hysteresis run should complete");

        let points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("hysteresis points should be written"),
        )
        .expect("hysteresis points should decode");

        assert_eq!(points.len(), 1);
        assert!(
            points[0].m_parallel.abs() < 1.0e-9,
            "sample_normal projection should use z, not the in-plane field axis: {:?}",
            points[0]
        );
        assert_eq!(
            points[0].field_orientation.as_ref(),
            Some(&serde_json::json!({"kind": "preset", "preset_name": "in_plane_x"}))
        );
        assert_eq!(
            points[0].measurement_axis.as_ref(),
            Some(&serde_json::json!("sample_normal"))
        );
        assert_eq!(points[0].field_display_unit.as_deref(), Some("mT"));
        let field_vector = points[0]
            .field_vector_A_per_m
            .expect("point should preserve resolved field vector");
        assert!(field_vector[0].is_finite());
        assert!(field_vector[1].abs() < 1.0e-12);
        assert!(field_vector[2].abs() < 1.0e-12);

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn hysteresis_points_artifact_preserves_component_averages_for_charts() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            orientation,
            measurement_axis,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![25.0, 0.0, -25.0]);
            *orientation = Some(FieldOrientationIR::Preset {
                preset_name: "in_plane_x".to_string(),
            });
            *measurement_axis = MeasurementAxisIR::field_axis();
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 5e-5,
                    energy_tolerance: 1e-20,
                    max_steps: 200,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }

        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-chart-data-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_update| {
            StepAction::Continue
        })
        .expect("minimal hysteresis chart-data run should complete");

        let points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("hysteresis points should be written"),
        )
        .expect("hysteresis points should decode");

        assert_eq!(points.len(), 3);
        for point in &points {
            assert!(
                point.m_avg.iter().all(|component| component.is_finite()),
                "m_avg components must be finite for chart data: {point:?}"
            );
            assert!(
                (point.m_parallel - point.m_avg[0]).abs() < 1.0e-9,
                "field-axis x projection must match m_avg.x for in-plane-x loop: {point:?}"
            );
            let (expected_m_oop, expected_m_ip) =
                hysteresis_oop_ip_components(point.m_avg, hysteresis_sample_normal());
            assert!(
                (point.m_oop - expected_m_oop).abs() < 1.0e-12,
                "m_oop must be the sample-normal projection for chart data: {point:?}"
            );
            assert!(
                (point.m_ip - expected_m_ip).abs() < 1.0e-12,
                "m_ip must be the in-sample-plane magnitude for chart data: {point:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn configured_minor_loop_executes_branch_from_parent_reversal_state() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            branch_mode,
            minor_loops,
            storage,
            ..
        } = &mut problem.study
        {
            *branch_mode = "major_with_minor_loops".to_string();
            *minor_loops = Some(vec![fullmag_ir::MinorLoopIR {
                reversal_mT: 100.0,
                return_mT: -100.0,
                intermediate_fields_mT: Vec::new(),
                continuation_policy: "branch_only".to_string(),
            }]);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-minor-loop-runner-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("minor loop hysteresis run should complete");

        let minor_loops_json =
            std::fs::read_to_string(output_dir.join("hysteresis_minor_loops.json"))
                .expect("minor loop artifact should be written");
        let minor_loops: Vec<HysteresisMinorLoop> =
            serde_json::from_str(&minor_loops_json).expect("minor loop artifact should decode");

        assert_eq!(minor_loops.len(), 1);
        assert_eq!(minor_loops[0].policy.as_deref(), Some("branch_only"));
        assert_eq!(
            minor_loops[0]
                .points
                .iter()
                .map(|point| point.field_value_mT)
                .collect::<Vec<_>>(),
            vec![100.0, -100.0],
        );
        assert_eq!(minor_loops[0].reversal_point_id, Some(0));
        assert_eq!(minor_loops[0].return_point_id, Some(1));
        let return_point = minor_loops[0]
            .points
            .iter()
            .find(|point| point.point_id == 1)
            .expect("minor-loop return point should be present");
        assert_eq!(
            return_point.snapshot_id.as_deref(),
            Some("hysteresis_minor_loop_001_return_001")
        );
        assert_eq!(
            return_point.snapshot_zarr_store_ref.as_deref(),
            Some("hysteresis.zarr")
        );
        assert_eq!(
            return_point.snapshot_storage_format.as_deref(),
            Some("zarr_v2_json_fallback")
        );
        assert_eq!(minor_loops[0].settle_trace.len(), 1);
        assert_eq!(minor_loops[0].settle_trace[0].field_value_mT, -100.0);

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn configured_minor_loop_computes_off_grid_reversal_state() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            branch_mode,
            field_values_mT,
            minor_loops,
            storage,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![100.0, -100.0]);
            *branch_mode = "major_with_minor_loops".to_string();
            *minor_loops = Some(vec![fullmag_ir::MinorLoopIR {
                reversal_mT: 50.0,
                return_mT: -100.0,
                intermediate_fields_mT: Vec::new(),
                continuation_policy: "branch_only".to_string(),
            }]);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-minor-loop-off-grid-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("off-grid minor loop hysteresis run should complete");

        let minor_loops_json =
            std::fs::read_to_string(output_dir.join("hysteresis_minor_loops.json"))
                .expect("minor loop artifact should be written");
        let minor_loops: Vec<HysteresisMinorLoop> =
            serde_json::from_str(&minor_loops_json).expect("minor loop artifact should decode");

        assert_eq!(minor_loops.len(), 1);
        assert_eq!(minor_loops[0].policy.as_deref(), Some("branch_only"));
        assert_eq!(minor_loops[0].reversal_field_mT, 50.0);
        assert_eq!(
            minor_loops[0]
                .points
                .iter()
                .map(|point| point.field_value_mT)
                .collect::<Vec<_>>(),
            vec![50.0, -100.0],
        );
        assert_eq!(minor_loops[0].reversal_point_id, Some(0));
        assert_eq!(minor_loops[0].return_point_id, Some(1));
        assert_eq!(minor_loops[0].points[0].recoil_start_point_id, Some(0));
        assert_eq!(
            minor_loops[0].points[0].snapshot_id.as_deref(),
            Some("hysteresis_minor_loop_001_reversal_001")
        );
        assert_eq!(
            minor_loops[0]
                .settle_trace
                .iter()
                .map(|entry| entry.field_value_mT)
                .collect::<Vec<_>>(),
            vec![50.0, -100.0],
        );
        let samples =
            std::fs::read_to_string(output_dir.join("hysteresis.zarr/fields/m/samples.csv"))
                .expect("minor-loop Zarr sample index should be written");
        assert!(
            samples.contains("hysteresis_minor_loop_001_reversal_001"),
            "minor-loop reversal snapshot must be indexed in Zarr samples.csv:\n{samples}"
        );
        assert!(
            samples.contains("hysteresis_minor_loop_001_return_001"),
            "minor-loop return snapshot must be indexed in Zarr samples.csv:\n{samples}"
        );
        assert!(
            samples.contains(",descending,minor,"),
            "minor-loop snapshots must preserve branch/protocol metadata in samples.csv:\n{samples}"
        );
        let points_index = std::fs::read_to_string(output_dir.join("hysteresis.zarr/points.csv"))
            .expect("minor-loop Zarr root point index should be written");
        assert!(
            points_index.contains("hysteresis_minor_loop_001_reversal_001"),
            "minor-loop reversal snapshot must be indexed in root points.csv:\n{points_index}"
        );
        assert!(
            points_index.contains("hysteresis_minor_loop_001_return_001"),
            "minor-loop return snapshot must be indexed in root points.csv:\n{points_index}"
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn configured_minor_loop_resume_parent_reports_policy_and_keeps_major_points_separate() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            branch_mode,
            minor_loops,
            storage,
            ..
        } = &mut problem.study
        {
            *branch_mode = "major_with_minor_loops".to_string();
            *minor_loops = Some(vec![fullmag_ir::MinorLoopIR {
                reversal_mT: 100.0,
                return_mT: -100.0,
                intermediate_fields_mT: Vec::new(),
                continuation_policy: "resume_parent".to_string(),
            }]);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-minor-loop-resume-parent-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("resume-parent minor loop hysteresis run should complete");

        let minor_loops_json =
            std::fs::read_to_string(output_dir.join("hysteresis_minor_loops.json"))
                .expect("minor loop artifact should be written");
        let minor_loops: Vec<HysteresisMinorLoop> =
            serde_json::from_str(&minor_loops_json).expect("minor loop artifact should decode");
        let major_points_json = std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
            .expect("major-loop points artifact should be written");
        let major_points: Vec<HysteresisPoint> =
            serde_json::from_str(&major_points_json).expect("major-loop points should decode");

        assert_eq!(minor_loops.len(), 1);
        assert_eq!(minor_loops[0].policy.as_deref(), Some("resume_parent"));
        assert!(minor_loops[0].points.iter().all(|point| {
            point.protocol_role.as_deref() == Some("minor")
                && point.minor_loop_id.as_deref() == Some("minor_loop_001")
                && point.parent_branch_id.is_some()
        }));
        assert!(
            major_points
                .iter()
                .all(|point| point.protocol_role.as_deref() != Some("minor")
                    && point.minor_loop_id.is_none()),
            "resume_parent minor-loop points must stay out of the major-loop artifact"
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn configured_minor_loop_executes_intermediate_fields_before_return() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            branch_mode,
            minor_loops,
            storage,
            ..
        } = &mut problem.study
        {
            *branch_mode = "major_with_minor_loops".to_string();
            *minor_loops = Some(vec![fullmag_ir::MinorLoopIR {
                reversal_mT: 100.0,
                return_mT: -100.0,
                intermediate_fields_mT: vec![0.0],
                continuation_policy: "branch_only".to_string(),
            }]);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "none".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-minor-loop-intermediate-fields-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("intermediate-field minor loop hysteresis run should complete");

        let minor_loops_json =
            std::fs::read_to_string(output_dir.join("hysteresis_minor_loops.json"))
                .expect("minor loop artifact should be written");
        let minor_loops: Vec<HysteresisMinorLoop> =
            serde_json::from_str(&minor_loops_json).expect("minor loop artifact should decode");
        let major_points_json = std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
            .expect("major-loop points artifact should be written");
        let major_points: Vec<HysteresisPoint> =
            serde_json::from_str(&major_points_json).expect("major-loop points should decode");

        assert_eq!(minor_loops.len(), 1);
        assert_eq!(
            minor_loops[0]
                .points
                .iter()
                .map(|point| point.field_value_mT)
                .collect::<Vec<_>>(),
            vec![100.0, 0.0, -100.0],
        );
        assert_eq!(minor_loops[0].reversal_point_id, Some(0));
        assert_eq!(minor_loops[0].return_point_id, Some(2));
        assert_eq!(
            minor_loops[0]
                .settle_trace
                .iter()
                .map(|entry| entry.field_value_mT)
                .collect::<Vec<_>>(),
            vec![0.0, -100.0],
        );
        assert!(
            major_points
                .iter()
                .all(|point| point.protocol_role.as_deref() != Some("minor")
                    && point.minor_loop_id.is_none()),
            "multi-point minor loop must not rewrite the published major-loop artifact"
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn configured_minor_loop_replace_parent_seeds_following_minor_loop_from_return_state() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            branch_mode,
            minor_loops,
            storage,
            ..
        } = &mut problem.study
        {
            *branch_mode = "major_with_minor_loops".to_string();
            *minor_loops = Some(vec![
                fullmag_ir::MinorLoopIR {
                    reversal_mT: 100.0,
                    return_mT: -100.0,
                    intermediate_fields_mT: vec![0.0],
                    continuation_policy: "replace_parent".to_string(),
                },
                fullmag_ir::MinorLoopIR {
                    reversal_mT: -100.0,
                    return_mT: 100.0,
                    intermediate_fields_mT: Vec::new(),
                    continuation_policy: "branch_only".to_string(),
                },
            ]);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "none".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-minor-loop-replace-parent-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("replace-parent minor loop hysteresis run should complete");

        let minor_loops_json =
            std::fs::read_to_string(output_dir.join("hysteresis_minor_loops.json"))
                .expect("minor loop artifact should be written");
        let minor_loops: Vec<HysteresisMinorLoop> =
            serde_json::from_str(&minor_loops_json).expect("minor loop artifact should decode");
        let major_points_json = std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
            .expect("major-loop points artifact should be written");
        let major_points: Vec<HysteresisPoint> =
            serde_json::from_str(&major_points_json).expect("major-loop points should decode");

        assert_eq!(minor_loops.len(), 2);
        assert_eq!(minor_loops[0].policy.as_deref(), Some("replace_parent"));
        assert_eq!(
            minor_loops[0].closure_status.as_deref(),
            Some("replaced_parent")
        );
        let first_return = minor_loops[0]
            .points
            .iter()
            .find(|point| point.point_id == 2)
            .expect("first loop return point should be present");
        let second_reversal = minor_loops[1]
            .points
            .first()
            .expect("second loop reversal point should be present");
        assert_eq!(second_reversal.field_value_mT, -100.0);
        assert_eq!(second_reversal.m_avg, first_return.m_avg);
        assert!(
            major_points
                .iter()
                .all(|point| point.protocol_role.as_deref() != Some("minor")
                    && point.minor_loop_id.is_none()),
            "replace_parent must not rewrite the published major-loop artifact"
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn piecewise_schedule_respects_skip_start_boundary_policy() {
        let values = materialize_piecewise_field_schedule(&FieldScheduleIR {
            segments: vec![
                fullmag_ir::FieldSegmentIR {
                    segment_id: "coarse".to_string(),
                    start: 100.0,
                    stop: 0.0,
                    step: 50.0,
                    label: "coarse".to_string(),
                    endpoint_policy: "include_stop".to_string(),
                    reason: "test".to_string(),
                },
                fullmag_ir::FieldSegmentIR {
                    segment_id: "dense".to_string(),
                    start: 0.0,
                    stop: -100.0,
                    step: 25.0,
                    label: "dense".to_string(),
                    endpoint_policy: "skip_start".to_string(),
                    reason: "test".to_string(),
                },
            ],
        });

        assert_eq!(values, vec![100.0, 50.0, 0.0, -25.0, -50.0, -75.0, -100.0]);
    }

    #[test]
    fn piecewise_schedule_preserves_explicit_turning_point_with_include_both() {
        let values = materialize_piecewise_field_schedule(&FieldScheduleIR {
            segments: vec![
                fullmag_ir::FieldSegmentIR {
                    segment_id: "forward".to_string(),
                    start: 100.0,
                    stop: 0.0,
                    step: 50.0,
                    label: "forward".to_string(),
                    endpoint_policy: "include_stop".to_string(),
                    reason: "test".to_string(),
                },
                fullmag_ir::FieldSegmentIR {
                    segment_id: "return".to_string(),
                    start: 0.0,
                    stop: 100.0,
                    step: 50.0,
                    label: "return".to_string(),
                    endpoint_policy: "include_both".to_string(),
                    reason: "turning_point".to_string(),
                },
            ],
        });

        assert_eq!(values, vec![100.0, 50.0, 0.0, 0.0, 50.0, 100.0]);
    }

    #[test]
    fn dense_window_inserts_smaller_steps_without_reordering_branch() {
        let values = materialize_hysteresis_field_values(
            Some(-100.0),
            Some(100.0),
            Some(50.0),
            None,
            None,
            Some(&[FieldWindowIR {
                center_mT: 0.0,
                half_width_mT: 25.0,
                step_mT: 10.0,
                reason: "remanence".to_string(),
                priority: Some(1),
            }]),
            "major_loop",
        );

        assert_eq!(
            values,
            vec![
                100.0, 50.0, 25.0, 15.0, 5.0, 0.0, -10.0, -20.0, -25.0, -50.0, -100.0, -50.0,
                -25.0, -15.0, -5.0, 0.0, 10.0, 20.0, 25.0, 50.0, 100.0,
            ]
        );
    }

    #[test]
    fn major_with_minor_loops_materializes_major_loop_base_schedule() {
        let values = materialize_hysteresis_field_values(
            Some(-100.0),
            Some(100.0),
            Some(100.0),
            None,
            None,
            None,
            "major_with_minor_loops",
        );

        assert_eq!(values, vec![100.0, 0.0, -100.0, 0.0, 100.0]);
    }

    #[test]
    fn settle_tree_materializes_fallback_branch_after_default_step() {
        let steps = materialize_settle_steps(Some(&SettlePipelineIR::Tree {
            default: SettleStepIR::Relax {
                method: "llg_overdamped".to_string(),
                alpha: 0.8,
                torque_tolerance: 2e-5,
                max_steps: 5000,
                applies_to: None,
                stop_criteria: None,
                timestep_s: None,
                max_pseudotime_s: None,
                max_physical_time_s: None,
                on_non_convergence: "run_next_algorithm".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            },
            branches: vec![
                fullmag_ir::SettleBranchIR {
                    when: "non_converged".to_string(),
                    run: SettleStepIR::Relax {
                        method: "llg_overdamped".to_string(),
                        alpha: 1.0,
                        torque_tolerance: 1e-5,
                        max_steps: 12000,
                        applies_to: None,
                        stop_criteria: None,
                        timestep_s: None,
                        max_pseudotime_s: None,
                        max_physical_time_s: None,
                        on_non_convergence: "continue_with_warning".to_string(),
                        retry_timestep_scale: None,
                        retry_max_attempts: None,
                    },
                },
                fullmag_ir::SettleBranchIR {
                    when: "key_event".to_string(),
                    run: SettleStepIR::Minimize {
                        method: "projected_gradient_bb".to_string(),
                        torque_tolerance: 5e-6,
                        energy_tolerance: 1e-20,
                        max_steps: 2000,
                        applies_to: None,
                        stop_criteria: None,
                        timestep_s: None,
                        max_pseudotime_s: None,
                        max_physical_time_s: None,
                        on_non_convergence: "continue_with_warning".to_string(),
                        retry_timestep_scale: None,
                        retry_max_attempts: None,
                    },
                },
            ],
        }));

        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].fallback_reason, None);
        assert_eq!(steps[0].run_condition, PlannedSettleStepCondition::Always);
        assert_eq!(
            steps[1].run_condition,
            PlannedSettleStepCondition::OnPreviousNonConverged
        );
        assert_eq!(
            steps[1].fallback_reason.as_deref(),
            Some("previous_step_non_converged")
        );
        match &steps[0].step {
            SettleStepIR::Relax { max_steps, .. } => assert_eq!(*max_steps, 5000),
            other => panic!("expected default relax step, got {other:?}"),
        }
        match &steps[1].step {
            SettleStepIR::Relax { max_steps, .. } => assert_eq!(*max_steps, 12000),
            other => panic!("expected fallback relax step, got {other:?}"),
        }
    }

    #[test]
    fn settle_step_applies_to_filters_by_point_role() {
        let major_step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 100,
            applies_to: Some(serde_json::json!("major")),
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let key_event_step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 25,
            applies_to: Some(serde_json::json!(["key_events", "minor"])),
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        assert!(settle_step_applies_to_point_role(&major_step, "major"));
        assert!(settle_step_applies_to_point_role(
            &major_step,
            "major_descending"
        ));
        assert!(!settle_step_applies_to_point_role(&major_step, "minor"));
        assert!(!settle_step_applies_to_point_role(&key_event_step, "major"));
        assert!(settle_step_applies_to_point_role(
            &key_event_step,
            "key_event"
        ));
        assert!(settle_step_applies_to_point_role(&key_event_step, "minor"));

        let skipped = settle_trace_entry(
            Some(7),
            Some("major"),
            25.0,
            1,
            &key_event_step,
            "skipped".to_string(),
            Some("applies_to_not_matching_major".to_string()),
            0,
            Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
            None,
            None,
        );
        assert_eq!(skipped.status, "skipped");
        assert_eq!(
            skipped.fallback_reason.as_deref(),
            Some("applies_to_not_matching_major")
        );
        assert_eq!(
            skipped
                .resolved_parameters
                .as_ref()
                .and_then(|params| params.get("applies_to")),
            Some(&serde_json::json!(["key_events", "minor"]))
        );

        let branch_step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 100,
            applies_to: Some(serde_json::json!({
                "kind": "branch_id",
                "branch_id": "descending",
            })),
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let point_step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 100,
            applies_to: Some(serde_json::json!({
                "kind": "point_selector",
                "point_ids": [2, 4],
            })),
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let descending_context = HysteresisProgressContext {
            point_idx: Some(2),
            field_m_t: 50.0,
            point_role: "major_descending",
            branch_id: Some("descending".to_string()),
        };
        let ascending_context = HysteresisProgressContext {
            point_idx: Some(3),
            field_m_t: -50.0,
            point_role: "major_ascending",
            branch_id: Some("ascending".to_string()),
        };

        assert!(settle_step_applies_to_context(
            &branch_step,
            &descending_context
        ));
        assert!(!settle_step_applies_to_context(
            &branch_step,
            &ascending_context
        ));
        assert!(settle_step_applies_to_context(
            &point_step,
            &descending_context
        ));
        assert!(!settle_step_applies_to_context(
            &point_step,
            &ascending_context
        ));
        assert!(!settle_applies_to_matches_context(
            Some(&serde_json::json!(123)),
            &descending_context
        ));
        assert!(!settle_applies_to_matches_context(
            Some(&serde_json::json!({"branch_id": "descending"})),
            &descending_context
        ));
        assert!(!settle_applies_to_matches_context(
            Some(&serde_json::json!("branch_id")),
            &descending_context
        ));
        assert!(!settle_applies_to_matches_context(
            Some(&serde_json::json!("point_selector")),
            &descending_context
        ));
        assert!(!settle_applies_to_matches_context(
            Some(&serde_json::json!("unknown_selector")),
            &descending_context
        ));
    }

    #[test]
    fn settle_sequence_runs_all_steps_in_order() {
        let steps = materialize_settle_steps(Some(&SettlePipelineIR::Sequence {
            steps: vec![
                SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 5e-5,
                    energy_tolerance: 1e-20,
                    max_steps: 2000,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "run_next_algorithm".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1e-5,
                    max_steps: 10000,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
            ],
        }));

        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].run_condition, PlannedSettleStepCondition::Always);
        assert_eq!(steps[0].fallback_reason, None);
        assert_eq!(steps[1].run_condition, PlannedSettleStepCondition::Always);
        assert_eq!(steps[1].fallback_reason, None);
    }

    #[test]
    fn settle_status_marks_max_steps_as_non_converged() {
        let result = RunResult {
            status: RunStatus::Completed,
            steps: Vec::new(),
            final_magnetization: Vec::new(),
            completion: Some(fullmag_ir::StageCompletionIR {
                status: "completed".to_string(),
                converged: false,
                reason: Some(StageStopReason::MaxSteps),
                metric: Some(fullmag_ir::StageMetricKind::Steps),
                metric_name: Some("steps".to_string()),
                metric_value: Some(2.0),
                threshold: Some(2.0),
            }),
        };

        assert_eq!(settle_status(&result), "non_converged");
    }

    #[test]
    fn settle_status_marks_torque_as_converged() {
        let result = RunResult {
            status: RunStatus::Completed,
            steps: Vec::new(),
            final_magnetization: Vec::new(),
            completion: Some(fullmag_ir::StageCompletionIR {
                status: "completed".to_string(),
                converged: true,
                reason: Some(StageStopReason::Torque),
                metric: Some(fullmag_ir::StageMetricKind::MaxTorqueApm),
                metric_name: Some("max_torque_Apm".to_string()),
                metric_value: Some(1e-6),
                threshold: Some(1e-5),
            }),
        };

        assert_eq!(settle_status(&result), "converged");
    }

    #[test]
    fn hysteresis_point_quality_reports_non_converged_settle_steps() {
        let trace = vec![
            settle_trace_entry(
                Some(2),
                Some("major"),
                -50.0,
                0,
                &SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 5e-5,
                    energy_tolerance: 1e-20,
                    max_steps: 2000,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "run_next_algorithm".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                "non_converged".to_string(),
                None,
                0,
                Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
                None,
                None,
            ),
            settle_trace_entry(
                Some(2),
                Some("major"),
                -50.0,
                1,
                &SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1e-5,
                    max_steps: 10000,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                "converged".to_string(),
                Some("previous_step_non_converged".to_string()),
                0,
                Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
                None,
                None,
            ),
        ];

        let quality = hysteresis_point_quality(RunStatus::Completed, &trace);

        assert_eq!(quality.run_status, "Completed");
        assert_eq!(quality.settle_status, "non_converged");
        assert!(quality.has_non_converged_steps);
        assert_eq!(quality.terminal_settle_reason.as_deref(), Some("converged"));
        assert_eq!(quality.warning_count, 1);
    }

    #[test]
    fn settle_trace_entry_records_fallback_reason_and_metrics() {
        let step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2000,
            applies_to: Some(serde_json::json!(["key_events", "minor"])),
            stop_criteria: Some(serde_json::json!({
                "kind": "any_of",
                "criteria": ["energy_delta_below", "m_delta_below"],
            })),
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let stats = StepStats {
            step: 200,
            max_torque_Apm: 7.0,
            e_total: -3.5,
            ..StepStats::default()
        };
        let completion = StageCompletionIR {
            status: "completed".to_string(),
            converged: false,
            reason: Some(StageStopReason::MaxSteps),
            metric: Some(fullmag_ir::StageMetricKind::Steps),
            metric_name: Some("steps".to_string()),
            metric_value: Some(200.0),
            threshold: Some(200.0),
        };

        let entry = settle_trace_entry(
            Some(4),
            Some("major"),
            -25.0,
            1,
            &step,
            "non_converged".to_string(),
            Some("previous_step_non_converged".to_string()),
            1,
            Some(5e-14),
            Some(&completion),
            Some(&stats),
        );

        assert_eq!(entry.point_id, Some(4));
        assert_eq!(entry.protocol_role.as_deref(), Some("major"));
        assert_eq!(entry.field_value_mT, -25.0);
        assert_eq!(entry.step_index, 1);
        assert_eq!(entry.solver_steps, Some(200));
        assert_eq!(entry.solve_wall_time_ns, None);
        assert_eq!(entry.algorithm_id, "settle_step_001_minimize");
        assert_eq!(entry.method, "projected_gradient_bb");
        assert_eq!(entry.status, "non_converged");
        assert_eq!(
            entry.fallback_reason.as_deref(),
            Some("previous_step_non_converged")
        );
        assert_eq!(entry.retry_attempt, 1);
        assert_eq!(entry.resolved_timestep_s, Some(5e-14));
        assert_eq!(entry.stop_reason.as_deref(), Some("MaxSteps"));
        assert_eq!(entry.metric_name.as_deref(), Some("steps"));
        assert_eq!(entry.metric_value, Some(200.0));
        assert_eq!(entry.threshold, Some(200.0));
        assert_eq!(
            entry
                .resolved_parameters
                .as_ref()
                .and_then(|params| params.get("kind"))
                .and_then(|kind| kind.as_str()),
            Some("minimize")
        );
        assert_eq!(
            entry
                .resolved_parameters
                .as_ref()
                .and_then(|params| params.get("energy_tolerance"))
                .and_then(|value| value.as_f64()),
            Some(1e-20)
        );
        assert_eq!(
            entry
                .resolved_parameters
                .as_ref()
                .and_then(|params| params.get("applies_to")),
            Some(&serde_json::json!(["key_events", "minor"]))
        );
        assert_eq!(
            entry
                .resolved_parameters
                .as_ref()
                .and_then(|params| params.get("stop_criteria")),
            Some(&serde_json::json!({
                "kind": "any_of",
                "criteria": ["energy_delta_below", "m_delta_below"],
            }))
        );
        assert_eq!(entry.torque, Some(7.0));
        assert_eq!(entry.energy, Some(-3.5));
    }

    #[test]
    fn configured_minor_loop_selects_ordered_reversal_to_return_points() {
        let points = vec![
            test_hysteresis_point(0, 100.0, 1.0, None),
            test_hysteresis_point(1, 50.0, 0.5, None),
            test_hysteresis_point(2, -25.0, -0.2, Some("hysteresis_point_003")),
            test_hysteresis_point(3, 25.0, 0.2, Some("hysteresis_point_004")),
        ];

        let loops = build_hysteresis_minor_loops(
            &[fullmag_ir::MinorLoopIR {
                reversal_mT: -20.0,
                return_mT: 30.0,
                intermediate_fields_mT: Vec::new(),
                continuation_policy: "branch_only".to_string(),
            }],
            &points,
            None,
        );

        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].loop_id, "minor_loop_001");
        assert_eq!(loops[0].reversal_field_mT, -20.0);
        assert_eq!(loops[0].return_field_mT, 30.0);
        assert_eq!(
            loops[0]
                .points
                .iter()
                .map(|point| point.point_id)
                .collect::<Vec<_>>(),
            vec![2, 3],
        );
        assert_eq!(
            loops[0].points[0].snapshot_id.as_deref(),
            Some("hysteresis_point_003")
        );
        assert_eq!(loops[0].parent_branch_id.as_deref(), Some("descending"));
        assert_eq!(loops[0].reversal_point_id, Some(2));
        assert_eq!(loops[0].return_point_id, Some(3));
        assert_eq!(
            loops[0].policy.as_deref(),
            Some("derived_from_major_loop_window")
        );
        assert_eq!(loops[0].closure_status.as_deref(), Some("open"));
        assert_eq!(loops[0].closure_error_m_parallel, Some(0.4));
        assert_eq!(loops[0].recoil_susceptibility, Some(0.008));
        assert_eq!(loops[0].minor_loop_area, Some(0.0));
        assert_eq!(
            loops[0].points[0].minor_loop_id.as_deref(),
            Some("minor_loop_001")
        );
        assert_eq!(loops[0].points[0].protocol_role.as_deref(), Some("minor"));
        assert_eq!(
            loops[0].points[0].snapshot_resource_ref.as_deref(),
            Some(
                "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id=hysteresis_point_003"
            )
        );
        assert_eq!(
            loops[0].points[0].snapshot_vector_resource_ref.as_deref(),
            Some(
                "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id=hysteresis_point_003"
            )
        );
        assert_eq!(
            loops[0].points[0].snapshot_json_artifact_ref.as_deref(),
            Some("hysteresis_snapshots/hysteresis_point_003/m.json")
        );
        assert_eq!(
            loops[0].points[0].snapshot_zarr_store_ref.as_deref(),
            Some("hysteresis.zarr")
        );
        assert_eq!(
            loops[0].points[0].snapshot_storage_format.as_deref(),
            Some("zarr_v2_json_fallback")
        );
    }

    #[test]
    fn settle_step_until_seconds_uses_positive_stage_time_when_available() {
        let step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 10000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        assert_eq!(settle_step_until_seconds(&step, 2.5e-12, None), 2.5e-12);
    }

    #[test]
    fn settle_step_until_seconds_derives_positive_time_from_max_steps() {
        let step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "run_next_algorithm".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        assert_eq!(
            settle_step_until_seconds(&step, 0.0, None),
            2000.0 * HYSTERESIS_SETTLE_STEP_DT_SECONDS
        );
    }

    #[test]
    fn direct_minimizer_settle_step_rejects_physical_time_budget() {
        let step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: Some(1e-9),
            on_non_convergence: "run_next_algorithm".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        let err = settle_step_relaxation_control(&step)
            .expect_err("direct minimizer settle steps must reject physical time");
        assert!(err.message.contains("projected_gradient_bb"));
        assert!(err.message.contains("direct minimizer"));
        assert!(err.message.contains("max_physical_time_s"));

        let mut pseudotime_step = step.clone();
        let SettleStepIR::Minimize {
            max_pseudotime_s,
            max_physical_time_s,
            ..
        } = &mut pseudotime_step
        else {
            unreachable!();
        };
        *max_pseudotime_s = Some(1e-9);
        *max_physical_time_s = None;
        let err = settle_step_relaxation_control(&pseudotime_step)
            .expect_err("direct minimizer settle steps must reject legacy pseudotime");
        assert!(err.message.contains("max_pseudotime_s"));

        let conflicting_step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 100,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: Some(1e-9),
            max_physical_time_s: Some(2e-9),
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let err = settle_step_relaxation_control(&conflicting_step)
            .expect_err("conflicting legacy aliases must reject deterministically");
        assert!(err.message.contains("max_pseudotime_s"));
        assert!(err.message.contains("max_physical_time_s"));
        assert!(err.message.contains("conflicts"));

        let tpi_step = SettleStepIR::Minimize {
            method: "tangent_plane_implicit".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: Some(1e-9),
            on_non_convergence: "run_next_algorithm".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        let err = settle_step_relaxation_control(&tpi_step)
            .expect_err("TPI settle steps must reject physical time");
        assert!(err.message.contains("tangent_plane_implicit"));
        assert!(err.message.contains("direct minimizer"));
    }

    #[test]
    fn settle_run_preserves_terminal_completion() {
        let problem = minimal_fdm_hysteresis_problem();
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");
        let pipeline = SettlePipelineIR::Sequence {
            steps: vec![SettleStepIR::Relax {
                method: "llg_overdamped".to_string(),
                alpha: 1.0,
                torque_tolerance: 1e-5,
                max_steps: 8,
                applies_to: None,
                stop_criteria: None,
                timestep_s: None,
                max_pseudotime_s: None,
                max_physical_time_s: None,
                on_non_convergence: "continue_with_warning".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            }],
        };
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;

        let run = run_settle_at_field(
            &plan.backend_plan,
            &None,
            &problem,
            &[[1.0, 0.0, 0.0]],
            [0.0, 0.0, 0.0],
            Some(HysteresisProgressContext {
                point_idx: Some(0),
                field_m_t: 0.0,
                point_role: "major",
                branch_id: None,
            }),
            Some(&pipeline),
            0.0,
            u64::MAX,
            &display,
            None,
            false,
            &mut on_step,
            &mut crate::run_performance_integration::PerformanceSession::disabled(),
        )
        .expect("settle run should complete");

        let completion = run
            .executed_run
            .result
            .completion
            .expect("settled point run should preserve terminal completion");
        assert_eq!(completion.reason, Some(StageStopReason::Torque));
        assert_eq!(completion.metric_name.as_deref(), Some("max_torque_apm"));
        assert_eq!(run.trace[0].stop_reason.as_deref(), Some("Torque"));
        assert_eq!(run.trace[0].metric_name.as_deref(), Some("max_torque_apm"));
    }

    #[test]
    fn dynamics_settle_hard_limit_reports_completed_duration() {
        let problem = minimal_fdm_hysteresis_problem();
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");
        let pipeline = SettlePipelineIR::Sequence {
            steps: vec![SettleStepIR::DynamicsSettle {
                method: "heun_dynamics_settle".to_string(),
                damping: 1.0,
                max_steps: 2,
                applies_to: None,
                stop_criteria: None,
                timestep_s: None,
                max_pseudotime_s: None,
                max_physical_time_s: None,
                on_non_convergence: "continue_with_warning".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            }],
        };
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;

        let run = run_settle_at_field(
            &plan.backend_plan,
            &None,
            &problem,
            &[[1.0, 0.0, 0.0]],
            [0.0, 0.0, 0.0],
            Some(HysteresisProgressContext {
                point_idx: Some(0),
                field_m_t: 0.0,
                point_role: "major",
                branch_id: None,
            }),
            Some(&pipeline),
            0.0,
            u64::MAX,
            &display,
            None,
            false,
            &mut on_step,
            &mut crate::run_performance_integration::PerformanceSession::disabled(),
        )
        .expect("duration settle run should complete");

        assert_eq!(run.trace[0].status, "completed_duration");
        assert_eq!(run.trace[0].stop_reason.as_deref(), Some("MaxSteps"));
        assert_eq!(
            run.executed_run
                .result
                .completion
                .as_ref()
                .and_then(|entry| entry.reason),
            Some(StageStopReason::MaxSteps)
        );
        let quality = hysteresis_point_quality(run.executed_run.result.status, &run.trace);
        assert_eq!(quality.settle_status, "completed_duration");
        assert!(!quality.has_non_converged_steps);
        assert_eq!(quality.warning_count, 0);
        assert_eq!(quality.terminal_settle_reason.as_deref(), Some("MaxSteps"));
    }

    #[test]
    fn settle_step_until_seconds_uses_step_time_limit_before_max_steps() {
        let step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 10_000,
            applies_to: None,
            stop_criteria: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
            timestep_s: Some(2e-13),
            max_pseudotime_s: Some(4e-10),
            max_physical_time_s: Some(8e-10),
        };

        assert_eq!(settle_step_until_seconds(&step, 0.0, None), 8e-10);
    }

    #[test]
    fn settle_step_until_seconds_caps_global_stage_time_by_step_time_limit() {
        let step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 10_000,
            applies_to: None,
            stop_criteria: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
            timestep_s: Some(2e-13),
            max_pseudotime_s: Some(4e-10),
            max_physical_time_s: Some(8e-10),
        };

        assert_eq!(settle_step_until_seconds(&step, 2.5e-9, None), 8e-10);
    }

    #[test]
    fn settle_step_until_seconds_caps_global_stage_time_by_step_count_budget() {
        let step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 4,
            applies_to: None,
            stop_criteria: None,
            timestep_s: Some(2e-13),
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };

        assert_eq!(settle_step_until_seconds(&step, 2.5e-9, None), 8e-13);
    }

    #[test]
    fn resolved_settle_timestep_uses_step_override_before_backend_default() {
        let step = SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 5e-5,
            energy_tolerance: 1e-20,
            max_steps: 2000,
            applies_to: None,
            stop_criteria: None,
            on_non_convergence: "run_next_algorithm".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
            timestep_s: Some(3e-13),
            max_pseudotime_s: None,
            max_physical_time_s: None,
        };
        let problem = minimal_fdm_hysteresis_problem();
        let plan = fullmag_plan::plan(&problem).expect("minimal hysteresis plan");

        assert_eq!(
            resolved_settle_timestep(&plan.backend_plan, &step, None),
            3e-13
        );
        assert_eq!(
            resolved_settle_timestep(&plan.backend_plan, &step, Some(1e-13)),
            1e-13
        );
    }

    #[test]
    fn settle_step_until_seconds_uses_retry_timestep_override() {
        let step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 1e-5,
            max_steps: 4,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "retry_with_smaller_dt".to_string(),
            retry_timestep_scale: Some(0.5),
            retry_max_attempts: Some(1),
        };

        assert_eq!(settle_step_until_seconds(&step, 0.0, Some(5e-14)), 2e-13);
        assert_eq!(settle_step_retry_timestep_scale(&step).unwrap(), 0.5);
        assert_eq!(settle_step_retry_max_attempts(&step), 1);
    }

    #[test]
    fn storage_policy_controls_hysteresis_snapshot_capture() {
        let context = |point_idx: usize, field_value_mT: f64| HysteresisSnapshotDecisionContext {
            point_idx,
            field_value_mT,
            previous_field_value_mT: None,
            next_field_value_mT: None,
            m_parallel: 0.0,
            previous_m_parallel: None,
            status: RunStatus::Completed,
            non_converged: false,
        };
        let none = fullmag_ir::HysteresisStorageIR {
            scalar_history: true,
            magnetization: "none".to_string(),
            every_n: 1,
            key_events: false,
            key_event_threshold_dm: 0.02,
        };
        assert!(!should_store_hysteresis_snapshot(
            Some(&none),
            context(0, 0.0)
        ));

        let every_step = fullmag_ir::HysteresisStorageIR {
            magnetization: "every_step".to_string(),
            ..none.clone()
        };
        assert!(should_store_hysteresis_snapshot(
            Some(&every_step),
            context(7, 100.0)
        ));

        let every_n = fullmag_ir::HysteresisStorageIR {
            magnetization: "every_n".to_string(),
            every_n: 3,
            ..none.clone()
        };
        assert!(should_store_hysteresis_snapshot(
            Some(&every_n),
            context(0, 100.0)
        ));
        assert!(!should_store_hysteresis_snapshot(
            Some(&every_n),
            context(1, 50.0)
        ));
        assert!(should_store_hysteresis_snapshot(
            Some(&every_n),
            context(3, -50.0)
        ));

        let key_events = fullmag_ir::HysteresisStorageIR {
            magnetization: "key_events".to_string(),
            key_events: true,
            key_event_threshold_dm: 0.02,
            ..none
        };
        assert!(should_store_hysteresis_snapshot(
            Some(&key_events),
            context(4, 0.0)
        ));
        assert!(should_store_hysteresis_snapshot(
            Some(&key_events),
            HysteresisSnapshotDecisionContext {
                point_idx: 1,
                field_value_mT: 100.0,
                previous_field_value_mT: Some(50.0),
                next_field_value_mT: Some(50.0),
                m_parallel: 0.0,
                previous_m_parallel: Some(0.0),
                status: RunStatus::Completed,
                non_converged: false,
            }
        ));
        assert!(should_store_hysteresis_snapshot(
            Some(&key_events),
            HysteresisSnapshotDecisionContext {
                point_idx: 2,
                field_value_mT: 25.0,
                previous_field_value_mT: Some(50.0),
                next_field_value_mT: Some(0.0),
                m_parallel: 0.05,
                previous_m_parallel: Some(0.0),
                status: RunStatus::Completed,
                non_converged: false,
            }
        ));
        assert!(should_store_hysteresis_snapshot(
            Some(&key_events),
            HysteresisSnapshotDecisionContext {
                point_idx: 3,
                field_value_mT: 75.0,
                previous_field_value_mT: Some(50.0),
                next_field_value_mT: Some(100.0),
                m_parallel: 0.0,
                previous_m_parallel: Some(0.0),
                status: RunStatus::Failed,
                non_converged: false,
            }
        ));
        assert!(should_store_hysteresis_snapshot(
            Some(&key_events),
            HysteresisSnapshotDecisionContext {
                point_idx: 4,
                field_value_mT: 75.0,
                previous_field_value_mT: Some(50.0),
                next_field_value_mT: Some(100.0),
                m_parallel: 0.0,
                previous_m_parallel: Some(0.0),
                status: RunStatus::Completed,
                non_converged: true,
            }
        ));
        assert!(!should_store_hysteresis_snapshot(
            Some(&key_events),
            HysteresisSnapshotDecisionContext {
                point_idx: 6,
                field_value_mT: 75.0,
                previous_field_value_mT: Some(50.0),
                next_field_value_mT: Some(100.0),
                m_parallel: 0.01,
                previous_m_parallel: Some(0.0),
                status: RunStatus::Completed,
                non_converged: false,
            }
        ));
    }

    #[test]
    fn initial_protocol_resolves_preparation_field_for_saturation_start() {
        let saturation = fullmag_ir::SaturationProbeIR {
            mode: "auto".to_string(),
            max_field_mT: 350.0,
            susceptibility_threshold: 1e-3,
            transverse_threshold: 1e-2,
            on_failure: "continue_with_warning".to_string(),
        };

        assert_eq!(
            hysteresis_preparation_field_mT(
                "positive_saturation",
                Some(&saturation),
                &[100.0, 0.0, -100.0],
            ),
            Some(350.0),
        );
        assert_eq!(
            hysteresis_preparation_field_mT(
                "negative_saturation",
                Some(&saturation),
                &[100.0, 0.0, -100.0],
            ),
            Some(-350.0),
        );
        assert_eq!(
            hysteresis_preparation_field_mT("positive_saturation", None, &[120.0, 40.0, -80.0],),
            Some(120.0),
        );
        assert_eq!(
            hysteresis_preparation_field_mT("zero_field_relaxed", None, &[120.0, 40.0, -80.0]),
            Some(0.0),
        );
        assert_eq!(
            hysteresis_preparation_field_mT("as_authored", Some(&saturation), &[120.0]),
            None,
        );
    }

    #[test]
    fn hysteresis_metrics_do_not_claim_saturation_without_probe_evidence() {
        let saturation = fullmag_ir::SaturationProbeIR {
            mode: "auto".to_string(),
            max_field_mT: 350.0,
            susceptibility_threshold: 1e-3,
            transverse_threshold: 1e-2,
            on_failure: "continue_with_warning".to_string(),
        };
        let points = vec![
            test_hysteresis_point(0, 100.0, 1.0, None),
            test_hysteresis_point(1, -100.0, -1.0, None),
        ];

        let as_authored = calculate_metrics(&points, "as_authored", None, None);
        assert_eq!(as_authored.saturation_status, "not_requested");
        assert_eq!(as_authored.saturation_preparation_field_mT, None);
        assert_eq!(
            as_authored.magnetization_average_weighting,
            "uniform_sample_average"
        );

        let positive_saturation = calculate_metrics(
            &points,
            "positive_saturation",
            Some(&saturation),
            Some(350.0),
        );
        assert_eq!(
            positive_saturation.saturation_status,
            "preparation_applied_unverified",
        );
        assert_eq!(
            positive_saturation.saturation_preparation_field_mT,
            Some(350.0),
        );

        let negative_saturation =
            calculate_metrics(&points, "negative_saturation", None, Some(-100.0));
        assert_eq!(
            negative_saturation.saturation_status,
            "preparation_from_schedule_unverified",
        );
        assert_eq!(
            negative_saturation.saturation_preparation_field_mT,
            Some(-100.0),
        );
    }

    #[test]
    fn saturation_probe_classification_uses_thresholds_and_limit_status() {
        let probe = fullmag_ir::SaturationProbeIR {
            mode: "auto".to_string(),
            max_field_mT: 300.0,
            susceptibility_threshold: 1e-3,
            transverse_threshold: 1e-2,
            on_failure: "continue_with_warning".to_string(),
        };
        let mut points = vec![
            HysteresisSaturationProbePoint {
                probe_index: 0,
                field_value_mT: 200.0,
                m_parallel: 0.998,
                m_transverse: 0.004,
                torque: Some(1.0),
                status: "converged".to_string(),
            },
            HysteresisSaturationProbePoint {
                probe_index: 1,
                field_value_mT: 300.0,
                m_parallel: 0.999,
                m_transverse: 0.004,
                torque: Some(1.0),
                status: "converged".to_string(),
            },
        ];

        assert_eq!(
            classify_hysteresis_saturation_probe(&points, &probe).0,
            "saturated",
        );
        points[1].status = "completed".to_string();
        assert_eq!(
            classify_hysteresis_saturation_probe(&points, &probe).0,
            "saturated",
        );

        points[1].m_parallel = 0.97;
        assert_eq!(
            classify_hysteresis_saturation_probe(&points, &probe).0,
            "probably_saturated",
        );

        points[1].m_transverse = 0.05;
        assert_eq!(
            classify_hysteresis_saturation_probe(&points, &probe).0,
            "capped_by_limit",
        );
    }

    #[test]
    fn stored_hysteresis_snapshot_contains_vector_magnetization_payload() {
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-snapshot-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let magnetization = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

        write_hysteresis_magnetization_snapshot(
            &output_dir,
            "hysteresis_point_002",
            1,
            25.0,
            [2, 1, 1],
            &magnetization,
            "uniform_sample_average",
            None,
            "every_step",
            HysteresisSnapshotIndexMetadata {
                branch_id: Some("descending"),
                protocol_role: Some("major_descending"),
            },
        )
        .expect("snapshot write should succeed");

        let payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                output_dir.join("hysteresis_snapshots/hysteresis_point_002/m.json"),
            )
            .expect("snapshot file should exist"),
        )
        .expect("snapshot file should be valid JSON");
        assert_eq!(payload["quantity_id"], "m");
        assert_eq!(payload["snapshot_id"], "hysteresis_point_002");
        assert_eq!(
            payload["layout"]["grid_cells"],
            serde_json::json!([2, 1, 1])
        );
        assert_eq!(
            payload["values"],
            serde_json::json!([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])
        );
        let zarray: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis.zarr/fields/m/.zarray"))
                .expect("Zarr metadata should exist"),
        )
        .expect("Zarr metadata should be valid JSON");
        let root_zattrs: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis.zarr/.zattrs"))
                .expect("Zarr root attrs should exist"),
        )
        .expect("Zarr root attrs should be valid JSON");
        let field_zattrs: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis.zarr/fields/m/.zattrs"))
                .expect("Zarr field attrs should exist"),
        )
        .expect("Zarr field attrs should be valid JSON");
        assert_eq!(
            root_zattrs["magnetization_average_weighting"],
            "uniform_sample_average"
        );
        assert_eq!(
            field_zattrs["magnetization_average_weighting"],
            "uniform_sample_average"
        );
        assert_eq!(root_zattrs["magnetization_storage_policy"], "every_step");
        assert_eq!(field_zattrs["magnetization_storage_policy"], "every_step");
        assert_eq!(zarray["shape"], serde_json::json!([1, 3, 2]));
        assert_eq!(zarray["chunks"], serde_json::json!([1, 3, 2]));
        assert_eq!(zarray["dtype"], "<f8");
        let samples =
            std::fs::read_to_string(output_dir.join("hysteresis.zarr/fields/m/samples.csv"))
                .expect("Zarr sample index should exist");
        assert!(samples.contains("hysteresis_point_002"));
        assert!(samples.contains("sample_index,snapshot_id,point_id,field_value_mT,quantity_id,chunk_key,grid_x,grid_y,cell_count,grid_z,component_count,dtype,branch_id,protocol_role,mesh_identity,field_revision"));
        assert!(samples.contains(",descending,major_descending,grid:2x1x1;cells:2,1"));
        let point_index = std::fs::read_to_string(output_dir.join("hysteresis.zarr/points.csv"))
            .expect("Zarr root point index should exist");
        assert!(point_index.contains("hysteresis_point_002"));
        assert!(point_index.contains("fields/m/0.0.0"));
        assert!(point_index.contains(",descending,major_descending,grid:2x1x1;cells:2,1"));
        let chunk = std::fs::read(output_dir.join("hysteresis.zarr/fields/m/0.0.0"))
            .expect("Zarr chunk should exist");
        let values = chunk
            .chunks_exact(8)
            .map(|bytes| {
                let mut array = [0_u8; 8];
                array.copy_from_slice(bytes);
                f64::from_le_bytes(array)
            })
            .collect::<Vec<_>>();
        assert_eq!(values, vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

        std::fs::remove_dir_all(output_dir)
            .expect("temporary artifact directory should be removed");
    }

    #[test]
    fn stored_hysteresis_snapshot_records_average_weights_for_weighted_playback() {
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-weighted-snapshot-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let magnetization = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]];
        let weights = vec![2.0, 6.0, 0.0];

        write_hysteresis_magnetization_snapshot(
            &output_dir,
            "hysteresis_point_003",
            2,
            -25.0,
            [3, 1, 1],
            &magnetization,
            "moment_weighted_fem_p1_lumped_ms_volume",
            Some(weights.as_slice()),
            "every_step",
            HysteresisSnapshotIndexMetadata::default(),
        )
        .expect("weighted snapshot write should succeed");

        let root_zattrs: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis.zarr/.zattrs"))
                .expect("Zarr root attrs should exist"),
        )
        .expect("Zarr root attrs should be valid JSON");
        let field_zattrs: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis.zarr/fields/m/.zattrs"))
                .expect("Zarr field attrs should exist"),
        )
        .expect("Zarr field attrs should be valid JSON");
        assert_eq!(
            root_zattrs["average_weights_ref"],
            "fields/m/average_weights"
        );
        assert_eq!(field_zattrs["average_weights_ref"], "average_weights");

        let weights_zarray: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                output_dir.join("hysteresis.zarr/fields/m/average_weights/.zarray"),
            )
            .expect("average weights Zarr metadata should exist"),
        )
        .expect("average weights Zarr metadata should be valid JSON");
        assert_eq!(weights_zarray["shape"], serde_json::json!([3]));
        assert_eq!(weights_zarray["dtype"], "<f8");
        let weight_chunk =
            std::fs::read(output_dir.join("hysteresis.zarr/fields/m/average_weights/0"))
                .expect("average weights chunk should exist");
        let weight_values = weight_chunk
            .chunks_exact(8)
            .map(|bytes| {
                let mut array = [0_u8; 8];
                array.copy_from_slice(bytes);
                f64::from_le_bytes(array)
            })
            .collect::<Vec<_>>();
        assert_eq!(weight_values, weights);

        std::fs::remove_dir_all(output_dir)
            .expect("temporary artifact directory should be removed");
    }

    #[test]
    fn checkpoint_initial_state_loads_hysteresis_zarr_snapshot() {
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-checkpoint-zarr-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let checkpoint_m = vec![[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]];
        write_hysteresis_magnetization_snapshot(
            &output_dir,
            "hysteresis_point_007",
            6,
            -15.0,
            [2, 1, 1],
            &checkpoint_m,
            "uniform_sample_average",
            None,
            "every_step",
            HysteresisSnapshotIndexMetadata::default(),
        )
        .expect("checkpoint fixture should be written");

        let loaded = load_hysteresis_checkpoint_magnetization(
            &output_dir,
            "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id=hysteresis_point_007",
            checkpoint_m.len(),
        )
        .expect("checkpoint state should load from Zarr snapshot");

        assert_eq!(loaded, checkpoint_m);

        std::fs::remove_dir_all(output_dir)
            .expect("temporary artifact directory should be removed");
    }

    #[test]
    fn checkpoint_initial_state_seeds_hysteresis_runtime() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            initial_protocol,
            initial_state_ref,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![0.0]);
            *initial_protocol = "checkpoint".to_string();
            *initial_state_ref = Some("hysteresis_point_009".to_string());
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-3,
                    max_steps: 1,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-checkpoint-runtime-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let _ = std::fs::remove_dir_all(&output_dir);
        write_hysteresis_magnetization_snapshot(
            &output_dir,
            "hysteresis_point_009",
            8,
            0.0,
            [1, 1, 1],
            &[[0.0, 0.0, 1.0]],
            "uniform_sample_average",
            None,
            "every_step",
            HysteresisSnapshotIndexMetadata::default(),
        )
        .expect("checkpoint fixture should be written");

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("checkpoint hysteresis run should complete");

        let points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("hysteresis points should be written"),
        )
        .expect("hysteresis points should decode");

        assert_eq!(points.len(), 1);
        assert!(
            points[0].m_parallel > 0.9,
            "checkpoint z-oriented magnetization should seed the OOP point, got {:?}",
            points[0]
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn progress_artifact_writer_publishes_partial_points_with_snapshot_refs() {
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-progress-artifact-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos(),
        ));
        let points = vec![test_hysteresis_point(
            0,
            25.0,
            0.8,
            Some("hysteresis_point_001"),
        )];
        let metrics = calculate_metrics(&points, "major_loop", None, None);
        let settle_trace = vec![HysteresisSettleTraceEntry {
            point_id: Some(0),
            protocol_role: Some("major".to_string()),
            field_value_mT: 25.0,
            step_index: 0,
            solver_steps: Some(12),
            solve_wall_time_ns: Some(3456),
            algorithm_id: "relax:0".to_string(),
            method: "llg_overdamped".to_string(),
            status: "Completed".to_string(),
            stop_reason: Some("Completed".to_string()),
            metric_name: None,
            metric_value: None,
            threshold: None,
            fallback_reason: None,
            retry_attempt: 0,
            resolved_timestep_s: Some(HYSTERESIS_SETTLE_STEP_DT_SECONDS),
            resolved_parameters: Some(serde_json::json!({
                "kind": "relax",
                "method": "llg_overdamped",
                "resolved_timestep_s": HYSTERESIS_SETTLE_STEP_DT_SECONDS
            })),
            torque: Some(1e-6),
            energy: Some(-1e-18),
        }];

        write_hysteresis_progress_artifacts(
            &output_dir,
            &points,
            &metrics,
            &settle_trace,
            None,
            Some("stage-000"),
        )
        .expect("progress artifacts should be written");

        let points_payload: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("points artifact should exist"),
        )
        .expect("points artifact should be valid JSON");
        assert_eq!(
            points_payload[0]["snapshot_resource_ref"],
            "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id=hysteresis_point_001&stage_id=stage-000",
        );
        assert_eq!(
            points_payload[0]["snapshot_vector_resource_ref"],
            "/v2/sessions/current/data/fields/m/samples/vector?component=full&scope_kind=full&snapshot_id=hysteresis_point_001&stage_id=stage-000",
        );
        assert_eq!(
            points_payload[0]["snapshot_json_artifact_ref"],
            "hysteresis_snapshots/hysteresis_point_001/m.json",
        );
        assert_eq!(
            points_payload[0]["snapshot_zarr_store_ref"],
            "hysteresis.zarr"
        );
        assert_eq!(
            points_payload[0]["snapshot_storage_format"],
            "zarr_v2_json_fallback",
        );
        assert!(output_dir.join("hysteresis_metrics.json").exists());
        let trace: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("hysteresis_settle_trace.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(trace[0]["solver_steps"], 12);
        assert_eq!(trace[0]["solve_wall_time_ns"], 3456);

        std::fs::remove_dir_all(output_dir)
            .expect("temporary artifact directory should be removed");
    }

    #[test]
    fn adaptive_refinement_artifact_proposes_zero_and_high_susceptibility_points() {
        let points = vec![
            test_hysteresis_point(0, 10.0, 0.8, None),
            test_hysteresis_point(1, -10.0, -0.2, None),
        ];
        let policy = AdaptiveRefinementIR {
            kind: "adaptive_refinement".to_string(),
            enabled: true,
            max_passes: 2,
            max_insertions_per_pass: 8,
            dm_dh_threshold_per_mT: 0.01,
            max_step_mT: 5.0,
            min_step_mT: 0.1,
            include_zero_crossings: true,
            include_high_susceptibility: true,
            include_in_metrics: false,
        };

        let artifact = build_hysteresis_adaptive_refinement_artifact(Some(&policy), &points)
            .expect("adaptive policy should produce an artifact");

        assert_eq!(artifact.status, "proposed");
        assert!(artifact.candidates.iter().any(|candidate| same_field_value(
            candidate.field_value_mT,
            0.0
        ) && candidate.reasons
            == ["zero_crossing"]));
        assert!(artifact.candidates.iter().any(|candidate| {
            candidate
                .reasons
                .iter()
                .any(|reason| reason == "high_susceptibility")
        }));
    }

    #[test]
    fn adaptive_refinement_runtime_computes_branch_points_and_snapshots() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            adaptive_refinement,
            storage,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![10.0, -10.0]);
            *adaptive_refinement = Some(AdaptiveRefinementIR {
                kind: "adaptive_refinement".to_string(),
                enabled: true,
                max_passes: 1,
                max_insertions_per_pass: 4,
                dm_dh_threshold_per_mT: 10.0,
                max_step_mT: 5.0,
                min_step_mT: 0.1,
                include_zero_crossings: true,
                include_high_susceptibility: false,
                include_in_metrics: true,
            });
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-adaptive-runtime-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("adaptive refinement hysteresis run should complete");

        let artifact_json =
            std::fs::read_to_string(output_dir.join("hysteresis_adaptive_refinement.json"))
                .expect("adaptive artifact should be written");
        let artifact: HysteresisAdaptiveRefinementArtifact =
            serde_json::from_str(&artifact_json).expect("adaptive artifact should decode");
        let major_points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_points.json"))
                .expect("major points should be written"),
        )
        .expect("major points should decode");
        let metrics: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_metrics.json"))
                .expect("metrics should be written"),
        )
        .expect("metrics should decode");

        assert_eq!(artifact.status, "computed");
        assert!(
            !artifact.points.is_empty(),
            "adaptive refinement should compute at least one branch point"
        );
        assert_eq!(major_points.len(), 2);
        assert_eq!(
            metrics.convergence_quality_summary.total_points,
            major_points.len() + artifact.points.len()
        );
        assert_eq!(artifact.points[0].adaptive_inserted, Some(true));
        assert!(artifact.points[0]
            .refinement_reason
            .as_ref()
            .is_some_and(|reasons| reasons.iter().any(|reason| reason == "zero_crossing")));
        assert!(artifact.points[0].snapshot_id.is_some());
        assert_eq!(
            artifact.points[0].snapshot_vector_resource_ref.as_deref(),
            artifact.points[0].snapshot_resource_ref.as_deref()
        );
        assert!(artifact.points[0].snapshot_json_artifact_ref.is_some());
        assert_eq!(
            artifact.points[0].snapshot_zarr_store_ref.as_deref(),
            Some("hysteresis.zarr")
        );
        assert_eq!(
            artifact.points[0].snapshot_storage_format.as_deref(),
            Some("zarr_v2_json_fallback")
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn adaptive_refinement_runtime_runs_multiple_passes_until_policy_limit() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_values_mT,
            adaptive_refinement,
            storage,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(vec![10.0, -10.0]);
            *adaptive_refinement = Some(AdaptiveRefinementIR {
                kind: "adaptive_refinement".to_string(),
                enabled: true,
                max_passes: 2,
                max_insertions_per_pass: 4,
                dm_dh_threshold_per_mT: 10.0,
                max_step_mT: 3.0,
                min_step_mT: 0.1,
                include_zero_crossings: true,
                include_high_susceptibility: false,
                include_in_metrics: true,
            });
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "none".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.02,
            });
        } else {
            panic!("minimal problem must be hysteresis");
        }
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-hysteresis-adaptive-multipass-runtime-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&output_dir);

        crate::run_problem_with_callback(&problem, 0.0, &output_dir, 1, |_| StepAction::Continue)
            .expect("multi-pass adaptive refinement hysteresis run should complete");

        let artifact_json =
            std::fs::read_to_string(output_dir.join("hysteresis_adaptive_refinement.json"))
                .expect("adaptive artifact should be written");
        let artifact: HysteresisAdaptiveRefinementArtifact =
            serde_json::from_str(&artifact_json).expect("adaptive artifact should decode");
        let metrics: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(output_dir.join("hysteresis_metrics.json"))
                .expect("metrics should be written"),
        )
        .expect("metrics should decode");

        assert_eq!(artifact.max_passes, 2);
        assert_eq!(
            artifact
                .candidates
                .iter()
                .filter(|candidate| candidate.pass_index == 1)
                .count(),
            4
        );
        assert!(
            artifact
                .candidates
                .iter()
                .any(|candidate| candidate.pass_index == 2),
            "multi-pass scheduler must propose second-pass candidates: {:?}",
            artifact.candidates
        );
        assert!(artifact
            .candidates
            .iter()
            .all(|candidate| candidate.status == "computed"));
        assert_eq!(artifact.points.len(), artifact.candidates.len());
        let candidate_ids = artifact
            .candidates
            .iter()
            .map(|candidate| candidate.candidate_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(candidate_ids.len(), artifact.candidates.len());
        let point_ids = artifact
            .points
            .iter()
            .map(|point| point.point_id)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(point_ids.len(), artifact.points.len());
        assert!(artifact
            .candidates
            .iter()
            .filter(|candidate| candidate.pass_index == 2)
            .any(|candidate| artifact.points.iter().any(|point| {
                point.point_id == candidate.parent_left_point_id
                    && point.adaptive_inserted == Some(true)
            })));
        assert!(
            artifact.candidates.iter().all(|candidate| {
                artifact.points.iter().any(|point| {
                    same_field_value(point.field_value_mT, candidate.field_value_mT)
                        && point.refinement_parent_left_point_id
                            == Some(candidate.parent_left_point_id)
                        && point.refinement_parent_right_point_id
                            == Some(candidate.parent_right_point_id)
                        && point.refinement_reason.as_ref() == Some(&candidate.reasons)
                })
            }),
            "every computed candidate should have a matching adaptive point"
        );
        assert_eq!(
            metrics.convergence_quality_summary.total_points,
            2 + artifact.points.len()
        );

        let _ = std::fs::remove_dir_all(&output_dir);
    }

    #[test]
    fn persistent_hysteresis_session_contract_invariants() {
        let mut session = HysteresisBackendSession::new();
        assert_eq!(session.stats(), HysteresisBackendSessionStats::default());
        session.clear_fdm();
        session.clear_fem();
        assert_eq!(session.stats(), HysteresisBackendSessionStats::default());

        let source = include_str!("hysteresis.rs");
        let prod = source
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .expect("production source before tests");
        assert!(
            prod.contains("backend_session.fdm_cuda.execute_cuda_fdm("),
            "CUDA FDM hysteresis settle path must reuse PersistentCudaFdmSession"
        );
        assert!(
            prod.contains("backend_session.fem_native.execute_relax_with_context("),
            "Native FEM hysteresis settle path must reuse PersistentNativeFemSession"
        );
    }

    #[cfg(any(feature = "cuda", feature = "fem-gpu", feature = "fem-native"))]
    fn max_vec3_diff(lhs: &[[f64; 3]], rhs: &[[f64; 3]]) -> f64 {
        assert_eq!(lhs.len(), rhs.len(), "magnetization vector length mismatch");
        lhs.iter()
            .zip(rhs.iter())
            .flat_map(|(a, b)| a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()))
            .fold(0.0_f64, f64::max)
    }

    #[cfg(any(feature = "cuda", feature = "fem-gpu", feature = "fem-native"))]
    fn two_step_mixed_settle_pipeline() -> SettlePipelineIR {
        SettlePipelineIR::Sequence {
            steps: vec![
                SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 1.0e-6,
                    energy_tolerance: 1.0e-24,
                    max_steps: 3,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "run_next_algorithm".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-6,
                    max_steps: 3,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
            ],
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn cuda_fdm_hysteresis_reuses_persistent_backend_with_exact_parity() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            return;
        }
        let field_values = vec![150.0, 50.0, -50.0, -150.0];
        let pipeline = two_step_mixed_settle_pipeline();
        let mut problem = minimal_fdm_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "gpu", "precision": "double"}),
        );
        problem.geometry = fullmag_ir::GeometryIR {
            entries: vec![fullmag_ir::GeometryEntryIR::Box {
                name: "cell".to_string(),
                size: [8.0e-9, 8.0e-9, 2.0e-9],
            }],
        };
        problem.magnets[0].initial_magnetization = Some(fullmag_ir::InitialMagnetizationIR::Uniform {
            value: [0.6, 0.2, 0.774_596_669_241_483_4],
        });
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: Default::default(),
            },
        ];
        if let StudyIR::Hysteresis {
            field_values_mT,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(field_values.clone());
            *settle_pipeline = Some(pipeline.clone());
        }

        let plan = fullmag_plan::plan(&problem).expect("plan CUDA FDM hysteresis");
        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        let persistent_result = run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("persistent CUDA FDM hysteresis sweep should succeed");

        let stats_after_sweep = session.stats();
        assert_eq!(
            stats_after_sweep.fdm_cuda_create_count, 1,
            "CUDA FDM backend must be created once across the entire sweep"
        );
        assert_eq!(
            stats_after_sweep.fdm_cuda_reuse_count, 7,
            "all subsequent field points and settle steps must reuse the persistent CUDA handle"
        );
        assert_eq!(
            stats_after_sweep.fdm_cuda_magnetization_upload_count, 1,
            "continuous sweep must not re-upload resident magnetization between field points"
        );
        assert_eq!(
            stats_after_sweep.fdm_cuda_magnetization_upload_skipped_count, 7,
            "every reused settle step continuing from resident m must skip H2D upload"
        );

        let persistent_points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.path().join("hysteresis_points.json"))
                .expect("read hysteresis_points.json"),
        )
        .expect("decode hysteresis_points.json");
        assert_eq!(persistent_points.len(), field_values.len());

        // Reference execution: fresh backend per settle step (via run_settle_at_field).
        let BackendPlanIR::Fdm(ref fdm_plan) = plan.backend_plan else {
            panic!("expected FDM plan");
        };
        let averaging = hysteresis_averaging_context(&plan.backend_plan);
        let mut ref_m = fdm_plan.initial_magnetization.clone();
        for (idx, field_mT) in field_values.iter().copied().enumerate() {
            let h_apm = field_mT_to_h_apm(field_mT);
            let mut ref_perf = crate::run_performance_integration::PerformanceSession::disabled();
            let mut ref_on_step = |_| StepAction::Continue;
            let ref_run = run_settle_at_field(
                &plan.backend_plan,
                &None,
                &problem,
                &ref_m,
                [0.0, 0.0, h_apm],
                Some(HysteresisProgressContext {
                    point_idx: Some(idx),
                    field_m_t: field_mT,
                    point_role: "major",
                    branch_id: None,
                }),
                Some(&pipeline),
                0.0,
                u64::MAX,
                &display,
                None,
                false,
                &mut ref_on_step,
                &mut ref_perf,
            )
            .expect("fresh-backend reference settle should succeed");
            ref_m = ref_run.executed_run.result.final_magnetization;
            let ref_avg = average_hysteresis_magnetization(&ref_m, &averaging);
            for c in 0..3 {
                assert!(
                    (persistent_points[idx].m_avg[c] - ref_avg[c]).abs() < 1.0e-11,
                    "point {idx} component {c} mismatch: persistent={} reference={}",
                    persistent_points[idx].m_avg[c],
                    ref_avg[c]
                );
            }
        }
        assert!(
            max_vec3_diff(&persistent_result.final_magnetization, &ref_m) < 1.0e-11,
            "final magnetization must match fresh-backend trajectory"
        );

        // Rollback / branch jump with a divergent starting magnetization must
        // keep reusing the persistent backend while uploading the new m once.
        let jumped_m = vec![[0.0, 0.8, 0.6]; ref_m.len()];
        let jump_h = [0.0, 0.0, field_mT_to_h_apm(25.0)];
        let mut perf = crate::run_performance_integration::PerformanceSession::disabled();
        let persistent_jump = run_settle_at_field_with_session(
            &plan.backend_plan,
            &None,
            &problem,
            &jumped_m,
            jump_h,
            None,
            Some(&pipeline),
            0.0,
            u64::MAX,
            &display,
            None,
            false,
            &mut on_step,
            &mut perf,
            &mut session,
        )
        .expect("divergent-start persistent settle should succeed");
        let fresh_jump = run_settle_at_field(
            &plan.backend_plan,
            &None,
            &problem,
            &jumped_m,
            jump_h,
            None,
            Some(&pipeline),
            0.0,
            u64::MAX,
            &display,
            None,
            false,
            &mut on_step,
            &mut perf,
        )
        .expect("divergent-start fresh settle should succeed");
        let stats_after_jump = session.stats();
        assert_eq!(stats_after_jump.fdm_cuda_create_count, 1);
        assert_eq!(stats_after_jump.fdm_cuda_reuse_count, 9);
        assert_eq!(stats_after_jump.fdm_cuda_magnetization_upload_count, 2);
        assert_eq!(stats_after_jump.fdm_cuda_magnetization_upload_skipped_count, 8);
        assert!(
            max_vec3_diff(
                &persistent_jump.executed_run.result.final_magnetization,
                &fresh_jump.executed_run.result.final_magnetization,
            ) < 1.0e-11,
            "divergent-start persistent settle must match fresh backend"
        );
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    fn minimal_fem_hysteresis_problem(
        device: &str,
        field_values: Vec<f64>,
        pipeline: SettlePipelineIR,
    ) -> ProblemIR {
        let mut problem = minimal_fdm_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device, "precision": "double"}),
        );
        problem.geometry = fullmag_ir::GeometryIR {
            entries: vec![fullmag_ir::GeometryEntryIR::Box {
                name: "tet_sample".to_string(),
                size: [5.0e-9, 5.0e-9, 5.0e-9],
            }],
        };
        problem.regions = vec![fullmag_ir::RegionIR {
            name: "tet_sample".to_string(),
            geometry: "tet_sample".to_string(),
        }];
        problem.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("tet_sample".to_string()),
            name: "tet_sample".to_string(),
            region: "tet_sample".to_string(),
            material: "Py".to_string(),
            absorbing_boundary: None,
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [0.6, 0.2, 0.774_596_669_241_483_4],
            }),
        }];
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        if let Some(material) = problem.materials.first_mut() {
            material.uniaxial_anisotropy = Some(2.0e5);
            material.anisotropy_axis = Some([1.0, 0.0, 0.0]);
        }
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(fullmag_ir::FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 5.0e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
                geometry_name: "tet_sample".to_string(),
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(fullmag_ir::MeshIR::from_legacy_tet4(
                    "tet_sample".to_string(),
                    vec![
                        [0.0, 0.0, 0.0],
                        [5.0e-9, 0.0, 0.0],
                        [0.0, 5.0e-9, 0.0],
                        [0.0, 0.0, 5.0e-9],
                        [5.0e-9, 5.0e-9, 5.0e-9],
                    ],
                    vec![[0, 1, 2, 3], [1, 2, 3, 4]],
                    vec![1, 1],
                    vec![
                        [0, 1, 2],
                        [0, 1, 3],
                        [0, 2, 3],
                        [1, 2, 4],
                        [1, 3, 4],
                        [2, 3, 4],
                    ],
                    vec![1; 6],
                    Vec::new(),
                    Vec::new(),
                    std::collections::HashMap::new(),
                )),
            }],
            fem_domain_mesh_asset: None,
        });
        if let StudyIR::Hysteresis {
            field_values_mT,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(field_values);
            *settle_pipeline = Some(pipeline);
        }
        problem
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    fn fem_hysteresis_runtime_lock() -> std::sync::MutexGuard<'static, ()> {
        // MFEM Device / HYPRE runtime configuration is process-global, so
        // serialize CPU and GPU native FEM hysteresis tests under parallel cargo test.
        static FEM_HYSTERESIS_RUNTIME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        FEM_HYSTERESIS_RUNTIME_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    fn assert_fem_hysteresis_persistent_reuse_and_parity(device: &str) {
        let _runtime_guard = fem_hysteresis_runtime_lock();
        let field_values = vec![150.0, 50.0, -50.0, -150.0];
        let pipeline = two_step_mixed_settle_pipeline();
        let problem = minimal_fem_hysteresis_problem(device, field_values.clone(), pipeline.clone());
        let plan = fullmag_plan::plan(&problem).expect("plan native FEM hysteresis");
        let BackendPlanIR::Fem(ref fem_plan) = plan.backend_plan else {
            panic!("expected FEM plan");
        };
        let stage_asset = crate::types::StageFemMeshAsset::build_from_fem_plan(fem_plan);
        let fem_generation_id = Some(stage_asset.identity.generation_id().to_string());

        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        let persistent_result = run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            Some(&stage_asset.identity),
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("persistent native FEM hysteresis sweep should succeed");

        let stats_after_sweep = session.stats();
        assert_eq!(
            stats_after_sweep.fem_native_create_count, 1,
            "native FEM ({device}) backend must be created once across the entire sweep"
        );
        assert_eq!(
            stats_after_sweep.fem_native_reuse_count, 7,
            "all subsequent FEM ({device}) field points and settle steps must reuse the handle"
        );
        assert_eq!(
            stats_after_sweep.fem_native_magnetization_upload_count, 1,
            "continuous FEM ({device}) sweep must not re-upload resident magnetization"
        );
        assert_eq!(
            stats_after_sweep.fem_native_magnetization_upload_skipped_count, 7,
            "every reused FEM ({device}) settle step continuing from resident m must skip upload"
        );

        let persistent_points: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(output_dir.path().join("hysteresis_points.json"))
                .expect("read hysteresis_points.json"),
        )
        .expect("decode hysteresis_points.json");
        assert_eq!(persistent_points.len(), field_values.len());

        let averaging = hysteresis_averaging_context(&plan.backend_plan);
        let mut ref_m = fem_plan.initial_magnetization.clone();
        for (idx, field_mT) in field_values.iter().copied().enumerate() {
            let h_apm = field_mT_to_h_apm(field_mT);
            let mut ref_perf = crate::run_performance_integration::PerformanceSession::disabled();
            let mut ref_on_step = |_| StepAction::Continue;
            let ref_run = run_settle_at_field(
                &plan.backend_plan,
                &fem_generation_id,
                &problem,
                &ref_m,
                [0.0, 0.0, h_apm],
                Some(HysteresisProgressContext {
                    point_idx: Some(idx),
                    field_m_t: field_mT,
                    point_role: "major",
                    branch_id: None,
                }),
                Some(&pipeline),
                0.0,
                u64::MAX,
                &display,
                None,
                false,
                &mut ref_on_step,
                &mut ref_perf,
            )
            .expect("fresh-backend FEM reference settle should succeed");
            ref_m = ref_run.executed_run.result.final_magnetization;
            let ref_avg = average_hysteresis_magnetization(&ref_m, &averaging);
            for c in 0..3 {
                assert!(
                    (persistent_points[idx].m_avg[c] - ref_avg[c]).abs() < 1.0e-11,
                    "FEM ({device}) point {idx} component {c} mismatch: persistent={} reference={}",
                    persistent_points[idx].m_avg[c],
                    ref_avg[c]
                );
            }
        }
        assert!(
            max_vec3_diff(&persistent_result.final_magnetization, &ref_m) < 1.0e-11,
            "FEM ({device}) final magnetization must match fresh-backend trajectory"
        );

        let jumped_m = vec![[0.0, 0.8, 0.6]; ref_m.len()];
        let jump_h = [0.0, 0.0, field_mT_to_h_apm(25.0)];
        let mut perf = crate::run_performance_integration::PerformanceSession::disabled();
        let persistent_jump = run_settle_at_field_with_session(
            &plan.backend_plan,
            &fem_generation_id,
            &problem,
            &jumped_m,
            jump_h,
            None,
            Some(&pipeline),
            0.0,
            u64::MAX,
            &display,
            None,
            false,
            &mut on_step,
            &mut perf,
            &mut session,
        )
        .expect("divergent-start persistent FEM settle should succeed");
        let fresh_jump = run_settle_at_field(
            &plan.backend_plan,
            &fem_generation_id,
            &problem,
            &jumped_m,
            jump_h,
            None,
            Some(&pipeline),
            0.0,
            u64::MAX,
            &display,
            None,
            false,
            &mut on_step,
            &mut perf,
        )
        .expect("divergent-start fresh FEM settle should succeed");
        let stats_after_jump = session.stats();
        assert_eq!(stats_after_jump.fem_native_create_count, 1);
        assert_eq!(stats_after_jump.fem_native_reuse_count, 9);
        assert_eq!(stats_after_jump.fem_native_magnetization_upload_count, 2);
        assert_eq!(stats_after_jump.fem_native_magnetization_upload_skipped_count, 8);
        assert!(
            max_vec3_diff(
                &persistent_jump.executed_run.result.final_magnetization,
                &fresh_jump.executed_run.result.final_magnetization,
            ) < 1.0e-11,
            "divergent-start persistent FEM ({device}) settle must match fresh backend"
        );
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn fem_cpu_hysteresis_reuses_persistent_backend_with_exact_parity() {
        if !crate::native_fem::is_cpu_available() {
            return;
        }
        assert_fem_hysteresis_persistent_reuse_and_parity("cpu");
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn fem_gpu_hysteresis_reuses_persistent_backend_with_exact_parity() {
        if !crate::native_fem::is_gpu_available() {
            return;
        }
        assert_fem_hysteresis_persistent_reuse_and_parity("gpu");
    }

    #[test]
    fn fem_hysteresis_and_v3_per_layer_ms_precedence_prefers_nodal_ms_over_mtj_element_ms() {
        use fullmag_ir::{
            mixed_v3_body_material_field_digest, mixed_v3_certificate_digest,
            mixed_v3_deterministic_inputs, mixed_v3_element_order_digest,
            mixed_v3_interface_marker_digest, mixed_v3_node_order_digest,
            BodyMaterialFieldV3IR, FemCellMeshPartIR, FemCellTypeIR, FemConnectivityIR,
            FemFacetConnectivityIR, FemFacetRoleIR, FemFacetTypeIR,
            FemSharedDomainBuildReportIR, InterfaceMarkerV3IR, InterfaceSingleFacetV3IR,
            MagneticRegionV3IR, MeshIR, MixedLayerTopologyCertificateV3IR,
            ResolvedFemMtjInterfacesIR, MIXED_CERTIFICATE_V3_SCHEMA_VERSION,
            MIXED_V3_GMSH_VERSION, MIXED_V3_QUALITY_METRIC, MIXED_V3_STRATEGY_BODY_ONLY,
        };
        use serde_json::json;

        let mut problem = minimal_fdm_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cpu", "precision": "double"}),
        );
        problem.geometry = fullmag_ir::GeometryIR {
            entries: vec![fullmag_ir::GeometryEntryIR::Box {
                name: "tet_sample".to_string(),
                size: [5.0e-9, 5.0e-9, 5.0e-9],
            }],
        };
        problem.regions = vec![fullmag_ir::RegionIR {
            name: "tet_sample".to_string(),
            geometry: "tet_sample".to_string(),
        }];
        problem.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("tet_sample".to_string()),
            name: "tet_sample".to_string(),
            region: "tet_sample".to_string(),
            material: "Py".to_string(),
            absorbing_boundary: None,
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
        }];
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(fullmag_ir::FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 5.0e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        let tet_mesh = MeshIR::from_legacy_tet4(
            "tet_sample".to_string(),
            vec![
                [0.0, 0.0, 0.0],
                [5.0e-9, 0.0, 0.0],
                [0.0, 5.0e-9, 0.0],
                [0.0, 0.0, 5.0e-9],
                [5.0e-9, 5.0e-9, 5.0e-9],
            ],
            vec![[0, 1, 2, 3], [1, 2, 3, 4]],
            vec![1, 1],
            vec![
                [0, 1, 2],
                [0, 1, 3],
                [0, 2, 3],
                [1, 2, 4],
                [1, 3, 4],
                [2, 3, 4],
            ],
            vec![1; 6],
            Vec::new(),
            Vec::new(),
            std::collections::HashMap::new(),
        );
        problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
                geometry_name: "tet_sample".to_string(),
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(tet_mesh),
            }],
            fem_domain_mesh_asset: None,
        });
        let fullmag_ir::BackendPlanIR::Fem(mut fem) =
            fullmag_plan::plan(&problem).expect("plan").backend_plan
        else {
            panic!("expected FEM plan");
        };

        let nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
        ];
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "ms-precedence-probe".to_string(),
            nodes,
            cells: FemConnectivityIR {
                types: vec![FemCellTypeIR::Prism6],
                offsets: vec![0, 6],
                nodes: vec![0, 1, 2, 3, 4, 5],
                global_ordinals: vec![0],
                mesh_parts: vec![FemCellMeshPartIR::Magnetic],
            },
            element_markers: vec![1],
            facets: FemFacetConnectivityIR {
                types: vec![FemFacetTypeIR::Tri3],
                roles: vec![FemFacetRoleIR::MaterialInterface],
                offsets: vec![0, 3],
                nodes: vec![0, 1, 2],
                global_ordinals: vec![0],
            },
            boundary_markers: vec![101],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nod = mixed_v3_node_order_digest(&[0, 1, 2, 3, 4, 5].into_iter().collect());
        let eod = mixed_v3_element_order_digest(&[0]);
        let mut cap = InterfaceMarkerV3IR {
            marker_name: "Gamma_bot".to_string(),
            minus_facet_marker: 101,
            plus_facet_marker: None,
            minus_object_id: "body1".to_string(),
            plus_object_id: None,
            unit_normal: [0.0, 0.0, -1.0],
            pairing_kind: "single_sided".to_string(),
            facet_count: 1,
            area_m2: 0.5,
            max_in_plane_offset_m: 0.0,
            facet_pairs: Vec::new(),
            single_sided_facets: vec![InterfaceSingleFacetV3IR {
                facet_global_ordinal: 0,
                nodes: [0, 1, 2],
                area_m2: 0.5,
            }],
            interface_topology_digest: String::new(),
        };
        cap.interface_topology_digest = mixed_v3_interface_marker_digest(&cap).unwrap();
        let mut field = BodyMaterialFieldV3IR {
            object_id: "body1".to_string(),
            field_basis: "body_owned_p1".to_string(),
            coefficient_domains: vec![
                "Ms".to_string(),
                "Aex".to_string(),
                "alpha".to_string(),
                "Ku1".to_string(),
                "anisotropy_axis".to_string(),
            ],
            air_interpolation_policy: "forbidden".to_string(),
            cross_body_interpolation_policy: "forbidden".to_string(),
            node_order_digest: nod.clone(),
            element_order_digest: eod.clone(),
            field_digest: String::new(),
            values: BTreeMap::from([
                ("Ms".to_string(), json!(8.0e5)),
                ("Aex".to_string(), json!(1.5e-11)),
                ("alpha".to_string(), json!(0.01)),
                ("Ku1".to_string(), json!(0.0)),
                ("anisotropy_axis".to_string(), json!([0.0, 0.0, 1.0])),
            ]),
        };
        field.field_digest =
            mixed_v3_body_material_field_digest(&field, "v3", &topo, 1, 1).unwrap();
        let mut cert = MixedLayerTopologyCertificateV3IR {
            schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
            certificate_status: "accepted".to_string(),
            magnetic_regions: vec![MagneticRegionV3IR {
                object_id: "body1".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: None,
                material_basis: "body_owned_p1".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                node_count: 6,
                element_count: 1,
                volume_m3: 0.5,
                node_order_digest: nod.clone(),
                element_order_digest: eod.clone(),
                exact_sweep: None,
            }],
            spacer_regions: Vec::new(),
            body_separation_pairs: Vec::new(),
            interface_markers: vec![cap],
            body_material_fields: vec![field],
            scalar_potential_tie_pairs: Vec::new(),
            scalar_potential_tie_pairs_digest: None,
            requested_algorithm_3d: 1,
            transition_algorithm_3d: 1,
            tetrahedral_algorithm_3d: 1,
            optimizer: None,
            optimizer_iterations: 0,
            requested_sweep_direction: "z".to_string(),
            resolved_sweep_direction: "z".to_string(),
            transition_shell_thickness_m: 0.0,
            transition_shell_interface_tri3_count: 0,
            interface_marker: 10,
            outer_boundary_marker: 2,
            magnetic_bounds_min_m: [0.0, 0.0, 0.0],
            magnetic_bounds_max_m: [1.0, 1.0, 1.0],
            airbox_bounds_min_m: [0.0, 0.0, 0.0],
            airbox_bounds_max_m: [1.0, 1.0, 1.0],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), 1.0)]),
            quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
            scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), 0.7)]),
            scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), 0.7)]),
            magnetic_volume_m3: 0.5,
            expected_magnetic_volume_m3: 0.5,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: 0.0,
            shared_domain_volume_m3: 0.5,
            expected_shared_domain_volume_m3: 0.5,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            deterministic_inputs: mixed_v3_deterministic_inputs(
                MIXED_V3_STRATEGY_BODY_ONLY,
                1,
                1,
                1,
                None,
                0,
            ),
            fallbacks_triggered: Vec::new(),
            topology_fingerprint_version: "v3".to_string(),
            topology_fingerprint: topo,
            certificate_digest: String::new(),
            gmsh_version: MIXED_V3_GMSH_VERSION.to_string(),
            strategy: MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
            effective_gmsh_thread_count: 1,
            cell_family_counts_by_marker: BTreeMap::new(),
            cell_family_counts_by_part: BTreeMap::new(),
            facet_family_counts_by_role_marker: BTreeMap::new(),
        };
        cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();

        fem.mesh = mesh;
        fem.initial_magnetization = vec![[1.0, 0.0, 0.0]; 6];
        fem.ms_element_field = None;
        fem.material.ms_field = Some(vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
        fem.mtj_interfaces = Some(ResolvedFemMtjInterfacesIR {
            ms_element_field: Some(vec![99.0]),
            ..Default::default()
        });
        fem.mesh_build_report = Some(FemSharedDomainBuildReportIR {
            build_mode: MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
            fallbacks_triggered: None,
            effective_airbox_target: None,
            effective_airbox_hmax: None,
            effective_per_object_targets: std::collections::HashMap::new(),
            region_markers: Vec::new(),
            object_region_markers: Vec::new(),
            used_size_field_kinds: Vec::new(),
            size_fields_realized: Vec::new(),
            operation_statuses: Vec::new(),
            thin_film_diagnostics: Vec::new(),
            magnetic_submesh_signatures: Vec::new(),
            selector_resolution: Vec::new(),
            orphan_entities: Vec::new(),
            rejected_element_types: Vec::new(),
            degraded: false,
            authored_regions_count: None,
            realized_regions_count: None,
            mixed_layer_topology_certificate: None,
            mixed_layer_topology_certificate_v2: None,
            mixed_layer_topology_certificate_v3: Some(cert),
            pure_prism_topology_certificate: None,
            mixed_topology_provenance: None,
            mesh_statistics: None,
        });

        let mag = vec![
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
        ];
        // Equal lumped prism nodal volumes V_i = 0.5/6, nodal ms = [3, 1, 1, 1, 1, 1] -> avg mx = 5/8 = 0.625, my = 3/8 = 0.375.
        let ctx = fem_hysteresis_averaging_context(&fem);
        let avg = average_hysteresis_magnetization(&mag, &ctx);
        assert!((avg[0] - 0.625).abs() < 1.0e-12, "avg[0]={}", avg[0]);
        assert!((avg[1] - 0.375).abs() < 1.0e-12, "avg[1]={}", avg[1]);
        let per_layer = compute_fem_v3_per_layer_m_avg(&fem, &mag).expect("per_layer");
        let layer = per_layer.get("body1").expect("body1");
        assert!((layer[0] - 0.625).abs() < 1.0e-12, "layer[0]={}", layer[0]);
        assert!((layer[1] - 0.375).abs() < 1.0e-12, "layer[1]={}", layer[1]);
    }

    #[test]
    fn virgin_then_major_loop_preserves_protocol_roles_and_excludes_virgin_from_major_metrics() {
        let plan = materialize_hysteresis_field_plan(
            Some(-100.0),
            Some(100.0),
            Some(50.0),
            None,
            None,
            None,
            "virgin_then_major_loop",
        );
        // 0 -> 50 -> 100 (virgin), 50 -> 0 -> -50 -> -100 (major_descending), -50 -> 0 -> 50 -> 100 (major_ascending)
        assert_eq!(plan.len(), 11);
        assert_eq!(plan[0].field_value_mT, 0.0);
        assert_eq!(plan[0].protocol_role, "virgin");
        assert_eq!(plan[0].branch_id, "virgin");
        assert_eq!(plan[0].loop_id, "virgin");
        assert_eq!(plan[1].field_value_mT, 50.0);
        assert_eq!(plan[1].protocol_role, "virgin");
        assert_eq!(plan[2].field_value_mT, 100.0);
        assert_eq!(plan[2].protocol_role, "major_descending");
        assert!(plan[2]
            .branch_ids
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|b| b == "virgin") && ids.iter().any(|b| b == "descending")));
        assert_eq!(plan[3].field_value_mT, 50.0);
        assert_eq!(plan[3].protocol_role, "major_descending");
        assert_eq!(plan[3].loop_id, "major_loop_0");
        assert_eq!(plan[6].field_value_mT, -100.0);
        assert_eq!(plan[6].protocol_role, "major_descending");
        assert_eq!(plan[7].field_value_mT, -50.0);
        assert_eq!(plan[7].protocol_role, "major_ascending");
        assert_eq!(plan[10].field_value_mT, 100.0);
        assert_eq!(plan[10].protocol_role, "major_ascending");

        // Verify metrics exclude virgin points and compute exact closed-loop coercivity/area on major branches
        let synthetic_points: Vec<HysteresisPoint> = plan
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let m_proj = match p.protocol_role {
                    "virgin" => 0.01 * p.field_value_mT, // linear virgin ramp crossing (0, 0)
                    "major_descending" => {
                        if p.field_value_mT >= 0.0 {
                            1.0
                        } else if p.field_value_mT <= -50.0 {
                            -1.0
                        } else {
                            0.0
                        }
                    }
                    _ => {
                        if p.field_value_mT <= 0.0 {
                            -1.0
                        } else if p.field_value_mT >= 50.0 {
                            1.0
                        } else {
                            0.0
                        }
                    }
                };
                let mut pt = test_hysteresis_point(idx, p.field_value_mT, m_proj, None);
                pt.branch_id = Some(p.branch_id.to_string());
                pt.protocol_role = Some(p.protocol_role.to_string());
                pt.segment_id = Some(p.segment_id.to_string());
                pt.loop_id = Some(p.loop_id.to_string());
                pt
            })
            .collect();

        let metrics = calculate_metrics_with_weighting(
            &synthetic_points,
            "virgin_then_major_loop",
            None,
            None,
            "uniform_sample_average",
        );
        assert_eq!(metrics.loop_closure_summary.status, "closed");
        assert!(
            metrics.loop_area > 0.0,
            "closed virgin+major loop should have positive major loop area"
        );
        let h_c = metrics.H_c.expect("major-loop H_c must be computed");
        assert!(
            (h_c - 25.0).abs() < 1e-6,
            "virgin crossing at H=0 must not corrupt major-loop H_c=25 mT, got {h_c}"
        );
        let m_r_plus = metrics.M_r_plus.expect("M_r_plus must be computed");
        let m_r_minus = metrics.M_r_minus.expect("M_r_minus must be computed");
        assert!(
            (m_r_plus - 1.0).abs() < 1e-6 && (m_r_minus + 1.0).abs() < 1e-6,
            "remanence must come from major descending (+1) and ascending (-1), not virgin (0): +{m_r_plus}, {m_r_minus}"
        );

        // Virgin-only slice (0..3 has only 1 major vertex) -> unavailable & loop_area == 0.0
        let virgin_only_metrics = calculate_metrics_with_weighting(
            &synthetic_points[..3],
            "virgin_then_major_loop",
            None,
            None,
            "uniform_sample_average",
        );
        assert_eq!(virgin_only_metrics.loop_closure_summary.status, "unavailable");
        assert_eq!(virgin_only_metrics.loop_area, 0.0);

        // Open half-major path (0..6 stops at -50 mT without closing) -> open & loop_area == 0.0
        let open_metrics = calculate_metrics_with_weighting(
            &synthetic_points[..6],
            "virgin_then_major_loop",
            None,
            None,
            "uniform_sample_average",
        );
        assert_eq!(open_metrics.loop_closure_summary.status, "open");
        assert_eq!(open_metrics.loop_area, 0.0);
    }

    #[test]
    fn hysteresis_ignores_prior_b_ext_unless_explicit_bias_field_mT_is_authored() {
        // 1. Prior Zeeman b_ext is ignored during the hysteresis sweep: applied field is pure h_i u_H.
        let mut ignored = minimal_fdm_hysteresis_problem();
        ignored.energy_terms.push(fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.05, 0.0, 0.0],
        });
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            field_values_mT,
            direction,
            orientation,
            initial_protocol,
            bias_field_mT,
            ..
        } = &mut ignored.study
        {
            *field_min_mT = None;
            *field_max_mT = None;
            *field_step_mT = None;
            *field_values_mT = Some(vec![10.0, -10.0]);
            *direction = Some([0.0, 1.0, 0.0]);
            *orientation = None;
            *initial_protocol = "as_authored".to_string();
            *bias_field_mT = None;
        }
        let plan_ignored = fullmag_plan::plan(&ignored).expect("plan hysteresis with prior b_ext");
        let out_ignored = tempfile::tempdir().expect("tempdir");
        run_planned_hysteresis(&ignored, &plan_ignored, 1.0e-12, out_ignored.path(), None)
            .expect("run hysteresis ignoring prior b_ext");
        let points_ignored: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(out_ignored.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let metrics_ignored: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(out_ignored.path().join("hysteresis_metrics.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metrics_ignored.bias_field_mT, None);
        assert_eq!(metrics_ignored.bias_field_source, None);
        let fv0 = points_ignored[0]
            .field_vector_A_per_m
            .expect("field_vector_A_per_m recorded");
        assert!(fv0[0].abs() < 1e-12);
        assert!((fv0[1] - field_mT_to_h_apm(10.0)).abs() < 1e-6);
        assert!(fv0[2].abs() < 1e-12);

        // 2. Explicit bias_field_mT adds a constant global bias while still ignoring prior b_ext.
        let mut explicit = ignored.clone();
        if let StudyIR::Hysteresis { bias_field_mT, .. } = &mut explicit.study {
            *bias_field_mT = Some([0.0, 0.0, 5.0]);
        }
        let plan_explicit = fullmag_plan::plan(&explicit).expect("plan explicit bias");
        let out_explicit = tempfile::tempdir().expect("tempdir");
        run_planned_hysteresis(&explicit, &plan_explicit, 1.0e-12, out_explicit.path(), None)
            .expect("run explicit bias hysteresis");
        let points_explicit: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(out_explicit.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let metrics_explicit: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(out_explicit.path().join("hysteresis_metrics.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(metrics_explicit.bias_field_mT, Some([0.0, 0.0, 5.0]));
        assert_eq!(
            metrics_explicit.bias_field_source.as_deref(),
            Some("explicit_bias_field_mT")
        );
        let fv_ex = points_explicit[0].field_vector_A_per_m.unwrap();
        assert!(fv_ex[0].abs() < 1e-12);
        assert!((fv_ex[1] - field_mT_to_h_apm(10.0)).abs() < 1e-6);
        assert!((fv_ex[2] - field_mT_to_h_apm(5.0)).abs() < 1e-6);

        // 3. Explicit zero bias_field_mT=[0,0,0] applies zero bias cleanly.
        let mut zeroed = ignored.clone();
        if let StudyIR::Hysteresis { bias_field_mT, .. } = &mut zeroed.study {
            *bias_field_mT = Some([0.0, 0.0, 0.0]);
        }
        let plan_zeroed = fullmag_plan::plan(&zeroed).expect("plan zeroed bias");
        let out_zeroed = tempfile::tempdir().expect("tempdir");
        run_planned_hysteresis(&zeroed, &plan_zeroed, 1.0e-12, out_zeroed.path(), None)
            .expect("run zeroed bias hysteresis");
        let points_zeroed: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(out_zeroed.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let metrics_zeroed: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(out_zeroed.path().join("hysteresis_metrics.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metrics_zeroed.bias_field_mT, Some([0.0, 0.0, 0.0]));
        assert_eq!(
            metrics_zeroed.bias_field_source.as_deref(),
            Some("explicit_bias_field_mT")
        );
        let fv_zero = points_zeroed[0].field_vector_A_per_m.unwrap();
        assert!(fv_zero[0].abs() < 1e-12);
        assert!((fv_zero[1] - field_mT_to_h_apm(10.0)).abs() < 1e-6);
        assert!(fv_zero[2].abs() < 1e-12);
    }

    #[test]
    fn hysteresis_inherits_study_dynamics_timestep_and_gamma() {
        let mut problem = minimal_fdm_hysteresis_problem();
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            field_values_mT,
            initial_protocol,
            dynamics,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_min_mT = None;
            *field_max_mT = None;
            *field_step_mT = None;
            *field_values_mT = Some(vec![10.0, -10.0]);
            *initial_protocol = "as_authored".to_string();
            *dynamics = Some(fullmag_ir::DynamicsIR::Llg {
                gyromagnetic_ratio: 2.35e5,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(2.5e-13),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            });
            *settle_pipeline = Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1e-3,
                    max_steps: 20,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            });
        }
        let plan = fullmag_plan::plan(&problem).expect("plan hysteresis with dynamics");
        let BackendPlanIR::Fdm(ref fdm) = plan.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm.fixed_timestep, Some(2.5e-13));
        assert_eq!(fdm.integrator, Some(fullmag_ir::IntegratorChoice::Rk4));
        assert!((fdm.gyromagnetic_ratio - 2.35e5).abs() < 1e-9);

        let out = tempfile::tempdir().expect("tempdir");
        run_planned_hysteresis(&problem, &plan, 1.0e-12, out.path(), None)
            .expect("run hysteresis with dynamics");
        let trace: Vec<HysteresisSettleTraceEntry> = serde_json::from_str(
            &std::fs::read_to_string(out.path().join("hysteresis_settle_trace.json")).unwrap(),
        )
        .unwrap();
        assert!(!trace.is_empty());
        assert_eq!(trace[0].resolved_timestep_s, Some(2.5e-13));
    }

    #[test]
    fn hysteresis_fem_hex8_lumped_nodal_moment_weights_exact() {
        let nodes = vec![
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 3.0, 0.0],
            [0.0, 3.0, 0.0],
            [0.0, 0.0, 4.0],
            [2.0, 0.0, 4.0],
            [2.0, 3.0, 4.0],
            [0.0, 3.0, 4.0],
        ];
        let elem = [0u32, 1, 2, 3, 4, 5, 6, 7];
        let mut weights = vec![0.0_f64; 8];
        fem_accumulate_cell_nodal_moment_weights(
            &nodes,
            fullmag_ir::FemCellTypeIR::Hex8,
            &elem,
            100.0,
            &mut weights,
        )
        .expect("Hex8 lumped weights must be supported");
        let total: f64 = weights.iter().sum();
        // Volume = 2 * 3 * 4 = 24, Ms = 100 -> total moment = 2400, 300 per node.
        assert!((total - 2400.0).abs() < 1e-9, "got total={total}");
        for w in weights {
            assert!((w - 300.0).abs() < 1e-9, "got node weight={w}");
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn cuda_fdm_hysteresis_multi_damping_pipeline_reuses_single_backend_with_parity() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            return;
        }
        let field_values = vec![100.0, 0.0, -100.0];
        let pipeline = SettlePipelineIR::Sequence {
            steps: vec![
                SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-6,
                    max_steps: 3,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "run_next_algorithm".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                SettleStepIR::DynamicsSettle {
                    method: "heun_dynamics_settle".to_string(),
                    damping: 0.05,
                    max_steps: 3,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
            ],
        };
        let mut problem = minimal_fdm_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "gpu", "precision": "double"}),
        );
        problem.geometry = fullmag_ir::GeometryIR {
            entries: vec![fullmag_ir::GeometryEntryIR::Box {
                name: "cell".to_string(),
                size: [8.0e-9, 8.0e-9, 2.0e-9],
            }],
        };
        problem.magnets[0].initial_magnetization =
            Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [0.6, 0.2, 0.774_596_669_241_483_4],
            });
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: Default::default(),
            },
        ];
        if let StudyIR::Hysteresis {
            field_values_mT,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(field_values.clone());
            *settle_pipeline = Some(pipeline.clone());
        }

        let plan = fullmag_plan::plan(&problem).expect("plan multi-damping CUDA FDM hysteresis");
        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        let persistent_result = run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("multi-damping persistent CUDA FDM hysteresis should succeed");

        let stats = session.stats();
        assert_eq!(stats.fdm_cuda_create_count, 1);
        assert_eq!(stats.fdm_cuda_reuse_count, 5);
        assert_eq!(stats.fdm_cuda_magnetization_upload_count, 1);
        assert_eq!(stats.fdm_cuda_magnetization_upload_skipped_count, 5);

        let BackendPlanIR::Fdm(ref fdm_plan) = plan.backend_plan else {
            panic!("expected FDM plan");
        };
        let mut ref_m = fdm_plan.initial_magnetization.clone();
        for (idx, field_mT) in field_values.iter().copied().enumerate() {
            let mut ref_perf = crate::run_performance_integration::PerformanceSession::disabled();
            let mut ref_on_step = |_| StepAction::Continue;
            let ref_run = run_settle_at_field(
                &plan.backend_plan,
                &None,
                &problem,
                &ref_m,
                [0.0, 0.0, field_mT_to_h_apm(field_mT)],
                Some(HysteresisProgressContext {
                    point_idx: Some(idx),
                    field_m_t: field_mT,
                    point_role: "major",
                    branch_id: None,
                }),
                Some(&pipeline),
                0.0,
                u64::MAX,
                &display,
                None,
                false,
                &mut ref_on_step,
                &mut ref_perf,
            )
            .expect("fresh multi-damping reference settle should succeed");
            ref_m = ref_run.executed_run.result.final_magnetization;
        }
        assert!(
            max_vec3_diff(&persistent_result.final_magnetization, &ref_m) < 1.0e-11,
            "multi-damping persistent CUDA FDM must match fresh trajectory"
        );
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn cuda_fdm_multilayer_hysteresis_reuses_persistent_backend_with_exact_parity() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            return;
        }
        let field_values = vec![120.0, 0.0, -120.0];
        let pipeline = two_step_mixed_settle_pipeline();
        let mut problem = minimal_fdm_hysteresis_problem();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "gpu", "precision": "double"}),
        );
        problem.geometry = fullmag_ir::GeometryIR {
            entries: vec![
                fullmag_ir::GeometryEntryIR::Transform {
                    name: "bottom".to_string(),
                    translation: [0.0, 0.0, 0.0],
                    rotation_quat: [1.0, 0.0, 0.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    pivot: [0.0, 0.0, 0.0],
                    child: Box::new(fullmag_ir::GeometryEntryIR::Box {
                        name: "bottom_box".to_string(),
                        size: [8.0e-9, 8.0e-9, 2.0e-9],
                    }),
                },
                fullmag_ir::GeometryEntryIR::Transform {
                    name: "top".to_string(),
                    translation: [0.0, 0.0, 4.0e-9],
                    rotation_quat: [1.0, 0.0, 0.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    pivot: [0.0, 0.0, 0.0],
                    child: Box::new(fullmag_ir::GeometryEntryIR::Box {
                        name: "top_box".to_string(),
                        size: [8.0e-9, 8.0e-9, 2.0e-9],
                    }),
                },
            ],
        };
        problem.regions = vec![
            fullmag_ir::RegionIR {
                name: "bottom".to_string(),
                geometry: "bottom".to_string(),
            },
            fullmag_ir::RegionIR {
                name: "top".to_string(),
                geometry: "top".to_string(),
            },
        ];
        let mut mat_bottom = problem.materials[0].clone();
        mat_bottom.name = "PyBottom".to_string();
        mat_bottom.damping = 0.02;
        let mut mat_top = problem.materials[0].clone();
        mat_top.name = "PyTop".to_string();
        mat_top.damping = 0.05;
        problem.materials = vec![mat_bottom, mat_top];
        problem.magnets = vec![
            fullmag_ir::MagnetIR {
                object_id: Some("bottom".to_string()),
                name: "bottom".to_string(),
                region: "bottom".to_string(),
                material: "PyBottom".to_string(),
                absorbing_boundary: None,
                initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                    value: [0.6, 0.2, 0.774_596_669_241_483_4],
                }),
            },
            fullmag_ir::MagnetIR {
                object_id: Some("top".to_string()),
                name: "top".to_string(),
                region: "top".to_string(),
                material: "PyTop".to_string(),
                absorbing_boundary: None,
                initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                    value: [-0.4, 0.5, 0.768_114_574_786_860_8],
                }),
            },
        ];
        problem.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: Default::default(),
            },
        ];
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [2.0e-9, 2.0e-9, 2.0e-9],
                default_cell: Some([2.0e-9, 2.0e-9, 2.0e-9]),
                per_magnet: None,
                demag: Some(fullmag_ir::FdmDemagHintsIR {
                    strategy: "auto".to_string(),
                    mode: "three_d".to_string(),
                    fft_backend: "auto".to_string(),
                    common_cells: None,
                    common_cells_xy: None,
                    common_cell_size: Some([2.0e-9, 2.0e-9, 2.0e-9]),
                }),
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        if let StudyIR::Hysteresis {
            field_values_mT,
            settle_pipeline,
            ..
        } = &mut problem.study
        {
            *field_values_mT = Some(field_values.clone());
            *settle_pipeline = Some(pipeline.clone());
        }

        let plan = fullmag_plan::plan(&problem).expect("plan CUDA multilayer FDM hysteresis");
        assert!(
            matches!(plan.backend_plan, BackendPlanIR::FdmMultilayer(_)),
            "expected FdmMultilayer plan"
        );
        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        let persistent_result = run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("persistent CUDA multilayer FDM hysteresis should succeed");

        let stats = session.stats();
        assert_eq!(
            stats.fdm_multilayer_cuda_create_count, 1,
            "multilayer CUDA backend must be created once across the entire sweep"
        );
        assert_eq!(
            stats.fdm_multilayer_cuda_reuse_count, 5,
            "all subsequent multilayer points and PG-BB/LLG steps must reuse the handle"
        );
        assert_eq!(
            stats.fdm_multilayer_cuda_magnetization_upload_count, 1,
            "continuous multilayer sweep must not re-upload resident magnetization"
        );
        assert_eq!(
            stats.fdm_multilayer_cuda_magnetization_upload_skipped_count, 5,
            "every reused multilayer step continuing from resident m must skip H2D upload"
        );

        let BackendPlanIR::FdmMultilayer(ref ml_plan) = plan.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        let mut ref_m: Vec<[f64; 3]> = ml_plan
            .layers
            .iter()
            .flat_map(|l| l.initial_magnetization.iter().copied())
            .collect();
        for (idx, field_mT) in field_values.iter().copied().enumerate() {
            let mut ref_perf = crate::run_performance_integration::PerformanceSession::disabled();
            let mut ref_on_step = |_| StepAction::Continue;
            let ref_run = run_settle_at_field(
                &plan.backend_plan,
                &None,
                &problem,
                &ref_m,
                [0.0, 0.0, field_mT_to_h_apm(field_mT)],
                Some(HysteresisProgressContext {
                    point_idx: Some(idx),
                    field_m_t: field_mT,
                    point_role: "major",
                    branch_id: None,
                }),
                Some(&pipeline),
                0.0,
                u64::MAX,
                &display,
                None,
                false,
                &mut ref_on_step,
                &mut ref_perf,
            )
            .expect("fresh multilayer reference settle should succeed");
            ref_m = ref_run.executed_run.result.final_magnetization;
        }
        assert!(
            max_vec3_diff(&persistent_result.final_magnetization, &ref_m) < 1.0e-10,
            "persistent CUDA multilayer hysteresis must match fresh trajectory"
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn fem_gpu_hysteresis_with_preconditioner_and_multi_damping_reuses_single_backend() {
        let _runtime_guard = fem_hysteresis_runtime_lock();
        let field_values = vec![120.0, -120.0];
        let pipeline = SettlePipelineIR::Sequence {
            steps: vec![
                SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 1.0e-6,
                    energy_tolerance: 1.0e-24,
                    max_steps: 3,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "run_next_algorithm".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 1.0e-6,
                    max_steps: 2,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "run_next_algorithm".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
                SettleStepIR::DynamicsSettle {
                    method: "heun_dynamics_settle".to_string(),
                    damping: 0.05,
                    max_steps: 2,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                },
            ],
        };
        let mut problem = minimal_fem_hysteresis_problem("gpu", field_values, pipeline);
        if let Some(fem_hints) = problem
            .backend_policy
            .discretization_hints
            .as_mut()
            .and_then(|h| h.fem.as_mut())
        {
            fem_hints.gpu_bb_preconditioner = Some(fullmag_ir::FemGpuBbPreconditionerIR::Auto);
        }
        let plan = fullmag_plan::plan(&problem)
            .expect("FEM GPU hysteresis with gpu_bb_preconditioner and PG-BB step should plan");
        let BackendPlanIR::Fem(ref fem_plan) = plan.backend_plan else {
            panic!("expected FEM plan");
        };
        let stage_asset = crate::types::StageFemMeshAsset::build_from_fem_plan(fem_plan);
        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            Some(&stage_asset.identity),
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("FEM GPU hysteresis with preconditioner + fallback LLG + dynamics settle should succeed");

        let stats = session.stats();
        assert_eq!(
            stats.fem_native_create_count, 1,
            "FEM GPU backend must be created once across PG-BB + LLG + multi-damping steps"
        );
        assert_eq!(
            stats.fem_native_reuse_count, 5,
            "all subsequent FEM GPU steps must reuse the same persistent handle"
        );
        assert_eq!(stats.fem_native_magnetization_upload_count, 1);
        assert_eq!(stats.fem_native_magnetization_upload_skipped_count, 5);
    }

    #[test]
    fn hysteresis_auto_field_physics_and_probe_resolves_loop_and_provenance() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Box {
            name: "film".to_string(),
            size: [32e-9, 32e-9, 4e-9],
        }];
        problem.regions = vec![fullmag_ir::RegionIR {
            name: "film_region".to_string(),
            geometry: "film".to_string(),
        }];
        problem.materials = vec![fullmag_ir::MaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.5,
            uniaxial_anisotropy: Some(1.0e4),
            anisotropy_axis: Some([1.0, 0.0, 0.0]),
            ..fullmag_ir::MaterialIR::default()
        }];
        problem.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("film".to_string()),
            name: "film".to_string(),
            region: "film_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        }];
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [8e-9, 8e-9, 4e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        problem.study = StudyIR::Hysteresis {
            field_min_mT: None,
            field_max_mT: None,
            field_step_mT: None,
            field_values_mT: None,
            field_unit_provenance: None,
            direction: Some([1.0, 0.0, 0.0]),
            orientation: None,
            measurement_axis: fullmag_ir::MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "positive_saturation".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "major_loop".to_string(),
            settle_pipeline: Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 1.0,
                    torque_tolerance: 10.0,
                    max_steps: 200,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(1.0e-13),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            }),
            storage: None,
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            auto_field_schedule: Some(fullmag_ir::AutoFieldScheduleIR {
                target_points_per_branch: 7,
                ..fullmag_ir::AutoFieldScheduleIR::default()
            }),
            minor_loops: None,
            record_electrical: false,
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT: Some([0.0, 0.5, 0.0]),
            dynamics: None,
            supervisor: None,
            sampling: fullmag_ir::SamplingIR {
                outputs: vec![],
                table_autosave: None,
                stage_autosave: None,
            },
        };

        let plan = fullmag_plan::plan(&problem).expect("auto-field hysteresis should plan");
        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("auto-field hysteresis should execute cleanly");

        let metrics_raw =
            std::fs::read_to_string(output_dir.path().join("hysteresis_metrics.json"))
                .expect("metrics artifact must exist");
        let metrics: HysteresisMetrics =
            serde_json::from_str(&metrics_raw).expect("metrics artifact should parse");
        let resolution = metrics
            .auto_field_resolution
            .expect("auto_field_resolution provenance must be recorded");
        assert!(resolution.probe_executed, "physics_and_probe must run Layer-B probe");
        assert!(resolution.probe_point_count >= 1);
        assert!(resolution.resolved_field_min_mT < 0.0);
        assert!(resolution.resolved_field_max_mT > 0.0);
        assert!(resolution.resolved_field_step_mT > 0.0);
        assert!(resolution.synthesized_adaptive_refinement);
        if resolution.probe_status == "saturated" {
            assert_eq!(metrics.saturation_status, "saturated");
            assert!(
                metrics
                    .warnings
                    .iter()
                    .all(|w| !w.contains("preparation_from_schedule_unverified")),
                "verified Layer-B probe must not emit stale unverified-saturation warning: {:?}",
                metrics.warnings
            );
        }
        assert!(output_dir.path().join("hysteresis_saturation.json").exists());
        assert!(output_dir
            .path()
            .join("hysteresis_adaptive_refinement.json")
            .exists());
    }

    #[test]
    fn hysteresis_auto_field_physics_only_and_bias_recentering() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Box {
            name: "film".to_string(),
            size: [32e-9, 32e-9, 4e-9],
        }];
        problem.regions = vec![fullmag_ir::RegionIR {
            name: "film_region".to_string(),
            geometry: "film".to_string(),
        }];
        problem.materials = vec![fullmag_ir::MaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.5,
            uniaxial_anisotropy: Some(1.0e4),
            anisotropy_axis: Some([1.0, 0.0, 0.0]),
            ..fullmag_ir::MaterialIR::default()
        }];
        problem.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("film".to_string()),
            name: "film".to_string(),
            region: "film_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        }];
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [8e-9, 8e-9, 4e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        problem.study = StudyIR::Hysteresis {
            field_min_mT: None,
            field_max_mT: None,
            field_step_mT: None,
            field_values_mT: None,
            field_unit_provenance: None,
            direction: Some([1.0, 0.0, 0.0]),
            orientation: None,
            measurement_axis: fullmag_ir::MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "as_authored".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "major_loop".to_string(),
            settle_pipeline: Some(SettlePipelineIR::Sequence {
                steps: vec![SettleStepIR::Minimize {
                    method: "projected_gradient_bb".to_string(),
                    torque_tolerance: 10.0,
                    energy_tolerance: 1e-20,
                    max_steps: 100,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: None,
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
            }),
            storage: None,
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            auto_field_schedule: Some(fullmag_ir::AutoFieldScheduleIR {
                mode: "physics_only".to_string(),
                target_points_per_branch: 5,
                enable_adaptive_refinement: false,
                ..fullmag_ir::AutoFieldScheduleIR::default()
            }),
            minor_loops: None,
            record_electrical: false,
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT: Some([20.0, 0.0, 0.0]),
            dynamics: None,
            supervisor: None,
            sampling: fullmag_ir::SamplingIR {
                outputs: vec![],
                table_autosave: None,
                stage_autosave: None,
            },
        };

        let plan = fullmag_plan::plan(&problem).expect("physics_only auto hysteresis should plan");
        let output_dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut on_step = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            output_dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step,
            &mut session,
        )
        .expect("physics_only auto hysteresis should succeed");

        let metrics_raw =
            std::fs::read_to_string(output_dir.path().join("hysteresis_metrics.json"))
                .expect("metrics artifact must exist");
        let metrics: HysteresisMetrics =
            serde_json::from_str(&metrics_raw).expect("metrics artifact should parse");
        let resolution = metrics
            .auto_field_resolution
            .expect("auto_field_resolution must be recorded");
        assert!(!resolution.probe_executed);
        assert_eq!(resolution.probe_status, "not_requested");
        assert!(!resolution.synthesized_adaptive_refinement);
        let center = 0.5 * (resolution.resolved_field_min_mT + resolution.resolved_field_max_mT);
        assert!(
            (center + 20.0).abs() < 1e-6,
            "bounds must recenter around -bias_parallel (-20 mT), got center={center}"
        );
    }

    fn ideal_pbc_stoner_wohlfarth_problem(
        device: &str,
        supervisor: Option<fullmag_ir::HysteresisSupervisorIR>,
        bias_field_mT: Option<[f64; 3]>,
        settle_step: SettleStepIR,
    ) -> ProblemIR {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device, "precision": "double"}),
        );
        problem.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Box {
            name: "pbc_film".to_string(),
            size: [32e-9, 32e-9, 4e-9],
        }];
        problem.regions = vec![fullmag_ir::RegionIR {
            name: "pbc_region".to_string(),
            geometry: "pbc_film".to_string(),
        }];
        // Analytical Stoner-Wohlfarth anisotropy field H_K = 2*Ku1/Ms = 2*20e3/800e3 = 50 mT.
        problem.materials = vec![fullmag_ir::MaterialIR {
            name: "UniaxialFilm".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.5,
            uniaxial_anisotropy: Some(2.0e4),
            anisotropy_axis: Some([1.0, 0.0, 0.0]),
            ..fullmag_ir::MaterialIR::default()
        }];
        problem.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("pbc_film_obj".to_string()),
            name: "pbc_film".to_string(),
            region: "pbc_region".to_string(),
            material: "UniaxialFilm".to_string(),
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        }];
        problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        problem.pbc = Some(fullmag_ir::FdmPeriodicityIR {
            axes: [
                fullmag_ir::AxisBoundary::Periodic,
                fullmag_ir::AxisBoundary::Periodic,
                fullmag_ir::AxisBoundary::Open,
            ],
            demag: fullmag_ir::FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([2, 2, 0]),
        });
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [8e-9, 8e-9, 4e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        problem.study = StudyIR::Hysteresis {
            field_min_mT: Some(-100.0),
            field_max_mT: Some(100.0),
            field_step_mT: Some(20.0),
            field_values_mT: None,
            field_unit_provenance: None,
            direction: Some([1.0, 0.0, 0.0]),
            orientation: None,
            measurement_axis: fullmag_ir::MeasurementAxisIR::field_axis(),
            angular_family: None,
            initial_protocol: "as_authored".to_string(),
            initial_state_ref: None,
            saturation: None,
            branch_mode: "major_loop".to_string(),
            settle_pipeline: Some(SettlePipelineIR::Sequence {
                steps: vec![settle_step],
            }),
            storage: None,
            field_schedule: None,
            schedule_refinements: None,
            adaptive_refinement: None,
            auto_field_schedule: None,
            minor_loops: None,
            record_electrical: false,
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT,
            dynamics: None,
            supervisor,
            sampling: fullmag_ir::SamplingIR {
                outputs: vec![],
                table_autosave: None,
                stage_autosave: None,
            },
        };
        problem
    }

    fn default_pg_bb_settle_step(max_steps: u32, on_non_convergence: &str) -> SettleStepIR {
        SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 10.0,
            energy_tolerance: 1e-22,
            max_steps,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: on_non_convergence.to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        }
    }

    #[test]
    fn hysteresis_supervisor_ideal_pbc_stoner_wohlfarth_escapes_lock_in_cpu() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorLogArtifact, HysteresisSupervisorSummary,
            HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME, HYSTERESIS_SUPERVISOR_LOG_FILENAME,
            HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };

        let display = || crate::interactive::DisplaySelectionState::default();

        // 1. Unsupervised sweep stays locked on the anti-aligned saddle past H_K = 50 mT.
        let problem_unsup = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            None,
            None,
            default_pg_bb_settle_step(300, "continue_with_warning"),
        );
        let plan_unsup = fullmag_plan::plan(&problem_unsup).expect("plan unsupervised PBC");
        let dir_unsup = tempfile::tempdir().expect("tempdir");
        let mut on_step_u = |_| StepAction::Continue;
        let mut sess_u = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_unsup,
            &plan_unsup,
            None,
            0.0,
            dir_unsup.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step_u,
            &mut sess_u,
        )
        .expect("unsupervised PBC sweep runs");
        let pts_unsup: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir_unsup.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let min_m_unsup = pts_unsup
            .iter()
            .map(|p| p.m_parallel)
            .fold(f64::INFINITY, f64::min);
        assert!(
            min_m_unsup > 0.95,
            "ideal symmetric PBC sweep without supervisor must lock on saddle (got min m_par={min_m_unsup})"
        );
        assert!(!dir_unsup.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME).exists());

        // 2. Supervisor Auto detects lock-in, escapes with strict dE_tot < 0, and switches cleanly.
        let mut sup = fullmag_ir::HysteresisSupervisorIR::auto();
        sup.adaptive_step = Some(fullmag_ir::AdaptiveFieldStepIR {
            min_step_mT: Some(5.0),
            max_step_mT: Some(40.0),
            ..Default::default()
        });
        let problem_sup = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup),
            None,
            default_pg_bb_settle_step(300, "continue_with_warning"),
        );
        let plan_sup = fullmag_plan::plan(&problem_sup).expect("plan supervised PBC");
        let dir_sup = tempfile::tempdir().expect("tempdir");
        let mut on_step_s = |_| StepAction::Continue;
        let mut sess_s = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_sup,
            &plan_sup,
            None,
            0.0,
            dir_sup.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut on_step_s,
            &mut sess_s,
        )
        .expect("supervised PBC sweep runs");

        let pts_sup: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir_sup.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let min_m_sup = pts_sup
            .iter()
            .map(|p| p.m_parallel)
            .fold(f64::INFINITY, f64::min);
        assert!(
            min_m_sup < -0.95,
            "supervised PBC sweep must escape saddle and switch to -1 (got min m_par={min_m_sup})"
        );
        // Pinned 0.0 mT remanence must be preserved on both descending and ascending branches.
        let zero_mt_count = pts_sup
            .iter()
            .filter(|p| p.field_value_mT.abs() < 1e-6)
            .count();
        assert!(
            zero_mt_count >= 2,
            "pinned 0.0 mT must be hit on descending and ascending branches, got {zero_mt_count}"
        );

        let summary: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir_sup.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(summary.saddle_probes >= 1, "must invoke saddle probe");
        assert!(summary.saddle_escapes >= 1, "must escape saddle lock-in");
        assert!(summary.preflight_symmetry_risk);

        let log: HysteresisSupervisorLogArtifact = serde_json::from_str(
            &std::fs::read_to_string(dir_sup.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(
            log.events
                .iter()
                .any(|e| e.outcome == "saddle_escaped" && e.metrics.delta_e_tot_j.is_some_and(|de| de < 0.0)),
            "must log variational saddle_escaped event with strict dE_tot < 0"
        );
        let live_lines = std::fs::read_to_string(
            dir_sup.path().join(HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME),
        )
        .unwrap()
        .lines()
        .count();
        assert_eq!(live_lines, log.events.len(), "live JSONL must match finalized event log");

        let prov: crate::types::ExecutionProvenance = serde_json::from_str(
            &std::fs::read_to_string(dir_sup.path().join("hysteresis_execution_provenance.json"))
                .unwrap(),
        )
        .unwrap();
        assert!(prov.hysteresis_supervisor.is_some());
    }

    #[test]
    fn hysteresis_supervisor_off_matches_none_with_zero_extra_artifacts() {
        use crate::hysteresis_supervisor::{
            HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME, HYSTERESIS_SUPERVISOR_LOG_FILENAME,
            HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };
        let display = || crate::interactive::DisplaySelectionState::default();
        let problem_none = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            None,
            Some([0.0, 2.0, 0.0]),
            default_pg_bb_settle_step(150, "continue_with_warning"),
        );
        let problem_off = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(fullmag_ir::HysteresisSupervisorIR::off()),
            Some([0.0, 2.0, 0.0]),
            default_pg_bb_settle_step(150, "continue_with_warning"),
        );
        let dir_none = tempfile::tempdir().unwrap();
        let dir_off = tempfile::tempdir().unwrap();
        let mut s1 = HysteresisBackendSession::new();
        let mut s2 = HysteresisBackendSession::new();
        let mut cb1 = |_| StepAction::Continue;
        let mut cb2 = |_| StepAction::Continue;
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_none,
            &fullmag_plan::plan(&problem_none).unwrap(),
            None,
            0.0,
            dir_none.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb1,
            &mut s1,
        )
        .unwrap();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_off,
            &fullmag_plan::plan(&problem_off).unwrap(),
            None,
            0.0,
            dir_off.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb2,
            &mut s2,
        )
        .unwrap();
        assert!(!dir_off.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME).exists());
        assert!(!dir_off.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME).exists());
        assert!(!dir_off.path().join(HYSTERESIS_SUPERVISOR_LIVE_JSONL_FILENAME).exists());
        let p_none: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir_none.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let p_off: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir_off.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(p_none.len(), p_off.len());
        for (a, b) in p_none.iter().zip(p_off.iter()) {
            assert_eq!(a.field_value_mT.to_bits(), b.field_value_mT.to_bits());
            assert_eq!(a.m_parallel.to_bits(), b.m_parallel.to_bits());
        }
        let prov: crate::types::ExecutionProvenance = serde_json::from_str(
            &std::fs::read_to_string(dir_off.path().join("hysteresis_execution_provenance.json"))
                .unwrap(),
        )
        .unwrap();
        assert!(prov.hysteresis_supervisor.is_none());
    }

    #[test]
    fn hysteresis_supervisor_adaptive_shrink_grow_escalation_and_budgets_cpu() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorSummary, HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };
        let display = || crate::interactive::DisplaySelectionState::default();

        // 1. Adaptive shrink + plateau grow + pinned 0.0 mT with small transverse bias.
        let mut sup = fullmag_ir::HysteresisSupervisorIR::auto();
        sup.adaptive_step = Some(fullmag_ir::AdaptiveFieldStepIR {
            min_step_mT: Some(5.0),
            max_step_mT: Some(40.0),
            flat_streak: 2,
            ..Default::default()
        });
        let problem = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup),
            Some([0.0, 2.0, 0.0]),
            default_pg_bb_settle_step(250, "continue_with_warning"),
        );
        let dir = tempfile::tempdir().unwrap();
        let mut cb = |_| StepAction::Continue;
        let mut sess = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &fullmag_plan::plan(&problem).unwrap(),
            None,
            0.0,
            dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb,
            &mut sess,
        )
        .unwrap();
        let summary: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(summary.rollbacks >= 1, "expected overshoot rollback near switching");
        assert!(summary.step_shrinks >= 1, "expected step shrink near switching");
        assert!(summary.step_grows >= 1, "expected plateau step growth on saturated tails");

        // 2. Solver escalation runs BEFORE honoring on_non_convergence='stop_stage'.
        let problem_esc = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(fullmag_ir::HysteresisSupervisorIR::conservative()),
            Some([0.0, 5.0, 0.0]),
            default_pg_bb_settle_step(1, "stop_stage"),
        );
        let mut problem_esc = problem_esc;
        if let StudyIR::Hysteresis {
            field_values_mT, ..
        } = &mut problem_esc.study
        {
            *field_values_mT = Some(vec![100.0, -60.0]);
        }
        let dir_esc = tempfile::tempdir().unwrap();
        let mut cb_e = |_| StepAction::Continue;
        let mut sess_e = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_esc,
            &fullmag_plan::plan(&problem_esc).unwrap(),
            None,
            0.0,
            dir_esc.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb_e,
            &mut sess_e,
        )
        .expect("solver_escalation='auto' must rescue non-converged step before stop_stage");
        let summary_esc: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir_esc.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(summary_esc.solver_escalations >= 1);

        // 3. Hard per-branch budgets always terminate cleanly.
        let mut sup_budget = fullmag_ir::HysteresisSupervisorIR::auto();
        sup_budget.budget = Some(fullmag_ir::SupervisorBudgetIR {
            max_rollbacks_per_branch: 1,
            max_probes_per_branch: 1,
            max_points_per_branch: 4,
            max_restarts: 0,
        });
        let problem_b = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup_budget),
            Some([0.0, 2.0, 0.0]),
            default_pg_bb_settle_step(150, "continue_with_warning"),
        );
        let dir_b = tempfile::tempdir().unwrap();
        let mut cb_b = |_| StepAction::Continue;
        let mut sess_b = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_b,
            &fullmag_plan::plan(&problem_b).unwrap(),
            None,
            0.0,
            dir_b.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb_b,
            &mut sess_b,
        )
        .expect("hard budget must terminate cleanly");
        let summary_b: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir_b.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(summary_b.budget_caps_hit >= 1);
    }

    #[test]
    fn hysteresis_supervisor_isothermal_and_restart_auto_cpu() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorLogArtifact, HysteresisSupervisorSummary,
            HYSTERESIS_SUPERVISOR_LOG_FILENAME, HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };
        let display = || crate::interactive::DisplaySelectionState::default();

        // 1. Mode 2 Isothermal finite-T dwell sweep (no MinimizeStep).
        let mut sup_iso = fullmag_ir::HysteresisSupervisorIR::custom();
        sup_iso.isothermal = Some(fullmag_ir::IsothermalPolicyIR {
            temperature_K: 300.0,
            dwell_time_s: 2.0e-12,
            average_window_s: 1.0e-12,
            timestep_s: 1.0e-13,
            seed: 42,
        });
        let mut problem_iso = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup_iso),
            None,
            SettleStepIR::DynamicsSettle {
                method: "heun_dynamics_settle".to_string(),
                damping: 0.5,
                max_steps: 20,
                applies_to: None,
                stop_criteria: None,
                timestep_s: Some(1.0e-13),
                max_pseudotime_s: None,
                max_physical_time_s: Some(2.0e-12),
                on_non_convergence: "continue_with_warning".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            },
        );
        if let StudyIR::Hysteresis {
            field_values_mT, ..
        } = &mut problem_iso.study
        {
            *field_values_mT = Some(vec![100.0, 0.0, -100.0]);
        }
        let dir_iso = tempfile::tempdir().unwrap();
        let mut cb_i = |_| StepAction::Continue;
        let mut sess_i = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_iso,
            &fullmag_plan::plan(&problem_iso).unwrap(),
            None,
            0.0,
            dir_iso.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb_i,
            &mut sess_i,
        )
        .expect("isothermal sweep must execute cleanly");
        let summary_iso: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir_iso.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(summary_iso.regime, "finite_temperature_isothermal");
        assert!(!summary_iso.energy_lyapunov_enabled);

        // 2. Standalone `restart_auto` (max_restarts = 1) when probe budget is exhausted on lock-in.
        let mut sup_restart = fullmag_ir::HysteresisSupervisorIR::custom();
        sup_restart.perturbation_probe =
            Some(fullmag_ir::SaddleProbeIR::with_policy(fullmag_ir::ToolPolicyIR::Auto));
        sup_restart.grains_policy = Some(fullmag_ir::ModelRealismPolicyIR::RestartAuto);
        sup_restart.budget = Some(fullmag_ir::SupervisorBudgetIR {
            max_rollbacks_per_branch: 4,
            max_probes_per_branch: 0,
            max_points_per_branch: 50,
            max_restarts: 1,
        });
        let mut problem_restart = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup_restart),
            None,
            default_pg_bb_settle_step(150, "continue_with_warning"),
        );
        if let StudyIR::Hysteresis {
            field_values_mT, ..
        } = &mut problem_restart.study
        {
            *field_values_mT = Some(vec![100.0, -60.0, -100.0]);
        }
        let dir_r = tempfile::tempdir().unwrap();
        let mut cb_r = |_| StepAction::Continue;
        let mut sess_r = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem_restart,
            &fullmag_plan::plan(&problem_restart).unwrap(),
            None,
            0.0,
            dir_r.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb_r,
            &mut sess_r,
        )
        .expect("restart_auto sweep must execute cleanly");
        let summary_r: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir_r.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(summary_r.restarts, 1, "must perform exactly one realism restart");
        assert!(
            !summary_r.preflight_realism_applied.is_empty(),
            "restarted run must record lowered Voronoi grains realism"
        );
        let log_r: HysteresisSupervisorLogArtifact = serde_json::from_str(
            &std::fs::read_to_string(dir_r.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(log_r
            .events
            .iter()
            .any(|e| e.outcome == "aborted_for_realism_restart"));
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn hysteresis_supervisor_cuda_fdm_pbc_escape_and_zero_rebuild() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorSummary, HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            return;
        }
        let mut sup = fullmag_ir::HysteresisSupervisorIR::auto();
        sup.adaptive_step = Some(fullmag_ir::AdaptiveFieldStepIR {
            min_step_mT: Some(5.0),
            max_step_mT: Some(40.0),
            ..Default::default()
        });
        let problem = ideal_pbc_stoner_wohlfarth_problem(
            "gpu",
            Some(sup),
            None,
            default_pg_bb_settle_step(300, "continue_with_warning"),
        );
        let plan = fullmag_plan::plan(&problem).expect("plan CUDA PBC supervised sweep");
        let dir = tempfile::tempdir().unwrap();
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut cb = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb,
            &mut session,
        )
        .expect("CUDA supervised PBC sweep must succeed");

        let stats = session.stats();
        assert_eq!(
            stats.fdm_cuda_create_count, 1,
            "Zero-Rebuild invariant: CUDA FDM backend must be created ONCE across entire supervised sweep"
        );
        assert!(stats.fdm_cuda_reuse_count > 0);
        assert_eq!(
            stats.fdm_cuda_magnetization_upload_count, 1,
            "Zero hot-loop H2D: magnetization uploaded ONCE at creation"
        );

        let pts: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let min_m = pts
            .iter()
            .map(|p| p.m_parallel)
            .fold(f64::INFINITY, f64::min);
        assert!(
            min_m < -0.95,
            "CUDA supervised PBC sweep must escape saddle and switch to -1 (got min m_par={min_m})"
        );

        let summary: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert!(summary.saddle_escapes >= 1);

        let prov: crate::types::ExecutionProvenance = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_execution_provenance.json"))
                .unwrap(),
        )
        .unwrap();
        if let Some(receipt) = prov.fdm_gpu_execution_receipt.as_ref() {
            assert_eq!(receipt.transfer_counts.hot_loop_full_vector_h2d_count, 0);
            assert_eq!(receipt.transfer_counts.hot_loop_full_vector_d2h_count, 0);
            if let Some(ws) = receipt.gpu_workspace.as_ref() {
                assert_eq!(ws.step_device_allocation_count, 0);
                assert_eq!(ws.step_fft_plan_creation_count, 0);
            }
        }
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn hysteresis_supervisor_native_fem_zero_rebuild_and_artifacts() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorSummary, HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };
        let _runtime_guard = fem_hysteresis_runtime_lock();
        let field_values = vec![150.0, 50.0, -50.0, -150.0];
        let pipeline = two_step_mixed_settle_pipeline();
        let mut problem = minimal_fem_hysteresis_problem("cpu", field_values, pipeline);
        if let StudyIR::Hysteresis { supervisor, .. } = &mut problem.study {
            *supervisor = Some(fullmag_ir::HysteresisSupervisorIR::auto());
        }
        let plan = fullmag_plan::plan(&problem).expect("plan supervised native FEM hysteresis");
        let BackendPlanIR::Fem(ref fem_plan) = plan.backend_plan else {
            panic!("expected FEM plan");
        };
        let stage_asset = crate::types::StageFemMeshAsset::build_from_fem_plan(fem_plan);
        let dir = tempfile::tempdir().unwrap();
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut cb = |_| StepAction::Continue;
        let mut session = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            Some(&stage_asset.identity),
            0.0,
            dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb,
            &mut session,
        )
        .expect("supervised native FEM sweep must succeed");

        let stats = session.stats();
        assert_eq!(
            stats.fem_native_create_count, 1,
            "Zero-Rebuild invariant: native FEM backend must be created ONCE"
        );
        assert!(stats.fem_native_reuse_count > 0);
        assert_eq!(stats.fem_native_magnetization_upload_count, 1);
        let summary: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(summary.mode, "auto");
        assert_eq!(summary.accepted_points, 4);
    }

    #[test]
    fn hysteresis_supervisor_pbc_stoner_wohlfarth_probe_cadence_2_recovers_true_hc_cpu() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorLogArtifact, HYSTERESIS_SUPERVISOR_LOG_FILENAME,
        };
        use std::collections::HashSet;

        let mut sup = fullmag_ir::HysteresisSupervisorIR::auto();
        sup.adaptive_step = Some(fullmag_ir::AdaptiveFieldStepIR {
            min_step_mT: Some(5.0),
            max_step_mT: Some(40.0),
            flat_streak: 2,
            grow_factor: 2.0,
            shrink_factor: 0.5,
            rollback_depth: 2,
            preserve_exact_fields_mT: vec![0.0, -10.0, 10.0],
            ..Default::default()
        });
        sup.solver_escalation = Some(fullmag_ir::ToolPolicyIR::Off);
        sup.perturbation_probe = Some(fullmag_ir::SaddleProbeIR {
            policy: fullmag_ir::ToolPolicyIR::Auto,
            angle_rad: 0.08,
            probe_every_n_locked: 2,
            ..Default::default()
        });
        sup.thermal_kick = Some(fullmag_ir::ThermalKickPolicyIR::with_policy(
            fullmag_ir::ToolPolicyIR::Off,
        ));

        // Ideal 2D-PBC Stoner-Wohlfarth with H_K = 2*Ku1/Ms = 2*40e3/800e3 = 100 mT.
        // Both descending and ascending sweeps accelerate to 40 mT step and visit:
        //   0 -> ±10 (certified) -> ±50 (skipped) -> ±90 (certified) -> ±130 (skipped past H_K!) -> ±170 (escapes).
        // Bisection must pop unprobed ±130 mT, restore certified ±90 mT, and bracket true H_c ~ 100 mT.
        // Use overdamped LLG with 20 nm in-plane cells (CFL-safe at dt=5 ps, 4x4x1=16 cells) so Stage A
        // rolls cleanly down from the unstable hilltop at ±105 mT in a few seconds on CPU without escalation.
        let fast_llg_step = SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 10.0,
            max_steps: 4000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: Some(5.0e-12),
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        };
        let mut problem = ideal_pbc_stoner_wohlfarth_problem("cpu", Some(sup), None, fast_llg_step);
        problem.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Box {
            name: "pbc_film".to_string(),
            size: [80e-9, 80e-9, 4e-9],
        }];
        if let Some(fdm_hints) = problem
            .backend_policy
            .discretization_hints
            .as_mut()
            .and_then(|h| h.fdm.as_mut())
        {
            fdm_hints.cell = [20e-9, 20e-9, 4e-9];
        }
        problem.materials[0].uniaxial_anisotropy = Some(4.0e4);
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            storage,
            ..
        } = &mut problem.study
        {
            *field_min_mT = Some(-200.0);
            *field_max_mT = Some(200.0);
            *field_step_mT = Some(20.0);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.1,
            });
        }

        let plan = fullmag_plan::plan(&problem).expect("plan H_K=100 mT supervised PBC sweep");
        let dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut cb = |_| StepAction::Continue;
        let mut sess = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb,
            &mut sess,
        )
        .expect("supervised PBC sweep with probe_every_n_locked=2 must succeed");

        let pts: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let metrics: HysteresisMetrics = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_metrics.json")).unwrap(),
        )
        .unwrap();
        let log: HysteresisSupervisorLogArtifact = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME)).unwrap(),
        )
        .unwrap();

        let hc = metrics.H_c.expect("H_c must be computed");
        let hc_minus = metrics
            .H_c_minus
            .expect("descending H_c_minus must be computed");
        let hc_plus = metrics
            .H_c_plus
            .expect("ascending H_c_plus must be computed");
        assert!(
            (95.0..=105.0).contains(&hc.abs()),
            "expected true |H_c| in [95.0, 105.0] mT (not locked at 120+ mT), got H_c={hc:.4} mT (H_c_minus={hc_minus:.4} mT, H_c_plus={hc_plus:.4} mT)"
        );
        assert!(
            (95.0..=105.0).contains(&hc_minus.abs()),
            "expected descending |H_c_minus| in [95.0, 105.0] mT, got {hc_minus:.4} mT"
        );
        assert!(
            (95.0..=105.0).contains(&hc_plus.abs()),
            "expected ascending |H_c_plus| in [95.0, 105.0] mT, got {hc_plus:.4} mT"
        );
        let rewind_events = log
            .events
            .iter()
            .filter(|e| e.message.contains("rewound") && e.message.contains("unprobed locked"))
            .count();
        assert!(
            rewind_events >= 2,
            "expected Detector 4 unprobed-point rewind on both branches when skipping past H_K=100 mT, got {rewind_events}"
        );

        // Unprobed rewind must leave zero duplicate point_ids in settle trace and clean snapshots.
        let trace: Vec<HysteresisSettleTraceEntry> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_settle_trace.json")).unwrap(),
        )
        .unwrap();
        let mut seen_point_ids = HashSet::new();
        let mut seen_primary_point_ids = HashSet::new();
        let mut last_pid: Option<usize> = None;
        for entry in &trace {
            let pid = entry.point_id.expect("trace entry must have point_id");
            if last_pid != Some(pid) {
                assert!(
                    seen_point_ids.insert(pid),
                    "non-contiguous duplicate point_id={pid} found in hysteresis_settle_trace.json after unprobed rewind"
                );
                last_pid = Some(pid);
            }
            if entry.step_index == 0 && entry.fallback_reason.is_none() {
                assert!(
                    seen_primary_point_ids.insert(pid),
                    "duplicate primary point_id={pid} found in hysteresis_settle_trace.json after unprobed rewind"
                );
            }
            assert!(
                (entry.field_value_mT - pts[pid].field_value_mT).abs() < 1e-6,
                "trace field {} disagrees with accepted point {} field {}",
                entry.field_value_mT,
                pid,
                pts[pid].field_value_mT
            );
        }
        assert_eq!(seen_point_ids.len(), pts.len());
        assert_eq!(seen_primary_point_ids.len(), pts.len());

        let snapshot_dirs: Vec<String> = std::fs::read_dir(dir.path().join("hysteresis_snapshots"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            snapshot_dirs.len(),
            pts.len(),
            "hysteresis_snapshots/ must contain no orphaned rolled-back snapshots"
        );
    }

    #[test]
    fn hysteresis_supervisor_two_point_rollback_cleans_trace_and_snapshots_cpu() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorLogArtifact, HysteresisSupervisorRecorder, PointEnergySnapshot,
            SupervisorRingHistory, HYSTERESIS_SUPERVISOR_LOG_FILENAME,
        };
        use std::collections::HashSet;

        // Part A: End-to-end 2-point rollback on switching jump with every_step snapshots.
        let mut sup = fullmag_ir::HysteresisSupervisorIR::custom();
        sup.adaptive_step = Some(fullmag_ir::AdaptiveFieldStepIR {
            enable_shrink: true,
            enable_grow: false,
            min_step_mT: Some(1.25),
            max_step_mT: Some(20.0),
            max_dm: 0.15,
            rollback_depth: 2,
            ..Default::default()
        });
        sup.solver_escalation = Some(fullmag_ir::ToolPolicyIR::Auto);

        // Ku1=1.5e4 -> H_K=37.5 mT with 5 mT transverse bias switches around -24 mT:
        // +60 -> +40 -> +20 -> 0 -> -20 -> -40 (1-pt rollback, dH 20->10) -> -30 (2-pt rollback, pops -20!).
        let mut problem = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup),
            Some([0.0, 5.0, 0.0]),
            default_pg_bb_settle_step(300, "continue_with_warning"),
        );
        problem.materials[0].uniaxial_anisotropy = Some(1.5e4);
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            storage,
            ..
        } = &mut problem.study
        {
            *field_min_mT = Some(-60.0);
            *field_max_mT = Some(60.0);
            *field_step_mT = Some(20.0);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.1,
            });
        }

        let plan = fullmag_plan::plan(&problem).expect("plan 2-point rollback sweep");
        let dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut cb = |_| StepAction::Continue;
        let mut sess = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &plan,
            None,
            0.0,
            dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb,
            &mut sess,
        )
        .expect("2-point rollback supervised sweep must succeed");

        let log: HysteresisSupervisorLogArtifact = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME)).unwrap(),
        )
        .unwrap();
        assert!(
            log.events
                .iter()
                .any(|e| e.detector == "overshoot_jump" && e.message.contains("2-point")),
            "expected Detector 3 2-point rollback to trigger"
        );

        let pts: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let trace: Vec<HysteresisSettleTraceEntry> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_settle_trace.json")).unwrap(),
        )
        .unwrap();

        let mut seen_point_ids = HashSet::new();
        let mut seen_primary_point_ids = HashSet::new();
        let mut last_pid: Option<usize> = None;
        for entry in &trace {
            let pid = entry.point_id.expect("trace entry must have point_id");
            if last_pid != Some(pid) {
                assert!(
                    seen_point_ids.insert(pid),
                    "duplicate point_id={pid} leaked into hysteresis_settle_trace.json across 2-point rollback"
                );
                last_pid = Some(pid);
            }
            if entry.step_index == 0 && entry.fallback_reason.is_none() {
                assert!(
                    seen_primary_point_ids.insert(pid),
                    "duplicate primary point_id={pid} leaked into hysteresis_settle_trace.json across 2-point rollback"
                );
            }
            assert!(
                (entry.field_value_mT - pts[pid].field_value_mT).abs() < 1e-6,
                "trace field {} disagrees with accepted point {} field {}",
                entry.field_value_mT,
                pid,
                pts[pid].field_value_mT
            );
        }
        assert_eq!(seen_point_ids.len(), pts.len());
        assert_eq!(seen_primary_point_ids.len(), pts.len());

        // Every JSON snapshot file must correspond 1:1 with accepted points and match field_value_mT.
        let mut snapshot_dirs: Vec<String> =
            std::fs::read_dir(dir.path().join("hysteresis_snapshots"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
        snapshot_dirs.sort();
        let mut expected_ids: Vec<String> = pts
            .iter()
            .map(|p| p.snapshot_id.clone().expect("every_step stores snapshot_id"))
            .collect();
        expected_ids.sort();
        assert_eq!(snapshot_dirs, expected_ids);
        for pt in &pts {
            let sid = pt.snapshot_id.as_deref().unwrap();
            let snap_json: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(
                    dir.path()
                        .join("hysteresis_snapshots")
                        .join(sid)
                        .join("m.json"),
                )
                .unwrap(),
            )
            .unwrap();
            let snap_field = snap_json["field_value_mT"].as_f64().unwrap();
            assert!(
                (snap_field - pt.field_value_mT).abs() < 1e-6,
                "snapshot {sid} field {snap_field} disagrees with accepted point field {}",
                pt.field_value_mT
            );
        }

        // Zarr index files must have zero duplicate/orphaned rows after 2-point rollback.
        for rel_csv in ["hysteresis.zarr/fields/m/samples.csv", "hysteresis.zarr/points.csv"] {
            let csv = std::fs::read_to_string(dir.path().join(rel_csv)).unwrap();
            let rows: Vec<&str> = csv.lines().skip(1).filter(|l| !l.trim().is_empty()).collect();
            assert_eq!(
                rows.len(),
                pts.len(),
                "{rel_csv} row count {} must equal accepted points {}",
                rows.len(),
                pts.len()
            );
            let mut seen_sids = HashSet::new();
            for row in rows {
                let sid = row.split(',').nth(1).unwrap();
                assert!(
                    seen_sids.insert(sid.to_string()),
                    "duplicate snapshot_id '{sid}' in {rel_csv}"
                );
            }
        }

        // Part B: Direct pop_last_accepted_point check verifies physical deletion of rolled-back
        // JSON snapshot directory and Zarr chunk when not overwritten by a subsequent point.
        let pop_dir = tempfile::tempdir().expect("tempdir");
        let planned_sup = plan.hysteresis_supervisor().unwrap();
        let mut recorder = HysteresisSupervisorRecorder::new(planned_sup, pop_dir.path()).unwrap();
        let mut history: SupervisorRingHistory<SupervisedAcceptedMeta> =
            SupervisorRingHistory::new(2);
        let mut points_vec = Vec::new();
        let mut major_states = Some(Vec::new());
        let mut trace_vec = Vec::new();
        let mut steps_vec = Vec::new();
        let mut global_step: u64 = 0;
        let mut branch_accepted: u32 = 0;
        let m_dummy = vec![[1.0, 0.0, 0.0]; 4];

        for (idx, field_val) in [(0usize, 20.0_f64), (1usize, -20.0_f64)] {
            let sid = format!("hysteresis_point_{:03}", idx + 1);
            let trace_start = trace_vec.len();
            let steps_start = steps_vec.len();
            let gstep_start = global_step;
            trace_vec.push(HysteresisSettleTraceEntry {
                point_id: Some(idx),
                protocol_role: Some("major_descending".to_string()),
                field_value_mT: field_val,
                step_index: 0,
                solver_steps: Some(1),
                solve_wall_time_ns: Some(1),
                algorithm_id: "projected_gradient_bb".to_string(),
                method: "projected_gradient_bb".to_string(),
                status: "converged".to_string(),
                stop_reason: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
                fallback_reason: None,
                retry_attempt: 0,
                resolved_timestep_s: None,
                resolved_parameters: None,
                torque: Some(0.0),
                energy: Some(0.0),
            });
            steps_vec.push(StepStats::default());
            global_step += 1;
            write_hysteresis_magnetization_snapshot(
                pop_dir.path(),
                &sid,
                idx,
                field_val,
                [2, 2, 1],
                &m_dummy,
                "volume",
                None,
                "every_step",
                HysteresisSnapshotIndexMetadata {
                    branch_id: Some("descending"),
                    protocol_role: Some("major_descending"),
                },
            )
            .unwrap();
            let pt = pts[0].clone();
            let mut pt = pt;
            pt.point_id = idx;
            pt.field_value_mT = field_val;
            pt.snapshot_id = Some(sid.clone());
            major_states.as_mut().unwrap().push(HysteresisMajorPointState {
                point: pt.clone(),
                magnetization: m_dummy.clone(),
            });
            points_vec.push(pt);
            history.push_saved(
                idx as u32,
                SupervisedAcceptedMeta {
                    snapshot: PointEnergySnapshot::from_step_stats(
                        field_val,
                        [0.0; 3],
                        [1.0, 0.0, 0.0],
                        1.0,
                        &StepStats::default(),
                    ),
                    point_id: idx,
                    probed_or_not_locked: true,
                    settle_trace_start: trace_start,
                    steps_stats_start: steps_start,
                    global_step_count_start: gstep_start,
                    snapshot_rel_path: Some(PathBuf::from("hysteresis_snapshots").join(&sid)),
                },
            );
            branch_accepted += 1;
            recorder.summary.accepted_points += 1;
        }

        assert!(pop_dir
            .path()
            .join("hysteresis_snapshots/hysteresis_point_002/m.json")
            .exists());
        assert!(pop_dir.path().join("hysteresis.zarr/fields/m/1.0.0").exists());

        let popped = pop_last_accepted_point(
            &mut history,
            &mut points_vec,
            &mut major_states,
            &mut trace_vec,
            &mut steps_vec,
            &mut global_step,
            &mut branch_accepted,
            &mut recorder,
            pop_dir.path(),
        )
        .unwrap()
        .expect("popped point 1");
        assert_eq!(popped.point_id, 1);
        assert_eq!(points_vec.len(), 1);
        assert_eq!(major_states.as_ref().unwrap().len(), 1);
        assert_eq!(trace_vec.len(), 1);
        assert_eq!(steps_vec.len(), 1);
        assert_eq!(global_step, 1);
        assert_eq!(branch_accepted, 1);
        assert_eq!(recorder.summary.accepted_points, 1);
        assert!(
            !pop_dir
                .path()
                .join("hysteresis_snapshots/hysteresis_point_002")
                .exists(),
            "rolled-back snapshot directory must be deleted from disk"
        );
        assert!(
            !pop_dir.path().join("hysteresis.zarr/fields/m/1.0.0").exists(),
            "rolled-back Zarr chunk must be deleted from disk"
        );
        assert!(pop_dir
            .path()
            .join("hysteresis_snapshots/hysteresis_point_001/m.json")
            .exists());
        let samples_after =
            std::fs::read_to_string(pop_dir.path().join("hysteresis.zarr/fields/m/samples.csv"))
                .unwrap();
        let data_rows: Vec<&str> = samples_after
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
            .collect();
        assert_eq!(data_rows.len(), 1);
        assert!(data_rows[0].contains("hysteresis_point_001"));
    }

    #[test]
    fn hysteresis_supervisor_restart_auto_early_abort_and_clean_snapshots_cpu() {
        use crate::hysteresis_supervisor::{
            HysteresisSupervisorLogArtifact, HysteresisSupervisorSummary,
            HYSTERESIS_SUPERVISOR_LOG_FILENAME, HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME,
        };
        use std::collections::HashSet;

        let mut sup_restart = fullmag_ir::HysteresisSupervisorIR::custom();
        sup_restart.perturbation_probe = Some(fullmag_ir::SaddleProbeIR::with_policy(
            fullmag_ir::ToolPolicyIR::Auto,
        ));
        sup_restart.grains_policy = Some(fullmag_ir::ModelRealismPolicyIR::RestartAuto);
        sup_restart.budget = Some(fullmag_ir::SupervisorBudgetIR {
            max_rollbacks_per_branch: 4,
            max_probes_per_branch: 0,
            max_points_per_branch: 50,
            max_restarts: 1,
        });

        let mut problem = ideal_pbc_stoner_wohlfarth_problem(
            "cpu",
            Some(sup_restart),
            None,
            default_pg_bb_settle_step(150, "continue_with_warning"),
        );
        if let StudyIR::Hysteresis {
            field_min_mT,
            field_max_mT,
            field_step_mT,
            storage,
            ..
        } = &mut problem.study
        {
            *field_min_mT = Some(-100.0);
            *field_max_mT = Some(100.0);
            *field_step_mT = Some(20.0);
            *storage = Some(fullmag_ir::HysteresisStorageIR {
                scalar_history: true,
                magnetization: "every_step".to_string(),
                every_n: 1,
                key_events: false,
                key_event_threshold_dm: 0.1,
            });
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let display = || crate::interactive::DisplaySelectionState::default();
        let mut cb = |_| StepAction::Continue;
        let mut sess = HysteresisBackendSession::new();
        run_planned_hysteresis_with_live_preview_and_session(
            &problem,
            &fullmag_plan::plan(&problem).unwrap(),
            None,
            0.0,
            dir.path(),
            u64::MAX,
            &display,
            None,
            false,
            None,
            &mut cb,
            &mut sess,
        )
        .expect("restart_auto sweep must succeed");

        let summary: HysteresisSupervisorSummary = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_SUMMARY_FILENAME))
                .unwrap(),
        )
        .unwrap();
        let log: HysteresisSupervisorLogArtifact = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(HYSTERESIS_SUPERVISOR_LOG_FILENAME)).unwrap(),
        )
        .unwrap();
        let pts: Vec<HysteresisPoint> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_points.json")).unwrap(),
        )
        .unwrap();
        let trace: Vec<HysteresisSettleTraceEntry> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("hysteresis_settle_trace.json")).unwrap(),
        )
        .unwrap();

        assert_eq!(summary.restarts, 1);
        let abort_idx = log
            .events
            .iter()
            .position(|e| e.outcome == "aborted_for_realism_restart")
            .expect("must log aborted_for_realism_restart");
        assert!(
            log.events[..abort_idx]
                .iter()
                .all(|e| e.branch_id.as_deref() != Some("ascending")),
            "attempt 0 must abort on the first locked branch without running ascending branch"
        );
        assert!(
            log.events[..abort_idx]
                .iter()
                .any(|e| e.branch_id.as_deref() == Some("descending")
                    && e.outcome == "budget_exhausted"),
            "attempt 0 must hit probe budget on descending branch"
        );

        // Attempt 0 accepts only +100, +80, +60, +40, +20, 0 (6 pts) before aborting at -20 mT;
        // Attempt 1 accepts full major loop (11 descending + 10 ascending = 21 pts).
        assert_eq!(pts.len(), 21);
        assert_eq!(
            summary.accepted_points,
            6 + 21,
            "attempt 0 must abort immediately on first locked field instead of completing both branches"
        );

        // Snapshot directory & Zarr indices must contain ONLY attempt 1's 21 snapshots (zero orphans).
        let mut snapshot_dirs: Vec<String> =
            std::fs::read_dir(dir.path().join("hysteresis_snapshots"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
        snapshot_dirs.sort();
        let mut expected_ids: Vec<String> = pts
            .iter()
            .map(|p| p.snapshot_id.clone().expect("every_step stores snapshot_id"))
            .collect();
        expected_ids.sort();
        assert_eq!(snapshot_dirs, expected_ids);

        for rel_csv in ["hysteresis.zarr/fields/m/samples.csv", "hysteresis.zarr/points.csv"] {
            let csv = std::fs::read_to_string(dir.path().join(rel_csv)).unwrap();
            let rows: Vec<&str> = csv.lines().skip(1).filter(|l| !l.trim().is_empty()).collect();
            assert_eq!(
                rows.len(),
                pts.len(),
                "{rel_csv} must have only attempt 1 rows ({}), found {}",
                pts.len(),
                rows.len()
            );
            let mut seen = HashSet::new();
            for row in rows {
                let sid = row.split(',').nth(1).unwrap();
                assert!(
                    seen.insert(sid.to_string()),
                    "duplicate snapshot_id '{sid}' leaked from attempt 0 into {rel_csv}"
                );
            }
        }

        let mut seen_trace_ids = HashSet::new();
        let mut seen_primary_ids = HashSet::new();
        let mut last_trace_pid: Option<usize> = None;
        for entry in &trace {
            let pid = entry.point_id.expect("trace entry must have point_id");
            if last_trace_pid != Some(pid) {
                assert!(
                    seen_trace_ids.insert(pid),
                    "duplicate point_id={pid} in hysteresis_settle_trace.json after restart"
                );
                last_trace_pid = Some(pid);
            }
            if entry.step_index == 0 && entry.fallback_reason.is_none() {
                assert!(
                    seen_primary_ids.insert(pid),
                    "duplicate primary point_id={pid} in hysteresis_settle_trace.json after restart"
                );
            }
            assert!(
                (entry.field_value_mT - pts[pid].field_value_mT).abs() < 1e-6,
                "trace field {} disagrees with accepted point {} field {}",
                entry.field_value_mT,
                pid,
                pts[pid].field_value_mT
            );
        }
        assert_eq!(seen_trace_ids.len(), pts.len());
        assert_eq!(seen_primary_ids.len(), pts.len());
    }
}
