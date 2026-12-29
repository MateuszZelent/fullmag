//! Fail-closed admission for the runner-assembled FEM modal operators.
//!
//! The reference eigensolver diagonalizes `K u = lambda M u` and maps `lambda`
//! to `omega = gamma0 lambda`. That equals the linearized LLG spectrum only when
//! `K` commutes with the 90 degree rotation of the tangent plane. See
//! `docs/physics/0600-fem-eigenmodes-linearized-llg.md`, "Reference solver
//! admission".

use super::eigen_anisotropy::{volume_anisotropy_field_at_node, volume_anisotropy_hessian_tangent};
use super::eigen_math::{add_vector, dot, normalize_vector};
use super::eigen_operator::has_any_dmi;
use crate::types::RunError;
use fullmag_engine::{EffectiveFieldObservables, Vector3};
use fullmag_ir::FemEigenPlanIR;

/// Largest tangent-plane splitting admitted, relative to the local restoring
/// field. It bounds the relative frequency error of a uniform mode.
const TANGENT_ISOTROPY_TOLERANCE: f64 = 1.0e-3;

const NATIVE_WINDOW_HINT: &str = "Use operator=\"full_2x2\" with target=\"frequency_window\" and damping_policy=\"ignore\", which selects the native gyrotropic solver.";
const NATIVE_AIRBOX_HINT: &str = "Use operator=\"full_2x2\" with include_demag=true, magnetostatic_bc=\"open_airbox_k0\" and a frequency_window or nearest target, which selects the native gyrotropic solver.";

/// Reject a request for dynamic demag that the selected route does not assemble.
/// The runner-owned `K` contains only the static demag field, so publishing its
/// spectrum would silently drop the dipolar part of the operator.
pub(super) fn reject_unassembled_dynamic_demag(
    plan: &FemEigenPlanIR,
    native_provider_assembles_dynamic_demag: bool,
) -> Result<(), RunError> {
    if !plan.operator.include_demag || native_provider_assembles_dynamic_demag {
        return Ok(());
    }
    Err(RunError {
        message: "fem_eigen_dynamic_demag_unavailable: include_demag=true, but the resolved modal route assembles no dynamic demagnetization operator, so its frequencies would be wrong. Use operator=\"full_2x2\" with a frequency_window or nearest target and magnetostatic_bc=\"open_airbox_k0\", \"periodic_airbox_k0\" or \"floquet_airbox\", or set include_demag=false to request a spectrum without demagnetization."
            .to_string(),
    })
}

/// Reject DMI on the reference solver. DMI couples the two tangent components
/// and splits the +k and -k branches, which `K u = lambda M u` cannot separate.
pub(super) fn reject_reference_dmi(plan: &FemEigenPlanIR) -> Result<(), RunError> {
    if has_any_dmi(plan) {
        return Err(reference_physics_error(
            "the Dzyaloshinskii-Moriya interaction",
            NATIVE_WINDOW_HINT,
        ));
    }
    Ok(())
}

/// Reject volume or surface anisotropy that makes the tangent-plane stiffness
/// anisotropic around the equilibrium. Anisotropy with its axis along the
/// equilibrium stays admitted: it only shifts the restoring field.
pub(super) fn reject_reference_anisotropic_stiffness(
    plan: &FemEigenPlanIR,
    active_nodes: &[usize],
    observables: &EffectiveFieldObservables,
    equilibrium: &[Vector3],
    bases: &[(Vector3, Vector3)],
) -> Result<(), RunError> {
    let surface_axis = plan
        .spin_wave_bc
        .surface_anisotropy_ks()
        .filter(|ks| *ks != 0.0)
        .and(plan.spin_wave_bc.surface_anisotropy_axis())
        .map(normalize_vector);
    for &node in active_nodes {
        let m = equilibrium[node];
        let (e1, e2) = bases[node];
        let hessian = volume_anisotropy_hessian_tangent(m, e1, e2, plan, node);
        let parallel_field = parallel_field_a_per_m(plan, observables, m, node);
        if !volume_stiffness_admitted(
            hessian,
            parallel_field,
            plan.operator.kind.is_fem_full_tangent(),
        ) {
            return Err(reference_physics_error(
                &format!("magnetocrystalline anisotropy that is not isotropic around the equilibrium (first at mesh node {node})"),
                NATIVE_WINDOW_HINT,
            ));
        }
        if let Some(axis) = surface_axis {
            if !(dot(e1, axis).hypot(dot(e2, axis)) <= TANGENT_ISOTROPY_TOLERANCE) {
                return Err(reference_physics_error(
                    &format!("surface anisotropy whose axis is not along the equilibrium (first at mesh node {node})"),
                    NATIVE_AIRBOX_HINT,
                ));
            }
        }
    }
    Ok(())
}

fn parallel_field_a_per_m(
    plan: &FemEigenPlanIR,
    observables: &EffectiveFieldObservables,
    m: Vector3,
    node: usize,
) -> f64 {
    let mut field = volume_anisotropy_field_at_node(m, plan, node);
    if plan.enable_exchange {
        field = add_vector(field, observables.exchange_field[node]);
    }
    if plan.enable_demag {
        field = add_vector(field, observables.demag_field[node]);
    }
    if plan.external_field.is_some() {
        field = add_vector(field, observables.external_field[node]);
    }
    dot(m, field)
}

/// The scalar operator has no Hessian term at all, so for it even an isotropic
/// Hessian is missing physics. Comparisons are written to reject NaN.
fn volume_stiffness_admitted(
    hessian: [[f64; 2]; 2],
    parallel_field: f64,
    full_tangent: bool,
) -> bool {
    let mean = 0.5 * (hessian[0][0] + hessian[1][1]);
    let splitting = (0.5 * (hessian[0][0] - hessian[1][1])).hypot(hessian[0][1]);
    let restoring_field = (parallel_field + mean).abs();
    let missing = if full_tangent {
        splitting
    } else {
        splitting + mean.abs()
    };
    missing <= TANGENT_ISOTROPY_TOLERANCE * restoring_field
}

fn reference_physics_error(term: &str, hint: &str) -> RunError {
    RunError {
        message: format!(
            "fem_eigen_reference_operator_unsupported_physics: the reference eigensolver has no gyrotropic coupling and gives wrong frequencies for {term}. {hint}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fem::eigen_tests::minimal_native_modal_plan;

    #[test]
    fn requested_dynamic_demag_needs_a_provider_that_assembles_it() {
        let mut plan = minimal_native_modal_plan();
        assert!(reject_unassembled_dynamic_demag(&plan, false).is_ok());

        plan.enable_demag = true;
        plan.operator.include_demag = true;
        assert!(reject_unassembled_dynamic_demag(&plan, true).is_ok());
        let error = reject_unassembled_dynamic_demag(&plan, false)
            .expect_err("static demag alone must not stand in for dynamic demag");
        assert!(error.message.starts_with("fem_eigen_dynamic_demag_unavailable"));
    }

    #[test]
    fn dmi_is_rejected_from_plan_material_and_field_sources() {
        let clean = minimal_native_modal_plan();
        assert!(reject_reference_dmi(&clean).is_ok());

        let mut from_plan = clean.clone();
        from_plan.bulk_dmi = Some(2.5e-3);
        let mut from_material = clean.clone();
        from_material.material.interfacial_dmi = Some(1.0e-3);
        let mut from_field = clean;
        from_field.material.dbulk_field = Some(vec![0.0, 1.0e-3, 0.0, 0.0]);
        for plan in [from_plan, from_material, from_field] {
            let error = reject_reference_dmi(&plan).expect_err("DMI must fail closed");
            assert!(error
                .message
                .starts_with("fem_eigen_reference_operator_unsupported_physics"));
        }
    }

    #[test]
    fn isotropic_hessian_is_admitted_only_by_the_full_tangent_operator() {
        let easy_axis_cubic = [[2.0e4, 0.0], [0.0, 2.0e4]];
        assert!(volume_stiffness_admitted(easy_axis_cubic, 4.0e4, true));
        assert!(!volume_stiffness_admitted(easy_axis_cubic, 4.0e4, false));
    }

    #[test]
    fn split_or_coupled_tangent_stiffness_is_rejected() {
        assert!(!volume_stiffness_admitted([[-2.0e4, 0.0], [0.0, 0.0]], 4.0e4, true));
        assert!(!volume_stiffness_admitted([[0.0, 1.0e3], [1.0e3, 0.0]], 4.0e4, true));
        assert!(!volume_stiffness_admitted([[f64::NAN, 0.0], [0.0, 0.0]], 4.0e4, true));
    }

    #[test]
    fn vanishing_hessian_is_admitted_even_without_a_restoring_field() {
        assert!(volume_stiffness_admitted([[0.0; 2]; 2], 0.0, true));
        assert!(volume_stiffness_admitted([[0.0; 2]; 2], 4.0e4, false));
    }
}
