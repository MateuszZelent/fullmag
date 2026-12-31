//! Mesh-backed realized-region membership endpoints.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use fullmag_authoring::{SceneDocument, SceneObject, SceneObjectRegion};
use fullmag_plan::{
    evaluate_geometry_predicate, AffineTransform3, BoundaryMembership, GeometryPredicate,
    SelectionError,
};
use fullmag_runner::{FemMeshObjectSegment, FemMeshPartPayload, FemMeshPayload};

use crate::error::ApiError;
use crate::schemas::mesh::{
    MeshRegionMembershipListResource, MeshRegionMembershipResource, MeshUnresolvedRegionResource,
};
use crate::types::AppState;

#[derive(Debug, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MeshRegionMembershipQuery {
    /// Canonical owner object ID. Required when multiple objects expose the
    /// same authored region ID.
    pub owner_object_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/mesh-region-membership/{region_id}",
    params(
        ("region_id" = String, Path, description = "Authored or realized region id"),
        MeshRegionMembershipQuery
    ),
    responses(
        (status = 200, description = "Realized-region membership indices from FEM mesh parts, object segments, or geometry projection", body = MeshRegionMembershipResource),
        (status = 404, description = "No active mesh or membership for the region"),
        (status = 409, description = "Region ID is ambiguous without owner_object_id"),
        (status = 422, description = "Authored selection geometry cannot be evaluated", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "data"
)]
pub async fn get_mesh_region_membership(
    State(state): State<Arc<AppState>>,
    Path(region_id): Path<String>,
    Query(query): Query<MeshRegionMembershipQuery>,
) -> Result<Json<MeshRegionMembershipResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    let mesh = snapshot
        .fem_mesh
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active FEM mesh"))?;
    let scene = snapshot
        .scene_document
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active scene document"))?;

    let owner_object_id =
        resolve_mesh_region_owner(scene, &region_id, query.owner_object_id.as_deref())?;
    let mesh_is_current =
        crate::router_v2::handlers::meshing::mesh::shared_domain_mesh_is_current(snapshot, scene);
    let membership = build_mesh_region_membership_for_owner(
        scene,
        mesh,
        snapshot.mesh_revision,
        snapshot.region_realization_revisions.membership,
        mesh_is_current,
        &owner_object_id,
        &region_id,
    )
    .map_err(selection_api_error)?;
    membership.map(Json).ok_or_else(|| {
        ApiError::not_found(format!("mesh region membership '{region_id}' not found"))
    })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/mesh-region-memberships",
    responses(
        (status = 200, description = "Available realized-region memberships for enabled authored object regions in the current FEM mesh", body = MeshRegionMembershipListResource),
        (status = 404, description = "No active mesh or scene document"),
        (status = 422, description = "An authored selection geometry cannot be evaluated", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "data"
)]
pub async fn get_mesh_region_memberships(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshRegionMembershipListResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    let mesh = snapshot
        .fem_mesh
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active FEM mesh"))?;
    let scene = snapshot
        .scene_document
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active scene document"))?;

    let mut memberships = Vec::new();
    let mut unresolved_regions = Vec::new();
    let mesh_is_current =
        crate::router_v2::handlers::meshing::mesh::shared_domain_mesh_is_current(snapshot, scene);
    for (owner_object_id, region_id) in enabled_authored_region_keys(scene) {
        match build_mesh_region_membership_for_owner(
            scene,
            mesh,
            snapshot.mesh_revision,
            snapshot.region_realization_revisions.membership,
            mesh_is_current,
            &owner_object_id,
            &region_id,
        ) {
            Ok(Some(membership)) => memberships.push(membership),
            Ok(None) => unresolved_regions.push(MeshUnresolvedRegionResource {
                owner_object_id,
                region_id,
            }),
            Err(error) => return Err(selection_api_error(error)),
        }
    }

    Ok(Json(MeshRegionMembershipListResource {
        mesh_id: mesh.mesh_id.clone(),
        mesh_revision: snapshot.mesh_revision,
        memberships,
        unresolved_regions,
    }))
}

pub(crate) fn build_mesh_region_membership(
    scene: &SceneDocument,
    mesh: &FemMeshPayload,
    mesh_revision: u64,
    region_membership_revision: u64,
    region_id: &str,
) -> Result<Option<MeshRegionMembershipResource>, ApiError> {
    let owner_object_id = resolve_mesh_region_owner(scene, region_id, None)?;
    build_mesh_region_membership_for_owner(
        scene,
        mesh,
        mesh_revision,
        region_membership_revision,
        true,
        &owner_object_id,
        region_id,
    )
    .map_err(selection_api_error)
}

fn build_mesh_region_membership_for_owner(
    scene: &SceneDocument,
    mesh: &FemMeshPayload,
    mesh_revision: u64,
    region_membership_revision: u64,
    mesh_is_current: bool,
    owner_object_id: &str,
    region_id: &str,
) -> Result<Option<MeshRegionMembershipResource>, SelectionError> {
    let parts = mesh_region_membership_parts(scene, mesh, owner_object_id, region_id);
    let segments = if parts.is_empty() {
        mesh_region_membership_segments(scene, mesh, owner_object_id, region_id)
    } else {
        Vec::new()
    };
    let projection = if parts.is_empty() && segments.is_empty() {
        mesh_region_membership_geometry_projection(scene, mesh, owner_object_id, region_id)?
    } else {
        None
    };
    if parts.is_empty() && segments.is_empty() && projection.is_none() {
        return Ok(None);
    }

    let mut mesh_part_ids = Vec::new();
    let mut element_indices = Vec::new();
    let mut node_indices = Vec::new();
    let mut boundary_face_indices = Vec::new();

    for part in &parts {
        mesh_part_ids.push(part.id.clone());
        push_unique_range(&mut element_indices, part.element_start, part.element_count);
        if part.node_indices.is_empty() {
            push_unique_range(&mut node_indices, part.node_start, part.node_count);
        } else {
            push_unique_values(&mut node_indices, &part.node_indices);
        }
        if part.boundary_face_indices.is_empty() {
            push_unique_range(
                &mut boundary_face_indices,
                part.boundary_face_start,
                part.boundary_face_count,
            );
        } else {
            push_unique_values(&mut boundary_face_indices, &part.boundary_face_indices);
        }
    }
    for segment in &segments {
        push_unique_range(
            &mut element_indices,
            segment.element_start,
            segment.element_count,
        );
        push_unique_range(&mut node_indices, segment.node_start, segment.node_count);
        push_unique_range(
            &mut boundary_face_indices,
            segment.boundary_face_start,
            segment.boundary_face_count,
        );
    }
    if let Some(projection) = &projection {
        push_unique_values(&mut element_indices, &projection.element_indices);
        push_unique_values(&mut node_indices, &projection.node_indices);
        push_unique_values(
            &mut boundary_face_indices,
            &projection.boundary_face_indices,
        );
    }

    let has_generation = mesh.generation_id.is_some();
    let has_marker_certificate = mesh.build_report.as_ref().is_some_and(|report| {
        !report.region_markers.is_empty() || !report.object_region_markers.is_empty()
    });
    let realized_current =
        projection.is_none() && has_generation && has_marker_certificate && mesh_is_current;
    let conformal_requested = find_enabled_object_region(scene, owner_object_id, region_id)
        .is_some_and(|(_, region)| {
            matches!(
                region.realization_policy,
                fullmag_authoring::SceneRegionRealizationPolicy::Conformal
            )
        });
    let projected_current = projection.is_some() && !conformal_requested && mesh_is_current;
    let mut realization_warnings = if projection.is_some() && !projected_current {
        vec![
            "geometry_projection uses node and centroid membership; it is not a conformal mesh part"
                .to_string(),
        ]
    } else {
        Vec::new()
    };
    if projection.is_none() && !realized_current {
        realization_warnings.push(
            "realized membership lacks a current mesh generation and marker certificate"
                .to_string(),
        );
    }

    let (freshness, realization) = if projection.is_none() {
        (
            if realized_current { "current" } else { "stale" }.to_string(),
            "conformal".to_string(),
        )
    } else if projected_current {
        ("current".to_string(), "projected".to_string())
    } else {
        ("preview".to_string(), "analytic_preview".to_string())
    };

    Ok(Some(MeshRegionMembershipResource {
        mesh_id: mesh.mesh_id.clone(),
        mesh_revision,
        topology_fingerprint: Some(fullmag_runner::fem_mesh_topology_fingerprint(mesh)),
        mesh_generation_id: mesh.generation_id.clone(),
        region_membership_revision,
        freshness,
        realization,
        owner_object_id: owner_object_id.to_string(),
        region_id: region_id.to_string(),
        source: if projection.is_some() {
            "geometry_projection"
        } else if parts.is_empty() {
            "object_segments"
        } else {
            "mesh_parts"
        }
        .to_string(),
        realization_method: projection
            .is_some()
            .then(|| "shape_centroid_geometry_projection_v1".to_string()),
        realization_warnings,
        mesh_part_ids,
        element_indices,
        node_indices,
        boundary_face_indices,
    }))
}

struct GeometryProjectionMembership {
    element_indices: Vec<u32>,
    node_indices: Vec<u32>,
    boundary_face_indices: Vec<u32>,
}

fn mesh_region_membership_parts<'a>(
    scene: &SceneDocument,
    mesh: &'a FemMeshPayload,
    owner_object_id: &str,
    region_id: &str,
) -> Vec<&'a FemMeshPartPayload> {
    let Some(object) = scene
        .objects
        .iter()
        .find(|object| object_ids_match(&object.id, owner_object_id))
    else {
        return Vec::new();
    };
    if object_region_matches(object, region_id) {
        return mesh
            .mesh_parts
            .iter()
            .filter(|part| {
                part.object_id
                    .as_deref()
                    .map(|id| object_ids_match(id, &object.id))
                    .unwrap_or(false)
            })
            .collect();
    }

    if let Some(region) = find_matching_enabled_region(object, region_id) {
        let geometry_aliases = region_geometry_aliases(&region.region_id, &region.name);
        return mesh
            .mesh_parts
            .iter()
            .filter(|part| {
                part.object_id
                    .as_deref()
                    .map(|id| object_ids_match(id, &object.id))
                    .unwrap_or(false)
                    && part
                        .geometry_id
                        .as_deref()
                        .map(|geometry_id| geometry_aliases.contains(geometry_id))
                        .unwrap_or(false)
            })
            .collect();
    }

    Vec::new()
}

fn mesh_region_membership_segments<'a>(
    scene: &SceneDocument,
    mesh: &'a FemMeshPayload,
    owner_object_id: &str,
    region_id: &str,
) -> Vec<&'a FemMeshObjectSegment> {
    let Some(object) = scene
        .objects
        .iter()
        .find(|object| object_ids_match(&object.id, owner_object_id))
    else {
        return Vec::new();
    };
    if object_region_matches(object, region_id) {
        return mesh
            .object_segments
            .iter()
            .filter(|segment| object_ids_match(&segment.object_id, &object.id))
            .collect();
    }

    if let Some(region) = find_matching_enabled_region(object, region_id) {
        let geometry_aliases = region_geometry_aliases(&region.region_id, &region.name);
        return mesh
            .object_segments
            .iter()
            .filter(|segment| {
                object_ids_match(&segment.object_id, &object.id)
                    && segment
                        .geometry_id
                        .as_deref()
                        .map(|geometry_id| geometry_aliases.contains(geometry_id))
                        .unwrap_or(false)
            })
            .collect();
    }

    Vec::new()
}

fn mesh_region_membership_geometry_projection(
    scene: &SceneDocument,
    mesh: &FemMeshPayload,
    owner_object_id: &str,
    region_id: &str,
) -> Result<Option<GeometryProjectionMembership>, SelectionError> {
    let Some((object, region)) = find_enabled_object_region(scene, owner_object_id, region_id)
    else {
        return Ok(None);
    };
    let region_ir: fullmag_ir::ObjectRegionIR = region.clone().into();
    let predicate = GeometryPredicate::from_object_region(
        &region_ir,
        AffineTransform3 {
            translation_m: object.transform.translation,
            rotation_xyzw: object.transform.rotation_quat,
            scale: object.transform.scale,
            pivot_m: object.transform.pivot,
        },
        BoundaryMembership::inclusive(),
    )?;

    let mut membership = GeometryProjectionMembership {
        element_indices: Vec::new(),
        node_indices: Vec::new(),
        boundary_face_indices: Vec::new(),
    };

    for (index, node) in mesh.nodes.iter().enumerate() {
        if evaluate_geometry_predicate(&predicate, *node)? {
            push_unique(&mut membership.node_indices, index as u32);
        }
    }
    for cell in mesh.cells.iter() {
        let primary_nodes = cell.nodes;
        let Some(centroid) = nodes_centroid(mesh, primary_nodes) else {
            continue;
        };
        if evaluate_geometry_predicate(&predicate, centroid)? {
            push_unique(&mut membership.element_indices, cell.ordinal as u32);
        }
    }
    for facet in mesh.facets.iter() {
        let primary_nodes = facet.nodes;
        let Some(centroid) = nodes_centroid(mesh, primary_nodes) else {
            continue;
        };
        if evaluate_geometry_predicate(&predicate, centroid)? {
            push_unique(&mut membership.boundary_face_indices, facet.ordinal as u32);
        }
    }

    Ok((!membership.element_indices.is_empty()
        || !membership.node_indices.is_empty()
        || !membership.boundary_face_indices.is_empty())
    .then_some(membership))
}

fn find_enabled_object_region<'a>(
    scene: &'a SceneDocument,
    owner_object_id: &str,
    region_id: &str,
) -> Option<(&'a SceneObject, &'a SceneObjectRegion)> {
    let object = scene
        .objects
        .iter()
        .find(|object| object_ids_match(&object.id, owner_object_id))?;
    find_matching_enabled_region(object, region_id).map(|region| (object, region))
}

fn enabled_authored_region_keys(scene: &SceneDocument) -> Vec<(String, String)> {
    let mut keys = Vec::new();
    for object in &scene.objects {
        for region in &object.regions {
            let key = (object.id.clone(), region.region_id.clone());
            if region.enabled && !region.region_id.is_empty() && !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

fn resolve_mesh_region_owner(
    scene: &SceneDocument,
    region_id: &str,
    requested_owner_object_id: Option<&str>,
) -> Result<String, ApiError> {
    if let Some(requested) = requested_owner_object_id {
        let object = scene
            .objects
            .iter()
            .find(|object| object_ids_match(&object.id, requested))
            .ok_or_else(|| ApiError::not_found(format!("scene object '{requested}' not found")))?;
        if object_region_matches(object, region_id)
            || find_matching_enabled_region(object, region_id).is_some()
        {
            return Ok(object.id.clone());
        }
        return Err(ApiError::not_found(format!(
            "mesh region membership '{requested}/{region_id}' not found"
        )));
    }

    let mut owners = scene
        .objects
        .iter()
        .filter(|object| {
            object_region_matches(object, region_id)
                || find_matching_enabled_region(object, region_id).is_some()
        })
        .map(|object| object.id.clone());
    let owner = owners.next().ok_or_else(|| {
        ApiError::not_found(format!("mesh region membership '{region_id}' not found"))
    })?;
    if owners.next().is_some() {
        return Err(ApiError::conflict(format!(
            "mesh region membership '{region_id}' is ambiguous; provide owner_object_id"
        )));
    }
    Ok(owner)
}

fn find_matching_enabled_region<'a>(
    object: &'a SceneObject,
    region_id: &str,
) -> Option<&'a SceneObjectRegion> {
    object.regions.iter().find(|region| {
        region.enabled
            && (region.region_id == region_id
                || region.name == region_id
                || region_geometry_aliases(&region.region_id, &region.name).contains(region_id))
    })
}

fn selection_api_error(error: SelectionError) -> ApiError {
    ApiError::unprocessable(error.to_string())
}

fn nodes_centroid(mesh: &FemMeshPayload, indices: &[u32]) -> Option<[f64; 3]> {
    if indices.is_empty() {
        return None;
    }
    let mut centroid = [0.0; 3];
    for node_index in indices {
        let node = mesh.nodes.get(*node_index as usize)?;
        for axis in 0..3 {
            centroid[axis] += node[axis];
        }
    }
    let inv = 1.0 / (indices.len() as f64);
    for axis in 0..3 {
        centroid[axis] *= inv;
    }
    Some(centroid)
}

fn object_region_matches(object: &SceneObject, region_id: &str) -> bool {
    object.region_name.as_deref() == Some(region_id) || format!("region:{}", object.id) == region_id
}

fn object_ids_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let clean_a = a.strip_suffix("_geom").unwrap_or(a);
    let clean_b = b.strip_suffix("_geom").unwrap_or(b);
    clean_a == clean_b
}

fn region_geometry_aliases(region_id: &str, region_name: &str) -> BTreeSet<String> {
    let mut aliases = BTreeSet::new();
    push_region_geometry_aliases(&mut aliases, region_id);
    push_region_geometry_aliases(&mut aliases, region_name);
    aliases
}

fn push_region_geometry_aliases(aliases: &mut BTreeSet<String>, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    aliases.insert(trimmed.to_string());
    if let Some(clean) = trimmed.strip_suffix("_geom") {
        aliases.insert(clean.to_string());
    } else {
        aliases.insert(format!("{trimmed}_geom"));
    }
    aliases.insert(trimmed.replace(':', "_"));
    aliases.insert(trimmed.replace(':', "%3A"));
}

fn push_unique_range(values: &mut Vec<u32>, start: u32, count: u32) {
    for value in start..start.saturating_add(count) {
        push_unique(values, value);
    }
}

fn push_unique_values(values: &mut Vec<u32>, incoming: &[u32]) {
    for value in incoming {
        push_unique(values, *value);
    }
}

fn push_unique(values: &mut Vec<u32>, value: u32) {
    if !values.contains(&value) {
        values.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn scene_with_projected_region() -> SceneDocument {
        serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "objects": [{
                "id": "obj-1",
                "name": "Slab",
                "role": "magnet",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": { "size": [2.0, 2.0, 2.0] }
                },
                "material_ref": "",
                "regions": [{
                    "region_id": "reg-1",
                    "owner_object": "obj-1",
                    "name": "CenterBox",
                    "shape": {
                        "kind": "box",
                        "size": [2.0, 2.0, 2.0],
                        "center": [0.5, 0.5, 0.5]
                    },
                    "frame": "object",
                    "enabled": true,
                    "priority": 1,
                    "realization_policy": "inherit"
                }]
            }]
        }))
        .unwrap()
    }

    #[test]
    fn region_membership_and_quality_work_on_mixed_and_curved_meshes() {
        let scene = scene_with_projected_region();

        // Mixed Hex8 + Prism6 mesh with Quad4 + Tri3 boundary facets
        let mixed_mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "mixed".into(),
            mesh_id: "mixed:1".into(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                [0.0, 1.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Hex8, fullmag_ir::FemCellTypeIR::Prism6],
                offsets: vec![0, 8, 14],
                nodes: vec![0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 4, 5, 6],
                global_ordinals: vec![0, 1],
                mesh_parts: Vec::new(),
            },
            element_markers: vec![1, 1],
            facets: fullmag_ir::FemFacetConnectivityIR {
                types: vec![fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Tri3],
                roles: vec![
                    fullmag_ir::FemFacetRoleIR::Exterior,
                    fullmag_ir::FemFacetRoleIR::Exterior,
                ],
                offsets: vec![0, 4, 7],
                nodes: vec![0, 1, 2, 3, 0, 1, 2],
                global_ordinals: vec![0, 1],
            },
            boundary_markers: vec![1, 1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: Some("gen-mixed".into()),
            per_domain_quality: HashMap::new(),
            build_report: None,
        };
        let mixed_membership = build_mesh_region_membership_for_owner(
            &scene,
            &mixed_mesh,
            1,
            1,
            true,
            "obj-1",
            "reg-1",
        )
        .expect("mixed membership should not error")
        .expect("mixed membership must resolve non-tet4 cells");
        assert_eq!(mixed_membership.element_indices, vec![0, 1]);
        assert_eq!(mixed_membership.boundary_face_indices, vec![0, 1]);
        assert_eq!(mixed_membership.realization, "projected");
        assert_eq!(mixed_membership.freshness, "current");

        // Curved Tet4/Tri3 mesh with separately stored quadratic geometry.
        let p2_mesh = FemMeshPayload {
            mesh_name: "p2".into(),
            mesh_id: "p2:1".into(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.5, 0.0, 0.0],
                [0.5, 0.5, 0.0],
                [0.0, 0.5, 0.0],
                [0.0, 0.0, 0.5],
                [0.5, 0.0, 0.5],
                [0.0, 0.5, 0.5],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Tet4],
                offsets: vec![0, 4],
                nodes: vec![0, 1, 2, 3],
                global_ordinals: vec![0],
                mesh_parts: Vec::new(),
            },
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR {
                types: vec![fullmag_ir::FemFacetTypeIR::Tri3],
                roles: vec![fullmag_ir::FemFacetRoleIR::Exterior],
                offsets: vec![0, 3],
                nodes: vec![0, 1, 2],
                global_ordinals: vec![0],
            },
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: Some("gen-p2".into()),
            per_domain_quality: HashMap::new(),
            build_report: None,
            quadratic_geometry: Some(fullmag_ir::QuadraticGeometryIR {
                edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
                points_m: vec![[0.5, 0., 0.], [0., 0.5, 0.], [0., 0., 0.5],
                    [0.5, 0.5, 0.], [0.5, 0., 0.5], [0., 0.5, 0.5]],
            }),
        };
        let p2_membership = build_mesh_region_membership_for_owner(
            &scene,
            &p2_mesh,
            1,
            1,
            true,
            "obj-1",
            "reg-1",
        )
        .expect("p2 membership should not error")
        .expect("curved membership must resolve Tet4/Tri3");
        assert_eq!(p2_membership.element_indices, vec![0]);
        assert_eq!(p2_membership.boundary_face_indices, vec![0]);
        assert_eq!(p2_membership.realization, "projected");
        assert_eq!(p2_membership.freshness, "current");
    }
}
