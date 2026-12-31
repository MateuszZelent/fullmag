use fullmag_ir::{FemEigenPlanIR, FemPlanIR};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::types::RunError;

const EQUILIBRIUM_MATERIAL_PREIMAGE_V1: &str = "EquilibriumMaterialSignaturePreimage.v1";
const EQUILIBRIUM_MATERIAL_PREIMAGE_V2: &str = "EquilibriumMaterialSignaturePreimage.v2";
const EQUILIBRIUM_MATERIAL_PREIMAGE_V3: &str = "EquilibriumMaterialSignaturePreimage.v3";
const EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V1: &str = "EquilibriumStaticPhysicsSignaturePreimage.v1";
const EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V2: &str = "EquilibriumStaticPhysicsSignaturePreimage.v2";
const EQUILIBRIUM_BOUNDARY_PREIMAGE_V1: &str = "EquilibriumBoundarySignaturePreimage.v1";
const MODAL_OPERATOR_PREIMAGE_V1: &str = "ModalOperatorSignaturePreimage.v1";
const MODAL_DYNAMIC_BOUNDARY_PREIMAGE_V1: &str = "ModalDynamicBoundarySignaturePreimage.v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct EquilibriumMaterialSignaturePreimageV1 {
    schema_version: String,
    saturation_magnetisation_a_per_m: f64,
    exchange_stiffness_j_per_m: f64,
    saturation_magnetisation_field_a_per_m: Option<Vec<f64>>,
    exchange_stiffness_field_j_per_m: Option<Vec<f64>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
struct EquilibriumMaterialSignaturePreimageV2 {
    #[serde(flatten)]
    material: EquilibriumMaterialSignaturePreimageV1,
    uniaxial_anisotropy_j_per_m3: f64,
    canonical_uniaxial_axis: [f64; 3],
}

/// Strict replay-only V2 decoder.
///
/// The producer keeps the flattened representation above so the historical
/// byte stream remains unchanged.  Replay uses a separate explicit type:
/// `deny_unknown_fields` and `flatten` are a poor combination for a decoder,
/// while replay must reject a mixed V1/V2 payload before hashing it.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct EquilibriumMaterialSignatureReplayV2 {
    schema_version: String,
    saturation_magnetisation_a_per_m: f64,
    exchange_stiffness_j_per_m: f64,
    saturation_magnetisation_field_a_per_m: Option<Vec<f64>>,
    exchange_stiffness_field_j_per_m: Option<Vec<f64>>,
    uniaxial_anisotropy_j_per_m3: f64,
    canonical_uniaxial_axis: [f64; 3],
}

/// V3 material identity preimage covering all C-2 conservative material terms:
/// spatial Ms/Aex, Ku1/Ku2 + nodal Ku fields, Kc1..3 + nodal Kc fields + cubic
/// axes, and material-level interfacial/bulk DMI + nodal DMI fields.
/// Historical V1 (no Ku) and V2 (constant Ku1 + uniform Ms) continue to emit
/// byte-identical V1/V2 preimages.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct EquilibriumMaterialSignaturePreimageV3 {
    schema_version: String,
    saturation_magnetisation_a_per_m: f64,
    exchange_stiffness_j_per_m: f64,
    saturation_magnetisation_field_a_per_m: Option<Vec<f64>>,
    exchange_stiffness_field_j_per_m: Option<Vec<f64>>,
    uniaxial_anisotropy_j_per_m3: Option<f64>,
    uniaxial_anisotropy_k2_j_per_m3: Option<f64>,
    canonical_uniaxial_axis: Option<[f64; 3]>,
    ku_field_j_per_m3: Option<Vec<f64>>,
    ku2_field_j_per_m3: Option<Vec<f64>>,
    cubic_anisotropy_kc1_j_per_m3: Option<f64>,
    cubic_anisotropy_kc2_j_per_m3: Option<f64>,
    cubic_anisotropy_kc3_j_per_m3: Option<f64>,
    canonical_cubic_axis1: Option<[f64; 3]>,
    canonical_cubic_axis2: Option<[f64; 3]>,
    kc1_field_j_per_m3: Option<Vec<f64>>,
    kc2_field_j_per_m3: Option<Vec<f64>>,
    kc3_field_j_per_m3: Option<Vec<f64>>,
    interfacial_dmi_j_per_m2: Option<f64>,
    bulk_dmi_j_per_m2: Option<f64>,
    dind_field_j_per_m2: Option<Vec<f64>>,
    dbulk_field_j_per_m2: Option<Vec<f64>>,
}

fn canonicalize_scalar(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

fn canonicalize_unit_axis_rank1(axis: [f64; 3], label: &str) -> Result<[f64; 3], RunError> {
    if axis.iter().any(|value| !value.is_finite()) {
        return Err(unsupported_source_identity(&format!(
            "{label} must be finite"
        )));
    }
    let scale = axis.iter().fold(0.0_f64, |value, component| value.max(component.abs()));
    if scale == 0.0 {
        return Err(unsupported_source_identity(&format!(
            "{label} must be nonzero"
        )));
    }
    let scaled = axis.map(|component| component / scale);
    let norm = scaled[0].hypot(scaled[1]).hypot(scaled[2]);
    let orientation = scaled.iter().find(|component| **component != 0.0).unwrap().signum();
    Ok(scaled.map(|component| canonicalize_scalar(orientation * component / norm)))
}

fn canonicalize_directed_unit_vector(vector: [f64; 3], label: &str) -> Result<[f64; 3], RunError> {
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(unsupported_source_identity(&format!(
            "{label} must be finite"
        )));
    }
    let scale = vector.iter().fold(0.0_f64, |value, component| value.max(component.abs()));
    if scale == 0.0 {
        return Err(unsupported_source_identity(&format!(
            "{label} must be nonzero"
        )));
    }
    let scaled = vector.map(|component| component / scale);
    let norm = scaled[0].hypot(scaled[1]).hypot(scaled[2]);
    Ok(scaled.map(|component| canonicalize_scalar(component / norm)))
}

fn canonicalize_cubic_axes(
    axis1: Option<[f64; 3]>,
    axis2: Option<[f64; 3]>,
) -> Result<([f64; 3], [f64; 3]), RunError> {
    let c1 = canonicalize_unit_axis_rank1(axis1.unwrap_or([1.0, 0.0, 0.0]), "cubic axis1")?;
    let raw2 = axis2.unwrap_or([0.0, 1.0, 0.0]);
    if raw2.iter().any(|value| !value.is_finite()) {
        return Err(unsupported_source_identity("cubic axis2 must be finite"));
    }
    let scale2 = raw2.iter().fold(0.0_f64, |value, component| value.max(component.abs()));
    if scale2 == 0.0 {
        return Err(unsupported_source_identity("cubic axis2 must be nonzero"));
    }
    let scaled2 = raw2.map(|component| component / scale2);
    let dot = c1[0] * scaled2[0] + c1[1] * scaled2[1] + c1[2] * scaled2[2];
    let ortho2 = [
        scaled2[0] - dot * c1[0],
        scaled2[1] - dot * c1[1],
        scaled2[2] - dot * c1[2],
    ];
    let ortho_norm = ortho2[0].hypot(ortho2[1]).hypot(ortho2[2]);
    if !ortho_norm.is_finite() || ortho_norm <= 1.0e-12 {
        return Err(unsupported_source_identity(
            "cubic axis2 must not be collinear with cubic axis1",
        ));
    }
    let c2 = canonicalize_unit_axis_rank1(ortho2, "cubic axis2")?;
    Ok((c1, c2))
}

fn canonicalize_nonzero_scalar(value: Option<f64>, label: &str) -> Result<Option<f64>, RunError> {
    match value {
        None => Ok(None),
        Some(v) => {
            if !v.is_finite() {
                return Err(unsupported_source_identity(&format!(
                    "{label} must be finite"
                )));
            }
            Ok((v != 0.0).then_some(canonicalize_scalar(v)))
        }
    }
}

fn canonicalize_nonzero_field(
    values: Option<&[f64]>,
    label: &str,
) -> Result<Option<Vec<f64>>, RunError> {
    let Some(values) = values else {
        return Ok(None);
    };
    if values.iter().any(|v| !v.is_finite()) {
        return Err(unsupported_source_identity(&format!(
            "{label} must be finite"
        )));
    }
    if values.iter().all(|&v| v == 0.0) {
        return Ok(None);
    }
    Ok(Some(
        values.iter().map(|&v| canonicalize_scalar(v)).collect(),
    ))
}

fn material_has_extended_c2_terms(material: &fullmag_ir::MaterialIR) -> bool {
    (material.uniaxial_anisotropy.is_some_and(|v| v != 0.0) && material.ms_field.is_some())
        || [
            material.uniaxial_anisotropy_k2,
            material.cubic_anisotropy_kc1,
            material.cubic_anisotropy_kc2,
            material.cubic_anisotropy_kc3,
            material.interfacial_dmi,
            material.bulk_dmi,
        ]
        .into_iter()
        .flatten()
        .any(|value| value != 0.0)
        || [
            &material.ku_field,
            &material.ku2_field,
            &material.kc1_field,
            &material.kc2_field,
            &material.kc3_field,
            &material.dind_field,
            &material.dbulk_field,
        ]
        .into_iter()
        .flatten()
        .flatten()
        .any(|&value| value != 0.0)
}

/// One normalization owner for equilibrium identity and native Ku transport.
/// The axis is a rank-one direction: u and -u describe identical energies.
pub(super) fn constant_uniaxial_descriptor(
    material: &fullmag_ir::MaterialIR,
) -> Result<Option<(f64, [f64; 3])>, RunError> {
    let Some(ku) = material.uniaxial_anisotropy else {
        return Ok(None);
    };
    // A zero coefficient has no field and does not require uniform Ms.
    // Retain the historical V2 descriptor for already legal uniform-Ms zero
    // inputs so their published material-signature bytes remain unchanged.
    if ku == 0.0
        && (material.ms_field.is_some()
            || material.anisotropy_axis.is_some_and(|axis| axis.iter().all(|value| *value == 0.0)))
    {
        return Ok(None);
    }
    if !ku.is_finite() || !material.saturation_magnetisation.is_finite()
        || material.saturation_magnetisation <= 0.0 || material.ms_field.is_some()
    {
        return Err(unsupported_source_identity(
            "constant Ku requires finite Ku and uniform positive Ms",
        ));
    }
    let axis = material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
    if axis.iter().any(|value| !value.is_finite()) {
        return Err(unsupported_source_identity("uniaxial axis must be finite"));
    }
    // Scale before normalization to avoid overflow and underflow for finite axes.
    let scale = axis.iter().fold(0.0_f64, |value, component| value.max(component.abs()));
    if scale == 0.0 {
        return Err(unsupported_source_identity("uniaxial axis must be nonzero"));
    }
    let scaled = axis.map(|component| component / scale);
    let norm = scaled[0].hypot(scaled[1]).hypot(scaled[2]);
    let orientation = scaled.iter().find(|component| **component != 0.0).unwrap().signum();
    let canonical_axis = scaled.map(|component| {
        let value = orientation * component / norm;
        if value == 0.0 { 0.0 } else { value }
    });
    Ok(Some((if ku == 0.0 { 0.0 } else { ku }, canonical_axis)))
}

pub(super) fn equilibrium_material_signature(
    material: &fullmag_ir::MaterialIR,
) -> Result<String, RunError> {
    equilibrium_material_signature_and_preimage(material).map(|(digest, _)| digest)
}

fn equilibrium_material_signature_and_preimage(
    material: &fullmag_ir::MaterialIR,
) -> Result<(String, String), RunError> {
    validate_supported_material(material, "material")?;
    if !material_has_extended_c2_terms(material) {
        let uniaxial = constant_uniaxial_descriptor(material)?;
        let mut preimage = EquilibriumMaterialSignaturePreimageV1 {
            schema_version: EQUILIBRIUM_MATERIAL_PREIMAGE_V1.to_string(),
            saturation_magnetisation_a_per_m: material.saturation_magnetisation,
            exchange_stiffness_j_per_m: material.exchange_stiffness,
            saturation_magnetisation_field_a_per_m: material.ms_field.clone(),
            exchange_stiffness_field_j_per_m: material.a_field.clone(),
        };
        if let Some((ku, axis)) = uniaxial {
            preimage.schema_version = EQUILIBRIUM_MATERIAL_PREIMAGE_V2.to_string();
            return signature_digest_and_preimage(
                EQUILIBRIUM_MATERIAL_PREIMAGE_V2,
                &EquilibriumMaterialSignaturePreimageV2 {
                    material: preimage,
                    uniaxial_anisotropy_j_per_m3: ku,
                    canonical_uniaxial_axis: axis,
                },
            );
        }
        return signature_digest_and_preimage(EQUILIBRIUM_MATERIAL_PREIMAGE_V1, &preimage);
    }

    let ku1 = canonicalize_nonzero_scalar(material.uniaxial_anisotropy, "Ku1")?;
    let ku2 = canonicalize_nonzero_scalar(material.uniaxial_anisotropy_k2, "Ku2")?;
    let ku_field = canonicalize_nonzero_field(material.ku_field.as_deref(), "ku_field")?;
    let ku2_field = canonicalize_nonzero_field(material.ku2_field.as_deref(), "ku2_field")?;
    let has_uniaxial = ku1.is_some() || ku2.is_some() || ku_field.is_some() || ku2_field.is_some();
    let canonical_uniaxial_axis = if has_uniaxial {
        Some(canonicalize_unit_axis_rank1(
            material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
            "uniaxial axis",
        )?)
    } else {
        None
    };

    let kc1 = canonicalize_nonzero_scalar(material.cubic_anisotropy_kc1, "Kc1")?;
    let kc2 = canonicalize_nonzero_scalar(material.cubic_anisotropy_kc2, "Kc2")?;
    let kc3 = canonicalize_nonzero_scalar(material.cubic_anisotropy_kc3, "Kc3")?;
    let kc1_field = canonicalize_nonzero_field(material.kc1_field.as_deref(), "kc1_field")?;
    let kc2_field = canonicalize_nonzero_field(material.kc2_field.as_deref(), "kc2_field")?;
    let kc3_field = canonicalize_nonzero_field(material.kc3_field.as_deref(), "kc3_field")?;
    let has_cubic = kc1.is_some()
        || kc2.is_some()
        || kc3.is_some()
        || kc1_field.is_some()
        || kc2_field.is_some()
        || kc3_field.is_some();
    let (canonical_cubic_axis1, canonical_cubic_axis2) = if has_cubic {
        let (c1, c2) = canonicalize_cubic_axes(
            material.cubic_anisotropy_axis1,
            material.cubic_anisotropy_axis2,
        )?;
        (Some(c1), Some(c2))
    } else {
        (None, None)
    };

    let interfacial_dmi = canonicalize_nonzero_scalar(material.interfacial_dmi, "interfacial_dmi")?;
    let bulk_dmi = canonicalize_nonzero_scalar(material.bulk_dmi, "bulk_dmi")?;
    let dind_field = canonicalize_nonzero_field(material.dind_field.as_deref(), "dind_field")?;
    let dbulk_field = canonicalize_nonzero_field(material.dbulk_field.as_deref(), "dbulk_field")?;

    let preimage_v3 = EquilibriumMaterialSignaturePreimageV3 {
        schema_version: EQUILIBRIUM_MATERIAL_PREIMAGE_V3.to_string(),
        saturation_magnetisation_a_per_m: canonicalize_scalar(material.saturation_magnetisation),
        exchange_stiffness_j_per_m: canonicalize_scalar(material.exchange_stiffness),
        saturation_magnetisation_field_a_per_m: material
            .ms_field
            .as_ref()
            .map(|values| values.iter().map(|&v| canonicalize_scalar(v)).collect()),
        exchange_stiffness_field_j_per_m: material
            .a_field
            .as_ref()
            .map(|values| values.iter().map(|&v| canonicalize_scalar(v)).collect()),
        uniaxial_anisotropy_j_per_m3: ku1,
        uniaxial_anisotropy_k2_j_per_m3: ku2,
        canonical_uniaxial_axis,
        ku_field_j_per_m3: ku_field,
        ku2_field_j_per_m3: ku2_field,
        cubic_anisotropy_kc1_j_per_m3: kc1,
        cubic_anisotropy_kc2_j_per_m3: kc2,
        cubic_anisotropy_kc3_j_per_m3: kc3,
        canonical_cubic_axis1,
        canonical_cubic_axis2,
        kc1_field_j_per_m3: kc1_field,
        kc2_field_j_per_m3: kc2_field,
        kc3_field_j_per_m3: kc3_field,
        interfacial_dmi_j_per_m2: interfacial_dmi,
        bulk_dmi_j_per_m2: bulk_dmi,
        dind_field_j_per_m2: dind_field,
        dbulk_field_j_per_m2: dbulk_field,
    };
    signature_digest_and_preimage(EQUILIBRIUM_MATERIAL_PREIMAGE_V3, &preimage_v3)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct EquilibriumStaticPhysicsSignaturePreimageV1 {
    schema_version: String,
    enable_exchange: bool,
    enable_demag: bool,
    external_field_a_per_m: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mtj_interfaces_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct EquilibriumStaticPhysicsSignaturePreimageV2 {
    schema_version: String,
    enable_exchange: bool,
    enable_demag: bool,
    external_field_a_per_m: Option<[f64; 3]>,
    interfacial_dmi_j_per_m2: Option<f64>,
    bulk_dmi_j_per_m2: Option<f64>,
    dmi_interface_normal: Option<[f64; 3]>,
    dind_field_j_per_m2: Option<Vec<f64>>,
    dbulk_field_j_per_m2: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mtj_interfaces_signature: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn equilibrium_static_physics_signature_and_preimage(
    enable_exchange: bool,
    enable_demag: bool,
    external_field_a_per_m: Option<[f64; 3]>,
    plan_interfacial_dmi: Option<f64>,
    plan_bulk_dmi: Option<f64>,
    plan_dmi_interface_normal: Option<[f64; 3]>,
    plan_dind_field: Option<&[f64]>,
    plan_dbulk_field: Option<&[f64]>,
    material: &fullmag_ir::MaterialIR,
    mtj_interfaces_signature: Option<String>,
) -> Result<(String, String), RunError> {
    let interfacial_dmi = canonicalize_nonzero_scalar(
        plan_interfacial_dmi.or(material.interfacial_dmi),
        "interfacial_dmi",
    )?;
    let bulk_dmi =
        canonicalize_nonzero_scalar(plan_bulk_dmi.or(material.bulk_dmi), "bulk_dmi")?;
    let dind_field = canonicalize_nonzero_field(
        plan_dind_field.or(material.dind_field.as_deref()),
        "dind_field",
    )?;
    let dbulk_field = canonicalize_nonzero_field(
        plan_dbulk_field.or(material.dbulk_field.as_deref()),
        "dbulk_field",
    )?;
    if interfacial_dmi.is_none()
        && bulk_dmi.is_none()
        && dind_field.is_none()
        && dbulk_field.is_none()
    {
        return signature_digest_and_preimage(
            EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V1,
            &EquilibriumStaticPhysicsSignaturePreimageV1 {
                schema_version: EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V1.to_string(),
                enable_exchange,
                enable_demag,
                external_field_a_per_m,
                mtj_interfaces_signature,
            },
        );
    }
    let has_interfacial = interfacial_dmi.is_some() || dind_field.is_some();
    let dmi_interface_normal = if has_interfacial {
        Some(canonicalize_directed_unit_vector(
            plan_dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]),
            "dmi_interface_normal",
        )?)
    } else {
        None
    };
    signature_digest_and_preimage(
        EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V2,
        &EquilibriumStaticPhysicsSignaturePreimageV2 {
            schema_version: EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V2.to_string(),
            enable_exchange,
            enable_demag,
            external_field_a_per_m,
            interfacial_dmi_j_per_m2: interfacial_dmi,
            bulk_dmi_j_per_m2: bulk_dmi,
            dmi_interface_normal,
            dind_field_j_per_m2: dind_field,
            dbulk_field_j_per_m2: dbulk_field,
            mtj_interfaces_signature,
        },
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct EquilibriumBoundarySignaturePreimageV1 {
    schema_version: String,
    exchange_bc: fullmag_ir::ExchangeBoundaryCondition,
    demag_realization: Option<fullmag_ir::ResolvedFemDemagIR>,
    air_box_config: Option<fullmag_ir::AirBoxConfigIR>,
    periodic_node_pairs: Vec<fullmag_ir::MeshPeriodicNodePairIR>,
    periodic_boundary_pairs: Vec<fullmag_ir::MeshPeriodicBoundaryPairIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModalOperatorSignaturePreimageV1 {
    schema_version: String,
    operator: fullmag_ir::EigenOperatorConfigIR,
    gyromagnetic_ratio_m_per_a_s: f64,
    damping_policy: fullmag_ir::EigenDampingPolicyIR,
    damping: f64,
    damping_field: Option<Vec<f64>>,
    enable_exchange: bool,
    enable_demag: bool,
    interfacial_dmi_j_per_m2: Option<f64>,
    dmi_interface_normal: Option<[f64; 3]>,
    bulk_dmi_j_per_m2: Option<f64>,
    demag_realization: Option<fullmag_ir::ResolvedFemDemagIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModalDynamicBoundarySignaturePreimageV1 {
    schema_version: String,
    spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR,
    k_sampling: Option<fullmag_ir::KSamplingIR>,
    periodic_node_pairs: Vec<fullmag_ir::MeshPeriodicNodePairIR>,
    periodic_boundary_pairs: Vec<fullmag_ir::MeshPeriodicBoundaryPairIR>,
    demag_realization: Option<fullmag_ir::ResolvedFemDemagIR>,
    air_box_config: Option<fullmag_ir::AirBoxConfigIR>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EquilibriumIdentitySignaturesV1 {
    pub(crate) equilibrium_material_signature: String,
    pub(crate) equilibrium_material_preimage_json: String,
    pub(crate) equilibrium_static_physics_signature: String,
    pub(crate) equilibrium_static_physics_preimage_json: String,
    pub(crate) equilibrium_boundary_signature: String,
    pub(crate) equilibrium_boundary_preimage_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModalIdentitySignaturesV1 {
    pub(crate) modal_operator_signature: String,
    pub(crate) modal_operator_preimage_json: String,
    pub(crate) modal_dynamic_boundary_signature: String,
    pub(crate) modal_dynamic_boundary_preimage_json: String,
}

fn mtj_static_physics_signature(
    mtj: Option<&fullmag_ir::ResolvedFemMtjInterfacesIR>,
) -> Result<Option<String>, RunError> {
    let Some(mtj) = mtj else {
        return Ok(None);
    };
    let has_content = !mtj.interlayer_couplings.is_empty()
        || !mtj.exchange_bias_interfaces.is_empty()
        || !mtj.interfacial_anisotropies.is_empty()
        || mtj.ms_element_field.is_some()
        || mtj.a_element_field.is_some();
    if !has_content {
        return Ok(None);
    }
    let mask = crate::fem::eigen_shared_domain::mtj_term_presence_mask(Some(mtj), false);
    let (digest, _) = signature_digest_and_preimage(
        "EquilibriumMtjStaticPhysicsSignature.v1",
        &serde_json::json!({
            "term_presence_mask": mask,
            "ms_element_field": mtj.ms_element_field,
            "a_element_field": mtj.a_element_field,
            "interlayer_couplings": mtj.interlayer_couplings,
            "exchange_bias_interfaces": mtj.exchange_bias_interfaces,
            "interfacial_anisotropies": mtj.interfacial_anisotropies,
        }),
    )?;
    Ok(Some(digest))
}

impl EquilibriumIdentitySignaturesV1 {
    pub(crate) fn from_relax_plan(plan: &FemPlanIR) -> Result<Self, RunError> {
        validate_supported_relax_source(plan)?;
        Self::from_preimages(
            equilibrium_material_signature_and_preimage(&plan.material)?,
            equilibrium_static_physics_signature_and_preimage(
                plan.enable_exchange,
                plan.enable_demag,
                plan.external_field,
                plan.interfacial_dmi,
                plan.bulk_dmi,
                plan.dmi_interface_normal,
                plan.dind_field.as_deref(),
                plan.dbulk_field.as_deref(),
                &plan.material,
                mtj_static_physics_signature(plan.mtj_interfaces.as_ref())?,
            )?,
            EquilibriumBoundarySignaturePreimageV1 {
                schema_version: EQUILIBRIUM_BOUNDARY_PREIMAGE_V1.to_string(),
                exchange_bc: plan.exchange_bc,
                demag_realization: plan.demag_realization,
                air_box_config: plan.air_box_config.clone(),
                periodic_node_pairs: plan.mesh.periodic_node_pairs.clone(),
                periodic_boundary_pairs: plan.mesh.periodic_boundary_pairs.clone(),
            },
        )
    }

    pub(crate) fn from_eigen_plan(plan: &FemEigenPlanIR) -> Result<Self, RunError> {
        validate_supported_material(&plan.material, "target eigen plan")?;
        Self::from_preimages(
            equilibrium_material_signature_and_preimage(&plan.material)?,
            equilibrium_static_physics_signature_and_preimage(
                plan.enable_exchange,
                plan.enable_demag,
                plan.external_field,
                plan.interfacial_dmi,
                plan.bulk_dmi,
                plan.dmi_interface_normal,
                None,
                None,
                &plan.material,
                mtj_static_physics_signature(plan.mtj_interfaces.as_ref())?,
            )?,
            EquilibriumBoundarySignaturePreimageV1 {
                schema_version: EQUILIBRIUM_BOUNDARY_PREIMAGE_V1.to_string(),
                exchange_bc: plan.exchange_bc,
                demag_realization: plan.demag_realization,
                air_box_config: plan.air_box_config.clone(),
                periodic_node_pairs: plan.mesh.periodic_node_pairs.clone(),
                periodic_boundary_pairs: plan.mesh.periodic_boundary_pairs.clone(),
            },
        )
    }

    fn from_preimages(
        material_identity: (String, String),
        static_physics_identity: (String, String),
        boundary: EquilibriumBoundarySignaturePreimageV1,
    ) -> Result<Self, RunError> {
        let (equilibrium_material_signature, equilibrium_material_preimage_json) =
            material_identity;
        let (equilibrium_static_physics_signature, equilibrium_static_physics_preimage_json) =
            static_physics_identity;
        let (equilibrium_boundary_signature, equilibrium_boundary_preimage_json) =
            signature_digest_and_preimage(EQUILIBRIUM_BOUNDARY_PREIMAGE_V1, &boundary)?;
        Ok(Self {
            equilibrium_material_signature,
            equilibrium_material_preimage_json,
            equilibrium_static_physics_signature,
            equilibrium_static_physics_preimage_json,
            equilibrium_boundary_signature,
            equilibrium_boundary_preimage_json,
        })
    }
}

impl ModalIdentitySignaturesV1 {
    pub(crate) fn from_eigen_plan(plan: &FemEigenPlanIR) -> Result<Self, RunError> {
        let operator = ModalOperatorSignaturePreimageV1 {
            schema_version: MODAL_OPERATOR_PREIMAGE_V1.to_string(),
            operator: plan.operator.clone(),
            gyromagnetic_ratio_m_per_a_s: plan.gyromagnetic_ratio,
            damping_policy: plan.damping_policy,
            damping: plan.material.damping,
            damping_field: plan.material.alpha_field.clone(),
            enable_exchange: plan.enable_exchange,
            enable_demag: plan.enable_demag,
            interfacial_dmi_j_per_m2: plan.interfacial_dmi,
            dmi_interface_normal: plan.dmi_interface_normal,
            bulk_dmi_j_per_m2: plan.bulk_dmi,
            demag_realization: plan.demag_realization,
        };
        let dynamic_boundary = ModalDynamicBoundarySignaturePreimageV1 {
            schema_version: MODAL_DYNAMIC_BOUNDARY_PREIMAGE_V1.to_string(),
            spin_wave_bc: plan.spin_wave_bc.clone(),
            k_sampling: plan.k_sampling.clone(),
            periodic_node_pairs: plan.mesh.periodic_node_pairs.clone(),
            periodic_boundary_pairs: plan.mesh.periodic_boundary_pairs.clone(),
            demag_realization: plan.demag_realization,
            air_box_config: plan.air_box_config.clone(),
        };
        let (modal_operator_signature, modal_operator_preimage_json) =
            signature_digest_and_preimage(MODAL_OPERATOR_PREIMAGE_V1, &operator)?;
        let (modal_dynamic_boundary_signature, modal_dynamic_boundary_preimage_json) =
            signature_digest_and_preimage(MODAL_DYNAMIC_BOUNDARY_PREIMAGE_V1, &dynamic_boundary)?;
        Ok(Self {
            modal_operator_signature,
            modal_operator_preimage_json,
            modal_dynamic_boundary_signature,
            modal_dynamic_boundary_preimage_json,
        })
    }
}

pub(crate) fn validate_supported_relax_source(plan: &FemPlanIR) -> Result<(), RunError> {
    validate_supported_material(&plan.material, "source relaxation plan")?;
    let has_mtj_or_v3 = plan.mtj_interfaces.is_some()
        || plan
            .mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
            .is_some();
    let interfacial_dmi = canonicalize_nonzero_scalar(
        plan.interfacial_dmi.or(plan.material.interfacial_dmi),
        "interfacial_dmi",
    )?;
    let _bulk_dmi = canonicalize_nonzero_scalar(
        plan.bulk_dmi.or(plan.material.bulk_dmi),
        "bulk_dmi",
    )?;
    let dind_field = canonicalize_nonzero_field(
        plan.dind_field.as_deref().or(plan.material.dind_field.as_deref()),
        "dind_field",
    )?;
    let _dbulk_field = canonicalize_nonzero_field(
        plan.dbulk_field.as_deref().or(plan.material.dbulk_field.as_deref()),
        "dbulk_field",
    )?;
    if interfacial_dmi.is_some() || dind_field.is_some() {
        canonicalize_directed_unit_vector(
            plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]),
            "dmi_interface_normal",
        )?;
    }
    if plan.rotated_interfacial_dmi.is_some_and(|v| v != 0.0) {
        return Err(unsupported_source_identity(
            "source relaxation plan contains rotated DMI physics outside the certified conservative micromagnetic scope",
        ));
    }
    if plan.llb.is_some() {
        return Err(unsupported_source_identity(
            "source relaxation plan contains the LLB longitudinal field, which the equilibrium signatures do not include",
        ));
    }
    if plan.anisotropy_axis_field.is_some()
        || ((plan.ms_element_field.is_some() || plan.a_element_field.is_some())
            && plan.mtj_interfaces.is_none()
            && plan.use_consistent_mass == Some(true))
        || (!plan.region_materials.is_empty() && !has_mtj_or_v3)
        || !plan.antenna_zeeman_masks.is_empty()
        || !plan.field_drives.is_empty()
        || !plan.mask_field_term_bases.is_empty()
        || !plan.field_drive_geometry_masks.is_empty()
        || !plan.current_modules.is_empty()
        || !plan.spin_transport_plans.is_empty()
        || plan.current_density.is_some()
        || plan.spin_torque_contract.is_some()
        || plan.stt_degree.is_some()
        || plan.stt_beta.is_some()
        || plan.stt_spin_polarization.is_some()
        || plan.stt_lambda.is_some()
        || plan.stt_epsilon_prime.is_some()
        || plan.stt_thickness.is_some()
        || plan.stt_fixed_layer_position.is_some()
        || plan.has_oersted_cylinder
        || plan.oersted_current.is_some()
        || plan.oersted_radius.is_some()
        || plan.oersted_center.is_some()
        || plan.oersted_axis.is_some()
        || plan.oersted_field_xyz.is_some()
        || plan.oersted_realization.is_some()
        || plan.temperature.is_some()
        || plan.thermal_seed_config.is_some()
        || plan.mechanics.is_some()
    {
        return Err(unsupported_source_identity(
            "source relaxation plan contains driven, current, STT/SOT, Oersted, stochastic, mechanical, or unrepresented element-field physics outside the certified conservative micromagnetic scope",
        ));
    }
    Ok(())
}

fn validate_supported_material(
    material: &fullmag_ir::MaterialIR,
    source: &str,
) -> Result<(), RunError> {
    if !material_has_extended_c2_terms(material) {
        constant_uniaxial_descriptor(material)?;
        return Ok(());
    }
    validate_base_material_values(
        material.saturation_magnetisation,
        material.exchange_stiffness,
        material.ms_field.as_deref(),
        material.a_field.as_deref(),
    )
    .map_err(|error| {
        unsupported_source_identity(&format!("{source} has invalid base material: {}", error.message))
    })?;
    let ku1 = canonicalize_nonzero_scalar(material.uniaxial_anisotropy, "Ku1")?;
    let ku2 = canonicalize_nonzero_scalar(material.uniaxial_anisotropy_k2, "Ku2")?;
    let ku_field = canonicalize_nonzero_field(material.ku_field.as_deref(), "ku_field")?;
    let ku2_field = canonicalize_nonzero_field(material.ku2_field.as_deref(), "ku2_field")?;
    if ku1.is_some() || ku2.is_some() || ku_field.is_some() || ku2_field.is_some() {
        canonicalize_unit_axis_rank1(
            material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
            "uniaxial axis",
        )?;
    }
    let kc1 = canonicalize_nonzero_scalar(material.cubic_anisotropy_kc1, "Kc1")?;
    let kc2 = canonicalize_nonzero_scalar(material.cubic_anisotropy_kc2, "Kc2")?;
    let kc3 = canonicalize_nonzero_scalar(material.cubic_anisotropy_kc3, "Kc3")?;
    let kc1_field = canonicalize_nonzero_field(material.kc1_field.as_deref(), "kc1_field")?;
    let kc2_field = canonicalize_nonzero_field(material.kc2_field.as_deref(), "kc2_field")?;
    let kc3_field = canonicalize_nonzero_field(material.kc3_field.as_deref(), "kc3_field")?;
    if kc1.is_some()
        || kc2.is_some()
        || kc3.is_some()
        || kc1_field.is_some()
        || kc2_field.is_some()
        || kc3_field.is_some()
    {
        canonicalize_cubic_axes(
            material.cubic_anisotropy_axis1,
            material.cubic_anisotropy_axis2,
        )?;
    }
    canonicalize_nonzero_scalar(material.interfacial_dmi, "interfacial_dmi")?;
    canonicalize_nonzero_scalar(material.bulk_dmi, "bulk_dmi")?;
    canonicalize_nonzero_field(material.dind_field.as_deref(), "dind_field")?;
    canonicalize_nonzero_field(material.dbulk_field.as_deref(), "dbulk_field")?;
    Ok(())
}

fn unsupported_source_identity(detail: &str) -> RunError {
    RunError {
        message: format!("equilibrium_identity_scope_unsupported: {detail}"),
    }
}

fn signature_digest_and_preimage<T: Serialize>(
    namespace: &str,
    value: &T,
) -> Result<(String, String), RunError> {
    let bytes = serde_json::to_vec(value).map_err(|error| RunError {
        message: format!("equilibrium_identity_serialization_failed: {error}"),
    })?;
    let mut hash = Sha256::new();
    hash.update(namespace.as_bytes());
    hash.update([0]);
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(&bytes);
    let preimage_json = String::from_utf8(bytes).map_err(|error| RunError {
        message: format!("equilibrium_identity_preimage_not_utf8: {error}"),
    })?;
    Ok((format!("sha256:{:x}", hash.finalize()), preimage_json))
}

/// Replay a published equilibrium material preimage without reserializing it.
///
/// The JSON is decoded only to validate the versioned material contract.  The
/// digest is then calculated from the original UTF-8 bytes, including their
/// exact whitespace and number spellings, using the historical namespace,
/// NUL separator, and little-endian byte length framing.  This keeps a
/// published identity bound to the bytes that were actually emitted while
/// still rejecting malformed, mixed-schema, or physically invalid payloads.
pub(super) fn replay_equilibrium_material_signature(
    preimage_json: &str,
    expected_digest: &str,
) -> Result<(), RunError> {
    let actual_digest = equilibrium_material_signature_digest_from_preimage(preimage_json)?;
    if actual_digest != expected_digest {
        return Err(RunError {
            message: format!(
                "equilibrium_identity_preimage_digest_mismatch: expected {expected_digest}, got {actual_digest}"
            ),
        });
    }
    Ok(())
}

fn equilibrium_material_signature_digest_from_preimage(
    preimage_json: &str,
) -> Result<String, RunError> {
    let envelope: serde_json::Value = serde_json::from_str(preimage_json).map_err(|error| {
        RunError {
            message: format!(
                "equilibrium_identity_preimage_deserialization_failed: {error}"
            ),
        }
    })?;
    let schema_version = envelope
        .as_object()
        .and_then(|object| object.get("schema_version"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| RunError {
            message: "equilibrium_identity_preimage_schema_missing_or_not_string".to_string(),
        })?;

    let namespace = match schema_version {
        EQUILIBRIUM_MATERIAL_PREIMAGE_V1 => {
            let value: EquilibriumMaterialSignaturePreimageV1 =
                serde_json::from_str(preimage_json).map_err(|error| RunError {
                    message: format!(
                        "equilibrium_identity_preimage_v1_validation_failed: {error}"
                    ),
                })?;
            validate_material_preimage_v1(&value)?;
            EQUILIBRIUM_MATERIAL_PREIMAGE_V1
        }
        EQUILIBRIUM_MATERIAL_PREIMAGE_V2 => {
            let value: EquilibriumMaterialSignatureReplayV2 =
                serde_json::from_str(preimage_json).map_err(|error| RunError {
                    message: format!(
                        "equilibrium_identity_preimage_v2_validation_failed: {error}"
                    ),
                })?;
            validate_material_preimage_v2(&value)?;
            EQUILIBRIUM_MATERIAL_PREIMAGE_V2
        }
        EQUILIBRIUM_MATERIAL_PREIMAGE_V3 => {
            let value: EquilibriumMaterialSignaturePreimageV3 =
                serde_json::from_str(preimage_json).map_err(|error| RunError {
                    message: format!(
                        "equilibrium_identity_preimage_v3_validation_failed: {error}"
                    ),
                })?;
            validate_material_preimage_v3(&value)?;
            EQUILIBRIUM_MATERIAL_PREIMAGE_V3
        }
        other => {
            return Err(RunError {
                message: format!(
                    "equilibrium_identity_preimage_schema_unsupported: {other}"
                ),
            });
        }
    };

    // `&str` is already valid UTF-8.  Hash its untouched bytes instead of a
    // serde_json reserialization so whitespace and lexical number forms stay
    // part of the published identity.
    let bytes = preimage_json.as_bytes();
    let mut hash = Sha256::new();
    hash.update(namespace.as_bytes());
    hash.update([0]);
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
    Ok(format!("sha256:{:x}", hash.finalize()))
}

fn validate_material_preimage_v1(
    value: &EquilibriumMaterialSignaturePreimageV1,
) -> Result<(), RunError> {
    if value.schema_version != EQUILIBRIUM_MATERIAL_PREIMAGE_V1 {
        return Err(RunError {
            message: format!(
                "equilibrium_identity_preimage_v1_schema_mismatch: {}",
                value.schema_version
            ),
        });
    }
    validate_base_material_values(
        value.saturation_magnetisation_a_per_m,
        value.exchange_stiffness_j_per_m,
        value.saturation_magnetisation_field_a_per_m.as_deref(),
        value.exchange_stiffness_field_j_per_m.as_deref(),
    )
}

fn validate_material_preimage_v2(
    value: &EquilibriumMaterialSignatureReplayV2,
) -> Result<(), RunError> {
    if value.schema_version != EQUILIBRIUM_MATERIAL_PREIMAGE_V2 {
        return Err(RunError {
            message: format!(
                "equilibrium_identity_preimage_v2_schema_mismatch: {}",
                value.schema_version
            ),
        });
    }
    // The constant-Ku source identity is defined only for uniform Ms.  Keep
    // this replay rule aligned with `constant_uniaxial_descriptor`, including
    // the distinction between an absent field and an explicitly empty one.
    if value.saturation_magnetisation_field_a_per_m.is_some() {
        return Err(RunError {
            message:
                "equilibrium_identity_preimage_v2_ms_field_is_not_allowed_for_constant_ku"
                    .to_string(),
        });
    }
    validate_base_material_values(
        value.saturation_magnetisation_a_per_m,
        value.exchange_stiffness_j_per_m,
        value.saturation_magnetisation_field_a_per_m.as_deref(),
        value.exchange_stiffness_field_j_per_m.as_deref(),
    )?;
    if !value.uniaxial_anisotropy_j_per_m3.is_finite()
        || (value.uniaxial_anisotropy_j_per_m3 == 0.0
            && value.uniaxial_anisotropy_j_per_m3.is_sign_negative())
    {
        return Err(RunError {
            message: "equilibrium_identity_preimage_v2_ku_invalid_or_noncanonical".to_string(),
        });
    }
    validate_canonical_uniaxial_axis(&value.canonical_uniaxial_axis)
}

fn validate_material_preimage_v3(
    value: &EquilibriumMaterialSignaturePreimageV3,
) -> Result<(), RunError> {
    if value.schema_version != EQUILIBRIUM_MATERIAL_PREIMAGE_V3 {
        return Err(RunError {
            message: format!(
                "equilibrium_identity_preimage_v3_schema_mismatch: {}",
                value.schema_version
            ),
        });
    }
    validate_base_material_values(
        value.saturation_magnetisation_a_per_m,
        value.exchange_stiffness_j_per_m,
        value.saturation_magnetisation_field_a_per_m.as_deref(),
        value.exchange_stiffness_field_j_per_m.as_deref(),
    )?;
    let check_opt_nonzero_scalar = |opt: Option<f64>, label: &str| -> Result<(), RunError> {
        if let Some(v) = opt {
            if !v.is_finite() || v == 0.0 {
                return Err(RunError {
                    message: format!(
                        "equilibrium_identity_preimage_v3_{label}_must_be_finite_nonzero"
                    ),
                });
            }
        }
        Ok(())
    };
    let check_opt_nonzero_field =
        |opt: Option<&[f64]>, label: &str| -> Result<(), RunError> {
            if let Some(values) = opt {
                if values.is_empty()
                    || values.iter().any(|&v| !v.is_finite() || (v == 0.0 && v.is_sign_negative()))
                    || values.iter().all(|&v| v == 0.0)
                {
                    return Err(RunError {
                        message: format!(
                            "equilibrium_identity_preimage_v3_{label}_invalid_or_noncanonical"
                        ),
                    });
                }
            }
            Ok(())
        };
    check_opt_nonzero_scalar(value.uniaxial_anisotropy_j_per_m3, "ku1")?;
    check_opt_nonzero_scalar(value.uniaxial_anisotropy_k2_j_per_m3, "ku2")?;
    check_opt_nonzero_field(value.ku_field_j_per_m3.as_deref(), "ku_field")?;
    check_opt_nonzero_field(value.ku2_field_j_per_m3.as_deref(), "ku2_field")?;
    check_opt_nonzero_scalar(value.cubic_anisotropy_kc1_j_per_m3, "kc1")?;
    check_opt_nonzero_scalar(value.cubic_anisotropy_kc2_j_per_m3, "kc2")?;
    check_opt_nonzero_scalar(value.cubic_anisotropy_kc3_j_per_m3, "kc3")?;
    check_opt_nonzero_field(value.kc1_field_j_per_m3.as_deref(), "kc1_field")?;
    check_opt_nonzero_field(value.kc2_field_j_per_m3.as_deref(), "kc2_field")?;
    check_opt_nonzero_field(value.kc3_field_j_per_m3.as_deref(), "kc3_field")?;
    check_opt_nonzero_scalar(value.interfacial_dmi_j_per_m2, "interfacial_dmi")?;
    check_opt_nonzero_scalar(value.bulk_dmi_j_per_m2, "bulk_dmi")?;
    check_opt_nonzero_field(value.dind_field_j_per_m2.as_deref(), "dind_field")?;
    check_opt_nonzero_field(value.dbulk_field_j_per_m2.as_deref(), "dbulk_field")?;

    let has_uniaxial = value.uniaxial_anisotropy_j_per_m3.is_some()
        || value.uniaxial_anisotropy_k2_j_per_m3.is_some()
        || value.ku_field_j_per_m3.is_some()
        || value.ku2_field_j_per_m3.is_some();
    match (has_uniaxial, value.canonical_uniaxial_axis.as_ref()) {
        (true, Some(axis)) => validate_canonical_uniaxial_axis(axis)?,
        (false, None) => {}
        _ => {
            return Err(RunError {
                message: "equilibrium_identity_preimage_v3_uniaxial_axis_presence_mismatch"
                    .to_string(),
            });
        }
    }

    let has_cubic = value.cubic_anisotropy_kc1_j_per_m3.is_some()
        || value.cubic_anisotropy_kc2_j_per_m3.is_some()
        || value.cubic_anisotropy_kc3_j_per_m3.is_some()
        || value.kc1_field_j_per_m3.is_some()
        || value.kc2_field_j_per_m3.is_some()
        || value.kc3_field_j_per_m3.is_some();
    match (
        has_cubic,
        value.canonical_cubic_axis1.as_ref(),
        value.canonical_cubic_axis2.as_ref(),
    ) {
        (true, Some(c1), Some(c2)) => {
            validate_canonical_uniaxial_axis(c1)?;
            validate_canonical_uniaxial_axis(c2)?;
            let dot = c1[0] * c2[0] + c1[1] * c2[1] + c1[2] * c2[2];
            if dot.abs() > 1.0e-12 {
                return Err(RunError {
                    message: "equilibrium_identity_preimage_v3_cubic_axes_not_orthogonal"
                        .to_string(),
                });
            }
        }
        (false, None, None) => {}
        _ => {
            return Err(RunError {
                message: "equilibrium_identity_preimage_v3_cubic_axes_presence_mismatch"
                    .to_string(),
            });
        }
    }

    let has_extended = (value.uniaxial_anisotropy_j_per_m3.is_some()
        && value.saturation_magnetisation_field_a_per_m.is_some())
        || value.uniaxial_anisotropy_k2_j_per_m3.is_some()
        || value.ku_field_j_per_m3.is_some()
        || value.ku2_field_j_per_m3.is_some()
        || has_cubic
        || value.interfacial_dmi_j_per_m2.is_some()
        || value.bulk_dmi_j_per_m2.is_some()
        || value.dind_field_j_per_m2.is_some()
        || value.dbulk_field_j_per_m2.is_some();
    if !has_extended {
        return Err(RunError {
            message: "equilibrium_identity_preimage_v3_requires_extended_c2_term".to_string(),
        });
    }
    Ok(())
}

fn validate_base_material_values(
    saturation_magnetisation_a_per_m: f64,
    exchange_stiffness_j_per_m: f64,
    saturation_magnetisation_field_a_per_m: Option<&[f64]>,
    exchange_stiffness_field_j_per_m: Option<&[f64]>,
) -> Result<(), RunError> {
    if !saturation_magnetisation_a_per_m.is_finite()
        || saturation_magnetisation_a_per_m <= 0.0
    {
        return Err(RunError {
            message: "equilibrium_identity_preimage_ms_must_be_finite_and_positive".to_string(),
        });
    }
    if !exchange_stiffness_j_per_m.is_finite() || exchange_stiffness_j_per_m < 0.0 {
        return Err(RunError {
            message: "equilibrium_identity_preimage_aex_must_be_finite_and_nonnegative".to_string(),
        });
    }
    if let Some(values) = saturation_magnetisation_field_a_per_m {
        if values
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
        {
            return Err(RunError {
                message:
                    "equilibrium_identity_preimage_ms_field_must_be_finite_and_positive"
                        .to_string(),
            });
        }
    }
    if let Some(values) = exchange_stiffness_field_j_per_m {
        if values
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(RunError {
                message:
                    "equilibrium_identity_preimage_aex_field_must_be_finite_and_nonnegative"
                        .to_string(),
            });
        }
    }
    Ok(())
}

fn validate_canonical_uniaxial_axis(axis: &[f64; 3]) -> Result<(), RunError> {
    if axis.iter().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: "equilibrium_identity_preimage_axis_must_be_finite".to_string(),
        });
    }
    if axis
        .iter()
        .any(|value| *value == 0.0 && value.is_sign_negative())
    {
        return Err(RunError {
            message: "equilibrium_identity_preimage_axis_has_noncanonical_negative_zero"
                .to_string(),
        });
    }
    let norm = axis[0].hypot(axis[1]).hypot(axis[2]);
    if !norm.is_finite() || (norm - 1.0).abs() > 1.0e-12 {
        return Err(RunError {
            message: "equilibrium_identity_preimage_axis_must_be_unit_length".to_string(),
        });
    }
    let Some(first_nonzero) = axis.iter().find(|value| **value != 0.0) else {
        return Err(RunError {
            message: "equilibrium_identity_preimage_axis_must_be_nonzero".to_string(),
        });
    };
    if *first_nonzero < 0.0 {
        return Err(RunError {
            message: "equilibrium_identity_preimage_axis_orientation_is_not_canonical"
                .to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod material_identity_tests {
    use super::*;

    #[test]
    fn field_certificate_scope_rejects_unrepresented_contributions() {
        let mut baseline = fullmag_ir::FemPlanIR::default();
        baseline.material.saturation_magnetisation = 800_000.0;
        validate_supported_relax_source(&baseline).unwrap();
        let mut ku = baseline.clone();
        ku.material.uniaxial_anisotropy = Some(0.0);
        ku.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
        ku.material.uniaxial_anisotropy_k2 = Some(0.0);
        ku.material.cubic_anisotropy_kc1 = Some(0.0);
        ku.material.cubic_anisotropy_kc2 = Some(0.0);
        ku.material.cubic_anisotropy_kc3 = Some(0.0);
        ku.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
        ku.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
        ku.material.ku_field = Some(vec![0.0]);
        ku.material.ku2_field = Some(vec![0.0]);
        ku.material.kc1_field = Some(vec![0.0]);
        ku.material.kc2_field = Some(vec![0.0]);
        ku.material.kc3_field = Some(vec![0.0]);
        validate_supported_relax_source(&ku).unwrap();
        ku.material.ms_field = Some(vec![800_000.0]);
        assert_eq!(constant_uniaxial_descriptor(&ku.material).unwrap(), None);
        validate_supported_relax_source(&ku)
            .expect("zero Ku and zero higher-order fields do not require uniform Ms");
        let mut absent_ku_with_same_ms = ku.material.clone();
        absent_ku_with_same_ms.uniaxial_anisotropy = None;
        absent_ku_with_same_ms.anisotropy_axis = None;
        assert_eq!(
            equilibrium_material_signature(&ku.material).unwrap(),
            equilibrium_material_signature(&absent_ku_with_same_ms).unwrap(),
            "zero Ku with nodal Ms must use the same V1 material identity as absent Ku"
        );
        for mutation in 0..5 {
            let mut plan = baseline.clone();
            match mutation {
                0 => plan.temperature = Some(300.0),
                1 => plan.has_oersted_cylinder = true,
                2 => plan.current_density = Some([1.0, 0.0, 0.0]),
                3 => plan.stt_degree = Some(0.5),
                _ => {
                    plan.ms_element_field = Some(vec![800_000.0]);
                    plan.use_consistent_mass = Some(true);
                }
            }
            assert!(
                validate_supported_relax_source(&plan).is_err(),
                "non-conservative or unrepresented contribution {mutation} must remain unsupported"
            );
        }
        // C-2 conservative micromagnetic terms are now admitted and bound via
        // V3 material / V2 static-physics signatures.
        for mutation in 0..11 {
            let mut plan = baseline.clone();
            match mutation {
                0 => plan.material.uniaxial_anisotropy_k2 = Some(1.0e-40),
                1 => plan.material.cubic_anisotropy_kc1 = Some(1.0e-40),
                2 => plan.material.cubic_anisotropy_kc2 = Some(1.0e-40),
                3 => plan.material.cubic_anisotropy_kc3 = Some(1.0e-40),
                4 => plan.material.ku_field = Some(vec![1.0e-40]),
                5 => plan.material.ku2_field = Some(vec![1.0e-40]),
                6 => plan.material.kc1_field = Some(vec![1.0e-40]),
                7 => plan.material.kc2_field = Some(vec![1.0e-40]),
                8 => plan.material.kc3_field = Some(vec![1.0e-40]),
                9 => plan.interfacial_dmi = Some(1.0e-3),
                _ => plan.bulk_dmi = Some(-1.0e-3),
            }
            validate_supported_relax_source(&plan).unwrap_or_else(|err| {
                panic!("C-2 conservative contribution {mutation} should be admitted: {err}")
            });
        }
    }

    #[test]
    fn v3_material_and_v2_static_physics_signatures_bind_c2_terms_and_replay_strictly() {
        let mut relax = fullmag_ir::FemPlanIR::default();
        relax.material.saturation_magnetisation = 800_000.0;
        relax.material.exchange_stiffness = 1.3e-11;
        relax.material.uniaxial_anisotropy = Some(161_950.0);
        relax.material.uniaxial_anisotropy_k2 = Some(12_000.0);
        relax.material.anisotropy_axis = Some([0.0, 0.0, -2.0]);
        relax.material.cubic_anisotropy_kc1 = Some(4.8e4);
        relax.material.cubic_anisotropy_kc2 = Some(1.2e4);
        relax.material.cubic_anisotropy_kc3 = Some(-5.0e3);
        relax.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
        relax.material.cubic_anisotropy_axis2 = Some([1.0, 2.0, 0.0]);
        relax.material.ms_field = Some(vec![800_000.0, 750_000.0]);
        relax.material.a_field = Some(vec![1.3e-11, 1.5e-11]);
        relax.material.ku_field = Some(vec![1.0e5, 1.2e5]);
        relax.interfacial_dmi = Some(1.5e-3);
        relax.bulk_dmi = Some(-0.5e-3);
        relax.dmi_interface_normal = Some([0.0, 0.0, 3.0]);

        let relax_sig = EquilibriumIdentitySignaturesV1::from_relax_plan(&relax).unwrap();
        let mat_json: serde_json::Value =
            serde_json::from_str(&relax_sig.equilibrium_material_preimage_json).unwrap();
        assert_eq!(mat_json["schema_version"], EQUILIBRIUM_MATERIAL_PREIMAGE_V3);
        let phys_json: serde_json::Value =
            serde_json::from_str(&relax_sig.equilibrium_static_physics_preimage_json).unwrap();
        assert_eq!(
            phys_json["schema_version"],
            EQUILIBRIUM_STATIC_PHYSICS_PREIMAGE_V2
        );
        replay_equilibrium_material_signature(
            &relax_sig.equilibrium_material_preimage_json,
            &relax_sig.equilibrium_material_signature,
        )
        .expect("V3 material preimage must replay cleanly");

        let mut eigen = crate::fem::eigen_tests::minimal_native_modal_plan();
        eigen.mesh = relax.mesh.clone();
        eigen.material = relax.material.clone();
        eigen.material.anisotropy_axis = Some([0.0, 0.0, 5.0]); // rank-1 equivalent
        eigen.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]); // Gram-Schmidt equivalent
        eigen.enable_exchange = relax.enable_exchange;
        eigen.enable_demag = relax.enable_demag;
        eigen.external_field = relax.external_field;
        eigen.exchange_bc = relax.exchange_bc;
        eigen.demag_realization = relax.demag_realization;
        eigen.air_box_config = relax.air_box_config.clone();
        eigen.interfacial_dmi = relax.interfacial_dmi;
        eigen.bulk_dmi = relax.bulk_dmi;
        eigen.dmi_interface_normal = Some([0.0, 0.0, 1.0]);

        let eigen_sig = EquilibriumIdentitySignaturesV1::from_eigen_plan(&eigen).unwrap();
        assert_eq!(
            relax_sig, eigen_sig,
            "relax and eigen C-2 plans must produce identical equilibrium identity signatures"
        );

        // Changing DMI sign or Ku2 must invalidate the signature.
        let mut flipped_dmi = eigen.clone();
        flipped_dmi.interfacial_dmi = Some(-1.5e-3);
        let flipped_sig = EquilibriumIdentitySignaturesV1::from_eigen_plan(&flipped_dmi).unwrap();
        assert_ne!(
            eigen_sig.equilibrium_static_physics_signature,
            flipped_sig.equilibrium_static_physics_signature
        );
        let mut changed_ku2 = eigen.clone();
        changed_ku2.material.uniaxial_anisotropy_k2 = Some(13_000.0);
        let ku2_sig = EquilibriumIdentitySignaturesV1::from_eigen_plan(&changed_ku2).unwrap();
        assert_ne!(
            eigen_sig.equilibrium_material_signature,
            ku2_sig.equilibrium_material_signature
        );

        // Replay must reject unknown V3 fields and V1-masquerading-as-V3 payloads.
        let unknown_v3 = relax_sig
            .equilibrium_material_preimage_json
            .replace('}', ",\"extra\":1}");
        assert!(equilibrium_material_signature_digest_from_preimage(&unknown_v3).is_err());
        let collinear_cubic = {
            let mut bad = relax.clone();
            bad.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
            bad.material.cubic_anisotropy_axis2 = Some([-2.0, 0.0, 0.0]);
            bad
        };
        assert!(EquilibriumIdentitySignaturesV1::from_relax_plan(&collinear_cubic).is_err());
    }

    #[test]
    fn zero_ku_with_zero_axis_is_absent_from_material_identity() {
        let mut material = fullmag_ir::MaterialIR {
            saturation_magnetisation: 800_000.0,
            exchange_stiffness: 1.3e-11,
            uniaxial_anisotropy: Some(0.0),
            anisotropy_axis: Some([0.0; 3]),
            ..Default::default()
        };
        assert_eq!(constant_uniaxial_descriptor(&material).unwrap(), None);

        let zero_ku = equilibrium_material_signature(&material).unwrap();
        material.uniaxial_anisotropy = None;
        material.anisotropy_axis = None;
        assert_eq!(
            zero_ku,
            equilibrium_material_signature(&material).unwrap(),
            "an undefined axis cannot add a material identity when Ku is exactly zero"
        );

        let mut plan = fullmag_ir::FemPlanIR::default();
        plan.material.uniaxial_anisotropy = Some(0.0);
        plan.material.anisotropy_axis = Some([0.0; 3]);
        validate_supported_relax_source(&plan)
            .expect("an all-zero Ku descriptor has no physical axis requirement");
    }

    #[test]
    fn ku_free_material_preserves_legacy_v1_bytes_and_digest() {
        let material = fullmag_ir::MaterialIR {
            saturation_magnetisation: 800_000.0,
            exchange_stiffness: 1.3e-11,
            ..Default::default()
        };
        let preimage = EquilibriumMaterialSignaturePreimageV1 {
            schema_version: EQUILIBRIUM_MATERIAL_PREIMAGE_V1.to_string(),
            saturation_magnetisation_a_per_m: material.saturation_magnetisation,
            exchange_stiffness_j_per_m: material.exchange_stiffness,
            saturation_magnetisation_field_a_per_m: None,
            exchange_stiffness_field_j_per_m: None,
        };
        let golden_bytes = br#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v1","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null}"#;
        assert_eq!(serde_json::to_vec(&preimage).unwrap(), golden_bytes.as_slice());
        assert_eq!(equilibrium_material_signature(&material).unwrap(),
            "sha256:5acf82b569d679296e01d7724e5a2a83fc60ce37d3d711afd535143c4bdad5af");
    }

    #[test]
    fn material_preimage_replays_exact_legacy_digest() {
        let material = fullmag_ir::MaterialIR {
            saturation_magnetisation: 800_000.0,
            exchange_stiffness: 1.3e-11,
            ..Default::default()
        };
        let (digest, preimage) = equilibrium_material_signature_and_preimage(&material).unwrap();
        let expected = r#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v1","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null}"#;
        assert_eq!(preimage, expected);
        assert_eq!(digest, "sha256:5acf82b569d679296e01d7724e5a2a83fc60ce37d3d711afd535143c4bdad5af");
        // Replay from emitted bytes rather than serializing the same Rust struct again.
        let mut replay = Sha256::new();
        replay.update(EQUILIBRIUM_MATERIAL_PREIMAGE_V1.as_bytes());
        replay.update([0]);
        replay.update((preimage.len() as u64).to_le_bytes());
        replay.update(preimage.as_bytes());
        assert_eq!(digest, format!("sha256:{:x}", replay.finalize()));
    }

    #[test]
    fn ku_preimage_preserves_canonical_axis_and_v2_scope() {
        let mut material = fullmag_ir::MaterialIR {
            saturation_magnetisation: 800_000.0,
            exchange_stiffness: 1.3e-11,
            uniaxial_anisotropy: Some(-0.0),
            anisotropy_axis: Some([2.0, 3.0, 0.0]),
            ..Default::default()
        };
        let original = equilibrium_material_signature_and_preimage(&material).unwrap();
        assert_eq!(
            original.0,
            "sha256:9b182909389d5b92f6ade8d0267a22e58073755e8a47e3fe04c191b92a6c6cf6",
            "uniform-Ms Ku=0 must retain the historical V2 material identity"
        );
        assert!(constant_uniaxial_descriptor(&material).unwrap().is_some());
        material.uniaxial_anisotropy = Some(0.0);
        material.anisotropy_axis = Some([-4.0, -6.0, -0.0]);
        assert_eq!(original, equilibrium_material_signature_and_preimage(&material).unwrap());
        let decoded: serde_json::Value = serde_json::from_str(&original.1).unwrap();
        assert_eq!(decoded["schema_version"], EQUILIBRIUM_MATERIAL_PREIMAGE_V2);
        assert_eq!(decoded["uniaxial_anisotropy_j_per_m3"], 0.0);
        material.uniaxial_anisotropy = Some(1.0);
        assert_ne!(original, equilibrium_material_signature_and_preimage(&material).unwrap());
        material.uniaxial_anisotropy = None;
        material.anisotropy_axis = None;
        assert_ne!(original, equilibrium_material_signature_and_preimage(&material).unwrap());
    }

    #[test]
    fn replay_accepts_published_v1_and_v2_including_explicit_zero_ku() {
        let v1 = r#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v1","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null}"#;
        let v2 = r#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v2","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null,"uniaxial_anisotropy_j_per_m3":0.0,"canonical_uniaxial_axis":[0.5547001962252291,0.8320502943378437,0.0]}"#;
        assert!(replay_equilibrium_material_signature(
            v1,
            "sha256:5acf82b569d679296e01d7724e5a2a83fc60ce37d3d711afd535143c4bdad5af",
        )
        .is_ok());
        assert!(replay_equilibrium_material_signature(
            v2,
            "sha256:5aff2c9f1fa917b8f55646cdb181e93feb1d2d8052d265d7256da089944e0f1b",
        )
        .is_ok());
        assert_ne!(
            equilibrium_material_signature_digest_from_preimage(v1).unwrap(),
            equilibrium_material_signature_digest_from_preimage(v2).unwrap(),
            "Ku=0 remains in the V2 namespace"
        );
    }

    #[test]
    fn replay_binds_exact_whitespace_and_number_bytes() {
        let v1 = r#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v1","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null}"#;
        let whitespace = format!("{v1} \n");
        let error = replay_equilibrium_material_signature(
            &whitespace,
            "sha256:5acf82b569d679296e01d7724e5a2a83fc60ce37d3d711afd535143c4bdad5af",
        )
        .unwrap_err();
        assert!(error.message.contains("digest_mismatch"));
        let lexical_mutation = v1.replace("800000.0", "8.0e5");
        let error = replay_equilibrium_material_signature(
            &lexical_mutation,
            "sha256:5acf82b569d679296e01d7724e5a2a83fc60ce37d3d711afd535143c4bdad5af",
        )
        .unwrap_err();
        assert!(error.message.contains("digest_mismatch"));
    }

    #[test]
    fn replay_rejects_mixed_schema_unknown_fields_and_invalid_values() {
        let v1 = r#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v1","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null}"#;
        let v2 = r#"{"schema_version":"EquilibriumMaterialSignaturePreimage.v2","saturation_magnetisation_a_per_m":800000.0,"exchange_stiffness_j_per_m":1.3e-11,"saturation_magnetisation_field_a_per_m":null,"exchange_stiffness_field_j_per_m":null,"uniaxial_anisotropy_j_per_m3":0.0,"canonical_uniaxial_axis":[0.5547001962252291,0.8320502943378437,0.0]}"#;
        let unknown = v1.replace(
            "}",
            ",\"uniaxial_anisotropy_j_per_m3\":0.0}",
        );
        assert!(equilibrium_material_signature_digest_from_preimage(&unknown).is_err());
        let duplicate = v1.replace(
            "\"schema_version\":\"EquilibriumMaterialSignaturePreimage.v1\",",
            "\"schema_version\":\"EquilibriumMaterialSignaturePreimage.v1\",\"schema_version\":\"EquilibriumMaterialSignaturePreimage.v1\",",
        );
        assert!(equilibrium_material_signature_digest_from_preimage(&duplicate).is_err());
        let mixed_schema = v2.replace(
            "EquilibriumMaterialSignaturePreimage.v2",
            "EquilibriumMaterialSignaturePreimage.v1",
        );
        assert!(equilibrium_material_signature_digest_from_preimage(&mixed_schema).is_err());
        let invalid_ms = v1.replace("800000.0", "0.0");
        assert!(equilibrium_material_signature_digest_from_preimage(&invalid_ms).is_err());
        let invalid_aex = v1.replace("1.3e-11", "-1.3e-11");
        assert!(equilibrium_material_signature_digest_from_preimage(&invalid_aex).is_err());
        let invalid_axis = v2.replace(
            "0.5547001962252291",
            "-0.5547001962252291",
        );
        assert!(equilibrium_material_signature_digest_from_preimage(&invalid_axis).is_err());
        let spatial_ms = v2.replace(
            "\"saturation_magnetisation_field_a_per_m\":null",
            "\"saturation_magnetisation_field_a_per_m\":[]",
        );
        assert!(equilibrium_material_signature_digest_from_preimage(&spatial_ms).is_err());
        let invalid_nonfinite = v1.replace("800000.0", "NaN");
        assert!(equilibrium_material_signature_digest_from_preimage(&invalid_nonfinite).is_err());
    }

}
