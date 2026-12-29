//! Admissible magnetic H1(P2) problems. The modal proxy used by RF must not
//! enable P2 for standalone eigenproblems or change the mechanics order.
use crate::error::PlanError;
use fullmag_ir::{
    BackendTarget, EigenOperatorIR, EnergyTermIR, EquilibriumSourceIR, ExecutionPrecision,
    InitialMagnetizationIR, MaterialIR, MeshIR, ProblemIR, RelaxationAlgorithmIR,
    RequestedFemDemagIR, ResolvedFemDemagIR, SpinWaveBoundaryKindIR, StudyIR,
};

fn reject(reason: impl AsRef<str>) -> PlanError {
    PlanError { reasons: vec![format!("P2 magnetization: {}", reason.as_ref())] }
}

pub(crate) fn requested(problem: &ProblemIR) -> bool {
    problem.requests_p2_magnetization()
}

pub(super) fn validate_request(problem: &ProblemIR) -> Result<bool, PlanError> {
    if !requested(problem) {
        return Ok(false);
    }
    validate_uniform_request(problem)?;
    Ok(true)
}

fn requests_dg0_problem(problem: &ProblemIR) -> bool {
    problem.magnets.len() > 1 && matches!(&problem.study,
        StudyIR::FrequencyResponse { equilibrium: EquilibriumSourceIR::Provided, .. }
        | StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, mechanics: None, ..
        })
}

// P1 on a mapped cell has the same initial operator scope as magnetic P2.
// Keep the field-order decision separate from the shared validation.
fn validate_uniform_request(problem: &ProblemIR) -> Result<(), PlanError> {
    if crate::util::mesh_workflow_metadata(problem)
        .and_then(|workflow| workflow.get("fem"))
        .and_then(|geometry| geometry.get("order"))
        .is_some_and(|order| order.as_u64() != Some(1))
    {
        return Err(reject(
            "requires Tet4 connectivity (mesh_workflow.fem.order=1). Set study.fem_magnetization_order(2) separately",
        ));
    }
    if problem.backend_policy.requested_backend != BackendTarget::Fem
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || crate::util::runtime_device_request(problem) != Some("cpu")
        || problem.backend_policy.discretization_hints.as_ref()
            .and_then(|h| h.fem.as_ref()).is_some_and(|f| f.gpu_bb_preconditioner.is_some())
    {
        return Err(reject("requires FEM CPU in double precision without GPU options"));
    }
    if problem.requests_lagrange_consistent() {
        validate_lagrange_request(problem)?;
    }
    match &problem.study {
        StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::TangentNewton, mechanics: None, ..
        } if problem.requests_lagrange_consistent() => {}
        StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, mechanics: None, ..
        } => {}
        StudyIR::FrequencyResponse {
            equilibrium: EquilibriumSourceIR::Provided | EquilibriumSourceIR::RelaxedInitialState,
            operator, k_sampling, spin_wave_bc, magnetostatic_bc, excitation,
            solver_policy, include_mechanics: false, ..
        } if operator.kind == EigenOperatorIR::LinearizedLlg
            && k_sampling.as_ref().is_none_or(|k| k.is_single_gamma())
            && solver_policy.as_ref().and_then(|p| p.method)
                != Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference)
            && spin_wave_bc.kind() == SpinWaveBoundaryKindIR::Free
            && magnetostatic_bc.is_open() && excitation.spatial_profile.is_none() => {}
        _ => return Err(reject(
            "requires PG-BB relaxation or uniform driven linearized LLG at k=0 with free exchange boundaries and a provided equilibrium",
        )),
    }
    if (problem.magnets.len() != 1 && !requests_dg0_problem(problem))
        || problem.magnets.iter().any(|m| m.absorbing_boundary.is_some()
            || m.initial_magnetization != problem.magnets[0].initial_magnetization)
        || !problem.object_regions.is_empty() || !problem.material_parameter_fields.is_empty()
        || !problem.voronoi_fields.is_empty() || !problem.magnetization_constraints.is_empty()
        || !problem.couplings.is_empty() || !problem.current_modules.is_empty()
        || !problem.field_drives.is_empty() || !problem.mask_field_drives.is_empty()
        || !problem.solved_antenna_drives.is_empty() || !problem.spin_torque_modules.is_empty()
        || !problem.spin_transport_modules.is_empty() || problem.current_density.is_some()
        || problem.stt_degree.is_some() || problem.temperature.is_some()
        || problem.thermodynamics.is_some() || problem.pbc.is_some()
        || !problem.exchange_bias_interfaces.is_empty() || !problem.interfacial_anisotropies.is_empty()
        || !problem.tunnel_barriers.is_empty()
    {
        return Err(reject("requires the same initial direction in every magnetic body and no constraints, PBC, transport or extra drives"));
    }
    match problem.magnets[0].initial_magnetization.as_ref() {
        Some(InitialMagnetizationIR::Uniform { .. }) => {}
        Some(InitialMagnetizationIR::PresetTexture { preset_kind, .. }) if preset_kind == "uniform" => {}
        Some(InitialMagnetizationIR::SampledField { .. }) if problem.requests_lagrange_consistent() => return Err(reject(
            "sampled_field lacks a verified P2 Lagrange basis and formulation",
        )),
        Some(InitialMagnetizationIR::SampledField { .. }) if !requested(problem) => return Err(reject(
            "sampled_field has no mapped P1 support mask or curved topology identity. Use a uniform initializer and a mapped study handoff",
        )),
        Some(InitialMagnetizationIR::SampledField { .. }) => return Err(reject(
            "sampled_field has no Bernstein coefficient map; use a uniform initializer and a mapped study handoff",
        )),
        _ => return Err(reject("requires a uniform initial direction")),
    }
    for term in &problem.energy_terms {
        match term {
            EnergyTermIR::Exchange | EnergyTermIR::Zeeman { .. }
            | EnergyTermIR::Demag { realization: RequestedFemDemagIR::Auto
                | RequestedFemDemagIR::PoissonRobin | RequestedFemDemagIR::PoissonDirichlet } => {}
            _ => return Err(reject("supports exchange, constant Zeeman and Poisson airbox demag only")),
        }
    }
    Ok(())
}

fn validate_lagrange_request(problem: &ProblemIR) -> Result<(), PlanError> {
    let device = problem.problem_meta.runtime_metadata.get("runtime_selection")
        .and_then(|selection| selection.get("device")).and_then(|device| device.as_str());
    if problem.backend_policy.discretization_hints.as_ref().and_then(|hints| hints.fem.as_ref())
        .and_then(|fem| fem.demag_solver_policy.as_ref())
        .is_some_and(|policy| !policy.gpu_strategy.trim().eq_ignore_ascii_case("auto"))
    {
        return Err(reject("lagrange_consistent does not support a GPU demagnetization strategy"));
    }
    if device != Some("cpu") || problem.magnets.len() != 1 {
        return Err(reject("lagrange_consistent requires explicit CPU and one uniform magnetic material"));
    }
    match &problem.study {
        StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::TangentNewton, dynamics: None, stop,
            mechanics: None, ..
        } => {
            if !stop.torque_tolerance_apm.is_some_and(|tol| tol > 0.0 && tol <= 0.003)
                || stop.energy_tolerance_j.is_some() || stop.max_relaxation_time_s.is_some()
            {
                return Err(reject("tangent_newton requires a torque stop <= 0.003 A/m and no energy or time stop"));
            }
        }
        StudyIR::FrequencyResponse {
            equilibrium: EquilibriumSourceIR::RelaxedInitialState,
            frequencies_hz, excitation, damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
            solver_policy: Some(policy), ..
        } if policy.method == Some(fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32) => {
            if frequencies_hz.values_hz.len() != 1 || excitation.spatial_profile.is_some()
                || excitation.phase_rad != 0.0 || excitation.field_au_per_m.iter().all(|&v| v == 0.0)
            {
                return Err(reject("lagrange_direct_fp32 requires one frequency and a uniform nonzero RF drive at zero phase"));
            }
        }
        _ => return Err(reject(
            "lagrange_consistent requires tangent_newton or lagrange_direct_fp32 with a relaxed predecessor and damping",
        )),
    }
    Ok(())
}

pub(crate) fn validate_mapped_request(problem: &ProblemIR, mesh: &MeshIR) -> Result<(), String> {
    validate_uniform_request(problem).map_err(|error| {
        error.reasons.join(", ").replace("P2 magnetization:", "Mapped magnetization:")
    })?;
    let order = problem.backend_policy.discretization_hints.as_ref()
        .and_then(|h| h.fem.as_ref()).map(|f| f.order);
    if !matches!(order, Some(1 | 2)) || mesh.element_markers.len() != mesh.cell_count()
        || !mesh.element_markers.contains(&0)
        || !mesh.periodic_node_pairs.is_empty() || !mesh.periodic_boundary_pairs.is_empty()
    {
        return Err("requires nonperiodic shared-domain air and P1 or P2 magnetization".into());
    }
    let mut body = mesh.element_markers.iter().copied().filter(|&m| m != 0);
    if requests_dg0_problem(problem) {
        if body.next().is_none() {
            return Err("Mapped DG0 requires positive magnetic markers".into());
        }
    } else if body.next().is_none_or(|first| body.any(|marker| marker != first)) {
        return Err("requires a single positive magnetic marker".into());
    }
    let terms = &problem.energy_terms;
    if terms.len() != 3 || !terms.iter().any(|e| matches!(e, EnergyTermIR::Exchange))
        || !terms.iter().any(|e| matches!(e, EnergyTermIR::Demag { .. }))
        || !terms.iter().any(|e| matches!(e, EnergyTermIR::Zeeman { b } if b.iter().all(|v| v.is_finite())))
        || matches!(&problem.study, StudyIR::FrequencyResponse { operator, .. } if !operator.include_demag)
    {
        return Err("requires exchange, one finite uniform Zeeman field and open Poisson demagnetization".into());
    }
    Ok(())
}

pub(super) fn validate_space(
    mesh: &MeshIR,
    material: &MaterialIR,
    demag: Option<ResolvedFemDemagIR>,
    lagrange: bool,
) -> Result<(), PlanError> {
    let physical_airbox = demag.is_some_and(|d| d.is_poisson())
        && material.saturation_magnetisation.is_finite() && material.saturation_magnetisation > 0.
        && material.exchange_stiffness.is_finite() && material.exchange_stiffness > 0.;
    if lagrange && (!physical_airbox || !material.damping.is_finite() || material.damping < 0.) {
        return Err(reject("lagrange_consistent requires positive Ms and A, constant damping and a Dirichlet or Robin Poisson airbox"));
    }
    if mesh.quadratic_geometry.is_some() {
        if !physical_airbox {
            return Err(PlanError { reasons: vec![
                "Mapped CPU requires positive Ms and A and resolved airbox Poisson. fallback=none".into(),
            ] });
        }
        // validate_quadratic_geometry has already checked Tet4 and every edge.
        // P1 need not build the edge space just to count the P2 coefficients.
    } else {
        mesh.p2_tet4_dof_count().map_err(reject)?;
    }
    if demag.is_some_and(|d| !d.is_poisson()) {
        return Err(reject("only Poisson Dirichlet/Robin airbox demag is supported"));
    }
    if material.ms_field.is_some() || material.a_field.is_some() || material.alpha_field.is_some()
        || material.exchange_stiffness_perp.is_some() || material.a_perp_field.is_some()
        || material.ku_field.is_some() || material.ku2_field.is_some()
        || material.kc1_field.is_some() || material.kc2_field.is_some() || material.kc3_field.is_some()
        || material.dind_field.is_some() || material.dbulk_field.is_some()
        || [material.uniaxial_anisotropy, material.uniaxial_anisotropy_k2,
            material.cubic_anisotropy_kc1, material.cubic_anisotropy_kc2,
            material.cubic_anisotropy_kc3, material.interfacial_dmi, material.bulk_dmi]
            .into_iter().any(|v| v.is_some())
    {
        return Err(reject("requires scalar uniform Ms, exchange and damping without anisotropy or DMI"));
    }
    Ok(())
}
