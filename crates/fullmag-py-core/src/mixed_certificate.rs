use fullmag_ir::{
    compute_mixed_certificate_evidence,
    validate_mixed_layer_topology_certificate_and_compute_evidence,
    validate_mixed_layer_topology_certificate_v2_against_mesh,
    validate_mixed_layer_topology_certificate_v3_against_mesh, validate_mixed_mesh_semantics,
    FemCellMeshPartIR, FemCellTypeIR, FemConnectivityIR, FemFacetConnectivityIR, FemFacetRoleIR,
    FemFacetTypeIR, MeshIR, MeshPeriodicBoundaryPairIR, MeshPeriodicNodePairIR,
    MixedCertificateEvidenceV1, MixedLayerTopologyCertificateV1IR,
    MixedLayerTopologyCertificateV2IR, MixedLayerTopologyCertificateV3IR,
};
use numpy::{PyReadonlyArray1, PyReadonlyArray2, PyUntypedArrayMethods};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

#[cfg(test)]
use std::cell::Cell;

const CERTIFIER_ALGORITHM_ID: &str = "fullmag.mixed-certificate.rust-rayon.v1";
const CERTIFICATE_RESULT_SCHEMA: &str = "fullmag.mixed-certificate-native-result.v1";
const CERTIFIER_V2_ALGORITHM_ID: &str = "fullmag.mixed-certificate-v2.rust-rayon.v1";
const CERTIFICATE_V2_RESULT_SCHEMA: &str = "fullmag.mixed-certificate-v2-native-result.v1";
const CERTIFIER_V3_ALGORITHM_ID: &str = "fullmag.mixed-certificate-v3.rust-rayon.v1";
const CERTIFICATE_V3_RESULT_SCHEMA: &str = "fullmag.mixed-certificate-v3-native-result.v1";
const CERTIFICATE_JSON_MAX_BYTES: usize = 1024 * 1024;
const PREFLIGHT_RESULT_SCHEMA: &str = "fullmag.mixed-preflight-native-result.v1";
const CELL_TOPOLOGY_CODES: [(&str, u8, FemCellTypeIR); 4] = [
    ("tet4", 1, FemCellTypeIR::Tet4),
    ("prism6", 2, FemCellTypeIR::Prism6),
    ("pyramid5", 3, FemCellTypeIR::Pyramid5),
    ("hex8", 4, FemCellTypeIR::Hex8),
];
const FACET_TOPOLOGY_CODES: [(&str, u8, FemFacetTypeIR); 2] = [
    ("tri3", 11, FemFacetTypeIR::Tri3),
    ("quad4", 12, FemFacetTypeIR::Quad4),
];

#[derive(Debug, Deserialize)]
struct CellRegionMetadata {
    id: i64,
    marker: i64,
    mesh_part: String,
}

#[derive(Debug, Deserialize)]
struct TypedMeshMetadata {
    #[serde(default = "default_mesh_name")]
    mesh_name: String,
    cell_regions: Vec<CellRegionMetadata>,
    facet_roles_by_marker: BTreeMap<String, String>,
    #[serde(default)]
    periodic_boundary_pairs: Vec<MeshPeriodicBoundaryPairIR>,
    #[serde(default)]
    periodic_node_pairs: Vec<MeshPeriodicNodePairIR>,
}

fn default_mesh_name() -> String {
    "mixed-mesh".to_string()
}

#[derive(Clone, Copy)]
struct TypedMeshSlices<'a> {
    node_ids: &'a [i64],
    node_coordinates: &'a [f64],
    node_coordinate_shape: [usize; 2],
    cell_global_ordinals: &'a [i64],
    cell_topology_codes: &'a [u8],
    cell_region_ids: &'a [i64],
    cell_offsets: &'a [i64],
    cell_connectivity: &'a [i64],
    facet_global_ordinals: &'a [i64],
    facet_topology_codes: &'a [u8],
    facet_marker_ids: &'a [i64],
    facet_offsets: &'a [i64],
    facet_connectivity: &'a [i64],
}

#[derive(Debug, Serialize)]
struct NativeCertificateResult {
    schema_version: &'static str,
    evidence: MixedCertificateEvidenceV1,
    topology_fingerprint_v3: String,
    certificate_payload_sha256: Option<String>,
    algorithm_id: &'static str,
    rayon_threads: usize,
    elapsed_ns: u64,
    validated_claimed_certificate: bool,
}

#[derive(Debug, Serialize)]
struct NativeCertificateV2Result {
    schema_version: &'static str,
    topology_fingerprint_version: String,
    topology_fingerprint: String,
    certificate_payload_sha256: String,
    algorithm_id: &'static str,
    rayon_threads: usize,
    elapsed_ns: u64,
    validated_claimed_certificate: bool,
}

#[derive(Debug, Serialize)]
struct NativeCertificateV3Result {
    schema_version: &'static str,
    topology_fingerprint_version: String,
    topology_fingerprint: String,
    certificate_payload_sha256: String,
    algorithm_id: &'static str,
    rayon_threads: usize,
    elapsed_ns: u64,
    validated_claimed_certificate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct NativeMeshCounts {
    nodes: usize,
    cells: usize,
    facets: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreflightExpected {
    counts: NativeMeshCounts,
    topology_fingerprint_v3: String,
    #[serde(default)]
    interface_marker: Option<u32>,
    #[serde(default)]
    outer_marker: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreflightEnvelope {
    metadata: TypedMeshMetadata,
    expected: PreflightExpected,
}

#[derive(Debug, Serialize)]
struct NativePreflightResult {
    schema_version: &'static str,
    counts: NativeMeshCounts,
    topology_fingerprint_v3: String,
    elapsed_ns: u64,
}

fn decode_cell_topology_code(code: u8) -> Result<FemCellTypeIR, String> {
    CELL_TOPOLOGY_CODES
        .iter()
        .find_map(|(_, candidate, cell_type)| (*candidate == code).then_some(*cell_type))
        .ok_or_else(|| format!("unknown cell topology code {code}"))
}

fn decode_facet_topology_code(code: u8) -> Result<FemFacetTypeIR, String> {
    FACET_TOPOLOGY_CODES
        .iter()
        .find_map(|(_, candidate, facet_type)| (*candidate == code).then_some(*facet_type))
        .ok_or_else(|| format!("unknown facet topology code {code}"))
}

#[pyfunction]
pub(crate) fn mixed_mesh_topology_codes_json() -> PyResult<String> {
    let cells = CELL_TOPOLOGY_CODES
        .iter()
        .map(|(name, code, _)| (*name, *code))
        .collect::<BTreeMap<_, _>>();
    let facets = FACET_TOPOLOGY_CODES
        .iter()
        .map(|(name, code, _)| (*name, *code))
        .collect::<BTreeMap<_, _>>();
    serde_json::to_string(&serde_json::json!({"cells": cells, "facets": facets}))
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

fn parse_mesh_part(value: &str) -> Result<FemCellMeshPartIR, String> {
    match value {
        "magnetic" => Ok(FemCellMeshPartIR::Magnetic),
        "transition_air" => Ok(FemCellMeshPartIR::TransitionAir),
        "far_air" => Ok(FemCellMeshPartIR::FarAir),
        other => Err(format!("unknown cell mesh part {other}")),
    }
}

fn parse_facet_role(value: &str) -> Result<FemFacetRoleIR, String> {
    match value {
        "exterior" => Ok(FemFacetRoleIR::Exterior),
        "material_interface" => Ok(FemFacetRoleIR::MaterialInterface),
        "periodic_seam" => Ok(FemFacetRoleIR::PeriodicSeam),
        other => Err(format!("unknown facet role {other}")),
    }
}

fn validate_csr_offsets(
    label: &str,
    item_count: usize,
    offsets: &[i64],
    connectivity_len: usize,
) -> Result<Vec<u32>, String> {
    if offsets.len() != item_count + 1 {
        return Err(format!(
            "{label} CSR offsets length {} does not match item count {} plus one",
            offsets.len(),
            item_count
        ));
    }
    if offsets.first().copied() != Some(0) {
        return Err(format!("{label} CSR offsets must start at zero"));
    }
    if offsets.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(format!("{label} CSR offsets must be nondecreasing"));
    }
    let terminal = *offsets.last().unwrap_or(&-1);
    if terminal < 0 || terminal as usize != connectivity_len {
        return Err(format!(
            "{label} CSR terminal offset {terminal} does not match connectivity length {connectivity_len}"
        ));
    }
    offsets
        .iter()
        .map(|value| {
            u32::try_from(*value)
                .map_err(|_| format!("{label} CSR offset {value} is outside u32 range"))
        })
        .collect()
}

fn copy_global_ordinals(label: &str, values: &[i64]) -> Result<Vec<u64>, String> {
    let copied = values
        .iter()
        .map(|value| {
            u64::try_from(*value)
                .map_err(|_| format!("{label} global ordinal {value} must be non-negative"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if copied.iter().copied().collect::<BTreeSet<_>>().len() != copied.len() {
        return Err(format!("{label} global ordinals must be unique"));
    }
    Ok(copied)
}

enum NodeIdLookup {
    Dense { node_count: u32 },
    Sparse(BTreeMap<i64, u32>),
}

fn build_node_id_lookup(node_ids: &[i64]) -> Result<NodeIdLookup, String> {
    let node_count =
        u32::try_from(node_ids.len()).map_err(|_| "node count exceeds u32 range".to_string())?;
    if node_ids
        .iter()
        .copied()
        .enumerate()
        .all(|(index, node_id)| node_id == index as i64)
    {
        return Ok(NodeIdLookup::Dense { node_count });
    }

    let mut node_index = BTreeMap::new();
    for (index, node_id) in node_ids.iter().copied().enumerate() {
        if node_id < 0 {
            return Err(format!("node id {node_id} must be non-negative"));
        }
        let local = u32::try_from(index).expect("node count was checked above");
        if node_index.insert(node_id, local).is_some() {
            return Err(format!("node id {node_id} is duplicated"));
        }
    }
    Ok(NodeIdLookup::Sparse(node_index))
}

fn copy_connectivity(
    label: &str,
    values: &[i64],
    node_lookup: &NodeIdLookup,
) -> Result<Vec<u32>, String> {
    values
        .iter()
        .map(|node_id| {
            let local = match node_lookup {
                NodeIdLookup::Dense { node_count } => u32::try_from(*node_id)
                    .ok()
                    .filter(|node_id| node_id < node_count),
                NodeIdLookup::Sparse(node_index) => node_index.get(node_id).copied(),
            };
            local
                .ok_or_else(|| format!("{label} connectivity references unknown node id {node_id}"))
        })
        .collect()
}

fn build_mesh(input: TypedMeshSlices<'_>, metadata: TypedMeshMetadata) -> Result<MeshIR, String> {
    if input.node_coordinate_shape != [input.node_ids.len(), 3] {
        return Err(format!(
            "node_coordinates shape {:?} must be [{}, 3]",
            input.node_coordinate_shape,
            input.node_ids.len()
        ));
    }
    if input.node_coordinates.len() != input.node_ids.len() * 3 {
        return Err("node_coordinates storage length does not match shape [N, 3]".to_string());
    }
    if input
        .node_coordinates
        .iter()
        .any(|value| !value.is_finite())
    {
        return Err("node_coordinates must contain only finite values".to_string());
    }
    let node_lookup = build_node_id_lookup(input.node_ids)?;
    let nodes = input
        .node_coordinates
        .chunks_exact(3)
        .map(|row| [row[0], row[1], row[2]])
        .collect::<Vec<_>>();

    let cell_count = input.cell_topology_codes.len();
    if input.cell_global_ordinals.len() != cell_count || input.cell_region_ids.len() != cell_count {
        return Err(
            "cell ordinals, topology codes, and region ids must have equal length".to_string(),
        );
    }
    let cell_offsets = validate_csr_offsets(
        "cell",
        cell_count,
        input.cell_offsets,
        input.cell_connectivity.len(),
    )?;
    let cell_types = input
        .cell_topology_codes
        .iter()
        .map(|code| decode_cell_topology_code(*code))
        .collect::<Result<Vec<_>, _>>()?;
    for (index, cell_type) in cell_types.iter().enumerate() {
        let arity = cell_offsets[index + 1] - cell_offsets[index];
        if arity as usize != cell_type.arity() {
            return Err(format!(
                "cell {index} topology {cell_type:?} requires arity {} but CSR provides {arity}",
                cell_type.arity()
            ));
        }
    }
    let region_definitions = metadata
        .cell_regions
        .iter()
        .map(|region| {
            let marker = u32::try_from(region.marker)
                .map_err(|_| format!("cell marker {} is outside u32 range", region.marker))?;
            Ok((region.id, (marker, parse_mesh_part(&region.mesh_part)?)))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    if region_definitions.len() != metadata.cell_regions.len() {
        return Err("cell region metadata ids must be unique".to_string());
    }
    let mut element_markers = Vec::with_capacity(cell_count);
    let mut mesh_parts = Vec::with_capacity(cell_count);
    for region_id in input.cell_region_ids {
        let (marker, part) = region_definitions
            .get(region_id)
            .copied()
            .ok_or_else(|| format!("cell region id {region_id} has no metadata definition"))?;
        element_markers.push(marker);
        mesh_parts.push(part);
    }
    let cells = FemConnectivityIR {
        types: cell_types,
        offsets: cell_offsets,
        nodes: copy_connectivity("cell", input.cell_connectivity, &node_lookup)?,
        global_ordinals: copy_global_ordinals("cell", input.cell_global_ordinals)?,
        mesh_parts,
    };

    let facet_count = input.facet_topology_codes.len();
    if input.facet_global_ordinals.len() != facet_count
        || input.facet_marker_ids.len() != facet_count
    {
        return Err(
            "facet ordinals, topology codes, and marker ids must have equal length".to_string(),
        );
    }
    let facet_offsets = validate_csr_offsets(
        "facet",
        facet_count,
        input.facet_offsets,
        input.facet_connectivity.len(),
    )?;
    let facet_types = input
        .facet_topology_codes
        .iter()
        .map(|code| decode_facet_topology_code(*code))
        .collect::<Result<Vec<_>, _>>()?;
    for (index, facet_type) in facet_types.iter().enumerate() {
        let arity = facet_offsets[index + 1] - facet_offsets[index];
        if arity as usize != facet_type.arity() {
            return Err(format!(
                "facet {index} topology {facet_type:?} requires arity {} but CSR provides {arity}",
                facet_type.arity()
            ));
        }
    }
    let boundary_markers = input
        .facet_marker_ids
        .iter()
        .map(|marker| {
            u32::try_from(*marker)
                .map_err(|_| format!("facet marker {marker} is outside u32 range"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let facet_roles = input
        .facet_marker_ids
        .iter()
        .map(|marker| {
            metadata
                .facet_roles_by_marker
                .get(&marker.to_string())
                .ok_or_else(|| format!("facet marker {marker} has no role metadata"))
                .and_then(|role| parse_facet_role(role))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let facets = FemFacetConnectivityIR {
        types: facet_types,
        roles: facet_roles,
        offsets: facet_offsets,
        nodes: copy_connectivity("facet", input.facet_connectivity, &node_lookup)?,
        global_ordinals: copy_global_ordinals("facet", input.facet_global_ordinals)?,
    };

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: metadata.mesh_name,
        nodes,
        cells,
        element_markers,
        facets,
        boundary_markers,
        periodic_boundary_pairs: metadata.periodic_boundary_pairs,
        periodic_node_pairs: metadata.periodic_node_pairs,
        per_domain_quality: HashMap::new(),
    };
    Ok(mesh)
}

fn canonicalize_certificate_json_with_python(py: Python<'_>, payload: &str) -> PyResult<String> {
    let json = py.import("json")?;
    let parsed = json.call_method1("loads", (payload,))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("sort_keys", true)?;
    kwargs.set_item("separators", (",", ":"))?;
    kwargs.set_item("allow_nan", false)?;
    json.call_method("dumps", (parsed,), Some(&kwargs))?
        .extract()
}

fn enforce_certificate_json_size(payload: &str) -> Result<(), String> {
    if payload.len() > CERTIFICATE_JSON_MAX_BYTES {
        return Err(format!(
            "mixed certificate JSON exceeds {CERTIFICATE_JSON_MAX_BYTES}-byte limit"
        ));
    }
    Ok(())
}

fn prepare_certificate_json_with<F>(
    payload: &str,
    mut canonicalize: F,
) -> PyResult<(MixedLayerTopologyCertificateV1IR, String)>
where
    F: FnMut(&str) -> PyResult<String>,
{
    enforce_certificate_json_size(payload).map_err(PyValueError::new_err)?;
    let canonical_input = canonicalize(payload)?;
    let certificate: MixedLayerTopologyCertificateV1IR = serde_json::from_str(&canonical_input)
        .map_err(|error| {
            PyValueError::new_err(format!("invalid mixed certificate JSON: {error}"))
        })?;
    certificate
        .validate()
        .map_err(|errors| PyValueError::new_err(errors.join("; ")))?;
    let typed_projection = serde_json::to_string(&certificate).map_err(|error| {
        PyValueError::new_err(format!("invalid mixed certificate JSON: {error}"))
    })?;
    let canonical_typed_projection = canonicalize(&typed_projection)?;
    Ok((certificate, canonical_typed_projection))
}

fn prepare_certificate_json_v2_with<F>(
    payload: &str,
    mut canonicalize: F,
) -> PyResult<(MixedLayerTopologyCertificateV2IR, String)>
where
    F: FnMut(&str) -> PyResult<String>,
{
    enforce_certificate_json_size(payload).map_err(PyValueError::new_err)?;
    let canonical_input = canonicalize(payload)?;
    let certificate: MixedLayerTopologyCertificateV2IR =
        serde_json::from_str(&canonical_input).map_err(|error| {
            PyValueError::new_err(format!("invalid mixed v2 certificate JSON: {error}"))
        })?;
    certificate
        .validate()
        .map_err(|errors| PyValueError::new_err(errors.join("; ")))?;
    let typed_projection = serde_json::to_string(&certificate).map_err(|error| {
        PyValueError::new_err(format!("invalid mixed v2 certificate JSON: {error}"))
    })?;
    let canonical_typed_projection = canonicalize(&typed_projection)?;
    Ok((certificate, canonical_typed_projection))
}

fn prepare_certificate_json_v3_with<F>(
    payload: &str,
    mut canonicalize: F,
) -> PyResult<(MixedLayerTopologyCertificateV3IR, String)>
where
    F: FnMut(&str) -> PyResult<String>,
{
    enforce_certificate_json_size(payload).map_err(PyValueError::new_err)?;
    let canonical_input = canonicalize(payload)?;
    let certificate: MixedLayerTopologyCertificateV3IR =
        serde_json::from_str(&canonical_input).map_err(|error| {
            PyValueError::new_err(format!("invalid mixed v3 certificate JSON: {error}"))
        })?;
    certificate
        .validate()
        .map_err(|errors| PyValueError::new_err(errors.join("; ")))?;
    let typed_projection = serde_json::to_string(&certificate).map_err(|error| {
        PyValueError::new_err(format!("invalid mixed v3 certificate JSON: {error}"))
    })?;
    let canonical_typed_projection = canonicalize(&typed_projection)?;
    Ok((certificate, canonical_typed_projection))
}

fn canonical_certificate_digest(canonical_json: &str) -> String {
    let digest = Sha256::digest(canonical_json.as_bytes());
    format!("sha256:{digest:x}")
}

#[cfg(test)]
thread_local! {
    static CERTIFICATE_ENGINE_PROBE_CALLS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
fn record_certificate_engine_call() {
    CERTIFICATE_ENGINE_PROBE_CALLS.with(|calls| calls.set(calls.get() + 1));
}

#[cfg(not(test))]
fn record_certificate_engine_call() {}

#[cfg(test)]
fn reset_certificate_engine_probe() {
    CERTIFICATE_ENGINE_PROBE_CALLS.with(|calls| calls.set(0));
}

#[cfg(test)]
fn certificate_engine_probe_calls() -> usize {
    CERTIFICATE_ENGINE_PROBE_CALLS.with(Cell::get)
}

fn run_certificate(
    mesh: MeshIR,
    certificate: Option<MixedLayerTopologyCertificateV1IR>,
    canonical_certificate_json: Option<String>,
) -> Result<NativeCertificateResult, String> {
    let started = Instant::now();
    let certificate_payload_sha256 = canonical_certificate_json
        .as_deref()
        .map(canonical_certificate_digest);
    let (evidence, topology_fingerprint_v3, validated) = match certificate {
        Some(certificate) => {
            if certificate.topology_fingerprint_version != "v3" {
                return Err(
                    "native mixed mesh certifier requires topology fingerprint v3".to_string(),
                );
            }
            record_certificate_engine_call();
            let evidence =
                validate_mixed_layer_topology_certificate_and_compute_evidence(&mesh, &certificate)
                    .map_err(|errors| errors.join("; "))?;
            (evidence, certificate.topology_fingerprint, true)
        }
        None => {
            record_certificate_engine_call();
            let evidence =
                compute_mixed_certificate_evidence(&mesh).map_err(|errors| errors.join("; "))?;
            let fingerprint = mesh.mixed_topology_fingerprint_v3()?;
            (evidence, fingerprint, false)
        }
    };
    Ok(NativeCertificateResult {
        schema_version: CERTIFICATE_RESULT_SCHEMA,
        evidence,
        topology_fingerprint_v3,
        certificate_payload_sha256,
        algorithm_id: CERTIFIER_ALGORITHM_ID,
        rayon_threads: rayon::current_num_threads(),
        elapsed_ns: started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        validated_claimed_certificate: validated,
    })
}

fn run_certificate_v2(
    mesh: MeshIR,
    certificate: MixedLayerTopologyCertificateV2IR,
    canonical_certificate_json: String,
) -> Result<NativeCertificateV2Result, String> {
    let started = Instant::now();
    if !matches!(certificate.topology_fingerprint_version.as_str(), "v2" | "v3") {
        return Err(
            "native mixed v2 mesh certifier requires topology fingerprint v2 or v3".to_string(),
        );
    }
    validate_mixed_layer_topology_certificate_v2_against_mesh(&mesh, &certificate)
        .map_err(|errors| errors.join("; "))?;
    let topology_fingerprint = match certificate.topology_fingerprint_version.as_str() {
        "v2" => mesh.topology_fingerprint_v6(),
        "v3" => mesh.mixed_topology_fingerprint_v3()?,
        _ => unreachable!("fingerprint version was checked above"),
    };
    if topology_fingerprint != certificate.topology_fingerprint {
        return Err("native mixed v2 certificate topology fingerprint is stale".to_string());
    }
    Ok(NativeCertificateV2Result {
        schema_version: CERTIFICATE_V2_RESULT_SCHEMA,
        topology_fingerprint_version: certificate.topology_fingerprint_version,
        topology_fingerprint,
        certificate_payload_sha256: canonical_certificate_digest(&canonical_certificate_json),
        algorithm_id: CERTIFIER_V2_ALGORITHM_ID,
        rayon_threads: rayon::current_num_threads(),
        elapsed_ns: started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        validated_claimed_certificate: true,
    })
}

fn run_certificate_v3(
    mesh: MeshIR,
    certificate: MixedLayerTopologyCertificateV3IR,
    canonical_certificate_json: String,
) -> Result<NativeCertificateV3Result, String> {
    let started = Instant::now();
    if certificate.topology_fingerprint_version != "v3" {
        return Err(
            "native mixed v3 mesh certifier requires topology fingerprint v3".to_string(),
        );
    }
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &certificate)
        .map_err(|errors| errors.join("; "))?;
    let topology_fingerprint = mesh.mixed_topology_fingerprint_v3()?;
    if topology_fingerprint != certificate.topology_fingerprint {
        return Err("native mixed v3 certificate topology fingerprint is stale".to_string());
    }
    Ok(NativeCertificateV3Result {
        schema_version: CERTIFICATE_V3_RESULT_SCHEMA,
        topology_fingerprint_version: certificate.topology_fingerprint_version,
        topology_fingerprint,
        certificate_payload_sha256: canonical_certificate_digest(&canonical_certificate_json),
        algorithm_id: CERTIFIER_V3_ALGORITHM_ID,
        rayon_threads: rayon::current_num_threads(),
        elapsed_ns: started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        validated_claimed_certificate: true,
    })
}

fn run_preflight(
    mesh: MeshIR,
    expected: PreflightExpected,
) -> Result<NativePreflightResult, String> {
    let started = Instant::now();
    mesh.validate().map_err(|errors| errors.join("; "))?;
    validate_mixed_mesh_semantics(&mesh).map_err(|errors| errors.join("; "))?;
    for (role, expected_marker) in [
        (FemFacetRoleIR::MaterialInterface, expected.interface_marker),
        (FemFacetRoleIR::Exterior, expected.outer_marker),
    ] {
        let Some(expected_marker) = expected_marker else {
            continue;
        };
        let markers = mesh
            .facets
            .roles
            .iter()
            .zip(&mesh.boundary_markers)
            .filter_map(|(actual_role, marker)| (*actual_role == role).then_some(*marker))
            .collect::<BTreeSet<_>>();
        if markers.len() != 1 || markers.first().copied() != Some(expected_marker) {
            let role_name = match role {
                FemFacetRoleIR::MaterialInterface => "material-interface",
                FemFacetRoleIR::Exterior => "exterior",
                FemFacetRoleIR::PeriodicSeam => "periodic-seam",
            };
            return Err(format!(
                "mixed mesh preflight {role_name} marker is stale or inconsistent"
            ));
        }
    }
    let counts = NativeMeshCounts {
        nodes: mesh.nodes.len(),
        cells: mesh.cells.len(),
        facets: mesh.facets.len(),
    };
    if counts != expected.counts {
        return Err(format!(
            "mixed mesh preflight counts are stale: expected {:?}, actual {:?}",
            expected.counts, counts
        ));
    }
    let topology_fingerprint_v3 = mesh.mixed_topology_fingerprint_v3()?;
    if topology_fingerprint_v3 != expected.topology_fingerprint_v3 {
        return Err("mixed mesh preflight topology fingerprint is stale".to_string());
    }
    Ok(NativePreflightResult {
        schema_version: PREFLIGHT_RESULT_SCHEMA,
        counts,
        topology_fingerprint_v3,
        elapsed_ns: started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
    })
}

fn contiguous_slice_1<'a, T: numpy::Element>(
    array: &'a PyReadonlyArray1<'_, T>,
    name: &str,
) -> PyResult<&'a [T]> {
    array
        .as_slice()
        .map_err(|_| PyValueError::new_err(format!("{name} must be C-contiguous")))
}

fn contiguous_slice_2<'a, T: numpy::Element>(
    array: &'a PyReadonlyArray2<'_, T>,
    name: &str,
) -> PyResult<&'a [T]> {
    array
        .as_slice()
        .map_err(|_| PyValueError::new_err(format!("{name} must be C-contiguous")))
}

#[allow(clippy::too_many_arguments)]
fn parse_typed_mesh(
    node_ids: &PyReadonlyArray1<'_, i64>,
    node_coordinates: &PyReadonlyArray2<'_, f64>,
    cell_global_ordinals: &PyReadonlyArray1<'_, i64>,
    cell_topology_codes: &PyReadonlyArray1<'_, u8>,
    cell_region_ids: &PyReadonlyArray1<'_, i64>,
    cell_offsets: &PyReadonlyArray1<'_, i64>,
    cell_connectivity: &PyReadonlyArray1<'_, i64>,
    facet_global_ordinals: &PyReadonlyArray1<'_, i64>,
    facet_topology_codes: &PyReadonlyArray1<'_, u8>,
    facet_marker_ids: &PyReadonlyArray1<'_, i64>,
    facet_offsets: &PyReadonlyArray1<'_, i64>,
    facet_connectivity: &PyReadonlyArray1<'_, i64>,
    metadata: TypedMeshMetadata,
) -> PyResult<MeshIR> {
    let shape = node_coordinates.shape();
    let coordinate_shape = match shape {
        [rows, columns] => [*rows, *columns],
        _ => {
            return Err(PyValueError::new_err(
                "node_coordinates must have exactly two dimensions",
            ))
        }
    };
    let input = TypedMeshSlices {
        node_ids: contiguous_slice_1(node_ids, "node_ids")?,
        node_coordinates: contiguous_slice_2(node_coordinates, "node_coordinates")?,
        node_coordinate_shape: coordinate_shape,
        cell_global_ordinals: contiguous_slice_1(cell_global_ordinals, "cell_global_ordinals")?,
        cell_topology_codes: contiguous_slice_1(cell_topology_codes, "cell_topology_codes")?,
        cell_region_ids: contiguous_slice_1(cell_region_ids, "cell_region_ids")?,
        cell_offsets: contiguous_slice_1(cell_offsets, "cell_offsets")?,
        cell_connectivity: contiguous_slice_1(cell_connectivity, "cell_connectivity")?,
        facet_global_ordinals: contiguous_slice_1(facet_global_ordinals, "facet_global_ordinals")?,
        facet_topology_codes: contiguous_slice_1(facet_topology_codes, "facet_topology_codes")?,
        facet_marker_ids: contiguous_slice_1(facet_marker_ids, "facet_marker_ids")?,
        facet_offsets: contiguous_slice_1(facet_offsets, "facet_offsets")?,
        facet_connectivity: contiguous_slice_1(facet_connectivity, "facet_connectivity")?,
    };
    build_mesh(input, metadata).map_err(PyValueError::new_err)
}

fn detach_native_compute<T, F>(py: Python<'_>, operation: F) -> T
where
    T: pyo3::marker::Ungil,
    F: pyo3::marker::Ungil + FnOnce() -> T,
{
    py.detach(operation)
}

#[pyfunction]
#[pyo3(signature = (
    node_ids,
    node_coordinates,
    cell_global_ordinals,
    cell_topology_codes,
    cell_region_ids,
    cell_offsets,
    cell_connectivity,
    facet_global_ordinals,
    facet_topology_codes,
    facet_marker_ids,
    facet_offsets,
    facet_connectivity,
    metadata_json,
    certificate_json=None
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn certify_mixed_mesh_arrays(
    py: Python<'_>,
    node_ids: PyReadonlyArray1<'_, i64>,
    node_coordinates: PyReadonlyArray2<'_, f64>,
    cell_global_ordinals: PyReadonlyArray1<'_, i64>,
    cell_topology_codes: PyReadonlyArray1<'_, u8>,
    cell_region_ids: PyReadonlyArray1<'_, i64>,
    cell_offsets: PyReadonlyArray1<'_, i64>,
    cell_connectivity: PyReadonlyArray1<'_, i64>,
    facet_global_ordinals: PyReadonlyArray1<'_, i64>,
    facet_topology_codes: PyReadonlyArray1<'_, u8>,
    facet_marker_ids: PyReadonlyArray1<'_, i64>,
    facet_offsets: PyReadonlyArray1<'_, i64>,
    facet_connectivity: PyReadonlyArray1<'_, i64>,
    metadata_json: &str,
    certificate_json: Option<&str>,
) -> PyResult<String> {
    let metadata: TypedMeshMetadata = serde_json::from_str(metadata_json).map_err(|error| {
        PyValueError::new_err(format!("invalid mixed mesh metadata JSON: {error}"))
    })?;
    let mesh = parse_typed_mesh(
        &node_ids,
        &node_coordinates,
        &cell_global_ordinals,
        &cell_topology_codes,
        &cell_region_ids,
        &cell_offsets,
        &cell_connectivity,
        &facet_global_ordinals,
        &facet_topology_codes,
        &facet_marker_ids,
        &facet_offsets,
        &facet_connectivity,
        metadata,
    )?;
    let certificate_and_canonical_json = certificate_json
        .map(|payload| {
            prepare_certificate_json_with(payload, |candidate| {
                canonicalize_certificate_json_with_python(py, candidate)
            })
        })
        .transpose()?;
    let (certificate, canonical_certificate_json) = match certificate_and_canonical_json {
        Some((certificate, canonical_json)) => (Some(certificate), Some(canonical_json)),
        None => (None, None),
    };
    let result = detach_native_compute(py, move || {
        run_certificate(mesh, certificate, canonical_certificate_json)
    })
    .map_err(PyValueError::new_err)?;
    serde_json::to_string(&result).map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Validate a v2 disconnected-body certificate against the exact typed mesh.
///
/// This entrypoint is deliberately certificate-required: unlike the legacy v1
/// certifier it never mints a proof from an unsigned mesh.  The returned
/// digest is over the canonical, serde-typed certificate projection so a
/// caller can bind the proof to the payload it persisted.
#[pyfunction]
#[pyo3(signature = (
    node_ids,
    node_coordinates,
    cell_global_ordinals,
    cell_topology_codes,
    cell_region_ids,
    cell_offsets,
    cell_connectivity,
    facet_global_ordinals,
    facet_topology_codes,
    facet_marker_ids,
    facet_offsets,
    facet_connectivity,
    metadata_json,
    certificate_json
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn certify_mixed_mesh_arrays_v2(
    py: Python<'_>,
    node_ids: PyReadonlyArray1<'_, i64>,
    node_coordinates: PyReadonlyArray2<'_, f64>,
    cell_global_ordinals: PyReadonlyArray1<'_, i64>,
    cell_topology_codes: PyReadonlyArray1<'_, u8>,
    cell_region_ids: PyReadonlyArray1<'_, i64>,
    cell_offsets: PyReadonlyArray1<'_, i64>,
    cell_connectivity: PyReadonlyArray1<'_, i64>,
    facet_global_ordinals: PyReadonlyArray1<'_, i64>,
    facet_topology_codes: PyReadonlyArray1<'_, u8>,
    facet_marker_ids: PyReadonlyArray1<'_, i64>,
    facet_offsets: PyReadonlyArray1<'_, i64>,
    facet_connectivity: PyReadonlyArray1<'_, i64>,
    metadata_json: &str,
    certificate_json: &str,
) -> PyResult<String> {
    let metadata: TypedMeshMetadata = serde_json::from_str(metadata_json).map_err(|error| {
        PyValueError::new_err(format!("invalid mixed mesh metadata JSON: {error}"))
    })?;
    let mesh = parse_typed_mesh(
        &node_ids,
        &node_coordinates,
        &cell_global_ordinals,
        &cell_topology_codes,
        &cell_region_ids,
        &cell_offsets,
        &cell_connectivity,
        &facet_global_ordinals,
        &facet_topology_codes,
        &facet_marker_ids,
        &facet_offsets,
        &facet_connectivity,
        metadata,
    )?;
    let (certificate, canonical_certificate_json) = prepare_certificate_json_v2_with(
        certificate_json,
        |candidate| canonicalize_certificate_json_with_python(py, candidate),
    )?;
    let result = detach_native_compute(py, move || {
        run_certificate_v2(mesh, certificate, canonical_certificate_json)
    })
    .map_err(PyValueError::new_err)?;
    serde_json::to_string(&result).map_err(|error| PyValueError::new_err(error.to_string()))
}

#[pyfunction]
#[pyo3(signature = (
    node_ids,
    node_coordinates,
    cell_global_ordinals,
    cell_topology_codes,
    cell_region_ids,
    cell_offsets,
    cell_connectivity,
    facet_global_ordinals,
    facet_topology_codes,
    facet_marker_ids,
    facet_offsets,
    facet_connectivity,
    metadata_json,
    certificate_json
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn certify_mixed_mesh_arrays_v3(
    py: Python<'_>,
    node_ids: PyReadonlyArray1<'_, i64>,
    node_coordinates: PyReadonlyArray2<'_, f64>,
    cell_global_ordinals: PyReadonlyArray1<'_, i64>,
    cell_topology_codes: PyReadonlyArray1<'_, u8>,
    cell_region_ids: PyReadonlyArray1<'_, i64>,
    cell_offsets: PyReadonlyArray1<'_, i64>,
    cell_connectivity: PyReadonlyArray1<'_, i64>,
    facet_global_ordinals: PyReadonlyArray1<'_, i64>,
    facet_topology_codes: PyReadonlyArray1<'_, u8>,
    facet_marker_ids: PyReadonlyArray1<'_, i64>,
    facet_offsets: PyReadonlyArray1<'_, i64>,
    facet_connectivity: PyReadonlyArray1<'_, i64>,
    metadata_json: &str,
    certificate_json: &str,
) -> PyResult<String> {
    let metadata: TypedMeshMetadata = serde_json::from_str(metadata_json).map_err(|error| {
        PyValueError::new_err(format!("invalid mixed mesh metadata JSON: {error}"))
    })?;
    let mesh = parse_typed_mesh(
        &node_ids,
        &node_coordinates,
        &cell_global_ordinals,
        &cell_topology_codes,
        &cell_region_ids,
        &cell_offsets,
        &cell_connectivity,
        &facet_global_ordinals,
        &facet_topology_codes,
        &facet_marker_ids,
        &facet_offsets,
        &facet_connectivity,
        metadata,
    )?;
    let (certificate, canonical_certificate_json) = prepare_certificate_json_v3_with(
        certificate_json,
        |candidate| canonicalize_certificate_json_with_python(py, candidate),
    )?;
    let result = detach_native_compute(py, move || {
        run_certificate_v3(mesh, certificate, canonical_certificate_json)
    })
    .map_err(PyValueError::new_err)?;
    serde_json::to_string(&result).map_err(|error| PyValueError::new_err(error.to_string()))
}

#[pyfunction]
#[pyo3(signature = (
    node_ids,
    node_coordinates,
    cell_global_ordinals,
    cell_topology_codes,
    cell_region_ids,
    cell_offsets,
    cell_connectivity,
    facet_global_ordinals,
    facet_topology_codes,
    facet_marker_ids,
    facet_offsets,
    facet_connectivity,
    expected_json
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn preflight_mixed_mesh_arrays(
    py: Python<'_>,
    node_ids: PyReadonlyArray1<'_, i64>,
    node_coordinates: PyReadonlyArray2<'_, f64>,
    cell_global_ordinals: PyReadonlyArray1<'_, i64>,
    cell_topology_codes: PyReadonlyArray1<'_, u8>,
    cell_region_ids: PyReadonlyArray1<'_, i64>,
    cell_offsets: PyReadonlyArray1<'_, i64>,
    cell_connectivity: PyReadonlyArray1<'_, i64>,
    facet_global_ordinals: PyReadonlyArray1<'_, i64>,
    facet_topology_codes: PyReadonlyArray1<'_, u8>,
    facet_marker_ids: PyReadonlyArray1<'_, i64>,
    facet_offsets: PyReadonlyArray1<'_, i64>,
    facet_connectivity: PyReadonlyArray1<'_, i64>,
    expected_json: &str,
) -> PyResult<String> {
    let envelope: PreflightEnvelope = serde_json::from_str(expected_json).map_err(|error| {
        PyValueError::new_err(format!("invalid preflight expected JSON: {error}"))
    })?;
    let mesh = parse_typed_mesh(
        &node_ids,
        &node_coordinates,
        &cell_global_ordinals,
        &cell_topology_codes,
        &cell_region_ids,
        &cell_offsets,
        &cell_connectivity,
        &facet_global_ordinals,
        &facet_topology_codes,
        &facet_marker_ids,
        &facet_offsets,
        &facet_connectivity,
        envelope.metadata,
    )?;
    let result = detach_native_compute(py, move || run_preflight(mesh, envelope.expected))
        .map_err(PyValueError::new_err)?;
    serde_json::to_string(&result).map_err(|error| PyValueError::new_err(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;

    #[test]
    fn bridge_topology_codes_map_to_canonical_mesh_ir_types() {
        assert_eq!(decode_cell_topology_code(1).unwrap(), FemCellTypeIR::Tet4);
        assert_eq!(decode_cell_topology_code(2).unwrap(), FemCellTypeIR::Prism6);
        assert_eq!(
            decode_cell_topology_code(3).unwrap(),
            FemCellTypeIR::Pyramid5
        );
        assert_eq!(decode_cell_topology_code(4).unwrap(), FemCellTypeIR::Hex8);
        assert_eq!(
            decode_facet_topology_code(11).unwrap(),
            FemFacetTypeIR::Tri3
        );
        assert_eq!(
            decode_facet_topology_code(12).unwrap(),
            FemFacetTypeIR::Quad4
        );
        assert_eq!(
            decode_cell_topology_code(255).unwrap_err(),
            "unknown cell topology code 255"
        );
        assert_eq!(
            decode_facet_topology_code(255).unwrap_err(),
            "unknown facet topology code 255"
        );
    }

    #[test]
    fn csr_conversion_rejects_out_of_range_terminal_offset() {
        assert_eq!(
            validate_csr_offsets("cell", 1, &[0, 5], 4).unwrap_err(),
            "cell CSR terminal offset 5 does not match connectivity length 4"
        );
    }

    #[test]
    fn certificate_json_size_limit_counts_utf8_bytes() {
        let at_limit = "é".repeat(CERTIFICATE_JSON_MAX_BYTES / 2);
        assert_eq!(at_limit.chars().count(), CERTIFICATE_JSON_MAX_BYTES / 2);
        assert_eq!(at_limit.len(), CERTIFICATE_JSON_MAX_BYTES);
        assert_eq!(enforce_certificate_json_size(&at_limit), Ok(()));
        assert_eq!(
            enforce_certificate_json_size(&(at_limit + "a")),
            Err("mixed certificate JSON exceeds 1048576-byte limit".to_string())
        );
    }

    #[test]
    fn oversized_certificate_is_rejected_before_python_parse() {
        Python::initialize();
        Python::attach(|_py| {
            let parser_calls = Cell::new(0);
            let payload = " ".repeat(CERTIFICATE_JSON_MAX_BYTES + 1);

            let error = prepare_certificate_json_with(&payload, |_| {
                parser_calls.set(parser_calls.get() + 1);
                unreachable!("oversized certificate must be rejected before Python parse")
            })
            .unwrap_err();

            assert_eq!(
                error.to_string(),
                "ValueError: mixed certificate JSON exceeds 1048576-byte limit"
            );
            assert_eq!(parser_calls.get(), 0);
        });
    }

    #[test]
    fn dense_node_ids_use_identity_lookup_without_a_map() {
        let lookup = build_node_id_lookup(&[0, 1, 2, 3]).unwrap();

        assert!(matches!(&lookup, NodeIdLookup::Dense { node_count: 4 }));
        assert_eq!(
            copy_connectivity("cell", &[3, 0, 2, 1], &lookup).unwrap(),
            vec![3, 0, 2, 1]
        );
    }

    #[test]
    fn arbitrary_node_ids_use_fallback_lookup_and_reject_unknown_ids() {
        let lookup = build_node_id_lookup(&[10, 30, 20, 40]).unwrap();

        assert!(matches!(&lookup, NodeIdLookup::Sparse(_)));
        assert_eq!(
            copy_connectivity("cell", &[40, 10, 20, 30], &lookup).unwrap(),
            vec![3, 0, 2, 1]
        );
        assert_eq!(
            copy_connectivity("cell", &[99], &lookup).unwrap_err(),
            "cell connectivity references unknown node id 99"
        );
    }

    #[test]
    fn production_preflight_does_not_call_certificate_engine() {
        let cells = FemConnectivityIR {
            types: vec![FemCellTypeIR::Prism6, FemCellTypeIR::Tet4],
            offsets: vec![0, 6, 10],
            nodes: vec![0, 1, 2, 3, 4, 5, 3, 4, 5, 6],
            global_ordinals: vec![0, 1],
            mesh_parts: vec![FemCellMeshPartIR::Magnetic, FemCellMeshPartIR::FarAir],
        };
        let facets = FemFacetConnectivityIR {
            types: vec![
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Quad4,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
            ],
            roles: vec![
                FemFacetRoleIR::MaterialInterface,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
                FemFacetRoleIR::Exterior,
            ],
            offsets: vec![0, 3, 6, 10, 14, 18, 21, 24, 27],
            nodes: vec![
                3, 4, 5, 0, 1, 2, 0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5, 3, 4, 6, 4, 5, 6, 5, 3, 6,
            ],
            global_ordinals: (0..8).collect(),
        };
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "preflight-probe".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
                [0.2, 0.2, 2.0],
            ],
            cells,
            element_markers: vec![1, 0],
            facets,
            boundary_markers: vec![20, 10, 10, 10, 10, 10, 10, 10],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };
        let expected = PreflightExpected {
            counts: NativeMeshCounts {
                nodes: 7,
                cells: 2,
                facets: 8,
            },
            topology_fingerprint_v3: mesh.mixed_topology_fingerprint_v3().unwrap(),
            interface_marker: Some(20),
            outer_marker: Some(10),
        };
        reset_certificate_engine_probe();

        let result = run_preflight(mesh, expected).unwrap();

        assert_eq!(result.counts.cells, 2);
        assert_eq!(certificate_engine_probe_calls(), 0);
    }

    #[test]
    fn production_preflight_rejects_invalid_mesh_structure() {
        let mut mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "invalid-preflight".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };
        mesh.element_markers.clear();
        let expected = PreflightExpected {
            counts: NativeMeshCounts {
                nodes: 4,
                cells: 1,
                facets: 0,
            },
            topology_fingerprint_v3: mesh.mixed_topology_fingerprint_v3().unwrap(),
            interface_marker: None,
            outer_marker: None,
        };

        let error = run_preflight(mesh, expected).unwrap_err();

        assert!(error.contains("mesh.element_markers length must match mesh.cells length"));
    }

    #[test]
    fn production_detach_seam_releases_gil_for_one_controlled_compute() {
        Python::initialize();
        let active = Arc::new(AtomicBool::new(false));
        let observed_active = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicUsize::new(0));
        let ready = Arc::new(Barrier::new(2));
        let worker_active = Arc::clone(&active);
        let worker_observed_active = Arc::clone(&observed_active);
        let worker_progress = Arc::clone(&progress);
        let worker_ready = Arc::clone(&ready);
        let worker = thread::spawn(move || {
            worker_ready.wait();
            while !worker_active.load(Ordering::Acquire) {
                thread::yield_now();
            }
            worker_observed_active.store(true, Ordering::Release);
            Python::attach(|_| {
                // A non-detached caller releases the GIL only after clearing
                // `active`; re-checking here makes that mutation observable.
                while worker_active.load(Ordering::Acquire) {
                    worker_progress.fetch_add(1, Ordering::Relaxed);
                }
            });
        });

        ready.wait();
        Python::attach(|py| {
            detach_native_compute(py, || {
                active.store(true, Ordering::Release);
                while !observed_active.load(Ordering::Acquire) {
                    thread::yield_now();
                }
                let mut digest = [0_u8; 32];
                for ordinal in 0_u64..200_000 {
                    let mut hasher = Sha256::new();
                    hasher.update(digest);
                    hasher.update(ordinal.to_le_bytes());
                    digest.copy_from_slice(&hasher.finalize());
                }
                active.store(false, Ordering::Release);
                digest
            });
        });
        worker.join().unwrap();

        assert!(progress.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn native_v3_certifier_accepts_valid_stack_and_rejects_stale_or_invalid() {
        use fullmag_ir::{
            cell_jacobian_determinants, cell_scaled_jacobians, cell_volume,
            mixed_v3_body_material_field_digest, mixed_v3_certificate_digest,
            mixed_v3_deterministic_inputs, mixed_v3_element_order_digest,
            mixed_v3_interface_marker_digest, mixed_v3_node_order_digest, BodyMaterialFieldV3IR,
            BodyPairContactV3IR, ExactSweepEvidenceV3IR, InterfaceFacetPairV3IR,
            InterfaceMarkerV3IR, InterfaceSingleFacetV3IR, MagneticRegionV3IR, SpacerRegionV3IR,
            MIXED_CERTIFICATE_V3_SCHEMA_VERSION, MIXED_V3_GMSH_VERSION, MIXED_V3_QUALITY_METRIC,
            MIXED_V3_STRATEGY_BODY_ONLY,
        };
        use serde_json::json;

        let nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.95, 0.0, 1.0],
            [0.0, 0.95, 1.0],
            [0.0, 0.0, 1.5],
            [0.925, 0.0, 1.5],
            [0.0, 0.925, 1.5],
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
            nodes: vec![0, 1, 2, 3, 4, 5, 3, 4, 5, 6, 7, 8, 6, 7, 8, 9, 10, 11],
            global_ordinals: vec![0, 1, 2],
            mesh_parts: vec![
                FemCellMeshPartIR::Magnetic,
                FemCellMeshPartIR::TransitionAir,
                FemCellMeshPartIR::Magnetic,
            ],
        };
        let facets = FemFacetConnectivityIR {
            types: vec![
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Tri3,
                FemFacetTypeIR::Quad4,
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
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5, 3, 4, 7,
                6, 4, 5, 8, 7, 5, 3, 6, 8, 6, 7, 10, 9, 7, 8, 11, 10, 8, 6, 9, 11,
            ],
            global_ordinals: (0..13).collect(),
        };
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "tapered-mtj-stack".to_string(),
            nodes,
            cells,
            element_markers: vec![1, 0, 2],
            facets,
            boundary_markers: vec![101, 102, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };

        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nod1 = mixed_v3_node_order_digest(&[0, 1, 2, 3, 4, 5].into_iter().collect());
        let nod2 = mixed_v3_node_order_digest(&[6, 7, 8, 9, 10, 11].into_iter().collect());
        let eod1 = mixed_v3_element_order_digest(&[0]);
        let eod2 = mixed_v3_element_order_digest(&[2]);
        let vol_of = |ord: usize| {
            let ns = mesh.cells.item_nodes(ord).unwrap();
            let pts: Vec<_> = ns.iter().map(|n| mesh.nodes[*n as usize]).collect();
            cell_volume(FemCellTypeIR::Prism6, &pts).unwrap()
        };
        let (v1, vs, v2) = (vol_of(0), vol_of(1), vol_of(2));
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
        all_sj.sort_by(f64::total_cmp);
        let sjp05 = all_sj[((all_sj.len() - 1) * 5) / 100];

        let tri_area = |ids: [usize; 3]| {
            let [a, b, c] = [mesh.nodes[ids[0]], mesh.nodes[ids[1]], mesh.nodes[ids[2]]];
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cx = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            0.5 * (cx[0] * cx[0] + cx[1] * cx[1] + cx[2] * cx[2]).sqrt()
        };
        let area0 = tri_area([0, 1, 2]);
        let area_ru = 0.5 * (tri_area([3, 4, 5]) + tri_area([6, 7, 8]));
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
            topology_fingerprint: topo.clone(),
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

        let cert_json = serde_json::to_string(&cert).unwrap();
        let (parsed, canonical_json) =
            prepare_certificate_json_v3_with(&cert_json, |s| Ok(s.to_string())).unwrap();
        let result = run_certificate_v3(mesh.clone(), parsed, canonical_json).unwrap();
        assert_eq!(result.schema_version, CERTIFICATE_V3_RESULT_SCHEMA);
        assert_eq!(result.algorithm_id, CERTIFIER_V3_ALGORITHM_ID);
        assert_eq!(result.topology_fingerprint, topo);
        assert!(result.certificate_payload_sha256.starts_with("sha256:"));
        assert!(result.validated_claimed_certificate);

        let err_bad_json = prepare_certificate_json_v3_with("{bad", |s| Ok(s.to_string()))
            .unwrap_err()
            .to_string();
        assert!(err_bad_json.contains("invalid mixed v3 certificate JSON"));

        let mut stale_cert = cert;
        stale_cert.topology_fingerprint = format!("sha256:{}", "0".repeat(64));
        stale_cert.certificate_digest = mixed_v3_certificate_digest(&stale_cert).unwrap();
        let err_stale = run_certificate_v3(mesh, stale_cert, "{}".to_string()).unwrap_err();
        assert!(!err_stale.is_empty());
    }
}
