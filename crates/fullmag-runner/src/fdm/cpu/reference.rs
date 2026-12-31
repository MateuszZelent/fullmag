//! CPU reference engine: executes FDM LLG via `fullmag-engine`.
//!
//! This remains the calibration baseline for terms that are not yet wired
//! into the native CUDA backend.

mod fft_backend;
mod step_recovery;

pub(crate) use step_recovery::supports_step_recovery;

#[cfg(test)]
pub(crate) use fft_backend::resolve_cpu_fft_backend_for_demag;
pub(crate) use fft_backend::{
    resolve_cpu_fft_backend_name_for_demag, resolve_cpu_fft_execution_for_demag,
};

use fullmag_engine::{
    magnetoelastic::{MagnetoelasticParams, PrescribedStrainField},
    AdaptiveStepConfig, AxisBoundary, CellSize, CubicAnisotropyConfig, EffectiveFieldTerms,
    EngineError, EngineErrorCode, EvaluationRequest, ExchangeLlgProblem, ExchangeLlgState,
    ExchangeLlgStateSoA, FdmBoundaryPolicy, FdmCpuSolverCheckpointV1,
    FftWorkspace, GridShape, IntegratorBuffers, LlgConfig, MagnetoelasticTermConfig,
    MaterialParameters, OerstedCylinderConfig, ProjectionPolicy, RegionalFieldDriveTerm,
    ResolvedFdmPeriodicWorkspace, SlonczewskiSttConfig, SotConfig, SotFormula, StepReport,
    TimeIntegrator, UniaxialAnisotropyConfig, Vector3, ZhangLiFormula, ZhangLiSttConfig,
};
use fullmag_ir::{
    AdaptiveTimeStepIR, ExecutionPrecision, FdmPlanIR, FdmProjectionPolicyIR, IntegratorChoice,
    OutputIR, RelaxationAlgorithmIR, RelaxationControlIR, StageCompletionIR,
};

use super::spin_transport::{
    FdmCoupledCheckpoint, FdmSpinTransportEvaluation, FdmSpinTransportWorkflow,
};
use crate::artifact_pipeline::{ArtifactPipelineSender, ArtifactRecorder, CpuAdaptiveAttemptBatch};
use crate::constraints::{FrozenSpinsCheckpointV1, FROZEN_SPINS_CHECKPOINT_SCHEMA};
use crate::derived_fields::{
    compute_torque_field_with_damping, max_torque_residual_apm_from_field,
};
#[cfg(test)]
use crate::derived_fields::compute_torque_field;
use crate::fdm::{artifacts::select_state_observable_field, validate_single_grid_budget};
use crate::interactive_runtime::{display_is_global_scalar, display_refresh_due};
use crate::preview::{
    build_grid_preview_field, build_grid_scalar_preview_field, flatten_vectors, select_observables,
};
use crate::quantities::{
    active_fdm_preview_quantities, field_materialization_quantity_ids, normalized_quantity_name,
    QuantityId,
};
use crate::relaxation::{
    apply_energy_minimizer_provenance, cpu_direct_minimizer_realization, execute_nonlinear_cg,
    execute_projected_gradient_bb, llg_overdamped_uses_pure_damping, RelaxationEnergyPlateauWindow,
    RelaxationTorqueConfirmation, NATIVE_LLG_TIME_INTEGRATOR_REALIZATION,
};
#[cfg(any(feature = "cuda", feature = "fem-gpu"))]
use crate::relaxation::{
    execute_nonlinear_cg_with_observer, execute_projected_gradient_bb_with_observer,
    DirectMinimizerAcceptedSample, DirectMinimizerAcceptedStateObserver,
};
use crate::scalar_metrics::{
    apply_average_m_to_step_stats_with_active_mask, scalar_outputs_request_average_m,
    scalar_row_due, single_object_scalars,
};
use crate::schedules::{
    collect_field_schedules, collect_scalar_schedules, same_time, FieldScheduleClock,
    OutputSchedule,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, FdmCpuEvaluationTelemetry, FdmCpuStateLayoutProvenance,
    FdmCpuStepTransactionTelemetry, FdmFftRuntimeTelemetry, FieldSnapshot,
    LiveFieldMaterializationState, LiveFieldMaterializationStatus, LivePreviewField,
    LivePreviewRequest, LiveStepConsumer, RunError, RunResult, RunStatus, StateObservables,
    StepAction, StepStats, StepUpdate,
};
#[cfg(test)]
use crate::FDM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA;
use crate::{FdmCpuAcceptedStateSnapshotV1, FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE};

use sha2::{Digest, Sha256};
use std::time::Instant;

const MAX_COUPLED_ADAPTIVE_REJECTIONS: u64 = 50;
const FDM_ABM3_RUNNER_CHECKPOINT_SCHEMA: &str = "fullmag.fdm.cpu.abm3-checkpoint.v1";
fn fdm_cpu_accepted_state_snapshot(
    plan: &FdmPlanIR,
    accepted_step: u64,
    time_seconds: f64,
    dt_seconds: Option<f64>,
    transactional_state_digest: &str,
    magnetization: &[[f64; 3]],
) -> Result<Option<FdmCpuAcceptedStateSnapshotV1>, RunError> {
    // The transactional CPU digest covers magnetization, integrator memory,
    // and the accepted thermal RNG interval. Coupled transport and Frozen
    // Spins own additional primary carriers, so this lane must stay unavailable
    // until those carriers are supplied explicitly.
    if !plan.spin_transport_plans.is_empty() || plan.frozen_spins.is_some() {
        return Ok(None);
    }
    let clock = crate::ObservationClock {
        accepted_step,
        time_seconds,
        dt_seconds,
    };
    FdmCpuAcceptedStateSnapshotV1::from_transactional_state(
        clock,
        transactional_state_digest,
        magnetization,
    )
    .map(Some)
    .map_err(|error| RunError {
        message: format!("materializing FDM CPU accepted state snapshot: {error}"),
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FdmAbm3RunnerCheckpointV1 {
    schema: String,
    plan_sha256: String,
    step: u64,
    last_dt: f64,
    thermal_seed: u64,
    thermal_counter: u64,
    solver: FdmCpuSolverCheckpointV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frozen_spins: Option<FrozenSpinsCheckpointV1>,
}

pub(super) fn fdm_abm3_plan_sha256(plan: &FdmPlanIR) -> Result<String, RunError> {
    let bytes = serde_json::to_vec(plan).map_err(|error| RunError {
        message: format!("serializing FDM plan for ABM3 checkpoint identity: {error}"),
    })?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn fdm_abm3_checkpoint_value(
    plan: &FdmPlanIR,
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    state_soa: Option<&ExchangeLlgStateSoA>,
    step: u64,
    last_dt: f64,
) -> Result<Option<serde_json::Value>, RunError> {
    if plan.integrator != Some(IntegratorChoice::Abm3) {
        return Ok(None);
    }
    let solver = state_soa
        .map(ExchangeLlgStateSoA::to_aos)
        .unwrap_or_else(|| state.clone())
        .solver_checkpoint();
    serde_json::to_value(FdmAbm3RunnerCheckpointV1 {
        schema: FDM_ABM3_RUNNER_CHECKPOINT_SCHEMA.to_string(),
        plan_sha256: fdm_abm3_plan_sha256(plan)?,
        step,
        last_dt,
        thermal_seed: problem.thermal_seed,
        thermal_counter: problem.thermal_step(),
        solver,
        frozen_spins: frozen_spins_checkpoint(
            plan,
            problem,
            state,
            step,
            state.time_seconds,
            last_dt,
        )?,
    })
    .map(Some)
    .map_err(|error| RunError {
        message: format!("serializing FDM CPU ABM3 checkpoint: {error}"),
    })
}

fn stage_endpoint_roundoff(stage_end_time_s: f64, dt_s: f64) -> f64 {
    32.0 * f64::EPSILON
        * stage_end_time_s
            .abs()
            .max(dt_s.abs())
            .max(f64::MIN_POSITIVE)
}

fn stage_endpoint_reached(
    current_time_s: f64,
    stage_end_time_s: f64,
    dt_s: f64,
    fixed_solver_clock: bool,
) -> bool {
    // A resumed stage may itself span only one ULP of its absolute start.
    // Keep the relative tolerance for accumulated arithmetic error bounded
    // by the step being tested, including a clipped first step.
    let roundoff = if fixed_solver_clock {
        // Match the CUDA fixed-step clock after long sequences of additions.
        // Do not advance or relabel the state to absorb the remainder.
        (stage_end_time_s.abs() * 1.0e-12).min(crate::schedules::OUTPUT_TIME_TOLERANCE)
    } else {
        stage_endpoint_roundoff(stage_end_time_s, dt_s)
    };
    let tol = roundoff.min(dt_s.abs() * 1.0e-9);
    current_time_s >= stage_end_time_s || stage_end_time_s - current_time_s <= tol
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CoupledAdaptiveDecision {
    Accepted(f64),
    Retry(f64),
    DtMinExhausted,
    NonFinite,
}

fn coupled_adaptive_dt_min_reached(dt: f64, dt_min: f64) -> bool {
    dt <= dt_min || (dt - dt_min).abs() <= dt_min * (4.0 * f64::EPSILON)
}

fn decide_coupled_adaptive_step(
    error: f64,
    dt: f64,
    adaptive: &AdaptiveTimeStepIR,
) -> CoupledAdaptiveDecision {
    if !error.is_finite() {
        return CoupledAdaptiveDecision::NonFinite;
    }

    let dt_max = adaptive.dt_max.unwrap_or(f64::INFINITY);
    let factor = if error == 0.0 {
        adaptive.growth_limit
    } else {
        (adaptive.safety * error.powf(-1.0 / 3.0))
            .clamp(adaptive.shrink_limit, adaptive.growth_limit)
    };
    let mut next_dt = (dt * factor).clamp(adaptive.dt_min, dt_max);
    if error <= 1.0 {
        return if next_dt.is_finite() {
            CoupledAdaptiveDecision::Accepted(next_dt)
        } else {
            CoupledAdaptiveDecision::NonFinite
        };
    }
    if coupled_adaptive_dt_min_reached(dt, adaptive.dt_min) {
        return CoupledAdaptiveDecision::DtMinExhausted;
    }
    if next_dt >= dt {
        let decreased = dt.next_down();
        if decreased > 0.0 && decreased >= adaptive.dt_min {
            next_dt = decreased;
        } else {
            return CoupledAdaptiveDecision::DtMinExhausted;
        }
    }
    if next_dt.is_finite() {
        CoupledAdaptiveDecision::Retry(next_dt)
    } else {
        CoupledAdaptiveDecision::NonFinite
    }
}

#[cfg(test)]
thread_local! {
    static OBSERVE_STATE_CALLS: std::cell::Cell<usize> = std::cell::Cell::new(0);
    static DIRECT_H_EFF_ASSEMBLIES: std::cell::Cell<usize> = std::cell::Cell::new(0);
}

#[cfg(test)]
pub(crate) fn reset_observe_state_calls() {
    OBSERVE_STATE_CALLS.with(|calls| calls.set(0));
}

#[cfg(test)]
pub(crate) fn reset_direct_field_assembly_calls() {
    DIRECT_H_EFF_ASSEMBLIES.with(|calls| calls.set(0));
}

#[cfg(test)]
pub(crate) fn observe_state_call_count() -> usize {
    OBSERVE_STATE_CALLS.with(|calls| calls.get())
}

#[cfg(test)]
pub(crate) fn direct_h_eff_assembly_call_count() -> usize {
    DIRECT_H_EFF_ASSEMBLIES.with(|calls| calls.get())
}

#[cfg(test)]
fn increment_observe_state_calls() {
    OBSERVE_STATE_CALLS.with(|calls| calls.set(calls.get() + 1));
}

#[cfg(test)]
fn increment_direct_h_eff_assembly_calls() {
    DIRECT_H_EFF_ASSEMBLIES.with(|calls| calls.set(calls.get() + 1));
}

/// Build a `ZhangLiSttConfig` from plan fields if ZL STT is requested.
fn build_mel(plan: &FdmPlanIR) -> Result<Option<MagnetoelasticTermConfig>, RunError> {
    if let Some(forms) = fullmag_engine::fdm::cpu::elastodynamics::prescribed::single_forms(plan)
        .map_err(|e| RunError { message: format!("FDM prescribed magnetoelasticity: {e}") })? {
        return Ok(Some(MagnetoelasticTermConfig {
            params: MagnetoelasticParams { b1: 0.0, b2: 0.0, ms: plan.material.saturation_magnetisation },
            strain: PrescribedStrainField::Quadratic(forms),
        }));
    }
    Ok(build_legacy_mel(plan))
}

fn build_legacy_mel(plan: &FdmPlanIR) -> Option<MagnetoelasticTermConfig> {
    let b1 = plan.mel_b1?;
    let strain = plan.mel_uniform_strain?;
    Some(MagnetoelasticTermConfig {
        params: MagnetoelasticParams {
            b1,
            b2: plan.mel_b2.unwrap_or(0.0),
            ms: plan.material.saturation_magnetisation,
        },
        strain: PrescribedStrainField::Uniform(strain),
    })
}

fn build_sot(plan: &FdmPlanIR) -> Option<SotConfig> {
    let je = plan.sot_current_density?;
    let sigma = plan.sot_sigma?;
    let thickness = plan.sot_thickness?;
    if je == 0.0 || thickness <= 0.0 {
        return None;
    }
    Some(SotConfig {
        formula: match plan.sot_formula_version.as_deref() {
            Some("prescribed_sot.fullmag.v1") => SotFormula::FullmagV1,
            _ => SotFormula::LegacyFullmagV0,
        },
        current_density: je,
        xi_dl: plan.sot_xi_dl.unwrap_or(0.0),
        xi_fl: plan.sot_xi_fl.unwrap_or(0.0),
        sigma,
        thickness,
        active_mask: plan.sot_active_mask.clone(),
        envelope: plan.sot_envelope.clone(),
    })
}

fn has_slonczewski_stt(plan: &FdmPlanIR) -> bool {
    plan.current_density.is_some()
        && plan.stt_degree.is_some()
        && plan.stt_spin_polarization.is_some()
        && plan.stt_lambda.is_some()
}

fn has_zhang_li_stt(plan: &FdmPlanIR) -> bool {
    plan.current_density.is_some() && plan.stt_degree.is_some() && !has_slonczewski_stt(plan)
}

fn build_zl_stt(plan: &FdmPlanIR) -> Option<ZhangLiSttConfig> {
    if !has_zhang_li_stt(plan) {
        return None;
    }
    let j = plan.current_density?;
    let p = plan.stt_degree?;
    if j[0] == 0.0 && j[1] == 0.0 && j[2] == 0.0 || p <= 0.0 {
        return None;
    }
    Some(ZhangLiSttConfig {
        formula: match plan.zhang_li_formula_version.as_deref() {
            Some("zhang_li.mumax3.v1") => ZhangLiFormula::Mumax3V1,
            Some("zhang_li.fullmag.v1") => ZhangLiFormula::FullmagV1,
            Some("zhang_li.fullmag.v2") => ZhangLiFormula::FullmagV2,
            _ => ZhangLiFormula::LegacyFullmagV0,
        },
        current_density: j,
        spin_polarization: p,
        non_adiabaticity: plan.stt_beta.unwrap_or(0.0),
    })
}

/// Build a `SlonczewskiSttConfig` from plan fields if Slonczewski STT is requested.
/// `cell_dz` is the cell thickness in z used as the layer thickness when none is
/// provided elsewhere.
fn build_slon_stt(plan: &FdmPlanIR, cell_dz: f64) -> Option<SlonczewskiSttConfig> {
    if !has_slonczewski_stt(plan) {
        return None;
    }
    let p_axis = plan.stt_spin_polarization?;
    let lam = plan.stt_lambda?;
    if lam <= 0.0 {
        return None;
    }
    let j = plan.current_density?;
    let j_mag = (j[0] * j[0] + j[1] * j[1] + j[2] * j[2]).sqrt();
    if j_mag == 0.0 {
        return None;
    }
    // Use explicit thickness if provided, otherwise fall back to cell_dz (like amumax)
    let thickness = plan.stt_thickness.unwrap_or(cell_dz);
    let (current_density_magnitude, current_sign, active_mask) = match plan
        .slonczewski_formula_version
        .as_deref()
        .unwrap_or("slonczewski.legacy_fullmag.v0")
    {
        "slonczewski.fullmag.v2" => {
            let n = plan.slonczewski_stack_normal?;
            let active_mask = plan.slonczewski_active_mask.clone()?;
            let n_norm = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let signed_normal_current = (j[0] * n[0] + j[1] * n[1] + j[2] * n[2]) / n_norm;
            if !signed_normal_current.is_finite() || signed_normal_current == 0.0 {
                return None;
            }
            (
                signed_normal_current.abs(),
                signed_normal_current.signum(),
                Some(active_mask),
            )
        }
        "slonczewski.legacy_fullmag.v0" => (
            j_mag,
            match plan.stt_fixed_layer_position.as_deref().unwrap_or("top") {
                "bottom" => -1.0,
                _ => 1.0,
            },
            None,
        ),
        _ => return None,
    };
    Some(SlonczewskiSttConfig {
        formula: match plan.slonczewski_formula_version.as_deref() {
            Some("slonczewski.fullmag.v2") => fullmag_engine::SlonczewskiFormula::FullmagV2,
            _ => fullmag_engine::SlonczewskiFormula::LegacyFullmagV0,
        },
        current_density_magnitude,
        spin_polarization_axis: p_axis,
        lambda: lam,
        epsilon_prime: plan.stt_epsilon_prime.unwrap_or(0.0),
        degree: plan.stt_degree.unwrap_or(1.0),
        thickness,
        current_sign,
        active_mask,
    })
}

/// Build an `OerstedCylinderConfig` from plan fields if Oersted is requested.
fn build_oersted(plan: &FdmPlanIR) -> Option<OerstedCylinderConfig> {
    if !plan.has_oersted_cylinder {
        return None;
    }
    let current = plan.oersted_current?;
    let radius = plan.oersted_radius?;
    if radius <= 0.0 {
        return None;
    }
    // The FDM engine locates cell centres relative to the lower grid corner.
    let world_center = plan.oersted_center.unwrap_or([0.0; 3]);
    Some(OerstedCylinderConfig {
        current,
        radius,
        center: std::array::from_fn(|axis| world_center[axis] - plan.origin_m[axis]),
        axis: plan.oersted_axis.unwrap_or([0.0, 0.0, 1.0]),
        time_dep_kind: plan.oersted_time_dep_kind,
        time_dep_freq: plan.oersted_time_dep_freq,
        time_dep_phase: plan.oersted_time_dep_phase,
        time_dep_offset: plan.oersted_time_dep_offset,
        time_dep_t_on: plan.oersted_time_dep_t_on,
        time_dep_t_off: plan.oersted_time_dep_t_off,
    })
}

fn resolved_per_node_external_field(plan: &FdmPlanIR, time_seconds: f64) -> Option<Vec<Vector3>> {
    resolved_per_node_external_field_for_count(plan, plan.initial_magnetization.len(), time_seconds)
}

pub(crate) fn resolved_per_node_external_field_for_count(
    plan: &FdmPlanIR,
    sample_count: usize,
    time_seconds: f64,
) -> Option<Vec<Vector3>> {
    let antenna = if plan.antenna_zeeman_masks.is_empty() {
        None
    } else {
        Some(
            crate::antenna_fields::combined_antenna_zeeman_mask_field_at_time(
                &plan.antenna_zeeman_masks,
                sample_count,
                time_seconds,
            ),
        )
    };
    // Static external maps are materialized through the dedicated problem
    // field below. Keep this legacy per-node buffer limited to the dynamic
    // Oersted/antenna sources so observable provenance cannot conflate them.
    if plan.oersted_field_xyz.is_none() && antenna.is_none() {
        return None;
    }
    let mut field = vec![[0.0; 3]; plan.initial_magnetization.len()];
    if let Some(oersted) = plan.oersted_field_xyz.as_ref() {
        for (index, value) in oersted.iter().enumerate().take(field.len()) {
            field[index][0] += value[0];
            field[index][1] += value[1];
            field[index][2] += value[2];
        }
    }
    if let Some(antenna) = antenna.as_ref() {
        for (index, value) in antenna.iter().enumerate().take(field.len()) {
            field[index][0] += value[0];
            field[index][1] += value[1];
            field[index][2] += value[2];
        }
    }
    Some(field.clone())
}

fn resolved_antenna_zeeman_field(plan: &FdmPlanIR, time_seconds: f64) -> Vec<Vector3> {
    resolved_antenna_zeeman_field_for_count(plan, plan.initial_magnetization.len(), time_seconds)
}

pub(crate) fn resolved_antenna_zeeman_field_for_count(
    plan: &FdmPlanIR,
    sample_count: usize,
    time_seconds: f64,
) -> Vec<Vector3> {
    let mut field = crate::antenna_fields::combined_antenna_zeeman_mask_field_at_time(
        &plan.antenna_zeeman_masks,
        sample_count,
        time_seconds,
    );
    for term in resolved_solved_antenna_drives(plan, plan.time_stage.start_time_s) {
        let multiplier = term.multiplier_at(time_seconds);
        for (target, basis) in field.iter_mut().zip(&term.basis_field) {
            target[0] += basis[0] * multiplier;
            target[1] += basis[1] * multiplier;
            target[2] += basis[2] * multiplier;
        }
    }
    field
}

pub(crate) fn resolved_oersted_visual_field_for_count(
    problem: &ExchangeLlgProblem,
    plan: &FdmPlanIR,
    sample_count: usize,
    time_seconds: f64,
    antenna_field: &[Vector3],
) -> Vec<Vector3> {
    // The engine's Oersted accessor starts from the aggregate per-node field,
    // which also carries antenna Zeeman values. Separate the sources again for
    // publication, while retaining explicit Oersted samples in Airbox cells.
    let mut field = problem.oersted_field_at_time(time_seconds);
    field.resize(sample_count, [0.0, 0.0, 0.0]);
    field.truncate(sample_count);
    let explicit_oersted = plan.oersted_field_xyz.as_deref().unwrap_or(&[]);

    for (index, value) in field.iter_mut().enumerate() {
        if plan
            .active_mask
            .as_ref()
            .is_some_and(|mask| !mask.get(index).copied().unwrap_or(false))
        {
            *value = explicit_oersted
                .get(index)
                .copied()
                .unwrap_or([0.0, 0.0, 0.0]);
            continue;
        }
        if let Some(antenna) = antenna_field.get(index) {
            value[0] -= antenna[0];
            value[1] -= antenna[1];
            value[2] -= antenna[2];
        }
    }
    field
}

pub(crate) fn resolved_regional_field_drives(
    plan: &FdmPlanIR,
    stage_start_time_s: f64,
) -> Vec<RegionalFieldDriveTerm> {
    let mut drives: Vec<_> = plan
        .regional_field_drive_bases
        .iter()
        .map(|resolved| RegionalFieldDriveTerm {
            basis_field: resolved.field_xyz.clone(),
            time: fullmag_engine::DriveTimeFunction::Waveform(resolved.drive.waveform.clone()),
            time_offset_s: match resolved.drive.time_origin {
                fullmag_ir::FieldTimeOriginIR::StageLocal => plan
                    .time_stage
                    .waveform_origin_time_s
                    .unwrap_or(stage_start_time_s),
                fullmag_ir::FieldTimeOriginIR::Absolute => 0.0,
            },
            enabled: resolved.drive.enabled,
        })
        .collect();
    drives.extend(resolved_solved_antenna_drives(plan, stage_start_time_s));
    // Hand-written mask terms (ADR 0081): the same basis × multiplier path,
    // with the multiplier from the term's time program.
    drives.extend(plan.mask_field_term_bases.iter().map(|basis| RegionalFieldDriveTerm {
        basis_field: basis.field_xyz.clone(),
        time: fullmag_engine::DriveTimeFunction::Expression(basis.time_program.clone()),
        time_offset_s: match basis.time_origin {
            fullmag_ir::FieldTimeOriginIR::StageLocal => plan
                .time_stage
                .waveform_origin_time_s
                .unwrap_or(stage_start_time_s),
            fullmag_ir::FieldTimeOriginIR::Absolute => 0.0,
        },
        enabled: true,
    }));
    drives
}

/// `H_drive` of a lane that keeps the drive bases on the device: the plan's
/// regional, solved-antenna and mask drive terms at `time_seconds`, with the
/// terms and clock of `ExchangeLlgProblem::regional_drive_field_at_time`.
#[cfg_attr(not(feature = "cuda"), allow(dead_code))]
pub(crate) fn resolved_drive_field_for_count(
    plan: &FdmPlanIR,
    sample_count: usize,
    time_seconds: f64,
) -> Result<Vec<Vector3>, RunError> {
    let mut field = vec![[0.0, 0.0, 0.0]; sample_count];
    for term in resolved_regional_field_drives(plan, plan.time_stage.start_time_s)
        .into_iter()
        .filter(|term| term.enabled)
    {
        if term.basis_field.len() != sample_count {
            return Err(RunError {
                message: format!(
                    "resolved drive basis has {} samples; expected {sample_count}",
                    term.basis_field.len()
                ),
            });
        }
        let multiplier = term.multiplier_at(time_seconds);
        for (total, basis) in field.iter_mut().zip(&term.basis_field) {
            total[0] += multiplier * basis[0];
            total[1] += multiplier * basis[1];
            total[2] += multiplier * basis[2];
        }
    }
    Ok(field)
}

fn resolved_solved_antenna_drives(
    plan: &FdmPlanIR,
    stage_start_time_s: f64,
) -> Vec<RegionalFieldDriveTerm> {
    use fullmag_ir::FieldTimeOriginIR;

    plan.solved_antenna_drive_bases
        .iter()
        .filter(|basis| {
            basis.drive.activation.is_active_for(
                plan.time_stage.study_kind,
                plan.time_stage.active_stage_id.as_deref(),
            )
        })
        .map(|basis| RegionalFieldDriveTerm {
            basis_field: basis
                .field_xyz_apm_per_a
                .iter()
                .map(|value| {
                    [
                        value[0] * basis.drive.peak_current_a,
                        value[1] * basis.drive.peak_current_a,
                        value[2] * basis.drive.peak_current_a,
                    ]
                })
                .collect(),
            time: fullmag_engine::DriveTimeFunction::Waveform(basis.drive.waveform.clone()),
            time_offset_s: match basis.drive.time_origin {
                FieldTimeOriginIR::StageLocal => plan
                    .time_stage
                    .waveform_origin_time_s
                    .unwrap_or(stage_start_time_s),
                FieldTimeOriginIR::Absolute => 0.0,
            },
            enabled: true,
        })
        .collect()
}

pub(crate) fn snapshot_preview(
    plan: &FdmPlanIR,
    request: &LivePreviewRequest,
) -> Result<crate::LivePreviewField, RunError> {
    resolve_cpu_fft_backend_name_for_demag(plan.enable_demag, plan.fft.as_ref())?;
    let (problem, state) = build_snapshot_problem_and_state(plan)?;
    snapshot_preview_from_state(
        &problem,
        &state,
        request,
        plan.grid.cells,
        plan.active_mask.as_deref(),
    )
}

pub(crate) fn snapshot_preview_from_state(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    request: &LivePreviewRequest,
    grid: [u32; 3],
    active_mask: Option<&[bool]>,
) -> Result<crate::LivePreviewField, RunError> {
    let mut direct_fields = DirectFieldSnapshotCache::new(problem, state);
    if let Some(values) = select_direct_preview_values(&mut direct_fields, &request.quantity)? {
        return Ok(match values {
            DirectPreviewValues::Vector(values) => {
                build_grid_preview_field(request, &values, grid, active_mask)
            }
            DirectPreviewValues::Scalar(values) => {
                build_grid_scalar_preview_field(request, &values, grid, active_mask)
            }
        });
    }

    let observables = observe_state(problem, state)?;
    Ok(build_grid_preview_field(
        request,
        select_observables(&observables, &request.quantity)?,
        grid,
        active_mask,
    ))
}

pub(crate) fn snapshot_vector_fields(
    plan: &FdmPlanIR,
    quantities: &[&str],
    request: &LivePreviewRequest,
) -> Result<Vec<crate::LivePreviewField>, RunError> {
    resolve_cpu_fft_backend_name_for_demag(plan.enable_demag, plan.fft.as_ref())?;
    let (mut problem, state) = build_snapshot_problem_and_state(plan)?;
    problem.terms.per_node_field = resolved_per_node_external_field(plan, state.time_seconds);
    let antenna_field = resolved_antenna_zeeman_field(plan, state.time_seconds);
    let oersted_field = resolved_oersted_visual_field_for_count(
        &problem,
        plan,
        state.magnetization().len(),
        state.time_seconds,
        &antenna_field,
    );
    snapshot_vector_fields_from_state(
        &problem,
        &state,
        quantities,
        request,
        plan.grid.cells,
        plan.active_mask.as_deref(),
        Some(&oersted_field),
        Some(&antenna_field),
    )
}

pub(crate) fn snapshot_vector_fields_from_state(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    quantities: &[&str],
    request: &LivePreviewRequest,
    grid: [u32; 3],
    active_mask: Option<&[bool]>,
    oersted_field: Option<&[Vector3]>,
    antenna_field: Option<&[Vector3]>,
) -> Result<Vec<crate::LivePreviewField>, RunError> {
    snapshot_vector_fields_from_state_with_additional_effective_field(
        problem,
        state,
        quantities,
        request,
        grid,
        active_mask,
        oersted_field,
        antenna_field,
        None,
        None,
    )
}

fn snapshot_vector_fields_from_state_with_additional_effective_field(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    quantities: &[&str],
    request: &LivePreviewRequest,
    grid: [u32; 3],
    active_mask: Option<&[bool]>,
    oersted_field: Option<&[Vector3]>,
    antenna_field: Option<&[Vector3]>,
    additional_effective_field: Option<&[Vector3]>,
    observation_workspace: Option<&mut FftWorkspace>,
) -> Result<Vec<crate::LivePreviewField>, RunError> {
    let mut direct_fields = DirectFieldSnapshotCache::new_with_source_fields(
        problem,
        state,
        oersted_field,
        antenna_field,
        additional_effective_field,
    );
    direct_fields.observation_workspace = observation_workspace;
    let mut observables = None;
    let mut cached = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for quantity in quantities
        .iter()
        .filter_map(|quantity| normalized_quantity_name(quantity).ok())
    {
        if !seen.insert(quantity) {
            continue;
        }
        let mut preview_request = request.clone();
        preview_request.quantity = quantity.to_string();
        if let Some(values) = select_direct_preview_values(&mut direct_fields, quantity)? {
            cached.push(match values {
                DirectPreviewValues::Vector(values) => {
                    build_grid_preview_field(&preview_request, &values, grid, active_mask)
                }
                DirectPreviewValues::Scalar(values) => {
                    build_grid_scalar_preview_field(&preview_request, &values, grid, active_mask)
                }
            });
        } else {
            if observables.is_none() {
                observables = Some(observe_state_with_antenna_field(
                    problem,
                    state,
                    antenna_field.map(<[_]>::to_vec),
                )?);
            }
            let values =
                select_observables(observables.as_ref().expect("observables"), quantity)?.to_vec();
            let expected_len = grid[0] as usize * grid[1] as usize * grid[2] as usize;
            if values.len() != expected_len {
                return Err(RunError {
                    message: format!(
                        "CPU FDM snapshot '{}': expected {} grid values, received {}",
                        quantity,
                        expected_len,
                        values.len()
                    ),
                });
            }
            cached.push(build_grid_preview_field(
                &preview_request,
                &values,
                grid,
                active_mask,
            ));
        }
    }

    Ok(cached)
}

fn capture_full_active_cpu_fields(
    problem: &mut ExchangeLlgProblem,
    state: &ExchangeLlgState,
    plan: &FdmPlanIR,
    grid: [u32; 3],
    source_step: u64,
    source_time_seconds: f64,
    accepted_thermal_context: Option<(u64, f64)>,
    spin_transport: Option<&FdmSpinTransportWorkflow>,
    config_revision: u64,
    observation_workspace: Option<&mut FftWorkspace>,
) -> Result<Vec<crate::LivePreviewField>, RunError> {
    let quantities = field_materialization_quantity_ids();
    let quantities = crate::live_demand::retain_demanded_live_quantities(
        active_fdm_preview_quantities(crate::dispatch::FdmEngine::CpuReference, plan, &quantities),
    );
    capture_cpu_fields_for_quantities(
        problem,
        state,
        plan,
        grid,
        source_step,
        source_time_seconds,
        accepted_thermal_context,
        spin_transport,
        config_revision,
        &quantities,
        observation_workspace,
    )
}

fn capture_one_active_cpu_field(
    problem: &mut ExchangeLlgProblem,
    state: &ExchangeLlgState,
    plan: &FdmPlanIR,
    grid: [u32; 3],
    source_step: u64,
    source_time_seconds: f64,
    accepted_thermal_context: Option<(u64, f64)>,
    spin_transport: Option<&FdmSpinTransportWorkflow>,
    config_revision: u64,
    quantity: &str,
) -> Result<crate::LivePreviewField, RunError> {
    if quantity == "m" {
        let capture_started = Instant::now();
        let request = LivePreviewRequest {
            revision: config_revision,
            quantity: "m".to_string(),
            component: "3D".to_string(),
            layer: 0,
            all_layers: true,
            every_n: 1,
            x_chosen_size: 0,
            y_chosen_size: 0,
            auto_scale_enabled: false,
            max_points: 0,
        };
        let mut field = build_grid_preview_field(
            &request,
            state.magnetization(),
            grid,
            plan.active_mask.as_deref(),
        );
        field.config_revision = config_revision;
        field.source_step = source_step;
        field.source_time_seconds = Some(source_time_seconds);
        field.source_revision = config_revision;
        field.materialized_at_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        field.materialization_wall_time_ns = capture_started.elapsed().as_nanos() as u64;
        return Ok(field);
    }

    let fields = capture_cpu_fields_for_quantities(
        problem,
        state,
        plan,
        grid,
        source_step,
        source_time_seconds,
        accepted_thermal_context,
        spin_transport,
        config_revision,
        &[quantity],
        None,
    )?;
    if fields.len() != 1 {
        return Err(RunError {
            message: format!(
                "CPU FDM terminal observation did not produce active quantity '{quantity}'"
            ),
        });
    }
    Ok(fields.into_iter().next().expect("one captured field"))
}

#[allow(clippy::too_many_arguments)]
fn capture_cpu_fields_for_quantities(
    problem: &mut ExchangeLlgProblem,
    state: &ExchangeLlgState,
    plan: &FdmPlanIR,
    grid: [u32; 3],
    source_step: u64,
    source_time_seconds: f64,
    accepted_thermal_context: Option<(u64, f64)>,
    spin_transport: Option<&FdmSpinTransportWorkflow>,
    config_revision: u64,
    requested_quantities: &[&str],
    observation_workspace: Option<&mut FftWorkspace>,
) -> Result<Vec<crate::LivePreviewField>, RunError> {
    let quantities = active_fdm_preview_quantities(
        crate::dispatch::FdmEngine::CpuReference,
        plan,
        requested_quantities,
    );
    let request = LivePreviewRequest {
        revision: config_revision,
        quantity: "m".to_string(),
        component: "3D".to_string(),
        layer: 0,
        all_layers: true,
        every_n: 1,
        x_chosen_size: 0,
        y_chosen_size: 0,
        auto_scale_enabled: false,
        max_points: 0,
    };

    let accepted_transport_evaluation = if let Some(workflow) = spin_transport {
        let accepted = workflow.accepted().ok_or_else(|| RunError {
            message: "CPU FDM full-field capture has no accepted spin-transport endpoint".into(),
        })?;
        if accepted.evaluated_time_s != source_time_seconds {
            return Err(RunError {
                message: format!(
                    "CPU FDM full-field capture transport endpoint time {} does not match source time {}",
                    accepted.evaluated_time_s, source_time_seconds
                ),
            });
        }
        Some(accepted)
    } else {
        None
    };
    let transport_oersted_field = accepted_transport_evaluation
        .and_then(|accepted| accepted.combined_oersted_field_apm.as_deref());
    if transport_oersted_field.is_some_and(|field| {
        field.len() != state.magnetization().len()
            || field.iter().flatten().any(|value| !value.is_finite())
    }) {
        return Err(RunError {
            message: "CPU FDM full-field capture received an invalid accepted transport Oersted field".into(),
        });
    }
    if let Some((accepted_thermal_step, accepted_thermal_dt)) = accepted_thermal_context {
        if !accepted_thermal_dt.is_finite()
            || accepted_thermal_dt <= 0.0
            || accepted_thermal_step.checked_add(1) != Some(problem.thermal_step())
        {
            return Err(RunError {
                message: "CPU FDM full-field capture thermal context does not match the latest accepted step".into(),
            });
        }
    }

    // Evaluate dynamic per-node sources at this accepted endpoint while keeping
    // the live problem, state, thermal seed, constraints, and workspaces intact.
    // Coupled transport publishes its accepted Oersted realization separately
    // from the plan's antenna/Oersted per-node field.
    let previous_per_node_field = std::mem::replace(
        &mut problem.terms.per_node_field,
        resolved_per_node_external_field(plan, source_time_seconds),
    );
    let previous_thermal_step = problem.thermal_step();
    let previous_thermal_dt = problem.thermal_dt;
    if let Some((accepted_thermal_step, accepted_thermal_dt)) = accepted_thermal_context {
        problem.restore_thermal_step(accepted_thermal_step);
        problem.thermal_dt = accepted_thermal_dt;
    }
    let capture_started = Instant::now();
    let capture_result = (|| {
        let antenna_field = resolved_antenna_zeeman_field(plan, source_time_seconds);
        let mut oersted_field = resolved_oersted_visual_field_for_count(
            problem,
            plan,
            state.magnetization().len(),
            source_time_seconds,
            &antenna_field,
        );
        if let Some(transport_oersted_field) = transport_oersted_field {
            for (value, transport_value) in oersted_field.iter_mut().zip(transport_oersted_field) {
                value[0] += transport_value[0];
                value[1] += transport_value[1];
                value[2] += transport_value[2];
            }
        }
        snapshot_vector_fields_from_state_with_additional_effective_field(
            problem,
            state,
            &quantities,
            &request,
            grid,
            plan.active_mask.as_deref(),
            Some(&oersted_field),
            Some(&antenna_field),
            transport_oersted_field,
            observation_workspace,
        )
    })();
    problem.terms.per_node_field = previous_per_node_field;
    problem.restore_thermal_step(previous_thermal_step);
    problem.thermal_dt = previous_thermal_dt;
    let mut fields = capture_result?;
    let materialization_wall_time_ns = capture_started.elapsed().as_nanos() as u64;
    let materialized_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    for field in &mut fields {
        field.config_revision = config_revision;
        field.source_step = source_step;
        field.source_time_seconds = Some(source_time_seconds);
        field.source_revision = config_revision;
        field.materialized_at_unix_ms = materialized_at_unix_ms;
        field.materialization_wall_time_ns = materialization_wall_time_ns;
    }
    Ok(fields)
}

fn accepted_cpu_thermal_capture_context(
    problem: &ExchangeLlgProblem,
    accepted_dt: f64,
    coupled_transport: bool,
    is_direct_minimization: bool,
) -> Result<Option<(u64, f64)>, RunError> {
    if is_direct_minimization || problem.temperature <= 0.0 {
        return Ok(None);
    }
    let accepted_thermal_step = problem.thermal_step().checked_sub(1).ok_or_else(|| RunError {
        message: "CPU FDM accepted full-field capture has no preceding thermal interval".into(),
    })?;
    let thermal_dt = if coupled_transport {
        // Coupled stage methods evaluate every trial against this fixed,
        // authored thermal interval and only advance its counter on commit.
        problem.thermal_dt
    } else {
        // Ordinary integrators use an attempt-local override that is cleared
        // before returning; the accepted report carries the realized dt.
        accepted_dt
    };
    if !thermal_dt.is_finite() || thermal_dt <= 0.0 {
        return Err(RunError {
            message: "CPU FDM accepted full-field capture has an invalid thermal timestep".into(),
        });
    }
    Ok(Some((accepted_thermal_step, thermal_dt)))
}

fn mark_full_fields_materialized(stats: &mut StepStats, fields: &[LivePreviewField]) {
    for field in fields {
        stats
            .field_materialization_states
            .retain(|status| status.quantity != field.quantity);
        stats
            .field_materialization_states
            .push(LiveFieldMaterializationStatus {
                quantity: field.quantity.clone(),
                source_step: field.source_step,
                request_revision: field.source_revision,
                state: LiveFieldMaterializationState::Complete,
                error: None,
            });
    }
}

fn mark_full_fields_materialization_error(
    stats: &mut StepStats,
    plan: &FdmPlanIR,
    source_step: u64,
    request_revision: u64,
    error: &str,
) {
    let quantities = field_materialization_quantity_ids();
    let quantities = active_fdm_preview_quantities(
        crate::dispatch::FdmEngine::CpuReference,
        plan,
        &quantities,
    );
    for quantity in quantities {
        stats
            .field_materialization_states
            .retain(|status| status.quantity != quantity);
        stats
            .field_materialization_states
            .push(LiveFieldMaterializationStatus {
                quantity: quantity.to_string(),
                source_step,
                request_revision,
                state: LiveFieldMaterializationState::Error,
                error: Some(error.to_string()),
            });
    }
}

fn mark_field_materialization_error(
    stats: &mut StepStats,
    quantity: &str,
    source_step: u64,
    request_revision: u64,
    error: &str,
) {
    stats
        .field_materialization_states
        .retain(|status| status.quantity != quantity);
    stats
        .field_materialization_states
        .push(LiveFieldMaterializationStatus {
            quantity: quantity.to_string(),
            source_step,
            request_revision,
            state: LiveFieldMaterializationState::Error,
            error: Some(error.to_string()),
        });
}

fn build_direct_preview_field_if_available(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    request: &LivePreviewRequest,
    grid: [u32; 3],
    active_mask: Option<&[bool]>,
) -> Result<Option<crate::LivePreviewField>, RunError> {
    let mut direct_fields = DirectFieldSnapshotCache::new(problem, state);
    let Some(values) = select_direct_preview_values(&mut direct_fields, &request.quantity)? else {
        return Ok(None);
    };
    Ok(Some(match values {
        DirectPreviewValues::Vector(values) => {
            build_grid_preview_field(request, &values, grid, active_mask)
        }
        DirectPreviewValues::Scalar(values) => {
            build_grid_scalar_preview_field(request, &values, grid, active_mask)
        }
    }))
}

enum DirectPreviewValues {
    Vector(Vec<Vector3>),
    Scalar(Vec<f64>),
}

pub(crate) fn can_materialize_preview_quantity(id: QuantityId) -> bool {
    direct_field_values_available(id.as_str())
        || direct_scalar_values_available(id.as_str())
        || super::elastodynamics_driver::is_mechanical_field_name(id.as_str())
}

fn select_direct_preview_values(
    direct_fields: &mut DirectFieldSnapshotCache<'_>,
    quantity: &str,
) -> Result<Option<DirectPreviewValues>, RunError> {
    let quantity = normalized_quantity_name(quantity)?;
    if direct_field_values_available(quantity) {
        return direct_fields
            .select(quantity)
            .map(DirectPreviewValues::Vector)
            .map(Some);
    }
    if direct_scalar_values_available(quantity) {
        return direct_fields
            .select_scalar(quantity)
            .map(DirectPreviewValues::Scalar)
            .map(Some);
    }
    Ok(None)
}

fn materialize_reference_problem(
    mut problem: ExchangeLlgProblem,
    plan: &FdmPlanIR,
) -> Result<ExchangeLlgProblem, RunError> {
    problem.regional_field_drives =
        resolved_regional_field_drives(plan, plan.time_stage.start_time_s);
    if let Some(ref pbc) = plan.periodicity {
        let map_axis = |axis: &fullmag_ir::AxisBoundary| match axis {
            fullmag_ir::AxisBoundary::Periodic => AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Open => AxisBoundary::Open,
        };
        problem.boundary_policy = FdmBoundaryPolicy {
            x: map_axis(&pbc.axes[0]),
            y: map_axis(&pbc.axes[1]),
            z: map_axis(&pbc.axes[2]),
        };
        if let Some(image_counts) = pbc.image_counts {
            problem.demag_image_counts = image_counts;
        }
    }
    problem.set_demag_boundary(crate::fdm::resolve_fdm_demag_boundary(plan)?);
    problem.set_resolved_periodic_workspace(plan.resolved_periodic_images.as_ref().map(
        |resolved| ResolvedFdmPeriodicWorkspace {
            image_counts: resolved.resolved_image_counts,
            padded_counts: resolved.padded_counts,
            image_terms: resolved.image_terms,
            estimated_bytes: resolved.estimated_bytes,
        },
    ));
    problem.temperature = plan.temperature.unwrap_or(0.0);
    if problem.temperature > 0.0 {
        problem.thermal_seed = plan
            .thermal_seed_config
            .as_ref()
            .and_then(|config| config.resolved_seed())
            .unwrap_or_else(|| (uuid::Uuid::new_v4().as_u128() as u64).max(1));
        problem.restore_thermal_step(plan.thermal_seed_config.as_ref().map_or(0, |config| config.interval_offset()));
    }
    if let Some(dt) = plan.fixed_timestep {
        problem.thermal_dt = dt;
    }
    let exchange_operator = crate::fdm::exchange_operator::build_plan_exchange_operator(plan)?;
    let vdw_cfg = if plan.material.exchange_stiffness_perp.is_some()
        || plan.material.a_perp_field.is_some()
        || plan.material.exchange_normal_field.is_some()
    {
        Some(fullmag_engine::fdm::VdwExchangeConfig {
            a_perp_scalar: plan.material.exchange_stiffness_perp,
            a_perp_field: plan.material.a_perp_field.clone(),
            normal_uniform: plan.material.anisotropy_axis,
            normal_field: plan
                .material
                .exchange_normal_field
                .clone()
                .or_else(|| plan.material.anisotropy_axis_field.clone()),
        })
    } else {
        None
    };
    let llb_cfg = plan.llb.as_ref().map(|llb| fullmag_engine::fdm::LlbConfig {
        temperature_k: llb.temperature_k,
        spin_s: llb.spin_s,
        lambda_damp: llb.lambda_damp,
        mu_at: llb.mu_at,
        curie_temperature_k: llb.curie_temperature_k,
        curie_temperature_field: llb.curie_temperature_field.clone(),
        stochastic: llb.stochastic,
        thermal_seed: llb
            .thermal_seed
            .unwrap_or_else(|| (uuid::Uuid::new_v4().as_u128() as u64).max(1)),
        m_reg: llb.m_reg,
    });
    problem
        .with_allow_zero_ms(plan.allow_zero_ms)
        .with_spatial_fields(
            plan.material.ms_field.clone(),
            plan.material.a_field.clone(),
            plan.material.alpha_field.clone(),
        )
        .and_then(|problem| {
            problem.with_anisotropy_fields(
                plan.material.ku1_field.clone(),
                plan.material.ku2_field.clone(),
                plan.material.anisotropy_axis_field.clone(),
            )
        })
        .and_then(|problem| {
            problem.with_dmi_fields(
                plan.dmi_interface_normal,
                plan.material.dmi_vector_field.clone(),
            )
        })
        .and_then(|problem| {
            let cut_cell = plan.boundary_geometry.as_ref().map(|bg| {
                fullmag_engine::DmiCutCellGeometry {
                    volume_fraction: bg.volume_fraction.clone(),
                    face_link_xp: bg.face_link_xp.clone(),
                    face_link_xm: bg.face_link_xm.clone(),
                    face_link_yp: bg.face_link_yp.clone(),
                    face_link_ym: bg.face_link_ym.clone(),
                    face_link_zp: bg.face_link_zp.clone(),
                    face_link_zm: bg.face_link_zm.clone(),
                }
            });
            problem.with_dmi_cut_cell_geometry(cut_cell)
        })
        .and_then(|problem| problem.with_exchange_operator(exchange_operator))
        .and_then(|problem| problem.with_vdw_exchange(vdw_cfg))
        .and_then(|problem| problem.with_llb(llb_cfg))
        .map_err(|e| RunError {
            message: format!("Spatial fields: {}", e),
        })
}

fn resolved_projection_policy(plan: &FdmPlanIR) -> FdmProjectionPolicyIR {
    plan.projection_policy.unwrap_or_default()
}

fn engine_projection_policy(policy: FdmProjectionPolicyIR) -> ProjectionPolicy {
    match policy {
        FdmProjectionPolicyIR::UnitSphere => ProjectionPolicy::UnitSphere,
        FdmProjectionPolicyIR::Unprojected => ProjectionPolicy::Unprojected,
    }
}

/// Resolve the same CPU dynamics for initial construction and stage changes.
pub(crate) fn resolve_cpu_llg_dynamics(plan: &FdmPlanIR) -> Result<LlgConfig, RunError> {
    let integrator = match plan.integrator.unwrap_or(IntegratorChoice::Heun) {
        IntegratorChoice::Heun => TimeIntegrator::Heun,
        IntegratorChoice::Rk4 => TimeIntegrator::RK4,
        IntegratorChoice::Rk23 => TimeIntegrator::RK23,
        IntegratorChoice::Rk45 => TimeIntegrator::RK45,
        IntegratorChoice::Abm3 => TimeIntegrator::ABM3,
    };
    let projection_policy = engine_projection_policy(resolved_projection_policy(plan));
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let mut dynamics = LlgConfig::new(plan.gyromagnetic_ratio, integrator)
        .map_err(|e| RunError {
            message: format!("LLG: {}", e),
        })?
        .with_projection_policy(projection_policy)
        .with_precession_enabled(!pure_damping_relax);
    if let Some(adaptive) = plan.adaptive_timestep.as_ref() {
        dynamics = dynamics.with_adaptive(AdaptiveStepConfig {
            max_error: adaptive.atol,
            dt_min: adaptive.dt_min,
            dt_max: adaptive.dt_max.ok_or_else(|| RunError {
                message: "adaptive timestep requires explicit dt_max".to_string(),
            })?,
            headroom: adaptive.safety,
            rtol: adaptive.rtol,
            growth_limit: if adaptive.growth_limit == 0.0 {
                f64::INFINITY
            } else {
                adaptive.growth_limit
            },
            shrink_limit: adaptive.shrink_limit,
        });
    }
    Ok(dynamics)
}

fn build_reference_problem(plan: &FdmPlanIR) -> Result<ExchangeLlgProblem, RunError> {
    if plan.temperature.is_some_and(|t| t > 0.0)
        && plan.thermal_seed_config.as_ref().is_some_and(|config| config.has_invalid_fixed_seed())
    {
        return Err(RunError { message: "fixed thermal seed must be positive".into() });
    }
    validate_single_grid_budget(plan)?;
    crate::antenna_fields::validate_fdm_antenna_sample_counts(
        plan,
        plan.initial_magnetization.len(),
    )?;
    let grid = GridShape::new(
        plan.grid.cells[0] as usize,
        plan.grid.cells[1] as usize,
        plan.grid.cells[2] as usize,
    )
    .map_err(|e| RunError {
        message: format!("Grid: {}", e),
    })?;
    let cell_size = CellSize::new(plan.cell_size[0], plan.cell_size[1], plan.cell_size[2])
        .map_err(|e| RunError {
            message: format!("CellSize: {}", e),
        })?;
    let material = MaterialParameters::new(
        plan.material.saturation_magnetisation,
        plan.material.exchange_stiffness,
        plan.material.damping,
    )
    .map_err(|e| RunError {
        message: format!("Material: {}", e),
    })?;
    let dynamics = resolve_cpu_llg_dynamics(plan)?;

    let mut problem = ExchangeLlgProblem::with_terms_and_mask(
        grid,
        cell_size,
        material,
        dynamics,
        EffectiveFieldTerms {
            exchange: plan.enable_exchange,
            demag: plan.enable_demag,
            external_field: plan.external_field,
            per_node_field: resolved_per_node_external_field(plan, 0.0),
            magnetoelastic: build_mel(plan)?,
            uniaxial_anisotropy: (plan.material.uniaxial_anisotropy_ku1.is_some()
                || plan.material.uniaxial_anisotropy_ku2.is_some()
                || plan.material.ku1_field.is_some()
                || plan.material.ku2_field.is_some())
            .then(|| {
                UniaxialAnisotropyConfig {
                    ku1: plan.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                    ku2: plan.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
                    axis: plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                }
            }),
            cubic_anisotropy: plan
                .material
                .cubic_anisotropy_kc1
                .or(plan.material.cubic_anisotropy_kc2)
                .or(plan.material.cubic_anisotropy_kc3)
                .map(|_| CubicAnisotropyConfig {
                    kc1: plan.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                    kc2: plan.material.cubic_anisotropy_kc2.unwrap_or(0.0),
                    kc3: plan.material.cubic_anisotropy_kc3.unwrap_or(0.0),
                    axis1: plan
                        .material
                        .cubic_anisotropy_axis1
                        .unwrap_or([1.0, 0.0, 0.0]),
                    axis2: plan
                        .material
                        .cubic_anisotropy_axis2
                        .unwrap_or([0.0, 1.0, 0.0]),
                }),
            interfacial_dmi: plan.interfacial_dmi,
            rotated_interfacial_dmi: plan.rotated_interfacial_dmi,
            bulk_dmi: plan.bulk_dmi,
            zhang_li_stt: build_zl_stt(plan),
            slonczewski_stt: build_slon_stt(plan, plan.cell_size[2]),
            sot: build_sot(plan),
            oersted_cylinder: build_oersted(plan),
        },
        plan.active_mask.clone(),
    )
    .map_err(|e| RunError {
        message: format!("Problem construction: {}", e),
    })?;
    if let Some(expression) = plan.slonczewski_time_expression.as_ref() {
        problem
            .set_slonczewski_time_expression(expression)
            .map_err(|error| RunError {
                message: format!("Slonczewski time expression: {error}"),
            })?;
    }
    let problem = problem
        .with_static_external_field(plan.static_external_field_xyz.clone())
        .map_err(|e| RunError {
            message: format!("Static external field: {}", e),
        })?;
    materialize_reference_problem(problem, plan)
}

pub(crate) fn apply_cpu_adaptive_attempt_telemetry(
    stats: &mut StepStats,
    buffers: &IntegratorBuffers,
    plan: &FdmPlanIR,
) {
    let Some(adaptive) = plan.adaptive_timestep.as_ref() else {
        return;
    };
    match plan.integrator.unwrap_or(IntegratorChoice::Heun) {
        IntegratorChoice::Rk23 | IntegratorChoice::Rk45 => {}
        _ => return,
    }
    stats.rejected_attempts = buffers.adaptive_rejected_attempts();
    stats.dt_suggested = buffers
        .adaptive_attempts()
        .last()
        .map(|attempt| attempt.dt_next);
    stats.error_estimate = buffers.adaptive_attempts().last().map(|attempt| {
        if matches!(
            adaptive.tolerance_mode,
            fullmag_ir::AdaptiveToleranceModeIR::MaxError
        ) {
            attempt.normalized_error * adaptive.atol
        } else {
            attempt.normalized_error
        }
    });
    stats.max_error = matches!(
        adaptive.tolerance_mode,
        fullmag_ir::AdaptiveToleranceModeIR::MaxError
    )
    .then_some(adaptive.atol);
    stats.rhs_evals = buffers
        .adaptive_attempts()
        .iter()
        .map(|attempt| attempt.rhs_evals)
        .sum();
    stats.demag_solves = plan.enable_demag.then_some(stats.rhs_evals).unwrap_or(0);
    stats.fsal_reused = buffers
        .adaptive_attempts()
        .iter()
        .any(|attempt| attempt.rhs_evals == 6);
}

pub(crate) fn build_snapshot_problem_and_state(
    plan: &FdmPlanIR,
) -> Result<(ExchangeLlgProblem, ExchangeLlgState), RunError> {
    let mut problem = build_reference_problem(plan)?;
    let mut state = if plan.llb.is_some() {
        problem.unprojected_state(plan.initial_magnetization.clone())
    } else {
        problem.new_state(plan.initial_magnetization.clone())
    }
    .map_err(|e| RunError {
            message: format!("State: {}", e),
        })?;
    state.time_seconds = plan.time_stage.start_time_s;
    if let Some(frozen_plan) = plan.frozen_spins.as_ref() {
        problem
            .capture_frozen_spins_at_activation(frozen_plan, &mut state)
            .map_err(|error| RunError {
                message: format!("Frozen Spins snapshot activation: {error}"),
            })?;
    }
    Ok((problem, state))
}

/// Execute an FDM plan on the CPU reference engine.
///
/// Pass `live: Some(LiveStepConsumer { .. })` for per-step callbacks /
/// live preview, and `artifact_writer: Some(sender)` for streaming artifacts.
pub(crate) fn execute_coupled_ars_trial(
    problem: &ExchangeLlgProblem,
    state: &mut ExchangeLlgState,
    workflow: &mut FdmSpinTransportWorkflow,
    dt: f64,
    fft_workspace: &mut FftWorkspace,
    integrator_bufs: &mut IntegratorBuffers,
) -> Result<StepReport, RunError> {
    let mut trial_state = state.clone();
    let mut trial_workflow = workflow.clone();
    let mut candidate: Option<FdmSpinTransportEvaluation> = None;
    trial_workflow.begin_attempt()?;
    let result = problem.coupled_imex_ark2_fixed_step_with_external_stage_terms(
        &mut trial_state,
        dt,
        fft_workspace,
        integrator_bufs,
        EvaluationRequest::Full,
        |magnetization, time_s, stage| {
            let previous_stage = candidate.as_ref();
            let evaluation = trial_workflow
                .evaluate_coupled_ars_stage(magnetization, time_s, dt, stage, previous_stage)
                .map_err(|error| {
                    EngineError::with_code(EngineErrorCode::CoupledSolverFailure, error.message)
                })?;
            let terms = problem.external_stage_terms_from_gilbert_source(
                magnetization,
                evaluation
                    .combined_oersted_field_apm
                    .clone()
                    .unwrap_or_else(|| vec![[0.0; 3]; magnetization.len()]),
                evaluation.combined_transport_torque_per_s.clone(),
            )?;
            candidate = Some(evaluation);
            Ok(terms)
        },
    );
    match result {
        Ok(report) => {
            let accepted = match candidate {
                Some(accepted) => accepted,
                None => {
                    trial_workflow.rollback();
                    workflow.absorb_rollback_telemetry(&trial_workflow);
                    return Err(RunError {
                        message: "coupled ARS step produced no final spin-transport evaluation"
                            .into(),
                    });
                }
            };
            if let Err(error) = trial_workflow.commit(accepted) {
                trial_workflow.rollback();
                workflow.absorb_rollback_telemetry(&trial_workflow);
                return Err(coupled_solver_run_error(error.message));
            }
            *state = trial_state;
            *workflow = trial_workflow;
            Ok(report)
        }
        Err(error) => {
            trial_workflow.rollback();
            workflow.absorb_rollback_telemetry(&trial_workflow);
            Err(engine_run_error(error))
        }
    }
}

pub(crate) fn execute_coupled_heun_trial(
    problem: &ExchangeLlgProblem,
    state: &mut ExchangeLlgState,
    workflow: &mut FdmSpinTransportWorkflow,
    dt: f64,
    fft_workspace: &mut FftWorkspace,
    integrator_bufs: &mut IntegratorBuffers,
) -> Result<StepReport, RunError> {
    let mut candidate: Option<FdmSpinTransportEvaluation> = None;
    workflow.begin_attempt()?;
    let result = problem.heun_trial_with_external_stage_terms_and_lte(
        state,
        dt,
        fft_workspace,
        integrator_bufs,
        EvaluationRequest::Full,
        |magnetization, time_s, stage_error_budget| {
            let previous_stage = candidate.as_ref();
            let evaluation = workflow
                .evaluate_stage_with_lte(magnetization, time_s, stage_error_budget, previous_stage)
                .map_err(|error| {
                    EngineError::with_code(EngineErrorCode::CoupledSolverFailure, error.message)
                })?;
            let terms = problem.external_stage_terms_from_gilbert_source(
                magnetization,
                evaluation
                    .combined_oersted_field_apm
                    .clone()
                    .unwrap_or_else(|| vec![[0.0; 3]; magnetization.len()]),
                evaluation.combined_transport_torque_per_s.clone(),
            )?;
            candidate = Some(evaluation);
            Ok(terms)
        },
    );
    match result {
        Ok(report) => {
            let accepted = match candidate {
                Some(accepted) => accepted,
                None => {
                    workflow.rollback();
                    return Err(RunError {
                        message: "coupled Heun step produced no final spin-transport evaluation"
                            .into(),
                    });
                }
            };
            if let Err(error) = workflow.commit(accepted) {
                workflow.rollback();
                return Err(coupled_solver_run_error(error.message));
            }
            problem.commit_heun_trial(state, integrator_bufs, dt);
            Ok(report)
        }
        Err(error) => {
            workflow.rollback();
            Err(engine_run_error(error))
        }
    }
}

fn engine_run_error(error: EngineError) -> RunError {
    RunError {
        message: format!("[{}] {error}", error.code().as_str()),
    }
}

fn coupled_solver_run_error(message: impl Into<String>) -> RunError {
    RunError {
        message: format!(
            "[{}] {}",
            EngineErrorCode::CoupledSolverFailure.as_str(),
            message.into()
        ),
    }
}

pub(crate) fn execute_reference_fdm(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    execute_reference_fdm_with_coupled_checkpoint(
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        None,
    )
}

pub(crate) fn execute_reference_fdm_with_coupled_checkpoint(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    coupled_checkpoint: Option<serde_json::Value>,
) -> Result<ExecutedRun, RunError> {
    execute_reference_fdm_with_terminal_context(
        plan, until_seconds, outputs, live, artifact_writer, coupled_checkpoint, None,
    )
}

pub(crate) fn execute_reference_fdm_with_terminal_context(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    coupled_checkpoint: Option<serde_json::Value>,
    terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_reference_fdm_with_terminal_context_and_vortex(
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        coupled_checkpoint,
        terminal,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_reference_fdm_with_terminal_context_and_vortex(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    coupled_checkpoint: Option<serde_json::Value>,
    mut terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
    terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<ExecutedRun, RunError> {
    if terminal.is_some() && coupled_checkpoint.is_some() {
        return Err(RunError { message: "terminal publication context cannot authorize checkpoint resume".into() });
    }
    let step_recovery = artifact_writer
        .as_ref()
        .and_then(|writer| writer.solver_recovery.clone());
    if step_recovery.is_some() {
        if !supports_step_recovery(plan, outputs) {
            return Err(RunError {
                message: "FDM CPU execution does not meet the accepted-step recovery support contract".into(),
            });
        }
        if coupled_checkpoint.is_some()
            || terminal.is_some()
            || terminal_vortex.is_some()
            || artifact_writer.as_ref().is_some_and(|writer| {
                writer.has_accepted_step_autosave_schedules()
                    || writer.has_physical_time_stage_autosave_table()
                    || writer.requests_vortex_core()
            })
        {
            return Err(RunError {
                message: "FDM CPU accepted-step recovery cannot be combined with coupled/terminal state, vortex tracking, or external autosave schedules".into(),
            });
        }
    }
    // Relaxation runs to convergence or its step limit, so an unbounded
    // horizon is legitimate there. Only an explicit observation has no duration.
    let static_probe = crate::static_field_probe::check_horizon(&plan.time_stage, until_seconds)?;
    let unbounded_relaxation = until_seconds == f64::INFINITY && plan.relaxation.is_some();
    if until_seconds.is_nan()
        || (until_seconds <= 0.0 && !static_probe)
        || (!until_seconds.is_finite() && !unbounded_relaxation)
    {
        return Err(RunError {
            message: "until_seconds must be finite and positive (unbounded only for relaxation)"
                .to_string(),
        });
    }
    crate::mask_time::check_mask_time_programs(
        &plan.mask_field_term_bases,
        &plan.time_stage,
        until_seconds,
    )?;
    if plan.precision != ExecutionPrecision::Double {
        return Err(RunError {
            message: format!(
                "execution_precision='{}' is not executable in the CPU reference runner; use 'double'",
                match plan.precision {
                    ExecutionPrecision::Single => "single",
                    ExecutionPrecision::Double => "double",
                }
            ),
        });
    }
    let mut spin_transport = FdmSpinTransportWorkflow::from_plan(plan)?;
    if let Some(checkpoint) = coupled_checkpoint.as_ref() {
        // Preserve the existing non-frozen M3 V1 solver-state continuation.
        // Full checkpoint/output ExactResume admission remains a separate gate.
        let legacy_m3_solver_state = plan.frozen_spins.is_none()
            && spin_transport
                .as_ref()
                .is_some_and(FdmSpinTransportWorkflow::has_transient)
            && checkpoint.get("schema").and_then(serde_json::Value::as_str)
                == Some("fullmag.fdm.coupled_m3_checkpoint.v1");
        if !legacy_m3_solver_state {
            crate::validate_fdm_transport_checkpoint_resume_support(plan)?;
        }
    }
    if spin_transport.is_some() {
        let transient = spin_transport
            .as_ref()
            .is_some_and(FdmSpinTransportWorkflow::has_transient);
        if transient && plan.relaxation.is_some() {
            return Err(RunError {
                message: "Relax with active transient M3 transport is unsupported: no transport-convergence contract exists, including with disabled torque".into(),
            });
        }
        if !transient && plan.integrator.unwrap_or(IntegratorChoice::Heun) != IntegratorChoice::Heun
        {
            return Err(RunError {
                message: "FDM CPU-double spin transport currently requires the fixed-step Heun integrator; integrator fallback is forbidden".to_string(),
            });
        }
        if !transient && plan.adaptive_timestep.is_some() {
            return Err(RunError {
                message: "FDM CPU-double spin transport does not yet support adaptive-step rejection; use a fixed timestep".to_string(),
            });
        }
        if plan.relaxation.as_ref().is_some_and(|control| {
            matches!(
                control.algorithm,
                RelaxationAlgorithmIR::ProjectedGradientBb | RelaxationAlgorithmIR::NonlinearCg
            )
        }) {
            return Err(RunError {
                message: "direct energy minimization cannot execute a dynamic spin-transport coupling; use LLG/Heun".to_string(),
            });
        }
    }

    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let output_clock = FieldScheduleClock::for_fdm(plan).at_origin(plan.time_stage.start_time_s);
    let mechanical_clock = output_clock.is_mechanical();
    let stage_end_time_s = if mechanical_clock {
        crate::schedules::mechanical_stage_end(
            plan.time_stage.start_time_s, until_seconds, plan.relaxation.is_some(),
        )?
    } else {
        let start = plan.time_stage.start_time_s;
        let end = start + until_seconds;
        if until_seconds > 0.0 && end <= start && plan.relaxation.is_none() {
            return Err(RunError {
                message: format!("FDM stage of {until_seconds} s cannot advance from {start} s"),
            });
        }
        end
    };
    let step_recovery_identity = step_recovery
        .as_ref()
        .map(|_| {
            step_recovery::identity_for_run(plan, outputs, until_seconds, stage_end_time_s)
        })
        .transpose()?;
    if spin_transport.is_some()
        && (!plan.time_stage.start_time_s.is_finite()
            || !stage_end_time_s.is_finite()
            || stage_end_time_s <= plan.time_stage.start_time_s)
    {
        return Err(RunError {
            message: "transport stage endpoint must be finite and advance the representable clock"
                .into(),
        });
    }
    let execute_auxiliary_transport_time = spin_transport.is_some()
        && plan.relaxation.is_none()
        && plan.time_stage.study_kind == fullmag_ir::StudyKindIR::TimeEvolution;
    let is_direct_minimization = plan.relaxation.as_ref().is_some_and(|control| {
        matches!(
            control.algorithm,
            RelaxationAlgorithmIR::ProjectedGradientBb | RelaxationAlgorithmIR::NonlinearCg
        )
    });
    let timestep_policy = if static_probe || is_direct_minimization || spin_transport.is_some() {
        None
    } else {
        Some(crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fdm_cpu(),
        )?)
    };
    let initial_dt = timestep_policy.as_ref().map(|policy| policy.initial_dt());

    let (mut problem, mut state) = if let Some(context) = terminal.as_ref() {
        // Lifecycle installation below is the sole activation owner on this path.
        let problem = build_reference_problem(plan)?;
        let mut state = if plan.llb.is_some() {
            problem.unprojected_state(plan.initial_magnetization.clone())
        } else {
            problem.new_state(plan.initial_magnetization.clone())
        }
        .map_err(|error| RunError { message: error.to_string() })?;
        state.time_seconds = plan.time_stage.start_time_s;
        if context.frozen.entry_kind == crate::constraints::FrozenStageEntryKind::ContinuedStage {
            // The input adapter has already checked the exact source space and bytes.
            state.restore_exact_checkpoint(plan.initial_magnetization.clone(), plan.time_stage.start_time_s)
                .map_err(|error| RunError { message: error.to_string() })?;
        }
        (problem, state)
    } else {
        build_snapshot_problem_and_state(plan)?
    };
    let has_coupled_checkpoint = coupled_checkpoint.is_some();
    let mut restored_frozen_checkpoint = None;
    let mut restored_abm3_checkpoint = None;
    let mut restored_checkpoint =
        if let Some(value) = coupled_checkpoint {
            if value.get("schema").and_then(serde_json::Value::as_str)
                == Some(FDM_ABM3_RUNNER_CHECKPOINT_SCHEMA)
            {
                let checkpoint = serde_json::from_value::<FdmAbm3RunnerCheckpointV1>(value)
                    .map_err(|error| RunError {
                        message: format!("invalid FDM CPU ABM3 checkpoint payload: {error}"),
                    })?;
                restored_frozen_checkpoint = checkpoint.frozen_spins.clone();
                restored_abm3_checkpoint = Some(checkpoint);
                None
            } else if value.get("schema").and_then(serde_json::Value::as_str)
                == Some(FROZEN_SPINS_CHECKPOINT_SCHEMA)
            {
                restored_frozen_checkpoint = Some(
                    serde_json::from_value::<FrozenSpinsCheckpointV1>(value).map_err(|error| {
                        RunError {
                            message: format!("invalid Frozen Spins checkpoint payload: {error}"),
                        }
                    })?,
                );
                None
            } else {
                super::spin_transport::validate_coupled_m3_checkpoint_value(
                    &value,
                    plan.grid
                        .cells
                        .iter()
                        .map(|cells| *cells as usize)
                        .product(),
                )?;
                Some(
                    serde_json::from_value::<FdmCoupledCheckpoint>(value).map_err(|error| {
                        RunError {
                            message: format!("invalid coupled M3 checkpoint payload: {error}"),
                        }
                    })?,
                )
            }
        } else {
            None
        };
    let mut resume_timestep = None;
    let mut resume_previous_timestep = None;
    let mut resume_step_count = None;
    if let Some(checkpoint) = restored_checkpoint.take() {
        let workflow = spin_transport.as_mut().ok_or_else(|| RunError {
            message: "coupled M3 checkpoint requires a transient spin-transport plan".into(),
        })?;
        if checkpoint.thermal_seed != problem.thermal_seed {
            return Err(RunError {
                message: "coupled checkpoint thermal RNG seed does not match the planned problem"
                    .into(),
            });
        }
        let checkpoint = workflow.restore_coupled_checkpoint(checkpoint)?;
        resume_timestep = Some(checkpoint.error_controller.next_dt_s);
        resume_previous_timestep = Some(checkpoint.previous_dt_s);
        resume_step_count = Some(checkpoint.accepted_steps);
        state
            .restore_exact_checkpoint(checkpoint.magnetization, checkpoint.time_s)
            .map_err(|error| RunError {
                message: format!("restoring coupled checkpoint magnetization: {error}"),
            })?;
        problem.restore_thermal_step(checkpoint.thermal_counter);
    }
    if let Some(checkpoint) = restored_frozen_checkpoint.take() {
        let frozen_plan = plan.frozen_spins.as_ref().ok_or_else(|| RunError {
            message: "Frozen Spins checkpoint requires a Frozen Spins plan".to_string(),
        })?;
        checkpoint
            .validate_problem_sha256(&fdm_abm3_plan_sha256(plan)?)
            .map_err(|error| RunError {
                message: format!("Frozen Spins ExactResume problem identity: {error}"),
            })?;
        checkpoint
            .validate_for_plan(frozen_plan)
            .map_err(|error| RunError {
                message: format!("Frozen Spins checkpoint validation: {error}"),
            })?;
        let frozen_state = checkpoint
            .restore_engine_state(frozen_plan)
            .map_err(|error| RunError {
                message: format!("Frozen Spins checkpoint state: {error}"),
            })?;
        state
            .restore_exact_checkpoint(checkpoint.magnetization, checkpoint.time_s)
            .map_err(|error| RunError {
                message: format!("restoring Frozen Spins checkpoint magnetization: {error}"),
            })?;
        problem
            .restore_frozen_spins_checkpoint(frozen_state, &mut state)
            .map_err(|error| RunError {
                message: format!("restoring Frozen Spins checkpoint constraint: {error}"),
            })?;
        resume_timestep = (checkpoint.dt > 0.0).then_some(checkpoint.dt);
        resume_previous_timestep = (checkpoint.dt > 0.0).then_some(checkpoint.dt);
        resume_step_count = Some(checkpoint.step);
    } else if let Some(context) = terminal.as_ref() {
        context.frozen.install_before_solve(
            context.source_frozen_plan, plan.frozen_spins.as_ref(), &mut problem, &mut state,
        )?;
    } else if let Some(frozen_plan) = plan.frozen_spins.as_ref() {
        problem
            .capture_frozen_spins_at_activation(frozen_plan, &mut state)
            .map_err(|error| RunError {
                message: format!("frozen spins activation: {error}"),
            })?;
    }
    if let Some(checkpoint) = restored_abm3_checkpoint.take() {
        if plan.integrator != Some(IntegratorChoice::Abm3) {
            return Err(RunError {
                message: "FDM CPU ABM3 checkpoint requires an ABM3 execution plan".to_string(),
            });
        }
        if spin_transport.is_some() {
            return Err(RunError {
                message: "FDM CPU ABM3 checkpoint cannot restore an unqualified spin-transport combination".to_string(),
            });
        }
        if plan.frozen_spins.is_some() != checkpoint.frozen_spins.is_some() {
            return Err(RunError {
                message:
                    "FDM CPU ABM3 checkpoint Frozen Spins payload does not match the execution plan"
                        .to_string(),
            });
        }
        let expected_plan_sha256 = fdm_abm3_plan_sha256(plan)?;
        if checkpoint.plan_sha256 != expected_plan_sha256 {
            return Err(RunError {
                message: format!(
                    "FDM CPU ABM3 checkpoint plan identity mismatch: checkpoint={}, expected={expected_plan_sha256}",
                    checkpoint.plan_sha256
                ),
            });
        }
        if checkpoint.thermal_seed != problem.thermal_seed {
            return Err(RunError {
                message:
                    "FDM CPU ABM3 checkpoint thermal RNG seed does not match the planned problem"
                        .to_string(),
            });
        }
        if checkpoint.step > 0 && (!checkpoint.last_dt.is_finite() || checkpoint.last_dt <= 0.0) {
            return Err(RunError {
                message: "FDM CPU ABM3 checkpoint last_dt must be finite and positive after an accepted step"
                    .to_string(),
            });
        }
        if !checkpoint.solver.abm3.rhs_history.is_empty()
            && checkpoint.last_dt != checkpoint.solver.abm3.last_dt
        {
            return Err(RunError {
                message: "FDM CPU ABM3 checkpoint runner last_dt disagrees with solver history"
                    .to_string(),
            });
        }
        state
            .restore_solver_checkpoint(checkpoint.solver)
            .map_err(|error| RunError {
                message: format!("restoring FDM CPU ABM3 solver checkpoint: {error}"),
            })?;
        problem.restore_thermal_step(checkpoint.thermal_counter);
        resume_timestep = (checkpoint.last_dt > 0.0).then_some(checkpoint.last_dt);
        resume_previous_timestep = resume_timestep;
        resume_step_count = Some(checkpoint.step);
    }
    let restored_step_checkpoint = match (step_recovery.as_ref(), step_recovery_identity.as_ref()) {
        (Some(recovery), Some(identity)) => {
            let restored = step_recovery::restore_checkpoint(recovery, identity, plan)?;
            if let Some((step, _time, checkpoint)) = restored.as_ref() {
                step_recovery::restore_solver_state(checkpoint, plan, &mut problem, &mut state)?;
                resume_timestep = Some(checkpoint.next_dt_seconds);
                resume_previous_timestep = Some(checkpoint.last_dt_seconds);
                resume_step_count = Some(*step);
            }
            restored.map(|(_, _, checkpoint)| checkpoint)
        }
        (None, None) => None,
        _ => {
            return Err(RunError {
                message: "FDM CPU recovery identity was not initialized".into(),
            });
        }
    };
    let all_active_dofs_frozen = problem
        .frozen_spins()
        .is_some_and(fullmag_engine::FrozenSpinsState::all_active_dofs_frozen);
    if all_active_dofs_frozen
        && spin_transport.is_some()
        && plan.relaxation.is_none()
        && !execute_auxiliary_transport_time
    {
        return Err(RunError {
            message: "all-frozen auxiliary transport requires an explicit TimeEvolution study"
                .into(),
        });
    }
    let skip_frozen_dynamics = all_active_dofs_frozen && !execute_auxiliary_transport_time;
    let initial_magnetization = state.magnetization().to_vec();

    let mut dt = resume_timestep.unwrap_or_else(|| {
        initial_dt
            .or(plan.fixed_timestep)
            .or_else(|| {
                plan.adaptive_timestep
                    .as_ref()
                    .map(|adaptive| adaptive.dt_initial.unwrap_or(adaptive.dt_min))
            })
            .unwrap_or(crate::NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER)
    });
    let mut last_solver_dt = resume_previous_timestep.unwrap_or(0.0);
    let mut steps: Vec<StepStats> = Vec::new();
    let mut step_count: u64 = resume_step_count.unwrap_or(0);
    let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
    let mut cpu_rejected_attempt_count = 0u64;
    let mut cpu_rollback_count = 0u64;
    let mut accepted_state_publication_count = 0u64;
    let mut accepted_state_publication_copy_bytes = 0u64;
    let mut accepted_state_publication_full_field_copy_count = 0u64;
    let mut scheduled_field_snapshot_metrics = FieldCopyMetrics::default();
    let mut live_field_snapshot_metrics = FieldCopyMetrics::default();
    let mut cpu_evaluation_telemetry = FdmCpuEvaluationTelemetry {
        schema_version: "fullmag.fdm.cpu.evaluation.v1".to_string(),
        minimal_step_count: 0,
        full_step_count: 0,
        minimal_step_wall_time_ns: 0,
        full_step_wall_time_ns: 0,
    };
    let mut final_coupled_checkpoint = None;
    // Keep the resolved Frozen Spins state in the live update stream as an
    // opaque restart payload.  This is the only safe way for session pause
    // and persistence layers to carry the activation reference without
    // re-evaluating the authored selector.
    let mut final_frozen_checkpoint = frozen_spins_checkpoint_value(
        plan,
        &problem,
        &state,
        step_count,
        state.time_seconds,
        last_solver_dt,
    )?;
    let fdm_fft_execution =
        resolve_cpu_fft_execution_for_demag(plan.enable_demag, plan.fft.as_ref())?;
    let fft_backend = fdm_fft_execution
        .as_ref()
        .map(|execution| execution.executed_backend.clone());
    let mut provenance = ExecutionProvenance {
        execution_engine: "cpu_reference".to_string(),
        precision: "double".to_string(),
        transport_modules: super::spin_transport::fdm_transport_execution_provenance(plan),
        fdm_fft_execution,
        demag_operator_kind: if plan.enable_demag {
            Some("tensor_fft_newell".to_string())
        } else {
            None
        },
        fft_backend,
        device_name: None,
        compute_capability: None,
        cuda_driver_version: None,
        cuda_runtime_version: None,
        timestep_policy,
        random_seed: (problem.temperature > 0.0).then_some(problem.thermal_seed),
        executed_physics_kinds: if !is_direct_minimization
            && (plan.zhang_li_formula_version.is_some()
                || plan.slonczewski_formula_version.is_some()
                || plan.sot_formula_version.is_some())
        {
            vec!["spin_torque".to_string()]
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    let use_soa_state = spin_transport.is_none() && problem.soa_fast_path_supported();
    let projection_policy = resolved_projection_policy(plan);
    let mut state_layout = FdmCpuStateLayoutProvenance::from_problem(
        &problem,
        use_soa_state,
        spin_transport.is_some().then_some("coupled_spin_transport"),
    );
    state_layout.projection_policy = Some(projection_policy.as_str().to_string());
    state_layout.projection_realization = Some(projection_policy.realization_version().to_string());
    provenance.fdm_cpu_state_layout = Some(state_layout);
    apply_energy_minimizer_provenance(&mut provenance, plan.relaxation.as_ref());
    if is_direct_minimization {
        // Same predicate as the BB/NCG kernel dispatch: Frozen Spins and
        // spatial material fields run the AoS kernels.
        provenance.energy_minimizer_realization = Some(
            cpu_direct_minimizer_realization(problem.soa_fast_path_supported()).to_string(),
        );
    } else if pure_damping_relax {
        provenance.energy_minimizer_realization =
            Some(NATIVE_LLG_TIME_INTEGRATOR_REALIZATION.to_string());
    }
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };

    if let Some(request) = plan.time_stage.static_field_probe {
        use fullmag_ir::StaticFieldQuantityIR as Quantity;
        let fields = observe_state_with_antenna_field(
            &problem,
            &state,
            Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
        )?;
        let values = match request.quantity {
            Quantity::Demag => &fields.demag_field,
            Quantity::Exchange => &fields.exchange_field,
            Quantity::External => &fields.external_field,
            Quantity::Effective => &fields.effective_field,
        };
        let measurement = crate::static_field_probe::fdm(plan, values)?;
        let stats = make_step_stats(0, state.time_seconds, 0.0, 0, &fields, &problem);
        let digest = problem.transactional_state_digest(&state).map_err(|error| RunError {
            message: format!("CPU FDM initial transaction digest: {error}"),
        })?;
        let snapshot = fdm_cpu_accepted_state_snapshot(
            plan, 0, state.time_seconds, None, &digest, state.magnetization(),
        )?;
        let mut executed =
            crate::static_field_probe::finish(measurement, stats, initial_magnetization, artifacts)?;
        if let Some(snapshot) = snapshot {
            executed.auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
                relative_path: FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE.into(),
                bytes: serde_json::to_vec_pretty(&snapshot).map_err(|error| RunError {
                    message: format!("serializing FDM CPU initial state snapshot: {error}"),
                })?,
            });
        }
        return Ok(executed);
    }

    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    if spin_transport.is_some() || mechanical_clock {
        let origin = plan.time_stage.start_time_s;
        for schedule in scalar_schedules.iter_mut().chain(field_schedules.iter_mut()) {
            schedule.next_time = origin;
        }
        if mechanical_clock || (origin != 0.0 && !field_schedules.is_empty()) {
            artifacts.start_field_schedule(origin, output_clock)?;
        }
    }
    let output_events = if spin_transport.is_none() && !mechanical_clock {
        Some(crate::time_events::build_resolved_stage_event_schedule_with_origin(
            &[], &[], plan.time_stage.start_time_s, plan.time_stage.waveform_origin_time_s(),
            stage_end_time_s, outputs, crate::schedules::OUTPUT_TIME_TOLERANCE,
        ))
    } else {
        None
    };
    let mut time_events = if spin_transport.is_none() {
        cpu_physical_event_schedule(
            plan, plan.time_stage.start_time_s, plan.time_stage.waveform_origin_time_s(),
            stage_end_time_s,
        )
    } else {
        // Coupled transport retains its existing shared event/output grid.
        let mut schedule = crate::time_events::build_resolved_stage_event_schedule_with_origin(
            &plan.field_drives, &plan.solved_antenna_drive_bases,
            plan.time_stage.start_time_s, plan.time_stage.waveform_origin_time_s(),
            stage_end_time_s, outputs, 0.0,
        );
        if let Some(edges) = crate::time_events::mechanical_cylinder_pulse(plan) {
            schedule.times_s.extend(edges.into_iter().filter(|&t| {
                t > plan.time_stage.start_time_s && t < stage_end_time_s
            }));
            schedule.times_s.sort_by(f64::total_cmp);
            schedule.times_s.dedup();
        }
        crate::time_events::extend_absolute_time_expression_events(
            &mut schedule, plan.slonczewski_time_expression.as_ref(),
            plan.time_stage.start_time_s, stage_end_time_s,
        );
        schedule
    };
    if spin_transport.is_some() {
        let envelopes = plan.spin_transport_plans.iter().filter_map(|resolved| {
            resolved
                .fdm_cpu_double
                .as_ref()
                .and_then(|value| value.time_envelope.as_ref())
                .or_else(|| {
                    resolved
                        .fdm_cpu_double_reciprocal
                        .as_ref()
                        .and_then(|value| value.time_envelope.as_ref())
                })
                .or_else(|| {
                    resolved
                        .fdm_cpu_double_transient
                        .as_ref()
                        .and_then(|value| value.steady_operator.time_envelope.as_ref())
                })
        });
        crate::time_events::extend_fdm_transport_envelope_events(
            &mut time_events,
            envelopes,
            plan.time_stage.start_time_s,
            stage_end_time_s,
        )
        .map_err(|message| RunError { message })?;
    }
    let default_scalar_trace = scalar_schedules.is_empty();
    let vortex_during_run: Option<fullmag_engine::mtj_observables::VortexTrackerConfig> =
        if crate::fdm::multilayer::outputs_request_vortex_core(outputs)
            || artifacts.requests_vortex_core()
        {
            Some(
                terminal_vortex
                    .cloned()
                    .or_else(|| {
                        artifacts
                            .vortex_tracker_params()
                            .map(|params| params.config.clone())
                    })
                    .unwrap_or_default(),
            )
        } else {
            None
        };
    let vortex_any: Option<fullmag_engine::mtj_observables::VortexTrackerConfig> =
        vortex_during_run.clone().or_else(|| terminal_vortex.cloned());
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    let autosave_initial_field_names = artifacts.due_accepted_step_fields(step_count, false);
    #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
    let autosave_initial_field_names: Vec<String> = Vec::new();
    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut completion_metrics = crate::relaxation::RelaxationCompletionMetrics::default();
    let mut recovery_stop_after_step = false;
    if let Some(checkpoint) = restored_step_checkpoint.as_ref() {
        step_recovery::restore_schedules(
            checkpoint,
            &mut scalar_schedules,
            &mut field_schedules,
        )?;
        recovery_stop_after_step = step_recovery::restore_controller_state(
            checkpoint,
            &mut energy_plateau,
            &mut torque_confirmation,
            &mut completion_metrics,
        )?;
        let recovery = step_recovery
            .as_ref()
            .expect("a restored checkpoint must have a recovery writer");
        let identity = step_recovery_identity
            .as_ref()
            .expect("a restored checkpoint must have an execution identity");
        step_recovery::save_accepted_step(
            recovery,
            identity,
            step_count,
            state.time_seconds,
            dt,
            last_solver_dt,
            &problem,
            &state,
            None,
            &scalar_schedules,
            &field_schedules,
            &energy_plateau,
            &torque_confirmation,
            completion_metrics,
            recovery_stop_after_step,
        )?;
    }
    if terminal.is_some() { artifacts.begin_terminal_history(outputs)?; }


    if let Some(elasto_plan) = plan
        .elastodynamics
        .as_ref()
        .filter(|e| e.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain)
    {
        if live.is_some()
            || has_coupled_checkpoint
            || terminal.is_some()
            || spin_transport.is_some()
        {
            return Err(RunError {
                message: "bidirectional FDM CPU elastodynamics does not support live preview/callbacks, checkpoints, terminal replay, or spin-transport coupling yet".to_string(),
            });
        }
        return super::elastodynamics_driver::execute_coupled_single_grid_fdm_cpu(
            plan,
            elasto_plan,
            &time_events,
            problem,
            state,
            until_seconds,
            outputs,
            artifacts,
            provenance,
        );
    }

    // The activation state owns both the implicit scalar row and the first requested fields.
    scheduled_field_snapshot_metrics.add(record_due_outputs_with_extra_fields_and_vortex(
        &problem,
        &state,
        Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
        step_count,
        0.0,
        0,
        None,
        &mut scalar_schedules,
        &mut field_schedules,
        &mut steps,
        &mut artifacts,
        &autosave_initial_field_names,
        default_scalar_trace,
        Some(plan),
        vortex_during_run.as_ref(),
    )?);

    // --- Create FFT workspace once for the entire simulation ---
    let mut fft_workspace = problem.try_create_workspace().map_err(|error| RunError {
        message: error.to_string(),
    })?;
    // Observation FFTs must not rebuild Newell spectra every accepted step or
    // contribute their counters to the integrator's workspace telemetry.
    let mut observation_fft_workspace: Option<FftWorkspace> = None;
    let mut integrator_bufs = problem.create_integrator_buffers();
    let mut state_soa = if use_soa_state {
        Some(state.to_soa())
    } else {
        None
    };
    let mut final_abm3_checkpoint = fdm_abm3_checkpoint_value(
        plan,
        &problem,
        &state,
        state_soa.as_ref(),
        step_count,
        last_solver_dt,
    )?;
    let mut direct_minimizer_completion: Option<StageCompletionIR> = None;
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    let mut direct_minimizer_terminal_fields = Vec::new();
    let mut last_preview_revision: Option<u64> = None;
    let mut cancelled = false;
    let mut paused = false;
    let mut last_step_report: Option<StepReport> = None;
    let mut latest_accepted_live_stats: Option<StepStats> = None;

    if is_direct_minimization {
        // Direct minimization: BB or NCG — bypasses LLG time-stepping
        let control = plan.relaxation.as_ref().unwrap();
        let wall_start = Instant::now();

        let direct_autosave_enabled =
            !autosave_initial_field_names.is_empty() || artifacts.has_accepted_step_table();
        let result = {
            #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
            {
                if direct_autosave_enabled {
                    let mut observer = FdmCpuDirectMinimizerAutosaveObserver::new(
                        &problem,
                        &state,
                        Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
                        &mut artifacts,
                        &mut steps,
                    )
                    .with_vortex_context(plan, vortex_during_run.clone());
                    let result = match control.algorithm {
                        RelaxationAlgorithmIR::ProjectedGradientBb => {
                            execute_projected_gradient_bb_with_observer(
                                &problem,
                                state.magnetization(),
                                &mut fft_workspace,
                                control,
                                Some(&mut observer),
                            )?
                        }
                        RelaxationAlgorithmIR::NonlinearCg => {
                            execute_nonlinear_cg_with_observer(
                                &problem,
                                state.magnetization(),
                                &mut fft_workspace,
                                control,
                                Some(&mut observer),
                            )?
                        }
                        _ => unreachable!(),
                    };
                    direct_minimizer_terminal_fields = observer.take_terminal_fields();
                    result
                } else {
                    match control.algorithm {
                        RelaxationAlgorithmIR::ProjectedGradientBb => execute_projected_gradient_bb(
                            &problem,
                            state.magnetization(),
                            &mut fft_workspace,
                            control,
                        ),
                        RelaxationAlgorithmIR::NonlinearCg => {
                            execute_nonlinear_cg(
                                &problem,
                                state.magnetization(),
                                &mut fft_workspace,
                                control,
                            )
                        }
                        _ => unreachable!(),
                    }
                }
            }
            #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
            {
                let _ = direct_autosave_enabled;
                match control.algorithm {
                    RelaxationAlgorithmIR::ProjectedGradientBb => execute_projected_gradient_bb(
                        &problem,
                        state.magnetization(),
                        &mut fft_workspace,
                        control,
                    ),
                    RelaxationAlgorithmIR::NonlinearCg => execute_nonlinear_cg(
                        &problem,
                        state.magnetization(),
                        &mut fft_workspace,
                        control,
                    ),
                    _ => unreachable!(),
                }
            }
        };
        artifacts.observe_energy_evaluation();

        let wall_elapsed = wall_start.elapsed().as_nanos() as u64;

        // Update state with result
        state
            .set_magnetization(result.final_magnetization)
            .map_err(|e| RunError {
                message: format!("Setting relaxation result: {}", e),
            })?;
        step_count = result.steps_taken;

        // Record final observables
        let observables = observe_state_with_antenna_field(
            &problem,
            &state,
            Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
        )?;
        let mut final_stats = make_step_stats(
            step_count,
            state.time_seconds,
            0.0,
            wall_elapsed,
            &observables,
            &problem,
        );
        if let Some(ref cfg) = vortex_during_run {
            final_stats.vortex_core = Some(evaluate_single_grid_cpu_vortex_core(
                plan,
                &problem,
                &state,
                &observables,
                cfg,
            ));
        }
        final_stats.pseudo_time_s = None;
        let direct_metrics = final_stats
            .per_object_scalars
            .entry("free".to_string())
            .or_default();
        if let Some(step_size) = result.last_accepted_step_m_per_a {
            direct_metrics.insert("accepted_step_m_per_A".to_string(), step_size);
        }
        direct_metrics.insert(
            "line_search_backtracks".to_string(),
            result.line_search_backtracks as f64,
        );
        direct_metrics.insert(
            "energy_evaluations".to_string(),
            result.energy_evaluations as f64,
        );
        direct_metrics.insert(
            "field_evaluations".to_string(),
            result.field_evaluations as f64,
        );
        direct_metrics.insert("rhs_evaluations".to_string(), result.rhs_evaluations as f64);
        direct_metrics.insert("accepted_steps".to_string(), result.steps_taken as f64);

        record_direct_minimizer_terminal_stats(final_stats, &mut steps, &mut artifacts)?;
        direct_minimizer_completion = Some(infer_direct_minimizer_completion(
            control,
            result.converged,
            result.steps_taken,
            result.numerical_stagnation,
            result.numerical_error,
            result.final_energy_plateau_range_j,
            result.final_max_torque,
        ));
    } else {
        // LLG overdamped (or no relaxation): existing time-stepping loop
        let needs_initial_live_snapshot = live
            .as_ref()
            .is_some_and(|consumer| consumer.initial_snapshot);
        let mut current_observables = if needs_initial_live_snapshot {
            Some(observe_state_with_antenna_field(
                &problem,
                &state,
                Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
            )?)
        } else {
            None
        };
        let mut current_observables_stale = false;
        let mut current_stats = current_observables
            .as_ref()
            .map(|observables| {
                make_step_stats(
                    step_count,
                    state.time_seconds,
                    0.0,
                    0,
                    observables,
                    &problem,
                )
            })
            .unwrap_or_default();
        // The initial observation is independent of whether the integrator
        // advances. Fully frozen stages may skip the stepping loop entirely.
        if live.as_ref().and_then(|consumer| consumer.interrupt_requested)
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            cancelled = true;
        }
        if !cancelled && !recovery_stop_after_step && step_count == 0
            && live
                .as_ref()
                .is_some_and(|consumer| consumer.initial_snapshot)
        {
            if let Some(live) = live.as_mut() {
                let live_materialization_started = Instant::now();
                let display_selection = live.display_selection.map(|get| get());
                let preview_due = display_selection
                    .as_ref()
                    .map(|selection| {
                        display_refresh_due(
                            last_preview_revision,
                            selection,
                            current_stats.step,
                        )
                    })
                    .unwrap_or(false);
                let preview_targets_global_scalar = display_selection
                    .as_ref()
                    .is_some_and(display_is_global_scalar);
                let preview_field = if preview_due && !preview_targets_global_scalar {
                    let selection = display_selection.as_ref().expect("checked preview_due");
                    let request = selection.preview_request();
                    if let Some(field) = build_direct_preview_field_if_available(
                        &problem,
                        &state,
                        &request,
                        live.grid,
                        plan.active_mask.as_deref(),
                    )? {
                        Some(field)
                    } else {
                        if current_observables_stale || current_observables.is_none() {
                            current_observables = Some(observe_state_with_antenna_field(
                                &problem,
                                &state,
                                Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
                            )?);
                            current_observables_stale = false;
                        }
                        let current_observables = current_observables
                            .as_ref()
                            .expect("current observables should be initialized");
                        Some(build_grid_preview_field(
                            &request,
                            select_observables(current_observables, &request.quantity)?,
                            live.grid,
                            plan.active_mask.as_deref(),
                        ))
                    }
                } else {
                    None
                };
                let magnetization = Some(flatten_vectors(state.magnetization()));
                let mut live_copy_metrics = FieldCopyMetrics::default();
                if let Some(values) = magnetization.as_deref() {
                    live_copy_metrics.add_f64_payload(values);
                }
                if let Some(field) = preview_field.as_ref() {
                    live_copy_metrics.add_f64_payload(&field.vector_field_values);
                }
                if live_copy_metrics.payload_count > 0 {
                    live_copy_metrics.wall_time_ns =
                        live_materialization_started.elapsed().as_nanos() as u64;
                }
                live_field_snapshot_metrics.add(live_copy_metrics);
                apply_step_field_copy_metrics(&mut current_stats, live_copy_metrics);
                let action = (live.on_step)(StepUpdate {
                    coupled_checkpoint: final_abm3_checkpoint
                        .clone()
                        .or_else(|| final_frozen_checkpoint.clone()),
                    stats: current_stats.clone(),
                    scalar_row_due: preview_due && preview_targets_global_scalar,
                    grid: live.grid,
                    fem_mesh_generation_id: None,
                    magnetization,
                    preview_field,
                    cached_preview_fields: None,
                    hysteresis_field_m_t: None,
                    hysteresis_point_index: None,
                    hysteresis_settle_step_index: None,
                    hysteresis_settle_step_kind: None,
                    hysteresis_settle_step_method: None,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier: None,
                });
                if preview_due {
                    last_preview_revision = Some(
                        display_selection
                            .as_ref()
                            .expect("checked preview_due")
                            .revision,
                    );
                }
                match action {
                    StepAction::Continue => {}
                    StepAction::Stop => {
                        cancelled = true;
                    }
                    StepAction::Pause => {
                        paused = true;
                    }
                }
            }
        }

        while !skip_frozen_dynamics
            && !cancelled
            && !paused
            && !recovery_stop_after_step
            && if spin_transport.is_some() || mechanical_clock {
                state.time_seconds < stage_end_time_s
            } else {
                !stage_endpoint_reached(
                    state.time_seconds,
                    stage_end_time_s,
                    dt.min(until_seconds),
                    plan.fixed_timestep.is_some(),
                )
            }
        {
            if live
                .as_ref()
                .and_then(|consumer| consumer.interrupt_requested)
                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
            {
                cancelled = true;
                break;
            }

            let remaining = stage_end_time_s - state.time_seconds;
            let transient_coupling = spin_transport
                .as_ref()
                .is_some_and(FdmSpinTransportWorkflow::has_transient);
            let step_start_time_s = state.time_seconds;
            let transport_step_end = if spin_transport.is_some() {
                Some(
                    crate::time_events::next_fdm_transport_step_end(
                        state.time_seconds,
                        plan.time_stage.start_time_s,
                        if transient_coupling && plan.adaptive_timestep.is_none() {
                            plan.fixed_timestep
                        } else {
                            None
                        },
                        dt,
                        stage_end_time_s,
                        &time_events.times_s,
                    )
                    .map_err(|message| RunError { message })?,
                )
            } else {
                None
            };
            // Preserve the actual physical instant when the rounded interval
            // cannot reproduce it by addition. Periodic samples are not events.
            let mechanical_event = spin_transport.is_none()
                .then(|| time_events.next_after(step_start_time_s))
                .flatten();
            problem.set_next_mechanical_event(
                mechanical_event.or_else(|| transport_step_end.is_none().then_some(stage_end_time_s)),
            );
            let dt_step = if let Some(target) = transport_step_end {
                target - state.time_seconds
            } else if mechanical_clock {
                // Keep the coupled cadence. The mechanical interval guard below
                // owns short event and endpoint decisions for prescribed strain.
                let proposed = dt.min(remaining);
                mechanical_event.map_or(proposed, |t| proposed.min(t - step_start_time_s))
            } else {
                let proposed = output_events.as_ref().map_or(dt.min(remaining), |outputs| {
                    cpu_output_capped_proposal(plan, step_start_time_s, dt.min(remaining), &outputs.times_s)
                });
                cpu_physical_step(
                    plan, step_start_time_s, proposed,
                    mechanical_event.unwrap_or(stage_end_time_s), stage_end_time_s,
                )?
            };
            if mechanical_clock && spin_transport.is_none() {
                let at_stage_end = dt_step == remaining
                    && mechanical_event.is_none_or(|t| t >= stage_end_time_s);
                crate::schedules::check_mechanical_interval(
                    plan, step_start_time_s, dt_step, at_stage_end,
                )?;
            }
            let proposed_end = mechanical_event
                .filter(|&t| t - step_start_time_s == dt_step)
                .unwrap_or(step_start_time_s + dt_step);
            if proposed_end <= step_start_time_s {
                return Err(RunError {
                    message: format!("FDM step of {dt_step} s cannot advance from {step_start_time_s} s"),
                });
            }
            // The final scalar row also needs the energy when only fields were requested.
            let step_evaluation = if stage_endpoint_reached(
                proposed_end, stage_end_time_s, dt_step,
                plan.fixed_timestep.is_some() && spin_transport.is_none() && !mechanical_clock,
            ) {
                EvaluationRequest::Full
            } else {
                fdm_step_evaluation_request(
                    plan,
                    proposed_end,
                    &scalar_schedules,
                    live.as_ref(),
                )
            };
            let use_hard_endpoint_rk45_step = should_use_rk45_hard_endpoint_step(
                plan.integrator,
                plan.adaptive_timestep.as_ref(),
                plan.relaxation.is_none() && spin_transport.is_none(),
                transport_step_end.is_some(),
                false,
                remaining,
                dt_step,
            );
            if crate::antenna_fields::has_time_varying_antenna_zeeman_masks(
                &plan.antenna_zeeman_masks,
            ) {
                problem.terms.per_node_field =
                    resolved_per_node_external_field(plan, state.time_seconds);
            }
            let wall_start = Instant::now();
            let previous_magnetization = spin_transport
                .as_ref()
                .filter(|workflow| workflow.has_transient())
                .map(|_| state.magnetization().to_vec());
            let report = if let Some(workflow) = spin_transport.as_mut() {
                let transient = workflow.has_transient();
                if transient {
                    if let Some(adaptive) = plan.adaptive_timestep.as_ref() {
                        let committed_state = state.clone();
                        let committed_workflow = workflow.clone();
                        let accepted_before = committed_workflow.accepted_steps();
                        let rejected_before = committed_workflow.rejected_steps();
                        let mut rejected_trials = 0u64;
                        let mut attempted_dt = dt_step;
                        loop {
                            let trial_start = committed_state.time_seconds;
                            let trial_end = trial_start + attempted_dt;
                            let first_half_dt = 0.5 * attempted_dt;
                            let first_half_end = trial_start + first_half_dt;
                            if !trial_end.is_finite()
                                || !first_half_dt.is_finite()
                                || first_half_dt <= 0.0
                                || first_half_end <= trial_start
                                || first_half_end >= trial_end
                                || transport_step_end.is_some_and(|target| trial_end > target)
                            {
                                return Err(RunError {
                                    message: "coupled adaptive trial cannot represent two positive progressing half intervals at the requested endpoint".into(),
                                });
                            }
                            let mut full_state = committed_state.clone();
                            let mut full_workflow = committed_workflow.clone();
                            let _full_report = execute_coupled_ars_trial(
                                &problem,
                                &mut full_state,
                                &mut full_workflow,
                                attempted_dt,
                                &mut fft_workspace,
                                &mut integrator_bufs,
                            )?;
                            if full_state.time_seconds != trial_end {
                                return Err(RunError {
                                    message: "coupled adaptive full trial did not solve the selected endpoint".into(),
                                });
                            }
                            let mut half_state = committed_state.clone();
                            let mut half_workflow = committed_workflow.clone();
                            execute_coupled_ars_trial(
                                &problem,
                                &mut half_state,
                                &mut half_workflow,
                                first_half_dt,
                                &mut fft_workspace,
                                &mut integrator_bufs,
                            )?;
                            // Derive the second represented interval before solving it.
                            // Its roundoff may differ from the first half; history keeps
                            // the interval actually solved, never a relabelled duration.
                            let second_half_dt = trial_end - half_state.time_seconds;
                            if !second_half_dt.is_finite()
                                || second_half_dt <= 0.0
                                || half_state.time_seconds != first_half_end
                                || half_state.time_seconds + second_half_dt != trial_end
                            {
                                return Err(RunError {
                                    message: "coupled adaptive second half cannot reach the same represented endpoint".into(),
                                });
                            }
                            let mut half_report = execute_coupled_ars_trial(
                                &problem,
                                &mut half_state,
                                &mut half_workflow,
                                second_half_dt,
                                &mut fft_workspace,
                                &mut integrator_bufs,
                            )?;
                            if half_state.time_seconds != trial_end {
                                return Err(RunError {
                                    message: "coupled adaptive half trials did not solve the full trial endpoint".into(),
                                });
                            }
                            let error = full_workflow.normalized_coupled_difference(
                                &half_workflow,
                                full_state.magnetization(),
                                half_state.magnetization(),
                                adaptive.atol,
                                adaptive.rtol,
                            )?;
                            match decide_coupled_adaptive_step(error, attempted_dt, adaptive) {
                                CoupledAdaptiveDecision::Accepted(next_dt) => {
                                    *workflow = half_workflow;
                                    workflow.set_step_counters(
                                        accepted_before.saturating_add(1),
                                        rejected_before.saturating_add(rejected_trials),
                                    );
                                    workflow.set_error_controller(next_dt, error);
                                    state = half_state;
                                    half_report.dt_used = attempted_dt;
                                    half_report.suggested_next_dt = Some(next_dt);
                                    problem.commit_coupled_imex_ark2_step();
                                    break half_report;
                                }
                                CoupledAdaptiveDecision::Retry(next_dt) => {
                                    rejected_trials = rejected_trials.saturating_add(1);
                                    if rejected_trials >= MAX_COUPLED_ADAPTIVE_REJECTIONS {
                                        return Err(RunError {
                                            message: format!(
                                                "Step {step_count}: [adaptive_retry_limit_exhausted] coupled ARS exceeded {MAX_COUPLED_ADAPTIVE_REJECTIONS} rejected attempts"
                                            ),
                                        });
                                    }
                                    attempted_dt = next_dt;
                                }
                                CoupledAdaptiveDecision::DtMinExhausted => {
                                    return Err(RunError {
                                        message: format!(
                                            "Step {step_count}: [adaptive_dt_min_exhausted] coupled ARS LTE {error:.6e} exceeds 1 at dt_min"
                                        ),
                                    });
                                }
                                CoupledAdaptiveDecision::NonFinite => {
                                    return Err(RunError {
                                        message: format!(
                                            "Step {step_count}: [non_finite_adaptive_error] coupled ARS LTE is not finite"
                                        ),
                                    });
                                }
                            }
                        }
                    } else {
                        let report = execute_coupled_ars_trial(
                            &problem,
                            &mut state,
                            workflow,
                            dt_step,
                            &mut fft_workspace,
                            &mut integrator_bufs,
                        )
                        .map_err(|error| RunError {
                            message: format!("Step {step_count}: {}", error.message),
                        })?;
                        problem.commit_coupled_imex_ark2_step();
                        report
                    }
                } else {
                    execute_coupled_heun_trial(
                        &problem,
                        &mut state,
                        workflow,
                        dt_step,
                        &mut fft_workspace,
                        &mut integrator_bufs,
                    )
                    .map_err(|error| RunError {
                        message: format!("Step {}: {}", step_count, error.message),
                    })?
                }
            } else {
                let result = if use_hard_endpoint_rk45_step {
                    let hard_endpoint_s = proposed_end;
                    step_reference_fdm_problem_to_hard_endpoint(
                        &problem,
                        &mut state,
                        &mut state_soa,
                        hard_endpoint_s,
                        &mut fft_workspace,
                        &mut integrator_bufs,
                        step_evaluation,
                    )
                } else {
                    step_reference_fdm_problem(
                        &problem,
                        &mut state,
                        &mut state_soa,
                        dt_step,
                        &mut fft_workspace,
                        &mut integrator_bufs,
                        step_evaluation,
                    )
                };
                match result {
                    Ok((mut report, state_copy)) => {
                        if mechanical_clock {
                            if report.time_seconds != state.time_seconds {
                                return Err(RunError {
                                    message: "prescribed-strain report and accepted state disagree on time".into(),
                                });
                            }
                            let endpoint = crate::schedules::accepted_mechanical_time(
                                step_start_time_s, report.time_seconds, report.dt_used, stage_end_time_s,
                            )?;
                            let endpoint = if plan.fixed_timestep == Some(report.dt_used) {
                                mechanical_grid.advance(
                                    step_start_time_s, report.dt_used, endpoint,
                                    mechanical_event.filter(|&t| endpoint == t).unwrap_or(stage_end_time_s),
                                )
                            } else {
                                endpoint
                            };
                            report.time_seconds = endpoint;
                            state.time_seconds = endpoint;
                            if let Some(soa) = state_soa.as_mut() {
                                soa.time_seconds = endpoint;
                            }
                        }
                        if state_copy.full_field_copy_count > 0 {
                            accepted_state_publication_count =
                                accepted_state_publication_count.saturating_add(1);
                            accepted_state_publication_copy_bytes =
                                accepted_state_publication_copy_bytes
                                    .saturating_add(state_copy.copied_bytes);
                            accepted_state_publication_full_field_copy_count =
                                accepted_state_publication_full_field_copy_count
                                    .saturating_add(state_copy.full_field_copy_count);
                        }
                        report
                    }
                    Err(error) => {
                        let primary = RunError {
                            message: format!("Step {}: {}", step_count, error),
                        };
                        if plan.adaptive_timestep.is_some()
                            && !integrator_bufs.adaptive_attempts().is_empty()
                        {
                            let estimator_order =
                                match plan.integrator.unwrap_or(IntegratorChoice::Heun) {
                                    IntegratorChoice::Rk23 => Some(2),
                                    IntegratorChoice::Rk45 => Some(4),
                                    _ => None,
                                };
                            if let Some(estimator_order) = estimator_order {
                                let batch = CpuAdaptiveAttemptBatch::new(
                                    integrator_bufs.adaptive_attempts(),
                                    step_count + 1,
                                    state.time_seconds,
                                    plan.enable_demag,
                                    estimator_order,
                                );
                                if let Err(publication) =
                                    artifacts.publish_terminal_cpu_adaptive_attempts(batch)
                                {
                                    return Err(RunError {
                                        message: format!(
                                            "{}; terminal solver-attempt publication failed: {}",
                                            primary.message, publication.message
                                        ),
                                    });
                                }
                            }
                        }
                        return Err(primary);
                    }
                }
            };
            if let (Some(target), Some(workflow)) = (transport_step_end, spin_transport.as_ref()) {
                let accepted = workflow.accepted().ok_or_else(|| RunError {
                    message: "transport step produced no accepted endpoint".into(),
                })?;
                if !state.time_seconds.is_finite()
                    || !report.dt_used.is_finite()
                    || report.dt_used <= 0.0
                    || state.time_seconds <= step_start_time_s
                    || state.time_seconds > target
                    || report.time_seconds != state.time_seconds
                    || accepted.evaluated_time_s != state.time_seconds
                    || (plan.adaptive_timestep.is_none() && state.time_seconds != target)
                    || ((state.time_seconds - step_start_time_s) - report.dt_used).abs()
                        > stage_endpoint_roundoff(state.time_seconds, report.dt_used)
                {
                    return Err(RunError {
                        message: "transport accepted state/report/time/dt does not match the solved endpoint; timestamp relabel is forbidden".into(),
                    });
                }
            }
            let wall_elapsed = wall_start.elapsed().as_nanos() as u64;
            match step_evaluation {
                EvaluationRequest::Minimal => {
                    cpu_evaluation_telemetry.minimal_step_count = cpu_evaluation_telemetry
                        .minimal_step_count
                        .saturating_add(1);
                    cpu_evaluation_telemetry.minimal_step_wall_time_ns = cpu_evaluation_telemetry
                        .minimal_step_wall_time_ns
                        .saturating_add(wall_elapsed);
                }
                EvaluationRequest::Full => {
                    cpu_evaluation_telemetry.full_step_count =
                        cpu_evaluation_telemetry.full_step_count.saturating_add(1);
                    cpu_evaluation_telemetry.full_step_wall_time_ns = cpu_evaluation_telemetry
                        .full_step_wall_time_ns
                        .saturating_add(wall_elapsed);
                }
            }
            step_count += 1;
            last_solver_dt = report.dt_used;
            if let Some(next) = report.suggested_next_dt {
                dt = next;
            }
            last_step_report = matches!(step_evaluation, EvaluationRequest::Full).then_some(report);
            final_abm3_checkpoint = fdm_abm3_checkpoint_value(
                plan,
                &problem,
                &state,
                state_soa.as_ref(),
                step_count,
                last_solver_dt,
            )?;
            let mut latest_stats = StepStats {
                step: step_count,
                time: report.time_seconds,
                dt: report.dt_used,
                e_ex: report.exchange_energy_joules,
                e_demag: report.demag_energy_joules,
                e_ext: report.external_energy_joules,
                e_ani: report.anisotropy_energy_joules,
                e_total: report.total_energy_joules,
                max_dm_dt: report.max_rhs_amplitude,
                max_rhs_norm_per_s: report.max_rhs_amplitude,
                max_rhs_all_norm_per_s: report.max_rhs_all_amplitude,
                max_h_eff: report.max_effective_field_amplitude,
                max_h_demag: report.max_demag_field_amplitude,
                max_torque_Apm: report.max_torque_Apm,
                max_torque_all_Apm: report.max_torque_all_Apm,
                max_torque_T: report.max_torque_Apm * crate::MU0,
                wall_time_ns: wall_elapsed,
                ..StepStats::default()
            };
            if spin_transport.is_none() {
                apply_cpu_adaptive_attempt_telemetry(&mut latest_stats, &integrator_bufs, plan);
                cpu_rejected_attempt_count = cpu_rejected_attempt_count
                    .saturating_add(u64::from(latest_stats.rejected_attempts));
                cpu_rollback_count =
                    cpu_rollback_count.saturating_add(u64::from(latest_stats.rejected_attempts));
                if matches!(
                    plan.integrator.unwrap_or(IntegratorChoice::Heun),
                    IntegratorChoice::Rk23 | IntegratorChoice::Rk45
                ) && plan.adaptive_timestep.is_some()
                {
                    artifacts.record_cpu_adaptive_attempts(CpuAdaptiveAttemptBatch::new(
                        integrator_bufs.adaptive_attempts(),
                        latest_stats.step,
                        latest_stats.time - latest_stats.dt,
                        plan.enable_demag,
                        match plan.integrator.unwrap_or(IntegratorChoice::Heun) {
                            IntegratorChoice::Rk23 => 2,
                            IntegratorChoice::Rk45 => 4,
                            _ => unreachable!("embedded RK checked above"),
                        },
                    ));
                }
            }
            apply_frozen_spin_step_telemetry(&mut latest_stats, &problem, state.magnetization());
            apply_abm3_step_telemetry(&mut latest_stats, &report);

            final_coupled_checkpoint = spin_transport
                .as_ref()
                .filter(|workflow| workflow.has_transient())
                .map(|workflow| {
                    workflow
                        .coupled_checkpoint(
                            state.magnetization(),
                            previous_magnetization
                                .as_deref()
                                .expect("transient checkpoint must retain pre-step magnetization"),
                            report.dt_used,
                            problem.thermal_seed,
                            problem.thermal_step(),
                        )
                        .and_then(|checkpoint| {
                            serde_json::to_value(checkpoint).map_err(|error| RunError {
                                message: format!("serializing coupled M3 checkpoint: {error}"),
                            })
                        })
                })
                .transpose()?;
            final_frozen_checkpoint = frozen_spins_checkpoint_value(
                plan,
                &problem,
                &state,
                step_count,
                state.time_seconds,
                report.dt_used,
            )?;

            // Record accepted-step physics execution before streaming scheduled
            // field artifacts so step-1 snapshots carry exact executed module IDs.
            artifacts.observe_physics_execution();

            if !default_scalar_trace || !field_schedules.is_empty() {
                let due_output_metrics = record_due_outputs_with_extra_fields_and_vortex(
                    &problem,
                    &state,
                    Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
                    step_count,
                    report.dt_used,
                    wall_elapsed,
                    last_step_report.as_ref(),
                    &mut scalar_schedules,
                    &mut field_schedules,
                    &mut steps,
                    &mut artifacts,
                    &[],
                    false,
                    Some(plan),
                    vortex_during_run.as_ref(),
                )?;
                scheduled_field_snapshot_metrics.add(due_output_metrics);
                apply_step_field_copy_metrics(&mut latest_stats, due_output_metrics);
            }

            if let Some(live) = live.as_mut() {
                let live_materialization_started = Instant::now();
                let display_selection = live.display_selection.map(|get| get());
                let preview_due = display_selection
                    .as_ref()
                    .map(|selection| {
                        display_refresh_due(last_preview_revision, selection, step_count)
                    })
                    .unwrap_or(false);
                let preview_targets_global_scalar = display_selection
                    .as_ref()
                    .is_some_and(display_is_global_scalar);
                let heavy_payload_due = live.field_cadence.heavy_payload_due_at(step_count, (plan.relaxation.is_none()
                    && latest_stats.is_physical_observation()).then_some(latest_stats.time));
                let mut preview_field = None;
                let direct_preview_satisfied = if preview_due && !preview_targets_global_scalar {
                    let selection = display_selection.as_ref().expect("checked preview_due");
                    let request = selection.preview_request();
                    preview_field = build_direct_preview_field_if_available(
                        &problem,
                        &state,
                        &request,
                        live.grid,
                        plan.active_mask.as_deref(),
                    )?;
                    preview_field.is_some()
                } else {
                    false
                };
                let needs_observables =
                    preview_due && !preview_targets_global_scalar && !direct_preview_satisfied;
                let observables = if needs_observables {
                    let observables = observe_state_with_antenna_field(
                        &problem,
                        &state,
                        Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
                    )?;
                    current_observables = Some(observables.clone());
                    current_observables_stale = false;
                    Some(observables)
                } else {
                    None
                };
                let magnetization = if heavy_payload_due {
                    Some(flatten_vectors(state.magnetization()))
                } else {
                    None
                };
                let config_revision = display_selection
                    .as_ref()
                    .map(|selection| selection.revision)
                    .unwrap_or(0);
                let full_fields_due =
                    heavy_payload_due && live.field_cadence.publishes_full_catalog();
                let mut full_fields_capture_error = None;
                let cached_preview_fields = if full_fields_due {
                    let observation_workspace = if problem.terms.demag {
                        if observation_fft_workspace.is_none() {
                            observation_fft_workspace = Some(
                                problem.try_create_workspace().map_err(|error| RunError {
                                    message: error.to_string(),
                                })?,
                            );
                        }
                        observation_fft_workspace.as_mut()
                    } else {
                        None
                    };
                    match accepted_cpu_thermal_capture_context(
                        &problem,
                        report.dt_used,
                        spin_transport.is_some(),
                        is_direct_minimization,
                    )
                    .and_then(|thermal_context| {
                        capture_full_active_cpu_fields(
                            &mut problem,
                            &state,
                            plan,
                            live.grid,
                            step_count,
                            state.time_seconds,
                            thermal_context,
                            spin_transport.as_ref(),
                            config_revision,
                            observation_workspace,
                        )
                    }) {
                        Ok(fields) => Some(fields),
                        Err(error) => {
                            full_fields_capture_error = Some(error.message);
                            None
                        }
                    }
                } else {
                    None
                };
                if preview_field.is_none() && preview_due && !preview_targets_global_scalar {
                    let selection = display_selection.as_ref().expect("checked preview_due");
                    let request = selection.preview_request();
                    let observables = observables
                        .as_ref()
                        .expect("preview field marked observables as required");
                    preview_field = Some(build_grid_preview_field(
                        &request,
                        select_observables(observables, &request.quantity)?,
                        live.grid,
                        plan.active_mask.as_deref(),
                    ));
                }
                let due_scalar_row = step_count <= 1
                    || live.field_cadence.step_due(step_count)
                    || scalar_row_due(&scalar_schedules, state.time_seconds)
                    || (preview_due && preview_targets_global_scalar);
                let mut update_stats = make_step_stats_from_report(
                    step_count,
                    &report,
                    wall_elapsed,
                    state.magnetization(),
                    &problem,
                );
                if let Some(fields) = cached_preview_fields.as_deref() {
                    mark_full_fields_materialized(&mut update_stats, fields);
                } else if let Some(error) = full_fields_capture_error.as_deref() {
                    mark_full_fields_materialization_error(
                        &mut update_stats,
                        plan,
                        step_count,
                        config_revision,
                        error,
                    );
                }
                if due_scalar_row || scalar_outputs_request_average_m(&scalar_schedules) {
                    apply_average_m_to_step_stats_with_active_mask(
                        &mut update_stats,
                        state.magnetization(),
                        problem.active_mask.as_deref(),
                        problem.ms_field.as_deref(),
                    );
                }
                let mut live_copy_metrics = FieldCopyMetrics::default();
                if let Some(values) = magnetization.as_deref() {
                    live_copy_metrics.add_f64_payload(values);
                }
                if let Some(field) = preview_field.as_ref() {
                    live_copy_metrics.add_f64_payload(&field.vector_field_values);
                }
                for field in cached_preview_fields.as_deref().unwrap_or_default() {
                    live_copy_metrics.add_f64_payload(&field.vector_field_values);
                }
                if live_copy_metrics.payload_count > 0 {
                    live_copy_metrics.wall_time_ns =
                        live_materialization_started.elapsed().as_nanos() as u64;
                }
                live_field_snapshot_metrics.add(live_copy_metrics);
                apply_step_field_copy_metrics(&mut update_stats, live_copy_metrics);
                apply_step_field_copy_metrics(&mut latest_stats, live_copy_metrics);
                // A live consumer forces full accepted-step evaluation. Retain
                // its exact physical scalars for terminal materialization.
                latest_accepted_live_stats = Some(update_stats.clone());
                let action = (live.on_step)(StepUpdate {
                    coupled_checkpoint: final_frozen_checkpoint
                        .clone()
                        .or_else(|| final_coupled_checkpoint.clone())
                        .or_else(|| final_abm3_checkpoint.clone()),
                    stats: update_stats,
                    scalar_row_due: due_scalar_row,
                    grid: live.grid,
                    fem_mesh_generation_id: None,
                    magnetization,
                    preview_field,
                    cached_preview_fields,
                    hysteresis_field_m_t: None,
                    hysteresis_point_index: None,
                    hysteresis_settle_step_index: None,
                    hysteresis_settle_step_kind: None,
                    hysteresis_settle_step_method: None,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier: None,
                });
                if preview_due {
                    last_preview_revision = Some(
                        display_selection
                            .as_ref()
                            .expect("checked preview_due")
                            .revision,
                    );
                }
                match action {
                    StepAction::Continue => {}
                    StepAction::Stop => {
                        cancelled = true;
                    }
                    StepAction::Pause => {
                        paused = true;
                    }
                }
                if !needs_observables {
                    current_observables_stale = true;
                }
            }

            current_stats = latest_stats.clone();
            // Preserve every accepted adaptive/fixed controller step for the
            // solver diagnostics trace. User-visible scalar schedules remain
            // independent and may be sparse.
            artifacts.record_solver_step(&latest_stats);

            let energy_plateau_range = energy_plateau.record(latest_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                step_count >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &latest_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            completion_metrics = crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(latest_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau_range,
                steps: step_count,
                relaxation_time_s: Some(state.time_seconds),
                numerical_stagnation: false,
            };
            if let Some(recovery) = step_recovery.as_ref().filter(|recovery| recovery.due()) {
                step_recovery::save_accepted_step(
                    recovery,
                    step_recovery_identity
                        .as_ref()
                        .expect("a recovery writer must have an execution identity"),
                    step_count,
                    state.time_seconds,
                    dt,
                    last_solver_dt,
                    &problem,
                    &state,
                    state_soa.as_ref(),
                    &scalar_schedules,
                    &field_schedules,
                    &energy_plateau,
                    &torque_confirmation,
                    completion_metrics,
                    stop_for_relaxation,
                )?;
            }

            if cancelled || paused {
                // The terminal snapshot below runs only on completion. Keep the
                // displayed m on the last accepted step after a paused/stopped
                // loop whose final payload the wall-clock gate skipped.
                if let Some(live) = live.as_mut() {
                    if live.field_cadence.take_deferred_step().is_some() {
                        let _ = (live.on_step)(
                            crate::live_field_cadence::deferred_magnetization_update(
                                &latest_stats,
                                live.grid,
                                None,
                                flatten_vectors(state.magnetization()),
                                None,
                            ),
                        );
                    }
                }
                break;
            }
            if stop_for_relaxation {
                break;
            }
        }
    }

    // A fully constrained dynamics stage is an analytical constant-state
    // evolution, not an immediate-time convergence. Advance the physical
    // clock to the requested endpoint without invoking RHS kernels. Relaxation
    // retains immediate completion semantics and does not manufacture time.
    if all_active_dofs_frozen
        && spin_transport.is_none()
        && plan.relaxation.is_none()
        && !is_direct_minimization
        && !paused
        && !cancelled
    {
        state.time_seconds = stage_end_time_s;
    }

    if execute_auxiliary_transport_time && !paused && !cancelled {
        let accepted = spin_transport
            .as_ref()
            .and_then(FdmSpinTransportWorkflow::accepted)
            .ok_or_else(|| RunError {
                message: "transport TimeEvolution cannot complete without an accepted endpoint"
                    .into(),
            })?;
        if state.time_seconds != stage_end_time_s || accepted.evaluated_time_s != state.time_seconds
        {
            return Err(RunError {
                message: "transport TimeEvolution did not accept the requested physical endpoint"
                    .into(),
            });
        }
    }

    // Direct minimizers advance accepted steps without advancing physical
    // time. The initial sample at t=0 therefore cannot stand in for the
    // terminal state when a field schedule was already sampled at t=0.
    let force_direct_final_fields = is_direct_minimization && step_count > 0;
    if force_direct_final_fields {
        for schedule in &mut field_schedules {
            schedule.last_sampled_time = None;
        }
    }
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    // StageAutosave terminal cadence is deferred until the final state has
    // been normalized. Merge those names with any still-due StageAutosave
    // fields; record_final_outputs unions them with OutputIR terminal requests.
    let autosave_final_field_names = if is_direct_minimization {
        let mut names = artifacts.due_accepted_step_fields(step_count, true);
        for name in std::mem::take(&mut direct_minimizer_terminal_fields) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    } else {
        Vec::new()
    };
    #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
    let autosave_final_field_names: Vec<String> = Vec::new();
    let finalization_field_snapshot_metrics = record_final_outputs_with_vortex(
        &problem,
        &state,
        Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
        step_count,
        last_solver_dt,
        last_step_report.as_ref(),
        &autosave_final_field_names,
        &field_schedules,
        &mut steps,
        &mut artifacts,
        Some(plan),
        vortex_any.as_ref(),
    )?;
    if force_direct_final_fields {
        for schedule in &mut field_schedules {
            schedule.last_sampled_time = Some(state.time_seconds);
        }
    }

    if !paused && !cancelled {
        if let Some(live) = live.as_mut() {
            {
                let mut final_stats = terminal_live_stats_for_state(
                    latest_accepted_live_stats.as_ref(),
                    steps.last(),
                    step_count,
                    &state,
                    last_solver_dt,
                    &problem,
                    Some(resolved_antenna_zeeman_field(plan, state.time_seconds)),
                )?;
                let display_selection = live.display_selection.map(|get| get());
                let config_revision = display_selection
                    .as_ref()
                    .map(|selection| selection.revision)
                    .unwrap_or(0);
                let (accepted_thermal_context, thermal_context_error) = if final_stats.step > 0 {
                    match accepted_cpu_thermal_capture_context(
                        &problem,
                        final_stats.dt,
                        spin_transport.is_some(),
                        is_direct_minimization,
                    ) {
                        Ok(context) => (context, None),
                        Err(error) => (None, Some(error.message)),
                    }
                } else {
                    (None, None)
                };
                let terminal_spin_transport = spin_transport.as_ref();
                let quantities = field_materialization_quantity_ids();
                let quantities = active_fdm_preview_quantities(
                    crate::dispatch::FdmEngine::CpuReference,
                    plan,
                    &quantities,
                );
                for quantity in &quantities {
                    final_stats
                        .field_materialization_states
                        .retain(|status| status.quantity != *quantity);
                    final_stats.field_materialization_states.push(
                        LiveFieldMaterializationStatus {
                            quantity: (*quantity).to_string(),
                            source_step: final_stats.step,
                            request_revision: config_revision,
                            state: LiveFieldMaterializationState::Pending,
                            error: None,
                        },
                    );
                }
                let terminal_magnetization = flatten_vectors(state.magnetization());
                for quantity in &quantities {
                    let capture_started = Instant::now();
                    let capture_result = if *quantity != "m" {
                        if let Some(error) = thermal_context_error.as_deref() {
                            Err(RunError {
                                message: error.to_string(),
                            })
                        } else {
                            capture_one_active_cpu_field(
                                &mut problem,
                                &state,
                                plan,
                                live.grid,
                                final_stats.step,
                                final_stats.time,
                                accepted_thermal_context,
                                terminal_spin_transport,
                                config_revision,
                                quantity,
                            )
                        }
                    } else {
                        capture_one_active_cpu_field(
                            &mut problem,
                            &state,
                            plan,
                            live.grid,
                            final_stats.step,
                            final_stats.time,
                            accepted_thermal_context,
                            terminal_spin_transport,
                            config_revision,
                            quantity,
                        )
                    };

                    let cached_preview_fields = match capture_result {
                        Ok(field) => {
                            mark_full_fields_materialized(
                                &mut final_stats,
                                std::slice::from_ref(&field),
                            );
                            Some(vec![field])
                        }
                        Err(error) => {
                            eprintln!(
                                "[fullmag-runner] CPU FDM terminal observation quantity {}: {}",
                                quantity, error.message
                            );
                            let source_step = final_stats.step;
                            mark_field_materialization_error(
                                &mut final_stats,
                                quantity,
                                source_step,
                                config_revision,
                                &error.message,
                            );
                            None
                        }
                    };

                    let mut copy_metrics = FieldCopyMetrics::default();
                    copy_metrics.add_f64_payload(&terminal_magnetization);
                    if let Some(field) = cached_preview_fields
                        .as_ref()
                        .and_then(|fields| fields.first())
                    {
                        copy_metrics.add_f64_payload(&field.vector_field_values);
                    }
                    copy_metrics.wall_time_ns = capture_started.elapsed().as_nanos() as u64;
                    live_field_snapshot_metrics.add(copy_metrics);
                    apply_finalization_field_copy_metrics(&mut final_stats, copy_metrics);

                    let _ = (live.on_step)(StepUpdate {
                        coupled_checkpoint: final_frozen_checkpoint
                            .clone()
                            .or_else(|| final_coupled_checkpoint.clone())
                            .or_else(|| final_abm3_checkpoint.clone()),
                        stats: final_stats.clone(),
                        scalar_row_due: true,
                        grid: live.grid,
                        fem_mesh_generation_id: None,
                        magnetization: Some(terminal_magnetization.clone()),
                        preview_field: None,
                        cached_preview_fields,
                        hysteresis_field_m_t: None,
                        hysteresis_point_index: None,
                        hysteresis_settle_step_index: None,
                        hysteresis_settle_step_kind: None,
                        hysteresis_settle_step_method: None,
                        terminal_field_snapshot: true,
                        finished: false,
                        magnetization_carrier: None,
                    });
                }
                if let Some(stats) = steps.last_mut().filter(|stats| {
                    stats.step == step_count
                        && stats.time.to_bits() == state.time_seconds.to_bits()
                }) {
                    *stats = final_stats;
                }
            }
        }
    }

    let final_state_sync = if !is_direct_minimization {
        state_soa
            .as_ref()
            .map(|soa| soa.write_back_to(&mut state))
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let checkpoint_digest = problem
        .transactional_state_digest(&state)
        .map_err(|error| RunError {
            message: format!("CPU FDM transaction checkpoint digest: {error}"),
        })?;
    let accepted_state_snapshot = fdm_cpu_accepted_state_snapshot(
        plan,
        step_count,
        state.time_seconds,
        (!is_direct_minimization && last_solver_dt > 0.0).then_some(last_solver_dt),
        &checkpoint_digest,
        state.magnetization(),
    )?;
    let mut final_provenance = artifacts.provenance_snapshot();
    if let Some(fft_execution) = final_provenance.fdm_fft_execution.as_mut() {
        let telemetry = fft_workspace.telemetry();
        fft_execution.thread_count = Some(telemetry.execution_thread_count);
        fft_execution.runtime_telemetry = Some(FdmFftRuntimeTelemetry {
            schema_version: fullmag_engine::fdm::FDM_FFT_WORKSPACE_TELEMETRY_SCHEMA_VERSION
                .to_string(),
            workspace_lifecycle_revision: telemetry.lifecycle_revision,
            workspace_key_sha256: telemetry.lifecycle_key_sha256,
            plan_creation_time_ns: telemetry.plan_creation_time_ns,
            workspace_bytes: telemetry.workspace_bytes,
            forward_fft_count: telemetry.forward_fft_count,
            inverse_fft_count: telemetry.inverse_fft_count,
            fft_elapsed_time_ns: telemetry.fft_elapsed_time_ns,
        });
    }
    final_provenance.fdm_cpu_step_transaction_telemetry = Some(FdmCpuStepTransactionTelemetry {
        schema_version: "fullmag.fdm.cpu.step_transaction.v3".to_string(),
        accepted_step_count: step_count,
        rejected_attempt_count: cpu_rejected_attempt_count,
        rollback_count: cpu_rollback_count,
        thermal_interval_index: problem.thermal_step(),
        thermal_rng_draws: (problem.temperature > 0.0)
            .then_some(problem.thermal_step())
            .unwrap_or(0),
        accepted_state_publication_count,
        accepted_state_publication_copy_bytes,
        accepted_state_publication_full_field_copy_count,
        final_state_sync_copy_bytes: final_state_sync.copied_bytes,
        final_state_sync_full_field_copy_count: final_state_sync.full_field_copy_count,
        scheduled_field_snapshot_payload_count: scheduled_field_snapshot_metrics.payload_count,
        scheduled_field_snapshot_copy_bytes: scheduled_field_snapshot_metrics.copy_bytes,
        live_field_snapshot_payload_count: live_field_snapshot_metrics.payload_count,
        live_field_snapshot_copy_bytes: live_field_snapshot_metrics.copy_bytes,
        finalization_field_snapshot_payload_count: finalization_field_snapshot_metrics
            .payload_count,
        finalization_field_snapshot_copy_bytes: finalization_field_snapshot_metrics.copy_bytes,
        checkpoint_digest,
    });
    if !is_direct_minimization {
        final_provenance.fdm_cpu_evaluation_telemetry = Some(cpu_evaluation_telemetry);
    }
    artifacts.replace_provenance_synchronously(final_provenance)?;
    let diagnostic_trace = artifacts.take_solver_steps();
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    if let Some(context) = terminal.as_mut() {
        (context.drain_writer)()?;
    }
    let terminal_output_coverage = terminal.as_ref().map(|_| serde_json::json!({
        "schema_version": "fullmag.runner.terminal_output_coverage.v1", "outputs": outputs,
        "origin_s": plan.time_stage.start_time_s,
        "scalar_cursors": scalar_schedules.iter().enumerate().map(|(index, schedule)| serde_json::json!({
            "schedule_index": index, "name": schedule.name, "every_s": schedule.every_seconds,
            "next_time_s": schedule.next_time, "last_sampled_time_s": schedule.last_sampled_time,
        })).collect::<Vec<_>>(),
        "field_cursors": field_schedules.iter().enumerate().map(|(index, schedule)| serde_json::json!({
            "schedule_index": index, "name": schedule.name, "every_s": schedule.every_seconds,
            "next_time_s": schedule.next_time, "last_sampled_time_s": schedule.last_sampled_time,
        })).collect::<Vec<_>>(),
        "default_scalar_trace": default_scalar_trace,
        "terminal_step": step_count, "terminal_time_s": state.time_seconds,
    }));

    let mut status = if paused {
        RunStatus::Paused
    } else if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = if skip_frozen_dynamics && !paused && !cancelled {
        StageCompletionIR {
            status: "completed".to_string(),
            converged: true,
            reason: None,
            metric: None,
            metric_name: Some(
                if plan.relaxation.is_some() || is_direct_minimization {
                    "all_active_dofs_frozen_relaxation"
                } else {
                    "all_active_dofs_frozen_time_advance"
                }
                .to_string(),
            ),
            metric_value: Some(0.0),
            threshold: None,
        }
    } else {
        direct_minimizer_completion.unwrap_or_else(|| {
            crate::relaxation::resolve_stage_completion(
                status,
                plan.relaxation.as_ref(),
                completion_metrics,
            )
        })
    };
    if completion.status == "failed" {
        status = RunStatus::Failed;
    }
    let mut auxiliary_artifacts: Vec<_> = spin_transport
        .as_ref()
        .and_then(FdmSpinTransportWorkflow::accepted)
        .map(|evaluation| {
            let transient = spin_transport
                .as_ref()
                .is_some_and(FdmSpinTransportWorkflow::has_transient);
            let accepted_steps = spin_transport
                .as_ref()
                .map_or(0, FdmSpinTransportWorkflow::accepted_steps);
            let rejected_steps = spin_transport
                .as_ref()
                .map_or(0, FdmSpinTransportWorkflow::rejected_steps);
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema": "fullmag.fdm.spin_transport.accepted.v1",
                "integrator_version": transient.then_some("coupled_imex_ark2.v1"),
                "integrator_implementation_revision": transient.then_some("imex_ars_232_step_doubling.fullmag.v1"),
                "timestep_mode": transient.then_some(if plan.adaptive_timestep.is_some() { "adaptive" } else { "fixed" }),
                "accepted_steps": accepted_steps,
                "rejected_steps": rejected_steps,
                "evaluation": evaluation,
            }))
            .map(|bytes| crate::types::AuxiliaryArtifact {
                relative_path: "transport/spin_transport_accepted.json".to_string(),
                bytes,
            })
            .map_err(|error| RunError {
                message: format!("serializing accepted spin-transport artifact: {error}"),
            })
        })
        .transpose()?
        .into_iter()
        .collect();
    if let Some(trace) = crate::artifacts::solver_diagnostic_trace_artifact(diagnostic_trace) {
        auxiliary_artifacts.push(trace);
    }
    if let Some(coverage) = terminal_output_coverage.filter(|_| status == RunStatus::Completed) {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "solver/terminal_output_coverage.v1.json".into(),
            bytes: serde_json::to_vec(&coverage).map_err(|error| RunError { message: error.to_string() })?,
        });
    }
    if let Some(context) = terminal.as_ref().filter(|_| status == RunStatus::Completed) {
        let clock = crate::ObservationClock { accepted_step: step_count, time_seconds: state.time_seconds,
            dt_seconds: (last_solver_dt > 0.0).then_some(last_solver_dt) };
        let lifecycle = crate::constraints::FrozenOutputLifecycleV1 {
            schema_version: "fullmag.frozen_output_lifecycle.v1".into(),
            frozen_spins: frozen_spins_checkpoint(
                plan, &problem, &state, step_count, state.time_seconds, last_solver_dt,
            )?,
            frozen_activation_set: context.frozen.prepared_activation_set.clone(),
        };
        lifecycle.validate(plan.frozen_spins.as_ref(), clock, state.magnetization())?;
        let bytes = serde_json::to_vec(&lifecycle).map_err(|error| terminal_primary_error(error.to_string()))?;
        crate::constraints::FrozenOutputLifecycleV1::decode(&bytes)?
            .validate(plan.frozen_spins.as_ref(), clock, state.magnetization())?;
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "solver/frozen_output_lifecycle.v1.json".into(), bytes,
        });
        if spin_transport.as_ref().is_some_and(FdmSpinTransportWorkflow::has_transient) {
            let coupled = final_coupled_checkpoint.as_ref()
                .ok_or_else(|| terminal_primary_error("terminal M3 publication has no accepted coupled preimage"))?;
            auxiliary_artifacts.extend(terminal_primary_artifacts(
                plan, &problem, &state, clock, coupled, lifecycle.frozen_spins.as_ref(),
                &context.frozen.prepared_activation_set,
            )?);
        }
    }
    if let Some(checkpoint) = final_coupled_checkpoint {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "transport/coupled_checkpoint.json".to_string(),
            bytes: serde_json::to_vec_pretty(&checkpoint).map_err(|error| RunError {
                message: format!("serializing final coupled M3 checkpoint artifact: {error}"),
            })?,
        });
    }
    if let Some(checkpoint) = final_frozen_checkpoint {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "constraints/frozen_spins_checkpoint.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&checkpoint).map_err(|error| RunError {
                message: format!("serializing Frozen Spins checkpoint artifact: {error}"),
            })?,
        });
    }
    if let Some(checkpoint) = final_abm3_checkpoint {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "solver/fdm_cpu_abm3_checkpoint.v1.json".to_string(),
            bytes: serde_json::to_vec_pretty(&checkpoint).map_err(|error| RunError {
                message: format!("serializing final FDM CPU ABM3 checkpoint artifact: {error}"),
            })?,
        });
    }
    if let Some(snapshot) = accepted_state_snapshot {
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE.to_string(),
            bytes: serde_json::to_vec_pretty(&snapshot).map_err(|error| RunError {
                message: format!("serializing FDM CPU accepted state snapshot: {error}"),
            })?,
        });
    }

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization: state.magnetization().to_vec(),
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts,
        provenance,
    })
}


fn terminal_primary_error(message: impl Into<String>) -> RunError {
    RunError { message: message.into() }
}

fn decode_terminal_preimage<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, RunError> {
    let crate::artifact_json::UnambiguousJson(value) = serde_json::from_slice(bytes)
        .map_err(|error| terminal_primary_error(error.to_string()))?;
    serde_json::from_value(value).map_err(|error| terminal_primary_error(error.to_string()))
}

fn same_primary_vectors(left: &[[f64; 3]], right: &[[f64; 3]]) -> bool {
    left.len() == right.len()
        && left.iter().flatten().zip(right.iter().flatten()).all(|(left, right)|
            left.is_finite() && right.is_finite() && left.to_bits() == right.to_bits())
}

/// Reopen the actual primary preimages through existing engine/transport codecs.
/// This validates a terminal observation; it does not authorize checkpoint resume.
pub fn validate_terminal_primary_package(
    plan: &FdmPlanIR,
    snapshot_bytes: &[u8],
    preimages: &[crate::observation::TerminalPrimaryPreimage],
    expected_magnetization: &[[f64; 3]],
    max_preimage_bytes: u64,
) -> Result<crate::observation::FdmCpuAcceptedStateSnapshotV2, RunError> {
    use crate::observation::{EngineAcceptedPreimageV1, FdmCpuAcceptedStateSnapshotV2,
        FrozenPrimaryPreimageV1, TERMINAL_PRIMARY_ROLES};
    let snapshot = FdmCpuAcceptedStateSnapshotV2::decode_metadata(snapshot_bytes)?;
    if preimages.len() != 4 || max_preimage_bytes == 0 {
        return Err(terminal_primary_error("terminal primary package has invalid cardinality or budget"));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0_u64;
    for raw in preimages {
        if !seen.insert(raw.carrier_id.as_str()) {
            return Err(terminal_primary_error("duplicate terminal primary preimage"));
        }
        let meta = snapshot.primary_carriers.iter().find(|meta| meta.carrier_id == raw.carrier_id)
            .ok_or_else(|| terminal_primary_error("unexpected terminal primary preimage"))?;
        total = total.checked_add(raw.bytes.len() as u64)
            .ok_or_else(|| terminal_primary_error("terminal preimage length overflow"))?;
        if raw.bytes.len() as u64 != meta.byte_count || total > max_preimage_bytes
            || format!("{:x}", Sha256::digest(&raw.bytes)) != meta.preimage_sha256
        {
            return Err(terminal_primary_error("terminal primary raw bytes differ or exceed budget"));
        }
    }
    let bytes = |index: usize| -> Result<&[u8], RunError> {
        preimages.iter().find(|raw| raw.carrier_id == TERMINAL_PRIMARY_ROLES[index].0)
            .map(|raw| raw.bytes.as_slice()).ok_or_else(|| terminal_primary_error("terminal role missing"))
    };
    let engine: EngineAcceptedPreimageV1 = decode_terminal_preimage(bytes(0)?)?;
    if engine.schema_version != "fullmag.fdm.engine-accepted-preimage.v1"
        || !engine.thermal_dt_s.is_finite() || engine.thermal_dt_s <= 0.0
        || engine.solver.time_seconds.to_bits() != snapshot.clock.time_seconds.to_bits()
        || !same_primary_vectors(&engine.solver.magnetization, expected_magnetization)
    {
        return Err(terminal_primary_error("terminal engine preimage differs from accepted frame"));
    }
    let mut problem = build_reference_problem(plan)?;
    let mut state = problem.new_state(vec![[0.0; 3]; expected_magnetization.len()])
        .map_err(|error| terminal_primary_error(error.to_string()))?;
    problem.thermal_seed = engine.thermal_seed;
    problem.thermal_dt = engine.thermal_dt_s;
    problem.restore_thermal_step(engine.thermal_step);
    state.restore_solver_checkpoint(engine.solver)
        .map_err(|error| terminal_primary_error(error.to_string()))?;
    let engine_digest = problem.transactional_state_digest(&state)
        .map_err(|error| terminal_primary_error(error.to_string()))?;

    let coupled: FdmCoupledCheckpoint = decode_terminal_preimage(bytes(1)?)?;
    super::spin_transport::validate_complete_coupled_checkpoint(&coupled, expected_magnetization.len())?;
    if coupled.time_s.to_bits() != snapshot.clock.time_seconds.to_bits()
        || snapshot.clock.dt_seconds.map(f64::to_bits) != Some(coupled.previous_dt_s.to_bits())
        || coupled.accepted_steps != snapshot.clock.accepted_step
        || coupled.thermal_seed != engine.thermal_seed || coupled.thermal_counter != engine.thermal_step
        || !same_primary_vectors(&coupled.magnetization, expected_magnetization)
    {
        return Err(terminal_primary_error("terminal M3 history differs from accepted frame"));
    }
    let coupled_digest = format!("sha256:{}", coupled.payload_sha256);
    let mut workflow = FdmSpinTransportWorkflow::from_plan(plan)?
        .filter(FdmSpinTransportWorkflow::has_transient)
        .ok_or_else(|| terminal_primary_error("terminal primary package requires an M3 plan"))?;
    workflow.restore_coupled_checkpoint(coupled)?;

    let frozen: FrozenPrimaryPreimageV1 = decode_terminal_preimage(bytes(2)?)?;
    if frozen.schema_version != "fullmag.fdm.frozen-primary-preimage.v1"
        || frozen.frozen_spins.is_some() != plan.frozen_spins.is_some()
    {
        return Err(terminal_primary_error("terminal frozen preimage/plan presence differs"));
    }
    let activation: crate::constraints::FrozenSpinsActivationSet = decode_terminal_preimage(bytes(3)?)?;
    if let Some(child) = &frozen.frozen_spins {
        child.validate_for_plan(plan.frozen_spins.as_ref().expect("presence checked"))
            .map_err(|error| terminal_primary_error(error.to_string()))?;
        if child.step != snapshot.clock.accepted_step
            || child.time_s.to_bits() != snapshot.clock.time_seconds.to_bits()
            || snapshot.clock.dt_seconds.map(f64::to_bits) != Some(child.dt.to_bits())
            || !same_primary_vectors(&child.magnetization, expected_magnetization)
            || child.constraint_activation_epochs != activation.constraint_activation_epochs
            || child.active_constraint_ids != activation.active_constraint_ids
            || child.resolved_constraint_set_revision != activation.resolved_constraint_set_revision
        {
            return Err(terminal_primary_error("terminal frozen child differs from full activation history"));
        }
    } else if !activation.active_constraint_ids.is_empty() {
        return Err(terminal_primary_error("inactive frozen child has active constraints"));
    }
    if activation.constraint_activation_epochs.iter().any(|(id, epoch)| id.trim().is_empty() || *epoch == 0)
        || activation.active_constraint_ids.iter().any(|id| !activation.constraint_activation_epochs.contains_key(id))
        || (activation.resolved_constraint_set_revision == 0 && !activation.constraint_activation_epochs.is_empty())
    {
        return Err(terminal_primary_error("terminal historical activation set is invalid"));
    }
    let frozen_digest = format!("sha256:{}", fullmag_session::canonical_json_sha256(
        &serde_json::to_value(&frozen).map_err(|error| terminal_primary_error(error.to_string()))?));
    let activation_digest = format!("sha256:{}", fullmag_session::canonical_json_sha256(
        &serde_json::to_value(&activation).map_err(|error| terminal_primary_error(error.to_string()))?));
    for (role, expected) in TERMINAL_PRIMARY_ROLES.iter().zip([
        engine_digest, coupled_digest, frozen_digest, activation_digest,
    ]) {
        if snapshot.primary_carriers.iter().find(|meta| meta.carrier_id == role.0)
            .is_none_or(|meta| meta.value_digest != expected)
        {
            return Err(terminal_primary_error("terminal semantic carrier differs from decoded preimage"));
        }
    }
    if crate::observation::magnetization_digest_f64be(expected_magnetization)
        .map_err(|error| terminal_primary_error(error.to_string()))? != snapshot.magnetization_digest
    {
        return Err(terminal_primary_error("terminal magnetization digest differs"));
    }
    Ok(snapshot)
}

fn terminal_primary_artifacts(
    plan: &FdmPlanIR,
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    clock: crate::ObservationClock,
    coupled: &serde_json::Value,
    frozen: Option<&FrozenSpinsCheckpointV1>,
    activation: &crate::constraints::FrozenSpinsActivationSet,
) -> Result<Vec<crate::types::AuxiliaryArtifact>, RunError> {
    use crate::observation::{EngineAcceptedPreimageV1, FdmCpuAcceptedStateSnapshotV2,
        FrozenPrimaryPreimageV1, TerminalPrimaryPreimage, TERMINAL_PRIMARY_ROLES};
    let engine = EngineAcceptedPreimageV1 {
        schema_version: "fullmag.fdm.engine-accepted-preimage.v1".into(),
        solver: state.solver_checkpoint(), thermal_seed: problem.thermal_seed,
        thermal_step: problem.thermal_step(), thermal_dt_s: problem.thermal_dt,
    };
    let frozen = FrozenPrimaryPreimageV1 {
        schema_version: "fullmag.fdm.frozen-primary-preimage.v1".into(),
        frozen_spins: frozen.cloned(),
    };
    let engine_bytes = serde_json::to_vec(&engine).map_err(|error| terminal_primary_error(error.to_string()))?;
    let coupled_bytes = serde_json::to_vec(coupled).map_err(|error| terminal_primary_error(error.to_string()))?;
    let frozen_bytes = serde_json::to_vec(&frozen).map_err(|error| terminal_primary_error(error.to_string()))?;
    let activation_bytes = serde_json::to_vec(activation).map_err(|error| terminal_primary_error(error.to_string()))?;
    let raw = vec![engine_bytes, coupled_bytes, frozen_bytes, activation_bytes];
    let preimages: Vec<_> = TERMINAL_PRIMARY_ROLES.iter().zip(raw).map(|(role, bytes)|
        TerminalPrimaryPreimage { carrier_id: role.0.into(), bytes }).collect();
    let values = [
        problem.transactional_state_digest(state).map_err(|error| terminal_primary_error(error.to_string()))?,
        format!("sha256:{}", coupled.get("payload_sha256").and_then(serde_json::Value::as_str)
            .ok_or_else(|| terminal_primary_error("M3 preimage hash missing"))?),
        format!("sha256:{}", fullmag_session::canonical_json_sha256(&serde_json::to_value(&frozen)
            .map_err(|error| terminal_primary_error(error.to_string()))?)),
        format!("sha256:{}", fullmag_session::canonical_json_sha256(&serde_json::to_value(activation)
            .map_err(|error| terminal_primary_error(error.to_string()))?)),
    ];
    let snapshot = FdmCpuAcceptedStateSnapshotV2::from_terminal_preimages(
        clock, state.magnetization(), &preimages, &values,
    )?;
    let snapshot_bytes = serde_json::to_vec(&snapshot).map_err(|error| terminal_primary_error(error.to_string()))?;
    let raw_size = preimages.iter().try_fold(0_u64, |size, raw| size.checked_add(raw.bytes.len() as u64))
        .ok_or_else(|| terminal_primary_error("terminal raw byte count overflow"))?;
    let decoded = validate_terminal_primary_package(plan, &snapshot_bytes, &preimages, state.magnetization(), raw_size)?;
    if decoded.clock.time_seconds.to_bits() != clock.time_seconds.to_bits()
        || decoded.clock.dt_seconds.map(f64::to_bits) != clock.dt_seconds.map(f64::to_bits)
    {
        return Err(terminal_primary_error("terminal clock serialization changed accepted bits"));
    }
    let mut artifacts = vec![crate::types::AuxiliaryArtifact {
        relative_path: crate::observation::FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE_V2.into(), bytes: snapshot_bytes,
    }];
    artifacts.extend(TERMINAL_PRIMARY_ROLES.iter().zip(preimages).map(|(role, raw)|
        crate::types::AuxiliaryArtifact { relative_path: role.2.into(), bytes: raw.bytes }));
    Ok(artifacts)
}

fn frozen_spins_checkpoint_value(
    plan: &FdmPlanIR,
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    step: u64,
    time_s: f64,
    dt: f64,
) -> Result<Option<serde_json::Value>, RunError> {
    frozen_spins_checkpoint(plan, problem, state, step, time_s, dt)?
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| RunError {
            message: format!("serializing Frozen Spins checkpoint state: {error}"),
        })
}

fn frozen_spins_checkpoint(
    plan: &FdmPlanIR,
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    step: u64,
    time_s: f64,
    dt: f64,
) -> Result<Option<FrozenSpinsCheckpointV1>, RunError> {
    let (Some(frozen_plan), Some(frozen_state)) =
        (plan.frozen_spins.as_ref(), problem.frozen_spins())
    else {
        return Ok(None);
    };
    let checkpoint = FrozenSpinsCheckpointV1::from_runtime(
        frozen_plan,
        frozen_state,
        state.magnetization(),
        step,
        time_s,
        dt,
        "fdm_cpu_reference",
        "cpu",
        "double",
    )
    .map_err(|error| RunError {
        message: format!("serializing Frozen Spins checkpoint state: {error}"),
    })?
    .with_problem_sha256(fdm_abm3_plan_sha256(plan)?);
    Ok(Some(checkpoint))
}

fn fdm_step_evaluation_request(
    plan: &FdmPlanIR,
    predicted_time: f64,
    scalar_schedules: &[OutputSchedule],
    live: Option<&LiveStepConsumer>,
) -> EvaluationRequest {
    let clock = FieldScheduleClock::for_fdm(plan).at_origin(plan.time_stage.start_time_s);
    let scalar_output_due = scalar_schedules
        .iter()
        .any(|schedule| clock.output_due(schedule, predicted_time));
    let relaxation_needs_energy = plan
        .relaxation
        .as_ref()
        .is_some_and(|control| control.stop.energy_tolerance_j.is_some());

    if scalar_output_due || relaxation_needs_energy || live.is_some() {
        EvaluationRequest::Full
    } else {
        EvaluationRequest::Minimal
    }
}

fn step_reference_fdm_problem(
    problem: &ExchangeLlgProblem,
    state: &mut ExchangeLlgState,
    state_soa: &mut Option<ExchangeLlgStateSoA>,
    dt_step: f64,
    fft_workspace: &mut FftWorkspace,
    integrator_bufs: &mut IntegratorBuffers,
    evaluation: EvaluationRequest,
) -> Result<(StepReport, fullmag_engine::FdmCpuStateCopyTelemetry), EngineError> {
    if state_soa.is_none() && problem.soa_fast_path_supported() {
        *state_soa = Some(state.to_soa());
    }

    if let Some(soa) = state_soa.as_mut() {
        let report = problem.step_soa_with_buffers_evaluation(
            soa,
            dt_step,
            fft_workspace,
            integrator_bufs,
            evaluation,
        )?;
        let state_copy = soa.publish_accepted_to(state);
        Ok((report, state_copy))
    } else {
        problem
            .step_with_buffers_evaluation(
                state,
                dt_step,
                fft_workspace,
                integrator_bufs,
                evaluation,
            )
            .map(|report| (report, Default::default()))
    }
}

#[cfg(test)]
pub(crate) fn llg_configure_pulse_test_plan(plan: &mut FdmPlanIR) {
    let drive = fullmag_ir::RegionalFieldDriveIR {
        id: "pulse".into(), name: "Pulse".into(),
        kind: fullmag_ir::FieldDriveKindIR::Regional, enabled: true,
        target: fullmag_ir::FieldTargetIR::Global {},
        amplitude_b_t: 2500.0, direction: [0.0, 0.0, 1.0],
        spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
        waveform: fullmag_ir::TimeDependenceIR::Pulse { t_on: 0.8e-18, t_off: 1.2e-18 },
        time_origin: fullmag_ir::FieldTimeOriginIR::Absolute,
        activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {}, migration: None,
    };
    plan.enable_exchange = false;
    plan.enable_demag = false;
    plan.external_field = None;
    plan.static_external_field_xyz = None;
    plan.material.damping = 0.1;
    plan.integrator = Some(IntegratorChoice::Rk45);
    plan.fixed_timestep = Some(2.0e-18);
    plan.adaptive_timestep = None;
    plan.field_drives = vec![drive.clone()];
    plan.regional_field_drive_bases = vec![fullmag_ir::ResolvedRegionalFieldDriveBasisIR {
        drive, field_xyz: vec![[0.0, 0.0, 2.0e9]; plan.initial_magnetization.len()],
        projection_signature: "test".into(),
    }];
}

#[cfg(test)]
pub(crate) fn llg_assert_pulse_phase(plan: &FdmPlanIR, magnetization: &[[f64; 3]]) {
    let alpha = plan.material.damping;
    let phase = plan.gyromagnetic_ratio * 2.0e9 * (1.2e-18 - 0.8e-18) / (1.0 + alpha * alpha);
    let damping = alpha * phase;
    let expected = [phase.cos() / damping.cosh(), phase.sin() / damping.cosh(), damping.tanh()];
    for m in magnetization {
        for (actual, expected) in m.iter().zip(expected) {
            assert!((actual - expected).abs() < 2.0e-13, "{m:?} vs {expected}");
        }
    }
}

/// Physical drive boundaries use the solver clock and are never coalesced
/// with output deadlines. Output streams observe accepted states independently.
pub(crate) fn cpu_physical_event_schedule(
    plan: &FdmPlanIR,
    start_s: f64,
    waveform_origin_s: f64,
    end_s: f64,
) -> crate::time_events::TimeEventSchedule {
    let mut schedule = crate::time_events::build_resolved_stage_event_schedule_with_origin(
        &plan.field_drives, &plan.solved_antenna_drive_bases, start_s,
        waveform_origin_s, end_s, &[], 0.0,
    );
    crate::time_events::extend_absolute_time_expression_events(
        &mut schedule, plan.slonczewski_time_expression.as_ref(), start_s, end_s,
    );
    if plan.has_oersted_cylinder && plan.oersted_time_dep_kind == 2 {
        schedule.times_s.extend([plan.oersted_time_dep_t_on, plan.oersted_time_dep_t_off]
            .into_iter().filter(|&t| t.is_finite() && t > start_s && t < end_s));
        schedule.times_s.sort_by(f64::total_cmp);
        schedule.times_s.dedup();
    }
    schedule
}

/// Keep ordinary output-aligned steps when legal. A sampling deadline cannot
/// authorize a subminimum adaptive interval.
pub(crate) fn cpu_output_capped_proposal(
    plan: &FdmPlanIR,
    current_s: f64,
    proposed_s: f64,
    output_events: &[f64],
) -> f64 {
    let capped = crate::time_events::cap_timestep_to_next_event(
        current_s, proposed_s, output_events,
        if plan.slonczewski_time_expression.is_some() {
            0.0
        } else {
            crate::schedules::OUTPUT_TIME_TOLERANCE
        },
    );
    if plan.adaptive_timestep.as_ref().is_some_and(|policy| capped < policy.dt_min) {
        proposed_s
    } else {
        capped
    }
}

/// Clip to a physical boundary. An interior switch must be reachable within
/// the adaptive bounds. Only the physical end may use RK45's short exception.
pub(crate) fn cpu_physical_step(
    plan: &FdmPlanIR,
    current_s: f64,
    proposed_s: f64,
    next_s: f64,
    stage_end_s: f64,
) -> Result<f64, RunError> {
    if !current_s.is_finite() || !proposed_s.is_finite() || proposed_s <= 0.0 {
        return Err(RunError { message: "FDM physical interval must be finite and positive".into() });
    }
    // An unbounded relaxation has no physical end after its last drive edge.
    if next_s == f64::INFINITY {
        return Ok(proposed_s);
    }
    let remaining = next_s - current_s;
    if !remaining.is_finite() || remaining <= 0.0 || !proposed_s.is_finite() || proposed_s <= 0.0 {
        return Err(RunError { message: "FDM physical interval must be finite and positive".into() });
    }
    let mut dt = proposed_s.min(remaining);
    if let Some(policy) = plan.adaptive_timestep.as_ref() {
        let terminal = next_s == stage_end_s;
        if dt < policy.dt_min && !(terminal && plan.integrator == Some(IntegratorChoice::Rk45) && dt == remaining) {
            return Err(RunError { message: format!(
                "FDM cannot reach physical boundary {next_s:e} s from {current_s:e} s within dt_min={:e} s",
                policy.dt_min,
            ) });
        }
        let remainder = remaining - dt;
        if remainder > 0.0 && remainder < policy.dt_min
            && (!terminal || plan.integrator != Some(IntegratorChoice::Rk45))
        {
            let max_dt = policy.dt_max.unwrap_or(f64::INFINITY);
            let half = 0.5 * remaining;
            dt = if remaining <= max_dt {
                remaining
            } else if half >= policy.dt_min && half <= max_dt {
                half
            } else {
                return Err(RunError { message: format!(
                    "FDM cannot partition the interval to physical boundary {next_s:e} s"
                ) });
            };
        }
    }
    if current_s + dt <= current_s {
        return Err(RunError { message: format!("FDM step of {dt} s cannot advance from {current_s} s") });
    }
    Ok(dt)
}

pub(crate) fn should_use_rk45_hard_endpoint_step(
    integrator: Option<IntegratorChoice>,
    adaptive: Option<&AdaptiveTimeStepIR>,
    is_physical_time_evolution: bool,
    has_transport_step_end: bool,
    has_time_expression: bool,
    remaining_s: f64,
    dt_step_s: f64,
) -> bool {
    let Some(policy) = adaptive else {
        return false;
    };
    let is_subminimum_stage_endpoint = remaining_s < policy.dt_min && dt_step_s == remaining_s;
    let is_subminimum_expression_interval = has_time_expression && dt_step_s < policy.dt_min;
    is_physical_time_evolution
        && !has_transport_step_end
        && integrator.unwrap_or(IntegratorChoice::Heun) == IntegratorChoice::Rk45
        && remaining_s.is_finite()
        && remaining_s > 0.0
        && (is_subminimum_stage_endpoint || is_subminimum_expression_interval)
}

fn step_reference_fdm_problem_to_hard_endpoint(
    problem: &ExchangeLlgProblem,
    state: &mut ExchangeLlgState,
    state_soa: &mut Option<ExchangeLlgStateSoA>,
    endpoint_time_s: f64,
    fft_workspace: &mut FftWorkspace,
    integrator_bufs: &mut IntegratorBuffers,
    evaluation: EvaluationRequest,
) -> Result<(StepReport, fullmag_engine::FdmCpuStateCopyTelemetry), EngineError> {
    if state_soa.is_none() && problem.soa_fast_path_supported() {
        *state_soa = Some(state.to_soa());
    }

    if let Some(soa) = state_soa.as_mut() {
        let report = problem.step_rk45_soa_to_hard_endpoint_with_buffers_evaluation(
            soa,
            endpoint_time_s,
            fft_workspace,
            integrator_bufs,
            evaluation,
        )?;
        let state_copy = soa.publish_accepted_to(state);
        Ok((report, state_copy))
    } else {
        problem
            .step_rk45_to_hard_endpoint_with_buffers_evaluation(
                state,
                endpoint_time_s,
                fft_workspace,
                integrator_bufs,
                evaluation,
            )
            .map(|report| (report, Default::default()))
    }
}

fn infer_direct_minimizer_completion(
    control: &RelaxationControlIR,
    converged: bool,
    steps_taken: u64,
    numerical_stagnation: bool,
    numerical_error: bool,
    final_energy_plateau_range_j: Option<f64>,
    final_max_torque: f64,
) -> StageCompletionIR {
    let max_steps_hit = control
        .stop
        .max_steps
        .is_some_and(|limit| steps_taken >= limit);
    let status = if numerical_error || (!converged && !max_steps_hit && !numerical_stagnation) {
        RunStatus::Failed
    } else {
        RunStatus::Completed
    };
    crate::relaxation::resolve_stage_completion(
        status,
        Some(control),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: final_max_torque.is_finite().then_some(final_max_torque),
            torque_confirmed: converged,
            accepted_energy_plateau_range_j: final_energy_plateau_range_j
                .map(|value| crate::relaxation::EnergyPlateauRangeJ { value }),
            steps: steps_taken,
            relaxation_time_s: None,
            numerical_stagnation,
        },
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct FieldCopyMetrics {
    payload_count: u64,
    copy_bytes: u64,
    wall_time_ns: u64,
}

impl FieldCopyMetrics {
    fn add(&mut self, other: Self) {
        self.payload_count = self.payload_count.saturating_add(other.payload_count);
        self.copy_bytes = self.copy_bytes.saturating_add(other.copy_bytes);
        self.wall_time_ns = self.wall_time_ns.saturating_add(other.wall_time_ns);
    }

    fn from_f64_payload(values: &[f64], wall_time_ns: u64) -> Self {
        Self {
            payload_count: 1,
            copy_bytes: (values.len() as u64).saturating_mul(std::mem::size_of::<f64>() as u64),
            wall_time_ns,
        }
    }

    fn add_f64_payload(&mut self, values: &[f64]) {
        self.payload_count = self.payload_count.saturating_add(1);
        self.copy_bytes = self.copy_bytes.saturating_add(
            (values.len() as u64).saturating_mul(std::mem::size_of::<f64>() as u64),
        );
    }
}

#[cfg(any(feature = "cuda", feature = "fem-gpu"))]
struct PendingDirectMinimizerSample {
    step: u64,
    magnetization: Vec<Vector3>,
    accepted_step_m_per_a: Option<f64>,
    line_search_backtracks: u64,
    energy_evaluations: u64,
    field_evaluations: u64,
    fields: Vec<String>,
    scalar: bool,
}

#[cfg(any(feature = "cuda", feature = "fem-gpu"))]
struct FdmCpuDirectMinimizerAutosaveObserver<'a> {
    problem: &'a ExchangeLlgProblem,
    source_state: ExchangeLlgState,
    artifacts: &'a mut ArtifactRecorder,
    steps: &'a mut Vec<StepStats>,
    antenna_field: Option<Vec<Vector3>>,
    pending: Option<PendingDirectMinimizerSample>,
    next_fields: Vec<String>,
    next_scalar: bool,
    terminal_fields: Vec<String>,
    vortex_context: Option<(
        &'a FdmPlanIR,
        fullmag_engine::mtj_observables::VortexTrackerConfig,
    )>,
}

#[cfg(any(feature = "cuda", feature = "fem-gpu"))]
impl<'a> FdmCpuDirectMinimizerAutosaveObserver<'a> {
    fn new(
        problem: &'a ExchangeLlgProblem,
        state: &ExchangeLlgState,
        antenna_field: Option<Vec<Vector3>>,
        artifacts: &'a mut ArtifactRecorder,
        steps: &'a mut Vec<StepStats>,
    ) -> Self {
        Self {
            problem,
            source_state: state.clone(),
            artifacts,
            steps,
            antenna_field,
            pending: None,
            next_fields: Vec::new(),
            next_scalar: false,
            terminal_fields: Vec::new(),
            vortex_context: None,
        }
    }

    fn with_vortex_context(
        mut self,
        plan: &'a FdmPlanIR,
        config: Option<fullmag_engine::mtj_observables::VortexTrackerConfig>,
    ) -> Self {
        if let Some(cfg) = config {
            self.vortex_context = Some((plan, cfg));
        }
        self
    }

    fn take_terminal_fields(&mut self) -> Vec<String> {
        std::mem::take(&mut self.terminal_fields)
    }

    fn publish_intermediate(
        &mut self,
        pending: PendingDirectMinimizerSample,
    ) -> Result<(), RunError> {
        let mut sampled_state = self.source_state.clone();
        sampled_state
            .restore_exact_checkpoint(
                pending.magnetization,
                self.source_state.time_seconds,
            )
            .map_err(|error| RunError {
                message: format!("restoring accepted direct-minimizer sample: {error}"),
            })?;
        let observables = observe_state_with_antenna_field(
            self.problem,
            &sampled_state,
            self.antenna_field.clone(),
        )?;
        let mut stats = make_step_stats(
            pending.step,
            sampled_state.time_seconds,
            0.0,
            0,
            &observables,
            self.problem,
        );
        stats.pseudo_time_s = None;
        let direct_metrics = stats
            .per_object_scalars
            .entry("free".to_string())
            .or_default();
        if let Some(step_size) = pending.accepted_step_m_per_a {
            direct_metrics.insert("accepted_step_m_per_A".to_string(), step_size);
        }
        direct_metrics.insert(
            "line_search_backtracks".to_string(),
            pending.line_search_backtracks as f64,
        );
        direct_metrics.insert(
            "energy_evaluations".to_string(),
            pending.energy_evaluations as f64,
        );
        direct_metrics.insert(
            "field_evaluations".to_string(),
            pending.field_evaluations as f64,
        );
        direct_metrics.insert("rhs_evaluations".to_string(), 0.0);
        direct_metrics.insert("accepted_steps".to_string(), pending.step as f64);

        let mut copy_metrics = FieldCopyMetrics::default();
        let mut direct_fields = DirectFieldSnapshotCache::new(self.problem, &sampled_state);
        for name in pending.fields {
            let (snapshot, metrics) =
                direct_fields.scheduled_snapshot(name, pending.step, 0.0, Some(&observables))?;
            copy_metrics.add(metrics);
            self.artifacts.record_field_snapshot(snapshot)?;
        }
        apply_step_field_copy_metrics(&mut stats, copy_metrics);

        if pending.scalar {
            if let Some((plan, ref cfg)) = self.vortex_context {
                stats.vortex_core = Some(evaluate_single_grid_cpu_vortex_core(
                    plan,
                    self.problem,
                    &sampled_state,
                    &observables,
                    cfg,
                ));
            }
            self.artifacts.record_scalar(&stats)?;
            self.steps.push(stats);
        }
        Ok(())
    }
}

#[cfg(any(feature = "cuda", feature = "fem-gpu"))]
impl DirectMinimizerAcceptedStateObserver for FdmCpuDirectMinimizerAutosaveObserver<'_> {
    fn wants_sample(&mut self, accepted_step: u64, final_sample: bool) -> bool {
        self.next_fields.clear();
        self.next_scalar = false;

        // The activation state is captured by the ordinary initial-output
        // path before the minimizer starts. Never ask it to resample step 0.
        if final_sample {
            return self.pending.is_some();
        }
        if accepted_step == 0 {
            return self.pending.is_some();
        }

        self.next_fields = self.artifacts.due_accepted_step_fields(accepted_step, false);
        let table_due = self.artifacts.has_accepted_step_table()
            && self.artifacts.accepted_step_table_due(accepted_step);
        let scalar_already_recorded = self.steps.last().is_some_and(|stats| {
            stats.step == accepted_step && same_time(stats.time, self.source_state.time_seconds)
        });
        self.next_scalar = table_due && !scalar_already_recorded;
        self.pending.is_some() || !self.next_fields.is_empty() || self.next_scalar
    }

    fn capture(&mut self, sample: DirectMinimizerAcceptedSample<'_>) -> Result<(), RunError> {
        if sample.final_sample {
            // The existing terminal path publishes the normalized final state.
            // Preserve terminal cadence names for that path, but never publish
            // the minimizer's pre-normalization terminal magnetization here.
            if let Some(pending) = self.pending.take() {
                self.terminal_fields = pending.fields;
            }
            self.next_fields.clear();
            self.next_scalar = false;
            return Ok(());
        }

        if let Some(pending) = self.pending.take() {
            self.publish_intermediate(pending)?;
        }
        if !self.next_fields.is_empty() || self.next_scalar {
            self.pending = Some(PendingDirectMinimizerSample {
                step: sample.step,
                magnetization: sample.magnetization.to_vec(),
                accepted_step_m_per_a: sample.accepted_step_m_per_a,
                line_search_backtracks: sample.line_search_backtracks,
                energy_evaluations: sample.energy_evaluations,
                field_evaluations: sample.field_evaluations,
                fields: std::mem::take(&mut self.next_fields),
                scalar: std::mem::take(&mut self.next_scalar),
            });
        }
        Ok(())
    }
}

fn flatten_field_snapshot(values: Vec<Vector3>) -> (Vec<f64>, FieldCopyMetrics) {
    let started = Instant::now();
    let values = FieldSnapshot::flatten_vec3(values);
    let metrics = FieldCopyMetrics::from_f64_payload(&values, started.elapsed().as_nanos() as u64);
    (values, metrics)
}

fn apply_step_field_copy_metrics(stats: &mut StepStats, metrics: FieldCopyMetrics) {
    stats.field_copy_bytes = stats.field_copy_bytes.saturating_add(metrics.copy_bytes);
    stats.field_copy_wall_time_ns = stats
        .field_copy_wall_time_ns
        .saturating_add(metrics.wall_time_ns);
}

fn apply_finalization_field_copy_metrics(stats: &mut StepStats, metrics: FieldCopyMetrics) {
    stats.finalization_field_copy_bytes = stats
        .finalization_field_copy_bytes
        .saturating_add(metrics.copy_bytes);
    stats.finalization_field_copy_wall_time_ns = stats
        .finalization_field_copy_wall_time_ns
        .saturating_add(metrics.wall_time_ns);
}

fn evaluate_single_grid_cpu_vortex_core(
    plan: &FdmPlanIR,
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    observables: &crate::types::StateObservables,
    config: &fullmag_engine::mtj_observables::VortexTrackerConfig,
) -> fullmag_quantities::step_data::VortexCoreObservablesRow {
    let view = fullmag_engine::mtj_observables::VortexLayerFieldView {
        grid: [
            plan.grid.cells[0] as usize,
            plan.grid.cells[1] as usize,
            plan.grid.cells[2] as usize,
        ],
        cell_size_m: plan.cell_size,
        origin_xy_m: [plan.origin_m[0], plan.origin_m[1]],
        ms_apm: problem.material.saturation_magnetisation,
        m: &observables.magnetization,
        active_mask: problem.active_mask.as_deref(),
        e_total_j_per_m3: None,
        h_ex_apm: Some(&observables.exchange_field),
        h_demag_apm: Some(&observables.demag_field),
        external_field_apm: problem.terms.external_field,
        uniaxial_anisotropy: problem.terms.uniaxial_anisotropy.clone(),
        ms_field: problem.ms_field.as_deref(),
        ku1_field: problem.ku1_field.as_deref(),
        ku2_field: problem.ku2_field.as_deref(),
        anisotropy_axis_field: problem.anisotropy_axis_field.as_deref(),
        cubic_anisotropy: problem.terms.cubic_anisotropy.clone(),
        h_dmi_apm: Some(&observables.dmi_field),
        h_rotated_dmi_apm: Some(&observables.rotated_dmi_field),
    };
    let obs = fullmag_engine::mtj_observables::evaluate_vortex_core_observables(
        &view,
        config,
        state.time_seconds,
    );
    crate::fdm::multilayer::vortex_core_row_from_engine(&obs)
}

#[cfg(test)]
fn record_due_outputs(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    antenna_field: Option<Vec<Vector3>>,
    step: u64,
    solver_dt: f64,
    wall_time_ns: u64,
    step_report: Option<&StepReport>,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<FieldCopyMetrics, RunError> {
    record_due_outputs_with_extra_fields(
        problem,
        state,
        antenna_field,
        step,
        solver_dt,
        wall_time_ns,
        step_report,
        scalar_schedules,
        field_schedules,
        steps,
        artifacts,
        &[],
        false,
    )
}

#[cfg(test)]
fn record_due_outputs_with_extra_fields(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    antenna_field: Option<Vec<Vector3>>,
    step: u64,
    solver_dt: f64,
    wall_time_ns: u64,
    step_report: Option<&StepReport>,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
    extra_field_names: &[String],
    force_initial_scalar: bool,
) -> Result<FieldCopyMetrics, RunError> {
    record_due_outputs_with_extra_fields_and_vortex(
        problem,
        state,
        antenna_field,
        step,
        solver_dt,
        wall_time_ns,
        step_report,
        scalar_schedules,
        field_schedules,
        steps,
        artifacts,
        extra_field_names,
        force_initial_scalar,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn record_due_outputs_with_extra_fields_and_vortex(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    antenna_field: Option<Vec<Vector3>>,
    step: u64,
    solver_dt: f64,
    wall_time_ns: u64,
    step_report: Option<&StepReport>,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
    extra_field_names: &[String],
    force_initial_scalar: bool,
    plan: Option<&FdmPlanIR>,
    vortex_cfg: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<FieldCopyMetrics, RunError> {
    let mut copy_metrics = FieldCopyMetrics::default();
    let clock = plan.map(|plan| {
        FieldScheduleClock::for_fdm(plan).at_origin(plan.time_stage.start_time_s)
    }).unwrap_or_else(|| {
        FieldScheduleClock::for_mechanics(problem.terms.magnetoelastic.is_some())
    });
    let scalar_due = force_initial_scalar || scalar_schedules
        .iter()
        .any(|schedule| clock.output_due(schedule, state.time_seconds));
    let mut due_field_names = field_schedules
        .iter().enumerate()
        .filter(|(_, schedule)| clock.output_due(schedule, state.time_seconds))
        .map(|(index, schedule)| (Some(index), schedule.name.clone()))
        .collect::<Vec<_>>();
    let has_due_fields = !due_field_names.is_empty();
    for name in extra_field_names {
        let already_sampled = field_schedules.iter().any(|schedule| {
            schedule.name == *name
                && schedule
                    .last_sampled_time
                    .is_some_and(|sampled_time| {
                        if clock.is_mechanical() {
                            sampled_time == state.time_seconds
                        } else {
                            same_time(sampled_time, state.time_seconds)
                        }
                    })
        });
        if !already_sampled && !due_field_names.iter().any(|(_, due_name)| due_name == name) {
            due_field_names.push((None, name.clone()));
        }
    }

    if !scalar_due && due_field_names.is_empty() {
        return Ok(copy_metrics);
    }
    artifacts.record_history_schedule_causes(step, state.time_seconds, "scalar", scalar_schedules)?;


    if due_field_names
        .iter()
        .all(|(_, name)| scheduled_direct_field_available(name))
        && (!scalar_due || (step_report.is_some() && vortex_cfg.is_none()))
    {
        if let Some(report) = step_report.filter(|_| scalar_due) {
            let stats = make_step_stats_from_report(
                step,
                report,
                wall_time_ns,
                state.magnetization(),
                problem,
            );
            artifacts.record_scalar(&stats)?;
            steps.push(stats);
            clock.advance_outputs(scalar_schedules, state.time_seconds);
        }

        let mut direct_fields = DirectFieldSnapshotCache::new_with_source_fields(
            problem,
            state,
            None,
            antenna_field.as_deref(),
            None,
        );
        for (schedule_index, name) in due_field_names {
            if let Some(schedule_index) = schedule_index {
                artifacts.record_history_field_cause(
                    step,
                    state.time_seconds,
                    schedule_index,
                    &name,
                )?;
            }
            let (snapshot, field_metrics) =
                direct_fields.scheduled_snapshot(name, step, solver_dt, None)?;
            copy_metrics.add(field_metrics);
            artifacts.record_field_snapshot(snapshot)?;
        }
        if has_due_fields {
            clock.advance_outputs(field_schedules, state.time_seconds);
        }
        if let Some(stats) = steps
            .last_mut()
            .filter(|stats| same_time(stats.time, state.time_seconds))
        {
            apply_step_field_copy_metrics(stats, copy_metrics);
        }
        return Ok(copy_metrics);
    }

    let observables = observe_state_with_antenna_field(problem, state, antenna_field)?;

    if scalar_due {
        let mut stats = make_step_stats(
            step,
            state.time_seconds,
            solver_dt,
            wall_time_ns,
            &observables,
            problem,
        );
        if let (Some(plan), Some(cfg)) = (plan, vortex_cfg) {
            stats.vortex_core = Some(evaluate_single_grid_cpu_vortex_core(
                plan,
                problem,
                state,
                &observables,
                cfg,
            ));
        }
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
        clock.advance_outputs(scalar_schedules, state.time_seconds);
    }

    if !due_field_names.is_empty() {
        let mut direct_fields = DirectFieldSnapshotCache::new(problem, state);
        for (schedule_index, name) in due_field_names {
            if let Some(schedule_index) = schedule_index {
                artifacts.record_history_field_cause(
                    step,
                    state.time_seconds,
                    schedule_index,
                    &name,
                )?;
            }
            let (snapshot, field_metrics) =
                direct_fields.scheduled_snapshot(name, step, solver_dt, Some(&observables))?;
            copy_metrics.add(field_metrics);
            artifacts.record_field_snapshot(snapshot)?;
        }
        clock.advance_outputs(field_schedules, state.time_seconds);
    }

    if let Some(stats) = steps
        .last_mut()
        .filter(|stats| same_time(stats.time, state.time_seconds))
    {
        apply_step_field_copy_metrics(stats, copy_metrics);
    }

    Ok(copy_metrics)
}

/// Publish the direct minimizer's terminal accepted state to the scalar
/// artifact stream. When an accepted-step cadence already emitted this exact
/// step, replace its in-memory summary instead of adding a duplicate terminal
/// row; otherwise the accepted-step clock cannot be inferred from physical
/// time by `record_final_outputs`.
fn record_direct_minimizer_terminal_stats(
    stats: StepStats,
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let already_recorded = steps.last().is_some_and(|previous| {
        previous.step == stats.step && same_time(previous.time, stats.time)
    });
    if already_recorded {
        if let Some(previous) = steps.last_mut() {
            *previous = stats;
        }
    } else {
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
    }
    Ok(())
}

fn terminal_live_stats_for_state(
    latest_accepted_live_stats: Option<&StepStats>,
    recorded_stats: Option<&StepStats>,
    accepted_step: u64,
    state: &ExchangeLlgState,
    solver_dt: f64,
    problem: &ExchangeLlgProblem,
    antenna_field: Option<Vec<Vector3>>,
) -> Result<StepStats, RunError> {
    for stats in [recorded_stats, latest_accepted_live_stats]
        .into_iter()
        .flatten()
    {
        if stats.step == accepted_step && stats.time.to_bits() == state.time_seconds.to_bits() {
            return Ok(stats.clone());
        }
    }

    // Output schedules deliberately coalesce clocks within tolerance. Terminal
    // accepted-state publications must instead use the exact committed clock
    // and recompute all physical scalars from the committed magnetization when
    // no exact accepted-step scalar snapshot is available.
    let observables = observe_state_with_antenna_field(problem, state, antenna_field)?;
    Ok(make_step_stats(
        accepted_step,
        state.time_seconds,
        solver_dt,
        0,
        &observables,
        problem,
    ))
}

#[cfg(test)]
fn record_final_outputs(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    antenna_field: Option<Vec<Vector3>>,
    step: u64,
    solver_dt: f64,
    final_step_report: Option<&StepReport>,
    autosave_final_field_names: &[String],
    field_schedules: &[OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<FieldCopyMetrics, RunError> {
    record_final_outputs_with_vortex(
        problem,
        state,
        antenna_field,
        step,
        solver_dt,
        final_step_report,
        autosave_final_field_names,
        field_schedules,
        steps,
        artifacts,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn record_final_outputs_with_vortex(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    antenna_field: Option<Vec<Vector3>>,
    step: u64,
    solver_dt: f64,
    final_step_report: Option<&StepReport>,
    autosave_final_field_names: &[String],
    field_schedules: &[OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
    plan: Option<&FdmPlanIR>,
    vortex_cfg: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<FieldCopyMetrics, RunError> {
    artifacts.record_history_final_cause(step, state.time_seconds)?;
    let mut copy_metrics = FieldCopyMetrics::default();
    // The schedule tolerance admits a deadline; it cannot identify two accepted states.
    let need_scalar = steps.last().is_none_or(|stats| stats.step != step || stats.time != state.time_seconds);
    let need_vortex_terminal = vortex_cfg.is_some()
        && steps
            .last()
            .is_some_and(|stats| stats.vortex_core.is_none());

    let mut requested_field_names = field_schedules
        .iter()
        .filter(|schedule| schedule.last_sampled_time != Some(state.time_seconds))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();
    for name in autosave_final_field_names {
        if !requested_field_names.contains(name) {
            requested_field_names.push(name.clone());
        }
    }
    let missing_field_names = requested_field_names
        .into_iter()
        .filter(|name| {
            !field_schedules.iter().any(|schedule| {
                schedule.name == *name && schedule.last_sampled_time == Some(state.time_seconds)
            })
        })
        .collect::<Vec<_>>();

    if !need_scalar && !need_vortex_terminal && missing_field_names.is_empty() {
        return Ok(copy_metrics);
    }

    if !need_scalar
        && !need_vortex_terminal
        && missing_field_names
            .iter()
            .all(|name| scheduled_direct_field_available(name))
    {
        let mut direct_fields = DirectFieldSnapshotCache::new_with_source_fields(
            problem, state, None, antenna_field.as_deref(), None,
        );
        for name in missing_field_names {
            let (snapshot, field_metrics) =
                direct_fields.scheduled_snapshot(name, step, solver_dt, None)?;
            copy_metrics.add(field_metrics);
            artifacts.record_field_snapshot(snapshot)?;
        }
        if let Some(stats) = steps
            .last_mut()
            .filter(|stats| same_time(stats.time, state.time_seconds))
        {
            apply_finalization_field_copy_metrics(stats, copy_metrics);
        }
        return Ok(copy_metrics);
    }

    if need_scalar
        && vortex_cfg.is_none()
        && final_step_report
            .is_some_and(|report| report.time_seconds == state.time_seconds)
        && missing_field_names
            .iter()
            .all(|name| scheduled_direct_field_available(name))
    {
        let report = final_step_report.expect("checked final step report");
        let stats = make_step_stats_from_report(step, report, 0, state.magnetization(), problem);
        artifacts.record_scalar(&stats)?;
        steps.push(stats);

        let mut direct_fields = DirectFieldSnapshotCache::new_with_source_fields(
            problem, state, None, antenna_field.as_deref(), None,
        );
        for name in missing_field_names {
            let (snapshot, field_metrics) =
                direct_fields.scheduled_snapshot(name, step, solver_dt, None)?;
            copy_metrics.add(field_metrics);
            artifacts.record_field_snapshot(snapshot)?;
        }
        if let Some(stats) = steps.last_mut() {
            apply_finalization_field_copy_metrics(stats, copy_metrics);
        }
        return Ok(copy_metrics);
    }

    let observables = observe_state_with_antenna_field(problem, state, antenna_field)?;

    if need_scalar {
        let mut stats = make_step_stats(
            step,
            state.time_seconds,
            solver_dt,
            0,
            &observables,
            problem,
        );
        if let (Some(plan), Some(cfg)) = (plan, vortex_cfg) {
            stats.vortex_core = Some(evaluate_single_grid_cpu_vortex_core(
                plan,
                problem,
                state,
                &observables,
                cfg,
            ));
        }
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
    } else if need_vortex_terminal {
        if let (Some(plan), Some(cfg)) = (plan, vortex_cfg) {
            let vc = evaluate_single_grid_cpu_vortex_core(plan, problem, state, &observables, cfg);
            if let Some(stats) = steps.last_mut() {
                stats.vortex_core = Some(vc);
            }
        }
    }

    let mut direct_fields = DirectFieldSnapshotCache::new(problem, state);
    for name in missing_field_names {
        let (snapshot, field_metrics) =
            direct_fields.scheduled_snapshot(name, step, solver_dt, Some(&observables))?;
        copy_metrics.add(field_metrics);
        artifacts.record_field_snapshot(snapshot)?;
    }

    if let Some(stats) = steps.last_mut() {
        apply_finalization_field_copy_metrics(stats, copy_metrics);
    }

    Ok(copy_metrics)
}

pub(crate) fn observe_state(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
) -> Result<StateObservables, RunError> {
    observe_state_with_antenna_field(problem, state, None)
}

fn compute_reference_torque_field(
    problem: &ExchangeLlgProblem,
    magnetization: &[[f64; 3]],
    effective_field: &[[f64; 3]],
) -> Vec<Vector3> {
    compute_torque_field_with_damping(
        magnetization,
        effective_field,
        |cell| problem.alpha_at(cell),
        problem.dynamics.precession_enabled,
    )
}

fn observe_state_with_antenna_field(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    antenna_field_override: Option<Vec<Vector3>>,
) -> Result<StateObservables, RunError> {
    #[cfg(test)]
    increment_observe_state_calls();

    let observables = problem.observe(state).map_err(|e| RunError {
        message: format!("Engine observables: {}", e),
    })?;
    let mut external_field = if let Some(field) = problem.terms.external_field {
        state.magnetization().iter().map(|_| field).collect()
    } else {
        vec![[0.0, 0.0, 0.0]; state.magnetization().len()]
    };
    if let Some(static_field) = problem.static_external_field.as_ref() {
        for (total, value) in external_field.iter_mut().zip(static_field) {
            total[0] += value[0];
            total[1] += value[1];
            total[2] += value[2];
        }
    }
    let oersted_field = problem.oersted_field_at_time(state.time_seconds);
    let antenna_field = antenna_field_override
        .unwrap_or_else(|| vec![[0.0, 0.0, 0.0]; state.magnetization().len()]);
    let drive_field = problem.regional_drive_field_at_time(state.time_seconds);
    let drive_energy = regional_drive_energy(problem, state.magnetization(), &drive_field);
    let mut effective_field = observables.effective_field;
    if let Some(active_mask) = problem.active_mask.as_deref() {
        reconstruct_inactive_fdm_visual_effective_field(
            &mut effective_field,
            &observables.demag_field,
            &external_field,
            &oersted_field,
            &antenna_field,
            &drive_field,
            active_mask,
        );
    }
    let anisotropy_field = problem.anisotropy_field(state.magnetization());
    let conventional_dmi_field = conventional_dmi_field(problem, state.magnetization());
    let rotated_dmi_field = problem.rotated_interfacial_dmi_field(state.magnetization());
    let rotated_dmi_energy =
        problem.rotated_interfacial_dmi_energy_from_vectors(state.magnetization());

    let torque_field = compute_reference_torque_field(
        problem,
        &observables.magnetization,
        &effective_field,
    );
    let max_torque_all_apm =
        max_torque_residual_apm_from_field(&observables.magnetization, &effective_field);
    let max_torque_apm = problem.frozen_spins().map_or(max_torque_all_apm, |frozen| {
        frozen.max_cross_norm_free(&observables.magnetization, &effective_field)
    });

    Ok(StateObservables {
        magnetization: observables.magnetization,
        torque_field,
        exchange_field: observables.exchange_field,
        demag_field: observables.demag_field,
        external_field,
        antenna_field,
        drive_field,
        effective_field,
        anisotropy_field,
        // `H_dmi` is the conventional interfacial+bulk observable.  The
        // rotated-interfacial contribution has its own explicit field
        // observable and remains part of `H_eff` assembled by the engine.
        dmi_field: conventional_dmi_field,
        rotated_dmi_field,
        magnetoelastic_field: if problem.terms.magnetoelastic.is_some() {
            problem.magnetoelastic_field(state.magnetization())
        } else { Vec::new() },
        cubic_anisotropy_field: Vec::new(),
        bulk_dmi_field: Vec::new(),
        oersted_field,
        thermal_field: Vec::new(),
        exchange_energy: observables.exchange_energy_joules,
        demag_energy: observables.demag_energy_joules,
        external_energy: observables.external_energy_joules,
        drive_energy,
        anisotropy_energy: observables.anisotropy_energy_joules,
        dmi_energy: observables.dmi_energy_joules,
        rotated_dmi_energy,
        total_energy: observables.total_energy_joules,
        max_dm_dt: observables.max_rhs_amplitude,
        max_rhs_all_norm_per_s: observables.max_rhs_all_amplitude,
        max_h_eff: observables.max_effective_field_amplitude,
        max_h_demag: observables.max_demag_field_amplitude,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_all_apm,
        per_object_scalars: std::collections::HashMap::new(),
    })
}

fn conventional_dmi_field(problem: &ExchangeLlgProblem, magnetization: &[Vector3]) -> Vec<Vector3> {
    let interfacial = problem.interfacial_dmi_field(magnetization);
    let bulk = problem.bulk_dmi_field(magnetization);
    interfacial
        .into_iter()
        .zip(bulk)
        .map(|(interfacial, bulk)| {
            [
                interfacial[0] + bulk[0],
                interfacial[1] + bulk[1],
                interfacial[2] + bulk[2],
            ]
        })
        .collect()
}

fn reconstruct_inactive_fdm_visual_effective_field(
    effective_field: &mut [Vector3],
    demag_field: &[Vector3],
    external_field: &[Vector3],
    oersted_field: &[Vector3],
    antenna_field: &[Vector3],
    drive_field: &[Vector3],
    active_mask: &[bool],
) {
    for (index, total) in effective_field.iter_mut().enumerate() {
        if active_mask.get(index).copied().unwrap_or(true) {
            continue;
        }
        for component in 0..3 {
            total[component] = demag_field
                .get(index)
                .map(|value| value[component])
                .unwrap_or(0.0)
                + external_field
                    .get(index)
                    .map(|value| value[component])
                    .unwrap_or(0.0)
                + oersted_field
                    .get(index)
                    .map(|value| value[component])
                    .unwrap_or(0.0)
                + antenna_field
                    .get(index)
                    .map(|value| value[component])
                    .unwrap_or(0.0)
                + drive_field
                    .get(index)
                    .map(|value| value[component])
                    .unwrap_or(0.0);
        }
    }
}

fn regional_drive_energy(
    problem: &ExchangeLlgProblem,
    magnetization: &[Vector3],
    drive_field: &[Vector3],
) -> f64 {
    let cell_volume = problem.cell_size.volume();
    -crate::MU0
        * cell_volume
        * magnetization
            .iter()
            .zip(drive_field)
            .enumerate()
            .filter(|(index, _)| {
                !problem
                    .active_mask
                    .as_ref()
                    .is_some_and(|mask| !mask[*index])
            })
            .map(|(index, (m, h))| problem.ms_at(index) * (m[0] * h[0] + m[1] * h[1] + m[2] * h[2]))
            .sum::<f64>()
}

fn make_step_stats_from_report(
    step: u64,
    report: &StepReport,
    wall_time_ns: u64,
    magnetization: &[Vector3],
    problem: &ExchangeLlgProblem,
) -> StepStats {
    let drive_field = problem.regional_drive_field_at_time(report.time_seconds);
    let drive_energy = regional_drive_energy(problem, magnetization, &drive_field);
    let rotated_dmi_energy = problem.rotated_interfacial_dmi_energy_from_vectors(magnetization);
    let mut stats = StepStats {
        step,
        time: report.time_seconds,
        dt: report.dt_used,
        e_ex: report.exchange_energy_joules,
        e_demag: report.demag_energy_joules,
        e_ext: report.external_energy_joules,
        e_drive: drive_energy,
        e_ani: report.anisotropy_energy_joules,
        e_mel: problem.magnetoelastic_energy(magnetization),
        e_total: report.total_energy_joules,
        max_dm_dt: report.max_rhs_amplitude,
        max_rhs_norm_per_s: report.max_rhs_amplitude,
        max_rhs_all_norm_per_s: report.max_rhs_all_amplitude,
        max_h_eff: report.max_effective_field_amplitude,
        max_h_demag: report.max_demag_field_amplitude,
        max_torque_Apm: report.max_torque_Apm,
        max_torque_all_Apm: report.max_torque_all_Apm,
        max_torque_T: report.max_torque_Apm * crate::MU0,
        wall_time_ns,
        ..StepStats::default()
    };
    stats.set_dmi_energy_components(
        report.dmi_energy_joules - rotated_dmi_energy,
        0.0,
        rotated_dmi_energy,
    );
    apply_average_m_to_step_stats_with_active_mask(
        &mut stats,
        magnetization,
        problem.active_mask.as_deref(),
        problem.ms_field.as_deref(),
    );
    apply_frozen_spin_step_telemetry(&mut stats, problem, magnetization);
    stats.per_object_scalars = single_object_scalars("free", &stats);
    apply_abm3_step_telemetry(&mut stats, report);
    stats
}

fn apply_frozen_spin_step_telemetry(
    stats: &mut StepStats,
    problem: &ExchangeLlgProblem,
    magnetization: &[Vector3],
) {
    let active_dof_count = problem
        .active_mask
        .as_deref()
        .map_or(magnetization.len(), |mask| {
            mask.iter().filter(|active| **active).count()
        });
    stats.active_dof_count = active_dof_count as u64;
    if let Some(frozen) = problem.frozen_spins() {
        stats.frozen_dof_count = frozen.frozen_dof_count() as u64;
        stats.free_dof_count = frozen.free_dof_count() as u64;
        stats.frozen_reference_max_drift = frozen.max_reference_drift(magnetization);
    } else {
        stats.free_dof_count = active_dof_count as u64;
        stats.max_rhs_all_norm_per_s = stats.max_rhs_norm_per_s;
        stats.max_torque_all_Apm = stats.max_torque_Apm;
    }
}

fn apply_abm3_step_telemetry(stats: &mut StepStats, report: &StepReport) {
    let Some(telemetry) = report.abm3 else {
        return;
    };
    let values = stats
        .per_object_scalars
        .entry("solver.abm3".to_string())
        .or_default();
    values.insert(
        "schema_version".to_string(),
        telemetry.schema_version as f64,
    );
    values.insert(
        "startup_step".to_string(),
        u8::from(telemetry.startup_step) as f64,
    );
    values.insert(
        "history_reset_this_step".to_string(),
        u8::from(telemetry.history_reset_this_step) as f64,
    );
    values.insert(
        "history_resets_total".to_string(),
        telemetry.history_resets_total as f64,
    );
    values.insert(
        "rhs_evaluations".to_string(),
        telemetry.rhs_evaluations as f64,
    );
}

fn make_step_stats(
    step: u64,
    time: f64,
    solver_dt: f64,
    wall_time_ns: u64,
    observables: &StateObservables,
    problem: &ExchangeLlgProblem,
) -> StepStats {
    let mut stats = StepStats {
        step,
        time,
        dt: solver_dt,
        e_ex: observables.exchange_energy,
        e_demag: observables.demag_energy,
        e_ext: observables.external_energy,
        e_drive: observables.drive_energy,
        e_ani: observables.anisotropy_energy,
        e_mel: problem.magnetoelastic_energy(&observables.magnetization),
        e_total: observables.total_energy,
        max_dm_dt: observables.max_dm_dt,
        max_rhs_norm_per_s: observables.max_dm_dt,
        max_rhs_all_norm_per_s: observables.max_rhs_all_norm_per_s,
        max_h_eff: observables.max_h_eff,
        max_h_demag: observables.max_h_demag,
        max_torque_Apm: observables.max_torque_Apm,
        max_torque_all_Apm: observables.max_torque_all_Apm,
        max_torque_T: observables.max_torque_Apm * crate::MU0,
        wall_time_ns,
        ..StepStats::default()
    };
    stats.set_dmi_energy_components(
        observables.dmi_energy - observables.rotated_dmi_energy,
        0.0,
        observables.rotated_dmi_energy,
    );
    apply_average_m_to_step_stats_with_active_mask(
        &mut stats,
        &observables.magnetization,
        problem.active_mask.as_deref(),
        problem.ms_field.as_deref(),
    );
    apply_frozen_spin_step_telemetry(&mut stats, problem, &observables.magnetization);
    stats.per_object_scalars = if observables.per_object_scalars.is_empty() {
        single_object_scalars("free", &stats)
    } else {
        observables.per_object_scalars.clone()
    };
    stats
}

fn direct_field_values_available(name: &str) -> bool {
    let (base, component) = match name.split_once('.') {
        Some((base, component)) => (base, Some(component)),
        None => (name, None),
    };
    matches!(
        base,
        "m" | "H_ex"
            | "H_demag"
            | "H_ext"
            | "H_ani"
            | "H_dmi"
            | "H_rotated_dmi"
            | "H_mel"
            | "H_oe"
            | "H_OE"
            | "H_ant"
            | "H_drive"
            | "H_eff"
            | "torque"
    ) && component.map_or(true, |component| matches!(component, "x" | "y" | "z"))
}

fn scheduled_direct_field_available(name: &str) -> bool {
    direct_field_values_available(name) || scheduled_energy_density_available(name)
}

fn scheduled_energy_density_available(name: &str) -> bool {
    name == "eden_drive" || (name.starts_with("eden_") && direct_scalar_values_available(name))
}

fn direct_scalar_values_available(name: &str) -> bool {
    matches!(
        name,
        "frozen_spins"
            | "eden_ex"
            | "eden_demag"
            | "eden_ext"
            | "eden_ani"
            | "eden_dmi"
            | "eden_rotated_dmi"
            | "eden_mel"
            | "eden_total"
            | "mat_ms"
            | "mat_aex"
            | "mat_alpha"
    )
}

struct DirectFieldSnapshotCache<'a> {
    problem: &'a ExchangeLlgProblem,
    state: &'a ExchangeLlgState,
    observation_workspace: Option<&'a mut FftWorkspace>,
    magnetization: Option<Vec<Vector3>>,
    exchange_field: Option<Vec<Vector3>>,
    demag_field: Option<Vec<Vector3>>,
    external_field: Option<Vec<Vector3>>,
    anisotropy_field: Option<Vec<Vector3>>,
    dmi_field: Option<Vec<Vector3>>,
    rotated_dmi_field: Option<Vec<Vector3>>,
    magnetoelastic_field: Option<Vec<Vector3>>,
    oersted_field: Option<Vec<Vector3>>,
    antenna_field_cache: Option<Vec<Vector3>>,
    drive_field: Option<Vec<Vector3>>,
    effective_field: Option<Vec<Vector3>>,
    torque_field: Option<Vec<Vector3>>,
    oersted_field_override: Option<&'a [Vector3]>,
    antenna_field: Option<&'a [Vector3]>,
    additional_effective_field: Option<&'a [Vector3]>,
}

impl<'a> DirectFieldSnapshotCache<'a> {
    fn new(problem: &'a ExchangeLlgProblem, state: &'a ExchangeLlgState) -> Self {
        Self::new_with_source_fields(problem, state, None, None, None)
    }

    fn new_with_source_fields(
        problem: &'a ExchangeLlgProblem,
        state: &'a ExchangeLlgState,
        oersted_field_override: Option<&'a [Vector3]>,
        antenna_field: Option<&'a [Vector3]>,
        additional_effective_field: Option<&'a [Vector3]>,
    ) -> Self {
        Self {
            problem,
            state,
            observation_workspace: None,
            magnetization: None,
            exchange_field: None,
            demag_field: None,
            external_field: None,
            anisotropy_field: None,
            dmi_field: None,
            rotated_dmi_field: None,
            magnetoelastic_field: None,
            oersted_field: None,
            antenna_field_cache: None,
            drive_field: None,
            effective_field: None,
            torque_field: None,
            oersted_field_override,
            antenna_field,
            additional_effective_field,
        }
    }

    fn scheduled_snapshot(
        &mut self,
        name: String,
        step: u64,
        solver_dt: f64,
        observed: Option<&StateObservables>,
    ) -> Result<(FieldSnapshot, FieldCopyMetrics), RunError> {
        let (values, metrics, component_count, order) = match name.as_str() {
            quantity if scheduled_energy_density_available(quantity) => {
                let problem = self.problem;
                let state = self.state;
                let m = state.magnetization();
                let field_error = |error| RunError {
                    message: format!("CPU FDM field '{name}': {error}"),
                };
                let values = match (quantity, observed) {
                    ("eden_ex", Some(fields)) => problem.exchange_energy_density_from_field(m, &fields.exchange_field),
                    ("eden_demag", Some(fields)) => problem.demag_energy_density_from_fields(m, &fields.demag_field),
                    ("eden_ext", _) => problem.external_energy_density(state).map_err(field_error)?,
                    ("eden_drive", _) => {
                        let drive = self.base_values("H_drive", quantity)?;
                        // The regional-drive term is a separately observable part of the Zeeman energy.
                        problem.external_energy_density_from_fields(m, drive)
                    }
                    ("eden_total", _) => {
                        let fields = observed.map(|o| (o.exchange_field.as_slice(), o.demag_field.as_slice()));
                        problem.total_energy_density_with_observed_fields(state, fields).map_err(field_error)?
                    }
                    _ => self.select_scalar(quantity)?,
                };
                let metrics = FieldCopyMetrics::from_f64_payload(&values, 0);
                (values, metrics, 1, "scalar")
            }
            _ => {
                let vectors = match observed {
                    Some(fields) => select_state_observable_field(fields, &name, true)?,
                    None => self.select(&name)?,
                };
                let (values, metrics) = flatten_field_snapshot(vectors);
                (values, metrics, 3, "xyz")
            }
        };
        let snapshot = FieldSnapshot {
            name,
            step,
            time: self.state.time_seconds,
            solver_dt,
            component_count,
            component_order: order.into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: step.saturating_add(1),
            values,
        };
        Ok((snapshot, metrics))
    }

    fn select(&mut self, name: &str) -> Result<Vec<Vector3>, RunError> {
        let (base, component) = match name.split_once('.') {
            Some((base, component)) => (base, Some(component)),
            None => (name, None),
        };
        let values = self.base_values(base, name)?;
        project_component(values, component, name)
    }

    fn select_scalar(&mut self, name: &str) -> Result<Vec<f64>, RunError> {
        match name {
            "frozen_spins" => self
                .problem
                .frozen_spins()
                .map(|frozen_spins| {
                    frozen_spins
                        .mask()
                        .iter()
                        .map(|frozen| f64::from(*frozen))
                        .collect()
                })
                .ok_or_else(|| RunError {
                    message: "CPU FDM snapshot 'frozen_spins': constraint is not active"
                        .to_string(),
                }),
            "eden_ex" => {
                let magnetization = self.base_values("m", name)?.to_vec();
                let field = self.base_values("H_ex", name)?.to_vec();
                Ok(self
                    .problem
                    .exchange_energy_density_from_field(&magnetization, &field))
            }
            "eden_demag" => {
                let magnetization = self.base_values("m", name)?.to_vec();
                let field = self.base_values("H_demag", name)?.to_vec();
                Ok(self
                    .problem
                    .demag_energy_density_from_fields(&magnetization, &field))
            }
            "eden_ext" => {
                let magnetization = self.base_values("m", name)?.to_vec();
                let field = self.base_values("H_ext", name)?.to_vec();
                Ok(self
                    .problem
                    .external_energy_density_from_fields(&magnetization, &field))
            }
            "eden_ani" => {
                let magnetization = self.base_values("m", name)?.to_vec();
                Ok(self
                    .problem
                    .anisotropy_energy_density_from_vectors(&magnetization))
            }
            "eden_dmi" => self
                .problem
                .dmi_energy_density(self.state)
                .map_err(|error| RunError {
                    message: format!("CPU FDM snapshot '{}': DMI energy density: {}", name, error),
                }),
            "eden_mel" => Ok(self.problem.magnetoelastic_energy_density_from_vectors(self.state.magnetization())),
            "eden_rotated_dmi" => Ok(self
                .problem
                .rotated_interfacial_dmi_energy_density_from_vectors(self.state.magnetization())),
            "eden_total" => {
                let mut total = vec![0.0; self.state.magnetization().len()];
                for quantity in ["eden_ex", "eden_demag", "eden_ext", "eden_ani", "eden_dmi"] {
                    let values = self.select_scalar(quantity)?;
                    for (accum, value) in total.iter_mut().zip(values) {
                        *accum += value;
                    }
                }
                let mel = self
                    .problem
                    .magnetoelastic_energy_density_from_vectors(self.state.magnetization());
                for (accum, value) in total.iter_mut().zip(mel) {
                    *accum += value;
                }
                Ok(total)
            }
            "mat_ms" => Ok((0..self.state.magnetization().len())
                .map(|index| self.problem.ms_at(index))
                .collect()),
            "mat_aex" => Ok((0..self.state.magnetization().len())
                .map(|index| self.problem.a_at(index))
                .collect()),
            "mat_alpha" => Ok((0..self.state.magnetization().len())
                .map(|index| self.problem.alpha_at(index))
                .collect()),
            _ => Err(RunError {
                message: format!("snapshot '{}': scalar quantity not available", name),
            }),
        }
    }

    fn base_values(&mut self, base: &str, name: &str) -> Result<&[Vector3], RunError> {
        match base {
            "m" => {
                if self.magnetization.is_none() {
                    self.magnetization = Some(self.state.magnetization().to_vec());
                }
                Ok(self.magnetization.as_deref().expect("cached magnetization"))
            }
            "H_ex" => {
                if self.exchange_field.is_none() {
                    self.exchange_field =
                        Some(self.problem.exchange_field(self.state).map_err(|error| {
                            RunError {
                                message: format!(
                                    "CPU FDM snapshot '{}': exchange field: {}",
                                    name, error
                                ),
                            }
                        })?);
                }
                Ok(self
                    .exchange_field
                    .as_deref()
                    .expect("cached exchange field"))
            }
            "H_demag" => {
                if self.demag_field.is_none() {
                    let field = match self.observation_workspace.as_deref_mut() {
                        Some(workspace) => self.problem
                            .observable_demag_field_with_workspace(self.state, workspace),
                        None => self.problem.observable_demag_field(self.state),
                    };
                    self.demag_field = Some(
                        field
                            .map_err(|error| RunError {
                                message: format!(
                                    "CPU FDM snapshot '{}': demag field: {}",
                                    name, error
                                ),
                            })?,
                    );
                }
                Ok(self.demag_field.as_deref().expect("cached demag field"))
            }
            "H_ext" => {
                if self.external_field.is_none() {
                    self.external_field = Some(vec![
                        self.problem
                            .terms
                            .external_field
                            .unwrap_or([0.0, 0.0, 0.0]);
                        self.state.magnetization().len()
                    ]);
                }
                Ok(self
                    .external_field
                    .as_deref()
                    .expect("cached external field"))
            }
            "H_ani" => {
                if self.anisotropy_field.is_none() {
                    self.anisotropy_field =
                        Some(self.problem.anisotropy_field(self.state.magnetization()));
                }
                Ok(self
                    .anisotropy_field
                    .as_deref()
                    .expect("cached anisotropy field"))
            }
            "H_dmi" => {
                if self.dmi_field.is_none() {
                    self.dmi_field = Some(conventional_dmi_field(
                        self.problem,
                        self.state.magnetization(),
                    ));
                }
                Ok(self.dmi_field.as_deref().expect("cached DMI field"))
            }
            "H_mel" => {
                Ok(self.magnetoelastic_field.get_or_insert_with(||
                    self.problem.magnetoelastic_field(self.state.magnetization())).as_slice())
            }
            "H_rotated_dmi" => {
                if self.rotated_dmi_field.is_none() {
                    self.rotated_dmi_field = Some(
                        self.problem
                            .rotated_interfacial_dmi_field(self.state.magnetization()),
                    );
                }
                Ok(self
                    .rotated_dmi_field
                    .as_deref()
                    .expect("cached rotated DMI field"))
            }
            "H_oe" | "H_OE" => {
                if self.oersted_field.is_none() {
                    self.oersted_field = Some(
                        self.oersted_field_override
                            .map(<[_]>::to_vec)
                            .unwrap_or_else(|| {
                                self.problem.oersted_field_at_time(self.state.time_seconds)
                            }),
                    );
                }
                Ok(self.oersted_field.as_deref().expect("cached Oersted field"))
            }
            "H_ant" => {
                if let Some(values) = self.antenna_field {
                    return Ok(values);
                }
                if self.antenna_field_cache.is_none() {
                    self.antenna_field_cache =
                        Some(vec![[0.0, 0.0, 0.0]; self.state.magnetization().len()]);
                }
                Ok(self
                    .antenna_field_cache
                    .as_deref()
                    .expect("cached antenna field"))
            }
            // Regional drives, solved-antenna drives and mask terms (ADR 0081).
            "H_drive" => {
                if self.drive_field.is_none() {
                    self.drive_field = Some(
                        self.problem
                            .regional_drive_field_at_time(self.state.time_seconds),
                    );
                }
                Ok(self.drive_field.as_deref().expect("cached drive field"))
            }
            "H_eff" => self.observable_effective_field(name),
            "torque" => self.torque_field(name),
            _ => Err(RunError {
                message: format!("snapshot '{}': not available directly from state", name),
            }),
        }
    }

    fn observable_effective_field(&mut self, name: &str) -> Result<&[Vector3], RunError> {
        if self.effective_field.is_none() {
            #[cfg(test)]
            increment_direct_h_eff_assembly_calls();
            let field = match self.observation_workspace.as_deref_mut() {
                Some(workspace) => self.problem
                    .observable_effective_field_with_workspace(self.state, workspace),
                None => self.problem.observable_effective_field(self.state),
            };
            let mut effective_field = field
                .map_err(|error| RunError {
                    message: format!("CPU FDM snapshot '{}': effective field: {}", name, error),
                })?;
            if let Some(additional_field) = self.additional_effective_field {
                for (effective, additional) in effective_field.iter_mut().zip(additional_field) {
                    effective[0] += additional[0];
                    effective[1] += additional[1];
                    effective[2] += additional[2];
                }
            }
            if let Some(active_mask) = self.problem.active_mask.as_deref() {
                let demag_field = self.base_values("H_demag", name)?.to_vec();
                let external_field = self.base_values("H_ext", name)?.to_vec();
                let oersted_field = self.base_values("H_oe", name)?.to_vec();
                let drive_field = self
                    .problem
                    .regional_drive_field_at_time(self.state.time_seconds);
                reconstruct_inactive_fdm_visual_effective_field(
                    &mut effective_field,
                    &demag_field,
                    &external_field,
                    &oersted_field,
                    self.antenna_field.unwrap_or(&[]),
                    &drive_field,
                    active_mask,
                );
            }
            self.effective_field = Some(effective_field);
        }
        Ok(self
            .effective_field
            .as_deref()
            .expect("cached effective field"))
    }

    fn torque_field(&mut self, name: &str) -> Result<&[Vector3], RunError> {
        if self.torque_field.is_none() {
            let torque = {
                let h_eff = self.observable_effective_field(name)?.to_vec();
                compute_reference_torque_field(
                    self.problem,
                    self.state.magnetization(),
                    &h_eff,
                )
            };
            self.torque_field = Some(torque);
        }
        Ok(self.torque_field.as_deref().expect("cached torque field"))
    }
}

/// Materialize ANY magnetic / energy-density field snapshot advertised on `fdm_cpu_reference`
/// for bidirectional single-grid elastodynamics (reusing `DirectFieldSnapshotCache` with exact
/// coupled `H_mel` and coupled `eden_mel`, and failing closed on unknown observables!).
#[allow(clippy::too_many_arguments)]
pub(super) fn materialize_coupled_magnetic_field_snapshot(
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    observed: Option<&fullmag_engine::EffectiveFieldObservables>,
    h_mel_mag: &[Vector3],
    eden_mel_mag: &[f64],
    name: &str,
    step: u64,
    time: f64,
    solver_dt: f64,
    revision: u64,
) -> Result<FieldSnapshot, RunError> {
    let mut cache =
        DirectFieldSnapshotCache::new_with_source_fields(problem, state, None, None, Some(h_mel_mag));

    // Exact H_mel (or component projection H_mel.x/.y/.z)
    if name == "H_mel" || name.starts_with("H_mel.") {
        let comp = name.split_once('.').map(|(_, c)| c);
        let projected = project_component(h_mel_mag, comp, name)?;
        return Ok(FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "sample".to_string(),
            scope: "full".to_string(),
            revision,
            values: FieldSnapshot::flatten_vec3(projected),
        });
    }

    // Alias H_dmi_rotated -> H_rotated_dmi (advertised in capabilities.rs as QuantityId::HDmiRotated)
    let canonical_name = if name == "H_dmi_rotated" {
        "H_rotated_dmi"
    } else if let Some(suffix) = name.strip_prefix("H_dmi_rotated.") {
        // Handle component projections H_dmi_rotated.x/.y/.z
        let mapped = format!("H_rotated_dmi.{suffix}");
        let values = cache.select(&mapped)?;
        return Ok(FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".to_string(),
            location: "sample".to_string(),
            scope: "full".to_string(),
            revision,
            values: FieldSnapshot::flatten_vec3(values),
        });
    } else if name == "FrozenSpins" {
        "frozen_spins"
    } else {
        name
    };

    // Scalar energy-density & material/mask observables (1 component per magnetic cell)
    if canonical_name == "eden_drive" {
        let m_vec = cache.base_values("m", name)?.to_vec();
        let h_drv = cache.base_values("H_drive", name)?.to_vec();
        let values: Vec<f64> = (0..m_vec.len())
            .map(|i| {
                let ms = problem.ms_at(i);
                -fullmag_engine::MU0
                    * ms
                    * (m_vec[i][0] * h_drv[i][0]
                        + m_vec[i][1] * h_drv[i][1]
                        + m_vec[i][2] * h_drv[i][2])
            })
            .collect();
        return Ok(FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "sample".to_string(),
            scope: "full".to_string(),
            revision,
            values,
        });
    }
    if canonical_name == "eden_total" {
        if eden_mel_mag.len() != state.magnetization().len() {
            return Err(RunError {
                message: format!(
                    "coupled eden_total needs one mapped MEL density per magnetic sample, got {} for {}",
                    eden_mel_mag.len(), state.magnetization().len()
                ),
            });
        }
        let fields = observed.map(|obs| (obs.exchange_field.as_slice(), obs.demag_field.as_slice()));
        let mut total = problem.total_energy_density_with_observed_fields(state, fields)
            .map_err(|error| RunError { message: format!("coupled eden_total: {error}") })?;
        for (density, coupled_mel) in total.iter_mut().zip(eden_mel_mag) {
            *density += coupled_mel;
        }
        return Ok(FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "sample".to_string(),
            scope: "full".to_string(),
            revision,
            values: total,
        });
    }
    if canonical_name == "frozen_spins" {
        let values = match problem.frozen_spins() {
            Some(fs) => fs.mask().iter().map(|frozen| f64::from(*frozen)).collect(),
            None => vec![0.0_f64; state.magnetization().len()],
        };
        return Ok(FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "sample".to_string(),
            scope: "full".to_string(),
            revision,
            values,
        });
    }
    if matches!(
        canonical_name,
        "eden_ex"
            | "eden_demag"
            | "eden_ext"
            | "eden_ani"
            | "eden_dmi"
            | "eden_rotated_dmi"
            | "mat_ms"
            | "mat_aex"
            | "mat_alpha"
    ) {
        let values = cache.select_scalar(canonical_name)?;
        return Ok(FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: 1,
            component_order: "scalar".to_string(),
            location: "sample".to_string(),
            scope: "full".to_string(),
            revision,
            values,
        });
    }

    // Vector field observables (strictly fail-closed on unknown names via DirectFieldSnapshotCache::select!)
    let values = cache.select(canonical_name)?;
    Ok(FieldSnapshot {
        name: name.to_string(),
        step,
        time,
        solver_dt,
        component_count: 3,
        component_order: "xyz".to_string(),
        location: "sample".to_string(),
        scope: "full".to_string(),
        revision,
        values: FieldSnapshot::flatten_vec3(values),
    })
}

fn project_component(
    values: &[Vector3],
    component: Option<&str>,
    name: &str,
) -> Result<Vec<Vector3>, RunError> {
    let Some(component) = component else {
        return Ok(values.to_vec());
    };
    let idx = match component {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        _ => {
            return Err(RunError {
                message: format!(
                    "snapshot '{}': unsupported component '{}' (use x, y, or z)",
                    name, component
                ),
            });
        }
    };
    Ok(values.iter().map(|value| [value[idx], 0.0, 0.0]).collect())
}

#[cfg(test)]
mod llg_rk45_qualification;

#[cfg(test)]
pub(crate) mod coupled_clock_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{
        AdaptiveTimeStepIR, AdaptiveToleranceModeIR, AxisBoundary as IrAxisBoundary,
        DriveActivationIR, ExchangeBoundaryCondition, ExecutionPrecision, FdmDemagPeriodicityIR,
        FdmFftPlanIR, FdmMaterialIR, FdmPeriodicityIR, FdmProjectionPolicyIR, FieldDriveKindIR,
        FieldSpatialProfileIR, FieldTargetIR, FieldTimeOriginIR, GridDimensions, IntegratorChoice,
        RegionalFieldDriveIR, RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR,
        ResolvedFrozenSpinsPlanIR, ResolvedRegionalFieldDriveBasisIR,
        ResolvedSolvedAntennaDriveBasisIR, SelectionAuthoredFingerprintIR, SelectionCertificateIR,
        SolvedAntennaDriveIR, StageStopReason, StudyKindIR, TimeDependenceIR,
        RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION, SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };
    use sha2::{Digest, Sha256};

    fn adaptive_test_policy() -> AdaptiveTimeStepIR {
        AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-8,
            rtol: 0.0,
            dt_initial: Some(1.0e-3),
            dt_min: 1.0e-6,
            dt_max: Some(1.0e-2),
            safety: 0.8,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        }
    }

    #[test]
    fn coupled_adaptive_controller_fails_closed_and_makes_progress() {
        let adaptive = adaptive_test_policy();
        let CoupledAdaptiveDecision::Retry(next_dt) =
            decide_coupled_adaptive_step(4.0, 1.0e-3, &adaptive)
        else {
            panic!("finite rejection must schedule a retry");
        };
        assert!(next_dt < 1.0e-3);
        assert!(next_dt >= adaptive.dt_min);
        assert_eq!(
            decide_coupled_adaptive_step(f64::NAN, 1.0e-3, &adaptive),
            CoupledAdaptiveDecision::NonFinite
        );
        let one_ulp_above = f64::from_bits(adaptive.dt_min.to_bits() + 1);
        assert_eq!(
            decide_coupled_adaptive_step(4.0, one_ulp_above, &adaptive),
            CoupledAdaptiveDecision::DtMinExhausted
        );
    }

    #[test]
    fn llg_cpu_short_regional_pulse_is_not_coalesced_with_output_deadlines() {
        let mut plan = make_test_plan();
        llg_configure_pulse_test_plan(&mut plan);
        let outputs = [fullmag_ir::OutputIR::Scalar {
            name: "E_total".into(), every_seconds: 0.7e-18,
        }];
        let plain = execute_reference_fdm(&plan, 2.0e-18, &[], None, None).unwrap();
        let sampled = execute_reference_fdm(&plan, 2.0e-18, &outputs, None, None).unwrap();
        llg_assert_pulse_phase(&plan, &plain.result.final_magnetization);
        llg_assert_pulse_phase(&plan, &sampled.result.final_magnetization);
        assert_eq!(plain.result.final_magnetization, sampled.result.final_magnetization);
    }

    #[test]
    fn only_subminimum_rk45_physical_endpoint_steps_use_endpoint_entrypoint() {
        let adaptive = adaptive_test_policy();
        let endpoint_interval = adaptive.dt_min * 0.5;
        assert!(should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            true,
            false,
            false,
            endpoint_interval,
            endpoint_interval,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            true,
            false,
            false,
            adaptive.dt_min,
            adaptive.dt_min,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            true,
            false,
            false,
            endpoint_interval,
            endpoint_interval * 0.5,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Heun),
            Some(&adaptive),
            true,
            false,
            false,
            endpoint_interval,
            endpoint_interval,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            false,
            false,
            false,
            endpoint_interval,
            endpoint_interval,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            true,
            true,
            false,
            endpoint_interval,
            endpoint_interval,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            None,
            true,
            false,
            false,
            endpoint_interval,
            endpoint_interval,
        ));
        assert!(should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            true,
            false,
            true,
            10.0 * adaptive.dt_min,
            endpoint_interval,
        ));
        assert!(!should_use_rk45_hard_endpoint_step(
            Some(IntegratorChoice::Rk45),
            Some(&adaptive),
            true,
            false,
            false,
            10.0 * adaptive.dt_min,
            endpoint_interval,
        ));
    }

    pub(super) fn make_test_plan() -> FdmPlanIR {
        FdmPlanIR {
            grid: GridDimensions { cells: [4, 4, 1] },
            cell_size: [2e-9, 2e-9, 2e-9],
            region_mask: vec![0; 16],
            active_mask: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 16],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.5,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(1e-14),
            adaptive_timestep: None,
            relaxation: None,
            boundary_correction: None,
            boundary_geometry: None,
            inter_region_exchange: vec![],
            region_owner: Vec::new(),
            enable_exchange: true,
            enable_demag: false,
            external_field: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            static_external_field_xyz: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            oersted_realization: None,
            temperature: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            ..Default::default()
        }
    }

    #[test]
    fn coupled_total_density_counts_each_dmi_face_and_mapped_mel_once() {
        let dx = 2e-9;
        let ms = 800e3;
        // Four independent x faces, m_left = z and m_right = x. Each signed face
        // energy D*dy*dz contributes D/(2*dx) to each adjacent magnetic cell.
        let m: Vec<Vector3> = (0..8)
            .map(|i| if i % 2 == 0 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] })
            .collect();
        let applied = [500.0, 800.0];
        let static_field: Vec<Vector3> = m.iter().enumerate()
            .map(|(i, v)| v.map(|c| c * applied[i % 2]))
            .collect();
        let coupled = [23.0, -11.0, 37.0, -5.0, 2.0, 3.0, -6.0, 13.0];
        for d in [-1e-3, 0.0, 1e-3] {
            let plan = FdmPlanIR {
                grid: GridDimensions { cells: [2, 2, 2] },
                cell_size: [dx; 3],
                region_mask: vec![0; 8],
                initial_magnetization: m.clone(),
                static_external_field_xyz: Some(static_field.clone()),
                rotated_interfacial_dmi: Some(d),
                ..make_test_plan()
            };
            let (problem, state) = build_snapshot_problem_and_state(&plan).unwrap();
            let exchange = problem.exchange_energy_density(&state).unwrap();
            let observed = problem.observe(&state).unwrap();
            let snapshot = |fields, mel: &[f64]| {
                materialize_coupled_magnetic_field_snapshot(
                    &problem, &state, fields, &[[0.0; 3]; 8], mel, "eden_total", 0, 0.0, 0.0, 1,
                )
            };
            // Single-grid runners retain the observed fields. The multilayer runner
            // retains only the coupled H_eff and reconstructs the local exchange.
            for fields in [Some(&observed), None] {
                let density = snapshot(fields, &coupled).unwrap();
                assert_eq!(density.component_count, 1);
                assert_eq!(density.values.len(), 8);
                for i in 0..8 {
                    let expected = exchange[i] + d / (2.0 * dx)
                        - fullmag_engine::MU0 * ms * applied[i % 2] + coupled[i];
                    assert!((density.values[i] - expected).abs() < 1e-8,
                        "D={d}, cell={i}, reported={}, expected={expected}", density.values[i]);
                }
                assert!(snapshot(fields, &coupled[..7]).is_err());
            }
        }
    }

    /// Two objects touch along x but have distinct owners, so the exchange
    /// operator decouples their interface. Non-zero DMI cannot cross it because
    /// the current stencil does not add a material-interface free-surface term.
    fn touching_objects_plan(interfacial_dmi: Option<f64>) -> FdmPlanIR {
        let mut plan = make_test_plan();
        plan.region_mask = (0..16)
            .map(|index| if index % 4 < 2 { 1 } else { 2 })
            .collect();
        plan.region_owner = vec![0, 0, 1];
        plan.interfacial_dmi = interfacial_dmi;
        plan
    }

    #[test]
    fn dmi_decoupled_exchange_connection_is_rejected_before_stepping() {
        let error = crate::fdm::exchange_operator::build_plan_exchange_operator(
            &touching_objects_plan(Some(1.5e-3)),
        )
        .expect_err("DMI across a decoupled connection must be rejected");
        assert!(
            error.message.contains("fdm_dmi_decoupled_exchange_connection"),
            "{}",
            error.message
        );
    }

    #[test]
    fn dmi_decoupled_exchange_connection_is_rejected_without_exchange_field() {
        let mut plan = touching_objects_plan(Some(1.5e-3));
        plan.enable_exchange = false;
        let error = crate::fdm::exchange_operator::build_plan_exchange_operator(&plan)
            .expect_err("touching objects stay decoupled for DMI without exchange");
        assert!(
            error.message.contains("fdm_dmi_decoupled_exchange_connection"),
            "{}",
            error.message
        );
    }

    #[test]
    fn dmi_decoupled_exchange_gate_ignores_absent_or_zero_dmi() {
        for dmi in [None, Some(0.0)] {
            let operator = crate::fdm::exchange_operator::build_plan_exchange_operator(
                &touching_objects_plan(dmi),
            )
            .expect("without DMI the decoupled operator is valid");
            assert!(matches!(
                operator,
                fullmag_engine::ExchangeOperator::Faces(_)
            ));
        }
    }

    #[test]
    fn accepted_cpu_thermal_capture_context_distinguishes_nonthermal_from_forced_thermal() {
        let plan = make_test_plan();
        let (mut nonthermal, _) =
            build_snapshot_problem_and_state(&plan).expect("nonthermal test problem");
        assert_eq!(nonthermal.temperature, 0.0);
        assert_eq!(nonthermal.thermal_step(), 0);
        assert_eq!(
            accepted_cpu_thermal_capture_context(&nonthermal, 1.0e-14, false, false)
                .expect("nonthermal capture context should be optional"),
            None
        );

        nonthermal.temperature = 300.0;
        assert_eq!(nonthermal.thermal_step(), 0);
        let error = accepted_cpu_thermal_capture_context(&nonthermal, 1.0e-14, false, false)
            .expect_err("forced thermal capture cannot invent a preceding interval");
        assert!(
            error.message.contains("no preceding thermal interval"),
            "unexpected forced-thermal error: {}",
            error.message
        );
    }

    #[test]
    fn fdm_cpu_accepted_state_snapshot_is_content_bound_and_strictly_scoped() {
        let plan = make_test_plan();
        let first = fdm_cpu_accepted_state_snapshot(
            &plan,
            5,
            5.0e-14,
            Some(1.0e-14),
            &format!("sha256:{}", "a".repeat(64)),
            &plan.initial_magnetization,
        )
        .expect("accepted state snapshot")
        .expect("supported simple FDM CPU lane");
        let changed = fdm_cpu_accepted_state_snapshot(
            &plan,
            5,
            5.0e-14,
            Some(1.0e-14),
            &format!("sha256:{}", "b".repeat(64)),
            &plan.initial_magnetization,
        )
        .expect("changed accepted state snapshot")
        .expect("supported simple FDM CPU lane");

        assert_eq!(first.schema_version, FDM_CPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA);
        first.validate().expect("valid strict lane snapshot");
        assert_eq!(first.clock.accepted_step, 5);
        assert_eq!(
            first.primary_carrier_ids,
            ["fdm.cpu.transactional-state-digest.v1"]
        );
        assert_eq!(first.clock_digest, changed.clock_digest);
        assert_ne!(first.state_digest, changed.state_digest);

        let invalid = fdm_cpu_accepted_state_snapshot(
            &plan,
            5,
            5.0e-14,
            Some(1.0e-14),
            "not-a-digest",
            &plan.initial_magnetization,
        )
        .expect_err("noncanonical carrier digest must fail closed");
        assert!(invalid.message.contains("transactional_state_digest"));

        let mut frozen = plan;
        frozen.frozen_spins = Some(resolved_frozen_spins_test_plan(vec![false; 16]));
        assert!(fdm_cpu_accepted_state_snapshot(
            &frozen,
            5,
            5.0e-14,
            Some(1.0e-14),
            &format!("sha256:{}", "a".repeat(64)),
            &frozen.initial_magnetization,
        )
        .expect("unsupported lane remains unavailable")
        .is_none());
    }

    #[test]
    fn simple_fdm_cpu_lane_emits_accepted_state_snapshot_from_final_transactional_state() {
        let plan = make_test_plan();
        let executed = execute_reference_fdm(&plan, 2.0e-14, &[], None, None)
            .expect("simple FDM CPU execution");
        let artifact = executed
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE)
            .expect("accepted state snapshot artifact");
        let snapshot: FdmCpuAcceptedStateSnapshotV1 =
            serde_json::from_slice(&artifact.bytes).expect("strict accepted state snapshot");
        let transaction = executed
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("FDM CPU transaction telemetry");
        let recomputed = crate::accepted_state_digests(
            snapshot.clock,
            &[crate::AcceptedPrimaryCarrier {
                carrier_id: "fdm.cpu.transactional-state-digest.v1",
                canonical_bytes: transaction.checkpoint_digest.as_bytes(),
            }],
        )
        .expect("recompute accepted state digest from the lane carrier");

        assert_eq!(
            snapshot.clock.accepted_step,
            transaction.accepted_step_count
        );
        assert_eq!(snapshot.clock_digest, recomputed.clock_digest);
        assert_eq!(snapshot.state_digest, recomputed.state_digest);
        assert_eq!(snapshot.clock.time_seconds, 2.0e-14);
        assert_eq!(snapshot.clock.dt_seconds, Some(1.0e-14));
    }

    #[test]
    fn reference_problem_rejects_short_antenna_mask_before_execution() {
        let mut plan = make_test_plan();
        plan.antenna_zeeman_masks = vec![fullmag_ir::ResolvedAntennaZeemanMaskIR {
            source: "antenna_1".into(),
            object: "magnet".into(),
            amplitude_b_t: 0.0,
            direction: [1.0, 0.0, 0.0],
            spatial_profile: None,
            waveform: None,
            field_xyz: vec![[0.0; 3]],
        }];
        let error = build_reference_problem(&plan)
            .err()
            .expect("short antenna mask must be rejected");
        assert!(error.message.contains("antenna Zeeman mask 'antenna_1'"));
    }

    #[test]
    fn reference_problem_materializes_rotated_interfacial_dmi_from_plan() {
        let mut plan = make_test_plan();
        plan.enable_exchange = false;
        plan.rotated_interfacial_dmi = Some(3.0e-3);
        plan.initial_magnetization = (0..16)
            .map(|flat| {
                let x = (flat % 4) as f64;
                let y = (flat / 4) as f64;
                [0.2 + 0.1 * x, -0.3 + 0.2 * y, 0.4 - 0.05 * x + 0.03 * y]
            })
            .collect();

        let problem = build_reference_problem(&plan).expect("reference problem should build");
        let state = problem
            .new_state(plan.initial_magnetization.clone())
            .expect("reference state should build");

        assert_eq!(problem.terms.rotated_interfacial_dmi, Some(3.0e-3));
        let rotated_field = problem.rotated_interfacial_dmi_field(state.magnetization());
        assert!(
            rotated_field
                .iter()
                .flatten()
                .any(|component| component.abs() > 0.0),
            "active rotated DMI must contribute to the FDM CPU effective field"
        );
        assert_eq!(
            problem.effective_field(&state).expect("effective field"),
            rotated_field
        );

        let observables = observe_state(&problem, &state).expect("runner observables");
        assert_eq!(observables.rotated_dmi_field, rotated_field);
        assert!(observables
            .dmi_field
            .iter()
            .flatten()
            .all(|component| *component == 0.0));
        assert_eq!(observables.effective_field, rotated_field);
        assert_eq!(
            observables.rotated_dmi_energy,
            problem.rotated_interfacial_dmi_energy_from_vectors(state.magnetization())
        );
        assert_eq!(
            select_state_observable_field(&observables, "H_rotated_dmi", true)
                .expect("scheduled rotated DMI field"),
            rotated_field
        );

        let mut direct = DirectFieldSnapshotCache::new(&problem, &state);
        assert_eq!(
            direct
                .select("H_rotated_dmi")
                .expect("direct rotated DMI field"),
            rotated_field
        );
        assert!(direct
            .select("H_dmi")
            .expect("conventional DMI field")
            .iter()
            .flatten()
            .all(|component| *component == 0.0));
        let density = direct
            .select_scalar("eden_rotated_dmi")
            .expect("direct rotated DMI energy density");
        let integrated = density.iter().sum::<f64>() * problem.cell_size.volume();
        assert!((integrated - observables.rotated_dmi_energy).abs() <= 1.0e-24);
        let integrated_total = direct
            .select_scalar("eden_total")
            .expect("total energy density")
            .iter()
            .sum::<f64>()
            * problem.cell_size.volume();
        assert!((integrated_total - observables.total_energy).abs() <= 1.0e-24);

        let stats = make_step_stats(0, 0.0, 1.0e-14, 0, &observables, &problem);
        assert_eq!(stats.e_rotated_dmi, observables.rotated_dmi_energy);
        assert_eq!(stats.e_dmi, observables.dmi_energy);
    }

    #[test]
    fn reference_problem_materializes_ku2_when_ku1_is_absent() {
        let mut plan = make_test_plan();
        plan.material.uniaxial_anisotropy_ku1 = None;
        plan.material.uniaxial_anisotropy_ku2 = Some(2.5e4);

        let problem = build_reference_problem(&plan).expect("reference problem should build");
        let anisotropy = problem
            .terms
            .uniaxial_anisotropy
            .expect("Ku2 alone must activate uniaxial anisotropy");
        assert_eq!(anisotropy.ku1, 0.0);
        assert_eq!(anisotropy.ku2, 2.5e4);
    }

    fn resolved_frozen_spins_test_plan(mask: Vec<bool>) -> ResolvedFrozenSpinsPlanIR {
        let active_dof_count = mask.len() as u64;
        let frozen_dof_count = mask.iter().filter(|frozen| **frozen).count() as u64;
        let free_dof_count = active_dof_count - frozen_dof_count;
        let mut hash = Sha256::new();
        hash.update(active_dof_count.to_le_bytes());
        hash.update(
            mask.iter()
                .map(|frozen| u8::from(*frozen))
                .collect::<Vec<_>>(),
        );
        let mask_sha256 = format!("{:x}", hash.finalize());
        ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
            constraint_ids: vec!["viewport-mask".to_string()],
            frozen_mask: mask,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            mask_sha256: mask_sha256.clone(),
            grid_or_mesh_fingerprint: "viewport-test-grid".to_string(),
            source_state_revision: Some(1),
            all_active_dofs_frozen: active_dof_count > 0 && free_dof_count == 0,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                evaluator_id: "selection.fdm_cell_center.v1".to_string(),
                constraint_ids: vec!["viewport-mask".to_string()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "viewport-mask".to_string(),
                    selector_sha256: "a".repeat(64),
                }],
                raw_candidate_dof_count: frozen_dof_count,
                inactive_candidate_dof_count: 0,
                active_dof_count,
                frozen_dof_count,
                free_dof_count,
                bounds_m: None,
                grid_or_mesh_fingerprint: "viewport-test-grid".to_string(),
                source_state_revision: Some(1),
                mask_sha256,
                resolved_reference_sha256: "b".repeat(64),
                warnings: Vec::new(),
            },
        }
    }

    #[test]
    fn all_frozen_time_evolution_advances_clock_without_changing_state() {
        let mut plan = make_test_plan();
        plan.frozen_spins = Some(resolved_frozen_spins_test_plan(vec![true; 16]));
        let initial = plan.initial_magnetization.clone();
        let endpoint = 5.0e-14;

        let executed = execute_reference_fdm(&plan, endpoint, &[], None, None)
            .expect("all-frozen analytical time advance");

        assert_eq!(executed.result.final_magnetization, initial);
        let completion = executed.result.completion.expect("stage completion");
        assert_eq!(
            completion.metric_name.as_deref(),
            Some("all_active_dofs_frozen_time_advance")
        );
        assert_eq!(
            executed.result.steps.last().map(|step| step.time),
            Some(endpoint)
        );
    }

    #[test]
    fn fully_frozen_time_evolution_still_publishes_the_initial_live_state() {
        let mut plan = make_test_plan();
        plan.frozen_spins = Some(resolved_frozen_spins_test_plan(vec![true; 16]));
        let display = crate::DisplaySelectionState::default;
        let mut updates = Vec::new();
        let mut observer = |update: StepUpdate| {
            updates.push(update);
            StepAction::Continue
        };
        let executed = execute_reference_fdm(
            &plan, 5.0e-14, &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: true,
                display_selection: Some(&display),
                interrupt_requested: None,
                on_step: &mut observer,
            }),
            None,
        ).expect("fully frozen time evolution");
        let initial = updates.first().expect("initial live observation");
        assert_eq!(initial.stats.step, 0);
        assert_eq!(initial.stats.time, 0.0);
        assert_eq!(initial.magnetization.as_ref().map(Vec::len), Some(48));
        assert_eq!(executed.result.completion.unwrap().metric_name.as_deref(),
            Some("all_active_dofs_frozen_time_advance"));
    }

    #[test]
    fn headless_fdm_steps_skip_full_observables_until_requested() {
        let plan = make_test_plan();
        assert_eq!(
            fdm_step_evaluation_request(&plan, 1.0e-14, &[], None),
            EvaluationRequest::Minimal
        );

        let scalar_schedule = [OutputSchedule {
            name: "E_total".to_string(),
            every_seconds: 1.0e-14,
            next_time: 1.0e-14,
            last_sampled_time: None,
        }];
        assert_eq!(
            fdm_step_evaluation_request(&plan, 1.0e-14, &scalar_schedule, None),
            EvaluationRequest::Full
        );
    }

    #[test]
    fn reference_construction_preserves_fixed_vs_adaptive_embedded_rk_policy() {
        let fixed = FdmPlanIR {
            integrator: Some(IntegratorChoice::Rk45),
            ..make_test_plan()
        };
        let (fixed_problem, _) = build_snapshot_problem_and_state(&fixed).expect("fixed problem");
        assert!(!fixed_problem.dynamics.adaptive_enabled);

        let adaptive = FdmPlanIR {
            fixed_timestep: None,
            adaptive_timestep: Some(AdaptiveTimeStepIR {
                tolerance_mode: AdaptiveToleranceModeIR::MaxError,
                atol: 1e-6,
                rtol: 0.0,
                dt_initial: Some(1e-15),
                dt_min: 1e-16,
                dt_max: Some(1e-14),
                safety: 0.9,
                growth_limit: 2.0,
                shrink_limit: 0.2,
                max_spin_rotation: None,
                norm_tolerance: None,
            }),
            ..fixed
        };
        let (adaptive_problem, _) =
            build_snapshot_problem_and_state(&adaptive).expect("adaptive problem");
        assert!(adaptive_problem.dynamics.adaptive_enabled);
        assert_eq!(adaptive_problem.dynamics.adaptive.dt_min, 1e-16);
        assert_eq!(adaptive_problem.dynamics.adaptive.dt_max, 1e-14);
    }

    #[test]
    fn reference_runner_executes_and_provenances_resolved_projection_policy() {
        let mut plan = make_test_plan();
        plan.projection_policy = Some(FdmProjectionPolicyIR::UnitSphere);

        let problem = build_reference_problem(&plan).expect("reference problem");
        assert_eq!(
            problem.dynamics.projection_policy,
            fullmag_engine::ProjectionPolicy::UnitSphere
        );

        let executed = execute_reference_fdm(&plan, 3e-14, &[], None, None)
            .expect("projected-RK reference run");
        let layout = executed
            .provenance
            .fdm_cpu_state_layout
            .expect("CPU FDM layout provenance");
        assert_eq!(layout.projection_policy.as_deref(), Some("unit_sphere"));
        assert_eq!(
            layout.projection_realization.as_deref(),
            Some(FdmProjectionPolicyIR::UNIT_SPHERE_REALIZATION_VERSION)
        );
    }

    #[test]
    fn reference_runner_publishes_cpu_adaptive_attempt_trace() {
        for integrator in [IntegratorChoice::Rk23, IntegratorChoice::Rk45] {
            let plan = FdmPlanIR {
                integrator: Some(integrator),
                fixed_timestep: None,
                adaptive_timestep: Some(AdaptiveTimeStepIR {
                    tolerance_mode: AdaptiveToleranceModeIR::MaxError,
                    atol: 1e-8,
                    rtol: 0.0,
                    dt_initial: Some(1e-12),
                    dt_min: 1e-18,
                    dt_max: Some(1e-12),
                    safety: 0.2,
                    growth_limit: 2.0,
                    shrink_limit: 0.2,
                    max_spin_rotation: None,
                    norm_tolerance: None,
                }),
                ..make_test_plan()
            };

            let executed = execute_reference_fdm(&plan, 3e-12, &[], None, None)
                .expect("adaptive reference run");
            let artifact = executed
                .auxiliary_artifacts
                .iter()
                .find(|artifact| artifact.relative_path == "solver/accepted_steps.v1.json")
                .expect("solver diagnostic trace artifact");
            let trace: serde_json::Value =
                serde_json::from_slice(&artifact.bytes).expect("trace JSON");
            let steps = trace["steps"]
                .as_array()
                .expect("adaptive diagnostic steps");

            assert!(steps.len() >= 3, "{integrator:?}: {steps:?}");
            for step in steps {
                let attempts = step["solver_attempts"].as_array().expect("attempt records");
                assert!(!attempts.is_empty(), "{integrator:?}: {step:?}");
                assert_eq!(
                    step["rejected_attempts"].as_u64().unwrap() as usize + 1,
                    attempts.len(),
                    "{integrator:?}: {step:?}"
                );
                assert_eq!(attempts.last().unwrap()["decision"], "accepted");
                assert_eq!(step["dt_suggested"], attempts.last().unwrap()["dt_next"]);
                for (index, attempt) in attempts.iter().enumerate() {
                    assert_eq!(attempt["attempt"], (index + 1) as u64);
                    assert_eq!(attempt["target_step"], step["step"]);
                }
            }
        }
    }

    #[test]
    fn thermal_run_continuation_matches_one_uninterrupted_run() {
        let mut plan = make_test_plan();
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(123),
            runtime_stream: None,
        });
        let whole = execute_reference_fdm(&plan, 1.0e-13, &[], None, None).expect("whole run");
        let first = execute_reference_fdm(&plan, 5.0e-14, &[], None, None).expect("first run");
        let first_index = first.provenance.fdm_cpu_step_transaction_telemetry.as_ref()
            .expect("first thermal counter").thermal_interval_index;
        assert_eq!(first_index, 5);
        plan.initial_magnetization = first.result.final_magnetization;
        plan.thermal_seed_config.as_mut().unwrap().runtime_stream =
            Some(fullmag_ir::ThermalStreamState { resolved_seed: 123, next_interval: first_index });
        let second = execute_reference_fdm(&plan, 5.0e-14, &[], None, None).expect("continued run");
        assert_eq!(second.provenance.fdm_cpu_step_transaction_telemetry.as_ref()
            .expect("continued thermal counter").thermal_interval_index, 10);
        for (actual, expected) in second.result.final_magnetization.iter().flatten()
            .zip(whole.result.final_magnetization.iter().flatten())
        {
            assert!((actual - expected).abs() < 1.0e-13, "{actual} != {expected}");
        }
    }

    #[test]
    fn reference_runner_publishes_cpu_step_transaction_telemetry() {
        let plan = FdmPlanIR {
            temperature: Some(300.0),
            ..make_test_plan()
        };
        let field_bytes =
            (plan.initial_magnetization.len() * std::mem::size_of::<Vector3>()) as u64;
        let executed =
            execute_reference_fdm(&plan, 3e-14, &[], None, None).expect("thermal reference run");
        let telemetry = executed
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .expect("CPU transaction telemetry");

        assert_eq!(
            telemetry.schema_version,
            "fullmag.fdm.cpu.step_transaction.v3"
        );
        assert!(telemetry.accepted_step_count > 0);
        assert_eq!(
            telemetry.accepted_state_publication_count,
            telemetry.accepted_step_count
        );
        assert_eq!(
            telemetry.accepted_state_publication_full_field_copy_count,
            telemetry.accepted_step_count
        );
        assert_eq!(
            telemetry.accepted_state_publication_copy_bytes,
            telemetry.accepted_step_count * field_bytes
        );
        assert_eq!(telemetry.final_state_sync_full_field_copy_count, 1);
        assert_eq!(telemetry.final_state_sync_copy_bytes, field_bytes);
        assert_eq!(telemetry.scheduled_field_snapshot_payload_count, 0);
        assert_eq!(telemetry.scheduled_field_snapshot_copy_bytes, 0);
        assert_eq!(telemetry.live_field_snapshot_payload_count, 0);
        assert_eq!(telemetry.live_field_snapshot_copy_bytes, 0);
        assert_eq!(telemetry.finalization_field_snapshot_payload_count, 0);
        assert_eq!(telemetry.finalization_field_snapshot_copy_bytes, 0);
        assert_eq!(
            telemetry.thermal_interval_index,
            telemetry.accepted_step_count
        );
        assert_eq!(
            telemetry.thermal_rng_draws,
            telemetry.thermal_interval_index
        );
        assert_eq!(telemetry.rollback_count, telemetry.rejected_attempt_count);
        assert!(telemetry.checkpoint_digest.starts_with("sha256:"));
    }

    #[test]
    fn reference_runner_splits_minimal_and_full_evaluation_telemetry() {
        let plan = make_test_plan();
        let minimal =
            execute_reference_fdm(&plan, 3e-14, &[], None, None).expect("headless reference run");
        let minimal_telemetry = minimal
            .provenance
            .fdm_cpu_evaluation_telemetry
            .as_ref()
            .expect("CPU evaluation telemetry");
        assert_eq!(
            minimal_telemetry.schema_version,
            "fullmag.fdm.cpu.evaluation.v1"
        );
        assert_eq!(minimal_telemetry.minimal_step_count, 2);
        assert_eq!(minimal_telemetry.full_step_count, 1);
        let minimal_copy = minimal
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("minimal CPU copy telemetry");
        assert_eq!(minimal_copy.accepted_state_publication_count, 3);
        assert_eq!(
            minimal_copy.accepted_state_publication_full_field_copy_count,
            3
        );

        let outputs = [OutputIR::Scalar {
            name: "E_total".to_string(),
            every_seconds: 1e-14,
        }];
        let full = execute_reference_fdm(&plan, 3e-14, &outputs, None, None)
            .expect("full-observable reference run");
        let full_telemetry = full
            .provenance
            .fdm_cpu_evaluation_telemetry
            .as_ref()
            .expect("CPU evaluation telemetry");
        assert_eq!(full_telemetry.minimal_step_count, 0);
        assert_eq!(full_telemetry.full_step_count, 3);
        assert!(full_telemetry.full_step_wall_time_ns > 0);
        let full_copy = full
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("full CPU copy telemetry");
        assert_eq!(
            full_copy.accepted_state_publication_copy_bytes,
            minimal_copy.accepted_state_publication_copy_bytes
        );
        assert_eq!(
            full_copy.accepted_state_publication_full_field_copy_count,
            minimal_copy.accepted_state_publication_full_field_copy_count
        );
    }

    #[test]
    fn coupled_fdm_reference_control_resolves_one_ulp_at_a_nonzero_origin() {
        let start = 1.0e-9_f64;
        let h = start.next_up() - start;
        let mut plan = make_test_plan();
        plan.time_stage.start_time_s = start;
        for dt in [h, 1.0e-13] {
            plan.fixed_timestep = Some(dt);
            let executed = execute_reference_fdm(&plan, h, &[], None, None).unwrap();
            let last = executed.result.steps.last().unwrap();
            assert_eq!((last.step, last.time, last.dt), (1, start.next_up(), h));
        }
        assert!(execute_reference_fdm(&plan, h / 4.0, &[], None, None).is_err());
        plan.fixed_timestep = Some(h / 4.0);
        assert!(execute_reference_fdm(&plan, h, &[], None, None).is_err());
    }

    #[test]
    fn fixed_step_endpoint_roundoff_respects_long_sampling_clocks_and_short_stages() {
        let dt = 1.0e-13;
        let endpoint = 3200.0 * dt;
        let accumulated = (0..3200).fold(0.0, |time, _| time + dt);
        assert!(accumulated < endpoint);
        assert!(super::stage_endpoint_reached(accumulated, endpoint, dt, true));
        assert!(!super::stage_endpoint_reached(accumulated, endpoint, dt, false));
        assert!(!super::stage_endpoint_reached(endpoint - dt * 1.0e-7, endpoint, dt, true));
        let one_ulp = f64::from_bits(endpoint.to_bits() + 1);
        assert!(!super::stage_endpoint_reached(endpoint, one_ulp, one_ulp - endpoint, true));
    }

    #[test]
    fn fixed_step_endpoint_roundoff_does_not_create_a_micro_step() {
        let mut plan = make_test_plan();
        plan.fixed_timestep = Some(1e-13);

        let executed = execute_reference_fdm(&plan, 6.0 * 1e-13, &[], None, None)
            .expect("fixed-step reference run");
        let evaluation = executed
            .provenance
            .fdm_cpu_evaluation_telemetry
            .expect("CPU evaluation telemetry");

        assert_eq!(evaluation.minimal_step_count, 5);
        assert_eq!(evaluation.full_step_count, 1);
        assert_eq!(
            executed
                .provenance
                .fdm_cpu_step_transaction_telemetry
                .expect("CPU transaction telemetry")
                .accepted_step_count,
            6
        );
    }

    #[test]
    fn adaptive_step_defers_attempt_record_materialization_outside_hot_path() {
        let plan = FdmPlanIR {
            integrator: Some(IntegratorChoice::Rk23),
            fixed_timestep: None,
            adaptive_timestep: Some(AdaptiveTimeStepIR {
                tolerance_mode: AdaptiveToleranceModeIR::MaxError,
                atol: 1e-8,
                rtol: 0.0,
                dt_initial: Some(1e-12),
                dt_min: 1e-18,
                dt_max: Some(1e-12),
                safety: 0.2,
                growth_limit: 2.0,
                shrink_limit: 0.2,
                max_spin_rotation: None,
                norm_tolerance: None,
            }),
            ..make_test_plan()
        };
        let (problem, mut state) = build_snapshot_problem_and_state(&plan).expect("problem");
        let mut state_soa = problem.soa_fast_path_supported().then(|| state.to_soa());
        let mut fft_workspace = problem.create_workspace();
        let mut integrator_bufs = problem.create_integrator_buffers();
        let (report, _) = step_reference_fdm_problem(
            &problem,
            &mut state,
            &mut state_soa,
            1e-12,
            &mut fft_workspace,
            &mut integrator_bufs,
            EvaluationRequest::Full,
        )
        .expect("adaptive step");
        let mut stats = StepStats {
            step: 1,
            time: report.time_seconds,
            dt: report.dt_used,
            ..StepStats::default()
        };

        apply_cpu_adaptive_attempt_telemetry(&mut stats, &integrator_bufs, &plan);

        assert!(!integrator_bufs.adaptive_attempts().is_empty());
        assert_eq!(stats.solver_attempts.capacity(), 0);
        assert!(stats.solver_attempts.is_empty());
    }

    #[test]
    fn reference_runner_publishes_terminal_adaptive_attempt_before_error() {
        let plan = FdmPlanIR {
            integrator: Some(IntegratorChoice::Rk23),
            fixed_timestep: None,
            adaptive_timestep: Some(AdaptiveTimeStepIR {
                tolerance_mode: AdaptiveToleranceModeIR::MaxError,
                atol: 1e-30,
                rtol: 0.0,
                dt_initial: Some(1e-6),
                dt_min: 1e-6,
                dt_max: Some(1e-6),
                safety: 0.2,
                growth_limit: 2.0,
                shrink_limit: 0.2,
                max_spin_rotation: None,
                norm_tolerance: None,
            }),
            external_field: Some([0.0, 1.0e6, 0.0]),
            ..make_test_plan()
        };
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-terminal-adaptive-attempt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        let context = crate::artifacts::FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "terminal-adaptive-attempt".to_string(),
            ir_version: "v0".to_string(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 16}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline =
            crate::artifact_pipeline::ArtifactPipeline::start(output_dir.clone(), context, 2)
                .expect("artifact pipeline");

        let error = execute_reference_fdm(&plan, 1e-6, &[], None, Some(pipeline.sender()))
            .expect_err("adaptive step must exhaust dt_min");
        assert!(error.message.contains("dt_min_exhausted"), "{error:?}");
        pipeline.finish().expect("artifact pipeline shutdown");

        let attempts = std::fs::read_to_string(output_dir.join("solver_attempts.csv"))
            .expect("terminal solver attempt artifact");
        let rows = attempts.lines().collect::<Vec<_>>();
        assert_eq!(rows.len(), 2, "{attempts}");
        assert!(rows[1].contains(",failed,dt_min_exhausted,"), "{attempts}");

        std::fs::remove_dir_all(output_dir).expect("remove test output");
    }

    #[test]
    fn batch_and_snapshot_share_plan_materialization_errors() {
        let mut plan = make_test_plan();
        plan.material.ms_field = Some(vec![800e3; 15]);

        let snapshot_error = build_snapshot_problem_and_state(&plan)
            .expect_err("snapshot construction must validate spatial material fields");
        let batch_error = execute_reference_fdm(&plan, 1e-14, &[], None, None)
            .expect_err("batch execution must validate the same spatial material fields");

        assert_eq!(batch_error.message, snapshot_error.message);
        assert!(
            batch_error.message.contains("Spatial fields"),
            "{batch_error:?}"
        );
        assert!(
            batch_error.message.contains("ms_field length"),
            "{batch_error:?}"
        );
    }

    #[test]
    fn reference_problem_keeps_kc3_only_cubic_anisotropy() {
        let mut plan = make_test_plan();
        plan.material.cubic_anisotropy_kc3 = Some(4.2e4);

        let (problem, _) = build_snapshot_problem_and_state(&plan).expect("materialized problem");
        let cubic = problem
            .terms
            .cubic_anisotropy
            .expect("Kc3 alone must enable cubic anisotropy");
        assert_eq!(cubic.kc1, 0.0);
        assert_eq!(cubic.kc2, 0.0);
        assert_eq!(cubic.kc3, 4.2e4);
    }

    #[test]
    fn reference_problem_materializes_thermal_spatial_and_periodic_plan_data() {
        let mut plan = make_test_plan();
        plan.enable_demag = true;
        plan.temperature = Some(321.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            runtime_stream: None,
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(77),
        });
        plan.fixed_timestep = Some(2e-14);
        plan.material.ms_field = Some(vec![800e3; 16]);
        plan.material.a_field = Some(vec![13e-12; 16]);
        plan.material.alpha_field = Some(vec![0.25; 16]);
        plan.periodicity = Some(FdmPeriodicityIR {
            axes: [
                IrAxisBoundary::Periodic,
                IrAxisBoundary::Open,
                IrAxisBoundary::Open,
            ],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([2, 0, 0]),
        });
        plan.resolved_periodic_images = plan
            .periodicity
            .as_ref()
            .expect("periodicity")
            .resolve_periodic_images(plan.grid.cells, plan.precision)
            .expect("resolved periodic workspace");

        let (problem, _) = build_snapshot_problem_and_state(&plan).expect("materialized problem");

        assert_eq!(problem.temperature, 321.0);
        assert_eq!(problem.thermal_dt, 2e-14);
        assert_eq!(problem.thermal_seed, 77);
        assert_eq!(problem.ms_field, plan.material.ms_field);
        assert_eq!(problem.a_field, plan.material.a_field);
        assert_eq!(problem.alpha_field, plan.material.alpha_field);
        assert_eq!(problem.boundary_policy.x, AxisBoundary::Periodic);
        assert_eq!(
            problem
                .resolved_periodic_workspace
                .expect("periodic workspace")
                .image_counts,
            [2, 0, 0]
        );
    }

    #[test]
    fn regional_drive_produces_distinct_field_and_energy_outputs() {
        let drive = RegionalFieldDriveIR {
            id: "drive".into(),
            name: "Drive".into(),
            kind: FieldDriveKindIR::Regional,
            enabled: true,
            target: FieldTargetIR::Global {},
            amplitude_b_t: 1e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::Constant,
            time_origin: FieldTimeOriginIR::StageLocal,
            activation: DriveActivationIR::AllTimeEvolution {},
            migration: None,
        };
        let h = 1e-3 / crate::MU0;
        let mut plan = FdmPlanIR {
            enable_exchange: false,
            regional_field_drive_bases: vec![ResolvedRegionalFieldDriveBasisIR {
                drive: drive.clone(),
                field_xyz: vec![[0.0, h, 0.0]; 16],
                projection_signature: "test".into(),
            }],
            time_stage: Default::default(),
            field_drives: vec![drive],
            ..make_test_plan()
        };
        plan.active_mask = Some((0..16).map(|index| index < 8).collect());
        plan.material.ms_field = Some((0..16).map(|index| 400e3 + index as f64 * 10e3).collect());
        let outputs = [
            OutputIR::Field {
                name: "H_drive".into(),
                every_seconds: 1e-14,
            },
            OutputIR::Field {
                name: "H_eff".into(),
                every_seconds: 1e-14,
            },
            OutputIR::Scalar {
                name: "E_drive".into(),
                every_seconds: 1e-14,
            },
        ];

        let executed = execute_reference_fdm(&plan, 1e-14, &outputs, None, None)
            .expect("regional drive reference run should succeed");
        let field = executed
            .field_snapshots
            .iter()
            .find(|snapshot| snapshot.name == "H_drive")
            .expect("H_drive snapshot");
        assert_eq!(field.component_count, 3);
        assert!(field
            .values
            .chunks_exact(3)
            .all(|value| { value[0] == 0.0 && value[1] == h && value[2] == 0.0 }));
        let effective_field = executed
            .field_snapshots
            .iter()
            .find(|snapshot| snapshot.name == "H_eff")
            .expect("H_eff snapshot");
        assert!(effective_field
            .values
            .chunks_exact(3)
            .all(|value| { value[0] == 0.0 && value[1] == h && value[2] == 0.0 }));
        assert!(executed.result.steps.iter().any(|step| step.e_drive != 0.0));
        for step in &executed.result.steps {
            assert_eq!(step.e_ex, 0.0);
            assert_eq!(step.e_demag, 0.0);
            assert_eq!(step.e_ani, 0.0);
            assert_eq!(step.e_dmi, 0.0);
            let energy_tolerance = 1e-12 * step.e_total.abs().max(step.e_drive.abs()).max(1e-30);
            assert!(
                (step.e_ext - step.e_drive).abs() <= energy_tolerance,
                "regional drive must appear once in external energy: e_ext={}, e_drive={}",
                step.e_ext,
                step.e_drive
            );
            assert!(
                (step.e_total - step.e_drive).abs() <= energy_tolerance,
                "regional drive must appear exactly once in total energy: e_total={}, e_drive={}",
                step.e_total,
                step.e_drive
            );
        }
    }

    #[test]
    fn solved_antenna_basis_uses_peak_current_stage_clock_and_exact_term_time() {
        let mut plan = make_test_plan();
        plan.time_stage.active_stage_id = Some("ringdown".into());
        plan.time_stage.start_time_s = 10.0;
        let projection_signature = format!(
            "verified:target_topology:{}",
            crate::antenna_field_solution::fdm_target_topology_digest(&plan).unwrap()
        );
        plan.solved_antenna_drive_bases = vec![ResolvedSolvedAntennaDriveBasisIR {
            drive: SolvedAntennaDriveIR {
                id: "antenna-drive".into(),
                name: "Antenna drive".into(),
                projection_ref: "projection".into(),
                port_mode_id: "common".into(),
                peak_current_a: 0.25,
                waveform: TimeDependenceIR::Sinusoidal {
                    frequency_hz: 0.25,
                    phase_rad: 0.0,
                    offset: 0.0,
                },
                bandwidth_declaration: None,
                time_origin: FieldTimeOriginIR::StageLocal,
                activation: DriveActivationIR::StageIds {
                    stage_ids: vec!["ringdown".into()],
                },
            },
            solution_id: "solution".into(),
            source_object_id: "antenna".into(),
            field_xyz_apm_per_a: vec![[4.0, 8.0, 12.0]; 16],
            projection_signature,
        }];

        let terms = resolved_regional_field_drives(&plan, plan.time_stage.start_time_s);
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].basis_field[0], [1.0, 2.0, 3.0]);
        assert!((terms[0].multiplier_at(11.0) - 1.0).abs() < 1.0e-12);
        let visual = resolved_antenna_zeeman_field_for_count(&plan, 16, 11.0);
        assert!(visual.iter().all(|value| {
            (value[0] - 1.0).abs() < 1.0e-12
                && (value[1] - 2.0).abs() < 1.0e-12
                && (value[2] - 3.0).abs() < 1.0e-12
        }));
        plan.solved_antenna_drive_bases[0].field_xyz_apm_per_a.pop();
        let error = build_reference_problem(&plan)
            .err()
            .expect("short solved antenna basis must be rejected before FDM execution");
        assert!(error.message.contains("expected 16 FDM cells"));
    }

    #[test]
    fn solved_antenna_all_time_evolution_is_inactive_during_relaxation() {
        let mut plan = make_test_plan();
        plan.time_stage.study_kind = StudyKindIR::Relaxation;
        plan.time_stage.active_stage_id = Some("relax".into());
        plan.solved_antenna_drive_bases = vec![ResolvedSolvedAntennaDriveBasisIR {
            drive: SolvedAntennaDriveIR {
                id: "relaxation-drive".into(),
                name: "Relaxation drive".into(),
                projection_ref: "projection".into(),
                port_mode_id: "common".into(),
                peak_current_a: 1.0,
                waveform: TimeDependenceIR::Constant,
                bandwidth_declaration: None,
                time_origin: FieldTimeOriginIR::StageLocal,
                activation: DriveActivationIR::AllTimeEvolution {},
            },
            solution_id: "solution".into(),
            source_object_id: "antenna".into(),
            field_xyz_apm_per_a: vec![[4.0, 8.0, 12.0]; 16],
            projection_signature: "verified".into(),
        }];

        assert!(resolved_regional_field_drives(&plan, 0.0).is_empty());
        assert!(resolved_antenna_zeeman_field_for_count(&plan, 16, 0.0)
            .iter()
            .all(|value| *value == [0.0, 0.0, 0.0]));
    }

    #[test]
    fn regional_drive_stage_local_restart_and_absolute_clock_are_distinct() {
        let mut plan = make_test_plan();
        plan.time_stage.start_time_s = 10.0;
        let make_basis = |time_origin, waveform| ResolvedRegionalFieldDriveBasisIR {
            drive: RegionalFieldDriveIR {
                id: "clock".into(),
                name: "Clock".into(),
                kind: FieldDriveKindIR::Regional,
                enabled: true,
                target: FieldTargetIR::Global {},
                amplitude_b_t: 1e-3,
                direction: [0.0, 1.0, 0.0],
                spatial_profile: FieldSpatialProfileIR::Uniform {},
                waveform,
                time_origin,
                activation: DriveActivationIR::AllTimeEvolution {},
                migration: None,
            },
            field_xyz: vec![[0.0, 1.0, 0.0]; 16],
            projection_signature: "clock".into(),
        };
        plan.regional_field_drive_bases = vec![make_basis(
            FieldTimeOriginIR::StageLocal,
            TimeDependenceIR::Pulse {
                t_on: 1.0,
                t_off: 2.0,
            },
        )];
        let local = resolved_regional_field_drives(&plan, plan.time_stage.start_time_s);
        assert_eq!(local[0].multiplier_at(11.5), 1.0);
        assert_eq!(local[0].multiplier_at(10.5), 0.0);

        plan.time_stage.start_time_s = 10.5;
        plan.time_stage.waveform_origin_time_s = Some(10.0);
        let resumed = resolved_regional_field_drives(&plan, plan.time_stage.start_time_s);
        assert_eq!(resumed[0].multiplier_at(11.25), 1.0);
        assert_eq!(resumed[0].multiplier_at(12.25), 0.0);

        plan.regional_field_drive_bases = vec![make_basis(
            FieldTimeOriginIR::Absolute,
            TimeDependenceIR::Pulse {
                t_on: 11.0,
                t_off: 12.0,
            },
        )];
        let absolute = resolved_regional_field_drives(&plan, plan.time_stage.start_time_s);
        assert_eq!(absolute[0].multiplier_at(11.5), 1.0);
        assert_eq!(absolute[0].multiplier_at(1.5), 0.0);
    }

    fn direct_minimizer_test_control() -> RelaxationControlIR {
        RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-3),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: Some(1.0e-6),
            },
        }
    }

    #[test]
    fn direct_minimizer_completion_reports_torque_convergence() {
        let completion = infer_direct_minimizer_completion(
            &direct_minimizer_test_control(),
            true,
            2,
            false,
            false,
            None,
            5.0e-4,
        );

        assert_eq!(completion.reason, Some(StageStopReason::Torque));
        assert_eq!(completion.metric_name.as_deref(), Some("max_torque_apm"));
        assert_eq!(completion.metric_value, Some(5.0e-4));
        assert_eq!(completion.threshold, Some(1.0e-3));
    }

    #[test]
    fn direct_minimizer_energy_plateau_can_certify_without_torque_convergence() {
        let control = RelaxationControlIR {
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: Some(1.0e-18),
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
            ..direct_minimizer_test_control()
        };
        let completion =
            infer_direct_minimizer_completion(&control, true, 8, false, false, Some(5.0e-19), 2.0);

        assert_eq!(completion.status, "completed");
        assert!(completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::Energy));
        assert_eq!(
            completion.metric_name.as_deref(),
            Some("total_energy_plateau_range_J")
        );
        assert_eq!(completion.metric_value, Some(5.0e-19));
        assert_eq!(completion.threshold, Some(1.0e-18));
    }

    #[test]
    fn direct_minimizer_completion_reports_gradient_when_torque_threshold_is_not_met() {
        let completion = infer_direct_minimizer_completion(
            &direct_minimizer_test_control(),
            false,
            2,
            true,
            false,
            None,
            2.0,
        );

        assert_eq!(completion.status, "failed");
        assert!(!completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::Gradient));
        assert_eq!(
            completion.metric_name.as_deref(),
            Some("numerical_stagnation")
        );
        assert_eq!(completion.metric_value, Some(1.0));
        assert_eq!(completion.threshold, Some(0.0));
    }

    #[test]
    fn direct_minimizer_completion_reports_max_steps() {
        let completion = infer_direct_minimizer_completion(
            &direct_minimizer_test_control(),
            false,
            10,
            false,
            false,
            None,
            2.0,
        );

        assert_eq!(completion.reason, Some(StageStopReason::MaxSteps));
        assert_eq!(completion.metric_name.as_deref(), Some("steps"));
        assert_eq!(completion.metric_value, Some(10.0));
        assert_eq!(completion.threshold, Some(10.0));
    }

    #[test]
    fn direct_minimizer_completion_reports_failed_descent() {
        let completion = infer_direct_minimizer_completion(
            &direct_minimizer_test_control(),
            false,
            0,
            false,
            false,
            None,
            2.0,
        );

        assert_eq!(completion.status, "failed");
        assert!(!completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::BackendError));
        assert_eq!(completion.metric_name, None);
    }

    #[test]
    fn direct_minimizer_nonfinite_gradient_reports_backend_error() {
        let completion = infer_direct_minimizer_completion(
            &direct_minimizer_test_control(),
            false,
            0,
            false,
            true,
            None,
            f64::NAN,
        );

        assert_eq!(completion.status, "failed");
        assert!(!completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::BackendError));
    }

    fn make_relaxation_precession_test_plan() -> FdmPlanIR {
        FdmPlanIR {
            grid: GridDimensions { cells: [1, 1, 1] },
            cell_size: [5e-9, 5e-9, 5e-9],
            region_mask: vec![0],
            active_mask: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Rk23),
            fixed_timestep: Some(1e-15),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(10),
                    max_relaxation_time_s: None,
                },
            }),
            enable_exchange: false,
            enable_demag: false,
            external_field: Some([0.0, 0.0, 8.0e5]),
            boundary_correction: None,
            boundary_geometry: None,
            inter_region_exchange: vec![],
            region_owner: Vec::new(),
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            static_external_field_xyz: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            oersted_realization: None,
            temperature: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            ..Default::default()
        }
    }

    #[test]
    fn cpu_snapshot_reuses_observation_fft_workspace_across_states() {
        let mut plan = make_test_plan();
        plan.enable_demag = true;
        plan.active_mask = Some((0..16).map(|i| i != 5 && i != 6).collect());
        plan.material.ms_field = Some((0..16).map(|i| if i < 8 { 4e5 } else { 8e5 }).collect());
        plan.initial_magnetization = (0..16).map(|i| [1.0, (i as f64) * 0.07, 0.2]).collect();
        let (problem, first) =
            build_snapshot_problem_and_state(&plan).expect("demag snapshot problem");
        let mut next_plan = plan.clone();
        next_plan.initial_magnetization = (0..16).map(|i| [0.2, 1.0, -(i as f64) * 0.04]).collect();
        let (_, mut second) = build_snapshot_problem_and_state(&next_plan).expect("second state");
        second.time_seconds = 2e-14;
        let mut workspace = problem.create_workspace();
        let original_workspace = workspace.telemetry();
        let solver_workspace = problem.create_workspace();
        let solver_original = solver_workspace.telemetry();
        let request = LivePreviewRequest {
            quantity: "m".into(),
            component: "3D".into(),
            all_layers: true,
            max_points: 0,
            ..Default::default()
        };
        let quantities = [
            "m",
            "H_ex",
            "H_demag",
            "H_eff",
            "torque",
            "eden_ex",
            "eden_demag",
            "eden_total",
        ];
        let mut previous_forward_count = 0;
        let mut previous_demag = None;
        for state in [&first, &second] {
            let fresh = snapshot_vector_fields_from_state_with_additional_effective_field(
                &problem,
                state,
                &quantities,
                &request,
                plan.grid.cells,
                plan.active_mask.as_deref(),
                None,
                None,
                None,
                None,
            )
            .expect("fresh snapshot");
            let reused = snapshot_vector_fields_from_state_with_additional_effective_field(
                &problem,
                state,
                &quantities,
                &request,
                plan.grid.cells,
                plan.active_mask.as_deref(),
                None,
                None,
                None,
                Some(&mut workspace),
            )
            .expect("reused snapshot");
            assert_eq!(fresh.len(), quantities.len());
            for (expected, actual) in fresh.iter().zip(&reused) {
                assert_eq!(expected.quantity, actual.quantity);
                assert_eq!(
                    expected.vector_field_values, actual.vector_field_values,
                    "workspace reuse changed {}",
                    expected.quantity
                );
            }
            let demag = reused
                .iter()
                .find(|field| field.quantity == "H_demag")
                .unwrap();
            assert!(
                demag.vector_field_values[15..21]
                    .iter()
                    .any(|value| value.abs() > 0.0),
                "inactive cells must retain their observable stray field"
            );
            if let Some(previous) = previous_demag {
                assert_ne!(
                    previous, demag.vector_field_values,
                    "a new state must not reuse old fields"
                );
            }
            previous_demag = Some(demag.vector_field_values.clone());
            let telemetry = workspace.telemetry();
            assert_eq!(
                telemetry.lifecycle_revision,
                original_workspace.lifecycle_revision
            );
            assert_eq!(
                telemetry.lifecycle_key_sha256,
                original_workspace.lifecycle_key_sha256
            );
            assert_eq!(
                telemetry.plan_creation_time_ns,
                original_workspace.plan_creation_time_ns
            );
            assert!(telemetry.forward_fft_count > previous_forward_count);
            previous_forward_count = telemetry.forward_fft_count;
        }
        assert_eq!(
            solver_workspace.telemetry(),
            solver_original,
            "observation FFT work must not enter solver workspace telemetry"
        );
    }

    #[test]
    fn snapshot_preview_m_uses_direct_state_without_reobserving_state() {
        reset_observe_state_calls();

        let plan = FdmPlanIR {
            initial_magnetization: vec![
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [-1.0, 0.0, 0.0],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, -1.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 1.0],
                [1.0, 0.0, 1.0],
                [-1.0, -1.0, 0.0],
                [0.0, -1.0, -1.0],
                [-1.0, 0.0, -1.0],
                [1.0, -1.0, 0.0],
                [0.0, 1.0, -1.0],
                [-1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
            ],
            ..make_test_plan()
        };

        let preview = snapshot_preview(
            &plan,
            &LivePreviewRequest {
                quantity: "m".to_string(),
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("magnetization preview should build");

        assert_eq!(preview.quantity, "m");
        assert_eq!(preview.vector_field_values.len(), 16 * 3);
        assert_eq!(
            observe_state_call_count(),
            0,
            "magnetization preview should read the state directly"
        );
    }

    #[test]
    fn snapshot_preview_rejects_unimplemented_cpu_fft_backend_for_demag() {
        let plan = FdmPlanIR {
            enable_exchange: false,
            enable_demag: true,
            fft: Some(FdmFftPlanIR {
                requested_backend: "fftw".to_string(),
            }),
            ..make_test_plan()
        };

        let err = match snapshot_preview(
            &plan,
            &LivePreviewRequest {
                quantity: "H_demag".to_string(),
                auto_scale_enabled: false,
                ..Default::default()
            },
        ) {
            Ok(_) => panic!("demag preview should reject unimplemented CPU FFT backend"),
            Err(err) => err,
        };

        assert!(err.message.contains("fdm.demag.fft_backend"));
        assert!(err.message.contains("fftw"));
        assert!(err
            .message
            .contains("supported CPU FDM FFT backends: auto, rustfft"));
    }

    #[test]
    fn snapshot_preview_exposes_resolved_frozen_spins_as_binary_scalar_quantity() {
        let mut mask = vec![false; 16];
        mask[1] = true;
        mask[14] = true;
        let plan = FdmPlanIR {
            frozen_spins: Some(resolved_frozen_spins_test_plan(mask.clone())),
            ..make_test_plan()
        };

        let preview = snapshot_preview(
            &plan,
            &LivePreviewRequest {
                quantity: "frozen_spins".to_string(),
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("Frozen Spins scalar preview should build from the active runtime mask");

        assert_eq!(preview.quantity, "frozen_spins");
        assert_eq!(preview.unit, "1");
        assert_eq!(preview.spatial_kind, "grid");
        assert_eq!(
            preview.vector_field_values,
            mask.into_iter().map(f64::from).collect::<Vec<_>>()
        );
        assert!(can_materialize_preview_quantity(QuantityId::FrozenSpins));
    }

    #[test]
    fn snapshot_vector_fields_share_direct_effective_field_cache_without_reobserving_state() {
        reset_observe_state_calls();
        reset_direct_field_assembly_calls();

        let fields = snapshot_vector_fields(
            &make_test_plan(),
            &["H_eff", "torque"],
            &LivePreviewRequest {
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("direct vector previews should build");

        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            vec!["H_eff", "torque"]
        );
        assert_eq!(
            observe_state_call_count(),
            0,
            "direct vector previews should not force a full observables pass"
        );
        assert_eq!(
            direct_h_eff_assembly_call_count(),
            1,
            "H_eff and torque preview should share one direct effective-field assembly"
        );
    }

    #[test]
    fn direct_preview_provider_owns_antenna_field_materialization() {
        let plan = make_test_plan();
        let (problem, state) =
            build_snapshot_problem_and_state(&plan).expect("reference snapshot state");
        let antenna_field = vec![[1.0, 2.0, 3.0]; state.magnetization().len()];
        let mut direct_fields = DirectFieldSnapshotCache::new_with_source_fields(
            &problem,
            &state,
            None,
            Some(&antenna_field),
            None,
        );

        let values = select_direct_preview_values(&mut direct_fields, "H_ant")
            .expect("antenna materializer should not error");
        assert!(
            matches!(values, Some(DirectPreviewValues::Vector(values)) if values == antenna_field)
        );
        assert!(can_materialize_preview_quantity(QuantityId::HAnt));
    }

    #[test]
    fn snapshot_vector_fields_exposes_resolved_fdm_material_scalars() {
        reset_observe_state_calls();

        let plan = FdmPlanIR {
            material: FdmMaterialIR {
                ms_field: Some(vec![
                    8.0e5, 7.0e5, 6.0e5, 5.0e5, 4.0e5, 3.0e5, 2.0e5, 1.0e5, 8.1e5, 7.1e5, 6.1e5,
                    5.1e5, 4.1e5, 3.1e5, 2.1e5, 1.1e5,
                ]),
                a_field: Some(vec![
                    1.0e-11, 1.1e-11, 1.2e-11, 1.3e-11, 1.4e-11, 1.5e-11, 1.6e-11, 1.7e-11,
                    1.8e-11, 1.9e-11, 2.0e-11, 2.1e-11, 2.2e-11, 2.3e-11, 2.4e-11, 2.5e-11,
                ]),
                alpha_field: Some(vec![
                    0.01, 0.02, 0.03, 0.04, 0.05, 0.06, 0.07, 0.08, 0.09, 0.10, 0.11, 0.12, 0.13,
                    0.14, 0.15, 0.16,
                ]),
                ..make_test_plan().material
            },
            ..make_test_plan()
        };

        let fields = snapshot_vector_fields(
            &plan,
            &["mat_ms", "mat_aex", "mat_alpha"],
            &LivePreviewRequest {
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("material scalar previews should build");

        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            vec!["mat_ms", "mat_aex", "mat_alpha"]
        );
        assert_eq!(
            fields[0].vector_field_values,
            plan.material.ms_field.as_ref().expect("ms field").clone()
        );
        assert_eq!(
            fields[1].vector_field_values,
            plan.material.a_field.as_ref().expect("a field").clone()
        );
        assert_eq!(
            fields[2].vector_field_values,
            plan.material
                .alpha_field
                .as_ref()
                .expect("alpha field")
                .clone()
        );
        assert_eq!(
            observe_state_call_count(),
            0,
            "material scalar previews should not force a full observables pass"
        );
    }

    #[test]
    fn snapshot_h_demag_keeps_stray_field_in_inactive_fdm_cells() {
        let mut plan = make_test_plan();
        plan.enable_demag = true;
        plan.enable_exchange = false;
        plan.active_mask = Some(
            std::iter::once(true)
                .chain(std::iter::repeat_n(false, 15))
                .collect(),
        );
        plan.initial_magnetization = std::iter::once([1.0, 0.0, 0.0])
            .chain(std::iter::repeat_n([0.0, 0.0, 0.0], 15))
            .collect();

        let fields = snapshot_vector_fields(
            &plan,
            &["H_demag"],
            &LivePreviewRequest {
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("H_demag preview should build");
        let field = fields.first().expect("H_demag preview should be present");

        assert_eq!(field.quantity, "H_demag");
        assert_eq!(field.active_mask, plan.active_mask);
        assert!(
            field.vector_field_values[3..6]
                .iter()
                .any(|component| component.abs() > 0.0),
            "inactive FDM cells should retain H_demag for airbox vectors"
        );
    }

    #[test]
    fn snapshot_h_ext_keeps_zeeman_field_in_inactive_fdm_cells() {
        let mut plan = make_test_plan();
        plan.enable_demag = false;
        plan.enable_exchange = false;
        plan.external_field = Some([2.0, -3.0, 4.0]);
        plan.active_mask = Some(
            std::iter::once(true)
                .chain(std::iter::repeat_n(false, 15))
                .collect(),
        );

        let fields = snapshot_vector_fields(
            &plan,
            &["H_ext"],
            &LivePreviewRequest {
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("H_ext preview should build");
        let field = fields.first().expect("H_ext preview should be present");

        assert_eq!(field.quantity, "H_ext");
        assert_eq!(&field.vector_field_values[3..6], &[2.0, -3.0, 4.0]);
    }

    #[test]
    fn snapshot_h_eff_composes_full_domain_demag_and_zeeman_in_inactive_cells() {
        let mut plan = make_test_plan();
        plan.enable_demag = true;
        plan.enable_exchange = false;
        plan.external_field = Some([2.0, -3.0, 4.0]);
        plan.active_mask = Some(
            std::iter::once(true)
                .chain(std::iter::repeat_n(false, 15))
                .collect(),
        );
        plan.initial_magnetization = std::iter::once([1.0, 0.0, 0.0])
            .chain(std::iter::repeat_n([0.0, 0.0, 0.0], 15))
            .collect();

        let fields = snapshot_vector_fields(
            &plan,
            &["H_demag", "H_eff"],
            &LivePreviewRequest {
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("full-domain field previews should build");
        let demag = fields
            .iter()
            .find(|field| field.quantity == "H_demag")
            .expect("H_demag preview should be present");
        let effective = fields
            .iter()
            .find(|field| field.quantity == "H_eff")
            .expect("H_eff preview should be present");

        for component in 0..3 {
            assert_eq!(
                effective.vector_field_values[3 + component],
                demag.vector_field_values[3 + component] + [2.0, -3.0, 4.0][component],
            );
        }
    }

    #[test]
    fn snapshot_vector_fields_materializes_energy_density_quantities_for_frontend() {
        let plan = FdmPlanIR {
            enable_demag: true,
            interfacial_dmi: Some(1.0e-3),
            external_field: Some([0.0, 0.0, 1.0]),
            material: fullmag_ir::FdmMaterialIR {
                uniaxial_anisotropy_ku1: Some(1.0e5),
                ..make_test_plan().material
            },
            ..make_test_plan()
        };
        let quantities = crate::quantities::field_materialization_quantity_ids();
        let active = crate::quantities::active_fdm_preview_quantities(
            crate::dispatch::FdmEngine::CpuReference,
            &plan,
            &quantities,
        );
        assert_eq!(
            active,
            vec![
                "m",
                "H_ex",
                "H_demag",
                "H_ext",
                "H_eff",
                "torque",
                "H_ani",
                "H_dmi",
                "eden_ex",
                "eden_demag",
                "eden_ext",
                "eden_ani",
                "eden_dmi",
                "eden_total",
                "mat_ms",
                "mat_aex",
                "mat_alpha",
            ]
        );

        let fields = snapshot_vector_fields(
            &plan,
            &active,
            &LivePreviewRequest {
                auto_scale_enabled: false,
                ..Default::default()
            },
        )
        .expect("field materialization should build frontend payloads");
        let field_ids = fields
            .iter()
            .map(|field| field.quantity.as_str())
            .collect::<Vec<_>>();
        assert_eq!(field_ids, active);

        for id in [
            "eden_ex",
            "eden_demag",
            "eden_ext",
            "eden_ani",
            "eden_dmi",
            "eden_total",
        ] {
            assert!(
                field_ids.contains(&id),
                "{id} should be returned by explicit field materialization"
            );
            let field = fields
                .iter()
                .find(|field| field.quantity == id)
                .expect("checked field id should exist");
            assert_eq!(field.unit, "J/m³");
            assert_eq!(field.vector_field_values.len(), 16);
        }
        assert!(!field_ids.contains(&"E_total"));
    }

    #[test]
    fn uniform_relaxation_produces_stable_energy() {
        let plan = make_test_plan();
        let result =
            execute_reference_fdm(&plan, 1e-12, &[], None, None).expect("run should succeed");

        assert_eq!(result.result.status, RunStatus::Completed);
        assert!(!result.result.steps.is_empty());
        for step in &result.result.steps {
            assert!(
                step.e_ex.abs() < 1e-30,
                "uniform m should have zero exchange energy, got {}",
                step.e_ex
            );
        }
    }

    #[test]
    fn random_initial_relaxes_with_decreasing_energy() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);

        let plan = FdmPlanIR {
            initial_magnetization: random_m0,
            ..make_test_plan()
        };

        let result =
            execute_reference_fdm(&plan, 5e-12, &[], None, None).expect("run should succeed");

        assert_eq!(result.result.status, RunStatus::Completed);
        let first_energy = result.result.steps.first().unwrap().e_ex;
        let last_energy = result.result.steps.last().unwrap().e_ex;
        assert!(
            last_energy <= first_energy,
            "exchange energy should decrease during relaxation: {} -> {}",
            first_energy,
            last_energy
        );
    }

    #[test]
    fn exchange_energy_respects_planned_material_parameters() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);
        let base_plan = FdmPlanIR {
            initial_magnetization: random_m0.clone(),
            ..make_test_plan()
        };
        let stronger_exchange_plan = FdmPlanIR {
            initial_magnetization: random_m0,
            material: FdmMaterialIR {
                exchange_stiffness: base_plan.material.exchange_stiffness * 2.0,
                ..base_plan.material.clone()
            },
            ..make_test_plan()
        };

        let base_result = execute_reference_fdm(&base_plan, 1e-14, &[], None, None)
            .expect("base run should succeed");
        let stronger_result =
            execute_reference_fdm(&stronger_exchange_plan, 1e-14, &[], None, None)
                .expect("scaled run should succeed");

        let base_initial = base_result.result.steps.first().unwrap().e_ex;
        let stronger_initial = stronger_result.result.steps.first().unwrap().e_ex;
        let ratio = stronger_initial / base_initial;
        assert!(
            (ratio - 2.0).abs() < 1e-9,
            "exchange energy should scale with A: got ratio {}",
            ratio
        );
    }

    #[test]
    fn scheduled_fields_include_initial_and_final_snapshots() {
        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(42, 16),
            enable_demag: true,
            external_field: Some([1e5, 0.0, 0.0]),
            ..make_test_plan()
        };
        let outputs = [
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Field {
                name: "H_ex".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Field {
                name: "H_demag".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Field {
                name: "H_ext".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Field {
                name: "H_eff".to_string(),
                every_seconds: 100e-12,
            },
            OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 100e-12,
            },
        ];

        let executed = execute_reference_fdm(&plan, 1e-12, &outputs, None, None)
            .expect("scheduled field run should succeed");

        for field_name in ["m", "H_ex", "H_demag", "H_ext", "H_eff"] {
            let snapshots = executed
                .field_snapshots
                .iter()
                .filter(|snapshot| snapshot.name == field_name)
                .collect::<Vec<_>>();
            assert_eq!(
                snapshots.len(),
                2,
                "{field_name} should have initial and final snapshots"
            );
            assert_eq!(snapshots[0].step, 0);
            assert!(snapshots[1].step > 0);
        }
        let telemetry = executed
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("CPU field-copy telemetry");
        let field_bytes =
            (plan.initial_magnetization.len() * std::mem::size_of::<Vector3>()) as u64;
        assert_eq!(telemetry.scheduled_field_snapshot_payload_count, 5);
        assert_eq!(
            telemetry.scheduled_field_snapshot_copy_bytes,
            5 * field_bytes
        );
        assert_eq!(telemetry.finalization_field_snapshot_payload_count, 5);
        assert_eq!(
            telemetry.finalization_field_snapshot_copy_bytes,
            5 * field_bytes
        );
        assert_eq!(telemetry.live_field_snapshot_payload_count, 0);
        assert_eq!(telemetry.live_field_snapshot_copy_bytes, 0);
    }

    #[test]
    fn mixed_prescribed_energy_fields_keep_each_initial_scheduled_and_terminal_state() {
        let plan = FdmPlanIR {
            mel_b1: Some(-3.0e6),
            mel_uniform_strain: Some([0.002, 0.0, 0.0, 0.0, 0.0, 0.0]),
            static_external_field_xyz: Some(vec![[5.0e3, 0.0, 0.0]; 16]),
            ..make_test_plan()
        };
        let dt = plan.fixed_timestep.unwrap();
        let ms = plan.material.saturation_magnetisation;
        let density = -3.0e6 * 0.002;
        let total = density - crate::MU0 * ms * 5.0e3;
        let h_x = -2.0 * density / (crate::MU0 * ms);
        let volume = plan.cell_size.iter().product::<f64>() * 16.0;
        for save_scalar in [false, true] {
            let mut outputs: Vec<_> = ["H_mel", "eden_ex", "eden_mel", "eden_total"]
                .into_iter().map(|name| OutputIR::Field {
                    name: name.into(), every_seconds: 2.0 * dt,
                }).collect();
            outputs.push(OutputIR::Snapshot {
                field: "H_mel".into(), component: "y".into(),
                every_seconds: 2.0 * dt, layer: None,
            });
            if save_scalar {
                outputs.push(OutputIR::Scalar { name: "E_total".into(), every_seconds: 2.0 * dt });
            }
            let end = 2.0 * dt + 0.5e-18;
            let run = execute_reference_fdm(&plan, end, &outputs, None, None).unwrap();
            for (name, components, expected) in [("H_mel", 3, h_x), ("H_mel.y", 3, 0.0),
                ("eden_ex", 1, 0.0), ("eden_mel", 1, density), ("eden_total", 1, total)] {
                let samples: Vec<_> = run.field_snapshots.iter().filter(|s| s.name == name).collect();
                assert_eq!(samples.iter().map(|s| s.step).collect::<Vec<_>>(), [0, 2, 3], "{name}");
                for sample in samples {
                    assert_eq!(sample.component_count, components as u8);
                    assert_eq!(sample.component_order, if components == 1 { "scalar" } else { "xyz" });
                    assert_eq!(sample.values.len(), 16 * components);
                    for value in sample.values.chunks_exact(components) {
                        assert!((value[0] - expected).abs() <= 1e-10 * expected.abs().max(1.0));
                        assert!(value[1..].iter().all(|v| *v == 0.0));
                    }
                }
            }
            let last = run.result.steps.last().unwrap();
            assert_eq!((last.step, last.time), (3, end));
            assert!((last.e_total - total * volume).abs() <= 1e-10 * (total * volume).abs());
        }
    }

    #[test]
    fn scheduled_field_copy_receipt_counts_each_due_snapshot_once() {
        let plan = make_test_plan();
        let outputs = [
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: 1e-14,
            },
            OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1e-14,
            },
        ];

        let executed = execute_reference_fdm(&plan, 3e-14, &outputs, None, None)
            .expect("scheduled field-copy receipt run");
        let telemetry = executed
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("CPU field-copy telemetry");
        let field_bytes =
            (plan.initial_magnetization.len() * std::mem::size_of::<Vector3>()) as u64;

        assert_eq!(executed.field_snapshots.len(), 4);
        assert_eq!(telemetry.scheduled_field_snapshot_payload_count, 4);
        assert_eq!(
            telemetry.scheduled_field_snapshot_copy_bytes,
            4 * field_bytes
        );
        assert_eq!(telemetry.finalization_field_snapshot_payload_count, 0);
        assert_eq!(telemetry.finalization_field_snapshot_copy_bytes, 0);
    }

    #[test]
    fn static_demag_cube_observes_each_prescribed_orientation_without_a_step() {
        let mut plan = make_test_plan();
        plan.grid.cells = [2; 3];
        plan.cell_size = [1e-9; 3];
        plan.region_mask = vec![0; 8];
        plan.enable_exchange = false;
        plan.enable_demag = true;
        plan.material.saturation_magnetisation = 1.0 / crate::MU0;
        plan.fixed_timestep = None;
        plan.time_stage.start_time_s = 2e-10;
        plan.time_stage.static_field_probe = Some(fullmag_ir::StaticFieldProbeIR {
            quantity: fullmag_ir::StaticFieldQuantityIR::Demag,
        });
        for axis in 0..3 {
            let mut m = [0.0; 3];
            m[axis] = 1.0;
            plan.initial_magnetization = vec![m; 8];
            let run = execute_reference_fdm(&plan, 0.0, &[], None, None).unwrap();
            assert!(run.provenance.timestep_policy.is_none());
            assert_eq!(run.result.final_magnetization, plan.initial_magnetization);
            assert_eq!(run.result.steps.len(), 1);
            let row = &run.result.steps[0];
            assert_eq!((row.step, row.time, row.dt), (0, plan.time_stage.start_time_s, 0.0));
            let observation = crate::static_field_probe::measurement(&run).unwrap().unwrap();
            let result = serde_json::to_value(observation).unwrap();
            assert_eq!(result["quantity"], "H_demag");
            assert_eq!(result["unit"], "A/m");
            assert!((result["magnetic_volume_m3"].as_f64().unwrap() - 8e-27).abs() < 1e-40);
            for component in 0..3 {
                let expected = if axis == component { -1.0 / 3.0 } else { 0.0 };
                let measured = crate::MU0 * result["average"][component].as_f64().unwrap();
                assert!((measured - expected).abs() <= 5e-4, "{axis}/{component}: {measured}");
            }
        }
        assert!(execute_reference_fdm(&plan, 1e-17, &[], None, None).is_err());
        plan.time_stage.static_field_probe = None;
        assert!(execute_reference_fdm(&plan, 0.0, &[], None, None).is_err());
    }

    #[test]
    fn demag_and_external_terms_produce_nonzero_observables() {
        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(7, 16),
            enable_exchange: false,
            enable_demag: true,
            external_field: Some([5e4, 0.0, 0.0]),
            ..make_test_plan()
        };

        let executed =
            execute_reference_fdm(&plan, 1e-14, &[], None, None).expect("run should succeed");
        let stats = executed.result.steps.first().expect("scalar trace");

        assert!(stats.e_demag.is_finite());
        assert!(stats.e_ext.is_finite());
        assert!(stats.e_total.is_finite());
    }

    #[test]
    fn scalar_only_due_outputs_use_step_report_without_reobserving_state() {
        let grid = GridShape::new(1, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let state = problem
            .new_state(vec![[1.0, 0.0, 0.0]])
            .expect("state should build");
        let report = StepReport {
            time_seconds: state.time_seconds,
            dt_used: 2e-15,
            step_rejected: false,
            suggested_next_dt: None,
            exchange_energy_joules: 1.0,
            demag_energy_joules: 2.0,
            external_energy_joules: 3.0,
            anisotropy_energy_joules: 7.0,
            dmi_energy_joules: 11.0,
            total_energy_joules: 24.0,
            max_effective_field_amplitude: 11.0,
            max_demag_field_amplitude: 5.0,
            max_rhs_amplitude: 17.0,
            max_rhs_all_amplitude: 17.0,
            max_torque_Apm: 19.0,
            max_torque_all_Apm: 19.0,
            abm3: None,
        };
        let mut scalar_schedules = vec![OutputSchedule {
            name: "E_total".to_string(),
            every_seconds: 1.0,
            next_time: 0.0,
            last_sampled_time: None,
        }];
        let mut field_schedules = Vec::new();
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            4,
            report.dt_used,
            23,
            Some(&report),
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("scalar row should record");

        let stats = steps.first().expect("recorded scalar row");
        assert_eq!(stats.step, 4);
        assert_eq!(stats.dt, report.dt_used);
        assert_eq!(stats.e_ex, report.exchange_energy_joules);
        assert_eq!(stats.e_demag, report.demag_energy_joules);
        assert_eq!(stats.e_ext, report.external_energy_joules);
        assert_eq!(stats.e_ani, report.anisotropy_energy_joules);
        assert_eq!(stats.e_dmi, report.dmi_energy_joules);
        assert_eq!(stats.e_total, report.total_energy_joules);
        assert_eq!(stats.max_dm_dt, report.max_rhs_amplitude);
        assert_eq!(stats.max_rhs_norm_per_s, report.max_rhs_amplitude);
        assert_eq!(stats.max_torque_Apm, report.max_torque_Apm);
        assert_eq!(stats.mx, 1.0);
        assert_eq!(stats.my, 0.0);
        assert_eq!(stats.mz, 0.0);
    }

    #[test]
    fn live_scalar_updates_use_step_report_without_reobserving_every_step() {
        reset_observe_state_calls();

        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(13, 16),
            ..make_test_plan()
        };
        let mut live_updates = 0usize;
        let mut on_step = |update: StepUpdate| -> StepAction {
            live_updates += 1;
            if update.magnetization.is_some() {
                return StepAction::Continue;
            }
            assert!(update.magnetization.is_none());
            assert!(update.preview_field.is_none());
            assert!(update.cached_preview_fields.is_none());
            StepAction::Continue
        };

        let executed = execute_reference_fdm(
            &plan,
            3e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("live scalar-only CPU FDM run should succeed");

        assert_eq!(executed.result.status, RunStatus::Completed);
        assert!(live_updates >= 2, "expected per-step live updates");

        let observe_calls = observe_state_call_count();
        assert!(
            observe_calls <= 3,
            "scalar-only live updates should reuse StepReport instead of reobserving every step; observe_state calls: {observe_calls}"
        );
    }

    #[test]
    fn pre_requested_live_interrupt_cancels_before_the_first_step() {
        let plan = make_test_plan();
        let interrupt_requested = std::sync::atomic::AtomicBool::new(true);
        let mut live_updates = 0usize;
        let mut on_step = |_update: StepUpdate| -> StepAction {
            live_updates += 1;
            StepAction::Continue
        };

        let executed = execute_reference_fdm(
            &plan,
            3e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: Some(&interrupt_requested),
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("pre-requested CPU interrupt should cancel cleanly");

        assert_eq!(executed.result.status, RunStatus::Cancelled);
        assert_eq!(live_updates, 0);
        assert_eq!(
            executed
                .provenance
                .fdm_cpu_step_transaction_telemetry
                .as_ref()
                .expect("CPU step transaction telemetry")
                .accepted_step_count,
            0
        );
    }

    #[test]
    fn live_direct_preview_uses_state_without_reobserving_every_refresh() {
        reset_observe_state_calls();

        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(19, 16),
            ..make_test_plan()
        };
        let display_selection = || {
            let mut state = crate::DisplaySelectionState::default();
            state.selection.quantity = "m".to_string();
            state.selection.every_n = 1;
            state
        };
        let mut preview_updates = 0usize;
        let mut on_step = |update: StepUpdate| -> StepAction {
            if update.magnetization.is_some() {
                assert!(update.cached_preview_fields.is_some());
                return StepAction::Continue;
            }
            if update.preview_field.is_some() {
                preview_updates += 1;
            }
            assert!(update.magnetization.is_none());
            assert!(update.cached_preview_fields.is_none());
            StepAction::Continue
        };

        let executed = execute_reference_fdm(
            &plan,
            3e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: false,
                display_selection: Some(&display_selection),
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("live direct-preview CPU FDM run should succeed");

        assert_eq!(executed.result.status, RunStatus::Completed);
        assert!(preview_updates >= 2, "expected repeated preview updates");
        let observe_calls = observe_state_call_count();
        assert!(
            observe_calls <= 2,
            "direct live previews should not force full observables every refresh; observe_state calls: {observe_calls}"
        );
    }

    #[test]
    fn live_magnetization_payload_reads_state_without_reobserving_every_refresh() {
        reset_observe_state_calls();

        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(29, 16),
            ..make_test_plan()
        };
        let mut magnetization_updates = 0usize;
        let mut terminal_fragment_updates = 0usize;
        let mut terminal_quantities = std::collections::BTreeSet::new();
        let mut terminal_field_clocks = Vec::new();
        let mut terminal_m_digests = Vec::new();
        let mut expected_live_payload_count = 0u64;
        let mut expected_live_copy_bytes = 0u64;
        let mut on_step = |update: StepUpdate| -> StepAction {
            if let Some(values) = update.magnetization.as_ref() {
                magnetization_updates += 1;
                assert_eq!(values.len(), plan.initial_magnetization.len() * 3);
                expected_live_payload_count += 1;
                expected_live_copy_bytes += (values.len() * std::mem::size_of::<f64>()) as u64;
            }
            if let Some(field) = update.preview_field.as_ref() {
                expected_live_payload_count += 1;
                expected_live_copy_bytes +=
                    (field.vector_field_values.len() * std::mem::size_of::<f64>()) as u64;
            }
            assert!(update.preview_field.is_none());
            if update.terminal_field_snapshot {
                terminal_fragment_updates += 1;
                assert!(update.magnetization.is_some());
                let fields = update
                    .cached_preview_fields
                    .as_ref()
                    .expect("terminal fragment should carry one field");
                assert_eq!(fields.len(), 1, "terminal fragments are quantity scoped");
                assert!(terminal_quantities.insert(fields[0].quantity.clone()));
                terminal_field_clocks.push((
                    fields[0].source_step,
                    fields[0].source_time_seconds.map(f64::to_bits),
                ));
                terminal_m_digests.push(crate::live_preview_values_sha256(
                    update.magnetization.as_ref().expect("checked above"),
                ));
            }
            for field in update.cached_preview_fields.as_deref().unwrap_or_default() {
                expected_live_payload_count += 1;
                expected_live_copy_bytes +=
                    (field.vector_field_values.len() * std::mem::size_of::<f64>()) as u64;
            }
            StepAction::Continue
        };

        let executed = execute_reference_fdm(
            &plan,
            3e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("live magnetization payload CPU FDM run should succeed");

        assert_eq!(executed.result.status, RunStatus::Completed);
        assert!(
            magnetization_updates >= 2,
            "expected repeated live magnetization payloads"
        );
        let expected_terminal_quantities = crate::quantities::active_fdm_preview_quantities(
            crate::dispatch::FdmEngine::CpuReference,
            &plan,
            &crate::quantities::field_materialization_quantity_ids(),
        )
        .into_iter()
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(terminal_quantities, expected_terminal_quantities);
        assert_eq!(terminal_fragment_updates, terminal_quantities.len());
        assert!(terminal_field_clocks.iter().all(|(step, time_bits)| {
            *step == executed.result.steps.last().expect("final step").step
                && *time_bits
                    == Some(executed.result.steps.last().expect("final step").time.to_bits())
        }));
        let expected_final_m = executed
            .result
            .final_magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let expected_m_digest = crate::live_preview_values_sha256(&expected_final_m);
        assert!(terminal_m_digests
            .iter()
            .all(|digest| digest == &expected_m_digest));
        let observe_calls = observe_state_call_count();
        assert!(
            observe_calls <= 2,
            "live magnetization payload should read state directly between refreshes and observe only for final outputs and the terminal cache; observe_state calls: {observe_calls}"
        );
        let telemetry = executed
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("CPU live field-copy telemetry");
        assert_eq!(
            telemetry.live_field_snapshot_payload_count,
            expected_live_payload_count
        );
        assert_eq!(
            telemetry.live_field_snapshot_copy_bytes,
            expected_live_copy_bytes
        );
        assert!(telemetry.live_field_snapshot_payload_count > magnetization_updates as u64);
    }

    #[test]
    fn direct_minimizer_terminal_update_contains_final_state_and_cached_fields() {
        let plan = FdmPlanIR {
            enable_demag: true,
            initial_magnetization: vec![[1.0, 0.1, 0.0]; 16],
            relaxation: Some(direct_minimizer_test_control()),
            ..make_test_plan()
        };
        let display_selection = || {
            let mut state = crate::DisplaySelectionState::default();
            state.selection.quantity = "m".to_string();
            state.selection.every_n = 1;
            state
        };
        let mut terminal_updates = Vec::new();
        let mut on_step = |update: StepUpdate| -> StepAction {
            if update.terminal_field_snapshot {
                terminal_updates.push(update);
            }
            StepAction::Continue
        };

        let executed = execute_reference_fdm(
            &plan,
            1e-12,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                initial_snapshot: false,
                display_selection: Some(&display_selection),
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("direct minimizer should emit a terminal live update");

        assert!(!terminal_updates.is_empty(), "terminal fragments should be emitted");
        let expected_final_m = executed
            .result
            .final_magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let expected_m_digest = crate::live_preview_values_sha256(&expected_final_m);
        let final_stats = executed
            .result
            .steps
            .last()
            .expect("completed run should report final stats");
        let final_step = final_stats.step;
        let final_time = final_stats.time;
        let mut cached_quantities = std::collections::BTreeSet::new();
        let mut fragment_count = 0usize;
        for update in &terminal_updates {
            assert_eq!(update.magnetization.as_deref(), Some(expected_final_m.as_slice()));
            assert_eq!(
                crate::live_preview_values_sha256(
                    update.magnetization.as_ref().expect("checked above")
                ),
                expected_m_digest
            );
            assert_eq!(update.stats.step, final_step);
            assert_eq!(update.stats.time.to_bits(), final_time.to_bits());
            let fields = update
                .cached_preview_fields
                .as_ref()
                .expect("terminal fragment should materialize one field");
            assert_eq!(fields.len(), 1, "terminal fragments are quantity scoped");
            let field = &fields[0];
            assert!(cached_quantities.insert(field.quantity.clone()));
            fragment_count += 1;
            assert_eq!(field.source_step, final_step);
            assert_eq!(field.source_time_seconds.map(f64::to_bits), Some(final_time.to_bits()));
            assert_eq!(field.source_revision, field.config_revision);
            assert_eq!(field.preview_grid, plan.grid.cells);
            assert_eq!(field.original_grid, plan.grid.cells);
            let expected_components =
                if field.quantity.starts_with("eden_") || field.quantity.starts_with("mat_") {
                    1
                } else {
                    3
                };
            assert_eq!(
                field.vector_field_values.len(),
                plan.initial_magnetization.len() * expected_components,
                "unexpected component count for {}",
                field.quantity
            );
            assert!(!field.auto_downscaled);
        }
        let expected_quantities = crate::quantities::active_fdm_preview_quantities(
            crate::dispatch::FdmEngine::CpuReference,
            &plan,
            &crate::quantities::field_materialization_quantity_ids(),
        )
        .into_iter()
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(cached_quantities, expected_quantities);
        assert_eq!(fragment_count, cached_quantities.len());
        assert!(cached_quantities.contains("H_demag"));
        assert!(cached_quantities.contains("H_eff"));
    }

    #[test]
    fn direct_minimizer_publishes_terminal_artifacts_at_same_physical_time() {
        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(42, 16),
            relaxation: Some(direct_minimizer_test_control()),
            ..make_test_plan()
        };
        let outputs = [
            OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1e-12,
            },
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: 1e-12,
            },
        ];
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-direct-minimizer-terminal-artifacts-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        let context = crate::artifacts::FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "direct-minimizer-terminal-artifacts".to_string(),
            ir_version: "v0".to_string(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 16}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline =
            crate::artifact_pipeline::ArtifactPipeline::start(output_dir.clone(), context, 2)
                .expect("artifact pipeline");
        let executed = execute_reference_fdm(&plan, 1e-12, &outputs, None, Some(pipeline.sender()))
            .expect("direct minimizer should complete");
        let terminal_step = executed.result.steps.last().expect("terminal stats").step;
        assert!(
            terminal_step > 0,
            "test must exercise accepted minimizer steps"
        );
        pipeline.finish().expect("finish artifact pipeline");

        let scalar_rows =
            std::fs::read_to_string(output_dir.join("scalars.csv")).expect("scalar trace");
        let terminal_step_text = terminal_step.to_string();
        assert!(
            scalar_rows
                .lines()
                .skip(1)
                .any(|row| row.split(',').next() == Some(terminal_step_text.as_str())),
            "terminal scalar row at accepted step {terminal_step} is missing: {scalar_rows}"
        );
        let frames: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("frames.json")).expect("field frame index"),
        )
        .expect("decode field frame index");
        let frames = frames["frames"].as_array().expect("frame list");
        assert_eq!(
            frames.len(),
            2,
            "only initial and actual terminal fields exist"
        );
        assert_eq!(frames[0]["step"], 0);
        assert_eq!(frames[1]["step"], terminal_step);
        assert_eq!(frames[1]["quantity_ids"][0], "m");

        std::fs::remove_dir_all(output_dir).expect("remove test output");
    }

    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    #[test]
    fn direct_minimizer_drops_pending_terminal_sample_for_canonical_final_capture() {
        let plan = make_test_plan();
        let (problem, state) = build_snapshot_problem_and_state(&plan)
            .expect("build deferred terminal fixture");
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let mut steps = vec![StepStats {
            step: 0,
            time: state.time_seconds,
            ..StepStats::default()
        }];
        let mut observer = FdmCpuDirectMinimizerAutosaveObserver::new(
            &problem,
            &state,
            None,
            &mut artifacts,
            &mut steps,
        );
        let terminal_raw = state
            .magnetization()
            .iter()
            .map(|m| [m[0] * 0.5, m[1] * 0.5, m[2] * 0.5])
            .collect::<Vec<_>>();
        observer.pending = Some(PendingDirectMinimizerSample {
            step: 271,
            magnetization: terminal_raw.clone(),
            accepted_step_m_per_a: Some(1.0e-6),
            line_search_backtracks: 2,
            energy_evaluations: 40,
            field_evaluations: 12,
            fields: vec!["m".to_string()],
            scalar: true,
        });

        assert!(observer.wants_sample(271, true));
        observer
            .capture(DirectMinimizerAcceptedSample {
                step: 271,
                magnetization: &terminal_raw,
                accepted_step_m_per_a: Some(1.0e-6),
                line_search_backtracks: 2,
                energy_evaluations: 40,
                field_evaluations: 12,
                final_sample: true,
            })
            .expect("defer raw terminal sample to canonical final capture");

        assert!(observer.pending.is_none());
        assert_eq!(observer.take_terminal_fields(), vec!["m".to_string()]);
        drop(observer);
        assert_eq!(steps.len(), 1, "terminal table row is left to final publication");
    }

    #[test]
    fn direct_minimizer_terminal_fields_union_output_and_deferred_autosave_requests() {
        let plan = make_test_plan();
        let (problem, state) = build_snapshot_problem_and_state(&plan)
            .expect("build terminal field fixture");
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-direct-minimizer-terminal-field-union-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        let context = crate::artifacts::FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "direct-minimizer-terminal-field-union".to_string(),
            ir_version: "v0".to_string(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 16}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline =
            crate::artifact_pipeline::ArtifactPipeline::start(output_dir.clone(), context, 2)
                .expect("artifact pipeline");
        let mut artifacts =
            ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
        let outputs = [OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 1.0e-12,
        }];
        let field_schedules = collect_field_schedules(&outputs).expect("OutputIR field schedule");
        let terminal_step = 271;
        let mut steps = vec![StepStats {
            step: terminal_step,
            time: state.time_seconds,
            ..StepStats::default()
        }];
        let deferred_autosave_fields = vec!["m".to_string(), "H_eff".to_string()];

        record_final_outputs(
            &problem,
            &state,
            Some(resolved_antenna_zeeman_field(&plan, state.time_seconds)),
            terminal_step,
            0.0,
            None,
            &deferred_autosave_fields,
            &field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("record unioned terminal fields");
        drop(artifacts);
        pipeline.finish().expect("finish artifact pipeline");

        let frames: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("frames.json")).expect("field frame index"),
        )
        .expect("decode field frame index");
        let emitted_quantities = frames["frames"]
            .as_array()
            .expect("frame list")
            .iter()
            .flat_map(|frame| {
                assert_eq!(frame["step"], terminal_step);
                frame["quantity_ids"]
                    .as_array()
                    .expect("frame quantity list")
                    .iter()
                    .map(|quantity| quantity.as_str().expect("quantity name").to_string())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(emitted_quantities.iter().filter(|name| *name == "m").count(), 1);
        assert_eq!(
            emitted_quantities.iter().filter(|name| *name == "H_eff").count(),
            1
        );
        assert_eq!(emitted_quantities.len(), 2);
        std::fs::remove_dir_all(output_dir).expect("remove test output");
    }

    #[test]
    fn direct_minimizer_scalar_artifact_keeps_terminal_step_271_at_time_zero() {
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-direct-minimizer-step-271-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        let context = crate::artifacts::FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "direct-minimizer-step-271".to_string(),
            ir_version: "v0".to_string(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline =
            crate::artifact_pipeline::ArtifactPipeline::start(output_dir.clone(), context, 2)
                .expect("artifact pipeline");
        let mut artifacts =
            ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
        let initial = StepStats {
            step: 0,
            time: 0.0,
            ..StepStats::default()
        };
        artifacts
            .record_scalar(&initial)
            .expect("initial scalar row");
        let mut steps = vec![initial];
        record_direct_minimizer_terminal_stats(
            StepStats {
                step: 271,
                time: 0.0,
                ..StepStats::default()
            },
            &mut steps,
            &mut artifacts,
        )
        .expect("terminal direct-minimizer scalar row");
        drop(artifacts);
        pipeline.finish().expect("finish artifact pipeline");

        let scalar_rows =
            std::fs::read_to_string(output_dir.join("scalars.csv")).expect("scalar trace");
        let steps = scalar_rows
            .lines()
            .skip(1)
            .map(|row| row.split(',').next().expect("step column"))
            .collect::<Vec<_>>();
        assert_eq!(steps, ["0", "271"]);
        std::fs::remove_dir_all(output_dir).expect("remove test output");
    }

    #[test]
    fn direct_minimizer_terminal_scalar_deduplicates_a_cadence_row() {
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-direct-minimizer-cadence-dedup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        let context = crate::artifacts::FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "direct-minimizer-cadence-dedup".to_string(),
            ir_version: "v0".to_string(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline =
            crate::artifact_pipeline::ArtifactPipeline::start(output_dir.clone(), context, 2)
                .expect("artifact pipeline");
        let mut artifacts =
            ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
        let cadence_row = StepStats {
            step: 10,
            time: 0.0,
            e_total: 1.0,
            ..StepStats::default()
        };
        artifacts
            .record_scalar(&cadence_row)
            .expect("cadence row is accepted");
        let mut steps = vec![cadence_row];

        record_direct_minimizer_terminal_stats(
            StepStats {
                step: 10,
                time: 0.0,
                e_total: 2.0,
                ..StepStats::default()
            },
            &mut steps,
            &mut artifacts,
        )
        .expect("terminal row replaces the already emitted cadence row");
        drop(artifacts);
        pipeline.finish().expect("finish artifact pipeline");

        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].step, 10);
        assert_eq!(steps[0].e_total, 2.0);
        let scalar_rows =
            std::fs::read_to_string(output_dir.join("scalars.csv")).expect("scalar trace");
        let rows = scalar_rows.lines().skip(1).collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "terminal must not duplicate the cadence row");
        assert_eq!(rows[0].split(',').next(), Some("10"));
        std::fs::remove_dir_all(output_dir).expect("remove test output");
    }

    #[test]
    fn autosave_only_direct_minimizer_field_uses_terminal_step_271() {
        let plan = make_test_plan();
        let (problem, state) = build_snapshot_problem_and_state(&plan)
            .expect("build autosave-only field fixture");
        let autosave_final_field_names = vec!["m".to_string()];
        let mut steps = vec![StepStats {
            step: 271,
            time: 0.0,
            ..StepStats::default()
        }];
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());

        record_final_outputs(
            &problem,
            &state,
            None,
            271,
            0.0,
            None,
            &autosave_final_field_names,
            &[],
            &mut steps,
            &mut artifacts,
        )
        .expect("publish the terminal autosave field");

        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 1);
        assert_eq!(field_snapshots.len(), 1);
        assert_eq!(field_snapshots[0].name, "m");
        assert_eq!(field_snapshots[0].step, 271);
        assert_eq!(field_snapshots[0].time, 0.0);
        assert_eq!(
            field_snapshots[0].values,
            state
                .magnetization()
                .iter()
                .flat_map(|value| value.iter().copied())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn checkpoint_initial_autosave_fields_use_restored_clock_and_real_antenna_field() {
        let checkpoint_step = 6;
        let checkpoint_time = 4e-12;
        let mut plan = make_test_plan();
        plan.antenna_zeeman_masks = vec![fullmag_ir::ResolvedAntennaZeemanMaskIR {
            source: "initial-autosave-antenna".into(),
            object: "magnet".into(),
            amplitude_b_t: 1e-3,
            direction: [0.0, 0.0, 1.0],
            spatial_profile: None,
            waveform: None,
            field_xyz: vec![[7.0, -3.0, 2.0]; 16],
        }];
        let (problem, mut state) = build_snapshot_problem_and_state(&plan)
            .expect("build checkpoint autosave field fixture");
        state
            .restore_exact_checkpoint(plan.initial_magnetization.clone(), checkpoint_time)
            .expect("restore accepted checkpoint state");
        let antenna_field = resolved_antenna_zeeman_field(&plan, state.time_seconds);
        assert!(antenna_field.iter().any(|value| *value != [0.0; 3]));
        let initial_m = state
            .magnetization()
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let initial_observables = observe_state_with_antenna_field(
            &problem,
            &state,
            Some(antenna_field.clone()),
        )
        .expect("observe restored initial state with its resolved antenna field");
        let initial_h_eff = select_state_observable_field(&initial_observables, "H_eff", true)
            .expect("initial effective field")
            .into_iter()
            .flat_map(|value| value.into_iter())
            .collect::<Vec<_>>();
        let outputs = [OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 1e-12,
        }];
        let mut field_schedules = collect_field_schedules(&outputs).expect("field schedule");
        let mut scalar_schedules = Vec::new();
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let autosave_initial_field_names =
            vec!["m".to_string(), "H_ant".to_string(), "H_eff".to_string()];

        record_due_outputs_with_extra_fields(
            &problem,
            &state,
            Some(antenna_field.clone()),
            checkpoint_step,
            0.0,
            0,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
            &autosave_initial_field_names,
            false,
        )
        .expect("publish restored-clock scheduled and autosave fields");

        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 3);
        assert_eq!(field_snapshots.len(), 3);
        let m = field_snapshots
            .iter()
            .find(|snapshot| snapshot.name == "m")
            .expect("initial magnetization field");
        assert_eq!(m.step, checkpoint_step);
        assert_eq!(m.time, checkpoint_time);
        assert_eq!(m.values, initial_m);
        let h_ant = field_snapshots
            .iter()
            .find(|snapshot| snapshot.name == "H_ant")
            .expect("initial antenna field");
        assert_eq!(h_ant.step, checkpoint_step);
        assert_eq!(h_ant.time, checkpoint_time);
        assert_eq!(h_ant.values, FieldSnapshot::flatten_vec3(antenna_field));
        assert!(h_ant.values.iter().any(|value| *value != 0.0));
        let h_eff = field_snapshots
            .iter()
            .find(|snapshot| snapshot.name == "H_eff")
            .expect("initial effective field");
        assert_eq!(h_eff.step, checkpoint_step);
        assert_eq!(h_eff.time, checkpoint_time);
        assert_eq!(h_eff.values, initial_h_eff);

        // The scalar row can already exist when a terminal field is sampled off cadence.
        let mut terminal = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let mut rows = vec![StepStats { step: checkpoint_step, time: checkpoint_time, ..Default::default() }];
        record_final_outputs(
            &problem, &state, Some(resolved_antenna_zeeman_field(&plan, checkpoint_time)),
            checkpoint_step, 0.0, None, &["H_ant".into()], &[], &mut rows, &mut terminal,
        ).expect("publish the terminal field with its antenna source");
        let (terminal_fields, count, _) = terminal.finish();
        assert_eq!(count, 1);
        assert_eq!(terminal_fields[0].values, h_ant.values);
    }

    #[test]
    fn checkpoint_initial_autosave_without_a_cadence_match_does_not_add_a_field() {
        let mut plan = make_test_plan();
        plan.time_stage.start_time_s = 4e-12;
        let (problem, mut state) = build_snapshot_problem_and_state(&plan)
            .expect("build non-due checkpoint autosave fixture");
        state
            .restore_exact_checkpoint(plan.initial_magnetization.clone(), 4e-12)
            .expect("restore off-cadence accepted checkpoint state");
        let outputs = [OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 1e-12,
        }];
        let mut field_schedules = collect_field_schedules(&outputs).expect("field schedule");
        field_schedules[0].next_time = 9e-12;
        let mut scalar_schedules = Vec::new();
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let no_fields_due_at_restored_step = Vec::new();

        record_due_outputs_with_extra_fields(
            &problem,
            &state,
            Some(resolved_antenna_zeeman_field(&plan, state.time_seconds)),
            5,
            0.0,
            0,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
            &no_fields_due_at_restored_step,
            false,
        )
        .expect("do not synthesize an off-cadence resumed field");

        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 0);
        assert!(field_snapshots.is_empty());
    }

    #[test]
    fn llg_terminal_update_contains_final_state_and_cached_fields() {
        let plan = FdmPlanIR {
            enable_demag: true,
            external_field: Some([0.0, 0.0, 1.0]),
            ..make_test_plan()
        };
        let display_selection = || {
            let mut state = crate::DisplaySelectionState::default();
            state.selection.quantity = "m".to_string();
            state.selection.every_n = 1;
            state
        };
        let mut terminal_updates = Vec::new();
        let mut on_step = |update: StepUpdate| -> StepAction {
            if update.terminal_field_snapshot {
                terminal_updates.push(update);
            }
            StepAction::Continue
        };

        let executed = execute_reference_fdm(
            &plan,
            2e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                initial_snapshot: false,
                display_selection: Some(&display_selection),
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("LLG should emit a terminal live update");

        assert!(!terminal_updates.is_empty(), "terminal fragments should be emitted");
        let expected_final_m = executed
            .result
            .final_magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let expected_m_digest = crate::live_preview_values_sha256(&expected_final_m);
        let final_stats = executed
            .result
            .steps
            .last()
            .expect("completed run should report final stats");
        let final_step = final_stats.step;
        let final_time = final_stats.time;
        let mut cached_quantities = std::collections::BTreeSet::new();
        for update in &terminal_updates {
            assert_eq!(update.magnetization.as_deref(), Some(expected_final_m.as_slice()));
            assert_eq!(
                crate::live_preview_values_sha256(
                    update.magnetization.as_ref().expect("terminal m")
                ),
                expected_m_digest
            );
            assert_eq!(update.stats.step, final_step);
            assert_eq!(update.stats.time.to_bits(), final_time.to_bits());
            let fields = update
                .cached_preview_fields
                .as_ref()
                .expect("terminal fragment should materialize one field");
            assert_eq!(fields.len(), 1, "terminal fragments are quantity scoped");
            let field = &fields[0];
            assert!(cached_quantities.insert(field.quantity.clone()));
            assert_eq!(field.source_step, final_step);
            assert_eq!(field.source_time_seconds.map(f64::to_bits), Some(final_time.to_bits()));
            assert_eq!(field.source_revision, field.config_revision);
            assert!(field.materialized_at_unix_ms > 0);
            if field.quantity.starts_with("eden_") {
                assert_eq!(field.unit, "J/m³");
                assert_eq!(
                    field.vector_field_values.len(),
                    plan.initial_magnetization.len()
                );
            }
        }
        let expected_quantities = crate::quantities::active_fdm_preview_quantities(
            crate::dispatch::FdmEngine::CpuReference,
            &plan,
            &crate::quantities::field_materialization_quantity_ids(),
        )
        .into_iter()
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(cached_quantities, expected_quantities);
        assert!(cached_quantities.contains("H_demag"));
        assert!(cached_quantities.contains("H_eff"));
        assert!(cached_quantities.contains("H_ext"));
    }

    #[test]
    fn live_initial_snapshot_emits_step_zero_magnetization_before_first_step() {
        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(19, 16),
            ..make_test_plan()
        };
        let expected_initial: Vec<f64> = plan
            .initial_magnetization
            .iter()
            .flat_map(|value| {
                let norm = (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt();
                [value[0] / norm, value[1] / norm, value[2] / norm]
            })
            .collect();
        let display_selection = || {
            let mut state = crate::DisplaySelectionState::default();
            state.selection.quantity = "m".to_string();
            state.selection.every_n = 1;
            state
        };
        let mut first_update: Option<StepUpdate> = None;
        let mut on_step = |update: StepUpdate| -> StepAction {
            if first_update.is_none() {
                first_update = Some(update);
                return StepAction::Stop;
            }
            StepAction::Stop
        };

        let executed = execute_reference_fdm(
            &plan,
            3e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: true,
                display_selection: Some(&display_selection),
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("initial live snapshot CPU FDM run should stop cleanly");

        assert_eq!(executed.result.status, RunStatus::Cancelled);
        let first_update = first_update.expect("expected initial live update");
        assert_eq!(first_update.stats.step, 0);
        assert_eq!(first_update.stats.time, 0.0);
        let actual_initial = first_update
            .magnetization
            .as_deref()
            .expect("initial live snapshot should include magnetization");
        assert_eq!(actual_initial.len(), expected_initial.len());
        for (actual, expected) in actual_initial.iter().zip(expected_initial.iter()) {
            assert!(
                (actual - expected).abs() <= 1e-12,
                "initial magnetization component differs: actual={actual}, expected={expected}"
            );
        }
        assert!(first_update.preview_field.is_some());
        assert!(!first_update.finished);
        let telemetry = executed
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("initial live field-copy telemetry");
        let payload_bytes =
            (plan.initial_magnetization.len() * std::mem::size_of::<Vector3>()) as u64;
        assert_eq!(telemetry.live_field_snapshot_payload_count, 2);
        assert_eq!(telemetry.live_field_snapshot_copy_bytes, 2 * payload_bytes);
        assert_eq!(first_update.stats.field_copy_bytes, 2 * payload_bytes);
    }

    #[test]
    fn live_callback_pause_returns_paused_status_and_stops_stepping() {
        let plan = make_test_plan();
        let mut update_steps = Vec::new();
        let mut on_step = |update: StepUpdate| -> StepAction {
            update_steps.push(update.stats.step);
            StepAction::Pause
        };

        let executed = execute_reference_fdm(
            &plan,
            5e-14,
            &[],
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            None,
        )
        .expect("pause callback CPU FDM run should pause cleanly");

        assert_eq!(executed.result.status, RunStatus::Paused);
        assert_eq!(
            update_steps,
            vec![1],
            "runner should stop after the first live pause callback instead of continuing"
        );
        assert!(
            executed
                .result
                .steps
                .last()
                .is_some_and(|stats| stats.step <= 1),
            "paused run should not advance to the requested final time"
        );
    }

    #[test]
    fn terminal_live_stats_recompute_after_tolerant_scheduled_sample() {
        let plan = FdmPlanIR {
            external_field: Some([0.0, 0.0, 1.0]),
            ..make_test_plan()
        };
        let (problem, mut state) =
            build_snapshot_problem_and_state(&plan).expect("build terminal stats fixture");
        state.time_seconds = 1.0e-9;
        let scheduled = StepStats {
            step: 5011,
            time: 9.999999999999395e-10,
            ..StepStats::default()
        };
        assert!(same_time(scheduled.time, state.time_seconds));
        assert_ne!(scheduled.time.to_bits(), state.time_seconds.to_bits());

        let antenna_field = Some(resolved_antenna_zeeman_field(&plan, state.time_seconds));
        let exact_accepted = StepStats {
            step: 5012,
            time: state.time_seconds,
            e_total: 4.25,
            max_torque_Apm: 2.5,
            ..StepStats::default()
        };
        let exact_recorded = StepStats {
            step: 5012,
            time: state.time_seconds,
            e_total: 8.5,
            max_torque_Apm: 5.0,
            finalization_field_copy_bytes: 88,
            ..StepStats::default()
        };
        let selected = terminal_live_stats_for_state(
            Some(&exact_accepted),
            Some(&exact_recorded),
            5012,
            &state,
            1.0e-13,
            &problem,
            None,
        )
        .expect("prefer exact recorded terminal stats");
        assert_eq!(selected.e_total, exact_recorded.e_total);
        assert_eq!(selected.max_torque_Apm, exact_recorded.max_torque_Apm);
        assert_eq!(
            selected.finalization_field_copy_bytes,
            exact_recorded.finalization_field_copy_bytes
        );

        let antenna_field = Some(resolved_antenna_zeeman_field(&plan, state.time_seconds));
        let terminal = terminal_live_stats_for_state(
            None,
            Some(&scheduled),
            5012,
            &state,
            1.0e-13,
            &problem,
            antenna_field.clone(),
        )
        .expect("recompute terminal live stats from committed state");
        let expected_observables =
            observe_state_with_antenna_field(&problem, &state, antenna_field)
                .expect("observe terminal state");
        let expected = make_step_stats(
            5012,
            state.time_seconds,
            1.0e-13,
            0,
            &expected_observables,
            &problem,
        );

        assert_eq!(terminal.step, 5012);
        assert_eq!(terminal.time.to_bits(), state.time_seconds.to_bits());
        assert_eq!(terminal.e_total, expected.e_total);
        assert_eq!(terminal.max_torque_Apm, expected.max_torque_Apm);
    }

    #[test]
    fn default_final_scalar_trace_uses_last_step_report_without_reobserving_state() {
        reset_observe_state_calls();

        let field_apm = 1.0e4;
        let plan = FdmPlanIR {
            external_field: Some([field_apm, 0.0, 0.0]),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 2e-14, &[], None, None)
            .expect("default scalar trace CPU FDM run should succeed");

        assert_eq!(executed.result.status, RunStatus::Completed);
        assert_eq!(
            executed.result.steps.len(),
            2,
            "default scalar trace should keep initial and final scalar rows"
        );
        assert!(
            same_time(
                executed.result.steps.last().expect("final scalar row").time,
                2e-14
            ),
            "final scalar row should remain at the requested final time"
        );

        // Uniform +x magnetization parallel to H has zero exchange and torque.
        // Its Zeeman energy remains -mu0 Ms H V at every accepted step.
        let volume = plan.cell_size.iter().product::<f64>() * plan.initial_magnetization.len() as f64;
        let expected = -crate::MU0 * plan.material.saturation_magnetisation * field_apm * volume;
        let last = executed.result.steps.last().unwrap();
        assert!((last.e_total - expected).abs() <= 1e-10 * expected.abs());

        let observe_calls = observe_state_call_count();
        assert!(
            observe_calls <= 1,
            "default scalar trace should reuse the initial scalar snapshot and last StepReport without extra full observables; observe_state calls: {observe_calls}"
        );
    }

    #[test]
    fn magnetization_only_due_outputs_read_state_without_reobserving_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(1, 1, 2).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let report = StepReport {
            time_seconds: state.time_seconds,
            dt_used: 1e-14,
            step_rejected: false,
            suggested_next_dt: None,
            exchange_energy_joules: 1.0,
            demag_energy_joules: 2.0,
            external_energy_joules: 3.0,
            anisotropy_energy_joules: 4.0,
            dmi_energy_joules: 5.0,
            total_energy_joules: 15.0,
            max_effective_field_amplitude: 6.0,
            max_demag_field_amplitude: 7.0,
            max_rhs_amplitude: 8.0,
            max_rhs_all_amplitude: 8.0,
            max_torque_Apm: 9.0,
            max_torque_all_Apm: 9.0,
            abm3: None,
        };
        let mut scalar_schedules = vec![OutputSchedule {
            name: "E_total".to_string(),
            every_seconds: 1e-12,
            next_time: 0.0,
            last_sampled_time: None,
        }];
        let mut field_schedules = vec![
            OutputSchedule {
                name: "m".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "m.z".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            5,
            report.dt_used,
            37,
            Some(&report),
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("magnetization-only outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "magnetization-only field outputs should use state values and StepReport scalars"
        );
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].e_total, report.total_energy_joules);
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        let field_names = field_snapshots
            .iter()
            .map(|snapshot| snapshot.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(field_names, vec!["m", "m.z"]);
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            state.magnetization()
        );
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]
        );
    }

    #[test]
    fn external_field_due_outputs_read_problem_field_without_reobserving_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(1, 1, 2).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([2.0, 3.0, 4.0]),
                per_node_field: Some(vec![[0.5, 0.25, 0.125], [9.0, 9.0, 9.0]]),
                magnetoelastic: None,
                ..Default::default()
            },
            Some(vec![true, false]),
        )
        .expect("masked problem should build");
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_ext".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_ext.y".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            6,
            1e-14,
            41,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("external-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_ext outputs should use the direct external-field accessor instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_ext");
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            vec![[2.0, 3.0, 4.0], [2.0, 3.0, 4.0]]
        );
        assert_eq!(field_snapshots[1].name, "H_ext.y");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            vec![[3.0, 0.0, 0.0], [3.0, 0.0, 0.0]]
        );
    }

    #[test]
    fn oersted_field_due_outputs_read_per_node_field_without_reobserving_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(1, 1, 2).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                per_node_field: Some(vec![[0.0, 0.0, 2.0], [1.0, 0.5, 0.25]]),
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_OE".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_OE.z".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            7,
            1e-14,
            43,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("Oersted-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_OE outputs should use the direct per-node field instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_OE");
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            vec![[0.0, 0.0, 2.0], [1.0, 0.5, 0.25]]
        );
        assert_eq!(field_snapshots[1].name, "H_OE.z");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            vec![[2.0, 0.0, 0.0], [0.25, 0.0, 0.0]]
        );
    }

    #[test]
    fn dynamic_oersted_cylinder_is_materialized_at_the_committed_state_time() {
        let problem = ExchangeLlgProblem::with_terms(
            GridShape::new(1, 1, 1).expect("valid grid"),
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 1.0e-30, 0.1).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid dynamics"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                oersted_cylinder: Some(OerstedCylinderConfig {
                    current: 2.0,
                    radius: 0.25,
                    center: [0.0, 0.5, 0.5],
                    axis: [0.0, 0.0, 1.0],
                    time_dep_kind: 2,
                    time_dep_freq: 0.0,
                    time_dep_phase: 0.0,
                    time_dep_offset: 0.0,
                    time_dep_t_on: 1.0e-12,
                    time_dep_t_off: 3.0e-12,
                }),
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0]])
            .expect("state should build");
        state.time_seconds = 2.0e-12;

        let observables = observe_state(&problem, &state).expect("observables should build");
        let expected = 2.0 / std::f64::consts::PI;
        assert!((observables.oersted_field[0][1] - expected).abs() <= 1.0e-12);
        assert!((observables.effective_field[0][1] - expected).abs() <= 1.0e-12);

        state.time_seconds = 0.0;
        let inactive = observe_state(&problem, &state).expect("inactive observables should build");
        assert_eq!(inactive.oersted_field[0], [0.0, 0.0, 0.0]);
        assert_eq!(inactive.effective_field[0], [0.0, 0.0, 0.0]);
    }

    #[test]
    fn exchange_field_due_outputs_read_problem_field_without_reobserving_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(3, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: true,
                demag: false,
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let expected_exchange = problem
            .exchange_field(&state)
            .expect("exchange field should assemble");
        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_ex".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_ex.y".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            8,
            1e-14,
            47,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("exchange-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_ex outputs should use the direct exchange-field accessor instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_ex");
        assert_eq!(field_snapshots[0].vec3_values().unwrap(), expected_exchange);
        assert_eq!(field_snapshots[1].name, "H_ex.y");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            expected_exchange
                .iter()
                .map(|value| [value[1], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn demag_field_due_outputs_read_problem_field_without_reobserving_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(2, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: true,
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let expected_demag = problem
            .demag_field(&state)
            .expect("demag field should assemble");
        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_demag".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_demag.x".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            9,
            1e-14,
            53,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("demag-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_demag outputs should use the direct demag-field accessor instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_demag");
        assert_eq!(field_snapshots[0].vec3_values().unwrap(), expected_demag);
        assert_eq!(field_snapshots[1].name, "H_demag.x");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            expected_demag
                .iter()
                .map(|value| [value[0], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn dmi_field_due_outputs_read_problem_field_without_reobserving_state() {
        let grid = GridShape::new(3, 3, 3).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.5, 2.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                interfacial_dmi: Some(0.04 * crate::MU0),
                bulk_dmi: Some(-0.02 * crate::MU0),
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(
                (0..grid.cell_count())
                    .map(|i| {
                        let x = i % grid.nx;
                        let y = (i / grid.nx) % grid.ny;
                        let z = i / (grid.nx * grid.ny);
                        [
                            1.0 + 0.11 * x as f64 - 0.03 * z as f64,
                            0.2 + 0.07 * y as f64 + 0.02 * z as f64,
                            0.4 - 0.05 * x as f64 + 0.09 * z as f64,
                        ]
                    })
                    .collect(),
            )
            .expect("state should build");
        state.time_seconds = 2e-12;
        let expected_dmi = problem
            .observe(&state)
            .expect("observables should assemble")
            .effective_field;
        reset_observe_state_calls();

        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_dmi".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_dmi.x".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            10,
            1e-14,
            59,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("DMI-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_dmi outputs should use the direct DMI-field accessor instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_dmi");
        assert_eq!(field_snapshots[0].vec3_values().unwrap(), expected_dmi);
        assert_eq!(field_snapshots[1].name, "H_dmi.x");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            expected_dmi
                .iter()
                .map(|value| [value[0], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn anisotropy_field_due_outputs_read_problem_field_without_reobserving_state() {
        let grid = GridShape::new(2, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 1.0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                uniaxial_anisotropy: Some(UniaxialAnisotropyConfig {
                    ku1: 0.5 * crate::MU0,
                    ku2: 0.25 * crate::MU0,
                    axis: [0.0, 0.0, 1.0],
                }),
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[0.6, 0.0, 0.8], [0.8, 0.0, 0.6]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let expected_anisotropy = problem
            .observe(&state)
            .expect("observables should assemble")
            .effective_field;
        reset_observe_state_calls();

        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_ani".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_ani.z".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            11,
            1e-14,
            61,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("anisotropy-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_ani outputs should use the direct anisotropy-field accessor instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_ani");
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            expected_anisotropy
        );
        assert_eq!(field_snapshots[1].name, "H_ani.z");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            expected_anisotropy
                .iter()
                .map(|value| [value[2], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn effective_field_due_outputs_read_observable_field_without_reobserving_state() {
        let grid = GridShape::new(2, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([1.0, 2.0, 3.0]),
                oersted_cylinder: Some(OerstedCylinderConfig {
                    current: 1.0,
                    radius: 1.0,
                    center: [0.0, 0.0, 0.0],
                    axis: [0.0, 0.0, 1.0],
                    time_dep_kind: 0,
                    time_dep_freq: 0.0,
                    time_dep_phase: 0.0,
                    time_dep_offset: 0.0,
                    time_dep_t_on: 0.0,
                    time_dep_t_off: 0.0,
                }),
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let expected_effective = problem
            .observe(&state)
            .expect("observables should assemble")
            .effective_field;
        assert_eq!(
            expected_effective,
            problem
                .effective_field(&state)
                .expect("public effective field should assemble"),
            "public H_eff and observable H_eff must use the same committed-time Oersted field"
        );
        reset_observe_state_calls();

        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_eff".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_eff.y".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            10,
            1e-14,
            59,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("effective-field outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "H_eff outputs should use the observable effective-field accessor instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "H_eff");
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            expected_effective
        );
        assert_eq!(field_snapshots[1].name, "H_eff.y");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            expected_effective
                .iter()
                .map(|value| [value[1], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn torque_due_outputs_read_observable_effective_field_without_reobserving_state() {
        let grid = GridShape::new(2, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([1.0, 2.0, 3.0]),
                oersted_cylinder: Some(OerstedCylinderConfig {
                    current: 1.0,
                    radius: 1.0,
                    center: [0.0, 0.0, 0.0],
                    axis: [0.0, 0.0, 1.0],
                    time_dep_kind: 0,
                    time_dep_freq: 0.0,
                    time_dep_phase: 0.0,
                    time_dep_offset: 0.0,
                    time_dep_t_on: 0.0,
                    time_dep_t_off: 0.0,
                }),
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let observables = problem
            .observe(&state)
            .expect("observables should assemble");
        let expected_torque = compute_torque_field(
            &observables.magnetization,
            &observables.effective_field,
            problem.material.damping,
            problem.dynamics.precession_enabled,
        );
        reset_observe_state_calls();

        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "torque".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "torque.z".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            11,
            1e-14,
            61,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("torque outputs should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "torque outputs should derive from observable effective field instead of full observables"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 2);
        assert_eq!(field_snapshots[0].name, "torque");
        assert_eq!(field_snapshots[0].vec3_values().unwrap(), expected_torque);
        assert_eq!(field_snapshots[1].name, "torque.z");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            expected_torque
                .iter()
                .map(|value| [value[2], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    fn torque_material_test_problem(
        alpha_field: Option<Vec<f64>>,
        precession_enabled: bool,
    ) -> (ExchangeLlgProblem, ExchangeLlgState) {
        let problem = ExchangeLlgProblem::with_terms(
            GridShape::new(2, 1, 1).expect("valid torque test grid"),
            CellSize::new(1.0e-9, 1.0e-9, 1.0e-9).expect("valid torque test cell size"),
            MaterialParameters::new(800.0e3, 13.0e-12, 0.1).expect("valid torque test material"),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun)
                .expect("valid torque test LLG config")
                .with_precession_enabled(precession_enabled),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([0.0, 0.0, 2.0]),
                ..Default::default()
            },
        )
        .with_spatial_fields(None, None, alpha_field)
        .expect("valid torque test spatial damping");
        let state = problem
            .new_state(vec![[1.0, 0.0, 0.0]; 2])
            .expect("valid torque test state");
        (problem, state)
    }

    fn expected_precessional_torque_tesla(alpha: f64) -> [f64; 3] {
        let induction = crate::MU0 * 2.0;
        let denominator = 1.0 + alpha * alpha;
        [0.0, induction / denominator, alpha * induction / denominator]
    }

    fn assert_torque_vectors_match_tesla_oracle(actual: &[[f64; 3]], expected: &[[f64; 3]]) {
        assert_eq!(actual.len(), expected.len());
        let tolerance = crate::MU0 * 2.0 * 1.0e-12;
        for (cell, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            for component in 0..3 {
                assert!(
                    (actual[component] - expected[component]).abs() <= tolerance,
                    "cell {cell} component {component}: expected Tesla-space torque {:.17e}, got {:.17e}",
                    expected[component],
                    actual[component]
                );
            }
        }
    }

    #[test]
    fn torque_due_outputs_use_cellwise_alpha_for_precessional_llg() {
        let (problem, state) = torque_material_test_problem(Some(vec![0.1, 0.4]), true);
        let expected = [
            expected_precessional_torque_tesla(0.1),
            expected_precessional_torque_tesla(0.4),
        ];
        let observed = observe_state(&problem, &state).expect("state observables should assemble");
        assert_torque_vectors_match_tesla_oracle(&observed.torque_field, &expected);

        let mut field_schedules = vec![OutputSchedule {
            name: "torque".to_string(),
            every_seconds: 1.0,
            next_time: 0.0,
            last_sampled_time: None,
        }];
        let mut scalar_schedules = Vec::<OutputSchedule>::new();
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            1,
            1.0e-14,
            0,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("due torque output should be recorded");

        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 1);
        assert_eq!(field_snapshots[0].name, "torque");
        assert_torque_vectors_match_tesla_oracle(
            &field_snapshots[0]
                .vec3_values()
                .expect("torque snapshot should contain vectors"),
            &expected,
        );
    }

    #[test]
    fn torque_snapshot_preview_uses_cellwise_alpha_for_precessional_llg() {
        let (problem, state) = torque_material_test_problem(Some(vec![0.1, 0.4]), true);
        let preview = snapshot_preview_from_state(
            &problem,
            &state,
            &LivePreviewRequest {
                quantity: "torque".to_string(),
                auto_scale_enabled: false,
                max_points: 0,
                ..Default::default()
            },
            [2, 1, 1],
            None,
        )
        .expect("torque preview should materialize");
        let actual = preview
            .vector_field_values
            .chunks_exact(3)
            .map(|value| [value[0], value[1], value[2]])
            .collect::<Vec<_>>();
        let expected = [
            expected_precessional_torque_tesla(0.1),
            expected_precessional_torque_tesla(0.4),
        ];

        assert_eq!(preview.quantity, "torque");
        assert_eq!(preview.preview_grid, [2, 1, 1]);
        assert_eq!(preview.vector_field_values.len(), expected.len() * 3);
        assert_torque_vectors_match_tesla_oracle(&actual, &expected);
    }

    #[test]
    fn torque_scalar_fallback_and_no_precession_ignore_local_alpha() {
        let (uniform_problem, uniform_state) = torque_material_test_problem(None, true);
        let mut uniform_snapshot = DirectFieldSnapshotCache::new(&uniform_problem, &uniform_state);
        let uniform_torque = uniform_snapshot
            .select("torque")
            .expect("uniform scalar-damping torque should materialize");
        let uniform_expected = [
            expected_precessional_torque_tesla(0.1),
            expected_precessional_torque_tesla(0.1),
        ];
        assert_torque_vectors_match_tesla_oracle(&uniform_torque, &uniform_expected);

        let (local_problem, local_state) =
            torque_material_test_problem(Some(vec![0.1, 0.4]), false);
        let (scalar_problem, scalar_state) = torque_material_test_problem(None, false);
        let mut local_snapshot = DirectFieldSnapshotCache::new(&local_problem, &local_state);
        let mut scalar_snapshot = DirectFieldSnapshotCache::new(&scalar_problem, &scalar_state);
        let local_torque = local_snapshot
            .select("torque")
            .expect("overdamped torque should materialize with local alpha");
        let scalar_torque = scalar_snapshot
            .select("torque")
            .expect("overdamped torque should materialize with scalar alpha");

        assert_eq!(local_torque, scalar_torque);
        assert_torque_vectors_match_tesla_oracle(
            &local_torque,
            &[[0.0, 0.0, crate::MU0 * 2.0]; 2],
        );
    }

    #[test]
    fn effective_field_and_torque_due_outputs_share_direct_effective_field_cache() {
        let grid = GridShape::new(2, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                external_field: Some([1.0, 2.0, 3.0]),
                oersted_cylinder: Some(OerstedCylinderConfig {
                    current: 1.0,
                    radius: 1.0,
                    center: [0.0, 0.0, 0.0],
                    axis: [0.0, 0.0, 1.0],
                    time_dep_kind: 0,
                    time_dep_freq: 0.0,
                    time_dep_phase: 0.0,
                    time_dep_offset: 0.0,
                    time_dep_t_on: 0.0,
                    time_dep_t_off: 0.0,
                }),
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])
            .expect("state should build");
        state.time_seconds = 2e-12;
        let observables = problem
            .observe(&state)
            .expect("observables should assemble");
        let expected_torque = compute_torque_field(
            &observables.magnetization,
            &observables.effective_field,
            problem.material.damping,
            problem.dynamics.precession_enabled,
        );
        reset_observe_state_calls();
        reset_direct_field_assembly_calls();

        let mut scalar_schedules = Vec::new();
        let mut field_schedules = vec![
            OutputSchedule {
                name: "H_eff".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "H_eff.y".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "torque".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
            OutputSchedule {
                name: "torque.z".to_string(),
                every_seconds: 1e-12,
                next_time: 0.0,
                last_sampled_time: None,
            },
        ];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_due_outputs(
            &problem,
            &state,
            None,
            12,
            1e-14,
            67,
            None,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("direct outputs should record");

        assert_eq!(
            observe_state_call_count(),
            0,
            "direct H_eff/torque outputs should not assemble full observables"
        );
        assert_eq!(
            direct_h_eff_assembly_call_count(),
            1,
            "one output pass should assemble observable H_eff once and reuse it for H_eff siblings and torque"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 4);
        assert_eq!(field_snapshots[0].name, "H_eff");
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            observables.effective_field
        );
        assert_eq!(field_snapshots[1].name, "H_eff.y");
        assert_eq!(
            field_snapshots[1].vec3_values().unwrap(),
            observables
                .effective_field
                .iter()
                .map(|value| [value[1], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
        assert_eq!(field_snapshots[2].name, "torque");
        assert_eq!(field_snapshots[2].vec3_values().unwrap(), expected_torque);
        assert_eq!(field_snapshots[3].name, "torque.z");
        assert_eq!(
            field_snapshots[3].vec3_values().unwrap(),
            expected_torque
                .iter()
                .map(|value| [value[2], 0.0, 0.0])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn final_magnetization_only_outputs_read_state_without_reobserving_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(1, 1, 2).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
            .expect("state should build");
        state.time_seconds = 4e-12;
        let mut steps = vec![StepStats {
            step: 7,
            time: state.time_seconds,
            dt: 1e-14,
            ..StepStats::default()
        }];
        let field_schedules = vec![OutputSchedule {
            name: "m.y".to_string(),
            every_seconds: 1e-12,
            next_time: 5e-12,
            last_sampled_time: None,
        }];
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        let metrics = record_final_outputs(
            &problem,
            &state,
            None,
            7,
            1e-14,
            None,
            &[],
            &field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("final magnetization-only output should record");

        let observe_calls = observe_state_call_count();
        assert_eq!(
            observe_calls, 0,
            "final magnetization-only snapshots should use state values when no scalar row is due"
        );
        let (field_snapshots, field_snapshot_count, _) = artifacts.finish();
        assert_eq!(field_snapshot_count, 1);
        assert_eq!(metrics.payload_count, 1);
        assert_eq!(
            metrics.copy_bytes,
            2 * std::mem::size_of::<Vector3>() as u64
        );
        assert_eq!(steps[0].finalization_field_copy_bytes, metrics.copy_bytes);
        assert_eq!(field_snapshots[0].name, "m.y");
        assert_eq!(
            field_snapshots[0].vec3_values().unwrap(),
            vec![[1.0, 0.0, 0.0], [0.0, 0.0, 0.0]]
        );
    }

    #[test]
    fn final_outputs_do_not_duplicate_current_time_scalar_row_or_reobserve_state() {
        reset_observe_state_calls();

        let grid = GridShape::new(1, 1, 1).expect("valid grid");
        let problem = ExchangeLlgProblem::with_terms(
            grid,
            CellSize::new(1.0, 1.0, 1.0).expect("valid cell size"),
            MaterialParameters::new(1.0, 0.5 * crate::MU0, 0.2).expect("valid material"),
            LlgConfig::new(1.0, TimeIntegrator::Heun).expect("valid llg config"),
            EffectiveFieldTerms {
                exchange: false,
                demag: false,
                magnetoelastic: None,
                ..Default::default()
            },
        );
        let mut state = problem
            .new_state(vec![[1.0, 0.0, 0.0]])
            .expect("state should build");
        state.time_seconds = 5e-12;
        let mut steps = vec![StepStats {
            step: 9,
            time: state.time_seconds,
            dt: 1e-14,
            e_total: 42.0,
            ..StepStats::default()
        }];
        let field_schedules = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance {
            execution_engine: "cpu_reference".to_string(),
            precision: "double".to_string(),
            ..Default::default()
        });

        record_final_outputs(
            &problem,
            &state,
            None,
            9,
            1e-14,
            None,
            &[],
            &field_schedules,
            &mut steps,
            &mut artifacts,
        )
        .expect("final output pass should not duplicate an existing final scalar row");

        assert_eq!(
            observe_state_call_count(),
            0,
            "final outputs should not reobserve when a scalar row already exists at the current time"
        );
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].e_total, 42.0);
    }

    #[test]
    fn standalone_cpu_reference_step_keeps_supported_segment_on_persistent_soa_state() {
        let plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(11, 16),
            enable_demag: true,
            ..make_test_plan()
        };
        let (problem, mut state) = build_snapshot_problem_and_state(&plan).expect("problem");
        let mut state_soa = if problem.soa_fast_path_supported() {
            Some(state.to_soa())
        } else {
            None
        };
        assert!(state_soa.is_some());

        let mut fft_workspace = problem.create_workspace();
        let mut integrator_bufs = problem.create_integrator_buffers();
        let expected_copy_bytes =
            (state.magnetization().len() * std::mem::size_of::<Vector3>()) as u64;
        let (report, state_copy) = step_reference_fdm_problem(
            &problem,
            &mut state,
            &mut state_soa,
            1e-14,
            &mut fft_workspace,
            &mut integrator_bufs,
            EvaluationRequest::Full,
        )
        .expect("step should execute");

        assert!(state_soa.is_some());
        assert!(report.total_energy_joules.is_finite());
        assert_eq!(state.time_seconds, report.time_seconds);
        assert_eq!(state_copy.copied_bytes, expected_copy_bytes);
        assert_eq!(state_copy.full_field_copy_count, 1);
    }

    #[test]
    fn failed_persistent_soa_step_does_not_publish_or_mutate_accepted_state() {
        let plan = make_test_plan();
        let (mut problem, mut published_state) =
            build_snapshot_problem_and_state(&plan).expect("problem");
        let mut state_soa = Some(published_state.to_soa());
        let published_before = published_state.transactional_state_digest();
        let authoritative_before = state_soa
            .as_ref()
            .expect("persistent SoA state")
            .transactional_state_digest();
        let mut fft_workspace = problem.create_workspace();
        let mut integrator_bufs = problem.create_integrator_buffers();

        problem.terms.external_field = Some([f64::NAN, 0.0, 0.0]);
        let error = step_reference_fdm_problem(
            &problem,
            &mut published_state,
            &mut state_soa,
            1e-14,
            &mut fft_workspace,
            &mut integrator_bufs,
            EvaluationRequest::Minimal,
        )
        .expect_err("non-finite RHS must fail before accepted-state publication");

        assert_eq!(error.code(), EngineErrorCode::NaNValue);
        assert_eq!(
            published_state.transactional_state_digest(),
            published_before
        );
        assert_eq!(
            state_soa
                .as_ref()
                .expect("persistent SoA state after failure")
                .transactional_state_digest(),
            authoritative_before
        );

        problem.terms.external_field = Some([0.0, 0.0, 0.0]);
        let (_report, state_copy) = step_reference_fdm_problem(
            &problem,
            &mut published_state,
            &mut state_soa,
            1e-14,
            &mut fft_workspace,
            &mut integrator_bufs,
            EvaluationRequest::Minimal,
        )
        .expect("repaired step must publish exactly once");

        assert_eq!(state_copy.full_field_copy_count, 1);
        assert_eq!(
            state_copy.copied_bytes,
            (published_state.magnetization().len() * std::mem::size_of::<Vector3>()) as u64
        );
        assert_eq!(
            published_state.transactional_state_digest(),
            state_soa
                .as_ref()
                .expect("persistent SoA state after accepted step")
                .transactional_state_digest()
        );
        assert_ne!(
            published_state.transactional_state_digest(),
            published_before
        );
    }

    #[test]
    fn cpu_fft_backend_selection_defaults_and_auto_resolve_to_rustfft_for_demag() {
        let default_backend =
            resolve_cpu_fft_backend_for_demag(true, None).expect("default backend should resolve");
        let auto_backend = resolve_cpu_fft_backend_for_demag(true, Some(" auto "))
            .expect("auto backend should resolve");
        let rustfft_backend = resolve_cpu_fft_backend_for_demag(true, Some("RustFFT"))
            .expect("rustfft backend should resolve");

        assert_eq!(
            default_backend.map(|backend| backend.as_str()),
            Some("rustfft")
        );
        assert_eq!(
            auto_backend.map(|backend| backend.as_str()),
            Some("rustfft")
        );
        assert_eq!(
            rustfft_backend.map(|backend| backend.as_str()),
            Some("rustfft")
        );
    }

    #[test]
    fn cpu_fft_backend_selection_rejects_unimplemented_backend_for_demag() {
        let err = resolve_cpu_fft_backend_for_demag(true, Some("fftw"))
            .expect_err("fftw is not implemented in this build");

        assert!(err.message.contains("fdm.demag.fft_backend"));
        assert!(err.message.contains("fftw"));
        assert!(err
            .message
            .contains("supported CPU FDM FFT backends: auto, rustfft"));
    }

    #[test]
    fn cpu_fft_execution_receipt_preserves_requested_resolved_and_executed_backend() {
        let fft = FdmFftPlanIR {
            requested_backend: "auto".to_string(),
        };

        let receipt = resolve_cpu_fft_execution_for_demag(true, Some(&fft))
            .expect("auto CPU FFT request should resolve")
            .expect("demag-enabled plan should produce an FFT receipt");

        assert_eq!(receipt.requested_backend, "auto");
        assert_eq!(receipt.resolved_backend, "rustfft");
        assert_eq!(receipt.executed_backend, "rustfft");
        assert_eq!(
            receipt.backend_version.as_deref(),
            Some("rustfft=6.4.1;realfft=3.5.0")
        );
        assert_eq!(receipt.plan_mode, "realfft_r2c_planner_cached");
        assert_eq!(receipt.thread_count, None);
        assert_eq!(receipt.workspace_layout, "half_spectrum_r2c");
    }

    #[test]
    fn reference_runner_executes_the_planned_cpu_fft_backend_without_fallback() {
        let plan = FdmPlanIR {
            enable_demag: true,
            fft: Some(FdmFftPlanIR {
                requested_backend: "rustfft".to_string(),
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1.0e-14, &[], None, None)
            .expect("planned RustFFT execution");
        let receipt = executed
            .provenance
            .fdm_fft_execution
            .expect("CPU FFT execution receipt");

        assert_eq!(receipt.requested_backend, "rustfft");
        assert_eq!(receipt.resolved_backend, "rustfft");
        assert_eq!(receipt.executed_backend, "rustfft");
        let telemetry = receipt
            .runtime_telemetry
            .expect("executed CPU FFT must publish workspace telemetry");
        assert_eq!(
            telemetry.schema_version,
            fullmag_engine::fdm::FDM_FFT_WORKSPACE_TELEMETRY_SCHEMA_VERSION
        );
        assert_eq!(telemetry.workspace_lifecycle_revision, 1);
        assert_eq!(telemetry.workspace_key_sha256.len(), "sha256:".len() + 64);
        assert!(receipt.thread_count.is_some_and(|count| count > 0));
        assert!(telemetry.plan_creation_time_ns > 0);
        assert!(telemetry.workspace_bytes > 0);
        assert!(telemetry.forward_fft_count > 0);
        assert_eq!(telemetry.forward_fft_count, telemetry.inverse_fft_count);
        assert!(telemetry.fft_elapsed_time_ns > 0);
        assert!(!executed.provenance.lossy_fallback_used);
    }

    #[test]
    fn cpu_fft_backend_selection_is_none_when_demag_is_disabled() {
        let backend = resolve_cpu_fft_backend_for_demag(false, Some("fftw"))
            .expect("demag-disabled plans should not resolve an FFT backend");

        assert!(backend.is_none());
    }

    #[test]
    fn generalized_oersted_field_reaches_cpu_reference_observables() {
        let plan = FdmPlanIR {
            enable_exchange: false,
            external_field: Some([2.0, -1.0, 0.5]),
            oersted_field_xyz: Some(vec![
                [0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.5, 0.5, 0.5],
                [0.0, 0.0, 0.0],
                [0.0, -1.0, 0.0],
                [-1.0, 0.0, 0.0],
                [-0.5, -0.5, -0.5],
                [0.25, 0.0, 0.0],
                [0.0, 0.25, 0.0],
                [0.0, 0.0, 0.25],
                [0.25, 0.25, 0.0],
                [0.0, 0.25, 0.25],
                [0.25, 0.0, 0.25],
                [0.1, 0.2, 0.3],
                [0.0, 0.0, 0.0],
            ]),
            oersted_realization: Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint),
            ..make_test_plan()
        };

        let (problem, state) = build_snapshot_problem_and_state(&plan).expect("snapshot problem");
        let observables = observe_state(&problem, &state).expect("observables");

        assert_eq!(observables.external_field[0], [2.0, -1.0, 0.5]);
        assert_eq!(observables.oersted_field[0], [0.0, 0.0, 1.0]);
        assert_eq!(observables.oersted_field[1], [0.0, 1.0, 0.0]);
        assert_eq!(
            select_state_observable_field(&observables, "H_OE", true).unwrap(),
            observables.oersted_field
        );
        for component in 0..3 {
            assert!(
                (observables.effective_field[0][component]
                    - (observables.exchange_field[0][component]
                        + observables.demag_field[0][component]
                        + observables.external_field[0][component]
                        + observables.oersted_field[0][component]))
                    .abs()
                    < 1e-12
            );
        }
    }

    #[test]
    fn slonczewski_does_not_enable_zhang_li_builder() {
        let mut plan = make_test_plan();
        plan.current_density = Some([5.0e10, 0.0, 0.0]);
        plan.stt_degree = Some(0.6);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.5);
        plan.stt_epsilon_prime = Some(0.0);

        assert!(build_zl_stt(&plan).is_none());
        assert!(build_slon_stt(&plan, plan.cell_size[2]).is_some());
    }

    #[test]
    fn slonczewski_bottom_flips_torque_direction() {
        let mut plan_top = make_test_plan();
        plan_top.current_density = Some([0.0, 0.0, 8.0e10]);
        plan_top.stt_degree = Some(0.55);
        plan_top.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan_top.stt_lambda = Some(1.4);
        plan_top.stt_epsilon_prime = Some(0.0);
        plan_top.stt_fixed_layer_position = Some("top".to_string());

        let mut plan_bottom = plan_top.clone();
        plan_bottom.stt_fixed_layer_position = Some("bottom".to_string());

        let top = build_slon_stt(&plan_top, plan_top.cell_size[2])
            .expect("top Slonczewski config should build");
        let bottom = build_slon_stt(&plan_bottom, plan_bottom.cell_size[2])
            .expect("bottom Slonczewski config should build");

        assert_eq!(top.current_sign, 1.0);
        assert_eq!(bottom.current_sign, -1.0);
        assert_eq!(
            top.formula,
            fullmag_engine::SlonczewskiFormula::LegacyFullmagV0
        );
        assert_eq!(
            bottom.formula,
            fullmag_engine::SlonczewskiFormula::LegacyFullmagV0
        );
    }

    #[test]
    fn canonical_slonczewski_uses_signed_stack_normal_projection_and_target_mask() {
        let mut plan = make_test_plan();
        plan.current_density = Some([3.0e10, 4.0e10, 0.0]);
        plan.stt_degree = Some(0.55);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.4);
        plan.stt_epsilon_prime = Some(0.0);
        plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
        plan.slonczewski_stack_normal = Some([0.0, 2.0, 0.0]);
        plan.slonczewski_active_mask = Some(vec![true; plan.initial_magnetization.len()]);

        let forward = build_slon_stt(&plan, plan.cell_size[2])
            .expect("canonical Slonczewski config should build");
        let mut reversed_plan = plan.clone();
        reversed_plan.current_density = Some([-3.0e10, -4.0e10, 0.0]);
        let reversed = build_slon_stt(&reversed_plan, reversed_plan.cell_size[2])
            .expect("reversed canonical Slonczewski config should build");

        assert_eq!(forward.current_density_magnitude, 4.0e10);
        assert_eq!(reversed.current_density_magnitude, 4.0e10);
        assert_eq!(forward.current_sign, 1.0);
        assert_eq!(reversed.current_sign, -1.0);
        assert_eq!(
            forward.formula,
            fullmag_engine::SlonczewskiFormula::FullmagV2
        );
        assert_eq!(
            reversed.formula,
            fullmag_engine::SlonczewskiFormula::FullmagV2
        );
        assert_eq!(forward.active_mask, plan.slonczewski_active_mask);
    }

    #[test]
    fn prescribed_sot_builder_preserves_formula_mask_and_constant_envelope() {
        let mut plan = make_test_plan();
        plan.sot_formula_version = Some("prescribed_sot.fullmag.v1".to_string());
        plan.sot_current_density = Some(-4.0e11);
        plan.sot_xi_dl = Some(0.12);
        plan.sot_xi_fl = Some(-0.03);
        plan.sot_sigma = Some([0.0, 1.0, 0.0]);
        plan.sot_thickness = Some(1.5e-9);
        plan.sot_active_mask = Some(vec![true; plan.initial_magnetization.len()]);
        plan.sot_envelope = Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 });

        let config = build_sot(&plan).expect("complete SOT plan must build");
        assert_eq!(config.formula, SotFormula::FullmagV1);
        assert_eq!(config.current_density, -4.0e11);
        assert_eq!(config.active_mask, plan.sot_active_mask);
        assert_eq!(config.envelope, plan.sot_envelope);
    }

    #[test]
    fn helper_max_vector_norm_handles_empty_input() {
        assert_eq!(crate::derived_fields::max_vector_norm(&[]), 0.0);
    }

    #[test]
    fn active_mask_keeps_inactive_m_zero_and_preserves_full_domain_fields() {
        let active_mask = vec![
            true, true, false, false, true, true, false, false, true, true, false, false, true,
            true, false, false,
        ];
        let plan = FdmPlanIR {
            active_mask: Some(active_mask.clone()),
            initial_magnetization: vec![
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
            ],
            enable_demag: true,
            external_field: Some([1e5, 0.0, 0.0]),
            ..make_test_plan()
        };

        let outputs = [
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: 1e-13,
            },
            OutputIR::Field {
                name: "H_demag".to_string(),
                every_seconds: 1e-13,
            },
            OutputIR::Field {
                name: "H_ext".to_string(),
                every_seconds: 1e-13,
            },
        ];

        let executed = execute_reference_fdm(&plan, 2e-13, &outputs, None, None)
            .expect("masked run should succeed");

        let is_zero = |vector: [f64; 3]| vector.iter().all(|value| value.abs() <= 1e-12);

        for (index, is_active) in active_mask.iter().enumerate() {
            if !is_active {
                assert!(
                    is_zero(executed.result.final_magnetization[index]),
                    "inactive cell {index} should stay zero in final magnetization"
                );
            }
        }

        let magnetization_snapshots = executed
            .field_snapshots
            .iter()
            .filter(|snapshot| snapshot.name == "m")
            .collect::<Vec<_>>();
        assert!(!magnetization_snapshots.is_empty());
        for snapshot in magnetization_snapshots {
            for (index, is_active) in active_mask.iter().enumerate() {
                if !is_active {
                    assert!(
                        is_zero(snapshot.vec3_values().unwrap()[index]),
                        "inactive cell {index} should stay zero in snapshot '{}'",
                        snapshot.name
                    );
                }
            }
        }

        let demag_snapshots = executed
            .field_snapshots
            .iter()
            .filter(|snapshot| snapshot.name == "H_demag")
            .collect::<Vec<_>>();
        assert!(!demag_snapshots.is_empty());
        assert!(demag_snapshots.iter().any(|snapshot| {
            snapshot
                .vec3_values()
                .unwrap()
                .iter()
                .zip(&active_mask)
                .any(|(value, is_active)| !is_active && !is_zero(*value))
        }));

        let external_field_snapshots = executed
            .field_snapshots
            .iter()
            .filter(|snapshot| snapshot.name == "H_ext")
            .collect::<Vec<_>>();
        assert!(!external_field_snapshots.is_empty());
        for snapshot in external_field_snapshots {
            for (value, is_active) in snapshot.vec3_values().unwrap().iter().zip(&active_mask) {
                if !is_active {
                    assert_eq!(*value, [1e5, 0.0, 0.0]);
                }
            }
        }
    }

    #[test]
    fn llg_overdamped_relaxation_stops_before_time_limit_on_uniform_state() {
        let plan = FdmPlanIR {
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(1000),
                    max_relaxation_time_s: None,
                },
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
            .expect("relaxation run should succeed");

        assert!(executed.result.steps.len() <= 2);
        let final_time = executed.result.steps.last().expect("final stats").time;
        assert!(
            final_time < 1e-9,
            "relaxation should stop early, got final_time={final_time}"
        );
    }

    #[test]
    fn llg_overdamped_relaxation_uses_pure_damping_rhs() {
        let plan = make_relaxation_precession_test_plan();
        let executed = execute_reference_fdm(&plan, 1e-12, &[], None, None)
            .expect("relaxation should succeed");
        let final_m = executed.result.final_magnetization[0];

        assert!(
            final_m[1].abs() <= 1e-10,
            "pure-damping relaxation should not precess into y, got {:?}",
            final_m
        );
        assert!(
            final_m[2] > 0.0,
            "pure-damping relaxation should move toward +z field, got {:?}",
            final_m
        );
    }

    #[test]
    fn bb_relaxation_stops_on_uniform_state() {
        let plan = FdmPlanIR {
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(1000),
                    max_relaxation_time_s: None,
                },
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
            .expect("BB relaxation should succeed");
        assert_eq!(executed.result.status, RunStatus::Completed);
        assert!(!executed.result.steps.is_empty());
    }

    #[test]
    fn direct_minimization_provenance_names_cpu_minimizer_realization() {
        let plan = FdmPlanIR {
            fixed_timestep: None,
            adaptive_timestep: None,
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(1000),
                    max_relaxation_time_s: None,
                },
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
            .expect("BB relaxation should succeed");

        assert_eq!(
            executed.provenance.requested_energy_minimizer.as_deref(),
            Some("projected_gradient_bb")
        );
        assert_eq!(
            executed.provenance.resolved_energy_minimizer.as_deref(),
            Some("projected_gradient_bb")
        );
        assert_eq!(executed.provenance.timestep_policy, None);
        assert_eq!(
            executed.provenance.energy_minimizer_realization.as_deref(),
            Some("cpu_soa_tangent_gradient")
        );
        assert!(executed.provenance.resolved_integrator.is_none());
    }

    #[test]
    fn ncg_relaxation_stops_on_uniform_state() {
        let plan = FdmPlanIR {
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::NonlinearCg,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(1000),
                    max_relaxation_time_s: None,
                },
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
            .expect("NCG relaxation should succeed");
        assert_eq!(executed.result.status, RunStatus::Completed);
        assert!(!executed.result.steps.is_empty());
    }

    #[test]
    fn bb_relaxation_decreases_energy_on_random_initial() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);
        let plan = FdmPlanIR {
            initial_magnetization: random_m0,
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(5000),
                    max_relaxation_time_s: None,
                },
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
            .expect("BB relaxation should succeed");
        assert!(
            executed.result.steps.len() >= 2,
            "should have initial + final stats"
        );
        let first_energy = executed.result.steps.first().unwrap().e_ex;
        let last_energy = executed.result.steps.last().unwrap().e_ex;
        assert!(
            last_energy <= first_energy + 1e-25,
            "BB should decrease exchange energy: {} -> {}",
            first_energy,
            last_energy
        );
    }

    #[test]
    fn ncg_relaxation_decreases_energy_on_random_initial() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);
        let plan = FdmPlanIR {
            initial_magnetization: random_m0,
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::NonlinearCg,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(5000),
                    max_relaxation_time_s: None,
                },
            }),
            ..make_test_plan()
        };

        let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
            .expect("NCG relaxation should succeed");
        assert!(
            executed.result.steps.len() >= 2,
            "should have initial + final stats"
        );
        let first_energy = executed.result.steps.first().unwrap().e_ex;
        let last_energy = executed.result.steps.last().unwrap().e_ex;
        assert!(
            last_energy <= first_energy + 1e-25,
            "NCG should decrease exchange energy: {} -> {}",
            first_energy,
            last_energy
        );
    }

    #[test]
    fn all_algorithms_converge_to_similar_equilibrium() {
        let random_m0 = fullmag_plan::generate_random_unit_vectors(42, 16);
        let base = FdmPlanIR {
            initial_magnetization: random_m0,
            fixed_timestep: Some(5e-14), // larger dt for faster LLG convergence
            ..make_test_plan()
        };

        let mut energies = Vec::new();
        for algorithm in [
            RelaxationAlgorithmIR::LlgOverdamped,
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
        ] {
            let plan = FdmPlanIR {
                relaxation: Some(RelaxationControlIR {
                    algorithm,
                    stop: fullmag_ir::RelaxStopIR {
                        torque_tolerance_apm: Some(1e-4),
                        energy_tolerance_j: None,
                        max_steps: Some(2000),
                        max_relaxation_time_s: None,
                    },
                }),
                ..base.clone()
            };
            let executed = execute_reference_fdm(&plan, 1e-9, &[], None, None)
                .expect(&format!("{:?} relaxation should succeed", algorithm));
            let final_energy = executed.result.steps.last().unwrap().e_total;
            energies.push((algorithm, final_energy));
        }

        // All algorithms should converge to similar energy (within 20% relative or 1e-25 absolute)
        let (_, ref_energy) = energies[0];
        for (algorithm, energy) in &energies[1..] {
            let delta = (energy - ref_energy).abs();
            let relative = if ref_energy.abs() > 1e-25 {
                delta / ref_energy.abs()
            } else {
                delta
            };
            assert!(
                relative < 0.2 || delta < 1e-25,
                "{:?} final energy {} differs from LLG reference {} by {:.1}%",
                algorithm,
                energy,
                ref_energy,
                relative * 100.0
            );
        }
    }

    #[test]
    fn frozen_spins_checkpoint_round_trip_restores_reference_without_selector_recapture() {
        let mask = vec![true, false];
        let frozen_dof_count = 1;
        let active_dof_count = 2;
        let free_dof_count = 1;
        let mut hash = Sha256::new();
        hash.update((mask.len() as u64).to_le_bytes());
        hash.update(
            mask.iter()
                .map(|value| u8::from(*value))
                .collect::<Vec<_>>(),
        );
        let mask_sha256 = format!("{:x}", hash.finalize());
        let plan = FdmPlanIR {
            grid: GridDimensions { cells: [2, 1, 1] },
            region_mask: vec![0; 2],
            initial_magnetization: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            frozen_spins: Some(ResolvedFrozenSpinsPlanIR {
                schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
                constraint_ids: vec!["pinned".to_string()],
                frozen_mask: mask,
                active_dof_count,
                frozen_dof_count,
                free_dof_count,
                mask_sha256: mask_sha256.clone(),
                grid_or_mesh_fingerprint: "runtime-test-grid".to_string(),
                source_state_revision: Some(1),
                all_active_dofs_frozen: false,
                certificate: SelectionCertificateIR {
                    schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                    evaluator_id: "selection.fdm_cell_center.v1".to_string(),
                    constraint_ids: vec!["pinned".to_string()],
                    authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                        constraint_id: "pinned".to_string(),
                        selector_sha256: "a".repeat(64),
                    }],
                    raw_candidate_dof_count: 1,
                    inactive_candidate_dof_count: 0,
                    active_dof_count,
                    frozen_dof_count,
                    free_dof_count,
                    bounds_m: None,
                    grid_or_mesh_fingerprint: "runtime-test-grid".to_string(),
                    source_state_revision: Some(1),
                    mask_sha256,
                    resolved_reference_sha256: "b".repeat(64),
                    warnings: Vec::new(),
                },
            }),
            ..make_test_plan()
        };
        let first = execute_reference_fdm(&plan, 1e-14, &[], None, None)
            .expect("initial Frozen Spins run should succeed");
        let checkpoint_bytes = first
            .auxiliary_artifacts
            .iter()
            .find(|artifact| {
                artifact.relative_path == "constraints/frozen_spins_checkpoint.v1.json"
            })
            .expect("Frozen Spins run must emit its durable checkpoint artifact")
            .bytes
            .clone();
        let mut checkpoint: serde_json::Value =
            serde_json::from_slice(&checkpoint_bytes).expect("checkpoint JSON should decode");
        checkpoint["reference"] = serde_json::json!([[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]);
        checkpoint["magnetization"] = checkpoint["reference"].clone();
        let mut reference_hash = Sha256::new();
        reference_hash.update(2_u64.to_le_bytes());
        for value in [[0.0_f64, 0.0, 1.0], [0.0, 1.0, 0.0]] {
            for component in value {
                reference_hash.update(component.to_bits().to_le_bytes());
            }
        }
        checkpoint["reference_sha256"] =
            serde_json::Value::String(format!("{:x}", reference_hash.finalize()));

        let mut changed_problem = plan.clone();
        changed_problem.initial_magnetization[1] = [0.0, 0.0, 1.0];
        let mismatch = execute_reference_fdm_with_coupled_checkpoint(
            &changed_problem,
            1e-14,
            &[],
            None,
            None,
            Some(checkpoint.clone()),
        )
        .expect_err("ExactResume must reject a checkpoint from another problem");
        assert!(
            mismatch
                .message
                .contains("frozen_spins_checkpoint_problem_hash_mismatch"),
            "unexpected mismatch: {}",
            mismatch.message
        );

        let resumed = execute_reference_fdm_with_coupled_checkpoint(
            &plan,
            1e-14,
            &[],
            None,
            None,
            Some(checkpoint),
        )
        .expect("Frozen Spins checkpoint resume should succeed");

        assert_eq!(
            resumed.result.final_magnetization[0].map(f64::to_bits),
            [0.0, 0.0, 1.0].map(f64::to_bits),
            "restart must use the persisted reference, not recapture the selector"
        );
    }

    fn abm3_runner_plan() -> FdmPlanIR {
        FdmPlanIR {
            integrator: Some(IntegratorChoice::Abm3),
            fixed_timestep: Some(1.0e-14),
            external_field: Some([0.0, 0.0, 1.0e4]),
            ..make_test_plan()
        }
    }

    #[test]
    fn abm3_runner_checkpoint_resume_matches_uninterrupted_execution() {
        let plan = abm3_runner_plan();
        let first = execute_reference_fdm(&plan, 4.0e-14, &[], None, None)
            .expect("ABM3 checkpoint seed run");
        let checkpoint_artifact = first
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "solver/fdm_cpu_abm3_checkpoint.v1.json")
            .expect("ABM3 run must emit a durable solver checkpoint");
        let checkpoint: serde_json::Value =
            serde_json::from_slice(&checkpoint_artifact.bytes).expect("ABM3 checkpoint JSON");
        assert_eq!(checkpoint["schema"], FDM_ABM3_RUNNER_CHECKPOINT_SCHEMA);
        assert_eq!(checkpoint["step"], 4);
        assert_eq!(
            checkpoint["solver"]["abm3"]["rhs_history"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            checkpoint["solver"]["abm3"]["rhs_times_seconds"]
                .as_array()
                .unwrap()
                .len(),
            3
        );

        let uninterrupted =
            execute_reference_fdm(&plan, 5.0e-14, &[], None, None).expect("uninterrupted ABM3 run");
        let resumed = execute_reference_fdm_with_coupled_checkpoint(
            &plan,
            5.0e-14,
            &[],
            None,
            None,
            Some(checkpoint.clone()),
        )
        .expect("resumed ABM3 run");
        assert_eq!(
            resumed
                .result
                .final_magnetization
                .iter()
                .flatten()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            uninterrupted
                .result
                .final_magnetization
                .iter()
                .flatten()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>()
        );
        let telemetry = resumed
            .result
            .steps
            .last()
            .and_then(|stats| stats.per_object_scalars.get("solver.abm3"))
            .expect("runner must publish ABM3 telemetry");
        assert_eq!(telemetry["startup_step"], 0.0);
        assert_eq!(telemetry["rhs_evaluations"], 2.0);

        let mut changed_plan = plan;
        changed_plan.external_field = Some([0.0, 0.0, 2.0e4]);
        let error = execute_reference_fdm_with_coupled_checkpoint(
            &changed_plan,
            5.0e-14,
            &[],
            None,
            None,
            Some(checkpoint),
        )
        .expect_err("changed physics must invalidate the ABM3 checkpoint");
        assert!(error.message.contains("plan identity mismatch"));
    }

    #[test]
    fn abm3_frozen_spins_checkpoint_resume_is_bitwise_identical() {
        let mut plan = abm3_runner_plan();
        let mut mask = vec![false; plan.initial_magnetization.len()];
        mask[0] = true;
        plan.frozen_spins = Some(resolved_frozen_spins_test_plan(mask));
        let frozen_reference_bits = plan.initial_magnetization[0].map(f64::to_bits);

        let first = execute_reference_fdm(&plan, 4.0e-14, &[], None, None)
            .expect("ABM3 plus Frozen Spins checkpoint seed run");
        let checkpoint_artifact = first
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "solver/fdm_cpu_abm3_checkpoint.v1.json")
            .expect("combined ABM3 checkpoint must be emitted");
        let checkpoint: serde_json::Value = serde_json::from_slice(&checkpoint_artifact.bytes)
            .expect("combined ABM3 checkpoint JSON");
        assert_eq!(
            checkpoint["frozen_spins"]["schema"],
            FROZEN_SPINS_CHECKPOINT_SCHEMA
        );

        let uninterrupted = execute_reference_fdm(&plan, 5.0e-14, &[], None, None)
            .expect("uninterrupted ABM3 plus Frozen Spins run");
        let resumed = execute_reference_fdm_with_coupled_checkpoint(
            &plan,
            5.0e-14,
            &[],
            None,
            None,
            Some(checkpoint),
        )
        .expect("resumed ABM3 plus Frozen Spins run");

        assert_eq!(
            resumed.result.final_magnetization[0].map(f64::to_bits),
            frozen_reference_bits,
            "hard restore must preserve the frozen site at zero ULP"
        );
        assert_eq!(
            resumed
                .result
                .final_magnetization
                .iter()
                .flatten()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            uninterrupted
                .result
                .final_magnetization
                .iter()
                .flatten()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            "ExactResume must preserve the combined multistep and constraint state"
        );
    }

    #[test]
    fn step_recovery_eligibility_covers_default_and_scheduled_llg_outputs() {
        let plan = make_test_plan();
        assert!(supports_step_recovery(&plan, &[]));
        assert!(supports_step_recovery(
            &plan,
            &[
                OutputIR::Scalar {
                    name: "E_total".into(),
                    every_seconds: 2.0e-14,
                },
                OutputIR::Field {
                    name: "m".into(),
                    every_seconds: 2.0e-14,
                },
            ],
        ));
        let thermal_plan = FdmPlanIR {
            temperature: Some(300.0),
            thermal_seed_config: Some(fullmag_ir::ThermalSeedConfig {
                runtime_stream: None,
                policy: fullmag_ir::SeedPolicy::SystemEntropy,
                seed: None,
            }),
            ..plan.clone()
        };
        assert!(supports_step_recovery(&thermal_plan, &[]));
        assert!(!supports_step_recovery(
            &FdmPlanIR {
                integrator: Some(IntegratorChoice::Abm3),
                temperature: Some(300.0),
                ..plan.clone()
            },
            &[],
        ));
        assert!(!supports_step_recovery(
            &plan,
            &[OutputIR::SaveQuantity {
                quantity_id: "m".into(),
                every_seconds: 2.0e-14,
                reduction: None,
                component: None,
            }],
        ));
        assert!(!supports_step_recovery(
            &FdmPlanIR {
                relaxation: Some(direct_minimizer_test_control()),
                ..plan
            },
            &[],
        ));
    }

    const FDM_RECOVERY_CHILD_CASE_ENV: &str = "FULLMAG_TEST_FDM_RECOVERY_CHILD_CASE";
    const FDM_RECOVERY_RESUME_CHILD_ENV: &str = "FULLMAG_TEST_FDM_RECOVERY_RESUME_CHILD";
    const FDM_RECOVERY_DIRECTORY_ENV: &str = "FULLMAG_TEST_FDM_RECOVERY_DIRECTORY";
    const FDM_RECOVERY_OUTPUT_ENV: &str = "FULLMAG_TEST_FDM_RECOVERY_OUTPUT";
    const FDM_RECOVERY_EXIT_AFTER_STEP_ENV: &str = "FULLMAG_TEST_FDM_RECOVERY_EXIT_AFTER_STEP";

    fn solver_recovery_test_case(case: &str) -> (FdmPlanIR, Vec<OutputIR>, f64) {
        let mut plan = FdmPlanIR {
            initial_magnetization: fullmag_plan::generate_random_unit_vectors(77, 16),
            external_field: Some([0.0, 0.0, 1.0e4]),
            ..make_test_plan()
        };
        match case {
            "prescribed_origin" => {
                let dt = 2.0_f64.powi(-73);
                plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
                plan.time_stage.start_time_s = 2.0 * dt;
                plan.fixed_timestep = Some(dt);
                plan.mel_uniform_strain = Some([1.0e-6; 6]);
                plan.mel_b1 = Some(1.0e6);
                plan.mel_b2 = Some(1.0e6);
                let outputs = vec![
                    OutputIR::Scalar { name: "E_total".into(), every_seconds: 2.0 * dt },
                    OutputIR::Field { name: "m".into(), every_seconds: 2.0 * dt },
                ];
                return (plan, outputs, 10.0 * dt);
            }
            "heun" => {}
            "rk45" => {
                plan.integrator = Some(IntegratorChoice::Rk45);
                plan.fixed_timestep = None;
                let mut adaptive = adaptive_test_policy();
                adaptive.atol = 1.0e-4;
                adaptive.dt_initial = Some(1.0e-14);
                adaptive.dt_min = 1.0e-16;
                adaptive.dt_max = Some(4.0e-14);
                plan.adaptive_timestep = Some(adaptive);
            }
            "abm3" => {
                plan.integrator = Some(IntegratorChoice::Abm3);
            }
            "thermal_entropy" => {
                plan.temperature = Some(300.0);
                plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                    runtime_stream: None,
                    policy: fullmag_ir::SeedPolicy::SystemEntropy,
                    seed: None,
                });
            }
            "relaxation" => {
                plan.relaxation = Some(RelaxationControlIR {
                    algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                    stop: fullmag_ir::RelaxStopIR {
                        torque_tolerance_apm: Some(f64::MAX),
                        energy_tolerance_j: None,
                        max_steps: Some(20),
                        max_relaxation_time_s: None,
                    },
                });
            }
            _ => panic!("unknown FDM recovery test case: {case}"),
        }
        let outputs = vec![
            OutputIR::Scalar {
                name: "E_total".into(),
                every_seconds: 2.0e-14,
            },
            OutputIR::Field {
                name: "m".into(),
                every_seconds: 2.0e-14,
            },
        ];
        let until = if case == "relaxation" { f64::INFINITY } else { 1.0e-13 };
        (plan, outputs, until)
    }

    fn fdm_recovery_artifact_context(case: &str) -> crate::artifacts::FieldArtifactContext {
        crate::artifacts::FieldArtifactContext {
            snapshot_owner: None,
            problem_name: format!("fdm-step-recovery-{case}"),
            ir_version: "v0".to_string(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 16}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        }
    }

    fn execute_fdm_recovery_test_run(
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        artifact_writer: Option<ArtifactPipelineSender>,
    ) -> Result<ExecutedRun, RunError> {
        let mut on_step = |_update: StepUpdate| StepAction::Continue;
        execute_reference_fdm(
            plan,
            until_seconds,
            outputs,
            Some(LiveStepConsumer {
                grid: plan.grid.cells,
                field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: None,
                on_step: &mut on_step,
            }),
            artifact_writer,
        )
    }

    #[test]
    fn accepted_fdm_step_checkpoint_resumes_exactly_after_process_death() {
        if let Some(case) = std::env::var_os(FDM_RECOVERY_CHILD_CASE_ENV) {
            let case = case.to_string_lossy();
            let directory = std::path::PathBuf::from(
                std::env::var_os(FDM_RECOVERY_DIRECTORY_ENV).expect("checkpoint directory"),
            );
            let output = std::path::PathBuf::from(
                std::env::var_os(FDM_RECOVERY_OUTPUT_ENV).expect("child artifact directory"),
            );
            let (plan, outputs, until) = solver_recovery_test_case(&case);
            let mut pipeline = crate::artifact_pipeline::ArtifactPipeline::start(
                output,
                fdm_recovery_artifact_context(&case),
                2,
            )
            .expect("child artifact pipeline");
            let mut sender = pipeline.sender();
            let mut recovery = crate::solver_recovery::StepRecovery::for_test(&directory);
            if std::env::var_os(FDM_RECOVERY_RESUME_CHILD_ENV).is_some() {
                recovery = recovery.resume_for_test();
            }
            sender.solver_recovery = Some(recovery);
            execute_fdm_recovery_test_run(&plan, until, &outputs, Some(sender))
                .expect("child FDM execution before simulated process death");
            panic!("accepted-step crash hook did not terminate the child process");
        }

        let test_root = tempfile::tempdir().expect("FDM recovery test directory");
        for case in ["heun", "rk45", "abm3", "thermal_entropy", "relaxation", "prescribed_origin"] {
            let recovery_directory = test_root.path().join(format!("{case}-checkpoint"));
            std::fs::create_dir(&recovery_directory).expect("checkpoint directory");
            let child_output = test_root.path().join(format!("{case}-crashed-output"));
            let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "fdm::cpu::reference::tests::accepted_fdm_step_checkpoint_resumes_exactly_after_process_death",
                ])
                .env(FDM_RECOVERY_CHILD_CASE_ENV, case)
                .env(FDM_RECOVERY_DIRECTORY_ENV, &recovery_directory)
                .env(FDM_RECOVERY_OUTPUT_ENV, &child_output)
                .env(FDM_RECOVERY_EXIT_AFTER_STEP_ENV, "3")
                .output()
                .expect("start crash-isolation child");
            assert_eq!(
                child.status.code(),
                Some(86),
                "child must exit immediately after committing accepted step 3; stdout={}, stderr={}",
                String::from_utf8_lossy(&child.stdout),
                String::from_utf8_lossy(&child.stderr),
            );

            let recovery = crate::solver_recovery::StepRecovery::for_test(&recovery_directory)
                .resume_for_test();
            let (checkpoint_step, checkpoint_time, checkpoint) = recovery
                .restore::<step_recovery::FdmCpuStepRecoveryCheckpointV1>()
                .expect("committed checkpoint decodes")
                .expect("child must leave a valid accepted-step checkpoint");
            assert_eq!(checkpoint_step, 3);
            assert_eq!(checkpoint.step, checkpoint_step);
            assert_eq!(checkpoint.time_seconds.to_bits(), checkpoint_time.to_bits());

            // Kill a second process immediately after it republishes the
            // validated restored step. A later attempt must still select it.
            let restore_child_output = test_root.path().join(format!("{case}-restored-child-output"));
            let restore_child = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "fdm::cpu::reference::tests::accepted_fdm_step_checkpoint_resumes_exactly_after_process_death",
                ])
                .env(FDM_RECOVERY_CHILD_CASE_ENV, case)
                .env(FDM_RECOVERY_RESUME_CHILD_ENV, "1")
                .env(FDM_RECOVERY_DIRECTORY_ENV, &recovery_directory)
                .env(FDM_RECOVERY_OUTPUT_ENV, &restore_child_output)
                .env(FDM_RECOVERY_EXIT_AFTER_STEP_ENV, "3")
                .output()
                .expect("start restored-checkpoint crash child");
            assert_eq!(
                restore_child.status.code(),
                Some(86),
                "restored child must exit immediately after re-saving step 3; stdout={}, stderr={}",
                String::from_utf8_lossy(&restore_child.stdout),
                String::from_utf8_lossy(&restore_child.stderr),
            );
            let after_restore_crash = crate::solver_recovery::StepRecovery::for_test(&recovery_directory)
                .resume_for_test()
                .restore::<step_recovery::FdmCpuStepRecoveryCheckpointV1>()
                .expect("restored accepted checkpoint survives a second process death")
                .expect("restored process must republish its accepted checkpoint before stepping");
            assert_eq!(after_restore_crash.0, checkpoint_step);
            assert_eq!(after_restore_crash.1.to_bits(), checkpoint_time.to_bits());
            let recovery = crate::solver_recovery::StepRecovery::for_test(&recovery_directory)
                .resume_for_test();

            let (plan, outputs, until) = solver_recovery_test_case(case);
            let mut baseline_plan = plan.clone();
            if case == "thermal_entropy" {
                baseline_plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                    runtime_stream: None,
                    policy: fullmag_ir::SeedPolicy::Fixed,
                    seed: Some(checkpoint.thermal_seed),
                });
            }
            let uninterrupted = execute_fdm_recovery_test_run(&baseline_plan, until, &outputs, None)
                .expect("uninterrupted FDM baseline");

            let resumed_output = test_root.path().join(format!("{case}-resumed-output"));
            let mut pipeline = crate::artifact_pipeline::ArtifactPipeline::start(
                resumed_output,
                fdm_recovery_artifact_context(case),
                2,
            )
            .expect("resume artifact pipeline");
            let mut sender = pipeline.sender();
            sender.solver_recovery = Some(recovery);
            let resumed = execute_fdm_recovery_test_run(&plan, until, &outputs, Some(sender))
                .expect("FDM step checkpoint resume");
            pipeline.finish().expect("resume artifact pipeline drains");

            assert_eq!(
                resumed.result.final_magnetization.iter().flatten().map(|value| value.to_bits()).collect::<Vec<_>>(),
                uninterrupted.result.final_magnetization.iter().flatten().map(|value| value.to_bits()).collect::<Vec<_>>(),
                "magnetization must continue bitwise across a killed process for {case}"
            );
            let baseline_terminal = uninterrupted.result.steps.last().expect("baseline terminal row");
            let resumed_terminal = resumed.result.steps.last().expect("resumed terminal row");
            assert_eq!(resumed_terminal.step, baseline_terminal.step, "absolute step must continue for {case}");
            assert_eq!(resumed_terminal.time.to_bits(), baseline_terminal.time.to_bits(), "physical time must continue for {case}");
            if case == "prescribed_origin" {
                let dt = plan.fixed_timestep.unwrap();
                assert_eq!(checkpoint_time, 5.0 * dt);
                assert_eq!((resumed_terminal.step, resumed_terminal.time), (10, 12.0 * dt));
                let times = resumed.result.steps.iter().map(|s| (s.step, s.time)).collect::<Vec<_>>();
                assert_eq!(times, [(4, 6.0 * dt), (6, 8.0 * dt), (8, 10.0 * dt), (10, 12.0 * dt)]);
            }
            if case != "relaxation" {
                assert!(
                    resumed.result.steps.iter().all(|row| row.step > checkpoint_step),
                    "resumed output history must not republish the restored accepted row for {case}"
                );
            }
            assert!(
                resumed.result.steps.windows(2).all(|rows| rows[0].step < rows[1].step),
                "resumed scalar output history must not contain duplicate accepted steps for {case}"
            );
        }
    }
}
