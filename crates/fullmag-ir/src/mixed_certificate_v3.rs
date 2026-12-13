//! Canonical schema, digests, and full mesh-proof validation for
//! `mixed_layer_topology_certificate.v3`.
//!
//! V3 extends the mixed-P1 certificate family to support coaxial multilayer
//! stacks, tapered conical frustums (`cone_frustum`), arbitrary per-region
//! swept layer counts (`realized_layer_count >= 1`), explicit nonmagnetic
//! `prism6` spacer slabs, four explicit inter-body contact states
//! (`separated`, `spacer_coupled`, `touching_conformal`,
//! `touching_split_interface`), named zero-thickness / paired `tri3`
//! interface facet sets, sharp `element_dg0` material jumps, and
//! `scalar_potential_tie_pairs` for split-interface $H^1$ continuity.
//!
//! V1 (`mixed_certificate.rs`) and V2 (`mixed_certificate_v2.rs`) remain
//! strictly frozen and untouched.

use crate::{
    cell_jacobian_determinants, cell_scaled_jacobians, validate_mesh_for_execution,
    FemCellMeshPartIR, FemCellTypeIR, FemFacetRoleIR, FemFacetTypeIR, MeshIR,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const MIXED_CERTIFICATE_V3_SCHEMA_VERSION: &str = "mixed_layer_topology_certificate.v3";
pub const MIXED_V3_QUALITY_METRIC: &str = "mixed_topology_scaled_jacobian.v1";
pub const MIXED_V3_STRATEGY_SHARED_AIRBOX: &str =
    "shared_swept_frustum_stack_pyramid_tet.v3";
pub const MIXED_V3_STRATEGY_BODY_ONLY: &str = "swept_frustum_stack_body_only.v3";
pub const MIXED_V3_GMSH_VERSION: &str = "4.15.2";
pub const MIXED_V3_ANALYTIC_VERSION: &str = "analytic_concentric_rings.v1";
pub const MIXED_V3_SCALED_JACOBIAN_P05_MIN: f64 = 0.1;

pub const MIXED_V3_NODE_ORDER_DIGEST_DOMAIN: &[u8] = b"fullmag:fem-body-node-order:v1";
pub const MIXED_V3_ELEMENT_ORDER_DIGEST_DOMAIN: &[u8] = b"fullmag:fem-body-element-order:v1";
pub const MIXED_V3_INTERFACE_MARKER_DIGEST_DOMAIN: &[u8] = b"fullmag:fem-interface-marker-v3:v1";
pub const MIXED_V3_BODY_MATERIAL_FIELD_DIGEST_DOMAIN: &[u8] =
    b"fullmag:fem-body-material-field:v2";
pub const MIXED_V3_SCALAR_TIE_PAIRS_DIGEST_DOMAIN: &[u8] = b"fullmag:fem-scalar-tie-pairs-v3:v1";
pub const MIXED_V3_CERTIFICATE_DIGEST_DOMAIN: &[u8] = b"fullmag:fem-mixed-certificate-v3:v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExactSweepEvidenceV3IR {
    pub sweep_direction_requested: String,
    pub sweep_direction_resolved: String,
    pub requested_layer_count: u32,
    pub realized_layer_count: u32,
    pub magnetic_plane_coordinates_m: Vec<f64>,
    pub plane_tolerance_m: f64,
    pub topology_fingerprint_version: String,
    pub topology_fingerprint: String,
    pub node_order_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MagneticRegionV3IR {
    pub object_id: String,
    pub body_marker: u32,
    pub material_marker: u32,
    /// Geometry primitive family: `"box" | "cylinder" | "cone_frustum" | "tet_region"`.
    pub geometry_kind: String,
    /// `[radius_bottom_m, radius_top_m]` when `geometry_kind` is `"cone_frustum"` or `"cylinder"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frustum_radii_m: Option<[f64; 2]>,
    /// Coefficient basis: `"body_owned_p1"` or `"element_dg0"`.
    pub material_basis: String,
    pub cell_family_counts: BTreeMap<String, u64>,
    pub node_count: u64,
    pub element_count: u64,
    pub volume_m3: f64,
    pub node_order_digest: String,
    pub element_order_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_sweep: Option<ExactSweepEvidenceV3IR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SpacerRegionV3IR {
    pub spacer_id: String,
    /// Physical spacer role: `"metallic_ohmic" | "tunnel_barrier" | "insulating"`.
    pub spacer_kind: String,
    pub lower_object_id: String,
    pub upper_object_id: String,
    pub thickness_m: f64,
    pub z_bounds_m: [f64; 2],
    pub prism_element_count: u64,
    pub volume_m3: f64,
    pub interface_marker_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BodyPairContactV3IR {
    pub body_a: String,
    pub body_b: String,
    /// Explicit inter-body contact mode:
    /// `"separated" | "spacer_coupled" | "touching_conformal" | "touching_split_interface"`.
    pub contact_state: String,
    pub min_gap_m: f64,
    pub shared_node_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_marker_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InterfaceFacetPairV3IR {
    pub minus_facet_global_ordinal: u64,
    pub plus_facet_global_ordinal: u64,
    pub minus_nodes: [u32; 3],
    pub plus_nodes: [u32; 3],
    pub area_m2: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InterfaceSingleFacetV3IR {
    pub facet_global_ordinal: u64,
    pub nodes: [u32; 3],
    pub area_m2: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InterfaceMarkerV3IR {
    pub marker_name: String,
    pub minus_facet_marker: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plus_facet_marker: Option<u32>,
    pub minus_object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plus_object_id: Option<String>,
    pub unit_normal: [f64; 3],
    /// `"single_sided" | "conformal_shared" | "matched_facet_pair" | "split_coincident_pair"`.
    pub pairing_kind: String,
    pub facet_count: u64,
    pub area_m2: f64,
    pub max_in_plane_offset_m: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facet_pairs: Vec<InterfaceFacetPairV3IR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub single_sided_facets: Vec<InterfaceSingleFacetV3IR>,
    pub interface_topology_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BodyMaterialFieldV3IR {
    pub object_id: String,
    /// `"body_owned_p1"` or `"element_dg0"`.
    pub field_basis: String,
    pub coefficient_domains: Vec<String>,
    pub air_interpolation_policy: String,
    pub cross_body_interpolation_policy: String,
    pub node_order_digest: String,
    pub element_order_digest: String,
    pub field_digest: String,
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
}

fn default_mixed_v3_algorithm() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MixedLayerTopologyCertificateV3IR {
    pub schema_version: String,
    pub certificate_status: String,
    pub magnetic_regions: Vec<MagneticRegionV3IR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spacer_regions: Vec<SpacerRegionV3IR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_separation_pairs: Vec<BodyPairContactV3IR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interface_markers: Vec<InterfaceMarkerV3IR>,
    pub body_material_fields: Vec<BodyMaterialFieldV3IR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scalar_potential_tie_pairs: Vec<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scalar_potential_tie_pairs_digest: Option<String>,
    #[serde(default = "default_mixed_v3_algorithm")]
    pub requested_algorithm_3d: u32,
    #[serde(default = "default_mixed_v3_algorithm")]
    pub transition_algorithm_3d: u32,
    #[serde(default = "default_mixed_v3_algorithm")]
    pub tetrahedral_algorithm_3d: u32,
    #[serde(default)]
    pub optimizer: Option<String>,
    #[serde(default)]
    pub optimizer_iterations: u32,
    pub requested_sweep_direction: String,
    pub resolved_sweep_direction: String,
    pub transition_shell_thickness_m: f64,
    pub transition_shell_interface_tri3_count: u64,
    pub interface_marker: u32,
    pub outer_boundary_marker: u32,
    pub magnetic_bounds_min_m: [f64; 3],
    pub magnetic_bounds_max_m: [f64; 3],
    pub airbox_bounds_min_m: [f64; 3],
    pub airbox_bounds_max_m: [f64; 3],
    pub magnetic_bounds_relative_error: f64,
    pub airbox_bounds_relative_error: f64,
    pub jacobian_minima_m3_by_family: BTreeMap<String, f64>,
    pub quality_metric: String,
    pub scaled_jacobian_minima_by_family: BTreeMap<String, f64>,
    pub scaled_jacobian_p05_by_family: BTreeMap<String, f64>,
    pub magnetic_volume_m3: f64,
    pub expected_magnetic_volume_m3: f64,
    pub magnetic_relative_volume_error: f64,
    pub air_volume_m3: f64,
    pub shared_domain_volume_m3: f64,
    pub expected_shared_domain_volume_m3: f64,
    pub shared_domain_relative_volume_error: f64,
    pub marker_coverage_complete: bool,
    pub nonconforming_face_count: u64,
    pub orphan_face_count: u64,
    pub nonmanifold_face_count: u64,
    pub coincident_interface_face_count: u64,
    pub deterministic_inputs: BTreeMap<String, Value>,
    #[serde(default)]
    pub fallbacks_triggered: Vec<String>,
    pub topology_fingerprint_version: String,
    pub topology_fingerprint: String,
    pub certificate_digest: String,
    pub gmsh_version: String,
    pub strategy: String,
    pub effective_gmsh_thread_count: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cell_family_counts_by_marker: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cell_family_counts_by_part: BTreeMap<String, BTreeMap<String, u64>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub facet_family_counts_by_role_marker: BTreeMap<String, BTreeMap<String, u64>>,
}

#[derive(Debug, Clone, Copy)]
struct FaceOwner {
    cell: usize,
    marker: u32,
    part: FemCellMeshPartIR,
}

#[derive(Debug)]
struct CellRecord {
    marker: u32,
    part: FemCellMeshPartIR,
    nodes: Vec<u32>,
}

fn is_sha256_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

fn family_name(value: FemCellTypeIR) -> &'static str {
    match value {
        FemCellTypeIR::Tet4 => "tet4",
        FemCellTypeIR::Tet10 => "tet10",
        FemCellTypeIR::Prism6 => "prism6",
        FemCellTypeIR::Pyramid5 => "pyramid5",
        FemCellTypeIR::Hex8 => "hex8",
    }
}

fn part_name(value: FemCellMeshPartIR) -> &'static str {
    match value {
        FemCellMeshPartIR::Magnetic => "magnetic",
        FemCellMeshPartIR::TransitionAir => "transition_air",
        FemCellMeshPartIR::FarAir => "far_air",
    }
}

fn local_faces(value: FemCellTypeIR) -> &'static [&'static [usize]] {
    match value {
        FemCellTypeIR::Tet4 | FemCellTypeIR::Tet10 => {
            &[&[0, 1, 2], &[0, 1, 3], &[0, 2, 3], &[1, 2, 3]]
        }
        FemCellTypeIR::Prism6 => &[
            &[0, 1, 2],
            &[3, 5, 4],
            &[0, 3, 4, 1],
            &[1, 4, 5, 2],
            &[2, 5, 3, 0],
        ],
        FemCellTypeIR::Pyramid5 => &[
            &[0, 3, 2, 1],
            &[0, 1, 4],
            &[1, 2, 4],
            &[2, 3, 4],
            &[3, 0, 4],
        ],
        FemCellTypeIR::Hex8 => &[
            &[0, 3, 2, 1],
            &[4, 5, 6, 7],
            &[0, 1, 5, 4],
            &[1, 2, 6, 5],
            &[2, 3, 7, 6],
            &[3, 0, 4, 7],
        ],
    }
}

fn det3(columns: [[f64; 3]; 3]) -> f64 {
    columns[0][0] * (columns[1][1] * columns[2][2] - columns[1][2] * columns[2][1])
        - columns[0][1] * (columns[1][0] * columns[2][2] - columns[1][2] * columns[2][0])
        + columns[0][2] * (columns[1][0] * columns[2][1] - columns[1][1] * columns[2][0])
}

fn sub3(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [
        left[0] - right[0],
        left[1] - right[1],
        left[2] - right[2],
    ]
}

fn cross3(left: [f64; 3], right: [f64; 3]) -> [f64; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn norm3(value: [f64; 3]) -> f64 {
    (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt()
}

fn triangle_area(mesh: &MeshIR, nodes: [u32; 3]) -> Result<f64, String> {
    let a = mesh
        .nodes
        .get(nodes[0] as usize)
        .copied()
        .ok_or_else(|| format!("mixed v3 facet references missing node {}", nodes[0]))?;
    let b = mesh
        .nodes
        .get(nodes[1] as usize)
        .copied()
        .ok_or_else(|| format!("mixed v3 facet references missing node {}", nodes[1]))?;
    let c = mesh
        .nodes
        .get(nodes[2] as usize)
        .copied()
        .ok_or_else(|| format!("mixed v3 facet references missing node {}", nodes[2]))?;
    Ok(0.5 * norm3(cross3(sub3(b, a), sub3(c, a))))
}

#[derive(Debug, Default, Clone, Copy)]
struct CompensatedSum {
    sum: f64,
    correction: f64,
}

impl CompensatedSum {
    fn add(&mut self, value: f64) {
        let next = self.sum + value;
        if self.sum.abs() >= value.abs() {
            self.correction += (self.sum - next) + value;
        } else {
            self.correction += (value - next) + self.sum;
        }
        self.sum = next;
    }

    fn total(self) -> f64 {
        self.sum + self.correction
    }
}

fn compensated_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut total = CompensatedSum::default();
    for value in values {
        total.add(value);
    }
    total.total()
}

pub fn cell_volume(cell_type: FemCellTypeIR, points: &[[f64; 3]]) -> Result<f64, String> {
    match cell_type {
        FemCellTypeIR::Tet4 => {
            let determinant = det3([
                sub3(points[1], points[0]),
                sub3(points[2], points[0]),
                sub3(points[3], points[0]),
            ]);
            Ok(determinant.abs() / 6.0)
        }
        FemCellTypeIR::Prism6 => {
            let samples = cell_jacobian_determinants(cell_type, points);
            Ok(compensated_sum(samples.iter().copied()).abs() / samples.len() as f64)
        }
        FemCellTypeIR::Pyramid5 => {
            let apex = points[4];
            let triangles = [(0usize, 1usize, 2usize), (0, 2, 3)];
            Ok(compensated_sum(triangles.into_iter().map(|(i, j, k)| {
                det3([
                    sub3(points[j], points[i]),
                    sub3(points[k], points[i]),
                    sub3(apex, points[i]),
                ])
                .abs()
                    / 6.0
            })))
        }
        FemCellTypeIR::Hex8 => Err("mixed v3 certificate does not qualify hex8 cells".to_string()),
        FemCellTypeIR::Tet10 => {
            Err("mixed v3 certificate does not qualify tet10 cells".to_string())
        }
    }
}

fn finite_positive(values: &[f64]) -> bool {
    !values.is_empty() && values.iter().all(|value| value.is_finite() && *value > 0.0)
}

fn percentile05(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() || values.iter().any(|value| !value.is_finite()) {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let position = (values.len() - 1) as f64 * 0.05;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    let weight = position - lower as f64;
    Some(values[lower] * (1.0 - weight) + values[upper] * weight)
}

fn float_close(left: f64, right: f64, relative: f64, absolute: f64) -> bool {
    left.is_finite()
        && right.is_finite()
        && (left - right).abs() <= absolute.max(relative * left.abs().max(right.abs()))
}

fn canonical_f64_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    }
}

pub fn mixed_v3_node_order_digest(nodes: &BTreeSet<u32>) -> String {
    let mut payload = MIXED_V3_NODE_ORDER_DIGEST_DOMAIN.to_vec();
    payload.extend_from_slice(&(nodes.len() as u32).to_le_bytes());
    for node in nodes {
        payload.extend_from_slice(&(*node as u64).to_le_bytes());
    }
    format!("sha256:{:x}", Sha256::digest(payload))
}

pub fn mixed_v3_element_order_digest(elements: &[u64]) -> String {
    let mut payload = MIXED_V3_ELEMENT_ORDER_DIGEST_DOMAIN.to_vec();
    payload.extend_from_slice(&(elements.len() as u32).to_le_bytes());
    for ordinal in elements {
        payload.extend_from_slice(&ordinal.to_le_bytes());
    }
    format!("sha256:{:x}", Sha256::digest(payload))
}

pub fn mixed_v3_scalar_tie_pairs_digest(pairs: &[[u32; 2]]) -> String {
    let mut payload = MIXED_V3_SCALAR_TIE_PAIRS_DIGEST_DOMAIN.to_vec();
    payload.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    for &[a, b] in pairs {
        payload.extend_from_slice(&(a as u64).to_le_bytes());
        payload.extend_from_slice(&(b as u64).to_le_bytes());
    }
    format!("sha256:{:x}", Sha256::digest(payload))
}

pub fn mixed_v3_interface_marker_digest(marker: &InterfaceMarkerV3IR) -> Result<String, String> {
    let mut payload = MIXED_V3_INTERFACE_MARKER_DIGEST_DOMAIN.to_vec();
    let push_str = |buf: &mut Vec<u8>, s: &str| -> Result<(), String> {
        let len = u32::try_from(s.len())
            .map_err(|_| "mixed v3 interface marker string exceeds u32".to_string())?;
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
        Ok(())
    };
    push_str(&mut payload, &marker.marker_name)?;
    push_str(&mut payload, &marker.pairing_kind)?;
    push_str(&mut payload, &marker.minus_object_id)?;
    push_str(&mut payload, marker.plus_object_id.as_deref().unwrap_or(""))?;
    payload.extend_from_slice(&marker.minus_facet_marker.to_le_bytes());
    payload.extend_from_slice(&marker.plus_facet_marker.unwrap_or(0).to_le_bytes());
    for c in marker.unit_normal {
        payload.extend_from_slice(&canonical_f64_bits(c).to_le_bytes());
    }
    payload.extend_from_slice(&marker.facet_count.to_le_bytes());
    payload.extend_from_slice(&(marker.facet_pairs.len() as u32).to_le_bytes());
    for pair in &marker.facet_pairs {
        payload.extend_from_slice(&pair.minus_facet_global_ordinal.to_le_bytes());
        payload.extend_from_slice(&pair.plus_facet_global_ordinal.to_le_bytes());
        for node in pair.minus_nodes {
            payload.extend_from_slice(&node.to_le_bytes());
        }
        for node in pair.plus_nodes {
            payload.extend_from_slice(&node.to_le_bytes());
        }
        payload.extend_from_slice(&canonical_f64_bits(pair.area_m2).to_le_bytes());
    }
    payload.extend_from_slice(&(marker.single_sided_facets.len() as u32).to_le_bytes());
    for facet in &marker.single_sided_facets {
        payload.extend_from_slice(&facet.facet_global_ordinal.to_le_bytes());
        for node in facet.nodes {
            payload.extend_from_slice(&node.to_le_bytes());
        }
        payload.extend_from_slice(&canonical_f64_bits(facet.area_m2).to_le_bytes());
    }
    Ok(format!("sha256:{:x}", Sha256::digest(payload)))
}

fn encode_typed_value(value: &Value, output: &mut Vec<u8>) -> Result<(), String> {
    match value {
        Value::Null => output.extend_from_slice(b"n"),
        Value::Bool(value) => output.extend_from_slice(if *value { b"b1" } else { b"b0" }),
        Value::Number(value) => {
            if let Some(integer) = value.as_i64() {
                output.extend_from_slice(b"i");
                output.extend_from_slice(&integer.to_le_bytes());
            } else {
                let float = value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| "mixed v3 material field number is not finite".to_string())?;
                output.extend_from_slice(b"f");
                output.extend_from_slice(&canonical_f64_bits(float).to_le_bytes());
            }
        }
        Value::String(value) => {
            output.extend_from_slice(b"s");
            let bytes = value.as_bytes();
            let length = u32::try_from(bytes.len())
                .map_err(|_| "mixed v3 material field string is too long".to_string())?;
            output.extend_from_slice(&length.to_le_bytes());
            output.extend_from_slice(bytes);
        }
        Value::Array(values) => {
            output.extend_from_slice(b"a");
            let length = u32::try_from(values.len())
                .map_err(|_| "mixed v3 material field array is too long".to_string())?;
            output.extend_from_slice(&length.to_le_bytes());
            for item in values {
                encode_typed_value(item, output)?;
            }
        }
        Value::Object(values) => {
            output.extend_from_slice(b"m");
            let length = u32::try_from(values.len())
                .map_err(|_| "mixed v3 material field map is too large".to_string())?;
            output.extend_from_slice(&length.to_le_bytes());
            let mut entries = values.iter().collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            for (key, item) in entries {
                let key_bytes = key.as_bytes();
                let key_length = u32::try_from(key_bytes.len())
                    .map_err(|_| "mixed v3 material field key is too long".to_string())?;
                output.extend_from_slice(&key_length.to_le_bytes());
                output.extend_from_slice(key_bytes);
                encode_typed_value(item, output)?;
            }
        }
    }
    Ok(())
}

pub fn mixed_v3_body_material_field_digest(
    field: &BodyMaterialFieldV3IR,
    topology_fingerprint_version: &str,
    topology_fingerprint: &str,
    body_marker: u32,
    material_marker: u32,
) -> Result<String, String> {
    let mut values = serde_json::Map::new();
    for key in ["Aex", "Ku1", "Ms", "alpha", "anisotropy_axis"] {
        values.insert(
            key.to_string(),
            field.values.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    let mut fields = BTreeMap::<String, Value>::new();
    fields.insert(
        "air_interpolation_policy".to_string(),
        Value::String(field.air_interpolation_policy.clone()),
    );
    fields.insert("body_marker".to_string(), json!(body_marker));
    fields.insert(
        "coefficient_domains".to_string(),
        Value::Array(
            field
                .coefficient_domains
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    fields.insert(
        "cross_body_interpolation_policy".to_string(),
        Value::String(field.cross_body_interpolation_policy.clone()),
    );
    fields.insert(
        "element_order_digest".to_string(),
        Value::String(field.element_order_digest.clone()),
    );
    fields.insert(
        "field_basis".to_string(),
        Value::String(field.field_basis.clone()),
    );
    fields.insert("material_marker".to_string(), json!(material_marker));
    fields.insert(
        "node_order_digest".to_string(),
        Value::String(field.node_order_digest.clone()),
    );
    fields.insert(
        "object_id".to_string(),
        Value::String(field.object_id.clone()),
    );
    fields.insert(
        "topology_fingerprint".to_string(),
        Value::String(topology_fingerprint.to_string()),
    );
    fields.insert(
        "topology_fingerprint_version".to_string(),
        Value::String(topology_fingerprint_version.to_string()),
    );
    fields.insert("values".to_string(), Value::Object(values));
    let mut payload = MIXED_V3_BODY_MATERIAL_FIELD_DIGEST_DOMAIN.to_vec();
    for (key, value) in fields {
        let key_bytes = key.as_bytes();
        let length = u32::try_from(key_bytes.len())
            .map_err(|_| "mixed v3 material field key is too long".to_string())?;
        payload.extend_from_slice(&length.to_le_bytes());
        payload.extend_from_slice(key_bytes);
        encode_typed_value(&value, &mut payload)?;
    }
    Ok(format!("sha256:{:x}", Sha256::digest(payload)))
}

pub fn mixed_v3_certificate_digest(
    cert: &MixedLayerTopologyCertificateV3IR,
) -> Result<String, String> {
    let summary = json!({
        "schema_version": cert.schema_version,
        "strategy": cert.strategy,
        "topology_fingerprint_version": cert.topology_fingerprint_version,
        "topology_fingerprint": cert.topology_fingerprint,
        "magnetic_regions": cert.magnetic_regions.iter().map(|r| json!({
            "object_id": r.object_id,
            "body_marker": r.body_marker,
            "material_marker": r.material_marker,
            "geometry_kind": r.geometry_kind,
            "frustum_radii_m": r.frustum_radii_m,
            "material_basis": r.material_basis,
            "node_count": r.node_count,
            "element_count": r.element_count,
            "node_order_digest": r.node_order_digest,
            "element_order_digest": r.element_order_digest,
        })).collect::<Vec<_>>(),
        "spacer_regions": cert.spacer_regions.iter().map(|s| json!({
            "spacer_id": s.spacer_id,
            "spacer_kind": s.spacer_kind,
            "lower_object_id": s.lower_object_id,
            "upper_object_id": s.upper_object_id,
            "prism_element_count": s.prism_element_count,
            "interface_marker_name": s.interface_marker_name,
            "thickness_m": s.thickness_m,
            "z_bounds_m": s.z_bounds_m,
        })).collect::<Vec<_>>(),
        "body_separation_pairs": cert.body_separation_pairs.iter().map(|p| json!({
            "body_a": p.body_a,
            "body_b": p.body_b,
            "contact_state": p.contact_state,
            "shared_node_count": p.shared_node_count,
            "spacer_id": p.spacer_id,
            "interface_marker_name": p.interface_marker_name,
        })).collect::<Vec<_>>(),
        "interface_markers": cert.interface_markers.iter().map(|m| json!({
            "marker_name": m.marker_name,
            "pairing_kind": m.pairing_kind,
            "minus_facet_marker": m.minus_facet_marker,
            "plus_facet_marker": m.plus_facet_marker,
            "facet_count": m.facet_count,
            "interface_topology_digest": m.interface_topology_digest,
        })).collect::<Vec<_>>(),
        "body_material_fields": cert.body_material_fields.iter().map(|f| json!({
            "object_id": f.object_id,
            "field_basis": f.field_basis,
            "field_digest": f.field_digest,
        })).collect::<Vec<_>>(),
        "scalar_potential_tie_pairs_digest": cert.scalar_potential_tie_pairs_digest,
    });
    let mut payload = MIXED_V3_CERTIFICATE_DIGEST_DOMAIN.to_vec();
    encode_typed_value(&summary, &mut payload)?;
    Ok(format!("sha256:{:x}", Sha256::digest(payload)))
}

pub fn mixed_v3_deterministic_inputs(
    strategy: &str,
    requested_algorithm_3d: u32,
    transition_algorithm_3d: u32,
    tetrahedral_algorithm_3d: u32,
    optimizer: Option<&str>,
    optimizer_iterations: u32,
) -> BTreeMap<String, Value> {
    mixed_v3_deterministic_inputs_with_generator(
        strategy,
        requested_algorithm_3d,
        transition_algorithm_3d,
        tetrahedral_algorithm_3d,
        optimizer,
        optimizer_iterations,
        MIXED_V3_GMSH_VERSION,
    )
}

pub fn mixed_v3_deterministic_inputs_with_generator(
    strategy: &str,
    requested_algorithm_3d: u32,
    transition_algorithm_3d: u32,
    tetrahedral_algorithm_3d: u32,
    optimizer: Option<&str>,
    optimizer_iterations: u32,
    generator_version: &str,
) -> BTreeMap<String, Value> {
    serde_json::from_value(json!({
        "algorithm_2d": 6,
        "algorithm_3d": requested_algorithm_3d,
        "requested_algorithm_3d": requested_algorithm_3d,
        "transition_algorithm_3d": transition_algorithm_3d,
        "tetrahedral_algorithm_3d": tetrahedral_algorithm_3d,
        "optimizer": optimizer,
        "optimizer_iterations": optimizer_iterations,
        "element_order": 1,
        "gmsh_version": generator_version,
        "random_factor": 0.0,
        "thread_count": 1,
        "strategy": strategy,
        "scaled_jacobian_p05_min": MIXED_V3_SCALED_JACOBIAN_P05_MIN,
    }))
    .expect("mixed v3 deterministic inputs are valid JSON")
}

pub fn mixed_v3_body_material_values_are_valid(values: &BTreeMap<String, Value>) -> bool {
    let scalar_is_finite = |name: &str| {
        values
            .get(name)
            .and_then(Value::as_f64)
            .is_some_and(f64::is_finite)
    };
    let axis_is_finite = values
        .get("anisotropy_axis")
        .and_then(Value::as_array)
        .is_some_and(|axis| {
            axis.len() == 3
                && axis
                    .iter()
                    .all(|value| value.as_f64().is_some_and(f64::is_finite))
        });
    scalar_is_finite("Ms")
        && scalar_is_finite("Aex")
        && scalar_is_finite("alpha")
        && scalar_is_finite("Ku1")
        && axis_is_finite
}

impl MixedLayerTopologyCertificateV3IR {
    pub fn has_airbox(&self) -> bool {
        self.strategy == MIXED_V3_STRATEGY_SHARED_AIRBOX
    }

    pub fn interface_marker_by_name(&self, name: &str) -> Option<&InterfaceMarkerV3IR> {
        self.interface_markers
            .iter()
            .find(|marker| marker.marker_name == name)
    }

    pub fn body_pair_contact(&self, object_a: &str, object_b: &str) -> Option<&BodyPairContactV3IR> {
        let (first, second) = if object_a <= object_b {
            (object_a, object_b)
        } else {
            (object_b, object_a)
        };
        self.body_separation_pairs
            .iter()
            .find(|pair| pair.body_a == first && pair.body_b == second)
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.schema_version != MIXED_CERTIFICATE_V3_SCHEMA_VERSION {
            errors.push(
                "mixed layer topology certificate v3 schema_version must be mixed_layer_topology_certificate.v3"
                    .to_string(),
            );
        }
        if self.certificate_status != "accepted" {
            errors.push("mixed layer topology certificate v3 status must be accepted".to_string());
        }
        if !matches!(
            self.strategy.as_str(),
            MIXED_V3_STRATEGY_SHARED_AIRBOX | MIXED_V3_STRATEGY_BODY_ONLY
        ) {
            errors.push(format!(
                "mixed layer topology certificate v3 strategy '{}' is unsupported",
                self.strategy
            ));
        }
        if self.magnetic_regions.is_empty() {
            errors.push(
                "mixed layer topology certificate v3 requires at least one magnetic region"
                    .to_string(),
            );
        }
        let mut object_ids = BTreeSet::new();
        let mut body_markers = BTreeSet::new();
        let mut material_markers = BTreeSet::new();
        let mut swept_count = 0usize;
        for region in &self.magnetic_regions {
            if region.object_id.trim().is_empty() || !object_ids.insert(region.object_id.clone()) {
                errors.push(
                    "mixed layer topology certificate v3 magnetic region object_id is empty or duplicated"
                        .to_string(),
                );
            }
            if region.body_marker == 0 || !body_markers.insert(region.body_marker) {
                errors.push(
                    "mixed layer topology certificate v3 magnetic region body_marker is zero or duplicated"
                        .to_string(),
                );
            }
            if region.material_marker == 0 || !material_markers.insert(region.material_marker) {
                errors.push(
                    "mixed layer topology certificate v3 magnetic region material_marker is zero or duplicated"
                        .to_string(),
                );
            }
            if !matches!(
                region.geometry_kind.as_str(),
                "box" | "cylinder" | "cone_frustum" | "tet_region"
            ) {
                errors.push(format!(
                    "mixed layer topology certificate v3 region '{}' has invalid geometry_kind '{}'",
                    region.object_id, region.geometry_kind
                ));
            }
            match region.geometry_kind.as_str() {
                "cone_frustum" | "cylinder" => {
                    let valid_radii = region.frustum_radii_m.is_some_and(|[rb, rt]| {
                        rb.is_finite() && rt.is_finite() && rb > 0.0 && rt > 0.0
                    });
                    if !valid_radii {
                        errors.push(format!(
                            "mixed layer topology certificate v3 region '{}' requires strictly positive frustum_radii_m [radius_bottom, radius_top]",
                            region.object_id
                        ));
                    }
                }
                _ => {
                    if region.frustum_radii_m.is_some() {
                        errors.push(format!(
                            "mixed layer topology certificate v3 region '{}' must not set frustum_radii_m for geometry_kind '{}'",
                            region.object_id, region.geometry_kind
                        ));
                    }
                }
            }
            if !matches!(region.material_basis.as_str(), "body_owned_p1" | "element_dg0") {
                errors.push(format!(
                    "mixed layer topology certificate v3 region '{}' has invalid material_basis '{}'",
                    region.object_id, region.material_basis
                ));
            }
            if region.cell_family_counts.is_empty()
                || region.cell_family_counts.iter().any(|(family, count)| {
                    !matches!(family.as_str(), "prism6" | "tet4") || *count == 0
                })
                || region.node_count == 0
                || region.element_count == 0
                || !region.volume_m3.is_finite()
                || region.volume_m3 <= 0.0
                || !is_sha256_digest(&region.node_order_digest)
                || !is_sha256_digest(&region.element_order_digest)
            {
                errors.push(format!(
                    "mixed layer topology certificate v3 region '{}' has invalid geometry/count/digest metadata",
                    region.object_id
                ));
            }
            if let Some(sweep) = &region.exact_sweep {
                swept_count += 1;
                if !matches!(sweep.sweep_direction_requested.as_str(), "auto" | "x" | "y" | "z")
                    || !matches!(sweep.sweep_direction_resolved.as_str(), "x" | "y" | "z")
                    || (sweep.sweep_direction_requested != "auto"
                        && sweep.sweep_direction_requested != sweep.sweep_direction_resolved)
                    || sweep.requested_layer_count == 0
                    || sweep.requested_layer_count != sweep.realized_layer_count
                    || sweep.magnetic_plane_coordinates_m.len()
                        != sweep.realized_layer_count as usize + 1
                    || sweep
                        .magnetic_plane_coordinates_m
                        .windows(2)
                        .any(|pair| pair[1] <= pair[0])
                    || sweep
                        .magnetic_plane_coordinates_m
                        .iter()
                        .any(|value| !value.is_finite())
                    || !sweep.plane_tolerance_m.is_finite()
                    || sweep.plane_tolerance_m <= 0.0
                    || sweep.topology_fingerprint_version != "v3"
                    || !is_sha256_digest(&sweep.topology_fingerprint)
                    || !is_sha256_digest(&sweep.node_order_digest)
                    || sweep.node_order_digest != region.node_order_digest
                {
                    errors.push(format!(
                        "mixed layer topology certificate v3 region '{}' has invalid exact_sweep evidence",
                        region.object_id
                    ));
                }
            }
        }
        if swept_count == 0 {
            errors.push(
                "mixed layer topology certificate v3 requires at least one exact swept region"
                    .to_string(),
            );
        }

        let mut interface_names = BTreeSet::new();
        let mut interface_by_name = BTreeMap::new();
        for marker in &self.interface_markers {
            if marker.marker_name.trim().is_empty()
                || !interface_names.insert(marker.marker_name.clone())
            {
                errors.push(
                    "mixed layer topology certificate v3 interface_marker name is empty or duplicated"
                        .to_string(),
                );
            }
            if marker.minus_facet_marker == 0
                || !object_ids.contains(&marker.minus_object_id)
                || marker
                    .plus_object_id
                    .as_ref()
                    .is_some_and(|id| !object_ids.contains(id))
            {
                errors.push(format!(
                    "mixed layer topology certificate v3 interface_marker '{}' references unknown body or zero facet marker",
                    marker.marker_name
                ));
            }
            let normal_norm = norm3(marker.unit_normal);
            if !marker.unit_normal.iter().all(|v| v.is_finite())
                || (normal_norm - 1.0).abs() > 1.0e-6
            {
                errors.push(format!(
                    "mixed layer topology certificate v3 interface_marker '{}' unit_normal is not normalized",
                    marker.marker_name
                ));
            }
            if marker.facet_count == 0
                || !marker.area_m2.is_finite()
                || marker.area_m2 <= 0.0
                || !marker.max_in_plane_offset_m.is_finite()
                || marker.max_in_plane_offset_m < 0.0
                || !is_sha256_digest(&marker.interface_topology_digest)
            {
                errors.push(format!(
                    "mixed layer topology certificate v3 interface_marker '{}' has invalid facet/area/digest values",
                    marker.marker_name
                ));
            }
            match marker.pairing_kind.as_str() {
                "single_sided" => {
                    if marker.plus_object_id.is_some()
                        || marker.plus_facet_marker.is_some()
                        || !marker.facet_pairs.is_empty()
                        || marker.single_sided_facets.len() as u64 != marker.facet_count
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 single_sided interface '{}' has invalid facet payload",
                            marker.marker_name
                        ));
                    }
                }
                "conformal_shared" => {
                    if marker.plus_object_id.is_none()
                        || marker.plus_object_id.as_deref() == Some(marker.minus_object_id.as_str())
                        || marker.plus_facet_marker.is_some()
                        || !marker.facet_pairs.is_empty()
                        || marker.single_sided_facets.len() as u64 != marker.facet_count
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 conformal_shared interface '{}' has invalid facet payload",
                            marker.marker_name
                        ));
                    }
                }
                "matched_facet_pair" | "split_coincident_pair" => {
                    if marker.plus_object_id.is_none()
                        || marker.plus_object_id.as_deref() == Some(marker.minus_object_id.as_str())
                        || !marker.plus_facet_marker.is_some_and(|m| m > 0)
                        || !marker.single_sided_facets.is_empty()
                        || marker.facet_pairs.len() as u64 != marker.facet_count
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 paired interface '{}' has invalid facet_pairs payload",
                            marker.marker_name
                        ));
                    }
                }
                other => errors.push(format!(
                    "mixed layer topology certificate v3 interface '{}' has unsupported pairing_kind '{other}'",
                    marker.marker_name
                )),
            }
            match mixed_v3_interface_marker_digest(marker) {
                Ok(expected) if expected == marker.interface_topology_digest => {}
                Ok(_) => errors.push(format!(
                    "mixed layer topology certificate v3 interface '{}' interface_topology_digest is stale",
                    marker.marker_name
                )),
                Err(error) => errors.push(error),
            }
            interface_by_name.insert(marker.marker_name.as_str(), marker);
        }

        let mut spacer_ids = BTreeSet::new();
        for spacer in &self.spacer_regions {
            if spacer.spacer_id.trim().is_empty() || !spacer_ids.insert(spacer.spacer_id.clone()) {
                errors.push(
                    "mixed layer topology certificate v3 spacer_id is empty or duplicated"
                        .to_string(),
                );
            }
            if !matches!(
                spacer.spacer_kind.as_str(),
                "metallic_ohmic" | "tunnel_barrier" | "insulating"
            ) || !object_ids.contains(&spacer.lower_object_id)
                || !object_ids.contains(&spacer.upper_object_id)
                || spacer.lower_object_id == spacer.upper_object_id
                || !spacer.thickness_m.is_finite()
                || spacer.thickness_m <= 0.0
                || !spacer.z_bounds_m[0].is_finite()
                || !spacer.z_bounds_m[1].is_finite()
                || spacer.z_bounds_m[1] <= spacer.z_bounds_m[0]
                || spacer.prism_element_count == 0
                || !spacer.volume_m3.is_finite()
                || spacer.volume_m3 <= 0.0
                || interface_by_name
                    .get(spacer.interface_marker_name.as_str())
                    .is_none_or(|m| m.pairing_kind != "matched_facet_pair")
            {
                errors.push(format!(
                    "mixed layer topology certificate v3 spacer '{}' has invalid geometry or interface binding",
                    spacer.spacer_id
                ));
            }
        }

        let expected_pair_count = self
            .magnetic_regions
            .len()
            .saturating_mul(self.magnetic_regions.len().saturating_sub(1))
            / 2;
        if self.body_separation_pairs.len() != expected_pair_count {
            errors.push(
                "mixed layer topology certificate v3 body_separation_pairs coverage is incomplete"
                    .to_string(),
            );
        }
        let mut seen_pairs = BTreeSet::new();
        let mut has_split_interface = false;
        let mut has_conformal_contact = false;
        for pair in &self.body_separation_pairs {
            if pair.body_a >= pair.body_b
                || !object_ids.contains(&pair.body_a)
                || !object_ids.contains(&pair.body_b)
                || !seen_pairs.insert((pair.body_a.clone(), pair.body_b.clone()))
                || !pair.min_gap_m.is_finite()
                || pair.min_gap_m < 0.0
            {
                errors.push(
                    "mixed layer topology certificate v3 body_separation_pair ordering or bodies are invalid"
                        .to_string(),
                );
                continue;
            }
            match pair.contact_state.as_str() {
                "separated" => {
                    if pair.min_gap_m <= 0.0
                        || pair.shared_node_count != 0
                        || pair.spacer_id.is_some()
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 separated pair '{}'/'{}' must have positive gap and zero shared nodes",
                            pair.body_a, pair.body_b
                        ));
                    }
                }
                "spacer_coupled" => {
                    let valid_spacer = pair
                        .spacer_id
                        .as_ref()
                        .is_some_and(|id| spacer_ids.contains(id));
                    let valid_iface = pair
                        .interface_marker_name
                        .as_deref()
                        .and_then(|name| interface_by_name.get(name))
                        .is_some_and(|m| m.pairing_kind == "matched_facet_pair");
                    if pair.min_gap_m <= 0.0
                        || pair.shared_node_count != 0
                        || !valid_spacer
                        || !valid_iface
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 spacer_coupled pair '{}'/'{}' requires positive gap, zero shared nodes, valid spacer_id, and matched_facet_pair interface",
                            pair.body_a, pair.body_b
                        ));
                    }
                }
                "touching_conformal" => {
                    has_conformal_contact = true;
                    let valid_iface = pair
                        .interface_marker_name
                        .as_deref()
                        .and_then(|name| interface_by_name.get(name))
                        .is_some_and(|m| m.pairing_kind == "conformal_shared");
                    if pair.min_gap_m > 1.0e-15
                        || pair.shared_node_count == 0
                        || pair.spacer_id.is_some()
                        || !valid_iface
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 touching_conformal pair '{}'/'{}' requires zero gap, positive shared_node_count, and conformal_shared interface",
                            pair.body_a, pair.body_b
                        ));
                    }
                }
                "touching_split_interface" => {
                    has_split_interface = true;
                    let valid_iface = pair
                        .interface_marker_name
                        .as_deref()
                        .and_then(|name| interface_by_name.get(name))
                        .is_some_and(|m| m.pairing_kind == "split_coincident_pair");
                    if pair.min_gap_m > 1.0e-15
                        || pair.shared_node_count != 0
                        || pair.spacer_id.is_some()
                        || !valid_iface
                    {
                        errors.push(format!(
                            "mixed layer topology certificate v3 touching_split_interface pair '{}'/'{}' requires zero gap, zero shared nodes, and split_coincident_pair interface",
                            pair.body_a, pair.body_b
                        ));
                    }
                }
                other => errors.push(format!(
                    "mixed layer topology certificate v3 contact_state '{other}' is rejected fail-closed"
                )),
            }
        }
        if has_split_interface {
            let expected_digest = mixed_v3_scalar_tie_pairs_digest(&self.scalar_potential_tie_pairs);
            if self.scalar_potential_tie_pairs.is_empty()
                || self.scalar_potential_tie_pairs_digest.as_deref() != Some(expected_digest.as_str())
            {
                errors.push(
                    "mixed layer topology certificate v3 touching_split_interface requires valid scalar_potential_tie_pairs and digest"
                        .to_string(),
                );
            }
        } else if !self.scalar_potential_tie_pairs.is_empty()
            || self.scalar_potential_tie_pairs_digest.is_some()
        {
            errors.push(
                "mixed layer topology certificate v3 scalar_potential_tie_pairs must be empty without touching_split_interface"
                    .to_string(),
            );
        }

        let required_domains = vec![
            "Ms".to_string(),
            "Aex".to_string(),
            "alpha".to_string(),
            "Ku1".to_string(),
            "anisotropy_axis".to_string(),
        ];
        let mut material_objects = BTreeSet::new();
        for field in &self.body_material_fields {
            let Some(region) = self
                .magnetic_regions
                .iter()
                .find(|r| r.object_id == field.object_id)
            else {
                errors.push(format!(
                    "mixed layer topology certificate v3 material field '{}' references unknown body",
                    field.object_id
                ));
                continue;
            };
            if !material_objects.insert(field.object_id.clone())
                || field.field_basis != region.material_basis
                || !matches!(field.field_basis.as_str(), "body_owned_p1" | "element_dg0")
                || field.coefficient_domains != required_domains
                || field.air_interpolation_policy != "forbidden"
                || field.cross_body_interpolation_policy != "forbidden"
                || field.node_order_digest != region.node_order_digest
                || field.element_order_digest != region.element_order_digest
                || !is_sha256_digest(&field.field_digest)
                || !mixed_v3_body_material_values_are_valid(&field.values)
            {
                errors.push(format!(
                    "mixed layer topology certificate v3 material fields for '{}' are invalid",
                    field.object_id
                ));
            }
            if has_conformal_contact {
                let touches_conformal = self.body_separation_pairs.iter().any(|p| {
                    p.contact_state == "touching_conformal"
                        && (p.body_a == field.object_id || p.body_b == field.object_id)
                });
                if touches_conformal && field.field_basis != "element_dg0" {
                    errors.push(format!(
                        "mixed layer topology certificate v3 touching_conformal body '{}' requires field_basis='element_dg0' to preserve sharp Ms/Aex jumps",
                        field.object_id
                    ));
                }
            }
        }
        if material_objects.len() != object_ids.len() {
            errors.push(
                "mixed layer topology certificate v3 material field coverage is incomplete"
                    .to_string(),
            );
        }

        if !self.fallbacks_triggered.is_empty() {
            errors.push(
                "mixed layer topology certificate v3 must not contain fallbacks".to_string(),
            );
        }
        if !matches!(self.requested_algorithm_3d, 1 | 10)
            || self.transition_algorithm_3d != 1
            || !matches!(self.tetrahedral_algorithm_3d, 1 | 10)
            || (self.requested_algorithm_3d == 1 && self.tetrahedral_algorithm_3d != 1)
            || (self.requested_algorithm_3d == 10 && self.tetrahedral_algorithm_3d != 10)
        {
            errors.push(
                "mixed layer topology certificate v3 3D meshing algorithm policy is invalid"
                    .to_string(),
            );
        }
        if self.optimizer.as_deref().is_some_and(|v| v != "Gmsh")
            || (self.optimizer.is_none() && self.optimizer_iterations != 0)
            || (self.optimizer.is_some() && self.optimizer_iterations == 0)
        {
            errors.push(
                "mixed layer topology certificate v3 optimizer policy is invalid".to_string(),
            );
        }
        if self.deterministic_inputs
            != mixed_v3_deterministic_inputs_with_generator(
                &self.strategy,
                self.requested_algorithm_3d,
                self.transition_algorithm_3d,
                self.tetrahedral_algorithm_3d,
                self.optimizer.as_deref(),
                self.optimizer_iterations,
                &self.gmsh_version,
            )
        {
            errors.push(
                "mixed layer topology certificate v3 deterministic_inputs are stale".to_string(),
            );
        }
        if !matches!(self.requested_sweep_direction.as_str(), "auto" | "x" | "y" | "z")
            || !matches!(self.resolved_sweep_direction.as_str(), "x" | "y" | "z")
            || (self.requested_sweep_direction != "auto"
                && self.requested_sweep_direction != self.resolved_sweep_direction)
        {
            errors.push(
                "mixed layer topology certificate v3 sweep direction is invalid".to_string(),
            );
        }
        if self.has_airbox() {
            if !self.transition_shell_thickness_m.is_finite()
                || self.transition_shell_thickness_m <= 0.0
                || self.transition_shell_interface_tri3_count == 0
                || !self.air_volume_m3.is_finite()
                || self.air_volume_m3 <= 0.0
            {
                errors.push(
                    "mixed layer topology certificate v3 shared-airbox strategy requires positive transition shell and air volume"
                        .to_string(),
                );
            }
        } else if self.transition_shell_thickness_m != 0.0
            || self.transition_shell_interface_tri3_count != 0
            || !self.air_volume_m3.is_finite()
            || self.air_volume_m3 < 0.0
        {
            errors.push(
                "mixed layer topology certificate v3 body-only strategy requires zero transition shell"
                    .to_string(),
            );
        }
        for (name, value) in [
            ("magnetic_volume_m3", self.magnetic_volume_m3),
            ("expected_magnetic_volume_m3", self.expected_magnetic_volume_m3),
            ("shared_domain_volume_m3", self.shared_domain_volume_m3),
            (
                "expected_shared_domain_volume_m3",
                self.expected_shared_domain_volume_m3,
            ),
        ] {
            if !value.is_finite() || value <= 0.0 {
                errors.push(format!(
                    "mixed layer topology certificate v3 {name} must be finite and positive"
                ));
            }
        }
        if self.interface_marker == 0
            || self.outer_boundary_marker == 0
            || self.interface_marker == self.outer_boundary_marker
            || self.jacobian_minima_m3_by_family.is_empty()
            || self.scaled_jacobian_minima_by_family.is_empty()
            || self.scaled_jacobian_p05_by_family.is_empty()
            || self.quality_metric != MIXED_V3_QUALITY_METRIC
            || (self.gmsh_version != MIXED_V3_GMSH_VERSION
                && self.gmsh_version != MIXED_V3_ANALYTIC_VERSION)
            || self.effective_gmsh_thread_count != 1
        {
            errors.push(
                "mixed layer topology certificate v3 quality/realization proof is invalid"
                    .to_string(),
            );
        }
        if self.magnetic_bounds_relative_error < 0.0
            || self.magnetic_bounds_relative_error > 1.0e-8
            || self.airbox_bounds_relative_error < 0.0
            || self.airbox_bounds_relative_error > 1.0e-8
            || self.magnetic_relative_volume_error < 0.0
            || self.magnetic_relative_volume_error > 1.0e-8
            || self.shared_domain_relative_volume_error < 0.0
            || self.shared_domain_relative_volume_error > 1.0e-8
            || !self.marker_coverage_complete
            || self.nonconforming_face_count != 0
            || self.orphan_face_count != 0
            || self.nonmanifold_face_count != 0
            || self.coincident_interface_face_count != 0
        {
            errors.push(
                "mixed layer topology certificate v3 conformity/volume proof is invalid"
                    .to_string(),
            );
        }
        for value in self.scaled_jacobian_p05_by_family.values() {
            if !value.is_finite() || *value < MIXED_V3_SCALED_JACOBIAN_P05_MIN {
                errors.push(
                    "mixed layer topology certificate v3 scaled Jacobian p05 is below 0.1"
                        .to_string(),
                );
            }
        }
        if self.topology_fingerprint_version != "v3"
            || !is_sha256_digest(&self.topology_fingerprint)
            || !is_sha256_digest(&self.certificate_digest)
        {
            errors.push(
                "mixed layer topology certificate v3 fingerprint or certificate_digest is invalid"
                    .to_string(),
            );
        } else {
            match mixed_v3_certificate_digest(self) {
                Ok(expected) if expected == self.certificate_digest => {}
                Ok(_) => errors.push(
                    "mixed layer topology certificate v3 certificate_digest is stale".to_string(),
                ),
                Err(error) => errors.push(error),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

fn bounds_for_nodes(mesh: &MeshIR, nodes: &BTreeSet<u32>) -> Result<([f64; 3], [f64; 3]), String> {
    let first = nodes
        .iter()
        .next()
        .and_then(|node| mesh.nodes.get(*node as usize))
        .copied()
        .ok_or_else(|| "mixed v3 certificate requires non-empty body nodes".to_string())?;
    let mut minimum = first;
    let mut maximum = first;
    for node in nodes {
        let point = mesh
            .nodes
            .get(*node as usize)
            .copied()
            .ok_or_else(|| format!("mixed v3 certificate references missing node {node}"))?;
        for axis in 0..3 {
            if !point[axis].is_finite() {
                return Err(format!("mixed v3 certificate node {node} is non-finite"));
            }
            minimum[axis] = minimum[axis].min(point[axis]);
            maximum[axis] = maximum[axis].max(point[axis]);
        }
    }
    Ok((minimum, maximum))
}

fn body_aabb_gap(left: ([f64; 3], [f64; 3]), right: ([f64; 3], [f64; 3])) -> f64 {
    let mut squared = 0.0;
    for axis in 0..3 {
        let separation = (left.0[axis] - right.1[axis])
            .max(right.0[axis] - left.1[axis])
            .max(0.0);
        squared += separation * separation;
    }
    squared.sqrt()
}

fn compare_float(claimed: f64, actual: f64, name: &str, errors: &mut Vec<String>) {
    if !float_close(claimed, actual, 1.0e-12, 1.0e-30) {
        errors.push(format!("mixed v3 certificate {name} disagrees with mesh"));
    }
}

fn compare_float_map(
    claimed: &BTreeMap<String, f64>,
    actual: &BTreeMap<String, f64>,
    name: &str,
    relative: f64,
    absolute: f64,
    errors: &mut Vec<String>,
) {
    if claimed.len() != actual.len()
        || claimed.iter().any(|(key, value)| {
            actual
                .get(key)
                .is_none_or(|actual| !float_close(*value, *actual, relative, absolute))
        })
    {
        errors.push(format!("mixed v3 certificate {name} disagrees with mesh"));
    }
}

/// Validate the complete `mixed_layer_topology_certificate.v3` against the exact received mesh.
pub fn validate_mixed_layer_topology_certificate_v3_against_mesh(
    mesh: &MeshIR,
    certificate: &MixedLayerTopologyCertificateV3IR,
) -> Result<(), Vec<String>> {
    let mut errors = certificate.validate().err().unwrap_or_default();
    if let Err(mesh_errors) = validate_mesh_for_execution(mesh) {
        errors.extend(
            mesh_errors
                .into_iter()
                .map(|error| format!("mixed v3 mesh: {error}")),
        );
        return Err(errors);
    }
    if mesh.cells.mesh_parts.len() != mesh.cells.types.len()
        || mesh.element_markers.len() != mesh.cells.types.len()
        || mesh.facets.roles.len() != mesh.facets.types.len()
        || mesh.boundary_markers.len() != mesh.facets.types.len()
    {
        errors.push("mixed v3 mesh typed arrays are incomplete".to_string());
        return Err(errors);
    }

    let topology = match mesh.mixed_topology_fingerprint_v3() {
        Ok(value) => value,
        Err(error) => {
            errors.push(error);
            String::new()
        }
    };
    if topology.is_empty() || certificate.topology_fingerprint != topology {
        errors.push("mixed v3 topology fingerprint is stale".to_string());
    }

    let region_by_marker = certificate
        .magnetic_regions
        .iter()
        .map(|region| (region.body_marker, region))
        .collect::<BTreeMap<_, _>>();
    let region_by_object = certificate
        .magnetic_regions
        .iter()
        .map(|region| (region.object_id.as_str(), region))
        .collect::<BTreeMap<_, _>>();

    let mut body_nodes = BTreeMap::<u32, BTreeSet<u32>>::new();
    let mut body_elements = BTreeMap::<u32, Vec<u64>>::new();
    let mut records = Vec::with_capacity(mesh.cells.types.len());
    let mut marker_counts = BTreeMap::<String, BTreeMap<String, u64>>::new();
    let mut part_counts = BTreeMap::<String, BTreeMap<String, u64>>::new();
    let mut jacobians = BTreeMap::<String, Vec<f64>>::new();
    let mut scaled_jacobians = BTreeMap::<String, Vec<f64>>::new();
    let mut adjacency = BTreeMap::<Vec<u32>, Vec<FaceOwner>>::new();
    let mut magnetic_volume_by_marker = BTreeMap::<u32, CompensatedSum>::new();
    let mut shared_volume = CompensatedSum::default();
    let mut nonmagnetic_prism_count = 0u64;

    for (ordinal, cell_type) in mesh.cells.types.iter().copied().enumerate() {
        let marker = mesh.element_markers[ordinal];
        let part = mesh.cells.mesh_parts[ordinal];
        let legal = match part {
            FemCellMeshPartIR::Magnetic => {
                region_by_marker.contains_key(&marker)
                    && matches!(cell_type, FemCellTypeIR::Prism6 | FemCellTypeIR::Tet4)
            }
            FemCellMeshPartIR::TransitionAir => {
                marker == 0
                    && matches!(
                        cell_type,
                        FemCellTypeIR::Prism6 | FemCellTypeIR::Pyramid5 | FemCellTypeIR::Tet4
                    )
            }
            FemCellMeshPartIR::FarAir => {
                certificate.has_airbox() && marker == 0 && cell_type == FemCellTypeIR::Tet4
            }
        };
        if !legal {
            errors.push(format!(
                "mixed v3 cell {ordinal} has invalid mesh part/family/marker"
            ));
        }
        let Some(nodes) = mesh.cells.item_nodes(ordinal).map(|slice| slice.to_vec()) else {
            errors.push(format!("mixed v3 cell {ordinal} has invalid CSR"));
            continue;
        };
        let points = nodes
            .iter()
            .filter_map(|node| mesh.nodes.get(*node as usize).copied())
            .collect::<Vec<_>>();
        if points.len() != nodes.len() {
            errors.push(format!("mixed v3 cell {ordinal} references a missing node"));
            continue;
        }
        let jacobian_values = cell_jacobian_determinants(cell_type, &points);
        let scaled_values = cell_scaled_jacobians(cell_type, &points);
        if legal && (!finite_positive(&jacobian_values) || !finite_positive(&scaled_values)) {
            errors.push(format!(
                "mixed v3 cell {ordinal} has non-positive Jacobian evidence"
            ));
        }
        let volume = match cell_volume(cell_type, &points) {
            Ok(v) if legal && v.is_finite() && v > 0.0 => v,
            Ok(_) if !legal => 0.0,
            Ok(_) => {
                errors.push(format!("mixed v3 cell {ordinal} has invalid volume"));
                0.0
            }
            Err(error) => {
                errors.push(error);
                0.0
            }
        };
        if legal {
            let family = family_name(cell_type);
            *marker_counts
                .entry(marker.to_string())
                .or_default()
                .entry(family.to_string())
                .or_default() += 1;
            *part_counts
                .entry(part_name(part).to_string())
                .or_default()
                .entry(family.to_string())
                .or_default() += 1;
            jacobians
                .entry(family.to_string())
                .or_default()
                .extend(jacobian_values.iter().copied());
            scaled_jacobians
                .entry(family.to_string())
                .or_default()
                .extend(scaled_values.iter().copied());
            shared_volume.add(volume);
            if part == FemCellMeshPartIR::Magnetic {
                magnetic_volume_by_marker
                    .entry(marker)
                    .or_default()
                    .add(volume);
                body_nodes
                    .entry(marker)
                    .or_default()
                    .extend(nodes.iter().copied());
                let global_ordinal = mesh
                    .cells
                    .global_ordinals
                    .get(ordinal)
                    .copied()
                    .unwrap_or(ordinal as u64);
                body_elements
                    .entry(marker)
                    .or_default()
                    .push(global_ordinal);
            } else if cell_type == FemCellTypeIR::Prism6 {
                nonmagnetic_prism_count += 1;
            }
            for local_face in local_faces(cell_type) {
                let mut key = local_face.iter().map(|idx| nodes[*idx]).collect::<Vec<_>>();
                key.sort_unstable();
                adjacency.entry(key).or_default().push(FaceOwner {
                    cell: ordinal,
                    marker,
                    part,
                });
            }
        }
        records.push(CellRecord {
            marker,
            part,
            nodes,
        });
    }

    if part_counts
        .get("magnetic")
        .is_none_or(|counts| counts.is_empty())
    {
        errors.push("mixed v3 mesh must contain magnetic cells".to_string());
    }
    if certificate.has_airbox()
        && (part_counts
            .get("transition_air")
            .is_none_or(|counts| counts.is_empty())
            || part_counts
                .get("far_air")
                .is_none_or(|counts| counts.is_empty()))
    {
        errors.push(
            "mixed v3 shared-airbox mesh must contain magnetic, transition_air and far_air cells"
                .to_string(),
        );
    }
    let expected_spacer_prisms: u64 = certificate
        .spacer_regions
        .iter()
        .map(|s| s.prism_element_count)
        .sum();
    if nonmagnetic_prism_count != expected_spacer_prisms {
        errors.push(format!(
            "mixed v3 nonmagnetic spacer prism6 count {nonmagnetic_prism_count} disagrees with spacer_regions sum {expected_spacer_prisms}"
        ));
    }

    if certificate.cell_family_counts_by_marker != marker_counts {
        errors.push("mixed v3 certificate cell_family_counts_by_marker disagrees with mesh".to_string());
    }
    if certificate.cell_family_counts_by_part != part_counts {
        errors.push("mixed v3 certificate cell_family_counts_by_part disagrees with mesh".to_string());
    }

    let mut body_bounds = BTreeMap::<u32, ([f64; 3], [f64; 3])>::new();
    for region in &certificate.magnetic_regions {
        if marker_counts.get(&region.body_marker.to_string()) != Some(&region.cell_family_counts) {
            errors.push(format!(
                "mixed v3 region '{}' cell families disagree with mesh",
                region.object_id
            ));
        }
        let Some(nodes) = body_nodes.get(&region.body_marker) else {
            errors.push(format!(
                "mixed v3 region '{}' has no mesh cells",
                region.object_id
            ));
            continue;
        };
        let elements = body_elements
            .get(&region.body_marker)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if nodes.len() as u64 != region.node_count
            || elements.len() as u64 != region.element_count
            || mixed_v3_node_order_digest(nodes) != region.node_order_digest
            || mixed_v3_element_order_digest(elements) != region.element_order_digest
        {
            errors.push(format!(
                "mixed v3 region '{}' node/element counts or order digests disagree with mesh",
                region.object_id
            ));
        }
        let actual_volume = magnetic_volume_by_marker
            .get(&region.body_marker)
            .copied()
            .map(CompensatedSum::total)
            .unwrap_or(0.0);
        compare_float(
            region.volume_m3,
            actual_volume,
            &format!("region '{}' volume_m3", region.object_id),
            &mut errors,
        );
        match bounds_for_nodes(mesh, nodes) {
            Ok(bounds) => {
                body_bounds.insert(region.body_marker, bounds);
            }
            Err(error) => errors.push(error),
        }
        if let Some(sweep) = &region.exact_sweep {
            let axis = match sweep.sweep_direction_resolved.as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => continue,
            };
            let mut coordinates = nodes
                .iter()
                .filter_map(|node| mesh.nodes.get(*node as usize).map(|point| point[axis]))
                .collect::<Vec<_>>();
            coordinates.sort_by(f64::total_cmp);
            let mut planes = Vec::new();
            for coordinate in coordinates {
                if planes.last().is_none_or(|previous: &f64| {
                    (coordinate - *previous).abs() > sweep.plane_tolerance_m
                }) {
                    planes.push(coordinate);
                }
            }
            let planes_match = planes.len() == sweep.magnetic_plane_coordinates_m.len()
                && planes
                    .iter()
                    .zip(&sweep.magnetic_plane_coordinates_m)
                    .all(|(a, b)| (*a - *b).abs() <= sweep.plane_tolerance_m);
            if !planes_match
                || sweep.realized_layer_count as usize + 1 != planes.len()
                || sweep.topology_fingerprint != topology
                || sweep.node_order_digest != region.node_order_digest
            {
                errors.push(format!(
                    "mixed v3 exact sweep evidence for '{}' disagrees with mesh",
                    region.object_id
                ));
            }
        }
    }

    // Build facet lookup by global ordinal and verify facet counts & allowed interface markers.
    let mut allowed_interface_markers = BTreeSet::from([certificate.interface_marker]);
    for marker in &certificate.interface_markers {
        allowed_interface_markers.insert(marker.minus_facet_marker);
        if let Some(plus) = marker.plus_facet_marker {
            allowed_interface_markers.insert(plus);
        }
    }
    let mut facet_counts = BTreeMap::<String, BTreeMap<String, u64>>::new();
    let mut facet_by_global_ordinal = BTreeMap::<u64, usize>::new();
    let mut explicit =
        BTreeMap::<Vec<u32>, Vec<(usize, FemFacetRoleIR, u32, FemFacetTypeIR)>>::new();
    for ordinal in 0..mesh.facets.types.len() {
        let Some(nodes) = mesh.facets.item_nodes(ordinal).map(|slice| slice.to_vec()) else {
            errors.push(format!("mixed v3 facet {ordinal} has invalid CSR"));
            continue;
        };
        let global_ordinal = mesh
            .facets
            .global_ordinals
            .get(ordinal)
            .copied()
            .unwrap_or(ordinal as u64);
        facet_by_global_ordinal.insert(global_ordinal, ordinal);
        let mut key = nodes;
        key.sort_unstable();
        let family = match mesh.facets.types[ordinal] {
            FemFacetTypeIR::Tri3 => "tri3",
            FemFacetTypeIR::Tri6 => "tri6",
            FemFacetTypeIR::Quad4 => "quad4",
        };
        let role = mesh.facets.roles[ordinal];
        let role_name = match role {
            FemFacetRoleIR::Exterior => "exterior",
            FemFacetRoleIR::MaterialInterface => "material_interface",
            FemFacetRoleIR::PeriodicSeam => "periodic_seam",
        };
        *facet_counts
            .entry(format!("{role_name}:{}", mesh.boundary_markers[ordinal]))
            .or_default()
            .entry(family.to_string())
            .or_default() += 1;
        explicit.entry(key).or_default().push((
            ordinal,
            role,
            mesh.boundary_markers[ordinal],
            mesh.facets.types[ordinal],
        ));
    }
    if certificate.facet_family_counts_by_role_marker != facet_counts {
        errors.push(
            "mixed v3 certificate facet_family_counts_by_role_marker disagrees with mesh"
                .to_string(),
        );
    }

    // Verify face conformity allowing certified touching_conformal interfaces and split slits.
    let conformal_marker_pairs = certificate
        .body_separation_pairs
        .iter()
        .filter(|pair| pair.contact_state == "touching_conformal")
        .filter_map(|pair| {
            let a = region_by_object.get(pair.body_a.as_str())?.body_marker;
            let b = region_by_object.get(pair.body_b.as_str())?.body_marker;
            Some(if a <= b { (a, b) } else { (b, a) })
        })
        .collect::<BTreeSet<_>>();
    let mut split_facet_ordinals = certificate
        .interface_markers
        .iter()
        .filter(|m| m.pairing_kind == "split_coincident_pair")
        .flat_map(|m| {
            m.facet_pairs
                .iter()
                .flat_map(|p| [p.minus_facet_global_ordinal, p.plus_facet_global_ordinal])
        })
        .collect::<BTreeSet<_>>();
    if certificate.has_airbox() && !certificate.scalar_potential_tie_pairs.is_empty() {
        let tie_nodes: BTreeSet<u32> = certificate
            .scalar_potential_tie_pairs
            .iter()
            .flat_map(|&[a, b]| [a, b])
            .collect();
        for ordinal in 0..mesh.facets.types.len() {
            if mesh.facets.types[ordinal] == FemFacetTypeIR::Quad4
                && mesh.facets.roles[ordinal] == FemFacetRoleIR::MaterialInterface
                && mesh.boundary_markers[ordinal] == certificate.interface_marker
                && mesh
                    .facets
                    .item_nodes(ordinal)
                    .is_some_and(|nodes| nodes.iter().any(|v| tie_nodes.contains(v)))
            {
                let go = mesh
                    .facets
                    .global_ordinals
                    .get(ordinal)
                    .copied()
                    .unwrap_or(ordinal as u64);
                split_facet_ordinals.insert(go);
            }
        }
    }

    let mut nonconforming = 0u64;
    let mut orphan = 0u64;
    let mut nonmanifold = 0u64;
    let mut coincident = 0u64;
    let mut shell_faces = 0u64;
    for (key, owners) in &adjacency {
        if owners.len() > 2 {
            nonmanifold += 1;
        }
        let role_entries = explicit.get(key).map(Vec::as_slice).unwrap_or_default();
        let exterior_count = role_entries
            .iter()
            .filter(|(_, role, _, _)| *role == FemFacetRoleIR::Exterior)
            .count();
        let interface_count = role_entries
            .iter()
            .filter(|(_, role, _, _)| *role == FemFacetRoleIR::MaterialInterface)
            .count();
        if owners.len() == 1 {
            let is_split_slit = role_entries.iter().any(|(ord, role, _, _)| {
                let go = mesh.facets.global_ordinals.get(*ord).copied().unwrap_or(*ord as u64);
                *role == FemFacetRoleIR::MaterialInterface && split_facet_ordinals.contains(&go)
            });
            let is_body_only_interface = !certificate.has_airbox() && interface_count == 1;
            if exterior_count != 1 && !is_split_slit && !is_body_only_interface {
                nonconforming += 1;
            }
        }
        if owners.len() == 2 {
            let markers = owners.iter().map(|o| o.marker).collect::<BTreeSet<_>>();
            let parts = owners.iter().map(|o| o.part).collect::<BTreeSet<_>>();
            if parts
                == BTreeSet::from([FemCellMeshPartIR::TransitionAir, FemCellMeshPartIR::FarAir])
            {
                if key.len() == 3 {
                    shell_faces += 1;
                } else {
                    nonconforming += 1;
                }
            } else if markers.len() > 1 || parts.len() > 1 {
                let magnetic_air = owners
                    .iter()
                    .any(|o| o.part == FemCellMeshPartIR::Magnetic && region_by_marker.contains_key(&o.marker))
                    && owners.iter().any(|o| o.marker == 0);
                let certified_conformal = owners.len() == 2
                    && owners.iter().all(|o| o.part == FemCellMeshPartIR::Magnetic)
                    && {
                        let pair = if owners[0].marker <= owners[1].marker {
                            (owners[0].marker, owners[1].marker)
                        } else {
                            (owners[1].marker, owners[0].marker)
                        };
                        conformal_marker_pairs.contains(&pair)
                    };
                if magnetic_air || certified_conformal {
                    if interface_count != 1 {
                        nonconforming += 1;
                    }
                } else {
                    nonconforming += 1;
                }
            }
        }
        if role_entries.len() > 1 {
            let interface_duplicates = role_entries
                .iter()
                .filter(|(_, role, _, _)| *role == FemFacetRoleIR::MaterialInterface)
                .count();
            coincident += interface_duplicates.saturating_sub(1) as u64;
        }
    }
    for (key, role_entries) in &explicit {
        let owners = adjacency.get(key).map(Vec::as_slice).unwrap_or_default();
        if owners.is_empty() {
            orphan += role_entries.len() as u64;
        }
        for (ordinal, role, marker, _family) in role_entries {
            match role {
                FemFacetRoleIR::Exterior => {
                    if owners.len() != 1 || *marker != certificate.outer_boundary_marker {
                        nonconforming += 1;
                    }
                }
                FemFacetRoleIR::MaterialInterface => {
                    if !allowed_interface_markers.contains(marker) {
                        nonconforming += 1;
                    }
                    let go = mesh
                        .facets
                        .global_ordinals
                        .get(*ordinal)
                        .copied()
                        .unwrap_or(*ordinal as u64);
                    let valid_owner_count = if split_facet_ordinals.contains(&go)
                        || !certificate.has_airbox()
                    {
                        owners.len() == 1 || owners.len() == 2
                    } else {
                        owners.len() == 2
                    };
                    if !valid_owner_count {
                        nonconforming += 1;
                    }
                }
                FemFacetRoleIR::PeriodicSeam => {}
            }
        }
    }
    if nonconforming != certificate.nonconforming_face_count
        || orphan != certificate.orphan_face_count
        || nonmanifold != certificate.nonmanifold_face_count
        || coincident != certificate.coincident_interface_face_count
    {
        errors.push("mixed v3 conformity evidence disagrees with mesh".to_string());
    }
    if certificate.has_airbox() && shell_faces != certificate.transition_shell_interface_tri3_count
    {
        errors.push("mixed v3 transition shell facet count disagrees with mesh".to_string());
    }

    // Verify every InterfaceMarkerV3IR facet ordinal, node triple, marker, owner body, and area.
    for marker in &certificate.interface_markers {
        let Some(minus_region) = region_by_object.get(marker.minus_object_id.as_str()) else {
            continue;
        };
        let minus_nodes_set = body_nodes.get(&minus_region.body_marker);
        let plus_nodes_set = marker
            .plus_object_id
            .as_deref()
            .and_then(|id| region_by_object.get(id))
            .and_then(|r| body_nodes.get(&r.body_marker));

        let mut total_area = CompensatedSum::default();
        for pair in &marker.facet_pairs {
            let Some(&minus_ord) = facet_by_global_ordinal.get(&pair.minus_facet_global_ordinal)
            else {
                errors.push(format!(
                    "mixed v3 interface '{}' missing minus facet ordinal {}",
                    marker.marker_name, pair.minus_facet_global_ordinal
                ));
                continue;
            };
            let Some(&plus_ord) = facet_by_global_ordinal.get(&pair.plus_facet_global_ordinal)
            else {
                errors.push(format!(
                    "mixed v3 interface '{}' missing plus facet ordinal {}",
                    marker.marker_name, pair.plus_facet_global_ordinal
                ));
                continue;
            };
            if mesh.facets.types[minus_ord] != FemFacetTypeIR::Tri3
                || mesh.facets.types[plus_ord] != FemFacetTypeIR::Tri3
                || mesh.boundary_markers[minus_ord] != marker.minus_facet_marker
                || Some(mesh.boundary_markers[plus_ord]) != marker.plus_facet_marker
            {
                errors.push(format!(
                    "mixed v3 interface '{}' facet pair has wrong type or boundary marker",
                    marker.marker_name
                ));
                continue;
            }
            let minus_mesh_nodes = mesh.facets.item_nodes(minus_ord).unwrap_or(&[]);
            let plus_mesh_nodes = mesh.facets.item_nodes(plus_ord).unwrap_or(&[]);
            let mut m_sorted = pair.minus_nodes.to_vec();
            m_sorted.sort_unstable();
            let mut m_mesh_sorted = minus_mesh_nodes.to_vec();
            m_mesh_sorted.sort_unstable();
            let mut p_sorted = pair.plus_nodes.to_vec();
            p_sorted.sort_unstable();
            let mut p_mesh_sorted = plus_mesh_nodes.to_vec();
            p_mesh_sorted.sort_unstable();
            if m_sorted != m_mesh_sorted || p_sorted != p_mesh_sorted {
                errors.push(format!(
                    "mixed v3 interface '{}' facet pair nodes disagree with mesh facets",
                    marker.marker_name
                ));
                continue;
            }
            if minus_nodes_set.is_none_or(|set| !pair.minus_nodes.iter().all(|n| set.contains(n)))
                || plus_nodes_set.is_none_or(|set| !pair.plus_nodes.iter().all(|n| set.contains(n)))
            {
                errors.push(format!(
                    "mixed v3 interface '{}' facet pair nodes do not belong to claimed bodies",
                    marker.marker_name
                ));
            }
            if matches!(
                marker.pairing_kind.as_str(),
                "split_coincident_pair" | "matched_facet_pair"
            ) {
                let mut valid_coords = true;
                let mut m_pts = [[0.0_f64; 3]; 3];
                let mut p_pts = [[0.0_f64; 3]; 3];
                for k in 0..3 {
                    let Some(mp) = mesh.nodes.get(pair.minus_nodes[k] as usize).copied() else {
                        valid_coords = false;
                        break;
                    };
                    let Some(pp) = mesh.nodes.get(pair.plus_nodes[k] as usize).copied() else {
                        valid_coords = false;
                        break;
                    };
                    if !mp.iter().all(|c| c.is_finite()) || !pp.iter().all(|c| c.is_finite()) {
                        valid_coords = false;
                        break;
                    }
                    m_pts[k] = mp;
                    p_pts[k] = pp;
                }
                if !valid_coords {
                    errors.push(format!(
                        "mixed v3 interface '{}' facet pair references invalid node coordinates",
                        marker.marker_name
                    ));
                    continue;
                }
                if marker.pairing_kind == "split_coincident_pair" {
                    let tol = 1.0e-11_f64.max(1.0e-7 * marker.area_m2.max(0.0).sqrt());
                    for k in 0..3 {
                        let dx = m_pts[k][0] - p_pts[k][0];
                        let dy = m_pts[k][1] - p_pts[k][1];
                        let dz = m_pts[k][2] - p_pts[k][2];
                        if (dx * dx + dy * dy + dz * dz).sqrt() > tol {
                            errors.push(format!(
                                "mixed v3 interface '{}' split_coincident_pair vertex {} is not coincident with paired vertex",
                                marker.marker_name, k
                            ));
                            break;
                        }
                    }
                } else {
                    const PERMS: [[usize; 3]; 6] = [
                        [0, 1, 2],
                        [0, 2, 1],
                        [1, 0, 2],
                        [1, 2, 0],
                        [2, 0, 1],
                        [2, 1, 0],
                    ];
                    let dist2_perm = |perm: [usize; 3]| -> f64 {
                        (0..3)
                            .map(|k| {
                                let dx = m_pts[k][0] - p_pts[perm[k]][0];
                                let dy = m_pts[k][1] - p_pts[perm[k]][1];
                                let dz = m_pts[k][2] - p_pts[perm[k]][2];
                                dx * dx + dy * dy + dz * dz
                            })
                            .sum()
                    };
                    let ordered_d2 = dist2_perm([0, 1, 2]);
                    let best_d2 = PERMS
                        .iter()
                        .map(|&perm| dist2_perm(perm))
                        .fold(f64::INFINITY, f64::min);
                    if ordered_d2 > best_d2 * (1.0 + 1.0e-9) + 1.0e-24 {
                        errors.push(format!(
                            "mixed v3 interface '{}' matched_facet_pair vertices are not in minimum-distance 1-to-1 order",
                            marker.marker_name
                        ));
                    }
                }
            }
            match (
                triangle_area(mesh, pair.minus_nodes),
                triangle_area(mesh, pair.plus_nodes),
            ) {
                (Ok(am), Ok(ap)) => {
                    let mean_area = 0.5 * (am + ap);
                    if !float_close(pair.area_m2, mean_area, 1.0e-11, 1.0e-30) {
                        errors.push(format!(
                            "mixed v3 interface '{}' facet pair area disagrees with mesh",
                            marker.marker_name
                        ));
                    }
                    total_area.add(mean_area);
                }
                (Err(e), _) | (_, Err(e)) => errors.push(e),
            }
        }
        for facet in &marker.single_sided_facets {
            let Some(&ord) = facet_by_global_ordinal.get(&facet.facet_global_ordinal) else {
                errors.push(format!(
                    "mixed v3 interface '{}' missing single-sided facet ordinal {}",
                    marker.marker_name, facet.facet_global_ordinal
                ));
                continue;
            };
            if mesh.facets.types[ord] != FemFacetTypeIR::Tri3
                || mesh.boundary_markers[ord] != marker.minus_facet_marker
            {
                errors.push(format!(
                    "mixed v3 interface '{}' single-sided facet has wrong type or boundary marker",
                    marker.marker_name
                ));
                continue;
            }
            let mesh_nodes = mesh.facets.item_nodes(ord).unwrap_or(&[]);
            let mut f_sorted = facet.nodes.to_vec();
            f_sorted.sort_unstable();
            let mut m_sorted = mesh_nodes.to_vec();
            m_sorted.sort_unstable();
            if f_sorted != m_sorted {
                errors.push(format!(
                    "mixed v3 interface '{}' single-sided facet nodes disagree with mesh",
                    marker.marker_name
                ));
                continue;
            }
            if minus_nodes_set.is_none_or(|set| !facet.nodes.iter().all(|n| set.contains(n))) {
                errors.push(format!(
                    "mixed v3 interface '{}' single-sided facet nodes do not belong to minus_object_id",
                    marker.marker_name
                ));
            }
            match triangle_area(mesh, facet.nodes) {
                Ok(area) => {
                    if !float_close(facet.area_m2, area, 1.0e-11, 1.0e-30) {
                        errors.push(format!(
                            "mixed v3 interface '{}' single-sided facet area disagrees with mesh",
                            marker.marker_name
                        ));
                    }
                    total_area.add(area);
                }
                Err(e) => errors.push(e),
            }
        }
        compare_float(
            marker.area_m2,
            total_area.total(),
            &format!("interface '{}' area_m2", marker.marker_name),
            &mut errors,
        );
    }

    // Verify contact states, shared nodes, gaps, and split tie-pairs against realized mesh.
    let mut node_owners = BTreeMap::<u32, BTreeSet<u32>>::new();
    for record in &records {
        if record.part == FemCellMeshPartIR::Magnetic {
            for &node in &record.nodes {
                node_owners.entry(node).or_default().insert(record.marker);
            }
        }
    }
    let tie_pair_set: BTreeSet<(u32, u32)> = certificate
        .scalar_potential_tie_pairs
        .iter()
        .map(|&[a, b]| if a <= b { (a, b) } else { (b, a) })
        .collect();
    for pair in &certificate.body_separation_pairs {
        let Some(reg_a) = region_by_object.get(pair.body_a.as_str()) else {
            continue;
        };
        let Some(reg_b) = region_by_object.get(pair.body_b.as_str()) else {
            continue;
        };
        let Some(nodes_a) = body_nodes.get(&reg_a.body_marker) else {
            continue;
        };
        let Some(nodes_b) = body_nodes.get(&reg_b.body_marker) else {
            continue;
        };
        let actual_shared = nodes_a.intersection(nodes_b).count() as u64;
        if actual_shared != pair.shared_node_count {
            errors.push(format!(
                "mixed v3 body pair '{}'/'{}' shared_node_count {} disagrees with mesh {}",
                pair.body_a, pair.body_b, pair.shared_node_count, actual_shared
            ));
        }
        if let (Some(bounds_a), Some(bounds_b)) = (
            body_bounds.get(&reg_a.body_marker),
            body_bounds.get(&reg_b.body_marker),
        ) {
            let actual_gap = body_aabb_gap(*bounds_a, *bounds_b);
            if !float_close(pair.min_gap_m, actual_gap, 1.0e-11, 1.0e-15) {
                errors.push(format!(
                    "mixed v3 body pair '{}'/'{}' min_gap_m disagrees with mesh",
                    pair.body_a, pair.body_b
                ));
            }
        }
        if pair.contact_state == "touching_split_interface" {
            if let Some(iface_name) = pair.interface_marker_name.as_deref() {
                if let Some(iface) = certificate.interface_marker_by_name(iface_name) {
                    for fp in &iface.facet_pairs {
                        for k in 0..3 {
                            let u = fp.minus_nodes[k];
                            let v = fp.plus_nodes[k];
                            let key = if u <= v { (u, v) } else { (v, u) };
                            if u == v || !tie_pair_set.contains(&key) {
                                errors.push(format!(
                                    "mixed v3 touching_split_interface '{}' missing scalar_potential_tie_pair ({u}, {v})",
                                    iface.marker_name
                                ));
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    // Reject any uncertified shared magnetic node between distinct bodies.
    for (node, markers) in &node_owners {
        if markers.len() <= 1 {
            continue;
        }
        let marker_vec: Vec<u32> = markers.iter().copied().collect();
        for i in 0..marker_vec.len() {
            for j in (i + 1)..marker_vec.len() {
                let pair = (marker_vec[i], marker_vec[j]);
                if !conformal_marker_pairs.contains(&pair) {
                    errors.push(format!(
                        "mixed v3 magnetic node {node} is shared by uncertified body markers {:?}",
                        pair
                    ));
                }
            }
        }
    }

    // Verify body material field digests against packed topology.
    for region in &certificate.magnetic_regions {
        if let Some(field) = certificate
            .body_material_fields
            .iter()
            .find(|f| f.object_id == region.object_id)
        {
            match mixed_v3_body_material_field_digest(
                field,
                &certificate.topology_fingerprint_version,
                &topology,
                region.body_marker,
                region.material_marker,
            ) {
                Ok(expected) if expected == field.field_digest => {}
                Ok(_) => errors.push(format!(
                    "mixed v3 body material field_digest for '{}' is stale",
                    region.object_id
                )),
                Err(error) => errors.push(error),
            }
        }
    }

    // Verify volume and Jacobian quality proofs.
    let shared_volume_total = shared_volume.total();
    let magnetic_volume_total = compensated_sum(
        magnetic_volume_by_marker
            .values()
            .copied()
            .map(CompensatedSum::total),
    );
    let air_volume_total = (shared_volume_total - magnetic_volume_total).max(0.0);
    compare_float(
        certificate.magnetic_volume_m3,
        magnetic_volume_total,
        "magnetic_volume_m3",
        &mut errors,
    );
    compare_float(
        certificate.shared_domain_volume_m3,
        shared_volume_total,
        "shared_domain_volume_m3",
        &mut errors,
    );
    compare_float(
        certificate.air_volume_m3,
        air_volume_total,
        "air_volume_m3",
        &mut errors,
    );
    compare_float_map(
        &certificate.jacobian_minima_m3_by_family,
        &jacobians
            .iter()
            .filter_map(|(family, values)| {
                values
                    .iter()
                    .copied()
                    .min_by(f64::total_cmp)
                    .map(|value| (family.clone(), value))
            })
            .collect(),
        "jacobian_minima_m3_by_family",
        1.0e-12,
        1.0e-30,
        &mut errors,
    );
    compare_float_map(
        &certificate.scaled_jacobian_minima_by_family,
        &scaled_jacobians
            .iter()
            .filter_map(|(family, values)| {
                values
                    .iter()
                    .copied()
                    .min_by(f64::total_cmp)
                    .map(|value| (family.clone(), value))
            })
            .collect(),
        "scaled_jacobian_minima_by_family",
        1.0e-12,
        f64::EPSILON * 16.0,
        &mut errors,
    );
    let scaled_p05 = scaled_jacobians
        .iter_mut()
        .filter_map(|(family, values)| percentile05(values).map(|value| (family.clone(), value)))
        .collect::<BTreeMap<_, _>>();
    compare_float_map(
        &certificate.scaled_jacobian_p05_by_family,
        &scaled_p05,
        "scaled_jacobian_p05_by_family",
        1.0e-12,
        f64::EPSILON * 16.0,
        &mut errors,
    );
    if scaled_p05
        .values()
        .any(|value| *value < MIXED_V3_SCALED_JACOBIAN_P05_MIN)
    {
        errors.push("mixed v3 scaled Jacobian p05 is below 0.1".to_string());
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FemConnectivityIR, FemFacetConnectivityIR};
    use std::collections::HashMap;

    fn sample_two_layer_spacer_prism_mesh() -> (MeshIR, MixedLayerTopologyCertificateV3IR) {
        // Two coaxial triangular prisms (markers 1 and 2) separated by a 1-layer
        // nonmagnetic prism6 spacer (marker 0, TransitionAir) with tapered top radius.
        let nodes = vec![
            // z = 0.0 (layer 1 bottom, r = 1.0)
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            // z = 1.0 (layer 1 top / spacer bottom, r = 0.95)
            [0.0, 0.0, 1.0],
            [0.95, 0.0, 1.0],
            [0.0, 0.95, 1.0],
            // z = 1.5 (spacer top / layer 2 bottom, r = 0.925)
            [0.0, 0.0, 1.5],
            [0.925, 0.0, 1.5],
            [0.0, 0.925, 1.5],
            // z = 2.5 (layer 2 top, r = 0.875)
            [0.0, 0.0, 2.5],
            [0.875, 0.0, 2.5],
            [0.0, 0.875, 2.5],
        ];
        let cells = FemConnectivityIR {
            types: vec![
                FemCellTypeIR::Prism6,
                FemCellTypeIR::Prism6,
                FemCellTypeIR::Prism6,
            ],
            offsets: vec![0, 6, 12, 18],
            nodes: vec![
                0, 1, 2, 3, 4, 5, // layer 1
                3, 4, 5, 6, 7, 8, // spacer
                6, 7, 8, 9, 10, 11, // layer 2
            ],
            global_ordinals: vec![0, 1, 2],
            mesh_parts: vec![
                FemCellMeshPartIR::Magnetic,
                FemCellMeshPartIR::TransitionAir,
                FemCellMeshPartIR::Magnetic,
            ],
        };
        let facets = FemFacetConnectivityIR {
            types: vec![
                FemFacetTypeIR::Tri3,  // 0: Gamma_IrMn bottom cap
                FemFacetTypeIR::Tri3,  // 1: Gamma_Ru minus
                FemFacetTypeIR::Tri3,  // 2: Gamma_Ru plus
                FemFacetTypeIR::Tri3,  // 3: top exterior cap
                FemFacetTypeIR::Quad4, // 4..12: lateral exterior quads
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
            ],
            roles: vec![
                FemFacetRoleIR::MaterialInterface,
                FemFacetRoleIR::MaterialInterface,
                FemFacetRoleIR::MaterialInterface,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
            ],
            offsets: vec![0, 3, 6, 9, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48],
            nodes: vec![
                0, 1, 2, // 0
                3, 4, 5, // 1
                6, 7, 8, // 2
                9, 10, 11, // 3
                0, 1, 4, 3, // 4
                1, 2, 5, 4, // 5
                2, 0, 3, 5, // 6
                3, 4, 7, 6, // 7
                4, 5, 8, 7, // 8
                5, 3, 6, 8, // 9
                6, 7, 10, 9, // 10
                7, 8, 11, 10, // 11
                8, 6, 9, 11, // 12
            ],
            global_ordinals: (0..13).collect(),
        };
        let boundary_markers = vec![101, 102, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2];
        let mesh = MeshIR {
            mesh_name: "tapered-mtj-stack".to_string(),
            nodes,
            cells,
            element_markers: vec![1, 0, 2],
            facets,
            boundary_markers,
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };

        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nodes1: BTreeSet<u32> = [0, 1, 2, 3, 4, 5].into_iter().collect();
        let nodes2: BTreeSet<u32> = [6, 7, 8, 9, 10, 11].into_iter().collect();
        let nod1 = mixed_v3_node_order_digest(&nodes1);
        let nod2 = mixed_v3_node_order_digest(&nodes2);
        let eod1 = mixed_v3_element_order_digest(&[0]);
        let eod2 = mixed_v3_element_order_digest(&[2]);

        let vol_of = |ord: usize| {
            let ns = mesh.cells.item_nodes(ord).unwrap();
            let pts: Vec<_> = ns.iter().map(|n| mesh.nodes[*n as usize]).collect();
            cell_volume(FemCellTypeIR::Prism6, &pts).unwrap()
        };
        let v1 = vol_of(0);
        let vs = vol_of(1);
        let v2 = vol_of(2);
        let mut all_j = Vec::new();
        let mut all_sj = Vec::new();
        for ord in 0..3 {
            let ns = mesh.cells.item_nodes(ord).unwrap();
            let pts: Vec<_> = ns.iter().map(|n| mesh.nodes[*n as usize]).collect();
            all_j.extend(cell_jacobian_determinants(FemCellTypeIR::Prism6, &pts));
            all_sj.extend(cell_scaled_jacobians(FemCellTypeIR::Prism6, &pts));
        }
        let jmin = all_j.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjmin = all_sj.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjp05 = percentile05(&mut all_sj.clone()).unwrap();

        let area0 = triangle_area(&mesh, [0, 1, 2]).unwrap();
        let area_ru = 0.5
            * (triangle_area(&mesh, [3, 4, 5]).unwrap() + triangle_area(&mesh, [6, 7, 8]).unwrap());
        let mut gamma_irmn = InterfaceMarkerV3IR {
            marker_name: "Gamma_IrMn".to_string(),
            minus_facet_marker: 101,
            plus_facet_marker: None,
            minus_object_id: "rl".to_string(),
            plus_object_id: None,
            unit_normal: [0.0, 0.0, -1.0],
            pairing_kind: "single_sided".to_string(),
            facet_count: 1,
            area_m2: area0,
            max_in_plane_offset_m: 0.0,
            facet_pairs: Vec::new(),
            single_sided_facets: vec![InterfaceSingleFacetV3IR {
                facet_global_ordinal: 0,
                nodes: [0, 1, 2],
                area_m2: area0,
            }],
            interface_topology_digest: String::new(),
        };
        gamma_irmn.interface_topology_digest =
            mixed_v3_interface_marker_digest(&gamma_irmn).unwrap();

        let mut gamma_ru = InterfaceMarkerV3IR {
            marker_name: "Gamma_Ru".to_string(),
            minus_facet_marker: 102,
            plus_facet_marker: Some(103),
            minus_object_id: "rl".to_string(),
            plus_object_id: Some("fl".to_string()),
            unit_normal: [0.0, 0.0, 1.0],
            pairing_kind: "matched_facet_pair".to_string(),
            facet_count: 1,
            area_m2: area_ru,
            max_in_plane_offset_m: 0.025,
            facet_pairs: vec![InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: 1,
                plus_facet_global_ordinal: 2,
                minus_nodes: [3, 4, 5],
                plus_nodes: [6, 7, 8],
                area_m2: area_ru,
            }],
            single_sided_facets: Vec::new(),
            interface_topology_digest: String::new(),
        };
        gamma_ru.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_ru).unwrap();

        let make_mat = |object_id: &str, nod: &str, eod: &str, marker: u32, ms: f64| {
            let mut field = BodyMaterialFieldV3IR {
                object_id: object_id.to_string(),
                field_basis: "body_owned_p1".to_string(),
                coefficient_domains: vec![
                    "Ms".to_string(),
                    "Aex".to_string(),
                    "alpha".to_string(),
                    "Ku1".to_string(),
                    "anisotropy_axis".to_string(),
                ],
                air_interpolation_policy: "forbidden".to_string(),
                cross_body_interpolation_policy: "forbidden".to_string(),
                node_order_digest: nod.to_string(),
                element_order_digest: eod.to_string(),
                field_digest: String::new(),
                values: BTreeMap::from([
                    ("Ms".to_string(), json!(ms)),
                    ("Aex".to_string(), json!(1.5e-11)),
                    ("alpha".to_string(), json!(0.01)),
                    ("Ku1".to_string(), json!(0.0)),
                    ("anisotropy_axis".to_string(), json!([0.0, 0.0, 1.0])),
                ]),
            };
            field.field_digest =
                mixed_v3_body_material_field_digest(&field, "v3", &topo, marker, marker).unwrap();
            field
        };

        let mut cert = MixedLayerTopologyCertificateV3IR {
            schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
            certificate_status: "accepted".to_string(),
            magnetic_regions: vec![
                MagneticRegionV3IR {
                    object_id: "fl".to_string(),
                    body_marker: 2,
                    material_marker: 2,
                    geometry_kind: "cone_frustum".to_string(),
                    frustum_radii_m: Some([0.925, 0.875]),
                    material_basis: "body_owned_p1".to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v2,
                    node_order_digest: nod2.clone(),
                    element_order_digest: eod2.clone(),
                    exact_sweep: Some(ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![1.5, 2.5],
                        plane_tolerance_m: 1.0e-9,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod2.clone(),
                    }),
                },
                MagneticRegionV3IR {
                    object_id: "rl".to_string(),
                    body_marker: 1,
                    material_marker: 1,
                    geometry_kind: "cone_frustum".to_string(),
                    frustum_radii_m: Some([1.0, 0.95]),
                    material_basis: "body_owned_p1".to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v1,
                    node_order_digest: nod1.clone(),
                    element_order_digest: eod1.clone(),
                    exact_sweep: Some(ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![0.0, 1.0],
                        plane_tolerance_m: 1.0e-9,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod1.clone(),
                    }),
                },
            ],
            spacer_regions: vec![SpacerRegionV3IR {
                spacer_id: "ru_spacer".to_string(),
                spacer_kind: "metallic_ohmic".to_string(),
                lower_object_id: "rl".to_string(),
                upper_object_id: "fl".to_string(),
                thickness_m: 0.5,
                z_bounds_m: [1.0, 1.5],
                prism_element_count: 1,
                volume_m3: vs,
                interface_marker_name: "Gamma_Ru".to_string(),
            }],
            body_separation_pairs: vec![BodyPairContactV3IR {
                body_a: "fl".to_string(),
                body_b: "rl".to_string(),
                contact_state: "spacer_coupled".to_string(),
                min_gap_m: 0.5,
                shared_node_count: 0,
                spacer_id: Some("ru_spacer".to_string()),
                interface_marker_name: Some("Gamma_Ru".to_string()),
            }],
            interface_markers: vec![gamma_irmn, gamma_ru],
            body_material_fields: vec![
                make_mat("fl", &nod2, &eod2, 2, 8.0e5),
                make_mat("rl", &nod1, &eod1, 1, 1.2e6),
            ],
            scalar_potential_tie_pairs: Vec::new(),
            scalar_potential_tie_pairs_digest: None,
            requested_algorithm_3d: 1,
            transition_algorithm_3d: 1,
            tetrahedral_algorithm_3d: 1,
            optimizer: None,
            optimizer_iterations: 0,
            requested_sweep_direction: "z".to_string(),
            resolved_sweep_direction: "z".to_string(),
            transition_shell_thickness_m: 0.0,
            transition_shell_interface_tri3_count: 0,
            interface_marker: 10,
            outer_boundary_marker: 2,
            magnetic_bounds_min_m: [0.0, 0.0, 0.0],
            magnetic_bounds_max_m: [1.0, 1.0, 2.5],
            airbox_bounds_min_m: [0.0, 0.0, 0.0],
            airbox_bounds_max_m: [1.0, 1.0, 2.5],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
            quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
            scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
            scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
            magnetic_volume_m3: v1 + v2,
            expected_magnetic_volume_m3: v1 + v2,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: vs,
            shared_domain_volume_m3: v1 + vs + v2,
            expected_shared_domain_volume_m3: v1 + vs + v2,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            deterministic_inputs: mixed_v3_deterministic_inputs(
                MIXED_V3_STRATEGY_BODY_ONLY,
                1,
                1,
                1,
                None,
                0,
            ),
            fallbacks_triggered: Vec::new(),
            topology_fingerprint_version: "v3".to_string(),
            topology_fingerprint: topo,
            certificate_digest: String::new(),
            gmsh_version: MIXED_V3_GMSH_VERSION.to_string(),
            strategy: MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
            effective_gmsh_thread_count: 1,
            cell_family_counts_by_marker: BTreeMap::from([
                ("0".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
                ("1".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
                ("2".to_string(), BTreeMap::from([("prism6".to_string(), 1)])),
            ]),
            cell_family_counts_by_part: BTreeMap::from([
                (
                    "magnetic".to_string(),
                    BTreeMap::from([("prism6".to_string(), 2)]),
                ),
                (
                    "transition_air".to_string(),
                    BTreeMap::from([("prism6".to_string(), 1)]),
                ),
            ]),
            facet_family_counts_by_role_marker: BTreeMap::from([
                (
                    "exterior:2".to_string(),
                    BTreeMap::from([("quad4".to_string(), 9), ("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:101".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:102".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
                (
                    "material_interface:103".to_string(),
                    BTreeMap::from([("tri3".to_string(), 1)]),
                ),
            ]),
        };
        cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
        (mesh, cert)
    }

    #[test]
    fn mixed_v3_tapered_spacer_stack_validates_against_mesh() {
        let (mesh, cert) = sample_two_layer_spacer_prism_mesh();
        validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
            .expect("valid v3 tapered spacer stack must pass");
    }

    #[test]
    fn mixed_v3_rejects_tampered_interface_digest() {
        let (mesh, mut cert) = sample_two_layer_spacer_prism_mesh();
        cert.interface_markers[1].interface_topology_digest =
            format!("sha256:{}", "0".repeat(64));
        cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
        let errors = validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
            .expect_err("tampered interface digest must fail closed");
        assert!(errors
            .iter()
            .any(|e| e.contains("interface_topology_digest is stale")));
    }

    #[test]
    fn mixed_v3_rejects_touching_conformal_with_p1_basis() {
        let (_, mut cert) = sample_two_layer_spacer_prism_mesh();
        cert.spacer_regions.clear();
        cert.interface_markers[1].pairing_kind = "conformal_shared".to_string();
        cert.interface_markers[1].plus_facet_marker = None;
        cert.interface_markers[1].facet_pairs.clear();
        cert.interface_markers[1].single_sided_facets = vec![InterfaceSingleFacetV3IR {
            facet_global_ordinal: 1,
            nodes: [3, 4, 5],
            area_m2: cert.interface_markers[1].area_m2,
        }];
        cert.interface_markers[1].interface_topology_digest =
            mixed_v3_interface_marker_digest(&cert.interface_markers[1]).unwrap();
        cert.body_separation_pairs[0].contact_state = "touching_conformal".to_string();
        cert.body_separation_pairs[0].min_gap_m = 0.0;
        cert.body_separation_pairs[0].shared_node_count = 3;
        cert.body_separation_pairs[0].spacer_id = None;
        cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
        let errors = cert
            .validate()
            .expect_err("touching_conformal with body_owned_p1 must fail closed");
        assert!(errors.iter().any(|e| e.contains("element_dg0")));
    }
}
