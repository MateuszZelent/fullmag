//! LLG overdamped relaxation specifics for FEM.
//!
//! The overdamped LLG is the primary production relaxation algorithm for FEM.
//! It reuses the standard LLG time-stepping pipeline with the precession term
//! disabled:
//!
//! ```text
//! dm/dt = -α γ_eff m × (m × H_eff)   [pure damping, no precession]
//! ```
//!
//! In the native ABI this translates to setting the `precession_enabled` flag
//! to `false`.  The integrator (Heun/RK4/RK23/RK45) and adaptive dt policy
//! are independent of this choice.

use fullmag_ir::{FemPlanIR, IntegratorChoice, RelaxationAlgorithmIR, RelaxationControlIR};

#[cfg(feature = "fem-native")]
use crate::artifact_pipeline::{apply_artifact_enqueue_metrics, ArtifactRecorder};
#[cfg(feature = "fem-native")]
use crate::dispatch::FemEngine;
#[cfg(feature = "fem-native")]
use crate::interactive_runtime::{
    cached_display_refresh_due, display_is_global_scalar, display_refresh_due,
};
#[cfg(feature = "fem-native")]
use crate::native_fem::NativeFemBackend;
use crate::relaxation::llg_overdamped_uses_pure_damping;
#[cfg(feature = "fem-native")]
use crate::relaxation::{RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation};
#[cfg(feature = "fem-native")]
use crate::schedules::{FieldScheduleClock, OutputSchedule};
#[cfg(feature = "fem-native")]
use crate::solver_profile::{current_thread_cpu_time_ns, elapsed_current_thread_cpu_ns};
#[cfg(feature = "fem-native")]
use crate::solver_recovery::StepRecovery;
#[cfg(feature = "fem-native")]
use serde::{Deserialize, Serialize};
use crate::types::{ExecutionProvenance, RelaxationControllerPolicyProvenance};
#[cfg(feature = "fem-native")]
use crate::types::{LiveStepConsumer, RunError, StepAction, StepStats, StepUpdate};

#[cfg(feature = "fem-native")]
use super::preview::FemPreviewHandoff;
#[cfg(feature = "fem-native")]
use super::scalars::{ensure_fem_object_scalars, publish_initial_scalar_without_field_snapshot};

#[cfg(feature = "fem-native")]
const FEM_LLG_RECOVERY_SCHEMA_V2: u32 = 2;

#[cfg(feature = "fem-native")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct FemLlgScheduleRecoveryV1 {
    name: String,
    every_seconds_bits: u64,
    next_time_bits: u64,
    last_sampled_time_bits: Option<u64>,
}

#[cfg(feature = "fem-native")]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptBoundary {
    next_dt_bits: u64,
    cpu_poisson_bytes: usize,
    outputs: crate::script_recovery::OutputPrefix,
}

#[cfg(feature = "fem-native")]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FemLlgRecoveryMetadataV2 {
    schema_version: u32,
    plan: FemLlgRecoveryPlan,
    accepted_dt_bits: u64,
    native_control: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    script: Option<ScriptBoundary>,
}

#[cfg(feature = "fem-native")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct FemLlgRecoveryPlan {
    engine: String,
    node_count: usize,
    integrator: IntegratorChoice,
    // Keep the worker wire key. For adaptive scripts this is the clock bound.
    fixed_timestep_bits: u64,
    stage_start_time_bits: u64,
    waveform_origin_time_bits: u64,
    until_time_bits: u64,
    precession_enabled: bool,
    overdamped: bool,
    max_steps: Option<u64>,
    max_relaxation_time_bits: Option<u64>,
    field_schedules: Vec<FemLlgScheduleRecoveryV1>,
}

#[cfg(feature = "fem-native")]
pub(crate) fn verify_script_outputs(
    control: &std::path::Path,
    reader: impl std::io::Read,
    binary_bytes: u64,
) -> Result<(), RunError> {
    let saved: FemLlgRecoveryMetadataV2 =
        serde_json::from_reader(reader).map_err(|e| RunError {
            message: format!("invalid script checkpoint metadata: {e}"),
        })?;
    let script = saved.script.ok_or_else(|| RunError {
        message: "the checkpoint does not contain script outputs".into(),
    })?;
    let nodes = saved.plan.node_count;
    let expected = (nodes as u64)
        .checked_mul(24)
        .and_then(|n| n.checked_add(script.cpu_poisson_bytes as u64));
    if nodes == 0 || expected != Some(binary_bytes) {
        return Err(RunError {
            message: "the checkpoint field or CPU Poisson record length changed".into(),
        });
    }
    script
        .outputs
        .verify(control, nodes)
        .map_err(|message| RunError { message })
}

#[cfg(feature = "fem-native")]
fn fem_llg_engine_tag(engine: FemEngine) -> &'static str {
    match engine {
        FemEngine::CpuNative => "fem_native_cpu",
        FemEngine::NativeGpu => "fem_native_gpu",
    }
}

#[cfg(feature = "fem-native")]
fn fem_llg_recovery_metadata(
    plan: &FemPlanIR,
    engine: FemEngine,
    node_count: usize,
    until_time_s: f64,
    field_schedules: &[OutputSchedule],
) -> Result<FemLlgRecoveryPlan, RunError> {
    let integrator = plan.integrator.ok_or_else(|| RunError {
        message: "FEM LLG recovery requires an explicitly resolved integrator".into(),
    })?;
    let timestep_limit = plan
        .fixed_timestep
        .or_else(|| plan.adaptive_timestep.as_ref()?.dt_max)
        .filter(|dt| dt.is_finite() && *dt > 0.0)
        .ok_or_else(|| RunError {
            message: "FEM LLG recovery requires a finite positive timestep limit".into(),
        })?;
    let relaxation = plan.relaxation.as_ref();
    let step_limited_horizon = until_time_s == f64::INFINITY
        && relaxation.is_some_and(|control| {
            control.algorithm == RelaxationAlgorithmIR::LlgOverdamped
                && control.stop.max_relaxation_time_s.is_none()
                && control.stop.max_steps.is_some_and(|steps| steps > 0)
        });
    let start = plan.time_stage.start_time_s;
    let origin = plan.time_stage.waveform_origin_time_s();
    let finite_horizon = until_time_s.is_finite() && until_time_s >= start;
    if !start.is_finite()
        || start < 0.0
        || !origin.is_finite()
        || origin < 0.0
        || origin > start
        || !(finite_horizon || step_limited_horizon)
    {
        return Err(RunError {
            message: "FEM LLG checkpoint has an invalid stage clock or termination horizon".into(),
        });
    }
    let field_schedules = field_schedules
        .iter()
        .map(|schedule| FemLlgScheduleRecoveryV1 {
            name: schedule.name.clone(),
            every_seconds_bits: schedule.every_seconds.to_bits(),
            next_time_bits: schedule.next_time.to_bits(),
            last_sampled_time_bits: schedule.last_sampled_time.map(f64::to_bits),
        })
        .collect();
    Ok(FemLlgRecoveryPlan {
        engine: fem_llg_engine_tag(engine).to_string(),
        node_count,
        integrator,
        fixed_timestep_bits: timestep_limit.to_bits(),
        stage_start_time_bits: plan.time_stage.start_time_s.to_bits(),
        waveform_origin_time_bits: plan.time_stage.waveform_origin_time_s().to_bits(),
        until_time_bits: until_time_s.to_bits(),
        precession_enabled: !llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()),
        overdamped: relaxation.is_some_and(|control| {
            control.algorithm == RelaxationAlgorithmIR::LlgOverdamped
        }),
        max_steps: relaxation.and_then(|control| control.stop.max_steps),
        max_relaxation_time_bits: relaxation
            .and_then(|control| control.stop.max_relaxation_time_s)
            .map(f64::to_bits),
        field_schedules,
    })
}

/// Check the requested interval without accepting arbitrary overshoots.
/// A clipped pulse endpoint can be one ULP beyond the re-added clock.
#[cfg(any(feature = "fem-native", test))]
fn valid_accepted_fem_step_time(
    current_time: f64,
    requested_dt: f64,
    accepted_time: f64,
    scheduled_events: &[f64],
) -> bool {
    let nominal_endpoint = current_time + requested_dt;
    if !current_time.is_finite()
        || !requested_dt.is_finite()
        || requested_dt <= 0.0
        || !nominal_endpoint.is_finite()
        || !accepted_time.is_finite()
        || accepted_time <= current_time
    {
        return false;
    }
    accepted_time <= nominal_endpoint
        || (crate::time_events::same_physical_time(accepted_time, nominal_endpoint)
            && scheduled_events.iter().any(|&event| {
                event == accepted_time && requested_dt == event - current_time
            }))
}

#[cfg(feature = "fem-native")]
fn checkpoint_step_limit(fixed: bool, proposal: f64, requested: f64) -> f64 {
    // Adaptive scheduling may extend a proposal to avoid a subminimum tail.
    if fixed { proposal } else { requested }
}

#[cfg(feature = "fem-native")]
fn validate_accepted_fem_clock(
    start: f64,
    horizon: f64,
    fixed_dt: f64,
    accepted_time_s: f64,
    accepted_dt: f64,
    events: &[f64],
) -> Result<(), RunError> {
    // A grid correction and an event snap can round in the same direction.
    // Beyond two ULPs the schedule must reproduce the delta exactly.
    let previous = accepted_time_s - accepted_dt;
    if !accepted_time_s.is_finite()
        || accepted_time_s <= start
        || (accepted_time_s > horizon
            && !crate::time_events::same_physical_time(accepted_time_s, horizon))
        || !accepted_dt.is_finite()
        || accepted_dt <= 0.0
        || (accepted_dt > fixed_dt
            && !crate::time_events::same_physical_time(accepted_time_s, previous + fixed_dt)
            && crate::time_events::native_fem_fixed_event_dt(previous, fixed_dt, events).ok()
                != Some(accepted_dt))
    {
        return Err(RunError {
            message: "FEM LLG checkpoint has an invalid measured time or accepted timestep".into(),
        });
    }
    Ok(())
}

#[cfg(feature = "fem-native")]
#[allow(clippy::too_many_arguments)]
fn validate_fem_llg_recovery_metadata(
    metadata: &FemLlgRecoveryMetadataV2,
    plan: &FemPlanIR,
    engine: FemEngine,
    node_count: usize,
    until_time_s: f64,
    field_schedules: &[OutputSchedule],
    accepted_time_s: f64,
    events: &[f64],
) -> Result<(), RunError> {
    let expected = fem_llg_recovery_metadata(
        plan,
        engine,
        node_count,
        until_time_s,
        field_schedules,
    )?;
    let saved = &metadata.plan;
    validate_accepted_fem_clock(
        plan.time_stage.start_time_s,
        until_time_s,
        f64::from_bits(expected.fixed_timestep_bits),
        accepted_time_s,
        f64::from_bits(metadata.accepted_dt_bits),
        events,
    )?;
    let compatible = metadata.schema_version == FEM_LLG_RECOVERY_SCHEMA_V2
        && saved.engine == expected.engine
        && saved.node_count == expected.node_count
        && saved.integrator == expected.integrator
        && saved.fixed_timestep_bits == expected.fixed_timestep_bits
        && saved.stage_start_time_bits == expected.stage_start_time_bits
        && saved.waveform_origin_time_bits == expected.waveform_origin_time_bits
        && saved.until_time_bits == expected.until_time_bits
        && saved.precession_enabled == expected.precession_enabled
        && saved.overdamped == expected.overdamped
        && saved.max_steps == expected.max_steps
        && saved.max_relaxation_time_bits == expected.max_relaxation_time_bits
        && saved.field_schedules.len() == expected.field_schedules.len();
    if !compatible {
        return Err(RunError {
            message: "selected FEM LLG checkpoint does not match this engine, plan clock, integrator, or output schedule".into(),
        });
    }
    let stage_start = plan.time_stage.start_time_s;
    for (saved_schedule, expected_schedule) in
        saved.field_schedules.iter().zip(&expected.field_schedules)
    {
        let next_time = f64::from_bits(saved_schedule.next_time_bits);
        let last_sampled_time = saved_schedule.last_sampled_time_bits.map(f64::from_bits);
        if saved_schedule.name != expected_schedule.name
            || saved_schedule.every_seconds_bits != expected_schedule.every_seconds_bits
            || !next_time.is_finite()
            || next_time < stage_start
            || last_sampled_time.is_some_and(|time| {
                !time.is_finite() || time < stage_start || time > accepted_time_s + crate::schedules::OUTPUT_TIME_TOLERANCE
            })
        {
            return Err(RunError {
                message: "selected FEM LLG checkpoint has an invalid field-output schedule cursor".into(),
            });
        }
    }
    Ok(())
}

#[cfg(feature = "fem-native")]
fn encode_fem_llg_magnetization(magnetization: &[[f64; 3]]) -> Result<Vec<u8>, RunError> {
    let byte_len = magnetization
        .len()
        .checked_mul(3)
        .and_then(|count| count.checked_mul(std::mem::size_of::<f64>()))
        .ok_or_else(|| RunError {
            message: "FEM LLG checkpoint magnetization size overflow".into(),
        })?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(byte_len).map_err(|error| RunError {
        message: format!("allocating FEM LLG checkpoint magnetization failed: {error}"),
    })?;
    for value in magnetization.iter().flatten() {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    Ok(bytes)
}

#[cfg(feature = "fem-native")]
fn decode_fem_llg_magnetization(
    bytes: &[u8],
    node_count: usize,
) -> Result<Vec<[f64; 3]>, RunError> {
    let expected_len = node_count
        .checked_mul(3)
        .and_then(|count| count.checked_mul(std::mem::size_of::<f64>()))
        .ok_or_else(|| RunError {
            message: "FEM LLG checkpoint magnetization size overflow".into(),
        })?;
    if bytes.len() != expected_len {
        return Err(RunError {
            message: "FEM LLG checkpoint magnetization payload has the wrong length".into(),
        });
    }
    let values = bytes
        .chunks_exact(std::mem::size_of::<f64>())
        .map(|chunk| f64::from_le_bytes(chunk.try_into().expect("eight-byte f64 chunk")))
        .collect::<Vec<_>>();
    Ok(values
        .chunks_exact(3)
        .map(|value| [value[0], value[1], value[2]])
        .collect())
}

#[cfg(feature = "fem-native")]
fn save_fem_llg_checkpoint(
    recovery: &StepRecovery,
    backend: &NativeFemBackend,
    plan: &FemPlanIR,
    engine: FemEngine,
    node_count: usize,
    until_time_s: f64,
    field_schedules: &[OutputSchedule],
    stats: &StepStats,
    output: Option<(&ArtifactRecorder, f64)>,
) -> Result<(), RunError> {
    let mut script = if let Some((artifacts, next_dt)) = output {
        let outputs = artifacts.checkpoint_outputs()?;
        if outputs.last.step != stats.step || outputs.last.time != stats.time {
            return Err(RunError {
                message: "the FEM output and solver checkpoint clocks differ".into(),
            });
        }
        Some(ScriptBoundary {
            next_dt_bits: next_dt.to_bits(),
            cpu_poisson_bytes: 0,
            outputs,
        })
    } else {
        None
    };
    let magnetization = super::snapshots::copy_native_fem_field_snapshot(backend, "m", node_count)?;
    let mut payload = encode_fem_llg_magnetization(&magnetization)?;
    if let Some(boundary) = &mut script {
        if plan.enable_demag && matches!(engine, FemEngine::CpuNative) {
            boundary.cpu_poisson_bytes = backend.append_cpu_poisson_checkpoint(&mut payload)?;
        }
    }
    let descriptor = fem_llg_recovery_metadata(
        plan,
        engine,
        node_count,
        until_time_s,
        field_schedules,
    )?;
    let metadata = FemLlgRecoveryMetadataV2 {
        schema_version: FEM_LLG_RECOVERY_SCHEMA_V2,
        plan: descriptor,
        accepted_dt_bits: stats.dt.to_bits(),
        native_control: backend.export_accepted_control(stats.step, stats.time)?,
        script,
    };
    recovery.save_binary(stats.step, stats.time, &metadata, &payload)
}

fn convergence_controller_policy() -> RelaxationControllerPolicyProvenance {
    RelaxationControllerPolicyProvenance {
        policy_id: "relaxation_convergence_v1".to_string(),
        torque_confirmation_samples: 3,
        energy_increase_relative_tolerance: 1.0e-10,
        energy_increase_absolute_tolerance_j: 1.0e-30,
        tightening_factor: std::f64::consts::FRAC_1_SQRT_2,
        max_error_floor: 1.0e-9,
    }
}

// ── Algorithm predicate ───────────────────────────────────────────────────────

/// Returns `true` if `plan` requests overdamped LLG (precession disabled).
///
/// Equivalent to checking `plan.relaxation.algorithm == LlgOverdamped`, but
/// goes through the shared helper in `relaxation.rs` so the logic is not
/// duplicated.
pub fn uses_pure_damping(plan: &FemPlanIR) -> bool {
    llg_overdamped_uses_pure_damping(plan.relaxation.as_ref())
}

/// Returns `true` when the plan represents any form of relaxation (not a
/// time-evolution stage).
pub fn is_relax_stage(plan: &FemPlanIR) -> bool {
    plan.relaxation.is_some()
}

// ── Recommended integrators ───────────────────────────────────────────────────

/// Returns the recommended default integrator for LLG overdamped FEM
/// relaxation given the user's damping parameter.
///
/// | α               | Recommended     | Rationale                              |
/// |-----------------|-----------------|----------------------------------------|
/// | < 0.1           | RK45            | precession residuals survive, need accuracy |
/// | 0.1 – 0.5       | RK45 or RK23    | balanced; RK45 preferred               |
/// | > 0.5           | Heun or RK23    | fast convergence, step cost matters    |
pub fn recommended_integrator(damping: f64) -> IntegratorChoice {
    if damping > 0.5 {
        IntegratorChoice::Heun
    } else {
        IntegratorChoice::Rk45
    }
}

// ── Provenance helpers ────────────────────────────────────────────────────────

/// Fills `provenance` with overdamped LLG algorithm fields.
///
/// Called after the stage is dispatched to the backend so that the resolved
/// fields (integrator, dt policy, precession flag) are recorded correctly.
pub fn fill_provenance(provenance: &mut ExecutionProvenance, plan: &FemPlanIR) {
    let pure_damping = uses_pure_damping(plan);
    let Some(integrator) = plan.integrator else {
        provenance.requested_integrator = None;
        provenance.resolved_integrator = None;
        return;
    };
    let integrator_label = match integrator {
        IntegratorChoice::Heun => "heun",
        IntegratorChoice::Rk4 => "rk4",
        IntegratorChoice::Rk23 => "rk23",
        IntegratorChoice::Rk45 => "rk45",
        IntegratorChoice::Abm3 => "abm3",
    };

    provenance.requested_integrator = Some(integrator_label.to_string());
    provenance.resolved_integrator = Some(integrator_label.to_string());

    // Record whether precession was suppressed.
    if pure_damping {
        provenance.requested_energy_minimizer = Some("llg_overdamped".to_string());
        provenance.resolved_energy_minimizer = Some("llg_overdamped".to_string());
        if let Some(timestep_policy) = provenance.timestep_policy.as_mut() {
            timestep_policy.relaxation_controller = Some(convergence_controller_policy());
        }
    }
}

// ── LLG overdamped mode description ──────────────────────────────────────────

/// Returns a log-level string describing how the LLG is configured.
///
/// Used in runtime startup messages (mirrors `native_fem_llg_mode` in
/// `dispatch.rs` but scoped to this module).
pub fn llg_mode_label(plan: &FemPlanIR) -> &'static str {
    match (uses_pure_damping(plan), plan.relaxation.as_ref()) {
        (true, _) => "overdamped (precession disabled)",
        (false, Some(ctrl)) if ctrl.algorithm == RelaxationAlgorithmIR::LlgOverdamped => {
            "llg_overdamped with precession (high damping not set)"
        }
        _ => "full LLG (precession + damping)",
    }
}

// ── Stop-criteria summary ─────────────────────────────────────────────────────

/// Produces a human-readable summary of the active stop criteria for an
/// overdamped LLG stage.  Used in startup log messages.
pub fn stop_summary(control: &RelaxationControlIR) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = control.stop.torque_tolerance_apm {
        parts.push(format!("torque ≤ {:.2e} A/m", t));
    }
    if let Some(e) = control.stop.energy_tolerance_j {
        parts.push(format!("ΔE_50steps ≤ {:.2e} J", e));
    }
    if let Some(s) = control.stop.max_steps {
        parts.push(format!("max_steps = {}", s));
    }
    if let Some(t) = control.stop.max_relaxation_time_s {
        parts.push(format!("max_relaxation_time = {:.3e} s", t));
    }
    if parts.is_empty() {
        "no stop criteria (runs until cancelled)".to_string()
    } else {
        parts.join(", ")
    }
}

/// A delayed display handoff cannot satisfy a texture sample at this step.
#[cfg(feature = "fem-native")]
fn has_current_texture_magnetization(update: &StepUpdate) -> bool {
    update.magnetization.is_some()
        && update.magnetization_carrier.as_ref().is_some_and(|carrier| {
            carrier.source_clock.accepted_step == update.stats.step
                && carrier.source_clock.time_seconds.to_bits() == update.stats.time.to_bits()
        })
}

#[cfg(feature = "fem-native")]
pub(crate) struct LlgOverdampedExecution {
    pub(crate) latest_stats: Option<StepStats>,
    pub(crate) backend_completion: Option<fullmag_ir::StageCompletionIR>,
    pub(crate) cancelled: bool,
    pub(crate) paused: bool,
    pub(crate) preview_handoff: FemPreviewHandoff,
}

#[cfg(feature = "fem-native")]
pub(crate) fn execute_llg_overdamped(
    backend: &mut NativeFemBackend,
    engine: FemEngine,
    plan: &FemPlanIR,
    fem_mesh_generation_id: &Option<String>,
    until_seconds: f64,
    time_event_schedule_s: &[f64],
    node_count: usize,
    dt: f64,
    dt_is_fixed: bool,
    current_stats: StepStats,
    live: Option<&mut LiveStepConsumer<'_>>,
    artifacts: &mut ArtifactRecorder,
    steps: &mut Vec<StepStats>,
    energy_plateau: &mut RelaxationEnergyPlateauWindow,
    field_schedules: &mut [OutputSchedule],
    last_preview_revision: Option<u64>,
) -> Result<LlgOverdampedExecution, RunError> {
    execute_llg_overdamped_with_vortex(
        backend,
        engine,
        plan,
        fem_mesh_generation_id,
        until_seconds,
        time_event_schedule_s,
        node_count,
        dt,
        dt_is_fixed,
        current_stats,
        live,
        artifacts,
        steps,
        energy_plateau,
        field_schedules,
        last_preview_revision,
        None,
        None,
        false,
    )
}

#[cfg(feature = "fem-native")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_llg_overdamped_with_vortex(
    backend: &mut NativeFemBackend,
    engine: FemEngine,
    plan: &FemPlanIR,
    fem_mesh_generation_id: &Option<String>,
    until_seconds: f64,
    time_event_schedule_s: &[f64],
    node_count: usize,
    mut dt: f64,
    dt_is_fixed: bool,
    mut current_stats: StepStats,
    mut live: Option<&mut LiveStepConsumer<'_>>,
    artifacts: &mut ArtifactRecorder,
    steps: &mut Vec<StepStats>,
    energy_plateau: &mut RelaxationEnergyPlateauWindow,
    field_schedules: &mut [OutputSchedule],
    mut last_preview_revision: Option<u64>,
    vortex_during_run: Option<&crate::native_fem::mtj_transport::NativeFemVortexTrackerContext>,
    mut thermal_spectrum: Option<&mut crate::spin_wave_sampling::ThermalSpectrumCapture>,
    require_gpu_step_receipt: bool,
) -> Result<LlgOverdampedExecution, RunError> {
    let output_clock = FieldScheduleClock::for_fem(plan, until_seconds);
    let separate_field_schedules = artifacts.separates_fem_llg_field_schedules(plan);
    let mut current_time = plan.time_stage.start_time_s;
    let recovery = artifacts.solver_recovery();
    let physical_clock = matches!(output_clock, FieldScheduleClock::Fem { .. });
    let mut physical_boundaries =
        crate::time_events::resolved_stage_drive_discontinuities_with_origin(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            plan.time_stage.start_time_s,
            plan.time_stage.waveform_origin_time_s(),
            until_seconds,
            0.0,
        );
    let drive_count = physical_boundaries.len();
    let until_seconds = if physical_clock {
        crate::time_events::native_fem_event_end(current_time, until_seconds, &physical_boundaries)
    } else {
        until_seconds
    };
    if physical_clock && until_seconds.is_finite() && physical_boundaries.last() != Some(&until_seconds) {
        physical_boundaries.push(until_seconds);
    }
    let exact_rk45_end = physical_clock && !dt_is_fixed
        && plan.integrator == Some(IntegratorChoice::Rk45);
    // The step limits also apply when the only event is the end of the stage.
    let fixed_grid = dt_is_fixed && until_seconds.is_finite();
    let has_physical_events = fixed_grid
        || (physical_clock && until_seconds.is_finite())
        || time_event_schedule_s
            .iter()
            .any(|&time| time > plan.time_stage.start_time_s && time < until_seconds);
    let at_physical_end = |time| {
        has_physical_events && !exact_rk45_end
            && crate::time_events::at_fem_stage_end(plan.time_stage.start_time_s, time, until_seconds)
    };
    let at_step_limit = |step| {
        plan.relaxation
            .as_ref()
            .and_then(|control| control.stop.max_steps)
            .is_some_and(|limit| step >= limit)
    };
    let has_gpu_continuation = |step: u64, time: f64, stage_completed: bool| {
        time < until_seconds && !at_physical_end(time) && !at_step_limit(step) && !stage_completed
    };
    let mut backend_completion = None;
    let mut resumed_at_checkpoint = false;
    if let Some(recovery) = recovery.as_ref().filter(|recovery| recovery.is_resuming()) {
        let Some((accepted_step, accepted_time_s, metadata, payload)) =
            recovery.restore_binary::<FemLlgRecoveryMetadataV2>()?
        else {
            return Err(RunError {
                message: "selected FEM LLG recovery source did not contain a checkpoint".into(),
            });
        };
        validate_fem_llg_recovery_metadata(
            &metadata,
            plan,
            engine,
            node_count,
            until_seconds,
            field_schedules,
            accepted_time_s,
            time_event_schedule_s,
        )?;
        let poisson_bytes = metadata
            .script
            .as_ref()
            .map_or(0, |script| script.cpu_poisson_bytes);
        let expects_poisson = recovery.script_outputs()
            && plan.enable_demag
            && matches!(engine, FemEngine::CpuNative);
        if (poisson_bytes != 0) != expects_poisson || poisson_bytes > payload.len() {
            return Err(RunError {
                message: "the checkpoint has an invalid CPU Poisson record size".into(),
            });
        }
        let (field, poisson) = payload.split_at(payload.len() - poisson_bytes);
        let magnetization = decode_fem_llg_magnetization(field, node_count)?;
        backend.restore_accepted_state(
            &magnetization,
            accepted_step,
            accepted_time_s,
            f64::from_bits(metadata.plan.waveform_origin_time_bits),
            &metadata.native_control,
        )?;
        let restored_payload = encode_fem_llg_magnetization(
            &super::snapshots::copy_native_fem_field_snapshot(backend, "m", node_count)?,
        )?;
        if restored_payload.as_slice() != field {
            return Err(RunError {
                message: "native FEM accepted-state restore changed magnetization checkpoint bits".into(),
            });
        }
        let mut restored_stats = backend.snapshot_step_stats(node_count)?;
        if restored_stats.step != accepted_step || restored_stats.time != accepted_time_s {
            return Err(RunError {
                message: "native FEM snapshot did not confirm the restored accepted step and absolute time".into(),
            });
        }
        // The startup snapshot can solve Poisson and replace its initial guess.
        if !poisson.is_empty() {
            backend.restore_cpu_poisson_checkpoint(poisson)?;
        }
        if plan.relaxation.is_some() {
            backend_completion = backend.stage_completion()?;
        }
        if require_gpu_step_receipt
            && !has_gpu_continuation(accepted_step, accepted_time_s, backend_completion.is_some())
        {
            return Err(RunError {
                message: "terminal FEM GPU checkpoint cannot supply this attempt's native step receipt".into(),
            });
        }
        if recovery.script_outputs() != metadata.script.is_some() {
            return Err(RunError {
                message: "the checkpoint has a different output policy".into(),
            });
        }
        if let Some(script) = metadata.script.as_ref() {
            let proposal = f64::from_bits(script.next_dt_bits);
            if !proposal.is_finite()
                || proposal <= 0.0
                || (dt_is_fixed && proposal != dt)
                || proposal > f64::from_bits(metadata.plan.fixed_timestep_bits)
            {
                return Err(RunError {
                    message: "the checkpoint has an invalid next timestep".into(),
                });
            }
            script.outputs.replay(
                recovery.script_source_directory()?,
                node_count,
                plan.time_stage.start_time_s,
                accepted_step,
                accepted_time_s,
                artifacts,
                steps,
            )?;
            dt = proposal;
        }
        restored_stats.dt = f64::from_bits(metadata.accepted_dt_bits);
        ensure_fem_object_scalars(&mut restored_stats, plan);
        for (schedule, saved) in field_schedules.iter_mut().zip(&metadata.plan.field_schedules) {
            schedule.next_time = f64::from_bits(saved.next_time_bits);
            schedule.last_sampled_time = saved.last_sampled_time_bits.map(f64::from_bits);
        }
        current_time = accepted_time_s;
        current_stats = restored_stats;

        if let Some(script) = metadata.script {
            // Script cursors were saved after the sample at this boundary.
            current_stats = *script.outputs.last;
        } else {
            let due_fields = field_schedules
                .iter()
                .filter(|schedule| output_clock.output_due(schedule, current_time))
                .map(|schedule| schedule.name.clone())
                .collect::<Vec<_>>();
            let due = super::snapshots::field_sample_targets(
                due_fields.iter().map(String::as_str),
                Vec::new(),
                separate_field_schedules,
            );
            for (name, targets) in due {
                let metrics = super::snapshots::record_field_sample(
                    backend,
                    engine,
                    plan,
                    artifacts,
                    node_count,
                    name,
                    &current_stats,
                    targets,
                )?;
                apply_artifact_enqueue_metrics(&mut current_stats, metrics);
            }
            output_clock.advance_outputs(field_schedules, current_time);
        }
        // Publish the verified source state into the new attempt before any new
        // native step, so another worker failure still has a local recovery point.
        save_fem_llg_checkpoint(
            recovery,
            backend,
            plan,
            engine,
            node_count,
            until_seconds,
            field_schedules,
            &current_stats,
            recovery.script_outputs().then_some((&*artifacts, dt)),
        )?;
        resumed_at_checkpoint = true;
    }
    if let Some(capture) = thermal_spectrum.as_deref_mut() {
        capture.observe(backend, &current_stats)?;
    }
    let mut latest_stats: Option<StepStats> =
        resumed_at_checkpoint.then(|| current_stats.clone());
    let mut cancelled = false;
    let mut paused = false;
    let mut torque_confirmation = RelaxationTorqueConfirmation::default();
    let mut last_cached_preview_revision = last_preview_revision;
    let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
    let mut preview_handoff = FemPreviewHandoff::default();
    let adaptive_bounds = plan
        .adaptive_timestep
        .as_ref()
        .and_then(|policy| policy.dt_max.map(|max| (policy.dt_min, max)));
    let resume_bounds = if thermal_spectrum.is_none() {
        crate::time_events::native_fem_output_resume_bounds(plan)
    } else {
        None
    };
    if let Some(action) = publish_initial_scalar_without_field_snapshot(
        live.as_deref_mut(),
        &current_stats,
        fem_mesh_generation_id,
    ) {
        match action {
            StepAction::Continue => {}
            StepAction::Stop => cancelled = true,
            StepAction::Pause => paused = true,
        }
    }

    let until_label = if until_seconds.is_finite() {
        format!("{until_seconds:.4e}")
    } else {
        "unbounded".to_string()
    };
    eprintln!(
        "[fullmag-runner] native-fem LLG loop: until={} dt_initial={:.4e} \
         max_steps={} torque_tol_Apm={:.4e} torque_tol_T={:.4e} adaptive={}",
        until_label,
        dt,
        plan.relaxation
            .as_ref()
            .and_then(|control| control.stop.max_steps)
            .unwrap_or(0),
        plan.relaxation
            .as_ref()
            .and_then(|control| control.stop.torque_tolerance_apm)
            .unwrap_or(0.0),
        plan.relaxation
            .as_ref()
            .and_then(|control| control.stop.torque_tolerance_apm)
            .map(|value| value * crate::MU0)
            .unwrap_or(0.0),
        !dt_is_fixed,
    );

    let mut pending_initial_snapshot = live
        .as_ref()
        .is_some_and(|consumer| consumer.initial_snapshot);

    let restored_max_steps_reached = resumed_at_checkpoint && at_step_limit(current_stats.step);
    while !cancelled && !paused && current_time < until_seconds
        && !restored_max_steps_reached
        && backend_completion.is_none()
        && !at_physical_end(current_time)
    {
        if pending_initial_snapshot {
            pending_initial_snapshot = false;
            if let Some(live) = live.as_mut() {
                if let Some(display_selection) = live.display_selection.map(|get| get()) {
                    let full_catalog_due = live.field_cadence.publishes_full_catalog();
                    let preview_due = display_refresh_due(
                        last_preview_revision,
                        &display_selection,
                        current_stats.step,
                    );
                    let preview_targets_global_scalar =
                        display_is_global_scalar(&display_selection);
                    let mut live_stats = current_stats.clone();
                    if full_catalog_due {
                        if let Err(error) = backend.sample_direct_spin_torque(plan, &mut live_stats) {
                            eprintln!("[fullmag-runner] native FEM initial spin torque sample: {}", error.message);
                        }
                    }
                    let preview_callback_cpu_started = current_thread_cpu_time_ns();
                    preview_handoff.reset_timings();
                    let preview_start = std::time::Instant::now();
                    let preview_field = if preview_due && !preview_targets_global_scalar {
                        let request = display_selection.preview_request();
                        preview_handoff.request_preview(
                            backend,
                            engine,
                            plan,
                            &request,
                            node_count,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                        )?
                    } else {
                        preview_handoff.poll_active()?
                    };
                    live_stats.preview_wall_time_ns = preview_start.elapsed().as_nanos() as u64;
                    let cached_preview_due = !full_catalog_due
                        && cached_display_refresh_due(
                            last_cached_preview_revision,
                            &display_selection,
                            current_stats.step,
                            live.field_cadence.every_n(),
                        );
                    let cached_start = std::time::Instant::now();
                    let cached_preview_fields = if cached_preview_due {
                        preview_handoff.request_cached_previews(
                            backend,
                            engine,
                            &display_selection,
                            plan,
                            node_count,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                        )?
                    } else if full_catalog_due {
                        None
                    } else {
                        preview_handoff.poll_cached(
                            backend,
                            node_count,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                        )?
                    };
                    let magnetization_payload = if !full_catalog_due {
                        preview_handoff.request_magnetization(
                            backend,
                            node_count,
                            current_stats.step,
                            current_stats.time,
                            current_stats.dt,
                            fem_mesh_generation_id.as_deref(),
                        )?
                    } else {
                        None
                    };
                    preview_handoff.dispatch_staged(backend);
                    live_stats.preview_superseded_count = preview_handoff.take_superseded_count();
                    live_stats.field_materialization_states =
                        preview_handoff.materialization_states();
                    preview_handoff.take_timings().record_into(&mut live_stats);
                    live_stats.cached_preview_wall_time_ns =
                        cached_start.elapsed().as_nanos() as u64;
                    let live_preview_wall_time_ns = live_stats
                        .preview_wall_time_ns
                        .saturating_add(live_stats.cached_preview_wall_time_ns);
                    let field_copy_wall_time_ns = magnetization_payload
                        .as_ref()
                        .map_or(0, |payload| payload.materialization_wall_time_ns);
                    let field_copy_bytes = magnetization_payload
                        .as_ref()
                        .map_or(0, |payload| payload.field_copy_bytes);
                    let magnetization_carrier = magnetization_payload
                        .as_ref()
                        .map(super::preview::live_magnetization_carrier);
                    let magnetization = magnetization_payload.map(|payload| {
                        live_stats.magnetization_source_step = Some(payload.source_step);
                        live_stats.magnetization_source_revision = Some(payload.source_revision);
                        live_stats.magnetization_materialized_at_unix_ms =
                            Some(payload.materialized_at_unix_ms);
                        live_stats.magnetization_materialization_wall_time_ns =
                            Some(payload.materialization_wall_time_ns);
                        payload.values
                    });
                    live_stats.field_copy_wall_time_ns = live_stats
                        .field_copy_wall_time_ns
                        .saturating_add(field_copy_wall_time_ns);
                    live_stats.field_copy_bytes =
                        live_stats.field_copy_bytes.saturating_add(field_copy_bytes);
                    live_stats.wall_time_ns = live_stats
                        .wall_time_ns
                        .saturating_add(live_preview_wall_time_ns)
                        .saturating_add(field_copy_wall_time_ns);
                    live_stats.preview_callback_thread_cpu_time_ns =
                        elapsed_current_thread_cpu_ns(preview_callback_cpu_started);
                    live_stats.preview_callback_thread_cpu_started_ns =
                        preview_callback_cpu_started;
                    let mut update = StepUpdate {
                        coupled_checkpoint: None,
                        stats: live_stats,
                        grid: live.grid,
                        fem_mesh_generation_id: fem_mesh_generation_id.clone(),
                        magnetization,
                        magnetization_carrier,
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
                    };
                    if full_catalog_due {
                        if let Err(error) = super::preview::capture_native_fem_observables(
                            backend, engine, plan, fem_mesh_generation_id.as_deref(), &mut update,
                        ) { eprintln!("[fullmag-runner] native FEM observation: {}", error.message); }
                    }
                    // A catalog capture may fail on an unrelated quantity.
                    // Preserve the independently requested texture field.
                    if !has_current_texture_magnetization(&update) && plan.relaxation.is_none()
                        && current_stats.is_physical_observation()
                        && crate::live_field_cadence::live_texture_due_at(Some(current_stats.time))
                    {
                        super::preview::capture_native_fem_magnetization(
                            backend, engine, plan, fem_mesh_generation_id.as_deref(), &mut update,
                        )?;
                    }
                    let action = (live.on_step)(update);
                    if preview_due {
                        last_preview_revision = Some(display_selection.revision);
                    }
                    if cached_preview_due || full_catalog_due {
                        last_cached_preview_revision = Some(display_selection.revision);
                    }
                    match action {
                        StepAction::Continue => {}
                        StepAction::Stop => {
                            cancelled = true;
                            break;
                        }
                        StepAction::Pause => {
                            paused = true;
                            break;
                        }
                    }
                } else if plan.relaxation.is_none()
                    && current_stats.is_physical_observation()
                    && crate::live_field_cadence::live_texture_due_at(Some(current_stats.time))
                {
                    // A texture stream can be admitted even when display fields
                    // are disabled by the live payload budget. Its initial
                    // state still needs the exact native synchronous field.
                    let mut update = StepUpdate {
                        coupled_checkpoint: None,
                        stats: current_stats.clone(),
                        grid: live.grid,
                        fem_mesh_generation_id: fem_mesh_generation_id.clone(),
                        magnetization: None,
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
                    super::preview::capture_native_fem_magnetization(
                        backend, engine, plan, fem_mesh_generation_id.as_deref(), &mut update,
                    )?;
                    match (live.on_step)(update) {
                        StepAction::Continue => {}
                        StepAction::Stop => { cancelled = true; break; }
                        StepAction::Pause => { paused = true; break; }
                    }
                }
            }
        }

        let preview_schedule_fence_wall_time_ns = preview_handoff.flush_schedule_fence();
        if paused {
            break;
        }
        if physical_boundaries[..drive_count]
            .iter()
            .any(|event| (*event - current_time).abs() <= crate::schedules::OUTPUT_TIME_TOLERANCE)
        {
            backend.invalidate_fsal()?;
        }
        let proposed_dt = dt.min(until_seconds - current_time);
        let dt_step = if fixed_grid {
            crate::time_events::native_fem_fixed_event_dt(current_time, dt, time_event_schedule_s)
                .map_err(|message| RunError { message })?
                .min(until_seconds - current_time)
        } else if has_physical_events {
            crate::time_events::native_fem_physical_event_dt_with_terminal(
                current_time,
                proposed_dt,
                time_event_schedule_s,
                &physical_boundaries,
                adaptive_bounds,
                (plan.integrator == Some(IntegratorChoice::Rk45)).then_some(until_seconds),
            )
            .map_err(|message| RunError { message })?
        } else {
            proposed_dt
        };
        let interrupt_requested = live
            .as_ref()
            .and_then(|consumer| consumer.interrupt_requested);
        let bounded_rk45_stage_end = plan.integrator == Some(IntegratorChoice::Rk45)
            && adaptive_bounds.is_some_and(|(dt_min, _)| dt_step < dt_min)
            && crate::time_events::same_physical_time(current_time + dt_step, until_seconds);
        let Some(mut stats) = backend.step_interruptible_with_terminal_bound(
            dt_step, interrupt_requested, bounded_rk45_stage_end,
        )? else {
            if interrupt_requested
                .is_some_and(|signal| signal.load(std::sync::atomic::Ordering::Relaxed))
            {
                cancelled = true;
                break;
            }
            return Err(RunError {
                message: "native FEM LLG step was interrupted without an active interrupt signal"
                    .to_string(),
            });
        };
        // A terminal rejection may report the preceding accepted state at zero
        // dt. Keep that state's measured timestep and its recovery generation.
        let checkpoint_completion = if recovery.is_some() && plan.relaxation.is_some() {
            backend.stage_completion()?
        } else {
            None
        };
        if recovery.is_some() {
            if let Some(completion) = checkpoint_completion.as_ref() {
                if stats.step == current_stats.step && stats.time == current_time && stats.dt == 0.0 {
                    backend_completion = Some(completion.clone());
                    latest_stats.get_or_insert(stats);
                    break;
                }
            }
            if stats.step <= current_stats.step || stats.time <= current_time {
                return Err(RunError {
                    message: "native FEM checkpoint step or time did not advance".into(),
                });
            }
            validate_accepted_fem_clock(
                plan.time_stage.start_time_s, until_seconds,
                checkpoint_step_limit(dt_is_fixed, dt, dt_step), stats.time, stats.dt,
                time_event_schedule_s,
            )?;
        }
        if has_physical_events
            && !valid_accepted_fem_step_time(
                current_time, dt_step, stats.time, time_event_schedule_s,
            )
        {
            return Err(RunError {
                message: format!(
                    "native FEM reported time {:e} s outside the requested physical step ({current_time:e}, {:e}] s",
                    stats.time, current_time + dt_step
                ),
            });
        }
        stats.preview_schedule_fence_wall_time_ns = preview_schedule_fence_wall_time_ns;
        stats.wall_time_ns = stats
            .wall_time_ns
            .saturating_add(preview_schedule_fence_wall_time_ns);
        ensure_fem_object_scalars(&mut stats, plan);
        if !dt_is_fixed {
            if let Some(next) = crate::time_events::native_fem_next_dt(
                current_time, proposed_dt, dt_step, &stats,
                time_event_schedule_s, &physical_boundaries, resume_bounds,
            ) {
                dt = next;
            } else if stats.dt > 0.0 {
                dt = stats.dt;
            }
        }
        current_time = stats.time;
        latest_stats = Some(stats.clone());
        current_stats = stats.clone();
        // Strict GPU publication needs a real device step in the new attempt.
        // Leave the previous generation selected when no further step can run.
        // Admitted relaxation plans have no Rust torque/energy stop criteria.
        if let Some(recovery) = recovery.as_ref().filter(|recovery| {
            !recovery.script_outputs()
                && recovery.due()
                && (!require_gpu_step_receipt
                    || has_gpu_continuation(stats.step, stats.time, checkpoint_completion.is_some()))
        }) {
            save_fem_llg_checkpoint(
                recovery,
                backend,
                plan,
                engine,
                node_count,
                until_seconds,
                field_schedules,
                &stats,
                None,
            )?;
        }
        if let Some(live) = live.as_mut() {
            let physical_time = plan.relaxation.is_none()
                .then_some(&stats).filter(|s| s.is_physical_observation()).map(|s| s.time);
            let texture_sample_due = crate::live_field_cadence::live_texture_due_at(physical_time);
            let heavy_payload_due = live.field_cadence.heavy_payload_due_at(stats.step, physical_time);
            // The full catalog carries a synchronous m of this step. An extra
            // asynchronous copy would surface on a later, skipped step as an
            // m-only generation without its fields.
            let full_catalog_due =
                heavy_payload_due && live.field_cadence.publishes_full_catalog();
            let display_selection = live.display_selection.map(|get| get());
            let preview_due = display_selection
                .as_ref()
                .map(|selection| display_refresh_due(last_preview_revision, selection, stats.step))
                .unwrap_or(false);
            let preview_targets_global_scalar = display_selection
                .as_ref()
                .is_some_and(display_is_global_scalar);
            let mut live_stats = stats.clone();
            if heavy_payload_due {
                if let Err(error) = backend.sample_direct_spin_torque(plan, &mut live_stats) {
                    eprintln!("[fullmag-runner] native FEM spin torque sample: {}", error.message);
                }
            }
            let preview_callback_cpu_started = current_thread_cpu_time_ns();
            preview_handoff.reset_timings();
            let preview_start = std::time::Instant::now();
            let magnetization = if heavy_payload_due && !full_catalog_due {
                if texture_sample_due {
                    None
                } else {
                    preview_handoff.request_magnetization(
                        backend,
                        node_count,
                        stats.step,
                        stats.time,
                        stats.dt,
                        fem_mesh_generation_id.as_deref(),
                    )?
                }
            } else {
                preview_handoff.poll_magnetization()?
            };
            let magnetization_carrier = magnetization
                .as_ref()
                .map(super::preview::live_magnetization_carrier);
            let magnetization = if let Some(payload) = magnetization {
                live_stats.field_copy_wall_time_ns = live_stats
                    .field_copy_wall_time_ns
                    .saturating_add(payload.materialization_wall_time_ns);
                live_stats.field_copy_bytes = live_stats
                    .field_copy_bytes
                    .saturating_add(payload.field_copy_bytes);
                live_stats.magnetization_source_step = Some(payload.source_step);
                live_stats.magnetization_source_revision = Some(payload.source_revision);
                live_stats.magnetization_materialized_at_unix_ms =
                    Some(payload.materialized_at_unix_ms);
                live_stats.magnetization_materialization_wall_time_ns =
                    Some(payload.materialization_wall_time_ns);
                Some(payload.values)
            } else {
                None
            };
            let preview_field = if preview_due && !preview_targets_global_scalar {
                let selection = display_selection.as_ref().expect("checked preview_due");
                let request = selection.preview_request();
                preview_handoff.request_preview(
                    backend,
                    engine,
                    plan,
                    &request,
                    node_count,
                    current_stats.step,
                    current_stats.time,
                    current_stats.dt,
                )?
            } else {
                preview_handoff.poll_active()?
            };
            live_stats.preview_wall_time_ns = preview_start.elapsed().as_nanos() as u64;
            // `cached_display_refresh_due` with its stride term replaced by
            // the admitted heavy-payload cadence (identical at zero interval).
            // When `full_catalog_due` runs synchronous `capture_native_fem_observables`
            // (which overwrites `update.cached_preview_fields`), do not also
            // schedule redundant async `request_cached_previews` on the same step.
            let cached_preview_due = !full_catalog_due
                && display_selection.as_ref().is_some_and(|selection| {
                    last_cached_preview_revision != Some(selection.revision)
                        || stats.step <= 1
                        || heavy_payload_due
                });
            let cached_start = std::time::Instant::now();
            let cached_preview_fields = if cached_preview_due {
                match display_selection.as_ref() {
                    Some(selection) => preview_handoff.request_cached_previews(
                        backend,
                        engine,
                        selection,
                        plan,
                        node_count,
                        current_stats.step,
                        current_stats.time,
                        current_stats.dt,
                    )?,
                    None => preview_handoff.poll_cached(
                        backend,
                        node_count,
                        current_stats.step,
                        current_stats.time,
                        current_stats.dt,
                    )?,
                }
            } else if full_catalog_due {
                None
            } else {
                preview_handoff.poll_cached(
                    backend,
                    node_count,
                    current_stats.step,
                    current_stats.time,
                    current_stats.dt,
                )?
            };
            preview_handoff.dispatch_staged(backend);
            live_stats.preview_superseded_count = preview_handoff.take_superseded_count();
            live_stats.field_materialization_states = preview_handoff.materialization_states();
            preview_handoff.take_timings().record_into(&mut live_stats);
            live_stats.cached_preview_wall_time_ns = cached_start.elapsed().as_nanos() as u64;
            let live_preview_wall_time_ns = live_stats
                .preview_wall_time_ns
                .saturating_add(live_stats.cached_preview_wall_time_ns);
            live_stats.wall_time_ns = live_stats
                .wall_time_ns
                .saturating_add(live_preview_wall_time_ns)
                .saturating_add(live_stats.field_copy_wall_time_ns);
            live_stats.preview_callback_thread_cpu_time_ns =
                elapsed_current_thread_cpu_ns(preview_callback_cpu_started);
            live_stats.preview_callback_thread_cpu_started_ns = preview_callback_cpu_started;
            let mut update = StepUpdate {
                coupled_checkpoint: None,
                stats: live_stats,
                grid: live.grid,
                fem_mesh_generation_id: fem_mesh_generation_id.clone(),
                magnetization,
                magnetization_carrier,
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
            };
            if full_catalog_due {
                if let Err(error) = super::preview::capture_native_fem_observables(
                    backend, engine, plan, fem_mesh_generation_id.as_deref(), &mut update,
                ) { eprintln!("[fullmag-runner] native FEM observation: {}", error.message); }
            }
            if texture_sample_due && !has_current_texture_magnetization(&update) {
                if let Err(error) = super::preview::capture_native_fem_magnetization(
                    backend, engine, plan, fem_mesh_generation_id.as_deref(), &mut update,
                ) { eprintln!("[fullmag-runner] native FEM texture capture: {}", error.message); }
            }
            let action = (live.on_step)(update);
            if preview_due {
                last_preview_revision = Some(
                    display_selection
                        .as_ref()
                        .expect("checked preview_due")
                        .revision,
                );
            }
            if cached_preview_due || full_catalog_due {
                if let Some(selection) = display_selection.as_ref() {
                    last_cached_preview_revision = Some(selection.revision);
                }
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
        // Both exits need this step's output first: a fixed-step pause continues the
        // stage from it, and script recovery commits its checkpoint after it.
        let record_before_exit = recovery.as_ref().is_some_and(StepRecovery::script_outputs)
            || (!cancelled && dt_is_fixed && physical_clock);
        if (cancelled || paused) && !record_before_exit {
            break;
        }

        if let Some(capture) = thermal_spectrum.as_deref_mut() {
            capture.observe(backend, &stats)?;
        }
        let regular = field_schedules.iter()
            .filter(|schedule| output_clock.output_due(schedule, stats.time))
            .map(|schedule| schedule.name.as_str());
        let due = if separate_field_schedules {
            let accepted = artifacts.due_accepted_step_fields(stats.step, false);
            super::snapshots::field_sample_targets(regular, accepted, true).into_iter().collect::<Vec<_>>()
        } else {
            regular.map(|name| (name.to_owned(), crate::artifact_pipeline::FieldSampleTargets::RegularAndStage)).collect()
        };
        for (name, targets) in due {
            let metrics = super::snapshots::record_field_sample(
                backend, engine, plan, artifacts, node_count, name, &stats, targets,
            )?;
            apply_artifact_enqueue_metrics(&mut stats, metrics);
        }
        output_clock.advance_outputs(field_schedules, stats.time);
        if let Some(tracker) = vortex_during_run {
            stats.vortex_core = backend.evaluate_vortex_core(plan, tracker)?;
        }

        let artifact_metrics = artifacts.record_scalar(&stats)?;
        apply_artifact_enqueue_metrics(&mut stats, artifact_metrics);
        artifacts.record_fem_step(stats, steps)?;
        // The callback pauses after acceptance. Publish the same step as the terminal field.
        if paused {
            break;
        }

        let latest = steps.last().expect("just pushed stats");
        // Commit script state only after the output for this accepted step.
        // Leave one real native step for the receipt in the next attempt.
        if let Some(recovery) = recovery.as_ref().filter(|r| {
            r.script_outputs()
                && (latest.step == 1 || r.due())
                && !cancelled
                && !paused
                && has_gpu_continuation(latest.step, latest.time, false)
        }) {
            save_fem_llg_checkpoint(
                recovery,
                backend,
                plan,
                engine,
                node_count,
                until_seconds,
                field_schedules,
                latest,
                Some((artifacts, dt)),
            )?;
        }
        let energy_plateau_range = energy_plateau.record(latest.e_total);
        let stop_for_relaxation = if let Some(control) = plan.relaxation.as_ref() {
            let native_completion = if recovery.is_some() {
                checkpoint_completion
            } else {
                backend.stage_completion()?
            };
            if let Some(completion) = native_completion {
                backend_completion = Some(completion);
                true
            } else {
                let max_steps_hit = at_step_limit(latest.step);
                let converged = torque_confirmation.observe_stats(
                    control,
                    latest,
                    energy_plateau_range,
                    plan.gyromagnetic_ratio,
                    plan.material.damping,
                    pure_damping_relax,
                );
                if max_steps_hit || converged {
                    eprintln!(
                        "[fullmag-runner] native-fem relaxation stop at step {}: \
                         max_steps_hit={max_steps_hit} (step={} >= max_steps={}), \
                         converged={converged} \
                         (max_torque_T={:.4e} torque_tol_Apm={} torque_tol_T={} energy_tol={})",
                        latest.step,
                        latest.step,
                        control
                            .stop
                            .max_steps
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "none".to_string()),
                        latest.max_torque_T,
                        control
                            .stop
                            .torque_tolerance_apm
                            .map(|value| format!("{value:.4e}"))
                            .unwrap_or_else(|| "none".to_string()),
                        control
                            .stop
                            .torque_tolerance_apm
                            .map(|value| format!("{:.4e}", value * crate::MU0))
                            .unwrap_or_else(|| "none".to_string()),
                        control
                            .stop
                            .energy_tolerance_j
                            .map(|value| format!("{value:.4e}"))
                            .unwrap_or_else(|| "none".to_string()),
                    );
                }
                max_steps_hit || converged
            }
        } else {
            false
        };
        if stop_for_relaxation {
            break;
        }
    }
    if cancelled || paused {
        if let Some(recovery) = recovery.as_ref().filter(|r| r.script_outputs()) {
            if let Some(last) = steps
                .last()
                .filter(|s| has_gpu_continuation(s.step, s.time, false))
            {
                save_fem_llg_checkpoint(
                    recovery,
                    backend,
                    plan,
                    engine,
                    node_count,
                    until_seconds,
                    field_schedules,
                    last,
                    Some((artifacts, dt)),
                )?;
            }
        }
    }
    if !cancelled {
        let until_label = if until_seconds.is_finite() {
            format!("{until_seconds:.4e}")
        } else {
            "unbounded".to_string()
        };
        eprintln!(
            "[fullmag-runner] native-fem loop exited: time={:.4e} until={} (time_limit_reached={})",
            current_time,
            until_label,
            current_time >= until_seconds || at_physical_end(current_time),
        );
    }

    Ok(LlgOverdampedExecution {
        latest_stats,
        backend_completion,
        cancelled,
        paused,
        preview_handoff,
    })
}

#[cfg(test)]
mod tests {
    use super::convergence_controller_policy;

    #[test]
    fn fixed_fem_clock_lands_on_physical_events_without_a_roundoff_step() {
        let dt = 2.0e-15;
        let end = 80.0 * dt;
        let events = [0.0, 20.0 * dt, 40.0 * dt, 60.0 * dt, end];
        let mut time = 0.0;
        let mut landed = Vec::new();
        let mut steps = 0;
        while time < end && steps < 100 {
            let step = crate::time_events::native_fem_fixed_event_dt(time, dt, &events).unwrap();
            time += step;
            steps += 1;
            if events.contains(&time) {
                landed.push(time);
            }
        }
        assert_eq!(steps, 80);
        assert_eq!(time, end);
        assert_eq!(landed, events[1..]);
    }

    #[test]
    fn fixed_fem_clock_keeps_real_partial_steps_and_rejects_stalled_clock() {
        let dt = 2.0e-15;
        let end = 2.5 * dt;
        let event = 1.5 * dt;
        let events = [0.0, event, end];
        let mut time = 0.0;
        let mut steps = Vec::new();
        while time < end && steps.len() < 5 {
            let step = crate::time_events::native_fem_fixed_event_dt(time, dt, &events).unwrap();
            time += step;
            steps.push(step);
        }
        assert_eq!(time, end);
        assert_eq!(steps.len(), 3);
        assert!((steps[1] - 0.5 * dt).abs() < 1e-30);
        assert!(crate::time_events::native_fem_fixed_event_dt(1.0, 1e-20, &[1.0, 2.0]).is_err());
    }

    #[test]
    fn llg_accepted_fem_time_allows_only_a_clipped_scheduled_endpoint() {
        use super::valid_accepted_fem_step_time;

        let start = 9.871339904055696e-13_f64;
        let edge = 1.1319593980420615e-11_f64;
        let dt = edge - start;
        assert!(start + dt < edge);
        assert!(valid_accepted_fem_step_time(start, dt, edge, &[edge]));
        assert!(!valid_accepted_fem_step_time(start, dt, edge, &[]));
        assert!(!valid_accepted_fem_step_time(start, dt, edge.next_up(), &[edge]));
        assert!(!valid_accepted_fem_step_time(start, dt * 0.5, edge, &[edge]));
        assert!(!valid_accepted_fem_step_time(start, dt, start, &[edge]));
        assert!(!valid_accepted_fem_step_time(start, dt, f64::NAN, &[edge]));
        assert!(!valid_accepted_fem_step_time(start, f64::NAN, edge, &[edge]));
        assert!(!valid_accepted_fem_step_time(f64::NAN, dt, edge, &[edge]));
        assert!(valid_accepted_fem_step_time(1.0, 0.25, 1.125, &[]));
        assert!(!valid_accepted_fem_step_time(1.0, 0.25, 1.25_f64.next_up(), &[]));
    }

    #[cfg(feature = "fem-native")]
    mod recovery {
        use super::super::{
            fem_llg_recovery_metadata, validate_accepted_fem_clock, FemLlgRecoveryMetadataV2,
        };
        use crate::artifact_pipeline::ArtifactPipeline;
        use crate::artifacts::FieldArtifactContext;
        use crate::dispatch::{execute_fem, test_tiny_fem_plan, FemEngine};
        use crate::solver_recovery::StepRecovery;
        use crate::types::ExecutedRun;
        use fullmag_ir::{
            ExecutionMode, FemPlanIR, RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR,
        };
        use fullmag_quantities::fem_state_snapshot_receipt::{
            FemLocalNodeSnapshotReceipt, FEM_FINAL_SNAPSHOT_RECEIPT_ARTIFACT,
        };

        const DT: f64 = 2.0e-15;

        fn plan(engine: FemEngine, max_steps: Option<u64>) -> FemPlanIR {
            let mut plan = test_tiny_fem_plan();
            plan.fixed_timestep = Some(DT);
            plan.external_field = Some([0.0, 0.0, 8.0e5]);
            plan.mfem_device_string = Some(match engine {
                FemEngine::CpuNative => "cpu",
                FemEngine::NativeGpu => "cuda",
            }.into());
            plan.relaxation = max_steps.map(|limit| RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(limit),
                    max_relaxation_time_s: None,
                },
            });
            plan
        }

        #[test]
        fn pausing_after_acceptance_keeps_the_last_step() {
            use crate::types::{LiveStepConsumer, RunStatus, StepAction, StepUpdate};
            let mut pause = |update: StepUpdate| {
                if update.stats.step == 2 {
                    StepAction::Pause
                } else {
                    StepAction::Continue
                }
            };
            let live = LiveStepConsumer {
                grid: [0; 3],
                field_cadence: crate::LiveFieldCadence::every_n_steps(1),
                initial_snapshot: false,
                display_selection: None,
                interrupt_requested: None,
                on_step: &mut pause,
            };
            let engine = FemEngine::CpuNative;
            let mut active = plan(engine, None);
            active.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
            let run = execute_fem(engine, &active, 4.0 * DT, &[], Some(live), None)
                .expect("native fixed-step pause");
            assert_eq!(run.result.status, RunStatus::Paused);
            let steps: Vec<_> = run
                .result
                .steps
                .iter()
                .filter(|s| s.step > 0)
                .map(|s| s.step)
                .collect();
            assert_eq!(steps, [1, 2]);
            assert_eq!(run.result.steps.last().unwrap().time, 2.0 * DT);
        }

        fn run(engine: FemEngine, plan: &FemPlanIR, horizon: f64, recovery: StepRecovery) -> ExecutedRun {
            let output = tempfile::tempdir().unwrap();
            let context = FieldArtifactContext {
                snapshot_owner: None,
                problem_name: "fem-terminal-checkpoint".into(),
                ir_version: "v0".into(),
                source_hash: None,
                execution_mode: ExecutionMode::Strict,
                layout: serde_json::json!({"kind": "fem", "node_count": plan.mesh.nodes.len()}),
                magnetization_field_semantics: Ok(None),
                execution_resolution: None,
            };
            let mut pipeline = ArtifactPipeline::start(output.path().into(), context, 2).unwrap();
            let mut sender = pipeline.sender();
            sender.solver_recovery = Some(recovery);
            let result = execute_fem(engine, plan, horizon, &[], None, Some(sender)).unwrap();
            pipeline.finish().unwrap();
            result
        }

        fn receipt(result: &ExecutedRun) -> FemLocalNodeSnapshotReceipt {
            let artifact = result.auxiliary_artifacts.iter()
                .find(|artifact| artifact.relative_path == FEM_FINAL_SNAPSHOT_RECEIPT_ARTIFACT)
                .unwrap();
            serde_json::from_slice(&artifact.bytes).unwrap()
        }

        #[test]
        fn fixed_fem_stage_restores_its_accepted_timestep_and_step_limited_relaxation_clock() {
            let engine = FemEngine::CpuNative;
            for (max_steps, horizon) in [(None, 3.0e-15), (Some(2), f64::INFINITY)] {
                let plan = plan(engine, max_steps);
                let dir = tempfile::tempdir().unwrap();
                let checkpoint = StepRecovery::for_test(dir.path());
                let baseline = run(engine, &plan, horizon, checkpoint.clone());
                let accepted = receipt(&baseline);
                assert_eq!(accepted.snapshot_step, 2);
                if max_steps.is_some() {
                    assert_eq!(accepted.snapshot_time_s, 2.0 * DT);
                } else {
                    assert_eq!(accepted.snapshot_time_s, horizon);
                    assert_eq!(accepted.snapshot_solver_dt_s, horizon - DT);
                }
                let resumed = run(engine, &plan, horizon, checkpoint.resume_for_test());
                let restored = receipt(&resumed);
                // A terminal checkpoint requires no new integration. Copy and
                // gather/scatter counters belong to each native handle, while
                // the accepted state and mesh identities must be identical.
                for (report, run) in [(&accepted, &baseline), (&restored, &resumed)] {
                    report.validate_snapshot(
                        accepted.snapshot_step,
                        accepted.snapshot_time_s,
                        accepted.snapshot_solver_dt_s,
                        &run.result.final_magnetization,
                    ).unwrap();
                }
                assert_eq!(restored.native_node_map_sha256, accepted.native_node_map_sha256);
                assert_eq!(restored.native_indexed_geometry_sha256, accepted.native_indexed_geometry_sha256);
                let actual = &restored.representation;
                let expected = &accepted.representation;
                assert_eq!(actual.true_node_count, expected.true_node_count);
                assert_eq!(actual.periodic_map_revision, expected.periodic_map_revision);
                assert_eq!(actual.ms_location, expected.ms_location);
                assert_eq!(actual.a_location, expected.a_location);
                assert_eq!(actual.hot_loop_representation_copy_count, 0);
                assert_eq!(actual.hot_loop_gather_scatter_bytes, 0);
                assert_eq!(resumed.result.final_magnetization, baseline.result.final_magnetization);
                assert_eq!(resumed.result.completion, baseline.result.completion);
            }
        }

        #[test]
        fn adaptive_checkpoint_accepts_an_extended_event_step() {
            let events = [0.0, 1.75e-12, 4e-12];
            let proposal = 1.5e-12;
            let requested = crate::time_events::native_fem_physical_event_dt_with_terminal(
                0.0, proposal, &events, &[], Some((1e-12, 2e-12)), None,
            ).unwrap();
            assert_eq!(requested, events[1]);
            for fixed in [false, true] {
                let limit = super::super::checkpoint_step_limit(fixed, proposal, requested);
                assert_eq!(validate_accepted_fem_clock(
                    0.0, events[2], limit, requested, requested, &events,
                ).is_ok(), !fixed);
            }
        }

        #[test]
        fn recovery_checks_the_fixed_grid_when_the_last_step_lands_on_an_event() {
            let dt = 0.5e-12_f64;
            let previous = 5.0 * dt;
            let end = (6.0 * dt).next_up().next_up();
            let accepted = end - previous;
            assert!(!crate::time_events::same_physical_time(previous + dt, end));
            assert!(validate_accepted_fem_clock(0.0, end, dt, end, accepted, &[0.0, end]).is_ok());
            assert!(validate_accepted_fem_clock(0.0, end, dt, end, accepted, &[]).is_err());
            assert!(validate_accepted_fem_clock(0.0, end, dt, end, 2.0 * dt, &[0.0, end]).is_err());
        }

        #[test]
        fn recovery_requires_a_complete_v2_checkpoint_and_a_bounded_or_step_limited_horizon() {
            let engine = FemEngine::CpuNative;
            let ordinary = plan(engine, None);
            let limited = plan(engine, Some(2));
            for invalid in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
                assert!(fem_llg_recovery_metadata(&ordinary, engine, 4, invalid, &[]).is_err());
            }
            assert!(fem_llg_recovery_metadata(&plan(engine, Some(0)), engine, 4, f64::INFINITY, &[]).is_err());
            let descriptor = fem_llg_recovery_metadata(&limited, engine, 4, f64::INFINITY, &[]).unwrap();
            for measured in [0.0, -DT, f64::INFINITY, f64::NAN] {
                assert!(validate_accepted_fem_clock(0.0, f64::INFINITY, DT, measured, DT, &[]).is_err());
                assert!(validate_accepted_fem_clock(0.0, f64::INFINITY, DT, DT, measured, &[]).is_err());
            }
            let mut old = serde_json::to_value(&descriptor).unwrap();
            old["schema_version"] = 1.into();
            assert!(serde_json::from_value::<FemLlgRecoveryMetadataV2>(old).is_err());
            assert!(serde_json::from_value::<FemLlgRecoveryMetadataV2>(serde_json::json!({
                "schema_version": 2, "plan": descriptor, "accepted_dt_bits": DT.to_bits()
            })).is_err());
        }

        #[cfg(feature = "fem-gpu")]
        #[test]
        fn strict_gpu_resume_keeps_one_real_step_for_the_execution_receipt() {
            let engine = FemEngine::NativeGpu;
            for (max_steps, horizon) in [(None, 3.0e-15), (Some(2), f64::INFINITY)] {
                let plan = plan(engine, max_steps);
                let dir = tempfile::tempdir().unwrap();
                let checkpoint = StepRecovery::for_test(dir.path());
                let baseline = run(engine, &plan, horizon, checkpoint.clone());
                assert_eq!(receipt(&baseline).snapshot_step, 2);
                let source = checkpoint.resume_for_test();
                let (step, _, _, _) = source.restore_binary::<FemLlgRecoveryMetadataV2>().unwrap().unwrap();
                assert_eq!(step, 1);
                let resumed = run(engine, &plan, horizon, source);
                assert_eq!(receipt(&resumed), receipt(&baseline));
                assert_eq!(resumed.result.final_magnetization, baseline.result.final_magnetization);
                assert_eq!(resumed.result.completion, baseline.result.completion);
                let device = resumed.provenance.fem_gpu_execution_receipt.as_ref().unwrap();
                assert_eq!(device.accepted_step_count, 1);
                assert_eq!(device.fallback_count, 0);
            }

            let dir = tempfile::tempdir().unwrap();
            let checkpoint = StepRecovery::for_test(dir.path());
            let finished = run(engine, &plan(engine, None), DT, checkpoint);
            assert_eq!(receipt(&finished).snapshot_step, 1);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn convergence_controller_policy_is_explicit_and_versioned() {
        let policy = convergence_controller_policy();
        assert_eq!(policy.policy_id, "relaxation_convergence_v1");
        assert_eq!(policy.torque_confirmation_samples, 3);
        assert_eq!(policy.energy_increase_relative_tolerance, 1.0e-10);
        assert_eq!(policy.energy_increase_absolute_tolerance_j, 1.0e-30);
        assert_eq!(policy.tightening_factor, std::f64::consts::FRAC_1_SQRT_2);
        assert_eq!(policy.max_error_floor, 1.0e-9);
    }

    #[test]
    fn llg_overdamped_does_not_spin_forever_on_interrupted_step() {
        let source = include_str!("llg_overdamped.rs");
        assert!(
            source.contains("native FEM LLG step was interrupted without an active interrupt signal")
                && source.contains("cancelled = true;\n                break;")
                && !source.contains("backend.step_interruptible(dt_step, interrupt_requested)? else {\n            continue;"),
            "FEM LLG must not continue without advancing time when the native step reports interruption"
        );
    }

    #[test]
    fn llg_initial_texture_capture_does_not_require_display_fields() {
        let source = include_str!("llg_overdamped.rs");
        let prod = source.split("#[cfg(test)]").next().unwrap();
        let initial = prod.split("if pending_initial_snapshot {").nth(1).unwrap()
            .split("let preview_schedule_fence_wall_time_ns").next().unwrap();
        let no_display = initial.split("} else if plan.relaxation.is_none()")
            .nth(1).expect("texture capture with no display selection");
        assert!(no_display.contains("live_texture_due_at(Some(current_stats.time))"));
        assert!(no_display.contains("capture_native_fem_magnetization("));
        assert!(no_display.contains("(live.on_step)(update)"));
    }

    #[test]
    fn llg_texture_capture_uses_physical_time_and_synchronous_magnetization() {
        let source = include_str!("llg_overdamped.rs");
        let prod = source.split("#[cfg(test)]").next().unwrap();
        assert!(prod.contains("heavy_payload_due_at(stats.step, physical_time)"));
        assert!(prod.contains("if texture_sample_due && !has_current_texture_magnetization(&update)"));
        assert!(prod.contains("capture_native_fem_magnetization("));
    }

    #[test]
    fn llg_overdamped_clears_initial_snapshot_and_deduplicates_full_catalog_preview() {
        let source = include_str!("llg_overdamped.rs");
        let prod = source
            .split("#[cfg(test)]")
            .next()
            .expect("production source before tests");
        let pending_decl = prod
            .find("let mut pending_initial_snapshot = live")
            .expect("pending_initial_snapshot flag outside loop");
        let loop_start = prod
            .find("while !cancelled && !paused && current_time < until_seconds")
            .expect("main LLG loop");
        assert!(
            pending_decl < loop_start,
            "pending_initial_snapshot must be initialized outside the stepping loop"
        );
        assert!(
            prod[loop_start..].contains("if pending_initial_snapshot {\n            pending_initial_snapshot = false;"),
            "initial snapshot branch must clear pending_initial_snapshot immediately on first iteration"
        );
        assert!(
            !prod[loop_start..].contains("consumer.initial_snapshot"),
            "main loop must not re-check immutable consumer.initial_snapshot on every iteration"
        );
        assert!(
            prod.contains("let cached_preview_due = !full_catalog_due"),
            "cached async previews must be skipped when full_catalog_due captures synchronously"
        );
        assert!(
            prod.contains("let magnetization_payload = if !full_catalog_due {")
                && prod.contains("let magnetization = if heavy_payload_due && !full_catalog_due {"),
            "full_catalog_due steps must not trigger duplicate magnetization D2H copies"
        );
    }
}
