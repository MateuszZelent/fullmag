use std::collections::BTreeSet;

use fullmag_ir::{
    MonitorTargetIR, PlanarExtentIR, PlanarFrameIR, PlanarOperatorIR, SurfaceBoundarySelectorIR,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::router_v2::handlers::data::resolved_spatial_field::{
    resolve_fdm_object_indices, EntityMapping, ResolvedSpatialField, SpatialFieldCarrier,
};

use super::{
    FdmPlanarField, FemPlanarElement, FemPlanarField, PlanarMeshOverlay, PlanarSampleResult,
    PlanarSamplingEngine, ResolvedPlanarSampleRequest,
};

/// Nearest discretization node of a probe point; see
/// [`ResolvedSpatialTarget::nearest_node`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlanarNearestNode {
    /// `fem_node` or `fdm_cell_center`.
    pub kind: &'static str,
    /// Global mesh node index or cell index.
    pub node_id: u32,
    pub world_m: [f64; 3],
    /// Raw nodal (FEM) or cell (FDM) components, without interpolation.
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolvedSpatialScope {
    MonitorTarget,
    Object { object_id: String },
    MeshPart { scope_id: String },
    Airbox { scope_id: Option<String> },
    FdmNativeLayer { layer_id: String },
    /// One region of a ferromagnetic object, intersected with the target.
    Region { object_id: String, region_id: String },
}

#[derive(Debug, Clone)]
enum TargetField {
    Fdm(FdmPlanarField),
    Fem(FemPlanarField),
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedSpatialTarget {
    field: TargetField,
    selected_entity_ids: Vec<u32>,
    target_bounds_world_m: [[f64; 3]; 2],
    magnetic_bounds_world_m: Option<[[f64; 3]; 2]>,
    universe_bounds_world_m: [[f64; 3]; 2],
    fingerprint: String,
    target_kind: &'static str,
    target_id: Option<String>,
    source_entity_kind: &'static str,
}

/// Point count from which a FEM locator builds the element index.
const POINT_LOCATOR_INDEX_THRESHOLD: usize = 32;

/// Point evaluation with an optional element index; results equal
/// `ResolvedSpatialTarget::evaluate_point`.
pub(crate) struct PointLocator<'a> {
    target: &'a ResolvedSpatialTarget,
    index: Option<super::element_index::ElementBvh>,
    candidates: Vec<u32>,
}

impl PointLocator<'_> {
    pub(crate) fn evaluate(&mut self, point: [f64; 3]) -> Option<(u32, Vec<f64>)> {
        match (&self.target.field, &self.index) {
            (TargetField::Fem(field), Some(index)) => {
                super::fem::interpolate_at_indexed(field, index, &mut self.candidates, point)
            }
            _ => self.target.evaluate_point(point),
        }
    }
}

impl ResolvedSpatialTarget {
    /// Raw carrier value at a world point with the raster's own locator and
    /// basis: containing FDM cell or FEM shape functions. `None` when the point
    /// lies outside the selected target.
    pub(crate) fn evaluate_point(&self, point: [f64; 3]) -> Option<(u32, Vec<f64>)> {
        match &self.field {
            TargetField::Fdm(field) => {
                super::fdm::cell_value_at(field, point).map(|(cell, value)| (cell, value.to_vec()))
            }
            TargetField::Fem(field) => super::fem::interpolate_at(field, point),
        }
    }

    /// Nearest discretization node of `point` in the entity that contains it
    /// (`eq-planar-nearest-node`). FEM: among the vertices of element
    /// `entity_id`, the one at the smallest 3D distance from `point`, ties to
    /// the lower node index, with its nodal values. FDM: the centre of cell
    /// `entity_id` with the cell value. `None` when the entity is not part of
    /// the selected target.
    pub(crate) fn nearest_node(&self, point: [f64; 3], entity_id: u32) -> Option<PlanarNearestNode> {
        match &self.field {
            TargetField::Fem(field) => {
                let element_index = entity_id as usize;
                if field.markers().get(element_index).copied().unwrap_or(1) == 0 {
                    return None;
                }
                let element = field.elements().get(element_index)?;
                let mut best: Option<(u32, f64)> = None;
                for node in element.nodes().iter().copied() {
                    let position = *field.nodes().get(node as usize)?;
                    let distance_sq = (0..3)
                        .map(|axis| (position[axis] - point[axis]).powi(2))
                        .sum::<f64>();
                    let closer = match best {
                        None => true,
                        Some((best_node, best_distance_sq)) => {
                            distance_sq < best_distance_sq
                                || (distance_sq == best_distance_sq && node < best_node)
                        }
                    };
                    if closer {
                        best = Some((node, distance_sq));
                    }
                }
                let (node, _) = best?;
                let n_comp = field.n_comp();
                let start = node as usize * n_comp;
                let values = field.values().get(start..start + n_comp)?.to_vec();
                Some(PlanarNearestNode {
                    kind: "fem_node",
                    node_id: node,
                    world_m: field.nodes()[node as usize],
                    values,
                })
            }
            TargetField::Fdm(field) => {
                let cell = entity_id as usize;
                let grid = field.grid();
                let cell_count = grid.iter().map(|axis| *axis as usize).product::<usize>();
                if cell >= cell_count || !field.contains_cell(cell) {
                    return None;
                }
                let nx = grid[0] as usize;
                let ny = grid[1] as usize;
                let index = [cell % nx, (cell / nx) % ny, cell / (nx * ny)];
                let origin = field.origin();
                let spacing = field.spacing();
                let world_m =
                    [0, 1, 2].map(|axis| origin[axis] + (index[axis] as f64 + 0.5) * spacing[axis]);
                let n_comp = field.n_comp();
                let values = field.values().get(cell * n_comp..(cell + 1) * n_comp)?.to_vec();
                Some(PlanarNearestNode {
                    kind: "fdm_cell_center",
                    node_id: entity_id,
                    world_m,
                    values,
                })
            }
        }
    }

    /// Locator for `expected_points` evaluations. FEM targets with many points
    /// build an element AABB hierarchy once (PM-N28); a few points keep the
    /// direct scan, which is cheaper than building the index.
    pub(crate) fn point_locator(&self, expected_points: usize) -> PointLocator<'_> {
        let index = match &self.field {
            TargetField::Fem(field) if expected_points >= POINT_LOCATOR_INDEX_THRESHOLD => {
                Some(super::fem::element_index(field))
            }
            _ => None,
        };
        PointLocator { target: self, index, candidates: Vec::new() }
    }

    pub(crate) fn selected_entity_ids(&self) -> &[u32] {
        &self.selected_entity_ids
    }

    #[cfg(test)]
    pub(crate) fn bounds_world_m(&self) -> [[f64; 3]; 2] {
        self.target_bounds_world_m
    }

    pub(crate) fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub(crate) fn target_kind(&self) -> &'static str {
        self.target_kind
    }

    pub(crate) fn target_id(&self) -> Option<&str> {
        self.target_id.as_deref()
    }

    pub(crate) fn source_entity_kind(&self) -> &'static str {
        self.source_entity_kind
    }

    pub(crate) fn build_fdm_grid_overlay(
        &self,
        request: &ResolvedPlanarSampleRequest,
    ) -> Result<Option<PlanarMeshOverlay>, ApiError> {
        match &self.field {
            TargetField::Fdm(field) => Ok(Some(crate::planar_sampling::fdm::build_grid_overlay(
                field,
                &crate::planar_sampling::frame::ResolvedFrame::try_from_ir(&request.frame)?,
            )?)),
            TargetField::Fem(_) => Ok(None),
        }
    }

    pub(crate) fn resolve_dynamic_extent(&self, frame: &mut PlanarFrameIR) -> Result<(), ApiError> {
        let (bounds, padding_m) = match frame.extent {
            PlanarExtentIR::Explicit { .. } => return Ok(()),
            PlanarExtentIR::TargetBounds { padding_m } => (self.target_bounds_world_m, padding_m),
            PlanarExtentIR::MagneticDomain { padding_m } => {
                let bounds = self.magnetic_bounds_world_m.ok_or_else(|| {
                    ApiError::unprocessable(
                        "planar_extent_empty: resolved carrier has no magnetic-domain bounds",
                    )
                })?;
                (bounds, padding_m)
            }
            PlanarExtentIR::Universe { padding_m } => (self.universe_bounds_world_m, padding_m),
        };
        if !padding_m.is_finite() || padding_m < 0.0 {
            return Err(ApiError::bad_request(
                "invalid_planar_extent: padding must be finite and non-negative",
            ));
        }
        let mut projected = [
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for z in [bounds[0][2], bounds[1][2]] {
            for y in [bounds[0][1], bounds[1][1]] {
                for x in [bounds[0][0], bounds[1][0]] {
                    let delta = [
                        x - frame.origin_m[0],
                        y - frame.origin_m[1],
                        z - frame.origin_m[2],
                    ];
                    let u = dot(delta, frame.u_axis);
                    let v = dot(delta, frame.v_axis);
                    projected[0] = projected[0].min(u);
                    projected[1] = projected[1].max(u);
                    projected[2] = projected[2].min(v);
                    projected[3] = projected[3].max(v);
                }
            }
        }
        frame.extent = PlanarExtentIR::Explicit {
            u_min_m: projected[0] - padding_m,
            u_max_m: projected[1] + padding_m,
            v_min_m: projected[2] - padding_m,
            v_max_m: projected[3] + padding_m,
        };
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn refine_uniform_p1_for_test(&self) -> Self {
        let field = match &self.field {
            TargetField::Fem(field) => TargetField::Fem(field.refine_uniform_p1()),
            TargetField::Fdm(field) => TargetField::Fdm(field.clone()),
        };
        Self {
            field,
            selected_entity_ids: self.selected_entity_ids.clone(),
            target_bounds_world_m: self.target_bounds_world_m,
            magnetic_bounds_world_m: self.magnetic_bounds_world_m,
            universe_bounds_world_m: self.universe_bounds_world_m,
            fingerprint: format!("{}:refined", self.fingerprint),
            target_kind: self.target_kind,
            target_id: self.target_id.clone(),
            source_entity_kind: self.source_entity_kind,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PlanarSampleIdentity {
    pub session_id: String,
    pub source_kind: String,
    pub source_id: Option<String>,
    pub source_revision: u64,
    pub source_hash: String,
    pub domain_generation_id: String,
    pub scene_revision: u64,
    pub target_fingerprint: String,
    pub target_kind: String,
    pub target_id: Option<String>,
    pub target_entity_count: usize,
    pub scope_kind: String,
    pub scope_id: Option<String>,
    /// Region within the `scope_id` object for `region` scopes; omitted from
    /// the token otherwise so existing sample identities are unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_region_id: Option<String>,
    pub quantity_id: String,
    pub component: String,
    pub quantity_revision: u64,
    pub field_generation: Option<String>,
    pub field_content_fingerprint: Option<String>,
    pub carrier_revision: u64,
    pub field_source_kind: String,
    pub source_backend: Option<String>,
    pub source_device: Option<String>,
    pub source_precision: Option<String>,
    pub frame: PlanarFrameIR,
    /// Resolved sampling window (`eq-planar-sampling-window`); omitted from
    /// the token without a window so existing identities are unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_uv_m: Option<[f64; 4]>,
    pub operator: PlanarOperatorIR,
    pub resolution: [u32; 2],
    pub quality: String,
}

impl PlanarSampleIdentity {
    pub(crate) fn cache_key(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("planar sample identity is serializable");
        format!("planar-sample-v3:{:x}", Sha256::digest(bytes))
    }
}

/// Uncached sampling; production requests use [`sample_resolved_target_cached`].
#[cfg(test)]
pub(crate) fn sample_resolved_target(
    target: &ResolvedSpatialTarget,
    request: &ResolvedPlanarSampleRequest,
) -> Result<PlanarSampleResult, ApiError> {
    match &target.field {
        TargetField::Fdm(field) => PlanarSamplingEngine::sample_fdm(field, request),
        TargetField::Fem(field) => PlanarSamplingEngine::sample_fem(field, request),
    }
}

/// Like [`sample_resolved_target`], but FEM plane sampling reuses a cached
/// geometry operator keyed by `geometry_key`.
pub(crate) fn sample_resolved_target_cached(
    target: &ResolvedSpatialTarget,
    request: &ResolvedPlanarSampleRequest,
    cache: &super::PlanarOperatorCache,
    geometry_key: &str,
) -> Result<PlanarSampleResult, ApiError> {
    match &target.field {
        TargetField::Fdm(field) => PlanarSamplingEngine::sample_fdm(field, request),
        TargetField::Fem(field) => {
            PlanarSamplingEngine::sample_fem_cached(field, request, cache, geometry_key)
        }
    }
}

pub(crate) fn resolve_spatial_target(
    field: &ResolvedSpatialField<'_>,
    target: &MonitorTargetIR,
    scope: ResolvedSpatialScope,
    operator: &PlanarOperatorIR,
) -> Result<ResolvedSpatialTarget, ApiError> {
    field.validate_contract()?;
    match &field.carrier {
        SpatialFieldCarrier::FdmCells {
            cells,
            origin_m,
            cell_size_m,
            grid_fingerprint,
            membership,
            membership_error,
            coverage,
            ..
        } => {
            if matches!(operator, PlanarOperatorIR::SurfaceProjection { .. }) {
                return Err(ApiError::unprocessable(
                    "unsupported_planar_surface: FDM boundary topology is not published",
                ));
            }
            if !matches!(
                scope,
                ResolvedSpatialScope::MonitorTarget | ResolvedSpatialScope::Object { .. } | ResolvedSpatialScope::Region { .. }
            ) {
                return Err(ApiError::unprocessable(
                    "target_unsupported: FDM cell fields are not an airbox carrier and support monitor_target, object or region only",
                ));
            }
            let origin = origin_m.ok_or_else(|| {
                ApiError::conflict("missing_fdm_geometry: exact grid origin is unavailable")
            })?;
            let spacing = cell_size_m.ok_or_else(|| {
                ApiError::conflict("missing_fdm_geometry: exact cell size is unavailable")
            })?;
            let mut selected = select_fdm_target(
                *cells,
                membership.as_ref(),
                membership_error.as_deref(),
                target,
            )?;
            if let ResolvedSpatialScope::Object { object_id } = &scope {
                let object = select_fdm_target(*cells, membership.as_ref(), membership_error.as_deref(),
                    &MonitorTargetIR::Object { object_id: object_id.clone() })?;
                intersect_masks(&mut selected, &object);
            }
            if let ResolvedSpatialScope::Region {
                object_id,
                region_id,
            } = scope
            {
                let region = select_fdm_target(
                    *cells,
                    membership.as_ref(),
                    membership_error.as_deref(),
                    &MonitorTargetIR::Region {
                        object_id: object_id.clone(),
                        region_id: region_id.clone(),
                    },
                )?;
                intersect_masks(&mut selected, &region);
            }
            if let Some(coverage) = coverage {
                // A composite multilayer grid has cells no native layer covers.
                intersect_masks(&mut selected, coverage);
            }
            let carrier_identity = grid_fingerprint
                .clone()
                .unwrap_or_else(|| format!("fdm:{cells:?}:{origin:?}:{spacing:?}"));
            build_fdm_target(
                field,
                *cells,
                origin,
                spacing,
                selected,
                &carrier_identity,
                target,
                membership.as_ref(),
            )
        }
        SpatialFieldCarrier::FdmAirboxCells {
            cells,
            origin_m,
            cell_size_m,
            carrier_fingerprint,
            air_membership,
            ..
        } => {
            if matches!(operator, PlanarOperatorIR::SurfaceProjection { .. }) {
                return Err(ApiError::unprocessable(
                    "unsupported_planar_surface: FDM Airbox boundary topology is not published",
                ));
            }
            if !matches!(scope, ResolvedSpatialScope::Airbox { scope_id: None }) {
                return Err(ApiError::unprocessable(
                    "target_unsupported: Airbox carrier requires exact airbox scope",
                ));
            }
            if !matches!(target, MonitorTargetIR::Domain) {
                return Err(ApiError::unprocessable(
                    "empty_target: Airbox carrier is legal only for a domain monitor target",
                ));
            }
            build_fdm_target(
                field,
                *cells,
                *origin_m,
                *cell_size_m,
                air_membership.to_vec(),
                carrier_fingerprint,
                target,
                None,
            )
        }
        SpatialFieldCarrier::FdmNativeLayerCells {
            layer_id,
            cells,
            origin_m,
            cell_size_m,
            membership,
            carrier_fingerprint,
            ..
        } => {
            if matches!(operator, PlanarOperatorIR::SurfaceProjection { .. }) {
                return Err(ApiError::unprocessable(
                    "unsupported_planar_surface: FDM boundary topology is not published",
                ));
            }
            match &scope {
                ResolvedSpatialScope::FdmNativeLayer {
                    layer_id: requested,
                } if requested == layer_id => {}
                ResolvedSpatialScope::FdmNativeLayer { .. } => {
                    return Err(ApiError::conflict(
                        "stale_layer_scope: resolved native layer carrier identity changed",
                    ));
                }
                _ => {
                    return Err(ApiError::unprocessable(
                        "target_unsupported: native multilayer field requires exact layer scope",
                    ));
                }
            }
            let selected = select_fdm_target(*cells, Some(membership), None, target)?;
            build_fdm_target(
                field,
                *cells,
                *origin_m,
                *cell_size_m,
                selected,
                carrier_fingerprint,
                target,
                Some(membership),
            )
        }
        SpatialFieldCarrier::FemNodes {
            topology,
            topology_fingerprint,
            mapping,
        } => build_fem_target(
            field,
            topology,
            topology_fingerprint,
            mapping,
            target,
            &scope,
            operator,
        ),
        SpatialFieldCarrier::FemElements { .. } => Err(ApiError::unprocessable(
            "unsupported_element_order: planar sampling requires P1 nodal values",
        )),
        SpatialFieldCarrier::ArtifactSamples(_) => Err(ApiError::unprocessable(
            "artifact inspection samples require their explicit owned geometry; planar projection is not qualified",
        )),
        SpatialFieldCarrier::ArtifactLinear { .. } => Err(ApiError::unprocessable(
            "unsupported_artifact_carrier: linear artifacts have no exact spatial coordinates",
        )),
    }
}

fn build_fdm_target(
    resolved: &ResolvedSpatialField<'_>,
    cells: [u32; 3],
    origin: [f64; 3],
    spacing: [f64; 3],
    selected: Vec<bool>,
    carrier_fingerprint: &str,
    target: &MonitorTargetIR,
    membership: Option<
        &crate::router_v2::handlers::data::resolved_spatial_field::FdmCellMembership,
    >,
) -> Result<ResolvedSpatialTarget, ApiError> {
    let selected_entity_ids = selected
        .iter()
        .enumerate()
        .filter_map(|(index, selected)| selected.then_some(index as u32))
        .collect::<Vec<_>>();
    if selected_entity_ids.is_empty() {
        return Err(ApiError::unprocessable(
            "empty_target: resolved FDM target has no cells",
        ));
    }
    let target_bounds = fdm_bounds(cells, origin, spacing, &selected)?;
    let universe = vec![true; selected.len()];
    let magnetic = membership.map(|membership| {
        membership
            .cell_membership
            .iter()
            .map(|id| *id != u32::MAX)
            .collect::<Vec<_>>()
    });
    let source = FdmPlanarField::new(
        resolved.component_count,
        cells,
        origin,
        spacing,
        resolved.values.clone(),
    )?
    .with_membership_mask(selected)?;
    Ok(ResolvedSpatialTarget {
        field: TargetField::Fdm(source),
        selected_entity_ids: selected_entity_ids.clone(),
        target_bounds_world_m: target_bounds,
        magnetic_bounds_world_m: magnetic
            .as_deref()
            .map(|magnetic| optional_fdm_bounds(cells, origin, spacing, magnetic))
            .transpose()?
            .flatten(),
        universe_bounds_world_m: fdm_bounds(cells, origin, spacing, &universe)?,
        fingerprint: target_fingerprint(
            carrier_fingerprint,
            resolved.mesh_or_grid_revision,
            &selected_entity_ids,
            target,
        ),
        target_kind: monitor_target_kind(target),
        target_id: monitor_target_id(target),
        source_entity_kind: "cell",
    })
}

fn select_fdm_target(
    cells: [u32; 3],
    membership: Option<
        &crate::router_v2::handlers::data::resolved_spatial_field::FdmCellMembership,
    >,
    membership_error: Option<&str>,
    target: &MonitorTargetIR,
) -> Result<Vec<bool>, ApiError> {
    let count = cell_count(cells)?;
    match target {
        MonitorTargetIR::Domain => Ok(vec![true; count]),
        MonitorTargetIR::MagneticDomain => {
            let membership = require_fdm_membership(membership, membership_error, count)?;
            Ok(membership
                .cell_membership
                .iter()
                .map(|id| *id != u32::MAX)
                .collect())
        }
        MonitorTargetIR::Object { object_id } => {
            let membership = require_fdm_membership(membership, membership_error, count)?;
            let indices = resolve_fdm_object_indices(membership, object_id)?;
            Ok(mask_from_indices(count, indices))
        }
        MonitorTargetIR::Region {
            object_id,
            region_id,
        } => {
            let membership = require_fdm_membership(membership, membership_error, count)?;
            let numeric_ids = membership
                .region_legend
                .iter()
                .filter(|entry| entry.object_id == *object_id && entry.region_id == *region_id)
                .map(|entry| entry.numeric_id)
                .collect::<BTreeSet<_>>();
            if numeric_ids.is_empty() {
                return Err(ApiError::unprocessable(format!(
                    "empty_target: FDM region membership not found: {object_id}/{region_id}"
                )));
            }
            Ok(membership
                .cell_membership
                .iter()
                .map(|id| numeric_ids.contains(id))
                .collect())
        }
    }
}

fn require_fdm_membership<'a>(
    membership: Option<
        &'a crate::router_v2::handlers::data::resolved_spatial_field::FdmCellMembership,
    >,
    membership_error: Option<&str>,
    count: usize,
) -> Result<&'a crate::router_v2::handlers::data::resolved_spatial_field::FdmCellMembership, ApiError>
{
    let membership = membership.ok_or_else(|| {
        // Keep the loader's exact reason (P1-11); the target still fails closed.
        ApiError::conflict(match membership_error {
            Some(reason) => format!(
                "missing_fdm_membership: target cannot be resolved exactly ({reason})"
            ),
            None => "missing_fdm_membership: target cannot be resolved exactly".to_string(),
        })
    })?;
    if membership.cell_membership.len() != count {
        return Err(ApiError::conflict(
            "stale_fdm_membership: membership length differs from field carrier",
        ));
    }
    Ok(membership)
}

fn build_fem_target(
    resolved: &ResolvedSpatialField<'_>,
    mesh: &fullmag_runner::FemMeshPayload,
    topology_fingerprint: &str,
    mapping: &EntityMapping,
    target: &MonitorTargetIR,
    scope: &ResolvedSpatialScope,
    operator: &PlanarOperatorIR,
) -> Result<ResolvedSpatialTarget, ApiError> {
    if let PlanarOperatorIR::SurfaceProjection { boundary, .. } = operator {
        if !matches!(boundary, SurfaceBoundarySelectorIR::ObjectBoundary) {
            return Err(ApiError::unprocessable(
                "unsupported_planar_surface: only object_boundary is published for FEM",
            ));
        }
    }
    let elements = fem_planar_elements(mesh)?;
    let runtime_scope = match scope {
        ResolvedSpatialScope::MonitorTarget => vec![true; elements.len()],
        ResolvedSpatialScope::Object { object_id } => {
            let object = select_fem_monitor_target(mesh, &elements,
                &MonitorTargetIR::Object { object_id: object_id.clone() });
            if !object.iter().any(|selected| *selected) {
                return Err(ApiError::unprocessable(format!("empty_target: FEM object scope not found: {object_id}")));
            }
            object
        }
        ResolvedSpatialScope::MeshPart { scope_id } => {
            select_fem_parts(mesh, elements.len(), |part| part.id == *scope_id)
        }
        ResolvedSpatialScope::Airbox { scope_id } => {
            if scope_id.as_deref().is_some_and(|id| id != "airbox") {
                return Err(ApiError::not_found(
                    "empty_target: FEM Airbox scope not found",
                ));
            }
            select_fem_parts(mesh, elements.len(), |part| {
                part.role.contains("air") || part.id.contains("airbox")
            })
        }
        ResolvedSpatialScope::FdmNativeLayer { .. } => {
            return Err(ApiError::unprocessable(
                "target_unsupported: native FDM layer scope is not valid for FEM topology",
            ));
        }
        ResolvedSpatialScope::Region {
            object_id,
            region_id,
        } => {
            let region = select_fem_monitor_target(
                mesh,
                &elements,
                &MonitorTargetIR::Region {
                    object_id: object_id.clone(),
                    region_id: region_id.clone(),
                },
            );
            if !region.iter().any(|selected| *selected) {
                return Err(ApiError::unprocessable(format!(
                    "empty_target: FEM region scope not found: {object_id}/{region_id}"
                )));
            }
            region
        }
    };
    let mut selected = select_fem_monitor_target(mesh, &elements, target);
    intersect_masks(&mut selected, &runtime_scope);
    if let EntityMapping::ExplicitLocalToGlobal(local_to_global) = mapping {
        let mut mapped_node = vec![false; mesh.nodes.len()];
        for &global in local_to_global {
            if let Some(slot) = mapped_node.get_mut(global as usize) {
                *slot = true;
            }
        }
        for (element, flag) in elements.iter().zip(selected.iter_mut()) {
            if *flag
                && !element
                    .nodes()
                    .iter()
                    .all(|&node| mapped_node.get(node as usize).copied().unwrap_or(false))
            {
                *flag = false;
            }
        }
    }
    let selected_entity_ids = selected
        .iter()
        .enumerate()
        .filter_map(|(index, selected)| selected.then_some(index as u32))
        .collect::<Vec<_>>();
    if selected_entity_ids.is_empty() {
        return Err(ApiError::unprocessable(
            "empty_target: resolved FEM target has no elements",
        ));
    }
    let values = expand_fem_values(resolved, mapping, mesh.nodes.len(), &elements, &selected)?;
    let source = FemPlanarField::new_mixed(
        resolved.component_count,
        mesh.nodes.clone(),
        elements.clone(),
        selected.iter().map(|value| u32::from(*value)).collect(),
        values,
    )?;
    let mut magnetic = mesh
        .element_markers
        .iter()
        .map(|marker| *marker != 0)
        .collect::<Vec<_>>();
    intersect_masks(&mut magnetic, &runtime_scope);
    let universe = runtime_scope;
    Ok(ResolvedSpatialTarget {
        field: TargetField::Fem(source),
        selected_entity_ids: selected_entity_ids.clone(),
        target_bounds_world_m: fem_bounds(&mesh.nodes, &elements, &selected)?,
        magnetic_bounds_world_m: optional_fem_bounds(&mesh.nodes, &elements, &magnetic)?,
        universe_bounds_world_m: fem_bounds(&mesh.nodes, &elements, &universe)?,
        fingerprint: target_fingerprint(
            &fem_carrier_identity(topology_fingerprint, mapping),
            resolved.mesh_or_grid_revision,
            &selected_entity_ids,
            target,
        ),
        target_kind: monitor_target_kind(target),
        target_id: monitor_target_id(target),
        source_entity_kind: "element",
    })
}

fn select_fem_monitor_target(
    mesh: &fullmag_runner::FemMeshPayload,
    elements: &[FemPlanarElement],
    target: &MonitorTargetIR,
) -> Vec<bool> {
    match target {
        MonitorTargetIR::Domain => vec![true; elements.len()],
        MonitorTargetIR::MagneticDomain => mesh
            .element_markers
            .iter()
            .map(|marker| *marker != 0)
            .collect(),
        MonitorTargetIR::Object { object_id } => select_fem_parts(mesh, elements.len(), |part| {
            part.object_id.as_deref() == Some(object_id.as_str())
        }),
        MonitorTargetIR::Region {
            object_id,
            region_id,
        } => select_fem_parts(mesh, elements.len(), |part| {
            part.object_id.as_deref() == Some(object_id.as_str())
                && (part.id == *region_id
                    || part.geometry_id.as_deref() == Some(region_id.as_str()))
        }),
    }
}

fn select_fem_parts(
    mesh: &fullmag_runner::FemMeshPayload,
    element_count: usize,
    predicate: impl Fn(&fullmag_runner::FemMeshPartPayload) -> bool,
) -> Vec<bool> {
    let mut selected = vec![false; element_count];
    for part in mesh.mesh_parts.iter().filter(|part| predicate(part)) {
        let start = (part.element_start as usize).min(element_count);
        let end = start
            .saturating_add(part.element_count as usize)
            .min(element_count);
        selected[start..end].fill(true);
    }
    selected
}

fn expand_fem_values(
    resolved: &ResolvedSpatialField<'_>,
    mapping: &EntityMapping,
    global_node_count: usize,
    elements: &[FemPlanarElement],
    selected: &[bool],
) -> Result<Vec<f64>, ApiError> {
    let required_nodes = elements
        .iter()
        .zip(selected)
        .filter(|(_, selected)| **selected)
        .flat_map(|(element, _)| element.nodes())
        .map(|node| *node as usize)
        .collect::<BTreeSet<_>>();
    if let Some(node) = required_nodes
        .iter()
        .find(|node| **node >= global_node_count)
    {
        return Err(ApiError::conflict(format!(
            "invalid_fem_connectivity: selected P1 node {node} is out of range for {global_node_count} nodes"
        )));
    }
    let mut values = vec![f64::NAN; global_node_count.saturating_mul(resolved.component_count)];
    match mapping {
        EntityMapping::Identity { entity_count } => {
            if *entity_count != global_node_count {
                return Err(ApiError::conflict(
                    "invalid_fem_mapping: identity mapping differs from topology",
                ));
            }
            values.copy_from_slice(&resolved.values);
        }
        EntityMapping::ExplicitLocalToGlobal(local_to_global) => {
            for (local, global) in local_to_global.iter().copied().enumerate() {
                let global = global as usize;
                let src = local * resolved.component_count;
                let dst = global * resolved.component_count;
                values[dst..dst + resolved.component_count]
                    .copy_from_slice(&resolved.values[src..src + resolved.component_count]);
            }
        }
    }
    if required_nodes.iter().any(|node| {
        values[*node * resolved.component_count..(*node + 1) * resolved.component_count]
            .iter()
            .any(|value| !value.is_finite())
    }) {
        return Err(ApiError::unprocessable(
            "unsupported_compact_fem_target: selected elements lack complete P1 nodal values",
        ));
    }
    Ok(values)
}

fn fdm_bounds(
    cells: [u32; 3],
    origin: [f64; 3],
    spacing: [f64; 3],
    selected: &[bool],
) -> Result<[[f64; 3]; 2], ApiError> {
    let mut low = [u32::MAX; 3];
    let mut high = [0u32; 3];
    for (index, selected) in selected.iter().enumerate() {
        if !selected {
            continue;
        }
        let x = index as u32 % cells[0];
        let yz = index as u32 / cells[0];
        let y = yz % cells[1];
        let z = yz / cells[1];
        for (axis, coordinate) in [x, y, z].into_iter().enumerate() {
            low[axis] = low[axis].min(coordinate);
            high[axis] = high[axis].max(coordinate + 1);
        }
    }
    if low.contains(&u32::MAX) {
        return Err(ApiError::unprocessable(
            "empty_target: resolved FDM bounds are empty",
        ));
    }
    Ok([
        [0, 1, 2].map(|axis| origin[axis] + spacing[axis] * low[axis] as f64),
        [0, 1, 2].map(|axis| origin[axis] + spacing[axis] * high[axis] as f64),
    ])
}

fn fem_bounds(
    nodes: &[[f64; 3]],
    elements: &[FemPlanarElement],
    selected: &[bool],
) -> Result<[[f64; 3]; 2], ApiError> {
    let node_ids = elements
        .iter()
        .zip(selected)
        .filter(|(_, selected)| **selected)
        .flat_map(|(element, _)| element.nodes())
        .map(|node| *node as usize)
        .collect::<BTreeSet<_>>();
    if node_ids.is_empty() {
        return Err(ApiError::unprocessable(
            "empty_target: resolved FEM bounds are empty",
        ));
    }
    let mut bounds = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    for node in node_ids {
        for axis in 0..3 {
            bounds[0][axis] = bounds[0][axis].min(nodes[node][axis]);
            bounds[1][axis] = bounds[1][axis].max(nodes[node][axis]);
        }
    }
    Ok(bounds)
}

fn optional_fdm_bounds(
    cells: [u32; 3],
    origin: [f64; 3],
    spacing: [f64; 3],
    selected: &[bool],
) -> Result<Option<[[f64; 3]; 2]>, ApiError> {
    if selected.iter().any(|selected| *selected) {
        fdm_bounds(cells, origin, spacing, selected).map(Some)
    } else {
        Ok(None)
    }
}

fn optional_fem_bounds(
    nodes: &[[f64; 3]],
    elements: &[FemPlanarElement],
    selected: &[bool],
) -> Result<Option<[[f64; 3]; 2]>, ApiError> {
    if selected.iter().any(|selected| *selected) {
        fem_bounds(nodes, elements, selected).map(Some)
    } else {
        Ok(None)
    }
}

fn fem_planar_elements(
    mesh: &fullmag_runner::FemMeshPayload,
) -> Result<Vec<FemPlanarElement>, ApiError> {
    if mesh.element_markers.len() != mesh.cells.len() {
        return Err(ApiError::conflict(
            "invalid_fem_connectivity: element markers differ from cell count",
        ));
    }
    mesh.cells
        .types
        .iter()
        .copied()
        .enumerate()
        .map(|(ordinal, cell_type)| {
            let nodes = mesh.cells.item_nodes(ordinal).ok_or_else(|| {
                ApiError::conflict(format!(
                    "invalid_fem_connectivity: cell {ordinal} has an invalid CSR range"
                ))
            })?;
            match cell_type {
                fullmag_ir::FemCellTypeIR::Tet4 => nodes
                    .try_into()
                    .map(FemPlanarElement::Tet4)
                    .map_err(|_| ApiError::conflict("invalid_fem_connectivity: Tet4 arity is not 4")),
                fullmag_ir::FemCellTypeIR::Tet10 => {
                    if nodes.len() != 10 {
                        Err(ApiError::conflict("invalid_fem_connectivity: Tet10 arity is not 10"))
                    } else {
                        Ok(FemPlanarElement::Tet4([nodes[0], nodes[1], nodes[2], nodes[3]]))
                    }
                }
                fullmag_ir::FemCellTypeIR::Prism6 => nodes
                    .try_into()
                    .map(FemPlanarElement::Prism6)
                    .map_err(|_| ApiError::conflict("invalid_fem_connectivity: Prism6 arity is not 6")),
                fullmag_ir::FemCellTypeIR::Pyramid5 => nodes
                    .try_into()
                    .map(FemPlanarElement::Pyramid5)
                    .map_err(|_| ApiError::conflict("invalid_fem_connectivity: Pyramid5 arity is not 5")),
                fullmag_ir::FemCellTypeIR::Hex8 => nodes
                    .try_into()
                    .map(FemPlanarElement::Hex8)
                    .map_err(|_| ApiError::conflict("invalid_fem_connectivity: Hex8 arity is not 8")),
            }
        })
        .collect()
}

fn fem_carrier_identity(topology_fingerprint: &str, mapping: &EntityMapping) -> String {
    let mut hasher = Sha256::new();
    hasher.update(topology_fingerprint.as_bytes());
    match mapping {
        EntityMapping::Identity { entity_count } => {
            hasher.update(b"identity");
            hasher.update(entity_count.to_le_bytes());
        }
        EntityMapping::ExplicitLocalToGlobal(local_to_global) => {
            hasher.update(b"explicit");
            for global in local_to_global {
                hasher.update(global.to_le_bytes());
            }
        }
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn target_fingerprint(
    carrier: &str,
    revision: u64,
    selected: &[u32],
    target: &MonitorTargetIR,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(carrier.as_bytes());
    hasher.update(revision.to_le_bytes());
    hasher.update(
        serde_json::to_vec(target).expect("canonical monitor target identity is serializable"),
    );
    for entity in selected {
        hasher.update(entity.to_le_bytes());
    }
    format!("sha256:{:x}", hasher.finalize())
}

fn monitor_target_kind(target: &MonitorTargetIR) -> &'static str {
    match target {
        MonitorTargetIR::MagneticDomain => "magnetic_domain",
        MonitorTargetIR::Domain => "domain",
        MonitorTargetIR::Object { .. } => "object",
        MonitorTargetIR::Region { .. } => "region",
    }
}

fn monitor_target_id(target: &MonitorTargetIR) -> Option<String> {
    match target {
        MonitorTargetIR::MagneticDomain | MonitorTargetIR::Domain => None,
        MonitorTargetIR::Object { object_id } => Some(object_id.clone()),
        MonitorTargetIR::Region {
            object_id,
            region_id,
        } => Some(format!("{object_id}/{region_id}")),
    }
}

fn mask_from_indices(count: usize, indices: Vec<usize>) -> Vec<bool> {
    let mut mask = vec![false; count];
    for index in indices.into_iter().filter(|index| *index < count) {
        mask[index] = true;
    }
    mask
}

fn intersect_masks(left: &mut [bool], right: &[bool]) {
    for (left, right) in left.iter_mut().zip(right) {
        *left &= *right;
    }
}

fn cell_count(cells: [u32; 3]) -> Result<usize, ApiError> {
    cells
        .into_iter()
        .try_fold(1usize, |count, axis| {
            usize::try_from(axis).ok()?.checked_mul(count)
        })
        .ok_or_else(|| ApiError::conflict("invalid_fdm_field: grid size overflow"))
}

fn dot(left: [f64; 3], right: [f64; 3]) -> f64 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}
