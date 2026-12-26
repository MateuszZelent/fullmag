use super::eigen_certificate::{
    build_owned_modal_certificate_v6_binding, modal_v6_error, MODAL_CERTIFICATE_BINDING_ACCEPTED,
};
use super::eigen_constants::{
    MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE,
    MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN,
    MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE,
    MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN, MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN,
    MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG, MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1,
    MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2, MODAL_LINEARIZATION_TERM_ANISOTROPY,
    MODAL_LINEARIZATION_TERM_DAMPING, MODAL_LINEARIZATION_TERM_DEMAG,
    MODAL_LINEARIZATION_TERM_DMI, MODAL_LINEARIZATION_TERM_EXCHANGE,
    MODAL_LINEARIZATION_TERM_FIELD, MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY,
    SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_DETAIL, SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_REASON,
};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use fullmag_fem_sys as ffi;

pub(crate) const MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE: u32 = 1 << 5;
pub(crate) const MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS: u32 = 1 << 6;
pub(crate) const MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY: u32 = 1 << 7;
pub(crate) const MODAL_LINEARIZATION_TERM_LINEARIZED_STT: u32 = 1 << 8;
pub(crate) const MODAL_MTJ_FLAG_LUMPED_MASS: u32 = 1 << 6;
pub(crate) const MODAL_MTJ_FLAG_IEC_QUADRATURE: u32 = 1 << 7;

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
const _: () = {
    assert!(
        MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE
            == ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE
    );
    assert!(
        MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS
            == ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS
    );
    assert!(
        MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY
            == ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY
    );
    assert!(
        MODAL_LINEARIZATION_TERM_LINEARIZED_STT
            == ffi::mtj_eigen::FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT
    );
    assert!(MODAL_MTJ_FLAG_LUMPED_MASS == ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS);
    assert!(MODAL_MTJ_FLAG_IEC_QUADRATURE == ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE);
    assert!(
        MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE
            == ffi::FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE
    );
};

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub(crate) struct ModalMtjSttFacetSpec {
    pub fl_nodes: [u32; 3],
    pub rl_nodes: [u32; 3],
    pub fl_active: bool,
    pub rl_active: bool,
    pub fl_receives_torque: bool,
    pub rl_receives_torque: bool,
    pub area_m2: f64,
    pub tau_fl_j_per_m2: f64,
    pub tau_dl_j_per_m2: f64,
    pub dtau_fl_dc0_j_per_m2: f64,
    pub dtau_dl_dc0_j_per_m2: f64,
    pub fl_equilibrium_m0_xyz: [f64; 3],
    pub rl_equilibrium_m0_xyz: [f64; 3],
}

#[derive(Debug, Clone, Default, PartialEq)]
#[allow(dead_code)]
pub(crate) struct ModalMtjEigenExtensionConfig {
    pub volume_only_h_eff0_xyz: Option<Vec<f64>>,
    pub h_eff0_excludes_surface: bool,
    pub include_gilbert_damping: bool,
    pub require_cudss_general: bool,
    pub use_lumped_mass: bool,
    pub stt_facets: Vec<ModalMtjSttFacetSpec>,
}

pub(crate) fn mtj_term_presence_mask(
    mtj: Option<&fullmag_ir::ResolvedFemMtjInterfacesIR>,
    has_stt_facets: bool,
) -> u32 {
    let mut mask = 0_u32;
    if let Some(mtj) = mtj {
        if !mtj.interlayer_couplings.is_empty() {
            mask |= MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE;
        }
        if !mtj.exchange_bias_interfaces.is_empty() {
            mask |= MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS;
        }
        if !mtj.interfacial_anisotropies.is_empty() {
            mask |= MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY;
        }
    }
    if has_stt_facets {
        mask |= MODAL_LINEARIZATION_TERM_LINEARIZED_STT;
    }
    mask
}

fn mtj_interfaces_have_active_content(mtj: &fullmag_ir::ResolvedFemMtjInterfacesIR) -> bool {
    !mtj.interlayer_couplings.is_empty()
        || !mtj.exchange_bias_interfaces.is_empty()
        || !mtj.interfacial_anisotropies.is_empty()
        || mtj.ms_element_field.is_some()
        || mtj.a_element_field.is_some()
}

pub(crate) fn mtj_interfaces_require_modal_extension(plan: &FemEigenPlanIR) -> bool {
    plan.mtj_interfaces
        .as_ref()
        .is_some_and(mtj_interfaces_have_active_content)
}

pub(crate) fn shared_domain_mtj_interfaces_signature(
    plan: &FemEigenPlanIR,
) -> Result<Option<(u32, String)>, RunError> {
    let Some(mtj) = plan.mtj_interfaces.as_ref() else {
        return Ok(None);
    };
    if !mtj_interfaces_have_active_content(mtj) {
        return Ok(None);
    }
    let mask = mtj_term_presence_mask(Some(mtj), false);
    let digest = shared_domain_content_digest(
        "mtj_interfaces_eigen_v1",
        &serde_json::json!({
            "term_presence_mask": mask,
            "ms_element_field": mtj.ms_element_field,
            "a_element_field": mtj.a_element_field,
            "use_consistent_mass": mtj.use_consistent_mass,
            "interlayer_couplings": mtj.interlayer_couplings,
            "exchange_bias_interfaces": mtj.exchange_bias_interfaces,
            "interfacial_anisotropies": mtj.interfacial_anisotropies,
        }),
    )?;
    Ok(Some((mask, digest)))
}

fn validate_unit_direction_3d(dir: [f64; 3], label: &str) -> Result<(), RunError> {
    if dir.iter().any(|v| !v.is_finite()) {
        return Err(RunError {
            message: format!("{label} contains non-finite coordinate"),
        });
    }
    let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    if !norm.is_finite() || (norm - 1.0).abs() > 1.0e-3 {
        return Err(RunError {
            message: format!("{label} must be unit-normalized (norm={norm:.6})"),
        });
    }
    Ok(())
}

fn validate_magnetic_facet_nodes(
    facet: &[u32; 3],
    topology: &MeshTopology,
    label: &str,
) -> Result<(), RunError> {
    for &node in facet {
        let idx = node as usize;
        if idx >= topology.n_nodes {
            return Err(RunError {
                message: format!("{label} node {node} is out of mesh range {}", topology.n_nodes),
            });
        }
        if topology.magnetic_node_volumes[idx] <= 0.0 {
            return Err(RunError {
                message: format!("{label} references non-magnetic node {node}"),
            });
        }
    }
    Ok(())
}

pub(crate) fn validate_shared_domain_mtj_interfaces(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
) -> Result<(), RunError> {
    let Some(mtj) = plan.mtj_interfaces.as_ref() else {
        return Ok(());
    };
    if let Some(ms) = mtj.ms_element_field.as_ref() {
        if ms.len() != topology.n_elements {
            return Err(RunError {
                message: format!(
                    "MTJ DG0 ms_element_field length {} does not match mesh element count {}",
                    ms.len(),
                    topology.n_elements
                ),
            });
        }
        for (elem, (&val, &is_mag)) in ms
            .iter()
            .zip(topology.magnetic_element_mask.iter())
            .enumerate()
        {
            if !val.is_finite() || val < 0.0 || (is_mag && val <= 0.0) {
                return Err(RunError {
                    message: format!(
                        "MTJ DG0 ms_element_field has invalid value {val} at element {elem} (magnetic={is_mag})"
                    ),
                });
            }
        }
    }
    if let Some(a_ex) = mtj.a_element_field.as_ref() {
        if a_ex.len() != topology.n_elements {
            return Err(RunError {
                message: format!(
                    "MTJ DG0 a_element_field length {} does not match mesh element count {}",
                    a_ex.len(),
                    topology.n_elements
                ),
            });
        }
        for (elem, (&val, &is_mag)) in a_ex
            .iter()
            .zip(topology.magnetic_element_mask.iter())
            .enumerate()
        {
            if !val.is_finite() || val < 0.0 || (plan.enable_exchange && is_mag && val <= 0.0) {
                return Err(RunError {
                    message: format!(
                        "MTJ DG0 a_element_field has invalid value {val} at element {elem} (magnetic={is_mag})"
                    ),
                });
            }
        }
    }
    for iec in &mtj.interlayer_couplings {
        if iec.minus_facet_nodes.is_empty()
            || iec.minus_facet_nodes.len() != iec.plus_facet_nodes.len()
            || iec.minus_facet_nodes.len() != iec.facet_areas_m2.len()
        {
            return Err(RunError {
                message: format!(
                    "MTJ RKKY coupling '{}' has empty or mismatched facet arrays",
                    iec.coupling_id
                ),
            });
        }
        fullmag_ir::validate_iec_samples(
            &iec.local_samples,
            iec.spacer.as_ref(),
            iec.facet_areas_m2.len(),
            6,
        )
        .map_err(|why| RunError {
            message: format!("MTJ RKKY coupling '{}' has invalid local samples: {why}", iec.coupling_id),
        })?;
        if !iec.j1_j_per_m2.is_finite() || !iec.j2_j_per_m2.is_finite() {
            return Err(RunError {
                message: format!(
                    "MTJ RKKY coupling '{}' has non-finite J1/J2 constants",
                    iec.coupling_id
                ),
            });
        }
        for (idx, ((m_facet, p_facet), &area)) in iec
            .minus_facet_nodes
            .iter()
            .zip(&iec.plus_facet_nodes)
            .zip(&iec.facet_areas_m2)
            .enumerate()
        {
            if !area.is_finite() || area <= 0.0 {
                return Err(RunError {
                    message: format!(
                        "MTJ RKKY coupling '{}' facet {idx} has invalid area {area}",
                        iec.coupling_id
                    ),
                });
            }
            validate_magnetic_facet_nodes(m_facet, topology, &format!("RKKY '{}' minus", iec.coupling_id))?;
            validate_magnetic_facet_nodes(p_facet, topology, &format!("RKKY '{}' plus", iec.coupling_id))?;
        }
    }
    for eb in &mtj.exchange_bias_interfaces {
        if eb.facet_nodes.is_empty() || eb.facet_nodes.len() != eb.facet_areas_m2.len() {
            return Err(RunError {
                message: format!(
                    "MTJ exchange-bias interface '{}' has empty or mismatched facet arrays",
                    eb.id
                ),
            });
        }
        if !eb.j_eb_j_per_m2.is_finite() || !eb.k_rot_j_per_m2.is_finite() {
            return Err(RunError {
                message: format!(
                    "MTJ exchange-bias interface '{}' has non-finite J_eb/K_rot",
                    eb.id
                ),
            });
        }
        validate_unit_direction_3d(eb.direction_unit, &format!("exchange-bias '{}' direction", eb.id))?;
        for (idx, (facet, &area)) in eb.facet_nodes.iter().zip(&eb.facet_areas_m2).enumerate() {
            if !area.is_finite() || area <= 0.0 {
                return Err(RunError {
                    message: format!(
                        "MTJ exchange-bias '{}' facet {idx} has invalid area {area}",
                        eb.id
                    ),
                });
            }
            validate_magnetic_facet_nodes(facet, topology, &format!("exchange-bias '{}'", eb.id))?;
        }
    }
    for ipma in &mtj.interfacial_anisotropies {
        if ipma.facet_nodes.is_empty() || ipma.facet_nodes.len() != ipma.facet_areas_m2.len() {
            return Err(RunError {
                message: format!(
                    "MTJ iPMA/VCMA interface '{}' has empty or mismatched facet arrays",
                    ipma.id
                ),
            });
        }
        if !ipma.k_s_j_per_m2.is_finite() || !ipma.vcma_xi_j_per_v_m.is_finite() {
            return Err(RunError {
                message: format!(
                    "MTJ iPMA/VCMA interface '{}' has non-finite Ks/VCMA coefficient",
                    ipma.id
                ),
            });
        }
        let dphi = ipma.prescribed_delta_phi_v.unwrap_or(0.0);
        if !dphi.is_finite() {
            return Err(RunError {
                message: format!("MTJ iPMA/VCMA '{}' has non-finite prescribed_delta_phi_v", ipma.id),
            });
        }
        if ipma.vcma_xi_j_per_v_m != 0.0 && dphi != 0.0 {
            let valid_thickness = ipma
                .barrier_thickness_m
                .is_some_and(|t| t.is_finite() && t > 0.0);
            if !valid_thickness {
                return Err(RunError {
                    message: format!(
                        "MTJ VCMA interface '{}' requires positive barrier_thickness_m when delta_phi != 0",
                        ipma.id
                    ),
                });
            }
        }
        validate_unit_direction_3d(ipma.normal_unit, &format!("iPMA/VCMA '{}' normal", ipma.id))?;
        for (idx, (facet, &area)) in ipma.facet_nodes.iter().zip(&ipma.facet_areas_m2).enumerate() {
            if !area.is_finite() || area <= 0.0 {
                return Err(RunError {
                    message: format!(
                        "MTJ iPMA/VCMA '{}' facet {idx} has invalid area {area}",
                        ipma.id
                    ),
                });
            }
            validate_magnetic_facet_nodes(facet, topology, &format!("iPMA/VCMA '{}'", ipma.id))?;
        }
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn validate_modal_mtj_extension_inputs(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    shared_h_eff0_xyz: &[f64],
    config: &ModalMtjEigenExtensionConfig,
) -> Result<(u32, u32, String), RunError> {
    validate_shared_domain_mtj_interfaces(plan, topology)?;
    let expected_xyz = topology.n_nodes * 3;
    if shared_h_eff0_xyz.len() != expected_xyz || shared_h_eff0_xyz.iter().any(|v| !v.is_finite()) {
        return Err(RunError {
            message: format!(
                "MTJ modal extension requires finite shared h_eff0 of length {expected_xyz}"
            ),
        });
    }
    let mtj = plan.mtj_interfaces.as_ref();
    let has_surface_terms = mtj.is_some_and(|m| {
        !m.interlayer_couplings.is_empty()
            || !m.exchange_bias_interfaces.is_empty()
            || !m.interfacial_anisotropies.is_empty()
    }) || !config.stt_facets.is_empty();

    if has_surface_terms {
        if let Some(vol_h) = config.volume_only_h_eff0_xyz.as_ref() {
            if vol_h.len() != expected_xyz || vol_h.iter().any(|v| !v.is_finite()) {
                return Err(RunError {
                    message: format!(
                        "MTJ modal extension volume_only_h_eff0_xyz must have {expected_xyz} finite entries"
                    ),
                });
            }
        } else if !config.h_eff0_excludes_surface {
            return Err(RunError {
                message: "mtj_surface_double_counting_risk: volume_only_h_eff0_xyz or h_eff0_excludes_surface is required when RKKY/EB/iPMA/STT surface facets are active".to_string(),
            });
        }
    }

    let mut has_dl_stt = false;
    let mut has_fl_stt = false;
    for (idx, facet) in config.stt_facets.iter().enumerate() {
        if !facet.area_m2.is_finite()
            || facet.area_m2 <= 0.0
            || !facet.tau_fl_j_per_m2.is_finite()
            || !facet.tau_dl_j_per_m2.is_finite()
            || !facet.dtau_fl_dc0_j_per_m2.is_finite()
            || !facet.dtau_dl_dc0_j_per_m2.is_finite()
        {
            return Err(RunError {
                message: format!("MTJ STT facet {idx} has non-finite or non-positive parameters"),
            });
        }
        validate_unit_direction_3d(
            facet.rl_equilibrium_m0_xyz,
            &format!("MTJ STT facet {idx} rl_equilibrium_m0_xyz"),
        )?;
        if facet.fl_active || facet.fl_receives_torque {
            validate_unit_direction_3d(
                facet.fl_equilibrium_m0_xyz,
                &format!("MTJ STT facet {idx} fl_equilibrium_m0_xyz"),
            )?;
        }
        if facet.fl_active {
            validate_magnetic_facet_nodes(&facet.fl_nodes, topology, &format!("STT[{idx}].fl"))?;
        }
        if facet.rl_active {
            validate_magnetic_facet_nodes(&facet.rl_nodes, topology, &format!("STT[{idx}].rl"))?;
        }
        if facet.tau_dl_j_per_m2 != 0.0 || facet.dtau_dl_dc0_j_per_m2 != 0.0 {
            has_dl_stt = true;
        }
        if facet.tau_fl_j_per_m2 != 0.0 || facet.dtau_fl_dc0_j_per_m2 != 0.0 {
            has_fl_stt = true;
        }
    }

    const FLAG_H_EFF0_EXCLUDES_SURFACE: u32 = 1 << 0;
    const FLAG_INCLUDE_DL_STT: u32 = 1 << 1;
    const FLAG_INCLUDE_FL_STT: u32 = 1 << 2;
    const FLAG_INCLUDE_GILBERT_DAMPING: u32 = 1 << 3;
    const FLAG_NON_HERMITIAN: u32 = 1 << 4;
    const FLAG_REQUIRE_CUDSS_GENERAL: u32 = 1 << 5;
    const FLAG_LUMPED_MASS: u32 = MODAL_MTJ_FLAG_LUMPED_MASS;

    let is_non_hermitian = has_dl_stt || config.include_gilbert_damping;
    let mut mtj_flags = 0_u32;
    if config.h_eff0_excludes_surface {
        mtj_flags |= FLAG_H_EFF0_EXCLUDES_SURFACE;
    }
    if has_dl_stt {
        mtj_flags |= FLAG_INCLUDE_DL_STT;
    }
    if has_fl_stt {
        mtj_flags |= FLAG_INCLUDE_FL_STT;
    }
    if config.include_gilbert_damping {
        mtj_flags |= FLAG_INCLUDE_GILBERT_DAMPING;
    }
    if is_non_hermitian {
        mtj_flags |= FLAG_NON_HERMITIAN;
        if config.require_cudss_general {
            mtj_flags |= FLAG_REQUIRE_CUDSS_GENERAL;
        }
    }
    if config.use_lumped_mass {
        mtj_flags |= FLAG_LUMPED_MASS;
    }
    if mtj.is_some_and(|m| m.interlayer_couplings.iter().any(|iec| !iec.local_samples.is_empty())) {
        mtj_flags |= MODAL_MTJ_FLAG_IEC_QUADRATURE;
    }

    let term_mask = mtj_term_presence_mask(mtj, !config.stt_facets.is_empty());
    let base_mtj_digest = shared_domain_mtj_interfaces_signature(plan)?
        .map(|(_, d)| d)
        .unwrap_or_else(|| "none".to_string());
    let stt_summary: Vec<[f64; 13]> = config
        .stt_facets
        .iter()
        .map(|f| {
            [
                f.area_m2,
                f.tau_fl_j_per_m2,
                f.tau_dl_j_per_m2,
                f.dtau_fl_dc0_j_per_m2,
                f.dtau_dl_dc0_j_per_m2,
                f64::from(u8::from(f.fl_receives_torque)),
                f64::from(u8::from(f.rl_receives_torque)),
                f.fl_equilibrium_m0_xyz[0],
                f.fl_equilibrium_m0_xyz[1],
                f.fl_equilibrium_m0_xyz[2],
                f.rl_equilibrium_m0_xyz[0],
                f.rl_equilibrium_m0_xyz[1],
                f.rl_equilibrium_m0_xyz[2],
            ]
        })
        .collect();
    let digest = shared_domain_content_digest(
        "fullmag_fem_modal_mtj_extension_v1",
        &serde_json::json!({
            "term_mask": term_mask,
            "mtj_flags": mtj_flags,
            "mtj_interfaces_digest": base_mtj_digest,
            "volume_only_h_eff0_xyz": config.volume_only_h_eff0_xyz,
            "stt_summary": stt_summary,
        }),
    )?;
    Ok((term_mask, mtj_flags, digest))
}
#[cfg(test)]
use super::eigen_digest::sha256_text;
use super::eigen_digest::{is_sha256_digest, shared_domain_content_digest};
use super::eigen_equilibrium::max_vector_field_difference_on_magnetic_nodes;
use super::eigen_equilibrium_contract::{
    validate_certified_equilibrium_fields, AcceptedFemEigenEquilibriumHandoff,
    AcceptedFemRelaxStageHandoff, LoadedEquilibriumArtifact,
};
use super::eigen_math::{normalize_vector, vector_norm};
use super::eigen_policy::{
    k0_kittel_periodic_airbox_validation_requested, native_modal_target_frequency_hz,
    open_airbox_k0_modal_requested, resolved_demag_realization,
};
use super::eigen_projection::tangent_bases;
use super::eigen_reduction::validate_shared_domain_tangent_frame_transport;
use super::eigen_reduction::ReductionMap;
use super::eigen_shared_domain_geometry::{
    build_modal_certificate_map_binding, modal_shared_domain_equivalence_classes,
    pa_e4b_airbox_size_m, periodic_domain_pair_stats, shared_domain_modal_outer_boundary,
    OwnedModalEigenCsrMatrix, OwnedModalEigenPoissonAirboxBlockProblem,
};
use super::eigen_types::SharedDomainLinearizationState;
use super::equilibrium_identity::{
    constant_uniaxial_descriptor, equilibrium_material_signature,
};
use crate::native_fem;
use crate::types::RunError;
use fullmag_engine::fem::FemLlgProblem;
use fullmag_engine::fem::MeshTopology;
use fullmag_engine::EffectiveFieldObservables;
use fullmag_engine::Vector3;
use fullmag_engine::MU0;
use fullmag_ir::EquilibriumSourceIR;
use fullmag_ir::FemEigenPlanIR;
use nalgebra::DMatrix;
use num_complex::Complex64;

pub(super) fn shared_domain_artifact_material_identity(
    material: &fullmag_ir::MaterialIR,
    source: Option<&serde_json::Value>,
) -> Result<(String, String, bool), RunError> {
    let canonical = material.uniaxial_anisotropy.is_some();
    if source.is_some_and(|source| {
        source["schema_version"].as_str()
            != Some(if canonical {
                "equilibrium_artifact.v8"
            } else {
                "equilibrium_artifact.v7"
            })
    }) {
        return Err(RunError { message: "equilibrium_material_identity_version_mismatch: Ku requires v8; legacy material requires v7".to_string() });
    }
    let raw = shared_domain_content_digest("material_signature", material)?;
    let physical = if canonical {
        equilibrium_material_signature(material)?
    } else {
        raw.clone()
    };
    if source.is_some_and(|source| source["material_signature"].as_str() != Some(physical.as_str()))
    {
        return Err(RunError {
            message: "equilibrium_material_hash_mismatch".to_string(),
        });
    }
    Ok((physical, raw, canonical))
}

pub(super) fn reduced_shared_domain_tangent_mass(
    topology: &MeshTopology,
    full_mass: &DMatrix<f64>,
) -> Result<(DMatrix<f64>, Vec<usize>, Vec<u32>, usize), RunError> {
    let active_nodes = topology
        .magnetic_node_volumes
        .iter()
        .enumerate()
        .filter_map(|(node, volume)| (*volume > 0.0).then_some(node))
        .collect::<Vec<_>>();
    let active_count = active_nodes.len();
    if full_mass.nrows() != 2usize.saturating_mul(active_count)
        || full_mass.ncols() != full_mass.nrows()
    {
        return Err(RunError {
            message: "shared-domain modal full tangent mass dimensions do not match active nodes"
                .to_string(),
        });
    }
    let (_, _, magnetic_classes, magnetic_class_count) =
        modal_shared_domain_equivalence_classes(topology)?;
    let magnetic_class_count = usize::try_from(magnetic_class_count).map_err(|_| RunError {
        message: "shared-domain magnetic equivalence class count exceeds host dimensions"
            .to_string(),
    })?;
    let mut active_classes = Vec::with_capacity(active_count);
    for node in &active_nodes {
        let class = *magnetic_classes.get(*node).ok_or_else(|| RunError {
            message: "shared-domain magnetic class map is shorter than the mesh".to_string(),
        })?;
        if class == u32::MAX || class as usize >= magnetic_class_count {
            return Err(RunError {
                message: "shared-domain active node has no valid magnetic equivalence class"
                    .to_string(),
            });
        }
        active_classes.push(class as usize);
    }
    let reduced_dimension = 2usize
        .checked_mul(magnetic_class_count)
        .ok_or_else(|| RunError {
            message: "shared-domain reduced tangent mass dimensions overflow".to_string(),
        })?;
    let mut reduced_mass = DMatrix::<f64>::zeros(reduced_dimension, reduced_dimension);
    for row_component in 0..2usize {
        for column_component in 0..2usize {
            for (row_position, row_class) in active_classes.iter().copied().enumerate() {
                for (column_position, column_class) in active_classes.iter().copied().enumerate() {
                    reduced_mass[(
                        row_component * magnetic_class_count + row_class,
                        column_component * magnetic_class_count + column_class,
                    )] += full_mass[(
                        row_component * active_count + row_position,
                        column_component * active_count + column_position,
                    )];
                }
            }
        }
    }
    Ok((
        reduced_mass,
        active_nodes,
        magnetic_classes,
        magnetic_class_count,
    ))
}

/// Validation-only dense-reference oracle. Production shared-domain handoff
/// must never construct or transport runner-owned A_qq.
#[cfg(test)]
pub(super) fn validation_oracle_full_interleaved_modal_a_qq_csr(
    block_matrix: &DMatrix<f64>,
    active_nodes: &[usize],
    full_node_count: usize,
    energy_scale: f64,
) -> Result<(Vec<u32>, Vec<u32>, Vec<f64>), RunError> {
    let active_count = active_nodes.len();
    let block_dimension = active_count.checked_mul(2).ok_or_else(|| RunError {
        message: "shared-domain modal A_qq dimension overflow".to_string(),
    })?;
    if block_matrix.nrows() != block_dimension || block_matrix.ncols() != block_dimension {
        return Err(RunError {
            message: "shared-domain modal A_qq source has an unexpected dimension".to_string(),
        });
    }
    let full_dimension = full_node_count.checked_mul(2).ok_or_else(|| RunError {
        message: "shared-domain modal full A_qq dimension overflow".to_string(),
    })?;
    let mut active_position = vec![None; full_node_count];
    for (position, node) in active_nodes.iter().copied().enumerate() {
        if node >= full_node_count {
            return Err(RunError {
                message: "shared-domain modal active node is outside the mesh".to_string(),
            });
        }
        active_position[node] = Some(position);
    }
    let mut row_offsets = Vec::with_capacity(full_dimension + 1);
    let mut columns = Vec::new();
    let mut values = Vec::new();
    row_offsets.push(0);
    for node in 0..full_node_count {
        for component in 0..2 {
            if let Some(row_position) = active_position[node] {
                let row_block = component * active_count + row_position;
                for column_node in active_nodes.iter().copied() {
                    let Some(column_position) = active_position[column_node] else {
                        continue;
                    };
                    for column_component in 0..2 {
                        let column_block = column_component * active_count + column_position;
                        let value = block_matrix[(row_block, column_block)] * energy_scale;
                        if !value.is_finite() {
                            return Err(RunError {
                                message: "shared-domain modal A_qq contains a non-finite value"
                                    .to_string(),
                            });
                        }
                        if value != 0.0 {
                            columns.push((2 * column_node + column_component) as u32);
                            values.push(value);
                        }
                    }
                }
            }
            if values.len() > u32::MAX as usize {
                return Err(RunError {
                    message: "shared-domain modal A_qq CSR exceeds u32 index range".to_string(),
                });
            }
            row_offsets.push(values.len() as u32);
        }
    }
    Ok((row_offsets, columns, values))
}

pub(super) fn max_vector_field_difference(left: &[Vector3], right: &[Vector3]) -> Option<f64> {
    if left.is_empty()
        || left.len() != right.len()
        || left
            .iter()
            .chain(right.iter())
            .flatten()
            .any(|value| !value.is_finite())
    {
        return None;
    }
    Some(
        left.iter()
            .zip(right)
            .map(|(left, right)| {
                (0..3)
                    .map(|axis| (left[axis] - right[axis]).abs())
                    .fold(0.0, f64::max)
            })
            .fold(0.0, f64::max),
    )
}

fn max_scalar_field_difference(left: &[f64], right: &[f64]) -> Option<f64> {
    if left.is_empty()
        || left.len() != right.len()
        || left
            .iter()
            .chain(right.iter())
            .any(|value| !value.is_finite())
    {
        return None;
    }
    Some(
        left.iter()
            .zip(right)
            .map(|(left, right)| (left - right).abs())
            .fold(0.0, f64::max),
    )
}

pub(super) fn extend_equilibrium_m0_to_air_nodes(
    topology: &MeshTopology,
    equilibrium: &[Vector3],
) -> Vec<Vector3> {
    equilibrium
        .iter()
        .zip(topology.magnetic_node_volumes.iter())
        .map(|(m, magnetic_volume)| {
            if *magnetic_volume > 0.0 {
                *m
            } else {
                [0.0, 0.0, 1.0]
            }
        })
        .collect()
}

/// Hash the fields that are actually persisted, independently of replay roundoff.
fn shared_domain_static_demag_signature(
    realization: Option<&str>,
    recomputed_h_demag0: &[Vector3],
    recomputed_phi0: &[f64],
    stored_fields: Option<(&[Vector3], &[f64])>,
) -> Result<String, RunError> {
    let (h_demag0, phi0) = stored_fields.unwrap_or((recomputed_h_demag0, recomputed_phi0));
    if h_demag0.is_empty()
        || h_demag0.len() != phi0.len()
        || h_demag0.iter().flatten().any(|value| !value.is_finite())
        || phi0.iter().any(|value| !value.is_finite())
    {
        return Err(RunError {
            message: "equilibrium_static_demag_preimage_invalid".to_string(),
        });
    }
    shared_domain_content_digest(
        "static_demag_signature",
        &serde_json::json!({
            "realization": realization,
            "h_demag0_a_per_m": h_demag0,
            "phi0_a": phi0,
        }),
    )
}

pub(super) fn build_shared_domain_linearization_state(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    problem: &FemLlgProblem,
    source_artifact: Option<&LoadedEquilibriumArtifact>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    equilibrium: &[Vector3],
    observables: &EffectiveFieldObservables,
) -> Result<SharedDomainLinearizationState, RunError> {
    validate_shared_domain_modal_scope(plan, topology, equilibrium, observables)?;
    let recomputed_phi0 = problem
        .demag_potential_from_vectors(equilibrium)
        .map_err(|error| RunError {
            message: format!(
                "shared-domain modal equilibrium potential materialization failed: {error}"
            ),
        })?;
    let phi0 = if let Some(handoff) = source_relax_handoff {
        validate_certified_equilibrium_fields(&handoff.certified_fields, topology.n_nodes)?;
        // The Rust reference problem does not carry the native k=0 periodic
        // Poisson reduction. Its potential is therefore not an independent
        // recomputation of the same boundary-value problem. For the production
        // shared-domain lane consume the digest-bound native phi0; non-periodic
        // lanes may still compare the reference potential directly.
        // `open_airbox_k0` also consumes the digest-bound native phi0: the relax
        // stage may have solved the Robin Poisson problem on another device.
        if plan.mesh.periodic_node_pairs.is_empty() && !open_airbox_k0_modal_requested(plan) {
            let difference = max_scalar_field_difference(
                &handoff.certified_fields.phi_a,
                &recomputed_phi0,
            )
            .ok_or_else(|| RunError {
                message: "relax_stage_handoff_phi0_recompute_mismatch: accepted and recomputed potential shapes differ"
                    .to_string(),
            })?;
            if !difference.is_finite() || difference > 1.0e-10 {
                return Err(RunError {
                    message: format!(
                        "relax_stage_handoff_phi0_recompute_mismatch: accepted/recomputed maximum difference {difference:.3e} exceeds 1.000e-10 A"
                    ),
                });
            }
        }
        handoff.certified_fields.phi_a.clone()
    } else {
        recomputed_phi0
    };
    if phi0.len() != topology.n_nodes || phi0.iter().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: format!(
                "shared-domain modal equilibrium potential is incomplete or non-finite (expected {} values, got {})",
                topology.n_nodes,
                phi0.len()
            ),
        });
    }

    let mesh_signature = plan.mesh.topology_fingerprint_v6();
    let (material_signature, material_provenance_signature, canonical_material) =
        shared_domain_artifact_material_identity(
            &plan.material,
            source_artifact.map(|source| &source.value),
        )?;
    let equilibrium_schema = if canonical_material {
        "equilibrium_artifact.v8"
    } else {
        "equilibrium_artifact.v7"
    };
    let linearization_schema = if canonical_material {
        "LinearizationState.v7"
    } else {
        "LinearizationState.v6"
    };
    let mtj_signature = shared_domain_mtj_interfaces_signature(plan)?;
    let mut physics_payload = serde_json::json!({
        "enable_exchange": plan.enable_exchange,
        "enable_demag": plan.enable_demag,
        "external_field_a_per_m": plan.external_field,
        "gyromagnetic_ratio": plan.gyromagnetic_ratio,
        "damping": plan.material.damping,
        "operator": plan.operator,
        "demag_realization": resolved_demag_realization(plan)
            .map(|value| value.provenance_name()),
    });
    if let Some((mtj_term_mask, ref mtj_interfaces_digest)) = mtj_signature {
        if let Some(object) = physics_payload.as_object_mut() {
            object.insert(
                "mtj_term_presence_mask".to_string(),
                serde_json::json!(mtj_term_mask),
            );
            object.insert(
                "mtj_interfaces_signature".to_string(),
                serde_json::json!(mtj_interfaces_digest),
            );
        }
    }
    let physics_signature = shared_domain_content_digest("physics_signature", &physics_payload)?;
    let boundary_signature = shared_domain_content_digest(
        "boundary_signature",
        &serde_json::json!({
            "spin_wave_bc": plan.spin_wave_bc,
            "air_box_config": plan.air_box_config,
            "periodic_node_pairs": plan.mesh.periodic_node_pairs,
            "periodic_boundary_pairs": plan.mesh.periodic_boundary_pairs,
        }),
    )?;
    let static_demag_signature = shared_domain_static_demag_signature(
        resolved_demag_realization(plan).map(|value| value.provenance_name()),
        &observables.demag_field,
        &phi0,
        source_artifact.map(|source| (source.h_demag0.as_slice(), source.phi0.as_slice())),
    )?;

    if let Some(source_artifact) = source_artifact {
        let compare = |label: &str, difference: Option<f64>, tolerance: f64| {
            let Some(difference) = difference else {
                return Err(RunError {
                    message: format!(
                        "equilibrium_{label}_comparison_failed: stored/recomputed field is incomplete or non-finite"
                    ),
                });
            };
            if !difference.is_finite() || difference > tolerance {
                return Err(RunError {
                    message: format!(
                        "equilibrium_{label}_comparison_failed: stored/recomputed maximum difference {difference:.3e} exceeds {tolerance:.3e}"
                    ),
                });
            }
            Ok(())
        };
        compare(
            "m0",
            max_vector_field_difference(&source_artifact.m0, equilibrium),
            1.0e-12,
        )?;
        compare(
            "h_eff0",
            max_vector_field_difference_on_magnetic_nodes(
                &source_artifact.h_eff0,
                &observables.effective_field,
                &topology.magnetic_node_volumes,
            ),
            1.0e-8,
        )?;
        compare(
            "h_demag0",
            max_vector_field_difference(&source_artifact.h_demag0, &observables.demag_field),
            1.0e-8,
        )?;
        compare(
            "phi0",
            max_scalar_field_difference(&source_artifact.phi0, &phi0),
            1.0e-10,
        )?;
        for (label, expected, actual) in [
            (
                "mesh_hash",
                &mesh_signature,
                &source_artifact.mesh_signature,
            ),
            (
                "material_hash",
                &material_signature,
                &source_artifact.material_signature,
            ),
            (
                "physics_hash",
                &physics_signature,
                &source_artifact.physics_signature,
            ),
            (
                "boundary_hash",
                &boundary_signature,
                &source_artifact.boundary_signature,
            ),
            (
                "static_demag_hash",
                &static_demag_signature,
                &source_artifact.static_demag_signature,
            ),
        ] {
            if expected != actual {
                return Err(RunError {
                    message: format!(
                        "equilibrium_{label}_mismatch: stored '{}' does not match recomputed '{}'",
                        actual, expected
                    ),
                });
            }
        }
    }

    let periodic_certificate = modal_mesh_certificate_v6(plan)
        .map_err(|errors| RunError {
            message: format!(
                "shared-domain modal equilibrium requires periodic_mesh_certificate.v6: {}",
                errors.join("; ")
            ),
        })?;
    if periodic_certificate.schema_version != "periodic_mesh_certificate.v6"
        || periodic_certificate.certificate_status != "accepted"
    {
        return Err(RunError {
            message:
                "shared-domain modal equilibrium requires an accepted periodic_mesh_certificate.v6"
                    .to_string(),
        });
    }
    let (scalar_classes, scalar_class_count, magnetic_classes, magnetic_class_count) =
        modal_shared_domain_equivalence_classes(topology)?;
    let (periodic_certificate_map_binding, periodic_certificate_map_binding_digest) =
        build_modal_certificate_map_binding(
            plan,
            topology,
            &periodic_certificate,
            &scalar_classes,
            scalar_class_count,
            &magnetic_classes,
            magnetic_class_count,
        )?;
    let periodic_certificate_payload =
        serde_json::to_value(&periodic_certificate).map_err(|error| RunError {
            message: format!(
                "failed to serialize periodic_mesh_certificate.v6 for equilibrium handoff: {error}"
            ),
        })?;
    let periodic_certificate_content_sha256 =
        shared_domain_content_digest("periodic_mesh_certificate", &periodic_certificate_payload)?;
    let periodic_certificate_id = format!(
        "periodic_mesh_certificate.v6:{}",
        periodic_certificate_content_sha256
            .strip_prefix("sha256:")
            .unwrap_or(&periodic_certificate_content_sha256)
    );
    let periodic_certificate_json = serde_json::json!({
        "schema_version": "periodic_mesh_certificate.v6",
        "certificate_id": periodic_certificate_id,
        "content_sha256": periodic_certificate_content_sha256,
        "certificate": periodic_certificate_payload,
        "modal_equivalence_map_binding": periodic_certificate_map_binding,
    });
    let periodic_mesh_certificate_digest =
        shared_domain_content_digest("periodic_mesh_certificate_v6", &periodic_certificate_json)?;
    let periodic_mesh_certificate_digest = if let Some(source_artifact) = source_artifact {
        let source_certificate = source_artifact
            .periodic_mesh_certificate
            .as_object()
            .ok_or_else(|| RunError {
                message: "equilibrium_periodic_certificate_missing_or_stale: certificate is not an object"
                    .to_string(),
            })?;
        for name in ["certificate_id", "content_sha256"] {
            if source_certificate.get(name) != periodic_certificate_json.get(name) {
                return Err(RunError {
                    message: format!(
                        "equilibrium_periodic_certificate_missing_or_stale: stored certificate '{}' does not match the current mesh certificate",
                        name
                    ),
                });
            }
        }
        if source_certificate.get("modal_equivalence_map_binding")
            != periodic_certificate_json.get("modal_equivalence_map_binding")
        {
            return Err(RunError {
                message:
                    "equilibrium_periodic_certificate_missing_or_stale: modal equivalence map binding does not match the current certificate"
                        .to_string(),
            });
        }
        source_certificate
            .get("content_sha256")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| RunError {
                message: "equilibrium_periodic_certificate_missing_or_stale: stored certificate hash is missing"
                    .to_string(),
            })?
            .to_string()
    } else {
        periodic_mesh_certificate_digest
    };

    let max_m0_norm_error = equilibrium
        .iter()
        .zip(topology.magnetic_node_volumes.iter())
        .filter(|(_, volume)| **volume > 0.0)
        .map(|(m, _)| (vector_norm(*m) - 1.0).abs())
        .fold(0.0, f64::max);
    let max_m0_cross_h_eff0_relative =
        observables.max_torque_Apm / observables.max_effective_field_amplitude.max(1.0);
    if !max_m0_norm_error.is_finite()
        || !max_m0_cross_h_eff0_relative.is_finite()
        || max_m0_norm_error > 1.0e-8
    {
        return Err(RunError {
            message: format!(
                "shared-domain modal equilibrium failed representation-integrity validation (m0_norm={max_m0_norm_error:.3e}, torque={max_m0_cross_h_eff0_relative:.3e})"
            ),
        });
    }

    let (
        equilibrium_artifact,
        equilibrium_artifact_digest,
        artifact_h_eff0,
        artifact_h_demag0,
        artifact_phi0,
        artifact_phi0_requirement,
        artifact_field_source,
    ) = if let Some(source_artifact) = source_artifact {
        (
            source_artifact.value.clone(),
            source_artifact.content_sha256.clone(),
            serde_json::json!(source_artifact.h_eff0),
            serde_json::json!(source_artifact.h_demag0),
            serde_json::json!(source_artifact.phi0),
            serde_json::json!(source_artifact.phi0_requirement),
            "stored_verified",
        )
    } else {
        let source_relax_handoff = source_relax_handoff.ok_or_else(|| {
            RunError {
                message: "equilibrium_artifact_v7_uncertified: accepted relaxation completion evidence is required"
                    .to_string(),
            }
        })?;
        let mut acceptance_certificate = source_relax_handoff.acceptance_json();
        acceptance_certificate
            .as_object_mut()
            .expect("accepted equilibrium criterion serializes as an object")
            .insert(
                "completion_sha256".to_string(),
                serde_json::json!(source_relax_handoff.completion_sha256),
            );
        let mut artifact = serde_json::json!({
            "schema_version": equilibrium_schema,
            "accepted_for_linearization": true,
            "acceptance_certificate": acceptance_certificate,
            "completion_sha256": source_relax_handoff.completion_sha256,
            "external_field_a_per_m": plan.external_field,
            "m0": equilibrium,
            "h_eff0_a_per_m": observables.effective_field,
            "h_demag0_a_per_m": observables.demag_field,
            "phi0_requirement": "required_for_restart_or_provenance",
            "phi0_a": phi0,
            "mesh_signature": mesh_signature,
            "material_signature": material_signature,
            "physics_signature": physics_signature,
            "boundary_signature": boundary_signature,
            "static_demag_signature": static_demag_signature,
            "observables": {
                "max_torque_Apm": observables.max_torque_Apm,
                "max_torque_T": observables.max_torque_Apm * MU0,
                "max_torque_relative": max_m0_cross_h_eff0_relative,
            },
            "representation_integrity": {
                "m0_norm_tolerance": 1.0e-8,
            },
            "max_m0_norm_error": max_m0_norm_error,
            "max_m0_cross_h_eff0_relative": max_m0_cross_h_eff0_relative,
            "producer_run_id": source_relax_handoff.source_run_id,
            "demag_model": resolved_demag_realization(plan)
                .map(|value| value.model_name())
                .unwrap_or("none"),
            "periodic_mesh_certificate": periodic_certificate_json,
        });
        if canonical_material {
            artifact["material_identity_kind"] =
                serde_json::json!("canonical_equilibrium_material.v2");
            artifact["material_provenance_signature"] =
                serde_json::json!(material_provenance_signature);
            artifact["material_provenance_scope"] = serde_json::json!("materialization_plan");
        }
        let digest = shared_domain_content_digest(equilibrium_schema, &artifact)?;
        if let Some(object) = artifact.as_object_mut() {
            object.insert("content_sha256".to_string(), serde_json::json!(digest));
            object.insert(
                "equilibrium_id".to_string(),
                serde_json::json!(format!(
                    "{}:{}",
                    equilibrium_schema,
                    digest.strip_prefix("sha256:").unwrap_or(&digest)
                )),
            );
        }
        (
            artifact,
            digest,
            serde_json::json!(observables.effective_field),
            serde_json::json!(observables.demag_field),
            serde_json::json!(phi0),
            serde_json::json!("required_for_restart_or_provenance"),
            "certified_native_relax_handoff",
        )
    };

    let required_artifact_string = |name: &str| -> Result<String, RunError> {
        equilibrium_artifact
            .get(name)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| RunError {
                message: format!(
                    "accepted equilibrium artifact is missing required identity field '{name}'"
                ),
            })
    };
    let equilibrium_id = source_artifact
        .map(|artifact| artifact.equilibrium_id.clone())
        .unwrap_or(required_artifact_string("equilibrium_id")?);
    let producer_run_id = source_artifact
        .map(|artifact| artifact.producer_run_id.clone())
        .unwrap_or(required_artifact_string("producer_run_id")?);
    let equilibrium_content_sha256 = required_artifact_string("content_sha256")?;
    let demag_model = source_artifact
        .map(|artifact| artifact.demag_model.clone())
        .or_else(|| {
            equilibrium_artifact
                .get("demag_model")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            resolved_demag_realization(plan)
                .map(|value| value.model_name().to_string())
                .unwrap_or_else(|| "none".to_string())
        });
    let m0_norm_tolerance = source_artifact
        .map(|artifact| artifact.m0_norm_tolerance)
        .unwrap_or(1.0e-8);
    let (acceptance_certificate, acceptance_certificate_sha256) = if let Some(artifact) =
        source_artifact
    {
        (
            artifact.acceptance_certificate.clone(),
            artifact.completion_sha256.clone(),
        )
    } else {
        let handoff = source_relax_handoff.ok_or_else(|| RunError {
                message: "equilibrium_artifact_v7_uncertified: accepted relaxation completion evidence is required"
                    .to_string(),
            })?;
        (
            handoff.acceptance.clone(),
            handoff.completion_sha256.clone(),
        )
    };
    if !is_sha256_digest(&acceptance_certificate_sha256) {
        return Err(RunError {
            message: "equilibrium_acceptance_certificate_digest_invalid".to_string(),
        });
    }

    let operator_m0 = extend_equilibrium_m0_to_air_nodes(topology, equilibrium);
    let mut linearization_state = serde_json::json!({
        "schema_version": linearization_schema,
        "source_equilibrium_artifact": equilibrium_artifact_digest,
        "source_equilibrium_id": equilibrium_id,
        "operator_dictionary": "FrequencyOperatorDictionary.v1",
        "accepted_for_frequency_operator": true,
        "external_field_a_per_m": plan.external_field,
        "m0": operator_m0,
        "m0_air_extension_policy": "fixed_unit_z_on_nonmagnetic_nodes_v1",
        "h_eff0_a_per_m": artifact_h_eff0,
        "h_demag0_a_per_m": artifact_h_demag0,
        "phi0_requirement": artifact_phi0_requirement,
        "phi0_a": artifact_phi0,
        "mesh_signature": mesh_signature,
        "material_signature": material_signature,
        "physics_signature": physics_signature,
        "boundary_signature": boundary_signature,
        "static_demag_signature": static_demag_signature,
        "periodic_mesh_certificate": periodic_mesh_certificate_digest,
        "periodic_modal_equivalence_map_binding": {
            "schema_version": "periodic_modal_equivalence_map_binding.v1",
            "content_sha256": periodic_certificate_map_binding_digest,
            "binding": periodic_certificate_json
                .get("modal_equivalence_map_binding")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({})),
        },
        "static_field_provenance": {
            "field_source": artifact_field_source,
            "comparison": if source_artifact.is_some() {
                "stored_vs_recomputed_passed"
            } else {
                "recomputed_from_equilibrium"
            },
        },
        "tangent_frame_policy": "orthonormal_right_handed_m0_v1",
        "equilibrium_acceptance_certificate": acceptance_certificate.clone(),
        "equilibrium_acceptance_certificate_sha256": acceptance_certificate_sha256.clone(),
        "acceptance": {
            "max_m0_norm_error": max_m0_norm_error,
            "max_m0_cross_h_eff0_relative": max_m0_cross_h_eff0_relative,
            "m0_norm_tolerance": m0_norm_tolerance,
        },
        "producer_run_id": producer_run_id,
        "demag_model": demag_model,
    });
    if canonical_material {
        linearization_state["material_identity_kind"] =
            serde_json::json!("canonical_equilibrium_material.v2");
        linearization_state["material_provenance_signature"] =
            serde_json::json!(material_provenance_signature);
        linearization_state["material_provenance_scope"] =
            serde_json::json!("materialization_plan");
    }
    let linearization_state_digest =
        shared_domain_content_digest(linearization_schema, &linearization_state)?;
    if let Some(object) = linearization_state.as_object_mut() {
        object.insert(
            "content_sha256".to_string(),
            serde_json::json!(linearization_state_digest),
        );
        object.insert(
            "linearization_state_id".to_string(),
            serde_json::json!(format!(
                "{}:{}",
                linearization_schema,
                linearization_state_digest
                    .strip_prefix("sha256:")
                    .unwrap_or(&linearization_state_digest)
            )),
        );
    }

    let (linearization_m0, linearization_h_eff0, linearization_h_demag0) = source_artifact
        .map(|artifact| {
            (
                extend_equilibrium_m0_to_air_nodes(topology, &artifact.m0),
                artifact.h_eff0.clone(),
                artifact.h_demag0.clone(),
            )
        })
        .unwrap_or_else(|| {
            (
                operator_m0,
                observables.effective_field.clone(),
                observables.demag_field.clone(),
            )
        });

    Ok(SharedDomainLinearizationState {
        equilibrium_artifact,
        linearization_state,
        equilibrium_m0: linearization_m0,
        h_eff0: linearization_h_eff0,
        h_demag0: linearization_h_demag0,
        phi0,
        equilibrium_id,
        mesh_snapshot_id: mesh_signature,
        material_snapshot_id: material_signature,
        physics_snapshot_id: physics_signature,
        boundary_snapshot_id: boundary_signature,
        producer_run_id,
        equilibrium_content_sha256,
        demag_model,
        m0_norm_tolerance,
        acceptance_certificate,
        acceptance_certificate_sha256,
        equilibrium_artifact_digest,
        linearization_state_digest,
        periodic_mesh_certificate_digest,
        periodic_mesh_certificate_map_binding_digest: periodic_certificate_map_binding_digest,
    })
}

pub(super) fn build_native_shared_domain_modal_problem<'a>(
    plan: &'a FemEigenPlanIR,
    topology: &MeshTopology,
    equilibrium: &[Vector3],
    observables: &EffectiveFieldObservables,
    linearization_state: Option<&SharedDomainLinearizationState>,
    bias_field_sample_index: usize,
) -> Result<native_fem::NativeModalEigenSharedDomainProblem<'a>, RunError> {
    if !plan.enable_demag || !plan.operator.kind.is_fem_full_tangent() {
        return Err(RunError {
            message: "shared-domain modal payload requires full2x2 dynamic demag".to_string(),
        });
    }
    validate_shared_domain_modal_scope(plan, topology, equilibrium, observables)?;
    let has_magnetic_region = topology
        .magnetic_element_mask
        .iter()
        .any(|&is_magnetic| is_magnetic);
    let has_airbox_region = topology
        .magnetic_element_mask
        .iter()
        .any(|&is_magnetic| !is_magnetic);
    if topology.magnetic_element_mask.len() != topology.n_elements
        || !has_magnetic_region
        || !has_airbox_region
    {
        return Err(RunError {
            message: "k0_poisson_airbox_requires_explicit_region_markers: shared-domain K0 requires distinct magnetic and airbox element markers".to_string(),
        });
    }
    let config = plan.air_box_config.as_ref().ok_or_else(|| RunError {
        message: "shared-domain modal production scope requires air_box_config".to_string(),
    })?;
    let pair_stats = periodic_domain_pair_stats(&plan.mesh)?;
    let open_airbox = open_airbox_k0_modal_requested(plan);
    if open_airbox
        && (pair_stats.magnetic_pair_count != 0 || pair_stats.airbox_pair_count != 0)
    {
        return Err(RunError {
            message: "open_airbox_k0 shared-domain modal scope rejects periodic pairs".to_string(),
        });
    }
    if !open_airbox && (pair_stats.magnetic_pair_count == 0 || pair_stats.airbox_pair_count == 0) {
        return Err(RunError {
            message:
                "shared-domain modal production scope requires magnetic and airbox periodic pairs"
                    .to_string(),
        });
    }
    let (boundary_kind, robin_beta) = shared_domain_modal_outer_boundary(plan)?;
    let (scalar_classes, scalar_count, magnetic_classes, magnetic_count) =
        modal_shared_domain_equivalence_classes(topology)?;
    let mesh_certificate = modal_mesh_certificate_v6(plan)
        .map_err(|errors| RunError {
            message: format!(
                "shared-domain modal production requires an accepted periodic_mesh_certificate.v6: {}",
                errors.join("; ")
            ),
        })?;
    if mesh_certificate.schema_version != "periodic_mesh_certificate.v6"
        || mesh_certificate.certificate_status != "accepted"
    {
        return Err(RunError {
            message:
                "shared-domain modal production requires an accepted periodic_mesh_certificate.v6"
                    .to_string(),
        });
    }
    let (_map_binding, map_binding_digest) = build_modal_certificate_map_binding(
        plan,
        topology,
        &mesh_certificate,
        &scalar_classes,
        scalar_count,
        &magnetic_classes,
        magnetic_count,
    )?;
    let linearization_state = linearization_state.ok_or_else(|| RunError {
        message: "shared-domain modal descriptor requires an accepted linearization state"
            .to_string(),
    })?;
    if linearization_state.periodic_mesh_certificate_map_binding_digest != map_binding_digest {
        return Err(RunError {
            message: "shared-domain modal periodic certificate map binding is stale or mismatched"
                .to_string(),
        });
    }
    validate_shared_domain_tangent_frame_transport(
        plan,
        topology,
        &linearization_state.equilibrium_m0,
    )?;
    let mesh_certificate_digest = linearization_state.periodic_mesh_certificate_digest.clone();
    let ms_values = plan.material.ms_field.clone().unwrap_or_default();
    if !ms_values.is_empty() && ms_values.len() != topology.n_nodes {
        return Err(RunError {
            message: "shared-domain modal nodal Ms field does not match the mesh".to_string(),
        });
    }
    let pack_full_field = |field: &[Vector3], label: &str| -> Result<Vec<f64>, RunError> {
        if field.len() != topology.n_nodes {
            return Err(RunError {
                message: format!(
                    "shared-domain native {label} field length {} does not match mesh node count {}",
                    field.len(),
                    topology.n_nodes
                ),
            });
        }
        Ok(field.iter().flatten().copied().collect())
    };
    let linearization_m0_xyz = pack_full_field(&linearization_state.equilibrium_m0, "m0")?;
    let linearization_h_eff0_xyz = pack_full_field(&linearization_state.h_eff0, "h_eff0")?;
    let linearization_h_demag0_xyz = pack_full_field(&linearization_state.h_demag0, "h_demag0")?;
    let external_field_h_ext0_xyz = pack_full_field(&observables.external_field, "h_ext0")?;
    if linearization_state.phi0.len() != topology.n_nodes {
        return Err(RunError {
            message: format!(
                "shared-domain native phi0 length {} does not match mesh node count {}",
                linearization_state.phi0.len(),
                topology.n_nodes
            ),
        });
    }
    let tangent_frame_xyz = tangent_bases(&linearization_state.equilibrium_m0)
        .into_iter()
        .flat_map(|(e1, e2)| e1.into_iter().chain(e2))
        .collect::<Vec<_>>();
    let include_damping = matches!(plan.damping_policy, fullmag_ir::EigenDampingPolicyIR::Include);
    let alpha_per_node = if !include_damping {
        vec![0.0; topology.n_nodes]
    } else {
        match plan.material.alpha_field.as_ref() {
            Some(alpha) if alpha.len() == topology.n_nodes => alpha.clone(),
            Some(alpha) => {
                return Err(RunError {
                    message: format!(
                        "shared-domain native alpha field length {} does not match mesh node count {}",
                        alpha.len(),
                        topology.n_nodes
                    ),
                });
            }
            None => vec![plan.material.damping; topology.n_nodes],
        }
    };
    let has_active_damping = include_damping
        && alpha_per_node
            .iter()
            .zip(topology.magnetic_node_volumes.iter())
            .any(|(&alpha, &vol)| vol > 0.0 && alpha > 0.0);
    let demag_model = resolved_demag_realization(plan)
        .filter(|realization| realization.is_poisson())
        .ok_or_else(|| RunError {
            message: "shared-domain modal descriptor requires a real Poisson-airbox demag provider"
                .to_string(),
        })?
        .model_name()
        .to_string();
    let a_field_values = plan.material.a_field.clone().unwrap_or_default();
    if !a_field_values.is_empty() && a_field_values.len() != topology.n_nodes {
        return Err(RunError {
            message: "shared-domain modal nodal A_ex field does not match the mesh".to_string(),
        });
    }
    let exchange_term_digest = plan
        .enable_exchange
        .then(|| {
            shared_domain_content_digest(
                "linearization_exchange_term",
                &(
                    plan.material.exchange_stiffness,
                    plan.material.saturation_magnetisation,
                    a_field_values.as_slice(),
                    ms_values.as_slice(),
                ),
            )
        })
        .transpose()?;
    let field_term_digest = Some(shared_domain_content_digest(
        "linearization_field_term",
        &external_field_h_ext0_xyz,
    )?);

    // C-2: Full uniaxial + cubic anisotropy (uniform + nodal), DMI (bulk + interfacial,
    // uniform + nodal), surface anisotropy Ks, spatial A_ex(r), and R-3/C-1 boundary flags.
    let uniform_ku1 = plan.material.uniaxial_anisotropy.unwrap_or(0.0);
    let uniform_ku2 = plan.material.uniaxial_anisotropy_k2.unwrap_or(0.0);
    let ku1_per_node = plan.material.ku_field.clone().unwrap_or_default();
    let ku2_per_node = plan.material.ku2_field.clone().unwrap_or_default();
    let uniform_uniaxial_axis =
        normalize_vector(plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]));
    let uniform_kc1 = plan.material.cubic_anisotropy_kc1.unwrap_or(0.0);
    let uniform_kc2 = plan.material.cubic_anisotropy_kc2.unwrap_or(0.0);
    let uniform_kc3 = plan.material.cubic_anisotropy_kc3.unwrap_or(0.0);
    let kc1_per_node = plan.material.kc1_field.clone().unwrap_or_default();
    let kc2_per_node = plan.material.kc2_field.clone().unwrap_or_default();
    let kc3_per_node = plan.material.kc3_field.clone().unwrap_or_default();
    let cubic_axis1 =
        normalize_vector(plan.material.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0]));
    let cubic_axis2 =
        normalize_vector(plan.material.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]));
    let has_any_anisotropy = uniform_ku1 != 0.0
        || uniform_ku2 != 0.0
        || uniform_kc1 != 0.0
        || uniform_kc2 != 0.0
        || uniform_kc3 != 0.0
        || ku1_per_node.iter().any(|&v| v != 0.0)
        || ku2_per_node.iter().any(|&v| v != 0.0)
        || kc1_per_node.iter().any(|&v| v != 0.0)
        || kc2_per_node.iter().any(|&v| v != 0.0)
        || kc3_per_node.iter().any(|&v| v != 0.0);

    // Populate legacy v19 uniform-Ku1 view whenever uniform Ku1 is active with uniform Ms
    // (preserves full backwards compatibility with legacy v19 native code paths).
    let (uniaxial_axis_xyz, uniaxial_anisotropy_field_a_per_m) = if ms_values.is_empty() {
        if let Some((ku, normalized)) =
            constant_uniaxial_descriptor(&plan.material)?.filter(|(ku, _)| *ku != 0.0)
        {
            let field = 2.0 * (ku / (MU0 * plan.material.saturation_magnetisation));
            if !field.is_finite() {
                return Err(RunError {
                    message: "shared-domain uniaxial field is not finite".to_string(),
                });
            }
            (
                (0..topology.n_nodes)
                    .flat_map(|_| normalized)
                    .collect::<Vec<f64>>(),
                vec![field],
            )
        } else {
            (Vec::new(), Vec::new())
        }
    } else {
        (Vec::new(), Vec::new())
    };
    let anisotropy_term_digest = if !has_any_anisotropy {
        None
    } else {
        Some(shared_domain_content_digest(
            "linearization_anisotropy_term",
            &(
                uniform_ku1,
                uniform_ku2,
                uniform_uniaxial_axis,
                ku1_per_node.as_slice(),
                ku2_per_node.as_slice(),
                uniform_kc1,
                uniform_kc2,
                uniform_kc3,
                cubic_axis1,
                cubic_axis2,
                kc1_per_node.as_slice(),
                kc2_per_node.as_slice(),
                kc3_per_node.as_slice(),
            ),
        )?)
    };

    let uniform_interfacial_dmi = plan
        .interfacial_dmi
        .or(plan.material.interfacial_dmi)
        .unwrap_or(0.0);
    let uniform_bulk_dmi = plan.bulk_dmi.or(plan.material.bulk_dmi).unwrap_or(0.0);
    let dmi_interface_normal =
        normalize_vector(plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]));
    let interfacial_dmi_per_node = plan.material.dind_field.clone().unwrap_or_default();
    let bulk_dmi_per_node = plan.material.dbulk_field.clone().unwrap_or_default();
    let has_any_dmi = uniform_interfacial_dmi != 0.0
        || uniform_bulk_dmi != 0.0
        || interfacial_dmi_per_node.iter().any(|&v| v != 0.0)
        || bulk_dmi_per_node.iter().any(|&v| v != 0.0);
    let dmi_term_digest = if !has_any_dmi {
        None
    } else {
        Some(shared_domain_content_digest(
            "linearization_dmi_term",
            &(
                uniform_interfacial_dmi,
                uniform_bulk_dmi,
                dmi_interface_normal,
                interfacial_dmi_per_node.as_slice(),
                bulk_dmi_per_node.as_slice(),
            ),
        )?)
    };

    let surface_anisotropy_ks = plan.spin_wave_bc.surface_anisotropy_ks().unwrap_or(0.0);
    let surface_anisotropy_axis = plan
        .spin_wave_bc
        .surface_anisotropy_axis()
        .map(normalize_vector)
        .unwrap_or([0.0, 0.0, 0.0]);
    let has_surface_anisotropy = surface_anisotropy_ks != 0.0;

    let mut extension_flags = 0_u32;
    let mut robin_origin_xyz = [0.0_f64; 3];
    if boundary_kind == "robin_local" {
        extension_flags |=
            MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN | MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN;
        let mut total_vol = 0.0;
        for (node_idx, &vol) in topology.magnetic_node_volumes.iter().enumerate() {
            if vol > 0.0 {
                let p = plan.mesh.nodes[node_idx];
                robin_origin_xyz[0] += vol * p[0];
                robin_origin_xyz[1] += vol * p[1];
                robin_origin_xyz[2] += vol * p[2];
                total_vol += vol;
            }
        }
        if total_vol > 0.0 {
            robin_origin_xyz[0] /= total_vol;
            robin_origin_xyz[1] /= total_vol;
            robin_origin_xyz[2] /= total_vol;
        }
    }
    if boundary_kind == "dtn_robin" {
        extension_flags |= MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN;
    }
    let is_open_airbox_k0 = open_airbox_k0_modal_requested(plan);
    let has_pyramid_cells = plan
        .mesh
        .cells
        .types
        .iter()
        .any(|cell_type| matches!(cell_type, fullmag_ir::FemCellTypeIR::Pyramid5));
    let has_scalar_potential_ties = plan
        .mesh_build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
        .is_some_and(|cert| !cert.scalar_potential_tie_pairs.is_empty());
    // Match relaxation's demag_poisson_lifecycle.cpp policy across open_airbox_k0,
    // periodic k=0, and Floquet k!=0 shared-domain Poisson airbox solves:
    // V_phi = P2 on non-pyramid, non-tie meshes; P1 on pyramid or tie meshes.
    if has_pyramid_cells || has_scalar_potential_ties {
        extension_flags |= MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1;
    } else {
        extension_flags |= MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2;
    }
    if is_open_airbox_k0 && pair_stats.magnetic_pair_count == 0 && pair_stats.airbox_pair_count == 0
    {
        extension_flags |= MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG;
    }
    let enforce_stationary_torque = is_open_airbox_k0
        && !linearization_state.acceptance_certificate.forced
        && linearization_state.acceptance_certificate.criterion == "torque"
        && linearization_state.acceptance_certificate.threshold.is_finite()
        && linearization_state.acceptance_certificate.threshold > 0.0;
    let static_demag_torque_tolerance_a_per_m = if enforce_stationary_torque {
        extension_flags |= MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE;
        linearization_state.acceptance_certificate.threshold
    } else {
        0.0
    };
    // R-2: Enable exact discrete static-exchange restoring term -(m0_i . R_ex_i)
    // and subtract lumped H_ex0 from the consistent N_i N_j static field integral
    // so nonuniform textures (antidot rims, domain walls, vortices) preserve exact
    // exchange Goldstone invariance without artificial consistent-mass stiffening.
    // MTJ modal solves use lumped mass or DG0 Ms and already match lumped H_ex0.
    if plan.enable_exchange
        && !mtj_interfaces_require_modal_extension(plan)
        && extension_flags & MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG == 0
    {
        extension_flags |= MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE;
    }

    let need_interactions_extension = extension_flags != 0
        || !a_field_values.is_empty()
        || has_any_anisotropy
        || has_any_dmi
        || has_surface_anisotropy
        || has_active_damping;
    let interactions_extension = need_interactions_extension.then(|| {
        native_fem::NativeModalInteractionsExtension {
            flags: extension_flags,
            exchange_stiffness_per_node_j_per_m: a_field_values.clone(),
            uniform_ku1_j_per_m3: uniform_ku1,
            uniform_ku2_j_per_m3: uniform_ku2,
            ku1_per_node_j_per_m3: ku1_per_node,
            ku2_per_node_j_per_m3: ku2_per_node,
            uniform_uniaxial_axis_xyz: uniform_uniaxial_axis,
            uniaxial_axis_per_node_xyz: Vec::new(),
            uniform_kc1_j_per_m3: uniform_kc1,
            uniform_kc2_j_per_m3: uniform_kc2,
            uniform_kc3_j_per_m3: uniform_kc3,
            kc1_per_node_j_per_m3: kc1_per_node,
            kc2_per_node_j_per_m3: kc2_per_node,
            kc3_per_node_j_per_m3: kc3_per_node,
            cubic_axis1_xyz: cubic_axis1,
            cubic_axis2_xyz: cubic_axis2,
            uniform_interfacial_dmi_j_per_m2: uniform_interfacial_dmi,
            uniform_bulk_dmi_j_per_m2: uniform_bulk_dmi,
            uniform_rotated_interfacial_dmi_j_per_m2: 0.0,
            dmi_interface_normal_xyz: dmi_interface_normal,
            interfacial_dmi_per_node_j_per_m2: interfacial_dmi_per_node,
            bulk_dmi_per_node_j_per_m2: bulk_dmi_per_node,
            surface_anisotropy_ks_j_per_m2: surface_anisotropy_ks,
            surface_anisotropy_axis_xyz: surface_anisotropy_axis,
            surface_anisotropy_boundary_marker: 0,
            iec_pairs: Vec::new(),
            robin_origin_xyz,
            static_demag_p1_transverse_torque_tolerance_a_per_m:
                static_demag_torque_tolerance_a_per_m,
        }
    });

    let demag_term_digest = Some(shared_domain_content_digest(
        "linearization_demag_term",
        &(
            demag_model.as_str(),
            linearization_h_demag0_xyz.as_slice(),
            linearization_state.phi0.as_slice(),
        ),
    )?);
    let mtj_signature = shared_domain_mtj_interfaces_signature(plan)?;
    let mtj_term_mask = mtj_signature.as_ref().map_or(0, |(mask, _)| *mask);
    let term_presence_mask = (if plan.enable_exchange {
        MODAL_LINEARIZATION_TERM_EXCHANGE
    } else {
        0
    }) | MODAL_LINEARIZATION_TERM_FIELD
        | MODAL_LINEARIZATION_TERM_DEMAG
        | if anisotropy_term_digest.is_some() {
            MODAL_LINEARIZATION_TERM_ANISOTROPY
        } else {
            0
        }
        | if dmi_term_digest.is_some() {
            MODAL_LINEARIZATION_TERM_DMI
        } else {
            0
        }
        | if has_surface_anisotropy {
            MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY
        } else {
            0
        }
        | if has_active_damping {
            MODAL_LINEARIZATION_TERM_DAMPING
        } else {
            0
        }
        | mtj_term_mask;
    let base_operator_input = (
        linearization_state.linearization_state_digest.as_str(),
        linearization_state.equilibrium_artifact_digest.as_str(),
        term_presence_mask,
        exchange_term_digest.as_deref(),
        field_term_digest.as_deref(),
        anisotropy_term_digest.as_deref(),
        uniaxial_axis_xyz.as_slice(),
        uniaxial_anisotropy_field_a_per_m.as_slice(),
        demag_term_digest.as_deref(),
        tangent_frame_xyz.as_slice(),
        linearization_m0_xyz.as_slice(),
        linearization_h_eff0_xyz.as_slice(),
        external_field_h_ext0_xyz.as_slice(),
        alpha_per_node.as_slice(),
        (ms_values.as_slice(), plan.material.saturation_magnetisation),
        (
            dmi_term_digest.as_deref(),
            extension_flags,
            surface_anisotropy_ks,
            surface_anisotropy_axis,
            robin_origin_xyz,
        ),
    );
    let operator_input_digest = if let Some((_, ref mtj_interfaces_digest)) = mtj_signature {
        shared_domain_content_digest(
            "linearization_operator_input",
            &(base_operator_input, mtj_interfaces_digest.as_str()),
        )?
    } else {
        shared_domain_content_digest("linearization_operator_input", &base_operator_input)?
    };
    let certificate_binding_v6 = build_owned_modal_certificate_v6_binding(
        &plan.mesh,
        open_airbox_k0_modal_requested(plan),
        &mesh_certificate,
        &plan.mesh_parts,
        plan.material.ms_field.as_deref(),
        plan.material.a_field.as_deref(),
        &scalar_classes,
        scalar_count,
        &magnetic_classes,
        magnetic_count,
        boundary_kind,
        config.boundary_marker,
        robin_beta,
        bias_field_sample_index as u64,
        &external_field_h_ext0_xyz,
    )?;
    Ok(native_fem::NativeModalEigenSharedDomainProblem {
        mesh: &plan.mesh,
        equilibrium_m0_xyz: linearization_m0_xyz.clone(),
        linearization_m0_xyz,
        linearization_h_eff0_xyz,
        linearization_h_demag0_xyz,
        linearization_phi0: linearization_state.phi0.clone(),
        equilibrium_id: linearization_state.equilibrium_id.clone(),
        mesh_snapshot_id: linearization_state.mesh_snapshot_id.clone(),
        material_snapshot_id: linearization_state.material_snapshot_id.clone(),
        physics_snapshot_id: linearization_state.physics_snapshot_id.clone(),
        boundary_snapshot_id: linearization_state.boundary_snapshot_id.clone(),
        producer_run_id: linearization_state.producer_run_id.clone(),
        equilibrium_content_sha256: linearization_state.equilibrium_content_sha256.clone(),
        demag_model,
        m0_norm_tolerance: linearization_state.m0_norm_tolerance,
        acceptance_criterion: linearization_state.acceptance_certificate.criterion.clone(),
        acceptance_metric_kind: linearization_state
            .acceptance_certificate
            .metric_kind_name()
            .to_string(),
        acceptance_unit: linearization_state.acceptance_certificate.unit.clone(),
        acceptance_metric_value: linearization_state.acceptance_certificate.metric_value,
        acceptance_threshold: linearization_state.acceptance_certificate.threshold,
        acceptance_certificate_sha256: linearization_state.acceptance_certificate_sha256.clone(),
        saturation_magnetisation_a_per_m: ms_values,
        uniform_saturation_magnetisation_a_per_m: plan.material.saturation_magnetisation,
        gamma0_m_per_a_s: plan.gyromagnetic_ratio,
        tangent_frame_xyz,
        external_field_h_ext0_xyz,
        alpha_per_node,
        term_presence_mask,
        exchange_term_digest,
        field_term_digest,
        anisotropy_term_digest,
        dmi_term_digest,
        uniaxial_axis_xyz,
        uniaxial_anisotropy_field_a_per_m,
        demag_term_digest,
        interactions_extension,
        operator_input_digest: operator_input_digest.clone(),
        demag_provider_signature: Some(operator_input_digest),
        exchange_stiffness_j_per_m: plan
            .enable_exchange
            .then_some(plan.material.exchange_stiffness),
        scalar_reduced_node: scalar_classes,
        scalar_reduced_node_count: scalar_count,
        magnetic_reduced_node: magnetic_classes,
        magnetic_reduced_node_count: magnetic_count,
        magnetic_pair_count: pair_stats.magnetic_pair_count,
        airbox_pair_count: pair_stats.airbox_pair_count,
        boundary_kind: boundary_kind.to_string(),
        robin_beta,
        boundary_marker: config.boundary_marker,
        equilibrium_digest: linearization_state.equilibrium_artifact_digest.clone(),
        mesh_certificate_digest,
        mesh_certificate_schema: "periodic_mesh_certificate.v6".to_string(),
        mesh_certificate_map_binding_digest: certificate_binding_v6
            .shared_domain_map_binding_sha256
            .clone(),
        linearization_state_digest: linearization_state.linearization_state_digest.clone(),
        mesh_generation_identity: certificate_binding_v6.mesh_generation_identity.clone(),
        canonical_preimage: certificate_binding_v6.canonical_preimage.clone(),
        canonical_preimage_sha256: certificate_binding_v6.canonical_preimage_sha256.clone(),
        magnetic_class_digest_sha256: certificate_binding_v6.magnetic_class_digest_sha256.clone(),
        scalar_class_digest_sha256: certificate_binding_v6.scalar_class_digest_sha256.clone(),
        certificate_binding_status: MODAL_CERTIFICATE_BINDING_ACCEPTED,
        certificate_binding_reason: "none".to_string(),
        certificate_binding_v6,
        _marker: std::marker::PhantomData,
    })
}

/// Mesh certificate for the shared-domain modal lane: the periodic v6
/// certificate, or its identity form (no seams) for `open_airbox_k0`.
fn modal_mesh_certificate_v6(
    plan: &FemEigenPlanIR,
) -> Result<fullmag_ir::PeriodicMeshCertificateV6IR, Vec<String>> {
    if open_airbox_k0_modal_requested(plan) {
        plan.mesh.open_mesh_identity_certificate_v6_with_material_and_nodal_fields(
            None,
            None,
            plan.material.ms_field.as_deref(),
            plan.material.a_field.as_deref(),
        )
    } else {
        plan.mesh.periodic_mesh_certificate_v6_with_material_and_nodal_fields(
            None,
            None,
            plan.material.ms_field.as_deref(),
            plan.material.a_field.as_deref(),
        )
    }
}

fn validate_native_shared_domain_certificate_producer(
    plan: &FemEigenPlanIR,
) -> Result<(), RunError> {
    let topology = MeshTopology::from_ir(&plan.mesh).map_err(|error| RunError {
        message: format!("shared-domain v6 producer topology is invalid: {error}"),
    })?;
    let certificate = modal_mesh_certificate_v6(plan)
        .map_err(|errors| RunError {
            message: format!(
                "shared-domain v6 producer certificate is unavailable: {}",
                errors.join("; ")
            ),
        })?;
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology)?;
    let config = plan
        .air_box_config
        .as_ref()
        .ok_or_else(|| modal_v6_error("airbox_config_missing"))?;
    let (boundary_kind, robin_beta) = shared_domain_modal_outer_boundary(plan)
        .map_err(|_| modal_v6_error("airbox_boundary_kind_unsupported"))?;
    let bias_field = plan.external_field.unwrap_or([0.0, 0.0, 0.0]);
    build_owned_modal_certificate_v6_binding(
        &plan.mesh,
        open_airbox_k0_modal_requested(plan),
        &certificate,
        &plan.mesh_parts,
        plan.material.ms_field.as_deref(),
        plan.material.a_field.as_deref(),
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        boundary_kind,
        config.boundary_marker,
        robin_beta,
        0,
        &bias_field,
    )?;
    Ok(())
}

// Aggregate producer gate. Native MFEM owns A_qq assembly; availability is
// true only when this concrete plan can materialize and validate the complete
// accepted v6 certificate binding that will cross the FFI boundary.
pub(crate) fn native_shared_domain_magnetic_assembly_available(plan: &FemEigenPlanIR) -> bool {
    validate_native_shared_domain_certificate_producer(plan).is_ok()
}

pub(super) fn native_shared_domain_magnetic_assembly_error(
    plan: &FemEigenPlanIR,
) -> Option<String> {
    validate_native_shared_domain_certificate_producer(plan)
        .err()
        .map(|error| error.message)
}

pub(super) fn shared_domain_k0_runtime_unavailable_error() -> RunError {
    RunError {
        message: format!(
            "{SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_REASON}: {SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_DETAIL}"
        ),
    }
}

pub(super) fn full_physical_magnetic_reduction_map(topology: &MeshTopology) -> ReductionMap {
    let active_nodes = topology
        .magnetic_node_volumes
        .iter()
        .enumerate()
        .filter_map(|(node, volume)| (*volume > 0.0).then_some(node))
        .collect::<Vec<_>>();
    let mut node_map = vec![None; topology.n_nodes];
    for (reduced, node) in active_nodes.iter().copied().enumerate() {
        node_map[node] = Some(reduced);
    }
    ReductionMap {
        active_nodes,
        node_map,
        node_phases: vec![Complex64::new(1.0, 0.0); topology.n_nodes],
        complex_reduction: false,
    }
}

pub(super) fn validate_shared_domain_modal_scope(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    equilibrium: &[Vector3],
    observables: &EffectiveFieldObservables,
) -> Result<(), RunError> {
    if equilibrium.len() != topology.n_nodes {
        return Err(RunError {
            message: "shared-domain modal linearization equilibrium length does not match the mesh"
                .to_string(),
        });
    }
    // A stationary state may have zero effective field and nonzero energy
    // curvature. Spectral admission must use the assembled tangent operator,
    // not a strictly positive static-field diagnostic.
    if observables.max_effective_field_amplitude < 0.0
        || !observables.max_effective_field_amplitude.is_finite()
        || observables.max_torque_Apm < 0.0
        || !observables.max_torque_Apm.is_finite()
    {
        return Err(RunError {
            message: "shared-domain modal linearization requires finite effective-field and torque diagnostics"
                .to_string(),
        });
    }
    let mut magnetic_node_count = 0usize;
    for (node, (volume, magnetization)) in topology
        .magnetic_node_volumes
        .iter()
        .zip(equilibrium.iter())
        .enumerate()
    {
        if *volume <= 0.0 {
            continue;
        }
        magnetic_node_count += 1;
        let norm_error = (vector_norm(*magnetization) - 1.0).abs();
        if !norm_error.is_finite() || norm_error > 1.0e-8 {
            return Err(RunError {
                message: format!(
                    "shared-domain modal production scope requires normalized equilibrium (node {node} has norm error {norm_error:.3e})"
                ),
            });
        }
    }
    if magnetic_node_count == 0 {
        return Err(RunError {
            message: "shared-domain modal linearization requires at least one magnetic node"
                .to_string(),
        });
    }
    // A k=0 periodic reduction identifies paired magnetic nodes.  The static
    // equilibrium may be textured inside the unit cell (for example around an
    // antidot), but it must be periodic across every identified pair.
    for (pair_id, node_a, node_b) in &topology.periodic_node_pairs {
        let node_a = *node_a as usize;
        let node_b = *node_b as usize;
        if topology.magnetic_node_volumes[node_a] <= 0.0
            || topology.magnetic_node_volumes[node_b] <= 0.0
        {
            continue;
        }
        let a = equilibrium[node_a];
        let b = equilibrium[node_b];
        let mismatch = vector_norm([a[0] - b[0], a[1] - b[1], a[2] - b[2]]);
        if !mismatch.is_finite() || mismatch > 1.0e-8 {
            return Err(RunError {
                message: format!(
                    "shared-domain modal production scope requires periodic equilibrium across pair '{pair_id}' (nodes {node_a}/{node_b}, mismatch {mismatch:.3e})"
                ),
            });
        }
    }
    // C-2: Validate finiteness and nodal field lengths across all admitted micromagnetic
    // interactions (uniaxial Ku1/Ku2, cubic Kc1..3, spatial A_ex/Ms/Ku/Kc/DMI fields,
    // interfacial/bulk DMI, surface anisotropy Ks).
    let check_nodal_field = |label: &str, field: Option<&Vec<f64>>| -> Result<(), RunError> {
        if let Some(values) = field {
            if values.len() != topology.n_nodes || values.iter().any(|v| !v.is_finite()) {
                return Err(RunError {
                    message: format!(
                        "shared-domain modal production scope invalid nodal field '{label}' (len={}, nodes={})",
                        values.len(),
                        topology.n_nodes
                    ),
                });
            }
        }
        Ok(())
    };
    check_nodal_field("ms_field", plan.material.ms_field.as_ref())?;
    check_nodal_field("a_field", plan.material.a_field.as_ref())?;
    check_nodal_field("alpha_field", plan.material.alpha_field.as_ref())?;
    check_nodal_field("ku_field", plan.material.ku_field.as_ref())?;
    check_nodal_field("ku2_field", plan.material.ku2_field.as_ref())?;
    check_nodal_field("kc1_field", plan.material.kc1_field.as_ref())?;
    check_nodal_field("kc2_field", plan.material.kc2_field.as_ref())?;
    check_nodal_field("kc3_field", plan.material.kc3_field.as_ref())?;
    check_nodal_field("dind_field", plan.material.dind_field.as_ref())?;
    check_nodal_field("dbulk_field", plan.material.dbulk_field.as_ref())?;
    for (label, value) in [
        ("uniaxial_anisotropy", plan.material.uniaxial_anisotropy),
        ("uniaxial_anisotropy_k2", plan.material.uniaxial_anisotropy_k2),
        ("cubic_anisotropy_kc1", plan.material.cubic_anisotropy_kc1),
        ("cubic_anisotropy_kc2", plan.material.cubic_anisotropy_kc2),
        ("cubic_anisotropy_kc3", plan.material.cubic_anisotropy_kc3),
        ("interfacial_dmi", plan.interfacial_dmi),
        ("bulk_dmi", plan.bulk_dmi),
        ("surface_anisotropy_ks", plan.spin_wave_bc.surface_anisotropy_ks()),
    ] {
        if value.is_some_and(|v| !v.is_finite()) {
            return Err(RunError {
                message: format!(
                    "shared-domain modal production scope requires finite {label}"
                ),
            });
        }
    }
    validate_shared_domain_mtj_interfaces(plan, topology)?;
    Ok(())
}

impl OwnedModalEigenPoissonAirboxBlockProblem {
    pub(super) fn borrowed(&self) -> native_fem::NativeModalEigenPoissonAirboxBlockProblem<'_> {
        native_fem::NativeModalEigenPoissonAirboxBlockProblem {
            q_dof_count: self.q_dof_count,
            phi_dof_count: self.phi_dof_count,
            a_qq_csr: self.a_qq_csr.view(),
            a_qphi_csr: self.a_qphi_csr.view(),
            a_phiq_csr: self.a_phiq_csr.view(),
            a_phiphi_csr: self.a_phiphi_csr.view(),
            b_qq_csr: self.b_qq_csr.view(),
            phi_mean_weights: &self.phi_mean_weights,
            target_frequency_hz: self.target_frequency_hz,
            expected_reference_frequency_hz: self.expected_reference_frequency_hz,
            // Task 6 owns transport of the certificate ID through the C ABI.
            // The existing ABI can nevertheless advertise only v6 material.
            periodic_mesh_certificate_schema: "periodic_mesh_certificate.v6",
            magnetic_pair_count: self.magnetic_pair_count,
            airbox_pair_count: self.airbox_pair_count,
            outer_boundary_kind: self.outer_boundary_kind,
            robin_beta: self.robin_beta,
            gauge_policy: self.gauge_policy,
            gauge_reason: self.gauge_reason,
            assembly_kind: self.assembly_kind,
            shift_invert_action: None,
        }
    }
}

pub(super) fn build_pa_e4b_k0_kittel_poisson_airbox_payload(
    plan: &FemEigenPlanIR,
) -> Result<Option<OwnedModalEigenPoissonAirboxBlockProblem>, RunError> {
    if !k0_kittel_periodic_airbox_validation_requested(plan) {
        return Ok(None);
    }
    let validation = plan.k0_kittel_validation.as_ref().ok_or_else(|| RunError {
        message: "PA-E4b periodic_airbox_k0 payload requires K0-3 validation metadata".to_string(),
    })?;
    let sample = validation.samples.first().ok_or_else(|| RunError {
        message: "PA-E4b periodic_airbox_k0 payload requires at least one K0-3 field sample"
            .to_string(),
    })?;
    let h0 = plan
        .external_field
        .map(vector_norm)
        .or_else(|| {
            plan.bias_field_samples
                .first()
                .map(|sample| vector_norm(sample.field_a_per_m))
        })
        // This fallback is retained only for the standalone analytical Kittel
        // oracle builder.  It is never used by execute_cpu_fem_eigen or
        // execute_gpu_fem_eigen, which require BiasFieldSweepIR for physical
        // field scans.
        .unwrap_or_else(|| vector_norm(sample.bias_field));
    let m_eff = validation
        .material
        .effective_magnetisation
        .ok_or_else(|| RunError {
            message: "PA-E4b periodic_airbox_k0 payload requires effective_magnetisation"
                .to_string(),
        })?;
    if !(h0 > 0.0) || !(m_eff > 0.0) {
        return Err(RunError {
            message: "PA-E4b periodic_airbox_k0 payload requires positive H0 and M_eff".to_string(),
        });
    }
    let pair_stats = periodic_domain_pair_stats(&plan.mesh)?;
    let magnetic_pair_count = pair_stats.magnetic_pair_count;
    let airbox_pair_count = pair_stats.airbox_pair_count;
    if magnetic_pair_count == 0 || airbox_pair_count == 0 {
        return Err(RunError {
            message: "PA-E4b periodic_airbox_k0 payload requires positive magnetic and airbox periodic pair counts".to_string(),
        });
    }
    let airbox_size_m = pa_e4b_airbox_size_m(plan)?;
    let omega0 = plan.gyromagnetic_ratio * h0;
    let demag_delta = plan.gyromagnetic_ratio * m_eff;
    let q_dof_count = magnetic_pair_count.checked_mul(2).ok_or_else(|| RunError {
        message: "PA-E4b periodic_airbox_k0 payload q DOF count overflow".to_string(),
    })?;
    let phi_dof_count = airbox_pair_count.checked_mul(2).ok_or_else(|| RunError {
        message: "PA-E4b periodic_airbox_k0 payload phi DOF count overflow".to_string(),
    })?;
    if q_dof_count > 128 || phi_dof_count > 128 {
        return Err(RunError {
            message: "PA-E4b periodic_airbox_k0 validation payload currently supports at most 128 q and 128 phi DOF".to_string(),
        });
    }
    let q_len = usize::try_from(q_dof_count).map_err(|_| RunError {
        message: "PA-E4b periodic_airbox_k0 payload q DOF count overflow".to_string(),
    })?;
    let phi_len = usize::try_from(phi_dof_count).map_err(|_| RunError {
        message: "PA-E4b periodic_airbox_k0 payload phi DOF count overflow".to_string(),
    })?;
    let mut a_qq = vec![0.0; q_len * q_len];
    let mut a_qphi = vec![0.0; q_len * phi_len];
    let mut a_phiq = vec![0.0; phi_len * q_len];
    let mut a_phiphi = vec![0.0; phi_len * phi_len];
    let mut b_qq = vec![0.0; q_len * q_len];
    let total_airbox_pair_length = pair_stats.airbox_pair_lengths_m.iter().sum::<f64>();
    if !(total_airbox_pair_length.is_finite() && total_airbox_pair_length > 0.0) {
        return Err(RunError {
            message: "PA-E4b periodic_airbox_k0 payload requires positive total airbox periodic pair length".to_string(),
        });
    }
    let reference_airbox_pair_length = airbox_size_m;
    for magnetic_pair in 0..usize::try_from(magnetic_pair_count).map_err(|_| RunError {
        message: "PA-E4b periodic_airbox_k0 payload magnetic pair count overflow".to_string(),
    })? {
        let q0 = 2 * magnetic_pair;
        let q1 = q0 + 1;
        let mass = pair_stats.magnetic_pair_masses[magnetic_pair];
        a_qq[q0 * q_len + q1] = -omega0 * mass;
        a_qq[q1 * q_len + q0] = omega0 * mass;
        b_qq[q0 * q_len + q0] = mass;
        b_qq[q1 * q_len + q1] = mass;

        let phi0 = (2 * magnetic_pair) % phi_len;
        let phi1 = (phi0 + 1) % phi_len;
        let airbox_pair = magnetic_pair % pair_stats.airbox_pair_lengths_m.len();
        let poisson_conductance =
            reference_airbox_pair_length / pair_stats.airbox_pair_lengths_m[airbox_pair];
        let coupling_shape = poisson_conductance.sqrt();
        a_qphi[q0 * phi_len + phi0] -= demag_delta * mass * coupling_shape;
        a_qphi[q0 * phi_len + phi1] += demag_delta * mass * coupling_shape;
        a_phiq[phi0 * q_len + q1] -= coupling_shape;
        a_phiq[phi1 * q_len + q1] += coupling_shape;
    }
    if phi_len == 1 {
        a_phiphi[0] = 1.0;
    } else {
        let edge_count = if phi_len == 2 { 1 } else { phi_len };
        for index in 0..edge_count {
            let next = (index + 1) % phi_len;
            let airbox_pair = (index / 2).min(pair_stats.airbox_pair_lengths_m.len() - 1);
            let conductance =
                reference_airbox_pair_length / pair_stats.airbox_pair_lengths_m[airbox_pair];
            a_phiphi[index * phi_len + index] += conductance;
            a_phiphi[next * phi_len + next] += conductance;
            a_phiphi[index * phi_len + next] -= conductance;
            a_phiphi[next * phi_len + index] -= conductance;
        }
    }
    let mut phi_mean_weights = Vec::with_capacity(phi_len);
    for pair_length in &pair_stats.airbox_pair_lengths_m {
        let weight = *pair_length / (2.0 * total_airbox_pair_length);
        phi_mean_weights.push(weight);
        phi_mean_weights.push(weight);
    }
    Ok(Some(OwnedModalEigenPoissonAirboxBlockProblem {
        q_dof_count,
        phi_dof_count,
        a_qq_csr: OwnedModalEigenCsrMatrix::from_dense(q_dof_count, q_dof_count, &a_qq)?,
        a_qphi_csr: OwnedModalEigenCsrMatrix::from_dense(q_dof_count, phi_dof_count, &a_qphi)?,
        a_phiq_csr: OwnedModalEigenCsrMatrix::from_dense(phi_dof_count, q_dof_count, &a_phiq)?,
        a_phiphi_csr: OwnedModalEigenCsrMatrix::from_dense(
            phi_dof_count,
            phi_dof_count,
            &a_phiphi,
        )?,
        b_qq_csr: OwnedModalEigenCsrMatrix::from_dense(q_dof_count, q_dof_count, &b_qq)?,
        phi_mean_weights,
        target_frequency_hz: native_modal_target_frequency_hz(&plan.target),
        // Kittel is an independent postsolve validation oracle. Keep the
        // legacy ABI slot empty so it cannot influence selection or status.
        expected_reference_frequency_hz: 0.0,
        magnetic_pair_count,
        airbox_pair_count,
        outer_boundary_kind: "pure_neumann",
        robin_beta: 0.0,
        gauge_policy: "mean_zero_augmented",
        gauge_reason: "pure_neumann_nullspace",
        assembly_kind: "synthetic_algebraic_oracle",
    }))
}

pub(super) fn validate_eigen_equilibrium_certificate(
    plan: &FemEigenPlanIR,
    expected_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
) -> Result<(), RunError> {
    match &plan.equilibrium {
        EquilibriumSourceIR::RelaxedInitialState if source_relax_handoff.is_none() => {
            return Err(RunError {
                message: "accepted relaxation handoff is required before FEM eigensolve"
                    .to_string(),
            });
        }
        EquilibriumSourceIR::Provided
            if source_relax_handoff.is_none() && expected_handoff.is_none() =>
        {
            return Err(RunError {
                message: "uncertified_provided_equilibrium: provide equilibrium_artifact.v7 or an accepted relaxation handoff"
                    .to_string(),
            });
        }
        _ => {}
    }
    if let Some(handoff) = source_relax_handoff {
        match plan.equilibrium {
            EquilibriumSourceIR::RelaxedInitialState => {
                handoff.validate_target_plan(plan)?;
            }
            EquilibriumSourceIR::Provided => {
                // Stage continuation changes the source marker after the
                // accepted relaxation has been checked.  Revalidate the
                // resulting Provided plan so a multi-k point cannot carry a
                // forged m0, mesh, material, static-field or boundary binding.
                handoff.validate_provided_continuation_plan(plan)?;
            }
            _ => {
                return Err(RunError {
                    message:
                        "relax_stage_handoff_requires_relaxed_or_provided_equilibrium_target"
                            .to_string(),
                });
            }
        }
    }
    if let Some(handoff) = expected_handoff {
        if !matches!(plan.equilibrium, EquilibriumSourceIR::Provided) {
            return Err(RunError {
                message: "relax_to_eigen_handoff_requires_provided_equilibrium_target".to_string(),
            });
        }
        handoff.validate_target_plan(plan)?;
    }
    Ok(())
}

/// Explicit validation-only adapter for unit fixtures that need to exercise
/// post-certificate solver code with a raw `Provided` vector. Production code
/// cannot name this function and must supply a real artifact or relax handoff.
#[cfg(test)]
pub(super) fn validation_only_raw_provided_fixture_handoff(
    plan: &FemEigenPlanIR,
) -> Result<AcceptedFemEigenEquilibriumHandoff, RunError> {
    if !matches!(plan.equilibrium, EquilibriumSourceIR::Provided) {
        return Err(RunError {
            message: "validation_only_raw_provided_requires_provided_equilibrium".to_string(),
        });
    }
    AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        plan,
        plan.equilibrium_magnetization.clone(),
        sha256_text("validation-only raw provided equilibrium artifact"),
        sha256_text("validation-only raw provided linearization state"),
    )
}


#[cfg(test)]
mod static_demag_preimage_tests {
    use super::*;

    #[test]
    fn replay_roundoff_preserves_persisted_static_demag_digest() {
        let stored_h = [[4.7458289441396646e-11, 0.0, 0.0]];
        let stored_phi = [1.318713395737503e-18];
        let replay_h = [[stored_h[0][0] + 1.40556e-24, 0.0, 0.0]];
        let replay_phi = [stored_phi[0] + 6.20e-31];
        assert!(max_vector_field_difference(&stored_h, &replay_h).unwrap() < 1e-8);
        assert!(max_scalar_field_difference(&stored_phi, &replay_phi).unwrap() < 1e-10);
        let original = shared_domain_static_demag_signature(
            Some("fem_poisson_dirichlet"),
            &stored_h,
            &stored_phi,
            None,
        )
        .unwrap();
        let imported = shared_domain_static_demag_signature(
            Some("fem_poisson_dirichlet"),
            &replay_h,
            &replay_phi,
            Some((&stored_h, &stored_phi)),
        )
        .unwrap();
        let numerical = shared_domain_static_demag_signature(
            Some("fem_poisson_dirichlet"),
            &replay_h,
            &replay_phi,
            None,
        )
        .unwrap();
        assert_eq!(original, imported);
        assert_ne!(original, numerical);
    }

    #[test]
    fn fresh_producer_digest_binds_its_actual_fields() {
        let h = [[1.0, 2.0, 3.0]];
        let phi = [4.0];
        let actual = shared_domain_static_demag_signature(None, &h, &phi, None).unwrap();
        let expected = shared_domain_content_digest(
            "static_demag_signature",
            &serde_json::json!({"realization": null, "h_demag0_a_per_m": h, "phi0_a": phi}),
        )
        .unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn replay_digest_still_rejects_a_changed_realization() {
        let h = [[0.0; 3]];
        let phi = [0.0];
        let dirichlet = shared_domain_static_demag_signature(
            Some("fem_poisson_dirichlet"),
            &h,
            &phi,
            Some((&h, &phi)),
        )
        .unwrap();
        let robin = shared_domain_static_demag_signature(
            Some("fem_poisson_robin"),
            &h,
            &phi,
            Some((&h, &phi)),
        )
        .unwrap();
        assert_ne!(dirichlet, robin);
    }

    #[test]
    fn full_domain_replay_rejects_invalid_recomputed_or_stored_fields() {
        let finite = [[0.0; 3]; 2];
        let invalid = [[0.0; 3], [f64::NAN, 0.0, 0.0]];
        assert!(max_vector_field_difference(&finite, &invalid).is_none());
        assert!(max_vector_field_difference(&invalid, &finite).is_none());
        assert!(max_vector_field_difference(&finite, &finite[..1]).is_none());
        assert!(max_vector_field_difference(&[], &[]).is_none());
        assert!(max_scalar_field_difference(&[0.0, 0.0], &[0.0, f64::NAN]).is_none());
        assert!(max_scalar_field_difference(&[f64::INFINITY], &[0.0]).is_none());
        assert!(max_scalar_field_difference(&[0.0], &[]).is_none());
        assert!(max_scalar_field_difference(&[], &[]).is_none());
    }

    #[test]
    fn static_demag_digest_rejects_malformed_persisted_fields() {
        assert!(shared_domain_static_demag_signature(None, &[], &[], None).is_err());
        assert!(shared_domain_static_demag_signature(None, &[[0.0; 3]], &[], None).is_err());
        assert!(
            shared_domain_static_demag_signature(None, &[[f64::NAN, 0.0, 0.0]], &[0.0], None)
                .is_err()
        );
        assert!(
            shared_domain_static_demag_signature(None, &[[0.0; 3]], &[f64::INFINITY], None)
                .is_err()
        );
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ModalMtjSolveOutput {
    pub is_non_hermitian: bool,
    pub used_cudss_mtype_general: bool,
    pub used_cudss_mtype_hermitian: bool,
    pub cpu_fallback_used: bool,
    pub cudss_matrix_type_code: u32,
    pub cudss_matrix_view_code: u32,
    pub q_dof_count: usize,
    pub phi_dof_count: usize,
    pub relative_residual: f64,
    pub magnetic_block_backward_error: f64,
    pub poisson_block_backward_error: f64,
    pub slepc_reported_backward_error: f64,
    pub eigenvalues_per_s: Vec<Complex64>,
    pub omega_rad_s: Vec<f64>,
    pub frequency_hz: Vec<f64>,
    pub decay_rate_per_s: Vec<f64>,
    pub mode_relative_residuals: Vec<f64>,
    pub mode_q_real_imag: Vec<f64>,
    pub stop_reason: String,
    pub solver_adapter: String,
    pub diagnostics_json: String,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[allow(dead_code)]
pub(crate) struct ModalMtjSolveRequest<'a> {
    pub plan: &'a FemEigenPlanIR,
    pub topology: &'a MeshTopology,
    pub shared_domain: &'a native_fem::NativeModalEigenSharedDomainProblem<'a>,
    pub mtj_config: &'a ModalMtjEigenExtensionConfig,
    pub target_kind: &'a str,
    pub target_frequency_hz: f64,
    pub frequency_min_hz: f64,
    pub frequency_max_hz: f64,
    pub residual_tolerance: f64,
    pub requested_mode_count: u32,
    pub max_outer_iterations: i32,
    pub max_linear_iterations: i32,
    pub execution_target: native_fem::NativeModalExecutionTarget,
    pub export_eigenvectors: bool,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod mtj_ffi_bridge {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    fn slice_ptr_or_null<T>(slice: &[T]) -> *const T {
        if slice.is_empty() {
            std::ptr::null()
        } else {
            slice.as_ptr()
        }
    }

    fn optional_cstr_ptr(value: Option<&CString>) -> *const c_char {
        value.map_or(std::ptr::null(), |s| s.as_ptr())
    }

    fn cstr_from_fixed_buf(buf: &[c_char]) -> String {
        if let Some(nul) = buf.iter().position(|&b| b == 0) {
            let bytes: Vec<u8> = buf[..nul].iter().map(|&b| b as u8).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            unsafe { CStr::from_ptr(buf.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        }
    }

    struct PackedSharedDomainMeshFfi {
        nodes_xyz: Vec<f64>,
        cell_types: Vec<u32>,
        cell_offsets: Vec<u32>,
        cell_nodes: Vec<u32>,
        cell_global_ordinals: Vec<u64>,
        cell_markers: Vec<u32>,
        facet_types: Vec<u32>,
        facet_roles: Vec<u32>,
        facet_offsets: Vec<u32>,
        facet_nodes: Vec<u32>,
        facet_global_ordinals: Vec<u64>,
        facet_markers: Vec<u32>,
        periodic_node_pairs: Vec<u32>,
        periodic_boundary_pair_markers: Vec<u32>,
    }

    impl PackedSharedDomainMeshFfi {
        fn new(mesh: &fullmag_ir::MeshIR, cell_markers: Vec<u32>) -> Result<Self, RunError> {
            if cell_markers.len() != mesh.cells.types.len() {
                return Err(RunError {
                    message: format!(
                        "MTJ FFI mesh cell_markers length {} does not match cell count {}",
                        cell_markers.len(),
                        mesh.cells.types.len()
                    ),
                });
            }
            let mut nodes_xyz = Vec::with_capacity(mesh.nodes.len() * 3);
            for &[x, y, z] in &mesh.nodes {
                nodes_xyz.extend_from_slice(&[x, y, z]);
            }
            let cell_types = mesh
                .cells
                .types
                .iter()
                .map(|kind| match kind {
                    fullmag_ir::FemCellTypeIR::Tet4 => ffi::FULLMAG_FEM_CELL_TET4,
                    fullmag_ir::FemCellTypeIR::Prism6 => ffi::FULLMAG_FEM_CELL_PRISM6,
                    fullmag_ir::FemCellTypeIR::Pyramid5 => ffi::FULLMAG_FEM_CELL_PYRAMID5,
                    fullmag_ir::FemCellTypeIR::Hex8 => ffi::FULLMAG_FEM_CELL_HEX8,
                })
                .collect();
            let facet_types = mesh
                .facets
                .types
                .iter()
                .map(|kind| match kind {
                    fullmag_ir::FemFacetTypeIR::Tri3 => ffi::FULLMAG_FEM_FACET_TRI3,
                    fullmag_ir::FemFacetTypeIR::Quad4 => ffi::FULLMAG_FEM_FACET_QUAD4,
                })
                .collect();
            let facet_roles = mesh
                .facets
                .roles
                .iter()
                .map(|role| match role {
                    fullmag_ir::FemFacetRoleIR::Exterior => ffi::FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                    fullmag_ir::FemFacetRoleIR::MaterialInterface => {
                        ffi::FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE
                    }
                    fullmag_ir::FemFacetRoleIR::PeriodicSeam => {
                        ffi::FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM
                    }
                })
                .collect();
            let mut periodic_node_pairs = Vec::with_capacity(mesh.periodic_node_pairs.len() * 2);
            for pair in &mesh.periodic_node_pairs {
                periodic_node_pairs.push(pair.node_a);
                periodic_node_pairs.push(pair.node_b);
            }
            let mut periodic_boundary_pair_markers =
                Vec::with_capacity(mesh.periodic_boundary_pairs.len() * 2);
            for pair in &mesh.periodic_boundary_pairs {
                periodic_boundary_pair_markers.push(pair.marker_a);
                periodic_boundary_pair_markers.push(pair.marker_b);
            }
            Ok(Self {
                nodes_xyz,
                cell_types,
                cell_offsets: mesh.cells.offsets.clone(),
                cell_nodes: mesh.cells.nodes.clone(),
                cell_global_ordinals: mesh.cells.global_ordinals.clone(),
                cell_markers,
                facet_types,
                facet_roles,
                facet_offsets: mesh.facets.offsets.clone(),
                facet_nodes: mesh.facets.nodes.clone(),
                facet_global_ordinals: mesh.facets.global_ordinals.clone(),
                facet_markers: mesh.boundary_markers.clone(),
                periodic_node_pairs,
                periodic_boundary_pair_markers,
            })
        }

        fn descriptor(&self) -> ffi::fullmag_fem_mesh_desc {
            ffi::fullmag_fem_mesh_desc {
                abi_version: ffi::FULLMAG_FEM_MESH_DESC_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_mesh_desc>() as u32,
                nodes_xyz: slice_ptr_or_null(&self.nodes_xyz),
                nodes_xyz_len: self.nodes_xyz.len() as u64,
                cell_types: slice_ptr_or_null(&self.cell_types),
                cell_types_len: self.cell_types.len() as u64,
                cell_offsets: slice_ptr_or_null(&self.cell_offsets),
                cell_offsets_len: self.cell_offsets.len() as u64,
                cell_nodes: slice_ptr_or_null(&self.cell_nodes),
                cell_nodes_len: self.cell_nodes.len() as u64,
                cell_global_ordinals: slice_ptr_or_null(&self.cell_global_ordinals),
                cell_global_ordinals_len: self.cell_global_ordinals.len() as u64,
                cell_markers: slice_ptr_or_null(&self.cell_markers),
                cell_markers_len: self.cell_markers.len() as u64,
                facet_types: slice_ptr_or_null(&self.facet_types),
                facet_types_len: self.facet_types.len() as u64,
                facet_roles: slice_ptr_or_null(&self.facet_roles),
                facet_roles_len: self.facet_roles.len() as u64,
                facet_offsets: slice_ptr_or_null(&self.facet_offsets),
                facet_offsets_len: self.facet_offsets.len() as u64,
                facet_nodes: slice_ptr_or_null(&self.facet_nodes),
                facet_nodes_len: self.facet_nodes.len() as u64,
                facet_global_ordinals: slice_ptr_or_null(&self.facet_global_ordinals),
                facet_global_ordinals_len: self.facet_global_ordinals.len() as u64,
                facet_markers: slice_ptr_or_null(&self.facet_markers),
                facet_markers_len: self.facet_markers.len() as u64,
                periodic_node_pairs: slice_ptr_or_null(&self.periodic_node_pairs),
                periodic_node_pairs_len: self.periodic_node_pairs.len() as u64,
                periodic_boundary_pair_markers: slice_ptr_or_null(
                    &self.periodic_boundary_pair_markers,
                ),
                periodic_boundary_pair_markers_len: self.periodic_boundary_pair_markers.len()
                    as u64,
            }
        }
    }

    struct OwnedCertV6ViewFfi {
        view_kind: u32,
        part_role: u32,
        part_identity: CString,
        topology_fingerprint: CString,
        region_ids: Vec<u32>,
        boundary_axis_masks: Vec<u32>,
        region_roles: Vec<ffi::FullmagFemModalCertificateV6RegionRole>,
        generator_relations: Vec<ffi::FullmagFemModalCertificateV6Relation>,
        closure_relations: Vec<ffi::FullmagFemModalCertificateV6Relation>,
        expected_class_ids: Vec<u64>,
        expected_class_digest_strings: Vec<CString>,
        expected_class_digests: Vec<ffi::FullmagFemModalCertificateV6ClassDigest>,
    }

    impl OwnedCertV6ViewFfi {
        fn new(view: &crate::fem_eigen::OwnedModalCertificateV6View) -> Result<Self, RunError> {
            let part_identity = CString::new(view.part_identity.as_bytes()).map_err(|_| RunError {
                message: "MTJ certificate v6 part_identity contains NUL".to_string(),
            })?;
            let topology_fingerprint = CString::new(view.topology_fingerprint.as_bytes())
                .map_err(|_| RunError {
                    message: "MTJ certificate v6 topology_fingerprint contains NUL".to_string(),
                })?;
            let expected_class_digest_strings = view
                .expected_class_digests
                .iter()
                .map(|digest| CString::new(digest.sha256.as_bytes()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| RunError {
                    message: "MTJ certificate v6 expected class digest contains NUL".to_string(),
                })?;
            let expected_class_digests = view
                .expected_class_digests
                .iter()
                .zip(&expected_class_digest_strings)
                .map(
                    |(digest, text)| ffi::FullmagFemModalCertificateV6ClassDigest {
                        canonical_class_id: digest.canonical_class_id,
                        member_count: digest.member_count,
                        sha256: text.as_ptr(),
                    },
                )
                .collect();
            let convert_rel = |rel: &crate::fem_eigen::OwnedModalCertificateV6Relation| {
                ffi::FullmagFemModalCertificateV6Relation {
                    source_node: rel.source_node,
                    destination_node: rel.destination_node,
                    axis_mask: rel.axis_mask,
                    kind: rel.kind,
                }
            };
            Ok(Self {
                view_kind: view.view_kind,
                part_role: view.part_role,
                part_identity,
                topology_fingerprint,
                region_ids: view.region_ids.clone(),
                boundary_axis_masks: view.boundary_axis_masks.clone(),
                region_roles: view
                    .region_roles
                    .iter()
                    .map(|role| ffi::FullmagFemModalCertificateV6RegionRole {
                        region_id: role.region_id,
                        part_role: role.part_role,
                    })
                    .collect(),
                generator_relations: view.generator_relations.iter().map(convert_rel).collect(),
                closure_relations: view.closure_relations.iter().map(convert_rel).collect(),
                expected_class_ids: view.expected_class_ids.clone(),
                expected_class_digest_strings,
                expected_class_digests,
            })
        }

        fn as_ffi(&self) -> ffi::FullmagFemModalCertificateV6View {
            ffi::FullmagFemModalCertificateV6View {
                view_kind: self.view_kind,
                part_role: self.part_role,
                part_identity: self.part_identity.as_ptr(),
                topology_fingerprint: self.topology_fingerprint.as_ptr(),
                node_count: self.region_ids.len() as u64,
                region_ids: slice_ptr_or_null(&self.region_ids),
                boundary_axis_masks: slice_ptr_or_null(&self.boundary_axis_masks),
                region_roles: slice_ptr_or_null(&self.region_roles),
                region_role_count: self.region_roles.len() as u64,
                generator_relations: slice_ptr_or_null(&self.generator_relations),
                generator_relation_count: self.generator_relations.len() as u64,
                closure_relations: slice_ptr_or_null(&self.closure_relations),
                closure_relation_count: self.closure_relations.len() as u64,
                require_complete_closure: 1,
                expected_class_ids: slice_ptr_or_null(&self.expected_class_ids),
                expected_class_id_count: self.expected_class_ids.len() as u64,
                expected_class_digests: slice_ptr_or_null(&self.expected_class_digests),
                expected_class_digest_count: self.expected_class_digests.len() as u64,
            }
        }
    }

    struct OwnedCertV6BindingFfi {
        schema_version: CString,
        mesh_magnetic: OwnedCertV6ViewFfi,
        payload_magnetic: OwnedCertV6ViewFfi,
        mesh_scalar: OwnedCertV6ViewFfi,
        payload_scalar: OwnedCertV6ViewFfi,
    }

    impl OwnedCertV6BindingFfi {
        fn new(binding: &crate::fem_eigen::OwnedModalCertificateV6Binding) -> Result<Self, RunError> {
            Ok(Self {
                schema_version: CString::new("periodic_mesh_certificate.v6").unwrap(),
                mesh_magnetic: OwnedCertV6ViewFfi::new(&binding.mesh_magnetic)?,
                payload_magnetic: OwnedCertV6ViewFfi::new(&binding.payload_magnetic)?,
                mesh_scalar: OwnedCertV6ViewFfi::new(&binding.mesh_scalar)?,
                payload_scalar: OwnedCertV6ViewFfi::new(&binding.payload_scalar)?,
            })
        }

        fn as_request(&self) -> ffi::FullmagFemModalCertificateV6BindingRequest {
            ffi::FullmagFemModalCertificateV6BindingRequest {
                schema_version: self.schema_version.as_ptr(),
                mesh_magnetic: self.mesh_magnetic.as_ffi(),
                payload_magnetic: self.payload_magnetic.as_ffi(),
                mesh_scalar: self.mesh_scalar.as_ffi(),
                payload_scalar: self.payload_scalar.as_ffi(),
            }
        }
    }

    pub(crate) struct OwnedModalMtjExtensionV1 {
        pub term_presence_mask: u32,
        pub mtj_flags: u32,
        schema_version: CString,
        mtj_extension_digest: CString,
        _dg0_ms: Vec<f64>,
        _dg0_a_ex: Vec<f64>,
        has_dg0: bool,
        dg0_field: ffi::mtj_eigen::FullmagFemModalDg0MaterialFieldV1,
        volume_only_h_eff0_xyz: Vec<f64>,
        rkky_pairs: Vec<ffi::mtj_eigen::FullmagFemModalRkkyFacetPairV1>,
        eb_facets: Vec<ffi::mtj_eigen::FullmagFemModalExchangeBiasFacetV1>,
        ipma_facets: Vec<ffi::mtj_eigen::FullmagFemModalIpmaVcmaFacetV1>,
        stt_pairs: Vec<ffi::mtj_eigen::FullmagFemModalSttFacetPairV1>,
    }

    impl OwnedModalMtjExtensionV1 {
        pub(crate) fn from_inputs(
            plan: &FemEigenPlanIR,
            topology: &MeshTopology,
            shared_h_eff0_xyz: &[f64],
            config: &ModalMtjEigenExtensionConfig,
        ) -> Result<Self, RunError> {
            let (term_presence_mask, mtj_flags, digest) =
                validate_modal_mtj_extension_inputs(plan, topology, shared_h_eff0_xyz, config)?;
            let schema_version =
                CString::new(ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA)
                    .map_err(|_| RunError {
                        message: "MTJ extension schema contains NUL".to_string(),
                    })?;
            let mtj_extension_digest = CString::new(digest.as_bytes()).map_err(|_| RunError {
                message: "MTJ extension digest contains NUL".to_string(),
            })?;

            let mtj = plan.mtj_interfaces.as_ref();
            let dg0_ms = mtj
                .and_then(|m| m.ms_element_field.clone())
                .unwrap_or_default();
            let dg0_a_ex = mtj
                .and_then(|m| m.a_element_field.clone())
                .unwrap_or_default();
            let has_dg0 = !dg0_ms.is_empty() || !dg0_a_ex.is_empty();
            let dg0_field = ffi::mtj_eigen::FullmagFemModalDg0MaterialFieldV1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::mtj_eigen::FullmagFemModalDg0MaterialFieldV1>(),
                    0,
                ),
                element_count: if has_dg0 {
                    topology.n_elements as u64
                } else {
                    0
                },
                ms_per_element_a_per_m: slice_ptr_or_null(&dg0_ms),
                a_ex_per_element_j_per_m: slice_ptr_or_null(&dg0_a_ex),
            };

            let mut rkky_pairs = Vec::new();
            let mut eb_facets = Vec::new();
            let mut ipma_facets = Vec::new();
            if let Some(mtj) = mtj {
                for iec in &mtj.interlayer_couplings {
                    for (facet, ((&m_nodes, &p_nodes), &area)) in iec
                        .minus_facet_nodes
                        .iter()
                        .zip(&iec.plus_facet_nodes)
                        .zip(&iec.facet_areas_m2)
                        .enumerate()
                    {
                        let count = if mtj_flags & ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE != 0 {
                            ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT
                        } else {
                            1
                        };
                        for q in 0..count {
                            let (j1, j2) = if iec.local_samples.is_empty() {
                                (iec.j1_j_per_m2, iec.j2_j_per_m2)
                            } else {
                                let sample = iec.local_samples[facet * count + q];
                                (sample.j1_j_per_m2, sample.j2_j_per_m2)
                            };
                            rkky_pairs.push(ffi::mtj_eigen::FullmagFemModalRkkyFacetPairV1 {
                                minus_nodes: m_nodes,
                                plus_nodes: p_nodes,
                                area_m2: area,
                                j1_j_per_m2: j1,
                                j2_j_per_m2: j2,
                            });
                        }
                    }
                }
                for eb in &mtj.exchange_bias_interfaces {
                    for (&nodes, &area) in eb.facet_nodes.iter().zip(&eb.facet_areas_m2) {
                        eb_facets.push(ffi::mtj_eigen::FullmagFemModalExchangeBiasFacetV1 {
                            nodes,
                            reserved0: 0,
                            area_m2: area,
                            j_eb_j_per_m2: eb.j_eb_j_per_m2,
                            k_rot_j_per_m2: eb.k_rot_j_per_m2,
                            u_eb_xyz: eb.direction_unit,
                        });
                    }
                }
                for ipma in &mtj.interfacial_anisotropies {
                    let delta_phi0_v = ipma.prescribed_delta_phi_v.unwrap_or(0.0);
                    let t_barrier_m = ipma.barrier_thickness_m.unwrap_or(1.0);
                    for (&nodes, &area) in ipma.facet_nodes.iter().zip(&ipma.facet_areas_m2) {
                        ipma_facets.push(ffi::mtj_eigen::FullmagFemModalIpmaVcmaFacetV1 {
                            nodes,
                            reserved0: 0,
                            area_m2: area,
                            ks0_j_per_m2: ipma.k_s_j_per_m2,
                            xi_vcma_j_per_v_m: ipma.vcma_xi_j_per_v_m,
                            delta_phi0_v,
                            t_barrier_m,
                            n_hat_xyz: ipma.normal_unit,
                        });
                    }
                }
            }

            let stt_pairs = config
                .stt_facets
                .iter()
                .map(|spec| ffi::mtj_eigen::FullmagFemModalSttFacetPairV1 {
                    fl_nodes: spec.fl_nodes,
                    rl_nodes: spec.rl_nodes,
                    fl_active: u32::from(spec.fl_active),
                    rl_active: u32::from(spec.rl_active),
                    fl_receives_torque: u32::from(spec.fl_receives_torque),
                    rl_receives_torque: u32::from(spec.rl_receives_torque),
                    area_m2: spec.area_m2,
                    tau_fl_j_per_m2: spec.tau_fl_j_per_m2,
                    tau_dl_j_per_m2: spec.tau_dl_j_per_m2,
                    dtau_fl_dc0_j_per_m2: spec.dtau_fl_dc0_j_per_m2,
                    dtau_dl_dc0_j_per_m2: spec.dtau_dl_dc0_j_per_m2,
                    fl_equilibrium_m0_xyz: spec.fl_equilibrium_m0_xyz,
                    rl_equilibrium_m0_xyz: spec.rl_equilibrium_m0_xyz,
                })
                .collect::<Vec<_>>();

            let has_surface_terms = !rkky_pairs.is_empty()
                || !eb_facets.is_empty()
                || !ipma_facets.is_empty()
                || !stt_pairs.is_empty();
            let volume_only_h_eff0_xyz = if let Some(vol_h) = config.volume_only_h_eff0_xyz.as_ref() {
                vol_h.clone()
            } else if has_surface_terms && config.h_eff0_excludes_surface {
                shared_h_eff0_xyz.to_vec()
            } else {
                Vec::new()
            };

            Ok(Self {
                term_presence_mask,
                mtj_flags,
                schema_version,
                mtj_extension_digest,
                _dg0_ms: dg0_ms,
                _dg0_a_ex: dg0_a_ex,
                has_dg0,
                dg0_field,
                volume_only_h_eff0_xyz,
                rkky_pairs,
                eb_facets,
                ipma_facets,
                stt_pairs,
            })
        }

        pub(crate) fn digest_str(&self) -> &str {
            self.mtj_extension_digest.to_str().unwrap_or_default()
        }

        pub(crate) fn as_ffi(&self) -> ffi::mtj_eigen::FullmagFemModalMtjExtensionV1 {
            ffi::mtj_eigen::FullmagFemModalMtjExtensionV1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<ffi::mtj_eigen::FullmagFemModalMtjExtensionV1>(),
                    0,
                ),
                mtj_flags: self.mtj_flags,
                reserved0: 0,
                schema_version: self.schema_version.as_ptr(),
                mtj_extension_digest: self.mtj_extension_digest.as_ptr(),
                dg0_materials: if self.has_dg0 {
                    &self.dg0_field as *const _
                } else {
                    std::ptr::null()
                },
                volume_only_h_eff0_xyz: slice_ptr_or_null(&self.volume_only_h_eff0_xyz),
                volume_only_h_eff0_xyz_count: self.volume_only_h_eff0_xyz.len() as u64,
                rkky_facet_pairs: slice_ptr_or_null(&self.rkky_pairs),
                rkky_facet_pair_count: self.rkky_pairs.len() as u64,
                exchange_bias_facets: slice_ptr_or_null(&self.eb_facets),
                exchange_bias_facet_count: self.eb_facets.len() as u64,
                ipma_vcma_facets: slice_ptr_or_null(&self.ipma_facets),
                ipma_vcma_facet_count: self.ipma_facets.len() as u64,
                stt_facet_pairs: slice_ptr_or_null(&self.stt_pairs),
                stt_facet_pair_count: self.stt_pairs.len() as u64,
            }
        }
    }

    struct MtjSolveResultGuard(ffi::mtj_eigen::FullmagFemModalMtjSolveResultV1);

    impl Drop for MtjSolveResultGuard {
        fn drop(&mut self) {
            unsafe {
                ffi::mtj_eigen::fullmag_fem_modal_mtj_result_v1_destroy(&mut self.0);
            }
        }
    }

    pub(crate) fn solve_shared_domain_mtj_modal_eigen(
        request: ModalMtjSolveRequest<'_>,
    ) -> Result<ModalMtjSolveOutput, RunError> {
        let problem = request.shared_domain;
        let extension = OwnedModalMtjExtensionV1::from_inputs(
            request.plan,
            request.topology,
            &problem.linearization_h_eff0_xyz,
            request.mtj_config,
        )?;
        let ext_ffi = extension.as_ffi();
        let combined_term_mask = problem.term_presence_mask | extension.term_presence_mask;

        let mut validate_err = [0 as c_char; 256];
        let validate_rc = unsafe {
            ffi::mtj_eigen::fullmag_fem_modal_mtj_extension_v1_validate(
                &ext_ffi,
                combined_term_mask,
                request.plan.mesh.nodes.len() as u64,
                request.plan.mesh.cells.types.len() as u64,
                validate_err.as_mut_ptr(),
                validate_err.len() as u64,
            )
        };
        if validate_rc != ffi::FULLMAG_FEM_OK {
            return Err(RunError {
                message: format!(
                    "native MTJ modal extension validation failed ({validate_rc}): {}",
                    cstr_from_fixed_buf(&validate_err)
                ),
            });
        }

        let packed_mesh = PackedSharedDomainMeshFfi::new(
            problem.mesh,
            problem.certificate_binding_v6.cell_markers().to_vec(),
        )?;
        let mesh_desc = packed_mesh.descriptor();

        let make_cstr = |label: &str, value: &str| -> Result<CString, RunError> {
            CString::new(value.as_bytes()).map_err(|_| RunError {
                message: format!("MTJ FFI string '{label}' contains interior NUL"),
            })
        };
        let boundary_kind = make_cstr("boundary_kind", &problem.boundary_kind)?;
        let equilibrium_digest = make_cstr("equilibrium_digest", &problem.equilibrium_digest)?;
        let mesh_certificate_digest =
            make_cstr("mesh_certificate_digest", &problem.mesh_certificate_digest)?;
        let mesh_certificate_schema =
            make_cstr("mesh_certificate_schema", &problem.mesh_certificate_schema)?;
        let mesh_certificate_map_binding_digest = make_cstr(
            "mesh_certificate_map_binding_digest",
            &problem.mesh_certificate_map_binding_digest,
        )?;
        let linearization_state_digest = make_cstr(
            "linearization_state_digest",
            &problem.linearization_state_digest,
        )?;
        let mesh_generation_identity =
            make_cstr("mesh_generation_identity", &problem.mesh_generation_identity)?;
        let canonical_preimage = make_cstr("canonical_preimage", &problem.canonical_preimage)?;
        let canonical_preimage_sha256 =
            make_cstr("canonical_preimage_sha256", &problem.canonical_preimage_sha256)?;
        let magnetic_class_digest_sha256 = make_cstr(
            "magnetic_class_digest_sha256",
            &problem.magnetic_class_digest_sha256,
        )?;
        let scalar_class_digest_sha256 = make_cstr(
            "scalar_class_digest_sha256",
            &problem.scalar_class_digest_sha256,
        )?;
        let certificate_binding_reason = make_cstr(
            "certificate_binding_reason",
            &problem.certificate_binding_reason,
        )?;
        let boundary_gauge_digest = make_cstr(
            "boundary_gauge_digest",
            &problem.certificate_binding_v6.boundary_gauge_digest,
        )?;
        let bias_field_sample_id = make_cstr(
            "bias_field_sample_id",
            &problem.certificate_binding_v6.bias_field_sample_id,
        )?;
        let bias_field_sample_signature = make_cstr(
            "bias_field_sample_signature",
            &problem.certificate_binding_v6.bias_field_sample_signature,
        )?;
        let magnetic_part_identity = make_cstr(
            "magnetic_part_identity",
            &problem.certificate_binding_v6.mesh_magnetic.part_identity,
        )?;
        let airbox_part_identity = make_cstr(
            "airbox_part_identity",
            &problem.certificate_binding_v6.mesh_scalar.part_identity,
        )?;
        let cert_binding = OwnedCertV6BindingFfi::new(&problem.certificate_binding_v6)?;
        let cert_binding_req = cert_binding.as_request();

        let equilibrium_id = make_cstr("equilibrium_id", &problem.equilibrium_id)?;
        let mesh_snapshot_id = make_cstr("mesh_snapshot_id", &problem.mesh_snapshot_id)?;
        let material_snapshot_id =
            make_cstr("material_snapshot_id", &problem.material_snapshot_id)?;
        let physics_snapshot_id = make_cstr("physics_snapshot_id", &problem.physics_snapshot_id)?;
        let boundary_snapshot_id =
            make_cstr("boundary_snapshot_id", &problem.boundary_snapshot_id)?;
        let producer_run_id = make_cstr("producer_run_id", &problem.producer_run_id)?;
        let equilibrium_content_sha256 = make_cstr(
            "equilibrium_content_sha256",
            &problem.equilibrium_content_sha256,
        )?;
        let demag_model = make_cstr("demag_model", &problem.demag_model)?;
        let acceptance_criterion =
            make_cstr("acceptance_criterion", &problem.acceptance_criterion)?;
        let acceptance_metric_kind =
            make_cstr("acceptance_metric_kind", &problem.acceptance_metric_kind)?;
        let acceptance_unit = make_cstr("acceptance_unit", &problem.acceptance_unit)?;
        let acceptance_certificate_sha256 = make_cstr(
            "acceptance_certificate_sha256",
            &problem.acceptance_certificate_sha256,
        )?;
        let exchange_term_digest = problem
            .exchange_term_digest
            .as_deref()
            .map(|v| make_cstr("exchange_term_digest", v))
            .transpose()?;
        let field_term_digest = problem
            .field_term_digest
            .as_deref()
            .map(|v| make_cstr("field_term_digest", v))
            .transpose()?;
        let anisotropy_term_digest = problem
            .anisotropy_term_digest
            .as_deref()
            .map(|v| make_cstr("anisotropy_term_digest", v))
            .transpose()?;
        let demag_term_digest = problem
            .demag_term_digest
            .as_deref()
            .map(|v| make_cstr("demag_term_digest", v))
            .transpose()?;
        let operator_input_digest =
            make_cstr("operator_input_digest", &problem.operator_input_digest)?;
        let demag_provider_signature = problem
            .demag_provider_signature
            .as_deref()
            .map(|v| make_cstr("demag_provider_signature", v))
            .transpose()?;
        let target_kind_cstr = make_cstr("target_kind", request.target_kind)?;

        let node_count = problem.mesh.nodes.len() as u64;
        let lin_desc = ffi::FullmagFemModalLinearizationDescriptor {
            abi_version: ffi::FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION,
            reserved0: 0,
            struct_size: std::mem::size_of::<ffi::FullmagFemModalLinearizationDescriptor>() as u64,
            schema_version: c"modal_linearization_descriptor.v1".as_ptr(),
            node_count,
            tangent_dof_count: node_count * 2,
            coordinate_unit: c"m".as_ptr(),
            magnetisation_unit: c"A/m".as_ptr(),
            time_unit: c"s".as_ptr(),
            frequency_unit: c"Hz".as_ptr(),
            angular_frequency_unit: c"rad/s".as_ptr(),
            linearization_state_digest: linearization_state_digest.as_ptr(),
            equilibrium_digest: equilibrium_digest.as_ptr(),
            exchange_term_digest: optional_cstr_ptr(exchange_term_digest.as_ref()),
            field_term_digest: optional_cstr_ptr(field_term_digest.as_ref()),
            anisotropy_term_digest: optional_cstr_ptr(anisotropy_term_digest.as_ref()),
            dmi_term_digest: std::ptr::null(),
            demag_term_digest: optional_cstr_ptr(demag_term_digest.as_ref()),
            operator_input_digest: operator_input_digest.as_ptr(),
            demag_provider_signature: optional_cstr_ptr(demag_provider_signature.as_ref()),
            term_presence_mask: combined_term_mask,
            reserved_contract_flags: 0,
            tangent_frame_xyz: slice_ptr_or_null(&problem.tangent_frame_xyz),
            tangent_frame_xyz_count: problem.tangent_frame_xyz.len() as u64,
            equilibrium_m0_xyz: slice_ptr_or_null(&problem.linearization_m0_xyz),
            equilibrium_m0_xyz_count: problem.linearization_m0_xyz.len() as u64,
            effective_field_h_eff0_xyz: slice_ptr_or_null(&problem.linearization_h_eff0_xyz),
            effective_field_h_eff0_xyz_count: problem.linearization_h_eff0_xyz.len() as u64,
            external_field_h_ext0_xyz: slice_ptr_or_null(&problem.external_field_h_ext0_xyz),
            external_field_h_ext0_xyz_count: problem.external_field_h_ext0_xyz.len() as u64,
            alpha_per_node: slice_ptr_or_null(&problem.alpha_per_node),
            alpha_per_node_count: problem.alpha_per_node.len() as u64,
            uniaxial_axis_xyz: slice_ptr_or_null(&problem.uniaxial_axis_xyz),
            uniaxial_axis_xyz_count: problem.uniaxial_axis_xyz.len() as u64,
            uniaxial_anisotropy_field_a_per_m: slice_ptr_or_null(
                &problem.uniaxial_anisotropy_field_a_per_m,
            ),
            uniaxial_anisotropy_field_count: problem.uniaxial_anisotropy_field_a_per_m.len() as u64,
            saturation_magnetisation_a_per_m: slice_ptr_or_null(
                &problem.saturation_magnetisation_a_per_m,
            ),
            saturation_magnetisation_count: problem.saturation_magnetisation_a_per_m.len() as u64,
            uniform_saturation_magnetisation_a_per_m: problem
                .uniform_saturation_magnetisation_a_per_m,
            exchange_edges: std::ptr::null(),
            exchange_edge_count: 0,
            dmi_elements: std::ptr::null(),
            dmi_element_count: 0,
            dmi_lumped_mass: std::ptr::null(),
            dmi_lumped_mass_count: 0,
            dmi_ms_field: std::ptr::null(),
            dmi_ms_field_count: 0,
            dmi_uniform_ms: 0.0,
        };
        let exchange_mat_view = problem.exchange_stiffness_j_per_m.map(|a_ex| {
            ffi::FullmagFemModalExchangeMaterialView {
                abi_version: ffi::FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION,
                reserved0: 0,
                struct_size: std::mem::size_of::<ffi::FullmagFemModalExchangeMaterialView>() as u64,
                schema_version: c"modal_exchange_material_view.v1".as_ptr(),
                material_kind: ffi::FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX,
                reserved1: 0,
                exchange_stiffness_j_per_m: a_ex,
            }
        });
        let shared_payload = ffi::FullmagFemModalSharedDomainPayload {
            abi_version: ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::FullmagFemModalSharedDomainPayload>() as u32,
            mesh: &mesh_desc,
            equilibrium_m0_xyz: slice_ptr_or_null(&problem.equilibrium_m0_xyz),
            equilibrium_m0_xyz_count: problem.equilibrium_m0_xyz.len() as u64,
            saturation_magnetisation_a_per_m: slice_ptr_or_null(
                &problem.saturation_magnetisation_a_per_m,
            ),
            saturation_magnetisation_count: problem.saturation_magnetisation_a_per_m.len() as u64,
            uniform_saturation_magnetisation_a_per_m: problem
                .uniform_saturation_magnetisation_a_per_m,
            gamma0_m_per_a_s: problem.gamma0_m_per_a_s,
            magnetic_a_qq_csr: ffi::FullmagFemCsrMatrixView {
                row_count: 0,
                column_count: 0,
                row_offsets: std::ptr::null(),
                row_offsets_len: 0,
                column_indices: std::ptr::null(),
                column_indices_len: 0,
                values: std::ptr::null(),
                values_len: 0,
            },
            scalar_reduced_node: slice_ptr_or_null(&problem.scalar_reduced_node),
            scalar_reduced_node_count: problem.scalar_reduced_node_count,
            magnetic_reduced_node: slice_ptr_or_null(&problem.magnetic_reduced_node),
            magnetic_reduced_node_count: problem.magnetic_reduced_node_count,
            magnetic_pair_count: problem.magnetic_pair_count,
            airbox_pair_count: problem.airbox_pair_count,
            boundary_kind: boundary_kind.as_ptr(),
            robin_beta: problem.robin_beta,
            boundary_marker: problem.boundary_marker,
            equilibrium_digest: equilibrium_digest.as_ptr(),
            mesh_certificate_digest: mesh_certificate_digest.as_ptr(),
            mesh_certificate_schema: mesh_certificate_schema.as_ptr(),
            linearization_state_digest: linearization_state_digest.as_ptr(),
            linearization_m0_xyz: slice_ptr_or_null(&problem.linearization_m0_xyz),
            linearization_m0_xyz_count: problem.linearization_m0_xyz.len() as u64,
            linearization_h_eff0_xyz: slice_ptr_or_null(&problem.linearization_h_eff0_xyz),
            linearization_h_eff0_xyz_count: problem.linearization_h_eff0_xyz.len() as u64,
            linearization_h_demag0_xyz: slice_ptr_or_null(&problem.linearization_h_demag0_xyz),
            linearization_h_demag0_xyz_count: problem.linearization_h_demag0_xyz.len() as u64,
            linearization_phi0: slice_ptr_or_null(&problem.linearization_phi0),
            linearization_phi0_count: problem.linearization_phi0.len() as u64,
            equilibrium_id: equilibrium_id.as_ptr(),
            mesh_snapshot_id: mesh_snapshot_id.as_ptr(),
            material_snapshot_id: material_snapshot_id.as_ptr(),
            physics_snapshot_id: physics_snapshot_id.as_ptr(),
            boundary_snapshot_id: boundary_snapshot_id.as_ptr(),
            producer_run_id: producer_run_id.as_ptr(),
            equilibrium_content_sha256: equilibrium_content_sha256.as_ptr(),
            demag_model: demag_model.as_ptr(),
            m0_norm_tolerance: problem.m0_norm_tolerance,
            equilibrium_torque_relative_tolerance: 0.0,
            mesh_certificate_map_binding_digest: mesh_certificate_map_binding_digest.as_ptr(),
            boundary_gauge_digest: boundary_gauge_digest.as_ptr(),
            bias_field_sample_index: problem.certificate_binding_v6.bias_field_sample_index,
            bias_field_sample_id: bias_field_sample_id.as_ptr(),
            bias_field_sample_signature: bias_field_sample_signature.as_ptr(),
            magnetic_part_identity: magnetic_part_identity.as_ptr(),
            airbox_part_identity: airbox_part_identity.as_ptr(),
            mesh_generation_identity: mesh_generation_identity.as_ptr(),
            canonical_preimage: canonical_preimage.as_ptr(),
            canonical_preimage_len: problem.canonical_preimage.as_bytes().len() as u64,
            canonical_preimage_sha256: canonical_preimage_sha256.as_ptr(),
            magnetic_class_digest_sha256: magnetic_class_digest_sha256.as_ptr(),
            scalar_class_digest_sha256: scalar_class_digest_sha256.as_ptr(),
            certificate_binding_status: problem.certificate_binding_status,
            certificate_binding_reason: certificate_binding_reason.as_ptr(),
            certificate_binding_v6: &cert_binding_req,
            linearization_descriptor: &lin_desc,
            exchange_material_view: exchange_mat_view
                .as_ref()
                .map_or(std::ptr::null(), |view| view as *const _),
            acceptance_criterion: acceptance_criterion.as_ptr(),
            acceptance_metric_kind: acceptance_metric_kind.as_ptr(),
            acceptance_unit: acceptance_unit.as_ptr(),
            acceptance_metric_value: problem.acceptance_metric_value,
            acceptance_threshold: problem.acceptance_threshold,
            acceptance_certificate_sha256: acceptance_certificate_sha256.as_ptr(),
            interactions_extension: std::ptr::null(),
        };

        let exec_target = match request.execution_target {
            native_fem::NativeModalExecutionTarget::Auto => {
                ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO
            }
            native_fem::NativeModalExecutionTarget::ProductionCpu => {
                ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU
            }
            native_fem::NativeModalExecutionTarget::ProductionGpu => {
                ffi::mtj_eigen::FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU
            }
        };
        let solve_req = ffi::mtj_eigen::FullmagFemModalMtjSolveRequestV1 {
            prefix: ffi::FullmagAbiPrefixV1::new(
                std::mem::size_of::<ffi::mtj_eigen::FullmagFemModalMtjSolveRequestV1>(),
                0,
            ),
            shared_domain_payload: &shared_payload,
            mtj_extension: &ext_ffi,
            target_kind: target_kind_cstr.as_ptr(),
            target_frequency_hz: request.target_frequency_hz,
            frequency_min_hz: request.frequency_min_hz,
            frequency_max_hz: request.frequency_max_hz,
            residual_tolerance: request.residual_tolerance,
            requested_mode_count: request.requested_mode_count,
            max_outer_iterations: request.max_outer_iterations,
            max_linear_iterations: request.max_linear_iterations,
            execution_target: exec_target,
            include_gilbert_damping: i32::from(request.mtj_config.include_gilbert_damping),
            export_eigenvectors: i32::from(request.export_eigenvectors),
            alpha_uniform: request.plan.material.damping,
            gamma0_m_per_a_s: problem.gamma0_m_per_a_s,
            mu0_t_m_a: MU0,
        };

        let mut guard = MtjSolveResultGuard(Default::default());
        let rc = unsafe {
            ffi::mtj_eigen::fullmag_fem_modal_mtj_shared_domain_solve_v1(
                &solve_req,
                &mut guard.0,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK || guard.0.status != ffi::FULLMAG_FEM_OK {
            return Err(RunError {
                message: format!(
                    "native MTJ shared-domain modal solve failed (rc={rc}, status={}): {} [diag={}]",
                    guard.0.status,
                    cstr_from_fixed_buf(&guard.0.error_message),
                    cstr_from_fixed_buf(&guard.0.diagnostics_json),
                ),
            });
        }
        if request.execution_target == native_fem::NativeModalExecutionTarget::ProductionGpu
            && guard.0.cpu_fallback_used != 0
        {
            return Err(RunError {
                message: "MTJ GPU modal solver reported unexpected cpu_fallback_used != 0"
                    .to_string(),
            });
        }

        let n_modes = guard.0.accepted_mode_count as usize;
        let q_dof = guard.0.q_dof_count as usize;
        let mut eigenvalues_per_s = Vec::with_capacity(n_modes);
        let mut omega_rad_s = Vec::with_capacity(n_modes);
        let mut frequency_hz = Vec::with_capacity(n_modes);
        let mut decay_rate_per_s = Vec::with_capacity(n_modes);
        let mut mode_relative_residuals = Vec::with_capacity(n_modes);
        if n_modes > 0 {
            unsafe {
                let re_slice = std::slice::from_raw_parts(guard.0.eigenvalue_real_per_s, n_modes);
                let im_slice =
                    std::slice::from_raw_parts(guard.0.eigenvalue_imag_rad_per_s, n_modes);
                let om_slice = std::slice::from_raw_parts(guard.0.omega_rad_s, n_modes);
                let hz_slice = std::slice::from_raw_parts(guard.0.frequency_hz, n_modes);
                let dec_slice = std::slice::from_raw_parts(guard.0.decay_rate_per_s, n_modes);
                let res_slice =
                    std::slice::from_raw_parts(guard.0.mode_relative_residuals, n_modes);
                for i in 0..n_modes {
                    eigenvalues_per_s.push(Complex64::new(re_slice[i], im_slice[i]));
                    omega_rad_s.push(om_slice[i]);
                    frequency_hz.push(hz_slice[i]);
                    decay_rate_per_s.push(dec_slice[i]);
                    mode_relative_residuals.push(res_slice[i]);
                }
            }
        }
        let vec_len = guard.0.mode_q_real_imag_len as usize;
        let mode_q_real_imag = if !guard.0.mode_q_real_imag.is_null() && vec_len > 0 {
            unsafe { std::slice::from_raw_parts(guard.0.mode_q_real_imag, vec_len) }.to_vec()
        } else {
            Vec::new()
        };

        Ok(ModalMtjSolveOutput {
            is_non_hermitian: guard.0.is_non_hermitian != 0,
            used_cudss_mtype_general: guard.0.used_cudss_mtype_general != 0,
            used_cudss_mtype_hermitian: guard.0.used_cudss_mtype_hermitian != 0,
            cpu_fallback_used: guard.0.cpu_fallback_used != 0,
            cudss_matrix_type_code: guard.0.cudss_matrix_type_code,
            cudss_matrix_view_code: guard.0.cudss_matrix_view_code,
            q_dof_count: q_dof,
            phi_dof_count: guard.0.phi_dof_count as usize,
            relative_residual: guard.0.relative_residual,
            magnetic_block_backward_error: guard.0.magnetic_block_backward_error,
            poisson_block_backward_error: guard.0.poisson_block_backward_error,
            slepc_reported_backward_error: guard.0.slepc_reported_backward_error,
            eigenvalues_per_s,
            omega_rad_s,
            frequency_hz,
            decay_rate_per_s,
            mode_relative_residuals,
            mode_q_real_imag,
            stop_reason: cstr_from_fixed_buf(&guard.0.stop_reason),
            solver_adapter: cstr_from_fixed_buf(&guard.0.solver_adapter),
            diagnostics_json: cstr_from_fixed_buf(&guard.0.diagnostics_json),
        })
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[allow(unused_imports)]
pub(crate) use mtj_ffi_bridge::{solve_shared_domain_mtj_modal_eigen, OwnedModalMtjExtensionV1};

#[cfg(test)]
mod mtj_eigen_extension_tests {
    use super::*;

    fn sample_mtj_interfaces(topology: &MeshTopology) -> fullmag_ir::ResolvedFemMtjInterfacesIR {
        let mag_node = topology
            .magnetic_node_volumes
            .iter()
            .position(|&v| v > 0.0)
            .expect("fixture has at least one magnetic node") as u32;
        let ms_field = topology
            .magnetic_element_mask
            .iter()
            .map(|&is_mag| if is_mag { 8.0e5 } else { 0.0 })
            .collect();
        let a_field = topology
            .magnetic_element_mask
            .iter()
            .map(|&is_mag| if is_mag { 1.3e-11 } else { 0.0 })
            .collect();
        fullmag_ir::ResolvedFemMtjInterfacesIR {
            interlayer_couplings: vec![fullmag_ir::ResolvedFemInterlayerCouplingIR {
                local_samples: Vec::new(),
                spacer: None,
                coupling_id: "rkky_ru".to_string(),
                marker_name: "rkky_marker".to_string(),
                minus_object_id: "pl".to_string(),
                plus_object_id: "rl".to_string(),
                minus_body_marker: 1,
                plus_body_marker: 2,
                unit_normal: [0.0, 0.0, 1.0],
                minus_facet_nodes: vec![[mag_node, mag_node, mag_node]],
                plus_facet_nodes: vec![[mag_node, mag_node, mag_node]],
                facet_areas_m2: vec![1.0e-18],
                j1_j_per_m2: -7.0e-4,
                j2_j_per_m2: 0.0,
                interface_topology_digest: "sha256:rkky".to_string(),
            }],
            exchange_bias_interfaces: vec![fullmag_ir::ResolvedFemExchangeBiasIR {
                id: "eb_pl".to_string(),
                marker_name: "eb_marker".to_string(),
                target_object_id: "pl".to_string(),
                target_body_marker: 1,
                facet_nodes: vec![[mag_node, mag_node, mag_node]],
                facet_areas_m2: vec![1.0e-18],
                j_eb_j_per_m2: 1.0e-3,
                k_rot_j_per_m2: 0.0,
                direction_unit: [0.0, 1.0, 0.0],
                interface_topology_digest: "sha256:eb".to_string(),
            }],
            interfacial_anisotropies: vec![fullmag_ir::ResolvedFemInterfacialAnisotropyIR {
                id: "ipma_fl".to_string(),
                marker_name: "ipma_marker".to_string(),
                target_object_id: "fl".to_string(),
                target_body_marker: 3,
                facet_nodes: vec![[mag_node, mag_node, mag_node]],
                facet_areas_m2: vec![1.0e-18],
                k_s_j_per_m2: 1.2e-3,
                vcma_xi_j_per_v_m: 3.0e-14,
                barrier_thickness_m: Some(1.0e-9),
                prescribed_delta_phi_v: Some(0.5),
                tunnel_barrier_id: Some("mgo".to_string()),
                normal_unit: [0.0, 0.0, 1.0],
                interface_topology_digest: "sha256:ipma".to_string(),
            }],
            ms_element_field: Some(ms_field),
            a_element_field: Some(a_field),
            use_consistent_mass: Some(false),
            tunnel_transport: None,
        }
    }

    #[test]
    fn mtj_term_flags_and_signatures_preserve_baseline_and_bind_changes() {
        let mut plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        assert_eq!(mtj_term_presence_mask(None, false), 0);
        assert!(shared_domain_mtj_interfaces_signature(&plan).unwrap().is_none());

        let topology = MeshTopology::from_ir(&plan.mesh).expect("fixture topology is valid");
        let mtj = sample_mtj_interfaces(&topology);
        plan.mtj_interfaces = Some(mtj);
        let (mask, sig_a) = shared_domain_mtj_interfaces_signature(&plan)
            .unwrap()
            .expect("MTJ signature should be populated");
        assert_eq!(
            mask,
            MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE
                | MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS
                | MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY
        );
        assert_eq!(
            mtj_term_presence_mask(plan.mtj_interfaces.as_ref(), true),
            mask | MODAL_LINEARIZATION_TERM_LINEARIZED_STT
        );
        validate_shared_domain_mtj_interfaces(&plan, &topology)
            .expect("valid MTJ interfaces should pass validation");

        plan.mtj_interfaces.as_mut().unwrap().interlayer_couplings[0].j1_j_per_m2 = -9.0e-4;
        let (_, sig_b) = shared_domain_mtj_interfaces_signature(&plan)
            .unwrap()
            .expect("updated MTJ signature should be populated");
        assert_ne!(sig_a, sig_b);
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn mtj_iec_quadrature_carrier_preserves_local_and_scalar_facets() {
        let mut plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        let topology = MeshTopology::from_ir(&plan.mesh).expect("fixture topology is valid");
        let mut mtj = sample_mtj_interfaces(&topology);
        let scalar = mtj.interlayer_couplings[0].clone();
        let mapped = &mut mtj.interlayer_couplings[0];
        mapped.local_samples = (0..6)
            .map(|q| fullmag_ir::IecSampleIR {
                thickness_m: 0.8e-9 + q as f64 * 0.01e-9,
                j1_j_per_m2: -1.0e-3 - q as f64 * 1.0e-4,
                j2_j_per_m2: q as f64 * 1.0e-5,
            })
            .collect();
        mapped.spacer = Some(fullmag_ir::ResolvedIecSpacerIR {
            spatial: Some(fullmag_ir::ResolvedIecMapIR {
                version: "ru_thickness_map.v1".into(),
                interpolation: "bilinear".into(),
                shape_yx: [2, 2],
                series_id: "series".into(),
                stack: "stack".into(),
                source: "source".into(),
                conditions: "conditions".into(),
                temperature_k: None,
                law_sha256: "law".into(),
                map_sha256: "map".into(),
                samples_sha256: "samples".into(),
                sampling: "dunavant6".into(),
                sample_count: 6,
                thickness_range_m: [0.8e-9, 0.85e-9],
                j1_range_j_per_m2: [-1.5e-3, -1.0e-3],
                j2_range_j_per_m2: [0.0, 5.0e-5],
                thickness_uncertainty_m: None,
                j1_bounds_j_per_m2: None,
                j2_bounds_j_per_m2: None,
                clipped_at_domain_boundary: false,
            }),
            table: None,
            object_id: "ru".into(),
            geometry_id: "ru".into(),
            material: "Ru".into(),
            lower_object_id: "pl".into(),
            upper_object_id: "rl".into(),
            z_bounds_m: [0.0, 0.8e-9],
            thickness_m: 0.8e-9,
            active_area_m2: 1.0e-18,
            pair_count: 1,
            prism_count: 1,
        });
        mtj.interlayer_couplings.push(scalar);
        plan.mtj_interfaces = Some(mtj);
        let h_eff0 = vec![0.0; topology.n_nodes * 3];
        let config = ModalMtjEigenExtensionConfig {
            h_eff0_excludes_surface: true,
            use_lumped_mass: true,
            ..Default::default()
        };
        let owned = mtj_ffi_bridge::OwnedModalMtjExtensionV1::from_inputs(
            &plan, &topology, &h_eff0, &config,
        ).expect("valid mapped and scalar IEC");
        let ext = owned.as_ffi();
        assert_ne!(ext.mtj_flags & MODAL_MTJ_FLAG_IEC_QUADRATURE, 0);
        assert_eq!(ext.rkky_facet_pair_count, 12);
        // The owned extension keeps the backing records alive.
        let pairs = unsafe { std::slice::from_raw_parts(ext.rkky_facet_pairs, 12) };
        for q in 0..6 {
            assert_eq!(pairs[q].j1_j_per_m2, -1.0e-3 - q as f64 * 1.0e-4);
            assert_eq!(pairs[q].j2_j_per_m2, q as f64 * 1.0e-5);
            assert_eq!(pairs[6 + q].j1_j_per_m2, -7.0e-4);
            assert_eq!(pairs[6 + q].j2_j_per_m2, 0.0);
        }
        plan.mtj_interfaces.as_mut().unwrap().interlayer_couplings[0].local_samples.pop();
        assert!(validate_shared_domain_mtj_interfaces(&plan, &topology).is_err());
    }

    #[test]
    fn mtj_extension_enforces_double_counting_guard_and_non_hermitian_flags() {
        let mut plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        let topology = MeshTopology::from_ir(&plan.mesh).expect("fixture topology is valid");
        plan.mtj_interfaces = Some(sample_mtj_interfaces(&topology));
        let h_eff0 = vec![0.0_f64; topology.n_nodes * 3];

        let err = validate_modal_mtj_extension_inputs(
            &plan,
            &topology,
            &h_eff0,
            &ModalMtjEigenExtensionConfig::default(),
        )
        .expect_err("must reject missing volume_only_h_eff0_xyz when surface facets exist");
        assert!(err.message.contains("mtj_surface_double_counting_risk"));

        let mag_node = topology
            .magnetic_node_volumes
            .iter()
            .position(|&v| v > 0.0)
            .unwrap() as u32;
        let mut cfg = ModalMtjEigenExtensionConfig {
            volume_only_h_eff0_xyz: Some(h_eff0.clone()),
            h_eff0_excludes_surface: false,
            include_gilbert_damping: false,
            require_cudss_general: true,
            use_lumped_mass: false,
            stt_facets: vec![ModalMtjSttFacetSpec {
                fl_nodes: [mag_node, mag_node, mag_node],
                rl_nodes: [mag_node, mag_node, mag_node],
                fl_active: true,
                rl_active: false,
                fl_receives_torque: true,
                rl_receives_torque: false,
                area_m2: 1.0e-18,
                tau_fl_j_per_m2: 0.0,
                tau_dl_j_per_m2: 1.2e-5,
                dtau_fl_dc0_j_per_m2: 0.0,
                dtau_dl_dc0_j_per_m2: 0.0,
                fl_equilibrium_m0_xyz: [0.0, 0.0, 1.0],
                rl_equilibrium_m0_xyz: [0.0, -1.0, 0.0],
            }],
        };
        let (term_mask, mtj_flags, digest) =
            validate_modal_mtj_extension_inputs(&plan, &topology, &h_eff0, &cfg)
                .expect("explicit volume_only_h_eff0_xyz + DL-STT should validate");
        assert_ne!(term_mask & MODAL_LINEARIZATION_TERM_LINEARIZED_STT, 0);
        assert_eq!(mtj_flags & (1 << 1), 1 << 1); // INCLUDE_DL_STT
        assert_eq!(mtj_flags & (1 << 4), 1 << 4); // NON_HERMITIAN
        assert_eq!(mtj_flags & (1 << 5), 1 << 5); // REQUIRE_CUDSS_GENERAL
        assert_eq!(mtj_flags & MODAL_MTJ_FLAG_LUMPED_MASS, 0);
        assert!(is_sha256_digest(&digest));

        cfg.use_lumped_mass = true;
        let (_, lumped_flags, lumped_digest) =
            validate_modal_mtj_extension_inputs(&plan, &topology, &h_eff0, &cfg)
                .expect("lumped mass flag should validate");
        assert_eq!(
            lumped_flags & MODAL_MTJ_FLAG_LUMPED_MASS,
            MODAL_MTJ_FLAG_LUMPED_MASS
        );
        assert_ne!(lumped_digest, digest);
    }

    #[test]
    fn mtj_vcma_missing_barrier_thickness_rejected() {
        let mut plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        let topology = MeshTopology::from_ir(&plan.mesh).expect("fixture topology is valid");
        let mut mtj = sample_mtj_interfaces(&topology);
        mtj.interfacial_anisotropies[0].barrier_thickness_m = None;
        plan.mtj_interfaces = Some(mtj);
        let err = validate_shared_domain_mtj_interfaces(&plan, &topology)
            .expect_err("VCMA with non-zero bias and missing thickness must fail closed");
        assert!(err.message.contains("barrier_thickness_m"));
    }
}
