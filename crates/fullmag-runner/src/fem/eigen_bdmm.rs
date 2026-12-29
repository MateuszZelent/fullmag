//! Component-resolved Bloch weights on the actual magnetic P1 submesh.
//! The path reader has already unwound exp(-i q.r) from the physical mode.

use std::collections::{BTreeMap, BTreeSet};

use fullmag_plan::fem_bdmm::BlochLattice;
use num_complex::Complex64;
use serde_json::{json, Value};

use crate::eigen::{
    output_selection::SampleModeId, types::ConsistentP1TrackingMetric, PathSolveResult,
};
use crate::types::RunError;

type Vector = [f64; 3];

#[cfg(any(feature = "fem-native", test))]
pub(super) fn continuation_eligible(plan: &fullmag_ir::FemEigenPlanIR) -> bool {
    matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_))
        && matches!(
            plan.target,
            fullmag_ir::EigenTargetIR::FrequencyWindow { .. }
        )
        && plan.bias_field_samples.is_empty()
        && plan.enable_demag
        && plan.operator.include_demag
        && plan.damping_policy == fullmag_ir::EigenDampingPolicyIR::Ignore
        && plan.mtj_interfaces.is_none()
        && plan.solver_policy.as_ref().is_none_or(|policy| {
            policy.max_outer_iterations.is_none() && policy.max_linear_iterations.is_none()
        })
        && plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
}

pub(super) struct Spectrum {
    pub header: Value,
    pub weights: BTreeMap<SampleModeId, Value>,
}

fn invalid(reason: &str) -> RunError {
    RunError {
        message: format!("FEM BDMM projection: {reason}"),
    }
}

struct Harmonic {
    orders: [i32; 3],
    g: Vector,
    // f^H M / sqrt(f^H M f). A single action of M suffices for the entire path.
    bra: Vec<Complex64>,
}

fn harmonics(
    lattice: &BlochLattice,
    nodes: &[Vector],
    metric: &ConsistentP1TrackingMetric,
) -> Result<Vec<Harmonic>, RunError> {
    let mut orders = vec![([0; 3], [0.; 3])];
    for (axis, g) in lattice.reciprocal_rad_per_m.iter().enumerate() {
        for sign in [-1, 1] {
            let mut n = [0; 3];
            n[axis] = sign;
            orders.push((n, g.map(|x| f64::from(sign) * x)));
        }
    }
    let rank = lattice.reciprocal_rad_per_m.len().min(3);
    let range = |axis: usize| -> std::ops::RangeInclusive<i32> {
        if axis < rank {
            -2..=2
        } else {
            0..=0
        }
    };
    for n0 in range(0) {
        for n1 in range(1) {
            for n2 in range(2) {
                let n = [n0, n1, n2];
                let l1 = n0.abs() + n1.abs() + n2.abs();
                // Index 0 ([0,0,0]) and single-axis +-1 (l1 == 1) are already placed first;
                // retain the complete second reciprocal shell (l1 == 2: +-2 axial and (+-1,+-1) diagonal).
                if l1 <= 1 || l1 > 2 {
                    continue;
                }
                let mut g_vec = [0.0; 3];
                for (axis, &order) in n.iter().enumerate().take(rank) {
                    if order != 0 {
                        let basis = lattice.reciprocal_rad_per_m[axis];
                        for comp in 0..3 {
                            g_vec[comp] += f64::from(order) * basis[comp];
                        }
                    }
                }
                orders.push((n, g_vec));
            }
        }
    }
    let coords = metric
        .node_indices()
        .iter()
        .map(|&i| {
            nodes
                .get(i)
                .copied()
                .ok_or_else(|| invalid("magnetic node absent from mesh"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let origin = coords[0];
    orders
        .into_iter()
        .map(|(orders, g)| {
            // The global phase introduced by shifting the origin cancels in |.|^2.
            let f_star = coords
                .iter()
                .map(|r| {
                    let angle = (0..3).map(|a| g[a] * (r[a] - origin[a])).sum::<f64>();
                    Complex64::from_polar(1., angle)
                })
                .collect::<Vec<_>>();
            let mut bra = vec![Complex64::default(); coords.len()];
            for (cell, factor) in metric.scaled_tetrahedra() {
                let sum = cell.iter().map(|&i| f_star[i]).sum::<Complex64>();
                for i in cell {
                    bra[i] += (sum + f_star[i]) * factor;
                }
            }
            let norm = bra
                .iter()
                .zip(&f_star)
                .map(|(b, f)| (b * f.conj()).re)
                .sum::<f64>()
                .sqrt();
            if !norm.is_finite() || norm <= 0. {
                return Err(invalid("invalid P1 plane-wave norm"));
            }
            for b in &mut bra {
                *b /= norm;
            }
            Ok(Harmonic { orders, g, bra })
        })
        .collect()
}

fn project(
    metric: &ConsistentP1TrackingMetric,
    references: &[Harmonic],
    q: Vector,
    mode: &[Complex64],
) -> Result<Value, RunError> {
    if mode.len() != 3 * metric.node_indices().len()
        || mode.iter().any(|z| !z.re.is_finite() || !z.im.is_finite())
    {
        return Err(invalid("expected finite Cartesian magnetic-node vectors"));
    }
    let scale = mode
        .iter()
        .map(|z| z.re.abs().max(z.im.abs()))
        .fold(0., f64::max);
    if scale == 0. {
        return Err(invalid("zero mode vector"));
    }
    let u = mode.iter().map(|z| *z / scale).collect::<Vec<_>>();
    // V/20 (I+11^T); use the positive sum-of-squares form for the norm.
    let mut energy = 0.;
    for (cell, factor) in metric.scaled_tetrahedra() {
        for a in 0..3 {
            let mut sum = Complex64::default();
            let mut diag = 0.;
            for i in cell {
                let v = u[3 * i + a];
                sum += v;
                diag += v.norm_sqr();
            }
            energy += factor * (diag + sum.norm_sqr());
        }
    }
    if !energy.is_finite() || energy <= 0. {
        return Err(invalid("invalid P1 mode norm"));
    }
    let mut result = Vec::with_capacity(references.len());
    for r in references {
        let k: Vector = std::array::from_fn(|a| q[a] + r.g[a]);
        let weights: Vector = std::array::from_fn(|a| {
            r.bra
                .iter()
                .enumerate()
                .map(|(i, b)| *b * u[3 * i + a])
                .sum::<Complex64>()
                .norm_sqr()
                / energy
        });
        if !weights.iter().chain(&k).all(|x| x.is_finite())
            || weights.iter().sum::<f64>() > 1. + 1e-8
        {
            return Err(invalid("invalid normalized harmonic overlap"));
        }
        result.push(json!({"orders":r.orders, "k_rad_per_m":k,"weights_xyz":weights}));
    }
    Ok(Value::Array(result))
}

pub(super) fn project_path(
    lattice: &BlochLattice,
    nodes: &[Vector],
    path: &PathSolveResult,
    published: &BTreeSet<SampleModeId>,
) -> Result<Spectrum, RunError> {
    let mut weights = BTreeMap::new();
    let mut cache: Option<(&ConsistentP1TrackingMetric, Vec<Harmonic>)> = None;
    for sample in &path.samples {
        for mode in &sample.modes {
            let id = SampleModeId::new(sample.sample.sample_index, mode.raw_mode_index);
            if !published.contains(&id) {
                continue;
            }
            let metric = mode
                .consistent_p1_metric
                .as_deref()
                .ok_or_else(|| invalid("missing magnetic mass metric"))?;
            let envelope = mode
                .reduced_vector
                .as_deref()
                .ok_or_else(|| invalid("missing periodic envelope for a published mode"))?;
            if cache.is_none() {
                cache = Some((metric, harmonics(lattice, nodes, metric)?));
            }
            let (first, refs) = cache.as_ref().unwrap();
            if !first.compatible(metric) {
                return Err(invalid("magnetic mesh changed along the path"));
            }
            let value = project(metric, refs, sample.sample.k_vector, envelope)?;
            if weights.insert(id, value).is_some() {
                return Err(invalid("duplicate sample/mode identity"));
            }
        }
    }
    Ok(Spectrum {
        header: json!({"schema_version":"fem_bdmm.v1", "projection":"consistent_p1_envelope",
            "translations_m":lattice.translations_m,"reciprocal_rad_per_m":lattice.reciprocal_rad_per_m}),
        weights,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn bdmm_continuation_is_scoped_to_conservative_shared_domain_windows() {
        let mut plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        plan.enable_demag = true;
        plan.operator.include_demag = true;
        plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
        plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 1.0e8,
            frequency_max_hz: 2.0e10,
        };
        plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Ignore;
        assert!(!continuation_eligible(&plan));
        plan.operator.kind = fullmag_ir::EigenOperatorIR::Bdmm(Default::default());
        assert!(continuation_eligible(&plan));
        plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Include;
        assert!(!continuation_eligible(&plan));
        plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Ignore;
        plan.enable_demag = false;
        assert!(!continuation_eligible(&plan));
        plan.enable_demag = true;
        plan.target = fullmag_ir::EigenTargetIR::Lowest;
        assert!(!continuation_eligible(&plan));
    }

    #[test]
    fn bdmm_p1_uses_only_magnetic_cells_and_their_physical_volumes() {
        let metric = ConsistentP1TrackingMetric::new(
            "mesh".into(),
            vec![1, 2, 3, 4, 5],
            vec![[0, 1, 2, 3], [0, 2, 1, 4]],
            &[1e-25, 3e-25],
        )
        .unwrap();
        let nodes = [
            [9.; 3],
            [0.; 3],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [0., 0., -3.],
        ];
        let cell = BlochLattice {
            translations_m: vec![[1., 0., 0.]],
            reciprocal_rad_per_m: vec![[TAU, 0., 0.]],
        };
        let refs = harmonics(&cell, &nodes, &metric).unwrap();
        let mut field = vec![Complex64::default(); 15];
        field[14] = Complex64::new(0., 1.);
        let result = project(&metric, &refs, [0.; 3], &field).unwrap();
        // Single basis function on the larger tetra: (3/4)^2 / (4*3/10).
        assert!((result[0]["weights_xyz"][2].as_f64().unwrap() - 0.46875).abs() < 1e-13);
        assert!(project(&metric, &refs, [0.; 3], &field[..12]).is_err());
        field[14] = Complex64::default();
        assert!(project(&metric, &refs, [0.; 3], &field).is_err());
    }

    #[test]
    fn bdmm_signed_harmonics_distinguish_conjugate_waves_and_keep_xyz_polarization() {
        let metric = ConsistentP1TrackingMetric::new(
            "mesh".into(),
            vec![0, 1, 2, 3],
            vec![[0, 1, 2, 3]],
            &[2e-26],
        )
        .unwrap();
        let nodes = [[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 0.25]];
        let cell = BlochLattice {
            translations_m: vec![[0., 0., 1.]],
            reciprocal_rad_per_m: vec![[0., 0., TAU]],
        };
        let refs = harmonics(&cell, &nodes, &metric).unwrap();
        let field = nodes
            .iter()
            .flat_map(|r| {
                let z = Complex64::from_polar(1e-160, 0.73 - TAU * r[2]);
                [z, Complex64::default(), z * Complex64::new(0., 2.)]
            })
            .collect::<Vec<_>>();
        let result = project(&metric, &refs, [0., 0., -2.], &field).unwrap();
        let plus = &result[2];
        // The first reciprocal vector points along z. Orders index this basis.
        assert_eq!(plus["orders"], json!([1, 0, 0]));
        assert_eq!(plus["k_rad_per_m"][2], json!(TAU - 2.));
        assert!((plus["weights_xyz"][0].as_f64().unwrap() - 0.2).abs() < 1e-13);
        assert!((plus["weights_xyz"][2].as_f64().unwrap() - 0.8).abs() < 1e-13);
        assert!(result[1]["weights_xyz"][2].as_f64().unwrap() < 0.79);
    }

    #[test]
    fn bdmm_harmonics_include_second_order_and_diagonal_brillouin_zones() {
        let metric = ConsistentP1TrackingMetric::new(
            "mesh_2d".into(),
            vec![0, 1, 2, 3],
            vec![[0, 1, 2, 3]],
            &[2e-26],
        )
        .unwrap();
        let nodes = [[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 0.25]];
        let cell = BlochLattice {
            translations_m: vec![[1., 0., 0.], [0., 1., 0.]],
            reciprocal_rad_per_m: vec![[TAU, 0., 0.], [0., TAU, 0.]],
        };
        let refs = harmonics(&cell, &nodes, &metric).unwrap();
        // 2D l1 <= 2 shell has 13 reciprocal orders: (0,0), 4 unit axial, 4 second-order axial, and 4 diagonal (+-1,+-1).
        assert_eq!(refs.len(), 13);
        assert_eq!(refs[0].orders, [0, 0, 0]);
        assert!(refs.iter().any(|h| h.orders == [1, 1, 0]));
        assert!(refs.iter().any(|h| h.orders == [-1, 1, 0]));
        assert!(refs.iter().any(|h| h.orders == [2, 0, 0]));
        assert!(refs.iter().any(|h| h.orders == [0, -2, 0]));
    }
}
