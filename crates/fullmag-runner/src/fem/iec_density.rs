//! Conservative nodal projection of the FEM interlayer-exchange surface energy.
//!
//! The native operator integrates J1 and J2 with the six-point Dunavant rule.
//! Each face pair contributes half its energy to each trace, distributed by
//! the trace shape functions. Dividing by magnetic lumped volumes gives J/m³.

use crate::types::RunError;
use fullmag_ir::{FemPlanIR, ResolvedFemInterlayerCouplingIR};

const A1: f64 = 0.8168475729804585;
const A2: f64 = 0.10810301816807023;
const B1: f64 = (1.0 - A1) * 0.5;
const B2: f64 = (1.0 - A2) * 0.5;
const W1: f64 = 0.10995174365532187;
const W2: f64 = 1.0 / 3.0 - W1;
const RULE: [([f64; 3], f64); 6] = [
    ([A1, B1, B1], W1),
    ([B1, A1, B1], W1),
    ([B1, B1, A1], W1),
    ([A2, B2, B2], W2),
    ([B2, A2, B2], W2),
    ([B2, B2, A2], W2),
];

#[derive(Debug)]
pub(crate) struct IecDensityProjection {
    couplings: Vec<ResolvedFemInterlayerCouplingIR>,
    volumes_m3: Vec<f64>,
}

impl IecDensityProjection {
    pub(crate) fn from_plan(
        plan: &FemPlanIR,
        nonmagnetic_markers: &[u32],
    ) -> Result<Option<Self>, RunError> {
        let Some(mtj) = plan.mtj_interfaces.as_ref() else {
            return Ok(None);
        };
        if mtj.interlayer_couplings.is_empty() {
            return Ok(None);
        }
        let volumes_m3 =
            fullmag_engine::fem::MeshTopology::magnetic_lumped_node_volumes(&plan.mesh, |i| {
                plan.mesh
                    .element_markers
                    .get(i)
                    .map_or(true, |marker| !nonmagnetic_markers.contains(marker))
            })
            .map_err(|error| RunError {
                message: format!("FEM IEC density magnetic volumes: {error}"),
            })?;
        let result = Self {
            couplings: mtj.interlayer_couplings.clone(),
            volumes_m3,
        };
        result.validate()?;
        Ok(Some(result))
    }

    fn validate(&self) -> Result<(), RunError> {
        for coupling in &self.couplings {
            let count = coupling.facet_areas_m2.len();
            if coupling.minus_facet_nodes.len() != count
                || coupling.plus_facet_nodes.len() != count
                || (!coupling.local_samples.is_empty()
                    && Some(coupling.local_samples.len()) != count.checked_mul(6))
                || !coupling.j1_j_per_m2.is_finite()
                || !coupling.j2_j_per_m2.is_finite()
                || coupling
                    .local_samples
                    .iter()
                    .any(|s| !s.j1_j_per_m2.is_finite() || !s.j2_j_per_m2.is_finite())
                || coupling
                    .facet_areas_m2
                    .iter()
                    .any(|a| !a.is_finite() || *a <= 0.0)
                || coupling
                    .minus_facet_nodes
                    .iter()
                    .chain(&coupling.plus_facet_nodes)
                    .flatten()
                    .any(|&node| {
                        !self
                            .volumes_m3
                            .get(node as usize)
                            .is_some_and(|v| v.is_finite() && *v > 0.0)
                    })
            {
                return Err(RunError {
                    message: format!(
                        "invalid FEM IEC density topology for '{}'",
                        coupling.coupling_id
                    ),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn accumulate(&self, values: &mut [f64], m: &[[f64; 3]]) -> Result<(), RunError> {
        if values.len() != self.volumes_m3.len() || m.len() != values.len() {
            return Err(RunError {
                message: "FEM IEC density node count mismatch".into(),
            });
        }
        let mut energy_by_node = vec![0.0; values.len()];
        for coupling in &self.couplings {
            for (face, ((minus, plus), &area)) in coupling
                .minus_facet_nodes
                .iter()
                .zip(&coupling.plus_facet_nodes)
                .zip(&coupling.facet_areas_m2)
                .enumerate()
            {
                for (q, (lambda, weight)) in RULE.iter().enumerate() {
                    let mut m1 = [0.0; 3];
                    let mut m2 = [0.0; 3];
                    for a in 0..3 {
                        for c in 0..3 {
                            m1[c] += lambda[a] * m[minus[a] as usize][c];
                            m2[c] += lambda[a] * m[plus[a] as usize][c];
                        }
                    }
                    let dot = m1.iter().zip(m2).map(|(a, b)| a * b).sum::<f64>();
                    let (j1, j2) = if coupling.local_samples.is_empty() {
                        (coupling.j1_j_per_m2, coupling.j2_j_per_m2)
                    } else {
                        let s = &coupling.local_samples[6 * face + q];
                        (s.j1_j_per_m2, s.j2_j_per_m2)
                    };
                    let half_energy = -0.5 * area * weight * (j1 * dot + j2 * dot * dot);
                    for a in 0..3 {
                        let e = half_energy * lambda[a];
                        energy_by_node[minus[a] as usize] += e;
                        energy_by_node[plus[a] as usize] += e;
                    }
                }
            }
        }
        for ((value, energy), volume) in values.iter_mut().zip(energy_by_node).zip(&self.volumes_m3)
        {
            if *volume > 0.0 {
                *value += energy / volume;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::IecSampleIR;

    fn coupling() -> ResolvedFemInterlayerCouplingIR {
        ResolvedFemInterlayerCouplingIR {
            local_samples: vec![],
            spacer: None,
            coupling_id: "iec".into(),
            marker_name: "interface".into(),
            minus_object_id: "a".into(),
            plus_object_id: "b".into(),
            minus_body_marker: 1,
            plus_body_marker: 2,
            unit_normal: [0., 0., 1.],
            minus_facet_nodes: vec![[0, 1, 2]],
            plus_facet_nodes: vec![[3, 4, 5]],
            facet_areas_m2: vec![2.],
            j1_j_per_m2: -2.,
            j2_j_per_m2: 0.5,
            interface_topology_digest: "test".into(),
        }
    }

    fn assert_close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-13 * b.abs().max(1.), "{a} != {b}");
    }

    fn integrate(values: &[f64], volumes: &[f64]) -> f64 {
        values.iter().zip(volumes).map(|(v, w)| v * w).sum()
    }

    #[test]
    fn tet4_kuhn_trace_conserves_both_halves_despite_unequal_nodal_loads() {
        // Two unit cubes split into six positive tetrahedra about a body diagonal.
        // Bit 0/1/2 of each local index is its x/y/z coordinate.
        let cells = [
            [0, 1, 3, 7],
            [0, 3, 2, 7],
            [0, 2, 6, 7],
            [0, 6, 4, 7],
            [0, 4, 5, 7],
            [0, 5, 1, 7],
        ];
        let mesh = fullmag_ir::MeshIR {
            nodes: (0..16)
                .map(|i| [(i & 1) as f64, ((i >> 1) & 1) as f64, (i >> 2) as f64])
                .collect(),
            cells: fullmag_ir::FemConnectivityIR::from_tet4(
                cells
                    .into_iter()
                    .chain(cells.map(|c| c.map(|i| i + 8)))
                    .collect(),
            ),
            ..Default::default()
        };
        let volumes =
            fullmag_engine::fem::MeshTopology::magnetic_lumped_node_volumes(&mesh, |_| true)
                .unwrap();
        let mut c = coupling();
        c.minus_facet_nodes = vec![[4, 5, 7], [4, 7, 6]];
        c.plus_facet_nodes = vec![[8, 9, 11], [8, 11, 10]];
        c.facet_areas_m2 = vec![0.5; 2];
        let p = IecDensityProjection {
            couplings: vec![c],
            volumes_m3: volumes,
        };
        p.validate().unwrap();
        let mut values = [0.; 16];
        p.accumulate(&mut values, &[[1., 0., 0.]; 16]).unwrap();
        let half = 0.5 * (2. - 0.5);
        assert_close(values[4] / half, 4.);
        assert_close(values[7] / half, 4. / 3.);
        for start in [0, 8] {
            assert_close(
                integrate(&values[start..start + 8], &p.volumes_m3[start..start + 8]),
                half,
            );
        }
    }

    #[test]
    fn scalar_iec_density_splits_pair_energy_between_traces() {
        let p = IecDensityProjection {
            couplings: vec![coupling()],
            volumes_m3: vec![1., 2., 3., 4., 5., 6.],
        };
        p.validate().unwrap();
        let m = [
            [1., 0., 0.],
            [1., 0., 0.],
            [1., 0., 0.],
            [0.6, 0.8, 0.],
            [0.6, 0.8, 0.],
            [0.6, 0.8, 0.],
        ];
        let mut density = [0.; 6];
        p.accumulate(&mut density, &m).unwrap();
        let energy = -2. * (-2. * 0.6 + 0.5 * 0.6 * 0.6);
        assert_close(integrate(&density, &p.volumes_m3), energy);
        assert_close(integrate(&density[..3], &p.volumes_m3[..3]), energy * 0.5);
        assert_close(integrate(&density[3..], &p.volumes_m3[3..]), energy * 0.5);
        for i in 0..6 {
            assert_close(density[i] * p.volumes_m3[i], energy / 6.);
        }
    }

    #[test]
    fn local_iec_density_uses_each_quadrature_j1_and_j2() {
        let mut c = coupling();
        c.local_samples = (0..6)
            .map(|q| IecSampleIR {
                thickness_m: 1e-9,
                j1_j_per_m2: q as f64 + 1.,
                j2_j_per_m2: 0.25 * q as f64,
            })
            .collect();
        let p = IecDensityProjection {
            couplings: vec![c],
            volumes_m3: vec![1.; 6],
        };
        p.validate().unwrap();
        let m = [
            [1., 0., 0.],
            [1., 0., 0.],
            [1., 0., 0.],
            [0.6, 0.8, 0.],
            [0.6, 0.8, 0.],
            [0.6, 0.8, 0.],
        ];
        let mut density = [0.; 6];
        p.accumulate(&mut density, &m).unwrap();
        let sum = |q: f64| (q + 1.) * 0.6 + 0.25 * q * 0.6 * 0.6;
        let energy =
            -2. * (W1 * (sum(0.) + sum(1.) + sum(2.)) + W2 * (sum(3.) + sum(4.) + sum(5.)));
        assert_close(integrate(&density, &p.volumes_m3), energy);
        assert_close(density[..3].iter().sum(), energy * 0.5);
        assert_close(density[3..].iter().sum(), energy * 0.5);
    }

    #[test]
    fn invalid_projection_rejects_missing_samples_and_zero_volume() {
        let mut c = coupling();
        c.local_samples.push(IecSampleIR {
            thickness_m: 1e-9,
            j1_j_per_m2: 1.,
            j2_j_per_m2: 0.,
        });
        let mut p = IecDensityProjection {
            couplings: vec![c],
            volumes_m3: vec![1.; 6],
        };
        assert!(p.validate().is_err());
        p.couplings[0].local_samples.clear();
        p.volumes_m3[4] = 0.;
        assert!(p.validate().is_err());
        p.volumes_m3[4] = 1.;
        assert!(p.accumulate(&mut [0.; 5], &[[0.; 3]; 6]).is_err());
    }
}
