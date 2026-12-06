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

/// Scalar-projected DMI nonreciprocal shift weighted properly by the FEM mass matrix
/// (avoids the missing-mass-matrix 10^24 scaling bug).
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
    let ms = plan.material.saturation_magnetisation.max(1e-30);
    let interfacial_coeff = 2.0 * interfacial / (MU0 * ms);
    let bulk_coeff = 2.0 * bulk / (MU0 * ms);
    let nonreciprocal_shift = interfacial_coeff * (k[0] + k[1]) + bulk_coeff * (k[0] + k[1] + k[2]);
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

fn has_any_dmi(plan: &FemEigenPlanIR) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
