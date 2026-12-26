use super::eigen_math::{add_vector, cross, dot, normalize_vector, scale_vector};
use fullmag_engine::Vector3;
use fullmag_engine::MU0;
use fullmag_ir::FemEigenPlanIR;

fn node_ms(plan: &FemEigenPlanIR, node_idx: Option<usize>) -> f64 {
    node_idx
        .and_then(|idx| plan.material.ms_field.as_ref().and_then(|f| f.get(idx).copied()))
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(plan.material.saturation_magnetisation)
        .max(1e-30)
}

fn node_scalar(
    field: Option<&Vec<f64>>,
    uniform: Option<f64>,
    node_idx: Option<usize>,
) -> f64 {
    node_idx
        .and_then(|idx| field.and_then(|f| f.get(idx).copied()))
        .or(uniform)
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

fn orthonormal_cubic_axes(plan: &FemEigenPlanIR) -> (Vector3, Vector3, Vector3) {
    let c1 = normalize_vector(
        plan.material
            .cubic_anisotropy_axis1
            .unwrap_or([1.0, 0.0, 0.0]),
    );
    let raw_c2 = plan
        .material
        .cubic_anisotropy_axis2
        .unwrap_or([0.0, 1.0, 0.0]);
    let proj = dot(raw_c2, c1);
    let ortho_c2 = [
        raw_c2[0] - proj * c1[0],
        raw_c2[1] - proj * c1[1],
        raw_c2[2] - proj * c1[2],
    ];
    let c2_norm = dot(ortho_c2, ortho_c2).sqrt();
    let c2 = if c2_norm > 1e-12 {
        scale_vector(ortho_c2, 1.0 / c2_norm)
    } else {
        // Fallback orthogonal axis if user passed nearly parallel axes.
        let seed = if c1[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        normalize_vector(cross(c1, seed))
    };
    let c3 = normalize_vector(cross(c1, c2));
    (c1, c2, c3)
}

/// Compute the uniaxial anisotropy effective field at a single node.
///
/// e_u = -Ku1 (m · u)^2 - Ku2 (m · u)^4
/// H_uni = (2 Ku1 / (mu0 Ms)) (m · u) u + (4 Ku2 / (mu0 Ms)) (m · u)^3 u
fn uniaxial_anisotropy_field_opt(
    m: Vector3,
    plan: &FemEigenPlanIR,
    node_idx: Option<usize>,
) -> Vector3 {
    let ku1 = node_scalar(
        plan.material.ku_field.as_ref(),
        plan.material.uniaxial_anisotropy,
        node_idx,
    );
    let ku2 = node_scalar(
        plan.material.ku2_field.as_ref(),
        plan.material.uniaxial_anisotropy_k2,
        node_idx,
    );
    if ku1 == 0.0 && ku2 == 0.0 {
        return [0.0, 0.0, 0.0];
    }
    let axis = normalize_vector(plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]));
    let ms = node_ms(plan, node_idx);
    let m_dot_u = dot(m, axis);
    let coeff = (2.0 * ku1 * m_dot_u + 4.0 * ku2 * m_dot_u * m_dot_u * m_dot_u) / (MU0 * ms);
    scale_vector(axis, coeff)
}

/// Compute the cubic anisotropy effective field at a single node.
///
/// e_c = Kc1 * sigma + Kc2 * (m1^2 m2^2 m3^2) + Kc3 * sigma^2
/// where sigma = m1^2 m2^2 + m2^2 m3^2 + m1^2 m3^2, H_c = -(1/(mu0 Ms)) d(e_c)/dm.
fn cubic_anisotropy_field_opt(
    m: Vector3,
    plan: &FemEigenPlanIR,
    node_idx: Option<usize>,
) -> Vector3 {
    let kc1 = node_scalar(
        plan.material.kc1_field.as_ref(),
        plan.material.cubic_anisotropy_kc1,
        node_idx,
    );
    let kc2 = node_scalar(
        plan.material.kc2_field.as_ref(),
        plan.material.cubic_anisotropy_kc2,
        node_idx,
    );
    let kc3 = node_scalar(
        plan.material.kc3_field.as_ref(),
        plan.material.cubic_anisotropy_kc3,
        node_idx,
    );
    if kc1 == 0.0 && kc2 == 0.0 && kc3 == 0.0 {
        return [0.0, 0.0, 0.0];
    }
    let (c1, c2, c3) = orthonormal_cubic_axes(plan);
    let ms = node_ms(plan, node_idx);

    let m1 = dot(m, c1);
    let m2 = dot(m, c2);
    let m3 = dot(m, c3);
    let m1_sq = m1 * m1;
    let m2_sq = m2 * m2;
    let m3_sq = m3 * m3;
    let sigma = m1_sq * m2_sq + m2_sq * m3_sq + m1_sq * m3_sq;
    let kc1_eff = kc1 + 2.0 * kc3 * sigma;

    let pf = -2.0 / (MU0 * ms);
    let g1 = pf * (kc1_eff * m1 * (m2_sq + m3_sq) + kc2 * m1 * m2_sq * m3_sq);
    let g2 = pf * (kc1_eff * m2 * (m1_sq + m3_sq) + kc2 * m2 * m1_sq * m3_sq);
    let g3 = pf * (kc1_eff * m3 * (m1_sq + m2_sq) + kc2 * m3 * m1_sq * m2_sq);

    [
        g1 * c1[0] + g2 * c2[0] + g3 * c3[0],
        g1 * c1[1] + g2 * c2[1] + g3 * c3[1],
        g1 * c1[2] + g2 * c2[2] + g3 * c3[2],
    ]
}

/// Compute the total volume anisotropy field (uniaxial + cubic) using scalar material values.
pub(super) fn volume_anisotropy_field(m: Vector3, plan: &FemEigenPlanIR) -> Vector3 {
    add_vector(
        uniaxial_anisotropy_field_opt(m, plan, None),
        cubic_anisotropy_field_opt(m, plan, None),
    )
}

/// Compute the uniaxial anisotropy field at a specific mesh node (Ku1, Ku2, ku_field, ku2_field).
pub(super) fn uniaxial_anisotropy_field_at_node(
    m: Vector3,
    plan: &FemEigenPlanIR,
    node_idx: usize,
) -> Vector3 {
    uniaxial_anisotropy_field_opt(m, plan, Some(node_idx))
}

/// Compute the cubic anisotropy field at a specific mesh node (Kc1..3, kc1..3_field).
pub(super) fn cubic_anisotropy_field_at_node(
    m: Vector3,
    plan: &FemEigenPlanIR,
    node_idx: usize,
) -> Vector3 {
    cubic_anisotropy_field_opt(m, plan, Some(node_idx))
}

/// Compute the total volume anisotropy field (uniaxial + cubic) at a specific mesh node,
/// honoring per-node `ms_field`, `ku_field`, `ku2_field`, `kc1_field`, `kc2_field`, `kc3_field`.
pub(super) fn volume_anisotropy_field_at_node(
    m: Vector3,
    plan: &FemEigenPlanIR,
    node_idx: usize,
) -> Vector3 {
    add_vector(
        uniaxial_anisotropy_field_opt(m, plan, Some(node_idx)),
        cubic_anisotropy_field_opt(m, plan, Some(node_idx)),
    )
}

/// Exact 2x2 tangent-plane second variation of the volume anisotropy energy density:
///   K^ani_{ab} = (1 / (mu0 Ms)) * e_a^T (d^2 e_ani / dm^2) e_b
///              = - e_a^T (d H_ani / dm) e_b
/// so that the total local stiffness block is `h_parallel * delta_{ab} + K^ani_{ab}`.
pub(super) fn volume_anisotropy_hessian_tangent(
    m: Vector3,
    e1: Vector3,
    e2: Vector3,
    plan: &FemEigenPlanIR,
    node_idx: usize,
) -> [[f64; 2]; 2] {
    let mut hess = [[0.0_f64; 2]; 2];
    let ms = node_ms(plan, Some(node_idx));
    let inv_mu0_ms = 1.0 / (MU0 * ms);

    // 1. Uniaxial: e_u = -Ku1*(m.u)^2 - Ku2*(m.u)^4
    //    d^2 e_u / dm^2 = -(2 Ku1 + 12 Ku2 (m.u)^2) u u^T
    let ku1 = node_scalar(
        plan.material.ku_field.as_ref(),
        plan.material.uniaxial_anisotropy,
        Some(node_idx),
    );
    let ku2 = node_scalar(
        plan.material.ku2_field.as_ref(),
        plan.material.uniaxial_anisotropy_k2,
        Some(node_idx),
    );
    if ku1 != 0.0 || ku2 != 0.0 {
        let u = normalize_vector(plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]));
        let m_dot_u = dot(m, u);
        let coeff = -(2.0 * ku1 + 12.0 * ku2 * m_dot_u * m_dot_u) * inv_mu0_ms;
        let eu = [dot(e1, u), dot(e2, u)];
        for a in 0..2 {
            for b in 0..2 {
                hess[a][b] += coeff * eu[a] * eu[b];
            }
        }
    }

    // 2. Cubic: e_c = Kc1*sigma + Kc2*(m1^2 m2^2 m3^2) + Kc3*sigma^2
    let kc1 = node_scalar(
        plan.material.kc1_field.as_ref(),
        plan.material.cubic_anisotropy_kc1,
        Some(node_idx),
    );
    let kc2 = node_scalar(
        plan.material.kc2_field.as_ref(),
        plan.material.cubic_anisotropy_kc2,
        Some(node_idx),
    );
    let kc3 = node_scalar(
        plan.material.kc3_field.as_ref(),
        plan.material.cubic_anisotropy_kc3,
        Some(node_idx),
    );
    if kc1 != 0.0 || kc2 != 0.0 || kc3 != 0.0 {
        let (c1, c2, c3) = orthonormal_cubic_axes(plan);
        let mc = [dot(m, c1), dot(m, c2), dot(m, c3)];
        let msq = [mc[0] * mc[0], mc[1] * mc[1], mc[2] * mc[2]];
        let s = [msq[1] + msq[2], msq[0] + msq[2], msq[0] + msq[1]];
        let sigma = msq[0] * msq[1] + msq[1] * msq[2] + msq[0] * msq[2];
        let g = [2.0 * mc[0] * s[0], 2.0 * mc[1] * s[1], 2.0 * mc[2] * s[2]];
        let kc1_eff = kc1 + 2.0 * kc3 * sigma;

        let mut d2e = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            let other_prod = match i {
                0 => msq[1] * msq[2],
                1 => msq[0] * msq[2],
                _ => msq[0] * msq[1],
            };
            d2e[i][i] = kc1_eff * (2.0 * s[i]) + 2.0 * kc3 * g[i] * g[i] + 2.0 * kc2 * other_prod;
            for j in (i + 1)..3 {
                let l = 3 - i - j;
                let off = kc1_eff * (4.0 * mc[i] * mc[j])
                    + 2.0 * kc3 * g[i] * g[j]
                    + 4.0 * kc2 * mc[i] * mc[j] * msq[l];
                d2e[i][j] = off;
                d2e[j][i] = off;
            }
        }
        let ec = [
            [dot(e1, c1), dot(e1, c2), dot(e1, c3)],
            [dot(e2, c1), dot(e2, c2), dot(e2, c3)],
        ];
        for a in 0..2 {
            for b in 0..2 {
                let mut val = 0.0;
                for i in 0..3 {
                    for j in 0..3 {
                        val += ec[a][i] * d2e[i][j] * ec[b][j];
                    }
                }
                hess[a][b] += val * inv_mu0_ms;
            }
        }
    }

    hess
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_plan() -> FemEigenPlanIR {
        FemEigenPlanIR {
            mesh_name: "ani_test".to_string(),
            mesh_source: None,
            mesh: fullmag_ir::MeshIR {
                quadratic_geometry: None,
                mesh_name: "ani_test".to_string(),
                nodes: vec![[0.0, 0.0, 0.0]],
                cells: fullmag_ir::FemConnectivityIR::empty(),
                element_markers: Vec::new(),
                facets: fullmag_ir::FemFacetConnectivityIR::empty(),
                boundary_markers: Vec::new(),
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            },
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
            domain_frame: None,
            fe_order: 1,
            hmax: 1.0e-9,
            equilibrium_magnetization: vec![[0.0, 0.0, 1.0]],
            material: fullmag_ir::MaterialIR {
                name: "test".to_string(),
                saturation_magnetisation: 521_000.0,
                exchange_stiffness: 15.0e-12,
                damping: 0.01,
                uniaxial_anisotropy: None,
                uniaxial_anisotropy_k2: None,
                anisotropy_axis: Some([0.0, 0.0, 1.0]),
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: Some([1.0, 0.0, 0.0]),
                cubic_anisotropy_axis2: Some([0.0, 1.0, 0.0]),
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: false,
            },
            count: 2,
            target: fullmag_ir::EigenTargetIR::Lowest,
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: None,
            bias_field_samples: Vec::new(),
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            enable_exchange: true,
            enable_demag: false,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            bulk_dmi: None,
            external_field: None,
            gyromagnetic_ratio: 2.211e5,
            precision: fullmag_ir::ExecutionPrecision::Double,
            exchange_bc: fullmag_ir::ExchangeBoundaryCondition::Neumann,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            demag_realization: None,
            air_box_config: None,
            mode_tracking: None,
            dispersion_validation: None,
            k0_kittel_validation: None,
            solver_policy: None,
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::Open,
            include_mechanics: false,
            mechanical_plan: None,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
            mtj_interfaces: None,
        }
    }

    #[test]
    fn c2_ku2_and_kc2_kc3_work_when_ku1_or_kc1_is_none() {
        let mut plan = test_plan();
        plan.material.uniaxial_anisotropy = None;
        plan.material.uniaxial_anisotropy_k2 = Some(50_000.0);
        let h_u2 = volume_anisotropy_field_at_node([0.0, 0.0, 1.0], &plan, 0);
        let expected_u2 = 4.0 * 50_000.0 / (MU0 * 521_000.0);
        assert!((h_u2[2] - expected_u2).abs() < 1e-6 * expected_u2);

        plan.material.uniaxial_anisotropy_k2 = None;
        plan.material.cubic_anisotropy_kc1 = None;
        plan.material.cubic_anisotropy_kc3 = Some(20_000.0);
        let s = 1.0 / 3.0_f64.sqrt();
        let h_c3 = volume_anisotropy_field_at_node([s, s, s], &plan, 0);
        // At [111]: sigma = 1/3, m_i*(m_j^2+m_k^2) = 2/(3*sqrt(3)),
        // H_i = -2/(mu0 Ms) * (2*Kc3*sigma) * m_i * (2/3)
        let expected_c3 = -2.0 / (MU0 * 521_000.0) * (2.0 * 20_000.0 / 3.0) * s * (2.0 / 3.0);
        assert!((h_c3[0] - expected_c3).abs() < 1e-6 * expected_c3.abs());
    }

    #[test]
    fn c2_uniaxial_and_cubic_hessian_match_analytic_kittel_fields() {
        // In-plane m = x with PMA u = z, e1 = y, e2 = z -> K_22 = -2 Ku1 / (mu0 Ms)
        let mut plan = test_plan();
        plan.material.uniaxial_anisotropy = Some(161_950.0);
        let h = volume_anisotropy_hessian_tangent(
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            &plan,
            0,
        );
        let hk = 2.0 * 161_950.0 / (MU0 * 521_000.0);
        assert!(h[0][0].abs() < 1e-9);
        assert!(h[0][1].abs() < 1e-9);
        assert!((h[1][1] + hk).abs() < 1e-6 * hk);

        // Cubic [111]: m0.H_c + K_ab = (-4/3 Kc1 - 4/9 Kc2 - 8/9 Kc3)/(mu0 Ms) * delta_ab
        let mut cplan = test_plan();
        cplan.material.cubic_anisotropy_kc1 = Some(48_000.0);
        cplan.material.cubic_anisotropy_kc2 = Some(15_000.0);
        cplan.material.cubic_anisotropy_kc3 = Some(9_000.0);
        let s = 1.0 / 3.0_f64.sqrt();
        let m = [s, s, s];
        let e1 = normalize_vector([1.0, -1.0, 0.0]);
        let e2 = normalize_vector(cross(m, e1));
        let h_c = volume_anisotropy_field_at_node(m, &cplan, 0);
        let h_par = dot(m, h_c);
        let hess = volume_anisotropy_hessian_tangent(m, e1, e2, &cplan, 0);
        let expected =
            (-(4.0 / 3.0) * 48_000.0 - (4.0 / 9.0) * 15_000.0 - (8.0 / 9.0) * 9_000.0)
                / (MU0 * 521_000.0);
        assert!((h_par + hess[0][0] - expected).abs() < 1e-6 * expected.abs());
        assert!((h_par + hess[1][1] - expected).abs() < 1e-6 * expected.abs());
        assert!(hess[0][1].abs() < 1e-6 * expected.abs());
    }
}
