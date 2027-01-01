use crate::artifact_pipeline::{ArtifactPipelineSender, ArtifactRecorder};
use std::collections::HashSet;

#[cfg(feature = "fem-gpu")]
use fullmag_engine::fem::FemBackendId;
use fullmag_engine::fem::{FemIntegratorWorkspace, FemLlgProblem, FemLlgState};
use fullmag_engine::{
    EvaluationRequest, ExchangeLlgProblem, ExchangeLlgState, ExchangeLlgStateSoA, FftWorkspace,
    IntegratorBuffers, StepReport,
};
use fullmag_ir::{BackendPlanIR, FdmPlanIR, FemPlanIR, OutputIR, ProblemIR};

use crate::dispatch::{self, FdmEngine, FemEngine};
use crate::fdm::cpu::reference as cpu_reference;
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::artifacts::{
    copy_cuda_field_snapshot_with_plan, copy_cuda_live_preview_field,
};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::native::residency::FdmGpuReceiptLifecycle;
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::native::NativeFdmBackend;
use crate::fem_baseline;
#[cfg(feature = "fem-gpu")]
use crate::native_fem::{DeviceInfo as FemDeviceInfo, NativeFemBackend};
use crate::preview::{
    build_grid_preview_field, build_mesh_preview_field_with_active_mask,
    full_resolution_preview_request, mesh_quantity_active_mask, select_observables,
};
use crate::quantities::{
    active_fdm_preview_quantities, active_fem_preview_quantities, normalized_quantity_name,
};
use crate::relaxation::{
    llg_overdamped_uses_pure_damping, RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
#[cfg(feature = "fem-gpu")]
use crate::schedules::FieldScheduleClock;
use crate::schedules::{
    advance_due_schedules, collect_field_schedules, collect_scalar_schedules, is_due, same_time,
    OutputSchedule,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, FdmCpuStateLayoutProvenance, FemStageExecutionContext,
    FieldSnapshot, LivePreviewField, LivePreviewRequest, ResolvedFallback, RunError, RunResult,
    RunStatus, StateObservables, StepAction, StepStats, StepUpdate,
};
use crate::DisplaySelectionState;

/// Preserve distinct physical drive edges even when output scheduling coalesces
/// nearby timestamps.
fn cap_native_interactive_step(
    current_s: f64,
    proposed_s: f64,
    events: &[f64],
    physical_events: &[f64],
    output_tolerance_s: f64,
) -> f64 {
    let output_capped = crate::time_events::cap_timestep_to_next_event(
        current_s, proposed_s, events, output_tolerance_s,
    );
    crate::time_events::cap_timestep_to_next_event(
        current_s, output_capped, physical_events, 0.0,
    )
}

#[cfg(any(feature = "fem-gpu", test))]
fn native_interactive_fem_dt(
    current_s: f64,
    proposed_s: f64,
    fixed_dt_s: Option<f64>,
    events: &[f64],
    physical_events: &[f64],
    adaptive_bounds: Option<(f64, f64)>,
    terminal_rk45_s: Option<f64>,
) -> Result<f64, RunError> {
    let Some(fixed_dt_s) = fixed_dt_s else {
        if adaptive_bounds.is_some() {
            return crate::time_events::native_fem_physical_event_dt_with_terminal(
                current_s, proposed_s, events, physical_events, adaptive_bounds, terminal_rk45_s,
            ).map_err(|message| RunError { message });
        }
        return Ok(cap_native_interactive_step(
            current_s, proposed_s, events, physical_events, crate::schedules::OUTPUT_TIME_TOLERANCE,
        ));
    };
    let dt = crate::time_events::native_fem_fixed_event_dt(current_s, fixed_dt_s, events)
        .map_err(|message| RunError { message })?;
    // The output schedule can omit a nearby drive edge or the stage end.
    let at_start = physical_events.first() == Some(&current_s);
    let next = physical_events.partition_point(|&time| {
        time <= current_s || (!at_start && crate::time_events::same_physical_time(time, current_s))
    });
    if let Some(&edge) = physical_events.get(next) {
        let target = current_s + dt;
        if target >= edge || crate::time_events::same_physical_time(target, edge) {
            return Ok(edge - current_s);
        }
    }
    Ok(dt)
}

#[cfg(feature = "fem-gpu")]
fn interactive_fem_event_bounds(plan: &FemPlanIR, clock: FieldScheduleClock) -> Option<(f64, f64)> {
    let policy = plan.adaptive_timestep.as_ref()?;
    if !matches!(clock, FieldScheduleClock::Fem { .. }) {
        return None;
    }
    Some((policy.dt_min, policy.dt_max?))
}

fn native_interactive_physical_events(
    drives: &[fullmag_ir::RegionalFieldDriveIR],
    bases: &[fullmag_ir::ResolvedSolvedAntennaDriveBasisIR],
    start_s: f64,
    origin_s: f64,
    end_s: f64,
) -> Vec<f64> {
    crate::time_events::build_resolved_stage_event_schedule_with_origin(
        drives, bases, start_s, origin_s, end_s, &[], 0.0,
    ).times_s
}

/// A subminimum exception belongs only to the physical end of this stage.
/// An interior drive or output event must retain the ordinary timestep policy.
fn is_short_physical_rk45_endpoint(
    integrator: Option<fullmag_ir::IntegratorChoice>,
    adaptive: Option<&fullmag_ir::AdaptiveTimeStepIR>,
    physical: bool,
    remaining_s: f64,
    dt_step_s: f64,
) -> bool {
    physical
        && integrator == Some(fullmag_ir::IntegratorChoice::Rk45)
        && remaining_s.is_finite()
        && remaining_s > 0.0
        && dt_step_s == remaining_s
        && adaptive.is_some_and(|policy| dt_step_s < policy.dt_min)
}

pub(crate) fn display_refresh_due(
    last_preview_revision: Option<u64>,
    display_state: &DisplaySelectionState,
    local_step: u64,
) -> bool {
    let cadence = u64::from(display_state.selection.every_n.max(1));
    last_preview_revision != Some(display_state.revision)
        || local_step <= 1
        || local_step % cadence == 0
}

pub(crate) fn cached_display_refresh_due(
    last_cached_preview_revision: Option<u64>,
    display_state: &DisplaySelectionState,
    local_step: u64,
    field_every_n: u64,
) -> bool {
    let cadence = field_every_n.max(1);
    last_cached_preview_revision != Some(display_state.revision)
        || local_step <= 1
        || local_step % cadence == 0
}

pub(crate) fn cached_preview_quantities_for(
    display_state: &DisplaySelectionState,
) -> Vec<&'static str> {
    let active_quantity = (!display_is_global_scalar(display_state))
        .then_some(display_state.selection.quantity.as_str());
    crate::quantities::cached_preview_quantity_ids()
        .into_iter()
        .filter(|quantity| Some(*quantity) != active_quantity)
        .collect()
}

/// Spatial quantities demanded by visualization consumers (for example the
/// planar field map) other than the active display quantity. They are
/// published at full resolution because those consumers resample the whole
/// domain themselves and reject display-downsampled frames.
pub(crate) fn observation_preview_quantities_for(
    display_state: &DisplaySelectionState,
) -> Vec<&'static str> {
    let active_quantity = (!display_is_global_scalar(display_state))
        .then_some(display_state.selection.quantity.as_str());
    let mut quantities = Vec::new();
    for requested in &display_state.observation_quantities {
        let Ok(quantity) = normalized_quantity_name(requested) else {
            continue;
        };
        if Some(quantity) != active_quantity && !quantities.contains(&quantity) {
            quantities.push(quantity);
        }
    }
    quantities
}

fn interactive_time_event_schedule(
    drives: &[fullmag_ir::RegionalFieldDriveIR],
    solved_bases: &[fullmag_ir::ResolvedSolvedAntennaDriveBasisIR],
    stage_start_s: f64,
    waveform_origin_time_s: f64,
    duration_s: f64,
    time_expression: Option<&fullmag_ir::TimeExpressionIR>,
    time_expression_clock_origin_s: Option<f64>,
    output_periods_s: impl IntoIterator<Item = f64>,
) -> Vec<f64> {
    interactive_time_event_schedule_from_origin(
        drives, solved_bases, stage_start_s, waveform_origin_time_s, duration_s,
        time_expression, time_expression_clock_origin_s, output_periods_s, stage_start_s,
    )
}

fn interactive_time_event_schedule_from_origin(
    drives: &[fullmag_ir::RegionalFieldDriveIR],
    solved_bases: &[fullmag_ir::ResolvedSolvedAntennaDriveBasisIR],
    stage_start_s: f64,
    waveform_origin_time_s: f64,
    duration_s: f64,
    time_expression: Option<&fullmag_ir::TimeExpressionIR>,
    time_expression_clock_origin_s: Option<f64>,
    output_periods_s: impl IntoIterator<Item = f64>,
    output_origin_s: f64,
) -> Vec<f64> {
    let stage_end_s = stage_start_s + duration_s;
    let tolerance_s = if time_expression.is_some() {
        0.0
    } else {
        crate::schedules::OUTPUT_TIME_TOLERANCE
    };
    let mut schedule = crate::time_events::build_resolved_stage_event_schedule_with_origin(
        drives,
        solved_bases,
        stage_start_s,
        waveform_origin_time_s,
        stage_end_s,
        &[],
        tolerance_s,
    );
    if let Some(expression) = time_expression {
        let clock_origin_s = time_expression_clock_origin_s.unwrap_or(0.0);
        schedule.times_s.extend(expression.event_times_s.iter().filter_map(
            |event_time_s| {
                let schedule_time_s = *event_time_s - clock_origin_s;
                (schedule_time_s.is_finite()
                    && schedule_time_s >= stage_start_s
                    && schedule_time_s <= stage_end_s)
                    .then_some(schedule_time_s)
            },
        ));
        schedule.times_s.sort_by(f64::total_cmp);
        schedule.times_s.dedup_by(|right, left| *right == *left);
    }
    let mut times = interactive_output_events(
        schedule.times_s, stage_start_s, duration_s, output_periods_s, output_origin_s,
    );
    times.dedup_by(|right, left| (*right - *left).abs() <= tolerance_s);
    times
}

#[cfg(any(feature = "fem-gpu", test))]
fn interactive_fem_time_events(
    physical_events: &[f64],
    stage_start_s: f64,
    duration_s: f64,
    output_periods_s: impl IntoIterator<Item = f64>,
    output_origin_s: f64,
) -> Vec<f64> {
    let mut times = interactive_output_events(
        physical_events.to_vec(), stage_start_s, duration_s, output_periods_s, output_origin_s,
    );
    crate::time_events::coalesce_native_fem_events(
        &mut times, stage_start_s, stage_start_s + duration_s, physical_events,
    );
    times
}

fn interactive_output_events(
    mut times: Vec<f64>,
    stage_start_s: f64,
    duration_s: f64,
    output_periods_s: impl IntoIterator<Item = f64>,
    output_origin_s: f64,
) -> Vec<f64> {
    let stage_end_s = stage_start_s + duration_s;
    for period_s in output_periods_s {
        if period_s.is_finite() && period_s > 0.0 {
            let first = ((stage_start_s - output_origin_s) / period_s).floor().max(0.0) as u64;
            let last = if output_origin_s == stage_start_s {
                (duration_s / period_s).floor().max(0.0) as u64
            } else {
                ((stage_end_s - output_origin_s) / period_s).floor().max(0.0) as u64
            };
            times.extend((first..=last)
                .map(|index| output_origin_s + index as f64 * period_s)
                .filter(|time| *time >= stage_start_s && *time <= stage_end_s));
        }
    }
    times.sort_by(f64::total_cmp);
    times
}

fn reject_non_llg_interactive_relaxation(
    relaxation: Option<&fullmag_ir::RelaxationControlIR>,
    runtime: &str,
) -> Result<(), RunError> {
    if relaxation.is_some_and(|control| {
        control.algorithm != fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
    }) {
        return Err(RunError {
            message: format!(
                "{runtime} does not support direct or implicit relaxation; use a batch relaxation stage"
            ),
        });
    }
    Ok(())
}

fn build_cached_grid_preview_fields(
    display_state: &DisplaySelectionState,
    observables: &StateObservables,
    grid: [u32; 3],
    plan: &FdmPlanIR,
) -> Option<Vec<LivePreviewField>> {
    let observed = observation_preview_quantities_for(display_state);
    let mut quantities = cached_preview_quantities_for(display_state);
    for quantity in &observed {
        if !quantities.contains(quantity) {
            quantities.push(quantity);
        }
    }
    // The global cache includes optional fields. Filter before materializing
    // them so disabled interactions cannot abort a valid LLG step.
    let quantities = active_fdm_preview_quantities(FdmEngine::CpuReference, plan, &quantities);
    if quantities.is_empty() {
        return None;
    }
    let expected_len = grid[0] as usize * grid[1] as usize * grid[2] as usize;
    let base_request = display_state.preview_request();
    let observed_request = full_resolution_preview_request(base_request.clone());
    let mut cached = Vec::new();
    for quantity in quantities {
        let mut request = if observed.contains(&quantity) {
            observed_request.clone()
        } else {
            base_request.clone()
        };
        request.quantity = quantity.to_string();
        let Ok(values) = select_observables(observables, quantity) else {
            continue;
        };
        if values.len() != expected_len {
            continue;
        }
        cached.push(build_grid_preview_field(
            &request,
            values,
            grid,
            plan.active_mask.as_deref(),
        ));
    }
    (!cached.is_empty()).then_some(cached)
}

pub(crate) fn should_materialize_terminal_fields(status: RunStatus) -> bool {
    status == RunStatus::Completed
}

fn build_cached_mesh_preview_fields(
    display_state: &DisplaySelectionState,
    observables: &StateObservables,
    mesh: &fullmag_ir::MeshIR,
) -> Option<Vec<LivePreviewField>> {
    let mut quantities = cached_preview_quantities_for(display_state);
    for quantity in observation_preview_quantities_for(display_state) {
        if !quantities.contains(&quantity) {
            quantities.push(quantity);
        }
    }
    if quantities.is_empty() {
        return None;
    }
    let expected_len = mesh.nodes.len();
    let base_request = display_state.preview_request();
    let mut cached = Vec::new();
    for quantity in quantities {
        let mut request = base_request.clone();
        request.quantity = quantity.to_string();
        let Ok(values) = select_observables(observables, quantity) else {
            continue;
        };
        if values.len() != expected_len {
            continue;
        }
        cached.push(build_mesh_preview_field_with_active_mask(
            &request,
            values,
            mesh_quantity_active_mask(quantity, mesh),
        ));
    }
    (!cached.is_empty()).then_some(cached)
}

pub(crate) fn display_is_global_scalar(display_state: &DisplaySelectionState) -> bool {
    matches!(
        display_state.selection.kind,
        crate::DisplayKind::GlobalScalar
    )
}

#[cfg_attr(not(feature = "fem-gpu"), allow(dead_code))]
fn attach_resolved_fallback_to_provenance(
    provenance: &mut ExecutionProvenance,
    fallback: Option<ResolvedFallback>,
) {
    if provenance.resolved_fallback.is_none() {
        provenance.resolved_fallback = fallback;
    }
}

#[cfg_attr(not(feature = "fem-gpu"), allow(dead_code))]
fn attach_fem_crossover_decision_to_provenance(
    provenance: &mut ExecutionProvenance,
    crossover_decision: Option<crate::types::FemCrossoverDecision>,
) {
    if provenance.fem_crossover_decision.is_none() {
        provenance.fem_crossover_decision = crossover_decision;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        attach_fem_crossover_decision_to_provenance, attach_resolved_fallback_to_provenance,
        build_grid_preview_field, cached_display_refresh_due, cpu_execution_provenance,
        display_refresh_due, full_resolution_preview_request, normalize_runtime_context_signature,
        interactive_time_event_schedule, observation_preview_quantities_for,
        should_materialize_terminal_fields,
        InteractiveFdmPreviewRuntime, InteractiveFdmPreviewRuntimeInner,
    };
    use crate::dispatch::FdmEngine;
    use crate::fdm::cpu::reference::{
        direct_h_eff_assembly_call_count, llg_assert_pulse_phase, llg_configure_pulse_test_plan,
        observe_state_call_count,
        reset_direct_field_assembly_calls, reset_observe_state_calls,
    };
    use crate::interactive::display::{DisplayKind, DisplaySelectionState};
    use crate::interactive::runtime::{
        build_atomic_terminal_update, publish_atomic_terminal_update,
    };
    use crate::types::{
        ExecutedRun, ExecutionProvenance, LivePreviewRequest, RunResult, StepAction, StepStats,
        StepUpdate,
    };
    use fullmag_ir::{
        AdaptiveTimeStepIR, BackendPlanIR, ExchangeBoundaryCondition, ExecutionPrecision, FdmGridCertificateIR,
        FdmMaterialIR, FdmPlanIR, GridDimensions, IntegratorChoice, ProblemIR,
        RelaxationAlgorithmIR, RelaxationControlIR, ResolvedAntennaZeemanMaskIR,
        ResolvedFrozenSpinsPlanIR, SelectionAuthoredFingerprintIR, SelectionCertificateIR,
        TimeDependenceIR, RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION,
        SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };
    use sha2::{Digest, Sha256};

    fn interactive_pulse(
        on: f64,
        off: f64,
        time_origin: fullmag_ir::FieldTimeOriginIR,
    ) -> fullmag_ir::RegionalFieldDriveIR {
        fullmag_ir::RegionalFieldDriveIR {
            id: "pulse".into(),
            name: "Pulse".into(),
            kind: fullmag_ir::FieldDriveKindIR::Regional,
            enabled: true,
            target: fullmag_ir::FieldTargetIR::Global {},
            amplitude_b_t: 1e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::Pulse { t_on: on, t_off: off },
            time_origin,
            activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
            migration: None,
        }
    }

    #[test]
    fn llg_interactive_physical_pulse_edges_survive_output_tolerance() {
        let on = 0.8e-18;
        let off = 1.2e-18;
        let end = 2.0e-18;
        let drive = interactive_pulse(on, off, fullmag_ir::FieldTimeOriginIR::Absolute);
        let physical = super::native_interactive_physical_events(&[drive], &[], 0.0, 0.0, end);
        let coalesced = interactive_time_event_schedule(
            &[], &[], 0.0, 0.0, end, None, None, std::iter::empty(),
        );
        let first = super::cap_native_interactive_step(
            0.0, end, &coalesced, &physical, crate::schedules::OUTPUT_TIME_TOLERANCE,
        );
        assert_eq!(first, on);
        let second = super::cap_native_interactive_step(
            on, end - on, &coalesced, &physical, crate::schedules::OUTPUT_TIME_TOLERANCE,
        );
        assert_eq!(second, off - on);
        for (now, next) in [(0.0, on), (on, off), (off, end)] {
            let dt = super::native_interactive_fem_dt(
                now, end - now, Some(end), &coalesced, &physical, None, None,
            ).unwrap();
            assert_eq!(dt, next - now);
        }
        assert!(!super::is_short_physical_rk45_endpoint(
            Some(IntegratorChoice::Rk45), Some(&llg_short_endpoint_policy()),
            true, end, first,
        ));
    }

    #[test]
    fn adaptive_interactive_fem_respects_interior_ticks_and_stage_bounds() {
        let max = 1e-12;
        let min = 1e-16;
        let bounds = Some((min, max));
        let end = 2.7e-12;
        let physical = [0.0, end];
        for tick in [2e-12 - 5e-19, 2e-12 + 5e-19, 2e-12 + 1e-17] {
            let events = super::interactive_fem_time_events(&physical, 0.0, end, [tick], 0.0);
            assert_eq!(events, [0.0, tick, end]);
            let mut now = max;
            for _ in 0..2 {
                let dt = super::native_interactive_fem_dt(
                    now, max, None, &events, &physical, bounds, Some(end),
                ).unwrap();
                assert!((min..=max).contains(&dt));
                now += dt;
                if now >= tick {
                    break;
                }
            }
            assert_eq!(now, tick);
        }

        let end = 2e-12 + 1e-17;
        let events = [0.0, end];
        let step = |now: f64, terminal| super::native_interactive_fem_dt(
            now, max.min(end - now), None, &events, &events, bounds, terminal,
        ).unwrap();
        let middle = max + step(max, None);
        assert!(middle < 2e-12 && end - middle >= min);
        assert_eq!(middle + step(middle, None), end);
        assert_eq!(step(max, Some(end)), max);
        assert_eq!(step(2e-12, Some(end)), end - 2e-12);
    }

    #[test]
    fn paused_fem_keeps_the_stage_local_pulse_edge() {
        let start = 10e-12;
        let end = start + 2096e-12;
        let on = 100e-12;
        let off = 1700e-12;
        let drives = [interactive_pulse(on, off, fullmag_ir::FieldTimeOriginIR::StageLocal)];
        let mut clock = super::PausedTimestep::default();
        clock.begin(1e-12, start);
        for (resume, next) in [(70e-12, start + on), (818e-12, start + off)] {
            clock.pause(1e-12);
            clock.arm().unwrap();
            let origin = clock.waveform_origin(resume, None);
            let edges = super::native_interactive_physical_events(&drives, &[], resume, origin, end);
            assert_eq!(edges[1], next);
            assert_eq!(clock.waveform_origin(resume, Some(0.0)), 0.0);
            let events = super::interactive_fem_time_events(
                &edges, resume, end - resume, [8e-12], clock.stage_origin(resume),
            );
            let now = next - 0.5e-12;
            let dt = super::native_interactive_fem_dt(
                now, 1e-12, None, &events, &edges, Some((1e-16, 1e-12)), Some(end),
            ).unwrap();
            assert_eq!(now + dt, next);
            clock.begin(1e-12, resume);
        }
        assert_eq!(clock.waveform_origin(end, None), end);
    }

    #[test]
    fn interactive_fem_keeps_distinct_ticks_after_a_pause() {
        let origin = 20e-12;
        let start = origin + 1.2e-12;
        let end = start + 1.5e-12;
        let periods = [2e-12, 2e-12 + 5e-19];
        let events = super::interactive_fem_time_events(
            &[start, end], start, end - start, periods, origin,
        );
        assert_eq!(events, [start, origin + periods[0], origin + periods[1], end]);
    }

    #[test]
    fn fixed_interactive_fem_does_not_repeat_a_rounded_pulse_endpoint() {
        let start = 3e-12;
        let edge = 11.0 * 1e-12;
        let end = 2.0 * edge;
        let events = [start, edge, end];
        let now = start + (edge - start);
        assert!(now < edge);
        let dt = super::native_interactive_fem_dt(
            now, end - now, Some(edge), &events, &events, None, None,
        ).unwrap();
        assert_eq!(dt, end - now);
        assert!(crate::time_events::at_fem_stage_end(start, now, edge));
        assert!(!crate::time_events::at_fem_stage_end(now, now, edge));
    }

    #[test]
    fn fixed_interactive_fem_stops_after_forty_steps_at_a_nonzero_origin() {
        let start = 20e-12;
        let end = 40e-12;
        let dt: f64 = 0.5e-12;
        let events = [start, end];
        let mut now = start;
        for _ in 0..40 {
            now += super::native_interactive_fem_dt(
                now, dt.min(end - now), Some(dt), &events, &events, None, None,
            ).unwrap();
        }
        assert_eq!(now, end);
    }

    #[test]
    fn interactive_cuda_maps_absolute_expression_events_to_stage_local_clock() {
        let expression = fullmag_ir::TimeExpressionIR {
            source: "heaviside(t - on) - heaviside(t - off)".into(),
            constants: Default::default(),
            event_times_s: vec![71.0e-9, 72.0e-9],
        };
        let events = interactive_time_event_schedule(
            &[],
            &[],
            0.0,
            0.0,
            10.0e-9,
            Some(&expression),
            Some(70.0e-9),
            std::iter::empty(),
        );

        assert_eq!(events.len(), 4);
        assert_eq!(events[0], 0.0);
        assert!((events[1] - 1.0e-9).abs() < 1.0e-23);
        assert!((events[2] - 2.0e-9).abs() < 1.0e-23);
        assert_eq!(events[3], 10.0e-9);
        let step_dt = crate::time_events::cap_timestep_to_next_event(0.0, 2.0e-9, &events, 0.0);
        assert!((step_dt - 1.0e-9).abs() < 1.0e-23);
    }

    #[test]
    fn interactive_fem_runtime_reuses_runtime_owned_stage_context() {
        let runtime_source = include_str!("interactive_runtime.rs");
        assert!(runtime_source.contains("stage_context: FemStageExecutionContext"));
        assert!(runtime_source
            .contains("pub(crate) fn stage_context(&self) -> &FemStageExecutionContext"));
        let runner_source = include_str!("lib.rs");
        let interactive = runner_source
            .split("pub fn run_problem_with_interactive_fem_runtime_live_preview_interruptible")
            .nth(1)
            .and_then(|tail| tail.split("/// Create an interactive runtime").next())
            .expect("interactive FEM execution function");
        assert!(interactive.contains("runtime.stage_context()"));
        assert!(!interactive.contains("StageFemMeshAsset::build_from_fem_plan"));
    }

    #[test]
    fn fem_output_cursor_keeps_absolute_times_across_a_pause() {
        use crate::schedules::{FieldScheduleClock, OutputSchedule};
        let start = 16e-9_f64;
        let period = 20e-12;
        let segment = start + 0.348 * period;
        let tick = start + 2984.0 * period;
        let due = tick.next_down().next_down();
        let early = due.next_down();
        assert_eq!(early - segment, due - segment);
        let mut pause = super::PausedTimestep::default();
        pause.begin(period, start);
        let mut fields = vec![OutputSchedule {
            name: "m".into(),
            every_seconds: period,
            next_time: tick,
            last_sampled_time: Some(start),
        }];
        pause.save_output_schedules(0.0, &[], &fields);
        pause.pause(period);
        pause.arm().unwrap();
        fields[0].next_time = 0.0;
        pause.restore_output_schedules(&mut Vec::new(), &mut fields).unwrap();
        let clock = FieldScheduleClock::Fem {
            origin: pause.stage_origin(segment),
            offset: 0.0,
            end: start + 3000.0 * period,
            resumed_at: None,
        };
        assert_eq!(fields[0].next_time, tick);
        assert!(!clock.output_due(&fields[0], early));
        assert!(clock.output_due(&fields[0], due));
        clock.advance_outputs(&mut fields, due);
        assert_eq!(fields[0].next_time, start + 2985.0 * period);
    }

    #[test]
    fn interactive_fem_activation_materializes_continuation_before_native_create() {
        let runner_source = include_str!("lib.rs");
        let create = runner_source
            .split("pub fn create_planned_interactive_runtime_with_stage_fem_mesh_asset_and_preview_cadence")
            .nth(1)
            .and_then(|tail| tail.split("/// Run a problem using a unified").next())
            .expect("planned interactive runtime constructor");
        let continuation = create
            .find("activation_plan.initial_magnetization = magnetization.to_vec();")
            .expect("FEM continuation must be materialized into the activation plan");
        let native_create = create
            .rfind("InteractiveFemPreviewRuntime::create_from_plan")
            .expect("native FEM runtime creation");
        assert!(
            continuation < native_create,
            "CaptureCurrentAtActivation must observe continuation before native FEM construction"
        );
    }

    #[test]
    fn strict_interactive_fem_attaches_mfem_identity_before_recording_initial_fields() {
        let runtime_source = include_str!("interactive_runtime.rs");
        let version_attachment = runtime_source
            .find("provenance.hypre_version = Some(build_info.hypre_version);")
            .expect("strict interactive FEM must attach the loaded HYPRE version");
        let native_recorder = runtime_source
            .rfind("ArtifactRecorder::streaming(self.provenance.clone(), writer)")
            .expect("native FEM interactive runtime must create an artifact recorder");
        let initial_fields = runtime_source
            .rfind("capture_initial_native_fem_runtime_fields")
            .expect("native FEM interactive runtime must capture its initial fields");

        assert!(version_attachment < native_recorder);
        assert!(native_recorder < initial_fields);
    }

    fn interactive_fdm_grid_certificate() -> FdmGridCertificateIR {
        FdmGridCertificateIR::new_with_masks(
            [0.0; 3],
            [4, 2, 1],
            [2e-9; 3],
            8,
            8 * fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
            None,
            &[0; 8],
        )
        .expect("interactive FDM fixture grid certificate")
    }

    fn make_soa_fdm_plan() -> FdmPlanIR {
        FdmPlanIR {
            grid: GridDimensions { cells: [4, 2, 1] },
            cell_size: [2e-9, 2e-9, 2e-9],
            region_mask: vec![0; 8],
            active_mask: None,
            initial_magnetization: vec![
                [1.0, 0.1, 0.0],
                [0.2, 1.0, 0.1],
                [0.1, 0.0, 1.0],
                [1.0, -0.2, 0.1],
                [0.0, 1.0, 0.3],
                [0.3, 0.2, 1.0],
                [1.0, 0.0, -0.2],
                [0.1, 1.0, 0.2],
            ],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.2,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(1e-14),
            adaptive_timestep: None,
            enable_exchange: true,
            enable_demag: true,
            grid_certificate: Some(interactive_fdm_grid_certificate()),
            ..Default::default()
        }
    }

    fn recertify_interactive_fdm_grid_certificate(plan: &mut FdmPlanIR) {
        let cost = fullmag_plan::checked_fdm_grid_cost(
            plan.grid.cells,
            fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
        )
        .expect("interactive FDM fixture grid cost should fit u64");
        let total_cells_len = usize::try_from(cost.cells)
            .expect("interactive FDM fixture cell count should fit usize");
        assert_eq!(plan.region_mask.len(), total_cells_len);
        if let Some(active_mask) = plan.active_mask.as_deref() {
            assert_eq!(active_mask.len(), total_cells_len);
        }
        let active_cells = plan.active_mask.as_deref().map_or(cost.cells, |mask| {
            u64::try_from(mask.iter().filter(|active| **active).count())
                .expect("interactive FDM fixture active-cell count should fit u64")
        });
        plan.grid_certificate = Some(
            FdmGridCertificateIR::new_with_masks(
                plan.origin_m,
                plan.grid.cells,
                plan.cell_size,
                active_cells,
                cost.estimated_bytes,
                plan.active_mask.as_deref(),
                &plan.region_mask,
            )
            .expect("interactive FDM certificate should match the final fixture masks"),
        );
    }

    fn resolved_frozen_spins(mask: Vec<bool>) -> ResolvedFrozenSpinsPlanIR {
        let grid_fingerprint = interactive_fdm_grid_certificate().grid_fingerprint;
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
            constraint_ids: vec!["stage-pin".to_string()],
            frozen_mask: mask,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            mask_sha256: mask_sha256.clone(),
            grid_or_mesh_fingerprint: grid_fingerprint.clone(),
            source_state_revision: Some(1),
            all_active_dofs_frozen: active_dof_count > 0 && free_dof_count == 0,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                evaluator_id: "selection.fdm_cell_center.v1".to_string(),
                constraint_ids: vec!["stage-pin".to_string()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "stage-pin".to_string(),
                    selector_sha256: "a".repeat(64),
                }],
                raw_candidate_dof_count: frozen_dof_count,
                inactive_candidate_dof_count: 0,
                active_dof_count,
                frozen_dof_count,
                free_dof_count,
                bounds_m: None,
                grid_or_mesh_fingerprint: grid_fingerprint,
                source_state_revision: Some(1),
                mask_sha256,
                resolved_reference_sha256: "b".repeat(64),
                warnings: Vec::new(),
            },
        }
    }

    #[test]
    fn interactive_fdm_frozen_spins_fixture_has_authoritative_topology_anchor() {
        let mut plan = make_soa_fdm_plan();
        plan.frozen_spins = Some(resolved_frozen_spins(vec![
            true, false, false, false, false, false, false, false,
        ]));

        let grid_certificate = plan
            .grid_certificate
            .as_ref()
            .expect("interactive Frozen Spins fixture must carry a grid certificate");
        grid_certificate
            .validate_against_masks(plan.active_mask.as_deref(), &plan.region_mask)
            .expect("interactive grid certificate must match its realized masks");
        let frozen_spins = plan
            .frozen_spins
            .as_ref()
            .expect("interactive Frozen Spins fixture");
        frozen_spins
            .validate_intrinsic()
            .expect("interactive Frozen Spins carrier must be intrinsically valid");
        frozen_spins
            .validate_against_active_mask(&vec![true; plan.initial_magnetization.len()])
            .expect("interactive Frozen Spins carrier must match the active domain");
        assert_eq!(
            frozen_spins.grid_or_mesh_fingerprint,
            grid_certificate.grid_fingerprint
        );
    }

    #[test]
    fn interactive_cpu_runtime_preserves_frozen_spin_epoch_across_stage_gap() {
        let mut active_plan = make_soa_fdm_plan();
        active_plan.enable_demag = false;
        active_plan.frozen_spins = Some(resolved_frozen_spins(vec![
            true, false, false, false, false, false, false, false,
        ]));
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &active_plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("create persistent CPU runtime");

        let cpu = match &runtime.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(cpu) => cpu,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => panic!("test requested the CPU runtime"),
        };
        let initial = cpu.problem.frozen_spins().expect("stage A constraint");
        assert_eq!(initial.constraint_activation_epochs()["stage-pin"], 1);
        let initial_reference = initial.reference()[0];

        let mut inactive_plan = active_plan.clone();
        inactive_plan.frozen_spins = None;
        runtime
            .apply_stage_plan(&inactive_plan)
            .expect("deactivate for stage B");
        let inactive_status = runtime
            .frozen_spins_runtime_status()
            .expect("retained inactive-stage certificate");
        assert!(inactive_status.active_constraint_ids.is_empty());
        assert_eq!(inactive_status.frozen_site_count, 0);
        assert_eq!(inactive_status.free_site_count, 8);
        assert_eq!(inactive_status.resolved_constraint_set_revision, 2);
        let replacement = vec![[0.0, 1.0, 0.0]; 8];
        runtime
            .upload_magnetization(&replacement)
            .expect("load stage B continuation state");
        runtime
            .apply_stage_plan(&active_plan)
            .expect("reactivate for stage C");

        let cpu = match &runtime.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(cpu) => cpu,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => panic!("test requested the CPU runtime"),
        };
        let reentered = cpu.problem.frozen_spins().expect("stage C constraint");
        assert_eq!(reentered.constraint_activation_epochs()["stage-pin"], 2);
        assert_eq!(reentered.reference()[0], replacement[0]);
        assert_ne!(reentered.reference()[0], initial_reference);
        assert_eq!(reentered.resolved_constraint_set_revision(), 3);
        let status = runtime
            .frozen_spins_runtime_status()
            .expect("stage C activation certificate");
        assert_eq!(status.constraint_activation_epochs["stage-pin"], 2);
        assert_eq!(status.resolved_constraint_set_revision, 3);
        assert_eq!(status.frozen_site_count, 1);
        assert_eq!(status.free_site_count, 7);
        assert_eq!(status.vector_dimension, 3);
        assert_eq!(status.scalar_component_dof_count, 24);
    }

    #[test]
    fn interactive_cpu_explicit_reactivation_recaptures_same_mask_and_advances_epoch() {
        let mut plan = make_soa_fdm_plan();
        plan.enable_demag = false;
        plan.frozen_spins = Some(resolved_frozen_spins(vec![
            true, false, false, false, false, false, false, false,
        ]));
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("create persistent CPU runtime");
        assert!(runtime.supports_frozen_spins_reactivation_in_place());

        let replacement = vec![[0.0, 0.6, 0.8]; 8];
        runtime
            .upload_magnetization(&replacement)
            .expect("install continuation before explicit reactivation");
        runtime
            .apply_frozen_spins_reactivation_plan(&plan)
            .expect("explicitly reactivate the unchanged resolved mask");

        let cpu = match &runtime.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(cpu) => cpu,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => panic!("test requested the CPU runtime"),
        };
        let reactivated = cpu.problem.frozen_spins().expect("reactivated constraint");
        assert_eq!(reactivated.constraint_activation_epochs()["stage-pin"], 2);
        assert_eq!(reactivated.resolved_constraint_set_revision(), 2);
        assert_eq!(reactivated.reference()[0], replacement[0]);
        let status = runtime
            .frozen_spins_runtime_status()
            .expect("solver-owned reactivation status");
        assert_eq!(status.constraint_activation_epochs["stage-pin"], 2);
        assert_eq!(status.resolved_constraint_set_revision, 2);

        let carried = crate::constraints::FrozenSpinsActivationSet::default()
            .prepare_transition(["stage-pin".to_string()])
            .and_then(|set| set.prepare_reactivation(["stage-pin".to_string()]))
            .expect("pre-existing native-style activation history");
        let backend = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("create replacement backend");
        let mut unified =
            crate::interactive::runtime::InteractiveRuntime::new_with_frozen_spins_activation_set(
                Box::new(backend),
                Some(carried),
                false,
            )
            .expect("carry activation history into replacement runtime");
        unified
            .upload_magnetization(&replacement)
            .expect("install replacement continuation");
        let execution_plan = fullmag_ir::ExecutionPlanIR {
            common: fullmag_ir::CommonPlanMeta {
                ir_version: fullmag_ir::IR_VERSION.to_string(),
                requested_backend: fullmag_ir::BackendTarget::Fdm,
                resolved_backend: fullmag_ir::BackendTarget::Fdm,
                execution_mode: fullmag_ir::ExecutionMode::Extended,
                material_field_plans: Vec::new(),
            },
            backend_plan: BackendPlanIR::Fdm(plan.clone()),
            output_plan: fullmag_ir::OutputPlanIR {
                outputs: Vec::new(),
            },
            provenance: fullmag_ir::ProvenancePlanIR::default(),
        };
        unified
            .apply_frozen_spins_reactivation_plan(&execution_plan)
            .expect("reactivate after carrying native-style history");
        let carried_status = unified
            .frozen_spins_runtime_status()
            .expect("carried solver-owned status");
        assert_eq!(carried_status.constraint_activation_epochs["stage-pin"], 3);
        assert_eq!(carried_status.resolved_constraint_set_revision, 4);
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn interactive_cuda_rebuild_reactivation_preserves_continuation_epoch_and_quantity() {
        let mut initial_plan = make_soa_fdm_plan();
        initial_plan.enable_demag = false;
        initial_plan.frozen_spins = Some(resolved_frozen_spins(vec![
            true, false, false, false, false, false, false, false,
        ]));
        let initial_backend = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &initial_plan,
            FdmEngine::CudaFdm,
            None,
            "cuda",
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("create initial native CUDA runtime");
        let mut initial_runtime =
            crate::interactive::runtime::InteractiveRuntime::new_with_frozen_spins_activation_set(
                Box::new(initial_backend),
                None,
                false,
            )
            .expect("publish initial CUDA activation metadata");
        let initial_status = initial_runtime
            .frozen_spins_runtime_status()
            .expect("initial CUDA solver-owned status");
        assert_eq!(initial_status.constraint_activation_epochs["stage-pin"], 1);
        assert_eq!(initial_status.resolved_constraint_set_revision, 1);

        let continuation = vec![[0.0, 0.6, 0.8]; 8];
        initial_runtime
            .upload_magnetization(&continuation)
            .expect("install accepted-step continuation on CUDA");
        let continuation_field = initial_runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "m".to_string(),
                ..Default::default()
            })
            .expect("snapshot CUDA continuation before rebuild");
        assert_eq!(
            continuation_field.vector_field_values,
            continuation.concat()
        );

        let carried = initial_runtime.frozen_spins_activation_set().clone();
        let mut reactivation_plan = initial_plan.clone();
        reactivation_plan.initial_magnetization = continuation.clone();
        let reactivated_backend = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &reactivation_plan,
            FdmEngine::CudaFdm,
            None,
            "cuda",
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("rebuild native CUDA runtime from accepted-step continuation");
        let mut reactivated_runtime =
            crate::interactive::runtime::InteractiveRuntime::new_with_frozen_spins_activation_set(
                Box::new(reactivated_backend),
                Some(carried),
                true,
            )
            .expect("publish explicit CUDA reactivation metadata");
        let reactivated_status = reactivated_runtime
            .frozen_spins_runtime_status()
            .expect("reactivated CUDA solver-owned status");
        assert_eq!(
            reactivated_status.constraint_activation_epochs["stage-pin"],
            2
        );
        assert_eq!(reactivated_status.resolved_constraint_set_revision, 2);
        assert_eq!(reactivated_status.mask_sha256, initial_status.mask_sha256);
        assert_ne!(
            reactivated_status.reference_sha256,
            initial_status.reference_sha256
        );

        let reactivated_m = reactivated_runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "m".to_string(),
                ..Default::default()
            })
            .expect("snapshot CUDA continuation after rebuild");
        assert_eq!(reactivated_m.vector_field_values, continuation.concat());
        let frozen_quantity = reactivated_runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "frozen_spins".to_string(),
                ..Default::default()
            })
            .expect("snapshot solver-owned Frozen Spins quantity after rebuild");
        assert_eq!(frozen_quantity.quantity, "frozen_spins");
        assert_eq!(frozen_quantity.unit, "1");
        assert_eq!(
            frozen_quantity.vector_field_values,
            vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn interactive_fem_gpu_rebuild_reactivation_preserves_continuation_epoch_and_quantity() {
        let mut initial_plan = crate::dispatch::test_tiny_fem_plan();
        let mesh_fingerprint = initial_plan
            .mesh
            .mixed_topology_fingerprint_v3()
            .expect("fingerprint the serial-P1 FEM carrier");
        let mut frozen_spins = resolved_frozen_spins(vec![true, false, false, false]);
        frozen_spins.grid_or_mesh_fingerprint = mesh_fingerprint.clone();
        frozen_spins.certificate.grid_or_mesh_fingerprint = mesh_fingerprint;
        frozen_spins.certificate.evaluator_id = "selection.fem_p1_true_dof.v1".to_string();
        initial_plan.frozen_spins = Some(frozen_spins);

        let initial_backend = super::InteractiveFemPreviewRuntime::from_fem_plan(
            &initial_plan,
            crate::dispatch::FemEngine::NativeGpu,
            None,
            None,
            None,
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("create initial native FEM GPU runtime");
        let mut initial_runtime =
            crate::interactive::runtime::InteractiveRuntime::new_with_frozen_spins_activation_set(
                Box::new(initial_backend),
                None,
                false,
            )
            .expect("publish initial FEM GPU activation metadata");
        let initial_status = initial_runtime
            .frozen_spins_runtime_status()
            .expect("initial FEM GPU solver-owned status");
        assert_eq!(initial_status.constraint_activation_epochs["stage-pin"], 1);
        assert_eq!(initial_status.resolved_constraint_set_revision, 1);

        let continuation = vec![[0.0, 0.6, 0.8]; 4];
        initial_runtime
            .upload_magnetization(&continuation)
            .expect("install accepted-step continuation on FEM GPU");
        let continuation_field = initial_runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "m".to_string(),
                ..Default::default()
            })
            .expect("snapshot FEM GPU continuation before rebuild");
        assert_eq!(
            continuation_field.vector_field_values,
            continuation.concat()
        );

        let carried = initial_runtime.frozen_spins_activation_set().clone();
        let mut reactivation_plan = initial_plan.clone();
        reactivation_plan.initial_magnetization = continuation.clone();
        let reactivated_backend = super::InteractiveFemPreviewRuntime::from_fem_plan(
            &reactivation_plan,
            crate::dispatch::FemEngine::NativeGpu,
            None,
            None,
            None,
            fullmag_ir::ExecutionMode::Extended,
        )
        .expect("rebuild native FEM GPU runtime from accepted-step continuation");
        let mut reactivated_runtime =
            crate::interactive::runtime::InteractiveRuntime::new_with_frozen_spins_activation_set(
                Box::new(reactivated_backend),
                Some(carried),
                true,
            )
            .expect("publish explicit FEM GPU reactivation metadata");
        let reactivated_status = reactivated_runtime
            .frozen_spins_runtime_status()
            .expect("reactivated FEM GPU solver-owned status");
        assert_eq!(
            reactivated_status.constraint_activation_epochs["stage-pin"],
            2
        );
        assert_eq!(reactivated_status.resolved_constraint_set_revision, 2);
        assert_eq!(reactivated_status.mask_sha256, initial_status.mask_sha256);
        assert_ne!(
            reactivated_status.reference_sha256,
            initial_status.reference_sha256
        );

        let reactivated_m = reactivated_runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "m".to_string(),
                ..Default::default()
            })
            .expect("snapshot FEM GPU continuation after rebuild");
        assert_eq!(reactivated_m.vector_field_values, continuation.concat());
        let frozen_quantity = reactivated_runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "frozen_spins".to_string(),
                ..Default::default()
            })
            .expect("snapshot solver-owned FEM Frozen Spins quantity after rebuild");
        assert_eq!(frozen_quantity.quantity, "frozen_spins");
        assert_eq!(frozen_quantity.unit, "1");
        assert_eq!(
            frozen_quantity.vector_field_values,
            vec![1.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(frozen_quantity.active_mask, Some(vec![true; 4]));
    }

    #[test]
    fn runtime_context_signature_ignores_stage_controls_and_keeps_physical_identity() {
        let first = make_soa_fdm_plan();
        let mut second = first.clone();
        second.integrator = Some(IntegratorChoice::Rk23);
        second.fixed_timestep = Some(1e-15);
        second.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1e-6),
                energy_tolerance_j: None,
                max_steps: Some(50_000),
                max_relaxation_time_s: None,
            },
        });

        assert_eq!(
            normalize_runtime_context_signature(&first),
            normalize_runtime_context_signature(&second),
            "a stage must change execution controls without changing the runtime context"
        );

        second.cell_size[0] *= 2.0;
        assert_ne!(
            normalize_runtime_context_signature(&first),
            normalize_runtime_context_signature(&second),
            "a physical grid change must remain a runtime boundary"
        );
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn fem_runtime_context_signature_keeps_the_demag_interval() {
        let first = crate::dispatch::test_tiny_fem_plan();
        let mut second = first.clone();
        second.fixed_timestep = Some(1e-15);
        assert_eq!(
            super::normalize_fem_runtime_context_signature(&first),
            super::normalize_fem_runtime_context_signature(&second)
        );

        // The native backend reads the interval once, when it is created.
        second.field_refresh = Some(fullmag_ir::FieldRefreshPolicyIR {
            demag_interval_s: Some(5e-13),
        });
        assert_ne!(
            super::normalize_fem_runtime_context_signature(&first),
            super::normalize_fem_runtime_context_signature(&second)
        );
    }

    #[test]
    fn interactive_cpu_direct_minimizer_has_no_physical_timestep_provenance() {
        let mut plan = make_soa_fdm_plan();
        plan.integrator = None;
        plan.fixed_timestep = None;
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1e-6),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
        });

        let provenance = cpu_execution_provenance(&plan)
            .expect("direct minimizer provenance must not require an LLG timestep policy");
        assert_eq!(provenance.timestep_policy, None);
        let error = super::reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FDM CPU runtime",
        )
        .expect_err("interactive direct minimization must fail before physical-time stepping");
        assert!(error.message.contains("use a batch relaxation stage"));
    }

    #[test]
    fn interactive_fem_runtime_attaches_fallback_to_provenance() {
        let fallback = crate::ResolvedFallback {
            occurred: true,
            original_engine: "fem_native_gpu".to_string(),
            fallback_engine: "fem_cpu_native".to_string(),
            reason: "native_fem_gpu_unavailable".to_string(),
            message: "native FEM GPU unavailable in test".to_string(),
        };
        let mut provenance = crate::ExecutionProvenance {
            execution_engine: "fem_cpu_native".to_string(),
            precision: "double".to_string(),
            ..crate::ExecutionProvenance::default()
        };

        attach_resolved_fallback_to_provenance(&mut provenance, Some(fallback.clone()));

        let fallback = provenance
            .resolved_fallback
            .expect("interactive FEM runtime should keep fallback in provenance");
        assert_eq!(fallback.original_engine, "fem_native_gpu");
        assert_eq!(fallback.fallback_engine, "fem_cpu_native");
        assert_eq!(fallback.reason, "native_fem_gpu_unavailable");
    }

    #[test]
    fn persistent_interactive_fem_provenance_keeps_the_pinned_crossover_decision() {
        let decision = crate::FemCrossoverDecision {
            requested: "auto".to_string(),
            resolved: "cpu".to_string(),
            reason: "calibrated_below_lower_bound".to_string(),
            calibration_id: Some("calibration-a".to_string()),
            confidence: Some(0.97),
        };
        let mut provenance = crate::ExecutionProvenance {
            execution_engine: "fem_cpu_native".to_string(),
            precision: "double".to_string(),
            ..crate::ExecutionProvenance::default()
        };

        attach_fem_crossover_decision_to_provenance(&mut provenance, Some(decision.clone()));

        assert_eq!(provenance.fem_crossover_decision, Some(decision));
        let artifact_json = serde_json::to_value(&provenance).expect("serialize provenance");
        let crossover = &artifact_json["fem_crossover_decision"];
        assert_eq!(crossover["requested"], "auto");
        assert_eq!(crossover["resolved"], "cpu");
        assert_eq!(crossover["reason"], "calibrated_below_lower_bound");
        assert_eq!(crossover["calibration_id"], "calibration-a");
        assert_eq!(crossover["confidence"], 0.97);
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn persistent_fem_runtime_keeps_resolved_crossover_after_profile_mutation_and_removal() {
        use crate::solver_runtime::fem_crossover::{
            features_from_plan, profile_payload_sha256, resolve_auto_fem_device,
            validate_fem_crossover_profile, FemCrossoverHardwareIdentity, FemCrossoverProfileV1,
            FemCrossoverRuntimeIdentity, FemCrossoverSample, FemCrossoverSampleDistribution,
            FemCrossoverStratum, FEM_CROSSOVER_SCHEMA_V1,
        };
        use fullmag_ir::{
            BackendTarget, DiscretizationHintsIR, FdmHintsIR, FemHintsIR, FemMeshAssetIR,
            GeometryAssetsIR, MeshIR, ProblemIR,
        };
        use std::collections::BTreeMap;

        let mut problem = ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(FdmHintsIR {
                cell: [2e-9, 2e-9, 2e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: Some(FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 2e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        problem.geometry_assets = Some(GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: vec![FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(MeshIR::from_legacy_tet4(
                    "strip".to_string(),
                    vec![
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                    ],
                    vec![[0, 1, 2, 3]],
                    vec![1],
                    vec![[0, 1, 2]],
                    vec![1],
                    Vec::new(),
                    Vec::new(),
                    std::collections::HashMap::new(),
                )),
            }],
            fem_domain_mesh_asset: None,
        });
        let planned = fullmag_plan::plan(&problem).expect("build FEM persistence test plan");
        let fullmag_ir::BackendPlanIR::Fem(plan) = planned.backend_plan else {
            panic!("persistence test requires a FEM plan");
        };
        let features = features_from_plan(&plan, false);
        let runtime_identity = FemCrossoverRuntimeIdentity {
            bundle_sha256: "bundle-pinned".to_string(),
            library_sha256: BTreeMap::from([
                ("libmfem.so".to_string(), "mfem-pinned".to_string()),
                ("libHYPRE.so".to_string(), "hypre-pinned".to_string()),
            ]),
            hardware: FemCrossoverHardwareIdentity {
                gpu_uuid: "GPU-pinned".to_string(),
                gpu_name: "Pinned test GPU".to_string(),
                compute_capability: "8.9".to_string(),
                driver_version: "590.48".to_string(),
                cuda_toolkit_version: "13.1".to_string(),
                cpu_identity: "Pinned test CPU".to_string(),
            },
        };
        let sample = FemCrossoverSample {
            fixture_id: "persistence-fixture".to_string(),
            node_count: features.node_count,
            matrix_nnz: None,
            cpu: FemCrossoverSampleDistribution {
                p50_seconds: 1.0,
                p95_seconds: 1.1,
                stddev_seconds: 0.05,
                count: 3,
            },
            gpu: FemCrossoverSampleDistribution {
                p50_seconds: 2.0,
                p95_seconds: 2.1,
                stddev_seconds: 0.05,
                count: 3,
            },
        };
        let mut profile = FemCrossoverProfileV1 {
            schema_version: FEM_CROSSOVER_SCHEMA_V1.to_string(),
            calibration_id: "pinned-calibration".to_string(),
            qualified: true,
            qualification_notes: Vec::new(),
            evidence_sources: vec!["persistence-fixture".to_string()],
            confidence: 0.96,
            warmup_runs: 1,
            repeat_runs: 3,
            runtime: runtime_identity.clone(),
            strata: vec![FemCrossoverStratum {
                id: "persistent-runtime".to_string(),
                demag_enabled: features.demag_enabled,
                relaxation_algorithm: features.relaxation_algorithm.clone(),
                preview_enabled: features.preview_enabled,
                requires_matrix_nnz: false,
                minimum_matrix_nnz: None,
                maximum_matrix_nnz: None,
                lower_node_count: features.node_count + 1,
                upper_node_count: features.node_count + 2,
                within_band_device: "gpu".to_string(),
                samples: vec![sample],
            }],
            signature: None,
            profile_sha256: String::new(),
        };
        profile.profile_sha256 = profile_payload_sha256(&profile);

        let profile_path = std::env::temp_dir().join(format!(
            "fullmag-pinned-crossover-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(
            &profile_path,
            serde_json::to_vec(&profile).expect("serialize qualified profile"),
        )
        .expect("write qualified profile");
        let loaded: FemCrossoverProfileV1 = serde_json::from_slice(
            &std::fs::read(&profile_path).expect("read qualified profile once"),
        )
        .expect("parse qualified profile");
        let loaded = validate_fem_crossover_profile(loaded, &runtime_identity)
            .expect("validate qualified profile once");
        let decision = resolve_auto_fem_device(&features, Some(&loaded));
        assert_eq!(decision.resolved, "cpu");

        std::fs::write(&profile_path, b"{\"mutated\":true}").expect("mutate profile");
        std::fs::remove_file(&profile_path).expect("remove profile");

        let fallback = crate::ResolvedFallback {
            occurred: true,
            original_engine: "fem_native_gpu".to_string(),
            fallback_engine: "fem_cpu_native".to_string(),
            reason: decision.reason.clone(),
            message: "pinned crossover selected CPU for persistence test".to_string(),
        };
        let runtime = super::InteractiveFemPreviewRuntime::from_fem_plan(
            &plan,
            crate::dispatch::FemEngine::CpuNative,
            Some(fallback),
            Some(decision.clone()),
            None,
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("construct persistent FEM runtime from the pinned decision");
        let serialized = serde_json::to_value(runtime.execution_provenance())
            .expect("serialize persistent runtime provenance");

        assert_eq!(serialized["fem_crossover_decision"]["requested"], "auto");
        assert_eq!(serialized["fem_crossover_decision"]["resolved"], "cpu");
        assert_eq!(
            serialized["fem_crossover_decision"]["reason"],
            "calibrated_below_lower_bound"
        );
        assert_eq!(
            serialized["fem_crossover_decision"]["calibration_id"],
            "pinned-calibration"
        );
        assert_eq!(serialized["fem_crossover_decision"]["confidence"], 0.96);
        assert_eq!(
            runtime.execution_provenance().fem_crossover_decision,
            Some(decision)
        );
    }

    #[test]
    fn interactive_fdm_runtime_attaches_fallback_to_provenance() {
        let fallback = crate::ResolvedFallback {
            occurred: true,
            original_engine: "fdm_cuda".to_string(),
            fallback_engine: "fdm_cpu_reference".to_string(),
            reason: "fdm_cuda_unavailable".to_string(),
            message: "CUDA unavailable in test".to_string(),
        };
        let runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &make_soa_fdm_plan(),
            FdmEngine::CpuReference,
            Some(fallback.clone()),
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");

        assert_eq!(
            runtime.execution_provenance().resolved_fallback,
            Some(fallback)
        );
    }

    #[test]
    fn display_refresh_due_honors_selection_revision_and_every_n() {
        let mut display_state = DisplaySelectionState::default();
        display_state.revision = 7;
        display_state.selection.every_n = 50;

        assert!(display_refresh_due(None, &display_state, 0));
        assert!(display_refresh_due(Some(6), &display_state, 13));
        assert!(display_refresh_due(Some(7), &display_state, 0));
        assert!(display_refresh_due(Some(7), &display_state, 1));
        assert!(!display_refresh_due(Some(7), &display_state, 2));
        assert!(!display_refresh_due(Some(7), &display_state, 49));
        assert!(display_refresh_due(Some(7), &display_state, 50));
        assert!(display_refresh_due(Some(7), &display_state, 100));
    }

    #[test]
    fn cached_display_refresh_due_honors_field_every_n() {
        let mut display_state = DisplaySelectionState::default();
        display_state.revision = 3;

        assert!(cached_display_refresh_due(None, &display_state, 0, 25));
        assert!(cached_display_refresh_due(Some(2), &display_state, 17, 25));
        assert!(cached_display_refresh_due(Some(3), &display_state, 0, 25));
        assert!(cached_display_refresh_due(Some(3), &display_state, 1, 25));
        assert!(!cached_display_refresh_due(Some(3), &display_state, 2, 25));
        assert!(!cached_display_refresh_due(Some(3), &display_state, 24, 25));
        assert!(cached_display_refresh_due(Some(3), &display_state, 25, 25));
    }

    #[test]
    fn observation_quantities_exclude_active_display_and_duplicates() {
        let mut display_state = DisplaySelectionState::default();
        display_state.selection.quantity = "m".to_string();
        display_state.observation_quantities = vec![
            "m".to_string(),
            "H_demag".to_string(),
            "H_demag".to_string(),
            "not_a_quantity".to_string(),
        ];

        assert_eq!(
            observation_preview_quantities_for(&display_state),
            vec!["H_demag"]
        );
    }

    #[test]
    fn observed_grid_fields_are_not_display_downsampled() {
        let grid = [256_u32, 128, 1];
        let values = vec![[0.0, 0.0, 1.0]; 256 * 128];
        let display_request = DisplaySelectionState::default().preview_request();
        let downsampled = build_grid_preview_field(&display_request, &values, grid, None);
        assert_ne!(downsampled.preview_grid, grid);

        let full = build_grid_preview_field(
            &full_resolution_preview_request(display_request),
            &values,
            grid,
            None,
        );
        assert_eq!(full.preview_grid, grid);
        assert_eq!(full.vector_field_values.len(), values.len() * 3);
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn llg_cuda_interactive_rk45_short_endpoint_both_loops() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            assert!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref() != Ok("1"),
                "CUDA is required for LLG qualification");
            return;
        }
        let plan = llg_short_endpoint_fdm_plan();
        let display = llg_endpoint_display;
        for streaming in [false, true] {
            let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
                &plan, FdmEngine::CudaFdm, None, "cuda", fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let mut rows = Vec::new();
            let mut on_step = |update: StepUpdate| {
                if update.stats.step > 0 && rows.last().is_none_or(|r: &(u64, f64, f64)| r.0 != update.stats.step) {
                    rows.push((update.stats.step, update.stats.time, update.stats.dt));
                }
                StepAction::Continue
            };
            let result = if streaming {
                runtime.execute_with_live_preview_streaming(
                    &plan, 1.5e-15, &[], plan.grid.cells, 1, &display, None, None, &mut on_step,
                ).unwrap().result
            } else {
                runtime.execute_with_live_preview(
                    &plan, 1.5e-15, plan.grid.cells, 1, &display, None, &mut on_step,
                ).unwrap()
            };
            assert_llg_short_endpoint(&rows, &result.final_magnetization, plan.gyromagnetic_ratio);
        }
    }

    fn llg_short_endpoint_fdm_plan() -> FdmPlanIR {
        let mut plan = make_soa_fdm_plan();
        // One cubic cell has an isotropic self-demagnetizing field, so its
        // torque vanishes while H_demag remains available to the preview cache.
        plan.grid.cells = [1, 1, 1];
        plan.region_mask = vec![0];
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]];
        plan.enable_exchange = false;
        plan.enable_demag = true;
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.material.damping = 0.1;
        plan.integrator = Some(IntegratorChoice::Rk45);
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(llg_short_endpoint_policy());
        recertify_interactive_fdm_grid_certificate(&mut plan);
        plan
    }

    fn llg_endpoint_display() -> DisplaySelectionState {
        let mut state = DisplaySelectionState::default();
        state.selection.quantity = "E_total".to_string();
        state.selection.kind = DisplayKind::GlobalScalar;
        state
    }

    fn llg_short_endpoint_policy() -> AdaptiveTimeStepIR {
        AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-4, rtol: 0.0, dt_initial: Some(1.0e-15),
            dt_min: 1.0e-15, dt_max: Some(2.0e-15), safety: 0.9,
            growth_limit: 2.0, shrink_limit: 0.2, max_spin_rotation: None,
            norm_tolerance: None,
        }
    }

    fn assert_llg_short_endpoint(rows: &[(u64, f64, f64)], spins: &[[f64; 3]], gamma: f64) {
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!((rows[0].2 - 1.0e-15).abs() < 1.0e-28, "{rows:?}");
        assert!((rows[1].2 - 0.5e-15).abs() < 1.0e-28, "{rows:?}");
        assert!((rows[1].1 - 1.5e-15).abs() < 1.0e-28, "{rows:?}");
        let phase = gamma * 2.0e5 / 1.01 * 1.5e-15;
        let damping = 0.1 * phase;
        let expected = [phase.cos() / damping.cosh(), phase.sin() / damping.cosh(), damping.tanh()];
        for m in spins {
            for i in 0..3 {
                assert!((m[i] - expected[i]).abs() < 1.0e-8, "{m:?} vs {expected:?}");
            }
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn llg_native_fem_interactive_rk45_short_endpoint_both_devices_and_loops() {
        use crate::dispatch::FemEngine;
        use super::InteractiveFemPreviewRuntime;
        for (engine, device, available) in [
            (FemEngine::CpuNative, "cpu", crate::native_fem::is_cpu_available()),
            (FemEngine::NativeGpu, "cuda", crate::native_fem::is_gpu_available()),
        ] {
            if !available {
                assert!(device != "cuda" || std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref() != Ok("1"),
                    "CUDA FEM is required for LLG qualification");
                continue;
            }
            let mut plan = crate::native_fem::make_llg_test_plan();
            plan.mfem_device_string = Some(device.to_string());
            plan.enable_exchange = false;
            plan.enable_demag = false;
            plan.external_field = Some([0.0, 0.0, 2.0e5]);
            plan.material.damping = 0.1;
            plan.integrator = Some(IntegratorChoice::Rk45);
            plan.fixed_timestep = None;
            plan.adaptive_timestep = Some(llg_short_endpoint_policy());
            let display = llg_endpoint_display;
            for streaming in [false, true] {
                let mut runtime = InteractiveFemPreviewRuntime::from_fem_plan(
                    &plan, engine, None, None, None, fullmag_ir::ExecutionMode::Strict,
                ).unwrap();
                let mut rows = Vec::new();
                let mut on_step = |update: StepUpdate| {
                    if update.stats.step > 0 && rows.last().is_none_or(|r: &(u64, f64, f64)| r.0 != update.stats.step) {
                        rows.push((update.stats.step, update.stats.time, update.stats.dt));
                    }
                    StepAction::Continue
                };
                let result = if streaming {
                    runtime.execute_with_live_preview_streaming(
                        &plan, 1.5e-15, &[], 1, None, &display, None, &mut on_step,
                    ).unwrap().result
                } else {
                    runtime.execute_with_live_preview(&plan, 1.5e-15, 1, &display, None, &mut on_step).unwrap()
                };
                assert_llg_short_endpoint(&rows, &result.final_magnetization, plan.gyromagnetic_ratio);
            }
        }
    }

    #[test]
    fn llg_cpu_interactive_stage_dynamics_and_waveform_history() {
        let mut first = llg_short_endpoint_fdm_plan();
        llg_configure_pulse_test_plan(&mut first);
        first.field_drives[0].waveform = TimeDependenceIR::Sinusoidal {
            frequency_hz: 1.0e14, phase_rad: 1.0, offset: 0.0,
        };
        first.field_drives[0].time_origin = fullmag_ir::FieldTimeOriginIR::StageLocal;
        first.regional_field_drive_bases[0].drive = first.field_drives[0].clone();
        first.regional_field_drive_bases[0].field_xyz = vec![[0.0, 0.0, 2.0e5]];
        first.integrator = Some(IntegratorChoice::Heun);
        first.fixed_timestep = Some(1.0e-15);
        first.adaptive_timestep = None;
        first.time_stage.waveform_origin_time_s = Some(0.0);
        let display = llg_endpoint_display;
        for streaming in [false, true] {
            for explicit_apply in [false, true] {
                for change_dynamics in [false, true] {
                    let mut first = first.clone();
                    if !change_dynamics {
                        first.integrator = Some(IntegratorChoice::Rk45);
                    }
                    let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
                        &first, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
                    ).unwrap();
                    let mut on_step = |_: StepUpdate| StepAction::Continue;
                    let mut run = |runtime: &mut InteractiveFdmPreviewRuntime, plan: &FdmPlanIR, duration| {
                        if streaming {
                            runtime.execute_with_live_preview_streaming(
                                plan, duration, &[], plan.grid.cells, 1, &display, None, None, &mut on_step,
                            ).unwrap().result
                        } else {
                            runtime.execute_with_live_preview(
                                plan, duration, plan.grid.cells, 1, &display, None, &mut on_step,
                            ).unwrap()
                        }
                    };
                    let first_result = run(&mut runtime, &first, 1.0e-15);
                    let mut second = first.clone();
                    second.time_stage.start_time_s = 1.0e-15;
                    second.time_stage.waveform_origin_time_s = Some(1.0e-15);
                    if change_dynamics {
                        second.integrator = Some(IntegratorChoice::Rk45);
                        second.fixed_timestep = None;
                        second.adaptive_timestep = Some(llg_short_endpoint_policy());
                    }
                    if explicit_apply { runtime.apply_stage_plan(&second).unwrap(); }
                    let actual = run(&mut runtime, &second, 1.5e-15);
                    assert_eq!(
                        runtime.execution_provenance().timestep_policy,
                        cpu_execution_provenance(&second).unwrap().timestep_policy,
                    );
                    let mut fresh_plan = second.clone();
                    fresh_plan.initial_magnetization = first_result.final_magnetization;
                    let mut fresh = InteractiveFdmPreviewRuntime::from_fdm_plan(
                        &fresh_plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
                    ).unwrap();
                    let expected = run(&mut fresh, &fresh_plan, 1.5e-15);
                    for (a, b) in actual.final_magnetization.iter().flatten()
                        .zip(expected.final_magnetization.iter().flatten()) {
                        assert!((a - b).abs() < 1.0e-12,
                            "streaming={streaming} apply={explicit_apply} dynamics={change_dynamics}: {a} vs {b}");
                    }
                }
            }
        }
    }

    #[test]
    fn paused_fdm_periodic_output_preserves_cadence() {
        use fullmag_ir::OutputIR;
        let mut engines = vec![FdmEngine::CpuReference];
        #[cfg(feature = "cuda")]
        if crate::fdm::gpu::cuda::native::is_cuda_available() {
            engines.push(FdmEngine::CudaFdm);
        } else {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"), "CUDA required");
        }
        for engine in engines {
            let mut plan = llg_short_endpoint_fdm_plan();
            let dt = 2.0_f64.powi(-50);
            plan.integrator = Some(IntegratorChoice::Heun);
            plan.fixed_timestep = Some(dt);
            plan.adaptive_timestep = None;
            plan.temperature = Some(300.0);
            plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                policy: fullmag_ir::SeedPolicy::Fixed, seed: Some(123), runtime_stream: None,
            });
            let outputs = [OutputIR::Scalar { name: "E_total".into(), every_seconds: 2.5 * dt }];
            let new_runtime = || InteractiveFdmPreviewRuntime::from_fdm_plan(
                &plan, engine, None, if engine == FdmEngine::CudaFdm { "cuda" } else { "cpu" },
                fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let run = |runtime: &mut InteractiveFdmPreviewRuntime, duration, pause_step: u64| {
                let mut on_step = |update: StepUpdate| {
                    if pause_step > 0 && update.stats.step == pause_step { StepAction::Pause } else { StepAction::Continue }
                };
                runtime.execute_with_live_preview_streaming(
                    &plan, duration, &outputs, plan.grid.cells, 1, &llg_endpoint_display, None, None, &mut on_step,
                ).unwrap().result
            };
            let mut continuous = new_runtime();
            let expected = run(&mut continuous, 6.0 * dt, 0);
            let mut split = new_runtime();
            assert_eq!(run(&mut split, 6.0 * dt, 1).status, crate::types::RunStatus::Paused);
            split.resume_paused_stage().unwrap();
            let actual = run(&mut split, 5.0 * dt, 0);
            assert!(actual.steps.iter().any(|s| (s.time - 1.5 * dt).abs() < 1.0e-18));
            assert_eq!(split.thermal_stream_state().unwrap(), continuous.thermal_stream_state().unwrap());

            // Pause exactly at the first scheduled sample. Its record belongs
            // to this segment only. The next one is one full period later.
            let boundary = expected.steps.iter().find(|r| r.time == 2.5 * dt).unwrap().step;
            let mut on_boundary = new_runtime();
            let first = run(&mut on_boundary, 6.0 * dt, boundary);
            assert_eq!(first.status, crate::types::RunStatus::Paused);
            assert_eq!(first.steps.iter().filter(|s| s.time == 2.5 * dt).count(), 1);
            on_boundary.resume_paused_stage().unwrap();
            let next = run(&mut on_boundary, 3.5 * dt, 0);
            assert!(!next.steps.iter().any(|s| s.time == 0.0));
            assert_eq!(next.steps.iter().filter(|s| s.time == 2.5 * dt).count(), 1);
            assert_eq!(on_boundary.thermal_stream_state().unwrap(), continuous.thermal_stream_state().unwrap());
            for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
                assert!((a - b).abs() < 1.0e-10, "{a} != {b}");
            }
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn paused_fem_periodic_output_preserves_cadence() {
        use super::InteractiveFemPreviewRuntime;
        use crate::dispatch::FemEngine;
        use fullmag_ir::OutputIR;
        for (engine, device, available) in [
            (FemEngine::CpuNative, "cpu", crate::native_fem::is_cpu_available()),
            (FemEngine::NativeGpu, "cuda", crate::native_fem::is_gpu_available()),
        ] {
            if !available {
                assert!(device != "cuda" || std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref() != Ok("1"),
                    "CUDA FEM required");
                continue;
            }
            let mut plan = crate::native_fem::make_llg_test_plan();
            for node in &mut plan.mesh.nodes { for coordinate in node { *coordinate *= 1.0e-8; } }
            plan.hmax *= 1.0e-8;
            plan.mfem_device_string = Some(device.into());
            plan.temperature = Some(300.0);
            plan.external_field = Some([0.0, 0.0, 1.0e5]);
            let dt = 2.0_f64.powi(-50);
            plan.integrator = Some(IntegratorChoice::Heun);
            plan.fixed_timestep = Some(dt);
            plan.adaptive_timestep = None;
            plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                policy: fullmag_ir::SeedPolicy::Fixed, seed: Some(42), runtime_stream: None,
            });
            let outputs = [OutputIR::Scalar { name: "E_total".into(), every_seconds: 2.5 * dt }];
            let new_runtime = || InteractiveFemPreviewRuntime::from_fem_plan(
                &plan, engine, None, None, None, fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let run = |runtime: &mut InteractiveFemPreviewRuntime, duration, pause_step: u64| {
                let mut on_step = |update: StepUpdate| {
                    if pause_step > 0 && update.stats.step == pause_step { StepAction::Pause } else { StepAction::Continue }
                };
                runtime.execute_with_live_preview_streaming(
                    &plan, duration, &outputs, 1, None, &llg_endpoint_display, None, &mut on_step,
                ).unwrap().result
            };
            let mut continuous = new_runtime();
            let expected = run(&mut continuous, 6.0 * dt, 0);
            let mut split = new_runtime();
            assert_eq!(run(&mut split, 6.0 * dt, 1).status, crate::types::RunStatus::Paused);
            split.resume_paused_stage().unwrap();
            let actual = run(&mut split, 5.0 * dt, 0);
            assert!(actual.steps.iter().any(|s| (s.time - 1.5 * dt).abs() < 1.0e-18), "{device}");
            assert_eq!(split.thermal_stream_state().unwrap(), continuous.thermal_stream_state().unwrap());

            // Pause exactly at the first scheduled sample. Its record belongs
            // to this segment only. The next one is one full period later.
            let boundary = expected.steps.iter().find(|r| r.time == 2.5 * dt).unwrap().step;
            let mut on_boundary = new_runtime();
            let first = run(&mut on_boundary, 6.0 * dt, boundary);
            assert_eq!(first.status, crate::types::RunStatus::Paused);
            assert_eq!(first.steps.iter().filter(|s| s.time == 2.5 * dt).count(), 1);
            on_boundary.resume_paused_stage().unwrap();
            let next = run(&mut on_boundary, 3.5 * dt, 0);
            assert!(!next.steps.iter().any(|s| s.time == 0.0));
            assert_eq!(next.steps.iter().filter(|s| s.time == 2.5 * dt).count(), 1);
            assert_eq!(on_boundary.thermal_stream_state().unwrap(), continuous.thermal_stream_state().unwrap());
            for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
                assert!((a - b).abs() < 1.0e-10, "{device}: {a} != {b}");
            }
        }
    }

    fn pause_rejection_policy() -> AdaptiveTimeStepIR {
        let mut policy = llg_short_endpoint_policy();
        policy.dt_initial = Some(4.0e-12);
        policy.dt_max = policy.dt_initial;
        policy.dt_min = 1.0e-26;
        policy.atol = 1.0e-9;
        policy
    }

    fn assert_pause_after_rejection<R>(
        make: impl Fn() -> R,
        run: impl Fn(&mut R, f64, &mut dyn FnMut(StepUpdate) -> StepAction) -> RunResult,
        resume: impl Fn(&mut R),
    ) {
        // The live callback also polls for control between two steps. The
        // repeated observation must not count as another accepted step.
        let record_accepted = |rows: &mut Vec<StepStats>, update: StepUpdate| {
            if update.terminal_field_snapshot || update.stats.step == 0 {
                return;
            }
            if let Some(last) = rows.last().filter(|last| last.step == update.stats.step) {
                assert_eq!(last.time.to_bits(), update.stats.time.to_bits());
                return;
            }
            assert_eq!(update.stats.step, rows.len() as u64 + 1);
            rows.push(update.stats);
        };
        let duration = 8.0e-12;
        let mut reference = Vec::new();
        let whole = run(&mut make(), duration, &mut |update| {
            record_accepted(&mut reference, update);
            StepAction::Continue
        });
        assert!(reference.len() > 2);
        let mut split = make();
        let first = run(&mut split, duration, &mut |update| {
            if update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
        });
        assert_eq!(first.status, crate::types::RunStatus::Paused);
        let committed = first.steps.last().unwrap();
        assert!(committed.rejected_attempts > 0 && committed.dt < 4.0e-12);
        assert!(committed.dt_suggested.is_some_and(|dt| dt > 0.0 && dt < 4.0e-12));
        assert_eq!(committed.dt.to_bits(), reference[0].dt.to_bits());
        assert_eq!(committed.rejected_attempts, reference[0].rejected_attempts);
        resume(&mut split);
        let mut tail = Vec::new();
        let result = run(&mut split, duration - committed.time, &mut |update| {
            record_accepted(&mut tail, update);
            StepAction::Continue
        });
        assert_eq!(result.status, crate::types::RunStatus::Completed);
        assert_eq!(tail.len() + 1, reference.len());
        for (resumed, expected) in tail.iter().zip(&reference[1..]) {
            assert_eq!(resumed.rejected_attempts, expected.rejected_attempts);
            assert!((resumed.dt - expected.dt).abs() <= 1.0e-8 * expected.dt);
        }
        for (a, b) in result.final_magnetization.iter().flatten().zip(whole.final_magnetization.iter().flatten()) {
            assert!((a - b).abs() < 1.0e-10, "paused trajectory changed: {a} versus {b}");
        }
    }

    #[test]
    fn paused_fdm_resume_after_rejected_proposal() {
        let mut plan = llg_short_endpoint_fdm_plan();
        plan.adaptive_timestep = Some(pause_rejection_policy());
        plan.external_field = Some([0.0, 0.0, 8.0e5]);
        let check = |engine, device: &str| {
            assert_pause_after_rejection(
                || InteractiveFdmPreviewRuntime::from_fdm_plan(
                    &plan, engine, None, device, fullmag_ir::ExecutionMode::Strict,
                ).unwrap(),
                |runtime, duration, callback| runtime.execute_with_live_preview_streaming(
                    &plan, duration, &[], plan.grid.cells, 1, &llg_endpoint_display, None, None, callback,
                ).unwrap().result,
                |runtime| runtime.resume_paused_stage().unwrap(),
            );
        };
        check(FdmEngine::CpuReference, "cpu");
        #[cfg(feature = "cuda")]
        if crate::fdm::gpu::cuda::native::is_cuda_available() {
            check(FdmEngine::CudaFdm, "cuda");
        } else {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"), "CUDA required");
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn paused_fem_resume_after_rejected_proposal() {
        use super::InteractiveFemPreviewRuntime;
        use crate::dispatch::FemEngine;
        for (engine, device, available) in [
            (FemEngine::CpuNative, "cpu", crate::native_fem::is_cpu_available()),
            (FemEngine::NativeGpu, "cuda", crate::native_fem::is_gpu_available()),
        ] {
            if !available {
                assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                    "required FEM device unavailable: {device}");
                continue;
            }
            let mut plan = crate::native_fem::make_llg_test_plan();
            plan.mfem_device_string = Some(device.into());
            plan.enable_exchange = false;
            plan.enable_demag = false;
            plan.external_field = Some([0.0, 0.0, 8.0e5]);
            plan.material.damping = 0.1;
            plan.integrator = Some(IntegratorChoice::Rk45);
            plan.fixed_timestep = None;
            plan.adaptive_timestep = Some(pause_rejection_policy());
            assert_pause_after_rejection(
                || InteractiveFemPreviewRuntime::from_fem_plan(
                    &plan, engine, None, None, None, fullmag_ir::ExecutionMode::Strict,
                ).unwrap(),
                |runtime, duration, callback| runtime.execute_with_live_preview_streaming(
                    &plan, duration, &[], 1, None, &llg_endpoint_display, None, callback,
                ).unwrap().result,
                |runtime| runtime.resume_paused_stage().unwrap(),
            );
        }
    }

    #[test]
    fn paused_fdm_adaptive_resume_preserves_next_dt_and_error() {
        let mut plan = llg_short_endpoint_fdm_plan();
        let dt = 2.0_f64.powi(-50);
        let adaptive = plan.adaptive_timestep.as_mut().unwrap();
        adaptive.dt_initial = Some(dt);
        adaptive.dt_min = dt;
        adaptive.dt_max = Some(2.0 * dt);
        let new_runtime = || InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
        ).unwrap();
        let first_step_dt = std::cell::Cell::new(None::<f64>);
        let run = |runtime: &mut InteractiveFdmPreviewRuntime, duration, pause| {
            first_step_dt.set(None);
            let mut on_step = |update: StepUpdate| {
                if update.stats.step > 0 && update.stats.dt > 0.0 && first_step_dt.get().is_none() {
                    first_step_dt.set(Some(update.stats.dt));
                }
                if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
            };
            runtime.execute_with_live_preview_streaming(
                &plan, duration, &[], plan.grid.cells, 1, &llg_endpoint_display, None, None, &mut on_step,
            ).unwrap().result
        };
        let mut whole = new_runtime();
        let expected = run(&mut whole, 4.0 * dt, false);
        let mut split = new_runtime();
        assert_eq!(run(&mut split, 4.0 * dt, true).status, crate::types::RunStatus::Paused);
        let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &split.inner else { panic!("CPU required") };
        let proposed = cpu.last_step_report.as_ref().and_then(|report| report.suggested_next_dt).unwrap();
        assert!(proposed > plan.adaptive_timestep.as_ref().unwrap().dt_initial.unwrap());
        split.resume_paused_stage().unwrap();
        let actual = run(&mut split, 3.0 * dt, false);
        assert_eq!(first_step_dt.get().unwrap().to_bits(), proposed.to_bits());
        for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
            assert!((a - b).abs() < 1.0e-14, "{a} != {b}");
        }
        let InteractiveFdmPreviewRuntimeInner::Cpu(a) = &split.inner else { panic!("CPU required") };
        let InteractiveFdmPreviewRuntimeInner::Cpu(b) = &whole.inner else { panic!("CPU required") };
        assert_eq!(a.state.transactional_state_digest(), b.state.transactional_state_digest());
    }

    #[test]
    fn paused_fdm_thermal_resume_preserves_stream() {
        let mut plan = llg_short_endpoint_fdm_plan();
        let dt = 2.0_f64.powi(-50);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.fixed_timestep = Some(dt);
        plan.adaptive_timestep = None;
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed, seed: Some(123), runtime_stream: None,
        });
        let new_runtime = || InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
        ).unwrap();
        let run = |runtime: &mut InteractiveFdmPreviewRuntime, duration, pause| {
            let mut on_step = |update: StepUpdate| {
                if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
            };
            runtime.execute_with_live_preview_streaming(
                &plan, duration, &[], plan.grid.cells, 1, &llg_endpoint_display, None, None, &mut on_step,
            ).unwrap().result
        };
        let expected = run(&mut new_runtime(), 4.0 * dt, false);
        let mut split = new_runtime();
        assert_eq!(run(&mut split, 4.0 * dt, true).status, crate::types::RunStatus::Paused);
        split.resume_paused_stage().unwrap();
        let actual = run(&mut split, 3.0 * dt, false);
        for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
            assert!((a - b).abs() < 1.0e-14, "{a} != {b}");
        }
        let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &split.inner else { panic!("CPU required") };
        assert_eq!(cpu.problem.thermal_step(), 4);
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn paused_fdm_cuda_adaptive_resume_preserves_next_dt_and_error() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"), "CUDA required");
            return;
        }
        let mut plan = llg_short_endpoint_fdm_plan();
        let dt = 2.0_f64.powi(-50);
        let adaptive = plan.adaptive_timestep.as_mut().unwrap();
        adaptive.dt_initial = Some(dt);
        adaptive.dt_min = dt;
        adaptive.dt_max = Some(2.0 * dt);
        let new_runtime = || InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan, FdmEngine::CudaFdm, None, "cuda", fullmag_ir::ExecutionMode::Strict,
        ).unwrap();
        let first_step_dt = std::cell::Cell::new(None::<f64>);
        let run = |runtime: &mut InteractiveFdmPreviewRuntime, duration, pause| {
            first_step_dt.set(None);
            let mut on_step = |update: StepUpdate| {
                if update.stats.step > 0 && update.stats.dt > 0.0 && first_step_dt.get().is_none() {
                    first_step_dt.set(Some(update.stats.dt));
                }
                if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
            };
            runtime.execute_with_live_preview_streaming(
                &plan, duration, &[], plan.grid.cells, 1, &llg_endpoint_display, None, None, &mut on_step,
            ).unwrap().result
        };
        let expected = run(&mut new_runtime(), 4.0 * dt, false);
        let mut split = new_runtime();
        let paused = run(&mut split, 4.0 * dt, true);
        assert_eq!(paused.status, crate::types::RunStatus::Paused);
        let proposed = paused.steps.iter().rev().find_map(|step| step.dt_suggested).unwrap();
        assert!(proposed > dt);
        split.resume_paused_stage().unwrap();
        let actual = run(&mut split, 3.0 * dt, false);
        assert_eq!(first_step_dt.get().unwrap().to_bits(), proposed.to_bits());
        for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
            assert!((a - b).abs() < 1.0e-10, "{a} != {b}");
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn paused_fdm_cuda_thermal_resume_preserves_stream() {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"), "CUDA required");
            return;
        }
        let mut plan = llg_short_endpoint_fdm_plan();
        let dt = 2.0_f64.powi(-50);
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.fixed_timestep = Some(dt);
        plan.adaptive_timestep = None;
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed, seed: Some(123), runtime_stream: None,
        });
        let new_runtime = || InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan, FdmEngine::CudaFdm, None, "cuda", fullmag_ir::ExecutionMode::Strict,
        ).unwrap();
        let run = |runtime: &mut InteractiveFdmPreviewRuntime, duration, pause| {
            let mut on_step = |update: StepUpdate| {
                if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
            };
            runtime.execute_with_live_preview_streaming(
                &plan, duration, &[], plan.grid.cells, 1, &llg_endpoint_display, None, None, &mut on_step,
            ).unwrap().result
        };
        let expected = run(&mut new_runtime(), 4.0 * dt, false);
        let mut split = new_runtime();
        assert_eq!(run(&mut split, 4.0 * dt, true).status, crate::types::RunStatus::Paused);
        assert_eq!(split.thermal_stream_state().unwrap().unwrap().next_interval, 1);
        split.resume_paused_stage().unwrap();
        let actual = run(&mut split, 3.0 * dt, false);
        assert_eq!(split.thermal_stream_state().unwrap().unwrap().next_interval, 4);
        for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
            assert!((a - b).abs() < 1.0e-10, "{a} != {b}");
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn paused_fem_adaptive_resume_preserves_next_dt_and_error() {
        use super::InteractiveFemPreviewRuntime;
        use crate::dispatch::FemEngine;
        for (engine, device, available) in [
            (FemEngine::CpuNative, "cpu", crate::native_fem::is_cpu_available()),
            (FemEngine::NativeGpu, "cuda", crate::native_fem::is_gpu_available()),
        ] {
            if !available {
                assert!(device != "cuda" || std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref() != Ok("1"),
                    "CUDA FEM required");
                continue;
            }
            let mut plan = crate::native_fem::make_llg_test_plan();
            // With auto selection the materialized CPU plan has no device
            // string. Both native engines share the same preview runtime.
            plan.mfem_device_string = (device != "cpu").then(|| device.into());
            plan.enable_exchange = false;
            plan.enable_demag = false;
            plan.external_field = Some([0.0, 0.0, 2.0e5]);
            plan.material.damping = 0.1;
            let dt = 2.0_f64.powi(-50);
            plan.integrator = Some(IntegratorChoice::Rk45);
            plan.fixed_timestep = None;
            let mut adaptive = llg_short_endpoint_policy();
            adaptive.dt_initial = Some(dt);
            adaptive.dt_min = dt;
            adaptive.dt_max = Some(2.0 * dt);
            plan.adaptive_timestep = Some(adaptive);
            let new_runtime = || InteractiveFemPreviewRuntime::from_fem_plan(
                &plan, engine, None, None, None, fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let first_step_dt = std::cell::Cell::new(None::<f64>);
            let run = |runtime: &mut InteractiveFemPreviewRuntime, duration, pause| {
                first_step_dt.set(None);
                let mut on_step = |update: StepUpdate| {
                    if update.stats.step > 0 && update.stats.dt > 0.0 && first_step_dt.get().is_none() {
                        first_step_dt.set(Some(update.stats.dt));
                    }
                    if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
                };
                runtime.execute_with_live_preview_streaming(
                    &plan, duration, &[], 1, None, &llg_endpoint_display, None, &mut on_step,
                ).unwrap().result
            };
            let expected = run(&mut new_runtime(), 4.0 * dt, false);
            let mut split = new_runtime();
            let paused = run(&mut split, 4.0 * dt, true);
            assert_eq!(paused.status, crate::types::RunStatus::Paused);
            let proposed = paused.steps.iter().rev().find_map(|step| step.dt_suggested).unwrap();
            assert!(proposed > dt, "{device}");
            split.resume_paused_stage().unwrap();
            let actual = run(&mut split, 3.0 * dt, false);
            assert_eq!(first_step_dt.get().unwrap().to_bits(), proposed.to_bits());
            for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
                assert!((a - b).abs() < 1.0e-10, "{device}: {a} != {b}");
            }
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn paused_fem_thermal_resume_preserves_stream() {
        use super::InteractiveFemPreviewRuntime;
        use crate::dispatch::FemEngine;
        for (engine, device, available) in [
            (FemEngine::CpuNative, "cpu", crate::native_fem::is_cpu_available()),
            (FemEngine::NativeGpu, "cuda", crate::native_fem::is_gpu_available()),
        ] {
            if !available {
                assert!(device != "cuda" || std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref() != Ok("1"),
                    "CUDA FEM is required for thermal pause qualification");
                continue;
            }
            let mut plan = crate::native_fem::make_llg_test_plan();
            for node in &mut plan.mesh.nodes { for coordinate in node { *coordinate *= 1.0e-8; } }
            plan.hmax *= 1.0e-8;
            plan.mfem_device_string = Some(device.into());
            plan.temperature = Some(300.0);
            plan.external_field = Some([0.0, 0.0, 1.0e5]);
            let dt = 2.0_f64.powi(-50);
            plan.fixed_timestep = Some(dt);
            plan.integrator = Some(IntegratorChoice::Heun);
            plan.adaptive_timestep = None;
            plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                policy: fullmag_ir::SeedPolicy::Fixed, seed: Some(42), runtime_stream: None,
            });
            let new_runtime = || InteractiveFemPreviewRuntime::from_fem_plan(
                &plan, engine, None, None, None, fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let run = |runtime: &mut InteractiveFemPreviewRuntime, duration, pause| {
                let mut on_step = |update: StepUpdate| {
                    if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
                };
                runtime.execute_with_live_preview_streaming(
                    &plan, duration, &[], 1, None, &llg_endpoint_display, None, &mut on_step,
                ).unwrap().result
            };
            let expected = run(&mut new_runtime(), 4.0 * dt, false);
            let mut split = new_runtime();
            assert_eq!(run(&mut split, 4.0 * dt, true).status, crate::types::RunStatus::Paused);
            assert_eq!(split.thermal_stream_state().unwrap().unwrap().next_interval, 1);
            split.resume_paused_stage().unwrap();
            let actual = run(&mut split, 3.0 * dt, false);
            let stream = split.thermal_stream_state().unwrap().unwrap();
            assert_eq!((stream.resolved_seed, stream.next_interval), (42, 4));
            for (a, b) in actual.final_magnetization.iter().flatten().zip(expected.final_magnetization.iter().flatten()) {
                assert!((a - b).abs() < 1.0e-10, "{device}: {a} != {b}");
            }
        }
    }

    #[test]
    fn llg_cpu_interactive_pause_resume_preserves_waveform_and_fsal() {
        let mut plan = llg_short_endpoint_fdm_plan();
        llg_configure_pulse_test_plan(&mut plan);
        plan.field_drives[0].waveform = TimeDependenceIR::Sinusoidal {
            frequency_hz: 1.0e14, phase_rad: 1.0, offset: 0.0,
        };
        plan.field_drives[0].time_origin = fullmag_ir::FieldTimeOriginIR::StageLocal;
        plan.regional_field_drive_bases[0].drive = plan.field_drives[0].clone();
        plan.regional_field_drive_bases[0].field_xyz = vec![[0.0, 0.0, 2.0e5]];
        plan.integrator = Some(IntegratorChoice::Rk45);
        plan.fixed_timestep = Some(1.0e-15);
        plan.adaptive_timestep = None;
        // A missing explicit origin uses the canonical stage start on resume.
        plan.time_stage.waveform_origin_time_s = None;
        for streaming in [false, true] {
            let new_runtime = || InteractiveFdmPreviewRuntime::from_fdm_plan(
                &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let run = |runtime: &mut InteractiveFdmPreviewRuntime, duration, pause| {
                let mut on_step = |update: StepUpdate| {
                    if pause && update.stats.step == 1 { StepAction::Pause } else { StepAction::Continue }
                };
                if streaming {
                    runtime.execute_with_live_preview_streaming(
                        &plan, duration, &[], plan.grid.cells, 1, &llg_endpoint_display, None, None, &mut on_step,
                    ).unwrap().result
                } else {
                    runtime.execute_with_live_preview(
                        &plan, duration, plan.grid.cells, 1, &llg_endpoint_display, None, &mut on_step,
                    ).unwrap()
                }
            };
            let expected = run(&mut new_runtime(), 2.0e-15, false);
            let mut resumed = new_runtime();
            let paused = run(&mut resumed, 2.0e-15, true);
            assert_eq!(paused.status, crate::types::RunStatus::Paused);
            let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &mut resumed.inner else { panic!("CPU required") };
            assert!(cpu.state.has_fsal());
            let before = cpu.state.transactional_state_digest();
            let dynamics = super::CpuInteractiveFdmPreviewRuntime::resolve_stage_dynamics(&plan).unwrap();
            cpu.install_stage_dynamics_and_drives(&plan, dynamics);
            assert_eq!(cpu.state.transactional_state_digest(), before);
            let actual = run(&mut resumed, 1.0e-15, false);
            for (a, b) in actual.final_magnetization.iter().flatten()
                .zip(expected.final_magnetization.iter().flatten()) {
                assert!((a - b).abs() < 1.0e-14, "streaming={streaming}: {a} vs {b}");
            }
        }
    }

    #[test]
    fn llg_cpu_interactive_stage_invalid_dynamics_preserves_state() {
        let plan = llg_short_endpoint_fdm_plan();
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
        ).unwrap();
        let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &runtime.inner else { panic!("CPU required") };
        let before = cpu.state.transactional_state_digest();
        let dynamics = cpu.problem.dynamics;
        let mut invalid = plan.clone();
        invalid.adaptive_timestep.as_mut().unwrap().dt_max = None;
        assert!(runtime.apply_stage_plan(&invalid).is_err());
        let mut on_step = |_: StepUpdate| StepAction::Continue;
        assert!(runtime.execute_with_live_preview(
            &invalid, 1.0e-15, invalid.grid.cells, 1, &llg_endpoint_display, None, &mut on_step,
        ).is_err());
        let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &runtime.inner else { panic!("CPU required") };
        assert_eq!(cpu.state.transactional_state_digest(), before);
        assert_eq!(cpu.problem.dynamics, dynamics);
    }

    #[test]
    fn llg_cpu_interactive_short_regional_pulse_survives_both_loops() {
        let mut plan = llg_short_endpoint_fdm_plan();
        llg_configure_pulse_test_plan(&mut plan);
        let display = llg_endpoint_display;
        for streaming in [false, true] {
            let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
                &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
            ).unwrap();
            let mut on_step = |_: StepUpdate| StepAction::Continue;
            let result = if streaming {
                let outputs = [fullmag_ir::OutputIR::Scalar {
                    name: "E_total".into(), every_seconds: 0.7e-18,
                }];
                runtime.execute_with_live_preview_streaming(
                    &plan, 2.0e-18, &outputs, plan.grid.cells, 1, &display, None, None, &mut on_step,
                ).unwrap().result
            } else {
                runtime.execute_with_live_preview(
                    &plan, 2.0e-18, plan.grid.cells, 1, &display, None, &mut on_step,
                ).unwrap()
            };
            llg_assert_pulse_phase(&plan, &result.final_magnetization);
        }
    }

    #[test]
    fn cpu_interactive_rk45_reaches_short_physical_endpoint_in_both_loops() {
        let duration = 1.5e-15;
        let display = llg_endpoint_display;
        for start in [0.0, 4.0e-15] {
            for force_aos in [false, true] {
                for streaming in [false, true] {
                    let mut plan = llg_short_endpoint_fdm_plan();
                    plan.time_stage.start_time_s = start;
                    let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
                        &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
                    ).unwrap();
                    if force_aos {
                        let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &mut runtime.inner else {
                            panic!("CPU runtime required");
                        };
                        cpu.problem.ms_field = Some(vec![800.0e3; 1]);
                        cpu.state_soa = None;
                    }
                    let mut rows = Vec::new();
                    let mut on_step = |update: StepUpdate| {
                        if update.stats.step > 0 && rows.last().is_none_or(|r: &(u64, f64, f64)| r.0 != update.stats.step) {
                            rows.push((update.stats.step, update.stats.time, update.stats.dt));
                        }
                        StepAction::Continue
                    };
                    let result = if streaming {
                        runtime.execute_with_live_preview_streaming(
                            &plan, duration, &[], plan.grid.cells, 1, &display, None, None, &mut on_step,
                        ).unwrap().result
                    } else {
                        runtime.execute_with_live_preview(
                            &plan, duration, plan.grid.cells, 1, &display, None, &mut on_step,
                        ).unwrap()
                    };
                    assert_eq!(rows.len(), 2, "start={start} aos={force_aos} streaming={streaming}");
                    assert!((rows[0].2 - 1.0e-15).abs() < 1.0e-29);
                    assert!((rows[1].2 - 0.5e-15).abs() < 1.0e-29);
                    assert!((rows[0].2 + rows[1].2 - duration).abs() < 1.0e-29);
                    assert!((rows[1].1 - duration).abs() < 1.0e-29);
                    let alpha = plan.material.damping;
                    let omega = plan.gyromagnetic_ratio * 2.0e5 / (1.0 + alpha * alpha);
                    let phase = omega * duration;
                    let damping = alpha * phase;
                    let expected = [phase.cos() / damping.cosh(), phase.sin() / damping.cosh(), damping.tanh()];
                    for m in result.final_magnetization {
                        for i in 0..3 {
                            assert!((m[i] - expected[i]).abs() < 1.0e-12, "{m:?} vs {expected:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cpu_interactive_runtime_keeps_supported_fdm_segment_on_persistent_soa_state() {
        let plan = make_soa_fdm_plan();
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");
        let cpu = match &mut runtime.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(cpu) => cpu,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => {
                panic!("CPU engine should build a CPU interactive runtime")
            }
        };
        assert!(cpu.soa_fast_path_active());
        let layout = cpu
            .provenance
            .fdm_cpu_state_layout
            .as_ref()
            .expect("CPU interactive runtime must publish its state layout");
        assert_eq!(layout.requested, "auto");
        assert_eq!(layout.resolved, "soa_xyz");
        assert_eq!(layout.executed, "soa_xyz");
        assert_eq!(layout.rejection_reason, None);

        let display_selection = || {
            let mut state = DisplaySelectionState::default();
            state.selection.quantity = "E_total".to_string();
            state.selection.kind = DisplayKind::GlobalScalar;
            state
        };
        let mut seen_steps = 0;
        let result = runtime
            .execute_with_live_preview(
                &plan,
                2e-14,
                plan.grid.cells,
                8,
                &display_selection,
                None,
                &mut |update| {
                    seen_steps = seen_steps.max(update.stats.step);
                    StepAction::Continue
                },
            )
            .expect("CPU interactive runtime should execute");

        assert!(seen_steps > 0);
        assert!(!result.final_magnetization.is_empty());
        let cpu = match &mut runtime.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(cpu) => cpu,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => {
                panic!("CPU engine should keep a CPU interactive runtime")
            }
        };
        assert!(cpu.soa_fast_path_active());
    }

    #[test]
    fn completed_cpu_interactive_runtime_materializes_final_active_fields() {
        let mut plan = make_soa_fdm_plan();
        plan.grid.cells = [4, 1, 2];
        plan.active_mask = Some(vec![true, true, true, true, false, false, false, false]);
        plan.external_field = Some([10.0, 20.0, 30.0]);
        plan.oersted_field_xyz = Some(vec![[40.0, -20.0, 10.0]; 8]);
        plan.antenna_zeeman_masks = vec![ResolvedAntennaZeemanMaskIR {
            source: "antenna".to_string(),
            object: "free".to_string(),
            amplitude_b_t: 1e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: None,
            waveform: Some(TimeDependenceIR::PiecewiseLinear {
                points: vec![[0.0, 0.25], [2e-14, 1.0]],
            }),
            field_xyz: vec![[0.0, 250.0, -125.0]; plan.initial_magnetization.len()],
        }];
        recertify_interactive_fdm_grid_certificate(&mut plan);
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");
        let display_selection = || {
            let mut state = DisplaySelectionState::default();
            state.selection.quantity = "E_total".to_string();
            state.selection.kind = DisplayKind::GlobalScalar;
            state
        };
        let mut updates = Vec::new();

        let result = runtime
            .execute_with_live_preview_streaming(
                &plan,
                2e-14,
                &[],
                plan.grid.cells,
                u64::MAX,
                &display_selection,
                None,
                None,
                &mut |update| {
                    updates.push(update);
                    StepAction::Continue
                },
            )
            .expect("CPU interactive runtime should execute");

        assert_eq!(result.result.status, crate::RunStatus::Completed);
        let backend_terminal_field_batches = updates
            .iter()
            .filter_map(|update| {
                update
                    .cached_preview_fields
                    .as_ref()
                    .filter(|fields| fields.iter().any(|field| field.quantity == "eden_total"))
            })
            .collect::<Vec<_>>();
        assert!(
            backend_terminal_field_batches.is_empty(),
            "backend must defer terminal fields to the atomic runtime finalizer"
        );
        let final_stats = result
            .result
            .steps
            .last()
            .expect("completed runtime should report final step stats");
        assert!((final_stats.time - 2e-14).abs() <= 1e-28);
        let mut execution_plan =
            fullmag_plan::plan(&ProblemIR::bootstrap_example()).expect("bootstrap execution plan");
        execution_plan.backend_plan = BackendPlanIR::Fdm(plan.clone());
        let terminal_update =
            build_atomic_terminal_update(&mut runtime, &execution_plan, 17, &result)
                .expect("completed runtime should build atomic terminal update")
                .expect("completed runtime should publish a terminal update");
        assert!(terminal_update.finished);
        assert_eq!(
            updates.iter().filter(|update| update.finished).count()
                + usize::from(terminal_update.finished),
            1,
            "the full runtime path must expose exactly one terminal update"
        );
        assert_eq!(terminal_update.stats.step, final_stats.step);
        assert_eq!(terminal_update.stats.time, final_stats.time);
        let expected_final_m = result
            .result
            .final_magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(
            terminal_update.magnetization.as_deref(),
            Some(expected_final_m.as_slice())
        );
        let final_fields = terminal_update
            .cached_preview_fields
            .as_ref()
            .expect("atomic terminal update should carry final fields");
        let active = crate::quantities::field_materialization_quantity_ids();
        let expected = crate::quantities::active_fdm_preview_quantities(
            FdmEngine::CpuReference,
            &plan,
            &active,
        );
        assert_eq!(
            final_fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert!(final_fields.iter().all(|field| {
            field.source_step == final_stats.step
                && field.source_time_seconds == Some(final_stats.time)
                && field.source_revision == final_stats.step
                && field.materialized_at_unix_ms > 0
        }));
        let final_m = final_fields
            .iter()
            .find(|field| field.quantity == "m")
            .expect("terminal materialization should include m");
        assert_eq!(
            final_m.vector_field_values,
            result
                .result
                .final_magnetization
                .iter()
                .flat_map(|value| value.iter().copied())
                .collect::<Vec<_>>()
        );
        let field_values = |quantity: &str| {
            &final_fields
                .iter()
                .find(|field| field.quantity == quantity)
                .unwrap_or_else(|| panic!("terminal materialization should include {quantity}"))
                .vector_field_values
        };
        for antenna in field_values("H_ant").chunks_exact(3) {
            assert!((antenna[0] - 0.0).abs() <= 1e-12);
            assert!((antenna[1] - 250.0).abs() <= 1e-9);
            assert!((antenna[2] + 125.0).abs() <= 1e-9);
        }
        let active_field_components = final_fields
            .iter()
            .filter(|field| field.quantity.starts_with("H_") && field.quantity != "H_eff")
            .map(|field| field.vector_field_values.as_slice())
            .collect::<Vec<_>>();
        let active_mask = plan.active_mask.as_deref().expect("Airbox fixture mask");
        let h_eff = field_values("H_eff");
        let h_demag = field_values("H_demag");
        let h_ext = field_values("H_ext");
        let h_ant = field_values("H_ant");
        let h_oe = field_values("H_oe");
        assert!(h_oe.iter().any(|value| value.abs() > 0.0));
        let eden_demag = final_fields
            .iter()
            .find(|field| field.quantity == "eden_demag")
            .expect("terminal materialization should include eden_demag");
        assert_eq!(eden_demag.preview_grid, [4, 1, 2]);
        assert_eq!(eden_demag.original_grid, [4, 1, 2]);
        assert_eq!(eden_demag.vector_field_values.len(), 8);
        assert_ne!(
            &eden_demag.vector_field_values[..4],
            &eden_demag.vector_field_values[4..],
            "terminal scalar field must preserve distinct solver layers"
        );
        assert!(active_mask.iter().enumerate().any(|(cell, active)| {
            !active
                && h_demag[cell * 3..cell * 3 + 3]
                    .iter()
                    .any(|value| value.abs() > 1e-12)
        }));
        for (cell, active) in active_mask.iter().copied().enumerate() {
            for component in 0..3 {
                let index = cell * 3 + component;
                let expected = if active {
                    active_field_components
                        .iter()
                        .map(|field| field[index])
                        .sum::<f64>()
                } else {
                    h_demag[index] + h_ext[index] + h_ant[index] + h_oe[index]
                };
                assert!(
                    (h_eff[index] - expected).abs() <= 1e-9,
                    "H_eff mismatch at cell {cell}, component {component}: effective={} expected={expected}; components={:?}",
                    h_eff[index],
                    active_field_components
                        .iter()
                        .map(|field| field[index])
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn terminal_fdm_field_materialization_rejects_non_success_statuses() {
        assert!(should_materialize_terminal_fields(
            crate::RunStatus::Completed
        ));
        for status in [
            crate::RunStatus::Failed,
            crate::RunStatus::Cancelled,
            crate::RunStatus::Paused,
        ] {
            assert!(!should_materialize_terminal_fields(status));

            let plan = make_soa_fdm_plan();
            let mut execution_plan = fullmag_plan::plan(&ProblemIR::bootstrap_example())
                .expect("bootstrap execution plan");
            execution_plan.backend_plan = BackendPlanIR::Fdm(plan.clone());
            let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
                &plan,
                FdmEngine::CpuReference,
                None,
                "cpu",
                fullmag_ir::ExecutionMode::Strict,
            )
            .expect("CPU interactive runtime should build");
            let executed = ExecutedRun {
                result: RunResult {
                    status,
                    steps: vec![StepStats {
                        step: 3,
                        time: 2e-14,
                        ..StepStats::default()
                    }],
                    final_magnetization: plan.initial_magnetization.clone(),
                    completion: None,
                },
                initial_magnetization: plan.initial_magnetization.clone(),
                field_snapshots: Vec::new(),
                field_snapshot_count: 0,
                auxiliary_artifacts: Vec::new(),
                provenance: ExecutionProvenance::default(),
            };
            let mut terminal_callbacks = Vec::new();
            publish_atomic_terminal_update(
                &mut runtime,
                &execution_plan,
                0,
                &executed,
                &mut |update| {
                    terminal_callbacks.push(update);
                    StepAction::Continue
                },
            )
            .expect("non-success terminal status should not snapshot fields");
            assert!(terminal_callbacks.is_empty());
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn completed_cuda_interactive_runtime_materializes_one_atomic_terminal_field_set_when_available(
    ) {
        if !crate::fdm::gpu::cuda::native::is_cuda_available() {
            eprintln!("skipping terminal CUDA FDM field test: CUDA backend is unavailable");
            return;
        }

        let plan = make_soa_fdm_plan();
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CudaFdm,
            None,
            "gpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CUDA interactive runtime should build");
        let display_selection = || DisplaySelectionState::default();
        let mut backend_terminal_batches = 0;
        let executed = runtime
            .execute_with_live_preview_streaming(
                &plan,
                2e-14,
                &[],
                plan.grid.cells,
                u64::MAX,
                &display_selection,
                None,
                None,
                &mut |update| {
                    if update.cached_preview_fields.as_ref().is_some_and(|fields| {
                        fields.iter().any(|field| field.quantity == "eden_total")
                    }) {
                        backend_terminal_batches += 1;
                    }
                    StepAction::Continue
                },
            )
            .expect("CUDA interactive runtime should execute");
        assert_eq!(backend_terminal_batches, 0);

        let mut execution_plan =
            fullmag_plan::plan(&ProblemIR::bootstrap_example()).expect("bootstrap execution plan");
        execution_plan.backend_plan = BackendPlanIR::Fdm(plan.clone());
        let terminal = build_atomic_terminal_update(&mut runtime, &execution_plan, 23, &executed)
            .expect("CUDA terminal update should materialize")
            .expect("completed CUDA runtime should publish a terminal update");
        assert!(terminal.finished);
        let fields = terminal
            .cached_preview_fields
            .expect("CUDA terminal update should carry fields");
        assert_eq!(
            fields
                .iter()
                .map(|field| field.quantity.as_str())
                .collect::<Vec<_>>(),
            crate::quantities::active_fdm_preview_quantities(
                FdmEngine::CudaFdm,
                &plan,
                &crate::quantities::field_materialization_quantity_ids(),
            )
        );
        let final_stats = executed.result.steps.last().expect("final CUDA stats");
        assert!(fields.iter().all(|field| {
            field.source_step == final_stats.step && field.source_revision == final_stats.step
        }));
        let m = fields
            .iter()
            .find(|field| field.quantity == "m")
            .expect("CUDA terminal m");
        assert_eq!(
            m.vector_field_values,
            executed
                .result
                .final_magnetization
                .iter()
                .flat_map(|value| value.iter().copied())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn cpu_interactive_snapshot_preview_m_uses_direct_state_without_reobserving_state() {
        let plan = make_soa_fdm_plan();
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");

        reset_observe_state_calls();
        let preview = runtime
            .snapshot_preview(&LivePreviewRequest {
                quantity: "m".to_string(),
                auto_scale_enabled: false,
                ..Default::default()
            })
            .expect("interactive magnetization preview should build");

        assert_eq!(preview.quantity, "m");
        assert_eq!(preview.vector_field_values.len(), 8 * 3);
        assert_eq!(
            observe_state_call_count(),
            0,
            "interactive magnetization preview should read CPU state directly"
        );
    }

    #[test]
    fn cpu_interactive_snapshot_vector_fields_share_direct_effective_field_cache_without_reobserving_state(
    ) {
        let plan = make_soa_fdm_plan();
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");

        reset_observe_state_calls();
        reset_direct_field_assembly_calls();
        let fields = runtime
            .snapshot_vector_fields(
                &["H_eff", "torque"],
                &LivePreviewRequest {
                    auto_scale_enabled: false,
                    ..Default::default()
                },
            )
            .expect("interactive vector previews should build");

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
            "interactive direct vector previews should not force a full observables pass"
        );
        assert_eq!(
            direct_h_eff_assembly_call_count(),
            1,
            "interactive H_eff and torque previews should share one direct effective-field assembly"
        );
    }

    #[test]
    fn llg_cpu_interactive_cache_skips_disabled_demag_but_rejects_explicit_requests() {
        let mut plan = llg_short_endpoint_fdm_plan();
        plan.enable_demag = false;
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan, FdmEngine::CpuReference, None, "cpu", fullmag_ir::ExecutionMode::Strict,
        ).expect("CPU interactive runtime should build");
        let InteractiveFdmPreviewRuntimeInner::Cpu(cpu) = &mut runtime.inner else {
            panic!("expected CPU runtime");
        };
        let observables = crate::fdm::cpu::reference::observe_state(&cpu.problem, &cpu.state)
            .expect("solver observables should build");
        let display = llg_endpoint_display();
        let fields = cpu.live_cached_preview_fields(&display, &observables, plan.grid.cells)
            .expect("cache should build without demagnetization")
            .expect("active fields should be cached");
        assert!(fields.iter().any(|field| field.quantity == "m"));
        assert!(fields.iter().any(|field| field.quantity == "H_ext"));
        assert!(!fields.iter().any(|field| field.quantity == "H_demag"));

        let mut request = display.preview_request();
        request.quantity = "m".into();
        runtime.snapshot_preview(&request).expect("magnetization is active");
        request.quantity = "H_demag".into();
        let error = runtime.snapshot_preview(&request).expect_err("disabled field must be rejected");
        assert!(error.message.contains("H_demag") && error.message.contains("not active"));
    }

    #[test]
    fn cpu_interactive_cache_keeps_h_demag_in_inactive_fdm_cells() {
        let mut plan = make_soa_fdm_plan();
        plan.active_mask = Some(
            std::iter::once(true)
                .chain(std::iter::repeat_n(false, 7))
                .collect(),
        );
        plan.initial_magnetization = std::iter::once([1.0, 0.0, 0.0])
            .chain(std::iter::repeat_n([0.0, 0.0, 0.0], 7))
            .collect();
        recertify_interactive_fdm_grid_certificate(&mut plan);
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");
        let cpu = match &mut runtime.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(cpu) => cpu,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => panic!("expected CPU runtime"),
        };
        let observables = crate::fdm::cpu::reference::observe_state(&cpu.problem, &cpu.state)
            .expect("solver observables should build");
        let mut display = DisplaySelectionState::default();
        display.selection.quantity = "H_eff".to_string();
        display.selection.kind = DisplayKind::VectorField;

        let fields = cpu
            .live_cached_preview_fields(&display, &observables, plan.grid.cells)
            .expect("interactive cache should build")
            .expect("interactive cache should include fields");
        let demag = fields
            .iter()
            .find(|field| field.quantity == "H_demag")
            .expect("cached H_demag should be present");

        assert!(
            demag.vector_field_values[3..6]
                .iter()
                .any(|component| component.abs() > 0.0),
            "the live H_demag cache must retain airbox vectors"
        );
    }

    #[test]
    fn cpu_interactive_streaming_preview_keeps_h_demag_in_inactive_fdm_cells() {
        let mut plan = make_soa_fdm_plan();
        plan.active_mask = Some(
            std::iter::once(true)
                .chain(std::iter::repeat_n(false, 7))
                .collect(),
        );
        plan.initial_magnetization = std::iter::once([1.0, 0.0, 0.0])
            .chain(std::iter::repeat_n([0.0, 0.0, 0.0], 7))
            .collect();
        recertify_interactive_fdm_grid_certificate(&mut plan);
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");
        let display_selection = || {
            let mut state = DisplaySelectionState::default();
            state.selection.quantity = "H_demag".to_string();
            state.selection.kind = DisplayKind::VectorField;
            state
        };
        let mut preview = None;

        runtime
            .execute_with_live_preview_streaming(
                &plan,
                1e-14,
                &[],
                plan.grid.cells,
                8,
                &display_selection,
                None,
                None,
                &mut |update| {
                    if preview.is_none() {
                        preview = update.preview_field;
                    }
                    StepAction::Stop
                },
            )
            .expect("CPU interactive streaming runtime should execute");

        let preview = preview.expect("streaming update should include H_demag preview");
        assert!(
            preview.vector_field_values[3..6]
                .iter()
                .any(|component| component.abs() > 0.0),
            "the streaming H_demag preview must retain airbox vectors"
        );
    }

    #[test]
    fn cpu_interactive_snapshot_step_stats_uses_last_step_report_without_reobserving_state() {
        let plan = make_soa_fdm_plan();
        let mut runtime = InteractiveFdmPreviewRuntime::from_fdm_plan(
            &plan,
            FdmEngine::CpuReference,
            None,
            "cpu",
            fullmag_ir::ExecutionMode::Strict,
        )
        .expect("CPU interactive runtime should build");
        let display_selection = || {
            let mut state = DisplaySelectionState::default();
            state.selection.quantity = "E_total".to_string();
            state.selection.kind = DisplayKind::GlobalScalar;
            state
        };
        runtime
            .execute_with_live_preview(
                &plan,
                2e-14,
                plan.grid.cells,
                8,
                &display_selection,
                None,
                &mut |_| StepAction::Continue,
            )
            .expect("CPU interactive runtime should execute");

        reset_observe_state_calls();
        let stats = runtime
            .snapshot_step_stats()
            .expect("interactive step stats snapshot should build");

        assert_eq!(stats.step, 2);
        assert!(stats.e_total.is_finite());
        assert_eq!(
            observe_state_call_count(),
            0,
            "interactive step stats snapshot should reuse the last StepReport"
        );
    }
}

pub struct InteractiveFdmPreviewRuntime {
    inner: InteractiveFdmPreviewRuntimeInner,
}

enum InteractiveFdmPreviewRuntimeInner {
    Cpu(CpuInteractiveFdmPreviewRuntime),
    #[cfg(feature = "cuda")]
    Cuda(CudaInteractiveFdmPreviewRuntime),
}

/// Native interactive contexts count accepted steps from their creation. The
/// thermal stream starts at the offset bound to that context, independently
/// of the output schedule or of how many calls were used to reach this step.
fn thermal_stream_from_steps(
    temperature: Option<f64>,
    config: Option<&fullmag_ir::ThermalSeedConfig>,
    resolved_seed: Option<u64>,
    accepted_steps: u64,
) -> Result<Option<fullmag_ir::ThermalStreamState>, RunError> {
    if temperature.unwrap_or(0.0) <= 0.0 { return Ok(None); }
    let seed = resolved_seed.filter(|seed| *seed != 0).ok_or_else(|| RunError {
        message: "interactive thermal backend has no resolved seed".into(),
    })?;
    let next_interval = config.map_or(0, |config| config.interval_offset())
        .checked_add(accepted_steps).ok_or_else(|| RunError {
            message: "interactive thermal interval counter overflow".into(),
        })?;
    Ok(Some(fullmag_ir::ThermalStreamState { resolved_seed: seed, next_interval }))
}

#[derive(Default)]
struct PausedTimestep {
    next_dt: Option<f64>,
    armed: bool,
    stage_origin: Option<f64>,
    output_schedules: Option<(Vec<OutputSchedule>, Vec<OutputSchedule>)>,
}

impl PausedTimestep {
    fn arm(&mut self) -> Result<(), RunError> {
        if self.next_dt.is_none() {
            return Err(RunError { message: "interactive runtime has no paused timestep to resume".into() });
        }
        self.armed = true;
        Ok(())
    }

    fn stage_origin(&self, current_time: f64) -> f64 {
        if self.armed { self.stage_origin.unwrap_or(current_time) } else { current_time }
    }

    fn waveform_origin(&self, current_time: f64, explicit_origin: Option<f64>) -> f64 {
        // A retained plan can omit the origin. The live solver still uses the original stage clock.
        explicit_origin.unwrap_or_else(|| self.stage_origin(current_time))
    }

    fn restore_output_schedules(&self, scalars: &mut Vec<OutputSchedule>, fields: &mut Vec<OutputSchedule>) -> Result<(), RunError> {
        if self.armed {
            if let Some((saved_scalars, saved_fields)) = self.output_schedules.as_ref() {
                let same_outputs = |a: &[OutputSchedule], b: &[OutputSchedule]| {
                    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| {
                        x.name == y.name && x.every_seconds.to_bits() == y.every_seconds.to_bits()
                    })
                };
                if !same_outputs(scalars, saved_scalars) || !same_outputs(fields, saved_fields) {
                    return Err(RunError { message: "paused LLG output schedule changed".into() });
                }
                scalars.clone_from(saved_scalars);
                fields.clone_from(saved_fields);
            } else if !scalars.is_empty() || !fields.is_empty() {
                return Err(RunError { message: "paused LLG has no saved output schedule".into() });
            }
        }
        Ok(())
    }

    // Rebase local cursors to the next segment. An absolute cursor uses zero elapsed time.
    fn save_output_schedules(&mut self, elapsed: f64, scalars: &[OutputSchedule], fields: &[OutputSchedule]) {
        let rebase = |schedules: &[OutputSchedule]| {
            schedules.iter().cloned().map(|mut schedule| {
                schedule.next_time -= elapsed;
                schedule.last_sampled_time = schedule.last_sampled_time.map(|t| t - elapsed);
                schedule
            }).collect::<Vec<_>>()
        };
        self.output_schedules = Some((rebase(scalars), rebase(fields)));
    }

    fn begin(&mut self, initial_dt: f64, segment_start: f64) -> f64 {
        let next = self.next_dt.take();
        let armed = std::mem::take(&mut self.armed);
        if !armed { self.stage_origin = Some(segment_start); }
        self.output_schedules = None;
        if armed { next.unwrap_or(initial_dt) } else { initial_dt }
    }

    fn pause(&mut self, next_dt: f64) {
        self.next_dt = Some(next_dt);
        self.armed = false;
    }
}

struct CpuInteractiveFdmPreviewRuntime {
    paused_timestep: PausedTimestep,
    problem: ExchangeLlgProblem,
    state: ExchangeLlgState,
    state_soa: Option<ExchangeLlgStateSoA>,
    last_step_report: Option<StepReport>,
    fft_workspace: FftWorkspace,
    integrator_buffers: IntegratorBuffers,
    original_grid: [u32; 3],
    plan_signature: FdmPlanIR,
    frozen_spins_identity_plan: Option<fullmag_ir::ResolvedFrozenSpinsPlanIR>,
    provenance: ExecutionProvenance,
    total_steps: u64,
}

#[cfg(feature = "cuda")]
struct CudaInteractiveFdmPreviewRuntime {
    paused_timestep: PausedTimestep,
    backend: NativeFdmBackend,
    receipt_lifecycle: FdmGpuReceiptLifecycle,
    original_grid: [u32; 3],
    plan_signature: FdmPlanIR,
    provenance: ExecutionProvenance,
    total_steps: u64,
    total_time: f64,
    frozen_spins_identity_plan: Option<fullmag_ir::ResolvedFrozenSpinsPlanIR>,
    frozen_spins_state: Option<fullmag_engine::FrozenSpinsState>,
}

pub struct InteractiveFemPreviewRuntime {
    inner: InteractiveFemPreviewRuntimeInner,
    stage_context: FemStageExecutionContext,
    frozen_spins_identity_plan: Option<fullmag_ir::ResolvedFrozenSpinsPlanIR>,
    frozen_spins_state: Option<fullmag_engine::FrozenSpinsState>,
}

enum InteractiveFemPreviewRuntimeInner {
    #[allow(dead_code)]
    Cpu(CpuInteractiveFemPreviewRuntime),
    #[cfg(feature = "fem-gpu")]
    Gpu(GpuInteractiveFemPreviewRuntime),
}

struct CpuInteractiveFemPreviewRuntime {
    paused_timestep: PausedTimestep,
    problem: FemLlgProblem,
    state: FemLlgState,
    integrator_ws: FemIntegratorWorkspace,
    antenna_field: Vec<[f64; 3]>,
    mesh: crate::types::FemMeshPayload,
    plan_signature: FemPlanIR,
    provenance: ExecutionProvenance,
    total_steps: u64,
}

#[cfg(feature = "fem-gpu")]
struct GpuInteractiveFemPreviewRuntime {
    // The MFEM-backed runtime supports both native CPU and CUDA.
    engine: FemEngine,
    paused_timestep: PausedTimestep,
    backend: NativeFemBackend,
    mesh: crate::types::FemMeshPayload,
    node_count: usize,
    plan_signature: FemPlanIR,
    provenance: ExecutionProvenance,
    total_steps: u64,
    total_time: f64,
}

impl InteractiveFdmPreviewRuntime {
    fn paused_timestep_mut(&mut self) -> &mut PausedTimestep {
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => &mut runtime.paused_timestep,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => &mut runtime.paused_timestep,
        }
    }

    pub(crate) fn resume_paused_stage(&mut self) -> Result<(), RunError> {
        self.paused_timestep_mut().arm()
    }

    pub(crate) fn thermal_stream_state(&self) -> Result<Option<fullmag_ir::ThermalStreamState>, RunError> {
        match &self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => {
                if runtime.problem.temperature <= 0.0 { return Ok(None); }
                Ok(Some(fullmag_ir::ThermalStreamState {
                    resolved_seed: runtime.problem.thermal_seed,
                    next_interval: runtime.problem.thermal_step(),
                }))
            }
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => thermal_stream_from_steps(
                runtime.plan_signature.temperature,
                runtime.plan_signature.thermal_seed_config.as_ref(),
                runtime.backend.resolved_thermal_seed(),
                runtime.total_steps,
            ),
        }
    }

    pub fn create(problem: &ProblemIR) -> Result<Self, RunError> {
        let plan = fullmag_plan::plan(problem)?;
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Err(RunError {
                message:
                    "interactive FDM preview runtime is supported only for single-layer FDM plans"
                        .to_string(),
            });
        };
        crate::validate_fdm_plan_mechanics_execution_support(fdm)?;
        let resolution = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, fdm)?;
        Self::from_fdm_plan(
            fdm,
            resolution.engine,
            resolution.fallback,
            &crate::solver_runtime::selection::requested_registry_device_for_fdm(problem),
            problem.validation_profile.execution_mode,
        )
    }

    pub(crate) fn create_from_plan(
        problem: &ProblemIR,
        plan: &FdmPlanIR,
    ) -> Result<Self, RunError> {
        crate::validate_fdm_plan_mechanics_execution_support(plan)?;
        let resolution = dispatch::resolve_fdm_engine_for_plan_with_trail(problem, plan)?;
        Self::from_fdm_plan(
            plan,
            resolution.engine,
            resolution.fallback,
            &crate::solver_runtime::selection::requested_registry_device_for_fdm(problem),
            problem.validation_profile.execution_mode,
        )
    }

    fn from_fdm_plan(
        plan: &FdmPlanIR,
        engine: FdmEngine,
        fallback: Option<ResolvedFallback>,
        requested_device: &str,
        execution_mode: fullmag_ir::ExecutionMode,
    ) -> Result<Self, RunError> {
        crate::validate_fdm_plan_mechanics_execution_support(plan)?;
        let _ = (requested_device, execution_mode);
        let inner = match engine {
            FdmEngine::CpuReference => {
                let (problem, state) = cpu_reference::build_snapshot_problem_and_state(plan)?;
                let state_soa = if problem.soa_fast_path_supported() {
                    Some(state.to_soa())
                } else {
                    None
                };
                let fft_workspace = problem.try_create_workspace().map_err(|error| RunError {
                    message: error.to_string(),
                })?;
                let integrator_buffers = problem.create_integrator_buffers();
                let mut provenance = cpu_execution_provenance(plan)?;
                provenance.fdm_cpu_state_layout = Some(FdmCpuStateLayoutProvenance::from_problem(
                    &problem,
                    state_soa.is_some(),
                    None,
                ));
                attach_resolved_fallback_to_provenance(&mut provenance, fallback);
                InteractiveFdmPreviewRuntimeInner::Cpu(CpuInteractiveFdmPreviewRuntime {
                    paused_timestep: PausedTimestep::default(),
                    problem,
                    state,
                    state_soa,
                    last_step_report: None,
                    fft_workspace,
                    integrator_buffers,
                    original_grid: plan.grid.cells,
                    plan_signature: normalize_plan_signature(plan),
                    frozen_spins_identity_plan: plan.frozen_spins.clone(),
                    provenance,
                    total_steps: 0,
                })
            }
            FdmEngine::CpuNativeHpc => {
                return Err(RunError {
                    message: "interactive live preview is not supported on fdm_cpu_native_hpc; use batch execution or fdm_cpu_reference".to_string(),
                });
            }
            FdmEngine::CudaFdm => {
                #[cfg(feature = "cuda")]
                {
                    let frozen_spins_state = plan
                        .frozen_spins
                        .as_ref()
                        .map(|frozen_plan| {
                            fullmag_engine::FrozenSpinsState::capture_at_activation(
                                frozen_plan,
                                plan.active_mask.as_deref(),
                                &plan.initial_magnetization,
                            )
                            .map_err(|error| RunError {
                                message: format!(
                                    "interactive CUDA Frozen Spins activation metadata failed: {error}"
                                ),
                            })
                        })
                        .transpose()?;
                    let backend = NativeFdmBackend::create(plan)?;
                    let device_info = backend.device_info()?;
                    let mut provenance = cuda_execution_provenance(plan, &device_info, &backend)?;
                    let (receipt_lifecycle, initial_receipt) =
                        FdmGpuReceiptLifecycle::begin(&backend, requested_device, execution_mode)?;
                    provenance.fdm_gpu_execution_receipt = Some(initial_receipt);
                    attach_resolved_fallback_to_provenance(&mut provenance, fallback);
                    InteractiveFdmPreviewRuntimeInner::Cuda(CudaInteractiveFdmPreviewRuntime {
                    paused_timestep: PausedTimestep::default(),
                        backend,
                        receipt_lifecycle,
                        original_grid: plan.grid.cells,
                        plan_signature: normalize_plan_signature(plan),
                        provenance,
                        total_steps: 0,
                        total_time: 0.0,
                        frozen_spins_identity_plan: plan.frozen_spins.clone(),
                        frozen_spins_state,
                    })
                }
                #[cfg(not(feature = "cuda"))]
                {
                    return Err(RunError {
                        message:
                            "interactive CUDA FDM preview runtime requested but the runner was built without cuda"
                                .to_string(),
                    });
                }
            }
        };
        Ok(Self { inner })
    }

    pub fn matches_plan(&self, plan: &FdmPlanIR) -> bool {
        let normalized = normalize_plan_signature(plan);
        match &self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime.plan_signature == normalized,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => {
                runtime.plan_signature == normalized
            }
        }
    }

    pub fn can_continue_with_plan(&self, plan: &FdmPlanIR) -> bool {
        match &self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => {
                normalize_cpu_runtime_context_signature(&runtime.plan_signature)
                    == normalize_cpu_runtime_context_signature(plan)
            }
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => {
                normalize_runtime_context_signature(&runtime.plan_signature)
                    == normalize_runtime_context_signature(plan)
            }
        }
    }

    /// Apply a compatible stage plan to solver-owned state. CPU FDM supports
    /// an atomic frozen-spin active-set transition. CUDA keeps the stricter
    /// compatibility rule until its native backend exposes an equivalent
    /// transition API, so changed constraints are rebuilt rather than applied
    /// partially.
    pub fn apply_stage_plan(&mut self, plan: &FdmPlanIR) -> Result<(), RunError> {
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime.apply_stage_plan(plan),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => {
                if normalize_runtime_context_signature(&runtime.plan_signature)
                    != normalize_runtime_context_signature(plan)
                {
                    return Err(RunError {
                        message: "interactive CUDA FDM runtime context mismatch; caller must rebuild runtime before applying the stage plan".to_string(),
                    });
                }
                runtime.plan_signature = normalize_plan_signature(plan);
                Ok(())
            }
        }
    }

    pub fn supports_frozen_spins_reactivation_in_place(&self) -> bool {
        matches!(self.inner, InteractiveFdmPreviewRuntimeInner::Cpu(_))
    }

    pub fn apply_frozen_spins_reactivation_plan(
        &mut self,
        plan: &FdmPlanIR,
    ) -> Result<(), RunError> {
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => {
                runtime.apply_frozen_spins_reactivation_plan(plan)
            }
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(_) => Err(RunError {
                message:
                    "interactive CUDA FDM requires rebuild for explicit Frozen Spins reactivation"
                        .to_string(),
            }),
        }
    }

    pub fn execution_provenance(&self) -> ExecutionProvenance {
        match &self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime.provenance.clone(),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => runtime.provenance.clone(),
        }
    }

    pub fn frozen_spins_runtime_status(
        &self,
    ) -> Option<crate::constraints::FrozenSpinsRuntimeStatus> {
        match &self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime
                .frozen_spins_identity_plan
                .as_ref()
                .zip(runtime.problem.frozen_spins())
                .map(|(plan, state)| {
                    crate::constraints::FrozenSpinsRuntimeStatus::from_resolved_state(plan, state)
                }),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => runtime
                .frozen_spins_identity_plan
                .as_ref()
                .zip(runtime.frozen_spins_state.as_ref())
                .map(|(plan, state)| {
                    crate::constraints::FrozenSpinsRuntimeStatus::from_resolved_state(plan, state)
                }),
        }
    }

    pub fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        let result = match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => {
                runtime.upload_magnetization(magnetization)
            }
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => {
                runtime.upload_magnetization(magnetization)
            }
        };
        if result.is_ok() { *self.paused_timestep_mut() = PausedTimestep::default(); }
        result
    }

    pub fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime.snapshot_preview(request),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => runtime.snapshot_preview(request),
        }
    }

    pub fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => {
                runtime.snapshot_vector_fields(quantities, request)
            }
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => {
                runtime.snapshot_vector_fields(quantities, request)
            }
        }
    }

    pub fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime.snapshot_step_stats(),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => runtime.snapshot_step_stats(),
        }
    }

    pub fn execute_with_live_preview(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        crate::validate_fdm_plan_mechanics_execution_support(plan)?;
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime.execute_with_live_preview(
                plan,
                until_seconds,
                grid,
                field_every_n,
                display_selection,
                interrupt_requested,
                on_step,
            ),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => runtime.execute_with_live_preview(
                plan,
                until_seconds,
                grid,
                field_every_n,
                display_selection,
                interrupt_requested,
                on_step,
            ),
        }
    }

    pub(crate) fn execute_with_live_preview_streaming(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        artifact_writer: Option<ArtifactPipelineSender>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        crate::validate_fdm_plan_mechanics_execution_support(plan)?;
        match &mut self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(runtime) => runtime
                .execute_with_live_preview_streaming(
                    plan,
                    until_seconds,
                    outputs,
                    grid,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    artifact_writer,
                    on_step,
                ),
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(runtime) => runtime
                .execute_with_live_preview_streaming(
                    plan,
                    until_seconds,
                    outputs,
                    grid,
                    field_every_n,
                    display_selection,
                    interrupt_requested,
                    artifact_writer,
                    on_step,
                ),
        }
    }
}

#[cfg_attr(not(any(test, feature = "fem-gpu")), allow(dead_code))]
pub(crate) fn reuse_stage_fem_mesh_asset(
    stage_asset: &crate::types::StageFemMeshAsset,
) -> (crate::types::FemMeshPayload, FemStageExecutionContext) {
    (
        stage_asset.payload.clone(),
        FemStageExecutionContext::from_mesh_identity(stage_asset.identity.clone()),
    )
}

impl InteractiveFemPreviewRuntime {
    fn paused_timestep_mut(&mut self) -> &mut PausedTimestep {
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => &mut runtime.paused_timestep,
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => &mut runtime.paused_timestep,
        }
    }

    pub(crate) fn resume_paused_stage(&mut self) -> Result<(), RunError> {
        self.paused_timestep_mut().arm()
    }

    pub(crate) fn thermal_stream_state(&self) -> Result<Option<fullmag_ir::ThermalStreamState>, RunError> {
        match &self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => {
                if runtime.plan_signature.temperature.unwrap_or(0.0) > 0.0 {
                    return Err(RunError { message: "interactive FEM CPU baseline cannot report a thermal stream".into() });
                }
                Ok(None)
            }
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => thermal_stream_from_steps(
                runtime.plan_signature.temperature,
                runtime.plan_signature.thermal_seed_config.as_ref(),
                runtime.backend.resolved_thermal_seed(),
                runtime.total_steps,
            ),
        }
    }

    pub fn create(problem: &ProblemIR) -> Result<Self, RunError> {
        let plan = fullmag_plan::plan(problem)?;
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            return Err(RunError {
                message:
                    "interactive FEM preview runtime is supported only for FEM execution plans"
                        .to_string(),
            });
        };
        crate::validate_fem_plan_mechanics_execution_support(fem)?;
        let resolution = dispatch::resolve_fem_engine_for_plan_with_trail(problem, fem, false)?;
        eprintln!(
            "[fullmag-runner] interactive FEM engine: resolved_engine_id={} fallback={:?}",
            dispatch::fem_engine_label(resolution.engine),
            resolution.fallback.as_ref().map(|f| &f.reason),
        );
        Self::from_fem_plan(
            fem,
            resolution.engine,
            resolution.fallback,
            resolution.fem_crossover_decision,
            None,
            plan.common.execution_mode,
        )
    }

    pub(crate) fn create_from_plan(
        problem: &ProblemIR,
        plan: &FemPlanIR,
        stage_asset: Option<&crate::types::StageFemMeshAsset>,
        preview_enabled: bool,
    ) -> Result<Self, RunError> {
        crate::validate_fem_plan_mechanics_execution_support(plan)?;
        let resolution =
            dispatch::resolve_fem_engine_for_plan_with_trail(problem, plan, preview_enabled)?;
        eprintln!(
            "[fullmag-runner] interactive FEM engine: resolved_engine_id={} fallback={:?}",
            dispatch::fem_engine_label(resolution.engine),
            resolution.fallback.as_ref().map(|f| &f.reason),
        );
        Self::from_fem_plan(
            plan,
            resolution.engine,
            resolution.fallback,
            resolution.fem_crossover_decision,
            stage_asset,
            problem.validation_profile.execution_mode,
        )
    }

    fn from_fem_plan(
        plan: &FemPlanIR,
        engine: FemEngine,
        fallback: Option<ResolvedFallback>,
        crossover_decision: Option<crate::types::FemCrossoverDecision>,
        stage_asset: Option<&crate::types::StageFemMeshAsset>,
        execution_mode: fullmag_ir::ExecutionMode,
    ) -> Result<Self, RunError> {
        crate::validate_fem_plan_mechanics_execution_support(plan)?;
        #[cfg(not(feature = "fem-gpu"))]
        {
            let _ = (
                plan,
                engine,
                fallback,
                crossover_decision,
                stage_asset,
                execution_mode,
            );
            return Err(RunError {
                message:
                    "interactive native FEM runtime requested but the runner was built without fem-gpu"
                        .to_string(),
            });
        }

        #[cfg(feature = "fem-gpu")]
        {
            let effective_plan = match engine {
                FemEngine::CpuNative => fem_plan_for_cpu_native(plan),
                FemEngine::NativeGpu => fem_plan_for_native_gpu(plan),
            };
            let owned_stage_asset;
            let stage_asset = match stage_asset {
                Some(stage_asset) => stage_asset,
                None => {
                    owned_stage_asset =
                        crate::types::StageFemMeshAsset::build_from_fem_plan(&effective_plan);
                    &owned_stage_asset
                }
            };
            let (mesh, stage_context) = reuse_stage_fem_mesh_asset(stage_asset);
            let magnetic_node_mask = if effective_plan.is_p2_magnetization() {
                crate::p2_magnetization_space(&effective_plan.mesh)?.active
            } else {
                mesh_quantity_active_mask("m", &effective_plan.mesh)
                    .unwrap_or_else(|| vec![true; effective_plan.initial_magnetization.len()])
            };
            let frozen_spins_state = effective_plan
                .frozen_spins
                .as_ref()
                .map(|frozen_plan| {
                    fullmag_engine::FrozenSpinsState::capture_at_activation(
                        frozen_plan,
                        Some(&magnetic_node_mask),
                        &effective_plan.initial_magnetization,
                    )
                    .map_err(|error| RunError {
                        message: format!(
                            "interactive native FEM Frozen Spins activation metadata failed: {error}"
                        ),
                    })
                })
                .transpose()?;
            let backend = NativeFemBackend::create(&effective_plan)?;
            let device_info = backend.device_info()?;
            let mut provenance = fem_gpu_execution_provenance(&effective_plan, &device_info)?;
            if provenance.execution_engine == "fem_native_gpu"
                && effective_plan.relaxation.as_ref().is_some_and(|control| {
                    control.algorithm == fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                })
            {
                let bb_status = backend.gpu_bb_preconditioner_status()?;
                crate::relaxation::apply_native_fem_gpu_bb_preconditioner_runtime_provenance(
                    &mut provenance,
                    Some(bb_status.requested_policy),
                    bb_status.resolved_enabled,
                    &bb_status.solver_kind,
                    &bb_status.preconditioner_kind,
                    bb_status.fallback_reason.as_deref(),
                );
            }
            if execution_mode == fullmag_ir::ExecutionMode::Strict
                && provenance.execution_engine == "fem_native_gpu"
            {
                let build_info = crate::native_fem::strict_gpu_runtime_build_info()?;
                provenance.mfem_version = Some(build_info.mfem_version);
                provenance.hypre_version = Some(build_info.hypre_version);
            }
            attach_resolved_fallback_to_provenance(&mut provenance, fallback);
            attach_fem_crossover_decision_to_provenance(&mut provenance, crossover_decision);
            let inner = InteractiveFemPreviewRuntimeInner::Gpu(GpuInteractiveFemPreviewRuntime {
                engine,
                    paused_timestep: PausedTimestep::default(),
                backend,
                mesh,
                node_count: magnetic_node_mask.len(),
                plan_signature: normalize_fem_plan_signature(&effective_plan),
                provenance,
                total_steps: 0,
                total_time: effective_plan.time_stage.start_time_s,
            });
            Ok(Self {
                inner,
                stage_context,
                frozen_spins_identity_plan: effective_plan.frozen_spins.clone(),
                frozen_spins_state,
            })
        }
    }

    pub(crate) fn stage_context(&self) -> &FemStageExecutionContext {
        &self.stage_context
    }

    pub fn matches_plan(&self, plan: &FemPlanIR) -> bool {
        match &self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => {
                runtime.plan_signature
                    == normalize_fem_plan_signature(&fem_plan_for_cpu_native(plan))
            }
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => {
                runtime.plan_signature
                    == normalize_fem_plan_signature(&runtime.effective_plan(plan))
            }
        }
    }

    pub fn can_continue_with_plan(&self, plan: &FemPlanIR) -> bool {
        match &self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => {
                normalize_fem_runtime_context_signature(&runtime.plan_signature)
                    == normalize_fem_runtime_context_signature(&fem_plan_for_cpu_native(plan))
            }
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => {
                normalize_fem_runtime_context_signature(&runtime.plan_signature)
                    == normalize_fem_runtime_context_signature(&runtime.effective_plan(plan))
            }
        }
    }

    pub fn execution_provenance(&self) -> ExecutionProvenance {
        match &self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => runtime.provenance.clone(),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => runtime.provenance.clone(),
        }
    }

    pub fn frozen_spins_runtime_status(
        &self,
    ) -> Option<crate::constraints::FrozenSpinsRuntimeStatus> {
        self.frozen_spins_identity_plan
            .as_ref()
            .zip(self.frozen_spins_state.as_ref())
            .map(|(plan, state)| {
                crate::constraints::FrozenSpinsRuntimeStatus::from_resolved_state(plan, state)
            })
    }

    pub fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        let result = match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => {
                runtime.upload_magnetization(magnetization)
            }
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => {
                runtime.upload_magnetization(magnetization)
            }
        };
        if result.is_ok() { *self.paused_timestep_mut() = PausedTimestep::default(); }
        result
    }

    pub fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => runtime.snapshot_preview(request),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => runtime.snapshot_preview(request),
        }
    }

    pub fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => {
                runtime.snapshot_vector_fields(quantities, request)
            }
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => {
                runtime.snapshot_vector_fields(quantities, request)
            }
        }
    }

    /// Low-level in-memory execution. This returns a `RunResult` without
    /// publishing producer provenance or a qualified relaxation artifact bundle.
    /// Artifact-producing callers use the runner entry point that binds the
    /// execution identity before dispatch and writes the exact payloads.
    pub fn execute_with_live_preview(
        &mut self,
        plan: &FemPlanIR,
        until_seconds: f64,
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        crate::validate_fem_plan_mechanics_execution_support(plan)?;
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => runtime.execute_with_live_preview(
                plan,
                until_seconds,
                field_every_n,
                display_selection,
                interrupt_requested,
                on_step,
            ),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => runtime.execute_with_live_preview(
                plan,
                until_seconds,
                field_every_n,
                display_selection,
                interrupt_requested,
                on_step,
            ),
        }
    }

    pub(crate) fn execute_with_live_preview_streaming(
        &mut self,
        plan: &FemPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        field_every_n: u64,
        artifact_writer: Option<ArtifactPipelineSender>,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        crate::validate_fem_plan_mechanics_execution_support(plan)?;
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => runtime
                .execute_with_live_preview_streaming(
                    plan,
                    until_seconds,
                    outputs,
                    field_every_n,
                    artifact_writer,
                    display_selection,
                    interrupt_requested,
                    on_step,
                ),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => runtime
                .execute_with_live_preview_streaming(
                    plan,
                    until_seconds,
                    outputs,
                    field_every_n,
                    artifact_writer,
                    display_selection,
                    interrupt_requested,
                    on_step,
                ),
        }
    }

    pub fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(runtime) => runtime.snapshot_step_stats(),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => runtime.snapshot_step_stats(),
        }
    }

    pub fn set_solver_profile_config(
        &mut self,
        config: &crate::SolverProfileConfig,
    ) -> Result<(), RunError> {
        let _ = config;
        match &mut self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(_) => Ok(()),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(runtime) => {
                runtime.backend.set_step_profile(config.enabled)
            }
        }
    }
}

impl CpuInteractiveFdmPreviewRuntime {
    /// Resolve all fallible controls before changing the accepted solver state.
    fn resolve_stage_dynamics(
        plan: &FdmPlanIR,
    ) -> Result<(fullmag_engine::LlgConfig, Option<crate::types::TimestepPolicyProvenance>), RunError> {
        let timestep = cpu_stage_timestep_policy(plan)?;
        Ok((cpu_reference::resolve_cpu_llg_dynamics(plan)?, timestep))
    }

    fn initial_stage_dt(&self) -> Result<f64, RunError> {
        self.provenance.timestep_policy.as_ref()
            .map(|policy| policy.initial_dt())
            .ok_or_else(|| RunError { message: "interactive LLG requires a timestep policy".into() })
    }

    /// Preserve accepted history across pauses when the RHS and controls agree.
    /// A changed waveform origin or dynamics requires fresh FSAL/ABM history.
    fn install_stage_dynamics_and_drives(
        &mut self,
        plan: &FdmPlanIR,
        (dynamics, timestep): (fullmag_engine::LlgConfig, Option<crate::types::TimestepPolicyProvenance>),
    ) {
        self.provenance.timestep_policy = timestep;
        let drives = cpu_reference::resolved_regional_field_drives(
            plan, plan.time_stage.waveform_origin_time_s(),
        );
        if self.problem.dynamics == dynamics && self.problem.regional_field_drives == drives {
            return;
        }
        self.problem.dynamics = dynamics;
        self.problem.regional_field_drives = drives;
        self.state.invalidate_fsal();
        self.state.reset_abm_history();
        self.state_soa = self.problem.soa_fast_path_supported().then(|| self.state.to_soa());
        self.last_step_report = None;
    }

    fn apply_stage_plan(&mut self, plan: &FdmPlanIR) -> Result<(), RunError> {
        let normalized_plan = normalize_plan_signature(plan);
        let dynamics = Self::resolve_stage_dynamics(plan)?;
        if self.plan_signature == normalized_plan {
            self.install_stage_dynamics_and_drives(plan, dynamics);
            return Ok(());
        }
        if normalize_cpu_runtime_context_signature(&self.plan_signature)
            != normalize_cpu_runtime_context_signature(plan)
        {
            return Err(RunError {
                message: "interactive CPU FDM runtime context mismatch; caller must rebuild runtime before applying the stage plan".to_string(),
            });
        }
        self.problem
            .transition_frozen_spins_at_stage_boundary(plan.frozen_spins.as_ref(), &mut self.state)
            .map_err(|error| RunError {
                message: format!(
                    "applying interactive CPU frozen-spin stage transition failed: {error}"
                ),
            })?;
        self.install_stage_dynamics_and_drives(plan, dynamics);
        self.state_soa = if self.problem.soa_fast_path_supported() {
            Some(self.state.to_soa())
        } else {
            None
        };
        self.last_step_report = None;
        if let Some(frozen_spins) = plan.frozen_spins.as_ref() {
            self.frozen_spins_identity_plan = Some(frozen_spins.clone());
        }
        self.plan_signature = normalized_plan;
        Ok(())
    }

    fn apply_frozen_spins_reactivation_plan(&mut self, plan: &FdmPlanIR) -> Result<(), RunError> {
        let normalized_plan = normalize_plan_signature(plan);
        if normalize_cpu_runtime_context_signature(&self.plan_signature)
            != normalize_cpu_runtime_context_signature(plan)
        {
            return Err(RunError {
                message: "interactive CPU FDM runtime context mismatch; caller must rebuild runtime before Frozen Spins reactivation".to_string(),
            });
        }

        match plan.frozen_spins.as_ref() {
            Some(frozen_spins) => self
                .problem
                .capture_frozen_spins_at_activation(frozen_spins, &mut self.state)
                .map_err(|error| RunError {
                    message: format!(
                        "applying interactive CPU Frozen Spins explicit reactivation failed: {error}"
                    ),
                })?,
            None => self
                .problem
                .transition_frozen_spins_at_stage_boundary(None, &mut self.state)
                .map_err(|error| RunError {
                    message: format!(
                        "applying interactive CPU Frozen Spins deactivation failed: {error}"
                    ),
                })?,
        }
        self.state_soa = if self.problem.soa_fast_path_supported() {
            Some(self.state.to_soa())
        } else {
            None
        };
        self.last_step_report = None;
        if let Some(frozen_spins) = plan.frozen_spins.as_ref() {
            self.frozen_spins_identity_plan = Some(frozen_spins.clone());
        }
        self.plan_signature = normalized_plan;
        Ok(())
    }

    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.state
            .set_magnetization(magnetization.to_vec())
            .map_err(|error| RunError {
                message: format!("setting interactive CPU magnetization failed: {}", error),
            })?;
        self.state_soa = if self.problem.soa_fast_path_supported() {
            Some(self.state.to_soa())
        } else {
            None
        };
        self.last_step_report = None;
        Ok(())
    }

    #[cfg(test)]
    fn soa_fast_path_active(&self) -> bool {
        self.state_soa.is_some()
    }

    fn step(
        &mut self,
        dt_step: f64,
        hard_endpoint_s: Option<f64>,
    ) -> Result<StepReport, RunError> {
        if self.state_soa.is_none() && self.problem.soa_fast_path_supported() {
            self.state_soa = Some(self.state.to_soa());
        }

        let report = if let Some(state_soa) = self.state_soa.as_mut() {
            let result = if let Some(endpoint) = hard_endpoint_s {
                self.problem.step_rk45_soa_to_hard_endpoint_with_buffers_evaluation(
                    state_soa, endpoint, &mut self.fft_workspace, &mut self.integrator_buffers,
                    EvaluationRequest::Full,
                )
            } else {
                self.problem.step_soa_with_buffers_evaluation(
                    state_soa, dt_step, &mut self.fft_workspace, &mut self.integrator_buffers,
                    EvaluationRequest::Full,
                )
            }.map_err(|error| RunError {
                message: format!("interactive CPU step failed: {}", error),
            })?;
            state_soa.write_back_to(&mut self.state);
            result
        } else {
            let result = if let Some(endpoint) = hard_endpoint_s {
                self.problem.step_rk45_to_hard_endpoint_with_buffers_evaluation(
                    &mut self.state, endpoint, &mut self.fft_workspace, &mut self.integrator_buffers,
                    EvaluationRequest::Full,
                )
            } else {
                self.problem.step_with_buffers_evaluation(
                    &mut self.state, dt_step, &mut self.fft_workspace, &mut self.integrator_buffers,
                    EvaluationRequest::Full,
                )
            };
            result.map_err(|error| RunError {
                message: format!("interactive CPU step failed: {}", error),
            })?
        };
        self.last_step_report = Some(report);
        Ok(report)
    }

    fn step_toward_stage_end(
        &mut self,
        plan: &FdmPlanIR,
        dt_step: f64,
        stage_end_s: f64,
    ) -> Result<StepReport, RunError> {
        let remaining = stage_end_s - self.state.time_seconds;
        let hard_endpoint = cpu_reference::should_use_rk45_hard_endpoint_step(
            plan.integrator,
            plan.adaptive_timestep.as_ref(),
            plan.relaxation.is_none(),
            false,
            false,
            remaining,
            dt_step,
        ).then(|| {
            if dt_step == remaining {
                stage_end_s
            } else {
                self.state.time_seconds + dt_step
            }
        });
        self.step(dt_step, hard_endpoint)
    }

    fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        let requested = [request.quantity.as_str()];
        if active_fdm_preview_quantities(FdmEngine::CpuReference, &self.plan_signature, &requested)
            .is_empty()
        {
            return Err(RunError {
                message: format!(
                    "preview quantity '{}' is not active for the current FDM problem",
                    request.quantity
                ),
            });
        }
        cpu_reference::snapshot_preview_from_state(
            &self.problem,
            &self.state,
            request,
            self.original_grid,
            self.plan_signature.active_mask.as_deref(),
        )
    }

    fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        let quantities = active_fdm_preview_quantities(
            FdmEngine::CpuReference,
            &self.plan_signature,
            quantities,
        );
        let sample_count = self.state.magnetization().len();
        crate::antenna_fields::validate_fdm_antenna_sample_counts(
            &self.plan_signature,
            sample_count,
        )?;
        self.problem.terms.per_node_field =
            cpu_reference::resolved_per_node_external_field_for_count(
                &self.plan_signature,
                sample_count,
                self.state.time_seconds,
            );
        let antenna_field = cpu_reference::resolved_antenna_zeeman_field_for_count(
            &self.plan_signature,
            sample_count,
            self.state.time_seconds,
        );
        let oersted_field = cpu_reference::resolved_oersted_visual_field_for_count(
            &self.problem,
            &self.plan_signature,
            sample_count,
            self.state.time_seconds,
            &antenna_field,
        );
        cpu_reference::snapshot_vector_fields_from_state(
            &self.problem,
            &self.state,
            &quantities,
            request,
            self.original_grid,
            self.plan_signature.active_mask.as_deref(),
            Some(&oersted_field),
            Some(&antenna_field),
        )
    }

    fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        if let Some(report) = self
            .last_step_report
            .as_ref()
            .filter(|report| same_time(report.time_seconds, self.state.time_seconds))
        {
            let mut stats = make_step_stats_from_report(
                self.total_steps,
                self.state.time_seconds,
                report,
                0,
                self.state.magnetization(),
                self.problem
                    .rotated_interfacial_dmi_energy_from_vectors(self.state.magnetization()),
            );
            cpu_reference::apply_cpu_adaptive_attempt_telemetry(
                &mut stats, &self.integrator_buffers, &self.plan_signature,
            );
            return Ok(stats);
        }

        let observables = cpu_reference::observe_state(&self.problem, &self.state)?;
        Ok(make_step_stats(
            self.total_steps,
            self.state.time_seconds,
            0.0,
            0,
            &observables,
        ))
    }

    fn live_preview_field(
        &mut self,
        request: &LivePreviewRequest,
        observables: &StateObservables,
        grid: [u32; 3],
    ) -> Result<LivePreviewField, RunError> {
        if matches!(
            request.quantity.as_str(),
            "H_demag" | "H_demag.x" | "H_demag.y" | "H_demag.z"
        ) {
            return self.snapshot_preview(request);
        }
        Ok(build_grid_preview_field(
            request,
            select_observables(observables, &request.quantity)?,
            grid,
            self.plan_signature.active_mask.as_deref(),
        ))
    }

    fn live_cached_preview_fields(
        &mut self,
        display_state: &DisplaySelectionState,
        observables: &StateObservables,
        grid: [u32; 3],
    ) -> Result<Option<Vec<LivePreviewField>>, RunError> {
        let Some(mut fields) = build_cached_grid_preview_fields(
            display_state, observables, grid, &self.plan_signature,
        ) else {
            return Ok(None);
        };
        for field in &mut fields {
            if field.quantity == "H_demag" {
                let mut request = display_state.preview_request();
                request.quantity = "H_demag".to_string();
                *field = self.snapshot_preview(&request)?;
            }
        }
        Ok(Some(fields))
    }

    fn execute_with_live_preview(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        if !normalize_runtime_context_signature(&self.plan_signature)
            .eq(&normalize_runtime_context_signature(plan))
        {
            return Err(RunError {
                message:
                    "interactive CPU runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FDM CPU runtime",
        )?;

        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let base_step = self.total_steps;
        let base_time = self.state.time_seconds;
        let stage_end_s = base_time + until_seconds;
        if until_seconds.is_finite() && (!stage_end_s.is_finite() || stage_end_s <= base_time) {
            return Err(RunError {
                message: format!("FDM stage of {until_seconds} s cannot advance from {base_time} s"),
            });
        }
        let dynamics = Self::resolve_stage_dynamics(plan)?;
        self.install_stage_dynamics_and_drives(plan, dynamics);
        let physical_events = cpu_reference::cpu_physical_event_schedule(
            plan, base_time, plan.time_stage.waveform_origin_time_s(), stage_end_s,
        );
        let initial_dt = self.initial_stage_dt()?;
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut last_cached_preview_revision: Option<u64> = None;
        let mut cancelled = false;
        let mut paused = false;
        let mut steps: Vec<StepStats> = Vec::new();
        let initial_observables = cpu_reference::observe_state(&self.problem, &self.state)?;
        let mut current_observables = initial_observables;
        let mut current_local_stats = make_step_stats(
            self.total_steps,
            self.state.time_seconds,
            0.0,
            0,
            &current_observables,
        );
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;

        while self.state.time_seconds < stage_end_s {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                current_local_stats.step,
                field_every_n,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.live_preview_field(&preview_cfg, &current_observables, grid)?)
            } else {
                None
            };
            let cached_preview_fields = if cached_display_due {
                self.live_cached_preview_fields(&display_state, &current_observables, grid)?
            } else {
                None
            };
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let next_physical = physical_events.next_after(self.state.time_seconds)
                .unwrap_or(stage_end_s);
            let dt_step = cpu_reference::cpu_physical_step(
                plan, self.state.time_seconds, dt.min(stage_end_s - self.state.time_seconds),
                next_physical, stage_end_s,
            )?;
            self.problem.set_next_mechanical_event(Some(next_physical));
            let wall_start = std::time::Instant::now();
            let report = self.step_toward_stage_end(plan, dt_step, stage_end_s)?;
            let wall_elapsed = wall_start.elapsed().as_nanos() as u64;
            self.total_steps += 1;
            if let Some(next) = report.suggested_next_dt {
                dt = next;
            }

            // Build lightweight StepStats from the StepReport (no redundant
            // observe).  Full observe_state is deferred until we know that
            // preview or cached-preview data is actually needed.
            let mut total_stats = make_step_stats_from_report(
                self.total_steps,
                self.state.time_seconds,
                &report,
                wall_elapsed,
                self.state.magnetization(),
                self.problem
                    .rotated_interfacial_dmi_energy_from_vectors(self.state.magnetization()),
            );
            cpu_reference::apply_cpu_adaptive_attempt_telemetry(
                &mut total_stats, &self.integrator_buffers, plan,
            );
            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                local_stats.step,
                field_every_n,
            );

            // Only run the expensive full observe when vector-field data is
            // actually needed (preview refresh or cached preview refresh).
            let needs_observables =
                (preview_due && !display_is_global_scalar(&display_state)) || cached_display_due;

            if needs_observables {
                let observables = cpu_reference::observe_state(&self.problem, &self.state)?;
                current_observables = observables;
            }

            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.live_preview_field(&preview_cfg, &current_observables, grid)?)
            } else {
                None
            };
            let cached_preview_fields = if cached_display_due {
                self.live_cached_preview_fields(&display_state, &current_observables, grid)?
            } else {
                None
            };
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            steps.push(local_stats.clone());
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        if paused { self.paused_timestep.pause(dt); }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(current_local_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );

        Ok(RunResult {
            status,
            steps,
            final_magnetization: self.state.magnetization().to_vec(),
            completion: Some(completion),
        })
    }

    fn execute_with_live_preview_streaming(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        _interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        artifact_writer: Option<ArtifactPipelineSender>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        if !normalize_runtime_context_signature(&self.plan_signature)
            .eq(&normalize_runtime_context_signature(plan))
        {
            return Err(RunError {
                message:
                    "interactive CPU runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FDM CPU runtime",
        )?;

        let base_time = self.state.time_seconds;
        let stage_end_s = base_time + until_seconds;
        if until_seconds.is_finite() && (!stage_end_s.is_finite() || stage_end_s <= base_time) {
            return Err(RunError {
                message: format!("FDM stage of {until_seconds} s cannot advance from {base_time} s"),
            });
        }
        let dynamics = Self::resolve_stage_dynamics(plan)?;
        self.install_stage_dynamics_and_drives(plan, dynamics);
        let initial_magnetization = self.state.magnetization().to_vec();
        let mut artifacts = if let Some(writer) = artifact_writer {
            ArtifactRecorder::streaming(self.provenance.clone(), writer)
        } else {
            ArtifactRecorder::in_memory(self.provenance.clone())
        };
        let mut scalar_schedules = collect_scalar_schedules(outputs)?;
        let mut field_schedules = collect_field_schedules(outputs)?;
        self.paused_timestep.restore_output_schedules(&mut scalar_schedules, &mut field_schedules)?;
        let default_scalar_trace = scalar_schedules.is_empty();
        let initial_observables = cpu_reference::observe_state(&self.problem, &self.state)?;
        let mut steps = Vec::new();
        if default_scalar_trace {
            let stats = make_step_stats(0, 0.0, 0.0, 0, &initial_observables);
            artifacts.record_scalar(&stats)?;
            steps.push(stats);
        } else {
            record_due_cpu_outputs(
                &initial_observables,
                None,
                0,
                0.0,
                0.0,
                0,
                &mut scalar_schedules,
                &mut field_schedules,
                &mut steps,
                &mut artifacts,
            )?;
        }
        let segment_start = self.state.time_seconds;
        let result = self.execute_cpu_streaming_loop(
            plan,
            until_seconds,
            grid,
            field_every_n,
            display_selection,
            on_step,
            default_scalar_trace,
            &mut scalar_schedules,
            &mut field_schedules,
            &mut steps,
            &mut artifacts,
        )?;
        if result.status == RunStatus::Paused {
            self.paused_timestep.save_output_schedules(self.state.time_seconds - segment_start, &scalar_schedules, &field_schedules);
        }
        let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
        Ok(ExecutedRun {
            result,
            initial_magnetization,
            field_snapshots,
            field_snapshot_count,
            provenance,
            auxiliary_artifacts: vec![],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_cpu_streaming_loop(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
        default_scalar_trace: bool,
        scalar_schedules: &mut [OutputSchedule],
        field_schedules: &mut [OutputSchedule],
        steps: &mut Vec<StepStats>,
        artifacts: &mut ArtifactRecorder,
    ) -> Result<RunResult, RunError> {
        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let base_step = self.total_steps;
        let base_time = self.state.time_seconds;
        let stage_end_s = base_time + until_seconds;
        if until_seconds.is_finite() && (!stage_end_s.is_finite() || stage_end_s <= base_time) {
            return Err(RunError {
                message: format!("FDM stage of {until_seconds} s cannot advance from {base_time} s"),
            });
        }
        let physical_events = cpu_reference::cpu_physical_event_schedule(
            plan, base_time, plan.time_stage.waveform_origin_time_s(), stage_end_s,
        );
        let output_periods = scalar_schedules.iter().chain(field_schedules.iter())
            .map(|schedule| schedule.every_seconds);
        let output_events = interactive_time_event_schedule_from_origin(
            &[], &[], base_time, base_time, until_seconds, None, None, output_periods,
            self.paused_timestep.stage_origin(base_time),
        );
        let initial_dt = self.initial_stage_dt()?;
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested: None, // CPU FDM checks interrupt via on_step StepAction
            last_preview_revision: None,
        };
        let mut cancelled = false;
        let mut paused = false;
        let mut latest_local_stats: Option<StepStats> = None;
        let mut current_observables = cpu_reference::observe_state(&self.problem, &self.state)?;
        let mut current_local_stats = make_step_stats(
            self.total_steps,
            self.state.time_seconds,
            0.0,
            0,
            &current_observables,
        );
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;

        while self.state.time_seconds < stage_end_s {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.live_preview_field(&preview_cfg, &current_observables, grid)?)
            } else {
                None
            };
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields: None,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let next_physical = physical_events.next_after(self.state.time_seconds)
                .unwrap_or(stage_end_s);
            let proposed = cpu_reference::cpu_output_capped_proposal(
                plan, self.state.time_seconds, dt.min(stage_end_s - self.state.time_seconds),
                &output_events,
            );
            let dt_step = cpu_reference::cpu_physical_step(
                plan, self.state.time_seconds, proposed, next_physical, stage_end_s,
            )?;
            self.problem.set_next_mechanical_event(Some(next_physical));
            let wall_start = std::time::Instant::now();
            let report = self.step_toward_stage_end(plan, dt_step, stage_end_s)?;
            artifacts.observe_physics_execution();
            let wall_elapsed = wall_start.elapsed().as_nanos() as u64;
            self.total_steps += 1;
            if let Some(next) = report.suggested_next_dt {
                dt = next;
            }

            // Build lightweight StepStats from the StepReport (no redundant
            // observe).  Full observe_state is deferred until we know that
            // outputs, preview, or field data is actually needed.
            let mut total_stats = make_step_stats_from_report(
                self.total_steps,
                self.state.time_seconds,
                &report,
                wall_elapsed,
                self.state.magnetization(),
                self.problem
                    .rotated_interfacial_dmi_energy_from_vectors(self.state.magnetization()),
            );
            cpu_reference::apply_cpu_adaptive_attempt_telemetry(
                &mut total_stats, &self.integrator_buffers, plan,
            );
            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            latest_local_stats = Some(local_stats.clone());

            // Determine what outputs are due BEFORE deciding whether to run
            // the expensive observe_state.
            let scalar_output_due = scalar_schedules
                .iter()
                .any(|schedule| is_due(local_stats.time, schedule.next_time));
            let due_field_names: Vec<String> = field_schedules
                .iter()
                .filter(|schedule| is_due(local_stats.time, schedule.next_time))
                .map(|schedule| schedule.name.clone())
                .collect();

            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let needs_observables = scalar_output_due
                || !due_field_names.is_empty()
                || (preview_due && !display_is_global_scalar(&display_state));

            // Only run the expensive full observe when actually needed.
            if needs_observables {
                let observables = cpu_reference::observe_state(&self.problem, &self.state)?;
                current_observables = observables;
            }

            if scalar_output_due || !due_field_names.is_empty() {
                record_due_cpu_outputs(
                    &current_observables,
                    Some((&self.integrator_buffers, plan)),
                    local_stats.step,
                    local_stats.time,
                    report.dt_used,
                    wall_elapsed,
                    scalar_schedules,
                    field_schedules,
                    steps,
                    artifacts,
                )?;
            }

            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.live_preview_field(&preview_cfg, &current_observables, grid)?)
            } else {
                None
            };
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields: None,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            // Cooperative checkpoint: poll for pending control requests
            let control = checkpoint.check_control();
            if control != crate::interactive::commands::RuntimeControlOutcome::Continue {
                cancelled = true;
                break;
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        if let Some(final_stats) = latest_local_stats {
            let final_observables = cpu_reference::observe_state(&self.problem, &self.state)?;
            record_final_cpu_outputs(
                &final_observables,
                Some((&self.integrator_buffers, plan)),
                final_stats.step,
                final_stats.time,
                final_stats.dt,
                default_scalar_trace,
                field_schedules,
                steps,
                artifacts,
            )?;
        }

        if paused { self.paused_timestep.pause(dt); }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(current_local_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );

        Ok(RunResult {
            status,
            steps: steps.clone(),
            final_magnetization: self.state.magnetization().to_vec(),
            completion: Some(completion),
        })
    }
}

#[cfg(feature = "cuda")]
impl CudaInteractiveFdmPreviewRuntime {
    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.backend.upload_magnetization(magnetization)?;
        self.backend.refresh_observables()
    }

    fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        let requested = [request.quantity.as_str()];
        if active_fdm_preview_quantities(FdmEngine::CudaFdm, &self.plan_signature, &requested)
            .is_empty()
        {
            return Err(RunError {
                message: format!(
                    "preview quantity '{}' is not active for the current FDM problem",
                    request.quantity
                ),
            });
        }
        copy_cuda_live_preview_field(
            &self.backend,
            &self.plan_signature,
            request,
            self.original_grid,
            self.plan_signature.active_mask.as_deref(),
            self.total_time,
        )
    }

    fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        let quantities =
            active_fdm_preview_quantities(FdmEngine::CudaFdm, &self.plan_signature, quantities);
        let mut cached = Vec::new();
        let mut seen = HashSet::new();

        for quantity in quantities
            .iter()
            .filter_map(|quantity| normalized_quantity_name(quantity).ok())
        {
            if !seen.insert(quantity) {
                continue;
            }
            let mut preview_request = request.clone();
            preview_request.quantity = quantity.to_string();
            cached.push(copy_cuda_live_preview_field(
                &self.backend,
                &self.plan_signature,
                &preview_request,
                self.original_grid,
                self.plan_signature.active_mask.as_deref(),
                self.total_time,
            )?);
        }

        Ok(cached)
    }

    fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        self.backend.snapshot_step_stats(self.original_grid)
    }

    fn execute_with_live_preview_inner(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        if !normalize_runtime_context_signature(&self.plan_signature)
            .eq(&normalize_runtime_context_signature(plan))
        {
            return Err(RunError {
                message:
                    "interactive CUDA runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }
        let base_step = self.total_steps;
        let base_time = self.total_time;
        let stage_end_s = base_time + until_seconds;
        if !stage_end_s.is_finite() || stage_end_s <= base_time {
            return Err(RunError {
                message: "interactive stage end must be finite and after its start".to_string(),
            });
        }
        let physical_events = native_interactive_physical_events(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            plan.time_stage.waveform_origin_time_s.unwrap_or(base_time),
            stage_end_s,
        );
        let time_events = interactive_time_event_schedule(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            plan.time_stage.waveform_origin_time_s.unwrap_or(base_time),
            until_seconds,
            plan.slonczewski_time_expression.as_ref(),
            Some(plan.time_stage.start_time_s),
            std::iter::empty(),
        );
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FDM CUDA runtime",
        )?;
        let initial_dt = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fdm_cuda(plan.precision),
        )?
        .initial_dt();
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut backend_completion: Option<fullmag_ir::StageCompletionIR> = None;
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut last_cached_preview_revision: Option<u64> = None;
        let cell_count = (self.original_grid[0] as usize)
            * (self.original_grid[1] as usize)
            * (self.original_grid[2] as usize);
        let mut cancelled = false;
        let mut paused = false;
        let mut steps: Vec<StepStats> = Vec::new();
        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let mut current_local_stats = self.backend.snapshot_step_stats(grid)?;
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;
        let mut observations =
            crate::fdm::gpu::cuda::live_observations::FdmLiveObservationScheduler::new(plan, grid);

        while self.total_time < stage_end_s {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                current_local_stats.step,
                field_every_n,
            );
            let mut publication = observations.observe(
                &self.backend,
                &display_state,
                current_local_stats.step,
                current_local_stats.time,
                current_local_stats.dt,
            );
            publication.apply_to_stats(&mut current_local_stats);
            let preview_field = publication.preview_field.take();
            let cached_preview_fields = publication.cached_preview_fields.take();
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let remaining_s = stage_end_s - self.total_time;
            let proposed_dt = dt.min(remaining_s);
            let dt_step = cap_native_interactive_step(
                self.total_time,
                proposed_dt,
                &time_events,
                &physical_events,
                if plan.slonczewski_time_expression.is_some() {
                    0.0
                } else {
                    crate::schedules::OUTPUT_TIME_TOLERANCE
                },
            );
            let bounded_endpoint = is_short_physical_rk45_endpoint(
                plan.integrator,
                plan.adaptive_timestep.as_ref(),
                plan.relaxation.is_none()
                    && plan.spin_transport_plans.is_empty()
                    && plan.elastodynamics.as_ref().is_none_or(|mechanics| {
                        mechanics.mode == fullmag_ir::FdmMechanicalModeIR::PrescribedStrain
                    }),
                remaining_s,
                dt_step,
            );
            let step = if bounded_endpoint {
                // The native ABI validates the ordinary proposal and derives
                // the short interval from the physical end time.
                self.backend.step_single(dt, Some(stage_end_s), interrupt_requested)?
            } else {
                self.backend.step_interruptible(dt_step, interrupt_requested)?
            };
            let Some(total_stats) = step else {
                continue;
            };
            self.total_steps = total_stats.step;
            self.total_time = total_stats.time;
            if let Some(next) = total_stats.dt_suggested {
                dt = next;
            }

            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                local_stats.step,
                field_every_n,
            );
            let mut publication = observations.observe(
                &self.backend,
                &display_state,
                local_stats.step,
                local_stats.time,
                local_stats.dt,
            );
            publication.apply_to_stats(&mut local_stats);
            let preview_field = publication.preview_field.take();
            let cached_preview_fields = publication.cached_preview_fields.take();
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            steps.push(local_stats.clone());
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = if let Some(control) = plan.relaxation.as_ref() {
                if let Some(completion) = self.backend.stage_completion()? {
                    backend_completion = Some(completion);
                    true
                } else {
                    local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                        || torque_confirmation.observe_stats(
                            control,
                            &total_stats,
                            energy_plateau_range,
                            plan.gyromagnetic_ratio,
                            plan.material.damping,
                            pure_damping_relax,
                        )
                }
            } else {
                false
            };
            if stop_for_relaxation {
                break;
            }
        }

        publish_final_cuda_observations(
            &mut observations,
            &self.backend,
            &(checkpoint.display_selection)(),
            &current_local_stats,
            grid,
            on_step,
        );
        if paused { self.paused_timestep.pause(dt); }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = if let Some(mut completion) = backend_completion {
            completion.status = match status {
                RunStatus::Completed => "completed",
                RunStatus::Cancelled => "cancelled",
                RunStatus::Paused => "paused",
                RunStatus::Failed => "failed",
            }
            .to_string();
            completion
        } else {
            crate::relaxation::resolve_stage_completion(
                status,
                plan.relaxation.as_ref(),
                crate::relaxation::RelaxationCompletionMetrics {
                    max_torque_apm: Some(current_local_stats.max_torque_Apm),
                    torque_confirmed: torque_confirmation.confirmed(),
                    accepted_energy_plateau_range_j: energy_plateau.range(),
                    steps: current_local_stats.step,
                    relaxation_time_s: Some(current_local_stats.time),
                    numerical_stagnation: false,
                },
            )
        };

        let final_magnetization = self.backend.copy_m(cell_count)?;
        Ok(RunResult {
            status,
            steps,
            final_magnetization,
            completion: Some(completion),
        })
    }

    fn execute_with_live_preview(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        let outcome = self.execute_with_live_preview_inner(
            plan,
            until_seconds,
            grid,
            field_every_n,
            display_selection,
            interrupt_requested,
            on_step,
        );
        self.receipt_lifecycle.clone().finalize_after_outcome(
            &self.backend,
            &mut self.provenance,
            None,
            outcome,
        )
    }

    fn execute_with_live_preview_streaming(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        artifact_writer: Option<ArtifactPipelineSender>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        let outcome = self.execute_with_live_preview_streaming_inner(
            plan,
            until_seconds,
            outputs,
            grid,
            field_every_n,
            display_selection,
            interrupt_requested,
            artifact_writer,
            on_step,
        );
        let result = self.receipt_lifecycle.clone().finalize_after_outcome(
            &self.backend,
            &mut self.provenance,
            None,
            outcome,
        );
        result.map(|mut executed| {
            executed.provenance = self.provenance.clone();
            executed
        })
    }

    fn execute_with_live_preview_streaming_inner(
        &mut self,
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        grid: [u32; 3],
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        artifact_writer: Option<ArtifactPipelineSender>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        if !normalize_runtime_context_signature(&self.plan_signature)
            .eq(&normalize_runtime_context_signature(plan))
        {
            return Err(RunError {
                message:
                    "interactive CUDA runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }

        let cell_count = (self.original_grid[0] as usize)
            * (self.original_grid[1] as usize)
            * (self.original_grid[2] as usize);
        let initial_magnetization = self.backend.copy_m(cell_count)?;
        let mut artifacts = if let Some(writer) = artifact_writer {
            ArtifactRecorder::streaming(self.provenance.clone(), writer)
        } else {
            ArtifactRecorder::in_memory(self.provenance.clone())
        };
        let mut scalar_schedules = collect_scalar_schedules(outputs)?;
        let mut field_schedules = collect_field_schedules(outputs)?;
        let mut steps: Vec<StepStats> = Vec::new();
        self.paused_timestep.restore_output_schedules(&mut scalar_schedules, &mut field_schedules)?;
        let default_scalar_trace = scalar_schedules.is_empty();
        if self.paused_timestep.armed {
            let mut stats = self.backend.snapshot_step_stats(grid)?;
            stats.step = 0;
            stats.time = 0.0;
            record_due_cuda_runtime_outputs(
                &self.backend, &self.plan_signature, cell_count, &stats, self.total_time,
                &mut scalar_schedules, &mut field_schedules, &mut steps, &mut artifacts,
            )?;
        } else {
            capture_initial_cuda_runtime_fields(
                &self.backend, &self.plan_signature, cell_count, self.total_time,
                &mut field_schedules, &mut artifacts,
            )?;
        }

        let base_step = self.total_steps;
        let base_time = self.total_time;
        let stage_end_s = base_time + until_seconds;
        if !stage_end_s.is_finite() || stage_end_s <= base_time {
            return Err(RunError {
                message: "interactive stage end must be finite and after its start".to_string(),
            });
        }
        let output_periods = scalar_schedules
            .iter()
            .chain(field_schedules.iter())
            .map(|schedule| schedule.every_seconds);
        let physical_events = native_interactive_physical_events(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            plan.time_stage.waveform_origin_time_s.unwrap_or(base_time),
            stage_end_s,
        );
        let time_events = interactive_time_event_schedule_from_origin(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            plan.time_stage.waveform_origin_time_s.unwrap_or(base_time),
            until_seconds,
            plan.slonczewski_time_expression.as_ref(),
            Some(plan.time_stage.start_time_s),
            output_periods,
            self.paused_timestep.stage_origin(base_time),
        );
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FDM CUDA runtime",
        )?;
        let initial_dt = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fdm_cuda(plan.precision),
        )?
        .initial_dt();
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut last_cached_preview_revision: Option<u64> = None;
        let mut cancelled = false;
        let mut paused = false;
        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let mut latest_local_stats: Option<StepStats> = None;
        let mut current_local_stats = self.backend.snapshot_step_stats(grid)?;
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;
        let mut observations =
            crate::fdm::gpu::cuda::live_observations::FdmLiveObservationScheduler::new(plan, grid);

        while self.total_time < stage_end_s {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                current_local_stats.step,
                field_every_n,
            );
            let mut publication = observations.observe(
                &self.backend,
                &display_state,
                current_local_stats.step,
                current_local_stats.time,
                current_local_stats.dt,
            );
            publication.apply_to_stats(&mut current_local_stats);
            let preview_field = publication.preview_field.take();
            let cached_preview_fields = publication.cached_preview_fields.take();
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let remaining_s = stage_end_s - self.total_time;
            let proposed_dt = dt.min(remaining_s);
            let dt_step = cap_native_interactive_step(
                self.total_time,
                proposed_dt,
                &time_events,
                &physical_events,
                if plan.slonczewski_time_expression.is_some() {
                    0.0
                } else {
                    crate::schedules::OUTPUT_TIME_TOLERANCE
                },
            );
            let bounded_endpoint = is_short_physical_rk45_endpoint(
                plan.integrator,
                plan.adaptive_timestep.as_ref(),
                plan.relaxation.is_none()
                    && plan.spin_transport_plans.is_empty()
                    && plan.elastodynamics.as_ref().is_none_or(|mechanics| {
                        mechanics.mode == fullmag_ir::FdmMechanicalModeIR::PrescribedStrain
                    }),
                remaining_s,
                dt_step,
            );
            let step = if bounded_endpoint {
                // The native ABI validates the ordinary proposal and derives
                // the short interval from the physical end time.
                self.backend.step_single(dt, Some(stage_end_s), interrupt_requested)?
            } else {
                self.backend.step_interruptible(dt_step, interrupt_requested)?
            };
            let Some(total_stats) = step else {
                continue;
            };
            self.total_steps = total_stats.step;
            self.total_time = total_stats.time;
            if let Some(next) = total_stats.dt_suggested {
                dt = next;
            }

            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            latest_local_stats = Some(local_stats.clone());
            artifacts.observe_physics_execution();
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                local_stats.step,
                field_every_n,
            );
            let mut publication = observations.observe(
                &self.backend,
                &display_state,
                local_stats.step,
                local_stats.time,
                local_stats.dt,
            );
            publication.apply_to_stats(&mut local_stats);
            let preview_field = publication.preview_field.take();
            let cached_preview_fields = publication.cached_preview_fields.take();
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let scalar_output_due = scalar_schedules
                .iter()
                .any(|schedule| is_due(local_stats.time, schedule.next_time));
            if scalar_row_due || scalar_output_due {
                self.backend
                    .apply_average_m_to_step_stats(&mut local_stats)?;
                current_local_stats = local_stats.clone();
                latest_local_stats = Some(local_stats.clone());
            }
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid,
                fem_mesh_generation_id: None,
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            // The accepted boundary belongs to this segment even when its
            // callback requests a pause. Commit due outputs before saving cursors.
            if matches!(action, StepAction::Stop) {
                cancelled = true;
                break;
            }
            record_due_cuda_runtime_outputs(
                &self.backend,
                &self.plan_signature,
                cell_count,
                &local_stats,
                self.total_time,
                &mut scalar_schedules,
                &mut field_schedules,
                &mut steps,
                &mut artifacts,
            )?;
            if matches!(action, StepAction::Pause) {
                paused = true;
                break;
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        publish_final_cuda_observations(
            &mut observations,
            &self.backend,
            &(checkpoint.display_selection)(),
            &current_local_stats,
            grid,
            on_step,
        );
        record_final_cuda_runtime_outputs(
            &self.backend,
            &self.plan_signature,
            cell_count,
            latest_local_stats,
            self.total_time,
            default_scalar_trace,
            &scalar_schedules,
            &field_schedules,
            &mut steps,
            &mut artifacts,
        )?;

        let final_magnetization = self.backend.copy_m(cell_count)?;
        artifacts.update_provenance(self.provenance.clone());
        let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
        if paused {
            self.paused_timestep.save_output_schedules(self.total_time - base_time, &scalar_schedules, &field_schedules);
            self.paused_timestep.pause(dt);
        }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(current_local_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );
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
            auxiliary_artifacts: vec![],
            provenance,
        })
    }
}

#[cfg(feature = "cuda")]
fn publish_final_cuda_observations(
    observations: &mut crate::fdm::gpu::cuda::live_observations::FdmLiveObservationScheduler,
    backend: &crate::fdm::gpu::cuda::native::NativeFdmBackend,
    display: &DisplaySelectionState,
    stats: &StepStats,
    grid: [u32; 3],
    on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
) {
    let mut publication = observations.finish(backend, display, stats.step, stats.time, stats.dt);
    let mut stats = stats.clone();
    publication.apply_to_stats(&mut stats);
    let _ = on_step(StepUpdate {
        stats,
        grid,
        coupled_checkpoint: None,
        fem_mesh_generation_id: None,
        magnetization: None,
        preview_field: publication.preview_field.take(),
        cached_preview_fields: publication.cached_preview_fields.take(),
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: false,
        // A delayed observation is not an authoritative terminal state batch.
        terminal_field_snapshot: false,
        finished: false,
        magnetization_carrier: None,
    });
}

impl CpuInteractiveFemPreviewRuntime {
    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.state
            .set_magnetization(magnetization.to_vec())
            .map_err(|error| RunError {
                message: format!(
                    "setting interactive FEM CPU magnetization failed: {}",
                    error
                ),
            })
    }

    fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        let requested = [request.quantity.as_str()];
        if active_fem_preview_quantities(FemEngine::CpuNative, &self.plan_signature, &requested)
            .is_empty()
        {
            return Err(RunError {
                message: format!(
                    "preview quantity '{}' is not active for the current FEM problem",
                    request.quantity
                ),
            });
        }
        let observables =
            fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
        fem_baseline::build_fem_preview_field(
            request,
            &observables,
            &self.plan_signature.mesh,
            self.problem.material.saturation_magnetisation,
        )
    }

    fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        let quantities =
            active_fem_preview_quantities(FemEngine::CpuNative, &self.plan_signature, quantities);
        let observables =
            fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
        let mut cached = Vec::new();
        let mut seen = HashSet::new();
        for quantity in quantities
            .iter()
            .filter_map(|quantity| normalized_quantity_name(quantity).ok())
        {
            if !seen.insert(quantity) {
                continue;
            }
            let mut preview_request = request.clone();
            preview_request.quantity = quantity.to_string();
            cached.push(fem_baseline::build_fem_preview_field(
                &preview_request,
                &observables,
                &self.plan_signature.mesh,
                self.problem.material.saturation_magnetisation,
            )?);
        }
        Ok(cached)
    }

    fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        let observables =
            fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
        Ok(make_step_stats(
            self.total_steps,
            self.state.time_seconds,
            0.0,
            0,
            &observables,
        ))
    }

    fn execute_with_live_preview(
        &mut self,
        plan: &FemPlanIR,
        until_seconds: f64,
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        if !normalize_fem_runtime_context_signature(&self.plan_signature).eq(
            &normalize_fem_runtime_context_signature(&fem_plan_for_cpu_native(plan)),
        ) {
            return Err(RunError {
                message:
                    "interactive FEM CPU runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }

        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let base_step = self.total_steps;
        let base_time = self.state.time_seconds;
        let time_events = interactive_time_event_schedule(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            self.paused_timestep.waveform_origin(base_time, plan.time_stage.waveform_origin_time_s),
            until_seconds,
            None,
            None,
            std::iter::empty(),
        );
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FEM CPU runtime",
        )?;
        let initial_dt = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fem_cpu(plan.precision),
        )?
        .initial_dt();
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut last_cached_preview_revision: Option<u64> = None;
        let mut cancelled = false;
        let mut paused = false;
        let mut steps: Vec<StepStats> = Vec::new();
        let initial_observables =
            fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
        let mut current_observables = initial_observables;
        let mut current_local_stats = make_step_stats(
            self.total_steps,
            self.state.time_seconds,
            0.0,
            0,
            &current_observables,
        );
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;

        while self.state.time_seconds - base_time < until_seconds {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                current_local_stats.step,
                field_every_n,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(build_mesh_preview_field_with_active_mask(
                    &preview_cfg,
                    select_observables(&current_observables, &preview_cfg.quantity)?,
                    mesh_quantity_active_mask(&preview_cfg.quantity, &self.plan_signature.mesh),
                ))
            } else {
                None
            };
            let cached_preview_fields = if cached_display_due {
                build_cached_mesh_preview_fields(
                    &display_state,
                    &current_observables,
                    &self.plan_signature.mesh,
                )
            } else {
                None
            };
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let proposed_dt = dt.min(until_seconds - (self.state.time_seconds - base_time));
            let dt_step = crate::time_events::cap_timestep_to_next_event(
                self.state.time_seconds,
                proposed_dt,
                &time_events,
                crate::schedules::OUTPUT_TIME_TOLERANCE,
            );
            let wall_start = std::time::Instant::now();
            let report = self
                .problem
                .step_with_workspace(&mut self.state, dt_step, &mut self.integrator_ws)
                .map_err(|error| RunError {
                    message: format!("interactive FEM CPU step failed: {}", error),
                })?;
            let step_wall_us = wall_start.elapsed().as_micros();
            let wall_elapsed = wall_start.elapsed().as_nanos() as u64;
            self.total_steps += 1;
            if let Some(next) = report.suggested_next_dt {
                dt = next;
            }

            // Build lightweight StepStats from the StepReport (no redundant
            // demag / observe).  Full observe_state is deferred until we know
            // that preview or cached-preview data is actually needed.
            let total_stats = make_step_stats_from_report(
                self.total_steps,
                self.state.time_seconds,
                &report,
                wall_elapsed,
                self.state.magnetization(),
                0.0,
            );
            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                local_stats.step,
                field_every_n,
            );

            // Only run the expensive full observe when vector-field data is
            // actually needed (preview refresh or cached preview refresh).
            let needs_observables =
                (preview_due && !display_is_global_scalar(&display_state)) || cached_display_due;

            if needs_observables {
                let observe_start = std::time::Instant::now();
                let observables =
                    fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
                let observe_us = observe_start.elapsed().as_micros();
                current_observables = observables;

                if self.total_steps % 100 == 0 && (observe_us > 100 || step_wall_us > 5000) {
                    eprintln!(
                        "[fullmag-runner] FEM CPU step {} telemetry: integrate={:.1}ms observe={:.1}ms",
                        self.total_steps,
                        step_wall_us as f64 / 1000.0,
                        observe_us as f64 / 1000.0,
                    );
                }
            }

            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(build_mesh_preview_field_with_active_mask(
                    &preview_cfg,
                    select_observables(&current_observables, &preview_cfg.quantity)?,
                    mesh_quantity_active_mask(&preview_cfg.quantity, &self.plan_signature.mesh),
                ))
            } else {
                None
            };
            let cached_preview_fields = if cached_display_due {
                build_cached_mesh_preview_fields(
                    &display_state,
                    &current_observables,
                    &self.plan_signature.mesh,
                )
            } else {
                None
            };
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            steps.push(local_stats.clone());
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        if paused { self.paused_timestep.pause(dt); }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: None,
                torque_confirmed: false,
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );

        Ok(RunResult {
            status,
            steps,
            final_magnetization: self.state.magnetization().to_vec(),
            completion: Some(completion),
        })
    }

    fn execute_with_live_preview_streaming(
        &mut self,
        plan: &FemPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        field_every_n: u64,
        artifact_writer: Option<ArtifactPipelineSender>,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        if !normalize_fem_runtime_context_signature(&self.plan_signature).eq(
            &normalize_fem_runtime_context_signature(&fem_plan_for_cpu_native(plan)),
        ) {
            return Err(RunError {
                message:
                    "interactive FEM CPU runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }

        let initial_magnetization = self.state.magnetization().to_vec();
        let mut artifacts = if let Some(writer) = artifact_writer {
            ArtifactRecorder::streaming(self.provenance.clone(), writer)
        } else {
            ArtifactRecorder::in_memory(self.provenance.clone())
        };
        let mut scalar_schedules = collect_scalar_schedules(outputs)?;
        let mut field_schedules = collect_field_schedules(outputs)?;
        self.paused_timestep.restore_output_schedules(&mut scalar_schedules, &mut field_schedules)?;
        let default_scalar_trace = scalar_schedules.is_empty();
        let initial_observables =
            fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
        let mut steps = Vec::new();
        if default_scalar_trace {
            let stats = make_step_stats(0, 0.0, 0.0, 0, &initial_observables);
            artifacts.record_scalar(&stats)?;
            steps.push(stats);
        } else {
            record_due_cpu_outputs(
                &initial_observables,
                None,
                0,
                0.0,
                0.0,
                0,
                &mut scalar_schedules,
                &mut field_schedules,
                &mut steps,
                &mut artifacts,
            )?;
        }

        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let base_step = self.total_steps;
        let base_time = self.state.time_seconds;
        let output_periods = scalar_schedules
            .iter()
            .chain(field_schedules.iter())
            .map(|schedule| schedule.every_seconds);
        let time_events = interactive_time_event_schedule_from_origin(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            self.paused_timestep.waveform_origin(base_time, plan.time_stage.waveform_origin_time_s),
            until_seconds,
            None,
            None,
            output_periods,
            self.paused_timestep.stage_origin(base_time),
        );
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FEM CPU runtime",
        )?;
        let initial_dt = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            crate::types::TimestepExecutionLane::fem_cpu(plan.precision),
        )?
        .initial_dt();
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut cancelled = false;
        let mut paused = false;
        let mut latest_local_stats: Option<StepStats> = None;
        let mut current_observables =
            fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
        let mut current_local_stats = make_step_stats(
            self.total_steps,
            self.state.time_seconds,
            0.0,
            0,
            &current_observables,
        );
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;

        while self.state.time_seconds - base_time < until_seconds {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(build_mesh_preview_field_with_active_mask(
                    &preview_cfg,
                    select_observables(&current_observables, &preview_cfg.quantity)?,
                    mesh_quantity_active_mask(&preview_cfg.quantity, &self.plan_signature.mesh),
                ))
            } else {
                None
            };
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields: None,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let proposed_dt = dt.min(until_seconds - (self.state.time_seconds - base_time));
            let dt_step = crate::time_events::cap_timestep_to_next_event(
                self.state.time_seconds,
                proposed_dt,
                &time_events,
                crate::schedules::OUTPUT_TIME_TOLERANCE,
            );
            let wall_start = std::time::Instant::now();
            let report = self
                .problem
                .step_with_workspace(&mut self.state, dt_step, &mut self.integrator_ws)
                .map_err(|error| RunError {
                    message: format!("interactive FEM CPU step failed: {}", error),
                })?;
            artifacts.observe_physics_execution();
            let step_wall_us = wall_start.elapsed().as_micros();
            let wall_elapsed = wall_start.elapsed().as_nanos() as u64;
            self.total_steps += 1;
            if let Some(next) = report.suggested_next_dt {
                dt = next;
            }

            // Build lightweight StepStats from the StepReport (no redundant
            // demag / observe).  Full observe_state is deferred until we know
            // that preview or field-snapshot data is actually needed.
            let total_stats = make_step_stats_from_report(
                self.total_steps,
                self.state.time_seconds,
                &report,
                wall_elapsed,
                self.state.magnetization(),
                0.0,
            );
            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            latest_local_stats = Some(local_stats.clone());

            // Determine what outputs are due BEFORE deciding whether to run
            // the expensive observe_state.
            let scalar_due_for_output = scalar_schedules
                .iter()
                .any(|schedule| is_due(local_stats.time, schedule.next_time));
            let due_field_names: Vec<String> = field_schedules
                .iter()
                .filter(|schedule| is_due(local_stats.time, schedule.next_time))
                .map(|schedule| schedule.name.clone())
                .collect();

            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let needs_observables = !due_field_names.is_empty()
                || (preview_due && !display_is_global_scalar(&display_state));

            // Only run the expensive full observe when vector-field data is
            // actually needed (preview refresh or field snapshot output).
            if needs_observables {
                let observe_start = std::time::Instant::now();
                let observables =
                    fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
                let observe_us = observe_start.elapsed().as_micros();
                current_observables = observables.clone();

                if self.total_steps % 100 == 0 && (observe_us > 100 || step_wall_us > 5000) {
                    eprintln!(
                        "[fullmag-runner] FEM CPU output-step {} telemetry: integrate={:.1}ms observe={:.1}ms",
                        self.total_steps,
                        step_wall_us as f64 / 1000.0,
                        observe_us as f64 / 1000.0,
                    );
                }

                // Record field snapshots that are due.
                if !due_field_names.is_empty() {
                    for name in &due_field_names {
                        artifacts.record_field_snapshot(FieldSnapshot {
                            name: name.clone(),
                            step: local_stats.step,
                            time: local_stats.time,
                            solver_dt: report.dt_used,
                            component_count: 3,
                            component_order: "xyz".into(),
                            location: "sample".into(),
                            scope: "full".into(),
                            revision: (local_stats.step as u64).saturating_add(1),
                            values: FieldSnapshot::flatten_vec3(
                                select_output_field_values_from_observables(&observables, name)?,
                            ),
                        })?;
                    }
                    advance_due_schedules(&mut field_schedules, local_stats.time);
                }
            }

            // Record scalar outputs (uses StepStats only, no vector fields).
            if scalar_due_for_output {
                artifacts.record_scalar(&local_stats)?;
                steps.push(local_stats.clone());
                advance_due_schedules(&mut scalar_schedules, local_stats.time);
            }

            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(build_mesh_preview_field_with_active_mask(
                    &preview_cfg,
                    select_observables(&current_observables, &preview_cfg.quantity)?,
                    mesh_quantity_active_mask(&preview_cfg.quantity, &self.plan_signature.mesh),
                ))
            } else {
                None
            };
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields: None,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        if let Some(final_stats) = latest_local_stats {
            let final_observables =
                fem_baseline::observe_state(&self.problem, &self.state, &self.antenna_field)?;
            record_final_cpu_outputs(
                &final_observables,
                None,
                final_stats.step,
                final_stats.time,
                final_stats.dt,
                default_scalar_trace,
                &field_schedules,
                &mut steps,
                &mut artifacts,
            )?;
        }

        let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
        if paused {
            self.paused_timestep.save_output_schedules(self.state.time_seconds - base_time, &scalar_schedules, &field_schedules);
            self.paused_timestep.pause(dt);
        }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(current_local_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );
        Ok(ExecutedRun {
            result: RunResult {
                status,
                steps,
                final_magnetization: self.state.magnetization().to_vec(),
                completion: Some(completion),
            },
            initial_magnetization,
            field_snapshots,
            field_snapshot_count,
            provenance,
            auxiliary_artifacts: vec![],
        })
    }
}

#[cfg(feature = "fem-gpu")]
impl GpuInteractiveFemPreviewRuntime {
    fn effective_plan(&self, plan: &FemPlanIR) -> FemPlanIR {
        match self.engine {
            FemEngine::CpuNative => fem_plan_for_cpu_native(plan),
            FemEngine::NativeGpu => fem_plan_for_native_gpu(plan),
        }
    }

    fn timestep_lane(&self) -> crate::types::TimestepExecutionLane {
        let precision = self.plan_signature.precision;
        match self.engine {
            FemEngine::CpuNative => crate::types::TimestepExecutionLane::fem_cpu(precision),
            FemEngine::NativeGpu => crate::types::TimestepExecutionLane::fem_gpu(precision),
        }
    }

    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.backend.upload_magnetization(magnetization)?;
        let _ = self.backend.snapshot_step_stats(self.node_count)?;
        Ok(())
    }

    fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        let requested = [request.quantity.as_str()];
        if active_fem_preview_quantities(self.engine, &self.plan_signature, &requested)
            .is_empty()
        {
            return Err(RunError {
                message: format!(
                    "preview quantity '{}' is not active for the current FEM problem",
                    request.quantity
                ),
            });
        }
        if normalized_quantity_name(&request.quantity).ok() == Some("H_ant") {
            let time = self.backend.snapshot_step_stats(self.node_count)?.time;
            let antenna_field =
                crate::antenna_fields::compute_antenna_field_at_time(&self.plan_signature, time)?;
            return Ok(build_mesh_preview_field_with_active_mask(
                request,
                &antenna_field,
                None,
            ));
        }
        self.backend
            .copy_live_preview_field(request, self.node_count)
    }

    fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        let quantities =
            active_fem_preview_quantities(self.engine, &self.plan_signature, quantities);
        let mut cached = Vec::new();
        let mut seen = HashSet::new();
        let antenna_time = if quantities.iter().any(|quantity| *quantity == "H_ant") {
            Some(self.backend.snapshot_step_stats(self.node_count)?.time)
        } else {
            None
        };

        for quantity in quantities
            .iter()
            .filter_map(|quantity| normalized_quantity_name(quantity).ok())
        {
            if !seen.insert(quantity) {
                continue;
            }
            let mut preview_request = request.clone();
            preview_request.quantity = quantity.to_string();
            if quantity == "H_ant" {
                let antenna_field = crate::antenna_fields::compute_antenna_field_at_time(
                    &self.plan_signature,
                    antenna_time.expect("H_ant requested with captured time"),
                )?;
                cached.push(build_mesh_preview_field_with_active_mask(
                    &preview_request,
                    &antenna_field,
                    None,
                ));
            } else {
                cached.push(
                    self.backend
                        .copy_live_preview_field(&preview_request, self.node_count)?,
                );
            }
        }

        Ok(cached)
    }

    fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        self.backend.snapshot_step_stats(self.node_count)
    }

    fn execute_with_live_preview(
        &mut self,
        plan: &FemPlanIR,
        until_seconds: f64,
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<RunResult, RunError> {
        if !normalize_fem_runtime_context_signature(&self.plan_signature).eq(
            &normalize_fem_runtime_context_signature(&self.effective_plan(plan)),
        ) {
            return Err(RunError {
                message:
                    "interactive FEM GPU runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }

        let base_step = self.total_steps;
        let base_time = self.total_time;
        let stage_end_s = base_time + until_seconds;
        if !stage_end_s.is_finite() || stage_end_s <= base_time {
            return Err(RunError {
                message: "interactive stage end must be finite and after its start".to_string(),
            });
        }
        let waveform_origin_time_s = self.paused_timestep
            .waveform_origin(base_time, plan.time_stage.waveform_origin_time_s);
        if !self.paused_timestep.armed {
            self.backend.begin_stage_with_waveform_origin(base_time, waveform_origin_time_s)?;
        }
        let physical_events = native_interactive_physical_events(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            waveform_origin_time_s,
            stage_end_s,
        );
        let time_events = physical_events.as_slice();
        let output_clock = FieldScheduleClock::for_fem(plan, stage_end_s);
        let stage_end_s = if matches!(output_clock, FieldScheduleClock::Fem { .. }) {
            crate::time_events::native_fem_event_end(base_time, stage_end_s, &physical_events)
        } else {
            stage_end_s
        };
        let resume_bounds = crate::time_events::native_fem_output_resume_bounds(plan);
        let event_bounds = interactive_fem_event_bounds(plan, output_clock);
        let terminal_rk45_s = (plan.integrator == Some(fullmag_ir::IntegratorChoice::Rk45))
            .then_some(stage_end_s);
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FEM GPU runtime",
        )?;
        let initial_dt = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            self.timestep_lane(),
        )?
        .initial_dt();
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut last_cached_preview_revision: Option<u64> = None;
        let mut cancelled = false;
        let mut paused = false;
        let mut steps: Vec<StepStats> = Vec::new();
        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let mut current_local_stats = self.backend.snapshot_step_stats(self.node_count)?;
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;

        while self.total_time < stage_end_s
            && !((plan.fixed_timestep.is_some() || (event_bounds.is_some() && terminal_rk45_s.is_none()))
                && crate::time_events::at_fem_stage_end(base_time, self.total_time, stage_end_s))
        {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                current_local_stats.step,
                field_every_n,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.snapshot_preview(&preview_cfg)?)
            } else {
                None
            };
            let cached_preview_fields = if cached_display_due {
                let preview_cfg = display_state.preview_request();
                let quantities = cached_preview_quantities_for(&display_state);
                if quantities.is_empty() {
                    None
                } else {
                    Some(self.snapshot_vector_fields(&quantities, &preview_cfg)?)
                }
            } else {
                None
            };
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let remaining_s = stage_end_s - self.total_time;
            let dt_step = native_interactive_fem_dt(
                self.total_time,
                dt.min(remaining_s),
                plan.fixed_timestep,
                time_events,
                &physical_events,
                event_bounds,
                terminal_rk45_s,
            )?;
            let bounded_endpoint = is_short_physical_rk45_endpoint(
                plan.integrator,
                plan.adaptive_timestep.as_ref(),
                plan.relaxation.is_none(),
                remaining_s,
                dt_step,
            );
            let Some(total_stats) = self
                .backend
                .step_interruptible_with_terminal_bound(dt_step, interrupt_requested, bounded_endpoint)?
            else {
                continue;
            };
            self.total_steps = total_stats.step;
            if let Some(next) = crate::time_events::native_fem_next_dt(
                self.total_time, dt.min(remaining_s), dt_step, &total_stats,
                time_events, &physical_events, resume_bounds,
            ) {
                dt = next;
            }
            self.total_time = total_stats.time;

            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let cached_display_due = cached_display_refresh_due(
                last_cached_preview_revision,
                &display_state,
                local_stats.step,
                field_every_n,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.snapshot_preview(&preview_cfg)?)
            } else {
                None
            };
            let cached_preview_fields = if cached_display_due {
                let preview_cfg = display_state.preview_request();
                let quantities = cached_preview_quantities_for(&display_state);
                if quantities.is_empty() {
                    None
                } else {
                    Some(self.snapshot_vector_fields(&quantities, &preview_cfg)?)
                }
            } else {
                None
            };
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            if cached_display_due {
                last_cached_preview_revision = Some(display_state.revision);
            }
            steps.push(local_stats.clone());
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        if paused { self.paused_timestep.pause(dt); }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: Some(current_local_stats.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );

        Ok(RunResult {
            status,
            steps,
            final_magnetization: self.backend.copy_m(self.node_count)?,
            completion: Some(completion),
        })
    }

    fn execute_with_live_preview_streaming(
        &mut self,
        plan: &FemPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        field_every_n: u64,
        artifact_writer: Option<ArtifactPipelineSender>,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        if !normalize_fem_runtime_context_signature(&self.plan_signature).eq(
            &normalize_fem_runtime_context_signature(&self.effective_plan(plan)),
        ) {
            return Err(RunError {
                message:
                    "interactive FEM GPU runtime context mismatch; caller must rebuild runtime before executing"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "interactive runtime until_seconds must be positive".to_string(),
            });
        }

        let initial_magnetization = self.backend.copy_m(self.node_count)?;
        let mut artifacts = if let Some(writer) = artifact_writer {
            ArtifactRecorder::streaming(self.provenance.clone(), writer)
        } else {
            ArtifactRecorder::in_memory(self.provenance.clone())
        };
        let mut scalar_schedules = collect_scalar_schedules(outputs)?;
        let mut field_schedules = collect_field_schedules(outputs)?;
        let mut steps: Vec<StepStats> = Vec::new();
        self.paused_timestep.restore_output_schedules(&mut scalar_schedules, &mut field_schedules)?;
        let default_scalar_trace = scalar_schedules.is_empty();
        let base_step = self.total_steps;
        let base_time = self.total_time;
        let stage_end_s = base_time + until_seconds;
        if !stage_end_s.is_finite() || stage_end_s <= base_time {
            return Err(RunError {
                message: "interactive stage end must be finite and after its start".to_string(),
            });
        }
        let waveform_origin_time_s = self.paused_timestep
            .waveform_origin(base_time, plan.time_stage.waveform_origin_time_s);
        let split_waveform_clock = waveform_origin_time_s != base_time;
        if split_waveform_clock && !self.paused_timestep.armed {
            self.backend
                .begin_stage_with_waveform_origin(base_time, waveform_origin_time_s)?;
            self.backend.snapshot_step_stats(self.node_count)?;
        }
        let output_origin = self.paused_timestep.stage_origin(base_time);
        let output_clock = match FieldScheduleClock::for_fem(plan, stage_end_s) {
            FieldScheduleClock::Fem { .. } => {
                // Subtracting and adding the segment start can move an accepted time by one ULP.
                artifacts.start_field_schedule(
                    0.0,
                    FieldScheduleClock::Fem { origin: output_origin, offset: base_time, end: stage_end_s, resumed_at: None },
                )?;
                FieldScheduleClock::Fem { origin: output_origin, offset: 0.0, end: stage_end_s, resumed_at: None }
            }
            _ => FieldScheduleClock::Solver,
        };
        let absolute_outputs = matches!(output_clock, FieldScheduleClock::Fem { .. });
        if self.paused_timestep.armed {
            let mut stats = self.backend.snapshot_step_stats(self.node_count)?;
            stats.step = 0;
            stats.time = 0.0;
            record_due_native_fem_runtime_outputs(
                &self.backend, self.node_count, &stats, output_clock,
                if absolute_outputs { base_time } else { 0.0 },
                &mut scalar_schedules, &mut field_schedules, &mut steps, &mut artifacts,
            )?;
        } else {
            capture_initial_native_fem_runtime_fields(
                &self.backend, self.node_count, output_clock, &mut field_schedules, &mut artifacts,
            )?;
        }

        if !split_waveform_clock && !self.paused_timestep.armed {
            self.backend.begin_stage(base_time)?;
        }
        let output_periods = scalar_schedules
            .iter()
            .chain(field_schedules.iter())
            .map(|schedule| schedule.every_seconds);
        let physical_events = native_interactive_physical_events(
            &plan.field_drives,
            &plan.solved_antenna_drive_bases,
            base_time,
            waveform_origin_time_s,
            stage_end_s,
        );
        let time_events = if absolute_outputs {
            interactive_fem_time_events(
                &physical_events, base_time, until_seconds, output_periods, output_origin,
            )
        } else {
            interactive_time_event_schedule_from_origin(
                &plan.field_drives,
                &plan.solved_antenna_drive_bases,
                base_time,
                waveform_origin_time_s,
                until_seconds,
                None,
                None,
                output_periods,
                output_origin,
            )
        };
        let stage_end_s = if absolute_outputs {
            crate::time_events::native_fem_event_end(base_time, stage_end_s, &physical_events)
        } else {
            stage_end_s
        };
        let resume_bounds = crate::time_events::native_fem_output_resume_bounds(plan);
        let event_bounds = interactive_fem_event_bounds(plan, output_clock);
        let terminal_rk45_s = (plan.integrator == Some(fullmag_ir::IntegratorChoice::Rk45))
            .then_some(stage_end_s);
        reject_non_llg_interactive_relaxation(
            plan.relaxation.as_ref(),
            "interactive FEM GPU runtime",
        )?;
        let initial_dt = crate::resolve_timestep_policy(
            plan.integrator,
            plan.fixed_timestep,
            plan.adaptive_timestep.as_ref(),
            self.timestep_lane(),
        )?
        .initial_dt();
        let mut dt = self.paused_timestep.begin(initial_dt, base_time);
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut checkpoint = crate::interactive::CheckpointContext {
            display_selection,
            interrupt_requested,
            last_preview_revision: None,
        };
        let mut cancelled = false;
        let mut paused = false;
        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let mut latest_local_stats: Option<StepStats> = None;
        let mut current_local_stats = self.backend.snapshot_step_stats(self.node_count)?;
        current_local_stats.step -= base_step;
        current_local_stats.time -= base_time;

        while self.total_time < stage_end_s
            && !((plan.fixed_timestep.is_some() || (event_bounds.is_some() && terminal_rk45_s.is_none()))
                && crate::time_events::at_fem_stage_end(base_time, self.total_time, stage_end_s))
        {
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                current_local_stats.step,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.snapshot_preview(&preview_cfg)?)
            } else {
                None
            };
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: current_local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields: None,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: preview_due && display_is_global_scalar(&display_state),
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            match action {
                StepAction::Stop => {
                    cancelled = true;
                    break;
                }
                StepAction::Pause => {
                    paused = true;
                    break;
                }
                _ => {}
            }

            let remaining_s = stage_end_s - self.total_time;
            let dt_step = native_interactive_fem_dt(
                self.total_time,
                dt.min(remaining_s),
                plan.fixed_timestep,
                &time_events,
                &physical_events,
                event_bounds,
                terminal_rk45_s,
            )?;
            let bounded_endpoint = is_short_physical_rk45_endpoint(
                plan.integrator,
                plan.adaptive_timestep.as_ref(),
                plan.relaxation.is_none(),
                remaining_s,
                dt_step,
            );
            let Some(total_stats) = self
                .backend
                .step_interruptible_with_terminal_bound(dt_step, interrupt_requested, bounded_endpoint)?
            else {
                continue;
            };
            artifacts.observe_physics_execution();
            self.total_steps = total_stats.step;
            if let Some(next) = crate::time_events::native_fem_next_dt(
                self.total_time, dt.min(remaining_s), dt_step, &total_stats,
                &time_events, &physical_events, resume_bounds,
            ) {
                dt = next;
            }
            self.total_time = total_stats.time;

            let mut local_stats = total_stats.clone();
            local_stats.step -= base_step;
            local_stats.time -= base_time;
            current_local_stats = local_stats.clone();
            latest_local_stats = Some(local_stats.clone());
            let display_state = (checkpoint.display_selection)();
            let preview_due = display_refresh_due(
                checkpoint.last_preview_revision,
                &display_state,
                local_stats.step,
            );
            let preview_field = if preview_due && !display_is_global_scalar(&display_state) {
                let preview_cfg = display_state.preview_request();
                Some(self.snapshot_preview(&preview_cfg)?)
            } else {
                None
            };
            let scalar_row_due = local_stats.step <= 1
                || local_stats.step % field_every_n.max(1) == 0
                || (preview_due && display_is_global_scalar(&display_state));
            let action = on_step(StepUpdate {
                coupled_checkpoint: None,
                stats: local_stats.clone(),
                grid: [0, 0, 0],
                fem_mesh_generation_id: self.mesh.generation_id.clone(),
                magnetization: None,
                preview_field,
                cached_preview_fields: None,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due,
                terminal_field_snapshot: false,
                finished: false,
                magnetization_carrier: None,
            });
            if preview_due {
                checkpoint.mark_display_refreshed(display_state.revision);
            }
            // The accepted boundary belongs to this segment even when its
            // callback requests a pause. Commit due outputs before saving cursors.
            if matches!(action, StepAction::Stop) {
                cancelled = true;
                break;
            }
            record_due_native_fem_runtime_outputs(
                &self.backend,
                self.node_count,
                &local_stats,
                output_clock,
                if absolute_outputs { total_stats.time } else { local_stats.time },
                &mut scalar_schedules,
                &mut field_schedules,
                &mut steps,
                &mut artifacts,
            )?;
            if matches!(action, StepAction::Pause) {
                paused = true;
                break;
            }

            let energy_plateau_range = energy_plateau.record(total_stats.e_total);
            let stop_for_relaxation = plan.relaxation.as_ref().is_some_and(|control| {
                local_stats.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &total_stats,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        plan.material.damping,
                        pure_damping_relax,
                    )
            });
            if stop_for_relaxation {
                break;
            }
        }

        record_final_native_fem_runtime_outputs(
            &self.backend,
            self.node_count,
            latest_local_stats,
            default_scalar_trace,
            absolute_outputs.then_some(self.total_time),
            &field_schedules,
            &mut steps,
            &mut artifacts,
        )?;

        let final_magnetization = self.backend.copy_m(self.node_count)?;
        let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
        if paused {
            let elapsed = if absolute_outputs { 0.0 } else { self.total_time - base_time };
            self.paused_timestep.save_output_schedules(elapsed, &scalar_schedules, &field_schedules);
            self.paused_timestep.pause(dt);
        }
        let status = if paused {
            RunStatus::Paused
        } else if cancelled {
            RunStatus::Cancelled
        } else {
            RunStatus::Completed
        };
        let completion = crate::relaxation::resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            crate::relaxation::RelaxationCompletionMetrics {
                max_torque_apm: None,
                torque_confirmed: false,
                accepted_energy_plateau_range_j: energy_plateau.range(),
                steps: current_local_stats.step,
                relaxation_time_s: Some(current_local_stats.time),
                numerical_stagnation: false,
            },
        );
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
            auxiliary_artifacts: vec![],
            provenance,
        })
    }
}

fn normalize_plan_signature(plan: &FdmPlanIR) -> FdmPlanIR {
    let mut normalized = plan.clone();
    normalized.initial_magnetization.clear();
    normalized
}

fn normalize_runtime_context_signature(plan: &FdmPlanIR) -> FdmPlanIR {
    let mut normalized = normalize_plan_signature(plan);
    normalized.integrator = None;
    normalized.fixed_timestep = None;
    normalized.adaptive_timestep = None;
    normalized.field_refresh = None;
    normalized.relaxation = None;
    normalized.time_stage = Default::default();
    normalized
}

fn normalize_cpu_runtime_context_signature(plan: &FdmPlanIR) -> FdmPlanIR {
    let mut normalized = normalize_runtime_context_signature(plan);
    normalized.frozen_spins = None;
    normalized
}

fn normalize_fem_plan_signature(plan: &FemPlanIR) -> FemPlanIR {
    let mut normalized = plan.clone();
    normalized.initial_magnetization.clear();
    normalized
}

fn normalize_fem_runtime_context_signature(plan: &FemPlanIR) -> FemPlanIR {
    let mut normalized = normalize_fem_plan_signature(plan);
    normalized.integrator = None;
    normalized.fixed_timestep = None;
    normalized.adaptive_timestep = None;
    // An empty policy means the same as no policy.
    normalized.field_refresh = normalized
        .field_refresh
        .filter(|policy| policy.demag_interval_s.is_some());
    normalized.relaxation = None;
    normalized.time_stage = Default::default();
    normalized
}

fn fem_plan_for_cpu_native(plan: &FemPlanIR) -> FemPlanIR {
    let mut native = plan.clone();
    if native.mfem_device_string.is_none() {
        native.mfem_device_string = Some("cpu".to_string());
    }
    native
}

#[cfg(feature = "fem-gpu")]
fn fem_plan_for_native_gpu(plan: &FemPlanIR) -> FemPlanIR {
    let mut native = plan.clone();
    if native.mfem_device_string.is_none() {
        let mfem_device = std::env::var("FULLMAG_FEM_MFEM_DEVICE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| crate::native_fem::native_fem_mfem_device_string_requests_gpu(value))
            .unwrap_or_else(|| "cuda".to_string());
        native.mfem_device_string = Some(mfem_device);
    }
    native
}

fn record_due_cpu_outputs(
    observables: &StateObservables,
    adaptive: Option<(&IntegratorBuffers, &FdmPlanIR)>,
    step: u64,
    time: f64,
    solver_dt: f64,
    wall_time_ns: u64,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let scalar_due = scalar_schedules
        .iter()
        .any(|schedule| is_due(time, schedule.next_time));
    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| is_due(time, schedule.next_time))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

    if !scalar_due && due_field_names.is_empty() {
        return Ok(());
    }

    if scalar_due {
        let mut stats = make_step_stats(step, time, solver_dt, wall_time_ns, observables);
        if let Some((buffers, plan)) = adaptive {
            cpu_reference::apply_cpu_adaptive_attempt_telemetry(&mut stats, buffers, plan);
        }
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
        advance_due_schedules(scalar_schedules, time);
    }

    if !due_field_names.is_empty() {
        for name in due_field_names {
            artifacts.record_field_snapshot(FieldSnapshot {
                name: name.clone(),
                step,
                time,
                solver_dt,
                component_count: 3,
                component_order: "xyz".into(),
                location: "sample".into(),
                scope: "full".into(),
                revision: step.saturating_add(1),
                values: FieldSnapshot::flatten_vec3(select_output_field_values_from_observables(
                    observables,
                    &name,
                )?),
            })?;
        }
        advance_due_schedules(field_schedules, time);
    }

    Ok(())
}

fn record_final_cpu_outputs(
    observables: &StateObservables,
    adaptive: Option<(&IntegratorBuffers, &FdmPlanIR)>,
    step: u64,
    time: f64,
    solver_dt: f64,
    default_scalar_trace: bool,
    field_schedules: &[OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let need_scalar = default_scalar_trace
        || steps
            .last()
            .map(|stats| !same_time(stats.time, time))
            .unwrap_or(true);

    let missing_field_names = field_schedules
        .iter()
        .filter(|schedule| {
            schedule
                .last_sampled_time
                .map(|sampled| !same_time(sampled, time))
                .unwrap_or(true)
        })
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

    if !need_scalar && missing_field_names.is_empty() {
        return Ok(());
    }

    if need_scalar {
        let mut stats = make_step_stats(step, time, solver_dt, 0, observables);
        if let Some((buffers, plan)) = adaptive {
            cpu_reference::apply_cpu_adaptive_attempt_telemetry(&mut stats, buffers, plan);
        }
        artifacts.record_scalar(&stats)?;
        steps.push(stats);
    }

    for name in missing_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step,
            time,
            solver_dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: step.saturating_add(1),
            values: FieldSnapshot::flatten_vec3(select_output_field_values_from_observables(
                observables,
                &name,
            )?),
        })?;
    }

    Ok(())
}

fn select_output_field_values_from_observables(
    observables: &StateObservables,
    name: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    if let Some(dot_pos) = name.find('.') {
        let base = &name[..dot_pos];
        let component = &name[dot_pos + 1..];
        let full = select_output_base_field_from_observables(observables, base)?;
        let idx = match component {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            other => {
                return Err(RunError {
                    message: format!(
                        "unsupported interactive output snapshot component '{}' in '{}'",
                        other, name
                    ),
                });
            }
        };
        return Ok(full.iter().map(|value| [value[idx], 0.0, 0.0]).collect());
    }
    select_output_base_field_from_observables(observables, name)
}

fn select_output_base_field_from_observables(
    observables: &StateObservables,
    name: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    Ok(match name {
        "m" => observables.magnetization.clone(),
        "H_ex" => observables.exchange_field.clone(),
        "H_demag" => observables.demag_field.clone(),
        "H_ant" => observables.antenna_field.clone(),
        "H_ext" => observables.external_field.clone(),
        "H_eff" => observables.effective_field.clone(),
        "torque" => observables.torque_field.clone(),
        other => {
            return Err(RunError {
                message: format!("unsupported interactive output field snapshot '{}'", other),
            });
        }
    })
}

#[cfg(feature = "fem-gpu")]
fn capture_initial_native_fem_runtime_fields(
    backend: &NativeFemBackend,
    node_count: usize,
    clock: FieldScheduleClock,
    field_schedules: &mut [OutputSchedule],
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let start = match clock {
        FieldScheduleClock::Fem { origin, .. } => origin,
        _ => 0.0,
    };
    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| clock.output_due(schedule, start))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

    for name in due_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step: 0,
            time: 0.0,
            solver_dt: 0.0,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (0 as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(copy_native_fem_field_values(
                backend, node_count, &name,
            )?),
        })?;
    }
    clock.advance_outputs(field_schedules, start);
    Ok(())
}

#[cfg(feature = "fem-gpu")]
fn record_due_native_fem_runtime_outputs(
    backend: &NativeFemBackend,
    node_count: usize,
    stats: &StepStats,
    clock: FieldScheduleClock,
    sample_time: f64,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let scalar_due = scalar_schedules
        .iter()
        .any(|schedule| clock.output_due(schedule, sample_time));
    if scalar_due {
        artifacts.record_scalar(stats)?;
        steps.push(stats.clone());
        clock.advance_outputs(scalar_schedules, sample_time);
    }

    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| clock.output_due(schedule, sample_time))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();
    for name in due_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step: stats.step,
            time: stats.time,
            solver_dt: stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(copy_native_fem_field_values(
                backend, node_count, &name,
            )?),
        })?;
    }
    clock.advance_outputs(field_schedules, sample_time);
    Ok(())
}

#[cfg(feature = "fem-gpu")]
fn record_final_native_fem_runtime_outputs(
    backend: &NativeFemBackend,
    node_count: usize,
    latest_stats: Option<StepStats>,
    default_scalar_trace: bool,
    absolute_time: Option<f64>,
    field_schedules: &[OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let Some(latest_stats) = latest_stats else {
        return Ok(());
    };

    let need_scalar = default_scalar_trace || steps.last().is_none_or(|stats| {
        if absolute_time.is_some() {
            stats.step != latest_stats.step
        } else {
            !same_time(stats.time, latest_stats.time)
        }
    });
    if need_scalar {
        artifacts.record_scalar(&latest_stats)?;
        steps.push(latest_stats.clone());
    }

    let missing_field_names = field_schedules
        .iter()
        .filter(|schedule| {
            schedule
                .last_sampled_time
                .map(|sampled| match absolute_time {
                    Some(time) => !crate::time_events::same_physical_time(sampled, time),
                    None => !same_time(sampled, latest_stats.time),
                })
                .unwrap_or(true)
        })
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

    for name in &missing_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step: latest_stats.step,
            time: latest_stats.time,
            solver_dt: latest_stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (latest_stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(copy_native_fem_field_values(
                backend, node_count, name,
            )?),
        })?;
    }
    Ok(())
}

#[cfg(feature = "fem-gpu")]
fn copy_native_fem_field_values(
    backend: &NativeFemBackend,
    node_count: usize,
    name: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    if let Some(dot_pos) = name.find('.') {
        let base = &name[..dot_pos];
        let component = &name[dot_pos + 1..];
        let full = copy_native_fem_base_field_values(backend, node_count, base)?;
        let idx = match component {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            other => {
                return Err(RunError {
                    message: format!(
                        "unsupported interactive FEM snapshot component '{}' in '{}'",
                        other, name
                    ),
                });
            }
        };
        return Ok(full.iter().map(|value| [value[idx], 0.0, 0.0]).collect());
    }

    copy_native_fem_base_field_values(backend, node_count, name)
}

#[cfg(feature = "fem-gpu")]
fn copy_native_fem_base_field_values(
    backend: &NativeFemBackend,
    node_count: usize,
    name: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    match name {
        "m" => backend.copy_m(node_count),
        "H_ex" => backend.copy_h_ex(node_count),
        "H_demag" => backend.copy_h_demag(node_count),
        "H_ext" => backend.copy_h_ext(node_count),
        "H_eff" => backend.copy_h_eff(node_count),
        "torque" => backend.copy_torque(node_count),
        other => Err(RunError {
            message: format!(
                "unsupported interactive FEM output field snapshot '{}'",
                other
            ),
        }),
    }
}

#[cfg(feature = "cuda")]
fn capture_initial_cuda_runtime_fields(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    time_seconds: f64,
    field_schedules: &mut [OutputSchedule],
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| is_due(0.0, schedule.next_time))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

    for name in due_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step: 0,
            time: 0.0,
            solver_dt: 0.0,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (0 as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(copy_cuda_field_values(
                backend,
                plan,
                cell_count,
                time_seconds,
                &name,
            )?),
        })?;
    }
    advance_due_schedules(field_schedules, 0.0);
    Ok(())
}

#[cfg(feature = "cuda")]
fn record_due_cuda_runtime_outputs(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    stats: &StepStats,
    time_seconds: f64,
    scalar_schedules: &mut [OutputSchedule],
    field_schedules: &mut [OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let scalar_due = scalar_schedules
        .iter()
        .any(|schedule| is_due(stats.time, schedule.next_time));
    if scalar_due {
        let mut sampled_stats = stats.clone();
        backend.apply_average_m_to_step_stats(&mut sampled_stats)?;
        artifacts.record_scalar(&sampled_stats)?;
        steps.push(sampled_stats);
        advance_due_schedules(scalar_schedules, stats.time);
    }

    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| is_due(stats.time, schedule.next_time))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();
    for name in due_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step: stats.step,
            time: stats.time,
            solver_dt: stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(copy_cuda_field_values(
                backend,
                plan,
                cell_count,
                time_seconds,
                &name,
            )?),
        })?;
    }
    advance_due_schedules(field_schedules, stats.time);
    Ok(())
}

#[cfg(feature = "cuda")]
fn record_final_cuda_runtime_outputs(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    latest_stats: Option<StepStats>,
    time_seconds: f64,
    default_scalar_trace: bool,
    scalar_schedules: &[OutputSchedule],
    field_schedules: &[OutputSchedule],
    steps: &mut Vec<StepStats>,
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    let Some(latest_stats) = latest_stats else {
        return Ok(());
    };

    let need_scalar = default_scalar_trace
        || steps
            .last()
            .map(|stats| !same_time(stats.time, latest_stats.time))
            .unwrap_or(true);
    if need_scalar {
        let mut final_stats = latest_stats.clone();
        backend.apply_average_m_to_step_stats(&mut final_stats)?;
        artifacts.record_scalar(&final_stats)?;
        steps.push(final_stats);
    }

    let missing_field_names = field_schedules
        .iter()
        .filter(|schedule| {
            schedule
                .last_sampled_time
                .map(|sampled| !same_time(sampled, latest_stats.time))
                .unwrap_or(true)
        })
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

    for name in &missing_field_names {
        artifacts.record_field_snapshot(FieldSnapshot {
            name: name.clone(),
            step: latest_stats.step,
            time: latest_stats.time,
            solver_dt: latest_stats.dt,
            component_count: 3,
            component_order: "xyz".into(),
            location: "sample".into(),
            scope: "full".into(),
            revision: (latest_stats.step as u64).saturating_add(1),
            values: FieldSnapshot::flatten_vec3(copy_cuda_field_values(
                backend,
                plan,
                cell_count,
                time_seconds,
                name,
            )?),
        })?;
    }
    let _ = scalar_schedules;
    Ok(())
}

#[cfg(feature = "cuda")]
fn copy_cuda_field_values(
    backend: &NativeFdmBackend,
    plan: &FdmPlanIR,
    cell_count: usize,
    time_seconds: f64,
    name: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    if let Some(dot_pos) = name.find('.') {
        let base = &name[..dot_pos];
        let component = &name[dot_pos + 1..];
        let full =
            copy_cuda_field_snapshot_with_plan(backend, plan, base, cell_count, time_seconds)?;
        let idx = match component {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            other => {
                return Err(RunError {
                    message: format!(
                        "unsupported interactive CUDA snapshot component '{}' in '{}'",
                        other, name
                    ),
                });
            }
        };
        return Ok(full.iter().map(|value| [value[idx], 0.0, 0.0]).collect());
    }

    copy_cuda_field_snapshot_with_plan(backend, plan, name, cell_count, time_seconds)
}

fn cpu_stage_timestep_policy(
    plan: &FdmPlanIR,
) -> Result<Option<crate::types::TimestepPolicyProvenance>, RunError> {
    if crate::relaxation::direct_minimizer::direct_minimizer_control(plan.relaxation.as_ref()).is_some() {
        return Ok(None);
    }
    crate::resolve_timestep_policy(
        plan.integrator,
        plan.fixed_timestep,
        plan.adaptive_timestep.as_ref(),
        crate::types::TimestepExecutionLane::fdm_cpu(),
    ).map(Some)
}

fn cpu_execution_provenance(plan: &FdmPlanIR) -> Result<ExecutionProvenance, RunError> {
    let fdm_fft_execution =
        cpu_reference::resolve_cpu_fft_execution_for_demag(plan.enable_demag, plan.fft.as_ref())?;
    let fft_backend = fdm_fft_execution
        .as_ref()
        .map(|execution| execution.executed_backend.clone());
    let timestep_policy = cpu_stage_timestep_policy(plan)?;

    Ok(ExecutionProvenance {
        charge_transport: None,
        transport_modules: Vec::new(),
        fdm_gpu_transport_telemetry: None,
        fdm_cpu_state_layout: None,
        fdm_gpu_execution_receipt: None,
        fdm_gpu_step_transaction_telemetry: None,
        fdm_gpu_observation_policy: None,
        fdm_gpu_endpoint_cache_telemetry: None,
        cpu_fixed_coupling: None,
        fdm_cpu_step_transaction_telemetry: None,
        fdm_cpu_evaluation_telemetry: None,
        fdm_fft_execution,
        fem_gpu_execution_receipt: None,
        fem_gpu_minimizer_execution_receipt: None,
        fem_mech_submesh_node_indices: None,
        fem_mechanics_v21_telemetry: None,
        fem_mechanics_v22_telemetry: None,
        piezoelectric_telemetry: None,
        executed_physics_kinds: if timestep_policy.is_some()
            && (plan.zhang_li_formula_version.is_some()
                || plan.slonczewski_formula_version.is_some()
                || plan.sot_formula_version.is_some())
        {
            vec!["spin_torque".to_string()]
        } else {
            Vec::new()
        },
        executed_physics_module_ids: Vec::new(),
        execution_engine: "cpu_reference".to_string(),
        precision: "double".to_string(),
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
        lossy_fallback_used: false,
        resolved_fallback: None,
        fem_eigen_execution_resolution: None,
        fem_eigen_native_execution_attestation: None,
        fem_crossover_decision: None,
        ignored_terms: Vec::new(),
        random_seed: None,
        requested_integrator: None,
        resolved_integrator: plan
            .integrator
            .map(crate::integrator_choice_name)
            .map(str::to_string),
        requested_energy_minimizer: None,
        resolved_energy_minimizer: None,
        energy_minimizer_realization: None,
        fem_direct_minimizer_policy: None,
        requested_demag_realization: None,
        resolved_demag_realization: None,
        timestep_policy,
        fdm_multilayer_transfer_telemetry: None,
        fdm_multilayer_stage_telemetry: None,
        dt_policy: None,
        llg_mode: None,
        mfem_device: None,
        mfem_version: None,
        hypre_version: None,
        demag_refresh_interval_s: None,
        fem_assembly_mode: None,
        fem_execution_mode: None,
        fem_gpu_qualification_status: None,
        fem_exchange_operator_mode: None,
        fem_data_residency: None,
        uses_cuda_kernels: None,
        uses_gpu_poisson: None,
        fem_demag_operator_mode: None,
        hypre_execution_policy: None,
        demag_residency: None,
        hot_loop_host_sync_count: None,
        hot_loop_exchange_h2d_bytes: None,
        hot_loop_exchange_d2h_bytes: None,
        hot_loop_exchange_host_sync_count: None,
        hot_loop_compute_h2d_bytes: None,
        hot_loop_compute_d2h_bytes: None,
        hot_loop_compute_host_sync_count: None,
        hot_loop_control_scalar_d2h_bytes: None,
        hot_loop_control_scalar_host_sync_count: None,
        fem_gpu_state_allocated: None,
        fem_gpu_state_node_count: None,
        fem_gpu_state_dof_len: None,
        fem_gpu_state_stage_count: None,
        fem_gpu_state_device_bytes: None,
        fem_gpu_state_reduction_workspace_bytes: None,
        fem_gpu_rk_exchange_only_enabled: None,
        fem_gpu_rk_stage_count: None,
        fem_gpu_rk_uses_cuda_kernels: None,
        fem_gpu_rk_allows_exchange_host_sync: None,
        fem_gpu_rk_stage_exchange_device_resident: None,
        fem_gpu_rk_block_reason: None,
        requested_cpu_threads: None,
        resolved_cpu_threads: None,
        requested_fem_omp_threads: None,
        effective_fem_omp_threads: None,
        fem_poisson_demag: None,
        fem_bem_demag: None,
        resolved_realization: None,
        resolved_linear_solver: None,
        fdm_cpu_native_hpc: None,
        gpu_selection: None,
        hysteresis_supervisor: None,
    })
}

#[cfg(feature = "cuda")]
fn cuda_execution_provenance(
    plan: &FdmPlanIR,
    device_info: &crate::fdm::gpu::cuda::native::DeviceInfo,
    backend: &NativeFdmBackend,
) -> Result<ExecutionProvenance, RunError> {
    let fdm_fft_execution = backend.fft_execution_provenance(plan)?;
    let timestep_policy =
        if crate::fem::relax::algorithm::native_step_control(plan.relaxation.as_ref()).is_some() {
            None
        } else {
            Some(crate::resolve_timestep_policy(
                plan.integrator,
                plan.fixed_timestep,
                plan.adaptive_timestep.as_ref(),
                crate::types::TimestepExecutionLane::fdm_cuda(plan.precision),
            )?)
        };
    Ok(ExecutionProvenance {
        charge_transport: None,
        transport_modules: Vec::new(),
        fdm_gpu_transport_telemetry: None,
        fdm_cpu_state_layout: None,
        fem_gpu_execution_receipt: None,
        fem_gpu_minimizer_execution_receipt: None,
        fem_mech_submesh_node_indices: None,
        fem_mechanics_v21_telemetry: None,
        fem_mechanics_v22_telemetry: None,
        piezoelectric_telemetry: None,
        fdm_gpu_execution_receipt: None,
        fdm_gpu_step_transaction_telemetry: None,
        fdm_gpu_observation_policy: None,
        fdm_gpu_endpoint_cache_telemetry: None,
        cpu_fixed_coupling: None,
        fem_eigen_execution_resolution: None,
        fem_eigen_native_execution_attestation: None,
        fdm_cpu_step_transaction_telemetry: None,
        fdm_cpu_evaluation_telemetry: None,
        fdm_fft_execution,
        executed_physics_kinds: if timestep_policy.is_some()
            && (plan.zhang_li_formula_version.is_some()
                || plan.slonczewski_formula_version.is_some()
                || plan.sot_formula_version.is_some())
        {
            vec!["spin_torque".to_string()]
        } else {
            Vec::new()
        },
        executed_physics_module_ids: Vec::new(),
        execution_engine: "cuda_fdm".to_string(),
        precision: match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => "single".to_string(),
            fullmag_ir::ExecutionPrecision::Double => "double".to_string(),
        },
        demag_operator_kind: crate::fdm::gpu::cuda::native::single_grid_demag_operator_kind(
            plan,
        )?,
        fft_backend: if plan.enable_demag {
            Some("cuFFT".to_string())
        } else {
            None
        },
        device_name: Some(device_info.name.clone()),
        compute_capability: Some(device_info.compute_capability.clone()),
        cuda_driver_version: Some(device_info.driver_version),
        cuda_runtime_version: Some(device_info.runtime_version),
        lossy_fallback_used: false,
        resolved_fallback: None,
        fem_crossover_decision: None,
        ignored_terms: Vec::new(),
        random_seed: None,
        requested_integrator: None,
        resolved_integrator: plan
            .integrator
            .map(crate::integrator_choice_name)
            .map(str::to_string),
        requested_energy_minimizer: None,
        resolved_energy_minimizer: None,
        energy_minimizer_realization: None,
        fem_direct_minimizer_policy: None,
        requested_demag_realization: None,
        resolved_demag_realization: None,
        timestep_policy,
        fdm_multilayer_transfer_telemetry: None,
        fdm_multilayer_stage_telemetry: None,
        dt_policy: None,
        llg_mode: Some(
            if llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()) {
                "pure_damping"
            } else {
                "precessional"
            }
            .to_string(),
        ),
        mfem_device: None,
        mfem_version: None,
        hypre_version: None,
        demag_refresh_interval_s: None,
        fem_assembly_mode: None,
        fem_execution_mode: None,
        fem_gpu_qualification_status: None,
        fem_exchange_operator_mode: None,
        fem_data_residency: None,
        uses_cuda_kernels: None,
        uses_gpu_poisson: None,
        fem_demag_operator_mode: None,
        hypre_execution_policy: None,
        demag_residency: None,
        hot_loop_host_sync_count: None,
        hot_loop_exchange_h2d_bytes: None,
        hot_loop_exchange_d2h_bytes: None,
        hot_loop_exchange_host_sync_count: None,
        hot_loop_compute_h2d_bytes: None,
        hot_loop_compute_d2h_bytes: None,
        hot_loop_compute_host_sync_count: None,
        hot_loop_control_scalar_d2h_bytes: None,
        hot_loop_control_scalar_host_sync_count: None,
        fem_gpu_state_allocated: None,
        fem_gpu_state_node_count: None,
        fem_gpu_state_dof_len: None,
        fem_gpu_state_stage_count: None,
        fem_gpu_state_device_bytes: None,
        fem_gpu_state_reduction_workspace_bytes: None,
        fem_gpu_rk_exchange_only_enabled: None,
        fem_gpu_rk_stage_count: None,
        fem_gpu_rk_uses_cuda_kernels: None,
        fem_gpu_rk_allows_exchange_host_sync: None,
        fem_gpu_rk_stage_exchange_device_resident: None,
        fem_gpu_rk_block_reason: None,
        requested_cpu_threads: None,
        resolved_cpu_threads: None,
        requested_fem_omp_threads: None,
        effective_fem_omp_threads: None,
        fem_poisson_demag: None,
        fem_bem_demag: None,
        resolved_realization: None,
        resolved_linear_solver: None,
        fdm_cpu_native_hpc: None,
        gpu_selection: None,
        hysteresis_supervisor: None,
    })
}

#[cfg(feature = "fem-gpu")]
fn fem_gpu_execution_provenance(
    plan: &FemPlanIR,
    device_info: &FemDeviceInfo,
) -> Result<ExecutionProvenance, RunError> {
    let timestep_policy =
        if crate::fem::relax::algorithm::native_step_control(plan.relaxation.as_ref()).is_some() {
            None
        } else {
            Some(crate::resolve_timestep_policy(
                plan.integrator,
                plan.fixed_timestep,
                plan.adaptive_timestep.as_ref(),
                if plan.mfem_device_string.as_deref() == Some("cpu") {
                    crate::types::TimestepExecutionLane::fem_cpu(plan.precision)
                } else {
                    crate::types::TimestepExecutionLane::fem_gpu(plan.precision)
                },
            )?)
        };
    let execution_engine = native_fem_backend_id(plan).provenance_name();
    let resolved_demag_realization = resolved_native_fem_demag(plan);
    let mut provenance = ExecutionProvenance {
        charge_transport: None,
        transport_modules: Vec::new(),
        fdm_gpu_transport_telemetry: None,
        fdm_cpu_state_layout: None,
        fdm_gpu_execution_receipt: None,
        fdm_gpu_step_transaction_telemetry: None,
        fdm_gpu_observation_policy: None,
        fdm_gpu_endpoint_cache_telemetry: None,
        cpu_fixed_coupling: None,
        fdm_cpu_step_transaction_telemetry: None,
        fdm_cpu_evaluation_telemetry: None,
        fdm_fft_execution: None,
        fem_gpu_execution_receipt: None,
        fem_gpu_minimizer_execution_receipt: None,
        fem_mech_submesh_node_indices: None,
        fem_mechanics_v21_telemetry: None,
        fem_mechanics_v22_telemetry: None,
        piezoelectric_telemetry: None,
        fem_eigen_execution_resolution: None,
        fem_eigen_native_execution_attestation: None,
        executed_physics_kinds: if timestep_policy.is_some() && plan.spin_torque_contract.is_some()
        {
            vec!["spin_torque".to_string()]
        } else {
            Vec::new()
        },
        executed_physics_module_ids: Vec::new(),
        execution_engine: execution_engine.to_string(),
        precision: match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => "single".to_string(),
            fullmag_ir::ExecutionPrecision::Double => "double".to_string(),
        },
        demag_operator_kind: resolved_demag_realization
            .map(|realization| realization.provenance_name().to_string()),
        fft_backend: None,
        device_name: Some(device_info.name.clone()),
        compute_capability: Some(device_info.compute_capability.clone()),
        cuda_driver_version: Some(device_info.driver_version),
        cuda_runtime_version: Some(device_info.runtime_version),
        lossy_fallback_used: false,
        resolved_fallback: None,
        fem_crossover_decision: None,
        ignored_terms: Vec::new(),
        random_seed: None,
        requested_integrator: plan.integrator.map(|integrator| format!("{integrator:?}")),
        resolved_integrator: plan.integrator.map(|integrator| format!("{integrator:?}")),
        requested_energy_minimizer: None,
        resolved_energy_minimizer: None,
        energy_minimizer_realization: None,
        fem_direct_minimizer_policy: None,
        requested_demag_realization: plan
            .demag_realization
            .map(|r| r.provenance_name().to_string()),
        resolved_demag_realization: resolved_demag_realization
            .map(|realization| realization.provenance_name().to_string()),
        timestep_policy,
        fdm_multilayer_transfer_telemetry: None,
        fdm_multilayer_stage_telemetry: None,
        dt_policy: None,
        llg_mode: Some(
            if llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()) {
                "pure_damping"
            } else {
                "precessional"
            }
            .to_string(),
        ),
        mfem_device: plan.mfem_device_string.clone(),
        mfem_version: None,
        hypre_version: None,
        demag_refresh_interval_s: plan
            .field_refresh
            .as_ref()
            .and_then(|policy| policy.demag_interval_s),
        fem_assembly_mode: Some("legacy_sparse".to_string()),
        fem_execution_mode: Some(
            if plan.mfem_device_string.as_deref() == Some("cpu") {
                "cpu_native"
            } else {
                "all_in_gpu_legacy_sparse"
            }
            .to_string(),
        ),
        fem_gpu_qualification_status: Some(
            if plan.mfem_device_string.as_deref() == Some("cpu") {
                "unsupported"
            } else {
                "source_visible"
            }
            .to_string(),
        ),
        fem_exchange_operator_mode: Some("unsupported".to_string()),
        fem_demag_operator_mode: Some(
            if plan.mfem_device_string.as_deref() == Some("cpu") {
                "none"
            } else {
                "device_hypre_poisson"
            }
            .to_string(),
        ),
        hypre_execution_policy: Some(
            if plan.mfem_device_string.as_deref() == Some("cpu") {
                "host"
            } else {
                "device"
            }
            .to_string(),
        ),
        demag_residency: Some(
            if plan.mfem_device_string.as_deref() == Some("cpu") {
                "host"
            } else {
                "device"
            }
            .to_string(),
        ),
        fem_data_residency: Some(
            if plan.mfem_device_string.as_deref() == Some("cpu") {
                "host_source_of_truth"
            } else {
                "device_source_of_truth"
            }
            .to_string(),
        ),
        uses_cuda_kernels: Some(plan.mfem_device_string.as_deref() != Some("cpu")),
        uses_gpu_poisson: Some(
            plan.mfem_device_string.as_deref() != Some("cpu") && plan.enable_demag,
        ),
        hot_loop_host_sync_count: None,
        hot_loop_exchange_h2d_bytes: None,
        hot_loop_exchange_d2h_bytes: None,
        hot_loop_exchange_host_sync_count: None,
        hot_loop_compute_h2d_bytes: None,
        hot_loop_compute_d2h_bytes: None,
        hot_loop_compute_host_sync_count: None,
        hot_loop_control_scalar_d2h_bytes: None,
        hot_loop_control_scalar_host_sync_count: None,
        fem_gpu_state_allocated: None,
        fem_gpu_state_node_count: None,
        fem_gpu_state_dof_len: None,
        fem_gpu_state_stage_count: None,
        fem_gpu_state_device_bytes: None,
        fem_gpu_state_reduction_workspace_bytes: None,
        fem_gpu_rk_exchange_only_enabled: None,
        fem_gpu_rk_stage_count: None,
        fem_gpu_rk_uses_cuda_kernels: None,
        fem_gpu_rk_allows_exchange_host_sync: None,
        fem_gpu_rk_stage_exchange_device_resident: None,
        fem_gpu_rk_block_reason: None,
        requested_cpu_threads: None,
        resolved_cpu_threads: None,
        requested_fem_omp_threads: None,
        effective_fem_omp_threads: None,
        fem_poisson_demag: None,
        fem_bem_demag: None,
        resolved_realization: None,
        resolved_linear_solver: None,
        fdm_cpu_native_hpc: None,
        gpu_selection: None,
        hysteresis_supervisor: None,
    };
    crate::relaxation::apply_energy_minimizer_provenance(&mut provenance, plan.relaxation.as_ref());
    crate::relaxation::apply_fem_direct_minimizer_policy_provenance(
        &mut provenance,
        plan.relaxation.as_ref(),
        matches!(native_fem_backend_id(plan), FemBackendId::GpuNative),
        plan.gpu_bb_preconditioner,
    );
    Ok(provenance)
}

#[cfg(feature = "fem-gpu")]
fn native_fem_backend_id(plan: &FemPlanIR) -> FemBackendId {
    if plan.mfem_device_string.as_deref() == Some("cpu") {
        FemBackendId::CpuNative
    } else {
        FemBackendId::GpuNative
    }
}

#[cfg(feature = "fem-gpu")]
fn resolved_native_fem_demag(plan: &FemPlanIR) -> Option<fullmag_ir::ResolvedFemDemagIR> {
    if plan.enable_demag {
        Some(
            plan.demag_realization
                .unwrap_or(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
        )
    } else {
        None
    }
}

fn make_step_stats(
    step: u64,
    time: f64,
    solver_dt: f64,
    wall_time_ns: u64,
    observables: &crate::types::StateObservables,
) -> StepStats {
    let mut stats = StepStats {
        step,
        time,
        dt: solver_dt,
        e_ex: observables.exchange_energy,
        e_demag: observables.demag_energy,
        e_ext: observables.external_energy,
        e_ani: observables.anisotropy_energy,
        e_dmi: observables.dmi_energy,
        e_total: observables.total_energy,
        max_dm_dt: observables.max_dm_dt,
        max_rhs_norm_per_s: observables.max_dm_dt,
        max_h_eff: observables.max_h_eff,
        max_h_demag: observables.max_h_demag,
        max_torque_Apm: observables.max_torque_Apm,
        max_torque_T: observables.max_torque_Apm * crate::MU0,
        wall_time_ns,
        ..StepStats::default()
    };
    stats.set_dmi_energy_components(
        observables.dmi_energy - observables.rotated_dmi_energy,
        0.0,
        observables.rotated_dmi_energy,
    );
    crate::scalar_metrics::apply_average_m_to_step_stats(&mut stats, &observables.magnetization);
    stats.per_object_scalars = observables.per_object_scalars.clone();
    stats
}

/// Lightweight version of `make_step_stats` that uses only the `StepReport`
/// scalars and the current magnetization vector, avoiding a full
/// `observe_state` (which recomputes all fields including demag).
fn make_step_stats_from_report(
    step: u64,
    time: f64,
    report: &fullmag_engine::StepReport,
    wall_time_ns: u64,
    magnetization: &[[f64; 3]],
    rotated_dmi_energy: f64,
) -> StepStats {
    let mut stats = StepStats {
        step,
        time,
        dt: report.dt_used,
        e_ex: report.exchange_energy_joules,
        e_demag: report.demag_energy_joules,
        e_ext: report.external_energy_joules,
        e_ani: report.anisotropy_energy_joules,
        e_dmi: report.dmi_energy_joules,
        e_total: report.total_energy_joules,
        max_dm_dt: report.max_rhs_amplitude,
        max_rhs_norm_per_s: report.max_rhs_amplitude,
        max_h_eff: report.max_effective_field_amplitude,
        max_h_demag: report.max_demag_field_amplitude,
        max_torque_Apm: report.max_torque_Apm,
        max_torque_T: report.max_torque_Apm * crate::MU0,
        wall_time_ns,
        ..StepStats::default()
    };
    stats.set_dmi_energy_components(
        report.dmi_energy_joules - rotated_dmi_energy,
        0.0,
        rotated_dmi_energy,
    );
    crate::scalar_metrics::apply_average_m_to_step_stats(&mut stats, magnetization);
    stats
}

// ---------------------------------------------------------------------------
// InteractiveBackend trait implementations
// ---------------------------------------------------------------------------

use crate::interactive::backend::{BackendGeometry, InteractiveBackend};

impl InteractiveBackend for InteractiveFdmPreviewRuntime {
    fn resume_paused_stage(&mut self) -> Result<(), RunError> {
        InteractiveFdmPreviewRuntime::resume_paused_stage(self)
    }

    fn thermal_stream_state(&self) -> Result<Option<fullmag_ir::ThermalStreamState>, RunError> {
        InteractiveFdmPreviewRuntime::thermal_stream_state(self)
    }

    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.upload_magnetization(magnetization)
    }

    fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        self.snapshot_preview(request)
    }

    fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        self.snapshot_vector_fields(quantities, request)
    }

    fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        self.snapshot_step_stats()
    }

    fn execution_provenance(&self) -> ExecutionProvenance {
        self.execution_provenance()
    }

    fn frozen_spins_runtime_status(&self) -> Option<crate::constraints::FrozenSpinsRuntimeStatus> {
        self.frozen_spins_runtime_status()
    }

    fn matches_problem(&self, problem: &ProblemIR) -> Result<bool, RunError> {
        let plan = fullmag_plan::plan(problem)?;
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Ok(false);
        };
        Ok(self.matches_plan(fdm))
    }

    fn matches_plan(&self, plan: &fullmag_ir::ExecutionPlanIR) -> Result<bool, RunError> {
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Ok(false);
        };
        Ok(self.matches_plan(fdm))
    }

    fn can_continue_with_plan(&self, plan: &fullmag_ir::ExecutionPlanIR) -> Result<bool, RunError> {
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Ok(false);
        };
        Ok(self.can_continue_with_plan(fdm))
    }

    fn apply_stage_plan(&mut self, plan: &fullmag_ir::ExecutionPlanIR) -> Result<(), RunError> {
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Err(RunError {
                message: "InteractiveBackend(FDM)::apply_stage_plan requires FDM plan".into(),
            });
        };
        self.apply_stage_plan(fdm)
    }

    fn supports_frozen_spins_reactivation_in_place(&self) -> bool {
        self.supports_frozen_spins_reactivation_in_place()
    }

    fn apply_frozen_spins_reactivation_plan(
        &mut self,
        plan: &fullmag_ir::ExecutionPlanIR,
    ) -> Result<(), RunError> {
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Err(RunError {
                message:
                    "InteractiveBackend(FDM)::apply_frozen_spins_reactivation_plan requires FDM plan"
                        .into(),
            });
        };
        self.apply_frozen_spins_reactivation_plan(fdm)
    }

    fn geometry(&self) -> BackendGeometry {
        let grid = match &self.inner {
            InteractiveFdmPreviewRuntimeInner::Cpu(r) => r.original_grid,
            #[cfg(feature = "cuda")]
            InteractiveFdmPreviewRuntimeInner::Cuda(r) => r.original_grid,
        };
        BackendGeometry::Fdm { grid }
    }

    fn execute_streaming(
        &mut self,
        _problem: &ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        until_seconds: f64,
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        artifact_writer: Option<ArtifactPipelineSender>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        let BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            return Err(RunError {
                message: "InteractiveBackend(FDM)::execute_streaming requires FDM plan".into(),
            });
        };
        self.execute_with_live_preview_streaming(
            fdm,
            until_seconds,
            &plan.output_plan.outputs,
            fdm.grid.cells,
            field_every_n,
            display_selection,
            interrupt_requested,
            artifact_writer,
            on_step,
        )
    }
}

impl InteractiveBackend for InteractiveFemPreviewRuntime {
    fn resume_paused_stage(&mut self) -> Result<(), RunError> {
        InteractiveFemPreviewRuntime::resume_paused_stage(self)
    }

    fn thermal_stream_state(&self) -> Result<Option<fullmag_ir::ThermalStreamState>, RunError> {
        InteractiveFemPreviewRuntime::thermal_stream_state(self)
    }

    fn set_solver_profile_config(
        &mut self,
        config: &crate::SolverProfileConfig,
    ) -> Result<(), RunError> {
        self.set_solver_profile_config(config)
    }

    fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        self.upload_magnetization(magnetization)
    }

    fn snapshot_preview(
        &mut self,
        request: &LivePreviewRequest,
    ) -> Result<LivePreviewField, RunError> {
        self.snapshot_preview(request)
    }

    fn snapshot_vector_fields(
        &mut self,
        quantities: &[&str],
        request: &LivePreviewRequest,
    ) -> Result<Vec<LivePreviewField>, RunError> {
        self.snapshot_vector_fields(quantities, request)
    }

    fn snapshot_step_stats(&mut self) -> Result<StepStats, RunError> {
        self.snapshot_step_stats()
    }

    fn execution_provenance(&self) -> ExecutionProvenance {
        self.execution_provenance()
    }

    fn frozen_spins_runtime_status(&self) -> Option<crate::constraints::FrozenSpinsRuntimeStatus> {
        self.frozen_spins_runtime_status()
    }

    fn matches_problem(&self, problem: &ProblemIR) -> Result<bool, RunError> {
        let plan = fullmag_plan::plan(problem)?;
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            return Ok(false);
        };
        Ok(self.matches_plan(fem))
    }

    fn matches_plan(&self, plan: &fullmag_ir::ExecutionPlanIR) -> Result<bool, RunError> {
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            return Ok(false);
        };
        Ok(self.matches_plan(fem))
    }

    fn can_continue_with_plan(&self, plan: &fullmag_ir::ExecutionPlanIR) -> Result<bool, RunError> {
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            return Ok(false);
        };
        Ok(self.can_continue_with_plan(fem))
    }

    fn geometry(&self) -> BackendGeometry {
        let mesh = match &self.inner {
            InteractiveFemPreviewRuntimeInner::Cpu(r) => r.mesh.clone(),
            #[cfg(feature = "fem-gpu")]
            InteractiveFemPreviewRuntimeInner::Gpu(r) => r.mesh.clone(),
        };
        BackendGeometry::Fem { mesh }
    }

    fn execute_streaming(
        &mut self,
        _problem: &ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        until_seconds: f64,
        field_every_n: u64,
        display_selection: &(dyn Fn() -> DisplaySelectionState + Send + Sync),
        interrupt_requested: Option<&std::sync::atomic::AtomicBool>,
        artifact_writer: Option<ArtifactPipelineSender>,
        on_step: &mut dyn FnMut(StepUpdate) -> StepAction,
    ) -> Result<ExecutedRun, RunError> {
        let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            return Err(RunError {
                message: "InteractiveBackend(FEM)::execute_streaming requires FEM plan".into(),
            });
        };
        self.execute_with_live_preview_streaming(
            fem,
            until_seconds,
            &plan.output_plan.outputs,
            field_every_n,
            artifact_writer,
            display_selection,
            interrupt_requested,
            on_step,
        )
    }
}
