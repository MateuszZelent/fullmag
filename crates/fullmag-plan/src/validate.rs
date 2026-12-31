use fullmag_ir::{
    BackendTarget, CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingKindIR,
    CouplingParametersIR, ExchangeCouplingModeIR, FdmGridAssetIR, FieldRefreshPolicyIR,
    IntegratorChoice, KSamplingIR, OutputIR, ProblemIR, RegionRealizationPolicyIR,
    RelaxationAlgorithmIR, RelaxationControlIR, SampleSelectorIR,
};
use std::collections::BTreeSet;

use crate::util::runtime_requests_cuda;

pub(crate) fn has_local_mesh_rules(problem: &ProblemIR) -> bool {
    let Some(workflow) = problem.problem_meta.runtime_metadata.get("mesh_workflow") else {
        return false;
    };
    [workflow, &workflow["mesh_options"]].iter().any(|options| {
        options["per_geometry"].as_array().is_some_and(|entries| entries.iter().any(|entry| {
            entry["size_fields"].as_array().is_some_and(|fields| {
                fields.iter().any(|field| field["kind"] == "LocalRule")
            })
        }))
    })
}

pub(crate) fn resolve_auto_backend(problem: &ProblemIR) -> BackendTarget {
    if has_local_mesh_rules(problem) || problem.geometry.entries.iter().any(|entry| entry.contains_woodpile()) {
        return BackendTarget::Fem;
    }
    if matches!(
        problem.study,
        fullmag_ir::StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::TangentPlaneImplicit,
            ..
        }
    ) {
        return BackendTarget::Fem;
    }
    let hints = problem.backend_policy.discretization_hints.as_ref();
    let has_fdm = hints.and_then(|value| value.fdm.as_ref()).is_some()
        || problem
            .geometry_assets
            .as_ref()
            .is_some_and(|assets| !assets.fdm_grid_assets.is_empty());
    let has_fem = hints.and_then(|value| value.fem.as_ref()).is_some()
        || problem.geometry_assets.as_ref().is_some_and(|assets| {
            !assets.fem_mesh_assets.is_empty() || assets.fem_domain_mesh_asset.is_some()
        });

    match (has_fdm, has_fem) {
        (false, true) => BackendTarget::Fem,
        _ => BackendTarget::Fdm,
    }
}

pub(crate) fn region_is_conformal(
    problem: &ProblemIR,
    region: &fullmag_ir::ObjectRegionIR,
) -> bool {
    if let Some(assets) = &problem.geometry_assets {
        if let Some(domain_asset) = &assets.fem_domain_mesh_asset {
            let mesh_markers = crate::mesh::load_fem_domain_mesh_asset(domain_asset)
                .ok()
                .map(|mesh| {
                    mesh.element_markers
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>()
                });
            return domain_asset.object_region_markers.iter().any(|marker| {
                if !mesh_markers
                    .as_ref()
                    .is_some_and(|markers| markers.contains(&marker.marker))
                {
                    return false;
                }
                crate::mesh::resolve_object_region_marker(problem, &marker.geometry_name)
                    .ok()
                    .flatten()
                    .is_some_and(|resolved| resolved.region_id == region.region_id)
            });
        }
    }
    false
}

pub(crate) fn validate_region_owned_planning(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    errors: &mut Vec<String>,
) {
    let enabled_region_ids = problem
        .object_regions
        .iter()
        .filter(|region| region.enabled)
        .map(|region| region.region_id.as_str())
        .collect::<BTreeSet<_>>();
    let has_unsupported_fields = problem.material_parameter_fields.iter().any(|assignment| {
        let is_active_region = assignment
            .region_id
            .as_deref()
            .is_none_or(|region_id| enabled_region_ids.contains(region_id));
        is_active_region
            && !matches!(
                assignment.parameter,
                fullmag_ir::MaterialParameterNameIR::Ms
                    | fullmag_ir::MaterialParameterNameIR::Aex
                    | fullmag_ir::MaterialParameterNameIR::AexPerp
                    | fullmag_ir::MaterialParameterNameIR::Alpha
                    | fullmag_ir::MaterialParameterNameIR::Ku1
                    | fullmag_ir::MaterialParameterNameIR::Ku2
                    | fullmag_ir::MaterialParameterNameIR::AnisotropyAxis
                    | fullmag_ir::MaterialParameterNameIR::Dind
                    | fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
                    | fullmag_ir::MaterialParameterNameIR::Tc
            )
    });
    if has_unsupported_fields {
        errors.push(format!(
            "region-owned material_parameter_fields are authored in ProblemIR but not yet executable for backend='{}'; planner must not silently drop spatial material fields",
            resolved_backend.as_str()
        ));
    }
    if resolved_backend != BackendTarget::Fem
        && problem
            .object_regions
            .iter()
            .any(|region| region.enabled && region.mesh_policy.is_some())
    {
        errors.push(format!(
            "object region mesh_policy is authored in ProblemIR but not yet executable for backend='{}'; planner must not silently ignore region mesh controls",
            resolved_backend.as_str()
        ));
    }
    if resolved_backend == BackendTarget::Fem {
        for region in problem.object_regions.iter().filter(|r| r.enabled) {
            if region.mesh_policy.is_some() {
                if matches!(region.shape, fullmag_ir::RegionShapeIR::Csg { .. }) {
                    errors.push(format!(
                        "object region '{}' has CSG shape, which is not supported for mesh_policy; CSG region mesh policies are not implemented",
                        region.name
                    ));
                }
            }
        }
    }
    let has_unsupported_overrides = problem.object_regions.iter().any(|region| {
        region.enabled
            && region.material_overrides.iter().any(|over| {
                !matches!(
                    over.parameter,
                    fullmag_ir::MaterialParameterNameIR::Ms
                        | fullmag_ir::MaterialParameterNameIR::Aex
                        | fullmag_ir::MaterialParameterNameIR::Alpha
                        | fullmag_ir::MaterialParameterNameIR::Ku1
                        | fullmag_ir::MaterialParameterNameIR::Ku2
                        | fullmag_ir::MaterialParameterNameIR::AnisotropyAxis
                        | fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
                )
            })
    });
    if has_unsupported_overrides {
        errors.push(format!(
            "object region material_overrides are authored in ProblemIR but not yet executable for backend='{}'; planner must not silently ignore region material overrides",
            resolved_backend.as_str()
        ));
    }
    if resolved_backend == BackendTarget::Fdm && runtime_requests_cuda(problem) {
        // Single-grid CUDA consumes cellwise Ms/Aex/alpha (including the
        // absorbing-boundary damping); only the multilayer lane still rejects.
        let has_cuda_region_fields = problem.material_parameter_fields.iter().any(|assignment| {
            let active = assignment.region_id.as_deref().is_none_or(|region_id| {
                problem
                    .object_regions
                    .iter()
                    .any(|region| region.enabled && region.region_id == region_id)
            });
            active
                && matches!(
                    assignment.parameter,
                    fullmag_ir::MaterialParameterNameIR::Ms
                        | fullmag_ir::MaterialParameterNameIR::Aex
                        | fullmag_ir::MaterialParameterNameIR::Alpha
                        | fullmag_ir::MaterialParameterNameIR::Ku1
                        | fullmag_ir::MaterialParameterNameIR::Ku2
                        | fullmag_ir::MaterialParameterNameIR::AnisotropyAxis
                        | fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
                )
        }) || problem.object_regions.iter().any(|region| {
            region.enabled
                && region.material_overrides.iter().any(|override_| {
                    matches!(
                        override_.parameter,
                        fullmag_ir::MaterialParameterNameIR::Ms
                            | fullmag_ir::MaterialParameterNameIR::Aex
                            | fullmag_ir::MaterialParameterNameIR::Alpha
                            | fullmag_ir::MaterialParameterNameIR::Ku1
                            | fullmag_ir::MaterialParameterNameIR::Ku2
                            | fullmag_ir::MaterialParameterNameIR::AnisotropyAxis
                            | fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
                    )
                })
        });
        if has_cuda_region_fields {
            if crate::routes_to_fdm_multilayer(problem)
                && problem.backend_policy.execution_precision
                    == fullmag_ir::ExecutionPrecision::Single
            {
                for assignment in problem
                    .material_parameter_fields
                    .iter()
                    .filter(|assignment| {
                        assignment.region_id.as_deref().is_none_or(|region_id| {
                            problem
                                .object_regions
                                .iter()
                                .any(|region| region.enabled && region.region_id == region_id)
                        })
                    })
                {
                    let field = match assignment.parameter {
                        fullmag_ir::MaterialParameterNameIR::Ms => Some("ms_field"),
                        fullmag_ir::MaterialParameterNameIR::Aex => Some("a_field"),
                        fullmag_ir::MaterialParameterNameIR::Alpha => Some("alpha_field"),
                        fullmag_ir::MaterialParameterNameIR::Ku1 => Some("ku1_field"),
                        fullmag_ir::MaterialParameterNameIR::Ku2 => Some("ku2_field"),
                        fullmag_ir::MaterialParameterNameIR::AnisotropyAxis => {
                            Some("anisotropy_axis_field")
                        }
                        fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal => {
                            Some("dmi_vector_field")
                        }
                        _ => None,
                    };
                    if let Some(field) = field {
                        errors.push(format!(
                            "fdm_cuda_region_material_fields_unsupported: fdm_cuda_multilayer_material_field_unqualified: forced CUDA multilayer execution cannot consume {field} for layer 'layer:{}' object '{}'; use device='cpu'",
                            assignment.owner_object, assignment.owner_object
                        ));
                    }
                }
                for region in problem
                    .object_regions
                    .iter()
                    .filter(|region| region.enabled)
                {
                    for override_ in &region.material_overrides {
                        let field = match override_.parameter {
                            fullmag_ir::MaterialParameterNameIR::Ms => Some("ms_field"),
                            fullmag_ir::MaterialParameterNameIR::Aex => Some("a_field"),
                            fullmag_ir::MaterialParameterNameIR::Alpha => Some("alpha_field"),
                            fullmag_ir::MaterialParameterNameIR::Ku1 => Some("ku1_field"),
                            fullmag_ir::MaterialParameterNameIR::Ku2 => Some("ku2_field"),
                            fullmag_ir::MaterialParameterNameIR::AnisotropyAxis => {
                                Some("anisotropy_axis_field")
                            }
                            fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal => {
                                Some("dmi_vector_field")
                            }
                            _ => None,
                        };
                        if let Some(field) = field {
                            errors.push(format!(
                                "fdm_cuda_region_material_fields_unsupported: fdm_cuda_multilayer_material_field_unqualified: forced CUDA multilayer execution cannot consume {field} for layer 'layer:{}' object '{}'; use device='cpu'",
                                region.owner_object, region.owner_object
                            ));
                        }
                    }
                }
            }
        }
    }
    if resolved_backend != BackendTarget::Fem
        && problem.object_regions.iter().any(|region| {
            region.enabled
                && matches!(
                    region.realization_policy,
                    fullmag_ir::RegionRealizationPolicyIR::Conformal
                        | fullmag_ir::RegionRealizationPolicyIR::Project
                )
        })
    {
        errors.push(format!(
            "object region realization_policy requests conformal/project realization in ProblemIR but backend='{}' does not yet materialize authored object regions; planner must not silently pretend the requested realization happened",
            resolved_backend.as_str()
        ));
    }

    if resolved_backend == BackendTarget::Fem {
        let is_strict =
            problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict;
        let is_extended =
            problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Extended;

        for region in &problem.object_regions {
            if !region.enabled {
                continue;
            }
            let has_sharp_override = region.material_overrides.iter().any(|over| {
                matches!(
                    over.parameter,
                    fullmag_ir::MaterialParameterNameIR::Ms
                        | fullmag_ir::MaterialParameterNameIR::Aex
                ) && matches!(
                    over.value,
                    fullmag_ir::MaterialParameterFieldIR::Constant { .. }
                ) && crate::material_transition::region_transition_is_sharp(region, over.parameter)
            }) || problem.material_parameter_fields.iter().any(
                |assignment| {
                    assignment.region_id.as_deref() == Some(region.region_id.as_str())
                        && matches!(
                            assignment.parameter,
                            fullmag_ir::MaterialParameterNameIR::Ms
                                | fullmag_ir::MaterialParameterNameIR::Aex
                        )
                        && matches!(
                            assignment.value,
                            fullmag_ir::MaterialParameterFieldIR::Constant { .. }
                        )
                        && crate::material_transition::region_transition_is_sharp(
                            region,
                            assignment.parameter,
                        )
                },
            );

            if has_sharp_override {
                let conformal = region.realization_policy != RegionRealizationPolicyIR::Project
                    && region_is_conformal(problem, region);
                if !conformal {
                    if is_strict {
                        errors.push(format!(
                            "sharp parameter override for Aex/Ms in region '{}' requires a conformal boundary (domain marker) in strict mode; projection is not allowed in strict mode",
                            region.region_id
                        ));
                    } else if is_extended {
                        if region.realization_policy != RegionRealizationPolicyIR::Project {
                            errors.push(format!(
                                "sharp parameter override for Aex/Ms in region '{}' requires conformal boundary, but no domain marker was found in the mesh; to allow projection, set realization_policy='project' and run in extended mode",
                                region.region_id
                            ));
                        }
                    }
                }
            }
        }
    }
    let has_multiple_magnets = problem.magnets.len() > 1;
    for coupling in problem.couplings.iter().filter(|coupling| coupling.enabled) {
        if region_coupling_is_executable_for_backend(
            coupling,
            resolved_backend,
            has_multiple_magnets,
        ) {
            continue;
        }
        match coupling.capability_policy {
            CouplingCapabilityPolicyIR::RequireRuntime => {
                errors.push(format!(
                    "coupling '{}' ({}) requires runtime support, but backend='{}' does not yet materialize explicit couplings; planner must not silently drop authored coupling intent",
                    coupling.coupling_id,
                    coupling_kind_label(coupling.kind),
                    resolved_backend.as_str()
                ));
            }
            CouplingCapabilityPolicyIR::AuthoredOnly => {
                errors.push(format!(
                    "coupling '{}' ({}) is authored_only and cannot be used in strict executable planning; use an authoring/export path or a backend with coupling runtime support",
                    coupling.coupling_id,
                    coupling_kind_label(coupling.kind)
                ));
            }
        }
    }
}

fn coupling_kind_label(kind: CouplingKindIR) -> &'static str {
    match kind {
        CouplingKindIR::Exchange => "exchange",
        CouplingKindIR::Rkky => "rkky",
        CouplingKindIR::InterlayerExchange => "interlayer_exchange",
    }
}

fn region_coupling_is_executable_for_backend(
    coupling: &fullmag_ir::CouplingIR,
    resolved_backend: BackendTarget,
    has_multiple_magnets: bool,
) -> bool {
    // FDM CPU and CUDA resolve region exchange rules through the shared
    // per-connection exchange operator (note 0104), and both multilayer FDM
    // and Milestone 2.1 FEM (with mixed_layer_topology_certificate.v3)
    // materialize MTJ interlayer exchange between distinct layer objects.
    if coupling.capability_policy != CouplingCapabilityPolicyIR::RequireRuntime {
        return false;
    }
    match coupling.kind {
        CouplingKindIR::Exchange => {
            if resolved_backend != BackendTarget::Fdm {
                return false;
            }
            if !matches!(coupling.source, CouplingEndpointIR::Region { .. })
                || !matches!(coupling.target, CouplingEndpointIR::Region { .. })
            {
                return false;
            }
            match &coupling.parameters {
                CouplingParametersIR::Exchange {
                    mode: ExchangeCouplingModeIR::Explicit,
                    inter_exchange: Some(value),
                    ..
                } => value.is_finite() && *value >= 0.0,
                CouplingParametersIR::Exchange {
                    mode: ExchangeCouplingModeIR::Disabled,
                    ..
                } => true,
                CouplingParametersIR::Exchange {
                    mode: ExchangeCouplingModeIR::HarmonicMean,
                    scale,
                    ..
                } => scale.is_none_or(|value| value.is_finite() && value >= 0.0),
                _ => false,
            }
        }
        CouplingKindIR::InterlayerExchange => {
            if !matches!(resolved_backend, BackendTarget::Fdm | BackendTarget::Fem) {
                return false;
            }
            if !has_multiple_magnets {
                return false;
            }
            let (
                CouplingEndpointIR::Surface { object: src, .. },
                CouplingEndpointIR::Surface { object: dst, .. },
            ) = (&coupling.source, &coupling.target)
            else {
                return false;
            };
            if src == dst {
                return false;
            }
            match &coupling.parameters {
                CouplingParametersIR::InterlayerExchange { j1, j2, .. } =>
                    j1.is_finite() && j2.is_none_or(f64::is_finite),
                CouplingParametersIR::InterlayerExchangeTable { law, .. } => law.validate().is_ok(),
                _ => false,
            }
        }
        CouplingKindIR::Rkky => false,
    }
}

pub(crate) struct PlannedStudyControls {
    pub(crate) requested_integrator: Option<fullmag_ir::RequestedIntegratorIR>,
    pub(crate) integrator: Option<IntegratorChoice>,
    pub(crate) fixed_timestep: Option<f64>,
    pub(crate) gyromagnetic_ratio: f64,
    pub(crate) relaxation: Option<RelaxationControlIR>,
    pub(crate) adaptive_timestep: Option<fullmag_ir::AdaptiveTimeStepIR>,
    pub(crate) field_refresh: Option<FieldRefreshPolicyIR>,
}

/// Largest bulk damping that counts as weak, and the level an absorber must exceed.
const RK23_WEAK_DAMPING_MAX: f64 = 0.01;
/// Tightest error limit with paired RK23 and RK45 runs. Below it, the error can
/// limit the RK23 step, and RK45 can need fewer field solves.
const RK23_MIN_ERROR_LIMIT: f64 = 1.0e-6;

// On a weakly damped guide the stability limit can dominate the error limit.
// On a plain bar RK23 can take more field solves than RK45 at the same tolerance.
fn prefer_rk23_for_fem_waveguide(problem: &ProblemIR) -> bool {
    use fullmag_ir::{
        AbsorbingBoundaryFrameIR::Object, AbsorbingBoundaryIR, CurrentModuleIR,
        EnergyTermIR, MaterialParameterNameIR::Alpha, SpatialAbsorbingGeometryIR,
    };

    let dynamics = problem.study.dynamics();
    // The error scale is `atol + rtol * |m|`, with |m| = 1.
    if !dynamics
        .adaptive_timestep()
        .is_some_and(|step| step.atol + step.rtol >= RK23_MIN_ERROR_LIMIT)
        || dynamics.fixed_timestep().is_some()
        || dynamics
            .field_refresh()
            .and_then(|p| p.demag_interval_s)
            .is_some()
        || problem.study.mechanics().is_some()
        || crate::mechanics::problem_has_any_mechanics(problem)
        || problem.couplings.iter().any(|c| c.enabled)
        || problem.tunnel_barriers.iter().any(|barrier| barrier.enabled)
        || problem
            .exchange_bias_interfaces
            .iter()
            .any(|interface| interface.enabled)
        || problem.external_circuits.iter().any(|circuit| circuit.enabled)
        || problem
            .current_modules
            .iter()
            .any(|module| !matches!(module, CurrentModuleIR::AntennaFieldSource { .. }))
        || problem.temperature.is_some_and(|t| t > 0.0)
        || !problem.spin_torque_modules.is_empty()
        || !problem.spin_transport_modules.is_empty()
        || problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_spin_polarization.is_some()
    {
        return false;
    }

    let mut exchange = false;
    let mut demag = false;
    for term in &problem.energy_terms {
        match term {
            EnergyTermIR::Exchange => exchange = true,
            EnergyTermIR::Demag { .. } => demag = true,
            EnergyTermIR::ThermalNoise { .. } => return false,
            _ => {}
        }
    }
    if !exchange || !demag || problem.magnets.is_empty() {
        return false;
    }

    // Ignore catalog materials that no magnet uses.
    if !problem.magnets.iter().all(|magnet| {
        problem
            .materials
            .iter()
            .find(|material| material.name == magnet.material)
            .is_some_and(|material| {
                material.damping > 0.0
                    && material.damping <= RK23_WEAK_DAMPING_MAX
                    && material.alpha_field.is_none()
            })
    }) || problem
        .material_parameter_fields
        .iter()
        .any(|a| a.parameter == Alpha)
        || problem.object_regions.iter().any(|region| {
            region.enabled
                && region
                    .material_overrides
                    .iter()
                    .any(|a| a.parameter == Alpha)
        })
    {
        return false;
    }

    problem
        .magnets
        .iter()
        .all(|magnet| match &magnet.absorbing_boundary {
            Some(AbsorbingBoundaryIR::Legacy(layer)) => {
                layer.frame == Object && layer.max_damping > RK23_WEAK_DAMPING_MAX
            }
            Some(AbsorbingBoundaryIR::Layers(config)) => config.layers.iter().any(|layer| {
                layer.enabled
                    && layer.frame == Object
                    && layer.region_id.is_none()
                    && layer.max_damping > RK23_WEAK_DAMPING_MAX
                    && matches!(layer.geometry, SpatialAbsorbingGeometryIR::Faces { .. })
            }),
            None => false,
        })
}

pub(crate) fn planned_study_controls(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    errors: &mut Vec<String>,
) -> PlannedStudyControls {
    validate_conservative_relaxation(problem, errors);
    if let Some(autosave) = &problem.study.sampling().stage_autosave {
        let mode = MechanicalOutputMode::for_problem(problem, resolved_backend);
        for field in &autosave.fields {
            if FINITE_STRAIN_FIELDS.contains(&field.quantity.as_str()) && !mode.has_green_lagrange() {
                errors.push(format!(
                    "stage_autosave field '{}' requires green_lagrange mechanics",
                    field.quantity
                ));
            }
        }
    }
    let uses_time_integrator = matches!(
        problem.study,
        fullmag_ir::StudyIR::TimeEvolution { .. }
            | fullmag_ir::StudyIR::Hysteresis { .. }
            | fullmag_ir::StudyIR::IvSweep { .. }
            | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
            | fullmag_ir::StudyIR::RfFrequencySweep { .. }
            | fullmag_ir::StudyIR::Relaxation {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                ..
            }
    );
    let dynamics = problem.study.optional_dynamics();

    let requested_integrator = if uses_time_integrator {
        match dynamics.expect("validated time-integrating study must define dynamics") {
            fullmag_ir::DynamicsIR::Llg { integrator, .. } => match integrator.as_str() {
                "heun" => Some(fullmag_ir::RequestedIntegratorIR::Heun),
                "rk4" => Some(fullmag_ir::RequestedIntegratorIR::Rk4),
                "rk23" => Some(fullmag_ir::RequestedIntegratorIR::Rk23),
                "rk45" => Some(fullmag_ir::RequestedIntegratorIR::Rk45),
                "abm3" => Some(fullmag_ir::RequestedIntegratorIR::Abm3),
                "coupled_imex_ark2" => None,
                "auto" => Some(fullmag_ir::RequestedIntegratorIR::Auto),
                other => {
                    errors.push(format!(
                        "integrator '{}' is not supported; use heun/rk4/rk23/rk45/abm3/coupled_imex_ark2/auto",
                        other
                    ));
                    None
                }
            },
            fullmag_ir::DynamicsIR::Llb { integrator, .. } => match integrator.as_str() {
                "heun" => Some(fullmag_ir::RequestedIntegratorIR::Heun),
                "rk23" => Some(fullmag_ir::RequestedIntegratorIR::Rk23),
                "auto" => Some(fullmag_ir::RequestedIntegratorIR::Auto),
                other => {
                    errors.push(format!(
                        "LLB integrator '{}' is not supported; use heun/rk23/auto",
                        other
                    ));
                    None
                }
            },
        }
    } else {
        None
    };

    let user_integrator = requested_integrator.and_then(|requested| match requested {
        fullmag_ir::RequestedIntegratorIR::Auto => None,
        explicit => Some(match explicit {
            fullmag_ir::RequestedIntegratorIR::Auto => {
                unreachable!("auto has no concrete integrator")
            }
            fullmag_ir::RequestedIntegratorIR::Heun => IntegratorChoice::Heun,
            fullmag_ir::RequestedIntegratorIR::Rk4 => IntegratorChoice::Rk4,
            fullmag_ir::RequestedIntegratorIR::Rk23 => IntegratorChoice::Rk23,
            fullmag_ir::RequestedIntegratorIR::Rk45 => IntegratorChoice::Rk45,
            fullmag_ir::RequestedIntegratorIR::Abm3 => IntegratorChoice::Abm3,
        }),
    });

    let uses_coupled_imex_ark2 = dynamics.is_some_and(|dynamics| match dynamics {
        fullmag_ir::DynamicsIR::Llg { integrator, .. } => integrator == "coupled_imex_ark2",
        fullmag_ir::DynamicsIR::Llb { .. } => false,
    });
    let is_llb = dynamics.is_some_and(fullmag_ir::DynamicsIR::is_llb);
    let integrator = if uses_time_integrator && !uses_coupled_imex_ark2 {
        user_integrator.or_else(|| match &problem.study {
            fullmag_ir::StudyIR::TimeEvolution { .. } => Some(if is_llb {
                IntegratorChoice::Heun
            } else if resolved_backend == BackendTarget::Fem
                && prefer_rk23_for_fem_waveguide(problem)
            {
                IntegratorChoice::Rk23
            } else {
                IntegratorChoice::Rk45
            }),
            fullmag_ir::StudyIR::Relaxation { algorithm, .. } => algorithm.default_integrator(),
            fullmag_ir::StudyIR::Eigenmodes { .. } => Some(IntegratorChoice::Heun),
            fullmag_ir::StudyIR::FrequencyResponse { .. } => unreachable!(
                "frequency response is a direct harmonic solve and has no time integrator"
            ),
            fullmag_ir::StudyIR::Hysteresis { .. } => Some(
                if dynamics.is_some_and(|d| d.adaptive_timestep().is_some()) {
                    IntegratorChoice::Rk23
                } else {
                    IntegratorChoice::Heun
                },
            ),
            fullmag_ir::StudyIR::IvSweep { .. } => Some(IntegratorChoice::Heun),
            fullmag_ir::StudyIR::BiasCurrentSweep { .. }
            | fullmag_ir::StudyIR::RfFrequencySweep { .. } => Some(IntegratorChoice::Rk45),
            fullmag_ir::StudyIR::FieldOnly { .. } => None,
            fullmag_ir::StudyIR::AntennaFieldSolve { .. }
            | fullmag_ir::StudyIR::NonlinearDispersion { .. }
            | fullmag_ir::StudyIR::FloquetStability { .. }
            | fullmag_ir::StudyIR::DispersiveNep { .. } => None,
        })
    } else {
        None
    };

    let fixed_timestep = uses_time_integrator
        .then(|| dynamics.and_then(fullmag_ir::DynamicsIR::fixed_timestep))
        .flatten();

    let gyromagnetic_ratio = dynamics.map_or(2.211e5, fullmag_ir::DynamicsIR::gyromagnetic_ratio);

    let relaxation = problem.study.relaxation().map(|control| {
        match resolved_backend {
            BackendTarget::Fem => {
                if control.algorithm != RelaxationAlgorithmIR::LlgOverdamped
                    && control.algorithm != RelaxationAlgorithmIR::ProjectedGradientBb
                    && control.algorithm != RelaxationAlgorithmIR::NonlinearCg
                    && control.algorithm != RelaxationAlgorithmIR::TangentPlaneImplicit
                    && control.algorithm != RelaxationAlgorithmIR::TangentNewton
                {
                    errors.push(format!(
                        "relaxation algorithm '{}' is defined but not yet executable in the current FEM runner; supported FEM relaxation algorithms are 'llg_overdamped', 'projected_gradient_bb', 'nonlinear_cg', 'tangent_plane_implicit', and 'tangent_newton'",
                        control.algorithm.as_str()
                    ));
                }
            }
            BackendTarget::Fdm => {
                if control.algorithm == RelaxationAlgorithmIR::TangentPlaneImplicit {
                    errors.push("relaxation algorithm 'tangent_plane_implicit' is FEM-only; request backend='fem' with execution_mode='extended' for the CPU/MFEM development lane".to_string());
                } else if control.algorithm != RelaxationAlgorithmIR::LlgOverdamped
                    && control.algorithm != RelaxationAlgorithmIR::ProjectedGradientBb
                    && control.algorithm != RelaxationAlgorithmIR::NonlinearCg
                {
                    errors.push(format!(
                        "relaxation algorithm '{}' is defined but not yet executable in the current FDM runner; supported FDM relaxation algorithms are 'llg_overdamped', 'projected_gradient_bb', and 'nonlinear_cg'",
                        control.algorithm.as_str()
                    ));
                }
            }
            _ => {}
        }
        if control.algorithm == RelaxationAlgorithmIR::TangentPlaneImplicit {
            if problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict {
                errors.push("relaxation algorithm 'tangent_plane_implicit' is development-only and is rejected in execution_mode='strict'".to_string());
            } else if crate::util::runtime_requests_cuda(problem) {
                errors.push("relaxation algorithm 'tangent_plane_implicit' has no GPU implementation; forced GPU execution is unsupported, use the CPU/MFEM development lane".to_string());
            }
        }
        control
    });

    let adaptive_timestep = uses_time_integrator
        .then(|| {
            dynamics.and_then(|dynamics| dynamics.adaptive_timestep().cloned())
        })
        .flatten();

    let field_refresh = dynamics.and_then(|dynamics| dynamics.field_refresh().cloned());

    // Validate adaptive/fixed exclusivity and integrator compatibility.
    if uses_time_integrator && adaptive_timestep.is_some() && fixed_timestep.is_some() {
        errors.push("adaptive_timestep and fixed_timestep are mutually exclusive".to_string());
    }
    if uses_time_integrator
        && adaptive_timestep.is_some()
        && !uses_coupled_imex_ark2
        && !matches!(
            integrator,
            Some(IntegratorChoice::Rk23 | IntegratorChoice::Rk45)
        )
    {
        errors.push(format!(
            "adaptive_timestep requires an embedded-error integrator (rk23, rk45), got {:?}",
            integrator,
        ));
    }
    if uses_time_integrator {
        if let Some(adaptive) = adaptive_timestep.as_ref() {
            let requested_device = crate::util::runtime_device_request(problem);
            if resolved_backend == BackendTarget::Fdm
                && !matches!(requested_device, Some("cpu" | "cuda" | "gpu"))
            {
                errors.push("adaptive_timestep on FDM requires explicit runtime_selection.device='cpu', 'cuda', or 'gpu' (or managed runtime_device_override); auto selection cannot silently change the qualified adaptive lane".to_string());
            }
            if adaptive.dt_max.is_none() {
                errors.push("adaptive_timestep.dt_max is required; planner will not invent a hidden upper bound".to_string());
            }
            if resolved_backend == BackendTarget::Fdm && requested_device == Some("cpu") {
                if adaptive.max_spin_rotation.is_some() {
                    errors.push("adaptive_timestep.max_spin_rotation is supported by the CUDA FDM lane but unsupported by CPU FDM and cannot be dropped".to_string());
                }
                if adaptive.norm_tolerance.is_some() {
                    errors.push("adaptive_timestep.norm_tolerance is supported by the CUDA FDM lane but unsupported by CPU FDM and cannot be dropped".to_string());
                }
            }
        }
    }

    PlannedStudyControls {
        requested_integrator,
        integrator,
        fixed_timestep,
        gyromagnetic_ratio,
        relaxation,
        adaptive_timestep,
        field_refresh,
    }
}

fn validate_conservative_relaxation(problem: &ProblemIR, errors: &mut Vec<String>) {
    if !matches!(problem.study, fullmag_ir::StudyIR::Relaxation { .. }) {
        return;
    }
    for module in &problem.spin_transport_modules {
        if module.mode != fullmag_ir::SpinTransportModeIR::Transient {
            continue;
        }
        match crate::physics_graph::physics_module_execution_enabled(problem, "spin_transport", &module.id) {
            Ok(Some(false)) => {}
            Ok(Some(true) | None) => errors.push(format!(
                "relaxation rejects active transient M3 spin transport '{}': no transport-convergence contract exists, including with disabled torque",
                module.id
            )),
            Err(reasons) => errors.extend(reasons),
        }
    }
    let active_torque_modules = match crate::spin_torque::executable_spin_torque_modules(problem) {
        Ok(modules) => modules,
        Err(error) => {
            errors.extend(error.reasons);
            Vec::new()
        }
    };
    for module in active_torque_modules {
        let name = match module {
            fullmag_ir::SpinTorqueModuleIR::ZhangLi { .. } => "zhang_li",
            fullmag_ir::SpinTorqueModuleIR::Slonczewski { .. } => "slonczewski",
            fullmag_ir::SpinTorqueModuleIR::SpinOrbitTorque { .. } => "spin_orbit_torque",
            fullmag_ir::SpinTorqueModuleIR::PrescribedSot { .. } => "prescribed_sot",
            fullmag_ir::SpinTorqueModuleIR::InterfaceCpp { .. } => "interface_cpp",
            fullmag_ir::SpinTorqueModuleIR::DriftDiffusion { .. } => "drift_diffusion",
            fullmag_ir::SpinTorqueModuleIR::DriftDiffusionSpinTorque { .. } => {
                "drift_diffusion_spin_torque"
            }
        };
        errors.push(format!(
            "relaxation is a conservative equilibrium workflow and rejects nonconservative {name} torque"
        ));
    }
    if problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
    {
        errors.push(
            "relaxation is a conservative equilibrium workflow and rejects legacy direct spin torque fields"
                .to_string(),
        );
    }
    if problem
        .temperature
        .is_some_and(|temperature| temperature > 0.0)
    {
        errors.push(
            "relaxation is a conservative equilibrium workflow and rejects stochastic thermal noise"
                .to_string(),
        );
    }
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::OerstedCylinder { time_dependence, .. } => {
                if time_dependence
                    .as_ref()
                    .is_some_and(|dependence| !matches!(dependence, fullmag_ir::TimeDependenceIR::Constant))
                {
                    errors.push(
                        "relaxation rejects time-dependent Oersted sources in a conservative equilibrium workflow"
                            .to_string(),
                    );
                }
                errors.push(
                    "relaxation rejects Oersted fields until identical field-energy parity is validated for the selected lane"
                        .to_string(),
                );
            }
            fullmag_ir::EnergyTermIR::OerstedField { .. } => errors.push(
                "relaxation rejects Oersted fields until identical field-energy parity is validated for the selected lane"
                    .to_string(),
            ),
            _ => {}
        }
    }
    for module in &problem.current_modules {
        if let fullmag_ir::CurrentModuleIR::AntennaFieldSource {
            drive, waveform, ..
        } = module
        {
            let time_dependent = waveform
                .as_ref()
                .or_else(|| drive.as_ref().and_then(|drive| drive.waveform.as_ref()))
                .is_some_and(|dependence| {
                    !matches!(dependence, fullmag_ir::TimeDependenceIR::Constant)
                });
            if time_dependent {
                errors.push(
                    "relaxation rejects time-dependent external-field sources in a conservative equilibrium workflow"
                        .to_string(),
                );
            }
        }
    }
}

const FINITE_STRAIN_FIELDS: [&str; 3] = ["gl_strain", "pk1_stress", "pk2_stress"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MechanicalOutputMode {
    None,
    PrescribedFdm,
    Bidirectional { piezoelectric: bool, green_lagrange: bool },
}

impl MechanicalOutputMode {
    pub(crate) fn for_problem(problem: &ProblemIR, backend: BackendTarget) -> Self {
        if crate::mechanics::problem_has_bidirectional_mechanics(problem) {
            Self::bidirectional(problem)
        } else if backend == BackendTarget::Fdm
            && !problem.magnetoelastic_modules.is_empty()
            && matches!(problem.study.mechanics(), Some(fullmag_ir::MechanicsIR::PrescribedStrain))
        {
            Self::PrescribedFdm
        } else {
            Self::None
        }
    }

    pub(crate) fn bidirectional(problem: &ProblemIR) -> Self {
        Self::Bidirectional {
            piezoelectric: !problem.piezoelectric_modules.is_empty(),
            green_lagrange: crate::mechanics::problem_uses_green_lagrange(problem),
        }
    }

    pub(crate) fn is_bidirectional(self) -> bool {
        matches!(self, Self::Bidirectional { .. })
    }

    fn has_piezoelectricity(self) -> bool {
        matches!(self, Self::Bidirectional { piezoelectric: true, .. })
    }

    fn has_green_lagrange(self) -> bool {
        matches!(self, Self::Bidirectional { green_lagrange: true, .. })
    }

    fn accepts_field(self, name: &str) -> bool {
        if matches!(name, "phi_e" | "e_field" | "d_field") {
            return self.has_piezoelectricity();
        }
        self.is_bidirectional() || (self == Self::PrescribedFdm && name == "eden_mel")
    }
}

pub(crate) fn validate_executable_outputs(
    outputs: &[OutputIR],
    enable_exchange: bool,
    enable_demag: bool,
    enable_zeeman: bool,
    enable_oersted: bool,
    enable_h_dmi: bool,
    enable_h_dmi_bulk: bool,
    enable_h_rotated_dmi: bool,
    enable_e_rotated_dmi: bool,
    allow_h_dmi_bulk: bool,
    enable_magnetoelastic: bool,
    mechanical_outputs: MechanicalOutputMode,
    enable_thermal: bool,
    enable_antenna_field: bool,
    enable_regional_field_drive: bool,
    enable_spin_transport: bool,
    errors: &mut Vec<String>,
) {
    validate_executable_outputs_with_mtj(
        outputs,
        enable_exchange,
        enable_demag,
        enable_zeeman,
        enable_oersted,
        enable_h_dmi,
        enable_h_dmi_bulk,
        enable_h_rotated_dmi,
        enable_e_rotated_dmi,
        allow_h_dmi_bulk,
        enable_magnetoelastic,
        mechanical_outputs,
        enable_thermal,
        enable_antenna_field,
        enable_regional_field_drive,
        enable_spin_transport,
        false,
        false,
        false,
        errors,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_executable_outputs_with_mtj(
    outputs: &[OutputIR],
    enable_exchange: bool,
    enable_demag: bool,
    enable_zeeman: bool,
    enable_oersted: bool,
    enable_h_dmi: bool,
    enable_h_dmi_bulk: bool,
    enable_h_rotated_dmi: bool,
    enable_e_rotated_dmi: bool,
    allow_h_dmi_bulk: bool,
    enable_magnetoelastic: bool,
    mechanical_outputs: MechanicalOutputMode,
    enable_thermal: bool,
    enable_antenna_field: bool,
    enable_regional_field_drive: bool,
    enable_spin_transport: bool,
    enable_mtj_electrical: bool,
    enable_spin_diode: bool,
    enable_vortex_core: bool,
    errors: &mut Vec<String>,
) {
    let allowed_snapshot_fields = [
        "m",
        "H_ex",
        "H_demag",
        "demag_phi",
        "H_ext",
        "H_eff",
        "H_ani",
        "H_dmi",
        "H_rotated_dmi",
        "H_mel",
        "H_therm",
    ];
    let allowed_field_only_outputs = [
        "FrozenSpins",
        "frozen_spins",
        "eden_ex",
        "eden_demag",
        "eden_ext",
        "eden_ani",
        "eden_dmi",
        "eden_rotated_dmi",
        "eden_total",
    ];
    let allowed_scalars = [
        "E_ex",
        "E_demag",
        "E_ext",
        "E_ani",
        "E_dmi",
        "E_rotated_dmi",
        "E_total",
        "time",
        "step",
        "solver_dt",
        "mx",
        "my",
        "mz",
        "max_dm_dt",
        "max_h_eff",
        "E_mel",
    ];
    let mechanical_fields = [
        "u",
        "u_dot",
        "eps",
        "sigma",
        "omega_rot",
        "sigma_rot",
        "pressure",
        "omega_lat_dot",
        "sigma_edh",
        "phi_e",
        "e_field",
        "d_field",
        "eden_el",
        "eden_mel",
        "eden_kin_el",
    ];
    let transport_fields = [
        "V_electric",
        "J_charge",
        "spin_potential",
        "spin_current_tensor",
        "torque_stt",
    ];
    let mechanical_scalars = [
        "E_el",
        "E_kin_el",
        "max_u",
        "max_sigma_vm",
        "elastic_residual_norm",
    ];
    let piezoelectric_scalars = [
        "E_elec",
        "H_piezo",
        "e_elec",
        "h_piezo",
        "gauss_residual_norm",
    ];
    let mtj_electrical_scalars = [
        "mtj_resistance",
        "mtj_conductance",
        "mtj_voltage",
        "mtj_current",
        "mtj_tmr",
        "mtj_joule_power",
        "mtj_breakdown_ratio",
    ];
    let spin_diode_scalars = [
        "spin_diode_rectified_voltage",
        "spin_diode_in_phase",
        "spin_diode_quadrature",
        "spin_diode_sensitivity",
    ];
    let vortex_scalars = [
        "vortex_core_state",
        "vortex_core_local_energy",
        "vortex_core_x_m",
        "vortex_core_y_m",
        "vortex_core_polarity",
        "vortex_core_chirality",
        "vortex_core_radius_m",
    ];
    let mut seen = BTreeSet::new();

    for output in outputs {
        match output {
            OutputIR::Field { name, .. }
            | OutputIR::FieldAuto { name, .. }
            | OutputIR::FieldResolvedAuto { name, .. } => {
                if !allowed_snapshot_fields.contains(&name.as_str())
                    && !allowed_field_only_outputs.contains(&name.as_str())
                    && !mechanical_fields.contains(&name.as_str())
                    && !FINITE_STRAIN_FIELDS.contains(&name.as_str())
                    && !(enable_oersted && name == "H_oe")
                    && !(enable_antenna_field && name == "H_ant")
                    && !(enable_regional_field_drive
                        && (name == "H_drive" || name == "eden_drive"))
                    && !(allow_h_dmi_bulk && name == "H_dmi_bulk")
                    && !(enable_h_rotated_dmi && name == "H_rotated_dmi")
                    && !(enable_spin_transport && transport_fields.contains(&name.as_str()))
                {
                    errors.push(format!(
                        "field output '{}' is not executable in the current executable path; allowed fields are m, H_ex, H_demag, demag_phi, H_ext, H_oe, H_dmi, H_dmi_bulk, H_mel, and H_eff",
                        name
                    ));
                } else if (name == "H_ex" || name == "eden_ex") && !enable_exchange {
                    errors.push(format!("field output '{name}' requires Exchange()"));
                } else if (name == "H_demag" || name == "eden_demag") && !enable_demag {
                    errors.push(format!("field output '{name}' requires Demag()"));
                } else if name == "demag_phi" && !enable_demag {
                    errors.push("field output 'demag_phi' requires Demag()".to_string());
                } else if (name == "H_ext" || name == "eden_ext") && !enable_zeeman {
                    errors.push(format!("field output '{name}' requires Zeeman(...)"));
                } else if (name == "H_dmi" || name == "eden_dmi") && !enable_h_dmi {
                    errors.push(format!("field output '{name}' requires InterfacialDmi(...)"));
                } else if name == "H_dmi_bulk" && !enable_h_dmi_bulk {
                    errors.push("field output 'H_dmi_bulk' requires BulkDmi(...)".to_string());
                } else if (name == "H_rotated_dmi" || name == "eden_rotated_dmi")
                    && !enable_h_rotated_dmi
                {
                    errors.push(format!(
                        "field output '{name}' requires RotatedInterfacialDmi(...)"
                    ));
                } else if name == "H_oe" && !enable_oersted {
                    errors.push(
                        "field output 'H_oe' requires OerstedCylinder() or OerstedField(...)"
                            .to_string(),
                    );
                } else if name == "H_mel" && !enable_magnetoelastic {
                    errors.push("field output 'H_mel' requires Magnetoelastic(...)".to_string());
                } else if name == "H_therm" && !enable_thermal {
                    errors.push("field output 'H_therm' requires ThermalNoise(...)".to_string());
                } else if name == "H_ant" && !enable_antenna_field {
                    errors.push(
                        "field output 'H_ant' requires at least one antenna current module"
                            .to_string(),
                    );
                } else if name == "H_drive" && !enable_regional_field_drive {
                    errors.push(
                        "field output 'H_drive' requires at least one RegionalFieldDrive or mask antenna"
                            .to_string(),
                    );
                } else if FINITE_STRAIN_FIELDS.contains(&name.as_str())
                    && !mechanical_outputs.has_green_lagrange()
                {
                    errors.push(format!("output '{name}' requires green_lagrange mechanics"));
                } else if mechanical_fields.contains(&name.as_str())
                    && !mechanical_outputs.accepts_field(name)
                {
                    errors.push(format!(
                        "field output '{name}' requires the quasistatic/elastodynamic mechanics solver in this execution mode"
                    ));
                }
                if !seen.insert(format!("field:{name}")) {
                    errors.push(format!(
                        "field output '{}' is declared more than once in Phase 1",
                        name
                    ));
                }
            }
            OutputIR::Scalar { name, .. }
            | OutputIR::ScalarAuto { name, .. }
            | OutputIR::ScalarResolvedAuto { name, .. } => {
                if !allowed_scalars.contains(&name.as_str())
                    && !mechanical_scalars.contains(&name.as_str())
                    && !piezoelectric_scalars.contains(&name.as_str())
                    && !mtj_electrical_scalars.contains(&name.as_str())
                    && !spin_diode_scalars.contains(&name.as_str())
                    && !vortex_scalars.contains(&name.as_str())
                    && !(enable_regional_field_drive && name == "E_drive")
                {
                    errors.push(format!(
                        "scalar output '{}' is not executable in the current executable path; allowed scalars are E_ex, E_demag, E_ext, E_ani, E_dmi, E_mel, E_total, time, step, solver_dt, mx, my, mz, max_dm_dt, max_h_eff, and enabled MTJ/vortex observables",
                        name
                    ));
                } else if mtj_electrical_scalars.contains(&name.as_str())
                    && !enable_mtj_electrical
                {
                    errors.push(format!(
                        "scalar output '{name}' requires an enabled TunnelBarrierInterface on multilayer FDM FP64"
                    ));
                } else if spin_diode_scalars.contains(&name.as_str()) && !enable_spin_diode {
                    errors.push(format!(
                        "scalar output '{name}' requires an enabled TunnelBarrierInterface with an RF ExternalCircuit or RfFrequencySweep on multilayer FDM FP64"
                    ));
                } else if vortex_scalars.contains(&name.as_str()) && !enable_vortex_core {
                    errors.push(format!(
                        "scalar output '{name}' requires at least one magnetic body"
                    ));
                } else if name == "E_ex" && !enable_exchange {
                    errors.push("scalar output 'E_ex' requires Exchange()".to_string());
                } else if name == "E_demag" && !enable_demag {
                    errors.push("scalar output 'E_demag' requires Demag()".to_string());
                } else if name == "E_ext" && !enable_zeeman {
                    errors.push("scalar output 'E_ext' requires Zeeman(...)".to_string());
                } else if name == "E_rotated_dmi" && !enable_e_rotated_dmi {
                    errors.push(
                        "scalar output 'E_rotated_dmi' requires RotatedInterfacialDmi(...)"
                            .to_string(),
                    );
                } else if name == "E_drive" && !enable_regional_field_drive {
                    errors.push(
                        "scalar output 'E_drive' requires at least one RegionalFieldDrive or mask antenna"
                            .to_string(),
                    );
                } else if name == "E_mel" && !enable_magnetoelastic {
                    errors.push("scalar output 'E_mel' requires Magnetoelastic(...)".to_string());
                } else if mechanical_scalars.contains(&name.as_str())
                    && !mechanical_outputs.is_bidirectional()
                {
                    errors.push(format!(
                        "scalar output '{name}' requires the quasistatic/elastodynamic mechanics solver in this execution mode"
                    ));
                } else if piezoelectric_scalars.contains(&name.as_str())
                    && !mechanical_outputs.has_piezoelectricity()
                {
                    errors.push(format!(
                        "scalar output '{name}' requires active piezoelectricity (ObjectPiezoelectricModuleIR) in this execution mode"
                    ));
                }
                if !seen.insert(format!("scalar:{name}")) {
                    errors.push(format!(
                        "scalar output '{}' is declared more than once in Phase 1",
                        name
                    ));
                }
            }
            OutputIR::Snapshot {
                field, component, layer, ..
            } => {
                if !allowed_snapshot_fields.contains(&field.as_str())
                    && !mechanical_fields.contains(&field.as_str())
                    && !FINITE_STRAIN_FIELDS.contains(&field.as_str())
                    && !(enable_oersted && field == "H_oe")
                    && !(enable_antenna_field && field == "H_ant")
                    && !(allow_h_dmi_bulk && field == "H_dmi_bulk")
                    && !(enable_h_rotated_dmi && field == "H_rotated_dmi")
                {
                    errors.push(format!(
                        "snapshot field '{}' is not executable in the current path; allowed fields are m, H_ex, H_demag, demag_phi, H_ext, H_oe, H_dmi, H_dmi_bulk, and H_eff",
                        field
                    ));
                } else if field == "H_ex" && !enable_exchange {
                    errors.push("snapshot field 'H_ex' requires Exchange()".to_string());
                } else if field == "H_demag" && !enable_demag {
                    errors.push("snapshot field 'H_demag' requires Demag()".to_string());
                } else if field == "demag_phi" && !enable_demag {
                    errors.push("snapshot field 'demag_phi' requires Demag()".to_string());
                } else if field == "H_ext" && !enable_zeeman {
                    errors.push("snapshot field 'H_ext' requires Zeeman(...)".to_string());
                } else if field == "H_dmi" && !enable_h_dmi {
                    errors.push("snapshot field 'H_dmi' requires InterfacialDmi(...)".to_string());
                } else if field == "H_dmi_bulk" && !enable_h_dmi_bulk {
                    errors.push("snapshot field 'H_dmi_bulk' requires BulkDmi(...)".to_string());
                } else if field == "H_rotated_dmi" && !enable_h_rotated_dmi {
                    errors.push(format!(
                        "snapshot field '{field}' requires RotatedInterfacialDmi(...)"
                    ));
                } else if field == "H_oe" && !enable_oersted {
                    errors.push(
                        "snapshot field 'H_oe' requires OerstedCylinder() or OerstedField(...)"
                            .to_string(),
                    );
                } else if field == "H_mel" && !enable_magnetoelastic {
                    errors.push("snapshot field 'H_mel' requires Magnetoelastic(...)".to_string());
                } else if field == "H_therm" && !enable_thermal {
                    errors.push("snapshot field 'H_therm' requires ThermalNoise(...)".to_string());
                } else if field == "H_ant" && !enable_antenna_field {
                    errors.push(
                        "snapshot field 'H_ant' requires at least one antenna current module"
                            .to_string(),
                    );
                } else if mechanical_outputs == MechanicalOutputMode::PrescribedFdm
                    && field == "eden_mel"
                    && (component != "3D" || layer.is_some())
                {
                    errors.push("snapshot field 'eden_mel' requires the full scalar field (3D, all layers)".into());
                } else if FINITE_STRAIN_FIELDS.contains(&field.as_str())
                    && !mechanical_outputs.has_green_lagrange()
                {
                    errors.push(format!("output '{field}' requires green_lagrange mechanics"));
                } else if FINITE_STRAIN_FIELDS.contains(&field.as_str())
                    && (component != "3D" || layer.is_some())
                {
                    errors.push(format!("snapshot '{field}' requires a full tensor (3D, all layers)"));
                } else if mechanical_fields.contains(&field.as_str())
                    && !mechanical_outputs.accepts_field(field)
                {
                    errors.push(format!(
                        "snapshot field '{field}' requires the quasistatic/elastodynamic mechanics solver in this execution mode"
                    ));
                }
                let key = if component == "3D" {
                    format!("snapshot:{field}")
                } else {
                    format!("snapshot:{field}.{component}")
                };
                if !seen.insert(key) {
                    errors.push(format!(
                        "snapshot '{}.{}' is declared more than once",
                        field, component
                    ));
                }
            }
            OutputIR::FrequencyResponseOutput { .. } => errors
                .push("frequency response outputs require StudyIR::FrequencyResponse".to_string()),
            OutputIR::EigenSpectrum { .. }
            | OutputIR::EigenMode { .. }
            | OutputIR::DispersionCurve { .. }
            | OutputIR::EigenDiagnostics { .. } => errors.push(
                "eigenmode outputs require StudyIR::Eigenmodes and the FEM eigen planner"
                    .to_string(),
            ),
            OutputIR::SaveQuantity {
                quantity_id,
                every_seconds,
                ..
            } => {
                if *every_seconds <= 0.0 {
                    errors.push(format!(
                        "save_quantity '{}' must have positive every_seconds",
                        quantity_id
                    ));
                }
                let key = format!("save_quantity:{quantity_id}");
                if !seen.insert(key) {
                    errors.push(format!(
                        "save_quantity '{}' is declared more than once",
                        quantity_id
                    ));
                }
            }
            OutputIR::TextureMonitor(monitor) => {
                if !monitor.every_s.is_finite() || monitor.every_s <= 0.0 {
                    errors.push(format!(
                        "texture_monitor '{}' must have finite positive every_s",
                        monitor.monitor_id
                    ));
                }
                if monitor.analysis_device == fullmag_ir::TextureAnalysisDeviceIR::Gpu {
                    errors.push(format!(
                        "texture_monitor '{}' requests analysis_device='gpu', which is unsupported in v1 (CPU analysis only; fallback=none)",
                        monitor.monitor_id
                    ));
                }
                let key = format!("texture_monitor:{}", monitor.monitor_id);
                if !seen.insert(key) {
                    errors.push(format!(
                        "texture_monitor '{}' is declared more than once",
                        monitor.monitor_id
                    ));
                }
            }
        }
    }
}

fn canonical_sample_selector(
    selector: Option<&SampleSelectorIR>,
) -> Option<(Vec<u32>, Vec<String>)> {
    selector.map(|selector| {
        let mut sample_indices = selector.sample_indices.clone();
        sample_indices.sort_unstable();
        let mut sample_labels = selector
            .sample_labels
            .iter()
            .map(|label| label.trim().to_string())
            .collect::<Vec<_>>();
        sample_labels.sort();
        (sample_indices, sample_labels)
    })
}

pub(crate) fn validate_eigen_outputs(
    outputs: &[OutputIR],
    k_sampling: Option<&KSamplingIR>,
    gamma_bias_field_sweep: bool,
    errors: &mut Vec<String>,
) {
    let mut seen = BTreeSet::new();
    let mut seen_eigen_modes = BTreeSet::new();
    let mut seen_eigen_branches = BTreeSet::new();
    let branch_tracking_supported =
        matches!(k_sampling, Some(KSamplingIR::Path { .. })) || gamma_bias_field_sweep;
    for output in outputs {
        match output {
            OutputIR::EigenSpectrum {
                quantity,
                scope,
                fourier_projection,
            } => {
                if !fullmag_ir::is_supported_eigen_spectrum_quantity(quantity) {
                    errors.push(format!(
                        "eigen_spectrum quantity '{quantity}' is unsupported; supported quantity is '{}'",
                        fullmag_ir::CANONICAL_EIGEN_SPECTRUM_QUANTITY
                    ));
                    continue;
                }
                if let Some(projection) = fourier_projection {
                    errors.extend(
                        projection.validation_errors("eigen_spectrum.fourier_projection"),
                    );
                }
                let key = format!("eigen_spectrum:{}:{:?}", quantity.trim(), scope.unwrap_or_default());
                if !seen.insert(key) {
                    errors.push(format!(
                        "eigen spectrum output '{}' is declared more than once",
                        quantity
                    ));
                }
            }
            OutputIR::EigenMode {
                field,
                all_modes,
                indices,
                branches,
                sample_selector,
                profile: _,
                legacy_export: _,
            } => {
                if !all_modes && indices.is_empty() && branches.is_empty() {
                    errors.push(format!(
                        "eigen mode output '{}' must request at least one mode or branch index",
                        field
                    ));
                }
                if !branches.is_empty() && !branch_tracking_supported {
                    errors.push(format!(
                        "eigen mode output '{}' requests branches but branch tracking requires k_sampling=Path or a Gamma bias_field_sweep",
                        field
                    ));
                }
                if *all_modes && (!indices.is_empty() || !branches.is_empty()) {
                    errors.push(format!("eigen mode output '{}' all_modes cannot be combined with indices or branches", field));
                }
                let selector_key = canonical_sample_selector(sample_selector.as_ref());
                if *all_modes && !seen.insert(format!("eigen_mode_all:{field}:{selector_key:?}")) {
                    errors.push(format!("eigen mode output '{}' requests all modes more than once", field));
                }
                for index in indices {
                    let key = (field.clone(), *index, selector_key.clone());
                    if !seen_eigen_modes.insert(key) {
                        errors.push(format!(
                            "eigen mode output '{}' requests mode {} more than once",
                            field, index
                        ));
                    }
                }
                for branch in branches {
                    let key = (field.clone(), *branch, selector_key.clone());
                    if !seen_eigen_branches.insert(key) {
                        errors.push(format!(
                            "eigen mode output '{}' requests branch {} more than once",
                            field, branch
                        ));
                    }
                }
                if let Some(selector) = sample_selector {
                    errors.extend(selector.validation_errors("eigen_mode.sample_selector"));
                }
            }
            OutputIR::DispersionCurve {
                name,
                include_branch_table: _,
            } => {
                let key = format!("dispersion:{name}");
                if !seen.insert(key) {
                    errors.push(format!(
                        "dispersion output '{}' is declared more than once",
                        name
                    ));
                }
            }
            OutputIR::EigenDiagnostics { .. } => {
                let key = "eigen_diagnostics".to_string();
                if !seen.insert(key) {
                    errors.push("eigen diagnostics output is declared more than once".to_string());
                }
            }
            OutputIR::FrequencyResponseOutput { .. }
            | OutputIR::Field { .. }
            | OutputIR::FieldAuto { .. }
            | OutputIR::FieldResolvedAuto { .. }
            | OutputIR::Scalar { .. }
            | OutputIR::ScalarAuto { .. }
            | OutputIR::ScalarResolvedAuto { .. }
            | OutputIR::Snapshot { .. }
            | OutputIR::SaveQuantity { .. }
            | OutputIR::TextureMonitor(_) => {
                errors.push(
                    "StudyIR::Eigenmodes supports only eigen_spectrum, eigen_mode, dispersion_curve, or eigen_diagnostics outputs"
                        .to_string(),
                );
            }
        }
    }
}

pub(crate) fn validate_frequency_response_outputs(outputs: &[OutputIR], errors: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    for output in outputs {
        match output {
            OutputIR::FrequencyResponseOutput { observable } => {
                let key = format!("frequency_response:{observable:?}");
                if !seen.insert(key) {
                    errors.push(format!(
                        "frequency response observable '{observable:?}' is declared more than once"
                    ));
                }
            }
            OutputIR::EigenSpectrum { .. }
            | OutputIR::EigenMode { .. }
            | OutputIR::DispersionCurve { .. }
            | OutputIR::EigenDiagnostics { .. }
            | OutputIR::Field { .. }
            | OutputIR::FieldAuto { .. }
            | OutputIR::FieldResolvedAuto { .. }
            | OutputIR::Scalar { .. }
            | OutputIR::ScalarAuto { .. }
            | OutputIR::ScalarResolvedAuto { .. }
            | OutputIR::Snapshot { .. }
            | OutputIR::SaveQuantity { .. }
            | OutputIR::TextureMonitor(_) => {
                errors.push(
                    "StudyIR::FrequencyResponse supports only frequency_response_output entries"
                        .to_string(),
                );
            }
        }
    }
}

pub(crate) fn validate_grid_asset_cell_size(
    asset: &FdmGridAssetIR,
    requested_cell_size: [f64; 3],
    errors: &mut Vec<String>,
) {
    const CELL_TOLERANCE: f64 = 1e-12;
    for axis in 0..3 {
        let requested = requested_cell_size[axis];
        let provided = asset.cell_size[axis];
        if (requested - provided).abs() > CELL_TOLERANCE * requested.max(1.0) {
            let label = ["x", "y", "z"][axis];
            errors.push(format!(
                "fdm_grid_asset for geometry '{}' has cell_size[{label}]={provided:.6e} m, but planner requested {requested:.6e} m",
                asset.geometry_name
            ));
        }
    }
}
