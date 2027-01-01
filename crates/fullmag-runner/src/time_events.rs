use fullmag_ir::{
    FieldTimeOriginIR, OutputIR, RegionalFieldDriveIR, ResolvedSolvedAntennaDriveBasisIR,
    TimeDependenceIR, TimeStageContextIR,
};

pub(crate) fn resolved_field_drive_is_active(
    drive: &RegionalFieldDriveIR,
    time_stage: &TimeStageContextIR,
) -> bool {
    drive.enabled
        && drive
            .activation
            .is_active_for(time_stage.study_kind, time_stage.active_stage_id.as_deref())
}

/// Analysis uses the same semantic stage activation as accepted antenna execution.
pub(crate) fn resolved_solved_antenna_drive_is_active(
    basis: &ResolvedSolvedAntennaDriveBasisIR,
    time_stage: &TimeStageContextIR,
) -> bool {
    basis.drive.activation.is_active_for(
        time_stage.study_kind,
        time_stage.active_stage_id.as_deref(),
    )
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StageTimeWindow {
    pub stage_id: String,
    pub start_s: f64,
    pub end_s: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TimeEventSchedule {
    pub times_s: Vec<f64>,
}

impl TimeEventSchedule {
    pub(crate) fn next_after(&self, time: f64) -> Option<f64> {
        self.times_s.get(self.times_s.partition_point(|&t| t <= time)).copied()
    }

    /// Keep a physical drive boundary separate from the step proposal.
    /// A retry may end before the boundary, in which case FSAL stays valid.
    pub(crate) fn next_coupled_interval(
        &self,
        plan: &fullmag_ir::FdmPlanIR,
        time: f64,
        stage_end: f64,
        nominal: f64,
    ) -> Result<Option<(f64, f64, f64)>, crate::types::RunError> {
        let boundary = self.next_after(time).unwrap_or(stage_end).min(stage_end);
        let Some((dt, next)) = crate::schedules::next_coupled_step(time, boundary, nominal)? else {
            return Ok(None);
        };
        crate::schedules::check_mechanical_interval(
            plan, time, dt, next == stage_end,
        )?;
        Ok(Some((dt, next, boundary)))
    }
}

/// A multirate integrator evaluates the last stage at start + dt, which
/// need not round back to the authored boundary. Keep interior stages exact.
pub(crate) fn coupled_trial_field_time(
    evaluation: f64, start: f64, dt: f64, end: f64,
) -> fullmag_engine::fdm::FieldTime {
    if evaluation == start + dt && evaluation > start {
        fullmag_engine::fdm::FieldTime::incoming(end)
    } else if evaluation == start {
        fullmag_engine::fdm::FieldTime::outgoing(start)
    } else {
        evaluation.into()
    }
}

fn waveform_event_offsets(waveform: &TimeDependenceIR) -> Vec<f64> {
    match waveform {
        TimeDependenceIR::Pulse { t_on, t_off } => vec![*t_on, *t_off],
        TimeDependenceIR::PiecewiseLinear { points } => {
            points.iter().map(|point| point[0]).collect()
        }
        TimeDependenceIR::Constant
        | TimeDependenceIR::Sinusoidal { .. }
        | TimeDependenceIR::SincPulse { .. } => Vec::new(),
    }
}

#[cfg(test)]
fn drive_active_in_stage(drive: &RegionalFieldDriveIR, stage_id: &str) -> bool {
    drive
        .activation
        .is_active_for(fullmag_ir::StudyKindIR::TimeEvolution, Some(stage_id))
}

#[cfg(test)]
pub(crate) fn build_time_event_schedule(
    drives: &[RegionalFieldDriveIR],
    stages: &[StageTimeWindow],
    output_times_s: &[f64],
    tolerance_s: f64,
) -> TimeEventSchedule {
    let mut times = output_times_s.to_vec();
    for stage in stages {
        if drives
            .iter()
            .any(|drive| drive.enabled && drive_active_in_stage(drive, &stage.stage_id))
        {
            times.push(stage.start_s);
            times.push(stage.end_s);
        }
    }
    for drive in drives.iter().filter(|drive| drive.enabled) {
        let offsets = waveform_event_offsets(&drive.waveform);
        match drive.time_origin {
            FieldTimeOriginIR::Absolute => times.extend(offsets),
            FieldTimeOriginIR::StageLocal => {
                for stage in stages
                    .iter()
                    .filter(|stage| drive_active_in_stage(drive, &stage.stage_id))
                {
                    for offset in &offsets {
                        let time = stage.start_s + offset;
                        if time >= stage.start_s - tolerance_s && time <= stage.end_s + tolerance_s
                        {
                            times.push(time.clamp(stage.start_s, stage.end_s));
                        }
                    }
                }
            }
        }
    }
    times.retain(|time| time.is_finite());
    times.sort_by(f64::total_cmp);
    let mut deduplicated: Vec<f64> = Vec::with_capacity(times.len());
    for time in times {
        if deduplicated
            .last()
            .is_none_or(|previous| (time - *previous).abs() > tolerance_s)
        {
            deduplicated.push(time);
        }
    }
    TimeEventSchedule {
        times_s: deduplicated,
    }
}

/// Builds the executable schedule for one already-resolved stage. The planner
/// has removed drives inactive in this stage, so activation is intentionally
/// not re-evaluated here.
pub(crate) fn build_resolved_stage_event_schedule_with_origin(
    drives: &[RegionalFieldDriveIR],
    solved_bases: &[ResolvedSolvedAntennaDriveBasisIR],
    stage_start_s: f64,
    waveform_origin_s: f64,
    stage_end_s: f64,
    outputs: &[OutputIR],
    tolerance_s: f64,
) -> TimeEventSchedule {
    let stage = TimeStageContextIR {
        start_time_s: stage_start_s,
        waveform_origin_time_s: Some(waveform_origin_s),
        ..Default::default()
    };
    build_resolved_stage_events(
        drives,
        solved_bases,
        &stage,
        stage_end_s,
        outputs,
        tolerance_s,
    )
}

pub(crate) fn build_resolved_stage_events(
    drives: &[RegionalFieldDriveIR],
    solved_bases: &[ResolvedSolvedAntennaDriveBasisIR],
    stage: &TimeStageContextIR,
    stage_end_s: f64,
    outputs: &[OutputIR],
    tolerance_s: f64,
) -> TimeEventSchedule {
    let stage_start_s = stage.start_time_s;
    let waveform_origin_s = stage.waveform_origin_time_s();
    let output_origin_s = stage.output_origin_time_s();
    let mut times = vec![stage_start_s, stage_end_s];
    for (waveform, time_origin) in drives
        .iter()
        .filter(|drive| drive.enabled)
        .map(|drive| (&drive.waveform, drive.time_origin))
        .chain(
            solved_bases
                .iter()
                .map(|basis| (&basis.drive.waveform, basis.drive.time_origin)),
        )
    {
        for offset in waveform_event_offsets(waveform) {
            let time = match time_origin {
                FieldTimeOriginIR::StageLocal => waveform_origin_s + offset,
                FieldTimeOriginIR::Absolute => offset,
            };
            if time >= stage_start_s - tolerance_s && time <= stage_end_s + tolerance_s {
                times.push(time.clamp(stage_start_s, stage_end_s));
            }
        }
    }
    let finite_stage_span = stage_end_s - output_origin_s;
    if finite_stage_span.is_finite() && finite_stage_span >= 0.0 {
        for every_s in outputs.iter().filter_map(|output| match output {
            OutputIR::Scalar { every_seconds, .. }
            | OutputIR::ScalarResolvedAuto { every_seconds, .. }
            | OutputIR::Field { every_seconds, .. }
            | OutputIR::FieldResolvedAuto { every_seconds, .. }
            | OutputIR::Snapshot { every_seconds, .. } => Some(*every_seconds),
            _ => None,
        }) {
            if every_s.is_finite() && every_s > 0.0 {
                let count = (finite_stage_span / every_s).floor() as u64;
                let first = ((stage_start_s - output_origin_s) / every_s).floor() as u64;
                for index in first..=count {
                    let tick = output_origin_s + index as f64 * every_s;
                    if tick >= stage_start_s {
                        times.push(tick);
                    }
                }
            }
        }
    }
    times.retain(|time| time.is_finite());
    times.sort_by(f64::total_cmp);
    times.dedup_by(|right, left| (*right - *left).abs() <= tolerance_s);
    TimeEventSchedule { times_s: times }
}

/// The cylinder envelope is evaluated on the absolute FDM clock on CPU.
/// Device time starts at zero, so translate these same two edges on upload.
pub(crate) fn mechanical_cylinder_pulse(plan: &fullmag_ir::FdmPlanIR) -> Option<[f64; 2]> {
    (plan.has_oersted_cylinder
        && plan.oersted_time_dep_kind == 2
        && crate::schedules::FieldScheduleClock::for_fdm(plan).is_mechanical())
        .then_some([plan.oersted_time_dep_t_on, plan.oersted_time_dep_t_off])
}

pub(crate) fn extend_absolute_time_expression_events(
    schedule: &mut TimeEventSchedule,
    expression: Option<&fullmag_ir::TimeExpressionIR>,
    stage_start_s: f64,
    stage_end_s: f64,
) {
    let Some(expression) = expression else {
        return;
    };
    schedule.times_s.extend(
        expression
            .event_times_s
            .iter()
            .copied()
            .filter(|time| time.is_finite() && *time >= stage_start_s && *time <= stage_end_s),
    );
    schedule.times_s.sort_by(f64::total_cmp);
    schedule.times_s.dedup_by(|right, left| *right == *left);
}

/// Allow for rounding a clock product and adding its origin.
pub(crate) fn physical_time_upper_bound(time: f64) -> f64 {
    time.next_up().next_up()
}

pub(crate) fn same_physical_time(a: f64, b: f64) -> bool {
    a == b || (a.is_finite() && b.is_finite() && physical_time_upper_bound(a.min(b)) >= a.max(b))
}

/// A positive stage must take its first step even when it spans only one ULP.
#[cfg(any(feature = "fem-native", test))]
pub(crate) fn at_fem_stage_end(start_s: f64, current_s: f64, end_s: f64) -> bool {
    current_s > start_s && same_physical_time(current_s, end_s)
}

/// Direct energy minimizers advance in accepted minimization steps, not in
/// physical time. Building sub-picosecond output events across their synthetic
/// `until_seconds` horizon can therefore allocate an unbounded vector that the
/// minimizer never consumes.
#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
pub(crate) fn build_native_fem_stage_event_schedule(
    drives: &[RegionalFieldDriveIR],
    solved_bases: &[ResolvedSolvedAntennaDriveBasisIR],
    stage: &TimeStageContextIR,
    duration_s: f64,
    outputs: &[OutputIR],
    physical_time_events_required: bool,
) -> Option<TimeEventSchedule> {
    physical_time_events_required.then(|| {
        let start = stage.start_time_s;
        let end = start + duration_s;
        let mut schedule =
            build_resolved_stage_events(drives, solved_bases, stage, end, outputs, 0.0);
        let drive_edges = resolved_stage_drive_discontinuities_with_origin(
            drives, solved_bases, start, stage.waveform_origin_time_s(), end, 0.0,
        );
        coalesce_native_fem_events(&mut schedule.times_s, start, end, &drive_edges);
        schedule
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
pub(crate) fn coalesce_native_fem_events(
    times: &mut Vec<f64>, start: f64, end: f64, drive_edges: &[f64],
) {
    // Work back from the latest tick. An accepted time two ULPs before it is due for both.
    let interior_edge = |t: f64| {
        t > start && t < end && drive_edges.binary_search_by(|edge| edge.total_cmp(&t)).is_ok()
    };
    times.reverse();
    times.dedup_by(|earlier, later| {
        if *earlier < *later && interior_edge(*later)
            && (*earlier == start || interior_edge(*earlier))
        {
            return false;
        }
        if !same_physical_time(*earlier, *later)
            || (*earlier == start && *later > start && same_physical_time(*later, end))
        {
            return false;
        }
        if *earlier == start || *earlier == end
            || drive_edges.binary_search_by(|t| t.total_cmp(earlier)).is_ok()
        {
            *later = *earlier;
        }
        true
    });
    times.reverse();
}

/// An in-stage drive edge can replace a rounded end. A lone start cannot.
#[cfg(any(feature = "fem-native", test))]
pub(crate) fn native_fem_event_end(start: f64, end: f64, physical: &[f64]) -> f64 {
    let before_end = physical.partition_point(|&t| t < end);
    physical[..before_end].last().copied()
        .filter(|&t| t > start && same_physical_time(t, end))
        .unwrap_or(end)
}

/// Coalescing already removed coincident outputs. If the solver landed
/// exactly on one event, the following distinct edge is still pending.
#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
fn next_fem_event_index(events: &[f64], current: f64) -> usize {
    let next = events.partition_point(|&t| t <= current);
    if next > 0 && events[next - 1] == current {
        return next;
    }
    next + events[next..].partition_point(|&t| same_physical_time(t, current))
}

/// Derive each fixed endpoint from the last event instead of adding dt repeatedly.
/// A restored accepted time identifies the same grid without a saved step counter.
#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
pub(crate) fn native_fem_fixed_event_dt(
    current_s: f64,
    fixed_dt_s: f64,
    events: &[f64],
) -> Result<f64, String> {
    let next = next_fem_event_index(events, current_s);
    let mut proposed = fixed_dt_s;
    if let Some(&origin) = events[..next].last() {
        let count = ((current_s - origin) / fixed_dt_s).round();
        let target = origin + (count + 1.0) * fixed_dt_s;
        if same_physical_time(current_s, origin + count * fixed_dt_s)
            && target.is_finite()
            && target > current_s
        {
            proposed = target - current_s;
        }
    }
    native_fem_physical_event_dt(current_s, proposed, events, None)
}

#[cfg(feature = "fem-native")]
pub(crate) fn native_fem_output_resume_bounds(plan: &fullmag_ir::FemPlanIR) -> Option<(f64, f64)> {
    let policy = plan.adaptive_timestep.as_ref()?;
    if plan.relaxation.is_some()
        || plan.temperature.is_some_and(|t| t > 0.0)
        || plan.mechanics.is_some()
        || plan.magnetoelastic.is_some()
    {
        return None;
    }
    Some((policy.dt_min, policy.dt_max?))
}

/// Keep the native decision and PI history. Only the next proposal can recover
/// the length lost to an output event on the first accepted attempt.
#[cfg(any(feature = "fem-native", test))]
pub(crate) fn native_fem_next_dt(
    current_s: f64,
    proposed_s: f64,
    requested_s: f64,
    accepted: &crate::types::StepStats,
    events: &[f64],
    drive_edges: &[f64],
    resume_bounds: Option<(f64, f64)>,
) -> Option<f64> {
    let next = accepted.dt_suggested?;
    let Some((min, max)) = resume_bounds else {
        return Some(next);
    };
    if requested_s >= proposed_s
        || accepted.dt != requested_s
        || accepted.rejected_attempts != 0
        || next < requested_s
        || next == min
        || !next.is_finite()
    {
        return Some(next);
    }
    let index = events.partition_point(|&t| t <= current_s || same_physical_time(t, current_s));
    // A cut can also leave room for dt_min without reaching the event.
    if index + 1 >= events.len()
        || events[index] - current_s != requested_s
        || !same_physical_time(accepted.time, events[index])
        || drive_edges.iter().any(|&t| same_physical_time(t, events[index]))
    {
        return Some(next);
    }
    Some(next.max(proposed_s).min(max))
}

/// Select the duration of a real native step ending at or before the next physical event.
/// The native adaptive controller rejects attempts outside its configured timestep bounds.
#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
pub(crate) fn native_fem_physical_event_dt(
    current_s: f64,
    proposed_dt_s: f64,
    events: &[f64],
    adaptive_bounds: Option<(f64, f64)>,
) -> Result<f64, String> {
    native_fem_physical_event_dt_with_terminal(
        current_s, proposed_dt_s, events, &[], adaptive_bounds, None,
    )
}

/// Allow a subminimum final RK45 attempt only at the actual stage end.
/// Interior events continue to obey the ordinary adaptive bounds.
#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
pub(crate) fn native_fem_physical_event_dt_with_terminal(
    current_s: f64,
    proposed_dt_s: f64,
    events: &[f64],
    physical_boundaries: &[f64],
    adaptive_bounds: Option<(f64, f64)>,
    terminal_rk45_s: Option<f64>,
) -> Result<f64, String> {
    let next_index = next_fem_event_index(events, current_s);
    let Some(&next_s) = events.get(next_index) else {
        return Ok(proposed_dt_s);
    };
    let remaining_s = next_s - current_s;
    let proposed_end = current_s + proposed_dt_s;
    let mut dt = if proposed_end > next_s || same_physical_time(proposed_end, next_s) {
        remaining_s
    } else {
        proposed_dt_s
    };
    if let Some((dt_min, dt_max)) = adaptive_bounds {
        let terminal_interval = terminal_rk45_s
            .is_some_and(|end| same_physical_time(next_s, end));
        let reaches_terminal = same_physical_time(current_s + dt, next_s);
        if terminal_interval && (dt >= dt_min || reaches_terminal) {
            // A step within two ULPs of the end can publish the final sample.
            // Split that interval if possible. RK45 can take any real remainder.
            let half = 0.5 * remaining_s;
            let capped_end = current_s + dt_max;
            dt = if dt > dt_max && capped_end < next_s && same_physical_time(capped_end, next_s)
                && half >= dt_min && half <= dt_max
            {
                half
            } else {
                dt.min(dt_max)
            };
        } else {
            // A sample can be two ULPs early. The next interval needs the exact field.
            let misses_boundary = |bounded: f64| {
                current_s + bounded != next_s
                    && physical_boundaries.binary_search_by(|t| t.total_cmp(&next_s)).is_ok()
            };
            let candidate_end = current_s + dt;
            if (dt > dt_max && misses_boundary(dt_max))
                || (candidate_end < next_s
                    && !same_physical_time(candidate_end, next_s)
                    && next_s - candidate_end < dt_min)
            {
                // Avoid leaving a remainder that the controller cannot integrate.
                // If two legal steps do not fit, attempt the event in one step.
                let half = 0.5 * remaining_s;
                dt = if half >= dt_min { half } else { remaining_s };
            }
            let bounded = dt.clamp(dt_min, dt_max);
            if bounded != dt
                && (misses_boundary(bounded) || !same_physical_time(current_s + bounded, next_s))
            {
                return Err(format!(
                    "native FEM cannot reach physical event {next_s:e} s from {current_s:e} s within adaptive timestep bounds [{dt_min:e}, {dt_max:e}] s"
                ));
            }
            dt = bounded;
        }
    }
    let end_s = current_s + dt;
    if end_s <= current_s || (end_s > next_s && !same_physical_time(end_s, next_s)) {
        return Err(format!(
            "native FEM cannot advance from {current_s:e} s toward physical event {next_s:e} s with dt {dt:e} s"
        ));
    }
    Ok(dt)
}

pub(crate) fn resolved_stage_drive_discontinuities_with_origin(
    drives: &[RegionalFieldDriveIR],
    solved_bases: &[ResolvedSolvedAntennaDriveBasisIR],
    stage_start_s: f64,
    waveform_origin_s: f64,
    stage_end_s: f64,
    tolerance_s: f64,
) -> Vec<f64> {
    let mut times = drives
        .iter()
        .filter(|drive| drive.enabled)
        .map(|drive| (&drive.waveform, drive.time_origin))
        .chain(
            solved_bases
                .iter()
                .map(|basis| (&basis.drive.waveform, basis.drive.time_origin)),
        )
        .flat_map(|(waveform, time_origin)| {
            waveform_event_offsets(waveform)
                .into_iter()
                .map(|offset| match time_origin {
                    FieldTimeOriginIR::StageLocal => waveform_origin_s + offset,
                    FieldTimeOriginIR::Absolute => offset,
                })
                .collect::<Vec<_>>()
        })
        .filter(|time| *time > stage_start_s + tolerance_s && *time < stage_end_s - tolerance_s)
        .collect::<Vec<_>>();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|right, left| (*right - *left).abs() <= tolerance_s);
    times
}

/// Extend the FDM transport schedule using the absolute current-source clock.
/// Unlike output sampling tolerances, distinct representable source events
/// must not be merged or skipped merely because they are less than 1e-18 apart.
pub(crate) fn extend_fdm_transport_envelope_events<'a>(
    schedule: &mut TimeEventSchedule,
    envelopes: impl Iterator<Item = &'a fullmag_ir::TimeEnvelopeIR>,
    stage_start_s: f64,
    stage_end_s: f64,
) -> Result<(), String> {
    for envelope in envelopes {
        let events: Vec<f64> = match envelope {
            fullmag_ir::TimeEnvelopeIR::Pulse {
                t_on_s, t_off_s, ..
            } => {
                vec![*t_on_s, *t_off_s]
            }
            fullmag_ir::TimeEnvelopeIR::PiecewiseLinear { points } => {
                points.iter().map(|point| point.time_s).collect()
            }
            fullmag_ir::TimeEnvelopeIR::Constant { .. }
            | fullmag_ir::TimeEnvelopeIR::Sinusoidal { .. }
            | fullmag_ir::TimeEnvelopeIR::Sinc { .. } => Vec::new(),
            fullmag_ir::TimeEnvelopeIR::Tabulated { .. } => {
                return Err(
                    "FDM transport tabulated envelope has no materialized event contract".into(),
                );
            }
        };
        for time in events {
            if !time.is_finite() {
                return Err("FDM transport source event must be finite".into());
            }
            if time >= stage_start_s && time <= stage_end_s {
                schedule.times_s.push(time);
            }
        }
    }
    schedule.times_s.sort_by(f64::total_cmp);
    schedule.times_s.dedup_by(|right, left| *right == *left);
    Ok(())
}

/// Select the actual endpoint before solving. A partial event step does not
/// change the nominal fixed grid; accepted-step counters never define its phase.
/// This FDM-only path leaves the shared FEM clipping contract unchanged.
pub(crate) fn next_fdm_transport_step_end(
    current_s: f64,
    grid_origin_s: f64,
    nominal_fixed_dt_s: Option<f64>,
    proposed_dt_s: f64,
    stage_end_s: f64,
    event_times_s: &[f64],
) -> Result<f64, String> {
    if !current_s.is_finite()
        || !grid_origin_s.is_finite()
        || grid_origin_s > current_s
        || !proposed_dt_s.is_finite()
        || proposed_dt_s <= 0.0
        || !stage_end_s.is_finite()
        || stage_end_s <= current_s
        || event_times_s.iter().any(|time| !time.is_finite())
    {
        return Err("invalid FDM transport time window or step".into());
    }
    let mut target = if let Some(fixed_dt) = nominal_fixed_dt_s {
        if !fixed_dt.is_finite() || fixed_dt <= 0.0 {
            return Err("invalid FDM transport nominal fixed timestep".into());
        }
        let index = ((current_s - grid_origin_s) / fixed_dt).floor();
        if !index.is_finite() || index < 0.0 || index >= 9_007_199_254_740_991.0 {
            return Err("FDM transport nominal grid index is not representable".into());
        }
        let mut next = grid_origin_s + (index + 1.0) * fixed_dt;
        if next <= current_s {
            next = grid_origin_s + (index + 2.0) * fixed_dt;
        }
        next.min(stage_end_s)
    } else {
        (current_s + proposed_dt_s.min(stage_end_s - current_s)).min(stage_end_s)
    };
    for event in event_times_s {
        if *event > current_s && *event < target {
            target = *event;
        }
    }
    let dt = target - current_s;
    if !target.is_finite() || dt <= 0.0 || !dt.is_finite() || current_s + dt != target {
        return Err(
            "FDM transport event/endpoint cannot be reached by a representable positive step"
                .into(),
        );
    }
    Ok(target)
}

pub(crate) fn cap_timestep_to_next_event(
    current_time_s: f64,
    proposed_dt_s: f64,
    event_times_s: &[f64],
    tolerance_s: f64,
) -> f64 {
    let proposed_end = current_time_s + proposed_dt_s;
    event_times_s
        .iter()
        .copied()
        .find(|event| *event > current_time_s + tolerance_s && *event < proposed_end - tolerance_s)
        .map_or(proposed_dt_s, |event| event - current_time_s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{
        DriveActivationIR, FieldDriveKindIR, FieldSpatialProfileIR, FieldTargetIR,
        FieldTimeOriginIR, RegionalFieldDriveIR, StudyKindIR, TimeDependenceIR,
    };

    #[test]
    fn fixed_fem_clock_hits_output_ticks_without_roundoff_steps() {
        for (start, dt, period, steps_per_tick, ticks) in [
            (0.0, 0.5e-12, 20e-12, 40, 100),
            (20e-12, 0.5e-12, 20e-12, 40, 1),
            (0.0, 2.5e-12, 100e-12, 40, 10),
            (1e-6, 2.5e-12, 180e-12, 72, 100),
        ] {
            let events: Vec<_> = (0..=ticks).map(|k| start + k as f64 * period).collect();
            let mut now = start;
            for &tick in &events[1..] {
                for _ in 0..steps_per_tick {
                    let requested = native_fem_fixed_event_dt(now, dt, &events).unwrap();
                    assert!((requested / dt - 1.0).abs() < 1e-8);
                    now += requested;
                }
                assert_eq!(now, tick);
            }
        }
    }

    #[test]
    fn fixed_fem_clock_keeps_real_edges_partial_steps_and_a_restored_cursor() {
        let start = 20e-12_f64;
        let dt = 0.5e-12;
        let edge = start + 2.3 * dt;
        let next = edge.next_up().next_up().next_up();
        let end = next + 1.25 * dt;
        let events = [start, edge, next, end];
        let mut now = start;
        for expected in [start + dt, start + 2.0 * dt, edge, next, next + dt, end] {
            now += native_fem_fixed_event_dt(now, dt, &events).unwrap();
            assert_eq!(now, expected);
        }
        let restored = start + dt;
        assert_eq!(
            restored + native_fem_fixed_event_dt(restored, dt, &events).unwrap(),
            start + 2.0 * dt,
        );
        let off_grid = start + 0.25 * dt;
        assert_eq!(native_fem_fixed_event_dt(off_grid, dt, &events).unwrap(), dt);
    }

    #[test]
    fn adaptive_fem_resumes_only_after_an_accepted_output_cut() {
        let mut stats = crate::types::StepStats {
            time: 4.0,
            dt: 2.0,
            dt_suggested: Some(3.0),
            ..Default::default()
        };
        let ticks = [0.0, 4.0, 10.0];
        let bounds = Some((1.0, 8.0));
        let next = |step: &crate::types::StepStats, events: &[f64], drives: &[f64]| {
            native_fem_next_dt(2.0, 6.0, 2.0, step, events, drives, bounds)
        };
        assert_eq!(next(&stats, &ticks, &[]), Some(6.0));
        assert_eq!(stats.dt_suggested, Some(3.0));
        assert_eq!(next(&stats, &ticks, &[4.0_f64.next_up()]), Some(3.0));
        assert_eq!(next(&stats, &ticks[..2], &[]), Some(3.0));
        assert_eq!(next(&stats, &[0.0, 6.0, 10.0], &[]), Some(3.0));
        assert_eq!(native_fem_next_dt(2.0, 6.0, 2.0, &stats, &ticks, &[], None), Some(3.0));
        assert_eq!(native_fem_next_dt(2.0, 9.0, 2.0, &stats, &ticks, &[], bounds), Some(8.0));
        stats.rejected_attempts = 1;
        assert_eq!(next(&stats, &ticks, &[]), Some(3.0));
        stats.rejected_attempts = 0;
        stats.time = 3.9;
        assert_eq!(next(&stats, &ticks, &[]), Some(3.0));
        stats.time = 4.0;
        stats.dt = 1.5;
        assert_eq!(next(&stats, &ticks, &[]), Some(3.0));
        stats.dt = 2.0;
        stats.dt_suggested = Some(1.8);
        assert_eq!(next(&stats, &ticks, &[]), Some(1.8));
        stats.dt_suggested = Some(2.0);
        assert_eq!(next(&stats, &ticks, &[]), Some(6.0));
        assert_eq!(
            native_fem_next_dt(2.0, 6.0, 2.0, &stats, &ticks, &[], Some((2.0, 8.0))),
            Some(2.0),
        );
        stats.dt_suggested = Some(7.0);
        assert_eq!(next(&stats, &ticks, &[]), Some(7.0));
        stats.dt_suggested = None;
        assert_eq!(next(&stats, &ticks, &[]), None);
    }

    #[test]
    fn native_fem_preserves_a_drive_just_before_the_stage_end() {
        let start = 150e-12;
        let end = start + 200e-12;
        let edge = 350e-12;
        assert!(edge < end && same_physical_time(edge, end));
        let mut events = vec![start, edge, end];
        coalesce_native_fem_events(&mut events, start, end, &[edge]);
        assert_eq!(events, [start, edge]);
        assert_eq!(native_fem_event_end(start, end, &events), edge);
        assert_eq!(native_fem_event_end(start, end, &[start, edge, end]), edge);
        assert_eq!(native_fem_event_end(start, end, &[start, end]), end);

        let mut short = vec![edge, edge, end];
        coalesce_native_fem_events(&mut short, edge, end, &[]);
        assert_eq!(short, [edge, end]);
        assert_eq!(native_fem_event_end(edge, end, &short), end);
    }

    #[test]
    fn adaptive_fem_respects_the_final_boundary_at_the_upper_step_limit() {
        let (now, max, end) = (5e-12, 1e-12_f64, 6e-12);
        let events = [0.0, end];
        let step = |at: f64, min, terminal| native_fem_physical_event_dt_with_terminal(
            at, max.min(end - at), &events, &events, Some((min, max)), terminal,
        ).unwrap();
        for terminal in [None, Some(end)] {
            let middle = now + step(now, 1e-16, terminal);
            assert!(middle - now >= 1e-16 && end - middle >= 1e-16);
            assert_eq!(middle + step(middle, 1e-16, terminal), end);
        }
        let before = now + step(now, max, Some(end));
        assert!(before < end && same_physical_time(before, end));
        assert_eq!(step(before, max, Some(end)), end - before);
    }

    #[test]
    fn native_fem_targets_the_last_tick_of_each_output_group() {
        let periods = [10e-12, 100e-12];
        let outputs = periods.map(|every_seconds| OutputIR::Scalar {
            name: "mx".into(), every_seconds,
        });
        let events = build_native_fem_stage_event_schedule(
            &[], &[], &TimeStageContextIR::default(), 450e-12, &outputs, true,
        ).unwrap().times_s;
        assert!(10.0 * periods[0] < periods[1]);
        assert_eq!(events[10], periods[1]);
        assert_eq!(events[20], 2.0 * periods[1]);

        let a = periods[1];
        let b = physical_time_upper_bound(a);
        let c = physical_time_upper_bound(b);
        let mut ticks = vec![a, b, c];
        coalesce_native_fem_events(&mut ticks, 0.0, 2.0 * a, &[]);
        assert_eq!(ticks, [a, c]);
        let mut at_edge = vec![a, b, c];
        coalesce_native_fem_events(&mut at_edge, 0.0, 2.0 * a, &[b]);
        assert_eq!(at_edge, [b]);
    }

    #[test]
    fn native_fem_keeps_exact_pulse_edges_at_rounded_output_ticks() {
        let mut drive = pulse(FieldTimeOriginIR::StageLocal, DriveActivationIR::AllTimeEvolution {});
        let (on, off, end) = (100e-12, 200e-12, 300e-12);
        drive.waveform = TimeDependenceIR::Pulse { t_on: on, t_off: off };
        let period = 20e-12;
        assert!(5.0 * period < on && 10.0 * period < off);
        let outputs = [OutputIR::Scalar { name: "mx".into(), every_seconds: period }];
        let schedule = build_native_fem_stage_event_schedule(
            &[drive], &[], &TimeStageContextIR::default(), end, &outputs, true,
        ).unwrap();
        let times = schedule.times_s;
        assert_eq!(times.len(), 16);
        assert_eq!((times[5], times[10], times[15]), (on, off, end));
    }

    #[test]
    fn native_fem_keeps_adjacent_pulse_edges() {
        let first = 5.0 * 20e-12_f64;
        let second = 100e-12;
        assert_eq!(first.next_up(), second);
        let edges = [first, second];
        for start in [0.0, first] {
            let mut events = vec![start, first, second, 2e-10];
            coalesce_native_fem_events(&mut events, start, 2e-10, &edges);
            assert!(events.ends_with(&[first, second, 2e-10]));
            assert_eq!(native_fem_fixed_event_dt(first, 1e-12, &events).unwrap(), second - first);
            assert!(native_fem_physical_event_dt_with_terminal(
                first, 1e-12, &events, &edges, Some((1e-16, 1e-12)), Some(2e-10),
            ).is_err());
        }
    }

    #[test]
    fn adaptive_fem_reaches_drive_edge_beyond_rounded_maximum() {
        let (now, edge, end) = (5e-12, 6e-12, 18e-12);
        let max = 1e-12;
        assert!(now + max < edge && same_physical_time(now + max, edge));
        let step = |at, min, edges: &[f64]| native_fem_physical_event_dt_with_terminal(
            at, max, &[0.0, edge, end], edges, Some((min, max)), Some(end),
        );
        let middle = now + step(now, 1e-16, &[edge]).unwrap();
        assert!(middle < edge && edge - middle >= 1e-16);
        assert_eq!(middle + step(middle, 1e-16, &[edge]).unwrap(), edge);
        assert!(step(now, max, &[edge]).is_err());
        assert_eq!(step(now, max, &[]).unwrap(), max);
    }

    #[test]
    fn terminal_rk45_may_finish_with_a_subminimum_step() {
        let bounds = Some((1.0e-15, 1.0e-15));
        let end = 1.5e-15;
        let events = [end];
        let first = native_fem_physical_event_dt_with_terminal(
            0.0, 1.0e-15, &events, &[], bounds, Some(end),
        ).unwrap();
        assert_eq!(first, 1.0e-15);
        let last = native_fem_physical_event_dt_with_terminal(
            first, 1.0e-15, &events, &[], bounds, Some(end),
        ).unwrap();
        assert!((first + last - end).abs() < 1.0e-30);
        assert!(last < 1.0e-15);
    }

    #[test]
    fn nonterminal_events_keep_adaptive_bounds() {
        let bounds = Some((1.0e-15, 1.0e-15));
        let events = [1.5e-15, 3.0e-15];
        assert!(native_fem_physical_event_dt_with_terminal(
            0.0, 1.0e-15, &events, &[], bounds, Some(3.0e-15),
        ).is_err());
        assert!(native_fem_physical_event_dt_with_terminal(
            1.0e-15, 0.5e-15, &events, &[], bounds, Some(3.0e-15),
        ).is_err());
        assert!(native_fem_physical_event_dt(
            1.0e-15, 0.5e-15, &[1.5e-15], bounds,
        ).is_err());
    }

    fn pulse(origin: FieldTimeOriginIR, activation: DriveActivationIR) -> RegionalFieldDriveIR {
        RegionalFieldDriveIR {
            id: "pulse".into(),
            name: "Pulse".into(),
            kind: FieldDriveKindIR::Regional,
            enabled: true,
            target: FieldTargetIR::Global {},
            amplitude_b_t: 1e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::Pulse {
                t_on: 1.0,
                t_off: 2.0,
            },
            time_origin: origin,
            activation,
            migration: None,
        }
    }

    #[test]
    fn resolved_analysis_drive_activation_respects_study_and_stage() {
        let drive = pulse(
            FieldTimeOriginIR::Absolute,
            DriveActivationIR::AllTimeEvolution {},
        );
        let mut stage = TimeStageContextIR {
            static_field_probe: None,
            active_stage_id: Some("run".into()),
            start_time_s: 0.0,
            waveform_origin_time_s: None,
            output_origin_time_s: None,
            study_kind: StudyKindIR::Relaxation,
        };
        assert!(!resolved_field_drive_is_active(&drive, &stage));
        stage.study_kind = StudyKindIR::TimeEvolution;
        assert!(resolved_field_drive_is_active(&drive, &stage));

        let mut explicit = pulse(
            FieldTimeOriginIR::Absolute,
            DriveActivationIR::StageIds {
                stage_ids: vec!["relax".into()],
            },
        );
        explicit.waveform = TimeDependenceIR::Constant;
        stage.study_kind = StudyKindIR::Relaxation;
        assert!(!resolved_field_drive_is_active(&explicit, &stage));
        stage.active_stage_id = Some("relax".into());
        assert!(resolved_field_drive_is_active(&explicit, &stage));
        explicit.enabled = false;
        assert!(!resolved_field_drive_is_active(&explicit, &stage));
    }

    #[test]
    fn stage_local_events_are_shifted_and_activation_filtered() {
        let drives = vec![pulse(
            FieldTimeOriginIR::StageLocal,
            DriveActivationIR::StageIds {
                stage_ids: vec!["run-b".into()],
            },
        )];
        let stages = vec![
            StageTimeWindow {
                stage_id: "run-a".into(),
                start_s: 0.0,
                end_s: 5.0,
            },
            StageTimeWindow {
                stage_id: "run-b".into(),
                start_s: 10.0,
                end_s: 15.0,
            },
        ];
        let schedule = build_time_event_schedule(&drives, &stages, &[], 1e-12);
        assert_eq!(schedule.times_s, vec![10.0, 11.0, 12.0, 15.0]);
    }

    #[test]
    fn events_and_output_times_are_sorted_and_deduplicated() {
        let drives = vec![pulse(
            FieldTimeOriginIR::Absolute,
            DriveActivationIR::AllTimeEvolution {},
        )];
        let stages = vec![StageTimeWindow {
            stage_id: "run".into(),
            start_s: 0.0,
            end_s: 3.0,
        }];
        let schedule = build_time_event_schedule(&drives, &stages, &[1.0 + 1e-14, 2.5], 1e-12);
        assert_eq!(schedule.times_s, vec![0.0, 1.0, 2.0, 2.5, 3.0]);
    }

    #[test]
    fn cap_step_lands_exactly_on_next_event() {
        let capped = cap_timestep_to_next_event(0.8, 0.5, &[1.0, 2.0], 1e-12);
        assert_eq!(0.8 + capped, 1.0);
        assert_eq!(
            cap_timestep_to_next_event(1.0, 0.5, &[1.0, 2.0], 1e-12),
            0.5
        );
    }

    #[test]
    fn resolved_stage_schedule_contains_waveform_and_exact_output_events() {
        let drives = vec![pulse(
            FieldTimeOriginIR::StageLocal,
            DriveActivationIR::StageIds {
                stage_ids: vec!["run".into()],
            },
        )];
        let outputs = vec![OutputIR::Scalar {
            name: "mx".into(),
            every_seconds: 0.75,
        }];
        let schedule = build_resolved_stage_event_schedule_with_origin(
            &drives,
            &[],
            10.0,
            10.0,
            13.0,
            &outputs,
            1e-12,
        );
        assert_eq!(
            schedule.times_s,
            vec![10.0, 10.75, 11.0, 11.5, 12.0, 12.25, 13.0]
        );
    }

    #[test]
    fn resumed_segment_keeps_original_stage_local_waveform_events() {
        let drives = vec![pulse(
            FieldTimeOriginIR::StageLocal,
            DriveActivationIR::AllTimeEvolution {},
        )];
        let schedule = build_resolved_stage_event_schedule_with_origin(
            &drives,
            &[],
            10.5,
            10.0,
            13.0,
            &[],
            1e-12,
        );
        assert_eq!(schedule.times_s, vec![10.5, 11.0, 12.0, 13.0]);
    }

    #[test]
    fn solved_antenna_pulse_contributes_resume_events() {
        let basis = ResolvedSolvedAntennaDriveBasisIR {
            drive: fullmag_ir::SolvedAntennaDriveIR {
                id: "antenna-drive".into(),
                name: "Antenna drive".into(),
                projection_ref: "projection".into(),
                port_mode_id: "port".into(),
                peak_current_a: 1.0,
                waveform: TimeDependenceIR::Pulse {
                    t_on: 1.0,
                    t_off: 2.0,
                },
                bandwidth_declaration: None,
                time_origin: FieldTimeOriginIR::StageLocal,
                activation: DriveActivationIR::AllTimeEvolution {},
            },
            solution_id: "solution".into(),
            source_object_id: "antenna".into(),
            field_xyz_apm_per_a: vec![[1.0, 0.0, 0.0]],
            projection_signature: "verified".into(),
        };
        let schedule = build_resolved_stage_event_schedule_with_origin(
            &[],
            &[basis],
            10.5,
            10.0,
            13.0,
            &[],
            1e-12,
        );
        assert_eq!(schedule.times_s, vec![10.5, 11.0, 12.0, 13.0]);
    }

    #[test]
    fn auto_sampling_resolved_5ghz_clock_lands_on_ticks_and_stage_boundary() {
        let sample_period_s = 1.0 / 13.0e9;
        let outputs = vec![OutputIR::Field {
            name: "m".into(),
            every_seconds: sample_period_s,
        }];

        let schedule = build_resolved_stage_event_schedule_with_origin(
            &[],
            &[],
            0.0,
            0.0,
            4.0 * sample_period_s,
            &outputs,
            1e-24,
        );

        assert_eq!(
            schedule.times_s,
            vec![
                0.0,
                sample_period_s,
                2.0 * sample_period_s,
                3.0 * sample_period_s,
                4.0 * sample_period_s,
            ]
        );
    }

    #[test]
    fn direct_minimizer_skips_physical_time_event_materialization() {
        let outputs = vec![OutputIR::Scalar {
            name: "mx".into(),
            every_seconds: 0.5e-12,
        }];
        let schedule = build_native_fem_stage_event_schedule(
            &[],
            &[],
            &TimeStageContextIR::default(),
            1.0,
            &outputs,
            false,
        );
        assert!(schedule.is_none());
    }

    #[test]
    fn native_fem_events_use_run_start_for_outputs_and_waveform_origin_for_drives() {
        let stage = TimeStageContextIR {
            start_time_s: 10.0,
            waveform_origin_time_s: Some(9.25),
            ..Default::default()
        };
        let drives = [pulse(
            FieldTimeOriginIR::StageLocal,
            DriveActivationIR::AllTimeEvolution {},
        )];
        let outputs = [OutputIR::Scalar {
            name: "my".into(),
            every_seconds: 0.75,
        }];
        let schedule = build_native_fem_stage_event_schedule(
            &drives,
            &[],
            &stage,
            2.0,
            &outputs,
            true,
        )
        .expect("native FEM Run has a physical event schedule");
        assert_eq!(schedule.times_s, [10.0, 10.25, 10.75, 11.25, 11.5, 12.0]);
    }

    #[test]
    fn resumed_fixed_fem_events_keep_the_original_grid() {
        let stage = TimeStageContextIR {
            start_time_s: 166.5,
            output_origin_time_s: Some(0.0),
            waveform_origin_time_s: Some(100.0),
            ..Default::default()
        };
        let outputs = [OutputIR::Scalar {
            name: "mx".into(),
            every_seconds: 8.0,
        }];
        let events = build_native_fem_stage_event_schedule(&[], &[], &stage, 13.5, &outputs, true)
            .expect("resumed FEM run");
        assert_eq!(events.times_s, [166.5, 168.0, 176.0, 180.0]);
    }

    #[test]
    fn unbounded_llg_relaxation_does_not_materialize_infinite_periodic_outputs() {
        let outputs = vec![OutputIR::Scalar {
            name: "mx".into(),
            every_seconds: 1.0e-14,
        }];

        let schedule = build_native_fem_stage_event_schedule(
            &[],
            &[],
            &TimeStageContextIR::default(),
            f64::INFINITY,
            &outputs,
            true,
        )
        .expect("LLG relaxation keeps a finite event schedule");

        assert_eq!(schedule.times_s, vec![0.0]);
    }

    #[test]
    fn discontinuity_schedule_excludes_stage_boundaries_and_is_exact() {
        let drives = vec![pulse(
            FieldTimeOriginIR::StageLocal,
            DriveActivationIR::AllTimeEvolution {},
        )];
        assert_eq!(
            resolved_stage_drive_discontinuities_with_origin(&drives, &[], 10.0, 10.0, 13.0, 1e-12,),
            vec![11.0, 12.0]
        );
    }

    #[test]
    fn time_expression_events_remain_absolute_and_are_not_coalesced() {
        let first = 0.4e-12;
        let second = first + 5.0e-19;
        let expression = fullmag_ir::TimeExpressionIR {
            source: "heaviside(t - first) - heaviside(t - second)".into(),
            constants: Default::default(),
            event_times_s: vec![first, second, 2.0e-12],
        };
        let mut schedule = TimeEventSchedule {
            times_s: vec![0.0, 1.0e-12],
        };

        extend_absolute_time_expression_events(
            &mut schedule,
            Some(&expression),
            0.0,
            1.0e-12,
        );

        assert_eq!(schedule.times_s, vec![0.0, first, second, 1.0e-12]);
        assert_eq!(
            cap_timestep_to_next_event(0.0, 0.8e-12, &schedule.times_s, 0.0),
            first
        );
    }
}
