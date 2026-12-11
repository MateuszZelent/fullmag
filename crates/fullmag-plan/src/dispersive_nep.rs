use fullmag_ir::{
    BackendPlanIR, BackendTarget, DispersiveNepEquilibriumIR, DispersiveNepParametersIR,
    DynamicsIR, EigenDampingPolicyIR, EigenNormalizationIR, EigenOperatorConfigIR, EigenOperatorIR,
    EigenTargetIR, EquilibriumMechanicalStateIR, EquilibriumSourceIR, ExecutionPlanIR,
    ExecutionPrecision, KSamplingIR, MechanicalBoundaryConditionIR, MeshIR, ProblemIR, SamplingIR,
    SpinWaveBoundaryConditionIR, SpinWaveBoundaryConfigIR, SpinWaveBoundaryKindIR, StudyIR,
};

use crate::{fem, PlanError};
use std::collections::BTreeSet;

pub(crate) const RELAX_HANDOFF: &str = "stage_handoff:previous_relax";

pub(crate) fn plan_fem_dispersive_nep(
    problem: &ProblemIR,
    dynamics: &DynamicsIR,
    nep: &DispersiveNepParametersIR,
) -> Result<ExecutionPlanIR, PlanError> {
    let reject = |reason: &str| PlanError {
        reasons: vec![format!("dispersive_nep {reason}; fallback=none")],
    };
    let mut periodic_pairs = problem
        .mechanical_bcs
        .iter()
        .filter_map(|bc| match bc {
            MechanicalBoundaryConditionIR::Periodic { pair_id } => Some(pair_id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    periodic_pairs.sort_unstable();
    if nep.k_vector != [0.0; 3] && periodic_pairs.is_empty() {
        return Err(reject(
            "nonzero k requires declared mechanical periodic pairs on a conforming FEM cell",
        ));
    }
    if !periodic_pairs.is_empty() && nep.equilibrium_source == DispersiveNepEquilibriumIR::Relax {
        return Err(reject(
            "periodic finite_elastic_slab requires equilibrium_source='provided' with a pinned displacement; FEM CPU quasistatic relaxation does not support mechanical periodic seams",
        ));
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
    if !periodic_pairs.is_empty() && include_demag {
        return Err(reject(
            "periodic finite_elastic_slab requires demagnetization to be disabled",
        ));
    }
    let spin_wave_bc = if periodic_pairs.is_empty() {
        SpinWaveBoundaryConditionIR::default()
    } else {
        SpinWaveBoundaryConditionIR::Config(SpinWaveBoundaryConfigIR {
            kind: SpinWaveBoundaryKindIR::Floquet,
            boundary_pair_id: None,
            pair_ids: periodic_pairs.clone(),
            phase_convention: Default::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        })
    };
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
        spin_wave_bc,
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
    let periodic_axes = validate_bloch_cell(&fem.mesh, &periodic_pairs, nep.k_vector)
        .map_err(|reason| reject(&reason))?;
    if mechanics.boundary_conditions.iter().any(|bc| {
        !matches!(
            bc,
            MechanicalBoundaryConditionIR::Clamped { .. }
                | MechanicalBoundaryConditionIR::TractionFree { .. }
                | MechanicalBoundaryConditionIR::Periodic { .. }
        )
    }) || !mechanics.absorbing_boundaries.is_empty()
        || mechanics.has_piezoelectricity
        || !mechanics.acoustic_drives.is_empty()
        || mechanics.kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange
        || fem.mtj_interfaces.is_some()
        || fem.interfacial_dmi.is_some_and(|d| d != 0.0)
        || fem.bulk_dmi.is_some_and(|d| d != 0.0)
    {
        return Err(reject(
            "requires supported passive finite-slab interactions and free, clamped or matching periodic boundaries",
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
        "Dispersive NEP: requested_device={}, resolved_device=cpu, requested_engine={:?}, resolved_engine=slepc_real_eps_rational, provider=finite_elastic_slab, periodic_axis_mask={periodic_axes:#x}",
        crate::util::runtime_device_request(problem).unwrap_or("auto"), nep.engine
    ));
    Ok(plan)
}

// The Cartesian seams used by the coupled pencil must also constrain the
// static mechanical problem that supplied the equilibrium displacement.
fn validate_bloch_cell(mesh: &MeshIR, pair_ids: &[String], k: [f64; 3]) -> Result<u32, String> {
    let selected = pair_ids.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let realized = mesh
        .periodic_node_pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect::<BTreeSet<_>>();
    if selected != realized || selected.len() != pair_ids.len() {
        return Err(
            "requires mechanical periodic pairs matching all realized magnetic mesh seams".into(),
        );
    }
    let mut mask = 0u32;
    for id in selected {
        let translation = mesh
            .periodic_boundary_pairs
            .iter()
            .find(|pair| pair.pair_id == id)
            .and_then(|pair| pair.translation)
            .ok_or_else(|| format!("periodic pair '{id}' has no lattice translation"))?;
        let magnitude = translation.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
        if magnitude == 0.0 || translation.iter().any(|x| !x.is_finite()) {
            return Err(format!(
                "periodic pair '{id}' has an invalid lattice translation"
            ));
        }
        let tolerance = 1.0e-6 * magnitude;
        let mut axes = translation
            .iter()
            .enumerate()
            .filter(|(_, x)| x.abs() > tolerance);
        let Some((axis, _)) = axes.next() else {
            return Err(format!("periodic pair '{id}' has no Cartesian axis"));
        };
        if axes.next().is_some() || mask & (1 << axis) != 0 {
            return Err(format!(
                "periodic pair '{id}' must supply a distinct Cartesian axis"
            ));
        }
        mask |= 1 << axis;
    }
    if k.iter()
        .enumerate()
        .any(|(axis, component)| *component != 0.0 && mask & (1 << axis) == 0)
    {
        return Err("requires k_vector to lie in the declared periodic axes".into());
    }
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{MeshPeriodicBoundaryPairIR, MeshPeriodicNodePairIR};

    #[test]
    fn dispersive_nep_requires_matched_cartesian_bloch_seams() {
        let mut mesh = MeshIR {
            periodic_boundary_pairs: vec![MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".into(),
                source_marker: None,
                destination_marker: None,
                marker_a: 1,
                marker_b: 2,
                translation: Some([45e-9, 0.0, 0.0]),
                tolerance: None,
                axis_hint: None,
                orientation: None,
                pairing_policy: None,
            }],
            periodic_node_pairs: vec![MeshPeriodicNodePairIR {
                pair_id: "x_faces".into(),
                node_a: 0,
                node_b: 1,
            }],
            ..MeshIR::default()
        };
        let pairs = ["x_faces".to_owned()];
        for kx in [-2e6, 0.0, 2e6] {
            assert_eq!(validate_bloch_cell(&mesh, &pairs, [kx, 0.0, 0.0]), Ok(1));
        }
        assert!(validate_bloch_cell(&mesh, &pairs, [0.0, 1.0, 0.0]).is_err());
        assert!(validate_bloch_cell(&mesh, &[], [0.0; 3]).is_err());
        mesh.periodic_boundary_pairs[0].translation = Some([45e-9, 1e-9, 0.0]);
        assert!(validate_bloch_cell(&mesh, &pairs, [2e6, 0.0, 0.0]).is_err());
    }
}
