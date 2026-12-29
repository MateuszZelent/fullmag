//! Native CUDA FDM execution loop.

use fullmag_ir::{FdmPlanIR, OutputIR};
#[cfg(feature = "cuda")]
use sha2::{Digest, Sha256};

use crate::artifact_pipeline::ArtifactPipelineSender;
#[cfg(feature = "cuda")]
use crate::artifact_pipeline::ArtifactRecorder;
#[cfg(feature = "cuda")]
use crate::constraints::FrozenSpinsCheckpointV1;
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::artifacts::{
    capture_initial_cuda_fields, record_cuda_due_outputs, record_cuda_final_outputs,
    record_cuda_initial_scalar, CudaFieldCaptureLedger,
};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::live_observations::{
    capture_demanded_gpu_m1_previews, FdmLiveObservationScheduler,
};
#[cfg(feature = "cuda")]
use crate::capabilities::GPU_M1_LIVE_PREVIEW_FIELDS;
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::native::{
    adaptive_max_error, single_grid_demag_operator_kind,
    NativeFdmBackend, NativeLlgCheckpointRecoveryV1,
    NativeStatsMode, NativeStatsPolicy,
};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::spin_transport::{
    GpuM1TransportSession, NativeGpuM1TransportAbi, PreparedGpuM1Descriptor,
};
#[cfg(feature = "cuda")]
use crate::interactive_runtime::{display_is_global_scalar, display_refresh_due};
#[cfg(feature = "cuda")]
use crate::preview::{build_grid_preview_field, flatten_vectors};
#[cfg(feature = "cuda")]
use crate::quantities::{
    active_fdm_preview_quantities, field_materialization_quantity_ids, quantity_spec,
};
#[cfg(feature = "cuda")]
use crate::relaxation::direct_minimizer::direct_minimizer_control;
#[cfg(feature = "cuda")]
use crate::relaxation::{
    apply_energy_minimizer_provenance, cuda_fdm_direct_minimizer_realization,
    llg_overdamped_uses_pure_damping, RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
#[cfg(feature = "cuda")]
use crate::scalar_metrics::{
    apply_average_m_to_step_stats_with_active_mask, single_object_scalars,
};
#[cfg(feature = "cuda")]
use crate::schedules::{
    collect_field_schedules, collect_scalar_schedules, is_due, FieldScheduleClock, OutputSchedule,
    OUTPUT_TIME_TOLERANCE,
};
#[cfg(feature = "cuda")]
use crate::time_dependence::evaluate_time_dependence;
use crate::types::{ExecutedRun, LiveStepConsumer, RunError};

/// The direct native LLG checkpoint can resume only a single accepted-state
/// history with no independently scheduled output streams to rewind. Writer
/// sidecars (such as autosaves and vortex observations) are additionally
/// rejected by the CUDA execution entry point.
pub(crate) fn supports_step_recovery(plan: &FdmPlanIR, outputs: &[OutputIR]) -> bool {
    let integrator = plan
        .integrator
        .unwrap_or(fullmag_ir::IntegratorChoice::Heun);
    let temperature = plan.temperature.unwrap_or(0.0);
    let thermal_seed_is_reproducible = if !temperature.is_finite() || temperature < 0.0 {
        false
    } else if temperature == 0.0 {
        plan.thermal_seed_config.is_none()
    } else {
        integrator == fullmag_ir::IntegratorChoice::Heun
            && plan.adaptive_timestep.is_none()
            && plan.thermal_seed_config.as_ref().is_some_and(|seed| {
                seed.policy == fullmag_ir::SeedPolicy::Fixed && seed.seed.is_some()
            })
    };
    let has_authored_time_domain_drive = !plan.field_drives.is_empty()
        || !plan.regional_field_drive_bases.is_empty()
        || !plan.solved_antenna_drive_bases.is_empty()
        || !plan.mask_field_term_bases.is_empty();
    let integrator_policy_supported = match integrator {
        fullmag_ir::IntegratorChoice::Heun | fullmag_ir::IntegratorChoice::Rk4 => {
            plan.adaptive_timestep.is_none()
        }
        fullmag_ir::IntegratorChoice::Rk23 | fullmag_ir::IntegratorChoice::Rk45 => true,
        fullmag_ir::IntegratorChoice::Abm3 => plan.adaptive_timestep.is_none(),
    };
    let timestep_policy_valid = match (plan.fixed_timestep, plan.adaptive_timestep.as_ref()) {
        (Some(dt), None) => dt.is_finite() && dt > 0.0,
        (None, Some(adaptive)) => {
            let Some(dt_initial) = adaptive.dt_initial else {
                return false;
            };
            let Some(dt_max) = adaptive.dt_max else {
                return false;
            };
            dt_initial.is_finite()
                && adaptive.dt_min.is_finite()
                && dt_max.is_finite()
                && adaptive.dt_min > 0.0
                && dt_initial >= adaptive.dt_min
                && dt_max >= dt_initial
        }
        _ => false,
    };

    plan.time_stage.static_field_probe.is_none()
        && outputs.is_empty()
        && plan.precision == fullmag_ir::ExecutionPrecision::Double
        && plan.relaxation.is_none()
        && plan.elastodynamics.is_none()
        && plan.frozen_spins.is_none()
        && plan.spin_transport_plans.is_empty()
        && plan.fdm_gpu_charge_transports.is_empty()
        && plan.slonczewski_time_expression.is_none()
        && plan.oersted_time_dep_kind == 0
        && plan.current_density.is_none()
        && plan.stt_degree.is_none()
        && plan.stt_beta.is_none()
        && plan.zhang_li_formula_version.is_none()
        && plan.zhang_li_operator_version.is_none()
        && plan.zhang_li_target.is_none()
        && plan.zhang_li_lande_g.is_none()
        && plan.stt_spin_polarization.is_none()
        && plan.stt_lambda.is_none()
        && plan.stt_epsilon_prime.is_none()
        && plan.stt_thickness.is_none()
        && plan.stt_fixed_layer_position.is_none()
        && plan.slonczewski_formula_version.is_none()
        && plan.slonczewski_stack_normal.is_none()
        && plan.slonczewski_target.is_none()
        && plan.slonczewski_active_mask.is_none()
        && plan.sot_current_density.is_none()
        && plan.sot_xi_dl.is_none()
        && plan.sot_xi_fl.is_none()
        && plan.sot_sigma.is_none()
        && plan.sot_thickness.is_none()
        && plan.sot_formula_version.is_none()
        && plan.sot_target.is_none()
        && plan.sot_active_mask.is_none()
        && plan.sot_envelope.is_none()
        && plan.sot_drive.is_none()
        && plan.mel_b1.is_none()
        && plan.mel_b2.is_none()
        && plan.mel_uniform_strain.is_none()
        && !has_authored_time_domain_drive
        && plan.time_stage.start_time_s.is_finite()
        && plan.time_stage.start_time_s >= 0.0
        && matches!(
            plan.time_stage.study_kind,
            fullmag_ir::StudyKindIR::TimeEvolution | fullmag_ir::StudyKindIR::Unknown
        )
        && thermal_seed_is_reproducible
        && integrator_policy_supported
        && timestep_policy_valid
}

#[cfg(feature = "cuda")]
fn save_cuda_llg_step_checkpoint(
    backend: &NativeFdmBackend,
    recovery: &crate::solver_recovery::StepRecovery,
    plan: &FdmPlanIR,
    stats: &StepStats,
    next_dt: f64,
    until_seconds: f64,
    cell_count: usize,
) -> Result<(), RunError> {
    let checkpoint = backend.export_llg_checkpoint()?;
    if checkpoint.info.accepted_step_index != stats.step
        || checkpoint.info.cell_count != cell_count as u64
        || checkpoint.info.current_time.to_bits() != stats.time.to_bits()
    {
        return Err(RunError {
            message: "exported FDM CUDA checkpoint does not match the accepted step".to_string(),
        });
    }
    let metadata = NativeLlgCheckpointRecoveryV1::from_checkpoint(
        &checkpoint,
        next_dt,
        until_seconds,
    );
    let physical_time_s = crate::fdm::gpu::cuda::canonical_fdm_publication_time(plan, stats.time);
    recovery.save_binary(
        stats.step,
        physical_time_s,
        &metadata,
        &checkpoint.payload,
    )
}

#[cfg(feature = "cuda")]
use crate::types::{
    ExecutionProvenance, FdmGpuEndpointCacheTelemetry, FdmGpuObservationPolicyProvenance,
    LiveFieldMaterializationState, LiveFieldMaterializationStatus, LivePreviewField,
    LivePreviewRequest, PersistentCudaFdmSessionStats, RunResult, RunStatus, StepAction, StepStats,
    StepUpdate,
};
#[cfg(feature = "cuda")]
use crate::{
    FdmGpuAcceptedStateSnapshotV1, ObservationClock, FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE,
};

#[cfg(feature = "cuda")]
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Wall-clock cadence of native stats snapshots for a live consumer when the
/// native policy leaves per-step energies unfilled (projector reads at 2 Hz).
#[cfg(feature = "cuda")]
const LIVE_STATS_SNAPSHOT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Preserve the last accepted clock and mark cancellation without manufacturing
/// a new accepted step. `current_accepted` is the backend's existing snapshot.
#[cfg(feature = "cuda")]
fn mark_cuda_cancelled_preserving_accepted<T: Clone>(
    latest_accepted: &mut Option<T>,
    current_accepted: &T,
    cancelled: &mut bool,
) {
    *cancelled = true;
    if latest_accepted.is_none() {
        *latest_accepted = Some(current_accepted.clone());
    }
}

/// Convert the native interrupt sentinel into cancellation. `None` is emitted
/// by `NativeFdmBackend::step_interruptible` only for
/// FULLMAG_FDM_ERR_INTERRUPTED; the native integrator rolls that candidate
/// step back before returning.
#[cfg(feature = "cuda")]
fn resolve_interruptible_cuda_step<T: Clone>(
    step: Option<T>,
    latest_accepted: &mut Option<T>,
    current_accepted: &T,
    cancelled: &mut bool,
) -> Option<T> {
    let Some(step) = step else {
        mark_cuda_cancelled_preserving_accepted(latest_accepted, current_accepted, cancelled);
        return None;
    };
    Some(step)
}

#[cfg(feature = "cuda")]
pub(super) fn capture_full_active_cuda_fields(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    grid: [u32; 3],
    source_step: u64,
    source_time_seconds: f64,
    config_revision: u64,
    magnetization: Option<&[[f64; 3]]>,
) -> Result<Vec<LivePreviewField>, RunError> {
    let quantities = field_materialization_quantity_ids();
    let quantities = crate::live_demand::retain_demanded_live_quantities(
        active_fdm_preview_quantities(crate::dispatch::FdmEngine::CudaFdm, plan, &quantities),
    );
    capture_cuda_fields_for_quantities(
        backend,
        plan,
        grid,
        source_step,
        source_time_seconds,
        config_revision,
        magnetization,
        &quantities,
    )
}

#[cfg(feature = "cuda")]
fn capture_one_active_cuda_field(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    grid: [u32; 3],
    source_step: u64,
    source_time_seconds: f64,
    config_revision: u64,
    magnetization: &[[f64; 3]],
    quantity: &str,
) -> Result<LivePreviewField, RunError> {
    let fields = capture_cuda_fields_for_quantities(
        backend,
        plan,
        grid,
        source_step,
        source_time_seconds,
        config_revision,
        Some(magnetization),
        &[quantity],
    )?;
    if fields.len() != 1 {
        return Err(RunError {
            message: format!(
                "CUDA FDM terminal observation did not produce active quantity '{quantity}'"
            ),
        });
    }
    Ok(fields.into_iter().next().expect("one captured field"))
}

#[cfg(feature = "cuda")]
#[allow(clippy::too_many_arguments)]
fn capture_cuda_fields_for_quantities(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    grid: [u32; 3],
    source_step: u64,
    source_time_seconds: f64,
    config_revision: u64,
    magnetization: Option<&[[f64; 3]]>,
    requested_quantities: &[&str],
) -> Result<Vec<LivePreviewField>, RunError> {
    let quantities = active_fdm_preview_quantities(
        crate::dispatch::FdmEngine::CudaFdm,
        plan,
        requested_quantities,
    );
    let cell_count = (grid[0] as usize)
        .checked_mul(grid[1] as usize)
        .and_then(|count| count.checked_mul(grid[2] as usize))
        .ok_or_else(|| RunError {
            message: "CUDA live field capture grid size overflow".to_string(),
        })?;
    let owned_magnetization;
    let magnetization = if let Some(magnetization) = magnetization {
        magnetization
    } else {
        owned_magnetization = backend.copy_m(cell_count)?;
        &owned_magnetization
    };
    if magnetization.len() != cell_count {
        return Err(RunError {
            message: format!(
                "CUDA live field capture expected {cell_count} magnetization cells, received {}",
                magnetization.len()
            ),
        });
    }

    let capture_started = Instant::now();
    let base_request = LivePreviewRequest {
        revision: config_revision,
        quantity: "m".to_string(),
        component: "3D".to_string(),
        layer: 0,
        all_layers: true,
        every_n: 1,
        x_chosen_size: grid[0],
        y_chosen_size: grid[1],
        auto_scale_enabled: false,
        max_points: 0,
    };
    let mut fields = Vec::with_capacity(quantities.len());
    for quantity in quantities {
        let mut request = base_request.clone();
        request.quantity = quantity.to_string();
        let field = if quantity == "m" {
            build_grid_preview_field(&request, magnetization, grid, plan.active_mask.as_deref())
        } else {
            super::artifacts::copy_cuda_live_preview_field(
                backend,
                plan,
                &request,
                grid,
                plan.active_mask.as_deref(),
                source_time_seconds,
            )?
        };
        let expected_components = quantity_spec(quantity)
            .map(|spec| spec.n_comp as usize)
            .unwrap_or(3);
        let expected_values = cell_count
            .checked_mul(expected_components)
            .ok_or_else(|| RunError {
                message: format!("CUDA live field '{}' value count overflow", quantity),
            })?;
        if field.original_grid != grid
            || field.preview_grid != grid
            || field.auto_downscaled
            || field.vector_field_values.len() != expected_values
        {
            return Err(RunError {
                message: format!(
                    "CUDA live field '{}' did not produce the required full grid {:?}",
                    quantity, grid
                ),
            });
        }
        fields.push(field);
    }

    let materialization_wall_time_ns = capture_started.elapsed().as_nanos() as u64;
    let materialized_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    for field in &mut fields {
        field.config_revision = config_revision;
        field.source_step = source_step;
        field.source_time_seconds = Some(super::canonical_fdm_publication_time(plan, source_time_seconds));
        field.source_revision = config_revision;
        field.materialized_at_unix_ms = materialized_at_unix_ms;
        field.materialization_wall_time_ns = materialization_wall_time_ns;
    }
    Ok(fields)
}

#[cfg(feature = "cuda")]
pub(super) fn mark_full_fields_materialized(stats: &mut StepStats, fields: &[LivePreviewField]) {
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

#[cfg(feature = "cuda")]
pub(super) fn mark_full_fields_materialization_error(
    stats: &mut StepStats,
    plan: &FdmPlanIR,
    source_step: u64,
    request_revision: u64,
    error: &str,
) {
    let quantities = field_materialization_quantity_ids();
    let quantities = active_fdm_preview_quantities(
        crate::dispatch::FdmEngine::CudaFdm,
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

#[cfg(feature = "cuda")]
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

#[cfg(feature = "cuda")]
fn frozen_spins_checkpoint(
    plan: &FdmPlanIR,
    frozen_state: Option<&fullmag_engine::FrozenSpinsState>,
    magnetization: &[[f64; 3]],
    step: u64,
    time_s: f64,
    dt: f64,
) -> Result<Option<FrozenSpinsCheckpointV1>, RunError> {
    let (Some(frozen_plan), Some(frozen_state)) = (plan.frozen_spins.as_ref(), frozen_state) else {
        return Ok(None);
    };
    let checkpoint = FrozenSpinsCheckpointV1::from_runtime(
        frozen_plan,
        frozen_state,
        magnetization,
        step,
        super::canonical_fdm_publication_time(plan, time_s),
        dt,
        "fdm_cuda",
        "cuda",
        match plan.precision {
            fullmag_ir::ExecutionPrecision::Double => "double",
            fullmag_ir::ExecutionPrecision::Single => "single",
        },
    )
    .map_err(|error| RunError {
        message: format!("serializing CUDA Frozen Spins checkpoint: {error}"),
    })?;
    let plan_bytes = serde_json::to_vec(plan).map_err(|error| RunError {
        message: format!("serializing CUDA FDM plan identity: {error}"),
    })?;
    Ok(Some(checkpoint.with_problem_sha256(format!("sha256:{:x}", Sha256::digest(plan_bytes)))))
}

#[cfg(feature = "cuda")]
fn frozen_spins_checkpoint_value(
    plan: &FdmPlanIR,
    frozen_state: Option<&fullmag_engine::FrozenSpinsState>,
    magnetization: &[[f64; 3]],
    step: u64,
    time_s: f64,
    dt: f64,
) -> Result<Option<serde_json::Value>, RunError> {
    frozen_spins_checkpoint(plan, frozen_state, magnetization, step, time_s, dt)?
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| RunError {
            message: format!("serializing CUDA Frozen Spins checkpoint: {error}"),
        })
}

#[cfg(feature = "cuda")]
fn ensure_single_object_scalars(stats: &mut StepStats, object_id: &str) {
    if stats.per_object_scalars.is_empty() {
        stats.per_object_scalars = single_object_scalars(object_id, stats);
    }
}

#[cfg(feature = "cuda")]
pub(crate) fn apply_regional_drive_energy(
    plan: &FdmPlanIR,
    stats: &mut StepStats,
    magnetization: &[[f64; 3]],
) {
    let cell_volume = plan.cell_size[0] * plan.cell_size[1] * plan.cell_size[2];
    let mut magnetization_dot_field = 0.0;
    for resolved in &plan.regional_field_drive_bases {
        if !resolved.drive.enabled {
            continue;
        }
        let waveform_time_s = super::canonical_fdm_waveform_time(
            plan,
            resolved.drive.time_origin,
            stats.time,
        );
        let multiplier = evaluate_time_dependence(&resolved.drive.waveform, waveform_time_s);
        magnetization_dot_field +=
            multiplier * weighted_magnetization_dot_field(plan, magnetization, &resolved.field_xyz);
    }
    for resolved in &plan.solved_antenna_drive_bases {
        if !resolved.drive.activation.is_active_for(
            plan.time_stage.study_kind,
            plan.time_stage.active_stage_id.as_deref(),
        ) {
            continue;
        }
        let waveform_time_s = super::canonical_fdm_waveform_time(
            plan,
            resolved.drive.time_origin,
            stats.time,
        );
        let multiplier = evaluate_time_dependence(&resolved.drive.waveform, waveform_time_s);
        magnetization_dot_field += multiplier
            * resolved.drive.peak_current_a
            * weighted_magnetization_dot_field(plan, magnetization, &resolved.field_xyz_apm_per_a);
    }
    for basis in &plan.mask_field_term_bases {
        let local_time_s =
            crate::mask_time::mask_term_local_time(&plan.time_stage, basis.time_origin, stats.time);
        let multiplier = fullmag_expr::eval_time_program(&basis.time_program, local_time_s);
        magnetization_dot_field +=
            multiplier * weighted_magnetization_dot_field(plan, magnetization, &basis.field_xyz);
    }
    split_native_regional_drive_energy(stats, -crate::MU0 * cell_volume * magnetization_dot_field);
}

/// `sum_i Ms_i phi_i (m_i . field_i)` over the active cells, weighted like the
/// native external-energy reduction (`external_energy_blocks_kernel`): a
/// cellwise Ms, and the volume fraction phi_i when a boundary correction
/// (`volume` or `full`) uploads it; phi_i = 1 otherwise.
#[cfg(any(feature = "cuda", test))]
fn weighted_magnetization_dot_field(
    plan: &FdmPlanIR,
    magnetization: &[[f64; 3]],
    field_xyz: &[[f64; 3]],
) -> f64 {
    let volume_fraction = match plan.boundary_correction.as_deref() {
        Some("volume" | "full") => plan
            .boundary_geometry
            .as_ref()
            .map(|geometry| geometry.volume_fraction.as_slice()),
        _ => None,
    };
    let mut sum = 0.0;
    for (index, (m, field)) in magnetization.iter().zip(field_xyz).enumerate() {
        if plan.active_mask.as_ref().is_some_and(|mask| !mask[index]) {
            continue;
        }
        let ms = plan
            .material
            .ms_field
            .as_ref()
            .map_or(plan.material.saturation_magnetisation, |ms| ms[index]);
        let phi = volume_fraction.map_or(1.0, |phi| phi[index]);
        sum += ms * phi * (m[0] * field[0] + m[1] * field[1] + m[2] * field[2]);
    }
    sum
}

/// Native Zeeman is combined. Preserve it across repeated projections, while
/// exposing the external and prescribed-drive contributions separately.
#[cfg(any(feature = "cuda", test))]
fn split_native_regional_drive_energy(stats: &mut crate::types::StepStats, drive_energy: f64) {
    stats.e_ext += stats.e_drive - drive_energy;
    stats.e_drive = drive_energy;
    if stats.per_object_scalars.len() == 1 && stats.per_object_scalars.contains_key("free") {
        let snapshot = crate::scalar_metrics::scalar_snapshot_from_step(stats);
        if let Some(free) = stats.per_object_scalars.get_mut("free") {
            free.extend(snapshot);
        }
    }
}

#[cfg(test)]
mod regional_drive_energy_tests {
    #[test]
    fn cuda_regional_drive_energy_split_preserves_total_and_single_object_scalars() {
        let mut stats = crate::types::StepStats {
            e_ex: 1.0, e_ext: -5.0, e_total: -4.0, mx: 0.4, ..Default::default()
        };
        stats.per_object_scalars = crate::scalar_metrics::single_object_scalars("free", &stats);
        stats.per_object_scalars.get_mut("free").unwrap().insert("custom".into(), 7.0);
        super::split_native_regional_drive_energy(&mut stats, -2.0);
        assert_eq!((stats.e_ext, stats.e_drive, stats.e_total), (-3.0, -2.0, -4.0));
        assert_eq!(stats.e_total, stats.e_ex + stats.e_ext + stats.e_drive);
        assert_eq!(stats.per_object_scalars["free"]["e_ext"], stats.e_ext);
        assert_eq!(stats.per_object_scalars["free"]["e_drive"], stats.e_drive);
        assert_eq!(stats.per_object_scalars["free"]["mx"], stats.mx);
        assert_eq!(stats.per_object_scalars["free"]["custom"], 7.0);
        let before = stats.per_object_scalars.clone();
        super::split_native_regional_drive_energy(&mut stats, -2.0);
        assert_eq!((stats.e_ext, stats.e_drive, stats.e_total), (-3.0, -2.0, -4.0));
        assert_eq!(stats.per_object_scalars, before);
        stats.per_object_scalars = crate::scalar_metrics::single_object_scalars("another-scope", &stats);
        let unrelated = stats.per_object_scalars.clone();
        super::split_native_regional_drive_energy(&mut stats, -1.0);
        assert_eq!(stats.e_total, stats.e_ex + stats.e_ext + stats.e_drive);
        assert_eq!(stats.per_object_scalars, unrelated);
    }

    fn boundary_geometry(volume_fraction: Vec<f64>) -> fullmag_ir::BoundaryGeometryIR {
        let empty = vec![0.0; volume_fraction.len()];
        fullmag_ir::BoundaryGeometryIR {
            volume_fraction,
            face_link_xp: empty.clone(),
            face_link_xm: empty.clone(),
            face_link_yp: empty.clone(),
            face_link_ym: empty.clone(),
            face_link_zp: empty.clone(),
            face_link_zm: empty.clone(),
            delta_xp: empty.clone(),
            delta_xm: empty.clone(),
            delta_yp: empty.clone(),
            delta_ym: empty.clone(),
            delta_zp: empty.clone(),
            delta_zm: empty,
            demag_corr_target_idx: Vec::new(),
            demag_corr_source_idx: Vec::new(),
            demag_corr_tensor: Vec::new(),
            demag_corr_stencil_size: 0,
        }
    }

    /// A boundary cell half filled with magnet contributes half of a full cell
    /// to the drive energy, as in the native external-energy reduction.
    #[test]
    fn cuda_drive_energy_weights_boundary_cells_by_volume_fraction() {
        let mut plan = fullmag_ir::FdmPlanIR::default();
        plan.material.saturation_magnetisation = 2.0;
        plan.boundary_geometry = Some(boundary_geometry(vec![1.0, 0.5, 0.25]));
        let magnetization = [[0.0, 0.0, 1.0]; 3];
        let field = [[0.0, 0.0, 3.0]; 3];

        plan.boundary_correction = Some("volume".to_string());
        let full = super::weighted_magnetization_dot_field(&plan, &magnetization, &field);
        assert_eq!(full, 2.0 * 3.0 * (1.0 + 0.5 + 0.25));
        plan.boundary_correction = Some("full".to_string());
        assert_eq!(super::weighted_magnetization_dot_field(&plan, &magnetization, &field), full);

        // Without an active boundary tier the device uses phi = 1.
        plan.boundary_correction = Some("none".to_string());
        assert_eq!(super::weighted_magnetization_dot_field(&plan, &magnetization, &field), 18.0);

        // Cellwise Ms and inactive cells.
        plan.boundary_correction = Some("volume".to_string());
        plan.material.ms_field = Some(vec![1.0, 4.0, 8.0]);
        plan.active_mask = Some(vec![true, true, false]);
        assert_eq!(
            super::weighted_magnetization_dot_field(&plan, &magnetization, &field),
            3.0 * (1.0 * 1.0 + 4.0 * 0.5)
        );
    }

    #[test]
    fn step_magnetization_cache_reuses_same_step_and_reloads_on_step_advance() {
        let mut cache = super::StepMagnetizationCache::default();
        let mut loads = 0usize;

        let first = cache
            .get_or_load_for_step(5, || -> Result<Vec<[f64; 3]>, ()> {
                loads += 1;
                Ok(vec![[1.0, 0.0, 0.0]])
            })
            .unwrap()
            .to_vec();
        let second = cache
            .get_or_load_for_step(5, || -> Result<Vec<[f64; 3]>, ()> {
                loads += 1;
                Ok(vec![[0.0, 1.0, 0.0]])
            })
            .unwrap()
            .to_vec();
        assert_eq!(loads, 1);
        assert_eq!(first, second);
        assert_eq!(cache.get_for_step(5), Some([[1.0, 0.0, 0.0]].as_slice()));
        assert_eq!(cache.get_for_step(6), None);

        let third = cache
            .get_or_load_for_step(6, || -> Result<Vec<[f64; 3]>, ()> {
                loads += 1;
                Ok(vec![[0.0, 0.0, 1.0]])
            })
            .unwrap()
            .to_vec();
        assert_eq!(loads, 2);
        assert_eq!(third, vec![[0.0, 0.0, 1.0]]);
        assert_eq!(cache.take_for_step(5), None);
        assert_eq!(cache.take_for_step(6), Some(vec![[0.0, 0.0, 1.0]]));
        assert_eq!(cache.get_for_step(6), None);
        cache.invalidate();
        assert_eq!(cache.get_for_step(6), None);
    }

    #[test]
    fn frozen_spins_live_checkpoint_is_gated_on_observation_cadence() {
        assert!(!super::frozen_spins_live_checkpoint_due(
            false, true, true, false, false, false, false
        ));
        assert!(super::frozen_spins_live_checkpoint_due(
            false, true, true, true, false, false, false
        ));
        assert!(super::frozen_spins_live_checkpoint_due(
            false, true, true, false, true, false, false
        ));
        assert!(super::frozen_spins_live_checkpoint_due(
            false, true, true, false, false, true, false
        ));
        assert!(super::frozen_spins_live_checkpoint_due(
            false, true, true, false, false, false, true
        ));
        assert!(!super::frozen_spins_live_checkpoint_due(
            true, true, true, true, true, true, true
        ));
        assert!(!super::frozen_spins_live_checkpoint_due(
            false, false, true, true, true, true, true
        ));
        assert!(!super::frozen_spins_live_checkpoint_due(
            false, true, false, true, true, true, true
        ));
    }

    #[test]
    fn plan_has_active_regional_drive_energy_detects_enabled_drives_only() {
        let mut plan = fullmag_ir::FdmPlanIR::default();
        assert!(!super::plan_has_active_regional_drive_energy(&plan));

        plan.regional_field_drive_bases
            .push(fullmag_ir::ResolvedRegionalFieldDriveBasisIR {
                drive: fullmag_ir::RegionalFieldDriveIR {
                    id: "disabled".into(),
                    name: "Disabled".into(),
                    kind: fullmag_ir::FieldDriveKindIR::Regional,
                    enabled: false,
                    target: fullmag_ir::FieldTargetIR::Global {},
                    amplitude_b_t: 1.0e-3,
                    direction: [0.0, 0.0, 1.0],
                    spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
                    waveform: fullmag_ir::TimeDependenceIR::Constant,
                    time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
                    activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
                    migration: None,
                },
                field_xyz: vec![[0.0, 0.0, 1.0]],
                projection_signature: "test-signature".into(),
            });
        assert!(!super::plan_has_active_regional_drive_energy(&plan));

        plan.regional_field_drive_bases[0].drive.enabled = true;
        assert!(super::plan_has_active_regional_drive_energy(&plan));
    }
}

#[cfg(feature = "cuda")]
fn public_gpu_device_ordinal() -> Result<i32, RunError> {
    if let Ok(raw) = std::env::var("FULLMAG_FDM_GPU_INDEX") {
        return raw
            .parse::<i32>()
            .ok()
            .filter(|ordinal| *ordinal >= 0)
            .ok_or_else(|| RunError {
                message: format!("FULLMAG_FDM_GPU_INDEX must be a non-negative i32, got '{raw}'"),
            });
    }
    if let Ok(raw) = std::env::var("FULLMAG_CUDA_DEVICE_INDEX") {
        return raw
            .parse::<i32>()
            .ok()
            .filter(|ordinal| *ordinal >= 0)
            .ok_or_else(|| RunError {
                message: format!(
                    "FULLMAG_CUDA_DEVICE_INDEX must be a non-negative i32, got '{raw}'"
                ),
            });
    }
    if let Some(index) = crate::solver_runtime::selection::fallback_runtime_gpu_index("fdm") {
        return i32::try_from(index).map_err(|_| RunError {
            message: format!("runtime FDM GPU index {index} overflows i32"),
        });
    }
    Ok(0)
}

#[cfg(any(feature = "cuda", test))]
#[derive(Default)]
struct StepMagnetizationCache {
    entry: Option<(u64, Vec<[f64; 3]>)>,
}

#[cfg(any(feature = "cuda", test))]
impl StepMagnetizationCache {
    fn get_for_step(&self, step: u64) -> Option<&[[f64; 3]]> {
        self.entry
            .as_ref()
            .filter(|(cached_step, _)| *cached_step == step)
            .map(|(_, values)| values.as_slice())
    }

    fn get_or_load_for_step<E>(
        &mut self,
        step: u64,
        load: impl FnOnce() -> Result<Vec<[f64; 3]>, E>,
    ) -> Result<&[[f64; 3]], E> {
        let hit = self
            .entry
            .as_ref()
            .is_some_and(|(cached_step, _)| *cached_step == step);
        if !hit {
            self.entry = Some((step, load()?));
        }
        Ok(self
            .entry
            .as_ref()
            .expect("step magnetization cache populated")
            .1
            .as_slice())
    }

    fn take_for_step(&mut self, step: u64) -> Option<Vec<[f64; 3]>> {
        if self
            .entry
            .as_ref()
            .is_some_and(|(cached_step, _)| *cached_step == step)
        {
            self.entry.take().map(|(_, values)| values)
        } else {
            None
        }
    }

    fn invalidate(&mut self) {
        self.entry = None;
    }
}

#[cfg(any(feature = "cuda", test))]
fn plan_has_active_regional_drive_energy(plan: &FdmPlanIR) -> bool {
    plan.regional_field_drive_bases
        .iter()
        .any(|resolved| resolved.drive.enabled)
        || plan.solved_antenna_drive_bases.iter().any(|resolved| {
            resolved.drive.activation.is_active_for(
                plan.time_stage.study_kind,
                plan.time_stage.active_stage_id.as_deref(),
            )
        })
        || !plan.mask_field_term_bases.is_empty()
}

#[cfg(any(feature = "cuda", test))]
#[allow(clippy::too_many_arguments)]
fn frozen_spins_live_checkpoint_due(
    has_terminal_context: bool,
    has_live_consumer: bool,
    has_frozen_spins: bool,
    due_scalar_row: bool,
    live_stats_due: bool,
    heavy_payload_due: bool,
    preview_due: bool,
) -> bool {
    !has_terminal_context
        && has_live_consumer
        && has_frozen_spins
        && (due_scalar_row || live_stats_due || heavy_payload_due || preview_due)
}

#[cfg(feature = "cuda")]
fn native_policy_populates_full_stats(policy: NativeStatsPolicy) -> bool {
    policy.mode == NativeStatsMode::Full
        || policy.quantity_mask == fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_ALL
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CudaStepStatsSnapshotPlan {
    None,
    Policy,
    Full,
}

#[cfg(feature = "cuda")]
#[allow(clippy::too_many_arguments)]
fn plan_cuda_step_stats_snapshot(
    policy: NativeStatsPolicy,
    is_relaxation: bool,
    due_scalar_row: bool,
    live: bool,
    live_stats_interval_elapsed: bool,
) -> (CudaStepStatsSnapshotPlan, bool) {
    let native_relaxation_full = is_relaxation && policy.mode == NativeStatsMode::Full;
    let native_relaxation_control = is_relaxation && policy.mode == NativeStatsMode::Control;
    if native_relaxation_full {
        return (CudaStepStatsSnapshotPlan::None, false);
    }
    if native_relaxation_control {
        return if due_scalar_row {
            (CudaStepStatsSnapshotPlan::Full, false)
        } else {
            (CudaStepStatsSnapshotPlan::None, false)
        };
    }
    let policy_is_full = native_policy_populates_full_stats(policy);
    let live_stats_due = live
        && matches!(policy.mode, NativeStatsMode::Requested | NativeStatsMode::None)
        && live_stats_interval_elapsed
        && (!due_scalar_row || !policy_is_full);
    if due_scalar_row || live_stats_due {
        // A scheduled scalars.csv / tableautosave row always records all scalar
        // columns (E_ex, E_demag, E_ext, E_ani, E_total, max_torque_T, <m>),
        // even when the schedule trigger output is only "mx", and a live 250 ms
        // tick likewise requires a full snapshot.
        let plan = if policy_is_full {
            CudaStepStatsSnapshotPlan::Policy
        } else {
            CudaStepStatsSnapshotPlan::Full
        };
        return (plan, live_stats_due);
    }
    (CudaStepStatsSnapshotPlan::None, false)
}

#[cfg(feature = "cuda")]
fn merge_snapshot_preserving_step_telemetry(
    step_stats: &StepStats,
    observed: StepStats,
) -> StepStats {
    StepStats {
        dt_suggested: step_stats.dt_suggested,
        error_estimate: step_stats.error_estimate,
        rejected_attempts: step_stats.rejected_attempts,
        fsal_reused: step_stats.fsal_reused,
        wall_time_ns: step_stats.wall_time_ns,
        hot_loop_d2h_bytes: step_stats.hot_loop_d2h_bytes,
        hot_loop_host_sync_count: step_stats.hot_loop_host_sync_count,
        hot_loop_control_scalar_d2h_bytes: step_stats.hot_loop_control_scalar_d2h_bytes,
        hot_loop_control_scalar_host_sync_count: step_stats
            .hot_loop_control_scalar_host_sync_count,
        ..observed
    }
}

#[cfg(feature = "cuda")]
fn live_step_stats_complete(
    policy: NativeStatsPolicy,
    full_stats_snapshotted_this_step: bool,
) -> bool {
    !matches!(policy.mode, NativeStatsMode::Requested | NativeStatsMode::None)
        || full_stats_snapshotted_this_step
}

#[cfg(feature = "cuda")]
fn should_refresh_cuda_terminal_stats(
    quantity_mask: u64,
    has_accepted_step_table: bool,
    direct_minimizer: bool,
) -> bool {
    (quantity_mask != 0 || has_accepted_step_table) && !direct_minimizer
}

#[cfg(feature = "cuda")]
#[allow(clippy::too_many_arguments)]
fn terminal_cuda_stats_refresh_policy(
    observation_policy: NativeStatsPolicy,
    has_accepted_step_table: bool,
    default_scalar_trace: bool,
    live: bool,
    direct_minimizer: bool,
    terminal_step: u64,
    last_policy_snapshot_step: Option<u64>,
    last_full_snapshot_step: Option<u64>,
) -> Option<bool> {
    let need_full = has_accepted_step_table
        || default_scalar_trace
        || live
        || observation_policy.mode == NativeStatsMode::Control;
    if !should_refresh_cuda_terminal_stats(
        observation_policy.quantity_mask,
        need_full,
        direct_minimizer,
    ) {
        return None;
    }
    if need_full {
        if last_full_snapshot_step == Some(terminal_step) {
            return None;
        }
        return Some(true);
    }
    if last_policy_snapshot_step == Some(terminal_step)
        || last_full_snapshot_step == Some(terminal_step)
    {
        return None;
    }
    Some(false)
}

#[cfg(feature = "cuda")]
fn adaptive_batch_execution_eligible(
    plan: &FdmPlanIR,
    live: bool,
    has_accepted_step_autosave_schedules: bool,
) -> bool {
    // The batch ABI runs only through the adaptive CUDA graph, which bakes
    // stage times into its capture and rejects time-dependent drives.
    plan.adaptive_timestep.is_some()
        && plan.relaxation.is_none()
        && plan.spin_transport_plans.is_empty()
        && plan.elastodynamics.is_none()
        // The native batch path captures the RHS in a CUDA graph and freezes
        // scalar parameters at capture time. J(t) requires host-selected RK
        // stages and event clipping, so it must use the regular step loop.
        && plan.slonczewski_time_expression.is_none()
        && !plan_uploads_time_dependent_drive(plan)
        && !live
        // The native batch ABI exposes only terminal accepted-state outputs.
        // Accepted-step table or field autosaves require the regular loop.
        && !has_accepted_step_autosave_schedules
}

#[cfg(feature = "cuda")]
/// Mirrors the drives `native.rs` uploads, enabled or not.
fn plan_uploads_time_dependent_drive(plan: &FdmPlanIR) -> bool {
    let dynamic = |waveform: &fullmag_ir::TimeDependenceIR| {
        !matches!(waveform, fullmag_ir::TimeDependenceIR::Constant)
    };
    plan.regional_field_drive_bases
        .iter()
        .any(|basis| dynamic(&basis.drive.waveform))
        || plan
            .solved_antenna_drive_bases
            .iter()
            .any(|basis| dynamic(&basis.drive.waveform))
        || plan
            .mask_field_term_bases
            .iter()
            .any(|basis| basis.time_dependent)
}

#[cfg(feature = "cuda")]
fn append_solved_antenna_drive_events(
    events: &mut Vec<f64>,
    drive: &fullmag_ir::SolvedAntennaDriveIR,
    stage_start_s: f64,
    waveform_origin_s: f64,
    stage_end_s: f64,
    tolerance_s: f64,
) {
    let offsets = match &drive.waveform {
        fullmag_ir::TimeDependenceIR::Pulse { t_on, t_off } => vec![*t_on, *t_off],
        fullmag_ir::TimeDependenceIR::PiecewiseLinear { points } => {
            points.iter().map(|[time_s, _]| *time_s).collect()
        }
        fullmag_ir::TimeDependenceIR::Constant
        | fullmag_ir::TimeDependenceIR::Sinusoidal { .. }
        | fullmag_ir::TimeDependenceIR::SincPulse { .. } => Vec::new(),
    };
    for offset_s in offsets {
        let time_s = match drive.time_origin {
            fullmag_ir::FieldTimeOriginIR::StageLocal => waveform_origin_s + offset_s,
            fullmag_ir::FieldTimeOriginIR::Absolute => offset_s,
        };
        if time_s > stage_start_s + tolerance_s && time_s < stage_end_s - tolerance_s {
            events.push(time_s);
        }
    }
}

#[cfg(feature = "cuda")]
fn cuda_drive_event_tolerance(plan: &FdmPlanIR) -> f64 {
    if plan.slonczewski_time_expression.is_some()
        || FieldScheduleClock::for_fdm(plan).is_mechanical()
    {
        0.0
    } else {
        OUTPUT_TIME_TOLERANCE
    }
}

#[cfg(feature = "cuda")]
fn cuda_drive_event_schedule(plan: &FdmPlanIR, until_seconds: f64) -> Vec<f64> {
    let stage_start_s = plan.time_stage.start_time_s;
    let stage_end_s = stage_start_s + until_seconds;
    let tolerance_s = cuda_drive_event_tolerance(plan);
    let mut events = vec![stage_start_s, stage_end_s];
    if let Some(edges) = crate::time_events::mechanical_cylinder_pulse(plan) {
        events.extend(edges.into_iter().filter(|&t| t > stage_start_s && t < stage_end_s));
    }
    events.extend(crate::time_events::resolved_stage_drive_discontinuities_with_origin(
        &plan.field_drives,
        &plan.solved_antenna_drive_bases,
        stage_start_s,
        plan.time_stage.waveform_origin_time_s(),
        stage_end_s,
        tolerance_s,
    ));
    for resolved in &plan.solved_antenna_drive_bases {
        if resolved.drive.activation.is_active_for(
            plan.time_stage.study_kind,
            plan.time_stage.active_stage_id.as_deref(),
        ) {
            append_solved_antenna_drive_events(
                &mut events,
                &resolved.drive,
                stage_start_s,
                plan.time_stage.waveform_origin_time_s(),
                stage_end_s,
                tolerance_s,
            );
        }
    }
    if let Some(expression) = &plan.slonczewski_time_expression {
        events.extend(expression.event_times_s.iter().copied().filter(|&time_s| {
            time_s > stage_start_s + tolerance_s && time_s < stage_end_s - tolerance_s
        }));
    }
    events.retain(|time_s| time_s.is_finite());
    events.sort_by(f64::total_cmp);
    events.dedup_by(|right, left| (*right - *left).abs() <= tolerance_s);
    events
}

#[cfg(feature = "cuda")]
fn cap_cuda_target_to_drive_event(
    plan: &FdmPlanIR,
    current_solver_time_s: f64,
    proposed_target_solver_time_s: f64,
    drive_events_s: &[f64],
) -> f64 {
    let current_absolute_s = super::canonical_fdm_time(plan, current_solver_time_s);
    let proposed_absolute_s = super::canonical_fdm_time(plan, proposed_target_solver_time_s);
    drive_events_s
        .iter()
        .copied()
        .find(|event_s| {
            let tolerance_s = cuda_drive_event_tolerance(plan);
            *event_s > current_absolute_s + tolerance_s
                && *event_s < proposed_absolute_s - tolerance_s
        })
        .map_or(proposed_target_solver_time_s, |event_s| {
            event_s - plan.time_stage.start_time_s
        })
}

#[cfg(feature = "cuda")]
fn cap_cuda_step_to_drive_event(
    plan: &FdmPlanIR,
    current_solver_time_s: f64,
    proposed_dt_s: f64,
    drive_events_s: &[f64],
) -> f64 {
    if FieldScheduleClock::for_fdm(plan).is_mechanical()
        || plan.slonczewski_time_expression.is_some()
    {
        // The schedule contains both stage boundaries. The caller already
        // clipped to the original duration, which can retain more precision
        // than subtracting two rounded absolute times.
        let start = plan.time_stage.start_time_s;
        let i = drive_events_s.partition_point(|&t| t - start <= current_solver_time_s);
        if i + 1 < drive_events_s.len() {
            return proposed_dt_s.min((drive_events_s[i] - start) - current_solver_time_s);
        }
        return proposed_dt_s;
    }
    let tolerance_s = cuda_drive_event_tolerance(plan);
    crate::time_events::cap_timestep_to_next_event(
        super::canonical_fdm_time(plan, current_solver_time_s),
        proposed_dt_s,
        drive_events_s,
        tolerance_s,
    )
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone)]
struct ResolvedObservationPolicy {
    native: NativeStatsPolicy,
    requested_contract: String,
    requested_quantity_ids: Vec<String>,
    requested_min_period_s: Option<f64>,
}

#[cfg(feature = "cuda")]
fn scalar_stats_quantity_mask(name: &str) -> u64 {
    match name.to_ascii_lowercase().as_str() {
        "e_ex" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_EX,
        "e_demag" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_DEMAG,
        "e_ext" | "e_drive" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_EXT,
        "e_ani" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_ANI,
        "e_dmi" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_DMI,
        "e_total" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_TOTAL,
        "max_dm_dt" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_MAX_RHS,
        "max_h_eff" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_MAX_H_EFF,
        "max_h_demag" => fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_MAX_H_DEMAG,
        "max_torque" | "max_torque_t" | "max_torque_apm" => {
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_MAX_TORQUE
        }
        "t" | "time" | "step" | "solver_dt" | "mx" | "my" | "mz" => 0,
        _ => 0,
    }
}

#[cfg(feature = "cuda")]
fn resolve_observation_policy(
    plan: &FdmPlanIR,
    outputs: &[OutputIR],
    live: bool,
) -> ResolvedObservationPolicy {
    if let Some(request) = plan.time_stage.static_field_probe {
        use fullmag_ir::StaticFieldQuantityIR as Quantity;
        let name = match request.quantity {
            Quantity::Demag => "H_demag",
            Quantity::Exchange => "H_ex",
            Quantity::External => "H_ext",
            Quantity::Effective => "H_eff",
        };
        return ResolvedObservationPolicy {
            native: NativeStatsPolicy::full(1),
            requested_contract: "static_field_probe".into(),
            requested_quantity_ids: vec![name.into()],
            requested_min_period_s: None,
        };
    }
    if direct_minimizer_control(plan.relaxation.as_ref()).is_some() {
        return ResolvedObservationPolicy {
            native: NativeStatsPolicy::full(1),
            requested_contract: "direct_minimizer_full_step_diagnostics".to_string(),
            requested_quantity_ids: vec!["all".to_string()],
            requested_min_period_s: None,
        };
    }

    let mut mask = 0;
    let mut requested_quantity_ids = Vec::new();
    let mut requested_min_period_s: Option<f64> = None;
    for output in outputs {
        let (name, every_seconds) = match output {
            OutputIR::Scalar {
                name,
                every_seconds,
            }
            | OutputIR::ScalarResolvedAuto {
                name,
                every_seconds,
                ..
            } => (name, *every_seconds),
            _ => continue,
        };
        mask |= scalar_stats_quantity_mask(name);
        if !requested_quantity_ids.contains(name) {
            requested_quantity_ids.push(name.clone());
        }
        requested_min_period_s = Some(
            requested_min_period_s.map_or(every_seconds, |current| current.min(every_seconds)),
        );
    }

    let default_final_scalar = requested_quantity_ids.is_empty();
    // Keep headless default-final-scalar runs, adaptive live runs, and live
    // runs with explicit narrow scalar outputs off QUANTITY_ALL so the adaptive
    // CUDA graph stays eligible and non-tick/unrequested steps avoid forced
    // full reductions. On-demand t=0, scheduled scalar rows, live 250 ms ticks,
    // global-scalar previews, and terminal snapshots request full(1) via
    // snapshot_step_stats_with_policy.
    if default_final_scalar && live && plan.adaptive_timestep.is_none() {
        mask |= fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_ALL;
    }
    if plan.relaxation.is_some() {
        mask |= fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_TOTAL
            | fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_MAX_TORQUE;
    }

    let stride = match (requested_min_period_s, plan.fixed_timestep) {
        (Some(period), Some(dt)) if period.is_finite() && dt.is_finite() && dt > 0.0 => {
            (period / dt).ceil().clamp(1.0, u32::MAX as f64) as u32
        }
        _ => 1,
    };
    // Relaxation needs a fresh free-DOF torque on every accepted step (0580).
    // Native CONTROL diagnostics support fixed steps only: adaptive RK paths
    // return metadata-only zero values in that mode. Request full native
    // scalar reductions for adaptive LLG so missing measurements cannot count
    // as three zero-torque confirmations. No host field reconstruction is used.
    let native = if plan.relaxation.is_some() {
        if plan.adaptive_timestep.is_some()
            && plan.relaxation.as_ref().is_some_and(|control| {
                control.algorithm == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
            })
        {
            NativeStatsPolicy::full(1)
        } else {
            NativeStatsPolicy::control(1)
        }
    } else if mask == 0 {
        NativeStatsPolicy::none(stride)
    } else {
        NativeStatsPolicy::requested(stride, mask)
    };
    let requested_contract = if plan.relaxation.is_some() {
        "relaxation_control_plus_scheduled_outputs"
    } else if live {
        "interactive_selection_plus_scheduled_outputs"
    } else if default_final_scalar {
        "default_final_scalar"
    } else {
        "scheduled_outputs"
    };
    ResolvedObservationPolicy {
        native,
        requested_contract: requested_contract.to_string(),
        requested_quantity_ids,
        requested_min_period_s,
    }
}

#[cfg(feature = "cuda")]
fn adaptive_batch_limit(
    clock: FieldScheduleClock,
    policy: &fullmag_ir::AdaptiveTimeStepIR,
    time: f64,
    dt: f64,
    sample: f64,
    end: f64,
    capacity: u32,
) -> u32 {
    // CUDA submits the whole sequence up front. A smaller accepted step can
    // finish a batch early, but a growing proposal must never skip a sample
    // or group a subminimum endpoint with previously accepted steps.
    let mut latest = time;
    let mut upper_dt = dt;
    for count in 1..capacity {
        let next = latest + upper_dt;
        if !next.is_finite()
            || next <= latest
            // The actual deadline uses each schedule's period. Stop early
            // for the largest possible rounding allowance across schedules.
            || (if clock.is_mechanical() {
                crate::schedules::elastic_due_through(next, f64::INFINITY)
            } else {
                next
            }) >= sample
            || end - next < policy.dt_min
        {
            return count;
        }
        latest = next;
        upper_dt = (upper_dt * policy.growth_limit).min(policy.dt_max.unwrap_or(f64::INFINITY));
        // A later graph proposal is unknown. If it could cross the target,
        // re-enter with the actual accepted clock and an explicit first dt.
        if upper_dt > end - latest {
            return count;
        }
    }
    capacity
}

#[cfg(feature = "cuda")]
fn check_mechanical_publication_time(
    plan: &FdmPlanIR,
    previous: f64,
    accepted: f64,
) -> Result<(), RunError> {
    let before = super::canonical_fdm_publication_time(plan, previous);
    let after = super::canonical_fdm_publication_time(plan, accepted);
    if !after.is_finite() || after <= before {
        return Err(RunError {
            message: format!(
                "CUDA FDM mechanical step cannot advance the absolute clock from {before} s"
            ),
        });
    }
    Ok(())
}

#[cfg(feature = "cuda")]
fn accepted_batch_clock<'a>(
    clock: FieldScheduleClock,
    previous: f64,
    reported: f64,
    accepted_dt: f64,
    target: f64,
    end: f64,
    mut schedules: impl Iterator<Item = &'a OutputSchedule>,
) -> Result<(f64, bool), RunError> {
    if clock == FieldScheduleClock::Solver {
        return Ok((reported, is_due(reported, target)));
    }
    let time = crate::schedules::accepted_mechanical_time(previous, reported, accepted_dt, end)?;
    // An intermediate target is an observation deadline. The next batch
    // starts at the native accepted time, even if it missed that target by one ulp.
    let due = time == end || schedules.any(|s| clock.output_due(s, time));
    Ok((time, due))
}

#[cfg(feature = "cuda")]
fn adaptive_batch_target(
    clock: FieldScheduleClock,
    current_time: f64,
    current_dt: f64,
    until_seconds: f64,
    scalar_schedules: &[OutputSchedule],
    field_schedules: &[OutputSchedule],
) -> (f64, u32) {
    let mut due_now = false;
    let mut next_boundary = until_seconds;
    for schedule in scalar_schedules.iter().chain(field_schedules) {
        if clock.output_due(schedule, current_time) {
            due_now = true;
        } else if schedule.next_time < next_boundary {
            next_boundary = schedule.next_time;
        }
    }
    if due_now {
        (
            (current_time + current_dt)
                .min(next_boundary)
                .min(until_seconds),
            1,
        )
    } else {
        (next_boundary, 64)
    }
}

#[cfg(feature = "cuda")]
fn execute_pure_elastic_fdm_gpu(
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    let Some(elasto) = plan.elastodynamics.as_ref() else {
        return Err(RunError {
            message: "CUDA FDM elastic_only plan missing FdmElastodynamicsPlanIR".to_string(),
        });
    };
    if elasto.mode == fullmag_ir::FdmMechanicalModeIR::PrescribedStrain {
        return Err(RunError {
            message: "CUDA FDM elastic_only execution forbids PrescribedStrain mode".to_string(),
        });
    }
    super::elastodynamics_binding::ensure_cuda_elastodynamics_supported(Some(elasto))?;
    if elasto.has_piezoelectricity && plan.precision != fullmag_ir::ExecutionPrecision::Double {
        return Err(RunError {
            message: "piezoelectric_requires_fp64_double: CUDA FDM piezoelectricity strictly requires double (FP64) precision".to_string(),
        });
    }
    if plan.precision == fullmag_ir::ExecutionPrecision::Single
        && elasto.mode != fullmag_ir::FdmMechanicalModeIR::VerletSubcycled
    {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_gpu_elastic_only_precision_unsupported\"): CUDA FDM elastic_only single precision supports VerletSubcycled only; mode={:?} requires double precision",
                elasto.mode
            ),
        });
    }
    let mut backend = NativeFdmBackend::create_elastic_only(plan)?;
    let device_info = backend.device_info()?;
    let (receipt_lifecycle, initial_execution_receipt) =
        crate::fdm::gpu::cuda::native::residency::FdmGpuReceiptLifecycle::begin(
            &backend,
            requested_device,
            execution_mode,
        )?;
    let precision_str = match plan.precision {
        fullmag_ir::ExecutionPrecision::Single => "single",
        fullmag_ir::ExecutionPrecision::Double => "double",
    };
    let mut provenance = ExecutionProvenance {
        execution_engine: "cuda_fdm".to_string(),
        precision: precision_str.to_string(),
        uses_cuda_kernels: Some(true),
        device_name: Some(device_info.name.clone()),
        compute_capability: Some(device_info.compute_capability.clone()),
        cuda_driver_version: Some(device_info.driver_version),
        cuda_runtime_version: Some(device_info.runtime_version),
        fdm_gpu_execution_receipt: Some(initial_execution_receipt),
        ..ExecutionProvenance::default()
    };
    let mut artifacts = match artifact_writer {
        Some(writer) => ArtifactRecorder::streaming(provenance.clone(), writer),
        None => ArtifactRecorder::in_memory(provenance.clone()),
    };
    let start_time_s = plan.time_stage.start_time_s;
    let mut field_schedules = collect_field_schedules(outputs)?;
    artifacts.start_field_schedule(start_time_s, crate::schedules::FieldScheduleClock::Mechanics(start_time_s))?;
    for sched in &mut field_schedules {
        sched.next_time = start_time_s;
    }
    let mut last_sampled_steps: Vec<Option<u64>> = vec![None; field_schedules.len()];
    let mut steps = Vec::new();
    let wall_start = Instant::now();

    let record_gpu_mech_fields = |backend: &NativeFdmBackend,
                                  names: &[String],
                                  step: u64,
                                  time: f64,
                                  solver_dt: f64,
                                  artifacts: &mut ArtifactRecorder|
     -> Result<(), RunError> {
        for name in names {
            let snap = super::elastodynamics_binding::copy_cuda_mechanical_field_snapshot(
                backend, elasto, 0, name, step, time, solver_dt,
            )?;
            artifacts.record_field_snapshot(snap)?;
        }
        Ok(())
    };

    let build_gpu_elastic_stats = |backend: &NativeFdmBackend,
                                   step: u64,
                                   time: f64,
                                   dt: f64,
                                   wall_ns: u64|
     -> Result<StepStats, RunError> {
        let (e_el, e_kin_el, _e_mel, res_norm, _max_u, _max_eps) = backend.get_mech_scalars()?;
        let (e_elec, h_piezo, gauss_residual_norm, e_total) = if elasto.has_piezoelectricity {
            let pz = backend.get_piezo_scalars()?;
            (
                pz.e_elec_j,
                pz.h_piezo_j,
                pz.gauss_residual_norm,
                pz.h_piezo_j + e_kin_el,
            )
        } else {
            (0.0, 0.0, 0.0, e_el + e_kin_el)
        };
        Ok(StepStats {
            step,
            time,
            dt,
            e_el,
            e_kin_el,
            e_elec,
            h_piezo,
            e_total,
            elastic_residual_norm: res_norm,
            gauss_residual_norm,
            wall_time_ns: wall_ns,
            ..StepStats::default()
        })
    };

    if plan.relaxation.is_some()
        || elasto.mode == fullmag_ir::FdmMechanicalModeIR::Quasistatic
    {
        backend.solve_mech_quasistatic(start_time_s)?;
        let stats = build_gpu_elastic_stats(
            &backend,
            1,
            start_time_s,
            0.0,
            wall_start.elapsed().as_nanos() as u64,
        )?;
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
        let all_names: Vec<String> = field_schedules.iter().map(|s| s.name.clone()).collect();
        record_gpu_mech_fields(&backend, &all_names, 1, start_time_s, 0.0, &mut artifacts)?;
    } else {
        let end_time_s = crate::schedules::mechanical_stage_end(start_time_s, until_seconds, false)?;
        let default_dt = match elasto.mode {
            fullmag_ir::FdmMechanicalModeIR::ImexZHevi => elasto.dt_imex_z_cfl_s,
            _ => elasto.dt_explicit_cfl_s,
        };
        let dt_nominal = plan
            .fixed_timestep
            .or(elasto.mechanical_dt)
            .unwrap_or(default_dt);

        let stats0 = build_gpu_elastic_stats(
            &backend,
            0,
            start_time_s,
            dt_nominal,
            wall_start.elapsed().as_nanos() as u64,
        )?;
        artifacts.record_scalar(&stats0)?;
        steps.push(stats0);
        let mut due_init = Vec::new();
        for (idx, sched) in field_schedules.iter_mut().enumerate() {
            if crate::schedules::FieldScheduleClock::Mechanics(start_time_s).advance_autosave_if_due(
                &mut sched.next_time, sched.every_seconds, start_time_s,
            ) {
                due_init.push(sched.name.clone());
                last_sampled_steps[idx] = Some(0);
                sched.last_sampled_time = Some(start_time_s);
            }
        }
        record_gpu_mech_fields(
            &backend,
            &due_init,
            0,
            start_time_s,
            dt_nominal,
            &mut artifacts,
        )?;

        let mut t = start_time_s;
        let mut step_count = 0u64;
        let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
        let mut last_dt = dt_nominal;
        while let Some((dt_step, next_time)) =
            crate::schedules::next_elastic_step(t, end_time_s, dt_nominal)?
        {
            backend.step_mech_only(t, dt_step)?;
            t = mechanical_grid.advance(t, dt_step, next_time, end_time_s);
            step_count += 1;
            last_dt = dt_step;

            let stats = build_gpu_elastic_stats(
                &backend,
                step_count,
                t,
                dt_step,
                wall_start.elapsed().as_nanos() as u64,
            )?;
            artifacts.record_scalar(&stats)?;
            steps.push(stats);

            let mut due_names = Vec::new();
            for (idx, sched) in field_schedules.iter_mut().enumerate() {
                if crate::schedules::FieldScheduleClock::Mechanics(start_time_s).advance_autosave_if_due(
                    &mut sched.next_time, sched.every_seconds, t,
                ) {
                    due_names.push(sched.name.clone());
                    last_sampled_steps[idx] = Some(step_count);
                    sched.last_sampled_time = Some(t);
                }
            }
            record_gpu_mech_fields(
                &backend,
                &due_names,
                step_count,
                t,
                dt_step,
                &mut artifacts,
            )?;
        }

        let missing_final: Vec<String> = field_schedules
            .iter()
            .enumerate()
            .filter(|(idx, _)| last_sampled_steps[*idx] != Some(step_count))
            .map(|(_, s)| s.name.clone())
            .collect();
        record_gpu_mech_fields(
            &backend,
            &missing_final,
            step_count,
            t,
            last_dt,
            &mut artifacts,
        )?;
    }

    if elasto.has_piezoelectricity {
        let pz = backend.get_piezo_scalars()?;
        provenance.piezoelectric_telemetry =
            crate::fdm::cpu::elastodynamics_driver::build_fdm_piezo_telemetry(
                elasto,
                pz.e_elec_j,
                pz.h_piezo_j,
                pz.gauss_residual_norm,
                pz.max_abs_phi_e_v,
            );
    }
    receipt_lifecycle.finalize_after_outcome(
        &backend,
        &mut provenance,
        Some(&mut artifacts),
        Ok(()),
    )?;
    let completion = crate::relaxation::resolve_stage_completion(
        RunStatus::Completed,
        plan.relaxation.as_ref(),
        crate::relaxation::RelaxationCompletionMetrics::default(),
    );
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps,
            final_magnetization: Vec::new(),
            completion: Some(completion),
        },
        initial_magnetization: Vec::new(),
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: Vec::new(),
        provenance,
    })
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct CudaFdmSessionKey {
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: String,
    execution_mode: fullmag_ir::ExecutionMode,
    cuda_device_index: Option<u32>,
    grid: [u32; 3],
    cell_size_bits: [u64; 3],
    precision: fullmag_ir::ExecutionPrecision,
    integrator: fullmag_ir::IntegratorChoice,
    enable_exchange: bool,
    enable_demag: bool,
    use_adaptive_batch: bool,
    ms_bits: u64,
    a_bits: u64,
    alpha_bits: u64,
    has_alpha_field: bool,
    gamma_bits: u64,
    ku1_bits: Option<u64>,
    kc1_bits: Option<u64>,
    d_interfacial_bits: Option<u64>,
    d_rotated_bits: Option<u64>,
    d_bulk_bits: Option<u64>,
    dmi_interface_normal_bits: Option<[u64; 3]>,
    dmi_vector_field_hash: u64,
    anisotropy_axis_field_hash: u64,
    active_mask_len: Option<usize>,
    region_mask_len: usize,
    has_static_external_field_profile: bool,
    has_oersted: bool,
    regional_drive_count: usize,
    has_boundary_geometry: bool,
}

#[cfg(feature = "cuda")]
impl CudaFdmSessionKey {
    fn from_plan(
        requested_backend: fullmag_ir::BackendTarget,
        requested_device: &str,
        execution_mode: fullmag_ir::ExecutionMode,
        cuda_device_index: Option<u32>,
        plan: &FdmPlanIR,
        use_adaptive_batch: bool,
        normalize_integrator: bool,
    ) -> Self {
        Self {
            requested_backend,
            requested_device: requested_device.to_string(),
            execution_mode,
            cuda_device_index,
            grid: plan.grid.cells,
            cell_size_bits: [
                plan.cell_size[0].to_bits(),
                plan.cell_size[1].to_bits(),
                plan.cell_size[2].to_bits(),
            ],
            precision: plan.precision,
            integrator: if normalize_integrator {
                fullmag_ir::IntegratorChoice::Heun
            } else {
                plan.integrator
                    .unwrap_or(fullmag_ir::IntegratorChoice::Heun)
            },
            enable_exchange: plan.enable_exchange,
            enable_demag: plan.enable_demag,
            use_adaptive_batch,
            ms_bits: plan.material.saturation_magnetisation.to_bits(),
            a_bits: plan.material.exchange_stiffness.to_bits(),
            alpha_bits: if plan.material.alpha_field.is_some() {
                plan.material.damping.to_bits()
            } else {
                0
            },
            has_alpha_field: plan.material.alpha_field.is_some(),
            gamma_bits: plan.gyromagnetic_ratio.to_bits(),
            ku1_bits: plan.material.uniaxial_anisotropy_ku1.map(f64::to_bits),
            kc1_bits: plan.material.cubic_anisotropy_kc1.map(f64::to_bits),
            d_interfacial_bits: plan.interfacial_dmi.map(f64::to_bits),
            d_rotated_bits: plan.rotated_interfacial_dmi.map(f64::to_bits),
            d_bulk_bits: plan.bulk_dmi.map(f64::to_bits),
            dmi_interface_normal_bits: plan
                .dmi_interface_normal
                .map(|n| [n[0].to_bits(), n[1].to_bits(), n[2].to_bits()]),
            dmi_vector_field_hash: {
                let mut h: u64 = 0xcbf29ce484222325;
                if let Some(field) = plan.material.dmi_vector_field.as_ref() {
                    h ^= field.len() as u64;
                    h = h.wrapping_mul(0x100000001b3);
                    for v in field {
                        for c in v {
                            h ^= c.to_bits();
                            h = h.wrapping_mul(0x100000001b3);
                        }
                    }
                }
                h
            },
            anisotropy_axis_field_hash: {
                let mut h: u64 = 0xcbf29ce484222325;
                if let Some(field) = plan.material.anisotropy_axis_field.as_ref() {
                    h ^= field.len() as u64;
                    h = h.wrapping_mul(0x100000001b3);
                    for v in field {
                        for c in v {
                            h ^= c.to_bits();
                            h = h.wrapping_mul(0x100000001b3);
                        }
                    }
                }
                h
            },
            active_mask_len: plan.active_mask.as_ref().map(Vec::len),
            region_mask_len: plan.region_mask.len(),
            has_static_external_field_profile: plan.static_external_field_xyz.is_some(),
            has_oersted: plan.has_oersted_cylinder || plan.oersted_field_xyz.is_some(),
            regional_drive_count: plan.regional_field_drive_bases.len()
                + plan.solved_antenna_drive_bases.len()
                + plan.mask_field_term_bases.len(),
            has_boundary_geometry: plan.boundary_geometry.is_some(),
        }
    }
}

#[cfg(feature = "cuda")]
pub(crate) struct PersistentCudaFdmSession {
    backend: Option<NativeFdmBackend>,
    key: Option<CudaFdmSessionKey>,
    configured_vortex_key: Option<[u64; 4]>,
    resident_magnetization: Option<Vec<[f64; 3]>>,
    stats: PersistentCudaFdmSessionStats,
    supervisor_ring_slot_count: u32,
    supervisor_needs_thermal_prealloc: bool,
    supervisor_ring_allocated: bool,
    supervisor_thermal_prepared: bool,
    current_integrator: fullmag_ir::IntegratorChoice,
    current_thermal_k: f64,
    current_thermal_seed: u64,
}

#[cfg(feature = "cuda")]
impl PersistentCudaFdmSession {
    pub(crate) fn new() -> Self {
        Self {
            backend: None,
            key: None,
            configured_vortex_key: None,
            resident_magnetization: None,
            stats: PersistentCudaFdmSessionStats::default(),
            supervisor_ring_slot_count: 0,
            supervisor_needs_thermal_prealloc: false,
            supervisor_ring_allocated: false,
            supervisor_thermal_prepared: false,
            current_integrator: fullmag_ir::IntegratorChoice::Heun,
            current_thermal_k: 0.0,
            current_thermal_seed: 0,
        }
    }

    pub(crate) fn configure_supervisor(
        &mut self,
        ring_slot_count: u32,
        needs_thermal_prealloc: bool,
    ) {
        self.supervisor_ring_slot_count = ring_slot_count;
        self.supervisor_needs_thermal_prealloc = needs_thermal_prealloc;
    }

    pub(crate) fn has_active_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub(crate) fn supervisor_save_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "CUDA FDM supervisor_save_slot called without active persistent backend"
                .to_string(),
        })?;
        backend.supervisor_save_slot(slot)
    }

    pub(crate) fn supervisor_restore_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "CUDA FDM supervisor_restore_slot called without active persistent backend"
                .to_string(),
        })?;
        backend.supervisor_restore_slot(slot)?;
        self.resident_magnetization = None;
        Ok(())
    }

    pub(crate) fn supervisor_perturb(
        &mut self,
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "CUDA FDM supervisor_perturb called without active persistent backend"
                .to_string(),
        })?;
        backend.supervisor_perturb(angle_rad, mode_flags, seed)?;
        self.resident_magnetization = None;
        Ok(())
    }

    /// Replace the resident magnetization between settles.
    pub(crate) fn supervisor_upload_magnetization(
        &mut self,
        magnetization: &[[f64; 3]],
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "CUDA FDM supervisor_upload_magnetization called without active persistent backend"
                .to_string(),
        })?;
        backend.upload_magnetization(magnetization)?;
        self.resident_magnetization = None;
        Ok(())
    }

    /// `H_eff` [A/m] of a trial state at the field of the last settle. Leaves the
    /// trial state resident; the caller restores its ring slot afterwards.
    pub(crate) fn supervisor_effective_field(
        &mut self,
        magnetization: &[[f64; 3]],
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.supervisor_upload_magnetization(magnetization)?;
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "CUDA FDM supervisor_effective_field called without active persistent backend"
                .to_string(),
        })?;
        backend.refresh_observables()?;
        backend.copy_h_eff(magnetization.len())
    }

    pub(crate) fn supervisor_set_thermal(
        &mut self,
        temperature_k: f64,
        seed: u64,
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "CUDA FDM supervisor_set_thermal called without active persistent backend"
                .to_string(),
        })?;
        backend.set_thermal(temperature_k, seed)?;
        self.current_thermal_k = temperature_k;
        self.current_thermal_seed = seed;
        Ok(())
    }

    pub(crate) fn copy_resident_m(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        let backend = self.backend.as_ref().ok_or_else(|| RunError {
            message: "CUDA FDM copy_resident_m called without active persistent backend".to_string(),
        })?;
        backend.copy_m(cell_count)
    }

    pub(crate) fn clear(&mut self) {
        self.backend = None;
        self.key = None;
        self.configured_vortex_key = None;
        self.resident_magnetization = None;
        self.supervisor_ring_allocated = false;
        self.supervisor_thermal_prepared = false;
        self.current_thermal_k = 0.0;
        self.current_thermal_seed = 0;
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> PersistentCudaFdmSessionStats {
        self.stats
    }

    pub(crate) fn execute_cuda_fdm(
        &mut self,
        requested_backend: fullmag_ir::BackendTarget,
        requested_device: &str,
        execution_mode: fullmag_ir::ExecutionMode,
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        live: Option<LiveStepConsumer<'_>>,
        artifact_writer: Option<ArtifactPipelineSender>,
        terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
    ) -> Result<ExecutedRun, RunError> {
        execute_cuda_fdm_impl(
            requested_backend,
            requested_device,
            execution_mode,
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
            terminal,
            Some(self),
            None,
            false,
            false,
        )
    }

    pub(crate) fn execute_cuda_fdm_with_terminal_vortex(
        &mut self,
        requested_backend: fullmag_ir::BackendTarget,
        requested_device: &str,
        execution_mode: fullmag_ir::ExecutionMode,
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        live: Option<LiveStepConsumer<'_>>,
        artifact_writer: Option<ArtifactPipelineSender>,
        terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
        terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
    ) -> Result<ExecutedRun, RunError> {
        execute_cuda_fdm_impl(
            requested_backend,
            requested_device,
            execution_mode,
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
            terminal,
            Some(self),
            terminal_vortex,
            false,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_cuda_fdm_device_resident(
        &mut self,
        requested_backend: fullmag_ir::BackendTarget,
        requested_device: &str,
        execution_mode: fullmag_ir::ExecutionMode,
        plan: &FdmPlanIR,
        until_seconds: f64,
        terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
        use_device_state: bool,
    ) -> Result<ExecutedRun, RunError> {
        execute_cuda_fdm_impl(
            requested_backend,
            requested_device,
            execution_mode,
            plan,
            until_seconds,
            &[],
            None,
            None,
            None,
            Some(self),
            terminal_vortex,
            true,
            use_device_state,
        )
    }
}

#[cfg(feature = "cuda")]
pub(crate) fn execute_cuda_fdm(
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_cuda_fdm_impl(
        requested_backend,
        requested_device,
        execution_mode,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        terminal,
        None,
        None,
        false,
        false,
    )
}

#[cfg(feature = "cuda")]
pub(crate) fn execute_cuda_fdm_with_terminal_vortex(
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
    terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<ExecutedRun, RunError> {
    execute_cuda_fdm_impl(
        requested_backend,
        requested_device,
        execution_mode,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        terminal,
        None,
        terminal_vortex,
        false,
        false,
    )
}

#[cfg(feature = "cuda")]
fn accepted_state_artifact(
    clock: ObservationClock,
    magnetization: &[[f64; 3]],
) -> Result<crate::types::AuxiliaryArtifact, RunError> {
    let snapshot = FdmGpuAcceptedStateSnapshotV1::from_final_magnetization(clock, magnetization)
        .map_err(|error| RunError {
            message: format!("materializing FDM GPU accepted state snapshot: {error}"),
        })?;
    Ok(crate::types::AuxiliaryArtifact {
        relative_path: FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE.into(),
        bytes: serde_json::to_vec_pretty(&snapshot).map_err(|error| RunError {
            message: format!("serializing FDM GPU accepted state snapshot: {error}"),
        })?,
    })
}

#[cfg(feature = "cuda")]
#[allow(clippy::too_many_arguments)]
fn execute_cuda_fdm_impl(
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    mut live: Option<LiveStepConsumer<'_>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    mut terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
    mut persistent_session: Option<&mut PersistentCudaFdmSession>,
    terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
    skip_m_download: bool,
    use_device_state: bool,
) -> Result<ExecutedRun, RunError> {
    let static_probe = crate::static_field_probe::check_horizon(&plan.time_stage, until_seconds)?;
    let output_clock = FieldScheduleClock::for_fdm(plan);
    if output_clock.is_mechanical() {
        crate::schedules::mechanical_stage_end(
            super::canonical_fdm_publication_time(plan, 0.0),
            until_seconds,
            plan.relaxation.is_some(),
        )?;
    }
    if static_probe
        && (plan.is_elastic_only()
            || plan.elastodynamics.is_some()
            || plan.relaxation.is_some()
            || plan.temperature.unwrap_or(0.0) != 0.0
            || plan.thermal_seed_config.is_some()
            || !plan.spin_transport_plans.is_empty()
            || !plan.fdm_gpu_charge_transports.is_empty()
            || terminal.is_some()
            || !outputs.is_empty())
    {
        return Err(RunError {
            message: "static_field_probe requires a deterministic magnetic CUDA FDM state without mechanics, transport, terminal replay or output schedules".into(),
        });
    }
    if plan.is_elastic_only() {
        let _ = requested_backend;
        if live.is_some() {
            return Err(crate::fdm_bidirectional_mechanics_pending_error());
        }
        if terminal.is_some() {
            return Err(RunError {
                message: "elastic_only CUDA FDM elastodynamics does not support frozen-spins terminal replay context".to_string(),
            });
        }
        return execute_pure_elastic_fdm_gpu(
            requested_device,
            execution_mode,
            plan,
            until_seconds,
            outputs,
            artifact_writer,
        );
    }
    if plan.slonczewski_time_expression.is_some() && execution_mode != fullmag_ir::ExecutionMode::Extended {
        return Err(RunError { message: "Slonczewski CUDA time_expression requires extended mode for scalar substep evaluation".into() });
    }
    let accepted_frozen_state = terminal
        .as_ref()
        .map(|context| {
            let target = plan.frozen_spins.as_ref().filter(|_| {
                plan.precision == fullmag_ir::ExecutionPrecision::Double
                    && plan.spin_transport_plans.is_empty()
                    && plan.fdm_gpu_charge_transports.is_empty()
                    && plan.temperature.unwrap_or(0.0) <= 0.0
                    && plan.thermal_seed_config.is_none()
            }).ok_or_else(|| RunError {
                message: "CUDA frozen terminal context requires deterministic single-grid FP64 with active frozen spins and no transport".into(),
            })?;
            context.frozen.cuda_frozen_stage_state(
                context.source_frozen_plan, target, plan.active_mask.as_deref(),
                &plan.initial_magnetization,
            )
        })
        .transpose()?;
    let has_dynamic_drive = plan
        .regional_field_drive_bases
        .iter()
        .any(|basis| {
            basis.drive.enabled
                && !matches!(basis.drive.waveform, fullmag_ir::TimeDependenceIR::Constant)
        })
        || plan.solved_antenna_drive_bases.iter().any(|basis| {
            !matches!(basis.drive.waveform, fullmag_ir::TimeDependenceIR::Constant)
        })
        || plan
            .mask_field_term_bases
            .iter()
            .any(|basis| basis.time_dependent);
    if has_dynamic_drive
        && plan.time_stage.waveform_origin_time_s() != plan.time_stage.start_time_s
    {
        return Err(RunError {
            message: "exact stage-local waveform resume is not qualified for FDM CUDA execution"
                .to_string(),
        });
    }
    crate::solver_runtime::selection::reject_frozen_spins_cuda_plan_execution(plan)?;
    if let Some(elasto) = plan.elastodynamics.as_ref() {
        if elasto.mode != fullmag_ir::FdmMechanicalModeIR::PrescribedStrain {
            super::elastodynamics_binding::ensure_cuda_elastodynamics_supported(Some(elasto))?;
            if direct_minimizer_control(plan.relaxation.as_ref()).is_none() {
                let integrator = plan.integrator.unwrap_or(fullmag_ir::IntegratorChoice::Heun);
                if matches!(integrator, fullmag_ir::IntegratorChoice::Abm3)
                    || (matches!(integrator, fullmag_ir::IntegratorChoice::Rk4)
                        && plan.precision == fullmag_ir::ExecutionPrecision::Single)
                {
                    return Err(RunError {
                        message: format!(
                            "UnsupportedCapability(\"fdm_gpu_integrator_elastodynamics_unsupported\"): native CUDA FDM elastodynamics does not support integrator={integrator:?} with precision={:?}",
                            plan.precision
                        ),
                    });
                }
            }
        }
    }
    if plan.frozen_spins.is_some() && direct_minimizer_control(plan.relaxation.as_ref()).is_some() {
        return Err(RunError {
            message: "frozen_spins_cuda_direct_minimizer_unqualified: native CUDA BB/NCG does not yet consume the resolved frozen reference during trial retractions".to_string(),
        });
    }
    if until_seconds <= 0.0 && !static_probe {
        return Err(RunError {
            message: "until_seconds must be positive".to_string(),
        });
    }
    let solver_recovery = artifact_writer
        .as_ref()
        .and_then(|writer| writer.solver_recovery.clone());
    if solver_recovery.is_some() && !supports_step_recovery(plan, outputs) {
        return Err(RunError {
            message: "FDM CUDA step recovery supports only compatible LLG plans without separate periodic outputs".to_string(),
        });
    }
    crate::mask_time::check_mask_time_programs(
        &plan.mask_field_term_bases,
        &plan.time_stage,
        until_seconds,
    )?;

    let mut scalar_schedules = collect_scalar_schedules(outputs)?;
    let mut field_schedules = collect_field_schedules(outputs)?;
    let observation_policy = resolve_observation_policy(plan, outputs, live.is_some());

    let mut gpu_transport = if plan.spin_transport_plans.is_empty() {
        None
    } else {
        let prepared = PreparedGpuM1Descriptor::from_plan(plan, public_gpu_device_ordinal()?)
            .map_err(|error| RunError {
                message: format!("materializing public GPU M1 transport failed: {error}"),
            })?;
        let mut session = GpuM1TransportSession::create(NativeGpuM1TransportAbi, prepared)
            .map_err(|error| RunError {
                message: format!("creating public GPU M1 transport session failed: {error}"),
            })?;
        session.solve_charge(1, 0).map_err(|error| RunError {
            message: format!("solving public GPU M1 charge snapshot failed: {error}"),
        })?;
        Some(session)
    };
    let has_accepted_step_autosave_schedules = artifact_writer
        .as_ref()
        .is_some_and(ArtifactPipelineSender::has_accepted_step_autosave_schedules);
    if solver_recovery.is_some()
        && (has_accepted_step_autosave_schedules
            || terminal.is_some()
            || terminal_vortex.is_some()
            || persistent_session.is_some()
            || artifact_writer
                .as_ref()
                .is_some_and(ArtifactPipelineSender::requests_vortex_core))
    {
        return Err(RunError {
            message: "FDM CUDA step recovery cannot combine with persistent, terminal, autosave, or vortex state".to_string(),
        });
    }
    let supervisor_active = persistent_session.as_deref().is_some_and(|session| {
        session.supervisor_ring_slot_count > 0 || session.supervisor_needs_thermal_prealloc
    });
    let allow_thermal = persistent_session
        .as_deref()
        .is_some_and(|session| session.supervisor_needs_thermal_prealloc);
    let use_adaptive_batch = !static_probe && !supervisor_active && solver_recovery.is_none()
        && adaptive_batch_execution_eligible(
            plan,
            live.is_some(),
            has_accepted_step_autosave_schedules,
        );
    let cuda_device_index = crate::solver_runtime::selection::fallback_runtime_gpu_index("fdm");
    crate::solver_runtime::selection::sync_native_fdm_thread_cuda_device(cuda_device_index);
    let persistent_eligible = !static_probe && persistent_session.is_some()
        && !has_dynamic_drive
        && plan.spin_transport_plans.is_empty()
        && plan.fdm_gpu_charge_transports.is_empty()
        && plan.frozen_spins.is_none()
        && (allow_thermal
            || (plan.temperature.unwrap_or(0.0) <= 0.0 && plan.thermal_seed_config.is_none()))
        && plan.slonczewski_time_expression.is_none()
        && plan.oersted_time_dep_kind == 0
        && plan.elastodynamics.is_none()
        && terminal.is_none()
        && outputs.is_empty()
        && artifact_writer.is_none();
    // Reused interactive contexts retain their preview capacity. A standalone
    // run with the explicitly disabled cadence and no display selector still
    // uses the same science-output pipeline and can publish progress.
    let enable_async_preview_pool = (persistent_eligible && !skip_m_download)
        || !live.as_ref().is_some_and(|consumer| {
            consumer.display_selection.is_none()
                && consumer.field_cadence.every_n() == u64::MAX
                && !consumer.initial_snapshot
        });
    let create_backend = || {
        if use_adaptive_batch {
            NativeFdmBackend::create_for_adaptive_batch_with_policy(
                plan,
                observation_policy.native,
                enable_async_preview_pool,
            )
        } else {
            NativeFdmBackend::create_with_stats_policy(
                plan,
                observation_policy.native,
                enable_async_preview_pool,
            )
        }
    };
    let persistent_key = persistent_eligible.then(|| {
        CudaFdmSessionKey::from_plan(
            requested_backend,
            requested_device,
            execution_mode,
            cuda_device_index,
            plan,
            use_adaptive_batch,
            supervisor_active,
        )
    });
    let mut reused_without_upload = false;
    let mut configured_vortex_key = None;
    let desired_integrator = plan
        .integrator
        .unwrap_or(fullmag_ir::IntegratorChoice::Heun);
    let desired_temp_k = plan.temperature.unwrap_or(0.0);
    let desired_thermal_seed = plan
        .thermal_seed_config
        .as_ref()
        .and_then(|cfg| cfg.resolved_seed())
        .unwrap_or(0);
    let mut backend = if let (Some(session), Some(key)) =
        (persistent_session.as_deref_mut(), persistent_key.as_ref())
    {
        let existing_backend = if session.key.as_ref() == Some(key) {
            configured_vortex_key = session.configured_vortex_key;
            session.backend.take()
        } else {
            session.clear();
            None
        };
        let setup_start = Instant::now();
        if let Some(mut backend) = existing_backend {
            let resident = session.resident_magnetization.take();
            session.key = None;
            session.configured_vortex_key = None;
            if session.current_integrator != desired_integrator {
                backend.set_integrator(desired_integrator)?;
                session.current_integrator = desired_integrator;
            }
            backend.reconfigure_hysteresis_stage(plan, observation_policy.native)?;
            if plan.material.alpha_field.is_none() {
                backend.set_uniform_damping(plan.material.damping)?;
            }
            if session.supervisor_thermal_prepared
                && (desired_temp_k.to_bits() != session.current_thermal_k.to_bits()
                    || (desired_temp_k > 0.0
                        && desired_thermal_seed != session.current_thermal_seed))
            {
                backend.set_thermal(desired_temp_k, desired_thermal_seed)?;
                session.current_thermal_k = desired_temp_k;
                session.current_thermal_seed = desired_thermal_seed;
            }
            let needs_upload =
                !use_device_state && resident.as_deref() != Some(plan.initial_magnetization.as_slice());
            if needs_upload {
                backend.upload_magnetization(&plan.initial_magnetization)?;
                session.stats.magnetization_upload_count += 1;
            } else {
                session.stats.magnetization_upload_skipped_count += 1;
                reused_without_upload = true;
            }
            session.stats.reuse_count += 1;
            session.stats.reuse_wall_time_ns += setup_start.elapsed().as_nanos() as u64;
            backend
        } else {
            session.clear();
            configured_vortex_key = None;
            let mut backend = create_backend()?;
            if session.supervisor_ring_slot_count > 0 {
                backend.supervisor_alloc_ring(session.supervisor_ring_slot_count)?;
                session.supervisor_ring_allocated = true;
            }
            if session.supervisor_needs_thermal_prealloc {
                backend.supervisor_prepare_thermal()?;
                session.supervisor_thermal_prepared = true;
                if desired_temp_k > 0.0 {
                    backend.set_thermal(desired_temp_k, desired_thermal_seed)?;
                }
            }
            session.current_integrator = desired_integrator;
            session.current_thermal_k = desired_temp_k;
            session.current_thermal_seed = desired_thermal_seed;
            session.stats.create_count += 1;
            session.stats.create_wall_time_ns += setup_start.elapsed().as_nanos() as u64;
            session.stats.magnetization_upload_count += 1;
            backend
        }
    } else {
        if let Some(session) = persistent_session.as_deref_mut() {
            session.clear();
        }
        create_backend()?
    };
    let track_vortex_during_run = crate::fdm::multilayer::outputs_request_vortex_core(outputs)
        || artifact_writer
            .as_ref()
            .is_some_and(ArtifactPipelineSender::requests_vortex_core);
    let track_vortex_any = track_vortex_during_run || terminal_vortex.is_some();
    if track_vortex_any {
        let resolved_vortex_config = terminal_vortex
            .cloned()
            .or_else(|| {
                artifact_writer
                    .as_ref()
                    .and_then(ArtifactPipelineSender::vortex_tracker_params)
                    .map(|p| p.config.clone())
            })
            .unwrap_or_default();
        let cfg_key = [
            resolved_vortex_config.min_abs_mz.to_bits(),
            resolved_vortex_config.weight_power.to_bits(),
            resolved_vortex_config.chirality_r_in_m.to_bits(),
            resolved_vortex_config.local_energy_aperture_m.to_bits(),
        ];
        if configured_vortex_key != Some(cfg_key) {
            backend.configure_single_grid_vortex_observables_v1(plan, &resolved_vortex_config)?;
            configured_vortex_key = Some(cfg_key);
        }
    }
    if plan
        .elastodynamics
        .as_ref()
        .is_some_and(|e| e.mode == fullmag_ir::FdmMechanicalModeIR::Quasistatic)
    {
        backend.solve_mech_quasistatic(0.0)?;
    }
    if let Some(session) = gpu_transport.as_ref() {
        let binding = session.llg_binding().map_err(|error| RunError {
            message: format!("materializing public GPU M1 LLG binding failed: {error}"),
        })?;
        backend.bind_gpu_transport(&binding)?;
    }
    let device_info = backend.device_info()?;
    let (receipt_lifecycle, initial_execution_receipt) =
        crate::fdm::gpu::cuda::native::residency::FdmGpuReceiptLifecycle::begin(
            &backend,
            requested_device,
            execution_mode,
        )?;
    backend.set_checkpoint_execution_identity(
        requested_backend,
        requested_device,
        execution_mode,
        plan.integrator
            .unwrap_or(fullmag_ir::IntegratorChoice::Heun),
    )?;
    let cell_count = (plan.grid.cells[0] as usize)
        * (plan.grid.cells[1] as usize)
        * (plan.grid.cells[2] as usize);
    let mut recovered_solver_clock = None;
    if let Some(recovery) = solver_recovery.as_ref() {
        match recovery.restore_binary::<NativeLlgCheckpointRecoveryV1>()? {
            Some((step, physical_time_s, metadata, payload)) => {
                let (checkpoint, next_dt, horizon_seconds) = metadata.into_checkpoint(payload)?;
                let solver_time_s = checkpoint.info.current_time;
                let (next_dt_matches_plan, current_dt_matches_plan) = match (
                    plan.fixed_timestep,
                    plan.adaptive_timestep.as_ref(),
                ) {
                    (Some(fixed_dt), None) => (
                        fixed_dt.to_bits() == next_dt.to_bits(),
                        checkpoint.info.current_dt <= fixed_dt,
                    ),
                    (None, Some(adaptive)) => {
                        let within_limits = |dt: f64| {
                            dt >= adaptive.dt_min
                                && adaptive.dt_max.is_some_and(|dt_max| dt <= dt_max)
                        };
                        (
                            within_limits(next_dt),
                            adaptive
                                .dt_max
                                .is_some_and(|dt_max| checkpoint.info.current_dt <= dt_max),
                        )
                    }
                    _ => (false, false),
                };
                if horizon_seconds.to_bits() != until_seconds.to_bits()
                    || !next_dt_matches_plan
                    || !current_dt_matches_plan
                    || checkpoint.info.accepted_step_index != step
                    || checkpoint.info.cell_count != cell_count as u64
                    || !solver_time_s.is_finite()
                    || solver_time_s < 0.0
                    || solver_time_s > until_seconds
                    || !checkpoint.info.current_dt.is_finite()
                    || checkpoint.info.current_dt <= 0.0
                    || crate::fdm::gpu::cuda::canonical_fdm_publication_time(plan, solver_time_s)
                        .to_bits()
                        != physical_time_s.to_bits()
                {
                    return Err(RunError {
                        message: "FDM CUDA checkpoint step, clock, horizon, or grid does not match this run".to_string(),
                    });
                }
                backend.restore_llg_checkpoint(&checkpoint)?;
                // Pin the restored point into this attempt before allowing a
                // further native step, so repeated crashes still have a local
                // fully validated recovery source.
                let metadata = NativeLlgCheckpointRecoveryV1::from_checkpoint(
                    &checkpoint,
                    next_dt,
                    horizon_seconds,
                );
                recovery.save_binary(step, physical_time_s, &metadata, &checkpoint.payload)?;
                recovered_solver_clock = Some((step, solver_time_s, next_dt));
            }
            None if recovery.is_resuming() => {
                return Err(RunError {
                    message: "selected FDM CUDA recovery checkpoint could not be restored".to_string(),
                });
            }
            None => {}
        }
    }
    let initial_magnetization = if skip_m_download {
        Vec::new()
    } else if reused_without_upload {
        plan.initial_magnetization.clone()
    } else {
        backend.copy_m(cell_count)?
    };
    let frozen_spins_state = if let Some(state) = accepted_frozen_state {
        crate::constraints::require_cuda_frozen_reference(&state, &initial_magnetization)?;
        Some(state)
    } else {
        plan.frozen_spins.as_ref().map(|frozen_plan| {
            fullmag_engine::FrozenSpinsState::capture_at_activation(
                frozen_plan,
                plan.active_mask.as_deref(),
                &initial_magnetization,
            )
            .map_err(|error| RunError {
                message: format!("CUDA Frozen Spins activation: {error}"),
            })
        }).transpose()?
    };
    let timestep_policy = if static_probe || direct_minimizer_control(plan.relaxation.as_ref()).is_some() {
        None
    } else {
        Some(crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fdm_cuda(plan.precision),
        )?)
    };
    let initial_dt = timestep_policy.as_ref().map(|policy| policy.initial_dt());
    let mut steps = Vec::new();
    let fdm_fft_execution = backend.fft_execution_provenance(plan)?;
    let mut provenance = ExecutionProvenance {
        execution_engine: "cuda_fdm".to_string(),
        precision: match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => "single".to_string(),
            fullmag_ir::ExecutionPrecision::Double => "double".to_string(),
        },
        demag_operator_kind: single_grid_demag_operator_kind(plan)?,
        fft_backend: if plan.enable_demag {
            Some("cuFFT".to_string())
        } else {
            None
        },
        device_name: Some(device_info.name.clone()),
        compute_capability: Some(device_info.compute_capability.clone()),
        cuda_driver_version: Some(device_info.driver_version),
        cuda_runtime_version: Some(device_info.runtime_version),
        transport_modules: crate::fdm::cpu::spin_transport::fdm_gpu_transport_execution_provenance(
            plan,
        ),
        fdm_gpu_execution_receipt: Some(initial_execution_receipt),
        fdm_gpu_observation_policy: Some(FdmGpuObservationPolicyProvenance {
            requested_contract: observation_policy.requested_contract.clone(),
            requested_quantity_ids: observation_policy.requested_quantity_ids.clone(),
            requested_min_period_s: observation_policy.requested_min_period_s,
            resolved_mode: observation_policy.native.mode.as_str().to_string(),
            resolved_quantity_mask: observation_policy.native.quantity_mask,
            resolved_stride: observation_policy.native.stride,
            executed_mode: backend.stats_policy().mode.as_str().to_string(),
            executed_quantity_mask: backend.stats_policy().quantity_mask,
            executed_stride: backend.stats_policy().stride,
        }),
        fdm_fft_execution,
        random_seed: backend.resolved_thermal_seed(),
        timestep_policy,
        executed_physics_kinds: if direct_minimizer_control(plan.relaxation.as_ref()).is_none()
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
    apply_energy_minimizer_provenance(&mut provenance, plan.relaxation.as_ref());
    if let Some(direct_minimizer) = direct_minimizer_control(plan.relaxation.as_ref()) {
        provenance.energy_minimizer_realization =
            cuda_fdm_direct_minimizer_realization(direct_minimizer.control.algorithm)
                .map(str::to_string);
    } else if plan.relaxation.is_some() {
        provenance.energy_minimizer_realization =
            Some(crate::relaxation::NATIVE_LLG_TIME_INTEGRATOR_REALIZATION.to_string());
    }
    let mut artifacts = if let Some(writer) = artifact_writer {
        ArtifactRecorder::streaming(provenance.clone(), writer)
    } else {
        ArtifactRecorder::in_memory(provenance.clone())
    };
    let default_scalar_trace = scalar_schedules.is_empty();
    let has_active_regional_drive_energy = plan_has_active_regional_drive_energy(plan);
    let drive_event_schedule = cuda_drive_event_schedule(plan, until_seconds);
    let mut field_capture_ledger = CudaFieldCaptureLedger::default();
    let mut magnetization_cache = StepMagnetizationCache::default();
    let mut latest_stats: Option<StepStats> = None;
    let mut current_time = recovered_solver_clock.map_or(0.0, |(_, time_s, _)| time_s);
    let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut last_preview_revision: Option<u64> = None;
    let mut cancelled = false;
    let mut numerical_stagnation = false;
    let mut direct_minimizer_torque_confirmed = false;
    let mut direct_minimizer_ran = false;
    let initial_stats_full = observation_policy.native.mode == NativeStatsMode::Control
        || observation_policy.native.mode == NativeStatsMode::Full
        || default_scalar_trace
        || !scalar_schedules.is_empty()
        || live.is_some();
    let mut current_stats = if initial_stats_full {
        backend.snapshot_step_stats_with_policy(plan.grid.cells, NativeStatsPolicy::full(1))?
    } else {
        backend.snapshot_step_stats(plan.grid.cells)?
    };
    ensure_single_object_scalars(&mut current_stats, "free");
    if let Some((step, time_s, _)) = recovered_solver_clock {
        if current_stats.step != step || current_stats.time.to_bits() != time_s.to_bits() {
            return Err(RunError {
                message: "restored FDM CUDA backend clock disagrees with its checkpoint".to_string(),
            });
        }
        // A terminal checkpoint completes from this verified native endpoint.
        latest_stats = Some(current_stats.clone());
    }
    let mut last_policy_snapshot_step: Option<u64> = Some(current_stats.step);
    let mut last_full_snapshot_step: Option<u64> =
        initial_stats_full.then_some(current_stats.step);
    if output_clock.is_mechanical() {
        // Field jobs carry the CUDA solver clock separately from their published time.
        artifacts.start_field_schedule(
            current_time, output_clock.at_origin(super::canonical_fdm_publication_time(plan, current_time)),
        )?;
    }
    capture_initial_cuda_fields(
        &backend,
        plan,
        cell_count,
        &current_stats,
        &mut field_schedules,
        &mut field_capture_ledger,
        &mut artifacts,
    )?;
    let mut initial_scalar_stats =
        if artifacts.accepted_step_table_due(current_stats.step) && !initial_stats_full {
            let mut table_stats = backend.snapshot_step_stats_with_policy(
                plan.grid.cells,
                NativeStatsPolicy::full(1),
            )?;
            ensure_single_object_scalars(&mut table_stats, "free");
            table_stats
        } else {
            current_stats.clone()
        };
    if !initial_magnetization.is_empty() {
        backend.apply_average_m_to_step_stats_from_values(
            &mut initial_scalar_stats,
            &initial_magnetization,
        );
        if has_active_regional_drive_energy {
            apply_regional_drive_energy(plan, &mut initial_scalar_stats, &initial_magnetization);
        }
    } else {
        let [mx, my, mz] = backend.average_magnetization()?;
        initial_scalar_stats.mx = mx;
        initial_scalar_stats.my = my;
        initial_scalar_stats.mz = mz;
        ensure_single_object_scalars(&mut initial_scalar_stats, "free");
    }
    if track_vortex_during_run {
        let vc = backend.snapshot_mtj_observables_v1(false, true)?.1;
        current_stats.vortex_core = vc.clone();
        initial_scalar_stats.vortex_core = vc;
    }
    if let Some(request) = plan.time_stage.static_field_probe {
        use fullmag_ir::StaticFieldQuantityIR as Quantity;
        let measurement = match request.quantity {
            Quantity::Demag => backend.copy_h_demag(cell_count),
            Quantity::Exchange => backend.copy_h_ex(cell_count),
            Quantity::External => backend.copy_h_ext(cell_count),
            Quantity::Effective => backend.copy_h_eff(cell_count),
        }.and_then(|values| crate::static_field_probe::fdm(plan, &values));
        let measurement = receipt_lifecycle.finalize_after_outcome(
            &backend, &mut provenance, Some(&mut artifacts), measurement,
        )?;
        // The native clock is stage-local. Publish exactly one observation at
        // the physical origin, with no accepted integrator interval.
        let stats = super::canonical_fdm_publication_stats(plan, initial_scalar_stats);
        let snapshot = accepted_state_artifact(
            ObservationClock {
                accepted_step: stats.step,
                time_seconds: stats.time,
                dt_seconds: None,
            },
            &initial_magnetization,
        )?;
        let mut run = crate::static_field_probe::finish(
            measurement, stats, initial_magnetization, artifacts,
        )?;
        run.auxiliary_artifacts.push(snapshot);
        return Ok(run);
    }
    record_cuda_initial_scalar(
        plan,
        &initial_scalar_stats,
        default_scalar_trace,
        &mut scalar_schedules,
        &mut steps,
        &mut artifacts,
    )?;
    // The initial state is already resident on the native backend. Publish
    // it before advancing so a pre-registered monitor sees the same t=0
    // state as the scientific field writer.
    if live.as_ref().is_some_and(|consumer| consumer.initial_snapshot) {
        let values = if initial_magnetization.is_empty() {
            backend.copy_m(cell_count)?
        } else {
            initial_magnetization.clone()
        };
        let stats = super::canonical_fdm_publication_stats(plan, initial_scalar_stats.clone());
        let update = StepUpdate {
            stats,
            coupled_checkpoint: None,
            grid: plan.grid.cells,
            fem_mesh_generation_id: None,
            magnetization: Some(flatten_vectors(&values)),
            magnetization_carrier: None,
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
        };
        if let Some(consumer) = live.as_mut() {
            if (consumer.on_step)(update) != StepAction::Continue {
                cancelled = true;
            }
        }
    }
    let mut live_observations = live
        .as_ref()
        .filter(|_| enable_async_preview_pool)
        .map(|_| {
            if gpu_transport.is_some()
                && direct_minimizer_control(plan.relaxation.as_ref()).is_none()
            {
                FdmLiveObservationScheduler::new_with_gpu_m1_transport(plan, plan.grid.cells)
            } else {
                FdmLiveObservationScheduler::new(plan, plan.grid.cells)
            }
        });
    // The accepted observer does not consume continuation checkpoints. The
    // stage handoff is published once, after the terminal sample is drained.
    let mut final_frozen_checkpoint = if terminal.is_none() {
        frozen_spins_checkpoint_value(
            plan, frozen_spins_state.as_ref(), &initial_magnetization,
            current_stats.step, current_stats.time, current_stats.dt,
        )?
    } else {
        None
    };

    let mut any_fsal_reused = false;
    if let Some(direct_minimizer) = direct_minimizer_control(plan.relaxation.as_ref()) {
        direct_minimizer_ran = true;
        magnetization_cache.invalidate();
        last_policy_snapshot_step = None;
        last_full_snapshot_step = None;
        let outcome = crate::fdm::gpu::cuda::direct_minimizer::execute_direct_minimizer(
            &mut backend,
            plan,
            cell_count,
            direct_minimizer,
            current_stats.clone(),
            live.as_mut(),
            &mut super::direct_minimizer::DirectMinimizerOutputs {
                artifacts: &mut artifacts,
                steps: &mut steps,
                capture_ledger: &mut field_capture_ledger,
                gpu_transport: gpu_transport.as_mut(),
            },
            &mut energy_plateau,
            last_preview_revision,
            live_observations.as_mut(),
            track_vortex_during_run,
        )?;
        latest_stats = outcome.latest_stats;
        if let Some(stats) = latest_stats.clone() {
            current_stats = stats;
        }
        cancelled = outcome.cancelled;
        direct_minimizer_torque_confirmed = outcome.torque_confirmed;
        numerical_stagnation = outcome.numerical_stagnation;
    } else {
        let mut dt = recovered_solver_clock
            .map(|(_, _, next_dt)| next_dt)
            .or(initial_dt)
            .expect("LLG execution requires a resolved timestep policy");
        let mut last_live_stats_snapshot: Option<Instant> = None;
        let mut prev_fsal_saved = backend.fsal_rhs_evaluations_saved();
        while current_time < until_seconds && !cancelled {
            let reached_end = match output_clock {
                // Only an accepted step can round to a mechanical endpoint.
                FieldScheduleClock::Mechanics(_) => false,
                FieldScheduleClock::Solver if use_adaptive_batch => false,
                FieldScheduleClock::Solver => current_time > 0.0 && until_seconds - current_time
                    <= (until_seconds.abs() * 1.0e-12).min(OUTPUT_TIME_TOLERANCE),
            };
            if reached_end {
                break;
            }
            if use_adaptive_batch {
                let (target_time, requested_limit) = adaptive_batch_target(
                    output_clock,
                    current_time,
                    dt,
                    until_seconds,
                    &scalar_schedules,
                    &field_schedules,
                );
                let target_time = cap_cuda_target_to_drive_event(
                    plan,
                    current_time,
                    target_time,
                    &drive_event_schedule,
                );
                let policy = plan.adaptive_timestep.as_ref().expect("adaptive batch policy");
                // Output deadlines limit batch size. Only the physical stage
                // endpoint may shorten an RK45 attempt below dt_min.
                let batch = if until_seconds - current_time < policy.dt_min {
                    if plan.integrator != Some(fullmag_ir::IntegratorChoice::Rk45) {
                        return Err(RunError {
                            message: "FDM CUDA RK23 physical endpoint is below dt_min".into(),
                        });
                    }
                    backend.step_rk45_stage_end(dt, until_seconds)?
                } else {
                    // A nearby output deadline cannot authorize a subminimum
                    // integration step. Advance to a legal accepted state and
                    // publish the due output there. Otherwise target the output
                    // boundary directly, keeping the final-stage exception separate.
                    let native_target = if target_time - current_time >= policy.dt_min {
                        target_time
                    } else {
                        until_seconds
                    };
                    // Even a one-ULP overshoot must be clipped before submission.
                    // Both target choices above leave at least dt_min.
                    let dt = dt.min(native_target - current_time);
                    let limit = adaptive_batch_limit(
                        output_clock, policy, current_time, dt, target_time, native_target,
                        requested_limit,
                    );
                    backend.step_adaptive_batch_interruptible(dt, native_target, limit, None)?
                };
                let Some(batch) = batch else {
                    continue;
                };
                let terminal = *batch
                    .last()
                    .expect("native batch is validated as non-empty");
                if output_clock.is_mechanical() && plan.time_stage.start_time_s != 0.0 {
                    let mut previous = current_time;
                    for step in &batch {
                        check_mechanical_publication_time(plan, previous, step.time)?;
                        previous = step.time;
                    }
                }
                let (accepted_time, reached_target) = accepted_batch_clock(
                    output_clock, current_time, terminal.time, terminal.dt, target_time, until_seconds,
                    scalar_schedules.iter().chain(&field_schedules),
                )?;
                current_time = accepted_time;
                dt = terminal.suggested_next_dt;

                let observation_due = requested_limit == 1 || reached_target;
                if !observation_due {
                    continue;
                }
                let mut stats = backend.snapshot_step_stats(plan.grid.cells)?;
                if output_clock.is_mechanical() {
                    stats.time = current_time;
                }
                stats.max_error = adaptive_max_error(plan.adaptive_timestep.as_ref());
                stats.error_estimate = Some(backend.reported_terminal_adaptive_error()?);
                stats.rejected_attempts = terminal.rejected_attempts;
                stats.dt_suggested = Some(terminal.suggested_next_dt);
                ensure_single_object_scalars(&mut stats, "free");
                last_policy_snapshot_step = Some(stats.step);
                if observation_policy.native.mode == NativeStatsMode::Full
                    || observation_policy.native.quantity_mask
                        == fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_ALL
                {
                    last_full_snapshot_step = Some(stats.step);
                }
                latest_stats = Some(stats.clone());
                current_stats = stats.clone();
                let mut sampled_stats = stats.clone();
                let batch_scalar_due = scalar_schedules
                    .iter()
                    .any(|schedule| output_clock.output_due(schedule, stats.time));
                if batch_scalar_due || has_active_regional_drive_energy {
                    let magnetization = magnetization_cache
                        .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                    if has_active_regional_drive_energy {
                        apply_regional_drive_energy(plan, &mut sampled_stats, magnetization);
                    }
                }
                record_cuda_due_outputs(
                    &backend,
                    plan,
                    cell_count,
                    &sampled_stats,
                    magnetization_cache.get_for_step(stats.step),
                    None,
                    &mut scalar_schedules,
                    &mut field_schedules,
                    &mut steps,
                    &mut field_capture_ledger,
                    &mut artifacts,
                    gpu_transport.as_mut(),
                    track_vortex_during_run,
                )?;
                continue;
            }
            if let Some(live) = live.as_mut() {
                if let Some(display_selection) = live.display_selection.map(|get| get()) {
                    let preview_due = display_refresh_due(
                        last_preview_revision,
                        &display_selection,
                        current_stats.step,
                    );
                    let preview_targets_global_scalar =
                        display_is_global_scalar(&display_selection);
                    let mut observation_publication = live_observations.as_mut().map(|scheduler| {
                        scheduler.observe_with_gpu_m1_transport(
                            &backend,
                            &display_selection,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                            gpu_transport.as_ref(),
                        )
                    });
                    let (preview_field, cached_preview_fields) =
                        if let Some(publication) = observation_publication.as_mut() {
                            publication.apply_to_stats(&mut current_stats);
                            (
                                publication.preview_field.take(),
                                publication.cached_preview_fields.take(),
                            )
                        } else {
                            (None, None)
                        };
                    let action = (live.on_step)(StepUpdate {
                        coupled_checkpoint: final_frozen_checkpoint.clone(),
                        stats: super::canonical_fdm_publication_stats(plan, current_stats.clone()),
                        grid: live.grid,
                        fem_mesh_generation_id: None,
                        magnetization: None,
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
                        last_preview_revision = Some(display_selection.revision);
                    }
                    if action == StepAction::Stop {
                        mark_cuda_cancelled_preserving_accepted(
                            &mut latest_stats,
                            &current_stats,
                            &mut cancelled,
                        );
                        break;
                    }
                }
            }

            let dt_step = cap_cuda_step_to_drive_event(
                plan,
                current_time,
                dt.min(until_seconds - current_time),
                &drive_event_schedule,
            );
            if output_clock.is_mechanical() {
                crate::schedules::check_mechanical_interval(
                    plan, current_time, dt_step, dt_step == until_seconds - current_time,
                )?;
            }
            let interrupt_requested = live
                .as_ref()
                .and_then(|consumer| consumer.interrupt_requested);
            // Keep the original proposal and the physical endpoint separate.
            // A drive can disable batching even for a prescribed-strain run.
            let short_endpoint = plan.elastodynamics.as_ref().is_none_or(|elasto| {
                    elasto.mode == fullmag_ir::FdmMechanicalModeIR::PrescribedStrain
                })
                && plan.integrator == Some(fullmag_ir::IntegratorChoice::Rk45)
                && plan.adaptive_timestep.as_ref().is_some_and(|p| dt_step < p.dt_min)
                && dt_step == until_seconds - current_time;
            let step = if short_endpoint {
                backend.step_single(dt, Some(until_seconds), interrupt_requested)?
            } else {
                backend.step_interruptible(dt_step, interrupt_requested)?
            };
            let Some(mut stats) = resolve_interruptible_cuda_step(
                step,
                &mut latest_stats,
                &current_stats,
                &mut cancelled,
            ) else {
                // The interrupted attempt rolled back. Finalize from the
                // backend's last accepted magnetization instead of retrying it.
                break;
            };
            if let Some(session) = gpu_transport.as_mut() {
                session.observe_bound_llg_accepted_step().map_err(|error| RunError {
                    message: format!(
                        "observing accepted public GPU M1 step failed: {error}"
                    ),
                })?;
            }
            // Adaptive integrators return the controller's next step size with
            // the accepted step; snapshots below replace `stats` and drop it.
            if let Some(next_dt) = stats.dt_suggested {
                dt = next_dt;
            }
            let fsal_saved_now = backend.fsal_rhs_evaluations_saved();
            let step_fsal_reused = fsal_saved_now > prev_fsal_saved;
            prev_fsal_saved = fsal_saved_now;
            any_fsal_reused |= step_fsal_reused;
            stats.fsal_reused = step_fsal_reused;
            if output_clock.is_mechanical() {
                stats.time = crate::schedules::accepted_mechanical_time(
                    current_time, stats.time, stats.dt, until_seconds,
                )?;
                check_mechanical_publication_time(plan, current_time, stats.time)?;
            }
            let due_scalar_row = scalar_schedules
                .iter()
                .any(|schedule| output_clock.output_due(schedule, stats.time));
            let stage_table_due = artifacts.accepted_step_table_due(stats.step);
            let native_relaxation_control = plan.relaxation.is_some()
                && observation_policy.native.mode == NativeStatsMode::Control;
            // Requested/None native policies never fill energies or torque in
            // the step itself; such a step returns them as zeros. A scheduled
            // scalars.csv / tableautosave row and a bounded wall-clock live
            // tick therefore upgrade to a single full(1) snapshot, and
            // unobserved steps are not labelled physical live measurements.
            let live_stats_interval_elapsed = live.is_some()
                && last_live_stats_snapshot
                    .is_none_or(|last| last.elapsed() >= LIVE_STATS_SNAPSHOT_INTERVAL);
            let (snapshot_plan, live_stats_due) = plan_cuda_step_stats_snapshot(
                observation_policy.native,
                plan.relaxation.is_some(),
                due_scalar_row,
                live.is_some(),
                live_stats_interval_elapsed,
            );
            let accepted_time = stats.time;
            let mut stats_snapshotted_this_step = false;
            let mut full_stats_snapshotted_this_step = false;
            match snapshot_plan {
                CudaStepStatsSnapshotPlan::Full => {
                    let observed = backend.snapshot_step_stats_with_policy(
                        plan.grid.cells,
                        NativeStatsPolicy::full(1),
                    )?;
                    stats = merge_snapshot_preserving_step_telemetry(&stats, observed);
                    stats_snapshotted_this_step = true;
                    full_stats_snapshotted_this_step = true;
                    last_policy_snapshot_step = Some(stats.step);
                    last_full_snapshot_step = Some(stats.step);
                    if live_stats_due {
                        last_live_stats_snapshot = Some(Instant::now());
                    }
                }
                CudaStepStatsSnapshotPlan::Policy => {
                    let observed = backend.snapshot_step_stats(plan.grid.cells)?;
                    stats = merge_snapshot_preserving_step_telemetry(&stats, observed);
                    stats_snapshotted_this_step = true;
                    last_policy_snapshot_step = Some(stats.step);
                    if native_policy_populates_full_stats(observation_policy.native) {
                        full_stats_snapshotted_this_step = true;
                        last_full_snapshot_step = Some(stats.step);
                        if live_stats_due {
                            last_live_stats_snapshot = Some(Instant::now());
                        }
                    }
                }
                CudaStepStatsSnapshotPlan::None => {}
            }
            // A native snapshot must not undo mechanical stage-end rounding.
            if output_clock.is_mechanical() {
                stats.time = accepted_time;
            }
            let step_stats_observed = !matches!(
                observation_policy.native.mode,
                NativeStatsMode::Requested | NativeStatsMode::None
            ) || stats_snapshotted_this_step;
            let live_stats_complete = live_step_stats_complete(
                observation_policy.native,
                full_stats_snapshotted_this_step,
            );
            ensure_single_object_scalars(&mut stats, "free");
            current_time = stats.time;
            latest_stats = Some(stats.clone());
            current_stats = stats.clone();
            if !step_stats_observed || (live.is_some() && !live_stats_complete) {
                // The next loop iteration publishes these stats to the live
                // consumer before it steps; unobserved or narrow/STATS_NONE
                // partial rows must not read as a full live measurement.
                current_stats.kind = fullmag_quantities::StepDataKind::LegacyUnclassified;
            }
            let mut sampled_stats = stats.clone();
            if !step_stats_observed {
                sampled_stats.kind = fullmag_quantities::StepDataKind::LegacyUnclassified;
            }
            if due_scalar_row {
                if has_active_regional_drive_energy {
                    let magnetization = magnetization_cache
                        .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                    if !stats_snapshotted_this_step {
                        apply_average_m_to_step_stats_with_active_mask(
                            &mut sampled_stats,
                            magnetization,
                            plan.active_mask.as_deref(),
                            plan.material.ms_field.as_deref(),
                        );
                    }
                    apply_regional_drive_energy(plan, &mut sampled_stats, magnetization);
                } else {
                    if !stats_snapshotted_this_step {
                        let [mx, my, mz] = backend.average_magnetization()?;
                        sampled_stats.mx = mx;
                        sampled_stats.my = my;
                        sampled_stats.mz = mz;
                    }
                    split_native_regional_drive_energy(&mut sampled_stats, 0.0);
                }
            }
            if let Some(live) = live.as_mut() {
                let heavy_payload_due = live.field_cadence.heavy_payload_due_at(stats.step, (plan.relaxation.is_none()
                    && stats.is_physical_observation()).then(|| super::canonical_fdm_publication_time(plan, stats.time)));
                if heavy_payload_due && !due_scalar_row {
                    let magnetization = magnetization_cache
                        .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                    if !stats_snapshotted_this_step {
                        apply_average_m_to_step_stats_with_active_mask(
                            &mut sampled_stats,
                            magnetization,
                            plan.active_mask.as_deref(),
                            plan.material.ms_field.as_deref(),
                        );
                    }
                    if has_active_regional_drive_energy {
                        apply_regional_drive_energy(plan, &mut sampled_stats, magnetization);
                    }
                }
                let display_selection = live.display_selection.map(|get| get());
                let preview_due = display_selection
                    .as_ref()
                    .map(|selection| {
                        display_refresh_due(last_preview_revision, selection, stats.step)
                    })
                    .unwrap_or(false);
                let preview_targets_global_scalar = display_selection
                    .as_ref()
                    .is_some_and(display_is_global_scalar);
                // A texture sample needs a qualified physical observation even
                // when the UI's normal statistics snapshot is wall-throttled.
                let texture_sample_due = heavy_payload_due
                    && crate::live_field_cadence::live_texture_due_at(
                        (plan.relaxation.is_none() && stats.is_physical_observation())
                            .then(|| super::canonical_fdm_publication_time(plan, stats.time))
                    );
                if ((preview_due && preview_targets_global_scalar) || texture_sample_due)
                    && !native_relaxation_control
                {
                    if !full_stats_snapshotted_this_step {
                        let needs_full_live_policy =
                            !native_policy_populates_full_stats(observation_policy.native);
                        let observed = if needs_full_live_policy {
                            backend.snapshot_step_stats_with_policy(
                                plan.grid.cells,
                                NativeStatsPolicy::full(1),
                            )?
                        } else {
                            backend.snapshot_step_stats(plan.grid.cells)?
                        };
                        stats = merge_snapshot_preserving_step_telemetry(&stats, observed);
                        full_stats_snapshotted_this_step = true;
                        last_policy_snapshot_step = Some(stats.step);
                        last_full_snapshot_step = Some(stats.step);
                        last_live_stats_snapshot = Some(Instant::now());
                        ensure_single_object_scalars(&mut stats, "free");
                        sampled_stats = stats.clone();
                        latest_stats = Some(stats.clone());
                        current_stats = stats.clone();
                        if has_active_regional_drive_energy {
                            let magnetization = magnetization_cache
                                .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                            apply_regional_drive_energy(plan, &mut sampled_stats, magnetization);
                        } else {
                            split_native_regional_drive_energy(&mut sampled_stats, 0.0);
                        }
                    } else if has_active_regional_drive_energy
                        && !due_scalar_row
                        && !heavy_payload_due
                    {
                        let magnetization = magnetization_cache
                            .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                        apply_regional_drive_energy(plan, &mut sampled_stats, magnetization);
                    }
                }
                // Gate frozen-spins live checkpoint copies on observation/live
                // cadence and share `magnetization_cache` with all other step
                // consumers instead of copying `m` on every solver step.
                if frozen_spins_live_checkpoint_due(
                    terminal.is_some(),
                    true,
                    frozen_spins_state.is_some(),
                    due_scalar_row,
                    live_stats_due,
                    heavy_payload_due,
                    preview_due,
                ) {
                    let frozen_magnetization = magnetization_cache
                        .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                    final_frozen_checkpoint = frozen_spins_checkpoint_value(
                        plan,
                        frozen_spins_state.as_ref(),
                        frozen_magnetization,
                        stats.step,
                        stats.time,
                        stats.dt,
                    )?;
                }
                let magnetization = if heavy_payload_due {
                    let cached = magnetization_cache
                        .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                    Some(flatten_vectors(cached))
                } else {
                    None
                };
                let mut observation_publication =
                    display_selection.as_ref().and_then(|display_selection| {
                        live_observations.as_mut().map(|scheduler| {
                            scheduler.observe_with_gpu_m1_transport(
                                &backend,
                                display_selection,
                                stats.step,
                                stats.time,
                                stats.dt,
                                gpu_transport.as_ref(),
                            )
                        })
                    });
                let (preview_field, scheduler_cached_preview_fields) =
                    if let Some(publication) = observation_publication.as_mut() {
                        publication.apply_to_stats(&mut sampled_stats);
                        (
                            publication.preview_field.take(),
                            publication.cached_preview_fields.take(),
                        )
                    } else {
                        (None, None)
                    };
                let full_fields_due =
                    heavy_payload_due && live.field_cadence.publishes_full_catalog();
                let cached_preview_fields = if full_fields_due {
                    let capture_started = Instant::now();
                    let config_revision = display_selection
                        .as_ref()
                        .map(|selection| selection.revision)
                        .unwrap_or(0);
                    let mut fields = match capture_full_active_cuda_fields(
                        &backend,
                        plan,
                        live.grid,
                        sampled_stats.step,
                        sampled_stats.time,
                        config_revision,
                        magnetization_cache.get_for_step(stats.step),
                    ) {
                        Ok(fields) => fields,
                        Err(error) => {
                            let source_step = sampled_stats.step;
                            mark_full_fields_materialization_error(
                                &mut sampled_stats,
                                plan,
                                source_step,
                                config_revision,
                                &error.message,
                            );
                            Vec::new()
                        }
                    };
                    if let Some(transport) = gpu_transport.as_ref() {
                        match capture_demanded_gpu_m1_previews(
                            plan, transport, &sampled_stats, config_revision,
                        ) {
                            Ok(mut transport_fields) if !transport_fields.is_empty() => {
                                // Keep the displayed transport fields first if the worker
                                // needs to trim the overall live frame to its write budget.
                                transport_fields.append(&mut fields);
                                fields = transport_fields;
                            }
                            Ok(_) => {}
                            Err(error) => eprintln!(
                                "[fullmag-runner] CUDA M1 live observation: {}",
                                error.message
                            ),
                        }
                    }
                    mark_full_fields_materialized(&mut sampled_stats, &fields);
                    if let Some(mut scheduler_fields) = scheduler_cached_preview_fields {
                        scheduler_fields.retain(|scheduled| {
                            !fields.iter().any(|full| full.quantity == scheduled.quantity)
                        });
                        fields.extend(scheduler_fields);
                    }
                    sampled_stats.cached_preview_wall_time_ns = sampled_stats
                        .cached_preview_wall_time_ns
                        .saturating_add(capture_started.elapsed().as_nanos() as u64);
                    (!fields.is_empty()).then_some(fields)
                } else {
                    scheduler_cached_preview_fields
                };
                let live_stats_ready = live_step_stats_complete(
                    observation_policy.native,
                    full_stats_snapshotted_this_step,
                );
                let mut live_stats = sampled_stats.clone();
                if !live_stats_ready {
                    live_stats.kind = fullmag_quantities::StepDataKind::LegacyUnclassified;
                }
                let action = (live.on_step)(StepUpdate {
                    coupled_checkpoint: final_frozen_checkpoint.clone(),
                    stats: super::canonical_fdm_publication_stats(plan, live_stats),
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
                    scalar_row_due: (due_scalar_row && live_stats_ready)
                        || (preview_due && preview_targets_global_scalar),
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
                if action == StepAction::Stop {
                    cancelled = true;
                }
            }
            if cancelled {
                if let Some(recovery) = solver_recovery.as_ref() {
                    save_cuda_llg_step_checkpoint(
                        &backend,
                        recovery,
                        plan,
                        &stats,
                        dt,
                        until_seconds,
                        cell_count,
                    )?;
                }
                break;
            }
            let stage_table_stats = if stage_table_due {
                // A stage table row always uses a full artifact snapshot, even
                // when a narrower OutputIR row is due at the same accepted state.
                // Reuse the full snapshot if one was already taken on this step.
                let mut table_stats = if full_stats_snapshotted_this_step {
                    stats.clone()
                } else {
                    let mut table_stats = backend.snapshot_step_stats_with_policy(
                        plan.grid.cells,
                        NativeStatsPolicy::full(1),
                    )?;
                    ensure_single_object_scalars(&mut table_stats, "free");
                    table_stats
                };
                if has_active_regional_drive_energy {
                    let magnetization = magnetization_cache
                        .get_or_load_for_step(stats.step, || backend.copy_m(cell_count))?;
                    apply_regional_drive_energy(plan, &mut table_stats, magnetization);
                } else {
                    split_native_regional_drive_energy(&mut table_stats, 0.0);
                }
                Some(table_stats)
            } else {
                None
            };
            record_cuda_due_outputs(
                &backend,
                plan,
                cell_count,
                &sampled_stats,
                magnetization_cache.get_for_step(stats.step),
                stage_table_stats,
                &mut scalar_schedules,
                &mut field_schedules,
                &mut steps,
                &mut field_capture_ledger,
                &mut artifacts,
                gpu_transport.as_mut(),
                track_vortex_during_run,
            )?;
            if let Some(recovery) = solver_recovery.as_ref().filter(|recovery| recovery.due()) {
                save_cuda_llg_step_checkpoint(
                    &backend,
                    recovery,
                    plan,
                    &stats,
                    dt,
                    until_seconds,
                    cell_count,
                )?;
            }
            let energy_plateau_range = if native_relaxation_control && !due_scalar_row {
                energy_plateau.range()
            } else {
                energy_plateau.record(stats.e_total)
            };
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()),
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }
    }

    let has_accepted_step_table = artifacts.has_accepted_step_table();
    let needs_terminal_table_stats = has_accepted_step_table || !scalar_schedules.is_empty();
    let terminal_step = latest_stats
        .as_ref()
        .map(|stats| stats.step)
        .unwrap_or(current_stats.step);
    if latest_stats.is_some() {
        if let Some(use_full_terminal_policy) = terminal_cuda_stats_refresh_policy(
            observation_policy.native,
            needs_terminal_table_stats,
            default_scalar_trace,
            live.is_some(),
            direct_minimizer_control(plan.relaxation.as_ref()).is_some(),
            terminal_step,
            last_policy_snapshot_step,
            last_full_snapshot_step,
        ) {
            let mut final_stats = if use_full_terminal_policy {
                backend.snapshot_step_stats_with_policy(
                    plan.grid.cells,
                    NativeStatsPolicy::full(1),
                )?
            } else {
                backend.snapshot_step_stats(plan.grid.cells)?
            };
            if output_clock.is_mechanical() && !direct_minimizer_ran {
                final_stats.time = current_time;
            }
            ensure_single_object_scalars(&mut final_stats, "free");
            latest_stats = Some(final_stats.clone());
        }
    }

    let final_magnetization = if skip_m_download {
        Vec::new()
    } else if let Some(cached) = magnetization_cache.take_for_step(terminal_step) {
        cached
    } else if terminal_step == 0 && !direct_minimizer_ran {
        initial_magnetization.clone()
    } else {
        backend.copy_m(cell_count)?
    };
    if let Some(final_stats) = latest_stats.as_mut() {
        final_stats.fsal_reused |= any_fsal_reused;
        if !final_magnetization.is_empty() {
            apply_average_m_to_step_stats_with_active_mask(
                final_stats,
                &final_magnetization,
                plan.active_mask.as_deref(),
                plan.material.ms_field.as_deref(),
            );
            if has_active_regional_drive_energy {
                apply_regional_drive_energy(plan, final_stats, &final_magnetization);
            }
        } else {
            let [mx, my, mz] = backend.average_magnetization()?;
            final_stats.mx = mx;
            final_stats.my = my;
            final_stats.mz = mz;
            ensure_single_object_scalars(final_stats, "free");
        }
    }
    let accepted_state_snapshot = if !skip_m_download
        && plan.spin_transport_plans.is_empty()
        && plan.fdm_gpu_charge_transports.is_empty()
        && (plan.frozen_spins.is_none() || terminal.is_some())
        && plan.temperature.unwrap_or(0.0) <= 0.0
        && plan.thermal_seed_config.is_none()
    {
        let stats = latest_stats.as_ref().ok_or_else(|| RunError {
            message: "completed CUDA FDM run has no accepted terminal clock".to_string(),
        })?;
        Some(accepted_state_artifact(
            super::canonical_fdm_publication_clock(plan, stats),
            &final_magnetization,
        )?)
    } else {
        None
    };

    record_cuda_final_outputs(
        &backend,
        plan,
        cell_count,
        latest_stats.clone(),
        &scalar_schedules,
        &field_schedules,
        &mut steps,
        &mut field_capture_ledger,
        &mut artifacts,
        gpu_transport.as_mut(),
        track_vortex_any,
    )?;

    let terminal_capture = latest_stats
        .clone()
        .unwrap_or_else(|| current_stats.clone());
    let terminal_frozen_child = if terminal.is_some() {
        frozen_spins_checkpoint(
            plan, frozen_spins_state.as_ref(), &final_magnetization,
            terminal_capture.step, terminal_capture.time, terminal_capture.dt,
        )?
    } else {
        final_frozen_checkpoint = frozen_spins_checkpoint_value(
            plan, frozen_spins_state.as_ref(), &final_magnetization,
            terminal_capture.step, terminal_capture.time, terminal_capture.dt,
        )?;
        None
    };
    let mut terminal_stats = terminal_capture;
    let terminal_display_state = live
        .as_ref()
        .and_then(|consumer| consumer.display_selection.map(|get| get()))
        .unwrap_or_default();
    let terminal_publication_time =
        super::canonical_fdm_publication_time(plan, terminal_stats.time);
    let mut terminal_spin_preview_field = None;
    let mut terminal_spin_cached_fields = Vec::new();
    if let Some(scheduler) = live_observations.as_mut() {
        let mut publication = scheduler.finish_with_gpu_m1_transport(
            &backend,
            &terminal_display_state,
            terminal_stats.step,
            terminal_stats.time,
            terminal_stats.dt,
            gpu_transport.as_ref(),
        );
        publication.apply_to_stats(&mut terminal_stats);
        let is_exact_terminal_spin_field = |field: &LivePreviewField| {
            GPU_M1_LIVE_PREVIEW_FIELDS.contains(&field.quantity.as_str())
                && field.source_step == terminal_stats.step
                && field
                    .source_time_seconds
                    .is_some_and(|time| time.to_bits() == terminal_publication_time.to_bits())
        };
        terminal_spin_preview_field = publication
            .preview_field
            .take()
            .filter(&is_exact_terminal_spin_field);
        terminal_spin_cached_fields = publication
            .cached_preview_fields
            .take()
            .unwrap_or_default()
            .into_iter()
            .filter(is_exact_terminal_spin_field)
            .collect();
        // Terminal accepted-field fragments are a durable observation stream.
        // Keep its display-only fields on a separate callback below.
        if latest_stats.is_some() {
            latest_stats = Some(terminal_stats.clone());
        }
    }
    if let Some(live) = live.as_mut() {
        let config_revision = live
            .display_selection
            .map(|get| get())
            .map(|selection| selection.revision)
            .unwrap_or(0);
        let quantities = field_materialization_quantity_ids();
        let quantities = active_fdm_preview_quantities(
            crate::dispatch::FdmEngine::CudaFdm,
            plan,
            &quantities,
        );
        for quantity in &quantities {
            terminal_stats
                .field_materialization_states
                .retain(|status| status.quantity != *quantity);
            terminal_stats.field_materialization_states.push(
                LiveFieldMaterializationStatus {
                    quantity: (*quantity).to_string(),
                    source_step: terminal_stats.step,
                    request_revision: config_revision,
                    state: LiveFieldMaterializationState::Pending,
                    error: None,
                },
            );
        }
        let terminal_magnetization = flatten_vectors(&final_magnetization);
        for quantity in &quantities {
            let capture_started = Instant::now();
            let cached_preview_fields = match capture_one_active_cuda_field(
                &backend,
                plan,
                live.grid,
                terminal_stats.step,
                terminal_stats.time,
                config_revision,
                &final_magnetization,
                quantity,
            ) {
                Ok(field) => {
                    mark_full_fields_materialized(
                        &mut terminal_stats,
                        std::slice::from_ref(&field),
                    );
                    Some(vec![field])
                }
                Err(error) => {
                    eprintln!(
                        "[fullmag-runner] CUDA FDM terminal observation quantity {}: {}",
                        quantity, error.message
                    );
                    let source_step = terminal_stats.step;
                    mark_field_materialization_error(
                        &mut terminal_stats,
                        quantity,
                        source_step,
                        config_revision,
                        &error.message,
                    );
                    None
                }
            };
            let capture_wall_time_ns = capture_started.elapsed().as_nanos() as u64;
            let field_copy_bytes = cached_preview_fields
                .as_ref()
                .and_then(|fields| fields.first())
                .map_or(0, |field| (field.vector_field_values.len() as u64).saturating_mul(8));
            let magnetization_bytes = (terminal_magnetization.len() as u64).saturating_mul(8);
            terminal_stats.field_copy_bytes = terminal_stats
                .field_copy_bytes
                .saturating_add(magnetization_bytes)
                .saturating_add(field_copy_bytes);
            terminal_stats.field_copy_wall_time_ns = terminal_stats
                .field_copy_wall_time_ns
                .saturating_add(capture_wall_time_ns);
            terminal_stats.cached_preview_wall_time_ns = terminal_stats
                .cached_preview_wall_time_ns
                .saturating_add(capture_wall_time_ns);

            let action = (live.on_step)(StepUpdate {
                coupled_checkpoint: final_frozen_checkpoint.clone(),
                stats: super::canonical_fdm_publication_stats(plan, terminal_stats.clone()),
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
                scalar_row_due: false,
                terminal_field_snapshot: true,
                finished: false,
                magnetization_carrier: None,
            });
            if action == StepAction::Stop {
                cancelled = true;
            }
        }
        // The terminal field fragments reset the consumer's field cache.
        // Append the exact display observation after the last reset.
        if terminal_spin_preview_field.is_some() || !terminal_spin_cached_fields.is_empty() {
            let action = (live.on_step)(StepUpdate {
                coupled_checkpoint: None,
                stats: super::canonical_fdm_publication_stats(plan, terminal_stats.clone()),
                grid: live.grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field: terminal_spin_preview_field,
                cached_preview_fields: (!terminal_spin_cached_fields.is_empty())
                    .then_some(terminal_spin_cached_fields),
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: false,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if action == StepAction::Stop {
                cancelled = true;
            }
        }
        if latest_stats.is_some() {
            latest_stats = Some(terminal_stats);
        }
    }
    if let Some(session) = gpu_transport.as_mut() {
        match session.transport_telemetry() {
            Ok(telemetry) if telemetry.status == "pass" => {
                provenance.fdm_gpu_transport_telemetry = Some(telemetry);
            }
            Ok(_) | Err(_) => {
                // The native execution receipt imports every transport event at
                // each RHS and at unbind. Do not fail a completed solve when the
                // bounded public telemetry ring cannot support a full Rust-side
                // summary for a long run.
            }
        }
        backend.unbind_gpu_transport()?;
        session.close().map_err(|error| RunError {
            message: format!("closing public GPU M1 transport session failed: {error}"),
        })?;
    }
    let endpoint = backend.endpoint_cache_telemetry()?;
    provenance.fdm_gpu_endpoint_cache_telemetry = Some(FdmGpuEndpointCacheTelemetry {
        cache_identity_valid: endpoint.cache_identity_valid,
        stats_valid: endpoint.stats_valid,
        accepted_state_revision: endpoint.accepted_state_revision,
        valid_field_mask: endpoint.valid_field_mask,
        refresh_request_count: endpoint.refresh_request_count,
        refresh_execution_count: endpoint.refresh_execution_count,
        refresh_cache_hit_count: endpoint.refresh_cache_hit_count,
        invalidation_count: endpoint.invalidation_count,
        stats_snapshot_request_count: endpoint.stats_snapshot_request_count,
        stats_snapshot_cache_hit_count: endpoint.stats_snapshot_cache_hit_count,
        field_snapshot_request_count: endpoint.field_snapshot_request_count,
        field_snapshot_latency_total_ns: endpoint.field_snapshot_latency_total_ns,
        field_snapshot_latency_max_ns: endpoint.field_snapshot_latency_max_ns,
        exchange_evaluation_count: endpoint.exchange_evaluation_count,
        demag_evaluation_count: endpoint.demag_evaluation_count,
        demag_forward_fft_count: endpoint.demag_forward_fft_count,
        demag_inverse_fft_count: endpoint.demag_inverse_fft_count,
        effective_field_evaluation_count: endpoint.effective_field_evaluation_count,
        energy_reduction_count: endpoint.energy_reduction_count,
        last_step_exchange_evaluation_count: endpoint.last_step_exchange_evaluation_count,
        last_step_demag_evaluation_count: endpoint.last_step_demag_evaluation_count,
        last_step_demag_forward_fft_count: endpoint.last_step_demag_forward_fft_count,
        last_step_demag_inverse_fft_count: endpoint.last_step_demag_inverse_fft_count,
        last_step_effective_field_evaluation_count: endpoint
            .last_step_effective_field_evaluation_count,
        last_step_energy_reduction_count: endpoint.last_step_energy_reduction_count,
    });
    if let Some(elasto) = plan.elastodynamics.as_ref().filter(|e| e.has_piezoelectricity) {
        let pz = backend.get_piezo_scalars()?;
        provenance.piezoelectric_telemetry =
            crate::fdm::cpu::elastodynamics_driver::build_fdm_piezo_telemetry(
                elasto,
                pz.e_elec_j,
                pz.h_piezo_j,
                pz.gauss_residual_norm,
                pz.max_abs_phi_e_v,
            );
    }
    receipt_lifecycle.finalize_after_outcome(
        &backend,
        &mut provenance,
        Some(&mut artifacts),
        Ok(()),
    )?;
    let (field_snapshots, field_snapshot_count, mut provenance) = artifacts.finish();
    if let Some(context) = terminal.as_mut() {
        (context.drain_writer)()?;
    }
    let status = if cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = crate::relaxation::resolve_stage_completion(
        status,
        plan.relaxation.as_ref(),
        crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: latest_stats.as_ref().map(|stats| stats.max_torque_Apm),
            torque_confirmed: torque_confirmation.confirmed() || direct_minimizer_torque_confirmed,
            accepted_energy_plateau_range_j: energy_plateau.range(),
            steps: latest_stats.as_ref().map_or(0, |stats| stats.step),
            relaxation_time_s: latest_stats.as_ref().map(|stats| stats.time),
            numerical_stagnation,
        },
    );

    let mut auxiliary_artifacts = Vec::new();
    if let Some(context) = terminal.filter(|_| status == RunStatus::Completed) {
        let frozen = frozen_spins_state.as_ref().expect("validated active frozen stage");
        crate::constraints::require_cuda_frozen_reference(frozen, &final_magnetization)?;
        let child = terminal_frozen_child.ok_or_else(|| RunError {
            message: "CUDA terminal frozen stage has no checkpoint".into(),
        })?;
        let clock = ObservationClock {
            accepted_step: child.step,
            time_seconds: child.time_s,
            dt_seconds: (child.dt > 0.0).then_some(child.dt),
        };
        let lifecycle = crate::constraints::FrozenOutputLifecycleV1 {
            schema_version: "fullmag.frozen_output_lifecycle.v1".into(),
            frozen_spins: Some(child),
            frozen_activation_set: context.frozen.prepared_activation_set.clone(),
        };
        lifecycle.validate(plan.frozen_spins.as_ref(), clock, &final_magnetization)?;
        auxiliary_artifacts.push(crate::types::AuxiliaryArtifact {
            relative_path: "solver/frozen_output_lifecycle.v1.json".into(),
            bytes: serde_json::to_vec(&lifecycle).map_err(|error| RunError {
                message: format!("serializing CUDA frozen lifecycle: {error}"),
            })?,
        });
    }
    auxiliary_artifacts.extend(final_frozen_checkpoint
        .map(|checkpoint| {
            serde_json::to_vec_pretty(&checkpoint)
                .map(|bytes| crate::types::AuxiliaryArtifact {
                    relative_path: "constraints/frozen_spins_checkpoint.v1.json".to_string(),
                    bytes,
                })
                .map_err(|error| RunError {
                    message: format!("serializing CUDA Frozen Spins checkpoint artifact: {error}"),
                })
        })
        .transpose()?);
    if let Some(snapshot) = accepted_state_snapshot {
        auxiliary_artifacts.push(snapshot);
    }

    if let (Some(session), Some(key)) = (persistent_session, persistent_key) {
        if let Some(receipt) = provenance.fdm_gpu_execution_receipt.as_mut() {
            receipt.persistent_session = Some(session.stats);
        }
        session.backend = Some(backend);
        session.key = Some(key);
        session.configured_vortex_key = configured_vortex_key;
        session.resident_magnetization = if skip_m_download {
            None
        } else {
            Some(final_magnetization.clone())
        };
    }

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization,
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts,
        provenance,
    })
}

#[cfg(not(feature = "cuda"))]
pub(crate) fn execute_cuda_fdm(
    _requested_backend: fullmag_ir::BackendTarget,
    _requested_device: &str,
    _execution_mode: fullmag_ir::ExecutionMode,
    _plan: &FdmPlanIR,
    _until_seconds: f64,
    _outputs: &[OutputIR],
    _live: Option<LiveStepConsumer<'_>>,
    _artifact_writer: Option<ArtifactPipelineSender>,
    _terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
) -> Result<ExecutedRun, RunError> {
    Err(RunError {
        message:
            "CUDA FDM backend requested but fullmag-runner was built without the 'cuda' feature"
                .to_string(),
    })
}

#[cfg(not(feature = "cuda"))]
pub(crate) fn execute_cuda_fdm_with_terminal_vortex(
    _requested_backend: fullmag_ir::BackendTarget,
    _requested_device: &str,
    _execution_mode: fullmag_ir::ExecutionMode,
    _plan: &FdmPlanIR,
    _until_seconds: f64,
    _outputs: &[OutputIR],
    _live: Option<LiveStepConsumer<'_>>,
    _artifact_writer: Option<ArtifactPipelineSender>,
    _terminal: Option<crate::constraints::FdmTerminalContext<'_>>,
    _terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<ExecutedRun, RunError> {
    Err(RunError {
        message:
            "CUDA FDM backend requested but fullmag-runner was built without the 'cuda' feature"
                .to_string(),
    })
}

#[cfg(all(test, feature = "cuda"))]
mod adaptive_batch_tests {
    use super::{
        adaptive_batch_execution_eligible, adaptive_batch_target, cap_cuda_step_to_drive_event,
        cap_cuda_target_to_drive_event, cuda_drive_event_schedule, execute_cuda_fdm,
        record_cuda_initial_scalar, supports_step_recovery,
        resolve_observation_policy, should_refresh_cuda_terminal_stats, FieldScheduleClock,
        OutputSchedule,
    };
    use crate::artifact_pipeline::ArtifactRecorder;
    use crate::fdm::gpu::cuda::native::NativeStatsMode;
    use crate::fdm::gpu::cuda::{canonical_fdm_time, canonical_fdm_waveform_time};
    use crate::types::{ExecutionProvenance, StepStats};
    use fullmag_ir::{
        AdaptiveTimeStepIR, AdaptiveToleranceModeIR, BackendTarget, ExchangeBoundaryCondition,
        ExecutionMode, ExecutionPrecision, FdmMaterialIR, FdmPlanIR, FieldDriveKindIR,
        FieldSpatialProfileIR, FieldTargetIR, FieldTimeOriginIR, GridDimensions, IntegratorChoice,
        OutputIR, RegionalFieldDriveIR, ResolvedSolvedAntennaDriveBasisIR, SolvedAntennaDriveIR,
        StudyKindIR, TimeDependenceIR,
    };

    #[test]
    fn terminal_checkpoint_publishes_the_original_cuda_state_without_another_step() {
        use crate::artifact_pipeline::ArtifactPipeline;
        use crate::artifacts::FieldArtifactContext;
        use crate::solver_recovery::StepRecovery;
        use super::{FdmGpuAcceptedStateSnapshotV1, FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE};

        let checkpoint_dir = tempfile::tempdir().unwrap();
        let checkpoint = StepRecovery::for_test(checkpoint_dir.path());
        let plan = FdmPlanIR {
            grid: GridDimensions { cells: [1, 1, 1] },
            cell_size: [5.0e-9; 3],
            region_mask: vec![0],
            initial_magnetization: vec![[0.8, 0.0, 0.6]],
            material: FdmMaterialIR {
                saturation_magnetisation: 8.0e5,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(2.0e-15),
            enable_exchange: false,
            enable_demag: false,
            external_field: Some([0.0, 0.0, 8.0e5]),
            ..FdmPlanIR::default()
        };
        let duration = 3.0e-15;
        let run = |recovery| {
            let output = tempfile::tempdir().unwrap();
            let context = FieldArtifactContext {
                snapshot_owner: None,
                problem_name: "cuda-terminal-checkpoint".into(),
                ir_version: "v0".into(),
                source_hash: None,
                execution_mode: ExecutionMode::Strict,
                layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
                magnetization_field_semantics: Ok(None),
                execution_resolution: None,
            };
            let mut pipeline = ArtifactPipeline::start(output.path().into(), context, 2).unwrap();
            let mut sender = pipeline.sender();
            sender.solver_recovery = Some(recovery);
            let result = execute_cuda_fdm(
                BackendTarget::Fdm, "gpu", ExecutionMode::Strict, &plan, duration,
                &[], None, Some(sender), None,
            ).unwrap();
            pipeline.finish().unwrap();
            let artifact = result.auxiliary_artifacts.iter().find(|artifact|
                artifact.relative_path == FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE).unwrap();
            let snapshot: FdmGpuAcceptedStateSnapshotV1 =
                serde_json::from_slice(&artifact.bytes).unwrap();
            snapshot.validate().unwrap();
            (snapshot, result.result.final_magnetization)
        };

        let baseline = run(checkpoint.clone());
        assert_eq!(baseline.0.clock.accepted_step, 2);
        assert_eq!(baseline.0.clock.time_seconds, duration);
        assert_eq!(baseline.0.clock.dt_seconds, Some(duration - 2.0e-15));
        assert_ne!(baseline.1, plan.initial_magnetization);
        let resumed = run(checkpoint.resume_for_test());
        assert_eq!(resumed, baseline);
    }

    #[test]
    fn step_recovery_admission_requires_llg_without_separate_outputs() {
        let mut plan = FdmPlanIR::default();
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.fixed_timestep = Some(1.0e-15);
        assert!(supports_step_recovery(&plan, &[]));

        let mut probe = plan.clone();
        probe.time_stage.static_field_probe = Some(fullmag_ir::StaticFieldProbeIR {
            quantity: fullmag_ir::StaticFieldQuantityIR::Effective,
        });
        assert!(!supports_step_recovery(&probe, &[]));
        let policy = resolve_observation_policy(&probe, &[], false);
        assert_eq!(policy.native.mode, NativeStatsMode::Full);
        assert_eq!(policy.requested_contract, "static_field_probe");
        assert_eq!(policy.requested_quantity_ids, ["H_eff"]);

        let periodic_output = [OutputIR::Scalar {
            name: "E_total".to_string(),
            every_seconds: 1.0e-12,
        }];
        assert!(!supports_step_recovery(&plan, &periodic_output));

        let mut single_precision = plan.clone();
        single_precision.precision = ExecutionPrecision::Single;
        assert!(!supports_step_recovery(&single_precision, &[]));

        let mut adaptive = plan.clone();
        adaptive.integrator = Some(IntegratorChoice::Rk23);
        adaptive.fixed_timestep = None;
        adaptive.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-8,
            rtol: 0.0,
            dt_initial: Some(1.0e-15),
            dt_min: 1.0e-17,
            dt_max: Some(1.0e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.25,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        assert!(supports_step_recovery(&adaptive, &[]));
        adaptive.integrator = Some(IntegratorChoice::Heun);
        assert!(!supports_step_recovery(&adaptive, &[]));

        let mut relaxation = plan.clone();
        relaxation.relaxation = Some(fullmag_ir::RelaxationControlIR {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
        });
        assert!(!supports_step_recovery(&relaxation, &[]));

        let mut thermal = plan.clone();
        thermal.temperature = Some(300.0);
        thermal.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            runtime_stream: None,
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(0x5a17),
        });
        assert!(supports_step_recovery(&thermal, &[]));
        thermal.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig::default());
        assert!(!supports_step_recovery(&thermal, &[]));

        let mut time_dependent = plan;
        time_dependent.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
            source: "sin(t)".to_string(),
            constants: Default::default(),
            event_times_s: Vec::new(),
        });
        assert!(!supports_step_recovery(&time_dependent, &[]));
    }

    #[test]
    fn live_stop_before_first_cuda_step_retains_initial_state_without_event() {
        let initial = StepStats {
            step: 0,
            time: 0.0,
            dt: 0.0,
            e_total: 0.75,
            ..StepStats::default()
        };
        let mut latest_accepted = None;
        let mut cancelled = false;
        let mut accepted_step_events = 0;
        let action = crate::types::StepAction::Stop;

        loop {
            if action == crate::types::StepAction::Stop {
                super::mark_cuda_cancelled_preserving_accepted(
                    &mut latest_accepted,
                    &initial,
                    &mut cancelled,
                );
                break;
            }
            accepted_step_events += 1;
        }

        assert!(cancelled, "Stop before stepping must remain cancellation");
        assert_eq!(accepted_step_events, 0);
        let retained = latest_accepted.expect("initial backend snapshot remains accepted");
        assert_eq!(retained.step, 0);
        assert_eq!(retained.time, 0.0);
        assert_eq!(retained.e_total, 0.75);

        let source = include_str!("execute.rs");
        let pre_step_stop = source
            .split("if action == StepAction::Stop {")
            .nth(1)
            .expect("live Stop branch before the first native step")
            .split("break;")
            .next()
            .expect("Stop branch terminator");
        assert!(pre_step_stop.contains("mark_cuda_cancelled_preserving_accepted"));
    }

    #[test]
    fn interrupted_first_cuda_step_cancels_once_and_preserves_initial_accepted_clock() {
        let initial = StepStats {
            step: 0,
            time: 0.0,
            dt: 0.0,
            e_total: 1.25,
            ..StepStats::default()
        };
        let mut latest_accepted = None;
        let mut cancelled = false;
        let mut native_step_calls = 0;
        let mut accepted_step_events = 0;

        loop {
            native_step_calls += 1;
            let native_result: Option<StepStats> = None;
            let Some(_accepted) = super::resolve_interruptible_cuda_step(
                native_result,
                &mut latest_accepted,
                &initial,
                &mut cancelled,
            ) else {
                break;
            };
            accepted_step_events += 1;
        }

        assert_eq!(
            native_step_calls, 1,
            "an interrupted step must not be retried"
        );
        assert_eq!(
            accepted_step_events, 0,
            "interruption is not an accepted event"
        );
        assert!(cancelled, "native interruption must become cancellation");
        let retained = latest_accepted.expect("initial state remains accepted");
        assert_eq!(retained.step, 0);
        assert_eq!(retained.time, 0.0);
        assert_eq!(retained.e_total, 1.25);
    }

    #[test]
    fn interrupted_cuda_step_keeps_the_previous_accepted_state_and_exits_loop() {
        let accepted = StepStats {
            step: 9,
            time: 9.0e-15,
            e_total: 2.5,
            ..StepStats::default()
        };
        let mut latest_accepted = Some(accepted.clone());
        let mut cancelled = false;
        let mut native_step_calls = 0;
        let mut accepted_step_events = 1;

        loop {
            native_step_calls += 1;
            let native_result: Option<StepStats> = None;
            let Some(_accepted) = super::resolve_interruptible_cuda_step(
                native_result,
                &mut latest_accepted,
                &accepted,
                &mut cancelled,
            ) else {
                break;
            };
            accepted_step_events += 1;
        }

        assert_eq!(
            native_step_calls, 1,
            "an interrupted step must not be retried"
        );
        assert_eq!(
            accepted_step_events, 1,
            "interruption adds no accepted event"
        );
        assert!(cancelled, "native interruption must become cancellation");
        let retained = latest_accepted.expect("previous accepted state remains available");
        assert_eq!(retained.step, 9);
        assert_eq!(retained.time, 9.0e-15);
        assert_eq!(retained.e_total, 2.5);
    }

    #[test]
    fn interrupted_cuda_step_path_reaches_shared_cancelled_finalization() {
        let source = include_str!("execute.rs");
        let branch = source
            .split("let Some(mut stats) = resolve_interruptible_cuda_step(")
            .nth(1)
            .expect("single-step interruption branch")
            .split("};")
            .next()
            .expect("interruption branch terminator");
        assert!(branch.contains("break;"));
        assert!(!branch.contains("continue;"));
        assert!(!branch.contains("steps.push("));
        assert!(!branch.contains("record_cuda_due_outputs("));
        assert!(source.contains("record_cuda_final_outputs("));
        assert!(source.contains(
            "let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();"
        ));
        assert!(source.contains("RunStatus::Cancelled"));
        assert!(
            source.contains("step_adaptive_batch_interruptible(dt, native_target, limit, None)?")
        );
        let batch_eligibility = source
            .split("fn adaptive_batch_execution_eligible(")
            .nth(1)
            .expect("batch-eligibility gate");
        assert!(batch_eligibility.contains("plan.relaxation.is_none()"));
        assert!(batch_eligibility.contains("&& !live"));
        let runner = include_str!("../../../lib.rs");
        assert!(runner.contains("None => artifact_pipeline.finish()"));
        assert!(runner.contains("artifacts::write_artifacts("));
    }

    fn schedule(next_time: f64) -> OutputSchedule {
        OutputSchedule {
            name: "E_total".to_string(),
            every_seconds: 2.0e-12,
            next_time,
            last_sampled_time: None,
        }
    }

    #[test]
    fn terminal_native_refresh_preserves_direct_minimizer_accepted_clock() {
        let accepted = StepStats {
            step: 271,
            time: 0.0,
            dt: 0.0,
            e_total: 2.5e-19,
            ..StepStats::default()
        };
        let native_llg_snapshot = StepStats {
            step: 0,
            time: 0.0,
            dt: 0.0,
            e_total: 0.0,
            ..StepStats::default()
        };

        assert!(should_refresh_cuda_terminal_stats(1, false, false));
        assert!(should_refresh_cuda_terminal_stats(0, true, false));
        assert!(!should_refresh_cuda_terminal_stats(1, true, true));
        let terminal = if should_refresh_cuda_terminal_stats(1, true, true) {
            native_llg_snapshot
        } else {
            accepted
        };
        assert_eq!(terminal.step, 271);
        assert_eq!(terminal.time, 0.0);
        assert_eq!(terminal.dt, 0.0);
        assert_eq!(terminal.e_total, 2.5e-19);
    }

    #[test]
    fn accepted_step_autosave_cadence_disables_batching_but_time_only_streams_do_not() {
        let plan = FdmPlanIR {
            adaptive_timestep: Some(AdaptiveTimeStepIR {
                tolerance_mode: AdaptiveToleranceModeIR::MaxError,
                atol: 1.0e-8,
                rtol: 0.0,
                dt_initial: Some(1.0e-15),
                dt_min: 1.0e-17,
                dt_max: Some(1.0e-14),
                safety: 0.9,
                growth_limit: 2.0,
                shrink_limit: 0.25,
                max_spin_rotation: None,
                norm_tolerance: None,
            }),
            ..FdmPlanIR::default()
        };

        assert!(adaptive_batch_execution_eligible(&plan, false, false));
        assert!(
            !adaptive_batch_execution_eligible(&plan, false, true),
            "accepted-step table or field autosaves require an exact accepted state"
        );

        let mut time_dependent_plan = plan;
        time_dependent_plan.slonczewski_time_expression =
            Some(fullmag_ir::TimeExpressionIR {
                source: "sin(t)".into(),
                constants: Default::default(),
                event_times_s: vec![1.0e-15],
            });
        assert!(
            !adaptive_batch_execution_eligible(&time_dependent_plan, false, false),
            "time-dependent current must stay out of the captured CUDA batch path"
        );
    }

    #[test]
    fn cuda_single_step_keeps_sub_atol_current_edges_as_endpoints() {
        let plan = FdmPlanIR {
            slonczewski_time_expression: Some(fullmag_ir::TimeExpressionIR {
                source: "heaviside(t - a) - heaviside(t - b)".into(),
                constants: Default::default(),
                event_times_s: vec![5.0e-19, 1.0e-18],
            }),
            ..FdmPlanIR::default()
        };
        let events = [5.0e-19, 1.0e-18];

        let first_dt = cap_cuda_step_to_drive_event(&plan, 0.0, 2.0e-18, &events);
        assert_eq!(
            first_dt,
            5.0e-19,
            "the actual CUDA single-step cap must stop at the first J(t) edge"
        );
        assert_eq!(
            cap_cuda_step_to_drive_event(&plan, first_dt, 2.0e-18, &events),
            5.0e-19,
            "the next single-step cap must stop at the second J(t) edge"
        );
    }

    // A stale due event still forces a bounded observation step. The stage-origin
    // scalar event is consumed before entering this batching helper below.
    #[test]
    fn due_output_forces_one_accepted_step_before_observation() {
        let (target, max_steps) =
            adaptive_batch_target(FieldScheduleClock::Solver, 0.0, 2.0e-15, 1.0e-11, &[schedule(0.0)], &[]);

        assert_eq!(target, 2.0e-15);
        assert_eq!(max_steps, 1);
    }

    #[test]
    fn initial_scalar_consumes_t0_schedule_before_adaptive_batching() {
        let initial = StepStats {
            step: 0,
            time: 0.0,
            mx: 0.25,
            my: 0.5,
            mz: 0.75,
            e_total: 4.0e-19,
            ..StepStats::default()
        };
        let mut scalar = [schedule(0.0)];
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());

        record_cuda_initial_scalar(
            &FdmPlanIR::default(),
            &initial,
            false,
            &mut scalar,
            &mut steps,
            &mut artifacts,
        )
        .expect("record the due initial scalar row");

        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].step, 0);
        assert_eq!(steps[0].time, 0.0);
        assert_eq!(steps[0].mx, 0.25);
        assert_eq!(steps[0].e_total, 4.0e-19);
        assert_eq!(scalar[0].next_time, scalar[0].every_seconds);

        let (target, max_steps) =
            adaptive_batch_target(FieldScheduleClock::Solver, 0.0, 2.0e-15, 1.0e-11, &scalar, &[]);
        assert_eq!(target, scalar[0].every_seconds);
        assert_eq!(max_steps, 64);
    }

    #[test]
    fn empty_output_list_records_only_the_existing_default_initial_scalar() {
        let initial = StepStats {
            step: 0,
            time: 0.0,
            e_total: 4.0e-19,
            ..StepStats::default()
        };
        let mut scalar: Vec<OutputSchedule> = Vec::new();
        let mut steps = Vec::new();
        let mut artifacts = ArtifactRecorder::in_memory(ExecutionProvenance::default());

        record_cuda_initial_scalar(
            &FdmPlanIR::default(),
            &initial,
            true,
            &mut scalar,
            &mut steps,
            &mut artifacts,
        )
        .expect("record default scalar trace at stage origin");

        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].step, 0);
        assert_eq!(steps[0].time, 0.0);
        assert_eq!(steps[0].e_total, 4.0e-19);
    }

    #[test]
    fn adaptive_batch_limits_work_before_output_and_short_physical_end() {
        let policy = fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            atol: 1e-6,
            rtol: 0.0,
            dt_initial: Some(1.0),
            dt_min: 1.0,
            dt_max: Some(2.0),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        };
        let clock = FieldScheduleClock::Solver;
        assert_eq!(super::adaptive_batch_limit(clock, &policy, 0.0, 1.0, 0.5, 10.0, 64), 1);
        assert_eq!(super::adaptive_batch_limit(clock, &policy, 0.0, 1.0, 10.0, 1.5, 64), 1);
        assert_eq!(super::adaptive_batch_limit(clock, &policy, 0.0, 1.0, 1000.0, 1000.0, 64), 64);
    }

    #[test]
    fn batch_stops_at_earliest_future_output_boundary() {
        let scalar = schedule(8.0e-12);
        let field = schedule(5.0e-12);
        let (target, max_steps) =
            adaptive_batch_target(FieldScheduleClock::Solver, 2.0e-12, 2.0e-15, 1.0e-11, &[scalar], &[field]);

        assert_eq!(target, 5.0e-12);
        assert_eq!(max_steps, 64);
    }

    #[test]
    fn prescribed_adaptive_batch_respects_short_output_intervals() {
        let clock = FieldScheduleClock::for_fdm(&FdmPlanIR {
            mel_uniform_strain: Some([1.0e-6; 6]),
            ..FdmPlanIR::default()
        });
        let field = OutputSchedule {
            every_seconds: 2.0e-22,
            ..schedule(2.0e-22)
        };
        let (target, max_steps) = adaptive_batch_target(clock, 0.0, 3.0e-22, 4.0e-22, &[], &[field]);
        assert_eq!((target, max_steps), (2.0e-22, 64));
    }

    #[test]
    fn mechanical_batch_keeps_the_native_clock_between_observations() {
        let clock = FieldScheduleClock::Mechanics(0.0);
        let target = 1.0e-22_f64;
        let end = 2.0 * target;
        let native = target.next_up();
        let mut scalar = [OutputSchedule {
            every_seconds: (native - target) * 0.25,
            ..schedule(target)
        }];
        let (time, due) = super::accepted_batch_clock(
            clock, 0.0, native, target, target, end, scalar.iter(),
        ).unwrap();
        assert!(due);
        assert_eq!(time, native);
        clock.advance_outputs(&mut scalar, time);
        let (next, _) = adaptive_batch_target(clock, time, target, end, &scalar, &[]);
        assert!(next > native);
        let (time, due) = super::accepted_batch_clock(
            clock, 0.0, target, target, native, native, std::iter::empty(),
        ).unwrap();
        assert!(due);
        assert_eq!(time, native);
        assert!(super::accepted_batch_clock(
            clock, 0.0, 0.0, target, target, end, std::iter::empty(),
        ).is_err());

        let near = 1.0 - 1.0e-15;
        let s = OutputSchedule { every_seconds: 1.0, ..schedule(1.0) };
        let (actual, due) = super::accepted_batch_clock(
            clock, near - 1.0e-15, near, 1.0e-15, 1.0, 2.0, std::iter::once(&s),
        ).unwrap();
        assert_eq!(actual, near);
        assert!(due && clock.output_due(&s, actual));
    }

    #[test]
    fn prescribed_strain_keeps_subattosecond_drive_edges() {
        let plan = FdmPlanIR { mel_uniform_strain: Some([1.0e-6; 6]), ..FdmPlanIR::default() };
        let dt = 1.0e-22;
        let edges = [0.0, 0.25 * dt, 0.75 * dt, dt];
        assert_eq!(super::cap_cuda_step_to_drive_event(&plan, 0.0, dt, &edges), edges[1]);
        assert_eq!(super::cap_cuda_target_to_drive_event(&plan, edges[1], dt, &edges), edges[2]);
    }

    #[test]
    fn mechanical_cuda_rejects_unrepresentable_time_and_retains_cylinder_edges() {
        let h = 2.0_f64.powi(-73);
        let mut plan = FdmPlanIR {
            mel_uniform_strain: Some([1.0e-6; 6]),
            mel_b1: Some(3.0e6),
            fixed_timestep: Some(h),
            integrator: Some(IntegratorChoice::Heun),
            ..FdmPlanIR::default()
        };
        plan.time_stage.study_kind = StudyKindIR::TimeEvolution;
        plan.time_stage.start_time_s = 1.0;
        let err = execute_cuda_fdm(
            BackendTarget::Fdm, "gpu", ExecutionMode::Strict, &plan, h, &[], None, None, None,
        ).err().expect("a short stage must advance its absolute clock");
        assert!(err.message.contains("invalid mechanical duration"), "{err:?}");

        plan.time_stage.start_time_s = 2.0 * h;
        plan.has_oersted_cylinder = true;
        plan.oersted_time_dep_kind = 2;
        plan.oersted_time_dep_t_on = 2.25 * h;
        plan.oersted_time_dep_t_off = 2.75 * h;
        let events = cuda_drive_event_schedule(&plan, h);
        assert_eq!(events, [2.0 * h, 2.25 * h, 2.75 * h, 3.0 * h]);
        assert_eq!(cap_cuda_step_to_drive_event(&plan, 0.0, h, &events), 0.25 * h);
        assert_eq!(cap_cuda_step_to_drive_event(&plan, 0.25 * h, h, &events), 0.50 * h);
    }

    #[test]
    fn mechanical_batch_caps_launches_at_the_estimated_work_to_the_boundary() {
        let h = 1.0e-22_f64;
        let mut policy = AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-6,
            rtol: 0.0,
            dt_initial: Some(h),
            dt_min: 0.02 * h,
            dt_max: Some(h),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.25,
            max_spin_rotation: None,
            norm_tolerance: None,
        };
        for (start, target, limit) in [
            (0.0, h, 1),
            (0.0, h.next_up(), 1),
            (0.0, h * (1.0 + 1.0e-10), 1),
            (0.0, 2.0 * h, 2),
            (2.0 * h, 2.5 * h, 1),
            (0.0, 128.0 * h, 64),
        ] {
            assert_eq!(super::adaptive_batch_limit(FieldScheduleClock::Mechanics(0.0), &policy, start, h, target, target, 64), limit);
        }
        let end = 5.0 * h;
        assert_eq!(super::adaptive_batch_limit(FieldScheduleClock::Mechanics(0.0), &policy, 0.0, h, end, end, 1), 1);
        assert_eq!(super::adaptive_batch_limit(FieldScheduleClock::Mechanics(0.0), &policy, 0.0, h, 0.005 * h, end, 64), 1);
        assert_eq!(super::adaptive_batch_limit(FieldScheduleClock::Mechanics(0.0), &policy, 0.0, h, 2.01 * h, end, 64), 3);
        policy.dt_max = Some(8.0 * h);
        // A proposal can double after the first step. Do not combine a short
        // physical remainder with either of those accepted steps.
        let short_end = 3.01 * h;
        assert_eq!(super::adaptive_batch_limit(FieldScheduleClock::Mechanics(0.0), &policy, 0.0, h, short_end, short_end, 64), 2);
        assert_eq!(super::adaptive_batch_limit(FieldScheduleClock::Mechanics(0.0), &policy, 0.0, h, 2.5 * h, end, 64), 2);
        let (time, due) = super::accepted_batch_clock(
            FieldScheduleClock::Mechanics(0.0), 0.0, 0.5 * h, 0.5 * h, h, h, std::iter::empty(),
        ).unwrap();
        assert_eq!(time, 0.5 * h);
        assert!(!due);
    }

    #[test]
    fn batch_without_outputs_targets_stage_end() {
        let (target, max_steps) = adaptive_batch_target(FieldScheduleClock::Solver, 2.0e-12, 2.0e-15, 1.0e-11, &[], &[]);

        assert_eq!(target, 1.0e-11);
        assert_eq!(max_steps, 64);
    }

    #[test]
    fn native_cuda_stage_clock_maps_to_the_canonical_waveform_clock() {
        let mut plan = FdmPlanIR::default();
        plan.time_stage.start_time_s = 10.0;

        assert_eq!(canonical_fdm_time(&plan, 0.25), 10.25);
        assert_eq!(
            canonical_fdm_waveform_time(
                &plan,
                fullmag_ir::FieldTimeOriginIR::StageLocal,
                0.25,
            ),
            0.25
        );
        assert_eq!(
            canonical_fdm_waveform_time(
                &plan,
                fullmag_ir::FieldTimeOriginIR::Absolute,
                0.25,
            ),
            10.25
        );
    }

    #[test]
    fn cuda_drive_event_schedule_includes_regional_and_solved_antenna_edges() {
        let mut plan = FdmPlanIR::default();
        plan.time_stage.start_time_s = 10.0;
        plan.time_stage.study_kind = StudyKindIR::TimeEvolution;
        plan.field_drives = vec![RegionalFieldDriveIR {
            id: "regional".into(),
            name: "Regional".into(),
            kind: FieldDriveKindIR::Regional,
            enabled: true,
            target: FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::Pulse {
                t_on: 1.0,
                t_off: 2.0,
            },
            time_origin: FieldTimeOriginIR::StageLocal,
            activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
            migration: None,
        }];
        plan.solved_antenna_drive_bases = vec![ResolvedSolvedAntennaDriveBasisIR {
            drive: SolvedAntennaDriveIR {
                id: "solved".into(),
                name: "Solved".into(),
                projection_ref: "projection".into(),
                port_mode_id: "mode".into(),
                peak_current_a: 1.0,
                waveform: TimeDependenceIR::Pulse {
                    t_on: 12.0,
                    t_off: 13.0,
                },
                bandwidth_declaration: None,
                time_origin: FieldTimeOriginIR::Absolute,
                activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
            },
            solution_id: "solution".into(),
            source_object_id: "antenna".into(),
            field_xyz_apm_per_a: vec![[0.0, 1.0, 0.0]],
            projection_signature: "signature".into(),
        }];

        assert_eq!(
            cuda_drive_event_schedule(&plan, 5.0),
            vec![10.0, 11.0, 12.0, 13.0, 15.0]
        );
        assert_eq!(
            cap_cuda_target_to_drive_event(&plan, 0.0, 5.0, &cuda_drive_event_schedule(&plan, 5.0)),
            1.0
        );
        plan.time_stage.start_time_s = 10.5;
        plan.time_stage.waveform_origin_time_s = Some(10.0);
        assert_eq!(
            cuda_drive_event_schedule(&plan, 4.5),
            vec![10.5, 11.0, 12.0, 13.0, 15.0]
        );
        assert_eq!(
            canonical_fdm_waveform_time(&plan, FieldTimeOriginIR::StageLocal, 0.25),
            0.75
        );
    }

    #[test]
    fn scalar_output_resolves_requested_mask_and_fixed_step_stride() {
        let mut plan = FdmPlanIR::default();
        plan.fixed_timestep = Some(1.0e-15);
        let outputs = vec![OutputIR::Scalar {
            name: "E_demag".to_string(),
            every_seconds: 5.0e-15,
        }];

        let resolved = resolve_observation_policy(&plan, &outputs, false);

        assert_eq!(resolved.native.mode, NativeStatsMode::Requested);
        assert_eq!(
            resolved.native.quantity_mask,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_DEMAG
        );
        assert_eq!(resolved.native.stride, 5);
        assert_eq!(resolved.requested_quantity_ids, vec!["E_demag".to_string()]);
    }

    #[test]
    fn magnetization_only_output_avoids_native_scalar_reductions() {
        let plan = FdmPlanIR::default();
        let outputs = vec![OutputIR::Scalar {
            name: "mz".to_string(),
            every_seconds: 5.0e-15,
        }];

        let resolved = resolve_observation_policy(&plan, &outputs, false);

        assert_eq!(resolved.native.mode, NativeStatsMode::None);
        assert_eq!(resolved.native.quantity_mask, 0);
    }

    #[test]
    fn interactive_execution_resolves_all_on_demand_scalar_quantities() {
        let plan = FdmPlanIR::default();

        let resolved = resolve_observation_policy(&plan, &[], true);

        assert_eq!(resolved.native.mode, NativeStatsMode::Requested);
        assert_eq!(
            resolved.native.quantity_mask,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_ALL
        );
    }

    #[test]
    fn headless_default_final_scalar_and_adaptive_live_keep_stats_none_for_graph() {
        let plan = FdmPlanIR::default();
        let headless_default = resolve_observation_policy(&plan, &[], false);
        assert_eq!(headless_default.native.mode, NativeStatsMode::None);
        assert_eq!(headless_default.native.quantity_mask, 0);
        assert_eq!(headless_default.requested_contract, "default_final_scalar");

        let field_only = vec![OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 5.0e-15,
        }];
        let headless_field_only = resolve_observation_policy(&plan, &field_only, false);
        assert_eq!(headless_field_only.native.mode, NativeStatsMode::None);
        assert_eq!(headless_field_only.native.quantity_mask, 0);

        let mut adaptive_plan = FdmPlanIR::default();
        adaptive_plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-6,
            rtol: 0.0,
            dt_initial: Some(1.0e-15),
            dt_min: 1.0e-17,
            dt_max: Some(1.0e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.25,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        let adaptive_live = resolve_observation_policy(&adaptive_plan, &[], true);
        assert_eq!(adaptive_live.native.mode, NativeStatsMode::None);
        assert_eq!(adaptive_live.native.quantity_mask, 0);
        assert_eq!(
            adaptive_live.requested_contract,
            "interactive_selection_plus_scheduled_outputs"
        );
    }

    #[test]
    fn terminal_stats_refresh_skips_duplicate_snapshot_at_same_step() {
        let none_policy = crate::fdm::gpu::cuda::native::NativeStatsPolicy::none(1);
        let requested_policy = crate::fdm::gpu::cuda::native::NativeStatsPolicy::requested(
            1,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_TOTAL,
        );

        assert_eq!(
            super::terminal_cuda_stats_refresh_policy(
                none_policy,
                false,
                true,
                false,
                false,
                12,
                Some(12),
                None,
            ),
            Some(true),
            "default scalar trace on STATS_NONE must upgrade terminal snapshot to full(1)"
        );
        assert_eq!(
            super::terminal_cuda_stats_refresh_policy(
                none_policy,
                false,
                true,
                false,
                false,
                12,
                Some(12),
                Some(12),
            ),
            None,
            "already-taken full snapshot at terminal step must not be repeated"
        );
        assert_eq!(
            super::terminal_cuda_stats_refresh_policy(
                requested_policy,
                false,
                false,
                false,
                false,
                12,
                Some(12),
                None,
            ),
            None,
            "already-taken requested snapshot at terminal step must not be repeated"
        );
        assert_eq!(
            super::terminal_cuda_stats_refresh_policy(
                requested_policy,
                false,
                false,
                false,
                false,
                12,
                Some(11),
                None,
            ),
            Some(false),
            "stale requested snapshot must refresh at terminal step"
        );
        assert_eq!(
            super::terminal_cuda_stats_refresh_policy(
                none_policy,
                false,
                false,
                false,
                false,
                12,
                None,
                None,
            ),
            None,
            "narrow mz-only STATS_NONE run without default scalar trace skips terminal reductions"
        );
    }

    #[test]
    fn narrow_scalar_live_step_never_publishes_partial_zeros_and_upgrades_on_tick() {
        let none_policy = crate::fdm::gpu::cuda::native::NativeStatsPolicy::none(1);
        let narrow_policy = crate::fdm::gpu::cuda::native::NativeStatsPolicy::requested(
            1,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_EX,
        );
        let full_requested_policy = crate::fdm::gpu::cuda::native::NativeStatsPolicy::requested(
            1,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_ALL,
        );

        // Live 250 ms tick coinciding with a due narrow/STATS_NONE scalar row
        // upgrades directly to a single Full(1) snapshot.
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(none_policy, false, true, true, true),
            (super::CudaStepStatsSnapshotPlan::Full, true)
        );
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(narrow_policy, false, true, true, true),
            (super::CudaStepStatsSnapshotPlan::Full, true)
        );
        // Live 250 ms tick on a non-scalar step also upgrades to Full(1).
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(none_policy, false, false, true, true),
            (super::CudaStepStatsSnapshotPlan::Full, true)
        );
        // Scheduled scalar rows always upgrade narrow/STATS_NONE policies to a
        // full(1) snapshot so scalars.csv and Live UI both receive complete
        // energies/torque rather than zeroed columns.
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(none_policy, false, true, true, false),
            (super::CudaStepStatsSnapshotPlan::Full, false)
        );
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(narrow_policy, false, true, true, false),
            (super::CudaStepStatsSnapshotPlan::Full, false)
        );
        // Non-scalar steps between 250 ms ticks skip reductions completely and
        // are never marked as complete live physical measurements.
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(none_policy, false, false, true, false),
            (super::CudaStepStatsSnapshotPlan::None, false)
        );
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(narrow_policy, false, false, true, false),
            (super::CudaStepStatsSnapshotPlan::None, false)
        );
        assert!(!super::live_step_stats_complete(none_policy, false));
        assert!(!super::live_step_stats_complete(narrow_policy, false));
        assert!(super::live_step_stats_complete(none_policy, true));
        assert!(super::live_step_stats_complete(narrow_policy, true));

        // Fixed-step live runs with QUANTITY_ALL already take full stats on due_scalar_row.
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(full_requested_policy, false, true, true, true),
            (super::CudaStepStatsSnapshotPlan::Policy, false)
        );
        assert!(super::native_policy_populates_full_stats(
            full_requested_policy
        ));
        assert!(super::live_step_stats_complete(full_requested_policy, true));

        // Headless runs upgrade scheduled scalar rows for full table columns
        // and skip non-scalar steps without triggering live ticks.
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(narrow_policy, false, true, false, true),
            (super::CudaStepStatsSnapshotPlan::Full, false)
        );
        assert_eq!(
            super::plan_cuda_step_stats_snapshot(none_policy, false, false, false, true),
            (super::CudaStepStatsSnapshotPlan::None, false)
        );
    }

    #[test]
    fn live_execution_with_explicit_outputs_avoids_unrequested_quantity_all() {
        let mut plan = FdmPlanIR::default();
        plan.fixed_timestep = Some(8.0e-14);
        let outputs = vec![
            OutputIR::Scalar {
                name: "mx".to_string(),
                every_seconds: 1.0e-11,
            },
            OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1.0e-11,
            },
        ];

        let resolved = resolve_observation_policy(&plan, &outputs, true);

        assert_eq!(resolved.native.mode, NativeStatsMode::Requested);
        assert_eq!(
            resolved.native.quantity_mask,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_TOTAL
        );

        let mag_only = vec![OutputIR::Scalar {
            name: "mz".to_string(),
            every_seconds: 1.0e-11,
        }];
        let resolved_mag_only = resolve_observation_policy(&plan, &mag_only, true);
        assert_eq!(resolved_mag_only.native.mode, NativeStatsMode::None);
        assert_eq!(resolved_mag_only.native.quantity_mask, 0);
    }

    #[test]
    fn live_cuda_stats_include_energy_and_torque_between_scheduled_rows() {
        if !super::super::native::is_cuda_available() {
            eprintln!("skipping live CUDA observation contract: native CUDA unavailable");
            return;
        }
        let plan = FdmPlanIR {
            grid: GridDimensions { cells: [1, 1, 1] },
            cell_size: [5.0e-9; 3],
            region_mask: vec![0],
            initial_magnetization: vec![[0.8, 0.0, 0.6]],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 8.0e5,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            integrator: Some(IntegratorChoice::Rk4),
            fixed_timestep: Some(1.0e-15),
            enable_exchange: false,
            enable_demag: false,
            external_field: Some([0.0, 0.0, 8.0e5]),
            ..FdmPlanIR::default()
        };
        for name in ["mz", "E_demag"] {
            let outputs = [OutputIR::Scalar {
                name: name.to_string(),
                every_seconds: 1.0e-12,
            }];
            let mut observed = None;
            let mut on_step = |update: crate::types::StepUpdate| {
                if update.stats.step == 1 && !update.finished && !update.scalar_row_due {
                    assert!(update.magnetization.is_none());
                    observed = Some(update.stats);
                }
                crate::types::StepAction::Continue
            };
            execute_cuda_fdm(
                BackendTarget::Fdm,
                "gpu",
                ExecutionMode::Strict,
                &plan,
                2.0e-15,
                &outputs,
                Some(crate::types::LiveStepConsumer {
                    grid: plan.grid.cells,
                    field_cadence: crate::LiveFieldCadence::every_n_steps(u64::MAX),
                    initial_snapshot: false,
                    display_selection: None,
                    interrupt_requested: None,
                    on_step: &mut on_step,
                }),
                None,
                None,
            )
            .expect("strict CUDA run with live observations must complete");
            let stats = observed.expect("the first accepted step must publish a live snapshot");
            assert!(stats.kind.is_physical_observation());
            assert!(
                stats.e_ext < 0.0,
                "missing Zeeman energy with {name} output"
            );
            assert!(
                stats.e_total < 0.0,
                "missing total energy with {name} output"
            );
            assert!(
                stats.max_torque_T > 0.0,
                "missing torque with {name} output"
            );
        }
    }

    #[test]
    fn adaptive_relaxation_requires_measured_torque_between_sparse_outputs() {
        let mut plan = FdmPlanIR::default();
        plan.integrator = Some(IntegratorChoice::Rk23);
        plan.fixed_timestep = Some(1.0e-15);
        plan.adaptive_timestep = None;
        plan.relaxation = Some(fullmag_ir::RelaxationControlIR {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(0.795774715459),
                energy_tolerance_j: None,
                max_steps: Some(200_000),
                max_relaxation_time_s: Some(2.0e-9),
            },
        });
        let outputs = vec![OutputIR::Scalar {
            name: "E_total".to_string(),
            every_seconds: 1.0e-9,
        }];

        let fixed = resolve_observation_policy(&plan, &outputs, false);
        assert_eq!(fixed.native.mode, NativeStatsMode::Control);
        assert_eq!(fixed.native.stride, 1);

        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-7,
            rtol: 0.0,
            dt_initial: Some(1.0e-15),
            dt_min: 1.0e-17,
            dt_max: Some(1.0e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        let adaptive = resolve_observation_policy(&plan, &outputs, false);
        assert_eq!(adaptive.native.mode, NativeStatsMode::Full);
        assert_eq!(adaptive.native.stride, 1);
        assert_eq!(
            adaptive.native.quantity_mask,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_ALL
        );
    }

    fn headless_adaptive_plan() -> FdmPlanIR {
        let mut plan = FdmPlanIR::default();
        plan.grid = GridDimensions { cells: [1, 1, 1] };
        plan.cell_size = [5.0e-9; 3];
        plan.region_mask = vec![0];
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]];
        plan.material = FdmMaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 13.0e-12,
            damping: 0.1,
            ..Default::default()
        };
        plan.gyromagnetic_ratio = 2.211e5;
        plan.precision = ExecutionPrecision::Double;
        plan.exchange_bc = ExchangeBoundaryCondition::Neumann;
        plan.integrator = Some(IntegratorChoice::Rk23);
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-6,
            rtol: 0.0,
            dt_initial: Some(1.0e-15),
            dt_min: 1.0e-16,
            dt_max: Some(2.0e-15),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        plan.enable_exchange = false;
        plan.enable_demag = false;
        plan.external_field = Some([0.0, 0.0, 8.0e5]);
        plan.relaxation = None;
        plan
    }

    #[test]
    fn llg_adaptive_batch_clips_legal_one_ulp_endpoint_without_crossing_dt_min() {
        if !super::super::native::is_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "native CUDA is required for adaptive endpoint clipping");
            return;
        }
        let h = 1.0e-15_f64;
        let target = h.next_down();
        for integrator in [IntegratorChoice::Rk23, IntegratorChoice::Rk45] {
            for precision in [ExecutionPrecision::Single, ExecutionPrecision::Double] {
                let mut plan = headless_adaptive_plan();
                plan.integrator = Some(integrator);
                plan.precision = precision;
                plan.precision_policy = fullmag_ir::FdmPrecisionPolicyIR::resolve(precision);
                let policy = plan.adaptive_timestep.as_mut().unwrap();
                policy.dt_min = h / 2.0;
                policy.dt_max = Some(h);
                // The second full step would miss this target by one ULP.
                let second = (2.0 * h).next_down();
                assert_eq!(super::adaptive_batch_limit(
                    super::FieldScheduleClock::Solver, policy, 0.0, h, second, second, 64,
                ), 1);
                for end in [target, second] {
                    let outputs = [OutputIR::Scalar {
                        name: "E_total".to_string(),
                        every_seconds: end,
                    }];
                    let executed = execute_cuda_fdm(
                        BackendTarget::Fdm, "gpu", ExecutionMode::Strict, &plan,
                        end, &outputs, None, None, None,
                    ).expect("CUDA must receive an admissible interval at the stage end");
                    let receipt = executed.provenance.fdm_gpu_execution_receipt.as_ref().unwrap();
                    assert_eq!(receipt.executed, "cuda_fdm");
                    assert_eq!(receipt.fallback_count, 0);
                    let step = executed.result.steps.last().unwrap();
                    assert_eq!(step.time, end);
                    assert_eq!(step.dt, if end == target { end } else { end - h });
                }
            }
        }
    }

    #[test]
    fn llg_adaptive_batches_avoid_empty_graph_launches_at_output_boundaries() {
        if !super::super::native::is_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "native CUDA is required for adaptive launch accounting");
            return;
        }
        let mut plan = headless_adaptive_plan();
        plan.integrator = Some(IntegratorChoice::Rk45);
        // All deadlines are exactly representable. No output requires interpolation.
        let h = 2.0_f64.powi(-49);
        let policy = plan.adaptive_timestep.as_mut().unwrap();
        policy.dt_initial = Some(h);
        policy.dt_max = Some(h);
        policy.dt_min = h / 8.0;
        let run = |cadence: u64| {
            let outputs = [OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: cadence as f64 * h,
            }];
            let executed = execute_cuda_fdm(
                BackendTarget::Fdm, "gpu", ExecutionMode::Strict, &plan,
                32.0 * h, &outputs, None, None, None,
            ).expect("bounded graph batches must reach the requested time");
            let receipt = executed.provenance.fdm_gpu_execution_receipt.as_ref().unwrap();
            assert_eq!(receipt.executed, "cuda_fdm");
            assert_eq!(receipt.fallback_count, 0);
            let controls = receipt.adaptive_execution.as_ref().unwrap();
            assert_eq!(controls.realization, "cuda_conditional_graph_batched_v1");
            assert!(controls.accounting_valid);
            assert_eq!(controls.graph_launch_count, 32);
            assert_eq!(executed.result.steps.last().unwrap().time, 32.0 * h);
            eprintln!("LLG batches cadence={cadence} launches={} terminal_syncs={} control_d2h_bytes={}",
                controls.graph_launch_count, controls.terminal_control_host_sync_count,
                controls.terminal_control_d2h_bytes);
            (executed.result.final_magnetization, controls.terminal_control_host_sync_count)
        };
        let (dense, dense_syncs) = run(1);
        let (sparse, sparse_syncs) = run(16);
        assert!(sparse_syncs < dense_syncs);
        assert_eq!(dense.len(), 1);
        assert_eq!(dense, sparse);
    }

    #[test]
    fn headless_adaptive_runner_batches_between_output_boundaries() {
        if !super::super::native::is_cuda_available() {
            eprintln!("skipping CUDA adaptive runner batch contract: native CUDA unavailable");
            return;
        }
        let plan = headless_adaptive_plan();
        let outputs = vec![
            OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 5.0e-15,
            },
            OutputIR::Field {
                name: "m".to_string(),
                every_seconds: 5.0e-15,
            },
        ];

        let executed = execute_cuda_fdm(
            BackendTarget::Fdm,
            "gpu",
            ExecutionMode::Strict,
            &plan,
            2.0e-14,
            &outputs,
            None,
            None,
            None,
        )
        .expect("headless adaptive CUDA execution must complete");

        let final_step = executed
            .result
            .steps
            .last()
            .expect("scheduled scalar observations must be published");
        assert!((final_step.time - 2.0e-14).abs() <= 1.0e-18);
        assert!(final_step.e_total.is_finite());
        assert!(final_step.max_h_eff.is_finite());
        assert_eq!(executed.field_snapshot_count, 5);
        let adaptive = executed
            .provenance
            .fdm_gpu_execution_receipt
            .as_ref()
            .and_then(|receipt| receipt.adaptive_execution.as_ref())
            .expect("adaptive execution telemetry must be published");
        assert_eq!(adaptive.realization, "cuda_conditional_graph_batched_v1");
        assert!(adaptive.accounting_valid);
        assert!(adaptive.graph_launch_count > adaptive.terminal_control_host_sync_count);
        assert_eq!(adaptive.step_completion_host_sync_count, 0);
        assert_eq!(
            adaptive.stats_none_host_sync_count,
            adaptive.terminal_control_host_sync_count
        );
        let observation = executed
            .provenance
            .fdm_gpu_observation_policy
            .as_ref()
            .expect("resolved observation policy must be published");
        assert_eq!(observation.requested_contract, "scheduled_outputs");
        assert_eq!(observation.resolved_mode, "requested");
        assert_eq!(observation.executed_mode, "requested");
        assert_eq!(
            observation.executed_quantity_mask,
            fullmag_fdm_sys::FULLMAG_FDM_STATS_QUANTITY_E_TOTAL
        );
        let endpoint = executed
            .provenance
            .fdm_gpu_endpoint_cache_telemetry
            .as_ref()
            .expect("endpoint cache telemetry must be published");
        assert!(endpoint.cache_identity_valid);
        assert!(endpoint.stats_snapshot_request_count > 0);
        assert_eq!(endpoint.demag_evaluation_count, 0);
    }
}

#[cfg(all(test, feature = "cuda"))]
mod thermal_replay_tests {
    use super::execute_cuda_fdm;
    use crate::fdm::gpu::cuda::native::is_cuda_available;
    use fullmag_ir::{
        BackendTarget, ExecutionMode, ExecutionPrecision, FdmMaterialIR, FdmPlanIR, GridDimensions,
        IntegratorChoice, OutputIR, SeedPolicy, ThermalSeedConfig,
    };

    #[test]
    fn cuda_thermal_entropy_replays_100_steps_independent_of_sampling() {
        if !is_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "CUDA is required for thermal replay qualification");
            eprintln!("skipping thermal replay: native CUDA unavailable");
            return;
        }
        let mut plan = FdmPlanIR {
            grid: GridDimensions { cells: [1, 1, 1] },
            cell_size: [5.0e-9; 3],
            region_mask: vec![0],
            initial_magnetization: vec![[0.8, 0.0, 0.6]],
            material: FdmMaterialIR {
                saturation_magnetisation: 8.0e5,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(1.0e-14),
            temperature: Some(300.0),
            thermal_seed_config: Some(ThermalSeedConfig::default()),
            enable_exchange: false,
            enable_demag: false,
            external_field: Some([0.0, 0.0, 8.0e5]),
            ..Default::default()
        };
        let run = |plan: &FdmPlanIR, cadence: f64| {
            let outputs = [OutputIR::Scalar { name: "E_total".into(), every_seconds: cadence }];
            execute_cuda_fdm(BackendTarget::Fdm, "gpu", ExecutionMode::Strict, plan,
                1.0e-12, &outputs, None, None, None).expect("strict thermal CUDA run")
        };
        let original = run(&plan, 5.0e-13);
        let seed = original.provenance.random_seed.filter(|seed| *seed != 0)
            .expect("entropy must resolve to a nonzero seed");
        let original_telemetry = original.provenance.fdm_gpu_step_transaction_telemetry.as_ref()
            .expect("original accepted interval telemetry");
        assert!(original_telemetry.accounting_valid);
        assert_eq!(original_telemetry.accepted_step_index, 100);
        plan.thermal_seed_config = Some(ThermalSeedConfig {
            policy: SeedPolicy::Fixed, seed: Some(seed), runtime_stream: None,
        });
        let replay = run(&plan, 1.0e-14);
        let replay_telemetry = replay.provenance.fdm_gpu_step_transaction_telemetry.as_ref()
            .expect("replayed accepted interval telemetry");
        assert!(replay_telemetry.accounting_valid);
        assert_eq!(replay_telemetry.accepted_step_index, 100);
        assert_eq!(replay.provenance.random_seed, Some(seed));
        assert_eq!(replay.result.final_magnetization, original.result.final_magnetization);
        assert_ne!(replay.result.steps.len(), original.result.steps.len());
    }
}
