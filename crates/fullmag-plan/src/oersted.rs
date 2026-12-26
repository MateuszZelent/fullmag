use std::collections::BTreeSet;
use std::f64::consts::PI;

use fullmag_ir::{
    CurrentModuleIR, CurrentTransportModelIR, EnergyTermIR, FemMeshPartIR, FemMeshPartSelector,
    FemObjectSegmentIR, GeometryEntryIR, MeshIR, OerstedFieldModelIR, OerstedRealization,
    ProblemIR, ResolvedChargeTransportPlanIR, SpinTransportModeIR, TimeDependenceIR,
    TimeEnvelopeIR, TransportCouplingIR,
};

use crate::current_transport::ResolvedCurrentTransport;
use crate::error::PlanError;
use crate::geometry::{checked_fdm_grid_cost, FDM_GRID_ESTIMATED_BYTES_PER_CELL};
use crate::physics_graph::{
    physics_module_execution_enabled, physics_module_execution_enabled_at_sources,
};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedOerstedCylinder {
    pub current: f64,
    pub radius: f64,
    pub center: [f64; 3],
    pub axis: [f64; 3],
    pub time_dependence: Option<TimeDependenceIR>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedOerstedField {
    pub field_xyz: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ResolvedOerstedTerm {
    Cylinder(ResolvedOerstedCylinder),
    Field(ResolvedOerstedField),
    /// The field is derived after the named Ohmic/M2 charge solve.  It must
    /// never be materialized from a prescribed current during planning.
    SolvedCurrent {
        source: String,
        requested_realization: Option<OerstedRealization>,
    },
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn resolve_oersted_term(
    problem: &ProblemIR,
    term_index: usize,
    term: &EnergyTermIR,
    current_transports: &[ResolvedCurrentTransport],
) -> Result<Option<ResolvedOerstedCylinder>, PlanError> {
    if !oersted_execution_enabled(problem, term_index)? {
        return Ok(None);
    }
    match term {
        EnergyTermIR::OerstedCylinder {
            current,
            radius,
            center,
            axis,
            time_dependence,
            ..
        } => Ok(Some(ResolvedOerstedCylinder {
            current: *current,
            radius: *radius,
            center: *center,
            axis: *axis,
            time_dependence: time_dependence.clone(),
        })),
        EnergyTermIR::OerstedField {
            model: OerstedFieldModelIR::FromCurrentSolution,
            source,
            ..
        } => resolve_oersted_from_current_solution_cylinder(
            problem,
            term_index,
            source,
            current_transports,
        )
        .map(Some),
        _ => Ok(None),
    }
}

pub(crate) fn resolve_fem_oersted_term(
    problem: &ProblemIR,
    term_index: usize,
    term: &EnergyTermIR,
    current_transports: &[ResolvedCurrentTransport],
    charge_transport_plans: &[ResolvedChargeTransportPlanIR],
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
) -> Result<Option<ResolvedOerstedTerm>, PlanError> {
    if !oersted_execution_enabled(problem, term_index)? {
        return Ok(None);
    }
    match term {
        EnergyTermIR::OerstedCylinder {
            current,
            radius,
            center,
            axis,
            time_dependence,
            ..
        } => Ok(Some(ResolvedOerstedTerm::Cylinder(
            ResolvedOerstedCylinder {
                current: *current,
                radius: *radius,
                center: *center,
                axis: *axis,
                time_dependence: time_dependence.clone(),
            },
        ))),
        EnergyTermIR::OerstedField {
            model: OerstedFieldModelIR::FromCurrentSolution,
            source,
            realization,
            ..
        } => {
            if let Some(dynamic) = resolve_solved_current_source(
                problem,
                term_index,
                source,
                *realization,
                true,
                charge_transport_plans,
            )? {
                return Ok(Some(dynamic));
            }
            if let Some(requested) = *realization {
                if requested != OerstedRealization::BiotSavartMidpoint {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "energy_terms[{term_index}] oersted_field realization '{requested:?}' requires FEM solved-current transport; prescribed current density supports only biot_savart_midpoint"
                        )],
                    });
                }
            }
            resolve_fem_oersted_from_current_solution(
                problem,
                term_index,
                source,
                current_transports,
                mesh,
                object_segments,
                mesh_parts,
            )
            .map(Some)
        }
        _ => Ok(None),
    }
}

pub(crate) fn resolve_fdm_oersted_term(
    problem: &ProblemIR,
    term_index: usize,
    term: &EnergyTermIR,
    current_transports: &[ResolvedCurrentTransport],
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    active_mask: Option<&[bool]>,
) -> Result<Option<ResolvedOerstedTerm>, PlanError> {
    if !oersted_execution_enabled(problem, term_index)? {
        return Ok(None);
    }
    match term {
        EnergyTermIR::OerstedCylinder {
            current,
            radius,
            center,
            axis,
            time_dependence,
            ..
        } => Ok(Some(ResolvedOerstedTerm::Cylinder(
            ResolvedOerstedCylinder {
                current: *current,
                radius: *radius,
                center: *center,
                axis: *axis,
                time_dependence: time_dependence.clone(),
            },
        ))),
        EnergyTermIR::OerstedField {
            model: OerstedFieldModelIR::FromCurrentSolution,
            source,
            realization,
            ..
        } => {
            if let Some(requested) = *realization {
                if requested != OerstedRealization::BiotSavartMidpoint {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "energy_terms[{term_index}] oersted_field realization '{requested:?}' is not supported on FDM; use FEM solved-current transport for direct_tetra_quadrature or fem_vector_potential"
                        )],
                    });
                }
            }
            if let Some(dynamic) = resolve_solved_current_source(
                problem,
                term_index,
                source,
                *realization,
                false,
                &[],
            )? {
                return Ok(Some(dynamic));
            }
            resolve_fdm_oersted_from_current_solution(
                problem,
                term_index,
                source,
                current_transports,
                grid_cells,
                cell_size,
                active_mask,
            )
            .map(Some)
        }
        _ => Ok(None),
    }
}

fn oersted_execution_enabled(problem: &ProblemIR, term_index: usize) -> Result<bool, PlanError> {
    match problem.energy_terms.get(term_index) {
        Some(EnergyTermIR::OerstedCylinder { id: Some(id), .. })
        | Some(EnergyTermIR::OerstedField { id: Some(id), .. }) => {
            return match physics_module_execution_enabled(problem, "oersted_field", id) {
                Ok(Some(enabled)) => Ok(enabled),
                Ok(None) => Ok(true),
                Err(reasons) => Err(PlanError { reasons }),
            };
        }
        Some(EnergyTermIR::OerstedCylinder { .. } | EnergyTermIR::OerstedField { .. }) => {}
        _ => return Ok(true),
    }
    let family_index = problem.energy_terms[..term_index]
        .iter()
        .filter(|term| {
            matches!(
                term,
                EnergyTermIR::OerstedCylinder { .. } | EnergyTermIR::OerstedField { .. }
            )
        })
        .count();
    let source_paths = [
        format!("/energy/{term_index}"),
        format!("/oersted_fields/{family_index}"),
    ];
    match physics_module_execution_enabled_at_sources(problem, "oersted_field", &source_paths) {
        Ok(Some(enabled)) => Ok(enabled),
        Ok(None) => Ok(true),
        Err(reasons) => Err(PlanError { reasons }),
    }
}

/// True when the problem enables a dynamic `OerstedField(FromCurrentSolution)`
/// term eligible for multilayer FDM MTJ transport superposition.
pub(crate) fn problem_has_mtj_oersted_field(problem: &ProblemIR) -> Result<bool, PlanError> {
    for (term_index, term) in problem.energy_terms.iter().enumerate() {
        if matches!(
            term,
            EnergyTermIR::OerstedField {
                model: OerstedFieldModelIR::FromCurrentSolution,
                ..
            }
        ) && oersted_execution_enabled(problem, term_index)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Resolve a current-solution Oersted term whose current is produced by the
/// steady/transient transport solver rather than authored as a prescribed
/// density.  The planner returns a marker and the runtime derives the field
/// from the accepted charge solution, preserving the current/field identity.
fn resolve_solved_current_source(
    problem: &ProblemIR,
    term_index: usize,
    source: &str,
    requested_realization: Option<OerstedRealization>,
    fem: bool,
    charge_transport_plans: &[ResolvedChargeTransportPlanIR],
) -> Result<Option<ResolvedOerstedTerm>, PlanError> {
    let Some((model, coupling)) = problem.current_modules.iter().find_map(|module| {
        let CurrentModuleIR::CurrentTransport {
            name,
            model,
            coupling,
            ..
        } = module
        else {
            return None;
        };
        (name == source).then_some((*model, *coupling))
    }) else {
        return Ok(None);
    };

    if model == CurrentTransportModelIR::PrescribedDensity {
        return Ok(None);
    }

    if fem {
        if let Some(realization) = requested_realization {
            if !matches!(
                realization,
                OerstedRealization::FemVectorPotential | OerstedRealization::DirectTetraQuadrature
            ) {
                return Err(PlanError {
                    reasons: vec![format!(
                        "energy_terms[{term_index}] oersted_field source '{source}' on FEM solved-current transport supports only 'fem_vector_potential' (OE-F2) or 'direct_tetra_quadrature' (OE-F1)"
                    )],
                });
            }
        }
    }

    let spin_module = problem
        .spin_transport_modules
        .iter()
        .find(|module| module.current_source_id == source);
    if spin_module.is_none() {
        let charge_only_bound = fem
            && charge_transport_plans.iter().any(|plan| {
                plan.module_id == source
                    && plan
                        .fem_cpu_double
                        .as_ref()
                        .is_some_and(|descriptor| descriptor.oersted_source_bound)
            });
        if charge_only_bound {
            return Ok(Some(ResolvedOerstedTerm::SolvedCurrent {
                source: source.to_string(),
                requested_realization,
            }));
        }
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' uses a solved current but has neither a resolved FEM charge-only plan nor a bound SpinDriftDiffusion transport module"
            )],
        });
    }
    let spin_module = spin_module.expect("checked above");

    let expected_model = if coupling == TransportCouplingIR::Bidirectional {
        CurrentTransportModelIR::MagnetoresistivePoisson
    } else {
        CurrentTransportModelIR::OhmicPoisson
    };
    if model != expected_model {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' has a current model/coupling mismatch"
            )],
        });
    }

    if fem && spin_module.mode != SpinTransportModeIR::Steady {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' requires FEM steady transport; transient FEM stage coupling is not implemented"
            )],
        });
    }

    Ok(Some(ResolvedOerstedTerm::SolvedCurrent {
        source: source.to_string(),
        requested_realization,
    }))
}

#[cfg_attr(not(test), allow(dead_code))]
fn resolve_oersted_from_current_solution_cylinder(
    problem: &ProblemIR,
    term_index: usize,
    source: &str,
    current_transports: &[ResolvedCurrentTransport],
) -> Result<ResolvedOerstedCylinder, PlanError> {
    let resolved =
        resolve_current_solution_geometry(problem, term_index, source, current_transports)?;
    let (radius, center, axis) = cylindrical_geometry_parameters(resolved.geometry).ok_or_else(|| {
        PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' requires a cylindrical solve_region; '{}' is not a supported cylinder geometry",
                source, resolved.geometry_name
            )],
        }
    })?;

    let axial_current_density = project_axis_aligned_current_density(
        term_index,
        source,
        resolved.transport.current_density,
        axis,
    )?;
    let current = axial_current_density * PI * radius * radius;
    let (current, time_dependence) = apply_current_source_envelope(
        current,
        resolved.transport.time_envelope.as_ref(),
        term_index,
        source,
    )?;

    Ok(ResolvedOerstedCylinder {
        current,
        radius,
        center,
        axis,
        time_dependence,
    })
}

fn resolve_fem_oersted_from_current_solution(
    problem: &ProblemIR,
    term_index: usize,
    source: &str,
    current_transports: &[ResolvedCurrentTransport],
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
) -> Result<ResolvedOerstedTerm, PlanError> {
    let resolved =
        resolve_current_solution_geometry(problem, term_index, source, current_transports)?;

    if let Some((radius, center, axis)) = cylindrical_geometry_parameters(resolved.geometry) {
        let axial_current_density = project_axis_aligned_current_density(
            term_index,
            source,
            resolved.transport.current_density,
            axis,
        )?;
        let current = axial_current_density * PI * radius * radius;
        let (current, time_dependence) = apply_current_source_envelope(
            current,
            resolved.transport.time_envelope.as_ref(),
            term_index,
            source,
        )?;
        return Ok(ResolvedOerstedTerm::Cylinder(ResolvedOerstedCylinder {
            current,
            radius,
            center,
            axis,
            time_dependence,
        }));
    }

    reject_dynamic_source_for_field(
        resolved.transport.time_envelope.as_ref(),
        term_index,
        source,
    )?;

    let source_elements =
        source_element_indices(resolved.geometry_name, mesh, object_segments, mesh_parts)?;
    if source_elements.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' solve_region '{}' resolves to geometry '{}' but no FEM source elements were found for midpoint Biot-Savart lowering",
                source, resolved.solve_region, resolved.geometry_name,
            )],
        });
    }

    Ok(ResolvedOerstedTerm::Field(ResolvedOerstedField {
        field_xyz: midpoint_biot_savart_field(
            mesh,
            &source_elements,
            scale_static_current_density(
                resolved.transport.current_density,
                resolved.transport.time_envelope.as_ref(),
                term_index,
                source,
            )?,
        )?,
    }))
}

fn resolve_fdm_oersted_from_current_solution(
    problem: &ProblemIR,
    term_index: usize,
    source: &str,
    current_transports: &[ResolvedCurrentTransport],
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    active_mask: Option<&[bool]>,
) -> Result<ResolvedOerstedTerm, PlanError> {
    let resolved =
        resolve_current_solution_geometry(problem, term_index, source, current_transports)?;

    if let Some((radius, center, axis)) = cylindrical_geometry_parameters(resolved.geometry) {
        let axial_current_density = project_axis_aligned_current_density(
            term_index,
            source,
            resolved.transport.current_density,
            axis,
        )?;
        let current = axial_current_density * PI * radius * radius;
        let (current, time_dependence) = apply_current_source_envelope(
            current,
            resolved.transport.time_envelope.as_ref(),
            term_index,
            source,
        )?;
        return Ok(ResolvedOerstedTerm::Cylinder(ResolvedOerstedCylinder {
            current,
            radius,
            center,
            axis,
            time_dependence,
        }));
    }

    reject_dynamic_source_for_field(
        resolved.transport.time_envelope.as_ref(),
        term_index,
        source,
    )?;

    let realized_geometry_name = problem
        .geometry
        .entries
        .first()
        .map(|entry| entry.name())
        .ok_or_else(|| PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' requires a realized FDM geometry, but ProblemIR.geometry.entries is empty",
                source
            )],
        })?;
    if resolved.geometry_name != realized_geometry_name {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' resolves to geometry '{}' but the current executable FDM lane realizes only the single active geometry '{}'",
                source, resolved.geometry_name, realized_geometry_name
            )],
        });
    }

    Ok(ResolvedOerstedTerm::Field(ResolvedOerstedField {
        field_xyz: midpoint_biot_savart_grid_field(
            term_index,
            source,
            grid_cells,
            cell_size,
            active_mask,
            scale_static_current_density(
                resolved.transport.current_density,
                resolved.transport.time_envelope.as_ref(),
                term_index,
                source,
            )?,
        )?
        .into_iter()
        .flat_map(|value| value.into_iter())
        .collect(),
    }))
}

fn apply_current_source_envelope(
    base_current: f64,
    envelope: Option<&TimeEnvelopeIR>,
    term_index: usize,
    source: &str,
) -> Result<(f64, Option<TimeDependenceIR>), PlanError> {
    let Some(envelope) = envelope else {
        return Ok((
            checked_scale_current(base_current, 1.0, term_index, source)?,
            None,
        ));
    };
    match envelope {
        TimeEnvelopeIR::Constant { value } => Ok((
            checked_scale_current(base_current, *value, term_index, source)?,
            None,
        )),
        TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => {
            if *amplitude == 0.0 {
                return Ok((0.0, None));
            }
            let normalized_offset = offset / amplitude;
            if !normalized_offset.is_finite() {
                return Err(PlanError {
                    reasons: vec![format!(
                        "energy_terms[{term_index}] oersted_field source '{source}' sinusoidal current envelope has an unrepresentable offset/amplitude ratio"
                    )],
                });
            }
            Ok((
                checked_scale_current(base_current, *amplitude, term_index, source)?,
                Some(TimeDependenceIR::Sinusoidal {
                    frequency_hz: *frequency_hz,
                    phase_rad: *phase_rad,
                    offset: normalized_offset,
                }),
            ))
        }
        TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => Ok((
            checked_scale_current(base_current, *amplitude, term_index, source)?,
            Some(TimeDependenceIR::Pulse {
                t_on: *t_on_s,
                t_off: *t_off_s,
            }),
        )),
        TimeEnvelopeIR::PiecewiseLinear { .. } | TimeEnvelopeIR::Sinc { .. } => Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' requires a full stage envelope evaluator; FDM/FEM cylindrical lowering currently supports constant, sinusoidal, or pulse envelopes only"
            )],
        }),
        TimeEnvelopeIR::Tabulated { artifact_ref, .. } => Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' tabulated current envelope requires materialized artifact '{artifact_ref}'"
            )],
        }),
    }
}

fn reject_dynamic_source_for_field(
    envelope: Option<&TimeEnvelopeIR>,
    term_index: usize,
    source: &str,
) -> Result<(), PlanError> {
    if envelope.is_some_and(|value| !matches!(value, TimeEnvelopeIR::Constant { .. })) {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' has a dynamic current envelope but its non-cylindrical Biot-Savart field lowering is static"
            )],
        });
    }
    Ok(())
}

fn scale_static_current_density(
    current_density: [f64; 3],
    envelope: Option<&TimeEnvelopeIR>,
    term_index: usize,
    source: &str,
) -> Result<[f64; 3], PlanError> {
    let multiplier = envelope.map_or(1.0, |value| match value {
        TimeEnvelopeIR::Constant { value } => *value,
        _ => 1.0,
    });
    current_density
        .into_iter()
        .map(|component| checked_scale_current(component, multiplier, term_index, source))
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' current density must have exactly three components"
            )],
        })
}

fn checked_scale_current(
    base_current: f64,
    multiplier: f64,
    term_index: usize,
    source: &str,
) -> Result<f64, PlanError> {
    let value = base_current * multiplier;
    if !value.is_finite() {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{source}' current envelope produced a non-finite current"
            )],
        });
    }
    Ok(value)
}

struct ResolvedCurrentSolutionGeometry<'a> {
    transport: &'a ResolvedCurrentTransport,
    solve_region: &'a str,
    geometry_name: &'a str,
    geometry: &'a GeometryEntryIR,
}

fn resolve_current_solution_geometry<'a>(
    problem: &'a ProblemIR,
    term_index: usize,
    source: &'a str,
    current_transports: &'a [ResolvedCurrentTransport],
) -> Result<ResolvedCurrentSolutionGeometry<'a>, PlanError> {
    let transport = current_transports
        .iter()
        .find(|candidate| candidate.name == source)
        .ok_or_else(|| PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' is not executable on this lane",
                source
            )],
        })?;

    let solve_region = transport.solve_region.as_deref().ok_or_else(|| PlanError {
        reasons: vec![format!(
            "energy_terms[{term_index}] oersted_field source '{}' requires CurrentTransport.solve_region for from_current_solution",
            source
        )],
    })?;

    let geometry_name = resolve_solve_region_geometry(problem, solve_region).ok_or_else(|| PlanError {
        reasons: vec![format!(
            "energy_terms[{term_index}] oersted_field source '{}' solve_region '{}' does not resolve to any known region or geometry",
            source, solve_region
        )],
    })?;

    let geometry = problem
        .geometry
        .entries
        .iter()
        .find(|entry| entry.name() == geometry_name)
        .ok_or_else(|| PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' geometry '{}' is missing from ProblemIR.geometry.entries",
                source, geometry_name
            )],
        })?;

    Ok(ResolvedCurrentSolutionGeometry {
        transport,
        solve_region,
        geometry_name,
        geometry,
    })
}

fn resolve_solve_region_geometry<'a>(
    problem: &'a ProblemIR,
    solve_region: &str,
) -> Option<&'a str> {
    problem
        .regions
        .iter()
        .find(|region| region.name == solve_region)
        .map(|region| region.geometry.as_str())
        .or_else(|| {
            problem
                .geometry
                .entries
                .iter()
                .find(|entry| entry.name() == solve_region)
                .map(|entry| entry.name())
        })
}

fn cylindrical_geometry_parameters(
    geometry: &GeometryEntryIR,
) -> Option<(f64, [f64; 3], [f64; 3])> {
    fn recurse(geometry: &GeometryEntryIR, offset: [f64; 3]) -> Option<(f64, [f64; 3], [f64; 3])> {
        match geometry {
            GeometryEntryIR::Cylinder { radius, axis, .. } => Some((*radius, offset, *axis)),
            GeometryEntryIR::Translate { base, by, .. } => recurse(
                base,
                [offset[0] + by[0], offset[1] + by[1], offset[2] + by[2]],
            ),
            _ => None,
        }
    }

    recurse(geometry, [0.0, 0.0, 0.0])
}

fn project_axis_aligned_current_density(
    term_index: usize,
    source: &str,
    current_density: [f64; 3],
    axis: [f64; 3],
) -> Result<f64, PlanError> {
    let axial =
        current_density[0] * axis[0] + current_density[1] * axis[1] + current_density[2] * axis[2];
    let parallel = [axis[0] * axial, axis[1] * axial, axis[2] * axial];
    let transverse = [
        current_density[0] - parallel[0],
        current_density[1] - parallel[1],
        current_density[2] - parallel[2],
    ];
    let transverse_norm = (transverse[0] * transverse[0]
        + transverse[1] * transverse[1]
        + transverse[2] * transverse[2])
        .sqrt();
    let scale = current_density[0]
        .abs()
        .max(current_density[1].abs())
        .max(current_density[2].abs())
        .max(1.0);

    if transverse_norm > scale * 1e-9 {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' requires current_density to be parallel to the cylindrical axis",
                source
            )],
        });
    }

    Ok(axial)
}

fn source_element_indices(
    geometry_name: &str,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<usize>, PlanError> {
    let mut selected = BTreeSet::new();

    for part in mesh_parts {
        let geometry_match = part.geometry_id.as_deref() == Some(geometry_name)
            || part.object_id.as_deref() == Some(geometry_name);
        if !geometry_match {
            continue;
        }
        collect_elements_from_selector(
            &part.element_selector,
            &mesh.element_markers,
            &mut selected,
        )?;
    }

    if selected.is_empty() {
        for segment in object_segments {
            let geometry_match = segment.geometry_id.as_deref() == Some(geometry_name)
                || segment.object_id == geometry_name;
            if !geometry_match {
                continue;
            }
            let start = segment.element_start as usize;
            let end = start
                .saturating_add(segment.element_count as usize)
                .min(mesh.cell_count());
            for element_index in start..end {
                selected.insert(element_index);
            }
        }
    }

    Ok(selected.into_iter().collect())
}

fn collect_elements_from_selector(
    selector: &FemMeshPartSelector,
    mesh_element_markers: &[u32],
    selected: &mut BTreeSet<usize>,
) -> Result<(), PlanError> {
    match selector {
        FemMeshPartSelector::ElementMarkerSet { markers } => {
            let markers = markers.iter().copied().collect::<BTreeSet<_>>();
            for (index, marker) in mesh_element_markers.iter().copied().enumerate() {
                if markers.contains(&marker) {
                    selected.insert(index);
                }
            }
            Ok(())
        }
        FemMeshPartSelector::ElementRange { start, count } => {
            let start = *start as usize;
            let end = start
                .saturating_add(*count as usize)
                .min(mesh_element_markers.len());
            for element_index in start..end {
                selected.insert(element_index);
            }
            Ok(())
        }
        other => Err(PlanError {
            reasons: vec![format!(
                "unsupported FEM mesh-part selector {:?} for midpoint Biot-Savart Oersted lowering; expected element selector",
                other
            )],
        }),
    }
}

fn midpoint_biot_savart_field(
    mesh: &MeshIR,
    source_elements: &[usize],
    current_density: [f64; 3],
) -> Result<Vec<f64>, PlanError> {
    if mesh.nodes.is_empty() {
        return Ok(Vec::new());
    }

    let prefactor = 1.0 / (4.0 * PI);
    let mut field_xyz = vec![0.0; mesh.nodes.len() * 3];

    for &element_index in source_elements {
        let cell_type = mesh
            .cells
            .types
            .get(element_index)
            .copied()
            .ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "midpoint Biot-Savart lowering referenced missing FEM element index {}",
                    element_index
                )],
            })?;
        if cell_type != fullmag_ir::FemCellTypeIR::Tet4 {
            return Err(PlanError {
                reasons: vec![format!(
                    "midpoint Biot-Savart Oersted lowering is tet4-only; FEM cell {} is {:?}",
                    element_index, cell_type
                )],
            });
        }
        let element = mesh
            .cells
            .item_nodes(element_index)
            .ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "midpoint Biot-Savart lowering referenced invalid FEM cell CSR index {}",
                    element_index
                )],
            })?;

        let p0 = node(mesh, element[0])?;
        let p1 = node(mesh, element[1])?;
        let p2 = node(mesh, element[2])?;
        let p3 = node(mesh, element[3])?;
        let volume = tetrahedron_volume(p0, p1, p2, p3);
        if !(volume.is_finite()) || volume <= 0.0 {
            continue;
        }
        let centroid = [
            (p0[0] + p1[0] + p2[0] + p3[0]) * 0.25,
            (p0[1] + p1[1] + p2[1] + p3[1]) * 0.25,
            (p0[2] + p1[2] + p2[2] + p3[2]) * 0.25,
        ];
        let regularization_radius = ((3.0 * volume) / (4.0 * PI)).cbrt();
        let regularization_sq = regularization_radius * regularization_radius;

        for (node_index, point) in mesh.nodes.iter().enumerate() {
            let rx = point[0] - centroid[0];
            let ry = point[1] - centroid[1];
            let rz = point[2] - centroid[2];
            let r_sq = rx * rx + ry * ry + rz * rz;
            let denom = (r_sq + regularization_sq).powf(1.5).max(1e-30);
            let coeff = prefactor * volume / denom;
            let hx = coeff * (current_density[1] * rz - current_density[2] * ry);
            let hy = coeff * (current_density[2] * rx - current_density[0] * rz);
            let hz = coeff * (current_density[0] * ry - current_density[1] * rx);
            let base = node_index * 3;
            field_xyz[base] += hx;
            field_xyz[base + 1] += hy;
            field_xyz[base + 2] += hz;
        }
    }

    Ok(field_xyz)
}

fn midpoint_biot_savart_grid_field(
    term_index: usize,
    source: &str,
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    active_mask: Option<&[bool]>,
    current_density: [f64; 3],
) -> Result<Vec<[f64; 3]>, PlanError> {
    const MAX_GENERAL_FDM_SOURCE_CELLS: usize = 4096;

    let nx = grid_cells[0] as usize;
    let ny = grid_cells[1] as usize;
    let nz = grid_cells[2] as usize;
    let cell_cost = checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)?;
    let cell_count = usize::try_from(cell_cost.cells).map_err(|_| PlanError {
        reasons: vec![format!(
            "energy_terms[{term_index}] oersted_field source '{}' FDM cell count {} is not addressable",
            source, cell_cost.cells
        )],
    })?;
    if let Some(mask) = active_mask {
        if mask.len() != cell_count {
            return Err(PlanError {
                reasons: vec![format!(
                    "energy_terms[{term_index}] oersted_field source '{}' saw active_mask length {} that does not match realized FDM cell count {}",
                    source,
                    mask.len(),
                    cell_count
                )],
            });
        }
    }

    let cell_volume = cell_size[0] * cell_size[1] * cell_size[2];
    let regularization_radius = ((3.0 * cell_volume) / (4.0 * PI)).cbrt();
    let regularization_sq = regularization_radius * regularization_radius;
    let prefactor = cell_volume / (4.0 * PI);

    let active_source_count = active_mask
        .map(|mask| mask.iter().filter(|active| **active).count())
        .unwrap_or(cell_count);
    if active_source_count > MAX_GENERAL_FDM_SOURCE_CELLS {
        return Err(PlanError {
            reasons: vec![format!(
                "energy_terms[{term_index}] oersted_field source '{}' requires midpoint Biot-Savart on {} active FDM cells, which exceeds the current public planner limit of {}; refine the source analytically (cylindrical path) or use the native FEM midpoint path instead",
                source, active_source_count, MAX_GENERAL_FDM_SOURCE_CELLS
            )],
        });
    }

    let mut source_points = Vec::with_capacity(active_source_count);
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let index = x + nx * (y + ny * z);
                if active_mask.is_some_and(|mask| !mask[index]) {
                    continue;
                }
                source_points.push([
                    (x as f64 + 0.5) * cell_size[0],
                    (y as f64 + 0.5) * cell_size[1],
                    (z as f64 + 0.5) * cell_size[2],
                ]);
            }
        }
    }

    let mut field_xyz = vec![[0.0, 0.0, 0.0]; cell_count];
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let target_index = x + nx * (y + ny * z);
                if active_mask.is_some_and(|mask| !mask[target_index]) {
                    continue;
                }
                let target = [
                    (x as f64 + 0.5) * cell_size[0],
                    (y as f64 + 0.5) * cell_size[1],
                    (z as f64 + 0.5) * cell_size[2],
                ];
                let mut accum = [0.0, 0.0, 0.0];
                for source_point in &source_points {
                    let rx = target[0] - source_point[0];
                    let ry = target[1] - source_point[1];
                    let rz = target[2] - source_point[2];
                    let denom = (rx * rx + ry * ry + rz * rz + regularization_sq)
                        .powf(1.5)
                        .max(1e-30);
                    let coeff = prefactor / denom;
                    accum[0] += coeff * (current_density[1] * rz - current_density[2] * ry);
                    accum[1] += coeff * (current_density[2] * rx - current_density[0] * rz);
                    accum[2] += coeff * (current_density[0] * ry - current_density[1] * rx);
                }
                field_xyz[target_index] = accum;
            }
        }
    }

    Ok(field_xyz)
}

fn node(mesh: &MeshIR, node_index: u32) -> Result<[f64; 3], PlanError> {
    mesh.nodes
        .get(node_index as usize)
        .copied()
        .ok_or_else(|| PlanError {
            reasons: vec![format!(
                "midpoint Biot-Savart lowering referenced missing FEM node index {}",
                node_index
            )],
        })
}

fn tetrahedron_volume(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3], p3: [f64; 3]) -> f64 {
    let d1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let d2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let d3 = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
    let cross = [
        d2[1] * d3[2] - d2[2] * d3[1],
        d2[2] * d3[0] - d2[0] * d3[2],
        d2[0] * d3[1] - d2[1] * d3[0],
    ];
    ((d1[0] * cross[0] + d1[1] * cross[1] + d1[2] * cross[2]).abs()) / 6.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{FemMeshPartRole, RegionIR};

    #[test]
    fn inactive_graph_module_filters_nonzero_oersted_payload() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.energy_terms.push(EnergyTermIR::OerstedCylinder {
            id: Some("oe".into()),
            current: 0.01,
            radius: 10.0e-9,
            center: [0.0, 0.0, 0.0],
            axis: [0.0, 0.0, 1.0],
            time_dependence: None,
        });
        let term_index = problem.energy_terms.len() - 1;
        problem.physics_graph = Some(serde_json::json!({
            "schema_version": "physics_graph.v1",
            "scene_revision": 1,
            "modules": [{
                "id": "oe",
                "kind": "oersted_field",
                "applies_to": [{"kind": "global"}],
                "solve_domain": [],
                "depends_on": [],
                "activation": "inactive",
                "source_path": "/energy/reordered-legacy-index"
            }],
            "edges": []
        }));

        let resolved =
            resolve_oersted_term(&problem, term_index, &problem.energy_terms[term_index], &[])
                .expect("inactive Oersted term is omitted");
        assert!(resolved.is_none());
    }

    #[test]
    fn lowers_cylindrical_current_transport_to_oersted_cylinder() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.geometry.entries[0] = GeometryEntryIR::Translate {
            name: "pillar".to_string(),
            base: Box::new(GeometryEntryIR::Cylinder {
                name: "pillar_base".to_string(),
                radius: 25e-9,
                height: 10e-9,
                axis: [0.0, 0.0, 1.0],
            }),
            by: [1e-9, -2e-9, 0.0],
        };
        problem.regions = vec![RegionIR {
            name: "pillar_region".to_string(),
            geometry: "pillar".to_string(),
        }];
        problem.energy_terms = vec![EnergyTermIR::OerstedField {
            id: None,
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "drive".to_string(),
            realization: None,
        }];

        let resolved = resolve_oersted_term(
            &problem,
            0,
            &problem.energy_terms[0],
            &[ResolvedCurrentTransport {
                name: "drive".to_string(),
                current_density: [0.0, 0.0, 5e10],
                solve_region: Some("pillar_region".to_string()),
                time_envelope: None,
            }],
        )
        .unwrap()
        .unwrap();

        assert_eq!(resolved.radius, 25e-9);
        assert_eq!(resolved.center, [1e-9, -2e-9, 0.0]);
        assert_eq!(resolved.axis, [0.0, 0.0, 1.0]);
        let expected_current = 5e10 * PI * (25e-9_f64 * 25e-9_f64);
        assert!((resolved.current - expected_current).abs() < expected_current * 1e-12);
    }

    #[test]
    fn rejects_off_axis_current_density() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.geometry.entries[0] = GeometryEntryIR::Cylinder {
            name: "pillar".to_string(),
            radius: 25e-9,
            height: 10e-9,
            axis: [0.0, 0.0, 1.0],
        };
        problem.energy_terms = vec![EnergyTermIR::OerstedField {
            id: None,
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "drive".to_string(),
            realization: None,
        }];

        let err = resolve_oersted_term(
            &problem,
            0,
            &problem.energy_terms[0],
            &[ResolvedCurrentTransport {
                name: "drive".to_string(),
                current_density: [1e10, 0.0, 5e10],
                solve_region: Some("pillar".to_string()),
                time_envelope: None,
            }],
        )
        .unwrap_err();

        assert!(err
            .reasons
            .iter()
            .any(|reason| reason.contains("parallel to the cylindrical axis")));
    }

    #[test]
    fn fem_non_cylindrical_source_lowers_to_midpoint_field() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.geometry.entries[0] = GeometryEntryIR::Box {
            name: "wire".to_string(),
            size: [2.0, 1.0, 1.0],
        };
        problem.energy_terms = vec![EnergyTermIR::OerstedField {
            id: None,
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "drive".to_string(),
            realization: None,
        }];

        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "wire_mesh".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [2.0, 0.0, 0.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![7],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: vec![],
            periodic_boundary_pairs: vec![],
            periodic_node_pairs: vec![],
            per_domain_quality: Default::default(),
        };
        let mesh_parts = vec![FemMeshPartIR {
            id: "wire_part".to_string(),
            label: "wire".to_string(),
            role: FemMeshPartRole::MagneticObject,
            object_id: None,
            geometry_id: Some("wire".to_string()),
            material_id: None,
            element_selector: FemMeshPartSelector::ElementMarkerSet { markers: vec![7] },
            boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange { start: 0, count: 0 },
            node_selector: FemMeshPartSelector::NodeRange { start: 0, count: 0 },
            boundary_face_indices: vec![],
            node_indices: vec![],
            facet_global_ordinals: vec![],
            bounds_min: None,
            bounds_max: None,
            parent_id: None,
        }];

        let resolved = resolve_fem_oersted_term(
            &problem,
            0,
            &problem.energy_terms[0],
            &[ResolvedCurrentTransport {
                name: "drive".to_string(),
                current_density: [1.0, 0.0, 0.0],
                solve_region: Some("wire".to_string()),
                time_envelope: None,
            }],
            &[],
            &mesh,
            &[],
            &mesh_parts,
        )
        .unwrap()
        .unwrap();

        match resolved {
            ResolvedOerstedTerm::Field(field) => {
                assert_eq!(field.field_xyz.len(), mesh.nodes.len() * 3);
                assert!(field.field_xyz.iter().any(|value| value.abs() > 0.0));
            }
            other => panic!("expected midpoint field lowering, got {:?}", other),
        }
    }

    #[test]
    fn fdm_non_cylindrical_source_lowers_to_midpoint_field() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.geometry.entries[0] = GeometryEntryIR::Box {
            name: "wire".to_string(),
            size: [2.0, 1.0, 1.0],
        };
        problem.regions = vec![RegionIR {
            name: "wire_region".to_string(),
            geometry: "wire".to_string(),
        }];
        problem.energy_terms = vec![EnergyTermIR::OerstedField {
            id: None,
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "drive".to_string(),
            realization: None,
        }];

        let resolved = resolve_fdm_oersted_term(
            &problem,
            0,
            &problem.energy_terms[0],
            &[ResolvedCurrentTransport {
                name: "drive".to_string(),
                current_density: [1.0, 0.0, 0.0],
                solve_region: Some("wire_region".to_string()),
                time_envelope: None,
            }],
            [2, 2, 1],
            [1.0, 1.0, 1.0],
            None,
        )
        .unwrap()
        .unwrap();

        match resolved {
            ResolvedOerstedTerm::Field(field) => {
                assert_eq!(field.field_xyz.len(), 2 * 2 * 1 * 3);
                assert!(field.field_xyz.iter().any(|value| value.abs() > 0.0));
            }
            other => panic!("expected midpoint field lowering, got {:?}", other),
        }
    }

    #[test]
    fn current_source_envelope_normalizes_into_existing_cylinder_time_contract() {
        let (current, waveform) = apply_current_source_envelope(
            10.0,
            Some(&TimeEnvelopeIR::Sinusoidal {
                amplitude: 0.25,
                frequency_hz: 2.0e9,
                phase_rad: 0.3,
                offset: 0.75,
            }),
            0,
            "drive",
        )
        .expect("sinusoidal source envelope should lower");
        assert_eq!(current, 2.5);
        assert!(matches!(
            waveform,
            Some(TimeDependenceIR::Sinusoidal {
                frequency_hz: 2.0e9,
                phase_rad: 0.3,
                offset,
            }) if (offset - 3.0).abs() < 1.0e-12
        ));
    }

    #[test]
    fn non_cylindrical_dynamic_source_fails_closed() {
        let error = reject_dynamic_source_for_field(
            Some(&TimeEnvelopeIR::Pulse {
                amplitude: 1.0,
                t_on_s: 0.0,
                t_off_s: 1.0,
            }),
            0,
            "drive",
        )
        .expect_err("static midpoint lowering must not erase a dynamic source");
        assert!(error.reasons[0].contains("dynamic current envelope"));
    }
}
