use std::collections::{BTreeMap, BTreeSet};

use fullmag_ir::{
    BackendTarget, ChargeBoundaryIR, ExecutionDevice, ExecutionPrecision,
    FdmCpuTransportRealizationIR, FemMeshPartIR, FemObjectSegmentIR, MeshIR, ProblemIR,
    ReactionLengthIR, RegionRefIR, RequestedTransportExecutionIR,
    ResolvedChargeBoundaryConditionIR, ResolvedChargeBoundaryFaceIR, ResolvedChargeTransportPlanIR,
    ResolvedFdmCoupledSpinTransportIR, ResolvedFdmGpuChargeTransportIR, ResolvedFdmSpinTransportIR,
    ResolvedFdmStructuredCurrentClosureIR, ResolvedFdmStructuredCurrentSourceCutIR,
    ResolvedFdmTransientSpinTransportIR, ResolvedFemChargeTransportIR, ResolvedFemSpinTransportIR,
    ResolvedReciprocalMaterialIR, ResolvedSpecifiedCurrentFaceIR, ResolvedSpinBoundaryConditionIR,
    ResolvedSpinBoundaryFaceIR, ResolvedSpinInterfaceFaceIR, ResolvedSpinInterfaceLawIR,
    ResolvedSpinReactionLengthsIR, ResolvedSpinTransportPlanIR, SpinBoundaryIR, SpinInterfaceIR,
    SpinTorqueModuleIR, StructuredBoundaryFaceIR, StructuredInternalFaceIR,
    TunnelBarrierFormulationIR,
};
#[cfg(test)]
use fullmag_ir::{ChargePotentialGaugeIR, TransportCouplingIR};
use sha2::{Digest, Sha256};

use crate::PlanError;
use crate::physics_graph::physics_module_execution_enabled;
use crate::surface_selectors::resolve_fem_surface_selector;

const FEM_STAGE_OERSTED_CALLBACK_POLICY: &str = "fem_stage_oersted_callback.v1";
const FEM_STAGE_TRANSPORT_CALLBACK_POLICY: &str = "fem_stage_transport_callback.v1";
const FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY: &str = "fem_stage_transport_oersted_callback.v1";

#[cfg(test)]
fn resolve_fem_stage_coupling(
    reciprocal: bool,
    oersted_source_bound: bool,
    conservative_current_view: Option<&fullmag_ir::ResolvedFemConservativeCurrentViewIR>,
) -> &'static str {
    resolve_fem_stage_coupling_for_stage(
        reciprocal,
        oersted_source_bound,
        conservative_current_view,
    )
}

fn resolve_fem_stage_coupling_for_stage(
    reciprocal: bool,
    oersted_source_bound: bool,
    conservative_current_view: Option<&fullmag_ir::ResolvedFemConservativeCurrentViewIR>,
) -> &'static str {
    let supported_current_view = conservative_current_view.is_some_and(|view| {
        matches!(
            view.closure,
            fullmag_ir::ConservativeCurrentClosureIR::ClosedGeometry { .. }
                | fullmag_ir::ConservativeCurrentClosureIR::ExternalLead { .. }
        )
    });
    if !reciprocal && oersted_source_bound && supported_current_view {
        FEM_STAGE_OERSTED_CALLBACK_POLICY
    } else {
        "none"
    }
}

pub(crate) struct FdmSpinTransportResolutionContext<'a> {
    pub owner_names: &'a [&'a str],
    pub object_masks_by_id: Option<&'a BTreeMap<String, Vec<bool>>>,
    pub region_masks_by_ref: Option<&'a BTreeMap<(String, String), Vec<bool>>>,
    pub grid_cells: [u32; 3],
    pub origin_m: [f64; 3],
    pub cell_size_m: [f64; 3],
    pub active_mask: Option<&'a [bool]>,
    pub region_mask: &'a [u32],
    pub region_index_by_id: &'a BTreeMap<String, u32>,
    pub initial_magnetization: &'a [[f64; 3]],
    pub saturation_magnetization_apm: &'a [f64],
    /// Positive `gamma_0 = mu_0 |gamma_e|` in m/(A s).
    pub gamma0_m_per_a_s: f64,
}

#[derive(Debug, Default)]
/// Physics-graph activation of spin transport and transport-torque modules.
///
/// Activation is a property of the authored physics graph, not of the
/// discretization, so FDM and FEM planning share this single owner.
pub(crate) struct ActiveTransportGraph {
    pub spin_module_ids: BTreeSet<String>,
    pub torque_module_ids: BTreeSet<String>,
    pub coupled_current_source_ids: BTreeSet<String>,
    pub has_active_torque_modules: bool,
}

pub(crate) fn resolve_active_transport_graph(
    problem: &ProblemIR,
) -> Result<ActiveTransportGraph, PlanError> {
    let mut graph = ActiveTransportGraph {
        has_active_torque_modules: crate::spin_torque::has_active_spin_torque_modules(problem)?,
        ..ActiveTransportGraph::default()
    };
    let mut errors = Vec::new();

    for spin in &problem.spin_transport_modules {
        match physics_module_execution_enabled(problem, "spin_transport", &spin.id) {
            Ok(Some(false)) => continue,
            Ok(Some(true) | None) => {}
            Err(mut reasons) => {
                errors.append(&mut reasons);
                continue;
            }
        }
        let source = problem.current_modules.iter().find(|module| {
            matches!(
                module,
                fullmag_ir::CurrentModuleIR::CurrentTransport { name, .. }
                    if name == &spin.current_source_id
            )
        });
        let Some(_) = source else {
            errors.push(format!(
                "active spin transport '{}' references missing current source '{}'",
                spin.id, spin.current_source_id
            ));
            continue;
        };
        match physics_module_execution_enabled(
            problem,
            "current_transport",
            &spin.current_source_id,
        ) {
            Ok(Some(false)) => {
                errors.push(format!(
                    "active spin transport '{}' references inactive current source '{}'",
                    spin.id, spin.current_source_id
                ));
                continue;
            }
            Ok(Some(true) | None) => {}
            Err(mut reasons) => {
                errors.append(&mut reasons);
                continue;
            }
        }
        graph.spin_module_ids.insert(spin.id.clone());
        graph
            .coupled_current_source_ids
            .insert(spin.current_source_id.clone());
    }

    for torque in &problem.spin_torque_modules {
        let SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, solve_id, .. } = torque else {
            continue;
        };
        match physics_module_execution_enabled(problem, "spin_torque", id) {
            Ok(Some(false)) => continue,
            Ok(Some(true) | None) => {}
            Err(mut reasons) => {
                errors.append(&mut reasons);
                continue;
            }
        }
        if !graph.spin_module_ids.contains(solve_id) {
            errors.push(format!(
                "active spin torque '{}' references inactive spin transport '{}'",
                id, solve_id
            ));
            continue;
        }
        graph.torque_module_ids.insert(id.clone());
    }

    if errors.is_empty() {
        Ok(graph)
    } else {
        Err(PlanError { reasons: errors })
    }
}

#[cfg(test)]
pub(crate) fn resolve_spin_transport(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    context: &FdmSpinTransportResolutionContext<'_>,
) -> Result<Vec<ResolvedSpinTransportPlanIR>, PlanError> {
    let active_graph = resolve_active_transport_graph(problem)?;
    resolve_spin_transport_with_active_graph(problem, resolved_backend, context, &active_graph)
}

pub(crate) fn resolve_spin_transport_with_active_graph(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    context: &FdmSpinTransportResolutionContext<'_>,
    active_graph: &ActiveTransportGraph,
) -> Result<Vec<ResolvedSpinTransportPlanIR>, PlanError> {
    let mut plans = Vec::with_capacity(problem.spin_transport_modules.len());
    let mut errors = Vec::new();
    for module in &problem.spin_transport_modules {
        if !active_graph.spin_module_ids.contains(&module.id) {
            continue;
        }
        let transient = module.mode == fullmag_ir::SpinTransportModeIR::Transient;
        let native_m1 = module.solver.engine == "native_m1_v1";
        let requested = &module.requested_execution;
        let public_gpu_m1_candidate = requested.device == ExecutionDevice::Gpu
            || problem
                .problem_meta
                .runtime_metadata
                .get("runtime_selection")
                .and_then(|selection| selection.get("device"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|device| matches!(device, "gpu" | "cuda"));
        if !matches!(
            module.solver.engine.as_str(),
            "auto" | "gmres" | "native_m1_v1"
        ) {
            errors.push(format!(
                "spin transport '{}' requests unsupported solver engine '{}'",
                module.id, module.solver.engine
            ));
        }
        if transient
            && (problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict
                || requested.execution_mode != fullmag_ir::ExecutionMode::Strict)
        {
            errors.push(format!(
                "spin transport '{}' transient reference execution requires strict execution mode",
                module.id
            ));
        }
        if !matches!(
            requested.discretization,
            BackendTarget::Fdm | BackendTarget::Auto
        ) || resolved_backend != BackendTarget::Fdm
        {
            errors.push(if transient {
                format!(
                    "spin transport '{}' transient M3 reference execution supports FDM CPU double only",
                    module.id
                )
            } else {
                format!(
                    "spin transport '{}' is unsupported on FEM; steady M1/M2 currently supports FDM CPU double only",
                    module.id
                )
            });
        }
        if !public_gpu_m1_candidate
            && !matches!(
                requested.device,
                ExecutionDevice::Cpu | ExecutionDevice::Auto
            )
        {
            errors.push(if transient {
                format!(
                    "spin transport '{}' requested GPU, but transient M3 reference execution supports CPU double only and cannot fall back silently",
                    module.id
                )
            } else {
                format!(
                    "spin transport '{}' requested GPU, but steady M1/M2 GPU transport is unavailable and cannot fall back silently",
                    module.id
                )
            });
        }
        if requested.precision != ExecutionPrecision::Double {
            errors.push(if transient {
                format!(
                    "spin transport '{}' requested single precision, but transient M3 reference execution supports double only",
                    module.id
                )
            } else {
                format!(
                    "spin transport '{}' requested single precision, but steady M1/M2 supports double only",
                    module.id
                )
            });
        }
        if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
            errors.push(format!(
                "spin transport '{}' requires the enclosing execution precision to be double",
                module.id
            ));
        }
        let source = problem
            .current_modules
            .iter()
            .find_map(|source| match source {
                fullmag_ir::CurrentModuleIR::CurrentTransport {
                    name,
                    model,
                    coupling,
                    time_envelope,
                    definition,
                    ..
                } if name == &module.current_source_id => Some((
                    *model,
                    *coupling,
                    time_envelope.as_ref(),
                    definition.as_ref(),
                )),
                _ => None,
            });
        let Some((source_model, coupling, time_envelope, charge_definition)) = source else {
            errors.push(format!(
                "spin transport '{}' references missing current source '{}'",
                module.id, module.current_source_id
            ));
            continue;
        };
        let reciprocal = coupling == fullmag_ir::TransportCouplingIR::Bidirectional;
        if module.boundaries.iter().any(|boundary| {
            matches!(boundary, SpinBoundaryIR::HomogeneousSpinPotentialGradient { .. })
        }) && (transient
            || native_m1
            || !reciprocal
            || public_gpu_m1_candidate
            || resolved_backend != BackendTarget::Fdm
            || requested.discretization != BackendTarget::Fdm
            || requested.device != ExecutionDevice::Cpu
            || requested.precision != ExecutionPrecision::Double
            || problem.backend_policy.execution_precision != ExecutionPrecision::Double
            || requested.execution_mode != fullmag_ir::ExecutionMode::Strict
            || problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict)
        {
            errors.push(format!(
                "spin transport '{}' homogeneous spin-potential gradient requires steady reciprocal M2 FDM/CPU/double/strict; fallback=none",
                module.id
            ));
            continue;
        }
        if public_gpu_m1_candidate {
            let scope_reasons = bounded_public_fdm_gpu_m1_scope_reasons(
                problem,
                module,
                resolved_backend,
                source_model,
                coupling,
                charge_definition,
            );
            if !scope_reasons.is_empty() {
                let unavailable_scope = if transient {
                    "transient M3 reference execution supports CPU double only"
                } else {
                    "steady M1/M2 GPU transport cannot fall back silently"
                };
                errors.push(format!(
                    "fdm_gpu_m1_scope_rejected: module='{}'; {}; {}; fallback=none",
                    module.id,
                    unavailable_scope,
                    scope_reasons.join("; ")
                ));
                continue;
            }
        }
        if native_m1 {
            if transient || reciprocal {
                errors.push(format!(
                    "spin transport '{}' native_m1_v1 supports steady one-way M1 only; M2/M3 fallback is forbidden",
                    module.id
                ));
            }
            if !public_gpu_m1_candidate
                && (requested.discretization != BackendTarget::Fdm
                    || requested.device != ExecutionDevice::Cpu
                    || requested.precision != ExecutionPrecision::Double
                    || requested.execution_mode != fullmag_ir::ExecutionMode::Strict)
            {
                errors.push(format!(
                    "spin transport '{}' native_m1_v1 requires explicit FDM/CPU/double/strict execution",
                    module.id
                ));
            }
            if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
                errors.push(format!(
                    "spin transport '{}' native_m1_v1 enclosing execution mode must be strict",
                    module.id
                ));
            }
            if charge_definition.is_some_and(|charge| charge.solver.engine != "cg") {
                errors.push(format!(
                    "spin transport '{}' native_m1_v1 requires the charge solver engine 'cg'",
                    module.id
                ));
            }
            if module.boundaries.iter().any(|boundary| {
                matches!(
                    boundary,
                    SpinBoundaryIR::SpecifiedSpinFlux { .. } | SpinBoundaryIR::PeriodicSpin { .. }
                )
            }) {
                errors.push(format!(
                    "spin transport '{}' native_m1_v1 does not support specified spin flux or periodic spin boundaries",
                    module.id
                ));
            }
            if module.interfaces.iter().any(|interface| {
                matches!(
                    interface,
                    SpinInterfaceIR::MixingConductance {
                        spin_memory_loss: Some(_),
                        ..
                    }
                )
            }) {
                errors.push(format!(
                    "spin transport '{}' native_m1_v1 does not support SML and cannot degrade it to mixing or transparent",
                    module.id
                ));
            }
        }
        let requests_sml_reservoir = module.interfaces.iter().any(|interface| {
            matches!(
                interface,
                fullmag_ir::SpinInterfaceIR::MixingConductance {
                    spin_memory_loss: Some(_),
                    ..
                }
            )
        });
        if requests_sml_reservoir && !reciprocal {
            errors.push(format!(
                "spin transport '{}' requests sml_reservoir.fullmag.v2, which requires bidirectional M2 coupling",
                module.id
            ));
            continue;
        }
        let expected_model = if reciprocal {
            fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson
        } else {
            fullmag_ir::CurrentTransportModelIR::OhmicPoisson
        };
        if source_model != expected_model {
            errors.push(format!(
                "spin transport '{}' current_source_id '{}' model is inconsistent with its coupling",
                module.id, module.current_source_id
            ));
            continue;
        }
        let Some(charge_definition) = charge_definition else {
            errors.push(format!(
                "spin transport '{}' current source lacks the complete charge contract",
                module.id
            ));
            continue;
        };
        let descriptor = materialize_fdm_descriptor(
            problem,
            module,
            charge_definition,
            context,
            time_envelope,
            active_graph,
        );
        // Every external face defaulted means the planner, not the author,
        // supplied the spin boundary condition; provenance must say so.
        let inserted_all_spin_defaults = descriptor.as_ref().is_ok_and(|descriptor| {
            descriptor
                .spin_boundaries
                .iter()
                .all(|face| face.source_id == DEFAULT_SPIN_INSULATING_SOURCE_ID)
        });
        let (fdm_cpu_double, fdm_gpu_double, fdm_cpu_double_reciprocal, fdm_cpu_double_transient) =
            match descriptor {
                Ok(descriptor) if public_gpu_m1_candidate => (None, Some(descriptor), None, None),
                Ok(_descriptor) if transient && reciprocal => {
                    errors.push(format!(
                    "spin transport '{}' transient reciprocal M3 is not available in the FDM CPU v1 realization; fallback is forbidden",
                    module.id
                ));
                    (None, None, None, None)
                }
                Ok(descriptor) if transient => {
                    match materialize_transient_descriptor(module, context, descriptor) {
                        Ok(transient) => (None, None, None, Some(transient)),
                        Err(mut reasons) => {
                            errors.append(&mut reasons);
                            (None, None, None, None)
                        }
                    }
                }
                Ok(descriptor) if reciprocal => {
                    match materialize_m2_descriptor(module, charge_definition, context, descriptor)
                    {
                        Ok(coupled) => (None, None, Some(coupled), None),
                        Err(mut reasons) => {
                            errors.append(&mut reasons);
                            (None, None, None, None)
                        }
                    }
                }
                Ok(descriptor) => (Some(descriptor), None, None, None),
                Err(mut reasons) => {
                    errors.append(&mut reasons);
                    (None, None, None, None)
                }
            };
        let fdm_object_cells = fdm_gpu_double
            .as_ref()
            .or(fdm_cpu_double.as_ref())
            .map(|descriptor| fdm_transport_object_cells(context, descriptor))
            .unwrap_or_default();
        plans.push(ResolvedSpinTransportPlanIR {
            module_id: module.id.clone(),
            current_source_id: module.current_source_id.clone(),
            resolved_coupling: coupling,
            requested_execution: requested.clone(),
            resolved_discretization: BackendTarget::Fdm,
            resolved_device: if public_gpu_m1_candidate {
                ExecutionDevice::Gpu
            } else {
                ExecutionDevice::Cpu
            },
            resolved_precision: ExecutionPrecision::Double,
            resolved_execution_mode: problem.validation_profile.execution_mode,
            constitutive_version: module.constitutive_version.clone(),
            operator_version: module.solver.operator_version.clone(),
            physical_residual_version: module.solver.physical_residual_version.clone(),
            capabilities: if transient {
                vec![
                    "transport.charge.ohmic".to_string(),
                    "transport.spin.transient_drift_diffusion".to_string(),
                    "transport.spin.direct_she".to_string(),
                    "transport.coupling.one_way".to_string(),
                ]
            } else if reciprocal {
                let mut capabilities = vec![
                    "transport.charge.magnetoresistive".to_string(),
                    "transport.spin.steady_drift_diffusion".to_string(),
                    "transport.spin.direct_she".to_string(),
                    "transport.spin.inverse_she".to_string(),
                    "transport.spin.mixing_conductance".to_string(),
                    "transport.coupling.bidirectional".to_string(),
                ];
                if requests_sml_reservoir {
                    capabilities.push("transport.spin.memory_loss".to_string());
                }
                capabilities
            } else {
                vec![
                    "transport.charge.ohmic".to_string(),
                    "transport.spin.steady_drift_diffusion".to_string(),
                    "transport.spin.direct_she".to_string(),
                    "transport.coupling.one_way".to_string(),
                ]
            },
            inserted_default_boundaries: if inserted_all_spin_defaults {
                vec!["all_unassigned_external_surfaces".to_string()]
            } else {
                Vec::new()
            },
            fdm_object_cells,
            fdm_cpu_double,
            fdm_gpu_double,
            fdm_cpu_double_reciprocal,
            fdm_cpu_double_transient,
            fem_cpu_double: None,
            fem_tier2_broken_h1: None,
            fdm_multilayer_tier2: None,
        });
    }
    if errors.is_empty() {
        Ok(plans)
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn fdm_transport_object_cells(
    context: &FdmSpinTransportResolutionContext<'_>,
    descriptor: &ResolvedFdmSpinTransportIR,
) -> BTreeMap<String, fullmag_ir::FdmTransportObjectCellsIR> {
    let Some(object_masks) = context.object_masks_by_id else {
        return BTreeMap::new();
    };

    fn intersect_ranges(object: &[bool], active: &[bool]) -> Vec<[usize; 2]> {
        let mut ranges: Vec<[usize; 2]> = Vec::new();
        for (index, (&owned, &active)) in object.iter().zip(active).enumerate() {
            if !owned || !active {
                continue;
            }
            match ranges.last_mut() {
                Some(range) if range[1] == index => range[1] += 1,
                _ => ranges.push([index, index + 1]),
            }
        }
        ranges
    }

    object_masks
        .iter()
        .filter_map(|(id, mask)| {
            if mask.len() != descriptor.charge_active_cells.len()
                || mask.len() != descriptor.spin_active_cells.len()
            {
                return None;
            }
            let charge = intersect_ranges(mask, &descriptor.charge_active_cells);
            let spin = intersect_ranges(mask, &descriptor.spin_active_cells);
            (!charge.is_empty() || !spin.is_empty())
                .then(|| (id.clone(), fullmag_ir::FdmTransportObjectCellsIR { charge, spin }))
        })
        .collect()
}

fn bounded_public_fdm_gpu_m1_scope_reasons(
    problem: &ProblemIR,
    module: &fullmag_ir::SpinTransportModuleIR,
    resolved_backend: BackendTarget,
    source_model: fullmag_ir::CurrentTransportModelIR,
    coupling: fullmag_ir::TransportCouplingIR,
    charge_definition: Option<&fullmag_ir::ChargeTransportDefinitionIR>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let requested = &module.requested_execution;
    if problem.backend_policy.requested_backend != BackendTarget::Fdm
        || resolved_backend != BackendTarget::Fdm
        || requested.discretization != BackendTarget::Fdm
    {
        reasons.push("execution.discretization=not_explicit_fdm".into());
    }
    if requested.device != ExecutionDevice::Gpu {
        reasons.push("execution.device=not_explicit_gpu".into());
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || requested.precision != ExecutionPrecision::Double
    {
        reasons.push("execution.precision=not_double".into());
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict
        || requested.execution_mode != fullmag_ir::ExecutionMode::Strict
    {
        reasons.push("execution.mode=not_strict".into());
    }

    let runtime_selection = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(serde_json::Value::as_object);
    if runtime_selection
        .and_then(|selection| selection.get("backend"))
        .and_then(serde_json::Value::as_str)
        != Some("fdm")
    {
        reasons.push("runtime_selection.backend=not_explicit_fdm".into());
    }
    if !runtime_selection
        .and_then(|selection| selection.get("device"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|device| matches!(device, "gpu" | "cuda"))
    {
        reasons.push("runtime_selection.device=not_explicit_gpu".into());
    }
    if runtime_selection
        .and_then(|selection| selection.get("execution_precision"))
        .and_then(serde_json::Value::as_str)
        != Some("double")
    {
        reasons.push("runtime_selection.precision=not_double".into());
    }
    if runtime_selection
        .and_then(|selection| selection.get("execution_mode"))
        .and_then(serde_json::Value::as_str)
        != Some("strict")
    {
        reasons.push("runtime_selection.mode=not_strict".into());
    }
    if runtime_selection
        .and_then(|selection| selection.get("gpu_count"))
        .and_then(serde_json::Value::as_u64)
        != Some(1)
    {
        reasons.push("runtime_selection.gpu_count=not_one".into());
    }

    if module.mode != fullmag_ir::SpinTransportModeIR::Steady
        || coupling != fullmag_ir::TransportCouplingIR::OneWay
        || source_model != fullmag_ir::CurrentTransportModelIR::OhmicPoisson
    {
        reasons.push("physics=not_steady_one_way_m1".into());
    }
    if module.solver.engine != "native_m1_v1" {
        reasons.push("spin_solver=not_native_m1_v1".into());
    }
    if charge_definition.is_none_or(|charge| charge.solver.engine != "cg") {
        reasons.push("charge_solver=not_cg".into());
    }
    if module
        .interfaces
        .iter()
        .filter(|interface| matches!(interface, SpinInterfaceIR::MixingConductance { .. }))
        .count()
        != 1
    {
        reasons.push("mixing_interface=requires_exactly_one_family".into());
    }
    if problem
        .pbc
        .as_ref()
        .is_some_and(|periodicity| periodicity.has_any_periodic())
    {
        reasons.push("periodic_transport=unsupported".into());
    }
    if problem
        .temperature
        .is_some_and(|temperature| temperature > 0.0)
        || problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, fullmag_ir::EnergyTermIR::ThermalNoise { .. }))
    {
        reasons.push("thermal_noise=unsupported".into());
    }
    if problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            fullmag_ir::EnergyTermIR::OerstedCylinder { .. }
                | fullmag_ir::EnergyTermIR::OerstedField { .. }
        )
    }) {
        reasons.push("oersted_coupling=unsupported".into());
    }
    reasons
}

fn materialize_transient_descriptor(
    module: &fullmag_ir::SpinTransportModuleIR,
    context: &FdmSpinTransportResolutionContext<'_>,
    steady_operator: ResolvedFdmSpinTransportIR,
) -> Result<ResolvedFdmTransientSpinTransportIR, Vec<String>> {
    let count = steady_operator.spin_active_cells.len();
    let mut capacitance = vec![0.0; count];
    let mut formula_versions = vec![String::new(); count];
    let mut assigned = vec![false; count];
    for assignment in &module.materials {
        let value = assignment
            .material
            .resolved_spin_capacitance_as_per_v_m3()
            .ok_or_else(|| {
                vec![format!(
                    "spin transport '{}' transient material is missing physical spin capacitance or density of states",
                    module.id
                )]
            })?;
        let formula_version = assignment
            .material
            .capacitance_formula_version
            .as_deref()
            .filter(|version| !version.trim().is_empty())
            .ok_or_else(|| {
                vec![format!(
                    "spin transport '{}' transient material is missing capacitance formula version",
                    module.id
                )]
            })?;
        let mask = resolve_region_mask(&assignment.region, context, "transient spin material")?;
        for cell in 0..count {
            if mask[cell] && steady_operator.spin_active_cells[cell] {
                if assigned[cell] {
                    return Err(vec![format!(
                        "spin transport '{}' has overlapping transient capacitance assignments at cell {cell}",
                        module.id
                    )]);
                }
                assigned[cell] = true;
                capacitance[cell] = value;
                formula_versions[cell] = formula_version.to_string();
            }
        }
    }
    require_complete_assignment(
        &steady_operator.spin_active_cells,
        &assigned,
        "transient spin capacitance",
    )?;
    Ok(ResolvedFdmTransientSpinTransportIR {
        descriptor_schema: "fullmag.fdm.transient_spin_transport_descriptor.v1".to_string(),
        steady_operator,
        spin_capacitance_as_per_v_m3: capacitance,
        capacitance_formula_versions: formula_versions,
        transient_formula_version: "transient_spin_balance.fullmag.v1".to_string(),
        integrator: fullmag_ir::CoupledSpinIntegratorIR::CoupledImexArk2,
        integrator_version: "coupled_imex_ark2.v1".to_string(),
    })
}

fn materialize_m2_descriptor(
    module: &fullmag_ir::SpinTransportModuleIR,
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    context: &FdmSpinTransportResolutionContext<'_>,
    base: ResolvedFdmSpinTransportIR,
) -> Result<ResolvedFdmCoupledSpinTransportIR, Vec<String>> {
    if base.charge_active_cells != base.spin_active_cells {
        return Err(vec![format!(
            "spin transport '{}' M2 requires identical charge and spin domains",
            module.id
        )]);
    }
    for boundary in &base.spin_boundaries {
        if boundary.condition == ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient
            && !base.charge_boundaries.iter().any(|charge_boundary| {
                charge_boundary.face == boundary.face
                    && matches!(charge_boundary.condition, ResolvedChargeBoundaryConditionIR::Voltage { .. })
            })
        {
            return Err(vec![format!(
                "spin transport '{}' homogeneous spin-potential gradient requires a voltage boundary on the same face; fallback=none",
                module.id
            )]);
        }
    }
    if charge.gauge != fullmag_ir::ChargePotentialGaugeIR::DirichletReference {
        return Err(vec![format!(
            "spin transport '{}' M2 CPU v1 requires a Dirichlet voltage reference",
            module.id
        )]);
    }
    if base.spin_boundaries.iter().any(|boundary| {
        matches!(
            boundary.condition,
            ResolvedSpinBoundaryConditionIR::PeriodicSpin
        )
    }) {
        return Err(vec![format!(
            "spin transport '{}' M2 CPU v1 does not support periodic spin boundaries",
            module.id
        )]);
    }
    if base
        .interfaces
        .iter()
        .any(|interface| matches!(interface.law, ResolvedSpinInterfaceLawIR::Transparent))
    {
        return Err(vec![format!(
            "spin transport '{}' M2 CPU v1 requires explicit mixing-conductance laws at cross-material interfaces",
            module.id
        )]);
    }
    let nonlinear_solver = module.solver.reciprocal_nonlinear.clone().ok_or_else(|| {
        vec![format!(
            "spin transport '{}' M2 requires reciprocal_nonlinear solver policy",
            module.id
        )]
    })?;
    let count = base.charge_active_cells.len();
    let mut sigma_parallel = vec![0.0; count];
    let mut sigma_perpendicular = vec![0.0; count];
    let mut sigma_ahe = vec![0.0; count];
    let mut assigned = vec![false; count];
    for assignment in &charge.materials {
        let parallel = assignment.material.sigma_parallel_spm.ok_or_else(|| {
            vec![format!(
                "spin transport '{}' M2 charge material requires sigma_parallel_Spm",
                module.id
            )]
        })?;
        let perpendicular = assignment.material.sigma_perpendicular_spm.ok_or_else(|| {
            vec![format!(
                "spin transport '{}' M2 charge material requires sigma_perpendicular_Spm",
                module.id
            )]
        })?;
        let ahe = assignment.material.sigma_ahe_spm.ok_or_else(|| {
            vec![format!(
                "spin transport '{}' M2 charge material requires sigma_AHE_Spm",
                module.id
            )]
        })?;
        let mask = resolve_region_mask(&assignment.region, context, "M2 charge material")?;
        for cell in 0..count {
            if mask[cell] && base.charge_active_cells[cell] {
                if assigned[cell] {
                    return Err(vec![format!(
                        "M2 charge material assignments overlap at cell {cell}"
                    )]);
                }
                assigned[cell] = true;
                sigma_parallel[cell] = parallel;
                sigma_perpendicular[cell] = perpendicular;
                sigma_ahe[cell] = ahe;
            }
        }
    }
    require_complete_assignment(&base.charge_active_cells, &assigned, "M2 charge material")?;
    let reciprocal_materials: Vec<ResolvedReciprocalMaterialIR> = (0..count)
        .map(|cell| ResolvedReciprocalMaterialIR {
            sigma_spm: base.charge_conductivity_spm[cell],
            sigma_spin_spm: base.spin_conductivity_spm[cell],
            sigma_parallel_spm: sigma_parallel[cell],
            sigma_perpendicular_spm: sigma_perpendicular[cell],
            sigma_ahe_spm: sigma_ahe[cell],
            polarization_p: base.polarization_p[cell],
            theta_sh: base.theta_sh[cell],
        })
        .collect();
    if base.magnetic_active_mask.len() != count {
        return Err(vec![format!("spin transport '{}' M2 magnetic mask does not match the common grid", module.id)]);
    }
    for cell in 0..count {
        let magnetic = base.magnetic_active_mask[cell];
        if magnetic && !base.charge_active_cells[cell] {
            return Err(vec![format!("spin transport '{}' M2 magnetic domain is outside transport at cell {cell}", module.id)]);
        }
        if !magnetic && base.charge_active_cells[cell] {
            let material = &reciprocal_materials[cell];
            let reaction = &base.reactions[cell];
            if material.polarization_p != 0.0
                || material.sigma_parallel_spm != material.sigma_perpendicular_spm
                || material.sigma_ahe_spm != 0.0
                || reaction.exchange_m.is_some()
                || reaction.dephasing_m.is_some()
                || base.torque_target_cells[cell]
            {
                return Err(vec![format!("spin transport '{}' M2 nonmagnetic cell {cell} has magnetic coefficients or torque target", module.id)]);
            }
        }
    }
    Ok(ResolvedFdmCoupledSpinTransportIR {
        descriptor_schema: "fullmag.fdm.coupled_spin_transport_descriptor.v2".to_string(),
        magnetic_active_mask: base.magnetic_active_mask,
        time_envelope: base.time_envelope,
        active_cells: base.charge_active_cells,
        reciprocal_materials,
        reactions: base.reactions,
        region_ids: base.region_ids,
        charge_boundaries: base.charge_boundaries,
        spin_boundaries: base.spin_boundaries,
        interfaces: base.interfaces,
        torque_target_cells: base.torque_target_cells,
        saturation_magnetization_apm: base.saturation_magnetization_apm,
        gamma_e_rad_per_s_t: base.gamma_e_rad_per_s_t,
        linear_solver: module.solver.linear.clone(),
        nonlinear_solver,
        operator_version: module.solver.operator_version.clone(),
        physical_residual_version: module.solver.physical_residual_version.clone(),
        constitutive_version: module.constitutive_version.clone(),
        torque_formula_version: base.torque_formula_version,
        oersted_source_bound: base.oersted_source_bound,
    })
}

const FEM_CONSTITUTIVE_VERSION: &str = "transport_constitutive.one_way.fullmag.v1";
const FEM_OPERATOR_VERSION: &str = "fem_charge_spin_conforming_h1_p1.transparent.v1";
const FEM_M2_CONSTITUTIVE_VERSION: &str = "transport_constitutive.reciprocal.fullmag.v1";
const FEM_M2_OPERATOR_VERSION: &str = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1";
pub(crate) const FEM_TIER2_BROKEN_H1_OPERATOR_VERSION: &str = "fem_charge_spin_broken_h1_mortar.v1";
const FEM_RESIDUAL_VERSION: &str = "transport_balance_integrated_l2.v1";
const FEM_CHARGE_OPERATOR_VERSION: &str = "fem_charge_conforming_h1_p1.transparent.v1";
const FEM_CHARGE_RESIDUAL_VERSION: &str = "charge_balance_integrated_l2.v1";

pub(crate) fn resolve_fem_charge_only_transport(
    problem: &ProblemIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    allow_antenna_current_terminals: bool,
) -> Result<Vec<ResolvedChargeTransportPlanIR>, PlanError> {
    let mut plans = Vec::new();
    let mut errors = Vec::new();
    for module in &problem.current_modules {
        let fullmag_ir::CurrentModuleIR::CurrentTransport {
            name,
            model,
            coupling,
            time_envelope,
            definition,
            ..
        } = module
        else {
            continue;
        };
        match physics_module_execution_enabled(problem, "current_transport", name) {
            Ok(Some(false)) => continue,
            Ok(Some(true) | None) => {}
            Err(mut reasons) => {
                errors.append(&mut reasons);
                continue;
            }
        }
        if problem
            .spin_transport_modules
            .iter()
            .any(|spin| spin.current_source_id == *name)
        {
            continue;
        }
        if *model == fullmag_ir::CurrentTransportModelIR::PrescribedDensity {
            continue;
        }
        if !allow_antenna_current_terminals
            && crate::mtj::is_mtj_circuit_antenna_stage_current_transport(problem, name)
        {
            continue;
        }

        let prefix = format!("FEM charge transport '{name}'");
        if *model != fullmag_ir::CurrentTransportModelIR::OhmicPoisson
            || *coupling != fullmag_ir::TransportCouplingIR::OneWay
        {
            errors.push(format!(
                "{prefix} charge-only execution requires one-way ohmic_poisson; reciprocal/magnetoresistive transport requires a bound spin transport plan"
            ));
            continue;
        }
        if !matches!(
            problem.backend_policy.requested_backend,
            BackendTarget::Fem | BackendTarget::Auto
        ) {
            errors.push(format!("{prefix} requested a non-FEM discretization"));
        }
        let Some(charge) = definition.as_ref() else {
            errors.push(format!(
                "{prefix} requires a complete CurrentTransportIR definition"
            ));
            continue;
        };
        if charge.gauge == fullmag_ir::ChargePotentialGaugeIR::TerminalReference
            && !allow_antenna_current_terminals
        {
            errors.push(format!(
                "{prefix} terminal-reference current electrodes require a dedicated antenna field-solve stage"
            ));
            continue;
        }
        if time_envelope.is_some() {
            errors.push(format!(
                "{prefix} charge-only FEM CPU/double does not yet support a time_envelope; dynamic charge/Oersted stage coupling fails closed"
            ));
        }
        if charge.structured_current_closure.is_some() {
            errors.push(format!(
                "{prefix} structured_current_closure requires detached coincident-v2 mesh/view materialization before FEM execution; v1 remains FDM-only"
            ));
        }
        if !matches!(charge.solver.engine.as_str(), "auto" | "cg") {
            errors.push(format!("{prefix} requires charge solver engine auto or cg"));
        }
        if charge.solver.linear.absolute_tolerance != 0.0 {
            errors.push(format!(
                "{prefix} currently requires charge absolute_tolerance=0"
            ));
        }
        if charge.solver.operator_version != FEM_CHARGE_OPERATOR_VERSION
            || charge.solver.physical_residual_version != FEM_CHARGE_RESIDUAL_VERSION
        {
            errors.push(format!(
                "{prefix} requests an unsupported charge operator/residual version"
            ));
        }
        if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
            errors.push(format!("{prefix} requires double precision"));
        }
        if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
            errors.push(format!("{prefix} requires execution_mode=strict"));
        }
        let requested_device = match crate::util::runtime_device_request(problem) {
            Some("cpu") => ExecutionDevice::Cpu,
            Some("gpu" | "cuda") => {
                errors.push(format!(
                    "{prefix} requested GPU, but charge-only FEM has no GPU realization and cannot fall back silently"
                ));
                ExecutionDevice::Gpu
            }
            _ => ExecutionDevice::Auto,
        };
        if errors.iter().any(|reason| reason.starts_with(&prefix)) {
            continue;
        }

        let oersted_source_bound = problem.energy_terms.iter().any(|term| {
            matches!(
                term,
                fullmag_ir::EnergyTermIR::OerstedField { source, .. } if source == name
            )
        });
        match materialize_fem_charge_components(
            charge,
            mesh,
            object_segments,
            mesh_parts,
            "charge transport",
            name,
            name,
            false,
        ) {
            Ok(components) => {
                if oersted_source_bound && components.conservative_current_view.is_none() {
                    errors.push(format!(
                        "{prefix} binds Oersted and therefore requires a complete conservative_current_view"
                    ));
                    continue;
                }
                let inserted_default_boundaries = if charge.boundaries.is_empty() {
                    vec!["charge:all_external_surfaces=insulating".into()]
                } else {
                    Vec::new()
                };
                plans.push(ResolvedChargeTransportPlanIR {
                    module_id: name.clone(),
                    resolved_coupling: *coupling,
                    requested_execution: RequestedTransportExecutionIR {
                        discretization: problem.backend_policy.requested_backend,
                        device: requested_device,
                        precision: problem.backend_policy.execution_precision,
                        execution_mode: problem.validation_profile.execution_mode,
                    },
                    resolved_discretization: BackendTarget::Fem,
                    resolved_device: ExecutionDevice::Cpu,
                    resolved_precision: ExecutionPrecision::Double,
                    resolved_execution_mode: problem.validation_profile.execution_mode,
                    operator_version: charge.solver.operator_version.clone(),
                    physical_residual_version: charge.solver.physical_residual_version.clone(),
                    capabilities: vec![
                        "transport.charge.ohmic".into(),
                        "transport.charge.fem_cpu_double".into(),
                        "transport.coupling.one_way".into(),
                    ],
                    inserted_default_boundaries,
                    antenna_field_solution_request: None,
                    fem_cpu_double: Some(ResolvedFemChargeTransportIR {
                        descriptor_schema: "fullmag.fem.charge_transport_descriptor.v1".into(),
                        charge_definition: charge.clone(),
                        time_envelope: None,
                        charge_domain: components.charge_domain,
                        charge_insulating_boundaries: components.charge_insulating_boundaries,
                        charge_driven_boundaries: components.charge_driven_boundaries,
                        charge_conductivity_spm_per_element: components
                            .charge_conductivity_spm_per_element,
                        charge_gauge: charge.gauge,
                        charge_solver: charge.solver.clone(),
                        charge_dirichlet: components.charge_dirichlet,
                        resolved_charge_engine: "cg".into(),
                        stage_coupling: if oersted_source_bound {
                            "fem_charge_then_oersted_once.v1".into()
                        } else {
                            "fem_charge_once.v1".into()
                        },
                        capability_status: "reference_executable".into(),
                        implementation_state: "executable".into(),
                        validation_state: "affine_runtime_contract_validated".into(),
                        validation_scope: "fem_cpu_double_conforming_h1_p1_charge_only".into(),
                        oersted_source_bound,
                        conservative_current_view: components.conservative_current_view,
                    }),
                });
            }
            Err(mut reasons) => errors.append(&mut reasons),
        }
    }
    if errors.is_empty() {
        Ok(plans)
    } else {
        Err(PlanError { reasons: errors })
    }
}

pub(crate) fn resolve_m1_fem_spin_transport(
    problem: &ProblemIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    initial_magnetization: &[[f64; 3]],
    saturation_magnetization_apm: f64,
    gamma0_m_per_a_s: f64,
) -> Result<Vec<ResolvedSpinTransportPlanIR>, PlanError> {
    resolve_m1_fem_spin_transport_with_cert(
        problem,
        mesh,
        object_segments,
        mesh_parts,
        initial_magnetization,
        saturation_magnetization_apm,
        gamma0_m_per_a_s,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_m1_fem_spin_transport_with_cert(
    problem: &ProblemIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    initial_magnetization: &[[f64; 3]],
    saturation_magnetization_apm: f64,
    gamma0_m_per_a_s: f64,
    cert_v3: Option<&fullmag_ir::MixedLayerTopologyCertificateV3IR>,
    ms_element_field: Option<&[f64]>,
) -> Result<Vec<ResolvedSpinTransportPlanIR>, PlanError> {
    let active_graph = resolve_active_transport_graph(problem)?;
    let mut plans = Vec::with_capacity(problem.spin_transport_modules.len());
    let mut errors = Vec::new();
    for module in &problem.spin_transport_modules {
        if !active_graph.spin_module_ids.contains(&module.id) {
            continue;
        }
        if module.solver.operator_version == FEM_TIER2_BROKEN_H1_OPERATOR_VERSION {
            match resolve_fem_tier2_broken_h1_spin_transport(
                problem,
                module,
                mesh,
                object_segments,
                mesh_parts,
                initial_magnetization,
                saturation_magnetization_apm,
                gamma0_m_per_a_s,
                cert_v3,
                ms_element_field,
                &active_graph,
            ) {
                Ok(plan) => plans.push(plan),
                Err(mut reasons) => errors.append(&mut reasons),
            }
            continue;
        }
        let prefix = format!("FEM spin transport '{}'", module.id);
        if module.boundaries.iter().any(|boundary| {
            matches!(boundary, SpinBoundaryIR::HomogeneousSpinPotentialGradient { .. })
        }) {
            errors.push(format!(
                "{prefix} homogeneous spin-potential gradient is unsupported; requires steady reciprocal M2 FDM/CPU/double/strict; fallback=none"
            ));
            continue;
        }
        let requested = &module.requested_execution;
        if !matches!(
            requested.discretization,
            BackendTarget::Fem | BackendTarget::Auto
        ) {
            errors.push(format!("{prefix} requested a non-FEM discretization"));
        }
        if !matches!(
            requested.device,
            ExecutionDevice::Cpu | ExecutionDevice::Auto
        ) {
            errors.push(format!("{prefix} requested GPU, but bounded FEM steady transport has no GPU realization and cannot fall back silently"));
        }
        if requested.precision != ExecutionPrecision::Double
            || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        {
            errors.push(format!(
                "{prefix} requires requested and enclosing double precision"
            ));
        }
        if requested.execution_mode != fullmag_ir::ExecutionMode::Strict {
            errors.push(format!("{prefix} requires execution_mode=strict"));
        }
        if module.mode != fullmag_ir::SpinTransportModeIR::Steady {
            errors.push(format!("{prefix} supports steady mode only"));
        }
        if !matches!(module.solver.engine.as_str(), "auto" | "gmres") {
            errors.push(format!(
                "{prefix} requires spin solver engine auto or gmres"
            ));
        }
        if module.solver.linear.absolute_tolerance != 0.0 {
            errors.push(format!(
                "{prefix} currently requires spin absolute_tolerance=0"
            ));
        }
        if module
            .interfaces
            .iter()
            .any(|interface| matches!(interface, SpinInterfaceIR::MixingConductance { .. }))
        {
            errors.push(format!(
                "{prefix} mixing/SML requires the unavailable broken-H1 mortar realization"
            ));
        }
        let source = problem
            .current_modules
            .iter()
            .find_map(|source| match source {
                fullmag_ir::CurrentModuleIR::CurrentTransport {
                    name,
                    model,
                    coupling,
                    time_envelope,
                    definition,
                    ..
                } if name == &module.current_source_id => Some((
                    *model,
                    *coupling,
                    time_envelope.as_ref(),
                    definition.as_ref(),
                )),
                _ => None,
            });
        let Some((model, coupling, time_envelope, Some(charge))) = source else {
            errors.push(format!(
                "{prefix} requires a complete CurrentTransportIR source '{}'",
                module.current_source_id
            ));
            continue;
        };
        if charge.gauge == fullmag_ir::ChargePotentialGaugeIR::TerminalReference {
            errors.push(format!(
                "{prefix} terminal-reference current electrodes require a dedicated antenna field-solve stage"
            ));
            continue;
        }
        let reciprocal = coupling == fullmag_ir::TransportCouplingIR::Bidirectional;
        let expected_model = if reciprocal {
            fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson
        } else {
            fullmag_ir::CurrentTransportModelIR::OhmicPoisson
        };
        let expected_constitutive = if reciprocal {
            FEM_M2_CONSTITUTIVE_VERSION
        } else {
            FEM_CONSTITUTIVE_VERSION
        };
        let expected_operator = if reciprocal {
            FEM_M2_OPERATOR_VERSION
        } else {
            FEM_OPERATOR_VERSION
        };
        if model != expected_model {
            errors.push(format!(
                "{prefix} source '{}' model is inconsistent with bounded FEM steady transport coupling",
                module.current_source_id
            ));
            continue;
        }
        if module.constitutive_version != expected_constitutive
            || module.solver.operator_version != expected_operator
            || module.solver.physical_residual_version != FEM_RESIDUAL_VERSION
        {
            errors.push(format!(
                "{prefix} requests an unsupported constitutive/operator/residual version"
            ));
        }
        if reciprocal {
            if !matches!(charge.solver.engine.as_str(), "auto" | "block_gmres") {
                errors.push(format!(
                    "{prefix} M2 requires charge solver engine auto or block_gmres"
                ));
            }
            if module.solver.reciprocal_nonlinear.is_some() {
                errors.push(format!(
                    "{prefix} bounded FEM M2 is a single linear monolithic solve; reciprocal_nonlinear policy is not executable"
                ));
            }
        } else if !matches!(charge.solver.engine.as_str(), "auto" | "cg") {
            errors.push(format!("{prefix} requires charge solver engine auto or cg"));
        }
        if charge.solver.linear.absolute_tolerance != 0.0 {
            errors.push(format!(
                "{prefix} currently requires charge absolute_tolerance=0"
            ));
        }
        let charge_operator_ok = if reciprocal {
            charge.solver.operator_version == FEM_M2_OPERATOR_VERSION
                && charge.solver.physical_residual_version == FEM_RESIDUAL_VERSION
        } else {
            charge.solver.operator_version == FEM_CHARGE_OPERATOR_VERSION
                && charge.solver.physical_residual_version == FEM_CHARGE_RESIDUAL_VERSION
        };
        if !charge_operator_ok {
            errors.push(format!(
                "{prefix} requests an unsupported charge operator/residual version"
            ));
        }
        if charge.solver.linear != module.solver.linear {
            errors.push(format!(
                "{prefix} bounded FEM ABI requires identical charge and spin linear solver policies"
            ));
        }
        if initial_magnetization.len() != mesh.nodes.len() {
            errors.push(format!(
                "{prefix} magnetization length does not match FEM nodes"
            ));
        }

        let descriptor = materialize_fem_descriptor(
            problem,
            module,
            charge,
            mesh,
            object_segments,
            mesh_parts,
            saturation_magnetization_apm,
            gamma0_m_per_a_s,
            reciprocal,
            time_envelope,
            &active_graph,
        );
        match descriptor {
            Ok(descriptor) => plans.push(ResolvedSpinTransportPlanIR {
                module_id: module.id.clone(),
                current_source_id: module.current_source_id.clone(),
                resolved_coupling: coupling,
                requested_execution: requested.clone(),
                resolved_discretization: BackendTarget::Fem,
                resolved_device: ExecutionDevice::Cpu,
                resolved_precision: ExecutionPrecision::Double,
                resolved_execution_mode: problem.validation_profile.execution_mode,
                constitutive_version: module.constitutive_version.clone(),
                operator_version: module.solver.operator_version.clone(),
                physical_residual_version: module.solver.physical_residual_version.clone(),
                capabilities: if reciprocal {
                    vec![
                        "transport.charge.magnetoresistive".into(),
                        "transport.spin.steady_drift_diffusion".into(),
                        "transport.spin.direct_she".into(),
                        "transport.spin.inverse_she".into(),
                        "transport.coupling.bidirectional".into(),
                    ]
                } else {
                    vec![
                        "transport.charge.ohmic".into(),
                        "transport.spin.steady_drift_diffusion".into(),
                        "transport.spin.direct_she".into(),
                        "transport.coupling.one_way".into(),
                    ]
                },
                inserted_default_boundaries: inserted_fem_default_boundaries(charge, module),
                fdm_object_cells: BTreeMap::new(),
                fdm_cpu_double: None,
                fdm_gpu_double: None,
                fdm_cpu_double_reciprocal: None,
                fdm_cpu_double_transient: None,
                fem_cpu_double: Some(descriptor),
                fem_tier2_broken_h1: None,
                fdm_multilayer_tier2: None,
            }),
            Err(mut reasons) => errors.append(&mut reasons),
        }
    }
    if errors.is_empty() {
        Ok(plans)
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn resolve_tier2_charge_dirichlet_nodes(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<(Vec<u32>, Vec<f64>), Vec<String>> {
    let mut by_node = BTreeMap::<u32, f64>::new();
    for boundary in &charge.boundaries {
        match boundary {
            ChargeBoundaryIR::VoltageElectrode {
                id,
                surfaces,
                potential_v,
            } => {
                if !potential_v.is_finite() {
                    return Err(vec![format!(
                        "FEM Tier-2 charge boundary 'voltage:{id}' has non-finite potential"
                    )]);
                }
                for surface in surfaces {
                    let resolved = resolve_fem_surface_selector(
                        mesh,
                        mesh_parts,
                        &surface.object_id,
                        &surface.surface_id,
                        None,
                    )
                    .map_err(|reason| vec![reason])?;
                    for nid in resolved.node_indices {
                        if let Some(&prev) = by_node.get(&nid) {
                            if (prev - *potential_v).abs() > 1.0e-13 {
                                return Err(vec![format!(
                                    "conflicting charge Dirichlet potentials on shared FEM boundary node {nid}"
                                )]);
                            }
                        } else {
                            by_node.insert(nid, *potential_v);
                        }
                    }
                }
            }
            ChargeBoundaryIR::Insulating { .. } => {}
            ChargeBoundaryIR::EquipotentialCurrentTerminal { id, .. } => {
                return Err(vec![format!(
                    "FEM Tier-2 charge boundary 'current_terminal:{id}' is unsupported; use VoltageElectrode"
                )]);
            }
            ChargeBoundaryIR::NormalCurrentElectrode { .. } => {
                return Err(vec![
                    "normal-current electrodes are unsupported by FEM Tier-2".into(),
                ]);
            }
        }
    }
    Ok(by_node.into_iter().unzip())
}

fn resolve_tier2_spin_dirichlet_nodes(
    module: &fullmag_ir::SpinTransportModuleIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<(Vec<u32>, Vec<[f64; 3]>), Vec<String>> {
    let mut by_node = BTreeMap::<u32, [f64; 3]>::new();
    for boundary in &module.boundaries {
        let (label, surfaces, val) = match boundary {
            fullmag_ir::SpinBoundaryIR::SpinSink { id, surfaces } => {
                (format!("spin_sink:{id}"), surfaces.as_slice(), [0.0; 3])
            }
            fullmag_ir::SpinBoundaryIR::SpecifiedSpinPotential {
                id,
                surfaces,
                spin_potential_v,
            } => (
                format!("specified_spin_potential:{id}"),
                surfaces.as_slice(),
                *spin_potential_v,
            ),
            fullmag_ir::SpinBoundaryIR::SpinInsulating { .. } => continue,
            fullmag_ir::SpinBoundaryIR::HomogeneousSpinPotentialGradient { .. } => {
                return Err(vec![
                    "homogeneous spin-potential gradient is unsupported by FEM; fallback=none".into(),
                ]);
            }
            fullmag_ir::SpinBoundaryIR::SpecifiedSpinFlux { .. } => {
                return Err(vec![
                    "specified spin flux is unsupported by FEM M1 C ABI".into(),
                ]);
            }
            fullmag_ir::SpinBoundaryIR::PeriodicSpin { .. } => {
                return Err(vec![
                    "periodic spin boundaries are unsupported by FEM conforming-H1 M1".into(),
                ]);
            }
        };
        if !val.iter().all(|v| v.is_finite()) {
            return Err(vec![format!(
                "FEM Tier-2 spin boundary '{label}' has non-finite potential"
            )]);
        }
        for surface in surfaces {
            let resolved = resolve_fem_surface_selector(
                mesh,
                mesh_parts,
                &surface.object_id,
                &surface.surface_id,
                None,
            )
            .map_err(|reason| vec![reason])?;
            for nid in resolved.node_indices {
                if let Some(&prev) = by_node.get(&nid) {
                    if (0..3).any(|c| (prev[c] - val[c]).abs() > 1.0e-13) {
                        return Err(vec![format!(
                            "conflicting spin Dirichlet potentials on shared FEM boundary node {nid}"
                        )]);
                    }
                } else {
                    by_node.insert(nid, val);
                }
            }
        }
    }
    Ok(by_node.into_iter().unzip())
}

fn is_positive_unit_vec(v: [f64; 3]) -> Option<[f64; 3]> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n.is_finite() && n > 1.0e-12 {
        Some([v[0] / n, v[1] / n, v[2] / n])
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_fem_tier2_broken_h1_spin_transport(
    problem: &ProblemIR,
    module: &fullmag_ir::SpinTransportModuleIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    initial_magnetization: &[[f64; 3]],
    saturation_magnetization_apm: f64,
    gamma0_m_per_a_s: f64,
    cert_v3: Option<&fullmag_ir::MixedLayerTopologyCertificateV3IR>,
    ms_element_field: Option<&[f64]>,
    active_graph: &ActiveTransportGraph,
) -> Result<ResolvedSpinTransportPlanIR, Vec<String>> {
    let prefix = format!("FEM Tier-2 spin transport '{}'", module.id);
    if module.boundaries.iter().any(|boundary| {
        matches!(
            boundary,
            SpinBoundaryIR::HomogeneousSpinPotentialGradient { .. }
        )
    }) {
        return Err(vec![format!(
            "{prefix} homogeneous spin-potential gradient is unsupported on FEM Tier-2; fallback=none"
        )]);
    }

    let requested = &module.requested_execution;
    if !matches!(
        requested.discretization,
        BackendTarget::Fem | BackendTarget::Auto
    ) {
        return Err(vec![format!("{prefix} requested a non-FEM discretization")]);
    }
    if requested.precision != ExecutionPrecision::Double
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        return Err(vec![format!(
            "{prefix} requires requested and enclosing double precision"
        )]);
    }
    if requested.execution_mode != fullmag_ir::ExecutionMode::Strict {
        return Err(vec![format!("{prefix} requires execution_mode=strict")]);
    }
    if module.mode != fullmag_ir::SpinTransportModeIR::Steady {
        return Err(vec![format!("{prefix} supports steady mode only")]);
    }
    if !matches!(
        module.solver.engine.as_str(),
        "auto" | "gmres" | "mumps" | "cudss" | "direct"
    ) {
        return Err(vec![format!(
            "{prefix} requires spin solver engine auto, direct, mumps, cudss, or gmres"
        )]);
    }
    if module.solver.linear.absolute_tolerance != 0.0
        || !module.solver.linear.relative_tolerance.is_finite()
        || module.solver.linear.relative_tolerance <= 0.0
        || module.solver.linear.max_iterations == 0
    {
        return Err(vec![format!(
            "{prefix} requires finite linear relative_tolerance > 0, absolute_tolerance == 0, and max_iterations > 0"
        )]);
    }

    let resolved_device = match requested.device {
        ExecutionDevice::Cpu => ExecutionDevice::Cpu,
        ExecutionDevice::Gpu => ExecutionDevice::Gpu,
        ExecutionDevice::Auto => {
            if crate::util::runtime_requests_cuda(problem) {
                ExecutionDevice::Gpu
            } else {
                ExecutionDevice::Cpu
            }
        }
    };

    let source = problem.current_modules.iter().find_map(|source| match source {
        fullmag_ir::CurrentModuleIR::CurrentTransport {
            name,
            model,
            coupling,
            time_envelope,
            definition,
            ..
        } if name == &module.current_source_id => {
            Some((*model, *coupling, time_envelope.as_ref(), definition.as_ref()))
        }
        _ => None,
    });
    let Some((model, coupling, time_envelope, Some(charge))) = source else {
        return Err(vec![format!(
            "{prefix} requires a complete CurrentTransportIR source '{}'",
            module.current_source_id
        )]);
    };
    if coupling != fullmag_ir::TransportCouplingIR::Bidirectional
        || model != fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson
    {
        return Err(vec![format!(
            "{prefix} requires bidirectional magnetoresistive_poisson current source"
        )]);
    }
    if charge.gauge != fullmag_ir::ChargePotentialGaugeIR::DirichletReference {
        return Err(vec![format!(
            "{prefix} requires DirichletReference charge potential gauge"
        )]);
    }
    if module.constitutive_version != FEM_M2_CONSTITUTIVE_VERSION
        || module.solver.physical_residual_version != FEM_RESIDUAL_VERSION
    {
        return Err(vec![format!(
            "{prefix} requires constitutive '{FEM_M2_CONSTITUTIVE_VERSION}' and residual '{FEM_RESIDUAL_VERSION}'"
        )]);
    }
    if !(charge.solver.operator_version == FEM_TIER2_BROKEN_H1_OPERATOR_VERSION
        || charge.solver.operator_version == FEM_M2_OPERATOR_VERSION)
        || charge.solver.physical_residual_version != FEM_RESIDUAL_VERSION
    {
        return Err(vec![format!(
            "{prefix} charge source '{}' uses unsupported operator/residual version",
            module.current_source_id
        )]);
    }
    if charge.solver.linear != module.solver.linear {
        return Err(vec![format!(
            "{prefix} requires identical charge and spin linear solver policies"
        )]);
    }
    if initial_magnetization.len() != mesh.nodes.len() {
        return Err(vec![format!(
            "{prefix} magnetization length does not match FEM nodes"
        )]);
    }

    // Reject legacy g_sml wire law upfront and verify MixingConductance requirements
    for interface in &module.interfaces {
        if let SpinInterfaceIR::MixingConductance {
            id,
            g_sml_spm2,
            g_up_spm2,
            g_down_spm2,
            g_r_spm2,
            g_i_spm2,
            spin_memory_loss,
            ..
        } = interface
        {
            if *g_sml_spm2 != 0.0 {
                return Err(vec![format!(
                    "{prefix} mixing interface '{id}' uses forbidden legacy g_sml_Spm2={g_sml_spm2}; author spin_memory_loss reservoir (sml_reservoir.fullmag.v2)"
                )]);
            }
            if !g_up_spm2.is_finite()
                || *g_up_spm2 < 0.0
                || !g_down_spm2.is_finite()
                || *g_down_spm2 < 0.0
                || !(*g_up_spm2 + *g_down_spm2 > 0.0)
                || !g_r_spm2.is_finite()
                || *g_r_spm2 < 0.0
                || !g_i_spm2.is_finite()
            {
                return Err(vec![format!(
                    "{prefix} mixing interface '{id}' has invalid conductances"
                )]);
            }
            if let Some(sml) = spin_memory_loss {
                if !sml.g_n_spm2.is_finite()
                    || sml.g_n_spm2 < 0.0
                    || !sml.g_f_spm2.is_finite()
                    || sml.g_f_spm2 < 0.0
                    || !sml.g_lattice_spm2.is_finite()
                    || !(sml.g_lattice_spm2 > 0.0)
                {
                    return Err(vec![format!(
                        "{prefix} mixing interface '{id}' SML reservoir requires G_N >= 0, G_F >= 0, and G_lattice > 0"
                    )]);
                }
            }
        }
    }

    // Optional tunnel barrier coupling (2A broken-H1 or 2B volumetric)
    let active_barriers: Vec<&fullmag_ir::TunnelBarrierInterfaceIR> = problem
        .tunnel_barriers
        .iter()
        .filter(|tb| tb.enabled)
        .collect();
    if active_barriers.len() > 1 {
        return Err(vec![format!(
            "{prefix} supports at most one active tunnel barrier"
        )]);
    }
    let mut barrier_elem_to_facet = BTreeMap::<u32, u32>::new();
    let tunnel_coupling = if let Some(tb) = active_barriers.first() {
        let Some(cert) = cert_v3 else {
            return Err(vec![format!(
                "{prefix} tunnel barrier '{}' requires mixed_layer_topology_certificate_v3",
                tb.id
            )]);
        };
        let resolved_tunnel = crate::mtj::resolve_fem_mtj_tunnel_transport(problem, mesh, cert)
            .map_err(|err| err.reasons)?;
        let Some(resolved_mtj) = resolved_tunnel else {
            return Err(vec![format!(
                "{prefix} tunnel barrier '{}' did not resolve on FEM",
                tb.id
            )]);
        };
        if resolved_mtj.tunnel_barriers.len() != 1 {
            return Err(vec![format!(
                "{prefix} expects exactly 1 resolved tunnel barrier for '{}', got {}",
                tb.id,
                resolved_mtj.tunnel_barriers.len()
            )]);
        }
        let tunnel = resolved_mtj.tunnel_barriers.into_iter().next().unwrap();
        if tunnel.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma {
            for (&e, &f) in tunnel
                .barrier_element_indices
                .iter()
                .zip(tunnel.barrier_element_facet_indices.iter())
            {
                barrier_elem_to_facet.insert(e, f);
            }
        }
        let tmr_0 = if let Some(t) = tb.tmr_0 {
            t
        } else {
            (tunnel.g_p_s_per_m2 - tunnel.g_ap_s_per_m2) / tunnel.g_ap_s_per_m2
        };
        let (spin_coupling_mode, polarization_t) = if tmr_0 > 0.0 {
            (
                fullmag_ir::ResolvedFemTier2TunnelSpinCouplingIR::Polarized,
                (tmr_0 / (2.0 + tmr_0)).sqrt(),
            )
        } else {
            (
                fullmag_ir::ResolvedFemTier2TunnelSpinCouplingIR::Insulating,
                0.0,
            )
        };
        Some(fullmag_ir::ResolvedFemTier2TunnelCouplingIR {
            barrier_id: tunnel.id,
            marker_name: tunnel.marker_name,
            mode: match tunnel.barrier_formulation {
                TunnelBarrierFormulationIR::BrokenH1Robin => {
                    fullmag_ir::ResolvedFemTier2TunnelModeIR::BrokenH1_2a
                }
                TunnelBarrierFormulationIR::VolumetricEffectiveSigma => {
                    fullmag_ir::ResolvedFemTier2TunnelModeIR::Volumetric2b
                }
            },
            spin_coupling_mode,
            minus_facet_nodes: tunnel.minus_facet_nodes,
            plus_facet_nodes: tunnel.plus_facet_nodes,
            barrier_element_indices: tunnel.barrier_element_indices,
            barrier_element_to_facet: tunnel.barrier_element_facet_indices,
            g_p_spm2: tunnel.g_p_s_per_m2,
            g_ap_spm2: tunnel.g_ap_s_per_m2,
            barrier_thickness_m: tunnel.barrier_thickness_m.unwrap_or(0.0),
            polarization_t,
        })
    } else {
        None
    };

    // Domains & torque targets
    let n_elems = mesh.cell_count();
    let charge_domain_mask = fem_domain_mask(
        &charge.domain,
        n_elems,
        object_segments,
        "charge domain",
    )?;
    let spin_domain_mask = fem_domain_mask(
        &module.domain,
        n_elems,
        object_segments,
        "spin domain",
    )?;

    let matching_torques: Vec<_> = problem
        .spin_torque_modules
        .iter()
        .filter_map(|torque| match torque {
            SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, solve_id, target, .. }
                if solve_id == &module.id && active_graph.torque_module_ids.contains(id) =>
            {
                Some(target)
            }
            _ => None,
        })
        .collect();
    if matching_torques.len() > 1 {
        return Err(vec![format!(
            "{prefix} has more than one active DriftDiffusionSpinTorque consumer"
        )]);
    }
    let mut torque_target_elements = vec![false; n_elems];
    let mut apply_torque_in_rk = false;
    if let Some(target) = matching_torques.into_iter().next() {
        torque_target_elements = fem_domain_mask(
            std::slice::from_ref(target),
            n_elems,
            object_segments,
            "torque target",
        )?;
        apply_torque_in_rk = true;
    }

    // Boundary disjointness + nodal BC materialization (unassigned exterior faces
    // such as curved cylinder sidewalls or volumetric barrier rims default to
    // natural homogeneous Neumann / insulating).
    if charge
        .boundaries
        .iter()
        .any(|b| matches!(b, ChargeBoundaryIR::EquipotentialCurrentTerminal { .. }))
    {
        return Err(vec![format!(
            "{prefix} EquipotentialCurrentTerminal is unsupported in FEM Tier-2; use VoltageElectrode and Insulating boundaries"
        )]);
    }
    validate_charge_tier2_boundary_disjointness(charge, mesh, mesh_parts)?;
    let (charge_dirichlet_nodes, charge_dirichlet_values_v) =
        resolve_tier2_charge_dirichlet_nodes(charge, mesh, mesh_parts)?;
    if charge_dirichlet_nodes.is_empty() {
        return Err(vec![format!(
            "{prefix} requires at least one charge VoltageElectrode node"
        )]);
    }

    validate_spin_tier2_boundary_disjointness(module, mesh, mesh_parts)?;
    let (spin_dirichlet_nodes, spin_dirichlet_values_v) =
        resolve_tier2_spin_dirichlet_nodes(module, mesh, mesh_parts)?;

    // Elementwise materials
    let mut charge_by_elem: Vec<Option<&fullmag_ir::ChargeTransportMaterialIR>> =
        vec![None; n_elems];
    for assignment in &charge.materials {
        let mask = fem_domain_mask(
            std::slice::from_ref(&assignment.region),
            n_elems,
            object_segments,
            "charge material",
        )?;
        for (idx, selected) in mask.into_iter().enumerate() {
            if selected {
                if charge_by_elem[idx].is_some() {
                    return Err(vec![format!(
                        "{prefix} overlapping charge material at element {idx}"
                    )]);
                }
                charge_by_elem[idx] = Some(&assignment.material);
            }
        }
    }
    let mut spin_by_elem: Vec<Option<&fullmag_ir::SpinTransportMaterialIR>> = vec![None; n_elems];
    for assignment in &module.materials {
        let mask = fem_domain_mask(
            std::slice::from_ref(&assignment.region),
            n_elems,
            object_segments,
            "spin material",
        )?;
        for (idx, selected) in mask.into_iter().enumerate() {
            if selected {
                if spin_by_elem[idx].is_some() {
                    return Err(vec![format!(
                        "{prefix} overlapping spin material at element {idx}"
                    )]);
                }
                spin_by_elem[idx] = Some(&assignment.material);
            }
        }
    }

    if let Some(ms_field) = ms_element_field {
        if ms_field.len() != n_elems {
            return Err(vec![format!(
                "{prefix} ms_element_field length ({}) != element count ({n_elems})",
                ms_field.len()
            )]);
        }
    }
    let magnetic_segment_elem_mask: Vec<bool> = {
        let mut mag_elem = vec![false; n_elems];
        let mut magnet_ids = BTreeSet::<&str>::new();
        for mag in &problem.magnets {
            magnet_ids.insert(mag.name.as_str());
            if let Some(oid) = mag.object_id.as_deref() {
                magnet_ids.insert(oid);
            }
            for reg in &problem.regions {
                if reg.name == mag.region {
                    magnet_ids.insert(reg.geometry.as_str());
                }
            }
        }
        for seg in object_segments {
            if magnet_ids.contains(seg.object_id.as_str())
                || seg
                    .geometry_id
                    .as_deref()
                    .is_some_and(|gid| magnet_ids.contains(gid))
            {
                let end = (seg.element_start + seg.element_count) as usize;
                if end <= n_elems {
                    mag_elem[seg.element_start as usize..end].fill(true);
                }
            }
        }
        mag_elem
    };

    let mut element_materials = Vec::with_capacity(n_elems);
    let mut has_bulk_spin_flip = false;
    for e in 0..n_elems {
        let is_2b_bar = barrier_elem_to_facet.contains_key(&(e as u32));
        if is_2b_bar {
            torque_target_elements[e] = false;
            element_materials.push(fullmag_ir::ResolvedFemTier2ElementMaterialIR {
                sigma_spm: 0.0,
                sigma_parallel_spm: 0.0,
                sigma_perpendicular_spm: 0.0,
                sigma_ahe_spm: 0.0,
                sigma_s_spm: 0.0,
                polarization_p: 0.0,
                theta_sh: 0.0,
                inv_2_lambda_sf_sq: 0.0,
                inv_2_lambda_j_sq: 0.0,
                inv_2_lambda_phi_sq: 0.0,
                ms_apm: 0.0,
                is_magnetic: false,
                is_torque_target: false,
            });
            continue;
        }
        let in_transport = charge_domain_mask[e] || spin_domain_mask[e];
        if !in_transport {
            torque_target_elements[e] = false;
            element_materials.push(fullmag_ir::ResolvedFemTier2ElementMaterialIR {
                sigma_spm: 0.0,
                sigma_parallel_spm: 0.0,
                sigma_perpendicular_spm: 0.0,
                sigma_ahe_spm: 0.0,
                sigma_s_spm: 0.0,
                polarization_p: 0.0,
                theta_sh: 0.0,
                inv_2_lambda_sf_sq: 0.0,
                inv_2_lambda_j_sq: 0.0,
                inv_2_lambda_phi_sq: 0.0,
                ms_apm: 0.0,
                is_magnetic: false,
                is_torque_target: false,
            });
            continue;
        }
        let Some(cmat) = charge_by_elem[e] else {
            return Err(vec![format!(
                "{prefix} missing charge material on element {e}"
            )]);
        };
        let Some(smat) = spin_by_elem[e] else {
            return Err(vec![format!(
                "{prefix} missing spin material on element {e}"
            )]);
        };
        let sigma = cmat.sigma_spm;
        let sigma_par = cmat.sigma_parallel_spm.unwrap_or(sigma);
        let sigma_perp = cmat.sigma_perpendicular_spm.unwrap_or(sigma);
        let sigma_ahe = cmat.sigma_ahe_spm.unwrap_or(0.0);
        let sigma_s = smat.sigma_s_spm;
        if !sigma.is_finite()
            || !(sigma > 0.0)
            || !sigma_par.is_finite()
            || !(sigma_par > 0.0)
            || !sigma_perp.is_finite()
            || !(sigma_perp > 0.0)
            || !sigma_s.is_finite()
            || !(sigma_s > 0.0)
            || !sigma_ahe.is_finite()
        {
            return Err(vec![format!(
                "{prefix} invalid conducting tensor on element {e}"
            )]);
        }
        let ms_elem = match ms_element_field {
            Some(f) => f[e],
            None if magnetic_segment_elem_mask[e] => saturation_magnetization_apm,
            None => 0.0,
        };
        let is_magnetic = ms_elem.is_finite() && ms_elem > 0.0;
        let pol = if is_magnetic { smat.polarization_p } else { 0.0 };
        let schur = sigma_par.min(sigma_perp) * sigma_s - pol * pol * sigma * sigma;
        if !schur.is_finite() || !(schur > 0.0) {
            return Err(vec![format!(
                "{prefix} charge/spin material violates the positive Schur complement at element {e}"
            )]);
        }
        if !smat.lambda_sf_m.is_finite() || !(smat.lambda_sf_m > 0.0) {
            return Err(vec![format!(
                "{prefix} element {e} requires positive finite lambda_sf_m"
            )]);
        }
        has_bulk_spin_flip = true;
        let inv_2_sf = 0.5 / (smat.lambda_sf_m * smat.lambda_sf_m);
        let inv_2_j = if is_magnetic {
            match smat.lambda_j_m {
                ReactionLengthIR::Enabled(v) if v.is_finite() && v > 0.0 => 0.5 / (v * v),
                ReactionLengthIR::Enabled(_) => {
                    return Err(vec![format!(
                        "{prefix} element {e} requires positive lambda_j_m"
                    )]);
                }
                ReactionLengthIR::Disabled(_) => 0.0,
            }
        } else {
            0.0
        };
        let inv_2_phi = if is_magnetic {
            match smat.lambda_phi_m {
                ReactionLengthIR::Enabled(v) if v.is_finite() && v > 0.0 => 0.5 / (v * v),
                ReactionLengthIR::Enabled(_) => {
                    return Err(vec![format!(
                        "{prefix} element {e} requires positive lambda_phi_m"
                    )]);
                }
                ReactionLengthIR::Disabled(_) => 0.0,
            }
        } else {
            0.0
        };
        let is_target = apply_torque_in_rk && is_magnetic && torque_target_elements[e];
        torque_target_elements[e] = is_target;
        element_materials.push(fullmag_ir::ResolvedFemTier2ElementMaterialIR {
            sigma_spm: sigma,
            sigma_parallel_spm: sigma_par,
            sigma_perpendicular_spm: sigma_perp,
            sigma_ahe_spm: if is_magnetic { sigma_ahe } else { 0.0 },
            sigma_s_spm: sigma_s,
            polarization_p: pol,
            theta_sh: smat.theta_sh,
            inv_2_lambda_sf_sq: inv_2_sf,
            inv_2_lambda_j_sq: inv_2_j,
            inv_2_lambda_phi_sq: inv_2_phi,
            ms_apm: if is_magnetic { ms_elem } else { 0.0 },
            is_magnetic,
            is_torque_target: is_target,
        });
    }

    // Resolve MixingConductance interfaces onto split coincident facets in cert_v3
    let mut mixing_interfaces = Vec::new();
    let mut has_sml_dissipation = false;
    for interface in &module.interfaces {
        let SpinInterfaceIR::MixingConductance {
            id,
            normal_to_ferromagnet,
            normal_side,
            ferromagnet_side,
            normal_surface,
            ferromagnet_surface,
            g_up_spm2,
            g_down_spm2,
            g_r_spm2,
            g_i_spm2,
            spin_memory_loss,
            ..
        } = interface
        else {
            continue;
        };
        let Some(cert) = cert_v3 else {
            return Err(vec![format!(
                "{prefix} mixing interface '{id}' requires mixed_layer_topology_certificate_v3 with split_coincident_pair facets"
            )]);
        };
        let n_obj = crate::mtj::resolve_v3_object_id(problem, cert, &normal_side.object_id)
            .unwrap_or(normal_side.object_id.as_str());
        let f_obj = crate::mtj::resolve_v3_object_id(problem, cert, &ferromagnet_side.object_id)
            .unwrap_or(ferromagnet_side.object_id.as_str());
        let n_sel = normal_surface
            .as_ref()
            .map(mixing_pair_selector)
            .unwrap_or("auto");
        let f_sel = ferromagnet_surface
            .as_ref()
            .map(mixing_pair_selector)
            .unwrap_or("auto");
        // A v3 certificate enumerates body pairs only among magnetic regions.
        // Preserve the full contact check when the normal side is listed there.
        let normal_is_magnetic = cert.magnetic_regions.iter().any(|r| r.object_id == n_obj);
        let (marker, flipped) = if normal_is_magnetic || cert.body_pair_contact(n_obj, f_obj).is_some() {
            crate::mtj::resolve_v3_pair_interface(cert, n_obj, f_obj, n_sel, f_sel, id)
        } else {
            crate::mtj::resolve_v3_paired_marker(cert, n_obj, f_obj, n_sel, f_sel, id)
        }
        .map_err(|err| vec![err])?;
        if marker.pairing_kind != "split_coincident_pair" {
            return Err(vec![format!(
                "{prefix} mixing interface '{id}' requires split_coincident_pair marker, got '{}'",
                marker.pairing_kind
            )]);
        }
        let (minus_facets, plus_facets) = if flipped {
            (
                marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.plus_nodes)
                    .collect::<Vec<_>>(),
                marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.minus_nodes)
                    .collect::<Vec<_>>(),
            )
        } else {
            (
                marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.minus_nodes)
                    .collect::<Vec<_>>(),
                marker
                    .facet_pairs
                    .iter()
                    .map(|p| p.plus_nodes)
                    .collect::<Vec<_>>(),
            )
        };
        if minus_facets.is_empty() {
            return Err(vec![format!(
                "{prefix} mixing interface '{id}' has zero paired facets"
            )]);
        }
        let minus_set: BTreeSet<u32> = minus_facets.iter().flat_map(|t| t.iter().copied()).collect();
        let plus_set: BTreeSet<u32> = plus_facets.iter().flat_map(|t| t.iter().copied()).collect();
        if !minus_set.is_disjoint(&plus_set) {
            return Err(vec![format!(
                "{prefix} mixing interface '{id}' violates broken-H1 split DOF requirement (minus and plus facets share nodes)"
            )]);
        }
        let normal_vec = is_positive_unit_vec(*normal_to_ferromagnet).ok_or_else(|| {
            vec![format!(
                "{prefix} mixing interface '{id}' normal_to_ferromagnet is degenerate"
            )]
        })?;
        let f_mask = fem_domain_mask(
            std::slice::from_ref(ferromagnet_side),
            n_elems,
            object_segments,
            "mixing interface ferromagnet_side",
        )?;
        let is_torque_target_f = f_mask
            .iter()
            .enumerate()
            .any(|(idx, &in_f)| in_f && torque_target_elements[idx]);
        if let Some(sml) = spin_memory_loss {
            if sml.g_n_spm2 > 0.0 || sml.g_f_spm2 > 0.0 {
                has_sml_dissipation = true;
            }
        }
        mixing_interfaces.push(fullmag_ir::ResolvedFemTier2MixingInterfaceIR {
            id: id.clone(),
            marker_name: marker.marker_name.clone(),
            minus_object_id: n_obj.to_string(),
            plus_object_id: f_obj.to_string(),
            minus_facet_nodes: minus_facets,
            plus_facet_nodes: plus_facets,
            normal_n_to_f: normal_vec,
            g_up_spm2: *g_up_spm2,
            g_down_spm2: *g_down_spm2,
            g_r_spm2: *g_r_spm2,
            g_i_spm2: *g_i_spm2,
            spin_memory_loss: spin_memory_loss.clone(),
            is_torque_target_f,
        });
    }

    if spin_dirichlet_nodes.is_empty() && !has_bulk_spin_flip && !has_sml_dissipation {
        return Err(vec![format!(
            "{prefix} spin operator has unremoved nullspace (requires spin Dirichlet BCs, finite lambda_sf, or active SML reservoir)"
        )]);
    }

    const MU0_H_PER_M: f64 = 1.256_637_061_435_917_3e-6;
    let resolved_solver = match resolved_device {
        ExecutionDevice::Gpu => "fem_charge_spin_broken_h1_cudss_cuda_v1",
        _ => "fem_charge_spin_broken_h1_sparse_cpu_v1",
    };
    let mut capabilities = vec![
        "transport.charge.magnetoresistive".to_string(),
        "transport.spin.steady_drift_diffusion".to_string(),
        "transport.spin.direct_she".to_string(),
        "transport.spin.inverse_she".to_string(),
        "transport.coupling.bidirectional".to_string(),
        "transport.interface.broken_h1_mortar".to_string(),
    ];
    if mixing_interfaces
        .iter()
        .any(|m| m.spin_memory_loss.is_some())
    {
        capabilities.push("transport.spin.memory_loss".to_string());
    }
    if tunnel_coupling.is_some() {
        capabilities.push("transport.mtj.tunnel_barrier".to_string());
    }

    Ok(ResolvedSpinTransportPlanIR {
        module_id: module.id.clone(),
        current_source_id: module.current_source_id.clone(),
        resolved_coupling: coupling,
        requested_execution: requested.clone(),
        resolved_discretization: BackendTarget::Fem,
        resolved_device,
        resolved_precision: ExecutionPrecision::Double,
        resolved_execution_mode: problem.validation_profile.execution_mode,
        constitutive_version: module.constitutive_version.clone(),
        operator_version: module.solver.operator_version.clone(),
        physical_residual_version: module.solver.physical_residual_version.clone(),
        capabilities,
        inserted_default_boundaries: inserted_fem_default_boundaries(charge, module),
        fdm_object_cells: BTreeMap::new(),
        fdm_cpu_double: None,
        fdm_gpu_double: None,
        fdm_cpu_double_reciprocal: None,
        fdm_cpu_double_transient: None,
        fem_cpu_double: None,
        fdm_multilayer_tier2: None,
        fem_tier2_broken_h1: Some(fullmag_ir::ResolvedFemTier2SpinTransportIR {
            descriptor_schema: "fullmag.fem.tier2_spin_transport_descriptor.v1".to_string(),
            charge_definition: charge.clone(),
            time_envelope: time_envelope.cloned(),
            spin_domain: fullmag_ir::ResolvedFemTransportDomainIR {
                regions: module.domain.clone(),
                element_mask: spin_domain_mask,
            },
            torque_target_elements,
            element_materials,
            mixing_interfaces,
            tunnel_coupling,
            charge_dirichlet_nodes,
            charge_dirichlet_values_v,
            spin_dirichlet_nodes,
            spin_dirichlet_values_v,
            gamma_e_rad_per_s_t: gamma0_m_per_a_s / MU0_H_PER_M,
            linear_rel_tol: module.solver.linear.relative_tolerance,
            linear_max_iters: module.solver.linear.max_iterations,
            apply_torque_in_rk,
            resolved_solver: resolved_solver.to_string(),
            stage_coupling: "fem_tier2_native_stage_coupled.v1".to_string(),
        }),
    })
}

pub const FDM_MULTILAYER_TIER2_OPERATOR_VERSION: &str = "fdm_charge_spin_multilayer_fv.v1";

pub(crate) fn is_fdm_multilayer_tier2_request(problem: &ProblemIR) -> bool {
    problem.spin_transport_modules.iter().any(|module| {
        physics_module_execution_enabled(problem, "spin_transport", &module.id)
            .unwrap_or(Some(true))
            != Some(false)
            && module.solver.operator_version == FDM_MULTILAYER_TIER2_OPERATOR_VERSION
    })
}

pub(crate) fn has_only_tier2_drift_diffusion_torque_modules(
    problem: &ProblemIR,
    active_graph: &ActiveTransportGraph,
) -> bool {
    if !active_graph.has_active_torque_modules || active_graph.torque_module_ids.is_empty() {
        return false;
    }
    let tier2_spin_ids: BTreeSet<&str> = problem
        .spin_transport_modules
        .iter()
        .filter(|m| {
            active_graph.spin_module_ids.contains(&m.id)
                && m.solver.operator_version == FDM_MULTILAYER_TIER2_OPERATOR_VERSION
        })
        .map(|m| m.id.as_str())
        .collect();
    let mut covered_count = 0usize;
    for module in &problem.spin_torque_modules {
        match module {
            SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, solve_id, .. }
                if active_graph.torque_module_ids.contains(id) =>
            {
                if !tier2_spin_ids.contains(solve_id.as_str()) {
                    return false;
                }
                covered_count += 1;
            }
            SpinTorqueModuleIR::Slonczewski { id, .. }
            | SpinTorqueModuleIR::ZhangLi { id, .. } => {
                if id.as_deref().map_or(true, |mid| {
                    physics_module_execution_enabled(problem, "spin_torque", mid)
                        .unwrap_or(Some(true))
                        != Some(false)
                }) {
                    return false;
                }
            }
            SpinTorqueModuleIR::PrescribedSot { id, .. } => {
                if physics_module_execution_enabled(problem, "spin_torque", id)
                    .unwrap_or(Some(true))
                    != Some(false)
                {
                    return false;
                }
            }
            SpinTorqueModuleIR::InterfaceCpp { .. }
            | SpinTorqueModuleIR::DriftDiffusion { .. }
            | SpinTorqueModuleIR::SpinOrbitTorque { .. } => return false,
            _ => {}
        }
    }
    covered_count == active_graph.torque_module_ids.len()
}

fn find_geometry_entry_for_object<'a>(
    problem: &'a ProblemIR,
    object_id: &str,
) -> Option<&'a fullmag_ir::GeometryEntryIR> {
    if let Some(entry) = problem
        .geometry
        .entries
        .iter()
        .find(|entry| entry.name() == object_id)
    {
        return Some(entry);
    }
    if let Some(region) = problem.regions.iter().find(|r| r.name == object_id) {
        if let Some(entry) = problem
            .geometry
            .entries
            .iter()
            .find(|entry| entry.name() == region.geometry)
        {
            return Some(entry);
        }
    }
    None
}

fn fdm_multilayer_layer_cell_index(grid: [usize; 3], ix: usize, iy: usize, iz: usize) -> u32 {
    (ix + grid[0] * (iy + grid[1] * iz)) as u32
}

fn resolve_layer_z_facing_pair_cells(
    lower: &fullmag_ir::ResolvedFdmMultilayerTier2LayerIR,
    upper: &fullmag_ir::ResolvedFdmMultilayerTier2LayerIR,
) -> Result<(Vec<u32>, Vec<u32>, Vec<f64>), String> {
    let iz_l = lower.grid_cells[2].saturating_sub(1);
    let iz_u = 0usize;
    let conformal_xy = lower.grid_cells[0] == upper.grid_cells[0]
        && lower.grid_cells[1] == upper.grid_cells[1]
        && (lower.cell_size_m[0] - upper.cell_size_m[0]).abs() <= 1.0e-18
        && (lower.cell_size_m[1] - upper.cell_size_m[1]).abs() <= 1.0e-18
        && (lower.origin_m[0] - upper.origin_m[0]).abs()
            <= 1.0e-12 * lower.cell_size_m[0].max(1.0e-12)
        && (lower.origin_m[1] - upper.origin_m[1]).abs()
            <= 1.0e-12 * lower.cell_size_m[1].max(1.0e-12);

    let mut lower_cells = Vec::new();
    let mut upper_cells = Vec::new();
    let mut face_areas = Vec::new();

    if conformal_xy {
        let nx = lower.grid_cells[0];
        let ny = lower.grid_cells[1];
        let area = lower.cell_size_m[0] * lower.cell_size_m[1];
        for iy in 0..ny {
            for ix in 0..nx {
                let id_l = fdm_multilayer_layer_cell_index(lower.grid_cells, ix, iy, iz_l);
                let id_u = fdm_multilayer_layer_cell_index(upper.grid_cells, ix, iy, iz_u);
                if lower.active_mask[id_l as usize] && upper.active_mask[id_u as usize] {
                    lower_cells.push(id_l);
                    upper_cells.push(id_u);
                    face_areas.push(area);
                }
            }
        }
    } else {
        let dx_l = lower.cell_size_m[0];
        let dy_l = lower.cell_size_m[1];
        let dx_u = upper.cell_size_m[0];
        let dy_u = upper.cell_size_m[1];
        let area_eps = 1.0e-12 * (dx_l * dy_l).min(dx_u * dy_u);
        for iy_l in 0..lower.grid_cells[1] {
            let y0_l = lower.origin_m[1] + (iy_l as f64) * dy_l;
            let y1_l = y0_l + dy_l;
            for ix_l in 0..lower.grid_cells[0] {
                let id_l = fdm_multilayer_layer_cell_index(lower.grid_cells, ix_l, iy_l, iz_l);
                if !lower.active_mask[id_l as usize] {
                    continue;
                }
                let x0_l = lower.origin_m[0] + (ix_l as f64) * dx_l;
                let x1_l = x0_l + dx_l;
                let ix_u_min = (((x0_l - upper.origin_m[0]) / dx_u).floor() as i64)
                    .clamp(0, upper.grid_cells[0] as i64) as usize;
                let ix_u_max = (((x1_l - upper.origin_m[0]) / dx_u).ceil() as i64)
                    .clamp(0, upper.grid_cells[0] as i64) as usize;
                let iy_u_min = (((y0_l - upper.origin_m[1]) / dy_u).floor() as i64)
                    .clamp(0, upper.grid_cells[1] as i64) as usize;
                let iy_u_max = (((y1_l - upper.origin_m[1]) / dy_u).ceil() as i64)
                    .clamp(0, upper.grid_cells[1] as i64) as usize;
                for iy_u in iy_u_min..iy_u_max {
                    let y0_u = upper.origin_m[1] + (iy_u as f64) * dy_u;
                    let y1_u = y0_u + dy_u;
                    let oy = (y1_l.min(y1_u) - y0_l.max(y0_u)).max(0.0);
                    if oy <= 0.0 {
                        continue;
                    }
                    for ix_u in ix_u_min..ix_u_max {
                        let id_u =
                            fdm_multilayer_layer_cell_index(upper.grid_cells, ix_u, iy_u, iz_u);
                        if !upper.active_mask[id_u as usize] {
                            continue;
                        }
                        let x0_u = upper.origin_m[0] + (ix_u as f64) * dx_u;
                        let x1_u = x0_u + dx_u;
                        let ox = (x1_l.min(x1_u) - x0_l.max(x0_u)).max(0.0);
                        let area = ox * oy;
                        if area > area_eps {
                            lower_cells.push(id_l);
                            upper_cells.push(id_u);
                            face_areas.push(area);
                        }
                    }
                }
            }
        }
    }
    if lower_cells.is_empty() {
        return Err(format!(
            "multilayer FDM Tier-2 interface between '{}' and '{}' produced zero overlapping active interface cell pairs",
            lower.object_id, upper.object_id
        ));
    }
    Ok((lower_cells, upper_cells, face_areas))
}

// Spin transport also accepts signed axes. Keep the IEC selector vocabulary
// strict and let the shared v3 resolver verify the outward cap directions.
fn mixing_pair_selector(surface: &fullmag_ir::SurfaceRefIR) -> &str {
    if surface.surface_id.trim().eq_ignore_ascii_case("auto") {
        return "auto";
    }
    match resolve_surface_face_selector(surface) {
        Some((2, true)) => "top",
        Some((2, false)) => "bottom",
        _ => surface.surface_id.as_str(),
    }
}

fn resolve_surface_face_selector(surface: &fullmag_ir::SurfaceRefIR) -> Option<(u8, bool)> {
    let key = surface.surface_id.trim().to_ascii_lowercase();
    match key.as_str() {
        "left" | "-x" | "x-" | "x_min" | "xmin" => Some((0, false)),
        "right" | "+x" | "x+" | "x_max" | "xmax" => Some((0, true)),
        "front" | "-y" | "y-" | "y_min" | "ymin" => Some((1, false)),
        "back" | "+y" | "y+" | "y_max" | "ymax" => Some((1, true)),
        "bottom" | "axial_cap:bottom" | "-z" | "z-" | "z_min" | "zmin" => Some((2, false)),
        "top" | "axial_cap:top" | "+z" | "z+" | "z_max" | "zmax" => Some((2, true)),
        "auto" => {
            let [ox, oy, oz] = surface.orientation;
            let ax = ox.abs();
            let ay = oy.abs();
            let az = oz.abs();
            let max_c = ax.max(ay).max(az);
            if !max_c.is_finite() || max_c <= 1.0e-12 {
                None
            } else if az >= ax && az >= ay {
                Some((2, oz >= 0.0))
            } else if ax >= ay {
                Some((0, ox >= 0.0))
            } else {
                Some((1, oy >= 0.0))
            }
        }
        _ => None,
    }
}

fn collect_tier2_boundary_face_cells(
    layer: &fullmag_ir::ResolvedFdmMultilayerTier2LayerIR,
    axis: u8,
    positive_face: bool,
) -> (Vec<u32>, f64, f64) {
    let [nx, ny, nz] = layer.grid_cells;
    let h = layer.cell_size_m;
    let (area, half_t) = match axis {
        0 => (h[1] * h[2], 0.5 * h[0]),
        1 => (h[0] * h[2], 0.5 * h[1]),
        _ => (h[0] * h[1], 0.5 * h[2]),
    };
    let mut cells = Vec::new();
    match axis {
        0 => {
            let ix = if positive_face { nx - 1 } else { 0 };
            for iz in 0..nz {
                for iy in 0..ny {
                    let cid = fdm_multilayer_layer_cell_index(layer.grid_cells, ix, iy, iz);
                    if layer.active_mask[cid as usize] {
                        cells.push(cid);
                    }
                }
            }
        }
        1 => {
            let iy = if positive_face { ny - 1 } else { 0 };
            for iz in 0..nz {
                for ix in 0..nx {
                    let cid = fdm_multilayer_layer_cell_index(layer.grid_cells, ix, iy, iz);
                    if layer.active_mask[cid as usize] {
                        cells.push(cid);
                    }
                }
            }
        }
        _ => {
            let iz = if positive_face { nz - 1 } else { 0 };
            for iy in 0..ny {
                for ix in 0..nx {
                    let cid = fdm_multilayer_layer_cell_index(layer.grid_cells, ix, iy, iz);
                    if layer.active_mask[cid as usize] {
                        cells.push(cid);
                    }
                }
            }
        }
    }
    (cells, area, half_t)
}

fn match_region_for_layer_cell(
    region: &RegionRefIR,
    object_id: &str,
    magnet_name: &str,
    cell_region_id: Option<&str>,
) -> bool {
    if region.object_id != object_id && region.object_id != magnet_name {
        return false;
    }
    match region.region_id.as_deref() {
        None => true,
        Some(target_rid) => cell_region_id == Some(target_rid),
    }
}

pub(crate) fn resolve_fdm_multilayer_tier2_spin_transport(
    problem: &ProblemIR,
    mag_layers: &[fullmag_ir::FdmLayerPlanIR],
    gamma0_m_per_a_s: f64,
    active_graph: &ActiveTransportGraph,
) -> Result<Option<ResolvedSpinTransportPlanIR>, PlanError> {
    let active_modules: Vec<&fullmag_ir::SpinTransportModuleIR> = problem
        .spin_transport_modules
        .iter()
        .filter(|m| active_graph.spin_module_ids.contains(&m.id))
        .collect();
    if active_modules.is_empty() {
        return Ok(None);
    }
    if active_modules.len() > 1 {
        return Err(PlanError {
            reasons: vec![
                "multilayer FDM Tier-2 supports at most one active SpinTransportModuleIR".into(),
            ],
        });
    }
    let module = active_modules[0];
    if module.solver.operator_version != FDM_MULTILAYER_TIER2_OPERATOR_VERSION {
        return Err(PlanError {
            reasons: vec![format!(
                "spin transport '{}' uses '{}' which is unsupported on multilayer FDM; use '{}'",
                module.id, module.solver.operator_version, FDM_MULTILAYER_TIER2_OPERATOR_VERSION
            )],
        });
    }
    let prefix = format!("multilayer FDM Tier-2 spin transport '{}'", module.id);
    let requested = &module.requested_execution;
    if !matches!(requested.discretization, BackendTarget::Fdm | BackendTarget::Auto) {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requested a non-FDM discretization"
            )],
        });
    }
    if requested.precision != ExecutionPrecision::Double
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires FP64 double precision for both requested and enclosing policy"
            )],
        });
    }
    if requested.execution_mode != fullmag_ir::ExecutionMode::Strict
        || problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict
    {
        return Err(PlanError {
            reasons: vec![format!("{prefix} requires execution_mode=strict")],
        });
    }
    let runtime_cuda = crate::util::runtime_requests_cuda(problem);
    let resolved_device = match (requested.device, runtime_cuda) {
        (ExecutionDevice::Gpu, false) => {
            return Err(PlanError {
                reasons: vec![format!(
                    "mtj_forced_gpu_fallback_forbidden: {prefix} requested GPU without CUDA runtime selection; CPU fallback is forbidden"
                )],
            });
        }
        (ExecutionDevice::Cpu, true) => {
            return Err(PlanError {
                reasons: vec![format!(
                    "{prefix} requested CPU while runtime_selection requests CUDA; fallback is forbidden"
                )],
            });
        }
        (ExecutionDevice::Gpu, true) | (ExecutionDevice::Auto, true) => ExecutionDevice::Gpu,
        (ExecutionDevice::Cpu, false) | (ExecutionDevice::Auto, false) => ExecutionDevice::Cpu,
    };
    if module.mode != fullmag_ir::SpinTransportModeIR::Steady {
        return Err(PlanError {
            reasons: vec![format!("{prefix} supports steady mode only")],
        });
    }
    if !matches!(
        module.solver.engine.as_str(),
        "auto" | "sparse" | "cudss" | "block_gmres"
    ) {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} unsupported spin solver engine '{}'",
                module.solver.engine
            )],
        });
    }
    if resolved_device == ExecutionDevice::Cpu && module.solver.engine == "cudss" {
        return Err(PlanError {
            reasons: vec![format!(
                "mtj_forced_gpu_fallback_forbidden: {prefix} requested cuDSS on CPU; fallback is forbidden"
            )],
        });
    }
    if resolved_device == ExecutionDevice::Gpu && module.solver.engine == "block_gmres" {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requested CPU block_gmres while GPU cuDSS execution is selected"
            )],
        });
    }
    if module.solver.linear.absolute_tolerance != 0.0
        || !module.solver.linear.relative_tolerance.is_finite()
        || !(module.solver.linear.relative_tolerance > 0.0)
        || module.solver.linear.max_iterations == 0
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires relative_tolerance > 0, absolute_tolerance == 0, max_iterations > 0"
            )],
        });
    }
    if module.solver.physical_residual_version != "transport_balance_integrated_l2.v1" {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires physical_residual_version='transport_balance_integrated_l2.v1'"
            )],
        });
    }

    let source = problem.current_modules.iter().find_map(|cm| match cm {
        fullmag_ir::CurrentModuleIR::CurrentTransport {
            name,
            model,
            coupling,
            time_envelope,
            definition,
            ..
        } if name == &module.current_source_id => {
            Some((*model, *coupling, time_envelope.as_ref(), definition.as_ref()))
        }
        _ => None,
    });
    let Some((model, coupling, time_envelope, Some(charge))) = source else {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires a complete CurrentTransportIR source '{}'",
                module.current_source_id
            )],
        });
    };
    if model != fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson
        || coupling != fullmag_ir::TransportCouplingIR::Bidirectional
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires MagnetoresistivePoisson with bidirectional coupling"
            )],
        });
    }
    if charge.solver.operator_version != FDM_MULTILAYER_TIER2_OPERATOR_VERSION
        || charge.solver.physical_residual_version != "transport_balance_integrated_l2.v1"
        || !matches!(
            charge.solver.engine.as_str(),
            "auto" | "sparse" | "cudss" | "block_gmres"
        )
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} charge solver must use operator_version='{FDM_MULTILAYER_TIER2_OPERATOR_VERSION}'"
            )],
        });
    }
    if charge.gauge != fullmag_ir::ChargePotentialGaugeIR::DirichletReference {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires charge gauge dirichlet_reference (EquipotentialCurrentTerminal and zero_mean are unsupported)"
            )],
        });
    }
    if charge.conservative_current_source.is_some()
        || charge.external_lead_preparation.is_some()
        || charge.structured_current_closure.is_some()
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} does not support antenna/structured current closures"
            )],
        });
    }

    // Reject incompatible M1.2 features alongside Tier-2
    if problem.external_circuits.iter().any(|c| c.enabled) {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} forbids simultaneous ExternalCircuitIR with Tier-2 transport"
            )],
        });
    }
    if problem
        .interfacial_anisotropies
        .iter()
        .any(|ipma| ipma.enabled && ipma.vcma_xi != 0.0)
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} forbids live VCMA modulation alongside Tier-2 transport"
            )],
        });
    }
    if problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            fullmag_ir::EnergyTermIR::OerstedField { source, .. }
                if source == &module.current_source_id
        )
    }) {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} Oersted self-field coupling from Tier-2 current is not supported on multilayer FDM yet"
            )],
        });
    }
    for tb in problem.tunnel_barriers.iter().filter(|tb| tb.enabled) {
        if tb.barrier_formulation != TunnelBarrierFormulationIR::BrokenH1Robin {
            return Err(PlanError {
                reasons: vec![format!(
                    "mtj_tunnel_barrier_unsupported_lane: {prefix} forbids VolumetricEffectiveSigma (Formulation 2B) on multilayer FDM; use broken_h1_robin"
                )],
            });
        }
    }

    if !has_only_tier2_drift_diffusion_torque_modules(problem, active_graph)
        && active_graph.has_active_torque_modules
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} forbids combining non-Tier-2 spin_torque_modules with multilayer Tier-2 transport"
            )],
        });
    }

    let matching_torques: Vec<_> = problem
        .spin_torque_modules
        .iter()
        .filter_map(|t| match t {
            SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, solve_id, target, .. }
                if solve_id == &module.id && active_graph.torque_module_ids.contains(id) =>
            {
                Some(target)
            }
            _ => None,
        })
        .collect();
    if matching_torques.len() > 1 {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} supports at most one active DriftDiffusionSpinTorque consumer"
            )],
        });
    }
    let torque_target = matching_torques.into_iter().next();
    let apply_torque_in_rk = torque_target.is_some();
    if apply_torque_in_rk
        && matches!(problem.study, fullmag_ir::StudyIR::Relaxation { .. })
    {
        return Err(PlanError {
            reasons: vec![format!(
                "mtj_relaxation_nonconservative_stt_forbidden: {prefix} StudyIR::Relaxation (including projected_gradient_bb) forbids non-conservative Tier-2 spin-transport torque"
            )],
        });
    }

    // Collect distinct object IDs in the charge and spin domains
    let charge_objects: BTreeSet<&str> =
        charge.domain.iter().map(|r| r.object_id.as_str()).collect();
    let spin_objects: BTreeSet<&str> =
        module.domain.iter().map(|r| r.object_id.as_str()).collect();
    if charge_objects != spin_objects || charge_objects.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} charge.domain and spin.domain must cover the same non-empty set of conducting layers"
            )],
        });
    }

    let fdm_hints = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|h| h.fdm.as_ref());

    #[derive(Clone)]
    struct TempLayer {
        object_id: String,
        name: String,
        magnetic_layer_index: Option<u32>,
        grid_cells: [usize; 3],
        origin_m: [f64; 3],
        cell_size_m: [f64; 3],
        active_mask: Vec<bool>,
        region_names_per_cell: Option<Vec<String>>,
        ms_apm: f64,
        ms_field: Option<Vec<f64>>,
    }

    let mut temp_layers = Vec::<TempLayer>::with_capacity(charge_objects.len());
    for obj_id in &charge_objects {
        if let Some((mag_idx, mag_layer)) = mag_layers
            .iter()
            .enumerate()
            .find(|(_, l)| l.object_id == *obj_id || l.magnet_name == *obj_id)
        {
            let grid_cells = [
                mag_layer.native_grid[0] as usize,
                mag_layer.native_grid[1] as usize,
                mag_layer.native_grid[2] as usize,
            ];
            let count = grid_cells[0] * grid_cells[1] * grid_cells[2];
            let active_mask = mag_layer
                .native_active_mask
                .clone()
                .unwrap_or_else(|| vec![true; count]);
            let region_names_per_cell = match (
                mag_layer.native_region_mask.as_ref(),
                mag_layer.native_region_legend.as_ref(),
            ) {
                (Some(mask), Some(legend)) => {
                    let mut names = vec![String::new(); count];
                    for (idx, &code) in mask.iter().enumerate() {
                        if code > 0 {
                            if let Some(entry) = legend.iter().find(|e| e.numeric_id == code) {
                                names[idx] = entry.region_id.clone();
                            }
                        }
                    }
                    Some(names)
                }
                _ => None,
            };
            temp_layers.push(TempLayer {
                object_id: mag_layer.object_id.clone(),
                name: mag_layer.magnet_name.clone(),
                magnetic_layer_index: Some(mag_idx as u32),
                grid_cells,
                origin_m: mag_layer.native_origin,
                cell_size_m: mag_layer.native_cell_size,
                active_mask,
                region_names_per_cell,
                ms_apm: mag_layer.material.saturation_magnetisation,
                ms_field: mag_layer.material.ms_field.clone(),
            });
        } else {
            // Nonmagnetic conducting layer (Pt, Ru, Ta, CuN, ...)
            let entry = find_geometry_entry_for_object(problem, obj_id).ok_or_else(|| {
                PlanError {
                    reasons: vec![format!(
                        "{prefix} conducting layer '{obj_id}' was not found in magnets or geometry.entries"
                    )],
                }
            })?;
            let placed =
                crate::geometry::extract_multilayer_geometry(entry).map_err(|err| PlanError {
                    reasons: vec![format!("{prefix} geometry '{obj_id}': {err}")],
                })?;
            let ref_cell = mag_layers
                .first()
                .map(|l| l.native_cell_size)
                .unwrap_or([1.0e-9, 1.0e-9, 1.0e-9]);
            let cell_size = if let Some(hints) = fdm_hints {
                crate::geometry::cell_for_magnet(hints, obj_id).unwrap_or_else(|_| {
                    let (bmin, bmax) =
                        crate::geometry::shape_local_bounds(&placed.shape).unwrap_or(([-0.5e-9; 3], [0.5e-9; 3]));
                    let hz = (bmax[2] - bmin[2]).max(1.0e-12);
                    let dz = if ref_cell[2] <= hz { ref_cell[2] } else { hz };
                    [ref_cell[0], ref_cell[1], dz]
                })
            } else {
                ref_cell
            };
            let mut vox_errors = Vec::new();
            let (_size, mask_opt, grid_u32, local_min) =
                crate::geometry::voxelize_shape(&placed.shape, cell_size, &mut vox_errors);
            if !vox_errors.is_empty() {
                return Err(PlanError { reasons: vox_errors });
            }
            let grid_cells = [
                grid_u32[0] as usize,
                grid_u32[1] as usize,
                grid_u32[2] as usize,
            ];
            let count = grid_cells[0] * grid_cells[1] * grid_cells[2];
            let active_mask = mask_opt.unwrap_or_else(|| vec![true; count]);
            if !active_mask.iter().any(|&a| a) {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} nonmagnetic layer '{obj_id}' voxelized with zero active cells"
                    )],
                });
            }
            let origin_m = [
                local_min[0] + placed.translation[0],
                local_min[1] + placed.translation[1],
                local_min[2] + placed.translation[2],
            ];
            temp_layers.push(TempLayer {
                object_id: (*obj_id).to_string(),
                name: placed.name,
                magnetic_layer_index: None,
                grid_cells,
                origin_m,
                cell_size_m: cell_size,
                active_mask,
                region_names_per_cell: None,
                ms_apm: 0.0,
                ms_field: None,
            });
        }
    }

    // Order stack bottom-to-top in Z
    temp_layers.sort_by(|a, b| {
        let za = a.origin_m[2] + 0.5 * (a.grid_cells[2] as f64) * a.cell_size_m[2];
        let zb = b.origin_m[2] + 0.5 * (b.grid_cells[2] as f64) * b.cell_size_m[2];
        za.total_cmp(&zb).then_with(|| a.object_id.cmp(&b.object_id))
    });

    let mut layer_index_by_id = BTreeMap::<String, usize>::new();
    for (idx, layer) in temp_layers.iter().enumerate() {
        layer_index_by_id.insert(layer.object_id.clone(), idx);
        layer_index_by_id.entry(layer.name.clone()).or_insert(idx);
    }

    // Materialize per-cell Tier-2 materials
    let mut resolved_layers = Vec::with_capacity(temp_layers.len());
    let mut has_bulk_spin_flip = false;
    for temp in &temp_layers {
        let count = temp.grid_cells[0] * temp.grid_cells[1] * temp.grid_cells[2];
        let mut cell_materials = Vec::with_capacity(count);
        for cid in 0..count {
            let active = temp.active_mask[cid];
            if !active {
                cell_materials.push(fullmag_ir::ResolvedFdmMultilayerTier2CellMaterialIR {
                    sigma_spm: 0.0,
                    sigma_parallel_spm: 0.0,
                    sigma_perpendicular_spm: 0.0,
                    sigma_ahe_spm: 0.0,
                    sigma_s_spm: 0.0,
                    polarization_p: 0.0,
                    theta_sh: 0.0,
                    inv_2_lambda_sf_sq: 0.0,
                    inv_2_lambda_j_sq: 0.0,
                    inv_2_lambda_phi_sq: 0.0,
                    ms_apm: 0.0,
                    is_magnetic: false,
                    is_torque_target: false,
                });
                continue;
            }
            let cell_region = temp
                .region_names_per_cell
                .as_ref()
                .and_then(|v| v.get(cid))
                .map(|s| s.as_str())
                .filter(|s| !s.is_empty());

            let charge_matches: Vec<_> = charge
                .materials
                .iter()
                .filter(|m| {
                    match_region_for_layer_cell(
                        &m.region,
                        &temp.object_id,
                        &temp.name,
                        cell_region,
                    )
                })
                .collect();
            let spin_matches: Vec<_> = module
                .materials
                .iter()
                .filter(|m| {
                    match_region_for_layer_cell(
                        &m.region,
                        &temp.object_id,
                        &temp.name,
                        cell_region,
                    )
                })
                .collect();
            let cmat = match charge_matches.as_slice() {
                [one] => &one.material,
                [] => {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} missing ChargeTransportMaterialAssignment on layer '{}' cell {cid}",
                            temp.object_id
                        )],
                    });
                }
                _ => {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} overlapping ChargeTransportMaterialAssignment on layer '{}' cell {cid}",
                            temp.object_id
                        )],
                    });
                }
            };
            let smat = match spin_matches.as_slice() {
                [one] => &one.material,
                [] => {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} missing SpinTransportMaterialAssignment on layer '{}' cell {cid}",
                            temp.object_id
                        )],
                    });
                }
                _ => {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} overlapping SpinTransportMaterialAssignment on layer '{}' cell {cid}",
                            temp.object_id
                        )],
                    });
                }
            };
            let sigma = cmat.sigma_spm;
            let sigma_par = cmat.sigma_parallel_spm.unwrap_or(sigma);
            let sigma_perp = cmat.sigma_perpendicular_spm.unwrap_or(sigma);
            let sigma_ahe = cmat.sigma_ahe_spm.unwrap_or(0.0);
            let sigma_s = smat.sigma_s_spm;
            if !sigma.is_finite()
                || !(sigma > 0.0)
                || !sigma_par.is_finite()
                || !(sigma_par > 0.0)
                || !sigma_perp.is_finite()
                || !(sigma_perp > 0.0)
                || !sigma_s.is_finite()
                || !(sigma_s > 0.0)
                || !sigma_ahe.is_finite()
            {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} invalid conducting tensor on layer '{}' cell {cid}",
                        temp.object_id
                    )],
                });
            }
            let ms_cell = temp
                .ms_field
                .as_ref()
                .and_then(|f| f.get(cid).copied())
                .unwrap_or(temp.ms_apm);
            let is_magnetic = temp.magnetic_layer_index.is_some() && ms_cell.is_finite() && ms_cell > 0.0;
            let pol = if is_magnetic {
                smat.polarization_p
            } else {
                if smat.polarization_p != 0.0
                    || (sigma_par - sigma_perp).abs() > 0.0
                    || sigma_ahe != 0.0
                {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} nonmagnetic layer '{}' cannot carry P, AMR, or AHE",
                            temp.object_id
                        )],
                    });
                }
                0.0
            };
            let schur = sigma_par.min(sigma_perp) * sigma_s - pol * pol * sigma * sigma;
            if !schur.is_finite() || !(schur > 0.0) {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} layer '{}' cell {cid} violates the positive Schur complement min(sigma_par, sigma_perp)*sigma_s - P^2*sigma^2 > 0",
                        temp.object_id
                    )],
                });
            }
            if !smat.lambda_sf_m.is_finite() || !(smat.lambda_sf_m > 0.0) {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} layer '{}' requires finite lambda_sf_m > 0",
                        temp.object_id
                    )],
                });
            }
            has_bulk_spin_flip = true;
            let inv_2_sf = 0.5 / (smat.lambda_sf_m * smat.lambda_sf_m);
            let inv_2_j = if is_magnetic {
                match smat.lambda_j_m {
                    ReactionLengthIR::Enabled(v) if v.is_finite() && v > 0.0 => 0.5 / (v * v),
                    ReactionLengthIR::Enabled(_) => {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} layer '{}' requires positive lambda_j_m",
                                temp.object_id
                            )],
                        });
                    }
                    ReactionLengthIR::Disabled(_) => 0.0,
                }
            } else {
                0.0
            };
            let inv_2_phi = if is_magnetic {
                match smat.lambda_phi_m {
                    ReactionLengthIR::Enabled(v) if v.is_finite() && v > 0.0 => 0.5 / (v * v),
                    ReactionLengthIR::Enabled(_) => {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} layer '{}' requires positive lambda_phi_m",
                                temp.object_id
                            )],
                        });
                    }
                    ReactionLengthIR::Disabled(_) => 0.0,
                }
            } else {
                0.0
            };
            let is_torque_target = apply_torque_in_rk
                && is_magnetic
                && torque_target.is_some_and(|tgt| {
                    match_region_for_layer_cell(tgt, &temp.object_id, &temp.name, cell_region)
                });
            cell_materials.push(fullmag_ir::ResolvedFdmMultilayerTier2CellMaterialIR {
                sigma_spm: sigma,
                sigma_parallel_spm: sigma_par,
                sigma_perpendicular_spm: sigma_perp,
                sigma_ahe_spm: if is_magnetic { sigma_ahe } else { 0.0 },
                sigma_s_spm: sigma_s,
                polarization_p: pol,
                theta_sh: smat.theta_sh,
                inv_2_lambda_sf_sq: inv_2_sf,
                inv_2_lambda_j_sq: inv_2_j,
                inv_2_lambda_phi_sq: inv_2_phi,
                ms_apm: if is_magnetic { ms_cell } else { 0.0 },
                is_magnetic,
                is_torque_target,
            });
        }
        resolved_layers.push(fullmag_ir::ResolvedFdmMultilayerTier2LayerIR {
            object_id: temp.object_id.clone(),
            name: temp.name.clone(),
            magnetic_layer_index: temp.magnetic_layer_index,
            grid_cells: temp.grid_cells,
            origin_m: temp.origin_m,
            cell_size_m: temp.cell_size_m,
            active_mask: temp.active_mask.clone(),
            cell_materials,
        });
    }

    // Resolve interfaces (MixingConductance + SML, Transparent, TunnelBarrier)
    let mut mixing_interfaces = Vec::new();
    let mut transparent_interfaces = Vec::new();
    let mut seen_z_seams = BTreeSet::<(u32, u32)>::new();
    let mut has_sml_dissipation = false;

    for interface in &module.interfaces {
        match interface {
            SpinInterfaceIR::MixingConductance {
                id,
                normal_to_ferromagnet,
                normal_side,
                ferromagnet_side,
                g_up_spm2,
                g_down_spm2,
                g_r_spm2,
                g_i_spm2,
                g_sml_spm2,
                spin_memory_loss,
                formula_version,
                ..
            } => {
                if formula_version != "magnetoelectronic.fullmag.v2" {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' requires magnetoelectronic.fullmag.v2"
                        )],
                    });
                }
                if *g_sml_spm2 > 0.0 {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' g_sml_Spm2 is rejected; use spin_memory_loss reservoir"
                        )],
                    });
                }
                let Some(&n_idx) = layer_index_by_id.get(&normal_side.object_id) else {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' references unknown normal_side '{}'",
                            normal_side.object_id
                        )],
                    });
                };
                let Some(&f_idx) = layer_index_by_id.get(&ferromagnet_side.object_id) else {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' references unknown ferromagnet_side '{}'",
                            ferromagnet_side.object_id
                        )],
                    });
                };
                if n_idx == f_idx {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' normal_side and ferromagnet_side must be distinct layers"
                        )],
                    });
                }
                if resolved_layers[f_idx].magnetic_layer_index.is_none() {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' ferromagnet_side '{}' must be a magnetic layer",
                            ferromagnet_side.object_id
                        )],
                    });
                }
                let normal_unit = is_positive_unit_vec(*normal_to_ferromagnet).ok_or_else(|| {
                    PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' normal_to_ferromagnet is degenerate"
                        )],
                    }
                })?;
                if normal_unit[2].abs() < 0.9999 {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' requires z-aligned stack normal"
                        )],
                    });
                }
                let (lower_idx, upper_idx, n_is_lower) = if normal_unit[2] > 0.0 {
                    (n_idx, f_idx, true)
                } else {
                    (f_idx, n_idx, false)
                };
                let lower = &resolved_layers[lower_idx];
                let upper = &resolved_layers[upper_idx];
                let z_top_l = lower.origin_m[2] + (lower.grid_cells[2] as f64) * lower.cell_size_m[2];
                let z_bot_u = upper.origin_m[2];
                let z_tol = 1.0e-6 * lower.cell_size_m[2].max(upper.cell_size_m[2]).max(1.0e-12);
                if (z_top_l - z_bot_u).abs() > z_tol {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} mixing interface '{id}' layers '{}' (top={z_top_l:.6e}) and '{}' (bot={z_bot_u:.6e}) do not touch along +z",
                            lower.object_id, upper.object_id
                        )],
                    });
                }
                if !seen_z_seams.insert((lower_idx as u32, upper_idx as u32)) {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} duplicate interface between '{}' and '{}'",
                            lower.object_id, upper.object_id
                        )],
                    });
                }
                let (lower_cells, upper_cells, face_areas) =
                    resolve_layer_z_facing_pair_cells(lower, upper)
                        .map_err(|err| PlanError { reasons: vec![err] })?;
                let (normal_cell_ids, ferromagnet_cell_ids) = if n_is_lower {
                    (lower_cells, upper_cells)
                } else {
                    (upper_cells, lower_cells)
                };
                if let Some(sml) = spin_memory_loss {
                    if sml.formula_version != "sml_reservoir.fullmag.v2"
                        || !sml.g_n_spm2.is_finite()
                        || sml.g_n_spm2 < 0.0
                        || !sml.g_f_spm2.is_finite()
                        || sml.g_f_spm2 < 0.0
                        || !sml.g_lattice_spm2.is_finite()
                        || sml.g_lattice_spm2 <= 0.0
                    {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} mixing interface '{id}' has invalid spin_memory_loss reservoir"
                            )],
                        });
                    }
                    if sml.g_n_spm2 > 0.0 || sml.g_f_spm2 > 0.0 {
                        has_sml_dissipation = true;
                    }
                }
                let is_torque_target_f = apply_torque_in_rk
                    && ferromagnet_cell_ids
                        .iter()
                        .any(|&cid| resolved_layers[f_idx].cell_materials[cid as usize].is_torque_target);
                mixing_interfaces.push(fullmag_ir::ResolvedFdmMultilayerTier2MixingInterfaceIR {
                    id: id.clone(),
                    normal_layer_index: n_idx as u32,
                    ferromagnet_layer_index: f_idx as u32,
                    normal_cell_ids,
                    ferromagnet_cell_ids,
                    face_areas_m2: face_areas,
                    normal_n_to_f: normal_unit,
                    g_up_spm2: *g_up_spm2,
                    g_down_spm2: *g_down_spm2,
                    g_r_spm2: *g_r_spm2,
                    g_i_spm2: *g_i_spm2,
                    spin_memory_loss: spin_memory_loss.clone(),
                    is_torque_target_f,
                });
            }
            SpinInterfaceIR::Transparent {
                id,
                side_a,
                side_b,
                normal_a_to_b,
            } => {
                let Some(&a_idx) = layer_index_by_id.get(&side_a.object_id) else {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} transparent interface '{id}' references unknown side_a '{}'",
                            side_a.object_id
                        )],
                    });
                };
                let Some(&b_idx) = layer_index_by_id.get(&side_b.object_id) else {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} transparent interface '{id}' references unknown side_b '{}'",
                            side_b.object_id
                        )],
                    });
                };
                if a_idx == b_idx {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} transparent interface '{id}' must connect two distinct layers"
                        )],
                    });
                }
                let normal_unit = is_positive_unit_vec(*normal_a_to_b).ok_or_else(|| PlanError {
                    reasons: vec![format!(
                        "{prefix} transparent interface '{id}' normal_a_to_b is degenerate"
                    )],
                })?;
                if normal_unit[2].abs() < 0.9999 {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} transparent interface '{id}' requires z-aligned stack normal"
                        )],
                    });
                }
                let (lower_idx, upper_idx) = if normal_unit[2] > 0.0 {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                let lower = &resolved_layers[lower_idx];
                let upper = &resolved_layers[upper_idx];
                let z_top_l = lower.origin_m[2] + (lower.grid_cells[2] as f64) * lower.cell_size_m[2];
                let z_bot_u = upper.origin_m[2];
                let z_tol = 1.0e-6 * lower.cell_size_m[2].max(upper.cell_size_m[2]).max(1.0e-12);
                if (z_top_l - z_bot_u).abs() > z_tol {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} transparent interface '{id}' layers do not touch along z"
                        )],
                    });
                }
                if !seen_z_seams.insert((lower_idx as u32, upper_idx as u32)) {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} duplicate interface between '{}' and '{}'",
                            lower.object_id, upper.object_id
                        )],
                    });
                }
                let (minus_cell_ids, plus_cell_ids, face_areas_m2) =
                    resolve_layer_z_facing_pair_cells(lower, upper)
                        .map_err(|err| PlanError { reasons: vec![err] })?;
                transparent_interfaces.push(
                    fullmag_ir::ResolvedFdmMultilayerTier2TransparentInterfaceIR {
                        id: id.clone(),
                        minus_layer_index: lower_idx as u32,
                        plus_layer_index: upper_idx as u32,
                        minus_cell_ids,
                        plus_cell_ids,
                        face_areas_m2,
                        axis: 2,
                    },
                );
            }
        }
    }

    let mut tunnel_interfaces = Vec::new();
    for tb in problem.tunnel_barriers.iter().filter(|tb| tb.enabled) {
        let Some((g_p_spm2, g_ap_spm2)) = crate::mtj::normalize_tunnel_conductances(tb) else {
            return Err(PlanError {
                reasons: vec![format!(
                    "mtj_tunnel_conductance_conflict: {prefix} tunnel barrier '{}' has invalid conductances",
                    tb.id
                )],
            });
        };
        let (minus_obj, plus_obj, explicit_normal) = match &tb.surface_selector {
            fullmag_ir::SurfaceSelectorIR::MultilayerFacePair {
                lower_object_id,
                upper_object_id,
                axis,
            } => {
                if *axis != fullmag_ir::MultilayerAxisIR::Z {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} tunnel barrier '{}' requires Z axis",
                            tb.id
                        )],
                    });
                }
                (lower_object_id.as_str(), upper_object_id.as_str(), None)
            }
            fullmag_ir::SurfaceSelectorIR::InterfaceMarker {
                minus_object_id,
                plus_object_id,
                normal,
                ..
            } => (minus_object_id.as_str(), plus_object_id.as_str(), Some(*normal)),
            _ => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} tunnel barrier '{}' requires multilayer_face_pair or interface_marker selector",
                        tb.id
                    )],
                });
            }
        };
        let Some(&m_idx) = layer_index_by_id.get(minus_obj) else {
            return Err(PlanError {
                reasons: vec![format!(
                    "{prefix} tunnel barrier '{}' references unknown layer '{minus_obj}'",
                    tb.id
                )],
            });
        };
        let Some(&p_idx) = layer_index_by_id.get(plus_obj) else {
            return Err(PlanError {
                reasons: vec![format!(
                    "{prefix} tunnel barrier '{}' references unknown layer '{plus_obj}'",
                    tb.id
                )],
            });
        };
        if m_idx == p_idx {
            return Err(PlanError {
                reasons: vec![format!(
                    "{prefix} tunnel barrier '{}' cannot connect layer '{minus_obj}' to itself",
                    tb.id
                )],
            });
        }
        let zc_m = resolved_layers[m_idx].origin_m[2]
            + 0.5 * (resolved_layers[m_idx].grid_cells[2] as f64) * resolved_layers[m_idx].cell_size_m[2];
        let zc_p = resolved_layers[p_idx].origin_m[2]
            + 0.5 * (resolved_layers[p_idx].grid_cells[2] as f64) * resolved_layers[p_idx].cell_size_m[2];
        let (lower_idx, upper_idx, minus_is_lower, default_normal) = if zc_m <= zc_p {
            (m_idx, p_idx, true, [0.0, 0.0, 1.0])
        } else {
            (p_idx, m_idx, false, [0.0, 0.0, -1.0])
        };
        if !seen_z_seams.insert((lower_idx as u32, upper_idx as u32)) {
            return Err(PlanError {
                reasons: vec![format!(
                    "{prefix} duplicate interface across '{}' and '{}'",
                    resolved_layers[lower_idx].object_id,
                    resolved_layers[upper_idx].object_id
                )],
            });
        }
        let stack_normal_unit = match explicit_normal {
            Some(n) => is_positive_unit_vec(n).ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "{prefix} tunnel barrier '{}' normal is degenerate",
                    tb.id
                )],
            })?,
            None => default_normal,
        };
        let lower = &resolved_layers[lower_idx];
        let upper = &resolved_layers[upper_idx];
        let (lower_cells, upper_cells, face_areas_m2) =
            resolve_layer_z_facing_pair_cells(lower, upper)
                .map_err(|err| PlanError { reasons: vec![err] })?;
        let (minus_cell_ids, plus_cell_ids) = if minus_is_lower {
            (lower_cells, upper_cells)
        } else {
            (upper_cells, lower_cells)
        };
        let tmr_0 = if let Some(t) = tb.tmr_0 {
            t
        } else {
            (g_p_spm2 - g_ap_spm2) / g_ap_spm2
        };
        let (spin_coupling_mode, polarization_t) = if tmr_0 > 0.0 {
            (
                fullmag_ir::ResolvedFemTier2TunnelSpinCouplingIR::Polarized,
                (tmr_0 / (2.0 + tmr_0)).sqrt(),
            )
        } else {
            (
                fullmag_ir::ResolvedFemTier2TunnelSpinCouplingIR::Insulating,
                0.0,
            )
        };
        tunnel_interfaces.push(fullmag_ir::ResolvedFdmMultilayerTier2TunnelInterfaceIR {
            id: tb.id.clone(),
            minus_layer_index: m_idx as u32,
            plus_layer_index: p_idx as u32,
            minus_cell_ids,
            plus_cell_ids,
            face_areas_m2,
            stack_normal_unit,
            g_p_spm2,
            g_ap_spm2,
            spin_coupling_mode,
            polarization_t,
        });
    }

    // Resolve external charge and spin Dirichlet boundary faces
    let mut charge_face_map =
        BTreeMap::<(u32, u32, u8, bool), fullmag_ir::ResolvedFdmMultilayerTier2ChargeDirichletFaceIR>::new();
    for boundary in &charge.boundaries {
        match boundary {
            ChargeBoundaryIR::VoltageElectrode {
                id,
                surfaces,
                potential_v,
            } => {
                if !potential_v.is_finite() {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "{prefix} voltage electrode '{id}' has non-finite potential"
                        )],
                    });
                }
                for surface in surfaces {
                    let Some(&l_idx) = layer_index_by_id.get(&surface.object_id) else {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} charge boundary '{id}' references unknown layer '{}'",
                                surface.object_id
                            )],
                        });
                    };
                    let (axis, positive_face) = resolve_surface_face_selector(surface)
                        .ok_or_else(|| PlanError {
                            reasons: vec![format!(
                                "{prefix} charge boundary '{id}' unsupported surface selector '{}'",
                                surface.surface_id
                            )],
                        })?;
                    let (cells, face_area_m2, half_thickness_m) =
                        collect_tier2_boundary_face_cells(&resolved_layers[l_idx], axis, positive_face);
                    if cells.is_empty() {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} charge boundary '{id}' selected zero active cells on '{}'",
                                surface.object_id
                            )],
                        });
                    }
                    for cell_id in cells {
                        let key = (l_idx as u32, cell_id, axis, positive_face);
                        if let Some(prev) = charge_face_map.get(&key) {
                            if (prev.potential_v - *potential_v).abs() > 1.0e-13 {
                                return Err(PlanError {
                                    reasons: vec![format!(
                                        "{prefix} conflicting charge potentials on layer '{}' cell {cell_id}",
                                        resolved_layers[l_idx].object_id
                                    )],
                                });
                            }
                        } else {
                            charge_face_map.insert(
                                key,
                                fullmag_ir::ResolvedFdmMultilayerTier2ChargeDirichletFaceIR {
                                    layer_index: l_idx as u32,
                                    cell_id,
                                    axis,
                                    positive_face,
                                    face_area_m2,
                                    half_thickness_m,
                                    potential_v: *potential_v,
                                },
                            );
                        }
                    }
                }
            }
            ChargeBoundaryIR::Insulating { id, surfaces } => {
                for surface in surfaces {
                    if !layer_index_by_id.contains_key(&surface.object_id) {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} charge insulating boundary '{id}' references unknown layer '{}'",
                                surface.object_id
                            )],
                        });
                    }
                }
            }
            ChargeBoundaryIR::EquipotentialCurrentTerminal { id, .. } => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} EquipotentialCurrentTerminal '{id}' is unsupported in Tier-2; use VoltageElectrode"
                    )],
                });
            }
            ChargeBoundaryIR::NormalCurrentElectrode { id, .. } => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} NormalCurrentElectrode '{id}' is unsupported in multilayer FDM Tier-2"
                    )],
                });
            }
        }
    }
    let charge_dirichlet_faces: Vec<_> = charge_face_map.into_values().collect();
    if charge_dirichlet_faces.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} requires at least one VoltageElectrode boundary face"
            )],
        });
    }

    let mut spin_face_map =
        BTreeMap::<(u32, u32, u8, bool), fullmag_ir::ResolvedFdmMultilayerTier2SpinDirichletFaceIR>::new();
    for boundary in &module.boundaries {
        let (label, surfaces, val) = match boundary {
            SpinBoundaryIR::SpinSink { id, surfaces } => {
                (format!("spin_sink:{id}"), surfaces.as_slice(), [0.0; 3])
            }
            SpinBoundaryIR::SpecifiedSpinPotential {
                id,
                surfaces,
                spin_potential_v,
            } => (
                format!("specified_spin_potential:{id}"),
                surfaces.as_slice(),
                *spin_potential_v,
            ),
            SpinBoundaryIR::SpinInsulating { id, surfaces } => {
                for surface in surfaces {
                    if !layer_index_by_id.contains_key(&surface.object_id) {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} spin insulating boundary '{id}' references unknown layer '{}'",
                                surface.object_id
                            )],
                        });
                    }
                }
                continue;
            }
            SpinBoundaryIR::HomogeneousSpinPotentialGradient { .. } => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} homogeneous spin-potential gradient is unsupported; fallback=none"
                    )],
                });
            }
            SpinBoundaryIR::SpecifiedSpinFlux { .. } => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} specified spin flux is unsupported in multilayer FDM Tier-2"
                    )],
                });
            }
            SpinBoundaryIR::PeriodicSpin { .. } => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} periodic spin boundaries are unsupported in multilayer FDM Tier-2"
                    )],
                });
            }
        };
        if !val.iter().all(|v| v.is_finite()) {
            return Err(PlanError {
                reasons: vec![format!(
                    "{prefix} boundary '{label}' has non-finite spin potential"
                )],
            });
        }
        for surface in surfaces {
            let Some(&l_idx) = layer_index_by_id.get(&surface.object_id) else {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} boundary '{label}' references unknown layer '{}'",
                        surface.object_id
                    )],
                });
            };
            let (axis, positive_face) = resolve_surface_face_selector(surface)
                .ok_or_else(|| PlanError {
                    reasons: vec![format!(
                        "{prefix} boundary '{label}' unsupported surface selector '{}'",
                        surface.surface_id
                    )],
                })?;
            let (cells, face_area_m2, half_thickness_m) =
                collect_tier2_boundary_face_cells(&resolved_layers[l_idx], axis, positive_face);
            if cells.is_empty() {
                return Err(PlanError {
                    reasons: vec![format!(
                        "{prefix} boundary '{label}' selected zero active cells on '{}'",
                        surface.object_id
                    )],
                });
            }
            for cell_id in cells {
                let key = (l_idx as u32, cell_id, axis, positive_face);
                if let Some(prev) = spin_face_map.get(&key) {
                    if (0..3).any(|c| (prev.spin_potential_v[c] - val[c]).abs() > 1.0e-13) {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "{prefix} conflicting spin potentials on layer '{}' cell {cell_id}",
                                resolved_layers[l_idx].object_id
                            )],
                        });
                    }
                } else {
                    spin_face_map.insert(
                        key,
                        fullmag_ir::ResolvedFdmMultilayerTier2SpinDirichletFaceIR {
                            layer_index: l_idx as u32,
                            cell_id,
                            axis,
                            positive_face,
                            face_area_m2,
                            half_thickness_m,
                            spin_potential_v: val,
                        },
                    );
                }
            }
        }
    }
    let spin_dirichlet_faces: Vec<_> = spin_face_map.into_values().collect();
    if spin_dirichlet_faces.is_empty() && !has_bulk_spin_flip && !has_sml_dissipation {
        return Err(PlanError {
            reasons: vec![format!(
                "{prefix} spin operator has unremoved nullspace (requires spin Dirichlet BCs, finite lambda_sf, or active SML reservoir)"
            )],
        });
    }

    const MU0_H_PER_M: f64 = 1.256_637_061_435_917_3e-6;
    let resolved_solver = match resolved_device {
        ExecutionDevice::Gpu => "fdm_multilayer_tier2_cudss_cuda_v1",
        _ => "fdm_multilayer_tier2_gmres_line_cpu_v1",
    };
    let mut capabilities = vec![
        "transport.charge.magnetoresistive".to_string(),
        "transport.spin.steady_drift_diffusion".to_string(),
        "transport.spin.direct_she".to_string(),
        "transport.spin.inverse_she".to_string(),
        "transport.coupling.bidirectional".to_string(),
        "transport.interface.broken_h1_mortar".to_string(),
    ];
    if mixing_interfaces
        .iter()
        .any(|m| m.spin_memory_loss.is_some())
    {
        capabilities.push("transport.spin.memory_loss".to_string());
    }
    if !tunnel_interfaces.is_empty() {
        capabilities.push("transport.mtj.tunnel_barrier".to_string());
    }

    Ok(Some(ResolvedSpinTransportPlanIR {
        module_id: module.id.clone(),
        current_source_id: module.current_source_id.clone(),
        resolved_coupling: coupling,
        requested_execution: requested.clone(),
        resolved_discretization: BackendTarget::Fdm,
        resolved_device,
        resolved_precision: ExecutionPrecision::Double,
        resolved_execution_mode: problem.validation_profile.execution_mode,
        constitutive_version: module.constitutive_version.clone(),
        operator_version: module.solver.operator_version.clone(),
        physical_residual_version: module.solver.physical_residual_version.clone(),
        capabilities,
        inserted_default_boundaries: inserted_fem_default_boundaries(charge, module),
        fdm_object_cells: BTreeMap::new(),
        fdm_cpu_double: None,
        fdm_gpu_double: None,
        fdm_cpu_double_reciprocal: None,
        fdm_cpu_double_transient: None,
        fem_cpu_double: None,
        fem_tier2_broken_h1: None,
        fdm_multilayer_tier2: Some(fullmag_ir::ResolvedFdmMultilayerTier2SpinTransportIR {
            descriptor_schema: "fdm_multilayer_tier2_spin_transport.v1".to_string(),
            charge_definition: charge.clone(),
            time_envelope: time_envelope.cloned(),
            layers: resolved_layers,
            mixing_interfaces,
            transparent_interfaces,
            tunnel_interfaces,
            charge_dirichlet_faces,
            spin_dirichlet_faces,
            gamma_e_rad_per_s_t: gamma0_m_per_a_s / MU0_H_PER_M,
            linear_rel_tol: module.solver.linear.relative_tolerance,
            linear_max_iters: module.solver.linear.max_iterations,
            apply_torque_in_rk,
            resolved_solver: resolved_solver.to_string(),
            stage_coupling: "fdm_multilayer_tier2_native_stage_coupled.v1".to_string(),
        }),
    }))
}

fn materialize_fem_descriptor(
    problem: &ProblemIR,
    module: &fullmag_ir::SpinTransportModuleIR,
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    saturation_magnetization_apm: f64,
    gamma0_m_per_a_s: f64,
    reciprocal: bool,
    time_envelope: Option<&fullmag_ir::TimeEnvelopeIR>,
    active_graph: &ActiveTransportGraph,
) -> Result<ResolvedFemSpinTransportIR, Vec<String>> {
    let prefix = format!("FEM spin transport '{}'", module.id);
    let charge_components = materialize_fem_charge_components(
        charge,
        mesh,
        object_segments,
        mesh_parts,
        "spin transport",
        &module.id,
        &module.current_source_id,
        reciprocal,
    )?;
    let spin_domain = fem_domain_mask(
        &module.domain,
        mesh.cell_count(),
        object_segments,
        "spin domain",
    )?;
    require_full_fem_domain(&spin_domain, "spin domain")?;
    let conductivity = &charge_components.charge_conductivity_spm_per_element;

    let mut spin_by_element: Vec<Option<&fullmag_ir::SpinTransportMaterialIR>> =
        vec![None; mesh.cell_count()];
    for assignment in &module.materials {
        let mask = fem_domain_mask(
            std::slice::from_ref(&assignment.region),
            mesh.cell_count(),
            object_segments,
            "spin material",
        )?;
        for (index, selected) in mask.into_iter().enumerate() {
            if selected {
                if spin_by_element[index].is_some() {
                    return Err(vec![format!(
                        "spin material assignments overlap at FEM element {index}"
                    )]);
                }
                spin_by_element[index] = Some(&assignment.material);
            }
        }
    }
    let Some(reference) = spin_by_element.first().and_then(|material| *material) else {
        return Err(vec![
            "spin material assignments must cover every FEM element".into(),
        ]);
    };
    if spin_by_element
        .iter()
        .any(|material| material.is_none_or(|material| material != reference))
    {
        return Err(vec!["bounded FEM conforming-H1 transport currently requires one uniform spin material across the complete solve domain".into()]);
    }

    if reciprocal && !module.interfaces.is_empty() {
        return Err(vec![
            "bounded FEM M2 currently requires a single conforming domain without internal spin interfaces"
                .into(),
        ]);
    }
    let reciprocal_material = if reciprocal {
        let Some(first_charge) = charge.materials.first() else {
            return Err(vec![
                "bounded FEM M2 requires anisotropic charge material assignments".into(),
            ]);
        };
        let Some(sigma_parallel) = first_charge.material.sigma_parallel_spm else {
            return Err(vec![
                "bounded FEM M2 charge materials require sigma_parallel_Spm".into(),
            ]);
        };
        let Some(sigma_perpendicular) = first_charge.material.sigma_perpendicular_spm else {
            return Err(vec![
                "bounded FEM M2 charge materials require sigma_perpendicular_Spm".into(),
            ]);
        };
        let Some(sigma_ahe) = first_charge.material.sigma_ahe_spm else {
            return Err(vec![
                "bounded FEM M2 charge materials require sigma_AHE_Spm".into(),
            ]);
        };
        for assignment in &charge.materials {
            if assignment.material.sigma_parallel_spm != Some(sigma_parallel)
                || assignment.material.sigma_perpendicular_spm != Some(sigma_perpendicular)
                || assignment.material.sigma_ahe_spm != Some(sigma_ahe)
            {
                return Err(vec![
                    "bounded FEM M2 requires one uniform anisotropic charge tensor across the conforming domain"
                        .into(),
                ]);
            }
        }
        let minimum = sigma_parallel.min(sigma_perpendicular);
        if conductivity.iter().any(|sigma| {
            minimum * reference.sigma_s_spm - reference.polarization_p.powi(2) * sigma.powi(2)
                <= 0.0
        }) {
            return Err(vec![
                "bounded FEM M2 charge/spin material violates the positive Schur complement".into(),
            ]);
        }
        Some(fullmag_ir::ResolvedReciprocalMaterialIR {
            sigma_spm: first_charge.material.sigma_spm,
            sigma_spin_spm: reference.sigma_s_spm,
            sigma_parallel_spm: sigma_parallel,
            sigma_perpendicular_spm: sigma_perpendicular,
            sigma_ahe_spm: sigma_ahe,
            polarization_p: reference.polarization_p,
            theta_sh: reference.theta_sh,
        })
    } else {
        None
    };

    validate_spin_face_exact_boundary_ownership(module, mesh, mesh_parts)?;
    let spin_dirichlet = resolve_spin_dirichlet(module, mesh, mesh_parts)?;
    let spin_insulating_boundaries = resolve_spin_insulating_boundaries(module, mesh, mesh_parts)?;
    validate_fem_boundary_partition(
        "spin",
        mesh,
        spin_dirichlet
            .iter()
            .map(|(marker, _)| ("dirichlet", *marker))
            .chain(spin_insulating_boundaries.iter().flat_map(|boundary| {
                boundary
                    .boundary_attributes
                    .iter()
                    .map(move |marker| (boundary.id.as_str(), *marker))
            })),
    )?;
    let interfaces = module
        .interfaces
        .iter()
        .filter_map(|interface| match interface {
            SpinInterfaceIR::Transparent {
                id,
                side_a,
                side_b,
                normal_a_to_b,
            } => Some(fullmag_ir::ResolvedFemTransportInterfaceIR {
                id: id.clone(),
                side_a: side_a.clone(),
                side_b: side_b.clone(),
                normal_a_to_b: *normal_a_to_b,
                law: "transparent".into(),
            }),
            SpinInterfaceIR::MixingConductance { .. } => None,
        })
        .collect();
    let matching_torques: Vec<_> = problem
        .spin_torque_modules
        .iter()
        .filter_map(|torque| match torque {
            SpinTorqueModuleIR::DriftDiffusionSpinTorque {
                id,
                solve_id,
                target,
                formula_version,
                ..
            } if solve_id == &module.id && active_graph.torque_module_ids.contains(id) => {
                Some((id, target, formula_version))
            }
            _ => None,
        })
        .collect();
    if matching_torques.len() > 1 {
        return Err(vec![format!(
            "{prefix} has more than one active DriftDiffusionSpinTorque consumer"
        )]);
    }
    let torque_target = matching_torques
        .into_iter()
        .next()
        .map(|(id, target, formula_version)| -> Result<_, Vec<String>> {
            Ok(fullmag_ir::ResolvedFemTorqueTargetIR {
                torque_module_id: id.clone(),
                target: target.clone(),
                element_mask: fem_domain_mask(
                    std::slice::from_ref(target),
                    mesh.cell_count(),
                    object_segments,
                    "torque target",
                )?,
                formula_version: formula_version.clone(),
            })
        })
        .transpose()?;
    if torque_target.is_some() && !reciprocal {
        return Err(vec![format!(
            "{prefix} transport torque RHS currently requires reciprocal FEM M2 stage transport; one-way torque remains fail-closed"
        )]);
    }
    if module.boundaries.is_empty() && module.solver.default_external_boundary != "spin_insulating"
    {
        return Err(vec![
            "empty FEM spin boundaries require explicit default_external_boundary=spin_insulating"
                .into(),
        ]);
    }
    let oersted_source_bound = problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            fullmag_ir::EnergyTermIR::OerstedField { source, .. }
                if source == &module.current_source_id
        )
    });
    if reciprocal && oersted_source_bound && charge_components.conservative_current_view.is_some() {
        return Err(vec![format!(
            "{prefix} reciprocal FEM M2 Oersted with a closure-aware RT0/external-lead view requires a dedicated coupled closure realization; H1/P1 combined stage coupling refuses a mismatched current source"
        )]);
    }
    let stage_coupling = if reciprocal && oersted_source_bound {
        FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY
    } else if reciprocal && torque_target.is_some() {
        FEM_STAGE_TRANSPORT_CALLBACK_POLICY
    } else {
        resolve_fem_stage_coupling_for_stage(
            reciprocal,
            oersted_source_bound,
            charge_components.conservative_current_view.as_ref(),
        )
    };
    if torque_target.is_some() && !reciprocal && stage_coupling != FEM_STAGE_OERSTED_CALLBACK_POLICY
    {
        return Err(vec![format!(
            "FEM spin transport '{}' stage coupling requires one-way Oersted with a validated conservative current view",
            module.id
        )]);
    }
    const MU0_H_PER_M: f64 = 1.256_637_061_435_917_3e-6;
    Ok(ResolvedFemSpinTransportIR {
        descriptor_schema: if reciprocal {
            "fullmag.fem.spin_transport_descriptor.m2.v1".into()
        } else {
            "fullmag.fem.spin_transport_descriptor.v1".into()
        },
        charge_definition: charge.clone(),
        time_envelope: time_envelope.cloned(),
        charge_domain: charge_components.charge_domain,
        spin_domain: fullmag_ir::ResolvedFemTransportDomainIR {
            regions: module.domain.clone(),
            element_mask: spin_domain,
        },
        charge_insulating_boundaries: charge_components.charge_insulating_boundaries,
        spin_insulating_boundaries,
        interfaces,
        torque_target,
        charge_conductivity_spm_per_element: charge_components.charge_conductivity_spm_per_element,
        charge_gauge: charge.gauge,
        charge_solver: charge.solver.clone(),
        charge_dirichlet: charge_components.charge_dirichlet,
        spin_dirichlet,
        sigma_s_spm: reference.sigma_s_spm,
        reciprocal_material,
        polarization_p: reference.polarization_p,
        theta_sh: reference.theta_sh,
        lambda_sf_m: reference.lambda_sf_m,
        lambda_j_m: reaction_value(&reference.lambda_j_m),
        lambda_phi_m: reaction_value(&reference.lambda_phi_m),
        saturation_magnetization_apm,
        gamma_e_rad_per_s_t: gamma0_m_per_a_s / MU0_H_PER_M,
        spin_solver: module.solver.clone(),
        resolved_charge_engine: if reciprocal {
            "gmres".into()
        } else {
            "cg".into()
        },
        resolved_spin_engine: "gmres".into(),
        interface_law: "transparent".into(),
        interface_realization: "transparent_conforming_h1".into(),
        stage_coupling: stage_coupling.into(),
        capability_status: "reference_executable".into(),
        implementation_state: "executable".into(),
        validation_state: "algebra_validated".into(),
        validation_scope: if reciprocal {
            "fem_cpu_double_conforming_h1_p1_reciprocal_m2".into()
        } else {
            "fem_cpu_double_conforming_h1_p1_transparent_m1".into()
        },
        oersted_source_bound,
        conservative_current_view: charge_components.conservative_current_view,
    })
}

struct FemChargeComponents {
    charge_domain: fullmag_ir::ResolvedFemTransportDomainIR,
    charge_insulating_boundaries: Vec<fullmag_ir::ResolvedFemBoundaryMarkerSetIR>,
    charge_driven_boundaries: Vec<fullmag_ir::ResolvedFemBoundaryMarkerSetIR>,
    charge_conductivity_spm_per_element: Vec<f64>,
    charge_dirichlet: Vec<(u32, f64)>,
    conservative_current_view: Option<fullmag_ir::ResolvedFemConservativeCurrentViewIR>,
}

#[allow(clippy::too_many_arguments)]
fn materialize_fem_charge_components(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    owner_kind: &str,
    owner_id: &str,
    current_source_id: &str,
    reciprocal: bool,
) -> Result<FemChargeComponents, Vec<String>> {
    if charge.external_lead_preparation.is_some() {
        return Err(vec![format!("{owner_kind} '{owner_id}' external_lead_preparation requires execution-only materialization; legacy charge fallback is forbidden")]);
    }
    if charge.conservative_current_source.is_some() {
        return Err(vec![format!(
            "{owner_kind} '{owner_id}' conservative_current_source execution is unavailable: the current-driven owned-bundle producer is not connected; legacy boundary materialization and solve are forbidden"
        )]);
    }
    let charge_domain_mask = fem_domain_mask(
        &charge.domain,
        mesh.cell_count(),
        object_segments,
        "charge domain",
    )?;
    require_full_fem_domain(&charge_domain_mask, "charge domain")?;
    let conservative_current_view = validate_conservative_current_view(
        charge.conservative_current_view.as_ref(),
        owner_kind,
        owner_id,
        current_source_id,
        mesh,
        reciprocal,
    )?;

    let mut conductivity = vec![f64::NAN; mesh.cell_count()];
    for assignment in &charge.materials {
        let mask = fem_domain_mask(
            std::slice::from_ref(&assignment.region),
            mesh.cell_count(),
            object_segments,
            "charge material",
        )?;
        for (index, selected) in mask.into_iter().enumerate() {
            if selected {
                if conductivity[index].is_finite() {
                    return Err(vec![format!(
                        "charge material assignments overlap at FEM element {index}"
                    )]);
                }
                conductivity[index] = assignment.material.sigma_spm;
            }
        }
    }
    if conductivity
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(vec![
            "charge material assignments must cover every FEM element with finite sigma>0".into(),
        ]);
    }

    validate_charge_face_exact_boundary_ownership(charge, mesh, mesh_parts)?;
    let charge_dirichlet = resolve_charge_dirichlet(charge, mesh, mesh_parts)?;
    let charge_driven_boundaries = resolve_charge_driven_boundaries(charge, mesh, mesh_parts)?;
    let charge_insulating_boundaries =
        resolve_charge_insulating_boundaries(charge, mesh, mesh_parts)?;
    let current_terminal_markers = if charge.gauge
        == fullmag_ir::ChargePotentialGaugeIR::TerminalReference
    {
        charge_driven_boundaries
            .iter()
            .flat_map(|boundary| {
                boundary
                    .boundary_attributes
                    .iter()
                    .map(move |marker| (boundary.id.as_str(), *marker))
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    validate_fem_boundary_partition(
        "charge",
        mesh,
        charge_dirichlet
            .iter()
            .map(|(marker, _)| ("dirichlet", *marker))
            .chain(current_terminal_markers)
            .chain(charge_insulating_boundaries.iter().flat_map(|boundary| {
                boundary
                    .boundary_attributes
                    .iter()
                    .map(move |marker| (boundary.id.as_str(), *marker))
            })),
    )?;
    match charge.gauge {
        fullmag_ir::ChargePotentialGaugeIR::TerminalReference if reciprocal => {
            return Err(vec![
                "terminal-reference gauge is supported only by dedicated one-way antenna current solve".into(),
            ]);
        }
        fullmag_ir::ChargePotentialGaugeIR::TerminalReference if !charge_dirichlet.is_empty() => {
            return Err(vec![
                "terminal-reference gauge conflicts with voltage electrodes".into(),
            ]);
        }
        fullmag_ir::ChargePotentialGaugeIR::DirichletReference if charge_dirichlet.is_empty() => {
            return Err(vec![
                "boundary-reference gauge requires at least one voltage electrode".into(),
            ]);
        }
        fullmag_ir::ChargePotentialGaugeIR::ZeroMean if reciprocal => {
            return Err(vec![
                "bounded FEM M2 requires a Dirichlet voltage reference".into(),
            ]);
        }
        fullmag_ir::ChargePotentialGaugeIR::ZeroMean if !charge_dirichlet.is_empty() => {
            return Err(vec![
                "zero-mean gauge conflicts with voltage electrodes".into()
            ]);
        }
        _ => {}
    }

    Ok(FemChargeComponents {
        charge_domain: fullmag_ir::ResolvedFemTransportDomainIR {
            regions: charge.domain.clone(),
            element_mask: charge_domain_mask,
        },
        charge_insulating_boundaries,
        charge_driven_boundaries,
        charge_conductivity_spm_per_element: conductivity,
        charge_dirichlet,
        conservative_current_view,
    })
}

fn validate_conservative_current_view(
    view: Option<&fullmag_ir::ResolvedFemConservativeCurrentViewIR>,
    owner_kind: &str,
    owner_id: &str,
    current_source_id: &str,
    mesh: &MeshIR,
    reciprocal: bool,
) -> Result<Option<fullmag_ir::ResolvedFemConservativeCurrentViewIR>, Vec<String>> {
    let Some(view) = view else {
        return Ok(None);
    };
    let prefix = format!("FEM {owner_kind} '{owner_id}' conservative current view");
    if reciprocal {
        return Err(vec![format!(
            "{prefix} is only executable on the one-way Ohmic lane; reciprocal M2 must fail closed"
        )]);
    }
    if view.stable_vertex_ids.len() != mesh.nodes.len()
        || view.stable_vertex_ids.iter().any(|id| *id == 0)
        || view.stable_vertex_ids.iter().collect::<BTreeSet<_>>().len()
            != view.stable_vertex_ids.len()
    {
        return Err(vec![format!(
            "{prefix} stable_vertex_ids must be a non-empty, unique, positive identity for every FEM node"
        )]);
    }
    if view.identity.source_module_id != current_source_id {
        return Err(vec![format!(
            "{prefix} identity.source_module_id '{}' does not match current_source_id '{}'",
            view.identity.source_module_id, current_source_id
        )]);
    }
    if view.pins.required_source_state_revision != view.identity.source_state_revision
        || view.pins.required_source_field_digest != view.identity.source_field_digest
        || view.pins.required_mesh_revision != view.identity.mesh_revision
        || view.pins.required_topology_revision != view.identity.topology_revision
    {
        return Err(vec![format!(
            "{prefix} pins must exactly match the accepted source, mesh, and topology identities"
        )]);
    }
    for (label, value) in [
        (
            "source_state_revision",
            &view.identity.source_state_revision,
        ),
        ("source_field_digest", &view.identity.source_field_digest),
        ("conductivity_digest", &view.identity.conductivity_digest),
        ("mesh_revision", &view.identity.mesh_revision),
        ("topology_revision", &view.identity.topology_revision),
        ("geometry_digest", &view.identity.geometry_digest),
        ("envelope_revision", &view.identity.envelope_revision),
        ("envelope_digest", &view.identity.envelope_digest),
        (
            "required_source_state_revision",
            &view.pins.required_source_state_revision,
        ),
        (
            "required_source_field_digest",
            &view.pins.required_source_field_digest,
        ),
        ("required_mesh_revision", &view.pins.required_mesh_revision),
        (
            "required_topology_revision",
            &view.pins.required_topology_revision,
        ),
    ] {
        if value.trim().is_empty() {
            return Err(vec![format!("{prefix} {label} must not be empty")]);
        }
    }
    if !view.identity.evaluated_envelope_multiplier.is_finite()
        || !view.identity.evaluation_time_s.is_finite()
        || view.identity.stage_identity == 0
        || !view.algebraic_relative_tolerance.is_finite()
        || view.algebraic_relative_tolerance <= 0.0
        || !view.physical_relative_gate.is_finite()
        || view.physical_relative_gate <= 0.0
        || !view.physical_absolute_gate_a.is_finite()
        || view.physical_absolute_gate_a <= 0.0
    {
        return Err(vec![format!(
            "{prefix} identity, stage, or physical gates contain invalid values"
        )]);
    }
    if mesh.facets.types.len() != mesh.facets.roles.len()
        || mesh.facets.types.len() + 1 != mesh.facets.offsets.len()
    {
        return Err(vec![format!(
            "{prefix} mesh facet connectivity is malformed"
        )]);
    }
    let mesh_faces = mesh
        .facets
        .require_tri3()
        .map_err(|reason| vec![format!("{prefix} requires a Tri3 boundary mesh: {reason}")])?;
    let mut expected_faces = BTreeSet::new();
    for (ordinal, face) in mesh_faces.iter().enumerate() {
        if !matches!(
            mesh.facets.roles.get(ordinal),
            Some(fullmag_ir::FemFacetRoleIR::Exterior | fullmag_ir::FemFacetRoleIR::PeriodicSeam)
        ) {
            continue;
        }
        let mut stable = [0_u64; 3];
        for (slot, local) in face.iter().enumerate() {
            let index = *local as usize;
            stable[slot] = *view.stable_vertex_ids.get(index).ok_or_else(|| {
                vec![format!(
                    "{prefix} boundary facet {ordinal} references an unknown FEM node"
                )]
            })?;
        }
        stable.sort_unstable();
        if stable[0] == 0 || stable[0] == stable[1] || stable[1] == stable[2] {
            return Err(vec![format!(
                "{prefix} mesh boundary facet {ordinal} has non-canonical stable IDs"
            )]);
        }
        expected_faces.insert(stable);
    }
    if view.boundary_faces.len() != expected_faces.len() {
        return Err(vec![format!(
            "{prefix} must classify every exterior/periodic Tri3 facet exactly once (authored {}, mesh {})",
            view.boundary_faces.len(),
            expected_faces.len()
        )]);
    }
    let mut authored_faces = BTreeSet::new();
    let mut roles = BTreeMap::new();
    for face in &view.boundary_faces {
        let ids = face.face_vertex_ids;
        if ids[0] == 0 || ids[0] >= ids[1] || ids[1] >= ids[2] || !expected_faces.contains(&ids) {
            return Err(vec![format!(
                "{prefix} boundary face {:?} is not a canonical mesh boundary facet",
                ids
            )]);
        }
        if !authored_faces.insert(ids) {
            return Err(vec![format!(
                "{prefix} contains a duplicate boundary face {:?}",
                ids
            )]);
        }
        match face.role {
            fullmag_ir::ConservativeCurrentBoundaryRoleIR::InsulatingOuter => {
                if face.circuit_id.is_some() {
                    return Err(vec![format!(
                        "{prefix} insulating_outer face {:?} carries circuit_id",
                        ids
                    )]);
                }
            }
            fullmag_ir::ConservativeCurrentBoundaryRoleIR::SourceCut
            | fullmag_ir::ConservativeCurrentBoundaryRoleIR::ClosureInterface => {
                if face.circuit_id.as_deref().is_none_or(str::is_empty) {
                    return Err(vec![format!(
                        "{prefix} driven face {:?} requires circuit_id",
                        ids
                    )]);
                }
            }
        }
        roles.insert(ids, face.role);
    }
    if authored_faces != expected_faces {
        return Err(vec![format!(
            "{prefix} does not cover the complete mesh boundary"
        )]);
    }
    if let fullmag_ir::ConservativeCurrentClosureIR::ExternalLead {
        operator_version,
        revision,
        digest,
        drive_id,
        outer_electrode_potential_drop_v,
        lead_mesh,
        lead_conductivity_spm_per_element,
        lead_stable_vertex_ids,
        interface_pairs,
        minus_outer_electrode_face_vertex_ids,
        plus_outer_electrode_face_vertex_ids,
        lead_conductivity_digest,
    } = &view.closure
    {
        if operator_version != "fem_closed_current_extension.v1"
            || revision.trim().is_empty()
            || digest.trim().is_empty()
            || drive_id.trim().is_empty()
            || lead_conductivity_digest.trim().is_empty()
            || !outer_electrode_potential_drop_v.is_finite()
            || *outer_electrode_potential_drop_v == 0.0
        {
            return Err(vec![format!(
                "{prefix} external-lead identity or drive is incomplete"
            )]);
        }
        let lead_elements = lead_mesh
            .require_tet4_elements()
            .map_err(|reason| vec![format!("{prefix} lead mesh requires tet4 cells: {reason}")])?;
        let lead_faces = lead_mesh.require_tri3_boundary_faces().map_err(|reason| {
            vec![format!(
                "{prefix} lead mesh requires tri3 boundary faces: {reason}"
            )]
        })?;
        if lead_mesh.nodes.is_empty()
            || lead_stable_vertex_ids.len() != lead_mesh.nodes.len()
            || lead_stable_vertex_ids.iter().any(|id| *id == 0)
            || lead_stable_vertex_ids.iter().collect::<BTreeSet<_>>().len()
                != lead_stable_vertex_ids.len()
            || lead_conductivity_spm_per_element.len() != lead_elements.len()
            || lead_conductivity_spm_per_element
                .iter()
                .any(|value| !value.is_finite() || *value <= 0.0)
            || interface_pairs.is_empty()
            || minus_outer_electrode_face_vertex_ids.is_empty()
            || plus_outer_electrode_face_vertex_ids.is_empty()
        {
            return Err(vec![format!(
                "{prefix} external-lead mesh/identity is incomplete"
            )]);
        }
        let device_ids = view.stable_vertex_ids.iter().collect::<BTreeSet<_>>();
        if lead_stable_vertex_ids
            .iter()
            .any(|id| device_ids.contains(id))
        {
            return Err(vec![format!(
                "{prefix} device and external-lead stable vertex namespaces must be disjoint"
            )]);
        }
        let mut lead_boundary_keys = BTreeSet::new();
        for face in lead_faces {
            let mut stable = [0_u64; 3];
            for (slot, local) in face.iter().enumerate() {
                let index = *local as usize;
                let Some(id) = lead_stable_vertex_ids.get(index) else {
                    return Err(vec![format!(
                        "{prefix} lead boundary face references an unknown node"
                    )]);
                };
                stable[slot] = *id;
            }
            stable.sort_unstable();
            if stable[0] == 0 || stable[0] == stable[1] || stable[1] == stable[2] {
                return Err(vec![format!(
                    "{prefix} lead boundary face has non-canonical stable IDs"
                )]);
            }
            lead_boundary_keys.insert(stable);
        }
        let mut used_device = BTreeSet::new();
        let mut used_lead = BTreeSet::new();
        for (device_face, lead_face) in interface_pairs {
            if device_face[0] == 0
                || device_face[0] >= device_face[1]
                || device_face[1] >= device_face[2]
                || lead_face[0] == 0
                || lead_face[0] >= lead_face[1]
                || lead_face[1] >= lead_face[2]
                || roles.get(device_face)
                    != Some(&fullmag_ir::ConservativeCurrentBoundaryRoleIR::ClosureInterface)
                || !lead_boundary_keys.contains(lead_face)
                || !used_device.insert(*device_face)
                || !used_lead.insert(*lead_face)
            {
                return Err(vec![format!(
                    "{prefix} external-lead interface map is invalid or duplicated"
                )]);
            }
        }
        if roles
            .values()
            .any(|role| *role == fullmag_ir::ConservativeCurrentBoundaryRoleIR::ClosureInterface)
            && roles.iter().any(|(face, role)| {
                *role == fullmag_ir::ConservativeCurrentBoundaryRoleIR::ClosureInterface
                    && !used_device.contains(face)
            })
        {
            return Err(vec![format!(
                "{prefix} external-lead interface map does not cover every closure-interface face"
            )]);
        }
        let mut electrodes = BTreeSet::new();
        for face in minus_outer_electrode_face_vertex_ids
            .iter()
            .chain(plus_outer_electrode_face_vertex_ids.iter())
        {
            if face[0] == 0
                || face[0] >= face[1]
                || face[1] >= face[2]
                || !lead_boundary_keys.contains(face)
                || used_lead.contains(face)
                || !electrodes.insert(*face)
            {
                return Err(vec![format!(
                    "{prefix} external-lead outer electrode face map is invalid or duplicated"
                )]);
            }
        }
        return Ok(Some(view.clone()));
    }
    let fullmag_ir::ConservativeCurrentClosureIR::ClosedGeometry {
        operator_version,
        revision,
        digest,
        source_cuts,
    } = &view.closure
    else {
        return Err(vec![format!(
            "{prefix} external-lead closure is not yet executable in the public FEM planner"
        )]);
    };
    if !matches!(operator_version.as_str(), "fem_closed_current_geometry.v1" | "fem_closed_current_geometry.v2")
        || revision.trim().is_empty()
        || digest.trim().is_empty()
        || source_cuts.is_empty()
        || (operator_version == "fem_closed_current_geometry.v2" && source_cuts.len() != 1)
    {
        return Err(vec![format!(
            "{prefix} closed_geometry identity/source_cuts are incomplete"
        )]);
    }
    let mut cut_ids = BTreeSet::new();
    for cut in source_cuts {
        if cut.id.trim().is_empty()
            || !cut.potential_drop_v.is_finite()
            || (operator_version == "fem_closed_current_geometry.v2" && cut.potential_drop_v == 0.0)
            || cut.translation_m.iter().any(|value| !value.is_finite())
            || (cut.translation_m.iter().all(|value| *value == 0.0) != (operator_version == "fem_closed_current_geometry.v2"))
            || cut.face_pairs.is_empty()
            || !cut_ids.insert(cut.id.as_str())
        {
            return Err(vec![format!(
                "{prefix} contains an invalid or duplicate source cut"
            )]);
        }
        if operator_version == "fem_closed_current_geometry.v2" {
            let minus_ids = cut.face_pairs.iter().flat_map(|pair| pair.minus_face_vertex_ids).collect::<BTreeSet<_>>();
            let plus_ids = cut.face_pairs.iter().flat_map(|pair| pair.plus_face_vertex_ids).collect::<BTreeSet<_>>();
            if !minus_ids.is_disjoint(&plus_ids) {
                return Err(vec![format!("{prefix} v2 sourcecut traces require globally disjoint stable IDs")]);
            }
        }
        let positions = if operator_version == "fem_closed_current_geometry.v2" {
            view.stable_vertex_ids.iter().enumerate()
                .map(|(i, id)| (*id, mesh.nodes[i])).collect::<BTreeMap<_, _>>()
        } else {
            BTreeMap::new()
        };
        for pair in &cut.face_pairs {
            if pair.minus_face_vertex_ids == pair.plus_face_vertex_ids {
                return Err(vec![format!(
                    "{prefix} source cut '{}' must pair distinct minus and plus faces",
                    cut.id
                )]);
            }
            if operator_version == "fem_closed_current_geometry.v2" {
                if pair.minus_face_vertex_ids.iter().any(|id| pair.plus_face_vertex_ids.contains(id)) {
                    return Err(vec![format!("{prefix} v2 traces require distinct stable IDs")]);
                }
                for id in pair.minus_face_vertex_ids {
                    let Some(xyz) = positions.get(&id) else {
                        return Err(vec![format!("{prefix} v2 sourcecut references unknown vertex")]);
                    };
                    if !pair.plus_face_vertex_ids.iter().any(|plus| positions.get(plus).is_some_and(|other| {
                        xyz.iter().zip(other).all(|(a, b)| a.to_bits() == b.to_bits())
                    })) {
                        return Err(vec![format!("{prefix} v2 sourcecut requires bit-identical paired coordinates")]);
                    }
                }
            }
            for face in [pair.minus_face_vertex_ids, pair.plus_face_vertex_ids] {
                if face[0] == 0
                    || face[0] >= face[1]
                    || face[1] >= face[2]
                    || roles.get(&face)
                        != Some(&fullmag_ir::ConservativeCurrentBoundaryRoleIR::SourceCut)
                {
                    return Err(vec![format!(
                        "{prefix} source cut '{}' references a face that is not authored as source_cut",
                        cut.id
                    )]);
                }
            }
        }
    }
    Ok(Some(view.clone()))
}

fn fem_domain_mask(
    regions: &[RegionRefIR],
    element_count: usize,
    segments: &[FemObjectSegmentIR],
    label: &str,
) -> Result<Vec<bool>, Vec<String>> {
    let mut mask = vec![false; element_count];
    for region in regions {
        if let Some(region_id) = region.region_id.as_deref() {
            return Err(vec![format!(
                "{label} region_id '{region_id}' has no exact FEM subregion realization"
            )]);
        }
        let matching = segments
            .iter()
            .filter(|segment| {
                segment.object_id == region.object_id
                    || segment.geometry_id.as_deref() == Some(region.object_id.as_str())
            })
            .collect::<Vec<_>>();
        if matching.is_empty() {
            return Err(vec![format!(
                "{label} object '{}' is absent from the resolved FEM mesh",
                region.object_id
            )]);
        }
        for segment in matching {
            let start = segment.element_start as usize;
            let end = start.saturating_add(segment.element_count as usize);
            if end > element_count {
                return Err(vec![format!(
                    "{label} object '{}' element range exceeds the FEM mesh",
                    region.object_id
                )]);
            }
            mask[start..end].fill(true);
        }
    }
    Ok(mask)
}

fn require_full_fem_domain(mask: &[bool], label: &str) -> Result<(), Vec<String>> {
    if mask.iter().all(|selected| *selected) && !mask.is_empty() {
        Ok(())
    } else {
        Err(vec![format!(
            "FEM conforming-H1 M1 requires {label} to cover the complete resolved mesh; submesh restriction is not implemented"
        )])
    }
}

fn surface_markers(
    surface: &fullmag_ir::SurfaceRefIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<u32>, Vec<String>> {
    let resolved = resolve_fem_surface_selector(
        mesh,
        mesh_parts,
        &surface.object_id,
        &surface.surface_id,
        None,
    )
    .map_err(|reason| vec![reason])?;
    if resolved.boundary_face_indices.is_empty() {
        return Err(vec![format!(
            "surface '{}:{}' has no boundary-face indices and cannot map to MFEM attributes",
            surface.object_id, surface.surface_id
        )]);
    }
    let mut markers = BTreeSet::new();
    for index in resolved.boundary_face_indices {
        let marker = mesh
            .boundary_markers
            .get(index as usize)
            .copied()
            .ok_or_else(|| {
                vec![format!(
                    "surface '{}:{}' references boundary face {index} without a marker",
                    surface.object_id, surface.surface_id
                )]
            })?;
        if marker == 0 {
            return Err(vec![format!(
                "surface '{}:{}' resolves MFEM boundary attribute 0",
                surface.object_id, surface.surface_id
            )]);
        }
        markers.insert(marker);
    }
    Ok(markers.into_iter().collect())
}

fn charge_boundary_assignments(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
) -> Vec<(String, Vec<&fullmag_ir::SurfaceRefIR>)> {
    charge
        .boundaries
        .iter()
        .map(|boundary| {
            let kind = match boundary {
                ChargeBoundaryIR::EquipotentialCurrentTerminal { .. } => "current_terminal",
                ChargeBoundaryIR::VoltageElectrode { .. } => "voltage",
                ChargeBoundaryIR::NormalCurrentElectrode { .. } => "normal_current",
                ChargeBoundaryIR::Insulating { .. } => "insulating",
            };
            (
                format!("{kind}:{}", boundary.id()),
                boundary.surfaces().iter().collect::<Vec<_>>(),
            )
        })
        .collect()
}

fn spin_boundary_assignments(
    module: &fullmag_ir::SpinTransportModuleIR,
) -> Vec<(String, Vec<&fullmag_ir::SurfaceRefIR>)> {
    module
        .boundaries
        .iter()
        .map(|boundary| match boundary {
            SpinBoundaryIR::SpinSink { id, surfaces } => {
                (format!("spin_sink:{id}"), surfaces.iter().collect::<Vec<_>>())
            }
            SpinBoundaryIR::SpecifiedSpinPotential { id, surfaces, .. } => (
                format!("specified_spin_potential:{id}"),
                surfaces.iter().collect::<Vec<_>>(),
            ),
            SpinBoundaryIR::SpinInsulating { id, surfaces } => (
                format!("spin_insulating:{id}"),
                surfaces.iter().collect::<Vec<_>>(),
            ),
            SpinBoundaryIR::HomogeneousSpinPotentialGradient { id, surfaces } => (
                format!("homogeneous_spin_potential_gradient:{id}"),
                surfaces.iter().collect::<Vec<_>>(),
            ),
            SpinBoundaryIR::SpecifiedSpinFlux { id, surfaces, .. } => (
                format!("specified_spin_flux:{id}"),
                surfaces.iter().collect::<Vec<_>>(),
            ),
            SpinBoundaryIR::PeriodicSpin {
                id,
                minus_surface,
                plus_surface,
                ..
            } => (
                format!("periodic_spin:{id}"),
                vec![minus_surface, plus_surface],
            ),
        })
        .collect()
}

fn validate_charge_face_exact_boundary_ownership(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<(), Vec<String>> {
    let assignments = charge_boundary_assignments(charge);
    validate_face_exact_boundary_ownership("charge", mesh, mesh_parts, &assignments)
}

fn validate_spin_face_exact_boundary_ownership(
    module: &fullmag_ir::SpinTransportModuleIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<(), Vec<String>> {
    let assignments = spin_boundary_assignments(module);
    validate_face_exact_boundary_ownership("spin", mesh, mesh_parts, &assignments)
}

fn validate_charge_tier2_boundary_disjointness(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<(), Vec<String>> {
    let assignments = charge_boundary_assignments(charge);
    validate_tier2_boundary_disjointness("charge", mesh, mesh_parts, &assignments)
}

fn validate_spin_tier2_boundary_disjointness(
    module: &fullmag_ir::SpinTransportModuleIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<(), Vec<String>> {
    let assignments = spin_boundary_assignments(module);
    validate_tier2_boundary_disjointness("spin", mesh, mesh_parts, &assignments)
}

fn validate_tier2_boundary_disjointness(
    family: &str,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
    assignments: &[(String, Vec<&fullmag_ir::SurfaceRefIR>)],
) -> Result<(), Vec<String>> {
    let external = external_fem_boundary_markers(mesh)?;
    if assignments.is_empty() {
        return Ok(());
    }
    let mut face_owners = BTreeMap::<u32, &str>::new();
    for (owner, surfaces) in assignments {
        let mut selected_faces = BTreeSet::new();
        for surface in surfaces {
            let resolved = resolve_fem_surface_selector(
                mesh,
                mesh_parts,
                &surface.object_id,
                &surface.surface_id,
                None,
            )
            .map_err(|reason| vec![reason])?;
            if resolved.boundary_face_indices.is_empty() {
                return Err(vec![format!(
                    "FEM Tier-2 {family} boundary assignment '{owner}' has no external boundary-face indices"
                )]);
            }
            selected_faces.extend(resolved.boundary_face_indices);
        }
        for face_index in selected_faces {
            let idx = face_index as usize;
            if idx >= mesh.facet_count() {
                return Err(vec![format!(
                    "FEM Tier-2 {family} boundary assignment '{owner}' references face {face_index} outside mesh"
                )]);
            }
            if mesh.facets.roles.get(idx).copied()
                == Some(fullmag_ir::FemFacetRoleIR::MaterialInterface)
            {
                return Err(vec![format!(
                    "FEM Tier-2 {family} boundary assignment '{owner}' references internal MaterialInterface face {face_index}"
                )]);
            }
            if let Some(existing) = face_owners.insert(face_index, owner.as_str()) {
                if existing != owner.as_str() {
                    return Err(vec![format!(
                        "conflicting FEM Tier-2 {family} boundary assignments '{existing}' and '{owner}' on external face {face_index}"
                    )]);
                }
            }
            let marker = mesh.boundary_markers[idx];
            if !external.contains(&marker) {
                return Err(vec![format!(
                    "FEM Tier-2 {family} boundary '{owner}' references non-external boundary attribute {marker}"
                )]);
            }
        }
    }
    Ok(())
}

fn validate_face_exact_boundary_ownership(
    family: &str,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
    assignments: &[(String, Vec<&fullmag_ir::SurfaceRefIR>)],
) -> Result<(), Vec<String>> {
    external_fem_boundary_markers(mesh)?;
    if assignments.is_empty() {
        return Ok(());
    }

    let mut face_owners = vec![None::<&str>; mesh.facet_count()];
    for (owner, surfaces) in assignments {
        let mut selected_faces = BTreeSet::new();
        for surface in surfaces {
            let resolved = resolve_fem_surface_selector(
                mesh,
                mesh_parts,
                &surface.object_id,
                &surface.surface_id,
                None,
            )
            .map_err(|reason| vec![reason])?;
            if resolved.boundary_face_indices.is_empty() {
                return Err(vec![format!(
                    "FEM {family} face-exact assignment '{owner}' has no external boundary-face indices"
                )]);
            }
            selected_faces.extend(resolved.boundary_face_indices);
        }
        for face_index in selected_faces {
            let slot = face_owners.get_mut(face_index as usize).ok_or_else(|| {
                vec![format!(
                    "FEM {family} face-exact assignment '{owner}' references external face {face_index} outside the mesh"
                )]
            })?;
            if let Some(existing) = slot {
                if *existing != owner {
                    return Err(vec![format!(
                        "conflicting FEM {family} face-exact assignments '{existing}' and '{owner}' on external face {face_index}"
                    )]);
                }
            } else {
                *slot = Some(owner);
            }
        }
    }

    let mut marker_owners = BTreeMap::<u32, &str>::new();
    for (face_index, marker) in mesh.boundary_markers.iter().copied().enumerate() {
        if mesh.facets.roles.get(face_index).copied()
            == Some(fullmag_ir::FemFacetRoleIR::MaterialInterface)
        {
            continue;
        }
        let Some(owner) = face_owners[face_index] else {
            return Err(vec![format!(
                "FEM {family} face-exact ownership is incomplete: external face {face_index} with boundary attribute {marker} is unassigned"
            )]);
        };
        if let Some(existing) = marker_owners.insert(marker, owner) {
            if existing != owner {
                return Err(vec![format!(
                    "FEM {family} boundary attribute {marker} spans faces owned by different face-exact assignments '{existing}' and '{owner}'"
                )]);
            }
        }
    }
    Ok(())
}

fn insert_scalar_bc(
    map: &mut BTreeMap<u32, f64>,
    marker: u32,
    value: f64,
    label: &str,
) -> Result<(), Vec<String>> {
    if map.insert(marker, value).is_some() {
        return Err(vec![format!(
            "conflicting {label} assignments on MFEM boundary attribute {marker}"
        )]);
    }
    Ok(())
}

fn insert_vector_bc(
    map: &mut BTreeMap<u32, [f64; 3]>,
    marker: u32,
    value: [f64; 3],
    label: &str,
) -> Result<(), Vec<String>> {
    if map.insert(marker, value).is_some() {
        return Err(vec![format!(
            "conflicting {label} assignments on MFEM boundary attribute {marker}"
        )]);
    }
    Ok(())
}

fn resolve_charge_dirichlet(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<(u32, f64)>, Vec<String>> {
    let mut values = BTreeMap::new();
    for boundary in &charge.boundaries {
        match boundary {
            ChargeBoundaryIR::EquipotentialCurrentTerminal { surfaces, .. } => {
                for surface in surfaces {
                    let _ = surface_markers(surface, mesh, mesh_parts)?;
                }
            }
            ChargeBoundaryIR::VoltageElectrode {
                surfaces,
                potential_v,
                ..
            } => {
                let mut markers = BTreeSet::new();
                for surface in surfaces {
                    markers.extend(surface_markers(surface, mesh, mesh_parts)?);
                }
                for marker in markers {
                    insert_scalar_bc(&mut values, marker, *potential_v, "voltage")?;
                }
            }
            ChargeBoundaryIR::Insulating { surfaces, .. } => {
                for surface in surfaces {
                    let _ = surface_markers(surface, mesh, mesh_parts)?;
                }
            }
            ChargeBoundaryIR::NormalCurrentElectrode { .. } => {
                return Err(vec![
                    "normal-current electrodes are unsupported by FEM M1 C ABI".into(),
                ]);
            }
        }
    }
    Ok(values.into_iter().collect())
}

fn resolve_charge_driven_boundaries(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<fullmag_ir::ResolvedFemBoundaryMarkerSetIR>, Vec<String>> {
    charge
        .boundaries
        .iter()
        .filter_map(|boundary| match boundary {
            ChargeBoundaryIR::EquipotentialCurrentTerminal { id, surfaces }
            | ChargeBoundaryIR::VoltageElectrode { id, surfaces, .. } => Some((id, surfaces)),
            _ => None,
        })
        .map(|(id, surfaces)| {
            let mut markers = BTreeSet::new();
            for surface in surfaces {
                markers.extend(surface_markers(surface, mesh, mesh_parts)?);
            }
            Ok(fullmag_ir::ResolvedFemBoundaryMarkerSetIR {
                id: id.clone(),
                boundary_attributes: markers.into_iter().collect(),
            })
        })
        .collect()
}

fn resolve_charge_insulating_boundaries(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<fullmag_ir::ResolvedFemBoundaryMarkerSetIR>, Vec<String>> {
    if charge.boundaries.is_empty() {
        return Ok(vec![fullmag_ir::ResolvedFemBoundaryMarkerSetIR {
            id: "default:charge_insulating".into(),
            boundary_attributes: external_fem_boundary_markers(mesh)?.into_iter().collect(),
        }]);
    }
    charge
        .boundaries
        .iter()
        .filter_map(|boundary| match boundary {
            ChargeBoundaryIR::Insulating { id, surfaces } => Some((id, surfaces)),
            _ => None,
        })
        .map(|(id, surfaces)| {
            let mut markers = BTreeSet::new();
            for surface in surfaces {
                markers.extend(surface_markers(surface, mesh, mesh_parts)?);
            }
            Ok(fullmag_ir::ResolvedFemBoundaryMarkerSetIR {
                id: id.clone(),
                boundary_attributes: markers.into_iter().collect(),
            })
        })
        .collect()
}

fn resolve_spin_dirichlet(
    module: &fullmag_ir::SpinTransportModuleIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<(u32, [f64; 3])>, Vec<String>> {
    let mut values = BTreeMap::new();
    for boundary in &module.boundaries {
        match boundary {
            fullmag_ir::SpinBoundaryIR::SpinSink { surfaces, .. } => {
                let mut markers = BTreeSet::new();
                for surface in surfaces {
                    markers.extend(surface_markers(surface, mesh, mesh_parts)?);
                }
                for marker in markers {
                    insert_vector_bc(&mut values, marker, [0.0; 3], "spin potential")?;
                }
            }
            fullmag_ir::SpinBoundaryIR::SpecifiedSpinPotential {
                surfaces,
                spin_potential_v,
                ..
            } => {
                let mut markers = BTreeSet::new();
                for surface in surfaces {
                    markers.extend(surface_markers(surface, mesh, mesh_parts)?);
                }
                for marker in markers {
                    insert_vector_bc(&mut values, marker, *spin_potential_v, "spin potential")?;
                }
            }
            fullmag_ir::SpinBoundaryIR::SpinInsulating { surfaces, .. } => {
                for surface in surfaces {
                    let _ = surface_markers(surface, mesh, mesh_parts)?;
                }
            }
            fullmag_ir::SpinBoundaryIR::HomogeneousSpinPotentialGradient { .. } => {
                return Err(vec![
                    "homogeneous spin-potential gradient is unsupported by FEM; fallback=none".into(),
                ]);
            }
            fullmag_ir::SpinBoundaryIR::SpecifiedSpinFlux { .. } => {
                return Err(vec![
                    "specified spin flux is unsupported by FEM M1 C ABI".into()
                ]);
            }
            fullmag_ir::SpinBoundaryIR::PeriodicSpin { .. } => {
                return Err(vec![
                    "periodic spin boundaries are unsupported by FEM conforming-H1 M1".into(),
                ]);
            }
        }
    }
    Ok(values.into_iter().collect())
}

fn resolve_spin_insulating_boundaries(
    module: &fullmag_ir::SpinTransportModuleIR,
    mesh: &MeshIR,
    mesh_parts: &[FemMeshPartIR],
) -> Result<Vec<fullmag_ir::ResolvedFemBoundaryMarkerSetIR>, Vec<String>> {
    if module.boundaries.is_empty() {
        return Ok(vec![fullmag_ir::ResolvedFemBoundaryMarkerSetIR {
            id: "default:spin_insulating".into(),
            boundary_attributes: external_fem_boundary_markers(mesh)?.into_iter().collect(),
        }]);
    }
    module
        .boundaries
        .iter()
        .filter_map(|boundary| match boundary {
            fullmag_ir::SpinBoundaryIR::SpinInsulating { id, surfaces } => Some((id, surfaces)),
            _ => None,
        })
        .map(|(id, surfaces)| {
            let mut markers = BTreeSet::new();
            for surface in surfaces {
                markers.extend(surface_markers(surface, mesh, mesh_parts)?);
            }
            Ok(fullmag_ir::ResolvedFemBoundaryMarkerSetIR {
                id: id.clone(),
                boundary_attributes: markers.into_iter().collect(),
            })
        })
        .collect()
}

fn inserted_fem_default_boundaries(
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    module: &fullmag_ir::SpinTransportModuleIR,
) -> Vec<String> {
    let mut defaults = Vec::new();
    if charge.boundaries.is_empty() {
        defaults.push("charge:all_external_surfaces=insulating".into());
    }
    if module.boundaries.is_empty() {
        defaults.push("spin:all_external_surfaces=spin_insulating".into());
    }
    defaults
}

fn external_fem_boundary_markers(mesh: &MeshIR) -> Result<BTreeSet<u32>, Vec<String>> {
    if mesh.boundary_markers.len() != mesh.facet_count() {
        return Err(vec![format!(
            "FEM boundary marker count {} does not match external boundary face count {}",
            mesh.boundary_markers.len(),
            mesh.facet_count()
        )]);
    }
    let markers = mesh
        .boundary_markers
        .iter()
        .copied()
        .enumerate()
        .filter(|(idx, _)| {
            mesh.facets.roles.get(*idx).copied()
                != Some(fullmag_ir::FemFacetRoleIR::MaterialInterface)
        })
        .map(|(_, marker)| marker)
        .collect::<BTreeSet<_>>();
    if markers.is_empty() || markers.contains(&0) {
        return Err(vec![
            "FEM external boundary faces require non-zero MFEM boundary attributes".into(),
        ]);
    }
    Ok(markers)
}

fn validate_fem_boundary_partition<'a>(
    family: &str,
    mesh: &MeshIR,
    assignments: impl Iterator<Item = (&'a str, u32)>,
) -> Result<(), Vec<String>> {
    let external = external_fem_boundary_markers(mesh)?;
    let mut owners = BTreeMap::<u32, &str>::new();
    for (owner, marker) in assignments {
        if !external.contains(&marker) {
            return Err(vec![format!(
                "FEM {family} boundary '{owner}' references non-external boundary attribute {marker}"
            )]);
        }
        if let Some(existing) = owners.insert(marker, owner) {
            return Err(vec![format!(
                "conflicting FEM {family} boundary assignments '{existing}' and '{owner}' on boundary attribute {marker}"
            )]);
        }
    }
    let covered = owners.keys().copied().collect::<BTreeSet<_>>();
    let missing = external.difference(&covered).copied().collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(vec![format!(
            "FEM {family} boundary assignments do not cover external boundary attributes {missing:?}"
        )]);
    }
    Ok(())
}

fn materialize_fdm_descriptor(
    problem: &ProblemIR,
    module: &fullmag_ir::SpinTransportModuleIR,
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    context: &FdmSpinTransportResolutionContext<'_>,
    time_envelope: Option<&fullmag_ir::TimeEnvelopeIR>,
    active_graph: &ActiveTransportGraph,
) -> Result<ResolvedFdmSpinTransportIR, Vec<String>> {
    if charge.external_lead_preparation.is_some() {
        return Err(vec![format!("spin transport '{}' external_lead_preparation requires execution-only materialization; no FDM fallback", module.id)]);
    }
    if charge.conservative_current_source.is_some() {
        return Err(vec![format!(
            "spin transport '{}' conservative_current_source has no FDM source-solve realization; legacy FDM charge fallback is forbidden",
            module.id
        )]);
    }
    let count = context.region_mask.len();
    if count == 0
        || context.initial_magnetization.len() != count
        || context.saturation_magnetization_apm.len() != count
        || context
            .active_mask
            .is_some_and(|active| active.len() != count)
    {
        return Err(vec![format!(
            "spin transport '{}' planner context does not match the resolved FDM grid",
            module.id
        )]);
    }
    let charge_active_cells = union_region_masks(&charge.domain, context, "charge domain")?;
    let spin_active_cells = union_region_masks(&module.domain, context, "spin domain")?;
    let magnetic_active_mask = context
        .active_mask
        .map(<[bool]>::to_vec)
        .unwrap_or_else(|| vec![true; count]);
    let first_outside = |subset: &[bool], superset: &[bool]| {
        subset
            .iter()
            .zip(superset)
            .position(|(selected, covered)| *selected && !*covered)
    };
    if let Some(cell) = first_outside(&spin_active_cells, &charge_active_cells) {
        return Err(vec![format!(
            "spin transport '{}' domain must be a subset of the transport charge domain (cell {cell})",
            module.id
        )]);
    }
    if let Some(cell) = first_outside(&magnetic_active_mask, &charge_active_cells) {
        return Err(vec![format!(
            "magnetic domain must be a subset of the transport charge domain (cell {cell})"
        )]);
    }
    if let Some(cell) = first_outside(&magnetic_active_mask, &spin_active_cells) {
        return Err(vec![format!(
            "magnetic domain must be a subset of spin transport '{}' domain (cell {cell})",
            module.id
        )]);
    }

    let mut charge_conductivity_spm = vec![0.0; count];
    let mut charge_assigned = vec![false; count];
    for assignment in &charge.materials {
        assign_scalar_field(
            &assignment.region,
            assignment.material.sigma_spm,
            &charge_active_cells,
            context,
            &mut charge_conductivity_spm,
            &mut charge_assigned,
            "charge material",
        )?;
    }
    require_complete_assignment(&charge_active_cells, &charge_assigned, "charge material")?;

    let mut spin_conductivity_spm = vec![0.0; count];
    let mut polarization_p = vec![0.0; count];
    let mut theta_sh = vec![0.0; count];
    let mut reactions = vec![
        ResolvedSpinReactionLengthsIR {
            spin_flip_m: None,
            exchange_m: None,
            dephasing_m: None,
        };
        count
    ];
    let mut spin_assigned = vec![false; count];
    for assignment in &module.materials {
        let mask = resolve_region_mask(&assignment.region, context, "spin material")?;
        for cell in 0..count {
            if mask[cell] && spin_active_cells[cell] {
                if spin_assigned[cell] {
                    return Err(vec![format!(
                        "spin transport '{}' has overlapping spin material assignments at cell {}",
                        module.id, cell
                    )]);
                }
                spin_assigned[cell] = true;
                spin_conductivity_spm[cell] = assignment.material.sigma_s_spm;
                polarization_p[cell] = assignment.material.polarization_p;
                theta_sh[cell] = assignment.material.theta_sh;
                reactions[cell] = ResolvedSpinReactionLengthsIR {
                    spin_flip_m: Some(assignment.material.lambda_sf_m),
                    exchange_m: reaction_value(&assignment.material.lambda_j_m),
                    dephasing_m: reaction_value(&assignment.material.lambda_phi_m),
                };
            }
        }
    }
    require_complete_assignment(&spin_active_cells, &spin_assigned, "spin material")?;

    let (charge_boundaries, specified_current_faces) = resolve_charge_boundaries(
        &charge.boundaries,
        &charge_active_cells,
        context,
        module.solver.engine == "native_m1_v1",
    )?;
    let structured_current_closure =
        materialize_structured_current_closure(problem, charge, &charge_active_cells, context)?;
    let spin_boundaries = resolve_spin_boundaries(
        &module.boundaries,
        &module.solver.default_external_boundary,
        &spin_active_cells,
        context,
    )?;
    let interfaces = resolve_interfaces(module, context)?;

    let mut matching_torques = Vec::new();
    for torque in &problem.spin_torque_modules {
        let candidate = match torque {
            SpinTorqueModuleIR::DriftDiffusionSpinTorque {
                id,
                solve_id,
                target,
                formula_version,
                ..
            } if solve_id == &module.id => Some((id, target, formula_version)),
            _ => None,
        };
        let Some((id, target, formula_version)) = candidate else {
            continue;
        };
        if active_graph.torque_module_ids.contains(id) {
            matching_torques.push((id, target, formula_version));
        }
    }
    if matching_torques.len() > 1 {
        return Err(vec![format!(
            "spin transport '{}' has more than one DriftDiffusionSpinTorque consumer",
            module.id
        )]);
    }
    let (torque_target_cells, torque_target_masks, torque_formula_version) = if let Some((
        torque_id,
        target,
        formula,
    )) =
        matching_torques.first()
    {
        let target_mask = resolve_region_mask(target, context, "transport torque target")?;
        if let Some(cell) = first_outside(&target_mask, &magnetic_active_mask) {
            return Err(vec![format!(
                "transport torque target '{}' must be a subset of the magnetic domain (cell {cell})",
                torque_id
            )]);
        }
        if let Some(cell) = first_outside(&target_mask, &spin_active_cells) {
            return Err(vec![format!(
                "transport torque target '{}' must be a subset of the spin transport domain (cell {cell})",
                torque_id
            )]);
        }
        if let Some(cell) = target_mask.iter().enumerate().find_map(|(cell, selected)| {
            (*selected
                && (!context.saturation_magnetization_apm[cell].is_finite()
                    || context.saturation_magnetization_apm[cell] <= 0.0))
                .then_some(cell)
        }) {
            return Err(vec![format!(
                "transport torque target '{}' requires finite positive saturation magnetization on cell {cell}",
                torque_id
            )]);
        }
        (
            target_mask.clone(),
            vec![fullmag_ir::ResolvedFdmTorqueTargetMaskIR {
                torque_module_id: (*torque_id).to_string(),
                target: (*target).clone(),
                active_mask: target_mask,
            }],
            Some((*formula).clone()),
        )
    } else {
        (vec![false; count], Vec::new(), None)
    };
    let has_magnetic_sink = reactions
        .iter()
        .any(|reaction| reaction.exchange_m.is_some() || reaction.dephasing_m.is_some())
        || module
            .interfaces
            .iter()
            .any(|interface| matches!(interface, SpinInterfaceIR::MixingConductance { .. }));
    let mut terminal_count = 0usize;
    let all_terminal_currents_zero = charge.boundaries.iter().all(|boundary| {
        if let ChargeBoundaryIR::NormalCurrentElectrode {
            outward_current_density_apm2,
            ..
        } = boundary
        {
            terminal_count += 1;
            *outward_current_density_apm2 == 0.0
        } else {
            true
        }
    }) && terminal_count > 0;
    if has_magnetic_sink && torque_formula_version.is_none() && !all_terminal_currents_zero {
        return Err(vec![format!(
            "spin transport '{}' has magnetic spin sinks but no DriftDiffusionSpinTorque target",
            module.id
        )]);
    }
    const MU0_H_PER_M: f64 = 1.256_637_061_435_917_3e-6;
    let oersted_source_bound = problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            fullmag_ir::EnergyTermIR::OerstedField { source, .. }
                if source == &module.current_source_id
        )
    });
    Ok(ResolvedFdmSpinTransportIR {
        descriptor_schema: "fullmag.fdm.spin_transport_descriptor.v1".to_string(),
        realization: if module.solver.engine == "native_m1_v1" {
            FdmCpuTransportRealizationIR::NativeM1V1
        } else {
            FdmCpuTransportRealizationIR::RustReferenceV1
        },
        enclosing_execution_mode: problem.validation_profile.execution_mode,
        time_envelope: time_envelope.cloned(),
        transport_active_mask: charge_active_cells.clone(),
        magnetic_active_mask,
        charge_active_cells,
        charge_conductivity_spm,
        charge_boundaries,
        specified_current_faces,
        structured_current_closure,
        charge_gauge: charge.gauge,
        charge_solver: charge.solver.clone(),
        spin_active_cells,
        spin_conductivity_spm,
        polarization_p,
        theta_sh,
        reactions,
        region_ids: context.region_mask.to_vec(),
        spin_boundaries,
        interfaces,
        torque_target_masks,
        torque_target_cells,
        saturation_magnetization_apm: context.saturation_magnetization_apm.to_vec(),
        gamma_e_rad_per_s_t: context.gamma0_m_per_a_s / MU0_H_PER_M,
        spin_solver: module.solver.clone(),
        torque_formula_version,
        oersted_source_bound,
    })
}

pub(crate) fn materialize_fdm_gpu_charge_descriptor(
    module_id: &str,
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    context: &FdmSpinTransportResolutionContext<'_>,
) -> Result<ResolvedFdmGpuChargeTransportIR, Vec<String>> {
    if charge.external_lead_preparation.is_some() {
        return Err(vec![format!("FDM GPU charge transport '{module_id}' external_lead_preparation requires execution-only materialization; no FDM fallback")]);
    }
    if charge.conservative_current_source.is_some() {
        return Err(vec![format!(
            "FDM GPU charge transport '{module_id}' conservative_current_source has no FDM source-solve realization; legacy FDM charge fallback is forbidden"
        )]);
    }
    let count = context.region_mask.len();
    if count == 0
        || context
            .active_mask
            .is_some_and(|active| active.len() != count)
    {
        return Err(vec![format!(
            "FDM GPU charge transport '{module_id}' planner context does not match the resolved FDM grid"
        )]);
    }

    let charge_active_cells = union_region_masks(&charge.domain, context, "charge domain")?;
    let mut charge_conductivity_spm = vec![0.0; count];
    let mut assigned = vec![false; count];
    for assignment in &charge.materials {
        assign_scalar_field(
            &assignment.region,
            assignment.material.sigma_spm,
            &charge_active_cells,
            context,
            &mut charge_conductivity_spm,
            &mut assigned,
            "charge material",
        )?;
    }
    require_complete_assignment(&charge_active_cells, &assigned, "charge material")?;

    let descriptor_schema = "fullmag.fdm.gpu_charge_transport_descriptor.v1".to_string();
    let descriptor_revision = 1_u64;
    let source_revision = 1_u64;
    let implementation_version = "fullmag_fdm_gpu_charge_abi_v1".to_string();
    let (charge_boundaries, _) =
        resolve_charge_boundaries(&charge.boundaries, &charge_active_cells, context, false)?;
    let descriptor_payload = serde_json::to_vec(&(
        descriptor_schema.as_str(),
        descriptor_revision,
        source_revision,
        implementation_version.as_str(),
        module_id,
        &charge_active_cells,
        &charge_conductivity_spm,
        &charge_boundaries,
        charge.gauge,
        &charge.solver,
        context.region_mask,
    ))
    .map_err(|error| {
        vec![format!(
            "failed to serialize FDM GPU charge descriptor: {error}"
        )]
    })?;
    let descriptor_sha256 = format!("sha256:{:x}", Sha256::digest(descriptor_payload));

    Ok(ResolvedFdmGpuChargeTransportIR {
        descriptor_schema,
        descriptor_revision,
        source_revision,
        implementation_version,
        validation_state: "source_contract_only".into(),
        descriptor_sha256,
        module_id: module_id.into(),
        requested_execution: RequestedTransportExecutionIR {
            discretization: BackendTarget::Fdm,
            device: ExecutionDevice::Gpu,
            precision: ExecutionPrecision::Double,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
        },
        resolved_discretization: BackendTarget::Fdm,
        resolved_device: ExecutionDevice::Gpu,
        resolved_precision: ExecutionPrecision::Double,
        resolved_execution_mode: fullmag_ir::ExecutionMode::Strict,
        capabilities: vec![
            "transport.charge.ohmic".into(),
            "transport.charge.fdm_gpu_double".into(),
            "transport.coupling.one_way".into(),
        ],
        charge_active_cells,
        charge_conductivity_spm,
        charge_boundaries,
        charge_gauge: charge.gauge,
        charge_solver: charge.solver.clone(),
        region_ids: context.region_mask.to_vec(),
    })
}

fn materialize_structured_current_closure(
    problem: &ProblemIR,
    charge: &fullmag_ir::ChargeTransportDefinitionIR,
    charge_active_cells: &[bool],
    context: &FdmSpinTransportResolutionContext<'_>,
) -> Result<Option<ResolvedFdmStructuredCurrentClosureIR>, Vec<String>> {
    let Some(closure) = charge.structured_current_closure.as_ref() else {
        return Ok(None);
    };
    if problem
        .pbc
        .as_ref()
        .is_some_and(|pbc| pbc.has_any_periodic())
    {
        return Err(vec![
            "structured current closure v1 requires open boundary conditions on every FDM axis"
                .to_string(),
        ]);
    }
    let fullmag_ir::StructuredCurrentClosureIR::ClosedGeometry {
        schema_version,
        closure_id,
        source_cuts,
    } = closure;
    if schema_version != "structured_current_closure.v1" || source_cuts.iter().any(|cut|
        cut.plane.coordinate_frame.as_deref().unwrap_or("world") != "world") {
        return Err(vec!["FDM sourcecut materialization supports only structured_current_closure.v1 world-frame; no v2 fallback".into()]);
    }
    let component_labels =
        connected_component_labels(charge_active_cells, context.grid_cells, &BTreeSet::new());
    let mut resolved = Vec::with_capacity(source_cuts.len());
    let mut cuts_per_component = BTreeMap::<u32, usize>::new();
    let mut all_cut_faces = BTreeSet::new();

    for cut in source_cuts {
        let axis = match cut.plane.axis {
            fullmag_ir::StructuredCutAxisIR::X => 0,
            fullmag_ir::StructuredCutAxisIR::Y => 1,
            fullmag_ir::StructuredCutAxisIR::Z => 2,
        };
        let face_index = resolve_plane_face_index(
            cut.plane.offset_m,
            context.origin_m[axis],
            context.cell_size_m[axis],
            context.grid_cells[axis],
            &cut.source_cut_id,
        )?;
        let region_cells = resolve_region_mask(&cut.region, context, "structured source cut")?;
        let faces = internal_faces(context.grid_cells, axis as u8)
            .into_iter()
            .filter(|face| internal_face_plane_index(*face, context.grid_cells) == face_index)
            .filter(|face| {
                let negative = face.negative_cell as usize;
                let positive = face.positive_cell as usize;
                charge_active_cells[negative]
                    && charge_active_cells[positive]
                    && region_cells[negative]
                    && region_cells[positive]
            })
            .collect::<Vec<_>>();
        if faces.is_empty() {
            return Err(vec![format!(
                "structured source cut '{}' plane ∩ region selects zero internal active charge faces",
                cut.source_cut_id
            )]);
        }
        if structured_face_component_count(&faces, context.grid_cells) != 1 {
            return Err(vec![format!(
                "structured source cut '{}' plane ∩ region contains multiple disconnected cross-sections",
                cut.source_cut_id
            )]);
        }
        let component = component_labels[faces[0].negative_cell as usize];
        if component == u32::MAX
            || faces.iter().any(|face| {
                component_labels[face.negative_cell as usize] != component
                    || component_labels[face.positive_cell as usize] != component
            })
        {
            return Err(vec![format!(
                "structured source cut '{}' does not belong to exactly one active charge component",
                cut.source_cut_id
            )]);
        }
        *cuts_per_component.entry(component).or_default() += 1;
        all_cut_faces.extend(faces.iter().copied());
        let drive = cut.drive.impressed_potential_jump();
        resolved.push(ResolvedFdmStructuredCurrentSourceCutIR {
            source_cut_id: cut.source_cut_id.clone(),
            circuit_id: cut.circuit_id.clone(),
            drive_id: drive.drive_id.clone(),
            region: cut.region.clone(),
            axis: axis as u8,
            plane_face_index: face_index,
            normal_sign: match cut.plane.normal {
                fullmag_ir::StructuredCutNormalIR::PositiveAxis => 1,
                fullmag_ir::StructuredCutNormalIR::NegativeAxis => -1,
            },
            component_label: component,
            potential_jump_v: drive.potential_jump_v,
            faces,
        });
    }
    if let Some((component, count)) = cuts_per_component.iter().find(|(_, count)| **count != 1) {
        return Err(vec![format!(
            "active charge component {component} has {count} structured source cuts; v1 requires exactly one cut per driven component"
        )]);
    }

    let return_labels =
        connected_component_labels(charge_active_cells, context.grid_cells, &all_cut_faces);
    for cut in &resolved {
        if cut.faces.iter().any(|face| {
            let negative = return_labels[face.negative_cell as usize];
            negative == u32::MAX || negative != return_labels[face.positive_cell as usize]
        }) {
            return Err(vec![format!(
                "structured source cut '{}' has no complete connected return path after removing the cut faces",
                cut.source_cut_id
            )]);
        }
    }

    let descriptor_sha256 = sha256_json(closure);
    let active_mask_sha256 = sha256_json(&charge_active_cells);
    let topology_sha256 = sha256_json(&(
        context.grid_cells,
        context.origin_m,
        context.cell_size_m,
        charge_active_cells,
        context.region_mask,
        &resolved,
    ));
    Ok(Some(ResolvedFdmStructuredCurrentClosureIR {
        schema_version: schema_version.clone(),
        closure_id: closure_id.clone(),
        descriptor_sha256,
        grid_shape: context.grid_cells,
        origin_m: context.origin_m,
        cell_size_m: context.cell_size_m,
        active_mask_sha256,
        topology_sha256,
        component_labels,
        source_cuts: resolved,
    }))
}

fn sha256_json(value: &impl serde::Serialize) -> String {
    let bytes = serde_json::to_vec(value).expect("structured current descriptor is serializable");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn resolve_plane_face_index(
    offset_m: f64,
    origin_m: f64,
    spacing_m: f64,
    cell_count: u32,
    source_cut_id: &str,
) -> Result<u32, Vec<String>> {
    let coordinate = (offset_m - origin_m) / spacing_m;
    let rounded = coordinate.round();
    let tolerance = 64.0 * f64::EPSILON * coordinate.abs().max(1.0);
    if !coordinate.is_finite() || (coordinate - rounded).abs() > tolerance {
        return Err(vec![format!(
            "structured source cut '{source_cut_id}' offset_m={offset_m} is not aligned with the resolved FDM grid"
        )]);
    }
    if rounded < 1.0 || rounded >= f64::from(cell_count) {
        return Err(vec![format!(
            "structured source cut '{source_cut_id}' must resolve to an internal FDM face plane"
        )]);
    }
    Ok(rounded as u32)
}

fn internal_face_plane_index(face: StructuredInternalFaceIR, grid: [u32; 3]) -> u32 {
    let [x, y, z] = cell_coordinates(face.positive_cell as usize, grid);
    [x, y, z][face.axis as usize]
}

fn cell_coordinates(cell: usize, grid: [u32; 3]) -> [u32; 3] {
    let nx = grid[0] as usize;
    let ny = grid[1] as usize;
    let x = cell % nx;
    let yz = cell / nx;
    let y = yz % ny;
    let z = yz / ny;
    [x as u32, y as u32, z as u32]
}

fn connected_component_labels(
    active: &[bool],
    grid: [u32; 3],
    removed_faces: &BTreeSet<StructuredInternalFaceIR>,
) -> Vec<u32> {
    let mut labels = vec![u32::MAX; active.len()];
    let mut next_label = 0_u32;
    for seed in 0..active.len() {
        if !active[seed] || labels[seed] != u32::MAX {
            continue;
        }
        labels[seed] = next_label;
        let mut stack = vec![seed];
        while let Some(cell) = stack.pop() {
            for (neighbor, face) in cell_neighbors(cell, grid) {
                if active[neighbor]
                    && labels[neighbor] == u32::MAX
                    && !removed_faces.contains(&face)
                {
                    labels[neighbor] = next_label;
                    stack.push(neighbor);
                }
            }
        }
        next_label += 1;
    }
    labels
}

fn cell_neighbors(cell: usize, grid: [u32; 3]) -> Vec<(usize, StructuredInternalFaceIR)> {
    let coordinates = cell_coordinates(cell, grid);
    let strides = [1_usize, grid[0] as usize, (grid[0] * grid[1]) as usize];
    let mut neighbors = Vec::with_capacity(6);
    for axis in 0..3 {
        if coordinates[axis] > 0 {
            let neighbor = cell - strides[axis];
            neighbors.push((
                neighbor,
                StructuredInternalFaceIR {
                    axis: axis as u8,
                    negative_cell: neighbor as u64,
                    positive_cell: cell as u64,
                },
            ));
        }
        if coordinates[axis] + 1 < grid[axis] {
            let neighbor = cell + strides[axis];
            neighbors.push((
                neighbor,
                StructuredInternalFaceIR {
                    axis: axis as u8,
                    negative_cell: cell as u64,
                    positive_cell: neighbor as u64,
                },
            ));
        }
    }
    neighbors
}

fn structured_face_component_count(faces: &[StructuredInternalFaceIR], grid: [u32; 3]) -> usize {
    let face_set = faces.iter().copied().collect::<BTreeSet<_>>();
    let mut remaining = face_set.clone();
    let mut components = 0;
    while let Some(seed) = remaining.pop_first() {
        components += 1;
        let mut stack = vec![seed];
        while let Some(face) = stack.pop() {
            let coordinates = cell_coordinates(face.negative_cell as usize, grid);
            for transverse_axis in (0..3).filter(|axis| *axis != face.axis as usize) {
                for direction in [-1_i32, 1_i32] {
                    let coordinate = coordinates[transverse_axis] as i32 + direction;
                    if coordinate < 0 || coordinate >= grid[transverse_axis] as i32 {
                        continue;
                    }
                    let mut neighbor_coordinates = coordinates;
                    neighbor_coordinates[transverse_axis] = coordinate as u32;
                    let neighbor_cell = neighbor_coordinates[0] as usize
                        + grid[0] as usize
                            * (neighbor_coordinates[1] as usize
                                + grid[1] as usize * neighbor_coordinates[2] as usize);
                    let neighbor = StructuredInternalFaceIR {
                        axis: face.axis,
                        negative_cell: neighbor_cell as u64,
                        positive_cell: (neighbor_cell
                            + [1_usize, grid[0] as usize, (grid[0] * grid[1]) as usize]
                                [face.axis as usize]) as u64,
                    };
                    if face_set.contains(&neighbor) && remaining.remove(&neighbor) {
                        stack.push(neighbor);
                    }
                }
            }
        }
    }
    components
}

fn reaction_value(value: &ReactionLengthIR) -> Option<f64> {
    match value {
        ReactionLengthIR::Enabled(value) => Some(*value),
        ReactionLengthIR::Disabled(_) => None,
    }
}

fn is_grid_active(context: &FdmSpinTransportResolutionContext<'_>, cell: usize) -> bool {
    context.active_mask.is_none_or(|mask| mask[cell])
}

fn object_is_on_grid(context: &FdmSpinTransportResolutionContext<'_>, object_id: &str) -> bool {
    context
        .object_masks_by_id
        .is_some_and(|masks| masks.contains_key(object_id))
        || context.owner_names.contains(&object_id)
}

fn resolve_region_mask(
    region: &RegionRefIR,
    context: &FdmSpinTransportResolutionContext<'_>,
    label: &str,
) -> Result<Vec<bool>, Vec<String>> {
    if !object_is_on_grid(context, &region.object_id) {
        return Err(vec![format!(
            "{label} object_id '{}' is outside the resolved single-grid FDM object",
            region.object_id
        )]);
    }
    let selected_region_mask = match (region.region_id.as_deref(), context.region_masks_by_ref) {
        (Some(region_id), Some(masks)) => Some(
            masks
                .get(&(region.object_id.clone(), region_id.to_string()))
                .ok_or_else(|| {
                    vec![format!(
                        "{label} region '{}:{}' was not materialized on the FDM transport grid",
                        region.object_id, region_id
                    )]
                })?,
        ),
        _ => None,
    };
    let selected_region_id = match (region.region_id.as_deref(), context.region_masks_by_ref) {
        (Some(region_id), None) => {
            Some(*context.region_index_by_id.get(region_id).ok_or_else(|| {
                vec![format!(
                    "{label} region_id '{}' was not materialized in the FDM region mask",
                    region_id
                )]
            })?)
        }
        _ => None,
    };
    let object_mask = context
        .object_masks_by_id
        .and_then(|masks| masks.get(&region.object_id));
    let mask = context
        .region_mask
        .iter()
        .enumerate()
        .map(|(cell, numeric)| {
            object_mask.map_or_else(
                || is_grid_active(context, cell),
                |mask| mask.get(cell).copied().unwrap_or(false),
            ) && selected_region_mask.is_none_or(|mask| mask[cell])
                && selected_region_id.is_none_or(|id| *numeric == id)
        })
        .collect::<Vec<_>>();
    if !mask.iter().any(|active| *active) {
        return Err(vec![format!("{label} selects no active FDM cells")]);
    }
    Ok(mask)
}

fn union_region_masks(
    regions: &[RegionRefIR],
    context: &FdmSpinTransportResolutionContext<'_>,
    label: &str,
) -> Result<Vec<bool>, Vec<String>> {
    let mut union = vec![false; context.region_mask.len()];
    for region in regions {
        let mask = resolve_region_mask(region, context, label)?;
        for (target, selected) in union.iter_mut().zip(mask) {
            *target |= selected;
        }
    }
    if !union.iter().any(|active| *active) {
        return Err(vec![format!("{label} selects no active FDM cells")]);
    }
    Ok(union)
}

fn assign_scalar_field(
    region: &RegionRefIR,
    value: f64,
    domain: &[bool],
    context: &FdmSpinTransportResolutionContext<'_>,
    field: &mut [f64],
    assigned: &mut [bool],
    label: &str,
) -> Result<(), Vec<String>> {
    let mask = resolve_region_mask(region, context, label)?;
    for cell in 0..field.len() {
        if mask[cell] && domain[cell] {
            if assigned[cell] {
                return Err(vec![format!("{label} assignments overlap at cell {cell}")]);
            }
            assigned[cell] = true;
            field[cell] = value;
        }
    }
    Ok(())
}

fn require_complete_assignment(
    domain: &[bool],
    assigned: &[bool],
    label: &str,
) -> Result<(), Vec<String>> {
    if let Some(cell) = domain
        .iter()
        .zip(assigned)
        .position(|(active, assigned)| *active && !*assigned)
    {
        return Err(vec![format!(
            "{label} is missing for active domain cell {cell}"
        )]);
    }
    Ok(())
}

fn structured_boundary_face(
    surface: &fullmag_ir::SurfaceRefIR,
) -> Result<StructuredBoundaryFaceIR, Vec<String>> {
    let expected = match surface.surface_id.as_str() {
        "x_min" | "x-" => (StructuredBoundaryFaceIR::XMin, [-1.0, 0.0, 0.0]),
        "x_max" | "x+" => (StructuredBoundaryFaceIR::XMax, [1.0, 0.0, 0.0]),
        "y_min" | "y-" => (StructuredBoundaryFaceIR::YMin, [0.0, -1.0, 0.0]),
        "y_max" | "y+" => (StructuredBoundaryFaceIR::YMax, [0.0, 1.0, 0.0]),
        "z_min" | "z-" => (StructuredBoundaryFaceIR::ZMin, [0.0, 0.0, -1.0]),
        "z_max" | "z+" => (StructuredBoundaryFaceIR::ZMax, [0.0, 0.0, 1.0]),
        other => {
            return Err(vec![format!(
                "structured FDM surface_id '{other}' is unsupported; use x_min/x_max/y_min/y_max/z_min/z_max"
            )]);
        }
    };
    if surface
        .orientation
        .iter()
        .zip(expected.1)
        .any(|(actual, expected)| (*actual - expected).abs() > 1.0e-10)
    {
        return Err(vec![format!(
            "surface '{}:{}' orientation disagrees with its canonical outward normal",
            surface.object_id, surface.surface_id
        )]);
    }
    Ok(expected.0)
}

#[derive(Clone)]
struct ExternalBoundaryCell {
    axis: u8,
    face_index: u64,
    adjacent_cell: usize,
    outward_normal_sign: i8,
    area_m2: f64,
}

fn external_boundary_cells(
    face: StructuredBoundaryFaceIR,
    grid_cells: [u32; 3],
    cell_size_m: [f64; 3],
) -> Result<Vec<ExternalBoundaryCell>, Vec<String>> {
    let [nx, ny, nz] = grid_cells.map(|value| value as usize);
    let cell_count = nx
        .checked_mul(ny)
        .and_then(|value| value.checked_mul(nz))
        .ok_or_else(|| vec!["structured FDM boundary cell count overflows usize".into()])?;
    if cell_count == 0
        || cell_size_m
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(vec![
            "structured FDM boundary grid or cell-size contract is invalid".into(),
        ]);
    }
    let cell_index = |x: usize, y: usize, z: usize| x + nx * (y + ny * z);
    let (axis, outward_normal_sign, area_m2) = match face {
        StructuredBoundaryFaceIR::XMin | StructuredBoundaryFaceIR::XMax => (
            0,
            if face == StructuredBoundaryFaceIR::XMin {
                -1
            } else {
                1
            },
            cell_size_m[1] * cell_size_m[2],
        ),
        StructuredBoundaryFaceIR::YMin | StructuredBoundaryFaceIR::YMax => (
            1,
            if face == StructuredBoundaryFaceIR::YMin {
                -1
            } else {
                1
            },
            cell_size_m[0] * cell_size_m[2],
        ),
        StructuredBoundaryFaceIR::ZMin | StructuredBoundaryFaceIR::ZMax => (
            2,
            if face == StructuredBoundaryFaceIR::ZMin {
                -1
            } else {
                1
            },
            cell_size_m[0] * cell_size_m[1],
        ),
    };
    let mut cells = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let selected = match face {
                    StructuredBoundaryFaceIR::XMin => x == 0,
                    StructuredBoundaryFaceIR::XMax => x + 1 == nx,
                    StructuredBoundaryFaceIR::YMin => y == 0,
                    StructuredBoundaryFaceIR::YMax => y + 1 == ny,
                    StructuredBoundaryFaceIR::ZMin => z == 0,
                    StructuredBoundaryFaceIR::ZMax => z + 1 == nz,
                };
                if !selected {
                    continue;
                }
                let face_index = match face {
                    StructuredBoundaryFaceIR::XMin => (nx + 1) * (y + ny * z),
                    StructuredBoundaryFaceIR::XMax => nx + (nx + 1) * (y + ny * z),
                    StructuredBoundaryFaceIR::YMin => x + nx * ((ny + 1) * z),
                    StructuredBoundaryFaceIR::YMax => x + nx * (ny + (ny + 1) * z),
                    StructuredBoundaryFaceIR::ZMin => x + nx * y,
                    StructuredBoundaryFaceIR::ZMax => x + nx * (y + ny * nz),
                };
                cells.push(ExternalBoundaryCell {
                    axis,
                    face_index: face_index as u64,
                    adjacent_cell: cell_index(x, y, z),
                    outward_normal_sign,
                    area_m2,
                });
            }
        }
    }
    Ok(cells)
}

fn owned_active_boundary_cells(
    context: &FdmSpinTransportResolutionContext<'_>,
    object_id: &str,
    active_cells: &[bool],
    face: StructuredBoundaryFaceIR,
) -> Result<Vec<ExternalBoundaryCell>, Vec<String>> {
    if active_cells.len() != context.region_mask.len() {
        return Err(vec![
            "structured FDM boundary active mask does not match the resolved grid".into(),
        ]);
    }
    let object_mask = context
        .object_masks_by_id
        .and_then(|masks| masks.get(object_id));
    if object_mask.is_some_and(|mask| mask.len() != active_cells.len()) {
        return Err(vec![format!(
            "structured FDM object mask '{}' does not match the resolved grid",
            object_id
        )]);
    }
    Ok(
        external_boundary_cells(face, context.grid_cells, context.cell_size_m)?
            .into_iter()
            .filter(|cell| {
                active_cells[cell.adjacent_cell]
                    && object_mask.is_none_or(|mask| mask[cell.adjacent_cell])
            })
            .collect(),
    )
}

#[derive(Clone)]
struct ChargeSurfaceClaim {
    source_id: String,
    condition: ResolvedChargeBoundaryConditionIR,
    cells: Vec<ExternalBoundaryCell>,
}

fn charge_condition_is_neutral(condition: &ResolvedChargeBoundaryConditionIR) -> bool {
    match condition {
        ResolvedChargeBoundaryConditionIR::Voltage { potential_v } => *potential_v == 0.0,
        ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
            current_density_apm2,
        } => *current_density_apm2 == 0.0,
        ResolvedChargeBoundaryConditionIR::Insulating => true,
    }
}

fn resolve_charge_boundaries(
    boundaries: &[ChargeBoundaryIR],
    charge_active_cells: &[bool],
    context: &FdmSpinTransportResolutionContext<'_>,
    allow_partial_current_faces: bool,
) -> Result<
    (
        Vec<ResolvedChargeBoundaryFaceIR>,
        Vec<ResolvedSpecifiedCurrentFaceIR>,
    ),
    Vec<String>,
> {
    let mut claims = BTreeMap::<StructuredBoundaryFaceIR, Vec<ChargeSurfaceClaim>>::new();
    let mut exact_surfaces = BTreeMap::<(String, StructuredBoundaryFaceIR), String>::new();
    for boundary in boundaries {
        let condition = match boundary {
            ChargeBoundaryIR::EquipotentialCurrentTerminal { .. } => {
                return Err(vec![
                    "equipotential current terminals require a dedicated FEM antenna solve".into(),
                ]);
            }
            ChargeBoundaryIR::VoltageElectrode { potential_v, .. } => {
                ResolvedChargeBoundaryConditionIR::Voltage {
                    potential_v: *potential_v,
                }
            }
            ChargeBoundaryIR::NormalCurrentElectrode {
                outward_current_density_apm2,
                ..
            } => ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                current_density_apm2: *outward_current_density_apm2,
            },
            ChargeBoundaryIR::Insulating { .. } => ResolvedChargeBoundaryConditionIR::Insulating,
        };
        for surface in boundary.surfaces() {
            if !object_is_on_grid(context, &surface.object_id) {
                return Err(vec![format!(
                    "charge boundary '{}' references object '{}' outside the FDM transport grid",
                    boundary.id(),
                    surface.object_id
                )]);
            }
            let face = structured_boundary_face(surface)?;
            let exact_key = (surface.object_id.clone(), face);
            if let Some(existing) = exact_surfaces.get(&exact_key) {
                if existing == boundary.id() {
                    continue;
                }
                return Err(vec![format!(
                    "charge boundary surface '{}:{face:?}' is assigned by both '{}' and '{}'",
                    surface.object_id,
                    existing,
                    boundary.id()
                )]);
            }
            let cells = owned_active_boundary_cells(
                context,
                &surface.object_id,
                charge_active_cells,
                face,
            )?;
            if cells.is_empty() {
                if charge_condition_is_neutral(&condition) {
                    continue;
                }
                return Err(vec![format!(
                    "charge boundary '{}' resolves to no active owned FDM face cells for '{}:{:?}'",
                    boundary.id(),
                    surface.object_id,
                    face
                )]);
            }
            exact_surfaces.insert(exact_key, boundary.id().to_string());
            claims.entry(face).or_default().push(ChargeSurfaceClaim {
                source_id: boundary.id().to_string(),
                condition: condition.clone(),
                cells,
            });
        }
    }
    let mut resolved = Vec::with_capacity(6);
    let mut specified = Vec::new();
    for face in all_boundary_faces() {
        let external = external_boundary_cells(face, context.grid_cells, context.cell_size_m)?;
        let active = external
            .iter()
            .filter(|cell| charge_active_cells[cell.adjacent_cell])
            .collect::<Vec<_>>();
        if active.is_empty() {
            resolved.push(ResolvedChargeBoundaryFaceIR {
                source_id: "default:insulating".to_string(),
                face,
                condition: ResolvedChargeBoundaryConditionIR::Insulating,
            });
            continue;
        }
        let face_claims = claims.get(&face).map(Vec::as_slice).unwrap_or_default();
        let mut assigned = BTreeMap::<usize, usize>::new();
        for (claim_index, claim) in face_claims.iter().enumerate() {
            for cell in &claim.cells {
                if assigned.insert(cell.adjacent_cell, claim_index).is_some() {
                    return Err(vec![format!(
                        "charge boundary face {face:?} has overlapping object-owned cell assignments"
                    )]);
                }
            }
        }
        let Some(first_claim) = face_claims.first() else {
            return Err(vec![format!(
                "complete structured FDM charge contract does not assign {face:?}"
            )]);
        };
        let uniform = face_claims
            .iter()
            .all(|claim| claim.condition == first_claim.condition);
        let current_or_insulating = face_claims.iter().all(|claim| {
            matches!(
                claim.condition,
                ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity { .. }
                    | ResolvedChargeBoundaryConditionIR::Insulating
            )
        });
        let has_unassigned_active_cells = active
            .iter()
            .any(|cell| !assigned.contains_key(&cell.adjacent_cell));
        if has_unassigned_active_cells && !(allow_partial_current_faces && current_or_insulating) {
            return Err(vec![format!(
                "charge boundary '{}' is partially owned on structured face {face:?}, but this FDM realization cannot express the unassigned per-cell boundary condition",
                first_claim.source_id
            )]);
        }
        if !uniform && !(allow_partial_current_faces && current_or_insulating) {
            let source_id = face_claims
                .iter()
                .find(|claim| {
                    !matches!(
                        claim.condition,
                        ResolvedChargeBoundaryConditionIR::Insulating
                            | ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                                current_density_apm2: 0.0
                            }
                    )
                })
                .unwrap_or(first_claim)
                .source_id
                .as_str();
            return Err(vec![format!(
                "charge boundary '{}' is partially owned on structured face {face:?}, but this FDM realization cannot express per-cell voltage/current boundary kinds",
                source_id
            )]);
        }
        for claim in face_claims {
            let ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                current_density_apm2,
            } = claim.condition
            else {
                continue;
            };
            for cell in &claim.cells {
                specified.push(ResolvedSpecifiedCurrentFaceIR {
                    source_id: claim.source_id.clone(),
                    axis: cell.axis,
                    face_index: cell.face_index,
                    adjacent_cell: cell.adjacent_cell as u64,
                    outward_normal_sign: cell.outward_normal_sign,
                    area_m2: cell.area_m2,
                    outward_current_density_apm2: current_density_apm2,
                });
            }
        }
        resolved.push(ResolvedChargeBoundaryFaceIR {
            source_id: first_claim.source_id.clone(),
            face,
            condition: if uniform {
                first_claim.condition.clone()
            } else {
                ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                    current_density_apm2: 0.0,
                }
            },
        });
    }
    Ok((resolved, specified))
}

#[cfg(test)]
fn resolve_specified_current_faces(
    boundaries: &[ResolvedChargeBoundaryFaceIR],
    charge_active_cells: &[bool],
    grid_cells: [u32; 3],
    cell_size_m: [f64; 3],
) -> Result<Vec<ResolvedSpecifiedCurrentFaceIR>, Vec<String>> {
    let [nx, ny, nz] = grid_cells.map(|value| value as usize);
    let cell_count = nx
        .checked_mul(ny)
        .and_then(|value| value.checked_mul(nz))
        .ok_or_else(|| vec!["structured FDM current boundary cell count overflows usize".into()])?;
    if cell_count != charge_active_cells.len()
        || cell_size_m
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(vec![
            "structured FDM current boundary grid or cell-size contract is invalid".into(),
        ]);
    }
    let cell_index = |x: usize, y: usize, z: usize| x + nx * (y + ny * z);
    let mut resolved = Vec::new();
    for boundary in boundaries {
        let ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
            current_density_apm2,
        } = boundary.condition
        else {
            continue;
        };
        let before = resolved.len();
        let (axis, normal_sign, area_m2) = match boundary.face {
            StructuredBoundaryFaceIR::XMin | StructuredBoundaryFaceIR::XMax => (
                0_u8,
                if boundary.face == StructuredBoundaryFaceIR::XMin {
                    -1
                } else {
                    1
                },
                cell_size_m[1] * cell_size_m[2],
            ),
            StructuredBoundaryFaceIR::YMin | StructuredBoundaryFaceIR::YMax => (
                1_u8,
                if boundary.face == StructuredBoundaryFaceIR::YMin {
                    -1
                } else {
                    1
                },
                cell_size_m[0] * cell_size_m[2],
            ),
            StructuredBoundaryFaceIR::ZMin | StructuredBoundaryFaceIR::ZMax => (
                2_u8,
                if boundary.face == StructuredBoundaryFaceIR::ZMin {
                    -1
                } else {
                    1
                },
                cell_size_m[0] * cell_size_m[1],
            ),
        };
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let selected = match boundary.face {
                        StructuredBoundaryFaceIR::XMin => x == 0,
                        StructuredBoundaryFaceIR::XMax => x + 1 == nx,
                        StructuredBoundaryFaceIR::YMin => y == 0,
                        StructuredBoundaryFaceIR::YMax => y + 1 == ny,
                        StructuredBoundaryFaceIR::ZMin => z == 0,
                        StructuredBoundaryFaceIR::ZMax => z + 1 == nz,
                    };
                    if !selected {
                        continue;
                    }
                    let adjacent_cell = cell_index(x, y, z);
                    let face_index = match boundary.face {
                        StructuredBoundaryFaceIR::XMin => (nx + 1) * (y + ny * z),
                        StructuredBoundaryFaceIR::XMax => nx + (nx + 1) * (y + ny * z),
                        StructuredBoundaryFaceIR::YMin => x + nx * ((ny + 1) * z),
                        StructuredBoundaryFaceIR::YMax => x + nx * (ny + (ny + 1) * z),
                        StructuredBoundaryFaceIR::ZMin => x + nx * y,
                        StructuredBoundaryFaceIR::ZMax => x + nx * (y + ny * nz),
                    };
                    if !charge_active_cells[adjacent_cell] {
                        if current_density_apm2 == 0.0 {
                            continue;
                        }
                        return Err(vec![format!(
                            "charge boundary '{}' selects external face index {} whose adjacent cell {} is inactive",
                            boundary.source_id, face_index, adjacent_cell
                        )]);
                    }
                    resolved.push(ResolvedSpecifiedCurrentFaceIR {
                        source_id: boundary.source_id.clone(),
                        axis,
                        face_index: face_index as u64,
                        adjacent_cell: adjacent_cell as u64,
                        outward_normal_sign: normal_sign,
                        area_m2,
                        outward_current_density_apm2: current_density_apm2,
                    });
                }
            }
        }
        if resolved.len() == before {
            return Err(vec![format!(
                "charge boundary '{}' resolves to no active external FDM faces",
                boundary.source_id
            )]);
        }
    }
    Ok(resolved)
}

#[derive(Clone)]
struct SpinSurfaceClaim {
    source_id: String,
    condition: ResolvedSpinBoundaryConditionIR,
    cells: Vec<ExternalBoundaryCell>,
}

fn spin_condition_is_neutral(condition: &ResolvedSpinBoundaryConditionIR) -> bool {
    match condition {
        ResolvedSpinBoundaryConditionIR::SpinInsulating => true,
        ResolvedSpinBoundaryConditionIR::SpecifiedPotential { value_v } => *value_v == [0.0; 3],
        ResolvedSpinBoundaryConditionIR::SpecifiedOutwardFlux { value_apm2 } => {
            *value_apm2 == [0.0; 3]
        }
        ResolvedSpinBoundaryConditionIR::SpinSink
        | ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient
        | ResolvedSpinBoundaryConditionIR::PeriodicSpin => false,
    }
}

/// Source id of a SpinInsulating face inserted by the planner rather than
/// authored. Provenance derives `inserted_default_boundaries` from it.
const DEFAULT_SPIN_INSULATING_SOURCE_ID: &str = "default:spin_insulating";

fn resolve_spin_boundaries(
    boundaries: &[SpinBoundaryIR],
    default_external_boundary: &str,
    spin_active_cells: &[bool],
    context: &FdmSpinTransportResolutionContext<'_>,
) -> Result<Vec<ResolvedSpinBoundaryFaceIR>, Vec<String>> {
    let mut claims = BTreeMap::<StructuredBoundaryFaceIR, Vec<SpinSurfaceClaim>>::new();
    let mut exact_surfaces = BTreeMap::<(String, StructuredBoundaryFaceIR), String>::new();
    for boundary in boundaries {
        let (id, surfaces, condition): (&str, Vec<_>, _) = match boundary {
            SpinBoundaryIR::SpinInsulating { id, surfaces } => (
                id,
                surfaces.iter().collect(),
                ResolvedSpinBoundaryConditionIR::SpinInsulating,
            ),
            SpinBoundaryIR::HomogeneousSpinPotentialGradient { id, surfaces } => (
                id,
                surfaces.iter().collect(),
                ResolvedSpinBoundaryConditionIR::HomogeneousSpinPotentialGradient,
            ),
            SpinBoundaryIR::SpinSink { id, surfaces } => (
                id,
                surfaces.iter().collect(),
                ResolvedSpinBoundaryConditionIR::SpinSink,
            ),
            SpinBoundaryIR::SpecifiedSpinPotential {
                id,
                surfaces,
                spin_potential_v,
            } => (
                id,
                surfaces.iter().collect(),
                ResolvedSpinBoundaryConditionIR::SpecifiedPotential {
                    value_v: *spin_potential_v,
                },
            ),
            SpinBoundaryIR::SpecifiedSpinFlux {
                id,
                surfaces,
                normal_spin_flux_apm2,
            } => (
                id,
                surfaces.iter().collect(),
                ResolvedSpinBoundaryConditionIR::SpecifiedOutwardFlux {
                    value_apm2: *normal_spin_flux_apm2,
                },
            ),
            SpinBoundaryIR::PeriodicSpin {
                id,
                minus_surface,
                plus_surface,
                ..
            } => (
                id,
                vec![minus_surface, plus_surface],
                ResolvedSpinBoundaryConditionIR::PeriodicSpin,
            ),
        };
        for surface in surfaces {
            if !object_is_on_grid(context, &surface.object_id) {
                return Err(vec![format!(
                    "spin boundary '{id}' references object '{}' outside the FDM grid",
                    surface.object_id
                )]);
            }
            let face = structured_boundary_face(surface)?;
            let exact_key = (surface.object_id.clone(), face);
            if let Some(existing) = exact_surfaces.get(&exact_key) {
                if existing == id {
                    continue;
                }
                return Err(vec![format!(
                    "spin boundary surface '{}:{face:?}' is assigned by both '{}' and '{}'",
                    surface.object_id, existing, id
                )]);
            }
            let cells =
                owned_active_boundary_cells(context, &surface.object_id, spin_active_cells, face)?;
            if cells.is_empty() {
                if spin_condition_is_neutral(&condition) {
                    continue;
                }
                return Err(vec![format!(
                    "spin boundary '{}' resolves to no active owned FDM face cells for '{}:{:?}'",
                    id, surface.object_id, face
                )]);
            }
            exact_surfaces.insert(exact_key, id.to_string());
            claims.entry(face).or_default().push(SpinSurfaceClaim {
                source_id: id.to_string(),
                condition: condition.clone(),
                cells,
            });
        }
    }

    if claims.is_empty() {
        if default_external_boundary != "spin_insulating" {
            return Err(vec![format!(
                "no authored spin boundary claims an active external FDM face and default_external_boundary='{default_external_boundary}' forbids inserting SpinInsulating; fallback=none"
            )]);
        }
        return Ok(all_boundary_faces()
            .into_iter()
            .map(|face| ResolvedSpinBoundaryFaceIR {
                source_id: DEFAULT_SPIN_INSULATING_SOURCE_ID.to_string(),
                face,
                condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
            })
            .collect());
    }

    let mut resolved = Vec::with_capacity(6);
    for face in all_boundary_faces() {
        let external = external_boundary_cells(face, context.grid_cells, context.cell_size_m)?;
        let active = external
            .iter()
            .filter(|cell| spin_active_cells[cell.adjacent_cell])
            .collect::<Vec<_>>();
        if active.is_empty() {
            resolved.push(ResolvedSpinBoundaryFaceIR {
                source_id: DEFAULT_SPIN_INSULATING_SOURCE_ID.to_string(),
                face,
                condition: ResolvedSpinBoundaryConditionIR::SpinInsulating,
            });
            continue;
        }
        let face_claims = claims.get(&face).map(Vec::as_slice).unwrap_or_default();
        let mut assigned = BTreeMap::<usize, usize>::new();
        for (claim_index, claim) in face_claims.iter().enumerate() {
            for cell in &claim.cells {
                if assigned.insert(cell.adjacent_cell, claim_index).is_some() {
                    return Err(vec![format!(
                        "spin boundary face {face:?} has overlapping object-owned cell assignments"
                    )]);
                }
            }
        }
        if active
            .iter()
            .any(|cell| !assigned.contains_key(&cell.adjacent_cell))
        {
            return Err(vec![format!(
                "when any spin boundary is authored, structured FDM requires every active owned cell on {face:?} to be assigned explicitly"
            )]);
        }
        let Some(first_claim) = face_claims.first() else {
            return Err(vec![format!(
                "when any spin boundary is authored, structured FDM requires {face:?} to be assigned explicitly"
            )]);
        };
        if face_claims
            .iter()
            .any(|claim| claim.condition != first_claim.condition)
        {
            let source_id = face_claims
                .iter()
                .find(|claim| !spin_condition_is_neutral(&claim.condition))
                .unwrap_or(first_claim)
                .source_id
                .as_str();
            return Err(vec![format!(
                "spin boundary '{}' is partially owned on structured face {face:?}, but the FDM ABI cannot express per-cell spin boundary conditions",
                source_id
            )]);
        }
        resolved.push(ResolvedSpinBoundaryFaceIR {
            source_id: first_claim.source_id.clone(),
            face,
            condition: first_claim.condition.clone(),
        });
    }
    Ok(resolved)
}

fn all_boundary_faces() -> [StructuredBoundaryFaceIR; 6] {
    [
        StructuredBoundaryFaceIR::XMin,
        StructuredBoundaryFaceIR::XMax,
        StructuredBoundaryFaceIR::YMin,
        StructuredBoundaryFaceIR::YMax,
        StructuredBoundaryFaceIR::ZMin,
        StructuredBoundaryFaceIR::ZMax,
    ]
}

fn resolve_interfaces(
    module: &fullmag_ir::SpinTransportModuleIR,
    context: &FdmSpinTransportResolutionContext<'_>,
) -> Result<Vec<ResolvedSpinInterfaceFaceIR>, Vec<String>> {
    let mut resolved = Vec::new();
    let mut claimed = BTreeSet::new();
    for interface in &module.interfaces {
        let (id, from_ref, to_ref, normal, law) = match interface {
            SpinInterfaceIR::Transparent {
                id,
                side_a,
                side_b,
                normal_a_to_b,
            } => (
                id,
                side_a,
                side_b,
                *normal_a_to_b,
                ResolvedSpinInterfaceLawIR::Transparent,
            ),
            SpinInterfaceIR::MixingConductance {
                id,
                normal_to_ferromagnet,
                normal_side,
                ferromagnet_side,
                g_up_spm2,
                g_down_spm2,
                g_r_spm2,
                g_i_spm2,
                g_sml_spm2,
                spin_memory_loss,
                formula_version,
                ..
            } => (
                id,
                normal_side,
                ferromagnet_side,
                *normal_to_ferromagnet,
                ResolvedSpinInterfaceLawIR::MixingConductance {
                    g_up_spm2: *g_up_spm2,
                    g_down_spm2: *g_down_spm2,
                    g_r_spm2: *g_r_spm2,
                    g_i_spm2: *g_i_spm2,
                    g_sml_spm2: *g_sml_spm2,
                    spin_memory_loss: spin_memory_loss.as_ref().map(|reservoir| {
                        fullmag_ir::SpinMemoryLossReservoirIR {
                            g_n_spm2: reservoir.g_n_spm2,
                            g_f_spm2: reservoir.g_f_spm2,
                            g_lattice_spm2: reservoir.g_lattice_spm2,
                            formula_version: reservoir.formula_version.clone(),
                        }
                    }),
                    formula_version: formula_version.clone(),
                },
            ),
        };
        let from_mask = resolve_region_mask(from_ref, context, "spin interface from-side")?;
        let to_mask = resolve_region_mask(to_ref, context, "spin interface to-side")?;
        let (axis, sign) = axis_and_sign(normal)?;
        for face in internal_faces(context.grid_cells, axis) {
            let negative = face.negative_cell as usize;
            let positive = face.positive_cell as usize;
            let (from_cell, to_cell) = if sign > 0 && from_mask[negative] && to_mask[positive] {
                (negative, positive)
            } else if sign < 0 && from_mask[positive] && to_mask[negative] {
                (positive, negative)
            } else {
                continue;
            };
            if !claimed.insert(face) {
                return Err(vec![format!(
                    "spin interface face {face:?} is claimed more than once"
                )]);
            }
            resolved.push(ResolvedSpinInterfaceFaceIR {
                source_id: id.clone(),
                face,
                from_cell: from_cell as u64,
                to_cell: to_cell as u64,
                law: law.clone(),
            });
        }
        if !resolved.iter().any(|entry| entry.source_id == *id) {
            return Err(vec![format!(
                "spin interface '{id}' did not resolve to any structured face"
            )]);
        }
    }
    Ok(resolved)
}

fn axis_and_sign(normal: [f64; 3]) -> Result<(u8, i8), Vec<String>> {
    for axis in 0..3 {
        if (normal[axis].abs() - 1.0).abs() <= 1.0e-10
            && (0..3)
                .filter(|other| *other != axis)
                .all(|other| normal[other].abs() <= 1.0e-10)
        {
            return Ok((axis as u8, if normal[axis] > 0.0 { 1 } else { -1 }));
        }
    }
    Err(vec![
        "structured FDM spin interfaces require an axis-aligned unit normal".to_string(),
    ])
}

fn internal_faces(grid: [u32; 3], axis: u8) -> Vec<StructuredInternalFaceIR> {
    let [nx, ny, nz] = grid.map(|value| value as usize);
    let index = |x: usize, y: usize, z: usize| x + nx * (y + ny * z);
    let mut faces = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let neighbor = match axis {
                    0 if x + 1 < nx => Some((x + 1, y, z)),
                    1 if y + 1 < ny => Some((x, y + 1, z)),
                    2 if z + 1 < nz => Some((x, y, z + 1)),
                    _ => None,
                };
                if let Some((px, py, pz)) = neighbor {
                    faces.push(StructuredInternalFaceIR {
                        axis,
                        negative_cell: index(x, y, z) as u64,
                        positive_cell: index(px, py, pz) as u64,
                    });
                }
            }
        }
    }
    faces
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use fullmag_ir::*;

    fn problem(device: ExecutionDevice) -> ProblemIR {
        let mut problem = ProblemIR::bootstrap_example();
        let region = RegionRefIR {
            object_id: "strip".into(),
            region_id: None,
        };
        let charge_surfaces = [
            ("x_min", [-1.0, 0.0, 0.0]),
            ("x_max", [1.0, 0.0, 0.0]),
            ("y_min", [0.0, -1.0, 0.0]),
            ("y_max", [0.0, 1.0, 0.0]),
            ("z_min", [0.0, 0.0, -1.0]),
            ("z_max", [0.0, 0.0, 1.0]),
        ];
        problem.current_modules = vec![CurrentModuleIR::CurrentTransport {
            name: "charge".into(),
            model: CurrentTransportModelIR::OhmicPoisson,
            current_density: None,
            solve_region: Some("strip".into()),
            conductivity_s_per_m: Some(4.0e6),
            coupling: TransportCouplingIR::OneWay,
            time_envelope: None,
            definition: Some(ChargeTransportDefinitionIR {
                domain: vec![region.clone()],
                materials: vec![ChargeTransportMaterialAssignmentIR {
                    region: region.clone(),
                    material: ChargeTransportMaterialIR {
                        sigma_spm: 4.0e6,
                        sigma_parallel_spm: None,
                        sigma_perpendicular_spm: None,
                        sigma_ahe_spm: None,
                    },
                }],
                boundaries: charge_surfaces
                    .into_iter()
                    .map(|(surface_id, orientation)| {
                        if surface_id == "x_min" || surface_id == "x_max" {
                            ChargeBoundaryIR::VoltageElectrode {
                                id: surface_id.into(),
                                surfaces: vec![SurfaceRefIR {
                                    object_id: "strip".into(),
                                    surface_id: surface_id.into(),
                                    orientation,
                                }],
                                potential_v: if surface_id == "x_max" { 0.1 } else { 0.0 },
                            }
                        } else {
                            ChargeBoundaryIR::Insulating {
                                id: surface_id.into(),
                                surfaces: vec![SurfaceRefIR {
                                    object_id: "strip".into(),
                                    surface_id: surface_id.into(),
                                    orientation,
                                }],
                            }
                        }
                    })
                    .collect(),
                gauge: ChargePotentialGaugeIR::DirichletReference,
                solver: ChargeSolverPolicyIR {
                    engine: "cg".into(),
                    linear: LinearTransportSolverPolicyIR {
                        relative_tolerance: 1.0e-10,
                        absolute_tolerance: 0.0,
                        max_iterations: 1000,
                    },
                    physical_residual_version: "charge_balance_integrated_l2.v1".into(),
                    operator_version: "fv_charge_harmonic_v1".into(),
                },
                conservative_current_view: None,
                conservative_current_source: None,
                external_lead_preparation: None,
                structured_current_closure: None,
            }),
        }];
        problem.spin_transport_modules = vec![SpinTransportModuleIR {
            schema_version: "spin_transport.v1".into(),
            id: "spin".into(),
            current_source_id: "charge".into(),
            mode: SpinTransportModeIR::Steady,
            domain: vec![RegionRefIR {
                object_id: "strip".into(),
                region_id: None,
            }],
            materials: vec![SpinTransportMaterialAssignmentIR {
                region: RegionRefIR {
                    object_id: "strip".into(),
                    region_id: None,
                },
                material: SpinTransportMaterialIR {
                    sigma_s_spm: 5.0e6,
                    polarization_p: 0.4,
                    theta_sh: 0.1,
                    lambda_sf_m: 5.0e-9,
                    lambda_j_m: ReactionLengthIR::Enabled(1.0e-9),
                    lambda_phi_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                    spin_capacitance_as_per_v_m3: None,
                    capacitance_formula_version: None,
                    density_of_states_per_spin_j_inv_m3: None,
                },
            }],
            interfaces: vec![],
            boundaries: vec![],
            solver: SpinSolverPolicyIR {
                engine: "auto".into(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-8,
                    absolute_tolerance: 0.0,
                    max_iterations: 500,
                },
                physical_residual_version: "transport_balance_integrated_l2.v1".into(),
                operator_version: "fv_spin_upwind_v1".into(),
                default_external_boundary: "spin_insulating".into(),
                reciprocal_nonlinear: None,
            },
            requested_execution: RequestedTransportExecutionIR {
                discretization: BackendTarget::Fdm,
                device,
                precision: ExecutionPrecision::Double,
                execution_mode: ExecutionMode::Strict,
            },
            constitutive_version: "transport_constitutive.one_way.fullmag.v1".into(),
        }];
        problem.spin_torque_modules = vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            schema_version: "drift_diffusion_spin_torque.v1".into(),
            id: "transport_torque".into(),
            solve_id: "spin".into(),
            target: region,
            formula_version: "transport_torque_angular_momentum.fullmag.v1".into(),
        }];
        problem
    }

    #[test]
    fn slonczewski_time_expression_rejects_coupled_spin_transport() {
        let mut problem = problem(ExecutionDevice::Cpu);
        problem.validation_profile.execution_mode = ExecutionMode::Extended;
        let StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg { integrator, .. },
            ..
        } = &mut problem.study
        else {
            panic!("fixture uses time evolution");
        };
        *integrator = "rk45".into();
        let CurrentModuleIR::CurrentTransport {
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!("fixture uses a complete charge transport");
        };
        *solve_region = None;
        *conductivity_s_per_m = None;
        problem.spin_transport_modules[0].requested_execution.execution_mode =
            ExecutionMode::Extended;
        // This test is about the explicit J(t) + transport incompatibility;
        // remove magnetic spin sinks so the Slonczewski module does not also
        // need a DriftDiffusionSpinTorque consumer to satisfy an unrelated
        // transport invariant.
        problem.spin_transport_modules[0].materials[0].material.lambda_j_m =
            ReactionLengthIR::Disabled(DisabledReactionIR::Disabled);
        crate::plan(&problem)
            .expect("the complete coupled transport fixture is valid without a J(t) torque");

        problem.spin_torque_modules = vec![SpinTorqueModuleIR::Slonczewski {
            schema_version: Some("slonczewski_torque.v1".into()),
            id: Some("cpp-time-drive".into()),
            target: Some(RegionRefIR {
                object_id: "strip".into(),
                region_id: None,
            }),
            formula_version: "slonczewski.fullmag.v2".into(),
            current_density: Some([0.0, 0.0, 1.0e10]),
            current_source: None,
            degree: 0.3,
            spin_polarization: [0.0, 1.0, 0.0],
            stack_normal: Some([0.0, 0.0, 1.0]),
            lambda_asymmetry: 1.0,
            epsilon_prime: 0.0,
            free_layer_thickness_m: Some(1.0e-9),
            fixed_layer_position: None,
            realization: Some(SlonczewskiRealizationIR::ThinLayerHomogenized {
                realization_version: "slonczewski_thin_layer_homogenized.v1".into(),
            }),
            time_expression: Some(TimeExpressionIR {
                source: "1".into(),
                constants: Default::default(),
                event_times_s: Vec::new(),
            }),
        }];

        let error = crate::plan(&problem)
            .expect_err("time-dependent Slonczewski torque cannot share the coupled transport lane");
        assert!(error.reasons.iter().any(|reason| {
            reason.contains("time_expression") && reason.contains("coupled spin/charge transport")
        }), "unexpected planner diagnostics: {:?}", error.reasons);
    }

    #[test]
    fn adaptive_cuda_fdm_spin_transport_fails_in_planner_before_runtime() {
        let mut problem = problem(ExecutionDevice::Gpu);
        let CurrentModuleIR::CurrentTransport {
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!("fixture uses current transport")
        };
        *solve_region = None;
        *conductivity_s_per_m = None;
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "cuda", "device_index": 0}),
        );
        let dynamics = match &mut problem.study {
            StudyIR::TimeEvolution { dynamics, .. }
            | StudyIR::Eigenmodes { dynamics, .. }
            | StudyIR::FrequencyResponse { dynamics, .. } => dynamics,
            StudyIR::Relaxation {
                dynamics: Some(dynamics),
                ..
            } => dynamics,
            _ => unreachable!("fixture uses LLG dynamics"),
        };
        *dynamics.integrator_mut() = "rk45".into();
        *dynamics.fixed_timestep_mut() = None;
        *dynamics.adaptive_timestep_mut() = Some(AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-6,
            rtol: 1.0e-4,
            dt_initial: Some(1.0e-15),
            dt_min: 1.0e-18,
            dt_max: Some(1.0e-12),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        });

        let error = crate::plan(&problem)
            .expect_err("adaptive CUDA spin transport must fail before runtime");
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| { reason.contains("adaptive_cuda_fdm_spin_transport_unsupported") }),
            "unexpected planner errors: {:?}",
            error.reasons
        );
    }

    fn reciprocal_problem(device: ExecutionDevice) -> ProblemIR {
        let mut problem = problem(device);
        let CurrentModuleIR::CurrentTransport {
            model,
            coupling,
            definition,
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        *model = CurrentTransportModelIR::MagnetoresistivePoisson;
        *coupling = TransportCouplingIR::Bidirectional;
        *solve_region = None;
        *conductivity_s_per_m = None;
        let material = &mut definition.as_mut().expect("charge definition").materials[0].material;
        material.sigma_parallel_spm = Some(4.4e6);
        material.sigma_perpendicular_spm = Some(4.0e6);
        material.sigma_ahe_spm = Some(0.2e6);
        let charge_solver = &mut definition.as_mut().unwrap().solver;
        charge_solver.engine = "block_gmres".into();
        charge_solver.operator_version = "fdm_coupled_charge_spin_fv_block_gmres.v1".into();
        charge_solver.physical_residual_version = "transport_balance_integrated_l2.v1".into();
        let spin = &mut problem.spin_transport_modules[0];
        spin.constitutive_version = "transport_constitutive.reciprocal.fullmag.v1".into();
        spin.solver.operator_version = "fdm_coupled_charge_spin_fv_block_gmres.v1".into();
        spin.solver.reciprocal_nonlinear = Some(ReciprocalNonlinearSolverPolicyIR {
            gmres_restart: 40,
            max_picard_iterations: 4,
            relative_update_tolerance: 1e-9,
            eta_transport: 0.25,
        });
        problem
    }

    fn context<'a>(
        owner_names: &'a [&'a str],
        region_mask: &'a [u32],
        magnetization: &'a [[f64; 3]],
        ms: &'a [f64],
        region_ids: &'a BTreeMap<String, u32>,
    ) -> FdmSpinTransportResolutionContext<'a> {
        FdmSpinTransportResolutionContext {
            owner_names,
            object_masks_by_id: None,
            region_masks_by_ref: None,
            grid_cells: [1, 1, 1],
            origin_m: [0.0, 0.0, 0.0],
            cell_size_m: [1.0, 1.0, 1.0],
            active_mask: None,
            region_mask,
            region_index_by_id: region_ids,
            initial_magnetization: magnetization,
            saturation_magnetization_apm: ms,
            gamma0_m_per_a_s: 2.211e5,
        }
    }

    fn structured_closure(
        region_id: &str,
        axis: StructuredCutAxisIR,
        offset_m: f64,
    ) -> StructuredCurrentClosureIR {
        StructuredCurrentClosureIR::ClosedGeometry {
            schema_version: "structured_current_closure.v1".into(),
            closure_id: "loop-1".into(),
            source_cuts: vec![StructuredCurrentSourceCutIR {
                source_cut_id: "cut-1".into(),
                circuit_id: "circuit-1".into(),
                region: RegionRefIR {
                    object_id: "strip".into(),
                    region_id: Some(region_id.into()),
                },
                plane: StructuredCutPlaneIR {
                    coordinate_frame: None,
                    axis,
                    offset_m,
                    normal: StructuredCutNormalIR::PositiveAxis,
                },
                drive: StructuredCurrentDriveIR::ImpressedPotentialJump(ImpressedPotentialJumpIR {
                    schema_version: "impressed_potential_jump.v1".into(),
                    drive_id: "drive-1".into(),
                    potential_jump_v: 0.05,
                }),
            }],
        }
    }

    fn set_structured_closure(problem: &mut ProblemIR, closure: StructuredCurrentClosureIR) {
        let CurrentModuleIR::CurrentTransport {
            definition: Some(definition),
            ..
        } = &mut problem.current_modules[0]
        else {
            panic!("charge definition fixture");
        };
        definition.structured_current_closure = Some(closure);
        definition.solver.operator_version = "fv_charge_harmonic_source_cut_v1".into();
    }

    fn charge_definition(problem: &ProblemIR) -> &ChargeTransportDefinitionIR {
        let CurrentModuleIR::CurrentTransport {
            definition: Some(definition),
            ..
        } = &problem.current_modules[0]
        else {
            panic!("charge definition fixture");
        };
        definition
    }

    #[test]
    fn materializes_region_limited_cut_and_proves_closed_return() {
        let mut problem = problem(ExecutionDevice::Cpu);
        set_structured_closure(
            &mut problem,
            structured_closure("source_arm", StructuredCutAxisIR::Y, 1.0),
        );
        let owners = ["strip"];
        let active = [true, true, true, true, false, true, true, true, true];
        let region_mask = [1, 2, 2, 1, 0, 2, 1, 2, 2];
        let magnetization = [[0.0, 0.0, 1.0]; 9];
        let ms = [8.0e5; 9];
        let region_ids = BTreeMap::from([("source_arm".into(), 1)]);
        let context = FdmSpinTransportResolutionContext {
            owner_names: &owners,
            object_masks_by_id: None,
            region_masks_by_ref: None,
            grid_cells: [3, 3, 1],
            origin_m: [0.0; 3],
            cell_size_m: [1.0; 3],
            active_mask: Some(&active),
            region_mask: &region_mask,
            region_index_by_id: &region_ids,
            initial_magnetization: &magnetization,
            saturation_magnetization_apm: &ms,
            gamma0_m_per_a_s: 2.211e5,
        };

        let resolved = materialize_structured_current_closure(
            &problem,
            charge_definition(&problem),
            &active,
            &context,
        )
        .expect("closed loop must materialize")
        .expect("closure descriptor");

        assert_eq!(resolved.source_cuts[0].plane_face_index, 1);
        assert_eq!(resolved.source_cuts[0].component_label, 0);
        assert_eq!(resolved.source_cuts[0].faces.len(), 1);
        assert_eq!(resolved.source_cuts[0].faces[0].negative_cell, 0);
        assert_eq!(resolved.source_cuts[0].faces[0].positive_cell, 3);
        assert!(resolved.descriptor_sha256.starts_with("sha256:"));
        assert!(resolved.topology_sha256.starts_with("sha256:"));
    }

    #[test]
    fn rejects_unknown_and_zero_face_source_cut_regions() {
        let owners = ["strip"];
        let active = [true, true, true, true, false, true, true, true, true];
        let region_mask = [3, 2, 2, 1, 0, 2, 1, 2, 2];
        let magnetization = [[0.0, 0.0, 1.0]; 9];
        let ms = [8.0e5; 9];

        for (region_id, ids, expected) in [
            ("unknown", BTreeMap::new(), "was not materialized"),
            (
                "zero_faces",
                BTreeMap::from([("zero_faces".into(), 3)]),
                "selects zero internal active charge faces",
            ),
        ] {
            let mut problem = problem(ExecutionDevice::Cpu);
            set_structured_closure(
                &mut problem,
                structured_closure(region_id, StructuredCutAxisIR::Y, 1.0),
            );
            let context = FdmSpinTransportResolutionContext {
                owner_names: &owners,
                object_masks_by_id: None,
                region_masks_by_ref: None,
                grid_cells: [3, 3, 1],
                origin_m: [0.0; 3],
                cell_size_m: [1.0; 3],
                active_mask: Some(&active),
                region_mask: &region_mask,
                region_index_by_id: &ids,
                initial_magnetization: &magnetization,
                saturation_magnetization_apm: &ms,
                gamma0_m_per_a_s: 2.211e5,
            };
            let errors = materialize_structured_current_closure(
                &problem,
                charge_definition(&problem),
                &active,
                &context,
            )
            .expect_err("invalid source region must fail");
            assert!(
                errors.iter().any(|error| error.contains(expected)),
                "{errors:?}"
            );
        }
    }

    #[test]
    fn rejects_multi_arm_cross_section_and_open_return() {
        let owners = ["strip"];
        let region_ids = BTreeMap::from([("source_arm".into(), 1)]);

        let mut multi_arm_problem = problem(ExecutionDevice::Cpu);
        set_structured_closure(
            &mut multi_arm_problem,
            structured_closure("source_arm", StructuredCutAxisIR::Y, 1.0),
        );
        let multi_arm_active = [true; 9];
        let multi_arm_regions = [1, 2, 1, 1, 2, 1, 1, 2, 1];
        let multi_arm_m = [[0.0, 0.0, 1.0]; 9];
        let multi_arm_ms = [8.0e5; 9];
        let multi_arm_context = FdmSpinTransportResolutionContext {
            owner_names: &owners,
            object_masks_by_id: None,
            region_masks_by_ref: None,
            grid_cells: [3, 3, 1],
            origin_m: [0.0; 3],
            cell_size_m: [1.0; 3],
            active_mask: Some(&multi_arm_active),
            region_mask: &multi_arm_regions,
            region_index_by_id: &region_ids,
            initial_magnetization: &multi_arm_m,
            saturation_magnetization_apm: &multi_arm_ms,
            gamma0_m_per_a_s: 2.211e5,
        };
        let errors = materialize_structured_current_closure(
            &multi_arm_problem,
            charge_definition(&multi_arm_problem),
            &multi_arm_active,
            &multi_arm_context,
        )
        .expect_err("disconnected arms on one plane must fail");
        assert!(errors
            .iter()
            .any(|error| error.contains("multiple disconnected")));

        let mut open_problem = problem(ExecutionDevice::Cpu);
        set_structured_closure(
            &mut open_problem,
            structured_closure("source_arm", StructuredCutAxisIR::X, 1.0),
        );
        let open_active = [true; 3];
        let open_regions = [1; 3];
        let open_m = [[0.0, 0.0, 1.0]; 3];
        let open_ms = [8.0e5; 3];
        let open_context = FdmSpinTransportResolutionContext {
            owner_names: &owners,
            object_masks_by_id: None,
            region_masks_by_ref: None,
            grid_cells: [3, 1, 1],
            origin_m: [0.0; 3],
            cell_size_m: [1.0; 3],
            active_mask: Some(&open_active),
            region_mask: &open_regions,
            region_index_by_id: &region_ids,
            initial_magnetization: &open_m,
            saturation_magnetization_apm: &open_ms,
            gamma0_m_per_a_s: 2.211e5,
        };
        let errors = materialize_structured_current_closure(
            &open_problem,
            charge_definition(&open_problem),
            &open_active,
            &open_context,
        )
        .expect_err("open conductor must have no return path");
        assert!(errors.iter().any(|error| error.contains("return path")));
    }

    #[test]
    fn reject_unassigned_spin_boundary_policy_fails_closed_without_claims() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);
        let mut problem = problem(ExecutionDevice::Cpu);
        assert!(problem.spin_transport_modules[0].boundaries.is_empty());
        problem.spin_transport_modules[0]
            .solver
            .default_external_boundary = "reject_unassigned".into();

        let error = resolve_spin_transport(&problem, BackendTarget::Fdm, &context)
            .expect_err("reject_unassigned must not be silently replaced by SpinInsulating");
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| reason.contains("reject_unassigned") && reason.contains("fallback=none")),
            "{:?}",
            error.reasons
        );
    }

    #[test]
    fn resolves_only_fdm_cpu_double_and_preserves_requested_intent() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);
        let plans =
            resolve_spin_transport(&problem(ExecutionDevice::Cpu), BackendTarget::Fdm, &context)
                .expect("M1 CPU plan");
        assert_eq!(plans[0].requested_execution.device, ExecutionDevice::Cpu);
        assert_eq!(plans[0].resolved_device, ExecutionDevice::Cpu);
        assert_eq!(plans[0].resolved_coupling, TransportCouplingIR::OneWay);
        assert!(plans[0]
            .capabilities
            .contains(&"transport.spin.direct_she".to_string()));
        assert_eq!(
            plans[0].inserted_default_boundaries,
            ["all_unassigned_external_surfaces"]
        );
        assert!(
            plans[0].fdm_cpu_double.is_some(),
            "planner must materialize the executable FDM descriptor"
        );
    }

    #[test]
    fn sml_reservoir_v2_lowers_to_the_fdm_m2_reference_descriptor() {
        let owners = ["strip"];
        let region_mask = [0, 1];
        let magnetization = [[0.0, 0.0, 1.0]; 2];
        let ms = [8.0e5; 2];
        let mut region_ids = BTreeMap::new();
        region_ids.insert("normal".into(), 0);
        region_ids.insert("ferro".into(), 1);
        let mut problem = reciprocal_problem(ExecutionDevice::Cpu);
        problem.spin_transport_modules[0].interfaces = vec![SpinInterfaceIR::MixingConductance {
            normal_surface: None,
            ferromagnet_surface: None,
            id: "sml".into(),
            normal_to_ferromagnet: [1.0, 0.0, 0.0],
            normal_side: RegionRefIR {
                object_id: "strip".into(),
                region_id: Some("normal".into()),
            },
            ferromagnet_side: RegionRefIR {
                object_id: "strip".into(),
                region_id: Some("ferro".into()),
            },
            g_up_spm2: 2.0,
            g_down_spm2: 3.0,
            g_r_spm2: 4.0,
            g_i_spm2: 0.0,
            g_sml_spm2: 0.0,
            spin_memory_loss: Some(fullmag_ir::SpinMemoryLossReservoirIR {
                g_n_spm2: 2.0,
                g_f_spm2: 3.0,
                g_lattice_spm2: 4.0,
                formula_version: "sml_reservoir.fullmag.v2".into(),
            }),
            absorption: "full".into(),
            formula_version: "magnetoelectronic.fullmag.v2".into(),
        }];

        let mut resolution_context =
            context(&owners, &region_mask, &magnetization, &ms, &region_ids);
        resolution_context.grid_cells = [2, 1, 1];
        let plans = resolve_spin_transport(&problem, BackendTarget::Fdm, &resolution_context)
            .expect("SML v2 should lower to the FDM M2 reference descriptor");
        let descriptor = plans[0]
            .fdm_cpu_double_reciprocal
            .as_ref()
            .expect("reciprocal descriptor");
        assert!(plans[0]
            .capabilities
            .contains(&"transport.spin.memory_loss".to_string()));
        assert!(matches!(
            descriptor.interfaces[0].law,
            fullmag_ir::ResolvedSpinInterfaceLawIR::MixingConductance {
                spin_memory_loss: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn resolves_bidirectional_m2_to_separate_reciprocal_descriptor() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let problem = reciprocal_problem(ExecutionDevice::Cpu);
        problem
            .validate()
            .expect("authored M2 problem should satisfy canonical IR validation");
        let plans = resolve_spin_transport(
            &problem,
            BackendTarget::Fdm,
            &context(&owners, &region_mask, &magnetization, &ms, &region_ids),
        )
        .expect("M2 should resolve on FDM CPU double");

        let plan = &plans[0];
        assert_eq!(plan.resolved_coupling, TransportCouplingIR::Bidirectional);
        assert!(plan.fdm_cpu_double.is_none());
        let descriptor = plan
            .fdm_cpu_double_reciprocal
            .as_ref()
            .expect("separate reciprocal descriptor");
        assert_eq!(descriptor.reciprocal_materials[0].sigma_parallel_spm, 4.4e6);
        assert_eq!(descriptor.reciprocal_materials[0].sigma_ahe_spm, 0.2e6);
        assert!(plan
            .capabilities
            .iter()
            .any(|capability| capability == "transport.spin.inverse_she"));
    }

    #[test]
    fn reciprocal_m2_preserves_authored_current_time_envelope() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let mut problem = reciprocal_problem(ExecutionDevice::Cpu);
        let CurrentModuleIR::CurrentTransport { time_envelope, .. } =
            &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        *time_envelope = Some(TimeEnvelopeIR::Constant { value: 2.0 });

        let plans = resolve_spin_transport(
            &problem,
            BackendTarget::Fdm,
            &context(&owners, &region_mask, &magnetization, &ms, &region_ids),
        )
        .expect("reciprocal M2 with a prescribed envelope should resolve");
        assert_eq!(
            plans[0]
                .fdm_cpu_double_reciprocal
                .as_ref()
                .and_then(|descriptor| descriptor.time_envelope.as_ref()),
            Some(&TimeEnvelopeIR::Constant { value: 2.0 })
        );
    }

    #[test]
    fn rejects_m2_missing_anisotropic_charge_tensor_without_fallback() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let mut problem = reciprocal_problem(ExecutionDevice::Cpu);
        let CurrentModuleIR::CurrentTransport { definition, .. } = &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        definition.as_mut().unwrap().materials[0]
            .material
            .sigma_parallel_spm = None;
        let error = resolve_spin_transport(
            &problem,
            BackendTarget::Fdm,
            &context(&owners, &region_mask, &magnetization, &ms, &region_ids),
        )
        .expect_err("incomplete reciprocal material must fail closed");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("sigma_parallel")));
    }

    #[test]
    fn forced_gpu_fails_closed() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);
        let error =
            resolve_spin_transport(&problem(ExecutionDevice::Gpu), BackendTarget::Fdm, &context)
                .expect_err("GPU must not silently fall back");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("cannot fall back silently")));
    }

    #[test]
    fn resolves_transient_fdm_cpu_double_with_physical_capacitance_and_versions() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let mut problem = problem(ExecutionDevice::Cpu);
        let spin = &mut problem.spin_transport_modules[0];
        spin.mode = SpinTransportModeIR::Transient;
        spin.materials[0].material.spin_capacitance_as_per_v_m3 = Some(2.5);
        spin.materials[0].material.capacitance_formula_version =
            Some("dos_isotropic_nonmagnetic.fullmag.v1".into());
        let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut problem.study else {
            unreachable!()
        };
        *dynamics.integrator_mut() = "coupled_imex_ark2".into();

        let plans = resolve_spin_transport(
            &problem,
            BackendTarget::Fdm,
            &context(&owners, &region_mask, &magnetization, &ms, &region_ids),
        )
        .expect("M3 should resolve on FDM CPU double");
        let descriptor = plans[0]
            .fdm_cpu_double_transient
            .as_ref()
            .expect("dedicated transient descriptor");
        assert_eq!(descriptor.spin_capacitance_as_per_v_m3, [2.5]);
        assert_eq!(
            descriptor.capacitance_formula_versions,
            ["dos_isotropic_nonmagnetic.fullmag.v1"]
        );
        assert_eq!(descriptor.integrator_version, "coupled_imex_ark2.v1");
        assert_eq!(
            descriptor.integrator,
            fullmag_ir::CoupledSpinIntegratorIR::CoupledImexArk2
        );
        assert!(plans[0]
            .capabilities
            .contains(&"transport.spin.transient_drift_diffusion".to_string()));
        let provenance = serde_json::to_value(&plans[0]).expect("resolved plan provenance");
        assert_eq!(
            provenance["fdm_cpu_double_transient"]["spin_capacitance_As_per_V_m3"][0],
            2.5
        );
        assert_eq!(
            provenance["fdm_cpu_double_transient"]["capacitance_formula_versions"][0],
            "dos_isotropic_nonmagnetic.fullmag.v1"
        );
    }

    #[test]
    fn resolves_transient_dos_adapter_to_physical_spin_capacitance() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let mut problem = problem(ExecutionDevice::Cpu);
        let spin = &mut problem.spin_transport_modules[0];
        spin.mode = SpinTransportModeIR::Transient;
        spin.materials[0]
            .material
            .density_of_states_per_spin_j_inv_m3 =
            Some(2.0 / fullmag_ir::ELEMENTARY_CHARGE_C.powi(2));
        spin.materials[0].material.capacitance_formula_version =
            Some("dos_isotropic_nonmagnetic.fullmag.v1".into());
        let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut problem.study else {
            unreachable!()
        };
        *dynamics.integrator_mut() = "coupled_imex_ark2".into();

        let plans = resolve_spin_transport(
            &problem,
            BackendTarget::Fdm,
            &context(&owners, &region_mask, &magnetization, &ms, &region_ids),
        )
        .expect("DOS-only transient material should resolve");
        assert_eq!(
            plans[0]
                .fdm_cpu_double_transient
                .as_ref()
                .expect("transient descriptor")
                .spin_capacitance_as_per_v_m3,
            [2.0]
        );
    }

    #[test]
    fn transient_reference_execution_rejects_non_strict_mode() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let mut problem = problem(ExecutionDevice::Cpu);
        problem.validation_profile.execution_mode = ExecutionMode::Extended;
        let spin = &mut problem.spin_transport_modules[0];
        spin.mode = SpinTransportModeIR::Transient;
        spin.requested_execution.execution_mode = ExecutionMode::Extended;
        spin.requested_execution.device = ExecutionDevice::Gpu;
        spin.materials[0].material.spin_capacitance_as_per_v_m3 = Some(2.5);
        spin.materials[0].material.capacitance_formula_version =
            Some("dos_isotropic_nonmagnetic.fullmag.v1".into());
        let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut problem.study else {
            unreachable!()
        };
        *dynamics.integrator_mut() = "coupled_imex_ark2".into();

        let error = resolve_spin_transport(
            &problem,
            BackendTarget::Fdm,
            &context(&owners, &region_mask, &magnetization, &ms, &region_ids),
        )
        .expect_err("M3 reference execution must remain strict-only");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("strict execution mode")));
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("transient M3 reference execution supports CPU double")));
        assert!(error
            .reasons
            .iter()
            .all(|reason| !reason.contains("steady M1/M2")));
    }

    fn fem_problem() -> ProblemIR {
        let mut problem = problem(ExecutionDevice::Cpu);
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut problem.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.boundaries = vec![
            ChargeBoundaryIR::VoltageElectrode {
                id: "ground".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "strip".into(),
                    surface_id: "bottom".into(),
                    orientation: [0.0, 0.0, -1.0],
                }],
                potential_v: 0.0,
            },
            ChargeBoundaryIR::VoltageElectrode {
                id: "drive".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "strip".into(),
                    surface_id: "back".into(),
                    orientation: [0.0, -1.0, 0.0],
                }],
                potential_v: 0.1,
            },
            ChargeBoundaryIR::VoltageElectrode {
                    id: "drive_out".into(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "left".into(),
                        orientation: [-1.0, 0.0, 0.0],
                }],
                potential_v: 0.1,
            },
            ChargeBoundaryIR::VoltageElectrode {
                id: "ground_in".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "strip".into(),
                    surface_id: "right".into(),
                    orientation: [1.0, 0.0, 0.0],
                }],
                potential_v: 0.0,
            },
            ChargeBoundaryIR::Insulating {
                id: "natural-zero-flux".into(),
                surfaces: vec![
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "front".into(),
                        orientation: [0.0, 1.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "top".into(),
                        orientation: [0.0, 0.0, 1.0],
                    },
                ],
            },
        ];
        charge.solver.operator_version = "fem_charge_conforming_h1_p1.transparent.v1".into();
        charge.solver.linear = problem.spin_transport_modules[0].solver.linear.clone();
        problem.spin_transport_modules[0]
            .requested_execution
            .discretization = BackendTarget::Fem;
        problem.spin_transport_modules[0].solver.operator_version =
            "fem_charge_spin_conforming_h1_p1.transparent.v1".into();
        problem.spin_transport_modules[0].materials[0]
            .material
            .lambda_j_m = ReactionLengthIR::Disabled(DisabledReactionIR::Disabled);
        problem.spin_torque_modules.clear();
        problem
    }

    fn fem_mesh_fixture() -> (MeshIR, Vec<FemObjectSegmentIR>, Vec<FemMeshPartIR>) {
        let mesh = MeshIR::from_legacy_tet4(
            "tet".into(),
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                [0.0, 1.0, 1.0],
            ],
            vec![
                [0, 1, 2, 6],
                [0, 2, 3, 6],
                [0, 3, 7, 6],
                [0, 7, 4, 6],
                [0, 4, 5, 6],
                [0, 5, 1, 6],
            ],
            vec![7; 6],
            vec![
                [0, 3, 2],
                [0, 2, 1],
                [0, 1, 5],
                [0, 5, 4],
                [0, 4, 7],
                [0, 7, 3],
                [3, 7, 6],
                [3, 6, 2],
                [1, 2, 6],
                [1, 6, 5],
                [4, 5, 6],
                [4, 6, 7],
            ],
            vec![11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 16],
            vec![],
            vec![],
            Default::default(),
        );
        let segment = FemObjectSegmentIR {
            object_id: "strip".into(),
            geometry_id: None,
            node_start: 0,
            node_count: 8,
            element_start: 0,
            element_count: 6,
            boundary_face_start: 0,
            boundary_face_count: 12,
        };
        let part = FemMeshPartIR {
            id: "strip".into(),
            label: "strip".into(),
            role: FemMeshPartRole::MagneticObject,
            object_id: Some("strip".into()),
            geometry_id: None,
            material_id: None,
            element_selector: FemMeshPartSelector::ElementRange { start: 0, count: 6 },
            boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange {
                start: 0,
                count: 12,
            },
            node_selector: FemMeshPartSelector::NodeRange { start: 0, count: 8 },
            boundary_face_indices: (0..12).collect(),
            node_indices: (0..8).collect(),
            facet_global_ordinals: vec![],
            bounds_min: Some([0.0, 0.0, 0.0]),
            bounds_max: Some([1.0, 1.0, 1.0]),
            parent_id: None,
        };
        (mesh, vec![segment], vec![part])
    }

    #[test]
    fn public_fem_m2_python_example_resolves_through_full_planner() {
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root");
        let mut python_paths = vec![repo_root.join("packages/fullmag-py/src")];
        if let Some(existing) = std::env::var_os("PYTHONPATH") {
            python_paths.extend(std::env::split_paths(&existing));
        }
        let python_path = std::env::join_paths(python_paths).expect("PYTHONPATH");
        let output = Command::new("python3")
            .args([
                "-B",
                "-m",
                "fullmag.runtime.helper",
                "export-run-config",
                "--script",
                "examples/fem_reciprocal_m2_public.py",
                "--backend",
                "fem",
                "--mode",
                "strict",
                "--precision",
                "double",
            ])
            .current_dir(&repo_root)
            .env("PYTHONPATH", python_path)
            .output()
            .expect("Python runtime is installed for spin-transport planner contracts");
        assert!(
            output.status.success(),
            "public FEM M2 example export failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let exported: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("run-config JSON");
        let runtime_metadata = &exported["stages"][0]["ir"]["problem_meta"]["runtime_metadata"];
        assert!(
            runtime_metadata["study_universe"].is_null(),
            "the transport-only fixture must not add an air or shared-domain region"
        );
        assert_eq!(runtime_metadata["mesh_workflow"]["build_target"], "mesh");
        assert_eq!(
            runtime_metadata["mesh_workflow"]["per_geometry"][0]["source"],
            "fem_reciprocal_m2_public_mesh.npz"
        );
        let charge_boundaries =
            &exported["stages"][0]["ir"]["current_modules"][0]["boundaries"];
        assert_eq!(charge_boundaries[0]["surfaces"][0]["surface_id"], "left");
        assert_eq!(charge_boundaries[1]["surfaces"][0]["surface_id"], "right");
        let stage_ir = exported["stages"][0]["ir"].clone();
        let mut problem: ProblemIR =
            serde_json::from_value(stage_ir).expect("public example ProblemIR");
        // Run-config export stores one common mesh at the root and compacts
        // equal per-stage geometry_assets to null. The canonical script-stage
        // materializer restores this shared asset before planning.
        if problem.geometry_assets.is_none() {
            let shared_geometry_assets = &exported["shared_geometry_assets"];
            assert!(
                !shared_geometry_assets.is_null(),
                "public example run config must provide shared FEM geometry assets"
            );
            problem.geometry_assets = Some(
                serde_json::from_value(shared_geometry_assets.clone())
                    .expect("canonical shared geometry assets"),
            );
        }
        // The portable per-object P1 asset must reach the planner as a real
        // mesh. The transport-only example deliberately has no shared air mesh.
        let body_mesh = problem
            .geometry_assets
            .as_ref()
            .and_then(|assets| {
                assets
                    .fem_mesh_assets
                    .iter()
                    .find(|asset| asset.geometry_name == "m2_body_geom")
            })
            .expect("public example's explicit body MeshData asset");
        let mesh = body_mesh
            .mesh
            .as_ref()
            .expect("public example's per-object MeshData");
        assert!(
            !mesh.nodes.is_empty() && mesh.cell_count() == 12 && mesh.facet_count() == 12,
            "public example must materialize the complete tagged Tet4 body mesh"
        );
        let bounds_min = std::array::from_fn::<_, 3, _>(|axis| {
            mesh.nodes
                .iter()
                .map(|node| node[axis])
                .fold(f64::INFINITY, f64::min)
        });
        let bounds_max = std::array::from_fn::<_, 3, _>(|axis| {
            mesh.nodes
                .iter()
                .map(|node| node[axis])
                .fold(f64::NEG_INFINITY, f64::max)
        });
        let markers_on_face = |axis: usize, coordinate: f64| {
            (0..mesh.facet_count())
                .filter_map(|index| {
                    let nodes = mesh.facets.item_nodes(index)?;
                    nodes
                        .iter()
                        .all(|node| {
                            (mesh.nodes[*node as usize][axis] - coordinate).abs() <= 1.0e-20
                        })
                        .then_some(mesh.boundary_markers[index])
                })
                .collect::<BTreeSet<_>>()
        };
        let left_markers = markers_on_face(0, bounds_min[0]);
        let right_markers = markers_on_face(0, bounds_max[0]);
        assert_eq!(left_markers, BTreeSet::from([101]));
        assert_eq!(right_markers, BTreeSet::from([102]));
        assert!(left_markers.is_disjoint(&right_markers));
        for (axis, coordinate, marker) in [
            (1, bounds_min[1], 103),
            (1, bounds_max[1], 104),
            (2, bounds_min[2], 105),
            (2, bounds_max[2], 106),
        ] {
            assert_eq!(markers_on_face(axis, coordinate), BTreeSet::from([marker]));
        }

        let plan = crate::plan(&problem).unwrap_or_else(|error| {
            panic!(
                "public FEM M2 example did not plan: {}",
                error.reasons.join("; ")
            )
        });
        let BackendPlanIR::Fem(fem) = plan.backend_plan else {
            panic!("public FEM M2 example did not resolve to a FEM plan");
        };
        let spin = fem
            .spin_transport_plans
            .iter()
            .find(|candidate| candidate.module_id == "m2_spin")
            .expect("public example spin transport plan");
        assert_eq!(spin.resolved_coupling, TransportCouplingIR::Bidirectional);
        assert_eq!(spin.resolved_discretization, BackendTarget::Fem);
        assert_eq!(spin.resolved_device, ExecutionDevice::Cpu);
        let descriptor = spin
            .fem_cpu_double
            .as_ref()
            .expect("public example FEM M2 descriptor");
        assert_eq!(descriptor.charge_domain.element_mask, [true; 12]);
        assert_eq!(descriptor.charge_dirichlet, [(101, 0.0), (102, 1.0e-3)]);
        let sidewalls = descriptor
            .charge_insulating_boundaries
            .iter()
            .find(|boundary| boundary.id == "sidewalls")
            .expect("public example sidewall insulation");
        assert_eq!(sidewalls.boundary_attributes, [103, 104, 105, 106]);
    }

    fn cube_closed_current_view(mesh: &MeshIR) -> ResolvedFemConservativeCurrentViewIR {
        let stable_vertex_ids = (1..=mesh.nodes.len() as u64).collect::<Vec<_>>();
        let boundary_faces = mesh
            .facets
            .require_tri3()
            .expect("cube fixture has tri3 facets")
            .iter()
            .enumerate()
            .map(|(index, face)| {
                let mut ids = [
                    stable_vertex_ids[face[0] as usize],
                    stable_vertex_ids[face[1] as usize],
                    stable_vertex_ids[face[2] as usize],
                ];
                ids.sort_unstable();
                let source_cut = matches!(mesh.boundary_markers[index], 11 | 16);
                ConservativeCurrentBoundaryFaceIR {
                    face_vertex_ids: ids,
                    role: if source_cut {
                        ConservativeCurrentBoundaryRoleIR::SourceCut
                    } else {
                        ConservativeCurrentBoundaryRoleIR::InsulatingOuter
                    },
                    circuit_id: source_cut.then(|| "cut-z".into()),
                }
            })
            .collect();
        let identity = ConservativeCurrentIdentityIR {
            source_module_id: "charge".into(),
            source_state_revision: "charge-state-1".into(),
            source_field_digest: "charge-field-1".into(),
            conductivity_digest: "sigma-1".into(),
            mesh_revision: "mesh-1".into(),
            topology_revision: "topology-1".into(),
            geometry_digest: "geometry-1".into(),
            envelope_revision: "envelope-1".into(),
            envelope_digest: "envelope-digest-1".into(),
            evaluated_envelope_multiplier: 1.0,
            evaluation_time_s: 0.0,
            stage_identity: 1,
        };
        ResolvedFemConservativeCurrentViewIR {
            stable_vertex_ids,
            boundary_faces,
            pins: ConservativeCurrentPinsIR {
                required_source_state_revision: identity.source_state_revision.clone(),
                required_source_field_digest: identity.source_field_digest.clone(),
                required_mesh_revision: identity.mesh_revision.clone(),
                required_topology_revision: identity.topology_revision.clone(),
            },
            identity,
            closure: ConservativeCurrentClosureIR::ClosedGeometry {
                operator_version: "fem_closed_current_geometry.v1".into(),
                revision: "closure-1".into(),
                digest: "closure-digest-1".into(),
                source_cuts: vec![ConservativeCurrentSourceCutIR {
                    id: "cut-z".into(),
                    translation_m: [0.0, 0.0, 1.0],
                    potential_drop_v: 0.1,
                    face_pairs: vec![
                        ConservativeCurrentSourceCutFacePairIR {
                            minus_face_vertex_ids: [1, 2, 3],
                            plus_face_vertex_ids: [5, 6, 7],
                        },
                        ConservativeCurrentSourceCutFacePairIR {
                            minus_face_vertex_ids: [1, 3, 4],
                            plus_face_vertex_ids: [5, 7, 8],
                        },
                    ],
                }],
            },
            algebraic_relative_tolerance: 1.0e-10,
            physical_relative_gate: 1.0e-8,
            physical_absolute_gate_a: 1.0e-12,
            reference_mpi_gather_broadcast: false,
        }
    }

    #[test]
    fn resolves_canonical_fem_descriptor_without_hidden_defaults() {
        let problem = fem_problem();
        let (mesh, segments, parts) = fem_mesh_fixture();
        let plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("canonical FEM descriptor");
        let descriptor = plans[0]
            .fem_cpu_double
            .as_ref()
            .expect("executable FEM descriptor");
        assert_eq!(descriptor.charge_conductivity_spm_per_element, [4.0e6; 6]);
        assert_eq!(descriptor.charge_dirichlet, [(11, 0.0), (12, 0.1), (13, 0.1), (15, 0.0)]);
        assert_eq!(descriptor.charge_domain.element_mask, [true; 6]);
        assert_eq!(descriptor.spin_domain.element_mask, [true; 6]);
        assert_eq!(
            descriptor.charge_insulating_boundaries[0].boundary_attributes,
            [14, 16]
        );
        assert_eq!(
            descriptor.spin_insulating_boundaries[0].boundary_attributes,
            [11, 12, 13, 14, 15, 16]
        );
        assert_eq!(
            plans[0].requested_execution.discretization,
            BackendTarget::Fem
        );
        assert_eq!(plans[0].resolved_discretization, BackendTarget::Fem);
        assert_eq!(plans[0].resolved_device, ExecutionDevice::Cpu);
        assert_eq!(
            plans[0].capabilities,
            [
                "transport.charge.ohmic",
                "transport.spin.steady_drift_diffusion",
                "transport.spin.direct_she",
                "transport.coupling.one_way",
            ]
        );
        assert_eq!(descriptor.capability_status, "reference_executable");
        assert_eq!(descriptor.implementation_state, "executable");
        assert_eq!(descriptor.validation_state, "algebra_validated");
        assert_eq!(
            descriptor.validation_scope,
            "fem_cpu_double_conforming_h1_p1_transparent_m1"
        );
        assert_eq!(
            plans[0].inserted_default_boundaries,
            ["spin:all_external_surfaces=spin_insulating"]
        );
    }

    #[test]
    fn resolves_charge_only_fem_plan_and_binds_oersted_without_spin_module() {
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.spin_transport_modules.clear();
        problem.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("oersted:charge".into()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "charge".into(),
            realization: None,
        });
        let (mesh, segments, parts) = fem_mesh_fixture();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        charge.conservative_current_view = Some(cube_closed_current_view(&mesh));

        let plans = resolve_fem_charge_only_transport(&problem, &mesh, &segments, &parts, false)
            .expect("complete one-way Ohmic charge solve should materialize without spin");
        assert!(problem.spin_transport_modules.is_empty());
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].module_id, "charge");
        assert_eq!(
            plans[0].requested_execution.discretization,
            BackendTarget::Fem
        );
        assert_eq!(plans[0].requested_execution.device, ExecutionDevice::Auto);
        assert_eq!(plans[0].resolved_discretization, BackendTarget::Fem);
        assert_eq!(plans[0].resolved_device, ExecutionDevice::Cpu);
        assert_eq!(plans[0].resolved_precision, ExecutionPrecision::Double);
        let descriptor = plans[0]
            .fem_cpu_double
            .as_ref()
            .expect("FEM CPU/double charge descriptor");
        assert_eq!(
            descriptor.charge_solver.operator_version,
            FEM_CHARGE_OPERATOR_VERSION
        );
        assert_eq!(
            descriptor.charge_solver.physical_residual_version,
            FEM_CHARGE_RESIDUAL_VERSION
        );
        assert_eq!(descriptor.charge_conductivity_spm_per_element, [4.0e6; 6]);
        assert_eq!(descriptor.charge_dirichlet, [(11, 0.0), (12, 0.1), (13, 0.1), (15, 0.0)]);
        assert_eq!(descriptor.capability_status, "reference_executable");
        assert_eq!(descriptor.implementation_state, "executable");
        assert_eq!(
            descriptor.validation_state,
            "affine_runtime_contract_validated"
        );
        assert!(descriptor.oersted_source_bound);
        assert_eq!(descriptor.stage_coupling, "fem_charge_then_oersted_once.v1");

        let resolved = crate::oersted::resolve_fem_oersted_term(
            &problem,
            problem.energy_terms.len() - 1,
            problem.energy_terms.last().expect("Oersted term"),
            &[],
            &plans,
            &mesh,
            &segments,
            &parts,
        )
        .expect("resolved charge-only Oersted binding")
        .expect("active Oersted term");
        assert!(matches!(
            resolved,
            crate::oersted::ResolvedOerstedTerm::SolvedCurrent { source, .. }
                if source == "charge"
        ));

        // Explicit OE-F1 (DirectTetraQuadrature) and OE-F2 (FemVectorPotential) selection.
        for requested in [
            Some(fullmag_ir::OerstedRealization::DirectTetraQuadrature),
            Some(fullmag_ir::OerstedRealization::FemVectorPotential),
        ] {
            let term = EnergyTermIR::OerstedField {
                id: Some("oersted:charge".into()),
                model: OerstedFieldModelIR::FromCurrentSolution,
                source: "charge".into(),
                realization: requested,
            };
            let idx = problem.energy_terms.len() - 1;
            problem.energy_terms[idx] = term.clone();
            let resolved_explicit = crate::oersted::resolve_fem_oersted_term(
                &problem,
                idx,
                &term,
                &[],
                &plans,
                &mesh,
                &segments,
                &parts,
            )
            .expect("explicit OE-F1/OE-F2 realization must resolve")
            .expect("active Oersted term");
            assert_eq!(
                resolved_explicit,
                crate::oersted::ResolvedOerstedTerm::SolvedCurrent {
                    source: "charge".into(),
                    requested_realization: requested,
                }
            );
        }

        // Unsupported infinite_cylinder fails closed on FEM solved current.
        let invalid_fem_term = EnergyTermIR::OerstedField {
            id: Some("oersted:charge".into()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "charge".into(),
            realization: Some(fullmag_ir::OerstedRealization::InfiniteCylinder),
        };
        let idx = problem.energy_terms.len() - 1;
        problem.energy_terms[idx] = invalid_fem_term.clone();
        let err = crate::oersted::resolve_fem_oersted_term(
            &problem,
            idx,
            &invalid_fem_term,
            &[],
            &plans,
            &mesh,
            &segments,
            &parts,
        )
        .expect_err("infinite_cylinder must fail closed on FEM solved current");
        assert!(err.reasons[0].contains("fem_vector_potential"));

        // FEM-only DirectTetraQuadrature fails closed on FDM.
        let fdm_term = EnergyTermIR::OerstedField {
            id: Some("oersted:charge".into()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "charge".into(),
            realization: Some(fullmag_ir::OerstedRealization::DirectTetraQuadrature),
        };
        problem.energy_terms[idx] = fdm_term.clone();
        let fdm_err = crate::oersted::resolve_fdm_oersted_term(
            &problem,
            idx,
            &fdm_term,
            &[],
            [2, 2, 1],
            [1.0, 1.0, 1.0],
            None,
        )
        .expect_err("direct_tetra_quadrature must fail closed on FDM");
        assert!(fdm_err.reasons[0].contains("not supported on FDM"));
    }

    #[test]
    fn dedicated_antenna_plan_binds_one_basis_without_mutating_the_normal_llg_plan() {
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.spin_transport_modules.clear();
        let (mesh, _, _) = fem_mesh_fixture();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        *solve_region = None;
        *conductivity_s_per_m = None;
        charge.conservative_current_view = Some(cube_closed_current_view(&mesh));
        problem.geometry_assets = Some(GeometryAssetsIR {
            fdm_grid_assets: Vec::new(),
            fem_mesh_assets: vec![FemMeshAssetIR {
                geometry_name: "strip".into(),
                mesh_source: None,
                mesh: Some(mesh.clone()),
            }],
            fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(mesh),
                region_markers: vec![FemDomainRegionMarkerIR {
                    geometry_name: "strip".into(),
                    marker: 7,
                }],
                object_region_markers: Vec::new(),
                build_report: None,
            }),
        });
        problem.antenna_port_modes = vec![AntennaPortModeIR {
            schema_version: fullmag_ir::ANTENNA_PORT_MODE_SCHEMA_VERSION_V2.into(),
            id: "strip_port".into(),
            source_object_id: "strip".into(),
            current_transport_id: "charge".into(),
            branches: vec![
                fullmag_ir::AntennaPortBranchV2IR {
                    id: "drive".into(),
                    inlet_terminal_ref: "drive".into(),
                    outlet_terminal_ref: "drive_out".into(),
                    signed_weight: 1.0,
                },
                fullmag_ir::AntennaPortBranchV2IR {
                    id: "ground".into(),
                    inlet_terminal_ref: "ground".into(),
                    outlet_terminal_ref: "ground_in".into(),
                    signed_weight: -1.0,
                },
            ],
            normalization: None,
            normalization_current_a: ANTENNA_NORMALIZATION_CURRENT_A,
        }];
        problem.antenna_field_solve_stages = vec![AntennaFieldSolveStageIR {
            id: "solve_strip_antenna".into(),
            source_object_id: "strip".into(),
            current_transport_id: "charge".into(),
            port_mode_ids: vec!["strip_port".into()],
            conservative_current_view_ref: Some("charge:rt0".into()),
            retained_current_source: None,
            retained_source_preparation: None,
            model: AntennaFieldModelIR::QuasistaticConductionBiotSavart3d,
            oersted_realization: AntennaOerstedRealizationIR::DirectTetraQuadrature,
            surface_field_policy: None,
            conductor_mesh_policy: "authored_shared_domain".into(),
            field_sampling_domain: FieldTargetIR::Global {},
            target_refs: vec![FieldTargetIR::Object {
                object_id: "strip".into(),
            }],
            solver_policy: "production_default".into(),
            outputs: vec![AntennaNamedOutputIR {
                id: "strip_field_solution".into(),
                quantity: "H_ant_basis".into(),
            }],
        }];

        let ordinary = crate::plan(&problem).expect("ordinary FEM LLG plan");
        let BackendPlanIR::Fem(ordinary_fem) = ordinary.backend_plan else {
            panic!("expected ordinary FEM plan");
        };
        assert!(ordinary_fem.charge_transport_plans[0]
            .antenna_field_solution_request
            .is_none());
        assert!(
            !ordinary_fem.charge_transport_plans[0]
                .fem_cpu_double
                .as_ref()
                .expect("charge descriptor")
                .oersted_source_bound
        );

        let antenna =
            crate::plan_antenna_field_solve(&problem, "solve_strip_antenna", "strip_port")
                .expect("dedicated antenna precomputation plan");
        assert_eq!(
            antenna.schema_version,
            ANTENNA_FIELD_SOLVE_PLAN_SCHEMA_VERSION
        );
        assert_eq!(antenna.solution_id, "strip_field_solution");
        assert!(antenna
            .conductor
            .mesh_parts
            .iter()
            .all(|part| part.role == FemMeshPartRole::Conductor));
        assert_eq!(antenna.field_sampling.carrier_kind, "fem_domain_mesh_asset");
        assert!(antenna
            .field_sampling
            .topology_digest
            .starts_with("sha256:"));
        let charge = &antenna.conductor.charge_transport_plans[0];
        let request = charge
            .antenna_field_solution_request
            .as_ref()
            .expect("bound artifact request");
        assert_eq!(request.stage_id, "solve_strip_antenna");
        assert_eq!(request.port_mode_id, "strip_port");
        assert!(request.material_revision.starts_with("sha256:"));
        assert!(request.mesh_digest.starts_with("sha256:"));
        assert!(charge
            .capabilities
            .iter()
            .any(|value| value == "antenna.field_basis.per_ampere"));
        let descriptor = charge.fem_cpu_double.as_ref().expect("charge descriptor");
        assert!(descriptor.oersted_source_bound);
        assert_eq!(descriptor.stage_coupling, "fem_charge_then_oersted_once.v1");

        let mut current_authored = problem.clone();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(current_definition),
            ..
        } = &mut current_authored.current_modules[0]
        else {
            unreachable!()
        };
        current_definition.gauge = ChargePotentialGaugeIR::TerminalReference;
        current_definition.boundaries = current_definition
            .boundaries
            .iter()
            .map(|boundary| match boundary {
                ChargeBoundaryIR::VoltageElectrode { id, surfaces, .. } => {
                    ChargeBoundaryIR::EquipotentialCurrentTerminal {
                        id: id.clone(),
                        surfaces: surfaces.clone(),
                    }
                }
                other => other.clone(),
            })
            .collect();
        let current_plan = crate::plan_antenna_field_solve(
            &current_authored,
            "solve_strip_antenna",
            "strip_port",
        )
        .expect("current-authored antenna must not require dummy voltage electrodes");
        let current_descriptor = current_plan.conductor.charge_transport_plans[0]
            .fem_cpu_double
            .as_ref()
            .expect("current-authored charge descriptor");
        assert!(current_descriptor.charge_dirichlet.is_empty());
        assert_eq!(current_descriptor.charge_driven_boundaries.len(), 4);
        assert!(crate::plan(&current_authored).is_err());

        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge_definition),
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        charge_definition
            .conservative_current_view
            .as_mut()
            .expect("RT0 view")
            .algebraic_relative_tolerance = 1e-11;
        let revised = crate::plan_antenna_field_solve(
            &problem,
            "solve_strip_antenna",
            "strip_port",
        )
        .expect("changed RT0 tolerance must still resolve");
        let revised_charge = &revised.conductor.charge_transport_plans[0];
        let revised_request = revised_charge
            .antenna_field_solution_request
            .as_ref()
            .expect("revised artifact request");
        assert_eq!(request.material_revision, revised_request.material_revision);
        assert_ne!(
            descriptor
                .conservative_current_view
                .as_ref()
                .expect("original RT0 view")
                .algebraic_relative_tolerance,
            revised_charge
                .fem_cpu_double
                .as_ref()
                .expect("revised charge descriptor")
                .conservative_current_view
                .as_ref()
                .expect("revised RT0 view")
                .algebraic_relative_tolerance
        );

        problem.magnets[0].initial_magnetization =
            Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            });
        let changed_m0 = crate::plan_antenna_field_solve(
            &problem,
            "solve_strip_antenna",
            "strip_port",
        )
        .expect("changing m0 must not invalidate the static antenna solve");
        let changed_m0_request = changed_m0.conductor.charge_transport_plans[0]
            .antenna_field_solution_request
            .as_ref()
            .expect("m0 variant request");
        assert_eq!(request.material_revision, changed_m0_request.material_revision);

        problem.geometry.entries.push(fullmag_ir::GeometryEntryIR::Box {
            name: "unrelated_target".into(),
            size: [10.0e-9, 10.0e-9, 2.0e-9],
        });
        let changed_scene = crate::plan_antenna_field_solve(
            &problem,
            "solve_strip_antenna",
            "strip_port",
        )
        .expect("unrelated target geometry must not invalidate the conductor");
        let changed_scene_request = changed_scene.conductor.charge_transport_plans[0]
            .antenna_field_solution_request
            .as_ref()
            .expect("unrelated geometry variant request");
        assert_eq!(request.geometry_revision, changed_scene_request.geometry_revision);

        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge_definition),
            ..
        } = &mut problem.current_modules[0]
        else {
            unreachable!()
        };
        charge_definition.materials[0].material.sigma_spm *= 2.0;
        let changed_sigma = crate::plan_antenna_field_solve(
            &problem,
            "solve_strip_antenna",
            "strip_port",
        )
        .expect("changed conductivity must resolve a new static antenna solve");
        let changed_sigma_request = changed_sigma.conductor.charge_transport_plans[0]
            .antenna_field_solution_request
            .as_ref()
            .expect("conductivity variant request");
        assert_ne!(request.material_revision, changed_sigma_request.material_revision);
    }

    #[test]
    fn charge_only_fem_rejects_incomplete_and_dynamic_sources() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut incomplete = fem_problem();
        incomplete.backend_policy.requested_backend = BackendTarget::Fem;
        incomplete.spin_transport_modules.clear();
        let CurrentModuleIR::CurrentTransport { definition, .. } =
            &mut incomplete.current_modules[0]
        else {
            unreachable!()
        };
        *definition = None;
        let error = resolve_fem_charge_only_transport(&incomplete, &mesh, &segments, &parts, false)
            .expect_err("missing charge definition must fail closed");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("complete CurrentTransportIR definition")));

        let mut dynamic = fem_problem();
        dynamic.backend_policy.requested_backend = BackendTarget::Fem;
        dynamic.spin_transport_modules.clear();
        let CurrentModuleIR::CurrentTransport { time_envelope, .. } =
            &mut dynamic.current_modules[0]
        else {
            unreachable!()
        };
        *time_envelope = Some(TimeEnvelopeIR::Constant { value: 1.0 });
        let error = resolve_fem_charge_only_transport(&dynamic, &mesh, &segments, &parts, false)
            .expect_err("dynamic charge-only stage coupling must fail closed");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("time_envelope")));
    }

    #[test]
    fn bound_spin_transport_does_not_create_a_duplicate_charge_only_plan() {
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        let (mesh, segments, parts) = fem_mesh_fixture();
        let charge_plans = resolve_fem_charge_only_transport(&problem, &mesh, &segments, &parts, false)
            .expect("spin-owned charge source remains valid");
        assert!(charge_plans.is_empty());
        let spin_plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("existing charge+spin regression remains unchanged");
        assert_eq!(spin_plans.len(), 1);
        assert!(spin_plans[0].fem_cpu_double.is_some());
    }

    #[test]
    fn fem_ohmic_oersted_binds_the_solved_charge_field() {
        let mut problem = fem_problem();
        problem.energy_terms.push(EnergyTermIR::OerstedField {
            id: None,
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "charge".into(),
            realization: None,
        });
        let (mesh, segments, parts) = fem_mesh_fixture();
        let plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("bounded FEM Oersted source binding");
        let descriptor = plans[0]
            .fem_cpu_double
            .as_ref()
            .expect("executable FEM descriptor");
        assert!(descriptor.oersted_source_bound);
    }

    #[test]
    fn fem_reciprocal_oersted_resolves_combined_stage_callback() {
        let mut problem = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            model,
            coupling,
            definition: Some(charge),
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            panic!("charge fixture");
        };
        *model = CurrentTransportModelIR::MagnetoresistivePoisson;
        *coupling = TransportCouplingIR::Bidirectional;
        *solve_region = None;
        *conductivity_s_per_m = None;
        charge.materials[0].material.sigma_parallel_spm = Some(4.4e6);
        charge.materials[0].material.sigma_perpendicular_spm = Some(4.0e6);
        charge.materials[0].material.sigma_ahe_spm = Some(0.2e6);
        charge.solver.engine = "block_gmres".into();
        charge.solver.operator_version = FEM_M2_OPERATOR_VERSION.into();
        charge.solver.physical_residual_version = FEM_RESIDUAL_VERSION.into();
        problem.spin_transport_modules[0].constitutive_version = FEM_M2_CONSTITUTIVE_VERSION.into();
        problem.spin_transport_modules[0].solver.operator_version = FEM_M2_OPERATOR_VERSION.into();
        problem.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("oersted:charge".into()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "charge".into(),
            realization: None,
        });
        let (mesh, segments, parts) = fem_mesh_fixture();
        let plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("FEM reciprocal Oersted should resolve through the combined stage callback");
        let descriptor = plans[0].fem_cpu_double.as_ref().expect("FEM M2 descriptor");
        assert_eq!(
            descriptor.stage_coupling,
            FEM_STAGE_TRANSPORT_OERSTED_CALLBACK_POLICY
        );
        assert!(descriptor.torque_target.is_none());
    }

    #[test]
    fn resolves_bounded_fem_m2_to_reciprocal_descriptor_without_fallback() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.spin_transport_modules[0]
            .requested_execution
            .discretization = BackendTarget::Fem;
        let CurrentModuleIR::CurrentTransport {
            model,
            coupling,
            definition: Some(charge),
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            panic!("charge fixture");
        };
        *model = CurrentTransportModelIR::MagnetoresistivePoisson;
        *coupling = TransportCouplingIR::Bidirectional;
        *solve_region = None;
        *conductivity_s_per_m = None;
        let material = &mut charge.materials[0].material;
        material.sigma_parallel_spm = Some(4.4e6);
        material.sigma_perpendicular_spm = Some(4.0e6);
        material.sigma_ahe_spm = Some(0.2e6);
        charge.solver.engine = "block_gmres".into();
        charge.solver.operator_version = FEM_M2_OPERATOR_VERSION.into();
        charge.solver.physical_residual_version = FEM_RESIDUAL_VERSION.into();
        problem.spin_transport_modules[0].constitutive_version = FEM_M2_CONSTITUTIVE_VERSION.into();
        problem.spin_transport_modules[0].solver.operator_version = FEM_M2_OPERATOR_VERSION.into();
        problem.spin_torque_modules.clear();
        problem
            .validate()
            .expect("bounded FEM M2 fixture should satisfy canonical IR validation");

        let plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("bounded FEM M2 descriptor");
        let plan = &plans[0];
        assert_eq!(plan.resolved_coupling, TransportCouplingIR::Bidirectional);
        assert!(plan.fdm_cpu_double.is_none());
        let descriptor = plan
            .fem_cpu_double
            .as_ref()
            .expect("executable FEM M2 descriptor");
        let material = descriptor
            .reciprocal_material
            .as_ref()
            .expect("reciprocal material");
        assert_eq!(material.sigma_parallel_spm, 4.4e6);
        assert_eq!(material.sigma_perpendicular_spm, 4.0e6);
        assert_eq!(material.sigma_ahe_spm, 0.2e6);
        assert_eq!(
            descriptor.descriptor_schema,
            "fullmag.fem.spin_transport_descriptor.m2.v1"
        );
        assert_eq!(
            descriptor.validation_scope,
            "fem_cpu_double_conforming_h1_p1_reciprocal_m2"
        );
        assert!(plan
            .capabilities
            .contains(&"transport.spin.inverse_she".to_string()));
    }

    #[test]
    fn resolves_bounded_fem_m2_torque_to_stage_transport_callback() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.spin_transport_modules[0]
            .requested_execution
            .discretization = BackendTarget::Fem;
        let CurrentModuleIR::CurrentTransport {
            model,
            coupling,
            definition: Some(charge),
            solve_region,
            conductivity_s_per_m,
            ..
        } = &mut problem.current_modules[0]
        else {
            panic!("charge fixture");
        };
        *model = CurrentTransportModelIR::MagnetoresistivePoisson;
        *coupling = TransportCouplingIR::Bidirectional;
        *solve_region = None;
        *conductivity_s_per_m = None;
        let material = &mut charge.materials[0].material;
        material.sigma_parallel_spm = Some(4.4e6);
        material.sigma_perpendicular_spm = Some(4.0e6);
        material.sigma_ahe_spm = Some(0.2e6);
        charge.solver.engine = "block_gmres".into();
        charge.solver.operator_version = FEM_M2_OPERATOR_VERSION.into();
        charge.solver.physical_residual_version = FEM_RESIDUAL_VERSION.into();
        problem.spin_transport_modules[0].constitutive_version = FEM_M2_CONSTITUTIVE_VERSION.into();
        problem.spin_transport_modules[0].solver.operator_version = FEM_M2_OPERATOR_VERSION.into();
        problem
            .spin_torque_modules
            .push(SpinTorqueModuleIR::DriftDiffusionSpinTorque {
                schema_version: "drift_diffusion_spin_torque.v1".into(),
                id: "transport_torque".into(),
                solve_id: "spin".into(),
                target: RegionRefIR {
                    object_id: "strip".into(),
                    region_id: None,
                },
                formula_version: "transport_torque_angular_momentum.fullmag.v1".into(),
            });
        problem
            .validate()
            .expect("bounded FEM M2 torque fixture should satisfy canonical IR validation");

        let plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("bounded FEM M2 torque descriptor");
        let descriptor = plans[0]
            .fem_cpu_double
            .as_ref()
            .expect("executable FEM M2 torque descriptor");
        assert_eq!(
            descriptor.stage_coupling,
            FEM_STAGE_TRANSPORT_CALLBACK_POLICY
        );
        assert!(descriptor.torque_target.is_some());
        assert_eq!(
            descriptor.validation_scope,
            "fem_cpu_double_conforming_h1_p1_reciprocal_m2"
        );
    }

    #[test]
    fn fem_planning_omits_spin_transport_inactive_in_physics_graph() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.spin_transport_modules[0]
            .requested_execution
            .discretization = BackendTarget::Fem;
        problem.physics_graph = Some(serde_json::json!({
            "schema_version": "physics_graph.v1",
            "scene_revision": 1,
            "modules": [
                {
                    "id": "charge",
                    "kind": "current_transport",
                    "applies_to": [{"kind": "global"}],
                    "solve_domain": [],
                    "depends_on": [],
                    "activation": "active"
                },
                {
                    "id": "spin",
                    "kind": "spin_transport",
                    "applies_to": [{"kind": "global"}],
                    "solve_domain": [],
                    "depends_on": [],
                    "activation": "inactive"
                }
            ],
            "edges": []
        }));

        let plans = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect("an inactive FEM spin transport is omitted, not rejected");
        assert!(
            plans.is_empty(),
            "physics_graph activation must gate FEM spin transport exactly as on FDM"
        );
    }

    #[test]
    fn fem_boundary_partitions_require_coverage_and_reject_conflicts() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let resolve = |problem: &ProblemIR| {
            resolve_m1_fem_spin_transport(
                problem,
                &mesh,
                &segments,
                &parts,
                &[[0.0, 0.0, 1.0]; 8],
                8.0e5,
                2.211e5,
            )
        };

        let mut incomplete = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut incomplete.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.boundaries.pop();
        let error = resolve(&incomplete).expect_err("incomplete charge coverage must fail");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("face-exact ownership is incomplete")));

        let mut charge_conflict = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut charge_conflict.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.boundaries.push(ChargeBoundaryIR::Insulating {
            id: "conflict".into(),
            surfaces: vec![SurfaceRefIR {
                object_id: "strip".into(),
                surface_id: "bottom".into(),
                orientation: [0.0, 0.0, -1.0],
            }],
        });
        let error = resolve(&charge_conflict).expect_err("charge conflict must fail");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("conflicting FEM charge")));

        let mut spin_conflict = fem_problem();
        spin_conflict.spin_transport_modules[0].boundaries = vec![
            SpinBoundaryIR::SpinSink {
                id: "sink".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "strip".into(),
                    surface_id: "bottom".into(),
                    orientation: [0.0, 0.0, -1.0],
                }],
            },
            SpinBoundaryIR::SpinInsulating {
                id: "insulating".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "strip".into(),
                    surface_id: "bottom".into(),
                    orientation: [0.0, 0.0, -1.0],
                }],
            },
        ];
        let error = resolve(&spin_conflict).expect_err("spin conflict must fail");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("conflicting FEM spin")));

        let mut defaults = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut defaults.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.boundaries.clear();
        charge.gauge = ChargePotentialGaugeIR::ZeroMean;
        let plans = resolve(&defaults).expect("natural defaults should be explicit and complete");
        assert_eq!(
            plans[0].inserted_default_boundaries,
            [
                "charge:all_external_surfaces=insulating",
                "spin:all_external_surfaces=spin_insulating",
            ]
        );
        assert_eq!(
            plans[0]
                .fem_cpu_double
                .as_ref()
                .unwrap()
                .charge_insulating_boundaries[0]
                .boundary_attributes,
            [11, 12, 13, 14, 15, 16]
        );
    }

    #[test]
    fn fem_boundary_marker_lowering_requires_face_exact_assignment_ownership() {
        let (mut mesh, segments, parts) = fem_mesh_fixture();
        mesh.boundary_markers = vec![11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 16];
        let resolve = |problem: &ProblemIR| {
            resolve_m1_fem_spin_transport(
                problem,
                &mesh,
                &segments,
                &parts,
                &[[0.0, 0.0, 1.0]; 8],
                8.0e5,
                2.211e5,
            )
        };

        let mut partial_charge = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut partial_charge.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.boundaries.remove(1);
        let error = resolve(&partial_charge)
            .expect_err("one selected face must not silently expand to its shared marker");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("face-exact")));

        let mut legal_charge = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut legal_charge.current_modules[0]
        else {
            panic!("charge fixture");
        };
        let back = charge.boundaries.remove(1).surfaces()[0].clone();
        let ChargeBoundaryIR::VoltageElectrode { surfaces, .. } = &mut charge.boundaries[0] else {
            panic!("voltage fixture");
        };
        surfaces.push(back);
        resolve(&legal_charge).expect("one assignment may own every face of a shared marker");

        let mut partial_spin = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut partial_spin.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.boundaries.clear();
        charge.gauge = ChargePotentialGaugeIR::ZeroMean;
        partial_spin.spin_transport_modules[0].boundaries = vec![
            SpinBoundaryIR::SpinSink {
                id: "sink".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "strip".into(),
                    surface_id: "bottom".into(),
                    orientation: [0.0, 0.0, -1.0],
                }],
            },
            SpinBoundaryIR::SpinInsulating {
                id: "insulating".into(),
                surfaces: vec![
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "left".into(),
                        orientation: [-1.0, 0.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "front".into(),
                        orientation: [0.0, 1.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "right".into(),
                        orientation: [1.0, 0.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "top".into(),
                        orientation: [0.0, 0.0, 1.0],
                    },
                ],
            },
        ];
        let error = resolve(&partial_spin)
            .expect_err("spin selector must not silently expand to an unselected shared face");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("face-exact")));

        let back = SurfaceRefIR {
            object_id: "strip".into(),
            surface_id: "back".into(),
            orientation: [0.0, -1.0, 0.0],
        };
        let SpinBoundaryIR::SpinSink { surfaces, .. } =
            &mut partial_spin.spin_transport_modules[0].boundaries[0]
        else {
            panic!("spin sink fixture");
        };
        surfaces.push(back);
        resolve(&partial_spin).expect("one spin assignment may own every face of a shared marker");
    }

    #[test]
    fn fem_v1_rejects_incompatible_charge_and_spin_linear_policies() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut problem.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge.solver.linear.relative_tolerance = 1.0e-7;

        let error = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect_err("the v1 ABI has one linear policy and must not synthesize one");

        assert!(error
            .reasons
            .iter()
            .any(|reason| { reason.contains("identical charge and spin linear solver policies") }));
    }

    #[test]
    fn fem_v1_requires_strict_execution_mode() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        problem.spin_transport_modules[0]
            .requested_execution
            .execution_mode = ExecutionMode::Extended;

        let error = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect_err("FEM M1 v1 is strict-only");

        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("execution_mode=strict")));
    }

    #[test]
    fn oersted_binding_does_not_make_cpu_charge_or_spin_transport_a_gpu_solver() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "gpu"}),
        );
        problem.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("oersted:charge".into()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "charge".into(),
            realization: None,
        });
        let CurrentModuleIR::CurrentTransport { definition: Some(charge), .. } =
            &mut problem.current_modules[0] else { panic!("charge fixture") };
        charge.conservative_current_view = Some(cube_closed_current_view(&mesh));
        for assignment in &mut problem.spin_transport_modules[0].materials {
            assignment.material.polarization_p = 0.0;
            assignment.material.theta_sh = 0.0;
        }
        let resolve_spin = |p: &ProblemIR| {
            resolve_m1_fem_spin_transport(p, &mesh, &segments, &parts, &[[0.0, 0.0, 1.0]; 8], 8.0e5, 2.211e5)
        };
        problem.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Cpu;
        let split = resolve_spin(&problem).expect("explicit CPU source in a GPU RK study");
        assert_eq!(split[0].requested_execution.device, ExecutionDevice::Cpu);
        assert_eq!(split[0].resolved_device, ExecutionDevice::Cpu);
        problem.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
        let spin_error = resolve_spin(&problem).expect_err("no GPU conforming charge/spin solver");
        assert!(spin_error.reasons.iter().any(|reason| reason.contains("requested GPU")));
        problem.spin_transport_modules.clear();
        let charge_error = resolve_fem_charge_only_transport(&problem, &mesh, &segments, &parts, false)
            .expect_err("standalone charge follows the requested GPU study device");
        assert!(charge_error.reasons.iter().any(|reason| reason.contains("requested GPU")));
    }

    #[test]
    fn fem_gpu_transport_request_fails_closed_without_cpu_rebinding() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let mut problem = fem_problem();
        problem.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
        let requested_device = problem.spin_transport_modules[0].requested_execution.device;

        let error = resolve_m1_fem_spin_transport(
            &problem,
            &mesh,
            &segments,
            &parts,
            &[[0.0, 0.0, 1.0]; 8],
            8.0e5,
            2.211e5,
        )
        .expect_err("unqualified FEM GPU transport must be rejected");

        assert_eq!(requested_device, ExecutionDevice::Gpu);
        assert!(error.reasons.iter().any(|reason| {
            reason.contains("requested GPU") && reason.contains("cannot fall back silently")
        }));
    }

    #[test]
    fn fem_mapping_rejects_gpu_mixing_and_unimplemented_stage_coupling() {
        let (mesh, segments, parts) = fem_mesh_fixture();
        let assert_rejected = |problem: ProblemIR, needle: &str| {
            let error = resolve_m1_fem_spin_transport(
                &problem,
                &mesh,
                &segments,
                &parts,
                &[[0.0, 0.0, 1.0]; 8],
                8.0e5,
                2.211e5,
            )
            .expect_err("unsupported FEM lane must fail closed");
            assert!(
                error.reasons.iter().any(|reason| reason.contains(needle)),
                "{error:?}"
            );
        };

        let mut gpu = fem_problem();
        gpu.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
        assert_rejected(gpu, "GPU");

        let mut mixing = fem_problem();
        mixing.spin_transport_modules[0].interfaces = vec![SpinInterfaceIR::MixingConductance {
            normal_surface: None,
            ferromagnet_surface: None,
            id: "mix".into(),
            normal_to_ferromagnet: [1.0, 0.0, 0.0],
            normal_side: RegionRefIR {
                object_id: "strip".into(),
                region_id: None,
            },
            ferromagnet_side: RegionRefIR {
                object_id: "strip".into(),
                region_id: None,
            },
            g_up_spm2: 1.0,
            g_down_spm2: 1.0,
            g_r_spm2: 1.0,
            g_i_spm2: 0.0,
            g_sml_spm2: 0.0,
            spin_memory_loss: None,
            absorption: "full".into(),
            formula_version: "mixing.v1".into(),
        }];
        assert_rejected(mixing, "broken-H1");

        let mut coupled = fem_problem();
        coupled
            .spin_torque_modules
            .push(SpinTorqueModuleIR::DriftDiffusionSpinTorque {
                schema_version: "drift_diffusion_spin_torque.v1".into(),
                id: "torque".into(),
                solve_id: "spin".into(),
                target: RegionRefIR {
                    object_id: "strip".into(),
                    region_id: None,
                },
                formula_version: "transport_torque_angular_momentum.fullmag.v1".into(),
            });
        assert_rejected(coupled, "requires reciprocal FEM M2 stage transport");

        let mut transient = fem_problem();
        transient.spin_transport_modules[0].mode = SpinTransportModeIR::Transient;
        assert_rejected(transient, "steady mode only");

        let mut normal_current = fem_problem();
        let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut normal_current.current_modules[0]
        else {
            panic!("charge fixture");
        };
        charge
            .boundaries
            .push(ChargeBoundaryIR::NormalCurrentElectrode {
                id: "current".into(),
                surfaces: vec![],
                outward_current_density_apm2: 1.0,
            });
        assert_rejected(normal_current, "normal-current electrodes");

        let mut spin_flux = fem_problem();
        spin_flux.spin_transport_modules[0]
            .boundaries
            .push(SpinBoundaryIR::SpecifiedSpinFlux {
                id: "spin_flux".into(),
                surfaces: vec![
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "bottom".into(),
                        orientation: [0.0, 0.0, -1.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "back".into(),
                        orientation: [0.0, -1.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "left".into(),
                        orientation: [-1.0, 0.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "front".into(),
                        orientation: [0.0, 1.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "right".into(),
                        orientation: [1.0, 0.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "strip".into(),
                        surface_id: "top".into(),
                        orientation: [0.0, 0.0, 1.0],
                    },
                ],
                normal_spin_flux_apm2: [1.0, 0.0, 0.0],
            });
        assert_rejected(spin_flux, "specified spin flux");
    }

    fn valid_rt0_view_for_planner() -> (MeshIR, ResolvedFemConservativeCurrentViewIR) {
        let mesh = MeshIR::from_legacy_tet4(
            "rt0".into(),
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            vec![[0, 1, 2, 3]],
            vec![1],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            vec![1, 1, 1, 1],
            vec![],
            vec![],
            std::collections::HashMap::new(),
        );
        let identity = ConservativeCurrentIdentityIR {
            source_module_id: "drive".into(),
            source_state_revision: "state-1".into(),
            source_field_digest: "field-1".into(),
            conductivity_digest: "sigma-1".into(),
            mesh_revision: "mesh-1".into(),
            topology_revision: "topology-1".into(),
            geometry_digest: "geometry-1".into(),
            envelope_revision: "envelope-1".into(),
            envelope_digest: "envelope-digest-1".into(),
            evaluated_envelope_multiplier: 1.0,
            evaluation_time_s: 0.0,
            stage_identity: 1,
        };
        let boundary_faces = vec![
            ConservativeCurrentBoundaryFaceIR {
                face_vertex_ids: [10, 20, 30],
                role: ConservativeCurrentBoundaryRoleIR::SourceCut,
                circuit_id: Some("cut".into()),
            },
            ConservativeCurrentBoundaryFaceIR {
                face_vertex_ids: [10, 20, 40],
                role: ConservativeCurrentBoundaryRoleIR::SourceCut,
                circuit_id: Some("cut".into()),
            },
            ConservativeCurrentBoundaryFaceIR {
                face_vertex_ids: [10, 30, 40],
                role: ConservativeCurrentBoundaryRoleIR::InsulatingOuter,
                circuit_id: None,
            },
            ConservativeCurrentBoundaryFaceIR {
                face_vertex_ids: [20, 30, 40],
                role: ConservativeCurrentBoundaryRoleIR::InsulatingOuter,
                circuit_id: None,
            },
        ];
        let view = ResolvedFemConservativeCurrentViewIR {
            stable_vertex_ids: vec![10, 20, 30, 40],
            boundary_faces,
            identity: identity.clone(),
            pins: ConservativeCurrentPinsIR {
                required_source_state_revision: identity.source_state_revision.clone(),
                required_source_field_digest: identity.source_field_digest.clone(),
                required_mesh_revision: identity.mesh_revision.clone(),
                required_topology_revision: identity.topology_revision.clone(),
            },
            closure: ConservativeCurrentClosureIR::ClosedGeometry {
                operator_version: "fem_closed_current_geometry.v1".into(),
                revision: "closure-1".into(),
                digest: "closure-digest-1".into(),
                source_cuts: vec![ConservativeCurrentSourceCutIR {
                    id: "cut".into(),
                    translation_m: [1.0, 0.0, 0.0],
                    potential_drop_v: 0.1,
                    face_pairs: vec![ConservativeCurrentSourceCutFacePairIR {
                        minus_face_vertex_ids: [10, 20, 30],
                        plus_face_vertex_ids: [10, 20, 40],
                    }],
                }],
            },
            algebraic_relative_tolerance: 1.0e-10,
            physical_relative_gate: 1.0e-8,
            physical_absolute_gate_a: 1.0e-12,
            reference_mpi_gather_broadcast: false,
        };
        (mesh, view)
    }

    #[test]
    fn planner_accepts_complete_closed_geometry_rt0_view() {
        let (mesh, view) = valid_rt0_view_for_planner();
        let resolved = validate_conservative_current_view(
            Some(&view),
            "spin transport",
            "spin",
            "drive",
            &mesh,
            false,
        )
        .expect("valid RT0 view should lower");
        assert_eq!(resolved, Some(view));
    }

    #[test]
    fn closed_one_way_oersted_view_resolves_to_native_stage_callback() {
        let (mesh, view) = valid_rt0_view_for_planner();
        assert_eq!(
            resolve_fem_stage_coupling(false, true, Some(&view)),
            FEM_STAGE_OERSTED_CALLBACK_POLICY
        );
        assert_eq!(
            resolve_fem_stage_coupling(false, false, Some(&view)),
            "none"
        );
        assert_eq!(resolve_fem_stage_coupling(true, true, Some(&view)), "none");
        let mut external_lead = view;
        external_lead.closure = fullmag_ir::ConservativeCurrentClosureIR::ExternalLead {
            operator_version: "lead.v1".into(),
            revision: "lead-1".into(),
            digest: "lead-digest".into(),
            drive_id: "drive".into(),
            outer_electrode_potential_drop_v: 1.0,
            lead_mesh: mesh,
            lead_conductivity_spm_per_element: vec![],
            lead_stable_vertex_ids: vec![],
            interface_pairs: vec![],
            minus_outer_electrode_face_vertex_ids: vec![],
            plus_outer_electrode_face_vertex_ids: vec![],
            lead_conductivity_digest: "lead-sigma".into(),
        };
        assert_eq!(
            resolve_fem_stage_coupling(false, true, Some(&external_lead)),
            FEM_STAGE_OERSTED_CALLBACK_POLICY
        );
    }

    #[test]
    fn closed_one_way_oersted_stage_field_resolves_native_callback_policy() {
        let (_mesh, view) = valid_rt0_view_for_planner();
        assert_eq!(
            resolve_fem_stage_coupling_for_stage(false, true, Some(&view)),
            FEM_STAGE_OERSTED_CALLBACK_POLICY
        );
    }

    #[test]
    fn planner_rejects_duplicate_boundary_and_accepts_complete_external_lead_view() {
        let (mesh, mut view) = valid_rt0_view_for_planner();
        view.boundary_faces[1] = view.boundary_faces[0].clone();
        let duplicate = validate_conservative_current_view(
            Some(&view),
            "spin transport",
            "spin",
            "drive",
            &mesh,
            false,
        )
        .expect_err("duplicate boundary must fail closed");
        assert!(duplicate.join(" ").contains("duplicate"));

        let (mesh, mut same_face_view) = valid_rt0_view_for_planner();
        if let ConservativeCurrentClosureIR::ClosedGeometry { source_cuts, .. } =
            &mut same_face_view.closure
        {
            source_cuts[0].face_pairs[0].plus_face_vertex_ids =
                source_cuts[0].face_pairs[0].minus_face_vertex_ids;
        }
        let same_face = validate_conservative_current_view(
            Some(&same_face_view),
            "spin transport",
            "spin",
            "drive",
            &mesh,
            false,
        )
        .expect_err("source cut must pair distinct faces");
        assert!(same_face.join(" ").contains("distinct"));

        let (mesh, mut valid_view) = valid_rt0_view_for_planner();
        valid_view.boundary_faces[0].role = ConservativeCurrentBoundaryRoleIR::ClosureInterface;
        valid_view.boundary_faces[0].circuit_id = Some("lead-iface".into());
        view = valid_view;
        view.closure = ConservativeCurrentClosureIR::ExternalLead {
            operator_version: "fem_closed_current_extension.v1".into(),
            revision: "lead-1".into(),
            digest: "lead-digest".into(),
            drive_id: "drive".into(),
            outer_electrode_potential_drop_v: 0.1,
            lead_mesh: mesh.clone(),
            lead_conductivity_spm_per_element: vec![1.0],
            lead_stable_vertex_ids: vec![110, 120, 130, 140],
            interface_pairs: vec![([10, 20, 30], [110, 120, 130])],
            minus_outer_electrode_face_vertex_ids: vec![[110, 120, 140]],
            plus_outer_electrode_face_vertex_ids: vec![[110, 130, 140]],
            lead_conductivity_digest: "lead-sigma".into(),
        };
        validate_conservative_current_view(
            Some(&view),
            "spin transport",
            "spin",
            "drive",
            &mesh,
            false,
        )
        .expect("complete external lead must pass planner validation");
    }

    #[test]
    fn native_m1_v1_is_explicit_and_never_selected_from_auto() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);

        let automatic =
            resolve_spin_transport(&problem(ExecutionDevice::Cpu), BackendTarget::Fdm, &context)
                .expect("reference plan");
        assert_eq!(
            automatic[0].fdm_cpu_double.as_ref().unwrap().realization,
            FdmCpuTransportRealizationIR::RustReferenceV1
        );

        let mut native = problem(ExecutionDevice::Cpu);
        native.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        let resolved = resolve_spin_transport(&native, BackendTarget::Fdm, &context)
            .expect("explicit native M1 plan");
        assert_eq!(
            resolved[0].fdm_cpu_double.as_ref().unwrap().realization,
            FdmCpuTransportRealizationIR::NativeM1V1
        );
    }

    #[test]
    fn native_m1_v1_requires_enclosing_global_strict_mode() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);

        let mut extended = problem(ExecutionDevice::Cpu);
        extended.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        extended.validation_profile.execution_mode = ExecutionMode::Extended;
        let error = resolve_spin_transport(&extended, BackendTarget::Fdm, &context)
            .expect_err("global extended plus module strict must fail closed");
        let reason = error.reasons.join(" ");
        assert!(reason.contains("native_m1_v1"));
        assert!(reason.contains("enclosing execution mode must be strict"));
    }

    #[test]
    fn native_m1_v1_rejects_gpu_single_m2_and_m3_without_fallback() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);

        let mut gpu = problem(ExecutionDevice::Gpu);
        gpu.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        let gpu_error = resolve_spin_transport(&gpu, BackendTarget::Fdm, &context)
            .expect_err("native GPU must fail");
        let gpu_reasons = gpu_error.reasons.join(" ");
        assert!(
            gpu_reasons.contains("cannot fall back silently")
                || gpu_reasons.contains("explicit FDM/CPU/double/strict")
        );

        let mut reciprocal = reciprocal_problem(ExecutionDevice::Cpu);
        reciprocal.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        let m2_error = resolve_spin_transport(&reciprocal, BackendTarget::Fdm, &context)
            .expect_err("native M2 must fail");
        assert!(m2_error
            .reasons
            .join(" ")
            .contains("M2/M3 fallback is forbidden"));

        let mut single = problem(ExecutionDevice::Cpu);
        single.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        single.spin_transport_modules[0]
            .requested_execution
            .precision = ExecutionPrecision::Single;
        let single_error = resolve_spin_transport(&single, BackendTarget::Fdm, &context)
            .expect_err("native single precision must fail");
        assert!(single_error
            .reasons
            .join(" ")
            .contains("explicit FDM/CPU/double/strict"));

        let mut transient = problem(ExecutionDevice::Cpu);
        transient.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        transient.spin_transport_modules[0].mode = SpinTransportModeIR::Transient;
        let m3_error = resolve_spin_transport(&transient, BackendTarget::Fdm, &context)
            .expect_err("native M3 must fail");
        assert!(m3_error
            .reasons
            .join(" ")
            .contains("M2/M3 fallback is forbidden"));
    }

    #[test]
    fn native_m1_v1_rejects_sml_and_periodic_without_degradation() {
        let owners = ["strip"];
        let region_mask = [0];
        let magnetization = [[0.0, 0.0, 1.0]];
        let ms = [8.0e5];
        let region_ids = BTreeMap::new();
        let context = context(&owners, &region_mask, &magnetization, &ms, &region_ids);

        let mut sml = problem(ExecutionDevice::Cpu);
        sml.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        sml.spin_transport_modules[0].interfaces = vec![SpinInterfaceIR::MixingConductance {
            normal_surface: None,
            ferromagnet_surface: None,
            id: "sml".into(),
            normal_to_ferromagnet: [1.0, 0.0, 0.0],
            normal_side: RegionRefIR {
                object_id: "strip".into(),
                region_id: None,
            },
            ferromagnet_side: RegionRefIR {
                object_id: "strip".into(),
                region_id: None,
            },
            g_up_spm2: 2.0,
            g_down_spm2: 3.0,
            g_r_spm2: 4.0,
            g_i_spm2: 0.0,
            g_sml_spm2: 0.0,
            spin_memory_loss: Some(SpinMemoryLossReservoirIR {
                g_n_spm2: 2.0,
                g_f_spm2: 3.0,
                g_lattice_spm2: 4.0,
                formula_version: "sml_reservoir.fullmag.v2".into(),
            }),
            absorption: "full".into(),
            formula_version: "magnetoelectronic.fullmag.v2".into(),
        }];
        let sml_error = resolve_spin_transport(&sml, BackendTarget::Fdm, &context)
            .expect_err("native SML must fail");
        assert!(sml_error
            .reasons
            .join(" ")
            .contains("does not support SML and cannot degrade"));

        let mut periodic = problem(ExecutionDevice::Cpu);
        periodic.spin_transport_modules[0].solver.engine = "native_m1_v1".into();
        periodic.spin_transport_modules[0].boundaries = vec![SpinBoundaryIR::PeriodicSpin {
            id: "periodic-x".into(),
            minus_surface: SurfaceRefIR {
                object_id: "strip".into(),
                surface_id: "x_min".into(),
                orientation: [-1.0, 0.0, 0.0],
            },
            plus_surface: SurfaceRefIR {
                object_id: "strip".into(),
                surface_id: "x_max".into(),
                orientation: [1.0, 0.0, 0.0],
            },
            translation_m: [1.0, 0.0, 0.0],
        }];
        let periodic_error = resolve_spin_transport(&periodic, BackendTarget::Fdm, &context)
            .expect_err("native periodic spin boundary must fail");
        assert!(periodic_error
            .reasons
            .join(" ")
            .contains("does not support specified spin flux or periodic"));
    }

    #[test]
    fn specified_current_density_resolves_exact_external_faces_with_area_and_sign() {
        let boundaries = vec![ResolvedChargeBoundaryFaceIR {
            source_id: "drive-x-min".into(),
            face: StructuredBoundaryFaceIR::XMin,
            condition: ResolvedChargeBoundaryConditionIR::OutwardNormalCurrentDensity {
                current_density_apm2: -7.0,
            },
        }];
        let faces = resolve_specified_current_faces(
            &boundaries,
            &[true, true, true, true],
            [2, 2, 1],
            [2.0, 3.0, 5.0],
        )
        .expect("exact active x-min faces");
        assert_eq!(faces.len(), 2);
        assert_eq!(faces[0].axis, 0);
        assert_eq!(faces[0].face_index, 0);
        assert_eq!(faces[0].adjacent_cell, 0);
        assert_eq!(faces[1].face_index, 3);
        assert_eq!(faces[1].adjacent_cell, 2);
        assert_eq!(faces[0].outward_normal_sign, -1);
        assert_eq!(faces[0].area_m2, 15.0);
        assert_eq!(faces[0].outward_current_density_apm2, -7.0);

        let partial = resolve_specified_current_faces(
            &boundaries,
            &[true, true, false, true],
            [2, 2, 1],
            [2.0, 3.0, 5.0],
        )
        .expect_err("every selected external face must have an active adjacent cell");
        let reason = partial.join(" ");
        assert!(reason.contains("drive-x-min"));
        assert!(reason.contains("face index 3"));
        assert!(reason.contains("adjacent cell 2"));

        let empty =
            resolve_specified_current_faces(&boundaries, &[false; 4], [2, 2, 1], [2.0, 3.0, 5.0])
                .expect_err("empty current scope must fail closed at the first selected face");
        let reason = empty.join(" ");
        assert!(reason.contains("drive-x-min"));
        assert!(reason.contains("face index 0"));
        assert!(reason.contains("adjacent cell 0"));
    }

    fn tier2_nm_fm_split_fixture(
        unsplit: bool,
    ) -> (
        ProblemIR,
        MeshIR,
        Vec<FemObjectSegmentIR>,
        Vec<FemMeshPartIR>,
        MixedLayerTopologyCertificateV3IR,
    ) {
        let lx = 8.0e-9;
        let ly = 8.0e-9;
        let l1 = 4.0e-9;
        let l2 = 4.0e-9;
        let tri_pts = |z: f64| -> Vec<[f64; 3]> {
            vec![
                [0.0, 0.0, z],
                [lx, 0.0, z],
                [lx, ly, z],
                [0.0, ly, z],
            ]
        };
        let mut nodes = Vec::new();
        nodes.extend(tri_pts(0.0)); // 0..3 pt bottom
        nodes.extend(tri_pts(l1)); // 4..7 pt top (minus)
        if !unsplit {
            nodes.extend(tri_pts(l1)); // 8..11 fm bottom (plus)
        }
        let fm_bot = if unsplit { 4u32 } else { 8u32 };
        let fm_top = fm_bot + 4;
        nodes.extend(tri_pts(l1 + l2)); // fm top

        let cells = FemConnectivityIR {
            types: vec![FemCellTypeIR::Prism6; 4],
            offsets: vec![0, 6, 12, 18, 24],
            nodes: vec![
                // pt elements 0, 1
                0, 1, 2, 4, 5, 6,
                0, 2, 3, 4, 6, 7,
                // fm elements 2, 3
                fm_bot + 0, fm_bot + 1, fm_bot + 2, fm_top + 0, fm_top + 1, fm_top + 2,
                fm_bot + 0, fm_bot + 2, fm_bot + 3, fm_top + 0, fm_top + 2, fm_top + 3,
            ],
            global_ordinals: vec![0, 1, 2, 3],
            mesh_parts: vec![],
        };

        let mut facet_types = Vec::new();
        let mut facet_roles = Vec::new();
        let mut facet_offsets = Vec::new();
        let mut facet_nodes = Vec::new();
        let mut boundary_markers = Vec::new();
        let mut push_facet =
            |ftype: FemFacetTypeIR, role: FemFacetRoleIR, marker: u32, n: &[u32]| {
                facet_types.push(ftype);
                facet_roles.push(role);
                facet_offsets.push(facet_nodes.len() as u32);
                facet_nodes.extend_from_slice(n);
                boundary_markers.push(marker);
            };
        // 0..1: pt bottom (marker 1)
        push_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, 1, &[0, 2, 1]);
        push_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, 1, &[0, 3, 2]);
        // 2..3: pt top minus interface (marker 102)
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            102,
            &[4, 5, 6],
        );
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            102,
            &[4, 6, 7],
        );
        // 4..5: fm bottom plus interface (marker 103)
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            103,
            &[fm_bot, fm_bot + 1, fm_bot + 2],
        );
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            103,
            &[fm_bot, fm_bot + 2, fm_bot + 3],
        );
        // 6..7: fm top (marker 2)
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            2,
            &[fm_top, fm_top + 1, fm_top + 2],
        );
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            2,
            &[fm_top, fm_top + 2, fm_top + 3],
        );
        // 8..11: pt sidewalls (marker 3)
        push_facet(FemFacetTypeIR::Quad4, FemFacetRoleIR::Exterior, 3, &[0, 1, 5, 4]);
        push_facet(FemFacetTypeIR::Quad4, FemFacetRoleIR::Exterior, 3, &[1, 2, 6, 5]);
        push_facet(FemFacetTypeIR::Quad4, FemFacetRoleIR::Exterior, 3, &[2, 3, 7, 6]);
        push_facet(FemFacetTypeIR::Quad4, FemFacetRoleIR::Exterior, 3, &[3, 0, 4, 7]);
        // 12..15: fm sidewalls (marker 3)
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            3,
            &[fm_bot, fm_bot + 1, fm_top + 1, fm_top],
        );
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            3,
            &[fm_bot + 1, fm_bot + 2, fm_top + 2, fm_top + 1],
        );
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            3,
            &[fm_bot + 2, fm_bot + 3, fm_top + 3, fm_top + 2],
        );
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            3,
            &[fm_bot + 3, fm_bot, fm_top, fm_top + 3],
        );
        facet_offsets.push(facet_nodes.len() as u32);
        let facet_count = facet_types.len();

        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "tier2-nm-fm-split".into(),
            nodes,
            cells,
            element_markers: vec![1, 1, 2, 2],
            facets: FemFacetConnectivityIR {
                global_ordinals: (0..facet_count as u64).collect(),
                types: facet_types,
                roles: facet_roles,
                offsets: facet_offsets,
                nodes: facet_nodes,
            },
            boundary_markers,
            periodic_boundary_pairs: vec![],
            periodic_node_pairs: vec![],
            per_domain_quality: Default::default(),
        };

        let object_segments = vec![
            FemObjectSegmentIR {
                object_id: "pt".into(),
                geometry_id: None,
                node_start: 0,
                node_count: 8,
                element_start: 0,
                element_count: 2,
                boundary_face_start: 0,
                boundary_face_count: 12,
            },
            FemObjectSegmentIR {
                object_id: "fm".into(),
                geometry_id: None,
                node_start: fm_bot,
                node_count: 8,
                element_start: 2,
                element_count: 2,
                boundary_face_start: 4,
                boundary_face_count: 12,
            },
        ];

        let mesh_parts = vec![
            FemMeshPartIR {
                id: "pt".into(),
                label: "pt".into(),
                role: FemMeshPartRole::Conductor,
                object_id: Some("pt".into()),
                geometry_id: None,
                material_id: None,
                element_selector: FemMeshPartSelector::ElementRange { start: 0, count: 2 },
                boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange { start: 0, count: 12 },
                node_selector: FemMeshPartSelector::NodeRange { start: 0, count: 8 },
                boundary_face_indices: vec![0, 1, 8, 9, 10, 11],
                node_indices: (0..8).collect(),
                facet_global_ordinals: vec![],
                bounds_min: Some([0.0, 0.0, 0.0]),
                bounds_max: Some([lx, ly, l1]),
                parent_id: None,
            },
            FemMeshPartIR {
                id: "fm".into(),
                label: "fm".into(),
                role: FemMeshPartRole::MagneticObject,
                object_id: Some("fm".into()),
                geometry_id: None,
                material_id: None,
                element_selector: FemMeshPartSelector::ElementRange { start: 2, count: 2 },
                boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange { start: 4, count: 12 },
                node_selector: FemMeshPartSelector::NodeRange { start: fm_bot, count: 8 },
                boundary_face_indices: vec![6, 7, 12, 13, 14, 15],
                node_indices: (fm_bot..(fm_top + 4)).collect(),
                facet_global_ordinals: vec![],
                bounds_min: Some([0.0, 0.0, l1]),
                bounds_max: Some([lx, ly, l1 + l2]),
                parent_id: None,
            },
        ];

        let area = 0.5 * lx * ly;
        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nod_fm = mixed_v3_node_order_digest(&(fm_bot..(fm_top + 4)).collect());
        let eod_fm = mixed_v3_element_order_digest(&[2, 3]);
        let mut iface = InterfaceMarkerV3IR {
            marker_name: "Gamma_pt_fm".into(),
            minus_facet_marker: 102,
            plus_facet_marker: Some(103),
            minus_object_id: "pt".into(),
            plus_object_id: Some("fm".into()),
            unit_normal: [0.0, 0.0, 1.0],
            pairing_kind: "split_coincident_pair".into(),
            facet_count: 2,
            area_m2: lx * ly,
            max_in_plane_offset_m: 0.0,
            facet_pairs: vec![
                InterfaceFacetPairV3IR {
                    minus_facet_global_ordinal: 2,
                    plus_facet_global_ordinal: 4,
                    minus_nodes: [4, 5, 6],
                    plus_nodes: [fm_bot, fm_bot + 1, fm_bot + 2],
                    area_m2: area,
                },
                InterfaceFacetPairV3IR {
                    minus_facet_global_ordinal: 3,
                    plus_facet_global_ordinal: 5,
                    minus_nodes: [4, 6, 7],
                    plus_nodes: [fm_bot, fm_bot + 2, fm_bot + 3],
                    area_m2: area,
                },
            ],
            single_sided_facets: vec![],
            interface_topology_digest: String::new(),
        };
        iface.interface_topology_digest = mixed_v3_interface_marker_digest(&iface).unwrap();

        let mut field_fm = BodyMaterialFieldV3IR {
            object_id: "fm".into(),
            field_basis: "element_dg0".into(),
            coefficient_domains: vec![
                "Ms".into(),
                "Aex".into(),
                "alpha".into(),
                "Ku1".into(),
                "anisotropy_axis".into(),
            ],
            air_interpolation_policy: "forbidden".into(),
            cross_body_interpolation_policy: "forbidden".into(),
            node_order_digest: nod_fm.clone(),
            element_order_digest: eod_fm.clone(),
            field_digest: String::new(),
            values: BTreeMap::from([
                ("Ms".into(), serde_json::json!(1.0e6)),
                ("Aex".into(), serde_json::json!(1.5e-11)),
                ("alpha".into(), serde_json::json!(0.02)),
                ("Ku1".into(), serde_json::json!(0.0)),
                ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
            ]),
        };
        field_fm.field_digest =
            mixed_v3_body_material_field_digest(&field_fm, "v3", &topo, 2, 2).unwrap();

        let mut cert = MixedLayerTopologyCertificateV3IR {
            schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.into(),
            certificate_status: "accepted".into(),
            magnetic_regions: vec![MagneticRegionV3IR {
                object_id: "fm".into(),
                body_marker: 2,
                material_marker: 2,
                geometry_kind: "box".into(),
                frustum_radii_m: None,
                material_basis: "element_dg0".into(),
                cell_family_counts: BTreeMap::from([("prism6".into(), 2)]),
                node_count: 8,
                element_count: 2,
                volume_m3: lx * ly * l2,
                node_order_digest: nod_fm.clone(),
                element_order_digest: eod_fm,
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".into(),
                    sweep_direction_resolved: "z".into(),
                    requested_layer_count: 1,
                    realized_layer_count: 1,
                    magnetic_plane_coordinates_m: vec![l1, l1 + l2],
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".into(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_fm,
                }),
            }],
            spacer_regions: vec![],
            body_separation_pairs: vec![],
            interface_markers: vec![iface],
            body_material_fields: vec![field_fm],
            scalar_potential_tie_pairs: vec![],
            scalar_potential_tie_pairs_digest: None,
            requested_algorithm_3d: 1,
            transition_algorithm_3d: 1,
            tetrahedral_algorithm_3d: 1,
            optimizer: None,
            optimizer_iterations: 0,
            requested_sweep_direction: "z".into(),
            resolved_sweep_direction: "z".into(),
            transition_shell_thickness_m: 0.0,
            transition_shell_interface_tri3_count: 0,
            interface_marker: 10,
            outer_boundary_marker: 3,
            magnetic_bounds_min_m: [0.0, 0.0, l1],
            magnetic_bounds_max_m: [lx, ly, l1 + l2],
            airbox_bounds_min_m: [0.0, 0.0, l1],
            airbox_bounds_max_m: [lx, ly, l1 + l2],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            jacobian_minima_m3_by_family: BTreeMap::new(),
            quality_metric: MIXED_V3_QUALITY_METRIC.into(),
            scaled_jacobian_minima_by_family: BTreeMap::new(),
            scaled_jacobian_p05_by_family: BTreeMap::new(),
            magnetic_volume_m3: lx * ly * l2,
            expected_magnetic_volume_m3: lx * ly * l2,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: 0.0,
            shared_domain_volume_m3: lx * ly * l2,
            expected_shared_domain_volume_m3: lx * ly * l2,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            deterministic_inputs: mixed_v3_deterministic_inputs(
                MIXED_V3_STRATEGY_BODY_ONLY,
                1,
                1,
                1,
                None,
                0,
            ),
            fallbacks_triggered: vec![],
            topology_fingerprint_version: "v3".into(),
            topology_fingerprint: topo,
            certificate_digest: String::new(),
            gmsh_version: MIXED_V3_GMSH_VERSION.into(),
            strategy: MIXED_V3_STRATEGY_BODY_ONLY.into(),
            effective_gmsh_thread_count: 1,
            cell_family_counts_by_marker: BTreeMap::new(),
            cell_family_counts_by_part: BTreeMap::new(),
            facet_family_counts_by_role_marker: BTreeMap::new(),
        };
        cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();

        let mut prob = fem_problem();
        let pt_reg = RegionRefIR {
            object_id: "pt".into(),
            region_id: None,
        };
        let fm_reg = RegionRefIR {
            object_id: "fm".into(),
            region_id: None,
        };
        let sidewalls: Vec<SurfaceRefIR> = ["left", "right", "front", "back"]
            .into_iter()
            .flat_map(|s| {
                [
                    SurfaceRefIR {
                        object_id: "pt".into(),
                        surface_id: s.into(),
                        orientation: [1.0, 0.0, 0.0],
                    },
                    SurfaceRefIR {
                        object_id: "fm".into(),
                        surface_id: s.into(),
                        orientation: [1.0, 0.0, 0.0],
                    },
                ]
            })
            .collect();

        let CurrentModuleIR::CurrentTransport {
            model,
            coupling,
            solve_region,
            conductivity_s_per_m,
            definition: Some(charge),
            ..
        } = &mut prob.current_modules[0]
        else {
            unreachable!()
        };
        *model = CurrentTransportModelIR::MagnetoresistivePoisson;
        *coupling = TransportCouplingIR::Bidirectional;
        *solve_region = None;
        *conductivity_s_per_m = None;
        charge.domain = vec![pt_reg.clone(), fm_reg.clone()];
        charge.materials = vec![
            ChargeTransportMaterialAssignmentIR {
                region: pt_reg.clone(),
                material: ChargeTransportMaterialIR {
                    sigma_spm: 5.0e6,
                    sigma_parallel_spm: Some(5.0e6),
                    sigma_perpendicular_spm: Some(5.0e6),
                    sigma_ahe_spm: Some(0.0),
                },
            },
            ChargeTransportMaterialAssignmentIR {
                region: fm_reg.clone(),
                material: ChargeTransportMaterialIR {
                    sigma_spm: 2.0e6,
                    sigma_parallel_spm: Some(2.2e6),
                    sigma_perpendicular_spm: Some(1.9e6),
                    sigma_ahe_spm: Some(5.0e4),
                },
            },
        ];
        charge.boundaries = vec![
            ChargeBoundaryIR::VoltageElectrode {
                id: "drive".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "pt".into(),
                    surface_id: "bottom".into(),
                    orientation: [0.0, 0.0, -1.0],
                }],
                potential_v: 0.2,
            },
            ChargeBoundaryIR::VoltageElectrode {
                id: "ground".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "fm".into(),
                    surface_id: "top".into(),
                    orientation: [0.0, 0.0, 1.0],
                }],
                potential_v: 0.0,
            },
            ChargeBoundaryIR::Insulating {
                id: "sidewalls".into(),
                surfaces: sidewalls.clone(),
            },
        ];
        charge.solver.operator_version = FEM_TIER2_BROKEN_H1_OPERATOR_VERSION.into();
        charge.solver.physical_residual_version = FEM_RESIDUAL_VERSION.into();

        let spin = &mut prob.spin_transport_modules[0];
        spin.domain = vec![pt_reg.clone(), fm_reg.clone()];
        spin.constitutive_version = FEM_M2_CONSTITUTIVE_VERSION.into();
        spin.solver.engine = "auto".into();
        spin.solver.operator_version = FEM_TIER2_BROKEN_H1_OPERATOR_VERSION.into();
        spin.solver.physical_residual_version = FEM_RESIDUAL_VERSION.into();
        spin.materials = vec![
            SpinTransportMaterialAssignmentIR {
                region: pt_reg,
                material: SpinTransportMaterialIR {
                    sigma_s_spm: 4.0e6,
                    polarization_p: 0.0,
                    theta_sh: 0.12,
                    lambda_sf_m: 1.2e-8,
                    lambda_j_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                    lambda_phi_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                    spin_capacitance_as_per_v_m3: None,
                    capacitance_formula_version: None,
                    density_of_states_per_spin_j_inv_m3: None,
                },
            },
            SpinTransportMaterialAssignmentIR {
                region: fm_reg.clone(),
                material: SpinTransportMaterialIR {
                    sigma_s_spm: 1.6e6,
                    polarization_p: 0.45,
                    theta_sh: 0.02,
                    lambda_sf_m: 1.0e-8,
                    lambda_j_m: ReactionLengthIR::Enabled(2.0e-9),
                    lambda_phi_m: ReactionLengthIR::Enabled(1.5e-9),
                    spin_capacitance_as_per_v_m3: None,
                    capacitance_formula_version: None,
                    density_of_states_per_spin_j_inv_m3: None,
                },
            },
        ];
        spin.boundaries = vec![
            SpinBoundaryIR::SpinSink {
                id: "contacts".into(),
                surfaces: vec![
                    SurfaceRefIR {
                        object_id: "pt".into(),
                        surface_id: "bottom".into(),
                        orientation: [0.0, 0.0, -1.0],
                    },
                    SurfaceRefIR {
                        object_id: "fm".into(),
                        surface_id: "top".into(),
                        orientation: [0.0, 0.0, 1.0],
                    },
                ],
            },
            SpinBoundaryIR::SpinInsulating {
                id: "sidewalls".into(),
                surfaces: sidewalls,
            },
        ];
        spin.interfaces = vec![SpinInterfaceIR::MixingConductance {
            id: "pt_fm".into(),
            normal_side: RegionRefIR {
                object_id: "pt".into(),
                region_id: None,
            },
            ferromagnet_side: RegionRefIR {
                object_id: "fm".into(),
                region_id: None,
            },
            normal_surface: Some(SurfaceRefIR {
                object_id: "pt".into(),
                surface_id: "top".into(),
                orientation: [0.0, 0.0, 1.0],
            }),
            ferromagnet_surface: Some(SurfaceRefIR {
                object_id: "fm".into(),
                surface_id: "bottom".into(),
                orientation: [0.0, 0.0, -1.0],
            }),
            normal_to_ferromagnet: [0.0, 0.0, 1.0],
            g_up_spm2: 1.8e14,
            g_down_spm2: 0.6e14,
            g_r_spm2: 4.2e14,
            g_i_spm2: 0.7e14,
            g_sml_spm2: 0.0,
            spin_memory_loss: Some(SpinMemoryLossReservoirIR {
                g_n_spm2: 1.2e14,
                g_f_spm2: 0.9e14,
                g_lattice_spm2: 0.8e14,
                formula_version: "sml_reservoir.fullmag.v2".into(),
            }),
            absorption: "full".into(),
            formula_version: "magnetoelectronic.fullmag.v2".into(),
        }];
        prob.spin_torque_modules = vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            schema_version: "drift_diffusion_spin_torque.v1".into(),
            id: "t2_torque".into(),
            solve_id: "spin".into(),
            target: fm_reg,
            formula_version: "transport_torque_angular_momentum.fullmag.v1".into(),
        }];
        (prob, mesh, object_segments, mesh_parts, cert)
    }

    #[test]
    fn tier2_broken_h1_resolves_cpu_gpu_auto_and_fail_closed_gates() {
        let (base_prob, mesh, segments, parts, cert) = tier2_nm_fm_split_fixture(false);
        let init_m = vec![[0.0, 0.0, 1.0]; mesh.nodes.len()];
        let ms_elem = vec![0.0, 0.0, 1.0e6, 1.0e6];

        // CPU
        let mut p_cpu = base_prob.clone();
        p_cpu.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Cpu;
        let resolved_cpu = resolve_m1_fem_spin_transport_with_cert(
            &p_cpu,
            &mesh,
            &segments,
            &parts,
            &init_m,
            1.0e6,
            2.211e5,
            Some(&cert),
            Some(&ms_elem),
        )
        .expect("Tier-2 CPU resolution");
        assert!(resolved_cpu[0].fem_cpu_double.is_none());
        assert_eq!(resolved_cpu[0].resolved_device, ExecutionDevice::Cpu);
        let t2_cpu = resolved_cpu[0]
            .fem_tier2_broken_h1
            .as_ref()
            .expect("fem_tier2_broken_h1 descriptor");
        assert_eq!(t2_cpu.resolved_solver, "fem_charge_spin_broken_h1_sparse_cpu_v1");
        assert!(t2_cpu.apply_torque_in_rk);
        assert_eq!(t2_cpu.mixing_interfaces.len(), 1);
        assert!(t2_cpu.mixing_interfaces[0].spin_memory_loss.is_some());

        // GPU
        let mut p_gpu = base_prob.clone();
        p_gpu.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
        let resolved_gpu = resolve_m1_fem_spin_transport_with_cert(
            &p_gpu,
            &mesh,
            &segments,
            &parts,
            &init_m,
            1.0e6,
            2.211e5,
            Some(&cert),
            Some(&ms_elem),
        )
        .expect("Tier-2 GPU resolution");
        assert_eq!(resolved_gpu[0].resolved_device, ExecutionDevice::Gpu);
        assert_eq!(
            resolved_gpu[0].fem_tier2_broken_h1.as_ref().unwrap().resolved_solver,
            "fem_charge_spin_broken_h1_cudss_cuda_v1"
        );

        // Auto -> Cpu by default, Auto -> Gpu when runtime override requests GPU
        let mut p_auto = base_prob.clone();
        p_auto.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Auto;
        let r_auto_cpu = resolve_m1_fem_spin_transport_with_cert(
            &p_auto, &mesh, &segments, &parts, &init_m, 1.0e6, 2.211e5, Some(&cert), Some(&ms_elem),
        )
        .expect("Tier-2 Auto->CPU");
        assert_eq!(r_auto_cpu[0].resolved_device, ExecutionDevice::Cpu);
        p_auto.problem_meta.runtime_metadata.insert(
            "runtime_device_override".into(),
            serde_json::json!({"device": "gpu", "source": "managed_launcher"}),
        );
        let r_auto_gpu = resolve_m1_fem_spin_transport_with_cert(
            &p_auto, &mesh, &segments, &parts, &init_m, 1.0e6, 2.211e5, Some(&cert), Some(&ms_elem),
        )
        .expect("Tier-2 Auto->GPU");
        assert_eq!(r_auto_gpu[0].resolved_device, ExecutionDevice::Gpu);

        // Shared single outer_boundary_marker across all Exterior facets (cert_v3 Gmsh style)
        let mut mesh_shared = mesh.clone();
        for (idx, role) in mesh_shared.facets.roles.iter().enumerate() {
            if *role == FemFacetRoleIR::Exterior {
                mesh_shared.boundary_markers[idx] = 3;
            }
        }
        let resolved_shared = resolve_m1_fem_spin_transport_with_cert(
            &p_cpu,
            &mesh_shared,
            &segments,
            &parts,
            &init_m,
            1.0e6,
            2.211e5,
            Some(&cert),
            Some(&ms_elem),
        )
        .expect("Tier-2 must resolve when all Exterior facets share one outer_boundary_marker");
        let t2_shared = resolved_shared[0]
            .fem_tier2_broken_h1
            .as_ref()
            .expect("shared outer marker tier2 descriptor");
        assert_eq!(t2_shared.charge_dirichlet_nodes, vec![0, 1, 2, 3, 12, 13, 14, 15]);
        assert_eq!(t2_shared.spin_dirichlet_nodes, vec![0, 1, 2, 3, 12, 13, 14, 15]);

        // Conflicting VoltageElectrode on the same external face still fails
        let mut bad_face_conflict = p_cpu.clone();
        if let CurrentModuleIR::CurrentTransport {
            definition: Some(charge),
            ..
        } = &mut bad_face_conflict.current_modules[0]
        {
            charge.boundaries.push(ChargeBoundaryIR::VoltageElectrode {
                id: "drive_conflict".into(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "pt".into(),
                    surface_id: "bottom".into(),
                    orientation: [0.0, 0.0, -1.0],
                }],
                potential_v: 0.1,
            });
        }
        let err_conflict = resolve_m1_fem_spin_transport_with_cert(
            &bad_face_conflict,
            &mesh_shared,
            &segments,
            &parts,
            &init_m,
            1.0e6,
            2.211e5,
            Some(&cert),
            Some(&ms_elem),
        )
        .expect_err("overlapping charge BCs on the same external face must fail");
        assert!(err_conflict
            .reasons
            .join(" ")
            .contains("conflicting FEM Tier-2 charge boundary assignments"));

        // Reject legacy g_sml_Spm2 != 0
        let mut bad_legacy_sml = base_prob.clone();
        if let SpinInterfaceIR::MixingConductance { g_sml_spm2, .. } =
            &mut bad_legacy_sml.spin_transport_modules[0].interfaces[0]
        {
            *g_sml_spm2 = 1.0e13;
        }
        let err = resolve_m1_fem_spin_transport_with_cert(
            &bad_legacy_sml, &mesh, &segments, &parts, &init_m, 1.0e6, 2.211e5, Some(&cert), Some(&ms_elem),
        )
        .expect_err("legacy g_sml_Spm2 must fail");
        assert!(err.reasons.join(" ").contains("sml_reservoir.fullmag.v2"));

        // Reject SML g_lattice <= 0
        let mut bad_lat = base_prob.clone();
        if let SpinInterfaceIR::MixingConductance {
            spin_memory_loss: Some(sml),
            ..
        } = &mut bad_lat.spin_transport_modules[0].interfaces[0]
        {
            sml.g_lattice_spm2 = 0.0;
        }
        assert!(resolve_m1_fem_spin_transport_with_cert(
            &bad_lat, &mesh, &segments, &parts, &init_m, 1.0e6, 2.211e5, Some(&cert), Some(&ms_elem),
        )
        .is_err());

        // Reject Schur complement violation
        let mut bad_schur = base_prob.clone();
        bad_schur.spin_transport_modules[0].materials[1].material.polarization_p = 0.99;
        let err_schur = resolve_m1_fem_spin_transport_with_cert(
            &bad_schur, &mesh, &segments, &parts, &init_m, 1.0e6, 2.211e5, Some(&cert), Some(&ms_elem),
        )
        .expect_err("Schur violation must fail");
        assert!(err_schur.reasons.join(" ").contains("Schur complement"));

        // Reject missing cert_v3 & unsplit shared interface nodes
        assert!(resolve_m1_fem_spin_transport_with_cert(
            &base_prob, &mesh, &segments, &parts, &init_m, 1.0e6, 2.211e5, None, Some(&ms_elem),
        )
        .is_err());
        let (_p_unsplit, mesh_u, seg_u, parts_u, cert_u) = tier2_nm_fm_split_fixture(true);
        let init_u = vec![[0.0, 0.0, 1.0]; mesh_u.nodes.len()];
        assert!(resolve_m1_fem_spin_transport_with_cert(
            &base_prob, &mesh_u, &seg_u, &parts_u, &init_u, 1.0e6, 2.211e5, Some(&cert_u), Some(&ms_elem),
        )
        .is_err());
    }

    #[test]
    fn tier2_tunnel_barrier_2a_and_2b_resolve_polarized_and_insulating() {
        for (is_2b, polarized) in [
            (false, true),
            (false, false),
            (true, true),
            (true, false),
        ] {
            let (mut prob, mut mesh, mut segments, mut parts, _cert) =
                tier2_nm_fm_split_fixture(false);
            let lx = 8.0e-9;
            let ly = 8.0e-9;
            let l1 = 4.0e-9;
            let l2 = 4.0e-9;
            let t_b = 1.0e-9;
            let area = 0.5 * lx * ly;
            if is_2b {
                // Convert middle layer into 2B volumetric barrier elements (elems 2..4 -> marker 0 TransitionAir, pt: 0..2, fm: 4..6)
                mesh.nodes = vec![
                    [0.0, 0.0, 0.0], [lx, 0.0, 0.0], [lx, ly, 0.0], [0.0, ly, 0.0],
                    [0.0, 0.0, l1], [lx, 0.0, l1], [lx, ly, l1], [0.0, ly, l1],
                    [0.0, 0.0, l1 + t_b], [lx, 0.0, l1 + t_b], [lx, ly, l1 + t_b], [0.0, ly, l1 + t_b],
                    [0.0, 0.0, l1 + t_b + l2], [lx, 0.0, l1 + t_b + l2], [lx, ly, l1 + t_b + l2], [0.0, ly, l1 + t_b + l2],
                ];
                mesh.cells = FemConnectivityIR {
                    types: vec![FemCellTypeIR::Prism6; 6],
                    offsets: vec![0, 6, 12, 18, 24, 30, 36],
                    nodes: vec![
                        0, 1, 2, 4, 5, 6,
                        0, 2, 3, 4, 6, 7,
                        4, 5, 6, 8, 9, 10,
                        4, 6, 7, 8, 10, 11,
                        8, 9, 10, 12, 13, 14,
                        8, 10, 11, 12, 14, 15,
                    ],
                    global_ordinals: (0..6).collect(),
                    mesh_parts: vec![
                        FemCellMeshPartIR::Magnetic,
                        FemCellMeshPartIR::Magnetic,
                        FemCellMeshPartIR::TransitionAir,
                        FemCellMeshPartIR::TransitionAir,
                        FemCellMeshPartIR::Magnetic,
                        FemCellMeshPartIR::Magnetic,
                    ],
                };
                mesh.element_markers = vec![1, 1, 0, 0, 2, 2];
                let mut f_types = vec![
                    FemFacetTypeIR::Tri3, FemFacetTypeIR::Tri3,
                    FemFacetTypeIR::Tri3, FemFacetTypeIR::Tri3,
                    FemFacetTypeIR::Tri3, FemFacetTypeIR::Tri3,
                    FemFacetTypeIR::Tri3, FemFacetTypeIR::Tri3,
                ];
                let mut f_roles = vec![
                    FemFacetRoleIR::Exterior, FemFacetRoleIR::Exterior,
                    FemFacetRoleIR::MaterialInterface, FemFacetRoleIR::MaterialInterface,
                    FemFacetRoleIR::MaterialInterface, FemFacetRoleIR::MaterialInterface,
                    FemFacetRoleIR::Exterior, FemFacetRoleIR::Exterior,
                ];
                let mut f_offsets = vec![0, 3, 6, 9, 12, 15, 18, 21];
                let mut f_nodes = vec![
                    0, 2, 1, 0, 3, 2,
                    4, 5, 6, 4, 6, 7,
                    8, 9, 10, 8, 10, 11,
                    12, 13, 14, 12, 14, 15,
                ];
                let mut b_markers = vec![1, 1, 102, 102, 103, 103, 2, 2];
                for &(a, b, c, d) in &[
                    (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7),
                    (4, 5, 9, 8), (5, 6, 10, 9), (6, 7, 11, 10), (7, 4, 8, 11),
                    (8, 9, 13, 12), (9, 10, 14, 13), (10, 11, 15, 14), (11, 8, 12, 15),
                ] {
                    f_types.push(FemFacetTypeIR::Quad4);
                    f_roles.push(FemFacetRoleIR::Exterior);
                    f_offsets.push(f_nodes.len() as u32);
                    f_nodes.extend_from_slice(&[a, b, c, d]);
                    b_markers.push(3);
                }
                f_offsets.push(f_nodes.len() as u32);
                let fc = f_types.len();
                mesh.facets = FemFacetConnectivityIR {
                    global_ordinals: (0..fc as u64).collect(),
                    types: f_types,
                    roles: f_roles,
                    offsets: f_offsets,
                    nodes: f_nodes,
                };
                mesh.boundary_markers = b_markers;
                segments = vec![
                    FemObjectSegmentIR {
                        object_id: "pt".into(), geometry_id: None,
                        node_start: 0, node_count: 8, element_start: 0, element_count: 2,
                        boundary_face_start: 0, boundary_face_count: 12,
                    },
                    FemObjectSegmentIR {
                        object_id: "fm".into(), geometry_id: None,
                        node_start: 8, node_count: 8, element_start: 4, element_count: 2,
                        boundary_face_start: 4, boundary_face_count: 16,
                    },
                ];
                parts[0].boundary_face_indices = vec![0, 1, 8, 9, 10, 11];
                parts[1] = FemMeshPartIR {
                    id: "fm".into(),
                    label: "fm".into(),
                    role: FemMeshPartRole::MagneticObject,
                    object_id: Some("fm".into()),
                    geometry_id: None,
                    material_id: None,
                    element_selector: FemMeshPartSelector::ElementRange { start: 4, count: 2 },
                    boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange { start: 4, count: 16 },
                    node_selector: FemMeshPartSelector::NodeRange { start: 8, count: 8 },
                    boundary_face_indices: vec![6, 7, 16, 17, 18, 19],
                    node_indices: (8..16).collect(),
                    facet_global_ordinals: vec![],
                    bounds_min: Some([0.0, 0.0, l1 + t_b]),
                    bounds_max: Some([lx, ly, l1 + t_b + l2]),
                    parent_id: None,
                };
            } else {
                mesh.cells.mesh_parts = vec![FemCellMeshPartIR::Magnetic; 4];
            }

            // Rebuild cert_v3 with pt (marker 1) + fm (marker 2) and split/spacer marker Gamma_mgo
            let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
            let nod_rl = mixed_v3_node_order_digest(&(0..8).collect());
            let fl_nodes: BTreeSet<u32> = (8..16).collect();
            let nod_fl = mixed_v3_node_order_digest(&fl_nodes);
            let eod_rl = mixed_v3_element_order_digest(&[0, 1]);
            let eod_fl = mixed_v3_element_order_digest(if is_2b { &[4, 5] } else { &[2, 3] });
            let p_bot = 8u32;
            let mut iface = InterfaceMarkerV3IR {
                marker_name: "Gamma_mgo".into(),
                minus_facet_marker: 102,
                plus_facet_marker: Some(103),
                minus_object_id: "pt".into(),
                plus_object_id: Some("fm".into()),
                unit_normal: [0.0, 0.0, 1.0],
                pairing_kind: if is_2b { "matched_facet_pair".into() } else { "split_coincident_pair".into() },
                facet_count: 2,
                area_m2: lx * ly,
                max_in_plane_offset_m: 0.0,
                facet_pairs: vec![
                    InterfaceFacetPairV3IR {
                        minus_facet_global_ordinal: 2,
                        plus_facet_global_ordinal: 4,
                        minus_nodes: [4, 5, 6],
                        plus_nodes: [p_bot, p_bot + 1, p_bot + 2],
                        area_m2: area,
                    },
                    InterfaceFacetPairV3IR {
                        minus_facet_global_ordinal: 3,
                        plus_facet_global_ordinal: 5,
                        minus_nodes: [4, 6, 7],
                        plus_nodes: [p_bot, p_bot + 2, p_bot + 3],
                        area_m2: area,
                    },
                ],
                single_sided_facets: vec![],
                interface_topology_digest: String::new(),
            };
            iface.interface_topology_digest = mixed_v3_interface_marker_digest(&iface).unwrap();

            let mk_field = |oid: &str, nod: &str, eod: &str, mk: u32| {
                let mut f = BodyMaterialFieldV3IR {
                    object_id: oid.into(),
                    field_basis: "element_dg0".into(),
                    coefficient_domains: vec![
                        "Ms".into(),
                        "Aex".into(),
                        "alpha".into(),
                        "Ku1".into(),
                        "anisotropy_axis".into(),
                    ],
                    air_interpolation_policy: "forbidden".into(),
                    cross_body_interpolation_policy: "forbidden".into(),
                    node_order_digest: nod.into(),
                    element_order_digest: eod.into(),
                    field_digest: String::new(),
                    values: BTreeMap::from([
                        ("Ms".into(), serde_json::json!(1.0e6)),
                        ("Aex".into(), serde_json::json!(1.5e-11)),
                        ("alpha".into(), serde_json::json!(0.02)),
                        ("Ku1".into(), serde_json::json!(0.0)),
                        ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
                    ]),
                };
                f.field_digest = mixed_v3_body_material_field_digest(&f, "v3", &topo, mk, mk).unwrap();
                f
            };

            let ties = if is_2b {
                vec![]
            } else {
                vec![[4, 8], [5, 9], [6, 10], [7, 11]]
            };
            let ties_digest = (!ties.is_empty()).then(|| mixed_v3_scalar_tie_pairs_digest(&ties));
            let min_jac = (area * l1.min(l2).min(if is_2b { t_b } else { l1 })) / 2.0;

            let mut cert = MixedLayerTopologyCertificateV3IR {
                schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.into(),
                certificate_status: "accepted".into(),
                magnetic_regions: vec![
                    MagneticRegionV3IR {
                        object_id: "pt".into(),
                        body_marker: 1,
                        material_marker: 1,
                        geometry_kind: "box".into(),
                        frustum_radii_m: None,
                        material_basis: "element_dg0".into(),
                        cell_family_counts: BTreeMap::from([("prism6".into(), 2)]),
                        node_count: 8,
                        element_count: 2,
                        volume_m3: lx * ly * l1,
                        node_order_digest: nod_rl.clone(),
                        element_order_digest: eod_rl.clone(),
                        exact_sweep: Some(ExactSweepEvidenceV3IR {
                            sweep_direction_requested: "z".into(),
                            sweep_direction_resolved: "z".into(),
                            requested_layer_count: 1,
                            realized_layer_count: 1,
                            magnetic_plane_coordinates_m: vec![0.0, l1],
                            plane_tolerance_m: 1.0e-12,
                            topology_fingerprint_version: "v3".into(),
                            topology_fingerprint: topo.clone(),
                            node_order_digest: nod_rl.clone(),
                        }),
                    },
                    MagneticRegionV3IR {
                        object_id: "fm".into(),
                        body_marker: 2,
                        material_marker: 2,
                        geometry_kind: "box".into(),
                        frustum_radii_m: None,
                        material_basis: "element_dg0".into(),
                        cell_family_counts: BTreeMap::from([("prism6".into(), 2)]),
                        node_count: 8,
                        element_count: 2,
                        volume_m3: lx * ly * l2,
                        node_order_digest: nod_fl.clone(),
                        element_order_digest: eod_fl.clone(),
                        exact_sweep: Some(ExactSweepEvidenceV3IR {
                            sweep_direction_requested: "z".into(),
                            sweep_direction_resolved: "z".into(),
                            requested_layer_count: 1,
                            realized_layer_count: 1,
                            magnetic_plane_coordinates_m: vec![
                                if is_2b { l1 + t_b } else { l1 },
                                if is_2b { l1 + t_b + l2 } else { l1 + l2 },
                            ],
                            plane_tolerance_m: 1.0e-12,
                            topology_fingerprint_version: "v3".into(),
                            topology_fingerprint: topo.clone(),
                            node_order_digest: nod_fl.clone(),
                        }),
                    },
                ],
                spacer_regions: if is_2b {
                    vec![fullmag_ir::SpacerRegionV3IR {
                        spacer_id: "mgo".into(),
                        spacer_kind: "tunnel_barrier".into(),
                        lower_object_id: "pt".into(),
                        upper_object_id: "fm".into(),
                        thickness_m: t_b,
                        z_bounds_m: [l1, l1 + t_b],
                        prism_element_count: 2,
                        volume_m3: lx * ly * t_b,
                        interface_marker_name: "Gamma_mgo".into(),
                    }]
                } else {
                    vec![]
                },
                body_separation_pairs: vec![BodyPairContactV3IR {
                    body_a: "fm".into(),
                    body_b: "pt".into(),
                    contact_state: if is_2b { "spacer_coupled".into() } else { "touching_split_interface".into() },
                    min_gap_m: if is_2b { t_b } else { 0.0 },
                    shared_node_count: 0,
                    spacer_id: if is_2b { Some("mgo".into()) } else { None },
                    interface_marker_name: Some("Gamma_mgo".into()),
                }],
                interface_markers: vec![iface],
                body_material_fields: vec![
                    mk_field("pt", &nod_rl, &eod_rl, 1),
                    mk_field("fm", &nod_fl, &eod_fl, 2),
                ],
                scalar_potential_tie_pairs: ties,
                scalar_potential_tie_pairs_digest: ties_digest,
                requested_algorithm_3d: 1,
                transition_algorithm_3d: 1,
                tetrahedral_algorithm_3d: 1,
                optimizer: None,
                optimizer_iterations: 0,
                requested_sweep_direction: "z".into(),
                resolved_sweep_direction: "z".into(),
                transition_shell_thickness_m: 0.0,
                transition_shell_interface_tri3_count: 0,
                interface_marker: 10,
                outer_boundary_marker: 3,
                magnetic_bounds_min_m: [0.0, 0.0, 0.0],
                magnetic_bounds_max_m: [lx, ly, if is_2b { l1 + t_b + l2 } else { l1 + l2 }],
                airbox_bounds_min_m: [0.0, 0.0, 0.0],
                airbox_bounds_max_m: [lx, ly, if is_2b { l1 + t_b + l2 } else { l1 + l2 }],
                magnetic_bounds_relative_error: 0.0,
                airbox_bounds_relative_error: 0.0,
                jacobian_minima_m3_by_family: BTreeMap::from([("prism6".into(), min_jac)]),
                quality_metric: MIXED_V3_QUALITY_METRIC.into(),
                scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".into(), 0.5)]),
                scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".into(), 0.5)]),
                magnetic_volume_m3: lx * ly * (l1 + l2),
                expected_magnetic_volume_m3: lx * ly * (l1 + l2),
                magnetic_relative_volume_error: 0.0,
                air_volume_m3: 0.0,
                shared_domain_volume_m3: lx * ly * (if is_2b { l1 + t_b + l2 } else { l1 + l2 }),
                expected_shared_domain_volume_m3: lx * ly * (if is_2b { l1 + t_b + l2 } else { l1 + l2 }),
                shared_domain_relative_volume_error: 0.0,
                marker_coverage_complete: true,
                nonconforming_face_count: 0,
                orphan_face_count: 0,
                nonmanifold_face_count: 0,
                coincident_interface_face_count: 0,
                deterministic_inputs: mixed_v3_deterministic_inputs(MIXED_V3_STRATEGY_BODY_ONLY, 1, 1, 1, None, 0),
                fallbacks_triggered: vec![],
                topology_fingerprint_version: "v3".into(),
                topology_fingerprint: topo,
                certificate_digest: String::new(),
                gmsh_version: MIXED_V3_GMSH_VERSION.into(),
                strategy: MIXED_V3_STRATEGY_BODY_ONLY.into(),
                effective_gmsh_thread_count: 1,
                cell_family_counts_by_marker: BTreeMap::new(),
                cell_family_counts_by_part: BTreeMap::new(),
                facet_family_counts_by_role_marker: BTreeMap::new(),
            };
            cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
            assert!(cert.validate().is_ok(), "cert_v3 invalid: {:?}", cert.validate());

            prob.spin_transport_modules[0].interfaces.clear();
            let g_p = 1.25e11;
            let g_ap = if polarized { 5.0e10 } else { g_p };
            prob.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
                id: "mgo".into(),
                schema_version: "mtj_tunnel_barrier.v1".into(),
                formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".into(),
                surface_selector: fullmag_ir::SurfaceSelectorIR::InterfaceMarker {
                    marker_name: "Gamma_mgo".into(),
                    minus_object_id: "pt".into(),
                    plus_object_id: "fm".into(),
                    normal: [0.0, 0.0, 1.0],
                },
                ra_p: None,
                tmr_0: None,
                g_p: Some(g_p),
                g_ap: Some(g_ap),
                v_half: None,
                bdr_c1_p: 0.0,
                bdr_c2_p: 0.0,
                bdr_c1_ap: 0.0,
                bdr_c2_ap: 0.0,
                torkance_dl_a1: 0.0,
                torkance_dl_a2: 0.0,
                torkance_fl_b0: 0.0,
                torkance_fl_b1: 0.0,
                torkance_fl_b2: 0.0,
                v_breakdown: 1.5,
                breakdown_policy: TunnelBreakdownPolicyIR::WarnAndRecord,
                refresh_mode: TunnelRefreshModeIR::PerRkStage,
                refresh_epsilon_m: None,
                barrier_formulation: if is_2b {
                    TunnelBarrierFormulationIR::VolumetricEffectiveSigma
                } else {
                    TunnelBarrierFormulationIR::BrokenH1Robin
                },
                barrier_thickness_m: if is_2b { Some(t_b) } else { None },
                reaction_on_reference: true,
                enabled: true,
            }];

            let init_m = vec![[1.0, 0.0, 0.0]; mesh.nodes.len()];
            let ms_elem = if is_2b {
                vec![1.0e6, 1.0e6, 0.0, 0.0, 1.0e6, 1.0e6]
            } else {
                vec![1.0e6; 4]
            };
            let resolved = resolve_m1_fem_spin_transport_with_cert(
                &prob,
                &mesh,
                &segments,
                &parts,
                &init_m,
                1.0e6,
                2.211e5,
                Some(&cert),
                Some(&ms_elem),
            )
            .expect("Tier-2 2A/2B barrier should resolve");
            let tc = resolved[0]
                .fem_tier2_broken_h1
                .as_ref()
                .unwrap()
                .tunnel_coupling
                .as_ref()
                .expect("tunnel_coupling present");
            if is_2b {
                assert_eq!(tc.mode, ResolvedFemTier2TunnelModeIR::Volumetric2b);
                assert_eq!(tc.barrier_element_indices, vec![2, 3]);
            } else {
                assert_eq!(tc.mode, ResolvedFemTier2TunnelModeIR::BrokenH1_2a);
            }
            if polarized {
                assert_eq!(tc.spin_coupling_mode, ResolvedFemTier2TunnelSpinCouplingIR::Polarized);
                let expected_pt = (1.5 / 3.5_f64).sqrt();
                assert!((tc.polarization_t - expected_pt).abs() < 1e-12);
            } else {
                assert_eq!(tc.spin_coupling_mode, ResolvedFemTier2TunnelSpinCouplingIR::Insulating);
                assert_eq!(tc.polarization_t, 0.0);
            }
        }
    }

    fn fdm_tier2_charge_definition(
        bot_reg: RegionRefIR,
        top_reg: RegionRefIR,
        potential_v: f64,
    ) -> fullmag_ir::ChargeTransportDefinitionIR {
        fullmag_ir::ChargeTransportDefinitionIR {
            domain: vec![bot_reg.clone(), top_reg.clone()],
            materials: vec![
                fullmag_ir::ChargeTransportMaterialAssignmentIR {
                    region: bot_reg.clone(),
                    material: fullmag_ir::ChargeTransportMaterialIR {
                        sigma_spm: 5.0e6,
                        sigma_parallel_spm: Some(5.0e6),
                        sigma_perpendicular_spm: Some(5.0e6),
                        sigma_ahe_spm: Some(0.0),
                    },
                },
                fullmag_ir::ChargeTransportMaterialAssignmentIR {
                    region: top_reg.clone(),
                    material: fullmag_ir::ChargeTransportMaterialIR {
                        sigma_spm: 2.0e6,
                        sigma_parallel_spm: Some(2.2e6),
                        sigma_perpendicular_spm: Some(1.9e6),
                        sigma_ahe_spm: Some(0.0),
                    },
                },
            ],
            boundaries: vec![
                ChargeBoundaryIR::VoltageElectrode {
                    id: "bot_v".to_string(),
                    surfaces: vec![fullmag_ir::SurfaceRefIR {
                        object_id: bot_reg.object_id,
                        surface_id: "bottom".to_string(),
                        orientation: [0.0, 0.0, -1.0],
                    }],
                    potential_v,
                },
                ChargeBoundaryIR::VoltageElectrode {
                    id: "top_v".to_string(),
                    surfaces: vec![fullmag_ir::SurfaceRefIR {
                        object_id: top_reg.object_id,
                        surface_id: "top".to_string(),
                        orientation: [0.0, 0.0, 1.0],
                    }],
                    potential_v: 0.0,
                },
            ],
            gauge: ChargePotentialGaugeIR::DirichletReference,
            solver: fullmag_ir::ChargeSolverPolicyIR {
                engine: "auto".to_string(),
                linear: fullmag_ir::LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-12,
                    absolute_tolerance: 0.0,
                    max_iterations: 4000,
                },
                physical_residual_version: "transport_balance_integrated_l2.v1".to_string(),
                operator_version: FDM_MULTILAYER_TIER2_OPERATOR_VERSION.to_string(),
            },
            conservative_current_view: None,
            conservative_current_source: None,
            external_lead_preparation: None,
            structured_current_closure: None,
        }
    }

    fn fdm_tier2_spin_module(
        bot_reg: RegionRefIR,
        top_reg: RegionRefIR,
        bot_id: &str,
        top_id: &str,
    ) -> fullmag_ir::SpinTransportModuleIR {
        fullmag_ir::SpinTransportModuleIR {
            schema_version: "spin_transport.v1".to_string(),
            id: "spin".to_string(),
            current_source_id: "charge".to_string(),
            mode: fullmag_ir::SpinTransportModeIR::Steady,
            domain: vec![bot_reg.clone(), top_reg.clone()],
            materials: vec![
                fullmag_ir::SpinTransportMaterialAssignmentIR {
                    region: bot_reg.clone(),
                    material: fullmag_ir::SpinTransportMaterialIR {
                        sigma_s_spm: 4.5e6,
                        polarization_p: 0.0,
                        theta_sh: 0.15,
                        lambda_sf_m: 3.0e-9,
                        lambda_j_m: ReactionLengthIR::Disabled(fullmag_ir::DisabledReactionIR::Disabled),
                        lambda_phi_m: ReactionLengthIR::Disabled(fullmag_ir::DisabledReactionIR::Disabled),
                        spin_capacitance_as_per_v_m3: None,
                        capacitance_formula_version: None,
                        density_of_states_per_spin_j_inv_m3: None,
                    },
                },
                fullmag_ir::SpinTransportMaterialAssignmentIR {
                    region: top_reg.clone(),
                    material: fullmag_ir::SpinTransportMaterialIR {
                        sigma_s_spm: 1.8e6,
                        polarization_p: 0.4,
                        theta_sh: 0.0,
                        lambda_sf_m: 10.0e-9,
                        lambda_j_m: ReactionLengthIR::Enabled(1.5e-9),
                        lambda_phi_m: ReactionLengthIR::Enabled(2.0e-9),
                        spin_capacitance_as_per_v_m3: None,
                        capacitance_formula_version: None,
                        density_of_states_per_spin_j_inv_m3: None,
                    },
                },
            ],
            interfaces: vec![SpinInterfaceIR::MixingConductance {
                id: "mix".to_string(),
                normal_to_ferromagnet: [0.0, 0.0, 1.0],
                normal_side: bot_reg,
                ferromagnet_side: top_reg,
                normal_surface: None,
                ferromagnet_surface: None,
                g_up_spm2: 1.0e15,
                g_down_spm2: 0.5e15,
                g_r_spm2: 4.0e14,
                g_i_spm2: 2.0e13,
                g_sml_spm2: 0.0,
                spin_memory_loss: None,
                absorption: "full".to_string(),
                formula_version: "magnetoelectronic.fullmag.v2".to_string(),
            }],
            boundaries: vec![SpinBoundaryIR::SpinSink {
                id: "sink".to_string(),
                surfaces: vec![
                    fullmag_ir::SurfaceRefIR {
                        object_id: bot_id.to_string(),
                        surface_id: "bottom".to_string(),
                        orientation: [0.0, 0.0, -1.0],
                    },
                    fullmag_ir::SurfaceRefIR {
                        object_id: top_id.to_string(),
                        surface_id: "top".to_string(),
                        orientation: [0.0, 0.0, 1.0],
                    },
                ],
            }],
            solver: fullmag_ir::SpinSolverPolicyIR {
                engine: "auto".to_string(),
                linear: fullmag_ir::LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-12,
                    absolute_tolerance: 0.0,
                    max_iterations: 4000,
                },
                physical_residual_version: "transport_balance_integrated_l2.v1".to_string(),
                operator_version: FDM_MULTILAYER_TIER2_OPERATOR_VERSION.to_string(),
                default_external_boundary: "spin_insulating".to_string(),
                reciprocal_nonlinear: None,
            },
            requested_execution: RequestedTransportExecutionIR {
                discretization: BackendTarget::Fdm,
                device: ExecutionDevice::Auto,
                precision: ExecutionPrecision::Double,
                execution_mode: fullmag_ir::ExecutionMode::Strict,
            },
            constitutive_version: "transport_constitutive.reciprocal.fullmag.v1".to_string(),
        }
    }

    fn base_fdm_multilayer_tier2_bilayer_problem(device: Option<&str>) -> ProblemIR {
        let mut prob = ProblemIR::bootstrap_example();
        prob.geometry.entries = vec![
            fullmag_ir::GeometryEntryIR::Translate {
                name: "pt".to_string(),
                base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                    name: "pt_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 1.0e-9],
                }),
                by: [0.0, 0.0, 0.5e-9],
            },
            fullmag_ir::GeometryEntryIR::Translate {
                name: "fm".to_string(),
                base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                    name: "fm_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 4.0e-9],
                }),
                by: [0.0, 0.0, 3.0e-9],
            },
        ];
        prob.regions = vec![
            fullmag_ir::RegionIR {
                name: "pt".to_string(),
                geometry: "pt".to_string(),
            },
            fullmag_ir::RegionIR {
                name: "fm".to_string(),
                geometry: "fm".to_string(),
            },
        ];
        let mat_name = prob.magnets[0].material.clone();
        prob.magnets = vec![fullmag_ir::MagnetIR {
            object_id: Some("fm".to_string()),
            name: "fm".to_string(),
            region: "fm".to_string(),
            material: mat_name,
            initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        }];
        prob.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        prob.backend_policy.requested_backend = BackendTarget::Fdm;
        prob.backend_policy.execution_precision = ExecutionPrecision::Double;
        let mut per_magnet = BTreeMap::new();
        per_magnet.insert(
            "pt".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [5.0e-9, 5.0e-9, 0.5e-9],
            },
        );
        per_magnet.insert(
            "fm".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [5.0e-9, 5.0e-9, 2.0e-9],
            },
        );
        prob.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [5.0e-9, 5.0e-9, 2.0e-9],
                default_cell: Some([5.0e-9, 5.0e-9, 2.0e-9]),
                per_magnet: Some(per_magnet),
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        if let Some(dev) = device {
            prob.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({ "device": dev }),
            );
        }
        let pt_reg = RegionRefIR {
            object_id: "pt".to_string(),
            region_id: None,
        };
        let fm_reg = RegionRefIR {
            object_id: "fm".to_string(),
            region_id: None,
        };
        let def = fdm_tier2_charge_definition(pt_reg.clone(), fm_reg.clone(), 0.02);
        prob.current_modules = vec![fullmag_ir::CurrentModuleIR::CurrentTransport {
            name: "charge".to_string(),
            model: fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::Bidirectional,
            time_envelope: None,
            definition: Some(def),
        }];
        let smod = fdm_tier2_spin_module(pt_reg.clone(), fm_reg.clone(), "pt", "fm");
        prob.spin_transport_modules = vec![smod];
        prob.spin_torque_modules = vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            schema_version: "drift_diffusion_spin_torque.v1".to_string(),
            id: "torque".to_string(),
            solve_id: "spin".to_string(),
            target: fm_reg,
            formula_version: "transport_torque_angular_momentum.fullmag.v1".to_string(),
        }];
        prob
    }

    #[test]
    fn fdm_multilayer_tier2_resolves_unequal_dz_nm_fm_with_sml_on_cpu_and_gpu() {
        let mut cpu = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        if let SpinInterfaceIR::MixingConductance { spin_memory_loss, .. } =
            &mut cpu.spin_transport_modules[0].interfaces[0]
        {
            *spin_memory_loss = Some(fullmag_ir::SpinMemoryLossReservoirIR {
                g_n_spm2: 1.0e14,
                g_f_spm2: 2.0e14,
                g_lattice_spm2: 5.0e14,
                formula_version: "sml_reservoir.fullmag.v2".to_string(),
            });
        }
        let cpu_plan = crate::plan(&cpu).expect("unequal-dz CPU Tier-2 bilayer must plan");
        let fullmag_ir::BackendPlanIR::FdmMultilayer(cpu_fdm) = cpu_plan.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        assert_eq!(cpu_fdm.layers.len(), 1, "NM layer must not enter FdmMultilayerPlanIR.layers");
        let tier2 = cpu_fdm
            .tier2_spin_transport
            .as_ref()
            .and_then(|t| t.fdm_multilayer_tier2.as_ref())
            .expect("fdm_multilayer_tier2 present");
        assert_eq!(tier2.layers.len(), 2);
        assert_eq!(tier2.layers[0].object_id, "pt");
        assert_eq!(tier2.layers[0].magnetic_layer_index, None);
        assert!((tier2.layers[0].cell_size_m[2] - 0.5e-9).abs() < 1e-18);
        assert_eq!(tier2.layers[1].object_id, "fm");
        assert_eq!(tier2.layers[1].magnetic_layer_index, Some(0));
        assert!((tier2.layers[1].cell_size_m[2] - 2.0e-9).abs() < 1e-18);
        assert_eq!(tier2.mixing_interfaces.len(), 1);
        assert!(tier2.mixing_interfaces[0].spin_memory_loss.is_some());
        assert!(tier2.mixing_interfaces[0].is_torque_target_f);
        assert_eq!(tier2.resolved_solver, "fdm_multilayer_tier2_gmres_line_cpu_v1");

        let gpu = base_fdm_multilayer_tier2_bilayer_problem(Some("gpu"));
        let gpu_plan = crate::plan(&gpu).expect("unequal-dz GPU Tier-2 bilayer must plan");
        let fullmag_ir::BackendPlanIR::FdmMultilayer(gpu_fdm) = gpu_plan.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        let gpu_t2 = gpu_fdm
            .tier2_spin_transport
            .as_ref()
            .and_then(|t| t.fdm_multilayer_tier2.as_ref())
            .unwrap();
        assert_eq!(gpu_t2.resolved_solver, "fdm_multilayer_tier2_cudss_cuda_v1");
    }

    #[test]
    fn fdm_multilayer_tier2_resolves_pmtj_with_tunnel_barrier_and_fail_closed_gates() {
        let mut pmtj = ProblemIR::bootstrap_example();
        pmtj.geometry.entries = vec![
            fullmag_ir::GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 2.0e-9],
                }),
                by: [0.0, 0.0, 1.0e-9],
            },
            fullmag_ir::GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 1.0e-9],
                }),
                by: [0.0, 0.0, 3.5e-9],
            },
        ];
        pmtj.regions = vec![
            fullmag_ir::RegionIR {
                name: "rl".to_string(),
                geometry: "rl".to_string(),
            },
            fullmag_ir::RegionIR {
                name: "fl".to_string(),
                geometry: "fl".to_string(),
            },
        ];
        let mat_name = pmtj.magnets[0].material.clone();
        pmtj.magnets = vec![
            fullmag_ir::MagnetIR {
                object_id: Some("rl".to_string()),
                name: "rl".to_string(),
                region: "rl".to_string(),
                material: mat_name.clone(),
                initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                    value: [0.0, 0.0, 1.0],
                }),
                absorbing_boundary: None,
            },
            fullmag_ir::MagnetIR {
                object_id: Some("fl".to_string()),
                name: "fl".to_string(),
                region: "fl".to_string(),
                material: mat_name,
                initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform {
                    value: [1.0, 0.0, 0.0],
                }),
                absorbing_boundary: None,
            },
        ];
        pmtj.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        pmtj.backend_policy.requested_backend = BackendTarget::Fdm;
        pmtj.backend_policy.execution_precision = ExecutionPrecision::Double;
        let mut per_magnet = BTreeMap::new();
        per_magnet.insert(
            "rl".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [5.0e-9, 5.0e-9, 1.0e-9],
            },
        );
        per_magnet.insert(
            "fl".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [5.0e-9, 5.0e-9, 0.5e-9],
            },
        );
        pmtj.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [5.0e-9, 5.0e-9, 1.0e-9],
                default_cell: Some([5.0e-9, 5.0e-9, 1.0e-9]),
                per_magnet: Some(per_magnet),
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });
        let rl_reg = RegionRefIR {
            object_id: "rl".to_string(),
            region_id: None,
        };
        let fl_reg = RegionRefIR {
            object_id: "fl".to_string(),
            region_id: None,
        };
        let mut def = fdm_tier2_charge_definition(rl_reg.clone(), fl_reg.clone(), 0.05);
        def.materials[0].material = fullmag_ir::ChargeTransportMaterialIR {
            sigma_spm: 2.0e6,
            sigma_parallel_spm: Some(2.2e6),
            sigma_perpendicular_spm: Some(1.9e6),
            sigma_ahe_spm: Some(0.0),
        };
        pmtj.current_modules = vec![fullmag_ir::CurrentModuleIR::CurrentTransport {
            name: "charge".to_string(),
            model: fullmag_ir::CurrentTransportModelIR::MagnetoresistivePoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::Bidirectional,
            time_envelope: None,
            definition: Some(def),
        }];
        let mut smod = fdm_tier2_spin_module(rl_reg.clone(), fl_reg.clone(), "rl", "fl");
        smod.interfaces.clear();
        smod.materials[0].material = fullmag_ir::SpinTransportMaterialIR {
            sigma_s_spm: 1.8e6,
            polarization_p: 0.4,
            theta_sh: 0.0,
            lambda_sf_m: 10.0e-9,
            lambda_j_m: ReactionLengthIR::Enabled(1.5e-9),
            lambda_phi_m: ReactionLengthIR::Enabled(2.0e-9),
            spin_capacitance_as_per_v_m3: None,
            capacitance_formula_version: None,
            density_of_states_per_spin_j_inv_m3: None,
        };
        pmtj.spin_transport_modules = vec![smod];
        pmtj.spin_torque_modules = vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            schema_version: "drift_diffusion_spin_torque.v1".to_string(),
            id: "torque".to_string(),
            solve_id: "spin".to_string(),
            target: fl_reg,
            formula_version: "transport_torque_angular_momentum.fullmag.v1".to_string(),
        }];
        pmtj.tunnel_barriers = vec![fullmag_ir::TunnelBarrierInterfaceIR {
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            id: "mgo".to_string(),
            surface_selector: fullmag_ir::SurfaceSelectorIR::MultilayerFacePair {
                lower_object_id: "rl".to_string(),
                upper_object_id: "fl".to_string(),
                axis: fullmag_ir::MultilayerAxisIR::Z,
            },
            ra_p: Some(1.0e-11),
            tmr_0: Some(1.5),
            g_p: None,
            g_ap: None,
            v_half: None,
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.0,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.0,
            torkance_dl_a1: 0.0,
            torkance_dl_a2: 0.0,
            torkance_fl_b0: 0.0,
            torkance_fl_b1: 0.0,
            torkance_fl_b2: 0.0,
            v_breakdown: 1.5,
            breakdown_policy: fullmag_ir::TunnelBreakdownPolicyIR::WarnAndRecord,
            refresh_mode: fullmag_ir::TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
            barrier_thickness_m: None,
            reaction_on_reference: true,
            enabled: true,
        }];

        let planned = crate::plan(&pmtj).expect("p-MTJ Tier-2 multilayer FDM must plan");
        let fullmag_ir::BackendPlanIR::FdmMultilayer(fdm_pmtj) = planned.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        assert!(fdm_pmtj.mtj_transport.is_none(), "Tier-2 owns tunnel barrier");
        let t2 = fdm_pmtj
            .tier2_spin_transport
            .as_ref()
            .and_then(|t| t.fdm_multilayer_tier2.as_ref())
            .unwrap();
        assert_eq!(t2.tunnel_interfaces.len(), 1);
        assert_eq!(
            t2.tunnel_interfaces[0].spin_coupling_mode,
            ResolvedFemTier2TunnelSpinCouplingIR::Polarized
        );

        // Fail-closed 1: FP32 single precision
        let mut fp32 = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        fp32.spin_transport_modules[0].requested_execution.precision = ExecutionPrecision::Single;
        assert!(crate::plan(&fp32).is_err(), "FP32 must fail closed");

        // Fail-closed 2: VolumetricEffectiveSigma (2B) on FDM
        let mut p2b = pmtj.clone();
        p2b.tunnel_barriers[0].barrier_formulation =
            TunnelBarrierFormulationIR::VolumetricEffectiveSigma;
        p2b.tunnel_barriers[0].barrier_thickness_m = Some(1.0e-9);
        assert!(crate::plan(&p2b).is_err(), "2B must fail closed on FDM");

        // Fail-closed 3: Relaxation (LlgOverdamped & PG-BB) with active torque
        let mut relax = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        relax.study = fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: Some(50),
                max_relaxation_time_s: None,
            },
            dynamics: Some(fullmag_ir::DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "heun".to_string(),
                fixed_timestep: Some(1.0e-13),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            }),
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
            mechanics: None,
        };
        let relax_err = crate::plan(&relax).expect_err("Relaxation with Tier-2 torque must fail closed");
        assert!(
            relax_err.reasons.iter().any(|r| {
                r.contains("mtj_relaxation_nonconservative_stt_forbidden")
                    || r.contains("rejects nonconservative drift_diffusion_spin_torque")
            }),
            "unexpected relaxation errors: {:?}",
            relax_err.reasons
        );
        let mut pgbb = relax.clone();
        if let fullmag_ir::StudyIR::Relaxation {
            ref mut algorithm,
            ref mut dynamics,
            ..
        } = pgbb.study
        {
            *algorithm = fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb;
            *dynamics = None;
        }
        assert!(crate::plan(&pgbb).is_err(), "PG-BB with Tier-2 torque must fail closed");
        let mut plan_with_tier2 = crate::plan(&base_fdm_multilayer_tier2_bilayer_problem(Some("cpu")))
            .unwrap();
        if let fullmag_ir::BackendPlanIR::FdmMultilayer(ref mut fdm_p) = plan_with_tier2.backend_plan {
            fdm_p.relaxation = Some(fullmag_ir::RelaxationControlIR {
                algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1.0),
                    energy_tolerance_j: None,
                    max_steps: Some(50),
                    max_relaxation_time_s: None,
                },
            });
            let bb_err = crate::fdm::fdm_multilayer_projected_bb_error(fdm_p)
                .expect("PG-BB geometry check must reject Tier-2 torque");
            assert!(bb_err.contains("mtj_relaxation_nonconservative_stt_forbidden"));
        }

        // Fail-closed 4: EquipotentialCurrentTerminal
        let mut eqp = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        if let fullmag_ir::CurrentModuleIR::CurrentTransport {
            definition: Some(def), ..
        } = &mut eqp.current_modules[0]
        {
            def.boundaries.push(ChargeBoundaryIR::EquipotentialCurrentTerminal {
                id: "eq".into(),
                surfaces: vec![fullmag_ir::SurfaceRefIR {
                    object_id: "pt".into(),
                    surface_id: "top".into(),
                    orientation: [0.0, 0.0, 1.0],
                }],
            });
        }
        assert!(crate::plan(&eqp).is_err());

        // Fail-closed 5: legacy g_sml_Spm2 > 0
        let mut sml_old = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        if let SpinInterfaceIR::MixingConductance { g_sml_spm2, .. } =
            &mut sml_old.spin_transport_modules[0].interfaces[0]
        {
            *g_sml_spm2 = 1.0e14;
        }
        assert!(crate::plan(&sml_old).is_err());

        // Fail-closed 6: Schur complement violation
        let mut schur_bad = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        schur_bad.spin_transport_modules[0].materials[1].material.polarization_p = 0.99;
        assert!(crate::plan(&schur_bad).is_err());

        // Fail-closed 7: forced GPU without cuda metadata
        let mut forced_gpu = base_fdm_multilayer_tier2_bilayer_problem(Some("cpu"));
        forced_gpu.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
        assert!(crate::plan(&forced_gpu).is_err());

        // Fail-closed 8: simultaneous ExternalCircuit
        let mut both_circ = pmtj.clone();
        both_circ.external_circuits = vec![fullmag_ir::ExternalCircuitIR {
            schema_version: "mtj_external_circuit.v1".to_string(),
            id: "circ".to_string(),
            topology: fullmag_ir::ExternalCircuitTopologyIR::FourTerminal,
            tunnel_barrier_id: "mgo".to_string(),
            top_terminal_id: "fl".to_string(),
            bottom_terminal_id: "rl".to_string(),
            dc_bias_voltage: Some(0.05),
            dc_bias_current: 0.0,
            dc_envelope: None,
            rf_power_dbm: None,
            rf_frequency_hz: None,
            rf_phase_rad: 0.0,
            z0: 50.0,
            r_series: 0.0,
            r_shunt: None,
            c_pad: 0.0,
            l_field_line: 0.0,
            bias_tee_c: None,
            bias_tee_l: None,
            r_load: None,
            field_line_drive: None,
            enabled: true,
        }];
        assert!(crate::plan(&both_circ).is_err());
    }
}
