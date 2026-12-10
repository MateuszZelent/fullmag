//! Accepted-step recovery for the single-grid FDM CPU LLG lane.
//!
//! The checkpoint deliberately owns every mutable solver/controller/output
//! cursor needed by this lane. Anything outside that set is rejected at
//! admission rather than silently restarted from its initial value.

use crate::{
    relaxation::convergence::{
        RelaxationCompletionMetrics, RelaxationConvergenceRecoveryStateV1,
        RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
    },
    schedules::OutputSchedule,
    solver_recovery::StepRecovery,
    types::RunError,
};
use fullmag_engine::{
    ExchangeLlgProblem, ExchangeLlgState, ExchangeLlgStateSoA, FdmCpuSolverCheckpointV1,
};
use fullmag_ir::{
    FdmMechanicalModeIR, FdmPlanIR, IntegratorChoice, OutputIR, RelaxationAlgorithmIR,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const CHECKPOINT_SCHEMA: &str = "fullmag.fdm.cpu.step-recovery.v1";
const IDENTITY_DOMAIN: &[u8] = b"fullmag.fdm.cpu.step-recovery.identity.v1\0";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum HorizonV1 {
    Finite {
        until_seconds_bits: u64,
        stage_end_time_bits: u64,
    },
    UnboundedRelaxation {
        start_time_bits: u64,
    },
}

impl HorizonV1 {
    fn for_run(plan: &FdmPlanIR, until_seconds: f64, stage_end_time_s: f64) -> Self {
        if until_seconds == f64::INFINITY && plan.relaxation.is_some() {
            Self::UnboundedRelaxation {
                start_time_bits: plan.time_stage.start_time_s.to_bits(),
            }
        } else {
            Self::Finite {
                until_seconds_bits: until_seconds.to_bits(),
                stage_end_time_bits: stage_end_time_s.to_bits(),
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FdmStepRecoveryIdentityV1 {
    plan_sha256: String,
    execution_sha256: String,
    horizon: HorizonV1,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OutputScheduleRecoveryStateV1 {
    name: String,
    every_seconds: f64,
    next_time: f64,
    last_sampled_time: Option<f64>,
}

impl From<&OutputSchedule> for OutputScheduleRecoveryStateV1 {
    fn from(schedule: &OutputSchedule) -> Self {
        Self {
            name: schedule.name.clone(),
            every_seconds: schedule.every_seconds,
            next_time: schedule.next_time,
            last_sampled_time: schedule.last_sampled_time,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FdmCpuStepRecoveryCheckpointV1 {
    schema: String,
    execution_identity_sha256: String,
    plan_sha256: String,
    horizon: HorizonV1,
    pub(super) step: u64,
    pub(super) time_seconds: f64,
    pub(super) next_dt_seconds: f64,
    pub(super) last_dt_seconds: f64,
    pub(super) thermal_seed: u64,
    thermal_counter: u64,
    solver: FdmCpuSolverCheckpointV1,
    scalar_schedules: Vec<OutputScheduleRecoveryStateV1>,
    field_schedules: Vec<OutputScheduleRecoveryStateV1>,
    convergence: RelaxationConvergenceRecoveryStateV1,
    completion_metrics: RelaxationCompletionMetrics,
    stop_after_step: bool,
}

fn run_error(message: impl Into<String>) -> RunError {
    RunError {
        message: format!("FDM CPU step recovery: {}", message.into()),
    }
}

pub(super) fn identity_for_run(
    plan: &FdmPlanIR,
    outputs: &[OutputIR],
    until_seconds: f64,
    stage_end_time_s: f64,
) -> Result<FdmStepRecoveryIdentityV1, RunError> {
    let horizon = HorizonV1::for_run(plan, until_seconds, stage_end_time_s);
    let plan_bytes = serde_json::to_vec(plan)
        .map_err(|error| run_error(format!("serializing plan identity: {error}")))?;
    let output_bytes = serde_json::to_vec(&(
        outputs,
        &horizon,
        until_seconds.to_bits(),
        stage_end_time_s.to_bits(),
    ))
    .map_err(|error| run_error(format!("serializing output and horizon identity: {error}")))?;
    let plan_sha256 = format!("sha256:{:x}", Sha256::digest(&plan_bytes));
    let mut digest = Sha256::new();
    digest.update(IDENTITY_DOMAIN);
    digest.update((plan_bytes.len() as u64).to_le_bytes());
    digest.update(plan_bytes);
    digest.update(output_bytes);
    Ok(FdmStepRecoveryIdentityV1 {
        plan_sha256,
        execution_sha256: format!("sha256:{:x}", digest.finalize()),
        horizon,
    })
}

/// Admit only the FDM CPU lane whose complete mutable state is persisted.
/// Periodic OutputIR cursors are carried by this checkpoint. Stage autosave,
/// table autosave and vortex tracking are checked against the writer at run time.
pub(crate) fn supports_step_recovery(plan: &FdmPlanIR, outputs: &[OutputIR]) -> bool {
    if plan.frozen_spins.is_some()
        || !plan.spin_transport_plans.is_empty()
        || !plan.fdm_gpu_charge_transports.is_empty()
        || plan
            .elastodynamics
            .as_ref()
            .is_some_and(|mechanics| mechanics.mode != FdmMechanicalModeIR::PrescribedStrain)
        || !plan.time_stage.start_time_s.is_finite()
        || plan.time_stage.start_time_s < 0.0
        || plan
            .temperature
            .is_some_and(|temperature| !temperature.is_finite() || temperature < 0.0)
    {
        return false;
    }

    if plan
        .relaxation
        .as_ref()
        .is_some_and(|control| control.algorithm != RelaxationAlgorithmIR::LlgOverdamped)
    {
        return false;
    }

    let integrator = plan.integrator.unwrap_or(IntegratorChoice::Heun);
    if plan.fixed_timestep.is_some() == plan.adaptive_timestep.is_some()
        || matches!(integrator, IntegratorChoice::Rk23 | IntegratorChoice::Rk45)
            != plan.adaptive_timestep.is_some()
        || (integrator == IntegratorChoice::Abm3 && plan.adaptive_timestep.is_some())
    {
        return false;
    }

    let thermal_enabled = plan
        .temperature
        .is_some_and(|temperature| temperature > 0.0);
    if thermal_enabled
        && (integrator != IntegratorChoice::Heun
            || plan.fixed_timestep.is_none()
            || plan.adaptive_timestep.is_some()
            || plan.relaxation.is_some())
    {
        return false;
    }
    if integrator == IntegratorChoice::Abm3 && !plan.field_drives.is_empty() {
        return false;
    }

    if crate::fdm::multilayer::outputs_request_vortex_core(outputs) {
        return false;
    }

    if outputs.iter().any(|output| {
        !matches!(
            output,
            OutputIR::Field { .. }
                | OutputIR::FieldResolvedAuto { .. }
                | OutputIR::Scalar { .. }
                | OutputIR::ScalarResolvedAuto { .. }
                | OutputIR::Snapshot { .. }
        )
    }) {
        return false;
    }

    let Ok(scalar_schedules) = crate::schedules::collect_scalar_schedules(outputs) else {
        return false;
    };
    let Ok(field_schedules) = crate::schedules::collect_field_schedules(outputs) else {
        return false;
    };
    scalar_schedules
        .iter()
        .chain(&field_schedules)
        .all(|schedule| schedule.every_seconds.is_finite() && schedule.every_seconds > 0.0)
}

fn validate_schedules(
    saved: &[OutputScheduleRecoveryStateV1],
    current: &mut [OutputSchedule],
    checkpoint_time: f64,
    label: &str,
) -> Result<(), RunError> {
    if saved.len() != current.len() {
        return Err(run_error(format!("{label} output schedule count changed")));
    }
    for (saved, current) in saved.iter().zip(current.iter_mut()) {
        if saved.name != current.name
            || saved.every_seconds.to_bits() != current.every_seconds.to_bits()
            || !saved.every_seconds.is_finite()
            || saved.every_seconds <= 0.0
            || !saved.next_time.is_finite()
            || saved.last_sampled_time.is_some_and(|time| {
                !time.is_finite()
                    || time > checkpoint_time + crate::schedules::OUTPUT_TIME_TOLERANCE
            })
        {
            return Err(run_error(format!(
                "{label} output schedule is invalid or changed"
            )));
        }
        current.next_time = saved.next_time;
        current.last_sampled_time = saved.last_sampled_time;
    }
    Ok(())
}

pub(super) fn restore_schedules(
    checkpoint: &FdmCpuStepRecoveryCheckpointV1,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
) -> Result<(), RunError> {
    validate_schedules(
        &checkpoint.scalar_schedules,
        scalar_schedules,
        checkpoint.time_seconds,
        "scalar",
    )?;
    validate_schedules(
        &checkpoint.field_schedules,
        field_schedules,
        checkpoint.time_seconds,
        "field",
    )
}

pub(super) fn restore_checkpoint(
    recovery: &StepRecovery,
    identity: &FdmStepRecoveryIdentityV1,
    plan: &FdmPlanIR,
) -> Result<Option<(u64, f64, FdmCpuStepRecoveryCheckpointV1)>, RunError> {
    let Some((step, time_seconds, checkpoint)) =
        recovery.restore::<FdmCpuStepRecoveryCheckpointV1>()?
    else {
        if recovery.is_resuming() {
            return Err(run_error(
                "resuming attempt has no pinned checkpoint payload",
            ));
        }
        return Ok(None);
    };

    if !recovery.is_resuming() {
        return Err(run_error(
            "fresh attempt unexpectedly selected a checkpoint",
        ));
    }
    if checkpoint.schema != CHECKPOINT_SCHEMA
        || checkpoint.execution_identity_sha256 != identity.execution_sha256
        || checkpoint.plan_sha256 != identity.plan_sha256
        || checkpoint.horizon != identity.horizon
        || checkpoint.step != step
        || checkpoint.step == 0
        || checkpoint.time_seconds.to_bits() != time_seconds.to_bits()
        || checkpoint.solver.time_seconds.to_bits() != time_seconds.to_bits()
        || !checkpoint.next_dt_seconds.is_finite()
        || checkpoint.next_dt_seconds <= 0.0
        || !checkpoint.last_dt_seconds.is_finite()
        || checkpoint.last_dt_seconds <= 0.0
        || checkpoint.thermal_counter != checkpoint.step
        || (plan.adaptive_timestep.is_none() && checkpoint.solver.adaptive_previous_error.is_some())
        || (checkpoint.solver.k_fsal.is_some()
            && !matches!(
                plan.integrator,
                Some(IntegratorChoice::Rk23 | IntegratorChoice::Rk45)
            ))
        || (plan.integrator != Some(IntegratorChoice::Abm3)
            && (!checkpoint.solver.abm3.rhs_history.is_empty()
                || !checkpoint.solver.abm3.rhs_times_seconds.is_empty()
                || checkpoint.solver.abm3.startup_steps != 0))
        || (plan.integrator == Some(IntegratorChoice::Abm3)
            && !checkpoint.solver.abm3.rhs_history.is_empty()
            && checkpoint.last_dt_seconds.to_bits() != checkpoint.solver.abm3.last_dt.to_bits())
        || (checkpoint.stop_after_step && plan.relaxation.is_none())
        || checkpoint.completion_metrics.steps != checkpoint.step
        || checkpoint
            .completion_metrics
            .relaxation_time_s
            .is_some_and(|time| time.to_bits() != checkpoint.time_seconds.to_bits())
        || checkpoint
            .completion_metrics
            .max_torque_apm
            .is_some_and(|value| !value.is_finite())
        || checkpoint
            .completion_metrics
            .accepted_energy_plateau_range_j
            .is_some_and(|range| !range.value.is_finite() || range.value < 0.0)
    {
        return Err(run_error(
            "checkpoint metadata does not match the admitted plan and physical clock",
        ));
    }

    Ok(Some((step, time_seconds, checkpoint)))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn save_accepted_step(
    recovery: &StepRecovery,
    identity: &FdmStepRecoveryIdentityV1,
    step: u64,
    time_seconds: f64,
    next_dt_seconds: f64,
    last_dt_seconds: f64,
    problem: &ExchangeLlgProblem,
    state: &ExchangeLlgState,
    state_soa: Option<&ExchangeLlgStateSoA>,
    scalar_schedules: &[OutputSchedule],
    field_schedules: &[OutputSchedule],
    energy_plateau: &RelaxationEnergyPlateauWindow,
    torque_confirmation: &RelaxationTorqueConfirmation,
    completion_metrics: RelaxationCompletionMetrics,
    stop_after_step: bool,
) -> Result<(), RunError> {
    if step == 0
        || !time_seconds.is_finite()
        || !next_dt_seconds.is_finite()
        || next_dt_seconds <= 0.0
        || !last_dt_seconds.is_finite()
        || last_dt_seconds <= 0.0
    {
        return Err(run_error(
            "refusing to persist an invalid accepted solver clock",
        ));
    }
    let payload = FdmCpuStepRecoveryCheckpointV1 {
        schema: CHECKPOINT_SCHEMA.to_string(),
        execution_identity_sha256: identity.execution_sha256.clone(),
        plan_sha256: identity.plan_sha256.clone(),
        horizon: identity.horizon.clone(),
        step,
        time_seconds,
        next_dt_seconds,
        last_dt_seconds,
        thermal_seed: problem.thermal_seed,
        thermal_counter: problem.thermal_step(),
        solver: state_soa
            .map(ExchangeLlgStateSoA::to_aos)
            .unwrap_or_else(|| state.clone())
            .solver_checkpoint(),
        scalar_schedules: scalar_schedules.iter().map(Into::into).collect(),
        field_schedules: field_schedules.iter().map(Into::into).collect(),
        convergence: energy_plateau.recovery_state(torque_confirmation),
        completion_metrics,
        stop_after_step,
    };
    if payload.solver.time_seconds.to_bits() != time_seconds.to_bits() {
        return Err(run_error(
            "accepted solver state and checkpoint clock disagree",
        ));
    }
    recovery.save(step, time_seconds, &payload)?;
    #[cfg(test)]
    exit_after_test_checkpoint(step);
    Ok(())
}

#[cfg(test)]
fn exit_after_test_checkpoint(step: u64) {
    const EXIT_AFTER_STEP: &str = "FULLMAG_TEST_FDM_RECOVERY_EXIT_AFTER_STEP";
    if std::env::var(EXIT_AFTER_STEP)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        == Some(step)
    {
        std::process::exit(86);
    }
}

pub(super) fn restore_solver_state(
    checkpoint: &FdmCpuStepRecoveryCheckpointV1,
    plan: &FdmPlanIR,
    problem: &mut ExchangeLlgProblem,
    state: &mut ExchangeLlgState,
) -> Result<(), RunError> {
    if problem.temperature > 0.0 {
        if let Some(config) = plan.thermal_seed_config.as_ref() {
            if config.policy == fullmag_ir::SeedPolicy::Fixed {
                if config.seed != Some(checkpoint.thermal_seed) {
                    return Err(run_error(
                        "fixed thermal seed differs from the accepted checkpoint",
                    ));
                }
            }
        }
        problem.thermal_seed = checkpoint.thermal_seed;
    } else if checkpoint.thermal_seed != problem.thermal_seed {
        return Err(run_error(
            "nonthermal problem seed differs from the accepted checkpoint",
        ));
    }
    state
        .restore_solver_checkpoint(checkpoint.solver.clone())
        .map_err(|error| run_error(format!("restoring solver state: {error}")))?;
    problem.restore_thermal_step(checkpoint.thermal_counter);
    Ok(())
}

pub(super) fn restore_controller_state(
    checkpoint: &FdmCpuStepRecoveryCheckpointV1,
    energy_plateau: &mut RelaxationEnergyPlateauWindow,
    torque_confirmation: &mut RelaxationTorqueConfirmation,
    completion_metrics: &mut RelaxationCompletionMetrics,
) -> Result<bool, RunError> {
    let (restored_plateau, restored_torque) =
        RelaxationEnergyPlateauWindow::restore_recovery_state(
            checkpoint.convergence.clone(),
            checkpoint.step,
        )
        .map_err(run_error)?;
    *energy_plateau = restored_plateau;
    *torque_confirmation = restored_torque;
    *completion_metrics = checkpoint.completion_metrics;
    Ok(checkpoint.stop_after_step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convergence_checkpoint_rejects_malformed_ring_indices_without_panicking() {
        let invalid = RelaxationConvergenceRecoveryStateV1 {
            energy_samples: vec![0.0; 50],
            energy_count: 2,
            energy_next: usize::MAX,
            torque_consecutive_samples: 0,
            torque_last_sample_id: None,
        };
        assert!(RelaxationEnergyPlateauWindow::restore_recovery_state(invalid, 3).is_err());
    }
}
