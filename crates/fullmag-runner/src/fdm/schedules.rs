//! Shared FDM schedule helpers.

use crate::artifact_pipeline::ArtifactRecorder;
use crate::fdm::artifacts::select_state_observable_field;
use crate::schedules::{FieldScheduleClock, OutputSchedule};
use crate::types::{FieldSnapshot, RunError, StateObservables};

pub(crate) fn record_due_fields(
    observables: &StateObservables,
    step: u64,
    time: f64,
    solver_dt: f64,
    field_schedules: &mut [OutputSchedule],
    artifacts: &mut ArtifactRecorder,
) -> Result<(), RunError> {
    record_due_fields_on_clock(
        observables, step, time, solver_dt, field_schedules, artifacts, FieldScheduleClock::Solver,
    )
}

pub(crate) fn record_due_fields_on_clock(
    observables: &StateObservables,
    step: u64,
    time: f64,
    solver_dt: f64,
    field_schedules: &mut [OutputSchedule],
    artifacts: &mut ArtifactRecorder,
    clock: FieldScheduleClock,
) -> Result<(), RunError> {
    let due_field_names = field_schedules
        .iter()
        .filter(|schedule| clock.output_due(schedule, time))
        .map(|schedule| schedule.name.clone())
        .collect::<Vec<_>>();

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
            values: FieldSnapshot::flatten_vec3(select_state_observable_field(
                observables,
                &name,
                !observables.oersted_field.is_empty(),
            )?),
        })?;
    }

    clock.advance_outputs(field_schedules, time);
    Ok(())
}
