use fullmag_ir::{
    BackendPlanIR, BackendTarget, DispersiveNepEquilibriumIR, DispersiveNepParametersIR,
    DynamicsIR, EigenDampingPolicyIR, EigenNormalizationIR, EigenOperatorConfigIR, EigenOperatorIR,
    EigenTargetIR, EquilibriumMechanicalStateIR, EquilibriumSourceIR, ExecutionPlanIR,
    ExecutionPrecision, KSamplingIR, MechanicalBoundaryConditionIR, ProblemIR, SamplingIR, StudyIR,
};

use crate::{fem, PlanError};

pub(crate) const RELAX_HANDOFF: &str = "stage_handoff:previous_relax";

pub(crate) fn plan_fem_dispersive_nep(
    problem: &ProblemIR,
    dynamics: &DynamicsIR,
    nep: &DispersiveNepParametersIR,
) -> Result<ExecutionPlanIR, PlanError> {
    let reject = |reason: &str| PlanError {
        reasons: vec![format!("dispersive_nep {reason}; fallback=none")],
    };
    if nep.k_vector != [0.0; 3] {
        return Err(reject("finite_elastic_slab requires k=0"));
    }
    if nep.equilibrium_source == DispersiveNepEquilibriumIR::Provided
        && problem
            .equilibrium_mechanical_state
            .as_ref()
            .and_then(|state| state.u0_sha256.as_deref())
            .is_none_or(|hash| {
                hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    {
        return Err(reject(
            "requires a SHA-256 pin for the provided equilibrium displacement",
        ));
    }
    if problem.study.disables_mechanics() {
        return Err(reject(
            "finite_elastic_slab requires magnetoelastic mechanics",
        ));
    }
    if problem.current_density.is_some_and(|j| j != [0.0; 3])
        || !problem.spin_torque_modules.is_empty()
        || !problem.solved_antenna_drives.is_empty()
        || problem.field_drives.iter().any(|drive| {
            drive.enabled && crate::util::drive_activation_is_active(&drive.activation, problem)
        })
    {
        return Err(reject(
            "requires a passive static equilibrium without active drives",
        ));
    }

    // Lower the same coupled FEM blocks used by the magnon-polaron solver.
    // The preview may precede the relaxation. Its marker is never a certificate
    // and cannot pass execution-time validation.
    let mut carrier = problem.clone();
    if carrier.equilibrium_mechanical_state.is_none()
        && nep.equilibrium_source == DispersiveNepEquilibriumIR::Relax
    {
        carrier.equilibrium_mechanical_state = Some(EquilibriumMechanicalStateIR {
            u0_tensor_id: RELAX_HANDOFF.into(),
            u0_sha256: None,
            eps0_tensor_id: None,
            elastic_residual_norm: 0.0,
            producer: None,
        });
    }
    let include_demag = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }));
    carrier.study = StudyIR::Eigenmodes {
        dynamics: dynamics.clone(),
        operator: EigenOperatorConfigIR {
            kind: EigenOperatorIR::Full2x2,
            include_demag,
        },
        count: nep.max_candidates,
        target: EigenTargetIR::FrequencyWindow {
            frequency_min_hz: nep.frequency_min_hz,
            frequency_max_hz: nep.frequency_max_hz,
        },
        equilibrium: EquilibriumSourceIR::Provided,
        k_sampling: Some(KSamplingIR::Single {
            k_vector: nep.k_vector,
        }),
        bias_field_sweep: None,
        normalization: EigenNormalizationIR::UnitL2,
        damping_policy: EigenDampingPolicyIR::Include,
        spin_wave_bc: Default::default(),
        magnetostatic_bc: Default::default(),
        mode_tracking: None,
        include_mechanics: true,
        equilibrium_mechanics: None,
        mechanical_damping_policy: Some(EigenDampingPolicyIR::Include),
        sampling: SamplingIR {
            outputs: Vec::new(),
            table_autosave: None,
            stage_autosave: None,
        },
    };

    let mut plan = fem::plan_fem_eigen(&carrier, BackendTarget::Fem)?;
    let BackendPlanIR::FemEigen(fem) = &plan.backend_plan else {
        unreachable!("the dispersive NEP uses the coupled FEM block plan");
    };
    let mechanics = fem
        .mechanical_plan
        .as_ref()
        .ok_or_else(|| reject("requires the resolved elastic layer"))?;
    if fem.fe_order != 1
        || fem.precision != ExecutionPrecision::Double
        || mechanics.displacement_order != 1
        || mechanics.use_taylor_hood_p2_p1
    {
        return Err(reject("requires FP64 P1 magnetization and P1 displacement"));
    }
    if !fem.mesh.periodic_node_pairs.is_empty()
        || mechanics.boundary_conditions.iter().any(|bc| {
            !matches!(
                bc,
                MechanicalBoundaryConditionIR::Clamped { .. }
                    | MechanicalBoundaryConditionIR::TractionFree { .. }
            )
        })
        || !mechanics.absorbing_boundaries.is_empty()
        || mechanics.has_piezoelectricity
        || !mechanics.acoustic_drives.is_empty()
        || mechanics.kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange
        || fem.mtj_interfaces.is_some()
        || fem.interfacial_dmi.is_some_and(|d| d != 0.0)
        || fem.bulk_dmi.is_some_and(|d| d != 0.0)
    {
        return Err(reject(
            "requires supported passive finite-slab interactions and free or clamped boundaries",
        ));
    }
    if !mechanics
        .materials_voigt_lab
        .iter()
        .any(|material| material.magnetostriction_law.is_some())
    {
        return Err(reject(
            "requires coupled magnetic and elastic degrees of freedom",
        ));
    }
    // The ordinary modal selection only described the reused assembly carrier.
    plan.provenance.fem_eigen_execution_resolution = None;
    plan.provenance.notes.retain(|note| {
        !note.contains("FEM eigen execution") && !note.starts_with("study: eigenmodes")
    });
    plan.provenance.notes.push(format!(
        "Dispersive NEP: requested_device={}, resolved_device=cpu, requested_engine={:?}, resolved_engine=slepc_real_eps_rational, provider=finite_elastic_slab",
        crate::util::runtime_device_request(problem).unwrap_or("auto"), nep.engine
    ));
    Ok(plan)
}
