use fullmag_ir::{
    validate_mesh_for_execution, AirBoxConfigIR, FemCellTypeIR, FemConnectivityIR,
    FemDomainMeshAssetIR, FemDomainMeshModeIR, FemDomainRegionMarkerIR, FemFacetConnectivityIR,
    FemMeshPartIR, FemMeshPartRole, FemMeshPartSelector, FemObjectSegmentIR,
    InitialMagnetizationIR, MeshIR, MeshQualityIR, ProblemIR,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::magnetization_textures::TextureSamplePoint;
use crate::magnetization_textures_v2::sample_preset_texture_versioned_with_bounds;
use crate::util::{generate_random_unit_vectors, study_universe_metadata, StudyUniverseMetadata};

pub(crate) const AIR_OBJECT_SEGMENT_ID: &str = "__air__";
pub(crate) const AIR_REGION_MARKER: u32 = 0;

// FEM-014 fix: centralised air-box heuristic defaults.
// All magic numbers for the air-box are gathered in one place so they can be
// reviewed, overridden via AirBoxPolicyIR, and traced in run metadata.
/// Default mesh grading factor for air-box elements.
const AIRBOX_DEFAULT_GRADING: f64 = 1.4;
/// Preferred boundary marker value for the air-box outer surface.
/// Default air-box shape.
const AIRBOX_DEFAULT_SHAPE: &str = "bbox";
/// Default Robin beta mode (dipole approximation).
const AIRBOX_DEFAULT_ROBIN_BETA_MODE: &str = "dipole";
/// Default Robin beta factor.
const AIRBOX_DEFAULT_ROBIN_BETA_FACTOR: f64 = 2.0;

static MAG_TEXTURE_SAMPLE_LOG_KEYS: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();

fn texture_vector_log_key(values: &[f64]) -> String {
    values
        .iter()
        .map(|value| format!("{value:.17e}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn preset_texture_sample_log_key(
    magnet_name: &str,
    mesh_name: &str,
    n_nodes: usize,
    preset_kind: &str,
    preset_params: &BTreeMap<String, Value>,
    mapping: &fullmag_ir::TextureMappingIR,
    texture_transform: &fullmag_ir::TextureTransform3DIR,
) -> String {
    format!(
        "{}|{}|{}|{}|{:?}|{}/{}/{}/{:?}/{:?}/{:?}/{:?}|T:{}|R:{}|S:{}|P:{}|RV:{}",
        magnet_name,
        mesh_name,
        n_nodes,
        preset_kind,
        preset_params,
        mapping.space,
        mapping.projection,
        mapping.clamp_mode,
        mapping.tile_period,
        mapping.background_vector,
        mapping.axis_extent_mode,
        mapping.axis_thickness_m,
        texture_vector_log_key(&texture_transform.translation),
        texture_vector_log_key(&texture_transform.rotation_quat),
        texture_vector_log_key(&texture_transform.scale),
        texture_vector_log_key(&texture_transform.pivot),
        texture_transform.rotate_vectors,
    )
}

fn should_log_preset_texture_sample_once(key: String) -> bool {
    let log_keys = MAG_TEXTURE_SAMPLE_LOG_KEYS.get_or_init(|| Mutex::new(BTreeSet::new()));
    match log_keys.lock() {
        Ok(mut seen) => seen.insert(key),
        Err(_) => true,
    }
}

/// Resolve the Cartesian axes of the periodic node classes actually present in a mesh.
pub(crate) fn cartesian_periodic_axis_mask(mesh: &MeshIR) -> Result<u32, String> {
    let pair_ids: BTreeSet<_> = mesh
        .periodic_node_pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect();
    let mut mask = 0u32;
    for id in pair_ids {
        let translation = mesh
            .periodic_boundary_pairs
            .iter()
            .find(|pair| pair.pair_id == id)
            .and_then(|pair| pair.translation)
            .ok_or_else(|| format!("periodic pair '{id}' has no lattice translation"))?;
        let magnitude = translation.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
        if magnitude == 0.0 || translation.iter().any(|x| !x.is_finite()) {
            return Err(format!(
                "periodic pair '{id}' has an invalid lattice translation"
            ));
        }
        let tolerance = 1.0e-6 * magnitude;
        let mut axes = translation
            .iter()
            .enumerate()
            .filter(|(_, x)| x.abs() > tolerance);
        let Some((axis, _)) = axes.next() else {
            return Err(format!("periodic pair '{id}' has no Cartesian axis"));
        };
        if axes.next().is_some() || mask & (1 << axis) != 0 {
            return Err(format!(
                "periodic pair '{id}' must supply a distinct Cartesian axis"
            ));
        }
        mask |= 1 << axis;
    }
    Ok(mask)
}

pub(crate) fn mesh_has_air_elements(mesh: &MeshIR) -> bool {
    mesh.element_markers
        .iter()
        .any(|&marker| marker == AIR_REGION_MARKER)
}

pub(crate) fn mesh_has_air_elements_for_report(
    mesh: &MeshIR,
    report: Option<&fullmag_ir::FemSharedDomainBuildReportIR>,
) -> bool {
    if let Some(cert_v3) = report.and_then(|r| r.mixed_layer_topology_certificate_v3.as_ref()) {
        return cert_v3.has_airbox();
    }
    mesh_has_air_elements(mesh)
}

pub(crate) fn resolved_domain_mesh_mode(mesh: &MeshIR) -> FemDomainMeshModeIR {
    if mesh_has_air_elements(mesh) {
        FemDomainMeshModeIR::SharedDomainMeshWithAir
    } else {
        FemDomainMeshModeIR::MergedMagneticMesh
    }
}

pub(crate) fn resolved_domain_mesh_mode_for_report(
    mesh: &MeshIR,
    report: Option<&fullmag_ir::FemSharedDomainBuildReportIR>,
) -> FemDomainMeshModeIR {
    if mesh_has_air_elements_for_report(mesh, report) {
        FemDomainMeshModeIR::SharedDomainMeshWithAir
    } else {
        FemDomainMeshModeIR::MergedMagneticMesh
    }
}

pub(crate) fn build_mesh_parts_from_segments(
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    _domain_mesh_mode: FemDomainMeshModeIR,
) -> Vec<FemMeshPartIR> {
    object_segments
        .iter()
        .map(|segment| {
            let role = if segment.object_id == AIR_OBJECT_SEGMENT_ID {
                FemMeshPartRole::Air
            } else {
                FemMeshPartRole::MagneticObject
            };
            let node_indices = if role == FemMeshPartRole::Air {
                explicit_node_indices_for_segment(mesh, segment)
            } else {
                Vec::new()
            };
            let bounds = if node_indices.is_empty() {
                compute_segment_bounds(mesh, segment)
            } else {
                mesh_bounds_from_node_indices(mesh, &node_indices)
            };
            let part_identity = segment
                .geometry_id
                .as_deref()
                .unwrap_or(segment.object_id.as_str());
            let label = if role == FemMeshPartRole::Air {
                "Airbox".to_string()
            } else {
                part_identity.to_string()
            };
            FemMeshPartIR {
                id: format!("part:{part_identity}"),
                label,
                role: role.clone(),
                object_id: match role {
                    FemMeshPartRole::MagneticObject => Some(segment.object_id.clone()),
                    _ => None,
                },
                geometry_id: segment.geometry_id.clone(),
                material_id: None,
                element_selector: FemMeshPartSelector::ElementRange {
                    start: segment.element_start,
                    count: segment.element_count,
                },
                boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange {
                    start: segment.boundary_face_start,
                    count: segment.boundary_face_count,
                },
                node_selector: FemMeshPartSelector::NodeRange {
                    start: segment.node_start,
                    count: segment.node_count,
                },
                boundary_face_indices: Vec::new(),
                node_indices,
                facet_global_ordinals: Vec::new(),
                bounds_min: bounds.map(|(min, _)| min),
                bounds_max: bounds.map(|(_, max)| max),
                parent_id: None,
            }
        })
        .collect()
}

/// Build volume ownership for a conductor-only FEM mesh.  Keeping this
/// separate from `build_mesh_parts_from_segments` prevents an electrical
/// domain from being mislabeled as magnetic merely because both use a volume
/// mesh and the same surface-selector machinery.
pub(crate) fn build_conductor_mesh_parts_from_segments(
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
) -> Vec<FemMeshPartIR> {
    object_segments
        .iter()
        .map(|segment| {
            let bounds = compute_segment_bounds(mesh, segment);
            let part_identity = segment
                .geometry_id
                .as_deref()
                .unwrap_or(segment.object_id.as_str());
            FemMeshPartIR {
                id: format!("conductor:{part_identity}"),
                label: part_identity.to_string(),
                role: FemMeshPartRole::Conductor,
                object_id: Some(segment.object_id.clone()),
                geometry_id: segment.geometry_id.clone(),
                material_id: None,
                element_selector: FemMeshPartSelector::ElementRange {
                    start: segment.element_start,
                    count: segment.element_count,
                },
                boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange {
                    start: segment.boundary_face_start,
                    count: segment.boundary_face_count,
                },
                node_selector: FemMeshPartSelector::NodeRange {
                    start: segment.node_start,
                    count: segment.node_count,
                },
                boundary_face_indices: Vec::new(),
                node_indices: Vec::new(),
                facet_global_ordinals: Vec::new(),
                bounds_min: bounds.map(|(min, _)| min),
                bounds_max: bounds.map(|(_, max)| max),
                parent_id: None,
            }
        })
        .collect()
}

pub(crate) fn compute_segment_bounds(
    mesh: &MeshIR,
    segment: &FemObjectSegmentIR,
) -> Option<([f64; 3], [f64; 3])> {
    let start = segment.node_start as usize;
    let end = start + segment.node_count as usize;
    if start >= end || end > mesh.nodes.len() {
        return None;
    }

    let mut min = mesh.nodes[start];
    let mut max = mesh.nodes[start];
    for node in &mesh.nodes[start..end] {
        for axis in 0..3 {
            min[axis] = min[axis].min(node[axis]);
            max[axis] = max[axis].max(node[axis]);
        }
    }
    Some((min, max))
}

fn collect_element_node_indices(mesh: &MeshIR, element_start: u32, element_count: u32) -> Vec<u32> {
    let start = element_start as usize;
    let end = start
        .saturating_add(element_count as usize)
        .min(mesh.cell_count());
    if start >= end {
        return Vec::new();
    }

    let mut unique = BTreeSet::new();
    for ordinal in start..end {
        if let Some(element) = mesh.cells.item_nodes(ordinal) {
            unique.extend(element.iter().copied());
        }
    }
    unique.into_iter().collect()
}

fn node_indices_match_range(node_indices: &[u32], start: u32, count: u32) -> bool {
    if node_indices.len() != count as usize {
        return false;
    }
    node_indices
        .iter()
        .enumerate()
        .all(|(offset, index)| *index == start + offset as u32)
}

fn explicit_node_indices_for_segment(mesh: &MeshIR, segment: &FemObjectSegmentIR) -> Vec<u32> {
    let node_indices =
        collect_element_node_indices(mesh, segment.element_start, segment.element_count);
    if node_indices_match_range(&node_indices, segment.node_start, segment.node_count) {
        Vec::new()
    } else {
        node_indices
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedFemDomainMeshAsset {
    pub mesh: MeshIR,
    pub mesh_source: Option<String>,
    pub object_segments: Vec<FemObjectSegmentIR>,
    pub mesh_parts: Vec<FemMeshPartIR>,
    pub build_report: Option<fullmag_ir::FemSharedDomainBuildReportIR>,
}

#[derive(Debug, Clone)]
pub(crate) struct MagnetPlanningEntry {
    pub magnet_name: String,
    pub geometry_name: String,
    pub object_translation: [f64; 3],
    pub texture_region_center_object: Option<[f64; 3]>,
    pub texture_target_bounds_extent: Option<[f64; 3]>,
    pub initial_magnetization: Option<InitialMagnetizationIR>,
}

pub(crate) fn geometry_object_translation(entry: &fullmag_ir::GeometryEntryIR) -> [f64; 3] {
    let mut translation = [0.0; 3];
    let mut current = entry;
    while let fullmag_ir::GeometryEntryIR::Translate { base, by, .. } = current {
        for axis in 0..3 {
            translation[axis] += by[axis];
        }
        current = base.as_ref();
    }
    translation
}

pub(crate) fn shape_texture_target_bounds_in_object_space(
    shape: &crate::geometry::GeometryShape,
    object_translation: [f64; 3],
) -> Option<([f64; 3], [f64; 3])> {
    // This is the local AABB midpoint used by the inspector's
    // TargetMetricBounds.localCenter; object-space samples subtract only the
    // top-level translation, so the bounds must use that same frame.
    let (bounds_min, bounds_max) = crate::geometry::shape_local_bounds(shape)?;
    let center = std::array::from_fn(|axis| {
        0.5 * (bounds_min[axis] + bounds_max[axis]) - object_translation[axis]
    });
    let extent = std::array::from_fn(|axis| {
        (bounds_max[axis] - bounds_min[axis]).max(1.0e-12)
    });
    Some((center, extent))
}

pub(crate) fn shape_texture_region_center_in_object_space(
    shape: &crate::geometry::GeometryShape,
    object_translation: [f64; 3],
) -> Option<[f64; 3]> {
    shape_texture_target_bounds_in_object_space(shape, object_translation)
        .map(|(center, _)| center)
}

pub(crate) fn geometry_texture_target_bounds_in_object_space(
    entry: &fullmag_ir::GeometryEntryIR,
) -> Option<([f64; 3], [f64; 3])> {
    let shape = crate::geometry::ir_to_shape(entry).ok()?;
    shape_texture_target_bounds_in_object_space(&shape, geometry_object_translation(entry))
}

fn sample_points_object_aabb_center(points: &[TextureSamplePoint]) -> Option<[f64; 3]> {
    let mut bounds_min = [f64::INFINITY; 3];
    let mut bounds_max = [f64::NEG_INFINITY; 3];
    let mut any_active = false;
    for point in points.iter().filter(|point| point.active) {
        if point.position_object.iter().any(|value| !value.is_finite()) {
            return None;
        }
        any_active = true;
        for axis in 0..3 {
            bounds_min[axis] = bounds_min[axis].min(point.position_object[axis]);
            bounds_max[axis] = bounds_max[axis].max(point.position_object[axis]);
        }
    }
    any_active.then(|| {
        std::array::from_fn(|axis| 0.5 * (bounds_min[axis] + bounds_max[axis]))
    })
}

pub(crate) fn set_texture_sample_region_positions(
    points: &mut [TextureSamplePoint],
    target_center_object: Option<[f64; 3]>,
) {
    let center = target_center_object.or_else(|| sample_points_object_aabb_center(points));
    for point in points {
        point.position_region = center.map(|center| {
            std::array::from_fn(|axis| point.position_object[axis] - center[axis])
        });
    }
}

pub(crate) fn object_space_sample_points(
    world_points: &[[f64; 3]],
    object_translation: [f64; 3],
) -> Result<Vec<[f64; 3]>, String> {
    if object_translation
        .iter()
        .any(|component| !component.is_finite())
    {
        return Err(
            "FEM texture owner translation must contain only finite components".to_string(),
        );
    }
    world_points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            if point.iter().any(|component| !component.is_finite()) {
                return Err(format!(
                    "FEM texture sample point {index} contains non-finite coordinates"
                ));
            }
            Ok(std::array::from_fn(|axis| {
                point[axis] - object_translation[axis]
            }))
        })
        .collect()
}

pub(crate) fn initial_vectors_for_magnet(
    magnet_name: &str,
    mesh_name: &str,
    initial: Option<&InitialMagnetizationIR>,
    n_nodes: usize,
    sample_points_world: Option<&[[f64; 3]]>,
    sample_points_object: Option<&[[f64; 3]]>,
    texture_region_center_object: Option<[f64; 3]>,
    texture_target_bounds_extent: Option<[f64; 3]>,
) -> Result<Vec<[f64; 3]>, String> {
    Ok(match initial {
        Some(InitialMagnetizationIR::Uniform { value }) => vec![*value; n_nodes],
        Some(InitialMagnetizationIR::RandomSeeded { seed }) => {
            generate_random_unit_vectors(*seed, n_nodes)
        }
        Some(InitialMagnetizationIR::SampledField { values }) => {
            if values.len() != n_nodes {
                return Err(format!(
                    "magnet '{}' sampled_field has {} vectors, but FEM mesh '{}' has {} nodes",
                    magnet_name,
                    values.len(),
                    mesh_name,
                    n_nodes
                ));
            }
            values.clone()
        }
        Some(InitialMagnetizationIR::PresetTexture {
            preset_kind,
            preset_params,
            mapping,
            texture_transform,
            preset_version,
        }) => {
            let log_key = preset_texture_sample_log_key(
                magnet_name,
                mesh_name,
                n_nodes,
                preset_kind,
                preset_params,
                mapping,
                texture_transform,
            );
            if should_log_preset_texture_sample_once(log_key) {
                eprintln!(
                    "[fullmag-plan][mag-texture] sampling preset '{}' for magnet '{}' on mesh '{}' (nodes={}) mapping=({}/{}/{}) T=[{:+.3e},{:+.3e},{:+.3e}]m S=[{:+.3e},{:+.3e},{:+.3e}]",
                    preset_kind,
                    magnet_name,
                    mesh_name,
                    n_nodes,
                    mapping.space,
                    mapping.projection,
                    mapping.clamp_mode,
                    texture_transform.translation[0],
                    texture_transform.translation[1],
                    texture_transform.translation[2],
                    texture_transform.scale[0],
                    texture_transform.scale[1],
                    texture_transform.scale[2],
                );
            }
            let world = sample_points_world.ok_or_else(|| {
                format!(
                    "magnet '{}' uses preset_texture '{}' but planner was not given sample points for mesh '{}'",
                    magnet_name, preset_kind, mesh_name
                )
            })?;
            if world.len() != n_nodes {
                return Err(format!(
                    "magnet '{}' preset_texture '{}' expected {} sample points for mesh '{}', got {}",
                    magnet_name,
                    preset_kind,
                    n_nodes,
                    mesh_name,
                    world.len()
                ));
            }
            let object = sample_points_object.unwrap_or(world);
            if object.len() != n_nodes {
                return Err(format!(
                    "magnet '{}' preset_texture '{}' expected {} object-space points for mesh '{}', got {}",
                    magnet_name,
                    preset_kind,
                    n_nodes,
                    mesh_name,
                    object.len()
                ));
            }
            let mut points = world
                .iter()
                .zip(object.iter())
                .map(|(w, o)| TextureSamplePoint {
                    position_world: *w,
                    position_object: *o,
                    position_region: None,
                    active: true,
                })
                .collect::<Vec<_>>();
            if mapping.space.eq_ignore_ascii_case("region") {
                set_texture_sample_region_positions(&mut points, texture_region_center_object);
            }
            sample_preset_texture_versioned_with_bounds(
                preset_kind,
                *preset_version,
                &preset_params,
                mapping,
                texture_transform,
                &points,
                texture_target_bounds_extent,
            )
            .map_err(|error| error.to_string())?
        }
        None => vec![[1.0, 0.0, 0.0]; n_nodes],
    })
}

fn cell_facets(cell_type: FemCellTypeIR, element: &[u32]) -> Vec<Vec<u32>> {
    let local_faces: &[&[usize]] = match cell_type {
        FemCellTypeIR::Tet4 => &[&[0, 1, 3], &[1, 2, 3], &[2, 0, 3], &[0, 2, 1]],
        FemCellTypeIR::Prism6 => &[
            &[0, 2, 1],
            &[3, 4, 5],
            &[0, 1, 4, 3],
            &[1, 2, 5, 4],
            &[2, 0, 3, 5],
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
    };
    local_faces
        .iter()
        .map(|face| face.iter().map(|index| element[*index]).collect())
        .collect()
}

fn sorted_face_key(face: &[u32]) -> Vec<u32> {
    let mut nodes = face.to_vec();
    nodes.sort_unstable();
    nodes
}

fn canonical_coordinate_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0f64.to_bits()
    } else {
        value.to_bits()
    }
}

fn coordinate_key(point: [f64; 3]) -> [u64; 3] {
    [
        canonical_coordinate_bits(point[0]),
        canonical_coordinate_bits(point[1]),
        canonical_coordinate_bits(point[2]),
    ]
}

pub(crate) fn load_fem_domain_mesh_asset(asset: &FemDomainMeshAssetIR) -> Result<MeshIR, String> {
    match (&asset.mesh, &asset.mesh_source) {
        (Some(mesh), _) => {
            validate_mesh_for_execution(mesh).map_err(|errors| {
                format!(
                    "inline FEM domain mesh '{}' is invalid: {}",
                    mesh.mesh_name,
                    errors.join("; ")
                )
            })?;
            Ok(mesh.clone())
        }
        (None, Some(source)) => load_mesh_from_source(source),
        (None, None) => {
            Err("fem_domain_mesh_asset requires an inline mesh or mesh_source".to_string())
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SharedDomainAnalysis {
    pub node_owner: Vec<u32>,
    pub face_owner: BTreeMap<Vec<u32>, u32>,
    pub ordered_regions: Vec<SharedDomainRegionEntry>,
    pub shared_interface_nodes: Vec<(u32, Vec<u32>)>,
    pub interface_faces: Vec<SharedInterfaceFace>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SharedDomainRegionEntry {
    pub object_id: String,
    pub geometry_id: String,
    pub marker: u32,
}

/// Resolve a FEM object-region marker using canonical identity before the
/// human-facing alias. Region names are only usable when they identify one
/// enabled region; choosing one by iteration order would redirect material
/// coefficients when a display name collides with an ID or another name.
pub(crate) fn resolve_object_region_marker<'a>(
    problem: &'a ProblemIR,
    marker_key: &str,
) -> Result<Option<&'a fullmag_ir::ObjectRegionIR>, String> {
    let mut id_matches = problem
        .object_regions
        .iter()
        .filter(|region| region.region_id.as_str() == marker_key);
    let id_match = id_matches.next();
    if id_matches.next().is_some() {
        return Err(format!(
            "FEM object-region marker '{}' matches more than one canonical region_id",
            marker_key
        ));
    }
    if id_match.is_some() {
        // A disabled canonical ID is still an identity, never a display alias
        // for some other enabled region.
        return Ok(id_match.filter(|region| region.enabled));
    }

    let mut name_matches = problem
        .object_regions
        .iter()
        .filter(|region| region.enabled && region.name.as_str() == marker_key);
    let name_match = name_matches.next();
    if name_matches.next().is_some() {
        return Err(format!(
            "FEM object-region marker '{}' is an ambiguous display alias for enabled regions",
            marker_key
        ));
    }
    Ok(name_match)
}

#[derive(Debug, Clone)]
pub(crate) struct SharedInterfaceFace {
    pub facet_global_ordinal: u64,
    pub facet_type: fullmag_ir::FemFacetTypeIR,
    pub markers: Vec<u32>,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn analyze_shared_domain_mesh(
    mesh: &MeshIR,
    region_markers: &[FemDomainRegionMarkerIR],
) -> Result<SharedDomainAnalysis, String> {
    let ordered_regions = region_markers
        .iter()
        .map(|region| SharedDomainRegionEntry {
            object_id: region.geometry_name.clone(),
            geometry_id: region.geometry_name.clone(),
            marker: region.marker,
        })
        .collect::<Vec<_>>();
    analyze_shared_domain_mesh_with_entries(mesh, ordered_regions)
}

/// Rebind quality rankings to published cell positions, using only O(ranked cells)
/// additional memory. Global ordinals are stable even when packing renumbers nodes.
pub fn rebind_ranked_cells(
    statistics: &mut Value,
    source: &MeshIR,
    packed: &MeshIR,
) -> Result<(), String> {
    let Some(report) = statistics.as_object_mut() else { return Ok(()) };
    let mut ranked = Vec::new();
    for (name, value) in report {
        match name.as_str() {
            "worst_elements" => {
                if let Some(rows) = value.as_array_mut() {
                    ranked.extend(rows);
                }
            }
            "worst_elements_by_metric" => {
                if let Some(metrics) = value.as_object_mut() {
                    for rows in metrics.values_mut().filter_map(Value::as_array_mut) {
                        ranked.extend(rows);
                    }
                }
            }
            _ => {}
        }
    }
    if ranked.is_empty() || source.cells.global_ordinals == packed.cells.global_ordinals {
        return Ok(());
    }
    let mut positions = HashMap::with_capacity(ranked.len());
    let mut selected = Vec::with_capacity(ranked.len());
    for row in ranked {
        let Some(index) = row.get_mut("element_index") else { continue };
        let ordinal = index.as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .and_then(|v| source.cells.global_ordinals.get(v))
            .copied()
            .ok_or("Quality ranking references an invalid source element")?;
        positions.insert(ordinal, None);
        selected.push((index, ordinal));
    }
    for (index, ordinal) in packed.cells.global_ordinals.iter().enumerate() {
        if let Some(entry) = positions.get_mut(ordinal) {
            if entry.replace(index).is_some() {
                return Err("Ambiguous global ordinal in packed mesh".to_owned());
            }
        }
    }
    for (index, ordinal) in selected {
        *index = Value::from(positions[&ordinal].ok_or("Ranked element lost during packing")?);
    }
    Ok(())
}

/// Pack the geometry-only publication using the same marker ownership as Compute.
/// A conformal subvolume has its own geometry ID but shares the parent object ID.
pub fn pack_geometry_only_domain_with_object_regions(
    mesh: &MeshIR,
    body_markers: &[FemDomainRegionMarkerIR],
    region_markers: &[FemDomainRegionMarkerIR],
    region_owners: &BTreeMap<String, String>,
) -> Result<(MeshIR, Vec<FemObjectSegmentIR>, Vec<FemMeshPartIR>), String> {
    if region_markers.is_empty() && region_owners.is_empty() {
        return reorder_shared_domain_mesh(mesh, body_markers, true);
    }
    let mut entries = Vec::with_capacity(body_markers.len() + region_markers.len());
    let mut used_markers = BTreeSet::from([AIR_REGION_MARKER]);
    let mut body_ids = BTreeSet::new();
    for body in body_markers {
        if !used_markers.insert(body.marker) || !body_ids.insert(body.geometry_name.as_str()) {
            return Err(format!(
                "Invalid or duplicate body marker for '{}'",
                body.geometry_name
            ));
        }
        entries.push(SharedDomainRegionEntry {
            object_id: body.geometry_name.clone(),
            geometry_id: body.geometry_name.clone(),
            marker: body.marker,
        });
    }
    let present: BTreeSet<_> = mesh.element_markers.iter().copied().collect();
    let mut seen = BTreeSet::new();
    for region in region_markers {
        let id = &region.geometry_name;
        let owner = region_owners
            .get(id)
            .ok_or_else(|| format!("Unbound conformal region marker '{id}'"))?;
        if !body_ids.contains(owner.as_str())
            || !seen.insert(id)
            || !used_markers.insert(region.marker)
            || !present.contains(&region.marker)
        {
            return Err(format!("Invalid conformal region '{id}' for owner '{owner}'"));
        }
        entries.push(SharedDomainRegionEntry {
            object_id: owner.clone(),
            geometry_id: id.clone(),
            marker: region.marker,
        });
    }
    if seen.len() != region_owners.len() {
        return Err("Missing conformal region markers in the generated mesh".into());
    }
    let analysis = analyze_shared_domain_mesh_with_entries(mesh, entries)?;
    pack_mesh_by_analysis(mesh, &analysis)
}

fn analyze_shared_domain_mesh_with_entries(
    mesh: &MeshIR,
    ordered_regions: Vec<SharedDomainRegionEntry>,
) -> Result<SharedDomainAnalysis, String> {
    if ordered_regions.is_empty() {
        return Err(
            "fem_domain_mesh_asset.region_markers must describe at least one magnetic region"
                .to_string(),
        );
    }

    let marker_to_object = ordered_regions
        .iter()
        .map(|entry| (entry.marker, entry.object_id.clone()))
        .collect::<BTreeMap<_, _>>();

    for &marker in &mesh.element_markers {
        if marker != AIR_REGION_MARKER && !marker_to_object.contains_key(&marker) {
            return Err(format!(
                "shared-domain FEM mesh '{}' uses magnetic element marker {} without a region_markers entry",
                mesh.mesh_name, marker
            ));
        }
    }

    let mut node_marker_sets = vec![BTreeSet::<u32>::new(); mesh.nodes.len()];
    for cell in mesh.cells.iter() {
        let marker = mesh.element_markers[cell.ordinal];
        if marker == AIR_REGION_MARKER {
            continue;
        }
        for &node in cell.nodes {
            if let Some(slot) = node_marker_sets.get_mut(node as usize) {
                slot.insert(marker);
            }
        }
    }

    let mut node_owner = vec![0u32; mesh.nodes.len()];
    let mut shared_interface_nodes: Vec<(u32, Vec<u32>)> = Vec::new();
    for (node_index, markers) in node_marker_sets.iter().enumerate() {
        if markers.is_empty() {
            continue;
        }
        node_owner[node_index] = *markers.iter().next().expect("non-empty set");
        if markers.len() > 1 {
            shared_interface_nodes.push((node_index as u32, markers.iter().copied().collect()));
        }
    }

    let mut face_markers = BTreeMap::<Vec<u32>, BTreeSet<u32>>::new();
    let mut all_face_markers = BTreeMap::<Vec<u32>, BTreeSet<u32>>::new();
    for cell in mesh.cells.iter() {
        let marker = mesh.element_markers[cell.ordinal];
        for face in cell_facets(cell.cell_type, cell.nodes) {
            let key = sorted_face_key(&face);
            all_face_markers
                .entry(key.clone())
                .or_default()
                .insert(marker);
            if marker == AIR_REGION_MARKER {
                continue;
            }
            face_markers.entry(key).or_default().insert(marker);
        }
    }

    let mut face_owner = BTreeMap::<Vec<u32>, u32>::new();
    for (face_key, markers) in &face_markers {
        if markers.len() <= 1 {
            face_owner.insert(
                face_key.clone(),
                markers.iter().copied().next().unwrap_or(0),
            );
            continue;
        }
        face_owner.insert(
            face_key.clone(),
            markers
                .iter()
                .copied()
                .find(|marker| *marker != AIR_REGION_MARKER)
                .unwrap_or(AIR_REGION_MARKER),
        );
    }

    let interface_faces = mesh
        .facets
        .iter()
        .filter_map(|facet| {
            if facet.role != fullmag_ir::FemFacetRoleIR::MaterialInterface {
                return None;
            }
            let face_key = sorted_face_key(facet.nodes);
            let markers = all_face_markers.get(&face_key)?;
            if markers.len() <= 1 {
                return None;
            }
            let mut ordered = markers.iter().copied().collect::<Vec<_>>();
            ordered.sort_unstable();
            Some(SharedInterfaceFace {
                facet_global_ordinal: facet.global_ordinal,
                facet_type: facet.facet_type,
                markers: ordered,
            })
        })
        .collect::<Vec<_>>();

    Ok(SharedDomainAnalysis {
        node_owner,
        face_owner,
        ordered_regions,
        shared_interface_nodes,
        interface_faces,
    })
}

pub(crate) fn validate_packing_constraints(
    analysis: &SharedDomainAnalysis,
    mesh_name: &str,
    solver_supports_conformal: bool,
) -> Result<(), String> {
    if !solver_supports_conformal && !analysis.shared_interface_nodes.is_empty() {
        return Err(format!(
            "shared-domain FEM mesh '{}' currently requires disjoint node ownership; {} interface nodes detected. This will be supported in a future release.",
            mesh_name,
            analysis.shared_interface_nodes.len()
        ));
    }
    Ok(())
}

fn mesh_bounds_from_node_indices(
    mesh: &MeshIR,
    node_indices: &[u32],
) -> Option<([f64; 3], [f64; 3])> {
    bounds_from_points(
        node_indices
            .iter()
            .filter_map(|index| mesh.nodes.get(*index as usize)),
    )
}

fn collect_boundary_face_node_indices(mesh: &MeshIR, boundary_face_indices: &[u32]) -> Vec<u32> {
    let mut unique = BTreeSet::new();
    for face_index in boundary_face_indices {
        let Some(face) = mesh.facets.item_nodes(*face_index as usize) else {
            continue;
        };
        unique.extend(face.iter().copied());
    }
    unique.into_iter().collect()
}

pub(crate) fn pack_mesh_by_analysis(
    mesh: &MeshIR,
    analysis: &SharedDomainAnalysis,
) -> Result<(MeshIR, Vec<FemObjectSegmentIR>, Vec<FemMeshPartIR>), String> {
    pack_mesh_by_analysis_with_options(mesh, analysis, false, false)
        .map(|(reordered_mesh, segments, parts, _)| (reordered_mesh, segments, parts))
}

pub(crate) fn pack_mesh_by_analysis_with_options(
    mesh: &MeshIR,
    analysis: &SharedDomainAnalysis,
    preserve_shared_nodes: bool,
    keep_bonded_interfaces: bool,
) -> Result<
    (
        MeshIR,
        Vec<FemObjectSegmentIR>,
        Vec<FemMeshPartIR>,
        BTreeMap<u32, BTreeMap<usize, u32>>,
    ),
    String,
> {
    let ordered_regions = &analysis.ordered_regions;
    let shared_markers_by_node = analysis
        .shared_interface_nodes
        .iter()
        .map(|(node_index, markers)| (*node_index as usize, markers.clone()))
        .collect::<BTreeMap<_, _>>();

    let mut reordered_nodes = Vec::with_capacity(mesh.nodes.len());
    let mut node_start_by_marker = BTreeMap::new();
    let mut node_count_by_marker = BTreeMap::new();
    let mut node_map_by_object = BTreeMap::<String, BTreeMap<usize, u32>>::new();
    let mut coordinate_map_by_object = BTreeMap::<String, BTreeMap<[u64; 3], u32>>::new();
    let mut global_shared_node_map = BTreeMap::<usize, u32>::new();
    let mut global_node_map = BTreeMap::<usize, u32>::new();
    let mut global_coordinate_map = BTreeMap::<[u64; 3], u32>::new();
    for entry in ordered_regions {
        let marker = entry.marker;
        node_start_by_marker.insert(marker, reordered_nodes.len() as u32);
        let object_node_map = node_map_by_object
            .entry(entry.object_id.clone())
            .or_default();
        let object_coordinate_map = coordinate_map_by_object
            .entry(entry.object_id.clone())
            .or_default();
        for (node_index, owner) in analysis.node_owner.iter().enumerate() {
            let shared_with_marker = shared_markers_by_node
                .get(&node_index)
                .map(|markers| markers.contains(&marker))
                .unwrap_or(false);
            if (*owner == marker || shared_with_marker)
                && !object_node_map.contains_key(&node_index)
            {
                if preserve_shared_nodes && shared_markers_by_node.contains_key(&node_index) {
                    if let Some(&existing_shared) = global_shared_node_map.get(&node_index) {
                        object_node_map.insert(node_index, existing_shared);
                        let key = coordinate_key(mesh.nodes[node_index]);
                        object_coordinate_map.entry(key).or_insert(existing_shared);
                        continue;
                    }
                }
                let key = coordinate_key(mesh.nodes[node_index]);
                if keep_bonded_interfaces {
                    if let Some(&existing_index) = global_node_map
                        .get(&node_index)
                        .or_else(|| global_coordinate_map.get(&key))
                    {
                        object_node_map.insert(node_index, existing_index);
                        object_coordinate_map.insert(key, existing_index);
                        continue;
                    }
                }
                if let Some(existing_index) = object_coordinate_map.get(&key) {
                    object_node_map.insert(node_index, *existing_index);
                    if preserve_shared_nodes && shared_markers_by_node.contains_key(&node_index) {
                        global_shared_node_map
                            .entry(node_index)
                            .or_insert(*existing_index);
                    }
                } else {
                    let new_index = reordered_nodes.len() as u32;
                    object_node_map.insert(node_index, new_index);
                    object_coordinate_map.insert(key, new_index);
                    if preserve_shared_nodes && shared_markers_by_node.contains_key(&node_index) {
                        global_shared_node_map.insert(node_index, new_index);
                    }
                    if keep_bonded_interfaces {
                        global_node_map.insert(node_index, new_index);
                        global_coordinate_map.insert(key, new_index);
                    }
                    reordered_nodes.push(mesh.nodes[node_index]);
                }
            }
        }
        let start = *node_start_by_marker
            .get(&marker)
            .expect("node_start inserted above");
        node_count_by_marker.insert(marker, reordered_nodes.len() as u32 - start);
    }
    let node_map_by_marker = ordered_regions
        .iter()
        .map(|entry| {
            (
                entry.marker,
                node_map_by_object
                    .get(&entry.object_id)
                    .cloned()
                    .unwrap_or_default(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut air_node_map = BTreeMap::<usize, u32>::new();
    for (node_index, owner) in analysis.node_owner.iter().enumerate() {
        if *owner == AIR_REGION_MARKER {
            air_node_map.insert(node_index, reordered_nodes.len() as u32);
            reordered_nodes.push(mesh.nodes[node_index]);
        }
    }

    let remap_node = |old_index: u32, owner_marker: u32| -> Result<u32, String> {
        let old_index = old_index as usize;
        if owner_marker == AIR_REGION_MARKER {
            if let Some(new_index) = air_node_map.get(&old_index) {
                return Ok(*new_index);
            }
            let fallback_marker = *analysis.node_owner.get(old_index).ok_or_else(|| {
                format!(
                    "shared-domain FEM mesh '{}' references node {} outside node_owner bounds",
                    mesh.mesh_name, old_index
                )
            })?;
            return node_map_by_marker
                .get(&fallback_marker)
                .and_then(|mapping| mapping.get(&old_index))
                .copied()
                .ok_or_else(|| {
                    format!(
                        "shared-domain FEM mesh '{}' is missing a magnetic remap for air-adjacent node {}",
                        mesh.mesh_name, old_index
                    )
                });
        }
        node_map_by_marker
            .get(&owner_marker)
            .and_then(|mapping| mapping.get(&old_index))
            .copied()
            .ok_or_else(|| {
                format!(
                    "shared-domain FEM mesh '{}' is missing a remap for node {} in marker {}",
                    mesh.mesh_name, old_index, owner_marker
                )
            })
    };

    let mut reordered_cell_types = Vec::with_capacity(mesh.cell_count());
    let mut reordered_cell_global_ordinals = Vec::with_capacity(mesh.cell_count());
    let mut reordered_cell_mesh_parts = Vec::with_capacity(mesh.cells.mesh_parts.len());
    let mut reordered_cell_offsets = vec![0u32];
    let mut reordered_cell_nodes = Vec::with_capacity(mesh.cells.nodes.len());
    let mut reordered_markers = Vec::with_capacity(mesh.element_markers.len());
    let mut element_start_by_marker = BTreeMap::new();
    let mut element_count_by_marker = BTreeMap::new();
    for entry in ordered_regions {
        let marker = entry.marker;
        element_start_by_marker.insert(marker, reordered_cell_types.len() as u32);
        for cell in mesh.cells.iter() {
            if mesh.element_markers[cell.ordinal] != marker {
                continue;
            }
            reordered_cell_types.push(cell.cell_type);
            reordered_cell_global_ordinals.push(cell.global_ordinal);
            if let Some(mesh_part) = mesh.cells.mesh_parts.get(cell.ordinal) {
                reordered_cell_mesh_parts.push(*mesh_part);
            }
            for node in cell.nodes {
                reordered_cell_nodes.push(remap_node(*node, marker)?);
            }
            reordered_cell_offsets.push(reordered_cell_nodes.len() as u32);
            reordered_markers.push(marker);
        }
        let start = *element_start_by_marker
            .get(&marker)
            .expect("element_start inserted above");
        element_count_by_marker.insert(marker, reordered_cell_types.len() as u32 - start);
    }
    for cell in mesh.cells.iter() {
        if mesh.element_markers[cell.ordinal] != 0 {
            continue;
        }
        reordered_cell_types.push(cell.cell_type);
        reordered_cell_global_ordinals.push(cell.global_ordinal);
        if let Some(mesh_part) = mesh.cells.mesh_parts.get(cell.ordinal) {
            reordered_cell_mesh_parts.push(*mesh_part);
        }
        for node in cell.nodes {
            reordered_cell_nodes.push(remap_node(*node, 0)?);
        }
        reordered_cell_offsets.push(reordered_cell_nodes.len() as u32);
        reordered_markers.push(0);
    }

    let mut reordered_facet_types = Vec::with_capacity(mesh.facet_count());
    let mut reordered_facet_global_ordinals = Vec::with_capacity(mesh.facet_count());
    let mut reordered_facet_roles = Vec::with_capacity(mesh.facet_count());
    let mut reordered_facet_offsets = vec![0u32];
    let mut reordered_facet_nodes = Vec::with_capacity(mesh.facets.nodes.len());
    let mut reordered_boundary_markers = Vec::with_capacity(mesh.boundary_markers.len());
    let mut boundary_start_by_marker = BTreeMap::new();
    let mut boundary_count_by_marker = BTreeMap::new();
    for entry in ordered_regions {
        let marker = entry.marker;
        boundary_start_by_marker.insert(marker, reordered_facet_types.len() as u32);
        for facet in mesh.facets.iter() {
            let owner = analysis
                .face_owner
                .get(&sorted_face_key(facet.nodes))
                .copied()
                .unwrap_or(0);
            if owner != marker {
                continue;
            }
            reordered_facet_types.push(facet.facet_type);
            reordered_facet_global_ordinals.push(facet.global_ordinal);
            reordered_facet_roles.push(facet.role);
            for node in facet.nodes {
                reordered_facet_nodes.push(remap_node(*node, marker)?);
            }
            reordered_facet_offsets.push(reordered_facet_nodes.len() as u32);
            reordered_boundary_markers.push(mesh.boundary_markers[facet.ordinal]);
        }
        let start = *boundary_start_by_marker
            .get(&marker)
            .expect("boundary_start inserted above");
        boundary_count_by_marker.insert(marker, reordered_facet_types.len() as u32 - start);
    }
    for facet in mesh.facets.iter() {
        let owner = analysis
            .face_owner
            .get(&sorted_face_key(facet.nodes))
            .copied()
            .unwrap_or(0);
        if owner != AIR_REGION_MARKER {
            continue;
        }
        reordered_facet_types.push(facet.facet_type);
        reordered_facet_global_ordinals.push(facet.global_ordinal);
        reordered_facet_roles.push(facet.role);
        for node in facet.nodes {
            reordered_facet_nodes.push(remap_node(*node, 0)?);
        }
        reordered_facet_offsets.push(reordered_facet_nodes.len() as u32);
        reordered_boundary_markers.push(mesh.boundary_markers[facet.ordinal]);
    }

    let mut reordered_periodic_node_pairs = Vec::with_capacity(mesh.periodic_node_pairs.len());
    for (pair_index, pair) in mesh.periodic_node_pairs.iter().enumerate() {
        let owner_a = *analysis
            .node_owner
            .get(pair.node_a as usize)
            .ok_or_else(|| {
                format!(
                    "shared-domain FEM mesh '{}' periodic node pair {} references node {} outside node_owner bounds",
                    mesh.mesh_name, pair_index, pair.node_a
                )
            })?;
        let owner_b = *analysis
            .node_owner
            .get(pair.node_b as usize)
            .ok_or_else(|| {
                format!(
                    "shared-domain FEM mesh '{}' periodic node pair {} references node {} outside node_owner bounds",
                    mesh.mesh_name, pair_index, pair.node_b
                )
            })?;
        reordered_periodic_node_pairs.push(fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: pair.pair_id.clone(),
            node_a: remap_node(pair.node_a, owner_a)?,
            node_b: remap_node(pair.node_b, owner_b)?,
        });
    }

    let mut object_segments = ordered_regions
        .iter()
        .map(|entry| FemObjectSegmentIR {
            object_id: entry.object_id.clone(),
            geometry_id: Some(entry.geometry_id.clone()),
            node_start: *node_start_by_marker.get(&entry.marker).unwrap_or(&0),
            node_count: *node_count_by_marker.get(&entry.marker).unwrap_or(&0),
            element_start: *element_start_by_marker.get(&entry.marker).unwrap_or(&0),
            element_count: *element_count_by_marker.get(&entry.marker).unwrap_or(&0),
            boundary_face_start: *boundary_start_by_marker.get(&entry.marker).unwrap_or(&0),
            boundary_face_count: *boundary_count_by_marker.get(&entry.marker).unwrap_or(&0),
        })
        .collect::<Vec<_>>();
    let air_node_start = ordered_regions
        .last()
        .and_then(|entry| {
            node_start_by_marker
                .get(&entry.marker)
                .zip(node_count_by_marker.get(&entry.marker))
                .map(|(start, count)| start + count)
        })
        .unwrap_or(0);
    let air_element_start = ordered_regions
        .last()
        .and_then(|entry| {
            element_start_by_marker
                .get(&entry.marker)
                .zip(element_count_by_marker.get(&entry.marker))
                .map(|(start, count)| start + count)
        })
        .unwrap_or(0);
    let air_boundary_face_start = ordered_regions
        .last()
        .and_then(|entry| {
            boundary_start_by_marker
                .get(&entry.marker)
                .zip(boundary_count_by_marker.get(&entry.marker))
                .map(|(start, count)| start + count)
        })
        .unwrap_or(0);
    let air_node_count = reordered_nodes.len() as u32 - air_node_start;
    let air_element_count = reordered_cell_types.len() as u32 - air_element_start;
    let air_boundary_face_count = reordered_facet_types.len() as u32 - air_boundary_face_start;
    if air_node_count > 0 || air_element_count > 0 || air_boundary_face_count > 0 {
        object_segments.push(FemObjectSegmentIR {
            object_id: AIR_OBJECT_SEGMENT_ID.to_string(),
            geometry_id: None,
            node_start: air_node_start,
            node_count: air_node_count,
            element_start: air_element_start,
            element_count: air_element_count,
            boundary_face_start: air_boundary_face_start,
            boundary_face_count: air_boundary_face_count,
        });
    }

    let reordered_mesh = MeshIR {
        quadratic_geometry: mesh.remap_quadratic_geometry(remap_node)?,
        mesh_name: mesh.mesh_name.clone(),
        nodes: reordered_nodes,
        cells: FemConnectivityIR {
            types: reordered_cell_types,
            offsets: reordered_cell_offsets,
            nodes: reordered_cell_nodes,
            global_ordinals: reordered_cell_global_ordinals,
            mesh_parts: reordered_cell_mesh_parts,
        },
        element_markers: reordered_markers,
        facets: FemFacetConnectivityIR {
            types: reordered_facet_types,
            roles: reordered_facet_roles,
            offsets: reordered_facet_offsets,
            nodes: reordered_facet_nodes,
            global_ordinals: reordered_facet_global_ordinals,
        },
        boundary_markers: reordered_boundary_markers,
        periodic_boundary_pairs: mesh.periodic_boundary_pairs.clone(),
        periodic_node_pairs: reordered_periodic_node_pairs,
        // Marker values are preserved during reorder — carry the quality map through.
        per_domain_quality: mesh.per_domain_quality.clone(),
    };
    validate_mesh_for_execution(&reordered_mesh).map_err(|errors| {
        format!(
            "shared-domain FEM mesh '{}' is invalid after segmentation: {}",
            mesh.mesh_name,
            errors.join("; ")
        )
    })?;
    let mut mesh_parts = build_mesh_parts_from_segments(
        &reordered_mesh,
        &object_segments,
        FemDomainMeshModeIR::SharedDomainMeshWithAir,
    );
    for (segment, part) in object_segments.iter().zip(mesh_parts.iter_mut()) {
        if part.role != FemMeshPartRole::MagneticObject {
            continue;
        }
        let node_indices = explicit_node_indices_for_segment(&reordered_mesh, segment);
        if node_indices.is_empty() {
            continue;
        }
        part.bounds_min =
            mesh_bounds_from_node_indices(&reordered_mesh, &node_indices).map(|(min, _)| min);
        part.bounds_max =
            mesh_bounds_from_node_indices(&reordered_mesh, &node_indices).map(|(_, max)| max);
        part.node_indices = node_indices;
    }

    // Boundary-role certification is required by airbox demag configuration,
    // but shared-domain segmentation is also used by non-demag studies.  Do
    // not make those studies fail merely because their mesh has no certified
    // outer boundary; materialize the outer-boundary part whenever the role is
    // available and let build_air_box_config enforce the strict contract for
    // demag paths.
    let outer_boundary_face_indices = reordered_mesh
        .certify_airbox_boundary_roles()
        .ok()
        .and_then(|roles| {
            roles
                .iter()
                .find(|entry| entry.role == fullmag_ir::BoundaryRole::GammaOut)
                .map(|entry| entry.marker)
        })
        .map(|outer_boundary_marker| {
            reordered_mesh
                .boundary_markers
                .iter()
                .enumerate()
                .filter_map(|(index, marker)| {
                    (*marker == outer_boundary_marker).then_some(index as u32)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !outer_boundary_face_indices.is_empty() {
        let node_indices =
            collect_boundary_face_node_indices(&reordered_mesh, &outer_boundary_face_indices);
        let bounds = mesh_bounds_from_node_indices(&reordered_mesh, &node_indices);
        mesh_parts.push(FemMeshPartIR {
            id: "part:outer_boundary".to_string(),
            label: "Outer Boundary".to_string(),
            role: FemMeshPartRole::OuterBoundary,
            object_id: None,
            geometry_id: None,
            material_id: None,
            element_selector: FemMeshPartSelector::ElementRange { start: 0, count: 0 },
            boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange { start: 0, count: 0 },
            node_selector: FemMeshPartSelector::NodeRange { start: 0, count: 0 },
            boundary_face_indices: outer_boundary_face_indices,
            node_indices,
            facet_global_ordinals: Vec::new(),
            bounds_min: bounds.map(|(min, _)| min),
            bounds_max: bounds.map(|(_, max)| max),
            parent_id: Some(format!("part:{}", AIR_OBJECT_SEGMENT_ID)),
        });
    }

    let marker_to_label = analysis
        .ordered_regions
        .iter()
        .map(|entry| (entry.marker, entry.geometry_id.clone()))
        .collect::<BTreeMap<_, _>>();
    let marker_to_object_id = analysis
        .ordered_regions
        .iter()
        .map(|entry| (entry.marker, entry.object_id.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut interface_facet_global_ordinals = BTreeMap::<(u32, u32), Vec<u64>>::new();
    let mut interface_node_sets = BTreeMap::<(u32, u32), BTreeSet<u32>>::new();
    let packed_facet_by_global_ordinal = reordered_mesh
        .facets
        .iter()
        .map(|facet| (facet.global_ordinal, facet.ordinal))
        .collect::<BTreeMap<_, _>>();
    for interface_face in &analysis.interface_faces {
        if interface_face.markers.len() < 2 {
            continue;
        }
        let mut pair = [interface_face.markers[0], interface_face.markers[1]];
        pair.sort_unstable();
        let pair_key = (pair[0], pair[1]);
        let Some(&packed_ordinal) =
            packed_facet_by_global_ordinal.get(&interface_face.facet_global_ordinal)
        else {
            return Err(format!(
                "shared-domain FEM mesh '{}' lost canonical interface facet {} during packing",
                mesh.mesh_name, interface_face.facet_global_ordinal
            ));
        };
        if reordered_mesh.facets.types.get(packed_ordinal).copied()
            != Some(interface_face.facet_type)
        {
            return Err(format!(
                "shared-domain FEM mesh '{}' changed canonical interface facet {} type during packing",
                mesh.mesh_name, interface_face.facet_global_ordinal
            ));
        }
        interface_facet_global_ordinals
            .entry(pair_key)
            .or_default()
            .push(interface_face.facet_global_ordinal);
        let node_set = interface_node_sets.entry(pair_key).or_default();
        if let Some(nodes) = reordered_mesh.facets.item_nodes(packed_ordinal) {
            node_set.extend(nodes.iter().copied());
        }
    }

    for ((left_marker, right_marker), facet_global_ordinals) in interface_facet_global_ordinals {
        if facet_global_ordinals.is_empty() {
            continue;
        }
        let left_label = if left_marker == AIR_REGION_MARKER {
            "Air".to_string()
        } else {
            marker_to_label
                .get(&left_marker)
                .cloned()
                .unwrap_or_else(|| format!("marker_{left_marker}"))
        };
        let right_label = if right_marker == AIR_REGION_MARKER {
            "Air".to_string()
        } else {
            marker_to_label
                .get(&right_marker)
                .cloned()
                .unwrap_or_else(|| format!("marker_{right_marker}"))
        };
        let node_indices = interface_node_sets
            .remove(&(left_marker, right_marker))
            .map(|set| set.into_iter().collect::<Vec<_>>())
            .unwrap_or_default();
        let bounds = mesh_bounds_from_node_indices(&reordered_mesh, &node_indices);
        let owning_object_id =
            interface_air_magnetic_owner_id(left_marker, right_marker, &marker_to_object_id);
        mesh_parts.push(FemMeshPartIR {
            id: format!("part:interface:{left_marker}:{right_marker}"),
            label: format!("{left_label} ↔ {right_label}"),
            role: FemMeshPartRole::Interface,
            object_id: owning_object_id.clone(),
            geometry_id: owning_object_id.clone(),
            material_id: None,
            element_selector: FemMeshPartSelector::ElementRange { start: 0, count: 0 },
            boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange { start: 0, count: 0 },
            node_selector: FemMeshPartSelector::NodeRange { start: 0, count: 0 },
            boundary_face_indices: facet_global_ordinals
                .iter()
                .filter_map(|global_ordinal| {
                    packed_facet_by_global_ordinal
                        .get(global_ordinal)
                        .map(|ordinal| *ordinal as u32)
                })
                .collect(),
            node_indices,
            facet_global_ordinals,
            bounds_min: bounds.map(|(min, _)| min),
            bounds_max: bounds.map(|(_, max)| max),
            parent_id: owning_object_id.map(|object_id| format!("part:{object_id}")),
        });
    }

    Ok((reordered_mesh, object_segments, mesh_parts, node_map_by_marker))
}

fn rebind_mixed_v2_certificate_after_packing(
    mesh: &MeshIR,
    certificate: &mut fullmag_ir::MixedLayerTopologyCertificateV2IR,
) -> Result<String, String> {
    let fingerprint_version = certificate.topology_fingerprint_version.clone();
    let fingerprint = mesh
        .mixed_topology_fingerprint_for_version(&fingerprint_version)
        .map_err(|error| format!("mixed v2 packed topology fingerprint failed: {error}"))?;

    let mut nodes_by_object = BTreeMap::<String, BTreeSet<u32>>::new();
    for region in &certificate.magnetic_regions {
        let mut nodes = BTreeSet::new();
        for (ordinal, marker) in mesh.element_markers.iter().enumerate() {
            if *marker != region.body_marker {
                continue;
            }
            let cell_nodes = mesh.cells.item_nodes(ordinal).ok_or_else(|| {
                format!(
                    "mixed v2 packed body '{}' has invalid cell CSR",
                    region.object_id
                )
            })?;
            nodes.extend(cell_nodes.iter().copied());
        }
        if nodes.is_empty() {
            return Err(format!(
                "mixed v2 packed body '{}' has no remapped cells",
                region.object_id
            ));
        }
        nodes_by_object.insert(region.object_id.clone(), nodes);
    }

    let region_metadata = certificate
        .magnetic_regions
        .iter()
        .map(|region| {
            (
                region.object_id.clone(),
                region.body_marker,
                region.material_marker,
            )
        })
        .collect::<Vec<_>>();
    for (object_id, _, _) in &region_metadata {
        let nodes = nodes_by_object
            .get(object_id)
            .ok_or_else(|| format!("mixed v2 packed body '{object_id}' has no node map"))?;
        if let Some(sweep) = certificate
            .magnetic_regions
            .iter_mut()
            .find(|candidate| candidate.object_id.as_str() == object_id.as_str())
            .and_then(|candidate| candidate.exact_sweep.as_mut())
        {
            sweep.topology_fingerprint_version = fingerprint_version.clone();
            sweep.topology_fingerprint = fingerprint.clone();
            sweep.node_order_digest = fullmag_ir::mixed_v2_node_order_digest(nodes);
        }
    }

    let mut bounds_by_object = BTreeMap::<String, ([f64; 3], [f64; 3])>::new();
    for (object_id, nodes) in &nodes_by_object {
        let node_indices = nodes.iter().copied().collect::<Vec<_>>();
        let bounds = mesh_bounds_from_node_indices(mesh, &node_indices).ok_or_else(|| {
            format!("mixed v2 packed body '{object_id}' has no finite node bounds")
        })?;
        bounds_by_object.insert(object_id.clone(), bounds);
    }
    for pair in &mut certificate.body_separation_pairs {
        let left = bounds_by_object.get(&pair.body_a).ok_or_else(|| {
            format!("mixed v2 packed separation body '{}' is missing", pair.body_a)
        })?;
        let right = bounds_by_object.get(&pair.body_b).ok_or_else(|| {
            format!("mixed v2 packed separation body '{}' is missing", pair.body_b)
        })?;
        let mut squared_gap = 0.0;
        for axis in 0..3 {
            let separation = (left.0[axis] - right.1[axis])
                .max(right.0[axis] - left.1[axis])
                .max(0.0);
            squared_gap += separation * separation;
        }
        pair.min_gap_m = squared_gap.sqrt();
    }

    for (object_id, body_marker, material_marker) in &region_metadata {
        let nodes = nodes_by_object
            .get(object_id)
            .ok_or_else(|| format!("mixed v2 packed body '{object_id}' has no node map"))?;
        let field = certificate
            .body_material_fields
            .iter_mut()
            .find(|field| field.object_id.as_str() == object_id.as_str())
            .ok_or_else(|| format!("mixed v2 packed body '{object_id}' has no material field"))?;
        field.node_order_digest = fullmag_ir::mixed_v2_node_order_digest(nodes);
        field.field_digest = fullmag_ir::mixed_v2_body_material_field_digest(
            field,
            &fingerprint_version,
            &fingerprint,
            *body_marker,
            *material_marker,
        )?;
    }

    certificate.topology_fingerprint = fingerprint.clone();
    Ok(fingerprint)
}

fn rebind_mixed_v3_certificate_after_packing(
    mesh: &MeshIR,
    node_map_by_marker: &BTreeMap<u32, BTreeMap<usize, u32>>,
    certificate: &mut fullmag_ir::MixedLayerTopologyCertificateV3IR,
) -> Result<String, String> {
    let fingerprint_version = certificate.topology_fingerprint_version.clone();
    let fingerprint = mesh
        .mixed_topology_fingerprint_for_version(&fingerprint_version)
        .map_err(|error| format!("mixed v3 packed topology fingerprint failed: {error}"))?;

    let mut body_marker_by_object = BTreeMap::<String, u32>::new();
    let mut nodes_by_object = BTreeMap::<String, BTreeSet<u32>>::new();
    let mut elements_by_object = BTreeMap::<String, Vec<u64>>::new();
    for region in &certificate.magnetic_regions {
        body_marker_by_object.insert(region.object_id.clone(), region.body_marker);
        let mut nodes = BTreeSet::new();
        let mut elements = Vec::new();
        for (ordinal, marker) in mesh.element_markers.iter().enumerate() {
            if *marker != region.body_marker {
                continue;
            }
            let cell_nodes = mesh.cells.item_nodes(ordinal).ok_or_else(|| {
                format!(
                    "mixed v3 packed body '{}' has invalid cell CSR",
                    region.object_id
                )
            })?;
            nodes.extend(cell_nodes.iter().copied());
            let global_ordinal = mesh
                .cells
                .global_ordinals
                .get(ordinal)
                .copied()
                .unwrap_or(ordinal as u64);
            elements.push(global_ordinal);
        }
        if nodes.is_empty() || elements.is_empty() {
            return Err(format!(
                "mixed v3 packed body '{}' has no remapped cells",
                region.object_id
            ));
        }
        nodes_by_object.insert(region.object_id.clone(), nodes);
        elements_by_object.insert(region.object_id.clone(), elements);
    }

    let remap_body_node = |body_marker: u32, old_node: u32, context: &str| -> Result<u32, String> {
        node_map_by_marker
            .get(&body_marker)
            .and_then(|mapping| mapping.get(&(old_node as usize)))
            .copied()
            .ok_or_else(|| {
                format!(
                    "mixed v3 packing remap missing node {old_node} for body_marker {body_marker} ({context})"
                )
            })
    };

    // Capture old->new remap for split-interface tie pairs before mutating interface_markers.
    let mut split_node_remap = BTreeMap::<u32, u32>::new();
    for marker in &certificate.interface_markers {
        if marker.pairing_kind != "split_coincident_pair" {
            continue;
        }
        let minus_marker = *body_marker_by_object
            .get(&marker.minus_object_id)
            .ok_or_else(|| {
                format!(
                    "mixed v3 split interface '{}' references unknown minus_object_id '{}'",
                    marker.marker_name, marker.minus_object_id
                )
            })?;
        let plus_object_id = marker.plus_object_id.as_deref().ok_or_else(|| {
            format!(
                "mixed v3 split interface '{}' is missing plus_object_id",
                marker.marker_name
            )
        })?;
        let plus_marker = *body_marker_by_object.get(plus_object_id).ok_or_else(|| {
            format!(
                "mixed v3 split interface '{}' references unknown plus_object_id '{plus_object_id}'",
                marker.marker_name
            )
        })?;
        for pair in &marker.facet_pairs {
            for &node in &pair.minus_nodes {
                let mapped = remap_body_node(minus_marker, node, &marker.marker_name)?;
                split_node_remap.insert(node, mapped);
            }
            for &node in &pair.plus_nodes {
                let mapped = remap_body_node(plus_marker, node, &marker.marker_name)?;
                split_node_remap.insert(node, mapped);
            }
        }
    }

    // Remap interface_markers facets and recompute interface_topology_digest.
    for marker in &mut certificate.interface_markers {
        let minus_marker = *body_marker_by_object
            .get(&marker.minus_object_id)
            .ok_or_else(|| {
                format!(
                    "mixed v3 interface '{}' references unknown minus_object_id '{}'",
                    marker.marker_name, marker.minus_object_id
                )
            })?;
        let plus_marker = match marker.plus_object_id.as_deref() {
            Some(plus_id) => Some(*body_marker_by_object.get(plus_id).ok_or_else(|| {
                format!(
                    "mixed v3 interface '{}' references unknown plus_object_id '{plus_id}'",
                    marker.marker_name
                )
            })?),
            None => None,
        };
        for pair in &mut marker.facet_pairs {
            let plus_m = plus_marker.ok_or_else(|| {
                format!(
                    "mixed v3 interface '{}' carries facet_pairs without plus_object_id",
                    marker.marker_name
                )
            })?;
            for node in &mut pair.minus_nodes {
                *node = remap_body_node(minus_marker, *node, &marker.marker_name)?;
            }
            for node in &mut pair.plus_nodes {
                *node = remap_body_node(plus_m, *node, &marker.marker_name)?;
            }
        }
        for facet in &mut marker.single_sided_facets {
            for node in &mut facet.nodes {
                *node = remap_body_node(minus_marker, *node, &marker.marker_name)?;
            }
        }
        marker.interface_topology_digest = fullmag_ir::mixed_v3_interface_marker_digest(marker)?;
    }

    // Remap scalar_potential_tie_pairs and recompute digest if present.
    if !certificate.scalar_potential_tie_pairs.is_empty() {
        let fallback_remap_any = |old_node: u32| -> Option<u32> {
            let mut found = None;
            for mapping in node_map_by_marker.values() {
                if let Some(&mapped) = mapping.get(&(old_node as usize)) {
                    if let Some(prev) = found {
                        if prev != mapped {
                            return None;
                        }
                    } else {
                        found = Some(mapped);
                    }
                }
            }
            found
        };
        for pair in &mut certificate.scalar_potential_tie_pairs {
            let old_a = pair[0];
            let old_b = pair[1];
            let new_a = split_node_remap
                .get(&old_a)
                .copied()
                .or_else(|| fallback_remap_any(old_a))
                .ok_or_else(|| {
                    format!("mixed v3 packing remap missing scalar tie node {old_a}")
                })?;
            let new_b = split_node_remap
                .get(&old_b)
                .copied()
                .or_else(|| fallback_remap_any(old_b))
                .ok_or_else(|| {
                    format!("mixed v3 packing remap missing scalar tie node {old_b}")
                })?;
            *pair = [new_a, new_b];
        }
        certificate.scalar_potential_tie_pairs_digest = Some(
            fullmag_ir::mixed_v3_scalar_tie_pairs_digest(&certificate.scalar_potential_tie_pairs),
        );
    }

    // Update region digests and exact_sweep evidence.
    let region_metadata = certificate
        .magnetic_regions
        .iter()
        .map(|region| {
            (
                region.object_id.clone(),
                region.body_marker,
                region.material_marker,
            )
        })
        .collect::<Vec<_>>();
    for region in &mut certificate.magnetic_regions {
        let nodes = nodes_by_object
            .get(&region.object_id)
            .ok_or_else(|| format!("mixed v3 packed body '{}' has no node map", region.object_id))?;
        let elements = elements_by_object
            .get(&region.object_id)
            .ok_or_else(|| {
                format!(
                    "mixed v3 packed body '{}' has no element map",
                    region.object_id
                )
            })?;
        let node_digest = fullmag_ir::mixed_v3_node_order_digest(nodes);
        let element_digest = fullmag_ir::mixed_v3_element_order_digest(elements);
        region.node_count = nodes.len() as u64;
        region.element_count = elements.len() as u64;
        region.node_order_digest = node_digest.clone();
        region.element_order_digest = element_digest;
        if let Some(sweep) = region.exact_sweep.as_mut() {
            sweep.topology_fingerprint_version = fingerprint_version.clone();
            sweep.topology_fingerprint = fingerprint.clone();
            sweep.node_order_digest = node_digest;
        }
    }

    // Update body_separation_pairs gaps and shared_node_counts.
    let mut bounds_by_object = BTreeMap::<String, ([f64; 3], [f64; 3])>::new();
    for (object_id, nodes) in &nodes_by_object {
        let node_indices = nodes.iter().copied().collect::<Vec<_>>();
        let bounds = mesh_bounds_from_node_indices(mesh, &node_indices).ok_or_else(|| {
            format!("mixed v3 packed body '{object_id}' has no finite node bounds")
        })?;
        bounds_by_object.insert(object_id.clone(), bounds);
    }
    for pair in &mut certificate.body_separation_pairs {
        let left = bounds_by_object.get(&pair.body_a).ok_or_else(|| {
            format!("mixed v3 packed separation body '{}' is missing", pair.body_a)
        })?;
        let right = bounds_by_object.get(&pair.body_b).ok_or_else(|| {
            format!("mixed v3 packed separation body '{}' is missing", pair.body_b)
        })?;
        let mut squared_gap = 0.0;
        for axis in 0..3 {
            let separation = (left.0[axis] - right.1[axis])
                .max(right.0[axis] - left.1[axis])
                .max(0.0);
            squared_gap += separation * separation;
        }
        pair.min_gap_m = squared_gap.sqrt();
        if let (Some(nodes_a), Some(nodes_b)) = (
            nodes_by_object.get(&pair.body_a),
            nodes_by_object.get(&pair.body_b),
        ) {
            pair.shared_node_count = nodes_a.intersection(nodes_b).count() as u64;
        }
    }

    // Update body_material_fields digests.
    for (object_id, body_marker, material_marker) in &region_metadata {
        let nodes = nodes_by_object
            .get(object_id)
            .ok_or_else(|| format!("mixed v3 packed body '{object_id}' has no node map"))?;
        let elements = elements_by_object
            .get(object_id)
            .ok_or_else(|| format!("mixed v3 packed body '{object_id}' has no element map"))?;
        let field = certificate
            .body_material_fields
            .iter_mut()
            .find(|field| field.object_id.as_str() == object_id.as_str())
            .ok_or_else(|| format!("mixed v3 packed body '{object_id}' has no material field"))?;
        field.node_order_digest = fullmag_ir::mixed_v3_node_order_digest(nodes);
        field.element_order_digest = fullmag_ir::mixed_v3_element_order_digest(elements);
        field.field_digest = fullmag_ir::mixed_v3_body_material_field_digest(
            field,
            &fingerprint_version,
            &fingerprint,
            *body_marker,
            *material_marker,
        )?;
    }

    certificate.topology_fingerprint = fingerprint.clone();
    certificate.certificate_digest = fullmag_ir::mixed_v3_certificate_digest(certificate)?;
    Ok(fingerprint)
}

fn interface_air_magnetic_owner_id(
    left_marker: u32,
    right_marker: u32,
    marker_to_label: &BTreeMap<u32, String>,
) -> Option<String> {
    if left_marker != AIR_REGION_MARKER && right_marker != AIR_REGION_MARKER {
        let left_owner = marker_to_label.get(&left_marker)?;
        let right_owner = marker_to_label.get(&right_marker)?;
        if left_owner == right_owner {
            return Some(left_owner.clone());
        }
        return None;
    }
    let magnetic_marker = match (
        left_marker == AIR_REGION_MARKER,
        right_marker == AIR_REGION_MARKER,
    ) {
        (true, false) => right_marker,
        (false, true) => left_marker,
        _ => return None,
    };
    marker_to_label.get(&magnetic_marker).cloned()
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn reorder_shared_domain_mesh(
    mesh: &MeshIR,
    region_markers: &[FemDomainRegionMarkerIR],
    solver_supports_conformal: bool,
) -> Result<(MeshIR, Vec<FemObjectSegmentIR>, Vec<FemMeshPartIR>), String> {
    let analysis = analyze_shared_domain_mesh(mesh, region_markers)?;
    validate_packing_constraints(&analysis, &mesh.mesh_name, solver_supports_conformal)?;
    pack_mesh_by_analysis(mesh, &analysis)
}

fn shared_domain_region_entries_for_problem(
    mesh: &MeshIR,
    problem: &ProblemIR,
    asset: &FemDomainMeshAssetIR,
) -> Result<Vec<SharedDomainRegionEntry>, String> {
    let canonical_magnet_owner_id = |magnet: &fullmag_ir::MagnetIR| {
        magnet
            .object_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(magnet.name.as_str())
            .to_string()
    };
    let object_id_for_geometry = |geometry_name: &str| {
        problem
            .regions
            .iter()
            .find(|region| region.geometry == geometry_name)
            .and_then(|region| {
                problem
                    .magnets
                    .iter()
                    .find(|magnet| magnet.region == region.name)
            })
            .map(&canonical_magnet_owner_id)
            .or_else(|| {
                problem
                    .physics_objects
                    .iter()
                    .find(|obj| obj.geometry_id == geometry_name || obj.object_id == geometry_name)
                    .map(|obj| obj.object_id.clone())
            })
            .unwrap_or_else(|| geometry_name.to_string())
    };
    let canonical_owner_for_region = |owner_object: &str| {
        problem
            .magnets
            .iter()
            .find(|magnet| {
                magnet.object_id.as_deref() == Some(owner_object)
                    || magnet.name == owner_object
                    || problem.regions.iter().any(|region| {
                        region.name == magnet.region && region.geometry == owner_object
                    })
            })
            .map(&canonical_magnet_owner_id)
            .unwrap_or_else(|| owner_object.to_string())
    };
    let mut entries = asset
        .region_markers
        .iter()
        .map(|region| SharedDomainRegionEntry {
            object_id: object_id_for_geometry(&region.geometry_name),
            geometry_id: region.geometry_name.clone(),
            marker: region.marker,
        })
        .collect::<Vec<_>>();

    let mesh_markers = mesh
        .element_markers
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    for marker in &asset.object_region_markers {
        if !mesh_markers.contains(&marker.marker) {
            continue;
        }
        let Some(region) = resolve_object_region_marker(problem, &marker.geometry_name)? else {
            return Err(format!(
                "FEM object-region marker '{}' does not resolve to an enabled region",
                marker.geometry_name
            ));
        };
        entries.push(SharedDomainRegionEntry {
            object_id: canonical_owner_for_region(&region.owner_object),
            geometry_id: marker.geometry_name.clone(),
            marker: marker.marker,
        });
    }
    Ok(entries)
}

fn validate_domain_object_region_identity(
    mesh: &MeshIR,
    problem: &ProblemIR,
    asset: &FemDomainMeshAssetIR,
) -> Result<(), String> {
    let expected = problem
        .object_regions
        .iter()
        .filter(|region| {
            region.enabled
                && matches!(
                    region.realization_policy,
                    fullmag_ir::RegionRealizationPolicyIR::Conformal
                )
        })
        .map(|region| region.region_id.as_str())
        .collect::<BTreeSet<_>>();
    let mut seen_ids = BTreeSet::new();
    let mut seen_conformal_ids = BTreeSet::new();
    let mut seen_markers = BTreeSet::new();
    for marker in &asset.object_region_markers {
        let Some(region) = resolve_object_region_marker(problem, &marker.geometry_name)? else {
            return Err(format!(
                "FEM object-region marker '{}' is not an enabled object region in the current ProblemIR",
                marker.geometry_name
            ));
        };
        if !seen_ids.insert(region.region_id.as_str()) {
            return Err(format!(
                "FEM object-region '{}' is referenced by more than one marker",
                region.region_id
            ));
        }
        if region.realization_policy == fullmag_ir::RegionRealizationPolicyIR::Conformal {
            seen_conformal_ids.insert(region.region_id.as_str());
        }
        if !seen_markers.insert(marker.marker) {
            return Err(format!(
                "FEM object-region marker value {} is duplicated",
                marker.marker
            ));
        }
        if !mesh.element_markers.contains(&marker.marker) {
            return Err(format!(
                "FEM object-region marker '{}'={} is absent from the current mesh topology",
                marker.geometry_name, marker.marker
            ));
        }
    }
    if seen_conformal_ids != expected {
        let missing = expected
            .difference(&seen_conformal_ids)
            .copied()
            .collect::<Vec<_>>();
        return Err(format!(
            "FEM object-region marker coverage is incomplete: missing enabled conformal region IDs {:?}",
            missing
        ));
    }
    if let Some(report) = asset.build_report.as_ref() {
        if report.object_region_markers != asset.object_region_markers {
            return Err(
                "FEM object-region marker map disagrees with the current shared-domain build report"
                    .to_string(),
            );
        }
    }
    Ok(())
}

fn reject_distinct_magnetic_object_face_contacts(
    mesh: &MeshIR,
    problem: &ProblemIR,
    analysis: &SharedDomainAnalysis,
    certified_conformal_pairs: &BTreeSet<(u32, u32)>,
) -> Result<(), String> {
    let mut magnetic_ids = BTreeSet::<&str>::new();
    for magnet in &problem.magnets {
        magnetic_ids.insert(magnet.name.as_str());
        if let Some(oid) = magnet.object_id.as_deref().filter(|id| !id.trim().is_empty()) {
            magnetic_ids.insert(oid);
        }
        if let Some(reg) = problem.regions.iter().find(|r| r.name == magnet.region) {
            magnetic_ids.insert(reg.geometry.as_str());
        }
    }
    let mut object_by_marker = BTreeMap::<u32, &str>::new();
    for region in &analysis.ordered_regions {
        // Bonded FM/NM and NM/NM elastic interfaces share continuous displacement u in H1;
        // only direct face contacts between two distinct ferromagnetic bodies require
        // magnetization splitting and remain unsupported.
        let is_magnetic_region = magnetic_ids.contains(region.object_id.as_str())
            || magnetic_ids.contains(region.geometry_id.as_str());
        if !is_magnetic_region {
            continue;
        }
        if let Some(previous) = object_by_marker.insert(region.marker, region.object_id.as_str()) {
            if previous != region.object_id.as_str() {
                return Err(format!(
                    "fem_shared_domain_marker_owner_ambiguous: marker {} resolves to both '{}' and '{}'",
                    region.marker, previous, region.object_id
                ));
            }
        }
    }
    let object_ids = object_by_marker.values().copied().collect::<BTreeSet<_>>();
    if object_ids.len() < 2 {
        return Ok(());
    }
    let has_cross_object_shared_node =
        analysis.shared_interface_nodes.iter().any(|(_, markers)| {
            markers
                .iter()
                .filter_map(|marker| object_by_marker.get(marker).copied())
                .collect::<BTreeSet<_>>()
                .len()
                > 1
        });
    if !has_cross_object_shared_node {
        return Ok(());
    }

    let mut face_markers = BTreeMap::<Vec<u32>, BTreeSet<u32>>::new();
    for cell in mesh.cells.iter() {
        let marker = mesh.element_markers[cell.ordinal];
        if marker == AIR_REGION_MARKER {
            continue;
        }
        for face in cell_facets(cell.cell_type, cell.nodes) {
            face_markers
                .entry(sorted_face_key(&face))
                .or_default()
                .insert(marker);
        }
    }

    for (face, markers) in face_markers {
        let object_ids = markers
            .iter()
            .filter_map(|marker| object_by_marker.get(marker).copied())
            .collect::<BTreeSet<_>>();
        if object_ids.len() > 1 {
            let marker_vec: Vec<u32> = markers.iter().copied().collect();
            let all_pairs_certified = marker_vec.len() == 2
                && certified_conformal_pairs.contains(&(
                    marker_vec[0].min(marker_vec[1]),
                    marker_vec[0].max(marker_vec[1]),
                ));
            if !all_pairs_certified {
                return Err(format!(
                    "fem_shared_domain_object_contact_unsupported: face {:?} joins distinct magnetic objects {:?}; node splitting has no accepted native typed-facet/space contract",
                    face,
                    object_ids
                ));
            }
        }
    }
    Ok(())
}

fn cell_family_name(cell_type: FemCellTypeIR) -> &'static str {
    match cell_type {
        FemCellTypeIR::Tet4 => "tet4",
        FemCellTypeIR::Prism6 => "prism6",
        FemCellTypeIR::Pyramid5 => "pyramid5",
        FemCellTypeIR::Hex8 => "hex8",
    }
}

fn facet_family_name(facet_type: fullmag_ir::FemFacetTypeIR) -> &'static str {
    match facet_type {
        fullmag_ir::FemFacetTypeIR::Tri3 => "tri3",
        fullmag_ir::FemFacetTypeIR::Quad4 => "quad4",
    }
}

fn mixed_topology_families(mesh: &MeshIR) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    let cell_families = mesh
        .cells
        .types
        .iter()
        .copied()
        .map(cell_family_name)
        .collect::<BTreeSet<_>>();
    let facet_families = mesh
        .facets
        .types
        .iter()
        .copied()
        .map(facet_family_name)
        .collect::<BTreeSet<_>>();
    let is_tetrahedral = cell_families.iter().all(|family| *family == "tet4")
        && facet_families.iter().all(|family| *family == "tri3");
    (!is_tetrahedral).then(|| {
        (
            cell_families.into_iter().collect(),
            facet_families.into_iter().collect(),
        )
    })
}

fn authored_runtime_device(problem: &ProblemIR) -> &str {
    problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(|value| value.get("device"))
        .and_then(Value::as_str)
        .unwrap_or("auto")
}

fn effective_runtime_device(problem: &ProblemIR) -> &str {
    problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(|value| value.get("device"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| authored_runtime_device(problem))
}

fn validate_mixed_p1_build_report(
    report: &fullmag_ir::FemSharedDomainBuildReportIR,
    phase: &str,
) -> Result<(), String> {
    let explicit_no_fallback = report
        .fallbacks_triggered
        .as_ref()
        .is_some_and(Vec::is_empty);
    if explicit_no_fallback && !report.degraded {
        Ok(())
    } else {
        Err(format!(
            "fem_mixed_p1_build_report_rejected: phase={phase}; fallbacks_triggered={:?}; degraded={}; required=fallbacks_triggered[]+degraded_false; fallback=none",
            report.fallbacks_triggered, report.degraded
        ))
    }
}

fn mixed_p1_supports_time_evolution(problem: &ProblemIR) -> bool {
    matches!(
        &problem.study,
        fullmag_ir::StudyIR::TimeEvolution {
            dynamics: fullmag_ir::DynamicsIR::Llg { integrator, .. },
            ..
        } if matches!(integrator.as_str(), "auto" | "heun" | "rk4" | "rk23" | "rk45")
    )
}

fn mixed_p1_scope_failed_predicates(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV1IR,
) -> Vec<&'static str> {
    let fem_order = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .map(|hints| hints.order);
    let device = match effective_runtime_device(problem) {
        "cuda" => "gpu",
        device => device,
    };
    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut unsupported_energy = false;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::Demag { realization }
                if matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::Auto
                        | fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) =>
            {
                demag_count += 1;
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. } => {}
            fullmag_ir::EnergyTermIR::Zeeman { .. } => {}
            _ => unsupported_energy = true,
        }
    }

    let active_field_drive = problem
        .field_drives
        .iter()
        .any(|drive| crate::util::field_drive_is_active(drive, problem));
    let supports_time_evolution = mixed_p1_supports_time_evolution(problem);

    let mut failed = Vec::new();
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
        failed.push("backend_not_explicit_fem");
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        failed.push("execution_mode_not_strict");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
        failed.push("precision_not_double");
    }
    if !matches!(device, "cpu" | "gpu") {
        failed.push("device_not_explicit_cpu_or_gpu");
    }
    if fem_order != Some(1) {
        failed.push("fem_order_not_p1");
    }
    if problem.geometry.entries.len() != 1
        || !matches!(
            problem.geometry.entries.first(),
            Some(fullmag_ir::GeometryEntryIR::Box { .. })
        )
    {
        failed.push("geometry_not_exactly_one_axis_aligned_box");
    }
    if problem.regions.len() != 1 {
        failed.push("region_count_not_one");
    }
    if problem.magnets.len() != 1 {
        failed.push("magnet_count_not_one");
    }
    if problem.materials.len() != 1 {
        failed.push("material_count_not_one");
    }
    if problem.materials.iter().any(|material| {
        material.ms_field.is_some() || material.a_field.is_some() || material.alpha_field.is_some()
    }) {
        failed.push("unsupported_material_field_or_dmi");
    }
    if !problem.object_regions.is_empty()
        || !problem.material_parameter_fields.is_empty()
        || !problem.couplings.is_empty()
        || !problem.current_modules.is_empty()
        || !problem.spin_torque_modules.is_empty()
        || problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some()
        || problem.stt_thickness.is_some()
        || problem.stt_fixed_layer_position.is_some()
        || problem.temperature.is_some()
        || !problem.elastic_materials.is_empty()
        || !problem.elastic_bodies.is_empty()
        || !problem.magnetostriction_laws.is_empty()
        || !problem.mechanical_bcs.is_empty()
        || !problem.mechanical_interfaces.is_empty()
        || !problem.mechanical_loads.is_empty()
        || problem.pbc.is_some()
    {
        failed.push("unsupported_extended_module");
    }
    let supports_relaxation = matches!(
        &problem.study,
        fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            ..
        }
    );
    if !supports_relaxation && !supports_time_evolution {
        failed.push("unsupported_study");
    }
    if active_field_drive && !supports_time_evolution {
        failed.push("unsupported_regional_field_drive");
    }
    if exchange_count == 0 {
        failed.push("missing_exchange");
    } else if exchange_count != 1 {
        failed.push("exchange_term_count_not_one");
    }
    if demag_count == 0 {
        failed.push("missing_qualified_demag");
    } else if demag_count != 1 {
        failed.push("demag_term_count_not_one");
    }
    if unsupported_energy {
        failed.push("unsupported_energy_term");
    }
    if !(1..=3).contains(&certificate.requested_layer_count) {
        failed.push("requested_layer_count_outside_1_to_3");
    }
    if certificate.realized_layer_count != certificate.requested_layer_count {
        failed.push("realized_layer_count_mismatch");
    }
    if certificate.magnetic_plane_coordinates_m.len()
        != certificate.requested_layer_count as usize + 1
    {
        failed.push("magnetic_plane_count_mismatch");
    }
    if !certificate.fallbacks_triggered.is_empty() {
        failed.push("mesh_fallback_triggered");
    }
    failed
}

fn validate_mixed_p1_execution_scope(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV1IR,
) -> Result<(), String> {
    let failed = mixed_p1_scope_failed_predicates(problem, certificate);
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "fem_mixed_p1_scope_rejected: failed_predicates=[{}]; required=explicit_fem+explicit_cpu_or_gpu+strict+double+P1+one_axis_aligned_box+exact_1_to_3_layers+uniform_material+exchange+uniform_or_nodal_uniaxial_or_cubic_anisotropy+dmi_cpu_or_gpu+auto_or_poisson_open_boundary_order_one+relaxation_PG_BB_NCG_LLG_overdamped_or_time_evolution_heun_rk4_rk23_rk45+regional_field_drive_supported_by_time_evolution; requested_backend={:?}; requested_device={}; requested_precision={:?}; execution_mode={:?}; study={:?}; energy_terms={:?}; fallback=none",
        failed.join(","),
        problem.backend_policy.requested_backend,
        effective_runtime_device(problem),
        problem.backend_policy.execution_precision,
        problem.validation_profile.execution_mode,
        problem.study,
        problem.energy_terms,
    ))
}

fn pure_prism_p2_scope_failed_predicates(
    problem: &ProblemIR,
    certificate: &fullmag_ir::PurePrismTopologyCertificateV1IR,
) -> Vec<&'static str> {
    let fem_order = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .map(|hints| hints.order);
    let device = match effective_runtime_device(problem) {
        "cuda" => "gpu",
        device => device,
    };
    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut unsupported_energy = false;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::Demag { realization }
                if matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::Auto
                        | fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) =>
            {
                demag_count += 1;
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. } => {}
            fullmag_ir::EnergyTermIR::Zeeman { .. } => {}
            _ => unsupported_energy = true,
        }
    }

    let active_field_drive = problem
        .field_drives
        .iter()
        .any(|drive| crate::util::field_drive_is_active(drive, problem));
    let supports_time_evolution = mixed_p1_supports_time_evolution(problem);
    let supports_relaxation = matches!(
        &problem.study,
        fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            ..
        }
    );

    let mut failed = Vec::new();
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
        failed.push("backend_not_explicit_fem");
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        failed.push("execution_mode_not_strict");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
        failed.push("precision_not_double");
    }
    if !matches!(device, "cpu" | "gpu") {
        failed.push("device_not_explicit_cpu_or_gpu");
    }
    if fem_order != Some(1) {
        failed.push("fem_order_not_p1");
    }
    if problem.geometry.entries.len() != 1
        || !matches!(
            problem.geometry.entries.first(),
            Some(fullmag_ir::GeometryEntryIR::Box { .. })
        )
    {
        failed.push("geometry_not_exactly_one_axis_aligned_box");
    }
    if problem.regions.len() != 1 {
        failed.push("region_count_not_one");
    }
    if problem.magnets.len() != 1 {
        failed.push("magnet_count_not_one");
    }
    if problem.materials.len() != 1 {
        failed.push("material_count_not_one");
    }
    if problem.materials.iter().any(|material| {
        material.ms_field.is_some() || material.a_field.is_some() || material.alpha_field.is_some()
    }) {
        failed.push("unsupported_material_field_or_dmi");
    }
    if !problem.object_regions.is_empty()
        || !problem.material_parameter_fields.is_empty()
        || !problem.couplings.is_empty()
        || !problem.current_modules.is_empty()
        || !problem.spin_torque_modules.is_empty()
        || problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some()
        || problem.stt_thickness.is_some()
        || problem.stt_fixed_layer_position.is_some()
        || problem.temperature.is_some()
        || !problem.elastic_materials.is_empty()
        || !problem.elastic_bodies.is_empty()
        || !problem.magnetostriction_laws.is_empty()
        || !problem.mechanical_bcs.is_empty()
        || !problem.mechanical_interfaces.is_empty()
        || !problem.mechanical_loads.is_empty()
        || problem.pbc.is_some()
    {
        failed.push("unsupported_extended_module");
    }
    if !supports_relaxation && !supports_time_evolution {
        failed.push("unsupported_study");
    }
    if active_field_drive && !supports_time_evolution {
        failed.push("unsupported_regional_field_drive");
    }
    if exchange_count == 0 {
        failed.push("missing_exchange");
    } else if exchange_count != 1 {
        failed.push("exchange_term_count_not_one");
    }
    if demag_count == 0 {
        failed.push("missing_qualified_demag");
    } else if demag_count != 1 {
        failed.push("demag_term_count_not_one");
    }
    if unsupported_energy {
        failed.push("unsupported_energy_term");
    }
    if certificate.requested_layer_count == 0 {
        failed.push("requested_layer_count_zero");
    }
    if certificate.realized_layer_count != certificate.requested_layer_count {
        failed.push("realized_layer_count_mismatch");
    }
    if certificate.lower_air_layer_count == 0 || certificate.upper_air_layer_count == 0 {
        failed.push("air_layer_count_zero");
    }
    if certificate.magnetic_plane_coordinates_m.len()
        != certificate.requested_layer_count as usize + 1
    {
        failed.push("magnetic_plane_count_mismatch");
    }
    if !certificate.fallbacks_triggered.is_empty() {
        failed.push("mesh_fallback_triggered");
    }
    failed
}

fn validate_pure_prism_p2_execution_scope(
    problem: &ProblemIR,
    certificate: &fullmag_ir::PurePrismTopologyCertificateV1IR,
) -> Result<(), String> {
    let failed = pure_prism_p2_scope_failed_predicates(problem, certificate);
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "fem_pure_prism_p2_scope_rejected: failed_predicates=[{}]; required=explicit_fem+explicit_cpu_or_gpu+strict+double+P1+one_axis_aligned_box+exact_layers_ge_1+uniform_material+exchange+uniform_or_nodal_uniaxial_or_cubic_anisotropy+dmi_cpu_or_gpu+auto_or_poisson_open_boundary+relaxation_PG_BB_NCG_LLG_overdamped_or_time_evolution_heun_rk4_rk23_rk45+regional_field_drive_supported_by_time_evolution; requested_backend={:?}; requested_device={}; requested_precision={:?}; execution_mode={:?}; study={:?}; energy_terms={:?}; fallback=none",
        failed.join(","),
        problem.backend_policy.requested_backend,
        effective_runtime_device(problem),
        problem.backend_policy.execution_precision,
        problem.validation_profile.execution_mode,
        problem.study,
        problem.energy_terms,
    ))
}

fn mixed_v2_scalar_field_value(
    field: &fullmag_ir::BodyMaterialFieldV2IR,
    name: &str,
) -> Option<f64> {
    field.values.get(name).and_then(Value::as_f64)
}

fn mixed_v2_body_material_matches_problem(
    problem: &ProblemIR,
    region: &fullmag_ir::MagneticRegionV2IR,
    field: &fullmag_ir::BodyMaterialFieldV2IR,
) -> bool {
    let Some(magnet) = problem.magnets.iter().find(|magnet| {
        magnet.name == region.object_id
            || magnet.object_id.as_deref() == Some(region.object_id.as_str())
    }) else {
        return false;
    };
    let Some(material) = problem
        .materials
        .iter()
        .find(|material| material.name == magnet.material)
    else {
        return false;
    };
    // Material constants carry different SI scales (for example Aex is
    // O(1e-11) while Ms is O(1e6)).  A unitless absolute floor of 1.0 would
    // accept a materially different exchange constant, so compare scalars
    // on their own scale and reserve an absolute tolerance for direction
    // components that may legitimately be zero.
    let close_scalar = |actual: Option<f64>, expected: f64| {
        actual.is_some_and(|actual| {
            actual.is_finite()
                && expected.is_finite()
                && (actual - expected).abs()
                    <= 1.0e-12 * actual.abs().max(expected.abs()).max(1.0e-300)
        })
    };
    let close_axis = |actual: Option<f64>, expected: f64| {
        actual.is_some_and(|actual| {
            actual.is_finite()
                && expected.is_finite()
                && (actual - expected).abs() <= 1.0e-12
        })
    };
    let expected_axis = material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
    let axis_matches = field
        .values
        .get("anisotropy_axis")
        .and_then(Value::as_array)
        .is_some_and(|axis| {
            axis.len() == 3
                && axis
                    .iter()
                    .enumerate()
                    .all(|(index, value)| close_axis(value.as_f64(), expected_axis[index]))
        });
    close_scalar(
        mixed_v2_scalar_field_value(field, "Ms"),
        material.saturation_magnetisation,
    ) && close_scalar(
        mixed_v2_scalar_field_value(field, "Aex"),
        material.exchange_stiffness,
    ) && close_scalar(
        mixed_v2_scalar_field_value(field, "alpha"),
        material.damping,
    ) && close_scalar(
        mixed_v2_scalar_field_value(field, "Ku1"),
        material.uniaxial_anisotropy.unwrap_or(0.0),
    ) && axis_matches
}

fn mixed_p1_v2_scope_failed_predicates(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV2IR,
) -> Vec<&'static str> {
    let fem_order = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .map(|hints| hints.order);
    let device = match effective_runtime_device(problem) {
        "cuda" => "gpu",
        device => device,
    };
    let has_dmi = problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
                | fullmag_ir::EnergyTermIR::BulkDmi { .. }
                | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. }
        )
    }) || problem.materials.iter().any(|material| {
        material.interfacial_dmi.is_some()
            || material.bulk_dmi.is_some()
            || material.dind_field.is_some()
            || material.dbulk_field.is_some()
    });
    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut unsupported_energy = false;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::Demag { realization }
                if matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::Auto
                        | fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) =>
            {
                demag_count += 1
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::Zeeman { .. } => {}
            _ => unsupported_energy = true,
        }
    }
    let active_field_drive = problem
        .field_drives
        .iter()
        .any(|drive| crate::util::field_drive_is_active(drive, problem));
    let supports_relaxation = matches!(
        &problem.study,
        fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            ..
        }
    );
    let mut failed = Vec::new();
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem {
        failed.push("backend_not_explicit_fem");
    }
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        failed.push("execution_mode_not_strict");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
        failed.push("precision_not_double");
    }
    if !matches!(device, "cpu" | "gpu") {
        failed.push("device_not_explicit_cpu_or_gpu");
    }
    if fem_order != Some(1) {
        failed.push("fem_order_not_p1");
    }
    let body_count = certificate.magnetic_regions.len();
    if body_count < 2 {
        failed.push("v2_requires_multiple_magnetic_regions");
    }
    if problem.geometry.entries.len() != body_count {
        failed.push("geometry_region_count_differs_from_v2_certificate");
    }
    if problem.regions.len() != body_count {
        failed.push("region_count_differs_from_v2_certificate");
    }
    if problem.magnets.len() != body_count {
        failed.push("magnet_count_differs_from_v2_certificate");
    }
    if problem.materials.len() != body_count {
        failed.push("material_count_differs_from_v2_certificate");
    }
    for region in &certificate.magnetic_regions {
        let field = certificate
            .body_material_fields
            .iter()
            .find(|field| field.object_id == region.object_id);
        if field.is_none_or(|field| !mixed_v2_body_material_matches_problem(problem, region, field))
        {
            failed.push("v2_body_material_field_differs_from_problem");
            break;
        }
    }
    if !problem.object_regions.is_empty()
        || !problem.couplings.is_empty()
        || !problem.current_modules.is_empty()
        || !problem.spin_torque_modules.is_empty()
        || problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some()
        || problem.stt_thickness.is_some()
        || problem.stt_fixed_layer_position.is_some()
        || problem.temperature.is_some()
        || !problem.elastic_materials.is_empty()
        || !problem.elastic_bodies.is_empty()
        || !problem.magnetostriction_laws.is_empty()
        || !problem.mechanical_bcs.is_empty()
        || !problem.mechanical_interfaces.is_empty()
        || !problem.mechanical_loads.is_empty()
        || problem.pbc.is_some()
    {
        failed.push("unsupported_extended_module");
    }
    if !supports_relaxation {
        failed.push("v2_requires_relaxation");
    }
    if active_field_drive {
        failed.push("v2_regional_field_drive_not_bound_by_certificate");
    }
    if exchange_count == 0 {
        failed.push("missing_exchange");
    } else if exchange_count != 1 {
        failed.push("exchange_term_count_not_one");
    }
    if demag_count == 0 {
        failed.push("missing_qualified_demag");
    } else if demag_count != 1 {
        failed.push("demag_term_count_not_one");
    }
    if unsupported_energy {
        failed.push("unsupported_energy_term");
    }
    if has_dmi {
        failed.push("v2_dmi_not_bound_by_certificate");
    }
    if !problem.material_parameter_fields.is_empty()
        || problem.materials.iter().any(|material| {
            material.uniaxial_anisotropy_k2.is_some()
                || material.cubic_anisotropy_kc1.is_some()
                || material.cubic_anisotropy_kc2.is_some()
                || material.cubic_anisotropy_kc3.is_some()
                || material.cubic_anisotropy_axis1.is_some()
                || material.cubic_anisotropy_axis2.is_some()
                || material.ms_field.is_some()
                || material.a_field.is_some()
                || material.alpha_field.is_some()
                || material.ku_field.is_some()
                || material.ku2_field.is_some()
                || material.kc1_field.is_some()
                || material.kc2_field.is_some()
                || material.kc3_field.is_some()
        })
    {
        failed.push("v2_unbound_material_field");
    }
    if certificate
        .magnetic_regions
        .iter()
        .filter_map(|region| region.exact_sweep.as_ref())
        .count()
        != 1
    {
        failed.push("v2_requires_one_exact_swept_region");
    }
    if !certificate.fallbacks_triggered.is_empty() {
        failed.push("mesh_fallback_triggered");
    }
    failed
}

fn validate_mixed_p1_v2_execution_scope(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV2IR,
) -> Result<(), String> {
    let failed = mixed_p1_v2_scope_failed_predicates(problem, certificate);
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "fem_mixed_p1_v2_scope_rejected: failed_predicates=[{}]; required=explicit_fem+explicit_cpu_or_gpu+strict+double+P1+positive_gap_disconnected_regions+body_owned_p1_material_fields(Ms,Aex,alpha,Ku1,anisotropy_axis)+exchange+poisson_demag+bounded_relaxation+no_unbound_interactions_or_material_fields+no_fallback; fallback=none",
        failed.join(",")
    ))
}

fn mixed_v3_scalar_field_value(
    field: &fullmag_ir::BodyMaterialFieldV3IR,
    name: &str,
) -> Option<f64> {
    field.values.get(name).and_then(Value::as_f64)
}

fn problem_has_tier2_spin_transport(problem: &ProblemIR) -> bool {
    problem.spin_transport_modules.iter().any(|module| {
        module.solver.operator_version
            == crate::spin_transport::FEM_TIER2_BROKEN_H1_OPERATOR_VERSION
    })
}

fn is_tier2_nonmagnetic_v3_region(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV3IR,
    object_id: &str,
) -> bool {
    if !problem_has_tier2_spin_transport(problem) {
        return false;
    }
    let has_zero_ms = certificate
        .body_material_fields
        .iter()
        .find(|field| field.object_id == object_id)
        .and_then(|field| mixed_v3_scalar_field_value(field, "Ms"))
        == Some(0.0);
    if !has_zero_ms {
        return false;
    }
    let in_spin_domain = problem.spin_transport_modules.iter().any(|module| {
        module
            .domain
            .iter()
            .any(|region| region.object_id == object_id)
    });
    let in_charge_domain = problem.current_modules.iter().any(|module| {
        matches!(
            module,
            fullmag_ir::CurrentModuleIR::CurrentTransport {
                definition: Some(def),
                ..
            } if def.domain.iter().any(|region| region.object_id == object_id)
        )
    });
    in_spin_domain || in_charge_domain
}

fn mixed_v3_tier2_nonmagnetic_field_is_valid(field: &fullmag_ir::BodyMaterialFieldV3IR) -> bool {
    mixed_v3_scalar_field_value(field, "Ms") == Some(0.0)
        && mixed_v3_scalar_field_value(field, "Aex") == Some(0.0)
        && mixed_v3_scalar_field_value(field, "alpha") == Some(0.0)
        && mixed_v3_scalar_field_value(field, "Ku1") == Some(0.0)
}

fn mixed_v3_body_material_matches_problem(
    problem: &ProblemIR,
    region: &fullmag_ir::MagneticRegionV3IR,
    field: &fullmag_ir::BodyMaterialFieldV3IR,
) -> bool {
    let Some(magnet) = problem.magnets.iter().find(|magnet| {
        magnet.name == region.object_id
            || magnet.object_id.as_deref() == Some(region.object_id.as_str())
    }) else {
        return false;
    };
    let Some(material) = problem
        .materials
        .iter()
        .find(|material| material.name == magnet.material)
    else {
        return false;
    };
    let close_scalar = |actual: Option<f64>, expected: f64| {
        actual.is_some_and(|actual| {
            actual.is_finite()
                && expected.is_finite()
                && (actual - expected).abs()
                    <= 1.0e-12 * actual.abs().max(expected.abs()).max(1.0e-300)
        })
    };
    let close_axis = |actual: Option<f64>, expected: f64| {
        actual.is_some_and(|actual| {
            actual.is_finite()
                && expected.is_finite()
                && (actual - expected).abs() <= 1.0e-12
        })
    };
    let expected_axis = material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
    let axis_matches = field
        .values
        .get("anisotropy_axis")
        .and_then(Value::as_array)
        .is_some_and(|axis| {
            axis.len() == 3
                && axis
                    .iter()
                    .enumerate()
                    .all(|(index, value)| close_axis(value.as_f64(), expected_axis[index]))
        });
    close_scalar(
        mixed_v3_scalar_field_value(field, "Ms"),
        material.saturation_magnetisation,
    ) && close_scalar(
        mixed_v3_scalar_field_value(field, "Aex"),
        material.exchange_stiffness,
    ) && close_scalar(
        mixed_v3_scalar_field_value(field, "alpha"),
        material.damping,
    ) && close_scalar(
        mixed_v3_scalar_field_value(field, "Ku1"),
        material.uniaxial_anisotropy.unwrap_or(0.0),
    ) && axis_matches
}

fn mixed_p1_v3_scope_failed_predicates(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV3IR,
) -> Vec<&'static str> {
    let fem_order = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .map(|hints| hints.order);
    let device = match effective_runtime_device(problem) {
        "cuda" => "gpu",
        device => device,
    };
    let mut exchange_count = 0usize;
    let mut demag_count = 0usize;
    let mut unsupported_energy = false;
    let mut has_thermal_noise = problem.temperature.is_some_and(|t| t > 0.0);
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => exchange_count += 1,
            fullmag_ir::EnergyTermIR::ThermalNoise { temperature, .. } => {
                if *temperature > 0.0 {
                    has_thermal_noise = true;
                }
            }
            fullmag_ir::EnergyTermIR::Demag { realization }
                if matches!(
                    realization,
                    fullmag_ir::RequestedFemDemagIR::Auto
                        | fullmag_ir::RequestedFemDemagIR::PoissonRobin
                        | fullmag_ir::RequestedFemDemagIR::PoissonDirichlet
                ) =>
            {
                demag_count += 1;
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::BulkDmi { .. }
            | fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. }
            | fullmag_ir::EnergyTermIR::Zeeman { .. }
            | fullmag_ir::EnergyTermIR::OerstedCylinder { .. }
            | fullmag_ir::EnergyTermIR::OerstedField { .. } => {}
            _ => unsupported_energy = true,
        }
    }

    let supports_study = match &problem.study {
        fullmag_ir::StudyIR::Relaxation {
            algorithm:
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
                | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            ..
        } => true,
        fullmag_ir::StudyIR::TimeEvolution {
            dynamics: fullmag_ir::DynamicsIR::Llg { integrator, .. },
            ..
        } => matches!(
            integrator.as_str(),
            "auto" | "heun" | "rk4" | "rk23" | "rk45" | "bdf2" | "implicit_midpoint" | "esdirk"
        ),
        fullmag_ir::StudyIR::Eigenmodes { operator, .. } => {
            operator.kind.is_fem_full_tangent()
        }
        fullmag_ir::StudyIR::Hysteresis { .. }
        | fullmag_ir::StudyIR::IvSweep { .. }
        | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
        | fullmag_ir::StudyIR::RfFrequencySweep { .. } => true,
        _ => false,
    };
    let supports_study = supports_study
        && !(has_thermal_noise
            && matches!(
                &problem.study,
                fullmag_ir::StudyIR::Relaxation { .. }
                    | fullmag_ir::StudyIR::Eigenmodes { .. }
            ));

    let mut failed = Vec::new();
    if !matches!(
        problem.backend_policy.requested_backend,
        fullmag_ir::BackendTarget::Fem | fullmag_ir::BackendTarget::Auto
    ) {
        failed.push("backend_not_fem_or_auto");
    }
    if problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double {
        failed.push("precision_not_double");
    }
    if !matches!(device, "cpu" | "gpu" | "auto") {
        failed.push("device_not_cpu_gpu_or_auto");
    }
    if fem_order != Some(1) {
        failed.push("fem_order_not_p1");
    }
    let body_count = certificate.magnetic_regions.len();
    let nm_tier2_count = certificate
        .magnetic_regions
        .iter()
        .filter(|region| is_tier2_nonmagnetic_v3_region(problem, certificate, &region.object_id))
        .count();
    let magnetic_body_count = body_count.saturating_sub(nm_tier2_count);
    if magnetic_body_count == 0 {
        failed.push("v3_requires_at_least_one_magnetic_region");
    }
    if problem.magnets.len() != magnetic_body_count {
        failed.push("magnet_count_differs_from_v3_certificate");
    }
    let mag_region_count = problem
        .regions
        .iter()
        .filter(|r| problem.magnets.iter().any(|m| m.region == r.name))
        .count();
    let nonmag_regions_match = problem
        .regions
        .iter()
        .filter(|r| !problem.magnets.iter().any(|m| m.region == r.name))
        .all(|r| {
            let is_spacer = certificate.spacer_regions.iter().any(|s| {
                s.spacer_id == r.name
                    || s.spacer_id == r.geometry
                    || problem
                        .physics_graph
                        .as_ref()
                        .and_then(|g| g.get("objects"))
                        .and_then(|v| v.as_array())
                        .is_some_and(|objs| {
                            objs.iter().any(|obj| {
                                obj.get("geometry_id").and_then(|v| v.as_str())
                                    == Some(r.geometry.as_str())
                                    && obj.get("object_id").and_then(|v| v.as_str())
                                        == Some(s.spacer_id.as_str())
                            })
                        })
            });
            let is_tier2_nm = is_tier2_nonmagnetic_v3_region(problem, certificate, &r.geometry)
                || is_tier2_nonmagnetic_v3_region(problem, certificate, &r.name)
                || problem.physics_objects.iter().any(|obj| {
                    obj.geometry_id == r.geometry
                        && is_tier2_nonmagnetic_v3_region(problem, certificate, &obj.object_id)
                });
            is_spacer || is_tier2_nm
        });
    if mag_region_count != magnetic_body_count || !nonmag_regions_match {
        failed.push("region_count_differs_from_v3_certificate");
    }
    for region in &certificate.magnetic_regions {
        let field = certificate
            .body_material_fields
            .iter()
            .find(|field| field.object_id == region.object_id);
        let matches = if is_tier2_nonmagnetic_v3_region(problem, certificate, &region.object_id) {
            field.is_some_and(mixed_v3_tier2_nonmagnetic_field_is_valid)
        } else {
            field.is_some_and(|field| {
                mixed_v3_body_material_matches_problem(problem, region, field)
            })
        };
        if !matches {
            failed.push("v3_body_material_field_differs_from_problem");
            break;
        }
    }
    for coupling in &problem.couplings {
        if !coupling.enabled {
            continue;
        }
        if coupling.kind != fullmag_ir::CouplingKindIR::InterlayerExchange {
            failed.push("v3_unsupported_coupling_kind");
            break;
        }
        if let (
            fullmag_ir::CouplingEndpointIR::Surface { object: src, .. },
            fullmag_ir::CouplingEndpointIR::Surface { object: dst, .. },
        ) = (&coupling.source, &coupling.target)
        {
            if certificate
                .body_pair_contact(src, dst)
                .is_some_and(|pair| pair.contact_state == "touching_conformal")
            {
                failed.push("v3_interlayer_exchange_forbids_touching_conformal");
                break;
            }
        }
    }
    if problem.exchange_bias_interfaces.iter().any(|eb| {
        eb.enabled && eb.af_model != fullmag_ir::ExchangeBiasAfModelIR::StaticUnidirectional
    }) {
        failed.push("v3_exchange_bias_af_model_unqualified");
    }
    if !problem.elastic_materials.is_empty()
        || !problem.elastic_bodies.is_empty()
        || !problem.magnetostriction_laws.is_empty()
        || !problem.mechanical_bcs.is_empty()
        || !problem.mechanical_loads.is_empty()
        || problem.pbc.is_some()
    {
        failed.push("unsupported_extended_module");
    }
    if !supports_study {
        failed.push("v3_unsupported_study");
    }
    if exchange_count > 1 {
        failed.push("exchange_term_count_gt_one");
    }
    if demag_count > 1 {
        failed.push("demag_term_count_gt_one");
    }
    if unsupported_energy {
        failed.push("unsupported_energy_term");
    }
    if !certificate.fallbacks_triggered.is_empty() {
        failed.push("mesh_fallback_triggered");
    }
    failed
}

fn validate_mixed_p1_v3_execution_scope(
    problem: &ProblemIR,
    certificate: &fullmag_ir::MixedLayerTopologyCertificateV3IR,
) -> Result<(), String> {
    let failed = mixed_p1_v3_scope_failed_predicates(problem, certificate);
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "fem_mixed_p1_v3_scope_rejected: failed_predicates=[{}]; required=fem_or_auto+cpu_gpu_or_auto+double+P1+matching_v3_regions_and_materials+m2_1_interfaces_and_studies+no_fallback; fallback=none",
        failed.join(",")
    ))
}

pub(crate) fn reject_unsupported_mixed_topology(
    problem: &ProblemIR,
    mesh: &MeshIR,
    build_report: Option<&fullmag_ir::FemSharedDomainBuildReportIR>,
) -> Result<(), String> {
    let request = problem.backend_policy.discretization_hints.as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .and_then(|fem| fem.geometry_order);
    use fullmag_ir::FemGeometryOrderIR::{Linear, Quadratic};
    if matches!((request, mesh.quadratic_geometry.is_some()),
                (Some(Quadratic), false) | (Some(Linear), true)) {
        return Err("fem_geometry_order_mismatch: requested and supplied geometry disagree. Rebuild the mesh.".into());
    }
    if mesh.quadratic_geometry.is_some() {
        mesh.validate_quadratic_geometry()?;
    }
    if mesh.quadratic_geometry.is_some() || problem.requests_lagrange_consistent() {
        let scope = if authored_runtime_device(problem) != "cpu" || effective_runtime_device(problem) != "cpu" {
            Err("requires explicit FEM CPU execution without a device override to GPU".into())
        } else {
            crate::fem::p2::validate_mapped_request(problem, mesh)
        };
        scope.map_err(|reason| {
            let code = if problem.requests_lagrange_consistent() {
                "fem_lagrange_consistent_unsupported"
            } else {
                "fem_quadratic_geometry_operator_unsupported"
            };
            format!("{code}: {reason}. fallback=none")
        })?;
    }
    let Some((cell_families, facet_families)) = mixed_topology_families(mesh) else {
        return Ok(());
    };
    // Multi-domain magnetoelastic FEM plans explicitly support Prism6/Hex8 (MITC6/ANS + EAS-1)
    // and mixed mechanical/air topologies governed by the mechanics planner contract.
    if crate::mechanics::problem_has_v2_mechanics(problem)
        && cell_families
            .iter()
            .all(|family| matches!(*family, "tet4" | "prism6" | "hex8" | "pyramid5"))
    {
        return Ok(());
    }
    let topology = format!(
        "cells=[{}],facets=[{}]",
        cell_families.join(","),
        facet_families.join(",")
    );
    let qualified_mixed_p1 = cell_families == ["prism6", "pyramid5", "tet4"]
        && facet_families
            .iter()
            .all(|family| matches!(*family, "tri3" | "quad4"))
        && facet_families.contains(&"quad4");
    let qualified_pure_prism_p2 = cell_families == ["prism6"]
        && facet_families
            .iter()
            .all(|family| matches!(*family, "tri3" | "quad4"))
        && facet_families.contains(&"quad4");
    if !qualified_mixed_p1 && !qualified_pure_prism_p2 {
        return Err(format!(
            "fem_typed_topology_unsupported_before_backend: actual_topology={topology}; \
             supported_topology=tet4/tri3; fallback=none"
        ));
    }
    if qualified_pure_prism_p2 {
        let Some(report) = build_report else {
            return Err(format!(
                "fem_pure_prism_p2_certificate_required: actual_topology={topology}; \
                 required_capabilities=[mesh.topology.pure_prism_p2,mesh.swept.prism,\
                 mesh.transition.pure_prism,mesh.exact_layer_count]; fallback=none"
            ));
        };
        let cert_count = usize::from(report.mixed_layer_topology_certificate.is_some())
            + usize::from(report.mixed_layer_topology_certificate_v2.is_some())
            + usize::from(report.mixed_layer_topology_certificate_v3.is_some())
            + usize::from(report.pure_prism_topology_certificate.is_some());
        if cert_count > 1 {
            return Err(
                "fem_pure_prism_p2_certificate_rejected: pure_prism certificate cannot be combined with v1, v2, or v3 mixed certificates; fallback=none"
                    .to_string(),
            );
        }
        validate_mixed_p1_build_report(report, "source")?;
        if let Some(certificate) = report.mixed_layer_topology_certificate_v3.as_ref() {
            if certificate.strategy != fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY {
                return Err(format!(
                    "fem_mixed_p1_v3_certificate_rejected: pure prism6 mesh requires strategy='{}', got '{}'; fallback=none",
                    fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY,
                    certificate.strategy
                ));
            }
            fullmag_ir::validate_mixed_layer_topology_certificate_v3_against_mesh(mesh, certificate)
                .map_err(|reasons| {
                    format!(
                        "fem_mixed_p1_v3_certificate_rejected: {}; fallback=none",
                        reasons.join("; ")
                    )
                })?;
            return validate_mixed_p1_v3_execution_scope(problem, certificate);
        }
        let Some(certificate) = report.pure_prism_topology_certificate.as_ref() else {
            return Err(format!(
                "fem_pure_prism_p2_certificate_required: actual_topology={topology}; \
                 accepted pure prism topology certificate is missing; fallback=none"
            ));
        };
        fullmag_ir::validate_pure_prism_topology_certificate_against_mesh(mesh, certificate)
            .map_err(|reasons| {
                format!(
                    "fem_pure_prism_p2_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                )
            })?;
        return validate_pure_prism_p2_execution_scope(problem, certificate);
    }
    let Some(report) = build_report else {
        return Err(format!(
            "fem_mixed_p1_certificate_required: actual_topology={topology}; \
             required_capabilities=[mesh.topology.mixed_p1,mesh.swept.prism,\
             mesh.transition.pyramid_tet,mesh.exact_layer_count]; fallback=none; \
             select topology='free_tetrahedral' explicitly to use the qualified tetrahedral lane"
        ));
    };
    if report.pure_prism_topology_certificate.is_some() {
        return Err(
            "fem_mixed_p1_certificate_rejected: pure_prism certificate cannot be attached to a mixed prism/pyramid/tet mesh; fallback=none"
                .to_string(),
        );
    }
    let mixed_cert_count = usize::from(report.mixed_layer_topology_certificate.is_some())
        + usize::from(report.mixed_layer_topology_certificate_v2.is_some())
        + usize::from(report.mixed_layer_topology_certificate_v3.is_some());
    if mixed_cert_count > 1 {
        let message = if report.mixed_layer_topology_certificate.is_some()
            && report.mixed_layer_topology_certificate_v2.is_some()
            && report.mixed_layer_topology_certificate_v3.is_none()
        {
            "fem_mixed_p1_certificate_rejected: v1 and v2 certificates cannot be present together; fallback=none"
        } else {
            "fem_mixed_p1_certificate_rejected: v1, v2, and v3 certificates cannot be present together; fallback=none"
        };
        return Err(message.to_string());
    }
    validate_mixed_p1_build_report(report, "source")?;
    if let Some(certificate) = report.mixed_layer_topology_certificate_v3.as_ref() {
        fullmag_ir::validate_mixed_layer_topology_certificate_v3_against_mesh(mesh, certificate)
            .map_err(|reasons| {
                format!(
                    "fem_mixed_p1_v3_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                )
            })?;
        return validate_mixed_p1_v3_execution_scope(problem, certificate);
    }
    if let Some(certificate) = report.mixed_layer_topology_certificate_v2.as_ref() {
        fullmag_ir::validate_mixed_layer_topology_certificate_v2_against_mesh(mesh, certificate)
            .map_err(|reasons| {
                format!(
                    "fem_mixed_p1_v2_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                )
            })?;
        return validate_mixed_p1_v2_execution_scope(problem, certificate);
    }
    let Some(certificate) = report.mixed_layer_topology_certificate.as_ref() else {
        return Err(format!(
            "fem_mixed_p1_certificate_required: actual_topology={topology}; \
             accepted topology certificate is missing; fallback=none"
        ));
    };
    fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(mesh, certificate).map_err(
        |reasons| {
            format!(
                "fem_mixed_p1_certificate_rejected: {}; fallback=none",
                reasons.join("; ")
            )
        },
    )?;
    validate_mixed_p1_execution_scope(problem, certificate)
}

pub(crate) fn reject_auto_backend_mixed_fem_topology(problem: &ProblemIR) -> Result<(), String> {
    let Some(assets) = problem.geometry_assets.as_ref() else {
        return Ok(());
    };

    if let Some(asset) = assets.fem_domain_mesh_asset.as_ref() {
        let mesh = load_fem_domain_mesh_asset(asset)?;
        reject_unsupported_mixed_topology(problem, &mesh, asset.build_report.as_ref())?;
    }

    for asset in &assets.fem_mesh_assets {
        let mesh = match (&asset.mesh, &asset.mesh_source) {
            (Some(mesh), _) => mesh.clone(),
            (None, Some(source)) => load_mesh_from_source(source)?,
            (None, None) => continue,
        };
        reject_unsupported_mixed_topology(problem, &mesh, None)?;
    }

    Ok(())
}

pub(crate) fn resolve_fem_domain_mesh_asset(
    problem: &ProblemIR,
    solver_supports_conformal: bool,
) -> Result<Option<ResolvedFemDomainMeshAsset>, String> {
    resolve_fem_domain_mesh_asset_for_study(problem, solver_supports_conformal, None)
}

pub(crate) fn resolve_fem_domain_mesh_asset_for_study(
    problem: &ProblemIR,
    solver_supports_conformal: bool,
    response_source: Option<&ProblemIR>,
) -> Result<Option<ResolvedFemDomainMeshAsset>, String> {
    let Some(asset) = problem
        .geometry_assets
        .as_ref()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
    else {
        return Ok(None);
    };
    let mesh = load_fem_domain_mesh_asset(asset)?;
    validate_domain_object_region_identity(&mesh, problem, asset)?;
    // A modal planning proxy does not authorize a standalone eigensolve.
    let scope = response_source.filter(|rf| mesh.quadratic_geometry.is_some() || rf.requests_lagrange_consistent())
        .unwrap_or(problem);
    reject_unsupported_mixed_topology(scope, &mesh, asset.build_report.as_ref())?;
    let source_certificate = asset
        .build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate.as_ref());
    let source_certificate_v2 = asset
        .build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v2.as_ref());
    let source_certificate_v3 = asset
        .build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref());
    let source_pure_prism_certificate = asset
        .build_report
        .as_ref()
        .and_then(|report| report.pure_prism_topology_certificate.as_ref());
    let certificate_count = usize::from(source_certificate.is_some())
        + usize::from(source_certificate_v2.is_some())
        + usize::from(source_certificate_v3.is_some())
        + usize::from(source_pure_prism_certificate.is_some());
    if certificate_count > 1 {
        let message = if source_certificate.is_some()
            && source_certificate_v2.is_some()
            && source_certificate_v3.is_none()
            && source_pure_prism_certificate.is_none()
        {
            "fem_mixed_p1_certificate_rejected: v1 and v2 certificates cannot be present together; fallback=none"
        } else {
            "fem_mixed_p1_certificate_rejected: v1, v2, v3, and pure_prism certificates cannot be present together; fallback=none"
        };
        return Err(message.to_string());
    }
    let certified_conformal_pairs = source_certificate_v3
        .map(|cert| {
            let marker_by_object: BTreeMap<&str, u32> = cert
                .magnetic_regions
                .iter()
                .map(|region| (region.object_id.as_str(), region.body_marker))
                .collect();
            cert.body_separation_pairs
                .iter()
                .filter(|pair| pair.contact_state == "touching_conformal")
                .filter_map(|pair| {
                    let a = *marker_by_object.get(pair.body_a.as_str())?;
                    let b = *marker_by_object.get(pair.body_b.as_str())?;
                    Some((a.min(b), a.max(b)))
                })
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let region_entries = shared_domain_region_entries_for_problem(&mesh, problem, asset)?;
    let analysis = analyze_shared_domain_mesh_with_entries(&mesh, region_entries)?;
    reject_distinct_magnetic_object_face_contacts(&mesh, problem, &analysis, &certified_conformal_pairs)?;
    validate_packing_constraints(
        &analysis,
        &mesh.mesh_name,
        solver_supports_conformal || !certified_conformal_pairs.is_empty(),
    )?;
    let keep_bonded_interfaces = crate::mechanics::problem_has_v2_mechanics(problem);
    let source_mesh = &mesh;
    let (mesh, object_segments, mesh_parts, node_map_by_marker) =
        pack_mesh_by_analysis_with_options(
            &mesh,
            &analysis,
            !certified_conformal_pairs.is_empty(),
            keep_bonded_interfaces,
        )?;
    let mut build_report = asset.build_report.clone();
    if let Some(stats) = build_report.as_mut().and_then(|report| report.mesh_statistics.as_mut()) {
        rebind_ranked_cells(stats, source_mesh, &mesh)?;
    }
    if source_certificate.is_some() {
        let report = build_report.as_mut().ok_or_else(|| {
            "fem_mixed_p1_certificate_required: shared-domain build report is missing; fallback=none"
                .to_string()
        })?;
        let certificate = report
            .mixed_layer_topology_certificate
            .as_mut()
            .ok_or_else(|| {
                "fem_mixed_p1_certificate_required: accepted topology certificate is missing; fallback=none"
                    .to_string()
            })?;
        let fingerprint = mesh
            .mixed_topology_fingerprint_for_version(&certificate.topology_fingerprint_version)
            .map_err(|error| {
                format!("fem_mixed_p1_packed_certificate_rejected: {error}; fallback=none")
            })?;
        certificate.topology_fingerprint = fingerprint.clone();
        fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(&mesh, certificate)
            .map_err(|reasons| {
                format!(
                    "fem_mixed_p1_packed_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                )
            })?;
        validate_mixed_p1_build_report(report, "packed")?;
        let requested_device = match effective_runtime_device(problem) {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            accepted_certificate_fingerprint: fingerprint,
            requested_device,
            precision: fullmag_ir::ExecutionPrecision::Double,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
    }
    if source_certificate_v2.is_some() {
        let report = build_report.as_mut().ok_or_else(|| {
            "fem_mixed_p1_v2_certificate_required: shared-domain build report is missing; fallback=none"
                .to_string()
        })?;
        let certificate = report
            .mixed_layer_topology_certificate_v2
            .as_mut()
            .ok_or_else(|| {
                "fem_mixed_p1_v2_certificate_required: accepted topology certificate is missing; fallback=none"
                    .to_string()
            })?;
        let fingerprint = rebind_mixed_v2_certificate_after_packing(&mesh, certificate)
            .map_err(|error| {
                format!(
                    "fem_mixed_p1_v2_packed_certificate_rejected: {error}; fallback=none"
                )
            })?;
        fullmag_ir::validate_mixed_layer_topology_certificate_v2_against_mesh(&mesh, certificate)
            .map_err(|reasons| {
            format!(
                "fem_mixed_p1_v2_packed_certificate_rejected: {}; fallback=none",
                reasons.join("; ")
            )
        })?;
        validate_mixed_p1_build_report(report, "packed")?;
        let requested_device = match effective_runtime_device(problem) {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            accepted_certificate_fingerprint: fingerprint,
            requested_device,
            precision: fullmag_ir::ExecutionPrecision::Double,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
    }
    if source_certificate_v3.is_some() {
        let report = build_report.as_mut().ok_or_else(|| {
            "fem_mixed_p1_v3_certificate_required: shared-domain build report is missing; fallback=none"
                .to_string()
        })?;
        let certificate = report
            .mixed_layer_topology_certificate_v3
            .as_mut()
            .ok_or_else(|| {
                "fem_mixed_p1_v3_certificate_required: accepted topology certificate is missing; fallback=none"
                    .to_string()
            })?;
        let fingerprint =
            rebind_mixed_v3_certificate_after_packing(&mesh, &node_map_by_marker, certificate)
                .map_err(|error| {
                    format!(
                        "fem_mixed_p1_v3_packed_certificate_rejected: {error}; fallback=none"
                    )
                })?;
        fullmag_ir::validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, certificate)
            .map_err(|reasons| {
                format!(
                    "fem_mixed_p1_v3_packed_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                )
            })?;
        validate_mixed_p1_build_report(report, "packed")?;
        let requested_device = match effective_runtime_device(problem) {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::MixedP1,
            accepted_certificate_fingerprint: fingerprint,
            requested_device,
            precision: fullmag_ir::ExecutionPrecision::Double,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
    }
    if source_pure_prism_certificate.is_some() {
        let report = build_report.as_mut().ok_or_else(|| {
            "fem_pure_prism_p2_certificate_required: shared-domain build report is missing; fallback=none"
                .to_string()
        })?;
        let certificate = report
            .pure_prism_topology_certificate
            .as_mut()
            .ok_or_else(|| {
                "fem_pure_prism_p2_certificate_required: accepted pure prism topology certificate is missing; fallback=none"
                    .to_string()
            })?;
        let fingerprint = mesh
            .mixed_topology_fingerprint_v3()
            .map_err(|error| {
                format!("fem_pure_prism_p2_packed_certificate_rejected: {error}; fallback=none")
            })?;
        certificate.topology_fingerprint_version = "v3".to_string();
        certificate.topology_fingerprint = fingerprint.clone();
        fullmag_ir::validate_pure_prism_topology_certificate_against_mesh(&mesh, certificate)
            .map_err(|reasons| {
                format!(
                    "fem_pure_prism_p2_packed_certificate_rejected: {}; fallback=none",
                    reasons.join("; ")
                )
            })?;
        validate_mixed_p1_build_report(report, "packed")?;
        let requested_device = match effective_runtime_device(problem) {
            "cpu" => fullmag_ir::ExecutionDevice::Cpu,
            "gpu" | "cuda" => fullmag_ir::ExecutionDevice::Gpu,
            _ => fullmag_ir::ExecutionDevice::Auto,
        };
        report.mixed_topology_provenance = Some(fullmag_ir::FemMixedTopologyProvenanceIR {
            requested_topology: fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2,
            resolved_topology: fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2,
            accepted_certificate_fingerprint: fingerprint,
            requested_device,
            precision: fullmag_ir::ExecutionPrecision::Double,
            capability_status: fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented,
        });
    }
    Ok(Some(ResolvedFemDomainMeshAsset {
        mesh,
        mesh_source: asset.mesh_source.clone(),
        object_segments,
        mesh_parts,
        build_report,
    }))
}

pub(crate) fn bounds_from_points<'a, I>(points: I) -> Option<([f64; 3], [f64; 3])>
where
    I: IntoIterator<Item = &'a [f64; 3]>,
{
    let mut iter = points.into_iter();
    let first = iter.next()?;
    let mut mins = *first;
    let mut maxs = *first;
    for point in iter {
        for axis in 0..3 {
            mins[axis] = mins[axis].min(point[axis]);
            maxs[axis] = maxs[axis].max(point[axis]);
        }
    }
    Some((mins, maxs))
}

pub(crate) fn mesh_bounds(mesh: &MeshIR) -> Option<([f64; 3], [f64; 3])> {
    bounds_from_points(mesh.nodes.iter())
}

pub(crate) fn magnetic_bounds(mesh: &MeshIR) -> Option<([f64; 3], [f64; 3])> {
    if mesh.nodes.is_empty() {
        return None;
    }
    if mesh.cells.is_empty() {
        return mesh_bounds(mesh);
    }

    let use_markers = mesh.element_markers.len() == mesh.cell_count();
    let mut used_nodes = vec![false; mesh.nodes.len()];
    let mut has_magnetic_elements = false;

    for cell in mesh.cells.iter() {
        let is_magnetic = if use_markers {
            mesh.element_markers[cell.ordinal] != 0
        } else {
            true
        };
        if !is_magnetic {
            continue;
        }
        has_magnetic_elements = true;
        for &node_index in cell.nodes {
            if let Some(slot) = used_nodes.get_mut(node_index as usize) {
                *slot = true;
            }
        }
    }

    if !has_magnetic_elements {
        return None;
    }

    bounds_from_points(mesh.nodes.iter().enumerate().filter_map(|(index, point)| {
        used_nodes
            .get(index)
            .copied()
            .unwrap_or(false)
            .then_some(point)
    }))
}

fn extent_from_bounds(bounds: ([f64; 3], [f64; 3])) -> [f64; 3] {
    let (mins, maxs) = bounds;
    [
        (maxs[0] - mins[0]).max(0.0),
        (maxs[1] - mins[1]).max(0.0),
        (maxs[2] - mins[2]).max(0.0),
    ]
}

fn certified_airbox_boundary_marker(
    problem: &ProblemIR,
    mesh: &MeshIR,
) -> Result<(u32, &'static str), String> {
    if mixed_topology_families(mesh).is_some() {
        let report = problem
            .geometry_assets
            .as_ref()
            .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
            .and_then(|asset| asset.build_report.as_ref())
            .ok_or_else(|| {
                "fem_mixed_p1_certificate_required: outer airbox marker is not certified; fallback=none"
                    .to_string()
            })?;
        let (outer_boundary_marker, source) = match (
            report.mixed_layer_topology_certificate.as_ref(),
            report.mixed_layer_topology_certificate_v2.as_ref(),
            report.mixed_layer_topology_certificate_v3.as_ref(),
            report.pure_prism_topology_certificate.as_ref(),
        ) {
            (Some(_), Some(_), None, None) => {
                return Err(
                    "fem_mixed_p1_certificate_required: V1 and V2 certificates cannot be carried together; fallback=none"
                        .to_string(),
                )
            }
            (Some(certificate), None, None, None) => {
                (certificate.outer_boundary_marker, "mixed_topology_certificate")
            }
            (None, Some(certificate), None, None) => (
                certificate.outer_boundary_marker,
                "mixed_topology_certificate_v2",
            ),
            (None, None, Some(certificate), None) => {
                if !certificate.has_airbox() {
                    return Err(
                        "fem_mixed_p1_certificate_required: body-only v3 mesh has no airbox outer boundary; fallback=none"
                            .to_string(),
                    );
                }
                (
                    certificate.outer_boundary_marker,
                    "mixed_topology_certificate_v3",
                )
            }
            (None, None, None, Some(certificate)) => (
                certificate.outer_boundary_marker,
                "pure_prism_topology_certificate",
            ),
            (None, None, None, None) => {
                return Err(
                    "fem_mixed_p1_certificate_required: outer airbox marker is not certified; fallback=none"
                        .to_string(),
                )
            }
            _ => {
                return Err(
                    "fem_mixed_p1_certificate_required: V1, V2, V3, and pure_prism certificates cannot be carried together; fallback=none"
                        .to_string(),
                )
            }
        };
        return Ok((outer_boundary_marker, source));
    }
    let roles = mesh
        .certify_airbox_boundary_roles()
        .map_err(|errors| errors.join("; "))?;
    let outer = roles
        .iter()
        .find(|entry| entry.role == fullmag_ir::BoundaryRole::GammaOut)
        .ok_or_else(|| {
            format!(
                "FEM airbox mesh '{}' has no certified Gamma_out boundary marker",
                mesh.mesh_name
            )
        })?;
    Ok((outer.marker, "certified_gamma_out"))
}

fn derive_air_box_factor(mesh: &MeshIR, study_universe: Option<&StudyUniverseMetadata>) -> f64 {
    let Some(magnetic) = magnetic_bounds(mesh) else {
        return 0.0;
    };
    let magnetic_extent = extent_from_bounds(magnetic);

    let factor_from_extent = |candidate: [f64; 3]| -> Option<f64> {
        let mut factor: f64 = 0.0;
        let mut saw_axis = false;
        for axis in 0..3 {
            let magnetic_axis = magnetic_extent[axis];
            if magnetic_axis <= 0.0 {
                continue;
            }
            factor = factor.max(candidate[axis] / magnetic_axis);
            saw_axis = true;
        }
        saw_axis.then_some(factor)
    };

    if let Some(universe) = study_universe {
        if universe.mode == "manual" {
            if let Some(size) = universe.size {
                if let Some(factor) = factor_from_extent(size) {
                    return factor.max(0.0);
                }
            }
        }

        if universe.padding.iter().any(|component| *component > 0.0) {
            let padded = [
                magnetic_extent[0] + 2.0 * universe.padding[0],
                magnetic_extent[1] + 2.0 * universe.padding[1],
                magnetic_extent[2] + 2.0 * universe.padding[2],
            ];
            if let Some(factor) = factor_from_extent(padded) {
                return factor.max(0.0);
            }
        }
    }

    let Some(full_mesh_bounds) = mesh_bounds(mesh) else {
        return 0.0;
    };
    factor_from_extent(extent_from_bounds(full_mesh_bounds))
        .unwrap_or(0.0)
        .max(0.0)
}

pub(crate) fn build_air_box_config(
    problem: &ProblemIR,
    mesh: &MeshIR,
    resolved_demag_realization: Option<fullmag_ir::ResolvedFemDemagIR>,
) -> Result<Option<AirBoxConfigIR>, String> {
    if !mesh_has_air_elements(mesh) {
        return Ok(None);
    }

    let bc_kind = match resolved_demag_realization {
        Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet) => "dirichlet",
        Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin) => "robin",
        // Non-airbox models (BEM/FK/FMM) don't need an air-box config.
        Some(r) if !r.requires_airbox() => return Ok(None),
        _ => return Ok(None),
    };

    let policy = problem.air_box_policy.as_ref();

    let study_universe = study_universe_metadata(problem);
    let factor = derive_air_box_factor(mesh, study_universe.as_ref());
    let factor_source = if study_universe.is_some() {
        "study_universe"
    } else {
        "mesh_auto"
    };

    let (certified_marker, _certified_source) = certified_airbox_boundary_marker(problem, mesh)?;
    let explicit_policy_marker = policy.and_then(|p| p.boundary_marker);
    let (boundary_marker, boundary_marker_source): (u32, &'static str) = if let Some(marker) =
        explicit_policy_marker
    {
        if marker != certified_marker {
            return Err(format!(
                "air_box_policy.boundary_marker={} does not match certified Gamma_out marker {} in mesh '{}'",
                marker, certified_marker, mesh.mesh_name
            ));
        }
        (marker, "user_policy")
    } else {
        (certified_marker, "certified_gamma_out")
    };

    let grading = policy
        .and_then(|p| p.grading)
        .unwrap_or(AIRBOX_DEFAULT_GRADING);
    let shape = policy
        .and_then(|p| p.shape.clone())
        .unwrap_or_else(|| AIRBOX_DEFAULT_SHAPE.to_string());

    let robin_beta_mode = if bc_kind == "robin" {
        let mode = policy
            .and_then(|p| p.robin_beta_mode.clone())
            .unwrap_or_else(|| AIRBOX_DEFAULT_ROBIN_BETA_MODE.to_string());
        if !matches!(
            mode.as_str(),
            "legacy" | "dipole" | "user" | "local_dipole"
        ) {
            return Err(format!(
                "air_box_policy.robin_beta_mode='{mode}' is unsupported; expected 'legacy', 'dipole', 'local_dipole', or 'user'"
            ));
        }
        Some(mode)
    } else {
        None
    };
    let robin_beta_factor = if bc_kind == "robin" {
        Some(
            policy
                .and_then(|p| p.robin_beta_factor)
                .unwrap_or(AIRBOX_DEFAULT_ROBIN_BETA_FACTOR),
        )
    } else {
        None
    };

    Ok(Some(AirBoxConfigIR {
        factor,
        grading,
        boundary_marker,
        bc_kind: Some(bc_kind.to_string()),
        robin_beta_mode,
        robin_beta_factor,
        shape: Some(shape),
        factor_source: Some(factor_source.to_string()),
        boundary_marker_source: Some(boundary_marker_source.to_string()),
    }))
}

pub(crate) fn study_universe_planner_note(
    problem: &ProblemIR,
    mesh: &MeshIR,
    _resolved_demag_realization: Option<fullmag_ir::ResolvedFemDemagIR>,
    air_box_config: Option<&AirBoxConfigIR>,
) -> Option<String> {
    let study_universe = study_universe_metadata(problem)?;
    if let Some(config) = air_box_config {
        let certificate = mesh
            .airbox_boundary_certificate_sha256()
            .map(|digest| format!(", boundary_role_certificate={digest}"))
            .unwrap_or_else(|_| ", boundary_role_certificate=unavailable".to_string());
        let airbox_hmax_note = study_universe
            .airbox_hmax
            .map(|value| format!(", airbox_hmax={value:.3e}"))
            .unwrap_or_default();
        return Some(format!(
            "study_universe lowered to FEM air-box configuration (mode={}, center=[{:.3e}, {:.3e}, {:.3e}], factor={:.3}, boundary_marker={}{}{})",
            study_universe.mode,
            study_universe.center[0],
            study_universe.center[1],
            study_universe.center[2],
            config.factor,
            config.boundary_marker,
            certificate,
            airbox_hmax_note,
        ));
    }

    if problem.magnets.len() > 1 {
        return Some(
            "study_universe metadata present, but this planner-only FEM path still requires a materialized shared-domain mesh asset to carry the air-box into the solver; interactive/runtime materialization normally attaches that conformal domain mesh before execution"
                .to_string(),
        );
    }

    Some(
        "study_universe metadata present, but the selected FEM mesh has no air elements; solver domain remains magnetic until a shared-domain air-box mesh asset is materialized or attached"
            .to_string(),
    )
}

pub(crate) fn load_mesh_from_source(source: &str) -> Result<MeshIR, String> {
    let path = Path::new(source);
    let suffix = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    match suffix.as_str() {
        "json" => {
            let payload = fs::read_to_string(path)
                .map_err(|err| format!("failed to read FEM mesh_source '{}': {}", source, err))?;
            let mesh: MeshIR = serde_json::from_str(&payload)
                .map_err(|err| format!("failed to parse FEM mesh_source '{}': {}", source, err))?;
            validate_mesh_for_execution(&mesh).map_err(|errors| {
                format!("mesh_source '{}' is invalid: {}", source, errors.join("; "))
            })?;
            Ok(mesh)
        }
        other => Err(format!(
            "unsupported FEM mesh_source format '{}'; current lazy FEM planner supports only .json mesh assets",
            if other.is_empty() { "<none>" } else { other }
        )),
    }
}

pub(crate) fn compatible_fem_material(
    a: &fullmag_ir::MaterialIR,
    b: &fullmag_ir::MaterialIR,
) -> bool {
    let b_has_active_cubic_anisotropy = [
        b.cubic_anisotropy_kc1,
        b.cubic_anisotropy_kc2,
        b.cubic_anisotropy_kc3,
    ]
    .into_iter()
    .flatten()
    .any(|value| value.abs() > 1e-30)
        || [&b.kc1_field, &b.kc2_field, &b.kc3_field]
            .into_iter()
            .flatten()
            .any(|values| values.iter().any(|value| value.abs() > 1e-30));
    // The selected material supplies the plan-wide cubic frame. Any active
    // candidate must either use that frame or trigger template promotion;
    // the FEM ABI cannot carry a separate frame for each object.
    let cubic_axes_compatible = !b_has_active_cubic_anisotropy
        || (a.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0])
            == b.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0])
            && a.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0])
                == b.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]));
    a.saturation_magnetisation == b.saturation_magnetisation
        && a.exchange_stiffness == b.exchange_stiffness
        && a.damping == b.damping
        && a.uniaxial_anisotropy == b.uniaxial_anisotropy
        && a.anisotropy_axis == b.anisotropy_axis
        && cubic_axes_compatible
}

fn merged_fem_element_markers(mesh: &MeshIR) -> Result<Vec<u32>, String> {
    let has_marker_one = mesh.element_markers.iter().any(|&marker| marker == 1);
    if has_marker_one {
        return Ok(mesh.element_markers.clone());
    }

    let distinct = mesh
        .element_markers
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if distinct.len() <= 1 {
        return Ok(vec![1; mesh.element_markers.len()]);
    }

    Err(format!(
        "mesh '{}' does not mark magnetic elements with marker=1 and uses multiple element markers {:?}; current multi-body FEM merge baseline cannot infer magnetic ownership safely",
        mesh.mesh_name, distinct
    ))
}

pub(crate) fn merge_fem_meshes(
    meshes: &[(String, MeshIR)],
) -> Result<(MeshIR, Vec<FemObjectSegmentIR>), String> {
    if meshes.is_empty() {
        return Err("cannot merge zero FEM meshes".to_string());
    }
    if meshes.len() == 1 {
        let mesh = meshes[0].1.clone();
        let segment = FemObjectSegmentIR {
            object_id: meshes[0].0.clone(),
            geometry_id: Some(meshes[0].0.clone()),
            node_start: 0,
            node_count: mesh.nodes.len() as u32,
            element_start: 0,
            element_count: mesh.cell_count() as u32,
            boundary_face_start: 0,
            boundary_face_count: mesh.facet_count() as u32,
        };
        return Ok((mesh, vec![segment]));
    }

    let merged_name = meshes
        .iter()
        .map(|(magnet_name, _)| magnet_name.as_str())
        .collect::<Vec<_>>()
        .join("__");

    let mut nodes = Vec::new();
    let mut cell_types = Vec::new();
    let mut cell_global_ordinals = Vec::new();
    let has_mesh_parts = meshes
        .first()
        .is_some_and(|(_, mesh)| !mesh.cells.mesh_parts.is_empty());
    if meshes
        .iter()
        .any(|(_, mesh)| !mesh.cells.mesh_parts.is_empty() != has_mesh_parts)
    {
        return Err(
            "cannot merge FEM meshes with mixed legacy-empty and classified mesh_parts".to_string(),
        );
    }
    let mut cell_mesh_parts = Vec::new();
    let mut cell_offsets = vec![0u32];
    let mut cell_nodes = Vec::new();
    let mut element_markers = Vec::new();
    let mut facet_types = Vec::new();
    let mut facet_global_ordinals = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut object_segments = Vec::with_capacity(meshes.len());

    let mut node_offset = 0u32;
    for (object_id, mesh) in meshes {
        let node_start = node_offset;
        let element_start = cell_types.len() as u32;
        let boundary_face_start = facet_types.len() as u32;
        let remapped_markers = merged_fem_element_markers(mesh)?;
        nodes.extend(mesh.nodes.iter().copied());
        for cell in mesh.cells.iter() {
            cell_types.push(cell.cell_type);
            cell_global_ordinals.push(cell_types.len() as u64 - 1);
            cell_nodes.extend(cell.nodes.iter().map(|node| node + node_offset));
            cell_offsets.push(cell_nodes.len() as u32);
            if let Some(mesh_part) = mesh.cells.mesh_parts.get(cell.ordinal) {
                cell_mesh_parts.push(*mesh_part);
            }
        }
        element_markers.extend(remapped_markers);
        for facet in mesh.facets.iter() {
            facet_types.push(facet.facet_type);
            facet_global_ordinals.push(facet_types.len() as u64 - 1);
            facet_roles.push(facet.role);
            facet_nodes.extend(facet.nodes.iter().map(|node| node + node_offset));
            facet_offsets.push(facet_nodes.len() as u32);
        }
        boundary_markers.extend(mesh.boundary_markers.iter().copied());
        object_segments.push(FemObjectSegmentIR {
            object_id: object_id.clone(),
            geometry_id: Some(object_id.clone()),
            node_start,
            node_count: mesh.nodes.len() as u32,
            element_start,
            element_count: mesh.cell_count() as u32,
            boundary_face_start,
            boundary_face_count: mesh.facet_count() as u32,
        });
        node_offset += mesh.nodes.len() as u32;
    }

    // Carry forward per-domain quality from each sub-mesh.  The element
    // markers of individual meshes are remapped to 1 by merged_fem_element_markers,
    // so we re-key per_domain_quality entries under marker=1.  When multiple
    // sub-meshes each have a marker=1 quality entry we keep only the first one
    // (a best-effort heuristic — the downstream consumer can recompute if needed).
    let mut merged_quality: HashMap<u32, MeshQualityIR> = HashMap::new();
    for (_object_id, mesh) in meshes {
        for (marker, quality) in &mesh.per_domain_quality {
            // After merge, all non-zero markers are normalised to 1.
            let target_key = if *marker == AIR_REGION_MARKER { 0 } else { 1 };
            merged_quality
                .entry(target_key)
                .or_insert_with(|| quality.clone());
        }
    }

    let merged = MeshIR {
        quadratic_geometry: MeshIR::concatenated_quadratic_geometry(
            meshes.iter().map(|(_, mesh)| mesh),
        )?,
        mesh_name: format!("multibody_{merged_name}"),
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: cell_global_ordinals,
            mesh_parts: cell_mesh_parts,
        },
        element_markers,
        facets: FemFacetConnectivityIR {
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
            global_ordinals: facet_global_ordinals,
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: merged_quality,
    };
    validate_mesh_for_execution(&merged).map_err(|errors| {
        format!(
            "merged multi-body FEM mesh is invalid: {}",
            errors.join("; ")
        )
    })?;
    Ok((merged, object_segments))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{TextureMappingIR, TextureTransform3DIR};

    #[test]
    fn preset_texture_sampling_log_key_tracks_mesh_and_texture_identity() {
        let mapping = TextureMappingIR::default();
        let transform = TextureTransform3DIR::default();
        let mut params = BTreeMap::new();
        params.insert("radius".to_string(), serde_json::json!(3.0e-7));

        let key = preset_texture_sample_log_key(
            "arch_waveguide",
            "study_domain",
            9500,
            "neel_skyrmion",
            &params,
            &mapping,
            &transform,
        );
        assert_eq!(
            key,
            preset_texture_sample_log_key(
                "arch_waveguide",
                "study_domain",
                9500,
                "neel_skyrmion",
                &params,
                &mapping,
                &transform,
            )
        );
        assert_ne!(
            key,
            preset_texture_sample_log_key(
                "arch_waveguide",
                "study_domain",
                9501,
                "neel_skyrmion",
                &params,
                &mapping,
                &transform,
            )
        );

        let once_key = format!("preset-texture-log-dedup-test-{}", std::process::id());
        assert!(should_log_preset_texture_sample_once(once_key.clone()));
        assert!(!should_log_preset_texture_sample_once(once_key));
    }

    #[test]
    fn domain_object_region_identity_rejects_stale_marker_map() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.object_regions = vec![fullmag_ir::ObjectRegionIR {
            region_id: "body:core".to_string(),
            owner_object: "body".to_string(),
            name: "core".to_string(),
            shape: fullmag_ir::RegionShapeIR::Box {
                size: [0.5, 0.5, 0.5],
                center: [0.0, 0.0, 0.0],
            },
            frame: fullmag_ir::RegionFrameIR::Object,
            enabled: true,
            priority: 0,
            mesh_policy: None,
            material_overrides: Vec::new(),
            texture_override: None,
            realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
            material_transition: None,
        }];
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "current".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![2],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: Default::default(),
        };
        let mut asset = FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh.clone()),
            region_markers: Vec::new(),
            object_region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "body:core".to_string(),
                marker: 7,
            }],
            build_report: None,
        };
        let error = validate_domain_object_region_identity(&mesh, &problem, &asset)
            .expect_err("marker from the previous topology must be rejected");
        assert!(error.contains("absent from the current mesh topology"));

        asset.object_region_markers[0].marker = 2;
        assert!(validate_domain_object_region_identity(&mesh, &problem, &asset).is_ok());
    }

    #[test]
    fn mixed_v2_material_binding_rejects_five_percent_aex_drift() {
        let problem = ProblemIR::bootstrap_example();
        let region = fullmag_ir::MagneticRegionV2IR {
            object_id: "strip".to_string(),
            body_marker: 1,
            material_marker: 1,
            cell_family_counts: BTreeMap::new(),
            exact_sweep: None,
        };
        let mut values = BTreeMap::from([
            ("Ms".to_string(), serde_json::json!(800e3)),
            ("Aex".to_string(), serde_json::json!(13e-12)),
            ("alpha".to_string(), serde_json::json!(0.02)),
            ("Ku1".to_string(), serde_json::json!(0.0)),
            (
                "anisotropy_axis".to_string(),
                serde_json::json!([0.0, 0.0, 1.0]),
            ),
        ]);
        let mut field = fullmag_ir::BodyMaterialFieldV2IR {
            object_id: "strip".to_string(),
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
            node_order_digest: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .to_string(),
            field_digest: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .to_string(),
            values: std::mem::take(&mut values),
        };
        assert!(mixed_v2_body_material_matches_problem(&problem, &region, &field));

        field
            .values
            .insert("Aex".to_string(), serde_json::json!(13.65e-12));
        assert!(!mixed_v2_body_material_matches_problem(
            &problem, &region, &field
        ));
    }
}

#[cfg(test)]
mod texture_object_space_tests {
    use super::*;
    use fullmag_ir::{
        GeometryEntryIR, TextureMappingIR, TextureProjectionMode, TextureTransform3DIR,
    };

    #[test]
    fn translated_fem_samples_are_mapped_back_to_object_space() {
        let world = vec![[10.0, -4.0, 2.0], [11.0, -2.0, 5.0]];
        let object = object_space_sample_points(&world, [10.0, -4.0, 2.0]).unwrap();
        assert_eq!(object, vec![[0.0, 0.0, 0.0], [1.0, 2.0, 3.0]]);
    }

    #[test]
    fn fem_preset_uses_object_coordinates_after_owner_translation() {
        let world = vec![[11.0, 0.0, 0.0]];
        let object = object_space_sample_points(&world, [10.0, 0.0, 0.0]).unwrap();
        let initial = InitialMagnetizationIR::PresetTexture {
            preset_kind: "neel_skyrmion".to_string(),
            preset_version: 2,
            preset_params: BTreeMap::from([
                ("radius".to_string(), serde_json::json!(1.0)),
                ("wall_width".to_string(), serde_json::json!(0.2)),
                ("chirality".to_string(), serde_json::json!(1)),
                ("core_polarity".to_string(), serde_json::json!(-1)),
            ]),
            mapping: TextureMappingIR {
                space: "object".to_string(),
                projection: TextureProjectionMode::ObjectLocal,
                clamp_mode: "none".to_string(),
                tile_period: None,
                background_vector: None,
                axis_extent_mode: None,
                axis_thickness_m: None,
            },
            texture_transform: TextureTransform3DIR::default(),
        };
        let sampled = initial_vectors_for_magnet(
            "translated",
            "mesh",
            Some(&initial),
            1,
            Some(&world),
            Some(&object),
            None,
            None,
        )
        .unwrap();
        assert!(sampled[0][0] > 0.99);
        assert!(sampled[0][1].abs() < 1.0e-12);
    }

    #[test]
    fn asymmetric_target_region_texture_matches_fdm_and_fem_coordinates() {
        let geometry = GeometryEntryIR::Translate {
            name: "asymmetric".to_string(),
            base: Box::new(GeometryEntryIR::Union {
                name: "asymmetric_body".to_string(),
                a: Box::new(GeometryEntryIR::Box {
                    name: "left".to_string(),
                    size: [4.0e-9, 2.0e-9, 2.0e-9],
                }),
                b: Box::new(GeometryEntryIR::Translate {
                    name: "right".to_string(),
                    base: Box::new(GeometryEntryIR::Box {
                        name: "right_body".to_string(),
                        size: [4.0e-9, 2.0e-9, 2.0e-9],
                    }),
                    by: [3.0e-9, 0.0, 0.0],
                }),
            }),
            by: [10.0e-9, 0.0, 0.0],
        };
        let (center, target_bounds_extent) =
            geometry_texture_target_bounds_in_object_space(&geometry).unwrap();
        assert!((center[0] - 1.5e-9).abs() < 1.0e-24);
        assert!(center[1].abs() < 1.0e-24);
        assert!(center[2].abs() < 1.0e-24);
        let fdm_shape = crate::geometry::ir_to_shape(&geometry).unwrap();
        let fdm_center = shape_texture_region_center_in_object_space(
            &fdm_shape,
            geometry_object_translation(&geometry),
        )
        .unwrap();
        assert!((fdm_center[0] - center[0]).abs() < 1.0e-24);
        assert!((fdm_center[1] - center[1]).abs() < 1.0e-24);
        assert!((fdm_center[2] - center[2]).abs() < 1.0e-24);

        let world = vec![[11.5e-9, 0.0, 0.0]];
        let object = object_space_sample_points(&world, [10.0e-9, 0.0, 0.0]).unwrap();
        let mapping = TextureMappingIR {
            space: "region".to_string(),
            projection: TextureProjectionMode::ObjectLocal,
            clamp_mode: "none".to_string(),
            tile_period: None,
            background_vector: None,
            axis_extent_mode: None,
            axis_thickness_m: None,
        };
        let params = BTreeMap::from([
            ("radius".to_string(), serde_json::json!(0.5e-9)),
            ("wall_width".to_string(), serde_json::json!(0.1e-9)),
            ("chirality".to_string(), serde_json::json!(1)),
            ("core_polarity".to_string(), serde_json::json!(-1)),
        ]);
        let mut fdm_points = vec![TextureSamplePoint {
            position_world: world[0],
            position_object: object[0],
            position_region: None,
            active: true,
        }];
        set_texture_sample_region_positions(&mut fdm_points, Some(fdm_center));
        let fdm_values = sample_preset_texture_versioned_with_bounds(
            "neel_skyrmion",
            2,
            &params,
            &mapping,
            &TextureTransform3DIR::default(),
            &fdm_points,
            Some(target_bounds_extent),
        )
        .unwrap();
        let fem_values = initial_vectors_for_magnet(
            "asymmetric",
            "asymmetric_mesh",
            Some(&InitialMagnetizationIR::PresetTexture {
                preset_kind: "neel_skyrmion".to_string(),
                preset_version: 2,
                preset_params: params,
                mapping,
                texture_transform: TextureTransform3DIR::default(),
            }),
            1,
            Some(&world),
            Some(&object),
            Some(center),
            Some(target_bounds_extent),
        )
        .unwrap();

        assert_eq!(fdm_values, fem_values);
        assert!((fdm_values[0][2] + 1.0).abs() < 1.0e-12);
    }

    #[test]
    fn fem_default_clamp_period_uses_target_bounds_not_sample_subset() {
        let initial = InitialMagnetizationIR::PresetTexture {
            preset_kind: "neel_skyrmion".to_string(),
            preset_version: 2,
            preset_params: BTreeMap::from([
                ("radius".to_string(), serde_json::json!(0.5e-9)),
                ("wall_width".to_string(), serde_json::json!(0.1e-9)),
                ("chirality".to_string(), serde_json::json!(1)),
                ("core_polarity".to_string(), serde_json::json!(-1)),
            ]),
            mapping: TextureMappingIR {
                space: "object".to_string(),
                projection: TextureProjectionMode::ObjectLocal,
                clamp_mode: "repeat".to_string(),
                tile_period: None,
                background_vector: None,
                axis_extent_mode: None,
                axis_thickness_m: None,
            },
            texture_transform: TextureTransform3DIR::default(),
        };
        let target_bounds_extent = Some([10.0e-9, 10.0e-9, 10.0e-9]);
        let narrow_subset = [[4.0e-9, 0.0, 0.0], [6.0e-9, 0.0, 0.0]];
        let broad_subset = [
            [0.0, 0.0, 0.0],
            [6.0e-9, 0.0, 0.0],
            [10.0e-9, 0.0, 0.0],
        ];

        let sample = |points: &[[f64; 3]]| {
            initial_vectors_for_magnet(
                "body",
                "subset_mesh",
                Some(&initial),
                points.len(),
                Some(points),
                Some(points),
                None,
                target_bounds_extent,
            )
            .unwrap()
        };
        let narrow_values = sample(&narrow_subset);
        let broad_values = sample(&broad_subset);

        assert_eq!(narrow_values[1], broad_values[1]);
        assert!(narrow_values[1][2] > 0.99);
    }
}
