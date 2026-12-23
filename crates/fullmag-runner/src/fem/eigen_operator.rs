use super::eigen_anisotropy::{volume_anisotropy_field_at_node, volume_anisotropy_hessian_tangent};
use super::eigen_math::{add_vector, cross, dot, norm, normalize_vector};
use super::eigen_reduction::{
    add_complex_tangent_block, project_local_tangent_block_to_reduced, tangent_transport_to_root,
    ReductionMap,
};
use crate::eigen::assembly_scalar::AssembledScalarOperator;
use fullmag_engine::fem::MeshTopology;
use fullmag_engine::sub;
use fullmag_engine::EffectiveFieldObservables;
use fullmag_engine::Vector3;
use fullmag_engine::MU0;
use fullmag_ir::FemEigenPlanIR;
use fullmag_ir::KSamplingIR;
use nalgebra::DMatrix;
use num_complex::Complex64;
use std::collections::HashSet;

mod bdmm {
    use super::*;
    use crate::types::RunError;

    // Positive degree-five tetrahedron rule, normalized to unit volume.
    fn quadrature() -> Vec<([f64; 4], f64)> {
        let mut points = Vec::with_capacity(14);
        for (large, small, weight) in [
            (0.721_794_249_067_326_4, 0.092_735_250_310_891_2, 0.073_493_043_116_361_95),
            (0.067_342_242_210_098_17, 0.310_885_919_263_300_6, 0.112_687_925_718_015_9),
        ] {
            for index in 0..4 {
                let mut shape = [small; 4];
                shape[index] = large;
                points.push((shape, weight));
            }
        }
        for first in 0..4 {
            for second in (first + 1)..4 {
                let mut shape = [0.045_503_704_125_649_65; 4];
                shape[first] = 0.454_496_295_874_350_35;
                shape[second] = 0.454_496_295_874_350_35;
                points.push((shape, 0.042_546_020_777_081_47));
            }
        }
        points
    }

    pub(super) fn bdmm_frame_pair(
        left: (Vector3, Vector3), right: (Vector3, Vector3), m: Vector3,
    ) -> ([[f64; 2]; 2], [[f64; 2]; 2]) {
        let l = [left.0, left.1];
        let r = [right.0, right.1];
        let mut mass = [[0.0; 2]; 2];
        let mut gyro = [[0.0; 2]; 2];
        for a in 0..2 {
            for b in 0..2 {
                mass[a][b] = dot(l[a], r[b]);
                gyro[a][b] = dot(m, cross(l[a], r[b]));
            }
        }
        (mass, gyro)
    }

    pub(super) fn bdmm_exchange_curvature(coefficient: f64, left: Vector3, right: Vector3) -> f64 {
        -coefficient * dot(left, right)
    }

    fn interpolated_m(
        element: &[u32; 4], shape: [f64; 4], equilibrium: &[Vector3],
    ) -> Result<Vector3, RunError> {
        let mut m = [0.0; 3];
        for i in 0..4 {
            for axis in 0..3 {
                m[axis] += shape[i] * equilibrium[element[i] as usize][axis];
            }
        }
        let length = norm(m);
        if !length.is_finite() || length <= 1.0e-12 {
            return Err(RunError {
                message: "FEM BDMM equilibrium interpolation has zero or nonfinite length".into(),
            });
        }
        Ok([m[0] / length, m[1] / length, m[2] / length])
    }

    pub(in crate::fem) fn assemble_bdmm_gyrotropic(
        topology: &MeshTopology, reduction: &ReductionMap, equilibrium: &[Vector3],
        bases: &[(Vector3, Vector3)],
    ) -> Result<Vec<Vec<Complex64>>, RunError> {
        let n = reduction.active_nodes.len();
        let mut gyro = vec![vec![Complex64::new(0.0, 0.0); 2 * n]; 2 * n];
        let quadrature = quadrature();
        for (element_index, element) in topology.elements.iter().enumerate() {
            if !topology.magnetic_element_mask[element_index] { continue; }
            let volume = topology.element_volumes[element_index];
            for &(shape, weight) in &quadrature {
                let m = interpolated_m(element, shape, equilibrium)?;
                for i in 0..4 {
                    let ni = element[i] as usize;
                    let Some(row) = reduction.node_map[ni] else { continue };
                    let left = bases[reduction.active_nodes[row]];
                    for j in 0..4 {
                        let nj = element[j] as usize;
                        let Some(col) = reduction.node_map[nj] else { continue };
                        let right = bases[reduction.active_nodes[col]];
                        let (_, block) = bdmm_frame_pair(left, right, m);
                        let scale = reduction.node_phases[ni].conj()
                            * reduction.node_phases[nj] * (volume * weight * shape[i] * shape[j]);
                        for a in 0..2 {
                            for b in 0..2 {
                                gyro[row + a * n][col + b * n] += scale * block[a][b];
                            }
                        }
                    }
                }
            }
        }
        Ok(gyro)
    }

    pub(super) fn assemble(
        plan: &FemEigenPlanIR, topology: &MeshTopology, reduction: &ReductionMap,
        observables: &EffectiveFieldObservables, equilibrium: &[Vector3],
        bases: &[(Vector3, Vector3)],
    ) -> (Vec<Vec<Complex64>>, Vec<Vec<Complex64>>) {
        let n = reduction.active_nodes.len();
        let mut stiffness = vec![vec![Complex64::new(0.0, 0.0); 2 * n]; 2 * n];
        let mut mass = vec![vec![Complex64::new(0.0, 0.0); 2 * n]; 2 * n];
        let quadrature = quadrature();
        for (element_index, element) in topology.elements.iter().enumerate() {
            if !topology.magnetic_element_mask[element_index] { continue; }
            let volume = topology.element_volumes[element_index];
            let exchange = if plan.enable_exchange {
                exchange_field_coefficient_for_element(plan, element)
            } else { 0.0 };
            let (d_ind, d_bulk, normal) = element_dmi_coeffs(plan, element);
            let gradients = &topology.grad_phi[element_index];
            for i in 0..4 {
                let ni = element[i] as usize;
                let Some(row) = reduction.node_map[ni] else { continue };
                let left = bases[reduction.active_nodes[row]];
                for j in 0..4 {
                    let nj = element[j] as usize;
                    let Some(col) = reduction.node_map[nj] else { continue };
                    let right = bases[reduction.active_nodes[col]];
                    let phase = reduction.node_phases[ni].conj() * reduction.node_phases[nj];
                    let mij = volume * if i == j { 0.1 } else { 0.05 };
                    let (gram, _) = bdmm_frame_pair(left, right, equilibrium[ni]);
                    let ex = exchange * topology.element_stiffness[element_index][i][j];
                    let dmi = dmi_element_2x2_block(
                        d_ind, d_bulk, normal, volume, gradients[i], gradients[j], left, right,
                    );
                    for a in 0..2 {
                        for b in 0..2 {
                            mass[row + a * n][col + b * n] += phase * (mij * gram[a][b]);
                            stiffness[row + a * n][col + b * n] +=
                                phase * (ex * gram[a][b] + dmi[a][b]);
                        }
                    }
                    // Curvature of the unit-spin constraint before Bloch projection.
                    let mi = equilibrium[ni];
                    let mj = equilibrium[nj];
                    let dmi_static = dmi_element_2x2_block(
                        d_ind, d_bulk, normal, volume, gradients[i], gradients[j],
                        (mi, mi), (mj, mj),
                    )[0][0];
                    let curvature = bdmm_exchange_curvature(ex, mi, mj) - dmi_static;
                    for a in 0..2 {
                        stiffness[row + a * n][row + a * n] += Complex64::new(curvature, 0.0);
                    }
                }
            }
            for &(shape, weight) in &quadrature {
                let m = interpolated_m(element, shape, equilibrium).unwrap_or([f64::NAN; 3]);
                let mut h = [0.0; 3];
                for l in 0..4 {
                    let node = element[l] as usize;
                    let mut local = volume_anisotropy_field_at_node(m, plan, node);
                    if plan.external_field.is_some() {
                        local = add_vector(local, observables.external_field[node]);
                    }
                    for axis in 0..3 { h[axis] += shape[l] * local[axis]; }
                }
                let parallel = dot(m, h);
                for i in 0..4 {
                    let ni = element[i] as usize;
                    let Some(row) = reduction.node_map[ni] else { continue };
                    let left = bases[reduction.active_nodes[row]];
                    let left_vectors = [left.0, left.1];
                    for j in 0..4 {
                        let nj = element[j] as usize;
                        let Some(col) = reduction.node_map[nj] else { continue };
                        let right = bases[reduction.active_nodes[col]];
                        let right_vectors = [right.0, right.1];
                        let phase = reduction.node_phases[ni].conj() * reduction.node_phases[nj];
                        let scale = volume * weight * shape[i] * shape[j];
                        for a in 0..2 {
                            for b in 0..2 {
                                let u = left_vectors[a];
                                let v = right_vectors[b];
                                let mut anis = 0.0;
                                for l in 0..4 {
                                    anis += shape[l] * volume_anisotropy_hessian_tangent(
                                        m, u, v, plan, element[l] as usize,
                                    )[0][1];
                                }
                                stiffness[row + a * n][col + b * n] +=
                                    phase * (scale * (parallel * dot(u, v) + anis));
                            }
                        }
                    }
                }
            }
        }
        (stiffness, mass)
    }
}
pub(super) use bdmm::assemble_bdmm_gyrotropic;
#[cfg(test)]
use bdmm::{bdmm_exchange_curvature, bdmm_frame_pair};

pub(super) fn assemble_projected_scalar_operator_real(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    observables: &EffectiveFieldObservables,
    equilibrium: &[Vector3],
) -> AssembledScalarOperator {
    let active_count = reduction.active_nodes.len();
    let mut stiffness = DMatrix::<f64>::zeros(active_count, active_count);
    let mut mass = DMatrix::<f64>::zeros(active_count, active_count);
    let parallel_field = observables
        .magnetization
        .iter()
        .enumerate()
        .map(|(index, m)| {
            let mut selected_field = [0.0, 0.0, 0.0];
            if plan.enable_exchange {
                selected_field = add_vector(selected_field, observables.exchange_field[index]);
            }
            if plan.enable_demag {
                selected_field = add_vector(selected_field, observables.demag_field[index]);
            }
            if plan.external_field.is_some() {
                selected_field = add_vector(selected_field, observables.external_field[index]);
            }
            selected_field =
                add_vector(selected_field, volume_anisotropy_field_at_node(*m, plan, index));
            dot(*m, selected_field)
        })
        .collect::<Vec<_>>();

    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let exchange_coeff = exchange_field_coefficient_for_element(plan, element);
        let volume = topology.element_volumes[element_index];
        let local_mass = [
            [
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
            ],
        ];
        let local_shift = [
            parallel_field[element[0] as usize],
            parallel_field[element[1] as usize],
            parallel_field[element[2] as usize],
            parallel_field[element[3] as usize],
        ];
        for i in 0..4 {
            let Some(row) = reduction.node_map[element[i] as usize] else {
                continue;
            };
            for j in 0..4 {
                let Some(col) = reduction.node_map[element[j] as usize] else {
                    continue;
                };
                mass[(row, col)] += local_mass[i][j];
                if plan.enable_exchange {
                    stiffness[(row, col)] +=
                        exchange_coeff * topology.element_stiffness[element_index][i][j];
                }
                let shift = 0.5 * (local_shift[i] + local_shift[j]);
                stiffness[(row, col)] += local_mass[i][j] * shift;
            }
        }
    }

    add_surface_anisotropy_real(plan, topology, reduction, equilibrium, &mut stiffness);

    AssembledScalarOperator::new(stiffness, mass)
}

/// Assemble the full 2×2 Herring–Kittel block operator.
///
/// The operator is 2N × 2N with blocks:
/// ```text
///   K = [ K_11  K_12 ]    M_block = [ M  0 ]
///       [ K_21  K_22 ]              [ 0  M ]
/// ```
///
/// Block layout: rows/cols [0..N) correspond to the e1 tangent component,
/// rows/cols [N..2N) correspond to the e2 tangent component.
///
/// For exchange: the exchange stiffness is isotropic in the tangent plane,
/// so it contributes equally to K_11 and K_22 diagonals and does NOT couple
/// K_12/K_21.
///
/// For the effective-field Hessian: the full field linearisation at each node
/// projects the per-node effective field into the tangent basis, producing
/// diagonal parallel-field shifts on K_11/K_22 AND off-diagonal couplings on
/// K_12/K_21 from the perpendicular field components.
pub(super) fn assemble_tangent_mass_matrix(
    topology: &MeshTopology,
    reduction: &ReductionMap,
) -> DMatrix<f64> {
    let n = reduction.active_nodes.len();
    let mut mass = DMatrix::<f64>::zeros(2 * n, 2 * n);
    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let volume = topology.element_volumes[element_index];
        for i in 0..4 {
            let Some(row) = reduction.node_map[element[i] as usize] else {
                continue;
            };
            for j in 0..4 {
                let Some(col) = reduction.node_map[element[j] as usize] else {
                    continue;
                };
                let value = if i == j {
                    2.0 * volume / 20.0
                } else {
                    volume / 20.0
                };
                mass[(row, col)] += value;
                mass[(row + n, col + n)] += value;
            }
        }
    }
    mass
}

pub(super) fn assemble_full_2x2_operator_real(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    observables: &EffectiveFieldObservables,
    equilibrium: &[Vector3],
    bases: &[(Vector3, Vector3)],
) -> (DMatrix<f64>, DMatrix<f64>) {
    if matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        let (stiffness, mass) = bdmm::assemble(plan, topology, reduction, observables, equilibrium, bases);
        let n = stiffness.len();
        return (
            DMatrix::from_fn(n, n, |i, j| stiffness[i][j].re),
            DMatrix::from_fn(n, n, |i, j| mass[i][j].re),
        );
    }
    let n = reduction.active_nodes.len();
    let dim = 2 * n;
    let mut stiffness = DMatrix::<f64>::zeros(dim, dim);
    let mass = assemble_tangent_mass_matrix(topology, reduction);

    // Exact tangent-plane stiffness block:
    //   A_ab = (m0 . H_eff0) delta_ab + (1/(mu0 Ms)) e_a^T (d^2 e_ani / dm^2) e_b
    let field_blocks: Vec<[f64; 4]> = observables
        .magnetization
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let mut h_eff = [0.0, 0.0, 0.0];
            if plan.enable_exchange {
                h_eff = add_vector(h_eff, observables.exchange_field[idx]);
            }
            if plan.enable_demag {
                h_eff = add_vector(h_eff, observables.demag_field[idx]);
            }
            if plan.external_field.is_some() {
                h_eff = add_vector(h_eff, observables.external_field[idx]);
            }
            h_eff = add_vector(h_eff, volume_anisotropy_field_at_node(*m, plan, idx));

            let (e1, e2) = bases[idx];
            let h_parallel = dot(*m, h_eff);
            let hess = volume_anisotropy_hessian_tangent(*m, e1, e2, plan, idx);
            [
                h_parallel + hess[0][0],
                hess[0][1],
                hess[1][0],
                h_parallel + hess[1][1],
            ]
        })
        .collect();

    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let exchange_coeff = exchange_field_coefficient_for_element(plan, element);
        let volume = topology.element_volumes[element_index];
        let local_mass = [
            [
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
            ],
        ];
        for i in 0..4 {
            let node_i = element[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            for j in 0..4 {
                let node_j = element[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let m_ij = local_mass[i][j];
                let fb_i = &field_blocks[node_i];
                let fb_j = &field_blocks[node_j];

                if plan.enable_exchange {
                    let ex = exchange_coeff * topology.element_stiffness[element_index][i][j];
                    stiffness[(row, col)] += ex;
                    stiffness[(row + n, col + n)] += ex;
                }

                let h11 = 0.5 * (fb_i[0] + fb_j[0]);
                stiffness[(row, col)] += m_ij * h11;

                let h22 = 0.5 * (fb_i[3] + fb_j[3]);
                stiffness[(row + n, col + n)] += m_ij * h22;

                let h12 = 0.5 * (fb_i[1] + fb_j[1]);
                stiffness[(row, col + n)] += m_ij * h12;

                let h21 = 0.5 * (fb_i[2] + fb_j[2]);
                stiffness[(row + n, col)] += m_ij * h21;
            }
        }
    }

    add_surface_anisotropy_2x2(
        plan,
        topology,
        reduction,
        equilibrium,
        bases,
        &mut stiffness,
        n,
    );
    add_dmi_2x2(plan, topology, reduction, bases, &mut stiffness, n);

    (stiffness, mass)
}

pub(super) fn assemble_projected_scalar_operator_complex(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    observables: &EffectiveFieldObservables,
    equilibrium: &[Vector3],
) -> (Vec<Vec<Complex64>>, Vec<Vec<Complex64>>) {
    let active_count = reduction.active_nodes.len();
    let mut stiffness = vec![vec![Complex64::new(0.0, 0.0); active_count]; active_count];
    let mut mass = vec![vec![Complex64::new(0.0, 0.0); active_count]; active_count];
    let parallel_field = observables
        .magnetization
        .iter()
        .enumerate()
        .map(|(index, m)| {
            let mut selected_field = [0.0, 0.0, 0.0];
            if plan.enable_exchange {
                selected_field = add_vector(selected_field, observables.exchange_field[index]);
            }
            if plan.enable_demag {
                selected_field = add_vector(selected_field, observables.demag_field[index]);
            }
            if plan.external_field.is_some() {
                selected_field = add_vector(selected_field, observables.external_field[index]);
            }
            selected_field =
                add_vector(selected_field, volume_anisotropy_field_at_node(*m, plan, index));
            dot(*m, selected_field)
        })
        .collect::<Vec<_>>();

    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let exchange_coeff = exchange_field_coefficient_for_element(plan, element);
        let volume = topology.element_volumes[element_index];
        let local_mass = [
            [
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
            ],
        ];
        let local_shift = [
            parallel_field[element[0] as usize],
            parallel_field[element[1] as usize],
            parallel_field[element[2] as usize],
            parallel_field[element[3] as usize],
        ];
        for i in 0..4 {
            let node_i = element[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            let phase_i = reduction.node_phases[node_i];
            for j in 0..4 {
                let node_j = element[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let phase_j = reduction.node_phases[node_j];
                let coeff = phase_i.conj() * phase_j;
                mass[row][col] += coeff * local_mass[i][j];
                if plan.enable_exchange {
                    stiffness[row][col] +=
                        coeff * exchange_coeff * topology.element_stiffness[element_index][i][j];
                }
                let shift = 0.5 * (local_shift[i] + local_shift[j]);
                stiffness[row][col] += coeff * (local_mass[i][j] * shift);
            }
        }
    }

    add_surface_anisotropy_complex(plan, topology, reduction, equilibrium, &mut stiffness);
    add_dmi_scalar_complex(plan, &mass, &mut stiffness, plan.k_sampling.as_ref());
    (stiffness, mass)
}

pub(super) fn assemble_projected_full_2x2_operator_complex(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    observables: &EffectiveFieldObservables,
    equilibrium: &[Vector3],
    bases: &[(Vector3, Vector3)],
) -> (Vec<Vec<Complex64>>, Vec<Vec<Complex64>>) {
    if matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        return bdmm::assemble(plan, topology, reduction, observables, equilibrium, bases);
    }
    let n = reduction.active_nodes.len();
    let dim = 2 * n;
    let mut stiffness = vec![vec![Complex64::new(0.0, 0.0); dim]; dim];
    let mut mass = vec![vec![Complex64::new(0.0, 0.0); dim]; dim];

    let field_blocks: Vec<[f64; 4]> = observables
        .magnetization
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let mut h_eff = [0.0, 0.0, 0.0];
            if plan.enable_exchange {
                h_eff = add_vector(h_eff, observables.exchange_field[idx]);
            }
            if plan.enable_demag {
                h_eff = add_vector(h_eff, observables.demag_field[idx]);
            }
            if plan.external_field.is_some() {
                h_eff = add_vector(h_eff, observables.external_field[idx]);
            }
            h_eff = add_vector(h_eff, volume_anisotropy_field_at_node(*m, plan, idx));

            let (e1, e2) = bases[idx];
            let h_parallel = dot(*m, h_eff);
            let hess = volume_anisotropy_hessian_tangent(*m, e1, e2, plan, idx);
            [
                h_parallel + hess[0][0],
                hess[0][1],
                hess[1][0],
                h_parallel + hess[1][1],
            ]
        })
        .collect();

    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let exchange_coeff = exchange_field_coefficient_for_element(plan, element);
        let volume = topology.element_volumes[element_index];
        let local_mass = [
            [
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
                volume / 20.0,
            ],
            [
                volume / 20.0,
                volume / 20.0,
                volume / 20.0,
                2.0 * volume / 20.0,
            ],
        ];
        for i in 0..4 {
            let node_i = element[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            let phase_i = reduction.node_phases[node_i];
            let row_root = reduction.active_nodes[row];
            let row_transport = tangent_transport_to_root(node_i, row_root, bases);
            for j in 0..4 {
                let node_j = element[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let coeff = phase_i.conj() * reduction.node_phases[node_j];
                let col_root = reduction.active_nodes[col];
                let col_transport = tangent_transport_to_root(node_j, col_root, bases);
                let m_ij = local_mass[i][j];
                let fb_i = &field_blocks[node_i];
                let fb_j = &field_blocks[node_j];

                add_complex_tangent_block(
                    &mut mass,
                    n,
                    row,
                    col,
                    project_local_tangent_block_to_reduced(
                        coeff,
                        row_transport,
                        [[m_ij, 0.0], [0.0, m_ij]],
                        col_transport,
                    ),
                );

                if plan.enable_exchange {
                    let ex = exchange_coeff * topology.element_stiffness[element_index][i][j];
                    add_complex_tangent_block(
                        &mut stiffness,
                        n,
                        row,
                        col,
                        project_local_tangent_block_to_reduced(
                            coeff,
                            row_transport,
                            [[ex, 0.0], [0.0, ex]],
                            col_transport,
                        ),
                    );
                }

                let h11 = 0.5 * (fb_i[0] + fb_j[0]);
                let h12 = 0.5 * (fb_i[1] + fb_j[1]);
                let h21 = 0.5 * (fb_i[2] + fb_j[2]);
                let h22 = 0.5 * (fb_i[3] + fb_j[3]);
                add_complex_tangent_block(
                    &mut stiffness,
                    n,
                    row,
                    col,
                    project_local_tangent_block_to_reduced(
                        coeff,
                        row_transport,
                        [[m_ij * h11, m_ij * h12], [m_ij * h21, m_ij * h22]],
                        col_transport,
                    ),
                );
            }
        }
    }

    add_surface_anisotropy_2x2_complex(
        plan,
        topology,
        reduction,
        equilibrium,
        bases,
        &mut stiffness,
        n,
    );
    add_dmi_2x2_complex(plan, topology, reduction, bases, &mut stiffness, n);
    (stiffness, mass)
}

fn non_magnetic_or_periodic_boundary_markers(plan: &FemEigenPlanIR) -> HashSet<u32> {
    let mut excluded = HashSet::new();
    if let Some(config) = plan.air_box_config.as_ref() {
        excluded.insert(config.boundary_marker);
    }
    for pair in &plan.mesh.periodic_boundary_pairs {
        excluded.insert(pair.marker_a);
        excluded.insert(pair.marker_b);
    }
    excluded
}

fn is_fm_surface_anisotropy_face(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    face_index: usize,
    face: &[u32; 3],
    excluded_markers: &HashSet<u32>,
) -> bool {
    if let Some(marker) = plan.mesh.boundary_markers.get(face_index) {
        if excluded_markers.contains(marker) {
            return false;
        }
    }
    face.iter().all(|&node| {
        topology
            .magnetic_node_volumes
            .get(node as usize)
            .copied()
            .unwrap_or(0.0)
            > 0.0
    })
}

fn add_surface_anisotropy_real(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    equilibrium: &[Vector3],
    stiffness: &mut DMatrix<f64>,
) {
    let Some((axis, coefficient)) = surface_anisotropy_config(plan) else {
        return;
    };
    let excluded = non_magnetic_or_periodic_boundary_markers(plan);
    let boundary_faces = plan
        .mesh
        .require_tri3_boundary_faces()
        .expect("surface anisotropy requires tri3 facets; planner must reject mixed facets");
    for (face_index, face) in boundary_faces.iter().enumerate() {
        if !is_fm_surface_anisotropy_face(plan, topology, face_index, face, &excluded) {
            continue;
        }
        let local =
            triangle_surface_matrix_scalar(face, &plan.mesh.nodes, axis, equilibrium, coefficient);
        for i in 0..3 {
            let Some(row) = reduction.node_map[face[i] as usize] else {
                continue;
            };
            for j in 0..3 {
                let Some(col) = reduction.node_map[face[j] as usize] else {
                    continue;
                };
                stiffness[(row, col)] += local[i][j];
            }
        }
    }
}

fn add_surface_anisotropy_complex(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    equilibrium: &[Vector3],
    stiffness: &mut [Vec<Complex64>],
) {
    let Some((axis, coefficient)) = surface_anisotropy_config(plan) else {
        return;
    };
    let excluded = non_magnetic_or_periodic_boundary_markers(plan);
    let boundary_faces = plan
        .mesh
        .require_tri3_boundary_faces()
        .expect("surface anisotropy requires tri3 facets; planner must reject mixed facets");
    for (face_index, face) in boundary_faces.iter().enumerate() {
        if !is_fm_surface_anisotropy_face(plan, topology, face_index, face, &excluded) {
            continue;
        }
        let local =
            triangle_surface_matrix_scalar(face, &plan.mesh.nodes, axis, equilibrium, coefficient);
        for i in 0..3 {
            let node_i = face[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            let phase_i = reduction.node_phases[node_i];
            for j in 0..3 {
                let node_j = face[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let phase_j = reduction.node_phases[node_j];
                stiffness[row][col] += phase_i.conj() * phase_j * local[i][j];
            }
        }
    }
}

fn compute_scalar_dmi_nonreciprocal_shift_a_per_m(
    interfacial_dmi: f64,
    bulk_dmi: f64,
    saturation_magnetisation: f64,
    equilibrium_magnetization: &[Vector3],
    interface_normal: Option<Vector3>,
    k: Vector3,
) -> f64 {
    if interfacial_dmi == 0.0 && bulk_dmi == 0.0 {
        return 0.0;
    }
    let ms = saturation_magnetisation.max(1e-30);
    let mut m_sum = [0.0_f64; 3];
    for m in equilibrium_magnetization {
        if m.iter().all(|v| v.is_finite()) {
            m_sum[0] += m[0];
            m_sum[1] += m[1];
            m_sum[2] += m[2];
        }
    }
    let m_norm = dot(m_sum, m_sum).sqrt();
    let m_hat = if m_norm > 1.0e-15 {
        [m_sum[0] / m_norm, m_sum[1] / m_norm, m_sum[2] / m_norm]
    } else {
        [1.0, 0.0, 0.0]
    };
    let n_raw = interface_normal.unwrap_or([0.0, 0.0, 1.0]);
    let n_norm = dot(n_raw, n_raw).sqrt();
    let n_hat = if n_norm > 1.0e-15 {
        [n_raw[0] / n_norm, n_raw[1] / n_norm, n_raw[2] / n_norm]
    } else {
        [0.0, 0.0, 1.0]
    };
    // Moon et al. (PRB 88, 184404, 2013):
    //   Interfacial DMI directional vector: (m0 x n_int) . k
    //   Bulk DMI directional vector:        m0 . k
    let m_cross_n = cross(m_hat, n_hat);
    let interfacial_coeff = 2.0 * interfacial_dmi / (MU0 * ms);
    let bulk_coeff = 2.0 * bulk_dmi / (MU0 * ms);
    interfacial_coeff * dot(m_cross_n, k) + bulk_coeff * dot(m_hat, k)
}

/// Scalar-projected DMI nonreciprocal shift weighted properly by the FEM mass matrix
/// (avoids the missing-mass-matrix 10^24 scaling bug and respects directional symmetry).
fn add_dmi_scalar_complex(
    plan: &FemEigenPlanIR,
    mass: &[Vec<Complex64>],
    stiffness: &mut [Vec<Complex64>],
    k_sampling: Option<&KSamplingIR>,
) {
    let interfacial = plan.interfacial_dmi.unwrap_or(0.0);
    let bulk = plan.bulk_dmi.unwrap_or(0.0);
    if interfacial == 0.0 && bulk == 0.0 {
        return;
    }
    let k = match k_sampling {
        Some(KSamplingIR::Single { k_vector }) => *k_vector,
        _ => [0.0, 0.0, 0.0],
    };
    let nonreciprocal_shift = compute_scalar_dmi_nonreciprocal_shift_a_per_m(
        interfacial,
        bulk,
        plan.material.saturation_magnetisation,
        &plan.equilibrium_magnetization,
        plan.dmi_interface_normal,
        k,
    );
    if nonreciprocal_shift.abs() <= 0.0 {
        return;
    }
    for row in 0..stiffness.len() {
        for col in 0..stiffness[row].len() {
            stiffness[row][col] += mass[row][col] * nonreciprocal_shift;
        }
    }
}

fn surface_anisotropy_2x2_node_tensor(
    m: Vector3,
    e1: Vector3,
    e2: Vector3,
    axis: Vector3,
    coefficient: f64,
) -> [[f64; 2]; 2] {
    // Exact 2nd variation of E_s = -int Ks (m . u)^2 dS:
    //   A^surf_ab = (2 Ks / (mu0 Ms)) * [ (m0 . u)^2 delta_ab - (e_a . u)(e_b . u) ]
    let m_u = dot(m, axis);
    let m_u_sq = m_u * m_u;
    let e1_u = dot(e1, axis);
    let e2_u = dot(e2, axis);
    [
        [
            coefficient * (m_u_sq - e1_u * e1_u),
            -coefficient * e1_u * e2_u,
        ],
        [
            -coefficient * e2_u * e1_u,
            coefficient * (m_u_sq - e2_u * e2_u),
        ],
    ]
}

fn add_surface_anisotropy_2x2(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    equilibrium: &[Vector3],
    bases: &[(Vector3, Vector3)],
    stiffness: &mut DMatrix<f64>,
    n: usize,
) {
    let Some((axis, coefficient)) = surface_anisotropy_config(plan) else {
        return;
    };
    let excluded = non_magnetic_or_periodic_boundary_markers(plan);
    let boundary_faces = plan
        .mesh
        .require_tri3_boundary_faces()
        .expect("surface anisotropy requires tri3 facets; planner must reject mixed facets");
    for (face_index, face) in boundary_faces.iter().enumerate() {
        if !is_fm_surface_anisotropy_face(plan, topology, face_index, face, &excluded) {
            continue;
        }
        let local_mass = triangle_area_mass_matrix(face, &plan.mesh.nodes);
        let tensors = [0, 1, 2].map(|idx| {
            let node = face[idx] as usize;
            let (e1, e2) = bases[node];
            surface_anisotropy_2x2_node_tensor(equilibrium[node], e1, e2, axis, coefficient)
        });
        for i in 0..3 {
            let Some(row) = reduction.node_map[face[i] as usize] else {
                continue;
            };
            for j in 0..3 {
                let Some(col) = reduction.node_map[face[j] as usize] else {
                    continue;
                };
                let m_ij = local_mass[i][j];
                stiffness[(row, col)] += m_ij * 0.5 * (tensors[i][0][0] + tensors[j][0][0]);
                stiffness[(row, col + n)] += m_ij * 0.5 * (tensors[i][0][1] + tensors[j][0][1]);
                stiffness[(row + n, col)] += m_ij * 0.5 * (tensors[i][1][0] + tensors[j][1][0]);
                stiffness[(row + n, col + n)] +=
                    m_ij * 0.5 * (tensors[i][1][1] + tensors[j][1][1]);
            }
        }
    }
}

fn add_surface_anisotropy_2x2_complex(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    equilibrium: &[Vector3],
    bases: &[(Vector3, Vector3)],
    stiffness: &mut [Vec<Complex64>],
    n: usize,
) {
    let Some((axis, coefficient)) = surface_anisotropy_config(plan) else {
        return;
    };
    let excluded = non_magnetic_or_periodic_boundary_markers(plan);
    let boundary_faces = plan
        .mesh
        .require_tri3_boundary_faces()
        .expect("surface anisotropy requires tri3 facets; planner must reject mixed facets");
    for (face_index, face) in boundary_faces.iter().enumerate() {
        if !is_fm_surface_anisotropy_face(plan, topology, face_index, face, &excluded) {
            continue;
        }
        let local_mass = triangle_area_mass_matrix(face, &plan.mesh.nodes);
        let tensors = [0, 1, 2].map(|idx| {
            let node = face[idx] as usize;
            let (e1, e2) = bases[node];
            surface_anisotropy_2x2_node_tensor(equilibrium[node], e1, e2, axis, coefficient)
        });
        for i in 0..3 {
            let node_i = face[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            let phase_i = reduction.node_phases[node_i];
            let row_root = reduction.active_nodes[row];
            let row_transport = tangent_transport_to_root(node_i, row_root, bases);
            for j in 0..3 {
                let node_j = face[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let coeff = phase_i.conj() * reduction.node_phases[node_j];
                let col_root = reduction.active_nodes[col];
                let col_transport = tangent_transport_to_root(node_j, col_root, bases);
                let m_ij = local_mass[i][j];
                let block = [
                    [
                        m_ij * 0.5 * (tensors[i][0][0] + tensors[j][0][0]),
                        m_ij * 0.5 * (tensors[i][0][1] + tensors[j][0][1]),
                    ],
                    [
                        m_ij * 0.5 * (tensors[i][1][0] + tensors[j][1][0]),
                        m_ij * 0.5 * (tensors[i][1][1] + tensors[j][1][1]),
                    ],
                ];
                add_complex_tangent_block(
                    stiffness,
                    n,
                    row,
                    col,
                    project_local_tangent_block_to_reduced(
                        coeff,
                        row_transport,
                        block,
                        col_transport,
                    ),
                );
            }
        }
    }
}

fn element_dmi_coeffs(plan: &FemEigenPlanIR, element: &[u32; 4]) -> (f64, f64, Vector3) {
    let avg = |field: Option<&Vec<f64>>, uniform: Option<f64>| -> f64 {
        if let Some(f) = field {
            let mut sum = 0.0;
            let mut count = 0.0;
            for &node in element {
                if let Some(&v) = f.get(node as usize) {
                    if v.is_finite() {
                        sum += v;
                        count += 1.0;
                    }
                }
            }
            if count > 0.0 {
                return sum / count;
            }
        }
        uniform.filter(|v| v.is_finite()).unwrap_or(0.0)
    };
    let ms = if let Some(ms_field) = plan.material.ms_field.as_ref() {
        let mut sum = 0.0;
        let mut count = 0.0;
        for &node in element {
            if let Some(&v) = ms_field.get(node as usize) {
                if v.is_finite() && v > 0.0 {
                    sum += v;
                    count += 1.0;
                }
            }
        }
        if count > 0.0 {
            sum / count
        } else {
            plan.material.saturation_magnetisation
        }
    } else {
        plan.material.saturation_magnetisation
    }
    .max(1e-30);
    let d_ind = avg(
        plan.material.dind_field.as_ref(),
        plan.interfacial_dmi.or(plan.material.interfacial_dmi),
    );
    let d_bulk = avg(
        plan.material.dbulk_field.as_ref(),
        plan.bulk_dmi.or(plan.material.bulk_dmi),
    );
    let normal = normalize_vector(plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]));
    (d_ind / (MU0 * ms), d_bulk / (MU0 * ms), normal)
}

/// Exact symmetric P1 tetrahedral DMI 2x2 tangent block between nodes `i` and `j`:
///   - Bulk DMI:        (D_bulk / (mu0 Ms)) * (V/4) * (u x v) . (grad phi_i - grad phi_j)
///   - Interfacial DMI: (D_ind  / (mu0 Ms)) * (V/4) *
///       [ (u.n)(v . (grad phi_j - grad phi_i)) - (v.n)(u . (grad phi_j - grad phi_i)) ]
fn dmi_element_2x2_block(
    d_ind_over_mu0_ms: f64,
    d_bulk_over_mu0_ms: f64,
    normal: Vector3,
    volume: f64,
    grad_i: Vector3,
    grad_j: Vector3,
    basis_i: (Vector3, Vector3),
    basis_j: (Vector3, Vector3),
) -> [[f64; 2]; 2] {
    let mut block = [[0.0_f64; 2]; 2];
    let u_vec = [basis_i.0, basis_i.1];
    let v_vec = [basis_j.0, basis_j.1];
    let grad_i_minus_j = [
        grad_i[0] - grad_j[0],
        grad_i[1] - grad_j[1],
        grad_i[2] - grad_j[2],
    ];
    let grad_j_minus_i = [-grad_i_minus_j[0], -grad_i_minus_j[1], -grad_i_minus_j[2]];
    let quarter_vol = 0.25 * volume;
    for a in 0..2 {
        let u = u_vec[a];
        let u_n = dot(u, normal);
        let u_dot_gji = dot(u, grad_j_minus_i);
        for b in 0..2 {
            let v = v_vec[b];
            let mut val = 0.0;
            if d_bulk_over_mu0_ms != 0.0 {
                val += d_bulk_over_mu0_ms * quarter_vol * dot(cross(u, v), grad_i_minus_j);
            }
            if d_ind_over_mu0_ms != 0.0 {
                let v_n = dot(v, normal);
                let v_dot_gji = dot(v, grad_j_minus_i);
                val += d_ind_over_mu0_ms * quarter_vol * (u_n * v_dot_gji - v_n * u_dot_gji);
            }
            block[a][b] = val;
        }
    }
    block
}

pub(super) fn has_any_dmi(plan: &FemEigenPlanIR) -> bool {
    plan.interfacial_dmi.is_some_and(|v| v != 0.0)
        || plan.bulk_dmi.is_some_and(|v| v != 0.0)
        || plan.material.interfacial_dmi.is_some_and(|v| v != 0.0)
        || plan.material.bulk_dmi.is_some_and(|v| v != 0.0)
        || plan
            .material
            .dind_field
            .as_ref()
            .is_some_and(|f| f.iter().any(|&v| v != 0.0))
        || plan
            .material
            .dbulk_field
            .as_ref()
            .is_some_and(|f| f.iter().any(|&v| v != 0.0))
}

/// Apply exact symmetric weak-form bulk and interfacial DMI to the real 2x2 tangent operator.
fn add_dmi_2x2(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    stiffness: &mut DMatrix<f64>,
    n: usize,
) {
    if !has_any_dmi(plan) {
        return;
    }
    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let (d_ind, d_bulk, normal) = element_dmi_coeffs(plan, element);
        if d_ind == 0.0 && d_bulk == 0.0 {
            continue;
        }
        let gradients = &topology.grad_phi[element_index];
        let volume = topology.element_volumes[element_index];
        for i in 0..4 {
            let node_i = element[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            for j in 0..4 {
                let node_j = element[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let block = dmi_element_2x2_block(
                    d_ind,
                    d_bulk,
                    normal,
                    volume,
                    gradients[i],
                    gradients[j],
                    bases[node_i],
                    bases[node_j],
                );
                stiffness[(row, col)] += block[0][0];
                stiffness[(row, col + n)] += block[0][1];
                stiffness[(row + n, col)] += block[1][0];
                stiffness[(row + n, col + n)] += block[1][1];
            }
        }
    }
}

/// Apply exact Hermitian weak-form bulk and interfacial DMI to the complex Bloch 2x2 tangent operator.
fn add_dmi_2x2_complex(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    stiffness: &mut [Vec<Complex64>],
    n: usize,
) {
    if !has_any_dmi(plan) {
        return;
    }
    for (element_index, element) in topology.elements.iter().enumerate() {
        if !topology.magnetic_element_mask[element_index] {
            continue;
        }
        let (d_ind, d_bulk, normal) = element_dmi_coeffs(plan, element);
        if d_ind == 0.0 && d_bulk == 0.0 {
            continue;
        }
        let gradients = &topology.grad_phi[element_index];
        let volume = topology.element_volumes[element_index];
        for i in 0..4 {
            let node_i = element[i] as usize;
            let Some(row) = reduction.node_map[node_i] else {
                continue;
            };
            let phase_i = reduction.node_phases[node_i];
            let row_root = reduction.active_nodes[row];
            let row_transport = tangent_transport_to_root(node_i, row_root, bases);
            for j in 0..4 {
                let node_j = element[j] as usize;
                let Some(col) = reduction.node_map[node_j] else {
                    continue;
                };
                let coeff = phase_i.conj() * reduction.node_phases[node_j];
                let col_root = reduction.active_nodes[col];
                let col_transport = tangent_transport_to_root(node_j, col_root, bases);
                let block = dmi_element_2x2_block(
                    d_ind,
                    d_bulk,
                    normal,
                    volume,
                    gradients[i],
                    gradients[j],
                    bases[node_i],
                    bases[node_j],
                );
                add_complex_tangent_block(
                    stiffness,
                    n,
                    row,
                    col,
                    project_local_tangent_block_to_reduced(
                        coeff,
                        row_transport,
                        block,
                        col_transport,
                    ),
                );
            }
        }
    }
}

fn exchange_field_coefficient_for_element(plan: &FemEigenPlanIR, element: &[u32; 4]) -> f64 {
    let a_ex = if let Some(a_field) = plan.material.a_field.as_ref() {
        let mut sum = 0.0;
        let mut count = 0.0;
        for &node in element {
            if let Some(&v) = a_field.get(node as usize) {
                if v.is_finite() && v >= 0.0 {
                    sum += v;
                    count += 1.0;
                }
            }
        }
        if count > 0.0 {
            sum / count
        } else {
            plan.material.exchange_stiffness
        }
    } else {
        plan.material.exchange_stiffness
    };
    let ms = if let Some(ms_field) = plan.material.ms_field.as_ref() {
        let mut sum = 0.0;
        let mut count = 0.0;
        for &node in element {
            if let Some(&v) = ms_field.get(node as usize) {
                if v.is_finite() && v > 0.0 {
                    sum += v;
                    count += 1.0;
                }
            }
        }
        if count > 0.0 {
            sum / count
        } else {
            plan.material.saturation_magnetisation
        }
    } else {
        plan.material.saturation_magnetisation
    }
    .max(1e-30);
    2.0 * a_ex / (MU0 * ms)
}

fn surface_anisotropy_config(plan: &FemEigenPlanIR) -> Option<(Vector3, f64)> {
    let ks = plan.spin_wave_bc.surface_anisotropy_ks()?;
    let axis = normalize_vector(plan.spin_wave_bc.surface_anisotropy_axis()?);
    // Exact factor of 2 from second variation of E_s = -int Ks (m . u_s)^2 dS.
    let coefficient = 2.0 * ks / (MU0 * plan.material.saturation_magnetisation.max(1e-30));
    Some((axis, coefficient))
}

fn triangle_area_mass_matrix(face: &[u32; 3], nodes: &[[f64; 3]]) -> [[f64; 3]; 3] {
    let p0 = nodes[face[0] as usize];
    let p1 = nodes[face[1] as usize];
    let p2 = nodes[face[2] as usize];
    let area = 0.5 * norm(cross(sub(p1, p0), sub(p2, p0)));
    [
        [2.0 * area / 12.0, area / 12.0, area / 12.0],
        [area / 12.0, 2.0 * area / 12.0, area / 12.0],
        [area / 12.0, area / 12.0, 2.0 * area / 12.0],
    ]
}

fn triangle_surface_matrix_scalar(
    face: &[u32; 3],
    nodes: &[[f64; 3]],
    axis: Vector3,
    equilibrium: &[Vector3],
    coefficient: f64,
) -> [[f64; 3]; 3] {
    let local_mass = triangle_area_mass_matrix(face, nodes);
    // Trace-averaged 2nd variation over the tangent plane:
    //   0.5 * (A_11 + A_22) = (Ks/(mu0 Ms)) * (3 (m0 . u)^2 - 1)
    //                       = 0.5 * coefficient * (3 (m0 . u)^2 - 1)
    let avg_curvature = face
        .iter()
        .map(|node| {
            let m = equilibrium[*node as usize];
            0.5 * (3.0 * dot(m, axis).powi(2) - 1.0)
        })
        .sum::<f64>()
        / 3.0;
    let mut local = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            local[i][j] = coefficient * avg_curvature * local_mass[i][j];
        }
    }
    local
}

/// Single-frequency output from the pure-Rust reference FEM linearized-LLG
/// harmonic operator solver (`FD18` physics validation reference).
#[derive(Debug, Clone)]
pub struct ReferenceFemFrequencyResponsePoint {
    pub frequency_hz: f64,
    pub delta_m_xyz: Vec<[Complex64; 3]>,
    pub mean_delta_m_xyz: [Complex64; 3],
    /// Drive-projected normalized susceptibility `delta_m / h_drive` in `m/A`.
    pub chi_drive_norm_m_per_a: Complex64,
    /// Drive-projected dimensionless SI susceptibility `Ms * delta_m / h_drive`.
    pub chi_drive_si: Complex64,
    pub relative_residual_l2: f64,
    pub tangent_leakage_max: f64,
}

/// Complete sweep result from [`solve_fem_frequency_response_reference_operator`].
#[derive(Debug, Clone)]
pub struct ReferenceFemFrequencyResponseSweep {
    pub active_node_count: usize,
    pub total_magnetic_volume_m3: f64,
    pub points: Vec<ReferenceFemFrequencyResponsePoint>,
}

/// Solve the exact linearized damped LLG harmonic system
///
/// `[i * omega * M * (I - alpha * J) - gamma0 * J * H] q(omega) = b(omega)`
///
/// on a P1 tetrahedral FEM mesh using the same `assemble_full_2x2_operator_real`
/// tangent restoring operator `H` and consistent mass matrix `M` used by the
/// FEM eigenmode reference solver, with consistent weak-form RF torque RHS
/// `b = M * [-gamma0 * T^T (m0 x h_omega)]`.
///
/// Intended exclusively for first-principles physics validation (`FD18`);
/// never used as a silent fallback for production native solvers.
pub fn solve_fem_frequency_response_reference_operator(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Result<ReferenceFemFrequencyResponseSweep, crate::types::RunError> {
    use crate::types::RunError;
    use nalgebra::DVector;

    if plan.fe_order != 1 {
        return Err(RunError {
            message: "FD18 reference FEM frequency response requires P1 magnetization".into(),
        });
    }
    if plan.frequencies_hz.values_hz.is_empty() {
        return Err(RunError {
            message: "reference FEM frequency-response solver requires at least one frequency".into(),
        });
    }
    if plan
        .frequencies_hz
        .values_hz
        .iter()
        .any(|f| !f.is_finite() || *f < 0.0)
    {
        return Err(RunError {
            message: "reference FEM frequency-response frequencies must be finite and non-negative"
                .into(),
        });
    }
    let alpha = plan.material.damping;
    if !alpha.is_finite() || alpha < 0.0 {
        return Err(RunError {
            message: "reference FEM frequency-response damping alpha must be finite and non-negative"
                .into(),
        });
    }
    let gamma0 = plan.gyromagnetic_ratio;
    if !gamma0.is_finite() || gamma0 <= 0.0 {
        return Err(RunError {
            message: "reference FEM frequency-response gyromagnetic ratio must be finite and positive"
                .into(),
        });
    }

    let eigen_plan = FemEigenPlanIR {
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        equilibrium_magnetization: plan.equilibrium_magnetization.clone(),
        material: plan.material.clone(),
        operator: plan.operator.clone(),
        count: 1,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: plan.k_sampling.clone(),
        bias_field_samples: Vec::new(),
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: plan.damping_policy,
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        interfacial_dmi: plan.interfacial_dmi,
        bulk_dmi: plan.bulk_dmi,
        external_field: plan.external_field,
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        spin_wave_bc: plan.spin_wave_bc.clone(),
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        dmi_interface_normal: plan.dmi_interface_normal,
        mode_tracking: None,
        dispersion_validation: None,
        k0_kittel_validation: None,
        solver_policy: None,
        magnetostatic_bc: plan.magnetostatic_bc,
        mtj_interfaces: None,
        include_mechanics: false,
        mechanical_plan: None,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let materialized = super::eigen_equilibrium::materialize_equilibrium_shared(
        &eigen_plan,
        &plan.equilibrium_magnetization,
        None,
    )?;
    let reduction = super::eigen_reduction::build_reduction_map(
        &materialized.problem.topology,
        &plan.spin_wave_bc,
        plan.k_sampling.as_ref(),
    )?;
    if reduction.active_nodes.is_empty() {
        return Err(RunError {
            message: "reference FEM frequency-response solver found no active magnetic nodes".into(),
        });
    }
    if reduction.complex_reduction {
        return Err(RunError {
            message: "reference FEM frequency-response solver currently supports real k=0 tangent reductions only".into(),
        });
    }

    let bases = super::eigen_projection::tangent_bases(&materialized.equilibrium);
    let (stiffness, mass) = assemble_full_2x2_operator_real(
        &eigen_plan,
        &materialized.problem.topology,
        &reduction,
        &materialized.observables,
        &materialized.equilibrium,
        &bases,
    );

    let n = reduction.active_nodes.len();
    let dim = 2 * n;
    let total_nodes = plan.mesh.nodes.len();
    let h_omega = crate::frequency_response::evaluate_localized_rf_source_field(
        &plan.mesh.nodes,
        &plan.excitation,
    );

    // Nodal torque in tangent coordinates: t_i = -gamma0 * T_i^T (m0_i x h_omega_i)
    let mut t1 = vec![Complex64::new(0.0, 0.0); n];
    let mut t2 = vec![Complex64::new(0.0, 0.0); n];
    let mut nodal_volumes = vec![0.0_f64; n];
    for row in 0..n {
        let node_idx = reduction.active_nodes[row];
        let m0 = materialized.equilibrium[node_idx];
        let (e1, e2) = bases[node_idx];
        let h = h_omega[node_idx];
        let cross_mh = [
            m0[1] * h[2] - m0[2] * h[1],
            m0[2] * h[0] - m0[0] * h[2],
            m0[0] * h[1] - m0[1] * h[0],
        ];
        t1[row] = -(cross_mh[0] * e1[0] + cross_mh[1] * e1[1] + cross_mh[2] * e1[2]) * gamma0;
        t2[row] = -(cross_mh[0] * e2[0] + cross_mh[1] * e2[1] + cross_mh[2] * e2[2]) * gamma0;
        let mut vol = 0.0;
        for col in 0..n {
            vol += mass[(row, col)];
        }
        nodal_volumes[row] = vol;
    }
    let total_magnetic_volume_m3: f64 = nodal_volumes.iter().sum();

    // Weak-form consistent mass RHS: b = M * t (stored in block-real layout [re; im])
    let mut rhs_real = DVector::<f64>::zeros(2 * dim);
    for row in 0..n {
        let mut sum1 = Complex64::new(0.0, 0.0);
        let mut sum2 = Complex64::new(0.0, 0.0);
        for col in 0..n {
            let m_rc = mass[(row, col)];
            sum1 += t1[col] * m_rc;
            sum2 += t2[col] * m_rc;
        }
        rhs_real[row] = sum1.re;
        rhs_real[row + n] = sum2.re;
        rhs_real[dim + row] = sum1.im;
        rhs_real[dim + row + n] = sum2.im;
    }
    let rhs_norm = rhs_real.norm();

    let mut h_drive_l2_weighted = 0.0_f64;
    for row in 0..n {
        let h = h_omega[reduction.active_nodes[row]];
        let h_sq = h[0].norm_sqr() + h[1].norm_sqr() + h[2].norm_sqr();
        h_drive_l2_weighted += nodal_volumes[row] * h_sq;
    }
    if h_drive_l2_weighted <= 0.0 {
        return Err(RunError {
            message: "reference FEM frequency-response excitation has zero weight on magnetic nodes"
                .into(),
        });
    }

    let ms = plan.material.saturation_magnetisation;
    let mut points = Vec::with_capacity(plan.frequencies_hz.values_hz.len());

    for &frequency_hz in &plan.frequencies_hz.values_hz {
        let omega = std::f64::consts::TAU * frequency_hz;
        // Assemble [A_re, -A_im; A_im, A_re] for [i*omega*M*(I - alpha*J) - gamma0*J*H]
        let mut block = DMatrix::<f64>::zeros(2 * dim, 2 * dim);
        for r in 0..n {
            for c in 0..n {
                let m_rc = mass[(r, c)];
                let entries = [
                    (r, c, gamma0 * stiffness[(r + n, c)], omega * m_rc),
                    (r, c + n, gamma0 * stiffness[(r + n, c + n)], omega * alpha * m_rc),
                    (r + n, c, -gamma0 * stiffness[(r, c)], -omega * alpha * m_rc),
                    (r + n, c + n, -gamma0 * stiffness[(r, c + n)], omega * m_rc),
                ];
                for (br, bc, re, im) in entries {
                    block[(br, bc)] = re;
                    block[(br, bc + dim)] = -im;
                    block[(br + dim, bc)] = im;
                    block[(br + dim, bc + dim)] = re;
                }
            }
        }

        let solution_real = block.clone().lu().solve(&rhs_real).ok_or_else(|| RunError {
            message: format!(
                "reference FEM frequency-response linear system is singular at f={frequency_hz:.6e} Hz"
            ),
        })?;
        let residual = &block * &solution_real - &rhs_real;
        let relative_residual_l2 = if rhs_norm > 0.0 {
            residual.norm() / rhs_norm
        } else {
            residual.norm()
        };

        let mut delta_m_xyz = vec![[Complex64::new(0.0, 0.0); 3]; total_nodes];
        let mut mean_delta_m_xyz = [Complex64::new(0.0, 0.0); 3];
        let mut chi_num = Complex64::new(0.0, 0.0);
        let mut tangent_leakage_max = 0.0_f64;

        for row in 0..n {
            let node_idx = reduction.active_nodes[row];
            let (e1, e2) = bases[node_idx];
            let m0 = materialized.equilibrium[node_idx];
            let q1 = Complex64::new(solution_real[row], solution_real[dim + row]);
            let q2 = Complex64::new(solution_real[row + n], solution_real[dim + row + n]);
            let dm = [
                q1 * e1[0] + q2 * e2[0],
                q1 * e1[1] + q2 * e2[1],
                q1 * e1[2] + q2 * e2[2],
            ];
            let leakage = (dm[0] * m0[0] + dm[1] * m0[1] + dm[2] * m0[2]).norm();
            if leakage > tangent_leakage_max {
                tangent_leakage_max = leakage;
            }
            delta_m_xyz[node_idx] = dm;
            let vol = nodal_volumes[row];
            let h = h_omega[node_idx];
            for axis in 0..3 {
                mean_delta_m_xyz[axis] += dm[axis] * vol;
                chi_num += dm[axis] * h[axis].conj() * vol;
            }
        }
        if total_magnetic_volume_m3 > 0.0 {
            for axis in 0..3 {
                mean_delta_m_xyz[axis] /= total_magnetic_volume_m3;
            }
        }
        let chi_drive_norm_m_per_a = chi_num / h_drive_l2_weighted;
        let chi_drive_si = chi_drive_norm_m_per_a * ms;

        points.push(ReferenceFemFrequencyResponsePoint {
            frequency_hz,
            delta_m_xyz,
            mean_delta_m_xyz,
            chi_drive_norm_m_per_a,
            chi_drive_si,
            relative_residual_l2,
            tangent_leakage_max,
        });
    }

    Ok(ReferenceFemFrequencyResponseSweep {
        active_node_count: n,
        total_magnetic_volume_m3,
        points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bdmm_frame_pair_preserves_cartesian_mass_and_antisymmetric_gyro() {
        let frame_i = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let frame_j = ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let m = [0.0, 0.0, 1.0];
        let (mass_ij, gyro_ij) = bdmm_frame_pair(frame_i, frame_j, m);
        let (mass_ji, gyro_ji) = bdmm_frame_pair(frame_j, frame_i, m);
        assert_eq!(mass_ij, [[0.0, 0.0], [1.0, 0.0]]);
        assert_eq!(gyro_ij, [[1.0, 0.0], [0.0, 0.0]]);
        for a in 0..2 {
            for b in 0..2 {
                assert_eq!(mass_ij[a][b], mass_ji[b][a]);
                assert_eq!(gyro_ij[a][b], -gyro_ji[b][a]);
            }
        }
    }

    #[test]
    fn bdmm_exchange_curvature_cancels_uniform_rotation_at_gamma() {
        // A common rotation of a nonuniform texture leaves exchange energy unchanged.
        let m = [[1.0, 0.0, 0.0], [0.6, 0.8, 0.0]];
        let dm = [cross([0.0, 0.0, 1.0], m[0]), cross([0.0, 0.0, 1.0], m[1])];
        let exchange = [[2.0, -2.0], [-2.0, 2.0]];
        let mut quadratic = 0.0;
        for i in 0..2 {
            let curvature = (0..2)
                .map(|j| bdmm_exchange_curvature(exchange[i][j], m[i], m[j]))
                .sum::<f64>();
            quadratic += curvature * dot(dm[i], dm[i]);
            for j in 0..2 {
                quadratic += exchange[i][j] * dot(dm[i], dm[j]);
            }
        }
        assert!(quadratic.abs() < 1e-14);
    }

    #[test]
    fn c2_dmi_element_block_is_strictly_symmetric_under_node_swap() {
        let grad_i = [1.2e8, -0.7e8, 0.3e8];
        let grad_j = [-0.4e8, 1.5e8, -0.9e8];
        let basis_i = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let basis_j = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let normal = [0.0, 0.0, 1.0];
        let b_ij = dmi_element_2x2_block(
            1.5e-3 / (MU0 * 8.0e5),
            2.0e-3 / (MU0 * 8.0e5),
            normal,
            1.0e-27,
            grad_i,
            grad_j,
            basis_i,
            basis_j,
        );
        let b_ji = dmi_element_2x2_block(
            1.5e-3 / (MU0 * 8.0e5),
            2.0e-3 / (MU0 * 8.0e5),
            normal,
            1.0e-27,
            grad_j,
            grad_i,
            basis_j,
            basis_i,
        );
        for a in 0..2 {
            for b in 0..2 {
                assert!(
                    (b_ij[a][b] - b_ji[b][a]).abs() < 1e-24,
                    "DMI block must satisfy K_(i,a),(j,b) == K_(j,b),(i,a)"
                );
            }
        }
    }

    #[test]
    fn c2_surface_anisotropy_tensor_has_exact_factor_two_and_sign() {
        // Easy axis along z: m0 = z -> restoring +2 Ks/(mu0 Ms) on both e1, e2
        let coeff = 2.0 * 1.0e-3 / (MU0 * 8.0e5);
        let easy = surface_anisotropy_2x2_node_tensor(
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            coeff,
        );
        assert!((easy[0][0] - coeff).abs() < 1e-12 * coeff);
        assert!((easy[1][1] - coeff).abs() < 1e-12 * coeff);
        assert!(easy[0][1].abs() < 1e-12);

        // Perpendicular m0 = x, e1 = y, e2 = z -> softening -2 Ks/(mu0 Ms) on e2 only
        let perp = surface_anisotropy_2x2_node_tensor(
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            coeff,
        );
        assert!(perp[0][0].abs() < 1e-12);
        assert!((perp[1][1] + coeff).abs() < 1e-12 * coeff);
    }

    #[test]
    fn scalar_dmi_shift_obeys_moon_directional_selection_rules() {
        let m0 = vec![[1.0, 0.0, 0.0]; 4];
        let d_ind = 1.5e-3;
        let ms = 8.0e5;
        // For m0 = +x and n = +z: m0 x n = -y -> interfacial DMI vanishes in BV (k || x)
        // and is antisymmetric in DE (k || +-y).
        let bv_shift = compute_scalar_dmi_nonreciprocal_shift_a_per_m(
            d_ind,
            0.0,
            ms,
            &m0,
            Some([0.0, 0.0, 1.0]),
            [4.0e7, 0.0, 0.0],
        );
        assert!(bv_shift.abs() < 1.0e-12);
        let de_plus = compute_scalar_dmi_nonreciprocal_shift_a_per_m(
            d_ind,
            0.0,
            ms,
            &m0,
            Some([0.0, 0.0, 1.0]),
            [0.0, 4.0e7, 0.0],
        );
        let de_minus = compute_scalar_dmi_nonreciprocal_shift_a_per_m(
            d_ind,
            0.0,
            ms,
            &m0,
            Some([0.0, 0.0, 1.0]),
            [0.0, -4.0e7, 0.0],
        );
        let expected_mag = 2.0 * d_ind * 4.0e7 / (MU0 * ms);
        assert!((de_plus + expected_mag).abs() < 1.0e-9 * expected_mag);
        assert!((de_minus - expected_mag).abs() < 1.0e-9 * expected_mag);
    }
}
