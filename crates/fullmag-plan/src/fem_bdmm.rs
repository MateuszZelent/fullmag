//! Physical FEM unit cell shared by the planner and modal publication.
//! Translations are read from the selected seams, never inferred from a box.
use std::f64::consts::TAU;

use fullmag_ir::{
    EigenDampingPolicyIR, EigenNormalizationIR, EigenOperatorIR, EigenTargetIR,
    EquilibriumSourceIR, ExecutionMode, ExecutionPrecision, FemEigenPlanIR, KSamplingIR,
    MagnetostaticBoundaryConditionIR, ProblemIR, SpinWaveBoundaryKindIR, StudyIR,
};

use crate::{error::PlanError, util::runtime_device_request};

type Vector = [f64; 3];

#[derive(Debug)]
pub struct BlochLattice {
    pub translations_m: Vec<Vector>,
    pub reciprocal_rad_per_m: Vec<Vector>,
}

fn invalid(reason: &str) -> String {
    format!("fem_bdmm: {reason}; fallback=none")
}

pub(super) fn validate_request(problem: &ProblemIR) -> Result<(), PlanError> {
    let fail = |reason| PlanError {
        reasons: vec![invalid(reason)],
    };
    let StudyIR::Eigenmodes {
        operator,
        k_sampling,
        target,
        spin_wave_bc,
        magnetostatic_bc,
        ..
    } = &problem.study
    else {
        return Err(fail("requires eigenmodes"));
    };
    let requested = problem.problem_meta.runtime_metadata.get("runtime_selection")
        .and_then(|v| v.get("device")).and_then(|v| v.as_str());
    if requested != Some("cpu") || runtime_device_request(problem) != Some("cpu")
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || problem.validation_profile.execution_mode != ExecutionMode::Strict
    {
        return Err(fail("select strict FEM, device='cpu' and double precision"));
    }
    if !operator.kind.is_fem_full_tangent() {
        return Err(fail(
            "harmonics and thickness_modes are FDM-only trial-space limits",
        ));
    }
    if spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet
        || !matches!(k_sampling, Some(KSamplingIR::Path { .. }))
        || !matches!(target, EigenTargetIR::FrequencyWindow { .. })
    {
        return Err(fail(
            "requires Floquet pairs, a KPath and a frequency window",
        ));
    }
    let has_demag = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }));
    if has_demag != operator.include_demag || *magnetostatic_bc != boundary(has_demag) {
        return Err(fail(
            "use floquet_airbox with demag, or open with demag disabled",
        ));
    }
    Ok(())
}

fn boundary(demag: bool) -> MagnetostaticBoundaryConditionIR {
    if demag {
        MagnetostaticBoundaryConditionIR::FloquetAirbox
    } else {
        MagnetostaticBoundaryConditionIR::Open
    }
}

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: Vector) -> f64 {
    dot(a, a).sqrt()
}

fn subtract(a: Vector, factor: f64, b: Vector) -> Vector {
    std::array::from_fn(|i| a[i] - factor * b[i])
}

impl BlochLattice {
    // Update the dual basis with a Gram-Schmidt residual. This works for
    // oblique lattices of rank one or two embedded in 3D as well as rank three.
    fn from_translations(axes: impl IntoIterator<Item = Vector>) -> Result<Self, String> {
        let mut translations: Vec<Vector> = Vec::new();
        let mut dual: Vec<Vector> = Vec::new();
        for a in axes {
            let length = norm(a);
            if !length.is_finite() || length <= 0.0 {
                return Err(invalid("non-finite or zero seam translation"));
            }
            if translations
                .iter()
                .any(|b| norm(subtract(a, 1., *b)).min(norm(subtract(a, -1., *b))) <= 1e-9 * length)
            {
                // A magnetic seam and its air seam can share a translation.
                continue;
            }
            let mut residual = a;
            for (&b, &g) in translations.iter().zip(&dual) {
                residual = subtract(residual, dot(a, g), b);
            }
            let length_squared = dot(residual, residual);
            if translations.len() == 3
                || !length_squared.is_finite()
                || length_squared <= 1e-16 * length * length
            {
                return Err(invalid("ambiguous or linearly dependent cell translations"));
            }
            let new_dual = residual.map(|x| x / length_squared);
            for g in &mut dual {
                *g = subtract(*g, dot(a, *g), new_dual);
            }
            translations.push(a);
            dual.push(new_dual);
        }
        if translations.is_empty() {
            return Err(invalid("missing physical periodic seams"));
        }
        for (i, &a) in translations.iter().enumerate() {
            for (j, &g) in dual.iter().enumerate() {
                let error = dot(a, g) - if i == j { 1.0 } else { 0.0 };
                if !error.is_finite() || error.abs() > 1e-8 {
                    return Err(invalid("ill-conditioned reciprocal lattice"));
                }
            }
        }
        Ok(Self {
            translations_m: translations,
            reciprocal_rad_per_m: dual.into_iter().map(|g| g.map(|v| TAU * v)).collect(),
        })
    }

    fn accepts(&self, k: Vector) -> bool {
        let mut residual = k;
        for (&a, &g) in self.translations_m.iter().zip(&self.reciprocal_rad_per_m) {
            residual = subtract(residual, dot(k, a) / TAU, g);
        }
        norm(k).is_finite() && norm(residual) <= 1e-8 * norm(k).max(1.0)
    }
}

/// Validate the complete path before entering the per-sample solver. A single
/// Gamma subproblem may subsequently use the periodic zero-phase gauge.
pub fn lattice(plan: &FemEigenPlanIR) -> Result<BlochLattice, String> {
    // A modal-only Ks is absent from the certified static state.
    if plan.spin_wave_bc.surface_anisotropy_ks().is_some()
        || plan.spin_wave_bc.surface_anisotropy_axis().is_some()
    {
        return Err(invalid("Floquet BDMM cannot add modal-only surface anisotropy"));
    }
    if !matches!(plan.operator.kind, EigenOperatorIR::Bdmm(_))
        || !plan.operator.kind.is_fem_full_tangent()
        || plan.fe_order != 1
        || plan.precision != ExecutionPrecision::Double
        || !matches!(plan.target, EigenTargetIR::FrequencyWindow { .. })
        || plan.damping_policy != EigenDampingPolicyIR::Ignore
        || plan.normalization != EigenNormalizationIR::UnitL2
        || plan.spin_wave_bc.kind() != SpinWaveBoundaryKindIR::Floquet
        || plan.operator.include_demag != plan.enable_demag
        || plan.magnetostatic_bc != boundary(plan.enable_demag)
        || !matches!(
            plan.equilibrium,
            EquilibriumSourceIR::Provided | EquilibriumSourceIR::RelaxedInitialState
        )
        || !plan.bias_field_samples.is_empty()
        || plan.mode_tracking.is_some()
        || plan.include_mechanics
        || plan.mechanical_plan.is_some()
        || plan.mtj_interfaces.is_some()
        || plan.k0_kittel_validation.is_some()
        || plan.dispersion_validation.is_some()
    {
        return Err(invalid("requires conservative full P1 FP64 Floquet modes without sweeps, validation overrides, mechanics or MTJ interfaces"));
    }
    let Some(KSamplingIR::Path {
        points,
        samples_per_segment,
        closed,
    }) = &plan.k_sampling
    else {
        return Err(invalid("a signed KPath is required"));
    };
    if points.len() < 2
        || samples_per_segment.len() != points.len() - usize::from(!*closed)
        || samples_per_segment.contains(&0)
        || points.iter().all(|p| p.k_vector == [0.; 3])
    {
        return Err(invalid("the path must sample a nonzero wavevector"));
    }
    let selected = plan.spin_wave_bc.boundary_pair_ids();
    let mut translations = Vec::new();
    for pair in &plan.mesh.periodic_boundary_pairs {
        if !selected.is_empty() && !selected.contains(&pair.pair_id.as_str()) {
            continue;
        }
        if !plan.enable_demag && pair.translation.is_none() {
            return Err(invalid("the magnetic Floquet pencil requires explicit seam translations"));
        }
        let translation = crate::fem::eigen_policy_floquet_pair_translation(plan, pair)
            .ok_or_else(|| invalid("missing translation for a selected boundary pair"))?;
        let mut found = false;
        for nodes in plan
            .mesh
            .periodic_node_pairs
            .iter()
            .filter(|n| n.pair_id == pair.pair_id)
        {
            let get = |i: u32| {
                plan.mesh
                    .nodes
                    .get(i as usize)
                    .copied()
                    .ok_or_else(|| invalid("invalid periodic node index"))
            };
            let delta = subtract(get(nodes.node_b)?, 1.0, get(nodes.node_a)?);
            let mismatch = norm(subtract(delta, 1., translation));
            if !mismatch.is_finite()
                || mismatch > (1e-7 * norm(translation)).max(pair.tolerance.unwrap_or(0.0))
            {
                return Err(invalid(
                    "node displacement differs from the declared seam translation",
                ));
            }
            found = true;
        }
        if !found {
            return Err(invalid("a selected boundary has no periodic node pairs"));
        }
        translations.push(translation);
    }
    if selected.iter().any(|id| {
        !plan
            .mesh
            .periodic_boundary_pairs
            .iter()
            .any(|p| p.pair_id == *id)
    }) {
        return Err(invalid("unknown Floquet pair selector"));
    }
    let lattice = BlochLattice::from_translations(translations)?;
    if points.iter().any(|p| !lattice.accepts(p.k_vector)) {
        return Err(invalid(
            "wavevector has a component outside the periodic subspace",
        ));
    }
    if plan.enable_demag {
        // The current Poisson airbox has open outer facets in at least one
        // direction. A triply periodic potential needs a separate zero mode.
        if lattice.translations_m.len() == 3
            || lattice
                .translations_m
                .iter()
                .any(|a| a.iter().filter(|v| v.abs() > 1e-9 * norm(*a)).count() != 1)
        {
            return Err(invalid(
                "the magnetic Poisson airbox supports one or two Cartesian periods",
            ));
        }
        if plan.air_box_config.is_none() || !plan.demag_realization.is_some_and(|r| r.is_poisson())
        {
            return Err(invalid(
                "dynamic demagnetization requires a shared Poisson airbox",
            ));
        }
    } else if plan.material.ms_field.as_ref().is_some_and(|ms| {
        let mut magnetic = ms.iter().copied().filter(|m| *m > 0.0);
        magnetic
            .next()
            .is_some_and(|first| magnetic.any(|m| m != first))
    }) {
        return Err(invalid(
            "the exchange-only tangent pencil requires uniform Ms",
        ));
    }
    Ok(lattice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bdmm_reciprocal_vectors_are_dual_in_one_two_and_three_dimensions() {
        let cell = [[1e-7, 1e-7, 0.], [0., 2e-7, 0.], [-1e-8, 3e-8, 5e-8]];
        for rank in 1..=3 {
            let lattice = BlochLattice::from_translations(cell[..rank].iter().copied()).unwrap();
            assert_eq!(lattice.reciprocal_rad_per_m.len(), rank);
            for (i, a) in cell[..rank].iter().enumerate() {
                for (j, g) in lattice.reciprocal_rad_per_m.iter().enumerate() {
                    let expected = if i == j { TAU } else { 0.0 };
                    assert!((dot(*a, *g) - expected).abs() < 1e-12);
                    assert!(lattice.accepts(g.map(|v| -0.5 * v)));
                }
            }
            assert_eq!(lattice.accepts([0., 0., 1e7]), rank == 3);
        }
    }

    #[test]
    fn bdmm_seams_merge_duplicate_air_faces_and_reject_singular_cells() {
        let x = [4e-9, 0., 0.];
        assert_eq!(
            BlochLattice::from_translations([x, x, x.map(|v| -v)])
                .unwrap()
                .translations_m,
            vec![x]
        );
        for bad in [[0.; 3], [f64::NAN; 3], [2e-9, 1e-23, 0.]] {
            assert!(BlochLattice::from_translations([x, bad]).is_err());
        }
    }
}
