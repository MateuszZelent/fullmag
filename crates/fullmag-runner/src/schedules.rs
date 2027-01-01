//! Output scheduling: decides when scalar/field outputs are due.

use fullmag_ir::OutputIR;
use fullmag_quantities::QuantityShape;

use crate::types::RunError;

pub(crate) const OUTPUT_TIME_TOLERANCE: f64 = 1e-18;

#[derive(Debug, Clone)]
pub(crate) struct OutputSchedule {
    pub name: String,
    pub every_seconds: f64,
    pub next_time: f64,
    pub last_sampled_time: Option<f64>,
}

pub(crate) fn require_resolved_periodic_outputs(outputs: &[OutputIR]) -> Result<(), String> {
    let unresolved = outputs.iter().find_map(|output| match output {
        OutputIR::FieldAuto { name, .. } | OutputIR::ScalarAuto { name, .. } => Some(name),
        _ => None,
    });
    if let Some(name) = unresolved {
        return Err(format!(
            "output '{name}' has unresolved automatic sampling; the planner must resolve it before runtime dispatch"
        ));
    }
    Ok(())
}

fn require_resolved_periodic_outputs_for_runtime(outputs: &[OutputIR]) -> Result<(), RunError> {
    require_resolved_periodic_outputs(outputs).map_err(|message| RunError { message })
}

pub(crate) fn collect_scalar_schedules(
    outputs: &[OutputIR],
) -> Result<Vec<OutputSchedule>, RunError> {
    require_resolved_periodic_outputs_for_runtime(outputs)?;
    let mut schedules = Vec::new();
    for output in outputs {
        if let OutputIR::Scalar {
            name,
            every_seconds,
        }
        | OutputIR::ScalarResolvedAuto {
            name,
            every_seconds,
            ..
        } = output
        {
            if !matches!(
                name.as_str(),
                "E_ex"
                    | "E_demag"
                    | "E_ext"
                    | "E_drive"
                    | "E_ani"
                    | "E_dmi"
                    | "E_rotated_dmi"
                    | "E_mel"
                    | "E_el"
                    | "E_kin_el"
                    | "E_elec"
                    | "H_piezo"
                    | "E_total"
                    | "max_u"
                    | "max_sigma_vm"
                    | "elastic_residual_norm"
                    | "gauss_residual_norm"
                    | "time"
                    | "step"
                    | "solver_dt"
                    | "mx"
                    | "my"
                    | "mz"
                    | "max_dm_dt"
                    | "max_h_eff"
                    | "mtj_resistance"
                    | "mtj_conductance"
                    | "mtj_voltage"
                    | "mtj_current"
                    | "mtj_tmr"
                    | "mtj_joule_power"
                    | "mtj_breakdown_ratio"
                    | "spin_diode_rectified_voltage"
                    | "spin_diode_in_phase"
                    | "spin_diode_quadrature"
                    | "spin_diode_sensitivity"
                    | "vortex_core_state"
                    | "vortex_core_local_energy"
                    | "vortex_core_x_m"
                    | "vortex_core_y_m"
                    | "vortex_core_polarity"
                    | "vortex_core_chirality"
                    | "vortex_core_radius_m"
            ) {
                return Err(RunError {
                    message: format!("scalar output '{}' is not executable in Phase 1", name),
                });
            }
            schedules.push(OutputSchedule {
                name: name.clone(),
                every_seconds: *every_seconds,
                next_time: 0.0,
                last_sampled_time: None,
            });
        }
    }
    Ok(schedules)
}

/// Returns `true` if the given field name corresponds to a vector or
/// spatial-scalar quantity in the canonical catalog.  Used to validate
/// output schedule requests.
fn is_supported_field_quantity(name: &str) -> bool {
    fullmag_quantities::quantity_spec(name).is_some_and(|spec| {
        matches!(
            spec.shape,
            QuantityShape::VectorField | QuantityShape::TensorField | QuantityShape::SpatialScalar
        )
    })
}

pub(crate) fn collect_field_schedules(
    outputs: &[OutputIR],
) -> Result<Vec<OutputSchedule>, RunError> {
    require_resolved_periodic_outputs_for_runtime(outputs)?;
    let mut schedules = Vec::new();
    for output in outputs {
        match output {
            OutputIR::Field {
                name,
                every_seconds,
            }
            | OutputIR::FieldResolvedAuto {
                name,
                every_seconds,
                ..
            } => {
                if !is_supported_field_quantity(name) {
                    return Err(RunError {
                        message: format!(
                            "field output '{}' is not a recognized vector/spatial quantity",
                            name
                        ),
                    });
                }
                schedules.push(OutputSchedule {
                    name: name.clone(),
                    every_seconds: *every_seconds,
                    next_time: 0.0,
                    last_sampled_time: None,
                });
            }
            OutputIR::Snapshot {
                field,
                component,
                every_seconds,
                ..
            } => {
                if !is_supported_field_quantity(field) {
                    return Err(RunError {
                        message: format!(
                            "snapshot field '{}' is not a recognized vector/spatial quantity",
                            field
                        ),
                    });
                }
                // For component-specific snapshots, qualify the name (e.g. "m.z").
                // For "3D", use the raw field name — identical to SaveField behaviour.
                let schedule_name = if component == "3D" {
                    field.clone()
                } else {
                    format!("{}.{}", field, component)
                };
                schedules.push(OutputSchedule {
                    name: schedule_name,
                    every_seconds: *every_seconds,
                    next_time: 0.0,
                    last_sampled_time: None,
                });
            }
            _ => {} // Scalar — handled by collect_scalar_schedules
        }
    }
    Ok(schedules)
}

/// Stage autosave must accept snapshots already admitted by the solver output clock.
pub(crate) fn autosave_time_tolerance(period_s: f64) -> f64 {
    (period_s.abs() * 1e-9).max(OUTPUT_TIME_TOLERANCE)
}

/// The duration may be positive but too small to increment a resumed clock.
pub(crate) fn mechanical_stage_end(
    start: f64,
    duration: f64,
    relaxation: bool,
) -> Result<f64, RunError> {
    // Existing relaxation plans may stop on convergence or a maximum step count.
    if relaxation && duration == f64::INFINITY && start.is_finite() {
        return Ok(duration);
    }
    let end = start + duration;
    if !end.is_finite() || duration < 0.0 || (duration > 0.0 && end <= start) {
        return Err(RunError {
            message: format!("invalid mechanical duration {duration} s at {start} s"),
        });
    }
    Ok(end)
}

/// The integer counter is local to one uninterrupted run of equal accepted
/// steps. An event or a restored time starts a new segment, independent of
/// the execution counter and of the periodic output cursor.
#[derive(Default)]
pub(crate) struct MechanicalGrid {
    origin: f64,
    dt: f64,
    steps: u64,
}

impl MechanicalGrid {
    pub(crate) fn advance(&mut self, time: f64, dt: f64, reported: f64, end: f64) -> f64 {
        if reported == end || reported != time + dt {
            *self = Self::default();
            return reported;
        }
        if self.dt != dt || time != (self.steps as f64).mul_add(dt, self.origin) {
            self.origin = time;
            self.dt = dt;
            self.steps = 0;
        }
        self.steps += 1;
        let anchored = (self.steps as f64).mul_add(dt, self.origin);
        if anchored > time && anchored.is_finite() {
            anchored.min(end)
        } else {
            *self = Self::default();
            reported
        }
    }
}

/// A femtosecond can be a complete elastic stage. Never use an output
/// scheduling tolerance to decide whether to integrate the final interval.
pub(crate) fn next_elastic_step(
    time: f64,
    end: f64,
    nominal: f64,
) -> Result<Option<(f64, f64)>, RunError> {
    let remaining = end - time;
    if remaining <= 0.0 {
        return Ok(None);
    }
    let rounding = mechanical_roundoff(time, end, nominal);
    // Keep an exact nominal step below the subcycling cap even when subtracting
    // two timestamps yields an interval one ulp larger than the cap.
    let dt = remaining.min(nominal);
    let next_time = if remaining <= nominal + rounding { end } else { time + dt };
    if !remaining.is_finite() || !nominal.is_finite() || time + dt <= time {
        return Err(RunError {
            message: format!("elastic time step {dt} s cannot advance the clock at {time} s"),
        });
    }
    Ok(Some((dt, next_time)))
}

fn mechanical_roundoff(time: f64, end: f64, interval: f64) -> f64 {
    (64.0 * f64::EPSILON * time.abs().max(end.abs())).min(1e-9 * interval)
}

/// An integrator can return its own accepted timestamp. Check for progress
/// before rounding its endpoint, even for durations far below the initial dt.
pub(crate) fn accepted_mechanical_time(
    previous: f64,
    reported: f64,
    accepted_dt: f64,
    end: f64,
) -> Result<f64, RunError> {
    if !previous.is_finite() || !reported.is_finite() || reported <= previous
        || !accepted_dt.is_finite() || accepted_dt <= 0.0 || end.is_nan() || end <= previous
    {
        return Err(RunError {
            message: format!(
                "invalid accepted mechanical clock {previous} -> {reported} s (dt {accepted_dt} s, end {end} s)"
            ),
        });
    }
    if (reported - end).abs() <= mechanical_roundoff(reported, end, accepted_dt) {
        return Ok(end);
    }
    if reported > end {
        return Err(RunError {
            message: format!("accepted mechanical time {reported} s exceeds the requested end {end} s"),
        });
    }
    Ok(reported)
}

pub(crate) fn elastic_due_through(time: f64, period: f64) -> f64 {
    time + mechanical_roundoff(time, time, period)
}

/// Only RK45 may attempt a positive subminimum interval at a physical
/// stage end. An interior forcing event must never be crossed by rounding
/// a clipped step back up to the controller minimum.
pub(crate) fn check_mechanical_interval(
    plan: &fullmag_ir::FdmPlanIR,
    time: f64,
    dt: f64,
    at_stage_end: bool,
) -> Result<(), RunError> {
    let Some(policy) = &plan.adaptive_timestep else { return Ok(()) };
    let rk45 = plan.integrator == Some(fullmag_ir::IntegratorChoice::Rk45);
    if dt < policy.dt_min && !(rk45 && at_stage_end) {
        let method = if rk45 { "RK45" } else { "RK23" };
        return Err(RunError {
            message: format!(
                "mechanical {method} interval {dt} s is below dt_min {} s at {time} s",
                policy.dt_min,
            ),
        });
    }
    Ok(())
}

/// Finite coupled stages use the same clipping as pure mechanics. An unbounded
/// relaxation still needs a finite, strictly advancing trial at every iteration.
pub(crate) fn next_coupled_step(
    time: f64,
    end: f64,
    nominal: f64,
) -> Result<Option<(f64, f64)>, RunError> {
    if end == f64::INFINITY {
        let next = mechanical_stage_end(time, nominal, false)?;
        if nominal <= 0.0 {
            return Err(RunError { message: "non-positive coupled relaxation step".into() });
        }
        Ok(Some((nominal, next)))
    } else {
        next_elastic_step(time, end, nominal)
    }
}

/// A rejected partial endpoint must never expand to dt_min on retry.
pub(crate) fn reduced_mechanical_step(
    time: f64,
    rejected_dt: f64,
    retry_dt: f64,
) -> Result<(f64, f64), RunError> {
    let next_time = time + retry_dt;
    if !next_time.is_finite() || next_time <= time || retry_dt >= rejected_dt {
        return Err(RunError {
            message: format!(
                "rejected coupled step {rejected_dt} s cannot be reduced to {retry_dt} s at {time} s"
            ),
        });
    }
    Ok((retry_dt, next_time))
}

/// Return the first future deadline without walking through skipped periods.
/// At a large resumed time one period may be smaller than the clock resolution.
pub(crate) fn deadline_after(next: f64, period: f64, through: f64) -> f64 {
    if period <= 0.0 {
        return f64::INFINITY;
    }
    let intervals = ((through - next) / period).floor();
    let candidate = (intervals + 1.0).mul_add(period, next);
    if candidate.is_finite() && candidate > through {
        return candidate;
    }
    // A quotient just below an integral number of periods can round down by one.
    if candidate.is_finite() && candidate + period > through {
        return candidate + period;
    }
    through.next_up()
}

/// Producers and stage autosave must admit the same accepted states.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FieldScheduleClock {
    Solver,
    Mechanics(f64),
    // Keep the absolute stage origin across pauses. Interactive times are relative to the segment.
    // `resumed_at` is the absolute start of a resumed segment whose earlier samples are stored.
    Fem { origin: f64, offset: f64, end: f64, resumed_at: Option<f64> },
}

impl FieldScheduleClock {
    pub(crate) fn for_mechanics(active: bool) -> Self {
        if active { Self::Mechanics(0.0) } else { Self::Solver }
    }

    pub(crate) fn at_origin(self, origin_s: f64) -> Self {
        match self {
            Self::Solver => Self::Solver,
            Self::Mechanics(_) => Self::Mechanics(origin_s),
            Self::Fem { .. } => self,
        }
    }

    pub(crate) fn is_mechanical(self) -> bool {
        matches!(self, Self::Mechanics(_))
    }

    pub(crate) fn for_fdm(plan: &fullmag_ir::FdmPlanIR) -> Self {
        // Both the legacy uniform and the material-resolved prescribed loads
        // change magnetic observables even without evolving the displacement.
        Self::for_mechanics(plan.elastodynamics.is_some() || plan.mel_uniform_strain.is_some())
    }

    pub(crate) fn for_fem(plan: &fullmag_ir::FemPlanIR, end: f64) -> Self {
        let origin = plan.time_stage.output_origin_time_s();
        if plan.relaxation.is_some() {
            Self::Solver
        } else if plan.mechanics.is_some() || plan.magnetoelastic.is_some() {
            Self::Mechanics(origin)
        } else if plan.time_stage.study_kind == fullmag_ir::StudyKindIR::TimeEvolution {
            let start = plan.time_stage.start_time_s;
            Self::Fem { origin, offset: 0.0, end, resumed_at: (start > origin).then_some(start) }
        } else {
            Self::Solver
        }
    }

    /// Return the clock of a live segment with times relative to `start`.
    /// `start` is after `origin` only when the stage resumes after a pause.
    #[cfg(any(feature = "fem-gpu", test))]
    pub(crate) fn live_fem_segment(origin: f64, start: f64, end: f64) -> Self {
        Self::Fem {
            origin,
            offset: start,
            end,
            resumed_at: (start > origin).then_some(start),
        }
    }

    pub(crate) fn is_resumed(self) -> bool {
        matches!(self, Self::Fem { resumed_at: Some(_), .. })
    }

    /// Return the first deadline of this segment. A new stage samples at `start`.
    /// A resumed one waits for the next tick, also after a pause exactly on a tick.
    pub(crate) fn first_deadline(self, start: f64, period: f64) -> f64 {
        match self {
            Self::Fem { offset, resumed_at: Some(at), .. } => {
                self.next_deadline(start, period, self.due_through(at - offset, period))
            }
            _ => start,
        }
    }

    pub(crate) fn output_due(self, schedule: &OutputSchedule, time_s: f64) -> bool {
        match self {
            Self::Solver => is_due(time_s, schedule.next_time),
            _ => self.due_through(time_s, schedule.every_seconds) >= schedule.next_time,
        }
    }

    pub(crate) fn advance_outputs(self, schedules: &mut [OutputSchedule], time_s: f64) {
        if self == Self::Solver {
            advance_due_schedules(schedules, time_s);
            return;
        }
        for schedule in schedules {
            if self.advance_autosave_if_due(&mut schedule.next_time, schedule.every_seconds, time_s) {
                schedule.last_sampled_time = Some(time_s);
            }
        }
    }

    pub(crate) fn due_through(self, time_s: f64, period_s: f64) -> f64 {
        match self {
            Self::Solver => time_s + autosave_time_tolerance(period_s),
            Self::Mechanics(_) => elastic_due_through(time_s, period_s),
            Self::Fem { offset, .. } => crate::time_events::physical_time_upper_bound(time_s + offset) - offset,
        }
    }

    pub(crate) fn next_deadline(self, cursor: f64, period: f64, through: f64) -> f64 {
        let origin = match self {
            Self::Solver => return deadline_after(cursor, period, through),
            Self::Mechanics(origin) => origin,
            Self::Fem { origin, offset, .. } => origin - offset,
        };
        if period <= 0.0 {
            return f64::INFINITY;
        }
        let intervals = ((through - origin) / period).floor();
        // Division can round across an integral quotient in either direction.
        // Each candidate is relative to the original grid, even after coalescing.
        for n in [intervals, intervals + 1.0, intervals + 2.0] {
            let at = if let Self::Fem { origin, offset, end, .. } = self {
                // Match the separate multiply and add in the FEM event schedule.
                let tick = origin + n * period;
                // Group the terminal tick first to avoid applying the tolerance twice.
                let target = if tick > origin && tick < end
                    && crate::time_events::same_physical_time(tick, end)
                {
                    end
                } else {
                    tick
                };
                target - offset
            } else {
                n.mul_add(period, origin)
            };
            if at.is_finite() && at > through {
                return at;
            }
        }
        through.next_up()
    }

    pub(crate) fn advance_autosave_if_due(
        self,
        next: &mut f64,
        period_s: f64,
        time_s: f64,
    ) -> bool {
        let through = self.due_through(time_s, period_s);
        if through < *next {
            return false;
        }
        *next = self.next_deadline(*next, period_s, through);
        true
    }
}

pub(crate) fn is_due(current_time: f64, next_time: f64) -> bool {
    current_time + OUTPUT_TIME_TOLERANCE >= next_time
}

pub(crate) fn same_time(lhs: f64, rhs: f64) -> bool {
    (lhs - rhs).abs() <= OUTPUT_TIME_TOLERANCE
}

pub(crate) fn advance_due_schedules(schedules: &mut [OutputSchedule], current_time: f64) {
    for schedule in schedules {
        if is_due(current_time, schedule.next_time) {
            // A resumed cursor can lag the stage by trillions of periods.
            // Retain the ordinary single addition on an uninterrupted grid.
            let next = schedule.next_time + schedule.every_seconds;
            schedule.next_time = if is_due(current_time, next) {
                deadline_after(
                    schedule.next_time,
                    schedule.every_seconds,
                    current_time + OUTPUT_TIME_TOLERANCE,
                )
            } else {
                next
            };
            schedule.last_sampled_time = Some(current_time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::SamplingPeriodPolicyIR;

    #[test]
    fn dmi_energy_and_rotated_component_can_be_scheduled_together() {
        let period = 1.0e-15;
        let outputs = ["E_total", "E_dmi", "E_rotated_dmi"].map(|name| OutputIR::Scalar {
            name: name.into(),
            every_seconds: period,
        });
        let schedules = collect_scalar_schedules(&outputs).expect("catalogued DMI energies");
        assert_eq!(
            schedules.iter().map(|schedule| schedule.name.as_str()).collect::<Vec<_>>(),
            ["E_total", "E_dmi", "E_rotated_dmi"]
        );
        assert!(schedules.iter().all(|schedule| {
            schedule.every_seconds == period
                && schedule.next_time == 0.0
                && schedule.last_sampled_time.is_none()
        }));
    }

    #[test]
    fn finite_strain_tensor_fields_are_accepted_by_field_schedules() {
        let period = 1.0e-12;
        let outputs = ["gl_strain", "pk1_stress", "pk2_stress"].map(|name| OutputIR::Field {
            name: name.into(),
            every_seconds: period,
        });
        let schedules = collect_field_schedules(&outputs)
            .expect("finite-strain output quantities are in the canonical catalog");
        assert_eq!(
            schedules
                .iter()
                .map(|schedule| schedule.name.as_str())
                .collect::<Vec<_>>(),
            ["gl_strain", "pk1_stress", "pk2_stress"]
        );
        assert!(
            schedules
                .iter()
                .all(|schedule| schedule.every_seconds == period)
        );
    }

    #[test]
    fn fem_samples_follow_the_stage_grid_and_reject_an_early_terminal_step() {
        let period = 1.5e-12;
        let start = 40e-12;
        for offset in [0.0, start] {
            let origin = start - offset;
            let clock = FieldScheduleClock::Fem { origin: start, offset, end: start + 1000.0 * period, resumed_at: None };
            let mut field = OutputSchedule {
                name: "m".into(),
                every_seconds: period,
                next_time: origin,
                last_sampled_time: None,
            };
            clock.advance_outputs(std::slice::from_mut(&mut field), origin);
            assert!(!clock.output_due(&field, origin + 0.522e-12));
            for index in 1..=1000 {
                let tick = start + index as f64 * period;
                let early = tick.next_down().next_down().next_down() - offset;
                assert!(!clock.output_due(&field, early));
                assert!(clock.output_due(&field, tick.next_down().next_down() - offset));
                clock.advance_outputs(std::slice::from_mut(&mut field), tick - offset);
            }
        }
        let clock = FieldScheduleClock::Fem { origin: 0.0, offset: 0.0, end: 2e-9, resumed_at: None };
        let mut next = 0.0;
        for i in 0..100 {
            assert!(clock.advance_autosave_if_due(&mut next, 20e-12, i as f64 * 20e-12));
        }
        assert!(!clock.advance_autosave_if_due(&mut next, 20e-12, 1.9999999999999976e-9));
        assert!(clock.advance_autosave_if_due(&mut next, 20e-12, 2e-9));
    }

    #[test]
    fn a_resumed_fem_segment_starts_at_the_next_tick_of_the_original_grid() {
        let mut plan = fullmag_ir::FemPlanIR::default();
        plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
        plan.time_stage.start_time_s = 40e-12;
        let period = 8e-12;
        let first = |plan: &fullmag_ir::FemPlanIR| {
            let clock = FieldScheduleClock::for_fem(plan, 400e-12);
            (clock.is_resumed(), clock.first_deadline(plan.time_stage.start_time_s, period))
        };
        assert_eq!(first(&plan), (false, 40e-12));
        plan.time_stage.output_origin_time_s = Some(40e-12);
        assert_eq!(first(&plan), (false, 40e-12));
        // The grid has ticks at 40 + 160 = 200 ps and at 208 ps.
        for (start, tick) in [(198.5e-12, 20.0), (200e-12, 21.0), (200.5e-12, 21.0)] {
            plan.time_stage.start_time_s = start;
            assert_eq!(first(&plan), (true, 40e-12 + tick * period));
        }
    }

    #[test]
    fn mechanical_field_clock_rejects_early_samples_on_resumed_runs() {
        let origin = 5e-12;
        let period = 10e-12;
        let mut next = origin;
        let clock = FieldScheduleClock::Mechanics(origin);
        assert!(clock.advance_autosave_if_due(&mut next, period, origin));
        assert_eq!(next, origin + period);
        assert!(!clock.advance_autosave_if_due(&mut next, period, origin + period - 0.5e-15));
        assert!(clock.advance_autosave_if_due(&mut next, period, origin + period));
        assert_eq!(next, 2.0_f64.mul_add(period, origin));
    }

    #[test]
    fn coupled_fdm_segment_preserves_clipped_steps_and_the_restored_cursor() {
        for (dt, steps) in [(1.2e-12_f64, 850_u64), (0.6e-12, 2_900), (3.75e-14, 2_900)] {
            let origin = 2.25 * dt;
            let period = 4.0 * dt;
            let clock = FieldScheduleClock::Mechanics(origin);
            let mut grid = MechanicalGrid::default();
            let mut time = 2.0 * dt;
            let end = (steps as f64).mul_add(dt, origin);
            let clipped = origin - time;
            time = grid.advance(time, clipped, time + clipped, end);
            assert_eq!(time, origin);
            let mut next = origin;
            for step in 0..=steps {
                let due = clock.advance_autosave_if_due(&mut next, period, time);
                assert_eq!(due, step % 4 == 0, "sample at {step} of {steps}");
                if step == steps {
                    break;
                }
                if step == 601 {
                    // Simulate restoring an older clock just outside the original lattice.
                    time = time.next_down();
                    grid = MechanicalGrid::default();
                    assert!(next > time);
                }
                let (h, target) = next_elastic_step(time, end, dt).unwrap().unwrap();
                assert!(h > 0.0);
                time = grid.advance(time, h, target, end);
            }
            assert_eq!(time, end);
            assert!(next_elastic_step(time, end, dt).unwrap().is_none());
        }
    }

    #[test]
    fn coupled_fdm_long_fixed_grid_ends_on_the_requested_update() {
        for (dt, end, steps) in [
            (1.2e-12, 1.02e-9, 850_u64),
            (0.6e-12, 1.74e-9, 2_900),
            (1.0e-14, 1.0e-9, 100_000),
        ] {
            let mut t = 0.0;
            let mut grid = MechanicalGrid::default();
            for step in 0..steps {
                let (h, next) = next_elastic_step(t, end, dt).unwrap().unwrap();
                assert!(h > 0.0 && h <= dt && next > t, "step {step}");
                t = grid.advance(t, h, next, end);
            }
            assert_eq!(t, end, "unexpected final interval after {steps} steps");
            assert!(next_elastic_step(t, end, dt).unwrap().is_none());
        }
    }

    #[test]
    fn coupled_fdm_long_periodic_grid_keeps_the_stage_origin() {
        let period = 4.8e-12_f64;
        let edge = 3.0 * period;
        // The quotient of the preceding float and the period rounds to 3.
        let before = edge.next_down();
        assert_eq!(FieldScheduleClock::Mechanics(0.0).next_deadline(0.0, period, before), edge);
        assert_eq!(FieldScheduleClock::Solver.next_deadline(0.0, period, before), 4.0 * period);
        for (origin, period) in [(0.0, 4.8e-12), (1.0e-9, 6.0e-12), (0.0, 6e-22)] {
            let clock = FieldScheduleClock::Mechanics(origin);
            let mut next = origin;
            for n in 0..20_000 {
                let time = (n as f64).mul_add(period, origin);
                assert!(clock.advance_autosave_if_due(&mut next, period, time), "missed {n}");
                assert!(!clock.advance_autosave_if_due(&mut next, period, time));
                assert_eq!(next, ((n + 1) as f64).mul_add(period, origin), "deadline {n}");
            }
        }
    }

    #[test]
    fn coupled_fdm_clock_retains_short_deadlines_and_rejects_early_fields() {
        let clock = FieldScheduleClock::Mechanics(0.0);
        for period in [2.0e-22, 1.0e-15, 1.0e-11] {
            let mut next = 0.0;
            assert!(clock.advance_autosave_if_due(&mut next, period, 0.0));
            assert_eq!(next, period);
            assert!(!clock.advance_autosave_if_due(&mut next, period, 0.75 * period));
            assert!(clock.advance_autosave_if_due(&mut next, period, period));
            assert_eq!(next, 2.0 * period);
            assert!(!clock.advance_autosave_if_due(&mut next, period, period));
            assert!(clock.advance_autosave_if_due(&mut next, period, 3.5 * period));
            assert_eq!(next, 4.0 * period);
        }
        // A restart time can exceed the period by more than 2^53.
        assert!(deadline_after(1.0, 1e-22, 1.0) > 1.0);
    }

    #[test]
    fn coupled_fdm_outputs_follow_their_own_periods_after_coalescing() {
        let dt = 1e-22;
        let clock = FieldScheduleClock::Mechanics(0.0);
        let mut schedules = [2.0 * dt, 3.0 * dt].map(|period| OutputSchedule {
            name: "m".into(),
            every_seconds: period,
            next_time: 0.0,
            last_sampled_time: None,
        });
        for (i, expected) in [(0, [true, true]), (1, [false, false]), (2, [true, false]),
                              (3, [false, true]), (10, [true, true]), (11, [false, false]),
                              (12, [true, true])] {
            let time = i as f64 * dt;
            assert_eq!(schedules.each_ref().map(|s| clock.output_due(s, time)), expected);
            clock.advance_outputs(&mut schedules, time);
            assert!(schedules.iter().all(|s| !clock.output_due(s, time)));
        }
        // This would require 10^15 iterations with a period-at-a-time catch-up loop.
        let through = 1.0e-7;
        let next = deadline_after(0.0, dt, through);
        assert!(next > through && next - through <= 1.25 * dt);

        let start = 1.0e-9_f64;
        let period = start.next_up() - start;
        let mut resumed = [OutputSchedule {
            name: "m".into(),
            every_seconds: period,
            next_time: 0.0,
            last_sampled_time: None,
        }];
        advance_due_schedules(&mut resumed, start);
        assert_eq!(resumed[0].last_sampled_time, Some(start));
        assert_eq!(resumed[0].next_time, (start + OUTPUT_TIME_TOLERANCE).next_up());
        advance_due_schedules(&mut resumed, start);
        assert_eq!(resumed[0].next_time, (start + OUTPUT_TIME_TOLERANCE).next_up());
    }

    #[test]
    fn coupled_fdm_roundoff_applies_only_to_an_accepted_advance() {
        let dt = 1.0e-22_f64;
        assert_eq!(accepted_mechanical_time(0.0, dt, dt, dt.next_up()).unwrap(), dt.next_up());
        assert_eq!(accepted_mechanical_time(0.0, dt, dt, dt.next_down()).unwrap(), dt.next_down());
        assert!(accepted_mechanical_time(0.0, 0.0, dt, dt).is_err());
        assert!(accepted_mechanical_time(0.0, dt, 0.0, dt).is_err());
        assert!(accepted_mechanical_time(0.0, 2.0 * dt, dt, dt).is_err());
        assert_eq!(accepted_mechanical_time(0.0, dt, dt, f64::INFINITY).unwrap(), dt);
        // Being just one ulp shy of the end is significant on a large clock.
        let t = 1.0_f64;
        let h = t.next_up() - t;
        assert_eq!(accepted_mechanical_time(t, t + h, h, t + 2.0 * h).unwrap(), t + h);
    }

    #[test]
    fn coupled_fdm_step_never_grows_or_skips_a_short_interval_on_retry() {
        let dt = 1.0e-22;
        assert_eq!(mechanical_stage_end(0.0, dt, false).unwrap(), dt);
        assert_eq!(mechanical_stage_end(1.0, 0.0, false).unwrap(), 1.0);
        assert!(mechanical_stage_end(1.0, dt, false).is_err());
        assert!(mechanical_stage_end(0.0, f64::INFINITY, false).is_err());
        let unbounded = mechanical_stage_end(0.0, f64::INFINITY, true).unwrap();
        assert_eq!(next_coupled_step(0.0, unbounded, dt).unwrap(), Some((dt, dt)));
        assert!(next_coupled_step(1.0, unbounded, dt).is_err());
        assert_eq!(next_elastic_step(0.0, dt, dt).unwrap(), Some((dt, dt)));
        let (smaller, endpoint) = reduced_mechanical_step(0.0, dt, 0.5 * dt).unwrap();
        assert_eq!((smaller, endpoint), (0.5 * dt, 0.5 * dt));
        assert_eq!(next_elastic_step(endpoint, dt, dt).unwrap(), Some((smaller, dt)));
        assert!(reduced_mechanical_step(endpoint, smaller, dt).is_err());
        assert!(reduced_mechanical_step(endpoint, smaller, smaller).is_err());
        assert!(reduced_mechanical_step(1.0, 1e-15, dt).is_err());
    }

    #[test]
    fn finite_strain_steps_include_short_durations_and_partial_endpoints() {
        let short = 0.5e-15;
        assert_eq!(next_elastic_step(0.0, short, 1e-13).unwrap(), Some((short, short)));
        let end = 2.0e-13 + short;
        assert_eq!(
            next_elastic_step(2.0e-13, end, 1e-13).unwrap(),
            Some((end - 2.0e-13, end)),
        );
        let nominal = 6.860570571856875e-14;
        let last = 4.0 * nominal;
        let t = 3.0 * nominal;
        assert!(last - t > nominal);
        assert_eq!(next_elastic_step(t, last, nominal).unwrap(), Some((nominal, last)));
        assert_eq!(next_elastic_step(end, end, 1e-13).unwrap(), None);
        assert!(next_elastic_step(1.0, 2.0, 1e-21).is_err());
        let mut next = 0.0;
        for i in 0..=4 {
            let time = i as f64 * short;
            assert!(FieldScheduleClock::Mechanics(0.0).advance_autosave_if_due(
                &mut next, short, time,
            ));
            assert!(next > time && next <= time + 1.01 * short);
        }
    }

    #[test]
    fn auto_sampling_unresolved_output_is_rejected_before_schedule_collection() {
        let outputs = vec![OutputIR::FieldAuto {
            name: "m".into(),
            sample_period_policy: SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: fullmag_ir::AUTO_SINC_NYQUIST_GUARD_FACTOR,
            },
        }];

        let error = require_resolved_periodic_outputs(&outputs)
            .expect_err("unresolved automatic output must fail closed");

        assert!(error.contains("unresolved automatic sampling"));
    }

    #[test]
    fn scalar_schedules_accept_dmi_and_anisotropy_energies() {
        let outputs = vec![
            OutputIR::Scalar {
                name: "E_ani".into(),
                every_seconds: 1.0e-12,
            },
            OutputIR::Scalar {
                name: "E_dmi".into(),
                every_seconds: 1.0e-12,
            },
            OutputIR::Scalar {
                name: "E_rotated_dmi".into(),
                every_seconds: 1.0e-12,
            },
        ];

        let schedules = collect_scalar_schedules(&outputs)
            .expect("E_ani, E_dmi, and E_rotated_dmi must be accepted scalar schedules");
        let names: Vec<&str> = schedules.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["E_ani", "E_dmi", "E_rotated_dmi"]);
    }
}
