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
    let rounding = (64.0 * f64::EPSILON * end.abs().max(time.abs())).min(1e-9 * nominal);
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

pub(crate) fn elastic_due_through(time: f64, period: f64) -> f64 {
    time + (64.0 * f64::EPSILON * time.abs()).min(1e-9 * period)
}

pub(crate) fn mechanical_due_through(time_s: f64) -> f64 {
    time_s + 1e-15 * time_s.abs().max(1.0)
}

/// Clock used by a field producer to admit a sample and advance its next deadline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldScheduleClock {
    Solver,
    CpuMechanics,
    PureMechanics,
}

impl FieldScheduleClock {
    pub(crate) fn advance_autosave_if_due(
        self,
        next: &mut f64,
        period_s: f64,
        time_s: f64,
        first_sample: bool,
    ) -> bool {
        let through = match self {
            Self::Solver => time_s + autosave_time_tolerance(period_s),
            Self::CpuMechanics => mechanical_due_through(time_s),
            Self::PureMechanics => elastic_due_through(time_s, period_s),
        };
        if through < *next {
            return false;
        }
        // Mechanical producers anchor the first periodic deadline to the initialized state.
        let initial_mechanical = self != Self::Solver && first_sample && time_s == *next;
        *next += period_s;
        if !initial_mechanical {
            while *next <= through {
                *next += period_s;
            }
        }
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
        let mut advanced = false;
        while is_due(current_time, schedule.next_time) {
            schedule.next_time += schedule.every_seconds;
            advanced = true;
        }
        if advanced {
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
    fn mechanical_field_clocks_preserve_initial_and_distinct_catch_up_rules() {
        let origin = 5e-12;
        let period = 10e-12;
        let early = origin + period - 0.5e-15;
        let mut cpu = origin;
        let mut native = origin;
        for (next, clock) in [
            (&mut cpu, FieldScheduleClock::CpuMechanics),
            (&mut native, FieldScheduleClock::PureMechanics),
        ] {
            assert!(clock.advance_autosave_if_due(next, period, origin, true));
            assert_eq!(*next, origin + period);
        }
        assert!(FieldScheduleClock::CpuMechanics.advance_autosave_if_due(&mut cpu, period, early, false));
        assert!(!FieldScheduleClock::PureMechanics.advance_autosave_if_due(&mut native, period, early, false));
        assert!(FieldScheduleClock::PureMechanics.advance_autosave_if_due(&mut native, period, origin + period, false));
        assert_eq!(cpu, native);

        let sub_fs = 0.25e-15;
        let mut next = 0.0;
        assert!(FieldScheduleClock::PureMechanics.advance_autosave_if_due(&mut next, sub_fs, 0.0, true));
        assert_eq!(next, sub_fs);
        assert!(FieldScheduleClock::PureMechanics.advance_autosave_if_due(&mut next, sub_fs, sub_fs, false));
        assert_eq!(next, 2.0 * sub_fs);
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
            assert!(FieldScheduleClock::PureMechanics.advance_autosave_if_due(
                &mut next, short, time, i == 0,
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
