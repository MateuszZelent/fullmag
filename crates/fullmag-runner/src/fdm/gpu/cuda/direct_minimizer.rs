//! CUDA FDM direct-minimizer execution loop.
//!
//! The CUDA FDM backend owns field transfer and observable refresh. This module
//! owns the runner-side direct-minimizer loop for the FDM CUDA lane so
//! `dispatch.rs` can stay focused on backend selection and finalization.
//!
//! Single-layer `projected_gradient_bb` runs fully device-resident (both FP64
//! and FP32): only compact control scalar reductions cross D2H inside the hot
//! loop. Field transfers serve requested autosaves, live snapshots and
//! terminal finalization.

use fullmag_ir::{ExecutionPrecision, FdmPlanIR, RelaxationControlIR};

use crate::artifact_pipeline::ArtifactRecorder;
use crate::fdm::gpu::cuda::artifacts::{record_cuda_due_fields, CudaFieldCaptureLedger};
use crate::fdm::gpu::cuda::spin_transport::{GpuM1TransportSession, NativeGpuM1TransportAbi};
use crate::fdm::gpu::cuda::live_observations::FdmLiveObservationScheduler;
use crate::fdm::gpu::cuda::native::{
    NativeFdmBackend, SINGLE_LAYER_BB_OP_CAPTURE, SINGLE_LAYER_BB_OP_EVALUATE,
    SINGLE_LAYER_BB_OP_NCG_RESET, SINGLE_LAYER_BB_OP_NCG_TRIAL, SINGLE_LAYER_BB_OP_NCG_UPDATE,
    SINGLE_LAYER_BB_OP_RESTORE, SINGLE_LAYER_BB_OP_TRIAL, SINGLE_LAYER_BB_SCALAR_COUNT,
};
use crate::interactive_runtime::{display_is_global_scalar, display_refresh_due};
use crate::relaxation::direct_minimizer::{
    apply_direct_minimizer_step_metrics, backtracked_step_size,
    direct_minimizer_backtrack_exhausted, direct_minimizer_energy_tolerance_j,
    direct_minimizer_gradient_degenerate, direct_minimizer_gradient_invalid,
    direct_minimizer_step_budget, direct_minimizer_within_runtime_budget, energy_metric_dot,
    format_line_search_failure_message, mask_vectors_to_active_domain,
    nonlinear_cg_armijo_accepts_with_tolerance, nonlinear_cg_descent_direction_dot,
    nonlinear_cg_initial_step_size, nonlinear_cg_line_search_with_tolerance,
    nonlinear_cg_next_direction, projected_gradient_armijo_accepts_with_tolerance,
    projected_gradient_step_size_from_products, snapshot_trial_evaluation_counts,
    DirectMinimizerAlgorithm, DirectMinimizerControl, DirectMinimizerLineSearchFailure,
    DirectMinimizerState, DirectMinimizerTrialEvaluation, ARMIJO_COEFFICIENT, DEFAULT_STEP_SIZE,
    MAX_STEP_SIZE, MIN_STEP_SIZE, NONLINEAR_CG_MAX_BACKTRACK, NONLINEAR_CG_RESTART_INTERVAL,
    PROJECTED_GRADIENT_MAX_BACKTRACK,
};
use crate::relaxation::vector_math::tangent_gradient_from_field;
use crate::relaxation::{
    EnergyPlateauRangeJ, RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
use crate::scalar_metrics::single_object_scalars;
use crate::types::{LiveStepConsumer, RunError, StepAction, StepStats, StepUpdate};
use std::time::Instant;

const EVAL_SCALAR_D2H_BYTES: u64 = (SINGLE_LAYER_BB_SCALAR_COUNT * std::mem::size_of::<f64>()) as u64;
const TRIAL_SCALAR_D2H_BYTES: u64 = (2 * std::mem::size_of::<f64>()) as u64;

pub(crate) struct DirectMinimizerOutputs<'a> {
    pub(super) artifacts: &'a mut ArtifactRecorder,
    pub(super) steps: &'a mut Vec<StepStats>,
    pub(super) capture_ledger: &'a mut CudaFieldCaptureLedger,
    pub(super) gpu_transport: Option<&'a mut GpuM1TransportSession<NativeGpuM1TransportAbi>>,
}

impl DirectMinimizerOutputs<'_> {
    fn record_accepted_state(
        &mut self,
        backend: &NativeFdmBackend,
        plan: &FdmPlanIR,
        cell_count: usize,
        stats: &StepStats,
    ) -> Result<(), RunError> {
        self.artifacts.observe_energy_evaluation();
        self.artifacts.record_scalar(stats)?;
        // The accepted evaluation still owns the matching quasistatic state.
        // Capture it before another trial overwrites the device workspace.
        record_cuda_due_fields(
            backend,
            plan,
            cell_count,
            stats,
            Vec::new(),
            self.capture_ledger,
            self.artifacts,
            self.gpu_transport.as_deref_mut(),
        )?;
        self.steps.push(stats.clone());
        Ok(())
    }
}

pub(crate) struct CudaDirectMinimizerOutcome {
    pub(crate) latest_stats: Option<StepStats>,
    pub(crate) cancelled: bool,
    pub(crate) torque_confirmed: bool,
    pub(crate) numerical_stagnation: bool,
}

#[derive(Debug, Clone, Copy)]
struct ResidentSingleLayerBbEval {
    e_ex: f64,
    e_demag: f64,
    e_ext: f64,
    e_ani_uniaxial: f64,
    e_ani_cubic: f64,
    e_dmi_aggregate: f64,
    e_total: f64,
    objective_j: f64,
    max_torque_apm: f64,
    max_h_eff: f64,
    max_h_demag: f64,
    max_grad_apm: f64,
    mx: f64,
    my: f64,
    mz: f64,
    weighted_g_norm_sq: f64,
    chord_increment_j: f64,
    s_dot_s: f64,
    s_dot_y: f64,
    y_dot_y: f64,
    changed_count: f64,
}

fn flatten_vectors(values: &[[f64; 3]]) -> Vec<f64> {
    values.iter().flat_map(|v| v.iter().copied()).collect()
}

fn ensure_single_object_scalars(stats: &mut StepStats, object_id: &str) {
    if stats.per_object_scalars.is_empty() {
        stats.per_object_scalars = single_object_scalars(object_id, stats);
    }
}

fn elapsed_ns(started: Instant) -> u64 {
    started.elapsed().as_nanos().min(u64::MAX as u128) as u64
}

fn line_search_failure_diagnostics(
    state: &DirectMinimizerState,
    ms_apm: &[f64],
    volumes_m3: &[f64],
    cell_volume_m3: f64,
) -> (f64, f64, usize, f64, f64, f64) {
    let mut gradient_max_apm: f64 = 0.0;
    let mut active_gradient_max_apm: f64 = 0.0;
    let mut active_cell_count = 0usize;
    let mut ms_min_apm = f64::INFINITY;
    let mut ms_max_apm = f64::NEG_INFINITY;
    for ((gradient, ms), volume) in state
        .gradient
        .iter()
        .zip(ms_apm.iter())
        .zip(volumes_m3.iter())
    {
        let norm =
            (gradient[0] * gradient[0] + gradient[1] * gradient[1] + gradient[2] * gradient[2])
                .sqrt();
        gradient_max_apm = gradient_max_apm.max(norm);
        if *volume > 0.0 {
            active_cell_count += 1;
            active_gradient_max_apm = active_gradient_max_apm.max(norm);
            ms_min_apm = ms_min_apm.min(*ms);
            ms_max_apm = ms_max_apm.max(*ms);
        }
    }
    if active_cell_count == 0 {
        ms_min_apm = 0.0;
        ms_max_apm = 0.0;
    }
    (
        gradient_max_apm,
        active_gradient_max_apm,
        active_cell_count,
        cell_volume_m3,
        ms_min_apm,
        ms_max_apm,
    )
}

fn plan_domain_diagnostics(plan: &FdmPlanIR, cell_count: usize) -> (usize, f64, f64, f64) {
    let cell_volume_m3 = plan.cell_size.iter().product::<f64>();
    let active_mask = plan.active_mask.as_deref();
    let ms_field = plan.material.ms_field.as_deref();
    let uniform_ms = plan.material.saturation_magnetisation;
    let mut active_cell_count = 0usize;
    let mut ms_min_apm = f64::INFINITY;
    let mut ms_max_apm = f64::NEG_INFINITY;
    for index in 0..cell_count {
        let active = active_mask.is_none_or(|mask| mask.get(index).copied().unwrap_or(false));
        if !active {
            continue;
        }
        active_cell_count += 1;
        let ms = ms_field
            .and_then(|field| field.get(index).copied())
            .unwrap_or(uniform_ms);
        ms_min_apm = ms_min_apm.min(ms);
        ms_max_apm = ms_max_apm.max(ms);
    }
    if active_cell_count == 0 {
        ms_min_apm = 0.0;
        ms_max_apm = 0.0;
    }
    (active_cell_count, cell_volume_m3, ms_min_apm, ms_max_apm)
}

fn restore_previous_state_after_failed_line_search(
    backend: &mut NativeFdmBackend,
    magnetization: &[[f64; 3]],
    algorithm: &str,
    max_backtracks: u32,
    failure: DirectMinimizerLineSearchFailure,
) -> Result<RunError, RunError> {
    backend.upload_magnetization(magnetization)?;
    backend.refresh_observables()?;
    Ok(RunError {
        message: format!(
            "{}; previous magnetization was restored",
            format_line_search_failure_message(algorithm, max_backtracks, failure)
        ),
    })
}

fn evaluate_resident_bb(
    backend: &mut NativeFdmBackend,
    packed: &mut [f64; SINGLE_LAYER_BB_SCALAR_COUNT],
) -> Result<ResidentSingleLayerBbEval, RunError> {
    backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_EVALUATE, 0.0, packed)?;
    if packed.iter().any(|x| !x.is_finite()) || packed[21] != 0.0 {
        return Err(RunError {
            message: "resident single-layer BB returned nonfinite/unnormalized state".to_string(),
        });
    }
    let e_ex = packed[0];
    let e_demag = packed[1];
    let e_ext = packed[2];
    let e_ani_uniaxial = packed[3];
    let e_ani_cubic = packed[4];
    let e_dmi_aggregate = packed[5];
    let coupled_energy = packed[6];
    let e_total =
        e_ex + e_demag + e_ext + e_ani_uniaxial + e_ani_cubic + e_dmi_aggregate + coupled_energy;
    let weight_sum = packed[14];
    let (mx, my, mz) = if weight_sum.is_finite() && weight_sum > 0.0 {
        (
            packed[11] / weight_sum,
            packed[12] / weight_sum,
            packed[13] / weight_sum,
        )
    } else {
        (0.0, 0.0, 0.0)
    };
    Ok(ResidentSingleLayerBbEval {
        e_ex,
        e_demag,
        e_ext,
        e_ani_uniaxial,
        e_ani_cubic,
        e_dmi_aggregate,
        e_total,
        objective_j: backend.quasistatic_objective(e_total)?,
        max_torque_apm: packed[7],
        max_h_eff: packed[8],
        max_h_demag: packed[9],
        max_grad_apm: packed[10],
        mx,
        my,
        mz,
        weighted_g_norm_sq: packed[15],
        chord_increment_j: packed[16],
        s_dot_s: packed[17],
        s_dot_y: packed[18],
        y_dot_y: packed[19],
        changed_count: packed[20],
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectMinimizerStop {
    Torque,
    Energy,
}

/// A stop can be satisfied by energy before three torque samples agree.
fn observe_accepted_stop(
    confirmation: &mut RelaxationTorqueConfirmation,
    control: &RelaxationControlIR,
    energy_plateau: Option<EnergyPlateauRangeJ>,
    torque_apm: f64,
    accepted_step: u64,
) -> Option<DirectMinimizerStop> {
    confirmation
        .observe_at_accepted_step(control, energy_plateau, torque_apm, accepted_step)
        .then(|| {
            if confirmation.confirmed() {
                DirectMinimizerStop::Torque
            } else {
                DirectMinimizerStop::Energy
            }
        })
}

/// Completes the shared three-sample torque confirmation with fresh fields of
/// the unchanged accepted state. These evaluations do not enter the energy window.
fn confirm_resident_torque(
    backend: &mut NativeFdmBackend,
    packed: &mut [f64; SINGLE_LAYER_BB_SCALAR_COUNT],
    control: &RelaxationControlIR,
    torque_confirmation: &mut RelaxationTorqueConfirmation,
    current_eval: &mut ResidentSingleLayerBbEval,
) -> Result<bool, RunError> {
    for _ in 0..2 {
        *current_eval = evaluate_resident_bb(backend, packed)?;
        if torque_confirmation.observe(control, None, current_eval.max_torque_apm) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn restore_resident_state(
    backend: &mut NativeFdmBackend,
    packed: &mut [f64; SINGLE_LAYER_BB_SCALAR_COUNT],
) -> Result<ResidentSingleLayerBbEval, RunError> {
    backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_RESTORE, 0.0, packed)?;
    evaluate_resident_bb(backend, packed)
}

fn restore_resident_state_on_error(
    primary: RunError,
    backend: &mut NativeFdmBackend,
    packed: &mut [f64; SINGLE_LAYER_BB_SCALAR_COUNT],
) -> RunError {
    match restore_resident_state(backend, packed) {
        Ok(_) => primary,
        Err(restore_err) => RunError {
            message: format!(
                "{}; accepted-state restore failed: {}",
                primary.message, restore_err.message
            ),
        },
    }
}

fn build_resident_step_stats(
    backend: &NativeFdmBackend,
    eval: &ResidentSingleLayerBbEval,
    accepted_step: u64,
    accepted_step_size: f64,
    wall_time_ns: u64,
    line_search_backtracks: u32,
    energy_evaluations: u32,
    scalar_d2h_bytes: u64,
    scalar_host_syncs: u64,
) -> Result<StepStats, RunError> {
    let (e_dmi, e_rotated_dmi) = backend.split_dmi_energy_components(eval.e_dmi_aggregate);
    let mut stats = StepStats {
        step: accepted_step,
        time: 0.0,
        dt: 0.0,
        pseudo_time_s: None,
        e_ex: eval.e_ex,
        e_demag: eval.e_demag,
        e_ext: eval.e_ext,
        e_ani: eval.e_ani_uniaxial + eval.e_ani_cubic,
        e_dmi,
        e_rotated_dmi,
        e_total: eval.e_total,
        mx: eval.mx,
        my: eval.my,
        mz: eval.mz,
        max_dm_dt: 0.0,
        max_rhs_norm_per_s: 0.0,
        max_h_eff: eval.max_h_eff,
        max_h_demag: eval.max_h_demag,
        max_torque_Apm: eval.max_torque_apm,
        max_torque_T: eval.max_torque_apm * crate::MU0,
        wall_time_ns,
        rejected_attempts: line_search_backtracks,
        relaxation_energy_rejected_attempts: u64::from(line_search_backtracks),
        hot_loop_d2h_bytes: scalar_d2h_bytes,
        hot_loop_host_sync_count: scalar_host_syncs,
        hot_loop_control_scalar_d2h_bytes: scalar_d2h_bytes,
        hot_loop_control_scalar_host_sync_count: scalar_host_syncs,
        ..StepStats::default()
    };
    stats.mark_unmeasured_scalars(&["solver_dt", "max_dm_dt"]);
    if backend.has_elastodynamics() {
        backend.set_coupled_energy_stats(&mut stats)?;
    }
    ensure_single_object_scalars(&mut stats, "free");
    let evaluation_counts = snapshot_trial_evaluation_counts(energy_evaluations);
    let scalar_metrics = stats
        .per_object_scalars
        .entry("free".to_string())
        .or_default();
    scalar_metrics.insert("accepted_step_m_per_A".to_string(), accepted_step_size);
    scalar_metrics.insert(
        "line_search_backtracks".to_string(),
        f64::from(line_search_backtracks),
    );
    scalar_metrics.insert(
        "energy_evaluations".to_string(),
        f64::from(evaluation_counts.energy),
    );
    scalar_metrics.insert(
        "field_evaluations".to_string(),
        f64::from(evaluation_counts.field),
    );
    scalar_metrics.insert(
        "rhs_evaluations".to_string(),
        f64::from(evaluation_counts.rhs),
    );
    scalar_metrics.insert("accepted_steps".to_string(), accepted_step as f64);
    Ok(stats)
}

fn resident_bb_initial_step(precision: ExecutionPrecision, step: f64, max_grad: f64) -> f64 {
    // A tiny component can change even when all order-one components round back.
    if precision == ExecutionPrecision::Single
        && max_grad > 0.0
        && step * max_grad < f32::EPSILON as f64
    {
        (5.0e-7 / max_grad).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE)
    } else {
        step
    }
}

fn resident_bb_trial_accepted(
    previous_j: f64,
    trial_j: f64,
    chord_j: f64,
    s_dot_y: f64,
    tolerance_j: f64,
) -> bool {
    if !projected_gradient_armijo_accepts_with_tolerance(
        previous_j, trial_j, chord_j, tolerance_j,
    ) {
        return false;
    }
    // Within FP32 roundoff the energy ordering is unreliable. Integrate the
    // tangent slope along the stored step using the existing BB secant.
    if tolerance_j > 0.0 && (trial_j - previous_j).abs() <= tolerance_j {
        return s_dot_y.is_finite() && chord_j + 0.5 * s_dot_y <= ARMIJO_COEFFICIENT * chord_j;
    }
    true
}

fn execute_resident_projected_gradient_bb(
    backend: &mut NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    control: &RelaxationControlIR,
    mut current_stats: StepStats,
    mut live: Option<&mut LiveStepConsumer<'_>>,
    outputs: &mut DirectMinimizerOutputs<'_>,
    energy_plateau: &mut RelaxationEnergyPlateauWindow,
    mut last_preview_revision: Option<u64>,
    mut live_observations: Option<&mut FdmLiveObservationScheduler>,
    track_vortex: bool,
) -> Result<CudaDirectMinimizerOutcome, RunError> {
    let mut latest_stats = Some(current_stats.clone());
    let mut cancelled = false;
    let mut torque_confirmed = false;
    let mut numerical_stagnation = false;
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();

    let mut packed = [0.0_f64; SINGLE_LAYER_BB_SCALAR_COUNT];
    let mut current_eval = evaluate_resident_bb(backend, &mut packed)?;
    backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_CAPTURE, 0.0, &mut packed)?;

    let mut step_size = DEFAULT_STEP_SIZE;
    let mut use_bb1 = true;
    let mut reset_consecutive = 0u64;
    let mut accepted_steps = 0u64;
    let step_budget = direct_minimizer_step_budget(control);

    while accepted_steps < step_budget {
        if let Some(live) = live.as_mut() {
            let display_selection = live.display_selection.map(|get| get());
            let preview_due = display_selection
                .as_ref()
                .is_some_and(|selection| {
                    display_refresh_due(last_preview_revision, selection, current_stats.step)
                });
            let preview_targets_global_scalar = display_selection
                .as_ref()
                .is_some_and(display_is_global_scalar);
            let heavy_payload_due = current_stats.step > 0
                && live.field_cadence.heavy_payload_due_at(current_stats.step, None);
            let full_fields_due =
                heavy_payload_due && live.field_cadence.publishes_full_catalog();
            if display_selection.is_some() || heavy_payload_due {
                let mut observation_publication = display_selection.as_ref().and_then(|selection| {
                    live_observations.as_mut().map(|scheduler| {
                        scheduler.observe(
                            backend,
                            selection,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                        )
                    })
                });
                let (preview_field, scheduler_cached_preview_fields) =
                    if let Some(publication) = observation_publication.as_mut() {
                        publication.apply_to_stats(&mut current_stats);
                        (
                            publication.preview_field.take(),
                            publication.cached_preview_fields.take(),
                        )
                    } else {
                        (None, None)
                    };
                let config_revision = display_selection
                    .as_ref()
                    .map(|selection| selection.revision)
                    .unwrap_or(0);
                let cached_preview_fields = if full_fields_due {
                    let capture_started = Instant::now();
                    match super::execute::capture_full_active_cuda_fields(
                        backend,
                        plan,
                        live.grid,
                        current_stats.step,
                        current_stats.time,
                        config_revision,
                        None,
                    ) {
                        Ok(mut fields) => {
                            super::execute::mark_full_fields_materialized(
                                &mut current_stats,
                                &fields,
                            );
                            if let Some(mut scheduler_fields) = scheduler_cached_preview_fields {
                                scheduler_fields.retain(|scheduled| {
                                    !fields
                                        .iter()
                                        .any(|full| full.quantity == scheduled.quantity)
                                });
                                fields.extend(scheduler_fields);
                            }
                            current_stats.cached_preview_wall_time_ns = current_stats
                                .cached_preview_wall_time_ns
                                .saturating_add(elapsed_ns(capture_started));
                            Some(fields)
                        }
                        Err(error) => {
                            let source_step = current_stats.step;
                            super::execute::mark_full_fields_materialization_error(
                                &mut current_stats,
                                plan,
                                source_step,
                                config_revision,
                                &error.message,
                            );
                            current_stats.cached_preview_wall_time_ns = current_stats
                                .cached_preview_wall_time_ns
                                .saturating_add(elapsed_ns(capture_started));
                            None
                        }
                    }
                } else {
                    scheduler_cached_preview_fields
                };
                let magnetization = if heavy_payload_due {
                    Some(flatten_vectors(&backend.copy_m(cell_count)?))
                } else {
                    None
                };
                let action = (live.on_step)(StepUpdate {
                    coupled_checkpoint: None,
                    stats: current_stats.clone(),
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
                    scalar_row_due: preview_due && preview_targets_global_scalar,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier: None,
                });
                if preview_due {
                    last_preview_revision = display_selection
                        .as_ref()
                        .map(|selection| selection.revision);
                }
                if action == StepAction::Stop {
                    cancelled = true;
                    break;
                }
            }
        }
        if cancelled {
            break;
        }

        let weighted_gradient_norm_sq = current_eval.weighted_g_norm_sq;
        if direct_minimizer_gradient_invalid(weighted_gradient_norm_sq) {
            return Err(RunError {
                message: "FDM CUDA direct-minimizer gradient metric is invalid".to_string(),
            });
        }
        let current_torque_apm = current_eval.max_torque_apm;
        if let Some(stop) = observe_accepted_stop(
            &mut torque_confirmation,
            control,
            energy_plateau.range(),
            current_torque_apm,
            accepted_steps,
        ) {
            torque_confirmed = stop == DirectMinimizerStop::Torque;
            break;
        }
        if direct_minimizer_gradient_degenerate(weighted_gradient_norm_sq) {
            if control.stop.torque_tolerance_apm.is_some_and(|threshold| {
                current_torque_apm.is_finite() && current_torque_apm <= threshold
            }) {
                torque_confirmed = confirm_resident_torque(
                    backend,
                    &mut packed,
                    control,
                    &mut torque_confirmation,
                    &mut current_eval,
                )?;
                numerical_stagnation = !torque_confirmed;
                break;
            }
            numerical_stagnation = true;
            break;
        }

        let step_started = Instant::now();
        let direction_dot_gradient_j_per_step = -weighted_gradient_norm_sq;
        let initial_trial_step_size =
            resident_bb_initial_step(plan.precision, step_size, current_eval.max_grad_apm);
        let energy_tolerance_j =
            direct_minimizer_energy_tolerance_j(plan.precision, current_eval.objective_j);
        let mut trial_lambda = initial_trial_step_size;
        let mut backtracks = 0u32;
        let mut trial_evaluations = 0u32;
        let mut last_trial_energy_j = f64::NAN;
        let mut last_trial_step_size = initial_trial_step_size;
        let mut step_scalar_bytes = 0u64;
        let mut step_scalar_syncs = 0u64;
        let mut fp32_step_bumped = false;
        let mut unrepresentable = false;
        let mut accepted_trial: Option<ResidentSingleLayerBbEval> = None;
        let mut last_changed_count: f64;
        let mut last_chord_j = f64::NAN;

        loop {
            if let Err(primary) =
                backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_TRIAL, trial_lambda, &mut packed)
            {
                return Err(restore_resident_state_on_error(
                    primary,
                    backend,
                    &mut packed,
                ));
            }
            step_scalar_bytes = step_scalar_bytes.saturating_add(TRIAL_SCALAR_D2H_BYTES);
            step_scalar_syncs = step_scalar_syncs.saturating_add(1);

            let changed_count = packed[20];
            last_changed_count = changed_count;
            let invalid_count = packed[21];
            if invalid_count != 0.0 {
                if direct_minimizer_backtrack_exhausted(
                    DirectMinimizerAlgorithm::ProjectedGradientBb,
                    backtracks,
                ) {
                    break;
                }
                trial_lambda = backtracked_step_size(trial_lambda);
                backtracks = backtracks.saturating_add(1);
                continue;
            }
            if changed_count == 0.0 {
                if plan.precision == ExecutionPrecision::Single
                    && backtracks == 0
                    && !fp32_step_bumped
                    && current_eval.max_grad_apm > 0.0
                {
                    let min_f32_lambda =
                        (5.0e-7 / current_eval.max_grad_apm).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE);
                    if min_f32_lambda > trial_lambda {
                        trial_lambda = min_f32_lambda;
                        fp32_step_bumped = true;
                        continue;
                    }
                }
                unrepresentable = true;
                break;
            }

            let trial_eval = match evaluate_resident_bb(backend, &mut packed) {
                Ok(eval) => eval,
                Err(primary) => {
                    return Err(restore_resident_state_on_error(
                        primary,
                        backend,
                        &mut packed,
                    ));
                }
            };
            step_scalar_bytes = step_scalar_bytes.saturating_add(EVAL_SCALAR_D2H_BYTES);
            step_scalar_syncs = step_scalar_syncs.saturating_add(1);
            trial_evaluations = trial_evaluations.saturating_add(1);
            last_trial_energy_j = trial_eval.objective_j;
            last_trial_step_size = trial_lambda;

            if trial_eval.changed_count == 0.0 {
                unrepresentable = true;
                break;
            }

            last_chord_j = trial_eval.chord_increment_j;
            if direction_dot_gradient_j_per_step.is_finite()
                && direction_dot_gradient_j_per_step < 0.0
                && resident_bb_trial_accepted(
                    current_eval.objective_j,
                    trial_eval.objective_j,
                    trial_eval.chord_increment_j,
                    trial_eval.s_dot_y,
                    energy_tolerance_j,
                )
            {
                accepted_trial = Some(trial_eval);
                break;
            }
            if direct_minimizer_backtrack_exhausted(
                DirectMinimizerAlgorithm::ProjectedGradientBb,
                backtracks,
            ) {
                break;
            }
            trial_lambda = backtracked_step_size(trial_lambda);
            backtracks = backtracks.saturating_add(1);
        }

        let Some(trial_eval) = accepted_trial else {
            current_eval = restore_resident_state(backend, &mut packed)?;
            let torque_below_threshold = control.stop.torque_tolerance_apm.is_some_and(|threshold| {
                current_eval.max_torque_apm.is_finite()
                    && current_eval.max_torque_apm <= threshold
            });
            // At the energy precision floor the restored accepted state may
            // already satisfy the torque tolerance: confirm it instead of
            // failing Armijo. The energy criterion is independent and must not
            // veto torque.
            if torque_below_threshold {
                torque_confirmed = confirm_resident_torque(
                    backend,
                    &mut packed,
                    control,
                    &mut torque_confirmation,
                    &mut current_eval,
                )?;
                numerical_stagnation = !torque_confirmed;
                break;
            }
            if unrepresentable {
                numerical_stagnation = true;
                break;
            }
            let (active_cell_count, cell_volume_m3, ms_min_apm, ms_max_apm) =
                plan_domain_diagnostics(plan, cell_count);
            return Err(RunError {
                message: format!(
                    "{}; changed_cells={last_changed_count}; chord_increment={last_chord_j:.15e} J; previous magnetization was restored",
                    format_line_search_failure_message(
                        "projected-gradient BB",
                        PROJECTED_GRADIENT_MAX_BACKTRACK,
                        DirectMinimizerLineSearchFailure {
                            previous_energy_j: current_eval.objective_j,
                            last_trial_energy_j,
                            initial_step_size_m_per_a: initial_trial_step_size,
                            last_trial_step_size_m_per_a: last_trial_step_size,
                            direction_dot_gradient_j_per_step,
                            energy_tolerance_j,
                            evaluations: trial_evaluations,
                            gradient_max_apm: current_eval.max_grad_apm,
                            active_gradient_max_apm: current_eval.max_grad_apm,
                            active_cell_count,
                            cell_volume_m3,
                            ms_min_apm,
                            ms_max_apm,
                        },
                    )
                ),
            });
        };

        let step_size_update = projected_gradient_step_size_from_products(
            trial_eval.s_dot_s,
            trial_eval.s_dot_y,
            trial_eval.y_dot_y,
            use_bb1,
            reset_consecutive,
        );
        step_size = step_size_update.step_size;
        use_bb1 = step_size_update.use_bb1;
        reset_consecutive = step_size_update.reset_consecutive;

        backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_CAPTURE, 0.0, &mut packed)?;
        current_eval = trial_eval;
        accepted_steps = accepted_steps.saturating_add(1);

        let mut accepted_stats = build_resident_step_stats(
            backend,
            &current_eval,
            accepted_steps,
            trial_lambda,
            elapsed_ns(step_started),
            backtracks,
            backtracks.saturating_add(1),
            step_scalar_bytes,
            step_scalar_syncs,
        )?;
        if track_vortex {
            accepted_stats.vortex_core = backend.snapshot_mtj_observables_v1(false, true)?.1;
        }

        outputs.record_accepted_state(backend, plan, cell_count, &accepted_stats)?;
        latest_stats = Some(accepted_stats.clone());
        current_stats = accepted_stats;

        let energy_plateau_range = energy_plateau.record(current_eval.objective_j);
        if let Some(stop) = observe_accepted_stop(
            &mut torque_confirmation,
            control,
            energy_plateau_range,
            current_eval.max_torque_apm,
            accepted_steps,
        ) {
            torque_confirmed = stop == DirectMinimizerStop::Torque;
            break;
        }
    }

    Ok(CudaDirectMinimizerOutcome {
        latest_stats,
        cancelled,
        torque_confirmed,
        numerical_stagnation,
    })
}

fn execute_resident_nonlinear_cg(
    backend: &mut NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    control: &RelaxationControlIR,
    mut current_stats: StepStats,
    mut live: Option<&mut LiveStepConsumer<'_>>,
    outputs: &mut DirectMinimizerOutputs<'_>,
    energy_plateau: &mut RelaxationEnergyPlateauWindow,
    mut last_preview_revision: Option<u64>,
    mut live_observations: Option<&mut FdmLiveObservationScheduler>,
) -> Result<CudaDirectMinimizerOutcome, RunError> {
    let mut latest_stats = Some(current_stats.clone());
    let mut cancelled = false;
    let mut torque_confirmed = false;
    let mut numerical_stagnation = false;
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();

    let mut packed = [0.0_f64; SINGLE_LAYER_BB_SCALAR_COUNT];
    let mut current_eval = evaluate_resident_bb(backend, &mut packed)?;
    backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_CAPTURE, 0.0, &mut packed)?;
    backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_NCG_RESET, 0.0, &mut packed)?;
    let mut dir_norm_sq = packed[0];
    let mut direction_dot_gradient_j_per_step = packed[1];

    let mut accepted_steps = 0u64;
    let step_budget = direct_minimizer_step_budget(control);

    while accepted_steps < step_budget {
        if let Some(live) = live.as_mut() {
            let display_selection = live.display_selection.map(|get| get());
            let preview_due = display_selection
                .as_ref()
                .is_some_and(|selection| {
                    display_refresh_due(last_preview_revision, selection, current_stats.step)
                });
            let preview_targets_global_scalar = display_selection
                .as_ref()
                .is_some_and(display_is_global_scalar);
            let heavy_payload_due = current_stats.step > 0
                && live.field_cadence.heavy_payload_due_at(current_stats.step, None);
            let full_fields_due =
                heavy_payload_due && live.field_cadence.publishes_full_catalog();
            if display_selection.is_some() || heavy_payload_due {
                let mut observation_publication = display_selection.as_ref().and_then(|selection| {
                    live_observations.as_mut().map(|scheduler| {
                        scheduler.observe(
                            backend,
                            selection,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                        )
                    })
                });
                let (preview_field, scheduler_cached_preview_fields) =
                    if let Some(publication) = observation_publication.as_mut() {
                        publication.apply_to_stats(&mut current_stats);
                        (
                            publication.preview_field.take(),
                            publication.cached_preview_fields.take(),
                        )
                    } else {
                        (None, None)
                    };
                let config_revision = display_selection
                    .as_ref()
                    .map(|selection| selection.revision)
                    .unwrap_or(0);
                let cached_preview_fields = if full_fields_due {
                    let capture_started = Instant::now();
                    match super::execute::capture_full_active_cuda_fields(
                        backend,
                        plan,
                        live.grid,
                        current_stats.step,
                        current_stats.time,
                        config_revision,
                        None,
                    ) {
                        Ok(mut fields) => {
                            super::execute::mark_full_fields_materialized(
                                &mut current_stats,
                                &fields,
                            );
                            if let Some(mut scheduler_fields) = scheduler_cached_preview_fields {
                                scheduler_fields.retain(|scheduled| {
                                    !fields
                                        .iter()
                                        .any(|full| full.quantity == scheduled.quantity)
                                });
                                fields.extend(scheduler_fields);
                            }
                            current_stats.cached_preview_wall_time_ns = current_stats
                                .cached_preview_wall_time_ns
                                .saturating_add(elapsed_ns(capture_started));
                            Some(fields)
                        }
                        Err(error) => {
                            let source_step = current_stats.step;
                            super::execute::mark_full_fields_materialization_error(
                                &mut current_stats,
                                plan,
                                source_step,
                                config_revision,
                                &error.message,
                            );
                            current_stats.cached_preview_wall_time_ns = current_stats
                                .cached_preview_wall_time_ns
                                .saturating_add(elapsed_ns(capture_started));
                            None
                        }
                    }
                } else {
                    scheduler_cached_preview_fields
                };
                let magnetization = if heavy_payload_due {
                    Some(flatten_vectors(&backend.copy_m(cell_count)?))
                } else {
                    None
                };
                let action = (live.on_step)(StepUpdate {
                    coupled_checkpoint: None,
                    stats: current_stats.clone(),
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
                    scalar_row_due: preview_due && preview_targets_global_scalar,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier: None,
                });
                if preview_due {
                    last_preview_revision = display_selection
                        .as_ref()
                        .map(|selection| selection.revision);
                }
                if action == StepAction::Stop {
                    cancelled = true;
                    break;
                }
            }
        }
        if cancelled {
            break;
        }

        let weighted_gradient_norm_sq = current_eval.weighted_g_norm_sq;
        if direct_minimizer_gradient_invalid(weighted_gradient_norm_sq) {
            return Err(RunError {
                message: "FDM CUDA direct-minimizer gradient metric is invalid".to_string(),
            });
        }
        let current_torque_apm = current_eval.max_torque_apm;
        if let Some(stop) = observe_accepted_stop(
            &mut torque_confirmation,
            control,
            energy_plateau.range(),
            current_torque_apm,
            accepted_steps,
        ) {
            torque_confirmed = stop == DirectMinimizerStop::Torque;
            break;
        }
        if direct_minimizer_gradient_degenerate(weighted_gradient_norm_sq) {
            if control.stop.torque_tolerance_apm.is_some_and(|threshold| {
                current_torque_apm.is_finite() && current_torque_apm <= threshold
            }) {
                torque_confirmed = confirm_resident_torque(
                    backend,
                    &mut packed,
                    control,
                    &mut torque_confirmation,
                    &mut current_eval,
                )?;
                numerical_stagnation = !torque_confirmed;
                break;
            }
            numerical_stagnation = true;
            break;
        }

        let step_started = Instant::now();
        if !direction_dot_gradient_j_per_step.is_finite() || direction_dot_gradient_j_per_step >= 0.0 {
            backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_NCG_RESET, 0.0, &mut packed)?;
            dir_norm_sq = packed[0];
            direction_dot_gradient_j_per_step = packed[1];
        }
        let dir_norm = if dir_norm_sq.is_finite() && dir_norm_sq > 0.0 {
            dir_norm_sq.sqrt()
        } else {
            0.0
        };
        let initial_trial_step_size = if dir_norm > 0.0 {
            DEFAULT_STEP_SIZE.min(1.0 / dir_norm)
        } else {
            DEFAULT_STEP_SIZE
        };
        let energy_tolerance_j =
            direct_minimizer_energy_tolerance_j(plan.precision, current_eval.objective_j);
        let mut trial_lambda = initial_trial_step_size;
        let mut backtracks = 0u32;
        let mut trial_evaluations = 0u32;
        let mut last_trial_energy_j = f64::NAN;
        let mut last_trial_step_size = initial_trial_step_size;
        let mut step_scalar_bytes = 0u64;
        let mut step_scalar_syncs = 0u64;
        let mut fp32_step_bumped = false;
        let mut unrepresentable = false;
        let mut accepted_trial: Option<ResidentSingleLayerBbEval> = None;
        let mut best_soft_trial: Option<(f64, u32, f64)> = None;

        loop {
            if let Err(primary) = backend.single_layer_bb_op(
                SINGLE_LAYER_BB_OP_NCG_TRIAL,
                trial_lambda,
                &mut packed,
            ) {
                return Err(restore_resident_state_on_error(
                    primary,
                    backend,
                    &mut packed,
                ));
            }
            step_scalar_bytes = step_scalar_bytes.saturating_add(TRIAL_SCALAR_D2H_BYTES);
            step_scalar_syncs = step_scalar_syncs.saturating_add(1);

            let changed_count = packed[20];
            let invalid_count = packed[21];
            if invalid_count != 0.0 {
                if direct_minimizer_backtrack_exhausted(
                    DirectMinimizerAlgorithm::NonlinearCg,
                    backtracks,
                ) {
                    break;
                }
                trial_lambda = backtracked_step_size(trial_lambda);
                backtracks = backtracks.saturating_add(1);
                continue;
            }
            if changed_count == 0.0 {
                if plan.precision == ExecutionPrecision::Single
                    && backtracks == 0
                    && !fp32_step_bumped
                    && current_eval.max_grad_apm > 0.0
                {
                    let min_f32_lambda =
                        (5.0e-7 / current_eval.max_grad_apm).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE);
                    if min_f32_lambda > trial_lambda {
                        trial_lambda = min_f32_lambda;
                        fp32_step_bumped = true;
                        continue;
                    }
                }
                unrepresentable = true;
                break;
            }

            let trial_eval = match evaluate_resident_bb(backend, &mut packed) {
                Ok(eval) => eval,
                Err(primary) => {
                    return Err(restore_resident_state_on_error(
                        primary,
                        backend,
                        &mut packed,
                    ));
                }
            };
            step_scalar_bytes = step_scalar_bytes.saturating_add(EVAL_SCALAR_D2H_BYTES);
            step_scalar_syncs = step_scalar_syncs.saturating_add(1);
            trial_evaluations = trial_evaluations.saturating_add(1);
            last_trial_energy_j = trial_eval.objective_j;
            last_trial_step_size = trial_lambda;

            if trial_eval.changed_count == 0.0 {
                unrepresentable = true;
                break;
            }

            if direction_dot_gradient_j_per_step.is_finite()
                && direction_dot_gradient_j_per_step < 0.0
            {
                let strict_accepts = nonlinear_cg_armijo_accepts_with_tolerance(
                    current_eval.objective_j,
                    trial_eval.objective_j,
                    trial_eval.chord_increment_j,
                    0.0,
                );
                let soft_accepts = energy_tolerance_j > 0.0
                    && nonlinear_cg_armijo_accepts_with_tolerance(
                        current_eval.objective_j,
                        trial_eval.objective_j,
                        trial_eval.chord_increment_j,
                        energy_tolerance_j,
                    );
                if strict_accepts || (soft_accepts && trial_eval.objective_j == current_eval.objective_j) {
                    accepted_trial = Some(trial_eval);
                    break;
                }
                if soft_accepts
                    && best_soft_trial
                        .is_none_or(|(_, _, best_energy)| trial_eval.objective_j < best_energy)
                {
                    best_soft_trial = Some((trial_lambda, backtracks, trial_eval.objective_j));
                }
            }
            if direct_minimizer_backtrack_exhausted(
                DirectMinimizerAlgorithm::NonlinearCg,
                backtracks,
            ) {
                break;
            }
            trial_lambda = backtracked_step_size(trial_lambda);
            backtracks = backtracks.saturating_add(1);
        }

        if accepted_trial.is_none() {
            if let Some((soft_lambda, soft_backtracks, _)) = best_soft_trial {
                if let Err(primary) = backend.single_layer_bb_op(
                    SINGLE_LAYER_BB_OP_NCG_TRIAL,
                    soft_lambda,
                    &mut packed,
                ) {
                    return Err(restore_resident_state_on_error(
                        primary,
                        backend,
                        &mut packed,
                    ));
                }
                step_scalar_bytes = step_scalar_bytes.saturating_add(TRIAL_SCALAR_D2H_BYTES);
                step_scalar_syncs = step_scalar_syncs.saturating_add(1);
                let soft_eval = match evaluate_resident_bb(backend, &mut packed) {
                    Ok(eval) => eval,
                    Err(primary) => {
                        return Err(restore_resident_state_on_error(
                            primary,
                            backend,
                            &mut packed,
                        ));
                    }
                };
                step_scalar_bytes = step_scalar_bytes.saturating_add(EVAL_SCALAR_D2H_BYTES);
                step_scalar_syncs = step_scalar_syncs.saturating_add(1);
                trial_evaluations = trial_evaluations.saturating_add(1);
                trial_lambda = soft_lambda;
                backtracks = soft_backtracks;
                accepted_trial = Some(soft_eval);
            }
        }

        let Some(trial_eval) = accepted_trial else {
            current_eval = restore_resident_state(backend, &mut packed)?;
            let torque_below_threshold = control.stop.torque_tolerance_apm.is_some_and(|threshold| {
                current_eval.max_torque_apm.is_finite()
                    && current_eval.max_torque_apm <= threshold
            });
            // At the energy precision floor the restored accepted state may
            // already satisfy the torque tolerance: confirm it instead of
            // failing Armijo. The energy criterion is independent and must not
            // veto torque.
            if torque_below_threshold {
                torque_confirmed = confirm_resident_torque(
                    backend,
                    &mut packed,
                    control,
                    &mut torque_confirmation,
                    &mut current_eval,
                )?;
                numerical_stagnation = !torque_confirmed;
                break;
            }
            if unrepresentable {
                numerical_stagnation = true;
                break;
            }
            let (active_cell_count, cell_volume_m3, ms_min_apm, ms_max_apm) =
                plan_domain_diagnostics(plan, cell_count);
            return Err(RunError {
                message: format!(
                    "{}; previous magnetization was restored",
                    format_line_search_failure_message(
                        "nonlinear-CG",
                        NONLINEAR_CG_MAX_BACKTRACK,
                        DirectMinimizerLineSearchFailure {
                            previous_energy_j: current_eval.objective_j,
                            last_trial_energy_j,
                            initial_step_size_m_per_a: initial_trial_step_size,
                            last_trial_step_size_m_per_a: last_trial_step_size,
                            direction_dot_gradient_j_per_step,
                            energy_tolerance_j,
                            evaluations: trial_evaluations,
                            gradient_max_apm: current_eval.max_grad_apm,
                            active_gradient_max_apm: current_eval.max_grad_apm,
                            active_cell_count,
                            cell_volume_m3,
                            ms_min_apm,
                            ms_max_apm,
                        },
                    )
                ),
            });
        };

        let next_step = accepted_steps.saturating_add(1);
        let force_restart = if next_step % NONLINEAR_CG_RESTART_INTERVAL == 0 {
            1.0
        } else {
            0.0
        };
        backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_NCG_UPDATE, force_restart, &mut packed)?;
        dir_norm_sq = packed[0];
        direction_dot_gradient_j_per_step = packed[1];

        backend.single_layer_bb_op(SINGLE_LAYER_BB_OP_CAPTURE, 0.0, &mut packed)?;
        current_eval = trial_eval;
        accepted_steps = next_step;

        let accepted_stats = build_resident_step_stats(
            backend,
            &current_eval,
            accepted_steps,
            trial_lambda,
            elapsed_ns(step_started),
            backtracks,
            backtracks.saturating_add(1),
            step_scalar_bytes,
            step_scalar_syncs,
        )?;

        outputs.record_accepted_state(backend, plan, cell_count, &accepted_stats)?;
        latest_stats = Some(accepted_stats.clone());
        current_stats = accepted_stats;

        let energy_plateau_range = energy_plateau.record(current_eval.objective_j);
        if let Some(stop) = observe_accepted_stop(
            &mut torque_confirmation,
            control,
            energy_plateau_range,
            current_eval.max_torque_apm,
            accepted_steps,
        ) {
            torque_confirmed = stop == DirectMinimizerStop::Torque;
            break;
        }
    }

    Ok(CudaDirectMinimizerOutcome {
        latest_stats,
        cancelled,
        torque_confirmed,
        numerical_stagnation,
    })
}

pub(crate) fn execute_direct_minimizer(
    backend: &mut NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    direct_minimizer: DirectMinimizerControl<'_>,
    mut current_stats: StepStats,
    mut live: Option<&mut LiveStepConsumer<'_>>,
    outputs: &mut DirectMinimizerOutputs<'_>,
    energy_plateau: &mut RelaxationEnergyPlateauWindow,
    mut last_preview_revision: Option<u64>,
    mut live_observations: Option<&mut FdmLiveObservationScheduler>,
    track_vortex: bool,
) -> Result<CudaDirectMinimizerOutcome, RunError> {
    if direct_minimizer.algorithm == DirectMinimizerAlgorithm::ProjectedGradientBb {
        return execute_resident_projected_gradient_bb(
            backend,
            plan,
            cell_count,
            direct_minimizer.control,
            current_stats,
            live,
            outputs,
            energy_plateau,
            last_preview_revision,
            live_observations,
            track_vortex,
        );
    }
    if direct_minimizer.algorithm == DirectMinimizerAlgorithm::NonlinearCg {
        return execute_resident_nonlinear_cg(
            backend,
            plan,
            cell_count,
            direct_minimizer.control,
            current_stats,
            live,
            outputs,
            energy_plateau,
            last_preview_revision,
            live_observations,
        );
    }

    let control = direct_minimizer.control;
    let mut latest_stats = Some(current_stats.clone());
    let mut cancelled = false;
    let mut torque_confirmed = false;
    let mut numerical_stagnation = false;
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let active_mask = plan.active_mask.as_deref();
    let mut state = DirectMinimizerState::new(
        backend.copy_m(cell_count)?,
        backend.copy_h_eff(cell_count)?,
        current_stats.e_total,
    );
    mask_vectors_to_active_domain(&mut state.magnetization, active_mask);
    mask_vectors_to_active_domain(&mut state.h_eff, active_mask);
    mask_vectors_to_active_domain(&mut state.gradient, active_mask);
    mask_vectors_to_active_domain(&mut state.search_direction, active_mask);
    let ms_apm = plan
        .material
        .ms_field
        .clone()
        .unwrap_or_else(|| vec![plan.material.saturation_magnetisation; cell_count]);
    let cell_volume_m3 = plan.cell_size.iter().product::<f64>();
    let volumes_m3 = (0..cell_count)
        .map(|index| {
            if plan
                .active_mask
                .as_ref()
                .is_none_or(|mask| mask.get(index).copied().unwrap_or(false))
            {
                cell_volume_m3
            } else {
                0.0
            }
        })
        .collect::<Vec<_>>();

    while direct_minimizer_within_runtime_budget(&state, control) {
        if let Some(live) = live.as_mut() {
            let display_selection = live.display_selection.map(|get| get());
            let preview_due = display_selection
                .as_ref()
                .is_some_and(|selection| {
                    display_refresh_due(last_preview_revision, selection, current_stats.step)
                });
            let preview_targets_global_scalar = display_selection
                .as_ref()
                .is_some_and(display_is_global_scalar);
            let heavy_payload_due = current_stats.step > 0
                && live.field_cadence.heavy_payload_due_at(current_stats.step, None);
            let full_fields_due =
                heavy_payload_due && live.field_cadence.publishes_full_catalog();
            if display_selection.is_some() || heavy_payload_due {
                let mut observation_publication = display_selection.as_ref().and_then(|selection| {
                    live_observations.as_mut().map(|scheduler| {
                        scheduler.observe(
                            backend,
                            selection,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                        )
                    })
                });
                let (preview_field, scheduler_cached_preview_fields) =
                    if let Some(publication) = observation_publication.as_mut() {
                        publication.apply_to_stats(&mut current_stats);
                        (
                            publication.preview_field.take(),
                            publication.cached_preview_fields.take(),
                        )
                    } else {
                        (None, None)
                    };
                let config_revision = display_selection
                    .as_ref()
                    .map(|selection| selection.revision)
                    .unwrap_or(0);
                let cached_preview_fields = if full_fields_due {
                    let capture_started = Instant::now();
                    match super::execute::capture_full_active_cuda_fields(
                        backend,
                        plan,
                        live.grid,
                        current_stats.step,
                        current_stats.time,
                        config_revision,
                        Some(&state.magnetization),
                    ) {
                        Ok(mut fields) => {
                            super::execute::mark_full_fields_materialized(
                                &mut current_stats,
                                &fields,
                            );
                            if let Some(mut scheduler_fields) = scheduler_cached_preview_fields {
                                scheduler_fields.retain(|scheduled| {
                                    !fields
                                        .iter()
                                        .any(|full| full.quantity == scheduled.quantity)
                                });
                                fields.extend(scheduler_fields);
                            }
                            current_stats.cached_preview_wall_time_ns = current_stats
                                .cached_preview_wall_time_ns
                                .saturating_add(elapsed_ns(capture_started));
                            Some(fields)
                        }
                        Err(error) => {
                            let source_step = current_stats.step;
                            super::execute::mark_full_fields_materialization_error(
                                &mut current_stats,
                                plan,
                                source_step,
                                config_revision,
                                &error.message,
                            );
                            current_stats.cached_preview_wall_time_ns = current_stats
                                .cached_preview_wall_time_ns
                                .saturating_add(elapsed_ns(capture_started));
                            None
                        }
                    }
                } else {
                    scheduler_cached_preview_fields
                };
                let magnetization = if heavy_payload_due {
                    Some(flatten_vectors(&state.magnetization))
                } else {
                    None
                };
                let action = (live.on_step)(StepUpdate {
                    coupled_checkpoint: None,
                    stats: current_stats.clone(),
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
                    scalar_row_due: preview_due && preview_targets_global_scalar,
                    terminal_field_snapshot: false,
                    finished: false,
                    magnetization_carrier: None,
                });
                if preview_due {
                    last_preview_revision = display_selection
                        .as_ref()
                        .map(|selection| selection.revision);
                }
                if action == StepAction::Stop {
                    cancelled = true;
                    break;
                }
            }
        }
        if cancelled {
            break;
        }

        let weighted_gradient_norm_sq =
            energy_metric_dot(&state.gradient, &state.gradient, &ms_apm, &volumes_m3);
        if direct_minimizer_gradient_invalid(weighted_gradient_norm_sq) {
            return Err(RunError {
                message: "FDM CUDA direct-minimizer gradient metric is invalid".to_string(),
            });
        }
        let current_torque_apm = crate::relaxation::vector_math::max_torque_from_field(
            &state.magnetization,
            &state.h_eff,
        );
        if let Some(stop) = observe_accepted_stop(
            &mut torque_confirmation,
            control,
            energy_plateau.range(),
            current_torque_apm,
            state.accepted_steps,
        ) {
            torque_confirmed = stop == DirectMinimizerStop::Torque;
            break;
        }
        if direct_minimizer_gradient_degenerate(weighted_gradient_norm_sq) {
            if control.stop.torque_tolerance_apm.is_some_and(|threshold| {
                current_torque_apm.is_finite() && current_torque_apm <= threshold
            }) {
                for _ in 0..2 {
                    backend.refresh_observables()?;
                    let mut fresh_h_eff = backend.copy_h_eff(cell_count)?;
                    mask_vectors_to_active_domain(&mut fresh_h_eff, active_mask);
                    let fresh_torque_apm = crate::relaxation::vector_math::max_torque_from_field(
                        &state.magnetization,
                        &fresh_h_eff,
                    );
                    state.h_eff = fresh_h_eff;
                    if torque_confirmation.observe(control, None, fresh_torque_apm) {
                        torque_confirmed = true;
                        break;
                    }
                }
                if !torque_confirmed {
                    numerical_stagnation = true;
                }
                break;
            }
            numerical_stagnation = true;
            break;
        }

        let energy_tolerance_j =
            direct_minimizer_energy_tolerance_j(plan.precision, state.energy_j);
        let p_dot_g = nonlinear_cg_descent_direction_dot(
            &mut state.search_direction,
            &state.gradient,
            &ms_apm,
            &volumes_m3,
        );
        let mut trial_lambda = nonlinear_cg_initial_step_size(&state.search_direction);
        let initial_trial_step_size = trial_lambda;
        let mut trial_evaluations = 0u32;
        let mut last_trial_energy_j = f64::NAN;
        let mut last_trial_step_size = initial_trial_step_size;

        let Some(accepted_trial) = nonlinear_cg_line_search_with_tolerance(
            state.energy_j,
            p_dot_g,
            &state.magnetization,
            &state.h_eff,
            &state.search_direction,
            trial_lambda,
            energy_tolerance_j,
            &ms_apm,
            &volumes_m3,
            plan.active_mask.as_deref(),
            |trial| {
                let step_size =
                    initial_trial_step_size * 0.5_f64.powi(trial_evaluations as i32);
                trial_evaluations = trial_evaluations.saturating_add(1);
                backend.upload_magnetization(trial)?;
                // Trial magnetization is already on host; query native scalar
                // energies directly without triggering a full `copy_m` D2H.
                let stats = backend.snapshot_step_stats_scalars_only()?;
                last_trial_energy_j = stats.e_total;
                last_trial_step_size = step_size;
                Ok::<_, RunError>(DirectMinimizerTrialEvaluation {
                    energy_j: stats.e_total,
                    stats,
                })
            },
        )?
        else {
            let torque_below_threshold = control.stop.torque_tolerance_apm.is_some_and(|threshold| {
                current_torque_apm.is_finite() && current_torque_apm <= threshold
            });
            // Match resident CUDA PG-BB and CPU reference direct-minimizer
            // energy-precision-floor behavior: if the accepted state already
            // satisfies the torque threshold, restore it and confirm stationary
            // torque rather than failing Armijo at the floating-point floor.
            if torque_below_threshold {
                backend.upload_magnetization(&state.magnetization)?;
                for _ in 0..2 {
                    backend.refresh_observables()?;
                    let mut fresh_h_eff = backend.copy_h_eff(cell_count)?;
                    mask_vectors_to_active_domain(&mut fresh_h_eff, active_mask);
                    let fresh_torque_apm = crate::relaxation::vector_math::max_torque_from_field(
                        &state.magnetization,
                        &fresh_h_eff,
                    );
                    state.h_eff = fresh_h_eff;
                    if torque_confirmation.observe(control, None, fresh_torque_apm) {
                        torque_confirmed = true;
                        break;
                    }
                }
                if !torque_confirmed {
                    numerical_stagnation = true;
                }
                break;
            }
            let diagnostics =
                line_search_failure_diagnostics(&state, &ms_apm, &volumes_m3, cell_volume_m3);
            return Err(restore_previous_state_after_failed_line_search(
                backend,
                &state.magnetization,
                "nonlinear-CG",
                NONLINEAR_CG_MAX_BACKTRACK,
                DirectMinimizerLineSearchFailure {
                    previous_energy_j: state.energy_j,
                    last_trial_energy_j,
                    initial_step_size_m_per_a: initial_trial_step_size,
                    last_trial_step_size_m_per_a: last_trial_step_size,
                    direction_dot_gradient_j_per_step: p_dot_g,
                    energy_tolerance_j,
                    evaluations: trial_evaluations,
                    gradient_max_apm: diagnostics.0,
                    active_gradient_max_apm: diagnostics.1,
                    active_cell_count: diagnostics.2,
                    cell_volume_m3: diagnostics.3,
                    ms_min_apm: diagnostics.4,
                    ms_max_apm: diagnostics.5,
                },
            )?);
        };
        trial_lambda = accepted_trial.step_size;
        let line_search_backtracks = accepted_trial.backtracks;
        let energy_evaluations = accepted_trial.energy_evaluations;
        let trial_stats = accepted_trial.stats;
        let mut m_trial = accepted_trial.magnetization;
        mask_vectors_to_active_domain(&mut m_trial, active_mask);

        let mut h_eff_new = backend.copy_h_eff(cell_count)?;
        mask_vectors_to_active_domain(&mut h_eff_new, active_mask);
        let mut g_new = tangent_gradient_from_field(&m_trial, &h_eff_new);
        mask_vectors_to_active_domain(&mut g_new, active_mask);
        state.search_direction = nonlinear_cg_next_direction(
            &m_trial,
            &state.gradient,
            &g_new,
            &state.search_direction,
            &ms_apm,
            &volumes_m3,
            state.accepted_steps + 1,
        );
        state.h_eff = h_eff_new;
        state.gradient = g_new;
        state.step_size = trial_lambda;

        state.magnetization = m_trial;
        state.energy_j = trial_stats.e_total;
        state.accepted_steps += 1;

        let mut accepted_stats = trial_stats;
        let torque_apm = apply_direct_minimizer_step_metrics(
            &mut accepted_stats,
            state.accepted_steps,
            trial_lambda,
            &state.magnetization,
            &state.h_eff,
            plan.active_mask.as_deref(),
            plan.material.ms_field.as_deref(),
        );
        accepted_stats.per_object_scalars = single_object_scalars("free", &accepted_stats);
        let scalar_metrics = accepted_stats
            .per_object_scalars
            .entry("free".to_string())
            .or_default();
        let evaluation_counts = snapshot_trial_evaluation_counts(energy_evaluations);
        scalar_metrics.insert("accepted_step_m_per_A".to_string(), trial_lambda);
        scalar_metrics.insert(
            "line_search_backtracks".to_string(),
            f64::from(line_search_backtracks),
        );
        scalar_metrics.insert(
            "energy_evaluations".to_string(),
            f64::from(evaluation_counts.energy),
        );
        scalar_metrics.insert(
            "field_evaluations".to_string(),
            f64::from(evaluation_counts.field),
        );
        scalar_metrics.insert(
            "rhs_evaluations".to_string(),
            f64::from(evaluation_counts.rhs),
        );
        scalar_metrics.insert("accepted_steps".to_string(), state.accepted_steps as f64);
        if track_vortex {
            accepted_stats.vortex_core = backend.snapshot_mtj_observables_v1(false, true)?.1;
        }

        outputs.record_accepted_state(backend, plan, cell_count, &accepted_stats)?;
        latest_stats = Some(accepted_stats.clone());
        current_stats = accepted_stats;

        let energy_plateau_range = energy_plateau.record(state.energy_j);
        if let Some(stop) = observe_accepted_stop(
            &mut torque_confirmation,
            control,
            energy_plateau_range,
            torque_apm,
            state.accepted_steps,
        ) {
            torque_confirmed = stop == DirectMinimizerStop::Torque;
            break;
        }
    }

    Ok(CudaDirectMinimizerOutcome {
        latest_stats,
        cancelled,
        torque_confirmed,
        numerical_stagnation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_stop_does_not_confirm_a_single_torque_sample() {
        use crate::relaxation::{resolve_stage_completion, RelaxationCompletionMetrics};
        use crate::types::RunStatus;
        use fullmag_ir::{RelaxStopIR, RelaxationAlgorithmIR, StageStopReason};

        let control = RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(2.0),
                energy_tolerance_j: Some(0.5),
                max_steps: Some(100),
                max_relaxation_time_s: None,
            },
        };
        let plateau = Some(EnergyPlateauRangeJ { value: 0.25 });
        let mut confirmation = RelaxationTorqueConfirmation::default();
        let stop = observe_accepted_stop(&mut confirmation, &control, plateau, 1.0, 50);
        assert_eq!(stop, Some(DirectMinimizerStop::Energy));
        assert!(!confirmation.confirmed());
        let completion = resolve_stage_completion(
            RunStatus::Completed,
            Some(&control),
            RelaxationCompletionMetrics {
                max_torque_apm: Some(1.0),
                torque_confirmed: stop == Some(DirectMinimizerStop::Torque),
                accepted_energy_plateau_range_j: plateau,
                steps: 50,
                relaxation_time_s: None,
                numerical_stagnation: false,
            },
        );
        assert!(completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::Energy));

        let mut confirmation = RelaxationTorqueConfirmation::default();
        assert_eq!(
            observe_accepted_stop(&mut confirmation, &control, None, 1.0, 48),
            None
        );
        assert_eq!(
            observe_accepted_stop(&mut confirmation, &control, None, 1.0, 49),
            None
        );
        assert_eq!(
            observe_accepted_stop(&mut confirmation, &control, plateau, 1.0, 50),
            Some(DirectMinimizerStop::Torque)
        );
    }

    #[test]
    fn resident_bb_resolves_roundoff_with_the_gradient_secant() {
        let energy = -1.5e-16;
        let tolerance = direct_minimizer_energy_tolerance_j(ExecutionPrecision::Single, energy);
        let accepts = |delta, chord, curvature| {
            resident_bb_trial_accepted(energy, energy + delta, chord, curvature, tolerance)
        };
        assert!(accepts(9.4e-27, -2e-26, 1e-26));
        assert!(!accepts(0.0, -2e-26, 5e-26));
        assert!(!accepts(-1e-27, -2e-26, 5e-26));
        assert!(!accepts(0.0, 0.0, -1e-26));
        assert!(!accepts(2.0 * tolerance, -2e-26, 1e-26));
        assert!(!resident_bb_trial_accepted(energy, energy, -2e-26, 1e-26, 0.0));
        assert!(resident_bb_trial_accepted(energy, energy - 1e-25, -2e-26, 5e-26, 0.0));
    }

    #[test]
    fn resident_bb_scales_only_underresolved_single_precision_proposals() {
        let tiny = 9.146071783331799e-13;
        let gradient = 11.95071045360659;
        assert_eq!(
            resident_bb_initial_step(ExecutionPrecision::Single, tiny, gradient),
            5e-7 / gradient
        );
        assert_eq!(resident_bb_initial_step(ExecutionPrecision::Double, tiny, gradient), tiny);
        assert_eq!(resident_bb_initial_step(ExecutionPrecision::Single, 1e-6, gradient), 1e-6);
    }

    #[test]
    fn nonlinear_cg_hot_loop_avoids_copy_m_on_trials_and_gates_live_magnetization() {
        let source = include_str!("direct_minimizer.rs");
        let prod = source
            .split("#[cfg(test)]")
            .next()
            .expect("production source before tests");
        let ncg = prod
            .split("pub(crate) fn execute_direct_minimizer(")
            .nth(1)
            .expect("execute_direct_minimizer body");

        assert!(
            ncg.contains("backend.snapshot_step_stats_scalars_only()?"),
            "NCG line-search trial must read scalar stats without copy_m D2H"
        );
        assert!(
            !ncg.contains("backend.snapshot_step_stats("),
            "NCG hot loop must not invoke full copy_m snapshot_step_stats"
        );
        assert!(
            ncg.contains("let magnetization = if heavy_payload_due {\n                    Some(flatten_vectors(&state.magnetization))\n                } else {\n                    None\n                };"),
            "NCG live StepUpdate must gate magnetization flattening on heavy_payload_due"
        );
        assert!(
            !ncg.contains("magnetization: Some(flatten_vectors(&state.magnetization))"),
            "NCG live StepUpdate must not unconditionally clone/flatten magnetization every iteration"
        );
    }

    #[test]
    fn cuda_nonlinear_cg_converges_and_gates_live_magnetization_cadence() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            return;
        }
        let mut plan = FdmPlanIR {
            grid: fullmag_ir::GridDimensions { cells: [4, 4, 1] },
            cell_size: [4.0e-9, 4.0e-9, 4.0e-9],
            precision: ExecutionPrecision::Double,
            enable_exchange: true,
            enable_demag: false,
            external_field: Some([1.0e5, 0.0, 0.0]),
            initial_magnetization: vec![[0.6, 0.8, 0.0]; 16],
            relaxation: Some(RelaxationControlIR {
                algorithm: fullmag_ir::RelaxationAlgorithmIR::NonlinearCg,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1.0e-2),
                    energy_tolerance_j: None,
                    max_steps: Some(32),
                    max_relaxation_time_s: None,
                },
            }),
            ..FdmPlanIR::default()
        };
        plan.material.saturation_magnetisation = 8.0e5;
        plan.material.exchange_stiffness = 1.3e-11;
        plan.material.damping = 0.5;
        plan.gyromagnetic_ratio = 2.211e5;

        let display_selection = || crate::interactive::DisplaySelectionState::default();
        let mut live_updates: Vec<(u64, bool)> = Vec::new();
        let mut on_step = |update: StepUpdate| {
            if !update.terminal_field_snapshot {
                live_updates.push((update.stats.step, update.magnetization.is_some()));
            }
            StepAction::Continue
        };
        let live = LiveStepConsumer {
            grid: plan.grid.cells,
            field_cadence: crate::LiveFieldCadence::every_n_steps(4),
            initial_snapshot: false,
            display_selection: Some(&display_selection),
            interrupt_requested: None,
            on_step: &mut on_step,
        };
        let run = crate::fdm::gpu::cuda::execute::execute_cuda_fdm(
            fullmag_ir::BackendTarget::Fdm,
            "gpu",
            fullmag_ir::ExecutionMode::Extended,
            &plan,
            1.0e-9,
            &[],
            Some(live),
            None,
            None,
        )
        .expect("CUDA FDM NCG relaxation should succeed");

        assert!(!run.result.steps.is_empty());
        let last = run.result.steps.last().expect("final NCG step");
        assert!(last.e_total.is_finite());
        assert!(last.mx > 0.99, "NCG must align m with +x H_ext, got mx={}", last.mx);
        let free_scalars = last
            .per_object_scalars
            .get("free")
            .expect("accepted NCG step must populate free object scalars");
        assert!(free_scalars.contains_key("e_total"));
        assert!(free_scalars.contains_key("accepted_step_m_per_A"));
        assert!(free_scalars.contains_key("energy_evaluations"));

        // Non-cadence steps (and step 0, matching ProjectedGradientBb) must not
        // clone/flatten magnetization into live updates.
        assert!(
            !live_updates.is_empty(),
            "NCG must emit live updates during relaxation"
        );
        assert!(
            live_updates
                .iter()
                .all(|&(step, has_m)| has_m == (step > 0 && step % 4 == 0)),
            "NCG live magnetization must obey every_n_steps(4) cadence (step > 0), got {:?}",
            live_updates
        );
        assert!(
            live_updates.iter().any(|&(step, has_m)| step > 0 && !has_m),
            "NCG must skip live magnetization cloning on non-cadence steps, got {:?}",
            live_updates
        );
        assert!(
            live_updates.iter().any(|&(_, has_m)| has_m),
            "NCG must still publish live magnetization on cadence steps, got {:?}",
            live_updates
        );
    }
}
